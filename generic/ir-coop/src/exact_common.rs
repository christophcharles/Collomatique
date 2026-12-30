//! Coordination helpers for the exact ILP solver worker (`highs_worker.rs`).
//!
//! Strictly independent of `collo-highs`.
//!
//! Provides:
//! - [`ResidualBudget`] (sub-second `f64` seconds for HiGHS);
//! - Phase A: [`run_warm_start_wait`] (warm-start grace window + fast `FirstSolution` skip);
//! - Phase B: [`prepare_exact_problem`] (deferred ILP lowering, residual budget, MIP start
//!   reconstruction, and `exact_disable_heuristics` resolution);
//! - Phase C helpers: [`ExactSyncState`], [`try_accept_exact_solution`],
//!   [`select_hub_incumbent_for_injection`], [`apply_exact_progress`], telemetry/log helpers
//!   preserving the acyclic lock order (`BoundedLogQueue` lock dropped before `on_telemetry`);
//! - Phase D: [`finalize_exact_result`] & [`handle_exact_failure`] (independent solution
//!   verification before certifying [`ExactProof::Optimal`], dual bound/node updates, and
//!   mode-aware error resilience).

use std::collections::VecDeque;
use std::hash::Hash;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use collomatique_ilp::ProblemDesc;
use collomatique_ilp::solvers::StopReason;
use collomatique_ir_solver::{CancelToken, CooperativeHub, ExactProof};
use collomatique_model_ir::{
    CompiledEvaluator, EvalScratch, IlpColumnMap, IrModel, ObjectiveAxisMap,
    lower_to_ilp_problem_with_desc,
};

use crate::config::{CooperativeConfig, EngineMode, resolve_exact_disable_heuristics};
use crate::error::CooperativeSolveError;
use crate::telemetry::{CooperativeEvent, ExactPhase, ExactTelemetry};

pub(crate) use crate::telemetry::{
    BoundedLogQueue, LOG_BATCH_LIMIT, MAX_PENDING_LOG_LINES, is_valid_exact_scalar,
    normalize_exact_log_line,
};

/// Strict improvement epsilon matching `collomatique-ir-solver`.
pub(crate) const OBJECTIVE_IMPROVEMENT_EPS: f64 = 1e-9;

/// Tolerance used to recognize an echo of a warm-start or live-injected objective reported
/// back by an exact solver (covers minor floating-point round-trip noise).
const ECHO_OBJ_TOL: f64 = 1e-6;

/// Maximum number of pending sent objectives retained for live-injection echo filtering.
const MAX_PENDING_SENT_OBJS: usize = 64;

/// Minimum interval (ms) between throttled non-significant `ExactPhase::Running` status updates.
pub(crate) const STATUS_EMIT_INTERVAL_MS: u64 = 100;

/// Hard upper bound on batches drained after solver teardown so final log draining
/// can never loop indefinitely.
pub(crate) const MAX_FINAL_DRAIN_BATCHES: usize = MAX_PENDING_LOG_LINES / LOG_BATCH_LIMIT + 1;

/// Residual wall-clock budget for an exact solver run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResidualBudget {
    /// No wall-clock limit configured.
    Unlimited,
    /// `remaining_ms` milliseconds remain (`0` means the budget is exhausted).
    RemainingMs(u64),
}

impl ResidualBudget {
    /// Compute the residual wall-clock budget given an optional `time_limit_ms` and `elapsed_ms`.
    #[inline]
    pub(crate) fn compute(time_limit_ms: Option<u64>, elapsed_ms: u64) -> Self {
        match time_limit_ms {
            None => Self::Unlimited,
            Some(limit_ms) => Self::RemainingMs(limit_ms.saturating_sub(elapsed_ms)),
        }
    }

    /// Return `true` iff a wall-clock limit is configured and zero milliseconds remain.
    #[inline]
    pub(crate) fn is_exhausted(self) -> bool {
        matches!(self, Self::RemainingMs(0))
    }

    /// Remaining milliseconds (`None` when unlimited).
    #[inline]
    #[allow(dead_code)] // Used in tests and available to backends.
    pub(crate) fn remaining_ms(self) -> Option<u64> {
        match self {
            Self::Unlimited => None,
            Self::RemainingMs(ms) => Some(ms),
        }
    }

    /// Remaining time in sub-second floating-point seconds (`None` when unlimited).
    #[inline]
    pub(crate) fn to_secs_f64(self) -> Option<f64> {
        match self {
            Self::Unlimited => None,
            Self::RemainingMs(ms) => Some(ms as f64 / 1_000.0),
        }
    }
}

/// Outcome of an exact-solver preparation phase (Phase A or Phase B).
#[derive(Debug)]
pub(crate) enum PhaseOutcome<T> {
    /// Phase completed normally; proceed to the next phase with `T`.
    Continue(T),
    /// Solve was already cancelled, finished, or ran out of time budget; exit cleanly
    /// (a terminal [`ExactPhase::Skipped`] status has already been emitted).
    EarlyExit,
}

/// Prepared ILP problem, column map, optional MIP start, resolved solver options, and
/// synchronization state produced by Phase B ([`prepare_exact_problem`]).
pub(crate) struct PreparedExactProblem {
    pub(crate) problem_desc: ProblemDesc,
    pub(crate) ilp_map: IlpColumnMap,
    pub(crate) warm_start: Option<Vec<f64>>,
    pub(crate) disable_heuristics: bool,
    pub(crate) highs_time_limit_secs: Option<f64>,
    pub(crate) sync: ExactSyncState,
    pub(crate) scratch: EvalScratch,
    pub(crate) axis_scratch: Vec<f64>,
}

/// Anti-echo synchronization state between [`CooperativeHub`] and an exact ILP solver.
///
/// Deliberately separates two distinct objective bounds:
/// - `last_exact_known_obj`: best objective already sent to the exact solver (warm-start or
///   live injection) or reported by it, used strictly to avoid re-injecting non-improving
///   incumbents.
/// - `last_exact_reported_obj`: best verified objective actually confirmed at the exact solver
///   (initialized from the initial warm-start if sent, then updated only when the exact solver
///   reports a verified incumbent). Keeping this separate from unconfirmed live injections
///   ensures genuine exact-solver discoveries made *before* an in-flight injection is picked up
///   are still counted in `exact_incumbents_received`, while true echoes matching
///   `pending_sent_objs` are filtered out.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct ExactSyncState {
    pub(crate) last_sent_rev: u64,
    pub(crate) last_exact_known_obj: Option<f64>,
    pub(crate) last_exact_reported_obj: Option<f64>,
    pending_sent_objs: VecDeque<f64>,
}

