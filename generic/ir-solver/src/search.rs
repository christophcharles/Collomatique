//! Iterative epoch-based heuristic search engine (`MRV` + `dom/wdeg`, inter-epoch
//! rollback, Luby restarts, anytime diversification, exact `CompiledEvaluator`
//! verification, and throttled `VisualSnapshot` streaming).

use std::collections::VecDeque;
use std::hash::Hash;
use std::ops::ControlFlow;

use collomatique_model_ir::{BaseVarId, CompiledEvaluator, IrModel, ObjectiveAxisMap};

use crate::clock::MonotonicClock;
use crate::compile::{
    CompiledProblem, ConstraintIdx, PropBoolLit, PropExtraDef, PropExtraIdx, PropNodeId,
};
use crate::lns::{
    LNS_LARGE_RUIN_BT_MULT, LNS_LARGE_RUIN_JITTER, LNS_LARGE_RUIN_MAX_SOLUTIONS,
    LNS_LARGE_RUIN_NOISE, LNS_MAX_ITERS_PER_BOUNDED_ROUND, LNS_NOISE_CYCLE, LNS_PIN_LEVEL,
    LnsState, MAX_SOLUTIONS_PER_REPAIR, RepairOutcome,
};
use crate::objective::{ObjEvalScratch, ObjectiveIndex, demand_pressure, scarcity_penalty};
#[cfg(not(target_arch = "wasm32"))]
use crate::pareto::ParetoFilter;
use crate::pareto::{ParetoFront, ParetoPlan, is_pareto_active};
use crate::propagator::{ConflictSource, Propagator};
use crate::rng::Prng;
use crate::trail::{BoundSide, BoundTrail};
use crate::types::{
    BaseVarVisualState, CancelToken, EpochPlan, HeuristicConfig, IncumbentSolution,
    IncumbentSource, IrSolverEvent, SolveError, SolveOutcome, SolveStatus, SolverPhase,
    SolverStats, VisualSnapshot, resolve_portfolio_threads,
};

const MAX_CONFLICT_VARS: usize = 32;
const MAX_CONFLICT_BFS_POPS: usize = 256;
const MAX_CONFLICT_ANALYSIS_STEPS: usize = 128;
const WEIGHT_HALVE_THRESHOLD: f64 = 1e6;
pub(crate) const OBJECTIVE_IMPROVEMENT_EPS: f64 = 1e-9;

const WDEG_RESTART_DECAY: f64 = 0.85;
const WDEG_SOFT_RESET_PERIOD: u64 = 16;
const WDEG_SOFT_RESET_KEEP: f64 = 0.25;
const FUTURE_CONFLICT_DAMPING: f64 = 0.15;
const FUTURE_EXCESS_THRESHOLD: f64 = 0.25;

const NOISE_CYCLE_MULT: [f64; 4] = [0.5, 1.5, 3.0, 6.0];
const ANYTIME_NOISE_CYCLE: [f64; 4] = [0.08, 0.18, 0.30, 0.45];
const JITTER_CYCLE: [f64; 4] = [0.02, 0.05, 0.10, 0.16];
const MAX_BASE_RESTART_NOISE: f64 = 0.35;
const MAX_SEARCH_NOISE_FACTOR: f64 = 0.45;
const MAX_ANYTIME_NOISE_FACTOR: f64 = 0.60;
const MAX_LOCAL_NOISE_BOOST: f64 = 0.45;
const LOCAL_NOISE_STEP: f64 = 0.10;
const MAX_LUBY_DEPTH_MULT: u64 = 4;

const LNS_JITTER_CYCLE: [f64; 4] = [0.0, 0.03, 0.06, 0.10];
const LNS_MAX_LOCAL_NOISE_BOOST: f64 = 0.25;
const LNS_MAX_NOISE_FACTOR: f64 = 0.45;

const MRV_DEMAND_WEIGHT: f64 = 1.25;
const MRV_SCARCITY_WEIGHT: f64 = 0.80;
const MRV_NOISE_SCALE: f64 = 0.5;
const FALLBACK_SCARCITY_WEIGHT: f64 = 0.25;
const FALLBACK_SCARCITY_DEMAND_CAP_RATIO: f64 = 0.5;
const FALLBACK_SCARCITY_MAX_OBJ_RATIO: f64 = 0.40;

/// Shared read-only compiled problem artifacts built once and borrowed by either a
/// single [`SearchEngine`] or all workers of a cooperative portfolio solve.
pub(crate) struct PreparedProblem<B: Hash + Eq, C, O> {
    pub compiled: CompiledProblem,
    pub obj_index: ObjectiveIndex,
    pub evaluator: CompiledEvaluator<B, C, O>,
}

impl<B, C, O> PreparedProblem<B, C, O>
where
    B: Hash + Eq + Clone,
    C: Clone,
    O: Clone,
{
    pub(crate) fn build<E: Hash + Eq>(
        model: &IrModel<B, E, C, O>,
        plan: &EpochPlan,
    ) -> Result<Self, SolveError> {
        let compiled = CompiledProblem::compile(model, plan)?;
        let obj_index = ObjectiveIndex::build(model, &compiled);
        let evaluator = CompiledEvaluator::from_model(model);
        Ok(Self {
            compiled,
            obj_index,
            evaluator,
        })
    }
}

/// Public facade for the incremental epoch-based IR heuristic solver.
pub struct HeuristicSolver;

impl HeuristicSolver {
    /// Solve `model` using `plan`, an optional multi-criteria [`ParetoPlan`], and `config`,
    /// streaming throttled [`VisualSnapshot`]s, verified [`IncumbentSolution`]s, throttled
    /// [`crate::ParetoArchive`] updates (when active), and the terminal [`IrSolverEvent::Finished`]
    /// event to `on_event`.
    pub fn solve_with_pareto_events<B, E, C, O, F>(
        model: &IrModel<B, E, C, O>,
        plan: &EpochPlan,
        pareto_plan: Option<&ParetoPlan>,
        config: &HeuristicConfig,
        cancel: &CancelToken,
        on_event: F,
    ) -> Result<SolveOutcome, SolveError>
    where
        B: Hash + Eq + Clone,
        E: Hash + Eq,
        C: Clone,
        O: Clone,
        F: FnMut(IrSolverEvent),
    {
        config.validate()?;
        let prepared = PreparedProblem::build(model, plan)?;
        let mut engine = SearchEngine::new_with_clock(
            model,
            &prepared.compiled,
            &prepared.obj_index,
            &prepared.evaluator,
            pareto_plan,
            config,
            MonotonicClock::start(),
        );
        engine.run(cancel, on_event)
    }

    /// Solve `model` using `plan` and `config`, streaming throttled [`VisualSnapshot`]s,
    /// verified [`IncumbentSolution`]s, and the terminal [`IrSolverEvent::Finished`] event
    /// to `on_event`.
    pub fn solve_with_events<B, E, C, O, F>(
        model: &IrModel<B, E, C, O>,
        plan: &EpochPlan,
        config: &HeuristicConfig,
        cancel: &CancelToken,
        on_event: F,
    ) -> Result<SolveOutcome, SolveError>
    where
        B: Hash + Eq + Clone,
        E: Hash + Eq,
        C: Clone,
        O: Clone,
        F: FnMut(IrSolverEvent),
    {
        Self::solve_with_pareto_events(model, plan, None, config, cancel, on_event)
    }

    /// Convenience wrapper around [`Self::solve_with_events`] that ignores intermediate events.
    pub fn solve<B, E, C, O>(
        model: &IrModel<B, E, C, O>,
        plan: &EpochPlan,
        config: &HeuristicConfig,
        cancel: &CancelToken,
    ) -> Result<SolveOutcome, SolveError>
    where
        B: Hash + Eq + Clone,
        E: Hash + Eq,
        C: Clone,
        O: Clone,
    {
        Self::solve_with_events(model, plan, config, cancel, |_| {})
    }

    /// Solve `model` using a cooperative multi-seed portfolio according to `config.threads`,
    /// with optional passive multi-criteria [`ParetoPlan`] capture, streaming a single
    /// strictly-decreasing [`IrSolverEvent::Incumbent`] stream, per-worker [`VisualSnapshot`]s,
    /// throttled [`IrSolverEvent::ParetoArchive`] updates (when active), and a single terminal
    /// [`IrSolverEvent::Finished`] event to `on_event`.
    ///
    /// When `resolve_portfolio_threads(config.threads) <= 1` (including always on `wasm32`),
    /// this delegates directly to [`Self::solve_with_pareto_events`] with zero thread/hub overhead.
    pub fn solve_portfolio_with_pareto_events<B, E, C, O, F>(
        model: &IrModel<B, E, C, O>,
        plan: &EpochPlan,
        pareto_plan: Option<&ParetoPlan>,
        config: &HeuristicConfig,
        cancel: &CancelToken,
        on_event: F,
    ) -> Result<SolveOutcome, SolveError>
    where
        B: Hash + Eq + Clone + Sync,
        E: Hash + Eq + Sync,
        C: Clone + Sync,
        O: Clone + Sync,
        F: FnMut(IrSolverEvent) + Send,
    {
        config.validate()?;
        let workers = resolve_portfolio_threads(config.threads);
        if workers <= 1 {
            return Self::solve_with_pareto_events(
                model,
                plan,
                pareto_plan,
                config,
                cancel,
                on_event,
            );
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            crate::portfolio::run_portfolio(
                model,
                plan,
                pareto_plan,
                config,
                workers,
                cancel,
                on_event,
            )
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (model, plan, pareto_plan, cancel, on_event);
            unreachable!("resolve_portfolio_threads always returns 1 on wasm32")
        }
    }

    /// Solve `model` using a cooperative multi-seed portfolio according to `config.threads`,
    /// streaming a single strictly-decreasing [`IrSolverEvent::Incumbent`] stream, per-worker
    /// [`VisualSnapshot`]s carrying both local worker stats (`worker_stats`) and aggregated
    /// portfolio stats (`stats`), and a single terminal [`IrSolverEvent::Finished`] event to
    /// `on_event`.
    ///
    /// When `resolve_portfolio_threads(config.threads) <= 1` (including always on `wasm32`),
    /// this delegates directly to [`Self::solve_with_events`] with zero thread/hub overhead.
    pub fn solve_portfolio_with_events<B, E, C, O, F>(
        model: &IrModel<B, E, C, O>,
        plan: &EpochPlan,
        config: &HeuristicConfig,
        cancel: &CancelToken,
        on_event: F,
    ) -> Result<SolveOutcome, SolveError>
    where
        B: Hash + Eq + Clone + Sync,
        E: Hash + Eq + Sync,
        C: Clone + Sync,
        O: Clone + Sync,
        F: FnMut(IrSolverEvent) + Send,
    {
        Self::solve_portfolio_with_pareto_events(model, plan, None, config, cancel, on_event)
    }

    /// Convenience wrapper around [`Self::solve_portfolio_with_events`] that ignores
    /// intermediate events.
    pub fn solve_portfolio<B, E, C, O>(
        model: &IrModel<B, E, C, O>,
        plan: &EpochPlan,
        config: &HeuristicConfig,
        cancel: &CancelToken,
    ) -> Result<SolveOutcome, SolveError>
    where
        B: Hash + Eq + Clone + Sync,
        E: Hash + Eq + Sync,
        C: Clone + Sync,
        O: Clone + Sync,
    {
        Self::solve_portfolio_with_events(model, plan, config, cancel, |_| {})
    }
}

/// 1-indexed Luby restart sequence: `1, 1, 2, 1, 1, 2, 4, 1, 1, 2, 1, 1, 2, 4, 8, ...`
///
/// Computed iteratively (zero recursion, overflow-safe).
pub fn luby(mut i: u64) -> u64 {
    if i == 0 {
        return 1;
    }
    loop {
        let mut k: u32 = 1;
        let mut size: u128 = 1;
        while size < i as u128 {
            k += 1;
            size = (1u128 << k) - 1;
        }
        if size == i as u128 {
            return 1u64.checked_shl(k - 1).unwrap_or(u64::MAX);
        }
        let prev_size = (1u128 << (k - 1)) - 1;
        i = (i as u128 - prev_size) as u64;
    }
}

/// Single branching decision applied after opening a new decision level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BranchAction {
    Assign(i64),
    TightenUb(i64),
    TightenLb(i64),
}

/// Explicit DFS choice frame (zero Rust call-stack recursion).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChoiceFrame {
    epoch_idx: usize,
    level_before: usize,
    node: PropNodeId,
    alt_branch: BranchAction,
}

/// Per-repair parameter bundle distinguishing Level-1 local ALNS repairs from
/// Level-2 Large Ruin repairs without duplicating the repair DFS engine.
#[derive(Debug, Clone, Copy)]
struct LnsRepairParams {
    bt_budget: u64,
    max_solutions: usize,
    noise_override: Option<f64>,
    jitter_override: Option<f64>,
    is_large_ruin: bool,
}

impl LnsRepairParams {
    #[inline]
    fn local(config: &HeuristicConfig) -> Self {
        Self {
            bt_budget: config.lns_repair_backtrack_budget,
            max_solutions: MAX_SOLUTIONS_PER_REPAIR,
            noise_override: None,
            jitter_override: None,
            is_large_ruin: false,
        }
    }

    #[inline]
    fn large_ruin(config: &HeuristicConfig) -> Self {
        Self {
            bt_budget: config
                .lns_repair_backtrack_budget
                .saturating_mul(LNS_LARGE_RUIN_BT_MULT),
            max_solutions: LNS_LARGE_RUIN_MAX_SOLUTIONS,
            noise_override: Some(LNS_LARGE_RUIN_NOISE),
            jitter_override: Some(LNS_LARGE_RUIN_JITTER),
            is_large_ruin: true,
        }
    }
}

/// Stack-allocated cursor and budget/outcome flags for a single chronological LNS repair DFS.
struct LnsRepairCursor {
    active_pos: usize,
    pending_alt: Option<(PropNodeId, BranchAction)>,
    repair_bt: u64,
    repair_nodes: u64,
    repair_solutions: usize,
    best_cand_obj: f64,
    has_distinct_cand: bool,
    improved_best_this_iter: bool,
    stopped: bool,
    budget_hit: bool,
    locally_exhausted: bool,
}

pub(crate) struct SearchEngine<'a, B: Hash + Eq, E: Hash + Eq, C, O> {
    model: &'a IrModel<B, E, C, O>,
    compiled: &'a CompiledProblem,
    obj_index: &'a ObjectiveIndex,
    evaluator: &'a CompiledEvaluator<B, C, O>,
    config: &'a HeuristicConfig,
    prop: Propagator,
    obj_scratch: ObjEvalScratch,
    eval_scratch: collomatique_model_ir::EvalScratch,
    rng: Prng,
    clock: MonotonicClock,
    stats: SolverStats,
    root_fixed_mask: Vec<bool>,
    first_unfixed: Vec<usize>,
    constraint_weights: Vec<f64>,
    extra_weights: Vec<f64>,
    var_conflict_weights: Vec<f64>,
    consecutive_epoch_failures: Vec<u32>,
    local_noise_boost: Vec<f64>,
    phase_flip: Vec<bool>,
    choice_stack: Vec<ChoiceFrame>,
    last_conflict_vars: Vec<BaseVarId>,
    bfs_queue: VecDeque<PropNodeId>,
    bfs_seen_gen: Vec<u32>,
    bfs_gen: u32,
    c_seen_gen: Vec<u32>,
    e_seen_gen: Vec<u32>,
    analysis_gen: u32,
    analysis_c_queue: VecDeque<ConstraintIdx>,
    analysis_e_queue: VecDeque<PropExtraIdx>,
    epoch_culprit_hits: Vec<u32>,
    epoch_culprit_vars: Vec<BaseVarId>,
    epoch_cbj_tries: Vec<u32>,
    culprits_scratch: Vec<usize>,
    best_solution: Option<IncumbentSolution>,
    current_epoch: usize,
    max_epoch_this_run: usize,
    phase: SolverPhase,
    /// Floor decision level that local backtrack / CBJ must never undo below
    /// (`0` in constructive search, `LNS_PIN_LEVEL = 1` during LNS repair).
    base_level: usize,
    /// Lazily initialized on the first incumbent in anytime mode when `lns_enabled`
    /// and `!obj_index.atoms.is_empty()`. Zero allocation when `stop_on_first_solution == true`.
    lns_state: Option<LnsState>,
    /// Temporary noise override active only during a Level-2 Large Ruin repair.
    lns_noise_override: Option<f64>,
    /// Temporary jitter override active only during a Level-2 Large Ruin repair.
    lns_jitter_override: Option<f64>,
    search_incomplete: bool,
    bt_since_restart: u64,
    epoch_bt: u64,
    last_snapshot_ms: u64,
    pareto_plan: Option<&'a ParetoPlan>,
    axis_scratch: Vec<f64>,
    local_pareto: Option<ParetoFront>,
    #[cfg(not(target_arch = "wasm32"))]
    local_pareto_filter: Option<ParetoFilter>,
    last_pareto_emit_ms: Option<u64>,
    last_emitted_pareto_rev: u64,
    pareto_ever_emitted: bool,
    #[cfg(not(target_arch = "wasm32"))]
    portfolio: Option<crate::portfolio::PortfolioWorker<'a>>,
}

