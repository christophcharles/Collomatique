//! Structural transformations on [`IrModel`]: name mapping, filtering,
//! objective stripping, constraint objectification, and dead-extra compaction.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use collomatique_ilp::UsableData;

use crate::arena::IrArena;
use crate::builder::{
    checked_lin_expr_bounds_i128, propagate_extra_bounds, remap_bool_lit, remap_extra_def,
    remap_lin_expr, remap_lin_pred,
};
use crate::errors::{DuplicateExtra, ObjectifyError};
use crate::model::IrModel;
use crate::types::{
    BaseVarId, BoolLit, Bounds, CmpOp, ConstraintExpr, ConstraintId, ExtraDef, ExtraId, LinExprRef,
    LinPred, NodeId, ObjectiveTerm, ObjectiveWeight, VarKind,
};

/// Action applied to each constraint in [`IrModel::filter_and_objectify`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConstraintAction<O> {
    /// Retain the constraint as a hard constraint.
    Keep,
    /// Remove the constraint without adding any penalty.
    Drop,
    /// Soften the constraint into a weighted violation penalty in the objective.
    Objectify { weight: ObjectiveWeight, tag: O },
}

// ---------------------------------------------------------------------------
// Shared liveness marking & arena compaction
// ---------------------------------------------------------------------------

/// Perform reverse topological liveness marking from `constraints` and non-zero
/// `objectives`, prune unreachable extras, and compact all arena slices into a
/// fresh [`IrArena`].
///
/// Zero-weight [`ObjectiveTerm`]s are ignored during liveness marking and dropped
/// from the resulting model so dead extras are never remapped.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compact_live_extras<B, E, C, O>(
    base_vars: Vec<(B, VarKind)>,
    base_var_index: HashMap<B, BaseVarId>,
    extras: Vec<(E, ExtraDef, Bounds)>,
    constraints: Vec<(ConstraintExpr, C)>,
    objectives: Vec<ObjectiveTerm<O>>,
    src_arena: &IrArena,
) -> Result<IrModel<B, E, C, O>, ()>
where
    B: Hash + Eq,
    E: Hash + Eq + Clone,
{
    let mut live = vec![false; extras.len()];

    for (expr, _) in &constraints {
        match *expr {
            ConstraintExpr::Linear(pred) => {
                mark_lin_expr_live(src_arena, pred.expr, &mut live);
            }
            ConstraintExpr::Implies { cond, target } => {
                if let NodeId::Extra(e) = cond.node() {
                    live[e.index()] = true;
                }
                mark_lin_expr_live(src_arena, target.expr, &mut live);
            }
            ConstraintExpr::Infeasible => {}
        }
    }
    for obj in &objectives {
        if obj.weight.is_zero() {
            continue;
        }
        mark_lin_expr_live(src_arena, obj.expr, &mut live);
    }

    for idx in (0..extras.len()).rev() {
        if !live[idx] {
            continue;
        }
        mark_extra_def_live(src_arena, extras[idx].1, &mut live);
    }

    let mut final_remap: Vec<Option<ExtraId>> = vec![None; extras.len()];
    let mut num_live: u32 = 0;
    for (idx, &is_live) in live.iter().enumerate() {
        if is_live {
            final_remap[idx] = Some(ExtraId::new(num_live));
            num_live += 1;
        }
    }

    let mut final_arena = IrArena::default();
    let mut final_extra_names: Vec<E> = Vec::with_capacity(num_live as usize);
    let mut final_extra_index: HashMap<E, ExtraId> = HashMap::with_capacity(num_live as usize);
    let mut final_extra_defs: Vec<ExtraDef> = Vec::with_capacity(num_live as usize);
    let mut final_extra_bounds: Vec<Bounds> = Vec::with_capacity(num_live as usize);

    for (idx, (name, def, bounds)) in extras.into_iter().enumerate() {
        if let Some(new_id) = final_remap[idx] {
            let mapped_def = remap_extra_def(def, src_arena, &mut final_arena, &final_remap);
            final_extra_index.insert(name.clone(), new_id);
            final_extra_names.push(name);
            final_extra_defs.push(mapped_def);
            final_extra_bounds.push(bounds);
        }
    }

    let final_constraints: Vec<(ConstraintExpr, C)> = constraints
        .into_iter()
        .map(|(expr, desc)| {
            let mapped = match expr {
                ConstraintExpr::Linear(pred) => ConstraintExpr::Linear(remap_lin_pred(
                    pred,
                    src_arena,
                    &mut final_arena,
                    &final_remap,
                )),
                ConstraintExpr::Implies { cond, target } => ConstraintExpr::Implies {
                    cond: remap_bool_lit(cond, &final_remap),
                    target: remap_lin_pred(target, src_arena, &mut final_arena, &final_remap),
                },
                ConstraintExpr::Infeasible => ConstraintExpr::Infeasible,
            };
            (mapped, desc)
        })
        .collect();

    let final_objectives: Vec<ObjectiveTerm<O>> = objectives
        .into_iter()
        .filter(|obj| !obj.weight.is_zero())
        .map(|obj| ObjectiveTerm {
            weight: obj.weight,
            expr: remap_lin_expr(obj.expr, src_arena, &mut final_arena, &final_remap),
            tag: obj.tag,
        })
        .collect();

    if final_arena.has_overflow {
        return Err(());
    }

    Ok(IrModel {
        base_vars,
        base_var_index,
        extra_names: final_extra_names,
        extra_index: final_extra_index,
        extra_defs: final_extra_defs,
        extra_bounds: final_extra_bounds,
        constraints: final_constraints,
        objectives: final_objectives,
        arena: final_arena,
    })
}

