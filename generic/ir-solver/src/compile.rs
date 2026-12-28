//! Compilation and presolve pipeline from [`IrModel`] into flat CSR solver structures.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;

use collomatique_model_ir::{
    BaseVarId, BoolLit, CmpOp, ConstraintExpr, ExtraDef, ExtraId, IrModel, LinExprRef, LinPred,
    NodeId, constraint_reachable_extras,
};

use crate::types::{EpochPlan, SolveError};

type LinTerms = Vec<(PropNodeId, i128)>;

/// Maximum number of terms in an emitted surrogate capacity cut.
const MAX_SURROGATE_TERMS: usize = 512;

/// Global cap on surrogate capacity cuts added or tightened during a single compilation.
const MAX_SURROGATE_CUTS: usize = 4096;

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
    /// Number of surrogate capacity cuts added or tightened during presolve.
    pub surrogate_cuts_added: usize,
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
    /// Per-epoch CSR of original pure lower-bound constraints (`all coeff < 0`, `terms_len >= 2`)
    /// closing at epoch `ep` (`constraint_max_epoch[c] == ep`) and reaching at least one
    /// base variable in `ep` directly or via a 1-hop positive monotone extra.
    ///
    /// Newly generated aggregated surrogate capacity cuts are intentionally excluded from this
    /// Demand-Constraint MRV index (while remaining active in propagation, `wdeg`,
    /// `demand_pressure`, and `scarcity_penalty`) so high-arity aggregate cuts do not hijack
    /// atomic demand-MRV branching order.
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

        // 3b. Automatic inter-epoch surrogate capacity cuts (sound presolve).
        let linear_before_surrogate = linear_list.len();
        let surrogate_cuts_added = if !root_infeasible && epochs.len() >= 2 {
            generate_surrogate_capacity_cuts(
                epochs.len(),
                &var_epoch,
                &init_lb,
                &init_ub,
                &mut linear_dedup,
                &mut linear_list,
                &mut root_infeasible,
            )
        } else {
            0
        };

        // 4. Assemble flat constraint CSR and compute max_term_span AFTER all unary
        //    and 0-term root absorptions have finalized init_lb / init_ub.
        let linear_count = linear_list.len();
        let total_constraints = linear_count + implies_list.len();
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
                // Exclude newly appended aggregated surrogate cuts from Demand-Constraint MRV
                // (they remain active in Propagator, wdeg, demand_pressure, and scarcity_penalty).
                if idx >= linear_before_surrogate && idx < linear_count {
                    continue;
                }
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
            surrogate_cuts_added,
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

struct UnitCap {
    vars: Vec<PropNodeId>,
    cap: i128,
}

struct BiEpochDemand {
    vars_a: Vec<PropNodeId>,
    vars_b: Vec<PropNodeId>,
    req: i128,
}

#[derive(Clone, Copy)]
struct CapCandidate {
    cap_idx: usize,
    overlap: usize,
    cap: i128,
}

struct CoverScratch {
    owner_stamp: Vec<u32>,
    owner_cap: Vec<usize>,
    cur_owner_stamp: u32,
    selected_caps: Vec<usize>,
}

impl CoverScratch {
    fn new(num_base_vars: usize) -> Self {
        Self {
            owner_stamp: vec![0; num_base_vars],
            owner_cap: vec![0; num_base_vars],
            cur_owner_stamp: 0,
            selected_caps: Vec::new(),
        }
    }
}

struct SurrogateScratch {
    target_stamp: Vec<u32>,
    cur_target_stamp: u32,
    cap_overlap: Vec<usize>,
    touched_caps: Vec<usize>,
    candidates: Vec<CapCandidate>,
}

impl SurrogateScratch {
    fn new(num_base_vars: usize, max_epoch_caps: usize) -> Self {
        Self {
            target_stamp: vec![0; num_base_vars],
            cur_target_stamp: 0,
            cap_overlap: vec![0; max_epoch_caps],
            touched_caps: Vec::new(),
            candidates: Vec::new(),
        }
    }
}

#[inline]
fn next_stamp(stamp: &mut u32, arr: &mut [u32]) -> u32 {
    *stamp = stamp.wrapping_add(1);
    if *stamp == 0 {
        arr.fill(0);
        *stamp = 1;
    }
    *stamp
}

#[inline]
fn is_base_bool(node: PropNodeId, num_base_vars: usize, init_lb: &[i64], init_ub: &[i64]) -> bool {
    let idx = node.index();
    idx < num_base_vars && init_lb[idx] >= 0 && init_ub[idx] <= 1 && init_lb[idx] <= init_ub[idx]
}

fn dsu_find(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}

fn dsu_union(parent: &mut [usize], a: usize, b: usize) {
    let ra = dsu_find(parent, a);
    let rb = dsu_find(parent, b);
    if ra != rb {
        let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
        parent[hi] = lo;
    }
}

/// Insert or tighten a canonical linear inequality `sum (v, coeff) <= rhs` in
/// `linear_dedup` / `linear_list`. Returns `true` iff a new cut was inserted or
/// an existing constraint's `rhs` was strictly tightened.
fn insert_linear_cut(
    terms: LinTerms,
    rhs: i128,
    linear_dedup: &mut HashMap<LinTerms, usize>,
    linear_list: &mut Vec<(LinTerms, i128)>,
) -> bool {
    debug_assert!(terms.len() >= 2);
    debug_assert!(terms.windows(2).all(|w| w[0].0 < w[1].0));
    if let Some(&idx) = linear_dedup.get(&terms) {
        if rhs < linear_list[idx].1 {
            linear_list[idx].1 = rhs;
            true
        } else {
            false
        }
    } else {
        let idx = linear_list.len();
        linear_dedup.insert(terms.clone(), idx);
        linear_list.push((terms, rhs));
        true
    }
}

/// Greedily select a pairwise-disjoint subset of `epoch_caps` covering `target_vars`.
///
/// Returns the active owner stamp `o_stamp` such that `v` is covered iff
/// `cover.owner_stamp[v.index()] == o_stamp`, in which case
/// `cover.owner_cap[v.index()]` indexes into `cover.selected_caps`.
fn select_disjoint_cover(
    target_vars: &[PropNodeId],
    epoch_caps: &[UnitCap],
    var_unit_caps: &[Vec<usize>],
    scratch: &mut SurrogateScratch,
    cover: &mut CoverScratch,
) -> u32 {
    cover.selected_caps.clear();
    let o_stamp = next_stamp(&mut cover.cur_owner_stamp, &mut cover.owner_stamp);
    if target_vars.is_empty() || epoch_caps.is_empty() {
        return o_stamp;
    }

    let t_stamp = next_stamp(&mut scratch.cur_target_stamp, &mut scratch.target_stamp);
    scratch.touched_caps.clear();

    for &v in target_vars {
        let idx = v.index();
        if scratch.target_stamp[idx] == t_stamp {
            continue;
        }
        scratch.target_stamp[idx] = t_stamp;
        for &cap_idx in &var_unit_caps[idx] {
            if scratch.cap_overlap[cap_idx] == 0 {
                scratch.touched_caps.push(cap_idx);
            }
            scratch.cap_overlap[cap_idx] += 1;
        }
    }

    scratch.candidates.clear();
    for &cap_idx in &scratch.touched_caps {
        let overlap = scratch.cap_overlap[cap_idx];
        scratch.cap_overlap[cap_idx] = 0;
        scratch.candidates.push(CapCandidate {
            cap_idx,
            overlap,
            cap: epoch_caps[cap_idx].cap,
        });
    }

    // Exact, deterministic total order in u128: lowest `cap / overlap` ratio first,
    // tie-broken by highest overlap, then lowest `cap_idx`.
    scratch.candidates.sort_by(|a, b| {
        debug_assert!(a.cap >= 0 && b.cap >= 0);
        let lhs = (a.cap as u128).saturating_mul(b.overlap as u128);
        let rhs = (b.cap as u128).saturating_mul(a.overlap as u128);
        lhs.cmp(&rhs)
            .then_with(|| b.overlap.cmp(&a.overlap))
            .then_with(|| a.cap_idx.cmp(&b.cap_idx))
    });

    for cand in &scratch.candidates {
        let vars = &epoch_caps[cand.cap_idx].vars;
        // Check disjointness over the FULL support `S_j`, not just `S_j ∩ T`.
        if vars
            .iter()
            .any(|&v| cover.owner_stamp[v.index()] == o_stamp)
        {
            continue;
        }
        let local_id = cover.selected_caps.len();
        cover.selected_caps.push(cand.cap_idx);
        for &v in vars {
            let idx = v.index();
            cover.owner_stamp[idx] = o_stamp;
            cover.owner_cap[idx] = local_id;
        }
    }

    o_stamp
}

