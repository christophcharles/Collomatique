use std::collections::{HashMap, HashSet};

use collomatique_ilp::solvers::collo_cbc::ColloCbcSolver;
use collomatique_ilp::solvers::{Solver, SolverModel};
use collomatique_ilp::{ConfigData, Problem, ProblemBuilder, UsableData, Variable};
use collomatique_ilp_modeler::InternalVar;

use crate::*;

// ---------------------------------------------------------------------------
// Test helpers & brute-force equivalence oracle
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct StrDesc(&'static str);

impl ViolationImplication for StrDesc {
    type CategoryKey = ();

    fn violation_category(&self) -> Option<Self::CategoryKey> {
        None
    }

    fn violation_implies(&self, other: &Self) -> bool {
        self == other
    }
}

/// Enumerate every integer point in the Cartesian product of base-variable domains.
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

fn count_ilp_helpers<B: UsableData, E: UsableData, C: UsableData>(
    problem: &Problem<IlpVar<B, E>, IlpConstraintSource<E, C>>,
) -> (usize, usize) {
    let mut total = 0;
    let mut binary = 0;
    for (v, kind) in problem.get_variables() {
        if matches!(v, IlpVar::Helper { .. }) {
            total += 1;
            if kind.is_binary() {
                binary += 1;
            }
        }
    }
    (total, binary)
}

fn count_modeler_helpers<B: UsableData, E: UsableData, C: UsableData>(
    problem: &Problem<InternalVar<B, E>, collomatique_ilp_modeler::ConstraintSource<E, C>>,
) -> (usize, usize) {
    let mut total = 0;
    let mut binary = 0;
    for (v, kind) in problem.get_variables() {
        if matches!(v, InternalVar::Helper { .. }) {
            total += 1;
            if kind.is_binary() {
                binary += 1;
            }
        }
    }
    (total, binary)
}

/// Brute-force oracle comparing `lower_to_ilp_problem` + `ColloCbcSolver` against
/// `CompiledEvaluator` on feasibility, optimal objective value, and solution validity.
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
    let solver = ColloCbcSolver::new();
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
                "ILP solution {base_vals:?} violates evaluator constraints: {:?}",
                evaluator.check(&base_vals, &mut scratch).unwrap()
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

/// Exhaustively pin every base assignment and verify that an extra's ILP value matches
/// `CompiledEvaluator::reconstruct_extras` exactly.
fn assert_extra_exact_on_all_assignments<B, E, C, O>(model: &IrModel<B, E, C, O>, extra_id: ExtraId)
where
    B: UsableData,
    E: UsableData,
    C: UsableData,
    O: Clone,
{
    let evaluator = model.compile_evaluator();
    let problem = model
        .lower_to_ilp_problem()
        .expect("lower_to_ilp_problem should succeed");
    let solver = ColloCbcSolver::new();
    let extra_name = model.extra_name(extra_id).clone();

    for assignment in enumerate_assignments(model) {
        let expected_extras = evaluator.reconstruct_extras(&assignment).unwrap();
        let expected_val = expected_extras[extra_id.index()] as f64;

        let mut fixes: HashMap<IlpVar<B, E>, f64> = HashMap::new();
        for ((name, _), &val) in model.base_vars().iter().zip(&assignment) {
            fixes.insert(IlpVar::Base(name.clone()), val as f64);
        }

        let mut pb = ProblemBuilder::<IlpVar<B, E>, IlpConstraintSource<E, C>>::new();
        for (v, kind) in problem.get_variables() {
            if let Some(&fixed_val) = fixes.get(v) {
                pb = pb.set_variable(v.clone(), Variable::integer().min(fixed_val).max(fixed_val));
            } else {
                pb = pb.set_variable(v.clone(), kind.clone());
            }
        }
        for (c, src) in problem.get_constraints() {
            pb = pb.add_constraint(c.clone(), src.clone());
        }
        pb = pb.set_objective(problem.get_objective().clone());
        let pinned_pb = pb.build().unwrap();

        let sol = solver
            .build_model(&pinned_pb)
            .solve()
            .unwrap_or_else(|| panic!("expected feasible solution for assignment {assignment:?}"));
        let got_val = sol
            .get(IlpVar::Extra(extra_name.clone()))
            .expect("extra missing from solution");
        assert!(
            (got_val - expected_val).abs() < 1e-5,
            "extra {extra_name:?} mismatch on assignment {assignment:?}: ILP={got_val}, eval={expected_val}"
        );
    }
}

// ===========================================================================
// GROUP 1: Polarity & constraint_reachable_extras unit tests
// ===========================================================================

#[test]
fn polarity_lattice_operations() {
    use Polarity::*;
    let all = [Unused, PosOnly, NegOnly, Both];

    for &p in &all {
        assert_eq!(Unused.merge(p), p);
        assert_eq!(p.merge(Unused), p);
        assert_eq!(p.merge(p), p);
        assert_eq!(Both.merge(p), Both);
        assert_eq!(p.merge(Both), Both);
        for &q in &all {
            assert_eq!(p.merge(q), q.merge(p));
        }
    }
    assert_eq!(PosOnly.merge(NegOnly), Both);
    assert_eq!(NegOnly.merge(PosOnly), Both);

    assert_eq!(Unused.flip(), Unused);
    assert_eq!(PosOnly.flip(), NegOnly);
    assert_eq!(NegOnly.flip(), PosOnly);
    assert_eq!(Both.flip(), Both);

    for &p in &all {
        assert_eq!(p.apply_coeff(5), p);
        assert_eq!(p.apply_coeff(-3), p.flip());
        assert_eq!(p.apply_coeff(0), Unused);
    }
}

#[test]
fn polarity_constraints_and_objectives() {
    let mut b = IrBuilder::<&str, &str, &str>::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: -5, max: 5 })
        .unwrap();
    let y = b.declare_base_var("y", VarKind::Bool).unwrap();

    let ex = b.var_expr(x);
    let e_leq_pos = b.define_extra("e_leq_pos", ExtraDef::MaxZero(ex)).unwrap();
    let e_leq_neg = b.define_extra("e_leq_neg", ExtraDef::MaxZero(ex)).unwrap();
    let e_geq_pos = b.define_extra("e_geq_pos", ExtraDef::MaxZero(ex)).unwrap();
    let e_eq = b.define_extra("e_eq", ExtraDef::MaxZero(ex)).unwrap();
    let cond_def = b.extra_bool_and([BoolLit::Pos(y.into())]);
    let e_cond = b.define_extra("e_cond", cond_def).unwrap();
    let e_imp_target = b
        .define_extra("e_imp_target", ExtraDef::MaxZero(ex))
        .unwrap();
    let e_obj_pos = b.define_extra("e_obj_pos", ExtraDef::Abs(ex)).unwrap();
    let e_obj_neg = b.define_extra("e_obj_neg", ExtraDef::Abs(ex)).unwrap();
    let e_obj_zero = b.define_extra("e_obj_zero", ExtraDef::Abs(ex)).unwrap();

    // e_leq_pos - 2*e_leq_neg <= 3
    let lhs1 = b.lin_expr([(e_leq_pos.into(), 1), (e_leq_neg.into(), -2)], 0);
    b.add_constraint(ConstraintExpr::Linear(LinPred::leq(lhs1, 3)), "c1");

    // e_geq_pos >= 1
    let lhs2 = b.var_expr(e_geq_pos);
    b.add_constraint(ConstraintExpr::Linear(LinPred::geq(lhs2, 1)), "c2");

    // e_eq == 2
    let lhs3 = b.var_expr(e_eq);
    b.add_constraint(ConstraintExpr::Linear(LinPred::eq(lhs3, 2)), "c3");

    // e_cond => (e_imp_target <= 2)
    let imp_lhs = b.var_expr(e_imp_target);
    b.add_constraint(
        ConstraintExpr::Implies {
            cond: BoolLit::Pos(e_cond.into()),
            target: LinPred::leq(imp_lhs, 2),
        },
        "c4",
    );

    // Infeasible (no-op for polarity)
    b.add_constraint(ConstraintExpr::Infeasible, "c5");

    // Objectives
    let o1 = b.var_expr(e_obj_pos);
    b.add_objective(ObjectiveWeight::new(3, 2).unwrap(), o1);
    let o2 = b.var_expr(e_obj_neg);
    b.add_objective(ObjectiveWeight::new(-1, 4).unwrap(), o2);
    let o3 = b.var_expr(e_obj_zero);
    b.add_objective(ObjectiveWeight::ZERO, o3);

    let model = b.build().unwrap();
    let pol = model.analyze_polarities();
    let reach = constraint_reachable_extras(&model);

    let p_of = |name: &str| pol[model.extra_id(&name).unwrap().index()];
    let r_of = |name: &str| reach[model.extra_id(&name).unwrap().index()];

    assert_eq!(p_of("e_leq_pos"), Polarity::PosOnly);
    assert_eq!(p_of("e_leq_neg"), Polarity::NegOnly);
    assert_eq!(p_of("e_geq_pos"), Polarity::NegOnly);
    assert_eq!(p_of("e_eq"), Polarity::Both);
    assert_eq!(p_of("e_cond"), Polarity::Both);
    assert_eq!(p_of("e_imp_target"), Polarity::PosOnly);
    assert_eq!(p_of("e_obj_pos"), Polarity::PosOnly);
    assert_eq!(p_of("e_obj_neg"), Polarity::NegOnly);
    assert_eq!(p_of("e_obj_zero"), Polarity::Unused);

    assert!(r_of("e_leq_pos"));
    assert!(r_of("e_leq_neg"));
    assert!(r_of("e_geq_pos"));
    assert!(r_of("e_eq"));
    assert!(r_of("e_cond"));
    assert!(r_of("e_imp_target"));
    assert!(!r_of("e_obj_pos"));
    assert!(!r_of("e_obj_neg"));
    assert!(!r_of("e_obj_zero"));
}