fn mark_lin_expr_live(arena: &IrArena, expr: LinExprRef, live: &mut [bool]) {
    for &(node, _) in arena.lin_terms(expr.terms) {
        if let NodeId::Extra(e) = node {
            live[e.index()] = true;
        }
    }
}

fn mark_extra_def_live(arena: &IrArena, def: ExtraDef, live: &mut [bool]) {
    match def {
        ExtraDef::BoolAnd(slice) | ExtraDef::BoolOr(slice) => {
            for &lit in arena.bool_lits(slice) {
                if let NodeId::Extra(e) = lit.node() {
                    live[e.index()] = true;
                }
            }
        }
        ExtraDef::BoolDot(slice) => {
            for &(a, b) in arena.bool_pairs(slice) {
                if let NodeId::Extra(e) = a.node() {
                    live[e.index()] = true;
                }
                if let NodeId::Extra(e) = b.node() {
                    live[e.index()] = true;
                }
            }
        }
        ExtraDef::Reify(pred) => {
            mark_lin_expr_live(arena, pred.expr, live);
        }
        ExtraDef::IntMin(slice) | ExtraDef::IntMax(slice) => {
            for &expr in arena.lin_exprs(slice) {
                mark_lin_expr_live(arena, expr, live);
            }
        }
        ExtraDef::MaxZero(expr) | ExtraDef::Abs(expr) => {
            mark_lin_expr_live(arena, expr, live);
        }
    }
}

// ---------------------------------------------------------------------------
// IrModel transformation methods
// ---------------------------------------------------------------------------

impl<B: Hash + Eq, E: Hash + Eq, C, O> IrModel<B, E, C, O> {
    /// Map extra names, constraint descriptions, and objective tags without
    /// cloning or reallocating the arena or extra definitions.
    ///
    /// Fails with [`DuplicateExtra`] if `map_extra` maps two distinct extras
    /// to the same `E2`.
    pub fn map_names<E2, C2, O2>(
        self,
        mut map_extra: impl FnMut(E) -> E2,
        mut map_constraint: impl FnMut(C) -> C2,
        mut map_objective_tag: impl FnMut(O) -> O2,
    ) -> Result<IrModel<B, E2, C2, O2>, DuplicateExtra<E2>>
    where
        E2: UsableData,
    {
        let mut extra_names = Vec::with_capacity(self.extra_names.len());
        let mut extra_index = HashMap::with_capacity(self.extra_names.len());
        for (idx, old_name) in self.extra_names.into_iter().enumerate() {
            let new_name = map_extra(old_name);
            let id = ExtraId::new(idx as u32);
            if extra_index.insert(new_name.clone(), id).is_some() {
                return Err(DuplicateExtra(new_name));
            }
            extra_names.push(new_name);
        }

        let constraints = self
            .constraints
            .into_iter()
            .map(|(expr, desc)| (expr, map_constraint(desc)))
            .collect();

        let objectives = self
            .objectives
            .into_iter()
            .map(|obj| ObjectiveTerm {
                weight: obj.weight,
                expr: obj.expr,
                tag: map_objective_tag(obj.tag),
            })
            .collect();

        Ok(IrModel {
            base_vars: self.base_vars,
            base_var_index: self.base_var_index,
            extra_names,
            extra_index,
            extra_defs: self.extra_defs,
            extra_bounds: self.extra_bounds,
            constraints,
            objectives,
            arena: self.arena,
        })
    }

