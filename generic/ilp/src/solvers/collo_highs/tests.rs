use std::collections::HashMap;
use std::num::NonZeroU32;
use std::time::Duration;

use collomatique_time::TimeLimit;

use crate::solvers::{
    CallbackSolverModel, ControlResponse, ControlledSolveStatus, IncumbentTimeLimitSolverModel,
    ProgressBounds, ProgressIncumbentData, ProgressIncumbentInfo, ProgressStats, Solver,
    SolverModel, StopReason, TimeLimitSolverModel, WarmSolver,
};
use crate::{ConfigData, LinExpr, Objective, ObjectiveSense, Problem, ProblemBuilder, Variable};

/// Deterministic LCG for generating reproducible test MIPs.
struct Lcg(u64);

impl Lcg {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }

    fn range_u64(&mut self, lo: u64, hi: u64) -> u64 {
        lo + ((self.next_u64() >> 16) % (hi - lo + 1))
    }
}

/// Small 5-variable binary knapsack.
fn knapsack_problem() -> Problem<String, String> {
    let a = LinExpr::<String>::var("a");
    let b = LinExpr::<String>::var("b");
    let c = LinExpr::<String>::var("c");
    let d = LinExpr::<String>::var("d");
    let e = LinExpr::<String>::var("e");

    let weight = 2.0 * &a + 3.0 * &b + 4.0 * &c + 5.0 * &d + 6.0 * &e;
    let value = 3.0 * &a + 4.0 * &b + 5.0 * &c + 6.0 * &d + 7.0 * &e;
    let cap = LinExpr::<String>::constant(10.0);

    ProblemBuilder::<String, String>::new()
        .set_variables([
            ("a", Variable::binary()),
            ("b", Variable::binary()),
            ("c", Variable::binary()),
            ("d", Variable::binary()),
            ("e", Variable::binary()),
        ])
        .add_constraint(weight.leq(&cap), "capacity")
        .set_objective(Objective::new(value, ObjectiveSense::Maximize))
        .build()
        .unwrap()
}

/// Deterministic 24-variable, 5-row multidimensional binary knapsack so HiGHS
/// runs a genuine branch-and-cut search and fires MIP callbacks (rather than
/// solving entirely in presolve).
fn multi_knapsack_problem() -> Problem<String, String> {
    let n = 24usize;
    let m = 5usize;
    let mut rng = Lcg(0x1234_5678_9abc_def0);

    let names: Vec<String> = (0..n).map(|i| format!("x_{i:02}")).collect();
    let mut builder = ProblemBuilder::<String, String>::new();
    let mut obj = LinExpr::<String>::constant(0.0);

    for name in &names {
        builder = builder.set_variable(name.clone(), Variable::binary());
        let profit = rng.range_u64(10, 100) as f64;
        obj += profit * LinExpr::<String>::var(name.clone());
    }

    for r in 0..m {
        let mut lhs = LinExpr::<String>::constant(0.0);
        let mut total_w = 0.0;
        for name in &names {
            let w = rng.range_u64(5, 60) as f64;
            lhs += w * LinExpr::<String>::var(name.clone());
            total_w += w;
        }
        let cap = (total_w * 0.45).floor();
        builder = builder.add_constraint(lhs.leq(&LinExpr::constant(cap)), format!("cap_{r}"));
    }

    builder
        .set_objective(Objective::new(obj, ObjectiveSense::Maximize))
        .build()
        .unwrap()
}

