//! Constant propagation and specialization of [`IrModel`] under partial base-variable
//! assignments (`specialize` / `specialize_by_name`).

use std::collections::HashMap;

use collomatique_ilp::UsableData;

use crate::arena::IrArena;
use crate::builder::{remap_bool_lit, remap_extra_def, remap_lin_expr, remap_lin_pred};
use crate::errors::SpecializeError;
use crate::model::IrModel;
use crate::types::{
    BaseVarId, BoolLit, Bounds, CmpOp, ConstraintExpr, ExtraDef, ExtraId, LinExprRef, LinPred,
    NodeId, ObjectiveTerm, VarKind,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeSubst {
    Const(i64),
    Alias(NodeId),
    /// Represents `1 - node` for a boolean-range node.
    NegAlias(NodeId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoolLitSubst {
    Const(bool),
    Lit(BoolLit),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct RawLinExpr {
    /// Sorted by `NodeId`, coalesced, non-zero coefficients.
    terms: Vec<(NodeId, i64)>,
    constant: i128,
}

enum PredSimpl {
    AlwaysTrue,
    AlwaysFalse,
    Pred(LinPred),
}

impl<B, E, C, O> IrModel<B, E, C, O>
where
    B: UsableData,
    E: UsableData,
    C: UsableData,
    O: Clone,
{
    /// Specialize this model by pinning a set of base variables (by [`BaseVarId`]) to
    /// fixed integer values.
    ///
    /// Pinned base variables are removed, remaining base variables are compacted in
    /// their original relative order, constants are propagated through the DAG,
    /// constraints and objectives are simplified, and unreachable extras are pruned.
    pub fn specialize(
        &self,
        pins: &[(BaseVarId, i64)],
    ) -> Result<IrModel<B, E, C, O>, SpecializeError<B>> {
        self.specialize_filtered(pins, |_| true)
    }

    /// Specialize this model by pinning a set of base variables and retaining only
    /// constraints for which `keep_constraint(desc)` returns `true`.
    ///
    /// Constraints rejected by `keep_constraint` are skipped before simplification,
    /// so a dropped constraint whose pinned assignment violates it never produces an
    /// `Infeasible` row and never keeps otherwise-dead extras alive.
    pub fn specialize_filtered(
        &self,
        pins: &[(BaseVarId, i64)],
        mut keep_constraint: impl FnMut(&C) -> bool,
    ) -> Result<IrModel<B, E, C, O>, SpecializeError<B>> {
        // -------------------------------------------------------------------
        // Step 0: Validate pins and compact remaining base variables
        // -------------------------------------------------------------------
        let mut pinned_values: Vec<Option<i64>> = vec![None; self.base_vars.len()];
        for &(id, value) in pins {
            if id.index() >= self.base_vars.len() {
                return Err(SpecializeError::InvalidBaseVarId(id));
            }
            let (ref name, kind) = self.base_vars[id.index()];
            let bounds = kind.bounds();
            if !bounds.contains(value) {
                return Err(SpecializeError::ValueOutOfBounds {
                    var: name.clone(),
                    value,
                    bounds,
                });
            }
            match pinned_values[id.index()] {
                None => pinned_values[id.index()] = Some(value),
                Some(first) if first == value => {}
                Some(first) => {
                    return Err(SpecializeError::ConflictingPin {
                        var: name.clone(),
                        first,
                        second: value,
                    });
                }
            }
        }

        let mut new_base_vars: Vec<(B, VarKind)> = Vec::with_capacity(self.base_vars.len());
        let mut new_base_var_index: HashMap<B, BaseVarId> =
            HashMap::with_capacity(self.base_vars.len());
        let mut base_subst: Vec<NodeSubst> = Vec::with_capacity(self.base_vars.len());

        for (idx, (name, kind)) in self.base_vars.iter().enumerate() {
            if let Some(val) = pinned_values[idx] {
                base_subst.push(NodeSubst::Const(val));
            } else {
                let new_id = BaseVarId::new(new_base_vars.len() as u32);
                new_base_vars.push((name.clone(), *kind));
                new_base_var_index.insert(name.clone(), new_id);
                base_subst.push(NodeSubst::Alias(NodeId::Base(new_id)));
            }
        }

        // -------------------------------------------------------------------
        // Pass 1: Topological propagation across extras
        // -------------------------------------------------------------------
        let mut tent_arena = IrArena::default();
        let mut tent_extras: Vec<(E, ExtraDef, Bounds)> = Vec::with_capacity(self.extra_defs.len());
        let mut extra_subst: Vec<NodeSubst> = Vec::with_capacity(self.extra_defs.len());

        for (old_idx, &old_def) in self.extra_defs.iter().enumerate() {
            let subst = simplify_extra_def(
                old_def,
                &self.extra_names[old_idx],
                &self.arena,
                &base_subst,
                &extra_subst,
                &new_base_vars,
                &mut tent_extras,
                &mut tent_arena,
            )?;
            extra_subst.push(subst);
        }

        // -------------------------------------------------------------------
        // Pass 2: Simplify constraints and objectives
        // -------------------------------------------------------------------
        let mut tent_constraints: Vec<(ConstraintExpr, C)> =
            Vec::with_capacity(self.constraints.len());
        for (expr, desc) in &self.constraints {
            if !keep_constraint(desc) {
                continue;
            }
            match *expr {
                ConstraintExpr::Infeasible => {
                    tent_constraints.push((ConstraintExpr::Infeasible, desc.clone()));
                }
                ConstraintExpr::Linear(pred) => {
                    match simplify_lin_pred(
                        pred,
                        &self.arena,
                        &base_subst,
                        &extra_subst,
                        &new_base_vars,
                        &tent_extras,
                        &mut tent_arena,
                    )? {
                        PredSimpl::AlwaysTrue => {}
                        PredSimpl::AlwaysFalse => {
                            tent_constraints.push((ConstraintExpr::Infeasible, desc.clone()));
                        }
                        PredSimpl::Pred(p) => {
                            tent_constraints.push((ConstraintExpr::Linear(p), desc.clone()));
                        }
                    }
                }
                ConstraintExpr::Implies { cond, target } => {
                    match subst_bool_lit(
                        cond,
                        &base_subst,
                        &extra_subst,
                        &new_base_vars,
                        &tent_extras,
                    ) {
                        BoolLitSubst::Const(false) => {
                            // false => target is trivially satisfied
                        }
                        BoolLitSubst::Const(true) => {
                            match simplify_lin_pred(
                                target,
                                &self.arena,
                                &base_subst,
                                &extra_subst,
                                &new_base_vars,
                                &tent_extras,
                                &mut tent_arena,
                            )? {
                                PredSimpl::AlwaysTrue => {}
                                PredSimpl::AlwaysFalse => {
                                    tent_constraints
                                        .push((ConstraintExpr::Infeasible, desc.clone()));
                                }
                                PredSimpl::Pred(p) => {
                                    tent_constraints
                                        .push((ConstraintExpr::Linear(p), desc.clone()));
                                }
                            }
                        }
                        BoolLitSubst::Lit(new_cond) => {
                            match simplify_lin_pred(
                                target,
                                &self.arena,
                                &base_subst,
                                &extra_subst,
                                &new_base_vars,
                                &tent_extras,
                                &mut tent_arena,
                            )? {
                                PredSimpl::AlwaysTrue => {}
                                PredSimpl::AlwaysFalse => {
                                    // new_cond => false  <=>  new_cond == 0
                                    let (node, rhs) = match new_cond {
                                        BoolLit::Pos(n) => (n, 0),
                                        BoolLit::Neg(n) => (n, 1),
                                    };
                                    let terms = tent_arena.push_lin_terms([(node, 1)]);
                                    let pred = LinPred::eq(LinExprRef { terms, constant: 0 }, rhs);
                                    tent_constraints
                                        .push((ConstraintExpr::Linear(pred), desc.clone()));
                                }
                                PredSimpl::Pred(p) => {
                                    tent_constraints.push((
                                        ConstraintExpr::Implies {
                                            cond: new_cond,
                                            target: p,
                                        },
                                        desc.clone(),
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }

        let mut tent_objectives: Vec<ObjectiveTerm<O>> = Vec::with_capacity(self.objectives.len());
        for obj in &self.objectives {
            if obj.weight.is_zero() {
                continue;
            }
            let raw = subst_lin_expr(obj.expr, &self.arena, &base_subst, &extra_subst)?;
            let constant =
                i64::try_from(raw.constant).map_err(|_| SpecializeError::ArithmeticOverflow)?;
            if raw.terms.is_empty() && constant == 0 {
                continue;
            }
            // Ensure the emitted objective expression's i128 interval bounds do not overflow.
            raw_expr_bounds_i128(&raw, &new_base_vars, &tent_extras)?;
            let terms = tent_arena.push_lin_terms(raw.terms);
            tent_objectives.push(ObjectiveTerm {
                weight: obj.weight,
                expr: LinExprRef { terms, constant },
                tag: obj.tag.clone(),
            });
        }

        // -------------------------------------------------------------------
        // Pass 3: Reverse topological liveness marking & compaction
        // -------------------------------------------------------------------
        let mut live = vec![false; tent_extras.len()];

        for (expr, _) in &tent_constraints {
            match *expr {
                ConstraintExpr::Linear(pred) => {
                    mark_lin_expr_live(&tent_arena, pred.expr, &mut live);
                }
                ConstraintExpr::Implies { cond, target } => {
                    if let NodeId::Extra(e) = cond.node() {
                        live[e.index()] = true;
                    }
                    mark_lin_expr_live(&tent_arena, target.expr, &mut live);
                }
                ConstraintExpr::Infeasible => {}
            }
        }
        for obj in &tent_objectives {
            mark_lin_expr_live(&tent_arena, obj.expr, &mut live);
        }

        for idx in (0..tent_extras.len()).rev() {
            if !live[idx] {
                continue;
            }
            mark_extra_def_live(&tent_arena, tent_extras[idx].1, &mut live);
        }

        let mut final_remap: Vec<Option<ExtraId>> = vec![None; tent_extras.len()];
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

        for (idx, (name, def, bounds)) in tent_extras.into_iter().enumerate() {
            if let Some(new_id) = final_remap[idx] {
                let mapped_def = remap_extra_def(def, &tent_arena, &mut final_arena, &final_remap);
                final_extra_index.insert(name.clone(), new_id);
                final_extra_names.push(name);
                final_extra_defs.push(mapped_def);
                final_extra_bounds.push(bounds);
            }
        }

        let final_constraints: Vec<(ConstraintExpr, C)> = tent_constraints
            .into_iter()
            .map(|(expr, desc)| {
                let mapped = match expr {
                    ConstraintExpr::Linear(pred) => ConstraintExpr::Linear(remap_lin_pred(
                        pred,
                        &tent_arena,
                        &mut final_arena,
                        &final_remap,
                    )),
                    ConstraintExpr::Implies { cond, target } => ConstraintExpr::Implies {
                        cond: remap_bool_lit(cond, &final_remap),
                        target: remap_lin_pred(target, &tent_arena, &mut final_arena, &final_remap),
                    },
                    ConstraintExpr::Infeasible => ConstraintExpr::Infeasible,
                };
                (mapped, desc)
            })
            .collect();

        let final_objectives: Vec<ObjectiveTerm<O>> = tent_objectives
            .into_iter()
            .map(|obj| ObjectiveTerm {
                weight: obj.weight,
                expr: remap_lin_expr(obj.expr, &tent_arena, &mut final_arena, &final_remap),
                tag: obj.tag,
            })
            .collect();

        if final_arena.has_overflow {
            return Err(SpecializeError::ArithmeticOverflow);
        }

        Ok(IrModel {
            base_vars: new_base_vars,
            base_var_index: new_base_var_index,
            extra_names: final_extra_names,
            extra_index: final_extra_index,
            extra_defs: final_extra_defs,
            extra_bounds: final_extra_bounds,
            constraints: final_constraints,
            objectives: final_objectives,
            arena: final_arena,
        })
    }

    /// Specialize this model by pinning base variables identified by name.
    pub fn specialize_by_name(
        &self,
        pins: &HashMap<B, i64>,
    ) -> Result<IrModel<B, E, C, O>, SpecializeError<B>> {
        let mut id_pins = Vec::with_capacity(pins.len());
        for (name, &value) in pins {
            let id = self
                .base_var_index
                .get(name)
                .copied()
                .ok_or_else(|| SpecializeError::UnknownBaseVar(name.clone()))?;
            id_pins.push((id, value));
        }
        self.specialize(&id_pins)
    }
}

// ---------------------------------------------------------------------------
// Substitution & simplification helpers
// ---------------------------------------------------------------------------

#[inline]
fn lookup_subst(node: NodeId, base_subst: &[NodeSubst], extra_subst: &[NodeSubst]) -> NodeSubst {
    match node {
        NodeId::Base(id) => base_subst[id.index()],
        NodeId::Extra(id) => extra_subst[id.index()],
    }
}

#[inline]
fn new_node_bounds<B, E>(
    node: NodeId,
    new_base_vars: &[(B, VarKind)],
    tent_extras: &[(E, ExtraDef, Bounds)],
) -> Bounds {
    match node {
        NodeId::Base(id) => new_base_vars[id.index()].1.bounds(),
        NodeId::Extra(id) => tent_extras[id.index()].2,
    }
}

#[inline]
fn lit_to_subst(lit: BoolLit) -> NodeSubst {
    match lit {
        BoolLit::Pos(n) => NodeSubst::Alias(n),
        BoolLit::Neg(n) => NodeSubst::NegAlias(n),
    }
}

fn subst_bool_lit<B, E>(
    lit: BoolLit,
    base_subst: &[NodeSubst],
    extra_subst: &[NodeSubst],
    new_base_vars: &[(B, VarKind)],
    tent_extras: &[(E, ExtraDef, Bounds)],
) -> BoolLitSubst {
    let apply_fixed = |node: NodeId, negated: bool| -> BoolLitSubst {
        if let Some(v) = new_node_bounds(node, new_base_vars, tent_extras).is_fixed() {
            let b = v != 0;
            BoolLitSubst::Const(if negated { !b } else { b })
        } else if negated {
            BoolLitSubst::Lit(BoolLit::Neg(node))
        } else {
            BoolLitSubst::Lit(BoolLit::Pos(node))
        }
    };

    match lookup_subst(lit.node(), base_subst, extra_subst) {
        NodeSubst::Const(v) => {
            let b = v != 0;
            BoolLitSubst::Const(if lit.is_negated() { !b } else { b })
        }
        NodeSubst::Alias(new_node) => apply_fixed(new_node, lit.is_negated()),
        NodeSubst::NegAlias(new_node) => apply_fixed(new_node, !lit.is_negated()),
    }
}

fn subst_lin_expr<B: UsableData>(
    expr: LinExprRef,
    old_arena: &IrArena,
    base_subst: &[NodeSubst],
    extra_subst: &[NodeSubst],
) -> Result<RawLinExpr, SpecializeError<B>> {
    let mut const_acc: i128 = expr.constant as i128;
    let old_terms = old_arena.lin_terms(expr.terms);
    let mut raw_terms: Vec<(NodeId, i128)> = Vec::with_capacity(old_terms.len());

    for &(old_node, coeff) in old_terms {
        let c = coeff as i128;
        match lookup_subst(old_node, base_subst, extra_subst) {
            NodeSubst::Const(v) => {
                let prod = c
                    .checked_mul(v as i128)
                    .ok_or(SpecializeError::ArithmeticOverflow)?;
                const_acc = const_acc
                    .checked_add(prod)
                    .ok_or(SpecializeError::ArithmeticOverflow)?;
            }
            NodeSubst::Alias(new_node) => {
                raw_terms.push((new_node, c));
            }
            NodeSubst::NegAlias(new_node) => {
                // coeff * (1 - new_node) = coeff + (-coeff) * new_node
                const_acc = const_acc
                    .checked_add(c)
                    .ok_or(SpecializeError::ArithmeticOverflow)?;
                raw_terms.push((new_node, -c));
            }
        }
    }

    raw_terms.sort_unstable_by_key(|(node, _)| *node);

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
                .ok_or(SpecializeError::ArithmeticOverflow)?;
            i += 1;
        }
        if acc != 0 {
            let c64 = i64::try_from(acc).map_err(|_| SpecializeError::ArithmeticOverflow)?;
            coalesced.push((node, c64));
        }
    }

    Ok(RawLinExpr {
        terms: coalesced,
        constant: const_acc,
    })
}

fn raw_terms_bounds_i128<B: UsableData, E>(
    terms: &[(NodeId, i64)],
    new_base_vars: &[(B, VarKind)],
    tent_extras: &[(E, ExtraDef, Bounds)],
) -> Result<(i128, i128), SpecializeError<B>> {
    let mut min: i128 = 0;
    let mut max: i128 = 0;
    for &(node, coeff) in terms {
        let b = new_node_bounds(node, new_base_vars, tent_extras);
        let c = coeff as i128;
        let lo = b.min as i128;
        let hi = b.max as i128;
        if c >= 0 {
            let p_lo = c
                .checked_mul(lo)
                .ok_or(SpecializeError::ArithmeticOverflow)?;
            let p_hi = c
                .checked_mul(hi)
                .ok_or(SpecializeError::ArithmeticOverflow)?;
            min = min
                .checked_add(p_lo)
                .ok_or(SpecializeError::ArithmeticOverflow)?;
            max = max
                .checked_add(p_hi)
                .ok_or(SpecializeError::ArithmeticOverflow)?;
        } else {
            let p_lo = c
                .checked_mul(hi)
                .ok_or(SpecializeError::ArithmeticOverflow)?;
            let p_hi = c
                .checked_mul(lo)
                .ok_or(SpecializeError::ArithmeticOverflow)?;
            min = min
                .checked_add(p_lo)
                .ok_or(SpecializeError::ArithmeticOverflow)?;
            max = max
                .checked_add(p_hi)
                .ok_or(SpecializeError::ArithmeticOverflow)?;
        }
    }
    Ok((min, max))
}

fn raw_expr_bounds_i128<B: UsableData, E>(
    raw: &RawLinExpr,
    new_base_vars: &[(B, VarKind)],
    tent_extras: &[(E, ExtraDef, Bounds)],
) -> Result<(i128, i128), SpecializeError<B>> {
    let (t_min, t_max) = raw_terms_bounds_i128(&raw.terms, new_base_vars, tent_extras)?;
    let lo = t_min
        .checked_add(raw.constant)
        .ok_or(SpecializeError::ArithmeticOverflow)?;
    let hi = t_max
        .checked_add(raw.constant)
        .ok_or(SpecializeError::ArithmeticOverflow)?;
    Ok((lo, hi))
}

#[inline]
fn eval_cmp(lhs: i128, op: CmpOp, rhs: i128) -> bool {
    match op {
        CmpOp::Leq => lhs <= rhs,
        CmpOp::Geq => lhs >= rhs,
        CmpOp::Eq => lhs == rhs,
    }
}

/// Represent `sum_terms op effective_rhs` as `sum_terms + constant op rhs` with `i64`
/// `constant` and `rhs`, preferring `constant = 0` whenever `effective_rhs` fits in `i64`.
fn normalize_pred_rhs<B: UsableData>(
    effective_rhs: i128,
) -> Result<(i64, i64), SpecializeError<B>> {
    if let Ok(r) = i64::try_from(effective_rhs) {
        return Ok((0, r));
    }
    if effective_rhs > i64::MAX as i128 {
        let r = i64::MAX;
        let c = i64::try_from((r as i128) - effective_rhs)
            .map_err(|_| SpecializeError::ArithmeticOverflow)?;
        Ok((c, r))
    } else {
        let r = i64::MIN;
        let c = i64::try_from((r as i128) - effective_rhs)
            .map_err(|_| SpecializeError::ArithmeticOverflow)?;
        Ok((c, r))
    }
}

fn try_single_node_subst<B, E>(
    raw: &RawLinExpr,
    new_base_vars: &[(B, VarKind)],
    tent_extras: &[(E, ExtraDef, Bounds)],
) -> Option<NodeSubst> {
    if raw.terms.len() != 1 {
        return None;
    }
    let (node, coeff) = raw.terms[0];
    if raw.constant == 0 && coeff == 1 {
        return Some(NodeSubst::Alias(node));
    }
    if raw.constant == 1
        && coeff == -1
        && new_node_bounds(node, new_base_vars, tent_extras).is_bool_range()
    {
        return Some(NodeSubst::NegAlias(node));
    }
    None
}

fn try_negated_single_node_subst<B, E>(
    raw: &RawLinExpr,
    new_base_vars: &[(B, VarKind)],
    tent_extras: &[(E, ExtraDef, Bounds)],
) -> Option<NodeSubst> {
    // Check if `-raw` equals `node` or `1 - node` (for a boolean node).
    if raw.terms.len() != 1 {
        return None;
    }
    let (node, coeff) = raw.terms[0];
    if raw.constant == 0 && coeff == -1 {
        return Some(NodeSubst::Alias(node));
    }
    if raw.constant == -1
        && coeff == 1
        && new_node_bounds(node, new_base_vars, tent_extras).is_bool_range()
    {
        return Some(NodeSubst::NegAlias(node));
    }
    None
}

fn materialize_raw_expr<B: UsableData>(
    raw: RawLinExpr,
    tent_arena: &mut IrArena,
) -> Result<LinExprRef, SpecializeError<B>> {
    let constant = i64::try_from(raw.constant).map_err(|_| SpecializeError::ArithmeticOverflow)?;
    let terms = tent_arena.push_lin_terms(raw.terms);
    Ok(LinExprRef { terms, constant })
}

fn emit_extra<E: Clone>(
    name: &E,
    def: ExtraDef,
    bounds: Bounds,
    tent_extras: &mut Vec<(E, ExtraDef, Bounds)>,
) -> NodeSubst {
    let id = ExtraId::new(tent_extras.len() as u32);
    tent_extras.push((name.clone(), def, bounds));
    NodeSubst::Alias(NodeId::Extra(id))
}

#[allow(clippy::too_many_arguments)]
fn simplify_extra_def<B: UsableData, E: UsableData>(
    old_def: ExtraDef,
    extra_name: &E,
    old_arena: &IrArena,
    base_subst: &[NodeSubst],
    extra_subst: &[NodeSubst],
    new_base_vars: &[(B, VarKind)],
    tent_extras: &mut Vec<(E, ExtraDef, Bounds)>,
    tent_arena: &mut IrArena,
) -> Result<NodeSubst, SpecializeError<B>> {
    match old_def {
        ExtraDef::BoolAnd(slice) => {
            let mut lits: Vec<BoolLit> = Vec::new();
            for &old_lit in old_arena.bool_lits(slice) {
                match subst_bool_lit(old_lit, base_subst, extra_subst, new_base_vars, tent_extras) {
                    BoolLitSubst::Const(false) => return Ok(NodeSubst::Const(0)),
                    BoolLitSubst::Const(true) => {}
                    BoolLitSubst::Lit(l) => lits.push(l),
                }
            }
            lits.sort_unstable_by_key(|l| (l.node(), l.is_negated()));
            lits.dedup();
            if lits.windows(2).any(|w| w[0].node() == w[1].node()) {
                return Ok(NodeSubst::Const(0));
            }
            match lits.len() {
                0 => Ok(NodeSubst::Const(1)),
                1 => Ok(lit_to_subst(lits[0])),
                _ => {
                    let s = tent_arena.push_bool_lits(lits);
                    Ok(emit_extra(
                        extra_name,
                        ExtraDef::BoolAnd(s),
                        Bounds::BOOL,
                        tent_extras,
                    ))
                }
            }
        }
        ExtraDef::BoolOr(slice) => {
            let mut lits: Vec<BoolLit> = Vec::new();
            for &old_lit in old_arena.bool_lits(slice) {
                match subst_bool_lit(old_lit, base_subst, extra_subst, new_base_vars, tent_extras) {
                    BoolLitSubst::Const(true) => return Ok(NodeSubst::Const(1)),
                    BoolLitSubst::Const(false) => {}
                    BoolLitSubst::Lit(l) => lits.push(l),
                }
            }
            lits.sort_unstable_by_key(|l| (l.node(), l.is_negated()));
            lits.dedup();
            if lits.windows(2).any(|w| w[0].node() == w[1].node()) {
                return Ok(NodeSubst::Const(1));
            }
            match lits.len() {
                0 => Ok(NodeSubst::Const(0)),
                1 => Ok(lit_to_subst(lits[0])),
                _ => {
                    let s = tent_arena.push_bool_lits(lits);
                    Ok(emit_extra(
                        extra_name,
                        ExtraDef::BoolOr(s),
                        Bounds::BOOL,
                        tent_extras,
                    ))
                }
            }
        }
        ExtraDef::BoolDot(slice) => {
            let mut unaries: Vec<BoolLit> = Vec::new();
            let mut pairs: Vec<(BoolLit, BoolLit)> = Vec::new();

            for &(old_a, old_b) in old_arena.bool_pairs(slice) {
                let sa = subst_bool_lit(old_a, base_subst, extra_subst, new_base_vars, tent_extras);
                let sb = subst_bool_lit(old_b, base_subst, extra_subst, new_base_vars, tent_extras);
                match (sa, sb) {
                    (BoolLitSubst::Const(false), _) | (_, BoolLitSubst::Const(false)) => {}
                    (BoolLitSubst::Const(true), BoolLitSubst::Const(true)) => {
                        return Ok(NodeSubst::Const(1));
                    }
                    (BoolLitSubst::Const(true), BoolLitSubst::Lit(l))
                    | (BoolLitSubst::Lit(l), BoolLitSubst::Const(true)) => {
                        unaries.push(l);
                    }
                    (BoolLitSubst::Lit(la), BoolLitSubst::Lit(lb)) => {
                        if la == lb {
                            unaries.push(la);
                        } else if la == lb.negated() {
                            // l AND !l == false
                        } else {
                            let pair = if la <= lb { (la, lb) } else { (lb, la) };
                            pairs.push(pair);
                        }
                    }
                }
            }

            unaries.sort_unstable_by_key(|l| (l.node(), l.is_negated()));
            unaries.dedup();
            if unaries.windows(2).any(|w| w[0].node() == w[1].node()) {
                return Ok(NodeSubst::Const(1));
            }

            pairs.sort_unstable();
            pairs.dedup();
            // Absorption: l OR (l AND x) == l
            if !unaries.is_empty() && !pairs.is_empty() {
                pairs.retain(|&(a, b)| {
                    unaries
                        .binary_search_by_key(&(a.node(), a.is_negated()), |l| {
                            (l.node(), l.is_negated())
                        })
                        .is_err()
                        && unaries
                            .binary_search_by_key(&(b.node(), b.is_negated()), |l| {
                                (l.node(), l.is_negated())
                            })
                            .is_err()
                });
            }

            match (unaries.len(), pairs.len()) {
                (0, 0) => Ok(NodeSubst::Const(0)),
                (1, 0) => Ok(lit_to_subst(unaries[0])),
                (_, 0) => {
                    let s = tent_arena.push_bool_lits(unaries);
                    Ok(emit_extra(
                        extra_name,
                        ExtraDef::BoolOr(s),
                        Bounds::BOOL,
                        tent_extras,
                    ))
                }
                (0, 1) => {
                    let (a, b) = pairs[0];
                    let mut lits = [a, b];
                    lits.sort_unstable_by_key(|l| (l.node(), l.is_negated()));
                    let s = tent_arena.push_bool_lits(lits);
                    Ok(emit_extra(
                        extra_name,
                        ExtraDef::BoolAnd(s),
                        Bounds::BOOL,
                        tent_extras,
                    ))
                }
                (0, _) => {
                    let s = tent_arena.push_bool_pairs(pairs);
                    Ok(emit_extra(
                        extra_name,
                        ExtraDef::BoolDot(s),
                        Bounds::BOOL,
                        tent_extras,
                    ))
                }
                (_, _) => {
                    let mut combined: Vec<(BoolLit, BoolLit)> =
                        Vec::with_capacity(unaries.len() + pairs.len());
                    combined.extend(unaries.into_iter().map(|l| (l, l)));
                    combined.extend(pairs);
                    combined.sort_unstable();
                    let s = tent_arena.push_bool_pairs(combined);
                    Ok(emit_extra(
                        extra_name,
                        ExtraDef::BoolDot(s),
                        Bounds::BOOL,
                        tent_extras,
                    ))
                }
            }
        }
        ExtraDef::Reify(pred) => {
            let raw = subst_lin_expr(pred.expr, old_arena, base_subst, extra_subst)?;
            let effective_rhs = (pred.rhs as i128)
                .checked_sub(raw.constant)
                .ok_or(SpecializeError::ArithmeticOverflow)?;
            let (t_min, t_max) = raw_terms_bounds_i128(&raw.terms, new_base_vars, tent_extras)?;

            let folded = match pred.op {
                CmpOp::Leq => {
                    if t_max <= effective_rhs {
                        Some(1)
                    } else if t_min > effective_rhs {
                        Some(0)
                    } else {
                        None
                    }
                }
                CmpOp::Geq => {
                    if t_min >= effective_rhs {
                        Some(1)
                    } else if t_max < effective_rhs {
                        Some(0)
                    } else {
                        None
                    }
                }
                CmpOp::Eq => {
                    if t_min == effective_rhs && t_max == effective_rhs {
                        Some(1)
                    } else if t_max < effective_rhs || t_min > effective_rhs {
                        Some(0)
                    } else {
                        None
                    }
                }
            };
            if let Some(v) = folded {
                return Ok(NodeSubst::Const(v));
            }

            // Single boolean-node fold: evaluate predicate at node = 0 and node = 1.
            if raw.terms.len() == 1 {
                let (node, coeff) = raw.terms[0];
                if new_node_bounds(node, new_base_vars, tent_extras).is_bool_range() {
                    let sat0 = eval_cmp(0, pred.op, effective_rhs);
                    let sat1 = eval_cmp(coeff as i128, pred.op, effective_rhs);
                    return Ok(match (sat0, sat1) {
                        (true, true) => NodeSubst::Const(1),
                        (false, false) => NodeSubst::Const(0),
                        (false, true) => NodeSubst::Alias(node),
                        (true, false) => NodeSubst::NegAlias(node),
                    });
                }
            }

            let (constant, rhs) = normalize_pred_rhs(effective_rhs)?;
            // Ensure the emitted Reify expression's i128 interval bounds fit after normalization.
            t_min
                .checked_add(constant as i128)
                .ok_or(SpecializeError::ArithmeticOverflow)?;
            t_max
                .checked_add(constant as i128)
                .ok_or(SpecializeError::ArithmeticOverflow)?;
            let terms = tent_arena.push_lin_terms(raw.terms);
            let new_pred = LinPred {
                expr: LinExprRef { terms, constant },
                op: pred.op,
                rhs,
            };
            Ok(emit_extra(
                extra_name,
                ExtraDef::Reify(new_pred),
                Bounds::BOOL,
                tent_extras,
            ))
        }
        ExtraDef::IntMin(slice) => simplify_int_aggregate(
            slice,
            true,
            extra_name,
            old_arena,
            base_subst,
            extra_subst,
            new_base_vars,
            tent_extras,
            tent_arena,
        ),
        ExtraDef::IntMax(slice) => simplify_int_aggregate(
            slice,
            false,
            extra_name,
            old_arena,
            base_subst,
            extra_subst,
            new_base_vars,
            tent_extras,
            tent_arena,
        ),
        ExtraDef::MaxZero(expr) => {
            let raw = subst_lin_expr(expr, old_arena, base_subst, extra_subst)?;
            let (lo, hi) = raw_expr_bounds_i128(&raw, new_base_vars, tent_extras)?;
            if hi <= 0 {
                return Ok(NodeSubst::Const(0));
            }
            if lo == hi {
                let v = i64::try_from(lo).map_err(|_| SpecializeError::ArithmeticOverflow)?;
                return Ok(NodeSubst::Const(v));
            }
            if lo >= 0
                && let Some(alias) = try_single_node_subst(&raw, new_base_vars, tent_extras)
            {
                return Ok(alias);
            }
            let min_b =
                i64::try_from(lo.max(0)).map_err(|_| SpecializeError::ArithmeticOverflow)?;
            let max_b = i64::try_from(hi).map_err(|_| SpecializeError::ArithmeticOverflow)?;
            let lin_ref = materialize_raw_expr(raw, tent_arena)?;
            Ok(emit_extra(
                extra_name,
                ExtraDef::MaxZero(lin_ref),
                Bounds {
                    min: min_b,
                    max: max_b,
                },
                tent_extras,
            ))
        }
        ExtraDef::Abs(expr) => {
            let raw = subst_lin_expr(expr, old_arena, base_subst, extra_subst)?;
            let (lo, hi) = raw_expr_bounds_i128(&raw, new_base_vars, tent_extras)?;
            if lo == hi {
                let abs_val = lo
                    .checked_abs()
                    .ok_or(SpecializeError::ArithmeticOverflow)?;
                let v = i64::try_from(abs_val).map_err(|_| SpecializeError::ArithmeticOverflow)?;
                return Ok(NodeSubst::Const(v));
            }
            if lo >= 0
                && let Some(alias) = try_single_node_subst(&raw, new_base_vars, tent_extras)
            {
                return Ok(alias);
            }
            if hi <= 0
                && let Some(alias) = try_negated_single_node_subst(&raw, new_base_vars, tent_extras)
            {
                return Ok(alias);
            }
            let abs_lo = if lo >= 0 {
                lo
            } else if hi <= 0 {
                hi.checked_neg()
                    .ok_or(SpecializeError::ArithmeticOverflow)?
            } else {
                0
            };
            let abs_hi = lo
                .checked_abs()
                .ok_or(SpecializeError::ArithmeticOverflow)?
                .max(
                    hi.checked_abs()
                        .ok_or(SpecializeError::ArithmeticOverflow)?,
                );
            let min_b = i64::try_from(abs_lo).map_err(|_| SpecializeError::ArithmeticOverflow)?;
            let max_b = i64::try_from(abs_hi).map_err(|_| SpecializeError::ArithmeticOverflow)?;
            let lin_ref = materialize_raw_expr(raw, tent_arena)?;
            Ok(emit_extra(
                extra_name,
                ExtraDef::Abs(lin_ref),
                Bounds {
                    min: min_b,
                    max: max_b,
                },
                tent_extras,
            ))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn simplify_int_aggregate<B: UsableData, E: UsableData>(
    slice: crate::types::SliceRef<LinExprRef>,
    is_min: bool,
    extra_name: &E,
    old_arena: &IrArena,
    base_subst: &[NodeSubst],
    extra_subst: &[NodeSubst],
    new_base_vars: &[(B, VarKind)],
    tent_extras: &mut Vec<(E, ExtraDef, Bounds)>,
    tent_arena: &mut IrArena,
) -> Result<NodeSubst, SpecializeError<B>> {
    let mut best_const: Option<i128> = None;
    let mut non_const: Vec<(RawLinExpr, i128, i128)> = Vec::new();

    for &old_expr in old_arena.lin_exprs(slice) {
        let raw = subst_lin_expr(old_expr, old_arena, base_subst, extra_subst)?;
        let (lo, hi) = raw_expr_bounds_i128(&raw, new_base_vars, tent_extras)?;
        if lo == hi {
            best_const = Some(match best_const {
                None => lo,
                Some(prev) => {
                    if is_min {
                        prev.min(lo)
                    } else {
                        prev.max(lo)
                    }
                }
            });
        } else {
            non_const.push((raw, lo, hi));
        }
    }

    // Dominance pruning:
    // - For IntMin: result <= min_of_his, so any non-const expr with lo >= min_of_his is dominated.
    //   Any non-const witness achieving min_of_his has lo < hi == min_of_his, so it is retained.
    // - For IntMax: result >= max_of_los, so any non-const expr with hi <= max_of_los is dominated.
    //   Any non-const witness achieving max_of_los has hi > lo == max_of_los, so it is retained.
    if is_min {
        let mut min_of_his = best_const;
        for &(_, _, hi) in &non_const {
            min_of_his = Some(min_of_his.map_or(hi, |m| m.min(hi)));
        }
        let min_of_his = min_of_his.expect("IntMin slice is non-empty");
        non_const.retain(|&(_, lo, _)| lo < min_of_his);

        // Drop best_const if a remaining non-const expr always satisfies expr <= c.
        if let Some(c) = best_const
            && non_const.iter().any(|&(_, _, hi)| hi <= c)
        {
            best_const = None;
        }
    } else {
        let mut max_of_los = best_const;
        for &(_, lo, _) in &non_const {
            max_of_los = Some(max_of_los.map_or(lo, |m| m.max(lo)));
        }
        let max_of_los = max_of_los.expect("IntMax slice is non-empty");
        non_const.retain(|&(_, _, hi)| hi > max_of_los);

        // Drop best_const if a remaining non-const expr always satisfies expr >= c.
        if let Some(c) = best_const
            && non_const.iter().any(|&(_, lo, _)| lo >= c)
        {
            best_const = None;
        }
    }

    // Deduplicate identical non-constant expressions deterministically.
    non_const.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    non_const.dedup_by(|a, b| a.0 == b.0);

    // Check collapse to constant or single expression.
    let total_count = non_const.len() + usize::from(best_const.is_some());
    if total_count == 1 {
        if let Some(c) = best_const {
            let v = i64::try_from(c).map_err(|_| SpecializeError::ArithmeticOverflow)?;
            return Ok(NodeSubst::Const(v));
        }
        let (raw, lo, hi) = non_const.pop().expect("total_count == 1");
        if let Some(alias) = try_single_node_subst(&raw, new_base_vars, tent_extras) {
            return Ok(alias);
        }
        let min_b = i64::try_from(lo).map_err(|_| SpecializeError::ArithmeticOverflow)?;
        let max_b = i64::try_from(hi).map_err(|_| SpecializeError::ArithmeticOverflow)?;
        let lin_ref = materialize_raw_expr(raw, tent_arena)?;
        let s = tent_arena.push_lin_exprs([lin_ref]);
        let def = if is_min {
            ExtraDef::IntMin(s)
        } else {
            ExtraDef::IntMax(s)
        };
        return Ok(emit_extra(
            extra_name,
            def,
            Bounds {
                min: min_b,
                max: max_b,
            },
            tent_extras,
        ));
    }

    // Compute aggregate bounds and materialize remaining expressions.
    let mut agg_lo: Option<i128> = None;
    let mut agg_hi: Option<i128> = None;
    let mut expr_refs: Vec<LinExprRef> = Vec::with_capacity(total_count);

    if let Some(c) = best_const {
        let c64 = i64::try_from(c).map_err(|_| SpecializeError::ArithmeticOverflow)?;
        expr_refs.push(LinExprRef::constant(c64));
        agg_lo = Some(c);
        agg_hi = Some(c);
    }

    for (raw, lo, hi) in non_const {
        agg_lo = Some(match agg_lo {
            None => lo,
            Some(prev) => {
                if is_min {
                    prev.min(lo)
                } else {
                    prev.max(lo)
                }
            }
        });
        agg_hi = Some(match agg_hi {
            None => hi,
            Some(prev) => {
                if is_min {
                    prev.min(hi)
                } else {
                    prev.max(hi)
                }
            }
        });
        expr_refs.push(materialize_raw_expr(raw, tent_arena)?);
    }

    let min_b = i64::try_from(agg_lo.expect("non-empty aggregate"))
        .map_err(|_| SpecializeError::ArithmeticOverflow)?;
    let max_b = i64::try_from(agg_hi.expect("non-empty aggregate"))
        .map_err(|_| SpecializeError::ArithmeticOverflow)?;
    let s = tent_arena.push_lin_exprs(expr_refs);
    let def = if is_min {
        ExtraDef::IntMin(s)
    } else {
        ExtraDef::IntMax(s)
    };
    Ok(emit_extra(
        extra_name,
        def,
        Bounds {
            min: min_b,
            max: max_b,
        },
        tent_extras,
    ))
}

fn simplify_lin_pred<B: UsableData, E>(
    pred: LinPred,
    old_arena: &IrArena,
    base_subst: &[NodeSubst],
    extra_subst: &[NodeSubst],
    new_base_vars: &[(B, VarKind)],
    tent_extras: &[(E, ExtraDef, Bounds)],
    tent_arena: &mut IrArena,
) -> Result<PredSimpl, SpecializeError<B>> {
    let raw = subst_lin_expr(pred.expr, old_arena, base_subst, extra_subst)?;
    let effective_rhs = (pred.rhs as i128)
        .checked_sub(raw.constant)
        .ok_or(SpecializeError::ArithmeticOverflow)?;
    let (t_min, t_max) = raw_terms_bounds_i128(&raw.terms, new_base_vars, tent_extras)?;

    match pred.op {
        CmpOp::Leq => {
            if t_max <= effective_rhs {
                return Ok(PredSimpl::AlwaysTrue);
            }
            if t_min > effective_rhs {
                return Ok(PredSimpl::AlwaysFalse);
            }
        }
        CmpOp::Geq => {
            if t_min >= effective_rhs {
                return Ok(PredSimpl::AlwaysTrue);
            }
            if t_max < effective_rhs {
                return Ok(PredSimpl::AlwaysFalse);
            }
        }
        CmpOp::Eq => {
            if t_min == effective_rhs && t_max == effective_rhs {
                return Ok(PredSimpl::AlwaysTrue);
            }
            if t_max < effective_rhs || t_min > effective_rhs {
                return Ok(PredSimpl::AlwaysFalse);
            }
        }
    }

    // For a single boolean variable, catch parity impossibilities like `2*x == 1`.
    if raw.terms.len() == 1 {
        let (node, coeff) = raw.terms[0];
        if new_node_bounds(node, new_base_vars, tent_extras).is_bool_range() {
            let sat0 = eval_cmp(0, pred.op, effective_rhs);
            let sat1 = eval_cmp(coeff as i128, pred.op, effective_rhs);
            if sat0 && sat1 {
                return Ok(PredSimpl::AlwaysTrue);
            }
            if !sat0 && !sat1 {
                return Ok(PredSimpl::AlwaysFalse);
            }
        }
    }

    let (constant, rhs) = normalize_pred_rhs(effective_rhs)?;
    // Ensure the emitted predicate expression's i128 interval bounds fit after normalization.
    t_min
        .checked_add(constant as i128)
        .ok_or(SpecializeError::ArithmeticOverflow)?;
    t_max
        .checked_add(constant as i128)
        .ok_or(SpecializeError::ArithmeticOverflow)?;
    let terms = tent_arena.push_lin_terms(raw.terms);
    Ok(PredSimpl::Pred(LinPred {
        expr: LinExprRef { terms, constant },
        op: pred.op,
        rhs,
    }))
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
