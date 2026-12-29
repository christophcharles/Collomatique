//! Candidate solution storage for the IR solver dashboard (Plan 6, ready for Plan 8).
//!
//! Decouples the solution currently inspected/imported in the dashboard from the raw
//! solver event stream so Plan 8's multi-criteria Pareto archive only needs to populate
//! additional entries and add a selector UI without restructuring `Dialog`.

use collomatique_constraints_colloscopes::ColloscopeParetoAxis;
use collomatique_ir_solver::{IncumbentSolution, IncumbentSource, ParetoRole};
use collomatique_state_colloscopes::colloscopes::Colloscope;

use super::score_breakdown::ScoreBreakdown;

/// Default display label for the global best candidate when only one solution is present.
pub const GLOBAL_BEST_LABEL: &str = "Meilleure solution";

/// Display label for the global best candidate when multiple Pareto solutions are shown.
pub const MULTI_GLOBAL_BEST_LABEL: &str = "Meilleure globale";

/// Tolerance used for normalized axis spans when locating nearest Pareto neighbors.
const AXIS_SPAN_EPS: f64 = 1e-6;

/// Derive the 4 domain macro-axis scores directly from a [`ScoreBreakdown`].
///
/// Allows `upsert_global_best` to populate Slot `0`'s macro-axis vector immediately upon
/// receiving `WorkerMsg::Incumbent`, avoiding any temporary highlight or delta flicker
/// between throttled `ParetoArchive` updates.
pub fn axis_scores_from_breakdown(breakdown: &ScoreBreakdown) -> Vec<f64> {
    let mut scores = vec![0.0_f64; ColloscopeParetoAxis::COUNT];
    for item in &breakdown.items {
        if item.score.is_finite() {
            let idx = ColloscopeParetoAxis::from_tag(item.tag).index();
            scores[idx] += item.score;
        }
    }
    for v in &mut scores {
        if !v.is_finite() || *v == 0.0 {
            *v = 0.0;
        }
    }
    scores
}

/// Engine origin that produced a [`CandidateSolution`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CandidateOrigin {
    HeuristicWorker(usize),
    Exact,
    #[default]
    Unknown,
}

impl CandidateOrigin {
    /// Convert an [`IncumbentSource`] into a [`CandidateOrigin`].
    pub fn from_incumbent_source(source: IncumbentSource) -> Self {
        match source {
            IncumbentSource::HeuristicWorker(id) => Self::HeuristicWorker(id),
            IncumbentSource::ExternalExact => Self::Exact,
            IncumbentSource::Unknown => Self::Unknown,
        }
    }

    /// Short human-readable French label for dashboard headers and badges.
    pub fn short_label(self) -> String {
        match self {
            Self::HeuristicWorker(id) => format!("Heuristique {}", id + 1),
            Self::Exact => "HiGHS".to_string(),
            Self::Unknown => "Solveur".to_string(),
        }
    }
}

/// A decoded, inspectable, and importable candidate solution.
#[derive(Debug, Clone)]
pub struct CandidateSolution {
    #[allow(dead_code)] // Monotonic UI-local candidate identity.
    pub id: u64,
    pub pareto_id: Option<u64>,
    pub role: ParetoRole,
    pub label: String,
    pub solution: IncumbentSolution,
    pub colloscope: Colloscope,
    pub breakdown: ScoreBreakdown,
    pub axis_scores: Vec<f64>,
    #[allow(dead_code)] // Candidate discovery timestamp metadata.
    pub found_at_ms: u64,
    pub origin: CandidateOrigin,
}

/// Decoded candidate payload streamed off the UI thread from `run_worker`.
#[derive(Debug, Clone)]
pub struct PreparedCandidate {
    pub pareto_id: u64,
    pub role: ParetoRole,
    pub label: String,
    pub solution: IncumbentSolution,
    pub colloscope: Colloscope,
    pub breakdown: ScoreBreakdown,
    pub axis_scores: Vec<f64>,
    pub found_at_ms: u64,
    pub origin: CandidateOrigin,
}

impl CandidateSolution {
    /// Exact objective value of this candidate solution.
    #[inline]
    pub fn objective(&self) -> f64 {
        self.solution.objective
    }

    /// Dense base-variable assignment vector for minimap projection.
    #[inline]
    pub fn base_values(&self) -> &[i64] {
        &self.solution.base_values
    }
}