#[test]
fn polarity_reverse_topo_propagation() {
    let mut b = IrBuilder::<&str, &str, &str>::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: -4, max: 4 })
        .unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: -4, max: 4 })
        .unwrap();

    // 1. MaxZero with hi <= 0 does NOT propagate polarity to its dep.
    let ex_dead_inner = b.lin_expr([(x.into(), 1)], -10); // [-14, -6]
    let dep_dead_mz = b
        .define_extra("dep_dead_mz", ExtraDef::Abs(ex_dead_inner))
        .unwrap(); // [6, 14]
    let ex_dead = b.lin_expr([(dep_dead_mz.into(), -1)], 0); // [-14, -6], hi <= 0!
    let dead_mz = b
        .define_extra("dead_mz", ExtraDef::MaxZero(ex_dead))
        .unwrap();
    let c_dead = b.var_expr(dead_mz);
    b.add_objective(ObjectiveWeight::ONE, c_dead);

    // 2. Abs with lo >= 0 preserves polarity; Abs with hi <= 0 flips polarity; Abs straddling 0 -> Both.
    let ex_pos_in = b.lin_expr([(x.into(), 1)], 5); // [1, 9]
    let inner_pos = b
        .define_extra("inner_pos", ExtraDef::MaxZero(ex_pos_in))
        .unwrap();
    let ex_abs_pos = b.var_expr(inner_pos); // lo >= 1 > 0
    let abs_pos = b
        .define_extra("abs_pos", ExtraDef::Abs(ex_abs_pos))
        .unwrap();
    let o_abs_pos = b.var_expr(abs_pos);
    b.add_objective(ObjectiveWeight::ONE, o_abs_pos);

    let inner_neg = b
        .define_extra("inner_neg", ExtraDef::MaxZero(ex_pos_in))
        .unwrap();
    let ex_abs_neg = b.lin_expr([(inner_neg.into(), -1)], 0); // [-9, -1], hi <= 0
    let abs_neg = b
        .define_extra("abs_neg", ExtraDef::Abs(ex_abs_neg))
        .unwrap();
    let o_abs_neg = b.var_expr(abs_neg);
    b.add_objective(ObjectiveWeight::ONE, o_abs_neg);

    let ex_x = b.var_expr(x);
    let inner_straddle = b
        .define_extra("inner_straddle", ExtraDef::MaxZero(ex_x))
        .unwrap(); // [0, 4]
    let ex_abs_straddle = b.lin_expr([(inner_straddle.into(), 1)], -2); // [-2, 2]
    let abs_straddle = b
        .define_extra("abs_straddle", ExtraDef::Abs(ex_abs_straddle))
        .unwrap();
    let o_abs_straddle = b.var_expr(abs_straddle);
    b.add_objective(ObjectiveWeight::ONE, o_abs_straddle);

    // 3. Unused extra must NOT pollute a PosOnly dep!
    let ex_y = b.var_expr(y);
    let shared_pos = b
        .define_extra("shared_pos", ExtraDef::MaxZero(ex_y))
        .unwrap();
    let o_shared = b.var_expr(shared_pos);
    b.add_objective(ObjectiveWeight::ONE, o_shared);

    let ex_shared = b.var_expr(shared_pos);
    let unused_reify = b
        .define_extra("unused_reify", ExtraDef::Reify(LinPred::leq(ex_shared, 2)))
        .unwrap();
    b.force_extra(unused_reify);

    let model = b.build().unwrap();
    let pol = model.analyze_polarities();
    let p_of = |name: &str| pol[model.extra_id(&name).unwrap().index()];

    assert_eq!(p_of("dead_mz"), Polarity::PosOnly);
    assert_eq!(p_of("dep_dead_mz"), Polarity::Unused);

    assert_eq!(p_of("abs_pos"), Polarity::PosOnly);
    assert_eq!(p_of("inner_pos"), Polarity::PosOnly);

    // abs_neg has PosOnly; expr is -inner_neg with hi <= 0 -> flipped to NegOnly on expr,
    // and coeff of inner_neg is -1 -> flipped back to PosOnly!
    assert_eq!(p_of("abs_neg"), Polarity::PosOnly);
    assert_eq!(p_of("inner_neg"), Polarity::PosOnly);

    assert_eq!(p_of("abs_straddle"), Polarity::PosOnly);
    assert_eq!(p_of("inner_straddle"), Polarity::Both);

    assert_eq!(p_of("unused_reify"), Polarity::Unused);
    assert_eq!(p_of("shared_pos"), Polarity::PosOnly);
}

// ===========================================================================
// GROUP 2: Matrix / helper-count inspection & error tests
// ===========================================================================

#[test]
fn equity_int_max_minus_int_min_zero_helpers_in_ilp_and_exact_in_modeler() {
    let mut b = IrBuilder::<&str, &str, StrDesc>::new();
    let x0 = b
        .declare_base_var("x0", VarKind::Int { min: 0, max: 5 })
        .unwrap();
    let x1 = b
        .declare_base_var("x1", VarKind::Int { min: 0, max: 5 })
        .unwrap();
    let x2 = b
        .declare_base_var("x2", VarKind::Int { min: 0, max: 5 })
        .unwrap();

    let e0 = b.var_expr(x0);
    let e1 = b.var_expr(x1);
    let e2 = b.var_expr(x2);
    let slice_max = b.lin_expr_slice([e0, e1, e2]);
    let slice_min = b.lin_expr_slice([e0, e1, e2]);

    let z_max = b
        .define_extra("z_max", ExtraDef::IntMax(slice_max))
        .unwrap();
    let z_min = b
        .define_extra("z_min", ExtraDef::IntMin(slice_min))
        .unwrap();

    let diff = b.lin_expr([(z_max.into(), 1), (z_min.into(), -1)], 0);
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::leq(diff, 2)),
        StrDesc("equity"),
    );

    let model = b.build().unwrap();
    let pol = model.analyze_polarities();
    assert_eq!(
        pol[model.extra_id(&"z_max").unwrap().index()],
        Polarity::PosOnly
    );
    assert_eq!(
        pol[model.extra_id(&"z_min").unwrap().index()],
        Polarity::NegOnly
    );

    // Direct ILP problem: ZERO helpers, both z_max and z_min continuous!
    let ilp_pb = model.lower_to_ilp_problem().unwrap();
    let (total_helpers, binary_helpers) = count_ilp_helpers(&ilp_pb);
    assert_eq!(total_helpers, 0);
    assert_eq!(binary_helpers, 0);
    assert!(!ilp_pb.get_variables()[&IlpVar::Extra("z_max")].is_integer());
    assert!(!ilp_pb.get_variables()[&IlpVar::Extra("z_min")].is_integer());

    // Modeler model: constraint-reachable extras promoted to Both -> 3 + 3 = 6 binary helpers.
    let mod_model = model.lower_to_modeler_model().unwrap();
    let (m_helpers, m_binary) = count_modeler_helpers(mod_model.problem());
    assert_eq!(m_helpers, 6);
    assert_eq!(m_binary, 6);
}

#[test]
fn minimized_maxzero_and_abs_zero_helpers_in_both_backends_and_absent_from_checker() {
    let mut b = IrBuilder::<&str, &str, StrDesc>::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: -5, max: 5 })
        .unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: -5, max: 5 })
        .unwrap();

    // Hard constraint on x + y >= 1 (no extras).
    let c_expr = b.lin_expr([(x.into(), 1), (y.into(), 1)], 0);
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::geq(c_expr, 1)),
        StrDesc("sum"),
    );

    // Objective-only MaxZero and Abs.
    let ex_mz = b.var_expr(x);
    let mz = b.define_extra("mz", ExtraDef::MaxZero(ex_mz)).unwrap();
    let ex_abs = b.var_expr(y);
    let ab = b.define_extra("ab", ExtraDef::Abs(ex_abs)).unwrap();

    let o_mz = b.var_expr(mz);
    b.add_objective(ObjectiveWeight::integer(2), o_mz);
    let o_ab = b.var_expr(ab);
    b.add_objective(ObjectiveWeight::integer(3), o_ab);

    let model = b.build().unwrap();

    // Direct ILP: 0 helpers.
    let ilp_pb = model.lower_to_ilp_problem().unwrap();
    assert_eq!(count_ilp_helpers(&ilp_pb), (0, 0));

    // Modeler: 0 helpers in main problem, and objective-only extras absent from checker_problem!
    let mod_model = model.lower_to_modeler_model().unwrap();
    assert_eq!(count_modeler_helpers(mod_model.problem()), (0, 0));
    assert!(
        !mod_model
            .checker_problem()
            .get_variables()
            .contains_key(&InternalVar::Extra("mz"))
    );
    assert!(
        !mod_model
            .checker_problem()
            .get_variables()
            .contains_key(&InternalVar::Extra("ab"))
    );
}

