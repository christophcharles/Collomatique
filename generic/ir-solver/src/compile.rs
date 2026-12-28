//! Compilation and presolve pipeline from [`IrModel`] into flat CSR solver structures.

use std::collections::HashMap;
use std::hash::Hash;

use collomatique_model_ir::{
    BaseVarId, BoolLit, CmpOp, ConstraintExpr, ExtraDef, ExtraId, IrModel, LinExprRef, LinPred,
    NodeId, constraint_reachable_extras,
};

use crate::types::{EpochPlan, SolveError};

/// Dense node identifier in the compact propagated node space:
/// `0..num_base_vars` are base variables; `num_base_vars..num_prop_nodes` are
/// constraint-reachable extras in ascending topological order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PropNodeId(u32);

impl PropNodeId {
    #[inline]
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

/// Dense index into [`CompiledProblem::extra_defs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PropExtraIdx(u32);

impl PropExtraIdx {
    #[inline]
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

/// Dense index into [`CompiledProblem::constraints`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConstraintIdx(u32);

impl ConstraintIdx {
    #[inline]
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

/// Boolean literal over a propagated node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PropBoolLit {
    pub node: PropNodeId,
    pub negated: bool,
}

impl PropBoolLit {
    #[inline]
    pub const fn pos(node: PropNodeId) -> Self {
        Self {
            node,
            negated: false,
        }
    }

    #[inline]
    pub const fn neg(node: PropNodeId) -> Self {
        Self {
            node,
            negated: true,
        }
    }

    #[inline]
    pub const fn negated(self) -> Self {
        Self {
            node: self.node,
            negated: !self.negated,
        }
    }
}

/// Linear expression stored in [`CompiledProblem::e_lin_terms`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PropLinExpr {
    pub terms_start: u32,
    pub terms_len: u32,
    pub constant: i128,
}

/// Linear predicate stored for [`PropExtraDef::Reify`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PropLinPred {
    pub expr: PropLinExpr,
    pub op: CmpOp,
    pub rhs: i128,
}

/// Compiled extra definition operating on [`PropNodeId`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropExtraDef {
    BoolAnd { start: u32, len: u32 },
    BoolOr { start: u32, len: u32 },
    BoolDot { start: u32, len: u32 },
    Reify(PropLinPred),
    IntMin { start: u32, len: u32 },
    IntMax { start: u32, len: u32 },
    MaxZero(PropLinExpr),
    Abs(PropLinExpr),
}

/// Compiled canonical linear or conditional linear inequality:
/// `cond => (sum_i coeff_i * node_i <= rhs)` (unconditional when `cond.is_none()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompiledConstraint {
    pub cond: Option<PropBoolLit>,
    pub terms_start: u32,
    pub terms_len: u32,
    pub rhs: i128,
    pub max_term_span: i128,
}

/// Normalized epoch containing unique base-variable [`PropNodeId`]s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledEpoch {
    pub label: String,
    pub vars: Vec<PropNodeId>,
    pub visual_week: Option<usize>,
}

/// Presolved, CSR-indexed problem representation ready for propagation and search.
#[derive(Debug, Clone)]
pub struct CompiledProblem {
    pub num_base_vars: usize,
    pub num_prop_nodes: usize,
    pub base_ids: Vec<BaseVarId>,
    pub extra_to_prop: Vec<Option<PropNodeId>>,
    pub prop_to_extra: Vec<ExtraId>,
    pub init_lb: Vec<i64>,
    pub init_ub: Vec<i64>,
    pub root_infeasible: bool,
    pub original_constraints: usize,
    pub epochs: Vec<CompiledEpoch>,
    pub var_epoch: Vec<usize>,
    pub pos_in_epoch: Vec<Option<(usize, usize)>>,
    pub constraints: Vec<CompiledConstraint>,
    pub c_terms: Vec<(PropNodeId, i128)>,
    pub node_constraints_offsets: Vec<u32>,
    /// Entries `(c, coeff)` where `coeff == 0` marks an `Implies` condition watcher.
    pub node_constraints: Vec<(ConstraintIdx, i128)>,
    pub extra_defs: Vec<PropExtraDef>,
    pub e_lits: Vec<PropBoolLit>,
    pub e_pairs: Vec<(PropBoolLit, PropBoolLit)>,
    pub e_lin_terms: Vec<(PropNodeId, i128)>,
    pub e_lin_exprs: Vec<PropLinExpr>,
    pub node_fwd_extras_offsets: Vec<u32>,
    pub node_fwd_extras: Vec<PropExtraIdx>,
    /// Latest epoch among all base variables in each propagated node's transitive footprint.
    /// For base variables `0..num_base_vars`, equals `var_epoch[i]`.
    pub node_max_epoch: Vec<usize>,
    /// Latest epoch among all nodes referenced by each compiled constraint (condition + terms).
    pub constraint_max_epoch: Vec<usize>,
    /// Per-epoch CSR of pure lower-bound constraints (`all coeff < 0`, `terms_len >= 2`)
    /// closing at epoch `ep` (`constraint_max_epoch[c] == ep`) and reaching at least one
    /// base variable in `ep` directly or via a 1-hop positive monotone extra.
    pub epoch_demand_constraints_offsets: Vec<u32>,
    pub epoch_demand_constraints: Vec<ConstraintIdx>,
}

