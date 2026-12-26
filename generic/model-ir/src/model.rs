//! Immutable, topologically ordered, bound-annotated [`IrModel`].

use std::collections::HashMap;
use std::hash::Hash;

use crate::arena::IrArena;
use crate::types::{
    BaseVarId, BoolLit, Bounds, ConstraintExpr, ConstraintId, ExtraDef, ExtraId, IrStats,
    LinExprRef, NodeId, ObjectiveTerm, SliceRef, VarKind,
};

/// Immutable intermediate representation of a constraint & optimization model.
///
/// Invariants guaranteed for every constructed `IrModel`:
/// - Extras are stored in topological order: every extra dependency `dep` referenced
///   by extra `e` satisfies `dep.index() < e.index()`.
/// - Every `LinExprRef` slice in the arena is sorted by `NodeId` with non-zero,
///   coalesced `i64` coefficients.
/// - Every extra has tight propagated integer bounds `[min, max]` in `i64`.
/// - Every `BoolLit` (in `ExtraDef` or `ConstraintExpr::Implies`) references a node
///   whose propagated bounds lie within `[0, 1]`.
/// - Every `IntMin`/`IntMax` slice is non-empty.
/// - Every `ObjectiveTerm` has `weight.den > 0`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrModel<B: Hash + Eq, E: Hash + Eq, C, O = ()> {
    pub(crate) base_vars: Vec<(B, VarKind)>,
    pub(crate) base_var_index: HashMap<B, BaseVarId>,
    pub(crate) extra_names: Vec<E>,
    pub(crate) extra_index: HashMap<E, ExtraId>,
    pub(crate) extra_defs: Vec<ExtraDef>,
    pub(crate) extra_bounds: Vec<Bounds>,
    pub(crate) constraints: Vec<(ConstraintExpr, C)>,
    pub(crate) objectives: Vec<ObjectiveTerm<O>>,
    pub(crate) arena: IrArena,
}

impl<B: Hash + Eq, E: Hash + Eq, C, O> IrModel<B, E, C, O> {
    // -----------------------------------------------------------------------
    // Base variables
    // -----------------------------------------------------------------------

    #[inline]
    pub fn num_base_vars(&self) -> usize {
        self.base_vars.len()
    }

    #[inline]
    pub fn base_vars(&self) -> &[(B, VarKind)] {
        &self.base_vars
    }

    #[inline]
    pub fn base_var_name(&self, id: BaseVarId) -> &B {
        &self.base_vars[id.index()].0
    }

    #[inline]
    pub fn base_var_kind(&self, id: BaseVarId) -> VarKind {
        self.base_vars[id.index()].1
    }

    #[inline]
    pub fn base_var_bounds(&self, id: BaseVarId) -> Bounds {
        self.base_vars[id.index()].1.bounds()
    }

    #[inline]
    pub fn base_var_id(&self, name: &B) -> Option<BaseVarId> {
        self.base_var_index.get(name).copied()
    }

    /// Iterate over all base variables as `(BaseVarId, &B, VarKind)`.
    pub fn iter_base_vars(&self) -> impl ExactSizeIterator<Item = (BaseVarId, &B, VarKind)> {
        self.base_vars
            .iter()
            .enumerate()
            .map(|(idx, (name, kind))| (BaseVarId::new(idx as u32), name, *kind))
    }

    // -----------------------------------------------------------------------
    // Extras (in topological order)
    // -----------------------------------------------------------------------

    #[inline]
    pub fn num_extras(&self) -> usize {
        self.extra_defs.len()
    }

    #[inline]
    pub fn extra_names(&self) -> &[E] {
        &self.extra_names
    }

    #[inline]
    pub fn extra_defs(&self) -> &[ExtraDef] {
        &self.extra_defs
    }

    #[inline]
    pub fn extra_name(&self, id: ExtraId) -> &E {
        &self.extra_names[id.index()]
    }

    #[inline]
    pub fn extra_def(&self, id: ExtraId) -> ExtraDef {
        self.extra_defs[id.index()]
    }

    #[inline]
    pub fn extra_bounds(&self, id: ExtraId) -> Bounds {
        self.extra_bounds[id.index()]
    }

    #[inline]
    pub fn all_extra_bounds(&self) -> &[Bounds] {
        &self.extra_bounds
    }

    #[inline]
    pub fn extra_id(&self, name: &E) -> Option<ExtraId> {
        self.extra_index.get(name).copied()
    }

    /// Iterate over all extras in topological order as `(ExtraId, &E, ExtraDef, Bounds)`.
    pub fn iter_extras(&self) -> impl ExactSizeIterator<Item = (ExtraId, &E, ExtraDef, Bounds)> {
        self.extra_names
            .iter()
            .zip(self.extra_defs.iter().copied())
            .zip(self.extra_bounds.iter().copied())
            .enumerate()
            .map(|(idx, ((name, def), bounds))| (ExtraId::new(idx as u32), name, def, bounds))
    }

