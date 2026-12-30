//! Programmatic exact evaluator ([`CompiledEvaluator`]) and reusable scratch
//! buffer ([`EvalScratch`]) for [`IrModel`].

use std::collections::HashMap;
use std::hash::Hash;

use crate::violation_implication::{MinimalBlame, ViolationImplication};

use crate::arena::IrArena;
use crate::errors::EvalError;
use crate::model::IrModel;
use crate::types::{
    BaseVarId, BoolLit, Bounds, CmpOp, ConstraintExpr, ConstraintId, ExtraDef, ExtraId, LinExprRef,
    LinPred, NodeId, ObjectiveTerm, ObjectiveWeight, VarKind,
};

/// Reusable scratch buffer holding evaluated extra values for [`CompiledEvaluator`].
///
/// Reusing the same `EvalScratch` across evaluations avoids heap allocations once its
/// capacity covers the evaluator's extra count.
#[derive(Debug, Clone, Default)]
pub struct EvalScratch {
    extra_values: Vec<i64>,
}

impl EvalScratch {
    /// Create an empty scratch buffer with zero initial capacity.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Create an empty scratch buffer pre-allocated for `num_extras` values.
    #[inline]
    pub fn with_capacity(num_extras: usize) -> Self {
        Self {
            extra_values: Vec::with_capacity(num_extras),
        }
    }

    /// Slice of extra values computed by the last evaluation that populated this buffer.
    #[inline]
    pub fn extra_values(&self) -> &[i64] {
        &self.extra_values
    }

    /// Value of a specific extra computed by the last evaluation, or `None` if out of range.
    #[inline]
    pub fn extra_value(&self, id: ExtraId) -> Option<i64> {
        self.extra_values.get(id.index()).copied()
    }
}

/// Dense precompiled mapping from each [`ObjectiveTerm`] index of an [`IrModel`] /
/// [`CompiledEvaluator`] to a compact macro-axis index `0..num_axes` (or `None` if
/// ignored or zero-weighted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectiveAxisMap {
    num_axes: usize,
    /// Parallel to `objectives`: `Some(axis_idx)` with `axis_idx < num_axes`, or `None`.
    term_axes: Vec<Option<usize>>,
    /// `active_axes[a] == true` iff at least one non-zero-weight objective term maps to `a`.
    active_axes: Vec<bool>,
    num_active_axes: usize,
}

impl ObjectiveAxisMap {
    /// Compile a dense axis mapping from a slice of objective terms.
    ///
    /// Terms whose weight is zero (`term.weight.is_zero()`) always map to `None` and
    /// never activate an axis. Any axis index returned by `tag_to_axis` that is out of
    /// bounds (`ax >= num_axes`) is cleanly treated as `None` without panicking.
    pub fn from_objectives<O>(
        objectives: &[ObjectiveTerm<O>],
        num_axes: usize,
        mut tag_to_axis: impl FnMut(&O) -> Option<usize>,
    ) -> Self {
        let mut term_axes = Vec::with_capacity(objectives.len());
        let mut active_axes = vec![false; num_axes];
        for term in objectives {
            if term.weight.is_zero() {
                term_axes.push(None);
                continue;
            }
            match tag_to_axis(&term.tag) {
                Some(ax) if ax < num_axes => {
                    term_axes.push(Some(ax));
                    active_axes[ax] = true;
                }
                _ => {
                    term_axes.push(None);
                }
            }
        }
        let num_active_axes = active_axes.iter().filter(|&&a| a).count();
        Self {
            num_axes,
            term_axes,
            active_axes,
            num_active_axes,
        }
    }

    /// Total number of macro-axes in this map.
    #[inline]
    pub fn num_axes(&self) -> usize {
        self.num_axes
    }

    /// Number of objective terms this map was compiled for.
    #[inline]
    pub fn num_objectives(&self) -> usize {
        self.term_axes.len()
    }

