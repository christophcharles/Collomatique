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
//! 2. Pure state operations (`report_stats`, `finish_worker`, `sync_elites_into`) acquire ONLY `state`.
//! 3. Fast checks (`best_revision`, `is_leader`, `is_internal_cancelled`, `cancel_siblings`) are lock-free atomics.

use std::any::Any;
use std::hash::Hash;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use collomatique_model_ir::IrModel;

use crate::clock::MonotonicClock;
use crate::compile::CompiledProblem;
use crate::lns::ElitePool;
use crate::propagator::Propagator;
use crate::search::{OBJECTIVE_IMPROVEMENT_EPS, PreparedProblem, SearchEngine};
use crate::types::{
    BaseVarVisualState, CancelToken, EpochPlan, HeuristicConfig, IncumbentSolution, IrSolverEvent,
    SolveError, SolveOutcome, SolveStatus, SolverPhase, SolverStats, VisualSnapshot,
};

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
}

struct HubState {
    best_solution: Option<IncumbentSolution>,
    best_revision: u64,
    leader_worker: usize,
    shared_pool: ElitePool,
    worker_stats: Vec<SolverStats>,
    original_constraints: usize,
    presolved_constraints: usize,
    last_relayed_snapshot: Option<VisualSnapshot>,
    final_leader_snapshot: Option<VisualSnapshot>,
}