#[test]
fn exact_helper_counts_on_non_convex_and_special_cases() {
    // 1. Non-convex MaxZero (NegOnly -> 1 binary helper)
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let x = b
            .declare_base_var("x", VarKind::Int { min: -3, max: 4 })
            .unwrap();
        let ex = b.var_expr(x);
        let mz = b.define_extra("mz", ExtraDef::MaxZero(ex)).unwrap();
        let omz = b.var_expr(mz);
        b.add_objective(ObjectiveWeight::integer(-1), omz);
        let m = b.build().unwrap();
        assert_eq!(
            count_ilp_helpers(&m.lower_to_ilp_problem().unwrap()),
            (1, 1)
        );
    }

    // 2. Non-convex Abs (NegOnly -> 1 binary helper)
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let x = b
            .declare_base_var("x", VarKind::Int { min: -3, max: 4 })
            .unwrap();
        let ex = b.var_expr(x);
        let ab = b.define_extra("ab", ExtraDef::Abs(ex)).unwrap();
        let oab = b.var_expr(ab);
        b.add_objective(ObjectiveWeight::integer(-1), oab);
        let m = b.build().unwrap();
        assert_eq!(
            count_ilp_helpers(&m.lower_to_ilp_problem().unwrap()),
            (1, 1)
        );
    }

    // 3. Non-convex IntMax (k = 3, NegOnly -> 3 binary helpers)
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let x0 = b
            .declare_base_var("x0", VarKind::Int { min: 0, max: 4 })
            .unwrap();
        let x1 = b
            .declare_base_var("x1", VarKind::Int { min: 0, max: 4 })
            .unwrap();
        let x2 = b
            .declare_base_var("x2", VarKind::Int { min: 0, max: 4 })
            .unwrap();
        let e0 = b.var_expr(x0);
        let e1 = b.var_expr(x1);
        let e2 = b.var_expr(x2);
        let sl = b.lin_expr_slice([e0, e1, e2]);
        let mx = b.define_extra("mx", ExtraDef::IntMax(sl)).unwrap();
        let omx = b.var_expr(mx);
        b.add_objective(ObjectiveWeight::integer(-1), omx);
        let m = b.build().unwrap();
        assert_eq!(
            count_ilp_helpers(&m.lower_to_ilp_problem().unwrap()),
            (3, 3)
        );
    }

    // 4. Non-convex IntMin (k = 3, PosOnly -> 3 binary helpers)
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let x0 = b
            .declare_base_var("x0", VarKind::Int { min: 0, max: 4 })
            .unwrap();
        let x1 = b
            .declare_base_var("x1", VarKind::Int { min: 0, max: 4 })
            .unwrap();
        let x2 = b
            .declare_base_var("x2", VarKind::Int { min: 0, max: 4 })
            .unwrap();
        let e0 = b.var_expr(x0);
        let e1 = b.var_expr(x1);
        let e2 = b.var_expr(x2);
        let sl = b.lin_expr_slice([e0, e1, e2]);
        let mn = b.define_extra("mn", ExtraDef::IntMin(sl)).unwrap();
        let omn = b.var_expr(mn);
        b.add_objective(ObjectiveWeight::integer(1), omn);
        let m = b.build().unwrap();
        assert_eq!(
            count_ilp_helpers(&m.lower_to_ilp_problem().unwrap()),
            (3, 3)
        );
    }

    // 5. IntMax dominance shortcut (0 helpers even with NegOnly!)
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let x0 = b
            .declare_base_var("x0", VarKind::Int { min: 10, max: 15 })
            .unwrap();
        let x1 = b
            .declare_base_var("x1", VarKind::Int { min: 0, max: 5 })
            .unwrap();
        let e0 = b.var_expr(x0);
        let e1 = b.var_expr(x1);
        let sl = b.lin_expr_slice([e0, e1]);
        let mx = b.define_extra("mx", ExtraDef::IntMax(sl)).unwrap();
        let omx = b.var_expr(mx);
        b.add_objective(ObjectiveWeight::integer(-1), omx);
        let m = b.build().unwrap();
        assert_eq!(
            count_ilp_helpers(&m.lower_to_ilp_problem().unwrap()),
            (0, 0)
        );
    }

    // 6. Reify(Eq): interior => 2 binary helpers; boundary => 0 helpers.
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let x = b
            .declare_base_var("x", VarKind::Int { min: 0, max: 4 })
            .unwrap();
        let ex = b.var_expr(x);
        let r_int = b
            .define_extra("r_int", ExtraDef::Reify(LinPred::eq(ex, 2)))
            .unwrap();
        let o = b.var_expr(r_int);
        b.add_objective(ObjectiveWeight::ONE, o);
        let m = b.build().unwrap();
        assert_eq!(
            count_ilp_helpers(&m.lower_to_ilp_problem().unwrap()),
            (2, 2)
        );
    }
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let x = b
            .declare_base_var("x", VarKind::Int { min: 0, max: 4 })
            .unwrap();
        let ex = b.var_expr(x);
        let r_lo = b
            .define_extra("r_lo", ExtraDef::Reify(LinPred::eq(ex, 0)))
            .unwrap();
        let r_hi = b
            .define_extra("r_hi", ExtraDef::Reify(LinPred::eq(ex, 4)))
            .unwrap();
        let o = b.lin_expr([(r_lo.into(), 1), (r_hi.into(), 1)], 0);
        b.add_objective(ObjectiveWeight::ONE, o);
        let m = b.build().unwrap();
        assert_eq!(
            count_ilp_helpers(&m.lower_to_ilp_problem().unwrap()),
            (0, 0)
        );
    }

    // 7. BoolDot: continuous helpers for distinct pairs, 0 helpers for a==b and a==!b.
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let a = b.declare_base_var("a", VarKind::Bool).unwrap();
        let c = b.declare_base_var("c", VarKind::Bool).unwrap();
        let d = b.declare_base_var("d", VarKind::Bool).unwrap();
        let pairs = b.bool_pairs([
            (BoolLit::Pos(a.into()), BoolLit::Pos(a.into())), // a == b -> 0 helpers
            (BoolLit::Pos(c.into()), BoolLit::Neg(c.into())), // a == !b -> skipped
            (BoolLit::Pos(a.into()), BoolLit::Pos(c.into())), // 1 continuous helper
            (BoolLit::Neg(c.into()), BoolLit::Pos(d.into())), // 1 continuous helper
        ]);
        let dot = b.define_extra("dot", ExtraDef::BoolDot(pairs)).unwrap();
        let o = b.var_expr(dot);
        b.add_objective(ObjectiveWeight::ONE, o);
        let m = b.build().unwrap();
        // 2 continuous helpers, 0 binary helpers!
        assert_eq!(
            count_ilp_helpers(&m.lower_to_ilp_problem().unwrap()),
            (2, 0)
        );
    }
}

