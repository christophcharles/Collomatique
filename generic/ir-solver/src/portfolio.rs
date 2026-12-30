//! Cooperative multi-seed portfolio solver over shared read-only compiled IR artifacts.
//!
//! Native-only (`#[cfg(not(target_arch = "wasm32"))]`), pure Rust, zero extra crate
//! dependencies (uses `std::thread::scope` and `std::sync`).
//!
//! # Lock Hierarchy
//! [`SharedEliteHub`] enforces a strict lock acquisition order to prevent deadlocks
//! and guarantee strictly decreasing [`IrSolverEvent::Incumbent`] emission without ever
//! holding the state mutex across user callbacks:
//!
//! 1. `emitter` (outer lock) -> `state` (inner lock) -> drop `state` -> `(emitter.on_event)(...)` -> drop `emitter`.
//! 2. Pure state operations (`finish_worker`, `sync_elites_into`, `record_pareto_candidate`) acquire ONLY `state`.
//! 3. Fast checks (`best_revision`, `is_internal_cancelled`, `cancel_siblings`) are lock-free atomics.

use std::any::Any;
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use collomatique_model_ir::{CompiledEvaluator, IrModel, ObjectiveAxisMap};

use crate::clock::MonotonicClock;
use crate::lns::ElitePool;
use crate::pareto::{ParetoConfig, ParetoFront, ParetoPlan, is_pareto_active};
use crate::propagator::Propagator;
use crate::search::{OBJECTIVE_IMPROVEMENT_EPS, PreparedProblem, SearchEngine};
use crate::types::{
    BaseVarVisualState, CancelToken, CooperativeError, EpochPlan, ExactProof, HeuristicConfig,
    IncumbentSolution, IncumbentSource, IrSolverEvent, SolveError, SolveOutcome, SolveStatus,
    SolverPhase, SolverStats, VisualSnapshot,
};

/// Minimum interval between synthesized `VisualSnapshot`s emitted from `update_dual_bound`
/// when `heuristic_workers == 0` (~10 Hz).
const EXTERNAL_SNAPSHOT_INTERVAL_MS: u64 = 100;

/// Absolute magnitude threshold above which exact-solver dual bounds are treated as
/// uninitialized sentinels (e.g. `±1e50`) and ignored.
const DUAL_BOUND_SENTINEL_LIMIT: f64 = 1e30;

/// Maximum per-slice sleep inside [`CooperativeHub::wait_for_first_incumbent`] so external
/// `CancelToken` requests wake the caller promptly without busy-spinning.
const WAIT_POLL_SLICE: Duration = Duration::from_millis(50);

/// Golden-ratio odd mixer used for deterministic per-worker seed derivation.
pub const PORTFOLIO_SEED_MIX: u64 = 0x9E37_79B9_7F4A_7C15;

/// Deterministically derive worker `worker_id`'s PRNG seed from `base_seed`.
///
/// Worker `0` preserves `base_seed` unchanged.
#[inline]
pub const fn derive_worker_seed(base_seed: u64, worker_id: usize) -> u64 {
    base_seed ^ (worker_id as u64).wrapping_mul(PORTFOLIO_SEED_MIX)
}

/// Derive a diversified [`HeuristicConfig`] for worker `worker_id` using a 4-way profile:
///
/// - `worker_id % 4 == 0`: reference profile (same parameters as `base`, derived seed);
/// - `worker_id % 4 == 1`: slightly higher constructive `initial_noise` (`+0.03`, capped at `base.initial_noise.max(0.45)`);
/// - `worker_id % 4 == 2`: wider `lns_repair_backtrack_budget` (`×1.5`, at least `+1`, saturating);
/// - `worker_id % 4 == 3`: tighter `epoch_backtrack_budget` (`×0.75`, at least `1`, overflow-safe via `u128`).
pub fn diversify_worker_config(base: &HeuristicConfig, worker_id: usize) -> HeuristicConfig {
    let mut cfg = base.clone();
    cfg.seed = derive_worker_seed(base.seed, worker_id);
    match worker_id % 4 {
        0 => {}
        1 => {
            let cap = base.initial_noise.max(0.45);
            cfg.initial_noise = (base.initial_noise + 0.03).min(cap);
        }
        2 => {
            let widened = ((base.lns_repair_backtrack_budget as u128) * 3) / 2;
            let min_widened = base.lns_repair_backtrack_budget.saturating_add(1);
            let widened_u64 = u64::try_from(widened).unwrap_or(u64::MAX);
            cfg.lns_repair_backtrack_budget = widened_u64.max(min_widened);
        }
        3 => {
            let tightened = ((base.epoch_backtrack_budget as u128) * 3) / 4;
            cfg.epoch_backtrack_budget = u64::try_from(tightened).unwrap_or(u64::MAX).max(1);
        }
        _ => unreachable!(),
    }
    cfg
}

struct EventEmitter<'a> {
    on_event: &'a mut (dyn FnMut(IrSolverEvent) + Send),
    last_emitted_best_obj: Option<f64>,
    last_external_snapshot_ms: Option<u64>,
    last_pareto_emit_ms: Option<u64>,
    last_emitted_pareto_rev: u64,
    pareto_ever_emitted: bool,
}

struct HubState {
    best_solution: Option<IncumbentSolution>,
    best_revision: u64,
    first_solution_ms: Option<u64>,
    best_bound: Option<f64>,
    exact_nodes: u64,
    external_solutions_found: u64,
    rejected_better_external: bool,
    proven_status: Option<ExactProof>,
    leader_worker: usize,
    shared_pool: ElitePool,
    pareto_front: Option<ParetoFront>,
    root_fixed_mask: Vec<bool>,
    num_base_vars: usize,
    epoch_meta: Vec<(String, Option<usize>)>,
    worker_stats: Vec<SolverStats>,
    original_constraints: usize,
    presolved_constraints: usize,
    last_relayed_snapshot: Option<VisualSnapshot>,
    last_worker_snapshots: Vec<Option<VisualSnapshot>>,
    final_worker_snapshots: Vec<Option<VisualSnapshot>>,
}

impl HubState {
    #[allow(clippy::too_many_arguments)]
    fn new(
        num_workers: usize,
        num_base_vars: usize,
        total_free_vars: usize,
        elite_pool_capacity: usize,
        root_fixed_mask: Vec<bool>,
        epoch_meta: Vec<(String, Option<usize>)>,
        original_constraints: usize,
        presolved_constraints: usize,
        pareto_front: Option<ParetoFront>,
    ) -> Self {
        debug_assert_eq!(root_fixed_mask.len(), num_base_vars);
        let mut worker_stats = Vec::with_capacity(num_workers);
        for _ in 0..num_workers {
            worker_stats.push(SolverStats {
                original_constraints,
                presolved_constraints,
                ..Default::default()
            });
        }
        Self {
            best_solution: None,
            best_revision: 0,
            first_solution_ms: None,
            best_bound: None,
            exact_nodes: 0,
            external_solutions_found: 0,
            rejected_better_external: false,
            proven_status: None,
            leader_worker: 0,
            shared_pool: ElitePool::with_capacity(
                elite_pool_capacity,
                num_base_vars,
                total_free_vars,
            ),
            pareto_front,
            root_fixed_mask,
            num_base_vars,
            epoch_meta,
            worker_stats,
            original_constraints,
            presolved_constraints,
            last_relayed_snapshot: None,
            last_worker_snapshots: vec![None; num_workers],
            final_worker_snapshots: vec![None; num_workers],
        }
    }

    #[inline]
    fn best_objective(&self) -> Option<f64> {
        self.best_solution.as_ref().map(|s| s.objective)
    }

    fn aggregated_stats(&self, elapsed_ms: u64) -> SolverStats {
        let mut agg = SolverStats {
            elapsed_ms,
            first_solution_ms: self.first_solution_ms,
            best_objective: self.best_objective(),
            best_bound: self.best_bound,
            exact_nodes: self.exact_nodes,
            solutions_found: self.external_solutions_found,
            original_constraints: self.original_constraints,
            presolved_constraints: self.presolved_constraints,
            current_objective: self
                .worker_stats
                .get(self.leader_worker)
                .and_then(|s| s.current_objective)
                .or_else(|| self.best_objective()),
            ..Default::default()
        };

        for ws in &self.worker_stats {
            agg.nodes = agg.nodes.saturating_add(ws.nodes);
            agg.backtracks = agg.backtracks.saturating_add(ws.backtracks);
            agg.propagations = agg.propagations.saturating_add(ws.propagations);
            agg.restarts = agg.restarts.saturating_add(ws.restarts);
            agg.inter_epoch_rollbacks = agg
                .inter_epoch_rollbacks
                .saturating_add(ws.inter_epoch_rollbacks);
            agg.solutions_found = agg.solutions_found.saturating_add(ws.solutions_found);
            agg.lns_iterations = agg.lns_iterations.saturating_add(ws.lns_iterations);
            agg.lns_improvements = agg.lns_improvements.saturating_add(ws.lns_improvements);
            agg.max_epoch_reached = agg.max_epoch_reached.max(ws.max_epoch_reached);
        }

        agg
    }

    /// Synthesize a [`VisualSnapshot`] directly from hub state without requiring a
    /// [`crate::compile::CompiledProblem`] (used as fallback in `finalize` and for live
    /// minimap updates when `heuristic_workers == 0`).
    fn synthesize_snapshot(
        &self,
        best_solution: Option<&IncumbentSolution>,
        stats: &SolverStats,
    ) -> VisualSnapshot {
        let num_base = self.num_base_vars;
        let base_states = if let Some(best) = best_solution {
            let mut states = Vec::with_capacity(num_base);
            for (i, &v) in best.base_values.iter().enumerate().take(num_base) {
                let is_root_fixed = self.root_fixed_mask.get(i).copied().unwrap_or(false);
                states.push(match (is_root_fixed, v > 0) {
                    (true, true) => BaseVarVisualState::FixedRootPositive,
                    (true, false) => BaseVarVisualState::FixedRootZero,
                    (false, true) => BaseVarVisualState::Positive,
                    (false, false) => BaseVarVisualState::Zero,
                });
            }
            states.resize(num_base, BaseVarVisualState::Unassigned);
            states
        } else {
            vec![BaseVarVisualState::Unassigned; num_base]
        };

        let num_epochs = self.epoch_meta.len();
        let (current_epoch, current_visual_week, current_epoch_label) = if num_epochs == 0 {
            (0, None, String::new())
        } else {
            let ep = stats.max_epoch_reached.min(num_epochs - 1);
            (ep, self.epoch_meta[ep].1, self.epoch_meta[ep].0.clone())
        };

        VisualSnapshot {
            base_states,
            current_epoch,
            num_epochs,
            current_visual_week,
            current_epoch_label,
            conflict_vars: Vec::new(),
            phase: if stats.lns_iterations > 0 {
                SolverPhase::Lns
            } else {
                SolverPhase::Constructive
            },
            stats: stats.clone(),
            worker_id: None,
            worker_stats: None,
        }
    }
}

/// Internal object-safe bridge allowing `PortfolioWorker<'a>` (and `SearchEngine<'a, ...>`)
/// to remain covariant in `'a` without coupling to `SharedEliteHub`'s invariant callback lifetime.
pub(crate) trait PortfolioHub: Sync {
    fn best_revision(&self) -> u64;
    fn is_internal_cancelled(&self) -> bool;
    fn cancel_siblings(&self);
    #[allow(clippy::too_many_arguments)]
    fn publish_incumbent(
        &self,
        worker_id: usize,
        values: &[i64],
        obj: f64,
        axis_scores: Option<&[f64]>,
        root_fixed_mask: &[bool],
        stats: &SolverStats,
    ) -> (bool, u64, u64);
    fn record_pareto_candidate(
        &self,
        worker_id: usize,
        values: &[i64],
        obj: f64,
        axis_scores: &[f64],
        found_at_ms: u64,
    );
    fn relay_snapshot(&self, worker_id: usize, snap: VisualSnapshot, stats: &SolverStats);
    fn finish_worker(
        &self,
        worker_id: usize,
        stats: &SolverStats,
        final_snap: Option<VisualSnapshot>,
    );
    fn sync_elites_into(
        &self,
        local_pool: &mut ElitePool,
        root_fixed_mask: &[bool],
        local_best: &mut Option<IncumbentSolution>,
        local_stats: &mut SolverStats,
    ) -> (bool, u64);
}

/// Thread-safe cooperative elite pool, global incumbent serializer, and multi-worker snapshot relay.
pub(crate) struct SharedEliteHub<'a> {
    emitter: Mutex<EventEmitter<'a>>,
    state: Mutex<HubState>,
    best_condvar: Condvar,
    best_revision: AtomicU64,
    pareto_dirty: AtomicBool,
    pareto_emit_interval_ms: u64,
    pareto_axis_map: Option<&'a ObjectiveAxisMap>,
    internal_cancel: CancelToken,
    start_clock: MonotonicClock,
    stop_on_first_solution: bool,
    heuristic_workers: usize,
}