    /// Slice of length [`Self::num_axes`] where `active_axes()[a]` is `true` iff at least
    /// one non-zero-weight objective term maps to axis `a`.
    #[inline]
    pub fn active_axes(&self) -> &[bool] {
        &self.active_axes
    }

    /// Count of active axes.
    #[inline]
    pub fn num_active_axes(&self) -> usize {
        self.num_active_axes
    }

    /// Return `true` iff `axis < num_axes` and at least one non-zero-weight objective term
    /// maps to `axis`.
    #[inline]
    pub fn is_axis_active(&self, axis: usize) -> bool {
        self.active_axes.get(axis).copied().unwrap_or(false)
    }

    /// Dense slice parallel to `objectives` mapping each term index to `Some(axis_idx)` or `None`.
    #[inline]
    pub fn term_axes(&self) -> &[Option<usize>] {
        &self.term_axes
    }
}

/// Compiled programmatic evaluator for an [`IrModel`].
///
/// Evaluates the extra DAG in topological order using exact integer arithmetic (`i128`
/// intermediate sums for linear expressions, `i64` extra values) with zero floating-point
/// tolerances and zero heap allocations per evaluation when reusing an [`EvalScratch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledEvaluator<B: Hash + Eq, C, O = ()> {
    base_vars: Vec<(B, VarKind)>,
    base_var_bounds: Vec<Bounds>,
    base_var_index: HashMap<B, BaseVarId>,
    extra_defs: Vec<ExtraDef>,
    constraints: Vec<(ConstraintExpr, C)>,
    objectives: Vec<ObjectiveTerm<O>>,
    arena: IrArena,
}

impl<B: Hash + Eq, C, O> CompiledEvaluator<B, C, O> {
    // -----------------------------------------------------------------------
    // Constructors
    // -----------------------------------------------------------------------

    /// Compile an evaluator by cloning the evaluation payload of `model`.
    pub fn from_model<E: Hash + Eq>(model: &IrModel<B, E, C, O>) -> Self
    where
        B: Clone,
        C: Clone,
        O: Clone,
    {
        let base_var_bounds = model
            .base_vars
            .iter()
            .map(|(_, kind)| kind.bounds())
            .collect();
        Self {
            base_vars: model.base_vars.clone(),
            base_var_bounds,
            base_var_index: model.base_var_index.clone(),
            extra_defs: model.extra_defs.clone(),
            constraints: model.constraints.clone(),
            objectives: model.objectives.clone(),
            arena: model.arena.clone(),
        }
    }

    /// Compile an evaluator by consuming `model` directly without cloning.
    pub fn from_owned_model<E: Hash + Eq>(model: IrModel<B, E, C, O>) -> Self {
        let base_var_bounds = model
            .base_vars
            .iter()
            .map(|(_, kind)| kind.bounds())
            .collect();
        Self {
            base_vars: model.base_vars,
            base_var_bounds,
            base_var_index: model.base_var_index,
            extra_defs: model.extra_defs,
            constraints: model.constraints,
            objectives: model.objectives,
            arena: model.arena,
        }
    }

    // -----------------------------------------------------------------------
    // Metadata & buffer accessors
    // -----------------------------------------------------------------------

