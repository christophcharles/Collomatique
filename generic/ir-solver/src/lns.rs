//! Domain-agnostic Adaptive Large Neighborhood Search (Ruin & Recreate) state,
//! exact hotspot regret scoring, generic destroy operators, and ALNS adaptation.
//!
//! Pure Rust, zero external dependencies, WASM-compatible, and zero heap allocations
//! inside hot loops (`recompute_hotspots`, `select_destroy_operator`, `destroy*`,
//! `select_hotspot_perturb_vars`, `record_outcome`, `reseed`).

use std::collections::VecDeque;

use collomatique_model_ir::NodeId;

use crate::compile::{CompiledProblem, ConstraintIdx, PropExtraDef, PropNodeId};
use crate::objective::ObjectiveIndex;
use crate::rng::Prng;
use crate::search::OBJECTIVE_IMPROVEMENT_EPS;

/// Dedicated `BoundTrail` decision level holding pinned incumbent variables during an LNS repair.
pub const LNS_PIN_LEVEL: usize = 1;

/// Maximum constraint arity traversed during coupled cluster expansion so global
/// annual aggregates (e.g. 200+ terms) do not explode the local cluster.
const MAX_COUPLED_CONSTRAINT_ARITY: usize = 48;

/// Maximum number of free variables targeted by a single `HotspotCluster` destroy.
const MAX_CLUSTER_VARS: usize = 480;
/// Minimum number of free variables targeted by a single `HotspotCluster` destroy
/// (clamped to `total_free_vars`).
const MIN_CLUSTER_VARS: usize = 16;

/// Default capacity of the diverse [`ElitePool`] maintained during ILS/LNS.
pub const DEFAULT_ELITE_POOL_CAPACITY: usize = 8;
/// Maximum supported capacity of [`ElitePool`] (bounded by the 64-bit `near_mask` bitset).
pub const MAX_ELITE_POOL_CAPACITY: usize = 64;

/// Consecutive LNS iterations without improving `working_objective` before
/// snapping a drifted `working_values` back to `best_values`.
pub const LNS_STAGNANT_HALF_RESET: u64 = 12;
/// Consecutive local LNS iterations without improving `working_objective` before
/// escalating to a Level-2 Large Ruin from [`ElitePool`].
pub const LNS_LARGE_RUIN_STAGNANT_ITERS: u64 = 20;
/// Cap on consecutive local LNS iterations without improving global `best_solution`
/// before escalating to a Level-2 Large Ruin even if `working_objective` still moves.
pub const LNS_LOCAL_BEST_STAGNANT_CAP: u64 = 40;
/// Consecutive Large Ruin attempts without improving global `best_solution` before
/// escalating to a Level-3 full diversified constructive restart.
pub const LNS_LARGE_RUINS_BEFORE_ESCAPE: u64 = 4;
/// Backtrack budget multiplier applied during a Level-2 Large Ruin repair.
pub const LNS_LARGE_RUIN_BT_MULT: u64 = 4;
/// Maximum feasible solutions explored inside a single Level-2 Large Ruin repair.
pub const LNS_LARGE_RUIN_MAX_SOLUTIONS: usize = 2;
/// Moderate tie-break noise override used during Level-2 Large Ruin repair.
pub const LNS_LARGE_RUIN_NOISE: f64 = 0.25;
/// Moderate epoch/variable jitter override used during Level-2 Large Ruin repair.
pub const LNS_LARGE_RUIN_JITTER: f64 = 0.10;
/// Hard per-round cap applied ONLY when `config.max_restarts.is_some()` so restart-bounded
/// runs always make forward progress on `stats.restarts` and terminate strictly.
pub const LNS_MAX_ITERS_PER_BOUNDED_ROUND: u64 = 64;

/// Maximum feasible solutions explored inside a single LNS repair attempt before rewinding.
pub const MAX_SOLUTIONS_PER_REPAIR: usize = 4;
/// Gentle cyclic repair noise schedule (index = `lns_iterations % 4`):
/// phase 0 = pure greedy exploiting pinned-future visibility; phases 1..3 = escalating tie-break noise.
pub const LNS_NOISE_CYCLE: [f64; 4] = [0.0, 0.08, 0.18, 0.32];

/// ALNS operator weight bounds and reward increments.
const ALNS_INIT_WEIGHTS: [f64; 3] = [1.0, 1.0, 0.8];
const ALNS_MIN_WEIGHT: f64 = 0.20;
const ALNS_MAX_WEIGHT: f64 = 5.0;
const ALNS_DECAY: f64 = 0.96;
const ALNS_REWARD_BEST: f64 = 0.50;
const ALNS_REWARD_WORKING: f64 = 0.20;
const ALNS_REWARD_SIDEWAYS: f64 = 0.10;

/// Destroy operator selected by ALNS for a single LNS iteration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DestroyKind {
    /// Contiguous window of `k` epochs (adaptive `k >= 2`, single-epoch subset fallback).
    EpochWindow = 0,
    /// Penalized objective atom(s) + 1–2 hop constraint-coupled cluster (ejection-chain discovery).
    HotspotCluster = 1,
    /// Two non-adjacent epochs `(e1, e2)` (`|e1 - e2| >= 2`) biased by cross-epoch objective hotspots.
    DistantEpochPair = 2,
}

impl DestroyKind {
    /// Dense index `0..3` into `LnsState::op_weights`.
    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Outcome of a single LNS repair attempt returned to ALNS adaptation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairOutcome {
    /// Stopped early due to `CancelToken`, `time_limit_ms`, or `max_nodes` (trail cleanly rewound to level 0).
    Stopped,
    /// Strictly improved global `best_solution`.
    ImprovedBest,
    /// Strictly improved `working_objective` (when working had drifted above best).
    ImprovedWorking,
    /// Neutral/plateau move (`obj <= working_obj + eps`) with a genuinely different assignment.
    AcceptedSideways,
    /// Level-2 Large Ruin accepted a feasible distinct assignment from an elite base to
    /// jump into a fresh basin for local LNS descent.
    AcceptedBasinJump,
    /// Found only the exact same assignment or strictly worse assignments, or locally exhausted without gain.
    NoImprovement { locally_exhausted: bool },
    /// Repair hit backtrack or node budget without finding any improving/acceptable move.
    BudgetExhausted,
}

/// Single verified incumbent stored inside [`ElitePool`].
#[derive(Debug, Clone, PartialEq)]
pub struct EliteEntry {
    pub values: Vec<i64>,
    pub objective: f64,
}

const _: () = assert!(DEFAULT_ELITE_POOL_CAPACITY >= 1);
const _: () = assert!(DEFAULT_ELITE_POOL_CAPACITY <= MAX_ELITE_POOL_CAPACITY);
const _: () = assert!(MAX_ELITE_POOL_CAPACITY <= 64);

/// Configurable-capacity, Hamming-diversified elite solution pool with preallocated buffers
/// (zero heap allocations on `try_insert`, `copy_entry_values`, and `pick_*`).
#[derive(Debug, Clone)]
pub struct ElitePool {
    entries: Vec<EliteEntry>,
    len: usize,
    min_hamming: usize,
}

impl ElitePool {
    /// Compute the minimum free-variable Hamming distance required between distinct elite entries.
    #[inline]
    pub fn compute_min_hamming(total_free_vars: usize) -> usize {
        (total_free_vars / 30)
            .clamp(2, 64)
            .min(total_free_vars.max(1))
    }

    /// Preallocate `capacity` (clamped to `1..=MAX_ELITE_POOL_CAPACITY`) solution buffers once.
    pub fn with_capacity(capacity: usize, num_base_vars: usize, total_free_vars: usize) -> Self {
        let cap = capacity.clamp(1, MAX_ELITE_POOL_CAPACITY);
        let entries = (0..cap)
            .map(|_| EliteEntry {
                values: vec![0i64; num_base_vars],
                objective: f64::INFINITY,
            })
            .collect();
        Self {
            entries,
            len: 0,
            min_hamming: Self::compute_min_hamming(total_free_vars),
        }
    }

    /// Preallocate [`DEFAULT_ELITE_POOL_CAPACITY`] solution buffers once.
    pub fn new(num_base_vars: usize, total_free_vars: usize) -> Self {
        Self::with_capacity(DEFAULT_ELITE_POOL_CAPACITY, num_base_vars, total_free_vars)
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn min_hamming(&self) -> usize {
        self.min_hamming
    }

    #[inline]
    pub fn entries(&self) -> &[EliteEntry] {
        &self.entries[..self.len]
    }

    #[inline]
    pub fn best(&self) -> Option<&EliteEntry> {
        if self.len > 0 {
            Some(&self.entries[0])
        } else {
            None
        }
    }

    /// Clear active entries while retaining all preallocated buffers.
    pub fn clear(&mut self) {
        for entry in &mut self.entries[..self.len] {
            entry.objective = f64::INFINITY;
        }
        self.len = 0;
    }

    /// Copy the values of active elite entry `idx` into `dst` (zero allocation).
    #[inline]
    pub fn copy_entry_values(&self, idx: usize, dst: &mut [i64]) {
        debug_assert!(idx < self.len);
        debug_assert_eq!(dst.len(), self.entries[idx].values.len());
        dst.copy_from_slice(&self.entries[idx].values);
    }

    /// Try to insert `(values, objective)` into the sorted elite pool while preserving
    /// pairwise Hamming diversity (`>= min_hamming` on `!root_fixed_mask[i]`).
    ///
    /// Returns `true` if the candidate was accepted into the pool.
    pub fn try_insert(&mut self, values: &[i64], objective: f64, root_fixed_mask: &[bool]) -> bool {
        if !objective.is_finite() {
            return false;
        }
        debug_assert_eq!(values.len(), root_fixed_mask.len());
        debug_assert_eq!(values.len(), self.entries[0].values.len());

        let mut near_mask: u64 = 0;
        for i in 0..self.len {
            if hamming_lt(
                &self.entries[i].values,
                values,
                root_fixed_mask,
                self.min_hamming,
            ) {
                near_mask |= 1u64 << i;
            }
        }

        if near_mask != 0 {
            // `entries[0..len]` is sorted ascending, so the lowest set bit is the best near neighbor.
            let best_near = near_mask.trailing_zeros() as usize;
            if objective >= self.entries[best_near].objective - OBJECTIVE_IMPROVEMENT_EPS {
                return false;
            }
            self.entries[best_near].values.copy_from_slice(values);
            self.entries[best_near].objective = objective;

            // Evict any remaining near neighbors in descending order so indices stay valid
            // and preallocated `Vec` buffers are rotated into inactive tail slots.
            for j in ((best_near + 1)..self.len).rev() {
                if (near_mask & (1u64 << j)) != 0 {
                    self.entries[j..self.len].rotate_left(1);
                    self.len -= 1;
                    self.entries[self.len].objective = f64::INFINITY;
                }
            }

            let mut pos = best_near;
            while pos > 0 && self.entries[pos].objective < self.entries[pos - 1].objective {
                self.entries.swap(pos, pos - 1);
                pos -= 1;
            }
            return true;
        }

        if self.len < self.entries.len() {
            let mut pos = self.len;
            self.entries[pos].values.copy_from_slice(values);
            self.entries[pos].objective = objective;
            self.len += 1;
            while pos > 0 && self.entries[pos].objective < self.entries[pos - 1].objective {
                self.entries.swap(pos, pos - 1);
                pos -= 1;
            }
            true
        } else {
            let last = self.len - 1;
            if objective >= self.entries[last].objective - OBJECTIVE_IMPROVEMENT_EPS {
                return false;
            }
            let mut pos = last;
            self.entries[pos].values.copy_from_slice(values);
            self.entries[pos].objective = objective;
            while pos > 0 && self.entries[pos].objective < self.entries[pos - 1].objective {
                self.entries.swap(pos, pos - 1);
                pos -= 1;
            }
            true
        }
    }

    /// Select an active elite entry index as the base for a Level-2 Large Ruin:
    /// 60% global best (`0`), 40% descending rank-weighted over `1..len` with weight `len - i`.
    pub fn pick_index_for_large_ruin(&self, rng: &mut Prng) -> Option<usize> {
        if self.len == 0 {
            return None;
        }
        if self.len == 1 || rng.next_f64_unit() < 0.60 {
            return Some(0);
        }
        let total_weight = (self.len - 1) * self.len / 2;
        let mut r = rng.gen_range_usize(total_weight);
        for i in 1..self.len {
            let w = self.len - i;
            if r < w {
                return Some(i);
            }
            r -= w;
        }
        Some(self.len - 1)
    }

    /// Select an active elite entry reference as the base for a Level-2 Large Ruin.
    #[inline]
    pub fn pick_for_large_ruin(&self, rng: &mut Prng) -> Option<&EliteEntry> {
        self.pick_index_for_large_ruin(rng)
            .map(|idx| &self.entries[idx])
    }
}

/// Early-exit check whether the Hamming distance between `a` and `b` over non-root-fixed
/// variables (`!root_fixed_mask[i]`) is strictly less than `threshold`.
#[inline]
fn hamming_lt(a: &[i64], b: &[i64], root_fixed_mask: &[bool], threshold: usize) -> bool {
    if threshold == 0 {
        return false;
    }
    debug_assert_eq!(a.len(), b.len());
    debug_assert_eq!(a.len(), root_fixed_mask.len());
    let mut dist = 0usize;
    for i in 0..a.len() {
        if !root_fixed_mask[i] && a[i] != b[i] {
            dist += 1;
            if dist >= threshold {
                return false;
            }
        }
    }
    true
}

/// Preallocated, zero-allocation-in-hot-loop state for post-incumbent ALNS.
#[derive(Debug, Clone)]
pub struct LnsState {
    // Working, elite, & candidate solution buffers (len = num_base_vars).
    pub working_values: Vec<i64>,
    pub working_objective: f64,
    pub cand_values: Vec<i64>,
    pub best_cand_values: Vec<i64>,
    pub elite_pool: ElitePool,
    pub ruin_base_values: Vec<i64>,

    // Destroy mask & static free-variable / free-epoch topology.
    /// `true` = destroyed/free for the current repair; `false` = pinned (if not root-fixed).
    pub free_mask: Vec<bool>,
    /// Strictly ascending epoch indices containing at least one non-root-fixed base variable.
    pub free_epochs: Vec<usize>,
    /// Preallocated scratch mask over `free_epochs` for disjoint multi-block Large Ruin.
    pub epoch_selected: Vec<bool>,
    /// O(1) map from epoch index `0..num_epochs` to its position in `free_epochs` (or `None`).
    pub epoch_to_free_pos: Vec<Option<usize>>,
    /// All non-root-fixed base variables in ascending `PropNodeId` order.
    pub free_vars: Vec<PropNodeId>,
    /// Total count of non-root-fixed base variables (`== free_vars.len()`).
    pub total_free_vars: usize,
    /// Epochs that still contain at least one unfixed variable after pinning at `LNS_PIN_LEVEL`.
    pub active_epochs: Vec<usize>,

    // Exact hotspot scoring buffers (recomputed only when `hotspots_dirty == true`).
    pub hotspots_dirty: bool,
    pub atom_regret: Vec<f64>,
    pub hot_atoms: Vec<u32>,
    pub cross_hot_atoms: Vec<u32>,
    pub epoch_score: Vec<f64>,
    pub cross_epoch_score: Vec<f64>,
    pub var_score: Vec<f64>,

    // Cluster expansion & targeted perturbation scratch buffers.
    pub cluster_queue: VecDeque<PropNodeId>,
    pub cluster_seen_gen: Vec<u32>,
    pub cluster_gen: u32,
    pub perturb_vars: Vec<PropNodeId>,

    // Adaptive ALNS weights, neighborhood sizes, and 3-level stagnation tracking.
    pub op_weights: [f64; 3],
    pub window_len: usize,
    pub max_window_len: usize,
    pub cluster_target_vars: usize,
    pub pair_half_width: usize,
    pub best_stagnant_iters: u64,
    pub working_stagnant_iters: u64,
    pub consecutive_failed_large_ruins: u64,
    pub round_iters: u64,
    pub last_was_same_solution: bool,
}

impl LnsState {
    /// Preallocate all LNS buffers once from the compiled problem, objective index,
    /// root-fixed variable mask, and initial verified incumbent using [`DEFAULT_ELITE_POOL_CAPACITY`].
    pub fn new(
        compiled: &CompiledProblem,
        obj_index: &ObjectiveIndex,
        root_fixed_mask: &[bool],
        initial_values: &[i64],
        initial_obj: f64,
    ) -> Self {
        Self::with_elite_capacity(
            compiled,
            obj_index,
            root_fixed_mask,
            initial_values,
            initial_obj,
            DEFAULT_ELITE_POOL_CAPACITY,
        )
    }