#[test]
fn non_clone_objective_tag_compiles_for_both_backends() {
    struct OpaqueTag(#[allow(dead_code)] u32);

    let mut b = IrBuilder::<&str, &str, &str, OpaqueTag>::new();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let ex = b.var_expr(x);
    b.add_objective_tagged(ObjectiveWeight::ONE, ex, OpaqueTag(42));
    let model = b.build().unwrap();

    let _pol = model.analyze_polarities();
    let _pb = model.lower_to_ilp_problem().unwrap();
    let _mm = model.lower_to_modeler_model().unwrap();
}

#[test]
fn integer_precision_overflow_checks() {
    const LIMIT: i64 = 1i64 << 53;

    // Exact boundary 2^53 succeeds.
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let x = b
            .declare_base_var(
                "x",
                VarKind::Int {
                    min: -LIMIT,
                    max: LIMIT,
                },
            )
            .unwrap();
        let ex = b.var_expr(x);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(ex, LIMIT)), "ok");
        let m = b.build().unwrap();
        assert!(m.lower_to_ilp_problem().is_ok());
        assert!(m.lower_to_modeler_model().is_ok());
    }

    // Base variable upper bound > 2^53 fails.
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let _x = b
            .declare_base_var(
                "x",
                VarKind::Int {
                    min: 0,
                    max: LIMIT + 1,
                },
            )
            .unwrap();
        let m = b.build().unwrap();
        assert_eq!(
            m.lower_to_ilp_problem().unwrap_err(),
            IlpLoweringError::IntegerPrecisionOverflow {
                value: i128::from(LIMIT) + 1
            }
        );
        assert_eq!(
            m.lower_to_modeler_model().unwrap_err(),
            IlpLoweringError::IntegerPrecisionOverflow {
                value: i128::from(LIMIT) + 1
            }
        );
    }

    // Base variable lower bound < -2^53 fails.
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let _x = b
            .declare_base_var(
                "x",
                VarKind::Int {
                    min: -LIMIT - 1,
                    max: 0,
                },
            )
            .unwrap();
        let m = b.build().unwrap();
        assert_eq!(
            m.lower_to_ilp_problem().unwrap_err(),
            IlpLoweringError::IntegerPrecisionOverflow {
                value: -i128::from(LIMIT) - 1
            }
        );
    }

    // Non-convex Abs big-M = 2*hi > 2^53 fails even though base var fits in ±2^53!
    {
        let half_plus_one = (1i64 << 52) + 1;
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let x = b
            .declare_base_var(
                "x",
                VarKind::Int {
                    min: -half_plus_one,
                    max: half_plus_one,
                },
            )
            .unwrap();
        let ex = b.var_expr(x);
        let ab = b.define_extra("ab", ExtraDef::Abs(ex)).unwrap();
        let oab = b.var_expr(ab);
        b.add_objective(ObjectiveWeight::integer(-1), oab);
        let m = b.build().unwrap();
        assert!(matches!(
            m.lower_to_ilp_problem(),
            Err(IlpLoweringError::IntegerPrecisionOverflow { .. })
        ));
        assert!(matches!(
            m.lower_to_modeler_model(),
            Err(IlpLoweringError::IntegerPrecisionOverflow { .. })
        ));
    }

    // Objective linear coefficient > 2^53 fails.
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let x = b.declare_base_var("x", VarKind::Bool).unwrap();
        let ex = b.lin_expr([(x.into(), LIMIT + 1)], 0);
        b.add_objective(ObjectiveWeight::ONE, ex);
        let m = b.build().unwrap();
        assert_eq!(
            m.lower_to_ilp_problem().unwrap_err(),
            IlpLoweringError::IntegerPrecisionOverflow {
                value: i128::from(LIMIT) + 1
            }
        );
    }
}

// ===========================================================================
// GROUP 3: ColloCbcSolver brute-force equivalence tests
// ===========================================================================

#[test]
fn cbc_equivalence_bool_and_all_arities() {
    let mut b = IrBuilder::<&str, &str, &str>::new();
    let x0 = b.declare_base_var("x0", VarKind::Bool).unwrap();
    let x1 = b.declare_base_var("x1", VarKind::Bool).unwrap();
    let x2 = b.declare_base_var("x2", VarKind::Bool).unwrap();

    let empty = b.bool_lits([]);
    let e0 = b.define_extra("and0", ExtraDef::BoolAnd(empty)).unwrap();

    let single_neg = b.bool_lits([BoolLit::Neg(x0.into())]);
    let e1 = b
        .define_extra("and1", ExtraDef::BoolAnd(single_neg))
        .unwrap();

    let multi = b.bool_lits([
        BoolLit::Pos(x0.into()),
        BoolLit::Neg(x1.into()),
        BoolLit::Pos(x2.into()),
    ]);
    let e3 = b.define_extra("and3", ExtraDef::BoolAnd(multi)).unwrap();

    let contra = b.bool_lits([BoolLit::Pos(x0.into()), BoolLit::Neg(x0.into())]);
    let ec = b
        .define_extra("and_contra", ExtraDef::BoolAnd(contra))
        .unwrap();

    let obj = b.lin_expr(
        [
            (e0.into(), 1),
            (e1.into(), 2),
            (e3.into(), -5),
            (ec.into(), 3),
        ],
        0,
    );
    b.add_objective(ObjectiveWeight::ONE, obj);

    let model = b.build().unwrap();
    assert_ilp_matches_evaluator(&model);
    for name in ["and0", "and1", "and3", "and_contra"] {
        assert_extra_exact_on_all_assignments(&model, model.extra_id(&name).unwrap());
    }
}

#[test]
fn cbc_equivalence_bool_or_all_arities() {
    let mut b = IrBuilder::<&str, &str, &str>::new();
    let x0 = b.declare_base_var("x0", VarKind::Bool).unwrap();
    let x1 = b.declare_base_var("x1", VarKind::Bool).unwrap();
    let x2 = b.declare_base_var("x2", VarKind::Bool).unwrap();

    let empty = b.bool_lits([]);
    let e0 = b.define_extra("or0", ExtraDef::BoolOr(empty)).unwrap();

    let single_neg = b.bool_lits([BoolLit::Neg(x1.into())]);
    let e1 = b.define_extra("or1", ExtraDef::BoolOr(single_neg)).unwrap();

    let multi = b.bool_lits([
        BoolLit::Pos(x0.into()),
        BoolLit::Neg(x1.into()),
        BoolLit::Pos(x2.into()),
    ]);
    let e3 = b.define_extra("or3", ExtraDef::BoolOr(multi)).unwrap();

    let taut = b.bool_lits([BoolLit::Pos(x0.into()), BoolLit::Neg(x0.into())]);
    let et = b.define_extra("or_taut", ExtraDef::BoolOr(taut)).unwrap();

    let obj = b.lin_expr(
        [
            (e0.into(), 1),
            (e1.into(), -2),
            (e3.into(), 5),
            (et.into(), -3),
        ],
        0,
    );
    b.add_objective(ObjectiveWeight::ONE, obj);

    let model = b.build().unwrap();
    assert_ilp_matches_evaluator(&model);
    for name in ["or0", "or1", "or3", "or_taut"] {
        assert_extra_exact_on_all_assignments(&model, model.extra_id(&name).unwrap());
    }
}

#[test]
fn cbc_equivalence_bool_dot_all_cases() {
    let mut b = IrBuilder::<&str, &str, &str>::new();
    let x0 = b.declare_base_var("x0", VarKind::Bool).unwrap();
    let x1 = b.declare_base_var("x1", VarKind::Bool).unwrap();
    let x2 = b.declare_base_var("x2", VarKind::Bool).unwrap();
    let x3 = b.declare_base_var("x3", VarKind::Bool).unwrap();

    let p0 = b.bool_pairs([]);
    let d0 = b.define_extra("dot0", ExtraDef::BoolDot(p0)).unwrap();

    let p1_same = b.bool_pairs([(BoolLit::Neg(x0.into()), BoolLit::Neg(x0.into()))]);
    let d1_same = b
        .define_extra("dot1_same", ExtraDef::BoolDot(p1_same))
        .unwrap();

    let p1_contra = b.bool_pairs([(BoolLit::Pos(x0.into()), BoolLit::Neg(x0.into()))]);
    let d1_contra = b
        .define_extra("dot1_contra", ExtraDef::BoolDot(p1_contra))
        .unwrap();

    let p1_dist = b.bool_pairs([(BoolLit::Pos(x0.into()), BoolLit::Neg(x1.into()))]);
    let d1_dist = b
        .define_extra("dot1_dist", ExtraDef::BoolDot(p1_dist))
        .unwrap();

    let p_multi = b.bool_pairs([
        (BoolLit::Pos(x0.into()), BoolLit::Pos(x1.into())),
        (BoolLit::Neg(x2.into()), BoolLit::Pos(x3.into())),
        (BoolLit::Pos(x1.into()), BoolLit::Neg(x1.into())), // skipped
        (BoolLit::Pos(x3.into()), BoolLit::Pos(x3.into())), // disjunct x3
    ]);
    let d_multi = b
        .define_extra("dot_multi", ExtraDef::BoolDot(p_multi))
        .unwrap();

    let p_all_contra = b.bool_pairs([
        (BoolLit::Pos(x0.into()), BoolLit::Neg(x0.into())),
        (BoolLit::Neg(x1.into()), BoolLit::Pos(x1.into())),
    ]);
    let d_all_contra = b
        .define_extra("dot_all_contra", ExtraDef::BoolDot(p_all_contra))
        .unwrap();

    let obj = b.lin_expr(
        [
            (d0.into(), 1),
            (d1_same.into(), 2),
            (d1_contra.into(), 3),
            (d1_dist.into(), -4),
            (d_multi.into(), 5),
            (d_all_contra.into(), -1),
        ],
        0,
    );
    b.add_objective(ObjectiveWeight::ONE, obj);

    let model = b.build().unwrap();
    assert_ilp_matches_evaluator(&model);
    for name in [
        "dot0",
        "dot1_same",
        "dot1_contra",
        "dot1_dist",
        "dot_multi",
        "dot_all_contra",
    ] {
        assert_extra_exact_on_all_assignments(&model, model.extra_id(&name).unwrap());
    }
}

