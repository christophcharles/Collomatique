//! Single-pass transitive base-variable dependency graph for [`IrModel`].

use std::hash::Hash;

use crate::model::IrModel;
use crate::types::{
    BaseVarId, ConstraintExpr, ConstraintId, ExtraDef, ExtraId, LinExprRef, NodeId,
};

/// Transitive base-variable dependency graph of an [`IrModel`].
///
/// Computed in a single forward topological pass over `model.extra_defs()`.
/// Every extra's transitive base-variable footprint is stored as a sorted,
/// deduplicated slice of [`BaseVarId`] in a flat CSR buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyGraph {
    /// Identity slice `[BaseVarId(0), ..., BaseVarId(N-1)]` enabling zero-allocation
    /// `&[BaseVarId]` slices in [`Self::node_footprint`] for base nodes as well as extras.
    base_ids: Vec<BaseVarId>,
    /// CSR offsets of length `num_extras + 1` into `extra_footprints`.
    extra_offsets: Vec<u32>,
    /// Flat sorted, deduplicated base-variable footprints for every extra.
    extra_footprints: Vec<BaseVarId>,
}

impl DependencyGraph {
    /// Compute the transitive base-variable footprint of every node in `model`
    /// in a single forward topological pass.
    pub fn build<B: Hash + Eq, E: Hash + Eq, C, O>(model: &IrModel<B, E, C, O>) -> Self {
        let num_base_vars = model.num_base_vars();
        let num_extras = model.num_extras();

        let base_ids: Vec<BaseVarId> = (0..num_base_vars)
            .map(|i| BaseVarId::new(i as u32))
            .collect();

        let mut extra_offsets: Vec<u32> = Vec::with_capacity(num_extras + 1);
        extra_offsets.push(0);
        let mut extra_footprints: Vec<BaseVarId> = Vec::new();
        let mut scratch: Vec<BaseVarId> = Vec::new();

        for &def in model.extra_defs() {
            scratch.clear();
            match def {
                ExtraDef::BoolAnd(slice) | ExtraDef::BoolOr(slice) => {
                    for &lit in model.bool_lits(slice) {
                        push_node(lit.node(), &extra_offsets, &extra_footprints, &mut scratch);
                    }
                }
                ExtraDef::BoolDot(slice) => {
                    for &(a, b) in model.bool_pairs(slice) {
                        push_node(a.node(), &extra_offsets, &extra_footprints, &mut scratch);
                        push_node(b.node(), &extra_offsets, &extra_footprints, &mut scratch);
                    }
                }
                ExtraDef::Reify(pred) => {
                    push_lin_expr(
                        model,
                        pred.expr,
                        &extra_offsets,
                        &extra_footprints,
                        &mut scratch,
                    );
                }
                ExtraDef::IntMin(slice) | ExtraDef::IntMax(slice) => {
                    for &expr in model.lin_exprs(slice) {
                        push_lin_expr(model, expr, &extra_offsets, &extra_footprints, &mut scratch);
                    }
                }
                ExtraDef::MaxZero(expr) | ExtraDef::Abs(expr) => {
                    push_lin_expr(model, expr, &extra_offsets, &extra_footprints, &mut scratch);
                }
            }

            scratch.sort_unstable();
            scratch.dedup();
            extra_footprints.extend_from_slice(&scratch);
            let next_offset = u32::try_from(extra_footprints.len())
                .expect("DependencyGraph footprint buffer exceeds u32::MAX");
            extra_offsets.push(next_offset);
        }

        Self {
            base_ids,
            extra_offsets,
            extra_footprints,
        }
    }

    #[inline]
    pub fn num_base_vars(&self) -> usize {
        self.base_ids.len()
    }

    #[inline]
    pub fn num_extras(&self) -> usize {
        self.extra_offsets.len() - 1
    }

    /// Sorted, deduplicated slice of base variables on which `id` transitively depends.
    #[inline]
    pub fn extra_footprint(&self, id: ExtraId) -> &[BaseVarId] {
        let idx = id.index();
        let start = self.extra_offsets[idx] as usize;
        let end = self.extra_offsets[idx + 1] as usize;
        &self.extra_footprints[start..end]
    }

    /// Sorted, deduplicated slice of base variables on which `node` transitively depends.
    #[inline]
    pub fn node_footprint(&self, node: NodeId) -> &[BaseVarId] {
        match node {
            NodeId::Base(b) => std::slice::from_ref(&self.base_ids[b.index()]),
            NodeId::Extra(e) => self.extra_footprint(e),
        }
    }

