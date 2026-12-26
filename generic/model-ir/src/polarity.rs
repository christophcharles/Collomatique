//! DAG polarity and constraint-reachability analysis for [`IrModel`].
//!
//! Under `ObjectiveSense::Minimize`, an extra variable `z = f(x)` has:
//! - [`Polarity::PosOnly`] if relaxing `z = f(x)` to `z >= f(x)` preserves feasibility
//!   and optimal objective value (allowing convex linearizations of `MaxZero`, `Abs`,
//!   and `IntMax` with zero binary helper variables).
//! - [`Polarity::NegOnly`] if relaxing `z = f(x)` to `z <= f(x)` preserves feasibility
//!   and optimal objective value (allowing convex linearization of `IntMin` with zero
//!   binary helper variables).
//! - [`Polarity::Both`] if both directions matter and exact equality is required.
//! - [`Polarity::Unused`] if no active constraint or non-zero-weight objective depends on `z`.

use std::hash::Hash;

use crate::model::IrModel;
use crate::types::{CmpOp, ConstraintExpr, ExtraDef, LinExprRef, LinPred, NodeId};

/// Monotonicity polarity of an extra variable under minimization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Polarity {
    Unused,
    PosOnly,
    NegOnly,
    Both,
}

impl Polarity {
    /// Join two polarities in the lattice `Unused < {PosOnly, NegOnly} < Both`.
    #[inline]
    pub const fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unused, p) | (p, Self::Unused) => p,
            (Self::PosOnly, Self::PosOnly) => Self::PosOnly,
            (Self::NegOnly, Self::NegOnly) => Self::NegOnly,
            _ => Self::Both,
        }
    }

    /// Flip polarity under negation (`PosOnly <-> NegOnly`).
    #[inline]
    pub const fn flip(self) -> Self {
        match self {
            Self::Unused => Self::Unused,
            Self::PosOnly => Self::NegOnly,
            Self::NegOnly => Self::PosOnly,
            Self::Both => Self::Both,
        }
    }

    /// Propagate `self` through multiplication by an integer coefficient `coeff`.
    #[inline]
    pub const fn apply_coeff(self, coeff: i64) -> Self {
        if coeff > 0 {
            self
        } else if coeff < 0 {
            self.flip()
        } else {
            Self::Unused
        }
    }
}

/// Analyze the [`Polarity`] of every extra in `model` under `ObjectiveSense::Minimize`.
///
/// The returned vector is indexed by [`crate::ExtraId::index`].
pub fn analyze_polarities<B: Hash + Eq, E: Hash + Eq, C, O>(
    model: &IrModel<B, E, C, O>,
) -> Vec<Polarity> {
    let mut polarities = vec![Polarity::Unused; model.num_extras()];

    // 1. Seed polarities from constraints.
    for &(expr, _) in model.constraints() {
        match expr {
            ConstraintExpr::Linear(pred) => {
                mark_pred(model, pred, &mut polarities);
            }
            ConstraintExpr::Implies { cond, target } => {
                if let NodeId::Extra(e) = cond.node() {
                    polarities[e.index()] = polarities[e.index()].merge(Polarity::Both);
                }
                mark_pred(model, target, &mut polarities);
            }
            ConstraintExpr::Infeasible => {}
        }
    }

    // 2. Seed polarities from objectives (ObjectiveSense::Minimize).
    for term in model.objectives() {
        if term.weight.is_zero() {
            continue;
        }
        let base = if term.weight.is_positive() {
            Polarity::PosOnly
        } else {
            Polarity::NegOnly
        };
        mark_lin_expr(model, term.expr, base, &mut polarities);
    }

    // 3. Reverse topological pass: every dependency `dep` has `dep.index() < idx`.
    for idx in (0..model.num_extras()).rev() {
        let p = polarities[idx];
        if p == Polarity::Unused {
            continue;
        }
        match model.extra_defs()[idx] {
            ExtraDef::BoolAnd(slice) | ExtraDef::BoolOr(slice) => {
                for &lit in model.bool_lits(slice) {
                    if let NodeId::Extra(dep) = lit.node() {
                        polarities[dep.index()] = polarities[dep.index()].merge(Polarity::Both);
                    }
                }
            }
            ExtraDef::BoolDot(slice) => {
                for &(a, b) in model.bool_pairs(slice) {
                    if let NodeId::Extra(dep) = a.node() {
                        polarities[dep.index()] = polarities[dep.index()].merge(Polarity::Both);
                    }
                    if let NodeId::Extra(dep) = b.node() {
                        polarities[dep.index()] = polarities[dep.index()].merge(Polarity::Both);
                    }
                }
            }
            ExtraDef::Reify(pred) => {
                mark_lin_expr(model, pred.expr, Polarity::Both, &mut polarities);
            }
            ExtraDef::IntMin(slice) | ExtraDef::IntMax(slice) => {
                for &expr in model.lin_exprs(slice) {
                    mark_lin_expr(model, expr, p, &mut polarities);
                }
            }
            ExtraDef::MaxZero(expr) => {
                let (_, hi) = model.lin_expr_bounds(expr);
                if hi > 0 {
                    mark_lin_expr(model, expr, p, &mut polarities);
                }
            }
            ExtraDef::Abs(expr) => {
                let (lo, hi) = model.lin_expr_bounds(expr);
                let propagated = if lo >= 0 {
                    p
                } else if hi <= 0 {
                    p.flip()
                } else {
                    Polarity::Both
                };
                mark_lin_expr(model, expr, propagated, &mut polarities);
            }
        }
    }

    polarities
}