impl CompiledProblem {
    /// Compile and presolve `model` together with `plan`.
    pub fn compile<B: Hash + Eq, E: Hash + Eq, C, O>(
        model: &IrModel<B, E, C, O>,
        plan: &EpochPlan,
    ) -> Result<Self, SolveError> {
        let num_base_vars = model.num_base_vars();
        let base_ids: Vec<BaseVarId> = model.iter_base_vars().map(|(id, _, _)| id).collect();

        // 1. Validate and normalize epochs (preserve empty caller epochs, deduplicate
        //    keeping earliest epoch, append catch-all only if any base vars were omitted).
        let (epochs, var_epoch, pos_in_epoch) = normalize_epochs(num_base_vars, &base_ids, plan)?;

        // 2. Build compact propagated node space: base vars + constraint-reachable extras
        //    in ascending topological order.
        let reachable = constraint_reachable_extras(model);
        let mut extra_to_prop: Vec<Option<PropNodeId>> = vec![None; model.num_extras()];
        let mut prop_to_extra: Vec<ExtraId> = Vec::new();
        let mut init_lb: Vec<i64> = Vec::with_capacity(num_base_vars);
        let mut init_ub: Vec<i64> = Vec::with_capacity(num_base_vars);

        for (_, _, kind) in model.iter_base_vars() {
            let b = kind.bounds();
            init_lb.push(b.min);
            init_ub.push(b.max);
        }
        for (extra_id, _, _, bounds) in model.iter_extras() {
            if reachable[extra_id.index()] {
                let prop_node = PropNodeId::new(
                    u32::try_from(num_base_vars + prop_to_extra.len())
                        .expect("propagated node count exceeds u32::MAX"),
                );
                extra_to_prop[extra_id.index()] = Some(prop_node);
                prop_to_extra.push(extra_id);
                init_lb.push(bounds.min);
                init_ub.push(bounds.max);
            }
        }
        let num_prop_nodes = num_base_vars + prop_to_extra.len();

        // 3. Canonicalize, absorb unary / 0-term constraints, GCD-normalize, and
        //    deduplicate/subsume keeping minimal rhs in deterministic insertion order.
        let mut root_infeasible = false;
        let original_constraints = model.num_constraints();

        type LinTerms = Vec<(PropNodeId, i128)>;
        let mut linear_dedup: HashMap<LinTerms, usize> = HashMap::new();
        let mut linear_list: Vec<(LinTerms, i128)> = Vec::new();

        let mut implies_dedup: HashMap<(PropBoolLit, LinTerms), usize> = HashMap::new();
        let mut implies_list: Vec<(PropBoolLit, LinTerms, i128)> = Vec::new();

        for &(expr, _) in model.constraints() {
            match expr {
                ConstraintExpr::Infeasible => {
                    root_infeasible = true;
                }
                ConstraintExpr::Linear(pred) => {
                    let leqs = canonicalize_pred(model, pred, &extra_to_prop);
                    for (mut terms, mut rhs) in leqs {
                        match terms.len() {
                            0 => {
                                if rhs < 0 {
                                    root_infeasible = true;
                                }
                            }
                            1 => {
                                let (node, coeff) = terms[0];
                                absorb_unary_leq(
                                    node,
                                    coeff,
                                    rhs,
                                    &mut init_lb,
                                    &mut init_ub,
                                    &mut root_infeasible,
                                );
                            }
                            _ => {
                                gcd_normalize_leq(&mut terms, &mut rhs);
                                if let Some(&idx) = linear_dedup.get(&terms) {
                                    if rhs < linear_list[idx].1 {
                                        linear_list[idx].1 = rhs;
                                    }
                                } else {
                                    let idx = linear_list.len();
                                    linear_dedup.insert(terms.clone(), idx);
                                    linear_list.push((terms, rhs));
                                }
                            }
                        }
                    }
                }
                ConstraintExpr::Implies { cond, target } => {
                    let prop_cond = map_bool_lit(cond, &extra_to_prop);
                    let leqs = canonicalize_pred(model, target, &extra_to_prop);
                    for (mut terms, mut rhs) in leqs {
                        if terms.is_empty() {
                            if rhs < 0 {
                                // Target is always false => cond must be false.
                                if prop_cond.negated {
                                    tighten_root_lb_i128(
                                        prop_cond.node,
                                        1,
                                        &mut init_lb,
                                        &init_ub,
                                        &mut root_infeasible,
                                    );
                                } else {
                                    tighten_root_ub_i128(
                                        prop_cond.node,
                                        0,
                                        &init_lb,
                                        &mut init_ub,
                                        &mut root_infeasible,
                                    );
                                }
                            }
                            continue;
                        }
                        gcd_normalize_leq(&mut terms, &mut rhs);
                        let key = (prop_cond, terms);
                        if let Some(&idx) = implies_dedup.get(&key) {
                            if rhs < implies_list[idx].2 {
                                implies_list[idx].2 = rhs;
                            }
                        } else {
                            let idx = implies_list.len();
                            let (c_lit, t_vec) = key;
                            implies_dedup.insert((c_lit, t_vec.clone()), idx);
                            implies_list.push((c_lit, t_vec, rhs));
                        }
                    }
                }
            }
        }

        // 4. Assemble flat constraint CSR and compute max_term_span AFTER all unary
        //    and 0-term root absorptions have finalized init_lb / init_ub.
        let total_constraints = linear_list.len() + implies_list.len();
        let mut constraints: Vec<CompiledConstraint> = Vec::with_capacity(total_constraints);
        let mut c_terms: Vec<(PropNodeId, i128)> = Vec::new();

        for (terms, rhs) in linear_list {
            let start = u32::try_from(c_terms.len()).expect("c_terms exceeds u32::MAX");
            let len = u32::try_from(terms.len()).expect("constraint terms exceed u32::MAX");
            let max_term_span = compute_max_term_span(&terms, &init_lb, &init_ub);
            c_terms.extend_from_slice(&terms);
            constraints.push(CompiledConstraint {
                cond: None,
                terms_start: start,
                terms_len: len,
                rhs,
                max_term_span,
            });
        }
        for (cond, terms, rhs) in implies_list {
            let start = u32::try_from(c_terms.len()).expect("c_terms exceeds u32::MAX");
            let len = u32::try_from(terms.len()).expect("constraint terms exceed u32::MAX");
            let max_term_span = compute_max_term_span(&terms, &init_lb, &init_ub);
            c_terms.extend_from_slice(&terms);
            constraints.push(CompiledConstraint {
                cond: Some(cond),
                terms_start: start,
                terms_len: len,
                rhs,
                max_term_span,
            });
        }

        // 5. Build node_constraints CSR keeping BOTH (c, 0) condition watcher and
        //    (c, coeff) activity entry when cond.node also appears in target.terms.
        let mut c_counts = vec![0u32; num_prop_nodes];
        for c in &constraints {
            if let Some(cond) = c.cond {
                c_counts[cond.node.index()] += 1;
            }
            let start = c.terms_start as usize;
            let end = start + c.terms_len as usize;
            for &(node, _) in &c_terms[start..end] {
                c_counts[node.index()] += 1;
            }
        }
        let mut node_constraints_offsets = Vec::with_capacity(num_prop_nodes + 1);
        let mut offset = 0u32;
        for &count in &c_counts {
            node_constraints_offsets.push(offset);
            offset = offset
                .checked_add(count)
                .expect("node_constraints exceeds u32::MAX");
        }
        node_constraints_offsets.push(offset);

        let mut node_constraints = vec![(ConstraintIdx::new(0), 0i128); offset as usize];
        let mut cursor = node_constraints_offsets[..num_prop_nodes].to_vec();
        for (idx, c) in constraints.iter().enumerate() {
            let c_idx =
                ConstraintIdx::new(u32::try_from(idx).expect("constraints exceed u32::MAX"));
            if let Some(cond) = c.cond {
                let n = cond.node.index();
                let pos = cursor[n] as usize;
                node_constraints[pos] = (c_idx, 0);
                cursor[n] += 1;
            }
            let start = c.terms_start as usize;
            let end = start + c.terms_len as usize;
            for &(node, coeff) in &c_terms[start..end] {
                let n = node.index();
                let pos = cursor[n] as usize;
                node_constraints[pos] = (c_idx, coeff);
                cursor[n] += 1;
            }
        }

        // 6. Compile reachable ExtraDefs into flat arenas and build node_fwd_extras CSR.
        let mut extra_defs: Vec<PropExtraDef> = Vec::with_capacity(prop_to_extra.len());
        let mut e_lits: Vec<PropBoolLit> = Vec::new();
        let mut e_pairs: Vec<(PropBoolLit, PropBoolLit)> = Vec::new();
        let mut e_lin_terms: Vec<(PropNodeId, i128)> = Vec::new();
        let mut e_lin_exprs: Vec<PropLinExpr> = Vec::new();

        let mut fwd_deps_per_extra: Vec<Vec<PropNodeId>> = Vec::with_capacity(prop_to_extra.len());
        let mut fwd_counts = vec![0u32; num_prop_nodes];
        let mut node_max_epoch = vec![0usize; num_prop_nodes];
        node_max_epoch[..num_base_vars].copy_from_slice(&var_epoch);

        for (e_idx, &extra_id) in prop_to_extra.iter().enumerate() {
            let mut deps: Vec<PropNodeId> = Vec::new();
            let compiled_def = match model.extra_def(extra_id) {
                ExtraDef::BoolAnd(slice) => {
                    let mut lits: Vec<PropBoolLit> = model
                        .bool_lits(slice)
                        .iter()
                        .map(|&lit| map_bool_lit(lit, &extra_to_prop))
                        .collect();
                    lits.sort_unstable();
                    lits.dedup();
                    for &lit in &lits {
                        deps.push(lit.node);
                    }
                    let start = u32::try_from(e_lits.len()).expect("e_lits exceeds u32::MAX");
                    let len = u32::try_from(lits.len()).expect("extra lits exceed u32::MAX");
                    e_lits.extend_from_slice(&lits);
                    PropExtraDef::BoolAnd { start, len }
                }
                ExtraDef::BoolOr(slice) => {
                    let mut lits: Vec<PropBoolLit> = model
                        .bool_lits(slice)
                        .iter()
                        .map(|&lit| map_bool_lit(lit, &extra_to_prop))
                        .collect();
                    lits.sort_unstable();
                    lits.dedup();
                    for &lit in &lits {
                        deps.push(lit.node);
                    }
                    let start = u32::try_from(e_lits.len()).expect("e_lits exceeds u32::MAX");
                    let len = u32::try_from(lits.len()).expect("extra lits exceed u32::MAX");
                    e_lits.extend_from_slice(&lits);
                    PropExtraDef::BoolOr { start, len }
                }
                ExtraDef::BoolDot(slice) => {
                    let mut pairs: Vec<(PropBoolLit, PropBoolLit)> = model
                        .bool_pairs(slice)
                        .iter()
                        .filter_map(|&(a, b)| {
                            let pa = map_bool_lit(a, &extra_to_prop);
                            let pb = map_bool_lit(b, &extra_to_prop);
                            if pa == pb.negated() {
                                None
                            } else if pa <= pb {
                                Some((pa, pb))
                            } else {
                                Some((pb, pa))
                            }
                        })
                        .collect();
                    pairs.sort_unstable();
                    pairs.dedup();
                    for &(a, b) in &pairs {
                        deps.push(a.node);
                        deps.push(b.node);
                    }
                    let start = u32::try_from(e_pairs.len()).expect("e_pairs exceeds u32::MAX");
                    let len = u32::try_from(pairs.len()).expect("extra pairs exceed u32::MAX");
                    e_pairs.extend_from_slice(&pairs);
                    PropExtraDef::BoolDot { start, len }
                }
                ExtraDef::Reify(pred) => {
                    let expr = push_prop_lin_expr(
                        model,
                        pred.expr,
                        &extra_to_prop,
                        &mut e_lin_terms,
                        &mut deps,
                    );
                    PropExtraDef::Reify(PropLinPred {
                        expr,
                        op: pred.op,
                        rhs: pred.rhs as i128,
                    })
                }
                ExtraDef::IntMin(slice) => {
                    let start =
                        u32::try_from(e_lin_exprs.len()).expect("e_lin_exprs exceeds u32::MAX");
                    let src_exprs = model.lin_exprs(slice);
                    for &ex in src_exprs {
                        let pe = push_prop_lin_expr(
                            model,
                            ex,
                            &extra_to_prop,
                            &mut e_lin_terms,
                            &mut deps,
                        );
                        e_lin_exprs.push(pe);
                    }
                    let len = u32::try_from(src_exprs.len()).expect("IntMin exceeds u32::MAX");
                    PropExtraDef::IntMin { start, len }
                }
                ExtraDef::IntMax(slice) => {
                    let start =
                        u32::try_from(e_lin_exprs.len()).expect("e_lin_exprs exceeds u32::MAX");
                    let src_exprs = model.lin_exprs(slice);
                    for &ex in src_exprs {
                        let pe = push_prop_lin_expr(
                            model,
                            ex,
                            &extra_to_prop,
                            &mut e_lin_terms,
                            &mut deps,
                        );
                        e_lin_exprs.push(pe);
                    }
                    let len = u32::try_from(src_exprs.len()).expect("IntMax exceeds u32::MAX");
                    PropExtraDef::IntMax { start, len }
                }
                ExtraDef::MaxZero(ex) => {
                    let pe =
                        push_prop_lin_expr(model, ex, &extra_to_prop, &mut e_lin_terms, &mut deps);
                    PropExtraDef::MaxZero(pe)
                }
                ExtraDef::Abs(ex) => {
                    let pe =
                        push_prop_lin_expr(model, ex, &extra_to_prop, &mut e_lin_terms, &mut deps);
                    PropExtraDef::Abs(pe)
                }
            };

            deps.sort_unstable();
            deps.dedup();
            let mut max_ep = 0usize;
            for &dep in &deps {
                fwd_counts[dep.index()] += 1;
                max_ep = max_ep.max(node_max_epoch[dep.index()]);
            }
            node_max_epoch[num_base_vars + e_idx] = max_ep;
            fwd_deps_per_extra.push(deps);
            extra_defs.push(compiled_def);
        }

        let mut node_fwd_extras_offsets = Vec::with_capacity(num_prop_nodes + 1);
        let mut fwd_offset = 0u32;
        for &count in &fwd_counts {
            node_fwd_extras_offsets.push(fwd_offset);
            fwd_offset = fwd_offset
                .checked_add(count)
                .expect("node_fwd_extras exceeds u32::MAX");
        }
        node_fwd_extras_offsets.push(fwd_offset);

        let mut node_fwd_extras = vec![PropExtraIdx::new(0); fwd_offset as usize];
        let mut fwd_cursor = node_fwd_extras_offsets[..num_prop_nodes].to_vec();
        for (e_idx, deps) in fwd_deps_per_extra.into_iter().enumerate() {
            let prop_e =
                PropExtraIdx::new(u32::try_from(e_idx).expect("propagated extras exceed u32::MAX"));
            for dep in deps {
                let n = dep.index();
                let pos = fwd_cursor[n] as usize;
                node_fwd_extras[pos] = prop_e;
                fwd_cursor[n] += 1;
            }
        }

        // Sort each node's forward-extra slice by `(extra_max_epoch, extra_idx)` so
        // epoch-scoped heuristics can stop at the first future-epoch extra in O(1).
        for n in 0..num_prop_nodes {
            let start = node_fwd_extras_offsets[n] as usize;
            let end = node_fwd_extras_offsets[n + 1] as usize;
            node_fwd_extras[start..end]
                .sort_unstable_by_key(|&e| (node_max_epoch[num_base_vars + e.index()], e));
        }

        // Compute latest epoch touched by each compiled constraint (condition + terms).
        let mut constraint_max_epoch = Vec::with_capacity(constraints.len());
        for c in &constraints {
            let mut max_ep = c.cond.map_or(0, |lit| node_max_epoch[lit.node.index()]);
            let start = c.terms_start as usize;
            let end = start + c.terms_len as usize;
            for &(node, _) in &c_terms[start..end] {
                max_ep = max_ep.max(node_max_epoch[node.index()]);
            }
            constraint_max_epoch.push(max_ep);
        }

        // Build per-epoch CSR of pure lower-bound closing constraints (`all coeff < 0`,
        // `terms_len >= 2`) reaching at least one base variable in `ep` directly or via
        // a 1-hop positive monotone extra (`BoolOr`, `BoolAnd`, `BoolDot`).
        let num_epochs = epochs.len();
        let mut demand_counts = vec![0u32; num_epochs];
        let mut eligible_demands: Vec<(usize, ConstraintIdx)> = Vec::new();
        if num_epochs > 0 {
            for (idx, cc) in constraints.iter().enumerate() {
                if cc.terms_len < 2 {
                    continue;
                }
                let ep = constraint_max_epoch[idx];
                if ep >= num_epochs {
                    continue;
                }
                let start = cc.terms_start as usize;
                let end = start + cc.terms_len as usize;
                let terms = &c_terms[start..end];
                if !terms.iter().all(|&(_, coeff)| coeff < 0) {
                    continue;
                }
                let reaches_ep_base = terms.iter().any(|&(node, _)| {
                    let n_idx = node.index();
                    if n_idx < num_base_vars {
                        var_epoch[n_idx] == ep
                    } else if node_max_epoch[n_idx] == ep {
                        let e_idx = n_idx - num_base_vars;
                        match extra_defs[e_idx] {
                            PropExtraDef::BoolOr { start, len }
                            | PropExtraDef::BoolAnd { start, len } => {
                                let s = start as usize;
                                e_lits[s..s + len as usize].iter().any(|&lit| {
                                    !lit.negated
                                        && lit.node.index() < num_base_vars
                                        && var_epoch[lit.node.index()] == ep
                                })
                            }
                            PropExtraDef::BoolDot { start, len } => {
                                let s = start as usize;
                                e_pairs[s..s + len as usize].iter().any(|&(a, b)| {
                                    (!a.negated
                                        && a.node.index() < num_base_vars
                                        && var_epoch[a.node.index()] == ep)
                                        || (!b.negated
                                            && b.node.index() < num_base_vars
                                            && var_epoch[b.node.index()] == ep)
                                })
                            }
                            PropExtraDef::Reify(_)
                            | PropExtraDef::IntMin { .. }
                            | PropExtraDef::IntMax { .. }
                            | PropExtraDef::MaxZero(_)
                            | PropExtraDef::Abs(_) => false,
                        }
                    } else {
                        false
                    }
                });
                if reaches_ep_base {
                    demand_counts[ep] = demand_counts[ep]
                        .checked_add(1)
                        .expect("epoch_demand_constraints exceeds u32::MAX");
                    eligible_demands.push((
                        ep,
                        ConstraintIdx::new(
                            u32::try_from(idx).expect("constraints exceed u32::MAX"),
                        ),
                    ));
                }
            }
        }

        let mut epoch_demand_constraints_offsets = Vec::with_capacity(num_epochs + 1);
        let mut demand_offset = 0u32;
        for &count in &demand_counts {
            epoch_demand_constraints_offsets.push(demand_offset);
            demand_offset = demand_offset
                .checked_add(count)
                .expect("epoch_demand_constraints exceeds u32::MAX");
        }
        epoch_demand_constraints_offsets.push(demand_offset);

        let mut epoch_demand_constraints = vec![ConstraintIdx::new(0); demand_offset as usize];
        let mut demand_cursor = epoch_demand_constraints_offsets[..num_epochs].to_vec();
        for (ep, c_idx) in eligible_demands {
            let pos = demand_cursor[ep] as usize;
            epoch_demand_constraints[pos] = c_idx;
            demand_cursor[ep] += 1;
        }

        Ok(Self {
            num_base_vars,
            num_prop_nodes,
            base_ids,
            extra_to_prop,
            prop_to_extra,
            init_lb,
            init_ub,
            root_infeasible,
            original_constraints,
            epochs,
            var_epoch,
            pos_in_epoch,
            constraints,
            c_terms,
            node_constraints_offsets,
            node_constraints,
            extra_defs,
            e_lits,
            e_pairs,
            e_lin_terms,
            e_lin_exprs,
            node_fwd_extras_offsets,
            node_fwd_extras,
            node_max_epoch,
            constraint_max_epoch,
            epoch_demand_constraints_offsets,
            epoch_demand_constraints,
        })
    }