impl<'a, B, E, C, O> SearchEngine<'a, B, E, C, O>
where
    B: Hash + Eq + Clone,
    E: Hash + Eq,
    C: Clone,
    O: Clone,
{
    #[cfg(test)]
    fn new(
        model: &'a IrModel<B, E, C, O>,
        compiled: &'a CompiledProblem,
        obj_index: &'a ObjectiveIndex,
        evaluator: &'a CompiledEvaluator<B, C, O>,
        config: &'a HeuristicConfig,
    ) -> Self {
        Self::new_with_clock(
            model,
            compiled,
            obj_index,
            evaluator,
            None,
            config,
            MonotonicClock::start(),
        )
    }

    pub(crate) fn new_with_clock(
        model: &'a IrModel<B, E, C, O>,
        compiled: &'a CompiledProblem,
        obj_index: &'a ObjectiveIndex,
        evaluator: &'a CompiledEvaluator<B, C, O>,
        pareto_plan: Option<&'a ParetoPlan>,
        config: &'a HeuristicConfig,
        clock: MonotonicClock,
    ) -> Self {
        Self::new_inner(
            model,
            compiled,
            obj_index,
            evaluator,
            pareto_plan,
            config,
            clock,
            #[cfg(not(target_arch = "wasm32"))]
            None,
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_for_portfolio(
        model: &'a IrModel<B, E, C, O>,
        compiled: &'a CompiledProblem,
        obj_index: &'a ObjectiveIndex,
        evaluator: &'a CompiledEvaluator<B, C, O>,
        pareto_plan: Option<&'a ParetoPlan>,
        config: &'a HeuristicConfig,
        start_clock: MonotonicClock,
        portfolio: crate::portfolio::PortfolioWorker<'a>,
    ) -> Self {
        Self::new_inner(
            model,
            compiled,
            obj_index,
            evaluator,
            pareto_plan,
            config,
            start_clock,
            Some(portfolio),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_inner(
        model: &'a IrModel<B, E, C, O>,
        compiled: &'a CompiledProblem,
        obj_index: &'a ObjectiveIndex,
        evaluator: &'a CompiledEvaluator<B, C, O>,
        pareto_plan: Option<&'a ParetoPlan>,
        config: &'a HeuristicConfig,
        clock: MonotonicClock,
        #[cfg(not(target_arch = "wasm32"))] portfolio: Option<
            crate::portfolio::PortfolioWorker<'a>,
        >,
    ) -> Self {
        let num_base = compiled.num_base_vars;
        let num_prop = compiled.num_prop_nodes;
        let num_epochs = compiled.epochs.len();
        let num_c = compiled.num_constraints();
        let num_e = compiled.num_prop_extras();

        let active_pareto_plan = if is_pareto_active(config, pareto_plan) {
            pareto_plan
        } else {
            None
        };
        let axis_scratch = match active_pareto_plan {
            Some(plan) => vec![0.0; plan.num_axes()],
            None => Vec::new(),
        };
        #[cfg(not(target_arch = "wasm32"))]
        let in_portfolio = portfolio.is_some();
        #[cfg(target_arch = "wasm32")]
        let in_portfolio = false;

        let local_pareto = match active_pareto_plan {
            Some(plan) if !in_portfolio => Some(ParetoFront::new(plan, config.pareto.clone())),
            _ => None,
        };
        #[cfg(not(target_arch = "wasm32"))]
        let local_pareto_filter = match active_pareto_plan {
            Some(plan) if in_portfolio => {
                Some(ParetoFilter::new(plan, config.pareto.max_front_size))
            }
            _ => None,
        };

        let stats = SolverStats {
            original_constraints: compiled.original_constraints,
            presolved_constraints: num_c,
            ..Default::default()
        };

        Self {
            model,
            compiled,
            obj_index,
            evaluator,
            config,
            prop: Propagator::new(compiled),
            obj_scratch: ObjEvalScratch::new(model.num_extras()),
            eval_scratch: evaluator.new_scratch(),
            rng: Prng::from_seed(config.seed),
            clock,
            stats,
            root_fixed_mask: vec![false; num_base],
            first_unfixed: vec![0; num_epochs],
            constraint_weights: vec![1.0; num_c],
            extra_weights: vec![1.0; num_e],
            var_conflict_weights: vec![0.0; num_base],
            consecutive_epoch_failures: vec![0; num_epochs],
            local_noise_boost: vec![0.0; num_epochs],
            phase_flip: vec![false; num_base],
            choice_stack: Vec::with_capacity(num_base.min(1024)),
            last_conflict_vars: Vec::with_capacity(MAX_CONFLICT_VARS),
            bfs_queue: VecDeque::with_capacity(64),
            bfs_seen_gen: vec![0; num_prop],
            bfs_gen: 0,
            c_seen_gen: vec![0; num_c],
            e_seen_gen: vec![0; num_e],
            analysis_gen: 0,
            analysis_c_queue: VecDeque::with_capacity(MAX_CONFLICT_ANALYSIS_STEPS),
            analysis_e_queue: VecDeque::with_capacity(MAX_CONFLICT_ANALYSIS_STEPS),
            epoch_culprit_hits: vec![0; num_epochs],
            epoch_culprit_vars: Vec::with_capacity(MAX_CONFLICT_VARS),
            epoch_cbj_tries: vec![0; num_epochs],
            culprits_scratch: Vec::with_capacity(num_epochs),
            best_solution: None,
            current_epoch: 0,
            max_epoch_this_run: 0,
            phase: SolverPhase::Constructive,
            base_level: 0,
            lns_state: None,
            lns_noise_override: None,
            lns_jitter_override: None,
            search_incomplete: false,
            bt_since_restart: 0,
            epoch_bt: 0,
            last_snapshot_ms: 0,
            pareto_plan: active_pareto_plan,
            axis_scratch,
            local_pareto,
            #[cfg(not(target_arch = "wasm32"))]
            local_pareto_filter,
            last_pareto_emit_ms: None,
            last_emitted_pareto_rev: 0,
            pareto_ever_emitted: false,
            #[cfg(not(target_arch = "wasm32"))]
            portfolio,
        }
    }

    #[inline]
    fn active_pareto_axis_map(&self) -> Option<&'a ObjectiveAxisMap> {
        self.pareto_plan.map(ParetoPlan::axis_map)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn search_incomplete(&self) -> bool {
        self.search_incomplete
    }

    #[inline]
    fn worker_id(&self) -> usize {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(port) = &self.portfolio {
            return port.worker_id;
        }
        0
    }

    #[inline]
    fn is_cancelled(&self, cancel: &CancelToken) -> bool {
        if cancel.is_cancelled() {
            return true;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(port) = &self.portfolio
            && port.is_internal_cancelled()
        {
            return true;
        }
        false
    }

    pub(crate) fn run<F: FnMut(IrSolverEvent)>(
        &mut self,
        cancel: &CancelToken,
        mut on_event: F,
    ) -> Result<SolveOutcome, SolveError> {
        // 1. Root propagation at level 0.
        if let Err(conflict) = self.prop.propagate_root(self.compiled) {
            self.capture_conflict_vars(conflict);
            return Ok(self.finish(SolveStatus::Infeasible, &mut on_event));
        }

        // Capture root-fixed mask for visual snapshots.
        for i in 0..self.compiled.num_base_vars {
            self.root_fixed_mask[i] = self.prop.state.lb[i] == self.prop.state.ub[i];
        }

        // Emit initial VisualSnapshot immediately after root propagation.
        self.emit_snapshot(&mut on_event);

        // Immediate cancellation / zero-time-limit check after initial snapshot.
        if self.is_cancelled(cancel) || self.clock.is_expired(self.config.time_limit_ms) {
            return Ok(self.finish(SolveStatus::Stopped, &mut on_event));
        }

        // 2. Iterative epoch-based DFS loop (zero recursion).
        let num_epochs = self.compiled.epochs.len();
        let mut entering_epoch = true;
        let mut pending_alt: Option<(PropNodeId, BranchAction)> = None;
        let mut ops: u64 = 0;

        let terminal_status = loop {
            ops = ops.wrapping_add(1);
            if (ops & 0xFF) == 0 {
                self.clock.tick();
                if self.is_cancelled(cancel)
                    || self.clock.is_expired(self.config.time_limit_ms)
                    || self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m)
                {
                    break SolveStatus::Stopped;
                }
                let elapsed = self.clock.elapsed_ms();
                if elapsed.saturating_sub(self.last_snapshot_ms) >= self.config.snapshot_interval_ms
                {
                    self.emit_snapshot(&mut on_event);
                    self.maybe_emit_local_pareto(false, &mut on_event);
                    if self.is_cancelled(cancel) {
                        break SolveStatus::Stopped;
                    }
                }
            }

            // 2a. Execute a queued alternative branch from a popped ChoiceFrame.
            if let Some((node, alt_action)) = pending_alt.take() {
                if self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m) {
                    break SolveStatus::Stopped;
                }
                self.stats.nodes += 1;
                // CRITICAL: always open a fresh decision level for alt_branch so it
                // never leaks into frame.level_before (or level 0).
                self.prop.push_level_for_epoch(self.current_epoch);
                if let Err(conflict) =
                    apply_branch_action(&mut self.prop, self.compiled, node, alt_action)
                    && let Some(status) =
                        self.handle_conflict(conflict, &mut entering_epoch, &mut pending_alt)
                {
                    break status;
                }
                continue;
            }

            // 2b. Complete assignment reached across all epochs.
            if self.current_epoch == num_epochs {
                let num_base = self.compiled.num_base_vars;
                let base_values: Vec<i64> = self.prop.state.lb[..num_base].to_vec();
                debug_assert!(
                    (0..num_base).all(|i| self.prop.state.lb[i] == self.prop.state.ub[i]),
                    "complete assignment reached with unfixed base variable"
                );

                let active_axis_map = self.active_pareto_axis_map();
                let eval_res = self.evaluator.check_and_eval_objective_with_axes(
                    &base_values,
                    active_axis_map,
                    &mut self.axis_scratch,
                    &mut self.eval_scratch,
                )?;
                debug_assert!(
                    eval_res.is_some(),
                    "propagator produced an infeasible complete assignment!"
                );
                let Some(obj) = eval_res else {
                    // Defensive release fallback: treat as conflict if ever reached.
                    if num_epochs > 0 {
                        self.current_epoch = num_epochs - 1;
                        entering_epoch = false;
                    }
                    self.clear_epoch_culprits();
                    let conflict = if num_base > 0 {
                        ConflictSource::Decision(PropNodeId::new(0))
                    } else {
                        ConflictSource::RootInfeasible
                    };
                    if let Some(status) =
                        self.handle_conflict(conflict, &mut entering_epoch, &mut pending_alt)
                    {
                        break status;
                    }
                    continue;
                };
                self.stats.solutions_found += 1;
                self.stats.current_objective = Some(obj);
                self.sync_stats();
                self.stats
                    .first_solution_ms
                    .get_or_insert(self.stats.elapsed_ms);

                let is_strictly_better = self
                    .best_solution
                    .as_ref()
                    .is_none_or(|best| obj < best.objective - OBJECTIVE_IMPROVEMENT_EPS);
                self.record_incumbent(&base_values, obj, is_strictly_better, true, &mut on_event);

                if self.config.stop_on_first_solution {
                    break SolveStatus::FirstSolutionFound;
                }

                // If no untried choices remain and the search has been exact so far
                // (e.g. 0 free vars, root-fixed, or unique solution on final branch),
                // we have exhausted the entire search tree.
                if self.choice_stack.is_empty() && !self.search_incomplete {
                    break SolveStatus::Exhausted;
                }

                // Anytime mode: check stop conditions before launching LNS or a diversified restart.
                if self.is_cancelled(cancel)
                    || self.clock.is_expired(self.config.time_limit_ms)
                    || self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m)
                    || self
                        .config
                        .max_restarts
                        .is_some_and(|m| self.stats.restarts >= m)
                {
                    break SolveStatus::Stopped;
                }

                self.search_incomplete = true;
                if self.config.lns_enabled && !self.obj_index.atoms.is_empty() {
                    self.enter_or_reseed_lns(&base_values, obj);
                    if let Some(stop_status) = self.run_lns_round(cancel, &mut on_event)? {
                        break stop_status;
                    }
                    // Constructive escape after LNS stagnation / bounded round:
                    // re-check all stop limits BEFORE incrementing `stats.restarts`.
                    if self.is_cancelled(cancel)
                        || self.clock.is_expired(self.config.time_limit_ms)
                        || self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m)
                        || self
                            .config
                            .max_restarts
                            .is_some_and(|m| self.stats.restarts >= m)
                    {
                        break SolveStatus::Stopped;
                    }
                }
                self.phase = SolverPhase::Constructive;
                self.global_restart(&mut entering_epoch, &mut pending_alt);
                continue;
            }

            // 2c. Enter current epoch (mark decision level start & telemetry).
            if entering_epoch {
                #[cfg(not(target_arch = "wasm32"))]
                if self.current_epoch == 0
                    && self.stats.restarts > 0
                    && self.choice_stack.is_empty()
                    && self.try_import_hub_incumbent_for_lns()
                {
                    if let Some(stop_status) = self.run_lns_round(cancel, &mut on_event)? {
                        break stop_status;
                    }
                    if self.is_cancelled(cancel)
                        || self.clock.is_expired(self.config.time_limit_ms)
                        || self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m)
                        || self
                            .config
                            .max_restarts
                            .is_some_and(|m| self.stats.restarts >= m)
                    {
                        break SolveStatus::Stopped;
                    }
                    self.phase = SolverPhase::Constructive;
                    self.global_restart(&mut entering_epoch, &mut pending_alt);
                    continue;
                }

                self.prop.state.mark_epoch_start(self.current_epoch);
                self.stats.max_epoch_reached = self.stats.max_epoch_reached.max(self.current_epoch);
                self.max_epoch_this_run = self.max_epoch_this_run.max(self.current_epoch);
                self.epoch_bt = 0;
                self.clear_epoch_culprits();
                entering_epoch = false;
            }

            // 2d. Select next branching decision in current epoch
            //     (Pass 1: Demand-Constraint MRV + LCV; Pass 2: dom/wdeg + LCV fallback).
            let Some((node, first_branch, alt_branch)) = self.select_branch(self.current_epoch)
            else {
                // All variables in current_epoch are fixed: advance cleanly to next epoch.
                self.consecutive_epoch_failures[self.current_epoch] = 0;
                self.epoch_cbj_tries[self.current_epoch] = 0;
                self.local_noise_boost[self.current_epoch] = 0.0;
                self.current_epoch += 1;
                entering_epoch = true;
                continue;
            };

            if self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m) {
                break SolveStatus::Stopped;
            }

            let level_before = self.prop.current_level();
            self.choice_stack.push(ChoiceFrame {
                epoch_idx: self.current_epoch,
                level_before,
                node,
                alt_branch,
            });
            self.stats.nodes += 1;
            self.prop.push_level_for_epoch(self.current_epoch);
            if let Err(conflict) =
                apply_branch_action(&mut self.prop, self.compiled, node, first_branch)
                && let Some(status) =
                    self.handle_conflict(conflict, &mut entering_epoch, &mut pending_alt)
            {
                break status;
            }
        };

        Ok(self.finish(terminal_status, &mut on_event))
    }

    fn record_incumbent<F: FnMut(IrSolverEvent)>(
        &mut self,
        values: &[i64],
        obj: f64,
        is_strictly_better_local: bool,
        always_share_in_portfolio: bool,
        on_event: &mut F,
    ) {
        let elapsed_ms = self.stats.elapsed_ms;
        let source = IncumbentSource::HeuristicWorker(self.worker_id());

        if is_strictly_better_local {
            self.stats.best_objective = Some(obj);
            let incumbent = IncumbentSolution {
                base_values: values.to_vec(),
                objective: obj,
                stats: self.stats.clone(),
                source,
            };
            self.best_solution = Some(incumbent.clone());

            #[cfg(not(target_arch = "wasm32"))]
            if let Some(port) = self.portfolio.as_mut() {
                let axis_scores = self.pareto_plan.map(|_| self.axis_scratch.as_slice());
                if let (Some(filter), Some(axes)) = (self.local_pareto_filter.as_mut(), axis_scores)
                {
                    filter.observe(axes, obj);
                }
                let became_leader = port.publish_incumbent(
                    values,
                    obj,
                    axis_scores,
                    &self.root_fixed_mask,
                    &self.stats,
                );
                if became_leader {
                    self.emit_snapshot(on_event);
                }
                return;
            }

            if let Some(front) = self.local_pareto.as_mut() {
                front.insert_global_best(values, obj, &self.axis_scratch, elapsed_ms, source);
            }
            on_event(IrSolverEvent::Incumbent(incumbent));
            self.emit_snapshot(on_event);
            self.maybe_emit_local_pareto(false, on_event);
            return;
        }

        #[cfg(not(target_arch = "wasm32"))]
        if always_share_in_portfolio && let Some(port) = self.portfolio.as_mut() {
            let axis_scores = self.pareto_plan.map(|_| self.axis_scratch.as_slice());
            if let (Some(filter), Some(axes)) = (self.local_pareto_filter.as_mut(), axis_scores) {
                filter.observe(axes, obj);
            }
            let became_leader = port.publish_incumbent(
                values,
                obj,
                axis_scores,
                &self.root_fixed_mask,
                &self.stats,
            );
            if became_leader {
                self.emit_snapshot(on_event);
            }
            return;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = always_share_in_portfolio;

        self.record_non_incumbent_pareto(values, obj);
    }

    fn record_non_incumbent_pareto(&mut self, values: &[i64], obj: f64) {
        if self.pareto_plan.is_none() {
            return;
        }
        let elapsed_ms = self.stats.elapsed_ms;

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(port) = self.portfolio.as_ref() {
            let accepted = self
                .local_pareto_filter
                .as_mut()
                .is_none_or(|filter| filter.try_accept(&self.axis_scratch, obj));
            if accepted {
                port.record_pareto_candidate(values, obj, &self.axis_scratch, elapsed_ms);
            }
            return;
        }

        let source = IncumbentSource::HeuristicWorker(self.worker_id());
        if let Some(front) = self.local_pareto.as_mut() {
            let _ = front.try_insert_candidate(values, obj, &self.axis_scratch, elapsed_ms, source);
        }
    }

    fn maybe_emit_local_pareto<F: FnMut(IrSolverEvent)>(&mut self, force: bool, on_event: &mut F) {
        let Some(front) = self.local_pareto.as_ref() else {
            return;
        };
        let rev = front.revision();
        if rev == self.last_emitted_pareto_rev {
            return;
        }
        let now_ms = self.clock.elapsed_ms();
        if !force
            && self.last_pareto_emit_ms.is_some_and(|prev| {
                now_ms.saturating_sub(prev) < self.config.pareto.emit_interval_ms
            })
        {
            return;
        }
        let archive = front.build_curated_archive();
        if archive.solutions.len() >= 2 || self.pareto_ever_emitted {
            self.last_pareto_emit_ms = Some(now_ms);
            self.last_emitted_pareto_rev = rev;
            self.pareto_ever_emitted = true;
            on_event(IrSolverEvent::ParetoArchive(archive));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn sync_portfolio_incumbent_for_lns(&mut self, lns: &mut LnsState) {
        let Some(port) = self.portfolio.as_mut() else {
            return;
        };
        if port.hub.best_revision() == port.last_seen_revision {
            return;
        }
        let imported_better_best = port.sync_elites_into(
            &mut lns.elite_pool,
            &self.root_fixed_mask,
            &mut self.best_solution,
            &mut self.stats,
        );
        if imported_better_best && let Some(best) = self.best_solution.as_ref() {
            let saved_round_iters = lns.round_iters;
            lns.reseed(&best.base_values, best.objective);
            lns.round_iters = saved_round_iters;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn try_import_hub_incumbent_for_lns(&mut self) -> bool {
        if self.best_solution.is_some()
            || !self.config.lns_enabled
            || self.config.stop_on_first_solution
            || self.obj_index.atoms.is_empty()
        {
            return false;
        }
        let Some(port) = self.portfolio.as_mut() else {
            return false;
        };
        if port.hub.best_revision() == 0 {
            return false;
        }
        let total_free_vars = self.root_fixed_mask.iter().filter(|&&f| !f).count();
        let mut tmp_pool = crate::lns::ElitePool::with_capacity(
            self.config.elite_pool_capacity,
            self.compiled.num_base_vars,
            total_free_vars,
        );
        let imported = port.sync_elites_into(
            &mut tmp_pool,
            &self.root_fixed_mask,
            &mut self.best_solution,
            &mut self.stats,
        );
        if !imported {
            return false;
        }
        let Some(best) = self.best_solution.as_ref() else {
            return false;
        };
        let best_values = best.base_values.clone();
        let best_obj = best.objective;
        self.search_incomplete = true;
        self.enter_or_reseed_lns(&best_values, best_obj);
        if let Some(lns) = self.lns_state.as_mut() {
            for entry in tmp_pool.entries() {
                lns.elite_pool
                    .try_insert(&entry.values, entry.objective, &self.root_fixed_mask);
            }
        }
        true
    }

    fn enter_or_reseed_lns(&mut self, values: &[i64], objective: f64) {
        if let Some(lns) = self.lns_state.as_mut() {
            lns.reseed(values, objective);
            lns.elite_pool
                .try_insert(values, objective, &self.root_fixed_mask);
        } else {
            self.lns_state = Some(LnsState::with_elite_capacity(
                self.compiled,
                self.obj_index,
                &self.root_fixed_mask,
                values,
                objective,
                self.config.elite_pool_capacity,
            ));
        }
    }

    fn run_lns_round<F: FnMut(IrSolverEvent)>(
        &mut self,
        cancel: &CancelToken,
        on_event: &mut F,
    ) -> Result<Option<SolveStatus>, SolveError> {
        let Some(mut lns) = self.lns_state.take() else {
            return Ok(None);
        };
        let result = self.run_lns_round_with(&mut lns, cancel, on_event);
        self.lns_state = Some(lns);
        result
    }

    fn run_lns_round_with<F: FnMut(IrSolverEvent)>(
        &mut self,
        lns: &mut LnsState,
        cancel: &CancelToken,
        on_event: &mut F,
    ) -> Result<Option<SolveStatus>, SolveError> {
        if lns.free_epochs.is_empty() || lns.total_free_vars == 0 {
            return Ok(None);
        }
        self.phase = SolverPhase::Lns;

        loop {
            // 1. Top-of-iteration clock tick & stop checks (critical on wasm32 when fast
            // repairs execute < 256 inner ops). Throttled snapshots are emitted inside
            // `run_single_lns_repair_inner` while `LNS_PIN_LEVEL = 1` is active so the
            // minimap always shows the pinned grid + destroyed neighborhood instead of
            // an erased level-0 trail.
            self.clock.tick();
            if self.is_cancelled(cancel)
                || self.clock.is_expired(self.config.time_limit_ms)
                || self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m)
            {
                return Ok(Some(SolveStatus::Stopped));
            }

            // 2. Strict per-round cap when restart-bounded so `max_restarts` always terminates.
            if self.config.max_restarts.is_some()
                && lns.round_iters >= LNS_MAX_ITERS_PER_BOUNDED_ROUND
            {
                return Ok(None);
            }

            // 2b. Lock-free reactive sync against the cooperative hub (~1 ns when unchanged).
            // Immediately reseeds `working_values` onto a strictly better peer/external incumbent
            // while preserving `lns.round_iters` so restart-bounded rounds still terminate.
            #[cfg(not(target_arch = "wasm32"))]
            self.sync_portfolio_incumbent_for_lns(lns);

            // 3. Progressive 3-level escape when Level-1 local ALNS stagnates.
            if lns.is_locally_stagnant() {
                if lns.should_escape_constructive() {
                    // Level-3: escape to a diversified constructive global restart.
                    return Ok(None);
                }

                // Level-2: Large Ruin from an elite base without reconstructing from epoch 0.
                if let Some(elite_idx) = lns.elite_pool.pick_index_for_large_ruin(&mut self.rng) {
                    lns.elite_pool
                        .copy_entry_values(elite_idx, &mut lns.ruin_base_values);
                } else {
                    lns.ruin_base_values.copy_from_slice(&lns.working_values);
                }

                let extra_values = self
                    .evaluator
                    .eval_extras(&lns.ruin_base_values, &mut self.eval_scratch)?;
                lns.recompute_hotspots_from_ruin_base(
                    self.obj_index,
                    &self.root_fixed_mask,
                    extra_values,
                );

                let freed =
                    lns.destroy_large_ruin(self.compiled, &self.root_fixed_mask, &mut self.rng);
                lns.hotspots_dirty = true;
                if freed == 0 {
                    return Ok(None);
                }

                // Increment iteration counters BEFORE repair so `lns_improvements <= lns_iterations`
                // holds on every emitted event during the repair attempt.
                self.stats.lns_iterations += 1;
                lns.round_iters += 1;

                let outcome = self.run_single_lns_repair(
                    lns,
                    LnsRepairParams::large_ruin(self.config),
                    cancel,
                    on_event,
                )?;
                if matches!(outcome, RepairOutcome::Stopped) {
                    return Ok(Some(SolveStatus::Stopped));
                }

                lns.record_large_ruin_outcome(outcome);
                continue;
            }

            // 4. Level-1 local ALNS loop around `working_values`.
            if lns.hotspots_dirty {
                let extra_values = self
                    .evaluator
                    .eval_extras(&lns.working_values, &mut self.eval_scratch)?;
                lns.recompute_hotspots(self.obj_index, &self.root_fixed_mask, extra_values);
            }

            let op = lns.select_destroy_operator(&mut self.rng);
            let freed = lns.destroy(
                op,
                self.compiled,
                self.obj_index,
                &self.root_fixed_mask,
                &mut self.rng,
            );
            if freed == 0 {
                return Ok(None);
            }

            // Increment iteration counters BEFORE repair so `lns_improvements <= lns_iterations`
            // holds on every emitted event during the repair attempt.
            self.stats.lns_iterations += 1;
            lns.round_iters += 1;

            let outcome = self.run_single_lns_repair(
                lns,
                LnsRepairParams::local(self.config),
                cancel,
                on_event,
            )?;
            if matches!(outcome, RepairOutcome::Stopped) {
                return Ok(Some(SolveStatus::Stopped));
            }

            let best = self
                .best_solution
                .as_ref()
                .expect("LNS round requires a verified best_solution");
            lns.record_outcome(op, outcome, &best.base_values, best.objective);
        }
    }

    /// Unconditional Step 5 bit-exact restoration of `BoundTrail`, `Propagator`, and
    /// temporary LNS noise/jitter overrides to level 0.
    fn restore_after_lns_repair(&mut self) {
        self.choice_stack.clear();
        self.undo_to_level_rewinding(0);
        self.base_level = 0;
        self.lns_noise_override = None;
        self.lns_jitter_override = None;
        self.prop.state.epoch_level_start.fill(0);
        debug_assert_eq!(self.prop.current_level(), 0);
        debug_assert!(self.prop.state.trail.is_empty());
        debug_assert!(self.prop.queues_empty());
    }

    fn run_single_lns_repair<F: FnMut(IrSolverEvent)>(
        &mut self,
        lns: &mut LnsState,
        params: LnsRepairParams,
        cancel: &CancelToken,
        on_event: &mut F,
    ) -> Result<RepairOutcome, SolveError> {
        let result = self.run_single_lns_repair_inner(lns, params, cancel, on_event);
        self.restore_after_lns_repair();
        result
    }

    /// Strictly chronological conflict handler above `LNS_PIN_LEVEL` for LNS repair.
    ///
    /// Returns `true` to continue the DFS loop with `cursor.pending_alt`, or `false` to break.
    fn handle_lns_conflict(
        &mut self,
        conflict: ConflictSource,
        active_epochs: &[usize],
        bt_budget: u64,
        cursor: &mut LnsRepairCursor,
    ) -> bool {
        self.stats.backtracks += 1;
        cursor.repair_bt += 1;
        self.bump_conflict_weights(conflict);
        self.capture_conflict_vars(conflict);

        if cursor.repair_bt >= bt_budget {
            cursor.budget_hit = true;
            return false;
        }

        let Some(frame) = self.choice_stack.pop() else {
            cursor.locally_exhausted = true;
            return false;
        };
        debug_assert!(frame.level_before >= LNS_PIN_LEVEL);
        self.undo_to_level_rewinding(frame.level_before);
        self.current_epoch = frame.epoch_idx;
        cursor.active_pos = active_epochs
            .binary_search(&frame.epoch_idx)
            .expect("LNS choice frame epoch must belong to active_epochs");
        cursor.pending_alt = Some((frame.node, frame.alt_branch));
        true
    }

    fn run_single_lns_repair_inner<F: FnMut(IrSolverEvent)>(
        &mut self,
        lns: &mut LnsState,
        params: LnsRepairParams,
        cancel: &CancelToken,
        on_event: &mut F,
    ) -> Result<RepairOutcome, SolveError> {
        let num_base = self.compiled.num_base_vars;

        // Step 1: Reset to level 0, open dedicated LNS_PIN_LEVEL = 1, batch-pin, single propagate.
        self.choice_stack.clear();
        self.undo_to_level_rewinding(0);
        self.last_conflict_vars.clear();
        debug_assert_eq!(self.prop.current_level(), 0);
        debug_assert!(self.prop.state.trail.is_empty());

        let pin_level = self.prop.push_level_for_epoch(0);
        debug_assert_eq!(pin_level, LNS_PIN_LEVEL);
        debug_assert_eq!(self.prop.current_level(), LNS_PIN_LEVEL);
        self.base_level = LNS_PIN_LEVEL;
        self.prop.state.epoch_level_start.fill(LNS_PIN_LEVEL);

        let pin_base = if params.is_large_ruin {
            &lns.ruin_base_values
        } else {
            &lns.working_values
        };
        let mut pin_ok = true;
        for (i, &val) in pin_base.iter().enumerate().take(num_base) {
            if !lns.free_mask[i] && !self.root_fixed_mask[i] {
                let node = PropNodeId::new(i as u32);
                let v = val as i128;
                let src = ConflictSource::Decision(node);
                if self
                    .prop
                    .tighten_lb_i128(self.compiled, node, v, src)
                    .is_err()
                    || self
                        .prop
                        .tighten_ub_i128(self.compiled, node, v, src)
                        .is_err()
                {
                    self.prop.clear_queues();
                    pin_ok = false;
                    break;
                }
            }
        }
        if pin_ok && self.prop.propagate(self.compiled).is_err() {
            pin_ok = false;
        }
        debug_assert!(
            pin_ok,
            "pinning a subset of a verified feasible incumbent must never conflict"
        );
        if !pin_ok {
            return Ok(RepairOutcome::NoImprovement {
                locally_exhausted: true,
            });
        }

        // Step 2: Collect active epochs with remaining unfixed variables after level-1 propagation.
        lns.active_epochs.clear();
        for &ep in &lns.free_epochs {
            if self.compiled.epochs[ep]
                .vars
                .iter()
                .any(|&n| !self.prop.state.is_fixed(n))
            {
                lns.active_epochs.push(ep);
                self.first_unfixed[ep] = 0;
            }
        }
        if lns.active_epochs.is_empty() {
            let elapsed = self.clock.elapsed_ms();
            if elapsed.saturating_sub(self.last_snapshot_ms) >= self.config.snapshot_interval_ms {
                self.emit_snapshot(on_event);
                self.maybe_emit_local_pareto(false, on_event);
                if self.is_cancelled(cancel) {
                    return Ok(RepairOutcome::Stopped);
                }
            }
            return Ok(RepairOutcome::NoImprovement {
                locally_exhausted: true,
            });
        }

        // Step 3: Reset local constructive hints, set noise/jitter overrides, & apply one-shot
        // hotspot perturbation.
        self.lns_noise_override = params.noise_override;
        self.lns_jitter_override = params.jitter_override;
        self.phase_flip.fill(false);
        self.consecutive_epoch_failures.fill(0);
        self.epoch_cbj_tries.fill(0);
        self.local_noise_boost.fill(0.0);
        let iter_idx = self.stats.lns_iterations.saturating_sub(1);
        let perturb_iter = if params.is_large_ruin { 1 } else { iter_idx };
        let perturb_vars =
            lns.select_hotspot_perturb_vars(perturb_iter, &self.root_fixed_mask, &mut self.rng);
        for &node in perturb_vars {
            if !self.prop.state.is_fixed(node) {
                self.phase_flip[node.index()] = true;
            }
        }

        // Step 4: Strictly chronological DFS loop above LNS_PIN_LEVEL over `lns.active_epochs`.
        let bt_budget = params.bt_budget;
        let node_budget = bt_budget.saturating_mul(16).max(512);
        let max_solutions = params.max_solutions;
        let mut cursor = LnsRepairCursor {
            active_pos: 0,
            pending_alt: None,
            repair_bt: 0,
            repair_nodes: 0,
            repair_solutions: 0,
            best_cand_obj: f64::INFINITY,
            has_distinct_cand: false,
            improved_best_this_iter: false,
            stopped: false,
            budget_hit: false,
            locally_exhausted: false,
        };

        self.current_epoch = lns.active_epochs[0];
        self.prop.state.mark_epoch_start(self.current_epoch);
        let elapsed = self.clock.elapsed_ms();
        if elapsed.saturating_sub(self.last_snapshot_ms) >= self.config.snapshot_interval_ms {
            self.emit_snapshot(on_event);
            self.maybe_emit_local_pareto(false, on_event);
            if self.is_cancelled(cancel) {
                return Ok(RepairOutcome::Stopped);
            }
        }
        let mut ops: u64 = 0;

        loop {
            ops = ops.wrapping_add(1);
            if (ops & 0xFF) == 0 {
                self.clock.tick();
                if self.is_cancelled(cancel)
                    || self.clock.is_expired(self.config.time_limit_ms)
                    || self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m)
                {
                    cursor.stopped = true;
                    break;
                }
                let elapsed = self.clock.elapsed_ms();
                if elapsed.saturating_sub(self.last_snapshot_ms) >= self.config.snapshot_interval_ms
                {
                    self.emit_snapshot(on_event);
                    self.maybe_emit_local_pareto(false, on_event);
                    if self.is_cancelled(cancel) {
                        cursor.stopped = true;
                        break;
                    }
                }
            }

            // 4a. Execute a queued alternative branch from a popped ChoiceFrame.
            if let Some((node, alt_action)) = cursor.pending_alt.take() {
                if self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m) {
                    cursor.stopped = true;
                    break;
                }
                if cursor.repair_nodes >= node_budget {
                    cursor.budget_hit = true;
                    break;
                }
                self.stats.nodes += 1;
                cursor.repair_nodes += 1;
                self.prop.push_level_for_epoch(self.current_epoch);
                if let Err(conflict) =
                    apply_branch_action(&mut self.prop, self.compiled, node, alt_action)
                    && !self.handle_lns_conflict(
                        conflict,
                        &lns.active_epochs,
                        bt_budget,
                        &mut cursor,
                    )
                {
                    break;
                }
                continue;
            }

            // 4b. Complete assignment reached across all active epochs.
            if cursor.active_pos == lns.active_epochs.len() {
                lns.cand_values
                    .copy_from_slice(&self.prop.state.lb[..num_base]);
                debug_assert!(
                    (0..num_base).all(|i| self.prop.state.lb[i] == self.prop.state.ub[i]),
                    "LNS repair reached complete assignment with unfixed base variable"
                );

                let active_axis_map = self.active_pareto_axis_map();
                let eval_res = self.evaluator.check_and_eval_objective_with_axes(
                    &lns.cand_values,
                    active_axis_map,
                    &mut self.axis_scratch,
                    &mut self.eval_scratch,
                )?;
                debug_assert!(
                    eval_res.is_some(),
                    "propagator produced an infeasible complete assignment during LNS repair!"
                );
                let Some(obj) = eval_res else {
                    let conflict = if num_base > 0 {
                        ConflictSource::Decision(PropNodeId::new(0))
                    } else {
                        ConflictSource::RootInfeasible
                    };
                    if !self.handle_lns_conflict(
                        conflict,
                        &lns.active_epochs,
                        bt_budget,
                        &mut cursor,
                    ) {
                        break;
                    }
                    continue;
                };
                self.stats.solutions_found += 1;
                self.stats.current_objective = Some(obj);
                cursor.repair_solutions += 1;
                self.sync_stats();
                self.stats
                    .first_solution_ms
                    .get_or_insert(self.stats.elapsed_ms);

                lns.elite_pool
                    .try_insert(&lns.cand_values, obj, &self.root_fixed_mask);
                let is_distinct = if params.is_large_ruin {
                    lns.cand_values != lns.ruin_base_values
                } else {
                    lns.cand_values != lns.working_values
                };
                let is_strictly_better_best = self
                    .best_solution
                    .as_ref()
                    .is_none_or(|best| obj < best.objective - OBJECTIVE_IMPROVEMENT_EPS);
                if is_strictly_better_best {
                    if !cursor.improved_best_this_iter {
                        self.stats.lns_improvements += 1;
                        cursor.improved_best_this_iter = true;
                        debug_assert!(
                            self.stats.lns_improvements <= self.stats.lns_iterations,
                            "lns_improvements ({}) exceeded lns_iterations ({})",
                            self.stats.lns_improvements,
                            self.stats.lns_iterations
                        );
                    }
                    self.record_incumbent(&lns.cand_values, obj, true, false, on_event);
                    if self.is_cancelled(cancel) {
                        cursor.stopped = true;
                        break;
                    }
                } else {
                    self.record_non_incumbent_pareto(&lns.cand_values, obj);
                }

                if (is_distinct || is_strictly_better_best) && obj < cursor.best_cand_obj {
                    lns.best_cand_values.copy_from_slice(&lns.cand_values);
                    cursor.best_cand_obj = obj;
                    cursor.has_distinct_cand = true;
                }

                // Multi-solution continuation inside the same neighborhood.
                if cursor.repair_solutions < max_solutions
                    && cursor.repair_bt < bt_budget
                    && cursor.repair_nodes < node_budget
                    && let Some(frame) = self.choice_stack.pop()
                {
                    debug_assert!(frame.level_before >= LNS_PIN_LEVEL);
                    self.undo_to_level_rewinding(frame.level_before);
                    self.current_epoch = frame.epoch_idx;
                    cursor.active_pos = lns
                        .active_epochs
                        .binary_search(&frame.epoch_idx)
                        .expect("LNS choice frame epoch must belong to active_epochs");
                    cursor.pending_alt = Some((frame.node, frame.alt_branch));
                    continue;
                }

                if cursor.repair_solutions < max_solutions
                    && (cursor.repair_bt >= bt_budget || cursor.repair_nodes >= node_budget)
                    && !self.choice_stack.is_empty()
                {
                    cursor.budget_hit = true;
                }
                cursor.locally_exhausted = self.choice_stack.is_empty();
                break;
            }

            // 4c. Select next branching decision in current active epoch.
            self.current_epoch = lns.active_epochs[cursor.active_pos];
            let Some((node, first_branch, alt_branch)) = self.select_branch(self.current_epoch)
            else {
                cursor.active_pos += 1;
                if cursor.active_pos < lns.active_epochs.len() {
                    self.current_epoch = lns.active_epochs[cursor.active_pos];
                    self.prop.state.mark_epoch_start(self.current_epoch);
                }
                continue;
            };

            if self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m) {
                cursor.stopped = true;
                break;
            }
            if cursor.repair_nodes >= node_budget {
                cursor.budget_hit = true;
                break;
            }

            let level_before = self.prop.current_level();
            debug_assert!(level_before >= LNS_PIN_LEVEL);
            self.choice_stack.push(ChoiceFrame {
                epoch_idx: self.current_epoch,
                level_before,
                node,
                alt_branch,
            });
            self.stats.nodes += 1;
            cursor.repair_nodes += 1;
            self.prop.push_level_for_epoch(self.current_epoch);
            if let Err(conflict) =
                apply_branch_action(&mut self.prop, self.compiled, node, first_branch)
                && !self.handle_lns_conflict(conflict, &lns.active_epochs, bt_budget, &mut cursor)
            {
                break;
            }
        }

        // Emit a throttled end-of-repair snapshot while `LNS_PIN_LEVEL` is still active
        // (before Step 5 rewinds to level 0) so medium repairs also display their live
        // partial progress and fresh conflicts.
        if !cursor.stopped {
            let elapsed = self.clock.elapsed_ms();
            if elapsed.saturating_sub(self.last_snapshot_ms) >= self.config.snapshot_interval_ms {
                self.emit_snapshot(on_event);
                self.maybe_emit_local_pareto(false, on_event);
                if self.is_cancelled(cancel) {
                    cursor.stopped = true;
                }
            }
        }

        // Step 6: Strict outcome precedence & working_values acceptance policy.
        // (Step 5 bit-exact trail restoration is executed unconditionally by the caller wrapper.)
        if cursor.stopped {
            Ok(RepairOutcome::Stopped)
        } else if cursor.improved_best_this_iter {
            debug_assert!(cursor.has_distinct_cand);
            lns.working_values.copy_from_slice(&lns.best_cand_values);
            lns.working_objective = cursor.best_cand_obj;
            lns.hotspots_dirty = true;
            Ok(RepairOutcome::ImprovedBest)
        } else if params.is_large_ruin {
            if cursor.has_distinct_cand {
                lns.working_values.copy_from_slice(&lns.best_cand_values);
                lns.working_objective = cursor.best_cand_obj;
                lns.hotspots_dirty = true;
                Ok(RepairOutcome::AcceptedBasinJump)
            } else if cursor.budget_hit {
                Ok(RepairOutcome::BudgetExhausted)
            } else {
                Ok(RepairOutcome::NoImprovement {
                    locally_exhausted: cursor.locally_exhausted,
                })
            }
        } else if cursor.has_distinct_cand
            && cursor.best_cand_obj < lns.working_objective - OBJECTIVE_IMPROVEMENT_EPS
        {
            lns.working_values.copy_from_slice(&lns.best_cand_values);
            lns.working_objective = cursor.best_cand_obj;
            lns.hotspots_dirty = true;
            Ok(RepairOutcome::ImprovedWorking)
        } else if cursor.has_distinct_cand
            && cursor.best_cand_obj <= lns.working_objective + OBJECTIVE_IMPROVEMENT_EPS
        {
            lns.working_values.copy_from_slice(&lns.best_cand_values);
            lns.working_objective = cursor.best_cand_obj;
            lns.hotspots_dirty = true;
            Ok(RepairOutcome::AcceptedSideways)
        } else if cursor.budget_hit {
            Ok(RepairOutcome::BudgetExhausted)
        } else {
            Ok(RepairOutcome::NoImprovement {
                locally_exhausted: cursor.locally_exhausted,
            })
        }
    }

    fn handle_conflict(
        &mut self,
        conflict: ConflictSource,
        entering_epoch: &mut bool,
        pending_alt: &mut Option<(PropNodeId, BranchAction)>,
    ) -> Option<SolveStatus> {
        self.stats.backtracks += 1;
        self.bt_since_restart += 1;
        self.epoch_bt += 1;

        self.bump_conflict_weights(conflict);
        self.capture_conflict_vars(conflict);
        let _ = self.analyze_conflict_causality(conflict);
        for &v in &self.epoch_culprit_vars {
            if self.last_conflict_vars.len() >= MAX_CONFLICT_VARS {
                break;
            }
            if !self.last_conflict_vars.contains(&v) {
                self.last_conflict_vars.push(v);
            }
        }

        // 1. Check depth-aware Luby global restart threshold.
        let depth_mult = luby_depth_multiplier(self.max_epoch_this_run, self.compiled.epochs.len());
        let luby_threshold = luby(self.stats.restarts + 1)
            .saturating_mul(self.config.luby_unit)
            .saturating_mul(depth_mult);
        if self.bt_since_restart >= luby_threshold {
            if self
                .config
                .max_restarts
                .is_some_and(|m| self.stats.restarts >= m)
            {
                return Some(SolveStatus::Stopped);
            }
            self.search_incomplete = true;
            self.global_restart(entering_epoch, pending_alt);
            return None;
        }

        // 2. Local backtrack within current_epoch if within epoch_backtrack_budget.
        if self.epoch_bt < self.config.epoch_backtrack_budget
            && let Some(&top) = self.choice_stack.last()
            && top.epoch_idx == self.current_epoch
        {
            let frame = self.choice_stack.pop().expect("checked last");
            self.undo_to_level_rewinding(frame.level_before);
            *pending_alt = Some((frame.node, frame.alt_branch));
            return None;
        }

        // 3. Epoch failure (local budget exceeded OR all choices in current_epoch exhausted).
        if self.epoch_bt >= self.config.epoch_backtrack_budget {
            self.search_incomplete = true;
        }

        // Discard any remaining choice frames belonging to current_epoch (or later).
        while self
            .choice_stack
            .last()
            .is_some_and(|f| f.epoch_idx >= self.current_epoch)
        {
            self.choice_stack.pop();
        }

        if self.current_epoch == 0 {
            self.undo_to_level_rewinding(0);
            self.clear_epoch_culprits();
            if !self.search_incomplete {
                return Some(if self.stats.solutions_found > 0 {
                    SolveStatus::Exhausted
                } else {
                    SolveStatus::Infeasible
                });
            }
            if self
                .config
                .max_restarts
                .is_some_and(|m| self.stats.restarts >= m)
            {
                return Some(SolveStatus::Stopped);
            }
            self.global_restart(entering_epoch, pending_alt);
            return None;
        }

        // Exactness guard: if no earlier epoch has any untried choice left and search is
        // still exact, conclude immediately before CBJ can mark `search_incomplete = true`.
        if self.choice_stack.is_empty() && !self.search_incomplete {
            self.undo_to_level_rewinding(0);
            self.clear_epoch_culprits();
            return Some(if self.stats.solutions_found > 0 {
                SolveStatus::Exhausted
            } else {
                SolveStatus::Infeasible
            });
        }

        // Inter-epoch rollback for current_epoch > 0.
        self.stats.inter_epoch_rollbacks += 1;
        let fails = self.consecutive_epoch_failures[self.current_epoch].saturating_add(1);
        self.consecutive_epoch_failures[self.current_epoch] = fails;

        let most_recent_culprit = (0..self.current_epoch)
            .rev()
            .find(|&e| self.epoch_culprit_hits[e] > 0);

        let use_chronological = fails == 1
            && (self.epoch_bt < self.config.epoch_backtrack_budget
                || most_recent_culprit.is_none_or(|c| c >= self.current_epoch - 1));

        if use_chronological {
            // Case 1: Exact chronological backtrack — pop the most recent ChoiceFrame from any
            // earlier epoch (even < current_epoch - 1 if intermediate epochs had 0 decisions)
            // without setting `search_incomplete`.
            if let Some(frame) = self.choice_stack.pop() {
                self.undo_to_level_rewinding(frame.level_before);
                self.current_epoch = frame.epoch_idx;
                self.epoch_bt = 0;
                self.clear_epoch_culprits();
                *entering_epoch = false;
                *pending_alt = Some((frame.node, frame.alt_branch));
                return None;
            }
            // No earlier epoch has any untried alternative left.
            self.undo_to_level_rewinding(0);
            self.clear_epoch_culprits();
            if !self.search_incomplete {
                return Some(if self.stats.solutions_found > 0 {
                    SolveStatus::Exhausted
                } else {
                    SolveStatus::Infeasible
                });
            }
            if self
                .config
                .max_restarts
                .is_some_and(|m| self.stats.restarts >= m)
            {
                return Some(SolveStatus::Stopped);
            }
            self.global_restart(entering_epoch, pending_alt);
            return None;
        }

        // Case 2: Non-chronological Conflict-Directed Backjumping (CBJ) / multi-epoch rollback.
        // STRICT SOUNDNESS GUARD: unconditionally mark search incomplete before any jump.
        self.search_incomplete = true;

        let rank = self.epoch_cbj_tries[self.current_epoch] as usize;
        self.epoch_cbj_tries[self.current_epoch] =
            self.epoch_cbj_tries[self.current_epoch].saturating_add(1);

        self.culprits_scratch.clear();
        for e in (0..self.current_epoch).rev() {
            if self.epoch_culprit_hits[e] > 0 {
                self.culprits_scratch.push(e);
            }
        }

        let target_e = if rank < self.culprits_scratch.len() {
            // rank == 0: most recent culprit epoch; rank == 1: second most recent, etc.
            self.culprits_scratch[rank]
        } else if let Some(&oldest_culprit) = self.culprits_scratch.last() {
            // Escalate backwards from the oldest identified culprit epoch.
            let step = 1usize << (rank - self.culprits_scratch.len()).min(4);
            oldest_culprit.saturating_sub(step)
        } else {
            // No earlier culprit epoch identified: exponential fallback depth.
            let depth = (1usize << rank.saturating_add(1).min(4)).min(self.current_epoch);
            self.current_epoch - depth
        };

        let mut last_target_node: Option<PropNodeId> = None;
        while self
            .choice_stack
            .last()
            .is_some_and(|f| f.epoch_idx >= target_e)
        {
            if let Some(frame) = self.choice_stack.pop()
                && frame.epoch_idx == target_e
                && last_target_node.is_none()
            {
                last_target_node = Some(frame.node);
            }
        }
        let target_level = self.prop.state.epoch_start_level(target_e);
        debug_assert!(
            self.prop.current_level() >= target_level,
            "current_level {} < epoch_start_level({}) {}",
            self.prop.current_level(),
            target_e,
            target_level
        );
        self.undo_to_level_rewinding(target_level);

        // Surgical local diversification so target_e explores a genuinely different branch.
        let _ = self.rng.next_u64();
        self.local_noise_boost[target_e] =
            (self.local_noise_boost[target_e] + LOCAL_NOISE_STEP).min(MAX_LOCAL_NOISE_BOOST);
        for &b in &self.epoch_culprit_vars {
            if self.compiled.var_epoch[b.index()] == target_e {
                self.phase_flip[b.index()] = true;
            }
        }
        for &b in &self.last_conflict_vars {
            if self.compiled.var_epoch[b.index()] == target_e {
                self.phase_flip[b.index()] = true;
            }
        }
        if let Some(node) = last_target_node
            && node.index() < self.compiled.num_base_vars
        {
            self.phase_flip[node.index()] = true;
        }

        self.clear_epoch_culprits();
        self.current_epoch = target_e;
        self.epoch_bt = 0;
        *entering_epoch = true;
        *pending_alt = None;
        None
    }

    fn global_restart(
        &mut self,
        entering_epoch: &mut bool,
        pending_alt: &mut Option<(PropNodeId, BranchAction)>,
    ) {
        self.stats.restarts += 1;
        let keep = if self.stats.restarts.is_multiple_of(WDEG_SOFT_RESET_PERIOD) {
            WDEG_SOFT_RESET_KEEP
        } else {
            WDEG_RESTART_DECAY
        };
        self.decay_conflict_weights(keep);
        self.choice_stack.clear();
        self.undo_to_level_rewinding(0);
        self.bt_since_restart = 0;
        self.epoch_bt = 0;
        self.max_epoch_this_run = 0;
        self.consecutive_epoch_failures.fill(0);
        self.epoch_cbj_tries.fill(0);
        self.local_noise_boost.fill(0.0);
        self.phase_flip.fill(false);
        self.clear_epoch_culprits();
        let _ = self.rng.next_u64();
        self.current_epoch = 0;
        *entering_epoch = true;
        *pending_alt = None;
    }

    fn decay_conflict_weights(&mut self, keep_factor: f64) {
        for w in &mut self.constraint_weights {
            if *w > 1.0 {
                *w = 1.0 + (*w - 1.0) * keep_factor;
            }
        }
        for w in &mut self.extra_weights {
            if *w > 1.0 {
                *w = 1.0 + (*w - 1.0) * keep_factor;
            }
        }
        for w in &mut self.var_conflict_weights {
            *w *= keep_factor;
            if *w < 1e-6 {
                *w = 0.0;
            }
        }
    }

    #[inline]
    fn undo_to_level_rewinding(&mut self, target_level: usize) {
        let compiled = self.compiled;
        let first_unfixed = &mut self.first_unfixed;
        self.prop
            .undo_to_level_with(compiled, target_level, |node| {
                let idx = node.index();
                if idx < compiled.num_base_vars
                    && let Some((ep, pos)) = compiled.pos_in_epoch[idx]
                    && pos < first_unfixed[ep]
                {
                    first_unfixed[ep] = pos;
                }
            });
    }

    #[inline]
    fn next_bfs_stamp(&mut self) -> u32 {
        if self.bfs_gen == u32::MAX {
            self.bfs_seen_gen.fill(0);
            self.bfs_gen = 1;
        } else {
            self.bfs_gen += 1;
        }
        self.bfs_gen
    }

    #[inline]
    fn epoch_jitter_scale(&self, epoch: usize) -> f64 {
        if self.phase == SolverPhase::Lns {
            if let Some(jitter) = self.lns_jitter_override {
                return jitter;
            }
            let phase = (self.stats.lns_iterations.saturating_sub(1) % 4) as usize;
            return LNS_JITTER_CYCLE[phase];
        }
        if self.stats.restarts > 0 {
            let phase = ((self.stats.restarts - 1) % 4) as usize;
            (JITTER_CYCLE[phase] + 0.08 * self.local_noise_boost[epoch]).min(0.20)
        } else if self.local_noise_boost[epoch] > 0.0 {
            (0.08 * self.local_noise_boost[epoch]).min(0.15)
        } else {
            0.0
        }
    }

    /// Unified branching selection inside `epoch`:
    /// 1. Advance `first_unfixed[epoch]`; return `None` if all variables are fixed.
    /// 2. Pass 1: Demand-Constraint MRV ("DLX-like") on the tightest active closing demand
    ///    constraint, scoring its reachable free candidates with marginal objective,
    ///    demand pressure, LCV `scarcity_penalty`, and bounded noise.
    /// 3. Pass 2: Fallback `dom/wdeg` + LCV-enriched `choose_branches`.
    fn select_branch(&mut self, epoch: usize) -> Option<(PropNodeId, BranchAction, BranchAction)> {
        let vars = &self.compiled.epochs[epoch].vars;
        let mut cursor = self.first_unfixed[epoch];
        while cursor < vars.len() && self.prop.state.is_fixed(vars[cursor]) {
            cursor += 1;
        }
        self.first_unfixed[epoch] = cursor;
        if cursor >= vars.len() {
            return None;
        }

        if let Some(branch) = self.select_demand_mrv_branch(epoch) {
            return Some(branch);
        }

        let node = self.select_variable_wdeg(epoch, cursor)?;
        let (first_branch, alt_branch) = self.choose_branches(node);
        Some((node, first_branch, alt_branch))
    }

    /// Pass 1: Demand-Constraint MRV ("DLX-like") variable + value selection.
    fn select_demand_mrv_branch(
        &mut self,
        epoch: usize,
    ) -> Option<(PropNodeId, BranchAction, BranchAction)> {
        let use_all_atoms = self.phase == SolverPhase::Lns;
        let demand_constraints = self.compiled.epoch_demand_constraints(epoch);
        let next_demands = if use_all_atoms && epoch + 1 < self.compiled.epochs.len() {
            self.compiled.epoch_demand_constraints(epoch + 1)
        } else {
            &[]
        };
        if demand_constraints.is_empty() && next_demands.is_empty() {
            return None;
        }

        let jitter_scale = self.epoch_jitter_scale(epoch);
        let mut best_c: Option<ConstraintIdx> = None;
        let mut best_c_score = f64::INFINITY;

        for &c in demand_constraints.iter().chain(next_demands.iter()) {
            let cc = self.compiled.constraints[c.index()];
            if let Some(cond) = cc.cond
                && prop_lit_bounds(&self.prop.state, cond).0 != 1
            {
                continue;
            }
            if self.prop.state.max_act[c.index()] <= cc.rhs {
                continue;
            }
            let slack = cc
                .rhs
                .saturating_sub(self.prop.state.min_act[c.index()])
                .max(0);
            let w = self.constraint_weights[c.index()];
            let mut c_score = ((slack as f64) + 1.0) / (w + 1e-6);
            if jitter_scale > 0.0 {
                c_score *= 1.0 + jitter_scale * (self.rng.next_f64_unit() - 0.5);
            }
            if c_score >= best_c_score {
                continue;
            }
            if has_free_demand_candidate(self.compiled, &self.prop.state, c, epoch) {
                best_c_score = c_score;
                best_c = Some(c);
            }
        }

        let best_c = best_c?;
        let stamp = self.next_bfs_stamp();
        let mrv_candidate_noise = MRV_NOISE_SCALE * self.effective_noise_amp(0.0, 0.0);

        let model = self.model;
        let compiled = self.compiled;
        let state = &self.prop.state;
        let obj_index = self.obj_index;
        let obj_scratch = &mut self.obj_scratch;
        let rng = &mut self.rng;
        let bfs_seen_gen = &mut self.bfs_seen_gen;

        let mut best_v: Option<PropNodeId> = None;
        let mut best_v_score = f64::INFINITY;
        for_each_demand_candidate(
            compiled,
            state,
            best_c,
            epoch,
            bfs_seen_gen,
            stamp,
            |cand| {
                let score = eval_mrv_candidate_score(
                    model,
                    compiled,
                    state,
                    obj_index,
                    obj_scratch,
                    rng,
                    cand,
                    mrv_candidate_noise,
                    use_all_atoms,
                );
                if score < best_v_score {
                    best_v_score = score;
                    best_v = Some(cand);
                }
            },
        );

        let best_v = best_v?;
        let idx = best_v.index();
        let lo = self.prop.state.lb[idx];
        let hi = self.prop.state.ub[idx];
        debug_assert!(lo < hi);

        let flipped = self.phase_flip[idx];
        self.phase_flip[idx] = false;
        let prefer_hi = !flipped;

        let span = (hi as i128) - (lo as i128);
        let (first_branch, alt_branch) = if span == 1 {
            if prefer_hi {
                (BranchAction::Assign(hi), BranchAction::Assign(lo))
            } else {
                (BranchAction::Assign(lo), BranchAction::Assign(hi))
            }
        } else {
            let mid = ((lo as i128) + span / 2) as i64;
            if prefer_hi {
                (
                    BranchAction::TightenLb(mid + 1),
                    BranchAction::TightenUb(mid),
                )
            } else {
                (
                    BranchAction::TightenUb(mid),
                    BranchAction::TightenLb(mid + 1),
                )
            }
        };

        Some((best_v, first_branch, alt_branch))
    }

    /// Pass 2 fallback: MRV + `dom/wdeg` variable selection inside `epoch`.
    fn select_variable_wdeg(&mut self, epoch: usize, cursor: usize) -> Option<PropNodeId> {
        let vars = &self.compiled.epochs[epoch].vars;
        let jitter_scale = self.epoch_jitter_scale(epoch);

        let mut best_node = None;
        let mut best_score = f64::INFINITY;

        for &node in &vars[cursor..] {
            let idx = node.index();
            let lo = self.prop.state.lb[idx];
            let hi = self.prop.state.ub[idx];
            if lo == hi {
                continue;
            }
            let dom_size = ((hi as i128) - (lo as i128) + 1) as f64;
            let wdeg = self.compute_wdeg(node);
            let mut score = dom_size / (wdeg + 1e-6);
            if jitter_scale > 0.0 {
                score *= 1.0 + jitter_scale * (self.rng.next_f64_unit() - 0.5);
            }
            if score < best_score {
                best_score = score;
                best_node = Some(node);
            }
        }

        best_node
    }

    #[inline]
    fn constraint_wdeg_contribution(&self, c: ConstraintIdx, node_epoch: usize, scale: f64) -> f64 {
        let state = &self.prop.state;
        let cc = self.compiled.constraints[c.index()];
        let cond_active = match cc.cond {
            Some(cond) => {
                let (lo, hi) = prop_lit_bounds(state, cond);
                if hi == 0 {
                    return 0.0;
                }
                lo == 1
            }
            None => true,
        };
        if state.max_act[c.index()] <= cc.rhs {
            return 0.0;
        }
        let w = self.constraint_weights[c.index()];
        let slack = cc.rhs.saturating_sub(state.min_act[c.index()]);
        let has_lb_deficit = cond_active && state.lb_act[c.index()] > cc.rhs;
        let c_max_ep = self.compiled.constraint_max_epoch[c.index()];

        if c_max_ep <= node_epoch {
            scale
                * (w + if slack <= 1 {
                    2.0 * w
                } else if has_lb_deficit {
                    w
                } else {
                    0.0
                })
        } else {
            let horizon = (c_max_ep - node_epoch) as f64;
            if has_lb_deficit {
                let decay = 1.0 / (1.0 + 0.25 * horizon);
                scale * decay * (w + if slack <= 1 { 2.0 * w } else { w })
            } else if cond_active && slack <= 1 {
                scale * w
            } else {
                let excess = (w - 1.0).max(0.0);
                if excess < FUTURE_EXCESS_THRESHOLD {
                    0.0
                } else {
                    scale * (FUTURE_CONFLICT_DAMPING * excess / horizon)
                }
            }
        }
    }

    fn compute_wdeg(&self, node: PropNodeId) -> f64 {
        let mut wdeg = self.var_conflict_weights[node.index()];
        let state = &self.prop.state;
        let node_epoch = self.compiled.node_max_epoch[node.index()];

        for &(c, _) in self.compiled.node_constraints(node) {
            wdeg += self.constraint_wdeg_contribution(c, node_epoch, 1.0);
        }

        // 1-hop active extras (completing at or before `node`'s epoch) and their incident
        // active constraints (`node_fwd_extras` is sorted by `extra_max_epoch`).
        for &e in self.compiled.node_fwd_extras(node) {
            if self.compiled.extra_max_epoch(e) > node_epoch {
                break;
            }
            let z = self.compiled.extra_node(e);
            if state.is_fixed(z) {
                continue;
            }
            // For `BoolDot`, skip extras where every pair involving `node` already has
            // its partner fixed to 0 (so `node` cannot influence `z` under current bounds).
            if let PropExtraDef::BoolDot { start, len } = self.compiled.extra_defs[e.index()] {
                let mut alive = false;
                for &(a, b) in self.compiled.extra_pairs(start, len) {
                    if (a.node == node && prop_lit_bounds(state, b).1 != 0)
                        || (b.node == node && prop_lit_bounds(state, a).1 != 0)
                    {
                        alive = true;
                        break;
                    }
                }
                if !alive {
                    continue;
                }
            }
            wdeg += 0.5 * self.extra_weights[e.index()];
            for &(c, _) in self.compiled.node_constraints(z) {
                wdeg += self.constraint_wdeg_contribution(c, node_epoch, 0.5);
            }
        }

        wdeg
    }

    #[inline]
    fn effective_noise_amp(&self, demand: f64, demand_bonus: f64) -> f64 {
        let obj_scale = self.obj_index.obj_scale;
        let noise_factor = if self.phase == SolverPhase::Lns {
            let base = if let Some(noise) = self.lns_noise_override {
                noise
            } else {
                let phase = (self.stats.lns_iterations.saturating_sub(1) % 4) as usize;
                LNS_NOISE_CYCLE[phase]
            };
            let local_boost =
                self.local_noise_boost[self.current_epoch].min(LNS_MAX_LOCAL_NOISE_BOOST);
            (base + local_boost).min(LNS_MAX_NOISE_FACTOR)
        } else {
            let base_noise = if self.stats.restarts == 0 {
                self.config.initial_noise
            } else {
                let phase = ((self.stats.restarts - 1) % 4) as usize;
                let seed_base = self.config.initial_noise.max(0.02);
                (seed_base * NOISE_CYCLE_MULT[phase]).min(MAX_BASE_RESTART_NOISE)
            };
            let local_boost = self.local_noise_boost[self.current_epoch].min(MAX_LOCAL_NOISE_BOOST);
            let cap = if self.stats.solutions_found > 0 {
                MAX_ANYTIME_NOISE_FACTOR
            } else {
                MAX_SEARCH_NOISE_FACTOR
            };
            let anytime_boost = if self.stats.solutions_found > 0 {
                let sol_phase =
                    (self.stats.restarts.wrapping_add(self.stats.solutions_found) % 4) as usize;
                ANYTIME_NOISE_CYCLE[sol_phase]
            } else {
                0.0
            };
            (base_noise + local_boost + anytime_boost).min(cap)
        };
        let raw_amp = obj_scale * noise_factor;
        if demand >= 0.5 {
            raw_amp.min(0.30 * demand_bonus)
        } else {
            raw_amp
        }
    }

    /// Value / bisection ordering combining marginal objective score, inter-epoch
    /// demand pressure, LCV `scarcity_penalty`, scaled noise, and one-shot conflict phase flip.
    fn choose_branches(&mut self, node: PropNodeId) -> (BranchAction, BranchAction) {
        let idx = node.index();
        let lo = self.prop.state.lb[idx];
        let hi = self.prop.state.ub[idx];
        debug_assert!(lo < hi);

        let span = (hi as i128) - (lo as i128);
        let obj_scale = self.obj_index.obj_scale;
        let demand = demand_pressure(self.compiled, &self.prop.state, node);
        let demand_bonus = demand * (2.0 * obj_scale);
        let scarcity = scarcity_penalty(self.compiled, &self.prop.state, node);
        let raw_scarcity_cost = scarcity * (FALLBACK_SCARCITY_WEIGHT * obj_scale);
        let scarcity_cost = if demand > 0.0 {
            raw_scarcity_cost.min(FALLBACK_SCARCITY_DEMAND_CAP_RATIO * demand_bonus)
        } else {
            raw_scarcity_cost.min(FALLBACK_SCARCITY_MAX_OBJ_RATIO * obj_scale)
        };
        let noise_amp = self.effective_noise_amp(demand, demand_bonus);
        let use_all_atoms = self.phase == SolverPhase::Lns;

        let flipped = self.phase_flip[idx];
        self.phase_flip[idx] = false;

        if span == 1 {
            let (obj_lo, obj_hi) = if use_all_atoms {
                (
                    self.obj_scratch.eval_var_all_atoms(
                        self.model,
                        self.compiled,
                        &self.prop.state,
                        self.obj_index,
                        node,
                        lo,
                    ),
                    self.obj_scratch.eval_var_all_atoms(
                        self.model,
                        self.compiled,
                        &self.prop.state,
                        self.obj_index,
                        node,
                        hi,
                    ),
                )
            } else {
                (
                    self.obj_scratch.eval_var_atoms(
                        self.model,
                        self.compiled,
                        &self.prop.state,
                        self.obj_index,
                        node,
                        lo,
                    ),
                    self.obj_scratch.eval_var_atoms(
                        self.model,
                        self.compiled,
                        &self.prop.state,
                        self.obj_index,
                        node,
                        hi,
                    ),
                )
            };
            let score_lo = obj_lo + self.rng.next_f64_unit() * noise_amp;
            let score_hi =
                obj_hi - demand_bonus + scarcity_cost + self.rng.next_f64_unit() * noise_amp;

            let mut prefer_hi = score_hi < score_lo;
            if flipped {
                prefer_hi = !prefer_hi;
            }
            if prefer_hi {
                (BranchAction::Assign(hi), BranchAction::Assign(lo))
            } else {
                (BranchAction::Assign(lo), BranchAction::Assign(hi))
            }
        } else {
            // Overflow-safe integer bisection into [lo, mid] and [mid + 1, hi].
            let mid = ((lo as i128) + span / 2) as i64;
            let rep_lo = ((lo as i128) + ((mid as i128) - (lo as i128)) / 2) as i64;
            let rep_hi = ((mid as i128 + 1) + ((hi as i128) - (mid as i128 + 1)) / 2) as i64;

            let (obj_lo, obj_hi) = if use_all_atoms {
                (
                    self.obj_scratch.eval_var_all_atoms(
                        self.model,
                        self.compiled,
                        &self.prop.state,
                        self.obj_index,
                        node,
                        rep_lo,
                    ),
                    self.obj_scratch.eval_var_all_atoms(
                        self.model,
                        self.compiled,
                        &self.prop.state,
                        self.obj_index,
                        node,
                        rep_hi,
                    ),
                )
            } else {
                (
                    self.obj_scratch.eval_var_atoms(
                        self.model,
                        self.compiled,
                        &self.prop.state,
                        self.obj_index,
                        node,
                        rep_lo,
                    ),
                    self.obj_scratch.eval_var_atoms(
                        self.model,
                        self.compiled,
                        &self.prop.state,
                        self.obj_index,
                        node,
                        rep_hi,
                    ),
                )
            };
            let score_lo = obj_lo + self.rng.next_f64_unit() * noise_amp;
            let score_hi =
                obj_hi - demand_bonus + scarcity_cost + self.rng.next_f64_unit() * noise_amp;

            let mut prefer_hi = score_hi < score_lo;
            if flipped {
                prefer_hi = !prefer_hi;
            }
            if prefer_hi {
                (
                    BranchAction::TightenLb(mid + 1),
                    BranchAction::TightenUb(mid),
                )
            } else {
                (
                    BranchAction::TightenUb(mid),
                    BranchAction::TightenLb(mid + 1),
                )
            }
        }
    }

    fn bump_conflict_weights(&mut self, conflict: ConflictSource) {
        let mut need_halve = false;
        match conflict {
            ConflictSource::Constraint(c) => {
                let w = &mut self.constraint_weights[c.index()];
                *w += 1.0;
                if *w > WEIGHT_HALVE_THRESHOLD {
                    need_halve = true;
                }
            }
            ConflictSource::Extra(e) => {
                let w = &mut self.extra_weights[e.index()];
                *w += 1.0;
                if *w > WEIGHT_HALVE_THRESHOLD {
                    need_halve = true;
                }
                let z = self.compiled.extra_node(e);
                for &(c, _) in self.compiled.node_constraints(z) {
                    let cw = &mut self.constraint_weights[c.index()];
                    *cw += 0.5;
                    if *cw > WEIGHT_HALVE_THRESHOLD {
                        need_halve = true;
                    }
                }
            }
            ConflictSource::Decision(node) => {
                if node.index() < self.compiled.num_base_vars {
                    let w = &mut self.var_conflict_weights[node.index()];
                    *w += 1.0;
                    if *w > WEIGHT_HALVE_THRESHOLD {
                        need_halve = true;
                    }
                }
            }
            ConflictSource::RootInfeasible => {}
        }

        if need_halve {
            for w in &mut self.constraint_weights {
                *w = 1.0 + (*w - 1.0) * 0.5;
            }
            for w in &mut self.extra_weights {
                *w = 1.0 + (*w - 1.0) * 0.5;
            }
            for w in &mut self.var_conflict_weights {
                *w *= 0.5;
            }
        }
    }

    /// Capture up to `MAX_CONFLICT_VARS` (32) base variables touched by `conflict`
    /// using a bounded zero-allocation BFS through propagated extras.
    fn capture_conflict_vars(&mut self, conflict: ConflictSource) {
        self.last_conflict_vars.clear();
        self.bfs_queue.clear();
        let stamp = self.next_bfs_stamp();

        match conflict {
            ConflictSource::RootInfeasible => return,
            ConflictSource::Constraint(c) => {
                let cc = self.compiled.constraints[c.index()];
                if let Some(cond) = cc.cond {
                    self.push_bfs_node(cond.node, stamp);
                }
                for &(node, _) in self.compiled.constraint_terms(c) {
                    self.push_bfs_node(node, stamp);
                }
            }
            ConflictSource::Extra(e) => {
                self.push_bfs_node(self.compiled.extra_node(e), stamp);
            }
            ConflictSource::Decision(node) => {
                self.push_bfs_node(node, stamp);
            }
        }

        let mut pops = 0usize;
        while let Some(node) = self.bfs_queue.pop_front() {
            if self.last_conflict_vars.len() >= MAX_CONFLICT_VARS || pops >= MAX_CONFLICT_BFS_POPS {
                break;
            }
            pops += 1;

            if node.index() < self.compiled.num_base_vars {
                self.last_conflict_vars
                    .push(self.compiled.base_ids[node.index()]);
            } else if let Some(e) = self.compiled.node_as_extra(node) {
                match self.compiled.extra_defs[e.index()] {
                    PropExtraDef::BoolAnd { start, len } | PropExtraDef::BoolOr { start, len } => {
                        for &lit in self.compiled.extra_lits(start, len) {
                            self.push_bfs_node(lit.node, stamp);
                        }
                    }
                    PropExtraDef::BoolDot { start, len } => {
                        for &(a, b) in self.compiled.extra_pairs(start, len) {
                            self.push_bfs_node(a.node, stamp);
                            self.push_bfs_node(b.node, stamp);
                        }
                    }
                    PropExtraDef::Reify(pred) => {
                        for &(nd, _) in self.compiled.extra_lin_terms(pred.expr) {
                            self.push_bfs_node(nd, stamp);
                        }
                    }
                    PropExtraDef::MaxZero(expr) | PropExtraDef::Abs(expr) => {
                        for &(nd, _) in self.compiled.extra_lin_terms(expr) {
                            self.push_bfs_node(nd, stamp);
                        }
                    }
                    PropExtraDef::IntMin { start, len } | PropExtraDef::IntMax { start, len } => {
                        for &expr in self.compiled.extra_lin_exprs(start, len) {
                            for &(nd, _) in self.compiled.extra_lin_terms(expr) {
                                self.push_bfs_node(nd, stamp);
                            }
                        }
                    }
                }
            }
        }
    }

    #[inline]
    fn push_bfs_node(&mut self, node: PropNodeId, stamp: u32) {
        let idx = node.index();
        if self.bfs_seen_gen[idx] != stamp {
            self.bfs_seen_gen[idx] = stamp;
            self.bfs_queue.push_back(node);
        }
    }

    #[inline]
    fn clear_epoch_culprits(&mut self) {
        self.epoch_culprit_hits.fill(0);
        self.epoch_culprit_vars.clear();
    }

    #[inline]
    fn next_analysis_stamp(&mut self) -> u32 {
        if self.analysis_gen == u32::MAX {
            self.c_seen_gen.fill(0);
            self.e_seen_gen.fill(0);
            self.analysis_gen = 1;
        } else {
            self.analysis_gen += 1;
        }
        self.analysis_gen
    }

    #[inline]
    fn inspect_bound_cause(
        &mut self,
        node: PropNodeId,
        side: BoundSide,
        stamp: u32,
        latest_earlier_epoch: &mut Option<usize>,
    ) {
        let idx = node.index();
        let (lvl, reason) = match side {
            BoundSide::Lb => (
                self.prop.state.lb_level[idx],
                self.prop.state.lb_reason[idx],
            ),
            BoundSide::Ub => (
                self.prop.state.ub_level[idx],
                self.prop.state.ub_reason[idx],
            ),
        };
        if (lvl as usize) <= self.base_level {
            return;
        }
        match reason {
            ConflictSource::Decision(_) => {
                let ep = self.prop.state.level_epoch[(lvl - 1) as usize];
                if ep < self.current_epoch {
                    self.epoch_culprit_hits[ep] = self.epoch_culprit_hits[ep].saturating_add(1);
                    *latest_earlier_epoch =
                        Some(latest_earlier_epoch.map_or(ep, |prev| prev.max(ep)));
                    if idx < self.compiled.num_base_vars
                        && self.epoch_culprit_vars.len() < MAX_CONFLICT_VARS
                    {
                        let base_id = self.compiled.base_ids[idx];
                        if !self.epoch_culprit_vars.contains(&base_id) {
                            self.epoch_culprit_vars.push(base_id);
                        }
                    }
                }
            }
            ConflictSource::Constraint(c2) => {
                let c_idx = c2.index();
                if self.c_seen_gen[c_idx] != stamp
                    && self.analysis_c_queue.len() < MAX_CONFLICT_ANALYSIS_STEPS
                {
                    self.c_seen_gen[c_idx] = stamp;
                    self.analysis_c_queue.push_back(c2);
                }
            }
            ConflictSource::Extra(e2) => {
                let e_idx = e2.index();
                if self.e_seen_gen[e_idx] != stamp
                    && self.analysis_e_queue.len() < MAX_CONFLICT_ANALYSIS_STEPS
                {
                    self.e_seen_gen[e_idx] = stamp;
                    self.analysis_e_queue.push_back(e2);
                }
            }
            ConflictSource::RootInfeasible => {}
        }
    }

    /// Bounded (<= 128 pops, zero-allocation) backward causal trace from `conflict` through
    /// `BoundTrail` reasons to decision levels belonging to strictly earlier epochs
    /// (`< self.current_epoch`).
    fn analyze_conflict_causality(&mut self, conflict: ConflictSource) -> Option<usize> {
        let stamp = self.next_analysis_stamp();
        self.analysis_c_queue.clear();
        self.analysis_e_queue.clear();
        let mut latest_earlier_epoch: Option<usize> = None;

        match conflict {
            ConflictSource::RootInfeasible => return None,
            ConflictSource::Constraint(c) => {
                self.c_seen_gen[c.index()] = stamp;
                self.analysis_c_queue.push_back(c);
            }
            ConflictSource::Extra(e) => {
                self.e_seen_gen[e.index()] = stamp;
                self.analysis_e_queue.push_back(e);
            }
            ConflictSource::Decision(node) => {
                self.inspect_bound_cause(node, BoundSide::Lb, stamp, &mut latest_earlier_epoch);
                self.inspect_bound_cause(node, BoundSide::Ub, stamp, &mut latest_earlier_epoch);
            }
        }

        let mut steps = 0usize;
        while steps < MAX_CONFLICT_ANALYSIS_STEPS
            && (!self.analysis_c_queue.is_empty() || !self.analysis_e_queue.is_empty())
        {
            let pop_constraint = if self.analysis_e_queue.is_empty() {
                true
            } else if self.analysis_c_queue.is_empty() {
                false
            } else {
                (steps & 1) == 0
            };
            steps += 1;

            if pop_constraint {
                let c = self
                    .analysis_c_queue
                    .pop_front()
                    .expect("non-empty c queue");
                let cc = self.compiled.constraints[c.index()];
                if let Some(cond) = cc.cond {
                    let side = if !cond.negated {
                        BoundSide::Lb
                    } else {
                        BoundSide::Ub
                    };
                    self.inspect_bound_cause(cond.node, side, stamp, &mut latest_earlier_epoch);
                }
                for &(node, coeff) in self.compiled.constraint_terms(c) {
                    if coeff > 0 {
                        self.inspect_bound_cause(
                            node,
                            BoundSide::Lb,
                            stamp,
                            &mut latest_earlier_epoch,
                        );
                    } else if coeff < 0 {
                        self.inspect_bound_cause(
                            node,
                            BoundSide::Ub,
                            stamp,
                            &mut latest_earlier_epoch,
                        );
                    }
                }
            } else {
                let e = self
                    .analysis_e_queue
                    .pop_front()
                    .expect("non-empty e queue");
                let z = self.compiled.extra_node(e);
                self.inspect_bound_cause(z, BoundSide::Lb, stamp, &mut latest_earlier_epoch);
                self.inspect_bound_cause(z, BoundSide::Ub, stamp, &mut latest_earlier_epoch);
                match self.compiled.extra_defs[e.index()] {
                    PropExtraDef::BoolAnd { start, len } | PropExtraDef::BoolOr { start, len } => {
                        for &lit in self.compiled.extra_lits(start, len) {
                            self.inspect_bound_cause(
                                lit.node,
                                BoundSide::Lb,
                                stamp,
                                &mut latest_earlier_epoch,
                            );
                            self.inspect_bound_cause(
                                lit.node,
                                BoundSide::Ub,
                                stamp,
                                &mut latest_earlier_epoch,
                            );
                        }
                    }
                    PropExtraDef::BoolDot { start, len } => {
                        for &(a, b) in self.compiled.extra_pairs(start, len) {
                            self.inspect_bound_cause(
                                a.node,
                                BoundSide::Lb,
                                stamp,
                                &mut latest_earlier_epoch,
                            );
                            self.inspect_bound_cause(
                                a.node,
                                BoundSide::Ub,
                                stamp,
                                &mut latest_earlier_epoch,
                            );
                            self.inspect_bound_cause(
                                b.node,
                                BoundSide::Lb,
                                stamp,
                                &mut latest_earlier_epoch,
                            );
                            self.inspect_bound_cause(
                                b.node,
                                BoundSide::Ub,
                                stamp,
                                &mut latest_earlier_epoch,
                            );
                        }
                    }
                    PropExtraDef::Reify(pred) => {
                        for &(nd, _) in self.compiled.extra_lin_terms(pred.expr) {
                            self.inspect_bound_cause(
                                nd,
                                BoundSide::Lb,
                                stamp,
                                &mut latest_earlier_epoch,
                            );
                            self.inspect_bound_cause(
                                nd,
                                BoundSide::Ub,
                                stamp,
                                &mut latest_earlier_epoch,
                            );
                        }
                    }
                    PropExtraDef::MaxZero(expr) | PropExtraDef::Abs(expr) => {
                        for &(nd, _) in self.compiled.extra_lin_terms(expr) {
                            self.inspect_bound_cause(
                                nd,
                                BoundSide::Lb,
                                stamp,
                                &mut latest_earlier_epoch,
                            );
                            self.inspect_bound_cause(
                                nd,
                                BoundSide::Ub,
                                stamp,
                                &mut latest_earlier_epoch,
                            );
                        }
                    }
                    PropExtraDef::IntMin { start, len } | PropExtraDef::IntMax { start, len } => {
                        for &expr in self.compiled.extra_lin_exprs(start, len) {
                            for &(nd, _) in self.compiled.extra_lin_terms(expr) {
                                self.inspect_bound_cause(
                                    nd,
                                    BoundSide::Lb,
                                    stamp,
                                    &mut latest_earlier_epoch,
                                );
                                self.inspect_bound_cause(
                                    nd,
                                    BoundSide::Ub,
                                    stamp,
                                    &mut latest_earlier_epoch,
                                );
                            }
                        }
                    }
                }
            }
        }

        latest_earlier_epoch
    }

    #[inline]
    fn sync_stats(&mut self) {
        self.stats.propagations = self.prop.propagations;
        self.stats.elapsed_ms = self.clock.elapsed_ms();
    }

    fn build_snapshot(&mut self) -> VisualSnapshot {
        self.sync_stats();
        let num_base = self.compiled.num_base_vars;
        // When stopping during LNS, `finish()` emits a final snapshot after
        // `restore_after_lns_repair()` has already rewound `BoundTrail` to level 0.
        // Fall back to the LNS working/best solution so the minimap never flashes an
        // erased level-0 grid.
        let lns_level0_values = if self.phase == SolverPhase::Lns && self.prop.current_level() == 0
        {
            self.lns_state
                .as_ref()
                .map(|lns| lns.working_values.as_slice())
                .or_else(|| {
                    self.best_solution
                        .as_ref()
                        .map(|b| b.base_values.as_slice())
                })
        } else {
            None
        };

        let mut base_states = Vec::with_capacity(num_base);
        if let Some(vals) = lns_level0_values {
            for (i, &val) in vals.iter().enumerate().take(num_base) {
                let st = if self.root_fixed_mask[i] {
                    if val > 0 {
                        BaseVarVisualState::FixedRootPositive
                    } else {
                        BaseVarVisualState::FixedRootZero
                    }
                } else if val > 0 {
                    BaseVarVisualState::Positive
                } else {
                    BaseVarVisualState::Zero
                };
                base_states.push(st);
            }
        } else {
            for i in 0..num_base {
                let lo = self.prop.state.lb[i];
                let hi = self.prop.state.ub[i];
                let st = if lo < hi {
                    BaseVarVisualState::Unassigned
                } else if self.root_fixed_mask[i] {
                    if lo > 0 {
                        BaseVarVisualState::FixedRootPositive
                    } else {
                        BaseVarVisualState::FixedRootZero
                    }
                } else if lo > 0 {
                    BaseVarVisualState::Positive
                } else {
                    BaseVarVisualState::Zero
                };
                base_states.push(st);
            }
        }

        let num_epochs = self.compiled.epochs.len();
        let (shown_epoch, visual_week, epoch_label) = if num_epochs == 0 {
            (0, None, String::new())
        } else {
            let ep = self.current_epoch.min(num_epochs - 1);
            (
                ep,
                self.compiled.epochs[ep].visual_week,
                self.compiled.epochs[ep].label.clone(),
            )
        };

        let conflict_vars = if lns_level0_values.is_some() {
            Vec::new()
        } else {
            self.last_conflict_vars.clone()
        };

        VisualSnapshot {
            base_states,
            current_epoch: shown_epoch,
            num_epochs,
            current_visual_week: visual_week,
            current_epoch_label: epoch_label,
            conflict_vars,
            phase: self.phase,
            stats: self.stats.clone(),
            worker_id: Some(self.worker_id()),
            worker_stats: None,
        }
    }

    fn emit_snapshot<F: FnMut(IrSolverEvent)>(&mut self, on_event: &mut F) {
        let snap = self.build_snapshot();
        self.last_snapshot_ms = snap.stats.elapsed_ms;

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(port) = self.portfolio.as_ref() {
            port.relay_snapshot(snap, &self.stats);
            return;
        }

        on_event(IrSolverEvent::Snapshot(snap));
    }

    fn finish<F: FnMut(IrSolverEvent)>(
        &mut self,
        status: SolveStatus,
        on_event: &mut F,
    ) -> SolveOutcome {
        debug_assert!(
            !self.search_incomplete
                || !matches!(status, SolveStatus::Infeasible | SolveStatus::Exhausted),
            "soundness violation: returned {status:?} after incomplete search"
        );

        #[cfg(not(target_arch = "wasm32"))]
        if self.portfolio.is_some() {
            if matches!(status, SolveStatus::Infeasible | SolveStatus::Exhausted)
                && let Some(port) = self.portfolio.as_ref()
            {
                port.cancel_siblings();
            }
            let final_snap = self.build_snapshot();
            if let Some(port) = self.portfolio.as_ref() {
                port.finish_worker(&self.stats, Some(final_snap));
            }
            return SolveOutcome {
                status,
                best_solution: self.best_solution.clone(),
                stats: self.stats.clone(),
                pareto_archive: Default::default(),
            };
        }

        let final_archive = self
            .local_pareto
            .as_ref()
            .map(ParetoFront::build_curated_archive)
            .unwrap_or_default();
        if final_archive.revision != self.last_emitted_pareto_rev
            && (final_archive.solutions.len() >= 2 || self.pareto_ever_emitted)
        {
            self.last_emitted_pareto_rev = final_archive.revision;
            self.pareto_ever_emitted = true;
            on_event(IrSolverEvent::ParetoArchive(final_archive.clone()));
        }

        self.emit_snapshot(on_event);
        let outcome = SolveOutcome {
            status,
            best_solution: self.best_solution.clone(),
            stats: self.stats.clone(),
            pareto_archive: final_archive,
        };
        on_event(IrSolverEvent::Finished(outcome.clone()));
        outcome
    }
}