    /// Return a copy of this model with all objective terms removed (including
    /// purely constant terms) and all objective-only extras pruned.
    ///
    /// Preserves all base variables and all hard constraints.
    pub fn without_objectives(&self) -> IrModel<B, E, C, O>
    where
        B: UsableData,
        E: UsableData,
        C: Clone,
    {
        let extras: Vec<(E, ExtraDef, Bounds)> = self
            .extra_names
            .iter()
            .cloned()
            .zip(self.extra_defs.iter().copied())
            .zip(self.extra_bounds.iter().copied())
            .map(|((name, def), bounds)| (name, def, bounds))
            .collect();

        compact_live_extras(
            self.base_vars.clone(),
            self.base_var_index.clone(),
            extras,
            self.constraints.clone(),
            Vec::new(),
            &self.arena,
        )
        .expect("stripping objectives from a valid IrModel cannot overflow")
    }

    /// Filter constraints and pre-existing objective terms while preserving all
    /// base variables (and their [`BaseVarId`]s).
    ///
    /// Pre-existing objective terms are filtered term-by-term via
    /// `keep_objective_node(node, &term.tag)`:
    /// - Zero-weight objective terms are dropped.
    /// - If a term had variable terms and all of them were filtered out, the
    ///   entire [`ObjectiveTerm`] is dropped (no orphan constant is left behind).
    /// - Purely constant non-zero terms are retained.
    ///
    /// Unreachable extras are pruned and compacted.
    pub fn filter(
        &self,
        mut keep_constraint: impl FnMut(ConstraintId, ConstraintExpr, &C) -> bool,
        keep_objective_node: impl FnMut(NodeId, &O) -> bool,
    ) -> IrModel<B, E, C, O>
    where
        B: UsableData,
        E: UsableData,
        C: Clone,
        O: Clone,
    {
        self.filter_and_objectify(
            |cid, expr, desc| {
                if keep_constraint(cid, expr, desc) {
                    ConstraintAction::Keep
                } else {
                    ConstraintAction::Drop
                }
            },
            keep_objective_node,
            |_, _| unreachable!("filter never objectifies constraints"),
        )
        .expect("filtering a valid IrModel without objectification cannot fail")
    }

    /// Soften selected constraints into weighted violation penalties in the
    /// objective while keeping all other constraints and all pre-existing
    /// objective terms.
    ///
    /// `make_penalty_extra(cid, half_idx)` is called whenever a convex penalty
    /// extra (`MaxZero` or `Abs`) is emitted, using `half_idx = 0` for single
    /// penalties and the `Leq` half of `Implies { Eq }`, and `half_idx = 1` for
    /// the `Geq` half of `Implies { Eq }`.
    pub fn objectify(
        &self,
        mut should_objectify: impl FnMut(
            ConstraintId,
            ConstraintExpr,
            &C,
        ) -> Option<(ObjectiveWeight, O)>,
        make_penalty_extra: impl FnMut(ConstraintId, usize) -> E,
    ) -> Result<IrModel<B, E, C, O>, ObjectifyError<E>>
    where
        B: UsableData,
        E: UsableData,
        C: Clone,
        O: Clone,
    {
        self.filter_and_objectify(
            |cid, expr, desc| match should_objectify(cid, expr, desc) {
                Some((weight, tag)) => ConstraintAction::Objectify { weight, tag },
                None => ConstraintAction::Keep,
            },
            |_, _| true,
            make_penalty_extra,
        )
    }

