//! Bidirectional CoinCBC subprocess coordinator for [`collomatique_ir_solver::CooperativeHub`].
//!
//! Runs as the external backend inside [`collomatique_ir_solver::run_cooperative_portfolio`],
//! bridging an [`IrModel`] and a [`SolverSubprocess`] via [`IlpColumnMap`] and
//! [`CompiledEvaluator`] with:
//!
//! - Phase A: warm-start wait window on `CooperativeHub::wait_for_first_incumbent`
//!   (skipped in `CbcOnly`, and exits immediately without lowering ILP or spawning CBC if
//!   `FirstSolution` already cancelled the solve).
//! - Phase B: deferred ILP lowering via [`lower_to_ilp_problem_with_desc`], residual wall-clock
//!   [`TimeLimit`] computation, and initial MIP start reconstruction (picking up the freshest
//!   LNS-polished incumbent right after lowering completes).
//! - Phase C: synchronous same-round-trip progress relay (`CbcEvent::Progress` + `ack` channel)
//!   that validates CBC incumbents with [`CompiledEvaluator`], updates dual bounds, performs
//!   strictly-improving live incumbent injection with anti-echo, and relays cancellation/timeouts.
//! - Phase D: final incumbent validation, final dual bound/node update, exact proof reporting
//!   (`Optimal` / `Infeasible`), and resilient error handling.

use std::collections::VecDeque;
use std::hash::Hash;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use collomatique_ilp::solvers::StopReason;
use collomatique_ir_solver::{CancelToken, CooperativeHub, ExactProof};
use collomatique_model_ir::{
    CompiledEvaluator, EvalScratch, IlpColumnMap, IrModel, lower_to_ilp_problem_with_desc,
};
use collomatique_subprocesses::{
    EngineExe, IlpProgress, IlpResult, IlpSolverConfig, IlpStatus, SolverControl, SolverSubprocess,
};
use collomatique_time::TimeLimit;

use crate::config::{CooperativeConfig, EngineMode};
use crate::error::CooperativeSolveError;
use crate::telemetry::{
    BoundedLogQueue, CbcPhase, CbcTelemetry, CooperativeEvent, LOG_BATCH_LIMIT,
    MAX_PENDING_LOG_LINES, is_valid_cbc_scalar, normalize_cbc_log_line,
};

/// Strict improvement epsilon matching `collomatique-ir-solver`.
pub(crate) const OBJECTIVE_IMPROVEMENT_EPS: f64 = 1e-9;

/// Tolerance used to recognize an echo of a warm-start or live-injected objective reported
/// back by CoinCBC (covers minor floating-point round-trip noise).
const ECHO_OBJ_TOL: f64 = 1e-6;

/// Maximum number of pending sent objectives retained for live-injection echo filtering.
const MAX_PENDING_SENT_OBJS: usize = 64;

/// Polling slice while awaiting subprocess events so external cancellation,
/// millisecond-precision time limits, and console log streaming stay responsive.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Minimum interval (ms) between throttled non-significant `CbcPhase::Running` status updates.
const STATUS_EMIT_INTERVAL_MS: u64 = 100;

/// Maximum grace period to wait for a clean `IlpResult` after requesting stop before
/// dropping [`SolverSubprocess`] to terminate the child process.
const GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_secs(2);

/// Polling cadence during the post-result quiet-window log drain (before killing the subprocess).
const QUIET_DRAIN_POLL: Duration = Duration::from_millis(5);

/// Consecutive silence threshold concluding the post-result quiet-window log drain.
const QUIET_DRAIN_IDLE: Duration = Duration::from_millis(25);

/// Hard upper bound on the post-result quiet-window log drain.
const QUIET_DRAIN_MAX: Duration = Duration::from_millis(100);

/// Hard upper bound on batches drained after dropping `subprocess` so final log draining
/// can never loop indefinitely.
const MAX_FINAL_DRAIN_BATCHES: usize = MAX_PENDING_LOG_LINES / LOG_BATCH_LIMIT + 1;

/// Compute the residual [`TimeLimit`] (in whole seconds, rounded up) for CoinCBC given
/// an optional total wall-clock `time_limit_ms` and already `elapsed_ms`.
///
/// - `time_limit_ms == None` → `Some(TimeLimit::none())` (unlimited).
/// - `remaining == 0` → `None` (budget exhausted; caller must not spawn CoinCBC).
/// - `remaining >= 1` → `Some(TimeLimit::seconds(ceil(remaining / 1000)))` saturated at `u32::MAX`.
pub(crate) fn compute_residual_time_limit(
    time_limit_ms: Option<u64>,
    elapsed_ms: u64,
) -> Option<TimeLimit> {
    let Some(limit_ms) = time_limit_ms else {
        return Some(TimeLimit::none());
    };
    let remaining_ms = limit_ms.saturating_sub(elapsed_ms);
    if remaining_ms == 0 {
        return None;
    }
    let ceil_secs = remaining_ms.div_ceil(1_000);
    let clamped = u32::try_from(ceil_secs).unwrap_or(u32::MAX);
    let nz = NonZeroU32::new(clamped).expect("remaining_ms >= 1 implies ceil_secs >= 1");
    Some(TimeLimit::seconds(nz))
}

/// Anti-echo synchronization state between [`CooperativeHub`] and a CoinCBC subprocess.
///
/// Deliberately separates two distinct objective bounds:
/// - `last_cbc_known_obj`: best objective already sent to CBC (warm-start or live injection)
///   or reported by CBC, used strictly to avoid re-injecting non-improving incumbents.
/// - `last_cbc_reported_obj`: best verified objective actually confirmed at CBC (initialized
///   from the initial warm-start if sent, then updated only when CBC reports a verified
///   incumbent). Keeping this separate from unconfirmed live injections ensures genuine CBC
///   discoveries made *before* `ColloMailboxHeuristic` picks up a newer injection are still
///   counted in `cbc_incumbents_received`, while true echoes matching `pending_sent_objs` are
///   filtered out.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct CbcSyncState {
    pub(crate) last_sent_rev: u64,
    pub(crate) last_cbc_known_obj: Option<f64>,
    pub(crate) last_cbc_reported_obj: Option<f64>,
    pending_sent_objs: VecDeque<f64>,
}

impl CbcSyncState {
    #[inline]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Record an objective value in `last_cbc_known_obj` (monotonically keeping the lowest).
    pub(crate) fn record_cbc_obj(&mut self, obj: f64) {
        if !obj.is_finite() {
            return;
        }
        self.last_cbc_known_obj = Some(match self.last_cbc_known_obj {
            Some(prev) => prev.min(obj),
            None => obj,
        });
    }

    fn push_pending_sent_obj(&mut self, obj: f64) {
        if !obj.is_finite() {
            return;
        }
        if self
            .pending_sent_objs
            .back()
            .is_some_and(|&prev| (prev - obj).abs() <= ECHO_OBJ_TOL)
        {
            return;
        }
        if self.pending_sent_objs.len() >= MAX_PENDING_SENT_OBJS {
            self.pending_sent_objs.pop_front();
        }
        self.pending_sent_objs.push_back(obj);
    }

    /// Record an initial warm-start objective passed to CoinCBC at spawn.
    ///
    /// Sets both the outbound ceiling and the confirmed CBC baseline so a warm-start echo
    /// in Phase C or Phase D is never miscounted as a CoinCBC discovery.
    pub(crate) fn record_warm_start_obj(&mut self, obj: f64) {
        if !obj.is_finite() {
            return;
        }
        self.record_cbc_obj(obj);
        self.last_cbc_reported_obj = Some(match self.last_cbc_reported_obj {
            Some(prev) => prev.min(obj),
            None => obj,
        });
        self.push_pending_sent_obj(obj);
    }