/// Builds a 35-binary, 5-row Market Split problem (Cornuejols & Dawande) with
/// `obj_constant = 25.0`, plus its planted exact 0-slack optimal assignment
/// (`eval == 25.0`) and a suboptimal feasible warm-start assignment.
fn market_split_problem() -> (
    Problem<String, String>,
    ConfigData<String>,
    ConfigData<String>,
) {
    let n = 35usize;
    let m = 5usize;
    let names: Vec<String> = (0..n).map(|i| format!("var_{i:02}")).collect();

    let mut rng_state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next_u64 = || -> u64 {
        rng_state = rng_state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = rng_state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    };
    let weights: Vec<Vec<f64>> = (0..m)
        .map(|_| (0..n).map(|_| (100 + (next_u64() % 9900)) as f64).collect())
        .collect();

    let mut opt_indices: Vec<usize> = vec![0, 1, 2, 3, 6];
    for i in (7..n).step_by(2) {
        opt_indices.push(i);
    }
    let targets: Vec<f64> = (0..m)
        .map(|k| opt_indices.iter().map(|&i| weights[k][i]).sum::<f64>())
        .collect();

    let mut builder = ProblemBuilder::<String, String>::new();
    for (i, name) in names.iter().enumerate() {
        let var = if i == 0 {
            Variable::binary().min(1.0).max(1.0)
        } else {
            Variable::binary()
        };
        builder = builder.set_variable(name.clone(), var);
    }
    for k in 0..m {
        builder = builder
            .set_variable(format!("sp_{k}"), Variable::non_negative().max(1_000_000.0))
            .set_variable(format!("sm_{k}"), Variable::non_negative().max(1_000_000.0));
    }

    let mut obj_expr = LinExpr::<String>::constant(25.0);
    for k in 0..m {
        let sp = LinExpr::<String>::var(format!("sp_{k}"));
        let sm = LinExpr::<String>::var(format!("sm_{k}"));
        let mut row = &sm - &sp;
        for (i, name) in names.iter().enumerate() {
            row += weights[k][i] * LinExpr::<String>::var(name.clone());
        }
        builder = builder.add_constraint(row.eq(&LinExpr::constant(targets[k])), format!("ms_{k}"));
        obj_expr += &sp + &sm;
    }

    let x1 = LinExpr::<String>::var(names[1].clone());
    let x2 = LinExpr::<String>::var(names[2].clone());
    let x3 = LinExpr::<String>::var(names[3].clone());
    let x4 = LinExpr::<String>::var(names[4].clone());
    let x5 = LinExpr::<String>::var(names[5].clone());
    let x6 = LinExpr::<String>::var(names[6].clone());

    let problem = builder
        .add_constraint((&x1 - &x2).eq(&LinExpr::constant(0.0)), "doubleton")
        .add_constraint((&x3 + &x4).leq(&LinExpr::constant(1.0)), "clique1")
        .add_constraint((&x5 + &x6).leq(&LinExpr::constant(1.0)), "clique2")
        .set_objective(Objective::new(obj_expr, ObjectiveSense::Minimize))
        .build()
        .unwrap();

    let mut opt_data = ConfigData::<String>::new();
    for (i, name) in names.iter().enumerate() {
        let val = if opt_indices.contains(&i) { 1.0 } else { 0.0 };
        opt_data = opt_data.set(name.clone(), val);
    }
    for k in 0..m {
        opt_data = opt_data
            .set(format!("sp_{k}"), 0.0)
            .set(format!("sm_{k}"), 0.0);
    }

    let mut subopt_data = ConfigData::<String>::new();
    for (i, name) in names.iter().enumerate() {
        subopt_data = subopt_data.set(name.clone(), if i == 0 { 1.0 } else { 0.0 });
    }
    for k in 0..m {
        let gap = targets[k] - weights[k][0];
        subopt_data = subopt_data
            .set(format!("sp_{k}"), 0.0)
            .set(format!("sm_{k}"), gap);
    }

    (problem, opt_data, subopt_data)
}

fn two_col_indices() -> HashMap<String, usize> {
    [("x".to_string(), 0usize), ("y".to_string(), 1usize)]
        .into_iter()
        .collect()
}

#[test]
fn collo_highs_optimal() {
    let x11 = LinExpr::<String>::var("x11");
    let x12 = LinExpr::<String>::var("x12");
    let x21 = LinExpr::<String>::var("x21");
    let x22 = LinExpr::<String>::var("x22");

    let y11 = LinExpr::<String>::var("y11");
    let y12 = LinExpr::<String>::var("y12");
    let y21 = LinExpr::<String>::var("y21");
    let y22 = LinExpr::<String>::var("y22");

    let one = LinExpr::<String>::constant(1.0);

    let problem = ProblemBuilder::<String, String>::new()
        .set_variables([
            ("x11", Variable::binary()),
            ("x12", Variable::binary()),
            ("x21", Variable::binary()),
            ("x22", Variable::binary()),
        ])
        .set_variables([
            ("y11", Variable::binary()),
            ("y12", Variable::binary()),
            ("y21", Variable::binary()),
            ("y22", Variable::binary()),
        ])
        .add_constraints([
            ((&x11 + &y11).leq(&one), ""),
            ((&x12 + &y12).leq(&one), ""),
            ((&x21 + &y21).leq(&one), ""),
            ((&x22 + &y22).leq(&one), ""),
        ])
        .add_constraints([
            ((&x11 + &x21).leq(&one), ""),
            ((&x12 + &x22).leq(&one), ""),
            ((&y11 + &y21).leq(&one), ""),
            ((&y12 + &y22).leq(&one), ""),
        ])
        .add_constraints([
            ((&x11 + &x12).eq(&one), ""),
            ((&x21 + &x22).eq(&one), ""),
            ((&y11 + &y12).eq(&one), ""),
            ((&y21 + &y22).eq(&one), ""),
        ])
        .set_objective(Objective::new(x11.clone(), ObjectiveSense::Maximize))
        .build()
        .unwrap();

    let solver = super::ColloHighsSolver::new();

    let solution = solver
        .build_model(&problem)
        .solve()
        .expect("Solution should be found");

    let expected_solution_data = ConfigData::new().set_iter([
        ("x11", 1.0),
        ("x12", 0.0),
        ("x21", 0.0),
        ("x22", 1.0),
        ("y11", 0.0),
        ("y12", 1.0),
        ("y21", 1.0),
        ("y22", 0.0),
    ]);

    let expected_solution = problem
        .build_config(expected_solution_data)
        .expect("No variables should be missing");

    assert!(solution.into_inner() == expected_solution);
}