impl<'a> SharedEliteHub<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        on_event: &'a mut (dyn FnMut(IrSolverEvent) + Send),
        heuristic_workers: usize,
        num_base_vars: usize,
        total_free_vars: usize,
        elite_pool_capacity: usize,
        root_fixed_mask: Vec<bool>,
        epoch_meta: Vec<(String, Option<usize>)>,
        original_constraints: usize,
        presolved_constraints: usize,
        start_clock: MonotonicClock,
        stop_on_first_solution: bool,
        pareto_plan: Option<&'a ParetoPlan>,
        pareto_config: &ParetoConfig,
    ) -> Self {
        let active_pareto_plan = if pareto_config.enabled && !stop_on_first_solution {
            pareto_plan.filter(|p| p.is_meaningful())
        } else {
            None
        };
        let pareto_front = active_pareto_plan.map(|p| ParetoFront::new(p, pareto_config.clone()));
        let pareto_axis_map = active_pareto_plan.map(ParetoPlan::axis_map);

        Self {
            emitter: Mutex::new(EventEmitter {
                on_event,
                last_emitted_best_obj: None,
                last_external_snapshot_ms: None,
                last_pareto_emit_ms: None,
                last_emitted_pareto_rev: 0,
                pareto_ever_emitted: false,
            }),
            state: Mutex::new(HubState::new(
                heuristic_workers,
                num_base_vars,
                total_free_vars,
                elite_pool_capacity,
                root_fixed_mask,
                epoch_meta,
                original_constraints,
                presolved_constraints,
                pareto_front,
            )),
            best_condvar: Condvar::new(),
            best_revision: AtomicU64::new(0),
            pareto_dirty: AtomicBool::new(false),
            pareto_emit_interval_ms: pareto_config.emit_interval_ms,
            pareto_axis_map,
            internal_cancel: CancelToken::new(),
            start_clock,
            stop_on_first_solution,
            heuristic_workers,
        }
    }

    /// Emit a throttled [`IrSolverEvent::ParetoArchive`] while reusing the ALREADY-HELD `emitter`
    /// mutex guard (never re-acquires `self.emitter.lock()`).
    ///
    /// Preserves strict lock order (`emitter -> state -> drop(state) -> on_event`) and clears
    /// `self.pareto_dirty` strictly inside `self.state` so no concurrent worker insertion can be
    /// lost.
    fn maybe_emit_pareto_archive_locked(&self, emitter: &mut EventEmitter<'a>, force: bool) {
        if !force && !self.pareto_dirty.load(Ordering::Acquire) {
            return;
        }
        let now_ms = self.start_clock.elapsed_ms();
        if !force
            && emitter
                .last_pareto_emit_ms
                .is_some_and(|prev| now_ms.saturating_sub(prev) < self.pareto_emit_interval_ms)
        {
            return;
        }
        let maybe_archive = {
            let state = self.lock_state();
            self.pareto_dirty.store(false, Ordering::Release);
            state.pareto_front.as_ref().and_then(|front| {
                let rev = front.revision();
                if rev != emitter.last_emitted_pareto_rev {
                    Some((rev, front.build_curated_archive()))
                } else {
                    None
                }
            })
        };
        // `state` is dropped strictly BEFORE `(emitter.on_event)(...)`.
        if let Some((rev, archive)) = maybe_archive
            && (archive.solutions.len() >= 2 || emitter.pareto_ever_emitted)
        {
            emitter.last_pareto_emit_ms = Some(now_ms);
            emitter.last_emitted_pareto_rev = rev;
            emitter.pareto_ever_emitted = true;
            (emitter.on_event)(IrSolverEvent::ParetoArchive(archive));
        }
    }

    #[inline]
    fn lock_state(&self) -> std::sync::MutexGuard<'_, HubState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Belt-and-suspenders check before emitting final `Snapshot`/`Finished`: if the latest
    /// global incumbent has not yet been emitted, emit it now while holding only `emitter`.
    fn emit_latest_incumbent_if_newer(&self) {
        let Ok(mut emitter) = self.emitter.lock() else {
            self.cancel_siblings();
            return;
        };
        let to_emit = {
            let state = self.lock_state();
            state.best_solution.as_ref().and_then(|best| {
                let newer = emitter
                    .last_emitted_best_obj
                    .is_none_or(|prev| best.objective < prev - OBJECTIVE_IMPROVEMENT_EPS);
                if newer { Some(best.clone()) } else { None }
            })
        };
        if let Some(inc) = to_emit {
            emitter.last_emitted_best_obj = Some(inc.objective);
            (emitter.on_event)(IrSolverEvent::Incumbent(inc));
        }
    }

    /// Finalize on the calling thread after all scoped workers have joined: emit any pending
    /// incumbent, emit the final curated `ParetoArchive` (strictly before final snapshots),
    /// stamp aggregated stats onto each worker's final snapshot (leader last), emit
    /// final `Snapshot`s and `Finished`, and return the terminal [`SolveOutcome`].
    fn finalize(self, outcomes: &[WorkerRunResult], stop_on_first_solution: bool) -> SolveOutcome {
        self.emit_latest_incumbent_if_newer();

        let (final_pareto, final_snaps, final_outcome) = {
            let mut state = self.lock_state();
            self.pareto_dirty.store(false, Ordering::Release);
            let mut final_stats = state.aggregated_stats(self.start_clock.elapsed_ms());
            let global_best = state.best_solution.clone();
            let final_pareto = state
                .pareto_front
                .as_ref()
                .map(ParetoFront::build_curated_archive)
                .unwrap_or_default();

            let status = match (state.proven_status, global_best.as_ref()) {
                (Some(ExactProof::Optimal), Some(best)) => {
                    // Proven global optimality certifies that the dual bound equals the optimal objective.
                    final_stats.best_bound = Some(best.objective);
                    SolveStatus::Optimal
                }
                (Some(ExactProof::Infeasible), None) => SolveStatus::Infeasible,
                (_, Some(_)) => {
                    if stop_on_first_solution {
                        SolveStatus::FirstSolutionFound
                    } else if outcomes
                        .iter()
                        .any(|w| w.outcome.status == SolveStatus::Exhausted && !w.search_incomplete)
                    {
                        SolveStatus::Exhausted
                    } else {
                        SolveStatus::Stopped
                    }
                }
                (_, None) => {
                    if outcomes.iter().any(|w| {
                        w.outcome.status == SolveStatus::Infeasible && !w.search_incomplete
                    }) {
                        SolveStatus::Infeasible
                    } else {
                        SolveStatus::Stopped
                    }
                }
            };

            let mut final_snaps = Vec::new();
            if self.heuristic_workers == 0 {
                let mut snap = state.last_relayed_snapshot.take().unwrap_or_else(|| {
                    state.synthesize_snapshot(global_best.as_ref(), &final_stats)
                });
                snap.worker_id = None;
                snap.worker_stats = None;
                snap.stats = final_stats.clone();
                final_snaps.push(snap);
            } else {
                let leader = state.leader_worker.min(self.heuristic_workers - 1);
                let order = (0..self.heuristic_workers)
                    .filter(|&w| w != leader)
                    .chain(std::iter::once(leader));
                for w in order {
                    if let Some(mut snap) = state.final_worker_snapshots[w]
                        .take()
                        .or_else(|| state.last_worker_snapshots[w].take())
                    {
                        snap.worker_id = Some(w);
                        snap.worker_stats = Some(state.worker_stats[w].clone());
                        snap.stats = final_stats.clone();
                        final_snaps.push(snap);
                    }
                }
                if final_snaps.is_empty() {
                    let mut snap = state.last_relayed_snapshot.take().unwrap_or_else(|| {
                        state.synthesize_snapshot(global_best.as_ref(), &final_stats)
                    });
                    snap.stats = final_stats.clone();
                    final_snaps.push(snap);
                }
            }

            let outcome = SolveOutcome {
                status,
                best_solution: global_best,
                stats: final_stats,
                pareto_archive: final_pareto.clone(),
            };
            (final_pareto, final_snaps, outcome)
        };

        if let Ok(mut emitter) = self.emitter.lock() {
            if final_pareto.revision != emitter.last_emitted_pareto_rev
                && (final_pareto.solutions.len() >= 2 || emitter.pareto_ever_emitted)
            {
                emitter.last_emitted_pareto_rev = final_pareto.revision;
                emitter.pareto_ever_emitted = true;
                (emitter.on_event)(IrSolverEvent::ParetoArchive(final_pareto));
            }
            for snap in final_snaps {
                (emitter.on_event)(IrSolverEvent::Snapshot(snap));
            }
            (emitter.on_event)(IrSolverEvent::Finished(final_outcome.clone()));
        }

        final_outcome
    }
}

/// Public thread-safe cooperative hub exposed to an external exact backend (e.g. HiGHS)
/// running alongside heuristic workers inside [`run_cooperative_portfolio`].
///
/// Enforces strict lock ordering (`emitter -> state -> drop(state) -> notify_all -> on_event`)
/// so `state` is never held across user event callbacks.
pub struct CooperativeHub<'a> {
    inner: SharedEliteHub<'a>,
}

impl<'a> CooperativeHub<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        on_event: &'a mut (dyn FnMut(IrSolverEvent) + Send),
        heuristic_workers: usize,
        num_base_vars: usize,
        total_free_vars: usize,
        elite_pool_capacity: usize,
        root_fixed_mask: Vec<bool>,
        epoch_meta: Vec<(String, Option<usize>)>,
        original_constraints: usize,
        presolved_constraints: usize,
        start_clock: MonotonicClock,
        stop_on_first_solution: bool,
        pareto_plan: Option<&'a ParetoPlan>,
        pareto_config: &ParetoConfig,
    ) -> Self {
        Self {
            inner: SharedEliteHub::new(
                on_event,
                heuristic_workers,
                num_base_vars,
                total_free_vars,
                elite_pool_capacity,
                root_fixed_mask,
                epoch_meta,
                original_constraints,
                presolved_constraints,
                start_clock,
                stop_on_first_solution,
                pareto_plan,
                pareto_config,
            ),
        }
    }

    /// Borrow the active dense [`ObjectiveAxisMap`] when passive Pareto capture is active.
    #[inline]
    pub fn pareto_axis_map(&self) -> Option<&ObjectiveAxisMap> {
        self.inner.pareto_axis_map
    }

    /// Submit a verified feasible assignment produced by an external backend.
    ///
    /// Inserts the candidate into the shared elite pool and increments `solutions_found`.
    /// Returns `true` if the candidate became the new strictly better global incumbent
    /// (updating `best_revision`, waking waiters on `Condvar`, emitting `Incumbent`, and
    /// also emitting a synthesized `VisualSnapshot` when `heuristic_workers == 0`).
    pub fn submit_external_incumbent(&self, base_values: &[i64], objective: f64) -> bool {
        self.submit_external_incumbent_with_axes(base_values, objective, None)
    }

    /// Submit a verified feasible assignment produced by an external backend together with its
    /// optional per-axis objective scores (`axis_scores`) for atomic Pareto archive capture.
    ///
    /// Updates `best_solution` and `pareto_front` atomically under the same `state` lock, then
    /// emits `Incumbent`, optional `Snapshot`, and throttled `ParetoArchive` after dropping
    /// `state` (preserving `emitter -> state -> drop(state) -> on_event`).
    pub fn submit_external_incumbent_with_axes(
        &self,
        base_values: &[i64],
        objective: f64,
        axis_scores: Option<&[f64]>,
    ) -> bool {
        if !objective.is_finite() {
            return false;
        }
        let Ok(mut emitter) = self.inner.emitter.lock() else {
            self.inner.cancel_siblings();
            return false;
        };

        let (accepted_global, notify_condvar, maybe_incumbent, maybe_snapshot) = {
            let mut state_guard = self.inner.lock_state();
            let state = &mut *state_guard;
            if base_values.len() != state.num_base_vars {
                (false, false, None, None)
            } else if self.inner.stop_on_first_solution && state.best_solution.is_some() {
                if state
                    .best_objective()
                    .is_some_and(|best| objective < best - OBJECTIVE_IMPROVEMENT_EPS)
                {
                    state.rejected_better_external = true;
                }
                (false, false, None, None)
            } else {
                state.external_solutions_found = state.external_solutions_found.saturating_add(1);
                let pool_inserted =
                    state
                        .shared_pool
                        .try_insert(base_values, objective, &state.root_fixed_mask);
                let is_global_better = state
                    .best_objective()
                    .is_none_or(|best| objective < best - OBJECTIVE_IMPROVEMENT_EPS);

                if is_global_better {
                    let next_rev = state.best_revision.wrapping_add(1);
                    state.best_revision = next_rev;
                    self.inner.best_revision.store(next_rev, Ordering::Release);

                    let elapsed_ms = self.inner.start_clock.elapsed_ms();
                    state.first_solution_ms.get_or_insert(elapsed_ms);
                    let mut agg_stats = state.aggregated_stats(elapsed_ms);
                    agg_stats.best_objective = Some(objective);
                    if self.inner.heuristic_workers == 0 {
                        agg_stats.current_objective = Some(objective);
                    }
                    let incumbent = IncumbentSolution {
                        base_values: base_values.to_vec(),
                        objective,
                        stats: agg_stats.clone(),
                        source: IncumbentSource::ExternalExact,
                    };
                    state.best_solution = Some(incumbent.clone());

                    if let (Some(front), Some(axes)) = (state.pareto_front.as_mut(), axis_scores)
                        && front.insert_global_best(
                            base_values,
                            objective,
                            axes,
                            elapsed_ms,
                            IncumbentSource::ExternalExact,
                        )
                    {
                        self.inner.pareto_dirty.store(true, Ordering::Release);
                    }

                    if self.inner.stop_on_first_solution {
                        self.inner.internal_cancel.cancel();
                    }

                    let maybe_snap = if self.inner.heuristic_workers == 0 {
                        let snap = state.synthesize_snapshot(Some(&incumbent), &agg_stats);
                        state.last_relayed_snapshot = Some(snap.clone());
                        Some(snap)
                    } else {
                        None
                    };

                    (true, true, Some(incumbent), maybe_snap)
                } else {
                    if let (Some(front), Some(axes)) = (state.pareto_front.as_mut(), axis_scores) {
                        let elapsed_ms = self.inner.start_clock.elapsed_ms();
                        if front.try_insert_candidate(
                            base_values,
                            objective,
                            axes,
                            elapsed_ms,
                            IncumbentSource::ExternalExact,
                        ) {
                            self.inner.pareto_dirty.store(true, Ordering::Release);
                        }
                    }
                    if pool_inserted {
                        let next_rev = state.best_revision.wrapping_add(1);
                        state.best_revision = next_rev;
                        self.inner.best_revision.store(next_rev, Ordering::Release);
                    }
                    (false, false, None, None)
                }
            }
        };

        // `state` lock is dropped before `notify_all` and `on_event`.
        if notify_condvar {
            self.inner.best_condvar.notify_all();
        }
        if let Some(inc) = maybe_incumbent {
            debug_assert!(
                emitter
                    .last_emitted_best_obj
                    .is_none_or(|prev| inc.objective < prev - OBJECTIVE_IMPROVEMENT_EPS),
                "cooperative Incumbent stream must be strictly decreasing"
            );
            emitter.last_emitted_best_obj = Some(inc.objective);
            (emitter.on_event)(IrSolverEvent::Incumbent(inc));
        }
        if let Some(snap) = maybe_snapshot {
            emitter.last_external_snapshot_ms = Some(snap.stats.elapsed_ms);
            (emitter.on_event)(IrSolverEvent::Snapshot(snap));
        }
        self.inner
            .maybe_emit_pareto_archive_locked(&mut emitter, false);

        accepted_global
    }

    /// Update the monotone dual bound (under minimization) and exact node count reported
    /// by the external backend.
    ///
    /// Non-finite values and large sentinels (`|bound| >= 1e30`) are ignored for `best_bound`
    /// while `exact_nodes` is still updated. When `heuristic_workers == 0`, emits a throttled
    /// (~10 Hz) synthesized `VisualSnapshot` strictly under the `emitter -> state` lock order.
    pub fn update_dual_bound(&self, bound: f64, exact_nodes: u64) {
        let valid_bound = bound.is_finite() && bound.abs() < DUAL_BOUND_SENTINEL_LIMIT;

        if self.inner.heuristic_workers == 0 {
            let Ok(mut emitter) = self.inner.emitter.lock() else {
                self.inner.cancel_siblings();
                return;
            };

            let maybe_snap = {
                let mut state = self.inner.lock_state();
                state.exact_nodes = state.exact_nodes.max(exact_nodes);
                if valid_bound {
                    state.best_bound = Some(state.best_bound.map_or(bound, |prev| prev.max(bound)));
                }
                let now_ms = self.inner.start_clock.elapsed_ms();
                let should_emit = emitter.last_external_snapshot_ms.is_none_or(|prev| {
                    now_ms.saturating_sub(prev) >= EXTERNAL_SNAPSHOT_INTERVAL_MS
                });
                if should_emit {
                    let agg_stats = state.aggregated_stats(now_ms);
                    let snap = state.synthesize_snapshot(state.best_solution.as_ref(), &agg_stats);
                    state.last_relayed_snapshot = Some(snap.clone());
                    Some((now_ms, snap))
                } else {
                    None
                }
            };

            // `state` lock is dropped before invoking `on_event`.
            if let Some((now_ms, snap)) = maybe_snap {
                emitter.last_external_snapshot_ms = Some(now_ms);
                (emitter.on_event)(IrSolverEvent::Snapshot(snap));
            }
            self.inner
                .maybe_emit_pareto_archive_locked(&mut emitter, false);
            return;
        }

        let mut state = self.inner.lock_state();
        state.exact_nodes = state.exact_nodes.max(exact_nodes);
        if valid_bound {
            state.best_bound = Some(state.best_bound.map_or(bound, |prev| prev.max(bound)));
        }
    }

    /// Record an exact global termination proof (`Optimal` or `Infeasible`).
    ///
    /// Soundness guards:
    /// - `ExactProof::Optimal` is accepted only when a global incumbent exists.
    /// - `ExactProof::Infeasible` is accepted only when no global incumbent exists.
    ///
    /// When accepted, cancels all heuristic workers and wakes any `Condvar` waiters.
    /// Returns `true` if the proof was accepted.
    pub fn report_exact_proof(&self, proof: ExactProof) -> bool {
        let accepted = {
            let mut state = self.inner.lock_state();
            if state.proven_status.is_some() {
                false
            } else {
                let valid = match proof {
                    ExactProof::Optimal => {
                        state.best_solution.is_some() && !state.rejected_better_external
                    }
                    ExactProof::Infeasible => state.best_solution.is_none(),
                };
                if valid {
                    state.proven_status = Some(proof);
                    self.inner.internal_cancel.cancel();
                    true
                } else {
                    false
                }
            }
        };
        if accepted {
            self.inner.best_condvar.notify_all();
        }
        accepted
    }

    /// Lock-free monotonic revision counter incremented whenever the global incumbent or
    /// shared elite pool is updated.
    #[inline]
    pub fn best_revision(&self) -> u64 {
        self.inner.best_revision.load(Ordering::Acquire)
    }

    /// Snapshot the current global best `(revision, base_values, objective)`, if any.
    pub fn snapshot_best(&self) -> Option<(u64, Vec<i64>, f64)> {
        let state = self.inner.lock_state();
        state.best_solution.as_ref().map(|best| {
            (
                state.best_revision,
                best.base_values.clone(),
                best.objective,
            )
        })
    }

    /// Snapshot all active entries `(base_values, objective)` currently in the shared elite pool,
    /// sorted ascending by objective.
    pub fn snapshot_elites(&self) -> Vec<(Vec<i64>, f64)> {
        let state = self.inner.lock_state();
        state
            .shared_pool
            .entries()
            .iter()
            .map(|e| (e.values.clone(), e.objective))
            .collect()
    }

    /// Block efficiently on a `Condvar` (in <= 50 ms slices) until a global incumbent is
    /// available, `timeout` elapses, an exact proof is recorded, or cancellation is requested.
    pub fn wait_for_first_incumbent(
        &self,
        timeout: Duration,
        external_cancel: &CancelToken,
    ) -> Option<(u64, Vec<i64>, f64)> {
        let deadline = Instant::now().checked_add(timeout);
        let mut state = self.inner.lock_state();
        loop {
            if let Some(best) = state.best_solution.as_ref() {
                return Some((
                    state.best_revision,
                    best.base_values.clone(),
                    best.objective,
                ));
            }
            if state.proven_status.is_some()
                || external_cancel.is_cancelled()
                || self.inner.internal_cancel.is_cancelled()
            {
                return None;
            }
            let slice = match deadline {
                Some(dl) => {
                    let now = Instant::now();
                    if now >= dl {
                        return None;
                    }
                    dl.saturating_duration_since(now).min(WAIT_POLL_SLICE)
                }
                None => WAIT_POLL_SLICE,
            };
            let (next_state, _) = self
                .inner
                .best_condvar
                .wait_timeout(state, slice)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next_state;
        }
    }

    /// Return `true` if either `external_cancel` or the hub's internal cancellation token is set.
    #[inline]
    pub fn is_cancelled(&self, external_cancel: &CancelToken) -> bool {
        external_cancel.is_cancelled() || self.inner.internal_cancel.is_cancelled()
    }

    /// Signal cancellation to all workers and wake any `Condvar` waiters.
    pub fn cancel_all(&self) {
        self.inner.cancel_siblings();
    }

    /// Wall-clock milliseconds elapsed since the cooperative solve started.
    #[inline]
    pub fn elapsed_ms(&self) -> u64 {
        self.inner.start_clock.elapsed_ms()
    }
}

