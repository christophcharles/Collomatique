use std::collections::{HashMap, HashSet};

use crate::*;

// ---------------------------------------------------------------------------
// Test-only reference evaluator to verify semantic equivalence of specialize
// ---------------------------------------------------------------------------

fn ref_eval_lin_expr<B: UsableData, E: UsableData, C: UsableData, O>(
    model: &IrModel<B, E, C, O>,
    expr: LinExprRef,
    base_vals: &[i64],
    extra_vals: &[i64],
) -> i128 {
    let mut sum = expr.constant as i128;
    for &(node, coeff) in model.lin_terms(expr.terms) {
        let v = match node {
            NodeId::Base(b) => base_vals[b.index()],
            NodeId::Extra(e) => extra_vals[e.index()],
        };
        sum += (coeff as i128) * (v as i128);
    }
    sum
}

fn ref_eval_lit(lit: BoolLit, base_vals: &[i64], extra_vals: &[i64]) -> bool {
    let v = match lit.node() {
        NodeId::Base(b) => base_vals[b.index()],
        NodeId::Extra(e) => extra_vals[e.index()],
    };
    let b = v != 0;
    if lit.is_negated() { !b } else { b }
}

fn ref_eval_pred<B: UsableData, E: UsableData, C: UsableData, O>(
    model: &IrModel<B, E, C, O>,
    pred: LinPred,
    base_vals: &[i64],
    extra_vals: &[i64],
) -> bool {
    let lhs = ref_eval_lin_expr(model, pred.expr, base_vals, extra_vals);
    let rhs = pred.rhs as i128;
    match pred.op {
        CmpOp::Leq => lhs <= rhs,
        CmpOp::Geq => lhs >= rhs,
        CmpOp::Eq => lhs == rhs,
    }
}

/// Evaluates all extras (asserting propagated bounds hold!), returns violated constraint
/// descriptions and exact objective value as `f64`.
fn ref_eval_model<B: UsableData, E: UsableData, C: UsableData, O>(
    model: &IrModel<B, E, C, O>,
    base_vals: &[i64],
) -> (Vec<i64>, Vec<C>, f64) {
    assert_eq!(base_vals.len(), model.num_base_vars());
    let mut extra_vals = Vec::with_capacity(model.num_extras());

    for (id, _, def, bounds) in model.iter_extras() {
        let val: i64 = match def {
            ExtraDef::BoolAnd(s) => i64::from(
                model
                    .bool_lits(s)
                    .iter()
                    .all(|&l| ref_eval_lit(l, base_vals, &extra_vals)),
            ),
            ExtraDef::BoolOr(s) => i64::from(
                model
                    .bool_lits(s)
                    .iter()
                    .any(|&l| ref_eval_lit(l, base_vals, &extra_vals)),
            ),
            ExtraDef::BoolDot(s) => i64::from(model.bool_pairs(s).iter().any(|&(a, b)| {
                ref_eval_lit(a, base_vals, &extra_vals) && ref_eval_lit(b, base_vals, &extra_vals)
            })),
            ExtraDef::Reify(pred) => i64::from(ref_eval_pred(model, pred, base_vals, &extra_vals)),
            ExtraDef::IntMin(s) => model
                .lin_exprs(s)
                .iter()
                .map(|&e| ref_eval_lin_expr(model, e, base_vals, &extra_vals))
                .min()
                .unwrap() as i64,
            ExtraDef::IntMax(s) => model
                .lin_exprs(s)
                .iter()
                .map(|&e| ref_eval_lin_expr(model, e, base_vals, &extra_vals))
                .max()
                .unwrap() as i64,
            ExtraDef::MaxZero(e) => {
                ref_eval_lin_expr(model, e, base_vals, &extra_vals).max(0) as i64
            }
            ExtraDef::Abs(e) => ref_eval_lin_expr(model, e, base_vals, &extra_vals).abs() as i64,
        };
        assert!(
            bounds.contains(val),
            "extra {:?} value {val} outside propagated bounds {:?}",
            model.extra_name(id),
            bounds
        );
        extra_vals.push(val);
    }

    let mut violated = Vec::new();
    for (expr, desc) in model.constraints() {
        let sat = match *expr {
            ConstraintExpr::Linear(pred) => ref_eval_pred(model, pred, base_vals, &extra_vals),
            ConstraintExpr::Implies { cond, target } => {
                !ref_eval_lit(cond, base_vals, &extra_vals)
                    || ref_eval_pred(model, target, base_vals, &extra_vals)
            }
            ConstraintExpr::Infeasible => false,
        };
        if !sat {
            violated.push(desc.clone());
        }
    }

    let mut obj = 0.0f64;
    for term in model.objectives() {
        let val = ref_eval_lin_expr(model, term.expr, base_vals, &extra_vals) as f64;
        obj += term.weight.to_f64() * val;
    }

    (extra_vals, violated, obj)
}

fn assert_topo_and_sorted<B: UsableData, E: UsableData, C: UsableData, O>(
    model: &IrModel<B, E, C, O>,
) {
    let check_lin = |expr: LinExprRef, limit: Option<usize>| {
        let terms = model.lin_terms(expr.terms);
        for w in terms.windows(2) {
            assert!(
                w[0].0 < w[1].0,
                "lin_terms not strictly sorted: {:?}",
                terms
            );
        }
        for &(node, coeff) in terms {
            assert_ne!(coeff, 0, "zero coeff in canonical lin_terms");
            if let (Some(lim), NodeId::Extra(dep)) = (limit, node) {
                assert!(
                    dep.index() < lim,
                    "topological violation: dep {} >= extra {}",
                    dep.index(),
                    lim
                );
            }
        }
    };

    for (id, _, def, _) in model.iter_extras() {
        let lim = Some(id.index());
        match def {
            ExtraDef::BoolAnd(s) | ExtraDef::BoolOr(s) => {
                for &l in model.bool_lits(s) {
                    if let NodeId::Extra(dep) = l.node() {
                        assert!(dep.index() < id.index());
                    }
                }
            }
            ExtraDef::BoolDot(s) => {
                for &(a, b) in model.bool_pairs(s) {
                    if let NodeId::Extra(dep) = a.node() {
                        assert!(dep.index() < id.index());
                    }
                    if let NodeId::Extra(dep) = b.node() {
                        assert!(dep.index() < id.index());
                    }
                }
            }
            ExtraDef::Reify(pred) => check_lin(pred.expr, lim),
            ExtraDef::IntMin(s) | ExtraDef::IntMax(s) => {
                assert!(!s.is_empty());
                for &e in model.lin_exprs(s) {
                    check_lin(e, lim);
                }
            }
            ExtraDef::MaxZero(e) | ExtraDef::Abs(e) => check_lin(e, lim),
        }
    }

    for (c, _) in model.constraints() {
        match *c {
            ConstraintExpr::Linear(p) => check_lin(p.expr, None),
            ConstraintExpr::Implies { target, .. } => check_lin(target.expr, None),
            ConstraintExpr::Infeasible => {}
        }
    }
    for obj in model.objectives() {
        check_lin(obj.expr, None);
    }
}

// ===========================================================================
// 1. Core types & ObjectiveWeight
// ===========================================================================

#[test]
fn types_basic_invariants() {
    struct NotCloneNotDebug;
    let empty: SliceRef<NotCloneNotDebug> = SliceRef::EMPTY;
    let copy = empty;
    assert_eq!(empty, copy);
    assert!(empty.is_empty());
    assert_eq!(empty.len(), 0);
    assert_eq!(empty.range(), 0..0);
    assert!(!format!("{empty:?}").is_empty());

    assert!(LinExprRef::ZERO.is_constant());
    assert_eq!(LinExprRef::constant(-42).constant, -42);

    assert!(VarKind::Bool.is_bool());
    assert!(!VarKind::Int { min: 0, max: 1 }.is_bool());
    assert_eq!(VarKind::Bool.bounds(), Bounds::BOOL);
    assert!(VarKind::Bool.contains(0));
    assert!(VarKind::Bool.contains(1));
    assert!(!VarKind::Bool.contains(2));

    assert_eq!(Bounds::constant(7).is_fixed(), Some(7));
    assert_eq!(Bounds::BOOL.is_fixed(), None);
    assert!(Bounds::BOOL.is_bool_range());
    assert!(Bounds::constant(0).is_bool_range());
    assert!(Bounds::constant(1).is_bool_range());
    assert!(!Bounds { min: -1, max: 1 }.is_bool_range());
    assert!(!Bounds { min: 0, max: 2 }.is_bool_range());
    assert!(!Bounds { min: 1, max: 0 }.is_bool_range());
}

#[test]
fn objective_weight_operations_and_reduced_edge_cases() {
    assert_eq!(ObjectiveWeight::new(1, 0), Err(InvalidObjectiveWeight));
    assert_eq!(ObjectiveWeight::new(0, 0), Err(InvalidObjectiveWeight));
    let w = ObjectiveWeight::new(6, 9).unwrap();
    assert_eq!(w.reduced(), ObjectiveWeight { num: 2, den: 3 });
    assert!(w.is_positive());
    assert!(!w.is_negative());
    assert!(!w.is_zero());
    assert!((w.to_f64() - (2.0 / 3.0)).abs() < 1e-12);

    assert_eq!(
        ObjectiveWeight::new(-6, 9).unwrap().reduced(),
        ObjectiveWeight { num: -2, den: 3 }
    );
    assert_eq!(
        ObjectiveWeight::new(0, 42).unwrap().reduced(),
        ObjectiveWeight::ZERO
    );
    assert_eq!(
        ObjectiveWeight::integer(5),
        ObjectiveWeight { num: 5, den: 1 }
    );
    assert!(ObjectiveWeight::ZERO.is_zero());
    assert!(ObjectiveWeight::integer(-3).is_negative());

    // i64::MIN safety tests
    assert_eq!(
        ObjectiveWeight::new(i64::MIN, 1).unwrap().reduced(),
        ObjectiveWeight {
            num: i64::MIN,
            den: 1
        }
    );
    assert_eq!(
        ObjectiveWeight::new(i64::MIN, 3).unwrap().reduced(),
        ObjectiveWeight {
            num: i64::MIN,
            den: 3
        }
    );
    assert_eq!(
        ObjectiveWeight::new(i64::MIN, 2).unwrap().reduced(),
        ObjectiveWeight {
            num: -(1i64 << 62),
            den: 1
        }
    );
    assert_eq!(
        ObjectiveWeight::new(i64::MIN, 1u64 << 63)
            .unwrap()
            .reduced(),
        ObjectiveWeight { num: -1, den: 1 }
    );
    assert_eq!(
        ObjectiveWeight::new(i64::MIN, u64::MAX).unwrap().reduced(),
        ObjectiveWeight {
            num: i64::MIN,
            den: u64::MAX
        }
    );
    assert_eq!(
        ObjectiveWeight::new(i64::MAX, i64::MAX as u64)
            .unwrap()
            .reduced(),
        ObjectiveWeight::ONE
    );
}

// ===========================================================================
// 2. Builder & Validation
// ===========================================================================

