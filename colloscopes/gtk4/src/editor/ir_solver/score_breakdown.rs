//! Objective score decomposition by [`ConfiguredObjectiveTag`] for the IR solver
//! dashboard (Plan 6).
//!
//! Computes and formats the per-family objective breakdown from
//! [`CompiledEvaluator::eval_objective_by_tag`], preserving a canonical French display
//! order so live incumbent updates never cause visual reordering.

use std::collections::HashMap;

use collomatique_constraints_colloscopes::{
    CompiledEvaluator, ConfiguredConstraintDesc, ConfiguredObjectiveTag, EvalScratch, ObjectiveTag,
    Var,
};

use super::worker_views::format_objective;

/// Tolerance below which per-family deltas are treated as equal (`0.0`).
const DELTA_EPS: f64 = 1e-9;

/// Canonical display order for all 10 [`ConfiguredObjectiveTag`] families.
pub const TAG_DISPLAY_ORDER: [ConfiguredObjectiveTag; 10] = [
    ConfiguredObjectiveTag::L1Anchor,
    ConfiguredObjectiveTag::CrossPeriod,
    ConfiguredObjectiveTag::Inner(ObjectiveTag::Incompat),
    ConfiguredObjectiveTag::Inner(ObjectiveTag::Limits),
    ConfiguredObjectiveTag::Inner(ObjectiveTag::SubjectPairing),
    ConfiguredObjectiveTag::Inner(ObjectiveTag::SlotPairing),
    ConfiguredObjectiveTag::Inner(ObjectiveTag::AvoidTwiceInARow),
    ConfiguredObjectiveTag::Inner(ObjectiveTag::TeacherRotation),
    ConfiguredObjectiveTag::Inner(ObjectiveTag::SlotRotation),
    ConfiguredObjectiveTag::Inner(ObjectiveTag::InterrogationCost),
];

/// Canonical French UI label for a [`ConfiguredObjectiveTag`].
pub const fn tag_label(tag: ConfiguredObjectiveTag) -> &'static str {
    match tag {
        ConfiguredObjectiveTag::L1Anchor => "Proximité du colloscope actuel",
        ConfiguredObjectiveTag::CrossPeriod => "Continuité inter-périodes",
        ConfiguredObjectiveTag::Inner(ObjectiveTag::Incompat) => "Incompatibilités souples",
        ConfiguredObjectiveTag::Inner(ObjectiveTag::Limits) => "Limites d'interrogations",
        ConfiguredObjectiveTag::Inner(ObjectiveTag::SubjectPairing) => "Appariements de matières",
        ConfiguredObjectiveTag::Inner(ObjectiveTag::SlotPairing) => "Appariements de créneaux",
        ConfiguredObjectiveTag::Inner(ObjectiveTag::AvoidTwiceInARow) => "Deux colles consécutives",
        ConfiguredObjectiveTag::Inner(ObjectiveTag::TeacherRotation) => "Rotation des colleurs",
        ConfiguredObjectiveTag::Inner(ObjectiveTag::SlotRotation) => "Rotation des créneaux",
        ConfiguredObjectiveTag::Inner(ObjectiveTag::InterrogationCost) => "Coût des créneaux",
    }
}

/// One family's contribution in a [`ScoreBreakdown`].
#[derive(Debug, Clone, PartialEq)]
pub struct ScoreBreakdownItem {
    pub tag: ConfiguredObjectiveTag,
    pub label: &'static str,
    pub score: f64,
    /// Relative share of positive penalties in `[0.0, 1.0]` (`0.0` if sum `<= 1e-9`).
    pub share: f64,
}

/// Relative direction of a per-family score delta compared against a reference solution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeltaDirection {
    /// Strictly lower penalty than the reference (`delta < -1e-9`).
    Better,
    /// Strictly higher penalty than the reference (`delta > 1e-9`).
    Worse,
    /// Within numerical equality (`|delta| <= 1e-9`).
    Equal,
}

/// Signed per-family score difference `candidate - reference` paired with its direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScoreBreakdownDelta {
    pub delta: f64,
    pub direction: DeltaDirection,
}