    #[inline]
    pub fn num_constraints(&self) -> usize {
        self.constraints.len()
    }

    #[inline]
    pub fn num_prop_extras(&self) -> usize {
        self.extra_defs.len()
    }

    /// Return the defining [`PropExtraIdx`] if `node` is a propagated extra node, or `None` for a base variable.
    #[inline]
    pub fn node_as_extra(&self, node: PropNodeId) -> Option<PropExtraIdx> {
        if node.index() >= self.num_base_vars {
            Some(PropExtraIdx::new(
                (node.index() - self.num_base_vars) as u32,
            ))
        } else {
            None
        }
    }

    /// Return the [`PropNodeId`] corresponding to propagated extra `extra`.
    #[inline]
    pub fn extra_node(&self, extra: PropExtraIdx) -> PropNodeId {
        PropNodeId::new((self.num_base_vars + extra.index()) as u32)
    }

    /// Latest epoch among all base variables in propagated extra `extra`'s transitive footprint.
    #[inline]
    pub fn extra_max_epoch(&self, extra: PropExtraIdx) -> usize {
        self.node_max_epoch[self.num_base_vars + extra.index()]
    }

    #[inline]
    pub fn constraint_terms(&self, c: ConstraintIdx) -> &[(PropNodeId, i128)] {
        let cc = self.constraints[c.index()];
        let start = cc.terms_start as usize;
        &self.c_terms[start..start + cc.terms_len as usize]
    }