#[inline]
fn luby_depth_multiplier(max_epoch_this_run: usize, num_epochs: usize) -> u64 {
    if num_epochs <= 1 {
        1
    } else {
        let denom = (num_epochs - 1) as u64;
        let scaled =
            1u64 + (max_epoch_this_run as u64).saturating_mul(MAX_LUBY_DEPTH_MULT - 1) / denom;
        scaled.min(MAX_LUBY_DEPTH_MULT)
    }
}

#[inline]
fn apply_branch_action(
    prop: &mut Propagator,
    compiled: &CompiledProblem,
    node: PropNodeId,
    action: BranchAction,
) -> Result<(), ConflictSource> {
    match action {
        BranchAction::Assign(v) => prop.assign_and_propagate(compiled, node, v),
        BranchAction::TightenUb(ub) => prop.tighten_ub_and_propagate(compiled, node, ub),
        BranchAction::TightenLb(lb) => prop.tighten_lb_and_propagate(compiled, node, lb),
    }
}

#[inline]
fn prop_lit_bounds(state: &BoundTrail, lit: PropBoolLit) -> (i64, i64) {
    let idx = lit.node.index();
    let lo = state.lb[idx];
    let hi = state.ub[idx];
    if !lit.negated {
        (lo, hi)
    } else {
        (1 - hi, 1 - lo)
    }
}

