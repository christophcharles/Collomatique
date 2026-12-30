use std::collections::HashMap;

use collomatique_ilp::solvers::collo_highs::ColloHighsSolver;
use collomatique_ilp::solvers::{Solver, SolverModel};

use crate::*;

// ---------------------------------------------------------------------------
// Test helpers
// ---------------------------------------------------------------------------

fn enumerate_assignments<B: UsableData, E: UsableData, C: UsableData, O>(
    model: &IrModel<B, E, C, O>,
) -> Vec<Vec<i64>> {
    let mut results = vec![Vec::with_capacity(model.num_base_vars())];
    for &(_, kind) in model.base_vars() {
        let bounds = kind.bounds();
        let mut next = Vec::new();
        for prefix in &results {
            for v in bounds.min..=bounds.max {
                let mut row = prefix.clone();
                row.push(v);
                next.push(row);
            }
        }
        results = next;
    }
    results
}

fn assert_ilp_matches_evaluator<B, E, C, O>(model: &IrModel<B, E, C, O>)
where
    B: UsableData,
    E: UsableData,
    C: UsableData,
    O: Clone,
{
    let evaluator = model.compile_evaluator();
    let mut scratch = evaluator.new_scratch();

    let mut best_obj: Option<f64> = None;
    for assignment in enumerate_assignments(model) {
        if evaluator.is_feasible(&assignment, &mut scratch).unwrap() {
            let obj = evaluator.eval_objective(&assignment, &mut scratch).unwrap();
            best_obj = Some(match best_obj {
                None => obj,
                Some(cur) => cur.min(obj),
            });
        }
    }

    let problem = model
        .lower_to_ilp_problem()
        .expect("lower_to_ilp_problem should succeed");
    let solver = ColloHighsSolver::new();
    let sol = solver.build_model(&problem).solve();

    match (best_obj, sol) {
        (None, None) => {}
        (None, Some(cfg)) => {
            panic!(
                "Evaluator found model INFEASIBLE, but ILP solver returned feasible config with eval={}",
                cfg.eval()
            );
        }
        (Some(expected_obj), None) => {
            panic!(
                "Evaluator found model FEASIBLE (opt={expected_obj}), but ILP solver returned INFEASIBLE"
            );
        }
        (Some(expected_obj), Some(cfg)) => {
            let base_vals: Vec<i64> = model
                .base_vars()
                .iter()
                .map(|(name, _)| {
                    let raw = cfg
                        .get(IlpVar::Base(name.clone()))
                        .expect("base var missing from solution");
                    let rounded = raw.round();
                    assert!(
                        (raw - rounded).abs() < 1e-5,
                        "base var {name:?} is non-integer: {raw}"
                    );
                    rounded as i64
                })
                .collect();

            assert!(
                evaluator.is_feasible(&base_vals, &mut scratch).unwrap(),
                "ILP solution {base_vals:?} violates evaluator constraints"
            );

            let eval_obj = evaluator.eval_objective(&base_vals, &mut scratch).unwrap();
            let ilp_obj = cfg.eval();
            assert!(
                (eval_obj - expected_obj).abs() < 1e-6,
                "ILP base assignment {base_vals:?} gives eval_obj={eval_obj}, expected opt={expected_obj}"
            );
            assert!(
                (ilp_obj - expected_obj).abs() < 1e-6,
                "ILP reported objective {ilp_obj}, expected opt={expected_obj}"
            );
        }
    }
}

fn count_binary_ilp_helpers<B: UsableData, E: UsableData, C: UsableData, O>(
    model: &IrModel<B, E, C, O>,
) -> usize {
    let problem = model.lower_to_ilp_problem().unwrap();
    problem
        .get_variables()
        .iter()
        .filter(|(v, kind)| matches!(v, IlpVar::Helper { .. }) && kind.is_binary())
        .count()
}

fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

// ---------------------------------------------------------------------------
// 1. ObjectiveWeight::from_f64
// ---------------------------------------------------------------------------

#[test]
fn objective_weight_from_f64_exact_and_edge_cases() {
    assert_eq!(ObjectiveWeight::from_f64(0.0), Ok(ObjectiveWeight::ZERO));
    assert_eq!(ObjectiveWeight::from_f64(-0.0), Ok(ObjectiveWeight::ZERO));

    assert_eq!(
        ObjectiveWeight::from_f64(1.0),
        Ok(ObjectiveWeight::integer(1))
    );
    assert_eq!(
        ObjectiveWeight::from_f64(-1.0),
        Ok(ObjectiveWeight::integer(-1))
    );
    assert_eq!(
        ObjectiveWeight::from_f64(1000.0),
        Ok(ObjectiveWeight::integer(1000))
    );
    assert_eq!(
        ObjectiveWeight::from_f64(-42.0),
        Ok(ObjectiveWeight::integer(-42))
    );
    assert_eq!(
        ObjectiveWeight::from_f64((1i64 << 52) as f64),
        Ok(ObjectiveWeight::integer(1i64 << 52))
    );

    assert_eq!(
        ObjectiveWeight::from_f64(0.5),
        Ok(ObjectiveWeight::new(1, 2).unwrap())
    );
    assert_eq!(
        ObjectiveWeight::from_f64(-0.5),
        Ok(ObjectiveWeight::new(-1, 2).unwrap())
    );
    assert_eq!(
        ObjectiveWeight::from_f64(0.1),
        Ok(ObjectiveWeight::new(1, 10).unwrap())
    );
    assert_eq!(
        ObjectiveWeight::from_f64(12.34),
        Ok(ObjectiveWeight::new(617, 50).unwrap())
    );
    assert_eq!(
        ObjectiveWeight::from_f64(-12.34),
        Ok(ObjectiveWeight::new(-617, 50).unwrap())
    );
    assert_eq!(
        ObjectiveWeight::from_f64(0.125),
        Ok(ObjectiveWeight::new(1, 8).unwrap())
    );
    assert_eq!(
        ObjectiveWeight::from_f64(1.0 / 3.0),
        Ok(ObjectiveWeight::new(1, 3).unwrap())
    );
    assert_eq!(
        ObjectiveWeight::from_f64(1.0 / 7.0),
        Ok(ObjectiveWeight::new(1, 7).unwrap())
    );

    // Large non-integer floats (> MAX_DEN = 10^15) must NOT break prematurely on iter 0.
    for v in [2e15 + 0.5, -(2e15 + 0.5), 1e14 + 0.5, 1e14 + 0.25] {
        let w = ObjectiveWeight::from_f64(v).unwrap();
        let rel = (w.to_f64() - v).abs() / v.abs();
        assert!(rel <= 1e-14, "v={v}, w={w:?}, rel={rel}");
    }

    // Irrationals & very small numbers
    for v in [
        std::f64::consts::PI,
        -std::f64::consts::PI,
        std::f64::consts::E,
        std::f64::consts::SQRT_2,
        1e-12,
        -1e-12,
        1e-15,
        1e-16,
        -1e-16,
        1e-18,
    ] {
        let w = ObjectiveWeight::from_f64(v).unwrap();
        assert_eq!(
            gcd_u64(w.num.unsigned_abs(), w.den),
            1,
            "not reduced: {w:?}"
        );
        let rel = (w.to_f64() - v).abs() / v.abs();
        assert!(rel <= 1e-14, "v={v}, w={w:?}, rel={rel}");
    }

    // Invalid inputs
    for bad in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        1e20,
        -1e20,
        i64::MAX as f64,
        -(i64::MAX as f64),
        1e-20,
        -1e-20,
        f64::MIN_POSITIVE,
    ] {
        assert_eq!(
            ObjectiveWeight::from_f64(bad),
            Err(InvalidObjectiveWeight),
            "expected Err for {bad}"
        );
    }

    // Display string check
    assert_eq!(
        InvalidObjectiveWeight.to_string(),
        "invalid objective weight"
    );
}