#[test]
fn builder_base_var_and_extra_validation() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    assert_eq!(b.mode(), BuildMode::Full);
    assert!(!b.is_checker_only());

    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    assert_eq!(b.base_var(&"x"), Some(x));
    assert_eq!(b.base_var(&"missing"), None);
    assert_eq!(b.base_var_kind(x), VarKind::Bool);

    assert_eq!(
        b.declare_base_var("x", VarKind::Bool),
        Err(BaseVarError::DuplicateBaseVar("x"))
    );
    assert_eq!(
        b.declare_base_var("bad", VarKind::Int { min: 5, max: 4 }),
        Err(BaseVarError::InvalidBounds {
            var: "bad",
            min: 5,
            max: 4,
        })
    );

    let e1 = b.extra("e1");
    assert!(!b.has_extra_def(e1));
    let def = b.extra_bool_and([BoolLit::Pos(x.into())]);
    b.define_extra_by_id(e1, def).unwrap();
    assert!(b.has_extra_def(e1));
    assert_eq!(b.define_extra_by_id(e1, def), Err(DuplicateExtra("e1")));
    assert_eq!(b.define_extra("e1", def), Err(DuplicateExtra("e1")));
}

#[test]
fn builder_undeclared_extra_and_resolver_error() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let e = b.extra("missing");
    let expr = b.var_expr(e);
    b.add_linear_constraint(LinPred::eq(expr, 1), "c");
    assert_eq!(b.build(), Err(BuildError::UndeclaredExtra("missing")));

    let mut b2: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let e2 = b2.extra("boom");
    b2.force_extra(e2);
    let res = b2.build_with_resolver(|name, _| -> Result<Option<ExtraDef>, String> {
        Err(format!("failed on {name}"))
    });
    assert_eq!(
        res,
        Err(BuildError::ExtraResolverError {
            extra: "boom",
            source: "failed on boom".to_string(),
        })
    );
}

#[test]
fn builder_empty_int_aggregate_errors() {
    for is_min in [true, false] {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let def = if is_min {
            b.extra_int_min([])
        } else {
            b.extra_int_max([])
        };
        let e = b.define_extra("empty_agg", def).unwrap();
        b.force_extra(e);
        assert_eq!(
            b.build(),
            Err(BuildError::EmptyIntAggregate { extra: "empty_agg" })
        );
    }
}

#[test]
fn builder_invalid_objective_weight_and_checker_only_mode() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let ex = b.var_expr(x);
    b.add_objective(ObjectiveWeight::ONE, ex);
    b.add_objective(ObjectiveWeight { num: 3, den: 0 }, ex);
    assert_eq!(
        b.build(),
        Err(BuildError::InvalidObjectiveWeight { index: 1 })
    );

    // In CheckerOnly mode, objectives are ignored and objective-only extras are not expanded.
    let mut bc: IrBuilder<&str, &str, &str, &'static str> =
        IrBuilder::with_mode(BuildMode::CheckerOnly);
    assert!(bc.is_checker_only());
    let x = bc.declare_base_var("x", VarKind::Bool).unwrap();
    let obj_only = bc.extra("obj_only_undeclared");
    let obj_expr = bc.var_expr(obj_only);
    bc.add_objective_tagged(ObjectiveWeight::ONE, obj_expr, "tag");
    let cx = bc.var_expr(x);
    bc.add_linear_constraint(LinPred::leq(cx, 1), "c");
    let model = bc.build().unwrap();
    assert_eq!(model.num_objectives(), 0);
    assert_eq!(model.num_extras(), 0);
    assert_eq!(model.num_constraints(), 1);
}

#[test]
fn builder_non_boolean_literal_validation() {
    // Int [0, 2] in BoolAnd
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let v = b
        .declare_base_var("v", VarKind::Int { min: 0, max: 2 })
        .unwrap();
    let def = b.extra_bool_and([BoolLit::Pos(v.into())]);
    let e = b.define_extra("e", def).unwrap();
    b.force_extra(e);
    assert_eq!(
        b.build(),
        Err(BuildError::NonBooleanLiteral {
            node: NodeRef::Base("v")
        })
    );

    // Int [-1, 1] in Implies.cond
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let v = b
        .declare_base_var("v", VarKind::Int { min: -1, max: 1 })
        .unwrap();
    let ev = b.var_expr(v);
    b.add_implies_constraint(BoolLit::Neg(v.into()), LinPred::leq(ev, 0), "imp");
    assert_eq!(
        b.build(),
        Err(BuildError::NonBooleanLiteral {
            node: NodeRef::Base("v")
        })
    );

    // Non-boolean extra in BoolDot
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let v = b
        .declare_base_var("v", VarKind::Int { min: -2, max: 3 })
        .unwrap();
    let ev = b.var_expr(v);
    let mz = b.define_extra("mz", ExtraDef::MaxZero(ev)).unwrap();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let dot_def = b.extra_bool_dot([(BoolLit::Pos(x.into()), BoolLit::Pos(mz.into()))]);
    let dot = b.define_extra("dot", dot_def).unwrap();
    b.force_extra(dot);
    assert_eq!(
        b.build(),
        Err(BuildError::NonBooleanLiteral {
            node: NodeRef::Extra("mz")
        })
    );

    // Int [0, 1] and Int [0, 0] and Abs with bounds [0, 1] ARE valid boolean literals!
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let a = b
        .declare_base_var("a", VarKind::Int { min: 0, max: 1 })
        .unwrap();
    let c = b
        .declare_base_var("c", VarKind::Int { min: 0, max: 0 })
        .unwrap();
    let d = b
        .declare_base_var("d", VarKind::Int { min: -1, max: 0 })
        .unwrap();
    let ed = b.var_expr(d);
    let abs_d = b.define_extra("abs_d", ExtraDef::Abs(ed)).unwrap();
    let or_def = b.extra_bool_or([
        BoolLit::Pos(a.into()),
        BoolLit::Pos(c.into()),
        BoolLit::Neg(abs_d.into()),
    ]);
    let or_e = b.define_extra("or_e", or_def).unwrap();
    let eor = b.var_expr(or_e);
    b.add_implies_constraint(BoolLit::Pos(or_e.into()), LinPred::geq(eor, 0), "ok");
    let model = b.build().unwrap();
    assert_eq!(
        model.extra_bounds(model.extra_id(&"abs_d").unwrap()),
        Bounds::BOOL
    );
}

// ===========================================================================
// 3. Coalescing & Overflow
// ===========================================================================

#[test]
fn lin_expr_coalescing_sorting_and_builder_ops() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: -10, max: 10 })
        .unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: -10, max: 10 })
        .unwrap();
    let z = b
        .declare_base_var("z", VarKind::Int { min: -10, max: 10 })
        .unwrap();

    let mut lb = LinExprBuilder::with_capacity(4);
    assert!(lb.is_empty());
    lb.add_const(5)
        .add_var(z)
        .add_term(x, 3)
        .sub_var(z) // cancels z!
        .add_term(y, 0) // ignored!
        .add_term(x, -1); // coalesces with 3 -> 2
    assert!(!lb.is_empty());

    let mut other = LinExprBuilder::term(y, 4);
    other.add_const(-2);
    lb.add_scaled(&other, 2); // + 8*y - 4 => constant = 1
    lb.scale(3); // 6*x + 24*y + 3
    lb.negate(); // -6*x - 24*y - 3

    let e_ref = b.push_lin_expr(&lb);
    b.add_linear_constraint(LinPred::leq(e_ref, 0), "c1");

    // i128 intermediate coalescing avoids false overflow: MAX + MAX - MAX = MAX
    let big_ref = b.lin_expr(
        [
            (x.into(), i64::MAX),
            (x.into(), i64::MAX),
            (x.into(), -i64::MAX),
        ],
        0,
    );
    b.add_linear_constraint(LinPred::leq(big_ref, 0), "c2");

    // clear() resets overflow flag
    lb.clear();
    assert!(lb.is_empty());
    lb.add_const(i64::MAX).add_const(1);
    lb.clear();
    lb.add_var(x);
    let clean_ref = b.push_lin_expr(&lb);
    b.add_linear_constraint(LinPred::leq(clean_ref, 5), "c3");

    let model = b.build().unwrap();
    assert_topo_and_sorted(&model);

    let ConstraintExpr::Linear(p1) = model.constraint_expr(ConstraintId::new(0)) else {
        panic!()
    };
    assert_eq!(p1.expr.constant, -3);
    assert_eq!(
        model.lin_terms(p1.expr.terms),
        &[(x.into(), -6), (y.into(), -24)]
    );

    let ConstraintExpr::Linear(p2) = model.constraint_expr(ConstraintId::new(1)) else {
        panic!()
    };
    assert_eq!(model.lin_terms(p2.expr.terms), &[(x.into(), i64::MAX)]);
}

#[test]
fn lin_expr_overflow_and_bound_overflow_errors() {
    // 1. Coalescing overflow
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let e = b.lin_expr([(x.into(), i64::MAX), (x.into(), 1)], 0);
    b.add_linear_constraint(LinPred::leq(e, 0), "c");
    assert_eq!(b.build(), Err(BuildError::ArithmeticOverflow));

    // 2. LinExprBuilder add_const overflow
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let mut lb = LinExprBuilder::constant(i64::MAX);
    lb.add_const(1);
    let e = b.push_lin_expr(&lb);
    b.add_linear_constraint(LinPred::leq(e, 0), "c");
    assert_eq!(b.build(), Err(BuildError::ArithmeticOverflow));

    // 3. LinExprBuilder negate(i64::MIN) overflow
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let mut lb = LinExprBuilder::term(x, i64::MIN);
    lb.negate();
    let e = b.push_lin_expr(&lb);
    b.add_linear_constraint(LinPred::leq(e, 0), "c");
    assert_eq!(b.build(), Err(BuildError::ArithmeticOverflow));

    // 4. LinExprBuilder add_scaled overflow even when factor == 0 if source already overflowed
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let mut src = LinExprBuilder::constant(i64::MAX);
    src.add_const(1);
    let mut dst = LinExprBuilder::new();
    dst.add_scaled(&src, 0);
    let _ = b.push_lin_expr(&dst);
    assert_eq!(b.build(), Err(BuildError::ArithmeticOverflow));

    // 5. BoundOverflow on Abs([i64::MIN, 0])
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b
        .declare_base_var(
            "x",
            VarKind::Int {
                min: i64::MIN,
                max: 0,
            },
        )
        .unwrap();
    let ex = b.var_expr(x);
    let abs_e = b.define_extra("abs_min", ExtraDef::Abs(ex)).unwrap();
    b.force_extra(abs_e);
    assert_eq!(
        b.build(),
        Err(BuildError::BoundOverflow { extra: "abs_min" })
    );

    // 6. BoundOverflow on MaxZero(x + y) exceeding i64::MAX
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b
        .declare_base_var(
            "x",
            VarKind::Int {
                min: 0,
                max: i64::MAX,
            },
        )
        .unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: 0, max: 10 })
        .unwrap();
    let sum = b.sum_expr([x.into(), y.into()]);
    let mz = b.define_extra("mz_big", ExtraDef::MaxZero(sum)).unwrap();
    b.force_extra(mz);
    assert_eq!(
        b.build(),
        Err(BuildError::BoundOverflow { extra: "mz_big" })
    );
}

// ===========================================================================
// 4. Lazy DFS, Cycles, Pruning, & Topological Order
// ===========================================================================