impl PortfolioHub for SharedEliteHub<'_> {
    #[inline]
    fn best_revision(&self) -> u64 {
        self.best_revision.load(Ordering::Acquire)
    }

    #[inline]
    fn is_internal_cancelled(&self) -> bool {
        self.internal_cancel.is_cancelled()
    }

    fn cancel_siblings(&self) {
        self.internal_cancel.cancel();
        // Synchronize with `wait_for_first_incumbent` holding `state` so no wakeup is lost.
        let _guard = self.lock_state();
        drop(_guard);
        self.best_condvar.notify_all();
    }

    fn publish_incumbent(
        &self,
        worker_id: usize,
        values: &[i64],
        obj: f64,
        axis_scores: Option<&[f64]>,
        root_fixed_mask: &[bool],
        stats: &SolverStats,
    ) -> (bool, u64, u64) {
        let Ok(mut emitter) = self.emitter.lock() else {
            self.cancel_siblings();
            let rev = self.best_revision();
            return (false, rev, rev);
        };

        let (became_leader, prev_rev, new_rev, maybe_incumbent) = {
            let mut state = self.lock_state();
            if worker_id < state.worker_stats.len() {
                state.worker_stats[worker_id] = stats.clone();
            }
            let prev_rev = state.best_revision;

            // In `stop_on_first_solution` mode, once a global incumbent is already accepted,
            // ignore late concurrent arrivals so strictly one `Incumbent` is emitted and
            // `SolveOutcome::best_solution` matches it identically.
            if self.stop_on_first_solution && state.best_solution.is_some() {
                (false, prev_rev, prev_rev, None)
            } else {
                let pool_inserted = state.shared_pool.try_insert(values, obj, root_fixed_mask);
                let is_global_better = state
                    .best_objective()
                    .is_none_or(|best| obj < best - OBJECTIVE_IMPROVEMENT_EPS);

                if is_global_better {
                    state.leader_worker = worker_id;

                    let next_rev = prev_rev.wrapping_add(1);
                    state.best_revision = next_rev;
                    self.best_revision.store(next_rev, Ordering::Release);

                    let elapsed_ms = self.start_clock.elapsed_ms();
                    state.first_solution_ms.get_or_insert(elapsed_ms);
                    let mut agg_stats = state.aggregated_stats(elapsed_ms);
                    agg_stats.best_objective = Some(obj);
                    let incumbent = IncumbentSolution {
                        base_values: values.to_vec(),
                        objective: obj,
                        stats: agg_stats,
                        source: IncumbentSource::HeuristicWorker(worker_id),
                    };
                    state.best_solution = Some(incumbent.clone());

                    if let (Some(front), Some(axes)) = (state.pareto_front.as_mut(), axis_scores)
                        && front.insert_global_best(
                            values,
                            obj,
                            axes,
                            elapsed_ms,
                            IncumbentSource::HeuristicWorker(worker_id),
                        )
                    {
                        self.pareto_dirty.store(true, Ordering::Release);
                    }

                    if self.stop_on_first_solution {
                        self.internal_cancel.cancel();
                    }
                    (true, prev_rev, next_rev, Some(incumbent))
                } else {
                    if let (Some(front), Some(axes)) = (state.pareto_front.as_mut(), axis_scores) {
                        let elapsed_ms = self.start_clock.elapsed_ms();
                        if front.try_insert_candidate(
                            values,
                            obj,
                            axes,
                            elapsed_ms,
                            IncumbentSource::HeuristicWorker(worker_id),
                        ) {
                            self.pareto_dirty.store(true, Ordering::Release);
                        }
                    }
                    if pool_inserted {
                        let next_rev = prev_rev.wrapping_add(1);
                        state.best_revision = next_rev;
                        self.best_revision.store(next_rev, Ordering::Release);
                        (false, prev_rev, next_rev, None)
                    } else {
                        (false, prev_rev, prev_rev, None)
                    }
                }
            }
        };

        // `state` lock is dropped before `notify_all` and `on_event`.
        if became_leader {
            self.best_condvar.notify_all();
        }
        if let Some(inc) = maybe_incumbent {
            debug_assert!(
                emitter
                    .last_emitted_best_obj
                    .is_none_or(|prev| inc.objective < prev - OBJECTIVE_IMPROVEMENT_EPS),
                "portfolio Incumbent stream must be strictly decreasing"
            );
            emitter.last_emitted_best_obj = Some(inc.objective);
            (emitter.on_event)(IrSolverEvent::Incumbent(inc));
        }
        self.maybe_emit_pareto_archive_locked(&mut emitter, false);

        (became_leader, prev_rev, new_rev)
    }

    fn record_pareto_candidate(
        &self,
        worker_id: usize,
        values: &[i64],
        obj: f64,
        axis_scores: &[f64],
        found_at_ms: u64,
    ) {
        let mut state = self.lock_state();
        if let Some(front) = state.pareto_front.as_mut()
            && front.try_insert_candidate(
                values,
                obj,
                axis_scores,
                found_at_ms,
                IncumbentSource::HeuristicWorker(worker_id),
            )
        {
            self.pareto_dirty.store(true, Ordering::Release);
        }
    }

    fn relay_snapshot(&self, worker_id: usize, mut snap: VisualSnapshot, stats: &SolverStats) {
        let Ok(mut emitter) = self.emitter.lock() else {
            self.cancel_siblings();
            return;
        };

        {
            let mut state = self.lock_state();
            if worker_id < state.worker_stats.len() {
                state.worker_stats[worker_id] = stats.clone();
            }
            let elapsed_ms = self.start_clock.elapsed_ms();
            snap.worker_id = Some(worker_id);
            snap.worker_stats = Some(stats.clone());
            snap.stats = state.aggregated_stats(elapsed_ms);
            if worker_id < state.last_worker_snapshots.len() {
                state.last_worker_snapshots[worker_id] = Some(snap.clone());
            }
            if state.leader_worker == worker_id {
                state.last_relayed_snapshot = Some(snap.clone());
            }
        }

        // `state` lock is dropped before invoking `on_event`.
        (emitter.on_event)(IrSolverEvent::Snapshot(snap));
        self.maybe_emit_pareto_archive_locked(&mut emitter, false);
    }

    fn finish_worker(
        &self,
        worker_id: usize,
        stats: &SolverStats,
        final_snap: Option<VisualSnapshot>,
    ) {
        let mut state = self.lock_state();
        if worker_id < state.worker_stats.len() {
            state.worker_stats[worker_id] = stats.clone();
        }
        if worker_id < state.final_worker_snapshots.len() {
            state.final_worker_snapshots[worker_id] = final_snap;
        }
    }

    fn sync_elites_into(
        &self,
        local_pool: &mut ElitePool,
        root_fixed_mask: &[bool],
        local_best: &mut Option<IncumbentSolution>,
        local_stats: &mut SolverStats,
    ) -> (bool, u64) {
        let state = self.lock_state();
        let rev = state.best_revision;

        for entry in state.shared_pool.entries() {
            local_pool.try_insert(&entry.values, entry.objective, root_fixed_mask);
        }

        let mut imported_better_best = false;
        if let Some(peer_best) = state.best_solution.as_ref() {
            let peer_obj = peer_best.objective;
            let strictly_better = local_best
                .as_ref()
                .is_none_or(|b| peer_obj < b.objective - OBJECTIVE_IMPROVEMENT_EPS);
            if strictly_better {
                local_pool.try_insert(&peer_best.base_values, peer_obj, root_fixed_mask);
                if let Some(best) = local_best.as_mut() {
                    if best.base_values.len() == peer_best.base_values.len() {
                        best.base_values.copy_from_slice(&peer_best.base_values);
                    } else {
                        best.base_values = peer_best.base_values.clone();
                    }
                    best.objective = peer_obj;
                    best.source = peer_best.source;
                } else {
                    *local_best = Some(IncumbentSolution {
                        base_values: peer_best.base_values.clone(),
                        objective: peer_obj,
                        stats: local_stats.clone(),
                        source: peer_best.source,
                    });
                }
                local_stats.best_objective = Some(peer_obj);
                imported_better_best = true;
            }
        }

        (imported_better_best, rev)
    }
}

/// Per-worker handle attached to [`SearchEngine`] during cooperative portfolio execution.
pub(crate) struct PortfolioWorker<'a> {
    pub(crate) worker_id: usize,
    pub(crate) hub: &'a dyn PortfolioHub,
    pub(crate) last_seen_revision: u64,
}

impl<'a> PortfolioWorker<'a> {
    pub(crate) fn new(worker_id: usize, hub: &'a dyn PortfolioHub) -> Self {
        Self {
            worker_id,
            hub,
            last_seen_revision: 0,
        }
    }

    #[inline]
    pub(crate) fn is_internal_cancelled(&self) -> bool {
        self.hub.is_internal_cancelled()
    }

    #[inline]
    pub(crate) fn cancel_siblings(&self) {
        self.hub.cancel_siblings();
    }

    pub(crate) fn publish_incumbent(
        &mut self,
        values: &[i64],
        obj: f64,
        axis_scores: Option<&[f64]>,
        root_fixed_mask: &[bool],
        stats: &SolverStats,
    ) -> bool {
        let (became_leader, prev_rev, new_rev) = self.hub.publish_incumbent(
            self.worker_id,
            values,
            obj,
            axis_scores,
            root_fixed_mask,
            stats,
        );
        if prev_rev == self.last_seen_revision {
            self.last_seen_revision = new_rev;
        }
        became_leader
    }

    #[inline]
    pub(crate) fn record_pareto_candidate(
        &self,
        values: &[i64],
        obj: f64,
        axis_scores: &[f64],
        found_at_ms: u64,
    ) {
        self.hub
            .record_pareto_candidate(self.worker_id, values, obj, axis_scores, found_at_ms);
    }

    #[inline]
    pub(crate) fn relay_snapshot(&self, snap: VisualSnapshot, stats: &SolverStats) {
        self.hub.relay_snapshot(self.worker_id, snap, stats);
    }

    #[inline]
    pub(crate) fn finish_worker(&self, stats: &SolverStats, final_snap: Option<VisualSnapshot>) {
        self.hub.finish_worker(self.worker_id, stats, final_snap);
    }

    pub(crate) fn sync_elites_into(
        &mut self,
        local_pool: &mut ElitePool,
        root_fixed_mask: &[bool],
        local_best: &mut Option<IncumbentSolution>,
        local_stats: &mut SolverStats,
    ) -> bool {
        let (imported_better_best, rev) =
            self.hub
                .sync_elites_into(local_pool, root_fixed_mask, local_best, local_stats);
        self.last_seen_revision = rev;
        imported_better_best
    }
}

struct WorkerRunResult {
    outcome: SolveOutcome,
    search_incomplete: bool,
}

struct CancelOnUnwind<'a>(&'a dyn PortfolioHub);

impl Drop for CancelOnUnwind<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.cancel_siblings();
        }
    }
}

/// Run a cooperative multi-worker portfolio solve over `workers >= 2` scoped threads sharing
/// a single compiled [`PreparedProblem`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_portfolio<B, E, C, O, F>(
    model: &IrModel<B, E, C, O>,
    plan: &EpochPlan,
    pareto_plan: Option<&ParetoPlan>,
    config: &HeuristicConfig,
    workers: usize,
    cancel: &CancelToken,
    mut on_event: F,
) -> Result<SolveOutcome, SolveError>
where
    B: Hash + Eq + Clone + Sync,
    E: Hash + Eq + Sync,
    C: Clone + Sync,
    O: Clone + Sync,
    F: FnMut(IrSolverEvent) + Send,
{
    let start_clock = MonotonicClock::start();
    let prepared = PreparedProblem::build(model, plan)?;

    // Pre-scope root propagation: if root is infeasible, there are zero free variables,
    // or cancellation was already requested, delegate directly to a single SearchEngine
    // on the calling thread (zero thread spawns).
    let mut root_prop = Propagator::new(&prepared.compiled);
    let root_infeasible = root_prop.propagate_root(&prepared.compiled).is_err();
    let mut root_fixed_mask = vec![false; prepared.compiled.num_base_vars];
    let mut total_free_vars = 0usize;
    if !root_infeasible {
        for (i, slot) in root_fixed_mask.iter_mut().enumerate() {
            let fixed = root_prop.state.lb[i] == root_prop.state.ub[i];
            *slot = fixed;
            if !fixed {
                total_free_vars += 1;
            }
        }
    }
    drop(root_prop);

    if root_infeasible || total_free_vars == 0 || cancel.is_cancelled() {
        let mut engine = SearchEngine::new_with_clock(
            model,
            &prepared.compiled,
            &prepared.obj_index,
            &prepared.evaluator,
            pareto_plan,
            config,
            start_clock,
        );
        return engine.run(cancel, on_event);
    }

    let epoch_meta: Vec<(String, Option<usize>)> = prepared
        .compiled
        .epochs
        .iter()
        .map(|ep| (ep.label.clone(), ep.visual_week))
        .collect();

    let active_pareto = is_pareto_active(config, pareto_plan)
        .then_some(pareto_plan)
        .flatten();
    let hub = SharedEliteHub::new(
        &mut on_event,
        workers,
        prepared.compiled.num_base_vars,
        total_free_vars,
        config.elite_pool_capacity,
        root_fixed_mask,
        epoch_meta,
        prepared.compiled.original_constraints,
        prepared.compiled.num_constraints(),
        start_clock,
        config.stop_on_first_solution,
        active_pareto,
        &config.pareto,
    );

    let worker_configs: Vec<HeuristicConfig> = (0..workers)
        .map(|w| diversify_worker_config(config, w))
        .collect();

    let worker_results: Vec<Result<WorkerRunResult, SolveError>> = std::thread::scope(|scope| {
        let hub_dyn: &dyn PortfolioHub = &hub;
        let compiled_ref = &prepared.compiled;
        let obj_index_ref = &prepared.obj_index;
        let evaluator_ref = &prepared.evaluator;

        let mut handles = Vec::with_capacity(workers);
        for (worker_id, worker_cfg) in worker_configs.iter().enumerate() {
            handles.push(scope.spawn(move || {
                let _unwind_guard = CancelOnUnwind(hub_dyn);
                let portfolio_worker = PortfolioWorker::new(worker_id, hub_dyn);
                let mut engine = SearchEngine::new_for_portfolio(
                    model,
                    compiled_ref,
                    obj_index_ref,
                    evaluator_ref,
                    active_pareto,
                    worker_cfg,
                    start_clock,
                    portfolio_worker,
                );
                let res = engine.run(cancel, |_| {});
                match res {
                    Ok(outcome) => Ok(WorkerRunResult {
                        outcome,
                        search_incomplete: engine.search_incomplete(),
                    }),
                    Err(e) => {
                        hub_dyn.cancel_siblings();
                        Err(e)
                    }
                }
            }));
        }

        let mut results = Vec::with_capacity(handles.len());
        let mut first_panic: Option<Box<dyn Any + Send>> = None;
        for handle in handles {
            match handle.join() {
                Ok(r) => results.push(r),
                Err(payload) => {
                    hub_dyn.cancel_siblings();
                    if first_panic.is_none() {
                        first_panic = Some(payload);
                    }
                }
            }
        }
        if let Some(payload) = first_panic {
            std::panic::resume_unwind(payload);
        }
        results
    });

    let mut outcomes = Vec::with_capacity(worker_results.len());
    for res in worker_results {
        outcomes.push(res?);
    }

    Ok(hub.finalize(&outcomes, config.stop_on_first_solution))
}