#[test]
fn objective_weight_from_f64_decade_sweep() {
    for exp in -15..=15 {
        let base = 10f64.powi(exp);
        for mult in [1.0, 1.23456789, std::f64::consts::PI, 7.5, 9.9999] {
            let v = base * mult;
            for sign in [1.0, -1.0] {
                let x = sign * v;
                let w = ObjectiveWeight::from_f64(x).unwrap();
                assert!(w.den > 0);
                assert_eq!(gcd_u64(w.num.unsigned_abs(), w.den), 1);
                let rel = (w.to_f64() - x).abs() / x.abs();
                assert!(rel <= 1e-14, "x={x}, w={w:?}, rel={rel}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 2. IrModel::iter_base_vars & DependencyGraph
// ---------------------------------------------------------------------------

#[test]
fn iter_base_vars_matches_base_vars() {
    let mut b = IrBuilder::<&str, &str, &str>::new();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: -2, max: 5 })
        .unwrap();
    let model = b.build().unwrap();

    let iter = model.iter_base_vars();
    assert_eq!(iter.len(), 2);
    let collected: Vec<_> = iter.collect();
    assert_eq!(
        collected,
        vec![
            (x, &"x", VarKind::Bool),
            (y, &"y", VarKind::Int { min: -2, max: 5 }),
        ]
    );
}

#[test]
fn dependency_graph_all_operators_and_footprints() {
    let mut b = IrBuilder::<&str, &str, &str>::new();
    let b0 = b.declare_base_var("b0", VarKind::Bool).unwrap();
    let b1 = b.declare_base_var("b1", VarKind::Bool).unwrap();
    let b2 = b.declare_base_var("b2", VarKind::Bool).unwrap();
    let b3 = b
        .declare_base_var("b3", VarKind::Int { min: -3, max: 4 })
        .unwrap();
    let b4 = b
        .declare_base_var("b4", VarKind::Int { min: 0, max: 5 })
        .unwrap();

    // Empty extras
    let e_empty_and = b.extra_bool_and([]);
    let id_empty_and = b.define_extra("empty_and", e_empty_and).unwrap();

    // BoolAnd(b0, b1)
    let def_and = b.extra_bool_and([BoolLit::Pos(b0.into()), BoolLit::Neg(b1.into())]);
    let id_and = b.define_extra("and", def_and).unwrap();

    // BoolOr(b1, b2)
    let def_or = b.extra_bool_or([BoolLit::Pos(b1.into()), BoolLit::Pos(b2.into())]);
    let id_or = b.define_extra("or", def_or).unwrap();

    // Diamond BoolDot((id_and, id_or)) -> {b0, b1, b2}
    let def_dot = b.extra_bool_dot([(BoolLit::Pos(id_and.into()), BoolLit::Neg(id_or.into()))]);
    let id_dot = b.define_extra("dot", def_dot).unwrap();

    // Reify(b3 + b4 <= 2) -> {b3, b4}
    let expr_34 = b.lin_expr([(b3.into(), 1), (b4.into(), 1)], 0);
    let id_reify = b
        .define_extra("reify", ExtraDef::Reify(LinPred::leq(expr_34, 2)))
        .unwrap();

    // IntMin([b3, id_dot + 1]) -> {b0, b1, b2, b3}
    let e_b3 = b.var_expr(b3);
    let e_dot1 = b.lin_expr([(id_dot.into(), 1)], 1);
    let def_min = b.extra_int_min([e_b3, e_dot1]);
    let id_min = b.define_extra("min", def_min).unwrap();

    // IntMax([b4, 2]) -> {b4}
    let e_b4 = b.var_expr(b4);
    let def_max = b.extra_int_max([e_b4, LinExprRef::constant(2)]);
    let id_max = b.define_extra("max", def_max).unwrap();

    // MaxZero(id_min - 1) -> {b0, b1, b2, b3}
    let e_min_m1 = b.lin_expr([(id_min.into(), 1)], -1);
    let id_mz = b.define_extra("mz", ExtraDef::MaxZero(e_min_m1)).unwrap();

    // Abs(id_max - b3) -> {b3, b4}
    let e_diff = b.lin_expr([(id_max.into(), 1), (b3.into(), -1)], 0);
    let id_abs = b.define_extra("abs", ExtraDef::Abs(e_diff)).unwrap();

    // Constraints to keep all extras live
    let c_empty_expr = b.var_expr(id_empty_and);
    let c0 = b.add_linear_constraint(LinPred::eq(c_empty_expr, 1), "c_empty");
    let c_mz_expr = b.var_expr(id_mz);
    let c1 = b.add_implies_constraint(
        BoolLit::Neg(id_reify.into()),
        LinPred::leq(c_mz_expr, 10),
        "c_implies",
    );
    let c_abs_expr = b.var_expr(id_abs);
    let c2 = b.add_linear_constraint(LinPred::leq(c_abs_expr, 10), "c_abs");
    let c3 = b.add_constraint(ConstraintExpr::Infeasible, "c_inf");

    let model = b.build().unwrap();
    let graph = model.dependency_graph();

    assert_eq!(graph.num_base_vars(), 5);
    assert_eq!(graph.num_extras(), 9);

    // Base var footprints
    for (id, _, _) in model.iter_base_vars() {
        assert_eq!(graph.node_footprint(id.into()), &[id]);
    }

    let extra_fp = |name: &str| {
        let id = model.extra_id(&name).unwrap();
        graph.extra_footprint(id).to_vec()
    };

    assert_eq!(extra_fp("empty_and"), vec![]);
    assert_eq!(extra_fp("and"), vec![b0, b1]);
    assert_eq!(extra_fp("or"), vec![b1, b2]);
    assert_eq!(extra_fp("dot"), vec![b0, b1, b2]);
    assert_eq!(extra_fp("reify"), vec![b3, b4]);
    assert_eq!(extra_fp("min"), vec![b0, b1, b2, b3]);
    assert_eq!(extra_fp("max"), vec![b4]);
    assert_eq!(extra_fp("mz"), vec![b0, b1, b2, b3]);
    assert_eq!(extra_fp("abs"), vec![b3, b4]);

    // node_any_base_var / node_all_base_vars
    let empty_id = model.extra_id(&"empty_and").unwrap();
    assert!(!graph.node_any_base_var(empty_id.into(), |_| true));
    assert!(graph.node_all_base_vars(empty_id.into(), |_| false));

    let dot_id = model.extra_id(&"dot").unwrap();
    assert!(graph.node_any_base_var(dot_id.into(), |v| v == b2));
    assert!(!graph.node_any_base_var(dot_id.into(), |v| v == b3));
    assert!(graph.node_all_base_vars(dot_id.into(), |v| v.index() <= 2));
    assert!(!graph.node_all_base_vars(dot_id.into(), |v| v.index() <= 1));

    // Constraints & coherence between for_each_* and *_footprint
    assert_eq!(graph.constraint_footprint(&model, c0), vec![]);
    assert_eq!(
        graph.constraint_footprint(&model, c1),
        vec![b0, b1, b2, b3, b4]
    );
    assert_eq!(graph.constraint_footprint(&model, c2), vec![b3, b4]);
    assert_eq!(graph.constraint_footprint(&model, c3), vec![]);

    for (cid, expr, _) in model.iter_constraints() {
        let mut via_cb = Vec::new();
        graph.for_each_constraint_base_var(&model, cid, |v| via_cb.push(v));
        via_cb.sort_unstable();
        via_cb.dedup();
        assert_eq!(via_cb, graph.constraint_footprint(&model, cid));

        if let ConstraintExpr::Linear(pred) = expr {
            let mut lin_cb = Vec::new();
            graph.for_each_lin_expr_base_var(&model, pred.expr, |v| lin_cb.push(v));
            lin_cb.sort_unstable();
            lin_cb.dedup();
            assert_eq!(lin_cb, graph.lin_expr_footprint(&model, pred.expr));
        }
    }
}

// ---------------------------------------------------------------------------
// 3. IrBuilder::from_model
// ---------------------------------------------------------------------------

#[test]
fn builder_from_model_appends_and_prunes_unforced_extras() {
    let mut b = IrBuilder::<&str, &str, &str, &str>::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: 0, max: 3 })
        .unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: 0, max: 3 })
        .unwrap();

    let ex = b.lin_expr([(x.into(), 1), (y.into(), -1)], 0);
    let abs_id = b.define_extra("abs_xy", ExtraDef::Abs(ex)).unwrap();
    let forced_ex = b.var_expr(x);
    let forced_id = b
        .define_extra("forced_only", ExtraDef::MaxZero(forced_ex))
        .unwrap();
    b.force_extra(forced_id);

    let sum_xy = b.lin_expr([(x.into(), 1), (y.into(), 1)], 0);
    b.add_linear_constraint(LinPred::geq(sum_xy, 2), "sum_geq_2");
    let abs_expr = b.var_expr(abs_id);
    b.add_objective_tagged(ObjectiveWeight::integer(2), abs_expr, "diff");

    let base_model = b.build().unwrap();
    assert!(base_model.extra_id(&"forced_only").is_some());

    // Reopen without re-forcing `forced_only`: it gets pruned, while new extra + constraint + obj work.
    let mut b2 = IrBuilder::from_model(base_model.clone());
    let existing_abs = b2.extra("abs_xy");
    let e_pen = b2.lin_expr([(x.into(), 1)], -2);
    let new_extra = b2
        .define_extra("x_excess", ExtraDef::MaxZero(e_pen))
        .unwrap();
    let c_expr = b2.lin_expr([(existing_abs.into(), 1)], 0);
    b2.add_linear_constraint(LinPred::leq(c_expr, 2), "abs_leq_2");
    let o_expr = b2.var_expr(new_extra);
    b2.add_objective_tagged(ObjectiveWeight::integer(5), o_expr, "excess");

    let extended = b2.build().unwrap();
    assert!(extended.extra_id(&"forced_only").is_none());
    assert!(extended.extra_id(&"abs_xy").is_some());
    assert!(extended.extra_id(&"x_excess").is_some());
    assert_eq!(extended.num_constraints(), 2);
    assert_eq!(extended.num_objectives(), 2);
    assert_ilp_matches_evaluator(&extended);

    // Reopen and explicitly re-force `forced_only`: it is retained.
    let mut b3 = IrBuilder::from_model(base_model);
    let f_id = b3.extra("forced_only");
    b3.force_extra(f_id);
    let kept = b3.build().unwrap();
    assert!(kept.extra_id(&"forced_only").is_some());
}