#[test]
fn cycle_detection_self_two_and_stem() {
    // Self-cycle A -> A
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let a = b.extra("A");
    let def = b.extra_bool_and([BoolLit::Pos(a.into())]);
    b.define_extra_by_id(a, def).unwrap();
    b.force_extra(a);
    assert_eq!(
        b.build(),
        Err(BuildError::CyclicExtra {
            cycle: vec!["A", "A"],
        })
    );

    // Stem + cycle: Root -> A -> B -> C -> A
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let root = b.extra("Root");
    let a = b.extra("A");
    let bb = b.extra("B");
    let c = b.extra("C");
    let d_root = b.extra_bool_or([BoolLit::Pos(a.into())]);
    let d_a = b.extra_bool_or([BoolLit::Pos(bb.into())]);
    let d_b = b.extra_bool_or([BoolLit::Pos(c.into())]);
    let d_c = b.extra_bool_or([BoolLit::Pos(a.into())]);
    b.define_extra_by_id(root, d_root).unwrap();
    b.define_extra_by_id(a, d_a).unwrap();
    b.define_extra_by_id(bb, d_b).unwrap();
    b.define_extra_by_id(c, d_c).unwrap();
    b.force_extra(root);
    assert_eq!(
        b.build(),
        Err(BuildError::CyclicExtra {
            cycle: vec!["A", "B", "C", "A"],
        })
    );
}

#[test]
fn lazy_dfs_pruning_diamond_dynamic_interning_and_deep_chain() {
    // 1. Unreachable broken extras are pruned; diamond resolves each extra once;
    //    dynamic interning inside resolver resizes DFS state safely.
    let mut b: IrBuilder<&str, usize, &str> = IrBuilder::new();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let y = b.declare_base_var("y", VarKind::Bool).unwrap();

    // Unreachable cyclic extra 999
    let dead = b.extra(999);
    let dead_def = b.extra_bool_and([BoolLit::Pos(dead.into())]);
    b.define_extra_by_id(dead, dead_def).unwrap();

    // Root extra 3 -> depends on 2 and 1; 2 -> depends on 1 and 0; 1 -> depends on 0.
    // Define 0 eagerly, resolve 1, 2, 3 lazily (interning 2, 1 dynamically inside resolver!).
    let def0 = b.extra_bool_or([BoolLit::Pos(x.into()), BoolLit::Pos(y.into())]);
    b.define_extra(0, def0).unwrap();

    let e3 = b.extra(3);
    // Reference e3 and e0 in reverse order to test post-remap term sorting!
    let e0 = b.extra(0);
    let c_expr = b.lin_expr([(e3.into(), 2), (e0.into(), 1)], 0);
    b.add_linear_constraint(LinPred::leq(c_expr, 3), "c");

    let mut resolve_counts: HashMap<usize, usize> = HashMap::new();
    let model = b
        .build_with_resolver(|&id, ctx| -> Result<Option<ExtraDef>, ()> {
            *resolve_counts.entry(id).or_insert(0) += 1;
            match id {
                3 => {
                    let e2 = ctx.extra(2);
                    let e1 = ctx.extra(1);
                    Ok(Some(ctx.extra_bool_and([
                        BoolLit::Pos(e2.into()),
                        BoolLit::Pos(e1.into()),
                    ])))
                }
                2 => {
                    let e1 = ctx.extra(1);
                    let e0 = ctx.extra(0);
                    Ok(Some(ctx.extra_bool_or([
                        BoolLit::Pos(e1.into()),
                        BoolLit::Pos(e0.into()),
                    ])))
                }
                1 => {
                    let e0 = ctx.extra(0);
                    let xv = ctx.base_var(&"x").unwrap();
                    Ok(Some(ctx.extra_bool_and([
                        BoolLit::Pos(e0.into()),
                        BoolLit::Pos(xv.into()),
                    ])))
                }
                _ => Ok(None),
            }
        })
        .unwrap();

    assert_topo_and_sorted(&model);
    assert_eq!(model.num_extras(), 4);
    assert_eq!(model.extra_id(&999), None);
    // Each lazily resolved extra called exactly once!
    assert_eq!(resolve_counts.get(&0), None); // eagerly defined
    assert_eq!(resolve_counts.get(&1), Some(&1));
    assert_eq!(resolve_counts.get(&2), Some(&1));
    assert_eq!(resolve_counts.get(&3), Some(&1));
    // Verify topological indices: 0 < 1 < 2 < 3
    let id0 = model.extra_id(&0).unwrap();
    let id1 = model.extra_id(&1).unwrap();
    let id2 = model.extra_id(&2).unwrap();
    let id3 = model.extra_id(&3).unwrap();
    assert!(id0 < id1 && id1 < id2 && id2 < id3);

    // 2. Deep chain (5000 extras) — iterative DFS must not overflow stack.
    let mut deep: IrBuilder<&str, usize, &str> = IrBuilder::new();
    let bx = deep.declare_base_var("x", VarKind::Bool).unwrap();
    let root = deep.extra(5000);
    deep.force_extra(root);
    let deep_model = deep
        .build_with_resolver(|&k, ctx| -> Result<Option<ExtraDef>, ()> {
            if k == 0 {
                Ok(Some(ctx.extra_bool_and([BoolLit::Pos(bx.into())])))
            } else {
                let prev = ctx.extra(k - 1);
                Ok(Some(ctx.extra_bool_and([BoolLit::Pos(prev.into())])))
            }
        })
        .unwrap();
    assert_eq!(deep_model.num_extras(), 5001);
    assert_eq!(*deep_model.extra_name(ExtraId::new(0)), 0);
    assert_eq!(*deep_model.extra_name(ExtraId::new(5000)), 5000);
}

// ===========================================================================
// 5. Tight Bound Propagation
// ===========================================================================

#[test]
fn tight_bound_propagation_all_extra_defs() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let zero = b
        .declare_base_var("zero", VarKind::Int { min: 0, max: 0 })
        .unwrap();
    let one = b
        .declare_base_var("one", VarKind::Int { min: 1, max: 1 })
        .unwrap();
    let p = b
        .declare_base_var("p", VarKind::Int { min: 2, max: 5 })
        .unwrap();
    let n = b
        .declare_base_var("n", VarKind::Int { min: -7, max: -3 })
        .unwrap();
    let m = b
        .declare_base_var("m", VarKind::Int { min: -4, max: 6 })
        .unwrap();

    // BoolAnd cases
    let d = b.extra_bool_and([]);
    let and_empty = b.define_extra("and_empty", d).unwrap();
    let d = b.extra_bool_and([BoolLit::Pos(x.into()), BoolLit::Pos(zero.into())]);
    let and_false = b.define_extra("and_false", d).unwrap();
    let d = b.extra_bool_and([BoolLit::Pos(one.into()), BoolLit::Neg(zero.into())]);
    let and_true = b.define_extra("and_true", d).unwrap();
    let d = b.extra_bool_and([BoolLit::Pos(x.into()), BoolLit::Pos(one.into())]);
    let and_gen = b.define_extra("and_gen", d).unwrap();

    // BoolOr cases
    let d = b.extra_bool_or([]);
    let or_empty = b.define_extra("or_empty", d).unwrap();
    let d = b.extra_bool_or([BoolLit::Pos(x.into()), BoolLit::Pos(one.into())]);
    let or_true = b.define_extra("or_true", d).unwrap();
    let d = b.extra_bool_or([BoolLit::Pos(zero.into()), BoolLit::Neg(one.into())]);
    let or_false = b.define_extra("or_false", d).unwrap();

    // BoolDot cases
    let d = b.extra_bool_dot([]);
    let dot_empty = b.define_extra("dot_empty", d).unwrap();
    let d = b.extra_bool_dot([(BoolLit::Pos(x.into()), BoolLit::Neg(x.into()))]);
    let dot_comp = b.define_extra("dot_comp", d).unwrap();
    let d = b.extra_bool_dot([(BoolLit::Pos(one.into()), BoolLit::Neg(zero.into()))]);
    let dot_true = b.define_extra("dot_true", d).unwrap();

    // Reify cases
    let ep = b.var_expr(p); // [2, 5]
    let r_true = b
        .define_extra("r_true", ExtraDef::Reify(LinPred::geq(ep, 2)))
        .unwrap();
    let r_false = b
        .define_extra("r_false", ExtraDef::Reify(LinPred::eq(ep, 10)))
        .unwrap();
    let r_unk = b
        .define_extra("r_unk", ExtraDef::Reify(LinPred::leq(ep, 3)))
        .unwrap();

    // IntMin / IntMax
    let en = b.var_expr(n); // [-7, -3]
    let em = b.var_expr(m); // [-4, 6]
    let d = b.extra_int_min([ep, en, em]);
    let imin = b.define_extra("imin", d).unwrap();
    let d = b.extra_int_max([ep, en, em]);
    let imax = b.define_extra("imax", d).unwrap();

    // MaxZero
    let mz_neg = b.define_extra("mz_neg", ExtraDef::MaxZero(en)).unwrap();
    let mz_strad = b.define_extra("mz_strad", ExtraDef::MaxZero(em)).unwrap();
    let mz_pos = b.define_extra("mz_pos", ExtraDef::MaxZero(ep)).unwrap();

    // Abs
    let abs_pos = b.define_extra("abs_pos", ExtraDef::Abs(ep)).unwrap();
    let abs_neg = b.define_extra("abs_neg", ExtraDef::Abs(en)).unwrap();
    let abs_strad = b.define_extra("abs_strad", ExtraDef::Abs(em)).unwrap();

    // Linear expression with negative coefficient: 2*p - 3*m + 1
    // 2*[2,5] - 3*[-4,6] + 1 = [4,10] + [-18,12] + 1 = [-13, 23]
    let neg_lin = b.lin_expr([(p.into(), 2), (m.into(), -3)], 1);
    let abs_lin = b.define_extra("abs_lin", ExtraDef::Abs(neg_lin)).unwrap();

    for e in [
        and_empty, and_false, and_true, and_gen, or_empty, or_true, or_false, dot_empty, dot_comp,
        dot_true, r_true, r_false, r_unk, imin, imax, mz_neg, mz_strad, mz_pos, abs_pos, abs_neg,
        abs_strad, abs_lin,
    ] {
        b.force_extra(e);
    }

    let model = b.build().unwrap();
    let gb = |name: &str| model.extra_bounds(model.extra_id(&name).unwrap());

    assert_eq!(gb("and_empty"), Bounds::constant(1));
    assert_eq!(gb("and_false"), Bounds::constant(0));
    assert_eq!(gb("and_true"), Bounds::constant(1));
    assert_eq!(gb("and_gen"), Bounds::BOOL);

    assert_eq!(gb("or_empty"), Bounds::constant(0));
    assert_eq!(gb("or_true"), Bounds::constant(1));
    assert_eq!(gb("or_false"), Bounds::constant(0));

    assert_eq!(gb("dot_empty"), Bounds::constant(0));
    assert_eq!(gb("dot_comp"), Bounds::constant(0));
    assert_eq!(gb("dot_true"), Bounds::constant(1));

    assert_eq!(gb("r_true"), Bounds::constant(1));
    assert_eq!(gb("r_false"), Bounds::constant(0));
    assert_eq!(gb("r_unk"), Bounds::BOOL);

    assert_eq!(gb("imin"), Bounds { min: -7, max: -3 });
    assert_eq!(gb("imax"), Bounds { min: 2, max: 6 });

    assert_eq!(gb("mz_neg"), Bounds::constant(0));
    assert_eq!(gb("mz_strad"), Bounds { min: 0, max: 6 });
    assert_eq!(gb("mz_pos"), Bounds { min: 2, max: 5 });

    assert_eq!(gb("abs_pos"), Bounds { min: 2, max: 5 });
    assert_eq!(gb("abs_neg"), Bounds { min: 3, max: 7 });
    assert_eq!(gb("abs_strad"), Bounds { min: 0, max: 6 });
    assert_eq!(gb("abs_lin"), Bounds { min: 0, max: 23 });

    // Check lin_expr_bounds directly on the remapped Abs expression
    let ExtraDef::Abs(remapped_lin) = model.extra_def(model.extra_id(&"abs_lin").unwrap()) else {
        panic!()
    };
    assert_eq!(model.lin_expr_bounds(remapped_lin), (-13, 23));
}

