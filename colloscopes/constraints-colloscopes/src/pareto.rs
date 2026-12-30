//! Domain-specific multi-criteria Pareto macro-axes and French auto-labeling for colloscopes.
//!
//! Pure Rust, zero external dependencies, `wasm32-unknown-unknown` compatible.
//!
//! Partitions all 10 [`ConfiguredObjectiveTag`] families into 4 stable macro-axes
//! ([`ColloscopeParetoAxis`]), builds the corresponding [`ParetoPlan`] for the generic
//! IR solver, generates deterministic French profile labels ([`label_pareto_archive`]),
//! and extracts compact per-axis highlight deltas ([`format_pareto_axis_highlights`]).

use std::collections::HashMap;

use collomatique_ir_solver::{ParetoArchive, ParetoPlan, ParetoRole, ParetoSolution};

use crate::{ConfiguredIrModel, ConfiguredObjectiveTag, ObjectiveTag};

/// Numerical tolerance for axis span, highlight significance, and zero-sanitization.
const AXIS_EPS: f64 = 1e-6;
/// Maximum normalized spread across active axes to classify a compromise as `"Équilibrée"`.
const BALANCED_MAX_SPREAD: f64 = 0.25;
/// Maximum normalized coordinate on every spread active axis to classify as `"Équilibrée"`.
const BALANCED_MAX_NORM: f64 = 0.55;
/// Maximum normalized coordinate on the strongest axis to classify as `"Orientée ..."`.
const ORIENTED_MAX_BEST_NORM: f64 = 0.35;
/// Minimum normalized gap between the 1st and 2nd axes to classify as `"Orientée ..."`.
const ORIENTED_MIN_GAP: f64 = 0.25;

/// The 4 domain macro-axes partitioning all 10 [`ConfiguredObjectiveTag`] families.
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, PartialOrd, Ord)]
#[repr(usize)]
pub enum ColloscopeParetoAxis {
    /// Proximity to the existing colloscope (`L1Anchor`) and cross-period continuity (`CrossPeriod`).
    ProximityContinuity = 0,
    /// Teacher and slot rotation balancing (`TeacherRotation`, `SlotRotation`).
    Rotations = 1,
    /// Comfort & cost objectives (`Incompat`, `Limits`, `AvoidTwiceInARow`, `InterrogationCost`).
    ComfortCosts = 2,
    /// Subject and slot pairing objectives (`SubjectPairing`, `SlotPairing`).
    Pairings = 3,
}

impl ColloscopeParetoAxis {
    /// Total number of colloscope Pareto macro-axes.
    pub const COUNT: usize = 4;

    /// All macro-axes in canonical index order `0..COUNT`.
    pub const ALL: [Self; Self::COUNT] = [
        Self::ProximityContinuity,
        Self::Rotations,
        Self::ComfortCosts,
        Self::Pairings,
    ];

    /// Exhaustively map a [`ConfiguredObjectiveTag`] to its domain macro-axis.
    #[inline]
    pub const fn from_tag(tag: ConfiguredObjectiveTag) -> Self {
        match tag {
            ConfiguredObjectiveTag::L1Anchor | ConfiguredObjectiveTag::CrossPeriod => {
                Self::ProximityContinuity
            }
            ConfiguredObjectiveTag::Inner(ObjectiveTag::TeacherRotation)
            | ConfiguredObjectiveTag::Inner(ObjectiveTag::SlotRotation) => Self::Rotations,
            ConfiguredObjectiveTag::Inner(ObjectiveTag::Incompat)
            | ConfiguredObjectiveTag::Inner(ObjectiveTag::Limits)
            | ConfiguredObjectiveTag::Inner(ObjectiveTag::AvoidTwiceInARow)
            | ConfiguredObjectiveTag::Inner(ObjectiveTag::InterrogationCost) => Self::ComfortCosts,
            ConfiguredObjectiveTag::Inner(ObjectiveTag::SubjectPairing)
            | ConfiguredObjectiveTag::Inner(ObjectiveTag::SlotPairing) => Self::Pairings,
        }
    }

