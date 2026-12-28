//! ILP compiler (`IrModel -> collomatique_ilp::Problem`) and transitional
//! adapter (`IrModel -> collomatique_ilp_modeler::Model`).
//!
//! Both backends share the exact same linearization engine (`LinAccum`,
//! `lower_extra_def`, `lower_constraint_expr`, `lower_objective`), differing only
//! in variable naming and in how [`Polarity`] is promoted for `ilp-modeler`'s
//! zero-objective `checker_reconstruction_problem`.

use std::collections::HashMap;
use std::convert::Infallible;
use std::hash::Hash;

use collomatique_ilp::{
    Constraint, LinExpr, Objective, ObjectiveSense, Problem, ProblemBuilder, ProblemDesc,
    UsableData, Variable,
};
use collomatique_ilp_modeler::{ExtraVar, Model, Modeler, Var};

use crate::errors::{EvalError, IlpLoweringError};
use crate::eval::{CompiledEvaluator, EvalScratch};
use crate::model::IrModel;
use crate::polarity::{Polarity, analyze_polarities, constraint_reachable_extras};
use crate::types::{
    BaseVarId, BoolLit, Bounds, CmpOp, ConstraintExpr, ConstraintId, ExtraDef, ExtraId, LinExprRef,
    LinPred, NodeId, SliceRef, VarKind,
};

/// Maximum integer magnitude representable with exact unit precision in IEEE 754 `f64`.
const MAX_EXACT_F64_INT: i128 = 1i128 << 53;

/// Variable identifier emitted by [`lower_to_ilp_problem`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IlpVar<B, E> {
    Base(B),
    Extra(E),
    Helper { owner: E, id: u32 },
}

/// Constraint provenance emitted by [`lower_to_ilp_problem`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IlpConstraintSource<E, C> {
    User { id: ConstraintId, desc: C },
    DefiningExtra { extra: E, index: usize },
}

/// Internal variable space used when pre-lowering extras for [`lower_to_modeler_model_with_log`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum DraftVar<B, E> {
    Base(B),
    Extra(E),
    Helper(u32),
}

/// Deterministic recipe for reconstructing the exact value of a helper variable
/// emitted by [`lower_extra_def`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum HelperRecipe {
    BoolDotPair(BoolLit, BoolLit),
    ReifyEqLeq {
        expr: LinExprRef,
        rhs: i64,
    },
    ReifyEqGeq {
        expr: LinExprRef,
        rhs: i64,
    },
    MaxZeroActive(LinExprRef),
    AbsNonNegative(LinExprRef),
    IntMaxSelector {
        slice: SliceRef<LinExprRef>,
        idx: usize,
    },
    IntMinSelector {
        slice: SliceRef<LinExprRef>,
        idx: usize,
    },
}

/// Compact copyable variable identifier used internally by [`lower_to_ilp_problem_with_desc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum DenseIlpVar {
    Base(BaseVarId),
    Extra(ExtraId),
    Helper(usize),
}

/// Provenance of a single column in a [`ProblemDesc`] emitted by [`lower_to_ilp_problem_with_desc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IlpColSource {
    Base(BaseVarId),
    Extra(ExtraId),
    Helper(HelperRecipe),
}

/// Bidirectional column map between an [`IrModel`] and a lowered [`ProblemDesc`].
///
/// Built in lockstep with [`Problem::get_desc`] by [`lower_to_ilp_problem_with_desc`],
/// enabling O(num_cols) reconstruction of complete feasible MIP starts (base variables,
/// active extras, and every linearization helper) and O(num_base_vars) extraction of
/// integer base assignments without hash lookups on the hot path.
#[derive(Debug, Clone, PartialEq)]
pub struct IlpColumnMap {
    base_cols: Vec<usize>,
    col_sources: Vec<IlpColSource>,
    objective_constant: f64,
}

impl IlpColumnMap {
    /// Total number of columns in the corresponding [`ProblemDesc`].
    #[inline]
    pub fn num_cols(&self) -> usize {
        self.col_sources.len()
    }

    /// Number of base variables in the source [`IrModel`].
    #[inline]
    pub fn num_base_vars(&self) -> usize {
        self.base_cols.len()
    }

    /// Constant offset of the lowered objective function.
    #[inline]
    pub fn objective_constant(&self) -> f64 {
        self.objective_constant
    }

    /// Column index in [`ProblemDesc`] corresponding to `id`, or `None` if out of range.
    #[inline]
    pub fn base_col(&self, id: BaseVarId) -> Option<usize> {
        self.base_cols.get(id.index()).copied()
    }

    /// Slice mapping `BaseVarId::index()` to its column index in [`ProblemDesc`].
    #[inline]
    pub fn base_cols(&self) -> &[usize] {
        &self.base_cols
    }

    /// Reconstruct a complete ILP column vector (in [`ProblemDesc`] column order) from
    /// an integer base-variable assignment.
    ///
    /// Evaluates all extras once via `evaluator.eval_extras` and computes every emitted
    /// linearization helper deterministically in exact `i128` arithmetic.
    pub fn reconstruct_ilp_values<B: Hash + Eq, E: Hash + Eq, C, O>(
        &self,
        model: &IrModel<B, E, C, O>,
        evaluator: &CompiledEvaluator<B, C, O>,
        base_values: &[i64],
        scratch: &mut EvalScratch,
    ) -> Result<Vec<f64>, EvalError> {
        if base_values.len() != self.base_cols.len() {
            return Err(EvalError::WrongBaseVarCount {
                expected: self.base_cols.len(),
                got: base_values.len(),
            });
        }
        let extra_values = evaluator.eval_extras(base_values, scratch)?;
        debug_assert_eq!(model.num_base_vars(), self.base_cols.len());
        debug_assert_eq!(model.num_extras(), extra_values.len());
        let mut out = Vec::with_capacity(self.col_sources.len());
        for &src in &self.col_sources {
            let val = match src {
                IlpColSource::Base(id) => base_values[id.index()] as f64,
                IlpColSource::Extra(id) => extra_values[id.index()] as f64,
                IlpColSource::Helper(recipe) => {
                    eval_helper_recipe(model, recipe, base_values, extra_values)
                }
            };
            out.push(val);
        }
        Ok(out)
    }

    /// Extract and validate integer base-variable values from a full ILP solution vector
    /// ordered according to [`ProblemDesc`].
    ///
    /// Returns `None` if lengths do not match, or if any base-variable entry is non-finite,
    /// deviates from an integer by more than `1e-4`, falls outside exact `i64` range, or
    /// violates the variable's declared bounds.
    pub fn extract_base_values<B: Hash + Eq, E: Hash + Eq, C, O>(
        &self,
        model: &IrModel<B, E, C, O>,
        ilp_solution: &[f64],
    ) -> Option<Vec<i64>> {
        const INTEGRALITY_TOL: f64 = 1e-4;

        if ilp_solution.len() != self.col_sources.len()
            || model.num_base_vars() != self.base_cols.len()
        {
            return None;
        }

        let base_vars = model.base_vars();
        let mut out = Vec::with_capacity(self.base_cols.len());
        for (base_idx, &col) in self.base_cols.iter().enumerate() {
            let raw = *ilp_solution.get(col)?;
            if !raw.is_finite() {
                return None;
            }
            let rounded = raw.round();
            if (raw - rounded).abs() > INTEGRALITY_TOL {
                return None;
            }
            if !(i64::MIN as f64..i64::MAX as f64).contains(&rounded) {
                return None;
            }
            let int_val = rounded as i64;
            if !base_vars[base_idx].1.bounds().contains(int_val) {
                return None;
            }
            out.push(int_val);
        }
        Some(out)
    }
}

#[inline]
fn eval_node_value(node: NodeId, base_values: &[i64], extra_values: &[i64]) -> i64 {
    match node {
        NodeId::Base(id) => base_values[id.index()],
        NodeId::Extra(id) => extra_values[id.index()],
    }
}