#[test]
fn collo_highs_infeasible() {
    let x11 = LinExpr::<String>::var("x11");
    let x12 = LinExpr::<String>::var("x12");
    let x21 = LinExpr::<String>::var("x21");
    let x22 = LinExpr::<String>::var("x22");

    let one = LinExpr::<String>::constant(1.0);

    let problem = ProblemBuilder::<String, String>::new()
        .set_variables([
            ("x11", Variable::binary()),
            ("x12", Variable::binary()),
            ("x21", Variable::binary()),
            ("x22", Variable::binary()),
        ])
        .add_constraints([
            ((&x11 + &x12).eq(&one), ""),
            ((&x21 + &x22).eq(&one), ""),
            ((&x11 + &x21).eq(&one), ""),
            ((&x12 + &x22).eq(&one), ""),
            ((&x11 + &x22).eq(&one), ""),
        ])
        .build()
        .unwrap();

    let solver = super::ColloHighsSolver::new();
    assert!(solver.build_model(&problem).solve().is_none());
}

#[test]
fn collo_highs_inverted_bounds_no_panic() {
    let problem = ProblemBuilder::<String, String>::new()
        .set_variables([("x", Variable::integer().min(5.0).max(2.0))])
        .set_objective(Objective::new(
            LinExpr::<String>::var("x"),
            ObjectiveSense::Minimize,
        ))
        .build()
        .unwrap();

    let solver = super::ColloHighsSolver::new();

    // 1. SolverModel::solve -> None
    assert!(solver.build_model(&problem).solve().is_none());

    // 2. TimeLimitSolverModel::solve_with_time_limit -> None, time_limit_reached = false
    let tl_sol = solver
        .build_model(&problem)
        .solve_with_time_limit(TimeLimit::seconds(NonZeroU32::new(5).unwrap()));
    assert!(tl_sol.config.is_none());
    assert!(!tl_sol.time_limit_reached);

    // 3. Controlled solve -> Infeasible, config = None, best_bound = None
    let ctrl_sol = solver
        .build_model(&problem)
        .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |_| {
            ControlResponse::continue_solving()
        });
    assert_eq!(ctrl_sol.status, ControlledSolveStatus::Infeasible);
    assert!(ctrl_sol.config.is_none());
    assert!(ctrl_sol.best_bound.is_none());

    // 4. WarmSolver::build_warm_model -> None (no panic)
    let hint = ConfigData::new().set("x", 3.0);
    assert!(solver.build_warm_model(&problem, &hint).solve().is_none());
}

#[test]
fn collo_highs_empty_model_feasible_and_infeasible() {
    let solver = super::ColloHighsSolver::new();

    // 0-variable feasible model with non-zero objective constant.
    let feasible_empty = ProblemBuilder::<String, String>::new()
        .add_constraint(
            LinExpr::<String>::constant(0.0).leq(&LinExpr::constant(1.0)),
            "trivially_true",
        )
        .set_objective(Objective::new(
            LinExpr::<String>::constant(42.5),
            ObjectiveSense::Minimize,
        ))
        .build()
        .unwrap();

    let sol = solver
        .build_model(&feasible_empty)
        .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |_| {
            ControlResponse::continue_solving()
        });
    assert_eq!(sol.status, ControlledSolveStatus::Optimal);
    let cfg = sol
        .config
        .expect("0-var feasible model should return config");
    assert!((cfg.eval() - 42.5).abs() < 1e-6);
    assert!((sol.best_bound.expect("expected best_bound") - 42.5).abs() < 1e-6);

    // 0-variable infeasible model: 1 <= 0.
    let infeasible_empty = ProblemBuilder::<String, String>::new()
        .add_constraint(
            LinExpr::<String>::constant(1.0).leq(&LinExpr::constant(0.0)),
            "contradiction",
        )
        .build()
        .unwrap();

    assert!(solver.build_model(&infeasible_empty).solve().is_none());
    let inf_sol = solver
        .build_model(&infeasible_empty)
        .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |_| {
            ControlResponse::continue_solving()
        });
    assert_eq!(inf_sol.status, ControlledSolveStatus::Infeasible);
    assert!(inf_sol.config.is_none());
    assert!(inf_sol.best_bound.is_none());
}

#[test]
fn collo_highs_pure_continuous_lp_min_and_max() {
    let solver = super::ColloHighsSolver::new();

    let x = LinExpr::<String>::var("x");
    let y = LinExpr::<String>::var("y");

    // Minimize 3*x + 2*y + 10.5 s.t. x + y >= 4, x in [0, 3], y in [0, 3]
    // Optimal: x = 1, y = 3 -> 3 + 6 + 10.5 = 19.5.
    let min_lp = ProblemBuilder::<String, String>::new()
        .set_variables([
            ("x", Variable::non_negative().max(3.0)),
            ("y", Variable::non_negative().max(3.0)),
        ])
        .add_constraint((&x + &y).geq(&LinExpr::constant(4.0)), "sum_ge_4")
        .set_objective(Objective::new(
            3.0 * &x + 2.0 * &y + LinExpr::constant(10.5),
            ObjectiveSense::Minimize,
        ))
        .build()
        .unwrap();

    let min_sol = solver
        .build_model(&min_lp)
        .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |_| {
            ControlResponse::continue_solving()
        });
    assert_eq!(min_sol.status, ControlledSolveStatus::Optimal);
    let min_cfg = min_sol.config.expect("expected min LP config");
    assert!((min_cfg.eval() - 19.5).abs() < 1e-6);
    assert!((min_sol.best_bound.unwrap() - 19.5).abs() < 1e-6);

    // Maximize 3*x + 2*y - 5.25 s.t. x + y <= 4, x in [0, 3], y in [0, 3]
    // Optimal: x = 3, y = 1 -> 9 + 2 - 5.25 = 5.75.
    let max_lp = ProblemBuilder::<String, String>::new()
        .set_variables([
            ("x", Variable::non_negative().max(3.0)),
            ("y", Variable::non_negative().max(3.0)),
        ])
        .add_constraint((&x + &y).leq(&LinExpr::constant(4.0)), "sum_le_4")
        .set_objective(Objective::new(
            3.0 * &x + 2.0 * &y + LinExpr::constant(-5.25),
            ObjectiveSense::Maximize,
        ))
        .build()
        .unwrap();

    let max_sol = solver
        .build_model(&max_lp)
        .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |_| {
            ControlResponse::continue_solving()
        });
    assert_eq!(max_sol.status, ControlledSolveStatus::Optimal);
    let max_cfg = max_sol.config.expect("expected max LP config");
    assert!((max_cfg.eval() - 5.75).abs() < 1e-6);
    assert!((max_sol.best_bound.unwrap() - 5.75).abs() < 1e-6);
}