    /// Dense index `0..COUNT` of this macro-axis.
    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Recover a [`ColloscopeParetoAxis`] from its dense index `0..COUNT`.
    #[inline]
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::ProximityContinuity),
            1 => Some(Self::Rotations),
            2 => Some(Self::ComfortCosts),
            3 => Some(Self::Pairings),
            _ => None,
        }
    }

    /// Canonical long French label for this macro-axis.
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::ProximityContinuity => "Proximité & continuité",
            Self::Rotations => "Rotations",
            Self::ComfortCosts => "Confort & coûts",
            Self::Pairings => "Appariements",
        }
    }

    /// Short lowercase French label used inside composite profile names
    /// (e.g. `"Orientée rotations"`, `"Compromis proximité / rotations"`).
    #[inline]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::ProximityContinuity => "proximité",
            Self::Rotations => "rotations",
            Self::ComfortCosts => "confort",
            Self::Pairings => "appariements",
        }
    }

    /// Canonical French label when a solution is the single-axis champion for this macro-axis.
    #[inline]
    pub const fn champion_label(self) -> &'static str {
        match self {
            Self::ProximityContinuity => "Meilleure proximité",
            Self::Rotations => "Meilleures rotations",
            Self::ComfortCosts => "Meilleur confort",
            Self::Pairings => "Meilleurs appariements",
        }
    }
}

/// Build the 4-axis domain [`ParetoPlan`] for a [`ConfiguredIrModel`].
///
/// Only axes that receive at least one non-zero-weight objective term in `ir` are marked
/// active; models with fewer than 2 active axes automatically disable passive Pareto capture.
pub fn build_colloscope_pareto_plan(ir: &ConfiguredIrModel) -> ParetoPlan {
    ParetoPlan::from_model(ir, ColloscopeParetoAxis::COUNT, |tag| {
        Some(ColloscopeParetoAxis::from_tag(*tag).index())
    })
}

#[inline]
fn sanitize_zero(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
}

/// Spread bounds `(axis, min, max)` for one active axis whose range across the archive
/// exceeds [`AXIS_EPS`].
#[derive(Debug, Clone, Copy)]
struct SpreadAxis {
    axis: ColloscopeParetoAxis,
    min: f64,
    span: f64,
}

fn collect_spread_axes(archive: &ParetoArchive) -> Vec<SpreadAxis> {
    let mut spread = Vec::with_capacity(ColloscopeParetoAxis::COUNT);
    for axis in ColloscopeParetoAxis::ALL {
        let idx = axis.index();
        if !archive.active_axes.get(idx).copied().unwrap_or(false) {
            continue;
        }
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        for sol in &archive.solutions {
            if let Some(&v) = sol.axis_scores.get(idx)
                && v.is_finite()
            {
                if v < min_v {
                    min_v = v;
                }
                if v > max_v {
                    max_v = v;
                }
            }
        }
        if min_v.is_finite() && max_v.is_finite() {
            let span = max_v - min_v;
            if span.is_finite() && span > AXIS_EPS {
                spread.push(SpreadAxis {
                    axis,
                    min: min_v,
                    span,
                });
            }
        }
    }
    spread
}

fn label_compromise(
    sol: &ParetoSolution,
    global_best: Option<&ParetoSolution>,
    spread_axes: &[SpreadAxis],
) -> String {
    let mut scored: Vec<(ColloscopeParetoAxis, f64, f64)> = Vec::with_capacity(spread_axes.len());
    for &sa in spread_axes {
        let idx = sa.axis.index();
        let Some(&val) = sol.axis_scores.get(idx) else {
            continue;
        };
        if !val.is_finite() {
            continue;
        }
        let norm = sanitize_zero(((val - sa.min) / sa.span).clamp(0.0, 1.0));
        let rel_delta_vs_best = match global_best
            .and_then(|gb| gb.axis_scores.get(idx).copied())
            .filter(|v| v.is_finite())
        {
            Some(best_val) => sanitize_zero((val - best_val) / sa.span),
            None => 0.0,
        };
        scored.push((sa.axis, norm, rel_delta_vs_best));
    }

    if scored.is_empty() {
        return "Compromis".to_string();
    }

    // Strict total order: `(norm, rel_delta_vs_best, axis.index())`.
    scored.sort_by(|&(ax_a, norm_a, rel_a), &(ax_b, norm_b, rel_b)| {
        norm_a
            .total_cmp(&norm_b)
            .then_with(|| rel_a.total_cmp(&rel_b))
            .then_with(|| ax_a.index().cmp(&ax_b.index()))
    });

    let min_norm = scored[0].1;
    let max_norm = scored[scored.len() - 1].1;
    if scored.len() >= 2
        && max_norm - min_norm <= BALANCED_MAX_SPREAD
        && max_norm <= BALANCED_MAX_NORM
    {
        return "Équilibrée".to_string();
    }

    let (best1, norm1, _) = scored[0];
    if norm1 <= ORIENTED_MAX_BEST_NORM
        && (scored.len() < 2 || scored[1].1 - norm1 >= ORIENTED_MIN_GAP)
    {
        return format!("Orientée {}", best1.short_label());
    }

    if scored.len() >= 2 {
        let best2 = scored[1].0;
        format!(
            "Compromis {} / {}",
            best1.short_label(),
            best2.short_label()
        )
    } else {
        "Compromis".to_string()
    }
}