    /// Record a live-injected objective sent to CoinCBC's mailbox.
    ///
    /// Advances `last_cbc_known_obj` (preventing duplicate re-injection) and queues `obj`
    /// in `pending_sent_objs` for echo detection without lowering `last_cbc_reported_obj`,
    /// so genuine CBC discoveries before `ColloMailboxHeuristic` runs are still counted.
    pub(crate) fn record_live_injection_obj(&mut self, obj: f64) {
        if !obj.is_finite() {
            return;
        }
        self.record_cbc_obj(obj);
        self.push_pending_sent_obj(obj);
    }

    /// Record a verified incumbent reported by CoinCBC and return `true` iff it represents
    /// a genuinely new CoinCBC discovery (rather than an echo of a warm-start / live-injected
    /// incumbent or a duplicate Phase D terminal report).
    pub(crate) fn record_cbc_report(&mut self, exact_obj: f64, improved_global: bool) -> bool {
        if !exact_obj.is_finite() {
            return false;
        }
        let matches_pending_sent = !improved_global
            && self
                .pending_sent_objs
                .iter()
                .any(|&sent| (sent - exact_obj).abs() <= ECHO_OBJ_TOL);
        let strictly_improves_reported = self
            .last_cbc_reported_obj
            .is_none_or(|prev| exact_obj < prev - OBJECTIVE_IMPROVEMENT_EPS);

        self.record_cbc_obj(exact_obj);
        self.last_cbc_reported_obj = Some(match self.last_cbc_reported_obj {
            Some(prev) => prev.min(exact_obj),
            None => exact_obj,
        });
        // Any sent objective at or above `exact_obj` can no longer be echoed by CBC.
        self.pending_sent_objs
            .retain(|&sent| sent < exact_obj - ECHO_OBJ_TOL);

        improved_global || (!matches_pending_sent && strictly_improves_reported)
    }

    /// Return `true` iff `candidate_obj` is finite and strictly improves upon CoinCBC's
    /// best known objective by more than [`OBJECTIVE_IMPROVEMENT_EPS`].
    #[inline]
    pub(crate) fn is_strictly_better_than_cbc(&self, candidate_obj: f64) -> bool {
        if !candidate_obj.is_finite() {
            return false;
        }
        match self.last_cbc_known_obj {
            Some(known) => candidate_obj < known - OBJECTIVE_IMPROVEMENT_EPS,
            None => true,
        }
    }
}

/// Outcome of validating a candidate CoinCBC ILP solution vector via [`CompiledEvaluator`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CbcSolutionAcceptance {
    /// `true` iff the candidate was extracted, verified feasible, and had a finite exact objective.
    pub(crate) verified: bool,
    /// `true` iff the verified candidate strictly improved the global [`CooperativeHub`] incumbent.
    pub(crate) improved_global: bool,
    /// `true` iff the verified candidate is a genuine new CoinCBC discovery (not a warm-start
    /// or live-injection echo and not a duplicate of an already-reported CBC incumbent).
    pub(crate) is_genuine_cbc_discovery: bool,
    /// Exact objective computed by [`CompiledEvaluator`] when `verified == true`.
    pub(crate) exact_objective: Option<f64>,
}

impl CbcSolutionAcceptance {
    const REJECTED: Self = Self {
        verified: false,
        improved_global: false,
        is_genuine_cbc_discovery: false,
        exact_objective: None,
    };
}

/// Update `slot` monotonically upward with a valid (finite, non-sentinel) CoinCBC dual bound.
#[inline]
fn update_dual_bound(slot: &mut Option<f64>, candidate: f64) {
    if !is_valid_cbc_scalar(candidate) {
        return;
    }
    match *slot {
        Some(prev) if candidate <= prev + OBJECTIVE_IMPROVEMENT_EPS => {}
        _ => *slot = Some(candidate),
    }
}

/// Update `slot` with an exact objective verified by [`CompiledEvaluator`].
///
/// Prefers the exact verified value over a noisy raw float within `OBJECTIVE_IMPROVEMENT_EPS`,
/// while never regressing against a strictly better already-recorded objective.
#[inline]
fn update_verified_best_objective(slot: &mut Option<f64>, exact_obj: f64) {
    if !is_valid_cbc_scalar(exact_obj) {
        return;
    }
    match *slot {
        Some(prev) if prev < exact_obj - OBJECTIVE_IMPROVEMENT_EPS => {}
        _ => *slot = Some(exact_obj),
    }
}

/// Update `slot` with a raw CoinCBC primal objective, strictly filtering sentinels and
/// avoiding float-noise regressions within `OBJECTIVE_IMPROVEMENT_EPS` of an existing value.
#[inline]
fn update_raw_best_objective(slot: &mut Option<f64>, raw_obj: f64) {
    if !is_valid_cbc_scalar(raw_obj) {
        return;
    }
    match *slot {
        Some(prev) if raw_obj >= prev - OBJECTIVE_IMPROVEMENT_EPS => {}
        _ => *slot = Some(raw_obj),
    }
}

/// Stamp `telemetry.elapsed_ms` from `hub` and emit a [`CooperativeEvent::CbcStatus`] snapshot.
fn emit_status(
    telemetry: &mut CbcTelemetry,
    hub: &CooperativeHub<'_>,
    on_telemetry: &(dyn Fn(CooperativeEvent) + Sync),
) {
    telemetry.elapsed_ms = hub.elapsed_ms();
    on_telemetry(CooperativeEvent::CbcStatus(telemetry.clone()));
}

/// Drain a single bounded batch of normalized CoinCBC log lines and emit it if non-empty.
///
/// Acquires and releases the leaf `BoundedLogQueue` lock strictly BEFORE invoking `on_telemetry`.
fn drain_one_log_batch(
    log_queue: &Option<Arc<Mutex<BoundedLogQueue>>>,
    on_telemetry: &(dyn Fn(CooperativeEvent) + Sync),
) -> bool {
    let Some(queue) = log_queue else {
        return false;
    };
    let batch = match queue.lock() {
        Ok(mut q) => q.drain_batch(),
        Err(_) => return false,
    };
    if batch.is_empty() {
        return false;
    }
    on_telemetry(CooperativeEvent::CbcLogLines(batch));
    true
}

