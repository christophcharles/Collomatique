// Integration tests for live external incumbent injection via
// `ColloMailboxHeuristic` + `Model::solve_with_control`.
//
// Each problem intentionally triggers CBC preprocessing (fixed columns,
// doubleton substitutions, clique constraints) so `CglPreProcess` reduces the
// column space. We also verify:
//   - Injection AFTER CBC has already reported a first suboptimal incumbent
//     (which triggers `CglPreProcess::postProcess`), proving that
//     `cached_pre_orig_cols` was captured before `postProcess`.
//   - Non-vacuous acceptance: comparing against a control run without
//     injection stopped at the same tight node budget that has not reached
//     `opt_obj`, and asserting `accept_node <= inject_node + 2`.
//   - Continuous-variable recomputation via Clp (injecting a deliberately wrong
//     continuous value and verifying Clp repairs it).
//   - Rejection of invalid/worse candidates mutated on surviving (non-fixed,
//     non-doubleton) columns.

use collo_cbc::{CallbackResponse, EventType, IncumbentEvent, Model, Status};

#[allow(clippy::needless_range_loop)]
#[path = "common/builder.rs"]
mod builder;
use builder::Builder;

/// Disable CBC's built-in heuristics while keeping `heuristicsOnOff` enabled
/// so `ColloMailboxHeuristic` remains active and CBC relies on branch-and-bound
/// + our injected incumbents instead of solving the test MIP at root.
fn disable_builtin_heuristics(model: &mut Model) {
    model.set_disable_cuts(true);
    for key in [
        "roundingHeuristic",
        "feasibilityPump",
        "DivingSome",
        "combineSolutions",
        "combine2Solutions",
        "Rens",
        "Rins",
        "Dins",
        "proximitySearch",
        "greedyHeuristic",
        "localTreeSearch",
        "randomizedRounding",
    ] {
        model.set_parameter(key, "off");
    }
}

/// Build a minimization 2-constraint covering instance with preprocessing
/// reductions (fixed var, doubleton equality, clique constraints), a continuous
/// overshoot variable (testing Clp continuous completion), and a real LP-IP
/// integrality gap so B&B alone does not reach `opt_obj` within a tight node
/// budget.
fn build_minimize_instance() -> (Builder, Vec<f64>, Vec<f64>) {
    // 20 binaries + 1 continuous overshoot variable `y`:
    //   x0 fixed to 1 (cost 50.0 -> large preprocessing offset)
    //   x1 - x2 = 0 (doubleton substitution)
    //   x3 + x4 <= 1, x5 + x6 <= 1 (clique constraints)
    //   x7..x19: surviving free binary columns
    //
    // Two conflicting covering rows with weights all multiples of 4 and
    // targets `opt_w - 3` so LP relaxation achieves `y = 0` with fractional
    // variables while integer covers must overshoot by at least 3 on each row.
    let w1: [f64; 20] = [
        8.0, // x0 (fixed = 1)
        12.0, 16.0, // x1 == x2
        20.0, 24.0, // clique x3 + x4 <= 1
        28.0, 32.0, // clique x5 + x6 <= 1
        12.0, 16.0, 20.0, 24.0, 28.0, 32.0, 36.0, 40.0, 44.0, 48.0, 52.0, 56.0, 60.0,
    ];
    let w2: [f64; 20] = [
        8.0, // x0 (fixed = 1)
        16.0, 12.0, // x1 == x2
        28.0, 20.0, // clique
        24.0, 36.0, // clique
        44.0, 40.0, 36.0, 32.0, 28.0, 24.0, 20.0, 16.0, 12.0, 52.0, 48.0, 20.0, 16.0,
    ];
    let n = 21; // 20 binaries + 1 continuous overshoot `y`
    let mut obj = vec![0.0; n];
    obj[0] = 50.0;
    for i in 1..20 {
        obj[i] = w1[i] + w2[i];
    }
    obj[20] = 2.0; // continuous overshoot penalty

    let mut b = Builder::new(n, 1, obj);
    b.is_integer[20] = 0;
    b.col_lb[20] = 0.0;
    b.col_ub[20] = 5000.0;
    b.fix(0, 1.0);

    // Constructed tight cover hitting both covering targets with minimal overshoot `y = 3.0`.
    let opt_indices = [0usize, 1, 2, 3, 6, 8, 10, 13, 15, 18];
    let opt_w1: f64 = opt_indices.iter().map(|&i| w1[i]).sum();
    let opt_w2: f64 = opt_indices.iter().map(|&i| w2[i]).sum();
    let target1 = opt_w1 - 3.0;
    let target2 = opt_w2 - 3.0;

    // Covering rows: sum w1_i x_i >= target1, sum w2_i x_i >= target2
    let mut cover1 = vec![0.0; n];
    cover1[..20].copy_from_slice(&w1);
    b.add_row(cover1, target1, f64::INFINITY);

    let mut cover2 = vec![0.0; n];
    cover2[..20].copy_from_slice(&w2);
    b.add_row(cover2, target2, f64::INFINITY);

    // Overshoot row: sum w1_i x_i - y <= target1  (so optimal y = max(0, w1(x) - target1) = 3.0)
    let mut overshoot = vec![0.0; n];
    overshoot[..20].copy_from_slice(&w1);
    overshoot[20] = -1.0;
    b.add_row(overshoot, f64::NEG_INFINITY, target1);

    // Doubleton equality: x1 - x2 = 0
    let mut eq = vec![0.0; n];
    eq[1] = 1.0;
    eq[2] = -1.0;
    b.add_row(eq, 0.0, 0.0);

    // Clique constraints
    for &(u, v) in &[(3usize, 4usize), (5, 6)] {
        let mut clique = vec![0.0; n];
        clique[u] = 1.0;
        clique[v] = 1.0;
        b.add_row(clique, f64::NEG_INFINITY, 1.0);
    }

    let mut opt_sol = vec![0.0; n];
    for &i in &opt_indices {
        opt_sol[i] = 1.0;
    }
    opt_sol[20] = opt_w1 - target1; // 3.0
    b.assert_feasible(&opt_sol);

    // Deliberately suboptimal feasible solution (heavy overshoot).
    let mut subopt_sol = vec![0.0; n];
    subopt_sol[0] = 1.0;
    subopt_sol[1] = 1.0;
    subopt_sol[2] = 1.0;
    subopt_sol[3] = 1.0;
    subopt_sol[5] = 1.0;
    subopt_sol[7..20].fill(1.0);
    let subopt_w1: f64 = (0..20).map(|i| w1[i] * subopt_sol[i]).sum();
    subopt_sol[20] = subopt_w1 - target1;
    b.assert_feasible(&subopt_sol);

    (b, opt_sol, subopt_sol)
}