#[test]
fn cbc_equivalence_reify_all_operators_and_branches() {
    let mut b = IrBuilder::<&str, &str, &str>::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: -2, max: 3 })
        .unwrap();
    let y = b.declare_base_var("y", VarKind::Bool).unwrap();

    let ex = b.var_expr(x);
    let ey = b.var_expr(y);

    // Leq: general, tight [0,1] (lo==rhs && hi==rhs+1), always true, always false
    let r_leq_gen = b
        .define_extra("r_leq_gen", ExtraDef::Reify(LinPred::leq(ex, 0)))
        .unwrap();
    let r_leq_tight = b
        .define_extra("r_leq_tight", ExtraDef::Reify(LinPred::leq(ey, 0)))
        .unwrap();
    let r_leq_taut = b
        .define_extra("r_leq_taut", ExtraDef::Reify(LinPred::leq(ex, 3)))
        .unwrap();
    let r_leq_false = b
        .define_extra("r_leq_false", ExtraDef::Reify(LinPred::leq(ex, -3)))
        .unwrap();

    // Geq: general, tight [0,1] (lo==rhs-1 && hi==rhs), always true, always false
    let r_geq_gen = b
        .define_extra("r_geq_gen", ExtraDef::Reify(LinPred::geq(ex, 1)))
        .unwrap();
    let r_geq_tight = b
        .define_extra("r_geq_tight", ExtraDef::Reify(LinPred::geq(ey, 1)))
        .unwrap();
    let r_geq_taut = b
        .define_extra("r_geq_taut", ExtraDef::Reify(LinPred::geq(ex, -2)))
        .unwrap();
    let r_geq_false = b
        .define_extra("r_geq_false", ExtraDef::Reify(LinPred::geq(ex, 4)))
        .unwrap();

    // Eq: interior, lo==rhs, hi==rhs, out of range, singleton constant
    let r_eq_int = b
        .define_extra("r_eq_int", ExtraDef::Reify(LinPred::eq(ex, 1)))
        .unwrap();
    let r_eq_lo = b
        .define_extra("r_eq_lo", ExtraDef::Reify(LinPred::eq(ex, -2)))
        .unwrap();
    let r_eq_hi = b
        .define_extra("r_eq_hi", ExtraDef::Reify(LinPred::eq(ex, 3)))
        .unwrap();
    let r_eq_oor = b
        .define_extra("r_eq_oor", ExtraDef::Reify(LinPred::eq(ex, 5)))
        .unwrap();
    let r_eq_const = b
        .define_extra(
            "r_eq_const",
            ExtraDef::Reify(LinPred::eq(LinExprRef::constant(7), 7)),
        )
        .unwrap();

    let obj = b.lin_expr(
        [
            (r_leq_gen.into(), 1),
            (r_leq_tight.into(), -2),
            (r_leq_taut.into(), 1),
            (r_leq_false.into(), 1),
            (r_geq_gen.into(), -3),
            (r_geq_tight.into(), 2),
            (r_geq_taut.into(), 1),
            (r_geq_false.into(), 1),
            (r_eq_int.into(), -7),
            (r_eq_lo.into(), 4),
            (r_eq_hi.into(), -5),
            (r_eq_oor.into(), 1),
            (r_eq_const.into(), 1),
        ],
        0,
    );
    b.add_objective(ObjectiveWeight::ONE, obj);

    let model = b.build().unwrap();
    assert_ilp_matches_evaluator(&model);
    for name in [
        "r_leq_gen",
        "r_leq_tight",
        "r_leq_taut",
        "r_leq_false",
        "r_geq_gen",
        "r_geq_tight",
        "r_geq_taut",
        "r_geq_false",
        "r_eq_int",
        "r_eq_lo",
        "r_eq_hi",
        "r_eq_oor",
        "r_eq_const",
    ] {
        assert_extra_exact_on_all_assignments(&model, model.extra_id(&name).unwrap());
    }
}

#[test]
fn cbc_equivalence_maxzero_and_abs_convex_and_non_convex() {
    // Convex MaxZero & Abs (minimized + <= constraint)
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let x = b
            .declare_base_var("x", VarKind::Int { min: -4, max: 4 })
            .unwrap();
        let y = b
            .declare_base_var("y", VarKind::Int { min: -3, max: 5 })
            .unwrap();
        let e1 = b.lin_expr([(x.into(), 2), (y.into(), -1)], -1);
        let mz = b.define_extra("mz", ExtraDef::MaxZero(e1)).unwrap();
        let e2 = b.lin_expr([(x.into(), 1), (y.into(), 1)], -2);
        let ab = b.define_extra("ab", ExtraDef::Abs(e2)).unwrap();

        let c = b.lin_expr([(mz.into(), 1), (ab.into(), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(c, 5)), "cap");

        let obj = b.lin_expr([(mz.into(), 3), (ab.into(), 2), (x.into(), -1)], 0);
        b.add_objective(ObjectiveWeight::ONE, obj);

        let model = b.build().unwrap();
        assert_eq!(
            count_ilp_helpers(&model.lower_to_ilp_problem().unwrap()),
            (0, 0)
        );
        assert_ilp_matches_evaluator(&model);
    }

    // Non-convex MaxZero & Abs (maximized via negative weights + >= constraints + shortcuts)
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let x = b
            .declare_base_var("x", VarKind::Int { min: -4, max: 4 })
            .unwrap();
        let y = b
            .declare_base_var("y", VarKind::Int { min: -3, max: 3 })
            .unwrap();

        let e_mz = b.lin_expr([(x.into(), 1), (y.into(), -1)], 0);
        let mz = b.define_extra("mz", ExtraDef::MaxZero(e_mz)).unwrap();
        let e_ab = b.lin_expr([(x.into(), 1), (y.into(), 1)], -1);
        let ab = b.define_extra("ab", ExtraDef::Abs(e_ab)).unwrap();
        let e_pos = b.lin_expr([(x.into(), 1)], 5); // [1, 9]
        let ab_pos = b.define_extra("ab_pos", ExtraDef::Abs(e_pos)).unwrap();
        let e_neg = b.lin_expr([(x.into(), 1)], -5); // [-9, -1]
        let ab_neg = b.define_extra("ab_neg", ExtraDef::Abs(e_neg)).unwrap();
        let mz_neg = b.define_extra("mz_neg", ExtraDef::MaxZero(e_neg)).unwrap();

        let c1 = b.var_expr(ab);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(c1, 2)), "ab_min");
        let c2 = b.var_expr(mz);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(c2, 1)), "mz_min");

        let obj = b.lin_expr(
            [
                (mz.into(), -2),
                (ab.into(), -3),
                (ab_pos.into(), 1),
                (ab_neg.into(), -1),
                (mz_neg.into(), 5),
            ],
            0,
        );
        b.add_objective(ObjectiveWeight::ONE, obj);

        let model = b.build().unwrap();
        assert_ilp_matches_evaluator(&model);
    }
}