impl ExactSyncState {
    #[inline]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Record an objective value in `last_exact_known_obj` (monotonically keeping the lowest).
    pub(crate) fn record_exact_obj(&mut self, obj: f64) {
        if !obj.is_finite() {
            return;
        }
        self.last_exact_known_obj = Some(match self.last_exact_known_obj {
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

    /// Record an initial warm-start objective passed to the exact solver at startup.
    ///
    /// Sets both the outbound ceiling and the confirmed exact-solver baseline so a warm-start
    /// echo in Phase C or Phase D is never miscounted as an exact-solver discovery.
    pub(crate) fn record_warm_start_obj(&mut self, obj: f64) {
        if !obj.is_finite() {
            return;
        }
        self.record_exact_obj(obj);
        self.last_exact_reported_obj = Some(match self.last_exact_reported_obj {
            Some(prev) => prev.min(obj),
            None => obj,
        });
        self.push_pending_sent_obj(obj);
    }

    /// Record a live-injected objective sent to the running exact solver.
    ///
    /// Advances `last_exact_known_obj` (preventing duplicate re-injection) and queues `obj`
    /// in `pending_sent_objs` for echo detection without lowering `last_exact_reported_obj`,
    /// so genuine exact-solver discoveries made before the injection is adopted are still counted.
    pub(crate) fn record_live_injection_obj(&mut self, obj: f64) {
        if !obj.is_finite() {
            return;
        }
        self.record_exact_obj(obj);
        self.push_pending_sent_obj(obj);
    }

    /// Record a verified incumbent reported by the exact solver and return `true` iff it
    /// represents a genuinely new exact-solver discovery (rather than an echo of a warm-start /
    /// live-injected incumbent or a duplicate Phase D terminal report).
    pub(crate) fn record_exact_report(&mut self, exact_obj: f64, improved_global: bool) -> bool {
        if !exact_obj.is_finite() {
            return false;
        }
        let matches_pending_sent = !improved_global
            && self
                .pending_sent_objs
                .iter()
                .any(|&sent| (sent - exact_obj).abs() <= ECHO_OBJ_TOL);
        let strictly_improves_reported = self
            .last_exact_reported_obj
            .is_none_or(|prev| exact_obj < prev - OBJECTIVE_IMPROVEMENT_EPS);

        self.record_exact_obj(exact_obj);
        self.last_exact_reported_obj = Some(match self.last_exact_reported_obj {
            Some(prev) => prev.min(exact_obj),
            None => exact_obj,
        });
        // Any sent objective at or above `exact_obj` can no longer be echoed by the solver.
        self.pending_sent_objs
            .retain(|&sent| sent < exact_obj - ECHO_OBJ_TOL);

        improved_global || (!matches_pending_sent && strictly_improves_reported)
    }

    /// Return `true` iff `candidate_obj` is finite and strictly improves upon the exact solver's
    /// best known objective by more than [`OBJECTIVE_IMPROVEMENT_EPS`].
    #[inline]
    pub(crate) fn is_strictly_better_than_exact(&self, candidate_obj: f64) -> bool {
        if !candidate_obj.is_finite() {
            return false;
        }
        match self.last_exact_known_obj {
            Some(known) => candidate_obj < known - OBJECTIVE_IMPROVEMENT_EPS,
            None => true,
        }
    }
}

/// Outcome of validating a candidate exact-solver ILP solution vector via [`CompiledEvaluator`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ExactSolutionAcceptance {
    /// `true` iff the candidate was extracted, verified feasible, and had a finite exact objective.
    pub(crate) verified: bool,
    /// `true` iff the verified candidate strictly improved the global [`CooperativeHub`] incumbent.
    pub(crate) improved_global: bool,
    /// `true` iff the verified candidate is a genuine new exact-solver discovery (not a warm-start
    /// or live-injection echo and not a duplicate of an already-reported exact incumbent).
    pub(crate) is_genuine_exact_discovery: bool,
    /// Exact objective computed by [`CompiledEvaluator`] when `verified == true`.
    pub(crate) exact_objective: Option<f64>,
}

impl ExactSolutionAcceptance {
    pub(crate) const REJECTED: Self = Self {
        verified: false,
        improved_global: false,
        is_genuine_exact_discovery: false,
        exact_objective: None,
    };
}

/// Backend-agnostic mid-solve progress snapshot reported by an exact solver.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ExactProgressUpdate<'a> {
    /// Current dual (lower) bound reported by the exact solver (may be a sentinel or NaN).
    pub(crate) best_bound: f64,
    /// Optional raw primal objective reported by the exact solver.
    pub(crate) best_obj: Option<f64>,
    /// Cumulative branch-and-bound nodes explored so far.
    pub(crate) node_count: u64,
    /// `true` iff `incumbent_solution` holds a freshly discovered incumbent to validate.
    pub(crate) incumbent_is_fresh: bool,
    /// Optional full ILP column vector for the incumbent.
    pub(crate) incumbent_solution: Option<&'a [f64]>,
}

/// Backend-agnostic terminal status reported by an exact ILP solver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExactOutcomeStatus {
    /// Proven globally optimal (subject to independent solution verification in Phase D).
    Optimal,
    /// Proven integer-infeasible.
    Infeasible,
    /// Stopped before proving optimality or infeasibility.
    Stopped(StopReason),
    /// Internal solver error with a diagnostic message.
    Error(String),
}

/// Backend-agnostic terminal result passed into Phase D ([`finalize_exact_result`]).
#[derive(Debug, Clone)]
pub(crate) struct ExactResult {
    pub(crate) status: ExactOutcomeStatus,
    pub(crate) obj_value: Option<f64>,
    pub(crate) best_bound: Option<f64>,
    pub(crate) node_count: u64,
    pub(crate) solution: Option<Vec<f64>>,
}