/// Generate deterministic, pairwise-unique French profile labels parallel to `archive.solutions`.
///
/// - [`ParetoRole::GlobalBest`]: `"Meilleure globale"` when `archive.len() > 1`, otherwise
///   `"Meilleure solution"`.
/// - [`ParetoRole::AxisChampion`]:
///   - 1 axis -> [`ColloscopeParetoAxis::champion_label`];
///   - 2 axes -> `"Priorité {s0} / {s1}"`;
///   - `>= 3` (or 0 defensive) axes -> `"Profil multi-critères"`.
/// - [`ParetoRole::Compromise`]: classified from normalized scores over spread active axes
///   (`"Équilibrée"`, `"Orientée {best1}"`, `"Compromis {best1} / {best2}"`, or `"Compromis"`).
/// - Duplicate base labels are disambiguated deterministically with `" (2)"`, `" (3)"`, …
pub fn label_pareto_archive(archive: &ParetoArchive) -> Vec<String> {
    if archive.solutions.is_empty() {
        return Vec::new();
    }

    let total = archive.solutions.len();
    let global_best = archive.global_best();
    let spread_axes = collect_spread_axes(archive);

    let mut base_labels = Vec::with_capacity(total);
    for sol in &archive.solutions {
        let label = match &sol.role {
            ParetoRole::GlobalBest => {
                if total > 1 {
                    "Meilleure globale".to_string()
                } else {
                    "Meilleure solution".to_string()
                }
            }
            ParetoRole::AxisChampion { axes } => {
                let resolved: Vec<ColloscopeParetoAxis> = axes
                    .iter()
                    .filter_map(|&idx| ColloscopeParetoAxis::from_index(idx))
                    .collect();
                match resolved.as_slice() {
                    [only] => only.champion_label().to_string(),
                    [first, second] => {
                        format!(
                            "Priorité {} / {}",
                            first.short_label(),
                            second.short_label()
                        )
                    }
                    _ => "Profil multi-critères".to_string(),
                }
            }
            ParetoRole::Compromise => label_compromise(sol, global_best, &spread_axes),
        };
        base_labels.push(label);
    }

    // Deterministic disambiguation pass: 2nd, 3rd... occurrences get `" (2)"`, `" (3)"`, ...
    let mut seen: HashMap<String, usize> = HashMap::with_capacity(base_labels.len());
    let mut labels = Vec::with_capacity(base_labels.len());
    for base in base_labels {
        let count = seen.entry(base.clone()).or_insert(0);
        *count += 1;
        if *count == 1 {
            labels.push(base);
        } else {
            labels.push(format!("{base} ({})", *count));
        }
    }
    labels
}

