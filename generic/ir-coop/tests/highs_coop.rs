//! In-process HiGHS cooperative integration tests for `collomatique-ir-coop`.
//!
//! Every test deliberately passes a bogus nonexistent [`EngineExe`] to guarantee
//! that selecting [`ExactBackend::Highs`] executes strictly in-process without
//! ever inspecting or spawning an external subprocess.

use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use collomatique_ir_coop::{
    CooperativeConfig, CooperativeEvent, EngineExe, EngineMode, EngineSlotPlan, ExactBackend,
    ExactPhase, ExactTelemetry, solve_ir_cooperative, solve_ir_cooperative_with_events,
    solve_ir_cooperative_with_telemetry,
};
use collomatique_ir_solver::{CancelToken, Epoch, EpochPlan, IrSolverEvent, SolveStatus};
use collomatique_model_ir::{
    BaseVarId, CompiledEvaluator, ExtraDef, IrBuilder, IrModel, LinPred, NodeId, ObjectiveWeight,
    VarKind,
};

fn bogus_engine_exe() -> EngineExe {
    EngineExe::Explicit(PathBuf::from(
        "/nonexistent/collomatique-engine-must-never-be-spawned-for-highs",
    ))
}

/// 6-variable binary model with a `MaxZero` penalty extra and a nonzero objective constant (+17).
fn build_max_zero_constant_model() -> IrModel<String, String, String, ()> {
    let mut b = IrBuilder::<String, String, String, ()>::new();
    let x: Vec<BaseVarId> = (0..6)
        .map(|i| b.declare_base_var(format!("x{i}"), VarKind::Bool).unwrap())
        .collect();

    // At least 3 selected.
    let sum_all = b.lin_expr(x.iter().map(|&v| (NodeId::from(v), 1)), 0);
    b.add_linear_constraint(LinPred::geq(sum_all, 3), "min_three".into());

    // Pairwise conflicts.
    let pair01 = b.lin_expr([(x[0].into(), 1), (x[1].into(), 1)], 0);
    b.add_linear_constraint(LinPred::leq(pair01, 1), "conflict_01".into());

    let pair23 = b.lin_expr([(x[2].into(), 1), (x[3].into(), 1)], 0);
    b.add_linear_constraint(LinPred::leq(pair23, 1), "conflict_23".into());

    // MaxZero extra: excess = max(0, 2*x0 + 2*x2 + 2*x4 - 3)
    let excess_arg = b.lin_expr([(x[0].into(), 2), (x[2].into(), 2), (x[4].into(), 2)], -3);
    let excess = b
        .define_extra("excess".into(), ExtraDef::MaxZero(excess_arg))
        .unwrap();

    // Nonzero objective constant (+17) + linear costs + 11 * excess.
    let obj = b.lin_expr(
        [
            (x[0].into(), 3),
            (x[1].into(), 5),
            (x[2].into(), 2),
            (x[3].into(), 4),
            (x[4].into(), 1),
            (x[5].into(), 6),
            (excess.into(), 11),
        ],
        17,
    );
    b.add_objective(ObjectiveWeight::ONE, obj);

    b.build().expect("valid max_zero_constant model")
}

/// Brute-force optimal objective for small binary models (`n <= 16`).
fn brute_force_binary_optimum(model: &IrModel<String, String, String, ()>) -> f64 {
    let n = model.num_base_vars();
    assert!(n <= 16);
    let evaluator = CompiledEvaluator::from_model(model);
    let mut scratch = evaluator.new_scratch();
    let mut best = f64::INFINITY;
    for mask in 0u32..(1u32 << n) {
        let vals: Vec<i64> = (0..n).map(|i| i64::from((mask >> i) & 1)).collect();
        if evaluator.is_feasible(&vals, &mut scratch).unwrap() {
            let obj = evaluator.eval_objective(&vals, &mut scratch).unwrap();
            if obj < best {
                best = obj;
            }
        }
    }
    assert!(
        best.is_finite(),
        "model must have at least one feasible assignment"
    );
    best
}

/// LP-feasible, root-propagation-passing, integer-infeasible odd-hole model:
/// `a + b <= 1`, `b + c <= 1`, `c + a <= 1`, `2a + 2b + 2c >= 3`.
fn build_lp_feasible_odd_hole_infeasible_model() -> IrModel<String, String, String, ()> {
    let mut b = IrBuilder::<String, String, String, ()>::new();
    let a = b.declare_base_var("a".into(), VarKind::Bool).unwrap();
    let v_b = b.declare_base_var("b".into(), VarKind::Bool).unwrap();
    let c = b.declare_base_var("c".into(), VarKind::Bool).unwrap();

    let ab = b.lin_expr([(a.into(), 1), (v_b.into(), 1)], 0);
    b.add_linear_constraint(LinPred::leq(ab, 1), "edge_ab".into());

    let bc = b.lin_expr([(v_b.into(), 1), (c.into(), 1)], 0);
    b.add_linear_constraint(LinPred::leq(bc, 1), "edge_bc".into());

    let ca = b.lin_expr([(c.into(), 1), (a.into(), 1)], 0);
    b.add_linear_constraint(LinPred::leq(ca, 1), "edge_ca".into());

    let sum2 = b.lin_expr([(a.into(), 2), (v_b.into(), 2), (c.into(), 2)], 0);
    b.add_linear_constraint(LinPred::geq(sum2, 3), "odd_hole_cut".into());

    let obj = b.lin_expr([(a.into(), 1), (v_b.into(), 2), (c.into(), 3)], 0);
    b.add_objective(ObjectiveWeight::ONE, obj);

    b.build().expect("valid odd-hole model")
}

