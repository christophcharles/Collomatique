//! Generic passive multi-criteria Pareto archive (`0..K` anonymous axes).
//!
//! Pure Rust, zero external dependencies, `wasm32-unknown-unknown` compatible.
//!
//! This module implements:
//! - Public configuration & contract types ([`ParetoConfig`], [`ParetoPlan`], [`ParetoRole`],
//!   [`ParetoSolution`], [`ParetoArchive`], [`is_pareto_active`]);
//! - Internal bounded non-dominated front ([`ParetoFront`]) with zero-clone 3-pass ε-dominance
//!   insertion, protected crowding eviction with guaranteed termination, and curated selection
//!   (pinned `GlobalBest` at Slot 0, deduplicated axis champions, and outlier-guarded max-min
//!   spaced compromises);
//! - Lightweight lock-free thread-local pre-filter ([`ParetoFilter`]) for portfolio workers.

use std::cmp::Ordering;
use std::hash::Hash;

use collomatique_model_ir::{IrModel, ObjectiveAxisMap};

use crate::search::OBJECTIVE_IMPROVEMENT_EPS;
use crate::types::{HeuristicConfig, IncumbentSource, SolveError};

/// Default upper bound on the internal non-dominated front size.
pub const DEFAULT_PARETO_FRONT_SIZE: usize = 32;
/// Hard maximum allowed value for [`ParetoConfig::max_front_size`].
pub const MAX_PARETO_FRONT_SIZE: usize = 128;
/// Default upper bound on the curated archive returned to callers / UI.
pub const DEFAULT_PARETO_CURATED_SOLUTIONS: usize = 8;
/// Hard maximum allowed value for [`ParetoConfig::max_curated_solutions`].
pub const MAX_PARETO_CURATED_SOLUTIONS: usize = 32;
/// Default minimum interval (ms) between streamed [`crate::IrSolverEvent::ParetoArchive`] updates.
pub const DEFAULT_PARETO_EMIT_INTERVAL_MS: u64 = 500;
/// Default maximum relative scalar degradation for [`ParetoRole::Compromise`] entries
/// (`3.0` allows up to `4×` the global-best scalar score; never applied to axis champions).
pub const DEFAULT_PARETO_MAX_COMPROMISE_DEGRADATION_RATIO: f64 = 3.0;

/// ε-tolerance used for Pareto dominance and profile equality on active axes.
pub(crate) const PARETO_EPS: f64 = 1e-6;
/// Minimum normalized RMS distance (5 %) required to admit a curated [`ParetoRole::Compromise`].
pub(crate) const MIN_CURATED_NORM_DIST: f64 = 0.05;
/// Minimum normalized RMS distance (2 %) required to admit a distinct [`ParetoRole::AxisChampion`].
const MIN_CHAMPION_NORM_DIST: f64 = 0.02;
/// Floating-point tie-break tolerance for comparing normalized distances in max-min selection.
const NORM_DIST_TIE_EPS: f64 = 1e-12;

/// Configuration knobs for passive multi-criteria Pareto archive capture.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct ParetoConfig {
    /// Enable passive Pareto capture when at least 2 axes are active and not in first-solution mode.
    pub enabled: bool,
    /// Maximum number of non-dominated solutions retained in the internal front (`2..=128`).
    pub max_front_size: usize,
    /// Maximum number of curated solutions exposed in [`ParetoArchive`] (`1..=32`).
    pub max_curated_solutions: usize,
    /// Minimum interval in milliseconds between live [`crate::IrSolverEvent::ParetoArchive`] events.
    pub emit_interval_ms: u64,
    /// Include Stage 3 intermediate [`ParetoRole::Compromise`] entries in [`ParetoArchive`].
    ///
    /// Defaults to `false`, exposing only [`ParetoRole::GlobalBest`] and distinct per-axis
    /// [`ParetoRole::AxisChampion`] solutions.
    pub include_compromises: bool,
    /// Optional relative degradation ceiling applied **only** to [`ParetoRole::Compromise`] entries
    /// when `best_objective > PARETO_EPS` (`cand.objective <= best * (1.0 + ratio) + PARETO_EPS`).
    /// Never blocks [`ParetoRole::AxisChampion`] entries.
    pub max_compromise_degradation_ratio: Option<f64>,
}

impl Default for ParetoConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_front_size: DEFAULT_PARETO_FRONT_SIZE,
            max_curated_solutions: DEFAULT_PARETO_CURATED_SOLUTIONS,
            emit_interval_ms: DEFAULT_PARETO_EMIT_INTERVAL_MS,
            include_compromises: false,
            max_compromise_degradation_ratio: Some(DEFAULT_PARETO_MAX_COMPROMISE_DEGRADATION_RATIO),
        }
    }
}

impl ParetoConfig {
    /// Validate configuration invariants before starting a solve.
    pub fn validate(&self) -> Result<(), SolveError> {
        if self.max_front_size < 2 || self.max_front_size > MAX_PARETO_FRONT_SIZE {
            return Err(SolveError::InvalidConfig(
                "pareto.max_front_size must be in 2..=MAX_PARETO_FRONT_SIZE",
            ));
        }
        if self.max_curated_solutions == 0
            || self.max_curated_solutions > MAX_PARETO_CURATED_SOLUTIONS
        {
            return Err(SolveError::InvalidConfig(
                "pareto.max_curated_solutions must be in 1..=MAX_PARETO_CURATED_SOLUTIONS",
            ));
        }
        if let Some(ratio) = self.max_compromise_degradation_ratio
            && (!ratio.is_finite() || ratio < 0.0)
        {
            return Err(SolveError::InvalidConfig(
                "pareto.max_compromise_degradation_ratio must be finite and >= 0.0",
            ));
        }
        Ok(())
    }
}

/// Precompiled macro-axis plan driving passive multi-criteria Pareto capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParetoPlan {
    axis_map: ObjectiveAxisMap,
}

impl ParetoPlan {
    /// Wrap a precompiled [`ObjectiveAxisMap`].
    #[inline]
    pub fn new(axis_map: ObjectiveAxisMap) -> Self {
        Self { axis_map }
    }

    /// Compile a [`ParetoPlan`] directly from an [`IrModel`] and a tag-to-axis projection.
    pub fn from_model<B: Hash + Eq, E: Hash + Eq, C, O>(
        model: &IrModel<B, E, C, O>,
        num_axes: usize,
        tag_to_axis: impl FnMut(&O) -> Option<usize>,
    ) -> Self {
        Self {
            axis_map: model.compile_axis_map(num_axes, tag_to_axis),
        }
    }

    /// Borrow the underlying dense [`ObjectiveAxisMap`].
    #[inline]
    pub fn axis_map(&self) -> &ObjectiveAxisMap {
        &self.axis_map
    }

    /// Total number of macro-axes in this plan.
    #[inline]
    pub fn num_axes(&self) -> usize {
        self.axis_map.num_axes()
    }

    /// Slice of length [`Self::num_axes`] marking which axes carry at least one non-zero-weight term.
    #[inline]
    pub fn active_axes(&self) -> &[bool] {
        self.axis_map.active_axes()
    }

    /// Count of active axes (`active_axes().iter().filter(|&&a| a).count()`).
    #[inline]
    pub fn num_active_axes(&self) -> usize {
        self.axis_map.num_active_axes()
    }

    /// Returns `true` iff at least two axes are active (making multi-criteria trade-offs meaningful).
    #[inline]
    pub fn is_meaningful(&self) -> bool {
        self.axis_map.num_active_axes() >= 2
    }
}

/// Strict activation predicate for passive Pareto capture.
///
/// Returns `true` iff `config.pareto.enabled`, `!config.stop_on_first_solution`, and `plan` is
/// present with at least two active axes (`ParetoPlan::is_meaningful`).
#[inline]
pub fn is_pareto_active(config: &HeuristicConfig, plan: Option<&ParetoPlan>) -> bool {
    config.pareto.enabled
        && !config.stop_on_first_solution
        && plan.is_some_and(ParetoPlan::is_meaningful)
}

/// Role assigned to a curated solution inside a [`ParetoArchive`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ParetoRole {
    /// Pinned global-best scalar incumbent (always Slot 0).
    GlobalBest,
    /// Best solution on one or more active macro-axes (ascending axis indices).
    AxisChampion { axes: Vec<usize> },
    /// Spaced intermediate trade-off selected by normalized max-min distance.
    Compromise,
}

