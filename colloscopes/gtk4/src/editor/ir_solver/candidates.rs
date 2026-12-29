//! Candidate solution storage for the IR solver dashboard (Plan 6, ready for Plan 8).
//!
//! Decouples the solution currently inspected/imported in the dashboard from the raw
//! solver event stream so Plan 8's multi-criteria Pareto archive only needs to populate
//! additional entries and add a selector UI without restructuring `Dialog`.

use collomatique_constraints_colloscopes::ExactBackend;
use collomatique_ir_solver::{IncumbentSolution, IncumbentSource};
use collomatique_state_colloscopes::colloscopes::Colloscope;

use super::score_breakdown::ScoreBreakdown;

/// Default display label for the global best candidate maintained in Plan 6.
pub const GLOBAL_BEST_LABEL: &str = "Meilleure solution";

/// Engine origin that produced a [`CandidateSolution`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CandidateOrigin {
    HeuristicWorker(usize),
    Exact(ExactBackend),
    #[default]
    Unknown,
}

impl CandidateOrigin {
    /// Convert an [`IncumbentSource`] into a [`CandidateOrigin`], attributing exact
    /// incumbents to the active [`ExactBackend`].
    pub fn from_incumbent_source(source: IncumbentSource, exact_backend: ExactBackend) -> Self {
        match source {
            IncumbentSource::HeuristicWorker(id) => Self::HeuristicWorker(id),
            IncumbentSource::ExternalExact => Self::Exact(exact_backend),
            IncumbentSource::Unknown => Self::Unknown,
        }
    }

    /// Short human-readable French label for dashboard headers and badges.
    pub fn short_label(self) -> String {
        match self {
            Self::HeuristicWorker(id) => format!("Heuristique {}", id + 1),
            Self::Exact(backend) => backend.display_name().to_string(),
            Self::Unknown => "Solveur".to_string(),
        }
    }
}

/// A decoded, inspectable, and importable candidate solution.
#[derive(Debug, Clone)]
pub struct CandidateSolution {
    #[allow(dead_code)] // Plan 8 multi-candidate archive identity.
    pub id: u64,
    pub label: String,
    pub solution: IncumbentSolution,
    pub colloscope: Colloscope,
    pub breakdown: ScoreBreakdown,
    #[allow(dead_code)] // Plan 8 candidate comparison metadata.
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

/// Ordered store of candidate solutions with a bounded selection cursor.
#[derive(Debug, Clone, Default)]
pub struct CandidateStore {
    candidates: Vec<CandidateSolution>,
    selected_index: usize,
    next_id: u64,
}

impl CandidateStore {
    /// Create an empty [`CandidateStore`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Remove all stored candidates and reset the selection cursor to `0`.
    pub fn clear(&mut self) {
        self.candidates.clear();
        self.selected_index = 0;
    }

    fn alloc_id(&mut self) -> u64 {
        self.next_id = self.next_id.wrapping_add(1);
        self.next_id
    }

    /// Insert or replace slot `0` (`GLOBAL_BEST_LABEL`).
    ///
    /// Selects index `0` when inserting into an empty store (or if `selected_index` was out
    /// of bounds) and preserves any existing valid non-zero selection so Plan 8 multi-candidate
    /// inspection is not interrupted by background incumbent updates.
    pub fn upsert_global_best(
        &mut self,
        solution: IncumbentSolution,
        colloscope: Colloscope,
        breakdown: ScoreBreakdown,
        found_at_ms: u64,
        origin: CandidateOrigin,
    ) -> &CandidateSolution {
        let id = self.alloc_id();
        let candidate = CandidateSolution {
            id,
            label: GLOBAL_BEST_LABEL.to_string(),
            solution,
            colloscope,
            breakdown,
            found_at_ms,
            origin,
        };
        if self.candidates.is_empty() {
            self.candidates.push(candidate);
            self.selected_index = 0;
        } else {
            self.candidates[0] = candidate;
            if self.selected_index >= self.candidates.len() {
                self.selected_index = 0;
            }
        }
        &self.candidates[0]
    }

    /// Append a new candidate solution (used by multi-candidate archives in Plan 8)
    /// and return its index.
    #[allow(dead_code)] // Plan 8 multi-candidate Pareto archive API.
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
        let idx = self.candidates.len();
        self.candidates.push(CandidateSolution {
            id,
            label: label.into(),
            solution,
            colloscope,
            breakdown,
            found_at_ms,
            origin,
        });
        idx
    }

    /// Currently selected [`CandidateSolution`], if any.
    #[inline]
    pub fn selected(&self) -> Option<&CandidateSolution> {
        self.candidates.get(self.selected_index)
    }

    /// Index of the currently selected candidate (`0` when empty).
    #[inline]
    #[allow(dead_code)] // Plan 8 multi-candidate selector API.
    pub fn selected_index(&self) -> usize {
        self.selected_index
    }

    /// Select candidate at `index`; returns `false` without changing selection if out of bounds.
    #[allow(dead_code)] // Plan 8 multi-candidate selector API.
    pub fn select(&mut self, index: usize) -> bool {
        if index < self.candidates.len() {
            self.selected_index = index;
            true
        } else {
            false
        }
    }

    /// Slice of all stored candidates.
    #[inline]
    #[allow(dead_code)] // Plan 8 multi-candidate selector API.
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
    #[allow(dead_code)] // Plan 8 multi-candidate selector API.
    pub fn len(&self) -> usize {
        self.candidates.len()
    }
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

        let w0 = CandidateOrigin::from_incumbent_source(
            IncumbentSource::HeuristicWorker(0),
            ExactBackend::CoinCbc,
        );
        let w2 = CandidateOrigin::from_incumbent_source(
            IncumbentSource::HeuristicWorker(2),
            ExactBackend::Highs,
        );
        let cbc = CandidateOrigin::from_incumbent_source(
            IncumbentSource::ExternalExact,
            ExactBackend::CoinCbc,
        );
        let highs = CandidateOrigin::from_incumbent_source(
            IncumbentSource::ExternalExact,
            ExactBackend::Highs,
        );
        let unknown =
            CandidateOrigin::from_incumbent_source(IncumbentSource::Unknown, ExactBackend::Highs);

        assert_eq!(w0, CandidateOrigin::HeuristicWorker(0));
        assert_eq!(w2, CandidateOrigin::HeuristicWorker(2));
        assert_eq!(cbc, CandidateOrigin::Exact(ExactBackend::CoinCbc));
        assert_eq!(highs, CandidateOrigin::Exact(ExactBackend::Highs));
        assert_eq!(unknown, CandidateOrigin::Unknown);

        assert_eq!(w0.short_label(), "Heuristique 1");
        assert_eq!(w2.short_label(), "Heuristique 3");
        assert_eq!(cbc.short_label(), "CoinCBC");
        assert_eq!(highs.short_label(), "HiGHS");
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
                CandidateOrigin::Exact(ExactBackend::Highs),
            );
            assert_eq!(cand.label, GLOBAL_BEST_LABEL);
            assert_eq!(cand.objective(), 850.0);
            assert_eq!(cand.base_values(), &[0, 1, 1]);
            assert_eq!(cand.found_at_ms, 900);
            assert_eq!(cand.origin, CandidateOrigin::Exact(ExactBackend::Highs));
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
            CandidateOrigin::Exact(ExactBackend::CoinCbc),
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
                CandidateOrigin::Exact(ExactBackend::Highs),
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
}