    #[inline]
    pub fn epoch_demand_constraints(&self, epoch: usize) -> &[ConstraintIdx] {
        let start = self.epoch_demand_constraints_offsets[epoch] as usize;
        let end = self.epoch_demand_constraints_offsets[epoch + 1] as usize;
        &self.epoch_demand_constraints[start..end]
    }

    #[inline]
    pub fn node_constraints(&self, node: PropNodeId) -> &[(ConstraintIdx, i128)] {
        let i = node.index();
        let start = self.node_constraints_offsets[i] as usize;
        let end = self.node_constraints_offsets[i + 1] as usize;
        &self.node_constraints[start..end]
    }

    #[inline]
    pub fn node_fwd_extras(&self, node: PropNodeId) -> &[PropExtraIdx] {
        let i = node.index();
        let start = self.node_fwd_extras_offsets[i] as usize;
        let end = self.node_fwd_extras_offsets[i + 1] as usize;
        &self.node_fwd_extras[start..end]
    }

    #[inline]
    pub fn extra_lits(&self, start: u32, len: u32) -> &[PropBoolLit] {
        let s = start as usize;
        &self.e_lits[s..s + len as usize]
    }

    #[inline]
    pub fn extra_pairs(&self, start: u32, len: u32) -> &[(PropBoolLit, PropBoolLit)] {
        let s = start as usize;
        &self.e_pairs[s..s + len as usize]
    }