// ---------------------------------------------------------------------------
// 4. IrModel::map_names
// ---------------------------------------------------------------------------

#[test]
fn map_names_bijective_and_collision_error() {
    let mut b = IrBuilder::<&str, u32, u32, u32>::new();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let y = b.declare_base_var("y", VarKind::Bool).unwrap();
    let e0 = b.extra_bool_and([BoolLit::Pos(x.into()), BoolLit::Pos(y.into())]);
    let id0 = b.define_extra(10, e0).unwrap();
    let e1 = b.extra_bool_or([BoolLit::Pos(x.into()), BoolLit::Pos(y.into())]);
    let id1 = b.define_extra(20, e1).unwrap();
    let c_expr = b.lin_expr([(id0.into(), 1), (id1.into(), 1)], 0);
    b.add_linear_constraint(LinPred::geq(c_expr, 1), 100);
    let o_expr = b.var_expr(id1);
    b.add_objective_tagged(ObjectiveWeight::integer(3), o_expr, 7);
    let model = b.build().unwrap();

    // Collision fails
    let err = model
        .clone()
        .map_names(|_| "same", |c| c, |o| o)
        .unwrap_err();
    assert_eq!(err, DuplicateExtra("same"));

    // Bijective succeeds and preserves evaluation & ILP
    let mapped = model
        .clone()
        .map_names(|e| format!("e_{e}"), |c| format!("c_{c}"), |o| o * 10)
        .unwrap();
    assert_eq!(mapped.extra_names(), &["e_10", "e_20"]);
    assert_eq!(mapped.constraint_desc(ConstraintId::new(0)), "c_100");
    assert_eq!(mapped.objectives()[0].tag, 70);
    assert_eq!(mapped.stats(), model.stats());
    assert_ilp_matches_evaluator(&mapped);
}

// ---------------------------------------------------------------------------
// 5. IrModel::without_objectives & IrModel::filter
// ---------------------------------------------------------------------------

#[test]
fn without_objectives_strips_all_objectives_and_prunes_dead_extras() {
    let mut b = IrBuilder::<&str, &str, &str, &str>::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: 0, max: 3 })
        .unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: 0, max: 3 })
        .unwrap();

    let e_c = b.lin_expr([(x.into(), 1), (y.into(), -1)], 0);
    let c_extra = b
        .define_extra("for_constraint", ExtraDef::Abs(e_c))
        .unwrap();
    let e_o = b.lin_expr([(x.into(), 2)], -3);
    let o_extra = b
        .define_extra("for_objective", ExtraDef::MaxZero(e_o))
        .unwrap();

    let c_expr = b.var_expr(c_extra);
    b.add_linear_constraint(LinPred::leq(c_expr, 1), "c0");

    let o_expr = b.var_expr(o_extra);
    b.add_objective_tagged(ObjectiveWeight::integer(5), o_expr, "t1");
    b.add_objective_tagged(
        ObjectiveWeight::integer(7),
        LinExprRef::constant(4),
        "const",
    );

    let model = b.build().unwrap();
    assert_eq!(model.num_extras(), 2);
    assert_eq!(model.num_objectives(), 2);

    let stripped = model.without_objectives();
    assert_eq!(stripped.num_base_vars(), 2);
    assert_eq!(stripped.num_constraints(), 1);
    assert_eq!(stripped.num_objectives(), 0);
    assert_eq!(stripped.num_extras(), 1);
    assert!(stripped.extra_id(&"for_constraint").is_some());
    assert!(stripped.extra_id(&"for_objective").is_none());

    let ev_orig = model.compile_evaluator();
    let ev_stripped = stripped.compile_evaluator();
    let mut s1 = ev_orig.new_scratch();
    let mut s2 = ev_stripped.new_scratch();
    for a in enumerate_assignments(&model) {
        assert_eq!(
            ev_orig.check(&a, &mut s1).unwrap(),
            ev_stripped.check(&a, &mut s2).unwrap()
        );
        assert_eq!(ev_stripped.eval_objective(&a, &mut s2).unwrap(), 0.0);
    }
}

#[test]
fn filter_term_by_term_objectives_orphan_constant_and_zero_weight() {
    let mut b = IrBuilder::<&str, &str, &str, &str>::new();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let y = b.declare_base_var("y", VarKind::Bool).unwrap();
    let z = b.declare_base_var("z", VarKind::Bool).unwrap();

    let e_dead_c = b.extra_bool_and([BoolLit::Pos(x.into()), BoolLit::Pos(y.into())]);
    let dead_c_extra = b.define_extra("dead_c_extra", e_dead_c).unwrap();
    let e_dead_o = b.extra_bool_or([BoolLit::Pos(y.into()), BoolLit::Pos(z.into())]);
    let dead_o_extra = b.define_extra("dead_o_extra", e_dead_o).unwrap();
    let e_zero_w = b.extra_bool_and([BoolLit::Pos(x.into()), BoolLit::Pos(z.into())]);
    let zero_w_extra = b.define_extra("zero_w_extra", e_zero_w).unwrap();

    // Constraint 0 (kept) & Constraint 1 (dropped)
    let c0_expr = b.var_expr(x);
    b.add_linear_constraint(LinPred::leq(c0_expr, 1), "keep_c");
    let c1_expr = b.var_expr(dead_c_extra);
    b.add_linear_constraint(LinPred::eq(c1_expr, 0), "drop_c");

    // Multi-term objective (InterrogationCost pattern): 3*x + 5*y + 10 -> keep only x => 3*x + 10
    let multi = b.lin_expr([(x.into(), 3), (y.into(), 5)], 10);
    b.add_objective_tagged(ObjectiveWeight::integer(2), multi, "multi");

    // Non-constant objective where ALL variable terms are filtered out -> dropped completely (no orphan constant!)
    let all_filtered = b.lin_expr([(dead_o_extra.into(), 4)], 99);
    b.add_objective_tagged(ObjectiveWeight::integer(1), all_filtered, "all_filtered");

    // Purely constant non-zero objective -> retained!
    b.add_objective_tagged(
        ObjectiveWeight::integer(3),
        LinExprRef::constant(7),
        "pure_const",
    );

    // Zero-weight objective referencing zero_w_extra -> dropped AND zero_w_extra pruned!
    let zw_expr = b.var_expr(zero_w_extra);
    b.add_objective_tagged(ObjectiveWeight::ZERO, zw_expr, "zero_w");

    let model = b.build().unwrap();
    assert_eq!(model.num_extras(), 3);

    let filtered = model.filter(
        |_cid, _expr, desc| *desc == "keep_c",
        |node, _tag| node == NodeId::Base(x),
    );

    // All base vars preserved in exact order
    assert_eq!(filtered.num_base_vars(), 3);
    assert_eq!(filtered.base_var_id(&"x"), Some(x));
    assert_eq!(filtered.base_var_id(&"y"), Some(y));
    assert_eq!(filtered.base_var_id(&"z"), Some(z));

    // All 3 extras pruned!
    assert_eq!(filtered.num_extras(), 0);
    assert_eq!(filtered.num_constraints(), 1);
    assert_eq!(filtered.num_objectives(), 2);

    // Verify exact objective values across all assignments: 2*(3*x + 10) + 3*7 = 6*x + 41
    let ev = filtered.compile_evaluator();
    let mut scratch = ev.new_scratch();
    for a in enumerate_assignments(&filtered) {
        let expected = (6 * a[x.index()] + 41) as f64;
        assert_eq!(ev.eval_objective(&a, &mut scratch).unwrap(), expected);
        let by_tag = ev.eval_objective_by_tag(&a, &mut scratch).unwrap();
        assert_eq!(by_tag.len(), 2);
        assert_eq!(by_tag[&"multi"], (2 * (3 * a[x.index()] + 10)) as f64);
        assert_eq!(by_tag[&"pure_const"], 21.0);
        assert!(!by_tag.contains_key(&"all_filtered"));
        assert!(!by_tag.contains_key(&"zero_w"));
    }
}