    /// Preallocate all LNS buffers once with an explicit [`ElitePool`] capacity
    /// (clamped to `1..=MAX_ELITE_POOL_CAPACITY`).
    pub fn with_elite_capacity(
        compiled: &CompiledProblem,
        obj_index: &ObjectiveIndex,
        root_fixed_mask: &[bool],
        initial_values: &[i64],
        initial_obj: f64,
        elite_pool_capacity: usize,
    ) -> Self {
        let num_base_vars = compiled.num_base_vars;
        let num_epochs = compiled.epochs.len();
        let num_atoms = obj_index.atoms.len();
        debug_assert_eq!(root_fixed_mask.len(), num_base_vars);
        debug_assert_eq!(initial_values.len(), num_base_vars);

        let mut free_vars = Vec::with_capacity(num_base_vars);
        for (i, &is_fixed) in root_fixed_mask.iter().enumerate() {
            if !is_fixed {
                free_vars.push(PropNodeId::new(i as u32));
            }
        }
        let total_free_vars = free_vars.len();

        let mut free_epochs = Vec::with_capacity(num_epochs);
        let mut epoch_to_free_pos = vec![None; num_epochs];
        for (ep_idx, ep) in compiled.epochs.iter().enumerate() {
            if ep.vars.iter().any(|&v| !root_fixed_mask[v.index()]) {
                epoch_to_free_pos[ep_idx] = Some(free_epochs.len());
                free_epochs.push(ep_idx);
            }
        }

        let n_free_ep = free_epochs.len().max(1);
        let window_len = 2.min(n_free_ep);
        let max_window_len = (free_epochs.len() / 3).clamp(4, 6).min(n_free_ep);
        let cluster_target_vars = (total_free_vars / 10)
            .clamp(24, 160)
            .min(total_free_vars.max(1));

        let mut elite_pool =
            ElitePool::with_capacity(elite_pool_capacity, num_base_vars, total_free_vars);
        elite_pool.try_insert(initial_values, initial_obj, root_fixed_mask);
        let epoch_selected = vec![false; free_epochs.len()];

        Self {
            working_values: initial_values.to_vec(),
            working_objective: initial_obj,
            cand_values: vec![0; num_base_vars],
            best_cand_values: vec![0; num_base_vars],
            elite_pool,
            ruin_base_values: vec![0; num_base_vars],
            free_mask: vec![false; num_base_vars],
            active_epochs: Vec::with_capacity(free_epochs.len()),
            free_epochs,
            epoch_selected,
            epoch_to_free_pos,
            free_vars,
            total_free_vars,
            hotspots_dirty: true,
            atom_regret: vec![0.0; num_atoms],
            hot_atoms: Vec::with_capacity(num_atoms),
            cross_hot_atoms: Vec::with_capacity(num_atoms),
            epoch_score: vec![0.0; num_epochs],
            cross_epoch_score: vec![0.0; num_epochs],
            var_score: vec![0.0; num_base_vars],
            cluster_queue: VecDeque::with_capacity(num_base_vars),
            cluster_seen_gen: vec![0; num_base_vars],
            cluster_gen: 0,
            perturb_vars: Vec::with_capacity(4),
            op_weights: ALNS_INIT_WEIGHTS,
            window_len,
            max_window_len,
            cluster_target_vars,
            pair_half_width: 1,
            best_stagnant_iters: 0,
            working_stagnant_iters: 0,
            consecutive_failed_large_ruins: 0,
            round_iters: 0,
            last_was_same_solution: false,
        }
    }

    /// Reseed `working_values` in place (zero allocation) after a diversified constructive
    /// escape, resetting round/stagnation counters while preserving `elite_pool`, learned
    /// ALNS weights, and adaptive neighborhood sizes.
    pub fn reseed(&mut self, values: &[i64], objective: f64) {
        debug_assert_eq!(values.len(), self.working_values.len());
        self.working_values.copy_from_slice(values);
        self.working_objective = objective;
        self.hotspots_dirty = true;
        self.round_iters = 0;
        self.best_stagnant_iters = 0;
        self.working_stagnant_iters = 0;
        self.consecutive_failed_large_ruins = 0;
        self.last_was_same_solution = false;
    }

    /// Recompute exact non-negative objective regret per atom, per base variable, per epoch,
    /// and per cross-epoch span (`max_epoch - min_epoch >= 2`) from `self.working_values`
    /// and freshly evaluated `extra_values` (zero heap allocations).
    pub fn recompute_hotspots(
        &mut self,
        obj_index: &ObjectiveIndex,
        root_fixed_mask: &[bool],
        extra_values: &[i64],
    ) {
        self.recompute_hotspots_inner(false, obj_index, root_fixed_mask, extra_values);
        self.hotspots_dirty = false;
    }

    /// Recompute exact hotspot scores from `self.ruin_base_values` for a Level-2 Large Ruin
    /// while leaving `hotspots_dirty = true` so the next local LNS iteration refreshes scores
    /// against `self.working_values`.
    pub fn recompute_hotspots_from_ruin_base(
        &mut self,
        obj_index: &ObjectiveIndex,
        root_fixed_mask: &[bool],
        extra_values: &[i64],
    ) {
        self.recompute_hotspots_inner(true, obj_index, root_fixed_mask, extra_values);
        self.hotspots_dirty = true;
    }

    fn recompute_hotspots_inner(
        &mut self,
        use_ruin_base: bool,
        obj_index: &ObjectiveIndex,
        root_fixed_mask: &[bool],
        extra_values: &[i64],
    ) {
        let base_values = if use_ruin_base {
            &self.ruin_base_values
        } else {
            &self.working_values
        };

        self.hot_atoms.clear();
        self.cross_hot_atoms.clear();
        self.epoch_score.fill(0.0);
        self.cross_epoch_score.fill(0.0);
        self.var_score.fill(0.0);

        for (a_idx, atom) in obj_index.atoms.iter().enumerate() {
            let val = match atom.node {
                NodeId::Base(b) => base_values[b.index()],
                NodeId::Extra(e) => extra_values[e.index()],
            };
            let raw_cost = atom.eff_weight * (val as f64);
            let regret = (raw_cost - atom.best_contrib).max(0.0);
            if !regret.is_finite() {
                self.atom_regret[a_idx] = 0.0;
                continue;
            }
            self.atom_regret[a_idx] = regret;
            if regret <= OBJECTIVE_IMPROVEMENT_EPS {
                continue;
            }

            let vars = obj_index.atom_vars(a_idx);
            let mut free_v_count = 0usize;
            for &v in vars {
                if !root_fixed_mask[v.index()] {
                    free_v_count += 1;
                }
            }
            if free_v_count == 0 {
                continue;
            }

            self.hot_atoms.push(a_idx as u32);
            let per_var = regret / (free_v_count as f64);
            for &v in vars {
                let idx = v.index();
                if !root_fixed_mask[idx] {
                    self.var_score[idx] += per_var;
                }
            }

            let epochs = obj_index.atom_epochs(a_idx);
            if !epochs.is_empty() {
                let per_ep = regret / (epochs.len() as f64);
                for &ep_u32 in epochs {
                    self.epoch_score[ep_u32 as usize] += per_ep;
                }
                if atom.max_epoch.saturating_sub(atom.min_epoch) >= 2 {
                    self.cross_hot_atoms.push(a_idx as u32);
                    for &ep_u32 in epochs {
                        self.cross_epoch_score[ep_u32 as usize] += per_ep;
                    }
                }
            }
        }
    }

    /// Select the next destroy operator by adaptive ALNS roulette over eligible operators.
    pub fn select_destroy_operator(&self, rng: &mut Prng) -> DestroyKind {
        let w0 = self.op_weights[DestroyKind::EpochWindow.index()];
        let w1 = self.op_weights[DestroyKind::HotspotCluster.index()];
        let w2 = if self.free_epochs.len() >= 3 {
            self.op_weights[DestroyKind::DistantEpochPair.index()]
        } else {
            0.0
        };
        let total = w0 + w1 + w2;
        if !total.is_finite() || total <= 0.0 {
            return DestroyKind::EpochWindow;
        }
        let r = rng.next_f64_unit() * total;
        if r < w0 {
            DestroyKind::EpochWindow
        } else if r < w0 + w1 {
            DestroyKind::HotspotCluster
        } else if w2 > 0.0 {
            DestroyKind::DistantEpochPair
        } else {
            DestroyKind::HotspotCluster
        }
    }

    /// Populate `self.free_mask` using the chosen destroy operator and return the
    /// exact number of freed non-root-fixed base variables.
    pub fn destroy(
        &mut self,
        kind: DestroyKind,
        compiled: &CompiledProblem,
        obj_index: &ObjectiveIndex,
        root_fixed_mask: &[bool],
        rng: &mut Prng,
    ) -> usize {
        self.free_mask.fill(false);
        if self.free_epochs.is_empty() || self.total_free_vars == 0 {
            return 0;
        }
        match kind {
            DestroyKind::EpochWindow => self.destroy_epoch_window(compiled, root_fixed_mask, rng),
            DestroyKind::HotspotCluster => {
                self.destroy_hotspot_cluster(compiled, obj_index, root_fixed_mask, rng)
            }
            DestroyKind::DistantEpochPair => {
                self.destroy_distant_epoch_pair(compiled, obj_index, root_fixed_mask, rng)
            }
        }
    }

    /// Operator 1: destroy a contiguous window of `window_len` free epochs biased by
    /// `epoch_score` (with uniform 10% floor), or a weighted variable subset in the
    /// single-epoch case.
    pub fn destroy_epoch_window(
        &mut self,
        compiled: &CompiledProblem,
        root_fixed_mask: &[bool],
        rng: &mut Prng,
    ) -> usize {
        self.free_mask.fill(false);
        if self.free_epochs.is_empty() || self.total_free_vars == 0 {
            return 0;
        }
        if self.free_epochs.len() == 1 {
            return self.destroy_weighted_var_subset(rng);
        }

        self.destroy_contiguous_epoch_window(self.window_len, compiled, root_fixed_mask, rng)
    }

    /// Level-2 Large Ruin operator: destroys 25–35% of `free_epochs` via either a large
    /// contiguous hot window (Motif A) or 2–3 disjoint hot blocks (Motif B, when
    /// `free_epochs.len() >= 6`), with a ~35% weighted variable subset fallback in the
    /// single-epoch case (zero heap allocations).
    pub fn destroy_large_ruin(
        &mut self,
        compiled: &CompiledProblem,
        root_fixed_mask: &[bool],
        rng: &mut Prng,
    ) -> usize {
        self.free_mask.fill(false);
        if self.free_epochs.is_empty() || self.total_free_vars == 0 {
            return 0;
        }
        if self.free_epochs.len() == 1 {
            let n = self.free_vars.len();
            if n == 0 {
                return 0;
            }
            if n == 1 {
                self.free_mask[self.free_vars[0].index()] = true;
                return 1;
            }
            let target = (n * 35).div_ceil(100).clamp(1, n - 1);
            return self.destroy_weighted_var_subset_target(target, rng);
        }

        let n_ep = self.free_epochs.len();
        let frac = 0.25 + 0.10 * rng.next_f64_unit();
        let raw_k = ((n_ep as f64) * frac).round() as usize;
        let upper_k = (n_ep / 2).max(4).min(n_ep);
        let lower_k = 3usize.max(self.window_len + 1).min(upper_k);
        let k = raw_k.clamp(lower_k, upper_k);

        if n_ep >= 6 && rng.next_f64_unit() < 0.50 {
            self.destroy_large_disjoint_blocks(k, compiled, root_fixed_mask, rng)
        } else {
            self.destroy_contiguous_epoch_window(k, compiled, root_fixed_mask, rng)
        }
    }

    /// Destroy a contiguous window of `k` free epochs biased by `epoch_score`
    /// (zero heap allocations). Caller must have cleared `self.free_mask`.
    fn destroy_contiguous_epoch_window(
        &mut self,
        k: usize,
        compiled: &CompiledProblem,
        root_fixed_mask: &[bool],
        rng: &mut Prng,
    ) -> usize {
        let n_ep = self.free_epochs.len();
        let k = k.clamp(1, n_ep);
        let num_windows = n_ep - k + 1;

        // Pass 1: total raw window score for mean & uniform floor (zero alloc).
        let mut total_raw = 0.0f64;
        for w_idx in 0..num_windows {
            let mut s = 0.0f64;
            for &ep in &self.free_epochs[w_idx..w_idx + k] {
                s += self.epoch_score[ep];
            }
            total_raw += s;
        }
        let mean_window_score = total_raw / (num_windows as f64);
        let floor = (mean_window_score * 0.10).max(1e-6);
        let total_weight = total_raw + floor * (num_windows as f64);

        // Pass 2: deterministic weighted roulette.
        let mut r = rng.next_f64_unit() * total_weight;
        let mut chosen_w = num_windows - 1;
        for w_idx in 0..num_windows {
            let mut s = 0.0f64;
            for &ep in &self.free_epochs[w_idx..w_idx + k] {
                s += self.epoch_score[ep];
            }
            let w = s + floor;
            if r < w {
                chosen_w = w_idx;
                break;
            }
            r -= w;
        }

        let mut freed = 0usize;
        for idx in chosen_w..chosen_w + k {
            let ep = self.free_epochs[idx];
            freed += self.free_epoch_vars(compiled, root_fixed_mask, ep);
        }
        freed
    }

    /// Motif B of Large Ruin: select 2–3 disjoint hot blocks totaling `target_epochs` free
    /// epochs using preallocated `self.epoch_selected` scratch (zero heap allocations),
    /// with a fallback pass if remaining unselected epochs become fragmented.
    fn destroy_large_disjoint_blocks(
        &mut self,
        target_epochs: usize,
        compiled: &CompiledProblem,
        root_fixed_mask: &[bool],
        rng: &mut Prng,
    ) -> usize {
        let n_ep = self.free_epochs.len();
        debug_assert_eq!(self.epoch_selected.len(), n_ep);
        let target_epochs = target_epochs.clamp(1, n_ep);
        self.epoch_selected.fill(false);

        let num_blocks = if target_epochs >= 6 && n_ep >= 9 && rng.next_f64_unit() < 0.50 {
            3usize
        } else {
            2usize
        };

        let mut selected_count = 0usize;
        for b in 0..num_blocks {
            if selected_count >= target_epochs {
                break;
            }
            let rem_blocks = num_blocks - b;
            let rem_epochs = target_epochs - selected_count;
            let desired_len = rem_epochs.div_ceil(rem_blocks).max(1);

            // Try desired_len down to 1 while preserving >= 1 unselected gap epoch between blocks.
            let mut placed = false;
            for try_len in (1..=desired_len).rev() {
                if try_len > n_ep {
                    continue;
                }
                let num_starts = n_ep - try_len + 1;
                let mut valid_count = 0usize;
                let mut total_raw = 0.0f64;

                for s in 0..num_starts {
                    if self.is_disjoint_block_valid(s, try_len) {
                        let mut score = 0.0f64;
                        for &ep in &self.free_epochs[s..s + try_len] {
                            score += self.epoch_score[ep];
                        }
                        total_raw += score;
                        valid_count += 1;
                    }
                }
                if valid_count == 0 {
                    continue;
                }

                let mean = total_raw / (valid_count as f64);
                let floor = (mean * 0.10).max(1e-6);
                let total_weight = total_raw + floor * (valid_count as f64);
                let mut r = rng.next_f64_unit() * total_weight;
                let mut chosen_s = 0usize;
                for s in 0..num_starts {
                    if self.is_disjoint_block_valid(s, try_len) {
                        let mut score = 0.0f64;
                        for &ep in &self.free_epochs[s..s + try_len] {
                            score += self.epoch_score[ep];
                        }
                        chosen_s = s;
                        let w = score + floor;
                        if r < w {
                            break;
                        }
                        r -= w;
                    }
                }

                for p in chosen_s..chosen_s + try_len {
                    self.epoch_selected[p] = true;
                }
                selected_count += try_len;
                placed = true;
                break;
            }
            if !placed {
                break;
            }
        }

        // Fallback pass if fragmented space prevented reaching `target_epochs`:
        // prefer isolated unselected epochs first, then any remaining unselected epoch.
        while selected_count < target_epochs {
            let mut prefer_isolated = false;
            for p in 0..n_ep {
                if self.is_disjoint_block_valid(p, 1) {
                    prefer_isolated = true;
                    break;
                }
            }

            let mut valid_count = 0usize;
            let mut total_raw = 0.0f64;
            for p in 0..n_ep {
                let ok = if prefer_isolated {
                    self.is_disjoint_block_valid(p, 1)
                } else {
                    !self.epoch_selected[p]
                };
                if ok {
                    total_raw += self.epoch_score[self.free_epochs[p]];
                    valid_count += 1;
                }
            }
            if valid_count == 0 {
                break;
            }

            let mean = total_raw / (valid_count as f64);
            let floor = (mean * 0.10).max(1e-6);
            let total_weight = total_raw + floor * (valid_count as f64);
            let mut r = rng.next_f64_unit() * total_weight;
            let mut chosen_p = 0usize;
            for p in 0..n_ep {
                let ok = if prefer_isolated {
                    self.is_disjoint_block_valid(p, 1)
                } else {
                    !self.epoch_selected[p]
                };
                if ok {
                    chosen_p = p;
                    let w = self.epoch_score[self.free_epochs[p]] + floor;
                    if r < w {
                        break;
                    }
                    r -= w;
                }
            }
            self.epoch_selected[chosen_p] = true;
            selected_count += 1;
        }

        let mut freed = 0usize;
        for pos in 0..n_ep {
            if self.epoch_selected[pos] {
                let ep = self.free_epochs[pos];
                freed += self.free_epoch_vars(compiled, root_fixed_mask, ep);
            }
        }
        freed
    }