#[test]
fn collo_highs_warm_start_full_partial_and_non_finite() {
    let x = LinExpr::<String>::var("x");
    let y = LinExpr::<String>::var("y");
    let one = LinExpr::<String>::constant(1.0);

    let problem = ProblemBuilder::<String, String>::new()
        .set_variables([("x", Variable::binary()), ("y", Variable::binary())])
        .add_constraint((&x + &y).leq(&one), "")
        .set_objective(Objective::new(&x + &y, ObjectiveSense::Maximize))
        .build()
        .unwrap();

    let solver = super::ColloHighsSolver::new();

    // Full hint
    let full_hint = ConfigData::new().set("x", 1.0).set("y", 0.0);
    let full_sol = solver
        .build_warm_model(&problem, &full_hint)
        .solve()
        .expect("Warm solve with full hint should find a solution");
    assert!((full_sol.eval() - 1.0).abs() < 1e-6);

    // Partial hint
    let partial_hint = ConfigData::new().set("x", 1.0);
    let partial_sol = solver
        .build_warm_model(&problem, &partial_hint)
        .solve()
        .expect("Warm solve with partial hint should find a solution");
    assert!((partial_sol.eval() - 1.0).abs() < 1e-6);

    // Non-finite hint must be silently ignored (best-effort WarmSolver contract)
    let non_finite_hint = ConfigData::new().set("x", f64::NAN).set("y", f64::INFINITY);
    let non_finite_sol = solver
        .build_warm_model(&problem, &non_finite_hint)
        .solve()
        .expect("Warm solve with non-finite hint should still solve");
    assert!((non_finite_sol.eval() - 1.0).abs() < 1e-6);
}

#[test]
fn collo_highs_callback_not_stopped_stop_on_first_incumbent_and_feasible_data() {
    let problem = multi_knapsack_problem();
    let solver = super::ColloHighsSolver::new();

    // 1. Not stopped: runs to completion and reports at least one feasible incumbent.
    let mut last_incumbent: Option<ConfigData<String>> = None;
    let mut fresh_events = 0usize;
    let full_res = solver
        .build_model(&problem)
        .solve_with_callback(|progress| {
            if progress.incumbent_is_fresh() {
                fresh_events += 1;
            }
            if let Some(config) = progress.incumbent_data() {
                last_incumbent = Some(config.clone());
            }
            true
        });

    assert!(!full_res.stopped_by_callback);
    let opt_cfg = full_res.config.expect("expected optimal solution");
    assert!(
        fresh_events >= 1,
        "expected at least one fresh incumbent event on 24-var multi-knapsack"
    );
    let incumbent = last_incumbent.expect("an incumbent ConfigData should be reported");
    let built_cfg = problem
        .build_config(incumbent)
        .expect("incumbent should build into the problem");
    assert!(
        built_cfg.is_feasible(),
        "reported incumbent must be feasible"
    );

    // 2. Stop on first incumbent.
    let stop_res = solver
        .build_model(&problem)
        .solve_with_callback(|progress| progress.incumbent_data().is_none());
    assert!(stop_res.stopped_by_callback);
    if let Some(cfg) = stop_res.config {
        assert!(cfg.eval() <= opt_cfg.eval() + 1e-6);
    }
}