/// Update `slot` monotonically upward with a valid (finite, non-sentinel) dual bound.
#[inline]
pub(crate) fn update_dual_bound(slot: &mut Option<f64>, candidate: f64) {
    if !is_valid_exact_scalar(candidate) {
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
pub(crate) fn update_verified_best_objective(slot: &mut Option<f64>, exact_obj: f64) {
    if !is_valid_exact_scalar(exact_obj) {
        return;
    }
    match *slot {
        Some(prev) if prev < exact_obj - OBJECTIVE_IMPROVEMENT_EPS => {}
        _ => *slot = Some(exact_obj),
    }
}

/// Update `slot` with a raw exact-solver primal objective, strictly filtering sentinels and
/// avoiding float-noise regressions within `OBJECTIVE_IMPROVEMENT_EPS` of an existing value.
#[inline]
pub(crate) fn update_raw_best_objective(slot: &mut Option<f64>, raw_obj: f64) {
    if !is_valid_exact_scalar(raw_obj) {
        return;
    }
    match *slot {
        Some(prev) if raw_obj >= prev - OBJECTIVE_IMPROVEMENT_EPS => {}
        _ => *slot = Some(raw_obj),
    }
}

/// Stamp `telemetry.elapsed_ms` from `hub` and emit a [`CooperativeEvent::ExactStatus`] snapshot.
pub(crate) fn emit_status(
    telemetry: &mut ExactTelemetry,
    hub: &CooperativeHub<'_>,
    on_telemetry: &(dyn Fn(CooperativeEvent) + Sync),
) {
    telemetry.elapsed_ms = hub.elapsed_ms();
    on_telemetry(CooperativeEvent::ExactStatus(telemetry.clone()));
}

/// Drain a single bounded batch of normalized exact-solver log lines and emit it if non-empty.
///
/// Acquires and releases the leaf `BoundedLogQueue` lock strictly BEFORE invoking `on_telemetry`.
pub(crate) fn drain_one_log_batch(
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
    on_telemetry(CooperativeEvent::ExactLogLines(batch));
    true
}

/// Drain any remaining buffered exact-solver log lines after solver teardown, bounded to
/// [`MAX_FINAL_DRAIN_BATCHES`] batches so termination is strictly finite.
pub(crate) fn drain_remaining_logs_bounded(
    log_queue: &Option<Arc<Mutex<BoundedLogQueue>>>,
    on_telemetry: &(dyn Fn(CooperativeEvent) + Sync),
) {
    for _ in 0..MAX_FINAL_DRAIN_BATCHES {
        if !drain_one_log_batch(log_queue, on_telemetry) {
            break;
        }
    }
}

/// Phase A — Warm-start grace window (`HybridCooperative` only) plus early cancellation and
/// budget exhaustion checks so fast `FirstSolution` runs pay zero ILP lowering overhead.
pub(crate) fn run_warm_start_wait(
    config: &CooperativeConfig,
    hub: &CooperativeHub<'_>,
    cancel: &CancelToken,
    telemetry: &mut ExactTelemetry,
    on_telemetry: &(dyn Fn(CooperativeEvent) + Sync),
) -> PhaseOutcome<()> {
    let time_limit_ms = config.heuristic.time_limit_ms;

    if config.engine_mode == EngineMode::HybridCooperative && config.exact_warm_start_wait_ms > 0 {
        let wait_ms = match time_limit_ms {
            Some(limit_ms) => {
                let remaining = limit_ms.saturating_sub(hub.elapsed_ms());
                if remaining == 0 {
                    telemetry.phase = ExactPhase::Skipped;
                    telemetry.status_detail = Some("Budget temps épuisé".to_string());
                    emit_status(telemetry, hub, on_telemetry);
                    return PhaseOutcome::EarlyExit;
                }
                config.exact_warm_start_wait_ms.min(remaining)
            }
            None => config.exact_warm_start_wait_ms,
        };
        telemetry.phase = ExactPhase::WaitingWarmStart;
        telemetry.status_detail = None;
        emit_status(telemetry, hub, on_telemetry);
        let _ = hub.wait_for_first_incumbent(Duration::from_millis(wait_ms), cancel);
    }

    if hub.is_cancelled(cancel) {
        telemetry.phase = ExactPhase::Skipped;
        telemetry.status_detail = Some("Résolution déjà terminée ou annulée".to_string());
        emit_status(telemetry, hub, on_telemetry);
        return PhaseOutcome::EarlyExit;
    }
    if ResidualBudget::compute(time_limit_ms, hub.elapsed_ms()).is_exhausted() {
        telemetry.phase = ExactPhase::Skipped;
        telemetry.status_detail = Some("Budget temps épuisé".to_string());
        emit_status(telemetry, hub, on_telemetry);
        return PhaseOutcome::EarlyExit;
    }

    PhaseOutcome::Continue(())
}

/// Phase B — Deferred ILP lowering, residual wall-clock budget, initial MIP start
/// reconstruction (capturing the freshest LNS-polished incumbent after lowering completes),
/// and `exact_disable_heuristics` policy resolution.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_exact_problem<B, E, C, O>(
    model: &IrModel<B, E, C, O>,
    evaluator: &CompiledEvaluator<B, C, O>,
    config: &CooperativeConfig,
    hub: &CooperativeHub<'_>,
    cancel: &CancelToken,
    telemetry: &mut ExactTelemetry,
    on_telemetry: &(dyn Fn(CooperativeEvent) + Sync),
) -> Result<PhaseOutcome<PreparedExactProblem>, CooperativeSolveError>
where
    B: Hash + Eq,
    E: Hash + Eq,
{
    let time_limit_ms = config.heuristic.time_limit_ms;

    telemetry.phase = ExactPhase::LoweringIlp;
    telemetry.status_detail = None;
    emit_status(telemetry, hub, on_telemetry);

    let (problem_desc, ilp_map) = match lower_to_ilp_problem_with_desc(model) {
        Ok(pair) => pair,
        Err(err) => {
            telemetry.phase = ExactPhase::Failed;
            telemetry.status_detail = Some(format!("Échec de génération ILP : {err}"));
            emit_status(telemetry, hub, on_telemetry);
            return Err(CooperativeSolveError::IlpLowering(err));
        }
    };

    telemetry.ilp_cols = Some(problem_desc.variables.len());
    telemetry.ilp_rows = Some(problem_desc.constraints.len());

    if hub.is_cancelled(cancel) {
        telemetry.phase = ExactPhase::Skipped;
        telemetry.status_detail = Some("Résolution déjà terminée ou annulée".to_string());
        emit_status(telemetry, hub, on_telemetry);
        return Ok(PhaseOutcome::EarlyExit);
    }

    let budget = ResidualBudget::compute(time_limit_ms, hub.elapsed_ms());
    if budget.is_exhausted() {
        telemetry.phase = ExactPhase::Skipped;
        telemetry.status_detail = Some("Budget temps épuisé".to_string());
        emit_status(telemetry, hub, on_telemetry);
        return Ok(PhaseOutcome::EarlyExit);
    }
    let highs_time_limit_secs = budget.to_secs_f64();

    let mut sync = ExactSyncState::new();
    let mut scratch = evaluator.new_scratch();

    let warm_start = if let Some((rev, base_values, obj)) = hub.snapshot_best() {
        sync.last_sent_rev = rev;
        match ilp_map.reconstruct_ilp_values(model, evaluator, &base_values, &mut scratch) {
            Ok(vec) if vec.iter().all(|v| v.is_finite()) => {
                sync.record_warm_start_obj(obj);
                telemetry.warm_start_sent = true;
                telemetry.warm_start_objective = is_valid_exact_scalar(obj).then_some(obj);
                Some(vec)
            }
            _ => None,
        }
    } else {
        None
    };

    if hub.is_cancelled(cancel) {
        telemetry.phase = ExactPhase::Skipped;
        telemetry.status_detail = Some("Résolution déjà terminée ou annulée".to_string());
        emit_status(telemetry, hub, on_telemetry);
        return Ok(PhaseOutcome::EarlyExit);
    }

    let disable_heuristics = resolve_exact_disable_heuristics(config, warm_start.is_some());

    let axis_scratch = vec![0.0; hub.pareto_axis_map().map_or(0, ObjectiveAxisMap::num_axes)];

    telemetry.phase = ExactPhase::Starting;
    telemetry.status_detail = None;
    emit_status(telemetry, hub, on_telemetry);

    Ok(PhaseOutcome::Continue(PreparedExactProblem {
        problem_desc,
        ilp_map,
        warm_start,
        disable_heuristics,
        highs_time_limit_secs,
        sync,
        scratch,
        axis_scratch,
    }))
}

/// Validate a raw exact-solver ILP solution vector using [`IlpColumnMap`] and
/// [`CompiledEvaluator`] (zero blind trust in solver floats), record its exact objective
/// in `sync`, and submit it (with optional per-axis scores) to [`CooperativeHub`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn try_accept_exact_solution<B, E, C, O>(
    model: &IrModel<B, E, C, O>,
    evaluator: &CompiledEvaluator<B, C, O>,
    ilp_map: &IlpColumnMap,
    hub: &CooperativeHub<'_>,
    sync: &mut ExactSyncState,
    ilp_solution: &[f64],
    scratch: &mut EvalScratch,
    axis_scratch: &mut [f64],
) -> ExactSolutionAcceptance
where
    B: Hash + Eq,
    E: Hash + Eq,
{
    let Some(base_values) = ilp_map.extract_base_values(model, ilp_solution) else {
        return ExactSolutionAcceptance::REJECTED;
    };
    let axis_map = hub.pareto_axis_map();
    let Ok(Some(exact_obj)) =
        evaluator.check_and_eval_objective_with_axes(&base_values, axis_map, axis_scratch, scratch)
    else {
        return ExactSolutionAcceptance::REJECTED;
    };
    if !exact_obj.is_finite() {
        return ExactSolutionAcceptance::REJECTED;
    }
    let improved_global = hub.submit_external_incumbent_with_axes(
        &base_values,
        exact_obj,
        axis_map.map(|_| &*axis_scratch),
    );
    let is_genuine_exact_discovery = sync.record_exact_report(exact_obj, improved_global);
    ExactSolutionAcceptance {
        verified: true,
        improved_global,
        is_genuine_exact_discovery,
        exact_objective: Some(exact_obj),
    }
}