/// Build a maximization 2-constraint knapsack with preprocessing reductions
/// (fixed var, doubleton equality, clique constraints) and a real integrality
/// gap so branch-and-bound alone does not find `opt_sol` within a short node
/// budget, while live injection improves the incumbent immediately.
fn build_maximize_instance() -> (Builder, Vec<f64>, Vec<f64>) {
    // 20 binaries:
    //   x0: fixed to 1 (obj coeff 100.0 -> large preprocessing offset)
    //   x1 == x2: doubleton substitution
    //   x3 + x4 <= 1, x5 + x6 <= 1: clique constraints
    //   x7..x19: surviving free binary columns
    //
    // Two knapsack rows with slightly conflicting weights (all multiples of 4)
    // and capacities `opt_sum + 3` so LP relaxation strictly beats every
    // integer solution by >= 3 and B&B must branch extensively.
    let w1: [f64; 20] = [
        8.0, // x0 (fixed = 1)
        12.0, 16.0, // x1 == x2
        20.0, 24.0, // clique x3 + x4 <= 1
        28.0, 32.0, // clique x5 + x6 <= 1
        12.0, 16.0, 20.0, 24.0, 28.0, 32.0, 36.0, 40.0, 44.0, 48.0, 52.0, 56.0, 60.0,
    ];
    let w2: [f64; 20] = [
        8.0, // x0 (fixed = 1)
        16.0, 12.0, // x1 == x2
        28.0, 20.0, // clique
        24.0, 36.0, // clique
        44.0, 40.0, 36.0, 32.0, 28.0, 24.0, 20.0, 16.0, 12.0, 52.0, 48.0, 20.0, 16.0,
    ];
    let n = 20;
    let mut obj = vec![0.0; n];
    obj[0] = 100.0;
    for i in 1..n {
        // Value equals sum of both weights so hitting both capacities tightly
        // is uniquely rewarded while any single-row slack loses value.
        obj[i] = w1[i] + w2[i];
    }

    let mut b = Builder::new(n, -1, obj);
    b.fix(0, 1.0);

    // Constructed tight high-value solution hitting both capacities tightly.
    let opt_indices = [0usize, 1, 2, 3, 6, 8, 10, 13, 15, 18];
    let opt_w1: f64 = opt_indices.iter().map(|&i| w1[i]).sum();
    let opt_w2: f64 = opt_indices.iter().map(|&i| w2[i]).sum();
    let cap1 = opt_w1 + 3.0;
    let cap2 = opt_w2 + 3.0;

    b.add_row(w1.to_vec(), f64::NEG_INFINITY, cap1);
    b.add_row(w2.to_vec(), f64::NEG_INFINITY, cap2);

    // Doubleton equality: x1 - x2 = 0
    let mut eq = vec![0.0; n];
    eq[1] = 1.0;
    eq[2] = -1.0;
    b.add_row(eq, 0.0, 0.0);

    // Clique constraints
    for &(u, v) in &[(3usize, 4usize), (5, 6)] {
        let mut clique = vec![0.0; n];
        clique[u] = 1.0;
        clique[v] = 1.0;
        b.add_row(clique, f64::NEG_INFINITY, 1.0);
    }

    let mut opt_sol = vec![0.0; n];
    for &i in &opt_indices {
        opt_sol[i] = 1.0;
    }
    b.assert_feasible(&opt_sol);

    // Deliberately suboptimal feasible start: only x0 = 1 (value 100).
    let mut subopt_sol = vec![0.0; n];
    subopt_sol[0] = 1.0;
    b.assert_feasible(&subopt_sol);

    (b, opt_sol, subopt_sol)
}