#[inline]
fn is_free_base_in_epoch(
    compiled: &CompiledProblem,
    state: &BoundTrail,
    node: PropNodeId,
    epoch: usize,
) -> bool {
    let idx = node.index();
    idx < compiled.num_base_vars && compiled.var_epoch[idx] == epoch && !state.is_fixed(node)
}

fn visit_demand_candidates<R>(
    compiled: &CompiledProblem,
    state: &BoundTrail,
    c: ConstraintIdx,
    epoch: usize,
    mut on_candidate: impl FnMut(PropNodeId) -> ControlFlow<R>,
) -> ControlFlow<R> {
    for &(node, _) in compiled.constraint_terms(c) {
        let n_idx = node.index();
        if n_idx < compiled.num_base_vars {
            if compiled.var_epoch[n_idx] == epoch && !state.is_fixed(node) {
                on_candidate(node)?;
            }
        } else if compiled.node_max_epoch[n_idx] >= epoch && !state.is_fixed(node) {
            let e_idx = n_idx - compiled.num_base_vars;
            match compiled.extra_defs[e_idx] {
                PropExtraDef::BoolOr { start, len } | PropExtraDef::BoolAnd { start, len } => {
                    for &lit in compiled.extra_lits(start, len) {
                        if !lit.negated && is_free_base_in_epoch(compiled, state, lit.node, epoch) {
                            on_candidate(lit.node)?;
                        }
                    }
                }
                PropExtraDef::BoolDot { start, len } => {
                    for &(a, b) in compiled.extra_pairs(start, len) {
                        if !a.negated
                            && prop_lit_bounds(state, b).1 == 1
                            && is_free_base_in_epoch(compiled, state, a.node, epoch)
                        {
                            on_candidate(a.node)?;
                        }
                        if !b.negated
                            && prop_lit_bounds(state, a).1 == 1
                            && is_free_base_in_epoch(compiled, state, b.node, epoch)
                        {
                            on_candidate(b.node)?;
                        }
                    }
                }
                PropExtraDef::Reify(_)
                | PropExtraDef::IntMin { .. }
                | PropExtraDef::IntMax { .. }
                | PropExtraDef::MaxZero(_)
                | PropExtraDef::Abs(_) => {}
            }
        }
    }
    ControlFlow::Continue(())
}