/// Run a bidirectional cooperative solve combining `heuristic_workers` (0, 1, or more)
/// native heuristic threads with an external solver closure `run_external` (e.g. an in-process
/// HiGHS coordinator) sharing a single [`CooperativeHub`] and [`CompiledEvaluator`], with
/// optional passive multi-criteria [`ParetoPlan`] capture.
///
/// - When `heuristic_workers == 0`, skips compiling [`crate::compile::CompiledProblem`] and
///   [`crate::objective::ObjectiveIndex`] altogether (building only [`CompiledEvaluator`]).
/// - When `heuristic_workers >= 1`, compiles `PreparedProblem` once; if root propagation
///   immediately proves infeasibility, returns [`SolveStatus::Infeasible`] without launching
///   `run_external`.
/// - On external `Err(ext_err)` or panic in any thread, cancels all sibling threads via
///   [`CancelOnUnwind`] / [`CooperativeHub::cancel_all`] and propagates the error or panic.
#[allow(clippy::too_many_arguments)]
pub fn run_cooperative_portfolio_with_pareto<B, E, C, O, F, Ext, ExtErr>(
    model: &IrModel<B, E, C, O>,
    plan: &EpochPlan,
    pareto_plan: Option<&ParetoPlan>,
    config: &HeuristicConfig,
    heuristic_workers: usize,
    cancel: &CancelToken,
    mut on_event: F,
    run_external: Ext,
) -> Result<SolveOutcome, CooperativeError<ExtErr>>
where
    B: Hash + Eq + Clone + Sync,
    E: Hash + Eq + Sync,
    C: Clone + Sync,
    O: Clone + Sync,
    F: FnMut(IrSolverEvent) + Send,
    Ext: FnOnce(&CooperativeHub<'_>, &CompiledEvaluator<B, C, O>) -> Result<(), ExtErr> + Send,
    ExtErr: Send,
{
    config.validate()?;
    let start_clock = MonotonicClock::start();
    let active_pareto = is_pareto_active(config, pareto_plan)
        .then_some(pareto_plan)
        .flatten();

    if heuristic_workers == 0 {
        let evaluator = CompiledEvaluator::from_model(model);
        let num_base_vars = model.num_base_vars();
        let original_constraints = model.num_constraints();
        let epoch_meta: Vec<(String, Option<usize>)> = plan
            .epochs
            .iter()
            .map(|ep| (ep.label.clone(), ep.visual_week))
            .collect();

        let hub = CooperativeHub::new(
            &mut on_event,
            0,
            num_base_vars,
            num_base_vars,
            config.elite_pool_capacity,
            vec![false; num_base_vars],
            epoch_meta,
            original_constraints,
            original_constraints,
            start_clock,
            config.stop_on_first_solution,
            active_pareto,
            &config.pareto,
        );

        if cancel.is_cancelled() {
            return Ok(hub.inner.finalize(&[], config.stop_on_first_solution));
        }

        let ext_res = {
            let hub_dyn: &dyn PortfolioHub = &hub.inner;
            let _unwind_guard = CancelOnUnwind(hub_dyn);
            run_external(&hub, &evaluator)
        };
        if let Err(ext_err) = ext_res {
            hub.cancel_all();
            return Err(CooperativeError::External(ext_err));
        }
        return Ok(hub.inner.finalize(&[], config.stop_on_first_solution));
    }

    let prepared = PreparedProblem::build(model, plan)?;

    let mut root_prop = Propagator::new(&prepared.compiled);
    let root_infeasible = root_prop.propagate_root(&prepared.compiled).is_err();
    let mut root_fixed_mask = vec![false; prepared.compiled.num_base_vars];
    let mut total_free_vars = 0usize;
    if !root_infeasible {
        for (i, slot) in root_fixed_mask.iter_mut().enumerate() {
            let fixed = root_prop.state.lb[i] == root_prop.state.ub[i];
            *slot = fixed;
            if !fixed {
                total_free_vars += 1;
            }
        }
    }
    drop(root_prop);

    if root_infeasible || cancel.is_cancelled() {
        let mut engine = SearchEngine::new_with_clock(
            model,
            &prepared.compiled,
            &prepared.obj_index,
            &prepared.evaluator,
            pareto_plan,
            config,
            start_clock,
        );
        return engine
            .run(cancel, on_event)
            .map_err(CooperativeError::Solver);
    }

    let epoch_meta: Vec<(String, Option<usize>)> = prepared
        .compiled
        .epochs
        .iter()
        .map(|ep| (ep.label.clone(), ep.visual_week))
        .collect();

    let hub = CooperativeHub::new(
        &mut on_event,
        heuristic_workers,
        prepared.compiled.num_base_vars,
        total_free_vars,
        config.elite_pool_capacity,
        root_fixed_mask,
        epoch_meta,
        prepared.compiled.original_constraints,
        prepared.compiled.num_constraints(),
        start_clock,
        config.stop_on_first_solution,
        active_pareto,
        &config.pareto,
    );

    let worker_configs: Vec<HeuristicConfig> = (0..heuristic_workers)
        .map(|w| diversify_worker_config(config, w))
        .collect();

    let (worker_results, ext_result): (
        Vec<Result<WorkerRunResult, SolveError>>,
        Result<(), ExtErr>,
    ) = std::thread::scope(|scope| {
        let hub_ref = &hub;
        let hub_dyn: &dyn PortfolioHub = &hub.inner;
        let compiled_ref = &prepared.compiled;
        let obj_index_ref = &prepared.obj_index;
        let evaluator_ref = &prepared.evaluator;

        let mut handles = Vec::with_capacity(heuristic_workers);
        for (worker_id, worker_cfg) in worker_configs.iter().enumerate() {
            handles.push(scope.spawn(move || {
                let _unwind_guard = CancelOnUnwind(hub_dyn);
                let portfolio_worker = PortfolioWorker::new(worker_id, hub_dyn);
                let mut engine = SearchEngine::new_for_portfolio(
                    model,
                    compiled_ref,
                    obj_index_ref,
                    evaluator_ref,
                    active_pareto,
                    worker_cfg,
                    start_clock,
                    portfolio_worker,
                );
                let res = engine.run(cancel, |_| {});
                match res {
                    Ok(outcome) => Ok(WorkerRunResult {
                        outcome,
                        search_incomplete: engine.search_incomplete(),
                    }),
                    Err(e) => {
                        hub_dyn.cancel_siblings();
                        Err(e)
                    }
                }
            }));
        }

        let ext_handle = scope.spawn(move || {
            let _unwind_guard = CancelOnUnwind(hub_dyn);
            let res = run_external(hub_ref, evaluator_ref);
            if res.is_err() {
                hub_ref.cancel_all();
            }
            res
        });

        let mut first_panic: Option<Box<dyn Any + Send>> = None;
        let ext_res = match ext_handle.join() {
            Ok(r) => Some(r),
            Err(payload) => {
                hub_ref.cancel_all();
                if first_panic.is_none() {
                    first_panic = Some(payload);
                }
                None
            }
        };

        let mut results = Vec::with_capacity(handles.len());
        for handle in handles {
            match handle.join() {
                Ok(r) => results.push(r),
                Err(payload) => {
                    hub_ref.cancel_all();
                    if first_panic.is_none() {
                        first_panic = Some(payload);
                    }
                }
            }
        }

        if let Some(payload) = first_panic {
            std::panic::resume_unwind(payload);
        }

        (
            results,
            ext_res.expect("external handle joined without panic"),
        )
    });

    if let Err(ext_err) = ext_result {
        return Err(CooperativeError::External(ext_err));
    }

    let mut outcomes = Vec::with_capacity(worker_results.len());
    for res in worker_results {
        outcomes.push(res?);
    }

    Ok(hub.inner.finalize(&outcomes, config.stop_on_first_solution))
}

/// Convenience wrapper around [`run_cooperative_portfolio_with_pareto`] with `pareto_plan = None`.
#[allow(clippy::too_many_arguments)]
pub fn run_cooperative_portfolio<B, E, C, O, F, Ext, ExtErr>(
    model: &IrModel<B, E, C, O>,
    plan: &EpochPlan,
    config: &HeuristicConfig,
    heuristic_workers: usize,
    cancel: &CancelToken,
    on_event: F,
    run_external: Ext,
) -> Result<SolveOutcome, CooperativeError<ExtErr>>
where
    B: Hash + Eq + Clone + Sync,
    E: Hash + Eq + Sync,
    C: Clone + Sync,
    O: Clone + Sync,
    F: FnMut(IrSolverEvent) + Send,
    Ext: FnOnce(&CooperativeHub<'_>, &CompiledEvaluator<B, C, O>) -> Result<(), ExtErr> + Send,
    ExtErr: Send,
{
    run_cooperative_portfolio_with_pareto(
        model,
        plan,
        None,
        config,
        heuristic_workers,
        cancel,
        on_event,
        run_external,
    )
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use collomatique_model_ir::{
        BoolLit, CompiledEvaluator, ConstraintExpr, ExtraDef, IrBuilder, LinPred, NodeId,
        ObjectiveWeight, VarKind,
    };

    use super::*;
    use crate::compile::CompiledProblem;
    use crate::lns::DEFAULT_ELITE_POOL_CAPACITY;
    use crate::search::HeuristicSolver;
    use crate::types::Epoch;

    /// Build a multi-epoch matching + cross-epoch repeat-penalty optimization model with
    /// many feasible solutions and meaningful LNS/ILS improvement opportunities.
    fn build_multi_epoch_matching_model(
        num_weeks: usize,
        num_groups: usize,
    ) -> (IrModel<String, String, String, String>, EpochPlan) {
        let mut b: IrBuilder<String, String, String, String> = IrBuilder::new();
        let mut x = vec![vec![vec![None; num_weeks]; num_groups]; num_groups];
        let mut epoch_vars = vec![Vec::new(); num_weeks];

        for (g, g_arr) in x.iter_mut().enumerate() {
            for (s, s_arr) in g_arr.iter_mut().enumerate() {
                for (w, cell) in s_arr.iter_mut().enumerate() {
                    let v = b
                        .declare_base_var(format!("x_{g}_{s}_{w}"), VarKind::Bool)
                        .unwrap();
                    *cell = Some(v);
                    epoch_vars[w].push(v);
                }
            }
        }
        let xv = |g: usize, s: usize, w: usize| x[g][s][w].unwrap();

        for w in 0..num_weeks {
            for g in 0..num_groups {
                let terms: Vec<_> = (0..num_groups)
                    .map(|s| (NodeId::Base(xv(g, s, w)), 1))
                    .collect();
                let e = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::eq(e, 1)),
                    format!("dem_{g}_{w}"),
                );
            }
            for s in 0..num_groups {
                let terms: Vec<_> = (0..num_groups)
                    .map(|g| (NodeId::Base(xv(g, s, w)), 1))
                    .collect();
                let e = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::leq(e, 1)),
                    format!("cap_{s}_{w}"),
                );
            }
        }

        // Mild slot preference + stronger consecutive-week repeat penalty + distant-week bonus.
        for w in 0..num_weeks {
            for g in 0..num_groups {
                for s in 0..num_groups {
                    let cost = ((g + s * 2 + w) % num_groups) as i64 * 5;
                    if cost > 0 {
                        let e = b.lin_expr([(NodeId::Base(xv(g, s, w)), 1)], 0);
                        b.add_objective_tagged(
                            ObjectiveWeight::integer(cost),
                            e,
                            format!("pref_{g}_{s}_{w}"),
                        );
                    }
                }
            }
        }
        for w in 0..num_weeks.saturating_sub(1) {
            for g in 0..num_groups {
                for s in 0..num_groups {
                    let lits = b.bool_lits([
                        BoolLit::Pos(NodeId::Base(xv(g, s, w))),
                        BoolLit::Pos(NodeId::Base(xv(g, s, w + 1))),
                    ]);
                    let ex = b
                        .define_extra(format!("rep_{g}_{s}_{w}"), ExtraDef::BoolAnd(lits))
                        .unwrap();
                    let e = b.lin_expr([(NodeId::Extra(ex), 1)], 0);
                    b.add_objective_tagged(
                        ObjectiveWeight::integer(25),
                        e,
                        format!("pen_rep_{g}_{s}_{w}"),
                    );
                }
            }
        }

        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: epoch_vars
                .into_iter()
                .enumerate()
                .map(|(w, vars)| Epoch {
                    label: format!("W{w}"),
                    vars,
                    visual_week: Some(w),
                })
                .collect(),
        };
        (model, plan)
    }

    /// Non-root-infeasible triangle parity model: root propagation leaves all 3 bools free,
    /// but no assignment satisfies `a+b>=1, b+c>=1, a+c>=1, a+b+c<=1`.
    fn build_non_root_infeasible_model()
    -> (IrModel<&'static str, &'static str, &'static str>, EpochPlan) {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let va = b.declare_base_var("a", VarKind::Bool).unwrap();
        let vb = b.declare_base_var("b", VarKind::Bool).unwrap();
        let vc = b.declare_base_var("c", VarKind::Bool).unwrap();

        let e_ab = b.lin_expr([(NodeId::Base(va), 1), (NodeId::Base(vb), 1)], 0);
        let e_bc = b.lin_expr([(NodeId::Base(vb), 1), (NodeId::Base(vc), 1)], 0);
        let e_ac = b.lin_expr([(NodeId::Base(va), 1), (NodeId::Base(vc), 1)], 0);
        let e_abc = b.lin_expr(
            [
                (NodeId::Base(va), 1),
                (NodeId::Base(vb), 1),
                (NodeId::Base(vc), 1),
            ],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_ab, 1)), "ab");
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_bc, 1)), "bc");
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_ac, 1)), "ac");
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e_abc, 1)), "abc");

        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "E0".into(),
                    vars: vec![va],
                    visual_week: Some(0),
                },
                Epoch {
                    label: "E1".into(),
                    vars: vec![vb],
                    visual_week: Some(1),
                },
                Epoch {
                    label: "E2".into(),
                    vars: vec![vc],
                    visual_week: Some(2),
                },
            ],
        };
        (model, plan)
    }

    #[test]
    fn derive_worker_seed_and_diversify_worker_config_profiles() {
        let base = HeuristicConfig::default();
        assert_eq!(derive_worker_seed(base.seed, 0), base.seed);

        let seeds: HashSet<u64> = (0..16).map(|w| derive_worker_seed(base.seed, w)).collect();
        assert_eq!(seeds.len(), 16, "all worker seeds must be distinct");

        let c0 = diversify_worker_config(&base, 0);
        assert_eq!(c0, base);

        let c1 = diversify_worker_config(&base, 1);
        assert!((c1.initial_noise - (base.initial_noise + 0.03)).abs() < 1e-12);
        assert_eq!(
            c1.lns_repair_backtrack_budget,
            base.lns_repair_backtrack_budget
        );
        assert_eq!(c1.epoch_backtrack_budget, base.epoch_backtrack_budget);
        assert!(c1.validate().is_ok());

        let c2 = diversify_worker_config(&base, 2);
        assert_eq!(c2.lns_repair_backtrack_budget, 384);
        assert_eq!(c2.initial_noise, base.initial_noise);
        assert_eq!(c2.epoch_backtrack_budget, base.epoch_backtrack_budget);
        assert!(c2.validate().is_ok());

        let c3 = diversify_worker_config(&base, 3);
        assert_eq!(c3.epoch_backtrack_budget, 96);
        assert_eq!(c3.initial_noise, base.initial_noise);
        assert_eq!(
            c3.lns_repair_backtrack_budget,
            base.lns_repair_backtrack_budget
        );
        assert!(c3.validate().is_ok());

        // Boundary / saturation / overflow-safety checks.
        let extreme = HeuristicConfig {
            initial_noise: 0.44,
            lns_repair_backtrack_budget: 1,
            epoch_backtrack_budget: 1,
            ..Default::default()
        };
        let e1 = diversify_worker_config(&extreme, 1);
        assert!((e1.initial_noise - 0.45).abs() < 1e-12);
        let e2 = diversify_worker_config(&extreme, 2);
        assert_eq!(e2.lns_repair_backtrack_budget, 2);
        let e3 = diversify_worker_config(&extreme, 3);
        assert_eq!(e3.epoch_backtrack_budget, 1);

        let high_noise = HeuristicConfig {
            initial_noise: 0.80,
            lns_repair_backtrack_budget: u64::MAX,
            epoch_backtrack_budget: u64::MAX,
            ..Default::default()
        };
        let h1 = diversify_worker_config(&high_noise, 1);
        assert!((h1.initial_noise - 0.80).abs() < 1e-12);
        let h2 = diversify_worker_config(&high_noise, 2);
        assert_eq!(h2.lns_repair_backtrack_budget, u64::MAX);
        let h3 = diversify_worker_config(&high_noise, 3);
        assert_eq!(
            h3.epoch_backtrack_budget,
            ((u64::MAX as u128 * 3) / 4) as u64
        );
        assert!(h1.validate().is_ok());
        assert!(h2.validate().is_ok());
        assert!(h3.validate().is_ok());
    }

    #[test]
    fn portfolio_single_thread_matches_solve_with_events_bit_exact() {
        let (model, plan) = build_multi_epoch_matching_model(5, 3);

        // `threads: Some(0)` must be rejected by `solve_portfolio`.
        let bad_cfg = HeuristicConfig {
            threads: Some(0),
            ..Default::default()
        };
        assert!(matches!(
            HeuristicSolver::solve_portfolio(&model, &plan, &bad_cfg, &CancelToken::new()),
            Err(SolveError::InvalidConfig("threads must be >= 1"))
        ));

        let cfg = HeuristicConfig {
            seed: 0x4D02_0001,
            max_restarts: Some(3),
            threads: Some(1),
            snapshot_interval_ms: 0,
            ..Default::default()
        };

        let mut single_inc = Vec::new();
        let single_out =
            HeuristicSolver::solve_with_events(&model, &plan, &cfg, &CancelToken::new(), |ev| {
                if let IrSolverEvent::Incumbent(inc) = ev {
                    single_inc.push((inc.base_values, inc.objective));
                }
            })
            .unwrap();

        let mut port_inc = Vec::new();
        let port_out = HeuristicSolver::solve_portfolio_with_events(
            &model,
            &plan,
            &cfg,
            &CancelToken::new(),
            |ev| {
                if let IrSolverEvent::Incumbent(inc) = ev {
                    port_inc.push((inc.base_values, inc.objective));
                }
            },
        )
        .unwrap();

        assert_eq!(single_out.status, port_out.status);
        assert_eq!(single_inc, port_inc);
        assert_eq!(
            single_out
                .best_solution
                .as_ref()
                .map(|s| (&s.base_values, s.objective)),
            port_out
                .best_solution
                .as_ref()
                .map(|s| (&s.base_values, s.objective))
        );
        assert_eq!(single_out.stats.nodes, port_out.stats.nodes);
        assert_eq!(single_out.stats.backtracks, port_out.stats.backtracks);
        assert_eq!(single_out.stats.propagations, port_out.stats.propagations);
        assert_eq!(
            single_out.stats.lns_iterations,
            port_out.stats.lns_iterations
        );
        assert_eq!(
            single_out.stats.lns_improvements,
            port_out.stats.lns_improvements
        );
    }

    #[test]
    fn portfolio_stops_all_workers_on_first_solution_and_emits_single_incumbent() {
        let (model, plan) = build_multi_epoch_matching_model(6, 4);
        let cfg = HeuristicConfig {
            seed: 0x4D02_0002,
            stop_on_first_solution: true,
            threads: Some(4),
            snapshot_interval_ms: 0,
            ..Default::default()
        };

        let mut incumbents = Vec::new();
        let mut snapshots = 0usize;
        let mut finished = Vec::new();
        let mut last_was_finished = false;

        let outcome = HeuristicSolver::solve_portfolio_with_events(
            &model,
            &plan,
            &cfg,
            &CancelToken::new(),
            |ev| {
                last_was_finished = false;
                match ev {
                    IrSolverEvent::Incumbent(inc) => incumbents.push(inc),
                    IrSolverEvent::Snapshot(_) => snapshots += 1,
                    IrSolverEvent::ParetoArchive(_) => {}
                    IrSolverEvent::Finished(out) => {
                        finished.push(out);
                        last_was_finished = true;
                    }
                }
            },
        )
        .unwrap();

        assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
        assert_eq!(
            incumbents.len(),
            1,
            "expected strictly one Incumbent in first-solution mode"
        );
        assert!(snapshots >= 1);
        assert_eq!(finished.len(), 1);
        assert!(last_was_finished);
        assert_eq!(finished[0], outcome);

        let best = outcome.best_solution.as_ref().expect("must have solution");
        assert_eq!(best.base_values, incumbents[0].base_values);
        assert!((best.objective - incumbents[0].objective).abs() < 1e-12);

        let evaluator = CompiledEvaluator::from_model(&model);
        let mut scratch = evaluator.new_scratch();
        assert!(
            evaluator
                .is_feasible(&best.base_values, &mut scratch)
                .unwrap()
        );
        let exact_obj = evaluator
            .eval_objective(&best.base_values, &mut scratch)
            .unwrap();
        assert!((exact_obj - best.objective).abs() < 1e-9);
    }

    #[test]
    fn portfolio_anytime_maintains_strictly_monotone_incumbents_and_valid_stats() {
        let (model, plan) = build_multi_epoch_matching_model(8, 4);
        let compiled_ref = CompiledProblem::compile(&model, &plan).unwrap();
        let expected_orig_constraints = compiled_ref.original_constraints;
        let expected_presolved_constraints = compiled_ref.num_constraints();

        let cfg = HeuristicConfig {
            seed: 0x4D02_0003,
            stop_on_first_solution: false,
            max_restarts: Some(2),
            lns_enabled: true,
            threads: Some(4),
            snapshot_interval_ms: 10,
            ..Default::default()
        };

        let mut incumbents = Vec::new();
        let mut snapshots = Vec::new();
        let mut finished = Vec::new();
        let mut streamed_stats = Vec::new();

        let outcome = HeuristicSolver::solve_portfolio_with_events(
            &model,
            &plan,
            &cfg,
            &CancelToken::new(),
            |ev| match ev {
                IrSolverEvent::Incumbent(inc) => {
                    streamed_stats.push(inc.stats.clone());
                    incumbents.push(inc);
                }
                IrSolverEvent::Snapshot(snap) => {
                    streamed_stats.push(snap.stats.clone());
                    snapshots.push(snap);
                }
                IrSolverEvent::ParetoArchive(_) => {}
                IrSolverEvent::Finished(out) => {
                    streamed_stats.push(out.stats.clone());
                    finished.push(out);
                }
            },
        )
        .unwrap();

        assert_eq!(outcome.status, SolveStatus::Stopped);
        assert!(!incumbents.is_empty());
        assert!(!snapshots.is_empty());
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0], outcome);

        // Verify counter monotonicity and unmultiplied constraint counts across all streamed events.
        let mut prev_stats: Option<&SolverStats> = None;
        for st in &streamed_stats {
            assert_eq!(st.original_constraints, expected_orig_constraints);
            assert_eq!(st.presolved_constraints, expected_presolved_constraints);
            assert!(
                st.lns_improvements <= st.lns_iterations,
                "lns_improvements ({}) > lns_iterations ({})",
                st.lns_improvements,
                st.lns_iterations
            );
            if let Some(prev) = prev_stats {
                assert!(
                    st.nodes >= prev.nodes,
                    "nodes regressed: {} < {}",
                    st.nodes,
                    prev.nodes
                );
                assert!(
                    st.backtracks >= prev.backtracks,
                    "backtracks regressed: {} < {}",
                    st.backtracks,
                    prev.backtracks
                );
                assert!(
                    st.lns_iterations >= prev.lns_iterations,
                    "lns_iterations regressed: {} < {}",
                    st.lns_iterations,
                    prev.lns_iterations
                );
                assert!(
                    st.lns_improvements >= prev.lns_improvements,
                    "lns_improvements regressed: {} < {}",
                    st.lns_improvements,
                    prev.lns_improvements
                );
                assert!(
                    st.max_epoch_reached >= prev.max_epoch_reached,
                    "max_epoch_reached regressed: {} < {}",
                    st.max_epoch_reached,
                    prev.max_epoch_reached
                );
            }
            prev_stats = Some(st);
        }

        let evaluator = CompiledEvaluator::from_model(&model);
        let mut scratch = evaluator.new_scratch();
        let mut prev_obj = f64::INFINITY;
        for inc in &incumbents {
            assert!(
                evaluator
                    .is_feasible(&inc.base_values, &mut scratch)
                    .unwrap()
            );
            let exact = evaluator
                .eval_objective(&inc.base_values, &mut scratch)
                .unwrap();
            assert!((exact - inc.objective).abs() < 1e-9);
            assert!(
                inc.objective < prev_obj - OBJECTIVE_IMPROVEMENT_EPS,
                "Incumbent stream must be strictly decreasing: prev={prev_obj}, cur={}",
                inc.objective
            );
            prev_obj = inc.objective;
        }

        let best = outcome.best_solution.as_ref().expect("best solution");
        assert!((best.objective - incumbents.last().unwrap().objective).abs() < 1e-12);

        for snap in &snapshots {
            assert_eq!(snap.base_states.len(), model.num_base_vars());
            assert!(
                snap.stats.lns_improvements <= snap.stats.lns_iterations,
                "lns_improvements ({}) > lns_iterations ({})",
                snap.stats.lns_improvements,
                snap.stats.lns_iterations
            );
        }
        assert!(outcome.stats.lns_iterations > 0);
        assert!(outcome.stats.lns_improvements <= outcome.stats.lns_iterations);
        assert!(outcome.stats.solutions_found >= incumbents.len() as u64);
    }

    #[test]
    fn portfolio_respects_external_cancel_token_promptly() {
        let (model, plan) = build_multi_epoch_matching_model(8, 4);
        let cfg = HeuristicConfig {
            seed: 0x4D02_0004,
            stop_on_first_solution: false,
            time_limit_ms: None,
            max_nodes: None,
            max_restarts: None,
            threads: Some(4),
            snapshot_interval_ms: 0,
            ..Default::default()
        };

        // Case A: pre-cancelled token (fast-path without spawning OS threads).
        let pre_cancel = CancelToken::new();
        pre_cancel.cancel();
        let mut finished_a = 0usize;
        let out_a =
            HeuristicSolver::solve_portfolio_with_events(&model, &plan, &cfg, &pre_cancel, |ev| {
                if matches!(ev, IrSolverEvent::Finished(_)) {
                    finished_a += 1;
                }
            })
            .unwrap();
        assert_eq!(out_a.status, SolveStatus::Stopped);
        assert_eq!(finished_a, 1);

        // Case B: cancel triggered strictly from `IrSolverEvent::Snapshot`.
        let cancel_snap = CancelToken::new();
        let cancel_snap_cb = cancel_snap.clone();
        let mut snapshot_triggered = false;
        let mut finished_snap = 0usize;
        let out_snap =
            HeuristicSolver::solve_portfolio_with_events(&model, &plan, &cfg, &cancel_snap, |ev| {
                match ev {
                    IrSolverEvent::Snapshot(_) => {
                        snapshot_triggered = true;
                        cancel_snap_cb.cancel();
                    }
                    IrSolverEvent::Finished(_) => finished_snap += 1,
                    IrSolverEvent::Incumbent(_) | IrSolverEvent::ParetoArchive(_) => {}
                }
            })
            .unwrap();
        assert!(snapshot_triggered, "Snapshot callback must fire and cancel");
        assert_eq!(out_snap.status, SolveStatus::Stopped);
        assert_eq!(finished_snap, 1);

        // Case C: cancel triggered strictly from `IrSolverEvent::Incumbent`.
        let cancel_inc = CancelToken::new();
        let cancel_inc_cb = cancel_inc.clone();
        let mut incumbent_triggered = false;
        let mut finished_inc = 0usize;
        let out_inc =
            HeuristicSolver::solve_portfolio_with_events(&model, &plan, &cfg, &cancel_inc, |ev| {
                match ev {
                    IrSolverEvent::Incumbent(_) => {
                        incumbent_triggered = true;
                        cancel_inc_cb.cancel();
                    }
                    IrSolverEvent::Finished(_) => finished_inc += 1,
                    IrSolverEvent::Snapshot(_) | IrSolverEvent::ParetoArchive(_) => {}
                }
            })
            .unwrap();
        assert!(
            incumbent_triggered,
            "Incumbent callback must fire and cancel"
        );
        assert_eq!(out_inc.status, SolveStatus::Stopped);
        assert!(out_inc.best_solution.is_some());
        assert_eq!(finished_inc, 1);
    }

    #[test]
    fn portfolio_callback_panic_cancels_siblings_and_propagates_cleanly() {
        let (model, plan) = build_multi_epoch_matching_model(8, 4);
        let cfg = HeuristicConfig {
            seed: 0x4D02_0008,
            stop_on_first_solution: false,
            time_limit_ms: None,
            max_nodes: None,
            max_restarts: None,
            threads: Some(4),
            snapshot_interval_ms: 0,
            ..Default::default()
        };

        // Case A: panic inside `on_event` on first `Incumbent` (may execute on any worker k >= 0).
        let res_inc = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = HeuristicSolver::solve_portfolio_with_events(
                &model,
                &plan,
                &cfg,
                &CancelToken::new(),
                |ev| {
                    if matches!(ev, IrSolverEvent::Incumbent(_)) {
                        panic!("intentional incumbent callback panic");
                    }
                },
            );
        }));
        let payload_inc = res_inc.expect_err("callback panic on Incumbent must propagate");
        let msg_inc = payload_inc
            .downcast_ref::<&str>()
            .copied()
            .unwrap_or_default();
        assert_eq!(msg_inc, "intentional incumbent callback panic");

        // Case B: panic inside `on_event` on `Snapshot`.
        let res_snap = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut snaps = 0usize;
            let _ = HeuristicSolver::solve_portfolio_with_events(
                &model,
                &plan,
                &cfg,
                &CancelToken::new(),
                |ev| {
                    if matches!(ev, IrSolverEvent::Snapshot(_)) {
                        snaps += 1;
                        if snaps >= 2 {
                            panic!("intentional snapshot callback panic");
                        }
                    }
                },
            );
        }));
        let payload_snap = res_snap.expect_err("callback panic on Snapshot must propagate");
        let msg_snap = payload_snap
            .downcast_ref::<&str>()
            .copied()
            .unwrap_or_default();
        assert_eq!(msg_snap, "intentional snapshot callback panic");
    }

    #[test]
    fn portfolio_exact_infeasible_and_exhausted_soundness() {
        // Subcase A: Root-infeasible model -> pre-scope fast path returns exact Infeasible.
        {
            let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
            let x = b.declare_base_var("x", VarKind::Bool).unwrap();
            let e1 = b.lin_expr([(NodeId::Base(x), 1)], 0);
            let e2 = b.lin_expr([(NodeId::Base(x), 1)], 0);
            b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e1, 0)), "x0");
            b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e2, 1)), "x1");
            let model = b.build().unwrap();
            let plan = EpochPlan::single(&model);
            let cfg = HeuristicConfig {
                threads: Some(4),
                ..Default::default()
            };
            let out =
                HeuristicSolver::solve_portfolio(&model, &plan, &cfg, &CancelToken::new()).unwrap();
            assert_eq!(out.status, SolveStatus::Infeasible);
            assert!(out.best_solution.is_none());
        }

        // Subcase B: Non-root-infeasible model with generous budget -> exact Infeasible.
        let (inf_model, inf_plan) = build_non_root_infeasible_model();
        {
            let cfg = HeuristicConfig {
                seed: 0x4D02_0005,
                epoch_backtrack_budget: 1024,
                luby_unit: 4096,
                threads: Some(4),
                ..Default::default()
            };
            let out =
                HeuristicSolver::solve_portfolio(&inf_model, &inf_plan, &cfg, &CancelToken::new())
                    .unwrap();
            assert_eq!(out.status, SolveStatus::Infeasible);
            assert!(out.best_solution.is_none());
        }

        // Subcase C: Same non-root-infeasible model with tight incomplete cut -> Stopped (never false Infeasible).
        {
            let cfg = HeuristicConfig {
                seed: 0x4D02_0006,
                epoch_backtrack_budget: 1,
                luby_unit: 1,
                max_restarts: Some(1),
                threads: Some(4),
                ..Default::default()
            };
            let out =
                HeuristicSolver::solve_portfolio(&inf_model, &inf_plan, &cfg, &CancelToken::new())
                    .unwrap();
            assert_eq!(out.status, SolveStatus::Stopped);
            assert!(out.best_solution.is_none());
        }

        // Subcase D: Small feasible model with unique solution (0 untried choices on first solution)
        // -> exact Exhausted.
        {
            let mut b: IrBuilder<&str, &str, &str, &str> = IrBuilder::new();
            let a = b.declare_base_var("a", VarKind::Bool).unwrap();
            let c = b.declare_base_var("c", VarKind::Bool).unwrap();
            // a == 1, c == 1 are fixed at root -> exercises 0-free-vars pre-scope Exhausted.
            let ea = b.lin_expr([(NodeId::Base(a), 1)], 0);
            let ec = b.lin_expr([(NodeId::Base(c), 1)], 0);
            b.add_constraint(ConstraintExpr::Linear(LinPred::eq(ea, 1)), "fa");
            b.add_constraint(ConstraintExpr::Linear(LinPred::eq(ec, 1)), "fc");
            let model = b.build().unwrap();
            let plan = EpochPlan::single(&model);
            let cfg = HeuristicConfig {
                threads: Some(4),
                ..Default::default()
            };
            let out =
                HeuristicSolver::solve_portfolio(&model, &plan, &cfg, &CancelToken::new()).unwrap();
            assert_eq!(out.status, SolveStatus::Exhausted);
            assert_eq!(out.best_solution.unwrap().base_values, vec![1, 1]);
        }

        // Subcase E: Multi-worker spawned exact Exhausted (free vars > 0; unique feasible
        // solution reached on the final branch after exhausting the infeasible first branch).
        {
            let mut b: IrBuilder<&str, &str, &str, &str> = IrBuilder::new();
            let s = b.declare_base_var("s", VarKind::Bool).unwrap();
            let va = b.declare_base_var("a", VarKind::Bool).unwrap();
            let vb = b.declare_base_var("b", VarKind::Bool).unwrap();
            let vc = b.declare_base_var("c", VarKind::Bool).unwrap();

            let e_ab = b.lin_expr([(NodeId::Base(va), 1), (NodeId::Base(vb), 1)], 0);
            let e_bc = b.lin_expr([(NodeId::Base(vb), 1), (NodeId::Base(vc), 1)], 0);
            let e_ac = b.lin_expr([(NodeId::Base(va), 1), (NodeId::Base(vc), 1)], 0);
            let e_abc1 = b.lin_expr(
                [
                    (NodeId::Base(va), 1),
                    (NodeId::Base(vb), 1),
                    (NodeId::Base(vc), 1),
                ],
                0,
            );
            let e_abc2 = b.lin_expr(
                [
                    (NodeId::Base(va), 1),
                    (NodeId::Base(vb), 1),
                    (NodeId::Base(vc), 1),
                ],
                0,
            );
            b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_ab, 1)), "ab");
            b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_bc, 1)), "bc");
            b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_ac, 1)), "ac");
            b.add_constraint(
                ConstraintExpr::Implies {
                    cond: BoolLit::Pos(NodeId::Base(s)),
                    target: LinPred::leq(e_abc1, 1),
                },
                "s_infeas",
            );
            b.add_constraint(
                ConstraintExpr::Implies {
                    cond: BoolLit::Neg(NodeId::Base(s)),
                    target: LinPred::geq(e_abc2, 3),
                },
                "not_s_unique",
            );
            let e_obj = b.lin_expr([(NodeId::Base(s), 1)], 0);
            b.add_objective_tagged(ObjectiveWeight::integer(-100), e_obj, "prefer_s");

            let model = b.build().unwrap();
            let plan = EpochPlan {
                epochs: vec![
                    Epoch {
                        label: "E0".into(),
                        vars: vec![s],
                        visual_week: Some(0),
                    },
                    Epoch {
                        label: "E1".into(),
                        vars: vec![va, vb, vc],
                        visual_week: Some(1),
                    },
                ],
            };
            let cfg = HeuristicConfig {
                seed: 0x4D02_0007,
                initial_noise: 0.0,
                epoch_backtrack_budget: 1024,
                luby_unit: 4096,
                threads: Some(4),
                ..Default::default()
            };
            let out =
                HeuristicSolver::solve_portfolio(&model, &plan, &cfg, &CancelToken::new()).unwrap();
            assert_eq!(out.status, SolveStatus::Exhausted);
            assert_eq!(out.best_solution.unwrap().base_values, vec![0, 1, 1, 1]);
        }
    }

    #[test]
    fn portfolio_cooperative_elite_sync_imports_peer_incumbent_without_spurious_events() {
        let num_vars = 6;
        let root_fixed = vec![false; num_vars];
        let clock = MonotonicClock::start();
        let mut emitted = Vec::new();
        let mut on_event = |ev: IrSolverEvent| emitted.push(ev);

        let hub = SharedEliteHub::new(
            &mut on_event,
            2,
            num_vars,
            num_vars,
            DEFAULT_ELITE_POOL_CAPACITY,
            root_fixed.clone(),
            vec![("E0".to_string(), Some(0))],
            20,
            12,
            clock,
            false,
            None,
            &ParetoConfig::default(),
        );
        let mut w0 = PortfolioWorker::new(0, &hub);
        let mut w1 = PortfolioWorker::new(1, &hub);

        // Worker 0 publishes a strong incumbent (obj = 10.0) -> becomes leader and emits 1 Incumbent.
        let w0_vals = vec![1, 0, 1, 0, 1, 0];
        let w0_stats = SolverStats {
            nodes: 100,
            backtracks: 15,
            propagations: 400,
            restarts: 1,
            inter_epoch_rollbacks: 2,
            solutions_found: 1,
            current_objective: Some(10.0),
            best_objective: Some(10.0),
            max_epoch_reached: 4,
            lns_iterations: 5,
            lns_improvements: 1,
            ..Default::default()
        };
        assert!(w0.publish_incumbent(&w0_vals, 10.0, None, &root_fixed, &w0_stats));
        assert_eq!(hub.lock_state().leader_worker, 0);
        assert_eq!(hub.best_revision(), 1);
        assert_eq!(w0.last_seen_revision, 1);
        assert_eq!(w1.last_seen_revision, 0);

        // Worker 1 records stats and has a worse local best (50.0).
        let w1_vals = vec![0, 1, 0, 1, 0, 1];
        let mut w1_stats = SolverStats {
            nodes: 80,
            backtracks: 9,
            propagations: 250,
            restarts: 2,
            inter_epoch_rollbacks: 3,
            solutions_found: 2,
            current_objective: Some(50.0),
            best_objective: Some(50.0),
            max_epoch_reached: 6,
            lns_iterations: 7,
            lns_improvements: 2,
            ..Default::default()
        };
        w1.finish_worker(&w1_stats, None);

        let mut w1_pool = ElitePool::new(num_vars, num_vars);
        w1_pool.try_insert(&w1_vals, 50.0, &root_fixed);
        let mut w1_best = Some(IncumbentSolution {
            base_values: w1_vals.clone(),
            objective: 50.0,
            stats: w1_stats.clone(),
            source: IncumbentSource::HeuristicWorker(1),
        });

        // Worker 1 syncs peer elites on revision mismatch -> silently imports w0's incumbent.
        assert_ne!(w1.hub.best_revision(), w1.last_seen_revision);
        let imported = w1.sync_elites_into(&mut w1_pool, &root_fixed, &mut w1_best, &mut w1_stats);
        assert!(imported);
        assert_eq!(w1.last_seen_revision, 1);
        assert_eq!(w1_best.as_ref().unwrap().base_values, w0_vals);
        assert!((w1_best.as_ref().unwrap().objective - 10.0).abs() < 1e-12);
        assert_eq!(
            w1_best.as_ref().unwrap().source,
            IncumbentSource::HeuristicWorker(0)
        );
        assert_eq!(w1_stats.best_objective, Some(10.0));
        // Must NOT bump local solutions_found or lns_improvements!
        assert_eq!(w1_stats.solutions_found, 2);
        assert_eq!(w1_stats.lns_improvements, 2);
        assert_eq!(w1_pool.best().unwrap().values, w0_vals);

        // Also verify `sync_elites_into` propagates `source` when `local_best` starts as `None`.
        let mut w1_none_best = None;
        let mut w1_none_pool = ElitePool::new(num_vars, num_vars);
        let mut w1_none_stats = SolverStats::default();
        assert!(w1.sync_elites_into(
            &mut w1_none_pool,
            &root_fixed,
            &mut w1_none_best,
            &mut w1_none_stats
        ));
        assert_eq!(
            w1_none_best.as_ref().unwrap().source,
            IncumbentSource::HeuristicWorker(0)
        );

        // Second sync sees matching revision (no-op fast path in SearchEngine).
        assert_eq!(w1.hub.best_revision(), w1.last_seen_revision);

        // Verify exact HubState::aggregated_stats.
        let agg = hub.lock_state().aggregated_stats(42);
        assert_eq!(agg.nodes, 180);
        assert_eq!(agg.backtracks, 24);
        assert_eq!(agg.propagations, 650);
        assert_eq!(agg.restarts, 3);
        assert_eq!(agg.inter_epoch_rollbacks, 5);
        assert_eq!(agg.solutions_found, 3);
        assert_eq!(agg.lns_iterations, 12);
        assert_eq!(agg.lns_improvements, 3);
        assert_eq!(agg.max_epoch_reached, 6);
        assert_eq!(agg.original_constraints, 20);
        assert_eq!(agg.presolved_constraints, 12);
        assert_eq!(agg.best_bound, None);
        assert_eq!(agg.elapsed_ms, 42);
        assert!(agg.first_solution_ms.is_some());
        assert_eq!(agg.best_objective, Some(10.0));
        assert_eq!(agg.current_objective, Some(10.0));

        drop(hub);
        // Only the single global Incumbent from Worker 0 was emitted (zero spurious events from sync).
        assert_eq!(emitted.len(), 1);
        assert!(matches!(
            emitted[0],
            IrSolverEvent::Incumbent(ref inc)
                if (inc.objective - 10.0).abs() < 1e-12
                    && inc.source == IncumbentSource::HeuristicWorker(0)
                    && inc.stats.first_solution_ms.is_some()
        ));
    }

    /// Build a 2-basin combination-lock trap model:
    /// - Epochs 0..20: 20 lock variables `k_0..k_19` (weight -10 each; `sum = -200` when all 1)
    /// - Extra `any_k = BoolOr(k_0..k_19)`
    /// - Epochs 20..45: 25 penalty variables `x_0..x_24` (weight +10 each; `sum = +250` when all 1)
    /// - Constraints: `any_k == 1 => x_i >= 1` for all `i in 0..25`.
    ///
    /// Whenever any `k_j == 1`, all 25 `x_i` are forced to `1`, so the best objective in the
    /// `any_k == 1` basin is `k = [1; 20], x = [1; 25]` with objective `+50.0`. Escaping to
    /// `any_k == 0` requires simultaneously setting all 20 lock variables to `0` against their
    /// negative weight (unreachable by local LNS or Large Ruin, which frees <= 35% of epochs).
    /// Injecting `k = [0; 20], x = [1, 1, 0, ...]` (obj = `+20.0`) lets LNS reactively import
    /// the new basin and immediately polish `x_0, x_1` to `0` (obj = `0.0`).
    fn build_two_basin_trap_model() -> (IrModel<String, String, String, String>, EpochPlan) {
        const NUM_LOCKS: usize = 20;
        const NUM_PENALTIES: usize = 25;

        let mut b: IrBuilder<String, String, String, String> = IrBuilder::new();
        let mut epochs = Vec::with_capacity(NUM_LOCKS + NUM_PENALTIES);
        let mut lock_lits = Vec::with_capacity(NUM_LOCKS);

        for j in 0..NUM_LOCKS {
            let k = b.declare_base_var(format!("k_{j}"), VarKind::Bool).unwrap();
            let e_k = b.lin_expr([(NodeId::Base(k), 1)], 0);
            b.add_objective_tagged(ObjectiveWeight::integer(-10), e_k, format!("lock_{j}"));
            lock_lits.push(BoolLit::Pos(NodeId::Base(k)));
            epochs.push(Epoch {
                label: format!("K{j}"),
                vars: vec![k],
                visual_week: Some(j),
            });
        }

        let lock_slice = b.bool_lits(lock_lits);
        let any_k = b
            .define_extra("any_k".into(), ExtraDef::BoolOr(lock_slice))
            .unwrap();

        for i in 0..NUM_PENALTIES {
            let x = b.declare_base_var(format!("x_{i}"), VarKind::Bool).unwrap();
            let e_x = b.lin_expr([(NodeId::Base(x), 1)], 0);
            b.add_constraint(
                ConstraintExpr::Implies {
                    cond: BoolLit::Pos(NodeId::Extra(any_k)),
                    target: LinPred::geq(e_x, 1),
                },
                format!("any_k_imp_{i}"),
            );
            let e_obj = b.lin_expr([(NodeId::Base(x), 1)], 0);
            b.add_objective_tagged(ObjectiveWeight::integer(10), e_obj, format!("pen_{i}"));
            epochs.push(Epoch {
                label: format!("X{i}"),
                vars: vec![x],
                visual_week: Some(NUM_LOCKS + i),
            });
        }

        let model = b.build().unwrap();
        (model, EpochPlan { epochs })
    }

    #[test]
    fn cooperative_external_incumbent_imported_and_improved_by_lns_workers() {
        let (model, plan) = build_two_basin_trap_model();
        let cfg = HeuristicConfig {
            seed: 0x5400_0001,
            initial_noise: 0.0,
            stop_on_first_solution: false,
            lns_enabled: true,
            snapshot_interval_ms: 10,
            ..Default::default()
        };
        let cancel = CancelToken::new();
        let mut incumbents = Vec::new();
        let mut finished = Vec::new();

        let outcome = run_cooperative_portfolio(
            &model,
            &plan,
            &cfg,
            2,
            &cancel,
            |ev| match ev {
                IrSolverEvent::Incumbent(inc) => incumbents.push(inc),
                IrSolverEvent::Finished(out) => finished.push(out),
                IrSolverEvent::Snapshot(_) | IrSolverEvent::ParetoArchive(_) => {}
            },
            |hub, evaluator| -> Result<(), &'static str> {
                let first = hub
                    .wait_for_first_incumbent(Duration::from_secs(5), &cancel)
                    .expect("heuristic workers must find initial trap incumbent");
                assert!(
                    first.2 >= 50.0 - 1e-9,
                    "expected initial trap incumbent obj >= 50.0, got {}",
                    first.2
                );

                // External injects a strictly better incumbent in the unlocked basin:
                // k = [0; 20], x_0 = 1, x_1 = 1, x_2..24 = 0 -> obj = 20.0.
                let mut injected = vec![0i64; model.num_base_vars()];
                injected[20] = 1;
                injected[21] = 1;
                let mut scratch = evaluator.new_scratch();
                assert!(evaluator.is_feasible(&injected, &mut scratch).unwrap());
                let inj_obj = evaluator.eval_objective(&injected, &mut scratch).unwrap();
                assert!((inj_obj - 20.0).abs() < 1e-9);
                assert!(hub.submit_external_incumbent(&injected, inj_obj));

                // Submitting a duplicate or worse incumbent returns false.
                assert!(!hub.submit_external_incumbent(&injected, inj_obj));
                let mut worse = injected.clone();
                worse[22] = 1;
                assert!(!hub.submit_external_incumbent(&worse, 30.0));

                // Wait for LNS workers to reactively import obj=20.0 and polish it down to 0.0.
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline {
                    if let Some((_, _, obj)) = hub.snapshot_best()
                        && obj < 1.0
                    {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                hub.cancel_all();
                Ok(())
            },
        )
        .unwrap();

        let best = outcome.best_solution.as_ref().expect("best solution");
        assert!(
            best.objective < 1.0,
            "expected LNS workers to polish injected incumbent (20.0) to 0.0, got {}",
            best.objective
        );
        assert_eq!(best.base_values, vec![0i64; model.num_base_vars()]);
        assert!(
            incumbents.len() >= 3,
            "expected >=50.0 -> 20.0 -> 0.0 stream"
        );
        for pair in incumbents.windows(2) {
            assert!(
                pair[1].objective < pair[0].objective - OBJECTIVE_IMPROVEMENT_EPS,
                "incumbent stream must be strictly decreasing: {:?}",
                incumbents.iter().map(|i| i.objective).collect::<Vec<_>>()
            );
        }
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0], outcome);
    }

    #[test]
    fn cooperative_report_exact_proof_optimal_stops_workers_and_clamps_bound() {
        let (model, plan) = build_multi_epoch_matching_model(6, 4);
        let cfg = HeuristicConfig {
            seed: 0x5400_0002,
            stop_on_first_solution: false,
            time_limit_ms: None,
            max_nodes: None,
            max_restarts: None,
            snapshot_interval_ms: 10,
            ..Default::default()
        };
        let cancel = CancelToken::new();
        let mut finished = Vec::new();
        let mut snapshots = Vec::new();

        let start = Instant::now();
        let outcome = run_cooperative_portfolio(
            &model,
            &plan,
            &cfg,
            2,
            &cancel,
            |ev| match ev {
                IrSolverEvent::Finished(out) => finished.push(out),
                IrSolverEvent::Snapshot(snap) => snapshots.push(snap),
                IrSolverEvent::Incumbent(_) | IrSolverEvent::ParetoArchive(_) => {}
            },
            |hub, _evaluator| -> Result<(), &'static str> {
                let (_, _, best_obj) = hub
                    .wait_for_first_incumbent(Duration::from_secs(5), &cancel)
                    .expect("expected heuristic incumbent");

                // Sentinels & non-finite bounds must be ignored for `best_bound`, while `exact_nodes` updates.
                hub.update_dual_bound(f64::NAN, 10);
                hub.update_dual_bound(f64::INFINITY, 15);
                hub.update_dual_bound(1e50, 20);
                hub.update_dual_bound(-1e50, 25);

                // Deliberately report a slightly overshot bound to verify `finalize` clamps <= best_obj.
                hub.update_dual_bound(best_obj + 0.5, 42);

                assert!(hub.report_exact_proof(ExactProof::Optimal));
                // Duplicate or contradictory proofs must be rejected.
                assert!(!hub.report_exact_proof(ExactProof::Optimal));
                assert!(!hub.report_exact_proof(ExactProof::Infeasible));
                Ok(())
            },
        )
        .unwrap();

        assert!(
            start.elapsed() < Duration::from_secs(5),
            "ExactProof::Optimal must stop unbounded workers promptly"
        );
        assert_eq!(outcome.status, SolveStatus::Optimal);
        let best = outcome.best_solution.as_ref().expect("optimal incumbent");
        assert_eq!(outcome.stats.exact_nodes, 42);
        let bound = outcome
            .stats
            .best_bound
            .expect("Optimal outcome must carry best_bound");
        assert!(
            bound <= best.objective + 1e-12,
            "best_bound ({bound}) must be clamped <= best_objective ({})",
            best.objective
        );
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0], outcome);
        assert!(!snapshots.is_empty());
    }

    #[test]
    fn cooperative_report_exact_proof_infeasible_stops_workers() {
        let (model, plan) = build_non_root_infeasible_model();

        // Case A: 0 heuristic workers — Optimal guard rejected without incumbent, Infeasible accepted.
        {
            let cfg = HeuristicConfig::default();
            let cancel = CancelToken::new();
            let out = run_cooperative_portfolio(
                &model,
                &plan,
                &cfg,
                0,
                &cancel,
                |_| {},
                |hub, _eval| -> Result<(), &'static str> {
                    assert!(!hub.report_exact_proof(ExactProof::Optimal));
                    hub.update_dual_bound(f64::INFINITY, 7);
                    assert!(hub.report_exact_proof(ExactProof::Infeasible));
                    assert!(!hub.report_exact_proof(ExactProof::Infeasible));
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(out.status, SolveStatus::Infeasible);
            assert!(out.best_solution.is_none());
            assert_eq!(out.stats.exact_nodes, 7);
            assert_eq!(out.stats.best_bound, None);
        }

        // Case B: 2 unbounded incomplete heuristic workers (tight cuts prevent exact proof on their own)
        // stopped immediately by external `ExactProof::Infeasible`.
        {
            let cfg = HeuristicConfig {
                seed: 0x5400_0003,
                epoch_backtrack_budget: 1,
                luby_unit: 1,
                max_restarts: None,
                time_limit_ms: None,
                ..Default::default()
            };
            let cancel = CancelToken::new();
            let start = Instant::now();
            let out = run_cooperative_portfolio(
                &model,
                &plan,
                &cfg,
                2,
                &cancel,
                |_| {},
                |hub, _eval| -> Result<(), &'static str> {
                    std::thread::sleep(Duration::from_millis(15));
                    hub.update_dual_bound(f64::NEG_INFINITY, 15);
                    assert!(hub.report_exact_proof(ExactProof::Infeasible));
                    Ok(())
                },
            )
            .unwrap();
            assert!(start.elapsed() < Duration::from_secs(5));
            assert_eq!(out.status, SolveStatus::Infeasible);
            assert!(out.best_solution.is_none());
            assert_eq!(out.stats.exact_nodes, 15);
        }
    }

    #[test]
    fn cooperative_zero_heuristic_workers_exact_only_mode() {
        let (model, plan) = build_multi_epoch_matching_model(4, 3);
        let cfg = HeuristicConfig {
            seed: 0x5400_0004,
            elite_pool_capacity: 8,
            ..Default::default()
        };
        let cancel = CancelToken::new();

        let mut incumbents = Vec::new();
        let mut snapshots = Vec::new();
        let mut finished = Vec::new();

        // Build two distinct feasible solutions for 4 weeks x 3 groups (num_base_vars = 36):
        // x_{g}_{s}_{w} index = (g * 3 + s) * 4 + w.
        let make_perm_sol = |shift_per_week: usize| {
            let mut vals = vec![0i64; model.num_base_vars()];
            for w in 0..4 {
                for g in 0..3 {
                    let s = (g + w * shift_per_week) % 3;
                    let idx = (g * 3 + s) * 4 + w;
                    vals[idx] = 1;
                }
            }
            vals
        };
        let sol_repeat = make_perm_sol(0); // same slot every week -> high repeat penalty
        let sol_rotate = make_perm_sol(1); // rotates slot every week -> zero repeat penalty

        let outcome = run_cooperative_portfolio(
            &model,
            &plan,
            &cfg,
            0,
            &cancel,
            |ev| match ev {
                IrSolverEvent::Incumbent(inc) => incumbents.push(inc),
                IrSolverEvent::Snapshot(snap) => snapshots.push(snap),
                IrSolverEvent::ParetoArchive(_) => {}
                IrSolverEvent::Finished(out) => finished.push(out),
            },
            |hub, evaluator| -> Result<(), &'static str> {
                assert!(hub.snapshot_best().is_none());
                assert!(hub.snapshot_elites().is_empty());

                let mut scratch = evaluator.new_scratch();
                assert!(evaluator.is_feasible(&sol_repeat, &mut scratch).unwrap());
                assert!(evaluator.is_feasible(&sol_rotate, &mut scratch).unwrap());
                let obj_repeat = evaluator.eval_objective(&sol_repeat, &mut scratch).unwrap();
                let obj_rotate = evaluator.eval_objective(&sol_rotate, &mut scratch).unwrap();
                assert!(obj_rotate < obj_repeat - OBJECTIVE_IMPROVEMENT_EPS);

                // Dual bound monotonicity & sentinel filtering.
                hub.update_dual_bound(5.0, 10);
                hub.update_dual_bound(3.0, 20); // lower than 5.0 -> ignored for bound, nodes updated
                hub.update_dual_bound(1e40, 25); // sentinel -> ignored for bound

                // Wrong-length candidate must be rejected cleanly.
                assert!(!hub.submit_external_incumbent(&[0, 1], 1.0));
                assert!(!hub.submit_external_incumbent(&sol_repeat, f64::NAN));

                assert!(hub.submit_external_incumbent(&sol_repeat, obj_repeat));
                assert!(hub.submit_external_incumbent(&sol_rotate, obj_rotate));

                let (rev, best_vals, best_obj) = hub.snapshot_best().unwrap();
                assert!(rev >= 2);
                assert_eq!(best_vals, sol_rotate);
                assert!((best_obj - obj_rotate).abs() < 1e-12);
                assert_eq!(hub.snapshot_elites().len(), 2);

                hub.update_dual_bound(obj_rotate, 100);
                assert!(hub.report_exact_proof(ExactProof::Optimal));
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(outcome.status, SolveStatus::Optimal);
        assert_eq!(outcome.stats.nodes, 0);
        assert_eq!(outcome.stats.exact_nodes, 100);
        assert_eq!(outcome.stats.solutions_found, 2);
        let best = outcome.best_solution.as_ref().unwrap();
        assert_eq!(best.base_values, sol_rotate);
        assert_eq!(outcome.stats.best_bound, Some(best.objective));
        assert_eq!(outcome.stats.current_objective, Some(best.objective));
        assert_eq!(incumbents.len(), 2);
        for inc in &incumbents {
            assert_eq!(inc.stats.current_objective, Some(inc.objective));
            assert_eq!(inc.stats.best_objective, Some(inc.objective));
        }
        assert!(incumbents[1].objective < incumbents[0].objective - OBJECTIVE_IMPROVEMENT_EPS);
        assert!(snapshots.len() >= 3);
        for snap in &snapshots {
            assert_eq!(snap.base_states.len(), model.num_base_vars());
        }
        assert!(
            snapshots
                .last()
                .unwrap()
                .base_states
                .contains(&BaseVarVisualState::Positive)
        );
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0], outcome);
    }

    #[test]
    fn cooperative_single_heuristic_worker_plus_external() {
        let (model, plan) = build_multi_epoch_matching_model(5, 3);
        let cfg = HeuristicConfig {
            seed: 0x5400_0005,
            stop_on_first_solution: false,
            snapshot_interval_ms: 10,
            ..Default::default()
        };
        let cancel = CancelToken::new();

        let outcome = run_cooperative_portfolio(
            &model,
            &plan,
            &cfg,
            1,
            &cancel,
            |_| {},
            |hub, evaluator| -> Result<(), &'static str> {
                let (rev, vals, obj) = hub
                    .wait_for_first_incumbent(Duration::from_secs(5), &cancel)
                    .expect("single heuristic worker must produce an incumbent");
                assert!(rev >= 1);
                assert!(hub.best_revision() >= rev);
                let mut scratch = evaluator.new_scratch();
                assert!(evaluator.is_feasible(&vals, &mut scratch).unwrap());
                let exact = evaluator.eval_objective(&vals, &mut scratch).unwrap();
                assert!((exact - obj).abs() < 1e-9);
                assert!(!hub.snapshot_elites().is_empty());

                hub.update_dual_bound(obj - 1.0, 12);
                assert!(hub.report_exact_proof(ExactProof::Optimal));
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(outcome.status, SolveStatus::Optimal);
        let best = outcome
            .best_solution
            .as_ref()
            .expect("Optimal outcome must carry best_solution");
        assert!(outcome.stats.nodes > 0);
        assert_eq!(outcome.stats.exact_nodes, 12);
        assert_eq!(outcome.stats.best_bound, Some(best.objective));
    }

    #[test]
    fn cooperative_wait_for_first_incumbent_and_root_infeasible_short_circuit() {
        // Subcase A: prompt Condvar wakeup when heuristic workers find an incumbent.
        {
            let (model, plan) = build_multi_epoch_matching_model(5, 3);
            let cfg = HeuristicConfig {
                seed: 0x5400_0006,
                ..Default::default()
            };
            let cancel = CancelToken::new();
            let mut waited = Duration::ZERO;
            let _ = run_cooperative_portfolio(
                &model,
                &plan,
                &cfg,
                2,
                &cancel,
                |_| {},
                |hub, _eval| -> Result<(), &'static str> {
                    let t0 = Instant::now();
                    let found = hub.wait_for_first_incumbent(Duration::from_secs(5), &cancel);
                    waited = t0.elapsed();
                    assert!(found.is_some(), "expected prompt wakeup on first incumbent");
                    hub.cancel_all();
                    Ok(())
                },
            )
            .unwrap();
            assert!(
                waited < Duration::from_secs(2),
                "Condvar wakeup took too long: {waited:?}"
            );
        }

        // Subcase B: timeout returns None cleanly without hanging.
        {
            let (model, plan) = build_multi_epoch_matching_model(3, 2);
            let cfg = HeuristicConfig::default();
            let cancel = CancelToken::new();
            let mut got = Some((0u64, Vec::new(), 0.0));
            let t0 = Instant::now();
            let _ = run_cooperative_portfolio(
                &model,
                &plan,
                &cfg,
                0,
                &cancel,
                |_| {},
                |hub, _eval| -> Result<(), &'static str> {
                    got = hub.wait_for_first_incumbent(Duration::from_millis(60), &cancel);
                    Ok(())
                },
            )
            .unwrap();
            let elapsed = t0.elapsed();
            assert!(got.is_none());
            assert!(elapsed >= Duration::from_millis(50));
            assert!(elapsed < Duration::from_secs(2));
        }

        // Subcase C: external CancelToken wakes wait_for_first_incumbent promptly (<= ~50 ms slice).
        {
            let (model, plan) = build_multi_epoch_matching_model(3, 2);
            let cfg = HeuristicConfig::default();
            let cancel = CancelToken::new();
            let cancel_trigger = cancel.clone();
            let trigger_thread = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(25));
                cancel_trigger.cancel();
            });
            let t0 = Instant::now();
            let out = run_cooperative_portfolio(
                &model,
                &plan,
                &cfg,
                0,
                &cancel,
                |_| {},
                |hub, _eval| -> Result<(), &'static str> {
                    let res = hub.wait_for_first_incumbent(Duration::from_secs(5), &cancel);
                    assert!(res.is_none());
                    assert!(hub.is_cancelled(&cancel));
                    Ok(())
                },
            )
            .unwrap();
            trigger_thread.join().unwrap();
            assert_eq!(out.status, SolveStatus::Stopped);
            assert!(
                t0.elapsed() < Duration::from_secs(1),
                "external cancel wakeup took too long: {:?}",
                t0.elapsed()
            );
        }

        // Subcase D: root-infeasible model short-circuits BEFORE launching `run_external`.
        {
            let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
            let x = b.declare_base_var("x", VarKind::Bool).unwrap();
            let e1 = b.lin_expr([(NodeId::Base(x), 1)], 0);
            let e2 = b.lin_expr([(NodeId::Base(x), 1)], 0);
            b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e1, 0)), "x0");
            b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e2, 1)), "x1");
            let model = b.build().unwrap();
            let plan = EpochPlan::single(&model);
            let cfg = HeuristicConfig::default();
            let cancel = CancelToken::new();
            let external_called = std::sync::atomic::AtomicBool::new(false);
            let mut events = Vec::new();

            let out = run_cooperative_portfolio(
                &model,
                &plan,
                &cfg,
                2,
                &cancel,
                |ev| events.push(ev),
                |_hub, _eval| -> Result<(), &'static str> {
                    external_called.store(true, Ordering::SeqCst);
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(out.status, SolveStatus::Infeasible);
            assert!(out.best_solution.is_none());
            assert!(
                !external_called.load(Ordering::SeqCst),
                "run_external must not be launched on root-infeasible models"
            );
            assert!(
                events
                    .iter()
                    .any(|ev| matches!(ev, IrSolverEvent::Snapshot(_))),
                "root-infeasible short-circuit must emit at least one Snapshot"
            );
            let finished: Vec<_> = events
                .iter()
                .filter_map(|ev| match ev {
                    IrSolverEvent::Finished(o) => Some(o),
                    _ => None,
                })
                .collect();
            assert_eq!(finished.len(), 1);
            assert_eq!(finished[0], &out);
        }
    }

    #[test]
    fn cooperative_stop_on_first_solution_rejects_false_optimal_after_better_external_incumbent() {
        let (model, plan) = build_multi_epoch_matching_model(4, 3);
        let cfg = HeuristicConfig {
            seed: 0x5400_0008,
            stop_on_first_solution: true,
            ..Default::default()
        };
        let cancel = CancelToken::new();

        let make_perm_sol = |shift_per_week: usize| {
            let mut vals = vec![0i64; model.num_base_vars()];
            for w in 0..4 {
                for g in 0..3 {
                    let s = (g + w * shift_per_week) % 3;
                    let idx = (g * 3 + s) * 4 + w;
                    vals[idx] = 1;
                }
            }
            vals
        };
        let sol_first = make_perm_sol(0);
        let sol_better = make_perm_sol(1);
        let mut incumbents = Vec::new();

        let out = run_cooperative_portfolio(
            &model,
            &plan,
            &cfg,
            0,
            &cancel,
            |ev| {
                if let IrSolverEvent::Incumbent(inc) = ev {
                    incumbents.push(inc);
                }
            },
            |hub, evaluator| -> Result<(), &'static str> {
                let mut scratch = evaluator.new_scratch();
                let obj_first = evaluator.eval_objective(&sol_first, &mut scratch).unwrap();
                let obj_better = evaluator.eval_objective(&sol_better, &mut scratch).unwrap();
                assert!(obj_better < obj_first - OBJECTIVE_IMPROVEMENT_EPS);

                // First incumbent is accepted and triggers stop_on_first_solution cancellation.
                assert!(hub.submit_external_incumbent(&sol_first, obj_first));
                assert!(hub.is_cancelled(&cancel));

                // A strictly better late external incumbent is rejected in stop_on_first_solution mode.
                assert!(!hub.submit_external_incumbent(&sol_better, obj_better));

                // Subsequent Optimal proof must be rejected because the stored incumbent is no
                // longer guaranteed optimal (a strictly better solution was rejected).
                assert!(!hub.report_exact_proof(ExactProof::Optimal));
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(out.status, SolveStatus::FirstSolutionFound);
        assert_eq!(incumbents.len(), 1);
        assert_eq!(out.best_solution.as_ref().unwrap().base_values, sol_first);
    }

    #[test]
    fn cooperative_external_error_and_panic_cancel_workers_and_propagate() {
        let (model, plan) = build_multi_epoch_matching_model(8, 4);
        let unbounded_cfg = HeuristicConfig {
            seed: 0x5400_0007,
            stop_on_first_solution: false,
            time_limit_ms: None,
            max_nodes: None,
            max_restarts: None,
            ..Default::default()
        };

        // Case A: external Err cancels unbounded heuristic workers and propagates CooperativeError::External.
        let cancel_a = CancelToken::new();
        let t0 = Instant::now();
        let err_res = run_cooperative_portfolio(
            &model,
            &plan,
            &unbounded_cfg,
            2,
            &cancel_a,
            |_| {},
            |_hub, _eval| -> Result<(), &'static str> {
                std::thread::sleep(Duration::from_millis(15));
                Err("simulated exact-backend failure")
            },
        );
        assert!(t0.elapsed() < Duration::from_secs(5));
        assert_eq!(
            err_res,
            Err(CooperativeError::External(
                "simulated exact-backend failure"
            ))
        );

        // Case B: external panic triggers CancelOnUnwind, cancels workers cleanly, and propagates panic.
        let cancel_b = CancelToken::new();
        let t1 = Instant::now();
        let panic_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = run_cooperative_portfolio(
                &model,
                &plan,
                &unbounded_cfg,
                2,
                &cancel_b,
                |_| {},
                |_hub, _eval| -> Result<(), &'static str> {
                    std::thread::sleep(Duration::from_millis(15));
                    panic!("intentional external cooperative panic");
                },
            );
        }));
        assert!(t1.elapsed() < Duration::from_secs(5));
        let payload = panic_res.expect_err("external panic must propagate");
        let msg = payload.downcast_ref::<&str>().copied().unwrap_or_default();
        assert_eq!(msg, "intentional external cooperative panic");

        // Case C: heuristic_workers == 0 external Err propagates cleanly.
        let err_zero = run_cooperative_portfolio(
            &model,
            &plan,
            &unbounded_cfg,
            0,
            &CancelToken::new(),
            |_| {},
            |_hub, _eval| -> Result<(), &'static str> { Err("exact-only failure") },
        );
        assert_eq!(
            err_zero,
            Err(CooperativeError::External("exact-only failure"))
        );
    }

    #[test]
    fn portfolio_streams_all_workers_snapshots_and_coherent_first_solution_ms() {
        use std::collections::BTreeSet;

        let (model, plan) = build_multi_epoch_matching_model(8, 4);
        let cfg = HeuristicConfig {
            seed: 0x6102_0001,
            threads: Some(3),
            time_limit_ms: Some(120),
            snapshot_interval_ms: 5,
            ..Default::default()
        };

        let mut snapshots = Vec::new();
        let mut incumbents = Vec::new();
        let mut finished = Vec::new();

        let outcome = HeuristicSolver::solve_portfolio_with_events(
            &model,
            &plan,
            &cfg,
            &CancelToken::new(),
            |ev| match ev {
                IrSolverEvent::Snapshot(snap) => snapshots.push(snap),
                IrSolverEvent::Incumbent(inc) => incumbents.push(inc),
                IrSolverEvent::ParetoArchive(_) => {}
                IrSolverEvent::Finished(out) => finished.push(out),
            },
        )
        .unwrap();

        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0], outcome);
        assert!(!incumbents.is_empty());

        let mut seen_workers = BTreeSet::new();
        let mut observed_first_ms: Option<u64> = None;

        for snap in &snapshots {
            let wid = snap
                .worker_id
                .expect("multi-worker portfolio snapshot must carry worker_id");
            assert!(wid < 3, "unexpected worker_id {wid}");
            seen_workers.insert(wid);

            let local = snap
                .worker_stats
                .as_ref()
                .expect("multi-worker portfolio snapshot must carry worker_stats");
            assert_eq!(snap.local_stats(), local);
            assert!(
                snap.stats.nodes >= local.nodes,
                "aggregated nodes ({}) must be >= worker {wid} local nodes ({})",
                snap.stats.nodes,
                local.nodes
            );

            if let Some(t1) = snap.stats.first_solution_ms {
                if let Some(prev) = observed_first_ms {
                    assert_eq!(t1, prev, "first_solution_ms must stay constant once set");
                } else {
                    observed_first_ms = Some(t1);
                }
            } else {
                assert!(
                    observed_first_ms.is_none(),
                    "first_solution_ms must not revert to None once set"
                );
            }
        }

        assert_eq!(
            seen_workers,
            BTreeSet::from([0, 1, 2]),
            "all 3 workers must stream VisualSnapshots"
        );

        let first_ms = incumbents[0]
            .stats
            .first_solution_ms
            .expect("first Incumbent must carry first_solution_ms");
        for inc in &incumbents {
            assert!(matches!(inc.source, IncumbentSource::HeuristicWorker(w) if w < 3));
            assert_eq!(inc.stats.first_solution_ms, Some(first_ms));
        }

        assert_eq!(outcome.stats.first_solution_ms, Some(first_ms));
        assert_eq!(observed_first_ms, Some(first_ms));
        let best = outcome.best_solution.as_ref().unwrap();
        assert!(matches!(best.source, IncumbentSource::HeuristicWorker(w) if w < 3));

        // Final 3 snapshots emitted by `finalize` must cover all 3 workers, with the winning
        // leader worker strictly last and carrying `outcome.stats`.
        let tail = &snapshots[snapshots.len().saturating_sub(3)..];
        let tail_workers: BTreeSet<usize> = tail.iter().filter_map(|s| s.worker_id).collect();
        assert_eq!(tail_workers, BTreeSet::from([0, 1, 2]));
        let last_snap = snapshots.last().unwrap();
        assert_eq!(last_snap.stats, outcome.stats);
        if let IncumbentSource::HeuristicWorker(leader) = best.source {
            assert_eq!(last_snap.worker_id, Some(leader));
        }
    }

    #[test]
    fn cooperative_provenance_external_exact_and_zero_worker_snapshots() {
        let (model, plan) = build_multi_epoch_matching_model(4, 3);
        let cfg = HeuristicConfig {
            seed: 0x6102_0002,
            stop_on_first_solution: false,
            ..Default::default()
        };
        let cancel = CancelToken::new();

        let make_perm_sol = |shift_per_week: usize| {
            let mut vals = vec![0i64; model.num_base_vars()];
            for w in 0..4 {
                for g in 0..3 {
                    let s = (g + w * shift_per_week) % 3;
                    let idx = (g * 3 + s) * 4 + w;
                    vals[idx] = 1;
                }
            }
            vals
        };
        let sol_first = make_perm_sol(0);
        let sol_best = make_perm_sol(1);

        let mut snapshots = Vec::new();
        let mut incumbents = Vec::new();

        let outcome = run_cooperative_portfolio(
            &model,
            &plan,
            &cfg,
            0,
            &cancel,
            |ev| match ev {
                IrSolverEvent::Snapshot(snap) => snapshots.push(snap),
                IrSolverEvent::Incumbent(inc) => incumbents.push(inc),
                IrSolverEvent::ParetoArchive(_) | IrSolverEvent::Finished(_) => {}
            },
            |hub, evaluator| -> Result<(), &'static str> {
                let mut scratch = evaluator.new_scratch();
                let obj_first = evaluator.eval_objective(&sol_first, &mut scratch).unwrap();
                let obj_best = evaluator.eval_objective(&sol_best, &mut scratch).unwrap();
                assert!(hub.submit_external_incumbent(&sol_first, obj_first));
                assert!(hub.submit_external_incumbent(&sol_best, obj_best));
                assert!(hub.report_exact_proof(ExactProof::Optimal));
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(outcome.status, SolveStatus::Optimal);
        assert_eq!(incumbents.len(), 2);
        let first_ms = incumbents[0]
            .stats
            .first_solution_ms
            .expect("external first incumbent must stamp first_solution_ms");
        for inc in &incumbents {
            assert_eq!(inc.source, IncumbentSource::ExternalExact);
            assert_eq!(inc.stats.first_solution_ms, Some(first_ms));
        }
        assert_eq!(outcome.stats.first_solution_ms, Some(first_ms));
        assert_eq!(
            outcome.best_solution.as_ref().unwrap().source,
            IncumbentSource::ExternalExact
        );

        assert!(!snapshots.is_empty());
        for snap in &snapshots {
            assert_eq!(snap.worker_id, None);
            assert_eq!(snap.worker_stats, None);
            assert_eq!(snap.local_stats(), &snap.stats);
        }
        assert_eq!(snapshots.last().unwrap().stats, outcome.stats);
    }

    fn build_bicriteria_portfolio_model(
        n: usize,
    ) -> (IrModel<usize, String, String, usize>, EpochPlan, ParetoPlan) {
        let mut b: IrBuilder<usize, String, String, usize> = IrBuilder::new();
        let vars: Vec<_> = (0..n)
            .map(|i| b.declare_base_var(i, VarKind::Bool).unwrap())
            .collect();
        let sum_all = b.lin_expr(vars.iter().map(|&v| (NodeId::Base(v), 1)), 0);
        b.add_linear_constraint(LinPred::geq(sum_all, 1), "at_least_one".to_string());

        let mut terms0 = Vec::with_capacity(n);
        let mut terms1 = Vec::with_capacity(n);
        let mut const1 = 0i64;
        for (i, &v) in vars.iter().enumerate() {
            let w0 = 10 + 2 * (i as i64);
            let w1 = 25 - 3 * (i as i64).min(7);
            terms0.push((NodeId::Base(v), w0));
            terms1.push((NodeId::Base(v), -w1));
            const1 += w1;
        }
        let expr0 = b.lin_expr(terms0, 0);
        let expr1 = b.lin_expr(terms1, const1);
        b.add_objective_tagged(ObjectiveWeight::ONE, expr0, 0usize);
        b.add_objective_tagged(ObjectiveWeight::ONE, expr1, 1usize);

        let model = b.build().expect("valid bi-criteria model");
        let epochs: Vec<Epoch> = vars
            .chunks(2)
            .enumerate()
            .map(|(ep_idx, chunk)| Epoch {
                label: format!("E{ep_idx}"),
                visual_week: Some(ep_idx),
                vars: chunk.to_vec(),
            })
            .collect();
        let plan = EpochPlan { epochs };
        let pareto_plan = ParetoPlan::from_model(&model, 2, |&tag| Some(tag));
        (model, plan, pareto_plan)
    }

    #[test]
    fn portfolio_pareto_captures_tradeoffs_across_workers_with_throttling() {
        let (model, plan, pareto_plan) = build_bicriteria_portfolio_model(8);

        // 1. Standard 3-worker portfolio run with live Pareto streaming.
        let cfg = HeuristicConfig {
            seed: 0x8301_0001,
            threads: Some(3),
            max_restarts: Some(10),
            snapshot_interval_ms: 5,
            pareto: ParetoConfig {
                emit_interval_ms: 10,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut events = Vec::new();
        let outcome = HeuristicSolver::solve_portfolio_with_pareto_events(
            &model,
            &plan,
            Some(&pareto_plan),
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .expect("multi-thread pareto solve must succeed");

        assert!(matches!(events.last(), Some(IrSolverEvent::Finished(out)) if out == &outcome));
        assert!(
            events.len() >= 2 && matches!(events[events.len() - 2], IrSolverEvent::Snapshot(_)),
            "final Snapshot must immediately precede Finished"
        );

        let best = outcome
            .best_solution
            .as_ref()
            .expect("expected feasible global incumbent");
        let archive = &outcome.pareto_archive;
        assert!(
            archive.len() >= 2,
            "expected >= 2 portfolio Pareto solutions, got {}",
            archive.len()
        );
        assert_eq!(archive.solutions[0].role, crate::ParetoRole::GlobalBest);
        assert_eq!(archive.solutions[0].base_values, best.base_values);
        assert!((archive.solutions[0].objective - best.objective).abs() < 1e-9);

        let eval = CompiledEvaluator::from_model(&model);
        let mut scratch = eval.new_scratch();
        let mut axis_out = vec![0.0; 2];
        for sol in &archive.solutions {
            let exact_obj = eval
                .check_and_eval_objective_with_axes(
                    &sol.base_values,
                    Some(pareto_plan.axis_map()),
                    &mut axis_out,
                    &mut scratch,
                )
                .unwrap()
                .expect("every portfolio Pareto solution must be feasible");
            assert!((exact_obj - sol.objective).abs() < 1e-9);
            assert!((axis_out[0] - sol.axis_scores[0]).abs() < 1e-9);
            assert!((axis_out[1] - sol.axis_scores[1]).abs() < 1e-9);
        }

        // Verify strictly increasing revisions and strict ordering before final snapshots.
        let mut prev_rev = 0u64;
        let mut last_pareto_idx = None;
        for (idx, ev) in events.iter().enumerate() {
            if let IrSolverEvent::ParetoArchive(arch) = ev {
                assert!(
                    arch.revision > prev_rev,
                    "ParetoArchive revisions must strictly increase: prev={prev_rev}, next={}",
                    arch.revision
                );
                prev_rev = arch.revision;
                last_pareto_idx = Some(idx);
            }
        }
        let last_pareto_idx = last_pareto_idx.expect("expected at least one ParetoArchive event");
        assert!(
            last_pareto_idx < events.len() - 2,
            "last ParetoArchive must precede final snapshots and Finished"
        );
        assert_eq!(
            events[last_pareto_idx],
            IrSolverEvent::ParetoArchive(archive.clone())
        );

        // 2. High `emit_interval_ms` throttles live emissions under incumbent/snapshot burst
        //    without deadlock and still flushes the final curated archive in `finalize`.
        let cfg_throttled = HeuristicConfig {
            seed: 0x8301_0002,
            threads: Some(3),
            max_restarts: Some(12),
            snapshot_interval_ms: 1,
            pareto: ParetoConfig {
                emit_interval_ms: 60_000,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut throttled_events = Vec::new();
        let throttled_out = HeuristicSolver::solve_portfolio_with_pareto_events(
            &model,
            &plan,
            Some(&pareto_plan),
            &cfg_throttled,
            &CancelToken::new(),
            |ev| throttled_events.push(ev),
        )
        .expect("throttled portfolio pareto solve must succeed");
        let pareto_count = throttled_events
            .iter()
            .filter(|ev| matches!(ev, IrSolverEvent::ParetoArchive(_)))
            .count();
        assert!(
            (1..=2).contains(&pareto_count),
            "expected at most 1 live + 1 final ParetoArchive under 60s throttle, got {pareto_count}"
        );
        assert!(throttled_out.pareto_archive.len() >= 2);
        assert!(matches!(
            throttled_events.last(),
            Some(IrSolverEvent::Finished(out)) if out == &throttled_out
        ));
    }

    #[test]
    fn cooperative_exact_only_flushes_throttled_pareto_via_update_dual_bound() {
        let (model, plan, pareto_plan) = build_bicriteria_portfolio_model(8);
        let cfg = HeuristicConfig {
            seed: 0x8301_0003,
            stop_on_first_solution: false,
            pareto: ParetoConfig {
                emit_interval_ms: 25,
                ..Default::default()
            },
            ..Default::default()
        };

        let events: std::sync::Mutex<Vec<IrSolverEvent>> = std::sync::Mutex::new(Vec::new());
        let emitted_after_second = std::sync::atomic::AtomicUsize::new(0);
        let emitted_after_third = std::sync::atomic::AtomicUsize::new(0);
        let emitted_after_dual_bound = std::sync::atomic::AtomicUsize::new(0);

        let outcome = run_cooperative_portfolio_with_pareto(
            &model,
            &plan,
            Some(&pareto_plan),
            &cfg,
            0, // ExactOnly (`heuristic_workers == 0`)
            &CancelToken::new(),
            |ev| {
                events.lock().unwrap().push(ev);
            },
            |hub, evaluator| -> Result<(), &'static str> {
                let axis_map = hub
                    .pareto_axis_map()
                    .expect("Pareto axis map must be active in ExactOnly");
                assert_eq!(axis_map.num_axes(), 2);
                let mut scratch = evaluator.new_scratch();
                let mut axes = vec![0.0; 2];

                // Solution A: global scalar optimum [1, 1, 1, 0, 0, 0, 0, 0] (obj = 86).
                let sol_a = vec![1, 1, 1, 0, 0, 0, 0, 0];
                let obj_a = evaluator
                    .check_and_eval_objective_with_axes(
                        &sol_a,
                        Some(axis_map),
                        &mut axes,
                        &mut scratch,
                    )
                    .unwrap()
                    .unwrap();
                assert!(hub.submit_external_incumbent_with_axes(&sol_a, obj_a, Some(&axes)));

                // Solution B: Axis 0 champion [1, 0, 0, 0, 0, 0, 0, 0] (worse scalar, better axis 0).
                let sol_b = vec![1, 0, 0, 0, 0, 0, 0, 0];
                let obj_b = evaluator
                    .check_and_eval_objective_with_axes(
                        &sol_b,
                        Some(axis_map),
                        &mut axes,
                        &mut scratch,
                    )
                    .unwrap()
                    .unwrap();
                assert!(!hub.submit_external_incumbent_with_axes(&sol_b, obj_b, Some(&axes)));

                let count_pareto = || {
                    events
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|e| matches!(e, IrSolverEvent::ParetoArchive(_)))
                        .count()
                };
                emitted_after_second.store(count_pareto(), Ordering::SeqCst);

                // Solution C: Axis 1 champion [1, 1, 1, 1, 1, 1, 1, 1] submitted immediately (< 25 ms).
                // Must be captured in `pareto_front` (`pareto_dirty == true`) but throttled.
                let sol_c = vec![1, 1, 1, 1, 1, 1, 1, 1];
                let obj_c = evaluator
                    .check_and_eval_objective_with_axes(
                        &sol_c,
                        Some(axis_map),
                        &mut axes,
                        &mut scratch,
                    )
                    .unwrap()
                    .unwrap();
                assert!(!hub.submit_external_incumbent_with_axes(&sol_c, obj_c, Some(&axes)));
                emitted_after_third.store(count_pareto(), Ordering::SeqCst);

                // Wait past `emit_interval_ms`, then tick `update_dual_bound` (no new incumbent).
                std::thread::sleep(Duration::from_millis(35));
                hub.update_dual_bound(obj_a, 42);
                emitted_after_dual_bound.store(count_pareto(), Ordering::SeqCst);

                assert!(hub.report_exact_proof(ExactProof::Optimal));
                Ok(())
            },
        )
        .expect("ExactOnly pareto cooperative run must succeed");

        assert_eq!(outcome.status, SolveStatus::Optimal);
        assert_eq!(
            emitted_after_second.load(Ordering::SeqCst),
            1,
            "2nd distinct solution must trigger first live ParetoArchive"
        );
        assert_eq!(
            emitted_after_third.load(Ordering::SeqCst),
            1,
            "3rd solution inside 25 ms window must be throttled"
        );
        assert_eq!(
            emitted_after_dual_bound.load(Ordering::SeqCst),
            2,
            "update_dual_bound in ExactOnly must flush the throttled ParetoArchive live"
        );

        let archive = &outcome.pareto_archive;
        assert_eq!(archive.len(), 3);
        assert_eq!(archive.solutions[0].role, crate::ParetoRole::GlobalBest);
        assert_eq!(
            archive.solutions[0].base_values,
            vec![1, 1, 1, 0, 0, 0, 0, 0]
        );
        for sol in &archive.solutions {
            assert_eq!(sol.source, IncumbentSource::ExternalExact);
        }

        let captured = events.lock().unwrap();
        assert!(matches!(
            captured.last(),
            Some(IrSolverEvent::Finished(out)) if out == &outcome
        ));
        assert!(
            captured.len() >= 2
                && matches!(captured[captured.len() - 2], IrSolverEvent::Snapshot(_))
        );
    }
}