// ---------------------------------------------------------------------------
// 6. IrModel::objectify & filter_and_objectify — All 7 cases + ILP/Polarity oracles
// ---------------------------------------------------------------------------

/// Build a model with a single constraint on `(x, y)` (and optional boolean `c`),
/// objectify it with weight `w`, and verify:
/// 1. Exact brute-force `CompiledEvaluator::eval_objective` == `w * exact_violation(x)` on EVERY point.
/// 2. `ColloHighsSolver` ILP matches brute-force minimum (both with and without an auxiliary tie-breaking term).
/// 3. Every emitted penalty extra has `Polarity::PosOnly` and generates 0 binary ILP helpers.
fn verify_objectify_case<F>(
    build_fn: impl FnOnce(&mut IrBuilder<&'static str, String, &'static str, &'static str>),
    weight: ObjectiveWeight,
    exact_violation: F,
    expected_penalty_extras: usize,
) where
    F: Fn(&[i64]) -> i64,
{
    let mut b = IrBuilder::<&'static str, String, &'static str, &'static str>::new();
    build_fn(&mut b);
    let model = b.build().unwrap();
    let orig_extras = model.num_extras();

    let obj_model = model
        .objectify(
            |_cid, _expr, _desc| Some((weight, "soft")),
            |cid, half| format!("pen_{}_{}", cid.index(), half),
        )
        .expect("objectify should succeed");

    assert_eq!(obj_model.num_constraints(), 0);
    assert_eq!(
        obj_model.num_extras().saturating_sub(orig_extras),
        expected_penalty_extras,
        "unexpected number of emitted penalty extras: {:?}",
        obj_model.extra_names()
    );

    // Every emitted penalty extra must have Polarity::PosOnly
    let polarities = analyze_polarities(&obj_model);
    for (id, name, _, _) in obj_model.iter_extras() {
        if name.starts_with("pen_") {
            assert_eq!(
                polarities[id.index()],
                Polarity::PosOnly,
                "penalty extra {name} should have Polarity::PosOnly"
            );
        }
    }

    // Zero binary ILP helpers emitted for convex penalties
    assert_eq!(
        count_binary_ilp_helpers(&obj_model),
        0,
        "convex penalty extras should require 0 binary helpers"
    );

    // Brute-force point-by-point verification
    let ev = obj_model.compile_evaluator();
    let mut scratch = ev.new_scratch();
    let w_f64 = weight.to_f64();
    for a in enumerate_assignments(&obj_model) {
        let got = ev.eval_objective(&a, &mut scratch).unwrap();
        let expected = w_f64 * (exact_violation(&a) as f64);
        assert!(
            (got - expected).abs() < 1e-9,
            "assignment {a:?}: got={got}, expected={expected}"
        );
    }

    // ILP optimal value oracle
    assert_ilp_matches_evaluator(&obj_model);

    // Also add a non-trivial base-var preference via IrBuilder::from_model so the optimum isn't trivially at violation=0
    let mut b2 = IrBuilder::from_model(obj_model);
    let x0 = BaseVarId::new(0);
    let e0 = b2.lin_expr([(x0.into(), -1)], 0);
    b2.add_objective_tagged(ObjectiveWeight::new(1, 3).unwrap(), e0, "bias");
    let biased = b2.build().unwrap();
    assert_ilp_matches_evaluator(&biased);
}

#[test]
fn objectify_linear_leq_all_subcases() {
    let w = ObjectiveWeight::new(5, 2).unwrap();

    // Always satisfied: x in [0, 3], x <= 5
    verify_objectify_case(
        |b| {
            let x = b
                .declare_base_var("x", VarKind::Int { min: 0, max: 3 })
                .unwrap();
            let e = b.var_expr(x);
            b.add_linear_constraint(LinPred::leq(e, 5), "c");
        },
        w,
        |_| 0,
        0,
    );

    // Always non-negative violation (direct linear): x in [2, 5], x <= 1 -> x - 1
    verify_objectify_case(
        |b| {
            let x = b
                .declare_base_var("x", VarKind::Int { min: 2, max: 5 })
                .unwrap();
            let e = b.var_expr(x);
            b.add_linear_constraint(LinPred::leq(e, 1), "c");
        },
        w,
        |a| (a[0] - 1).max(0),
        0,
    );

    // Interior (MaxZero): x - y <= 1, x in [0, 3], y in [0, 3]
    verify_objectify_case(
        |b| {
            let x = b
                .declare_base_var("x", VarKind::Int { min: 0, max: 3 })
                .unwrap();
            let y = b
                .declare_base_var("y", VarKind::Int { min: 0, max: 3 })
                .unwrap();
            let e = b.lin_expr([(x.into(), 1), (y.into(), -1)], 0);
            b.add_linear_constraint(LinPred::leq(e, 1), "c");
        },
        w,
        |a| (a[0] - a[1] - 1).max(0),
        1,
    );
}

#[test]
fn objectify_linear_geq_all_subcases() {
    let w = ObjectiveWeight::integer(3);

    // Always satisfied: x in [2, 5], x >= 1
    verify_objectify_case(
        |b| {
            let x = b
                .declare_base_var("x", VarKind::Int { min: 2, max: 5 })
                .unwrap();
            let e = b.var_expr(x);
            b.add_linear_constraint(LinPred::geq(e, 1), "c");
        },
        w,
        |_| 0,
        0,
    );

    // Direct linear: x in [0, 2], x >= 4 -> 4 - x
    verify_objectify_case(
        |b| {
            let x = b
                .declare_base_var("x", VarKind::Int { min: 0, max: 2 })
                .unwrap();
            let e = b.var_expr(x);
            b.add_linear_constraint(LinPred::geq(e, 4), "c");
        },
        w,
        |a| (4 - a[0]).max(0),
        0,
    );

    // Interior (MaxZero): 2*x + y >= 3
    verify_objectify_case(
        |b| {
            let x = b
                .declare_base_var("x", VarKind::Int { min: 0, max: 2 })
                .unwrap();
            let y = b
                .declare_base_var("y", VarKind::Int { min: -1, max: 2 })
                .unwrap();
            let e = b.lin_expr([(x.into(), 2), (y.into(), 1)], 0);
            b.add_linear_constraint(LinPred::geq(e, 3), "c");
        },
        w,
        |a| (3 - (2 * a[0] + a[1])).max(0),
        1,
    );
}

#[test]
fn objectify_linear_eq_all_subcases() {
    let w = ObjectiveWeight::new(7, 4).unwrap();

    // Always satisfied: x in [2, 2], x == 2
    verify_objectify_case(
        |b| {
            let x = b
                .declare_base_var("x", VarKind::Int { min: 2, max: 2 })
                .unwrap();
            let e = b.var_expr(x);
            b.add_linear_constraint(LinPred::eq(e, 2), "c");
        },
        w,
        |_| 0,
        0,
    );

    // lo >= r (direct x - r): x in [2, 5], x == 2
    verify_objectify_case(
        |b| {
            let x = b
                .declare_base_var("x", VarKind::Int { min: 2, max: 5 })
                .unwrap();
            let e = b.var_expr(x);
            b.add_linear_constraint(LinPred::eq(e, 2), "c");
        },
        w,
        |a| (a[0] - 2).abs(),
        0,
    );

    // hi <= r (direct r - x): x in [0, 3], x == 4
    verify_objectify_case(
        |b| {
            let x = b
                .declare_base_var("x", VarKind::Int { min: 0, max: 3 })
                .unwrap();
            let e = b.var_expr(x);
            b.add_linear_constraint(LinPred::eq(e, 4), "c");
        },
        w,
        |a| (a[0] - 4).abs(),
        0,
    );

    // Interior (Abs): x - y + 1 == 2
    verify_objectify_case(
        |b| {
            let x = b
                .declare_base_var("x", VarKind::Int { min: 0, max: 3 })
                .unwrap();
            let y = b
                .declare_base_var("y", VarKind::Int { min: 0, max: 3 })
                .unwrap();
            let e = b.lin_expr([(x.into(), 1), (y.into(), -1)], 1);
            b.add_linear_constraint(LinPred::eq(e, 2), "c");
        },
        w,
        |a| (a[0] - a[1] + 1 - 2).abs(),
        1,
    );
}

#[test]
fn objectify_implies_leq_geq_eq_pos_neg_and_overlap() {
    let w = ObjectiveWeight::integer(4);

    // 1. Implies Leq: Pos and Neg, interior, always-sat, unconditionally-infeasible, and cond overlapping expr
    for negated in [false, true] {
        // Interior
        verify_objectify_case(
            |b| {
                let c = b.declare_base_var("c", VarKind::Bool).unwrap();
                let x = b
                    .declare_base_var("x", VarKind::Int { min: -1, max: 4 })
                    .unwrap();
                let lit = if negated {
                    BoolLit::Neg(c.into())
                } else {
                    BoolLit::Pos(c.into())
                };
                let e = b.lin_expr([(x.into(), 1)], 1);
                b.add_implies_constraint(lit, LinPred::leq(e, 2), "c");
            },
            w,
            |a| {
                let cond_true = if negated { a[0] == 0 } else { a[0] == 1 };
                if cond_true { (a[1] + 1 - 2).max(0) } else { 0 }
            },
            1,
        );

        // Unconditionally infeasible when cond=1 (lo > rhs): x in [3, 5], cond => x <= 1
        verify_objectify_case(
            |b| {
                let c = b.declare_base_var("c", VarKind::Bool).unwrap();
                let x = b
                    .declare_base_var("x", VarKind::Int { min: 3, max: 5 })
                    .unwrap();
                let lit = if negated {
                    BoolLit::Neg(c.into())
                } else {
                    BoolLit::Pos(c.into())
                };
                let e = b.var_expr(x);
                b.add_implies_constraint(lit, LinPred::leq(e, 1), "c");
            },
            w,
            |a| {
                let cond_true = if negated { a[0] == 0 } else { a[0] == 1 };
                i64::from(cond_true)
            },
            0,
        );

        // Overlapping cond.node() inside expr: cond(c) => c + x <= 2
        verify_objectify_case(
            |b| {
                let c = b.declare_base_var("c", VarKind::Bool).unwrap();
                let x = b
                    .declare_base_var("x", VarKind::Int { min: 0, max: 3 })
                    .unwrap();
                let lit = if negated {
                    BoolLit::Neg(c.into())
                } else {
                    BoolLit::Pos(c.into())
                };
                let e = b.lin_expr([(c.into(), 1), (x.into(), 1)], 0);
                b.add_implies_constraint(lit, LinPred::leq(e, 2), "c");
            },
            w,
            |a| {
                let cond_true = if negated { a[0] == 0 } else { a[0] == 1 };
                if cond_true {
                    (a[0] + a[1] - 2).max(0)
                } else {
                    0
                }
            },
            1,
        );
    }

    // 2. Implies Geq: Pos and Neg, interior, always-sat, unconditionally-infeasible, and overlap
    for negated in [false, true] {
        // Interior
        verify_objectify_case(
            |b| {
                let c = b.declare_base_var("c", VarKind::Bool).unwrap();
                let x = b
                    .declare_base_var("x", VarKind::Int { min: 0, max: 4 })
                    .unwrap();
                let lit = if negated {
                    BoolLit::Neg(c.into())
                } else {
                    BoolLit::Pos(c.into())
                };
                let e = b.lin_expr([(x.into(), 1)], -1);
                b.add_implies_constraint(lit, LinPred::geq(e, 1), "c");
            },
            w,
            |a| {
                let cond_true = if negated { a[0] == 0 } else { a[0] == 1 };
                if cond_true {
                    (1 - (a[1] - 1)).max(0)
                } else {
                    0
                }
            },
            1,
        );

        // Unconditionally infeasible when cond=1 (hi < rhs): x in [0, 2], cond => x >= 5
        verify_objectify_case(
            |b| {
                let c = b.declare_base_var("c", VarKind::Bool).unwrap();
                let x = b
                    .declare_base_var("x", VarKind::Int { min: 0, max: 2 })
                    .unwrap();
                let lit = if negated {
                    BoolLit::Neg(c.into())
                } else {
                    BoolLit::Pos(c.into())
                };
                let e = b.var_expr(x);
                b.add_implies_constraint(lit, LinPred::geq(e, 5), "c");
            },
            w,
            |a| {
                let cond_true = if negated { a[0] == 0 } else { a[0] == 1 };
                i64::from(cond_true)
            },
            0,
        );

        // Overlapping cond.node() inside expr: cond(c) => 2*c + x >= 3
        verify_objectify_case(
            |b| {
                let c = b.declare_base_var("c", VarKind::Bool).unwrap();
                let x = b
                    .declare_base_var("x", VarKind::Int { min: 0, max: 3 })
                    .unwrap();
                let lit = if negated {
                    BoolLit::Neg(c.into())
                } else {
                    BoolLit::Pos(c.into())
                };
                let e = b.lin_expr([(c.into(), 2), (x.into(), 1)], 0);
                b.add_implies_constraint(lit, LinPred::geq(e, 3), "c");
            },
            w,
            |a| {
                let cond_true = if negated { a[0] == 0 } else { a[0] == 1 };
                if cond_true {
                    (3 - (2 * a[0] + a[1])).max(0)
                } else {
                    0
                }
            },
            1,
        );
    }

    // 3. Implies Eq: two-sided, one-sided (only Leq / only Geq), out-of-range, always-sat
    for negated in [false, true] {
        // Two-sided: x in [0, 4], cond => x == 2 (2 penalty extras: half_idx 0 and 1)
        verify_objectify_case(
            |b| {
                let c = b.declare_base_var("c", VarKind::Bool).unwrap();
                let x = b
                    .declare_base_var("x", VarKind::Int { min: 0, max: 4 })
                    .unwrap();
                let lit = if negated {
                    BoolLit::Neg(c.into())
                } else {
                    BoolLit::Pos(c.into())
                };
                let e = b.var_expr(x);
                b.add_implies_constraint(lit, LinPred::eq(e, 2), "c");
            },
            w,
            |a| {
                let cond_true = if negated { a[0] == 0 } else { a[0] == 1 };
                if cond_true { (a[1] - 2).abs() } else { 0 }
            },
            2,
        );

        // Out-of-range: x in [0, 2], cond => x == 5 (direct cond, 0 extras)
        verify_objectify_case(
            |b| {
                let c = b.declare_base_var("c", VarKind::Bool).unwrap();
                let x = b
                    .declare_base_var("x", VarKind::Int { min: 0, max: 2 })
                    .unwrap();
                let lit = if negated {
                    BoolLit::Neg(c.into())
                } else {
                    BoolLit::Pos(c.into())
                };
                let e = b.var_expr(x);
                b.add_implies_constraint(lit, LinPred::eq(e, 5), "c");
            },
            w,
            |a| {
                let cond_true = if negated { a[0] == 0 } else { a[0] == 1 };
                i64::from(cond_true)
            },
            0,
        );
    }

    // One-sided Implies Eq: verify fixed half_idx convention (0 = Leq, 1 = Geq)
    {
        // lo == rhs < hi -> only Leq half emitted with half_idx == 0
        let mut b = IrBuilder::<&str, String, &str, &str>::new();
        let c = b.declare_base_var("c", VarKind::Bool).unwrap();
        let x = b
            .declare_base_var("x", VarKind::Int { min: 0, max: 3 })
            .unwrap();
        let e = b.var_expr(x);
        b.add_implies_constraint(BoolLit::Pos(c.into()), LinPred::eq(e, 0), "c");
        let m = b.build().unwrap();
        let mut seen_halves = Vec::new();
        let obj_m = m
            .objectify(
                |_, _, _| Some((w, "soft")),
                |cid, half| {
                    seen_halves.push(half);
                    format!("pen_{}_{}", cid.index(), half)
                },
            )
            .unwrap();
        assert_eq!(seen_halves, vec![0]);
        assert_ilp_matches_evaluator(&obj_m);
    }
    {
        // lo < rhs == hi -> only Geq half emitted with half_idx == 1
        let mut b = IrBuilder::<&str, String, &str, &str>::new();
        let c = b.declare_base_var("c", VarKind::Bool).unwrap();
        let x = b
            .declare_base_var("x", VarKind::Int { min: 0, max: 3 })
            .unwrap();
        let e = b.var_expr(x);
        b.add_implies_constraint(BoolLit::Pos(c.into()), LinPred::eq(e, 3), "c");
        let m = b.build().unwrap();
        let mut seen_halves = Vec::new();
        let obj_m = m
            .objectify(
                |_, _, _| Some((w, "soft")),
                |cid, half| {
                    seen_halves.push(half);
                    format!("pen_{}_{}", cid.index(), half)
                },
            )
            .unwrap();
        assert_eq!(seen_halves, vec![1]);
        assert_ilp_matches_evaluator(&obj_m);
    }
}

#[test]
fn objectify_infeasible_case() {
    let w = ObjectiveWeight::new(9, 2).unwrap();
    verify_objectify_case(
        |b| {
            let _x = b.declare_base_var("x", VarKind::Bool).unwrap();
            b.add_constraint(ConstraintExpr::Infeasible, "inf");
        },
        w,
        |_| 1,
        0,
    );
}

#[test]
fn filter_and_objectify_order_zero_weight_and_errors() {
    // 1. Pre-existing objectives filtered, newly emitted penalty terms NOT filtered by keep_objective_node
    let mut b = IrBuilder::<&str, String, &str, &str>::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: 0, max: 3 })
        .unwrap();
    let e = b.var_expr(x);
    b.add_linear_constraint(LinPred::leq(e, 1), "soft_c");
    let e2 = b.var_expr(x);
    b.add_linear_constraint(LinPred::geq(e2, 2), "zero_w_c");
    let o_expr = b.var_expr(x);
    b.add_objective_tagged(ObjectiveWeight::integer(10), o_expr, "old_obj");
    let model = b.build().unwrap();

    let res = model
        .filter_and_objectify(
            |_cid, _expr, desc| match *desc {
                "soft_c" => ConstraintAction::Objectify {
                    weight: ObjectiveWeight::integer(5),
                    tag: "new_soft",
                },
                "zero_w_c" => ConstraintAction::Objectify {
                    weight: ObjectiveWeight::ZERO,
                    tag: "ignored",
                },
                _ => ConstraintAction::Drop,
            },
            // Reject ALL pre-existing objective nodes!
            |_node, _tag| false,
            |cid, half| format!("pen_{}_{}", cid.index(), half),
        )
        .unwrap();

    // Old objective filtered out, zero-weight constraint dropped without extra, soft_c penalty KEPT!
    assert_eq!(res.num_constraints(), 0);
    assert_eq!(res.num_extras(), 1);
    assert_eq!(res.num_objectives(), 1);
    assert_eq!(res.objectives()[0].tag, "new_soft");

    let ev = res.compile_evaluator();
    let mut scratch = ev.new_scratch();
    for v in 0..=3 {
        assert_eq!(
            ev.eval_objective(&[v], &mut scratch).unwrap(),
            (5 * (v - 1).max(0)) as f64
        );
    }

    // 2. Error: InvalidObjectiveWeight (den == 0 and negative)
    let err_zero_den = model
        .objectify(
            |cid, _, _| {
                if cid.index() == 0 {
                    Some((ObjectiveWeight { num: 1, den: 0 }, "bad"))
                } else {
                    None
                }
            },
            |cid, h| format!("p_{}_{}", cid.index(), h),
        )
        .unwrap_err();
    assert_eq!(
        err_zero_den,
        ObjectifyError::InvalidObjectiveWeight {
            constraint: ConstraintId::new(0)
        }
    );

    let err_neg = model
        .objectify(
            |cid, _, _| {
                if cid.index() == 1 {
                    Some((ObjectiveWeight::integer(-3), "bad"))
                } else {
                    None
                }
            },
            |cid, h| format!("p_{}_{}", cid.index(), h),
        )
        .unwrap_err();
    assert_eq!(
        err_neg,
        ObjectifyError::InvalidObjectiveWeight {
            constraint: ConstraintId::new(1)
        }
    );

    // 3. Error: DuplicateExtra (collision with existing extra AND collision between two penalty extras)
    let mut b_dup = IrBuilder::<&str, String, &str, &str>::new();
    let x = b_dup
        .declare_base_var("x", VarKind::Int { min: 0, max: 3 })
        .unwrap();
    let ex = b_dup.var_expr(x);
    let existing = b_dup
        .define_extra("existing".to_string(), ExtraDef::MaxZero(ex))
        .unwrap();
    let e_keep = b_dup.var_expr(existing);
    b_dup.add_linear_constraint(LinPred::leq(e_keep, 3), "keep");
    let e_s1 = b_dup.var_expr(x);
    b_dup.add_linear_constraint(LinPred::leq(e_s1, 1), "s1");
    let e_s2 = b_dup.var_expr(x);
    b_dup.add_linear_constraint(LinPred::geq(e_s2, 2), "s2");
    let m_dup = b_dup.build().unwrap();

    let err_existing = m_dup
        .objectify(
            |_, _, desc| (*desc == "s1").then_some((ObjectiveWeight::ONE, "t")),
            |_, _| "existing".to_string(),
        )
        .unwrap_err();
    assert_eq!(
        err_existing,
        ObjectifyError::DuplicateExtra("existing".to_string())
    );

    let err_self_dup = m_dup
        .objectify(
            |_, _, desc| (*desc != "keep").then_some((ObjectiveWeight::ONE, "t")),
            |_, _| "same_pen".to_string(),
        )
        .unwrap_err();
    assert_eq!(
        err_self_dup,
        ObjectifyError::DuplicateExtra("same_pen".to_string())
    );

    // 4. Error: ArithmeticOverflow (expr.constant - rhs overflows i64)
    let mut b_ovf = IrBuilder::<&str, String, &str, &str>::new();
    let x = b_ovf
        .declare_base_var("x", VarKind::Int { min: -10, max: 10 })
        .unwrap();
    let e_ovf = b_ovf.lin_expr([(x.into(), 1)], i64::MAX);
    b_ovf.add_linear_constraint(LinPred::leq(e_ovf, -10), "ovf");
    let m_ovf = b_ovf.build().unwrap();
    let err_ovf = m_ovf
        .objectify(
            |_, _, _| Some((ObjectiveWeight::ONE, "t")),
            |cid, h| format!("p_{}_{}", cid.index(), h),
        )
        .unwrap_err();
    assert_eq!(
        err_ovf,
        ObjectifyError::ArithmeticOverflow {
            constraint: ConstraintId::new(0)
        }
    );

    // 5. Error: BoundOverflow (propagated MaxZero/Abs bounds overflow i64)
    let mut b_bo = IrBuilder::<&str, String, &str, &str>::new();
    let x = b_bo
        .declare_base_var(
            "x",
            VarKind::Int {
                min: i64::MIN / 2,
                max: i64::MAX / 2,
            },
        )
        .unwrap();
    let e_bo = b_bo.lin_expr([(x.into(), 3)], 0);
    b_bo.add_linear_constraint(LinPred::leq(e_bo, 0), "bo");
    let m_bo = b_bo.build().unwrap();
    let err_bo = m_bo
        .objectify(
            |_, _, _| Some((ObjectiveWeight::ONE, "t")),
            |_, _| "pen_bo".to_string(),
        )
        .unwrap_err();
    assert_eq!(
        err_bo,
        ObjectifyError::BoundOverflow {
            extra: "pen_bo".to_string()
        }
    );
}