#[inline]
fn has_free_demand_candidate(
    compiled: &CompiledProblem,
    state: &BoundTrail,
    c: ConstraintIdx,
    epoch: usize,
) -> bool {
    visit_demand_candidates(compiled, state, c, epoch, |_| ControlFlow::Break(())).is_break()
}

fn for_each_demand_candidate(
    compiled: &CompiledProblem,
    state: &BoundTrail,
    c: ConstraintIdx,
    epoch: usize,
    bfs_seen_gen: &mut [u32],
    stamp: u32,
    mut f: impl FnMut(PropNodeId),
) {
    let _ = visit_demand_candidates(compiled, state, c, epoch, |cand| {
        let idx = cand.index();
        if bfs_seen_gen[idx] != stamp {
            bfs_seen_gen[idx] = stamp;
            f(cand);
        }
        ControlFlow::<()>::Continue(())
    });
}

#[allow(clippy::too_many_arguments)]
fn eval_mrv_candidate_score<B: Hash + Eq, E: Hash + Eq, C, O>(
    model: &IrModel<B, E, C, O>,
    compiled: &CompiledProblem,
    state: &BoundTrail,
    obj_index: &ObjectiveIndex,
    obj_scratch: &mut ObjEvalScratch,
    rng: &mut Prng,
    node: PropNodeId,
    mrv_candidate_noise: f64,
    use_all_atoms: bool,
) -> f64 {
    let idx = node.index();
    let lo = state.lb[idx];
    let hi = state.ub[idx];
    debug_assert!(lo < hi);

    let span = (hi as i128) - (lo as i128);
    let (rep_lo, rep_hi) = if span == 1 {
        (lo, hi)
    } else {
        let mid = ((lo as i128) + span / 2) as i64;
        let rep_lo = ((lo as i128) + ((mid as i128) - (lo as i128)) / 2) as i64;
        let rep_hi = ((mid as i128 + 1) + ((hi as i128) - (mid as i128 + 1)) / 2) as i64;
        (rep_lo, rep_hi)
    };

    let (obj_lo, obj_hi) = if use_all_atoms {
        (
            obj_scratch.eval_var_all_atoms(model, compiled, state, obj_index, node, rep_lo),
            obj_scratch.eval_var_all_atoms(model, compiled, state, obj_index, node, rep_hi),
        )
    } else {
        (
            obj_scratch.eval_var_atoms(model, compiled, state, obj_index, node, rep_lo),
            obj_scratch.eval_var_atoms(model, compiled, state, obj_index, node, rep_hi),
        )
    };
    let delta_obj = obj_hi - obj_lo;

    let obj_scale = obj_index.obj_scale;
    let demand = demand_pressure(compiled, state, node);
    let scarcity = scarcity_penalty(compiled, state, node);
    let noise = if mrv_candidate_noise > 0.0 {
        rng.next_f64_unit() * mrv_candidate_noise
    } else {
        0.0
    };

    delta_obj - demand * (MRV_DEMAND_WEIGHT * obj_scale)
        + scarcity * (MRV_SCARCITY_WEIGHT * obj_scale)
        + noise
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luby_sequence_matches_canonical_values() {
        let expected = [
            1, 1, 2, 1, 1, 2, 4, 1, 1, 2, 1, 1, 2, 4, 8, 1, 1, 2, 1, 1, 2, 4, 1, 1, 2, 1, 1, 2, 4,
            8, 16,
        ];
        for (idx, &exp) in expected.iter().enumerate() {
            assert_eq!(luby((idx + 1) as u64), exp, "mismatch at i={}", idx + 1);
        }
        assert_eq!(luby(0), 1);
    }

    #[test]
    fn luby_handles_large_indices_without_overflow() {
        assert_eq!(luby((1u64 << 20) - 1), 1u64 << 19);
        assert_eq!(luby(1u64 << 20), 1);
        assert_eq!(luby((1u64 << 30) - 1), 1u64 << 29);
    }

    #[test]
    fn wdeg_aging_decays_weights_on_restart_and_preserves_unit_floor() {
        use collomatique_model_ir::{
            BoolLit, ConstraintExpr, ExtraDef, IrBuilder, LinPred, NodeId, VarKind,
        };

        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x0 = b.declare_base_var("x0", VarKind::Bool).unwrap();
        let x1 = b.declare_base_var("x1", VarKind::Bool).unwrap();
        let x2 = b.declare_base_var("x2", VarKind::Bool).unwrap();
        let lits = b.bool_lits([
            BoolLit::Pos(NodeId::Base(x0)),
            BoolLit::Pos(NodeId::Base(x1)),
        ]);
        let or_extra = b.define_extra("or01", ExtraDef::BoolOr(lits)).unwrap();

        let e0 = b.lin_expr(vec![(NodeId::Base(x0), 1), (NodeId::Base(x1), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e0, 1)), "c0");
        let e1 = b.lin_expr(
            vec![
                (NodeId::Base(x1), 1),
                (NodeId::Base(x2), 1),
                (NodeId::Extra(or_extra), 1),
            ],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e1, 2)), "c1");

        let model = b.build().unwrap();
        let plan = EpochPlan::single(&model);
        let config = HeuristicConfig::default();
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut engine = SearchEngine::new(&model, &compiled, &obj_index, &evaluator, &config);

        assert!(engine.constraint_weights.len() >= 2);
        assert!(!engine.extra_weights.is_empty());
        assert!(engine.var_conflict_weights.len() >= 2);

        // Regular restart (restarts == 1): geometric decay by WDEG_RESTART_DECAY (0.85).
        engine.constraint_weights[0] = 11.0;
        engine.constraint_weights[1] = 1.0;
        engine.extra_weights[0] = 5.0;
        engine.var_conflict_weights[0] = 8.0;
        engine.max_epoch_this_run = 3;

        let mut entering_epoch = false;
        let mut pending_alt = None;
        engine.global_restart(&mut entering_epoch, &mut pending_alt);

        assert_eq!(engine.stats.restarts, 1);
        assert_eq!(engine.max_epoch_this_run, 0);
        assert!((engine.constraint_weights[0] - (1.0 + 10.0 * WDEG_RESTART_DECAY)).abs() < 1e-12);
        assert!((engine.constraint_weights[1] - 1.0).abs() < 1e-12);
        assert!((engine.extra_weights[0] - (1.0 + 4.0 * WDEG_RESTART_DECAY)).abs() < 1e-12);
        assert!((engine.var_conflict_weights[0] - (8.0 * WDEG_RESTART_DECAY)).abs() < 1e-12);

        // Soft reset on restart == WDEG_SOFT_RESET_PERIOD (16): decay by WDEG_SOFT_RESET_KEEP (0.25).
        engine.stats.restarts = WDEG_SOFT_RESET_PERIOD - 1;
        engine.constraint_weights[0] = 21.0;
        engine.constraint_weights[1] = 1.0;
        engine.extra_weights[0] = 9.0;
        engine.var_conflict_weights[0] = 12.0;
        engine.var_conflict_weights[1] = 1e-7;

        engine.global_restart(&mut entering_epoch, &mut pending_alt);

        assert_eq!(engine.stats.restarts, WDEG_SOFT_RESET_PERIOD);
        assert!((engine.constraint_weights[0] - (1.0 + 20.0 * WDEG_SOFT_RESET_KEEP)).abs() < 1e-12);
        assert!((engine.constraint_weights[1] - 1.0).abs() < 1e-12);
        assert!((engine.extra_weights[0] - (1.0 + 8.0 * WDEG_SOFT_RESET_KEEP)).abs() < 1e-12);
        assert!((engine.var_conflict_weights[0] - (12.0 * WDEG_SOFT_RESET_KEEP)).abs() < 1e-12);
        assert_eq!(engine.var_conflict_weights[1], 0.0);

        // Threshold halving in bump_conflict_weights preserves the >= 1.0 floor.
        engine.constraint_weights[0] = WEIGHT_HALVE_THRESHOLD;
        engine.constraint_weights[1] = 1.0;
        engine.extra_weights[0] = 1.0;
        engine.bump_conflict_weights(ConflictSource::Constraint(ConstraintIdx::new(0)));

        assert!((engine.constraint_weights[0] - (1.0 + WEIGHT_HALVE_THRESHOLD * 0.5)).abs() < 1e-9);
        assert!((engine.constraint_weights[1] - 1.0).abs() < 1e-12);
        assert!((engine.extra_weights[0] - 1.0).abs() < 1e-12);
    }

    #[test]
    fn future_constraint_conflicts_do_not_hijack_early_epoch_wdeg() {
        use crate::types::Epoch;
        use collomatique_model_ir::{ConstraintExpr, IrBuilder, LinPred, NodeId, VarKind};

        const NUM_EPOCHS: usize = 20;
        let mut b: IrBuilder<String, &str, &str> = IrBuilder::new();
        let local_a = b.declare_base_var("local_a".into(), VarKind::Bool).unwrap();
        let local_b = b.declare_base_var("local_b".into(), VarKind::Bool).unwrap();
        let mut global_vars = Vec::with_capacity(NUM_EPOCHS);
        for ep in 0..NUM_EPOCHS {
            global_vars.push(
                b.declare_base_var(format!("g_{ep}"), VarKind::Bool)
                    .unwrap(),
            );
        }

        // Local epoch-0 demand constraint: local_a + local_b >= 1 (slack == 1, weight 1.0).
        let local_expr = b.lin_expr(
            vec![(NodeId::Base(local_a), 1), (NodeId::Base(local_b), 1)],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(local_expr, 1)), "local");

        // Global quota spanning epochs 0..19: sum g_e <= 10 (non-tight at epoch 0, slack == 10).
        let global_terms: Vec<_> = global_vars.iter().map(|&v| (NodeId::Base(v), 1)).collect();
        let global_expr = b.lin_expr(global_terms, 0);
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::leq(global_expr, 10)),
            "global",
        );

        let mut epochs = Vec::with_capacity(NUM_EPOCHS);
        epochs.push(Epoch {
            label: "E0".into(),
            vars: vec![local_a, local_b, global_vars[0]],
            visual_week: Some(0),
        });
        for (ep, &gv) in global_vars.iter().enumerate().skip(1) {
            epochs.push(Epoch {
                label: format!("E{ep}"),
                vars: vec![gv],
                visual_week: Some(ep),
            });
        }

        let model = b.build().unwrap();
        let plan = EpochPlan { epochs };
        let config = HeuristicConfig::default();
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut engine = SearchEngine::new(&model, &compiled, &obj_index, &evaluator, &config);
        engine.prop.propagate_root(&compiled).unwrap();

        let global_c = (0..compiled.num_constraints())
            .map(|i| ConstraintIdx::new(i as u32))
            .find(|c| compiled.constraint_max_epoch[c.index()] == NUM_EPOCHS - 1)
            .expect("global constraint closing at epoch 19");

        let local_node = PropNodeId::new(local_a.index() as u32);
        let global_node = PropNodeId::new(global_vars[0].index() as u32);

        // Untouched future non-tight constraint contributes 0.0 at epoch 0.
        assert_eq!(engine.compute_wdeg(global_node), 0.0);

        // Simulate 50 conflicts on the global constraint (w == 51.0, excess == 50.0).
        for _ in 0..50 {
            engine.bump_conflict_weights(ConflictSource::Constraint(global_c));
        }

        let local_wdeg = engine.compute_wdeg(local_node);
        let global_wdeg = engine.compute_wdeg(global_node);
        let expected_global = FUTURE_CONFLICT_DAMPING * 50.0 / (NUM_EPOCHS - 1) as f64;

        assert!((local_wdeg - 3.0).abs() < 1e-12);
        assert!((global_wdeg - expected_global).abs() < 1e-12);
        assert!(
            local_wdeg > global_wdeg,
            "local slack-1 constraint ({local_wdeg}) must outrank dampened future constraint ({global_wdeg})"
        );
    }

    #[test]
    fn cyclic_noise_is_bounded_and_never_overrides_critical_demand() {
        use collomatique_model_ir::{IrBuilder, NodeId, ObjectiveWeight, VarKind};

        let mut b: IrBuilder<&str, &str, &str, &str> = IrBuilder::new();
        let x0 = b.declare_base_var("x0", VarKind::Bool).unwrap();
        let x1 = b.declare_base_var("x1", VarKind::Bool).unwrap();
        let obj_e = b.lin_expr(vec![(NodeId::Base(x0), 1), (NodeId::Base(x1), 2)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(10), obj_e, "obj");

        let model = b.build().unwrap();
        let plan = EpochPlan::single(&model);
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);
        let obj_scale = obj_index.obj_scale;
        assert!(obj_scale > 0.0);

        // Zero initial_noise at restart 0 stays strictly deterministic (0.0).
        let zero_cfg = HeuristicConfig {
            initial_noise: 0.0,
            ..Default::default()
        };
        let zero_engine = SearchEngine::new(&model, &compiled, &obj_index, &evaluator, &zero_cfg);
        assert_eq!(zero_engine.effective_noise_amp(0.0, 0.0), 0.0);

        let config = HeuristicConfig::default();
        let mut engine = SearchEngine::new(&model, &compiled, &obj_index, &evaluator, &config);

        let mut cycle_amps = Vec::new();
        for r in 0..=25u64 {
            engine.stats.restarts = r;

            // Search mode (solutions_found == 0), clean local boost.
            engine.stats.solutions_found = 0;
            engine.local_noise_boost[0] = 0.0;
            let amp_clean = engine.effective_noise_amp(0.0, 0.0);
            assert!(
                amp_clean <= MAX_SEARCH_NOISE_FACTOR * obj_scale + 1e-12,
                "restart {r}: search noise {amp_clean} exceeded cap"
            );
            if r >= 1 {
                cycle_amps.push(amp_clean);
            }

            // Search mode with saturated local_noise_boost.
            engine.local_noise_boost[0] = 10.0;
            let amp_boosted = engine.effective_noise_amp(0.0, 0.0);
            assert!(
                amp_boosted <= MAX_SEARCH_NOISE_FACTOR * obj_scale + 1e-12,
                "restart {r}: boosted search noise {amp_boosted} exceeded cap"
            );

            // Anytime mode (solutions_found > 0) with saturated local_noise_boost.
            engine.stats.solutions_found = 2;
            let amp_anytime = engine.effective_noise_amp(0.0, 0.0);
            assert!(
                amp_anytime <= MAX_ANYTIME_NOISE_FACTOR * obj_scale + 1e-12,
                "restart {r}: anytime noise {amp_anytime} exceeded cap"
            );

            // Critical demand protection (slack == 1 => demand >= 0.5, slack == 0 => demand >= 1.0).
            for demand in [0.5, 1.0, 1.5] {
                let demand_bonus = demand * (2.0 * obj_scale);
                for sols in [0u64, 2u64] {
                    engine.stats.solutions_found = sols;
                    let amp = engine.effective_noise_amp(demand, demand_bonus);
                    assert!(
                        amp <= 0.30 * demand_bonus + 1e-12,
                        "restart {r}, sols {sols}, demand {demand}: noise {amp} > 30% of demand_bonus ({demand_bonus})"
                    );
                }
            }
        }

        // Verify 4-restart periodicity in search mode with zero local boost.
        for i in 0..cycle_amps.len() - 4 {
            assert!(
                (cycle_amps[i] - cycle_amps[i + 4]).abs() < 1e-12,
                "expected 4-restart cycle at index {i}: {} vs {}",
                cycle_amps[i],
                cycle_amps[i + 4]
            );
        }
    }

    #[test]
    fn depth_aware_luby_scales_with_epoch_progress() {
        assert_eq!(luby_depth_multiplier(0, 0), 1);
        assert_eq!(luby_depth_multiplier(0, 1), 1);
        assert_eq!(luby_depth_multiplier(5, 1), 1);

        assert_eq!(luby_depth_multiplier(0, 2), 1);
        assert_eq!(luby_depth_multiplier(1, 2), MAX_LUBY_DEPTH_MULT);

        let num_epochs = 24usize;
        let mut prev = luby_depth_multiplier(0, num_epochs);
        assert_eq!(prev, 1);
        for ep in 1..num_epochs {
            let cur = luby_depth_multiplier(ep, num_epochs);
            assert!(
                cur >= prev,
                "depth multiplier must be monotonically non-decreasing: ep {ep} had {cur} < {prev}"
            );
            assert!(cur <= MAX_LUBY_DEPTH_MULT);
            prev = cur;
        }
        assert_eq!(luby_depth_multiplier(18, num_epochs), 3);
        assert_eq!(
            luby_depth_multiplier(num_epochs - 1, num_epochs),
            MAX_LUBY_DEPTH_MULT
        );
        assert_eq!(
            luby_depth_multiplier(num_epochs + 10, num_epochs),
            MAX_LUBY_DEPTH_MULT
        );
    }

    #[test]
    fn demand_mrv_selects_tightest_slack_and_lowest_scarcity_candidate_and_respects_phase_flip() {
        use crate::types::Epoch;
        use collomatique_model_ir::{ConstraintExpr, IrBuilder, LinPred, NodeId, VarKind};

        let mut b: IrBuilder<String, &str, String> = IrBuilder::new();
        // Loose demand constraint in epoch 0: sum_{i=0..7} l_i >= 1 (slack = 6).
        let loose: Vec<_> = (0..7)
            .map(|i| b.declare_base_var(format!("l_{i}"), VarKind::Bool).unwrap())
            .collect();
        let e_loose = b.lin_expr(
            loose
                .iter()
                .map(|&v| (NodeId::Base(v), 1))
                .collect::<Vec<_>>(),
            0,
        );
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::geq(e_loose, 1)),
            "loose_dem".into(),
        );

        // Tight demand constraint in epoch 0: t0 + t1 >= 1 (slack = 1).
        let t0 = b.declare_base_var("t0".into(), VarKind::Bool).unwrap();
        let t1 = b.declare_base_var("t1".into(), VarKind::Bool).unwrap();
        let e_tight = b.lin_expr([(NodeId::Base(t0), 1), (NodeId::Base(t1), 1)], 0);
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::geq(e_tight, 1)),
            "tight_dem".into(),
        );

        // Make t0 scarce via a 5-epoch global quota <= 1 while t1 is unconstrained.
        let mut q_vars = vec![t0];
        for w in 1..5 {
            q_vars.push(b.declare_base_var(format!("q_{w}"), VarKind::Bool).unwrap());
        }
        let e_quota = b.lin_expr(
            q_vars
                .iter()
                .map(|&v| (NodeId::Base(v), 1))
                .collect::<Vec<_>>(),
            0,
        );
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::leq(e_quota, 1)),
            "t0_quota".into(),
        );

        let model = b.build().unwrap();
        let mut ep0_vars = loose;
        ep0_vars.push(t0);
        ep0_vars.push(t1);
        let mut epochs = vec![Epoch {
            label: "E0".into(),
            vars: ep0_vars,
            visual_week: Some(0),
        }];
        for (w, &qv) in q_vars.iter().enumerate().skip(1) {
            epochs.push(Epoch {
                label: format!("E{w}"),
                vars: vec![qv],
                visual_week: Some(w),
            });
        }

        let config = HeuristicConfig {
            initial_noise: 0.0,
            ..Default::default()
        };
        let compiled = CompiledProblem::compile(&model, &EpochPlan { epochs }).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut engine = SearchEngine::new(&model, &compiled, &obj_index, &evaluator, &config);
        engine.prop.propagate_root(&compiled).unwrap();

        let n_t1 = PropNodeId::new(t1.as_u32());
        let first = engine.select_branch(0);
        assert_eq!(
            first,
            Some((n_t1, BranchAction::Assign(1), BranchAction::Assign(0))),
            "expected MRV to pick tightest demand and lowest-scarcity candidate t1"
        );

        // One-shot phase_flip reverses the branch pair and resets the flag.
        engine.phase_flip[n_t1.index()] = true;
        let flipped = engine.select_branch(0);
        assert_eq!(
            flipped,
            Some((n_t1, BranchAction::Assign(0), BranchAction::Assign(1)))
        );
        assert!(!engine.phase_flip[n_t1.index()]);

        // Verify integer bisection (span > 1) and phase_flip under Demand-Constraint MRV.
        let mut bi: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let iv0 = bi
            .declare_base_var("iv0", VarKind::Int { min: 0, max: 10 })
            .unwrap();
        let iv1 = bi
            .declare_base_var("iv1", VarKind::Int { min: 0, max: 10 })
            .unwrap();
        let e_int = bi.lin_expr([(NodeId::Base(iv0), 1), (NodeId::Base(iv1), 1)], 0);
        bi.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_int, 5)), "int_dem");
        let int_model = bi.build().unwrap();
        let int_compiled =
            CompiledProblem::compile(&int_model, &EpochPlan::single(&int_model)).unwrap();
        let int_obj = ObjectiveIndex::build(&int_model, &int_compiled);
        let int_eval = CompiledEvaluator::from_model(&int_model);
        let mut int_engine =
            SearchEngine::new(&int_model, &int_compiled, &int_obj, &int_eval, &config);
        int_engine.prop.propagate_root(&int_compiled).unwrap();

        let (iv_node, b1, b2) = int_engine.select_branch(0).expect("int branch");
        assert_eq!(
            (b1, b2),
            (BranchAction::TightenLb(6), BranchAction::TightenUb(5))
        );
        int_engine.phase_flip[iv_node.index()] = true;
        let (iv_node2, fb1, fb2) = int_engine.select_branch(0).expect("flipped int branch");
        assert_eq!(iv_node2, iv_node);
        assert_eq!(
            (fb1, fb2),
            (BranchAction::TightenUb(5), BranchAction::TightenLb(6))
        );
        assert!(!int_engine.phase_flip[iv_node.index()]);
    }

    #[test]
    fn demand_mrv_1hop_bool_dot_collects_only_alive_positive_candidates() {
        use crate::types::Epoch;
        use collomatique_model_ir::{
            BoolLit, ConstraintExpr, IrBuilder, LinPred, NodeId, ObjectiveWeight, VarKind,
        };

        let mut b: IrBuilder<&str, &str, &str, &str> = IrBuilder::new();
        // Epoch 0 partners.
        let p_dead = b.declare_base_var("p_dead", VarKind::Bool).unwrap();
        let p_alive = b.declare_base_var("p_alive", VarKind::Bool).unwrap();
        // Epoch 1 candidate variables.
        let x_dead = b.declare_base_var("x_dead", VarKind::Bool).unwrap();
        let x_neg = b.declare_base_var("x_neg", VarKind::Bool).unwrap();
        let x_alive = b.declare_base_var("x_alive", VarKind::Bool).unwrap();

        // Give x_dead and x_neg huge negative objective so if either were wrongly collected,
        // it would strictly outscore x_alive (which has positive objective +10).
        let e_od = b.lin_expr([(NodeId::Base(x_dead), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(-1000), e_od, "prefer_dead");
        let e_on = b.lin_expr([(NodeId::Base(x_neg), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(-1000), e_on, "prefer_neg");
        let e_oa = b.lin_expr([(NodeId::Base(x_alive), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(10), e_oa, "penalize_alive");

        // BoolDot extras closing in epoch 1:
        // d0 contains a dead pair (p_dead, x_dead), a negated literal (p_alive, !x_neg),
        // and the alive positive pair (p_alive, x_alive).
        // d1 also references (p_alive, x_alive) to exercise bfs_seen_gen deduplication.
        let d0_def = b.extra_bool_dot([
            (
                BoolLit::Pos(NodeId::Base(p_dead)),
                BoolLit::Pos(NodeId::Base(x_dead)),
            ),
            (
                BoolLit::Pos(NodeId::Base(p_alive)),
                BoolLit::Neg(NodeId::Base(x_neg)),
            ),
            (
                BoolLit::Pos(NodeId::Base(p_alive)),
                BoolLit::Pos(NodeId::Base(x_alive)),
            ),
        ]);
        let d0 = b.define_extra("d0", d0_def).unwrap();
        let d1_def = b.extra_bool_dot([(
            BoolLit::Pos(NodeId::Base(p_alive)),
            BoolLit::Pos(NodeId::Base(x_alive)),
        )]);
        let d1 = b.define_extra("d1", d1_def).unwrap();

        let e_dem = b.lin_expr([(NodeId::Extra(d0), 1), (NodeId::Extra(d1), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_dem, 1)), "dot_dem");

        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "E0".into(),
                    vars: vec![p_dead, p_alive],
                    visual_week: Some(0),
                },
                Epoch {
                    label: "E1".into(),
                    vars: vec![x_dead, x_neg, x_alive],
                    visual_week: Some(1),
                },
            ],
        };
        let config = HeuristicConfig {
            initial_noise: 0.0,
            ..Default::default()
        };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut engine = SearchEngine::new(&model, &compiled, &obj_index, &evaluator, &config);
        engine.prop.propagate_root(&compiled).unwrap();

        // Fix epoch 0 partners: p_dead = 0, p_alive = 1.
        engine.prop.push_level();
        engine
            .prop
            .assign_and_propagate(&compiled, PropNodeId::new(p_dead.as_u32()), 0)
            .unwrap();
        engine
            .prop
            .assign_and_propagate(&compiled, PropNodeId::new(p_alive.as_u32()), 1)
            .unwrap();

        let chosen = engine.select_branch(1);
        assert_eq!(
            chosen,
            Some((
                PropNodeId::new(x_alive.as_u32()),
                BranchAction::Assign(1),
                BranchAction::Assign(0),
            )),
            "1-hop BoolDot MRV must skip dead-partner and negated candidates and pick x_alive"
        );
    }

    #[test]
    fn causal_analysis_traces_multi_hop_constraint_and_extra_chain_skipping_unrelated_epochs() {
        use crate::types::Epoch;
        use collomatique_model_ir::{
            BoolLit, ConstraintExpr, ExtraDef, IrBuilder, LinPred, NodeId, VarKind,
        };

        // 5 epochs:
        //   Epoch 0: decision `a = 1`
        //   Epoch 1: unrelated variable `u1 = 1`
        //   Epoch 2: unrelated variable `u2 = 0`
        //   Epoch 3: unrelated variable `u3 = 1`
        //   Epoch 4: conflict triggered through a multi-hop chain from `a`:
        //     c1: a + b <= 1           => forces b = 0 (at epoch 0)
        //     e1: BoolAnd([b, c])      => forces e1 = 0 (at epoch 0)
        //     c2: e1 + d >= 1          => forces d = 1 (at epoch 0)
        //     c3: d + f <= 1           => when epoch 4 decides f = 1, c3 conflicts!
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let va = b.declare_base_var("a", VarKind::Bool).unwrap();
        let vb = b.declare_base_var("b", VarKind::Bool).unwrap();
        let vc = b.declare_base_var("c", VarKind::Bool).unwrap();
        let vd = b.declare_base_var("d", VarKind::Bool).unwrap();
        let vu1 = b.declare_base_var("u1", VarKind::Bool).unwrap();
        let vu2 = b.declare_base_var("u2", VarKind::Bool).unwrap();
        let vu3 = b.declare_base_var("u3", VarKind::Bool).unwrap();
        let vf = b.declare_base_var("f", VarKind::Bool).unwrap();

        let e_c1 = b.lin_expr([(NodeId::Base(va), 1), (NodeId::Base(vb), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e_c1, 1)), "c1");

        let lits = b.bool_lits([
            BoolLit::Pos(NodeId::Base(vb)),
            BoolLit::Pos(NodeId::Base(vc)),
        ]);
        let e1 = b.define_extra("e1", ExtraDef::BoolAnd(lits)).unwrap();

        let e_c2 = b.lin_expr([(NodeId::Extra(e1), 1), (NodeId::Base(vd), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_c2, 1)), "c2");

        let e_c3 = b.lin_expr([(NodeId::Base(vd), 1), (NodeId::Base(vf), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e_c3, 1)), "c3");

        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "E0".into(),
                    vars: vec![va, vb, vc, vd],
                    visual_week: Some(0),
                },
                Epoch {
                    label: "E1".into(),
                    vars: vec![vu1],
                    visual_week: Some(1),
                },
                Epoch {
                    label: "E2".into(),
                    vars: vec![vu2],
                    visual_week: Some(2),
                },
                Epoch {
                    label: "E3".into(),
                    vars: vec![vu3],
                    visual_week: Some(3),
                },
                Epoch {
                    label: "E4".into(),
                    vars: vec![vf],
                    visual_week: Some(4),
                },
            ],
        };
        let config = HeuristicConfig::default();
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut engine = SearchEngine::new(&model, &compiled, &obj_index, &evaluator, &config);
        engine.prop.propagate_root(&compiled).unwrap();

        // Epoch 0: decide a = 1 (propagates b = 0 -> e1 = 0 -> d = 1 -> f = 0? Wait: c3 propagates f = 0!).
        // To trigger conflict directly in epoch 4 on c3 without propagating f=0 at epoch 0,
        // tighten f = 1 directly at epoch 4 (so Decision(f) conflicts with ub[f]=0 whose reason is c3).
        engine.prop.push_level_for_epoch(0);
        engine
            .prop
            .assign_and_propagate(&compiled, PropNodeId::new(va.as_u32()), 1)
            .unwrap();

        // Unrelated decisions in epochs 1, 2, 3.
        engine.prop.push_level_for_epoch(1);
        engine
            .prop
            .assign_and_propagate(&compiled, PropNodeId::new(vu1.as_u32()), 1)
            .unwrap();
        engine.prop.push_level_for_epoch(2);
        engine
            .prop
            .assign_and_propagate(&compiled, PropNodeId::new(vu2.as_u32()), 0)
            .unwrap();
        engine.prop.push_level_for_epoch(3);
        engine
            .prop
            .assign_and_propagate(&compiled, PropNodeId::new(vu3.as_u32()), 1)
            .unwrap();

        // Epoch 4: attempting f = 1 conflicts immediately because c3 already forced f = 0!
        engine.current_epoch = 4;
        engine.clear_epoch_culprits();
        engine.prop.push_level_for_epoch(4);
        let conflict = engine
            .prop
            .assign_and_propagate(&compiled, PropNodeId::new(vf.as_u32()), 1)
            .expect_err("f = 1 must conflict with propagated f = 0");

        let latest = engine.analyze_conflict_causality(conflict);
        assert_eq!(
            latest,
            Some(0),
            "multi-hop causal trace (f <- c3 <- d <- c2 <- e1 <- b <- c1 <- a) must pinpoint epoch 0"
        );
        assert!(engine.epoch_culprit_hits[0] > 0);
        assert_eq!(engine.epoch_culprit_hits[1], 0);
        assert_eq!(engine.epoch_culprit_hits[2], 0);
        assert_eq!(engine.epoch_culprit_hits[3], 0);
        assert!(
            engine.epoch_culprit_vars.contains(&va),
            "culprit vars must contain root cause variable `a`, got {:?}",
            engine.epoch_culprit_vars
        );
        assert!(!engine.epoch_culprit_vars.contains(&vu1));
        assert!(!engine.epoch_culprit_vars.contains(&vu2));
        assert!(!engine.epoch_culprit_vars.contains(&vu3));
    }

    #[test]
    fn lns_repair_restores_bound_trail_bit_exact_to_level_zero() {
        use crate::types::Epoch;
        use collomatique_model_ir::{
            BoolLit, ConstraintExpr, ExtraDef, IrBuilder, LinPred, NodeId, ObjectiveWeight, VarKind,
        };

        fn propagate_root_and_mark_fixed<B, E, C, O>(
            engine: &mut SearchEngine<'_, B, E, C, O>,
            compiled: &CompiledProblem,
        ) where
            B: Hash + Eq,
            E: Hash + Eq,
        {
            engine.prop.propagate_root(compiled).unwrap();
            for i in 0..compiled.num_base_vars {
                engine.root_fixed_mask[i] = engine.prop.state.lb[i] == engine.prop.state.ub[i];
            }
        }

        #[derive(Debug, PartialEq, Eq)]
        struct TrailSnapshot {
            lb: Vec<i64>,
            ub: Vec<i64>,
            lb_level: Vec<u32>,
            ub_level: Vec<u32>,
            lb_reason: Vec<ConflictSource>,
            ub_reason: Vec<ConflictSource>,
            min_act: Vec<i128>,
            max_act: Vec<i128>,
            lb_act: Vec<i128>,
        }

        fn capture_snapshot<B, E, C, O>(engine: &SearchEngine<'_, B, E, C, O>) -> TrailSnapshot
        where
            B: Hash + Eq,
            E: Hash + Eq,
        {
            TrailSnapshot {
                lb: engine.prop.state.lb.clone(),
                ub: engine.prop.state.ub.clone(),
                lb_level: engine.prop.state.lb_level.clone(),
                ub_level: engine.prop.state.ub_level.clone(),
                lb_reason: engine.prop.state.lb_reason.clone(),
                ub_reason: engine.prop.state.ub_reason.clone(),
                min_act: engine.prop.state.min_act.clone(),
                max_act: engine.prop.state.max_act.clone(),
                lb_act: engine.prop.state.lb_act.clone(),
            }
        }

        fn assert_restored_bit_exact<B, E, C, O>(
            engine: &SearchEngine<'_, B, E, C, O>,
            expected: &TrailSnapshot,
            context: &str,
        ) where
            B: Hash + Eq,
            E: Hash + Eq,
        {
            assert_eq!(engine.prop.current_level(), 0, "{context}: current_level");
            assert!(
                engine.prop.state.trail.is_empty(),
                "{context}: trail non-empty"
            );
            assert!(
                engine.prop.state.level_marks.is_empty(),
                "{context}: level_marks non-empty"
            );
            assert!(
                engine.prop.state.level_epoch.is_empty(),
                "{context}: level_epoch non-empty"
            );
            assert!(engine.prop.queues_empty(), "{context}: queues not empty");
            assert_eq!(engine.base_level, 0, "{context}: base_level != 0");
            assert!(
                engine.lns_noise_override.is_none(),
                "{context}: lns_noise_override leaked"
            );
            assert!(
                engine.lns_jitter_override.is_none(),
                "{context}: lns_jitter_override leaked"
            );
            assert!(
                engine.choice_stack.is_empty(),
                "{context}: choice_stack non-empty"
            );
            assert!(
                engine.prop.state.epoch_level_start.iter().all(|&l| l == 0),
                "{context}: epoch_level_start not all zero: {:?}",
                engine.prop.state.epoch_level_start
            );
            assert_eq!(engine.prop.state.lb, expected.lb, "{context}: lb");
            assert_eq!(engine.prop.state.ub, expected.ub, "{context}: ub");
            assert_eq!(
                engine.prop.state.lb_level, expected.lb_level,
                "{context}: lb_level"
            );
            assert_eq!(
                engine.prop.state.ub_level, expected.ub_level,
                "{context}: ub_level"
            );
            assert_eq!(
                engine.prop.state.lb_reason, expected.lb_reason,
                "{context}: lb_reason"
            );
            assert_eq!(
                engine.prop.state.ub_reason, expected.ub_reason,
                "{context}: ub_reason"
            );
            assert_eq!(
                engine.prop.state.min_act, expected.min_act,
                "{context}: min_act"
            );
            assert_eq!(
                engine.prop.state.max_act, expected.max_act,
                "{context}: max_act"
            );
            assert_eq!(
                engine.prop.state.lb_act, expected.lb_act,
                "{context}: lb_act"
            );
        }

        // Model A: 3 epochs of 3x3 exact matching + 1 root-fixed var + cross-epoch BoolAnd
        // penalty, exercising ImprovedBest, NoImprovement, callback Stopped, max_nodes Stopped,
        // and multi-iteration run_lns_round.
        const G: usize = 3;
        const S: usize = 3;
        const W: usize = 3;

        let mut b: IrBuilder<String, String, String, String> = IrBuilder::new();
        let rf = b
            .declare_base_var("root_fixed".into(), VarKind::Bool)
            .unwrap();
        let e_rf = b.lin_expr([(NodeId::Base(rf), 1)], 0);
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::eq(e_rf, 1)),
            "fix_rf".into(),
        );

        let mut x = vec![vec![vec![None; W]; S]; G];
        let mut epoch_vars = vec![Vec::new(); W];
        epoch_vars[0].push(rf);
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

        // Exact matching per week: each group gets 1 slot, each slot gets <= 1 group.
        for w in 0..W {
            for g in 0..G {
                let terms: Vec<_> = (0..S).map(|s| (NodeId::Base(xv(g, s, w)), 1)).collect();
                let e = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::eq(e, 1)),
                    format!("dem_{g}_{w}"),
                );
            }
            for s in 0..S {
                let terms: Vec<_> = (0..G).map(|g| (NodeId::Base(xv(g, s, w)), 1)).collect();
                let e = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::leq(e, 1)),
                    format!("cap_{s}_{w}"),
                );
            }
        }

        // Objective: prefer diagonal s == g in every week (cost 0 on diagonal, +10 off-diagonal),
        // plus a cross-epoch BoolAnd repeat penalty (+30) between consecutive weeks on same (g, s).
        for w in 0..W {
            for g in 0..G {
                for s in 0..S {
                    if s != g {
                        let e = b.lin_expr([(NodeId::Base(xv(g, s, w)), 1)], 0);
                        b.add_objective_tagged(
                            ObjectiveWeight::integer(10),
                            e,
                            format!("offdiag_{g}_{s}_{w}"),
                        );
                    }
                }
            }
        }
        for w in 0..(W - 1) {
            for g in 0..G {
                for s in 0..S {
                    let lits = b.bool_lits([
                        BoolLit::Pos(NodeId::Base(xv(g, s, w))),
                        BoolLit::Pos(NodeId::Base(xv(g, s, w + 1))),
                    ]);
                    let ex = b
                        .define_extra(format!("rep_{g}_{s}_{w}"), ExtraDef::BoolAnd(lits))
                        .unwrap();
                    let e = b.lin_expr([(NodeId::Extra(ex), 1)], 0);
                    b.add_objective_tagged(
                        ObjectiveWeight::integer(30),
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
                    label: format!("E{w}"),
                    vars,
                    visual_week: Some(w),
                })
                .collect(),
        };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut eval_scratch = evaluator.new_scratch();

        // Build a suboptimal feasible incumbent: shifted permutation s = (g + 1) % 3 in all weeks
        // (off-diagonal in every week AND consecutive repeats in every adjacent pair -> high cost).
        let mut subopt_vals = vec![0i64; compiled.num_base_vars];
        subopt_vals[rf.index()] = 1;
        for w in 0..W {
            for g in 0..G {
                subopt_vals[xv(g, (g + 1) % S, w).index()] = 1;
            }
        }
        assert!(
            evaluator
                .is_feasible(&subopt_vals, &mut eval_scratch)
                .unwrap()
        );
        let subopt_obj = evaluator
            .eval_objective(&subopt_vals, &mut eval_scratch)
            .unwrap();

        // Build a locally optimal epoch-0 assignment when epochs 1 & 2 are pinned to shifted (g+1)%3:
        // epoch 0 diagonal s == g has offdiag=0 and rep(w=0,1)=0 (globally minimum cost on E0 = 0!).
        let mut e0_opt_vals = subopt_vals.clone();
        for g in 0..G {
            for s in 0..S {
                e0_opt_vals[xv(g, s, 0).index()] = i64::from(s == g);
            }
        }
        assert!(
            evaluator
                .is_feasible(&e0_opt_vals, &mut eval_scratch)
                .unwrap()
        );
        let e0_opt_obj = evaluator
            .eval_objective(&e0_opt_vals, &mut eval_scratch)
            .unwrap();
        assert!(e0_opt_obj < subopt_obj);

        let base_cfg = HeuristicConfig {
            seed: 0xABCD_1234,
            initial_noise: 0.0,
            snapshot_interval_ms: 0,
            ..Default::default()
        };
        let mut engine = SearchEngine::new(&model, &compiled, &obj_index, &evaluator, &base_cfg);
        propagate_root_and_mark_fixed(&mut engine, &compiled);
        assert!(engine.root_fixed_mask[rf.index()]);
        assert_eq!(engine.root_fixed_mask.iter().filter(|&&f| f).count(), 1);
        let root_snap = capture_snapshot(&engine);
        assert_restored_bit_exact(&engine, &root_snap, "post-propagate_root");

        // --- Outcome 1: ImprovedBest ---
        engine.phase = SolverPhase::Lns;
        engine.best_solution = Some(IncumbentSolution {
            base_values: subopt_vals.clone(),
            objective: subopt_obj,
            stats: engine.stats.clone(),
            source: IncumbentSource::HeuristicWorker(0),
        });
        engine.stats.best_objective = Some(subopt_obj);
        let mut lns = LnsState::new(
            &compiled,
            &obj_index,
            &engine.root_fixed_mask,
            &subopt_vals,
            subopt_obj,
        );
        lns.free_mask.fill(false);
        for &node in &compiled.epochs[0].vars {
            if !engine.root_fixed_mask[node.index()] {
                lns.free_mask[node.index()] = true;
            }
        }
        engine.stats.lns_iterations += 1;
        let out_improved = engine
            .run_single_lns_repair(
                &mut lns,
                LnsRepairParams::local(&base_cfg),
                &CancelToken::new(),
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(out_improved, RepairOutcome::ImprovedBest);
        assert_restored_bit_exact(&engine, &root_snap, "after ImprovedBest");

        // --- Outcome 2a: NoImprovement (0-DOF forced by pinning) ---
        lns.free_mask.fill(false);
        lns.free_mask[xv(0, 0, 0).index()] = true;
        engine.stats.lns_iterations += 1;
        let out_forced = engine
            .run_single_lns_repair(
                &mut lns,
                LnsRepairParams::local(&base_cfg),
                &CancelToken::new(),
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(
            out_forced,
            RepairOutcome::NoImprovement {
                locally_exhausted: true
            }
        );
        assert_restored_bit_exact(&engine, &root_snap, "after NoImprovement (0-DOF)");

        // --- Outcome 2b: NoImprovement (DFS explores non-trivial already-optimal epoch) ---
        // Working & best are `e0_opt_vals`; freeing only epoch 0 has unique optimum == working_values
        // (cost 0 on E0 vs >= 20 for any other matching in E0).
        lns.reseed(&e0_opt_vals, e0_opt_obj);
        engine.best_solution = Some(IncumbentSolution {
            base_values: e0_opt_vals.clone(),
            objective: e0_opt_obj,
            stats: engine.stats.clone(),
            source: IncumbentSource::HeuristicWorker(0),
        });
        engine.stats.best_objective = Some(e0_opt_obj);
        lns.free_mask.fill(false);
        for &node in &compiled.epochs[0].vars {
            if !engine.root_fixed_mask[node.index()] {
                lns.free_mask[node.index()] = true;
            }
        }
        let nodes_before_no_impr = engine.stats.nodes;
        engine.stats.lns_iterations += 1;
        let out_no_impr = engine
            .run_single_lns_repair(
                &mut lns,
                LnsRepairParams::local(&base_cfg),
                &CancelToken::new(),
                &mut |_| {},
            )
            .unwrap();
        assert!(
            matches!(out_no_impr, RepairOutcome::NoImprovement { .. }),
            "expected NoImprovement on unique optimal E0, got {out_no_impr:?}"
        );
        assert!(engine.stats.nodes > nodes_before_no_impr);
        assert_restored_bit_exact(&engine, &root_snap, "after NoImprovement (DFS)");

        // --- Outcome 3a: Stopped via callback CancelToken mid-repair ---
        lns.reseed(&subopt_vals, subopt_obj);
        engine.best_solution = Some(IncumbentSolution {
            base_values: subopt_vals.clone(),
            objective: subopt_obj,
            stats: engine.stats.clone(),
            source: IncumbentSource::HeuristicWorker(0),
        });
        engine.stats.best_objective = Some(subopt_obj);
        lns.free_mask.fill(false);
        for ep in 0..2 {
            for &node in &compiled.epochs[ep].vars {
                if !engine.root_fixed_mask[node.index()] {
                    lns.free_mask[node.index()] = true;
                }
            }
        }
        let cancel_cb_tok = CancelToken::new();
        let cancel_cb = cancel_cb_tok.clone();
        engine.stats.lns_iterations += 1;
        let out_cancel = engine
            .run_single_lns_repair(
                &mut lns,
                LnsRepairParams::local(&base_cfg),
                &cancel_cb_tok,
                &mut |ev| {
                    if matches!(ev, IrSolverEvent::Incumbent(_) | IrSolverEvent::Snapshot(_)) {
                        cancel_cb.cancel();
                    }
                },
            )
            .unwrap();
        assert_eq!(out_cancel, RepairOutcome::Stopped);
        assert!(cancel_cb_tok.is_cancelled());
        assert_restored_bit_exact(&engine, &root_snap, "after Stopped (callback CancelToken)");

        // --- Outcome 3b: Stopped mid-branching via max_nodes: Some(2) ---
        let max_nodes_cfg = HeuristicConfig {
            seed: 0xABCD_1234,
            initial_noise: 0.0,
            max_nodes: Some(2),
            ..Default::default()
        };
        let mut engine_mn =
            SearchEngine::new(&model, &compiled, &obj_index, &evaluator, &max_nodes_cfg);
        propagate_root_and_mark_fixed(&mut engine_mn, &compiled);
        assert!(engine_mn.root_fixed_mask[rf.index()]);
        let root_snap_mn = capture_snapshot(&engine_mn);
        engine_mn.phase = SolverPhase::Lns;
        engine_mn.best_solution = Some(IncumbentSolution {
            base_values: subopt_vals.clone(),
            objective: subopt_obj,
            stats: engine_mn.stats.clone(),
            source: IncumbentSource::HeuristicWorker(0),
        });
        engine_mn.stats.best_objective = Some(subopt_obj);
        let mut lns_mn = LnsState::new(
            &compiled,
            &obj_index,
            &engine_mn.root_fixed_mask,
            &subopt_vals,
            subopt_obj,
        );
        lns_mn.free_mask.fill(true);
        for (i, &rf_flag) in engine_mn.root_fixed_mask.iter().enumerate() {
            if rf_flag {
                lns_mn.free_mask[i] = false;
            }
        }
        engine_mn.stats.lns_iterations += 1;
        let out_max_nodes = engine_mn
            .run_single_lns_repair(
                &mut lns_mn,
                LnsRepairParams::local(&max_nodes_cfg),
                &CancelToken::new(),
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(out_max_nodes, RepairOutcome::Stopped);
        assert_eq!(engine_mn.stats.nodes, 2);
        assert_restored_bit_exact(&engine_mn, &root_snap_mn, "after Stopped (max_nodes=2)");

        // --- Outcome 4: BudgetExhausted via lns_repair_backtrack_budget: 1 ---
        // Trap model:
        //   E0: trap in {0, 1}, objective -100 * trap (greedy picks trap = 1 first).
        //   E1: p0, p1, p2 in {0, 1} with p0+p1 >= 1, p1+p2 >= 1, p0+p2 >= 1,
        //       and `trap => p0 + p1 + p2 <= 1`.
        // Root propagation leaves all 4 variables unfixed. Deciding trap=1 then p0=1 forces
        // p1=0, p2=0 -> conflicts on p1+p2 >= 1 -> hits repair_bt == 1 == bt_budget before
        // any solution is found -> deterministic RepairOutcome::BudgetExhausted!
        let mut bt: IrBuilder<&str, &str, &str, &str> = IrBuilder::new();
        let trap = bt.declare_base_var("trap", VarKind::Bool).unwrap();
        let p0 = bt.declare_base_var("p0", VarKind::Bool).unwrap();
        let p1 = bt.declare_base_var("p1", VarKind::Bool).unwrap();
        let p2 = bt.declare_base_var("p2", VarKind::Bool).unwrap();

        let e_obj = bt.lin_expr([(NodeId::Base(trap), 1)], 0);
        bt.add_objective_tagged(ObjectiveWeight::integer(-100), e_obj, "prefer_trap_1");

        let e01 = bt.lin_expr([(NodeId::Base(p0), 1), (NodeId::Base(p1), 1)], 0);
        let e12 = bt.lin_expr([(NodeId::Base(p1), 1), (NodeId::Base(p2), 1)], 0);
        let e02 = bt.lin_expr([(NodeId::Base(p0), 1), (NodeId::Base(p2), 1)], 0);
        bt.add_constraint(ConstraintExpr::Linear(LinPred::geq(e01, 1)), "c01");
        bt.add_constraint(ConstraintExpr::Linear(LinPred::geq(e12, 1)), "c12");
        bt.add_constraint(ConstraintExpr::Linear(LinPred::geq(e02, 1)), "c02");

        let e012 = bt.lin_expr(
            [
                (NodeId::Base(p0), 1),
                (NodeId::Base(p1), 1),
                (NodeId::Base(p2), 1),
            ],
            0,
        );
        bt.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(NodeId::Base(trap)),
                target: LinPred::leq(e012, 1),
            },
            "trap_cap",
        );

        let bt_model = bt.build().unwrap();
        let bt_plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "TrapE0".into(),
                    vars: vec![trap],
                    visual_week: Some(0),
                },
                Epoch {
                    label: "TrapE1".into(),
                    vars: vec![p0, p1, p2],
                    visual_week: Some(1),
                },
            ],
        };
        let bt_compiled = CompiledProblem::compile(&bt_model, &bt_plan).unwrap();
        let bt_obj_index = ObjectiveIndex::build(&bt_model, &bt_compiled);
        let bt_eval = CompiledEvaluator::from_model(&bt_model);
        let mut bt_scratch = bt_eval.new_scratch();
        let bt_init_vals = vec![0, 1, 1, 0];
        assert!(bt_eval.is_feasible(&bt_init_vals, &mut bt_scratch).unwrap());
        let bt_init_obj = bt_eval
            .eval_objective(&bt_init_vals, &mut bt_scratch)
            .unwrap();

        let bt_cfg = HeuristicConfig {
            seed: 0x5555,
            initial_noise: 0.0,
            lns_repair_backtrack_budget: 1,
            ..Default::default()
        };
        let mut bt_engine =
            SearchEngine::new(&bt_model, &bt_compiled, &bt_obj_index, &bt_eval, &bt_cfg);
        propagate_root_and_mark_fixed(&mut bt_engine, &bt_compiled);
        assert!(bt_engine.root_fixed_mask.iter().all(|&f| !f));
        let bt_root_snap = capture_snapshot(&bt_engine);
        bt_engine.phase = SolverPhase::Lns;
        bt_engine.best_solution = Some(IncumbentSolution {
            base_values: bt_init_vals.clone(),
            objective: bt_init_obj,
            stats: bt_engine.stats.clone(),
            source: IncumbentSource::HeuristicWorker(0),
        });
        bt_engine.stats.best_objective = Some(bt_init_obj);
        let mut bt_lns = LnsState::new(
            &bt_compiled,
            &bt_obj_index,
            &bt_engine.root_fixed_mask,
            &bt_init_vals,
            bt_init_obj,
        );
        bt_lns.free_mask.fill(true);
        bt_engine.stats.lns_iterations += 1;
        let out_budget = bt_engine
            .run_single_lns_repair(
                &mut bt_lns,
                LnsRepairParams::local(&bt_cfg),
                &CancelToken::new(),
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(out_budget, RepairOutcome::BudgetExhausted);
        assert_restored_bit_exact(&bt_engine, &bt_root_snap, "after BudgetExhausted");

        // --- Multi-iteration `run_lns_round` check on Model A ---
        let round_cfg = HeuristicConfig {
            seed: 0xDEAD_BEEF,
            max_restarts: Some(1),
            snapshot_interval_ms: 0,
            ..Default::default()
        };
        let mut round_engine =
            SearchEngine::new(&model, &compiled, &obj_index, &evaluator, &round_cfg);
        propagate_root_and_mark_fixed(&mut round_engine, &compiled);
        assert!(round_engine.root_fixed_mask[rf.index()]);
        let round_root_snap = capture_snapshot(&round_engine);
        round_engine.search_incomplete = true;
        round_engine.best_solution = Some(IncumbentSolution {
            base_values: subopt_vals.clone(),
            objective: subopt_obj,
            stats: round_engine.stats.clone(),
            source: IncumbentSource::HeuristicWorker(0),
        });
        round_engine.stats.best_objective = Some(subopt_obj);
        round_engine.enter_or_reseed_lns(&subopt_vals, subopt_obj);
        let round_res = round_engine
            .run_lns_round(&CancelToken::new(), &mut |_| {})
            .unwrap();
        assert!(
            round_res.is_none(),
            "expected bounded LNS round to finish cleanly"
        );
        assert!(
            round_engine.stats.lns_iterations >= 10,
            "expected multi-iteration LNS round, got {} iters",
            round_engine.stats.lns_iterations
        );
        assert!(
            round_engine.stats.lns_improvements >= 1,
            "expected LNS round to improve suboptimal incumbent"
        );
        assert_restored_bit_exact(&round_engine, &round_root_snap, "after run_lns_round");
    }

    #[test]
    fn large_ruin_repair_pins_ruin_base_accepts_basin_jump_and_preserves_working_on_failure() {
        use crate::types::Epoch;
        use collomatique_model_ir::{
            BoolLit, ConstraintExpr, IrBuilder, LinPred, NodeId, ObjectiveWeight, VarKind,
        };

        // Part A: 3 independent binary epochs (x0, x1, x2) with objective +10*x0 + 20*x1 + 30*x2.
        // Optimal solution is [0, 0, 0] (obj = 0).
        let mut b: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
        let vars: Vec<_> = (0..3)
            .map(|i| b.declare_base_var(i, VarKind::Bool).unwrap())
            .collect();
        for (i, &v) in vars.iter().enumerate() {
            let e = b.lin_expr([(NodeId::Base(v), 1)], 0);
            b.add_objective_tagged(ObjectiveWeight::integer(((i + 1) * 10) as i64), e, "pen");
        }
        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: (0..3)
                .map(|ep| Epoch {
                    label: format!("E{ep}"),
                    vars: vec![vars[ep]],
                    visual_week: Some(ep),
                })
                .collect(),
        };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);

        let cfg = HeuristicConfig {
            seed: 0x4D01_A001,
            initial_noise: 0.0,
            ..Default::default()
        };
        let mut engine = SearchEngine::new(&model, &compiled, &obj_index, &evaluator, &cfg);
        engine.prop.propagate_root(&compiled).unwrap();
        engine.phase = SolverPhase::Lns;

        // Global best = [0, 0, 0] (obj = 0), working = [0, 0, 1] (obj = 30),
        // ruin_base = [0, 1, 0] (obj = 20).
        let best_vals = vec![0, 0, 0];
        let working_vals = vec![0, 0, 1];
        let ruin_base_vals = vec![0, 1, 0];
        engine.best_solution = Some(IncumbentSolution {
            base_values: best_vals.clone(),
            objective: 0.0,
            stats: engine.stats.clone(),
            source: IncumbentSource::HeuristicWorker(0),
        });
        engine.stats.best_objective = Some(0.0);

        let mut lns = LnsState::new(
            &compiled,
            &obj_index,
            &engine.root_fixed_mask,
            &working_vals,
            30.0,
        );
        lns.elite_pool
            .try_insert(&best_vals, 0.0, &engine.root_fixed_mask);
        lns.ruin_base_values.copy_from_slice(&ruin_base_vals);
        lns.hotspots_dirty = false;

        // Free ONLY epoch 0 (x0): pinned epochs (1, 2) must come from `ruin_base_values` = [?, 1, 0],
        // NOT `working_values` = [?, 0, 1]! Only distinct feasible solution from ruin_base is [1, 1, 0]
        // (obj = 30, worse than best = 0), which Large Ruin must accept as `AcceptedBasinJump`.
        lns.free_mask = vec![true, false, false];
        engine.stats.lns_iterations += 1;
        let out_jump = engine
            .run_single_lns_repair(
                &mut lns,
                LnsRepairParams::large_ruin(&cfg),
                &CancelToken::new(),
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(out_jump, RepairOutcome::AcceptedBasinJump);
        assert_eq!(
            lns.working_values,
            vec![1, 1, 0],
            "Large Ruin must pin from ruin_base_values and jump working_values to distinct candidate"
        );
        assert!((lns.working_objective - 30.0).abs() < 1e-9);
        assert!(lns.hotspots_dirty);
        assert!(engine.lns_noise_override.is_none());
        assert!(engine.lns_jitter_override.is_none());
        assert_eq!(engine.prop.current_level(), 0);
        assert!(engine.prop.state.trail.is_empty());

        // Part B: NoImprovement (0-DOF Large Ruin) must NEVER clobber working_values.
        let saved_working = lns.working_values.clone();
        let saved_working_obj = lns.working_objective;
        lns.ruin_base_values.copy_from_slice(&best_vals);
        lns.free_mask.fill(false); // nothing freed -> 0 active epochs -> NoImprovement
        engine.stats.lns_iterations += 1;
        let out_no_impr = engine
            .run_single_lns_repair(
                &mut lns,
                LnsRepairParams::large_ruin(&cfg),
                &CancelToken::new(),
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(
            out_no_impr,
            RepairOutcome::NoImprovement {
                locally_exhausted: true
            }
        );
        assert_eq!(lns.working_values, saved_working);
        assert!((lns.working_objective - saved_working_obj).abs() < 1e-9);
        assert!(engine.lns_noise_override.is_none());
        assert!(engine.lns_jitter_override.is_none());

        // Part C: BudgetExhausted during Large Ruin must NEVER clobber working_values.
        let mut bt: IrBuilder<&str, &str, &str, &str> = IrBuilder::new();
        let trap = bt.declare_base_var("trap", VarKind::Bool).unwrap();
        let p0 = bt.declare_base_var("p0", VarKind::Bool).unwrap();
        let p1 = bt.declare_base_var("p1", VarKind::Bool).unwrap();
        let p2 = bt.declare_base_var("p2", VarKind::Bool).unwrap();
        let e_obj = bt.lin_expr([(NodeId::Base(trap), 1)], 0);
        bt.add_objective_tagged(ObjectiveWeight::integer(-1000), e_obj, "prefer_trap");
        let e01 = bt.lin_expr([(NodeId::Base(p0), 1), (NodeId::Base(p1), 1)], 0);
        let e12 = bt.lin_expr([(NodeId::Base(p1), 1), (NodeId::Base(p2), 1)], 0);
        let e02 = bt.lin_expr([(NodeId::Base(p0), 1), (NodeId::Base(p2), 1)], 0);
        bt.add_constraint(ConstraintExpr::Linear(LinPred::geq(e01, 1)), "c01");
        bt.add_constraint(ConstraintExpr::Linear(LinPred::geq(e12, 1)), "c12");
        bt.add_constraint(ConstraintExpr::Linear(LinPred::geq(e02, 1)), "c02");
        let e012 = bt.lin_expr(
            [
                (NodeId::Base(p0), 1),
                (NodeId::Base(p1), 1),
                (NodeId::Base(p2), 1),
            ],
            0,
        );
        bt.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(NodeId::Base(trap)),
                target: LinPred::leq(e012, 1),
            },
            "trap_cap",
        );
        let bt_model = bt.build().unwrap();
        let bt_plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "T0".into(),
                    vars: vec![trap],
                    visual_week: Some(0),
                },
                Epoch {
                    label: "T1".into(),
                    vars: vec![p0, p1, p2],
                    visual_week: Some(1),
                },
            ],
        };
        let bt_compiled = CompiledProblem::compile(&bt_model, &bt_plan).unwrap();
        let bt_obj_index = ObjectiveIndex::build(&bt_model, &bt_compiled);
        let bt_eval = CompiledEvaluator::from_model(&bt_model);
        let bt_cfg = HeuristicConfig {
            seed: 0x4D01_B002,
            initial_noise: 0.0,
            ..Default::default()
        };
        let mut bt_engine =
            SearchEngine::new(&bt_model, &bt_compiled, &bt_obj_index, &bt_eval, &bt_cfg);
        bt_engine.prop.propagate_root(&bt_compiled).unwrap();
        bt_engine.phase = SolverPhase::Lns;
        let bt_work = vec![0, 1, 1, 0];
        bt_engine.best_solution = Some(IncumbentSolution {
            base_values: bt_work.clone(),
            objective: 0.0,
            stats: bt_engine.stats.clone(),
            source: IncumbentSource::HeuristicWorker(0),
        });
        bt_engine.stats.best_objective = Some(0.0);
        let mut bt_lns = LnsState::new(
            &bt_compiled,
            &bt_obj_index,
            &bt_engine.root_fixed_mask,
            &bt_work,
            0.0,
        );
        bt_lns.ruin_base_values.copy_from_slice(&bt_work);
        bt_lns.free_mask.fill(true);
        bt_engine.stats.lns_iterations += 1;
        let tight_lr_params = LnsRepairParams {
            bt_budget: 1,
            max_solutions: 2,
            noise_override: Some(0.0),
            jitter_override: Some(0.0),
            is_large_ruin: true,
        };
        let out_budget = bt_engine
            .run_single_lns_repair(
                &mut bt_lns,
                tight_lr_params,
                &CancelToken::new(),
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(out_budget, RepairOutcome::BudgetExhausted);
        assert_eq!(bt_lns.working_values, bt_work);
        assert!(bt_lns.working_objective.abs() < 1e-9);
        assert!(bt_engine.lns_noise_override.is_none());
        assert!(bt_engine.lns_jitter_override.is_none());
        assert_eq!(bt_engine.prop.current_level(), 0);
        assert!(bt_engine.prop.state.trail.is_empty());
    }

    #[test]
    fn three_level_escape_executes_large_ruin_before_constructive_restart() {
        use crate::lns::{
            LNS_LARGE_RUIN_STAGNANT_ITERS, LNS_LARGE_RUINS_BEFORE_ESCAPE,
            LNS_MAX_ITERS_PER_BOUNDED_ROUND,
        };
        use crate::types::Epoch;
        use collomatique_model_ir::{
            ConstraintExpr, IrBuilder, LinPred, NodeId, ObjectiveWeight, VarKind,
        };

        // 4-epoch model:
        //   E0..E2: x0 == x1 == x2 (3-epoch coupled barrier!), objective -10*(x0 + x1 + x2)
        //   E3: independent x3 in {0, 1} with objective 0 (neutral).
        // Optimal solution is [1, 1, 1, *] (obj = -30).
        // Suboptimal trap is [0, 0, 0, 0] (obj = 0):
        //   - Local EpochWindow (window_len = 2) can NEVER flip {x0, x1, x2} because at least one
        //     of them stays pinned to 0.
        //   - Level-2 Large Ruin frees k = 3 epochs, targeting hot epochs {0, 1, 2} simultaneously
        //     and flipping them to [1, 1, 1, 0] (obj = -30)!
        let mut b: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
        let vars: Vec<_> = (0..4)
            .map(|i| b.declare_base_var(i, VarKind::Bool).unwrap())
            .collect();
        let e01 = b.lin_expr([(NodeId::Base(vars[0]), 1), (NodeId::Base(vars[1]), -1)], 0);
        let e12 = b.lin_expr([(NodeId::Base(vars[1]), 1), (NodeId::Base(vars[2]), -1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e01, 0)), "eq01");
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e12, 0)), "eq12");
        for &v in &vars[0..3] {
            let ex = b.lin_expr([(NodeId::Base(v), 1)], 0);
            b.add_objective_tagged(ObjectiveWeight::integer(-10), ex, "profit");
        }
        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: (0..4)
                .map(|ep| Epoch {
                    label: format!("E{ep}"),
                    vars: vec![vars[ep]],
                    visual_week: Some(ep),
                })
                .collect(),
        };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);

        // Part A: Starting stagnant at [0, 0, 0, 0], Level-2 Large Ruin breaks the 3-epoch barrier,
        // improves global best to -30, and resets consecutive_failed_large_ruins to 0; thereafter,
        // since -30 is globally optimal, 3-level escape completes local stagnation + 4 Large Ruins
        // and cleanly returns Ok(None) for Level-3 constructive escape.
        let unbounded_cfg = HeuristicConfig {
            seed: 0x4D01_C003,
            max_restarts: None,
            ..Default::default()
        };
        let mut engine =
            SearchEngine::new(&model, &compiled, &obj_index, &evaluator, &unbounded_cfg);
        engine.prop.propagate_root(&compiled).unwrap();
        let trap_vals = vec![0, 0, 0, 0];
        engine.best_solution = Some(IncumbentSolution {
            base_values: trap_vals.clone(),
            objective: 0.0,
            stats: engine.stats.clone(),
            source: IncumbentSource::HeuristicWorker(0),
        });
        engine.stats.best_objective = Some(0.0);
        engine.enter_or_reseed_lns(&trap_vals, 0.0);
        // Force immediate entry into Level-2 Large Ruin from the trapped local minimum.
        engine.lns_state.as_mut().unwrap().working_stagnant_iters = LNS_LARGE_RUIN_STAGNANT_ITERS;

        let res = engine
            .run_lns_round(&CancelToken::new(), &mut |_| {})
            .unwrap();
        assert!(
            res.is_none(),
            "expected Level-3 constructive escape Ok(None) once globally optimal and 4 Large Ruins finish"
        );
        let best = engine.best_solution.as_ref().unwrap();
        assert!(
            (best.objective - (-30.0)).abs() < 1e-9,
            "expected Large Ruin to escape 3-epoch barrier to -30, got {}",
            best.objective
        );
        assert!(engine.stats.lns_improvements >= 1);
        assert!(
            engine.stats.lns_iterations
                >= LNS_LARGE_RUIN_STAGNANT_ITERS + LNS_LARGE_RUINS_BEFORE_ESCAPE,
            "expected >= {} iters across local + 4 Large Ruins, got {}",
            LNS_LARGE_RUIN_STAGNANT_ITERS + LNS_LARGE_RUINS_BEFORE_ESCAPE,
            engine.stats.lns_iterations
        );
        let lns = engine.lns_state.as_ref().unwrap();
        assert!(lns.should_escape_constructive());
        assert_eq!(
            lns.consecutive_failed_large_ruins,
            LNS_LARGE_RUINS_BEFORE_ESCAPE
        );

        // Part B: With `max_restarts: Some(1)`, `LNS_MAX_ITERS_PER_BOUNDED_ROUND` strictly caps
        // the round even on a globally optimal solution with plateau basin jumps.
        let bounded_cfg = HeuristicConfig {
            seed: 0x4D01_D004,
            max_restarts: Some(1),
            ..Default::default()
        };
        let mut b_engine =
            SearchEngine::new(&model, &compiled, &obj_index, &evaluator, &bounded_cfg);
        b_engine.prop.propagate_root(&compiled).unwrap();
        let opt_vals = vec![1, 1, 1, 0];
        b_engine.best_solution = Some(IncumbentSolution {
            base_values: opt_vals.clone(),
            objective: -30.0,
            stats: b_engine.stats.clone(),
            source: IncumbentSource::HeuristicWorker(0),
        });
        b_engine.stats.best_objective = Some(-30.0);
        b_engine.enter_or_reseed_lns(&opt_vals, -30.0);
        let b_res = b_engine
            .run_lns_round(&CancelToken::new(), &mut |_| {})
            .unwrap();
        assert!(b_res.is_none());
        let b_lns = b_engine.lns_state.as_ref().unwrap();
        assert!(
            b_lns.round_iters <= LNS_MAX_ITERS_PER_BOUNDED_ROUND,
            "bounded round_iters {} exceeded cap {}",
            b_lns.round_iters,
            LNS_MAX_ITERS_PER_BOUNDED_ROUND
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn portfolio_elite_sync_large_ruin_rediscovery_and_layer_b_guard() {
        use crate::portfolio::{PortfolioWorker, SharedEliteHub};
        use crate::types::Epoch;
        use collomatique_model_ir::{IrBuilder, NodeId, ObjectiveWeight, VarKind};

        // 3 independent binary epochs with objective +10*x0 + 20*x1 + 30*x2.
        // Optimal solution is [0, 0, 0] (obj = 0); suboptimal working is [1, 1, 1] (obj = 60).
        let mut b: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
        let vars: Vec<_> = (0..3)
            .map(|i| b.declare_base_var(i, VarKind::Bool).unwrap())
            .collect();
        for (i, &v) in vars.iter().enumerate() {
            let e = b.lin_expr([(NodeId::Base(v), 1)], 0);
            b.add_objective_tagged(ObjectiveWeight::integer(((i + 1) * 10) as i64), e, "pen");
        }
        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: (0..3)
                .map(|ep| Epoch {
                    label: format!("E{ep}"),
                    vars: vec![vars[ep]],
                    visual_week: Some(ep),
                })
                .collect(),
        };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);
        let cfg = HeuristicConfig {
            seed: 0x4D02_A001,
            initial_noise: 0.0,
            snapshot_interval_ms: 10_000,
            ..Default::default()
        };

        let peer_opt = vec![0, 0, 0];
        let local_subopt = vec![1, 1, 1];
        let root_fixed = vec![false; 3];
        let clock = MonotonicClock::start();

        let mut emitted = Vec::new();
        {
            let mut on_event = |ev: IrSolverEvent| emitted.push(ev);
            let hub = SharedEliteHub::new(
                &mut on_event,
                2,
                3,
                3,
                crate::lns::DEFAULT_ELITE_POOL_CAPACITY,
                root_fixed.clone(),
                vec![
                    ("E0".to_string(), Some(0)),
                    ("E1".to_string(), Some(1)),
                    ("E2".to_string(), Some(2)),
                ],
                0,
                0,
                clock,
                false,
                None,
                &crate::pareto::ParetoConfig::default(),
            );
            let mut peer_w0 = PortfolioWorker::new(0, &hub);
            let w0_stats = SolverStats {
                solutions_found: 1,
                current_objective: Some(0.0),
                best_objective: Some(0.0),
                ..Default::default()
            };
            assert!(peer_w0.publish_incumbent(&peer_opt, 0.0, None, &root_fixed, &w0_stats));

            // Worker 1 starts with worse local best [1, 1, 1] (obj = 60.0) and stale Large Ruin streak.
            let worker1 = PortfolioWorker::new(1, &hub);
            let mut engine = SearchEngine::new_for_portfolio(
                &model, &compiled, &obj_index, &evaluator, None, &cfg, clock, worker1,
            );
            engine.prop.propagate_root(&compiled).unwrap();
            engine.phase = SolverPhase::Lns;
            engine.best_solution = Some(IncumbentSolution {
                base_values: local_subopt.clone(),
                objective: 60.0,
                stats: engine.stats.clone(),
                source: IncumbentSource::HeuristicWorker(1),
            });
            engine.stats.best_objective = Some(60.0);

            let mut lns = LnsState::new(
                &compiled,
                &obj_index,
                &engine.root_fixed_mask,
                &local_subopt,
                60.0,
            );
            lns.consecutive_failed_large_ruins = 3;
            lns.round_iters = 17;

            // 1. Reactive LNS sync imports peer optimal [0, 0, 0] silently, immediately reseeds
            //    `working_values` while preserving `round_iters`, without emitting Incumbent or
            //    bumping solutions_found / lns_improvements.
            engine.sync_portfolio_incumbent_for_lns(&mut lns);
            assert_eq!(lns.consecutive_failed_large_ruins, 0);
            assert_eq!(lns.round_iters, 17);
            assert_eq!(lns.working_values, peer_opt);
            assert!((lns.working_objective - 0.0).abs() < 1e-12);
            assert_eq!(engine.best_solution.as_ref().unwrap().base_values, peer_opt);
            assert!((engine.best_solution.as_ref().unwrap().objective - 0.0).abs() < 1e-12);
            assert_eq!(engine.stats.solutions_found, 0);
            assert_eq!(engine.stats.lns_improvements, 0);
            assert_eq!(lns.elite_pool.best().unwrap().values, peer_opt);

            // 2a. Large Ruin from imported peer elite [0, 0, 0] with max_solutions=1 and zero noise:
            //     greedy immediately rediscovers [0, 0, 0] == ruin_base_values.
            //     Must NOT panic, must NOT bump lns_improvements, must NOT emit duplicate Incumbent.
            lns.ruin_base_values.copy_from_slice(&peer_opt);
            lns.free_mask = vec![true, false, false];
            engine.stats.lns_iterations += 1;
            let one_sol_large_ruin = LnsRepairParams {
                bt_budget: 16,
                max_solutions: 1,
                noise_override: Some(0.0),
                jitter_override: Some(0.0),
                is_large_ruin: true,
            };
            let out_same = engine
                .run_single_lns_repair(
                    &mut lns,
                    one_sol_large_ruin,
                    &CancelToken::new(),
                    &mut |_| {},
                )
                .unwrap();
            assert!(
                matches!(out_same, RepairOutcome::NoImprovement { .. }),
                "rediscovering identical peer elite must be NoImprovement, got {out_same:?}"
            );
            assert_eq!(engine.stats.lns_improvements, 0);

            // 2b. Standard `LnsRepairParams::large_ruin(&cfg)` (max_solutions = 2):
            //     explores [0, 0, 0] (identical to ruin_base) and [1, 0, 0] (distinct, obj = 10)
            //     -> cleanly accepts basin jump to [1, 0, 0] with 0 spurious lns_improvements.
            lns.ruin_base_values.copy_from_slice(&peer_opt);
            lns.free_mask = vec![true, false, false];
            engine.stats.lns_iterations += 1;
            let out_jump = engine
                .run_single_lns_repair(
                    &mut lns,
                    LnsRepairParams::large_ruin(&cfg),
                    &CancelToken::new(),
                    &mut |_| {},
                )
                .unwrap();
            assert_eq!(out_jump, RepairOutcome::AcceptedBasinJump);
            assert_eq!(lns.working_values, vec![1, 0, 0]);
            assert!((lns.working_objective - 10.0).abs() < 1e-12);
            assert_eq!(engine.stats.lns_improvements, 0);

            // 3. Direct Layer (b) defensive guard verification:
            //    Force stale `engine.best_solution` (obj = 60.0) while `ruin_base_values` is
            //    already [0, 0, 0] (obj = 0.0), with `max_solutions = 1` so the ONLY candidate
            //    explored is `cand_values == ruin_base_values` (`is_distinct == false`,
            //    `is_strictly_better_best == true`). Must NOT trigger
            //    `debug_assert!(cursor.has_distinct_cand)` and must cleanly return ImprovedBest.
            engine.best_solution = Some(IncumbentSolution {
                base_values: local_subopt.clone(),
                objective: 60.0,
                stats: engine.stats.clone(),
                source: IncumbentSource::HeuristicWorker(1),
            });
            engine.stats.best_objective = Some(60.0);
            lns.ruin_base_values.copy_from_slice(&peer_opt);
            lns.free_mask = vec![true, false, false];
            engine.stats.lns_iterations += 1;
            let out_layer_b = engine
                .run_single_lns_repair(
                    &mut lns,
                    one_sol_large_ruin,
                    &CancelToken::new(),
                    &mut |_| {},
                )
                .unwrap();
            assert_eq!(out_layer_b, RepairOutcome::ImprovedBest);
            assert_eq!(lns.working_values, peer_opt);
            assert!((lns.working_objective - 0.0).abs() < 1e-12);
            assert_eq!(engine.stats.lns_improvements, 1);
        }

        // Only Worker 0's single global Incumbent(0.0) was emitted (zero duplicates even after
        // Layer (b) published [0, 0, 0] locally, because hub already held 0.0).
        let inc_count = emitted
            .iter()
            .filter(|ev| matches!(ev, IrSolverEvent::Incumbent(_)))
            .count();
        assert_eq!(inc_count, 1, "expected strictly one global Incumbent");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn constructive_restart_boundary_import_sets_incomplete_and_respects_guards() {
        use crate::portfolio::{PortfolioWorker, SharedEliteHub};
        use collomatique_model_ir::{IrBuilder, NodeId, ObjectiveWeight, VarKind};

        // Model with objective vs model without objective.
        let mut b_obj: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
        let vars: Vec<_> = (0..3)
            .map(|i| b_obj.declare_base_var(i, VarKind::Bool).unwrap())
            .collect();
        let e0 = b_obj.lin_expr([(NodeId::Base(vars[0]), 1)], 0);
        b_obj.add_objective_tagged(ObjectiveWeight::integer(10), e0, "obj0");
        let model_obj = b_obj.build().unwrap();
        let plan_obj = EpochPlan::single(&model_obj);
        let compiled_obj = CompiledProblem::compile(&model_obj, &plan_obj).unwrap();
        let obj_index = ObjectiveIndex::build(&model_obj, &compiled_obj);
        let evaluator_obj = CompiledEvaluator::from_model(&model_obj);

        let mut b_no_obj: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
        for i in 0..3 {
            b_no_obj.declare_base_var(i, VarKind::Bool).unwrap();
        }
        let model_no_obj = b_no_obj.build().unwrap();
        let plan_no_obj = EpochPlan::single(&model_no_obj);
        let compiled_no_obj = CompiledProblem::compile(&model_no_obj, &plan_no_obj).unwrap();
        let empty_obj_index = ObjectiveIndex::build(&model_no_obj, &compiled_no_obj);
        let evaluator_no_obj = CompiledEvaluator::from_model(&model_no_obj);

        let root_fixed = vec![false; 3];
        let clock = MonotonicClock::start();
        let mut on_event = |_: IrSolverEvent| {};
        let hub = SharedEliteHub::new(
            &mut on_event,
            2,
            3,
            3,
            12,
            root_fixed.clone(),
            vec![("E0".to_string(), None)],
            0,
            0,
            clock,
            false,
            None,
            &crate::pareto::ParetoConfig::default(),
        );

        let cfg = HeuristicConfig {
            elite_pool_capacity: 12,
            ..Default::default()
        };

        // 1. Before any incumbent exists in hub (`best_revision == 0`), returns false.
        let mut engine = SearchEngine::new_for_portfolio(
            &model_obj,
            &compiled_obj,
            &obj_index,
            &evaluator_obj,
            None,
            &cfg,
            clock,
            PortfolioWorker::new(1, &hub),
        );
        engine.prop.propagate_root(&compiled_obj).unwrap();
        assert!(!engine.try_import_hub_incumbent_for_lns());
        assert!(!engine.search_incomplete);
        assert!(engine.best_solution.is_none());

        // Publish an incumbent on worker 0.
        let mut w0 = PortfolioWorker::new(0, &hub);
        assert!(w0.publish_incumbent(&[1, 0, 0], 10.0, None, &root_fixed, &SolverStats::default()));

        // 2. Guard: empty `obj_index.atoms` -> returns false.
        let mut eng_no_obj = SearchEngine::new_for_portfolio(
            &model_no_obj,
            &compiled_no_obj,
            &empty_obj_index,
            &evaluator_no_obj,
            None,
            &cfg,
            clock,
            PortfolioWorker::new(1, &hub),
        );
        eng_no_obj.prop.propagate_root(&compiled_no_obj).unwrap();
        assert!(!eng_no_obj.try_import_hub_incumbent_for_lns());
        assert!(!eng_no_obj.search_incomplete);

        // 3. Guard: `stop_on_first_solution == true` or `lns_enabled == false` -> returns false.
        let cfg_first = HeuristicConfig {
            stop_on_first_solution: true,
            ..cfg.clone()
        };
        let mut eng_first = SearchEngine::new_for_portfolio(
            &model_obj,
            &compiled_obj,
            &obj_index,
            &evaluator_obj,
            None,
            &cfg_first,
            clock,
            PortfolioWorker::new(1, &hub),
        );
        eng_first.prop.propagate_root(&compiled_obj).unwrap();
        assert!(!eng_first.try_import_hub_incumbent_for_lns());

        let cfg_no_lns = HeuristicConfig {
            lns_enabled: false,
            ..cfg.clone()
        };
        let mut eng_no_lns = SearchEngine::new_for_portfolio(
            &model_obj,
            &compiled_obj,
            &obj_index,
            &evaluator_obj,
            None,
            &cfg_no_lns,
            clock,
            PortfolioWorker::new(1, &hub),
        );
        eng_no_lns.prop.propagate_root(&compiled_obj).unwrap();
        assert!(!eng_no_lns.try_import_hub_incumbent_for_lns());

        // 4. Valid import: sets `search_incomplete = true`, populates `best_solution` & `lns_state`
        //    with configured `elite_pool_capacity`.
        assert!(engine.try_import_hub_incumbent_for_lns());
        assert!(engine.search_incomplete);
        assert_eq!(
            engine.best_solution.as_ref().unwrap().base_values,
            vec![1, 0, 0]
        );
        let lns = engine.lns_state.as_ref().expect("lns_state initialized");
        assert_eq!(lns.elite_pool.capacity(), 12);
        assert_eq!(lns.working_values, vec![1, 0, 0]);

        // 5. Once `best_solution.is_some()`, returns false.
        assert!(!engine.try_import_hub_incumbent_for_lns());
    }

    #[test]
    fn single_thread_telemetry_sets_worker_id_first_solution_ms_and_source() {
        use crate::types::Epoch;
        use collomatique_model_ir::{
            ConstraintExpr, IrBuilder, LinPred, NodeId, ObjectiveWeight, VarKind,
        };

        let mut b: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
        let vars: Vec<_> = (0..6)
            .map(|i| b.declare_base_var(i, VarKind::Bool).unwrap())
            .collect();
        // Force at least 2 active variables, minimize weighted sum.
        let sum = b.lin_expr(vars.iter().map(|&v| (NodeId::Base(v), 1)), 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(sum, 2)), "at_least_2");
        for (i, &v) in vars.iter().enumerate() {
            let e = b.lin_expr([(NodeId::Base(v), 1)], 0);
            b.add_objective_tagged(ObjectiveWeight::integer(((i + 1) * 5) as i64), e, "cost");
        }
        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: (0..3)
                .map(|ep| Epoch {
                    label: format!("E{ep}"),
                    vars: vec![vars[ep * 2], vars[ep * 2 + 1]],
                    visual_week: Some(ep),
                })
                .collect(),
        };

        let cfg = HeuristicConfig {
            seed: 0x6101_0001,
            max_restarts: Some(2),
            snapshot_interval_ms: 0,
            ..Default::default()
        };

        let mut snapshots = Vec::new();
        let mut incumbents = Vec::new();
        let mut finished = Vec::new();

        let outcome =
            HeuristicSolver::solve_with_events(&model, &plan, &cfg, &CancelToken::new(), |ev| {
                match ev {
                    IrSolverEvent::Snapshot(snap) => snapshots.push(snap),
                    IrSolverEvent::Incumbent(inc) => incumbents.push(inc),
                    IrSolverEvent::ParetoArchive(_) => {}
                    IrSolverEvent::Finished(out) => finished.push(out),
                }
            })
            .unwrap();

        assert!(!snapshots.is_empty());
        assert!(!incumbents.is_empty());
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0], outcome);

        // Initial snapshot emitted right after root propagation precedes any solution.
        assert_eq!(snapshots[0].stats.first_solution_ms, None);

        for snap in &snapshots {
            assert_eq!(snap.worker_id, Some(0));
            assert_eq!(snap.worker_stats, None);
            assert_eq!(snap.local_stats(), &snap.stats);
        }

        let first_ms = incumbents[0]
            .stats
            .first_solution_ms
            .expect("first incumbent must stamp first_solution_ms");
        for inc in &incumbents {
            assert_eq!(inc.source, IncumbentSource::HeuristicWorker(0));
            assert_eq!(inc.stats.first_solution_ms, Some(first_ms));
            assert!(first_ms <= inc.stats.elapsed_ms);
        }

        assert_eq!(outcome.stats.first_solution_ms, Some(first_ms));
        assert!(first_ms <= outcome.stats.elapsed_ms);
        assert_eq!(
            outcome.best_solution.as_ref().unwrap().source,
            IncumbentSource::HeuristicWorker(0)
        );
        assert_eq!(
            snapshots.last().unwrap().stats.first_solution_ms,
            Some(first_ms)
        );
    }
}