/// Single curated solution snapshot within a [`ParetoArchive`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParetoSolution {
    /// Stable monotonic identifier preserved across archive revisions while retained.
    pub id: u64,
    /// Assigned role in the curated archive.
    pub role: ParetoRole,
    /// Complete verified feasible base-variable assignment.
    pub base_values: Vec<i64>,
    /// Exact scalar objective value.
    pub objective: f64,
    /// Exact score aggregated on each macro-axis `0..num_axes`.
    pub axis_scores: Vec<f64>,
    /// Elapsed wall-clock time (ms) when this solution was recorded.
    pub found_at_ms: u64,
    /// Origin engine that produced this solution.
    #[cfg_attr(feature = "serde", serde(default))]
    pub source: IncumbentSource,
}

/// Curated multi-criteria Pareto archive emitted during or at the end of a solve.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct ParetoArchive {
    /// Monotonic revision counter bumped whenever the underlying front or global best changes.
    pub revision: u64,
    /// Total number of non-dominated solutions currently retained in the internal front.
    pub front_size: usize,
    /// Active axis bitmask (`active_axes[a] == true` iff axis `a` has non-zero objective weight).
    pub active_axes: Vec<bool>,
    /// Curated solutions (Slot 0 = [`ParetoRole::GlobalBest`] when non-empty).
    pub solutions: Vec<ParetoSolution>,
}

impl ParetoArchive {
    /// Returns `true` if the curated archive contains no solutions.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.solutions.is_empty()
    }

    /// Number of curated solutions in this archive.
    #[inline]
    pub fn len(&self) -> usize {
        self.solutions.len()
    }

    /// Returns the pinned [`ParetoRole::GlobalBest`] solution (Slot 0 when non-empty).
    #[inline]
    pub fn global_best(&self) -> Option<&ParetoSolution> {
        self.solutions
            .iter()
            .find(|s| matches!(s.role, ParetoRole::GlobalBest))
            .or_else(|| self.solutions.first())
    }
}

// ---------------------------------------------------------------------------
// Internal helpers: sanitization, ε-dominance, normalized RMS distance
// ---------------------------------------------------------------------------

#[inline]
fn sanitize_f64(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
}

/// Validate `objective` and `axis_scores`, writing sanitized axis scores into `out`.
///
/// Rejects non-finite `objective`, wrong `axis_scores.len()`, or any non-finite active axis score.
/// Normalizes `-0.0 -> 0.0` and replaces non-finite inactive axes with `0.0`.
#[inline]
fn validate_and_sanitize(
    objective: f64,
    axis_scores: &[f64],
    active_axes: &[bool],
    num_axes: usize,
    out: &mut [f64],
) -> Option<f64> {
    if !objective.is_finite() || axis_scores.len() != num_axes {
        return None;
    }
    for (a, (&raw, &is_active)) in axis_scores.iter().zip(active_axes.iter()).enumerate() {
        if is_active {
            if !raw.is_finite() {
                return None;
            }
            out[a] = sanitize_f64(raw);
        } else {
            out[a] = if raw.is_finite() {
                sanitize_f64(raw)
            } else {
                0.0
            };
        }
    }
    Some(sanitize_f64(objective))
}

#[inline]
fn weakly_dominates(active_indices: &[usize], u: &[f64], v: &[f64]) -> bool {
    active_indices.iter().all(|&a| u[a] <= v[a] + PARETO_EPS)
}

#[inline]
fn strictly_dominates(active_indices: &[usize], u: &[f64], v: &[f64]) -> bool {
    weakly_dominates(active_indices, u, v)
        && active_indices.iter().any(|&a| u[a] < v[a] - PARETO_EPS)
}

#[inline]
fn same_profile(active_indices: &[usize], u: &[f64], v: &[f64]) -> bool {
    active_indices
        .iter()
        .all(|&a| (u[a] - v[a]).abs() <= PARETO_EPS)
}

/// Active-axis `[min_a, max_a]` normalization envelope considering only axes with spread `> PARETO_EPS`.
struct AxisBounds {
    /// `(axis_idx, min_val, range)` for every active axis where `range = max - min > PARETO_EPS`.
    spread_axes: Vec<(usize, f64, f64)>,
}

impl AxisBounds {
    fn from_entries<'a>(
        active_indices: &[usize],
        entries: impl IntoIterator<Item = &'a [f64]>,
    ) -> Self {
        let mut mins = vec![f64::INFINITY; active_indices.len()];
        let mut maxs = vec![f64::NEG_INFINITY; active_indices.len()];
        let mut any = false;
        for scores in entries {
            any = true;
            for (k, &a) in active_indices.iter().enumerate() {
                let v = scores[a];
                if v < mins[k] {
                    mins[k] = v;
                }
                if v > maxs[k] {
                    maxs[k] = v;
                }
            }
        }
        if !any {
            return Self {
                spread_axes: Vec::new(),
            };
        }
        let mut spread_axes = Vec::with_capacity(active_indices.len());
        for (k, &a) in active_indices.iter().enumerate() {
            let range = maxs[k] - mins[k];
            if range.is_finite() && range > PARETO_EPS {
                spread_axes.push((a, mins[k], range));
            }
        }
        Self { spread_axes }
    }

    /// Normalized RMS distance in `[0.0, 1.0]` dividing by `spread_axes_count.max(1)`
    /// (never by `active_indices.len()`).
    ///
    /// When `cap_diff_to_unit` is `true`, each per-axis normalized difference `|nu - nv|` is
    /// capped at `1.0` so out-of-envelope extreme champions remain bounded in `[0.0, 1.0]`
    /// without falsely collapsing onto boundary compromises.
    fn rms_distance(&self, u: &[f64], v: &[f64], cap_diff_to_unit: bool) -> f64 {
        if self.spread_axes.is_empty() {
            return 0.0;
        }
        let mut sum_sq = 0.0;
        for &(a, min_val, range) in &self.spread_axes {
            let nu = (u[a] - min_val) / range;
            let nv = (v[a] - min_val) / range;
            let mut diff = (nu - nv).abs();
            if cap_diff_to_unit {
                diff = diff.min(1.0);
            }
            sum_sq += diff * diff;
        }
        let denom = self.spread_axes.len().max(1) as f64;
        (sum_sq / denom).sqrt()
    }
}

// ---------------------------------------------------------------------------
// Internal bounded Pareto front
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct FrontEntry {
    id: u64,
    base_values: Vec<i64>,
    objective: f64,
    axis_scores: Vec<f64>,
    found_at_ms: u64,
    source: IncumbentSource,
}

#[inline]
fn cmp_obj_id(a: &FrontEntry, b: &FrontEntry) -> Ordering {
    a.objective
        .total_cmp(&b.objective)
        .then_with(|| a.id.cmp(&b.id))
}

#[inline]
fn cmp_axis_obj_id(axis: usize, a: &FrontEntry, b: &FrontEntry) -> Ordering {
    a.axis_scores[axis]
        .total_cmp(&b.axis_scores[axis])
        .then_with(|| cmp_obj_id(a, b))
}

/// Bounded internal non-dominated front with pinned global-best tracking and curated selection.
#[derive(Debug, Clone)]
pub(crate) struct ParetoFront {
    active_axes: Vec<bool>,
    active_indices: Vec<usize>,
    num_axes: usize,
    config: ParetoConfig,
    front: Vec<FrontEntry>,
    global_best: Option<FrontEntry>,
    next_id: u64,
    revision: u64,
    sanitized_buf: Vec<f64>,
}

impl ParetoFront {
    pub(crate) fn new(plan: &ParetoPlan, config: ParetoConfig) -> Self {
        let active_axes = plan.active_axes().to_vec();
        let num_axes = plan.num_axes();
        let active_indices: Vec<usize> = active_axes
            .iter()
            .enumerate()
            .filter_map(|(idx, &active)| active.then_some(idx))
            .collect();
        Self {
            active_axes,
            active_indices,
            num_axes,
            config,
            front: Vec::new(),
            global_best: None,
            next_id: 1,
            revision: 0,
            sanitized_buf: vec![0.0; num_axes],
        }
    }

    #[inline]
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn front_len(&self) -> usize {
        self.front.len()
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.global_best.is_none() && self.front.is_empty()
    }