#[test]
fn collo_highs_progress_initial_bounds_dual_none_freshness_and_primal_fallback() {
    let col_indices = two_col_indices();
    let obj_func = 3.0 * LinExpr::<String>::var("x")
        + 5.0 * LinExpr::<String>::var("y")
        + LinExpr::constant(10.0);

    // Initial best_bound respects optimization sense.
    let min_init = super::Progress::<String>::initial(ObjectiveSense::Minimize);
    assert_eq!(min_init.best_bound(), -f64::INFINITY);
    assert_eq!(min_init.best_objective(), None);
    assert!(!min_init.incumbent_is_fresh());

    let max_init = super::Progress::<String>::initial(ObjectiveSense::Maximize);
    assert_eq!(max_init.best_bound(), f64::INFINITY);

    let mut progress = min_init;

    // ImprovingSolution with finite dual_bound and primal_bound.
    let ev1 = collo_highs::HighsProgress {
        kind: collo_highs::ProgressKind::ImprovingSolution,
        dual_bound: Some(12.5),
        primal_bound: Some(18.0),
        node_count: 7,
        running_time_secs: 0.1,
        incumbent_is_fresh: true,
        solution: Some(vec![1.0, 1.0]),
    };
    progress.update_from(&ev1, &col_indices, &obj_func);
    assert_eq!(progress.best_bound(), 12.5);
    assert_eq!(progress.best_objective(), Some(18.0));
    assert_eq!(progress.incumbent_info().map(|i| i.objective), Some(18.0));
    assert_eq!(progress.nodes(), 7);
    assert_eq!(progress.solutions(), 1);
    assert!(progress.incumbent_is_fresh());
    assert_eq!(progress.incumbent_data().unwrap().get("x"), Some(1.0));
    assert_eq!(progress.incumbent_data().unwrap().get("y"), Some(1.0));

    // Interrupt with `dual_bound: None` must keep the previous `best_bound` and
    // clear `incumbent_is_fresh` while carrying `incumbent_data` forward.
    let ev2 = collo_highs::HighsProgress {
        kind: collo_highs::ProgressKind::Interrupt,
        dual_bound: None,
        primal_bound: Some(18.0),
        node_count: 42,
        running_time_secs: 0.2,
        incumbent_is_fresh: false,
        solution: None,
    };
    progress.update_from(&ev2, &col_indices, &obj_func);
    assert_eq!(progress.best_bound(), 12.5);
    assert_eq!(progress.nodes(), 42);
    assert_eq!(progress.solutions(), 1);
    assert!(!progress.incumbent_is_fresh());
    assert!(progress.incumbent_data().is_some());

    // ImprovingSolution with `primal_bound: None` falls back to evaluating
    // `obj_func` (including `obj_constant`): 3*2 + 5*0 + 10 = 16.0.
    let ev3 = collo_highs::HighsProgress {
        kind: collo_highs::ProgressKind::ImprovingSolution,
        dual_bound: Some(14.0),
        primal_bound: None,
        node_count: 55,
        running_time_secs: 0.3,
        incumbent_is_fresh: true,
        solution: Some(vec![2.0, 0.0]),
    };
    progress.update_from(&ev3, &col_indices, &obj_func);
    assert_eq!(progress.best_bound(), 14.0);
    assert_eq!(progress.best_objective(), Some(16.0));
    assert_eq!(progress.incumbent_info().map(|i| i.objective), Some(16.0));
    assert_eq!(progress.solutions(), 2);
    assert!(progress.incumbent_is_fresh());
    assert_eq!(progress.incumbent_data().unwrap().get("x"), Some(2.0));
    assert_eq!(progress.incumbent_data().unwrap().get("y"), Some(0.0));
}

#[test]
fn collo_highs_time_limit_none_and_reached() {
    // 1. TimeLimit::none() solves knapsack cleanly without reaching time limit.
    let small = knapsack_problem();
    let solver = super::ColloHighsSolver::new();
    let res_none = solver
        .build_model(&small)
        .solve_with_time_limit(TimeLimit::none());
    assert!(!res_none.time_limit_reached);
    assert!(res_none.config.is_some());

    // 2. Native HiGHS `time_limit_secs` reached on Market Split with heuristics off.
    let (hard, _opt_data, _subopt_data) = market_split_problem();
    let hard_solver = super::ColloHighsSolver::new().with_disable_heuristics(true);
    let res_limited = hard_solver
        .build_model(&hard)
        .solve_with_time_limit(TimeLimit::seconds(NonZeroU32::new(1).unwrap()));
    assert!(
        res_limited.time_limit_reached,
        "expected HiGHS native time_limit_secs to trigger on hard Market Split"
    );
}

#[test]
fn collo_highs_time_limits_none_and_not_reached() {
    let problem = knapsack_problem();
    let solver = super::ColloHighsSolver::new();

    let res_none = solver.build_model(&problem).solve_with_time_limits(
        TimeLimit::none(),
        TimeLimit::none(),
        |_| true,
    );
    assert_eq!(res_none.stopped, None);
    assert!(res_none.config.is_some());

    let large = TimeLimit::seconds(NonZeroU32::new(1000).unwrap());
    let res_large = solver
        .build_model(&problem)
        .solve_with_time_limits(large, large, |_| true);
    assert_eq!(res_large.stopped, None);
    assert!(res_large.config.is_some());
}

#[test]
fn solve_deadlines_global_only() {
    let mut deadlines = super::SolveDeadlines::new(Some(Duration::ZERO), None);
    assert_eq!(deadlines.check(false), Some(StopReason::TimeLimit));
}

#[test]
fn solve_deadlines_incumbent_only() {
    let mut deadlines = super::SolveDeadlines::new(None, Some(Duration::ZERO));
    assert_eq!(deadlines.check(false), None);
    assert_eq!(deadlines.check(false), None);
    assert_eq!(deadlines.check(true), Some(StopReason::IncumbentTimeLimit));
}