    /// Combined single-pass filtering and constraint objectification.
    ///
    /// 1. Pre-existing objectives are filtered term-by-term via
    ///    `keep_objective_node`. Newly emitted objectified penalty terms are
    ///    never passed through `keep_objective_node`.
    /// 2. Each constraint is classified by `classify_constraint`:
    ///    - [`ConstraintAction::Keep`] retains it as a hard constraint.
    ///    - [`ConstraintAction::Drop`] removes it.
    ///    - [`ConstraintAction::Objectify`] validates `weight.den > 0` and
    ///      `!weight.is_negative()`, drops the constraint if `weight.is_zero()`,
    ///      and otherwise emits the exact violation penalty (using `MaxZero` /
    ///      `Abs` extras or direct linear expressions when bounds determine the
    ///      sign).
    /// 3. Unreachable extras are pruned and compacted into a fresh arena.
    pub fn filter_and_objectify(
        &self,
        mut classify_constraint: impl FnMut(ConstraintId, ConstraintExpr, &C) -> ConstraintAction<O>,
        mut keep_objective_node: impl FnMut(NodeId, &O) -> bool,
        mut make_penalty_extra: impl FnMut(ConstraintId, usize) -> E,
    ) -> Result<IrModel<B, E, C, O>, ObjectifyError<E>>
    where
        B: UsableData,
        E: UsableData,
        C: Clone,
        O: Clone,
    {
        let mut tent_arena = self.arena.clone();
        let mut tent_extras: Vec<(E, ExtraDef, Bounds)> = self
            .extra_names
            .iter()
            .cloned()
            .zip(self.extra_defs.iter().copied())
            .zip(self.extra_bounds.iter().copied())
            .map(|((name, def), bounds)| (name, def, bounds))
            .collect();
        let mut tent_extra_bounds: Vec<Bounds> = self.extra_bounds.clone();
        let mut new_extra_names: HashSet<E> = HashSet::new();

        let mut tent_constraints: Vec<(ConstraintExpr, C)> =
            Vec::with_capacity(self.constraints.len());
        let mut tent_objectives: Vec<ObjectiveTerm<O>> = Vec::with_capacity(self.objectives.len());

        // Step 1: Filter pre-existing objectives term-by-term.
        for obj in &self.objectives {
            if obj.weight.is_zero() {
                continue;
            }
            let old_terms = self.lin_terms(obj.expr.terms);
            if old_terms.is_empty() {
                if obj.expr.constant != 0 {
                    tent_objectives.push(ObjectiveTerm {
                        weight: obj.weight,
                        expr: LinExprRef::constant(obj.expr.constant),
                        tag: obj.tag.clone(),
                    });
                }
                continue;
            }

            let kept_terms: Vec<(NodeId, i64)> = old_terms
                .iter()
                .copied()
                .filter(|&(node, _)| keep_objective_node(node, &obj.tag))
                .collect();
            if kept_terms.is_empty() {
                continue;
            }

            let terms = tent_arena.push_lin_terms(kept_terms);
            tent_objectives.push(ObjectiveTerm {
                weight: obj.weight,
                expr: LinExprRef {
                    terms,
                    constant: obj.expr.constant,
                },
                tag: obj.tag.clone(),
            });
        }

        // Step 2: Classify constraints (keep, drop, or objectify).
        let base_var_kind = |id: BaseVarId| self.base_vars[id.index()].1;

        for (cid, expr, desc) in self.iter_constraints() {
            match classify_constraint(cid, expr, desc) {
                ConstraintAction::Keep => {
                    tent_constraints.push((expr, desc.clone()));
                }
                ConstraintAction::Drop => {}
                ConstraintAction::Objectify { weight, tag } => {
                    if weight.den == 0 || weight.is_negative() {
                        return Err(ObjectifyError::InvalidObjectiveWeight { constraint: cid });
                    }
                    if weight.is_zero() {
                        continue;
                    }

                    let emit_direct = |lin_ref: LinExprRef,
                                       arena: &IrArena,
                                       extra_bounds: &[Bounds],
                                       objectives: &mut Vec<ObjectiveTerm<O>>|
                     -> Result<(), ObjectifyError<E>> {
                        if lin_ref.terms.is_empty() && lin_ref.constant == 0 {
                            return Ok(());
                        }
                        checked_lin_expr_bounds_i128(lin_ref, arena, base_var_kind, extra_bounds)
                            .ok_or(ObjectifyError::ArithmeticOverflow { constraint: cid })?;
                        objectives.push(ObjectiveTerm {
                            weight,
                            expr: lin_ref,
                            tag: tag.clone(),
                        });
                        Ok(())
                    };

                    let mut emit_penalty_extra =
                        |def: ExtraDef,
                         half_idx: usize,
                         arena: &mut IrArena,
                         extras: &mut Vec<(E, ExtraDef, Bounds)>,
                         extra_bounds: &mut Vec<Bounds>,
                         objectives: &mut Vec<ObjectiveTerm<O>>|
                         -> Result<(), ObjectifyError<E>> {
                            let name = make_penalty_extra(cid, half_idx);
                            if self.extra_index.contains_key(&name)
                                || !new_extra_names.insert(name.clone())
                            {
                                return Err(ObjectifyError::DuplicateExtra(name));
                            }
                            let bounds =
                                propagate_extra_bounds(def, arena, base_var_kind, extra_bounds)
                                    .map_err(|_| ObjectifyError::BoundOverflow {
                                        extra: name.clone(),
                                    })?;
                            let extra_id = ExtraId::new(
                                u32::try_from(extras.len())
                                    .expect("IR extra count exceeds u32::MAX"),
                            );
                            extras.push((name, def, bounds));
                            extra_bounds.push(bounds);

                            let z_terms = arena.push_lin_terms([(NodeId::Extra(extra_id), 1)]);
                            objectives.push(ObjectiveTerm {
                                weight,
                                expr: LinExprRef {
                                    terms: z_terms,
                                    constant: 0,
                                },
                                tag: tag.clone(),
                            });
                            Ok(())
                        };

                    match expr {
                        ConstraintExpr::Infeasible => {
                            emit_direct(
                                LinExprRef::constant(1),
                                &tent_arena,
                                &tent_extra_bounds,
                                &mut tent_objectives,
                            )?;
                        }
                        ConstraintExpr::Linear(LinPred { expr, op, rhs }) => {
                            let (lo, hi) = self
                                .checked_lin_expr_bounds(expr)
                                .ok_or(ObjectifyError::ArithmeticOverflow { constraint: cid })?;
                            let rhs_i = i128::from(rhs);

                            match op {
                                CmpOp::Leq => {
                                    if hi <= rhs_i {
                                        // Always satisfied.
                                    } else if lo >= rhs_i {
                                        let diff = build_expr_minus_const(
                                            self,
                                            expr,
                                            rhs_i,
                                            cid,
                                            &mut tent_arena,
                                        )?;
                                        emit_direct(
                                            diff,
                                            &tent_arena,
                                            &tent_extra_bounds,
                                            &mut tent_objectives,
                                        )?;
                                    } else {
                                        let diff = build_expr_minus_const(
                                            self,
                                            expr,
                                            rhs_i,
                                            cid,
                                            &mut tent_arena,
                                        )?;
                                        emit_penalty_extra(
                                            ExtraDef::MaxZero(diff),
                                            0,
                                            &mut tent_arena,
                                            &mut tent_extras,
                                            &mut tent_extra_bounds,
                                            &mut tent_objectives,
                                        )?;
                                    }
                                }
                                CmpOp::Geq => {
                                    if lo >= rhs_i {
                                        // Always satisfied.
                                    } else if hi <= rhs_i {
                                        let diff = build_const_minus_expr(
                                            self,
                                            rhs_i,
                                            expr,
                                            cid,
                                            &mut tent_arena,
                                        )?;
                                        emit_direct(
                                            diff,
                                            &tent_arena,
                                            &tent_extra_bounds,
                                            &mut tent_objectives,
                                        )?;
                                    } else {
                                        let diff = build_const_minus_expr(
                                            self,
                                            rhs_i,
                                            expr,
                                            cid,
                                            &mut tent_arena,
                                        )?;
                                        emit_penalty_extra(
                                            ExtraDef::MaxZero(diff),
                                            0,
                                            &mut tent_arena,
                                            &mut tent_extras,
                                            &mut tent_extra_bounds,
                                            &mut tent_objectives,
                                        )?;
                                    }
                                }
                                CmpOp::Eq => {
                                    if lo == rhs_i && hi == rhs_i {
                                        // Always satisfied.
                                    } else if lo >= rhs_i {
                                        let diff = build_expr_minus_const(
                                            self,
                                            expr,
                                            rhs_i,
                                            cid,
                                            &mut tent_arena,
                                        )?;
                                        emit_direct(
                                            diff,
                                            &tent_arena,
                                            &tent_extra_bounds,
                                            &mut tent_objectives,
                                        )?;
                                    } else if hi <= rhs_i {
                                        let diff = build_const_minus_expr(
                                            self,
                                            rhs_i,
                                            expr,
                                            cid,
                                            &mut tent_arena,
                                        )?;
                                        emit_direct(
                                            diff,
                                            &tent_arena,
                                            &tent_extra_bounds,
                                            &mut tent_objectives,
                                        )?;
                                    } else {
                                        let diff = build_expr_minus_const(
                                            self,
                                            expr,
                                            rhs_i,
                                            cid,
                                            &mut tent_arena,
                                        )?;
                                        emit_penalty_extra(
                                            ExtraDef::Abs(diff),
                                            0,
                                            &mut tent_arena,
                                            &mut tent_extras,
                                            &mut tent_extra_bounds,
                                            &mut tent_objectives,
                                        )?;
                                    }
                                }
                            }
                        }
                        ConstraintExpr::Implies {
                            cond,
                            target: LinPred { expr, op, rhs },
                        } => {
                            let (lo, hi) = self
                                .checked_lin_expr_bounds(expr)
                                .ok_or(ObjectifyError::ArithmeticOverflow { constraint: cid })?;
                            let rhs_i = i128::from(rhs);

                            match op {
                                CmpOp::Leq => {
                                    if hi <= rhs_i {
                                        // Always satisfied.
                                    } else if lo > rhs_i {
                                        let cond_expr =
                                            build_bool_lit_expr(cond, cid, &mut tent_arena)?;
                                        emit_direct(
                                            cond_expr,
                                            &tent_arena,
                                            &tent_extra_bounds,
                                            &mut tent_objectives,
                                        )?;
                                    } else {
                                        let half = build_implies_leq_half(
                                            self,
                                            cond,
                                            expr,
                                            hi,
                                            rhs_i,
                                            cid,
                                            &mut tent_arena,
                                        )?;
                                        emit_penalty_extra(
                                            ExtraDef::MaxZero(half),
                                            0,
                                            &mut tent_arena,
                                            &mut tent_extras,
                                            &mut tent_extra_bounds,
                                            &mut tent_objectives,
                                        )?;
                                    }
                                }
                                CmpOp::Geq => {
                                    if lo >= rhs_i {
                                        // Always satisfied.
                                    } else if hi < rhs_i {
                                        let cond_expr =
                                            build_bool_lit_expr(cond, cid, &mut tent_arena)?;
                                        emit_direct(
                                            cond_expr,
                                            &tent_arena,
                                            &tent_extra_bounds,
                                            &mut tent_objectives,
                                        )?;
                                    } else {
                                        let half = build_implies_geq_half(
                                            self,
                                            cond,
                                            expr,
                                            lo,
                                            rhs_i,
                                            cid,
                                            &mut tent_arena,
                                        )?;
                                        emit_penalty_extra(
                                            ExtraDef::MaxZero(half),
                                            0,
                                            &mut tent_arena,
                                            &mut tent_extras,
                                            &mut tent_extra_bounds,
                                            &mut tent_objectives,
                                        )?;
                                    }
                                }
                                CmpOp::Eq => {
                                    if lo == rhs_i && hi == rhs_i {
                                        // Always satisfied.
                                    } else if rhs_i < lo || rhs_i > hi {
                                        let cond_expr =
                                            build_bool_lit_expr(cond, cid, &mut tent_arena)?;
                                        emit_direct(
                                            cond_expr,
                                            &tent_arena,
                                            &tent_extra_bounds,
                                            &mut tent_objectives,
                                        )?;
                                    } else {
                                        if hi > rhs_i {
                                            let leq_half = build_implies_leq_half(
                                                self,
                                                cond,
                                                expr,
                                                hi,
                                                rhs_i,
                                                cid,
                                                &mut tent_arena,
                                            )?;
                                            emit_penalty_extra(
                                                ExtraDef::MaxZero(leq_half),
                                                0,
                                                &mut tent_arena,
                                                &mut tent_extras,
                                                &mut tent_extra_bounds,
                                                &mut tent_objectives,
                                            )?;
                                        }
                                        if lo < rhs_i {
                                            let geq_half = build_implies_geq_half(
                                                self,
                                                cond,
                                                expr,
                                                lo,
                                                rhs_i,
                                                cid,
                                                &mut tent_arena,
                                            )?;
                                            emit_penalty_extra(
                                                ExtraDef::MaxZero(geq_half),
                                                1,
                                                &mut tent_arena,
                                                &mut tent_extras,
                                                &mut tent_extra_bounds,
                                                &mut tent_objectives,
                                            )?;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Step 3: Prune dead extras and compact arena.
        compact_live_extras(
            self.base_vars.clone(),
            self.base_var_index.clone(),
            tent_extras,
            tent_constraints,
            tent_objectives,
            &tent_arena,
        )
        .map_err(|()| ObjectifyError::ArithmeticOverflow {
            constraint: ConstraintId::new(0),
        })
    }
}

// ---------------------------------------------------------------------------
// Checked i128 linear expression builders for objectification
// ---------------------------------------------------------------------------

fn build_lin_expr_from_i128<E: UsableData>(
    mut raw_terms: Vec<(NodeId, i128)>,
    constant: i128,
    cid: ConstraintId,
    arena: &mut IrArena,
) -> Result<LinExprRef, ObjectifyError<E>> {
    let constant_i64 = i64::try_from(constant)
        .map_err(|_| ObjectifyError::ArithmeticOverflow { constraint: cid })?;
    if raw_terms.is_empty() {
        return Ok(LinExprRef::constant(constant_i64));
    }

    raw_terms.sort_unstable_by_key(|&(node, _)| node);

    let mut coalesced: Vec<(NodeId, i64)> = Vec::with_capacity(raw_terms.len());
    let mut i = 0;
    let n = raw_terms.len();
    while i < n {
        let node = raw_terms[i].0;
        let mut acc: i128 = raw_terms[i].1;
        i += 1;
        while i < n && raw_terms[i].0 == node {
            acc = acc
                .checked_add(raw_terms[i].1)
                .ok_or(ObjectifyError::ArithmeticOverflow { constraint: cid })?;
            i += 1;
        }
        if acc != 0 {
            let c64 = i64::try_from(acc)
                .map_err(|_| ObjectifyError::ArithmeticOverflow { constraint: cid })?;
            coalesced.push((node, c64));
        }
    }

    let terms = arena.push_lin_terms(coalesced);
    Ok(LinExprRef {
        terms,
        constant: constant_i64,
    })
}

fn push_bool_lit_scaled<E: UsableData>(
    lit: BoolLit,
    scale: i128,
    cid: ConstraintId,
    raw_terms: &mut Vec<(NodeId, i128)>,
    constant: &mut i128,
) -> Result<(), ObjectifyError<E>> {
    match lit {
        BoolLit::Pos(node) => {
            raw_terms.push((node, scale));
            Ok(())
        }
        BoolLit::Neg(node) => {
            *constant = constant
                .checked_add(scale)
                .ok_or(ObjectifyError::ArithmeticOverflow { constraint: cid })?;
            let neg = scale
                .checked_neg()
                .ok_or(ObjectifyError::ArithmeticOverflow { constraint: cid })?;
            raw_terms.push((node, neg));
            Ok(())
        }
    }
}

/// Build `1 * cond` (either `node` or `1 - node`).
fn build_bool_lit_expr<E: UsableData>(
    cond: BoolLit,
    cid: ConstraintId,
    arena: &mut IrArena,
) -> Result<LinExprRef, ObjectifyError<E>> {
    let mut raw_terms = Vec::with_capacity(1);
    let mut constant = 0i128;
    push_bool_lit_scaled(cond, 1, cid, &mut raw_terms, &mut constant)?;
    build_lin_expr_from_i128(raw_terms, constant, cid, arena)
}

/// Build `expr - rhs`.
fn build_expr_minus_const<B: Hash + Eq, E: UsableData, C, O>(
    model: &IrModel<B, E, C, O>,
    expr: LinExprRef,
    rhs: i128,
    cid: ConstraintId,
    arena: &mut IrArena,
) -> Result<LinExprRef, ObjectifyError<E>> {
    let src = model.lin_terms(expr.terms);
    let raw_terms: Vec<(NodeId, i128)> = src.iter().map(|&(n, c)| (n, i128::from(c))).collect();
    let constant = i128::from(expr.constant)
        .checked_sub(rhs)
        .ok_or(ObjectifyError::ArithmeticOverflow { constraint: cid })?;
    build_lin_expr_from_i128(raw_terms, constant, cid, arena)
}

/// Build `rhs - expr`.
fn build_const_minus_expr<B: Hash + Eq, E: UsableData, C, O>(
    model: &IrModel<B, E, C, O>,
    rhs: i128,
    expr: LinExprRef,
    cid: ConstraintId,
    arena: &mut IrArena,
) -> Result<LinExprRef, ObjectifyError<E>> {
    let src = model.lin_terms(expr.terms);
    let raw_terms: Vec<(NodeId, i128)> = src.iter().map(|&(n, c)| (n, -i128::from(c))).collect();
    let constant = rhs
        .checked_sub(i128::from(expr.constant))
        .ok_or(ObjectifyError::ArithmeticOverflow { constraint: cid })?;
    build_lin_expr_from_i128(raw_terms, constant, cid, arena)
}

/// Build `expr + (hi - rhs) * cond - hi`.
fn build_implies_leq_half<B: Hash + Eq, E: UsableData, C, O>(
    model: &IrModel<B, E, C, O>,
    cond: BoolLit,
    expr: LinExprRef,
    hi: i128,
    rhs: i128,
    cid: ConstraintId,
    arena: &mut IrArena,
) -> Result<LinExprRef, ObjectifyError<E>> {
    let m = hi
        .checked_sub(rhs)
        .ok_or(ObjectifyError::ArithmeticOverflow { constraint: cid })?;
    let src = model.lin_terms(expr.terms);
    let mut raw_terms: Vec<(NodeId, i128)> = Vec::with_capacity(src.len() + 1);
    for &(n, c) in src {
        raw_terms.push((n, i128::from(c)));
    }
    let mut constant = i128::from(expr.constant)
        .checked_sub(hi)
        .ok_or(ObjectifyError::ArithmeticOverflow { constraint: cid })?;
    push_bool_lit_scaled(cond, m, cid, &mut raw_terms, &mut constant)?;
    build_lin_expr_from_i128(raw_terms, constant, cid, arena)
}

/// Build `lo + (rhs - lo) * cond - expr`.
fn build_implies_geq_half<B: Hash + Eq, E: UsableData, C, O>(
    model: &IrModel<B, E, C, O>,
    cond: BoolLit,
    expr: LinExprRef,
    lo: i128,
    rhs: i128,
    cid: ConstraintId,
    arena: &mut IrArena,
) -> Result<LinExprRef, ObjectifyError<E>> {
    let m = rhs
        .checked_sub(lo)
        .ok_or(ObjectifyError::ArithmeticOverflow { constraint: cid })?;
    let src = model.lin_terms(expr.terms);
    let mut raw_terms: Vec<(NodeId, i128)> = Vec::with_capacity(src.len() + 1);
    for &(n, c) in src {
        raw_terms.push((n, -i128::from(c)));
    }
    let mut constant = lo
        .checked_sub(i128::from(expr.constant))
        .ok_or(ObjectifyError::ArithmeticOverflow { constraint: cid })?;
    push_bool_lit_scaled(cond, m, cid, &mut raw_terms, &mut constant)?;
    build_lin_expr_from_i128(raw_terms, constant, cid, arena)
}
