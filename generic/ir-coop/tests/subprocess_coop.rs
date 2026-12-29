//! Real-subprocess integration tests for `collomatique-ir-coop` (`harness = false`).
//!
//! When invoked with `--rpc-engine`, this binary acts as the CoinCBC RPC engine child
//! process via `collomatique_rpc_engine::run_engine`. Otherwise it runs the integration
//! test suite against `&EngineExe::Current` while honoring standard Cargo / libtest flags.

use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use collomatique_ir_coop::{
    CooperativeConfig, CooperativeEvent, CooperativeSolveError, EngineExe, EngineMode,
    ExactBackend, ExactPhase, ExactTelemetry, solve_ir_cooperative,
    solve_ir_cooperative_with_events, solve_ir_cooperative_with_telemetry,
};
use collomatique_ir_solver::{CancelToken, Epoch, EpochPlan, IrSolverEvent, SolveStatus};
use collomatique_model_ir::{
    BaseVarId, CompiledEvaluator, ExtraDef, IrBuilder, IrModel, LinPred, NodeId, ObjectiveWeight,
    VarKind,
};

type TestFn = fn();

struct TestCase {
    name: &'static str,
    run: TestFn,
}

const TESTS: &[TestCase] = &[
    TestCase {
        name: "cbc_only_proves_optimal_and_infeasible",
        run: cbc_only_proves_optimal_and_infeasible,
    },
    TestCase {
        name: "hybrid_cooperative_exchanges_incumbents_and_proves_optimal",
        run: hybrid_cooperative_exchanges_incumbents_and_proves_optimal,
    },
    TestCase {
        name: "hybrid_cooperative_cancel_terminates_subprocess_cleanly",
        run: hybrid_cooperative_cancel_terminates_subprocess_cleanly,
    },
    TestCase {
        name: "hybrid_first_solution_skips_cbc_when_heuristic_is_fast",
        run: hybrid_first_solution_skips_cbc_when_heuristic_is_fast,
    },
    TestCase {
        name: "cooperative_telemetry_and_cbc_console_logs",
        run: cooperative_telemetry_and_cbc_console_logs,
    },
];

#[derive(Default)]
struct CliOptions {
    list: bool,
    ignored_only: bool,
    include_ignored: bool,
    exact: bool,
    quiet: bool,
    filters: Vec<String>,
    skips: Vec<String>,
}

fn parse_cli_args(args: &[String]) -> Result<CliOptions, String> {
    let mut opts = CliOptions::default();
    let mut i = 0;
    let mut after_double_dash = false;

    while i < args.len() {
        let arg = &args[i];
        if after_double_dash {
            opts.filters.push(arg.clone());
            i += 1;
            continue;
        }
        match arg.as_str() {
            "--" => {
                after_double_dash = true;
                i += 1;
            }
            "--list" => {
                opts.list = true;
                i += 1;
            }
            "--ignored" => {
                opts.ignored_only = true;
                i += 1;
            }
            "--include-ignored" => {
                opts.include_ignored = true;
                i += 1;
            }
            "--exact" => {
                opts.exact = true;
                i += 1;
            }
            "-q" | "--quiet" => {
                opts.quiet = true;
                i += 1;
            }
            "--nocapture" | "--show-output" => {
                i += 1;
            }
            "--test-threads" | "--format" | "--color" | "--logfile" => {
                if i + 1 >= args.len() {
                    return Err(format!("missing value for option {arg}"));
                }
                i += 2;
            }
            "--skip" => {
                if i + 1 >= args.len() {
                    return Err("missing value for option --skip".to_string());
                }
                opts.skips.push(args[i + 1].clone());
                i += 2;
            }
            s if s.starts_with("--test-threads=")
                || s.starts_with("--format=")
                || s.starts_with("--color=")
                || s.starts_with("--logfile=") =>
            {
                i += 1;
            }
            s if let Some(pat) = s.strip_prefix("--skip=") => {
                opts.skips.push(pat.to_string());
                i += 1;
            }
            s if s.starts_with('-') => {
                // Ignore any other benign libtest flags cleanly so Cargo invocations never fail.
                i += 1;
            }
            positional => {
                opts.filters.push(positional.to_string());
                i += 1;
            }
        }
    }

    Ok(opts)
}