// ===========================================================================
// 6. Specialize & specialize_by_name
// ===========================================================================

#[test]
fn specialize_pin_validation_and_compaction_order() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let a = b.declare_base_var("a", VarKind::Bool).unwrap();
    let bb = b
        .declare_base_var("b", VarKind::Int { min: -2, max: 3 })
        .unwrap();
    let c = b.declare_base_var("c", VarKind::Bool).unwrap();
    let model = b.build().unwrap();

    // InvalidBaseVarId
    assert_eq!(
        model.specialize(&[(BaseVarId::new(99), 0)]),
        Err(SpecializeError::InvalidBaseVarId(BaseVarId::new(99)))
    );

    // UnknownBaseVar
    assert_eq!(
        model.specialize_by_name(&HashMap::from([("ghost", 1)])),
        Err(SpecializeError::UnknownBaseVar("ghost"))
    );

    // ValueOutOfBounds
    assert_eq!(
        model.specialize(&[(a, 2)]),
        Err(SpecializeError::ValueOutOfBounds {
            var: "a",
            value: 2,
            bounds: Bounds::BOOL,
        })
    );
    assert_eq!(
        model.specialize(&[(bb, -3)]),
        Err(SpecializeError::ValueOutOfBounds {
            var: "b",
            value: -3,
            bounds: Bounds { min: -2, max: 3 },
        })
    );

    // ConflictingPin
    assert_eq!(
        model.specialize(&[(bb, 1), (bb, 2)]),
        Err(SpecializeError::ConflictingPin {
            var: "b",
            first: 1,
            second: 2,
        })
    );

    // Duplicate identical pin is idempotent; remaining base vars preserve order [a, c]
    let spec = model.specialize(&[(bb, 2), (bb, 2)]).unwrap();
    assert_eq!(
        spec.base_vars(),
        &[("a", VarKind::Bool), ("c", VarKind::Bool)]
    );
    assert_eq!(spec.base_var_id(&"a"), Some(BaseVarId::new(0)));
    assert_eq!(spec.base_var_id(&"c"), Some(BaseVarId::new(1)));
    assert_eq!(spec.base_var_id(&"b"), None);
    let _ = c;
}

#[test]
fn specialize_bool_dot_complete_matrix_and_two_step_equivalence() {
    // Helper: build a model with a single BoolDot extra constrained to `dot >= 0`?
    // Wait: `dot >= 0` is trivially true so it'd be dropped! Use `dot + guard >= 1`
    // with an unpinned bool `guard` so `dot` stays live unless folded to constant 1.
    let build_dot_case = |make_pairs: &dyn Fn(
        BaseVarId,
        BaseVarId,
        BaseVarId,
        BaseVarId,
        BaseVarId,
        BaseVarId,
    ) -> Vec<(BoolLit, BoolLit)>| {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let p0 = b.declare_base_var("p0", VarKind::Bool).unwrap();
        let p1 = b.declare_base_var("p1", VarKind::Bool).unwrap();
        let a = b.declare_base_var("a", VarKind::Bool).unwrap();
        let bv = b.declare_base_var("b", VarKind::Bool).unwrap();
        let c = b.declare_base_var("c", VarKind::Bool).unwrap();
        let d = b.declare_base_var("d", VarKind::Bool).unwrap();
        let guard = b.declare_base_var("guard", VarKind::Bool).unwrap();

        let pairs = make_pairs(p0, p1, a, bv, c, d);
        let def = b.extra_bool_dot(pairs);
        let dot = b.define_extra("dot", def).unwrap();
        // Constraint: dot + guard == 1 (non-trivial for any dot value 0, 1, or variable!)
        let expr = b.sum_expr([dot.into(), guard.into()]);
        b.add_linear_constraint(LinPred::eq(expr, 1), "check");
        let model = b.build().unwrap();
        (model, p0, p1, a, bv, c, d, guard)
    };

    // Case 1: empty / all false / (l, !l) -> Const(0), constraint becomes guard == 1, 0 extras
    let (m, p0, p1, _, _, _, _, _) = build_dot_case(&|p0, _, a, _, _, _| {
        vec![
            (BoolLit::Pos(p0.into()), BoolLit::Pos(a.into())),
            (BoolLit::Pos(a.into()), BoolLit::Neg(a.into())),
        ]
    });
    let s = m.specialize(&[(p0, 0), (p1, 1)]).unwrap();
    assert_eq!(s.num_extras(), 0);
    assert_eq!(s.num_constraints(), 1);
    let ConstraintExpr::Linear(pred) = s.constraint_expr(ConstraintId::new(0)) else {
        panic!()
    };
    assert_eq!(
        s.lin_terms(pred.expr.terms),
        &[(s.base_var_id(&"guard").unwrap().into(), 1)]
    );
    assert_eq!(pred.rhs, 1);

    // Case 2: (1, 1) short-circuit -> Const(1), constraint becomes guard == 0
    let (m, p0, p1, _, _, _, _, _) = build_dot_case(&|p0, p1, a, bv, _, _| {
        vec![
            (BoolLit::Pos(a.into()), BoolLit::Pos(bv.into())),
            (BoolLit::Pos(p0.into()), BoolLit::Pos(p1.into())),
        ]
    });
    let s = m.specialize(&[(p0, 1), (p1, 1)]).unwrap();
    assert_eq!(s.num_extras(), 0);
    let ConstraintExpr::Linear(pred) = s.constraint_expr(ConstraintId::new(0)) else {
        panic!()
    };
    assert_eq!(pred.rhs, 0);

    // Case 3: complementary unary (1, a) and (1, !a) -> Const(1)
    let (m, p0, p1, _, _, _, _, _) = build_dot_case(&|_, p1, a, _, _, _| {
        vec![
            (BoolLit::Pos(p1.into()), BoolLit::Pos(a.into())),
            (BoolLit::Pos(p1.into()), BoolLit::Neg(a.into())),
        ]
    });
    let s = m.specialize(&[(p0, 0), (p1, 1)]).unwrap();
    assert_eq!(s.num_extras(), 0);
    let ConstraintExpr::Linear(pred) = s.constraint_expr(ConstraintId::new(0)) else {
        panic!()
    };
    assert_eq!(pred.rhs, 0);

    // Case 4: unary-only len 1 -> Alias(a) (and dedup of (1, a), (a, 1), (a, a))
    let (m, p0, p1, _, _, _, _, _) = build_dot_case(&|_, p1, a, _, _, _| {
        vec![
            (BoolLit::Pos(p1.into()), BoolLit::Pos(a.into())),
            (BoolLit::Pos(a.into()), BoolLit::Pos(p1.into())),
            (BoolLit::Pos(a.into()), BoolLit::Pos(a.into())),
        ]
    });
    let s = m.specialize(&[(p0, 0), (p1, 1)]).unwrap();
    assert_eq!(s.num_extras(), 0);
    let ConstraintExpr::Linear(pred) = s.constraint_expr(ConstraintId::new(0)) else {
        panic!()
    };
    assert_eq!(
        s.lin_terms(pred.expr.terms),
        &[
            (s.base_var_id(&"a").unwrap().into(), 1),
            (s.base_var_id(&"guard").unwrap().into(), 1),
        ]
    );
    assert_eq!(pred.rhs, 1);

    // Case 5: unary-only len 1 negated -> NegAlias(a), constraint (1 - a) + guard == 1 => -a + guard == 0
    let (m, p0, p1, _, _, _, _, _) = build_dot_case(&|_, p1, a, _, _, _| {
        vec![(BoolLit::Pos(p1.into()), BoolLit::Neg(a.into()))]
    });
    let s = m.specialize(&[(p0, 0), (p1, 1)]).unwrap();
    assert_eq!(s.num_extras(), 0);
    let ConstraintExpr::Linear(pred) = s.constraint_expr(ConstraintId::new(0)) else {
        panic!()
    };
    assert_eq!(
        s.lin_terms(pred.expr.terms),
        &[
            (s.base_var_id(&"a").unwrap().into(), -1),
            (s.base_var_id(&"guard").unwrap().into(), 1),
        ]
    );
    assert_eq!(pred.rhs, 0);

    // Case 6: unary-only len >= 2 -> BoolOr([a, b])
    let (m, p0, p1, _, _, _, _, _) = build_dot_case(&|_, p1, a, bv, _, _| {
        vec![
            (BoolLit::Pos(p1.into()), BoolLit::Pos(a.into())),
            (BoolLit::Pos(bv.into()), BoolLit::Pos(p1.into())),
        ]
    });
    let s = m.specialize(&[(p0, 0), (p1, 1)]).unwrap();
    assert_eq!(s.num_extras(), 1);
    assert!(matches!(s.extra_def(ExtraId::new(0)), ExtraDef::BoolOr(_)));

    // Case 7: pairs-only len 1 (with duplicate flipped pair) -> BoolAnd([a, b])
    let (m, p0, p1, _, _, _, _, _) = build_dot_case(&|p0, _, a, bv, _, _| {
        vec![
            (BoolLit::Pos(a.into()), BoolLit::Pos(bv.into())),
            (BoolLit::Pos(bv.into()), BoolLit::Pos(a.into())),
            (BoolLit::Pos(p0.into()), BoolLit::Pos(a.into())),
        ]
    });
    let s = m.specialize(&[(p0, 0), (p1, 1)]).unwrap();
    assert_eq!(s.num_extras(), 1);
    assert!(matches!(s.extra_def(ExtraId::new(0)), ExtraDef::BoolAnd(_)));

    // Case 8: pairs-only len >= 2 -> BoolDot
    let (m, p0, p1, _, _, _, _, _) = build_dot_case(&|p0, _, a, bv, c, d| {
        vec![
            (BoolLit::Pos(a.into()), BoolLit::Pos(bv.into())),
            (BoolLit::Pos(c.into()), BoolLit::Pos(d.into())),
            (BoolLit::Pos(p0.into()), BoolLit::Pos(d.into())),
        ]
    });
    let s = m.specialize(&[(p0, 0), (p1, 1)]).unwrap();
    assert_eq!(s.num_extras(), 1);
    let ExtraDef::BoolDot(slice) = s.extra_def(ExtraId::new(0)) else {
        panic!()
    };
    assert_eq!(s.bool_pairs(slice).len(), 2);

    // Case 9: mixed (1, a) + (b, c) -> BoolDot([(a, a), (b, c)]), AND second specialization
    // pinning b = 1 produces the EXACT same IrModel as pinning both at once!
    let (m, p0, p1, _, bv, _, _, _) = build_dot_case(&|_, p1, a, bv, c, _| {
        vec![
            (BoolLit::Pos(p1.into()), BoolLit::Pos(a.into())),
            (BoolLit::Pos(bv.into()), BoolLit::Pos(c.into())),
        ]
    });
    let step1 = m.specialize(&[(p0, 0), (p1, 1)]).unwrap();
    assert_eq!(step1.num_extras(), 1);
    let ExtraDef::BoolDot(slice) = step1.extra_def(ExtraId::new(0)) else {
        panic!(
            "expected mixed BoolDot, got {:?}",
            step1.extra_def(ExtraId::new(0))
        )
    };
    let sa = step1.base_var_id(&"a").unwrap();
    let sb = step1.base_var_id(&"b").unwrap();
    let sc = step1.base_var_id(&"c").unwrap();
    assert_eq!(
        step1.bool_pairs(slice),
        &[
            (BoolLit::Pos(sa.into()), BoolLit::Pos(sa.into())),
            (BoolLit::Pos(sb.into()), BoolLit::Pos(sc.into())),
        ]
    );
    let step2 = step1.specialize(&[(sb, 1)]).unwrap();
    let direct = m.specialize(&[(p0, 0), (p1, 1), (bv, 1)]).unwrap();
    assert_eq!(step2, direct);
    assert!(matches!(
        step2.extra_def(ExtraId::new(0)),
        ExtraDef::BoolOr(_)
    ));
}