    /// Allocate a fresh [`EvalScratch`] sized for this evaluator's extras.
    #[inline]
    pub fn new_scratch(&self) -> EvalScratch {
        EvalScratch::with_capacity(self.extra_defs.len())
    }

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
        self.base_var_bounds[id.index()]
    }

    #[inline]
    pub fn base_var_id(&self, name: &B) -> Option<BaseVarId> {
        self.base_var_index.get(name).copied()
    }

    #[inline]
    pub fn num_extras(&self) -> usize {
        self.extra_defs.len()
    }

    #[inline]
    pub fn num_constraints(&self) -> usize {
        self.constraints.len()
    }

    #[inline]
    pub fn constraints(&self) -> &[(ConstraintExpr, C)] {
        &self.constraints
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

    #[inline]
    pub fn num_objectives(&self) -> usize {
        self.objectives.len()
    }

    #[inline]
    pub fn objectives(&self) -> &[ObjectiveTerm<O>] {
        &self.objectives
    }

    /// Compile a dense [`ObjectiveAxisMap`] mapping each objective term's tag to an axis
    /// index in `0..num_axes`.
    pub fn compile_axis_map(
        &self,
        num_axes: usize,
        tag_to_axis: impl FnMut(&O) -> Option<usize>,
    ) -> ObjectiveAxisMap {
        ObjectiveAxisMap::from_objectives(&self.objectives, num_axes, tag_to_axis)
    }

    // -----------------------------------------------------------------------
    // Evaluation methods
    // -----------------------------------------------------------------------

    /// Validate `base_values`, evaluate all extras into `scratch`, and return the
    /// resulting slice of extra values indexed by [`ExtraId::index`].
    pub fn eval_extras<'s>(
        &self,
        base_values: &[i64],
        scratch: &'s mut EvalScratch,
    ) -> Result<&'s [i64], EvalError> {
        self.validate_base_values(base_values)?;
        self.eval_extras_unchecked(base_values, scratch);
        Ok(&scratch.extra_values)
    }

    /// Convenience wrapper around [`Self::eval_extras`] that returns an owned `Vec<i64>`.
    pub fn reconstruct_extras(&self, base_values: &[i64]) -> Result<Vec<i64>, EvalError> {
        self.validate_base_values(base_values)?;
        let mut scratch = self.new_scratch();
        self.eval_extras_unchecked(base_values, &mut scratch);
        Ok(scratch.extra_values)
    }

    /// Evaluate all constraints and return the [`ConstraintId`]s of violated constraints
    /// in ascending order.
    pub fn check(
        &self,
        base_values: &[i64],
        scratch: &mut EvalScratch,
    ) -> Result<Vec<ConstraintId>, EvalError> {
        self.validate_base_values(base_values)?;
        if self.constraints.is_empty() {
            return Ok(Vec::new());
        }
        self.eval_extras_unchecked(base_values, scratch);
        let extra_values = &scratch.extra_values;
        let mut violated = Vec::new();
        for (idx, (expr, _)) in self.constraints.iter().enumerate() {
            if !self.eval_constraint(*expr, base_values, extra_values) {
                violated.push(ConstraintId::new(idx as u32));
            }
        }
        Ok(violated)
    }

    /// Evaluate only the specified subset of constraints, returning violated IDs in the
    /// exact order given in `ids`.
    pub fn check_subset(
        &self,
        base_values: &[i64],
        ids: &[ConstraintId],
        scratch: &mut EvalScratch,
    ) -> Result<Vec<ConstraintId>, EvalError> {
        self.validate_base_values(base_values)?;
        self.validate_constraint_ids(ids)?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        self.eval_extras_unchecked(base_values, scratch);
        let extra_values = &scratch.extra_values;
        let mut violated = Vec::new();
        for &id in ids {
            let expr = self.constraints[id.index()].0;
            if !self.eval_constraint(expr, base_values, extra_values) {
                violated.push(id);
            }
        }
        Ok(violated)
    }

    /// Return `true` iff every constraint is satisfied, short-circuiting on the first
    /// violated constraint.
    pub fn is_feasible(
        &self,
        base_values: &[i64],
        scratch: &mut EvalScratch,
    ) -> Result<bool, EvalError> {
        self.validate_base_values(base_values)?;
        if self.constraints.is_empty() {
            return Ok(true);
        }
        self.eval_extras_unchecked(base_values, scratch);
        let extra_values = &scratch.extra_values;
        for (expr, _) in &self.constraints {
            if !self.eval_constraint(*expr, base_values, extra_values) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Evaluate all constraints and collect violated constraint descriptions into a
    /// [`MinimalBlame`] (deduplicating and pruning subsumed violations).
    pub fn minimal_blame(
        &self,
        base_values: &[i64],
        scratch: &mut EvalScratch,
    ) -> Result<MinimalBlame<&C>, EvalError>
    where
        C: ViolationImplication + Hash + Eq,
    {
        self.validate_base_values(base_values)?;
        if self.constraints.is_empty() {
            return Ok(MinimalBlame::new());
        }
        self.eval_extras_unchecked(base_values, scratch);
        let extra_values = &scratch.extra_values;
        let mut blame = MinimalBlame::new();
        for (expr, desc) in &self.constraints {
            if !self.eval_constraint(*expr, base_values, extra_values) {
                blame.push(desc);
            }
        }
        Ok(blame)
    }

    /// Evaluate only the specified subset of constraints and collect violated constraint
    /// descriptions into a [`MinimalBlame`].
    pub fn minimal_blame_subset(
        &self,
        base_values: &[i64],
        ids: &[ConstraintId],
        scratch: &mut EvalScratch,
    ) -> Result<MinimalBlame<&C>, EvalError>
    where
        C: ViolationImplication + Hash + Eq,
    {
        self.validate_base_values(base_values)?;
        self.validate_constraint_ids(ids)?;
        if ids.is_empty() {
            return Ok(MinimalBlame::new());
        }
        self.eval_extras_unchecked(base_values, scratch);
        let extra_values = &scratch.extra_values;
        let mut blame = MinimalBlame::new();
        for &id in ids {
            let (expr, desc) = &self.constraints[id.index()];
            if !self.eval_constraint(*expr, base_values, extra_values) {
                blame.push(desc);
            }
        }
        Ok(blame)
    }

    /// Evaluate the total objective value as `f64`.
    pub fn eval_objective(
        &self,
        base_values: &[i64],
        scratch: &mut EvalScratch,
    ) -> Result<f64, EvalError> {
        self.validate_base_values(base_values)?;
        if self.objectives.is_empty() {
            return Ok(0.0);
        }
        self.eval_extras_unchecked(base_values, scratch);
        Ok(self.eval_objectives_from_scratch(base_values, &scratch.extra_values, None, &mut []))
    }

    /// Evaluate the total objective value as `f64` while simultaneously accumulating
    /// per-axis contributions into `axis_out` using a precompiled [`ObjectiveAxisMap`].
    ///
    /// Validation runs before any empty fast-path or mutation of `scratch`/`axis_out`, in
    /// this exact order:
    /// 1. `base_values` length and bounds ([`EvalError::WrongBaseVarCount`],
    ///    [`EvalError::ValueOutOfBounds`]),
    /// 2. `axis_map` objective count ([`EvalError::AxisMapObjectiveMismatch`]),
    /// 3. `axis_out` length ([`EvalError::WrongAxisCount`]).
    ///
    /// On `Ok(_)`, `axis_out` is always reset to `+0.0` before accumulation (including when
    /// the model has zero objectives). On `Err(_)`, neither `scratch` nor `axis_out` is modified.
    pub fn eval_objective_with_axes(
        &self,
        base_values: &[i64],
        axis_map: &ObjectiveAxisMap,
        axis_out: &mut [f64],
        scratch: &mut EvalScratch,
    ) -> Result<f64, EvalError> {
        self.validate_base_values(base_values)?;
        self.validate_axis_map_and_out(axis_map, axis_out)?;
        if self.objectives.is_empty() {
            axis_out.fill(0.0);
            return Ok(0.0);
        }
        self.eval_extras_unchecked(base_values, scratch);
        Ok(self.eval_objectives_from_scratch(
            base_values,
            &scratch.extra_values,
            Some(axis_map),
            axis_out,
        ))
    }

    /// Check feasibility and, if feasible, evaluate the total objective and optional per-axis
    /// contributions in a **single** extra-DAG evaluation pass (`eval_extras_unchecked` is
    /// called at most once).
    ///
    /// Validation runs before any empty fast-path or mutation of `scratch`/`axis_out`, in
    /// this exact order:
    /// 1. `base_values` length and bounds ([`EvalError::WrongBaseVarCount`],
    ///    [`EvalError::ValueOutOfBounds`]),
    /// 2. If `axis_map` is `Some`: `axis_map` objective count
    ///    ([`EvalError::AxisMapObjectiveMismatch`]), then `axis_out` length
    ///    ([`EvalError::WrongAxisCount`]).
    ///
    /// # `axis_out` contract
    /// - When `Ok(Some(_))` is returned and `axis_map` is `Some(_)`, `axis_out` is reset to
    ///   `+0.0` and populated with the per-axis objective sums (including when the model has
    ///   zero objectives).
    /// - When `axis_map` is `None`, `axis_out` is never read, written, or length-checked.
    /// - When `Ok(None)` (infeasible) or `Err(_)` is returned, `axis_out` is left unmodified
    ///   and must not be read by the caller as evaluation output.
    pub fn check_and_eval_objective_with_axes(
        &self,
        base_values: &[i64],
        axis_map: Option<&ObjectiveAxisMap>,
        axis_out: &mut [f64],
        scratch: &mut EvalScratch,
    ) -> Result<Option<f64>, EvalError> {
        self.validate_base_values(base_values)?;
        if let Some(map) = axis_map {
            self.validate_axis_map_and_out(map, axis_out)?;
        }
        if self.constraints.is_empty() && self.objectives.is_empty() {
            if axis_map.is_some() {
                axis_out.fill(0.0);
            }
            return Ok(Some(0.0));
        }
        self.eval_extras_unchecked(base_values, scratch);
        let extra_values = &scratch.extra_values;
        for (expr, _) in &self.constraints {
            if !self.eval_constraint(*expr, base_values, extra_values) {
                return Ok(None);
            }
        }
        let total =
            self.eval_objectives_from_scratch(base_values, extra_values, axis_map, axis_out);
        Ok(Some(total))
    }

    /// Evaluate the objective decomposed by tag `O`.
    ///
    /// Every tag present in [`Self::objectives`] appears in the returned map, even if its
    /// net contribution evaluates to `+0.0`.
    pub fn eval_objective_by_tag(
        &self,
        base_values: &[i64],
        scratch: &mut EvalScratch,
    ) -> Result<HashMap<O, f64>, EvalError>
    where
        O: Hash + Eq + Clone,
    {
        self.validate_base_values(base_values)?;
        if self.objectives.is_empty() {
            return Ok(HashMap::new());
        }
        self.eval_extras_unchecked(base_values, scratch);
        let extra_values = &scratch.extra_values;
        let mut by_tag: HashMap<O, f64> = HashMap::new();
        for term in &self.objectives {
            let val = self.eval_lin_expr(term.expr, base_values, extra_values);
            let contrib = Self::eval_objective_term(term.weight, val);
            *by_tag.entry(term.tag.clone()).or_insert(0.0) += contrib;
        }
        Ok(by_tag)
    }

    // -----------------------------------------------------------------------
    // Internal validation & exact evaluation primitives
    // -----------------------------------------------------------------------

    fn validate_base_values(&self, base_values: &[i64]) -> Result<(), EvalError> {
        if base_values.len() != self.base_var_bounds.len() {
            return Err(EvalError::WrongBaseVarCount {
                expected: self.base_var_bounds.len(),
                got: base_values.len(),
            });
        }
        for (idx, (&value, &bounds)) in base_values
            .iter()
            .zip(self.base_var_bounds.iter())
            .enumerate()
        {
            if !bounds.contains(value) {
                return Err(EvalError::ValueOutOfBounds {
                    var: BaseVarId::new(idx as u32),
                    value,
                    bounds,
                });
            }
        }
        Ok(())
    }

    fn validate_constraint_ids(&self, ids: &[ConstraintId]) -> Result<(), EvalError> {
        let len = self.constraints.len();
        for &id in ids {
            if id.index() >= len {
                return Err(EvalError::InvalidConstraintId(id));
            }
        }
        Ok(())
    }

    fn validate_axis_map_and_out(
        &self,
        axis_map: &ObjectiveAxisMap,
        axis_out: &[f64],
    ) -> Result<(), EvalError> {
        if axis_map.num_objectives() != self.objectives.len() {
            return Err(EvalError::AxisMapObjectiveMismatch {
                expected: axis_map.num_objectives(),
                got: self.objectives.len(),
            });
        }
        if axis_out.len() != axis_map.num_axes() {
            return Err(EvalError::WrongAxisCount {
                expected: axis_map.num_axes(),
                got: axis_out.len(),
            });
        }
        Ok(())
    }

    fn eval_objectives_from_scratch(
        &self,
        base_values: &[i64],
        extra_values: &[i64],
        axis_map: Option<&ObjectiveAxisMap>,
        axis_out: &mut [f64],
    ) -> f64 {
        if axis_map.is_some() {
            axis_out.fill(0.0);
        }
        if self.objectives.is_empty() {
            return 0.0;
        }
        if let Some(map) = axis_map {
            let mut total = 0.0f64;
            for (term, &maybe_ax) in self.objectives.iter().zip(map.term_axes.iter()) {
                let val = self.eval_lin_expr(term.expr, base_values, extra_values);
                let contrib = Self::eval_objective_term(term.weight, val);
                total += contrib;
                if let Some(ax) = maybe_ax {
                    axis_out[ax] += contrib;
                }
            }
            total
        } else {
            let mut total = 0.0f64;
            for term in &self.objectives {
                let val = self.eval_lin_expr(term.expr, base_values, extra_values);
                total += Self::eval_objective_term(term.weight, val);
            }
            total
        }
    }

    fn eval_extras_unchecked(&self, base_values: &[i64], scratch: &mut EvalScratch) {
        scratch.extra_values.clear();
        scratch.extra_values.reserve(self.extra_defs.len());
        for &def in &self.extra_defs {
            let val = self.eval_extra_def(def, base_values, &scratch.extra_values);
            scratch.extra_values.push(val);
        }
    }

    #[inline]
    fn node_value(node: NodeId, base_values: &[i64], extra_values: &[i64]) -> i64 {
        match node {
            NodeId::Base(id) => base_values[id.index()],
            NodeId::Extra(id) => extra_values[id.index()],
        }
    }

    #[inline]
    fn eval_lin_expr(&self, expr: LinExprRef, base_values: &[i64], extra_values: &[i64]) -> i128 {
        let mut acc = expr.constant as i128;
        for &(node, coeff) in self.arena.lin_terms(expr.terms) {
            let v = Self::node_value(node, base_values, extra_values);
            acc = acc.wrapping_add((coeff as i128) * (v as i128));
        }
        acc
    }

    #[inline]
    fn eval_lit(lit: BoolLit, base_values: &[i64], extra_values: &[i64]) -> bool {
        let v = Self::node_value(lit.node(), base_values, extra_values);
        debug_assert!(
            v == 0 || v == 1,
            "boolean literal value {v} not in {{0, 1}}"
        );
        match lit {
            BoolLit::Pos(_) => v != 0,
            BoolLit::Neg(_) => v == 0,
        }
    }

    #[inline]
    fn eval_pred(&self, pred: LinPred, base_values: &[i64], extra_values: &[i64]) -> bool {
        let lhs = self.eval_lin_expr(pred.expr, base_values, extra_values);
        let rhs = pred.rhs as i128;
        match pred.op {
            CmpOp::Leq => lhs <= rhs,
            CmpOp::Geq => lhs >= rhs,
            CmpOp::Eq => lhs == rhs,
        }
    }

    #[inline]
    fn eval_extra_def(&self, def: ExtraDef, base_values: &[i64], extra_values: &[i64]) -> i64 {
        match def {
            ExtraDef::BoolAnd(slice) => i64::from(
                self.arena
                    .bool_lits(slice)
                    .iter()
                    .all(|&lit| Self::eval_lit(lit, base_values, extra_values)),
            ),
            ExtraDef::BoolOr(slice) => i64::from(
                self.arena
                    .bool_lits(slice)
                    .iter()
                    .any(|&lit| Self::eval_lit(lit, base_values, extra_values)),
            ),
            ExtraDef::BoolDot(slice) => {
                i64::from(self.arena.bool_pairs(slice).iter().any(|&(a, b)| {
                    Self::eval_lit(a, base_values, extra_values)
                        && Self::eval_lit(b, base_values, extra_values)
                }))
            }
            ExtraDef::Reify(pred) => i64::from(self.eval_pred(pred, base_values, extra_values)),
            ExtraDef::IntMin(slice) => {
                let mut iter = self.arena.lin_exprs(slice).iter();
                let first = *iter.next().expect("IntMin must be non-empty");
                let mut best = self.eval_lin_expr(first, base_values, extra_values);
                for &expr in iter {
                    let val = self.eval_lin_expr(expr, base_values, extra_values);
                    if val < best {
                        best = val;
                    }
                }
                debug_assert!(
                    i64::try_from(best).is_ok(),
                    "IntMin value {best} overflows i64"
                );
                best as i64
            }
            ExtraDef::IntMax(slice) => {
                let mut iter = self.arena.lin_exprs(slice).iter();
                let first = *iter.next().expect("IntMax must be non-empty");
                let mut best = self.eval_lin_expr(first, base_values, extra_values);
                for &expr in iter {
                    let val = self.eval_lin_expr(expr, base_values, extra_values);
                    if val > best {
                        best = val;
                    }
                }
                debug_assert!(
                    i64::try_from(best).is_ok(),
                    "IntMax value {best} overflows i64"
                );
                best as i64
            }
            ExtraDef::MaxZero(expr) => {
                let val = self.eval_lin_expr(expr, base_values, extra_values).max(0);
                debug_assert!(
                    i64::try_from(val).is_ok(),
                    "MaxZero value {val} overflows i64"
                );
                val as i64
            }
            ExtraDef::Abs(expr) => {
                let val = self.eval_lin_expr(expr, base_values, extra_values).abs();
                debug_assert!(i64::try_from(val).is_ok(), "Abs value {val} overflows i64");
                val as i64
            }
        }
    }

    #[inline]
    fn eval_constraint(
        &self,
        expr: ConstraintExpr,
        base_values: &[i64],
        extra_values: &[i64],
    ) -> bool {
        match expr {
            ConstraintExpr::Linear(pred) => self.eval_pred(pred, base_values, extra_values),
            ConstraintExpr::Implies { cond, target } => {
                !Self::eval_lit(cond, base_values, extra_values)
                    || self.eval_pred(target, base_values, extra_values)
            }
            ConstraintExpr::Infeasible => false,
        }
    }

    #[inline]
    fn eval_objective_term(weight: ObjectiveWeight, val: i128) -> f64 {
        if val == 0 || weight.is_zero() {
            0.0
        } else {
            ((weight.num as f64) * (val as f64)) / (weight.den as f64)
        }
    }
}

impl<B: Hash + Eq, E: Hash + Eq, C, O> IrModel<B, E, C, O> {
    /// Compile a reusable [`CompiledEvaluator`] by cloning this model's evaluation payload.
    pub fn compile_evaluator(&self) -> CompiledEvaluator<B, C, O>
    where
        B: Clone,
        C: Clone,
        O: Clone,
    {
        CompiledEvaluator::from_model(self)
    }

    /// Consume this model and compile a reusable [`CompiledEvaluator`] without cloning.
    pub fn into_evaluator(self) -> CompiledEvaluator<B, C, O> {
        CompiledEvaluator::from_owned_model(self)
    }

    /// Compile a dense [`ObjectiveAxisMap`] mapping each objective term's tag to an axis
    /// index in `0..num_axes` without needing to compile a full [`CompiledEvaluator`].
    pub fn compile_axis_map(
        &self,
        num_axes: usize,
        tag_to_axis: impl FnMut(&O) -> Option<usize>,
    ) -> ObjectiveAxisMap {
        ObjectiveAxisMap::from_objectives(&self.objectives, num_axes, tag_to_axis)
    }
}
