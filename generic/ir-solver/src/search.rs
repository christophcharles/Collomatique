//! Iterative epoch-based heuristic search engine (`MRV` + `dom/wdeg`, inter-epoch
//! rollback, Luby restarts, anytime diversification, exact `CompiledEvaluator`
//! verification, and throttled `VisualSnapshot` streaming).

use std::collections::VecDeque;
use std::hash::Hash;

use collomatique_model_ir::{BaseVarId, CompiledEvaluator, IrModel};

use crate::clock::MonotonicClock;
use crate::compile::{CompiledProblem, ConstraintIdx, PropBoolLit, PropExtraDef, PropNodeId};
use crate::objective::{ObjEvalScratch, ObjectiveIndex, demand_pressure};
use crate::propagator::{ConflictSource, Propagator};
use crate::rng::Prng;
use crate::trail::BoundTrail;
use crate::types::{
    BaseVarVisualState, CancelToken, EpochPlan, HeuristicConfig, IncumbentSolution, IrSolverEvent,
    SolveError, SolveOutcome, SolveStatus, SolverStats, VisualSnapshot,
};

const MAX_CONFLICT_VARS: usize = 32;
const MAX_CONFLICT_BFS_POPS: usize = 256;
const WEIGHT_HALVE_THRESHOLD: f64 = 1e6;
const OBJECTIVE_IMPROVEMENT_EPS: f64 = 1e-9;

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

/// Public facade for the incremental epoch-based IR heuristic solver.
pub struct HeuristicSolver;

impl HeuristicSolver {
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
        config.validate()?;
        let compiled = CompiledProblem::compile(model, plan)?;
        let obj_index = ObjectiveIndex::build(model, &compiled);
        let evaluator = CompiledEvaluator::from_model(model);
        let mut engine = SearchEngine::new(model, &compiled, &obj_index, &evaluator, config);
        engine.run(cancel, on_event)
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

struct SearchEngine<'a, B: Hash + Eq, E: Hash + Eq, C, O> {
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
    best_solution: Option<IncumbentSolution>,
    current_epoch: usize,
    max_epoch_this_run: usize,
    search_incomplete: bool,
    bt_since_restart: u64,
    epoch_bt: u64,
    last_snapshot_ms: u64,
}