/// Extract the up to `max_axes` most notable active macro-axis deltas `sol - global_best`.
///
/// Includes only active axes whose finite delta satisfies `|delta| > 1e-6`, ordered with
/// improvements (`delta < -1e-6`) first, then largest `|delta|`, then ascending axis index.
pub fn format_pareto_axis_highlights(
    sol: &ParetoSolution,
    global_best: &ParetoSolution,
    active_axes: &[bool],
    max_axes: usize,
) -> Vec<(ColloscopeParetoAxis, f64)> {
    if max_axes == 0 {
        return Vec::new();
    }

    let mut highlights = Vec::with_capacity(ColloscopeParetoAxis::COUNT);
    for axis in ColloscopeParetoAxis::ALL {
        let idx = axis.index();
        if !active_axes.get(idx).copied().unwrap_or(false) {
            continue;
        }
        let (Some(&s_val), Some(&b_val)) =
            (sol.axis_scores.get(idx), global_best.axis_scores.get(idx))
        else {
            continue;
        };
        if !s_val.is_finite() || !b_val.is_finite() {
            continue;
        }
        let delta = s_val - b_val;
        if delta.is_finite() && delta.abs() > AXIS_EPS {
            highlights.push((axis, delta));
        }
    }

    highlights.sort_by(|&(ax_a, da), &(ax_b, db)| {
        let gain_a = da < -AXIS_EPS;
        let gain_b = db < -AXIS_EPS;
        gain_b
            .cmp(&gain_a)
            .then_with(|| db.abs().total_cmp(&da.abs()))
            .then_with(|| ax_a.index().cmp(&ax_b.index()))
    });
    highlights.truncate(max_axes);
    highlights
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::PathBuf;

    use collomatique_ir_solver::IncumbentSource;
    use collomatique_model_ir::{IrBuilder, ObjectiveWeight, VarKind};
    use collomatique_storage::deserialize_data;

    use super::*;
    use crate::{ConfiguredConstraintDesc, ConfiguredExtra, SolveConfig, Var};

    fn make_sol(id: u64, role: ParetoRole, axis_scores: [f64; 4]) -> ParetoSolution {
        let objective = axis_scores.iter().sum();
        ParetoSolution {
            id,
            role,
            base_values: Vec::new(),
            objective,
            axis_scores: axis_scores.to_vec(),
            found_at_ms: id * 100,
            source: IncumbentSource::HeuristicWorker(0),
        }
    }

    #[test]
    fn all_ten_tags_partition_bijection_and_labels() {
        assert_eq!(ColloscopeParetoAxis::COUNT, 4);
        assert_eq!(ColloscopeParetoAxis::ALL.len(), 4);

        for (i, &axis) in ColloscopeParetoAxis::ALL.iter().enumerate() {
            assert_eq!(axis.index(), i);
            assert_eq!(ColloscopeParetoAxis::from_index(i), Some(axis));
            assert!(!axis.label().is_empty());
            assert!(!axis.short_label().is_empty());
            assert!(!axis.champion_label().is_empty());
        }
        assert_eq!(ColloscopeParetoAxis::from_index(4), None);
        assert_eq!(ColloscopeParetoAxis::from_index(usize::MAX), None);

        assert_eq!(
            ColloscopeParetoAxis::ProximityContinuity.label(),
            "Proximité & continuité"
        );
        assert_eq!(ColloscopeParetoAxis::Rotations.label(), "Rotations");
        assert_eq!(
            ColloscopeParetoAxis::ComfortCosts.label(),
            "Confort & coûts"
        );
        assert_eq!(ColloscopeParetoAxis::Pairings.label(), "Appariements");

        assert_eq!(
            ColloscopeParetoAxis::ProximityContinuity.short_label(),
            "proximité"
        );
        assert_eq!(ColloscopeParetoAxis::Rotations.short_label(), "rotations");
        assert_eq!(ColloscopeParetoAxis::ComfortCosts.short_label(), "confort");
        assert_eq!(ColloscopeParetoAxis::Pairings.short_label(), "appariements");

        assert_eq!(
            ColloscopeParetoAxis::ProximityContinuity.champion_label(),
            "Meilleure proximité"
        );
        assert_eq!(
            ColloscopeParetoAxis::Rotations.champion_label(),
            "Meilleures rotations"
        );
        assert_eq!(
            ColloscopeParetoAxis::ComfortCosts.champion_label(),
            "Meilleur confort"
        );
        assert_eq!(
            ColloscopeParetoAxis::Pairings.champion_label(),
            "Meilleurs appariements"
        );

        let all_tags: [(ConfiguredObjectiveTag, ColloscopeParetoAxis); 10] = [
            (
                ConfiguredObjectiveTag::L1Anchor,
                ColloscopeParetoAxis::ProximityContinuity,
            ),
            (
                ConfiguredObjectiveTag::CrossPeriod,
                ColloscopeParetoAxis::ProximityContinuity,
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::TeacherRotation),
                ColloscopeParetoAxis::Rotations,
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::SlotRotation),
                ColloscopeParetoAxis::Rotations,
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::Incompat),
                ColloscopeParetoAxis::ComfortCosts,
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::Limits),
                ColloscopeParetoAxis::ComfortCosts,
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::AvoidTwiceInARow),
                ColloscopeParetoAxis::ComfortCosts,
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::InterrogationCost),
                ColloscopeParetoAxis::ComfortCosts,
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::SubjectPairing),
                ColloscopeParetoAxis::Pairings,
            ),
            (
                ConfiguredObjectiveTag::Inner(ObjectiveTag::SlotPairing),
                ColloscopeParetoAxis::Pairings,
            ),
        ];

        let mut unique_tags = HashSet::new();
        let mut hit_axes = [0usize; ColloscopeParetoAxis::COUNT];
        for (tag, expected_axis) in all_tags {
            assert!(unique_tags.insert(tag), "duplicate tag in test table");
            let actual = ColloscopeParetoAxis::from_tag(tag);
            assert_eq!(actual, expected_axis);
            hit_axes[actual.index()] += 1;
        }
        assert_eq!(unique_tags.len(), 10);
        assert_eq!(hit_axes, [2, 2, 4, 2]);
    }

    #[test]
    fn build_plan_on_empty_single_axis_and_hogwarts() {
        // 1. Empty model -> 0 active axes.
        let empty_ir: ConfiguredIrModel = IrBuilder::<
            Var,
            ConfiguredExtra,
            ConfiguredConstraintDesc,
            ConfiguredObjectiveTag,
        >::new()
        .build()
        .expect("empty IR is valid");
        let empty_plan = build_colloscope_pareto_plan(&empty_ir);
        assert_eq!(empty_plan.num_axes(), ColloscopeParetoAxis::COUNT);
        assert_eq!(empty_plan.num_active_axes(), 0);
        assert_eq!(empty_plan.active_axes(), &[false, false, false, false]);
        assert!(!empty_plan.is_meaningful());

        // 2. Single-axis model (plus one zero-weighted term on another axis) -> 1 active axis.
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/hogwarts.collomatique");
        let content = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let (inner, _caveats) = deserialize_data(&content).expect("hogwarts should deserialize");

        let solve_cfg = SolveConfig::default().sanitize(&inner.params);
        let hogwarts_ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .expect("SolveConfig::build_ir succeeds on Hogwarts");

        // Reuse one real Var from Hogwarts to construct a minimal single-axis ConfiguredIrModel.
        let sample_var = hogwarts_ir
            .iter_base_vars()
            .next()
            .map(|(_, v, _)| v.clone())
            .expect("Hogwarts has base vars");
        let mut single_builder = IrBuilder::<
            Var,
            ConfiguredExtra,
            ConfiguredConstraintDesc,
            ConfiguredObjectiveTag,
        >::new();
        let x = single_builder
            .declare_base_var(sample_var, VarKind::Bool)
            .expect("declare base var");
        let x_expr = single_builder.var_expr(x);
        single_builder.add_objective_tagged(
            ObjectiveWeight::ONE,
            x_expr,
            ConfiguredObjectiveTag::Inner(ObjectiveTag::TeacherRotation),
        );
        single_builder.add_objective_tagged(
            ObjectiveWeight::ZERO,
            x_expr,
            ConfiguredObjectiveTag::L1Anchor,
        );
        let single_ir = single_builder.build().expect("single-axis IR is valid");
        let single_plan = build_colloscope_pareto_plan(&single_ir);
        assert_eq!(single_plan.num_axes(), ColloscopeParetoAxis::COUNT);
        assert_eq!(single_plan.num_active_axes(), 1);
        assert_eq!(single_plan.active_axes(), &[false, true, false, false]);
        assert!(!single_plan.is_meaningful());

        // 3. Hogwarts fixture -> >= 2 active axes (meaningful Pareto archive).
        let hogwarts_plan = build_colloscope_pareto_plan(&hogwarts_ir);
        assert_eq!(hogwarts_plan.num_axes(), ColloscopeParetoAxis::COUNT);
        assert!(
            hogwarts_plan.num_active_axes() >= 2,
            "expected Hogwarts to have >= 2 active macro-axes, got {:?}",
            hogwarts_plan.active_axes()
        );
        assert!(hogwarts_plan.is_meaningful());
    }

    #[test]
    fn label_pareto_archive_covers_all_roles_and_disambiguation() {
        // 1. Empty archive.
        assert!(label_pareto_archive(&ParetoArchive::default()).is_empty());

        // 2. Single-solution archive -> "Meilleure solution".
        let single_archive = ParetoArchive {
            revision: 1,
            front_size: 1,
            active_axes: vec![true, true, false, false],
            solutions: vec![make_sol(1, ParetoRole::GlobalBest, [10.0, 20.0, 0.0, 0.0])],
        };
        assert_eq!(
            label_pareto_archive(&single_archive),
            vec!["Meilleure solution".to_string()]
        );

        // 3. All roles in a 3-active-axis archive (axes 0, 1, 2 spread across [0, 100], axis 3 inactive).
        let rich_archive = ParetoArchive {
            revision: 7,
            front_size: 12,
            active_axes: vec![true, true, true, false],
            solutions: vec![
                // Slot 0: GlobalBest
                make_sol(1, ParetoRole::GlobalBest, [50.0, 50.0, 50.0, 0.0]),
                // 1-axis champions
                make_sol(
                    2,
                    ParetoRole::AxisChampion { axes: vec![0] },
                    [0.0, 100.0, 100.0, 0.0],
                ),
                make_sol(
                    3,
                    ParetoRole::AxisChampion { axes: vec![1] },
                    [100.0, 0.0, 100.0, 0.0],
                ),
                make_sol(
                    4,
                    ParetoRole::AxisChampion { axes: vec![2] },
                    [100.0, 100.0, 0.0, 0.0],
                ),
                make_sol(
                    5,
                    ParetoRole::AxisChampion { axes: vec![3] },
                    [60.0, 60.0, 60.0, 0.0],
                ),
                // 2-axis champion
                make_sol(
                    6,
                    ParetoRole::AxisChampion { axes: vec![0, 1] },
                    [10.0, 10.0, 100.0, 0.0],
                ),
                // 3-axis champion + defensive 0-axis champion
                make_sol(
                    7,
                    ParetoRole::AxisChampion {
                        axes: vec![0, 1, 2],
                    },
                    [20.0, 20.0, 20.0, 0.0],
                ),
                make_sol(
                    8,
                    ParetoRole::AxisChampion { axes: vec![] },
                    [30.0, 30.0, 30.0, 0.0],
                ),
                // Compromise: Équilibrée (norms = [0.35, 0.45, 0.50] -> spread 0.15 <= 0.25, max 0.50 <= 0.55)
                make_sol(9, ParetoRole::Compromise, [35.0, 45.0, 50.0, 0.0]),
                // Compromise: Orientée rotations (norms = [0.60, 0.20, 0.80] -> best=0.20 <= 0.35, gap=0.40 >= 0.25)
                make_sol(10, ParetoRole::Compromise, [60.0, 20.0, 80.0, 0.0]),
                // Compromise: Compromis proximité / rotations (norms = [0.25, 0.35, 0.90] -> gap=0.10 < 0.25, max=0.90 > 0.55)
                make_sol(11, ParetoRole::Compromise, [25.0, 35.0, 90.0, 0.0]),
                // Duplicate binary compromise on same pair -> disambiguated " (2)"
                make_sol(12, ParetoRole::Compromise, [30.0, 40.0, 85.0, 0.0]),
                // Third duplicate binary compromise on same pair -> disambiguated " (3)"
                make_sol(13, ParetoRole::Compromise, [40.0, 45.0, 95.0, 0.0]),
            ],
        };

        let labels = label_pareto_archive(&rich_archive);
        assert_eq!(
            labels,
            vec![
                "Meilleure globale",
                "Meilleure proximité",
                "Meilleures rotations",
                "Meilleur confort",
                "Meilleurs appariements",
                "Priorité proximité / rotations",
                "Profil multi-critères",
                "Profil multi-critères (2)",
                "Équilibrée",
                "Orientée rotations",
                "Compromis proximité / rotations",
                "Compromis proximité / rotations (2)",
                "Compromis proximité / rotations (3)",
            ]
        );
        let unique: HashSet<&str> = labels.iter().map(String::as_str).collect();
        assert_eq!(unique.len(), labels.len());

        // 4. Tie-breaking by `rel_delta_vs_best` when normalized coordinates tie.
        // GlobalBest is strong on axis 0 (10.0) and weaker on axis 1 (90.0).
        // Compromise has equal norm (0.5) on axes 0 and 1, so axis 1 improved (-40/100) while
        // axis 0 degraded (+40/100) -> axis 1 (rotations) must precede axis 0 (proximité).
        let tie_archive = ParetoArchive {
            revision: 2,
            front_size: 4,
            active_axes: vec![true, true, true, false],
            solutions: vec![
                make_sol(1, ParetoRole::GlobalBest, [10.0, 90.0, 0.0, 0.0]),
                make_sol(
                    2,
                    ParetoRole::AxisChampion { axes: vec![0] },
                    [0.0, 100.0, 100.0, 0.0],
                ),
                make_sol(
                    3,
                    ParetoRole::AxisChampion { axes: vec![1] },
                    [100.0, 0.0, 100.0, 0.0],
                ),
                make_sol(4, ParetoRole::Compromise, [50.0, 50.0, 90.0, 0.0]),
            ],
        };
        let tie_labels = label_pareto_archive(&tie_archive);
        assert_eq!(tie_labels[3], "Compromis rotations / proximité");

        // 5. Defensive Compromise fallbacks (0 spread axes -> "Compromis"; 1 spread axis -> "Orientée" or "Compromis").
        let no_spread_archive = ParetoArchive {
            revision: 1,
            front_size: 2,
            active_axes: vec![true, true, false, false],
            solutions: vec![
                make_sol(1, ParetoRole::GlobalBest, [10.0, 20.0, 0.0, 0.0]),
                make_sol(2, ParetoRole::Compromise, [10.0, 20.0, 0.0, 0.0]),
            ],
        };
        assert_eq!(
            label_pareto_archive(&no_spread_archive),
            vec!["Meilleure globale", "Compromis"]
        );

        let one_spread_archive = ParetoArchive {
            revision: 1,
            front_size: 3,
            active_axes: vec![true, true, false, false],
            solutions: vec![
                make_sol(1, ParetoRole::GlobalBest, [100.0, 20.0, 0.0, 0.0]),
                make_sol(2, ParetoRole::Compromise, [0.0, 20.0, 0.0, 0.0]),
                make_sol(3, ParetoRole::Compromise, [60.0, 20.0, 0.0, 0.0]),
            ],
        };
        assert_eq!(
            label_pareto_archive(&one_spread_archive),
            vec!["Meilleure globale", "Orientée proximité", "Compromis"]
        );
    }

    #[test]
    fn format_pareto_axis_highlights_orders_gains_amplitude_and_filters() {
        let global_best = make_sol(1, ParetoRole::GlobalBest, [100.0, 500.0, 300.0, 200.0]);
        // Axis 0: +1000.0 (large degradation)
        // Axis 1: -200.0 (gain)
        // Axis 2: -200.0 (same gain amplitude as axis 1, higher index -> comes after axis 1)
        // Axis 3: -400.0 (largest gain, but we will also test inactive filtering)
        let alt = make_sol(2, ParetoRole::Compromise, [1100.0, 300.0, 100.0, -200.0]);

        let all_active = [true, true, true, true];
        let highlights_all = format_pareto_axis_highlights(&alt, &global_best, &all_active, 4);
        assert_eq!(
            highlights_all,
            vec![
                (ColloscopeParetoAxis::Pairings, -400.0),
                (ColloscopeParetoAxis::Rotations, -200.0),
                (ColloscopeParetoAxis::ComfortCosts, -200.0),
                (ColloscopeParetoAxis::ProximityContinuity, 1000.0),
            ]
        );

        // Truncation to `max_axes = 2` and `max_axes = 0`.
        let highlights_top2 = format_pareto_axis_highlights(&alt, &global_best, &all_active, 2);
        assert_eq!(
            highlights_top2,
            vec![
                (ColloscopeParetoAxis::Pairings, -400.0),
                (ColloscopeParetoAxis::Rotations, -200.0),
            ]
        );
        assert!(format_pareto_axis_highlights(&alt, &global_best, &all_active, 0).is_empty());

        // Inactive axis (axis 3) and near-zero delta (axis 1: -5e-7) and NaN (axis 2) are excluded.
        let filtered_alt = ParetoSolution {
            id: 3,
            role: ParetoRole::Compromise,
            base_values: Vec::new(),
            objective: 0.0,
            axis_scores: vec![250.0, 500.0 - 5e-7, f64::NAN, -200.0],
            found_at_ms: 0,
            source: IncumbentSource::HeuristicWorker(0),
        };
        let active_mask = [true, true, true, false];
        let highlights_filtered =
            format_pareto_axis_highlights(&filtered_alt, &global_best, &active_mask, 4);
        assert_eq!(
            highlights_filtered,
            vec![(ColloscopeParetoAxis::ProximityContinuity, 150.0)]
        );
    }

    #[test]
    fn label_pareto_archive_handles_non_finite_truncated_overflow_and_negative_zero() {
        let raw_sol = |id: u64, role: ParetoRole, axis_scores: Vec<f64>| ParetoSolution {
            id,
            role,
            base_values: Vec::new(),
            objective: 0.0,
            axis_scores,
            found_at_ms: 0,
            source: IncumbentSource::HeuristicWorker(0),
        };

        // 1. NaN / ±Inf and truncated/missing `axis_scores` entries.
        let malformed_archive = ParetoArchive {
            revision: 1,
            front_size: 4,
            active_axes: vec![true, true, true, false],
            solutions: vec![
                // GlobalBest with NaN on axis 1 and truncated axis 2.
                raw_sol(1, ParetoRole::GlobalBest, vec![10.0, f64::NAN]),
                // Axis 0 finite range [0, 100], axis 1 finite range [0, 100], axis 2 non-finite.
                raw_sol(
                    2,
                    ParetoRole::AxisChampion { axes: vec![0] },
                    vec![0.0, 100.0, f64::INFINITY],
                ),
                raw_sol(
                    3,
                    ParetoRole::AxisChampion { axes: vec![1] },
                    vec![100.0, 0.0, f64::NEG_INFINITY],
                ),
                // Compromise with NaN on axis 0, valid axis 1 (norm = 0.2 <= 0.35), truncated axis 2.
                raw_sol(4, ParetoRole::Compromise, vec![f64::NAN, 20.0]),
                // Compromise with all non-finite/missing entries -> clean "Compromis" fallback.
                raw_sol(5, ParetoRole::Compromise, vec![f64::INFINITY, f64::NAN]),
                // Compromise with empty `axis_scores` -> disambiguated fallback.
                raw_sol(6, ParetoRole::Compromise, vec![]),
            ],
        };
        assert_eq!(
            label_pareto_archive(&malformed_archive),
            vec![
                "Meilleure globale",
                "Meilleure proximité",
                "Meilleures rotations",
                "Orientée rotations",
                "Compromis",
                "Compromis (2)",
            ]
        );

        // 2. Extreme finite span overflow (`1e308 - (-1e308) == +Inf`) must be skipped cleanly
        // without producing NaN norms or corrupting other valid axes.
        let overflow_archive = ParetoArchive {
            revision: 2,
            front_size: 3,
            active_axes: vec![true, true, false, false],
            solutions: vec![
                raw_sol(1, ParetoRole::GlobalBest, vec![-1e308, 50.0, 0.0, 0.0]),
                raw_sol(
                    2,
                    ParetoRole::AxisChampion { axes: vec![1] },
                    vec![1e308, 0.0, 0.0, 0.0],
                ),
                // Axis 0 overflows span (+Inf) and is excluded; axis 1 has valid span [0, 100].
                raw_sol(3, ParetoRole::Compromise, vec![0.0, 100.0, 0.0, 0.0]),
                raw_sol(4, ParetoRole::Compromise, vec![0.0, 10.0, 0.0, 0.0]),
            ],
        };
        assert_eq!(
            label_pareto_archive(&overflow_archive),
            vec![
                "Meilleure globale",
                "Meilleures rotations",
                "Compromis",
                "Orientée rotations",
            ]
        );

        // 3. Negative scores and `-0.0` tie-breaking before `total_cmp`:
        // On axes 0 and 1, GlobalBest has scores (-100.0, -100.0) and Compromise #4 has
        // identical normalized coordinates (0.0 on both) with `val = -100.0` and `-0.0` on axis 1
        // where `min = -100.0` vs `min = 0.0`:
        // Construct axis 0 over [0.0, 100.0] (GlobalBest = +0.0, Compromise = +0.0 -> norm=+0.0, rel=+0.0)
        // and axis 1 over [-0.0, 100.0] (GlobalBest = +0.0, Compromise = -0.0 -> without sanitize_zero,
        // `-0.0 - 0.0 == -0.0` would sort strictly before `+0.0` under `f64::total_cmp`!).
        // With `sanitize_zero`, both tie cleanly at `0.0` and axis index 0 precedes axis index 1.
        let neg_zero_archive = ParetoArchive {
            revision: 3,
            front_size: 4,
            active_axes: vec![true, true, true, false],
            solutions: vec![
                raw_sol(1, ParetoRole::GlobalBest, vec![0.0, 0.0, -200.0, 0.0]),
                raw_sol(
                    2,
                    ParetoRole::AxisChampion { axes: vec![0] },
                    vec![0.0, 100.0, -100.0, 0.0],
                ),
                raw_sol(
                    3,
                    ParetoRole::AxisChampion { axes: vec![1] },
                    vec![100.0, -0.0, -100.0, 0.0],
                ),
                // Compromise ties at norm=0.0, rel_delta=0.0 on axes 0 and 1, while axis 2 is at
                // max (-100.0 -> norm=1.0), so it classifies as binary "Compromis proximité / rotations"
                // (axis 0 before axis 1, NOT flipped by `-0.0 < +0.0`).
                raw_sol(4, ParetoRole::Compromise, vec![0.0, -0.0, -100.0, 0.0]),
                // Negative-score compromise: norms on negative ranges [-200, -100] -> norm = 0.25 on axis 2,
                // 0.70 on axes 0 and 1 -> "Orientée confort".
                raw_sol(5, ParetoRole::Compromise, vec![70.0, 70.0, -175.0, 0.0]),
            ],
        };
        assert_eq!(
            label_pareto_archive(&neg_zero_archive),
            vec![
                "Meilleure globale",
                "Meilleure proximité",
                "Meilleures rotations",
                "Compromis proximité / rotations",
                "Orientée confort",
            ]
        );
    }
}