/// Combinatorial assignment model: 8 tasks assigned to 4 slots (32 binary vars),
/// each task assigned to exactly 1 slot, slot capacity <= 3, pairwise conflicts,
/// `MaxZero` overload penalties when slot load > 2, and varied costs.
fn build_combinatorial_assignment_model() -> (IrModel<String, String, String, ()>, EpochPlan) {
    const TASKS: usize = 8;
    const SLOTS: usize = 4;

    let mut b = IrBuilder::<String, String, String, ()>::new();
    let vars: Vec<Vec<BaseVarId>> = (0..TASKS)
        .map(|t| {
            (0..SLOTS)
                .map(|s| {
                    b.declare_base_var(format!("assign_t{t}_s{s}"), VarKind::Bool)
                        .unwrap()
                })
                .collect()
        })
        .collect();

    for (t, row) in vars.iter().enumerate() {
        let expr = b.lin_expr(row.iter().map(|&v| (NodeId::from(v), 1)), 0);
        b.add_linear_constraint(LinPred::eq(expr, 1), format!("task_{t}_exact_one"));
    }

    let mut obj_terms: Vec<(NodeId, i64)> = Vec::new();
    for s in 0..SLOTS {
        let load = b.lin_expr(vars.iter().map(|row| (NodeId::from(row[s]), 1)), 0);
        b.add_linear_constraint(LinPred::leq(load, 3), format!("slot_{s}_cap"));

        let overload_arg = b.lin_expr(vars.iter().map(|row| (NodeId::from(row[s]), 1)), -2);
        let overload = b
            .define_extra(format!("overload_s{s}"), ExtraDef::MaxZero(overload_arg))
            .unwrap();
        obj_terms.push((overload.into(), 15));
    }

    let conflicts = [(0, 1), (2, 3), (4, 5), (6, 7), (1, 4), (3, 6)];
    for (t1, t2) in conflicts {
        for (s, (&v1, &v2)) in vars[t1].iter().zip(&vars[t2]).enumerate() {
            let pair = b.lin_expr([(v1.into(), 1), (v2.into(), 1)], 0);
            b.add_linear_constraint(LinPred::leq(pair, 1), format!("conflict_{t1}_{t2}_s{s}"));
        }
    }

    for (t, row) in vars.iter().enumerate() {
        for (s, &v) in row.iter().enumerate() {
            let cost = (((t * 7 + s * 13 + 3) % 11) + 1) as i64;
            obj_terms.push((v.into(), cost));
        }
    }
    let obj = b.lin_expr(obj_terms, 10);
    b.add_objective(ObjectiveWeight::ONE, obj);

    let model = b.build().expect("valid combinatorial model");
    let plan = EpochPlan {
        epochs: vars
            .iter()
            .enumerate()
            .map(|(t, row)| Epoch {
                label: format!("Task {t}"),
                vars: row.clone(),
                visual_week: Some(t),
            })
            .collect(),
    };
    (model, plan)
}

/// Hard-to-prove-optimal MIP instance for cancellation testing:
/// Market-split style multi-row balanced subset selection (40 binary vars, 4 dense rows)
/// minimizing total L1 deviation `sum_r |sum_j a_{r,j} x_j - target_r|` via `Abs` extras.
/// LP relaxation trivially achieves objective 0, while branch-and-bound takes many seconds
/// to prove optimality, ensuring HiGHS is actively searching when cancelled at ~300 ms.
fn build_hard_market_split_model() -> IrModel<String, String, String, ()> {
    const N: usize = 40;
    const ROWS: usize = 4;

    let mut b = IrBuilder::<String, String, String, ()>::new();
    let x: Vec<BaseVarId> = (0..N)
        .map(|j| b.declare_base_var(format!("x{j}"), VarKind::Bool).unwrap())
        .collect();

    let mut state: u64 = 0x5EED_CAFE_BABE_1234;
    let mut next_coeff = || -> i64 {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((state >> 33) % 99 + 1) as i64
    };

    let mut obj_terms: Vec<(NodeId, i64)> = Vec::new();
    for r in 0..ROWS {
        let coeffs: Vec<i64> = (0..N).map(|_| next_coeff()).collect();
        let target: i64 = coeffs.iter().sum::<i64>() / 2;
        let diff = b.lin_expr(
            x.iter()
                .zip(coeffs.iter())
                .map(|(&v, &c)| (NodeId::from(v), c)),
            -target,
        );
        let abs_dev = b
            .define_extra(format!("dev_r{r}"), ExtraDef::Abs(diff))
            .unwrap();
        obj_terms.push((abs_dev.into(), 1));
    }

    let card = b.lin_expr(x.iter().map(|&v| (NodeId::from(v), 1)), 0);
    b.add_linear_constraint(LinPred::geq(card, (N / 3) as i64), "min_card".into());

    let obj = b.lin_expr(obj_terms, 0);
    b.add_objective(ObjectiveWeight::ONE, obj);

    b.build().expect("valid market split model")
}