// ---------------------------------------------------------------------------
// 7. IrModelDesc roundtrip, serde JSON, and all 11 DescError negative tests
// ---------------------------------------------------------------------------

fn build_rich_all_operators_model()
-> IrModel<&'static str, &'static str, &'static str, &'static str> {
    let mut b = IrBuilder::<&str, &str, &str, &str>::new();
    let b0 = b.declare_base_var("b0", VarKind::Bool).unwrap();
    let b1 = b.declare_base_var("b1", VarKind::Bool).unwrap();
    let x = b
        .declare_base_var("x", VarKind::Int { min: -2, max: 3 })
        .unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: 0, max: 3 })
        .unwrap();

    let def_and = b.extra_bool_and([BoolLit::Pos(b0.into()), BoolLit::Neg(b1.into())]);
    let e_and = b.define_extra("e_and", def_and).unwrap();

    let def_or = b.extra_bool_or([BoolLit::Pos(b0.into()), BoolLit::Pos(b1.into())]);
    let e_or = b.define_extra("e_or", def_or).unwrap();

    let def_dot = b.extra_bool_dot([(BoolLit::Pos(e_and.into()), BoolLit::Pos(e_or.into()))]);
    let e_dot = b.define_extra("e_dot", def_dot).unwrap();

    let expr_xy = b.lin_expr([(x.into(), 1), (y.into(), 1)], 0);
    let e_reify = b
        .define_extra("e_reify", ExtraDef::Reify(LinPred::geq(expr_xy, 1)))
        .unwrap();

    let e_x = b.var_expr(x);
    let e_y = b.var_expr(y);
    let def_min = b.extra_int_min([e_x, e_y]);
    let e_min = b.define_extra("e_min", def_min).unwrap();

    let e_x2 = b.var_expr(x);
    let e_y2 = b.var_expr(y);
    let def_max = b.extra_int_max([e_x2, e_y2]);
    let e_max = b.define_extra("e_max", def_max).unwrap();

    let diff_xy = b.lin_expr([(x.into(), 1), (y.into(), -1)], 0);
    let e_mz = b.define_extra("e_mz", ExtraDef::MaxZero(diff_xy)).unwrap();

    let diff_min_max = b.lin_expr([(e_max.into(), 1), (e_min.into(), -1)], -1);
    let e_abs = b
        .define_extra("e_abs", ExtraDef::Abs(diff_min_max))
        .unwrap();

    let c0_e = b.lin_expr([(e_dot.into(), 1), (e_reify.into(), 1)], 0);
    b.add_linear_constraint(LinPred::geq(c0_e, 1), "c_lin");

    let c1_e = b.var_expr(e_max);
    b.add_implies_constraint(BoolLit::Pos(e_and.into()), LinPred::leq(c1_e, 2), "c_imp");

    // Repeated objective tags to test deduplication preserving first-appearance order!
    let o0 = b.var_expr(e_mz);
    b.add_objective_tagged(ObjectiveWeight::new(3, 2).unwrap(), o0, "tag_a");
    let o1 = b.var_expr(e_abs);
    b.add_objective_tagged(ObjectiveWeight::integer(2), o1, "tag_b");
    let o2 = b.var_expr(x);
    b.add_objective_tagged(ObjectiveWeight::integer(1), o2, "tag_a");

    b.build().unwrap()
}