/// Detect inter-epoch surrogate capacity cuts (sound presolve) between bi-epoch
/// unit Boolean demands and pairwise-disjoint unit Boolean capacities.
///
/// Returns the number of cuts inserted or tightened in `linear_list`.
fn generate_surrogate_capacity_cuts(
    num_epochs: usize,
    var_epoch: &[usize],
    init_lb: &[i64],
    init_ub: &[i64],
    linear_dedup: &mut HashMap<LinTerms, usize>,
    linear_list: &mut Vec<(LinTerms, i128)>,
    root_infeasible: &mut bool,
) -> usize {
    let num_base_vars = var_epoch.len();
    if num_base_vars == 0 || num_epochs < 2 {
        return 0;
    }

    // Phase 1: Classify unconditional constraints from `linear_list`.
    let mut caps_by_epoch: Vec<Vec<UnitCap>> = (0..num_epochs).map(|_| Vec::new()).collect();
    let mut demands: Vec<BiEpochDemand> = Vec::new();
    let mut demands_by_pair: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();

    for (terms, rhs) in linear_list.iter() {
        if terms.len() < 2 {
            continue;
        }
        let first_coeff = terms[0].1;
        if first_coeff != 1 && first_coeff != -1 {
            continue;
        }
        if !terms
            .iter()
            .all(|&(v, c)| c == first_coeff && is_base_bool(v, num_base_vars, init_lb, init_ub))
        {
            continue;
        }

        if first_coeff == 1 {
            let mut fixed_ones = 0i128;
            let mut single_epoch: Option<usize> = None;
            let mut multi_epoch = false;
            let mut free_vars: Vec<PropNodeId> = Vec::new();

            for &(v, _) in terms {
                let idx = v.index();
                if init_lb[idx] == 1 {
                    fixed_ones += 1;
                } else if init_ub[idx] == 0 {
                    // Fixed to 0: no contribution.
                } else {
                    debug_assert!(init_lb[idx] == 0 && init_ub[idx] == 1);
                    let ep = var_epoch[idx];
                    match single_epoch {
                        None => single_epoch = Some(ep),
                        Some(e) if e != ep => multi_epoch = true,
                        Some(_) => {}
                    }
                    free_vars.push(v);
                }
            }

            let Some(cap) = rhs.checked_sub(fixed_ones) else {
                continue;
            };
            if cap < 0 {
                *root_infeasible = true;
                return 0;
            }
            if !multi_epoch
                && let Some(ep) = single_epoch
                && cap < free_vars.len() as i128
            {
                caps_by_epoch[ep].push(UnitCap {
                    vars: free_vars,
                    cap,
                });
            }
        } else {
            // first_coeff == -1: sum(-1 * v) <= rhs  <=>  sum(v) >= -rhs
            let mut fixed_ones = 0i128;
            let mut ep1: Option<usize> = None;
            let mut ep2: Option<usize> = None;
            let mut too_many_epochs = false;
            let mut total_free = 0usize;
            let mut vars_1: Vec<PropNodeId> = Vec::new();
            let mut vars_2: Vec<PropNodeId> = Vec::new();

            for &(v, _) in terms {
                let idx = v.index();
                if init_lb[idx] == 1 {
                    fixed_ones += 1;
                } else if init_ub[idx] == 0 {
                    // Fixed to 0: cannot contribute.
                } else {
                    debug_assert!(init_lb[idx] == 0 && init_ub[idx] == 1);
                    total_free += 1;
                    let ep = var_epoch[idx];
                    if ep1.is_none() || ep1 == Some(ep) {
                        ep1 = Some(ep);
                        vars_1.push(v);
                    } else if ep2.is_none() || ep2 == Some(ep) {
                        ep2 = Some(ep);
                        vars_2.push(v);
                    } else {
                        too_many_epochs = true;
                    }
                }
            }

            let Some(req) = rhs.checked_neg().and_then(|r| r.checked_sub(fixed_ones)) else {
                continue;
            };
            if req > total_free as i128 {
                *root_infeasible = true;
                return 0;
            }
            if req >= 1
                && !too_many_epochs
                && let (Some(e1), Some(e2)) = (ep1, ep2)
            {
                let (e_a, e_b, vars_a, vars_b) = if e1 < e2 {
                    (e1, e2, vars_1, vars_2)
                } else {
                    (e2, e1, vars_2, vars_1)
                };
                debug_assert!(!vars_a.is_empty() && !vars_b.is_empty());
                let dem_idx = demands.len();
                demands.push(BiEpochDemand {
                    vars_a,
                    vars_b,
                    req,
                });
                demands_by_pair.entry((e_a, e_b)).or_default().push(dem_idx);
            }
        }
    }

    if demands_by_pair.is_empty() {
        return 0;
    }

    // Phase 2: Build variable -> unit-cap incidence index and allocate reusable scratch.
    let mut var_unit_caps: Vec<Vec<usize>> = vec![Vec::new(); num_base_vars];
    let mut max_epoch_caps = 0usize;
    for epoch_caps in &caps_by_epoch {
        max_epoch_caps = max_epoch_caps.max(epoch_caps.len());
        for (cap_idx, uc) in epoch_caps.iter().enumerate() {
            for &v in &uc.vars {
                var_unit_caps[v.index()].push(cap_idx);
            }
        }
    }
    if max_epoch_caps == 0 {
        return 0;
    }

    let mut scratch = SurrogateScratch::new(num_base_vars, max_epoch_caps);
    let mut cover_b = CoverScratch::new(num_base_vars);
    let mut cover_a = CoverScratch::new(num_base_vars);

    let mut dem_used_stamp = vec![0u32; num_base_vars];
    let mut cur_dem_used_stamp = 0u32;
    let mut cap_b_seen_stamp = vec![0u32; max_epoch_caps];
    let mut cur_cap_b_seen_stamp = 0u32;

    let mut union_b: Vec<PropNodeId> = Vec::new();
    let mut accepted_demands: Vec<usize> = Vec::new();
    let mut cap_first_dem: Vec<Option<usize>> = Vec::new();
    let mut dsu_parent: Vec<usize> = Vec::new();
    let mut root_to_comp: Vec<Option<usize>> = Vec::new();
    let mut comps: Vec<Vec<usize>> = Vec::new();
    let mut u_a: Vec<PropNodeId> = Vec::new();
    let mut u_b: Vec<PropNodeId> = Vec::new();

    let mut emitted = 0usize;

    // Phase 4: Process each epoch pair `(e_a, e_b)` in deterministic BTreeMap order.
    for (&(e_a, e_b), pair_demands) in &demands_by_pair {
        if pair_demands.len() < 2 || caps_by_epoch[e_b].is_empty() {
            continue;
        }

        union_b.clear();
        for &dem_idx in pair_demands {
            union_b.extend_from_slice(&demands[dem_idx].vars_b);
        }

        let b_stamp = select_disjoint_cover(
            &union_b,
            &caps_by_epoch[e_b],
            &var_unit_caps,
            &mut scratch,
            &mut cover_b,
        );
        if cover_b.selected_caps.is_empty() {
            continue;
        }

        // Select maximal deterministic subset of demands whose `vars_b` are 100% covered
        // by `cover_b` and whose `vars_a ∪ vars_b` are pairwise disjoint.
        accepted_demands.clear();
        let d_stamp = next_stamp(&mut cur_dem_used_stamp, &mut dem_used_stamp);
        for &dem_idx in pair_demands {
            let dem = &demands[dem_idx];
            if !dem
                .vars_b
                .iter()
                .all(|&v| cover_b.owner_stamp[v.index()] == b_stamp)
            {
                continue;
            }
            if dem
                .vars_a
                .iter()
                .chain(dem.vars_b.iter())
                .any(|&v| dem_used_stamp[v.index()] == d_stamp)
            {
                continue;
            }
            for &v in dem.vars_a.iter().chain(dem.vars_b.iter()) {
                dem_used_stamp[v.index()] = d_stamp;
            }
            accepted_demands.push(dem_idx);
        }
        if accepted_demands.len() < 2 {
            continue;
        }

        // DSU connected components on bipartite graph `(accepted_demands, cover_b.selected_caps)`.
        let n_acc = accepted_demands.len();
        dsu_parent.clear();
        dsu_parent.extend(0..n_acc);

        cap_first_dem.clear();
        cap_first_dem.resize(cover_b.selected_caps.len(), None);

        for (local_i, &dem_idx) in accepted_demands.iter().enumerate() {
            for &v in &demands[dem_idx].vars_b {
                debug_assert_eq!(cover_b.owner_stamp[v.index()], b_stamp);
                let local_cap = cover_b.owner_cap[v.index()];
                if let Some(prev_i) = cap_first_dem[local_cap] {
                    dsu_union(&mut dsu_parent, prev_i, local_i);
                } else {
                    cap_first_dem[local_cap] = Some(local_i);
                }
            }
        }

        // Group accepted demands by DSU root in deterministic ascending root order.
        root_to_comp.clear();
        root_to_comp.resize(n_acc, None);
        for comp in &mut comps {
            comp.clear();
        }
        let mut num_comps = 0usize;
        for (local_i, &dem_idx) in accepted_demands.iter().enumerate() {
            let root = dsu_find(&mut dsu_parent, local_i);
            let comp_id = match root_to_comp[root] {
                Some(id) => id,
                None => {
                    let id = num_comps;
                    num_comps += 1;
                    root_to_comp[root] = Some(id);
                    if comps.len() < num_comps {
                        comps.push(Vec::new());
                    }
                    id
                }
            };
            comps[comp_id].push(dem_idx);
        }

        // Emit surrogate cuts per connected component with at least 2 demands.
        for comp_demands in &comps[..num_comps] {
            if comp_demands.len() < 2 {
                continue;
            }
            u_a.clear();
            u_b.clear();
            let mut req_sum: i128 = 0;
            let mut cap_b_sum: i128 = 0;
            let mut overflowed = false;
            let cb_stamp = next_stamp(&mut cur_cap_b_seen_stamp, &mut cap_b_seen_stamp);

            for &dem_idx in comp_demands {
                let dem = &demands[dem_idx];
                match req_sum.checked_add(dem.req) {
                    Some(s) => req_sum = s,
                    None => {
                        overflowed = true;
                        break;
                    }
                }
                u_a.extend_from_slice(&dem.vars_a);
                u_b.extend_from_slice(&dem.vars_b);
                for &v in &dem.vars_b {
                    let local_cap = cover_b.owner_cap[v.index()];
                    if cap_b_seen_stamp[local_cap] != cb_stamp {
                        cap_b_seen_stamp[local_cap] = cb_stamp;
                        let orig_cap_idx = cover_b.selected_caps[local_cap];
                        match cap_b_sum.checked_add(caps_by_epoch[e_b][orig_cap_idx].cap) {
                            Some(s) => cap_b_sum = s,
                            None => {
                                overflowed = true;
                                break;
                            }
                        }
                    }
                }
                if overflowed {
                    break;
                }
            }
            if overflowed {
                continue;
            }

            u_a.sort_unstable();
            u_b.sort_unstable();
            debug_assert!(u_a.len() >= 2 && u_b.len() >= 2);
            debug_assert!(u_a.windows(2).all(|w| w[0] < w[1]));
            debug_assert!(u_b.windows(2).all(|w| w[0] < w[1]));
            debug_assert!(
                u_b.iter()
                    .all(|&v| cover_b.owner_stamp[v.index()] == b_stamp)
            );

            // Cut 1 check: lower bound on `e_a` (`need_a = req_sum - cap_b_sum`).
            let need_a_opt = if req_sum > cap_b_sum {
                req_sum.checked_sub(cap_b_sum)
            } else {
                None
            };
            if let Some(need_a) = need_a_opt {
                debug_assert!(need_a >= 1);
                if (u_a.len() as i128) < need_a {
                    *root_infeasible = true;
                    return emitted;
                }
            }

            // Symmetric cover on `e_a` using separate `cover_a` (never overwriting `cover_b`).
            let mut need_b_opt: Option<i128> = None;
            let mut cap_a_opt: Option<(i128, usize)> = None;
            if !caps_by_epoch[e_a].is_empty() {
                let a_stamp = select_disjoint_cover(
                    &u_a,
                    &caps_by_epoch[e_a],
                    &var_unit_caps,
                    &mut scratch,
                    &mut cover_a,
                );
                if u_a
                    .iter()
                    .all(|&v| cover_a.owner_stamp[v.index()] == a_stamp)
                {
                    let mut cap_a_sum: i128 = 0;
                    let mut a_overflow = false;
                    for &orig_cap_idx in &cover_a.selected_caps {
                        match cap_a_sum.checked_add(caps_by_epoch[e_a][orig_cap_idx].cap) {
                            Some(s) => cap_a_sum = s,
                            None => {
                                a_overflow = true;
                                break;
                            }
                        }
                    }
                    if !a_overflow {
                        if cap_a_sum
                            .checked_add(cap_b_sum)
                            .is_some_and(|cap_tot| req_sum > cap_tot)
                        {
                            *root_infeasible = true;
                            return emitted;
                        }
                        if req_sum > cap_a_sum
                            && let Some(need_b) = req_sum.checked_sub(cap_a_sum)
                        {
                            debug_assert!(need_b >= 1);
                            if (u_b.len() as i128) < need_b {
                                *root_infeasible = true;
                                return emitted;
                            }
                            need_b_opt = Some(need_b);
                        }
                        cap_a_opt = Some((cap_a_sum, cover_a.selected_caps.len()));
                    }
                }
            }

            // Emit Cut 1: e_a lower bound `sum_{v in u_a} (-1) * v <= -need_a`.
            if let Some(need_a) = need_a_opt
                && u_a.len() <= MAX_SURROGATE_TERMS
                && emitted < MAX_SURROGATE_CUTS
                && let Some(neg_need_a) = need_a.checked_neg()
            {
                let terms: LinTerms = u_a.iter().map(|&v| (v, -1)).collect();
                if insert_linear_cut(terms, neg_need_a, linear_dedup, linear_list) {
                    emitted += 1;
                }
            }

            // Emit Cut 2: e_b lower bound `sum_{v in u_b} (-1) * v <= -need_b`.
            if let Some(need_b) = need_b_opt
                && u_b.len() <= MAX_SURROGATE_TERMS
                && emitted < MAX_SURROGATE_CUTS
                && let Some(neg_need_b) = need_b.checked_neg()
            {
                let terms: LinTerms = u_b.iter().map(|&v| (v, -1)).collect();
                if insert_linear_cut(terms, neg_need_b, linear_dedup, linear_list) {
                    emitted += 1;
                }
            }

            // Emit Cut 3: e_a aggregated upper bound `sum_{v in u_a} (+1) * v <= cap_a_sum`.
            if let Some((cap_a_sum, num_caps_a)) = cap_a_opt
                && num_caps_a >= 2
                && cap_a_sum < u_a.len() as i128
                && u_a.len() <= MAX_SURROGATE_TERMS
                && emitted < MAX_SURROGATE_CUTS
            {
                let terms: LinTerms = u_a.iter().map(|&v| (v, 1)).collect();
                if insert_linear_cut(terms, cap_a_sum, linear_dedup, linear_list) {
                    emitted += 1;
                }
            }
        }
    }

    emitted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HeuristicSolver;
    use crate::propagator::Propagator;
    use crate::rng::Prng;
    use crate::types::{CancelToken, Epoch, HeuristicConfig, SolveStatus};
    use collomatique_model_ir::{CompiledEvaluator, IrBuilder, ObjectiveWeight, VarKind};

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

    /// Helper: find an unconditional compiled constraint matching exact sorted `terms`.
    fn find_uncond_constraint(
        compiled: &CompiledProblem,
        expected_terms: &[(PropNodeId, i128)],
    ) -> Option<(ConstraintIdx, i128)> {
        for idx in 0..compiled.num_constraints() {
            let c_idx = ConstraintIdx::new(idx as u32);
            let cc = compiled.constraints[idx];
            if cc.cond.is_none() && compiled.constraint_terms(c_idx) == expected_terms {
                return Some((c_idx, cc.rhs));
            }
        }
        None
    }

    #[test]
    fn surrogate_cuts_11_groups_6_slots_emits_exact_floor_and_cap_cuts() {
        let num_groups = 11usize;
        let num_slots = 6usize;

        let mut b: IrBuilder<(usize, usize, usize), String, String> = IrBuilder::new();
        let mut vars: Vec<Vec<Vec<BaseVarId>>> = Vec::with_capacity(2);
        let mut ep0_vars = Vec::with_capacity(num_groups * num_slots);
        let mut ep1_vars = Vec::with_capacity(num_groups * num_slots);

        for w in 0..2 {
            let mut week_vars = Vec::with_capacity(num_groups);
            for g in 0..num_groups {
                let mut group_vars = Vec::with_capacity(num_slots);
                for s in 0..num_slots {
                    let v = b.declare_base_var((w, g, s), VarKind::Bool).unwrap();
                    group_vars.push(v);
                    if w == 0 {
                        ep0_vars.push(v);
                    } else {
                        ep1_vars.push(v);
                    }
                }
                week_vars.push(group_vars);
            }
            vars.push(week_vars);
        }

        // Each group must pass at least once over the 2-week block: sum_{w,s} x[w][g][s] >= 1.
        for g in 0..num_groups {
            let mut terms = Vec::with_capacity(2 * num_slots);
            for week_vars in &vars {
                for &v in &week_vars[g] {
                    terms.push((NodeId::Base(v), 1));
                }
            }
            let expr = b.lin_expr(terms, 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::geq(expr, 1)),
                format!("g{g}"),
            );
        }

        // Each slot in each week accepts at most 1 group: sum_g x[w][g][s] <= 1.
        for (w, week_vars) in vars.iter().enumerate() {
            for s in 0..num_slots {
                let terms: Vec<_> = week_vars
                    .iter()
                    .map(|group_vars| (NodeId::Base(group_vars[s]), 1))
                    .collect();
                let expr = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::leq(expr, 1)),
                    format!("cap_w{w}_s{s}"),
                );
            }
        }

        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "W0".into(),
                    vars: ep0_vars.clone(),
                    visual_week: Some(0),
                },
                Epoch {
                    label: "W1".into(),
                    vars: ep1_vars.clone(),
                    visual_week: Some(1),
                },
            ],
        };

        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        assert!(!compiled.root_infeasible);
        assert_eq!(compiled.surrogate_cuts_added, 3);

        let mut w0_neg: Vec<(PropNodeId, i128)> = ep0_vars
            .iter()
            .map(|&v| (PropNodeId::new(v.as_u32()), -1))
            .collect();
        w0_neg.sort_unstable_by_key(|&(n, _)| n);

        let mut w1_neg: Vec<(PropNodeId, i128)> = ep1_vars
            .iter()
            .map(|&v| (PropNodeId::new(v.as_u32()), -1))
            .collect();
        w1_neg.sort_unstable_by_key(|&(n, _)| n);

        let mut w0_pos: Vec<(PropNodeId, i128)> = ep0_vars
            .iter()
            .map(|&v| (PropNodeId::new(v.as_u32()), 1))
            .collect();
        w0_pos.sort_unstable_by_key(|&(n, _)| n);

        // Cut 1: sum_{W0} x >= 5  <=>  sum_{W0} (-x) <= -5
        let (c1, rhs1) = find_uncond_constraint(&compiled, &w0_neg).expect("missing W0 floor cut");
        assert_eq!(rhs1, -5);
        assert_eq!(compiled.constraint_max_epoch[c1.index()], 0);
        assert!(!compiled.epoch_demand_constraints(0).contains(&c1));

        // Cut 2: sum_{W1} x >= 5  <=>  sum_{W1} (-x) <= -5
        let (c2, rhs2) = find_uncond_constraint(&compiled, &w1_neg).expect("missing W1 floor cut");
        assert_eq!(rhs2, -5);
        assert_eq!(compiled.constraint_max_epoch[c2.index()], 1);
        assert!(!compiled.epoch_demand_constraints(1).contains(&c2));

        // Cut 3: sum_{W0} x <= 6
        let (c3, rhs3) = find_uncond_constraint(&compiled, &w0_pos).expect("missing W0 cap cut");
        assert_eq!(rhs3, 6);
        assert_eq!(compiled.constraint_max_epoch[c3.index()], 0);

        // Verify early propagation purely inside W0 (without touching any W1 variable!):
        let mut prop = Propagator::new(&compiled);
        prop.propagate_root(&compiled).unwrap();

        // Scenario A: leave 5 variables on 5 distinct slots free (x[0][g][g] for g=0..5),
        // set all other 61 W0 variables to 0 -> Cut 1 immediately forces those 5 variables to 1!
        prop.push_level();
        for (g, group_vars) in vars[0].iter().enumerate() {
            for (s, &v) in group_vars.iter().enumerate() {
                if g < 5 && s == g {
                    continue;
                }
                let node = PropNodeId::new(v.as_u32());
                prop.assign_and_propagate(&compiled, node, 0).unwrap();
            }
        }
        for (g, group_vars) in vars[0].iter().enumerate().take(5) {
            let node = PropNodeId::new(group_vars[g].as_u32());
            assert_eq!(
                (prop.state.lb[node.index()], prop.state.ub[node.index()]),
                (1, 1),
                "Cut 1 should force remaining W0 variable x[0][{g}][{g}] = 1"
            );
        }
        prop.undo_to_level(&compiled, 0);

        // Scenario B: leave only 4 variables free in W0 (set 62 W0 variables to 0)
        // -> Cut 1 triggers immediate conflict inside W0 before any W1 variable is touched!
        prop.push_level();
        let mut saw_conflict = false;
        'outer: for (g, group_vars) in vars[0].iter().enumerate() {
            for (s, &v) in group_vars.iter().enumerate() {
                if g < 4 && s == g {
                    continue;
                }
                let node = PropNodeId::new(v.as_u32());
                if prop.assign_and_propagate(&compiled, node, 0).is_err() {
                    saw_conflict = true;
                    break 'outer;
                }
            }
        }
        assert!(
            saw_conflict,
            "Cut 1 must detect W0 under-capacity conflict without assigning W1"
        );
    }

    #[test]
    fn surrogate_cuts_detects_root_infeasible_pigeonhole() {
        // Part A: 13 groups x 6 slots x 2 weeks => req_sum = 13 > cap_a_sum + cap_b_sum = 12.
        let num_groups = 13usize;
        let num_slots = 6usize;

        let mut b: IrBuilder<(usize, usize, usize), String, String> = IrBuilder::new();
        let mut vars: Vec<Vec<Vec<BaseVarId>>> = Vec::with_capacity(2);
        let mut ep0_vars = Vec::new();
        let mut ep1_vars = Vec::new();

        for w in 0..2 {
            let mut week_vars = Vec::with_capacity(num_groups);
            for g in 0..num_groups {
                let mut group_vars = Vec::with_capacity(num_slots);
                for s in 0..num_slots {
                    let v = b.declare_base_var((w, g, s), VarKind::Bool).unwrap();
                    group_vars.push(v);
                    if w == 0 {
                        ep0_vars.push(v);
                    } else {
                        ep1_vars.push(v);
                    }
                }
                week_vars.push(group_vars);
            }
            vars.push(week_vars);
        }

        for g in 0..num_groups {
            let mut terms = Vec::with_capacity(2 * num_slots);
            for week_vars in &vars {
                for &v in &week_vars[g] {
                    terms.push((NodeId::Base(v), 1));
                }
            }
            let expr = b.lin_expr(terms, 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::geq(expr, 1)),
                format!("g{g}"),
            );
        }

        for (w, week_vars) in vars.iter().enumerate() {
            for s in 0..num_slots {
                let terms: Vec<_> = week_vars
                    .iter()
                    .map(|group_vars| (NodeId::Base(group_vars[s]), 1))
                    .collect();
                let expr = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::leq(expr, 1)),
                    format!("cap_w{w}_s{s}"),
                );
            }
        }

        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "W0".into(),
                    vars: ep0_vars,
                    visual_week: Some(0),
                },
                Epoch {
                    label: "W1".into(),
                    vars: ep1_vars,
                    visual_week: Some(1),
                },
            ],
        };

        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        assert!(compiled.root_infeasible);

        let outcome = HeuristicSolver::solve(
            &model,
            &plan,
            &HeuristicConfig::default(),
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, SolveStatus::Infeasible);
        assert!(outcome.best_solution.is_none());
        assert_eq!(outcome.stats.nodes, 0);

        // Part B: `(u_a.len() as i128) < need_a` without any capacities on E0.
        // 3 groups, each has 1 var in E0 and 2 vars in E1, demand >= 2 (req_sum = 6).
        // E1 has 2 disjoint caps of 1 (cap_b_sum = 2) => need_a = 4 > u_a.len() = 3.
        let mut b2: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let a0 = b2.declare_base_var("a0", VarKind::Bool).unwrap();
        let a1 = b2.declare_base_var("a1", VarKind::Bool).unwrap();
        let a2 = b2.declare_base_var("a2", VarKind::Bool).unwrap();
        let b00 = b2.declare_base_var("b00", VarKind::Bool).unwrap();
        let b01 = b2.declare_base_var("b01", VarKind::Bool).unwrap();
        let b10 = b2.declare_base_var("b10", VarKind::Bool).unwrap();
        let b11 = b2.declare_base_var("b11", VarKind::Bool).unwrap();
        let b20 = b2.declare_base_var("b20", VarKind::Bool).unwrap();
        let b21 = b2.declare_base_var("b21", VarKind::Bool).unwrap();

        for (tag, a, x, y) in [
            ("d0", a0, b00, b01),
            ("d1", a1, b10, b11),
            ("d2", a2, b20, b21),
        ] {
            let e = b2.lin_expr(
                [
                    (NodeId::Base(a), 1),
                    (NodeId::Base(x), 1),
                    (NodeId::Base(y), 1),
                ],
                0,
            );
            b2.add_constraint(ConstraintExpr::Linear(LinPred::geq(e, 2)), tag);
        }
        let c_s0 = b2.lin_expr(
            [
                (NodeId::Base(b00), 1),
                (NodeId::Base(b10), 1),
                (NodeId::Base(b20), 1),
            ],
            0,
        );
        let c_s1 = b2.lin_expr(
            [
                (NodeId::Base(b01), 1),
                (NodeId::Base(b11), 1),
                (NodeId::Base(b21), 1),
            ],
            0,
        );
        b2.add_constraint(ConstraintExpr::Linear(LinPred::leq(c_s0, 1)), "cs0");
        b2.add_constraint(ConstraintExpr::Linear(LinPred::leq(c_s1, 1)), "cs1");

        let model2 = b2.build().unwrap();
        let plan2 = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "E0".into(),
                    vars: vec![a0, a1, a2],
                    visual_week: Some(0),
                },
                Epoch {
                    label: "E1".into(),
                    vars: vec![b00, b01, b10, b11, b20, b21],
                    visual_week: Some(1),
                },
            ],
        };
        let compiled2 = CompiledProblem::compile(&model2, &plan2).unwrap();
        assert!(compiled2.root_infeasible);
    }

    #[test]
    fn surrogate_cuts_separates_independent_components() {
        // Two independent components sharing the same 2 epochs:
        // Comp 1: 5 groups x 3 slots per epoch => 15 vars/epoch, R=5, C_A=3, C_B=3 => need_a=2, need_b=2, cap_a=3
        // Comp 2: 7 groups x 4 slots per epoch => 28 vars/epoch, R=7, C_A=4, C_B=4 => need_a=3, need_b=3, cap_a=4
        let mut b: IrBuilder<(usize, usize, usize, usize), String, String> = IrBuilder::new();
        let mut ep0_vars = Vec::new();
        let mut ep1_vars = Vec::new();

        let mut comp_vars: [Vec<Vec<BaseVarId>>; 2] = [vec![Vec::new(); 2], vec![Vec::new(); 2]];

        for (comp_id, (num_groups, num_slots)) in
            [(5usize, 3usize), (7usize, 4usize)].into_iter().enumerate()
        {
            let mut grid: Vec<Vec<Vec<BaseVarId>>> = Vec::with_capacity(2);
            for (w, comp_w) in comp_vars[comp_id].iter_mut().enumerate() {
                let mut week_vars = Vec::with_capacity(num_groups);
                for g in 0..num_groups {
                    let mut group_vars = Vec::with_capacity(num_slots);
                    for s in 0..num_slots {
                        let v = b
                            .declare_base_var((comp_id, w, g, s), VarKind::Bool)
                            .unwrap();
                        group_vars.push(v);
                        comp_w.push(v);
                        if w == 0 {
                            ep0_vars.push(v);
                        } else {
                            ep1_vars.push(v);
                        }
                    }
                    week_vars.push(group_vars);
                }
                grid.push(week_vars);
            }
            for g in 0..num_groups {
                let mut terms = Vec::with_capacity(2 * num_slots);
                for week_vars in &grid {
                    for &v in &week_vars[g] {
                        terms.push((NodeId::Base(v), 1));
                    }
                }
                let expr = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::geq(expr, 1)),
                    format!("c{comp_id}_g{g}"),
                );
            }
            for (w, week_vars) in grid.iter().enumerate() {
                for s in 0..num_slots {
                    let terms: Vec<_> = week_vars
                        .iter()
                        .map(|group_vars| (NodeId::Base(group_vars[s]), 1))
                        .collect();
                    let expr = b.lin_expr(terms, 0);
                    b.add_constraint(
                        ConstraintExpr::Linear(LinPred::leq(expr, 1)),
                        format!("c{comp_id}_w{w}_s{s}"),
                    );
                }
            }
        }

        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "W0".into(),
                    vars: ep0_vars,
                    visual_week: Some(0),
                },
                Epoch {
                    label: "W1".into(),
                    vars: ep1_vars,
                    visual_week: Some(1),
                },
            ],
        };

        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        assert!(!compiled.root_infeasible);
        assert_eq!(compiled.surrogate_cuts_added, 6);

        // Verify each component has its own exact cuts and NO merged 43-term cut exists.
        for idx in 0..compiled.num_constraints() {
            assert_ne!(
                compiled.constraints[idx].terms_len, 43,
                "independent components must not be merged into one cut"
            );
        }

        for (comp_id, (expected_need, expected_cap)) in
            [(2i128, 3i128), (3i128, 4i128)].into_iter().enumerate()
        {
            let mut w0_neg: Vec<(PropNodeId, i128)> = comp_vars[comp_id][0]
                .iter()
                .map(|&v| (PropNodeId::new(v.as_u32()), -1))
                .collect();
            w0_neg.sort_unstable_by_key(|&(n, _)| n);

            let mut w1_neg: Vec<(PropNodeId, i128)> = comp_vars[comp_id][1]
                .iter()
                .map(|&v| (PropNodeId::new(v.as_u32()), -1))
                .collect();
            w1_neg.sort_unstable_by_key(|&(n, _)| n);

            let mut w0_pos: Vec<(PropNodeId, i128)> = comp_vars[comp_id][0]
                .iter()
                .map(|&v| (PropNodeId::new(v.as_u32()), 1))
                .collect();
            w0_pos.sort_unstable_by_key(|&(n, _)| n);

            let (_, r1) =
                find_uncond_constraint(&compiled, &w0_neg).expect("missing component W0 floor cut");
            assert_eq!(r1, -expected_need);

            let (_, r2) =
                find_uncond_constraint(&compiled, &w1_neg).expect("missing component W1 floor cut");
            assert_eq!(r2, -expected_need);

            let (_, r3) =
                find_uncond_constraint(&compiled, &w0_pos).expect("missing component W0 cap cut");
            assert_eq!(r3, expected_cap);
        }
    }

    #[test]
    fn surrogate_cuts_ignores_overlapping_capacities_safely() {
        // Subtest A: capacities overlap INSIDE target set T = {b0, b1, b2}.
        // Demands: a0+b0 >= 1, a1+b1 >= 1, a2+b2 >= 1.
        // Overlapping caps in E1: b0+b1 <= 1 and b1+b2 <= 1.
        // Greedy cover accepts only b0+b1 <= 1 (b2 remains uncovered), so only {d0, d1}
        // are accepted => Cut 1: a0 + a1 >= 1 (NOT an unsound cut involving a2).
        {
            let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
            let a0 = b.declare_base_var("a0", VarKind::Bool).unwrap();
            let a1 = b.declare_base_var("a1", VarKind::Bool).unwrap();
            let a2 = b.declare_base_var("a2", VarKind::Bool).unwrap();
            let b0 = b.declare_base_var("b0", VarKind::Bool).unwrap();
            let b1 = b.declare_base_var("b1", VarKind::Bool).unwrap();
            let b2 = b.declare_base_var("b2", VarKind::Bool).unwrap();

            for (tag, a, bv) in [("d0", a0, b0), ("d1", a1, b1), ("d2", a2, b2)] {
                let e = b.lin_expr([(NodeId::Base(a), 1), (NodeId::Base(bv), 1)], 0);
                b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e, 1)), tag);
            }
            let c01 = b.lin_expr([(NodeId::Base(b0), 1), (NodeId::Base(b1), 1)], 0);
            let c12 = b.lin_expr([(NodeId::Base(b1), 1), (NodeId::Base(b2), 1)], 0);
            b.add_constraint(ConstraintExpr::Linear(LinPred::leq(c01, 1)), "c01");
            b.add_constraint(ConstraintExpr::Linear(LinPred::leq(c12, 1)), "c12");

            let model = b.build().unwrap();
            let plan = EpochPlan {
                epochs: vec![
                    Epoch {
                        label: "E0".into(),
                        vars: vec![a0, a1, a2],
                        visual_week: Some(0),
                    },
                    Epoch {
                        label: "E1".into(),
                        vars: vec![b0, b1, b2],
                        visual_week: Some(1),
                    },
                ],
            };
            let compiled = CompiledProblem::compile(&model, &plan).unwrap();
            assert!(!compiled.root_infeasible);
            assert_eq!(compiled.surrogate_cuts_added, 1);

            let expected = vec![
                (PropNodeId::new(a0.as_u32()), -1),
                (PropNodeId::new(a1.as_u32()), -1),
            ];
            let (_, rhs) =
                find_uncond_constraint(&compiled, &expected).expect("missing a0 + a1 >= 1 cut");
            assert_eq!(rhs, -1);

            // Feasible assignment (a0=0, a1=1, a2=0, b0=1, b1=0, b2=1) satisfies all constraints.
            let vals = [0i64, 1, 0, 1, 0, 1];
            let eval = CompiledEvaluator::from_model(&model);
            let mut scratch = eval.new_scratch();
            assert!(eval.is_feasible(&vals, &mut scratch).unwrap());
            for idx in 0..compiled.num_constraints() {
                let cc = compiled.constraints[idx];
                let lhs: i128 = compiled
                    .constraint_terms(ConstraintIdx::new(idx as u32))
                    .iter()
                    .map(|&(n, coeff)| coeff * (vals[n.index()] as i128))
                    .sum();
                assert!(lhs <= cc.rhs, "cut {idx} violated feasible assignment");
            }
        }

        // Subtest B: capacities overlap strictly OUTSIDE target set T = {b0, b1, b2}.
        // Extra var `z` in E1 is NOT in any demand.
        // Caps in E1: b0 + b1 + z <= 1 (ratio 1/2) and b2 + z <= 1 (ratio 1/1).
        // Full-support disjointness MUST reject `b2 + z <= 1` because `z` is already owned!
        {
            let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
            let a0 = b.declare_base_var("a0", VarKind::Bool).unwrap();
            let a1 = b.declare_base_var("a1", VarKind::Bool).unwrap();
            let a2 = b.declare_base_var("a2", VarKind::Bool).unwrap();
            let b0 = b.declare_base_var("b0", VarKind::Bool).unwrap();
            let b1 = b.declare_base_var("b1", VarKind::Bool).unwrap();
            let b2 = b.declare_base_var("b2", VarKind::Bool).unwrap();
            let z = b.declare_base_var("z", VarKind::Bool).unwrap();

            for (tag, a, bv) in [("d0", a0, b0), ("d1", a1, b1), ("d2", a2, b2)] {
                let e = b.lin_expr([(NodeId::Base(a), 1), (NodeId::Base(bv), 1)], 0);
                b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e, 1)), tag);
            }
            let c1 = b.lin_expr(
                [
                    (NodeId::Base(b0), 1),
                    (NodeId::Base(b1), 1),
                    (NodeId::Base(z), 1),
                ],
                0,
            );
            let c2 = b.lin_expr([(NodeId::Base(b2), 1), (NodeId::Base(z), 1)], 0);
            b.add_constraint(ConstraintExpr::Linear(LinPred::leq(c1, 1)), "c1");
            b.add_constraint(ConstraintExpr::Linear(LinPred::leq(c2, 1)), "c2");

            let model = b.build().unwrap();
            let plan = EpochPlan {
                epochs: vec![
                    Epoch {
                        label: "E0".into(),
                        vars: vec![a0, a1, a2],
                        visual_week: Some(0),
                    },
                    Epoch {
                        label: "E1".into(),
                        vars: vec![b0, b1, b2, z],
                        visual_week: Some(1),
                    },
                ],
            };
            let compiled = CompiledProblem::compile(&model, &plan).unwrap();
            assert!(!compiled.root_infeasible);
            assert_eq!(compiled.surrogate_cuts_added, 1);

            // Must emit a0 + a1 >= 1 (2 terms), NOT a0 + a1 + a2 >= 1 (3 terms).
            let cut_2 = vec![
                (PropNodeId::new(a0.as_u32()), -1),
                (PropNodeId::new(a1.as_u32()), -1),
            ];
            let cut_3 = vec![
                (PropNodeId::new(a0.as_u32()), -1),
                (PropNodeId::new(a1.as_u32()), -1),
                (PropNodeId::new(a2.as_u32()), -1),
            ];
            assert_eq!(
                find_uncond_constraint(&compiled, &cut_2).map(|x| x.1),
                Some(-1)
            );
            assert!(find_uncond_constraint(&compiled, &cut_3).is_none());
        }
    }

    #[test]
    fn surrogate_cuts_edge_cases_cap_zero_fixed_vars_exclusions_and_term_cap() {
        // 1. cap == 0 via root-fixed variable + fixed-0 / fixed-1 variables in demands.
        {
            let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
            let a0 = b.declare_base_var("a0", VarKind::Bool).unwrap();
            let a1 = b.declare_base_var("a1", VarKind::Bool).unwrap();
            let b0 = b.declare_base_var("b0", VarKind::Bool).unwrap();
            let b1 = b.declare_base_var("b1", VarKind::Bool).unwrap();
            let f_one = b.declare_base_var("f_one", VarKind::Bool).unwrap();
            let f_zero = b.declare_base_var("f_zero", VarKind::Bool).unwrap();

            // Root-fix f_one = 1 and f_zero = 0.
            let e_f1 = b.var_expr(NodeId::Base(f_one));
            let e_f0 = b.var_expr(NodeId::Base(f_zero));
            b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_f1, 1)), "fix1");
            b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e_f0, 0)), "fix0");

            // Demands:
            // a0 + b0 + f_zero >= 1  -> reduces to a0 + b0 >= 1
            // a1 + b1 + f_one  >= 2  -> reduces to a1 + b1 >= 1
            let d0 = b.lin_expr(
                [
                    (NodeId::Base(a0), 1),
                    (NodeId::Base(b0), 1),
                    (NodeId::Base(f_zero), 1),
                ],
                0,
            );
            let d1 = b.lin_expr(
                [
                    (NodeId::Base(a1), 1),
                    (NodeId::Base(b1), 1),
                    (NodeId::Base(f_one), 1),
                ],
                0,
            );
            b.add_constraint(ConstraintExpr::Linear(LinPred::geq(d0, 1)), "d0");
            b.add_constraint(ConstraintExpr::Linear(LinPred::geq(d1, 2)), "d1");

            // Capacity in E1: b0 + b1 + f_one <= 1  -> reduces to b0 + b1 <= 0 (cap == 0!).
            let cap = b.lin_expr(
                [
                    (NodeId::Base(b0), 1),
                    (NodeId::Base(b1), 1),
                    (NodeId::Base(f_one), 1),
                ],
                0,
            );
            b.add_constraint(ConstraintExpr::Linear(LinPred::leq(cap, 1)), "cap0");

            let model = b.build().unwrap();
            let plan = EpochPlan {
                epochs: vec![
                    Epoch {
                        label: "E0".into(),
                        vars: vec![a0, a1],
                        visual_week: Some(0),
                    },
                    Epoch {
                        label: "E1".into(),
                        vars: vec![b0, b1, f_one, f_zero],
                        visual_week: Some(1),
                    },
                ],
            };
            let compiled = CompiledProblem::compile(&model, &plan).unwrap();
            assert!(!compiled.root_infeasible);
            assert_eq!(compiled.surrogate_cuts_added, 1);

            let expected = vec![
                (PropNodeId::new(a0.as_u32()), -1),
                (PropNodeId::new(a1.as_u32()), -1),
            ];
            assert_eq!(
                find_uncond_constraint(&compiled, &expected).map(|x| x.1),
                Some(-2)
            );
        }

        // 2. Exclusions: Implies, non-Bool Int vars, 3-epoch demands, non-unit coefficients.
        {
            let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
            let cond = b.declare_base_var("cond", VarKind::Bool).unwrap();
            let a0 = b.declare_base_var("a0", VarKind::Bool).unwrap();
            let a1 = b.declare_base_var("a1", VarKind::Bool).unwrap();
            let b0 = b.declare_base_var("b0", VarKind::Bool).unwrap();
            let b1 = b.declare_base_var("b1", VarKind::Bool).unwrap();
            let c0 = b.declare_base_var("c0", VarKind::Bool).unwrap();
            let c1 = b.declare_base_var("c1", VarKind::Bool).unwrap();
            let ia = b
                .declare_base_var("ia", VarKind::Int { min: 0, max: 3 })
                .unwrap();
            let ib = b
                .declare_base_var("ib", VarKind::Int { min: 0, max: 3 })
                .unwrap();

            // Conditional demands (Implies) -> excluded.
            let imp_d0 = b.lin_expr([(NodeId::Base(a0), 1), (NodeId::Base(b0), 1)], 0);
            let imp_d1 = b.lin_expr([(NodeId::Base(a1), 1), (NodeId::Base(b1), 1)], 0);
            b.add_constraint(
                ConstraintExpr::Implies {
                    cond: BoolLit::Pos(NodeId::Base(cond)),
                    target: LinPred::geq(imp_d0, 1),
                },
                "imp0",
            );
            b.add_constraint(
                ConstraintExpr::Implies {
                    cond: BoolLit::Pos(NodeId::Base(cond)),
                    target: LinPred::geq(imp_d1, 1),
                },
                "imp1",
            );

            // 3-epoch demands -> excluded.
            let tri0 = b.lin_expr(
                [
                    (NodeId::Base(a0), 1),
                    (NodeId::Base(b0), 1),
                    (NodeId::Base(c0), 1),
                ],
                0,
            );
            let tri1 = b.lin_expr(
                [
                    (NodeId::Base(a1), 1),
                    (NodeId::Base(b1), 1),
                    (NodeId::Base(c1), 1),
                ],
                0,
            );
            b.add_constraint(ConstraintExpr::Linear(LinPred::geq(tri0, 1)), "tri0");
            b.add_constraint(ConstraintExpr::Linear(LinPred::geq(tri1, 1)), "tri1");

            // Non-unit coefficient demands -> excluded.
            let nu0 = b.lin_expr([(NodeId::Base(a0), 2), (NodeId::Base(b0), 1)], 0);
            let nu1 = b.lin_expr([(NodeId::Base(a1), 2), (NodeId::Base(b1), 1)], 0);
            b.add_constraint(ConstraintExpr::Linear(LinPred::geq(nu0, 1)), "nu0");
            b.add_constraint(ConstraintExpr::Linear(LinPred::geq(nu1, 1)), "nu1");

            // Non-Bool Int demand -> excluded.
            let id0 = b.lin_expr([(NodeId::Base(ia), 1), (NodeId::Base(ib), 1)], 0);
            b.add_constraint(ConstraintExpr::Linear(LinPred::geq(id0, 1)), "id0");

            // Valid capacity in E1 (nothing eligible to pair with it).
            let cap_e1 = b.lin_expr([(NodeId::Base(b0), 1), (NodeId::Base(b1), 1)], 0);
            b.add_constraint(ConstraintExpr::Linear(LinPred::leq(cap_e1, 1)), "cap_e1");

            let model = b.build().unwrap();
            let plan = EpochPlan {
                epochs: vec![
                    Epoch {
                        label: "E0".into(),
                        vars: vec![cond, a0, a1, ia],
                        visual_week: Some(0),
                    },
                    Epoch {
                        label: "E1".into(),
                        vars: vec![b0, b1, ib],
                        visual_week: Some(1),
                    },
                    Epoch {
                        label: "E2".into(),
                        vars: vec![c0, c1],
                        visual_week: Some(2),
                    },
                ],
            };
            let compiled = CompiledProblem::compile(&model, &plan).unwrap();
            assert!(!compiled.root_infeasible);
            assert_eq!(compiled.surrogate_cuts_added, 0);
        }

        // 3. MAX_SURROGATE_TERMS cap: skips cut emission when `u_a.len() > MAX_SURROGATE_TERMS`,
        //    but STILL detects `root_infeasible`!
        let n = MAX_SURROGATE_TERMS + 2; // 514
        for (cap_a_half, expect_infeasible) in [(300i64, false), (200i64, true)] {
            let mut b: IrBuilder<(usize, usize), String, String> = IrBuilder::new();
            let mut ep0 = Vec::with_capacity(n);
            let mut ep1 = Vec::with_capacity(n);
            for i in 0..n {
                ep0.push(b.declare_base_var((0, i), VarKind::Bool).unwrap());
                ep1.push(b.declare_base_var((1, i), VarKind::Bool).unwrap());
            }
            for i in 0..n {
                let d = b.lin_expr([(NodeId::Base(ep0[i]), 1), (NodeId::Base(ep1[i]), 1)], 0);
                b.add_constraint(ConstraintExpr::Linear(LinPred::geq(d, 1)), format!("d{i}"));
            }
            // E1 single cap <= 10.
            let cap_b_terms: Vec<_> = ep1.iter().map(|&v| (NodeId::Base(v), 1)).collect();
            let cap_b = b.lin_expr(cap_b_terms, 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::leq(cap_b, 10)),
                "cap_b".into(),
            );

            // E0 two disjoint half caps <= cap_a_half each.
            let mid = n / 2;
            let cap_a1_terms: Vec<_> = ep0[..mid].iter().map(|&v| (NodeId::Base(v), 1)).collect();
            let cap_a2_terms: Vec<_> = ep0[mid..].iter().map(|&v| (NodeId::Base(v), 1)).collect();
            let cap_a1 = b.lin_expr(cap_a1_terms, 0);
            let cap_a2 = b.lin_expr(cap_a2_terms, 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::leq(cap_a1, cap_a_half)),
                "cap_a1".into(),
            );
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::leq(cap_a2, cap_a_half)),
                "cap_a2".into(),
            );

            let model = b.build().unwrap();
            let plan = EpochPlan {
                epochs: vec![
                    Epoch {
                        label: "E0".into(),
                        vars: ep0,
                        visual_week: Some(0),
                    },
                    Epoch {
                        label: "E1".into(),
                        vars: ep1,
                        visual_week: Some(1),
                    },
                ],
            };
            let compiled = CompiledProblem::compile(&model, &plan).unwrap();
            assert_eq!(compiled.root_infeasible, expect_infeasible);
            assert_eq!(
                compiled.surrogate_cuts_added, 0,
                "cuts exceeding MAX_SURROGATE_TERMS must not be emitted"
            );
        }
    }

    #[test]
    fn surrogate_cuts_brute_force_soundness_oracle() {
        let mut rng = Prng::from_seed(0x5EED_4B30_C0DE_1234);
        let mut total_cuts_emitted = 0usize;
        let mut feasible_instances = 0usize;
        let mut root_infeasible_instances = 0usize;

        for inst in 0..48usize {
            let n_a = 4 + rng.gen_range_usize(3); // 4..=6
            let n_b = 4 + rng.gen_range_usize(3); // 4..=6
            let n = n_a + n_b; // 8..=12 => 2^n <= 4096

            let mut b: IrBuilder<usize, String, String> = IrBuilder::new();
            let mut vars_a = Vec::with_capacity(n_a);
            let mut vars_b = Vec::with_capacity(n_b);
            for i in 0..n_a {
                vars_a.push(b.declare_base_var(i, VarKind::Bool).unwrap());
            }
            for i in 0..n_b {
                vars_b.push(b.declare_base_var(n_a + i, VarKind::Bool).unwrap());
            }
            let all_vars: Vec<BaseVarId> = vars_a.iter().chain(vars_b.iter()).copied().collect();

            // 1. Disjoint bi-epoch demands partitioning subsets of vars_a and vars_b (triggers cuts).
            let num_groups = n_a.min(n_b).min(2 + rng.gen_range_usize(4)); // 2..=min(n_a,n_b,5)
            let mut perm_a = vars_a.clone();
            let mut perm_b = vars_b.clone();
            for i in (1..perm_a.len()).rev() {
                let j = rng.gen_range_usize(i + 1);
                perm_a.swap(i, j);
            }
            for i in (1..perm_b.len()).rev() {
                let j = rng.gen_range_usize(i + 1);
                perm_b.swap(i, j);
            }

            for g in 0..num_groups {
                let mut terms = vec![(NodeId::Base(perm_a[g]), 1), (NodeId::Base(perm_b[g]), 1)];
                if g == 0 && n_a > num_groups {
                    terms.push((NodeId::Base(perm_a[num_groups]), 1));
                }
                if g == 0 && n_b > num_groups {
                    terms.push((NodeId::Base(perm_b[num_groups]), 1));
                }
                let req = if terms.len() >= 3 && rng.gen_range_usize(4) == 0 {
                    2
                } else {
                    1
                };
                let expr = b.lin_expr(terms, 0);
                let pred = if rng.gen_range_usize(5) == 0 {
                    LinPred::eq(expr, req)
                } else {
                    LinPred::geq(expr, req)
                };
                b.add_constraint(ConstraintExpr::Linear(pred), format!("dem_{g}"));
            }

            // 2. Disjoint capacities covering E1 (and often E0) + occasional overlapping caps.
            for (ep_tag, ep_vars) in [("a", &vars_a), ("b", &vars_b)] {
                if ep_tag == "a" && rng.gen_range_usize(4) == 0 {
                    // Sometimes omit E0 caps to test one-sided Cut 1 only.
                    continue;
                }
                let split = 2.min(ep_vars.len()).max(ep_vars.len() / 2);
                let mut groups: Vec<&[BaseVarId]> = Vec::new();
                if split < ep_vars.len() && ep_vars.len() - split >= 2 {
                    groups.push(&ep_vars[..split]);
                    groups.push(&ep_vars[split..]);
                } else {
                    groups.push(ep_vars);
                }
                for (ci, slice) in groups.iter().enumerate() {
                    let max_cap = (slice.len() as i64).saturating_sub(1).max(1);
                    let cap = if rng.gen_range_usize(8) == 0 {
                        0
                    } else {
                        1 + (rng.gen_range_usize(max_cap as usize) as i64)
                    };
                    let terms: Vec<_> = slice.iter().map(|&v| (NodeId::Base(v), 1)).collect();
                    let expr = b.lin_expr(terms, 0);
                    b.add_constraint(
                        ConstraintExpr::Linear(LinPred::leq(expr, cap)),
                        format!("cap_{ep_tag}_{ci}"),
                    );
                }

                // Add 0..=2 random overlapping capacities in the same epoch.
                let extra_caps = rng.gen_range_usize(3);
                for oc in 0..extra_caps {
                    let mut chosen = Vec::new();
                    for &v in ep_vars {
                        if rng.gen_range_usize(2) == 0 {
                            chosen.push((NodeId::Base(v), 1));
                        }
                    }
                    if chosen.len() >= 2 {
                        let cap = 1 + (rng.gen_range_usize(chosen.len() - 1) as i64);
                        let expr = b.lin_expr(chosen, 0);
                        b.add_constraint(
                            ConstraintExpr::Linear(LinPred::leq(expr, cap)),
                            format!("ocap_{ep_tag}_{oc}"),
                        );
                    }
                }
            }

            // 3. Occasional random extra bi-epoch demand (overlapping with existing demands).
            if rng.gen_range_usize(2) == 0 {
                let va = vars_a[rng.gen_range_usize(n_a)];
                let vb = vars_b[rng.gen_range_usize(n_b)];
                let expr = b.lin_expr([(NodeId::Base(va), 1), (NodeId::Base(vb), 1)], 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::geq(expr, 1)),
                    "extra_dem".into(),
                );
            }

            // 4. Occasional root-fixed variable (0 or 1).
            if rng.gen_range_usize(3) == 0 {
                let v = all_vars[rng.gen_range_usize(n)];
                let expr = b.var_expr(NodeId::Base(v));
                if rng.gen_range_usize(2) == 0 {
                    b.add_constraint(ConstraintExpr::Linear(LinPred::leq(expr, 0)), "fix0".into());
                } else {
                    b.add_constraint(ConstraintExpr::Linear(LinPred::geq(expr, 1)), "fix1".into());
                }
            }

            // 5. Occasional Implies constraint.
            if rng.gen_range_usize(2) == 0 {
                let cond_v = all_vars[rng.gen_range_usize(n)];
                let t0 = vars_a[rng.gen_range_usize(n_a)];
                let t1 = vars_b[rng.gen_range_usize(n_b)];
                let expr = b.lin_expr([(NodeId::Base(t0), 1), (NodeId::Base(t1), 1)], 0);
                b.add_constraint(
                    ConstraintExpr::Implies {
                        cond: BoolLit::Pos(NodeId::Base(cond_v)),
                        target: LinPred::geq(expr, 1),
                    },
                    "imp".into(),
                );
            }

            let model = b.build().unwrap();
            let plan = EpochPlan {
                epochs: vec![
                    Epoch {
                        label: "E0".into(),
                        vars: vars_a,
                        visual_week: Some(0),
                    },
                    Epoch {
                        label: "E1".into(),
                        vars: vars_b,
                        visual_week: Some(1),
                    },
                ],
            };
            let compiled = CompiledProblem::compile(&model, &plan).unwrap();
            total_cuts_emitted += compiled.surrogate_cuts_added;
            if compiled.root_infeasible {
                root_infeasible_instances += 1;
            }

            let eval = CompiledEvaluator::from_model(&model);
            let mut eval_scratch = eval.new_scratch();
            let mut vals = vec![0i64; n];
            let mut inst_feasible_count = 0usize;

            for mask in 0..(1usize << n) {
                for (i, slot) in vals.iter_mut().enumerate() {
                    *slot = ((mask >> i) & 1) as i64;
                }
                if !eval.is_feasible(&vals, &mut eval_scratch).unwrap() {
                    continue;
                }
                inst_feasible_count += 1;

                assert!(
                    !compiled.root_infeasible,
                    "instance {inst}: FALSE POSITIVE root_infeasible on feasible assignment {vals:?}"
                );
                for (i, &v) in vals.iter().enumerate() {
                    assert!(
                        v >= compiled.init_lb[i] && v <= compiled.init_ub[i],
                        "instance {inst}: root bounds [{}, {}] excluded feasible value {v} for var {i}",
                        compiled.init_lb[i],
                        compiled.init_ub[i]
                    );
                }
                for c_idx_raw in 0..compiled.num_constraints() {
                    let cc = compiled.constraints[c_idx_raw];
                    if let Some(cond) = cc.cond {
                        let cond_val = vals[cond.node.index()];
                        let active = if cond.negated {
                            cond_val == 0
                        } else {
                            cond_val == 1
                        };
                        if !active {
                            continue;
                        }
                    }
                    let lhs: i128 = compiled
                        .constraint_terms(ConstraintIdx::new(c_idx_raw as u32))
                        .iter()
                        .map(|&(node, coeff)| coeff * (vals[node.index()] as i128))
                        .sum();
                    assert!(
                        lhs <= cc.rhs,
                        "instance {inst}: compiled constraint {c_idx_raw} ({lhs} <= {}) violated by feasible assignment {vals:?}",
                        cc.rhs
                    );
                }
            }

            if inst_feasible_count > 0 {
                feasible_instances += 1;
            }
        }

        assert!(
            total_cuts_emitted >= 20,
            "oracle should exercise surrogate cuts thoroughly (only emitted {total_cuts_emitted})"
        );
        assert!(
            feasible_instances >= 10,
            "oracle should include feasible instances (only {feasible_instances})"
        );
        assert!(
            root_infeasible_instances >= 1,
            "oracle should include root_infeasible instances"
        );
    }
}