fn assert_event_stream_invariants(
    events: &[IrSolverEvent],
    outcome_status: SolveStatus,
    outcome_obj: Option<f64>,
) {
    let mut inc_objs = Vec::new();
    let mut finished_count = 0usize;

    for ev in events {
        match ev {
            IrSolverEvent::Incumbent(inc) => inc_objs.push(inc.objective),
            IrSolverEvent::Finished(out) => {
                finished_count += 1;
                assert_eq!(out.status, outcome_status);
                assert_eq!(out.best_solution.as_ref().map(|s| s.objective), outcome_obj);
            }
            IrSolverEvent::Snapshot(_) => {}
        }
    }

    assert_eq!(finished_count, 1, "expected exactly one Finished event");
    assert!(
        matches!(events.last(), Some(IrSolverEvent::Finished(_))),
        "Finished event must be the last event"
    );

    for pair in inc_objs.windows(2) {
        assert!(
            pair[1] < pair[0] - 1e-9,
            "Incumbent stream must be strictly decreasing: {:?}",
            inc_objs
        );
    }

    if let Some(final_obj) = outcome_obj {
        let last_inc = inc_objs
            .last()
            .copied()
            .expect("expected at least one Incumbent event when outcome has best_solution");
        assert!(
            (last_inc - final_obj).abs() < 1e-9,
            "last Incumbent ({last_inc}) must match outcome best_solution ({final_obj})"
        );
    }
}

fn dedup_phases(statuses: &[ExactTelemetry]) -> Vec<ExactPhase> {
    let mut seq = Vec::new();
    for st in statuses {
        if seq.last().copied() != Some(st.phase) {
            seq.push(st.phase);
        }
    }
    seq
}

#[test]
fn highs_only_proves_optimal_and_infeasible_without_engine_exe() {
    let bogus = bogus_engine_exe();

    // 1. Feasible model with MaxZero extra + nonzero objective constant (+17),
    //    exercising multi-threaded ExactOnly with HiGHS (2 threads).
    let model = build_max_zero_constant_model();
    let expected_opt = brute_force_binary_optimum(&model);
    let plan = EpochPlan::single(&model);
    let evaluator = CompiledEvaluator::from_model(&model);
    let mut scratch = evaluator.new_scratch();

    let mut cfg = CooperativeConfig {
        engine_mode: EngineMode::ExactOnly,
        exact_backend: ExactBackend::Highs,
        total_threads: Some(2),
        exact_disable_logging: true,
        ..Default::default()
    };
    cfg.heuristic.time_limit_ms = Some(15_000);

    let mut events = Vec::new();
    let outcome =
        solve_ir_cooperative_with_events(&model, &plan, &bogus, &cfg, &CancelToken::new(), |ev| {
            events.push(ev)
        })
        .expect("ExactOnly HiGHS feasible solve must succeed without touching EngineExe");

    assert_eq!(outcome.status, SolveStatus::Optimal);
    let best = outcome
        .best_solution
        .as_ref()
        .expect("Optimal solve must return best_solution");
    assert_eq!(
        evaluator.is_feasible(&best.base_values, &mut scratch),
        Ok(true)
    );
    let eval_obj = evaluator
        .eval_objective(&best.base_values, &mut scratch)
        .unwrap();
    assert!(
        (best.objective - expected_opt).abs() < 1e-6,
        "HiGHS objective {} != exact brute-force optimum {}",
        best.objective,
        expected_opt
    );
    assert!(
        (eval_obj - best.objective).abs() < 1e-9,
        "evaluator objective {} != reported {}",
        eval_obj,
        best.objective
    );
    let bound = outcome
        .stats
        .best_bound
        .expect("Optimal ExactOnly HiGHS outcome must carry finite best_bound");
    assert!(
        (bound - best.objective).abs() < 1e-4,
        "best_bound {bound} must match optimal objective {}",
        best.objective
    );
    assert_event_stream_invariants(&events, outcome.status, Some(best.objective));

    // 2. LP-feasible, integer-infeasible odd-hole model.
    let infeas_model = build_lp_feasible_odd_hole_infeasible_model();
    let infeas_plan = EpochPlan::single(&infeas_model);
    let mut infeas_events = Vec::new();
    let infeas_outcome = solve_ir_cooperative_with_events(
        &infeas_model,
        &infeas_plan,
        &bogus,
        &cfg,
        &CancelToken::new(),
        |ev| infeas_events.push(ev),
    )
    .expect("ExactOnly HiGHS infeasible solve must return Ok(Infeasible)");

    assert_eq!(infeas_outcome.status, SolveStatus::Infeasible);
    assert!(infeas_outcome.best_solution.is_none());
    assert_event_stream_invariants(&infeas_events, SolveStatus::Infeasible, None);
}