/// Ordered store of candidate solutions with a bounded selection cursor and
/// stable multi-criteria selection preservation across live Pareto updates.
#[derive(Debug, Clone)]
pub struct CandidateStore {
    candidates: Vec<CandidateSolution>,
    selected_index: usize,
    following_global_best: bool,
    front_size: usize,
    active_axes: Vec<bool>,
    next_id: u64,
}

impl Default for CandidateStore {
    fn default() -> Self {
        Self::new()
    }
}

impl CandidateStore {
    /// Create an empty [`CandidateStore`] following Slot `0` (`GlobalBest`).
    pub fn new() -> Self {
        Self {
            candidates: Vec::new(),
            selected_index: 0,
            following_global_best: true,
            front_size: 0,
            active_axes: Vec::new(),
            next_id: 0,
        }
    }

    /// Remove all stored candidates and reset selection to follow Slot `0`.
    pub fn clear(&mut self) {
        self.candidates.clear();
        self.selected_index = 0;
        self.following_global_best = true;
        self.front_size = 0;
        self.active_axes.clear();
    }

    fn alloc_id(&mut self) -> u64 {
        self.next_id = self.next_id.wrapping_add(1);
        self.next_id
    }

    /// Insert or replace slot `0` (`GlobalBest`).
    ///
    /// Derives the 4 macro-axis scores immediately from `breakdown.items` so live
    /// incumbent updates between throttled `ParetoArchive` snapshots stay consistent
    /// without visual flicker. Preserves any existing valid non-zero selection.
    pub fn upsert_global_best(
        &mut self,
        solution: IncumbentSolution,
        colloscope: Colloscope,
        breakdown: ScoreBreakdown,
        found_at_ms: u64,
        origin: CandidateOrigin,
    ) -> &CandidateSolution {
        let id = self.alloc_id();
        let axis_scores = axis_scores_from_breakdown(&breakdown);
        let label = if self.candidates.len() > 1 {
            MULTI_GLOBAL_BEST_LABEL.to_string()
        } else {
            GLOBAL_BEST_LABEL.to_string()
        };
        let candidate = CandidateSolution {
            id,
            pareto_id: None,
            role: ParetoRole::GlobalBest,
            label,
            solution,
            colloscope,
            breakdown,
            axis_scores,
            found_at_ms,
            origin,
        };
        if self.candidates.is_empty() {
            self.candidates.push(candidate);
            self.selected_index = 0;
            self.following_global_best = true;
        } else {
            self.candidates[0] = candidate;
            if self.selected_index >= self.candidates.len() {
                self.selected_index = 0;
                self.following_global_best = true;
            }
        }
        &self.candidates[0]
    }

    /// Append a new candidate solution and return its index.
    #[allow(dead_code)] // Exercised by unit tests and manual candidate insertion.
    pub fn push(
        &mut self,
        label: impl Into<String>,
        solution: IncumbentSolution,
        colloscope: Colloscope,
        breakdown: ScoreBreakdown,
        found_at_ms: u64,
        origin: CandidateOrigin,
    ) -> usize {
        let id = self.alloc_id();
        let axis_scores = axis_scores_from_breakdown(&breakdown);
        let idx = self.candidates.len();
        self.candidates.push(CandidateSolution {
            id,
            pareto_id: None,
            role: ParetoRole::Compromise,
            label: label.into(),
            solution,
            colloscope,
            breakdown,
            axis_scores,
            found_at_ms,
            origin,
        });
        idx
    }

