use std::collections::{HashMap, HashSet};

use crate::arena::IrArena;
use crate::*;

// ---------------------------------------------------------------------------
// Helpers & custom types for ViolationImplication tests
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum TestDesc {
    /// Categorized by `group`; smaller `[lo, hi]` implies larger `[lo, hi]`.
    Interval { group: u32, lo: i32, hi: i32 },
    /// Uncategorized constraint description.
    Uncat(&'static str),
}

impl ViolationImplication for TestDesc {
    type CategoryKey = u32;

    fn violation_category(&self) -> Option<Self::CategoryKey> {
        match self {
            TestDesc::Interval { group, .. } => Some(*group),
            TestDesc::Uncat(_) => None,
        }
    }

    fn violation_implies(&self, other: &Self) -> bool {
        match (self, other) {
            (
                TestDesc::Interval {
                    group: g1,
                    lo: lo1,
                    hi: hi1,
                },
                TestDesc::Interval {
                    group: g2,
                    lo: lo2,
                    hi: hi2,
                },
            ) => g1 == g2 && lo1 >= lo2 && hi1 <= hi2,
            _ => self == other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ObjTag {
    Alpha,
    Beta,
    ZeroTag,
}

fn assert_pos_zero(v: f64) {
    assert_eq!(v.to_bits(), 0.0f64.to_bits(), "expected +0.0, got {v:?}");
}

// ---------------------------------------------------------------------------
// 1. Compile-time Send + Sync assertions
// ---------------------------------------------------------------------------

#[test]
fn send_and_sync_assertions() {
    fn assert_send_sync<T: Send + Sync>() {}

    assert_send_sync::<EvalScratch>();
    assert_send_sync::<CompiledEvaluator<u32, u32>>();
    assert_send_sync::<CompiledEvaluator<String, TestDesc, ObjTag>>();
}

// ---------------------------------------------------------------------------
// 2. Empty model
// ---------------------------------------------------------------------------

#[test]
fn empty_model_metadata_and_eval() {
    let builder: IrBuilder<&str, &str, TestDesc, ObjTag> = IrBuilder::new();
    let model = builder.build().unwrap();
    let eval = model.compile_evaluator();

    assert_eq!(eval.num_base_vars(), 0);
    assert!(eval.base_vars().is_empty());
    assert_eq!(eval.base_var_id(&"missing"), None);
    assert_eq!(eval.num_extras(), 0);
    assert_eq!(eval.num_constraints(), 0);
    assert!(eval.constraints().is_empty());
    assert_eq!(eval.num_objectives(), 0);
    assert!(eval.objectives().is_empty());

    let mut scratch = eval.new_scratch();
    assert!(scratch.extra_values().is_empty());
    assert_eq!(scratch.extra_value(ExtraId::new(0)), None);

    assert_eq!(eval.eval_extras(&[], &mut scratch).unwrap(), &[] as &[i64]);
    assert_eq!(eval.reconstruct_extras(&[]).unwrap(), Vec::<i64>::new());
    assert_eq!(eval.check(&[], &mut scratch).unwrap(), Vec::new());
    assert_eq!(
        eval.check_subset(&[], &[], &mut scratch).unwrap(),
        Vec::new()
    );
    assert!(eval.is_feasible(&[], &mut scratch).unwrap());
    assert!(eval.minimal_blame(&[], &mut scratch).unwrap().is_empty());
    assert!(
        eval.minimal_blame_subset(&[], &[], &mut scratch)
            .unwrap()
            .is_empty()
    );

    let obj = eval.eval_objective(&[], &mut scratch).unwrap();
    assert_pos_zero(obj);
    assert!(
        eval.eval_objective_by_tag(&[], &mut scratch)
            .unwrap()
            .is_empty()
    );

    // Validation still fires on an empty model.
    assert_eq!(
        eval.eval_extras(&[0], &mut scratch),
        Err(EvalError::WrongBaseVarCount {
            expected: 0,
            got: 1,
        })
    );
    assert_eq!(
        eval.check_subset(&[], &[ConstraintId::new(0)], &mut scratch),
        Err(EvalError::InvalidConstraintId(ConstraintId::new(0)))
    );
}

// ---------------------------------------------------------------------------
// 3. Constructors, metadata parity, non-Clone C/O with from_owned_model
// ---------------------------------------------------------------------------

#[test]
fn constructors_and_metadata_parity() {
    let mut b: IrBuilder<&str, &str, &str, ObjTag> = IrBuilder::new();
    let x = b.declare_base_var("x", VarKind::Bool).unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: -3, max: 7 })
        .unwrap();
    let ey = b.var_expr(y);
    let e_abs = b.define_extra("abs_y", ExtraDef::Abs(ey)).unwrap();
    let c0_expr = b.lin_expr([(x.into(), 1), (e_abs.into(), 1)], 0);
    let c0 = b.add_linear_constraint(LinPred::leq(c0_expr, 5), "c0");
    let c1_expr = b.var_expr(y);
    let c1 = b.add_linear_constraint(LinPred::geq(c1_expr, -2), "c1");
    let obj_expr = b.var_expr(e_abs);
    b.add_objective_tagged(ObjectiveWeight::new(3, 2).unwrap(), obj_expr, ObjTag::Alpha);

    let model = b.build().unwrap();
    let ev_from_ref = CompiledEvaluator::from_model(&model);
    let ev_compile = model.compile_evaluator();
    let ev_owned = CompiledEvaluator::from_owned_model(model.clone());
    let ev_into = model.clone().into_evaluator();

    assert_eq!(ev_from_ref, ev_compile);
    assert_eq!(ev_from_ref, ev_owned);
    assert_eq!(ev_from_ref, ev_into);

    assert_eq!(ev_from_ref.num_base_vars(), model.num_base_vars());
    assert_eq!(ev_from_ref.base_vars(), model.base_vars());
    assert_eq!(ev_from_ref.base_var_name(x), model.base_var_name(x));
    assert_eq!(ev_from_ref.base_var_name(y), model.base_var_name(y));
    assert_eq!(ev_from_ref.base_var_kind(x), VarKind::Bool);
    assert_eq!(
        ev_from_ref.base_var_kind(y),
        VarKind::Int { min: -3, max: 7 }
    );
    assert_eq!(ev_from_ref.base_var_bounds(x), Bounds::BOOL);
    assert_eq!(ev_from_ref.base_var_bounds(y), Bounds { min: -3, max: 7 });
    assert_eq!(ev_from_ref.base_var_id(&"x"), Some(x));
    assert_eq!(ev_from_ref.base_var_id(&"y"), Some(y));
    assert_eq!(ev_from_ref.base_var_id(&"z"), None);

    assert_eq!(ev_from_ref.num_extras(), model.num_extras());
    assert_eq!(ev_from_ref.num_constraints(), model.num_constraints());
    assert_eq!(ev_from_ref.constraints(), model.constraints());
    assert_eq!(ev_from_ref.constraint_desc(c0), &"c0");
    assert_eq!(ev_from_ref.constraint_desc(c1), &"c1");
    assert_eq!(ev_from_ref.num_objectives(), model.num_objectives());
    assert_eq!(ev_from_ref.objectives(), model.objectives());
}

#[test]
fn from_owned_model_accepts_non_clone_c_and_o() {
    #[derive(Debug, PartialEq, Eq)]
    struct NonCloneDesc(u32);

    #[derive(Debug, PartialEq, Eq)]
    struct NonCloneTag(&'static str);

    let mut arena = IrArena::default();
    let v0 = BaseVarId::new(0);
    let expr = LinExprRef {
        terms: arena.push_lin_terms([(NodeId::Base(v0), 2)]),
        constant: 1,
    };
    let mut base_var_index = HashMap::new();
    base_var_index.insert("v0", v0);

    let model: IrModel<&str, &str, NonCloneDesc, NonCloneTag> = IrModel {
        base_vars: vec![("v0", VarKind::Int { min: 0, max: 10 })],
        base_var_index,
        extra_names: Vec::new(),
        extra_index: HashMap::new(),
        extra_defs: Vec::new(),
        extra_bounds: Vec::new(),
        constraints: vec![(
            ConstraintExpr::Linear(LinPred::leq(expr, 5)),
            NonCloneDesc(42),
        )],
        objectives: vec![ObjectiveTerm {
            weight: ObjectiveWeight::integer(3),
            expr,
            tag: NonCloneTag("cost"),
        }],
        arena,
    };

    let eval = model.into_evaluator();
    assert_eq!(
        eval.constraint_desc(ConstraintId::new(0)),
        &NonCloneDesc(42)
    );
    assert_eq!(eval.objectives()[0].tag, NonCloneTag("cost"));

    let mut scratch = eval.new_scratch();
    assert!(eval.is_feasible(&[2], &mut scratch).unwrap());
    assert_eq!(
        eval.check(&[3], &mut scratch).unwrap(),
        vec![ConstraintId::new(0)]
    );
    assert_eq!(eval.eval_objective(&[2], &mut scratch).unwrap(), 15.0);
}

// ---------------------------------------------------------------------------
// 4. All 8 ExtraDefs + edge cases + multi-layer DAG
// ---------------------------------------------------------------------------

#[test]
fn extra_bool_and_or_dot_including_empty_slices() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let a = b.declare_base_var("a", VarKind::Bool).unwrap();
    let c = b.declare_base_var("c", VarKind::Bool).unwrap();
    let d = b.declare_base_var("d", VarKind::Bool).unwrap();

    let and_empty = b.extra_bool_and([]);
    let e_and_empty = b.define_extra("and_empty", and_empty).unwrap();
    let or_empty = b.extra_bool_or([]);
    let e_or_empty = b.define_extra("or_empty", or_empty).unwrap();
    let dot_empty = b.extra_bool_dot([]);
    let e_dot_empty = b.define_extra("dot_empty", dot_empty).unwrap();

    let and_mix = b.extra_bool_and([
        BoolLit::Pos(a.into()),
        BoolLit::Neg(c.into()),
        BoolLit::Pos(d.into()),
    ]);
    let e_and_mix = b.define_extra("and_mix", and_mix).unwrap();

    let or_mix = b.extra_bool_or([BoolLit::Pos(a.into()), BoolLit::Neg(c.into())]);
    let e_or_mix = b.define_extra("or_mix", or_mix).unwrap();

    let dot_mix = b.extra_bool_dot([
        (BoolLit::Pos(a.into()), BoolLit::Pos(c.into())),
        (BoolLit::Neg(a.into()), BoolLit::Pos(d.into())),
    ]);
    let e_dot_mix = b.define_extra("dot_mix", dot_mix).unwrap();

    for e in [
        e_and_empty,
        e_or_empty,
        e_dot_empty,
        e_and_mix,
        e_or_mix,
        e_dot_mix,
    ] {
        b.force_extra(e);
    }

    let model = b.build().unwrap();
    let id_and_empty = model.extra_id(&"and_empty").unwrap();
    let id_or_empty = model.extra_id(&"or_empty").unwrap();
    let id_dot_empty = model.extra_id(&"dot_empty").unwrap();
    let id_and_mix = model.extra_id(&"and_mix").unwrap();
    let id_or_mix = model.extra_id(&"or_mix").unwrap();
    let id_dot_mix = model.extra_id(&"dot_mix").unwrap();

    let eval = model.compile_evaluator();
    let mut scratch = eval.new_scratch();

    for av in 0..=1 {
        for cv in 0..=1 {
            for dv in 0..=1 {
                let vals = eval.eval_extras(&[av, cv, dv], &mut scratch).unwrap();
                assert_eq!(vals[id_and_empty.index()], 1);
                assert_eq!(vals[id_or_empty.index()], 0);
                assert_eq!(vals[id_dot_empty.index()], 0);

                let expected_and = i64::from((av != 0) && (cv == 0) && (dv != 0));
                let expected_or = i64::from((av != 0) || (cv == 0));
                let expected_dot = i64::from(((av != 0) && (cv != 0)) || ((av == 0) && (dv != 0)));

                assert_eq!(vals[id_and_mix.index()], expected_and);
                assert_eq!(vals[id_or_mix.index()], expected_or);
                assert_eq!(vals[id_dot_mix.index()], expected_dot);
            }
        }
    }
}

#[test]
fn extra_reify_all_cmp_ops() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: -5, max: 5 })
        .unwrap();
    let expr = b.lin_expr([(x.into(), 2)], -3); // 2*x - 3

    let r_leq = b
        .define_extra("leq", ExtraDef::Reify(LinPred::leq(expr, 1)))
        .unwrap();
    let r_geq = b
        .define_extra("geq", ExtraDef::Reify(LinPred::geq(expr, 1)))
        .unwrap();
    let r_eq = b
        .define_extra("eq", ExtraDef::Reify(LinPred::eq(expr, 1)))
        .unwrap();
    b.force_extra(r_leq);
    b.force_extra(r_geq);
    b.force_extra(r_eq);

    let model = b.build().unwrap();
    let id_leq = model.extra_id(&"leq").unwrap();
    let id_geq = model.extra_id(&"geq").unwrap();
    let id_eq = model.extra_id(&"eq").unwrap();
    let eval = model.compile_evaluator();

    for xv in -5..=5 {
        let vals = eval.reconstruct_extras(&[xv]).unwrap();
        let lhs = 2 * xv - 3;
        assert_eq!(vals[id_leq.index()], i64::from(lhs <= 1));
        assert_eq!(vals[id_geq.index()], i64::from(lhs >= 1));
        assert_eq!(vals[id_eq.index()], i64::from(lhs == 1));
    }
}