#[test]
fn hybrid_highs_exchanges_incumbents_streams_dual_bound_and_proves_optimal() {
    let bogus = bogus_engine_exe();

    // 1. Feasible combinatorial assignment model: heuristic warm-starts + HiGHS proves Optimal.
    let (model, plan) = build_combinatorial_assignment_model();
    let evaluator = CompiledEvaluator::from_model(&model);
    let mut scratch = evaluator.new_scratch();

    let mut cfg = CooperativeConfig {
        engine_mode: EngineMode::HybridCooperative,
        exact_backend: ExactBackend::Highs,
        total_threads: Some(3), // 2 heuristic workers + 1 HiGHS in-process thread
        exact_warm_start_wait_ms: 200,
        exact_live_injection: true,
        exact_disable_logging: true,
        ..Default::default()
    };
    cfg.heuristic.time_limit_ms = Some(20_000);

    let mut events = Vec::new();
    let outcome = solve_ir_cooperative_with_telemetry(
        &model,
        &plan,
        &bogus,
        &cfg,
        &CancelToken::new(),
        |ev| events.push(ev),
    )
    .expect("HybridCooperative HiGHS combinatorial solve must succeed");

    assert_eq!(outcome.status, SolveStatus::Optimal);
    assert!(
        outcome.stats.nodes > 0,
        "expected heuristic workers to explore > 0 nodes alongside HiGHS"
    );
    let best = outcome
        .best_solution
        .as_ref()
        .expect("HybridCooperative Optimal must include best_solution");
    assert_eq!(
        evaluator.is_feasible(&best.base_values, &mut scratch),
        Ok(true)
    );
    let eval_obj = evaluator
        .eval_objective(&best.base_values, &mut scratch)
        .unwrap();
    assert!((eval_obj - best.objective).abs() < 1e-9);

    let bound = outcome
        .stats
        .best_bound
        .expect("HybridCooperative Optimal must report finite best_bound");
    assert!(
        (bound - best.objective).abs() < 1e-4,
        "best_bound {bound} must match optimal objective {}",
        best.objective
    );

    let solver_events: Vec<IrSolverEvent> = events
        .iter()
        .filter_map(|ev| match ev {
            CooperativeEvent::Solver(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert_event_stream_invariants(&solver_events, outcome.status, Some(best.objective));

    let statuses: Vec<ExactTelemetry> = events
        .iter()
        .filter_map(|ev| match ev {
            CooperativeEvent::ExactStatus(t) => Some(t.clone()),
            _ => None,
        })
        .collect();
    assert!(
        statuses.iter().all(|t| t.backend == ExactBackend::Highs),
        "all ExactStatus events must report ExactBackend::Highs"
    );
    let final_tel = statuses.last().expect("expected final ExactTelemetry");
    assert_eq!(final_tel.phase, ExactPhase::Done);
    assert!(
        final_tel.warm_start_sent || final_tel.exact_incumbents_received >= 1,
        "expected warm-start or HiGHS incumbent exchange: {final_tel:?}"
    );
    let tel_bound = final_tel
        .dual_bound
        .expect("expected valid streamed dual_bound on Optimal");
    assert!((tel_bound - best.objective).abs() < 1e-4);

    // 2. LP-feasible integer-infeasible odd-hole in HybridCooperative mode with HiGHS.
    let infeas_model = build_lp_feasible_odd_hole_infeasible_model();
    let infeas_plan = EpochPlan::single(&infeas_model);
    let mut infeas_cfg = CooperativeConfig {
        engine_mode: EngineMode::HybridCooperative,
        exact_backend: ExactBackend::Highs,
        total_threads: Some(2),
        exact_warm_start_wait_ms: 100,
        exact_disable_logging: true,
        ..Default::default()
    };
    infeas_cfg.heuristic.time_limit_ms = Some(15_000);

    let infeas_outcome = solve_ir_cooperative(
        &infeas_model,
        &infeas_plan,
        &bogus,
        &infeas_cfg,
        &CancelToken::new(),
    )
    .expect("HybridCooperative HiGHS infeasible solve must succeed");
    assert_eq!(infeas_outcome.status, SolveStatus::Infeasible);
    assert!(infeas_outcome.best_solution.is_none());
}

#[test]
fn hybrid_highs_cancel_stops_promptly_and_emits_finished_last() {
    let bogus = bogus_engine_exe();
    let model = build_hard_market_split_model();
    let plan = EpochPlan::single(&model);

    let mut cfg = CooperativeConfig {
        engine_mode: EngineMode::HybridCooperative,
        exact_backend: ExactBackend::Highs,
        total_threads: Some(2), // 1 heuristic + 1 HiGHS thread
        exact_warm_start_wait_ms: 50,
        exact_live_injection: true,
        exact_disable_logging: true,
        ..Default::default()
    };
    cfg.heuristic.time_limit_ms = Some(30_000);

    let cancel = CancelToken::new();
    let cancel_trigger = cancel.clone();
    let canceller = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        cancel_trigger.cancel();
    });

    let started = Instant::now();
    let mut events = Vec::new();
    let outcome = solve_ir_cooperative_with_telemetry(&model, &plan, &bogus, &cfg, &cancel, |ev| {
        events.push(ev)
    })
    .expect("cancelled HybridCooperative HiGHS solve must terminate cleanly");
    let elapsed = started.elapsed();

    canceller.join().expect("canceller thread joined");

    assert_eq!(
        outcome.status,
        SolveStatus::Stopped,
        "hard market-split instance cancelled at 300ms must return Stopped"
    );
    assert!(
        elapsed >= Duration::from_millis(250),
        "solve returned before the 300ms cancel fired ({elapsed:?})"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "cancellation took too long ({elapsed:?}), possible HiGHS interrupt hang"
    );
    assert!(
        matches!(
            events.last(),
            Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out)))
                if out.status == SolveStatus::Stopped
        ),
        "CooperativeEvent::Solver(IrSolverEvent::Finished(Stopped)) must be strictly last"
    );

    let last_exact = events.iter().rev().find_map(|ev| match ev {
        CooperativeEvent::ExactStatus(t) => Some(t),
        _ => None,
    });
    let last_exact = last_exact.expect("expected ExactStatus telemetry during cancelled solve");
    assert_eq!(last_exact.backend, ExactBackend::Highs);
    assert!(
        matches!(last_exact.phase, ExactPhase::Done | ExactPhase::Skipped),
        "expected terminal Done or Skipped phase after cancel, got {:?}",
        last_exact.phase
    );
}

