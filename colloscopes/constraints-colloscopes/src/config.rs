use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use collomatique_ilp_modeler::ViolationImplication;
use collomatique_model_ir::{
    BaseVarId, BuildMode, ConstraintAction, ExtraDef, IrBuilder, LinExprBuilder, LinPred,
    ObjectiveWeight,
};
use collomatique_state_colloscopes::InnerData;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::ids::{GroupListId, StudentId};
use ordered_float::OrderedFloat;

use crate::ids::GlobalWeek;
use crate::types::{ConstraintDesc, ExtraVarName, StructuralConstraint};
use crate::vars::Var;
use crate::{ConfiguredColloscopeModel, ConfiguredIrModel};

/// Default weight of the soft L1 "keep the current value" anchor objectives, used when a
/// [`SolveConfig`] does not override it (see [`SolveConfig::l1_anchor_weight`]).
const L1_ANCHOR_WEIGHT: f64 = 1000.0;
/// Default weight of the objectified cross-fixed-period constraints (soft, one independent
/// penalty per objectified constraint), used when a [`SolveConfig`] does not override it (see
/// [`SolveConfig::objectify_cross_fixed_period`]).
const CROSS_PERIOD_WEIGHT: f64 = 1000.0;

/// Extra-variable name space of a [`ConfiguredIrModel`] / [`ConfiguredColloscopeModel`]: the
/// base model's [`ExtraVarName`]s plus the penalty variables introduced by the configuration.
///
/// The anchor penalties are deliberately split per week and per group list (rather than one
/// pooled penalty) because the incremental solver performs far better when the soft
/// objectives are independent across weeks/epochs.
#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub enum ConfiguredExtra {
    /// A base-model extra variable, unchanged.
    Inner(ExtraVarName),
    /// L1 penalty for the "keep current values" anchors of one week's `GroupInInterrogation`
    /// variables.
    AnchorWeek(GlobalWeek),
    /// L1 penalty for the "keep current values" anchors of one recomputed/free group list's
    /// `StudentInGroup` variables.
    AnchorGroupList(GroupListId),
    /// L1 penalty for one objectified cross-fixed-period constraint (indexed sequentially, so
    /// every such penalty extra is distinct and independent).
    CrossPeriod(usize),
}

/// Constraint-description space of a [`ConfiguredIrModel`] / [`ConfiguredColloscopeModel`]: the
/// base model's [`ConstraintDesc`]s plus the hard pin equalities introduced by the configuration.
#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub enum ConfiguredConstraintDesc {
    /// A base-model constraint, unchanged.
    Inner(ConstraintDesc),
    /// A hard `var == value` pin of a non-recomputed variable to its current colloscope value.
    Fixed { var: Var, value: OrderedFloat<f64> },
}

/// Objective-term family tag for a [`ConfiguredIrModel`].
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConfiguredObjectiveTag {
    /// An objective term originating from the canonical colloscope IR.
    Inner(crate::ObjectiveTag),
    /// Soft L1 "keep current value" anchor penalty (`AnchorWeek` / `AnchorGroupList`).
    L1Anchor,
    /// Softened cross-fixed-period constraint penalty (`CrossPeriod`).
    CrossPeriod,
}

/// Blame support: an `Inner` violation dedups exactly as the base description it wraps
/// does, so a configured model's minimal blame reads like the base model's.
///
/// A `Fixed` pin has no category. `MinimalBlame` keeps every uncategorized item that is
/// not an outright duplicate and never asks about implication between them, so distinct
/// pins all survive and none can suppress another — which is what one wants: two broken
/// pins are two separate things the user asked for and did not get.
impl ViolationImplication for ConfiguredConstraintDesc {
    type CategoryKey = crate::types::violation_order::ViolationCategoryKey;

    fn violation_category(&self) -> Option<Self::CategoryKey> {
        match self {
            ConfiguredConstraintDesc::Inner(desc) => desc.violation_category(),
            ConfiguredConstraintDesc::Fixed { .. } => None,
        }
    }

    fn violation_implies(&self, other: &Self) -> bool {
        match (self, other) {
            (ConfiguredConstraintDesc::Inner(a), ConfiguredConstraintDesc::Inner(b)) => {
                a.violation_implies(b)
            }
            // Across the two variants there is nothing to say, and a `Fixed` only ever
            // implies itself. Both arms are unreachable from `MinimalBlame` — it consults
            // implication inside a category only, and `Fixed` has none — but the trait
            // asks for a total answer.
            _ => self == other,
        }
    }
}