    // -----------------------------------------------------------------------
    // Bounds
    // -----------------------------------------------------------------------

    #[inline]
    pub fn node_bounds(&self, node: NodeId) -> Bounds {
        match node {
            NodeId::Base(id) => self.base_var_bounds(id),
            NodeId::Extra(id) => self.extra_bounds(id),
        }
    }

    /// Compute the interval bounds `(min, max)` of a linear expression in `i128`,
    /// returning `None` if the `i128` accumulation overflows.
    pub fn checked_lin_expr_bounds(&self, expr: LinExprRef) -> Option<(i128, i128)> {
        let mut min: i128 = expr.constant as i128;
        let mut max: i128 = expr.constant as i128;
        for &(node, coeff) in self.lin_terms(expr.terms) {
            let b = self.node_bounds(node);
            let c = coeff as i128;
            let lo = b.min as i128;
            let hi = b.max as i128;
            if c >= 0 {
                min = min.checked_add(c.checked_mul(lo)?)?;
                max = max.checked_add(c.checked_mul(hi)?)?;
            } else {
                min = min.checked_add(c.checked_mul(hi)?)?;
                max = max.checked_add(c.checked_mul(lo)?)?;
            }
        }
        Some((min, max))
    }

    /// Compute the interval bounds `(min, max)` of a linear expression in `i128`.
    ///
    /// Panics only if called with a synthetic expression whose bounds overflow `i128`;
    /// all expressions embedded in a built or specialized [`IrModel`] are validated to fit.
    pub fn lin_expr_bounds(&self, expr: LinExprRef) -> (i128, i128) {
        self.checked_lin_expr_bounds(expr)
            .expect("IR model linear expression bounds validated in i128")
    }

    // -----------------------------------------------------------------------
    // Constraints
    // -----------------------------------------------------------------------

    #[inline]
    pub fn num_constraints(&self) -> usize {
        self.constraints.len()
    }

    #[inline]
    pub fn constraints(&self) -> &[(ConstraintExpr, C)] {
        &self.constraints
    }

    #[inline]
    pub fn constraint(&self, id: ConstraintId) -> &(ConstraintExpr, C) {
        &self.constraints[id.index()]
    }

    #[inline]
    pub fn constraint_expr(&self, id: ConstraintId) -> ConstraintExpr {
        self.constraints[id.index()].0
    }

    #[inline]
    pub fn constraint_desc(&self, id: ConstraintId) -> &C {
        &self.constraints[id.index()].1
    }

    /// Iterate over all constraints as `(ConstraintId, ConstraintExpr, &C)`.
    pub fn iter_constraints(
        &self,
    ) -> impl ExactSizeIterator<Item = (ConstraintId, ConstraintExpr, &C)> {
        self.constraints
            .iter()
            .enumerate()
            .map(|(idx, (expr, desc))| (ConstraintId::new(idx as u32), *expr, desc))
    }

    // -----------------------------------------------------------------------
    // Objectives
    // -----------------------------------------------------------------------

    #[inline]
    pub fn num_objectives(&self) -> usize {
        self.objectives.len()
    }

    #[inline]
    pub fn objectives(&self) -> &[ObjectiveTerm<O>] {
        &self.objectives
    }

    // -----------------------------------------------------------------------
    // Zero-copy arena slice accessors
    // -----------------------------------------------------------------------

    #[inline]
    pub fn lin_terms(&self, slice: SliceRef<(NodeId, i64)>) -> &[(NodeId, i64)] {
        self.arena.lin_terms(slice)
    }

    #[inline]
    pub fn bool_lits(&self, slice: SliceRef<BoolLit>) -> &[BoolLit] {
        self.arena.bool_lits(slice)
    }

    #[inline]
    pub fn bool_pairs(&self, slice: SliceRef<(BoolLit, BoolLit)>) -> &[(BoolLit, BoolLit)] {
        self.arena.bool_pairs(slice)
    }

    #[inline]
    pub fn lin_exprs(&self, slice: SliceRef<LinExprRef>) -> &[LinExprRef] {
        self.arena.lin_exprs(slice)
    }

    // -----------------------------------------------------------------------
    // Stats
    // -----------------------------------------------------------------------

    pub fn stats(&self) -> IrStats {
        IrStats {
            num_base_vars: self.base_vars.len(),
            num_extras: self.extra_defs.len(),
            num_constraints: self.constraints.len(),
            num_objectives: self.objectives.len(),
            arena_lin_terms: self.arena.lin_terms.len(),
            arena_bool_lits: self.arena.bool_lits.len(),
            arena_bool_pairs: self.arena.bool_pairs.len(),
            arena_lin_exprs: self.arena.lin_exprs.len(),
        }
    }
}