    /// Returns `true` iff any base variable in `node`'s footprint satisfies `pred`.
    #[inline]
    pub fn node_any_base_var(&self, node: NodeId, mut pred: impl FnMut(BaseVarId) -> bool) -> bool {
        self.node_footprint(node).iter().copied().any(&mut pred)
    }

    /// Returns `true` iff every base variable in `node`'s footprint satisfies `pred`
    /// (vacuously `true` if `node`'s footprint is empty).
    #[inline]
    pub fn node_all_base_vars(
        &self,
        node: NodeId,
        mut pred: impl FnMut(BaseVarId) -> bool,
    ) -> bool {
        self.node_footprint(node).iter().copied().all(&mut pred)
    }

    /// Visit every base variable transitively referenced by `expr` without allocating.
    ///
    /// Note: the same [`BaseVarId`] may be visited more than once if it appears in the
    /// footprint of multiple terms of `expr`.
    pub fn for_each_lin_expr_base_var<B: Hash + Eq, E: Hash + Eq, C, O>(
        &self,
        model: &IrModel<B, E, C, O>,
        expr: LinExprRef,
        mut f: impl FnMut(BaseVarId),
    ) {
        for &(node, _) in model.lin_terms(expr.terms) {
            for &b in self.node_footprint(node) {
                f(b);
            }
        }
    }

    /// Sorted, deduplicated vector of base variables transitively referenced by `expr`.
    pub fn lin_expr_footprint<B: Hash + Eq, E: Hash + Eq, C, O>(
        &self,
        model: &IrModel<B, E, C, O>,
        expr: LinExprRef,
    ) -> Vec<BaseVarId> {
        let mut out = Vec::new();
        self.for_each_lin_expr_base_var(model, expr, |b| out.push(b));
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Visit every base variable transitively referenced by constraint `id` without allocating.
    ///
    /// Note: the same [`BaseVarId`] may be visited more than once.
    pub fn for_each_constraint_base_var<B: Hash + Eq, E: Hash + Eq, C, O>(
        &self,
        model: &IrModel<B, E, C, O>,
        id: ConstraintId,
        mut f: impl FnMut(BaseVarId),
    ) {
        match model.constraint_expr(id) {
            ConstraintExpr::Linear(pred) => {
                self.for_each_lin_expr_base_var(model, pred.expr, f);
            }
            ConstraintExpr::Implies { cond, target } => {
                for &b in self.node_footprint(cond.node()) {
                    f(b);
                }
                self.for_each_lin_expr_base_var(model, target.expr, f);
            }
            ConstraintExpr::Infeasible => {}
        }
    }

    /// Sorted, deduplicated vector of base variables transitively referenced by constraint `id`.
    pub fn constraint_footprint<B: Hash + Eq, E: Hash + Eq, C, O>(
        &self,
        model: &IrModel<B, E, C, O>,
        id: ConstraintId,
    ) -> Vec<BaseVarId> {
        let mut out = Vec::new();
        self.for_each_constraint_base_var(model, id, |b| out.push(b));
        out.sort_unstable();
        out.dedup();
        out
    }
}

impl<B: Hash + Eq, E: Hash + Eq, C, O> IrModel<B, E, C, O> {
    /// Compute the transitive base-variable [`DependencyGraph`] of this model.
    pub fn dependency_graph(&self) -> DependencyGraph {
        DependencyGraph::build(self)
    }
}

#[inline]
fn push_node(
    node: NodeId,
    extra_offsets: &[u32],
    extra_footprints: &[BaseVarId],
    scratch: &mut Vec<BaseVarId>,
) {
    match node {
        NodeId::Base(b) => scratch.push(b),
        NodeId::Extra(e) => {
            let idx = e.index();
            let start = extra_offsets[idx] as usize;
            let end = extra_offsets[idx + 1] as usize;
            scratch.extend_from_slice(&extra_footprints[start..end]);
        }
    }
}

#[inline]
fn push_lin_expr<B: Hash + Eq, E: Hash + Eq, C, O>(
    model: &IrModel<B, E, C, O>,
    expr: LinExprRef,
    extra_offsets: &[u32],
    extra_footprints: &[BaseVarId],
    scratch: &mut Vec<BaseVarId>,
) {
    for &(node, _) in model.lin_terms(expr.terms) {
        push_node(node, extra_offsets, extra_footprints, scratch);
    }
}