fn matches_filters(name: &str, opts: &CliOptions) -> bool {
    // None of the tests in this harness are marked ignored.
    if opts.ignored_only && !opts.include_ignored {
        return false;
    }
    if opts.skips.iter().any(|s| {
        if opts.exact {
            name == s
        } else {
            name.contains(s.as_str())
        }
    }) {
        return false;
    }
    if opts.filters.is_empty() {
        return true;
    }
    opts.filters.iter().any(|f| {
        if opts.exact {
            name == f
        } else {
            name.contains(f.as_str())
        }
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "--rpc-engine") {
        return match collomatique_rpc_engine::run_engine::<collomatique_rpc::NoApp, _>(
            |m| match m {},
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("rpc-engine error: {err:#}");
                ExitCode::FAILURE
            }
        };
    }

    let opts = match parse_cli_args(&args) {
        Ok(o) => o,
        Err(msg) => {
            eprintln!("subprocess_coop argument error: {msg}");
            return ExitCode::FAILURE;
        }
    };

    let selected: Vec<&TestCase> = TESTS
        .iter()
        .filter(|tc| matches_filters(tc.name, &opts))
        .collect();

    if opts.list {
        for tc in &selected {
            println!("{}: test", tc.name);
        }
        return ExitCode::SUCCESS;
    }

    if !opts.quiet {
        println!("\nrunning {} tests", selected.len());
    }

    let mut passed = 0usize;
    let mut failed = Vec::new();
    for tc in &selected {
        let res = std::panic::catch_unwind(tc.run);
        match res {
            Ok(()) => {
                passed += 1;
                if !opts.quiet {
                    println!("test {} ... ok", tc.name);
                }
            }
            Err(_) => {
                failed.push(tc.name);
                println!("test {} ... FAILED", tc.name);
            }
        }
    }

    let status_word = if failed.is_empty() { "ok" } else { "FAILED" };
    if !opts.quiet || !failed.is_empty() {
        println!(
            "\ntest result: {status_word}. {passed} passed; {} failed; 0 ignored; 0 measured; {} filtered out",
            failed.len(),
            TESTS.len().saturating_sub(selected.len()),
        );
    }

    if failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

// ---------------------------------------------------------------------------
// Test model builders & verification helpers
// ---------------------------------------------------------------------------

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
/// LP relaxation admits `a = b = c = 0.5`; no binary assignment is feasible.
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

    // Each task assigned to exactly 1 slot.
    for (t, row) in vars.iter().enumerate() {
        let expr = b.lin_expr(row.iter().map(|&v| (NodeId::from(v), 1)), 0);
        b.add_linear_constraint(LinPred::eq(expr, 1), format!("task_{t}_exact_one"));
    }

    // Slot capacity <= 3, plus soft overload penalty max(0, load_s - 2).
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

    // Conflict pairs: tasks (0,1), (2,3), (4,5), (6,7), (1,4), (3,6) cannot share a slot.
    let conflicts = [(0, 1), (2, 3), (4, 5), (6, 7), (1, 4), (3, 6)];
    for (t1, t2) in conflicts {
        for (s, (&v1, &v2)) in vars[t1].iter().zip(&vars[t2]).enumerate() {
            let pair = b.lin_expr([(v1.into(), 1), (v2.into(), 1)], 0);
            b.add_linear_constraint(LinPred::leq(pair, 1), format!("conflict_{t1}_{t2}_s{s}"));
        }
    }

    // Deterministic non-uniform assignment costs + nonzero constant (+10).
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
/// Market-split style multi-row balanced subset selection (36 binary vars, 4 dense rows)
/// minimizing total L1 deviation `sum_r |sum_j a_{r,j} x_j - target_r|` via `Abs` extras.
/// LP relaxation trivially achieves objective 0, while branch-and-bound takes many seconds
/// to prove optimality, ensuring CoinCBC is actively solving when cancelled at ~300 ms.
fn build_hard_market_split_model() -> IrModel<String, String, String, ()> {
    const N: usize = 36;
    const ROWS: usize = 4;

    let mut b = IrBuilder::<String, String, String, ()>::new();
    let x: Vec<BaseVarId> = (0..N)
        .map(|j| b.declare_base_var(format!("x{j}"), VarKind::Bool).unwrap())
        .collect();

    // Deterministic pseudo-random coefficients in 1..=99 (Cornuéjols-Dawande style).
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

    // Small tie-break perturbation so incumbents are not all identical, plus cardinality bound.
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

// ---------------------------------------------------------------------------
// Integration tests
// ---------------------------------------------------------------------------

fn cbc_only_proves_optimal_and_infeasible() {
    // 1. Feasible model with MaxZero extra + nonzero objective constant (+17).
    let model = build_max_zero_constant_model();
    let expected_opt = brute_force_binary_optimum(&model);
    let plan = EpochPlan::single(&model);
    let evaluator = CompiledEvaluator::from_model(&model);
    let mut scratch = evaluator.new_scratch();

    let mut cfg = CooperativeConfig {
        engine_mode: EngineMode::ExactOnly,
        exact_backend: ExactBackend::CoinCbc,
        exact_disable_logging: true,
        ..Default::default()
    };
    cfg.heuristic.time_limit_ms = Some(15_000);

    let mut events = Vec::new();
    let outcome = solve_ir_cooperative_with_events(
        &model,
        &plan,
        &EngineExe::Current,
        &cfg,
        &CancelToken::new(),
        |ev| events.push(ev),
    )
    .expect("CbcOnly feasible solve must succeed");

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
        "CBC objective {} != exact brute-force optimum {}",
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
        .expect("Optimal CbcOnly outcome must carry finite best_bound");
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
        &EngineExe::Current,
        &cfg,
        &CancelToken::new(),
        |ev| infeas_events.push(ev),
    )
    .expect("CbcOnly infeasible solve must return Ok(Infeasible)");

    assert_eq!(infeas_outcome.status, SolveStatus::Infeasible);
    assert!(infeas_outcome.best_solution.is_none());
    assert_event_stream_invariants(&infeas_events, SolveStatus::Infeasible, None);

    // 3. Nonexistent EngineExe returns SubprocessSpawn error cleanly.
    let bogus = EngineExe::Explicit(PathBuf::from(
        "/nonexistent/collomatique-rpc-engine-does-not-exist",
    ));
    let spawn_err = solve_ir_cooperative(&model, &plan, &bogus, &cfg, &CancelToken::new())
        .expect_err("nonexistent EngineExe must fail with SubprocessSpawn");
    assert!(
        matches!(spawn_err, CooperativeSolveError::SubprocessSpawn(_)),
        "expected SubprocessSpawn, got: {spawn_err:?}"
    );
}

fn hybrid_cooperative_exchanges_incumbents_and_proves_optimal() {
    // 1. Feasible combinatorial assignment model: heuristic warm-starts + CBC proves Optimal.
    let (model, plan) = build_combinatorial_assignment_model();
    let evaluator = CompiledEvaluator::from_model(&model);
    let mut scratch = evaluator.new_scratch();

    let mut cfg = CooperativeConfig {
        engine_mode: EngineMode::HybridCooperative,
        exact_backend: ExactBackend::CoinCbc,
        total_threads: Some(3), // 2 heuristic workers + 1 CBC subprocess
        exact_warm_start_wait_ms: 200,
        exact_live_injection: true,
        exact_disable_logging: true,
        ..Default::default()
    };
    cfg.heuristic.time_limit_ms = Some(20_000);

    let mut events = Vec::new();
    let outcome = solve_ir_cooperative_with_events(
        &model,
        &plan,
        &EngineExe::Current,
        &cfg,
        &CancelToken::new(),
        |ev| events.push(ev),
    )
    .expect("HybridCooperative combinatorial solve must succeed");

    assert_eq!(outcome.status, SolveStatus::Optimal);
    assert!(
        outcome.stats.nodes > 0,
        "expected heuristic workers to explore > 0 nodes alongside CoinCBC"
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
    assert_event_stream_invariants(&events, outcome.status, Some(best.objective));

    // 2. LP-feasible integer-infeasible odd-hole in HybridCooperative mode.
    let infeas_model = build_lp_feasible_odd_hole_infeasible_model();
    let infeas_plan = EpochPlan::single(&infeas_model);
    let mut infeas_cfg = CooperativeConfig {
        engine_mode: EngineMode::HybridCooperative,
        exact_backend: ExactBackend::CoinCbc,
        total_threads: Some(2),
        exact_warm_start_wait_ms: 100,
        exact_disable_logging: true,
        ..Default::default()
    };
    infeas_cfg.heuristic.time_limit_ms = Some(15_000);

    let infeas_outcome = solve_ir_cooperative(
        &infeas_model,
        &infeas_plan,
        &EngineExe::Current,
        &infeas_cfg,
        &CancelToken::new(),
    )
    .expect("HybridCooperative infeasible solve must succeed");
    assert_eq!(infeas_outcome.status, SolveStatus::Infeasible);
    assert!(infeas_outcome.best_solution.is_none());
}

fn hybrid_cooperative_cancel_terminates_subprocess_cleanly() {
    let model = build_hard_market_split_model();
    let plan = EpochPlan::single(&model);

    let mut cfg = CooperativeConfig {
        engine_mode: EngineMode::HybridCooperative,
        exact_backend: ExactBackend::CoinCbc,
        total_threads: Some(2), // 1 heuristic + 1 CBC subprocess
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
    let outcome = solve_ir_cooperative(&model, &plan, &EngineExe::Current, &cfg, &cancel)
        .expect("cancelled HybridCooperative solve must terminate cleanly");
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
        "cancellation took too long ({elapsed:?}), possible subprocess hang"
    );
}

fn hybrid_first_solution_skips_cbc_when_heuristic_is_fast() {
    let model = build_max_zero_constant_model();
    let plan = EpochPlan::single(&model);
    let evaluator = CompiledEvaluator::from_model(&model);
    let mut scratch = evaluator.new_scratch();

    let mut cfg = CooperativeConfig {
        engine_mode: EngineMode::HybridCooperative,
        exact_backend: ExactBackend::CoinCbc,
        total_threads: Some(2),
        exact_warm_start_wait_ms: 1_500,
        exact_disable_logging: true,
        ..Default::default()
    };
    cfg.heuristic.stop_on_first_solution = true;

    // Nonexistent EngineExe proves that CoinCBC is NEVER spawned when the heuristic
    // satisfies FirstSolutionFound during the warm-start grace window.
    let bogus = EngineExe::Explicit(PathBuf::from(
        "/nonexistent/collomatique-rpc-engine-must-not-be-spawned",
    ));

    let started = Instant::now();
    let outcome = solve_ir_cooperative(&model, &plan, &bogus, &cfg, &CancelToken::new())
        .expect("fast FirstSolutionFound must skip spawning CoinCBC completely");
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

fn cooperative_telemetry_and_cbc_console_logs() {
    // 1. HybridCooperative with `exact_disable_logging: false`: verify phase progression,
    //    ILP dimensions, valid dual/primal bounds, normalized non-empty ExactLogLines, and
    //    strictly-last Finished(Optimal).
    let (model, plan) = build_combinatorial_assignment_model();
    let mut cfg = CooperativeConfig {
        engine_mode: EngineMode::HybridCooperative,
        exact_backend: ExactBackend::CoinCbc,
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
        &EngineExe::Current,
        &cfg,
        &CancelToken::new(),
        |ev| events.push(ev),
    )
    .expect("HybridCooperative telemetry solve must succeed");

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
        "unexpected HybridCooperative CBC phase sequence: {phase_seq:?}"
    );

    let final_tel = statuses.last().expect("expected final ExactTelemetry");
    assert_eq!(final_tel.backend, ExactBackend::CoinCbc);
    assert!(final_tel.ilp_cols.is_some_and(|c| c > 0));
    assert!(final_tel.ilp_rows.is_some_and(|r| r > 0));
    assert!(
        final_tel.warm_start_sent || final_tel.exact_incumbents_received >= 1,
        "expected warm-start or CBC incumbent: {final_tel:?}"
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
    if let Some(cbc_obj) = final_tel.exact_best_objective {
        assert!(cbc_obj.is_finite() && cbc_obj.abs() < 1e30);
        assert!(
            cbc_obj >= best.objective - 1e-4,
            "exact_best_objective {cbc_obj} must not undercut true optimum {}",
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
        "expected at least one non-blank CBC console line"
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

    // 2. ExactOnly with `exact_disable_logging: true`: verify zero ExactLogLines, phase progression
    //    `LoweringIlp -> Starting -> Running -> Done`, and Finished(Optimal) strictly last.
    let small_model = build_max_zero_constant_model();
    let expected_opt = brute_force_binary_optimum(&small_model);
    let small_plan = EpochPlan::single(&small_model);

    let mut cbc_cfg = CooperativeConfig {
        engine_mode: EngineMode::ExactOnly,
        exact_backend: ExactBackend::CoinCbc,
        exact_disable_logging: true,
        ..Default::default()
    };
    cbc_cfg.heuristic.time_limit_ms = Some(15_000);

    let mut cbc_events = Vec::new();
    let cbc_outcome = solve_ir_cooperative_with_telemetry(
        &small_model,
        &small_plan,
        &EngineExe::Current,
        &cbc_cfg,
        &CancelToken::new(),
        |ev| cbc_events.push(ev),
    )
    .expect("ExactOnly telemetry solve must succeed");

    assert_eq!(cbc_outcome.status, SolveStatus::Optimal);
    let cbc_best = cbc_outcome
        .best_solution
        .as_ref()
        .expect("ExactOnly Optimal must include best_solution");
    assert!((cbc_best.objective - expected_opt).abs() < 1e-6);

    assert!(
        matches!(
            cbc_events.last(),
            Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out)))
                if out.status == SolveStatus::Optimal
        ),
        "ExactOnly Finished(Optimal) must be strictly last"
    );

    let cbc_log_batches = cbc_events
        .iter()
        .filter(|ev| matches!(ev, CooperativeEvent::ExactLogLines(_)))
        .count();
    assert_eq!(
        cbc_log_batches, 0,
        "exact_disable_logging: true must emit 0 ExactLogLines events"
    );

    let cbc_statuses: Vec<ExactTelemetry> = cbc_events
        .iter()
        .filter_map(|ev| match ev {
            CooperativeEvent::ExactStatus(t) => Some(t.clone()),
            _ => None,
        })
        .collect();
    let cbc_phase_seq = dedup_phases(&cbc_statuses);
    assert_eq!(
        cbc_phase_seq,
        vec![
            ExactPhase::LoweringIlp,
            ExactPhase::Starting,
            ExactPhase::Running,
            ExactPhase::Done,
        ],
        "unexpected ExactOnly phase sequence: {cbc_phase_seq:?}"
    );
    let cbc_final = cbc_statuses
        .last()
        .expect("expected final ExactOnly status");
    assert_eq!(cbc_final.backend, ExactBackend::CoinCbc);
    assert!(cbc_final.ilp_cols.is_some_and(|c| c > 0));
    assert!(cbc_final.ilp_rows.is_some_and(|r| r > 0));
    assert!(!cbc_final.warm_start_sent);
    assert!(cbc_final.exact_incumbents_received >= 1);
    assert!(cbc_final.exact_incumbents_accepted >= 1);
    let cbc_final_obj = cbc_final
        .exact_best_objective
        .expect("ExactOnly must report exact_best_objective");
    assert!((cbc_final_obj - expected_opt).abs() < 1e-6);
    let cbc_final_bound = cbc_final
        .dual_bound
        .expect("CbcOnly Optimal must report dual_bound");
    assert!((cbc_final_bound - expected_opt).abs() < 1e-4);
}