    #[inline]
    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    /// Record an authoritative new global-best incumbent.
    ///
    /// Atomically updates the pinned `global_best` (Slot 0) and attempts to insert the same entry
    /// into the internal non-dominated front sharing the exact same `id`.
    pub(crate) fn insert_global_best(
        &mut self,
        base_values: &[i64],
        objective: f64,
        axis_scores: &[f64],
        found_at_ms: u64,
        source: IncumbentSource,
    ) -> bool {
        self.try_insert_inner(
            base_values,
            objective,
            axis_scores,
            found_at_ms,
            source,
            true,
        )
    }

    /// Attempt to insert a non-incumbent valid candidate into the non-dominated front.
    ///
    /// Never modifies `self.global_best` and performs zero `base_values` clones on rejection.
    pub(crate) fn try_insert_candidate(
        &mut self,
        base_values: &[i64],
        objective: f64,
        axis_scores: &[f64],
        found_at_ms: u64,
        source: IncumbentSource,
    ) -> bool {
        self.try_insert_inner(
            base_values,
            objective,
            axis_scores,
            found_at_ms,
            source,
            false,
        )
    }

    fn try_insert_inner(
        &mut self,
        base_values: &[i64],
        objective: f64,
        axis_scores: &[f64],
        found_at_ms: u64,
        source: IncumbentSource,
        update_global_best: bool,
    ) -> bool {
        // Step 1: validate & sanitize into reusable scratch buffer (0 alloc).
        let Some(objective) = validate_and_sanitize(
            objective,
            axis_scores,
            &self.active_axes,
            self.num_axes,
            &mut self.sanitized_buf,
        ) else {
            return false;
        };

        // Step 2: if authoritative global best, allocate ONE shared_id and pin global_best.
        let shared_id = if update_global_best {
            let id = self.alloc_id();
            self.global_best = Some(FrontEntry {
                id,
                base_values: base_values.to_vec(),
                objective,
                axis_scores: self.sanitized_buf.clone(),
                found_at_ms,
                source,
            });
            self.revision = self.revision.saturating_add(1);
            Some(id)
        } else {
            None
        };

        // Pass 1 — zero-clone fast reject if strictly dominated by any front entry.
        if self
            .front
            .iter()
            .any(|e| strictly_dominates(&self.active_indices, &e.axis_scores, &self.sanitized_buf))
        {
            return update_global_best;
        }

        // Pass 2 — in-place replacement on `same_profile`, plus post-replacement pruning.
        let best_same_idx = self
            .front
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                same_profile(&self.active_indices, &e.axis_scores, &self.sanitized_buf)
            })
            .min_by(|(_, a), (_, b)| cmp_obj_id(a, b))
            .map(|(idx, _)| idx);

        if let Some(replaced_idx) = best_same_idx {
            let improves = update_global_best
                || objective < self.front[replaced_idx].objective - OBJECTIVE_IMPROVEMENT_EPS;
            if !improves {
                return false;
            }
            let entry_id = shared_id.unwrap_or_else(|| self.alloc_id());
            let entry = &mut self.front[replaced_idx];
            entry.id = entry_id;
            if entry.base_values.len() == base_values.len() {
                entry.base_values.copy_from_slice(base_values);
            } else {
                entry.base_values.clear();
                entry.base_values.extend_from_slice(base_values);
            }
            entry.axis_scores.copy_from_slice(&self.sanitized_buf);
            entry.objective = objective;
            entry.found_at_ms = found_at_ms;
            entry.source = source;

            // Prune any other entry strictly dominated by the updated entry (handles ε-intransitivity).
            let active_indices = &self.active_indices;
            let updated_scores = &self.sanitized_buf;
            self.front.retain(|other| {
                other.id == entry_id
                    || !strictly_dominates(active_indices, updated_scores, &other.axis_scores)
            });

            if !update_global_best {
                self.revision = self.revision.saturating_add(1);
            }
            return true;
        }

        // Pass 3 — remove entries strictly dominated by candidate, push, and bound front size.
        let active_indices = &self.active_indices;
        let cand_scores = &self.sanitized_buf;
        self.front
            .retain(|e| !strictly_dominates(active_indices, cand_scores, &e.axis_scores));

        let entry_id = shared_id.unwrap_or_else(|| self.alloc_id());
        self.front.push(FrontEntry {
            id: entry_id,
            base_values: base_values.to_vec(),
            objective,
            axis_scores: self.sanitized_buf.clone(),
            found_at_ms,
            source,
        });

        if !update_global_best {
            self.revision = self.revision.saturating_add(1);
        }

        let max_front = self.config.max_front_size.max(2);
        while self.front.len() > max_front {
            self.evict_most_crowded();
        }

        true
    }

    /// Evict the most crowded entry from `self.front` while protecting `GlobalBest` and
    /// per-active-axis champions, with a guaranteed protected fallback (excluding `GlobalBest`)
    /// when `max_front_size < 1 + num_active_axes`.
    fn evict_most_crowded(&mut self) {
        let n = self.front.len();
        if n <= 1 {
            return;
        }

        // 1. Identify GlobalBest index in `self.front` (by shared id, or fallback to min (obj, id)).
        let global_best_idx = self
            .global_best
            .as_ref()
            .and_then(|gb| self.front.iter().position(|e| e.id == gb.id))
            .or_else(|| {
                self.front
                    .iter()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| cmp_obj_id(a, b))
                    .map(|(idx, _)| idx)
            });

        let mut protected = vec![false; n];
        if let Some(gb_idx) = global_best_idx {
            protected[gb_idx] = true;
        }
        for &a in &self.active_indices {
            if let Some((champ_idx, _)) = self
                .front
                .iter()
                .enumerate()
                .min_by(|(_, ea), (_, eb)| cmp_axis_obj_id(a, ea, eb))
            {
                protected[champ_idx] = true;
            }
        }

        // 2. Compute normalized nearest-neighbor distances across `self.front`.
        let bounds = AxisBounds::from_entries(
            &self.active_indices,
            self.front.iter().map(|e| e.axis_scores.as_slice()),
        );
        let mut nn_dists = vec![f64::INFINITY; n];
        for (i, nn_slot) in nn_dists.iter_mut().enumerate() {
            let mut min_d = f64::INFINITY;
            for (j, other) in self.front.iter().enumerate() {
                if i == j {
                    continue;
                }
                let d = bounds.rms_distance(&self.front[i].axis_scores, &other.axis_scores, false);
                if d < min_d {
                    min_d = d;
                }
            }
            *nn_slot = min_d;
        }

        // Compare two victim indices: prefer smaller nn_dist, then worse (larger) objective, then larger id.
        let pick_victim = |candidates: &[usize]| -> Option<usize> {
            candidates.iter().copied().min_by(|&i, &j| {
                nn_dists[i]
                    .total_cmp(&nn_dists[j])
                    .then_with(|| self.front[j].objective.total_cmp(&self.front[i].objective))
                    .then_with(|| self.front[j].id.cmp(&self.front[i].id))
            })
        };

        let unprotected: Vec<usize> = (0..n).filter(|&i| !protected[i]).collect();
        let victim_idx = if !unprotected.is_empty() {
            pick_victim(&unprotected)
        } else {
            // Protected fallback (guaranteed non-empty because n >= 2 and at most 1 GlobalBest).
            let fallback: Vec<usize> = (0..n).filter(|&i| Some(i) != global_best_idx).collect();
            pick_victim(&fallback)
        };

        if let Some(idx) = victim_idx {
            self.front.remove(idx);
        }
    }

    /// Build the curated archive (`<= config.max_curated_solutions`) from the current state.
    pub(crate) fn build_curated_archive(&self) -> ParetoArchive {
        if self.global_best.is_none() && self.front.is_empty() {
            return ParetoArchive {
                revision: self.revision,
                front_size: 0,
                active_axes: self.active_axes.clone(),
                solutions: Vec::new(),
            };
        }

        let cap = self.config.max_curated_solutions.max(1);

        // Stage 1 — Slot 0 pinned directly from `self.global_best` (defensive fallback to front min).
        let p0: &FrontEntry = match self.global_best.as_ref() {
            Some(gb) => gb,
            None => self
                .front
                .iter()
                .min_by(|a, b| cmp_obj_id(a, b))
                .expect("front is non-empty when global_best is None"),
        };
        let best_obj = p0.objective;

        let mut selected: Vec<(&FrontEntry, ParetoRole)> = Vec::with_capacity(cap);
        selected.push((p0, ParetoRole::GlobalBest));

        // Pool excludes `p0` itself and any entry with `same_profile(e, p0)` (zero duplicate with Slot 0).
        let pool: Vec<&FrontEntry> = self
            .front
            .iter()
            .filter(|e| {
                e.id != p0.id
                    && !same_profile(&self.active_indices, &e.axis_scores, &p0.axis_scores)
            })
            .collect();

        // Stage 2 — Champions per active axis (never blocked by `max_compromise_degradation_ratio`).
        if cap > 1 && !pool.is_empty() {
            let stage2_bounds = AxisBounds::from_entries(
                &self.active_indices,
                std::iter::once(p0.axis_scores.as_slice())
                    .chain(pool.iter().map(|e| e.axis_scores.as_slice())),
            );

            for &a in &self.active_indices {
                let champ_a = std::iter::once(p0)
                    .chain(pool.iter().copied())
                    .min_by(|ea, eb| cmp_axis_obj_id(a, ea, eb))
                    .expect("at least p0 exists");

                if champ_a.id == p0.id || champ_a.axis_scores[a] >= p0.axis_scores[a] - PARETO_EPS {
                    continue;
                }

                // Multi-axis fusion if this champion was already selected for an earlier axis.
                if let Some((_, ParetoRole::AxisChampion { axes })) =
                    selected.iter_mut().find(|(e, _)| e.id == champ_a.id)
                {
                    axes.push(a);
                    continue;
                }

                if selected.len() >= cap {
                    continue;
                }

                let min_dist = selected
                    .iter()
                    .map(|(s, _)| {
                        stage2_bounds.rms_distance(&champ_a.axis_scores, &s.axis_scores, false)
                    })
                    .fold(f64::INFINITY, f64::min);

                if min_dist > MIN_CHAMPION_NORM_DIST {
                    selected.push((champ_a, ParetoRole::AxisChampion { axes: vec![a] }));
                }
            }
        }

        // Stage 3 — Spaced compromises with outlier guard and anti-nadir-distortion normalization.
        if self.config.include_compromises && selected.len() < cap && !pool.is_empty() {
            let within_compromise_budget = |entry: &FrontEntry| -> bool {
                if let Some(ratio) = self.config.max_compromise_degradation_ratio
                    && best_obj > PARETO_EPS
                {
                    let limit = best_obj * (1.0 + ratio) + PARETO_EPS;
                    return entry.objective <= limit;
                }
                true
            };

            let mut eligible_compromises: Vec<&FrontEntry> = pool
                .iter()
                .copied()
                .filter(|cand| {
                    !selected.iter().any(|(s, _)| s.id == cand.id) && within_compromise_budget(cand)
                })
                .collect();

            if !eligible_compromises.is_empty() {
                // Compute Stage 3 normalization bounds over non-outlier solutions only
                // (`{p0}`, non-outlier selected champions, and `eligible_compromises`), so extreme
                // outlier champions never compress normal compromises into `[0.0, 0.01]` while
                // normal champions still preserve the true front scale.
                let stage3_bounds = AxisBounds::from_entries(
                    &self.active_indices,
                    selected
                        .iter()
                        .filter(|(s, _)| s.id == p0.id || within_compromise_budget(s))
                        .map(|(s, _)| s.axis_scores.as_slice())
                        .chain(
                            eligible_compromises
                                .iter()
                                .map(|e| e.axis_scores.as_slice()),
                        ),
                );

                while selected.len() < cap && !eligible_compromises.is_empty() {
                    let mut best_pick: Option<(usize, f64, &FrontEntry)> = None;

                    for (idx, &cand) in eligible_compromises.iter().enumerate() {
                        let min_dist = selected
                            .iter()
                            .map(|(s, _)| {
                                // Cap per-axis diff at 1.0 for out-of-envelope outlier champions.
                                stage3_bounds.rms_distance(&cand.axis_scores, &s.axis_scores, true)
                            })
                            .fold(f64::INFINITY, f64::min);

                        let is_better = match best_pick {
                            None => true,
                            Some((_, best_d, best_entry)) => {
                                if min_dist > best_d + NORM_DIST_TIE_EPS {
                                    true
                                } else if (min_dist - best_d).abs() <= NORM_DIST_TIE_EPS {
                                    cmp_obj_id(cand, best_entry) == Ordering::Less
                                } else {
                                    false
                                }
                            }
                        };

                        if is_better {
                            best_pick = Some((idx, min_dist, cand));
                        }
                    }

                    let Some((chosen_idx, chosen_dist, chosen_entry)) = best_pick else {
                        break;
                    };
                    if chosen_dist < MIN_CURATED_NORM_DIST {
                        break;
                    }
                    selected.push((chosen_entry, ParetoRole::Compromise));
                    eligible_compromises.swap_remove(chosen_idx);
                }
            }
        }

        // Stage 4 — Stable presentation sort:
        // Slot 0 = GlobalBest, then AxisChampion by ascending axes[0], then Compromise by (objective, id).
        selected[1..].sort_by(|(ea, ra), (eb, rb)| match (ra, rb) {
            (ParetoRole::AxisChampion { axes: aa }, ParetoRole::AxisChampion { axes: ab }) => aa
                .first()
                .copied()
                .unwrap_or(usize::MAX)
                .cmp(&ab.first().copied().unwrap_or(usize::MAX))
                .then_with(|| ea.id.cmp(&eb.id)),
            (ParetoRole::AxisChampion { .. }, ParetoRole::Compromise) => Ordering::Less,
            (ParetoRole::Compromise, ParetoRole::AxisChampion { .. }) => Ordering::Greater,
            (ParetoRole::Compromise, ParetoRole::Compromise) => cmp_obj_id(ea, eb),
            _ => Ordering::Equal,
        });

        let solutions: Vec<ParetoSolution> = selected
            .into_iter()
            .map(|(e, role)| ParetoSolution {
                id: e.id,
                role,
                base_values: e.base_values.clone(),
                objective: e.objective,
                axis_scores: e.axis_scores.clone(),
                found_at_ms: e.found_at_ms,
                source: e.source,
            })
            .collect();

        let front_size = self.front.len().max(solutions.len());

        ParetoArchive {
            revision: self.revision,
            front_size,
            active_axes: self.active_axes.clone(),
            solutions,
        }
    }
}