#[test]
fn cbc_equivalence_int_max_and_int_min_convex_and_non_convex() {
    // Convex: equity constraint IntMax - IntMin <= 2, minimizing 3*IntMax - 2*IntMin - x0
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let x0 = b
            .declare_base_var("x0", VarKind::Int { min: -2, max: 3 })
            .unwrap();
        let x1 = b
            .declare_base_var("x1", VarKind::Int { min: -2, max: 3 })
            .unwrap();
        let x2 = b
            .declare_base_var("x2", VarKind::Int { min: -2, max: 3 })
            .unwrap();

        let e0 = b.lin_expr([(x0.into(), 2)], -1);
        let e1 = b.lin_expr([(x1.into(), 1), (x2.into(), -1)], 1);
        let e2 = b.lin_expr([(x2.into(), -1)], 2);
        let sl1 = b.lin_expr_slice([e0, e1, e2]);
        let sl2 = b.lin_expr_slice([e0, e1, e2]);

        let mx = b.define_extra("mx", ExtraDef::IntMax(sl1)).unwrap();
        let mn = b.define_extra("mn", ExtraDef::IntMin(sl2)).unwrap();

        let spread = b.lin_expr([(mx.into(), 1), (mn.into(), -1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(spread, 2)), "equity");

        let obj = b.lin_expr([(mx.into(), 3), (mn.into(), -2), (x0.into(), -1)], 0);
        b.add_objective(ObjectiveWeight::ONE, obj);

        let model = b.build().unwrap();
        assert_eq!(
            count_ilp_helpers(&model.lower_to_ilp_problem().unwrap()),
            (0, 0)
        );
        assert_ilp_matches_evaluator(&model);
    }

    // Non-convex: maximize IntMax and minimize IntMin, plus k=1 and dominance cases.
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let x0 = b
            .declare_base_var("x0", VarKind::Int { min: -2, max: 2 })
            .unwrap();
        let x1 = b
            .declare_base_var("x1", VarKind::Int { min: -2, max: 2 })
            .unwrap();
        let x2 = b
            .declare_base_var("x2", VarKind::Int { min: -2, max: 2 })
            .unwrap();

        let e0 = b.var_expr(x0);
        let e1 = b.lin_expr([(x1.into(), 2)], -1);
        let e2 = b.lin_expr([(x2.into(), -1)], 1);

        let sl_mx = b.lin_expr_slice([e0, e1, e2]);
        let mx = b.define_extra("mx", ExtraDef::IntMax(sl_mx)).unwrap();
        let sl_mn = b.lin_expr_slice([e0, e1, e2]);
        let mn = b.define_extra("mn", ExtraDef::IntMin(sl_mn)).unwrap();

        let sl_one = b.lin_expr_slice([e1]);
        let mx1 = b.define_extra("mx1", ExtraDef::IntMax(sl_one)).unwrap();
        let sl_one2 = b.lin_expr_slice([e2]);
        let mn1 = b.define_extra("mn1", ExtraDef::IntMin(sl_one2)).unwrap();

        // Dominance in IntMin: e_small in [-10, -6], e0 in [-2, 2] -> min is always e_small.
        let e_small = b.lin_expr([(x0.into(), 1)], -8);
        let sl_dom = b.lin_expr_slice([e0, e_small]);
        let mn_dom = b.define_extra("mn_dom", ExtraDef::IntMin(sl_dom)).unwrap();

        let c_mx = b.var_expr(mx);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(c_mx, 1)), "mx_geq");
        let c_mn = b.var_expr(mn);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(c_mn, -1)), "mn_leq");

        let obj = b.lin_expr(
            [
                (mx.into(), -2),
                (mn.into(), 3),
                (mx1.into(), 1),
                (mn1.into(), -1),
                (mn_dom.into(), 1),
            ],
            0,
        );
        b.add_objective(ObjectiveWeight::ONE, obj);

        let model = b.build().unwrap();
        assert_ilp_matches_evaluator(&model);
    }
}

#[test]
fn cbc_equivalence_implies_and_infeasible() {
    // 1. Implies covering Leq, Geq, Eq, Neg cond, cond inside target.expr, tautological.
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let c = b.declare_base_var("c", VarKind::Bool).unwrap();
        let d = b.declare_base_var("d", VarKind::Bool).unwrap();
        let x = b
            .declare_base_var("x", VarKind::Int { min: -2, max: 3 })
            .unwrap();
        let y = b
            .declare_base_var("y", VarKind::Int { min: 0, max: 3 })
            .unwrap();

        // c => (2*c + x <= 2) (cond appears inside target.expr!)
        let t1 = b.lin_expr([(c.into(), 2), (x.into(), 1)], 0);
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(c.into()),
                target: LinPred::leq(t1, 2),
            },
            "imp_self_leq",
        );

        // !d => (x + y - 2*d >= 2) (negated cond appears inside target.expr!)
        let t2 = b.lin_expr([(x.into(), 1), (y.into(), 1), (d.into(), -2)], 0);
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Neg(d.into()),
                target: LinPred::geq(t2, 2),
            },
            "imp_self_geq",
        );

        // c => (y == 2) (Eq with lo < rhs < hi -> 2 halves)
        let t3 = b.var_expr(y);
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(c.into()),
                target: LinPred::eq(t3, 2),
            },
            "imp_eq_mid",
        );

        // d => (y == 0) (Eq with lo == rhs -> 1 half)
        let t4 = b.var_expr(y);
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(d.into()),
                target: LinPred::eq(t4, 0),
            },
            "imp_eq_lo",
        );

        // c => (y <= 10) (tautological -> 0 constraints)
        let t5 = b.var_expr(y);
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(c.into()),
                target: LinPred::leq(t5, 10),
            },
            "imp_taut",
        );

        let obj = b.lin_expr(
            [(c.into(), -5), (d.into(), -3), (x.into(), 2), (y.into(), 1)],
            0,
        );
        b.add_objective(ObjectiveWeight::ONE, obj);

        let model = b.build().unwrap();
        assert_ilp_matches_evaluator(&model);
    }

    // 2. Implies with always-false target forces cond == false (both Pos and Neg cond).
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let c = b.declare_base_var("c", VarKind::Bool).unwrap();
        let d = b.declare_base_var("d", VarKind::Bool).unwrap();
        let x = b
            .declare_base_var("x", VarKind::Int { min: 0, max: 3 })
            .unwrap();

        let ex = b.var_expr(x);
        // c => (x >= 5): impossible, forces c == 0
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(c.into()),
                target: LinPred::geq(ex, 5),
            },
            "imp_false_pos",
        );
        // !d => (x == -1): impossible, forces d == 1
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Neg(d.into()),
                target: LinPred::eq(ex, -1),
            },
            "imp_false_neg",
        );

        let obj = b.lin_expr([(c.into(), -10), (d.into(), 10), (x.into(), -1)], 0);
        b.add_objective(ObjectiveWeight::ONE, obj);

        let model = b.build().unwrap();
        assert_ilp_matches_evaluator(&model);
    }

    // 3. Infeasible constraint.
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let _x = b.declare_base_var("x", VarKind::Bool).unwrap();
        b.add_constraint(ConstraintExpr::Infeasible, "impossible");
        let model = b.build().unwrap();
        assert_ilp_matches_evaluator(&model);
    }
}

#[test]
fn cbc_equivalence_objectives_rational_tiny_negative_and_constant_offset() {
    // Tiny weight 1/1_000_000 (< TOLERANCE = 1e-5) MUST NOT be stripped!
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let x = b.declare_base_var("x", VarKind::Bool).unwrap();
        let y = b
            .declare_base_var("y", VarKind::Int { min: -2, max: 2 })
            .unwrap();

        let ex = b.lin_expr([(x.into(), 1)], 3);
        // Tiny negative weight: optimal x MUST be 1!
        b.add_objective(ObjectiveWeight::new(-1, 1_000_000).unwrap(), ex);

        // Rational weight 1/3 with constant offset +5
        let ey = b.lin_expr([(y.into(), 2)], 5);
        b.add_objective(ObjectiveWeight::new(1, 3).unwrap(), ey);

        // Zero weight (ignored)
        let ez = b.var_expr(x);
        b.add_objective(ObjectiveWeight::ZERO, ez);

        let model = b.build().unwrap();

        // Verify x is present in the lowered objective with coeff -1e-6!
        let pb = model.lower_to_ilp_problem().unwrap();
        let coef_x = pb
            .get_objective()
            .get_function()
            .get(IlpVar::Base("x"))
            .expect("tiny 1e-6 objective coefficient must not be stripped");
        assert!((coef_x - (-1e-6)).abs() < 1e-12);

        assert_ilp_matches_evaluator(&model);
    }

    // Constant-only objective.
    {
        let mut b = IrBuilder::<&str, &str, &str>::new();
        let _x = b.declare_base_var("x", VarKind::Bool).unwrap();
        b.add_objective(ObjectiveWeight::new(7, 2).unwrap(), LinExprRef::constant(4));
        let model = b.build().unwrap();
        assert_ilp_matches_evaluator(&model);
    }
}

#[test]
fn cbc_equivalence_nested_extra_dag() {
    let mut b = IrBuilder::<&str, &str, &str>::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: -2, max: 3 })
        .unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: -2, max: 3 })
        .unwrap();

    // e1 = MaxZero(x - y)
    let diff = b.lin_expr([(x.into(), 1), (y.into(), -1)], 0);
    let e1 = b.define_extra("e1", ExtraDef::MaxZero(diff)).unwrap();

    // e2 = Reify(e1 >= 2) -> forces e1 to Polarity::Both!
    let e1_expr = b.var_expr(e1);
    let e2 = b
        .define_extra("e2", ExtraDef::Reify(LinPred::geq(e1_expr, 2)))
        .unwrap();

    // e3 = Abs(x + y - 1)
    let sum = b.lin_expr([(x.into(), 1), (y.into(), 1)], -1);
    let e3 = b.define_extra("e3", ExtraDef::Abs(sum)).unwrap();

    // e2 => (e3 <= 2)
    let e3_expr = b.var_expr(e3);
    b.add_constraint(
        ConstraintExpr::Implies {
            cond: BoolLit::Pos(e2.into()),
            target: LinPred::leq(e3_expr, 2),
        },
        "if_e2_then_e3_small",
    );

    // Objective: minimize e3 - 3*e2 + 0.5*e1
    let o1 = b.lin_expr([(e3.into(), 1), (e2.into(), -3)], 0);
    b.add_objective(ObjectiveWeight::ONE, o1);
    let o2 = b.var_expr(e1);
    b.add_objective(ObjectiveWeight::new(1, 2).unwrap(), o2);

    let model = b.build().unwrap();
    assert_ilp_matches_evaluator(&model);
}