    #[inline]
    pub fn extra_lin_exprs(&self, start: u32, len: u32) -> &[PropLinExpr] {
        let s = start as usize;
        &self.e_lin_exprs[s..s + len as usize]
    }

    #[inline]
    pub fn extra_lin_terms(&self, expr: PropLinExpr) -> &[(PropNodeId, i128)] {
        let s = expr.terms_start as usize;
        &self.e_lin_terms[s..s + expr.terms_len as usize]
    }
}

type NormalizedEpochs = (Vec<CompiledEpoch>, Vec<usize>, Vec<Option<(usize, usize)>>);

fn normalize_epochs(
    num_base_vars: usize,
    base_ids: &[BaseVarId],
    plan: &EpochPlan,
) -> Result<NormalizedEpochs, SolveError> {
    let mut assigned_epoch: Vec<Option<usize>> = vec![None; num_base_vars];
    let mut pos_in_epoch: Vec<Option<(usize, usize)>> = vec![None; num_base_vars];
    let mut epochs: Vec<CompiledEpoch> = Vec::with_capacity(plan.epochs.len() + 1);

    for (epoch_idx, epoch) in plan.epochs.iter().enumerate() {
        let mut vars = Vec::with_capacity(epoch.vars.len());
        for &var in &epoch.vars {
            let idx = var.index();
            if idx >= num_base_vars {
                return Err(SolveError::InvalidEpochVar {
                    epoch: epoch_idx,
                    var,
                    num_base_vars,
                });
            }
            if assigned_epoch[idx].is_none() {
                let pos = vars.len();
                assigned_epoch[idx] = Some(epoch_idx);
                pos_in_epoch[idx] = Some((epoch_idx, pos));
                vars.push(PropNodeId::new(var.as_u32()));
            }
        }
        epochs.push(CompiledEpoch {
            label: epoch.label.clone(),
            vars,
            visual_week: epoch.visual_week,
        });
    }

    // Append catch-all epoch only if any base variables were omitted.
    let mut omitted: Vec<PropNodeId> = Vec::new();
    let catch_all_idx = epochs.len();
    for &id in base_ids {
        let idx = id.index();
        if assigned_epoch[idx].is_none() {
            let pos = omitted.len();
            assigned_epoch[idx] = Some(catch_all_idx);
            pos_in_epoch[idx] = Some((catch_all_idx, pos));
            omitted.push(PropNodeId::new(id.as_u32()));
        }
    }
    if !omitted.is_empty() {
        epochs.push(CompiledEpoch {
            label: "Autres variables".to_string(),
            vars: omitted,
            visual_week: None,
        });
    }

    let var_epoch: Vec<usize> = assigned_epoch
        .into_iter()
        .map(|e| e.expect("every base variable assigned to an epoch"))
        .collect();

    Ok((epochs, var_epoch, pos_in_epoch))
}

#[inline]
fn map_node(node: NodeId, extra_to_prop: &[Option<PropNodeId>]) -> PropNodeId {
    match node {
        NodeId::Base(id) => PropNodeId::new(id.as_u32()),
        NodeId::Extra(id) => {
            extra_to_prop[id.index()].expect("constraint-referenced extra must be marked reachable")
        }
    }
}

#[inline]
fn map_bool_lit(lit: BoolLit, extra_to_prop: &[Option<PropNodeId>]) -> PropBoolLit {
    match lit {
        BoolLit::Pos(node) => PropBoolLit::pos(map_node(node, extra_to_prop)),
        BoolLit::Neg(node) => PropBoolLit::neg(map_node(node, extra_to_prop)),
    }
}

fn push_prop_lin_expr<B: Hash + Eq, E: Hash + Eq, C, O>(
    model: &IrModel<B, E, C, O>,
    expr: LinExprRef,
    extra_to_prop: &[Option<PropNodeId>],
    arena: &mut Vec<(PropNodeId, i128)>,
    deps: &mut Vec<PropNodeId>,
) -> PropLinExpr {
    let mut terms: Vec<(PropNodeId, i128)> = model
        .lin_terms(expr.terms)
        .iter()
        .filter(|&&(_, coeff)| coeff != 0)
        .map(|&(node, coeff)| (map_node(node, extra_to_prop), coeff as i128))
        .collect();
    terms.sort_unstable_by_key(|&(n, _)| n);
    for &(n, _) in &terms {
        deps.push(n);
    }
    let start = u32::try_from(arena.len()).expect("e_lin_terms exceeds u32::MAX");
    let len = u32::try_from(terms.len()).expect("extra lin expr terms exceed u32::MAX");
    arena.extend_from_slice(&terms);
    PropLinExpr {
        terms_start: start,
        terms_len: len,
        constant: expr.constant as i128,
    }
}

