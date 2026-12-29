//! Bidirectional CoinCBC subprocess coordinator for [`collomatique_ir_solver::CooperativeHub`].
//!
//! Delegates backend-agnostic Phase A (warm-start grace window), Phase B (deferred ILP lowering,
//! residual budget, MIP start), progress validation, live-injection selection, and Phase D
//! (final validation & exact proof reporting) to [`crate::exact_common`], focusing exclusively
//! on Phase C: managing [`SolverSubprocess`] with synchronous same-round-trip RPC progress
//! handshakes and bounded console log draining.

use std::hash::Hash;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use collomatique_ir_solver::{CancelToken, CooperativeHub};
use collomatique_model_ir::{CompiledEvaluator, IrModel};
use collomatique_subprocesses::{
    EngineExe, IlpProgress, IlpResult, IlpSolverConfig, IlpStatus, SolverControl, SolverSubprocess,
};
use collomatique_time::TimeLimit;

use crate::config::{CooperativeConfig, ExactBackend};
use crate::error::CooperativeSolveError;
use crate::exact_common::{
    BoundedLogQueue, ExactOutcomeStatus, ExactProgressUpdate, ExactResult, MAX_FINAL_DRAIN_BATCHES,
    PhaseOutcome, PreparedExactProblem, STATUS_EMIT_INTERVAL_MS, apply_exact_progress,
    drain_one_log_batch, drain_remaining_logs_bounded, emit_status, finalize_exact_result,
    normalize_exact_log_line, prepare_exact_problem, run_warm_start_wait,
    select_hub_incumbent_for_injection,
};
use crate::telemetry::{CooperativeEvent, ExactPhase, ExactTelemetry};

/// Polling slice while awaiting subprocess events so external cancellation,
/// millisecond-precision time limits, and console log streaming stay responsive.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Maximum grace period to wait for a clean `IlpResult` after requesting stop before
/// dropping [`SolverSubprocess`] to terminate the child process.
const GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_secs(2);

/// Polling cadence during the post-result quiet-window log drain (before killing the subprocess).
const QUIET_DRAIN_POLL: Duration = Duration::from_millis(5);

/// Consecutive silence threshold concluding the post-result quiet-window log drain.
const QUIET_DRAIN_IDLE: Duration = Duration::from_millis(25);

/// Hard upper bound on the post-result quiet-window log drain.
const QUIET_DRAIN_MAX: Duration = Duration::from_millis(100);

/// Internal event relayed from the `'static` [`SolverSubprocess`] callbacks to the
/// scoped coordinator thread.
enum CbcEvent {
    Progress {
        progress: IlpProgress,
        control: SolverControl,
        ack: mpsc::SyncSender<()>,
    },
    Result(IlpResult),
}

/// Short, bounded quiet-window drain run right after `CbcEvent::Result` arrives and before
/// `drop(subprocess)` kills the child process, letting final PTY/pipe lines flush smoothly.
fn quiet_window_log_drain(
    log_queue: &Option<Arc<Mutex<BoundedLogQueue>>>,
    on_telemetry: &(dyn Fn(CooperativeEvent) + Sync),
) {
    if log_queue.is_none() {
        return;
    }
    let started = Instant::now();
    let mut last_activity = started;
    loop {
        let mut got_any = false;
        for _ in 0..MAX_FINAL_DRAIN_BATCHES {
            if drain_one_log_batch(log_queue, on_telemetry) {
                got_any = true;
            } else {
                break;
            }
        }
        let now = Instant::now();
        if got_any {
            last_activity = now;
        } else if now.duration_since(last_activity) >= QUIET_DRAIN_IDLE {
            break;
        }
        let elapsed = now.duration_since(started);
        if elapsed >= QUIET_DRAIN_MAX {
            break;
        }
        let remaining = QUIET_DRAIN_MAX.saturating_sub(elapsed);
        std::thread::sleep(QUIET_DRAIN_POLL.min(remaining));
    }
}