/// The modelization-relevant half of a solve request: the problem-scoping refinements (which
/// periods and group lists to recompute, and whether to soften cross-period constraints). It is
/// deliberately independent of the problem [`Parameters`] (the "what to solve" half) and of the
/// conductor strategy (a solve-orchestration concern the caller carries alongside). Reconciled
/// against the current [`Parameters`] by [`sanitize`] and fed into [`build_ir`] or
/// [`build_model`].
///
/// [`sanitize`]: SolveConfig::sanitize
/// [`build_ir`]: SolveConfig::build_ir
/// [`build_model`]: SolveConfig::build_model
#[derive(Debug, Clone, PartialEq)]
pub struct SolveConfig {
    pub periods: BTreeMap<collomatique_state_colloscopes::PeriodId, PeriodSolveData>,
    pub group_lists: BTreeMap<collomatique_state_colloscopes::GroupListId, GroupListSolveData>,
    /// Soften the cross-fixed-period constraints rather than dropping them: `Some(weight)`
    /// objectifies each such constraint with that penalty weight; `None` keeps the hard
    /// behavior (the constraint stays in the model when it can, dropped otherwise).
    pub objectify_cross_fixed_period: Option<f64>,
    /// Penalty weight applied to each softly-anchored "keep the current value" variable
    /// (`AnchorWeek` / `AnchorGroupList` in [`SolveConfig::build_ir`]).
    pub l1_anchor_weight: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PeriodSolveData {
    pub recompute: bool,
    pub use_current_values: bool,
}

impl Default for PeriodSolveData {
    fn default() -> Self {
        PeriodSolveData {
            recompute: true,
            use_current_values: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct GroupListSolveData {
    /// `Some` recomputes this group list's `StudentInGroup` variables (freely, or softly anchored
    /// per [`GroupListRecompute`]); `None` pins them to their current values.
    pub recompute: Option<GroupListRecompute>,
}

/// How a recomputed group list treats its current values. Only meaningful when the group list
/// is recomputed, hence carried inside [`GroupListSolveData::recompute`].
#[derive(Debug, Clone, PartialEq)]
pub struct GroupListRecompute {
    /// Softly anchor the recomputed variables to their current values (an L1 objective) instead
    /// of leaving them entirely free.
    pub previous_values_as_objective: bool,
}

impl Default for SolveConfig {
    fn default() -> Self {
        SolveConfig {
            periods: BTreeMap::new(),
            group_lists: BTreeMap::new(),
            objectify_cross_fixed_period: Some(CROSS_PERIOD_WEIGHT),
            l1_anchor_weight: L1_ANCHOR_WEIGHT,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BaseVarClass {
    GiiRecompute,
    GiiFixedUseCurrent,
    GiiFixedDrop,
    SigRecompute,
    SigFixed,
}

impl BaseVarClass {
    #[inline]
    fn is_recompute(self) -> bool {
        matches!(self, Self::GiiRecompute | Self::SigRecompute)
    }
}

impl SolveConfig {
    /// Reconcile this config against the parameters it will be solved against, dropping or
    /// adjusting any refinements that no longer apply.
    pub fn sanitize(self, params: &Parameters) -> Self {
        let new_periods: BTreeMap<_, _> = params
            .periods
            .period_ids()
            .map(|id| {
                (
                    id,
                    match self.periods.get(&id) {
                        Some(data) => data.clone(),
                        None => PeriodSolveData::default(),
                    },
                )
            })
            .collect();
        let new_group_lists: BTreeMap<_, _> = params
            .group_lists
            .group_list_map
            .keys()
            .map(|id| {
                (
                    id,
                    match self.group_lists.get(&id) {
                        Some(data) => data.clone(),
                        None => GroupListSolveData::default(),
                    },
                )
            })
            .collect();
        SolveConfig {
            periods: new_periods,
            group_lists: new_group_lists,
            objectify_cross_fixed_period: self.objectify_cross_fixed_period,
            l1_anchor_weight: self.l1_anchor_weight,
        }
    }

    /// The [`GroupListSolveData`] governing a `StudentInGroup` variable of the given group list,
    /// defaulting to [`GroupListSolveData::default`] when the group list carries no explicit
    /// config.
    fn group_list_data(&self, group_list: &GroupListId) -> GroupListSolveData {
        self.group_lists
            .get(group_list)
            .cloned()
            .unwrap_or_default()
    }

    /// Group lists held fixed under this configuration (every list with `recompute: None`),
    /// paired with their current placements from `colloscope`.
    pub fn fixed_group_lists(
        &self,
        params: &Parameters,
        colloscope: &Colloscope,
    ) -> BTreeMap<GroupListId, BTreeMap<StudentId, u32>> {
        let fixed_ids: BTreeSet<GroupListId> = params
            .group_lists
            .group_list_map
            .keys()
            .filter(|id| self.group_list_data(id).recompute.is_none())
            .collect();
        crate::fixed_group_lists_subset(params, colloscope, &fixed_ids)
    }

    /// Build the configured IR model directly from `data`, streaming build log lines through `log`.
    ///
    /// Runs entirely in `collomatique-model-ir` (no `ilp-modeler` dependency):
    /// 1. Builds the canonical IR (`BuildMode::Full`), specializes it for fixed group lists
    ///    (`recompute: None`), and wraps extra/constraint/objective namespaces.
    /// 2. Computes the transitive dependency graph, filters hard constraints and pre-existing
    ///    objective terms to the recomputed part of the problem, and optionally objectifies
    ///    cross-fixed-period constraints (`ConfiguredExtra::CrossPeriod`).
    /// 3. Appends hard `Fixed` pins for non-recomputed variables and soft per-week /
    ///    per-group-list L1 anchors (`AnchorWeek` / `AnchorGroupList`) for recomputed opt-in
    ///    variables.
    pub fn build_ir(
        &self,
        data: &InnerData,
        log: &mut (dyn FnMut(&str) + Send),
    ) -> Result<ConfiguredIrModel, String> {
        // Validate weights before doing any heavy work.
        if !self.l1_anchor_weight.is_finite() || self.l1_anchor_weight < 0.0 {
            return Err(format!(
                "invalid l1_anchor_weight {}: must be finite and non-negative",
                self.l1_anchor_weight
            ));
        }
        let anchor_weight = ObjectiveWeight::from_f64(self.l1_anchor_weight).map_err(|_| {
            format!(
                "invalid l1_anchor_weight {}: cannot be represented as a rational objective weight",
                self.l1_anchor_weight
            )
        })?;

        let cross_weight = match self.objectify_cross_fixed_period {
            Some(w) => {
                if !w.is_finite() || w < 0.0 {
                    return Err(format!(
                        "invalid objectify_cross_fixed_period weight {w}: must be finite and non-negative"
                    ));
                }
                let weight = ObjectiveWeight::from_f64(w).map_err(|_| {
                    format!(
                        "invalid objectify_cross_fixed_period weight {w}: cannot be represented as a rational objective weight"
                    )
                })?;
                Some(weight)
            }
            None => None,
        };

        let t_total = Instant::now();

        // Phase 1: Canonical IR construction & fixed group-list specialization.
        log("--- Building canonical IR (1/3) ---");
        log("");

        let params = &data.params;
        let colloscope = &data.colloscope;
        let fixed = self.fixed_group_lists(params, colloscope);
        let fixed_ids: BTreeSet<GroupListId> = fixed.keys().copied().collect();

        let t = Instant::now();
        let canonical = crate::ir_builder::build_ir(params, BuildMode::Full);
        let canonical_stats = canonical.stats();
        log(&format!(
            "  Canonical IR built ({:.2?}: {} base vars, {} extras, {} constraints, {} objectives)",
            t.elapsed(),
            canonical_stats.num_base_vars,
            canonical_stats.num_extras,
            canonical_stats.num_constraints,
            canonical_stats.num_objectives,
        ));

        let base_ir = if fixed.is_empty() {
            canonical
        } else {
            let t = Instant::now();
            let spec =
                crate::ir_builder::specialize_for_fixed_group_lists(&canonical, params, &fixed);
            let spec_stats = spec.stats();
            log(&format!(
                "  Specialized for {} fixed group list(s) ({:.2?}: {} base vars, {} extras, {} constraints, {} objectives)",
                fixed.len(),
                t.elapsed(),
                spec_stats.num_base_vars,
                spec_stats.num_extras,
                spec_stats.num_constraints,
                spec_stats.num_objectives,
            ));
            spec
        };

        let wrapped_ir = base_ir
            .map_names(
                ConfiguredExtra::Inner,
                ConfiguredConstraintDesc::Inner,
                ConfiguredObjectiveTag::Inner,
            )
            .expect("bijective wrapping cannot produce duplicate extras");

        // Phase 2: Dependency graph, constraint/objective filtering & cross-period objectification.
        log("");
        log("--- Filtering and objectifying IR (2/3) ---");
        log("");

        let week_period_data: Vec<PeriodSolveData> = params
            .walk_weeks()
            .map(|(period_id, _week_id, _week_desc)| {
                self.periods.get(&period_id).cloned().unwrap_or_default()
            })
            .collect();

        let base_class: Vec<BaseVarClass> = wrapped_ir
            .base_vars()
            .iter()
            .map(|(var, _kind)| match var {
                Var::GroupInInterrogation { week, .. } => {
                    let pd = week_period_data.get(week.0).cloned().unwrap_or_default();
                    if pd.recompute {
                        BaseVarClass::GiiRecompute
                    } else if pd.use_current_values {
                        BaseVarClass::GiiFixedUseCurrent
                    } else {
                        BaseVarClass::GiiFixedDrop
                    }
                }
                Var::StudentInGroup { group_list, .. } => {
                    if self.group_list_data(group_list).recompute.is_some() {
                        BaseVarClass::SigRecompute
                    } else {
                        BaseVarClass::SigFixed
                    }
                }
            })
            .collect();

        let graph = wrapped_ir.dependency_graph();
        let mut kept = 0usize;
        let mut dropped = 0usize;
        let mut objectified = 0usize;
        let mut next_cross_idx = 0usize;

        let filtered_ir = wrapped_ir
            .filter_and_objectify(
                |cid, _expr, desc| {
                    let mut touches_gii = false;
                    let mut has_fixed_gii = false;
                    let mut has_drop_gii = false;
                    let mut has_fixed_sig = false;
                    let mut footprint_empty = true;

                    graph.for_each_constraint_base_var(&wrapped_ir, cid, |b| {
                        footprint_empty = false;
                        match base_class[b.index()] {
                            BaseVarClass::GiiRecompute => {
                                touches_gii = true;
                            }
                            BaseVarClass::GiiFixedUseCurrent => {
                                touches_gii = true;
                                has_fixed_gii = true;
                            }
                            BaseVarClass::GiiFixedDrop => {
                                touches_gii = true;
                                has_fixed_gii = true;
                                has_drop_gii = true;
                            }
                            BaseVarClass::SigRecompute => {}
                            BaseVarClass::SigFixed => {
                                has_fixed_sig = true;
                            }
                        }
                    });

                    if touches_gii {
                        if !has_fixed_gii {
                            kept += 1;
                            ConstraintAction::Keep
                        } else if has_drop_gii {
                            dropped += 1;
                            ConstraintAction::Drop
                        } else if let Some(weight) = cross_weight {
                            objectified += 1;
                            ConstraintAction::Objectify {
                                weight,
                                tag: ConfiguredObjectiveTag::CrossPeriod,
                            }
                        } else {
                            kept += 1;
                            ConstraintAction::Keep
                        }
                    } else {
                        let drop = has_fixed_sig
                            || (footprint_empty
                                && matches!(
                                    desc,
                                    ConfiguredConstraintDesc::Inner(ConstraintDesc::Level1(
                                        StructuralConstraint::StudentHasGroup { group_list, .. }
                                    )) if self.group_list_data(group_list).recompute.is_none()
                                ));
                        if drop {
                            dropped += 1;
                            ConstraintAction::Drop
                        } else {
                            kept += 1;
                            ConstraintAction::Keep
                        }
                    }
                },
                |node, _tag| {
                    graph.node_any_base_var(node, |b| base_class[b.index()].is_recompute())
                },
                |_cid, _half_idx| {
                    let idx = next_cross_idx;
                    next_cross_idx += 1;
                    ConfiguredExtra::CrossPeriod(idx)
                },
            )
            .map_err(|e| format!("failed to filter and objectify configured IR: {e}"))?;

        log(&format!(
            "  Constraints: {kept} kept, {dropped} dropped, {objectified} objectified"
        ));

        // Phase 3: Deterministic hard pins (`Fixed`) and soft L1 anchors (`AnchorWeek` /
        // `AnchorGroupList`).
        log("");
        log("--- Finalizing configured IR (3/3) ---");
        log("");

        let current_config = crate::convert::build_config(params, colloscope, &fixed_ids)
            .map_err(|e| format!("colloscope is not compatible with parameters: {e}"))?;

        let mut pins: Vec<(BaseVarId, Var, i64)> = Vec::new();
        let mut anchor_weeks: BTreeMap<GlobalWeek, Vec<(BaseVarId, i64)>> = BTreeMap::new();
        let mut anchor_group_lists: BTreeMap<GroupListId, Vec<(BaseVarId, i64)>> = BTreeMap::new();
        let emit_anchors = !anchor_weight.is_zero();

        for (id, var, _kind) in filtered_ir.iter_base_vars() {
            let int_val = i64::from(current_config.get(var.clone()).is_some_and(|v| v > 0.5));
            match var {
                Var::GroupInInterrogation { week, .. } => {
                    let pd = week_period_data.get(week.0).cloned().unwrap_or_default();
                    if !pd.recompute {
                        pins.push((id, var.clone(), int_val));
                    } else if emit_anchors && pd.use_current_values {
                        anchor_weeks.entry(*week).or_default().push((id, int_val));
                    }
                }
                Var::StudentInGroup { group_list, .. } => {
                    let gd = self.group_list_data(group_list);
                    match gd.recompute {
                        None => {
                            pins.push((id, var.clone(), int_val));
                        }
                        Some(ref r) => {
                            if emit_anchors && r.previous_values_as_objective {
                                anchor_group_lists
                                    .entry(*group_list)
                                    .or_default()
                                    .push((id, int_val));
                            }
                        }
                    }
                }
            }
        }

        let pin_count = pins.len();
        let anchor_week_count = anchor_weeks.len();
        let anchor_group_list_count = anchor_group_lists.len();

        let mut builder = IrBuilder::from_model(filtered_ir);

        for (id, var, int_val) in pins {
            let expr = builder.var_expr(id);
            builder.add_linear_constraint(
                LinPred::eq(expr, int_val),
                ConfiguredConstraintDesc::Fixed {
                    var,
                    value: OrderedFloat(int_val as f64),
                },
            );
        }

        for (week, vars) in anchor_weeks {
            let mut lin = LinExprBuilder::with_capacity(vars.len());
            for (id, val) in vars {
                if val == 0 {
                    lin.add_var(id);
                } else {
                    lin.add_const(1);
                    lin.sub_var(id);
                }
            }
            let s_expr = builder.push_lin_expr(&lin);
            let extra = builder
                .define_extra(ConfiguredExtra::AnchorWeek(week), ExtraDef::MaxZero(s_expr))
                .map_err(|e| format!("failed to define anchor week extra: {e}"))?;
            let extra_expr = builder.var_expr(extra);
            builder.add_objective_tagged(
                anchor_weight,
                extra_expr,
                ConfiguredObjectiveTag::L1Anchor,
            );
        }

        for (group_list, vars) in anchor_group_lists {
            let mut lin = LinExprBuilder::with_capacity(vars.len());
            for (id, val) in vars {
                if val == 0 {
                    lin.add_var(id);
                } else {
                    lin.add_const(1);
                    lin.sub_var(id);
                }
            }
            let s_expr = builder.push_lin_expr(&lin);
            let extra = builder
                .define_extra(
                    ConfiguredExtra::AnchorGroupList(group_list),
                    ExtraDef::MaxZero(s_expr),
                )
                .map_err(|e| format!("failed to define anchor group list extra: {e}"))?;
            let extra_expr = builder.var_expr(extra);
            builder.add_objective_tagged(
                anchor_weight,
                extra_expr,
                ConfiguredObjectiveTag::L1Anchor,
            );
        }

        log(&format!("  Pinned {pin_count} non-recomputed variables"));
        log(&format!(
            "  Anchored current values across {anchor_week_count} week(s) and {anchor_group_list_count} group list(s)"
        ));

        let model = builder
            .build()
            .map_err(|e| format!("failed to build configured IR: {e:?}"))?;
        let stats = model.stats();
        log(&format!(
            "  Configured IR ready ({:.2?}: {} base vars, {} extras, {} constraints, {} objectives)",
            t_total.elapsed(),
            stats.num_base_vars,
            stats.num_extras,
            stats.num_constraints,
            stats.num_objectives,
        ));
        Ok(model)
    }

    /// Build the legacy `ilp-modeler` model to be solved from the current `data`, streaming
    /// build log lines through `log`.
    ///
    /// Transitional bridge over [`SolveConfig::build_ir`] →
    /// [`collomatique_model_ir::lower_to_modeler_model_with_log`] for the legacy solver.
    pub fn build_model(
        &self,
        data: &InnerData,
        log: &mut (dyn FnMut(&str) + Send),
    ) -> Result<ConfiguredColloscopeModel, String> {
        let ir = self.build_ir(data, log)?;
        log("");
        // Must NOT start with "---": Python tests (`build_model.py`) assert exactly 3 "---"
        // phase markers ((1/3), (2/3), (3/3)), all emitted by `build_ir`.
        log("[build_model] Lowering configured IR to legacy ILP model...");
        collomatique_model_ir::lower_to_modeler_model_with_log(&ir, &mut |line| log(line))
            .map_err(|e| format!("failed to lower configured IR to ILP model: {e}"))
    }
}

#[cfg(test)]
mod tests;