    /// Replace the store contents with a freshly curated Pareto archive while applying
    /// a 6-level selection-preservation policy so live updates never yank the user away
    /// from an inspected alternative.
    ///
    /// No-op returning `false` if `incoming` is empty (never erases an already displayed
    /// incumbent). Returns `true` iff the selected candidate's `base_values` changed.
    pub fn replace_from_pareto(
        &mut self,
        incoming: Vec<PreparedCandidate>,
        front_size: usize,
        active_axes: Vec<bool>,
    ) -> bool {
        if incoming.is_empty() {
            return false;
        }

        let prev_selected_base: Option<Vec<i64>> =
            self.selected().map(|c| c.base_values().to_vec());
        let prev_pareto_id: Option<u64> = self.selected().and_then(|c| c.pareto_id);
        let prev_role: Option<ParetoRole> = self.selected().map(|c| c.role.clone());
        let prev_axis_scores: Option<Vec<f64>> = self.selected().map(|c| c.axis_scores.clone());

        let new_selected_index = if self.following_global_best || self.candidates.is_empty() {
            // Level 1: following global best -> stay pinned on Slot 0.
            0
        } else if let Some(pid) = prev_pareto_id
            && let Some(pos) = incoming.iter().position(|c| c.pareto_id == pid)
        {
            // Level 2: exact Pareto solution ID preserved.
            pos
        } else if let Some(ref prev_bv) = prev_selected_base
            && let Some(pos) = incoming
                .iter()
                .position(|c| c.solution.base_values == *prev_bv)
        {
            // Level 3: exact base-variable assignment preserved.
            pos
        } else if let Some(ParetoRole::AxisChampion { axes: prev_axes }) = &prev_role
            && !prev_axes.is_empty()
            && let Some(pos) = find_matching_axis_champion(&incoming, prev_axes)
        {
            // Level 4: follow superseded AxisChampion (exact axes first, then maximal overlap).
            pos
        } else if incoming.len() > 1
            && let Some(ref prev_scores) = prev_axis_scores
            && let Some(pos) = find_nearest_alternative_rms(&incoming, prev_scores, &active_axes)
        {
            // Level 5: nearest normalized RMS neighbor among alternatives `1..incoming.len()`.
            pos
        } else {
            // Level 6: fallback to Slot 0 when only one candidate remains (or no scores).
            0
        };

        let mut next_candidates = Vec::with_capacity(incoming.len());
        for prep in incoming {
            let id = self.alloc_id();
            next_candidates.push(CandidateSolution {
                id,
                pareto_id: Some(prep.pareto_id),
                role: prep.role,
                label: prep.label,
                solution: prep.solution,
                colloscope: prep.colloscope,
                breakdown: prep.breakdown,
                axis_scores: prep.axis_scores,
                found_at_ms: prep.found_at_ms,
                origin: prep.origin,
            });
        }

        self.candidates = next_candidates;
        self.front_size = front_size;
        self.active_axes = active_axes;
        self.selected_index = new_selected_index;
        self.following_global_best = new_selected_index == 0;

        let new_selected_base = self.selected().map(CandidateSolution::base_values);
        prev_selected_base.as_deref() != new_selected_base
    }

    /// Global best candidate at Slot `0`, if any.
    #[inline]
    pub fn global_best(&self) -> Option<&CandidateSolution> {
        self.candidates.first()
    }

    /// Returns `true` when the user is actively inspecting a non-zero alternative candidate.
    #[inline]
    pub fn is_inspecting_alternative(&self) -> bool {
        self.selected_index > 0 && self.selected_index < self.candidates.len()
    }

    /// Total number of non-dominated solutions currently held in the solver's internal front.
    #[inline]
    pub fn front_size(&self) -> usize {
        self.front_size
    }

    /// Boolean mask of active Pareto macro-axes from the latest archive update.
    #[inline]
    pub fn active_axes(&self) -> &[bool] {
        &self.active_axes
    }

    /// Currently selected [`CandidateSolution`], if any.
    #[inline]
    pub fn selected(&self) -> Option<&CandidateSolution> {
        self.candidates.get(self.selected_index)
    }

    /// Index of the currently selected candidate (`0` when empty).
    #[inline]
    pub fn selected_index(&self) -> usize {
        self.selected_index
    }

    /// Select candidate at `index`; returns `false` without changing selection if out of bounds.
    pub fn select(&mut self, index: usize) -> bool {
        if index < self.candidates.len() {
            self.selected_index = index;
            self.following_global_best = index == 0;
            true
        } else {
            false
        }
    }

    /// Slice of all stored candidates.
    #[inline]
    pub fn as_slice(&self) -> &[CandidateSolution] {
        &self.candidates
    }

    /// Returns `true` if no candidate solution is stored.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.candidates.is_empty()
    }

    /// Number of stored candidates.
    #[inline]
    pub fn len(&self) -> usize {
        self.candidates.len()
    }
}

/// Level 4 selection preservation: find an [`ParetoRole::AxisChampion`] matching `prev_axes`,
/// preferring exact `axes` equality first, then maximal overlap (tie-broken by fewest extra
/// axes, lowest objective, and earliest index).
fn find_matching_axis_champion(
    incoming: &[PreparedCandidate],
    prev_axes: &[usize],
) -> Option<usize> {
    if let Some(exact) = incoming
        .iter()
        .enumerate()
        .find_map(|(idx, cand)| match &cand.role {
            ParetoRole::AxisChampion { axes } if axes == prev_axes => Some(idx),
            _ => None,
        })
    {
        return Some(exact);
    }

    let mut best: Option<(usize, usize, usize, f64)> = None;
    for (idx, cand) in incoming.iter().enumerate() {
        let ParetoRole::AxisChampion { axes } = &cand.role else {
            continue;
        };
        let overlap = axes.iter().filter(|a| prev_axes.contains(a)).count();
        if overlap == 0 {
            continue;
        }
        let extra = axes.len().saturating_sub(overlap);
        let obj = cand.solution.objective;
        let is_better = match best {
            None => true,
            Some((_, best_overlap, best_extra, best_obj)) => {
                overlap > best_overlap
                    || (overlap == best_overlap
                        && (extra < best_extra
                            || (extra == best_extra && obj.total_cmp(&best_obj).is_lt())))
            }
        };
        if is_better {
            best = Some((idx, overlap, extra, obj));
        }
    }
    best.map(|(idx, _, _, _)| idx)
}