impl HubState {
    fn new(
        num_workers: usize,
        num_base_vars: usize,
        total_free_vars: usize,
        original_constraints: usize,
        presolved_constraints: usize,
    ) -> Self {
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
            leader_worker: 0,
            shared_pool: ElitePool::new(num_base_vars, total_free_vars),
            worker_stats,
            original_constraints,
            presolved_constraints,
            last_relayed_snapshot: None,
            final_leader_snapshot: None,
        }
    }

    #[inline]
    fn best_objective(&self) -> Option<f64> {
        self.best_solution.as_ref().map(|s| s.objective)
    }

    fn aggregated_stats(&self, elapsed_ms: u64) -> SolverStats {
        let mut agg = SolverStats {
            elapsed_ms,
            best_objective: self.best_objective(),
            best_bound: None,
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
}

/// Internal object-safe bridge allowing `PortfolioWorker<'a>` (and `SearchEngine<'a, ...>`)
/// to remain covariant in `'a` without coupling to `SharedEliteHub`'s invariant callback lifetime.
pub(crate) trait PortfolioHub: Sync {
    fn best_revision(&self) -> u64;
    fn is_leader(&self, worker_id: usize) -> bool;
    fn is_internal_cancelled(&self) -> bool;
    fn cancel_siblings(&self);
    fn publish_incumbent(
        &self,
        worker_id: usize,
        values: &[i64],
        obj: f64,
        root_fixed_mask: &[bool],
        stats: &SolverStats,
    ) -> (bool, u64, u64);
    fn relay_snapshot(&self, worker_id: usize, snap: VisualSnapshot, stats: &SolverStats);
    fn report_stats(&self, worker_id: usize, stats: &SolverStats);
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

/// Thread-safe cooperative elite pool, global incumbent serializer, and leader snapshot relay.
pub(crate) struct SharedEliteHub<'a> {
    emitter: Mutex<EventEmitter<'a>>,
    state: Mutex<HubState>,
    best_revision: AtomicU64,
    leader_worker: AtomicUsize,
    internal_cancel: CancelToken,
    start_clock: MonotonicClock,
    stop_on_first_solution: bool,
}

impl<'a> SharedEliteHub<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        on_event: &'a mut (dyn FnMut(IrSolverEvent) + Send),
        num_workers: usize,
        num_base_vars: usize,
        total_free_vars: usize,
        original_constraints: usize,
        presolved_constraints: usize,
        start_clock: MonotonicClock,
        stop_on_first_solution: bool,
    ) -> Self {
        Self {
            emitter: Mutex::new(EventEmitter {
                on_event,
                last_emitted_best_obj: None,
            }),
            state: Mutex::new(HubState::new(
                num_workers,
                num_base_vars,
                total_free_vars,
                original_constraints,
                presolved_constraints,
            )),
            best_revision: AtomicU64::new(0),
            leader_worker: AtomicUsize::new(0),
            internal_cancel: CancelToken::new(),
            start_clock,
            stop_on_first_solution,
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
            self.internal_cancel.cancel();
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
    /// incumbent, stamp aggregated stats onto the final leader snapshot, emit final `Snapshot`
    /// and `Finished`, and return the terminal [`SolveOutcome`].
    fn finalize(
        self,
        compiled: &CompiledProblem,
        outcomes: &[WorkerRunResult],
        stop_on_first_solution: bool,
    ) -> SolveOutcome {
        self.emit_latest_incumbent_if_newer();

        let (final_snap, final_outcome) = {
            let mut state = self.lock_state();
            let final_stats = state.aggregated_stats(self.start_clock.elapsed_ms());
            let global_best = state.best_solution.clone();

            let status = if global_best.is_some() {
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
            } else if outcomes
                .iter()
                .any(|w| w.outcome.status == SolveStatus::Infeasible && !w.search_incomplete)
            {
                SolveStatus::Infeasible
            } else {
                SolveStatus::Stopped
            };

            let mut snap = state
                .final_leader_snapshot
                .take()
                .or_else(|| state.last_relayed_snapshot.take())
                .unwrap_or_else(|| {
                    synthesize_fallback_snapshot(compiled, global_best.as_ref(), &final_stats)
                });
            snap.stats = final_stats.clone();

            let outcome = SolveOutcome {
                status,
                best_solution: global_best,
                stats: final_stats,
            };
            (snap, outcome)
        };

        if let Ok(mut emitter) = self.emitter.lock() {
            (emitter.on_event)(IrSolverEvent::Snapshot(final_snap));
            (emitter.on_event)(IrSolverEvent::Finished(final_outcome.clone()));
        }

        final_outcome
    }
}

impl PortfolioHub for SharedEliteHub<'_> {
    #[inline]
    fn best_revision(&self) -> u64 {
        self.best_revision.load(Ordering::Acquire)
    }

    #[inline]
    fn is_leader(&self, worker_id: usize) -> bool {
        self.leader_worker.load(Ordering::Acquire) == worker_id
    }

    #[inline]
    fn is_internal_cancelled(&self) -> bool {
        self.internal_cancel.is_cancelled()
    }

    #[inline]
    fn cancel_siblings(&self) {
        self.internal_cancel.cancel();
    }

    fn publish_incumbent(
        &self,
        worker_id: usize,
        values: &[i64],
        obj: f64,
        root_fixed_mask: &[bool],
        stats: &SolverStats,
    ) -> (bool, u64, u64) {
        let Ok(mut emitter) = self.emitter.lock() else {
            self.internal_cancel.cancel();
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
                    self.leader_worker.store(worker_id, Ordering::Release);
                    state.final_leader_snapshot = None;

                    let next_rev = prev_rev.wrapping_add(1);
                    state.best_revision = next_rev;
                    self.best_revision.store(next_rev, Ordering::Release);

                    let mut agg_stats = state.aggregated_stats(self.start_clock.elapsed_ms());
                    agg_stats.best_objective = Some(obj);
                    let incumbent = IncumbentSolution {
                        base_values: values.to_vec(),
                        objective: obj,
                        stats: agg_stats,
                    };
                    state.best_solution = Some(incumbent.clone());

                    if self.stop_on_first_solution {
                        self.internal_cancel.cancel();
                    }
                    (true, prev_rev, next_rev, Some(incumbent))
                } else if pool_inserted {
                    let next_rev = prev_rev.wrapping_add(1);
                    state.best_revision = next_rev;
                    self.best_revision.store(next_rev, Ordering::Release);
                    (false, prev_rev, next_rev, None)
                } else {
                    (false, prev_rev, prev_rev, None)
                }
            }
        };

        // `state` lock is dropped before invoking `on_event`.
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

        (became_leader, prev_rev, new_rev)
    }

    fn relay_snapshot(&self, worker_id: usize, mut snap: VisualSnapshot, stats: &SolverStats) {
        let Ok(mut emitter) = self.emitter.lock() else {
            self.internal_cancel.cancel();
            return;
        };

        let should_emit = {
            let mut state = self.lock_state();
            if worker_id < state.worker_stats.len() {
                state.worker_stats[worker_id] = stats.clone();
            }
            if state.leader_worker == worker_id {
                snap.stats = state.aggregated_stats(self.start_clock.elapsed_ms());
                state.last_relayed_snapshot = Some(snap.clone());
                true
            } else {
                false
            }
        };

        // `state` lock is dropped before invoking `on_event`.
        if should_emit {
            (emitter.on_event)(IrSolverEvent::Snapshot(snap));
        }
    }

    fn report_stats(&self, worker_id: usize, stats: &SolverStats) {
        let mut state = self.lock_state();
        if worker_id < state.worker_stats.len() {
            state.worker_stats[worker_id] = stats.clone();
        }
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
        if let Some(snap) = final_snap
            && (state.leader_worker == worker_id || state.final_leader_snapshot.is_none())
        {
            state.final_leader_snapshot = Some(snap);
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
                } else {
                    *local_best = Some(IncumbentSolution {
                        base_values: peer_best.base_values.clone(),
                        objective: peer_obj,
                        stats: local_stats.clone(),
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

    #[inline]
    pub(crate) fn is_leader(&self) -> bool {
        self.hub.is_leader(self.worker_id)
    }

    pub(crate) fn publish_incumbent(
        &mut self,
        values: &[i64],
        obj: f64,
        root_fixed_mask: &[bool],
        stats: &SolverStats,
    ) -> bool {
        let (became_leader, prev_rev, new_rev) =
            self.hub
                .publish_incumbent(self.worker_id, values, obj, root_fixed_mask, stats);
        if prev_rev == self.last_seen_revision {
            self.last_seen_revision = new_rev;
        }
        became_leader
    }

    #[inline]
    pub(crate) fn relay_snapshot(&self, snap: VisualSnapshot, stats: &SolverStats) {
        self.hub.relay_snapshot(self.worker_id, snap, stats);
    }

    #[inline]
    pub(crate) fn report_stats(&self, stats: &SolverStats) {
        self.hub.report_stats(self.worker_id, stats);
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
pub(crate) fn run_portfolio<B, E, C, O, F>(
    model: &IrModel<B, E, C, O>,
    plan: &EpochPlan,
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
    let total_free_vars = if root_infeasible {
        0
    } else {
        (0..prepared.compiled.num_base_vars)
            .filter(|&i| root_prop.state.lb[i] < root_prop.state.ub[i])
            .count()
    };
    drop(root_prop);

    if root_infeasible || total_free_vars == 0 || cancel.is_cancelled() {
        let mut engine = SearchEngine::new_with_clock(
            model,
            &prepared.compiled,
            &prepared.obj_index,
            &prepared.evaluator,
            config,
            start_clock,
        );
        return engine.run(cancel, on_event);
    }

    let hub = SharedEliteHub::new(
        &mut on_event,
        workers,
        prepared.compiled.num_base_vars,
        total_free_vars,
        prepared.compiled.original_constraints,
        prepared.compiled.num_constraints(),
        start_clock,
        config.stop_on_first_solution,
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

    Ok(hub.finalize(&prepared.compiled, &outcomes, config.stop_on_first_solution))
}

fn synthesize_fallback_snapshot(
    compiled: &CompiledProblem,
    best_solution: Option<&IncumbentSolution>,
    stats: &SolverStats,
) -> VisualSnapshot {
    let num_base = compiled.num_base_vars;
    let base_states = if let Some(best) = best_solution {
        best.base_values
            .iter()
            .take(num_base)
            .map(|&v| {
                if v > 0 {
                    BaseVarVisualState::Positive
                } else {
                    BaseVarVisualState::Zero
                }
            })
            .collect()
    } else {
        vec![BaseVarVisualState::Unassigned; num_base]
    };
    let num_epochs = compiled.epochs.len();
    let (current_epoch, current_visual_week, current_epoch_label) = if num_epochs == 0 {
        (0, None, String::new())
    } else {
        let ep = stats.max_epoch_reached.min(num_epochs - 1);
        (
            ep,
            compiled.epochs[ep].visual_week,
            compiled.epochs[ep].label.clone(),
        )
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
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use collomatique_model_ir::{
        BoolLit, CompiledEvaluator, ConstraintExpr, ExtraDef, IrBuilder, LinPred, NodeId,
        ObjectiveWeight, VarKind,
    };

    use super::*;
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
                    IrSolverEvent::Incumbent(_) => {}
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
                    IrSolverEvent::Snapshot(_) => {}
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

        let hub = SharedEliteHub::new(&mut on_event, 2, num_vars, num_vars, 20, 12, clock, false);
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
        assert!(w0.publish_incumbent(&w0_vals, 10.0, &root_fixed, &w0_stats));
        assert!(w0.is_leader());
        assert!(!w1.is_leader());
        assert_eq!(hub.best_revision(), 1);
        assert_eq!(w0.last_seen_revision, 1);
        assert_eq!(w1.last_seen_revision, 0);

        // Worker 1 reports stats and has a worse local best (50.0).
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
        w1.report_stats(&w1_stats);

        let mut w1_pool = ElitePool::new(num_vars, num_vars);
        w1_pool.try_insert(&w1_vals, 50.0, &root_fixed);
        let mut w1_best = Some(IncumbentSolution {
            base_values: w1_vals.clone(),
            objective: 50.0,
            stats: w1_stats.clone(),
        });

        // Worker 1 syncs peer elites on revision mismatch -> silently imports w0's incumbent.
        assert_ne!(w1.hub.best_revision(), w1.last_seen_revision);
        let imported = w1.sync_elites_into(&mut w1_pool, &root_fixed, &mut w1_best, &mut w1_stats);
        assert!(imported);
        assert_eq!(w1.last_seen_revision, 1);
        assert_eq!(w1_best.as_ref().unwrap().base_values, w0_vals);
        assert!((w1_best.as_ref().unwrap().objective - 10.0).abs() < 1e-12);
        assert_eq!(w1_stats.best_objective, Some(10.0));
        // Must NOT bump local solutions_found or lns_improvements!
        assert_eq!(w1_stats.solutions_found, 2);
        assert_eq!(w1_stats.lns_improvements, 2);
        assert_eq!(w1_pool.best().unwrap().values, w0_vals);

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
        assert_eq!(agg.best_objective, Some(10.0));
        assert_eq!(agg.current_objective, Some(10.0));

        drop(hub);
        // Only the single global Incumbent from Worker 0 was emitted (zero spurious events from sync).
        assert_eq!(emitted.len(), 1);
        assert!(
            matches!(emitted[0], IrSolverEvent::Incumbent(ref inc) if (inc.objective - 10.0).abs() < 1e-12)
        );
    }
}