fn eval_obj(b: &Builder, sol: &[f64]) -> f64 {
    b.obj.iter().zip(sol).map(|(c, x)| c * x).sum()
}

#[test]
fn live_inject_with_preprocessing_after_first_incumbent_minimize() {
    let (b, opt_sol, subopt_sol) = build_minimize_instance();
    let opt_obj = eval_obj(&b, &opt_sol);
    let subopt_obj = eval_obj(&b, &subopt_sol);
    assert!(subopt_obj > opt_obj + 10.0);

    let desc = b.build();

    // 1. Control run WITHOUT injection stopped at node 15: prove B&B alone has
    //    NOT reached `opt_obj` within this tight node budget.
    let mut control = Model::new();
    control.load_problem(&desc);
    control.set_log_level(0);
    disable_builtin_heuristics(&mut control);
    control.set_mip_start(&subopt_sol);

    let mut control_best = f64::INFINITY;
    let control_res = control.solve_with_control(|p| {
        if let IncumbentEvent::Reconstructed { objective, .. } = &p.incumbent {
            control_best = control_best.min(*objective);
        }
        if p.event_type != EventType::Tick && p.node_count >= 15 {
            return CallbackResponse::stop();
        }
        CallbackResponse::continue_solving()
    });
    assert!(
        control_best > opt_obj + 1e-4 && control_res.obj_value > opt_obj + 1e-4,
        "control run should not have reached opt_obj {opt_obj} within 15 nodes \
         (got control_best={control_best}, final={})",
        control_res.obj_value
    );

    // 2. Live-injected run: wait for a suboptimal incumbent (so `postProcess`
    //    already ran) and node >= 5, then inject `opt_sol` with a deliberately
    //    CORRUPTED continuous value `y = 999.0` so acceptance proves Clp
    //    continuous completion recomputed `y = 3.0`.
    let mut injected_sol = opt_sol.clone();
    injected_sol[20] = 999.0; // deliberately wrong continuous variable

    let mut model = Model::new();
    model.load_problem(&desc);
    model.set_log_level(0);
    disable_builtin_heuristics(&mut model);
    model.set_mip_start(&subopt_sol);

    let mut saw_suboptimal_incumbent = false;
    let mut inject_node: Option<i32> = None;
    let mut accept_node: Option<i32> = None;
    let mut accepted_continuous_y: Option<f64> = None;

    let result = model.solve_with_control(|p| {
        if let IncumbentEvent::Reconstructed {
            objective,
            solution,
        } = &p.incumbent
        {
            b.assert_feasible(solution);
            if inject_node.is_none() && *objective > opt_obj + 1e-4 {
                saw_suboptimal_incumbent = true;
            }
            if inject_node.is_some() && accept_node.is_none() && (*objective - opt_obj).abs() < 1e-4
            {
                accept_node = Some(p.node_count);
                accepted_continuous_y = Some(solution[20]);
            }
        }

        if p.event_type == EventType::Tick {
            return CallbackResponse::continue_solving();
        }

        if saw_suboptimal_incumbent
            && inject_node.is_none()
            && p.event_type == EventType::TreeStatus
            && p.node_count >= 5
        {
            inject_node = Some(p.node_count);
            return CallbackResponse::inject_and_continue(injected_sol.clone());
        }

        if let Some(inj) = inject_node
            && p.node_count >= inj + 5
        {
            return CallbackResponse::stop();
        }

        CallbackResponse::continue_solving()
    });

    assert!(
        matches!(result.status, Status::Stopped | Status::Optimal),
        "unexpected status: {:?}",
        result.status
    );
    let final_sol = result.solution.expect("expected final solution");
    b.assert_feasible(&final_sol);
    assert!(
        (result.obj_value - opt_obj).abs() < 1e-5,
        "expected optimal obj {opt_obj}, got {}",
        result.obj_value
    );
    assert!(
        saw_suboptimal_incumbent,
        "expected CBC to report a suboptimal incumbent first (exercising postProcess before inject)"
    );
    let inj = inject_node.expect("expected live injection to trigger");
    let acc = accept_node.expect("expected live-injected incumbent to be accepted");
    assert!(
        acc <= inj + 2,
        "expected immediate acceptance by ColloMailboxHeuristic (inject_node={inj}, accept_node={acc})"
    );
    let repaired_y = accepted_continuous_y.expect("expected accepted continuous variable");
    assert!(
        (repaired_y - 3.0).abs() < 1e-5,
        "expected Clp continuous completion to repair y from 999.0 to 3.0, got {repaired_y}"
    );
}