// ===========================================================================
// GROUP 4: lower_to_modeler_model integration tests
// ===========================================================================

#[test]
fn modeler_solve_and_solve_checker_and_log() {
    let mut b = IrBuilder::<&str, &str, StrDesc>::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: -3, max: 3 })
        .unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: -3, max: 3 })
        .unwrap();

    // Hard constraint: x + y >= 2
    let sum = b.lin_expr([(x.into(), 1), (y.into(), 1)], 0);
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::geq(sum, 2)),
        StrDesc("sum_geq_2"),
    );

    // Soft objective-only extra: minimize Abs(x - y) + (1/1_000_000)*x + 1.5
    let diff = b.lin_expr([(x.into(), 1), (y.into(), -1)], 0);
    let ab = b.define_extra("ab", ExtraDef::Abs(diff)).unwrap();
    let o_ab = b.var_expr(ab);
    b.add_objective(ObjectiveWeight::ONE, o_ab);
    let o_tiny = b.var_expr(x);
    b.add_objective(ObjectiveWeight::new(1, 1_000_000).unwrap(), o_tiny);
    b.add_objective(ObjectiveWeight::new(3, 2).unwrap(), LinExprRef::constant(1));

    let ir = b.build().unwrap();
    let mut logs: Vec<String> = Vec::new();
    let model = ir
        .lower_to_modeler_model_with_log(&mut |msg| logs.push(msg.to_string()))
        .unwrap();
    assert!(
        !logs.is_empty(),
        "expected progress logs from Modeler::build_with_log"
    );

    let solver = ColloCbcSolver::new();

    // 1. solve()
    let feasible = model.solve(&solver).expect("model should be feasible");
    let sol = feasible.into_solution();
    let evaluator = ir.compile_evaluator();
    let mut scratch = evaluator.new_scratch();
    let base_data = sol.get_data();
    let base_vals = vec![
        base_data.get("x").unwrap().round() as i64,
        base_data.get("y").unwrap().round() as i64,
    ];
    assert!(evaluator.is_feasible(&base_vals, &mut scratch).unwrap());
    let eval_obj = evaluator.eval_objective(&base_vals, &mut scratch).unwrap();
    assert!((sol.eval() - eval_obj).abs() < 1e-7);
    // Minimum is x=1, y=1 => Abs(0) + 1e-6 + 1.5 = 1.500001
    assert_eq!(base_vals, vec![1, 1]);

    // 2. solve_checker()
    let checker_sol = model
        .solve_checker(&solver)
        .expect("checker problem should be feasible")
        .into_solution();
    let c_data = checker_sol.get_data();
    let c_vals = vec![
        c_data.get("x").unwrap().round() as i64,
        c_data.get("y").unwrap().round() as i64,
    ];
    assert!(evaluator.is_feasible(&c_vals, &mut scratch).unwrap());
    assert!(
        !model
            .checker_problem()
            .get_variables()
            .contains_key(&InternalVar::Extra("ab"))
    );
}

#[test]
fn modeler_checker_solution_from_data_sound_on_hard_convex_extras_with_zero_objective() {
    // Crucially tests that hard IntMax - IntMin <= tol, Abs <= k, MaxZero <= k
    // with ZERO objective reconstruct exact extra values under checker_solution_from_data
    // (no false violations on feasible configs, and exact blame on infeasible configs!).
    let mut b = IrBuilder::<&str, &str, StrDesc>::new();
    let x0 = b
        .declare_base_var("x0", VarKind::Int { min: -2, max: 3 })
        .unwrap();
    let x1 = b
        .declare_base_var("x1", VarKind::Int { min: -2, max: 3 })
        .unwrap();

    let e0 = b.var_expr(x0);
    let e1 = b.var_expr(x1);
    let sl_mx = b.lin_expr_slice([e0, e1]);
    let sl_mn = b.lin_expr_slice([e0, e1]);

    let z_max = b.define_extra("z_max", ExtraDef::IntMax(sl_mx)).unwrap();
    let z_min = b.define_extra("z_min", ExtraDef::IntMin(sl_mn)).unwrap();
    let diff_expr = b.lin_expr([(x0.into(), 1), (x1.into(), -1)], 0);
    let z_abs = b.define_extra("z_abs", ExtraDef::Abs(diff_expr)).unwrap();
    let sum_expr = b.lin_expr([(x0.into(), 1), (x1.into(), 1)], -1);
    let z_mz = b.define_extra("z_mz", ExtraDef::MaxZero(sum_expr)).unwrap();

    // Hard equity: z_max - z_min <= 2
    let spread = b.lin_expr([(z_max.into(), 1), (z_min.into(), -1)], 0);
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::leq(spread, 2)),
        StrDesc("equity"),
    );

    // Hard Abs: z_abs <= 1
    let abs_e = b.var_expr(z_abs);
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::leq(abs_e, 1)),
        StrDesc("abs_cap"),
    );

    // Hard MaxZero: z_mz <= 2
    let mz_e = b.var_expr(z_mz);
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::leq(mz_e, 2)),
        StrDesc("mz_cap"),
    );

    // ZERO objective!
    let ir = b.build().unwrap();
    let evaluator = ir.compile_evaluator();
    let mut scratch = evaluator.new_scratch();
    let model = ir.lower_to_modeler_model().unwrap();
    let solver = ColloCbcSolver::new();

    for assignment in enumerate_assignments(&ir) {
        let data = ConfigData::from([("x0", assignment[0] as f64), ("x1", assignment[1] as f64)]);
        let sol = model
            .checker_solution_from_data(&data, &solver)
            .expect("checker reconstruction must succeed");

        let eval_feasible = evaluator.is_feasible(&assignment, &mut scratch).unwrap();
        assert_eq!(
            sol.is_feasible(),
            eval_feasible,
            "feasibility mismatch on {assignment:?}"
        );

        let eval_blame: HashSet<StrDesc> = evaluator
            .minimal_blame(&assignment, &mut scratch)
            .unwrap()
            .into_vec()
            .into_iter()
            .cloned()
            .collect();
        let mod_blame: HashSet<StrDesc> = sol
            .minimal_blame()
            .into_vec()
            .into_iter()
            .cloned()
            .collect();
        assert_eq!(mod_blame, eval_blame, "blame mismatch on {assignment:?}");
    }
}

#[test]
fn modeler_solution_from_data_with_objective_only_posonly_extras() {
    let mut b = IrBuilder::<&str, &str, StrDesc>::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: -3, max: 3 })
        .unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: -3, max: 3 })
        .unwrap();

    // Constraint extra: Reify(x >= 0)
    let ex = b.var_expr(x);
    let r = b
        .define_extra("r", ExtraDef::Reify(LinPred::geq(ex, 0)))
        .unwrap();
    let ey = b.var_expr(y);
    b.add_constraint(
        ConstraintExpr::Implies {
            cond: BoolLit::Pos(r.into()),
            target: LinPred::geq(ey, 0),
        },
        StrDesc("x_nonneg_implies_y_nonneg"),
    );

    // Objective-only PosOnly extras (0 binary helpers!)
    let e_mz = b.lin_expr([(x.into(), 1), (y.into(), -1)], 0);
    let mz = b.define_extra("mz", ExtraDef::MaxZero(e_mz)).unwrap();
    let e_ab = b.lin_expr([(x.into(), 1), (y.into(), 1)], -1);
    let ab = b.define_extra("ab", ExtraDef::Abs(e_ab)).unwrap();

    let o1 = b.var_expr(mz);
    b.add_objective(ObjectiveWeight::new(3, 2).unwrap(), o1);
    let o2 = b.var_expr(ab);
    b.add_objective(ObjectiveWeight::integer(2), o2);

    let ir = b.build().unwrap();
    let evaluator = ir.compile_evaluator();
    let mut scratch = evaluator.new_scratch();
    let model = ir.lower_to_modeler_model().unwrap();
    let solver = ColloCbcSolver::new();

    // Verify objective-only extras produced 0 helpers!
    assert_eq!(count_modeler_helpers(model.problem()), (0, 0));

    for assignment in enumerate_assignments(&ir) {
        let data = ConfigData::from([("x", assignment[0] as f64), ("y", assignment[1] as f64)]);
        let sol = model
            .solution_from_data(&data, &solver)
            .expect("full reconstruction must succeed");

        let eval_feasible = evaluator.is_feasible(&assignment, &mut scratch).unwrap();
        let eval_obj = evaluator.eval_objective(&assignment, &mut scratch).unwrap();

        assert_eq!(sol.is_feasible(), eval_feasible);
        assert!(
            (sol.eval() - eval_obj).abs() < 1e-6,
            "solution_from_data eval mismatch on {assignment:?}: got {}, expected {eval_obj}",
            sol.eval()
        );
    }
}