fn canonicalize_pred<B: Hash + Eq, E: Hash + Eq, C, O>(
    model: &IrModel<B, E, C, O>,
    pred: LinPred,
    extra_to_prop: &[Option<PropNodeId>],
) -> Vec<(Vec<(PropNodeId, i128)>, i128)> {
    let mut terms: Vec<(PropNodeId, i128)> = model
        .lin_terms(pred.expr.terms)
        .iter()
        .filter(|&&(_, coeff)| coeff != 0)
        .map(|&(node, coeff)| (map_node(node, extra_to_prop), coeff as i128))
        .collect();
    terms.sort_unstable_by_key(|&(n, _)| n);

    let rhs = (pred.rhs as i128) - (pred.expr.constant as i128);
    match pred.op {
        CmpOp::Leq => vec![(terms, rhs)],
        CmpOp::Geq => {
            let neg_terms: Vec<(PropNodeId, i128)> =
                terms.into_iter().map(|(n, c)| (n, -c)).collect();
            vec![(neg_terms, -rhs)]
        }
        CmpOp::Eq => {
            let neg_terms: Vec<(PropNodeId, i128)> = terms.iter().map(|&(n, c)| (n, -c)).collect();
            vec![(terms, rhs), (neg_terms, -rhs)]
        }
    }
}

fn absorb_unary_leq(
    node: PropNodeId,
    coeff: i128,
    rhs: i128,
    init_lb: &mut [i64],
    init_ub: &mut [i64],
    root_infeasible: &mut bool,
) {
    debug_assert!(coeff != 0);
    if coeff > 0 {
        // coeff * x <= rhs  <=>  x <= floor(rhs / coeff)
        let bound = rhs.div_euclid(coeff);
        tighten_root_ub_i128(node, bound, init_lb, init_ub, root_infeasible);
    } else {
        // (-pos) * x <= rhs  <=>  pos * x >= -rhs  <=>  x >= ceil(-rhs / pos) = -floor(rhs / pos)
        let pos = -coeff;
        let bound = -(rhs.div_euclid(pos));
        tighten_root_lb_i128(node, bound, init_lb, init_ub, root_infeasible);
    }
}

fn tighten_root_lb_i128(
    node: PropNodeId,
    new_lb: i128,
    init_lb: &mut [i64],
    init_ub: &[i64],
    root_infeasible: &mut bool,
) {
    let idx = node.index();
    if new_lb <= init_lb[idx] as i128 {
        return;
    }
    if new_lb > init_ub[idx] as i128 {
        *root_infeasible = true;
        return;
    }
    init_lb[idx] = new_lb as i64;
}

fn tighten_root_ub_i128(
    node: PropNodeId,
    new_ub: i128,
    init_lb: &[i64],
    init_ub: &mut [i64],
    root_infeasible: &mut bool,
) {
    let idx = node.index();
    if new_ub >= init_ub[idx] as i128 {
        return;
    }
    if new_ub < init_lb[idx] as i128 {
        *root_infeasible = true;
        return;
    }
    init_ub[idx] = new_ub as i64;
}

fn gcd_normalize_leq(terms: &mut [(PropNodeId, i128)], rhs: &mut i128) {
    let mut g = 0u128;
    for &(_, coeff) in terms.iter() {
        g = gcd_u128(g, coeff.unsigned_abs());
        if g == 1 {
            return;
        }
    }
    if g > 1 {
        let g_i128 = g as i128;
        for (_, coeff) in terms.iter_mut() {
            *coeff /= g_i128;
        }
        *rhs = rhs.div_euclid(g_i128);
    }
}