#[test]
fn solve_deadlines_global_wins() {
    let mut deadlines =
        super::SolveDeadlines::new(Some(Duration::ZERO), Some(Duration::from_secs(1000)));
    assert_eq!(deadlines.check(true), Some(StopReason::TimeLimit));

    let mut deadlines = super::SolveDeadlines::new(Some(Duration::ZERO), Some(Duration::ZERO));
    assert_eq!(deadlines.check(true), Some(StopReason::TimeLimit));
}

#[test]
fn solve_deadlines_no_limits() {
    let mut deadlines = super::SolveDeadlines::new(None, None);
    assert_eq!(deadlines.check(false), None);
    assert_eq!(deadlines.check(true), None);
    assert_eq!(deadlines.check(true), None);
}

#[test]
fn collo_highs_nonzero_obj_constant_agreement_min_and_max() {
    // 1. Minimize: obj = 2*a + 3*b + 4*c + 5*d + 6*e + 100.0
    //    s.t. 2*a + 3*b + 4*c + 5*d + 6*e >= 9 -> optimum = 109.0 (zero double-counting!)
    {
        let a = LinExpr::<String>::var("a");
        let b = LinExpr::<String>::var("b");
        let c = LinExpr::<String>::var("c");
        let d = LinExpr::<String>::var("d");
        let e = LinExpr::<String>::var("e");

        let sum = 2.0 * &a + 3.0 * &b + 4.0 * &c + 5.0 * &d + 6.0 * &e;
        let obj_expr = &sum + &LinExpr::<String>::constant(100.0);

        let problem = ProblemBuilder::<String, String>::new()
            .set_variables([
                ("a", Variable::binary()),
                ("b", Variable::binary()),
                ("c", Variable::binary()),
                ("d", Variable::binary()),
                ("e", Variable::binary()),
            ])
            .add_constraint(sum.geq(&LinExpr::constant(9.0)), "cover")
            .set_objective(Objective::new(obj_expr, ObjectiveSense::Minimize))
            .build()
            .unwrap();

        let solver = super::ColloHighsSolver::new();
        let mut observed_bounds = Vec::new();
        let mut observed_incumbent_pairs = Vec::new();

        let sol = solver
            .build_model(&problem)
            .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |progress| {
                let bound = progress.best_bound();
                if bound.is_finite() {
                    observed_bounds.push(bound);
                }
                if progress.incumbent_is_fresh()
                    && let Some(data) = progress.incumbent_data()
                {
                    let cfg = problem.build_config(data.clone()).unwrap();
                    let reported_obj = progress.best_objective().unwrap();
                    let info_obj = progress.incumbent_info().unwrap().objective;
                    assert!((reported_obj - info_obj).abs() < 1e-6);
                    observed_incumbent_pairs.push((reported_obj, cfg.eval()));
                }
                ControlResponse::continue_solving()
            });

        assert_eq!(sol.status, ControlledSolveStatus::Optimal);
        let cfg = sol.config.expect("expected optimal minimize solution");
        let opt_eval = cfg.eval();
        assert!(
            (opt_eval - 109.0).abs() < 1e-6,
            "expected 109.0, got {opt_eval}"
        );

        let final_bound = sol.best_bound.expect("expected finite final best_bound");
        assert!(
            (final_bound - opt_eval).abs() < 1e-6,
            "final best_bound {final_bound} must match eval {opt_eval}"
        );
        for bound in observed_bounds {
            assert!(
                bound <= opt_eval + 1e-6,
                "minimize bound {bound} exceeded optimum {opt_eval}"
            );
        }
        for (reported, evaluated) in observed_incumbent_pairs {
            assert!(
                (reported - evaluated).abs() < 1e-6,
                "reported incumbent obj {reported} must match FeasibleConfig::eval {evaluated}"
            );
        }
    }

    // 2. Maximize: obj = 3*a + 4*b + 5*c + 6*d + 7*e - 50.0
    //    s.t. 2*a + 3*b + 4*c + 5*d + 6*e <= 10 -> optimum = 13 - 50 = -37.0.
    {
        let a = LinExpr::<String>::var("a");
        let b = LinExpr::<String>::var("b");
        let c = LinExpr::<String>::var("c");
        let d = LinExpr::<String>::var("d");
        let e = LinExpr::<String>::var("e");

        let weight = 2.0 * &a + 3.0 * &b + 4.0 * &c + 5.0 * &d + 6.0 * &e;
        let value = 3.0 * &a
            + 4.0 * &b
            + 5.0 * &c
            + 6.0 * &d
            + 7.0 * &e
            + LinExpr::<String>::constant(-50.0);

        let problem = ProblemBuilder::<String, String>::new()
            .set_variables([
                ("a", Variable::binary()),
                ("b", Variable::binary()),
                ("c", Variable::binary()),
                ("d", Variable::binary()),
                ("e", Variable::binary()),
            ])
            .add_constraint(weight.leq(&LinExpr::constant(10.0)), "cap")
            .set_objective(Objective::new(value, ObjectiveSense::Maximize))
            .build()
            .unwrap();

        let solver = super::ColloHighsSolver::new();
        let mut observed_bounds = Vec::new();
        let mut observed_incumbent_pairs = Vec::new();

        let sol = solver
            .build_model(&problem)
            .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |progress| {
                let bound = progress.best_bound();
                if bound.is_finite() {
                    observed_bounds.push(bound);
                }
                if progress.incumbent_is_fresh()
                    && let Some(data) = progress.incumbent_data()
                {
                    let cfg = problem.build_config(data.clone()).unwrap();
                    let reported_obj = progress.best_objective().unwrap();
                    let info_obj = progress.incumbent_info().unwrap().objective;
                    assert!((reported_obj - info_obj).abs() < 1e-6);
                    observed_incumbent_pairs.push((reported_obj, cfg.eval()));
                }
                ControlResponse::continue_solving()
            });

        assert_eq!(sol.status, ControlledSolveStatus::Optimal);
        let cfg = sol.config.expect("expected optimal maximize solution");
        let opt_eval = cfg.eval();
        assert!(
            (opt_eval - (-37.0)).abs() < 1e-6,
            "expected -37.0, got {opt_eval}"
        );

        let final_bound = sol.best_bound.expect("expected finite final best_bound");
        assert!(
            (final_bound - opt_eval).abs() < 1e-6,
            "final best_bound {final_bound} must match eval {opt_eval}"
        );
        for bound in observed_bounds {
            assert!(
                bound >= opt_eval - 1e-6,
                "maximize bound {bound} dropped below optimum {opt_eval}"
            );
        }
        for (reported, evaluated) in observed_incumbent_pairs {
            assert!(
                (reported - evaluated).abs() < 1e-6,
                "reported incumbent obj {reported} must match FeasibleConfig::eval {evaluated}"
            );
        }
    }
}