fn ilp_result_to_exact_result(result: IlpResult) -> ExactResult {
    let status = match result.status {
        IlpStatus::Optimal => ExactOutcomeStatus::Optimal,
        IlpStatus::Infeasible => ExactOutcomeStatus::Infeasible,
        IlpStatus::Stopped(stop_reason) => ExactOutcomeStatus::Stopped(stop_reason),
        IlpStatus::Error => {
            ExactOutcomeStatus::Error("CoinCBC subprocess terminated with IlpStatus::Error".into())
        }
    };
    ExactResult {
        status,
        obj_value: result.obj_value,
        best_bound: result.best_bound,
        node_count: result.node_count,
        solution: result.solution,
    }
}

/// Run the 4-phase CoinCBC subprocess coordinator inside `run_cooperative_portfolio`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_cbc_coordinator<B, E, C, O>(
    model: &IrModel<B, E, C, O>,
    evaluator: &CompiledEvaluator<B, C, O>,
    engine: &EngineExe,
    config: &CooperativeConfig,
    hub: &CooperativeHub<'_>,
    cancel: &CancelToken,
    on_telemetry: &(dyn Fn(CooperativeEvent) + Sync),
) -> Result<(), CooperativeSolveError>
where
    B: Hash + Eq,
    E: Hash + Eq,
{
    let time_limit_ms = config.heuristic.time_limit_ms;
    let mut telemetry = ExactTelemetry::new(ExactBackend::CoinCbc);

    // -----------------------------------------------------------------------
    // Phase A — Warm-start grace window (HybridCooperative only)
    // -----------------------------------------------------------------------
    if let PhaseOutcome::EarlyExit =
        run_warm_start_wait(config, hub, cancel, &mut telemetry, on_telemetry)
    {
        return Ok(());
    }

    // -----------------------------------------------------------------------
    // Phase B — Deferred ILP lowering, residual time limit & initial MIP start
    // -----------------------------------------------------------------------
    let PreparedExactProblem {
        problem_desc,
        ilp_map,
        warm_start,
        disable_heuristics,
        cbc_time_limit,
        highs_time_limit_secs: _,
        mut sync,
        mut scratch,
    } = match prepare_exact_problem(
        model,
        evaluator,
        config,
        hub,
        cancel,
        &mut telemetry,
        on_telemetry,
    )? {
        PhaseOutcome::Continue(prepared) => prepared,
        PhaseOutcome::EarlyExit => return Ok(()),
    };

    // -----------------------------------------------------------------------
    // Phase C — Subprocess spawn & bidirectional cooperative event loop
    // -----------------------------------------------------------------------
    let ilp_cfg = IlpSolverConfig {
        problem_desc,
        warm_start,
        time_limit: cbc_time_limit,
        incumbent_time_limit: TimeLimit::none(),
        disable_logging: config.exact_disable_logging,
        disable_heuristics,
    };

    let (event_tx, event_rx) = mpsc::channel::<CbcEvent>();
    let progress_tx = event_tx.clone();
    let result_tx = event_tx;

    let log_queue: Option<Arc<Mutex<BoundedLogQueue>>> = if config.exact_disable_logging {
        None
    } else {
        Some(Arc::new(Mutex::new(BoundedLogQueue::new())))
    };
    let log_queue_cb = log_queue.clone();

    let subprocess = match SolverSubprocess::spawn_with_control(
        engine,
        ilp_cfg,
        move |result| {
            let _ = result_tx.send(CbcEvent::Result(result));
        },
        move |progress, control| {
            let (ack_tx, ack_rx) = mpsc::sync_channel::<()>(1);
            if progress_tx
                .send(CbcEvent::Progress {
                    progress: progress.clone(),
                    control: control.clone(),
                    ack: ack_tx,
                })
                .is_ok()
            {
                // Synchronous same-round-trip handshake: wait until the coordinator
                // inspects `progress` and optionally queues an incumbent or stop on
                // `control`. If the coordinator drops `event_rx` early, `ack_tx` drops
                // immediately and `ack_rx.recv()` unblocks with `Err`.
                let _ = ack_rx.recv();
            }
        },
        move |line| {
            if let Some(queue) = &log_queue_cb {
                let normalized = normalize_exact_log_line(line);
                if let Ok(mut q) = queue.lock() {
                    q.push(normalized);
                }
            }
        },
    ) {
        Ok(sub) => sub,
        Err(err) => {
            telemetry.phase = ExactPhase::Failed;
            telemetry.status_detail = Some(format!("Échec de lancement CoinCBC : {err}"));
            emit_status(&mut telemetry, hub, on_telemetry);
            return Err(CooperativeSolveError::SubprocessSpawn(err));
        }
    };

    // CRITICAL DROP-ORDER INVARIANT:
    // Rebind `event_rx` strictly AFTER `subprocess` so Rust's reverse-declaration drop
    // order guarantees `event_rx` (and any queued `ack: SyncSender<()>`) is ALWAYS dropped
    // before `subprocess` — even on early return or unwinding panic — making callback/drop
    // deadlocks impossible.
    let event_rx = event_rx;

    telemetry.phase = ExactPhase::Running;
    telemetry.status_detail = None;
    emit_status(&mut telemetry, hub, on_telemetry);
    let mut last_status_emit_ms = telemetry.elapsed_ms;

    let mut final_result: Option<ExactResult> = None;
    let mut stop_requested_at: Option<Instant> = None;

    loop {
        let time_expired = time_limit_ms.is_some_and(|lim| hub.elapsed_ms() >= lim);
        if hub.is_cancelled(cancel) || time_expired {
            subprocess.stop();
            let started = *stop_requested_at.get_or_insert_with(Instant::now);
            if started.elapsed() >= GRACEFUL_STOP_TIMEOUT {
                break;
            }
        }

        match event_rx.recv_timeout(POLL_INTERVAL) {
            Ok(CbcEvent::Progress {
                progress,
                control,
                ack,
            }) => {
                let mut significant = apply_exact_progress(
                    model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    &mut telemetry,
                    ExactProgressUpdate {
                        best_bound: progress.best_bound,
                        best_obj: progress.best_obj,
                        node_count: progress.node_count,
                        incumbent_is_fresh: progress.incumbent_is_fresh,
                        incumbent_solution: progress.incumbent_solution.as_deref(),
                    },
                );

                // Re-check cancellation and millisecond-accurate time limit AFTER
                // accepting any fresh CBC incumbent (e.g. `stop_on_first_solution` may
                // have just triggered `internal_cancel`) and BEFORE live injection.
                let time_expired = time_limit_ms.is_some_and(|lim| hub.elapsed_ms() >= lim);
                if hub.is_cancelled(cancel) || time_expired {
                    control.stop();
                    stop_requested_at.get_or_insert_with(Instant::now);
                } else if config.exact_live_injection
                    && let Some(incumbent) = select_hub_incumbent_for_injection(
                        model,
                        evaluator,
                        &ilp_map,
                        hub,
                        &mut sync,
                        &mut scratch,
                    )
                {
                    control.inject_incumbent(incumbent);
                    telemetry.live_injections_sent =
                        telemetry.live_injections_sent.saturating_add(1);
                    significant = true;
                }

                // ALWAYS unblock the subprocess RPC callback BEFORE draining logs or
                // emitting telemetry so CoinCBC is never stalled by downstream listeners.
                let _ = ack.send(());

                drain_one_log_batch(&log_queue, on_telemetry);

                let now_ms = hub.elapsed_ms();
                if significant
                    || now_ms.saturating_sub(last_status_emit_ms) >= STATUS_EMIT_INTERVAL_MS
                {
                    emit_status(&mut telemetry, hub, on_telemetry);
                    last_status_emit_ms = telemetry.elapsed_ms;
                }
            }
            Ok(CbcEvent::Result(result)) => {
                final_result = Some(ilp_result_to_exact_result(result));
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Stream console logs smoothly (~50 ms) even during quiet presolve/root LP phases.
                drain_one_log_batch(&log_queue, on_telemetry);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                break;
            }
        }
    }

    // Explicit zero-deadlock teardown order: close/drain `event_rx` BEFORE dropping `subprocess`.
    drop(event_rx);
    if final_result.is_some() {
        quiet_window_log_drain(&log_queue, on_telemetry);
    }
    drop(subprocess);
    drain_remaining_logs_bounded(&log_queue, on_telemetry);

    // -----------------------------------------------------------------------
    // Phase D — Final result processing & exact termination proofs
    // -----------------------------------------------------------------------
    let stop_expected = stop_requested_at.is_some()
        || hub.is_cancelled(cancel)
        || time_limit_ms.is_some_and(|lim| hub.elapsed_ms() >= lim);

    finalize_exact_result(
        model,
        evaluator,
        &ilp_map,
        hub,
        &mut sync,
        &mut scratch,
        config.engine_mode,
        stop_expected,
        final_result,
        &mut telemetry,
        on_telemetry,
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::config::EngineMode;
    use collomatique_ir_solver::{EpochPlan, SolveStatus, run_cooperative_portfolio};
    use collomatique_model_ir::{ExtraDef, IrBuilder, LinPred, ObjectiveWeight, VarKind};

    fn build_validation_model() -> IrModel<String, String, String, ()> {
        let mut b = IrBuilder::<String, String, String, ()>::new();
        let x0 = b.declare_base_var("x0".into(), VarKind::Bool).unwrap();
        let x1 = b.declare_base_var("x1".into(), VarKind::Bool).unwrap();
        let x2 = b.declare_base_var("x2".into(), VarKind::Bool).unwrap();

        let sum = b.lin_expr([(x0.into(), 1), (x1.into(), 1), (x2.into(), 1)], 0);
        b.add_linear_constraint(LinPred::geq(sum, 1), "at_least_one".into());

        let excess_arg = b.lin_expr([(x0.into(), 1), (x1.into(), 1)], -1);
        let excess = b
            .define_extra("excess".into(), ExtraDef::MaxZero(excess_arg))
            .unwrap();

        let obj = b.lin_expr(
            [
                (x0.into(), 3),
                (x1.into(), 2),
                (x2.into(), 1),
                (excess.into(), 10),
            ],
            5,
        );
        b.add_objective(ObjectiveWeight::ONE, obj);

        b.build().expect("valid model")
    }

    #[test]
    fn coordinator_waiting_warm_start_to_skipped_on_fast_first_solution() {
        let model = build_validation_model();
        let plan = EpochPlan::single(&model);
        let bogus_engine = EngineExe::Explicit(PathBuf::from(
            "/nonexistent/collomatique-engine-must-never-be-spawned",
        ));

        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            exact_backend: ExactBackend::CoinCbc,
            total_threads: Some(2),
            exact_warm_start_wait_ms: 2_000,
            ..Default::default()
        };
        cfg.heuristic.stop_on_first_solution = true;
        let slots = cfg.resolve_slots();
        let eff_heur = cfg.effective_heuristic_config(slots);

        let phases: Mutex<Vec<ExactPhase>> = Mutex::new(Vec::new());
        let outcome = run_cooperative_portfolio(
            &model,
            &plan,
            &eff_heur,
            slots.heuristic_workers,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| {
                let emit = |ev: CooperativeEvent| {
                    if let CooperativeEvent::ExactStatus(t) = ev {
                        assert_eq!(t.backend, ExactBackend::CoinCbc);
                        phases.lock().unwrap().push(t.phase);
                    }
                };
                run_cbc_coordinator(
                    &model,
                    evaluator,
                    &bogus_engine,
                    &cfg,
                    hub,
                    &CancelToken::new(),
                    &emit,
                )
            },
        )
        .expect("fast FirstSolution must finish without spawning CBC");

        assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
        let phases = phases.lock().unwrap();
        assert_eq!(
            *phases,
            vec![ExactPhase::WaitingWarmStart, ExactPhase::Skipped],
            "expected WaitingWarmStart -> Skipped, got {phases:?}"
        );
    }
}