#[inline]
fn eval_bool_lit(lit: BoolLit, base_values: &[i64], extra_values: &[i64]) -> bool {
    let v = eval_node_value(lit.node(), base_values, extra_values);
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
fn eval_lin_expr_i128<B: Hash + Eq, E: Hash + Eq, C, O>(
    model: &IrModel<B, E, C, O>,
    expr: LinExprRef,
    base_values: &[i64],
    extra_values: &[i64],
) -> i128 {
    let mut acc = i128::from(expr.constant);
    for &(node, coeff) in model.lin_terms(expr.terms) {
        let v = eval_node_value(node, base_values, extra_values);
        acc += i128::from(coeff) * i128::from(v);
    }
    acc
}

fn eval_helper_recipe<B: Hash + Eq, E: Hash + Eq, C, O>(
    model: &IrModel<B, E, C, O>,
    recipe: HelperRecipe,
    base_values: &[i64],
    extra_values: &[i64],
) -> f64 {
    let active = match recipe {
        HelperRecipe::BoolDotPair(a, b) => {
            eval_bool_lit(a, base_values, extra_values)
                && eval_bool_lit(b, base_values, extra_values)
        }
        HelperRecipe::ReifyEqLeq { expr, rhs } => {
            eval_lin_expr_i128(model, expr, base_values, extra_values) <= i128::from(rhs)
        }
        HelperRecipe::ReifyEqGeq { expr, rhs } => {
            eval_lin_expr_i128(model, expr, base_values, extra_values) >= i128::from(rhs)
        }
        HelperRecipe::MaxZeroActive(expr) => {
            eval_lin_expr_i128(model, expr, base_values, extra_values) > 0
        }
        HelperRecipe::AbsNonNegative(expr) => {
            eval_lin_expr_i128(model, expr, base_values, extra_values) >= 0
        }
        HelperRecipe::IntMaxSelector { slice, idx } => {
            let exprs = model.lin_exprs(slice);
            let mut best_idx = 0usize;
            let mut best_val = eval_lin_expr_i128(model, exprs[0], base_values, extra_values);
            for (i, &e) in exprs.iter().enumerate().skip(1) {
                let v = eval_lin_expr_i128(model, e, base_values, extra_values);
                if v > best_val {
                    best_val = v;
                    best_idx = i;
                }
            }
            idx == best_idx
        }
        HelperRecipe::IntMinSelector { slice, idx } => {
            let exprs = model.lin_exprs(slice);
            let mut best_idx = 0usize;
            let mut best_val = eval_lin_expr_i128(model, exprs[0], base_values, extra_values);
            for (i, &e) in exprs.iter().enumerate().skip(1) {
                let v = eval_lin_expr_i128(model, e, base_values, extra_values);
                if v < best_val {
                    best_val = v;
                    best_idx = i;
                }
            }
            idx == best_idx
        }
    };
    if active { 1.0 } else { 0.0 }
}

#[inline]
fn i128_to_f64_exact(value: i128) -> Result<f64, IlpLoweringError> {
    if !(-MAX_EXACT_F64_INT..=MAX_EXACT_F64_INT).contains(&value) {
        return Err(IlpLoweringError::IntegerPrecisionOverflow { value });
    }
    Ok(value as f64)
}

#[inline]
fn i64_to_f64_exact(value: i64) -> Result<f64, IlpLoweringError> {
    i128_to_f64_exact(i128::from(value))
}

#[inline]
fn base_var_to_ilp(kind: VarKind) -> Result<Variable, IlpLoweringError> {
    match kind {
        VarKind::Bool => Ok(Variable::binary()),
        VarKind::Int { min, max } => Ok(Variable::integer()
            .min(i64_to_f64_exact(min)?)
            .max(i64_to_f64_exact(max)?)),
    }
}

#[inline]
fn extra_var_to_ilp(def: ExtraDef, bounds: Bounds) -> Result<Variable, IlpLoweringError> {
    let min_f = i64_to_f64_exact(bounds.min)?;
    let max_f = i64_to_f64_exact(bounds.max)?;
    let var = match def {
        ExtraDef::BoolAnd(_) | ExtraDef::BoolOr(_) | ExtraDef::BoolDot(_) | ExtraDef::Reify(_) => {
            Variable::integer()
        }
        ExtraDef::MaxZero(_) | ExtraDef::Abs(_) | ExtraDef::IntMin(_) | ExtraDef::IntMax(_) => {
            Variable::continuous()
        }
    };
    Ok(var.min(min_f).max(max_f))
}

// ---------------------------------------------------------------------------
// Internal exact integer linear accumulator
// ---------------------------------------------------------------------------

/// Exact `i128` linear-expression accumulator for constraint lowering.
///
/// Sums duplicate variable keys in checked `i128`, strips only exact zero
/// coefficients (never calls `LinExpr::clean()`), and validates every emitted
/// coefficient and constant against `[-2^53, 2^53]` before casting to `f64`.
struct LinAccum<V: UsableData> {
    terms: HashMap<V, i128>,
    constant: i128,
}

impl<V: UsableData> LinAccum<V> {
    fn new() -> Self {
        Self {
            terms: HashMap::new(),
            constant: 0,
        }
    }

    fn add_const(&mut self, c: i128) -> Result<(), IlpLoweringError> {
        self.constant = self
            .constant
            .checked_add(c)
            .ok_or(IlpLoweringError::ArithmeticOverflow)?;
        Ok(())
    }

    fn add_var(&mut self, var: V, coeff: i128) -> Result<(), IlpLoweringError> {
        if coeff == 0 {
            return Ok(());
        }
        let entry = self.terms.entry(var).or_insert(0);
        *entry = entry
            .checked_add(coeff)
            .ok_or(IlpLoweringError::ArithmeticOverflow)?;
        Ok(())
    }

    fn add_lin_expr<B: Hash + Eq, E: Hash + Eq, C, O>(
        &mut self,
        model: &IrModel<B, E, C, O>,
        expr: LinExprRef,
        scale: i128,
        map_node: &mut impl FnMut(NodeId) -> V,
    ) -> Result<(), IlpLoweringError> {
        if scale == 0 {
            return Ok(());
        }
        let c = i128::from(expr.constant)
            .checked_mul(scale)
            .ok_or(IlpLoweringError::ArithmeticOverflow)?;
        self.add_const(c)?;
        for &(node, coeff) in model.lin_terms(expr.terms) {
            let scaled = i128::from(coeff)
                .checked_mul(scale)
                .ok_or(IlpLoweringError::ArithmeticOverflow)?;
            self.add_var(map_node(node), scaled)?;
        }
        Ok(())
    }

    fn add_bool_lit(
        &mut self,
        lit: BoolLit,
        scale: i128,
        map_node: &mut impl FnMut(NodeId) -> V,
    ) -> Result<(), IlpLoweringError> {
        if scale == 0 {
            return Ok(());
        }
        match lit {
            BoolLit::Pos(node) => self.add_var(map_node(node), scale),
            BoolLit::Neg(node) => {
                self.add_const(scale)?;
                let neg = scale
                    .checked_neg()
                    .ok_or(IlpLoweringError::ArithmeticOverflow)?;
                self.add_var(map_node(node), neg)
            }
        }
    }

    fn into_lin_expr(self) -> Result<LinExpr<V>, IlpLoweringError> {
        let constant = i128_to_f64_exact(self.constant)?;
        let mut coeffs = Vec::with_capacity(self.terms.len());
        for (var, coeff) in self.terms {
            if coeff != 0 {
                coeffs.push((var, i128_to_f64_exact(coeff)?));
            }
        }
        Ok(LinExpr::from_coefficients(coeffs, constant))
    }

    fn leq_zero(self) -> Result<Constraint<V>, IlpLoweringError> {
        let expr = self.into_lin_expr()?;
        Ok(expr.leq(&LinExpr::constant(0.0)))
    }

    fn geq_zero(self) -> Result<Constraint<V>, IlpLoweringError> {
        let expr = self.into_lin_expr()?;
        Ok(expr.geq(&LinExpr::constant(0.0)))
    }

    fn eq_zero(self) -> Result<Constraint<V>, IlpLoweringError> {
        let expr = self.into_lin_expr()?;
        Ok(expr.eq(&LinExpr::constant(0.0)))
    }
}

// ---------------------------------------------------------------------------
// Shared ExtraDef lowering
// ---------------------------------------------------------------------------

enum BoolDotDisjunct<V> {
    Lit(BoolLit),
    Helper(V),
}

fn lower_extra_def<B: Hash + Eq, E: Hash + Eq, C, O, V: UsableData>(
    model: &IrModel<B, E, C, O>,
    extra_id: ExtraId,
    polarity: Polarity,
    map_node: &mut impl FnMut(NodeId) -> V,
    new_helper: &mut impl FnMut(Variable, HelperRecipe) -> V,
) -> Result<Vec<Constraint<V>>, IlpLoweringError> {
    let def = model.extra_def(extra_id);
    let z = map_node(NodeId::Extra(extra_id));
    let mut out = Vec::new();

    match def {
        ExtraDef::BoolAnd(slice) => {
            let lits = model.bool_lits(slice);
            match lits.len() {
                0 => {
                    // z == 1
                    let mut acc = LinAccum::new();
                    acc.add_var(z, 1)?;
                    acc.add_const(-1)?;
                    out.push(acc.eq_zero()?);
                }
                1 => {
                    // z == l_0
                    let mut acc = LinAccum::new();
                    acc.add_var(z, 1)?;
                    acc.add_bool_lit(lits[0], -1, map_node)?;
                    out.push(acc.eq_zero()?);
                }
                k => {
                    // z <= l_i for all i, and sum(l_i) - z <= k - 1
                    for &lit in lits {
                        let mut acc = LinAccum::new();
                        acc.add_var(z.clone(), 1)?;
                        acc.add_bool_lit(lit, -1, map_node)?;
                        out.push(acc.leq_zero()?);
                    }
                    let mut acc = LinAccum::new();
                    for &lit in lits {
                        acc.add_bool_lit(lit, 1, map_node)?;
                    }
                    acc.add_var(z, -1)?;
                    let k_minus_1 =
                        i128::try_from(k - 1).map_err(|_| IlpLoweringError::ArithmeticOverflow)?;
                    acc.add_const(
                        k_minus_1
                            .checked_neg()
                            .ok_or(IlpLoweringError::ArithmeticOverflow)?,
                    )?;
                    out.push(acc.leq_zero()?);
                }
            }
        }

        ExtraDef::BoolOr(slice) => {
            let lits = model.bool_lits(slice);
            match lits.len() {
                0 => {
                    // z == 0
                    let mut acc = LinAccum::new();
                    acc.add_var(z, 1)?;
                    out.push(acc.eq_zero()?);
                }
                1 => {
                    // z == l_0
                    let mut acc = LinAccum::new();
                    acc.add_var(z, 1)?;
                    acc.add_bool_lit(lits[0], -1, map_node)?;
                    out.push(acc.eq_zero()?);
                }
                _ => {
                    // z >= l_i for all i, and z - sum(l_i) <= 0
                    for &lit in lits {
                        let mut acc = LinAccum::new();
                        acc.add_var(z.clone(), 1)?;
                        acc.add_bool_lit(lit, -1, map_node)?;
                        out.push(acc.geq_zero()?);
                    }
                    let mut acc = LinAccum::new();
                    acc.add_var(z, 1)?;
                    for &lit in lits {
                        acc.add_bool_lit(lit, -1, map_node)?;
                    }
                    out.push(acc.leq_zero()?);
                }
            }
        }

        ExtraDef::BoolDot(slice) => {
            let pairs = model.bool_pairs(slice);
            match pairs.len() {
                0 => {
                    let mut acc = LinAccum::new();
                    acc.add_var(z, 1)?;
                    out.push(acc.eq_zero()?);
                }
                1 => {
                    let (a, b) = pairs[0];
                    if a == b {
                        let mut acc = LinAccum::new();
                        acc.add_var(z, 1)?;
                        acc.add_bool_lit(a, -1, map_node)?;
                        out.push(acc.eq_zero()?);
                    } else if a == b.negated() {
                        let mut acc = LinAccum::new();
                        acc.add_var(z, 1)?;
                        out.push(acc.eq_zero()?);
                    } else {
                        emit_and_pair(z, a, b, map_node, &mut out)?;
                    }
                }
                _ => {
                    let mut disjuncts = Vec::with_capacity(pairs.len());
                    for &(a, b) in pairs {
                        if a == b {
                            disjuncts.push(BoolDotDisjunct::Lit(a));
                        } else if a == b.negated() {
                            continue;
                        } else {
                            let h = new_helper(
                                Variable::continuous().min(0.0).max(1.0),
                                HelperRecipe::BoolDotPair(a, b),
                            );
                            emit_and_pair(h.clone(), a, b, map_node, &mut out)?;
                            disjuncts.push(BoolDotDisjunct::Helper(h));
                        }
                    }

                    match disjuncts.len() {
                        0 => {
                            let mut acc = LinAccum::new();
                            acc.add_var(z, 1)?;
                            out.push(acc.eq_zero()?);
                        }
                        1 => {
                            let mut acc = LinAccum::new();
                            acc.add_var(z, 1)?;
                            add_disjunct(&mut acc, &disjuncts[0], -1, map_node)?;
                            out.push(acc.eq_zero()?);
                        }
                        _ => {
                            for d in &disjuncts {
                                let mut acc = LinAccum::new();
                                acc.add_var(z.clone(), 1)?;
                                add_disjunct(&mut acc, d, -1, map_node)?;
                                out.push(acc.geq_zero()?);
                            }
                            let mut acc = LinAccum::new();
                            acc.add_var(z, 1)?;
                            for d in &disjuncts {
                                add_disjunct(&mut acc, d, -1, map_node)?;
                            }
                            out.push(acc.leq_zero()?);
                        }
                    }
                }
            }
        }

        ExtraDef::Reify(LinPred { expr, op, rhs }) => {
            let (lo, hi) = model
                .checked_lin_expr_bounds(expr)
                .ok_or(IlpLoweringError::ArithmeticOverflow)?;
            let rhs_i = i128::from(rhs);

            match op {
                CmpOp::Leq => emit_reify_leq(model, expr, lo, hi, rhs_i, z, map_node, &mut out)?,
                CmpOp::Geq => emit_reify_geq(model, expr, lo, hi, rhs_i, z, map_node, &mut out)?,
                CmpOp::Eq => {
                    if rhs_i < lo || rhs_i > hi {
                        let mut acc = LinAccum::new();
                        acc.add_var(z, 1)?;
                        out.push(acc.eq_zero()?);
                    } else if lo == hi {
                        let mut acc = LinAccum::new();
                        acc.add_var(z, 1)?;
                        acc.add_const(-1)?;
                        out.push(acc.eq_zero()?);
                    } else if lo == rhs_i {
                        emit_reify_leq(model, expr, lo, hi, rhs_i, z, map_node, &mut out)?;
                    } else if hi == rhs_i {
                        emit_reify_geq(model, expr, lo, hi, rhs_i, z, map_node, &mut out)?;
                    } else {
                        let z_leq =
                            new_helper(Variable::binary(), HelperRecipe::ReifyEqLeq { expr, rhs });
                        let z_geq =
                            new_helper(Variable::binary(), HelperRecipe::ReifyEqGeq { expr, rhs });
                        emit_reify_leq(
                            model,
                            expr,
                            lo,
                            hi,
                            rhs_i,
                            z_leq.clone(),
                            map_node,
                            &mut out,
                        )?;
                        emit_reify_geq(
                            model,
                            expr,
                            lo,
                            hi,
                            rhs_i,
                            z_geq.clone(),
                            map_node,
                            &mut out,
                        )?;
                        // z == z_leq + z_geq - 1  <=>  z - z_leq - z_geq + 1 == 0
                        let mut acc = LinAccum::new();
                        acc.add_var(z, 1)?;
                        acc.add_var(z_leq, -1)?;
                        acc.add_var(z_geq, -1)?;
                        acc.add_const(1)?;
                        out.push(acc.eq_zero()?);
                    }
                }
            }
        }

        ExtraDef::MaxZero(expr) => {
            let (lo, hi) = model
                .checked_lin_expr_bounds(expr)
                .ok_or(IlpLoweringError::ArithmeticOverflow)?;

            if hi <= 0 {
                // z == 0
                let mut acc = LinAccum::new();
                acc.add_var(z, 1)?;
                out.push(acc.eq_zero()?);
            } else if lo >= 0 {
                // z == expr
                let mut acc = LinAccum::new();
                acc.add_var(z, 1)?;
                acc.add_lin_expr(model, expr, -1, map_node)?;
                out.push(acc.eq_zero()?);
            } else if polarity == Polarity::PosOnly {
                // z >= expr (z >= 0 comes from variable lower bound)
                let mut acc = LinAccum::new();
                acc.add_var(z, 1)?;
                acc.add_lin_expr(model, expr, -1, map_node)?;
                out.push(acc.geq_zero()?);
            } else {
                // Non-convex: 1 binary helper b
                // z >= expr
                // z - hi*b <= 0
                // z - expr - lo*b <= -lo  <=>  z - expr + (-lo)*b + lo <= 0
                let b = new_helper(Variable::binary(), HelperRecipe::MaxZeroActive(expr));

                let mut c1 = LinAccum::new();
                c1.add_var(z.clone(), 1)?;
                c1.add_lin_expr(model, expr, -1, map_node)?;
                out.push(c1.geq_zero()?);

                let neg_hi = hi
                    .checked_neg()
                    .ok_or(IlpLoweringError::ArithmeticOverflow)?;
                let mut c2 = LinAccum::new();
                c2.add_var(z.clone(), 1)?;
                c2.add_var(b.clone(), neg_hi)?;
                out.push(c2.leq_zero()?);

                let neg_lo = lo
                    .checked_neg()
                    .ok_or(IlpLoweringError::ArithmeticOverflow)?;
                let mut c3 = LinAccum::new();
                c3.add_var(z, 1)?;
                c3.add_lin_expr(model, expr, -1, map_node)?;
                c3.add_var(b, neg_lo)?;
                c3.add_const(lo)?;
                out.push(c3.leq_zero()?);
            }
        }

        ExtraDef::Abs(expr) => {
            let (lo, hi) = model
                .checked_lin_expr_bounds(expr)
                .ok_or(IlpLoweringError::ArithmeticOverflow)?;

            if lo >= 0 {
                // z == expr
                let mut acc = LinAccum::new();
                acc.add_var(z, 1)?;
                acc.add_lin_expr(model, expr, -1, map_node)?;
                out.push(acc.eq_zero()?);
            } else if hi <= 0 {
                // z == -expr  <=>  z + expr == 0
                let mut acc = LinAccum::new();
                acc.add_var(z, 1)?;
                acc.add_lin_expr(model, expr, 1, map_node)?;
                out.push(acc.eq_zero()?);
            } else if polarity == Polarity::PosOnly {
                // z >= expr, z >= -expr
                let mut c1 = LinAccum::new();
                c1.add_var(z.clone(), 1)?;
                c1.add_lin_expr(model, expr, -1, map_node)?;
                out.push(c1.geq_zero()?);

                let mut c2 = LinAccum::new();
                c2.add_var(z, 1)?;
                c2.add_lin_expr(model, expr, 1, map_node)?;
                out.push(c2.geq_zero()?);
            } else {
                // Non-convex: 1 binary helper b
                // z >= expr
                // z >= -expr
                // z - expr - (2*lo)*b <= -2*lo  <=>  z - expr + (-2*lo)*b + 2*lo <= 0
                // z + expr - (2*hi)*b <= 0
                let b = new_helper(Variable::binary(), HelperRecipe::AbsNonNegative(expr));

                let mut c1 = LinAccum::new();
                c1.add_var(z.clone(), 1)?;
                c1.add_lin_expr(model, expr, -1, map_node)?;
                out.push(c1.geq_zero()?);

                let mut c2 = LinAccum::new();
                c2.add_var(z.clone(), 1)?;
                c2.add_lin_expr(model, expr, 1, map_node)?;
                out.push(c2.geq_zero()?);

                let two_lo = lo
                    .checked_mul(2)
                    .ok_or(IlpLoweringError::ArithmeticOverflow)?;
                let neg_two_lo = two_lo
                    .checked_neg()
                    .ok_or(IlpLoweringError::ArithmeticOverflow)?;
                let mut c3 = LinAccum::new();
                c3.add_var(z.clone(), 1)?;
                c3.add_lin_expr(model, expr, -1, map_node)?;
                c3.add_var(b.clone(), neg_two_lo)?;
                c3.add_const(two_lo)?;
                out.push(c3.leq_zero()?);

                let two_hi = hi
                    .checked_mul(2)
                    .ok_or(IlpLoweringError::ArithmeticOverflow)?;
                let neg_two_hi = two_hi
                    .checked_neg()
                    .ok_or(IlpLoweringError::ArithmeticOverflow)?;
                let mut c4 = LinAccum::new();
                c4.add_var(z, 1)?;
                c4.add_lin_expr(model, expr, 1, map_node)?;
                c4.add_var(b, neg_two_hi)?;
                out.push(c4.leq_zero()?);
            }
        }

        ExtraDef::IntMax(slice) => {
            let exprs = model.lin_exprs(slice);
            debug_assert!(!exprs.is_empty(), "IntMax must be non-empty");
            if exprs.len() == 1 {
                let mut acc = LinAccum::new();
                acc.add_var(z, 1)?;
                acc.add_lin_expr(model, exprs[0], -1, map_node)?;
                out.push(acc.eq_zero()?);
            } else {
                let bounds: Vec<(i128, i128)> = exprs
                    .iter()
                    .map(|&e| {
                        model
                            .checked_lin_expr_bounds(e)
                            .ok_or(IlpLoweringError::ArithmeticOverflow)
                    })
                    .collect::<Result<_, _>>()?;

                // Compute top-2 upper bounds for O(k) max_{r != i} hi_r.
                let mut max1_idx = 0usize;
                let mut max1_val = bounds[0].1;
                let mut max2_val = i128::MIN;
                for (i, &(_, hi)) in bounds.iter().enumerate().skip(1) {
                    if hi > max1_val {
                        max2_val = max1_val;
                        max1_val = hi;
                        max1_idx = i;
                    } else if hi > max2_val {
                        max2_val = hi;
                    }
                }
                let max_other = |i: usize| if i == max1_idx { max2_val } else { max1_val };

                // Dominance shortcut: if lo_j >= max_{r != j} hi_r, then z == exprs[j].
                if let Some(j) = (0..exprs.len()).find(|&i| bounds[i].0 >= max_other(i)) {
                    let mut acc = LinAccum::new();
                    acc.add_var(z, 1)?;
                    acc.add_lin_expr(model, exprs[j], -1, map_node)?;
                    out.push(acc.eq_zero()?);
                } else if polarity == Polarity::PosOnly {
                    for &e in exprs {
                        let mut acc = LinAccum::new();
                        acc.add_var(z.clone(), 1)?;
                        acc.add_lin_expr(model, e, -1, map_node)?;
                        out.push(acc.geq_zero()?);
                    }
                } else {
                    let helpers: Vec<V> = (0..exprs.len())
                        .map(|idx| {
                            new_helper(
                                Variable::binary(),
                                HelperRecipe::IntMaxSelector { slice, idx },
                            )
                        })
                        .collect();

                    // sum(b_i) == 1
                    let mut sum_b = LinAccum::new();
                    for b in &helpers {
                        sum_b.add_var(b.clone(), 1)?;
                    }
                    sum_b.add_const(-1)?;
                    out.push(sum_b.eq_zero()?);

                    for (i, &e) in exprs.iter().enumerate() {
                        // z >= exprs[i]
                        let mut c_lb = LinAccum::new();
                        c_lb.add_var(z.clone(), 1)?;
                        c_lb.add_lin_expr(model, e, -1, map_node)?;
                        out.push(c_lb.geq_zero()?);

                        // z - exprs[i] + m_i * b_i <= m_i
                        let m_i = max_other(i)
                            .checked_sub(bounds[i].0)
                            .ok_or(IlpLoweringError::ArithmeticOverflow)?
                            .max(0);
                        let neg_m_i = m_i
                            .checked_neg()
                            .ok_or(IlpLoweringError::ArithmeticOverflow)?;
                        let mut c_ub = LinAccum::new();
                        c_ub.add_var(z.clone(), 1)?;
                        c_ub.add_lin_expr(model, e, -1, map_node)?;
                        c_ub.add_var(helpers[i].clone(), m_i)?;
                        c_ub.add_const(neg_m_i)?;
                        out.push(c_ub.leq_zero()?);
                    }
                }
            }
        }

        ExtraDef::IntMin(slice) => {
            let exprs = model.lin_exprs(slice);
            debug_assert!(!exprs.is_empty(), "IntMin must be non-empty");
            if exprs.len() == 1 {
                let mut acc = LinAccum::new();
                acc.add_var(z, 1)?;
                acc.add_lin_expr(model, exprs[0], -1, map_node)?;
                out.push(acc.eq_zero()?);
            } else {
                let bounds: Vec<(i128, i128)> = exprs
                    .iter()
                    .map(|&e| {
                        model
                            .checked_lin_expr_bounds(e)
                            .ok_or(IlpLoweringError::ArithmeticOverflow)
                    })
                    .collect::<Result<_, _>>()?;

                // Compute bottom-2 lower bounds for O(k) min_{r != i} lo_r.
                let mut min1_idx = 0usize;
                let mut min1_val = bounds[0].0;
                let mut min2_val = i128::MAX;
                for (i, &(lo, _)) in bounds.iter().enumerate().skip(1) {
                    if lo < min1_val {
                        min2_val = min1_val;
                        min1_val = lo;
                        min1_idx = i;
                    } else if lo < min2_val {
                        min2_val = lo;
                    }
                }
                let min_other = |i: usize| if i == min1_idx { min2_val } else { min1_val };

                // Dominance shortcut: if hi_j <= min_{r != j} lo_r, then z == exprs[j].
                if let Some(j) = (0..exprs.len()).find(|&i| bounds[i].1 <= min_other(i)) {
                    let mut acc = LinAccum::new();
                    acc.add_var(z, 1)?;
                    acc.add_lin_expr(model, exprs[j], -1, map_node)?;
                    out.push(acc.eq_zero()?);
                } else if polarity == Polarity::NegOnly {
                    for &e in exprs {
                        let mut acc = LinAccum::new();
                        acc.add_var(z.clone(), 1)?;
                        acc.add_lin_expr(model, e, -1, map_node)?;
                        out.push(acc.leq_zero()?);
                    }
                } else {
                    let helpers: Vec<V> = (0..exprs.len())
                        .map(|idx| {
                            new_helper(
                                Variable::binary(),
                                HelperRecipe::IntMinSelector { slice, idx },
                            )
                        })
                        .collect();

                    // sum(b_i) == 1
                    let mut sum_b = LinAccum::new();
                    for b in &helpers {
                        sum_b.add_var(b.clone(), 1)?;
                    }
                    sum_b.add_const(-1)?;
                    out.push(sum_b.eq_zero()?);

                    for (i, &e) in exprs.iter().enumerate() {
                        // z <= exprs[i]
                        let mut c_ub = LinAccum::new();
                        c_ub.add_var(z.clone(), 1)?;
                        c_ub.add_lin_expr(model, e, -1, map_node)?;
                        out.push(c_ub.leq_zero()?);

                        // z - exprs[i] - m_i * b_i >= -m_i  <=>  z - exprs[i] - m_i * b_i + m_i >= 0
                        let m_i = bounds[i]
                            .1
                            .checked_sub(min_other(i))
                            .ok_or(IlpLoweringError::ArithmeticOverflow)?
                            .max(0);
                        let neg_m_i = m_i
                            .checked_neg()
                            .ok_or(IlpLoweringError::ArithmeticOverflow)?;
                        let mut c_lb = LinAccum::new();
                        c_lb.add_var(z.clone(), 1)?;
                        c_lb.add_lin_expr(model, e, -1, map_node)?;
                        c_lb.add_var(helpers[i].clone(), neg_m_i)?;
                        c_lb.add_const(m_i)?;
                        out.push(c_lb.geq_zero()?);
                    }
                }
            }
        }
    }

    Ok(out)
}

fn emit_and_pair<V: UsableData>(
    target: V,
    a: BoolLit,
    b: BoolLit,
    map_node: &mut impl FnMut(NodeId) -> V,
    out: &mut Vec<Constraint<V>>,
) -> Result<(), IlpLoweringError> {
    // target <= a
    let mut c1 = LinAccum::new();
    c1.add_var(target.clone(), 1)?;
    c1.add_bool_lit(a, -1, map_node)?;
    out.push(c1.leq_zero()?);

    // target <= b
    let mut c2 = LinAccum::new();
    c2.add_var(target.clone(), 1)?;
    c2.add_bool_lit(b, -1, map_node)?;
    out.push(c2.leq_zero()?);

    // a + b - target <= 1
    let mut c3 = LinAccum::new();
    c3.add_bool_lit(a, 1, map_node)?;
    c3.add_bool_lit(b, 1, map_node)?;
    c3.add_var(target, -1)?;
    c3.add_const(-1)?;
    out.push(c3.leq_zero()?);

    Ok(())
}

fn add_disjunct<V: UsableData>(
    acc: &mut LinAccum<V>,
    disjunct: &BoolDotDisjunct<V>,
    scale: i128,
    map_node: &mut impl FnMut(NodeId) -> V,
) -> Result<(), IlpLoweringError> {
    match disjunct {
        BoolDotDisjunct::Lit(lit) => acc.add_bool_lit(*lit, scale, map_node),
        BoolDotDisjunct::Helper(v) => acc.add_var(v.clone(), scale),
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_reify_leq<B: Hash + Eq, E: Hash + Eq, C, O, V: UsableData>(
    model: &IrModel<B, E, C, O>,
    expr: LinExprRef,
    lo: i128,
    hi: i128,
    rhs: i128,
    z: V,
    map_node: &mut impl FnMut(NodeId) -> V,
    out: &mut Vec<Constraint<V>>,
) -> Result<(), IlpLoweringError> {
    if hi <= rhs {
        let mut acc = LinAccum::new();
        acc.add_var(z, 1)?;
        acc.add_const(-1)?;
        out.push(acc.eq_zero()?);
        return Ok(());
    }
    if lo > rhs {
        let mut acc = LinAccum::new();
        acc.add_var(z, 1)?;
        out.push(acc.eq_zero()?);
        return Ok(());
    }
    let rhs_plus_1 = rhs
        .checked_add(1)
        .ok_or(IlpLoweringError::ArithmeticOverflow)?;
    if lo == rhs && hi == rhs_plus_1 {
        // expr + z == rhs + 1
        let mut acc = LinAccum::new();
        acc.add_lin_expr(model, expr, 1, map_node)?;
        acc.add_var(z, 1)?;
        acc.add_const(
            rhs_plus_1
                .checked_neg()
                .ok_or(IlpLoweringError::ArithmeticOverflow)?,
        )?;
        out.push(acc.eq_zero()?);
        return Ok(());
    }

    // expr + (hi - rhs)*z <= hi
    let m1 = hi
        .checked_sub(rhs)
        .ok_or(IlpLoweringError::ArithmeticOverflow)?;
    let mut c1 = LinAccum::new();
    c1.add_lin_expr(model, expr, 1, map_node)?;
    c1.add_var(z.clone(), m1)?;
    c1.add_const(
        hi.checked_neg()
            .ok_or(IlpLoweringError::ArithmeticOverflow)?,
    )?;
    out.push(c1.leq_zero()?);

    // expr + (rhs + 1 - lo)*z >= rhs + 1
    let m2 = rhs_plus_1
        .checked_sub(lo)
        .ok_or(IlpLoweringError::ArithmeticOverflow)?;
    let mut c2 = LinAccum::new();
    c2.add_lin_expr(model, expr, 1, map_node)?;
    c2.add_var(z, m2)?;
    c2.add_const(
        rhs_plus_1
            .checked_neg()
            .ok_or(IlpLoweringError::ArithmeticOverflow)?,
    )?;
    out.push(c2.geq_zero()?);

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_reify_geq<B: Hash + Eq, E: Hash + Eq, C, O, V: UsableData>(
    model: &IrModel<B, E, C, O>,
    expr: LinExprRef,
    lo: i128,
    hi: i128,
    rhs: i128,
    z: V,
    map_node: &mut impl FnMut(NodeId) -> V,
    out: &mut Vec<Constraint<V>>,
) -> Result<(), IlpLoweringError> {
    if lo >= rhs {
        let mut acc = LinAccum::new();
        acc.add_var(z, 1)?;
        acc.add_const(-1)?;
        out.push(acc.eq_zero()?);
        return Ok(());
    }
    if hi < rhs {
        let mut acc = LinAccum::new();
        acc.add_var(z, 1)?;
        out.push(acc.eq_zero()?);
        return Ok(());
    }
    let rhs_minus_1 = rhs
        .checked_sub(1)
        .ok_or(IlpLoweringError::ArithmeticOverflow)?;
    if lo == rhs_minus_1 && hi == rhs {
        // expr - z == rhs - 1
        let mut acc = LinAccum::new();
        acc.add_lin_expr(model, expr, 1, map_node)?;
        acc.add_var(z, -1)?;
        acc.add_const(
            rhs_minus_1
                .checked_neg()
                .ok_or(IlpLoweringError::ArithmeticOverflow)?,
        )?;
        out.push(acc.eq_zero()?);
        return Ok(());
    }

    // expr - (rhs - lo)*z >= lo
    let m1 = rhs
        .checked_sub(lo)
        .ok_or(IlpLoweringError::ArithmeticOverflow)?;
    let neg_m1 = m1
        .checked_neg()
        .ok_or(IlpLoweringError::ArithmeticOverflow)?;
    let mut c1 = LinAccum::new();
    c1.add_lin_expr(model, expr, 1, map_node)?;
    c1.add_var(z.clone(), neg_m1)?;
    c1.add_const(
        lo.checked_neg()
            .ok_or(IlpLoweringError::ArithmeticOverflow)?,
    )?;
    out.push(c1.geq_zero()?);

    // expr - (hi - rhs + 1)*z <= rhs - 1
    let m2 = hi
        .checked_sub(rhs_minus_1)
        .ok_or(IlpLoweringError::ArithmeticOverflow)?;
    let neg_m2 = m2
        .checked_neg()
        .ok_or(IlpLoweringError::ArithmeticOverflow)?;
    let mut c2 = LinAccum::new();
    c2.add_lin_expr(model, expr, 1, map_node)?;
    c2.add_var(z, neg_m2)?;
    c2.add_const(
        rhs_minus_1
            .checked_neg()
            .ok_or(IlpLoweringError::ArithmeticOverflow)?,
    )?;
    out.push(c2.leq_zero()?);

    Ok(())
}

// ---------------------------------------------------------------------------
// Shared ConstraintExpr lowering
// ---------------------------------------------------------------------------

fn lower_constraint_expr<B: Hash + Eq, E: Hash + Eq, C, O, V: UsableData>(
    model: &IrModel<B, E, C, O>,
    expr: ConstraintExpr,
    map_node: &mut impl FnMut(NodeId) -> V,
) -> Result<Vec<Constraint<V>>, IlpLoweringError> {
    match expr {
        ConstraintExpr::Linear(LinPred { expr, op, rhs }) => {
            let mut acc = LinAccum::new();
            acc.add_lin_expr(model, expr, 1, map_node)?;
            let neg_rhs = i128::from(rhs)
                .checked_neg()
                .ok_or(IlpLoweringError::ArithmeticOverflow)?;
            acc.add_const(neg_rhs)?;
            let c = match op {
                CmpOp::Leq => acc.leq_zero()?,
                CmpOp::Geq => acc.geq_zero()?,
                CmpOp::Eq => acc.eq_zero()?,
            };
            Ok(vec![c])
        }

        ConstraintExpr::Implies {
            cond,
            target: LinPred { expr, op, rhs },
        } => {
            let (lo, hi) = model
                .checked_lin_expr_bounds(expr)
                .ok_or(IlpLoweringError::ArithmeticOverflow)?;
            let rhs_i = i128::from(rhs);

            let force_cond_false = |map_node: &mut dyn FnMut(NodeId) -> V| {
                let mut acc = LinAccum::new();
                acc.add_bool_lit(cond, 1, &mut |n| map_node(n))?;
                acc.leq_zero()
            };

            let emit_leq_half = |map_node: &mut dyn FnMut(NodeId) -> V| {
                let m = hi
                    .checked_sub(rhs_i)
                    .ok_or(IlpLoweringError::ArithmeticOverflow)?;
                let mut acc = LinAccum::new();
                acc.add_lin_expr(model, expr, 1, &mut |n| map_node(n))?;
                acc.add_bool_lit(cond, m, &mut |n| map_node(n))?;
                acc.add_const(
                    hi.checked_neg()
                        .ok_or(IlpLoweringError::ArithmeticOverflow)?,
                )?;
                acc.leq_zero()
            };

            let emit_geq_half = |map_node: &mut dyn FnMut(NodeId) -> V| {
                let m = rhs_i
                    .checked_sub(lo)
                    .ok_or(IlpLoweringError::ArithmeticOverflow)?;
                let neg_m = m
                    .checked_neg()
                    .ok_or(IlpLoweringError::ArithmeticOverflow)?;
                let mut acc = LinAccum::new();
                acc.add_lin_expr(model, expr, 1, &mut |n| map_node(n))?;
                acc.add_bool_lit(cond, neg_m, &mut |n| map_node(n))?;
                acc.add_const(
                    lo.checked_neg()
                        .ok_or(IlpLoweringError::ArithmeticOverflow)?,
                )?;
                acc.geq_zero()
            };

            match op {
                CmpOp::Leq => {
                    if hi <= rhs_i {
                        Ok(Vec::new())
                    } else if lo > rhs_i {
                        Ok(vec![force_cond_false(map_node)?])
                    } else {
                        Ok(vec![emit_leq_half(map_node)?])
                    }
                }
                CmpOp::Geq => {
                    if lo >= rhs_i {
                        Ok(Vec::new())
                    } else if hi < rhs_i {
                        Ok(vec![force_cond_false(map_node)?])
                    } else {
                        Ok(vec![emit_geq_half(map_node)?])
                    }
                }
                CmpOp::Eq => {
                    if rhs_i < lo || rhs_i > hi {
                        Ok(vec![force_cond_false(map_node)?])
                    } else if lo == hi {
                        Ok(Vec::new())
                    } else {
                        let mut out = Vec::with_capacity(2);
                        if hi > rhs_i {
                            out.push(emit_leq_half(map_node)?);
                        }
                        if lo < rhs_i {
                            out.push(emit_geq_half(map_node)?);
                        }
                        Ok(out)
                    }
                }
            }
        }

        ConstraintExpr::Infeasible => Ok(vec![LinExpr::constant(1.0).leq(&LinExpr::constant(0.0))]),
    }
}

// ---------------------------------------------------------------------------
// Shared Objective lowering
// ---------------------------------------------------------------------------

fn lower_objective<B: Hash + Eq, E: Hash + Eq, C, O, V: UsableData>(
    model: &IrModel<B, E, C, O>,
    map_node: &mut impl FnMut(NodeId) -> V,
) -> Result<Objective<V>, IlpLoweringError> {
    let mut terms: HashMap<NodeId, f64> = HashMap::new();
    let mut constant: f64 = 0.0;

    for term in model.objectives() {
        if term.weight.is_zero() {
            continue;
        }
        let w = term.weight.to_f64();
        if !w.is_finite() {
            return Err(IlpLoweringError::NonFiniteObjective);
        }
        for &(node, coeff) in model.lin_terms(term.expr.terms) {
            if coeff == 0 {
                continue;
            }
            let c_f = i64_to_f64_exact(coeff)?;
            let delta = w * c_f;
            if !delta.is_finite() {
                return Err(IlpLoweringError::NonFiniteObjective);
            }
            let entry = terms.entry(node).or_insert(0.0);
            *entry += delta;
            if !entry.is_finite() {
                return Err(IlpLoweringError::NonFiniteObjective);
            }
        }
        if term.expr.constant != 0 {
            let k_f = i64_to_f64_exact(term.expr.constant)?;
            let delta = w * k_f;
            if !delta.is_finite() {
                return Err(IlpLoweringError::NonFiniteObjective);
            }
            constant += delta;
            if !constant.is_finite() {
                return Err(IlpLoweringError::NonFiniteObjective);
            }
        }
    }

    let coeffs = terms
        .into_iter()
        .filter(|&(_, c)| c != 0.0)
        .map(|(node, c)| (map_node(node), c));
    let lin_expr = LinExpr::from_coefficients(coeffs, constant);
    Ok(Objective::new(lin_expr, ObjectiveSense::Minimize))
}

// ---------------------------------------------------------------------------
// Public Backend 1: IrModel -> collomatique_ilp::Problem / ProblemDesc
// ---------------------------------------------------------------------------

fn lower_to_ilp_problem_inner<B, E, C, O, V, CS>(
    model: &IrModel<B, E, C, O>,
    mut map_node: impl FnMut(NodeId) -> V,
    mut make_helper: impl FnMut(ExtraId, u32, HelperRecipe) -> V,
    mut make_extra_src: impl FnMut(ExtraId, usize) -> CS,
    mut make_user_src: impl FnMut(ConstraintId, &C) -> CS,
) -> Result<Problem<V, CS>, IlpLoweringError>
where
    B: Hash + Eq,
    E: Hash + Eq,
    V: UsableData,
    CS: UsableData,
{
    let polarities = analyze_polarities(model);

    let mut variables: Vec<(V, Variable)> =
        Vec::with_capacity(model.num_base_vars() + model.num_extras());
    let mut constraints = Vec::with_capacity(model.num_constraints() + model.num_extras());

    for (base_id, _name, kind) in model.iter_base_vars() {
        variables.push((map_node(NodeId::Base(base_id)), base_var_to_ilp(kind)?));
    }

    for (extra_id, _extra_name, def, bounds) in model.iter_extras() {
        let polarity = polarities[extra_id.index()];
        if polarity == Polarity::Unused {
            continue;
        }
        variables.push((
            map_node(NodeId::Extra(extra_id)),
            extra_var_to_ilp(def, bounds)?,
        ));
        let mut next_helper_id: u32 = 0;
        let def_constraints = lower_extra_def(
            model,
            extra_id,
            polarity,
            &mut map_node,
            &mut |k, recipe| {
                let id = next_helper_id;
                next_helper_id += 1;
                let var = make_helper(extra_id, id, recipe);
                variables.push((var.clone(), k));
                var
            },
        )?;
        for (index, c) in def_constraints.into_iter().enumerate() {
            constraints.push((c, make_extra_src(extra_id, index)));
        }
    }

    for (idx, (expr, desc)) in model.constraints().iter().enumerate() {
        let id = ConstraintId::new(idx as u32);
        let lowered = lower_constraint_expr(model, *expr, &mut map_node)?;
        for c in lowered {
            constraints.push((c, make_user_src(id, desc)));
        }
    }

    let objective = lower_objective(model, &mut map_node)?;

    let problem = ProblemBuilder::new()
        .set_variables(variables)
        .add_constraints(constraints)
        .set_objective(objective)
        .build()
        .expect("IR model lowering always declares every referenced variable");

    Ok(problem)
}

/// Compile an [`IrModel`] directly into a [`collomatique_ilp::Problem`].
///
/// Uses full polarity analysis ([`analyze_polarities`]) to emit convex, helper-free
/// linearizations for monotone `MaxZero`, `Abs`, `IntMax`, and `IntMin` extras.
#[allow(clippy::type_complexity)]
pub fn lower_to_ilp_problem<B: UsableData, E: UsableData, C: UsableData, O>(
    model: &IrModel<B, E, C, O>,
) -> Result<Problem<IlpVar<B, E>, IlpConstraintSource<E, C>>, IlpLoweringError> {
    lower_to_ilp_problem_inner(
        model,
        |node| match node {
            NodeId::Base(id) => IlpVar::Base(model.base_var_name(id).clone()),
            NodeId::Extra(id) => IlpVar::Extra(model.extra_name(id).clone()),
        },
        |extra_id, id, _recipe| IlpVar::Helper {
            owner: model.extra_name(extra_id).clone(),
            id,
        },
        |extra_id, index| IlpConstraintSource::DefiningExtra {
            extra: model.extra_name(extra_id).clone(),
            index,
        },
        |id, desc| IlpConstraintSource::User {
            id,
            desc: desc.clone(),
        },
    )
}

/// Compile an [`IrModel`] directly into a [`ProblemDesc`] and bidirectional [`IlpColumnMap`].
///
/// Shares the exact same polarity analysis and linearization pipeline as
/// [`lower_to_ilp_problem`], recording the exact [`ProblemDesc`] column index for every
/// base variable, active extra, and linearization helper.
pub fn lower_to_ilp_problem_with_desc<B: Hash + Eq, E: Hash + Eq, C, O>(
    model: &IrModel<B, E, C, O>,
) -> Result<(ProblemDesc, IlpColumnMap), IlpLoweringError> {
    let mut helper_recipes: Vec<HelperRecipe> = Vec::new();
    let problem = lower_to_ilp_problem_inner(
        model,
        |node| match node {
            NodeId::Base(id) => DenseIlpVar::Base(id),
            NodeId::Extra(id) => DenseIlpVar::Extra(id),
        },
        |_extra_id, _local_id, recipe| {
            let idx = helper_recipes.len();
            helper_recipes.push(recipe);
            DenseIlpVar::Helper(idx)
        },
        |_extra_id, _index| (),
        |_id, _desc| (),
    )?;

    let (desc, var_order) = problem.get_desc();
    let mut base_cols = vec![usize::MAX; model.num_base_vars()];
    let mut col_sources = Vec::with_capacity(var_order.len());
    for (col, var) in var_order.into_iter().enumerate() {
        let src = match var {
            DenseIlpVar::Base(id) => {
                base_cols[id.index()] = col;
                IlpColSource::Base(id)
            }
            DenseIlpVar::Extra(id) => IlpColSource::Extra(id),
            DenseIlpVar::Helper(idx) => IlpColSource::Helper(helper_recipes[idx]),
        };
        col_sources.push(src);
    }
    debug_assert!(
        base_cols.iter().all(|&c| c != usize::MAX),
        "every base variable must appear in ProblemDesc"
    );

    let col_map = IlpColumnMap {
        base_cols,
        col_sources,
        objective_constant: desc.objective.constant,
    };
    Ok((desc, col_map))
}

// ---------------------------------------------------------------------------
// Public Backend 2: Transitional adapter IrModel -> collomatique_ilp_modeler::Model
// ---------------------------------------------------------------------------

/// Compile an [`IrModel`] into a [`collomatique_ilp_modeler::Model`].
///
/// Convenience wrapper around [`lower_to_modeler_model_with_log`] with a no-op logger.
pub fn lower_to_modeler_model<B: UsableData, E: UsableData, C: UsableData, O>(
    model: &IrModel<B, E, C, O>,
) -> Result<Model<B, E, C>, IlpLoweringError> {
    lower_to_modeler_model_with_log(model, &mut |_| {})
}

/// Compile an [`IrModel`] into a [`collomatique_ilp_modeler::Model`], forwarding
/// progress messages to `log`.
///
/// Every extra reachable from at least one constraint ([`constraint_reachable_extras`])
/// is promoted to [`Polarity::Both`] so that `Model::checker_reconstruction_problem`
/// and `Model::checker_solution_from_data` reconstruct exact extra values under a
/// zero objective. Objective-only extras retain their analyzed polarity (so minimized
/// `MaxZero`/`Abs` soft penalties still require zero binary helpers).
pub fn lower_to_modeler_model_with_log<B: UsableData, E: UsableData, C: UsableData, O>(
    model: &IrModel<B, E, C, O>,
    log: &mut dyn FnMut(&str),
) -> Result<Model<B, E, C>, IlpLoweringError> {
    let mut polarities = analyze_polarities(model);
    let reachable = constraint_reachable_extras(model);
    for (p, &is_constraint_reachable) in polarities.iter_mut().zip(reachable.iter()) {
        if is_constraint_reachable {
            *p = Polarity::Both;
        }
    }

    // 1. Base variables.
    let mut base_vars: HashMap<B, Variable> = HashMap::with_capacity(model.num_base_vars());
    for (name, kind) in model.base_vars() {
        base_vars.insert(name.clone(), base_var_to_ilp(*kind)?);
    }

    // 2. Pre-lower all extras eagerly so errors surface before Modeler::build
    //    and closures do not borrow `model`.
    let mut draft_map_node = |node: NodeId| match node {
        NodeId::Base(id) => DraftVar::Base(model.base_var_name(id).clone()),
        NodeId::Extra(id) => DraftVar::Extra(model.extra_name(id).clone()),
    };

    struct LoweredExtra<B: UsableData, E: UsableData> {
        name: E,
        kind: Variable,
        helper_kinds: Vec<Variable>,
        constraints: Vec<Constraint<DraftVar<B, E>>>,
    }

    let mut lowered_extras: Vec<LoweredExtra<B, E>> = Vec::with_capacity(model.num_extras());
    for (extra_id, extra_name, def, bounds) in model.iter_extras() {
        let polarity = polarities[extra_id.index()];
        if polarity == Polarity::Unused {
            continue;
        }
        let kind = extra_var_to_ilp(def, bounds)?;
        let mut helper_kinds: Vec<Variable> = Vec::new();
        let constraints = lower_extra_def(
            model,
            extra_id,
            polarity,
            &mut draft_map_node,
            &mut |helper_kind, _recipe| {
                let id =
                    u32::try_from(helper_kinds.len()).expect("extra helper count exceeds u32::MAX");
                helper_kinds.push(helper_kind);
                DraftVar::Helper(id)
            },
        )?;
        lowered_extras.push(LoweredExtra {
            name: extra_name.clone(),
            kind,
            helper_kinds,
            constraints,
        });
    }

    // 3. Lower user constraints and objective.
    let mut var_map_node = |node: NodeId| match node {
        NodeId::Base(id) => Var::Base(model.base_var_name(id).clone()),
        NodeId::Extra(id) => Var::Extra(model.extra_name(id).clone()),
    };

    let mut user_constraints: Vec<(Constraint<Var<B, E>>, C)> =
        Vec::with_capacity(model.num_constraints());
    for (expr, desc) in model.constraints() {
        let lowered = lower_constraint_expr(model, *expr, &mut var_map_node)?;
        for c in lowered {
            user_constraints.push((c, desc.clone()));
        }
    }

    let objective = lower_objective(model, &mut var_map_node)?;

    // 4. Populate Modeler and build.
    let mut modeler: Modeler<'_, B, E, C, (), Infallible> = Modeler::new(base_vars);

    for extra in lowered_extras {
        let LoweredExtra {
            name,
            kind,
            helper_kinds,
            constraints,
        } = extra;
        modeler
            .declare_extra(name, kind, move |factory, _ctx, _name| {
                let helpers: Vec<ExtraVar<B, E>> = helper_kinds
                    .into_iter()
                    .map(|hk| factory.new_helper(hk))
                    .collect();
                let translated = constraints
                    .into_iter()
                    .map(|c| {
                        c.into_transmuted(|v| match v {
                            DraftVar::Base(b) => ExtraVar::Base(b),
                            DraftVar::Extra(e) => ExtraVar::Extra(e),
                            DraftVar::Helper(id) => helpers[id as usize].clone(),
                        })
                    })
                    .collect();
                Ok(translated)
            })
            .expect("IR extra names are unique");
    }

    for (c, desc) in user_constraints {
        modeler.add_constraint(c, desc);
    }

    if objective.get_function().coefficients().len() > 0
        || objective.get_function().get_constant() != 0.0
    {
        modeler.add_objective(1.0, objective);
    }

    let built = modeler
        .build_with_log(&(), log)
        .expect("IR model lowering always produces a valid Modeler model");

    Ok(built)
}

// ---------------------------------------------------------------------------
// Convenience methods on IrModel
// ---------------------------------------------------------------------------

impl<B: Hash + Eq, E: Hash + Eq, C, O> IrModel<B, E, C, O> {
    /// Analyze the [`Polarity`] of every extra in this model under minimization.
    pub fn analyze_polarities(&self) -> Vec<Polarity> {
        analyze_polarities(self)
    }

    /// Compile this model into a [`ProblemDesc`] together with an [`IlpColumnMap`].
    pub fn lower_to_ilp_problem_with_desc(
        &self,
    ) -> Result<(ProblemDesc, IlpColumnMap), IlpLoweringError> {
        lower_to_ilp_problem_with_desc(self)
    }
}

impl<B: UsableData, E: UsableData, C: UsableData, O> IrModel<B, E, C, O> {
    /// Compile this model directly into a [`collomatique_ilp::Problem`].
    #[allow(clippy::type_complexity)]
    pub fn lower_to_ilp_problem(
        &self,
    ) -> Result<Problem<IlpVar<B, E>, IlpConstraintSource<E, C>>, IlpLoweringError> {
        lower_to_ilp_problem(self)
    }

    /// Compile this model into a [`collomatique_ilp_modeler::Model`].
    pub fn lower_to_modeler_model(&self) -> Result<Model<B, E, C>, IlpLoweringError> {
        lower_to_modeler_model(self)
    }

    /// Compile this model into a [`collomatique_ilp_modeler::Model`], forwarding
    /// progress messages to `log`.
    pub fn lower_to_modeler_model_with_log(
        &self,
        log: &mut dyn FnMut(&str),
    ) -> Result<Model<B, E, C>, IlpLoweringError> {
        lower_to_modeler_model_with_log(self, log)
    }
}