/// Format a [`ScoreBreakdownDelta`] for compact right-aligned UI display.
///
/// Returns `None` for [`DeltaDirection::Equal`], non-finite values, or `|delta| <= 1e-9`.
/// Uses Unicode minus sign `−` (U+2212) for improvements (`Better`) and `+` for
/// degradations (`Worse`).
pub fn format_score_delta(delta: ScoreBreakdownDelta) -> Option<String> {
    if delta.direction == DeltaDirection::Equal
        || !delta.delta.is_finite()
        || delta.delta.abs() <= DELTA_EPS
    {
        return None;
    }
    let abs_str = format_objective(Some(delta.delta.abs()));
    match delta.direction {
        DeltaDirection::Better => Some(format!("\u{2212}{abs_str}")),
        DeltaDirection::Worse => Some(format!("+{abs_str}")),
        DeltaDirection::Equal => None,
    }
}

/// Complete per-family objective breakdown for an incumbent solution.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScoreBreakdown {
    pub total: f64,
    pub items: Vec<ScoreBreakdownItem>,
}

/// Normalize `-0.0` and non-finite values (`NaN`, `±inf`) to `+0.0`.
#[inline]
fn sanitize_score(v: f64) -> f64 {
    if !v.is_finite() || v == 0.0 { 0.0 } else { v }
}

impl ScoreBreakdown {
    /// Build a [`ScoreBreakdown`] from a tag-to-score map in [`TAG_DISPLAY_ORDER`].
    ///
    /// Only tags present in `by_tag` are included so objective families absent from
    /// the current model do not clutter the display.
    pub fn from_tag_map(by_tag: &HashMap<ConfiguredObjectiveTag, f64>, total: f64) -> Self {
        let mut present: Vec<(ConfiguredObjectiveTag, f64)> = Vec::with_capacity(by_tag.len());
        let mut positive_sum = 0.0_f64;

        for tag in TAG_DISPLAY_ORDER {
            if let Some(&raw_score) = by_tag.get(&tag) {
                let score = sanitize_score(raw_score);
                if score > 0.0 {
                    positive_sum += score;
                }
                present.push((tag, score));
            }
        }

        let items = present
            .into_iter()
            .map(|(tag, score)| {
                let share = if positive_sum > 1e-9 {
                    (score.max(0.0) / positive_sum).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                ScoreBreakdownItem {
                    tag,
                    label: tag_label(tag),
                    score,
                    share,
                }
            })
            .collect();

        Self {
            total: sanitize_score(total),
            items,
        }
    }

    /// Returns `true` if no objective family is present in this breakdown.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Sum of all family scores in [`Self::items`].
    #[allow(dead_code)] // Diagnostic invariant helper exercised in tests.
    pub fn items_sum(&self) -> f64 {
        self.items.iter().map(|item| item.score).sum()
    }

    /// Number of objective families with a non-negligible contribution (`|score| > 1e-9`).
    #[allow(dead_code)] // Diagnostic helper exercised in tests & Plan 8 summaries.
    pub fn non_zero_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.score.abs() > 1e-9)
            .count()
    }

    /// Sanitized score recorded for `tag`, or `+0.0` if absent from this breakdown.
    pub fn score_for_tag(&self, tag: ConfiguredObjectiveTag) -> f64 {
        self.items
            .iter()
            .find(|item| item.tag == tag)
            .map_or(0.0, |item| sanitize_score(item.score))
    }

    /// Compute the signed delta `self - reference` for `tag`.
    ///
    /// Equal (or non-finite) deltas always carry `+0.0` (never `-0.0`).
    pub fn delta_for_tag(
        &self,
        tag: ConfiguredObjectiveTag,
        reference: &ScoreBreakdown,
    ) -> ScoreBreakdownDelta {
        let diff = self.score_for_tag(tag) - reference.score_for_tag(tag);
        if !diff.is_finite() || diff.abs() <= DELTA_EPS {
            ScoreBreakdownDelta {
                delta: 0.0,
                direction: DeltaDirection::Equal,
            }
        } else if diff < -DELTA_EPS {
            ScoreBreakdownDelta {
                delta: diff,
                direction: DeltaDirection::Better,
            }
        } else {
            ScoreBreakdownDelta {
                delta: diff,
                direction: DeltaDirection::Worse,
            }
        }
    }
}

