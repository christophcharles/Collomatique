#[test]
fn collo_cbc() {
    use crate::{ConfigData, LinExpr, Objective, ObjectiveSense, ProblemBuilder, Variable};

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

    let solver = super::ColloCbcSolver::new();

    use crate::solvers::{Solver, SolverModel};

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
fn collo_cbc_impossible() {
    use crate::{LinExpr, ProblemBuilder, Variable};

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

    let solver = super::ColloCbcSolver::new();

    use crate::solvers::{Solver, SolverModel};

    let solution = solver.build_model(&problem).solve();

    assert!(solution.is_none());
}

#[test]
fn collo_cbc_warm_start() {
    use crate::{ConfigData, LinExpr, Objective, ObjectiveSense, ProblemBuilder, Variable};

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

    let hint = ConfigData::new().set_iter([
        ("x11", 1.0),
        ("x12", 0.0),
        ("x21", 0.0),
        ("x22", 1.0),
        ("y11", 0.0),
        ("y12", 1.0),
        ("y21", 1.0),
        ("y22", 0.0),
    ]);

    let solver = super::ColloCbcSolver::new();

    use crate::solvers::{Solver, SolverModel, WarmSolver};

    let cold_solution = solver
        .build_model(&problem)
        .solve()
        .expect("Cold solve should find a solution");

    let warm_solution = solver
        .build_warm_model(&problem, &hint)
        .solve()
        .expect("Warm solve should find a solution");

    assert!(cold_solution.into_inner() == warm_solution.into_inner());
}

#[test]
fn collo_cbc_warm_start_partial_hint() {
    use crate::{ConfigData, LinExpr, Objective, ObjectiveSense, ProblemBuilder, Variable};

    let x = LinExpr::<String>::var("x");
    let y = LinExpr::<String>::var("y");
    let one = LinExpr::<String>::constant(1.0);

    let problem = ProblemBuilder::<String, String>::new()
        .set_variables([("x", Variable::binary()), ("y", Variable::binary())])
        .add_constraint((&x + &y).leq(&one), "")
        .set_objective(Objective::new(&x + &y, ObjectiveSense::Maximize))
        .build()
        .unwrap();

    let partial_hint = ConfigData::new().set("x", 1.0);

    let solver = super::ColloCbcSolver::new();

    use crate::solvers::{SolverModel, WarmSolver};

    let solution = solver
        .build_warm_model(&problem, &partial_hint)
        .solve()
        .expect("Warm solve with partial hint should find a solution");

    assert_eq!(solution.eval(), 1.0);
}

#[test]
fn collo_cbc_callback_not_stopped() {
    use crate::{LinExpr, Objective, ObjectiveSense, ProblemBuilder, Variable};

    let x = LinExpr::<String>::var("x");
    let y = LinExpr::<String>::var("y");
    let one = LinExpr::<String>::constant(1.0);

    let problem = ProblemBuilder::<String, String>::new()
        .set_variables([("x", Variable::binary()), ("y", Variable::binary())])
        .add_constraint((&x + &y).leq(&one), "")
        .set_objective(Objective::new(&x + &y, ObjectiveSense::Maximize))
        .build()
        .unwrap();

    let solver = super::ColloCbcSolver::new();

    use crate::solvers::{CallbackSolverModel, Solver};

    let result = solver.build_model(&problem).solve_with_callback(|_| true);

    assert!(!result.stopped_by_callback);
    assert!(result.config.is_some());
    assert_eq!(result.config.unwrap().eval(), 1.0);
}

#[test]
fn collo_cbc_callback_incumbent_data_is_feasible() {
    use crate::ConfigData;
    use crate::solvers::{CallbackSolverModel, ProgressIncumbentData, Solver};

    let problem = knapsack_problem();
    let solver = super::ColloCbcSolver::new();

    let mut last_incumbent: Option<ConfigData<String>> = None;
    let result = solver
        .build_model(&problem)
        .solve_with_callback(|progress| {
            if let Some(config) = progress.incumbent_data() {
                last_incumbent = Some(config.clone());
            }
            true
        });

    assert!(!result.stopped_by_callback);
    assert!(result.config.is_some());

    let incumbent = last_incumbent.expect("an incumbent ConfigData should be reported");

    // The reported incumbent must build into the problem (i.e. cover exactly the
    // problem's variables) and satisfy every hard constraint.
    let config = problem
        .build_config(incumbent)
        .expect("incumbent should build into the problem");
    assert!(config.is_feasible(), "reported incumbent must be feasible");
}

/// Small knapsack: maximize value subject to a weight cap, so CBC actually
/// runs a search (and reports incumbents) instead of settling at presolve.
fn knapsack_problem() -> crate::Problem<String, String> {
    use crate::{LinExpr, Objective, ObjectiveSense, ProblemBuilder, Variable};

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

/// A `Progress` in its initial state, as `solve_with_callback` builds it.
fn fresh_progress() -> super::Progress<String> {
    super::Progress {
        best_objective: None,
        best_bound: -f64::INFINITY,
        nodes: 0,
        solutions: 0,
        incumbent: None,
        incumbent_config: None,
        incumbent_is_fresh: false,
    }
}

/// A solution event carrying a reconstructed incumbent over two columns.
fn reconstructed_event(objective: f64, solution: Vec<f64>) -> collo_cbc::Progress {
    collo_cbc::Progress {
        event_type: collo_cbc::EventType::Solution,
        best_bound: -12.5,
        node_count: 42,
        solutions_found: 3,
        incumbent: collo_cbc::IncumbentEvent::Reconstructed {
            objective,
            solution,
        },
    }
}

/// Two columns, `x` at 0 and `y` at 1.
fn two_col_indices() -> std::collections::HashMap<String, usize> {
    [("x".to_string(), 0usize), ("y".to_string(), 1usize)]
        .into_iter()
        .collect()
}

#[test]
fn collo_cbc_progress_tick_carries_state_forward() {
    use crate::solvers::{
        ProgressBounds, ProgressIncumbentData, ProgressIncumbentInfo, ProgressStats,
    };

    let col_indices = two_col_indices();
    let mut progress = fresh_progress();

    // A real event from the model CBC is searching: it sets everything.
    progress.update_from(
        &reconstructed_event(-10.0, vec![1.0, 0.0]),
        &col_indices,
        0.0,
    );

    // A tick from a nested heuristic sub-MIP. Its numeric fields are zero
    // placeholders, not measurements — reading them would report a bound of 0,
    // no nodes and no solutions, which is worse than reporting nothing.
    progress.update_from(
        &collo_cbc::Progress {
            event_type: collo_cbc::EventType::Tick,
            best_bound: 0.0,
            node_count: 0,
            solutions_found: 0,
            incumbent: collo_cbc::IncumbentEvent::None,
        },
        &col_indices,
        0.0,
    );

    assert_eq!(progress.best_bound(), -12.5);
    assert_eq!(progress.nodes(), 42);
    assert_eq!(progress.solutions(), 3);
    assert_eq!(progress.best_objective(), Some(-10.0));
    assert_eq!(
        progress.incumbent_info().map(|info| info.objective),
        Some(-10.0)
    );

    let config = progress
        .incumbent_data()
        .expect("the incumbent must survive a tick");
    assert_eq!(config.get("x"), Some(1.0));
    assert_eq!(config.get("y"), Some(0.0));

    // It survives, but it is not new — a consumer that skips events must not
    // read the surviving incumbent as one it has to report again.
    assert!(!progress.incumbent_is_fresh());
}

#[test]
fn collo_cbc_progress_incumbent_is_fresh_only_on_its_own_event() {
    use crate::solvers::{ProgressIncumbentData, ProgressStats};

    let col_indices = two_col_indices();
    let mut progress = fresh_progress();

    // Before anything at all.
    assert!(!progress.incumbent_is_fresh());

    // The event that brings an incumbent.
    progress.update_from(
        &reconstructed_event(-10.0, vec![1.0, 0.0]),
        &col_indices,
        0.0,
    );
    assert!(progress.incumbent_is_fresh());

    // An ordinary tree-status event afterwards. `incumbent_data` keeps handing
    // the incumbent out — that is its job — but this event did not bring it.
    progress.update_from(
        &collo_cbc::Progress {
            event_type: collo_cbc::EventType::TreeStatus,
            best_bound: -11.0,
            node_count: 90,
            solutions_found: 3,
            incumbent: collo_cbc::IncumbentEvent::None,
        },
        &col_indices,
        0.0,
    );
    assert_eq!(progress.nodes(), 90);
    assert!(progress.incumbent_data().is_some());
    assert!(!progress.incumbent_is_fresh());

    // A second, better incumbent is fresh again.
    progress.update_from(
        &reconstructed_event(-20.0, vec![0.0, 1.0]),
        &col_indices,
        0.0,
    );
    assert!(progress.incumbent_is_fresh());

    // An incumbent that could not be mapped back is not a fresh one: there is
    // nothing new to report.
    progress.update_from(
        &collo_cbc::Progress {
            event_type: collo_cbc::EventType::Solution,
            best_bound: -11.0,
            node_count: 95,
            solutions_found: 4,
            incumbent: collo_cbc::IncumbentEvent::ReconstructionFailed,
        },
        &col_indices,
        0.0,
    );
    assert!(!progress.incumbent_is_fresh());
}

#[test]
fn collo_cbc_progress_failed_reconstruction_keeps_the_last_incumbent() {
    use crate::solvers::{ProgressBounds, ProgressIncumbentData, ProgressStats};

    let col_indices = two_col_indices();
    let mut progress = fresh_progress();

    progress.update_from(
        &reconstructed_event(-10.0, vec![1.0, 0.0]),
        &col_indices,
        0.0,
    );

    // An incumbent from a restarted search: it cannot be mapped back, so it is
    // skipped. Unlike a tick, the event's own bound and counts are real and
    // must be applied.
    progress.update_from(
        &collo_cbc::Progress {
            event_type: collo_cbc::EventType::Solution,
            best_bound: -12.0,
            node_count: 57,
            solutions_found: 4,
            incumbent: collo_cbc::IncumbentEvent::ReconstructionFailed,
        },
        &col_indices,
        0.0,
    );

    assert_eq!(progress.best_bound(), -12.0);
    assert_eq!(progress.nodes(), 57);
    assert_eq!(progress.solutions(), 4);

    // The last incumbent we could actually map is still the one on offer.
    assert_eq!(progress.best_objective(), Some(-10.0));
    let config = progress
        .incumbent_data()
        .expect("a failed reconstruction must not drop the last good incumbent");
    assert_eq!(config.get("x"), Some(1.0));
}

#[test]
fn collo_cbc_time_limits_none() {
    use crate::solvers::{IncumbentTimeLimitSolverModel, Solver};
    use collomatique_time::TimeLimit;

    let problem = knapsack_problem();
    let solver = super::ColloCbcSolver::new();

    let result = solver.build_model(&problem).solve_with_time_limits(
        TimeLimit::none(),
        TimeLimit::none(),
        |_| true,
    );

    assert_eq!(result.stopped, None);
    assert!(result.config.is_some());
}

#[test]
fn collo_cbc_time_limits_not_reached() {
    use crate::solvers::{IncumbentTimeLimitSolverModel, Solver};
    use collomatique_time::TimeLimit;
    use std::num::NonZeroU32;

    let problem = knapsack_problem();
    let solver = super::ColloCbcSolver::new();

    // Both limits are far beyond what this tiny problem needs, so neither of
    // them may cut the solve short.
    let large = TimeLimit::seconds(NonZeroU32::new(1000).unwrap());
    let result = solver
        .build_model(&problem)
        .solve_with_time_limits(large, large, |_| true);

    assert_eq!(result.stopped, None);
    assert!(result.config.is_some());
}

#[test]
fn solve_deadlines_global_only() {
    use crate::solvers::StopReason;
    use std::time::Duration;

    let mut deadlines = super::SolveDeadlines::new(Some(Duration::ZERO), None);

    // The global deadline does not wait for an incumbent.
    assert_eq!(deadlines.check(false), Some(StopReason::TimeLimit));
}

#[test]
fn solve_deadlines_incumbent_only() {
    use crate::solvers::StopReason;
    use std::time::Duration;

    let mut deadlines = super::SolveDeadlines::new(None, Some(Duration::ZERO));

    // Nothing happens before the first incumbent, however long we wait.
    assert_eq!(deadlines.check(false), None);
    assert_eq!(deadlines.check(false), None);

    // The deadline is armed by the first incumbent — and here it has already
    // passed by the time it is armed.
    assert_eq!(deadlines.check(true), Some(StopReason::IncumbentTimeLimit));
}

#[test]
fn solve_deadlines_global_wins() {
    use crate::solvers::StopReason;
    use std::time::Duration;

    // The incumbent limit is set, but it is the global one that has run out.
    let mut deadlines =
        super::SolveDeadlines::new(Some(Duration::ZERO), Some(Duration::from_secs(1000)));
    assert_eq!(deadlines.check(true), Some(StopReason::TimeLimit));

    // Both have run out: the global one is what ends the solve, since it ends it
    // whatever the incumbent limit says.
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
fn collo_cbc_progress_applies_obj_constant_and_preserves_sentinels() {
    use crate::solvers::{ProgressBounds, ProgressIncumbentInfo};

    let col_indices = two_col_indices();
    let mut progress = fresh_progress();
    let obj_constant = 100.5;

    // Normal finite bound and objective must both be shifted by `obj_constant`.
    progress.update_from(
        &reconstructed_event(-10.0, vec![1.0, 0.0]),
        &col_indices,
        obj_constant,
    );
    assert_eq!(progress.best_bound(), -12.5 + obj_constant);
    assert_eq!(progress.best_objective(), Some(-10.0 + obj_constant));
    assert_eq!(
        progress.incumbent_info().map(|info| info.objective),
        Some(-10.0 + obj_constant)
    );

    // Sentinel bounds (`±1e50`, `±INFINITY`, `NaN`) must NOT be shifted and
    // must be filtered out by `finite_non_sentinel_bound`.
    for sentinel in [1e50, -1e50, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            super::finite_non_sentinel_bound(sentinel, obj_constant),
            None
        );
        progress.update_from(
            &collo_cbc::Progress {
                event_type: collo_cbc::EventType::TreeStatus,
                best_bound: sentinel,
                node_count: 10,
                solutions_found: 1,
                incumbent: collo_cbc::IncumbentEvent::None,
            },
            &col_indices,
            obj_constant,
        );
        assert_eq!(progress.best_bound(), sentinel);
    }
    assert_eq!(
        super::finite_non_sentinel_bound(f64::NAN, obj_constant),
        None
    );
    assert_eq!(
        super::finite_non_sentinel_bound(25.0, obj_constant),
        Some(25.0 + obj_constant)
    );
}

#[test]
fn collo_cbc_nonzero_obj_constant_agreement_min_and_max() {
    use crate::solvers::{
        ControlResponse, ControlledSolveStatus, ProgressBounds, ProgressIncumbentData,
        ProgressIncumbentInfo, Solver,
    };
    use crate::{LinExpr, Objective, ObjectiveSense, ProblemBuilder, Variable};
    use collomatique_time::TimeLimit;

    // 1. Minimize: obj = 2*a + 3*b + 4*c + 5*d + 6*e + 100.0
    //    s.t. 2*a + 3*b + 4*c + 5*d + 6*e >= 9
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

        let solver = super::ColloCbcSolver::new();
        let mut observed_bounds = Vec::new();
        let mut observed_incumbent_pairs = Vec::new();

        let sol = solver
            .build_model(&problem)
            .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |progress| {
                let bound = progress.best_bound();
                if bound.is_finite() && bound.abs() < super::CBC_BOUND_SENTINEL {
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
    //    s.t. 2*a + 3*b + 4*c + 5*d + 6*e <= 10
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

        let solver = super::ColloCbcSolver::new();
        let mut observed_bounds = Vec::new();
        let mut observed_incumbent_pairs = Vec::new();

        let sol = solver
            .build_model(&problem)
            .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |progress| {
                let bound = progress.best_bound();
                if bound.is_finite() && bound.abs() < super::CBC_BOUND_SENTINEL {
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
        // Best subset of weight <= 10 is {a, b, d} (w=10, v=13) -> 13 - 50 = -37.0.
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
fn collo_cbc_controlled_solve_remaps_injected_config_data_and_statuses() {
    use crate::solvers::{
        ControlResponse, ControlledSolveStatus, ProgressBounds, ProgressStats, Solver, StopReason,
        WarmSolver,
    };
    use crate::{ConfigData, LinExpr, Objective, ObjectiveSense, ProblemBuilder, Variable};
    use collomatique_time::TimeLimit;

    // Build a 35-binary, 5-row Market Split problem (Cornuejols & Dawande):
    //   minimize sum_k (s_plus_k + s_minus_k) + 25.0
    //   s.t.     sum_i a_{k,i} x_i + s_minus_k - s_plus_k == target_k  (k = 0..5)
    //            x0 == 1 (fixed), x1 == x2 (doubleton), x3 + x4 <= 1, x5 + x6 <= 1.
    // With 5 independent pseudo-random 4-digit rows and 35 binaries, the LP
    // relaxation achieves slack 0 with fractional x_i ~ 0.5 while the integer
    // 0-slack subset `opt_data` is a unique needle in a haystack (~2^35 subsets
    // across a ~10^25 5D box). Default CBC heuristics cannot stumble upon it
    // within 20 nodes (regardless of HashMap column order), whereas injecting
    // `opt_data` via `ControlResponse::inject_and_continue` drops the objective
    // straight to 25.0 within `<= inject_node + 2` nodes.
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

    // Constructed exact 0-slack subset respecting x0 = 1, x1 == x2,
    // x3 + x4 <= 1, x5 + x6 <= 1.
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
    let opt_cfg = problem
        .build_config(opt_data.clone())
        .expect("opt_data should cover all variables")
        .into_feasible()
        .expect("opt_data should be feasible");
    let expected_opt = opt_cfg.eval();
    assert!((expected_opt - 25.0).abs() < 1e-6);

    // Suboptimal feasible warm start: only x0 = 1, slacks absorb the gap.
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

    let solver = super::ColloCbcSolver::new();

    // 1. Verify map_config_data_to_cols remaps accurately according to col_indices.
    let built = solver.build_warm_model(&problem, &subopt_data);
    let mapped = super::map_config_data_to_cols(&opt_data, &built.col_indices, built.num_cols);
    assert_eq!(mapped.len(), n + 2 * m);
    for (name, &col) in &built.col_indices {
        assert_eq!(Some(mapped[col]), opt_data.get(name.clone()));
    }

    // 2. Baseline control run WITHOUT injection stopped at 20 nodes: prove
    //    default CBC has NOT reached `expected_opt` (25.0) within this budget.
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
    assert!(
        control_best > expected_opt + 1.0,
        "control solve should stay strictly above expected_opt {expected_opt} within 20 nodes \
         (got control_best={control_best})"
    );

    // 3. Live injection through ControlResponse::inject_and_continue: inject
    //    `opt_data` at node >= 5 and assert immediate acceptance within
    //    `<= inject_node + 2` nodes (non-vacuous proof that `col_indices`
    //    remapping fed a valid improving incumbent into CBC).
    let mut inject_node: Option<u64> = None;
    let mut accept_node: Option<u64> = None;
    let sol = built.solve_with_time_limits_and_control(
        TimeLimit::none(),
        TimeLimit::none(),
        |progress| {
            if inject_node.is_some()
                && accept_node.is_none()
                && let Some(obj) = progress.best_objective()
                && (obj - expected_opt).abs() < 1e-4
            {
                accept_node = Some(progress.nodes());
            }
            if inject_node.is_none() && progress.nodes() >= 5 {
                inject_node = Some(progress.nodes());
                return ControlResponse::inject_and_continue(opt_data.clone());
            }
            if let Some(inj) = inject_node
                && progress.nodes() >= inj + 5
            {
                return ControlResponse::stop();
            }
            ControlResponse::continue_solving()
        },
    );
    let inj = inject_node.expect("expected live injection to trigger");
    let acc = accept_node.expect("expected remapped ConfigData incumbent to be accepted");
    assert!(
        acc <= inj + 2,
        "expected immediate acceptance after ConfigData injection (inject_node={inj}, accept_node={acc})"
    );
    let final_cfg = sol
        .config
        .expect("expected feasible config after injection");
    assert!(
        (final_cfg.eval() - expected_opt).abs() < 1e-5,
        "expected final eval == {expected_opt}, got {}",
        final_cfg.eval()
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
    let opt_sol = solver
        .build_model(&small)
        .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |_| {
            ControlResponse::continue_solving()
        });
    assert_eq!(opt_sol.status, ControlledSolveStatus::Optimal);
    let small_cfg = opt_sol.config.expect("expected optimal config");
    assert!((opt_sol.best_bound.expect("expected final bound") - small_cfg.eval()).abs() < 1e-5);

    // 6. Infeasible problem -> ControlledSolveStatus::Infeasible, no config.
    let a = LinExpr::<String>::var("a");
    let b = LinExpr::<String>::var("b");
    let infeasible_problem = ProblemBuilder::<String, String>::new()
        .set_variables([("a", Variable::binary()), ("b", Variable::binary())])
        .add_constraint((&a + &b).leq(&LinExpr::constant(0.0)), "sum_zero")
        .add_constraint((&a + &b).geq(&LinExpr::constant(1.0)), "sum_one")
        .build()
        .unwrap();
    let inf_sol = solver
        .build_model(&infeasible_problem)
        .solve_with_time_limits_and_control(TimeLimit::none(), TimeLimit::none(), |_| {
            ControlResponse::continue_solving()
        });
    assert_eq!(inf_sol.status, ControlledSolveStatus::Infeasible);
    assert!(inf_sol.config.is_none());
}