#[test]
fn live_inject_with_preprocessing_after_first_incumbent_maximize() {
    let (b, opt_sol, subopt_sol) = build_maximize_instance();
    let opt_obj = eval_obj(&b, &opt_sol);
    let subopt_obj = eval_obj(&b, &subopt_sol);
    assert!(subopt_obj < opt_obj - 10.0);

    let desc = b.build();

    // 1. Control run WITHOUT injection stopped at node 15: prove B&B alone has
    //    NOT reached `opt_obj` within this tight node budget.
    let mut control = Model::new();
    control.load_problem(&desc);
    control.set_log_level(0);
    disable_builtin_heuristics(&mut control);
    control.set_mip_start(&subopt_sol);

    let mut control_best = f64::NEG_INFINITY;
    let control_res = control.solve_with_control(|p| {
        if let IncumbentEvent::Reconstructed { objective, .. } = &p.incumbent {
            control_best = control_best.max(*objective);
        }
        if p.event_type != EventType::Tick && p.node_count >= 15 {
            return CallbackResponse::stop();
        }
        CallbackResponse::continue_solving()
    });
    assert!(
        control_best < opt_obj - 1e-4 && control_res.obj_value < opt_obj - 1e-4,
        "control run should not have reached opt_obj {opt_obj} within 15 nodes \
         (got control_best={control_best}, final={})",
        control_res.obj_value
    );

    // 2. Live-injected run: wait for a suboptimal incumbent (so `postProcess`
    //    already ran) and node >= 5, then inject `opt_sol` and assert
    //    immediate acceptance (`accept_node <= inject_node + 2`).
    let mut model = Model::new();
    model.load_problem(&desc);
    model.set_log_level(0);
    disable_builtin_heuristics(&mut model);
    model.set_mip_start(&subopt_sol);

    let mut saw_suboptimal_incumbent = false;
    let mut inject_node: Option<i32> = None;
    let mut accept_node: Option<i32> = None;

    let result = model.solve_with_control(|p| {
        if let IncumbentEvent::Reconstructed {
            objective,
            solution,
        } = &p.incumbent
        {
            b.assert_feasible(solution);
            if inject_node.is_none() && *objective < opt_obj - 1e-4 {
                saw_suboptimal_incumbent = true;
            }
            if inject_node.is_some() && accept_node.is_none() && (*objective - opt_obj).abs() < 1e-4
            {
                accept_node = Some(p.node_count);
            }
        }

        if p.event_type == EventType::Tick {
            return CallbackResponse::continue_solving();
        }

        if saw_suboptimal_incumbent
            && inject_node.is_none()
            && p.event_type == EventType::TreeStatus
            && p.node_count >= 5
        {
            inject_node = Some(p.node_count);
            return CallbackResponse::inject_and_continue(opt_sol.clone());
        }

        if let Some(inj) = inject_node
            && p.node_count >= inj + 5
        {
            return CallbackResponse::stop();
        }

        CallbackResponse::continue_solving()
    });

    assert!(
        matches!(result.status, Status::Stopped | Status::Optimal),
        "unexpected status: {:?}",
        result.status
    );
    let final_sol = result.solution.expect("expected final solution");
    b.assert_feasible(&final_sol);
    assert!(
        (result.obj_value - opt_obj).abs() < 1e-5,
        "expected optimal obj {opt_obj}, got {}",
        result.obj_value
    );
    assert!(
        saw_suboptimal_incumbent,
        "expected CBC to report a suboptimal incumbent first (exercising postProcess before inject)"
    );
    let inj = inject_node.expect("expected live injection to trigger");
    let acc = accept_node.expect("expected live-injected incumbent to be accepted");
    assert!(
        acc <= inj + 2,
        "expected immediate acceptance by ColloMailboxHeuristic (inject_node={inj}, accept_node={acc})"
    );
}