#[test]
fn desc_roundtrip_preserves_evaluator_and_ilp() {
    let model = build_rich_all_operators_model();
    let (desc, maps) = model.to_desc();

    assert_eq!(maps.base_vars, vec!["b0", "b1", "x", "y"]);
    assert_eq!(maps.constraints, vec!["c_lin", "c_imp"]);
    assert_eq!(maps.objective_tags, vec!["tag_a", "tag_b"]);

    let rebuilt = desc.to_model().expect("valid desc must rebuild");
    assert_eq!(rebuilt.stats(), model.stats());

    let ev1 = model.compile_evaluator();
    let ev2 = rebuilt.compile_evaluator();
    let mut s1 = ev1.new_scratch();
    let mut s2 = ev2.new_scratch();

    for a in enumerate_assignments(&model) {
        assert_eq!(
            ev1.check(&a, &mut s1).unwrap(),
            ev2.check(&a, &mut s2).unwrap()
        );
        let o1 = ev1.eval_objective(&a, &mut s1).unwrap();
        let o2 = ev2.eval_objective(&a, &mut s2).unwrap();
        assert!((o1 - o2).abs() < 1e-12);

        let by1 = ev1.eval_objective_by_tag(&a, &mut s1).unwrap();
        let by2_raw = ev2.eval_objective_by_tag(&a, &mut s2).unwrap();
        let by2: HashMap<&str, f64> = by2_raw
            .into_iter()
            .map(|(k, v)| (maps.objective_tags[k as usize], v))
            .collect();
        assert_eq!(by1.len(), by2.len());
        for (k, v1) in &by1 {
            assert!((v1 - by2[k]).abs() < 1e-12);
        }
    }

    assert_ilp_matches_evaluator(&model);
    assert_ilp_matches_evaluator(&rebuilt);
}