/// Drain any remaining buffered CoinCBC log lines after subprocess teardown, bounded to
/// [`MAX_FINAL_DRAIN_BATCHES`] batches so termination is strictly finite.
fn drain_remaining_logs_bounded(
    log_queue: &Option<Arc<Mutex<BoundedLogQueue>>>,
    on_telemetry: &(dyn Fn(CooperativeEvent) + Sync),
) {
    for _ in 0..MAX_FINAL_DRAIN_BATCHES {
        if !drain_one_log_batch(log_queue, on_telemetry) {
            break;
        }
    }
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

/// Validate a raw CoinCBC ILP solution vector using [`IlpColumnMap`] and [`CompiledEvaluator`]
/// (zero blind trust in solver floats), record its exact objective in `sync`, and submit it
/// to [`CooperativeHub`].
pub(crate) fn try_accept_cbc_solution<B, E, C, O>(
    model: &IrModel<B, E, C, O>,
    evaluator: &CompiledEvaluator<B, C, O>,
    ilp_map: &IlpColumnMap,
    hub: &CooperativeHub<'_>,
    sync: &mut CbcSyncState,
    ilp_solution: &[f64],
    scratch: &mut EvalScratch,
) -> CbcSolutionAcceptance
where
    B: Hash + Eq,
    E: Hash + Eq,
{
    let Some(base_values) = ilp_map.extract_base_values(model, ilp_solution) else {
        return CbcSolutionAcceptance::REJECTED;
    };
    let Ok(true) = evaluator.is_feasible(&base_values, scratch) else {
        return CbcSolutionAcceptance::REJECTED;
    };
    let Ok(exact_obj) = evaluator.eval_objective(&base_values, scratch) else {
        return CbcSolutionAcceptance::REJECTED;
    };
    if !exact_obj.is_finite() {
        return CbcSolutionAcceptance::REJECTED;
    }
    let improved_global = hub.submit_external_incumbent(&base_values, exact_obj);
    let is_genuine_cbc_discovery = sync.record_cbc_report(exact_obj, improved_global);
    CbcSolutionAcceptance {
        verified: true,
        improved_global,
        is_genuine_cbc_discovery,
        exact_objective: Some(exact_obj),
    }
}

/// Check (lock-free first) whether [`CooperativeHub`] holds a global incumbent strictly
/// better than what CoinCBC already knows; if so, reconstruct its full ILP column vector
/// for live injection and update `sync` to prevent echo loops.
pub(crate) fn select_hub_incumbent_for_injection<B, E, C, O>(
    model: &IrModel<B, E, C, O>,
    evaluator: &CompiledEvaluator<B, C, O>,
    ilp_map: &IlpColumnMap,
    hub: &CooperativeHub<'_>,
    sync: &mut CbcSyncState,
    scratch: &mut EvalScratch,
) -> Option<Vec<f64>>
where
    B: Hash + Eq,
    E: Hash + Eq,
{
    let cur_rev = hub.best_revision();
    if cur_rev == 0 || cur_rev == sync.last_sent_rev {
        return None;
    }
    let (rev, base_values, best_obj) = hub.snapshot_best()?;
    sync.last_sent_rev = rev;
    if !sync.is_strictly_better_than_cbc(best_obj) {
        return None;
    }
    let reconstructed = ilp_map
        .reconstruct_ilp_values(model, evaluator, &base_values, scratch)
        .ok()?;
    if !reconstructed.iter().all(|v| v.is_finite()) {
        return None;
    }
    sync.record_live_injection_obj(best_obj);
    Some(reconstructed)
}

/// Handle a runtime failure from the CoinCBC subprocess according to [`EngineMode`].
///
/// - [`EngineMode::CbcOnly`]: fatal → returns `Err(CooperativeSolveError::SubprocessFailed(_))`.
/// - [`EngineMode::HybridCooperative`] (or `HeuristicOnly`): logs a warning to `stderr` and
///   returns `Ok(())` so heuristic workers can complete the solve gracefully.
pub(crate) fn handle_subprocess_failure(
    mode: EngineMode,
    reason: impl Into<String>,
) -> Result<(), CooperativeSolveError> {
    let reason = reason.into();
    match mode {
        EngineMode::CbcOnly => Err(CooperativeSolveError::SubprocessFailed(reason)),
        EngineMode::HybridCooperative | EngineMode::HeuristicOnly => {
            eprintln!(
                "Warning: CoinCBC subprocess failed in cooperative mode (heuristic workers continue): {reason}"
            );
            Ok(())
        }
    }
}

/// Phase D — Validate and apply the terminal [`IlpResult`] from CoinCBC to `hub` and
/// emit the terminal [`CooperativeEvent::CbcStatus`] snapshot.
///
/// Soundness invariant: [`ExactProof::Optimal`] is reported ONLY when `result.solution` is
/// `Some` AND independently passes [`try_accept_cbc_solution`] (`extract_base_values` +
/// `CompiledEvaluator::is_feasible` + finite `eval_objective`). This prevents a malformed,
/// infeasible, or missing CBC terminal solution from falsely certifying an unrelated
/// suboptimal heuristic incumbent already present in `hub` as globally optimal.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_final_cbc_result<B, E, C, O>(
    model: &IrModel<B, E, C, O>,
    evaluator: &CompiledEvaluator<B, C, O>,
    ilp_map: &IlpColumnMap,
    hub: &CooperativeHub<'_>,
    sync: &mut CbcSyncState,
    scratch: &mut EvalScratch,
    mode: EngineMode,
    stop_expected: bool,
    final_result: Option<IlpResult>,
    telemetry: &mut CbcTelemetry,
    on_telemetry: &(dyn Fn(CooperativeEvent) + Sync),
) -> Result<(), CooperativeSolveError>
where
    B: Hash + Eq,
    E: Hash + Eq,
{
    let Some(result) = final_result else {
        if stop_expected {
            telemetry.phase = CbcPhase::Done;
            telemetry.status_detail = Some("Arrêté".to_string());
            emit_status(telemetry, hub, on_telemetry);
            return Ok(());
        }
        telemetry.phase = CbcPhase::Failed;
        telemetry.status_detail =
            Some("Sous-processus CoinCBC déconnecté avant résultat".to_string());
        emit_status(telemetry, hub, on_telemetry);
        return handle_subprocess_failure(
            mode,
            "CoinCBC subprocess disconnected before returning a result",
        );
    };

    let acc = result
        .solution
        .as_deref()
        .map_or(CbcSolutionAcceptance::REJECTED, |sol| {
            try_accept_cbc_solution(model, evaluator, ilp_map, hub, sync, sol, scratch)
        });
    let final_solution_verified = acc.verified;

    if acc.is_genuine_cbc_discovery {
        telemetry.cbc_incumbents_received = telemetry.cbc_incumbents_received.saturating_add(1);
        if acc.improved_global {
            telemetry.cbc_incumbents_accepted = telemetry.cbc_incumbents_accepted.saturating_add(1);
        }
    }

    if let Some(exact_obj) = acc.exact_objective {
        update_verified_best_objective(&mut telemetry.cbc_best_objective, exact_obj);
    } else if let Some(raw_obj) = result.obj_value {
        update_raw_best_objective(&mut telemetry.cbc_best_objective, raw_obj);
    }

    telemetry.nodes = telemetry.nodes.max(result.node_count);
    if let Some(bound) = result.best_bound {
        update_dual_bound(&mut telemetry.dual_bound, bound);
    }

    match result.best_bound {
        Some(bound) => hub.update_dual_bound(bound, result.node_count),
        None if result.node_count > 0 => hub.update_dual_bound(f64::NAN, result.node_count),
        None => {}
    }

    match result.status {
        IlpStatus::Optimal => {
            if final_solution_verified {
                hub.report_exact_proof(ExactProof::Optimal);
                telemetry.status_detail = Some("Optimal prouvé".to_string());
            } else {
                telemetry.status_detail = Some("Terminé (solution non vérifiée)".to_string());
            }
            telemetry.phase = CbcPhase::Done;
            emit_status(telemetry, hub, on_telemetry);
            Ok(())
        }
        IlpStatus::Infeasible => {
            hub.report_exact_proof(ExactProof::Infeasible);
            telemetry.phase = CbcPhase::Done;
            telemetry.status_detail = Some("Infaisable prouvé".to_string());
            emit_status(telemetry, hub, on_telemetry);
            Ok(())
        }
        IlpStatus::Stopped(stop_reason) => {
            telemetry.phase = CbcPhase::Done;
            telemetry.status_detail = Some(
                match stop_reason {
                    StopReason::TimeLimit => "Limite de temps atteinte",
                    StopReason::IncumbentTimeLimit => "Limite de temps après solution atteinte",
                    StopReason::Callback => "Arrêté",
                }
                .to_string(),
            );
            emit_status(telemetry, hub, on_telemetry);
            Ok(())
        }
        IlpStatus::Error => {
            if stop_expected {
                telemetry.phase = CbcPhase::Done;
                telemetry.status_detail = Some("Arrêté".to_string());
                emit_status(telemetry, hub, on_telemetry);
                Ok(())
            } else {
                telemetry.phase = CbcPhase::Failed;
                telemetry.status_detail = Some("Erreur interne CoinCBC".to_string());
                emit_status(telemetry, hub, on_telemetry);
                handle_subprocess_failure(
                    mode,
                    "CoinCBC subprocess terminated with IlpStatus::Error",
                )
            }
        }
    }
}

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