#[test]
fn specialize_reify_int_agg_maxzero_abs_constraints_and_objectives() {
    let mut b: IrBuilder<&str, &str, &str, &'static str> = IrBuilder::new();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let y = b.declare_base_var("y", VarKind::Bool).unwrap();
    let u = b
        .declare_base_var("u", VarKind::Int { min: 0, max: 5 })
        .unwrap();
    let v = b
        .declare_base_var("v", VarKind::Int { min: 5, max: 10 })
        .unwrap();
    let w = b
        .declare_base_var("w", VarKind::Int { min: -3, max: 4 })
        .unwrap();
    let pin_a = b.declare_base_var("pin_a", VarKind::Bool).unwrap();

    // Reify single-bool-node folds:
    // 3*x + 2*pin_a >= 4 -> with pin_a = 1: 3*x >= 2 -> Alias(x)
    let r1_expr = b.lin_expr([(x.into(), 3), (pin_a.into(), 2)], 0);
    let r1 = b
        .define_extra("r1", ExtraDef::Reify(LinPred::geq(r1_expr, 4)))
        .unwrap();
    // 2*x + pin_a == 1 -> with pin_a = 0: 2*x == 1 -> Const(0)
    // With pin_a = 1: 2*x == 0 -> NegAlias(x)
    let r2_expr = b.lin_expr([(x.into(), 2), (pin_a.into(), 1)], 0);
    let r2 = b
        .define_extra("r2", ExtraDef::Reify(LinPred::eq(r2_expr, 1)))
        .unwrap();

    // IntMin dominance: min(u [0,5], v [5,10], u) -> u (Alias(u))
    let eu = b.var_expr(u);
    let ev = b.var_expr(v);
    let d = b.extra_int_min([eu, ev, eu]);
    let imin = b.define_extra("imin", d).unwrap();

    // IntMax dominance: max(u [0,5], v [5,10], 3) -> v (Alias(v))
    let d = b.extra_int_max([eu, ev, LinExprRef::constant(3)]);
    let imax = b.define_extra("imax", d).unwrap();

    // MaxZero: max(0, u) -> Alias(u); max(0, -u - 1) -> Const(0)
    let mz_pos = b.define_extra("mz_pos", ExtraDef::MaxZero(eu)).unwrap();
    let neg_u_m1 = b.lin_expr([(u.into(), -1)], -1);
    let mz_neg = b
        .define_extra("mz_neg", ExtraDef::MaxZero(neg_u_m1))
        .unwrap();

    // Abs: |u| -> Alias(u), |-u| -> Alias(u), |x - 1| -> NegAlias(x), |w| kept
    let abs_u = b.define_extra("abs_u", ExtraDef::Abs(eu)).unwrap();
    let neg_u = b.lin_expr([(u.into(), -1)], 0);
    let abs_neg_u = b.define_extra("abs_neg_u", ExtraDef::Abs(neg_u)).unwrap();
    let xm1 = b.lin_expr([(x.into(), 1)], -1);
    let abs_xm1 = b.define_extra("abs_xm1", ExtraDef::Abs(xm1)).unwrap();
    let ew = b.var_expr(w);
    let abs_w = b.define_extra("abs_w", ExtraDef::Abs(ew)).unwrap();

    // Dead extra (used only in a constraint that becomes trivially true!)
    let d = b.extra_bool_or([BoolLit::Pos(x.into()), BoolLit::Pos(y.into())]);
    let dead_or = b.define_extra("dead_or", d).unwrap();

    // Constraints:
    // 1. Implies with false cond (when pin_a = 1, !pin_a is false) -> dropped (prunes dead_or!)
    let edead = b.var_expr(dead_or);
    b.add_implies_constraint(
        BoolLit::Neg(pin_a.into()),
        LinPred::eq(edead, 1),
        "imp_false_cond",
    );
    // 2. Implies with true cond (pin_a = 1) -> becomes Linear
    let sum_xy = b.sum_expr([x.into(), y.into()]);
    b.add_implies_constraint(
        BoolLit::Pos(pin_a.into()),
        LinPred::leq(sum_xy, 1),
        "imp_true_cond",
    );
    // 3. Implies with false target (u >= 99) -> cond == 0 -> Neg(y) == 0 => y == 1
    b.add_implies_constraint(
        BoolLit::Neg(y.into()),
        LinPred::geq(eu, 99),
        "imp_false_target",
    );
    // 4. Implies with true target (u <= 99) -> dropped
    b.add_implies_constraint(
        BoolLit::Pos(x.into()),
        LinPred::leq(eu, 99),
        "imp_true_target",
    );
    // 5. Linear using all folded extras
    let all_e = b.sum_expr([
        r1.into(),
        r2.into(),
        imin.into(),
        imax.into(),
        mz_pos.into(),
        mz_neg.into(),
        abs_u.into(),
        abs_neg_u.into(),
        abs_xm1.into(),
        abs_w.into(),
    ]);
    b.add_linear_constraint(LinPred::leq(all_e, 100), "sum_all");
    // 6. Linear trivially violated -> Infeasible
    let pin_expr = b.var_expr(pin_a);
    b.add_linear_constraint(LinPred::eq(pin_expr, 0), "violated");
    // 7. Existing Infeasible -> kept
    b.add_constraint(ConstraintExpr::Infeasible, "already_infeasible");

    // Objectives:
    // 1. Zero weight -> dropped
    b.add_objective_tagged(ObjectiveWeight::ZERO, eu, "zero_weight");
    // 2. Becomes constant 0 (pin_a - 1 with pin_a = 1) -> dropped
    let pin_m1 = b.lin_expr([(pin_a.into(), 1)], -1);
    b.add_objective_tagged(ObjectiveWeight::ONE, pin_m1, "zero_const");
    // 3. Becomes non-zero constant (3*pin_a + 2 = 5) -> KEPT!
    let pin_nz = b.lin_expr([(pin_a.into(), 3)], 2);
    b.add_objective_tagged(ObjectiveWeight::new(1, 2).unwrap(), pin_nz, "nonzero_const");
    // 4. Uses abs_w -> keeps abs_w live
    let e_absw = b.var_expr(abs_w);
    b.add_objective_tagged(ObjectiveWeight::integer(2), e_absw, "abs_w_obj");

    let model = b.build().unwrap();
    let spec = model.specialize(&[(pin_a, 1)]).unwrap();
    assert_topo_and_sorted(&spec);

    // Only abs_w should survive among extras! (all others folded to Alias/NegAlias/Const or pruned)
    assert_eq!(spec.extra_names(), &["abs_w"]);
    assert_eq!(
        spec.extra_bounds(ExtraId::new(0)),
        Bounds { min: 0, max: 4 }
    );

    // Constraints kept: imp_true_cond, imp_false_target, sum_all (Wait: check if sum_all is
    // trivially <= 100! Max of r1(1)+r2(1)+u(5)+v(10)+u(5)+0+u(5)+u(5)+1+abs_w(4) = 37 <= 100!
    // Yes, sum_all IS trivially true and gets dropped!), violated -> Infeasible, already_infeasible.
    let descs: Vec<&str> = spec.constraints().iter().map(|(_, d)| *d).collect();
    assert_eq!(
        descs,
        vec![
            "imp_true_cond",
            "imp_false_target",
            "violated",
            "already_infeasible"
        ]
    );
    assert!(matches!(
        spec.constraint_expr(ConstraintId::new(0)),
        ConstraintExpr::Linear(_)
    ));
    let ConstraintExpr::Linear(p_y) = spec.constraint_expr(ConstraintId::new(1)) else {
        panic!()
    };
    assert_eq!(p_y.op, CmpOp::Eq);
    assert_eq!(p_y.rhs, 1);
    assert_eq!(
        spec.lin_terms(p_y.expr.terms),
        &[(spec.base_var_id(&"y").unwrap().into(), 1)]
    );
    assert_eq!(
        spec.constraint_expr(ConstraintId::new(2)),
        ConstraintExpr::Infeasible
    );
    assert_eq!(
        spec.constraint_expr(ConstraintId::new(3)),
        ConstraintExpr::Infeasible
    );

    // Objectives kept: nonzero_const (constant = 5) and abs_w_obj
    assert_eq!(spec.num_objectives(), 2);
    assert_eq!(spec.objectives()[0].tag, "nonzero_const");
    assert_eq!(spec.objectives()[0].expr, LinExprRef::constant(5));
    assert_eq!(spec.objectives()[1].tag, "abs_w_obj");
}

#[test]
fn specialize_all_pinned_and_determinism() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let a = b.declare_base_var("a", VarKind::Bool).unwrap();
    let bb = b.declare_base_var("b", VarKind::Bool).unwrap();
    let c = b
        .declare_base_var("c", VarKind::Int { min: -5, max: 5 })
        .unwrap();

    let d = b.extra_bool_dot([(BoolLit::Pos(a.into()), BoolLit::Pos(bb.into()))]);
    let dot = b.define_extra("dot", d).unwrap();
    let ec = b.var_expr(c);
    let ab = b.define_extra("ab", ExtraDef::Abs(ec)).unwrap();

    let s1 = b.lin_expr([(dot.into(), 2), (ab.into(), 1)], 0);
    b.add_linear_constraint(LinPred::eq(s1, 5), "sat_if_5");
    b.add_linear_constraint(LinPred::leq(s1, 3), "violated_if_gt3");
    b.add_objective(ObjectiveWeight::new(3, 2).unwrap(), s1);

    let model = b.build().unwrap();

    // All-pinned: a=1, b=1 -> dot=1; c=-3 -> ab=3; s1 = 2*1 + 3 = 5
    let all1 = model.specialize(&[(a, 1), (bb, 1), (c, -3)]).unwrap();
    let all2 = model.specialize(&[(c, -3), (bb, 1), (a, 1)]).unwrap();
    let all3 = model
        .specialize_by_name(&HashMap::from([("a", 1), ("b", 1), ("c", -3)]))
        .unwrap();
    assert_eq!(all1, all2);
    assert_eq!(all1, all3);

    assert_eq!(all1.num_base_vars(), 0);
    assert_eq!(all1.num_extras(), 0);
    assert_eq!(
        all1.stats(),
        IrStats {
            num_base_vars: 0,
            num_extras: 0,
            num_constraints: 1,
            num_objectives: 1,
            arena_lin_terms: 0,
            arena_bool_lits: 0,
            arena_bool_pairs: 0,
            arena_lin_exprs: 0,
        }
    );
    assert_eq!(
        all1.constraints(),
        &[(ConstraintExpr::Infeasible, "violated_if_gt3")]
    );
    assert_eq!(all1.objectives()[0].expr, LinExprRef::constant(5));
}