#[cfg(feature = "serde")]
#[test]
fn desc_serde_json_roundtrip() {
    let model = build_rich_all_operators_model();
    let (desc, maps) = model.to_desc();

    let json = serde_json::to_string(&desc).expect("serialize IrModelDesc to JSON");
    let decoded: IrModelDesc =
        serde_json::from_str(&json).expect("deserialize IrModelDesc from JSON");
    assert_eq!(desc, decoded);

    let rebuilt = decoded.to_model().expect("rebuilt model from JSON desc");
    assert_eq!(rebuilt.stats(), model.stats());

    let ev1 = model.compile_evaluator();
    let ev2 = rebuilt.compile_evaluator();
    let mut s1 = ev1.new_scratch();
    let mut s2 = ev2.new_scratch();
    for a in enumerate_assignments(&model) {
        assert_eq!(
            ev1.check(&a, &mut s1).unwrap(),
            ev2.check(&a, &mut s2).unwrap()
        );
        assert_eq!(
            ev1.eval_objective(&a, &mut s1).unwrap(),
            ev2.eval_objective(&a, &mut s2).unwrap()
        );
    }
    assert_eq!(maps.objective_tags, vec!["tag_a", "tag_b"]);
    assert_ilp_matches_evaluator(&rebuilt);
}