/// Decide whether CoinCBC's built-in primal heuristics (`-heuristicsOnOff off`)
/// should be disabled for this run.
///
/// When `override_flag` is `None` (default), disables built-in heuristics in
/// [`EngineMode::HybridCooperative`] once an initial heuristic warm-start is
/// available, so CoinCBC dedicates its CPU to presolve, cutting planes,
/// dual-bound progression, and Branch & Cut (while still accepting live
/// heuristic incumbents via `ColloMailboxHeuristic`).
#[inline]
pub(crate) fn resolve_cbc_disable_heuristics(
    mode: EngineMode,
    has_warm_start: bool,
    override_flag: Option<bool>,
) -> bool {
    override_flag.unwrap_or(mode == EngineMode::HybridCooperative && has_warm_start)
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
    let mut telemetry = CbcTelemetry::default();

    // -----------------------------------------------------------------------
    // Phase A — Warm-start grace window (HybridCooperative only)
    // -----------------------------------------------------------------------
    if config.engine_mode == EngineMode::HybridCooperative && config.cbc_warm_start_wait_ms > 0 {
        let wait_ms = match time_limit_ms {
            Some(limit_ms) => {
                let remaining = limit_ms.saturating_sub(hub.elapsed_ms());
                if remaining == 0 {
                    telemetry.phase = CbcPhase::Skipped;
                    telemetry.status_detail = Some("Budget temps épuisé".to_string());
                    emit_status(&mut telemetry, hub, on_telemetry);
                    return Ok(());
                }
                config.cbc_warm_start_wait_ms.min(remaining)
            }
            None => config.cbc_warm_start_wait_ms,
        };
        telemetry.phase = CbcPhase::WaitingWarmStart;
        telemetry.status_detail = None;
        emit_status(&mut telemetry, hub, on_telemetry);
        let _ = hub.wait_for_first_incumbent(Duration::from_millis(wait_ms), cancel);
    }

    // Re-check cancellation and time budget right after Phase A: if `stop_on_first_solution`
    // already succeeded or the caller cancelled, exit immediately without lowering ILP or
    // spawning CoinCBC.
    if hub.is_cancelled(cancel) {
        telemetry.phase = CbcPhase::Skipped;
        telemetry.status_detail = Some("Résolution déjà terminée ou annulée".to_string());
        emit_status(&mut telemetry, hub, on_telemetry);
        return Ok(());
    }
    if compute_residual_time_limit(time_limit_ms, hub.elapsed_ms()).is_none() {
        telemetry.phase = CbcPhase::Skipped;
        telemetry.status_detail = Some("Budget temps épuisé".to_string());
        emit_status(&mut telemetry, hub, on_telemetry);
        return Ok(());
    }

    // -----------------------------------------------------------------------
    // Phase B — Deferred ILP lowering, residual time limit & initial MIP start
    // -----------------------------------------------------------------------
    // Lowering runs inside the coordinator thread so heuristic workers start at `t = 0`
    // and keep polishing while `ProblemDesc` is built; `hub.snapshot_best()` below then
    // captures the freshest LNS-improved incumbent as CBC's initial MIP start.
    telemetry.phase = CbcPhase::LoweringIlp;
    telemetry.status_detail = None;
    emit_status(&mut telemetry, hub, on_telemetry);

    let (problem_desc, ilp_map) = match lower_to_ilp_problem_with_desc(model) {
        Ok(pair) => pair,
        Err(err) => {
            telemetry.phase = CbcPhase::Failed;
            telemetry.status_detail = Some(format!("Échec de génération ILP : {err}"));
            emit_status(&mut telemetry, hub, on_telemetry);
            return Err(CooperativeSolveError::IlpLowering(err));
        }
    };

    telemetry.ilp_cols = Some(problem_desc.variables.len());
    telemetry.ilp_rows = Some(problem_desc.constraints.len());

    if hub.is_cancelled(cancel) {
        telemetry.phase = CbcPhase::Skipped;
        telemetry.status_detail = Some("Résolution déjà terminée ou annulée".to_string());
        emit_status(&mut telemetry, hub, on_telemetry);
        return Ok(());
    }

    let Some(residual_time_limit) = compute_residual_time_limit(time_limit_ms, hub.elapsed_ms())
    else {
        telemetry.phase = CbcPhase::Skipped;
        telemetry.status_detail = Some("Budget temps épuisé".to_string());
        emit_status(&mut telemetry, hub, on_telemetry);
        return Ok(());
    };

    let mut sync = CbcSyncState::new();
    let mut scratch = evaluator.new_scratch();

    let warm_start = if let Some((rev, base_values, obj)) = hub.snapshot_best() {
        sync.last_sent_rev = rev;
        match ilp_map.reconstruct_ilp_values(model, evaluator, &base_values, &mut scratch) {
            Ok(vec) if vec.iter().all(|v| v.is_finite()) => {
                sync.record_warm_start_obj(obj);
                telemetry.warm_start_sent = true;
                telemetry.warm_start_objective = is_valid_cbc_scalar(obj).then_some(obj);
                Some(vec)
            }
            _ => None,
        }
    } else {
        None
    };

    if hub.is_cancelled(cancel) {
        telemetry.phase = CbcPhase::Skipped;
        telemetry.status_detail = Some("Résolution déjà terminée ou annulée".to_string());
        emit_status(&mut telemetry, hub, on_telemetry);
        return Ok(());
    }

    telemetry.phase = CbcPhase::Starting;
    telemetry.status_detail = None;
    emit_status(&mut telemetry, hub, on_telemetry);

    // -----------------------------------------------------------------------
    // Phase C — Subprocess spawn & bidirectional cooperative event loop
    // -----------------------------------------------------------------------
    let disable_heuristics = resolve_cbc_disable_heuristics(
        config.engine_mode,
        warm_start.is_some(),
        config.cbc_disable_heuristics,
    );

    let ilp_cfg = IlpSolverConfig {
        problem_desc,
        warm_start,
        time_limit: residual_time_limit,
        incumbent_time_limit: TimeLimit::none(),
        disable_logging: config.cbc_disable_logging,
        disable_heuristics,
    };

    let (event_tx, event_rx) = mpsc::channel::<CbcEvent>();
    let progress_tx = event_tx.clone();
    let result_tx = event_tx;

    let log_queue: Option<Arc<Mutex<BoundedLogQueue>>> = if config.cbc_disable_logging {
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
                let normalized = normalize_cbc_log_line(line);
                if let Ok(mut q) = queue.lock() {
                    q.push(normalized);
                }
            }
        },
    ) {
        Ok(sub) => sub,
        Err(err) => {
            telemetry.phase = CbcPhase::Failed;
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

    telemetry.phase = CbcPhase::Running;
    telemetry.status_detail = None;
    emit_status(&mut telemetry, hub, on_telemetry);
    let mut last_status_emit_ms = telemetry.elapsed_ms;

    let mut final_result: Option<IlpResult> = None;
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
                hub.update_dual_bound(progress.best_bound, progress.node_count);

                let mut significant = false;
                telemetry.nodes = telemetry.nodes.max(progress.node_count);
                update_dual_bound(&mut telemetry.dual_bound, progress.best_bound);

                let mut verified_this_step = false;
                if progress.incumbent_is_fresh
                    && let Some(sol) = progress.incumbent_solution.as_deref()
                {
                    let acc = try_accept_cbc_solution(
                        model,
                        evaluator,
                        &ilp_map,
                        hub,
                        &mut sync,
                        sol,
                        &mut scratch,
                    );
                    if let Some(exact_obj) = acc.exact_objective {
                        update_verified_best_objective(
                            &mut telemetry.cbc_best_objective,
                            exact_obj,
                        );
                        verified_this_step = true;
                    }
                    if acc.is_genuine_cbc_discovery {
                        telemetry.cbc_incumbents_received =
                            telemetry.cbc_incumbents_received.saturating_add(1);
                        if acc.improved_global {
                            telemetry.cbc_incumbents_accepted =
                                telemetry.cbc_incumbents_accepted.saturating_add(1);
                        }
                        significant = true;
                    }
                }
                if !verified_this_step && let Some(raw_obj) = progress.best_obj {
                    update_raw_best_objective(&mut telemetry.cbc_best_objective, raw_obj);
                }

                // Re-check cancellation and millisecond-accurate time limit AFTER
                // accepting any fresh CBC incumbent (e.g. `stop_on_first_solution` may
                // have just triggered `internal_cancel`) and BEFORE live injection.
                let time_expired = time_limit_ms.is_some_and(|lim| hub.elapsed_ms() >= lim);
                if hub.is_cancelled(cancel) || time_expired {
                    control.stop();
                    stop_requested_at.get_or_insert_with(Instant::now);
                } else if config.cbc_live_injection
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
                final_result = Some(result);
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

    apply_final_cbc_result(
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
    use super::*;
    use collomatique_ir_solver::{
        EpochPlan, HeuristicConfig, IrSolverEvent, SolveStatus, run_cooperative_portfolio,
    };
    use collomatique_model_ir::{
        ExtraDef, IrBuilder, LinPred, ObjectiveWeight, VarKind, lower_to_ilp_problem_with_desc,
    };

    #[test]
    fn compute_residual_time_limit_edge_cases() {
        assert_eq!(
            compute_residual_time_limit(None, 0),
            Some(TimeLimit::none())
        );
        assert_eq!(
            compute_residual_time_limit(None, 123_456),
            Some(TimeLimit::none())
        );

        assert_eq!(compute_residual_time_limit(Some(0), 0), None);
        assert_eq!(compute_residual_time_limit(Some(500), 500), None);
        assert_eq!(compute_residual_time_limit(Some(500), 900), None);

        assert_eq!(
            compute_residual_time_limit(Some(1), 0),
            Some(TimeLimit::seconds(NonZeroU32::new(1).unwrap()))
        );
        assert_eq!(
            compute_residual_time_limit(Some(1_000), 0),
            Some(TimeLimit::seconds(NonZeroU32::new(1).unwrap()))
        );
        assert_eq!(
            compute_residual_time_limit(Some(1_001), 0),
            Some(TimeLimit::seconds(NonZeroU32::new(2).unwrap()))
        );
        assert_eq!(
            compute_residual_time_limit(Some(5_000), 1_500),
            Some(TimeLimit::seconds(NonZeroU32::new(4).unwrap()))
        );
        assert_eq!(
            compute_residual_time_limit(Some(u64::MAX), 0),
            Some(TimeLimit::seconds(NonZeroU32::new(u32::MAX).unwrap()))
        );
    }

    #[test]
    fn cbc_sync_state_enforces_strict_improvement_and_anti_echo() {
        let mut sync = CbcSyncState::new();
        assert_eq!(sync.last_sent_rev, 0);
        assert_eq!(sync.last_cbc_known_obj, None);

        // Before CBC knows any incumbent, any finite objective is strictly better.
        assert!(sync.is_strictly_better_than_cbc(100.0));
        assert!(!sync.is_strictly_better_than_cbc(f64::NAN));
        assert!(!sync.is_strictly_better_than_cbc(f64::INFINITY));

        sync.record_cbc_obj(10.0);
        assert_eq!(sync.last_cbc_known_obj, Some(10.0));

        // Non-finite records are ignored.
        sync.record_cbc_obj(f64::NAN);
        sync.record_cbc_obj(f64::NEG_INFINITY);
        assert_eq!(sync.last_cbc_known_obj, Some(10.0));

        // Worse records do not relax `last_cbc_known_obj`.
        sync.record_cbc_obj(12.0);
        assert_eq!(sync.last_cbc_known_obj, Some(10.0));

        // Equal or within epsilon is NOT strictly better (anti-echo).
        assert!(!sync.is_strictly_better_than_cbc(10.0));
        assert!(!sync.is_strictly_better_than_cbc(10.0 - 0.5 * OBJECTIVE_IMPROVEMENT_EPS));
        assert!(!sync.is_strictly_better_than_cbc(11.0));

        // Strictly below `10.0 - eps` IS accepted.
        assert!(sync.is_strictly_better_than_cbc(10.0 - 10.0 * OBJECTIVE_IMPROVEMENT_EPS));
        assert!(sync.is_strictly_better_than_cbc(9.0));

        sync.record_cbc_obj(9.0);
        assert_eq!(sync.last_cbc_known_obj, Some(9.0));
        assert!(!sync.is_strictly_better_than_cbc(9.0));
        assert!(sync.is_strictly_better_than_cbc(8.5));
    }

    #[test]
    fn cbc_sync_state_counts_cbc_discoveries_while_live_injection_is_in_flight_and_filters_echoes()
    {
        let mut sync = CbcSyncState::new();

        // 1. Initial warm-start at 100.0: echoing 100.0 back from CBC is NOT a CBC discovery.
        sync.record_warm_start_obj(100.0);
        assert_eq!(sync.last_cbc_known_obj, Some(100.0));
        assert_eq!(sync.last_cbc_reported_obj, Some(100.0));
        assert!(!sync.record_cbc_report(100.0, false));

        // 2. CBC finds 80.0 on its own while hub is already at 40.0 -> genuine CBC discovery
        //    (received, not accepted).
        assert!(sync.record_cbc_report(80.0, false));
        assert_eq!(sync.last_cbc_reported_obj, Some(80.0));

        // 3. Host sends live injection at 40.0 (outbound ceiling drops to 40.0, but CBC has
        //    not confirmed 40.0 yet so `last_cbc_reported_obj` stays at 80.0).
        assert!(sync.is_strictly_better_than_cbc(40.0));
        sync.record_live_injection_obj(40.0);
        assert_eq!(sync.last_cbc_known_obj, Some(40.0));
        assert_eq!(sync.last_cbc_reported_obj, Some(80.0));
        assert!(!sync.is_strictly_better_than_cbc(40.0));

        // 4. Before `ColloMailboxHeuristic` runs, CBC's own heuristic discovers 65.0
        //    (strictly better than 80.0, though worse than the in-flight 40.0 injection).
        //    Must be counted as a genuine CBC discovery!
        assert!(sync.record_cbc_report(65.0, false));
        assert_eq!(sync.last_cbc_reported_obj, Some(65.0));

        // 5. `ColloMailboxHeuristic` now accepts 40.0 and CBC echoes 40.0 back -> filtered as echo!
        assert!(!sync.record_cbc_report(40.0, false));
        assert_eq!(sync.last_cbc_reported_obj, Some(40.0));

        // 6. Duplicate Phase D report of 40.0 -> still false.
        assert!(!sync.record_cbc_report(40.0, false));

        // 7. CBC genuinely discovers 32.0 (improves global hub) -> counted as genuine discovery.
        assert!(sync.record_cbc_report(32.0, true));
        assert_eq!(sync.last_cbc_reported_obj, Some(32.0));
        assert_eq!(sync.last_cbc_known_obj, Some(32.0));

        // 8. Duplicate Phase D report of 32.0 -> not double-counted.
        assert!(!sync.record_cbc_report(32.0, false));
    }

    #[test]
    fn try_accept_cbc_solution_counts_intermediate_cbc_discovery_during_in_flight_injection() {
        let model = build_validation_model();
        let plan = EpochPlan::single(&model);
        let (_desc, ilp_map) = lower_to_ilp_problem_with_desc(&model).expect("ILP lowering");

        run_cooperative_portfolio(
            &model,
            &plan,
            &HeuristicConfig::default(),
            0,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| -> Result<(), ()> {
                let mut sync = CbcSyncState::new();
                let mut scratch = evaluator.new_scratch();

                // Warm-start sent at [1, 1, 0] -> obj = 5 + 3 + 2 + 10*1 = 20.0.
                sync.record_warm_start_obj(20.0);

                // Heuristic improves hub straight to optimal [0, 0, 1] -> obj = 6.0 and
                // coordinator queues live injection for 6.0.
                assert!(hub.submit_external_incumbent(&[0, 0, 1], 6.0));
                let injected_opt = select_hub_incumbent_for_injection(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                )
                .expect("expected live injection for obj=6.0");

                // Before CBC's mailbox picks up 6.0, CBC discovers [1, 0, 0] (obj = 8.0) on its own.
                let cbc_mid = ilp_map
                    .reconstruct_ilp_values(&model, evaluator, &[1, 0, 0], &mut scratch)
                    .expect("reconstruct [1, 0, 0]");
                let acc_mid = try_accept_cbc_solution(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &cbc_mid,
                    &mut scratch,
                );
                assert!(acc_mid.verified);
                assert!(!acc_mid.improved_global);
                assert!(
                    acc_mid.is_genuine_cbc_discovery,
                    "CBC discovery (8.0 < warm-start 20.0) while 6.0 injection is in flight must be counted"
                );
                assert_eq!(acc_mid.exact_objective, Some(8.0));

                // Then CBC echoes the injected 6.0 -> must NOT be counted as a CBC discovery.
                let acc_echo = try_accept_cbc_solution(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &injected_opt,
                    &mut scratch,
                );
                assert!(acc_echo.verified);
                assert!(!acc_echo.improved_global);
                assert!(
                    !acc_echo.is_genuine_cbc_discovery,
                    "echo of live-injected 6.0 must be filtered out"
                );
                Ok(())
            },
        )
        .expect("portfolio run succeeded");
    }

    #[test]
    fn handle_subprocess_failure_depends_on_engine_mode() {
        let err = handle_subprocess_failure(EngineMode::CbcOnly, "boom")
            .expect_err("CbcOnly must propagate subprocess failure");
        assert!(
            matches!(err, CooperativeSolveError::SubprocessFailed(ref msg) if msg == "boom"),
            "unexpected error: {err:?}"
        );

        assert!(
            handle_subprocess_failure(EngineMode::HybridCooperative, "transient crash").is_ok()
        );
        assert!(handle_subprocess_failure(EngineMode::HeuristicOnly, "unused").is_ok());
    }

    /// Build a small model with 3 binary variables and a `MaxZero` extra so we can test
    /// validation, exact objective evaluation, ILP reconstruction, and anti-echo.
    fn build_validation_model() -> IrModel<String, String, String, ()> {
        let mut b = IrBuilder::<String, String, String, ()>::new();
        let x0 = b.declare_base_var("x0".into(), VarKind::Bool).unwrap();
        let x1 = b.declare_base_var("x1".into(), VarKind::Bool).unwrap();
        let x2 = b.declare_base_var("x2".into(), VarKind::Bool).unwrap();

        // Constraint: x0 + x1 + x2 >= 1
        let sum = b.lin_expr([(x0.into(), 1), (x1.into(), 1), (x2.into(), 1)], 0);
        b.add_linear_constraint(LinPred::geq(sum, 1), "at_least_one".into());

        // Extra: excess = max(0, x0 + x1 - 1)
        let excess_arg = b.lin_expr([(x0.into(), 1), (x1.into(), 1)], -1);
        let excess = b
            .define_extra("excess".into(), ExtraDef::MaxZero(excess_arg))
            .unwrap();

        // Objective: 5 + 3*x0 + 2*x1 + 1*x2 + 10*excess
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
    fn accept_cbc_solution_validates_and_live_injection_prevents_echo() {
        let model = build_validation_model();
        let plan = EpochPlan::single(&model);
        let (_desc, ilp_map) = lower_to_ilp_problem_with_desc(&model).expect("ILP lowering");
        let num_cols = ilp_map.num_cols();

        let mut events = Vec::new();
        let outcome = run_cooperative_portfolio(
            &model,
            &plan,
            &HeuristicConfig::default(),
            0,
            &CancelToken::new(),
            |ev| events.push(ev),
            |hub, evaluator| -> Result<(), ()> {
                let mut sync = CbcSyncState::new();
                let mut scratch = evaluator.new_scratch();

                // 1. Reject wrong-length ILP vector.
                let rej_len = try_accept_cbc_solution(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &vec![0.0; num_cols + 1],
                    &mut scratch,
                );
                assert!(!rej_len.verified);
                assert!(!rej_len.improved_global);
                assert_eq!(rej_len.exact_objective, None);

                // 2. Reject fractional base variable (0.5).
                let mut bad_frac = vec![0.0; num_cols];
                bad_frac[ilp_map.base_cols()[0]] = 0.5;
                bad_frac[ilp_map.base_cols()[1]] = 1.0;
                assert!(
                    !try_accept_cbc_solution(
                        &model,
                        evaluator,
                        &ilp_map,
                        hub,
                        &mut sync,
                        &bad_frac,
                        &mut scratch,
                    )
                    .verified
                );

                // 3. Reject out-of-bounds base variable (2.0 for Bool).
                let mut bad_oob = vec![0.0; num_cols];
                bad_oob[ilp_map.base_cols()[0]] = 2.0;
                assert!(
                    !try_accept_cbc_solution(
                        &model,
                        evaluator,
                        &ilp_map,
                        hub,
                        &mut sync,
                        &bad_oob,
                        &mut scratch,
                    )
                    .verified
                );

                // 4. Reject infeasible assignment [0, 0, 0] (violates x0+x1+x2 >= 1).
                let bad_infeas = vec![0.0; num_cols];
                assert!(
                    !try_accept_cbc_solution(
                        &model,
                        evaluator,
                        &ilp_map,
                        hub,
                        &mut sync,
                        &bad_infeas,
                        &mut scratch,
                    )
                    .verified
                );
                assert_eq!(sync.last_cbc_known_obj, None);
                assert_eq!(hub.best_revision(), 0);

                // 5. Accept feasible CBC assignment [1, 0, 0] -> obj = 5 + 3 = 8.0.
                let mut cbc_sol_1 = vec![0.0; num_cols];
                cbc_sol_1[ilp_map.base_cols()[0]] = 1.0 - 1e-6; // within integrality tol
                let acc1 = try_accept_cbc_solution(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &cbc_sol_1,
                    &mut scratch,
                );
                assert!(acc1.verified);
                assert!(acc1.improved_global);
                assert_eq!(acc1.exact_objective, Some(8.0));
                assert_eq!(sync.last_cbc_known_obj, Some(8.0));

                // Anti-echo: hub now has rev=1 with obj=8.0, which came from CBC itself.
                // `select_hub_incumbent_for_injection` MUST NOT echo it back to CBC, and
                // must advance `last_sent_rev` so subsequent checks skip the mutex.
                assert!(
                    select_hub_incumbent_for_injection(
                        &model,
                        evaluator,
                        &ilp_map,
                        hub,
                        &mut sync,
                        &mut scratch,
                    )
                    .is_none()
                );
                assert_eq!(sync.last_sent_rev, hub.best_revision());

                // 6. Simulate a heuristic finding a strictly better incumbent [0, 1, 0] -> obj = 7.0.
                assert!(hub.submit_external_incumbent(&[0, 1, 0], 7.0));
                let injected = select_hub_incumbent_for_injection(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                )
                .expect("strictly better hub incumbent must be selected for injection");
                assert_eq!(injected.len(), num_cols);
                assert_eq!(
                    ilp_map.extract_base_values(&model, &injected),
                    Some(vec![0, 1, 0])
                );
                assert_eq!(sync.last_cbc_known_obj, Some(7.0));
                assert_eq!(sync.last_sent_rev, hub.best_revision());

                // Calling again without a newer hub incumbent returns None (no duplicate injection).
                assert!(
                    select_hub_incumbent_for_injection(
                        &model,
                        evaluator,
                        &ilp_map,
                        hub,
                        &mut sync,
                        &mut scratch,
                    )
                    .is_none()
                );

                // 7. Even better incumbent [0, 0, 1] -> obj = 6.0 (optimal).
                assert!(hub.submit_external_incumbent(&[0, 0, 1], 6.0));
                let injected2 = select_hub_incumbent_for_injection(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                )
                .expect("improved incumbent must be injected");
                assert_eq!(
                    ilp_map.extract_base_values(&model, &injected2),
                    Some(vec![0, 0, 1])
                );
                assert_eq!(sync.last_cbc_known_obj, Some(6.0));

                // 8. If CBC echoes obj=6.0 back, candidate is verified feasible (`verified == true`)
                //    but `improved_global == false`, `is_genuine_cbc_discovery == false`,
                //    hub revision does not advance, and no duplicate incumbent is emitted.
                let rev_before_echo = hub.best_revision();
                let echo_acc = try_accept_cbc_solution(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &injected2,
                    &mut scratch,
                );
                assert!(echo_acc.verified);
                assert!(!echo_acc.improved_global);
                assert!(!echo_acc.is_genuine_cbc_discovery);
                assert_eq!(echo_acc.exact_objective, Some(6.0));
                assert_eq!(hub.best_revision(), rev_before_echo);

                Ok(())
            },
        )
        .expect("portfolio run succeeded");

        let best = outcome.best_solution.expect("expected incumbent");
        assert_eq!(best.base_values, vec![0, 0, 1]);
        assert!((best.objective - 6.0).abs() < 1e-9);

        let inc_objs: Vec<f64> = events
            .iter()
            .filter_map(|ev| match ev {
                IrSolverEvent::Incumbent(inc) => Some(inc.objective),
                _ => None,
            })
            .collect();
        assert_eq!(inc_objs, vec![8.0, 7.0, 6.0]);
    }

    #[test]
    fn phase_d_optimal_with_infeasible_or_missing_solution_refuses_exact_proof() {
        let model = build_validation_model();
        let plan = EpochPlan::single(&model);
        let (_desc, ilp_map) = lower_to_ilp_problem_with_desc(&model).expect("ILP lowering");
        let num_cols = ilp_map.num_cols();

        // Subcase 1: hub holds suboptimal heuristic incumbent [1, 0, 0] (obj = 8.0),
        // Phase D receives IlpStatus::Optimal with `solution: None`.
        let tel_events_none: Mutex<Vec<CooperativeEvent>> = Mutex::new(Vec::new());
        let outcome_none = run_cooperative_portfolio(
            &model,
            &plan,
            &HeuristicConfig::default(),
            0,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| -> Result<(), CooperativeSolveError> {
                assert!(hub.submit_external_incumbent(&[1, 0, 0], 8.0));
                let mut sync = CbcSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let mut telemetry = CbcTelemetry::default();
                let emit = |ev: CooperativeEvent| tel_events_none.lock().unwrap().push(ev);
                apply_final_cbc_result(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    EngineMode::HybridCooperative,
                    false,
                    Some(IlpResult {
                        status: IlpStatus::Optimal,
                        obj_value: Some(6.0),
                        best_bound: Some(6.0),
                        node_count: 4,
                        solution: None,
                    }),
                    &mut telemetry,
                    &emit,
                )
            },
        )
        .expect("Phase D must succeed without panicking");

        assert_eq!(
            outcome_none.status,
            SolveStatus::Stopped,
            "missing terminal CBC solution must NOT certify an existing heuristic incumbent as Optimal"
        );
        let best_none = outcome_none
            .best_solution
            .expect("heuristic incumbent preserved");
        assert_eq!(best_none.base_values, vec![1, 0, 0]);
        assert!((best_none.objective - 8.0).abs() < 1e-9);
        assert!(matches!(
            tel_events_none.lock().unwrap().last(),
            Some(CooperativeEvent::CbcStatus(t)) if t.phase == CbcPhase::Done
        ));

        // Subcase 2: hub holds suboptimal heuristic incumbent [1, 0, 0] (obj = 8.0),
        // Phase D receives IlpStatus::Optimal with an infeasible solution ([0, 0, 0]).
        let outcome_infeas = run_cooperative_portfolio(
            &model,
            &plan,
            &HeuristicConfig::default(),
            0,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| -> Result<(), CooperativeSolveError> {
                assert!(hub.submit_external_incumbent(&[1, 0, 0], 8.0));
                let mut sync = CbcSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let mut telemetry = CbcTelemetry::default();
                let emit = |_: CooperativeEvent| {};
                apply_final_cbc_result(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    EngineMode::HybridCooperative,
                    false,
                    Some(IlpResult {
                        status: IlpStatus::Optimal,
                        obj_value: Some(5.0),
                        best_bound: Some(5.0),
                        node_count: 7,
                        solution: Some(vec![0.0; num_cols]), // violates x0+x1+x2 >= 1
                    }),
                    &mut telemetry,
                    &emit,
                )
            },
        )
        .expect("Phase D must succeed without panicking");

        assert_eq!(
            outcome_infeas.status,
            SolveStatus::Stopped,
            "infeasible terminal CBC solution must NOT certify an existing heuristic incumbent as Optimal"
        );
        let best_infeas = outcome_infeas
            .best_solution
            .expect("heuristic incumbent preserved");
        assert_eq!(best_infeas.base_values, vec![1, 0, 0]);
        assert!((best_infeas.objective - 8.0).abs() < 1e-9);
    }

    #[test]
    fn phase_d_optimal_with_verified_tied_solution_records_exact_proof() {
        let model = build_validation_model();
        let plan = EpochPlan::single(&model);
        let (_desc, ilp_map) = lower_to_ilp_problem_with_desc(&model).expect("ILP lowering");

        let outcome = run_cooperative_portfolio(
            &model,
            &plan,
            &HeuristicConfig::default(),
            0,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| -> Result<(), CooperativeSolveError> {
                // Hub already holds the optimal incumbent [0, 0, 1] (obj = 6.0) from heuristic.
                assert!(hub.submit_external_incumbent(&[0, 0, 1], 6.0));
                let mut sync = CbcSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let tied_ilp_sol = ilp_map
                    .reconstruct_ilp_values(&model, evaluator, &[0, 0, 1], &mut scratch)
                    .expect("reconstruct optimal ILP vector");
                let mut telemetry = CbcTelemetry::default();
                let emit = |_: CooperativeEvent| {};

                apply_final_cbc_result(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    EngineMode::HybridCooperative,
                    false,
                    Some(IlpResult {
                        status: IlpStatus::Optimal,
                        obj_value: Some(6.0),
                        best_bound: Some(6.0),
                        node_count: 3,
                        solution: Some(tied_ilp_sol),
                    }),
                    &mut telemetry,
                    &emit,
                )
            },
        )
        .expect("Phase D must succeed");

        assert_eq!(
            outcome.status,
            SolveStatus::Optimal,
            "verified tied terminal CBC solution must record ExactProof::Optimal"
        );
        let best = outcome.best_solution.expect("optimal incumbent present");
        assert_eq!(best.base_values, vec![0, 0, 1]);
        assert!((best.objective - 6.0).abs() < 1e-9);
        assert_eq!(outcome.stats.best_bound, Some(6.0));
        assert_eq!(outcome.stats.exact_nodes, 3);
    }

    #[test]
    fn phase_d_deduplicates_already_known_incumbent_and_filters_sentinels() {
        let model = build_validation_model();
        let plan = EpochPlan::single(&model);
        let (_desc, ilp_map) = lower_to_ilp_problem_with_desc(&model).expect("ILP lowering");

        let recorded: Mutex<Vec<CbcTelemetry>> = Mutex::new(Vec::new());
        let outcome = run_cooperative_portfolio(
            &model,
            &plan,
            &HeuristicConfig::default(),
            0,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| -> Result<(), CooperativeSolveError> {
                let mut sync = CbcSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let opt_ilp_sol = ilp_map
                    .reconstruct_ilp_values(&model, evaluator, &[0, 0, 1], &mut scratch)
                    .expect("reconstruct optimal ILP vector");

                // Simulate Phase C already accepting the optimal solution (obj = 6.0).
                let acc = try_accept_cbc_solution(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &opt_ilp_sol,
                    &mut scratch,
                );
                assert!(acc.is_genuine_cbc_discovery);
                assert!(acc.improved_global);

                let mut telemetry = CbcTelemetry {
                    phase: CbcPhase::Running,
                    cbc_incumbents_received: 1,
                    cbc_incumbents_accepted: 1,
                    cbc_best_objective: acc.exact_objective,
                    ..Default::default()
                };

                // Verify sentinel values and float-noise regressions are ignored by helpers.
                update_dual_bound(&mut telemetry.dual_bound, -1e50);
                update_dual_bound(&mut telemetry.dual_bound, 1e50);
                update_dual_bound(&mut telemetry.dual_bound, f64::NAN);
                assert_eq!(telemetry.dual_bound, None);
                update_raw_best_objective(&mut telemetry.cbc_best_objective, 1e50);
                update_raw_best_objective(
                    &mut telemetry.cbc_best_objective,
                    6.0 - 0.5 * OBJECTIVE_IMPROVEMENT_EPS,
                );
                assert_eq!(telemetry.cbc_best_objective, Some(6.0));

                // Phase D receives the same optimal solution again plus sentinel dual bound.
                let emit = |ev: CooperativeEvent| {
                    if let CooperativeEvent::CbcStatus(t) = ev {
                        recorded.lock().unwrap().push(t);
                    }
                };
                apply_final_cbc_result(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    EngineMode::HybridCooperative,
                    false,
                    Some(IlpResult {
                        status: IlpStatus::Optimal,
                        obj_value: Some(1e50),
                        best_bound: Some(1e50),
                        node_count: 5,
                        solution: Some(opt_ilp_sol),
                    }),
                    &mut telemetry,
                    &emit,
                )
            },
        )
        .expect("Phase D must succeed");

        assert_eq!(outcome.status, SolveStatus::Optimal);
        let statuses = recorded.lock().unwrap();
        let final_tel = statuses.last().expect("expected terminal CbcStatus");
        assert_eq!(final_tel.phase, CbcPhase::Done);
        // No double counting in Phase D for an incumbent already accepted in Phase C.
        assert_eq!(final_tel.cbc_incumbents_received, 1);
        assert_eq!(final_tel.cbc_incumbents_accepted, 1);
        assert_eq!(final_tel.cbc_best_objective, Some(6.0));
        // Sentinel bound 1e50 filtered out.
        assert_eq!(final_tel.dual_bound, None);
        assert_eq!(final_tel.nodes, 5);
    }

    #[test]
    fn phase_d_error_transitions_to_failed_unless_stop_expected() {
        let model = build_validation_model();
        let plan = EpochPlan::single(&model);
        let (_desc, ilp_map) = lower_to_ilp_problem_with_desc(&model).expect("ILP lowering");

        // Case 1: Unexpected IlpStatus::Error in HybridCooperative -> Failed status, Ok(()) fallback.
        let statuses_err: Mutex<Vec<CbcTelemetry>> = Mutex::new(Vec::new());
        let res_err = run_cooperative_portfolio(
            &model,
            &plan,
            &HeuristicConfig::default(),
            0,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| -> Result<(), CooperativeSolveError> {
                let mut sync = CbcSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let mut telemetry = CbcTelemetry {
                    phase: CbcPhase::Running,
                    ..Default::default()
                };
                let emit = |ev: CooperativeEvent| {
                    if let CooperativeEvent::CbcStatus(t) = ev {
                        statuses_err.lock().unwrap().push(t);
                    }
                };
                apply_final_cbc_result(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    EngineMode::HybridCooperative,
                    false,
                    Some(IlpResult {
                        status: IlpStatus::Error,
                        obj_value: None,
                        best_bound: None,
                        node_count: 0,
                        solution: None,
                    }),
                    &mut telemetry,
                    &emit,
                )
            },
        );
        assert!(res_err.is_ok());
        let last_err = statuses_err
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("expected Failed status");
        assert_eq!(last_err.phase, CbcPhase::Failed);
        assert!(last_err.status_detail.is_some());

        // Case 2: IlpStatus::Error when stop_expected == true -> Done status, Ok(()).
        let statuses_stopped: Mutex<Vec<CbcTelemetry>> = Mutex::new(Vec::new());
        let res_stopped = run_cooperative_portfolio(
            &model,
            &plan,
            &HeuristicConfig::default(),
            0,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| -> Result<(), CooperativeSolveError> {
                let mut sync = CbcSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let mut telemetry = CbcTelemetry {
                    phase: CbcPhase::Running,
                    ..Default::default()
                };
                let emit = |ev: CooperativeEvent| {
                    if let CooperativeEvent::CbcStatus(t) = ev {
                        statuses_stopped.lock().unwrap().push(t);
                    }
                };
                apply_final_cbc_result(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    EngineMode::CbcOnly,
                    true,
                    Some(IlpResult {
                        status: IlpStatus::Error,
                        obj_value: None,
                        best_bound: None,
                        node_count: 0,
                        solution: None,
                    }),
                    &mut telemetry,
                    &emit,
                )
            },
        );
        assert!(res_stopped.is_ok());
        let last_stopped = statuses_stopped
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("expected Done status");
        assert_eq!(last_stopped.phase, CbcPhase::Done);

        // Case 3: Unexpected disconnect (`None`) in CbcOnly -> Failed status + SubprocessFailed error.
        let statuses_disc: Mutex<Vec<CbcTelemetry>> = Mutex::new(Vec::new());
        let res_disc = run_cooperative_portfolio(
            &model,
            &plan,
            &HeuristicConfig::default(),
            0,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| -> Result<(), CooperativeSolveError> {
                let mut sync = CbcSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let mut telemetry = CbcTelemetry {
                    phase: CbcPhase::Running,
                    ..Default::default()
                };
                let emit = |ev: CooperativeEvent| {
                    if let CooperativeEvent::CbcStatus(t) = ev {
                        statuses_disc.lock().unwrap().push(t);
                    }
                };
                apply_final_cbc_result(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    EngineMode::CbcOnly,
                    false,
                    None,
                    &mut telemetry,
                    &emit,
                )
            },
        );
        assert!(res_disc.is_err());
        let last_disc = statuses_disc
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("expected Failed status on disconnect");
        assert_eq!(last_disc.phase, CbcPhase::Failed);
    }

    #[test]
    fn coordinator_waiting_warm_start_to_skipped_on_fast_first_solution() {
        use std::path::PathBuf;

        let model = build_validation_model();
        let plan = EpochPlan::single(&model);
        let bogus_engine = EngineExe::Explicit(PathBuf::from(
            "/nonexistent/collomatique-engine-must-never-be-spawned",
        ));

        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(2),
            cbc_warm_start_wait_ms: 2_000,
            ..Default::default()
        };
        cfg.heuristic.stop_on_first_solution = true;
        let slots = cfg.resolve_slots();
        let eff_heur = cfg.effective_heuristic_config(slots);

        let phases: Mutex<Vec<CbcPhase>> = Mutex::new(Vec::new());
        let outcome = run_cooperative_portfolio(
            &model,
            &plan,
            &eff_heur,
            slots.heuristic_workers,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| {
                let emit = |ev: CooperativeEvent| {
                    if let CooperativeEvent::CbcStatus(t) = ev {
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
            vec![CbcPhase::WaitingWarmStart, CbcPhase::Skipped],
            "expected WaitingWarmStart -> Skipped, got {phases:?}"
        );
    }

    #[test]
    fn resolve_cbc_disable_heuristics_policy() {
        // Auto mode (None): disabled only in HybridCooperative with a warm-start.
        assert!(resolve_cbc_disable_heuristics(
            EngineMode::HybridCooperative,
            true,
            None
        ));
        assert!(!resolve_cbc_disable_heuristics(
            EngineMode::HybridCooperative,
            false,
            None
        ));
        assert!(!resolve_cbc_disable_heuristics(
            EngineMode::CbcOnly,
            true,
            None
        ));
        assert!(!resolve_cbc_disable_heuristics(
            EngineMode::CbcOnly,
            false,
            None
        ));
        assert!(!resolve_cbc_disable_heuristics(
            EngineMode::HeuristicOnly,
            true,
            None
        ));

        // Explicit overrides always win.
        assert!(!resolve_cbc_disable_heuristics(
            EngineMode::HybridCooperative,
            true,
            Some(false)
        ));
        assert!(resolve_cbc_disable_heuristics(
            EngineMode::CbcOnly,
            false,
            Some(true)
        ));
    }
}