// ---------------------------------------------------------------------------
// Lightweight thread-local Pareto pre-filter (zero locks, no `base_values`)
// ---------------------------------------------------------------------------

/// Lightweight thread-local Pareto pre-filter for portfolio heuristic workers.
///
/// Stores only `(axis_scores, objective)` pairs (`<= max_size`, ~1.2 KB in L1 cache) and rejects
/// locally dominated non-incumbents with zero locking and zero `base_values` cloning before
/// touching the shared hub.
#[cfg(any(test, not(target_arch = "wasm32")))]
#[derive(Debug, Clone)]
pub(crate) struct ParetoFilter {
    active_axes: Vec<bool>,
    active_indices: Vec<usize>,
    num_axes: usize,
    max_size: usize,
    entries: Vec<(Vec<f64>, f64)>,
    sanitized_buf: Vec<f64>,
}

#[cfg(any(test, not(target_arch = "wasm32")))]
impl ParetoFilter {
    pub(crate) fn new(plan: &ParetoPlan, max_size: usize) -> Self {
        let active_axes = plan.active_axes().to_vec();
        let num_axes = plan.num_axes();
        let active_indices: Vec<usize> = active_axes
            .iter()
            .enumerate()
            .filter_map(|(idx, &active)| active.then_some(idx))
            .collect();
        let cap = max_size.max(2);
        Self {
            active_axes,
            active_indices,
            num_axes,
            max_size: cap,
            entries: Vec::with_capacity(cap.min(MAX_PARETO_FRONT_SIZE)),
            sanitized_buf: vec![0.0; num_axes],
        }
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Observe a known-good solution (e.g. local incumbent) to tighten the local dominance filter.
    #[inline]
    pub(crate) fn observe(&mut self, axis_scores: &[f64], objective: f64) {
        let _ = self.try_accept(axis_scores, objective);
    }

    /// Test whether `(axis_scores, objective)` is locally non-dominated and update the filter.
    ///
    /// Returns `true` iff the candidate survived local filtering and should be forwarded to the
    /// shared [`ParetoFront`].
    pub(crate) fn try_accept(&mut self, axis_scores: &[f64], objective: f64) -> bool {
        let Some(objective) = validate_and_sanitize(
            objective,
            axis_scores,
            &self.active_axes,
            self.num_axes,
            &mut self.sanitized_buf,
        ) else {
            return false;
        };

        // Pass 1: fast reject if strictly dominated (0 allocations).
        if self.entries.iter().any(|(e_scores, _)| {
            strictly_dominates(&self.active_indices, e_scores, &self.sanitized_buf)
        }) {
            return false;
        }

        // Pass 2: same_profile in-place replacement + post-replacement pruning.
        let best_same_idx = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, (e_scores, _))| {
                same_profile(&self.active_indices, e_scores, &self.sanitized_buf)
            })
            .min_by(|(_, (_, oa)), (_, (_, ob))| oa.total_cmp(ob))
            .map(|(idx, _)| idx);