#[test]
fn modeler_dependency_graph_and_filter() {
    let mut b = IrBuilder::<&str, &str, StrDesc>::new();
    let a = b.declare_base_var("a", VarKind::Bool).unwrap();
    let b_var = b.declare_base_var("b", VarKind::Bool).unwrap();
    let c = b
        .declare_base_var("c", VarKind::Int { min: -2, max: 3 })
        .unwrap();

    // Component 1: base {a, b}, extra e_ab = BoolAnd([a, b]), constraint e_ab == 1
    let lits_ab = b.bool_lits([BoolLit::Pos(a.into()), BoolLit::Pos(b_var.into())]);
    let e_ab = b.define_extra("e_ab", ExtraDef::BoolAnd(lits_ab)).unwrap();
    let c_ab = b.var_expr(e_ab);
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::eq(c_ab, 1)),
        StrDesc("ab_true"),
    );

    // Component 2: base {c}, extra e_c = Abs(c), objective minimize(e_c)
    let ec_expr = b.var_expr(c);
    let e_c = b.define_extra("e_c", ExtraDef::Abs(ec_expr)).unwrap();
    let o_c = b.var_expr(e_c);
    b.add_objective(ObjectiveWeight::ONE, o_c);

    let ir = b.build().unwrap();
    let model = ir.lower_to_modeler_model().unwrap();

    let graph = model.dependency_graph();
    assert_eq!(graph.base_footprint(&"e_ab"), &HashSet::from(["a", "b"]));
    assert_eq!(graph.base_footprint(&"e_c"), &HashSet::from(["c"]));

    // Filter to keep only Component 1 ({a, b}).
    let blessed = HashSet::from(["a", "b"]);
    let filtered = model
        .filter(
            |constraint, _desc| graph.constraint_footprint(constraint).is_subset(&blessed),
            |base| blessed.contains(base),
            |extra| graph.base_footprint(extra).is_subset(&blessed),
            |var| graph.var_footprint(var).is_subset(&blessed),
        )
        .expect("footprint-consistent filter must succeed");

    assert!(
        filtered
            .get_variables()
            .contains_key(&InternalVar::Base("a"))
    );
    assert!(
        filtered
            .get_variables()
            .contains_key(&InternalVar::Base("b"))
    );
    assert!(
        filtered
            .get_variables()
            .contains_key(&InternalVar::Extra("e_ab"))
    );
    assert!(
        !filtered
            .get_variables()
            .contains_key(&InternalVar::Base("c"))
    );
    assert!(
        !filtered
            .get_variables()
            .contains_key(&InternalVar::Extra("e_c"))
    );

    let solver = ColloCbcSolver::new();
    let sol = solver
        .build_model(&filtered)
        .solve()
        .expect("filtered problem should be feasible");
    assert!((sol.get(InternalVar::Base("a")).unwrap() - 1.0).abs() < 1e-5);
    assert!((sol.get(InternalVar::Base("b")).unwrap() - 1.0).abs() < 1e-5);
    assert!((sol.get(InternalVar::Extra("e_ab")).unwrap() - 1.0).abs() < 1e-5);
}

#[test]
fn empty_model_and_infeasible_modeler_and_cancelling_objectives() {
    let solver = ColloCbcSolver::new();

    // 1. Empty model in both backends.
    {
        let ir = IrBuilder::<&str, &str, StrDesc>::new().build().unwrap();
        let pb = ir.lower_to_ilp_problem().unwrap();
        assert!(pb.get_variables().is_empty());
        assert!(pb.get_constraints().is_empty());

        let mm = ir.lower_to_modeler_model().unwrap();
        assert!(mm.problem().get_variables().is_empty());
        assert!(mm.problem().get_constraints().is_empty());
    }

    // 2. Modeler handles Infeasible constraint cleanly in solve, solve_checker, and checker_solution_from_data.
    {
        let mut b = IrBuilder::<&str, &str, StrDesc>::new();
        let _x = b.declare_base_var("x", VarKind::Bool).unwrap();
        b.add_constraint(ConstraintExpr::Infeasible, StrDesc("always_infeasible"));
        let ir = b.build().unwrap();
        let mm = ir.lower_to_modeler_model().unwrap();

        assert!(mm.solve(&solver).is_none());
        assert!(mm.solve_checker(&solver).is_none());

        let data = ConfigData::from([("x", 0.0)]);
        let sol = mm.checker_solution_from_data(&data, &solver).unwrap();
        assert!(!sol.is_feasible());
        let blame: HashSet<StrDesc> = sol
            .minimal_blame()
            .into_vec()
            .into_iter()
            .cloned()
            .collect();
        assert_eq!(blame, HashSet::from([StrDesc("always_infeasible")]));
    }

    // 3. Cancelling objective terms strip exact 0.0 and Unused extras are omitted cleanly.
    {
        let mut b = IrBuilder::<&str, &str, StrDesc>::new();
        let x = b
            .declare_base_var("x", VarKind::Int { min: -3, max: 3 })
            .unwrap();
        let ex = b.var_expr(x);
        let mz = b.define_extra("mz", ExtraDef::MaxZero(ex)).unwrap();
        let omz = b.var_expr(mz);
        b.add_objective(ObjectiveWeight::ONE, omz);

        // Unused forced extra referencing mz must not pollute mz's PosOnly polarity.
        let r = b
            .define_extra("unused_r", ExtraDef::Reify(LinPred::geq(omz, 1)))
            .unwrap();
        b.force_extra(r);

        // Cancelling terms on x: +2*x and -2*x.
        b.add_objective(ObjectiveWeight::integer(2), ex);
        b.add_objective(ObjectiveWeight::integer(-2), ex);

        let ir = b.build().unwrap();
        let pb = ir.lower_to_ilp_problem().unwrap();
        assert!(!pb.get_variables().contains_key(&IlpVar::Extra("unused_r")));
        assert_eq!(count_ilp_helpers(&pb), (0, 0));
        assert_eq!(
            pb.get_objective().get_function().get(IlpVar::Base("x")),
            None
        );

        let mm = ir.lower_to_modeler_model().unwrap();
        assert!(
            !mm.problem()
                .get_variables()
                .contains_key(&InternalVar::Extra("unused_r"))
        );
        assert_eq!(count_modeler_helpers(mm.problem()), (0, 0));
        assert_ilp_matches_evaluator(&ir);
    }
}

#[test]
fn implies_eq_upper_bound_and_singleton_and_specialize_pipeline() {
    let mut b = IrBuilder::<&str, &str, StrDesc>::new();
    let c = b.declare_base_var("c", VarKind::Bool).unwrap();
    let g0 = b.declare_base_var("g0", VarKind::Bool).unwrap();
    let g1 = b.declare_base_var("g1", VarKind::Bool).unwrap();
    let s0 = b.declare_base_var("s0", VarKind::Bool).unwrap();
    let s1 = b.declare_base_var("s1", VarKind::Bool).unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: 0, max: 3 })
        .unwrap();

    // BoolDot: (s0 & g0) | (s1 & g1)
    let pairs = b.bool_pairs([
        (BoolLit::Pos(s0.into()), BoolLit::Pos(g0.into())),
        (BoolLit::Pos(s1.into()), BoolLit::Pos(g1.into())),
    ]);
    let present = b.define_extra("present", ExtraDef::BoolDot(pairs)).unwrap();

    // c => (y == 3) (upper boundary hi == rhs -> 1 constraint)
    let ey = b.var_expr(y);
    b.add_constraint(
        ConstraintExpr::Implies {
            cond: BoolLit::Pos(c.into()),
            target: LinPred::eq(ey, 3),
        },
        StrDesc("c_imp_y_eq_3"),
    );

    // present => (0 == 0) (singleton lo == hi == rhs -> 0 constraints)
    b.add_constraint(
        ConstraintExpr::Implies {
            cond: BoolLit::Pos(present.into()),
            target: LinPred::eq(LinExprRef::constant(0), 0),
        },
        StrDesc("taut_eq"),
    );

    // present => (y <= 1)
    b.add_constraint(
        ConstraintExpr::Implies {
            cond: BoolLit::Pos(present.into()),
            target: LinPred::leq(ey, 1),
        },
        StrDesc("present_imp_y_leq_1"),
    );

    let obj = b.lin_expr([(c.into(), -4), (present.into(), -3), (y.into(), 1)], 0);
    b.add_objective(ObjectiveWeight::ONE, obj);

    let ir = b.build().unwrap();
    assert_ilp_matches_evaluator(&ir);

    // Specialize s0=1, s1=0 (simulating fixed group list) -> BoolDot simplifies to g0 with 0 helpers!
    let spec = ir.specialize(&[(s0, 1), (s1, 0)]).unwrap();
    let pb = spec.lower_to_ilp_problem().unwrap();
    assert_eq!(count_ilp_helpers(&pb), (0, 0));
    assert_ilp_matches_evaluator(&spec);

    let mm = spec.lower_to_modeler_model().unwrap();
    assert_eq!(count_modeler_helpers(mm.problem()), (0, 0));
    let solver = ColloCbcSolver::new();
    assert!(mm.solve(&solver).is_some());
}