impl<'a, B, E, C, O> SearchEngine<'a, B, E, C, O>
where
    B: Hash + Eq + Clone,
    E: Hash + Eq,
    C: Clone,
    O: Clone,
{
    fn new(
        model: &'a IrModel<B, E, C, O>,
        compiled: &'a CompiledProblem,
        obj_index: &'a ObjectiveIndex,
        evaluator: &'a CompiledEvaluator<B, C, O>,
        config: &'a HeuristicConfig,
    ) -> Self {
        let num_base = compiled.num_base_vars;
        let num_prop = compiled.num_prop_nodes;
        let num_epochs = compiled.epochs.len();
        let num_c = compiled.num_constraints();
        let num_e = compiled.num_prop_extras();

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
            clock: MonotonicClock::start(),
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
            best_solution: None,
            current_epoch: 0,
            max_epoch_this_run: 0,
            search_incomplete: false,
            bt_since_restart: 0,
            epoch_bt: 0,
            last_snapshot_ms: 0,
        }
    }

    fn run<F: FnMut(IrSolverEvent)>(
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
        if cancel.is_cancelled() || self.clock.is_expired(self.config.time_limit_ms) {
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
                if cancel.is_cancelled()
                    || self.clock.is_expired(self.config.time_limit_ms)
                    || self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m)
                {
                    break SolveStatus::Stopped;
                }
                let elapsed = self.clock.elapsed_ms();
                if elapsed.saturating_sub(self.last_snapshot_ms) >= self.config.snapshot_interval_ms
                {
                    self.emit_snapshot(&mut on_event);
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
                self.prop.push_level();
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

                let feasible = self
                    .evaluator
                    .is_feasible(&base_values, &mut self.eval_scratch)?;
                debug_assert!(
                    feasible,
                    "propagator produced an infeasible complete assignment!"
                );
                if !feasible {
                    // Defensive release fallback: treat as conflict if ever reached.
                    if num_epochs > 0 {
                        self.current_epoch = num_epochs - 1;
                        entering_epoch = false;
                    }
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
                }

                let obj = self
                    .evaluator
                    .eval_objective(&base_values, &mut self.eval_scratch)?;
                self.stats.solutions_found += 1;
                self.stats.current_objective = Some(obj);
                self.sync_stats();

                let is_strictly_better = self
                    .best_solution
                    .as_ref()
                    .is_none_or(|best| obj < best.objective - OBJECTIVE_IMPROVEMENT_EPS);
                if is_strictly_better {
                    self.stats.best_objective = Some(obj);
                    let incumbent = IncumbentSolution {
                        base_values,
                        objective: obj,
                        stats: self.stats.clone(),
                    };
                    self.best_solution = Some(incumbent.clone());
                    on_event(IrSolverEvent::Incumbent(incumbent));
                    self.emit_snapshot(&mut on_event);
                }

                if self.config.stop_on_first_solution {
                    break SolveStatus::FirstSolutionFound;
                }

                // If no untried choices remain and the search has been exact so far
                // (e.g. 0 free vars, root-fixed, or unique solution on final branch),
                // we have exhausted the entire search tree.
                if self.choice_stack.is_empty() && !self.search_incomplete {
                    break SolveStatus::Exhausted;
                }

                // Anytime mode: check stop conditions before launching a diversified restart.
                if cancel.is_cancelled()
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
                self.global_restart(&mut entering_epoch, &mut pending_alt);
                continue;
            }

            // 2c. Enter current epoch (mark decision level start & telemetry).
            if entering_epoch {
                self.prop.state.mark_epoch_start(self.current_epoch);
                self.stats.max_epoch_reached = self.stats.max_epoch_reached.max(self.current_epoch);
                self.max_epoch_this_run = self.max_epoch_this_run.max(self.current_epoch);
                self.epoch_bt = 0;
                entering_epoch = false;
            }

            // 2d. Select next unfixed variable in current epoch (MRV + dom/wdeg).
            let Some(node) = self.select_variable(self.current_epoch) else {
                // All variables in current_epoch are fixed: advance cleanly to next epoch.
                self.consecutive_epoch_failures[self.current_epoch] = 0;
                self.local_noise_boost[self.current_epoch] = 0.0;
                self.current_epoch += 1;
                entering_epoch = true;
                continue;
            };

            if self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m) {
                break SolveStatus::Stopped;
            }

            let (first_branch, alt_branch) = self.choose_branches(node);
            let level_before = self.prop.current_level();
            self.choice_stack.push(ChoiceFrame {
                epoch_idx: self.current_epoch,
                level_before,
                node,
                alt_branch,
            });
            self.stats.nodes += 1;
            self.prop.push_level();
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

        // Inter-epoch rollback for current_epoch > 0.
        self.stats.inter_epoch_rollbacks += 1;
        let fails = self.consecutive_epoch_failures[self.current_epoch].saturating_add(1);
        self.consecutive_epoch_failures[self.current_epoch] = fails;

        let depth_exp = fails.min(4) - 1;
        let rollback_depth = (1usize << depth_exp).min(self.current_epoch);

        if rollback_depth == 1 {
            // Exact chronological backtrack: pop the most recent ChoiceFrame from any
            // earlier epoch (even < current_epoch - 1 if intermediate epochs had 0 decisions)
            // without setting `search_incomplete`.
            if let Some(frame) = self.choice_stack.pop() {
                self.undo_to_level_rewinding(frame.level_before);
                self.current_epoch = frame.epoch_idx;
                self.epoch_bt = 0;
                *entering_epoch = false;
                *pending_alt = Some((frame.node, frame.alt_branch));
                return None;
            }
            // No earlier epoch has any untried alternative left.
            self.undo_to_level_rewinding(0);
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

        // Non-chronological multi-epoch rollback (rollback_depth > 1).
        let target_e = self.current_epoch - rollback_depth;
        self.search_incomplete = true;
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

        // Local diversification so target_e explores a genuinely different branch.
        let _ = self.rng.next_u64();
        self.local_noise_boost[target_e] =
            (self.local_noise_boost[target_e] + LOCAL_NOISE_STEP).min(MAX_LOCAL_NOISE_BOOST);
        for &b in &self.last_conflict_vars {
            self.phase_flip[b.index()] = true;
        }
        if let Some(node) = last_target_node
            && node.index() < self.compiled.num_base_vars
        {
            self.phase_flip[node.index()] = true;
        }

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
        self.local_noise_boost.fill(0.0);
        self.phase_flip.fill(false);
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

    /// MRV + `dom/wdeg` variable selection inside `epoch`.
    fn select_variable(&mut self, epoch: usize) -> Option<PropNodeId> {
        let vars = &self.compiled.epochs[epoch].vars;
        let mut cursor = self.first_unfixed[epoch];
        while cursor < vars.len() && self.prop.state.is_fixed(vars[cursor]) {
            cursor += 1;
        }
        self.first_unfixed[epoch] = cursor;
        if cursor >= vars.len() {
            return None;
        }

        let jitter_scale = if self.stats.restarts > 0 {
            let phase = ((self.stats.restarts - 1) % 4) as usize;
            (JITTER_CYCLE[phase] + 0.08 * self.local_noise_boost[epoch]).min(0.20)
        } else if self.local_noise_boost[epoch] > 0.0 {
            (0.08 * self.local_noise_boost[epoch]).min(0.15)
        } else {
            0.0
        };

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
        let noise_factor = (base_noise + local_boost + anytime_boost).min(cap);
        let raw_amp = obj_scale * noise_factor;
        if demand >= 0.5 {
            raw_amp.min(0.30 * demand_bonus)
        } else {
            raw_amp
        }
    }

    /// Value / bisection ordering combining marginal objective score, inter-epoch
    /// demand pressure, scaled noise, and one-shot conflict phase flip.
    fn choose_branches(&mut self, node: PropNodeId) -> (BranchAction, BranchAction) {
        let idx = node.index();
        let lo = self.prop.state.lb[idx];
        let hi = self.prop.state.ub[idx];
        debug_assert!(lo < hi);

        let span = (hi as i128) - (lo as i128);
        let obj_scale = self.obj_index.obj_scale;
        let demand = demand_pressure(self.compiled, &self.prop.state, node);
        let demand_bonus = demand * (2.0 * obj_scale);
        let noise_amp = self.effective_noise_amp(demand, demand_bonus);

        let flipped = self.phase_flip[idx];
        self.phase_flip[idx] = false;

        if span == 1 {
            let obj_lo = self.obj_scratch.eval_var_atoms(
                self.model,
                self.compiled,
                &self.prop.state,
                self.obj_index,
                node,
                lo,
            );
            let obj_hi = self.obj_scratch.eval_var_atoms(
                self.model,
                self.compiled,
                &self.prop.state,
                self.obj_index,
                node,
                hi,
            );
            let score_lo = obj_lo + self.rng.next_f64_unit() * noise_amp;
            let score_hi = obj_hi - demand_bonus + self.rng.next_f64_unit() * noise_amp;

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

            let obj_lo = self.obj_scratch.eval_var_atoms(
                self.model,
                self.compiled,
                &self.prop.state,
                self.obj_index,
                node,
                rep_lo,
            );
            let obj_hi = self.obj_scratch.eval_var_atoms(
                self.model,
                self.compiled,
                &self.prop.state,
                self.obj_index,
                node,
                rep_hi,
            );
            let score_lo = obj_lo + self.rng.next_f64_unit() * noise_amp;
            let score_hi = obj_hi - demand_bonus + self.rng.next_f64_unit() * noise_amp;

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

        if self.bfs_gen == u32::MAX {
            self.bfs_seen_gen.fill(0);
            self.bfs_gen = 1;
        } else {
            self.bfs_gen += 1;
        }
        let stamp = self.bfs_gen;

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
    fn sync_stats(&mut self) {
        self.stats.propagations = self.prop.propagations;
        self.stats.elapsed_ms = self.clock.elapsed_ms();
    }

    fn build_snapshot(&mut self) -> VisualSnapshot {
        self.sync_stats();
        let num_base = self.compiled.num_base_vars;
        let mut base_states = Vec::with_capacity(num_base);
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

        VisualSnapshot {
            base_states,
            current_epoch: shown_epoch,
            num_epochs,
            current_visual_week: visual_week,
            current_epoch_label: epoch_label,
            conflict_vars: self.last_conflict_vars.clone(),
            stats: self.stats.clone(),
        }
    }

    fn emit_snapshot<F: FnMut(IrSolverEvent)>(&mut self, on_event: &mut F) {
        let snap = self.build_snapshot();
        self.last_snapshot_ms = snap.stats.elapsed_ms;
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
        self.emit_snapshot(on_event);
        let outcome = SolveOutcome {
            status,
            best_solution: self.best_solution.clone(),
            stats: self.stats.clone(),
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
}