        if let Some(replaced_idx) = best_same_idx {
            if objective >= self.entries[replaced_idx].1 - OBJECTIVE_IMPROVEMENT_EPS {
                return false;
            }
            self.entries[replaced_idx]
                .0
                .copy_from_slice(&self.sanitized_buf);
            self.entries[replaced_idx].1 = objective;
            self.prune_dominated_except(replaced_idx);
            return true;
        }

        // Pass 3: remove dominated entries, insert, and bound size.
        let active_indices = &self.active_indices;
        let cand = &self.sanitized_buf;
        self.entries
            .retain(|(e_scores, _)| !strictly_dominates(active_indices, cand, e_scores));

        self.entries.push((self.sanitized_buf.clone(), objective));
        while self.entries.len() > self.max_size {
            self.evict_simple();
        }
        true
    }

    /// Prune all entries strictly dominated by `self.sanitized_buf` except `keep_idx`.
    fn prune_dominated_except(&mut self, mut keep_idx: usize) {
        let mut i = 0;
        while i < self.entries.len() {
            if i != keep_idx
                && strictly_dominates(
                    &self.active_indices,
                    &self.sanitized_buf,
                    &self.entries[i].0,
                )
            {
                self.entries.remove(i);
                if i < keep_idx {
                    keep_idx -= 1;
                }
            } else {
                i += 1;
            }
        }
    }

    /// Fast bounded eviction keeping the best scalar entry and active-axis champions when possible.
    fn evict_simple(&mut self) {
        let n = self.entries.len();
        if n <= 1 {
            return;
        }
        let best_obj_idx = self
            .entries
            .iter()
            .enumerate()
            .min_by(|(_, (_, oa)), (_, (_, ob))| oa.total_cmp(ob))
            .map(|(idx, _)| idx);

        let mut protected = vec![false; n];
        if let Some(idx) = best_obj_idx {
            protected[idx] = true;
        }
        for &a in &self.active_indices {
            if let Some((champ_idx, _)) =
                self.entries
                    .iter()
                    .enumerate()
                    .min_by(|(_, (sa, oa)), (_, (sb, ob))| {
                        sa[a].total_cmp(&sb[a]).then_with(|| oa.total_cmp(ob))
                    })
            {
                protected[champ_idx] = true;
            }
        }

        // Evict worst objective among unprotected entries, with fallback to worst excluding best_obj_idx.
        let victim = (0..n)
            .filter(|&i| !protected[i])
            .max_by(|&i, &j| self.entries[i].1.total_cmp(&self.entries[j].1))
            .or_else(|| {
                (0..n)
                    .filter(|&i| Some(i) != best_obj_idx)
                    .max_by(|&i, &j| self.entries[i].1.total_cmp(&self.entries[j].1))
            });

        if let Some(idx) = victim {
            self.entries.swap_remove(idx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collomatique_model_ir::{IrBuilder, ObjectiveWeight, VarKind};

    fn make_plan_with_active(active: &[bool]) -> ParetoPlan {
        let mut b: IrBuilder<String, String, (), usize> = IrBuilder::new();
        let x = b.declare_base_var("x".to_string(), VarKind::Bool).unwrap();
        let expr = b.var_expr(x);
        for (ax, &is_active) in active.iter().enumerate() {
            let weight = if is_active {
                ObjectiveWeight::integer(1)
            } else {
                ObjectiveWeight::ZERO
            };
            b.add_objective_tagged(weight, expr, ax);
        }
        let model = b.build().unwrap();
        ParetoPlan::from_model(&model, active.len(), |&tag| Some(tag))
    }

    fn assert_pairwise_non_dominated(front: &ParetoFront) {
        for (i, a) in front.front.iter().enumerate() {
            for (j, b) in front.front.iter().enumerate() {
                if i == j {
                    continue;
                }
                assert!(
                    !strictly_dominates(&front.active_indices, &a.axis_scores, &b.axis_scores),
                    "entry {} ({:?}) strictly dominates entry {} ({:?})",
                    a.id,
                    a.axis_scores,
                    b.id,
                    b.axis_scores
                );
            }
        }
    }

    #[test]
    fn pareto_config_default_and_validation() {
        let cfg = ParetoConfig::default();
        assert!(cfg.enabled);
        assert!(!cfg.include_compromises);
        assert_eq!(cfg.max_front_size, DEFAULT_PARETO_FRONT_SIZE);
        assert_eq!(cfg.max_front_size, 32);
        assert_eq!(cfg.max_curated_solutions, DEFAULT_PARETO_CURATED_SOLUTIONS);
        assert_eq!(cfg.max_curated_solutions, 8);
        assert_eq!(cfg.emit_interval_ms, DEFAULT_PARETO_EMIT_INTERVAL_MS);
        assert_eq!(cfg.emit_interval_ms, 500);
        assert_eq!(
            cfg.max_compromise_degradation_ratio,
            Some(DEFAULT_PARETO_MAX_COMPROMISE_DEGRADATION_RATIO)
        );
        assert!(cfg.validate().is_ok());

        for bad_front in [0, 1, MAX_PARETO_FRONT_SIZE + 1] {
            let bad = ParetoConfig {
                max_front_size: bad_front,
                ..Default::default()
            };
            assert!(matches!(bad.validate(), Err(SolveError::InvalidConfig(_))));
        }

        for bad_curated in [0, MAX_PARETO_CURATED_SOLUTIONS + 1] {
            let bad = ParetoConfig {
                max_curated_solutions: bad_curated,
                ..Default::default()
            };
            assert!(matches!(bad.validate(), Err(SolveError::InvalidConfig(_))));
        }

        for bad_ratio in [-0.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let bad = ParetoConfig {
                max_compromise_degradation_ratio: Some(bad_ratio),
                ..Default::default()
            };
            assert!(matches!(bad.validate(), Err(SolveError::InvalidConfig(_))));
        }

        // Valid boundary values.
        let boundary = ParetoConfig {
            enabled: false,
            max_front_size: 2,
            max_curated_solutions: 1,
            emit_interval_ms: 0,
            include_compromises: false,
            max_compromise_degradation_ratio: Some(0.0),
        };
        assert!(boundary.validate().is_ok());

        let max_boundary = ParetoConfig {
            enabled: true,
            max_front_size: MAX_PARETO_FRONT_SIZE,
            max_curated_solutions: MAX_PARETO_CURATED_SOLUTIONS,
            emit_interval_ms: 1000,
            include_compromises: true,
            max_compromise_degradation_ratio: None,
        };
        assert!(max_boundary.validate().is_ok());
    }

    #[test]
    fn is_pareto_active_checks_enabled_stop_on_first_and_active_axes() {
        let plan_0 = make_plan_with_active(&[false, false]);
        let plan_1 = make_plan_with_active(&[true, false, false]);
        let plan_2 = make_plan_with_active(&[true, false, true]);

        assert!(!plan_0.is_meaningful());
        assert!(!plan_1.is_meaningful());
        assert!(plan_2.is_meaningful());
        assert_eq!(plan_2.num_axes(), 3);
        assert_eq!(plan_2.num_active_axes(), 2);
        assert_eq!(plan_2.active_axes(), &[true, false, true]);

        let mut cfg = HeuristicConfig::default();
        assert!(!is_pareto_active(&cfg, None));
        assert!(!is_pareto_active(&cfg, Some(&plan_0)));
        assert!(!is_pareto_active(&cfg, Some(&plan_1)));
        assert!(is_pareto_active(&cfg, Some(&plan_2)));

        cfg.stop_on_first_solution = true;
        assert!(!is_pareto_active(&cfg, Some(&plan_2)));

        cfg.stop_on_first_solution = false;
        cfg.pareto.enabled = false;
        assert!(!is_pareto_active(&cfg, Some(&plan_2)));
    }

    #[test]
    fn dominance_same_profile_sanitization_and_non_finite_rejection() {
        let plan = make_plan_with_active(&[true, true, false]);
        let mut front = ParetoFront::new(&plan, ParetoConfig::default());
        assert!(front.is_empty());

        // Reject wrong length, non-finite objective, non-finite active axis.
        assert!(!front.try_insert_candidate(&[1], 10.0, &[1.0, 2.0], 0, IncumbentSource::Unknown));
        assert!(!front.try_insert_candidate(
            &[1],
            f64::NAN,
            &[1.0, 2.0, 0.0],
            0,
            IncumbentSource::Unknown
        ));
        assert!(!front.try_insert_candidate(
            &[1],
            f64::INFINITY,
            &[1.0, 2.0, 0.0],
            0,
            IncumbentSource::Unknown
        ));
        assert!(!front.try_insert_candidate(
            &[1],
            10.0,
            &[f64::NAN, 2.0, 0.0],
            0,
            IncumbentSource::Unknown
        ));
        assert!(!front.try_insert_candidate(
            &[1],
            10.0,
            &[1.0, f64::NEG_INFINITY, 0.0],
            0,
            IncumbentSource::Unknown
        ));
        assert!(front.is_empty());

        // Non-finite inactive axis is sanitized to 0.0 and -0.0 becomes +0.0.
        assert!(front.insert_global_best(
            &[10],
            -0.0,
            &[-0.0, 5.0, f64::NAN],
            1,
            IncumbentSource::HeuristicWorker(0)
        ));
        assert_eq!(front.front_len(), 1);
        let entry = &front.front[0];
        assert!(entry.objective.is_sign_positive() && entry.objective == 0.0);
        assert!(entry.axis_scores[0].is_sign_positive() && entry.axis_scores[0] == 0.0);
        assert_eq!(entry.axis_scores[2], 0.0);

        // Strictly dominated candidate is rejected.
        assert!(!front.try_insert_candidate(
            &[11],
            20.0,
            &[0.0, 6.0, 0.0],
            2,
            IncumbentSource::HeuristicWorker(0)
        ));
        assert_eq!(front.front_len(), 1);

        // Same profile with equal or worse objective is rejected.
        assert!(!front.try_insert_candidate(
            &[12],
            0.0,
            &[0.5e-6, 5.0, 99.0],
            3,
            IncumbentSource::HeuristicWorker(0)
        ));
        assert_eq!(front.front_len(), 1);

        // Non-dominated trade-off enters.
        assert!(front.try_insert_candidate(
            &[20],
            8.0,
            &[4.0, 1.0, 0.0],
            4,
            IncumbentSource::HeuristicWorker(1)
        ));
        assert_eq!(front.front_len(), 2);

        // Same profile with strictly better scalar objective replaces in place.
        let prev_rev = front.revision();
        assert!(front.try_insert_candidate(
            &[21],
            7.5,
            &[4.0, 1.0, 0.0],
            5,
            IncumbentSource::ExternalExact
        ));
        assert_eq!(front.front_len(), 2);
        assert!(front.revision() > prev_rev);
        let replaced = front
            .front
            .iter()
            .find(|e| e.base_values == vec![21])
            .unwrap();
        assert_eq!(replaced.objective, 7.5);
        assert_eq!(replaced.source, IncumbentSource::ExternalExact);
        assert_pairwise_non_dominated(&front);
    }

    #[test]
    fn epsilon_intransitivity_post_replacement_pruning_maintains_non_dominance() {
        let plan = make_plan_with_active(&[true, true]);
        let mut front = ParetoFront::new(&plan, ParetoConfig::default());

        // A = (0.0, 1.5e-6), B = (1.5e-6, 0.0): mutually non-dominated with PARETO_EPS = 1e-6.
        assert!(front.insert_global_best(
            &[1],
            10.0,
            &[0.0, 1.5e-6],
            1,
            IncumbentSource::HeuristicWorker(0)
        ));
        assert!(front.try_insert_candidate(
            &[2],
            10.0,
            &[1.5e-6, 0.0],
            2,
            IncumbentSource::HeuristicWorker(0)
        ));
        assert_eq!(front.front_len(), 2);
        assert_pairwise_non_dominated(&front);

        // C = (0.0, 0.6e-6) is same_profile with A (|1.5e-6 - 0.6e-6| = 0.9e-6 <= 1e-6),
        // NOT same_profile with B (|1.5e-6 - 0.0| = 1.5e-6 > 1e-6), improves scalar objective,
        // and once replacing A, strictly dominates B (0.0 < 1.5e-6 - 1e-6 and 0.6e-6 <= 0.0 + 1e-6)!
        assert!(front.insert_global_best(
            &[3],
            9.0,
            &[0.0, 0.6e-6],
            3,
            IncumbentSource::HeuristicWorker(0)
        ));
        assert_eq!(front.front_len(), 1);
        assert_eq!(front.front[0].base_values, vec![3]);
        assert_pairwise_non_dominated(&front);
    }

    #[test]
    fn crowding_eviction_bounds_front_size_and_handles_protected_fallback() {
        // Case A: max_front_size = 4 with 20 convex trade-off points.
        let plan2 = make_plan_with_active(&[true, true]);
        let cfg4 = ParetoConfig {
            max_front_size: 4,
            ..Default::default()
        };
        let mut front = ParetoFront::new(&plan2, cfg4);
        // GlobalBest in the middle of the convex front.
        assert!(front.insert_global_best(
            &[10],
            50.0,
            &[10.0, 10.0],
            0,
            IncumbentSource::HeuristicWorker(0)
        ));
        for k in 0..20 {
            if k == 10 {
                continue;
            }
            let x = k as f64;
            let y = 20.0 - x;
            let obj = 60.0 + (x - 10.0).abs();
            front.try_insert_candidate(&[k], obj, &[x, y], k as u64, IncumbentSource::Unknown);
            assert!(front.front_len() <= 4);
            assert_pairwise_non_dominated(&front);
        }
        assert_eq!(front.front_len(), 4);
        // GlobalBest and both extreme champions (x=0 and y=1) must be protected.
        let gb_id = front.global_best.as_ref().unwrap().id;
        assert!(front.front.iter().any(|e| e.id == gb_id));
        assert!(front.front.iter().any(|e| e.axis_scores[0] == 0.0));
        assert!(front.front.iter().any(|e| e.axis_scores[1] == 1.0));

        // Case B: extreme boundary max_front_size = 2 with 4 active axes (1 + 4 > 2 => all protected).
        // Must terminate via protected fallback without ever evicting GlobalBest!
        let plan4 = make_plan_with_active(&[true, true, true, true]);
        let cfg2 = ParetoConfig {
            max_front_size: 2,
            ..Default::default()
        };
        let mut tight = ParetoFront::new(&plan4, cfg2);
        assert!(tight.insert_global_best(
            &[0],
            100.0,
            &[10.0, 10.0, 10.0, 10.0],
            0,
            IncumbentSource::HeuristicWorker(0)
        ));
        let tight_gb_id = tight.global_best.as_ref().unwrap().id;
        // Insert 4 distinct axis champions (all mutually non-dominated with GlobalBest).
        let champs = [
            (&[1][..], 120.0, [1.0, 20.0, 20.0, 20.0]),
            (&[2][..], 130.0, [20.0, 1.0, 20.0, 20.0]),
            (&[3][..], 140.0, [20.0, 20.0, 1.0, 20.0]),
            (&[4][..], 150.0, [20.0, 20.0, 20.0, 1.0]),
        ];
        for (idx, (vals, obj, scores)) in champs.iter().enumerate() {
            tight.try_insert_candidate(
                vals,
                *obj,
                scores,
                idx as u64 + 1,
                IncumbentSource::HeuristicWorker(1),
            );
            assert!(tight.front_len() <= 2);
            assert!(
                tight.front.iter().any(|e| e.id == tight_gb_id),
                "GlobalBest must never be evicted by protected fallback"
            );
            assert_pairwise_non_dominated(&tight);
        }
        let archive = tight.build_curated_archive();
        assert_eq!(archive.solutions[0].id, tight_gb_id);
        assert_eq!(archive.solutions[0].role, ParetoRole::GlobalBest);
    }

    #[test]
    fn global_best_is_pinned_and_shares_id_without_non_incumbent_override() {
        let plan = make_plan_with_active(&[true, true]);
        let mut front = ParetoFront::new(&plan, ParetoConfig::default());

        assert!(front.insert_global_best(
            &[1, 2],
            50.0,
            &[25.0, 25.0],
            10,
            IncumbentSource::HeuristicWorker(0)
        ));
        let gb_id = front.global_best.as_ref().unwrap().id;
        assert_eq!(front.front[0].id, gb_id);

        // Even if a non-incumbent arrives with a lower scalar objective, try_insert_candidate
        // must NEVER mutate self.global_best or dislodge Slot 0.
        assert!(front.try_insert_candidate(
            &[3, 4],
            40.0,
            &[10.0, 30.0],
            20,
            IncumbentSource::HeuristicWorker(1)
        ));
        let archive = front.build_curated_archive();
        assert_eq!(archive.solutions.len(), 2);
        assert_eq!(archive.solutions[0].role, ParetoRole::GlobalBest);
        assert_eq!(archive.solutions[0].id, gb_id);
        assert_eq!(archive.solutions[0].base_values, vec![1, 2]);
        assert_eq!(archive.solutions[0].objective, 50.0);

        // A same_profile non-incumbent also never duplicates Slot 0 in the curated archive.
        assert!(front.try_insert_candidate(
            &[5, 6],
            45.0,
            &[25.0, 25.0],
            25,
            IncumbentSource::ExternalExact
        ));
        let archive2 = front.build_curated_archive();
        assert_eq!(archive2.solutions.len(), 2);
        assert_eq!(archive2.solutions[0].id, gb_id);
        assert_eq!(archive2.solutions[0].base_values, vec![1, 2]);

        // Authoritative insert_global_best updates Slot 0 with a new shared_id.
        assert!(front.insert_global_best(
            &[7, 8],
            35.0,
            &[15.0, 20.0],
            30,
            IncumbentSource::ExternalExact
        ));
        let new_gb_id = front.global_best.as_ref().unwrap().id;
        assert!(new_gb_id > gb_id);
        assert!(front.front.iter().any(|e| e.id == new_gb_id));
        let archive3 = front.build_curated_archive();
        assert_eq!(archive3.solutions[0].id, new_gb_id);
        assert_eq!(archive3.solutions[0].base_values, vec![7, 8]);
        assert_eq!(archive3.solutions[0].source, IncumbentSource::ExternalExact);
    }

    #[test]
    fn curated_selection_excludes_compromises_by_default() {
        let plan = make_plan_with_active(&[true, true, true]);
        let mut front = ParetoFront::new(&plan, ParetoConfig::default());

        front.insert_global_best(
            &[0],
            100.0,
            &[0.0, 50.0, 50.0],
            1,
            IncumbentSource::HeuristicWorker(0),
        );
        front.try_insert_candidate(
            &[1],
            140.0,
            &[80.0, 5.0, 5.0],
            2,
            IncumbentSource::HeuristicWorker(1),
        );
        front.try_insert_candidate(
            &[2],
            110.0,
            &[30.0, 30.0, 30.0],
            3,
            IncumbentSource::HeuristicWorker(0),
        );
        front.try_insert_candidate(
            &[3],
            120.0,
            &[55.0, 18.0, 18.0],
            4,
            IncumbentSource::ExternalExact,
        );

        let archive = front.build_curated_archive();
        assert_eq!(archive.front_size, 4);
        assert_eq!(archive.solutions.len(), 2);
        assert_eq!(archive.solutions[0].role, ParetoRole::GlobalBest);
        assert_eq!(
            archive.solutions[1].role,
            ParetoRole::AxisChampion { axes: vec![1, 2] }
        );
        assert!(
            !archive
                .solutions
                .iter()
                .any(|s| matches!(s.role, ParetoRole::Compromise))
        );
    }

    #[test]
    fn curated_selection_deduplicates_global_best_fuses_multi_axis_champions_and_sorts() {
        let plan = make_plan_with_active(&[true, true, true]);
        let mut front = ParetoFront::new(
            &plan,
            ParetoConfig {
                include_compromises: true,
                ..Default::default()
            },
        );

        // GlobalBest is already best on axis 0 (0.0), mid on axes 1 & 2.
        front.insert_global_best(
            &[0],
            100.0,
            &[0.0, 50.0, 50.0],
            1,
            IncumbentSource::HeuristicWorker(0),
        );
        // Single solution that is simultaneously champion on BOTH axis 1 AND axis 2.
        front.try_insert_candidate(
            &[1],
            140.0,
            &[80.0, 5.0, 5.0],
            2,
            IncumbentSource::HeuristicWorker(1),
        );
        // Two well-separated compromises.
        front.try_insert_candidate(
            &[2],
            110.0,
            &[30.0, 30.0, 30.0],
            3,
            IncumbentSource::HeuristicWorker(0),
        );
        front.try_insert_candidate(
            &[3],
            120.0,
            &[55.0, 18.0, 18.0],
            4,
            IncumbentSource::ExternalExact,
        );

        let archive = front.build_curated_archive();
        assert_eq!(archive.solutions.len(), 4);
        assert_eq!(archive.solutions[0].role, ParetoRole::GlobalBest);
        assert_eq!(archive.solutions[0].base_values, vec![0]);

        // Axis 0 champion was GlobalBest (not duplicated); axes 1 & 2 fused into one champion.
        assert_eq!(
            archive.solutions[1].role,
            ParetoRole::AxisChampion { axes: vec![1, 2] }
        );
        assert_eq!(archive.solutions[1].base_values, vec![1]);

        // Compromises sorted by ascending (objective, id).
        assert_eq!(archive.solutions[2].role, ParetoRole::Compromise);
        assert_eq!(archive.solutions[2].objective, 110.0);
        assert_eq!(archive.solutions[3].role, ParetoRole::Compromise);
        assert_eq!(archive.solutions[3].objective, 120.0);

        // Stable IDs preserved across re-builds.
        let ids_before: Vec<u64> = archive.solutions.iter().map(|s| s.id).collect();
        let archive_again = front.build_curated_archive();
        let ids_after: Vec<u64> = archive_again.solutions.iter().map(|s| s.id).collect();
        assert_eq!(ids_before, ids_after);
    }

    #[test]
    fn constant_active_axis_does_not_shrink_rms_distance() {
        // 4 active axes, where axes 2 and 3 are constant across the entire front.
        // Only axes 0 and 1 vary; a compromise at 6% separation on axes 0 & 1 must pass
        // MIN_CURATED_NORM_DIST (0.05) because RMS divides by spread_axes_count (= 2), not 4.
        let plan = make_plan_with_active(&[true, true, true, true]);
        let mut front = ParetoFront::new(
            &plan,
            ParetoConfig {
                include_compromises: true,
                ..Default::default()
            },
        );

        front.insert_global_best(
            &[0],
            100.0,
            &[0.0, 100.0, 42.0, 7.0],
            1,
            IncumbentSource::HeuristicWorker(0),
        );
        front.try_insert_candidate(
            &[1],
            110.0,
            &[100.0, 0.0, 42.0, 7.0],
            2,
            IncumbentSource::HeuristicWorker(0),
        );
        // Compromise 6% away from GlobalBest along the (0, 1) trade-off line:
        // Normalized delta on axes 0 & 1 is (0.06, -0.06).
        // With spread_axes_count = 2: sqrt((0.06^2 + 0.06^2) / 2) = 0.06 >= 0.05 (ADMITTED).
        // If erroneously divided by active_indices.len() = 4: sqrt(0.0072 / 4) = 0.0424 < 0.05 (REJECTED)!
        front.try_insert_candidate(
            &[2],
            102.0,
            &[6.0, 94.0, 42.0, 7.0],
            3,
            IncumbentSource::HeuristicWorker(0),
        );

        let archive = front.build_curated_archive();
        assert_eq!(archive.solutions.len(), 3);
        assert_eq!(archive.solutions[2].role, ParetoRole::Compromise);
        assert_eq!(archive.solutions[2].base_values, vec![2]);
    }

    #[test]
    fn extreme_outlier_champion_is_admitted_and_does_not_distort_stage3_compromises() {
        let plan = make_plan_with_active(&[true, true]);
        let mut front = ParetoFront::new(
            &plan,
            ParetoConfig {
                include_compromises: true,
                ..Default::default()
            },
        );

        // GlobalBest: obj = 100, axes = [50, 50].
        front.insert_global_best(
            &[0],
            100.0,
            &[50.0, 50.0],
            1,
            IncumbentSource::HeuristicWorker(0),
        );
        // Extreme axis-1 champion: obj = 100_000 (1000x worse than GlobalBest!), axes = [100_000, 0].
        // Stage 2 must still admit it (outlier guard never blocks AxisChampion).
        front.try_insert_candidate(
            &[1],
            100_000.0,
            &[100_000.0, 0.0],
            2,
            IncumbentSource::HeuristicWorker(1),
        );
        // Axis-0 champion within normal range: obj = 120, axes = [10, 80].
        front.try_insert_candidate(
            &[2],
            120.0,
            &[10.0, 80.0],
            3,
            IncumbentSource::HeuristicWorker(1),
        );
        // Normal compromises clustered in [30..80, 20..70] (eligible: obj <= 400).
        // If Stage 3 bounds erroneously included the extreme champion (100_000 on axis 0),
        // axis-0 spread would be 100_000 and normal points separated by 15 on axis 0 would look
        // ~0.00015 apart! With Stage 3 bounds computed over non-outlier solutions only
        // (`{p0}`, non-outlier selected champions, and `eligible_compromises`) and per-axis
        // normalized differences capped via `|nu - nv|.min(1.0)`, all distinct normal compromises
        // are cleanly separated.
        front.try_insert_candidate(
            &[3],
            105.0,
            &[30.0, 65.0],
            4,
            IncumbentSource::HeuristicWorker(0),
        );
        front.try_insert_candidate(
            &[4],
            110.0,
            &[70.0, 35.0],
            5,
            IncumbentSource::HeuristicWorker(0),
        );
        front.try_insert_candidate(
            &[5],
            115.0,
            &[90.0, 20.0],
            6,
            IncumbentSource::HeuristicWorker(0),
        );

        let archive = front.build_curated_archive();
        // Extreme champion [1] must be admitted as AxisChampion { axes: [1] }.
        assert!(archive.solutions.iter().any(|s| {
            s.base_values == vec![1] && s.role == ParetoRole::AxisChampion { axes: vec![1] }
        }));
        // Normal compromises must NOT be compressed away by the extreme champion.
        let compromises: Vec<&ParetoSolution> = archive
            .solutions
            .iter()
            .filter(|s| s.role == ParetoRole::Compromise)
            .collect();
        assert_eq!(compromises.len(), 3);
    }

    #[test]
    fn curated_selection_filters_near_duplicates_and_respects_outlier_guard_modes() {
        let plan = make_plan_with_active(&[true, true]);
        let with_compromises = ParetoConfig {
            include_compromises: true,
            ..Default::default()
        };

        // 1. Default outlier guard (ratio = Some(3.0), best_obj = 100 => limit = 400).
        let mut front = ParetoFront::new(&plan, with_compromises.clone());
        front.insert_global_best(&[0], 100.0, &[0.0, 100.0], 1, IncumbentSource::Unknown);
        // Axis 1 champion (obj = 900, allowed by Stage 2 despite > 400).
        front.try_insert_candidate(&[1], 900.0, &[100.0, 0.0], 2, IncumbentSource::Unknown);
        // Outlier non-champion compromise (obj = 500 > 400 => filtered out by Stage 3).
        front.try_insert_candidate(&[2], 500.0, &[60.0, 40.0], 3, IncumbentSource::Unknown);
        // Eligible compromise far from GlobalBest (obj = 200 <= 400).
        front.try_insert_candidate(&[3], 200.0, &[40.0, 60.0], 4, IncumbentSource::Unknown);
        // Near-duplicate of [3] (< 0.05 normalized distance => filtered out).
        front.try_insert_candidate(&[4], 205.0, &[39.5, 60.5], 5, IncumbentSource::Unknown);

        let archive = front.build_curated_archive();
        assert_eq!(archive.solutions.len(), 3);
        assert!(archive.solutions.iter().any(|s| s.base_values == vec![0]));
        assert!(archive.solutions.iter().any(|s| s.base_values == vec![1]));
        assert!(archive.solutions.iter().any(|s| s.base_values == vec![3]));
        assert!(!archive.solutions.iter().any(|s| s.base_values == vec![2]));
        assert!(!archive.solutions.iter().any(|s| s.base_values == vec![4]));

        // 2. Guard disabled when `max_compromise_degradation_ratio == None`: [2] is admitted.
        let mut front_no_guard = ParetoFront::new(
            &plan,
            ParetoConfig {
                include_compromises: true,
                max_compromise_degradation_ratio: None,
                ..Default::default()
            },
        );
        front_no_guard.insert_global_best(&[0], 100.0, &[0.0, 100.0], 1, IncumbentSource::Unknown);
        front_no_guard.try_insert_candidate(
            &[1],
            900.0,
            &[100.0, 0.0],
            2,
            IncumbentSource::Unknown,
        );
        front_no_guard.try_insert_candidate(
            &[2],
            500.0,
            &[60.0, 40.0],
            3,
            IncumbentSource::Unknown,
        );
        let archive_no_guard = front_no_guard.build_curated_archive();
        assert!(
            archive_no_guard
                .solutions
                .iter()
                .any(|s| s.base_values == vec![2] && s.role == ParetoRole::Compromise)
        );

        // 3. Guard automatically bypassed when `best_obj <= 0.0` (0.0 or negative objectives).
        for best_obj in [0.0, -50.0] {
            let mut front_non_pos = ParetoFront::new(&plan, with_compromises.clone());
            front_non_pos.insert_global_best(
                &[0],
                best_obj,
                &[0.0, 100.0],
                1,
                IncumbentSource::Unknown,
            );
            front_non_pos.try_insert_candidate(
                &[1],
                500.0,
                &[100.0, 0.0],
                2,
                IncumbentSource::Unknown,
            );
            front_non_pos.try_insert_candidate(
                &[2],
                250.0,
                &[50.0, 50.0],
                3,
                IncumbentSource::Unknown,
            );
            let archive_non_pos = front_non_pos.build_curated_archive();
            assert!(
                archive_non_pos
                    .solutions
                    .iter()
                    .any(|s| s.base_values == vec![2] && s.role == ParetoRole::Compromise),
                "compromise must not be blocked when best_obj = {best_obj}"
            );
        }
    }

    #[test]
    fn curated_selection_respects_max_curated_solutions_cap() {
        let plan = make_plan_with_active(&[true, true]);
        let mut front = ParetoFront::new(
            &plan,
            ParetoConfig {
                max_front_size: 32,
                max_curated_solutions: 8,
                include_compromises: true,
                ..Default::default()
            },
        );
        front.insert_global_best(&[10], 100.0, &[10.0, 10.0], 0, IncumbentSource::Unknown);
        for k in 0..=20 {
            if k == 10 {
                continue;
            }
            let x = k as f64;
            let y = 20.0 - x;
            let obj = 100.0 + (x - 10.0).abs();
            front.try_insert_candidate(&[k], obj, &[x, y], k as u64, IncumbentSource::Unknown);
        }
        let archive = front.build_curated_archive();
        assert_eq!(archive.len(), 8);
        assert_eq!(archive.front_size, front.front_len());
        assert_eq!(archive.global_best().unwrap().base_values, vec![10]);
    }

    #[test]
    fn pareto_filter_rejects_dominated_accepts_nondominated_and_bounds_capacity() {
        let plan = make_plan_with_active(&[true, true]);
        let mut filter = ParetoFilter::new(&plan, 4);
        assert!(filter.is_empty());

        // Reject invalid input.
        assert!(!filter.try_accept(&[f64::NAN, 1.0], 10.0));
        assert!(!filter.try_accept(&[1.0], 10.0));
        assert!(filter.is_empty());

        // Observe initial incumbent.
        filter.observe(&[10.0, 10.0], 20.0);
        assert_eq!(filter.len(), 1);

        // Dominated candidate rejected.
        assert!(!filter.try_accept(&[12.0, 15.0], 27.0));
        assert!(!filter.try_accept(&[10.0, 10.0], 20.0));
        assert_eq!(filter.len(), 1);

        // Same profile with better scalar accepted in place.
        assert!(filter.try_accept(&[10.0, 10.0], 19.0));
        assert_eq!(filter.len(), 1);

        // Distinct trade-offs accepted and bounded to max_size = 4.
        for k in 0..10 {
            let x = k as f64;
            let y = 20.0 - x;
            assert!(filter.try_accept(&[x, y], 25.0 + x));
            assert!(filter.len() <= 4);
        }
        assert_eq!(filter.len(), 4);
    }
}