    #[inline]
    fn is_disjoint_block_valid(&self, start: usize, len: usize) -> bool {
        let end = start + len;
        if start > 0 && self.epoch_selected[start - 1] {
            return false;
        }
        if end < self.epoch_selected.len() && self.epoch_selected[end] {
            return false;
        }
        for p in start..end {
            if self.epoch_selected[p] {
                return false;
            }
        }
        true
    }

    /// Single-epoch fallback for `destroy_epoch_window`: frees a strict weighted subset
    /// of `self.free_vars` using a zero-allocation stack tournament.
    fn destroy_weighted_var_subset(&mut self, rng: &mut Prng) -> usize {
        let n = self.free_vars.len();
        if n == 0 {
            return 0;
        }
        if n == 1 {
            self.free_mask[self.free_vars[0].index()] = true;
            return 1;
        }

        // Panic-free clamping for all n >= 2 (guarantees 1 <= target < n).
        let max_target = n - 1;
        let min_target = 2.min(max_target);
        let upper_target = (n * 2 / 3).clamp(min_target, max_target);
        let target = if n <= 2 {
            1
        } else {
            self.cluster_target_vars.clamp(min_target, upper_target)
        };

        self.destroy_weighted_var_subset_target(target, rng)
    }

    /// Free `target` variables from `self.free_vars` biased by `self.var_score`
    /// using a zero-allocation stack tournament.
    fn destroy_weighted_var_subset_target(&mut self, target: usize, rng: &mut Prng) -> usize {
        let n = self.free_vars.len();
        let target = target.min(n);
        if target == 0 {
            return 0;
        }

        let mut sum_score = 0.0f64;
        for &v in &self.free_vars {
            sum_score += self.var_score[v.index()];
        }
        let floor = ((sum_score / (n as f64)) * 0.10).max(1e-6);

        const TOURNAMENT_K: usize = 4;
        let mut freed = 0usize;
        while freed < target {
            let mut cand = [(PropNodeId::new(0), 0.0f64); TOURNAMENT_K];
            let mut cand_len = 0usize;

            // Random stack tournament probes.
            for _ in 0..(TOURNAMENT_K * 2) {
                if cand_len == TOURNAMENT_K {
                    break;
                }
                let v = self.free_vars[rng.gen_range_usize(n)];
                let idx = v.index();
                if self.free_mask[idx] {
                    continue;
                }
                if cand[..cand_len].iter().any(|&(c, _)| c == v) {
                    continue;
                }
                cand[cand_len] = (v, self.var_score[idx] + floor);
                cand_len += 1;
            }

            // Dense-regime fallback: cyclic scan from random offset (guaranteed to find >= 1).
            if cand_len == 0 {
                let start = rng.gen_range_usize(n);
                for off in 0..n {
                    let v = self.free_vars[(start + off) % n];
                    let idx = v.index();
                    if !self.free_mask[idx] {
                        cand[cand_len] = (v, self.var_score[idx] + floor);
                        cand_len += 1;
                        if cand_len == TOURNAMENT_K {
                            break;
                        }
                    }
                }
            }

            if cand_len == 0 {
                break;
            }

            // Weighted roulette over the stack tournament candidates.
            let mut total_w = 0.0f64;
            for &(_, w) in &cand[..cand_len] {
                total_w += w;
            }
            let mut r = rng.next_f64_unit() * total_w;
            let mut chosen = cand[cand_len - 1].0;
            for &(v, w) in &cand[..cand_len] {
                if r < w {
                    chosen = v;
                    break;
                }
                r -= w;
            }

            self.free_mask[chosen.index()] = true;
            freed += 1;
        }
        freed
    }

    /// Operator 2: destroy a constraint-coupled cluster around penalized objective atoms
    /// using 2-phase demand (`coeff < 0`) + active capacity/mutex (`coeff > 0`) + short mixed
    /// constraint expansion (including 1-hop `BoolOr`/`BoolAnd`/`BoolDot` extra indirection)
    /// to uncover feasible ejection chains even at 0% slack.
    pub fn destroy_hotspot_cluster(
        &mut self,
        compiled: &CompiledProblem,
        obj_index: &ObjectiveIndex,
        root_fixed_mask: &[bool],
        rng: &mut Prng,
    ) -> usize {
        self.free_mask.fill(false);
        if self.free_epochs.is_empty() || self.total_free_vars == 0 {
            return 0;
        }

        let min_c = MIN_CLUSTER_VARS.min(self.total_free_vars);
        let max_c = MAX_CLUSTER_VARS.min(self.total_free_vars);
        let target = self.cluster_target_vars.clamp(min_c, max_c);
        let stamp = self.next_cluster_gen();
        self.cluster_queue.clear();

        let mut freed = 0usize;
        let half_target = (target / 2).max(1);

        for seed_round in 0..3 {
            if freed >= target
                || (seed_round > 0 && (freed >= half_target || self.hot_atoms.is_empty()))
            {
                break;
            }

            let before_seed = freed;
            if !self.hot_atoms.is_empty() {
                // Up to 3 attempts on secondary seeds to pick an atom with unseen free vars.
                let attempts = if seed_round == 0 { 1 } else { 3 };
                for _ in 0..attempts {
                    if let Some(a_idx) = self.pick_weighted_atom(&self.hot_atoms, rng) {
                        let seed_cap = (freed + half_target).min(target);
                        self.enqueue_atom_seed_vars(
                            compiled,
                            obj_index.atom_vars(a_idx),
                            root_fixed_mask,
                            stamp,
                            &mut freed,
                            seed_cap,
                            rng,
                        );
                        if freed > before_seed {
                            break;
                        }
                    }
                }
            } else if seed_round == 0 {
                let v = self.free_vars[rng.gen_range_usize(self.free_vars.len())];
                self.try_free_and_enqueue(v, root_fixed_mask, stamp, &mut freed, target);
            }

            // 2-phase coupled BFS expansion from queued base variables.
            while freed < target {
                let Some(v) = self.cluster_queue.pop_front() else {
                    break;
                };

                // Phase 1: demand / negative-coefficient constraints (direct + 1-hop bool extras).
                self.expand_incident_constraints(
                    compiled,
                    v,
                    true,
                    root_fixed_mask,
                    stamp,
                    &mut freed,
                    target,
                );
                if freed >= target {
                    break;
                }

                // Phase 2: capacity / mutex / positive-coefficient constraints (direct + 1-hop bool extras).
                self.expand_incident_constraints(
                    compiled,
                    v,
                    false,
                    root_fixed_mask,
                    stamp,
                    &mut freed,
                    target,
                );
            }
        }

        freed
    }

    /// Operator 3: destroy two non-adjacent epochs `(e1, e2)` (`|e1 - e2| >= 2`) biased by
    /// cross-epoch objective hotspots, expanding in `free_epochs`-index space with tail
    /// clamping and automatic `w = 2 -> 1` size guard. Falls back to `destroy_epoch_window`
    /// if `free_epochs.len() < 3`.
    pub fn destroy_distant_epoch_pair(
        &mut self,
        compiled: &CompiledProblem,
        obj_index: &ObjectiveIndex,
        root_fixed_mask: &[bool],
        rng: &mut Prng,
    ) -> usize {
        self.free_mask.fill(false);
        if self.free_epochs.is_empty() || self.total_free_vars == 0 {
            return 0;
        }
        if self.free_epochs.len() < 3 {
            return self.destroy_epoch_window(compiled, root_fixed_mask, rng);
        }

        // Path A (75% when cross-epoch hotspots exist): pick (e1, e2) from a hot cross-epoch atom.
        let pair_from_atom = if !self.cross_hot_atoms.is_empty() && rng.next_f64_unit() < 0.75 {
            self.pick_distant_pair_from_cross_atom(compiled, obj_index, root_fixed_mask, rng)
        } else {
            None
        };

        // Path B (25% or fallback): pick (e1, e2) from free_epochs with O(1) partner-existence check.
        let (e1, e2) = pair_from_atom.unwrap_or_else(|| self.pick_distant_pair_from_scores(rng));

        let pos1 = self.epoch_to_free_pos[e1].expect("e1 must belong to free_epochs");
        let pos2 = self.epoch_to_free_pos[e2].expect("e2 must belong to free_epochs");
        let len = self.free_epochs.len();
        let mut w = self.pair_half_width.clamp(1, 2).min(len);

        // Downgrade w = 2 -> 1 if combined deduplicated freed vars would exceed cap.
        if w == 2 {
            let s1 = pos1.min(len - 2);
            let s2 = pos2.min(len - 2);
            let mut planned = 0usize;
            for p in s1..s1 + 2 {
                planned += count_free_vars_in_epoch(compiled, root_fixed_mask, self.free_epochs[p]);
            }
            for p in s2..s2 + 2 {
                if !(s1..s1 + 2).contains(&p) {
                    planned +=
                        count_free_vars_in_epoch(compiled, root_fixed_mask, self.free_epochs[p]);
                }
            }
            let cap = MAX_CLUSTER_VARS.max(self.total_free_vars / 3);
            if planned > cap {
                w = 1;
            }
        }

        let start1 = pos1.min(len - w);
        let start2 = pos2.min(len - w);
        let mut freed = 0usize;
        for p in start1..start1 + w {
            let ep = self.free_epochs[p];
            freed += self.free_epoch_vars(compiled, root_fixed_mask, ep);
        }
        for p in start2..start2 + w {
            let ep = self.free_epochs[p];
            freed += self.free_epoch_vars(compiled, root_fixed_mask, ep);
        }
        freed
    }

    /// Populate `self.perturb_vars` with up to 2 highest-`var_score` free variables currently
    /// marked in `self.free_mask` (with gentle random tie-breaking). Active on odd iterations
    /// (`(lns_iter & 1) == 1`) or immediately after a non-improving/duplicate iteration.
    pub fn select_hotspot_perturb_vars(
        &mut self,
        lns_iter: u64,
        root_fixed_mask: &[bool],
        rng: &mut Prng,
    ) -> &[PropNodeId] {
        self.perturb_vars.clear();
        if (lns_iter & 1) == 0 && !self.last_was_same_solution {
            return &self.perturb_vars;
        }
        if self.total_free_vars == 0 {
            return &self.perturb_vars;
        }

        let mut best1: Option<(PropNodeId, f64)> = None;
        let mut best2: Option<(PropNodeId, f64)> = None;
        let mut freed_count = 0usize;

        for &v in &self.free_vars {
            let idx = v.index();
            if !self.free_mask[idx] || root_fixed_mask[idx] {
                continue;
            }
            freed_count += 1;
            let score = self.var_score[idx];
            if score <= OBJECTIVE_IMPROVEMENT_EPS {
                continue;
            }
            let key = score * (1.0 + 0.05 * rng.next_f64_unit());
            if best1.is_none_or(|(_, k)| key > k) {
                best2 = best1;
                best1 = Some((v, key));
            } else if best2.is_none_or(|(_, k)| key > k) {
                best2 = Some((v, key));
            }
        }

        if let Some((v1, _)) = best1 {
            self.perturb_vars.push(v1);
            if let Some((v2, _)) = best2 {
                self.perturb_vars.push(v2);
            }
        } else if self.last_was_same_solution && freed_count > 0 {
            // Plateau / zero-score neighborhood after duplicate solution: perturb 1 random freed var.
            let target_ord = rng.gen_range_usize(freed_count);
            let mut seen = 0usize;
            for &v in &self.free_vars {
                let idx = v.index();
                if self.free_mask[idx] && !root_fixed_mask[idx] {
                    if seen == target_ord {
                        self.perturb_vars.push(v);
                        break;
                    }
                    seen += 1;
                }
            }
        }

        &self.perturb_vars
    }

    /// Returns `true` when Level-1 local LNS has stagnated and should escalate to
    /// Level-2 Large Ruin (or Level-3 constructive escape).
    #[inline]
    pub fn is_locally_stagnant(&self) -> bool {
        self.working_stagnant_iters >= LNS_LARGE_RUIN_STAGNANT_ITERS
            || self.best_stagnant_iters >= LNS_LOCAL_BEST_STAGNANT_CAP
    }

    /// Returns `true` when Level-1 local LNS is stagnant AND `LNS_LARGE_RUINS_BEFORE_ESCAPE`
    /// consecutive Large Ruins have already failed to beat global `best_solution`.
    #[inline]
    pub fn should_escape_constructive(&self) -> bool {
        self.is_locally_stagnant()
            && self.consecutive_failed_large_ruins >= LNS_LARGE_RUINS_BEFORE_ESCAPE
    }

    /// Update Level-2/Level-3 stagnation counters after a Large Ruin attempt without
    /// mutating ALNS `op_weights` or local adaptive operator sizes.
    pub fn record_large_ruin_outcome(&mut self, outcome: RepairOutcome) {
        match outcome {
            RepairOutcome::Stopped => {}
            RepairOutcome::ImprovedBest => {
                self.best_stagnant_iters = 0;
                self.working_stagnant_iters = 0;
                self.consecutive_failed_large_ruins = 0;
                self.last_was_same_solution = false;
            }
            RepairOutcome::AcceptedBasinJump
            | RepairOutcome::ImprovedWorking
            | RepairOutcome::AcceptedSideways => {
                self.consecutive_failed_large_ruins += 1;
                self.best_stagnant_iters = 0;
                self.working_stagnant_iters = 0;
                self.last_was_same_solution = false;
            }
            RepairOutcome::NoImprovement { .. } => {
                self.consecutive_failed_large_ruins += 1;
                self.last_was_same_solution = true;
            }
            RepairOutcome::BudgetExhausted => {
                self.consecutive_failed_large_ruins += 1;
                self.last_was_same_solution = false;
            }
        }
    }

    /// Update ALNS operator weights, adaptive neighborhood sizes, stagnation counters, and
    /// half-stagnation working-solution reset after a single repair attempt.
    ///
    /// Returns immediately without mutating state on [`RepairOutcome::Stopped`] or
    /// [`RepairOutcome::AcceptedBasinJump`].
    pub fn record_outcome(
        &mut self,
        op: DestroyKind,
        outcome: RepairOutcome,
        best_values: &[i64],
        best_objective: f64,
    ) {
        if matches!(
            outcome,
            RepairOutcome::Stopped | RepairOutcome::AcceptedBasinJump
        ) {
            return;
        }

        for w in &mut self.op_weights {
            *w = (*w * ALNS_DECAY).max(ALNS_MIN_WEIGHT);
        }

        let op_idx = op.index();
        match outcome {
            RepairOutcome::Stopped | RepairOutcome::AcceptedBasinJump => unreachable!(),
            RepairOutcome::ImprovedBest => {
                self.op_weights[op_idx] =
                    (self.op_weights[op_idx] + ALNS_REWARD_BEST).min(ALNS_MAX_WEIGHT);
                self.best_stagnant_iters = 0;
                self.working_stagnant_iters = 0;
                self.consecutive_failed_large_ruins = 0;
                self.last_was_same_solution = false;
            }
            RepairOutcome::ImprovedWorking => {
                self.op_weights[op_idx] =
                    (self.op_weights[op_idx] + ALNS_REWARD_WORKING).min(ALNS_MAX_WEIGHT);
                self.best_stagnant_iters += 1;
                self.working_stagnant_iters = 0;
                self.last_was_same_solution = false;
            }
            RepairOutcome::AcceptedSideways => {
                self.op_weights[op_idx] =
                    (self.op_weights[op_idx] + ALNS_REWARD_SIDEWAYS).min(ALNS_MAX_WEIGHT);
                self.best_stagnant_iters += 1;
                self.working_stagnant_iters += 1;
                self.last_was_same_solution = false;
            }
            RepairOutcome::NoImprovement { locally_exhausted } => {
                self.best_stagnant_iters += 1;
                self.working_stagnant_iters += 1;
                self.last_was_same_solution = true;
                if locally_exhausted {
                    self.grow_operator_size(op);
                }
            }
            RepairOutcome::BudgetExhausted => {
                self.best_stagnant_iters += 1;
                self.working_stagnant_iters += 1;
                self.last_was_same_solution = false;
                self.shrink_operator_size(op);
            }
        }

        if self.working_stagnant_iters >= LNS_STAGNANT_HALF_RESET
            && self.working_objective > best_objective + OBJECTIVE_IMPROVEMENT_EPS
        {
            debug_assert_eq!(best_values.len(), self.working_values.len());
            self.working_values.copy_from_slice(best_values);
            self.working_objective = best_objective;
            self.working_stagnant_iters = 0;
            self.hotspots_dirty = true;
        }
    }