/// Evaluate the per-family [`ScoreBreakdown`] of an incumbent `base_values` assignment
/// off the GTK main thread.
///
/// Falls back defensively to an empty item list with sanitized `total_objective` if
/// evaluation returns an error.
pub fn compute_score_breakdown(
    evaluator: &CompiledEvaluator<Var, ConfiguredConstraintDesc, ConfiguredObjectiveTag>,
    base_values: &[i64],
    total_objective: f64,
    scratch: &mut EvalScratch,
) -> ScoreBreakdown {
    match evaluator.eval_objective_by_tag(base_values, scratch) {
        Ok(by_tag) => ScoreBreakdown::from_tag_map(&by_tag, total_objective),
        Err(_) => ScoreBreakdown {
            total: sanitize_score(total_objective),
            items: Vec::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::PathBuf;

    use collomatique_constraints_colloscopes::{SolveConfig, solve_configured_ir};
    use collomatique_ir_solver::{CancelToken, HeuristicConfig};
    use collomatique_state_colloscopes::InnerData;
    use collomatique_storage::deserialize_data;

    fn load_hogwarts() -> InnerData {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/hogwarts.collomatique");
        let content = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let (inner, _caveats) = deserialize_data(&content).expect("hogwarts should deserialize");
        inner
    }

    #[test]
    fn all_ten_tags_canonical_order_and_labels() {
        assert_eq!(TAG_DISPLAY_ORDER.len(), 10);

        let expected: [(ConfiguredObjectiveTag, &str); 10] = [
            (
                ConfiguredObjectiveTag::L1Anchor,
                "Proximité du colloscope actuel",
            ),
            (
                ConfiguredObjectiveTag::CrossPeriod,
                "Continuité inter-périodes",
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::Incompat),
                "Incompatibilités souples",
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::Limits),
                "Limites d'interrogations",
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::SubjectPairing),
                "Appariements de matières",
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::SlotPairing),
                "Appariements de créneaux",
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::AvoidTwiceInARow),
                "Deux colles consécutives",
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::TeacherRotation),
                "Rotation des colleurs",
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::SlotRotation),
                "Rotation des créneaux",
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::InterrogationCost),
                "Coût des créneaux",
            ),
        ];

        let mut seen_tags = HashSet::new();
        let mut seen_labels = HashSet::new();
        let mut map = HashMap::new();

        for (idx, (tag, expected_label)) in expected.iter().enumerate() {
            assert_eq!(TAG_DISPLAY_ORDER[idx], *tag);
            assert!(seen_tags.insert(*tag), "duplicate tag at index {idx}");

            let label = tag_label(*tag);
            assert!(!label.is_empty());
            assert_eq!(label, *expected_label);
            assert!(
                seen_labels.insert(label),
                "duplicate label '{label}' at index {idx}"
            );

            // Mix zero and positive contributions across all 10 tags.
            let score = if idx % 2 == 0 {
                (idx as f64 + 1.0) * 10.0
            } else {
                0.0
            };
            map.insert(*tag, score);
        }

        let expected_sum: f64 = map.values().sum();
        let breakdown = ScoreBreakdown::from_tag_map(&map, expected_sum);

        assert!(!breakdown.is_empty());
        assert_eq!(breakdown.items.len(), 10);
        assert_eq!(breakdown.non_zero_count(), 5);
        assert!((breakdown.total - expected_sum).abs() < 1e-9);
        assert!((breakdown.items_sum() - expected_sum).abs() < 1e-9);

        let mut share_sum = 0.0;
        for (idx, item) in breakdown.items.iter().enumerate() {
            assert_eq!(item.tag, expected[idx].0);
            assert_eq!(item.label, expected[idx].1);
            assert!(item.share.is_finite() && (0.0..=1.0).contains(&item.share));
            let expected_share = item.score / expected_sum;
            assert!((item.share - expected_share).abs() < 1e-9);
            share_sum += item.share;
        }
        assert!((share_sum - 1.0).abs() < 1e-9);
    }

    #[test]
    fn from_tag_map_sanitizes_negative_zero_non_finite_and_empty() {
        // Empty map + non-finite / negative-zero totals.
        let empty = HashMap::new();
        let b_nan = ScoreBreakdown::from_tag_map(&empty, f64::NAN);
        assert!(b_nan.is_empty());
        assert_eq!(b_nan.total, 0.0);
        assert!(b_nan.total.is_sign_positive());
        assert_eq!(b_nan.items_sum(), 0.0);
        assert_eq!(b_nan.non_zero_count(), 0);

        let b_neg_zero = ScoreBreakdown::from_tag_map(&empty, -0.0);
        assert!(b_neg_zero.total.is_sign_positive());
        assert_eq!(b_neg_zero.total, 0.0);

        // Non-finite and -0.0 tag entries are sanitized to +0.0 with 0.0 share.
        let mut dirty = HashMap::new();
        dirty.insert(ConfiguredObjectiveTag::L1Anchor, -0.0);
        dirty.insert(ConfiguredObjectiveTag::CrossPeriod, f64::NAN);
        dirty.insert(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::Incompat),
            f64::INFINITY,
        );
        dirty.insert(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::Limits),
            f64::NEG_INFINITY,
        );
        let b_dirty = ScoreBreakdown::from_tag_map(&dirty, f64::INFINITY);
        assert_eq!(b_dirty.total, 0.0);
        assert!(b_dirty.total.is_sign_positive());
        assert_eq!(b_dirty.items.len(), 4);
        assert_eq!(b_dirty.non_zero_count(), 0);
        for item in &b_dirty.items {
            assert_eq!(item.score, 0.0);
            assert!(item.score.is_sign_positive());
            assert_eq!(item.share, 0.0);
        }

        // Only negative scores: share stays 0.0 (no NaN) while preserving negative values.
        let mut neg_only = HashMap::new();
        neg_only.insert(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::InterrogationCost),
            -25.0,
        );
        let b_neg = ScoreBreakdown::from_tag_map(&neg_only, -25.0);
        assert_eq!(b_neg.items.len(), 1);
        assert_eq!(b_neg.non_zero_count(), 1);
        assert_eq!(b_neg.items[0].score, -25.0);
        assert_eq!(b_neg.items[0].share, 0.0);
        assert_eq!(b_neg.total, -25.0);

        // Subset of tags preserves canonical order; shares are computed over positive entries only.
        let mut mixed = HashMap::new();
        mixed.insert(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::InterrogationCost),
            -10.0,
        );
        mixed.insert(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::TeacherRotation),
            300.0,
        );
        mixed.insert(ConfiguredObjectiveTag::L1Anchor, 100.0);
        let b_mixed = ScoreBreakdown::from_tag_map(&mixed, 390.0);
        assert_eq!(b_mixed.items.len(), 3);
        assert_eq!(b_mixed.items[0].tag, ConfiguredObjectiveTag::L1Anchor);
        assert!((b_mixed.items[0].share - 0.25).abs() < 1e-9);
        assert_eq!(
            b_mixed.items[1].tag,
            ConfiguredObjectiveTag::Inner(ObjectiveTag::TeacherRotation)
        );
        assert!((b_mixed.items[1].share - 0.75).abs() < 1e-9);
        assert_eq!(
            b_mixed.items[2].tag,
            ConfiguredObjectiveTag::Inner(ObjectiveTag::InterrogationCost)
        );
        assert_eq!(b_mixed.items[2].share, 0.0);
        assert_eq!(b_mixed.non_zero_count(), 3);
    }

    #[test]
    fn compute_score_breakdown_matches_eval_objective_on_hogwarts() {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let ir = config
            .build_ir(&inner, &mut |_| {})
            .expect("hogwarts IR should build");

        let heuristic_cfg = HeuristicConfig {
            seed: 42,
            stop_on_first_solution: true,
            ..HeuristicConfig::default()
        };
        let cancel = CancelToken::new();
        let outcome = solve_configured_ir(&inner.params, &ir, &heuristic_cfg, &cancel)
            .expect("hogwarts first-solution solve should succeed");
        let incumbent = outcome
            .best_solution
            .expect("hogwarts should produce a feasible incumbent");

        let evaluator = CompiledEvaluator::from_model(&ir);
        let mut scratch = evaluator.new_scratch();
        let eval_total = evaluator
            .eval_objective(&incumbent.base_values, &mut scratch)
            .expect("eval_objective should succeed");

        let breakdown = compute_score_breakdown(
            &evaluator,
            &incumbent.base_values,
            incumbent.objective,
            &mut scratch,
        );

        assert!(!breakdown.is_empty());
        assert!(
            (breakdown.items_sum() - eval_total).abs() < 1e-6,
            "items_sum={} eval_total={}",
            breakdown.items_sum(),
            eval_total
        );
        assert!(
            (breakdown.total - eval_total).abs() < 1e-6,
            "breakdown.total={} eval_total={}",
            breakdown.total,
            eval_total
        );
        for item in &breakdown.items {
            assert!(item.score.is_finite());
            assert!(item.share.is_finite() && (0.0..=1.0).contains(&item.share));
            assert!(!item.label.is_empty());
        }

        // Defensive error fallback: mismatched base_values length yields empty items + sanitized total.
        let fallback = compute_score_breakdown(&evaluator, &[], -0.0, &mut scratch);
        assert!(fallback.is_empty());
        assert_eq!(fallback.total, 0.0);
        assert!(fallback.total.is_sign_positive());
    }

    #[test]
    fn score_delta_computation_and_formatting_cover_all_directions_and_edge_cases() {
        let mut ref_map = HashMap::new();
        ref_map.insert(ConfiguredObjectiveTag::L1Anchor, 1_000.0);
        ref_map.insert(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::TeacherRotation),
            3_500.0,
        );
        ref_map.insert(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::SlotRotation),
            200.0,
        );
        ref_map.insert(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::InterrogationCost),
            -0.0,
        );
        let reference = ScoreBreakdown::from_tag_map(&ref_map, 4_700.0);

        let mut alt_map = HashMap::new();
        alt_map.insert(ConfiguredObjectiveTag::L1Anchor, 5_000.0);
        alt_map.insert(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::TeacherRotation),
            700.0,
        );
        alt_map.insert(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::SlotRotation),
            200.0 + 5e-10,
        );
        alt_map.insert(ConfiguredObjectiveTag::CrossPeriod, 125.5);
        let alt = ScoreBreakdown::from_tag_map(&alt_map, 6_025.5);

        // Worse (+4 000,0)
        let d_worse = alt.delta_for_tag(ConfiguredObjectiveTag::L1Anchor, &reference);
        assert_eq!(d_worse.direction, DeltaDirection::Worse);
        assert!((d_worse.delta - 4_000.0).abs() < 1e-9);
        assert_eq!(
            format_score_delta(d_worse),
            Some("+4\u{202f}000,0".to_string())
        );

        // Better (−2 800,0 with Unicode minus U+2212)
        let d_better = alt.delta_for_tag(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::TeacherRotation),
            &reference,
        );
        assert_eq!(d_better.direction, DeltaDirection::Better);
        assert!((d_better.delta - (-2_800.0)).abs() < 1e-9);
        assert_eq!(
            format_score_delta(d_better),
            Some("\u{2212}2\u{202f}800,0".to_string())
        );

        // Equal within DELTA_EPS -> +0.0 (never -0.0) and formatted as None
        let d_eq = alt.delta_for_tag(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::SlotRotation),
            &reference,
        );
        assert_eq!(d_eq.direction, DeltaDirection::Equal);
        assert_eq!(d_eq.delta, 0.0);
        assert!(d_eq.delta.is_sign_positive());
        assert_eq!(format_score_delta(d_eq), None);

        // Tag present only on candidate (absent on reference -> treated as 0.0)
        let d_alt_only = alt.delta_for_tag(ConfiguredObjectiveTag::CrossPeriod, &reference);
        assert_eq!(d_alt_only.direction, DeltaDirection::Worse);
        assert!((d_alt_only.delta - 125.5).abs() < 1e-9);
        assert_eq!(format_score_delta(d_alt_only), Some("+125,5".to_string()));

        // Tag present only on reference with -0.0 -> Equal (+0.0)
        let d_neg_zero = alt.delta_for_tag(
            ConfiguredObjectiveTag::Inner(ObjectiveTag::InterrogationCost),
            &reference,
        );
        assert_eq!(d_neg_zero.direction, DeltaDirection::Equal);
        assert_eq!(d_neg_zero.delta, 0.0);
        assert!(d_neg_zero.delta.is_sign_positive());
        assert_eq!(format_score_delta(d_neg_zero), None);

        // Tag present only on reference with positive score -> Better on candidate
        let d_ref_only = reference.delta_for_tag(ConfiguredObjectiveTag::CrossPeriod, &alt);
        assert_eq!(d_ref_only.direction, DeltaDirection::Better);
        assert!((d_ref_only.delta - (-125.5)).abs() < 1e-9);
        assert_eq!(
            format_score_delta(d_ref_only),
            Some("\u{2212}125,5".to_string())
        );

        // Defensive guards in format_score_delta (non-finite, tiny <= 1e-9, -0.0)
        for bad in [
            ScoreBreakdownDelta {
                delta: f64::NAN,
                direction: DeltaDirection::Worse,
            },
            ScoreBreakdownDelta {
                delta: f64::INFINITY,
                direction: DeltaDirection::Worse,
            },
            ScoreBreakdownDelta {
                delta: f64::NEG_INFINITY,
                direction: DeltaDirection::Better,
            },
            ScoreBreakdownDelta {
                delta: -0.0,
                direction: DeltaDirection::Better,
            },
            ScoreBreakdownDelta {
                delta: -5e-10,
                direction: DeltaDirection::Better,
            },
        ] {
            assert_eq!(format_score_delta(bad), None);
        }
    }
}