#[test]
fn hybrid_highs_first_solution_skips_highs_when_heuristic_is_fast() {
    let bogus = bogus_engine_exe();
    let model = build_max_zero_constant_model();
    let plan = EpochPlan::single(&model);
    let evaluator = CompiledEvaluator::from_model(&model);
    let mut scratch = evaluator.new_scratch();

    let mut cfg = CooperativeConfig {
        engine_mode: EngineMode::HybridCooperative,
        exact_backend: ExactBackend::Highs,
        total_threads: Some(2),
        exact_warm_start_wait_ms: 1_500,
        exact_disable_logging: false,
        ..Default::default()
    };
    cfg.heuristic.stop_on_first_solution = true;

    let started = Instant::now();
    let mut events = Vec::new();
    let outcome = solve_ir_cooperative_with_telemetry(
        &model,
        &plan,
        &bogus,
        &cfg,
        &CancelToken::new(),
        |ev| events.push(ev),
    )
    .expect("fast FirstSolutionFound must skip HiGHS completely");
    let elapsed = started.elapsed();

    assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
    let best = outcome
        .best_solution
        .as_ref()
        .expect("FirstSolutionFound must return best_solution");
    assert_eq!(
        evaluator.is_feasible(&best.base_values, &mut scratch),
        Ok(true)
    );
    assert_eq!(outcome.stats.exact_nodes, 0);
    assert!(outcome.stats.best_bound.is_none());
    assert!(
        elapsed < Duration::from_millis(1_000),
        "fast FirstSolutionFound took {elapsed:?}, expected < 1000 ms"
    );
    assert!(matches!(
        events.last(),
        Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out)))
            if out.status == SolveStatus::FirstSolutionFound
    ));

    let statuses: Vec<ExactTelemetry> = events
        .iter()
        .filter_map(|ev| match ev {
            CooperativeEvent::ExactStatus(t) => Some(t.clone()),
            _ => None,
        })
        .collect();
    assert!(statuses.iter().all(|t| t.backend == ExactBackend::Highs));
    assert_eq!(
        dedup_phases(&statuses),
        vec![ExactPhase::WaitingWarmStart, ExactPhase::Skipped]
    );
    assert!(
        events
            .iter()
            .all(|ev| !matches!(ev, CooperativeEvent::ExactLogLines(_))),
        "skipped HiGHS must emit zero ExactLogLines events"
    );
}