/// Check (lock-free first) whether [`CooperativeHub`] holds a global incumbent strictly
/// better than what the exact solver already knows; if so, reconstruct its full ILP column
/// vector for live injection and update `sync` to prevent echo loops.
pub(crate) fn select_hub_incumbent_for_injection<B, E, C, O>(
    model: &IrModel<B, E, C, O>,
    evaluator: &CompiledEvaluator<B, C, O>,
    ilp_map: &IlpColumnMap,
    hub: &CooperativeHub<'_>,
    sync: &mut ExactSyncState,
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
    if !sync.is_strictly_better_than_exact(best_obj) {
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

/// Apply a mid-solve [`ExactProgressUpdate`] to `hub`, `sync`, and `telemetry`.
///
/// Returns `true` iff a genuinely new exact-solver incumbent discovery occurred during this
/// update (signaling the caller to emit an immediate status snapshot rather than waiting for
/// [`STATUS_EMIT_INTERVAL_MS`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_exact_progress<B, E, C, O>(
    model: &IrModel<B, E, C, O>,
    evaluator: &CompiledEvaluator<B, C, O>,
    ilp_map: &IlpColumnMap,
    hub: &CooperativeHub<'_>,
    sync: &mut ExactSyncState,
    scratch: &mut EvalScratch,
    axis_scratch: &mut [f64],
    telemetry: &mut ExactTelemetry,
    progress: ExactProgressUpdate<'_>,
) -> bool
where
    B: Hash + Eq,
    E: Hash + Eq,
{
    hub.update_dual_bound(progress.best_bound, progress.node_count);

    let mut significant = false;
    telemetry.nodes = telemetry.nodes.max(progress.node_count);
    update_dual_bound(&mut telemetry.dual_bound, progress.best_bound);

    let mut verified_this_step = false;
    if progress.incumbent_is_fresh
        && let Some(sol) = progress.incumbent_solution
    {
        let acc = try_accept_exact_solution(
            model,
            evaluator,
            ilp_map,
            hub,
            sync,
            sol,
            scratch,
            axis_scratch,
        );
        if let Some(exact_obj) = acc.exact_objective {
            update_verified_best_objective(&mut telemetry.exact_best_objective, exact_obj);
            verified_this_step = true;
        }
        if acc.is_genuine_exact_discovery {
            telemetry.exact_incumbents_received =
                telemetry.exact_incumbents_received.saturating_add(1);
            if acc.improved_global {
                telemetry.exact_incumbents_accepted =
                    telemetry.exact_incumbents_accepted.saturating_add(1);
            }
            significant = true;
        }
    }
    if !verified_this_step && let Some(raw_obj) = progress.best_obj {
        update_raw_best_objective(&mut telemetry.exact_best_objective, raw_obj);
    }

    significant
}

/// Handle a runtime failure from the exact solver (HiGHS) according to [`EngineMode`].
///
/// - [`EngineMode::ExactOnly`]: fatal → returns `Err(CooperativeSolveError::ExactSolverFailed(_))`.
/// - [`EngineMode::HybridCooperative`] (or `HeuristicOnly`): logs a warning to `stderr` and
///   returns `Ok(())` so heuristic workers can complete the solve gracefully.
pub(crate) fn handle_exact_failure(
    mode: EngineMode,
    reason: impl Into<String>,
) -> Result<(), CooperativeSolveError> {
    let reason = reason.into();
    match mode {
        EngineMode::ExactOnly => Err(CooperativeSolveError::ExactSolverFailed(reason)),
        EngineMode::HybridCooperative | EngineMode::HeuristicOnly => {
            eprintln!(
                "Warning: HiGHS exact solver failed in cooperative mode (heuristic workers continue): {reason}"
            );
            Ok(())
        }
    }
}

/// Phase D — Validate and apply the terminal [`ExactResult`] from HiGHS to `hub`
/// and emit the terminal [`CooperativeEvent::ExactStatus`] snapshot.
///
/// Soundness invariant: [`ExactProof::Optimal`] is reported ONLY when `result.solution` is
/// `Some` AND independently passes [`try_accept_exact_solution`] (`extract_base_values` +
/// `CompiledEvaluator::is_feasible` + finite `eval_objective`). This prevents a malformed,
/// infeasible, or missing terminal solution from falsely certifying an unrelated suboptimal
/// heuristic incumbent already present in `hub` as globally optimal.
#[allow(clippy::too_many_arguments)]
pub(crate) fn finalize_exact_result<B, E, C, O>(
    model: &IrModel<B, E, C, O>,
    evaluator: &CompiledEvaluator<B, C, O>,
    ilp_map: &IlpColumnMap,
    hub: &CooperativeHub<'_>,
    sync: &mut ExactSyncState,
    scratch: &mut EvalScratch,
    axis_scratch: &mut [f64],
    mode: EngineMode,
    stop_expected: bool,
    final_result: Option<ExactResult>,
    telemetry: &mut ExactTelemetry,
    on_telemetry: &(dyn Fn(CooperativeEvent) + Sync),
) -> Result<(), CooperativeSolveError>
where
    B: Hash + Eq,
    E: Hash + Eq,
{
    let Some(result) = final_result else {
        if stop_expected {
            telemetry.phase = ExactPhase::Done;
            telemetry.status_detail = Some("Arrêté".to_string());
            emit_status(telemetry, hub, on_telemetry);
            return Ok(());
        }
        telemetry.phase = ExactPhase::Failed;
        telemetry.status_detail = Some("Solveur HiGHS déconnecté avant résultat".to_string());
        emit_status(telemetry, hub, on_telemetry);
        return handle_exact_failure(mode, "HiGHS disconnected before returning a result");
    };

    let acc = result
        .solution
        .as_deref()
        .map_or(ExactSolutionAcceptance::REJECTED, |sol| {
            try_accept_exact_solution(
                model,
                evaluator,
                ilp_map,
                hub,
                sync,
                sol,
                scratch,
                axis_scratch,
            )
        });
    let final_solution_verified = acc.verified;

    if acc.is_genuine_exact_discovery {
        telemetry.exact_incumbents_received = telemetry.exact_incumbents_received.saturating_add(1);
        if acc.improved_global {
            telemetry.exact_incumbents_accepted =
                telemetry.exact_incumbents_accepted.saturating_add(1);
        }
    }

    if let Some(exact_obj) = acc.exact_objective {
        update_verified_best_objective(&mut telemetry.exact_best_objective, exact_obj);
    } else if let Some(raw_obj) = result.obj_value {
        update_raw_best_objective(&mut telemetry.exact_best_objective, raw_obj);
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
        ExactOutcomeStatus::Optimal => {
            if final_solution_verified {
                hub.report_exact_proof(ExactProof::Optimal);
                telemetry.status_detail = Some("Optimal prouvé".to_string());
            } else {
                telemetry.status_detail = Some("Terminé (solution non vérifiée)".to_string());
            }
            telemetry.phase = ExactPhase::Done;
            emit_status(telemetry, hub, on_telemetry);
            Ok(())
        }
        ExactOutcomeStatus::Infeasible => {
            hub.report_exact_proof(ExactProof::Infeasible);
            telemetry.phase = ExactPhase::Done;
            telemetry.status_detail = Some("Infaisable prouvé".to_string());
            emit_status(telemetry, hub, on_telemetry);
            Ok(())
        }
        ExactOutcomeStatus::Stopped(stop_reason) => {
            telemetry.phase = ExactPhase::Done;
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
        ExactOutcomeStatus::Error(err_msg) => {
            if stop_expected {
                telemetry.phase = ExactPhase::Done;
                telemetry.status_detail = Some("Arrêté".to_string());
                emit_status(telemetry, hub, on_telemetry);
                Ok(())
            } else {
                telemetry.phase = ExactPhase::Failed;
                telemetry.status_detail = Some("Erreur interne HiGHS".to_string());
                emit_status(telemetry, hub, on_telemetry);
                handle_exact_failure(mode, err_msg)
            }
        }
    }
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

    /// Build a small model with 3 binary variables and a `MaxZero` extra so we can test
    /// validation, exact objective evaluation, ILP reconstruction, progress, and anti-echo.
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
    fn residual_budget_edge_cases() {
        let unlimited = ResidualBudget::compute(None, 0);
        assert_eq!(unlimited, ResidualBudget::Unlimited);
        assert!(!unlimited.is_exhausted());
        assert_eq!(unlimited.remaining_ms(), None);
        assert_eq!(unlimited.to_secs_f64(), None);

        let unlimited_later = ResidualBudget::compute(None, 123_456);
        assert_eq!(unlimited_later, ResidualBudget::Unlimited);
        assert!(!unlimited_later.is_exhausted());
        assert_eq!(unlimited_later.to_secs_f64(), None);

        for (lim, elapsed) in [(0, 0), (500, 500), (500, 900)] {
            let exhausted = ResidualBudget::compute(Some(lim), elapsed);
            assert_eq!(exhausted, ResidualBudget::RemainingMs(0));
            assert!(exhausted.is_exhausted());
            assert_eq!(exhausted.remaining_ms(), Some(0));
            assert_eq!(exhausted.to_secs_f64(), Some(0.0));
        }

        let subsec = ResidualBudget::compute(Some(250), 0);
        assert!(!subsec.is_exhausted());
        assert_eq!(subsec.remaining_ms(), Some(250));
        assert_eq!(subsec.to_secs_f64(), Some(0.25));

        let partial = ResidualBudget::compute(Some(5_000), 1_500);
        assert_eq!(partial.remaining_ms(), Some(3_500));
        assert_eq!(partial.to_secs_f64(), Some(3.5));
    }

    #[test]
    fn exact_sync_state_enforces_strict_improvement_and_anti_echo() {
        let mut sync = ExactSyncState::new();
        assert_eq!(sync.last_sent_rev, 0);
        assert_eq!(sync.last_exact_known_obj, None);

        // Before the exact solver knows any incumbent, any finite objective is strictly better.
        assert!(sync.is_strictly_better_than_exact(100.0));
        assert!(!sync.is_strictly_better_than_exact(f64::NAN));
        assert!(!sync.is_strictly_better_than_exact(f64::INFINITY));

        sync.record_exact_obj(10.0);
        assert_eq!(sync.last_exact_known_obj, Some(10.0));

        // Non-finite records are ignored.
        sync.record_exact_obj(f64::NAN);
        sync.record_exact_obj(f64::NEG_INFINITY);
        assert_eq!(sync.last_exact_known_obj, Some(10.0));

        // Worse records do not relax `last_exact_known_obj`.
        sync.record_exact_obj(12.0);
        assert_eq!(sync.last_exact_known_obj, Some(10.0));

        // Equal or within epsilon is NOT strictly better (anti-echo).
        assert!(!sync.is_strictly_better_than_exact(10.0));
        assert!(!sync.is_strictly_better_than_exact(10.0 - 0.5 * OBJECTIVE_IMPROVEMENT_EPS));
        assert!(!sync.is_strictly_better_than_exact(11.0));

        // Strictly below `10.0 - eps` IS accepted.
        assert!(sync.is_strictly_better_than_exact(10.0 - 10.0 * OBJECTIVE_IMPROVEMENT_EPS));
        assert!(sync.is_strictly_better_than_exact(9.0));

        sync.record_exact_obj(9.0);
        assert_eq!(sync.last_exact_known_obj, Some(9.0));
        assert!(!sync.is_strictly_better_than_exact(9.0));
        assert!(sync.is_strictly_better_than_exact(8.5));
    }

    #[test]
    fn exact_sync_state_counts_discoveries_while_live_injection_is_in_flight_and_filters_echoes() {
        let mut sync = ExactSyncState::new();

        // 1. Initial warm-start at 100.0: echoing 100.0 back is NOT a discovery.
        sync.record_warm_start_obj(100.0);
        assert_eq!(sync.last_exact_known_obj, Some(100.0));
        assert_eq!(sync.last_exact_reported_obj, Some(100.0));
        assert!(!sync.record_exact_report(100.0, false));

        // 2. Exact solver finds 80.0 on its own while hub is already at 40.0 -> genuine discovery
        //    (received, not accepted).
        assert!(sync.record_exact_report(80.0, false));
        assert_eq!(sync.last_exact_reported_obj, Some(80.0));

        // 3. Host sends live injection at 40.0 (outbound ceiling drops to 40.0, but solver has
        //    not confirmed 40.0 yet so `last_exact_reported_obj` stays at 80.0).
        assert!(sync.is_strictly_better_than_exact(40.0));
        sync.record_live_injection_obj(40.0);
        assert_eq!(sync.last_exact_known_obj, Some(40.0));
        assert_eq!(sync.last_exact_reported_obj, Some(80.0));
        assert!(!sync.is_strictly_better_than_exact(40.0));

        // 4. Before injection is adopted, solver discovers 65.0 (strictly better than 80.0,
        //    though worse than the in-flight 40.0 injection) -> counted as genuine discovery.
        assert!(sync.record_exact_report(65.0, false));
        assert_eq!(sync.last_exact_reported_obj, Some(65.0));

        // 5. Solver adopts 40.0 and echoes 40.0 back -> filtered as echo!
        assert!(!sync.record_exact_report(40.0, false));
        assert_eq!(sync.last_exact_reported_obj, Some(40.0));

        // 6. Duplicate Phase D report of 40.0 -> still false.
        assert!(!sync.record_exact_report(40.0, false));

        // 7. Solver genuinely discovers 32.0 (improves global hub) -> counted as genuine discovery.
        assert!(sync.record_exact_report(32.0, true));
        assert_eq!(sync.last_exact_reported_obj, Some(32.0));
        assert_eq!(sync.last_exact_known_obj, Some(32.0));

        // 8. Duplicate Phase D report of 32.0 -> not double-counted.
        assert!(!sync.record_exact_report(32.0, false));
    }

    #[test]
    fn try_accept_exact_solution_counts_intermediate_discovery_during_in_flight_injection() {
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
                let mut sync = ExactSyncState::new();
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

                // Before the exact solver picks up 6.0, it discovers [1, 0, 0] (obj = 8.0) on its own.
                let mid = ilp_map
                    .reconstruct_ilp_values(&model, evaluator, &[1, 0, 0], &mut scratch)
                    .expect("reconstruct [1, 0, 0]");
                let acc_mid = try_accept_exact_solution(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mid,
                    &mut scratch,
                    &mut [],
                );
                assert!(acc_mid.verified);
                assert!(!acc_mid.improved_global);
                assert!(
                    acc_mid.is_genuine_exact_discovery,
                    "discovery (8.0 < warm-start 20.0) while 6.0 injection is in flight must be counted"
                );
                assert_eq!(acc_mid.exact_objective, Some(8.0));

                // Then solver echoes the injected 6.0 -> must NOT be counted as a discovery.
                let acc_echo = try_accept_exact_solution(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &injected_opt,
                    &mut scratch,
                    &mut [],
                );
                assert!(acc_echo.verified);
                assert!(!acc_echo.improved_global);
                assert!(
                    !acc_echo.is_genuine_exact_discovery,
                    "echo of live-injected 6.0 must be filtered out"
                );
                Ok(())
            },
        )
        .expect("portfolio run succeeded");
    }

    #[test]
    fn handle_exact_failure_depends_on_engine_mode() {
        let err = handle_exact_failure(EngineMode::ExactOnly, "boom")
            .expect_err("ExactOnly must propagate exact solver failure");
        assert!(
            matches!(err, CooperativeSolveError::ExactSolverFailed(ref msg) if msg == "boom"),
            "unexpected error: {err:?}"
        );

        assert!(handle_exact_failure(EngineMode::HybridCooperative, "transient crash").is_ok());
        assert!(handle_exact_failure(EngineMode::HeuristicOnly, "unused").is_ok());
    }

    #[test]
    fn accept_exact_solution_validates_and_live_injection_prevents_echo() {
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
                let mut sync = ExactSyncState::new();
                let mut scratch = evaluator.new_scratch();

                // 1. Reject wrong-length ILP vector.
                let rej_len = try_accept_exact_solution(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &vec![0.0; num_cols + 1],
                    &mut scratch,
                    &mut [],
                );
                assert!(!rej_len.verified);
                assert!(!rej_len.improved_global);
                assert_eq!(rej_len.exact_objective, None);

                // 2. Reject fractional base variable (0.5).
                let mut bad_frac = vec![0.0; num_cols];
                bad_frac[ilp_map.base_cols()[0]] = 0.5;
                bad_frac[ilp_map.base_cols()[1]] = 1.0;
                assert!(
                    !try_accept_exact_solution(
                        &model,
                        evaluator,
                        &ilp_map,
                        hub,
                        &mut sync,
                        &bad_frac,
                        &mut scratch,
                        &mut [],
                    )
                    .verified
                );

                // 3. Reject out-of-bounds base variable (2.0 for Bool).
                let mut bad_oob = vec![0.0; num_cols];
                bad_oob[ilp_map.base_cols()[0]] = 2.0;
                assert!(
                    !try_accept_exact_solution(
                        &model,
                        evaluator,
                        &ilp_map,
                        hub,
                        &mut sync,
                        &bad_oob,
                        &mut scratch,
                        &mut [],
                    )
                    .verified
                );

                // 4. Reject infeasible assignment [0, 0, 0] (violates x0+x1+x2 >= 1).
                let bad_infeas = vec![0.0; num_cols];
                assert!(
                    !try_accept_exact_solution(
                        &model,
                        evaluator,
                        &ilp_map,
                        hub,
                        &mut sync,
                        &bad_infeas,
                        &mut scratch,
                        &mut [],
                    )
                    .verified
                );
                assert_eq!(sync.last_exact_known_obj, None);
                assert_eq!(hub.best_revision(), 0);

                // 5. Accept feasible assignment [1, 0, 0] -> obj = 5 + 3 = 8.0.
                let mut sol_1 = vec![0.0; num_cols];
                sol_1[ilp_map.base_cols()[0]] = 1.0 - 1e-6; // within integrality tol
                let acc1 = try_accept_exact_solution(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &sol_1,
                    &mut scratch,
                    &mut [],
                );
                assert!(acc1.verified);
                assert!(acc1.improved_global);
                assert_eq!(acc1.exact_objective, Some(8.0));
                assert_eq!(sync.last_exact_known_obj, Some(8.0));

                // Anti-echo: hub now has rev=1 with obj=8.0, which came from the exact solver.
                // `select_hub_incumbent_for_injection` MUST NOT echo it back, and must advance
                // `last_sent_rev` so subsequent checks skip the mutex.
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
                assert_eq!(sync.last_exact_known_obj, Some(7.0));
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
                assert_eq!(sync.last_exact_known_obj, Some(6.0));

                // 8. If solver echoes obj=6.0 back, candidate is verified feasible (`verified == true`)
                //    but `improved_global == false`, `is_genuine_exact_discovery == false`,
                //    hub revision does not advance, and no duplicate incumbent is emitted.
                let rev_before_echo = hub.best_revision();
                let echo_acc = try_accept_exact_solution(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &injected2,
                    &mut scratch,
                    &mut [],
                );
                assert!(echo_acc.verified);
                assert!(!echo_acc.improved_global);
                assert!(!echo_acc.is_genuine_exact_discovery);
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
    fn apply_exact_progress_updates_bounds_nodes_and_incumbent_counters() {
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
            |hub, evaluator| -> Result<(), ()> {
                let mut sync = ExactSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let mut telemetry = ExactTelemetry {
                    phase: ExactPhase::Running,
                    ..Default::default()
                };

                // 1. Progress without fresh incumbent: updates dual bound, raw obj, and nodes,
                //    ignoring sentinels and returning `significant == false`.
                let sig1 = apply_exact_progress(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    &mut [],
                    &mut telemetry,
                    ExactProgressUpdate {
                        best_bound: 5.5,
                        best_obj: Some(1e50),
                        node_count: 10,
                        incumbent_is_fresh: false,
                        incumbent_solution: None,
                    },
                );
                assert!(!sig1);
                assert_eq!(telemetry.dual_bound, Some(5.5));
                assert_eq!(telemetry.exact_best_objective, None);
                assert_eq!(telemetry.nodes, 10);
                assert_eq!(telemetry.exact_incumbents_received, 0);
                assert_eq!(telemetry.exact_incumbents_accepted, 0);

                // 2. Fresh verified incumbent [1, 0, 0] -> obj = 8.0 improves global hub and
                //    returns `significant == true`.
                let sol_8 = ilp_map
                    .reconstruct_ilp_values(&model, evaluator, &[1, 0, 0], &mut scratch)
                    .expect("reconstruct [1, 0, 0]");
                let sig2 = apply_exact_progress(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    &mut [],
                    &mut telemetry,
                    ExactProgressUpdate {
                        best_bound: 6.0,
                        best_obj: Some(8.000_000_01),
                        node_count: 25,
                        incumbent_is_fresh: true,
                        incumbent_solution: Some(&sol_8),
                    },
                );
                assert!(sig2);
                assert_eq!(telemetry.dual_bound, Some(6.0));
                assert_eq!(telemetry.exact_best_objective, Some(8.0));
                assert_eq!(telemetry.nodes, 25);
                assert_eq!(telemetry.exact_incumbents_received, 1);
                assert_eq!(telemetry.exact_incumbents_accepted, 1);

                // 3. Replaying the same incumbent is not significant and does not double-count,
                //    and a lower node_count / worse bound does not regress telemetry.
                let sig3 = apply_exact_progress(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    &mut [],
                    &mut telemetry,
                    ExactProgressUpdate {
                        best_bound: 5.0,
                        best_obj: Some(8.0),
                        node_count: 15,
                        incumbent_is_fresh: true,
                        incumbent_solution: Some(&sol_8),
                    },
                );
                assert!(!sig3);
                assert_eq!(telemetry.dual_bound, Some(6.0));
                assert_eq!(telemetry.nodes, 25);
                assert_eq!(telemetry.exact_incumbents_received, 1);
                assert_eq!(telemetry.exact_incumbents_accepted, 1);

                // 4. Non-fresh update with valid raw best_obj strictly better than 8.0 updates
                //    `exact_best_objective` cleanly.
                let sig4 = apply_exact_progress(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    &mut [],
                    &mut telemetry,
                    ExactProgressUpdate {
                        best_bound: 6.0,
                        best_obj: Some(7.0),
                        node_count: 30,
                        incumbent_is_fresh: false,
                        incumbent_solution: None,
                    },
                );
                assert!(!sig4);
                assert_eq!(telemetry.exact_best_objective, Some(7.0));
                assert_eq!(telemetry.nodes, 30);

                Ok(())
            },
        )
        .expect("portfolio run succeeded");

        assert_eq!(outcome.stats.best_bound, Some(6.0));
        assert_eq!(outcome.stats.exact_nodes, 30);
        let best = outcome.best_solution.expect("expected hub incumbent");
        assert!((best.objective - 8.0).abs() < 1e-9);
    }

    #[test]
    fn phase_d_optimal_with_infeasible_or_missing_solution_refuses_exact_proof() {
        let model = build_validation_model();
        let plan = EpochPlan::single(&model);
        let (_desc, ilp_map) = lower_to_ilp_problem_with_desc(&model).expect("ILP lowering");
        let num_cols = ilp_map.num_cols();

        // Subcase 1: hub holds suboptimal heuristic incumbent [1, 0, 0] (obj = 8.0),
        // Phase D receives Optimal with `solution: None`.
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
                let mut sync = ExactSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let mut telemetry = ExactTelemetry::default();
                let emit = |ev: CooperativeEvent| tel_events_none.lock().unwrap().push(ev);
                finalize_exact_result(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    &mut [],
                    EngineMode::HybridCooperative,
                    false,
                    Some(ExactResult {
                        status: ExactOutcomeStatus::Optimal,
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
            "missing terminal exact solution must NOT certify an existing heuristic incumbent as Optimal"
        );
        let best_none = outcome_none
            .best_solution
            .expect("heuristic incumbent preserved");
        assert_eq!(best_none.base_values, vec![1, 0, 0]);
        assert!((best_none.objective - 8.0).abs() < 1e-9);
        assert!(matches!(
            tel_events_none.lock().unwrap().last(),
            Some(CooperativeEvent::ExactStatus(t)) if t.phase == ExactPhase::Done
        ));

        // Subcase 2: hub holds suboptimal heuristic incumbent [1, 0, 0] (obj = 8.0),
        // Phase D receives Optimal with an infeasible solution ([0, 0, 0]).
        let outcome_infeas = run_cooperative_portfolio(
            &model,
            &plan,
            &HeuristicConfig::default(),
            0,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| -> Result<(), CooperativeSolveError> {
                assert!(hub.submit_external_incumbent(&[1, 0, 0], 8.0));
                let mut sync = ExactSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let mut telemetry = ExactTelemetry::default();
                let emit = |_: CooperativeEvent| {};
                finalize_exact_result(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    &mut [],
                    EngineMode::HybridCooperative,
                    false,
                    Some(ExactResult {
                        status: ExactOutcomeStatus::Optimal,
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
            "infeasible terminal exact solution must NOT certify an existing heuristic incumbent as Optimal"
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
                let mut sync = ExactSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let tied_ilp_sol = ilp_map
                    .reconstruct_ilp_values(&model, evaluator, &[0, 0, 1], &mut scratch)
                    .expect("reconstruct optimal ILP vector");
                let mut telemetry = ExactTelemetry::default();
                let emit = |_: CooperativeEvent| {};

                finalize_exact_result(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    &mut [],
                    EngineMode::HybridCooperative,
                    false,
                    Some(ExactResult {
                        status: ExactOutcomeStatus::Optimal,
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
            "verified tied terminal exact solution must record ExactProof::Optimal"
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

        let recorded: Mutex<Vec<ExactTelemetry>> = Mutex::new(Vec::new());
        let outcome = run_cooperative_portfolio(
            &model,
            &plan,
            &HeuristicConfig::default(),
            0,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| -> Result<(), CooperativeSolveError> {
                let mut sync = ExactSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let opt_ilp_sol = ilp_map
                    .reconstruct_ilp_values(&model, evaluator, &[0, 0, 1], &mut scratch)
                    .expect("reconstruct optimal ILP vector");

                // Simulate Phase C already accepting the optimal solution (obj = 6.0).
                let acc = try_accept_exact_solution(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &opt_ilp_sol,
                    &mut scratch,
                    &mut [],
                );
                assert!(acc.is_genuine_exact_discovery);
                assert!(acc.improved_global);

                let mut telemetry = ExactTelemetry {
                    phase: ExactPhase::Running,
                    exact_incumbents_received: 1,
                    exact_incumbents_accepted: 1,
                    exact_best_objective: acc.exact_objective,
                    ..Default::default()
                };

                // Verify sentinel values and float-noise regressions are ignored by helpers.
                update_dual_bound(&mut telemetry.dual_bound, -1e50);
                update_dual_bound(&mut telemetry.dual_bound, 1e50);
                update_dual_bound(&mut telemetry.dual_bound, f64::NAN);
                assert_eq!(telemetry.dual_bound, None);
                update_raw_best_objective(&mut telemetry.exact_best_objective, 1e50);
                update_raw_best_objective(
                    &mut telemetry.exact_best_objective,
                    6.0 - 0.5 * OBJECTIVE_IMPROVEMENT_EPS,
                );
                assert_eq!(telemetry.exact_best_objective, Some(6.0));

                // Phase D receives the same optimal solution again plus sentinel dual bound.
                let emit = |ev: CooperativeEvent| {
                    if let CooperativeEvent::ExactStatus(t) = ev {
                        recorded.lock().unwrap().push(t);
                    }
                };
                finalize_exact_result(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    &mut [],
                    EngineMode::HybridCooperative,
                    false,
                    Some(ExactResult {
                        status: ExactOutcomeStatus::Optimal,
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
        let final_tel = statuses.last().expect("expected terminal ExactStatus");
        assert_eq!(final_tel.phase, ExactPhase::Done);
        // No double counting in Phase D for an incumbent already accepted in Phase C.
        assert_eq!(final_tel.exact_incumbents_received, 1);
        assert_eq!(final_tel.exact_incumbents_accepted, 1);
        assert_eq!(final_tel.exact_best_objective, Some(6.0));
        // Sentinel bound 1e50 filtered out.
        assert_eq!(final_tel.dual_bound, None);
        assert_eq!(final_tel.nodes, 5);
    }

    #[test]
    fn phase_d_error_transitions_to_failed_unless_stop_expected() {
        let model = build_validation_model();
        let plan = EpochPlan::single(&model);
        let (_desc, ilp_map) = lower_to_ilp_problem_with_desc(&model).expect("ILP lowering");

        // Case 1: Unexpected Error in HybridCooperative -> Failed status, Ok(()) fallback.
        let statuses_err: Mutex<Vec<ExactTelemetry>> = Mutex::new(Vec::new());
        let res_err = run_cooperative_portfolio(
            &model,
            &plan,
            &HeuristicConfig::default(),
            0,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| -> Result<(), CooperativeSolveError> {
                let mut sync = ExactSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let mut telemetry = ExactTelemetry {
                    phase: ExactPhase::Running,
                    ..Default::default()
                };
                let emit = |ev: CooperativeEvent| {
                    if let CooperativeEvent::ExactStatus(t) = ev {
                        statuses_err.lock().unwrap().push(t);
                    }
                };
                finalize_exact_result(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    &mut [],
                    EngineMode::HybridCooperative,
                    false,
                    Some(ExactResult {
                        status: ExactOutcomeStatus::Error("internal error".into()),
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
        assert_eq!(last_err.phase, ExactPhase::Failed);
        assert!(last_err.status_detail.is_some());

        // Case 2: Error when stop_expected == true -> Done status, Ok(()).
        let statuses_stopped: Mutex<Vec<ExactTelemetry>> = Mutex::new(Vec::new());
        let res_stopped = run_cooperative_portfolio(
            &model,
            &plan,
            &HeuristicConfig::default(),
            0,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| -> Result<(), CooperativeSolveError> {
                let mut sync = ExactSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let mut telemetry = ExactTelemetry {
                    phase: ExactPhase::Running,
                    ..Default::default()
                };
                let emit = |ev: CooperativeEvent| {
                    if let CooperativeEvent::ExactStatus(t) = ev {
                        statuses_stopped.lock().unwrap().push(t);
                    }
                };
                finalize_exact_result(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    &mut [],
                    EngineMode::ExactOnly,
                    true,
                    Some(ExactResult {
                        status: ExactOutcomeStatus::Error("stopped".into()),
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
        assert_eq!(last_stopped.phase, ExactPhase::Done);

        // Case 3: Unexpected disconnect (`None`) in ExactOnly -> Failed status + ExactSolverFailed error.
        let statuses_disc: Mutex<Vec<ExactTelemetry>> = Mutex::new(Vec::new());
        let res_disc = run_cooperative_portfolio(
            &model,
            &plan,
            &HeuristicConfig::default(),
            0,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| -> Result<(), CooperativeSolveError> {
                let mut sync = ExactSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let mut telemetry = ExactTelemetry {
                    phase: ExactPhase::Running,
                    ..Default::default()
                };
                let emit = |ev: CooperativeEvent| {
                    if let CooperativeEvent::ExactStatus(t) = ev {
                        statuses_disc.lock().unwrap().push(t);
                    }
                };
                finalize_exact_result(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &mut scratch,
                    &mut [],
                    EngineMode::ExactOnly,
                    false,
                    None,
                    &mut telemetry,
                    &emit,
                )
            },
        );
        assert!(matches!(
            res_disc,
            Err(collomatique_ir_solver::CooperativeError::External(
                CooperativeSolveError::ExactSolverFailed(_)
            ))
        ));
        let last_disc = statuses_disc
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("expected Failed status on disconnect");
        assert_eq!(last_disc.phase, ExactPhase::Failed);
    }

    #[test]
    fn try_accept_exact_solution_captures_external_exact_axis_champion_in_pareto() {
        use collomatique_ir_solver::{
            IncumbentSource, ParetoPlan, ParetoRole, run_cooperative_portfolio_with_pareto,
        };
        use collomatique_model_ir::{IrBuilder, LinPred, ObjectiveWeight, VarKind};

        // 3 binary vars, x0 + x1 + x2 >= 1:
        // - Axis 0 (tag 0): 10*x0 + 2*x1 + 1*x2
        // - Axis 1 (tag 1): 1*x0 + 10*x1 + 4*x2
        // Solutions:
        // - [0, 0, 1]: axis0 = 1, axis1 = 4, total = 5 (GlobalBest!)
        // - [1, 0, 0]: axis0 = 10, axis1 = 1, total = 11 (worse scalar, strictly better on Axis 1!)
        let mut b = IrBuilder::<String, String, String, usize>::new();
        let x0 = b.declare_base_var("x0".into(), VarKind::Bool).unwrap();
        let x1 = b.declare_base_var("x1".into(), VarKind::Bool).unwrap();
        let x2 = b.declare_base_var("x2".into(), VarKind::Bool).unwrap();
        let sum = b.lin_expr([(x0.into(), 1), (x1.into(), 1), (x2.into(), 1)], 0);
        b.add_linear_constraint(LinPred::geq(sum, 1), "at_least_one".into());
        let obj0 = b.lin_expr([(x0.into(), 10), (x1.into(), 2), (x2.into(), 1)], 0);
        let obj1 = b.lin_expr([(x0.into(), 1), (x1.into(), 10), (x2.into(), 4)], 0);
        b.add_objective_tagged(ObjectiveWeight::ONE, obj0, 0usize);
        b.add_objective_tagged(ObjectiveWeight::ONE, obj1, 1usize);
        let model = b.build().expect("valid bi-criteria model");

        let plan = EpochPlan::single(&model);
        let pareto_plan = ParetoPlan::from_model(&model, 2, |&tag| Some(tag));
        let (_desc, ilp_map) = lower_to_ilp_problem_with_desc(&model).expect("ILP lowering");

        let outcome = run_cooperative_portfolio_with_pareto(
            &model,
            &plan,
            Some(&pareto_plan),
            &HeuristicConfig::default(),
            0,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| -> Result<(), ()> {
                let axis_map = hub
                    .pareto_axis_map()
                    .expect("hub must expose active pareto_axis_map");
                assert_eq!(axis_map.num_axes(), 2);

                let mut sync = ExactSyncState::new();
                let mut scratch = evaluator.new_scratch();
                let mut axis_scratch = vec![0.0; axis_map.num_axes()];

                // 1. Accept global scalar optimum [0, 0, 1] (obj = 5, axes = [1, 4]).
                let opt_ilp = ilp_map
                    .reconstruct_ilp_values(&model, evaluator, &[0, 0, 1], &mut scratch)
                    .expect("reconstruct [0, 0, 1]");
                let acc_opt = try_accept_exact_solution(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &opt_ilp,
                    &mut scratch,
                    &mut axis_scratch,
                );
                assert!(acc_opt.verified);
                assert!(acc_opt.improved_global);
                assert_eq!(acc_opt.exact_objective, Some(5.0));

                // 2. Accept worse-scalar Axis 1 champion [1, 0, 0] (obj = 11, axes = [10, 1]).
                //    Must NOT improve global best, yet MUST enter ParetoFront as ExternalExact!
                let champ_ilp = ilp_map
                    .reconstruct_ilp_values(&model, evaluator, &[1, 0, 0], &mut scratch)
                    .expect("reconstruct [1, 0, 0]");
                let acc_champ = try_accept_exact_solution(
                    &model,
                    evaluator,
                    &ilp_map,
                    hub,
                    &mut sync,
                    &champ_ilp,
                    &mut scratch,
                    &mut axis_scratch,
                );
                assert!(acc_champ.verified);
                assert!(!acc_champ.improved_global);
                assert_eq!(acc_champ.exact_objective, Some(11.0));
                Ok(())
            },
        )
        .expect("cooperative pareto run succeeded");

        let archive = &outcome.pareto_archive;
        assert_eq!(archive.len(), 2);
        assert_eq!(archive.solutions[0].role, ParetoRole::GlobalBest);
        assert_eq!(archive.solutions[0].base_values, vec![0, 0, 1]);
        assert_eq!(archive.solutions[0].axis_scores, vec![1.0, 4.0]);
        assert_eq!(archive.solutions[0].source, IncumbentSource::ExternalExact);

        assert_eq!(
            archive.solutions[1].role,
            ParetoRole::AxisChampion { axes: vec![1] }
        );
        assert_eq!(archive.solutions[1].base_values, vec![1, 0, 0]);
        assert_eq!(archive.solutions[1].axis_scores, vec![10.0, 1.0]);
        assert_eq!(archive.solutions[1].source, IncumbentSource::ExternalExact);
    }
}