#[test]
fn collo_highs_map_highs_status_exhaustive_and_unbounded_lp() {
    use collo_highs::{HighsStatus, StopReason as HStop};

    assert_eq!(
        super::map_highs_status(HighsStatus::Optimal, false, None),
        ControlledSolveStatus::Optimal
    );
    assert!(!super::status_forbids_primal(HighsStatus::Optimal));

    assert_eq!(
        super::map_highs_status(HighsStatus::Infeasible, false, None),
        ControlledSolveStatus::Infeasible
    );
    assert!(super::status_forbids_primal(HighsStatus::Infeasible));

    assert_eq!(
        super::map_highs_status(HighsStatus::Stopped(HStop::TimeLimit), false, None),
        ControlledSolveStatus::Stopped(StopReason::TimeLimit)
    );
    assert!(!super::status_forbids_primal(HighsStatus::Stopped(
        HStop::TimeLimit
    )));

    // UserInterrupt priority: callback_stopped > limit_stop > Callback.
    assert_eq!(
        super::map_highs_status(
            HighsStatus::Stopped(HStop::UserInterrupt),
            true,
            Some(StopReason::IncumbentTimeLimit)
        ),
        ControlledSolveStatus::Stopped(StopReason::Callback)
    );
    assert_eq!(
        super::map_highs_status(
            HighsStatus::Stopped(HStop::UserInterrupt),
            false,
            Some(StopReason::IncumbentTimeLimit)
        ),
        ControlledSolveStatus::Stopped(StopReason::IncumbentTimeLimit)
    );
    assert_eq!(
        super::map_highs_status(HighsStatus::Stopped(HStop::UserInterrupt), false, None),
        ControlledSolveStatus::Stopped(StopReason::Callback)
    );
    assert!(!super::status_forbids_primal(HighsStatus::Stopped(
        HStop::UserInterrupt
    )));

    for reason in [
        HStop::IterationLimit,
        HStop::SolutionLimit,
        HStop::ObjectiveBound,
        HStop::ObjectiveTarget,
    ] {
        assert_eq!(
            super::map_highs_status(HighsStatus::Stopped(reason), false, None),
            ControlledSolveStatus::Stopped(StopReason::Callback)
        );
        assert!(!super::status_forbids_primal(HighsStatus::Stopped(reason)));
    }

    for reason in [
        HStop::MemoryLimit,
        HStop::Unbounded,
        HStop::UnboundedOrInfeasible,
        HStop::Other(999),
    ] {
        assert_eq!(
            super::map_highs_status(HighsStatus::Stopped(reason), false, None),
            ControlledSolveStatus::Error
        );
        assert!(super::status_forbids_primal(HighsStatus::Stopped(reason)));
    }

    assert_eq!(
        super::map_highs_status(HighsStatus::Error, false, None),
        ControlledSolveStatus::Error
    );
    assert!(super::status_forbids_primal(HighsStatus::Error));

    // Unbounded continuous LP: maximize x s.t. x >= 0.
    let unbounded_lp = ProblemBuilder::<String, String>::new()
        .set_variables([("x", Variable::non_negative())])
        .set_objective(Objective::new(
            LinExpr::<String>::var("x"),
            ObjectiveSense::Maximize,
        ))
        .build()
        .unwrap();

    let solver = super::ColloHighsSolver::new();
    assert!(solver.build_model(&unbounded_lp).solve().is_none());

    let ctrl_sol = solver
        .build_model(&unbounded_lp)
        .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |_| {
            ControlResponse::continue_solving()
        });
    assert_eq!(ctrl_sol.status, ControlledSolveStatus::Error);
    assert!(ctrl_sol.config.is_none());
    assert!(ctrl_sol.best_bound.is_none());
}