#[test]
fn specialize_exhaustive_semantic_equivalence_oracle() {
    // Rich model with ALL 8 ExtraDef variants, ALL 3 ConstraintExpr variants, and multiple objectives.
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x0 = b.declare_base_var("x0", VarKind::Bool).unwrap();
    let x1 = b.declare_base_var("x1", VarKind::Bool).unwrap();
    let x2 = b.declare_base_var("x2", VarKind::Bool).unwrap();
    let x3 = b.declare_base_var("x3", VarKind::Bool).unwrap();
    let k0 = b
        .declare_base_var("k0", VarKind::Int { min: -2, max: 2 })
        .unwrap();
    let k1 = b
        .declare_base_var("k1", VarKind::Int { min: -1, max: 2 })
        .unwrap();

    let d = b.extra_bool_and([BoolLit::Pos(x0.into()), BoolLit::Neg(x1.into())]);
    let e_and = b.define_extra("and", d).unwrap();
    let d = b.extra_bool_or([BoolLit::Pos(x1.into()), BoolLit::Pos(x2.into())]);
    let e_or = b.define_extra("or", d).unwrap();
    let d = b.extra_bool_dot([
        (BoolLit::Pos(x0.into()), BoolLit::Pos(x2.into())),
        (BoolLit::Neg(x1.into()), BoolLit::Pos(x3.into())),
        (BoolLit::Pos(e_and.into()), BoolLit::Pos(e_or.into())),
    ]);
    let e_dot = b.define_extra("dot", d).unwrap();
    let diff = b.lin_expr([(k0.into(), 1), (k1.into(), -1), (x0.into(), 2)], -1);
    let e_reify = b
        .define_extra("reify", ExtraDef::Reify(LinPred::geq(diff, 0)))
        .unwrap();
    let ek0 = b.var_expr(k0);
    let ek1 = b.var_expr(k1);
    let e_sum = b.lin_expr([(k0.into(), 1), (k1.into(), 1)], 0);
    let d = b.extra_int_min([ek0, ek1, LinExprRef::constant(1)]);
    let e_min = b.define_extra("min", d).unwrap();
    let d = b.extra_int_max([ek0, ek1, e_sum]);
    let e_max = b.define_extra("max", d).unwrap();
    let e_mz = b.define_extra("mz", ExtraDef::MaxZero(diff)).unwrap();
    let e_abs = b.define_extra("abs", ExtraDef::Abs(diff)).unwrap();

    let c1 = b.lin_expr([(e_dot.into(), 1), (e_reify.into(), 1)], 0);
    b.add_linear_constraint(LinPred::geq(c1, 1), "c_dot_reify");

    let c2 = b.lin_expr([(e_max.into(), 1), (e_min.into(), -1)], 0);
    b.add_implies_constraint(
        BoolLit::Pos(e_dot.into()),
        LinPred::leq(c2, 2),
        "c_imp_spread",
    );

    let c3 = b.lin_expr([(e_abs.into(), 1), (e_mz.into(), -1)], 0);
    b.add_implies_constraint(
        BoolLit::Neg(e_reify.into()),
        LinPred::leq(c3, 1),
        "c_imp_abs",
    );

    let e_and_expr = b.var_expr(e_and);
    b.add_linear_constraint(LinPred::eq(e_and_expr, 0), "c_and_zero");
    b.add_constraint(ConstraintExpr::Infeasible, "c_infeas");

    let obj1 = b.lin_expr([(e_abs.into(), 2), (e_mz.into(), 1), (x3.into(), -1)], 3);
    b.add_objective(ObjectiveWeight::new(1, 3).unwrap(), obj1);
    let obj2 = b.lin_expr([(e_max.into(), 1), (e_min.into(), -1)], 0);
    b.add_objective(ObjectiveWeight::new(2, 5).unwrap(), obj2);

    let model = b.build().unwrap();
    assert_topo_and_sorted(&model);

    // Test several partial pin sets and verify EVERY assignment of unpinned base vars!
    let pin_sets: Vec<Vec<(BaseVarId, i64)>> = vec![
        vec![],
        vec![(x0, 1)],
        vec![(x0, 0), (x1, 1)],
        vec![(x1, 0), (k0, -2)],
        vec![(x0, 1), (x2, 0), (k1, 2)],
        vec![(x0, 0), (x1, 0), (x2, 1), (x3, 1), (k0, 1), (k1, -1)],
    ];

    for pins in pin_sets {
        let spec = model.specialize(&pins).unwrap();
        assert_topo_and_sorted(&spec);

        let pin_map: HashMap<usize, i64> = pins.iter().map(|&(id, v)| (id.index(), v)).collect();
        let unpinned_indices: Vec<usize> = (0..model.num_base_vars())
            .filter(|idx| !pin_map.contains_key(idx))
            .collect();

        // Enumerate all assignments to unpinned base vars
        let mut ranges: Vec<Vec<i64>> = unpinned_indices
            .iter()
            .map(|&idx| {
                let bounds = model.base_var_bounds(BaseVarId::new(idx as u32));
                (bounds.min..=bounds.max).collect()
            })
            .collect();
        if ranges.is_empty() {
            ranges.push(vec![]);
        }

        let mut stack: Vec<Vec<i64>> = vec![Vec::new()];
        let mut assignments: Vec<Vec<i64>> = Vec::new();
        if unpinned_indices.is_empty() {
            assignments.push(vec![]);
        } else {
            while let Some(prefix) = stack.pop() {
                let depth = prefix.len();
                if depth == unpinned_indices.len() {
                    assignments.push(prefix);
                } else {
                    for &val in &ranges[depth] {
                        let mut next = prefix.clone();
                        next.push(val);
                        stack.push(next);
                    }
                }
            }
        }

        for rem_vals in assignments {
            let mut full_vals = vec![0i64; model.num_base_vars()];
            for (&idx, &v) in &pin_map {
                full_vals[idx] = v;
            }
            for (pos, &orig_idx) in unpinned_indices.iter().enumerate() {
                full_vals[orig_idx] = rem_vals[pos];
            }

            let (_, orig_viol, orig_obj) = ref_eval_model(&model, &full_vals);
            let (_, spec_viol, spec_obj) = ref_eval_model(&spec, &rem_vals);

            let orig_set: HashSet<&str> = orig_viol.into_iter().collect();
            let spec_set: HashSet<&str> = spec_viol.into_iter().collect();
            assert_eq!(
                orig_set, spec_set,
                "constraint violation mismatch for pins={pins:?}, full_vals={full_vals:?}"
            );
            assert!(
                (orig_obj - spec_obj).abs() < 1e-9,
                "objective mismatch ({orig_obj} vs {spec_obj}) for pins={pins:?}, full_vals={full_vals:?}"
            );
        }
    }
}

#[test]
fn specialize_extreme_rhs_normalization_and_overflow() {
    // Normalization in i128: (x + i64::MAX) <= i64::MAX - 5  <=>  x <= -5 (after pin adds constant)
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: -10, max: 10 })
        .unwrap();
    let p = b
        .declare_base_var(
            "p",
            VarKind::Int {
                min: 0,
                max: i64::MAX,
            },
        )
        .unwrap();
    let expr = b.lin_expr([(x.into(), 1), (p.into(), 1)], 10);
    b.add_linear_constraint(LinPred::leq(expr, i64::MAX), "tight");
    let model = b.build().unwrap();

    // Pin p = i64::MAX: raw.constant = i64::MAX + 10 (doesn't fit in i64!),
    // but effective_rhs = i64::MAX - (i64::MAX + 10) = -10 (fits in i64!).
    let spec = model.specialize(&[(p, i64::MAX)]).unwrap();
    let ConstraintExpr::Linear(pred) = spec.constraint_expr(ConstraintId::new(0)) else {
        panic!()
    };
    assert_eq!(pred.expr.constant, 0);
    assert_eq!(pred.rhs, -10);

    // Objective constant overflow during specialization -> SpecializeError::ArithmeticOverflow
    let mut b2: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let p2 = b2
        .declare_base_var(
            "p2",
            VarKind::Int {
                min: 0,
                max: i64::MAX,
            },
        )
        .unwrap();
    let obj_expr = b2.lin_expr([(p2.into(), 1)], 10);
    b2.add_objective(ObjectiveWeight::ONE, obj_expr);
    let m2 = b2.build().unwrap();
    assert_eq!(
        m2.specialize(&[(p2, i64::MAX)]),
        Err(SpecializeError::ArithmeticOverflow)
    );
}