/// Return a boolean mask (indexed by [`crate::ExtraId::index`]) indicating which extras
/// are transitively reachable from at least one constraint in `model`.
pub fn constraint_reachable_extras<B: Hash + Eq, E: Hash + Eq, C, O>(
    model: &IrModel<B, E, C, O>,
) -> Vec<bool> {
    let mut reachable = vec![false; model.num_extras()];

    for &(expr, _) in model.constraints() {
        match expr {
            ConstraintExpr::Linear(pred) => {
                mark_reachable_lin_expr(model, pred.expr, &mut reachable);
            }
            ConstraintExpr::Implies { cond, target } => {
                if let NodeId::Extra(e) = cond.node() {
                    reachable[e.index()] = true;
                }
                mark_reachable_lin_expr(model, target.expr, &mut reachable);
            }
            ConstraintExpr::Infeasible => {}
        }
    }

    for idx in (0..model.num_extras()).rev() {
        if !reachable[idx] {
            continue;
        }
        match model.extra_defs()[idx] {
            ExtraDef::BoolAnd(slice) | ExtraDef::BoolOr(slice) => {
                for &lit in model.bool_lits(slice) {
                    if let NodeId::Extra(dep) = lit.node() {
                        reachable[dep.index()] = true;
                    }
                }
            }
            ExtraDef::BoolDot(slice) => {
                for &(a, b) in model.bool_pairs(slice) {
                    if let NodeId::Extra(dep) = a.node() {
                        reachable[dep.index()] = true;
                    }
                    if let NodeId::Extra(dep) = b.node() {
                        reachable[dep.index()] = true;
                    }
                }
            }
            ExtraDef::Reify(pred) => {
                mark_reachable_lin_expr(model, pred.expr, &mut reachable);
            }
            ExtraDef::IntMin(slice) | ExtraDef::IntMax(slice) => {
                for &expr in model.lin_exprs(slice) {
                    mark_reachable_lin_expr(model, expr, &mut reachable);
                }
            }
            ExtraDef::MaxZero(expr) | ExtraDef::Abs(expr) => {
                mark_reachable_lin_expr(model, expr, &mut reachable);
            }
        }
    }

    reachable
}

#[inline]
fn mark_pred<B: Hash + Eq, E: Hash + Eq, C, O>(
    model: &IrModel<B, E, C, O>,
    pred: LinPred,
    polarities: &mut [Polarity],
) {
    let base = match pred.op {
        CmpOp::Leq => Polarity::PosOnly,
        CmpOp::Geq => Polarity::NegOnly,
        CmpOp::Eq => Polarity::Both,
    };
    mark_lin_expr(model, pred.expr, base, polarities);
}

#[inline]
fn mark_lin_expr<B: Hash + Eq, E: Hash + Eq, C, O>(
    model: &IrModel<B, E, C, O>,
    expr: LinExprRef,
    base: Polarity,
    polarities: &mut [Polarity],
) {
    for &(node, coeff) in model.lin_terms(expr.terms) {
        if let NodeId::Extra(e) = node {
            polarities[e.index()] = polarities[e.index()].merge(base.apply_coeff(coeff));
        }
    }
}

#[inline]
fn mark_reachable_lin_expr<B: Hash + Eq, E: Hash + Eq, C, O>(
    model: &IrModel<B, E, C, O>,
    expr: LinExprRef,
    reachable: &mut [bool],
) {
    for &(node, coeff) in model.lin_terms(expr.terms) {
        if coeff != 0
            && let NodeId::Extra(e) = node
        {
            reachable[e.index()] = true;
        }
    }
}