#[test]
fn extra_int_min_max_maxzero_abs_and_i64_min_boundary() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: -20, max: 20 })
        .unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: -20, max: 20 })
        .unwrap();
    let extreme = b
        .declare_base_var(
            "extreme",
            VarKind::Int {
                min: i64::MIN,
                max: i64::MIN + 5,
            },
        )
        .unwrap();
    let neg_max = b
        .declare_base_var(
            "neg_max",
            VarKind::Int {
                min: -i64::MAX,
                max: i64::MAX,
            },
        )
        .unwrap();

    let e1 = b.lin_expr([(x.into(), 1)], -10); // negative even when x = 0
    let e2 = b.lin_expr([(y.into(), 1)], -5);
    let e3 = LinExprRef::constant(-15);
    let def_min = b.extra_int_min([e1, e2, e3]);
    let def_max = b.extra_int_max([e1, e2, e3]);
    let ex_min = b.define_extra("min_neg", def_min).unwrap();
    let ex_max = b.define_extra("max_neg", def_max).unwrap();

    let ex_expr = b.var_expr(extreme);
    let def_ext_min = b.extra_int_min([ex_expr, LinExprRef::constant(i64::MIN + 2)]);
    let def_ext_max = b.extra_int_max([ex_expr]);
    let ex_ext_min = b.define_extra("ext_min", def_ext_min).unwrap();
    let ex_ext_max = b.define_extra("ext_max", def_ext_max).unwrap();
    let ex_ext_mz = b
        .define_extra("ext_mz", ExtraDef::MaxZero(ex_expr))
        .unwrap();

    let x_expr = b.var_expr(x);
    let ex_mz = b.define_extra("mz_x", ExtraDef::MaxZero(x_expr)).unwrap();
    let ex_abs = b.define_extra("abs_x", ExtraDef::Abs(x_expr)).unwrap();

    let nm_expr = b.var_expr(neg_max);
    let ex_abs_nm = b.define_extra("abs_nm", ExtraDef::Abs(nm_expr)).unwrap();

    for e in [
        ex_min, ex_max, ex_ext_min, ex_ext_max, ex_ext_mz, ex_mz, ex_abs, ex_abs_nm,
    ] {
        b.force_extra(e);
    }

    let model = b.build().unwrap();
    let id_min = model.extra_id(&"min_neg").unwrap();
    let id_max = model.extra_id(&"max_neg").unwrap();
    let id_ext_min = model.extra_id(&"ext_min").unwrap();
    let id_ext_max = model.extra_id(&"ext_max").unwrap();
    let id_ext_mz = model.extra_id(&"ext_mz").unwrap();
    let id_mz = model.extra_id(&"mz_x").unwrap();
    let id_abs = model.extra_id(&"abs_x").unwrap();
    let id_abs_nm = model.extra_id(&"abs_nm").unwrap();

    let eval = model.compile_evaluator();
    let mut scratch = eval.new_scratch();

    let cases = [
        (-7, -2, i64::MIN, -i64::MAX),
        (0, -10, i64::MIN + 3, 0),
        (12, 3, i64::MIN + 5, i64::MAX),
    ];

    for (xv, yv, extv, nmv) in cases {
        let vals = eval
            .eval_extras(&[xv, yv, extv, nmv], &mut scratch)
            .unwrap();
        let v1 = xv - 10;
        let v2 = yv - 5;
        let v3 = -15;
        assert_eq!(vals[id_min.index()], v1.min(v2).min(v3));
        assert_eq!(vals[id_max.index()], v1.max(v2).max(v3));
        assert_eq!(vals[id_ext_min.index()], extv.min(i64::MIN + 2));
        assert_eq!(vals[id_ext_max.index()], extv);
        assert_eq!(vals[id_ext_mz.index()], 0);
        assert_eq!(vals[id_mz.index()], xv.max(0));
        assert_eq!(vals[id_abs.index()], xv.abs());
        assert_eq!(vals[id_abs_nm.index()], nmv.abs());
    }
}