#[test]
fn collo_highs_controlled_solve_live_injection_and_statuses() {
    let (problem, opt_data, subopt_data) = market_split_problem();

    let opt_cfg = problem
        .build_config(opt_data.clone())
        .expect("opt_data should cover all variables")
        .into_feasible()
        .expect("opt_data should be feasible");
    let expected_opt = opt_cfg.eval();
    assert!((expected_opt - 25.0).abs() < 1e-6);

    let solver = super::ColloHighsSolver::new().with_disable_heuristics(true);

    // 1. Verify map_config_data_to_cols remaps accurately according to col_indices.
    let built = solver.build_warm_model(&problem, &subopt_data);
    let mapped = super::map_config_data_to_cols(&opt_data, &built.col_indices, built.num_cols);
    assert_eq!(mapped.len(), 35 + 2 * 5);
    for (name, &col) in &built.col_indices {
        assert_eq!(Some(mapped[col]), opt_data.get(name.clone()));
    }

    // 2. Baseline control run WITHOUT injection stopped at 20 nodes: prove
    //    HiGHS (with heuristics off) has NOT reached `expected_opt` (25.0)
    //    within this budget.
    let mut control_best = f64::INFINITY;
    let control_sol = solver
        .build_warm_model(&problem, &subopt_data)
        .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |progress| {
            if let Some(obj) = progress.best_objective() {
                control_best = control_best.min(obj);
            }
            if progress.nodes() >= 20 {
                return ControlResponse::stop();
            }
            ControlResponse::continue_solving()
        });
    assert_eq!(
        control_sol.status,
        ControlledSolveStatus::Stopped(StopReason::Callback),
        "control solve should stop at node 20 before proving optimal"
    );
    let baseline_obj = control_sol
        .config
        .as_ref()
        .map(|c| c.eval())
        .unwrap_or(f64::INFINITY)
        .min(control_best);
    assert!(
        baseline_obj > expected_opt + 1.0,
        "baseline solve should stay strictly above expected_opt {expected_opt} within 20 nodes \
         (got baseline_obj={baseline_obj})"
    );

    // 3. Live injection through ControlResponse::inject_and_continue: inject
    //    `opt_data` on `nodes() >= 5`. Note that HiGHS's anti-echo suppresses
    //    `ImprovingSolution` for user-injected solutions, so acceptance is
    //    verified directly by HiGHS closing the gap to 0 and proving Optimal
    //    with `eval() == 25.0` and `best_bound == Some(25.0)`.
    let mut injected = false;
    let sol = built.solve_with_time_limits_and_control(
        TimeLimit::none(),
        TimeLimit::none(),
        |progress| {
            if !injected && progress.nodes() >= 5 {
                injected = true;
                return ControlResponse::inject_and_continue(opt_data.clone());
            }
            if progress.nodes() >= 500 {
                return ControlResponse::stop();
            }
            ControlResponse::continue_solving()
        },
    );
    assert!(injected, "expected live injection to trigger at nodes >= 5");
    assert_eq!(
        sol.status,
        ControlledSolveStatus::Optimal,
        "expected HiGHS to prove Optimal immediately after live injection"
    );
    let final_cfg = sol
        .config
        .expect("expected feasible config after live injection");
    assert!(
        (final_cfg.eval() - expected_opt).abs() < 1e-5,
        "expected final eval == {expected_opt}, got {}",
        final_cfg.eval()
    );
    assert!(
        (sol.best_bound.expect("expected final best_bound") - expected_opt).abs() < 1e-5,
        "expected final best_bound == {expected_opt}, got {:?}",
        sol.best_bound
    );

    // 4. Immediate callback stop -> strictly Stopped(StopReason::Callback).
    let stopped_sol = solver
        .build_model(&problem)
        .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |_| {
            ControlResponse::stop()
        });
    assert_eq!(
        stopped_sol.status,
        ControlledSolveStatus::Stopped(StopReason::Callback)
    );

    // 5. Optimal solve -> ControlledSolveStatus::Optimal + matching best_bound.
    let small = knapsack_problem();
    let opt_sol = super::ColloHighsSolver::new()
        .build_model(&small)
        .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |_| {
            ControlResponse::continue_solving()
        });
    assert_eq!(opt_sol.status, ControlledSolveStatus::Optimal);
    let small_cfg = opt_sol.config.expect("expected optimal config");
    assert!((opt_sol.best_bound.expect("expected final bound") - small_cfg.eval()).abs() < 1e-5);

    // 6. Infeasible problem -> ControlledSolveStatus::Infeasible, no config, no bound.
    let a = LinExpr::<String>::var("a");
    let b = LinExpr::<String>::var("b");
    let infeasible_problem = ProblemBuilder::<String, String>::new()
        .set_variables([("a", Variable::binary()), ("b", Variable::binary())])
        .add_constraint((&a + &b).leq(&LinExpr::constant(0.0)), "sum_zero")
        .add_constraint((&a + &b).geq(&LinExpr::constant(1.0)), "sum_one")
        .build()
        .unwrap();
    let inf_sol = super::ColloHighsSolver::new()
        .build_model(&infeasible_problem)
        .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |_| {
            ControlResponse::continue_solving()
        });
    assert_eq!(inf_sol.status, ControlledSolveStatus::Infeasible);
    assert!(inf_sol.config.is_none());
    assert!(inf_sol.best_bound.is_none());
}