#[test]
fn specialize_bool_and_or_and_int_min_max_edge_cases() {
    // BoolAnd & BoolOr: short-circuit, dedup, {l, !l}, empty, len 1 NegAlias propagation
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let p = b.declare_base_var("p", VarKind::Bool).unwrap();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let y = b.declare_base_var("y", VarKind::Bool).unwrap();
    let g = b.declare_base_var("g", VarKind::Bool).unwrap();

    let d = b.extra_bool_and([
        BoolLit::Pos(p.into()),
        BoolLit::Neg(x.into()),
        BoolLit::Neg(x.into()),
    ]);
    let and_neg = b.define_extra("and_neg", d).unwrap();
    let d = b.extra_bool_and([BoolLit::Pos(x.into()), BoolLit::Neg(x.into())]);
    let and_comp = b.define_extra("and_comp", d).unwrap();
    let d = b.extra_bool_or([BoolLit::Pos(x.into()), BoolLit::Neg(x.into())]);
    let or_comp = b.define_extra("or_comp", d).unwrap();
    let d = b.extra_bool_or([
        BoolLit::Neg(p.into()),
        BoolLit::Pos(y.into()),
        BoolLit::Pos(y.into()),
    ]);
    let or_one = b.define_extra("or_one", d).unwrap();
    let d = b.extra_bool_and([]);
    let and_empty = b.define_extra("and_empty", d).unwrap();
    let d = b.extra_bool_or([]);
    let or_empty = b.define_extra("or_empty", d).unwrap();

    // Downstream constraint referencing all of them:
    // With p = 1: and_neg = 1-x, and_comp = 0, or_comp = 1, or_one = y, and_empty = 1, or_empty = 0
    // Sum = (1-x) + 0 + 1 + y + 1 + 0 + g = -x + y + g + 3 == 2  <=>  -x + y + g == -1
    let sum = b.sum_expr([
        and_neg.into(),
        and_comp.into(),
        or_comp.into(),
        or_one.into(),
        and_empty.into(),
        or_empty.into(),
        g.into(),
    ]);
    b.add_linear_constraint(LinPred::eq(sum, 2), "all_bool_folds");

    let model = b.build().unwrap();
    let spec = model.specialize(&[(p, 1)]).unwrap();
    assert_eq!(spec.num_extras(), 0);
    let ConstraintExpr::Linear(pred) = spec.constraint_expr(ConstraintId::new(0)) else {
        panic!()
    };
    assert_eq!(pred.expr.constant, 0);
    assert_eq!(pred.rhs, -1);
    assert_eq!(
        spec.lin_terms(pred.expr.terms),
        &[
            (spec.base_var_id(&"x").unwrap().into(), -1),
            (spec.base_var_id(&"y").unwrap().into(), 1),
            (spec.base_var_id(&"g").unwrap().into(), 1),
        ]
    );

    // IntMin / IntMax single non-alias expression & constant collapse
    let mut b2: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let k = b2
        .declare_base_var("k", VarKind::Int { min: 0, max: 5 })
        .unwrap();
    let z = b2
        .declare_base_var("z", VarKind::Int { min: 0, max: 20 })
        .unwrap();
    // IntMin([2*k + 1, 100, 50]) -> dominates constants -> IntMin([2*k + 1]) with bounds [1, 11]
    let e_2k1 = b2.lin_expr([(k.into(), 2)], 1);
    let d = b2.extra_int_min([e_2k1, LinExprRef::constant(100), LinExprRef::constant(50)]);
    let min_single = b2.define_extra("min_single", d).unwrap();
    // IntMin([5, 3, z]) -> collapses constants to 3 -> IntMin([3, z]) with bounds [0, 3]
    let ez = b2.var_expr(z);
    let d = b2.extra_int_min([LinExprRef::constant(5), LinExprRef::constant(3), ez]);
    let min_const = b2.define_extra("min_const", d).unwrap();
    // IntMax([5, z]) with z in [0, 20] -> kept; IntMax([25, z]) -> Const(25)
    let d = b2.extra_int_max([LinExprRef::constant(25), ez]);
    let max_const = b2.define_extra("max_const", d).unwrap();

    let c = b2.sum_expr([min_single.into(), min_const.into(), max_const.into()]);
    b2.add_linear_constraint(LinPred::eq(c, 30), "c");
    let m2 = b2.build().unwrap();

    let s1 = m2.specialize(&[]).unwrap();
    assert_eq!(s1.num_extras(), 2); // min_single and min_const survive, max_const folds to 25
    let ms_id = s1.extra_id(&"min_single").unwrap();
    assert_eq!(s1.extra_bounds(ms_id), Bounds { min: 1, max: 11 });
    let ExtraDef::IntMin(ms_slice) = s1.extra_def(ms_id) else {
        panic!()
    };
    assert_eq!(s1.lin_exprs(ms_slice).len(), 1);

    // Second specialize pinning k = 2 collapses min_single to Const(5)!
    let s2 = s1
        .specialize(&[(s1.base_var_id(&"k").unwrap(), 2)])
        .unwrap();
    assert_eq!(s2.extra_names(), &["min_const"]);
    // 5 + min(3, z) + 25 == 30  <=>  min(3, z) == 0
    let ConstraintExpr::Linear(p2) = s2.constraint_expr(ConstraintId::new(0)) else {
        panic!()
    };
    assert_eq!(p2.rhs, 0);
}

#[test]
fn resolver_overflow_and_reexports_smoke() {
    // Overflow triggered inside lazy resolver is surfaced as BuildError::ArithmeticOverflow
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let e = b.extra("ovf");
    b.force_extra(e);
    let res = b.build_with_resolver(|_, ctx| -> Result<Option<ExtraDef>, ()> {
        let mut lb = LinExprBuilder::constant(i64::MAX);
        lb.add_const(1);
        lb.add_var(x);
        let expr = ctx.push_lin_expr(&lb);
        Ok(Some(ExtraDef::MaxZero(expr)))
    });
    assert_eq!(res, Err(BuildError::ArithmeticOverflow));

    // Smoke-check re-exports compile and are accessible at crate root
    #[derive(Debug, Clone, PartialEq, Eq, Hash)]
    struct DummyConstraint;
    impl ViolationImplication for DummyConstraint {
        type CategoryKey = ();
        fn violation_category(&self) -> Option<Self::CategoryKey> {
            None
        }
        fn violation_implies(&self, _other: &Self) -> bool {
            false
        }
    }
    fn _assert_usable<T: UsableData>() {}
    fn _assert_describe<T: DescribeVar>() {}
    _assert_usable::<DummyConstraint>();
    let _blame: MinimalBlame<DummyConstraint> = MinimalBlame::default();
}

// ===========================================================================
// 7. Regression tests for i128 overflow, normalize_pred_rhs, NegAlias, & BoolDot absorption
// ===========================================================================

#[test]
fn abs_i128_min_bound_overflow_no_panic_or_wrap() {
    // 4 vars in [i64::MIN, 0] with coeff (1 << 62): lo = 4 * (-2^125) = -2^127 = i128::MIN, hi = 0.
    // Must return Err(BuildError::BoundOverflow) without panicking or wrapping under opt-level=2.
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let kind = VarKind::Int {
        min: i64::MIN,
        max: 0,
    };
    let x0 = b.declare_base_var("x0", kind).unwrap();
    let x1 = b.declare_base_var("x1", kind).unwrap();
    let x2 = b.declare_base_var("x2", kind).unwrap();
    let x3 = b.declare_base_var("x3", kind).unwrap();
    let c = 1i64 << 62;
    let expr = b.lin_expr(
        [
            (x0.into(), c),
            (x1.into(), c),
            (x2.into(), c),
            (x3.into(), c),
        ],
        0,
    );
    let a = b.define_extra("abs_i128_min", ExtraDef::Abs(expr)).unwrap();
    b.force_extra(a);
    assert_eq!(
        b.build(),
        Err(BuildError::BoundOverflow {
            extra: "abs_i128_min"
        })
    );

    // Same with hi == lo == i128::MIN (exercises checked_neg on hi <= 0).
    let mut b2: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let fixed_min = VarKind::Int {
        min: i64::MIN,
        max: i64::MIN,
    };
    let y0 = b2.declare_base_var("y0", fixed_min).unwrap();
    let y1 = b2.declare_base_var("y1", fixed_min).unwrap();
    let y2 = b2.declare_base_var("y2", fixed_min).unwrap();
    let y3 = b2.declare_base_var("y3", fixed_min).unwrap();
    let expr2 = b2.lin_expr(
        [
            (y0.into(), c),
            (y1.into(), c),
            (y2.into(), c),
            (y3.into(), c),
        ],
        0,
    );
    let a2 = b2
        .define_extra("abs_fixed_i128_min", ExtraDef::Abs(expr2))
        .unwrap();
    b2.force_extra(a2);
    assert_eq!(
        b2.build(),
        Err(BuildError::BoundOverflow {
            extra: "abs_fixed_i128_min"
        })
    );
}

#[test]
fn i128_bound_overflow_in_constraints_and_objectives_build_and_specialize() {
    // 1. Build-time i128 overflow in Linear constraint
    let big = VarKind::Int {
        min: 0,
        max: i64::MAX,
    };
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x0 = b.declare_base_var("x0", big).unwrap();
    let x1 = b.declare_base_var("x1", big).unwrap();
    let x2 = b.declare_base_var("x2", big).unwrap();
    let expr = b.lin_expr(
        [
            (x0.into(), i64::MAX),
            (x1.into(), i64::MAX),
            (x2.into(), i64::MAX),
        ],
        0,
    );
    b.add_linear_constraint(LinPred::leq(expr, 0), "ovf_lin");
    assert_eq!(b.build(), Err(BuildError::ArithmeticOverflow));

    // 2. Build-time i128 overflow in Implies.target
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let cond = b.declare_base_var("cond", VarKind::Bool).unwrap();
    let x0 = b.declare_base_var("x0", big).unwrap();
    let x1 = b.declare_base_var("x1", big).unwrap();
    let x2 = b.declare_base_var("x2", big).unwrap();
    let expr = b.lin_expr(
        [
            (x0.into(), i64::MAX),
            (x1.into(), i64::MAX),
            (x2.into(), i64::MAX),
        ],
        0,
    );
    b.add_implies_constraint(BoolLit::Pos(cond.into()), LinPred::leq(expr, 0), "ovf_imp");
    assert_eq!(b.build(), Err(BuildError::ArithmeticOverflow));

    // 3. Build-time i128 overflow in Objective
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x0 = b.declare_base_var("x0", big).unwrap();
    let x1 = b.declare_base_var("x1", big).unwrap();
    let x2 = b.declare_base_var("x2", big).unwrap();
    let expr = b.lin_expr(
        [
            (x0.into(), i64::MAX),
            (x1.into(), i64::MAX),
            (x2.into(), i64::MAX),
        ],
        0,
    );
    b.add_objective(ObjectiveWeight::ONE, expr);
    assert_eq!(b.build(), Err(BuildError::ArithmeticOverflow));

    // 4. Specialize-time i128 overflow in constraint and objective via NegAlias
    // Build succeeds with min == i128::MIN (4 * -2^125 + 10 * [0, 1] => min = i128::MIN).
    // Pinning p = 1 turns e = (!y AND p) into NegAlias(y) = 1 - y, making term coeff -10
    // so t_min = i128::MIN - 10 overflows i128!
    let make_borderline = |as_objective: bool| {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let neg_kind = VarKind::Int {
            min: i64::MIN,
            max: 0,
        };
        let x0 = b.declare_base_var("x0", neg_kind).unwrap();
        let x1 = b.declare_base_var("x1", neg_kind).unwrap();
        let x2 = b.declare_base_var("x2", neg_kind).unwrap();
        let x3 = b.declare_base_var("x3", neg_kind).unwrap();
        let y = b.declare_base_var("y", VarKind::Bool).unwrap();
        let p = b.declare_base_var("p", VarKind::Bool).unwrap();
        let d = b.extra_bool_and([BoolLit::Neg(y.into()), BoolLit::Pos(p.into())]);
        let e = b.define_extra("e", d).unwrap();
        let c = 1i64 << 62;
        let expr = b.lin_expr(
            [
                (x0.into(), c),
                (x1.into(), c),
                (x2.into(), c),
                (x3.into(), c),
                (e.into(), 10),
            ],
            0,
        );
        if as_objective {
            b.add_objective(ObjectiveWeight::ONE, expr);
        } else {
            b.add_linear_constraint(LinPred::geq(expr, 0), "borderline");
        }
        let model = b.build().unwrap();
        // Verify checked_lin_expr_bounds works cleanly on the built model
        if as_objective {
            assert_eq!(
                model.checked_lin_expr_bounds(model.objectives()[0].expr),
                Some((i128::MIN, 10))
            );
            assert_eq!(
                model.lin_expr_bounds(model.objectives()[0].expr),
                (i128::MIN, 10)
            );
        }
        (model, p)
    };

    let (m_con, p_con) = make_borderline(false);
    assert_eq!(
        m_con.specialize(&[(p_con, 1)]),
        Err(SpecializeError::ArithmeticOverflow)
    );
    let (m_obj, p_obj) = make_borderline(true);
    assert_eq!(
        m_obj.specialize(&[(p_obj, 1)]),
        Err(SpecializeError::ArithmeticOverflow)
    );
}