#[inline]
const fn gcd_u128(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

fn compute_max_term_span(terms: &[(PropNodeId, i128)], init_lb: &[i64], init_ub: &[i64]) -> i128 {
    let mut max_span = 0i128;
    for &(node, coeff) in terms {
        let span = ((init_ub[node.index()] as i128) - (init_lb[node.index()] as i128)).max(0);
        let term_span = coeff.abs().saturating_mul(span);
        if term_span > max_span {
            max_span = term_span;
        }
    }
    max_span
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Epoch;
    use collomatique_model_ir::{IrBuilder, ObjectiveWeight, VarKind};

    #[test]
    fn invalid_epoch_var_returns_error() {
        let mut big: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let _ = big.declare_base_var("a", VarKind::Bool).unwrap();
        let _ = big.declare_base_var("b", VarKind::Bool).unwrap();
        let out_of_range = big.declare_base_var("c", VarKind::Bool).unwrap();
        let _big_model = big.build().unwrap();

        let mut small: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x0 = small.declare_base_var("x0", VarKind::Bool).unwrap();
        let _x1 = small.declare_base_var("x1", VarKind::Bool).unwrap();
        let small_model = small.build().unwrap();

        let plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "E0".to_string(),
                    vars: vec![x0],
                    visual_week: Some(0),
                },
                Epoch {
                    label: "E1".to_string(),
                    vars: vec![out_of_range],
                    visual_week: Some(1),
                },
            ],
        };

        let err = CompiledProblem::compile(&small_model, &plan).unwrap_err();
        assert_eq!(
            err,
            SolveError::InvalidEpochVar {
                epoch: 1,
                var: out_of_range,
                num_base_vars: 2,
            }
        );
    }

    #[test]
    fn epoch_normalization_preserves_empty_dedups_and_appends_catch_all() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x0 = b.declare_base_var("x0", VarKind::Bool).unwrap();
        let x1 = b.declare_base_var("x1", VarKind::Bool).unwrap();
        let _x2 = b.declare_base_var("x2", VarKind::Bool).unwrap();
        let model = b.build().unwrap();

        let plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "Empty".to_string(),
                    vars: vec![],
                    visual_week: None,
                },
                Epoch {
                    label: "First".to_string(),
                    vars: vec![x1, x1],
                    visual_week: Some(0),
                },
                Epoch {
                    label: "Second".to_string(),
                    vars: vec![x1, x0],
                    visual_week: Some(1),
                },
            ],
        };

        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        assert_eq!(compiled.epochs.len(), 4);
        assert_eq!(compiled.epochs[0].label, "Empty");
        assert!(compiled.epochs[0].vars.is_empty());
        assert_eq!(compiled.epochs[1].vars, vec![PropNodeId::new(1)]);
        assert_eq!(compiled.epochs[2].vars, vec![PropNodeId::new(0)]);
        assert_eq!(compiled.epochs[3].label, "Autres variables");
        assert_eq!(compiled.epochs[3].vars, vec![PropNodeId::new(2)]);

        assert_eq!(compiled.var_epoch, vec![2, 1, 3]);
        assert_eq!(
            compiled.pos_in_epoch,
            vec![Some((2, 0)), Some((1, 0)), Some((3, 0))]
        );

        // When all variables are covered, no catch-all epoch is appended.
        let full_plan = EpochPlan::single(&model);
        let full_compiled = CompiledProblem::compile(&model, &full_plan).unwrap();
        assert_eq!(full_compiled.epochs.len(), 1);
    }

    #[test]
    fn presolve_handles_zero_term_unary_gcd_and_subsumption() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x = b
            .declare_base_var("x", VarKind::Int { min: -5, max: 5 })
            .unwrap();
        let y = b
            .declare_base_var("y", VarKind::Int { min: -5, max: 5 })
            .unwrap();
        let c = b.declare_base_var("c", VarKind::Bool).unwrap();

        // 0-term trivially true: 0 <= 3
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::leq(LinExprRef::constant(0), 3)),
            "triv_true",
        );
        // Unary: 2x <= 5  => x <= 2
        let e2x = b.lin_expr([(NodeId::Base(x), 2)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e2x, 5)), "u1");
        // Unary negative coeff: -2x <= 3  => 2x >= -3 => x >= -1
        let em2x = b.lin_expr([(NodeId::Base(x), -2)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(em2x, 3)), "u2");

        // GCD + subsumption: 2x + 2y <= 5  ->  x + y <= 2; and x + y <= 4 (subsumed!)
        let e2xy = b.lin_expr([(NodeId::Base(x), 2), (NodeId::Base(y), 2)], 0);
        let exy = b.lin_expr([(NodeId::Base(x), 1), (NodeId::Base(y), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(exy, 4)), "loose");
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e2xy, 5)), "tight_gcd");

        // 0-term Implies with false target: c => (5 <= 2) forces c = 0
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(NodeId::Base(c)),
                target: LinPred::leq(LinExprRef::constant(5), 2),
            },
            "imp_false_target",
        );
        // 0-term Implies with true target: !c => (1 <= 2) ignored
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Neg(NodeId::Base(c)),
                target: LinPred::leq(LinExprRef::constant(1), 2),
            },
            "imp_true_target",
        );

        let model = b.build().unwrap();
        let compiled = CompiledProblem::compile(&model, &EpochPlan::single(&model)).unwrap();

        assert!(!compiled.root_infeasible);
        // x tightened to [-1, 2], y still [-5, 5], c forced to [0, 0]
        assert_eq!(compiled.init_lb[x.index()], -1);
        assert_eq!(compiled.init_ub[x.index()], 2);
        assert_eq!(compiled.init_lb[y.index()], -5);
        assert_eq!(compiled.init_ub[y.index()], 5);
        assert_eq!(compiled.init_lb[c.index()], 0);
        assert_eq!(compiled.init_ub[c.index()], 0);

        // Only 1 surviving constraint: x + y <= 2
        assert_eq!(compiled.num_constraints(), 1);
        assert_eq!(compiled.constraints[0].rhs, 2);
        assert_eq!(
            compiled.constraint_terms(ConstraintIdx::new(0)),
            &[(PropNodeId::new(0), 1), (PropNodeId::new(1), 1)]
        );
        // max_term_span computed AFTER unary absorption:
        // x span = 2 - (-1) = 3, y span = 5 - (-5) = 10 => max_term_span = 10
        assert_eq!(compiled.constraints[0].max_term_span, 10);
    }

    #[test]
    fn presolve_detects_zero_term_infeasible_and_excludes_objective_only_extras() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x0 = b.declare_base_var("x0", VarKind::Bool).unwrap();
        let x1 = b.declare_base_var("x1", VarKind::Bool).unwrap();

        // Constraint-reachable extra
        let lits_c = b.bool_lits([
            BoolLit::Pos(NodeId::Base(x0)),
            BoolLit::Pos(NodeId::Base(x1)),
        ]);
        let e_c = b.define_extra("e_c", ExtraDef::BoolOr(lits_c)).unwrap();
        let ec_expr = b.var_expr(NodeId::Extra(e_c));
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(ec_expr, 1)), "need_or");

        // Objective-only extra (must be excluded from prop nodes!)
        let lits_o = b.bool_lits([
            BoolLit::Pos(NodeId::Base(x0)),
            BoolLit::Pos(NodeId::Base(x1)),
        ]);
        let e_o = b.define_extra("e_o", ExtraDef::BoolAnd(lits_o)).unwrap();
        let eo_expr = b.var_expr(NodeId::Extra(e_o));
        b.add_objective_tagged(ObjectiveWeight::integer(10), eo_expr, ());

        let model = b.build().unwrap();
        let compiled = CompiledProblem::compile(&model, &EpochPlan::single(&model)).unwrap();

        assert!(!compiled.root_infeasible);
        assert_eq!(compiled.num_base_vars, 2);
        assert_eq!(compiled.num_prop_extras(), 1);
        assert_eq!(compiled.num_prop_nodes, 3);
        let c_id = model.extra_id(&"e_c").unwrap();
        let o_id = model.extra_id(&"e_o").unwrap();
        assert!(compiled.extra_to_prop[c_id.index()].is_some());
        assert!(compiled.extra_to_prop[o_id.index()].is_none());

        // Separate model with 0-term infeasible linear constraint: 5 <= 2
        let mut b2: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let _ = b2.declare_base_var("z", VarKind::Bool).unwrap();
        b2.add_constraint(
            ConstraintExpr::Linear(LinPred::leq(LinExprRef::constant(5), 2)),
            "bad_const",
        );
        let m2 = b2.build().unwrap();
        let c2 = CompiledProblem::compile(&m2, &EpochPlan::single(&m2)).unwrap();
        assert!(c2.root_infeasible);
    }

    #[test]
    fn implies_cond_node_in_target_terms_keeps_both_csr_entries() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x = b.declare_base_var("x", VarKind::Bool).unwrap();
        let y = b.declare_base_var("y", VarKind::Bool).unwrap();
        let expr = b.lin_expr([(NodeId::Base(x), 1), (NodeId::Base(y), 1)], 0);
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(NodeId::Base(x)),
                target: LinPred::leq(expr, 1),
            },
            "self_implies",
        );

        let model = b.build().unwrap();
        let compiled = CompiledProblem::compile(&model, &EpochPlan::single(&model)).unwrap();
        assert_eq!(compiled.num_constraints(), 1);
        let x_entries = compiled.node_constraints(PropNodeId::new(0));
        assert_eq!(x_entries.len(), 2);
        assert!(x_entries.contains(&(ConstraintIdx::new(0), 0)));
        assert!(x_entries.contains(&(ConstraintIdx::new(0), 1)));
    }

    #[test]
    fn epoch_demand_constraints_indexes_pure_negative_closing_constraints_only() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x0 = b.declare_base_var("x0", VarKind::Bool).unwrap();
        let x1 = b.declare_base_var("x1", VarKind::Bool).unwrap();
        let x2 = b.declare_base_var("x2", VarKind::Bool).unwrap();
        let y0 = b.declare_base_var("y0", VarKind::Bool).unwrap();
        let y1 = b.declare_base_var("y1", VarKind::Bool).unwrap();
        let cond0 = b.declare_base_var("cond0", VarKind::Bool).unwrap();

        // 1. Pure >= closing in epoch 0 -> indexed in epoch 0.
        let e_geq0 = b.lin_expr([(NodeId::Base(x0), 1), (NodeId::Base(x1), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_geq0, 1)), "geq_ep0");

        // 2. Equality == closing in epoch 0 -> splits into <= (excluded) and >= (indexed in ep 0).
        let e_eq0 = b.lin_expr([(NodeId::Base(x1), 1), (NodeId::Base(x2), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e_eq0, 1)), "eq_ep0");

        // 3. Pure <= closing in epoch 0 -> excluded.
        let e_leq0 = b.lin_expr([(NodeId::Base(x0), 1), (NodeId::Base(x2), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e_leq0, 1)), "leq_ep0");

        // 4. Mixed-sign constraint -> excluded.
        let e_mix = b.lin_expr([(NodeId::Base(x0), 1), (NodeId::Base(x1), -1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e_mix, 0)), "mix_ep0");

        // 5. Cross-epoch >= closing in epoch 1 -> indexed in epoch 1 only.
        let e_cross = b.lin_expr([(NodeId::Base(x0), 1), (NodeId::Base(y0), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_cross, 1)), "cross");

        // 6. 1-hop BoolDot closing in epoch 1 -> indexed in epoch 1.
        let dot0_def = b.extra_bool_dot([(
            BoolLit::Pos(NodeId::Base(x0)),
            BoolLit::Pos(NodeId::Base(y0)),
        )]);
        let dot0 = b.define_extra("dot0", dot0_def).unwrap();
        let dot1_def = b.extra_bool_dot([(
            BoolLit::Pos(NodeId::Base(x1)),
            BoolLit::Pos(NodeId::Base(y1)),
        )]);
        let dot1 = b.define_extra("dot1", dot1_def).unwrap();
        let e_dot = b.lin_expr([(NodeId::Extra(dot0), 1), (NodeId::Extra(dot1), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_dot, 1)), "dot_ep1");

        // 7. 1-hop BoolOr with ONLY negated epoch-1 literals -> excluded.
        let neg_or_def = b.extra_bool_or([
            BoolLit::Neg(NodeId::Base(y0)),
            BoolLit::Neg(NodeId::Base(y1)),
        ]);
        let neg_or = b.define_extra("neg_or", neg_or_def).unwrap();
        let e_neg_or = b.lin_expr([(NodeId::Extra(neg_or), 1), (NodeId::Base(x0), 1)], 0);
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::geq(e_neg_or, 1)),
            "neg_or_ep1",
        );

        // 8. 1-hop Reify closing in epoch 1 -> excluded.
        let ry0 = b.lin_expr([(NodeId::Base(y0), 1)], 0);
        let reify0 = b
            .define_extra("reify0", ExtraDef::Reify(LinPred::geq(ry0, 1)))
            .unwrap();
        let ry1 = b.lin_expr([(NodeId::Base(y1), 1)], 0);
        let reify1 = b
            .define_extra("reify1", ExtraDef::Reify(LinPred::geq(ry1, 1)))
            .unwrap();
        let e_reify = b.lin_expr([(NodeId::Extra(reify0), 1), (NodeId::Extra(reify1), 1)], 0);
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::geq(e_reify, 1)),
            "reify_ep1",
        );

        // 9. Conditional Implies: cond0 (ep 0) => y0 + y1 >= 1 (ep 1) -> indexed in epoch 1.
        let e_imp_ok = b.lin_expr([(NodeId::Base(y0), 1), (NodeId::Base(y1), 1)], 0);
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(NodeId::Base(cond0)),
                target: LinPred::geq(e_imp_ok, 1),
            },
            "imp_ok",
        );

        // 10. Conditional Implies with cond in ep 1 and terms only in ep 0 -> excluded
        //     because no term reaches ep 1.
        let e_imp_no_ep1_term = b.lin_expr([(NodeId::Base(x0), 1), (NodeId::Base(x2), 1)], 0);
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(NodeId::Base(y0)),
                target: LinPred::geq(e_imp_no_ep1_term, 1),
            },
            "imp_no_ep1_term",
        );

        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "E0".into(),
                    vars: vec![x0, x1, x2, cond0],
                    visual_week: Some(0),
                },
                Epoch {
                    label: "E1".into(),
                    vars: vec![y0, y1],
                    visual_week: Some(1),
                },
            ],
        };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();

        let ep0 = compiled.epoch_demand_constraints(0);
        let ep1 = compiled.epoch_demand_constraints(1);

        // Epoch 0: geq_ep0 + negative half of eq_ep0 = 2 constraints.
        assert_eq!(ep0.len(), 2, "unexpected ep0 demand constraints: {ep0:?}");
        // Epoch 1: cross + dot_ep1 + imp_ok = 3 constraints.
        assert_eq!(ep1.len(), 3, "unexpected ep1 demand constraints: {ep1:?}");

        // Verify strictly ascending order, all coeff < 0, terms_len >= 2, and exact max_epoch.
        for (ep, list) in [(0usize, ep0), (1usize, ep1)] {
            for w in list.windows(2) {
                assert!(w[0] < w[1], "CSR slice for ep {ep} must be sorted");
            }
            for &c in list {
                let cc = compiled.constraints[c.index()];
                assert_eq!(compiled.constraint_max_epoch[c.index()], ep);
                assert!(cc.terms_len >= 2);
                assert!(
                    compiled
                        .constraint_terms(c)
                        .iter()
                        .all(|&(_, coeff)| coeff < 0)
                );
            }
        }

        // Empty model (0 epochs) must compile safely without panicking.
        let empty_b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let empty_model = empty_b.build().unwrap();
        let empty_compiled =
            CompiledProblem::compile(&empty_model, &EpochPlan { epochs: vec![] }).unwrap();
        assert_eq!(empty_compiled.epoch_demand_constraints_offsets, vec![0]);
        assert!(empty_compiled.epoch_demand_constraints.is_empty());
    }
}