#[test]
fn hybrid_highs_telemetry_and_console_logs() {
    let bogus = bogus_engine_exe();

    // 1. HybridCooperative with `exact_disable_logging: false`: verify full phase sequence,
    //    ILP dimensions, valid dual/primal bounds, normalized non-empty HiGHS log lines,
    //    and strictly-last Finished(Optimal).
    let (model, plan) = build_combinatorial_assignment_model();
    let mut cfg = CooperativeConfig {
        engine_mode: EngineMode::HybridCooperative,
        exact_backend: ExactBackend::Highs,
        total_threads: Some(3),
        exact_warm_start_wait_ms: 200,
        exact_live_injection: true,
        exact_disable_logging: false,
        ..Default::default()
    };
    cfg.heuristic.time_limit_ms = Some(20_000);

    let mut events = Vec::new();
    let outcome = solve_ir_cooperative_with_telemetry(
        &model,
        &plan,
        &bogus,
        &cfg,
        &CancelToken::new(),
        |ev| events.push(ev),
    )
    .expect("HybridCooperative HiGHS telemetry solve must succeed");

    assert_eq!(outcome.status, SolveStatus::Optimal);
    let best = outcome
        .best_solution
        .as_ref()
        .expect("HybridCooperative Optimal must return best_solution");

    assert!(
        matches!(
            events.last(),
            Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out)))
                if out.status == SolveStatus::Optimal
        ),
        "CooperativeEvent::Solver(IrSolverEvent::Finished(Optimal)) must be strictly last"
    );

    let solver_events: Vec<IrSolverEvent> = events
        .iter()
        .filter_map(|ev| match ev {
            CooperativeEvent::Solver(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert_event_stream_invariants(&solver_events, SolveStatus::Optimal, Some(best.objective));

    let statuses: Vec<ExactTelemetry> = events
        .iter()
        .filter_map(|ev| match ev {
            CooperativeEvent::ExactStatus(t) => Some(t.clone()),
            _ => None,
        })
        .collect();
    assert!(statuses.iter().all(|t| t.backend == ExactBackend::Highs));
    let phase_seq = dedup_phases(&statuses);
    assert_eq!(
        phase_seq,
        vec![
            ExactPhase::WaitingWarmStart,
            ExactPhase::LoweringIlp,
            ExactPhase::Starting,
            ExactPhase::Running,
            ExactPhase::Done,
        ],
        "unexpected HybridCooperative HiGHS phase sequence: {phase_seq:?}"
    );

    let final_tel = statuses.last().expect("expected final ExactTelemetry");
    assert_eq!(final_tel.backend, ExactBackend::Highs);
    assert!(final_tel.ilp_cols.is_some_and(|c| c > 0));
    assert!(final_tel.ilp_rows.is_some_and(|r| r > 0));
    assert!(
        final_tel.warm_start_sent || final_tel.exact_incumbents_received >= 1,
        "expected warm-start or HiGHS incumbent: {final_tel:?}"
    );
    let dual_bound = final_tel
        .dual_bound
        .expect("expected valid dual_bound on Optimal");
    assert!(dual_bound.is_finite() && dual_bound.abs() < 1e30);
    assert!(
        (dual_bound - best.objective).abs() < 1e-4,
        "dual_bound {dual_bound} must match optimal objective {}",
        best.objective
    );
    if let Some(highs_obj) = final_tel.exact_best_objective {
        assert!(highs_obj.is_finite() && highs_obj.abs() < 1e30);
        assert!(
            highs_obj >= best.objective - 1e-4,
            "exact_best_objective {highs_obj} must not undercut true optimum {}",
            best.objective
        );
    }
    assert!(final_tel.status_detail.is_some());

    let log_lines: Vec<&str> = events
        .iter()
        .filter_map(|ev| match ev {
            CooperativeEvent::ExactLogLines(lines) => Some(lines.iter().map(String::as_str)),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(
        !log_lines.is_empty(),
        "expected non-empty ExactLogLines when exact_disable_logging == false"
    );
    assert!(
        log_lines.iter().any(|l| !l.trim().is_empty()),
        "expected at least one non-blank HiGHS console line"
    );
    for line in &log_lines {
        assert!(
            !line.contains('\r') && !line.contains('\n'),
            "normalized log line must not contain CR/LF: {line:?}"
        );
        assert!(
            !line.contains("\x1b["),
            "normalized log line must not contain ANSI CSI: {line:?}"
        );
    }

    // 2. ExactOnly with `exact_disable_logging: true`: verify zero ExactLogLines,
    //    `LoweringIlp -> Starting -> Running -> Done`, and Finished(Optimal) strictly last.
    let small_model = build_max_zero_constant_model();
    let expected_opt = brute_force_binary_optimum(&small_model);
    let small_plan = EpochPlan::single(&small_model);

    let mut exact_cfg = CooperativeConfig {
        engine_mode: EngineMode::ExactOnly,
        exact_backend: ExactBackend::Highs,
        exact_disable_logging: true,
        ..Default::default()
    };
    exact_cfg.heuristic.time_limit_ms = Some(15_000);

    let mut exact_events = Vec::new();
    let exact_outcome = solve_ir_cooperative_with_telemetry(
        &small_model,
        &small_plan,
        &bogus,
        &exact_cfg,
        &CancelToken::new(),
        |ev| exact_events.push(ev),
    )
    .expect("ExactOnly HiGHS telemetry solve must succeed");

    assert_eq!(exact_outcome.status, SolveStatus::Optimal);
    let exact_best = exact_outcome
        .best_solution
        .as_ref()
        .expect("ExactOnly Optimal must include best_solution");
    assert!((exact_best.objective - expected_opt).abs() < 1e-6);

    assert!(
        matches!(
            exact_events.last(),
            Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out)))
                if out.status == SolveStatus::Optimal
        ),
        "ExactOnly Finished(Optimal) must be strictly last"
    );

    let exact_log_batches = exact_events
        .iter()
        .filter(|ev| matches!(ev, CooperativeEvent::ExactLogLines(_)))
        .count();
    assert_eq!(
        exact_log_batches, 0,
        "exact_disable_logging: true must emit 0 ExactLogLines events"
    );

    let exact_statuses: Vec<ExactTelemetry> = exact_events
        .iter()
        .filter_map(|ev| match ev {
            CooperativeEvent::ExactStatus(t) => Some(t.clone()),
            _ => None,
        })
        .collect();
    assert!(
        exact_statuses
            .iter()
            .all(|t| t.backend == ExactBackend::Highs)
    );
    assert_eq!(
        dedup_phases(&exact_statuses),
        vec![
            ExactPhase::LoweringIlp,
            ExactPhase::Starting,
            ExactPhase::Running,
            ExactPhase::Done,
        ]
    );
    let exact_final = exact_statuses
        .last()
        .expect("expected final ExactOnly status");
    assert_eq!(exact_final.backend, ExactBackend::Highs);
    assert!(exact_final.ilp_cols.is_some_and(|c| c > 0));
    assert!(exact_final.ilp_rows.is_some_and(|r| r > 0));
    assert!(!exact_final.warm_start_sent);
    assert!(exact_final.exact_incumbents_received >= 1);
    assert!(exact_final.exact_incumbents_accepted >= 1);
    let exact_final_obj = exact_final
        .exact_best_objective
        .expect("ExactOnly must report exact_best_objective");
    assert!((exact_final_obj - expected_opt).abs() < 1e-6);
    let exact_final_bound = exact_final
        .dual_bound
        .expect("ExactOnly Optimal must report dual_bound");
    assert!((exact_final_bound - expected_opt).abs() < 1e-4);
}

fn assert_normalized_non_empty_logs(label: &str, events: &[CooperativeEvent]) {
    let log_lines: Vec<&str> = events
        .iter()
        .filter_map(|ev| match ev {
            CooperativeEvent::ExactLogLines(lines) => Some(lines.iter().map(String::as_str)),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(
        !log_lines.is_empty(),
        "{label}: expected non-empty ExactLogLines when exact_disable_logging == false"
    );
    assert!(
        log_lines.iter().any(|l| !l.trim().is_empty()),
        "{label}: expected at least one non-blank HiGHS console line"
    );
    for line in &log_lines {
        assert!(
            !line.contains('\r') && !line.contains('\n'),
            "{label}: normalized log line must not contain CR/LF: {line:?}"
        );
        assert!(
            !line.contains("\x1b["),
            "{label}: normalized log line must not contain ANSI CSI: {line:?}"
        );
    }
}

#[test]
fn hybrid_highs_multicore_with_live_injection_and_logs() {
    let bogus = bogus_engine_exe();

    // Subcase 1: Combinatorial assignment model with 2 heuristic workers + 4 HiGHS threads,
    // live incumbent injection, and console logging enabled.
    {
        let (model, plan) = build_combinatorial_assignment_model();
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut scratch = evaluator.new_scratch();

        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            exact_backend: ExactBackend::Highs,
            heuristic_workers_override: Some(2),
            exact_threads_override: Some(4),
            exact_live_injection: true,
            exact_disable_logging: false,
            exact_warm_start_wait_ms: 150,
            ..Default::default()
        };
        cfg.heuristic.time_limit_ms = Some(20_000);

        assert_eq!(
            cfg.resolve_slots(),
            EngineSlotPlan {
                heuristic_workers: 2,
                run_exact: true,
                exact_threads: 4,
            }
        );

        let mut events = Vec::new();
        let outcome = solve_ir_cooperative_with_telemetry(
            &model,
            &plan,
            &bogus,
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .expect("multi-core HybridCooperative HiGHS solve must succeed");

        assert_eq!(outcome.status, SolveStatus::Optimal);
        let best = outcome
            .best_solution
            .as_ref()
            .expect("Optimal multi-core solve must return best_solution");
        assert_eq!(
            evaluator.is_feasible(&best.base_values, &mut scratch),
            Ok(true)
        );
        let eval_obj = evaluator
            .eval_objective(&best.base_values, &mut scratch)
            .unwrap();
        assert!((eval_obj - best.objective).abs() < 1e-9);

        let bound = outcome
            .stats
            .best_bound
            .expect("Optimal multi-core HiGHS solve must report finite best_bound");
        assert!(bound.is_finite() && bound.abs() < 1e30);
        assert!(
            (bound - best.objective).abs() < 1e-4,
            "best_bound {bound} must match optimal objective {}",
            best.objective
        );

        assert!(
            matches!(
                events.last(),
                Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out)))
                    if out.status == SolveStatus::Optimal
            ),
            "Finished(Optimal) must be strictly the last event"
        );

        let solver_events: Vec<IrSolverEvent> = events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::Solver(s) => Some(s.clone()),
                _ => None,
            })
            .collect();
        assert_event_stream_invariants(&solver_events, SolveStatus::Optimal, Some(best.objective));

        let statuses: Vec<ExactTelemetry> = events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::ExactStatus(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        assert!(!statuses.is_empty());
        assert!(
            statuses.iter().all(|t| t.backend == ExactBackend::Highs),
            "all ExactStatus events must report ExactBackend::Highs"
        );
        let final_tel = statuses.last().expect("expected terminal ExactStatus");
        assert_eq!(final_tel.phase, ExactPhase::Done);
        let tel_bound = final_tel
            .dual_bound
            .expect("terminal ExactTelemetry must report dual_bound on Optimal");
        assert!(tel_bound.is_finite() && tel_bound.abs() < 1e30);
        assert!((tel_bound - best.objective).abs() < 1e-4);

        assert_normalized_non_empty_logs("multicore combinatorial", &events);
    }

    // Subcase 2: Hard market-split model with 2 heuristic workers + 4 HiGHS threads,
    // live incumbent injection, console logs enabled, and cancellation at ~400 ms.
    {
        let model = build_hard_market_split_model();
        let plan = EpochPlan::single(&model);

        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            exact_backend: ExactBackend::Highs,
            heuristic_workers_override: Some(2),
            exact_threads_override: Some(4),
            exact_live_injection: true,
            exact_disable_logging: false,
            exact_warm_start_wait_ms: 50,
            ..Default::default()
        };
        cfg.heuristic.time_limit_ms = Some(30_000);

        assert_eq!(
            cfg.resolve_slots(),
            EngineSlotPlan {
                heuristic_workers: 2,
                run_exact: true,
                exact_threads: 4,
            }
        );

        let cancel = CancelToken::new();
        let cancel_trigger = cancel.clone();
        let canceller = thread::spawn(move || {
            thread::sleep(Duration::from_millis(400));
            cancel_trigger.cancel();
        });

        let started = Instant::now();
        let mut events = Vec::new();
        let outcome =
            solve_ir_cooperative_with_telemetry(&model, &plan, &bogus, &cfg, &cancel, |ev| {
                events.push(ev)
            })
            .expect("cancelled multi-core HiGHS solve must terminate cleanly");
        let elapsed = started.elapsed();

        canceller.join().expect("canceller thread joined");

        assert_eq!(
            outcome.status,
            SolveStatus::Stopped,
            "hard market-split cancelled at 400ms must return Stopped"
        );
        assert!(
            elapsed >= Duration::from_millis(350),
            "solve returned before the 400ms cancel fired ({elapsed:?})"
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "multi-core HiGHS cancellation took too long ({elapsed:?})"
        );
        assert!(
            matches!(
                events.last(),
                Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out)))
                    if out.status == SolveStatus::Stopped
            ),
            "Finished(Stopped) must be strictly the last event"
        );

        let best = outcome
            .best_solution
            .as_ref()
            .expect("hard market-split must find a feasible incumbent before 400ms cancel");
        let statuses: Vec<ExactTelemetry> = events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::ExactStatus(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        assert!(!statuses.is_empty());
        assert!(statuses.iter().all(|t| t.backend == ExactBackend::Highs));

        let dual_bound = outcome
            .stats
            .best_bound
            .or_else(|| statuses.iter().rev().find_map(|t| t.dual_bound))
            .expect("multi-core HiGHS market-split run must report a dual_bound");
        assert!(
            dual_bound.is_finite() && dual_bound.abs() < 1e30,
            "dual_bound must be finite and non-sentinel, got {dual_bound}"
        );
        assert!(
            dual_bound <= best.objective + 1e-6,
            "dual_bound ({dual_bound}) must be <= best_obj ({})",
            best.objective
        );
        for st in &statuses {
            if let Some(b) = st.dual_bound {
                assert!(
                    b.is_finite() && b.abs() < 1e30,
                    "streamed dual_bound must be finite and non-sentinel, got {b}"
                );
                assert!(
                    b <= best.objective + 1e-6,
                    "streamed dual_bound ({b}) > best_obj ({})",
                    best.objective
                );
            }
        }

        assert_normalized_non_empty_logs("multicore market-split cancel", &events);
    }
}