    // -------------------------------------------------------------------------
    // Internal zero-allocation helpers
    // -------------------------------------------------------------------------

    #[inline]
    fn next_cluster_gen(&mut self) -> u32 {
        if self.cluster_gen == u32::MAX {
            self.cluster_seen_gen.fill(0);
            self.cluster_gen = 1;
        } else {
            self.cluster_gen += 1;
        }
        self.cluster_gen
    }

    #[inline]
    fn free_epoch_vars(
        &mut self,
        compiled: &CompiledProblem,
        root_fixed_mask: &[bool],
        ep: usize,
    ) -> usize {
        let mut count = 0usize;
        for &v in &compiled.epochs[ep].vars {
            let idx = v.index();
            if !root_fixed_mask[idx] && !self.free_mask[idx] {
                self.free_mask[idx] = true;
                count += 1;
            }
        }
        count
    }

    #[inline]
    fn try_free_and_enqueue(
        &mut self,
        node: PropNodeId,
        root_fixed_mask: &[bool],
        stamp: u32,
        freed: &mut usize,
        cap: usize,
    ) -> bool {
        if *freed >= cap {
            return false;
        }
        let idx = node.index();
        if root_fixed_mask[idx] || self.cluster_seen_gen[idx] == stamp {
            return false;
        }
        self.cluster_seen_gen[idx] = stamp;
        if !self.free_mask[idx] {
            self.free_mask[idx] = true;
            *freed += 1;
        }
        self.cluster_queue.push_back(node);
        true
    }