#[test]
fn desc_validation_all_11_error_variants() {
    let base_model = build_rich_all_operators_model();
    let (valid_desc, _) = base_model.to_desc();

    // 1. ExtraBoundsLenMismatch
    {
        let mut d = valid_desc.clone();
        d.extra_bounds.pop();
        assert!(matches!(
            d.to_model(),
            Err(DescError::ExtraBoundsLenMismatch { .. })
        ));
    }

    // 2. InvalidBaseBounds
    {
        let mut d = valid_desc.clone();
        d.base_vars[2] = VarKind::Int { min: 5, max: 2 };
        assert_eq!(
            d.to_model(),
            Err(DescError::InvalidBaseBounds {
                index: 2,
                min: 5,
                max: 2
            })
        );
    }

    // 3. SliceOutOfBounds (lin_terms, bool_lits, bool_pairs, lin_exprs, inner IntMin, u32 overflow)
    {
        let mut d = valid_desc.clone();
        d.arena_lin_terms.clear();
        assert!(matches!(
            d.to_model(),
            Err(DescError::SliceOutOfBounds {
                kind: "lin_terms",
                ..
            })
        ));
    }
    {
        let mut d = valid_desc.clone();
        d.arena_bool_lits.clear();
        assert!(matches!(
            d.to_model(),
            Err(DescError::SliceOutOfBounds {
                kind: "bool_lits",
                ..
            })
        ));
    }
    {
        let mut d = valid_desc.clone();
        d.arena_bool_pairs.clear();
        assert!(matches!(
            d.to_model(),
            Err(DescError::SliceOutOfBounds {
                kind: "bool_pairs",
                ..
            })
        ));
    }
    {
        let mut d = valid_desc.clone();
        d.arena_lin_exprs.clear();
        assert!(matches!(
            d.to_model(),
            Err(DescError::SliceOutOfBounds {
                kind: "lin_exprs",
                ..
            })
        ));
    }
    {
        // Inner LinExprRef::terms out of bounds inside IntMin
        let mut d = valid_desc.clone();
        let bad_slice = SliceRef::new(u32::MAX, 2); // u32::checked_add overflow!
        d.arena_lin_exprs[0].terms = bad_slice;
        assert!(matches!(
            d.to_model(),
            Err(DescError::SliceOutOfBounds {
                kind: "lin_terms",
                ..
            })
        ));
    }

    // 4. InvalidBaseVarId
    {
        let mut d = valid_desc.clone();
        d.constraints.push(ConstraintExpr::Linear(LinPred::leq(
            LinExprRef {
                terms: SliceRef::new(d.arena_lin_terms.len() as u32, 1),
                constant: 0,
            },
            0,
        )));
        d.arena_lin_terms
            .push((NodeId::Base(BaseVarId::new(99)), 1));
        assert_eq!(
            d.to_model(),
            Err(DescError::InvalidBaseVarId {
                id: BaseVarId::new(99)
            })
        );
    }

    // 5. InvalidExtraId (non-topological self-reference & forward-reference cycle, plus out-of-range in constraint)
    {
        // Self-reference at extra 0 (limit = 0)
        let d = IrModelDesc {
            base_vars: vec![VarKind::Bool],
            extra_defs: vec![ExtraDef::BoolAnd(SliceRef::new(0, 1))],
            extra_bounds: vec![Bounds::BOOL],
            constraints: vec![],
            objectives: vec![],
            arena_lin_terms: vec![],
            arena_bool_lits: vec![BoolLit::Pos(NodeId::Extra(ExtraId::new(0)))],
            arena_bool_pairs: vec![],
            arena_lin_exprs: vec![],
        };
        assert_eq!(
            d.to_model(),
            Err(DescError::InvalidExtraId {
                id: ExtraId::new(0),
                limit: 0
            })
        );
    }
    {
        // Forward reference (extra 0 -> extra 1, extra 1 -> extra 0)
        let d = IrModelDesc {
            base_vars: vec![VarKind::Bool],
            extra_defs: vec![
                ExtraDef::BoolAnd(SliceRef::new(0, 1)),
                ExtraDef::BoolAnd(SliceRef::new(1, 1)),
            ],
            extra_bounds: vec![Bounds::BOOL, Bounds::BOOL],
            constraints: vec![],
            objectives: vec![],
            arena_lin_terms: vec![],
            arena_bool_lits: vec![
                BoolLit::Pos(NodeId::Extra(ExtraId::new(1))),
                BoolLit::Pos(NodeId::Extra(ExtraId::new(0))),
            ],
            arena_bool_pairs: vec![],
            arena_lin_exprs: vec![],
        };
        assert_eq!(
            d.to_model(),
            Err(DescError::InvalidExtraId {
                id: ExtraId::new(1),
                limit: 0
            })
        );
    }
    {
        // Out-of-range extra in constraint
        let mut d = valid_desc.clone();
        let bad_e = ExtraId::new(d.extra_defs.len() as u32);
        d.constraints.push(ConstraintExpr::Implies {
            cond: BoolLit::Pos(NodeId::Extra(bad_e)),
            target: LinPred::leq(LinExprRef::ZERO, 0),
        });
        assert_eq!(
            d.to_model(),
            Err(DescError::InvalidExtraId {
                id: bad_e,
                limit: d.extra_defs.len()
            })
        );
    }

    // 6. NonCanonicalLinTerms (unsorted, duplicate, zero coeff)
    for bad_terms in [
        vec![
            (NodeId::Base(BaseVarId::new(1)), 1),
            (NodeId::Base(BaseVarId::new(0)), 1),
        ],
        vec![
            (NodeId::Base(BaseVarId::new(0)), 1),
            (NodeId::Base(BaseVarId::new(0)), 2),
        ],
        vec![(NodeId::Base(BaseVarId::new(0)), 0)],
    ] {
        let len = bad_terms.len() as u32;
        let d = IrModelDesc {
            base_vars: vec![VarKind::Bool, VarKind::Bool],
            extra_defs: vec![],
            extra_bounds: vec![],
            constraints: vec![ConstraintExpr::Linear(LinPred::leq(
                LinExprRef {
                    terms: SliceRef::new(0, len),
                    constant: 0,
                },
                1,
            ))],
            objectives: vec![],
            arena_lin_terms: bad_terms,
            arena_bool_lits: vec![],
            arena_bool_pairs: vec![],
            arena_lin_exprs: vec![],
        };
        assert_eq!(d.to_model(), Err(DescError::NonCanonicalLinTerms));
    }

    // 7. EmptyIntAggregate (IntMin and IntMax)
    for def in [
        ExtraDef::IntMin(SliceRef::EMPTY),
        ExtraDef::IntMax(SliceRef::EMPTY),
    ] {
        let d = IrModelDesc {
            base_vars: vec![VarKind::Bool],
            extra_defs: vec![def],
            extra_bounds: vec![Bounds::BOOL],
            constraints: vec![],
            objectives: vec![],
            arena_lin_terms: vec![],
            arena_bool_lits: vec![],
            arena_bool_pairs: vec![],
            arena_lin_exprs: vec![],
        };
        assert_eq!(d.to_model(), Err(DescError::EmptyIntAggregate { index: 0 }));
    }

    // 8. NonBooleanLiteral (in ExtraDef and in Implies)
    {
        let d = IrModelDesc {
            base_vars: vec![VarKind::Int { min: 0, max: 2 }],
            extra_defs: vec![ExtraDef::BoolOr(SliceRef::new(0, 1))],
            extra_bounds: vec![Bounds::BOOL],
            constraints: vec![],
            objectives: vec![],
            arena_lin_terms: vec![],
            arena_bool_lits: vec![BoolLit::Pos(NodeId::Base(BaseVarId::new(0)))],
            arena_bool_pairs: vec![],
            arena_lin_exprs: vec![],
        };
        assert_eq!(
            d.to_model(),
            Err(DescError::NonBooleanLiteral {
                node: NodeId::Base(BaseVarId::new(0))
            })
        );
    }
    {
        let d = IrModelDesc {
            base_vars: vec![VarKind::Int { min: -1, max: 1 }],
            extra_defs: vec![],
            extra_bounds: vec![],
            constraints: vec![ConstraintExpr::Implies {
                cond: BoolLit::Neg(NodeId::Base(BaseVarId::new(0))),
                target: LinPred::leq(LinExprRef::ZERO, 0),
            }],
            objectives: vec![],
            arena_lin_terms: vec![],
            arena_bool_lits: vec![],
            arena_bool_pairs: vec![],
            arena_lin_exprs: vec![],
        };
        assert_eq!(
            d.to_model(),
            Err(DescError::NonBooleanLiteral {
                node: NodeId::Base(BaseVarId::new(0))
            })
        );
    }

    // 9. ExtraBoundsMismatch
    {
        let mut d = valid_desc.clone();
        d.extra_bounds[0] = Bounds { min: 0, max: 99 };
        assert!(matches!(
            d.to_model(),
            Err(DescError::ExtraBoundsMismatch { index: 0, .. })
        ));
    }

    // 10. InvalidObjectiveWeight
    {
        let mut d = valid_desc.clone();
        d.objectives[1].weight = ObjectiveWeight { num: 1, den: 0 };
        assert_eq!(
            d.to_model(),
            Err(DescError::InvalidObjectiveWeight { index: 1 })
        );
    }

    // 11. ArithmeticOverflow (propagated extra bound overflow & i128 lin expr bound overflow)
    {
        let d = IrModelDesc {
            base_vars: vec![VarKind::Int {
                min: i64::MIN / 2,
                max: i64::MAX / 2,
            }],
            extra_defs: vec![ExtraDef::Abs(LinExprRef {
                terms: SliceRef::new(0, 1),
                constant: 0,
            })],
            extra_bounds: vec![Bounds { min: 0, max: 1 }],
            constraints: vec![],
            objectives: vec![],
            arena_lin_terms: vec![(NodeId::Base(BaseVarId::new(0)), 3)],
            arena_bool_lits: vec![],
            arena_bool_pairs: vec![],
            arena_lin_exprs: vec![],
        };
        assert_eq!(d.to_model(), Err(DescError::ArithmeticOverflow));
    }
    {
        // i128 overflow in constraint linear expression (5 terms of i64::MAX * i64::MAX)
        let d = IrModelDesc {
            base_vars: vec![
                VarKind::Int {
                    min: 0,
                    max: i64::MAX,
                };
                5
            ],
            extra_defs: vec![],
            extra_bounds: vec![],
            constraints: vec![ConstraintExpr::Linear(LinPred::leq(
                LinExprRef {
                    terms: SliceRef::new(0, 5),
                    constant: 0,
                },
                0,
            ))],
            objectives: vec![],
            arena_lin_terms: (0..5)
                .map(|i| (NodeId::Base(BaseVarId::new(i)), i64::MAX))
                .collect(),
            arena_bool_lits: vec![],
            arena_bool_pairs: vec![],
            arena_lin_exprs: vec![],
        };
        assert_eq!(d.to_model(), Err(DescError::ArithmeticOverflow));
    }
}