#[test]
fn multi_layer_dag_evaluation() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: -4, max: 4 })
        .unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: -4, max: 4 })
        .unwrap();
    let flag = b.declare_base_var("flag", VarKind::Bool).unwrap();

    // Layer 1: diff = |x - y|, excess = max(0, x + y - 2)
    let diff_expr = b.lin_expr([(x.into(), 1), (y.into(), -1)], 0);
    let e_diff = b.define_extra("diff", ExtraDef::Abs(diff_expr)).unwrap();
    let sum_expr = b.lin_expr([(x.into(), 1), (y.into(), 1)], -2);
    let e_excess = b
        .define_extra("excess", ExtraDef::MaxZero(sum_expr))
        .unwrap();

    // Layer 2: worst = max(diff, excess)
    let d_ref = b.var_expr(e_diff);
    let ex_ref = b.var_expr(e_excess);
    let def_worst = b.extra_int_max([d_ref, ex_ref]);
    let e_worst = b.define_extra("worst", def_worst).unwrap();

    // Layer 3: is_bad <=> worst >= 3
    let w_ref = b.var_expr(e_worst);
    let e_bad = b
        .define_extra("is_bad", ExtraDef::Reify(LinPred::geq(w_ref, 3)))
        .unwrap();

    // Layer 4: trigger <=> flag AND is_bad
    let def_trigger = b.extra_bool_and([BoolLit::Pos(flag.into()), BoolLit::Pos(e_bad.into())]);
    let e_trigger = b.define_extra("trigger", def_trigger).unwrap();

    // Constraint: trigger == 0
    let trig_ref = b.var_expr(e_trigger);
    b.add_linear_constraint(LinPred::eq(trig_ref, 0), "no_trigger");

    let model = b.build().unwrap();
    let id_diff = model.extra_id(&"diff").unwrap();
    let id_excess = model.extra_id(&"excess").unwrap();
    let id_worst = model.extra_id(&"worst").unwrap();
    let id_bad = model.extra_id(&"is_bad").unwrap();
    let id_trigger = model.extra_id(&"trigger").unwrap();

    let eval = model.compile_evaluator();
    let mut scratch = eval.new_scratch();

    for xv in -4..=4 {
        for yv in -4..=4 {
            for fv in 0..=1 {
                let vals = eval.eval_extras(&[xv, yv, fv], &mut scratch).unwrap();
                let exp_diff = (xv - yv).abs();
                let exp_excess = (xv + yv - 2).max(0);
                let exp_worst = exp_diff.max(exp_excess);
                let exp_bad = i64::from(exp_worst >= 3);
                let exp_trig = i64::from(fv == 1 && exp_bad == 1);

                assert_eq!(vals[id_diff.index()], exp_diff);
                assert_eq!(vals[id_excess.index()], exp_excess);
                assert_eq!(vals[id_worst.index()], exp_worst);
                assert_eq!(vals[id_bad.index()], exp_bad);
                assert_eq!(vals[id_trigger.index()], exp_trig);
                assert_eq!(eval.reconstruct_extras(&[xv, yv, fv]).unwrap(), vals);
                assert_eq!(scratch.extra_value(id_trigger), Some(exp_trig));

                assert_eq!(
                    eval.is_feasible(&[xv, yv, fv], &mut scratch).unwrap(),
                    exp_trig == 0
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 5. All 3 ConstraintExprs + i128 overflow-free linear evaluation
// ---------------------------------------------------------------------------

#[test]
fn constraints_linear_implies_infeasible() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let c = b.declare_base_var("c", VarKind::Bool).unwrap();
    let x = b
        .declare_base_var("x", VarKind::Int { min: 0, max: 5 })
        .unwrap();

    let x_expr = b.var_expr(x);
    let c_pos = b.add_implies_constraint(BoolLit::Pos(c.into()), LinPred::geq(x_expr, 3), "pos");
    let c_neg = b.add_implies_constraint(BoolLit::Neg(c.into()), LinPred::leq(x_expr, 2), "neg");
    let c_lin = b.add_linear_constraint(LinPred::eq(x_expr, 3), "lin_eq");
    let c_inf = b.add_constraint(ConstraintExpr::Infeasible, "inf");

    let model = b.build().unwrap();
    let eval = model.compile_evaluator();
    let mut scratch = eval.new_scratch();

    // Test all 4 truth combinations of (cond, target) for both Pos and Neg.
    for cv in 0..=1 {
        for xv in [1, 3] {
            let violated = eval.check(&[cv, xv], &mut scratch).unwrap();
            let mut expected = Vec::new();
            // c_pos: (c == 1) => (x >= 3)
            if cv == 1 && xv < 3 {
                expected.push(c_pos);
            }
            // c_neg: (c == 0) => (x <= 2)
            if cv == 0 && xv > 2 {
                expected.push(c_neg);
            }
            // c_lin: x == 3
            if xv != 3 {
                expected.push(c_lin);
            }
            // c_inf: always false
            expected.push(c_inf);

            assert_eq!(violated, expected);
            assert!(!eval.is_feasible(&[cv, xv], &mut scratch).unwrap());
        }
    }
}

#[test]
fn linear_expr_uses_i128_beyond_i64_bounds() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let hi_a = b
        .declare_base_var(
            "hi_a",
            VarKind::Int {
                min: i64::MAX - 2,
                max: i64::MAX,
            },
        )
        .unwrap();
    let hi_b = b
        .declare_base_var(
            "hi_b",
            VarKind::Int {
                min: i64::MAX - 2,
                max: i64::MAX,
            },
        )
        .unwrap();
    let lo_a = b
        .declare_base_var(
            "lo_a",
            VarKind::Int {
                min: i64::MIN,
                max: i64::MIN + 2,
            },
        )
        .unwrap();
    let lo_b = b
        .declare_base_var(
            "lo_b",
            VarKind::Int {
                min: i64::MIN,
                max: i64::MIN + 2,
            },
        )
        .unwrap();

    // hi_a + hi_b ~ 2 * i64::MAX > i64::MAX
    let sum_hi = b.lin_expr([(hi_a.into(), 1), (hi_b.into(), 1)], 0);
    // lo_a + lo_b ~ 2 * i64::MIN < i64::MIN
    let sum_lo = b.lin_expr([(lo_a.into(), 1), (lo_b.into(), 1)], 0);
    // 2*hi_a - 2*hi_b (intermediate 2*hi_a overflows i64, final result in [-4, 4])
    let diff_hi = b.lin_expr([(hi_a.into(), 2), (hi_b.into(), -2)], 0);
    // 2*lo_a - 2*lo_b (intermediate 2*lo_a underflows i64, final result in [-4, 4])
    let diff_lo = b.lin_expr([(lo_a.into(), 2), (lo_b.into(), -2)], 0);

    let r_hi = b
        .define_extra("reify_hi", ExtraDef::Reify(LinPred::geq(sum_hi, i64::MAX)))
        .unwrap();
    let r_lo = b
        .define_extra("reify_lo", ExtraDef::Reify(LinPred::leq(sum_lo, i64::MIN)))
        .unwrap();
    b.force_extra(r_hi);
    b.force_extra(r_lo);

    let c_hi_leq = b.add_linear_constraint(LinPred::leq(sum_hi, i64::MAX), "hi_leq"); // false
    let c_hi_geq = b.add_linear_constraint(LinPred::geq(sum_hi, i64::MAX), "hi_geq"); // true
    let c_lo_geq = b.add_linear_constraint(LinPred::geq(sum_lo, i64::MIN), "lo_geq"); // false
    let c_lo_leq = b.add_linear_constraint(LinPred::leq(sum_lo, i64::MIN), "lo_leq"); // true
    let c_diff_hi = b.add_linear_constraint(LinPred::eq(diff_hi, 0), "diff_hi");
    let c_diff_lo = b.add_linear_constraint(LinPred::eq(diff_lo, 0), "diff_lo");

    let model = b.build().unwrap();
    let id_r_hi = model.extra_id(&"reify_hi").unwrap();
    let id_r_lo = model.extra_id(&"reify_lo").unwrap();
    let eval = model.compile_evaluator();
    let mut scratch = eval.new_scratch();

    let vals = [i64::MAX, i64::MAX, i64::MIN, i64::MIN];
    let extras = eval.eval_extras(&vals, &mut scratch).unwrap();
    assert_eq!(extras[id_r_hi.index()], 1);
    assert_eq!(extras[id_r_lo.index()], 1);

    let violated = eval.check(&vals, &mut scratch).unwrap();
    assert_eq!(violated, vec![c_hi_leq, c_lo_geq]);
    assert!(
        eval.check_subset(
            &vals,
            &[c_hi_geq, c_lo_leq, c_diff_hi, c_diff_lo],
            &mut scratch
        )
        .unwrap()
        .is_empty()
    );

    let vals_neq = [i64::MAX, i64::MAX - 1, i64::MIN, i64::MIN + 1];
    assert_eq!(
        eval.check_subset(&vals_neq, &[c_diff_hi, c_diff_lo], &mut scratch)
            .unwrap(),
        vec![c_diff_hi, c_diff_lo]
    );
}

// ---------------------------------------------------------------------------
// 6. All EvalError cases (including validation firing on empty fast-paths)
// ---------------------------------------------------------------------------

#[test]
fn eval_errors_on_all_methods_including_empty_fast_paths() {
    // Model with 2 base vars, 1 forced extra, 0 constraints, 0 objectives
    // (so constraints/objectives fast-paths are exercised).
    let mut b: IrBuilder<&str, &str, TestDesc, ObjTag> = IrBuilder::new();
    let v0 = b.declare_base_var("v0", VarKind::Bool).unwrap();
    let v1 = b
        .declare_base_var("v1", VarKind::Int { min: -2, max: 5 })
        .unwrap();
    let expr = b.var_expr(v1);
    let ex = b.define_extra("abs_v1", ExtraDef::Abs(expr)).unwrap();
    b.force_extra(ex);
    let model = b.build().unwrap();
    let eval = model.compile_evaluator();
    let mut scratch = eval.new_scratch();

    let wrong_len_cases: &[(&[i64], usize)] = &[(&[], 0), (&[0], 1), (&[0, 0, 0], 3)];
    for &(vals, got) in wrong_len_cases {
        let expected_err = Some(EvalError::WrongBaseVarCount { expected: 2, got });
        assert_eq!(eval.eval_extras(vals, &mut scratch).err(), expected_err);
        assert_eq!(eval.reconstruct_extras(vals).err(), expected_err);
        assert_eq!(eval.check(vals, &mut scratch).err(), expected_err);
        assert_eq!(
            eval.check_subset(vals, &[], &mut scratch).err(),
            expected_err
        );
        assert_eq!(eval.is_feasible(vals, &mut scratch).err(), expected_err);
        assert_eq!(eval.minimal_blame(vals, &mut scratch).err(), expected_err);
        assert_eq!(
            eval.minimal_blame_subset(vals, &[], &mut scratch).err(),
            expected_err
        );
        assert_eq!(eval.eval_objective(vals, &mut scratch).err(), expected_err);
        assert_eq!(
            eval.eval_objective_by_tag(vals, &mut scratch).err(),
            expected_err
        );
    }

    let oob_cases: &[(&[i64], BaseVarId, i64, Bounds)] = &[
        (&[-1, 0], v0, -1, Bounds::BOOL),
        (&[2, 0], v0, 2, Bounds::BOOL),
        (&[1, -3], v1, -3, Bounds { min: -2, max: 5 }),
        (&[0, 6], v1, 6, Bounds { min: -2, max: 5 }),
        // Both out of bounds -> first variable reported.
        (&[9, 99], v0, 9, Bounds::BOOL),
    ];
    for &(vals, var, value, bounds) in oob_cases {
        let expected_err = Some(EvalError::ValueOutOfBounds { var, value, bounds });
        assert_eq!(eval.eval_extras(vals, &mut scratch).err(), expected_err);
        assert_eq!(eval.reconstruct_extras(vals).err(), expected_err);
        assert_eq!(eval.check(vals, &mut scratch).err(), expected_err);
        assert_eq!(
            eval.check_subset(vals, &[], &mut scratch).err(),
            expected_err
        );
        assert_eq!(eval.is_feasible(vals, &mut scratch).err(), expected_err);
        assert_eq!(eval.minimal_blame(vals, &mut scratch).err(), expected_err);
        assert_eq!(
            eval.minimal_blame_subset(vals, &[], &mut scratch).err(),
            expected_err
        );
        assert_eq!(eval.eval_objective(vals, &mut scratch).err(), expected_err);
        assert_eq!(
            eval.eval_objective_by_tag(vals, &mut scratch).err(),
            expected_err
        );
    }

    // InvalidConstraintId on subset methods (both boundary and u32::MAX).
    for bad_id in [ConstraintId::new(0), ConstraintId::new(u32::MAX)] {
        let expected_err = Some(EvalError::InvalidConstraintId(bad_id));
        assert_eq!(
            eval.check_subset(&[1, 0], &[bad_id], &mut scratch).err(),
            expected_err
        );
        assert_eq!(
            eval.minimal_blame_subset(&[1, 0], &[bad_id], &mut scratch)
                .err(),
            expected_err
        );
    }

    // Display messages sanity check.
    let e1 = EvalError::WrongBaseVarCount {
        expected: 3,
        got: 1,
    };
    assert!(e1.to_string().contains("expected 3"));
    let e2 = EvalError::ValueOutOfBounds {
        var: v1,
        value: 9,
        bounds: Bounds { min: -2, max: 5 },
    };
    assert!(e2.to_string().contains("[-2, 5]"));
    let e3 = EvalError::InvalidConstraintId(ConstraintId::new(7));
    assert!(e3.to_string().contains("invalid constraint id"));
}

// ---------------------------------------------------------------------------
// 7. check_subset, is_feasible, minimal_blame, minimal_blame_subset
// ---------------------------------------------------------------------------

#[test]
fn check_subset_is_feasible_and_minimal_blame_subsumption() {
    let mut b: IrBuilder<&str, &str, TestDesc> = IrBuilder::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: 0, max: 10 })
        .unwrap();
    let ex = b.var_expr(x);

    // Group 0: chain [0, 10] <- [2, 8] <- [4, 6] (all violated when x == 0)
    let c0 = b.add_linear_constraint(
        LinPred::geq(ex, 1),
        TestDesc::Interval {
            group: 0,
            lo: 0,
            hi: 10,
        },
    );
    let c1 = b.add_linear_constraint(
        LinPred::geq(ex, 1),
        TestDesc::Interval {
            group: 0,
            lo: 2,
            hi: 8,
        },
    );
    let c2 = b.add_linear_constraint(
        LinPred::geq(ex, 1),
        TestDesc::Interval {
            group: 0,
            lo: 4,
            hi: 6,
        },
    );
    // Group 0 incomparable with [4, 6]: [5, 9]
    let c3 = b.add_linear_constraint(
        LinPred::geq(ex, 1),
        TestDesc::Interval {
            group: 0,
            lo: 5,
            hi: 9,
        },
    );
    // Group 1 separate category
    let c4 = b.add_linear_constraint(
        LinPred::geq(ex, 5),
        TestDesc::Interval {
            group: 1,
            lo: 0,
            hi: 10,
        },
    );
    // Duplicate uncategorized descriptions
    let c5 = b.add_linear_constraint(LinPred::geq(ex, 3), TestDesc::Uncat("u1"));
    let c6 = b.add_linear_constraint(LinPred::geq(ex, 3), TestDesc::Uncat("u1"));
    // Satisfied constraint when x == 0
    let c7 = b.add_linear_constraint(LinPred::leq(ex, 10), TestDesc::Uncat("always_ok"));

    let model = b.build().unwrap();
    let eval = model.compile_evaluator();
    let mut scratch = eval.new_scratch();

    // At x = 0: c0..=c6 violated, c7 satisfied.
    assert!(!eval.is_feasible(&[0], &mut scratch).unwrap());
    assert_eq!(
        eval.check(&[0], &mut scratch).unwrap(),
        vec![c0, c1, c2, c3, c4, c5, c6]
    );

    // check_subset preserves caller order and duplicates, filters satisfied ones.
    assert_eq!(
        eval.check_subset(&[0], &[c7, c5, c1, c5, c0], &mut scratch)
            .unwrap(),
        vec![c5, c1, c5, c0]
    );

    // Valid ID followed by invalid ID fails before evaluating.
    assert_eq!(
        eval.check_subset(&[0], &[c0, ConstraintId::new(8)], &mut scratch),
        Err(EvalError::InvalidConstraintId(ConstraintId::new(8)))
    );

    // minimal_blame prunes [0,10] and [2,8] in favor of [4,6], keeps incomparable [5,9],
    // keeps group 1 [0,10], and deduplicates Uncat("u1").
    let blame = eval.minimal_blame(&[0], &mut scratch).unwrap();
    let blame_set: HashSet<&TestDesc> = blame.into_vec().into_iter().collect();
    let expected_set: HashSet<&TestDesc> = [
        eval.constraint_desc(c2),
        eval.constraint_desc(c3),
        eval.constraint_desc(c4),
        eval.constraint_desc(c5),
    ]
    .into_iter()
    .collect();
    assert_eq!(blame_set, expected_set);

    // minimal_blame_subset with only c0 and c1 keeps c1 ([2, 8]).
    let sub_blame = eval
        .minimal_blame_subset(&[0], &[c0, c1, c7], &mut scratch)
        .unwrap();
    assert_eq!(sub_blame.into_vec(), vec![eval.constraint_desc(c1)]);

    // minimal_blame_subset with only c0 keeps c0 ([0, 10]).
    let sub_blame0 = eval
        .minimal_blame_subset(&[0], &[c0], &mut scratch)
        .unwrap();
    assert_eq!(sub_blame0.into_vec(), vec![eval.constraint_desc(c0)]);

    // At x = 6: all constraints satisfied.
    assert!(eval.is_feasible(&[6], &mut scratch).unwrap());
    assert!(eval.check(&[6], &mut scratch).unwrap().is_empty());
    assert!(eval.minimal_blame(&[6], &mut scratch).unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// 8. eval_objective & eval_objective_by_tag
// ---------------------------------------------------------------------------

#[test]
fn eval_objective_and_by_tag_semantics() {
    let mut b: IrBuilder<&str, &str, &str, ObjTag> = IrBuilder::new();
    let x = b
        .declare_base_var(
            "x",
            VarKind::Int {
                min: -100,
                max: 100,
            },
        )
        .unwrap();
    let y = b
        .declare_base_var(
            "y",
            VarKind::Int {
                min: -100,
                max: 100,
            },
        )
        .unwrap();

    let ex = b.var_expr(x);
    let ey = b.var_expr(y);
    let abs_y = b.define_extra("abs_y", ExtraDef::Abs(ey)).unwrap();
    let e_abs_y = b.var_expr(abs_y);

    // (1/49) * x -> exact 1.0 when x == 49
    b.add_objective_tagged(ObjectiveWeight::new(1, 49).unwrap(), ex, ObjTag::Alpha);
    // Second term sharing ObjTag::Alpha: (-3/2) * |y|
    b.add_objective_tagged(ObjectiveWeight::new(-3, 2).unwrap(), e_abs_y, ObjTag::Alpha);
    // Negative weight times zero should yield +0.0, never -0.0
    b.add_objective_tagged(ObjectiveWeight::integer(-5), ey, ObjTag::Beta);
    // Zero weight term with its own tag must appear in by_tag with +0.0
    b.add_objective_tagged(ObjectiveWeight::ZERO, ex, ObjTag::ZeroTag);

    let model = b.build().unwrap();
    let eval = model.compile_evaluator();
    let mut scratch = eval.new_scratch();

    // Case 1: x = 49, y = 0 -> Alpha = 1.0 + 0.0 == 1.0 exact, Beta = +0.0, ZeroTag = +0.0
    let total = eval.eval_objective(&[49, 0], &mut scratch).unwrap();
    assert_eq!(total, 1.0);
    let by_tag = eval.eval_objective_by_tag(&[49, 0], &mut scratch).unwrap();
    assert_eq!(by_tag.len(), 3);
    assert_eq!(by_tag[&ObjTag::Alpha], 1.0);
    assert_pos_zero(by_tag[&ObjTag::Beta]);
    assert_pos_zero(by_tag[&ObjTag::ZeroTag]);

    // Case 2: x = 0, y = 0 -> everything is +0.0 (no -0.0!)
    let zero_total = eval.eval_objective(&[0, 0], &mut scratch).unwrap();
    assert_pos_zero(zero_total);
    let zero_by_tag = eval.eval_objective_by_tag(&[0, 0], &mut scratch).unwrap();
    assert_pos_zero(zero_by_tag[&ObjTag::Alpha]);
    assert_pos_zero(zero_by_tag[&ObjTag::Beta]);
    assert_pos_zero(zero_by_tag[&ObjTag::ZeroTag]);

    // Case 3: x = 98, y = -4 -> Alpha = 2.0 + (-3/2)*4 = -4.0, Beta = -5*(-4) = 20.0, total = 16.0
    let total3 = eval.eval_objective(&[98, -4], &mut scratch).unwrap();
    assert_eq!(total3, 16.0);
    let by_tag3 = eval.eval_objective_by_tag(&[98, -4], &mut scratch).unwrap();
    assert_eq!(by_tag3[&ObjTag::Alpha], -4.0);
    assert_eq!(by_tag3[&ObjTag::Beta], 20.0);
    assert_pos_zero(by_tag3[&ObjTag::ZeroTag]);

    // Case 4: cancelling terms in Alpha: x = 49*3 = 147? (max is 100), so x = 49 (=> +1.0)
    // and let's test cancellation with another small model.
    let mut b2: IrBuilder<&str, &str, &str, ObjTag> = IrBuilder::new();
    let z = b2
        .declare_base_var("z", VarKind::Int { min: -10, max: 10 })
        .unwrap();
    let ez = b2.var_expr(z);
    b2.add_objective_tagged(ObjectiveWeight::integer(3), ez, ObjTag::Alpha);
    b2.add_objective_tagged(ObjectiveWeight::integer(-3), ez, ObjTag::Alpha);
    let eval2 = b2.build().unwrap().into_evaluator();
    let mut s2 = eval2.new_scratch();
    assert_pos_zero(eval2.eval_objective(&[5], &mut s2).unwrap());
    let map2 = eval2.eval_objective_by_tag(&[5], &mut s2).unwrap();
    assert_pos_zero(map2[&ObjTag::Alpha]);
}

#[test]
fn checker_only_mode_drops_objectives_but_validates_inputs() {
    let mut b: IrBuilder<&str, &str, &str, ObjTag> = IrBuilder::with_mode(BuildMode::CheckerOnly);
    let x = b
        .declare_base_var("x", VarKind::Int { min: 0, max: 5 })
        .unwrap();
    let ex = b.var_expr(x);
    let extra_obj = b.define_extra("obj_only", ExtraDef::Abs(ex)).unwrap();
    let e_obj = b.var_expr(extra_obj);
    b.add_objective_tagged(ObjectiveWeight::integer(10), e_obj, ObjTag::Alpha);
    b.add_linear_constraint(LinPred::leq(ex, 3), "c0");

    let model = b.build().unwrap();
    assert_eq!(model.num_objectives(), 0);
    assert_eq!(model.num_extras(), 0);

    let eval = model.into_evaluator();
    let mut scratch = eval.new_scratch();
    assert_eq!(eval.num_objectives(), 0);
    assert_pos_zero(eval.eval_objective(&[2], &mut scratch).unwrap());
    assert!(
        eval.eval_objective_by_tag(&[2], &mut scratch)
            .unwrap()
            .is_empty()
    );
    // Validation must still fail before returning 0.0 / empty map.
    assert_eq!(
        eval.eval_objective(&[99], &mut scratch),
        Err(EvalError::ValueOutOfBounds {
            var: x,
            value: 99,
            bounds: Bounds { min: 0, max: 5 },
        })
    );
    assert_eq!(
        eval.eval_objective_by_tag(&[], &mut scratch),
        Err(EvalError::WrongBaseVarCount {
            expected: 1,
            got: 0,
        })
    );
}

// ---------------------------------------------------------------------------
// 9. EvalScratch reuse across assignments, sizes, and preservation on error
// ---------------------------------------------------------------------------

#[test]
fn scratch_reuse_across_sizes_and_preservation_on_error() {
    // Large evaluator: 4 extras
    let mut b_large: IrBuilder<&str, &str, TestDesc, ObjTag> = IrBuilder::new();
    let x = b_large
        .declare_base_var("x", VarKind::Int { min: -5, max: 5 })
        .unwrap();
    let ex = b_large.var_expr(x);
    let e0 = b_large.define_extra("e0", ExtraDef::Abs(ex)).unwrap();
    let e1 = b_large.define_extra("e1", ExtraDef::MaxZero(ex)).unwrap();
    let ex_neg = b_large.lin_expr([(x.into(), -1)], 0);
    let e2 = b_large
        .define_extra("e2", ExtraDef::MaxZero(ex_neg))
        .unwrap();
    let e3 = b_large
        .define_extra("e3", ExtraDef::Reify(LinPred::geq(ex, 0)))
        .unwrap();
    for e in [e0, e1, e2, e3] {
        b_large.force_extra(e);
    }
    let e0_ref = b_large.var_expr(e0);
    let c0 = b_large.add_linear_constraint(LinPred::leq(e0_ref, 3), TestDesc::Uncat("c0"));
    b_large.add_objective_tagged(ObjectiveWeight::ONE, e0_ref, ObjTag::Alpha);
    let eval_large = b_large.build().unwrap().into_evaluator();

    // Small evaluator: 1 extra
    let mut b_small: IrBuilder<&str, &str, TestDesc, ObjTag> = IrBuilder::new();
    let y = b_small
        .declare_base_var("y", VarKind::Int { min: -5, max: 5 })
        .unwrap();
    let ey = b_small.var_expr(y);
    let s0 = b_small.define_extra("s0", ExtraDef::Abs(ey)).unwrap();
    b_small.force_extra(s0);
    let eval_small = b_small.build().unwrap().into_evaluator();

    // Zero-extra evaluator
    let mut b_zero: IrBuilder<&str, &str, TestDesc, ObjTag> = IrBuilder::new();
    let _z = b_zero.declare_base_var("z", VarKind::Bool).unwrap();
    let eval_zero = b_zero.build().unwrap().into_evaluator();

    // Start from default (0 capacity), grow to large, shrink to small, shrink to zero, grow back.
    let mut scratch = EvalScratch::new();
    let v_large_1 = eval_large
        .eval_extras(&[-4], &mut scratch)
        .unwrap()
        .to_vec();
    assert_eq!(v_large_1.len(), 4);
    assert_eq!(v_large_1, eval_large.reconstruct_extras(&[-4]).unwrap());

    // Reuse on different assignment.
    let v_large_2 = eval_large.eval_extras(&[3], &mut scratch).unwrap().to_vec();
    assert_eq!(v_large_2, eval_large.reconstruct_extras(&[3]).unwrap());
    assert_ne!(v_large_1, v_large_2);

    // Reuse on smaller evaluator -> len shrinks to 1, no stale values!
    let v_small = eval_small
        .eval_extras(&[-2], &mut scratch)
        .unwrap()
        .to_vec();
    assert_eq!(v_small, vec![2]);
    assert_eq!(scratch.extra_values(), &[2]);
    assert_eq!(scratch.extra_value(ExtraId::new(0)), Some(2));
    assert_eq!(scratch.extra_value(ExtraId::new(1)), None);

    // Reuse on zero-extra evaluator -> len shrinks to 0!
    assert_eq!(
        eval_zero.eval_extras(&[1], &mut scratch).unwrap(),
        &[] as &[i64]
    );
    assert!(scratch.extra_values().is_empty());
    assert_eq!(scratch.extra_value(ExtraId::new(0)), None);

    // Re-populate with known values from eval_large.
    let snapshot = eval_large
        .eval_extras(&[-3], &mut scratch)
        .unwrap()
        .to_vec();
    assert_eq!(snapshot.len(), 4);

    // Every failing call MUST leave `scratch` completely untouched.
    assert!(eval_large.eval_extras(&[], &mut scratch).is_err());
    assert_eq!(scratch.extra_values(), snapshot.as_slice());

    assert!(eval_large.eval_extras(&[99], &mut scratch).is_err());
    assert_eq!(scratch.extra_values(), snapshot.as_slice());

    assert!(eval_large.check(&[99], &mut scratch).is_err());
    assert_eq!(scratch.extra_values(), snapshot.as_slice());

    assert!(eval_large.is_feasible(&[], &mut scratch).is_err());
    assert_eq!(scratch.extra_values(), snapshot.as_slice());

    assert!(eval_large.minimal_blame(&[99], &mut scratch).is_err());
    assert_eq!(scratch.extra_values(), snapshot.as_slice());

    assert!(
        eval_large
            .check_subset(&[2], &[c0, ConstraintId::new(1)], &mut scratch)
            .is_err()
    );
    assert_eq!(scratch.extra_values(), snapshot.as_slice());

    assert!(
        eval_large
            .minimal_blame_subset(&[2], &[c0, ConstraintId::new(99)], &mut scratch)
            .is_err()
    );
    assert_eq!(scratch.extra_values(), snapshot.as_slice());

    assert!(eval_large.eval_objective(&[-6], &mut scratch).is_err());
    assert_eq!(scratch.extra_values(), snapshot.as_slice());

    assert!(
        eval_large
            .eval_objective_by_tag(&[0, 0], &mut scratch)
            .is_err()
    );
    assert_eq!(scratch.extra_values(), snapshot.as_slice());
}

// ---------------------------------------------------------------------------
// 10. Exhaustive consistency oracle: evaluator(model) vs evaluator(model.specialize(pins))
// ---------------------------------------------------------------------------

#[test]
fn consistency_oracle_against_specialize() {
    let mut b: IrBuilder<&str, &str, TestDesc, ObjTag> = IrBuilder::new();
    let b0 = b.declare_base_var("b0", VarKind::Bool).unwrap();
    let b1 = b.declare_base_var("b1", VarKind::Bool).unwrap();
    let b2 = b.declare_base_var("b2", VarKind::Bool).unwrap();
    let b3 = b.declare_base_var("b3", VarKind::Bool).unwrap();
    let i0 = b
        .declare_base_var("i0", VarKind::Int { min: -2, max: 2 })
        .unwrap();
    let i1 = b
        .declare_base_var("i1", VarKind::Int { min: -1, max: 2 })
        .unwrap();

    // All 8 ExtraDefs in a multi-layer DAG
    let def_and = b.extra_bool_and([BoolLit::Pos(b0.into()), BoolLit::Neg(b1.into())]);
    let e_and = b.define_extra("and", def_and).unwrap();

    let def_or = b.extra_bool_or([BoolLit::Pos(b1.into()), BoolLit::Pos(b2.into())]);
    let e_or = b.define_extra("or", def_or).unwrap();

    let def_dot = b.extra_bool_dot([
        (BoolLit::Pos(b0.into()), BoolLit::Pos(b2.into())),
        (BoolLit::Neg(b1.into()), BoolLit::Pos(b3.into())),
    ]);
    let e_dot = b.define_extra("dot", def_dot).unwrap();

    let lin_sum = b.lin_expr([(i0.into(), 1), (i1.into(), -1)], 0);
    let e_abs = b.define_extra("abs", ExtraDef::Abs(lin_sum)).unwrap();

    let lin_shift = b.lin_expr([(i0.into(), 1), (i1.into(), 1)], -1);
    let e_mz = b.define_extra("mz", ExtraDef::MaxZero(lin_shift)).unwrap();

    let e_i0 = b.var_expr(i0);
    let e_i1 = b.var_expr(i1);
    let def_min = b.extra_int_min([e_i0, e_i1]);
    let e_min = b.define_extra("min", def_min).unwrap();
    let def_max = b.extra_int_max([e_i0, e_i1, LinExprRef::constant(0)]);
    let e_max = b.define_extra("max", def_max).unwrap();

    let spread = b.lin_expr([(e_max.into(), 1), (e_min.into(), -1)], 0);
    let e_reify = b
        .define_extra("reify", ExtraDef::Reify(LinPred::geq(spread, 2)))
        .unwrap();

    // Constraints covering Linear (Leq/Geq/Eq), Implies (Pos & Neg), and ViolationImplication
    let c0_expr = b.lin_expr([(e_dot.into(), 1), (e_and.into(), 1)], 0);
    b.add_linear_constraint(
        LinPred::leq(c0_expr, 1),
        TestDesc::Interval {
            group: 0,
            lo: 0,
            hi: 10,
        },
    );
    let c1_expr = b.var_expr(e_abs);
    b.add_implies_constraint(
        BoolLit::Pos(e_or.into()),
        LinPred::leq(c1_expr, 2),
        TestDesc::Interval {
            group: 0,
            lo: 2,
            hi: 6,
        },
    );
    let c2_expr = b.lin_expr([(i0.into(), 1), (i1.into(), 1)], 0);
    b.add_implies_constraint(
        BoolLit::Neg(e_reify.into()),
        LinPred::geq(c2_expr, 0),
        TestDesc::Interval {
            group: 1,
            lo: 0,
            hi: 5,
        },
    );
    let c3_expr = b.var_expr(e_mz);
    b.add_linear_constraint(LinPred::leq(c3_expr, 2), TestDesc::Uncat("mz_cap"));
    let c4_expr = b.lin_expr([(b0.into(), 1), (b3.into(), 1)], 0);
    b.add_linear_constraint(LinPred::eq(c4_expr, 1), TestDesc::Uncat("xor_sum"));

    // Tagged objectives (rational, negative, shared tags, constant-zero candidate)
    let o0_expr = b.var_expr(e_abs);
    b.add_objective_tagged(ObjectiveWeight::new(1, 3).unwrap(), o0_expr, ObjTag::Alpha);
    let o1_expr = b.var_expr(e_mz);
    b.add_objective_tagged(ObjectiveWeight::new(2, 5).unwrap(), o1_expr, ObjTag::Alpha);
    let o2_expr = b.lin_expr([(e_dot.into(), 1), (b2.into(), -1)], 0);
    b.add_objective_tagged(ObjectiveWeight::new(-3, 4).unwrap(), o2_expr, ObjTag::Beta);
    let o3_expr = b.var_expr(b0);
    b.add_objective_tagged(ObjectiveWeight::integer(7), o3_expr, ObjTag::ZeroTag);

    let model = b.build().unwrap();
    let eval_orig = model.compile_evaluator();
    let mut scratch_orig = eval_orig.new_scratch();

    let domains: [&[i64]; 6] = [
        &[0, 1],
        &[0, 1],
        &[0, 1],
        &[0, 1],
        &[-2, -1, 0, 1, 2],
        &[-1, 0, 1, 2],
    ];

    let pin_sets: Vec<Vec<(BaseVarId, i64)>> = vec![
        vec![],
        vec![(b0, 0)],
        vec![(b0, 1), (b1, 0)],
        vec![(b0, 0), (b2, 1), (i0, -1)],
        vec![(b1, 1), (b3, 0), (i1, 2)],
        vec![(b0, 1), (b1, 1), (b2, 0), (b3, 0), (i0, 2), (i1, -1)],
    ];

    for pins in &pin_sets {
        let spec = model.specialize(pins).unwrap();
        let eval_spec = spec.compile_evaluator();
        let mut scratch_spec = eval_spec.new_scratch();

        let pin_map: HashMap<usize, i64> = pins.iter().map(|&(id, v)| (id.index(), v)).collect();
        let free_indices: Vec<usize> = (0..6).filter(|i| !pin_map.contains_key(i)).collect();
        assert_eq!(eval_spec.num_base_vars(), free_indices.len());

        // Enumerate all combinations of free variables.
        let total_combos: usize = free_indices.iter().map(|&i| domains[i].len()).product();
        for mut combo in 0..total_combos {
            let mut full = [0i64; 6];
            for (&idx, &val) in &pin_map {
                full[idx] = val;
            }
            let mut reduced = Vec::with_capacity(free_indices.len());
            for &idx in &free_indices {
                let dom = domains[idx];
                let v = dom[combo % dom.len()];
                combo /= dom.len();
                full[idx] = v;
                reduced.push(v);
            }

            // 1. is_feasible
            assert_eq!(
                eval_orig.is_feasible(&full, &mut scratch_orig).unwrap(),
                eval_spec.is_feasible(&reduced, &mut scratch_spec).unwrap(),
                "is_feasible mismatch for pins={pins:?}, full={full:?}"
            );

            // 2. check (exact sequence of violated constraint descriptions)
            let orig_violated: Vec<&TestDesc> = eval_orig
                .check(&full, &mut scratch_orig)
                .unwrap()
                .into_iter()
                .map(|id| eval_orig.constraint_desc(id))
                .collect();
            let spec_violated: Vec<&TestDesc> = eval_spec
                .check(&reduced, &mut scratch_spec)
                .unwrap()
                .into_iter()
                .map(|id| eval_spec.constraint_desc(id))
                .collect();
            assert_eq!(
                orig_violated, spec_violated,
                "check mismatch for pins={pins:?}, full={full:?}"
            );

            // 3. minimal_blame
            let orig_blame: HashSet<&TestDesc> = eval_orig
                .minimal_blame(&full, &mut scratch_orig)
                .unwrap()
                .into_vec()
                .into_iter()
                .collect();
            let spec_blame: HashSet<&TestDesc> = eval_spec
                .minimal_blame(&reduced, &mut scratch_spec)
                .unwrap()
                .into_vec()
                .into_iter()
                .collect();
            assert_eq!(
                orig_blame, spec_blame,
                "minimal_blame mismatch for pins={pins:?}, full={full:?}"
            );

            // 4. eval_objective
            let orig_obj = eval_orig.eval_objective(&full, &mut scratch_orig).unwrap();
            let spec_obj = eval_spec
                .eval_objective(&reduced, &mut scratch_spec)
                .unwrap();
            assert!(
                (orig_obj - spec_obj).abs() < 1e-12,
                "eval_objective mismatch for pins={pins:?}, full={full:?}: orig={orig_obj} vs spec={spec_obj}"
            );

            // 5. eval_objective_by_tag
            let orig_tags = eval_orig
                .eval_objective_by_tag(&full, &mut scratch_orig)
                .unwrap();
            let spec_tags = eval_spec
                .eval_objective_by_tag(&reduced, &mut scratch_spec)
                .unwrap();
            for tag in [ObjTag::Alpha, ObjTag::Beta, ObjTag::ZeroTag] {
                let ov = orig_tags.get(&tag).copied().unwrap_or(0.0);
                let sv = spec_tags.get(&tag).copied().unwrap_or(0.0);
                assert!(
                    (ov - sv).abs() < 1e-12,
                    "eval_objective_by_tag mismatch for tag={tag:?}, pins={pins:?}, full={full:?}: orig={ov} vs spec={sv}"
                );
            }
        }
    }
}