#[test]
fn specialize_normalize_pred_rhs_branches_and_neg_alias_coeff_overflow() {
    // 1. effective_rhs > i64::MAX: 2*x + p <= i64::MAX with p = -5 => effective_rhs = i64::MAX + 5
    //    normalized to (constant = -5, rhs = i64::MAX)
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b
        .declare_base_var(
            "x",
            VarKind::Int {
                min: 0,
                max: i64::MAX,
            },
        )
        .unwrap();
    let p = b
        .declare_base_var("p", VarKind::Int { min: -10, max: 0 })
        .unwrap();
    let expr = b.lin_expr([(x.into(), 2), (p.into(), 1)], 0);
    b.add_linear_constraint(LinPred::leq(expr, i64::MAX), "high_rhs");
    let m = b.build().unwrap();
    let s = m.specialize(&[(p, -5)]).unwrap();
    let ConstraintExpr::Linear(pred) = s.constraint_expr(ConstraintId::new(0)) else {
        panic!()
    };
    assert_eq!(pred.expr.constant, -5);
    assert_eq!(pred.rhs, i64::MAX);
    // Checked bounds must succeed on the emitted predicate expression
    assert!(s.checked_lin_expr_bounds(pred.expr).is_some());

    // 2. effective_rhs < i64::MIN: 2*x + p >= i64::MIN with p = 5 => effective_rhs = i64::MIN - 5
    //    normalized to (constant = 5, rhs = i64::MIN)
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b
        .declare_base_var(
            "x",
            VarKind::Int {
                min: i64::MIN,
                max: 0,
            },
        )
        .unwrap();
    let p = b
        .declare_base_var("p", VarKind::Int { min: 0, max: 10 })
        .unwrap();
    let expr = b.lin_expr([(x.into(), 2), (p.into(), 1)], 0);
    b.add_linear_constraint(LinPred::geq(expr, i64::MIN), "low_rhs");
    let m = b.build().unwrap();
    let s = m.specialize(&[(p, 5)]).unwrap();
    let ConstraintExpr::Linear(pred) = s.constraint_expr(ConstraintId::new(0)) else {
        panic!()
    };
    assert_eq!(pred.expr.constant, 5);
    assert_eq!(pred.rhs, i64::MIN);
    assert!(s.checked_lin_expr_bounds(pred.expr).is_some());

    // 3. effective_rhs overflow beyond i64::MAX - i64::MIN:
    //    4*x + 2*p <= i64::MAX with x in [0, i64::MAX], p = i64::MIN
    //    => effective_rhs = i64::MAX + 2^64, cannot be split into (i64, i64)
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b
        .declare_base_var(
            "x",
            VarKind::Int {
                min: 0,
                max: i64::MAX,
            },
        )
        .unwrap();
    let p = b
        .declare_base_var(
            "p",
            VarKind::Int {
                min: i64::MIN,
                max: 0,
            },
        )
        .unwrap();
    let expr = b.lin_expr([(x.into(), 4), (p.into(), 2)], 0);
    b.add_linear_constraint(LinPred::leq(expr, i64::MAX), "too_high");
    let m = b.build().unwrap();
    assert_eq!(
        m.specialize(&[(p, i64::MIN)]),
        Err(SpecializeError::ArithmeticOverflow)
    );

    // 4. NegAlias coefficient negation overflow: i64::MIN * e where e -> NegAlias(y)
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let y = b.declare_base_var("y", VarKind::Bool).unwrap();
    let p = b.declare_base_var("p", VarKind::Bool).unwrap();
    let d = b.extra_bool_and([BoolLit::Neg(y.into()), BoolLit::Pos(p.into())]);
    let e = b.define_extra("e", d).unwrap();
    let expr = b.lin_expr([(e.into(), i64::MIN)], 0);
    b.add_linear_constraint(LinPred::leq(expr, -1), "min_coeff");
    let m = b.build().unwrap();
    assert_eq!(
        m.specialize(&[(p, 1)]),
        Err(SpecializeError::ArithmeticOverflow)
    );
}

#[test]
fn specialize_neg_alias_folds_distinct_int_min_and_booldot_absorption() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let y = b.declare_base_var("y", VarKind::Bool).unwrap();
    let p = b.declare_base_var("p", VarKind::Bool).unwrap();
    let k = b
        .declare_base_var("k", VarKind::Int { min: 0, max: 5 })
        .unwrap();
    let g = b.declare_base_var("g", VarKind::Bool).unwrap();

    // 1. MaxZero(1 - x) -> NegAlias(x)
    let one_m_x = b.lin_expr([(x.into(), -1)], 1);
    let mz = b.define_extra("mz", ExtraDef::MaxZero(one_m_x)).unwrap();

    // 2. IntMin([1 - x, 2]) -> NegAlias(x) (2 is dominated by 1-x <= 1)
    let d = b.extra_int_min([one_m_x, LinExprRef::constant(2)]);
    let imin_neg = b.define_extra("imin_neg", d).unwrap();

    // 3. IntMin([k + 1, k + 2]) must NOT wrongly dedup (k+1 and k+2 have different constants)
    let kp1 = b.lin_expr([(k.into(), 1)], 1);
    let kp2 = b.lin_expr([(k.into(), 1)], 2);
    let d = b.extra_int_min([kp1, kp2]);
    let imin_dist = b.define_extra("imin_dist", d).unwrap();

    // 4. Implies { cond: Pos(e), target: false } with e = (!x AND p) -> NegAlias(x)
    //    when p = 1: (!x) => false  <=>  x == 1
    let d = b.extra_bool_and([BoolLit::Neg(x.into()), BoolLit::Pos(p.into())]);
    let e_neg = b.define_extra("e_neg", d).unwrap();
    let ek = b.var_expr(k);
    b.add_implies_constraint(
        BoolLit::Pos(e_neg.into()),
        LinPred::geq(ek, 99),
        "imp_neg_alias_false",
    );

    // 5. BoolDot absorption: (p, x) OR (x, y) with p = 1 => x OR (x AND y) == x -> Alias(x)
    let d = b.extra_bool_dot([
        (BoolLit::Pos(p.into()), BoolLit::Pos(x.into())),
        (BoolLit::Pos(x.into()), BoolLit::Pos(y.into())),
    ]);
    let dot_abs = b.define_extra("dot_abs", d).unwrap();

    // Use mz, imin_neg, dot_abs, imin_dist in constraints so none are pruned as dead
    let c1 = b.sum_expr([mz.into(), imin_neg.into(), dot_abs.into(), g.into()]);
    // mz = 1-x, imin_neg = 1-x, dot_abs = x => (1-x)+(1-x)+x+g = -x + g + 2 == 1 => -x + g == -1
    b.add_linear_constraint(LinPred::eq(c1, 1), "check_folds");

    let e_dist = b.var_expr(imin_dist);
    b.add_linear_constraint(LinPred::leq(e_dist, 4), "check_dist");

    let m = b.build().unwrap();
    let s = m.specialize(&[(p, 1)]).unwrap();

    // mz, imin_neg, e_neg, dot_abs all collapse to Alias/NegAlias; only imin_dist survives!
    assert_eq!(s.extra_names(), &["imin_dist"]);
    let ExtraDef::IntMin(dist_slice) = s.extra_def(ExtraId::new(0)) else {
        panic!()
    };
    assert_eq!(s.lin_exprs(dist_slice).len(), 2);

    // Constraint 0: x == 1
    let ConstraintExpr::Linear(p0) = s.constraint_expr(ConstraintId::new(0)) else {
        panic!()
    };
    assert_eq!(p0.op, CmpOp::Eq);
    assert_eq!(p0.rhs, 1);
    assert_eq!(
        s.lin_terms(p0.expr.terms),
        &[(s.base_var_id(&"x").unwrap().into(), 1)]
    );

    // Constraint 1: -x + g == -1
    let ConstraintExpr::Linear(p1) = s.constraint_expr(ConstraintId::new(1)) else {
        panic!()
    };
    assert_eq!(p1.op, CmpOp::Eq);
    assert_eq!(p1.rhs, -1);
    assert_eq!(
        s.lin_terms(p1.expr.terms),
        &[
            (s.base_var_id(&"x").unwrap().into(), -1),
            (s.base_var_id(&"g").unwrap().into(), 1),
        ]
    );
}

#[test]
fn specialize_filtered_drops_violated_constraints_and_prunes_dead_extras() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let p = b.declare_base_var("p", VarKind::Bool).unwrap();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let y = b.declare_base_var("y", VarKind::Bool).unwrap();

    // Extra referenced ONLY by a constraint we will drop.
    let dead_def = b.extra_bool_or([BoolLit::Pos(x.into()), BoolLit::Pos(y.into())]);
    let dead_extra = b.define_extra("only_in_dropped", dead_def).unwrap();

    // Extra referenced by a constraint we will keep.
    let live_def = b.extra_bool_and([BoolLit::Pos(x.into()), BoolLit::Pos(y.into())]);
    let live_extra = b.define_extra("in_kept", live_def).unwrap();

    // Constraint 1: p >= 1 — will be violated when p = 0, but we filter it out!
    let e_p = b.var_expr(p);
    b.add_linear_constraint(LinPred::geq(e_p, 1), "drop_violated_pin");

    // Constraint 2: dead_extra >= 1 — dropped so dead_extra must be pruned!
    let e_dead = b.var_expr(dead_extra);
    b.add_linear_constraint(LinPred::geq(e_dead, 1), "drop_dead_extra");

    // Constraint 3: Infeasible — dropped!
    b.add_constraint(ConstraintExpr::Infeasible, "drop_infeasible");

    // Constraint 4: kept non-trivial constraint using live_extra
    let e_live = b.var_expr(live_extra);
    b.add_linear_constraint(LinPred::geq(e_live, 1), "keep_live");

    let model = b.build().unwrap();

    // Unfiltered specialize with p = 0 produces Infeasible for "drop_violated_pin" and keeps both extras.
    let unfilt = model.specialize(&[(p, 0)]).unwrap();
    assert!(
        unfilt
            .constraints()
            .iter()
            .any(|(e, d)| *e == ConstraintExpr::Infeasible && *d == "drop_violated_pin")
    );
    assert_eq!(unfilt.num_extras(), 2);

    // Filtered specialize drops all "drop_*" constraints BEFORE simplification.
    let filt = model
        .specialize_filtered(&[(p, 0)], |desc| !desc.starts_with("drop_"))
        .unwrap();
    assert_topo_and_sorted(&filt);
    assert_eq!(filt.num_constraints(), 1);
    assert_eq!(filt.constraint_desc(ConstraintId::new(0)), &"keep_live");
    assert_ne!(
        filt.constraint_expr(ConstraintId::new(0)),
        ConstraintExpr::Infeasible
    );
    // Dead extra referenced only by the dropped constraint is pruned!
    assert_eq!(filt.extra_names(), &["in_kept"]);
}