#[test]
fn live_inject_rejects_invalid_and_worse_solutions() {
    let (b, opt_sol, subopt_sol) = build_maximize_instance();
    let opt_obj = eval_obj(&b, &opt_sol);

    // Invalid / non-improving candidates mutating SURVIVING (non-fixed,
    // non-doubleton) columns (x7..x19) so every guard in `ColloMailboxHeuristic`
    // is exercised on live preprocessed columns:
    let wrong_length = vec![1.0, 0.0];

    // Row-infeasible on surviving columns (x0..x6 valid, x7..x19 all set to 1.0,
    // massively violating both knapsack rows while keeping a huge fake obj).
    let mut infeasible_surviving = subopt_sol.clone();
    infeasible_surviving[7..20].fill(1.0);

    // NaN on surviving column x7.
    let mut nan_sol = opt_sol.clone();
    nan_sol[7] = f64::NAN;

    // Out-of-bounds value on surviving binary column x7 (5.0 not in [0, 1]).
    let mut bound_violation = opt_sol.clone();
    bound_violation[7] = 5.0;

    let desc = b.build();

    // Baseline control run stopped at node 20 so we know the exact unassisted
    // incumbent ceiling within the same tight node budget.
    let mut control = Model::new();
    control.load_problem(&desc);
    control.set_log_level(0);
    disable_builtin_heuristics(&mut control);
    control.set_mip_start(&subopt_sol);

    let mut control_best = f64::NEG_INFINITY;
    control.solve_with_control(|p| {
        if let IncumbentEvent::Reconstructed { objective, .. } = &p.incumbent {
            control_best = control_best.max(*objective);
        }
        if p.event_type != EventType::Tick && p.node_count >= 20 {
            return CallbackResponse::stop();
        }
        CallbackResponse::continue_solving()
    });
    assert!(
        control_best < opt_obj - 1e-4,
        "control should stay below opt_obj {opt_obj} within 20 nodes, got {control_best}"
    );

    // Inject each invalid/worse candidate at distinct tree nodes (2, 5, 8, 11, 14)
    // so `ColloMailboxHeuristic::solution` evaluates every single one.
    let mut model = Model::new();
    model.load_problem(&desc);
    model.set_log_level(0);
    disable_builtin_heuristics(&mut model);
    model.set_mip_start(&subopt_sol);

    let stage_nodes = [2, 5, 8, 11, 14];
    let mut stage = 0usize;
    let mut best_seen = f64::NEG_INFINITY;

    let result = model.solve_with_control(|p| {
        if let IncumbentEvent::Reconstructed {
            objective,
            solution,
        } = &p.incumbent
        {
            b.assert_feasible(solution);
            assert!(
                *objective >= best_seen - 1e-6,
                "incumbent degraded from {best_seen} to {objective}"
            );
            best_seen = best_seen.max(*objective);
        }

        if p.event_type == EventType::Tick {
            return CallbackResponse::continue_solving();
        }

        if stage < stage_nodes.len() && p.node_count >= stage_nodes[stage] {
            let candidate = match stage {
                0 => wrong_length.clone(),
                1 => infeasible_surviving.clone(),
                2 => nan_sol.clone(),
                3 => bound_violation.clone(),
                4 => subopt_sol.clone(),
                _ => unreachable!(),
            };
            stage += 1;
            return CallbackResponse::inject_and_continue(candidate);
        }

        if p.node_count >= 20 {
            return CallbackResponse::stop();
        }

        CallbackResponse::continue_solving()
    });

    assert_eq!(
        stage, 5,
        "expected all 5 invalid/worse injection stages to execute, got {stage}"
    );
    let final_sol = result.solution.expect("expected feasible incumbent");
    b.assert_feasible(&final_sol);
    assert!(
        (result.obj_value - control_best).abs() < 1e-5,
        "invalid/worse injections must not alter incumbent trajectory \
         (expected control_best={control_best}, got {})",
        result.obj_value
    );
}