    fn pick_weighted_atom(&self, atoms: &[u32], rng: &mut Prng) -> Option<usize> {
        if atoms.is_empty() {
            return None;
        }
        let mut total = 0.0f64;
        for &a in atoms {
            total += self.atom_regret[a as usize];
        }
        if !total.is_finite() || total <= 0.0 {
            let idx = rng.gen_range_usize(atoms.len());
            return Some(atoms[idx] as usize);
        }
        let mut r = rng.next_f64_unit() * total;
        let mut chosen = *atoms.last().unwrap() as usize;
        for &a in atoms {
            let w = self.atom_regret[a as usize];
            if r < w {
                chosen = a as usize;
                break;
            }
            r -= w;
        }
        Some(chosen)
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue_atom_seed_vars(
        &mut self,
        compiled: &CompiledProblem,
        vars: &[PropNodeId],
        root_fixed_mask: &[bool],
        stamp: u32,
        freed: &mut usize,
        cap: usize,
        rng: &mut Prng,
    ) {
        if vars.is_empty() || *freed >= cap {
            return;
        }
        let start = rng.gen_range_usize(vars.len());
        // Pass 1: active variables above their initial lower bound.
        for off in 0..vars.len() {
            if *freed >= cap {
                return;
            }
            let v = vars[(start + off) % vars.len()];
            let idx = v.index();
            if self.working_values[idx] > compiled.init_lb[idx] {
                self.try_free_and_enqueue(v, root_fixed_mask, stamp, freed, cap);
            }
        }
        // Pass 2: remaining variables in the atom footprint up to `cap`.
        for off in 0..vars.len() {
            if *freed >= cap {
                return;
            }
            let v = vars[(start + off) % vars.len()];
            self.try_free_and_enqueue(v, root_fixed_mask, stamp, freed, cap);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn expand_incident_constraints(
        &mut self,
        compiled: &CompiledProblem,
        v: PropNodeId,
        demand_phase: bool,
        root_fixed_mask: &[bool],
        stamp: u32,
        freed: &mut usize,
        target: usize,
    ) {
        // 1. Direct constraints on base variable `v`.
        for &(c, coeff) in compiled.node_constraints(v) {
            if *freed >= target {
                return;
            }
            if coeff == 0 || (demand_phase && coeff > 0) || (!demand_phase && coeff < 0) {
                continue;
            }
            self.expand_constraint(compiled, c, root_fixed_mask, stamp, freed, target);
        }

        // 2. 1-hop forward boolean extras (`BoolOr` / `BoolAnd` / `BoolDot`) -> their constraints.
        for &extra_idx in compiled.node_fwd_extras(v) {
            if *freed >= target {
                return;
            }
            if !matches!(
                compiled.extra_defs[extra_idx.index()],
                PropExtraDef::BoolOr { .. }
                    | PropExtraDef::BoolAnd { .. }
                    | PropExtraDef::BoolDot { .. }
            ) {
                continue;
            }
            let z = compiled.extra_node(extra_idx);
            for &(c, coeff) in compiled.node_constraints(z) {
                if *freed >= target {
                    return;
                }
                if coeff == 0 || (demand_phase && coeff > 0) || (!demand_phase && coeff < 0) {
                    continue;
                }
                self.expand_constraint(compiled, c, root_fixed_mask, stamp, freed, target);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn expand_constraint(
        &mut self,
        compiled: &CompiledProblem,
        c: ConstraintIdx,
        root_fixed_mask: &[bool],
        stamp: u32,
        freed: &mut usize,
        target: usize,
    ) {
        if *freed >= target
            || (compiled.constraints[c.index()].terms_len as usize) > MAX_COUPLED_CONSTRAINT_ARITY
        {
            return;
        }

        let mut has_pos = false;
        let mut has_neg = false;
        for &(_, term_coeff) in compiled.constraint_terms(c) {
            if term_coeff > 0 {
                has_pos = true;
            } else if term_coeff < 0 {
                has_neg = true;
            }
        }

        if !has_pos {
            // Pure demand constraint (all coeff < 0): free & enqueue all base alternatives.
            for_each_constraint_base_var(compiled, c, |b| {
                self.try_free_and_enqueue(b, root_fixed_mask, stamp, freed, target);
            });
        } else if !has_neg {
            // Pure capacity / mutex constraint (all coeff > 0): free & enqueue active blockers.
            for_each_constraint_base_var(compiled, c, |b| {
                let idx = b.index();
                if self.working_values[idx] > compiled.init_lb[idx] {
                    self.try_free_and_enqueue(b, root_fixed_mask, stamp, freed, target);
                }
            });
        } else {
            // Short mixed constraint: prioritize active variables, then remaining base variables.
            for_each_constraint_base_var(compiled, c, |b| {
                let idx = b.index();
                if self.working_values[idx] > compiled.init_lb[idx] {
                    self.try_free_and_enqueue(b, root_fixed_mask, stamp, freed, target);
                }
            });
            for_each_constraint_base_var(compiled, c, |b| {
                self.try_free_and_enqueue(b, root_fixed_mask, stamp, freed, target);
            });
        }
    }

    fn pick_distant_pair_from_cross_atom(
        &self,
        compiled: &CompiledProblem,
        obj_index: &ObjectiveIndex,
        root_fixed_mask: &[bool],
        rng: &mut Prng,
    ) -> Option<(usize, usize)> {
        let a_idx = self.pick_weighted_atom(&self.cross_hot_atoms, rng)?;
        let ep_list = obj_index.atom_epochs(a_idx);

        // Find min and max free epochs touched by this atom (atom_epochs is sorted ascending).
        let mut min_ep: Option<usize> = None;
        let mut max_ep: usize = 0;
        for &ep_u32 in ep_list {
            let ep = ep_u32 as usize;
            if self.epoch_to_free_pos[ep].is_some() {
                if min_ep.is_none() {
                    min_ep = Some(ep);
                }
                max_ep = ep;
            }
        }
        let min_ep = min_ep?;
        if max_ep.abs_diff(min_ep) < 2 {
            return None;
        }

        // Choose e1 among valid epochs (having >= 1 partner in ep_list ∩ free_epochs at dist >= 2),
        // strongly biased toward epochs where this atom has an active free variable.
        let atom_vars = obj_index.atom_vars(a_idx);
        let mut active_count = 0usize;
        for &v in atom_vars {
            let idx = v.index();
            if !root_fixed_mask[idx] && self.working_values[idx] > compiled.init_lb[idx] {
                let ep = compiled.var_epoch[idx];
                if self.epoch_to_free_pos[ep].is_some()
                    && (ep.abs_diff(min_ep) >= 2 || ep.abs_diff(max_ep) >= 2)
                {
                    active_count += 1;
                }
            }
        }

        let mut e1_opt: Option<usize> = None;
        if active_count > 0 && rng.next_f64_unit() < 0.75 {
            let pick = rng.gen_range_usize(active_count);
            let mut seen = 0usize;
            for &v in atom_vars {
                let idx = v.index();
                if !root_fixed_mask[idx] && self.working_values[idx] > compiled.init_lb[idx] {
                    let ep = compiled.var_epoch[idx];
                    if self.epoch_to_free_pos[ep].is_some()
                        && (ep.abs_diff(min_ep) >= 2 || ep.abs_diff(max_ep) >= 2)
                    {
                        if seen == pick {
                            e1_opt = Some(ep);
                            break;
                        }
                        seen += 1;
                    }
                }
            }
        }

        let e1 = match e1_opt {
            Some(ep) => ep,
            None => {
                // Weighted roulette over all valid epochs in ep_list ∩ free_epochs.
                let mut sum_s = 0.0f64;
                let mut count = 0usize;
                for &ep_u32 in ep_list {
                    let ep = ep_u32 as usize;
                    if self.epoch_to_free_pos[ep].is_some()
                        && (ep.abs_diff(min_ep) >= 2 || ep.abs_diff(max_ep) >= 2)
                    {
                        sum_s += self.cross_epoch_score[ep] + 0.25 * self.epoch_score[ep];
                        count += 1;
                    }
                }
                if count == 0 {
                    return None;
                }
                let floor = ((sum_s / (count as f64)) * 0.10).max(1e-6);
                let mut r = rng.next_f64_unit() * (sum_s + floor * (count as f64));
                let mut chosen = min_ep;
                for &ep_u32 in ep_list {
                    let ep = ep_u32 as usize;
                    if self.epoch_to_free_pos[ep].is_some()
                        && (ep.abs_diff(min_ep) >= 2 || ep.abs_diff(max_ep) >= 2)
                    {
                        let w = self.cross_epoch_score[ep] + 0.25 * self.epoch_score[ep] + floor;
                        chosen = ep;
                        if r < w {
                            break;
                        }
                        r -= w;
                    }
                }
                chosen
            }
        };

        // Pick e2 among partners in ep_list ∩ free_epochs with |e1 - e2| >= 2.
        let mut sum_s2 = 0.0f64;
        let mut count2 = 0usize;
        let mut last_valid = None;
        for &ep_u32 in ep_list {
            let ep = ep_u32 as usize;
            if self.epoch_to_free_pos[ep].is_some() && ep.abs_diff(e1) >= 2 {
                sum_s2 += self.cross_epoch_score[ep] + 0.25 * self.epoch_score[ep];
                count2 += 1;
                last_valid = Some(ep);
            }
        }
        let mut e2 = last_valid?;
        let floor2 = ((sum_s2 / (count2 as f64)) * 0.10).max(1e-6);
        let mut r2 = rng.next_f64_unit() * (sum_s2 + floor2 * (count2 as f64));
        for &ep_u32 in ep_list {
            let ep = ep_u32 as usize;
            if self.epoch_to_free_pos[ep].is_some() && ep.abs_diff(e1) >= 2 {
                let w = self.cross_epoch_score[ep] + 0.25 * self.epoch_score[ep] + floor2;
                e2 = ep;
                if r2 < w {
                    break;
                }
                r2 -= w;
            }
        }

        Some((e1, e2))
    }

    fn pick_distant_pair_from_scores(&self, rng: &mut Prng) -> (usize, usize) {
        let first_ep = self.free_epochs[0];
        let last_ep = *self.free_epochs.last().unwrap();

        // Pass 1: eligible e1 with O(1) partner-existence check (excludes middle epoch when len == 3).
        let mut sum_s1 = 0.0f64;
        let mut count1 = 0usize;
        for &ep in &self.free_epochs {
            if ep.abs_diff(first_ep) >= 2 || ep.abs_diff(last_ep) >= 2 {
                sum_s1 += self.cross_epoch_score[ep] + 0.25 * self.epoch_score[ep];
                count1 += 1;
            }
        }
        if count1 == 0 {
            return (first_ep, last_ep);
        }
        let floor1 = ((sum_s1 / (count1 as f64)) * 0.10).max(1e-6);
        let mut r1 = rng.next_f64_unit() * (sum_s1 + floor1 * (count1 as f64));
        let mut e1 = first_ep;
        for &ep in &self.free_epochs {
            if ep.abs_diff(first_ep) >= 2 || ep.abs_diff(last_ep) >= 2 {
                let w = self.cross_epoch_score[ep] + 0.25 * self.epoch_score[ep] + floor1;
                e1 = ep;
                if r1 < w {
                    break;
                }
                r1 -= w;
            }
        }

        // Pass 2: partner e2 with |e1 - e2| >= 2.
        let mut sum_s2 = 0.0f64;
        let mut count2 = 0usize;
        let mut fallback_e2 = None;
        for &ep in &self.free_epochs {
            if ep.abs_diff(e1) >= 2 {
                sum_s2 += self.cross_epoch_score[ep] + 0.25 * self.epoch_score[ep];
                count2 += 1;
                fallback_e2 = Some(ep);
            }
        }
        let Some(mut e2) = fallback_e2 else {
            return (first_ep, last_ep);
        };
        let floor2 = ((sum_s2 / (count2 as f64)) * 0.10).max(1e-6);
        let mut r2 = rng.next_f64_unit() * (sum_s2 + floor2 * (count2 as f64));
        for &ep in &self.free_epochs {
            if ep.abs_diff(e1) >= 2 {
                let w = self.cross_epoch_score[ep] + 0.25 * self.epoch_score[ep] + floor2;
                e2 = ep;
                if r2 < w {
                    break;
                }
                r2 -= w;
            }
        }

        (e1, e2)
    }

    fn grow_operator_size(&mut self, op: DestroyKind) {
        match op {
            DestroyKind::EpochWindow => {
                self.window_len = (self.window_len + 1).min(self.max_window_len);
            }
            DestroyKind::HotspotCluster => {
                let max_cluster = MAX_CLUSTER_VARS.min(self.total_free_vars.max(1));
                let grown = (self.cluster_target_vars * 3 / 2).max(self.cluster_target_vars + 1);
                self.cluster_target_vars = grown.min(max_cluster);
            }
            DestroyKind::DistantEpochPair => {
                self.pair_half_width = 2.min(self.free_epochs.len().max(1));
            }
        }
    }

    fn shrink_operator_size(&mut self, op: DestroyKind) {
        match op {
            DestroyKind::EpochWindow => {
                let min_window = 2.min(self.free_epochs.len().max(1));
                self.window_len = self.window_len.saturating_sub(1).max(min_window);
            }
            DestroyKind::HotspotCluster => {
                let min_cluster = MIN_CLUSTER_VARS.min(self.total_free_vars.max(1));
                self.cluster_target_vars = (self.cluster_target_vars * 2 / 3).max(min_cluster);
            }
            DestroyKind::DistantEpochPair => {
                self.pair_half_width = 1;
            }
        }
    }
}

/// Visit every base variable (`node.index() < compiled.num_base_vars`) referenced by
/// constraint `c`, either directly or at 1-hop backward indirection through a propagated
/// `BoolOr`, `BoolAnd`, or `BoolDot` extra (zero heap allocations).
#[inline]
fn for_each_constraint_base_var(
    compiled: &CompiledProblem,
    c: ConstraintIdx,
    mut f: impl FnMut(PropNodeId),
) {
    for &(u, _) in compiled.constraint_terms(c) {
        if u.index() < compiled.num_base_vars {
            f(u);
        } else if let Some(extra_idx) = compiled.node_as_extra(u) {
            match compiled.extra_defs[extra_idx.index()] {
                PropExtraDef::BoolOr { start, len } | PropExtraDef::BoolAnd { start, len } => {
                    for &lit in compiled.extra_lits(start, len) {
                        if lit.node.index() < compiled.num_base_vars {
                            f(lit.node);
                        }
                    }
                }
                PropExtraDef::BoolDot { start, len } => {
                    for &(a, b) in compiled.extra_pairs(start, len) {
                        if a.node.index() < compiled.num_base_vars {
                            f(a.node);
                        }
                        if b.node.index() < compiled.num_base_vars {
                            f(b.node);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

#[inline]
fn count_free_vars_in_epoch(
    compiled: &CompiledProblem,
    root_fixed_mask: &[bool],
    ep: usize,
) -> usize {
    let mut count = 0usize;
    for &v in &compiled.epochs[ep].vars {
        if !root_fixed_mask[v.index()] {
            count += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use collomatique_model_ir::{
        BoolLit, CompiledEvaluator, ConstraintExpr, EvalScratch, IrBuilder, LinPred,
        ObjectiveWeight, VarKind,
    };

    use crate::types::{Epoch, EpochPlan};

    #[test]
    fn hotspot_scoring_computes_exact_regret_for_positive_negative_and_cross_epoch_atoms() {
        let mut b: IrBuilder<&str, &str, &str, &str> = IrBuilder::new();
        let pos_var = b.declare_base_var("pos_var", VarKind::Bool).unwrap();
        let neg_unchosen = b.declare_base_var("neg_unchosen", VarKind::Bool).unwrap();
        let neg_chosen = b.declare_base_var("neg_chosen", VarKind::Bool).unwrap();
        let fixed_var = b.declare_base_var("fixed_var", VarKind::Bool).unwrap();
        let late_var = b.declare_base_var("late_var", VarKind::Bool).unwrap();

        // Atom 0: positive penalty (+25) on pos_var (epoch 0).
        let e_pos = b.lin_expr([(NodeId::Base(pos_var), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(25), e_pos, "pos");

        // Atom 1: negative knapsack profit (-18) on neg_unchosen (epoch 0).
        let e_nu = b.lin_expr([(NodeId::Base(neg_unchosen), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(-18), e_nu, "neg_u");

        // Atom 2: negative knapsack profit (-14) on neg_chosen (epoch 0).
        let e_nc = b.lin_expr([(NodeId::Base(neg_chosen), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(-14), e_nc, "neg_c");

        // Atom 3: root-fixed penalty (+100) on fixed_var (epoch 1).
        let e_fx = b.lin_expr([(NodeId::Base(fixed_var), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(100), e_fx, "fixed");

        // Atom 4: cross-epoch extra BoolAnd(pos_var [ep 0], late_var [ep 3]) with weight +40.
        let cross_def = b.extra_bool_and([
            BoolLit::Pos(NodeId::Base(pos_var)),
            BoolLit::Pos(NodeId::Base(late_var)),
        ]);
        let cross_extra = b.define_extra("cross", cross_def).unwrap();
        let e_cross = b.lin_expr([(NodeId::Extra(cross_extra), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(40), e_cross, "cross");

        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "e0".to_string(),
                    vars: vec![pos_var, neg_unchosen, neg_chosen],
                    visual_week: Some(0),
                },
                Epoch {
                    label: "e1".to_string(),
                    vars: vec![fixed_var],
                    visual_week: Some(1),
                },
                Epoch {
                    label: "e2".to_string(),
                    vars: vec![],
                    visual_week: Some(2),
                },
                Epoch {
                    label: "e3".to_string(),
                    vars: vec![late_var],
                    visual_week: Some(3),
                },
            ],
        };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut scratch = EvalScratch::new();

        // Values: pos_var=1, neg_unchosen=0, neg_chosen=1, fixed_var=1 (root-fixed), late_var=1.
        let mut values = vec![0i64; compiled.num_base_vars];
        values[pos_var.index()] = 1;
        values[neg_unchosen.index()] = 0;
        values[neg_chosen.index()] = 1;
        values[fixed_var.index()] = 1;
        values[late_var.index()] = 1;

        let mut root_fixed_mask = vec![false; compiled.num_base_vars];
        root_fixed_mask[fixed_var.index()] = true;

        let initial_obj = evaluator.eval_objective(&values, &mut scratch).unwrap();
        let mut lns = LnsState::new(
            &compiled,
            &obj_index,
            &root_fixed_mask,
            &values,
            initial_obj,
        );
        assert!(lns.hotspots_dirty);
        assert_eq!(lns.free_epochs, vec![0, 3]);
        assert_eq!(lns.epoch_to_free_pos, vec![Some(0), None, None, Some(1)]);

        let extras = evaluator
            .eval_extras(&lns.working_values, &mut scratch)
            .unwrap();
        lns.recompute_hotspots(&obj_index, &root_fixed_mask, extras);
        assert!(!lns.hotspots_dirty);

        // Regrets:
        // Atom 0 (pos_var=1, w=+25, best=0): 25.0
        // Atom 1 (neg_unchosen=0, w=-18, best=-18): 18.0
        // Atom 2 (neg_chosen=1, w=-14, best=-14): 0.0 (not hot)
        // Atom 3 (fixed_var=1, w=+100, best=0): 100.0, but root-fixed -> excluded from hot_atoms & scores!
        // Atom 4 (cross=1, w=+40, best=0, epochs=[0, 3]): 40.0 -> cross_hot_atoms!
        assert!((lns.atom_regret[0] - 25.0).abs() < 1e-9);
        assert!((lns.atom_regret[1] - 18.0).abs() < 1e-9);
        assert!(lns.atom_regret[2].abs() < 1e-9);
        assert!((lns.atom_regret[3] - 100.0).abs() < 1e-9);
        assert!((lns.atom_regret[4] - 40.0).abs() < 1e-9);

        assert_eq!(lns.hot_atoms, vec![0, 1, 4]);
        assert_eq!(lns.cross_hot_atoms, vec![4]);

        // Variable scores:
        // pos_var = 25.0 (atom 0) + 40.0/2 (atom 4) = 45.0
        // neg_unchosen = 18.0
        // neg_chosen = 0.0
        // fixed_var = 0.0 (excluded)
        // late_var = 40.0/2 = 20.0
        assert!((lns.var_score[pos_var.index()] - 45.0).abs() < 1e-9);
        assert!((lns.var_score[neg_unchosen.index()] - 18.0).abs() < 1e-9);
        assert!(lns.var_score[neg_chosen.index()].abs() < 1e-9);
        assert!(lns.var_score[fixed_var.index()].abs() < 1e-9);
        assert!((lns.var_score[late_var.index()] - 20.0).abs() < 1e-9);

        // Epoch scores:
        // epoch 0 = 25.0 + 18.0 + 40.0/2 = 63.0
        // epoch 1 = 0.0 (root-fixed atom skipped)
        // epoch 2 = 0.0
        // epoch 3 = 40.0/2 = 20.0
        assert!((lns.epoch_score[0] - 63.0).abs() < 1e-9);
        assert!(lns.epoch_score[1].abs() < 1e-9);
        assert!(lns.epoch_score[2].abs() < 1e-9);
        assert!((lns.epoch_score[3] - 20.0).abs() < 1e-9);

        // Cross-epoch scores:
        assert!((lns.cross_epoch_score[0] - 20.0).abs() < 1e-9);
        assert!(lns.cross_epoch_score[1].abs() < 1e-9);
        assert!(lns.cross_epoch_score[2].abs() < 1e-9);
        assert!((lns.cross_epoch_score[3] - 20.0).abs() < 1e-9);
    }

    #[test]
    fn destroy_epoch_window_biases_toward_hot_epochs_and_handles_single_epoch() {
        // Part A: 8 epochs, 2 vars per epoch, only epoch 5 has heavy regret.
        let mut b: IrBuilder<(usize, usize), &str, &str, &str> = IrBuilder::new();
        let mut epochs = Vec::new();
        let mut hot_var = None;
        for ep in 0..8 {
            let v0 = b.declare_base_var((ep, 0), VarKind::Bool).unwrap();
            let v1 = b.declare_base_var((ep, 1), VarKind::Bool).unwrap();
            if ep == 5 {
                hot_var = Some(v0);
                let ex = b.lin_expr([(NodeId::Base(v0), 1)], 0);
                b.add_objective_tagged(ObjectiveWeight::integer(500), ex, "hot_ep5");
            }
            epochs.push(Epoch {
                label: format!("e{ep}"),
                vars: vec![v0, v1],
                visual_week: Some(ep),
            });
        }
        let model = b.build().unwrap();
        let plan = EpochPlan { epochs };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut scratch = EvalScratch::new();

        let mut values = vec![0i64; compiled.num_base_vars];
        values[hot_var.unwrap().index()] = 1;
        let root_fixed = vec![false; compiled.num_base_vars];
        let mut lns = LnsState::new(&compiled, &obj_index, &root_fixed, &values, 500.0);
        let extras = evaluator
            .eval_extras(&lns.working_values, &mut scratch)
            .unwrap();
        lns.recompute_hotspots(&obj_index, &root_fixed, extras);

        let mut rng = Prng::from_seed(12345);
        let mut hits_hot = 0usize;
        let mut hits_cold_only = 0usize;
        for _ in 0..200 {
            let freed = lns.destroy_epoch_window(&compiled, &root_fixed, &mut rng);
            // window_len == 2, 2 vars per epoch -> always 4 vars freed.
            assert_eq!(freed, 4);
            if lns.free_mask[hot_var.unwrap().index()] {
                hits_hot += 1;
            } else {
                hits_cold_only += 1;
            }
        }
        // Hot epoch 5 should be covered by the vast majority of draws, while cold windows
        // remain reachable via the 10% floor.
        assert!(
            hits_hot > 150,
            "expected strong bias toward hot epoch 5, got {hits_hot}/200"
        );
        assert!(
            hits_cold_only > 0,
            "expected uniform floor to occasionally pick cold windows"
        );

        // Part B: single epoch with 12 free vars (strict subset, biased toward hot var).
        let mut b_single: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
        let vars: Vec<_> = (0..12)
            .map(|i| b_single.declare_base_var(i, VarKind::Bool).unwrap())
            .collect();
        let e0 = b_single.lin_expr([(NodeId::Base(vars[0]), 1)], 0);
        b_single.add_objective_tagged(ObjectiveWeight::integer(200), e0, "hot0");
        let m_single = b_single.build().unwrap();
        let c_single = CompiledProblem::compile(&m_single, &EpochPlan::single(&m_single)).unwrap();
        let oi_single = ObjectiveIndex::build(&m_single, &c_single);
        let ev_single = CompiledEvaluator::from_model(&m_single);
        let mut sc_single = EvalScratch::new();
        let mut vals_single = vec![0i64; 12];
        vals_single[0] = 1;
        let rf_single = vec![false; 12];
        let mut lns_single = LnsState::new(&c_single, &oi_single, &rf_single, &vals_single, 200.0);
        let ex_single = ev_single
            .eval_extras(&lns_single.working_values, &mut sc_single)
            .unwrap();
        lns_single.recompute_hotspots(&oi_single, &rf_single, ex_single);

        let mut hot0_picked = 0usize;
        let mut cold11_picked = 0usize;
        for _ in 0..100 {
            let freed = lns_single.destroy_epoch_window(&c_single, &rf_single, &mut rng);
            assert!(
                (2..12).contains(&freed),
                "expected strict subset, got {freed}"
            );
            let mask_count = lns_single.free_mask.iter().filter(|&&f| f).count();
            assert_eq!(freed, mask_count);
            if lns_single.free_mask[0] {
                hot0_picked += 1;
            }
            if lns_single.free_mask[11] {
                cold11_picked += 1;
            }
        }
        assert!(
            hot0_picked > cold11_picked,
            "expected hot var 0 ({hot0_picked}) picked more often than cold var 11 ({cold11_picked})"
        );

        // Part C: single epoch edge cases total_free_vars == 2 and total_free_vars == 1 (panic-free).
        for total_vars in [1usize, 2usize] {
            let mut bs: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
            for i in 0..total_vars {
                bs.declare_base_var(i, VarKind::Bool).unwrap();
            }
            let ms = bs.build().unwrap();
            let cs = CompiledProblem::compile(&ms, &EpochPlan::single(&ms)).unwrap();
            let ois = ObjectiveIndex::build(&ms, &cs);
            let vals = vec![0i64; total_vars];
            let rfs = vec![false; total_vars];
            let mut lns_tiny = LnsState::new(&cs, &ois, &rfs, &vals, 0.0);
            let freed = lns_tiny.destroy_epoch_window(&cs, &rfs, &mut rng);
            assert_eq!(freed, 1);
            assert_eq!(lns_tiny.free_mask.iter().filter(|&&f| f).count(), 1);
        }
    }

    #[test]
    fn destroy_hotspot_cluster_discovers_ejection_chain_at_zero_slack() {
        // Part A: 3 groups x 3 slots, 0% slack (demand >= 1, capacity <= 1),
        // incumbent x_{0,0}=1, x_{1,1}=1, x_{2,2}=1, soft penalty on x_{0,0}.
        let mut b: IrBuilder<(usize, usize), &str, &str, &str> = IrBuilder::new();
        let x: [[_; 3]; 3] = std::array::from_fn(|g| {
            std::array::from_fn(|s| b.declare_base_var((g, s), VarKind::Bool).unwrap())
        });

        for row in &x {
            let dem = b.lin_expr(
                [
                    (NodeId::Base(row[0]), 1),
                    (NodeId::Base(row[1]), 1),
                    (NodeId::Base(row[2]), 1),
                ],
                0,
            );
            b.add_constraint(ConstraintExpr::Linear(LinPred::geq(dem, 1)), "dem");
        }
        for s in 0..3 {
            let cap = b.lin_expr(x.iter().map(|row| (NodeId::Base(row[s]), 1)), 0);
            b.add_constraint(ConstraintExpr::Linear(LinPred::leq(cap, 1)), "cap");
        }

        let pen = b.lin_expr([(NodeId::Base(x[0][0]), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(50), pen, "pen00");

        let model = b.build().unwrap();
        let compiled = CompiledProblem::compile(&model, &EpochPlan::single(&model)).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut scratch = EvalScratch::new();

        let mut values = vec![0i64; compiled.num_base_vars];
        values[x[0][0].index()] = 1;
        values[x[1][1].index()] = 1;
        values[x[2][2].index()] = 1;
        let root_fixed = vec![false; compiled.num_base_vars];

        let mut lns = LnsState::new(&compiled, &obj_index, &root_fixed, &values, 50.0);
        let extras = evaluator
            .eval_extras(&lns.working_values, &mut scratch)
            .unwrap();
        lns.recompute_hotspots(&obj_index, &root_fixed, extras);

        let mut rng = Prng::from_seed(7);
        let freed = lns.destroy_hotspot_cluster(&compiled, &obj_index, &root_fixed, &mut rng);

        // Must discover the full ejection chain:
        // seed x_{0,0} -> demand alternatives x_{0,1}, x_{0,2}
        // -> capacity blockers x_{1,1}, x_{2,2}
        // -> blockers' demand alternatives x_{1,0}, x_{2,0} (allowing swap into slot 0!).
        assert_eq!(freed, 9);
        for (g, row) in x.iter().enumerate() {
            for (s, &var) in row.iter().enumerate() {
                assert!(
                    lns.free_mask[var.index()],
                    "expected x[{g}][{s}] to be freed in ejection chain"
                );
            }
        }

        // Part B: 1-hop BoolDot & BoolOr extra indirection + Implies coeff == 0 watcher skip.
        let mut b2: IrBuilder<&str, &str, &str, &str> = IrBuilder::new();
        let seed_v = b2.declare_base_var("seed_v", VarKind::Bool).unwrap();
        let dot_partner = b2.declare_base_var("dot_partner", VarKind::Bool).unwrap();
        let or_alt = b2.declare_base_var("or_alt", VarKind::Bool).unwrap();
        let blocker_v = b2.declare_base_var("blocker_v", VarKind::Bool).unwrap();
        let imp_unrelated_a = b2
            .declare_base_var("imp_unrelated_a", VarKind::Bool)
            .unwrap();
        let imp_unrelated_b = b2
            .declare_base_var("imp_unrelated_b", VarKind::Bool)
            .unwrap();

        // z_dot = BoolDot([(seed_v, dot_partner)])
        let dot_def = b2.extra_bool_dot([(
            BoolLit::Pos(NodeId::Base(seed_v)),
            BoolLit::Pos(NodeId::Base(dot_partner)),
        )]);
        let z_dot = b2.define_extra("z_dot", dot_def).unwrap();

        // z_or = BoolOr([or_alt])
        let or_def = b2.extra_bool_or([BoolLit::Pos(NodeId::Base(or_alt))]);
        let z_or = b2.define_extra("z_or", or_def).unwrap();

        // Demand via 1-hop extras: z_dot + z_or >= 1
        let dem_extra = b2.lin_expr([(NodeId::Extra(z_dot), 1), (NodeId::Extra(z_or), 1)], 0);
        b2.add_constraint(ConstraintExpr::Linear(LinPred::geq(dem_extra, 1)), "dem_ex");

        // Capacity coupling z_or with active blocker_v: z_or + blocker_v <= 1
        let cap_extra = b2.lin_expr([(NodeId::Extra(z_or), 1), (NodeId::Base(blocker_v), 1)], 0);
        b2.add_constraint(ConstraintExpr::Linear(LinPred::leq(cap_extra, 1)), "cap_ex");

        // Implies constraint where seed_v is ONLY the condition (coeff == 0 watcher):
        // seed_v => imp_unrelated_a + imp_unrelated_b >= 1
        let imp_lhs = b2.lin_expr(
            [
                (NodeId::Base(imp_unrelated_a), 1),
                (NodeId::Base(imp_unrelated_b), 1),
            ],
            0,
        );
        b2.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(NodeId::Base(seed_v)),
                target: LinPred::geq(imp_lhs, 1),
            },
            "imp_watcher",
        );

        let e_seed = b2.lin_expr([(NodeId::Base(seed_v), 1)], 0);
        b2.add_objective_tagged(ObjectiveWeight::integer(30), e_seed, "pen_seed");

        let m2 = b2.build().unwrap();
        let c2 = CompiledProblem::compile(&m2, &EpochPlan::single(&m2)).unwrap();
        let oi2 = ObjectiveIndex::build(&m2, &c2);
        let ev2 = CompiledEvaluator::from_model(&m2);
        let mut sc2 = EvalScratch::new();

        let mut vals2 = vec![0i64; c2.num_base_vars];
        vals2[seed_v.index()] = 1;
        vals2[dot_partner.index()] = 1;
        vals2[blocker_v.index()] = 1;
        vals2[imp_unrelated_a.index()] = 1;
        let rf2 = vec![false; c2.num_base_vars];

        let mut lns2 = LnsState::new(&c2, &oi2, &rf2, &vals2, 30.0);
        let ex2 = ev2.eval_extras(&lns2.working_values, &mut sc2).unwrap();
        lns2.recompute_hotspots(&oi2, &rf2, ex2);

        let freed2 = lns2.destroy_hotspot_cluster(&c2, &oi2, &rf2, &mut rng);
        assert_eq!(freed2, 4);
        assert!(lns2.free_mask[seed_v.index()]);
        assert!(lns2.free_mask[dot_partner.index()]);
        assert!(lns2.free_mask[or_alt.index()]);
        assert!(lns2.free_mask[blocker_v.index()]);
        // Implies condition watcher (coeff == 0) must NOT leak into unrelated target variables.
        assert!(!lns2.free_mask[imp_unrelated_a.index()]);
        assert!(!lns2.free_mask[imp_unrelated_b.index()]);
    }

    #[test]
    fn destroy_distant_epoch_pair_picks_non_adjacent_epochs_from_cross_epoch_hotspot() {
        // Part A: 10 epochs (1 var per epoch), cross-epoch hotspot coupling epochs 1 and 8.
        let mut b: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
        let vars: Vec<_> = (0..10)
            .map(|e| b.declare_base_var(e, VarKind::Bool).unwrap())
            .collect();
        let rot_def = b.extra_bool_and([
            BoolLit::Pos(NodeId::Base(vars[1])),
            BoolLit::Pos(NodeId::Base(vars[8])),
        ]);
        let rot = b.define_extra("rot_1_8", rot_def).unwrap();
        let e_rot = b.lin_expr([(NodeId::Extra(rot), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(200), e_rot, "rot");

        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: (0..10)
                .map(|e| Epoch {
                    label: format!("e{e}"),
                    vars: vec![vars[e]],
                    visual_week: Some(e),
                })
                .collect(),
        };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut scratch = EvalScratch::new();

        let mut values = vec![0i64; 10];
        values[1] = 1;
        values[8] = 1;
        let root_fixed = vec![false; 10];

        let mut lns = LnsState::new(&compiled, &obj_index, &root_fixed, &values, 200.0);
        let extras = evaluator
            .eval_extras(&lns.working_values, &mut scratch)
            .unwrap();
        lns.recompute_hotspots(&obj_index, &root_fixed, extras);
        assert_eq!(lns.cross_hot_atoms.len(), 1);

        let mut rng = Prng::from_seed(99);
        let mut exact_1_8_hits = 0usize;
        for _ in 0..200 {
            let freed =
                lns.destroy_distant_epoch_pair(&compiled, &obj_index, &root_fixed, &mut rng);
            assert_eq!(freed, 2);
            let freed_eps: Vec<usize> = (0..10).filter(|&e| lns.free_mask[e]).collect();
            assert_eq!(freed_eps.len(), 2);
            assert!(
                freed_eps[1] - freed_eps[0] >= 2,
                "expected non-adjacent pair, got {freed_eps:?}"
            );
            if freed_eps == [1, 8] {
                exact_1_8_hits += 1;
            }
        }
        assert!(
            exact_1_8_hits > 140,
            "expected strong concentration on (1, 8), got {exact_1_8_hits}/200"
        );

        // Part B: pair_half_width == 2 with tail clamping (cross-epoch hotspot on epochs 1 and 9).
        let mut b_tail: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
        let tvars: Vec<_> = (0..10)
            .map(|e| b_tail.declare_base_var(e, VarKind::Bool).unwrap())
            .collect();
        let t_def = b_tail.extra_bool_and([
            BoolLit::Pos(NodeId::Base(tvars[1])),
            BoolLit::Pos(NodeId::Base(tvars[9])),
        ]);
        let t_extra = b_tail.define_extra("rot_1_9", t_def).unwrap();
        let e_t = b_tail.lin_expr([(NodeId::Extra(t_extra), 1)], 0);
        b_tail.add_objective_tagged(ObjectiveWeight::integer(200), e_t, "rot_tail");
        let m_tail = b_tail.build().unwrap();
        let p_tail = EpochPlan {
            epochs: (0..10)
                .map(|e| Epoch {
                    label: format!("e{e}"),
                    vars: vec![tvars[e]],
                    visual_week: Some(e),
                })
                .collect(),
        };
        let c_tail = CompiledProblem::compile(&m_tail, &p_tail).unwrap();
        let oi_tail = ObjectiveIndex::build(&m_tail, &c_tail);
        let ev_tail = CompiledEvaluator::from_model(&m_tail);
        let mut sc_tail = EvalScratch::new();
        let mut vals_tail = vec![0i64; 10];
        vals_tail[1] = 1;
        vals_tail[9] = 1;
        let rf_tail = vec![false; 10];
        let mut lns_tail = LnsState::new(&c_tail, &oi_tail, &rf_tail, &vals_tail, 200.0);
        lns_tail.pair_half_width = 2;
        let ex_tail = ev_tail
            .eval_extras(&lns_tail.working_values, &mut sc_tail)
            .unwrap();
        lns_tail.recompute_hotspots(&oi_tail, &rf_tail, ex_tail);

        let mut saw_tail_clamp = false;
        for _ in 0..50 {
            let freed = lns_tail.destroy_distant_epoch_pair(&c_tail, &oi_tail, &rf_tail, &mut rng);
            let mask_count = lns_tail.free_mask.iter().filter(|&&f| f).count();
            assert_eq!(freed, mask_count);
            assert!((3..=4).contains(&freed));
            if lns_tail.free_mask[1]
                && lns_tail.free_mask[2]
                && lns_tail.free_mask[8]
                && lns_tail.free_mask[9]
            {
                saw_tail_clamp = true;
            }
        }
        assert!(
            saw_tail_clamp,
            "expected tail-clamped pair_half_width == 2 to free [1,2] and [8,9]"
        );

        // Part C: free_epochs.len() == 3 ([0, 1, 2]) — middle epoch 1 has NO valid partner
        // at distance >= 2 and must be excluded in O(1), so with w == 1 only {0, 2} are freed.
        let mut b3: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
        let v3: Vec<_> = (0..3)
            .map(|e| b3.declare_base_var(e, VarKind::Bool).unwrap())
            .collect();
        // Give huge score to middle epoch 1 to prove it is still excluded!
        let e_mid = b3.lin_expr([(NodeId::Base(v3[1]), 1)], 0);
        b3.add_objective_tagged(ObjectiveWeight::integer(10_000), e_mid, "mid");
        let m3 = b3.build().unwrap();
        let p3 = EpochPlan {
            epochs: (0..3)
                .map(|e| Epoch {
                    label: format!("e{e}"),
                    vars: vec![v3[e]],
                    visual_week: Some(e),
                })
                .collect(),
        };
        let c3 = CompiledProblem::compile(&m3, &p3).unwrap();
        let oi3 = ObjectiveIndex::build(&m3, &c3);
        let ev3 = CompiledEvaluator::from_model(&m3);
        let mut sc3 = EvalScratch::new();
        let vals3 = vec![0, 1, 0];
        let rf3 = vec![false; 3];
        let mut lns3 = LnsState::new(&c3, &oi3, &rf3, &vals3, 10_000.0);
        let ex3 = ev3.eval_extras(&lns3.working_values, &mut sc3).unwrap();
        lns3.recompute_hotspots(&oi3, &rf3, ex3);

        for _ in 0..40 {
            let freed = lns3.destroy_distant_epoch_pair(&c3, &oi3, &rf3, &mut rng);
            assert_eq!(freed, 2);
            assert!(lns3.free_mask[0]);
            assert!(
                !lns3.free_mask[1],
                "middle epoch 1 has no partner at dist >= 2"
            );
            assert!(lns3.free_mask[2]);
        }

        // Part D: free_epochs.len() == 2 falls back cleanly to destroy_epoch_window.
        let rf2_only = vec![false, true, false];
        let mut lns2ep = LnsState::new(&c3, &oi3, &rf2_only, &vals3, 0.0);
        assert_eq!(lns2ep.free_epochs, vec![0, 2]);
        let freed_fb = lns2ep.destroy_distant_epoch_pair(&c3, &oi3, &rf2_only, &mut rng);
        assert_eq!(freed_fb, 2);
        assert!(lns2ep.free_mask[0] && !lns2ep.free_mask[1] && lns2ep.free_mask[2]);
    }

    #[test]
    fn alns_adapts_sizes_on_exhaustion_vs_timeout_and_resets_working_at_half_stagnation() {
        // 15 epochs x 10 vars/epoch = 150 free vars.
        let mut b: IrBuilder<(usize, usize), &str, &str, &str> = IrBuilder::new();
        let mut epochs = Vec::new();
        for ep in 0..15 {
            let mut ev = Vec::new();
            for j in 0..10 {
                ev.push(b.declare_base_var((ep, j), VarKind::Bool).unwrap());
            }
            epochs.push(Epoch {
                label: format!("e{ep}"),
                vars: ev,
                visual_week: Some(ep),
            });
        }
        let model = b.build().unwrap();
        let plan = EpochPlan { epochs };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let root_fixed = vec![false; compiled.num_base_vars];

        let best_values = vec![0i64; compiled.num_base_vars];
        let mut drifted_values = vec![1i64; compiled.num_base_vars];
        drifted_values[0] = 0;

        let mut lns = LnsState::new(&compiled, &obj_index, &root_fixed, &drifted_values, 50.0);
        lns.hotspots_dirty = false;

        let initial_weights = lns.op_weights;
        let initial_win = lns.window_len;
        let initial_cluster = lns.cluster_target_vars;
        assert_eq!(initial_win, 2);
        assert_eq!(lns.max_window_len, 5);
        assert_eq!(initial_cluster, 24);
        assert_eq!(lns.pair_half_width, 1);

        // 1. Stopped must be a complete no-op.
        lns.record_outcome(
            DestroyKind::EpochWindow,
            RepairOutcome::Stopped,
            &best_values,
            10.0,
        );
        assert_eq!(lns.op_weights, initial_weights);
        assert_eq!(lns.window_len, initial_win);
        assert_eq!(lns.best_stagnant_iters, 0);
        assert_eq!(lns.working_stagnant_iters, 0);
        assert!(!lns.hotspots_dirty);

        // 2. Locally exhausted grows sizes and sets last_was_same_solution.
        lns.record_outcome(
            DestroyKind::EpochWindow,
            RepairOutcome::NoImprovement {
                locally_exhausted: true,
            },
            &best_values,
            10.0,
        );
        assert_eq!(lns.window_len, 3);
        assert!(lns.last_was_same_solution);
        assert_eq!(lns.best_stagnant_iters, 1);
        assert_eq!(lns.working_stagnant_iters, 1);

        lns.record_outcome(
            DestroyKind::HotspotCluster,
            RepairOutcome::NoImprovement {
                locally_exhausted: true,
            },
            &best_values,
            10.0,
        );
        assert_eq!(lns.cluster_target_vars, 36);

        lns.record_outcome(
            DestroyKind::DistantEpochPair,
            RepairOutcome::NoImprovement {
                locally_exhausted: true,
            },
            &best_values,
            10.0,
        );
        assert_eq!(lns.pair_half_width, 2);

        // 3. BudgetExhausted shrinks sizes back down.
        lns.record_outcome(
            DestroyKind::EpochWindow,
            RepairOutcome::BudgetExhausted,
            &best_values,
            10.0,
        );
        assert_eq!(lns.window_len, 2);
        assert!(!lns.last_was_same_solution);

        lns.record_outcome(
            DestroyKind::HotspotCluster,
            RepairOutcome::BudgetExhausted,
            &best_values,
            10.0,
        );
        assert_eq!(lns.cluster_target_vars, 24);

        lns.record_outcome(
            DestroyKind::DistantEpochPair,
            RepairOutcome::BudgetExhausted,
            &best_values,
            10.0,
        );
        assert_eq!(lns.pair_half_width, 1);

        // 4. ImprovedWorking rewards op, increments best_stagnant_iters, resets working_stagnant_iters.
        let prev_w0 = lns.op_weights[0];
        let prev_best_stag = lns.best_stagnant_iters;
        lns.working_objective = 40.0;
        lns.record_outcome(
            DestroyKind::EpochWindow,
            RepairOutcome::ImprovedWorking,
            &best_values,
            10.0,
        );
        assert!(lns.op_weights[0] > prev_w0);
        assert_eq!(lns.best_stagnant_iters, prev_best_stag + 1);
        assert_eq!(lns.working_stagnant_iters, 0);
        assert_eq!(lns.working_values, drifted_values);

        // 5. Half-stagnation reset after LNS_STAGNANT_HALF_RESET stagnant iterations when working > best.
        for i in 0..LNS_STAGNANT_HALF_RESET {
            lns.record_outcome(
                DestroyKind::HotspotCluster,
                RepairOutcome::AcceptedSideways,
                &best_values,
                10.0,
            );
            if i + 1 < LNS_STAGNANT_HALF_RESET {
                assert_eq!(lns.working_values, drifted_values);
            }
        }
        assert_eq!(lns.working_values, best_values);
        assert!((lns.working_objective - 10.0).abs() < 1e-12);
        assert_eq!(lns.working_stagnant_iters, 0);
        assert!(lns.hotspots_dirty);

        // 6. Weight bounds ALNS_MIN_WEIGHT..=ALNS_MAX_WEIGHT hold under extreme rewards & decays.
        for _ in 0..200 {
            lns.record_outcome(
                DestroyKind::EpochWindow,
                RepairOutcome::ImprovedBest,
                &best_values,
                10.0,
            );
        }
        assert!(lns.op_weights[0] <= ALNS_MAX_WEIGHT + 1e-12);
        assert!((lns.op_weights[0] - ALNS_MAX_WEIGHT).abs() < 1e-9);
        assert!(lns.op_weights[1] >= ALNS_MIN_WEIGHT - 1e-12);
        assert!((lns.op_weights[1] - ALNS_MIN_WEIGHT).abs() < 1e-9);
        assert!(lns.op_weights[2] >= ALNS_MIN_WEIGHT - 1e-12);

        // 7. reseed preserves learned ALNS weights & adaptive sizes while resetting round/stagnation state.
        lns.window_len = 4;
        lns.round_iters = 17;
        lns.best_stagnant_iters = 9;
        lns.working_stagnant_iters = 5;
        lns.last_was_same_solution = true;
        lns.hotspots_dirty = false;
        let saved_weights = lns.op_weights;

        lns.reseed(&drifted_values, 33.0);
        assert_eq!(lns.working_values, drifted_values);
        assert!((lns.working_objective - 33.0).abs() < 1e-12);
        assert!(lns.hotspots_dirty);
        assert_eq!(lns.round_iters, 0);
        assert_eq!(lns.best_stagnant_iters, 0);
        assert_eq!(lns.working_stagnant_iters, 0);
        assert!(!lns.last_was_same_solution);
        assert_eq!(lns.op_weights, saved_weights);
        assert_eq!(lns.window_len, 4);
    }

    #[test]
    fn all_root_fixed_and_hotspot_perturb_vars_edge_cases() {
        // Part A: all variables root-fixed -> zero panics, zero freed vars, empty hotspots/perturb.
        let mut b: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
        let v0 = b.declare_base_var(0, VarKind::Bool).unwrap();
        let _v1 = b.declare_base_var(1, VarKind::Bool).unwrap();
        let e0 = b.lin_expr([(NodeId::Base(v0), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(50), e0, "p0");
        let model = b.build().unwrap();
        let compiled = CompiledProblem::compile(&model, &EpochPlan::single(&model)).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut scratch = EvalScratch::new();

        let vals = vec![1, 0];
        let all_fixed = vec![true, true];
        let mut lns_fixed = LnsState::new(&compiled, &obj_index, &all_fixed, &vals, 50.0);
        assert!(lns_fixed.free_epochs.is_empty());
        assert_eq!(lns_fixed.total_free_vars, 0);

        let extras = evaluator
            .eval_extras(&lns_fixed.working_values, &mut scratch)
            .unwrap();
        lns_fixed.recompute_hotspots(&obj_index, &all_fixed, extras);
        assert!(lns_fixed.hot_atoms.is_empty());
        assert!(lns_fixed.cross_hot_atoms.is_empty());

        let mut rng = Prng::from_seed(42);
        let op = lns_fixed.select_destroy_operator(&mut rng);
        assert_eq!(
            lns_fixed.destroy(op, &compiled, &obj_index, &all_fixed, &mut rng),
            0
        );
        assert_eq!(
            lns_fixed.destroy_epoch_window(&compiled, &all_fixed, &mut rng),
            0
        );
        assert_eq!(
            lns_fixed.destroy_hotspot_cluster(&compiled, &obj_index, &all_fixed, &mut rng),
            0
        );
        assert_eq!(
            lns_fixed.destroy_distant_epoch_pair(&compiled, &obj_index, &all_fixed, &mut rng),
            0
        );
        assert!(
            lns_fixed
                .select_hotspot_perturb_vars(1, &all_fixed, &mut rng)
                .is_empty()
        );

        // Part B: select_hotspot_perturb_vars gating, free_mask filtering, top-2 selection & plateau fallback.
        let mut b2: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
        let vs: Vec<_> = (0..5)
            .map(|i| b2.declare_base_var(i, VarKind::Bool).unwrap())
            .collect();
        let weights = [1000, 100, 50, 10, 0];
        for (i, &w) in weights.iter().enumerate() {
            if w > 0 {
                let ex = b2.lin_expr([(NodeId::Base(vs[i]), 1)], 0);
                b2.add_objective_tagged(ObjectiveWeight::integer(w), ex, "w");
            }
        }
        let m2 = b2.build().unwrap();
        let c2 = CompiledProblem::compile(&m2, &EpochPlan::single(&m2)).unwrap();
        let oi2 = ObjectiveIndex::build(&m2, &c2);
        let ev2 = CompiledEvaluator::from_model(&m2);
        let mut sc2 = EvalScratch::new();
        let vals2 = vec![1, 1, 1, 1, 1];
        let rf2 = vec![false; 5];

        let mut lns = LnsState::new(&c2, &oi2, &rf2, &vals2, 1160.0);
        let ex2 = ev2.eval_extras(&lns.working_values, &mut sc2).unwrap();
        lns.recompute_hotspots(&oi2, &rf2, ex2);

        // Mark vars 1, 2, 3, 4 as free, leaving var 0 (score 1000) pinned!
        lns.free_mask = vec![false, true, true, true, true];

        // Even iteration with last_was_same_solution == false -> empty.
        assert!(
            lns.select_hotspot_perturb_vars(0, &rf2, &mut rng)
                .is_empty()
        );
        assert!(
            lns.select_hotspot_perturb_vars(2, &rf2, &mut rng)
                .is_empty()
        );

        // Odd iteration -> picks top 2 in free_mask: var 1 (100) and var 2 (50), skipping pinned var 0!
        let picked = lns.select_hotspot_perturb_vars(1, &rf2, &mut rng).to_vec();
        assert_eq!(picked.len(), 2);
        assert_eq!(picked[0], PropNodeId::new(1));
        assert_eq!(picked[1], PropNodeId::new(2));

        // Even iteration with last_was_same_solution == true -> active!
        lns.last_was_same_solution = true;
        let picked_same = lns.select_hotspot_perturb_vars(4, &rf2, &mut rng).to_vec();
        assert_eq!(picked_same.len(), 2);
        assert_eq!(picked_same[0], PropNodeId::new(1));
        assert_eq!(picked_same[1], PropNodeId::new(2));

        // Only zero-score var 4 freed + last_was_same_solution == true -> still perturbs var 4.
        lns.free_mask = vec![false, false, false, false, true];
        let picked_plateau = lns.select_hotspot_perturb_vars(4, &rf2, &mut rng).to_vec();
        assert_eq!(picked_plateau, vec![PropNodeId::new(4)]);

        // Nothing in free_mask -> empty even when active.
        lns.free_mask.fill(false);
        assert!(
            lns.select_hotspot_perturb_vars(1, &rf2, &mut rng)
                .is_empty()
        );
    }

    #[test]
    fn elite_pool_hamming_dedup_replacement_eviction_and_selection() {
        // 1. compute_min_hamming clamping across edge sizes.
        assert_eq!(ElitePool::compute_min_hamming(0), 1);
        assert_eq!(ElitePool::compute_min_hamming(1), 1);
        assert_eq!(ElitePool::compute_min_hamming(2), 2);
        assert_eq!(ElitePool::compute_min_hamming(59), 2);
        assert_eq!(ElitePool::compute_min_hamming(60), 2);
        assert_eq!(ElitePool::compute_min_hamming(90), 3);
        assert_eq!(ElitePool::compute_min_hamming(3000), 64);

        // 2. Empty pool + non-finite rejection.
        // 10 base vars, 1 root-fixed at index 0 -> 9 free vars -> min_hamming = 2.
        let mut rf = vec![false; 10];
        rf[0] = true;
        let mut pool = ElitePool::with_capacity(5, 10, 9);
        assert_eq!(pool.capacity(), 5);
        assert_eq!(pool.min_hamming(), 2);
        assert!(pool.is_empty());
        assert_eq!(pool.len(), 0);
        assert!(pool.best().is_none());
        let mut rng = Prng::from_seed(0xE117_E001);
        assert!(pool.pick_index_for_large_ruin(&mut rng).is_none());
        assert!(pool.pick_for_large_ruin(&mut rng).is_none());

        let v0 = vec![0i64; 10];
        assert!(!pool.try_insert(&v0, f64::NAN, &rf));
        assert!(!pool.try_insert(&v0, f64::INFINITY, &rf));
        assert!(!pool.try_insert(&v0, f64::NEG_INFINITY, &rf));
        assert!(pool.is_empty());

        // 3. First insert & single-entry selection.
        assert!(pool.try_insert(&v0, 100.0, &rf));
        assert_eq!(pool.len(), 1);
        assert_eq!(pool.pick_index_for_large_ruin(&mut rng), Some(0));

        // 4. Root-fixed differences do NOT count toward Hamming distance; near duplicate
        //    (free Hamming = 1 < 2) is rejected unless strictly better.
        let mut near_v0 = v0.clone();
        near_v0[0] = 99; // root-fixed, ignored
        near_v0[1] = 1; // free Hamming = 1 < 2
        assert!(!pool.try_insert(&near_v0, 100.0, &rf));
        assert!(!pool.try_insert(&near_v0, 105.0, &rf));
        assert_eq!(pool.len(), 1);
        assert_eq!(pool.best().unwrap().values, v0);

        // Strictly better near duplicate overwrites in place.
        assert!(pool.try_insert(&near_v0, 90.0, &rf));
        assert_eq!(pool.len(), 1);
        assert_eq!(pool.best().unwrap().values, near_v0);
        assert!((pool.best().unwrap().objective - 90.0).abs() < 1e-12);

        // 5. Bridge eviction: two entries A and B at distance 2 from each other,
        //    then strictly better bridge C at distance 1 from BOTH A and B.
        let mut a = vec![0i64; 10];
        a[1] = 1; // already in pool as near_v0? Let's start clean for bridge test.
        pool.clear();
        assert!(pool.is_empty());
        let mut b_entry = vec![0i64; 10];
        b_entry[2] = 1;
        // Free Hamming(a, b_entry) = 2 >= min_hamming (vars 1 and 2 differ).
        assert!(pool.try_insert(&a, 80.0, &rf));
        assert!(pool.try_insert(&b_entry, 60.0, &rf));
        assert_eq!(pool.len(), 2);
        assert!((pool.entries()[0].objective - 60.0).abs() < 1e-12);
        assert!((pool.entries()[1].objective - 80.0).abs() < 1e-12);

        // Bridge C = [0, 0, 0, ...] is at distance 1 from A and distance 1 from B.
        // If obj = 70 (better than A=80, worse than B=60), best_near is B(60) -> REJECTED!
        let c_bridge = vec![0i64; 10];
        assert!(!pool.try_insert(&c_bridge, 70.0, &rf));
        assert_eq!(pool.len(), 2);

        // If obj = 50 (strictly better than best_near B=60) -> overwrites B, EVICTS A!
        assert!(pool.try_insert(&c_bridge, 50.0, &rf));
        assert_eq!(pool.len(), 1);
        assert_eq!(pool.entries()[0].values, c_bridge);
        assert!((pool.entries()[0].objective - 50.0).abs() < 1e-12);

        // 6. Fill to capacity = 5 with distinct entries (all pairwise dist >= 2).
        let make_distinct = |idx: usize| {
            let mut v = vec![0i64; 10];
            v[idx] = 1;
            v[idx + 1] = 1;
            v
        };
        let e1 = make_distinct(1);
        let e2 = make_distinct(3);
        let e3 = make_distinct(5);
        let e4 = make_distinct(7);
        assert!(pool.try_insert(&e1, 40.0, &rf));
        assert!(pool.try_insert(&e2, 20.0, &rf));
        assert!(pool.try_insert(&e3, 30.0, &rf));
        assert!(pool.try_insert(&e4, 10.0, &rf));
        assert_eq!(pool.len(), 5);
        let objs: Vec<f64> = pool.entries().iter().map(|e| e.objective).collect();
        assert_eq!(objs, vec![10.0, 20.0, 30.0, 40.0, 50.0]);

        // Worse-than-worst distinct entry is rejected.
        let mut e5 = vec![0i64; 10];
        e5[1] = 2;
        e5[2] = 2;
        e5[3] = 2;
        assert!(!pool.try_insert(&e5, 50.0, &rf));
        assert!(!pool.try_insert(&e5, 55.0, &rf));

        // Strictly better distinct entry replaces worst (50.0) and bubbles to index 2.
        assert!(pool.try_insert(&e5, 25.0, &rf));
        assert_eq!(pool.len(), 5);
        let objs_after: Vec<f64> = pool.entries().iter().map(|e| e.objective).collect();
        assert_eq!(objs_after, vec![10.0, 20.0, 25.0, 30.0, 40.0]);

        // Verify copy_entry_values.
        let mut dst = vec![0i64; 10];
        pool.copy_entry_values(2, &mut dst);
        assert_eq!(dst, e5);

        // 7. Selection distribution: ~60% on index 0, descending rank weights on 1..5.
        let mut counts = [0usize; 5];
        for _ in 0..2000 {
            let idx = pool.pick_index_for_large_ruin(&mut rng).unwrap();
            counts[idx] += 1;
        }
        assert!(
            (1080..=1320).contains(&counts[0]),
            "expected ~60% picks on elite[0], got {counts:?}"
        );
        assert!(
            counts[1] > counts[4],
            "expected descending rank weights over 1..5, got {counts:?}"
        );
        assert!(
            counts.iter().all(|&c| c > 0),
            "expected every active elite entry to be reachable, got {counts:?}"
        );
    }

    #[test]
    fn elite_pool_configurable_capacity_and_wide_bitmask() {
        let rf = vec![false; 10];

        // 1. Clamping: 0 -> 1, 1 -> 1, default -> 8, 999 -> MAX_ELITE_POOL_CAPACITY (64).
        let mut pool0 = ElitePool::with_capacity(0, 10, 10);
        assert_eq!(pool0.capacity(), 1);
        let mut v_a = vec![0i64; 10];
        let mut v_b = vec![0i64; 10];
        v_b[0] = 1;
        v_b[1] = 1;
        assert!(pool0.try_insert(&v_a, 50.0, &rf));
        assert_eq!(pool0.len(), 1);
        assert!(!pool0.try_insert(&v_b, 60.0, &rf));
        assert!(pool0.try_insert(&v_b, 40.0, &rf));
        assert_eq!(pool0.len(), 1);
        assert_eq!(pool0.best().unwrap().values, v_b);

        let pool1 = ElitePool::with_capacity(1, 10, 10);
        assert_eq!(pool1.capacity(), 1);

        let pool_default = ElitePool::new(10, 10);
        assert_eq!(pool_default.capacity(), DEFAULT_ELITE_POOL_CAPACITY);
        assert_eq!(DEFAULT_ELITE_POOL_CAPACITY, 8);

        let pool_clamped = ElitePool::with_capacity(999, 10, 10);
        assert_eq!(pool_clamped.capacity(), MAX_ELITE_POOL_CAPACITY);
        assert_eq!(MAX_ELITE_POOL_CAPACITY, 64);

        // 2. Wide capacity = 12 exercises bit positions >= 8 in `near_mask: u64` without overflow.
        let mut pool12 = ElitePool::with_capacity(12, 10, 10);
        assert_eq!(pool12.capacity(), 12);
        assert_eq!(pool12.min_hamming(), 2);

        // Insert 10 distinct entries at objectives 10..=100 (pairwise Hamming distance = 2).
        for k in 1..=10i64 {
            v_a.fill(0);
            v_a[0] = k;
            v_a[1] = k;
            assert!(pool12.try_insert(&v_a, (k * 10) as f64, &rf));
        }
        assert_eq!(pool12.len(), 10);

        // Add two entries at indices 10 and 11 (bit positions 10 and 11, both >= 8) that are
        // distance 2 from each other and from all prior entries, and distance 1 from a bridge.
        let mut high_a = vec![0i64; 10];
        high_a[5] = 1;
        high_a[6] = 1;
        high_a[7] = 1; // dist >= 3 from all k-entries (which only touch vars 0,1)
        let mut high_b = vec![0i64; 10];
        high_b[5] = 1;
        high_b[6] = 1;
        high_b[8] = 1; // dist 2 from high_a (vars 7 and 8 differ), dist >= 3 from k-entries
        assert!(pool12.try_insert(&high_a, 110.0, &rf));
        assert!(pool12.try_insert(&high_b, 120.0, &rf));
        assert_eq!(pool12.len(), 12);

        // Verify full-capacity rejection of worse distinct entry and eviction of worst on better.
        let mut extra_worse = vec![0i64; 10];
        extra_worse[2] = 7;
        extra_worse[3] = 7;
        assert!(!pool12.try_insert(&extra_worse, 125.0, &rf));
        assert_eq!(pool12.len(), 12);

        // Verify selection reaches indices >= 8.
        let mut rng = Prng::from_seed(0xE117_0012);
        let mut reached_high = false;
        for _ in 0..500 {
            if pool12.pick_index_for_large_ruin(&mut rng).unwrap() >= 8 {
                reached_high = true;
                break;
            }
        }
        assert!(
            reached_high,
            "expected Large Ruin pick to reach indices >= 8"
        );

        // Bridge candidate at distance 1 from BOTH high_a (index 10) and high_b (index 11)
        // with strictly better objective (105.0) must overwrite index 10 AND evict index 11
        // via bits 10 & 11 of `u64` near_mask!
        let mut bridge = vec![0i64; 10];
        bridge[5] = 1;
        bridge[6] = 1;
        assert!(pool12.try_insert(&bridge, 105.0, &rf));
        assert_eq!(pool12.len(), 11);
        assert!((pool12.entries()[10].objective - 105.0).abs() < 1e-12);
        assert_eq!(pool12.entries()[10].values, bridge);

        // 3. Full MAX_ELITE_POOL_CAPACITY (64) exercises bit 63 (`1u64 << 63`) without shift overflow.
        let mut pool64 = ElitePool::with_capacity(MAX_ELITE_POOL_CAPACITY, 10, 10);
        assert_eq!(pool64.capacity(), 64);
        for k in 1..=62i64 {
            v_a.fill(0);
            v_a[0] = k;
            v_a[1] = k;
            assert!(pool64.try_insert(&v_a, (k * 10) as f64, &rf));
        }
        // Populate indices 62 and 63 (bit 62 and bit 63).
        assert!(pool64.try_insert(&high_a, 630.0, &rf));
        assert!(pool64.try_insert(&high_b, 640.0, &rf));
        assert_eq!(pool64.len(), 64);

        // Bridge candidate at distance 1 from BOTH index 62 and index 63 must set `1u64 << 62`
        // and `1u64 << 63`, overwrite index 62, and evict index 63 cleanly without overflow.
        assert!(pool64.try_insert(&bridge, 625.0, &rf));
        assert_eq!(pool64.len(), 63);
        assert!((pool64.entries()[62].objective - 625.0).abs() < 1e-12);
        assert_eq!(pool64.entries()[62].values, bridge);
    }

    #[test]
    fn destroy_large_ruin_motifs_clamping_and_single_epoch_fallback() {
        // Part A: 20 epochs, 2 free vars + 1 root-fixed var per epoch; hot epochs at 3 and 16.
        let mut b: IrBuilder<(usize, usize), &str, &str, &str> = IrBuilder::new();
        let mut epochs = Vec::new();
        let mut root_fixed = Vec::new();
        let mut hot_vars = Vec::new();
        for ep in 0..20 {
            let v0 = b.declare_base_var((ep, 0), VarKind::Bool).unwrap();
            let v1 = b.declare_base_var((ep, 1), VarKind::Bool).unwrap();
            let v_rf = b.declare_base_var((ep, 2), VarKind::Bool).unwrap();
            root_fixed.extend([false, false, true]);
            if ep == 3 || ep == 16 {
                hot_vars.push(v0);
                let ex = b.lin_expr([(NodeId::Base(v0), 1)], 0);
                b.add_objective_tagged(ObjectiveWeight::integer(400), ex, "hot");
            }
            epochs.push(Epoch {
                label: format!("e{ep}"),
                vars: vec![v0, v1, v_rf],
                visual_week: Some(ep),
            });
        }
        let model = b.build().unwrap();
        let plan = EpochPlan { epochs };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut scratch = EvalScratch::new();

        let mut values = vec![0i64; compiled.num_base_vars];
        for &hv in &hot_vars {
            values[hv.index()] = 1;
        }
        let mut lns = LnsState::new(&compiled, &obj_index, &root_fixed, &values, 800.0);
        let extras = evaluator
            .eval_extras(&lns.working_values, &mut scratch)
            .unwrap();
        lns.recompute_hotspots(&obj_index, &root_fixed, extras);

        let mut rng = Prng::from_seed(0x4D01_BEEF);
        let mut saw_contiguous = false;
        let mut saw_disjoint_multi_block = false;
        for _ in 0..200 {
            let freed = lns.destroy_large_ruin(&compiled, &root_fixed, &mut rng);
            let mask_count = lns.free_mask.iter().filter(|&&f| f).count();
            assert_eq!(freed, mask_count);
            for (i, &is_rf) in root_fixed.iter().enumerate() {
                if is_rf {
                    assert!(!lns.free_mask[i], "root-fixed var must never be freed");
                }
            }
            // Count freed epochs and number of contiguous runs.
            let mut freed_eps = 0usize;
            let mut runs = 0usize;
            let mut in_run = false;
            for &ep in &lns.free_epochs {
                let ep_freed = compiled.epochs[ep]
                    .vars
                    .iter()
                    .any(|&v| lns.free_mask[v.index()]);
                if ep_freed {
                    freed_eps += 1;
                    if !in_run {
                        runs += 1;
                        in_run = true;
                    }
                } else {
                    in_run = false;
                }
            }
            // For n_ep = 20, window_len = 2: lower_k = 3, upper_k = 10, raw_k in 5..=7.
            assert!(
                (5..=7).contains(&freed_eps),
                "expected 25-35% of 20 epochs (5..=7), got {freed_eps}"
            );
            assert_eq!(freed, freed_eps * 2);
            if runs == 1 {
                saw_contiguous = true;
            } else if (2..=3).contains(&runs) {
                saw_disjoint_multi_block = true;
            }
        }
        assert!(saw_contiguous, "expected Motif A (contiguous window)");
        assert!(
            saw_disjoint_multi_block,
            "expected Motif B (2-3 disjoint hot blocks)"
        );

        // Part B: small multi-epoch clamping edge cases (n_ep = 2, 3, 5, 6 with window_len = 4).
        for n_ep in [2usize, 3, 5, 6] {
            let mut bs: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
            let mut eps = Vec::new();
            for ep in 0..n_ep {
                let v = bs.declare_base_var(ep, VarKind::Bool).unwrap();
                eps.push(Epoch {
                    label: format!("e{ep}"),
                    vars: vec![v],
                    visual_week: Some(ep),
                });
            }
            let ms = bs.build().unwrap();
            let cs = CompiledProblem::compile(&ms, &EpochPlan { epochs: eps }).unwrap();
            let ois = ObjectiveIndex::build(&ms, &cs);
            let vals = vec![0i64; n_ep];
            let rfs = vec![false; n_ep];
            let mut lns_small = LnsState::new(&cs, &ois, &rfs, &vals, 0.0);
            lns_small.window_len = 4.min(n_ep);
            for _ in 0..20 {
                let freed = lns_small.destroy_large_ruin(&cs, &rfs, &mut rng);
                assert!((1..=n_ep).contains(&freed));
                assert_eq!(freed, lns_small.free_mask.iter().filter(|&&f| f).count());
            }
        }

        // Part C: single-epoch fallback (~35% subset for n = 20, panic-free for n = 1, 2).
        let mut b_one: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
        let vs: Vec<_> = (0..20)
            .map(|i| b_one.declare_base_var(i, VarKind::Bool).unwrap())
            .collect();
        let ex0 = b_one.lin_expr([(NodeId::Base(vs[0]), 1)], 0);
        b_one.add_objective_tagged(ObjectiveWeight::integer(500), ex0, "hot0");
        let m_one = b_one.build().unwrap();
        let c_one = CompiledProblem::compile(&m_one, &EpochPlan::single(&m_one)).unwrap();
        let oi_one = ObjectiveIndex::build(&m_one, &c_one);
        let ev_one = CompiledEvaluator::from_model(&m_one);
        let mut sc_one = EvalScratch::new();
        let mut vals_one = vec![0i64; 20];
        vals_one[0] = 1;
        let rf_one = vec![false; 20];
        let mut lns_one = LnsState::new(&c_one, &oi_one, &rf_one, &vals_one, 500.0);
        let ex_one = ev_one
            .eval_extras(&lns_one.working_values, &mut sc_one)
            .unwrap();
        lns_one.recompute_hotspots(&oi_one, &rf_one, ex_one);

        let mut hot0_hits = 0usize;
        let mut cold19_hits = 0usize;
        for _ in 0..100 {
            let freed = lns_one.destroy_large_ruin(&c_one, &rf_one, &mut rng);
            assert_eq!(freed, 7); // (20 * 35).div_ceil(100) == 7
            if lns_one.free_mask[0] {
                hot0_hits += 1;
            }
            if lns_one.free_mask[19] {
                cold19_hits += 1;
            }
        }
        assert!(
            hot0_hits > cold19_hits,
            "expected hot var 0 ({hot0_hits}) picked more often than cold var 19 ({cold19_hits})"
        );

        for n_tiny in [1usize, 2] {
            let mut bt: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
            for i in 0..n_tiny {
                bt.declare_base_var(i, VarKind::Bool).unwrap();
            }
            let mt = bt.build().unwrap();
            let ct = CompiledProblem::compile(&mt, &EpochPlan::single(&mt)).unwrap();
            let oit = ObjectiveIndex::build(&mt, &ct);
            let vt = vec![0i64; n_tiny];
            let rft = vec![false; n_tiny];
            let mut lns_t = LnsState::new(&ct, &oit, &rft, &vt, 0.0);
            assert_eq!(lns_t.destroy_large_ruin(&ct, &rft, &mut rng), 1);
        }

        // Part D: all-root-fixed returns 0 without panicking.
        let all_rf = vec![true; 20];
        let mut lns_rf = LnsState::new(&c_one, &oi_one, &all_rf, &vals_one, 500.0);
        assert_eq!(lns_rf.destroy_large_ruin(&c_one, &all_rf, &mut rng), 0);
    }

    #[test]
    fn three_level_escape_counters_and_large_ruin_outcome_isolation() {
        let mut b: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
        let vars: Vec<_> = (0..10)
            .map(|i| b.declare_base_var(i, VarKind::Bool).unwrap())
            .collect();
        let e0 = b.lin_expr([(NodeId::Base(vars[0]), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(50), e0, "p0");
        let e1 = b.lin_expr([(NodeId::Base(vars[1]), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(80), e1, "p1");
        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: (0..10)
                .map(|ep| Epoch {
                    label: format!("e{ep}"),
                    vars: vec![vars[ep]],
                    visual_week: Some(ep),
                })
                .collect(),
        };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut scratch = EvalScratch::new();
        let rf = vec![false; 10];
        let mut init_vals = vec![0i64; 10];
        init_vals[0] = 1;

        let mut lns = LnsState::new(&compiled, &obj_index, &rf, &init_vals, 50.0);
        assert_eq!(lns.elite_pool.len(), 1);
        assert!(!lns.is_locally_stagnant());
        assert!(!lns.should_escape_constructive());

        // 1. recompute_hotspots_from_ruin_base scores ruin_base_values and keeps hotspots_dirty = true.
        let extras_work = evaluator
            .eval_extras(&lns.working_values, &mut scratch)
            .unwrap();
        lns.recompute_hotspots(&obj_index, &rf, extras_work);
        assert!(!lns.hotspots_dirty);
        assert!((lns.epoch_score[0] - 50.0).abs() < 1e-9);
        assert!(lns.epoch_score[1].abs() < 1e-9);

        lns.ruin_base_values.fill(0);
        lns.ruin_base_values[1] = 1;
        let extras_ruin = evaluator
            .eval_extras(&lns.ruin_base_values, &mut scratch)
            .unwrap();
        lns.recompute_hotspots_from_ruin_base(&obj_index, &rf, extras_ruin);
        assert!(lns.hotspots_dirty);
        assert!(lns.epoch_score[0].abs() < 1e-9);
        assert!((lns.epoch_score[1] - 80.0).abs() < 1e-9);

        // 2. Local stagnation triggers on working_stagnant_iters >= 20 OR best_stagnant_iters >= 40.
        lns.working_stagnant_iters = LNS_LARGE_RUIN_STAGNANT_ITERS - 1;
        lns.best_stagnant_iters = LNS_LOCAL_BEST_STAGNANT_CAP - 1;
        assert!(!lns.is_locally_stagnant());
        lns.working_stagnant_iters = LNS_LARGE_RUIN_STAGNANT_ITERS;
        assert!(lns.is_locally_stagnant());
        lns.working_stagnant_iters = 0;
        lns.best_stagnant_iters = LNS_LOCAL_BEST_STAGNANT_CAP;
        assert!(lns.is_locally_stagnant());

        // 3. record_large_ruin_outcome must NEVER mutate ALNS op_weights or adaptive sizes.
        lns.window_len = 3;
        lns.cluster_target_vars = 7;
        lns.pair_half_width = 2;
        let saved_weights = lns.op_weights;
        let saved_win = lns.window_len;
        let saved_cluster = lns.cluster_target_vars;
        let saved_pair = lns.pair_half_width;

        // Stopped is a complete no-op.
        lns.record_large_ruin_outcome(RepairOutcome::Stopped);
        assert_eq!(lns.consecutive_failed_large_ruins, 0);
        assert!(lns.is_locally_stagnant());

        // AcceptedBasinJump increments consecutive_failed_large_ruins and resets local stagnation.
        lns.record_large_ruin_outcome(RepairOutcome::AcceptedBasinJump);
        assert_eq!(lns.consecutive_failed_large_ruins, 1);
        assert_eq!(lns.working_stagnant_iters, 0);
        assert_eq!(lns.best_stagnant_iters, 0);
        assert!(!lns.is_locally_stagnant());
        assert!(!lns.should_escape_constructive());

        // Local record_outcome ignores AcceptedBasinJump as a complete no-op.
        lns.record_outcome(
            DestroyKind::EpochWindow,
            RepairOutcome::AcceptedBasinJump,
            &init_vals,
            50.0,
        );
        assert_eq!(lns.op_weights, saved_weights);
        assert_eq!(lns.consecutive_failed_large_ruins, 1);

        // Stagnate again, then 3 failed Large Ruins reach LNS_LARGE_RUINS_BEFORE_ESCAPE == 4.
        lns.working_stagnant_iters = LNS_LARGE_RUIN_STAGNANT_ITERS;
        lns.record_large_ruin_outcome(RepairOutcome::NoImprovement {
            locally_exhausted: true,
        });
        assert_eq!(lns.consecutive_failed_large_ruins, 2);
        assert!(lns.is_locally_stagnant());
        assert!(!lns.should_escape_constructive());

        lns.record_large_ruin_outcome(RepairOutcome::BudgetExhausted);
        assert_eq!(lns.consecutive_failed_large_ruins, 3);
        assert!(!lns.should_escape_constructive());

        lns.record_large_ruin_outcome(RepairOutcome::BudgetExhausted);
        assert_eq!(lns.consecutive_failed_large_ruins, 4);
        assert!(lns.should_escape_constructive());

        // ALNS weights & sizes remained completely untouched across all Large Ruin outcomes.
        assert_eq!(lns.op_weights, saved_weights);
        assert_eq!(lns.window_len, saved_win);
        assert_eq!(lns.cluster_target_vars, saved_cluster);
        assert_eq!(lns.pair_half_width, saved_pair);

        // ImprovedBest via record_large_ruin_outcome resets everything.
        lns.record_large_ruin_outcome(RepairOutcome::ImprovedBest);
        assert_eq!(lns.consecutive_failed_large_ruins, 0);
        assert_eq!(lns.working_stagnant_iters, 0);
        assert_eq!(lns.best_stagnant_iters, 0);
        assert!(!lns.should_escape_constructive());

        // ImprovedBest via local record_outcome also resets consecutive_failed_large_ruins.
        lns.consecutive_failed_large_ruins = 3;
        lns.record_outcome(
            DestroyKind::HotspotCluster,
            RepairOutcome::ImprovedBest,
            &init_vals,
            50.0,
        );
        assert_eq!(lns.consecutive_failed_large_ruins, 0);

        // reseed resets consecutive_failed_large_ruins while preserving elite_pool & ALNS state.
        let mut alt_vals = vec![0i64; 10];
        alt_vals[2] = 1;
        alt_vals[3] = 1;
        alt_vals[4] = 1;
        assert!(lns.elite_pool.try_insert(&alt_vals, 25.0, &rf));
        assert_eq!(lns.elite_pool.len(), 2);
        lns.consecutive_failed_large_ruins = 3;
        let weights_before_reseed = lns.op_weights;
        lns.reseed(&alt_vals, 25.0);
        assert_eq!(lns.consecutive_failed_large_ruins, 0);
        assert_eq!(lns.elite_pool.len(), 2);
        assert_eq!(lns.op_weights, weights_before_reseed);
        assert_eq!(lns.window_len, saved_win);
    }
}