/// Level 5 selection preservation: locate the nearest alternative in `1..incoming.len()`
/// by normalized RMS distance on active macro-axes.
fn find_nearest_alternative_rms(
    incoming: &[PreparedCandidate],
    prev_scores: &[f64],
    active_axes: &[bool],
) -> Option<usize> {
    if incoming.len() <= 1 {
        return None;
    }

    let num_axes = prev_scores.len().max(active_axes.len()).max(
        incoming
            .iter()
            .map(|c| c.axis_scores.len())
            .max()
            .unwrap_or(0),
    );
    if num_axes == 0 {
        return Some(1);
    }

    let use_mask = active_axes.iter().any(|&a| a);
    let mut spread_axes: Vec<(usize, f64, f64)> = Vec::with_capacity(num_axes);
    for ax in 0..num_axes {
        if use_mask && !active_axes.get(ax).copied().unwrap_or(false) {
            continue;
        }
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        if let Some(&v) = prev_scores.get(ax)
            && v.is_finite()
        {
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
        for cand in incoming {
            if let Some(&v) = cand.axis_scores.get(ax)
                && v.is_finite()
            {
                min_v = min_v.min(v);
                max_v = max_v.max(v);
            }
        }
        if min_v.is_finite() && max_v.is_finite() {
            let span = max_v - min_v;
            if span.is_finite() && span > AXIS_SPAN_EPS {
                spread_axes.push((ax, min_v, span));
            }
        }
    }

    let mut best_idx: Option<usize> = None;
    let mut best_dist = f64::INFINITY;
    let mut best_obj = f64::INFINITY;

    for (idx, cand) in incoming.iter().enumerate().skip(1) {
        let dist = if spread_axes.is_empty() {
            0.0
        } else {
            let mut sum_sq = 0.0_f64;
            let mut count = 0usize;
            for &(ax, _min_v, span) in &spread_axes {
                if let (Some(&p), Some(&c)) = (prev_scores.get(ax), cand.axis_scores.get(ax))
                    && p.is_finite()
                    && c.is_finite()
                {
                    let d = (c - p) / span;
                    sum_sq += d * d;
                    count += 1;
                }
            }
            if count == 0 {
                f64::INFINITY
            } else {
                (sum_sq / (count as f64)).sqrt()
            }
        };

        let obj = cand.solution.objective;
        let is_better = match best_idx {
            None => true,
            Some(_) => match dist.total_cmp(&best_dist) {
                std::cmp::Ordering::Less => true,
                std::cmp::Ordering::Equal => obj.total_cmp(&best_obj).is_lt(),
                std::cmp::Ordering::Greater => false,
            },
        };
        if is_better {
            best_idx = Some(idx);
            best_dist = dist;
            best_obj = obj;
        }
    }

    best_idx
}

#[cfg(test)]
mod tests {
    use super::*;
    use collomatique_ir_solver::SolverStats;

    fn make_incumbent(
        objective: f64,
        base_values: Vec<i64>,
        source: IncumbentSource,
    ) -> IncumbentSolution {
        IncumbentSolution {
            base_values,
            objective,
            stats: SolverStats {
                best_objective: Some(objective),
                ..SolverStats::default()
            },
            source,
        }
    }

    #[test]
    fn origin_from_incumbent_source_and_short_label() {
        assert_eq!(CandidateOrigin::default(), CandidateOrigin::Unknown);

        let w0 = CandidateOrigin::from_incumbent_source(IncumbentSource::HeuristicWorker(0));
        let w2 = CandidateOrigin::from_incumbent_source(IncumbentSource::HeuristicWorker(2));
        let exact = CandidateOrigin::from_incumbent_source(IncumbentSource::ExternalExact);
        let unknown = CandidateOrigin::from_incumbent_source(IncumbentSource::Unknown);

        assert_eq!(w0, CandidateOrigin::HeuristicWorker(0));
        assert_eq!(w2, CandidateOrigin::HeuristicWorker(2));
        assert_eq!(exact, CandidateOrigin::Exact);
        assert_eq!(unknown, CandidateOrigin::Unknown);

        assert_eq!(w0.short_label(), "Heuristique 1");
        assert_eq!(w2.short_label(), "Heuristique 3");
        assert_eq!(exact.short_label(), "HiGHS");
        assert_eq!(unknown.short_label(), "Solveur");
    }

    #[test]
    fn store_upsert_global_best_replaces_in_place_and_increments_id() {
        let mut store = CandidateStore::new();
        assert!(store.is_empty());
        assert_eq!(store.len(), 0);
        assert_eq!(store.selected_index(), 0);
        assert!(store.selected().is_none());

        let first_id = {
            let cand = store.upsert_global_best(
                make_incumbent(1200.0, vec![1, 0, 1], IncumbentSource::HeuristicWorker(0)),
                Colloscope::default(),
                ScoreBreakdown {
                    total: 1200.0,
                    items: Vec::new(),
                },
                250,
                CandidateOrigin::HeuristicWorker(0),
            );
            assert_eq!(cand.label, GLOBAL_BEST_LABEL);
            assert_eq!(cand.objective(), 1200.0);
            assert_eq!(cand.base_values(), &[1, 0, 1]);
            assert_eq!(cand.found_at_ms, 250);
            assert_eq!(cand.origin, CandidateOrigin::HeuristicWorker(0));
            cand.id
        };
        assert_eq!(store.len(), 1);
        assert!(!store.is_empty());
        assert_eq!(store.selected_index(), 0);

        let second_id = {
            let cand = store.upsert_global_best(
                make_incumbent(850.0, vec![0, 1, 1], IncumbentSource::ExternalExact),
                Colloscope::default(),
                ScoreBreakdown {
                    total: 850.0,
                    items: Vec::new(),
                },
                900,
                CandidateOrigin::Exact,
            );
            assert_eq!(cand.label, GLOBAL_BEST_LABEL);
            assert_eq!(cand.objective(), 850.0);
            assert_eq!(cand.base_values(), &[0, 1, 1]);
            assert_eq!(cand.found_at_ms, 900);
            assert_eq!(cand.origin, CandidateOrigin::Exact);
            cand.id
        };

        assert_eq!(store.len(), 1);
        assert!(second_id > first_id);
        let selected = store.selected().expect("selected candidate should exist");
        assert_eq!(selected.id, second_id);
        assert_eq!(selected.objective(), 850.0);
        assert_eq!(store.as_slice().len(), 1);
    }

    #[test]
    fn store_multi_candidate_selection_and_clear() {
        let mut store = CandidateStore::new();
        assert!(!store.select(0));

        store.upsert_global_best(
            make_incumbent(500.0, vec![1, 0], IncumbentSource::HeuristicWorker(1)),
            Colloscope::default(),
            ScoreBreakdown::default(),
            100,
            CandidateOrigin::HeuristicWorker(1),
        );
        let idx1 = store.push(
            "Compromis rotation",
            make_incumbent(520.0, vec![0, 1], IncumbentSource::HeuristicWorker(0)),
            Colloscope::default(),
            ScoreBreakdown::default(),
            400,
            CandidateOrigin::HeuristicWorker(0),
        );
        let idx2 = store.push(
            "Proche actuel",
            make_incumbent(540.0, vec![1, 1], IncumbentSource::ExternalExact),
            Colloscope::default(),
            ScoreBreakdown::default(),
            800,
            CandidateOrigin::Exact,
        );

        assert_eq!(idx1, 1);
        assert_eq!(idx2, 2);
        assert_eq!(store.len(), 3);
        assert_eq!(store.selected_index(), 0);
        assert_eq!(store.selected().unwrap().label, GLOBAL_BEST_LABEL);

        assert!(store.select(2));
        assert_eq!(store.selected_index(), 2);
        assert_eq!(store.selected().unwrap().label, "Proche actuel");
        assert_eq!(store.selected().unwrap().objective(), 540.0);

        // Out-of-bounds selection fails without mutating current index.
        assert!(!store.select(3));
        assert!(!store.select(99));
        assert_eq!(store.selected_index(), 2);

        // Unique strictly increasing IDs across all candidates.
        let ids: Vec<u64> = store.as_slice().iter().map(|c| c.id).collect();
        assert!(ids[0] < ids[1] && ids[1] < ids[2]);

        // Upserting global best while inspecting candidate 2 updates slot 0 without yanking selection.
        let updated_best_id = store
            .upsert_global_best(
                make_incumbent(450.0, vec![0, 0], IncumbentSource::ExternalExact),
                Colloscope::default(),
                ScoreBreakdown::default(),
                1_200,
                CandidateOrigin::Exact,
            )
            .id;
        assert_eq!(store.len(), 3);
        assert!(updated_best_id > ids[2]);
        assert_eq!(store.as_slice()[0].id, updated_best_id);
        assert_eq!(store.as_slice()[0].objective(), 450.0);
        assert_eq!(store.selected_index(), 2);
        assert_eq!(store.selected().unwrap().label, "Proche actuel");

        // Clear empties store and resets selection cursor to 0, while IDs keep increasing.
        store.clear();
        assert!(store.is_empty());
        assert_eq!(store.len(), 0);
        assert_eq!(store.selected_index(), 0);
        assert!(store.selected().is_none());
        assert!(!store.select(0));

        let post_clear_id = store
            .upsert_global_best(
                make_incumbent(300.0, vec![1, 1], IncumbentSource::HeuristicWorker(0)),
                Colloscope::default(),
                ScoreBreakdown::default(),
                50,
                CandidateOrigin::HeuristicWorker(0),
            )
            .id;
        assert!(post_clear_id > updated_best_id);
        assert_eq!(store.len(), 1);
        assert_eq!(store.selected_index(), 0);
    }

    fn make_prepared(
        pareto_id: u64,
        role: ParetoRole,
        label: &str,
        objective: f64,
        base_values: Vec<i64>,
        axis_scores: [f64; 4],
    ) -> PreparedCandidate {
        PreparedCandidate {
            pareto_id,
            role,
            label: label.to_string(),
            solution: make_incumbent(objective, base_values, IncumbentSource::HeuristicWorker(0)),
            colloscope: Colloscope::default(),
            breakdown: ScoreBreakdown {
                total: objective,
                items: Vec::new(),
            },
            axis_scores: axis_scores.to_vec(),
            found_at_ms: pareto_id * 100,
            origin: CandidateOrigin::HeuristicWorker(0),
        }
    }

    #[test]
    fn upsert_global_best_derives_axis_scores_and_switches_label_with_store_len() {
        use collomatique_constraints_colloscopes::{ConfiguredObjectiveTag, ObjectiveTag};
        use std::collections::HashMap;

        let mut map = HashMap::new();
        map.insert(ConfiguredObjectiveTag::L1Anchor, 1_000.0);
        map.insert(ConfiguredObjectiveTag::CrossPeriod, 250.0);
        map.insert(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::TeacherRotation),
            400.0,
        );
        map.insert(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::SlotRotation),
            100.0,
        );
        map.insert(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::InterrogationCost),
            75.0,
        );
        map.insert(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::SubjectPairing),
            30.0,
        );
        let breakdown = ScoreBreakdown::from_tag_map(&map, 1_855.0);

        let mut store = CandidateStore::default();
        assert!(store.following_global_best);
        assert!(!store.is_inspecting_alternative());

        let first = store.upsert_global_best(
            make_incumbent(1_855.0, vec![1, 0], IncumbentSource::HeuristicWorker(0)),
            Colloscope::default(),
            breakdown.clone(),
            100,
            CandidateOrigin::HeuristicWorker(0),
        );
        assert_eq!(first.label, GLOBAL_BEST_LABEL);
        assert_eq!(first.role, ParetoRole::GlobalBest);
        assert_eq!(first.axis_scores, vec![1_250.0, 500.0, 75.0, 30.0]);

        // Add an alternative and select it; next upsert updates Slot 0 to MULTI_GLOBAL_BEST_LABEL
        // without disturbing selected_index > 0.
        store.push(
            "Meilleures rotations",
            make_incumbent(2_000.0, vec![0, 1], IncumbentSource::HeuristicWorker(1)),
            Colloscope::default(),
            ScoreBreakdown::default(),
            150,
            CandidateOrigin::HeuristicWorker(1),
        );
        assert!(store.select(1));
        assert!(store.is_inspecting_alternative());
        assert!(!store.following_global_best);

        let updated = store.upsert_global_best(
            make_incumbent(1_800.0, vec![1, 1], IncumbentSource::ExternalExact),
            Colloscope::default(),
            breakdown,
            200,
            CandidateOrigin::Exact,
        );
        assert_eq!(updated.label, MULTI_GLOBAL_BEST_LABEL);
        assert_eq!(updated.axis_scores, vec![1_250.0, 500.0, 75.0, 30.0]);
        assert_eq!(store.selected_index(), 1);
        assert!(store.is_inspecting_alternative());
        assert_eq!(store.global_best().unwrap().objective(), 1_800.0);
    }

    #[test]
    fn replace_from_pareto_preserves_selection_across_all_six_levels() {
        let active = vec![true, true, true, false];
        let mut store = CandidateStore::default();
        assert!(store.following_global_best);

        // Empty incoming is a strict no-op even on an already populated store.
        store.upsert_global_best(
            make_incumbent(900.0, vec![9, 9], IncumbentSource::HeuristicWorker(0)),
            Colloscope::default(),
            ScoreBreakdown::default(),
            50,
            CandidateOrigin::HeuristicWorker(0),
        );
        assert!(!store.replace_from_pareto(Vec::new(), 0, active.clone()));
        assert_eq!(store.len(), 1);
        assert_eq!(store.global_best().unwrap().base_values(), &[9, 9]);

        // Level 1: following_global_best stays pinned on Slot 0 across archive updates.
        let batch_1 = vec![
            make_prepared(
                10,
                ParetoRole::GlobalBest,
                MULTI_GLOBAL_BEST_LABEL,
                500.0,
                vec![1, 0, 0],
                [200.0, 200.0, 100.0, 0.0],
            ),
            make_prepared(
                11,
                ParetoRole::AxisChampion { axes: vec![1] },
                "Meilleures rotations",
                560.0,
                vec![0, 1, 0],
                [400.0, 60.0, 100.0, 0.0],
            ),
            make_prepared(
                12,
                ParetoRole::Compromise,
                "Équilibrée",
                540.0,
                vec![0, 0, 1],
                [260.0, 180.0, 100.0, 0.0],
            ),
        ];
        assert!(store.replace_from_pareto(batch_1, 7, active.clone()));
        assert_eq!(store.selected_index(), 0);
        assert!(!store.is_inspecting_alternative());
        assert_eq!(store.front_size(), 7);
        assert_eq!(store.active_axes(), active.as_slice());

        // Same GlobalBest base_values -> returns false (no redundant NewIncumbent).
        let batch_1_same_best = vec![
            make_prepared(
                10,
                ParetoRole::GlobalBest,
                MULTI_GLOBAL_BEST_LABEL,
                500.0,
                vec![1, 0, 0],
                [200.0, 200.0, 100.0, 0.0],
            ),
            make_prepared(
                11,
                ParetoRole::AxisChampion { axes: vec![1] },
                "Meilleures rotations",
                560.0,
                vec![0, 1, 0],
                [400.0, 60.0, 100.0, 0.0],
            ),
        ];
        assert!(!store.replace_from_pareto(batch_1_same_best, 5, active.clone()));
        assert_eq!(store.selected_index(), 0);

        // Level 2: exact pareto_id match survives index reordering without changing base_values.
        assert!(store.select(1)); // pareto_id = 11, base_values = [0, 1, 0]
        assert!(store.is_inspecting_alternative());
        let batch_2 = vec![
            make_prepared(
                20,
                ParetoRole::GlobalBest,
                MULTI_GLOBAL_BEST_LABEL,
                480.0,
                vec![1, 1, 0],
                [180.0, 200.0, 100.0, 0.0],
            ),
            make_prepared(
                21,
                ParetoRole::AxisChampion { axes: vec![0] },
                "Meilleure proximité",
                530.0,
                vec![1, 0, 1],
                [50.0, 380.0, 100.0, 0.0],
            ),
            make_prepared(
                11, // shifted from index 1 -> index 2
                ParetoRole::AxisChampion { axes: vec![1] },
                "Meilleures rotations",
                560.0,
                vec![0, 1, 0],
                [400.0, 60.0, 100.0, 0.0],
            ),
        ];
        assert!(!store.replace_from_pareto(batch_2, 8, active.clone()));
        assert_eq!(store.selected_index(), 2);
        assert_eq!(store.selected().unwrap().pareto_id, Some(11));

        // Level 3: exact base_values match when pareto_id was re-issued.
        let batch_3 = vec![
            make_prepared(
                30,
                ParetoRole::GlobalBest,
                MULTI_GLOBAL_BEST_LABEL,
                470.0,
                vec![2, 0, 0],
                [170.0, 200.0, 100.0, 0.0],
            ),
            make_prepared(
                31, // new pareto_id, same base_values [0, 1, 0]
                ParetoRole::AxisChampion { axes: vec![1] },
                "Meilleures rotations",
                560.0,
                vec![0, 1, 0],
                [400.0, 60.0, 100.0, 0.0],
            ),
        ];
        assert!(!store.replace_from_pareto(batch_3, 6, active.clone()));
        assert_eq!(store.selected_index(), 1);
        assert_eq!(store.selected().unwrap().pareto_id, Some(31));

        // Level 4a: superseded AxisChampion followed by exact axes match -> base_values changed (true).
        let batch_4a = vec![
            make_prepared(
                40,
                ParetoRole::GlobalBest,
                MULTI_GLOBAL_BEST_LABEL,
                460.0,
                vec![2, 1, 0],
                [160.0, 200.0, 100.0, 0.0],
            ),
            make_prepared(
                41,
                ParetoRole::AxisChampion { axes: vec![0] },
                "Meilleure proximité",
                520.0,
                vec![3, 0, 0],
                [40.0, 380.0, 100.0, 0.0],
            ),
            make_prepared(
                42, // better rotations champion replaces id 31
                ParetoRole::AxisChampion { axes: vec![1] },
                "Meilleures rotations",
                510.0,
                vec![0, 2, 0],
                [380.0, 30.0, 100.0, 0.0],
            ),
        ];
        assert!(store.replace_from_pareto(batch_4a, 9, active.clone()));
        assert_eq!(store.selected_index(), 2);
        assert_eq!(store.selected().unwrap().pareto_id, Some(42));

        // Level 4b: superseded AxisChampion followed by maximal overlap when exact axes absent.
        let batch_4b = vec![
            make_prepared(
                45,
                ParetoRole::GlobalBest,
                MULTI_GLOBAL_BEST_LABEL,
                455.0,
                vec![2, 2, 0],
                [155.0, 200.0, 100.0, 0.0],
            ),
            make_prepared(
                46,
                ParetoRole::AxisChampion { axes: vec![1, 2] },
                "Priorité rotations / confort",
                495.0,
                vec![0, 2, 2],
                [395.0, 25.0, 75.0, 0.0],
            ),
        ];
        assert!(store.replace_from_pareto(batch_4b, 5, active.clone()));
        assert_eq!(store.selected_index(), 1);
        assert_eq!(store.selected().unwrap().pareto_id, Some(46));

        // Level 5: superseded Compromise falls back to nearest normalized RMS neighbor in 1..len.
        let batch_5_setup = vec![
            make_prepared(
                50,
                ParetoRole::GlobalBest,
                MULTI_GLOBAL_BEST_LABEL,
                450.0,
                vec![5, 0, 0],
                [100.0, 250.0, 100.0, 0.0],
            ),
            make_prepared(
                51,
                ParetoRole::Compromise,
                "Orientée rotations",
                500.0,
                vec![5, 1, 0],
                [300.0, 100.0, 100.0, 0.0],
            ),
        ];
        assert!(store.replace_from_pareto(batch_5_setup, 4, active.clone()));
        assert!(store.select(1)); // inspect Compromise [300, 100, 100]

        let batch_5_next = vec![
            make_prepared(
                60,
                ParetoRole::GlobalBest,
                MULTI_GLOBAL_BEST_LABEL,
                440.0,
                vec![6, 0, 0],
                [100.0, 240.0, 100.0, 0.0],
            ),
            make_prepared(
                61, // far from [300, 100, 100]
                ParetoRole::Compromise,
                "Orientée proximité",
                510.0,
                vec![6, 1, 0],
                [50.0, 360.0, 100.0, 0.0],
            ),
            make_prepared(
                62, // very close to [300, 100, 100]
                ParetoRole::Compromise,
                "Orientée rotations",
                495.0,
                vec![6, 2, 0],
                [290.0, 105.0, 100.0, 0.0],
            ),
        ];
        assert!(store.replace_from_pareto(batch_5_next, 6, active.clone()));
        assert_eq!(store.selected_index(), 2);
        assert_eq!(store.selected().unwrap().pareto_id, Some(62));

        // Level 6: fallback to Slot 0 (and re-enable following_global_best) when shrunk to 1 item.
        let batch_6 = vec![make_prepared(
            70,
            ParetoRole::GlobalBest,
            GLOBAL_BEST_LABEL,
            400.0,
            vec![7, 0, 0],
            [100.0, 200.0, 100.0, 0.0],
        )];
        assert!(store.replace_from_pareto(batch_6, 1, active.clone()));
        assert_eq!(store.selected_index(), 0);
        assert!(!store.is_inspecting_alternative());
        assert!(store.following_global_best);
    }
}