#[test]
fn callback_panic_unwinds_cleanly_without_poisoning_lock() {
    let (b, _opt_sol, subopt_sol) = build_maximize_instance();
    let desc = b.build();

    let panic_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut model = Model::new();
        model.load_problem(&desc);
        model.set_log_level(0);
        disable_builtin_heuristics(&mut model);
        model.set_mip_start(&subopt_sol);

        let _ = model.solve_with_control(|_| -> CallbackResponse {
            panic!("intentional callback panic");
        });
    }));

    assert!(panic_res.is_err(), "expected callback panic to propagate");

    // Subsequent solves must still acquire CBC_LOCK cleanly (no lock poisoning).
    let mut small = Builder::new(2, -1, vec![1.0, 2.0]);
    small.add_row(vec![1.0, 1.0], f64::NEG_INFINITY, 1.0);
    let mut model = Model::new();
    model.load_problem(&small.build());
    model.set_log_level(0);
    let res = model.solve();
    assert_eq!(res.status, Status::Optimal);
    assert!((res.obj_value - 2.0).abs() < 1e-6);
}

#[test]
fn live_inject_works_with_heuristics_on_off_disabled() {
    // Regression pin for dual-focused CBC mode (`-heuristicsOnOff off`):
    // disabling CBC's built-in primal heuristics must NOT disable our custom
    // `ColloMailboxHeuristic`, which must still accept live-injected incumbents
    // immediately on preprocessed models.
    let (b, opt_sol, subopt_sol) = build_minimize_instance();
    let opt_obj = eval_obj(&b, &opt_sol);
    let desc = b.build();

    let mut model = Model::new();
    model.load_problem(&desc);
    model.set_log_level(0);
    model.set_disable_cuts(true);
    model.set_disable_heuristics(true);
    model.set_mip_start(&subopt_sol);

    let mut inject_node: Option<i32> = None;
    let mut accept_node: Option<i32> = None;

    let result = model.solve_with_control(|p| {
        if let IncumbentEvent::Reconstructed {
            objective,
            solution,
        } = &p.incumbent
        {
            b.assert_feasible(solution);
            if inject_node.is_some() && accept_node.is_none() && (*objective - opt_obj).abs() < 1e-4
            {
                accept_node = Some(p.node_count);
            }
        }

        if p.event_type == EventType::Tick {
            return CallbackResponse::continue_solving();
        }

        if inject_node.is_none() && p.event_type == EventType::TreeStatus && p.node_count >= 5 {
            inject_node = Some(p.node_count);
            return CallbackResponse::inject_and_continue(opt_sol.clone());
        }

        if let Some(inj) = inject_node
            && p.node_count >= inj + 5
        {
            return CallbackResponse::stop();
        }

        CallbackResponse::continue_solving()
    });

    assert!(matches!(result.status, Status::Stopped | Status::Optimal));
    let final_sol = result.solution.expect("expected final solution");
    b.assert_feasible(&final_sol);
    assert!((result.obj_value - opt_obj).abs() < 1e-5);
    let inj = inject_node.expect("expected live injection to trigger");
    let acc = accept_node
        .expect("ColloMailboxHeuristic must accept live injection under heuristicsOnOff=off");
    assert!(
        acc <= inj + 2,
        "expected immediate acceptance under heuristicsOnOff=off (inject_node={inj}, accept_node={acc})"
    );
}
