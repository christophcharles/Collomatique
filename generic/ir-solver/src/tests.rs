//! Comprehensive synthetic and edge-case test suite for [`crate::HeuristicSolver`].

use collomatique_model_ir::{
    BaseVarId, BoolLit, CompiledEvaluator, ConstraintExpr, ExtraDef, IrBuilder, IrModel, LinPred,
    NodeId, ObjectiveWeight, VarKind,
};

use crate::{
    BaseVarVisualState, CancelToken, Epoch, EpochPlan, HeuristicConfig, HeuristicSolver,
    IrSolverEvent, SolveError, SolveStatus, SolverPhase,
};

fn verify_solution_exact<B, E, C, O>(model: &IrModel<B, E, C, O>, values: &[i64], reported_obj: f64)
where
    B: std::hash::Hash + Eq + Clone,
    E: std::hash::Hash + Eq,
    C: Clone,
    O: Clone,
{
    let eval = CompiledEvaluator::from_model(model);
    let mut scratch = eval.new_scratch();
    let violations = eval.check(values, &mut scratch).unwrap();
    assert!(
        violations.is_empty(),
        "solution violated {} hard constraints: {:?}",
        violations.len(),
        violations
    );
    let exact_obj = eval.eval_objective(values, &mut scratch).unwrap();
    assert!(
        (exact_obj - reported_obj).abs() < 1e-6,
        "objective mismatch: reported {reported_obj}, exact {exact_obj}"
    );
}

fn verify_event_stream_invariants<B, E, C, O>(
    model: &IrModel<B, E, C, O>,
    events: &[IrSolverEvent],
    outcome: &crate::SolveOutcome,
) where
    B: std::hash::Hash + Eq + Clone,
    E: std::hash::Hash + Eq,
    C: Clone,
    O: Clone,
{
    assert!(
        events.len() >= 2,
        "expected at least final Snapshot + Finished, got {}",
        events.len()
    );
    assert!(
        matches!(events[events.len() - 2], IrSolverEvent::Snapshot(_)),
        "second-to-last event must be Snapshot, got {:?}",
        events[events.len() - 2]
    );
    assert_eq!(
        events.last(),
        Some(&IrSolverEvent::Finished(outcome.clone())),
        "last event must match returned SolveOutcome"
    );

    let mut prev_obj: Option<f64> = None;
    let mut prev_lns_iters: u64 = 0;
    let mut prev_lns_impr: u64 = 0;
    for ev in events {
        let stats = match ev {
            IrSolverEvent::Snapshot(snap) => &snap.stats,
            IrSolverEvent::Incumbent(inc) => &inc.stats,
            IrSolverEvent::Finished(out) => &out.stats,
            IrSolverEvent::ParetoArchive(_) => continue,
        };
        assert!(
            stats.lns_improvements <= stats.lns_iterations,
            "lns_improvements ({}) must not exceed lns_iterations ({}) on event {:?}",
            stats.lns_improvements,
            stats.lns_iterations,
            ev
        );
        assert!(
            stats.lns_iterations >= prev_lns_iters,
            "lns_iterations regressed from {prev_lns_iters} to {}",
            stats.lns_iterations
        );
        assert!(
            stats.lns_improvements >= prev_lns_impr,
            "lns_improvements regressed from {prev_lns_impr} to {}",
            stats.lns_improvements
        );
        prev_lns_iters = stats.lns_iterations;
        prev_lns_impr = stats.lns_improvements;

        if let IrSolverEvent::Incumbent(inc) = ev {
            verify_solution_exact(model, &inc.base_values, inc.objective);
            if let Some(prev) = prev_obj {
                assert!(
                    inc.objective < prev - 1e-9,
                    "incumbents must strictly improve: prev {prev}, next {}",
                    inc.objective
                );
            }
            prev_obj = Some(inc.objective);
        }
    }
    if let Some(best) = &outcome.best_solution {
        verify_solution_exact(model, &best.base_values, best.objective);
        assert_eq!(prev_obj, Some(best.objective));
    }
}

// ---------------------------------------------------------------------------
// 1. 8-Queens
// ---------------------------------------------------------------------------

#[test]
fn eight_queens_solved_and_verified() {
    const N: usize = 8;
    let mut b: IrBuilder<(usize, usize), &str, String> = IrBuilder::new();
    let mut q = [[None; N]; N];
    for (r, row) in q.iter_mut().enumerate() {
        for (c, cell) in row.iter_mut().enumerate() {
            *cell = Some(b.declare_base_var((r, c), VarKind::Bool).unwrap());
        }
    }
    let q = |r: usize, c: usize| q[r][c].unwrap();

    // Exactly 1 queen per row and per column.
    for r in 0..N {
        let terms: Vec<_> = (0..N).map(|c| (NodeId::Base(q(r, c)), 1)).collect();
        let e = b.lin_expr(terms, 0);
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::eq(e, 1)),
            format!("row_{r}"),
        );
    }
    for c in 0..N {
        let terms: Vec<_> = (0..N).map(|r| (NodeId::Base(q(r, c)), 1)).collect();
        let e = b.lin_expr(terms, 0);
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::eq(e, 1)),
            format!("col_{c}"),
        );
    }
    // At most 1 queen per diagonal.
    for d in -(N as isize - 1)..=(N as isize - 1) {
        let mut terms = Vec::new();
        for r in 0..N {
            let c = r as isize - d;
            if (0..N as isize).contains(&c) {
                terms.push((NodeId::Base(q(r, c as usize)), 1));
            }
        }
        if terms.len() >= 2 {
            let e = b.lin_expr(terms, 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::leq(e, 1)),
                format!("diag1_{d}"),
            );
        }
    }
    for s in 0..=(2 * N - 2) {
        let mut terms = Vec::new();
        for r in 0..N {
            if s >= r && s - r < N {
                terms.push((NodeId::Base(q(r, s - r)), 1));
            }
        }
        if terms.len() >= 2 {
            let e = b.lin_expr(terms, 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::leq(e, 1)),
                format!("diag2_{s}"),
            );
        }
    }

    let model = b.build().unwrap();
    let plan = EpochPlan {
        epochs: (0..N)
            .map(|r| Epoch {
                label: format!("Row {r}"),
                vars: (0..N).map(|c| q(r, c)).collect(),
                visual_week: Some(r),
            })
            .collect(),
    };
    let config = HeuristicConfig {
        stop_on_first_solution: true,
        ..Default::default()
    };

    let mut events = Vec::new();
    let outcome =
        HeuristicSolver::solve_with_events(&model, &plan, &config, &CancelToken::new(), |ev| {
            events.push(ev)
        })
        .unwrap();

    assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
    let sol = outcome.best_solution.as_ref().expect("8-queens is sat");
    verify_event_stream_invariants(&model, &events, &outcome);
    let total_queens: i64 = sol.base_values.iter().sum();
    assert_eq!(total_queens, N as i64);
}

// ---------------------------------------------------------------------------
// 2. 3-Coloring (SAT and UNSAT)
// ---------------------------------------------------------------------------

fn build_graph_coloring_model(
    num_nodes: usize,
    edges: &[(usize, usize)],
    num_colors: usize,
) -> (IrModel<(usize, usize), &str, String>, EpochPlan) {
    let mut b: IrBuilder<(usize, usize), &str, String> = IrBuilder::new();
    let mut v = vec![Vec::with_capacity(num_colors); num_nodes];
    for (u, row) in v.iter_mut().enumerate() {
        for c in 0..num_colors {
            row.push(b.declare_base_var((u, c), VarKind::Bool).unwrap());
        }
    }

    // Each vertex gets exactly one color.
    for (u, row) in v.iter().enumerate() {
        let terms: Vec<_> = row.iter().map(|&id| (NodeId::Base(id), 1)).collect();
        let e = b.lin_expr(terms, 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e, 1)), format!("v_{u}"));
    }
    // Adjacent vertices cannot share a color.
    for &(u, w) in edges {
        for (c, (&vu, &vw)) in v[u].iter().zip(v[w].iter()).enumerate() {
            let e = b.lin_expr([(NodeId::Base(vu), 1), (NodeId::Base(vw), 1)], 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::leq(e, 1)),
                format!("e_{u}_{w}_{c}"),
            );
        }
    }

    let model = b.build().unwrap();
    let plan = EpochPlan::single(&model);
    (model, plan)
}

#[test]
fn three_coloring_petersen_sat_and_k4_unsat() {
    // Petersen graph (10 vertices, chromatic number 3) -> SAT.
    let petersen_edges = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 4),
        (4, 0),
        (5, 7),
        (7, 9),
        (9, 6),
        (6, 8),
        (8, 5),
        (0, 5),
        (1, 6),
        (2, 7),
        (3, 8),
        (4, 9),
    ];
    let (sat_model, sat_plan) = build_graph_coloring_model(10, &petersen_edges, 3);
    let cfg = HeuristicConfig {
        stop_on_first_solution: true,
        ..Default::default()
    };
    let sat_out = HeuristicSolver::solve(&sat_model, &sat_plan, &cfg, &CancelToken::new()).unwrap();
    assert_eq!(sat_out.status, SolveStatus::FirstSolutionFound);
    let sol = sat_out.best_solution.as_ref().unwrap();
    verify_solution_exact(&sat_model, &sol.base_values, sol.objective);

    // K4 (4-clique, chromatic number 4) with 3 colors -> UNSAT.
    let k4_edges = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)];
    let (unsat_model, unsat_plan) = build_graph_coloring_model(4, &k4_edges, 3);
    let unsat_out =
        HeuristicSolver::solve(&unsat_model, &unsat_plan, &cfg, &CancelToken::new()).unwrap();
    assert_eq!(unsat_out.status, SolveStatus::Infeasible);
    assert!(unsat_out.best_solution.is_none());
}

// ---------------------------------------------------------------------------
// 3. Weighted Knapsack (optimization + anytime improvement)
// ---------------------------------------------------------------------------

#[test]
fn weighted_knapsack_optimizes_objective() {
    let weights = [6i64, 5, 4, 3, 2, 7, 5, 4];
    let profits = [11i64, 9, 8, 5, 4, 15, 10, 7];
    let capacity = 15i64;

    let mut b: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
    let vars: Vec<_> = (0..weights.len())
        .map(|i| b.declare_base_var(i, VarKind::Bool).unwrap())
        .collect();

    let cap_terms: Vec<_> = vars
        .iter()
        .zip(weights.iter())
        .map(|(&v, &w)| (NodeId::Base(v), w))
        .collect();
    let cap_expr = b.lin_expr(cap_terms, 0);
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::leq(cap_expr, capacity)),
        "cap",
    );

    // Minimize negative profit.
    for (&v, &p) in vars.iter().zip(profits.iter()) {
        let e = b.lin_expr([(NodeId::Base(v), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(-p), e, "profit");
    }

    let model = b.build().unwrap();
    let plan = EpochPlan::single(&model);

    // Compute exact brute-force optimum for reference.
    let mut best_exact = 0i64;
    for mask in 0..(1usize << weights.len()) {
        let mut w = 0i64;
        let mut p = 0i64;
        for i in 0..weights.len() {
            if (mask & (1 << i)) != 0 {
                w += weights[i];
                p += profits[i];
            }
        }
        if w <= capacity {
            best_exact = best_exact.max(p);
        }
    }

    let cfg = HeuristicConfig {
        stop_on_first_solution: false,
        max_restarts: Some(15),
        initial_noise: 0.15,
        ..Default::default()
    };
    let mut events = Vec::new();
    let outcome =
        HeuristicSolver::solve_with_events(&model, &plan, &cfg, &CancelToken::new(), |ev| {
            events.push(ev)
        })
        .unwrap();
    verify_event_stream_invariants(&model, &events, &outcome);
    let sol = outcome.best_solution.as_ref().unwrap();
    // Should reach at least 90% of optimal profit (and usually 100%).
    assert!(
        -sol.objective >= (best_exact as f64) * 0.9,
        "knapsack profit {} too far from exact optimum {best_exact}",
        -sol.objective
    );
}

// ---------------------------------------------------------------------------
// 4. 2-Epoch & 3-Epoch Adversarial Rollback Traps
// ---------------------------------------------------------------------------

#[test]
fn two_epoch_adversarial_rollback_trap_recovers_feasible_solution() {
    // Epoch 0: x in {0, 1}. Objective strongly prefers x = 0 (+100 * x).
    // Epoch 1: 3 pigeons y_0, y_1, y_2 into 2 holes + 1 extra hole unlocked ONLY when x = 1:
    //   each pigeon i: sum_h y_{i,h} == 1
    //   hole 0, 1: sum_i y_{i,h} <= 1
    //   hole 2:    sum_i y_{i,2} <= x   (so x = 0 makes Epoch 1 a 3-pigeons-in-2-holes trap!)
    // Root propagation cannot deduce x = 1 because 3 individual constraints are each locally satisfiable.
    let mut b: IrBuilder<String, &str, String, &str> = IrBuilder::new();
    let x = b.declare_base_var("x".into(), VarKind::Bool).unwrap();
    let e_obj = b.lin_expr([(NodeId::Base(x), 1)], 0);
    b.add_objective_tagged(ObjectiveWeight::integer(100), e_obj, "prefer_x_0");

    let mut y = [[None; 3]; 3];
    for (p, row) in y.iter_mut().enumerate() {
        for (h, cell) in row.iter_mut().enumerate() {
            *cell = Some(
                b.declare_base_var(format!("y_{p}_{h}"), VarKind::Bool)
                    .unwrap(),
            );
        }
    }
    let y = |p: usize, h: usize| y[p][h].unwrap();

    for p in 0..3 {
        let e = b.lin_expr(
            [
                (NodeId::Base(y(p, 0)), 1),
                (NodeId::Base(y(p, 1)), 1),
                (NodeId::Base(y(p, 2)), 1),
            ],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e, 1)), format!("p_{p}"));
    }
    for h in 0..2 {
        let e = b.lin_expr(
            [
                (NodeId::Base(y(0, h)), 1),
                (NodeId::Base(y(1, h)), 1),
                (NodeId::Base(y(2, h)), 1),
            ],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e, 1)), format!("h_{h}"));
    }
    // sum_p y_{p, 2} - x <= 0
    let e_h2 = b.lin_expr(
        [
            (NodeId::Base(y(0, 2)), 1),
            (NodeId::Base(y(1, 2)), 1),
            (NodeId::Base(y(2, 2)), 1),
            (NodeId::Base(x), -1),
        ],
        0,
    );
    b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e_h2, 0)), "h_2".into());

    let model = b.build().unwrap();
    let plan = EpochPlan {
        epochs: vec![
            Epoch {
                label: "E0".into(),
                vars: vec![x],
                visual_week: Some(0),
            },
            Epoch {
                label: "E1".into(),
                vars: (0..3).flat_map(|p| (0..3).map(move |h| y(p, h))).collect(),
                visual_week: Some(1),
            },
        ],
    };

    let cfg = HeuristicConfig {
        stop_on_first_solution: true,
        initial_noise: 0.0,
        ..Default::default()
    };
    let outcome = HeuristicSolver::solve(&model, &plan, &cfg, &CancelToken::new()).unwrap();
    assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
    assert!(
        outcome.stats.inter_epoch_rollbacks >= 1,
        "expected rollback from E1 to E0, stats: {:?}",
        outcome.stats
    );
    let sol = outcome.best_solution.as_ref().unwrap();
    assert_eq!(sol.base_values[x.index()], 1);
    verify_solution_exact(&model, &sol.base_values, sol.objective);
}

#[test]
fn three_epoch_adversarial_rollback_trap_escalates_past_middle_epoch() {
    // Epoch 0: a in {0, 1}, objective strongly prefers a = 0 (+1000 * a).
    // Epoch 1: 6 unconstrained free bools d_0..d_5 (64 combinations — far too many for
    //          naive single-epoch chronological rollback alone to enumerate if budget is tiny).
    // Epoch 2: 3 pigeons into (2 + a) holes -> infeasible whenever a = 0!
    // Escalating rollback_depth (1 -> 2) jumps past Epoch 1 back to Epoch 0 and finds a = 1.
    let mut b: IrBuilder<String, &str, String, &str> = IrBuilder::new();
    let a = b.declare_base_var("a".into(), VarKind::Bool).unwrap();
    let ea = b.lin_expr([(NodeId::Base(a), 1)], 0);
    b.add_objective_tagged(ObjectiveWeight::integer(1000), ea, "prefer_a_0");

    let dummies: Vec<_> = (0..6)
        .map(|i| b.declare_base_var(format!("d_{i}"), VarKind::Bool).unwrap())
        .collect();

    let mut y = [[None; 3]; 3];
    for (p, row) in y.iter_mut().enumerate() {
        for (h, cell) in row.iter_mut().enumerate() {
            *cell = Some(
                b.declare_base_var(format!("y_{p}_{h}"), VarKind::Bool)
                    .unwrap(),
            );
        }
    }
    let y = |p: usize, h: usize| y[p][h].unwrap();

    for p in 0..3 {
        let e = b.lin_expr(
            [
                (NodeId::Base(y(p, 0)), 1),
                (NodeId::Base(y(p, 1)), 1),
                (NodeId::Base(y(p, 2)), 1),
            ],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e, 1)), format!("p_{p}"));
    }
    for h in 0..2 {
        let e = b.lin_expr(
            [
                (NodeId::Base(y(0, h)), 1),
                (NodeId::Base(y(1, h)), 1),
                (NodeId::Base(y(2, h)), 1),
            ],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e, 1)), format!("h_{h}"));
    }
    // !a => sum_p y_{p, 2} <= 0 (so a = 0 disables hole 2 without giving demand_pressure to a).
    let e_h2 = b.lin_expr(
        [
            (NodeId::Base(y(0, 2)), 1),
            (NodeId::Base(y(1, 2)), 1),
            (NodeId::Base(y(2, 2)), 1),
        ],
        0,
    );
    b.add_constraint(
        ConstraintExpr::Implies {
            cond: BoolLit::Neg(NodeId::Base(a)),
            target: LinPred::leq(e_h2, 0),
        },
        "h_2_disabled_if_not_a".into(),
    );
    // Hole 2 also has capacity <= 1 when enabled.
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::leq(e_h2, 1)),
        "h_2_cap".into(),
    );

    let model = b.build().unwrap();
    let plan = EpochPlan {
        epochs: vec![
            Epoch {
                label: "E0".into(),
                vars: vec![a],
                visual_week: Some(0),
            },
            Epoch {
                label: "E1".into(),
                vars: dummies,
                visual_week: Some(1),
            },
            Epoch {
                label: "E2".into(),
                vars: (0..3).flat_map(|p| (0..3).map(move |h| y(p, h))).collect(),
                visual_week: Some(2),
            },
        ],
    };

    let cfg = HeuristicConfig {
        stop_on_first_solution: true,
        epoch_backtrack_budget: 16,
        luby_unit: 128,
        initial_noise: 0.05,
        ..Default::default()
    };
    let outcome = HeuristicSolver::solve(&model, &plan, &cfg, &CancelToken::new()).unwrap();
    assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
    assert!(outcome.stats.inter_epoch_rollbacks >= 2);
    let sol = outcome.best_solution.as_ref().unwrap();
    assert_eq!(sol.base_values[a.index()], 1);
    verify_solution_exact(&model, &sol.base_values, sol.objective);
}

// ---------------------------------------------------------------------------
// 5. Multi-Epoch Pigeonhole UNSAT & Incomplete Search Soundness Guard
// ---------------------------------------------------------------------------

fn build_multi_epoch_pigeonhole(
    pigeons: usize,
    holes: usize,
) -> (IrModel<(usize, usize), &'static str, String>, EpochPlan) {
    let mut b: IrBuilder<(usize, usize), &str, String> = IrBuilder::new();
    let mut vars = vec![Vec::with_capacity(holes); pigeons];
    for (p, row) in vars.iter_mut().enumerate() {
        for h in 0..holes {
            row.push(b.declare_base_var((p, h), VarKind::Bool).unwrap());
        }
    }
    for (p, row) in vars.iter().enumerate() {
        let terms: Vec<_> = row.iter().map(|&v| (NodeId::Base(v), 1)).collect();
        let e = b.lin_expr(terms, 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e, 1)), format!("p_{p}"));
    }
    for h in 0..holes {
        let terms: Vec<_> = vars.iter().map(|row| (NodeId::Base(row[h]), 1)).collect();
        let e = b.lin_expr(terms, 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e, 1)), format!("h_{h}"));
    }

    let model = b.build().unwrap();
    let plan = EpochPlan {
        epochs: (0..pigeons)
            .map(|p| Epoch {
                label: format!("Pigeon {p}"),
                vars: vars[p].clone(),
                visual_week: Some(p),
            })
            .collect(),
    };
    (model, plan)
}

#[test]
fn multi_epoch_pigeonhole_proves_infeasible_when_complete_and_stopped_when_incomplete() {
    // 4 pigeons in 3 holes across 4 epochs.
    let (model, plan) = build_multi_epoch_pigeonhole(4, 3);

    // With large budgets so no incomplete cutoff or multi-epoch jump happens: exact Infeasible.
    // Wait: on 4 pigeons in 3 holes, consecutive_epoch_failures[3] would escalate to rollback_depth=2
    // after 2 failures of epoch 3; so test exact completeness on 3 pigeons in 2 holes (3 epochs,
    // epoch 2 fails at most twice; wait: on 2 epochs or with single epoch it never does depth > 1).
    let (small_model, small_plan) = build_multi_epoch_pigeonhole(3, 2);
    let exact_single_cfg = HeuristicConfig {
        epoch_backtrack_budget: 10_000,
        luby_unit: 10_000,
        ..Default::default()
    };
    let single_out = HeuristicSolver::solve(
        &small_model,
        &EpochPlan::single(&small_model),
        &exact_single_cfg,
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(single_out.status, SolveStatus::Infeasible);
    assert!(single_out.best_solution.is_none());

    // Multi-epoch 3 pigeons in 2 holes: epoch 0 has 2 choices, epoch 1 has 1 forced choice
    // (0 decisions!), epoch 2 fails chronologically -> pops epoch 0's alt branch -> fails ->
    // wait: on 2nd failure of epoch 2, rollback_depth becomes 2 (incomplete). So let's test
    // BOTH:
    // (a) 2-epoch 3-pigeons-in-2-holes (rollback_depth clamped to min(e)=1 -> ALWAYS exact Infeasible!)
    let two_ep_plan = EpochPlan {
        epochs: vec![
            Epoch {
                label: "P0_P1".into(),
                vars: [
                    small_plan.epochs[0].vars.clone(),
                    small_plan.epochs[1].vars.clone(),
                ]
                .concat(),
                visual_week: Some(0),
            },
            small_plan.epochs[2].clone(),
        ],
    };
    let two_ep_out = HeuristicSolver::solve(
        &small_model,
        &two_ep_plan,
        &exact_single_cfg,
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(two_ep_out.status, SolveStatus::Infeasible);

    // (b) Soundness guard: tiny budget / max_restarts on 4-pigeons-in-3-holes MUST return Stopped,
    //     NEVER a false Infeasible after incomplete cuts!
    let incomplete_cfg = HeuristicConfig {
        epoch_backtrack_budget: 1,
        luby_unit: 4,
        max_restarts: Some(2),
        ..Default::default()
    };
    let inc_out =
        HeuristicSolver::solve(&model, &plan, &incomplete_cfg, &CancelToken::new()).unwrap();
    assert_eq!(inc_out.status, SolveStatus::Stopped);
    assert!(inc_out.best_solution.is_none());
}

// ---------------------------------------------------------------------------
// 6. Free-Group BoolDot + Periodicity Demand Pressure
// ---------------------------------------------------------------------------

#[test]
fn free_group_bool_dot_periodicity_solved_via_demand_pressure() {
    // 4 students, 2 groups (each student in exactly 1 group, each group size 2),
    // 4 weeks, 2 slots per week.
    // StudentAtInterrogation(s, slot, w) = BoolDot([(StudentInGroup(s, g), GroupInInterrogation(g, slot, w))])
    // Periodicity: each student must attend >= 1 interrogation in weeks 0..2 and >= 1 in weeks 2..4.
    // Slot capacity: <= 1 group per (slot, w).
    // Objective: +100 per GroupInInterrogation (strongly biases toward 0 without demand pressure!).
    const S: usize = 4;
    const G: usize = 2;
    const W: usize = 4;
    const SLOTS: usize = 2;

    let mut b: IrBuilder<String, String, String, &str> = IrBuilder::new();
    let mut sig = vec![vec![None; G]; S];
    for (s, row) in sig.iter_mut().enumerate() {
        for (g, cell) in row.iter_mut().enumerate() {
            *cell = Some(
                b.declare_base_var(format!("sig_{s}_{g}"), VarKind::Bool)
                    .unwrap(),
            );
        }
    }
    let sig = |s: usize, g: usize| sig[s][g].unwrap();

    let mut gii = vec![vec![vec![None; W]; SLOTS]; G];
    for (g, g_arr) in gii.iter_mut().enumerate() {
        for (sl, sl_arr) in g_arr.iter_mut().enumerate() {
            for (w, cell) in sl_arr.iter_mut().enumerate() {
                let v = b
                    .declare_base_var(format!("gii_{g}_{sl}_{w}"), VarKind::Bool)
                    .unwrap();
                let e = b.lin_expr([(NodeId::Base(v), 1)], 0);
                b.add_objective_tagged(ObjectiveWeight::integer(100), e, "cost");
                *cell = Some(v);
            }
        }
    }
    let gii = |g: usize, sl: usize, w: usize| gii[g][sl][w].unwrap();

    // Each student in exactly 1 group; each group has 2 students.
    for s in 0..S {
        let terms: Vec<_> = (0..G).map(|g| (NodeId::Base(sig(s, g)), 1)).collect();
        let e = b.lin_expr(terms, 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e, 1)), format!("s_{s}"));
    }
    for g in 0..G {
        let terms: Vec<_> = (0..S).map(|s| (NodeId::Base(sig(s, g)), 1)).collect();
        let e = b.lin_expr(terms, 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e, 2)), format!("g_{g}"));
    }

    // Slot capacity <= 1 group.
    for w in 0..W {
        for sl in 0..SLOTS {
            let terms: Vec<_> = (0..G).map(|g| (NodeId::Base(gii(g, sl, w)), 1)).collect();
            let e = b.lin_expr(terms, 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::leq(e, 1)),
                format!("cap_{sl}_{w}"),
            );
        }
    }

    // StudentAtInterrogation via BoolDot + periodicity >= 1 per 2-week block.
    for s in 0..S {
        let mut sai = vec![vec![None; W]; SLOTS];
        for (sl, row) in sai.iter_mut().enumerate() {
            for (w, cell) in row.iter_mut().enumerate() {
                let pairs: Vec<_> = (0..G)
                    .map(|g| {
                        (
                            BoolLit::Pos(NodeId::Base(sig(s, g))),
                            BoolLit::Pos(NodeId::Base(gii(g, sl, w))),
                        )
                    })
                    .collect();
                let def = b.extra_bool_dot(pairs);
                *cell = Some(b.define_extra(format!("sai_{s}_{sl}_{w}"), def).unwrap());
            }
        }
        for block in 0..2 {
            let mut terms = Vec::new();
            for w in (block * 2)..(block * 2 + 2) {
                for row in &sai {
                    terms.push((NodeId::Extra(row[w].unwrap()), 1));
                }
            }
            let e = b.lin_expr(terms, 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::geq(e, 1)),
                format!("per_{s}_{block}"),
            );
        }
    }

    let model = b.build().unwrap();
    let mut epochs = vec![Epoch {
        label: "Groupes".into(),
        vars: (0..S)
            .flat_map(|s| (0..G).map(move |g| sig(s, g)))
            .collect(),
        visual_week: None,
    }];
    for w in 0..W {
        epochs.push(Epoch {
            label: format!("Semaine {}", w + 1),
            vars: (0..G)
                .flat_map(|g| (0..SLOTS).map(move |sl| gii(g, sl, w)))
                .collect(),
            visual_week: Some(w),
        });
    }
    let plan = EpochPlan { epochs };
    let cfg = HeuristicConfig {
        stop_on_first_solution: true,
        ..Default::default()
    };

    let outcome = HeuristicSolver::solve(&model, &plan, &cfg, &CancelToken::new()).unwrap();
    assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
    let sol = outcome.best_solution.as_ref().unwrap();
    verify_solution_exact(&model, &sol.base_values, sol.objective);
    // Minimum cost is 4 interrogations (2 groups * 2 blocks) * 100 = 400.
    assert!(
        sol.objective <= 600.0,
        "expected low-cost solution guided by demand + objective, got {}",
        sol.objective
    );
}

// ---------------------------------------------------------------------------
// 7. Deep ~25-layer IsLastTeacherSeen Chain (Iterative DAG Evaluation)
// ---------------------------------------------------------------------------

#[test]
fn deep_25_layer_is_last_teacher_seen_chain_avoids_consecutive_repeats() {
    // 1 group, 2 teachers (t=0, t=1), 25 weeks.
    // Every week the group attends exactly 1 teacher (x_{w,0} + x_{w,1} == 1),
    // with some weeks inactive? Keep all 25 weeks active (or alternating), and build
    // the exact Collomatique IsLastTeacherSeen recurrence:
    //   has_any_w = BoolOr([x_{w,0}, x_{w,1}])
    //   last_seen_{0, t} = x_{0, t}
    //   keep_{w, t} = BoolAnd([last_seen_{w-1, t}, !has_any_w])
    //   last_seen_{w, t} = BoolOr([x_{w, t}, keep_{w, t}])
    //   repeat_{w, t} = BoolAnd([x_{w, t}, last_seen_{w-1, t}])
    // Objective: minimize 100 * sum_{w>=1, t} repeat_{w, t}.
    // Depth of DAG is ~50 layers (2 extras per week * 25 weeks)!
    const WEEKS: usize = 25;
    let mut b: IrBuilder<String, String, String, &str> = IrBuilder::new();
    let mut x = [[None; 2]; WEEKS];
    for (w, row) in x.iter_mut().enumerate() {
        for (t, cell) in row.iter_mut().enumerate() {
            *cell = Some(
                b.declare_base_var(format!("x_{w}_{t}"), VarKind::Bool)
                    .unwrap(),
            );
        }
    }
    let x = |w: usize, t: usize| x[w][t].unwrap();

    // Every week pick exactly 1 teacher (on odd weeks every week active, or every week active).
    for w in 0..WEEKS {
        let e = b.lin_expr([(NodeId::Base(x(w, 0)), 1), (NodeId::Base(x(w, 1)), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e, 1)), format!("w_{w}"));
    }

    let mut last_seen = [NodeId::Base(x(0, 0)), NodeId::Base(x(0, 1))];
    for w in 1..WEEKS {
        let def_has_any = b.extra_bool_or([
            BoolLit::Pos(NodeId::Base(x(w, 0))),
            BoolLit::Pos(NodeId::Base(x(w, 1))),
        ]);
        let has_any = b.define_extra(format!("has_any_{w}"), def_has_any).unwrap();
        let mut next_last = [NodeId::Base(x(w, 0)), NodeId::Base(x(w, 1))];
        for t in 0..2 {
            let def_rep = b.extra_bool_and([
                BoolLit::Pos(NodeId::Base(x(w, t))),
                BoolLit::Pos(last_seen[t]),
            ]);
            let repeat = b.define_extra(format!("rep_{w}_{t}"), def_rep).unwrap();
            let e_rep = b.lin_expr([(NodeId::Extra(repeat), 1)], 0);
            b.add_objective_tagged(ObjectiveWeight::integer(100), e_rep, "repeat");

            let def_keep = b.extra_bool_and([
                BoolLit::Pos(last_seen[t]),
                BoolLit::Neg(NodeId::Extra(has_any)),
            ]);
            let keep = b.define_extra(format!("keep_{w}_{t}"), def_keep).unwrap();
            let def_ls = b.extra_bool_or([
                BoolLit::Pos(NodeId::Base(x(w, t))),
                BoolLit::Pos(NodeId::Extra(keep)),
            ]);
            let ls = b.define_extra(format!("ls_{w}_{t}"), def_ls).unwrap();
            next_last[t] = NodeId::Extra(ls);
        }
        last_seen = next_last;
    }

    let model = b.build().unwrap();
    let plan = EpochPlan {
        epochs: (0..WEEKS)
            .map(|w| Epoch {
                label: format!("W{w}"),
                vars: vec![x(w, 0), x(w, 1)],
                visual_week: Some(w),
            })
            .collect(),
    };
    let cfg = HeuristicConfig {
        stop_on_first_solution: true,
        initial_noise: 0.0,
        ..Default::default()
    };

    let outcome = HeuristicSolver::solve(&model, &plan, &cfg, &CancelToken::new()).unwrap();
    assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
    let sol = outcome.best_solution.as_ref().unwrap();
    verify_solution_exact(&model, &sol.base_values, sol.objective);
    // With full-depth iterative DAG scoring and zero noise, solver alternates teachers cleanly for 0 penalty!
    assert!(
        sol.objective.abs() < 1e-9,
        "expected 0 consecutive-teacher penalty, got {}",
        sol.objective
    );
}

// ---------------------------------------------------------------------------
// 8. Mini-Colloscope Multi-Epoch Model (Plan 4 §4.2 spec)
// ---------------------------------------------------------------------------

#[test]
fn mini_colloscope_multi_epoch_valid_and_anytime_improves() {
    // 6 groups, 2 subjects, 6 weeks, 2 slots (teachers) per subject per week.
    // Hard constraints:
    // - ExactlyPeriodic(2): each group has exactly 1 interrogation per 2-week block in each subject.
    // - OneInterrogationAtOnce: at most 1 interrogation per group per subject per week (and slot 0
    //   of subj 0 conflicts with slot 0 of subj 1 on same week).
    // - GroupCountPerInterrogationMin/Max: each slot takes 0..=2 groups (max 2).
    // - AvoidTwiceInARow (hard): for consecutive 2-week blocks (block b and b+1), a group cannot
    //   see the same teacher (slot t) in both blocks of the same subject.
    // Soft objective:
    // - TeacherRotation soft Abs: for each group, subject, teacher, penalize |count - 1.5| =>
    //   penalize |2*count - 3| (since each group has 3 interrogations over 6 weeks across 2 teachers,
    //   ideal split is 1 and 2, giving |2*1 - 3| + |2*2 - 3| = 2; unbalanced 0 and 3 gives 6).
    // - Small slot preference cost (+1 on slot 1) so initial greedy differs from optimal balanced.
    const GROUPS: usize = 6;
    const SUBJS: usize = 2;
    const WEEKS: usize = 6;
    const SLOTS: usize = 2;

    let mut b: IrBuilder<String, String, String, &str> = IrBuilder::new();
    let mut x = vec![vec![vec![vec![None; WEEKS]; SLOTS]; SUBJS]; GROUPS];
    for (g, g_arr) in x.iter_mut().enumerate() {
        for (s, s_arr) in g_arr.iter_mut().enumerate() {
            for (t, t_arr) in s_arr.iter_mut().enumerate() {
                for (w, cell) in t_arr.iter_mut().enumerate() {
                    let v = b
                        .declare_base_var(format!("g{g}_s{s}_t{t}_w{w}"), VarKind::Bool)
                        .unwrap();
                    if t == 1 {
                        let e = b.lin_expr([(NodeId::Base(v), 1)], 0);
                        b.add_objective_tagged(ObjectiveWeight::integer(1), e, "slot_cost");
                    }
                    *cell = Some(v);
                }
            }
        }
    }
    let x = |g: usize, s: usize, t: usize, w: usize| x[g][s][t][w].unwrap();

    // 1. ExactlyPeriodic(2): exactly 1 interrogation per 2-week block per (g, s).
    for g in 0..GROUPS {
        for s in 0..SUBJS {
            for blk in 0..(WEEKS / 2) {
                let mut terms = Vec::new();
                for w in (blk * 2)..(blk * 2 + 2) {
                    for t in 0..SLOTS {
                        terms.push((NodeId::Base(x(g, s, t, w)), 1));
                    }
                }
                let e = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::eq(e, 1)),
                    format!("per_g{g}_s{s}_b{blk}"),
                );
            }
        }
    }

    // 2. OneInterrogationAtOnce: slot 0 of subj 0 and slot 0 of subj 1 overlap in same week.
    for g in 0..GROUPS {
        for w in 0..WEEKS {
            let e = b.lin_expr(
                [
                    (NodeId::Base(x(g, 0, 0, w)), 1),
                    (NodeId::Base(x(g, 1, 0, w)), 1),
                ],
                0,
            );
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::leq(e, 1)),
                format!("once_g{g}_w{w}"),
            );
        }
    }

    // 3. GroupCountPerInterrogation Max = 2 (and Min = 1 on even weeks to tighten).
    for s in 0..SUBJS {
        for t in 0..SLOTS {
            for w in 0..WEEKS {
                let terms: Vec<_> = (0..GROUPS)
                    .map(|g| (NodeId::Base(x(g, s, t, w)), 1))
                    .collect();
                let e = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::leq(e, 2)),
                    format!("max_s{s}_t{t}_w{w}"),
                );
                if w % 2 == 0 {
                    b.add_constraint(
                        ConstraintExpr::Linear(LinPred::geq(e, 1)),
                        format!("min_s{s}_t{t}_w{w}"),
                    );
                }
            }
        }
    }

    // 4. AvoidTwiceInARow (hard) across consecutive 2-week blocks.
    for g in 0..GROUPS {
        for s in 0..SUBJS {
            for t in 0..SLOTS {
                for blk in 0..(WEEKS / 2 - 1) {
                    let terms = vec![
                        (NodeId::Base(x(g, s, t, blk * 2)), 1),
                        (NodeId::Base(x(g, s, t, blk * 2 + 1)), 1),
                        (NodeId::Base(x(g, s, t, (blk + 1) * 2)), 1),
                        (NodeId::Base(x(g, s, t, (blk + 1) * 2 + 1)), 1),
                    ];
                    let e = b.lin_expr(terms, 0);
                    b.add_constraint(
                        ConstraintExpr::Linear(LinPred::leq(e, 1)),
                        format!("notwice_g{g}_s{s}_t{t}_b{blk}"),
                    );
                }
            }
        }
    }

    // 5. TeacherRotation soft Abs: |2 * count(g, s, t) - 3|.
    for g in 0..GROUPS {
        for s in 0..SUBJS {
            for t in 0..SLOTS {
                let terms: Vec<_> = (0..WEEKS)
                    .map(|w| (NodeId::Base(x(g, s, t, w)), 2))
                    .collect();
                let diff = b.lin_expr(terms, -3);
                let dev = b
                    .define_extra(format!("rot_g{g}_s{s}_t{t}"), ExtraDef::Abs(diff))
                    .unwrap();
                let e_dev = b.lin_expr([(NodeId::Extra(dev), 1)], 0);
                b.add_objective_tagged(ObjectiveWeight::integer(50), e_dev, "rotation");
            }
        }
    }

    let model = b.build().unwrap();
    let plan = EpochPlan {
        epochs: (0..WEEKS)
            .map(|w| {
                let mut vars = Vec::new();
                for g in 0..GROUPS {
                    for s in 0..SUBJS {
                        for t in 0..SLOTS {
                            vars.push(x(g, s, t, w));
                        }
                    }
                }
                Epoch {
                    label: format!("Semaine {}", w + 1),
                    vars,
                    visual_week: Some(w),
                }
            })
            .collect(),
    };

    let cfg = HeuristicConfig {
        stop_on_first_solution: false,
        max_restarts: Some(12),
        initial_noise: 0.1,
        ..Default::default()
    };

    let mut events = Vec::new();
    let outcome =
        HeuristicSolver::solve_with_events(&model, &plan, &cfg, &CancelToken::new(), |ev| {
            events.push(ev)
        })
        .unwrap();

    verify_event_stream_invariants(&model, &events, &outcome);
    assert!(outcome.best_solution.is_some());
    assert!(outcome.stats.solutions_found >= 1);
    assert_eq!(outcome.stats.max_epoch_reached, WEEKS - 1);
}

// ---------------------------------------------------------------------------
// 9. Int Bisection Model (IntMin / IntMax / Abs / MaxZero / Reify)
// ---------------------------------------------------------------------------

#[test]
fn bounded_int_bisection_with_all_int_extras() {
    let mut b: IrBuilder<&str, &str, &str, &str> = IrBuilder::new();
    let x = b
        .declare_base_var("x", VarKind::Int { min: -2, max: 5 })
        .unwrap();
    let y = b
        .declare_base_var("y", VarKind::Int { min: -2, max: 5 })
        .unwrap();
    let z = b
        .declare_base_var("z", VarKind::Int { min: -2, max: 5 })
        .unwrap();

    let lx = b.lin_expr([(NodeId::Base(x), 1)], 0);
    let ly = b.lin_expr([(NodeId::Base(y), 1)], 0);
    let lz = b.lin_expr([(NodeId::Base(z), 1)], 0);

    let def_min = b.extra_int_min([lx, ly]);
    let e_min = b.define_extra("min_xy", def_min).unwrap();
    let def_max = b.extra_int_max([ly, lz]);
    let e_max = b.define_extra("max_yz", def_max).unwrap();
    let diff = b.lin_expr([(NodeId::Base(x), 1), (NodeId::Base(z), -1)], 0);
    let e_abs = b.define_extra("abs_xz", ExtraDef::Abs(diff)).unwrap();
    let excess = b.lin_expr([(NodeId::Base(x), 1), (NodeId::Base(y), 1)], -3);
    let e_mz = b.define_extra("mz", ExtraDef::MaxZero(excess)).unwrap();
    let sum_xyz = b.lin_expr(
        [
            (NodeId::Base(x), 1),
            (NodeId::Base(y), 1),
            (NodeId::Base(z), 1),
        ],
        0,
    );
    let e_reify = b
        .define_extra("sum_eq_6", ExtraDef::Reify(LinPred::eq(sum_xyz, 6)))
        .unwrap();

    // Constraints:
    // min(x, y) >= 1
    let c1 = b.lin_expr([(NodeId::Extra(e_min), 1)], 0);
    b.add_constraint(ConstraintExpr::Linear(LinPred::geq(c1, 1)), "min_ge_1");
    // max(y, z) <= 4
    let c2 = b.lin_expr([(NodeId::Extra(e_max), 1)], 0);
    b.add_constraint(ConstraintExpr::Linear(LinPred::leq(c2, 4)), "max_le_4");
    // |x - z| >= 2
    let c3 = b.lin_expr([(NodeId::Extra(e_abs), 1)], 0);
    b.add_constraint(ConstraintExpr::Linear(LinPred::geq(c3, 2)), "abs_ge_2");
    // sum_xyz == 6 (via Reify == 1)
    let c4 = b.lin_expr([(NodeId::Extra(e_reify), 1)], 0);
    b.add_constraint(ConstraintExpr::Linear(LinPred::eq(c4, 1)), "reify_true");
    // Objective: minimize MaxZero(x + y - 3)
    let obj = b.lin_expr([(NodeId::Extra(e_mz), 1)], 0);
    b.add_objective_tagged(ObjectiveWeight::integer(10), obj, "mz_cost");

    let model = b.build().unwrap();
    let plan = EpochPlan::single(&model);
    let cfg = HeuristicConfig {
        stop_on_first_solution: false,
        max_restarts: Some(10),
        ..Default::default()
    };

    let mut events = Vec::new();
    let outcome =
        HeuristicSolver::solve_with_events(&model, &plan, &cfg, &CancelToken::new(), |ev| {
            events.push(ev)
        })
        .unwrap();
    verify_event_stream_invariants(&model, &events, &outcome);
    let sol = outcome.best_solution.as_ref().expect("int model is sat");
    let vx = sol.base_values[x.index()];
    let vy = sol.base_values[y.index()];
    let vz = sol.base_values[z.index()];
    assert_eq!(vx + vy + vz, 6);
    assert!(vx.min(vy) >= 1);
    assert!(vy.max(vz) <= 4);
    assert!((vx - vz).abs() >= 2);

    // Also test an infeasible Int model with bisection.
    let mut b2: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let a = b2
        .declare_base_var("a", VarKind::Int { min: 0, max: 4 })
        .unwrap();
    let c = b2
        .declare_base_var("c", VarKind::Int { min: 0, max: 4 })
        .unwrap();
    // 2*a + 2*c == 3 (even == odd -> infeasible over integers, only discovered via bisection!)
    let e_odd = b2.lin_expr([(NodeId::Base(a), 2), (NodeId::Base(c), 2)], 0);
    b2.add_constraint(ConstraintExpr::Linear(LinPred::eq(e_odd, 3)), "parity");
    let m2 = b2.build().unwrap();
    let out2 = HeuristicSolver::solve(
        &m2,
        &EpochPlan::single(&m2),
        &HeuristicConfig {
            epoch_backtrack_budget: 1000,
            luby_unit: 1000,
            ..Default::default()
        },
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(out2.status, SolveStatus::Infeasible);
    assert!(out2.best_solution.is_none());
}

// ---------------------------------------------------------------------------
// 10. Edge Cases: 0-var, Root-Fixed, Unique-Solution, Infeasible, Errors
// ---------------------------------------------------------------------------

#[test]
fn zero_var_and_root_fixed_and_unique_solution_exhausted() {
    // (a) 0-var feasible model.
    let b0: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let m0 = b0.build().unwrap();
    let mut ev0 = Vec::new();
    let out0 = HeuristicSolver::solve_with_events(
        &m0,
        &EpochPlan::default(),
        &HeuristicConfig::default(),
        &CancelToken::new(),
        |ev| ev0.push(ev),
    )
    .unwrap();
    assert_eq!(out0.status, SolveStatus::Exhausted);
    assert_eq!(
        out0.best_solution.as_ref().unwrap().base_values,
        Vec::<i64>::new()
    );
    verify_event_stream_invariants(&m0, &ev0, &out0);

    // (b) 0-var explicitly infeasible model.
    let mut b0_inf: IrBuilder<&str, &str, &str> = IrBuilder::new();
    b0_inf.add_constraint(ConstraintExpr::Infeasible, "boom");
    let m0_inf = b0_inf.build().unwrap();
    let mut ev0_inf = Vec::new();
    let out0_inf = HeuristicSolver::solve_with_events(
        &m0_inf,
        &EpochPlan::default(),
        &HeuristicConfig::default(),
        &CancelToken::new(),
        |ev| ev0_inf.push(ev),
    )
    .unwrap();
    assert_eq!(out0_inf.status, SolveStatus::Infeasible);
    assert!(out0_inf.best_solution.is_none());
    verify_event_stream_invariants(&m0_inf, &ev0_inf, &out0_inf);

    // (c) Root-fixed model: checks FixedRootZero / FixedRootPositive and 0 nodes.
    let mut b_rf: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let v0 = b_rf.declare_base_var("v0", VarKind::Bool).unwrap();
    let v1 = b_rf.declare_base_var("v1", VarKind::Bool).unwrap();
    let e0 = b_rf.lin_expr([(NodeId::Base(v0), 1)], 0);
    let e1 = b_rf.lin_expr([(NodeId::Base(v1), 1)], 0);
    b_rf.add_constraint(ConstraintExpr::Linear(LinPred::eq(e0, 0)), "pin0");
    b_rf.add_constraint(ConstraintExpr::Linear(LinPred::eq(e1, 1)), "pin1");
    let m_rf = b_rf.build().unwrap();
    let mut ev_rf = Vec::new();
    let out_rf = HeuristicSolver::solve_with_events(
        &m_rf,
        &EpochPlan::single(&m_rf),
        &HeuristicConfig::default(),
        &CancelToken::new(),
        |ev| ev_rf.push(ev),
    )
    .unwrap();
    assert_eq!(out_rf.status, SolveStatus::Exhausted);
    assert_eq!(out_rf.stats.nodes, 0);
    assert_eq!(
        out_rf.best_solution.as_ref().unwrap().base_values,
        vec![0, 1]
    );
    let first_snap = ev_rf
        .iter()
        .find_map(|ev| match ev {
            IrSolverEvent::Snapshot(s) => Some(s),
            _ => None,
        })
        .expect("initial snapshot emitted");
    assert_eq!(
        first_snap.base_states,
        vec![
            BaseVarVisualState::FixedRootZero,
            BaseVarVisualState::FixedRootPositive
        ]
    );
    verify_event_stream_invariants(&m_rf, &ev_rf, &out_rf);

    // (d) Unique solution not fixed at root, found on alt_branch -> Exhausted.
    let mut b_uniq: IrBuilder<&str, &str, &str, &str> = IrBuilder::new();
    let u0 = b_uniq.declare_base_var("u0", VarKind::Bool).unwrap();
    let u1 = b_uniq.declare_base_var("u1", VarKind::Bool).unwrap();
    let u2 = b_uniq.declare_base_var("u2", VarKind::Bool).unwrap();
    // Objective prefers u0 = 0 (and u0 has zero demand_pressure since it only appears as Implies cond):
    //   !u0 => u1 + u2 >= 2
    //   u1 + u2 <= 1
    //   u1 == u2
    // Root propagation leaves u0 free (0..=1) because !u0 is not fixed yet, and u1 = u2 = 0 is
    // NOT deduced by root bounds alone (Wait: u1 == u2 and u1 + u2 <= 1 still has u1=0..=1, u2=0..=1
    // at root because 1 + 0 <= 1 has slack 1! So u0, u1, u2 are all free at root!).
    // Branching tries u0 = 0 first -> activates u1 + u2 >= 2 -> conflicts with u1 + u2 <= 1 ->
    // pops ChoiceFrame(alt: u0 = 1) -> tries u0 = 1 -> only (1, 0, 0) satisfies u1 == u2 & u1 + u2 <= 1!
    // Wait: if u1 and u2 are still free when u0 = 1, we'd push a ChoiceFrame for u1 unless u0 = 1
    // fixes them. Make u0 = 1 force u1 = 0 and u2 = 0 via `u0 => u1 + u2 <= 0`:
    //   !u0 => u1 + u2 >= 2, u1 + u2 <= 1, u0 => u1 + u2 <= 0.
    // At root: u0 in [0,1], u1 in [0,1], u2 in [0,1] (all unfixed!).
    // u0 = 0 -> u1 + u2 >= 2 & u1 + u2 <= 1 -> conflict!
    // alt u0 = 1 -> u1 + u2 <= 0 -> propagates u1 = 0, u2 = 0 -> choice_stack empty -> Exhausted!
    let eu0 = b_uniq.lin_expr([(NodeId::Base(u0), 1)], 0);
    b_uniq.add_objective_tagged(ObjectiveWeight::integer(10), eu0, "bias_u0_0");
    let sum12 = b_uniq.lin_expr([(NodeId::Base(u1), 1), (NodeId::Base(u2), 1)], 0);
    b_uniq.add_constraint(
        ConstraintExpr::Implies {
            cond: BoolLit::Neg(NodeId::Base(u0)),
            target: LinPred::geq(sum12, 2),
        },
        "trap_if_u0_0",
    );
    b_uniq.add_constraint(ConstraintExpr::Linear(LinPred::leq(sum12, 1)), "cap12");
    b_uniq.add_constraint(
        ConstraintExpr::Implies {
            cond: BoolLit::Pos(NodeId::Base(u0)),
            target: LinPred::leq(sum12, 0),
        },
        "fix_if_u0_1",
    );
    let m_uniq = b_uniq.build().unwrap();
    let plan_uniq = EpochPlan {
        epochs: vec![
            Epoch {
                label: "E0".into(),
                vars: vec![u0],
                visual_week: None,
            },
            Epoch {
                label: "E1".into(),
                vars: vec![u1, u2],
                visual_week: None,
            },
        ],
    };
    let out_uniq = HeuristicSolver::solve(
        &m_uniq,
        &plan_uniq,
        &HeuristicConfig {
            stop_on_first_solution: false,
            initial_noise: 0.0,
            ..Default::default()
        },
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(out_uniq.status, SolveStatus::Exhausted);
    assert!(
        out_uniq.stats.nodes >= 2 && out_uniq.stats.backtracks >= 1,
        "expected non-root-fixed backtracking to unique solution, stats: {:?}",
        out_uniq.stats
    );
    assert_eq!(
        out_uniq.best_solution.as_ref().unwrap().base_values,
        vec![1, 0, 0]
    );

    // (e) Arithmetic root conflict (x + y >= 3 for two Bools -> min_act > rhs at root).
    let mut b_rc: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let r0 = b_rc.declare_base_var("r0", VarKind::Bool).unwrap();
    let r1 = b_rc.declare_base_var("r1", VarKind::Bool).unwrap();
    let e_rc = b_rc.lin_expr([(NodeId::Base(r0), 1), (NodeId::Base(r1), 1)], 0);
    b_rc.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_rc, 3)), "impossible");
    let m_rc = b_rc.build().unwrap();
    let mut ev_rc = Vec::new();
    let out_rc = HeuristicSolver::solve_with_events(
        &m_rc,
        &EpochPlan::single(&m_rc),
        &HeuristicConfig::default(),
        &CancelToken::new(),
        |ev| ev_rc.push(ev),
    )
    .unwrap();
    assert_eq!(out_rc.status, SolveStatus::Infeasible);
    assert_eq!(out_rc.stats.nodes, 0);
    assert!(out_rc.best_solution.is_none());
    verify_event_stream_invariants(&m_rc, &ev_rc, &out_rc);
}

#[test]
fn rollback_depth_one_skips_zero_decision_middle_epoch_and_stays_exact() {
    // Epoch 0: a in {0, 1}, objective prefers a = 0.
    // Epoch 1: m in {0, 1}, forced equal to a (m == a) -> 0 decisions in Epoch 1!
    // Epoch 2: 3 pigeons into 3 holes, with hole 2 disabled when m == 0 (!m => sum y_{p,2} <= 0),
    //          and uniquely pinned when m == 1 (m => y_{0,0} >= 1, y_{1,1} >= 1, y_{2,2} >= 1).
    // When a = 0: m = 0 (0 decisions in E1), E2 fails after backtracking, rollback_depth == 1
    // skips 0-decision E1 and pops E0's frame (a = 1) WITHOUT setting search_incomplete,
    // which fixes m = 1 and pins E2 uniquely -> exact SolveStatus::Exhausted!
    let mut b: IrBuilder<String, &str, String, &str> = IrBuilder::new();
    let a = b.declare_base_var("a".into(), VarKind::Bool).unwrap();
    let m = b.declare_base_var("m".into(), VarKind::Bool).unwrap();

    let ea = b.lin_expr([(NodeId::Base(a), 1)], 0);
    b.add_objective_tagged(ObjectiveWeight::integer(50), ea, "prefer_a_0");

    let eq_ma = b.lin_expr([(NodeId::Base(m), 1), (NodeId::Base(a), -1)], 0);
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::eq(eq_ma, 0)),
        "m_eq_a".into(),
    );

    let mut y = [[None; 3]; 3];
    for (p, row) in y.iter_mut().enumerate() {
        for (h, cell) in row.iter_mut().enumerate() {
            *cell = Some(
                b.declare_base_var(format!("y_{p}_{h}"), VarKind::Bool)
                    .unwrap(),
            );
        }
    }
    let y = |p: usize, h: usize| y[p][h].unwrap();

    for p in 0..3 {
        let e = b.lin_expr(
            [
                (NodeId::Base(y(p, 0)), 1),
                (NodeId::Base(y(p, 1)), 1),
                (NodeId::Base(y(p, 2)), 1),
            ],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e, 1)), format!("p_{p}"));
    }
    for h in 0..3 {
        let e = b.lin_expr(
            [
                (NodeId::Base(y(0, h)), 1),
                (NodeId::Base(y(1, h)), 1),
                (NodeId::Base(y(2, h)), 1),
            ],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e, 1)), format!("h_{h}"));
    }
    let e_h2 = b.lin_expr(
        [
            (NodeId::Base(y(0, 2)), 1),
            (NodeId::Base(y(1, 2)), 1),
            (NodeId::Base(y(2, 2)), 1),
        ],
        0,
    );
    b.add_constraint(
        ConstraintExpr::Implies {
            cond: BoolLit::Neg(NodeId::Base(m)),
            target: LinPred::leq(e_h2, 0),
        },
        "disable_h2_if_not_m".into(),
    );
    for p in 0..3 {
        let ep = b.lin_expr([(NodeId::Base(y(p, p)), 1)], 0);
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(NodeId::Base(m)),
                target: LinPred::geq(ep, 1),
            },
            format!("pin_diag_{p}"),
        );
    }

    let model = b.build().unwrap();
    let plan = EpochPlan {
        epochs: vec![
            Epoch {
                label: "E0".into(),
                vars: vec![a],
                visual_week: Some(0),
            },
            Epoch {
                label: "E1_forced".into(),
                vars: vec![m],
                visual_week: Some(1),
            },
            Epoch {
                label: "E2".into(),
                vars: (0..3).flat_map(|p| (0..3).map(move |h| y(p, h))).collect(),
                visual_week: Some(2),
            },
        ],
    };

    let outcome = HeuristicSolver::solve(
        &model,
        &plan,
        &HeuristicConfig {
            stop_on_first_solution: false,
            initial_noise: 0.0,
            ..Default::default()
        },
        &CancelToken::new(),
    )
    .unwrap();
    // Exact completeness preserved across the 0-decision intermediate epoch!
    assert_eq!(outcome.status, SolveStatus::Exhausted);
    assert!(
        outcome.stats.inter_epoch_rollbacks >= 1,
        "expected rollback from E2 skipping 0-decision E1 back to E0, stats: {:?}",
        outcome.stats
    );
    let sol = outcome.best_solution.as_ref().unwrap();
    assert_eq!(sol.base_values[a.index()], 1);
    assert_eq!(sol.base_values[m.index()], 1);
    verify_solution_exact(&model, &sol.base_values, sol.objective);
}

#[test]
fn invalid_config_and_invalid_epoch_var_return_errors() {
    let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
    let x0 = b.declare_base_var("x0", VarKind::Bool).unwrap();
    let m1 = b.build().unwrap();

    // Invalid config.
    let bad_cfg = HeuristicConfig {
        epoch_backtrack_budget: 0,
        ..Default::default()
    };
    assert!(matches!(
        HeuristicSolver::solve(&m1, &EpochPlan::single(&m1), &bad_cfg, &CancelToken::new()),
        Err(SolveError::InvalidConfig(_))
    ));

    // Out-of-range BaseVarId from a larger model.
    let mut b2: IrBuilder<&str, &str, &str> = IrBuilder::new();
    b2.declare_base_var("a", VarKind::Bool).unwrap();
    let foreign_var: BaseVarId = b2.declare_base_var("b", VarKind::Bool).unwrap();
    let _m2 = b2.build().unwrap();
    let bad_plan = EpochPlan {
        epochs: vec![Epoch {
            label: "bad".into(),
            vars: vec![x0, foreign_var],
            visual_week: None,
        }],
    };
    assert!(matches!(
        HeuristicSolver::solve(
            &m1,
            &bad_plan,
            &HeuristicConfig::default(),
            &CancelToken::new()
        ),
        Err(SolveError::InvalidEpochVar { epoch: 0, .. })
    ));
}

// ---------------------------------------------------------------------------
// 11. Determinism, Cancellation, Limits, and Snapshot Throttling
// ---------------------------------------------------------------------------

#[test]
fn determinism_identical_seed_and_max_nodes_match_bit_for_bit() {
    let (model, plan) = build_multi_epoch_pigeonhole(5, 4);
    let cfg = HeuristicConfig {
        seed: 0x1234_5678_9ABC_DEF0,
        max_nodes: Some(500),
        epoch_backtrack_budget: 16,
        luby_unit: 32,
        ..Default::default()
    };
    let out1 = HeuristicSolver::solve(&model, &plan, &cfg, &CancelToken::new()).unwrap();
    let out2 = HeuristicSolver::solve(&model, &plan, &cfg, &CancelToken::new()).unwrap();

    assert_eq!(out1.status, out2.status);
    assert_eq!(out1.best_solution, out2.best_solution);
    assert_eq!(out1.stats.nodes, out2.stats.nodes);
    assert_eq!(out1.stats.backtracks, out2.stats.backtracks);
    assert_eq!(out1.stats.propagations, out2.stats.propagations);
    assert_eq!(out1.stats.restarts, out2.stats.restarts);
    assert_eq!(
        out1.stats.inter_epoch_rollbacks,
        out2.stats.inter_epoch_rollbacks
    );
}

#[test]
fn cooperative_cancel_on_first_snapshot_stops_cleanly() {
    let (model, plan) = build_multi_epoch_pigeonhole(6, 5);
    let cancel = CancelToken::new();
    let cancel_cb = cancel.clone();
    let mut events = Vec::new();
    let outcome = HeuristicSolver::solve_with_events(
        &model,
        &plan,
        &HeuristicConfig::default(),
        &cancel,
        |ev| {
            if matches!(ev, IrSolverEvent::Snapshot(_)) {
                cancel_cb.cancel();
            }
            events.push(ev);
        },
    )
    .unwrap();

    assert_eq!(outcome.status, SolveStatus::Stopped);
    assert_eq!(outcome.stats.nodes, 0);
    verify_event_stream_invariants(&model, &events, &outcome);
}

#[test]
fn max_nodes_max_restarts_time_limit_and_snapshot_throttling() {
    let (model, plan) = build_multi_epoch_pigeonhole(6, 5);

    // 1. max_nodes + throttling check: run 4000 nodes with 500ms snapshot interval.
    let cfg = HeuristicConfig {
        max_nodes: Some(4_000),
        snapshot_interval_ms: 500,
        epoch_backtrack_budget: 32,
        luby_unit: 64,
        ..Default::default()
    };
    let mut events = Vec::new();
    let out = HeuristicSolver::solve_with_events(&model, &plan, &cfg, &CancelToken::new(), |ev| {
        events.push(ev)
    })
    .unwrap();
    assert_eq!(out.status, SolveStatus::Stopped);
    assert!(out.stats.nodes <= 4_000);
    assert!(out.stats.nodes >= 1_000);
    let snapshot_count = events
        .iter()
        .filter(|e| matches!(e, IrSolverEvent::Snapshot(_)))
        .count();
    // Initial snapshot + final snapshot (+ at most a couple if machine is slow), nowhere near 4000/256.
    assert!(
        (2..=10).contains(&snapshot_count),
        "throttling failed: emitted {snapshot_count} snapshots for {} nodes",
        out.stats.nodes
    );
    verify_event_stream_invariants(&model, &events, &out);

    // 2. max_restarts limit (including boundary max_restarts: Some(0)).
    let cfg_r0 = HeuristicConfig {
        max_restarts: Some(0),
        epoch_backtrack_budget: 8,
        luby_unit: 8,
        ..Default::default()
    };
    let out_r0 = HeuristicSolver::solve(&model, &plan, &cfg_r0, &CancelToken::new()).unwrap();
    assert_eq!(out_r0.status, SolveStatus::Stopped);
    assert_eq!(out_r0.stats.restarts, 0);

    let cfg_r = HeuristicConfig {
        max_restarts: Some(3),
        epoch_backtrack_budget: 8,
        luby_unit: 8,
        ..Default::default()
    };
    let out_r = HeuristicSolver::solve(&model, &plan, &cfg_r, &CancelToken::new()).unwrap();
    assert_eq!(out_r.status, SolveStatus::Stopped);
    assert_eq!(out_r.stats.restarts, 3);

    // 3. max_nodes: Some(0) boundary stops immediately with 0 nodes.
    let cfg_n0 = HeuristicConfig {
        max_nodes: Some(0),
        ..Default::default()
    };
    let out_n0 = HeuristicSolver::solve(&model, &plan, &cfg_n0, &CancelToken::new()).unwrap();
    assert_eq!(out_n0.status, SolveStatus::Stopped);
    assert_eq!(out_n0.stats.nodes, 0);

    // 4. time_limit_ms: Some(0) stops immediately.
    let cfg_t = HeuristicConfig {
        time_limit_ms: Some(0),
        ..Default::default()
    };
    let out_t = HeuristicSolver::solve(&model, &plan, &cfg_t, &CancelToken::new()).unwrap();
    assert_eq!(out_t.status, SolveStatus::Stopped);
}

// ---------------------------------------------------------------------------
// 12. Demand-Constraint MRV ("DLX-like") + LCV Scarcity Integration Tests
// ---------------------------------------------------------------------------

#[test]
fn demand_mrv_picks_tightest_slack_constraint_first() {
    // Two closing demand constraints in epoch 0:
    //   - loose: sum_{i=0..7} l_i >= 1 (slack = 6)
    //   - tight: t0 + t1 >= 1 (slack = 1)
    // Candidate t0 also competes in a contended local mutex (6 competitors) and a 6-epoch
    // global quota <= 1, while t1 has lower scarcity.
    // After 1 node (max_nodes = Some(1), initial_noise = 0.0), the solver MUST branch first
    // inside the tight slack-1 demand constraint and assign its lowest-scarcity candidate t1 = 1.
    let mut b: IrBuilder<String, &str, String> = IrBuilder::new();
    let loose: Vec<_> = (0..7)
        .map(|i| b.declare_base_var(format!("l_{i}"), VarKind::Bool).unwrap())
        .collect();
    let t0 = b.declare_base_var("t0".into(), VarKind::Bool).unwrap();
    let t1 = b.declare_base_var("t1".into(), VarKind::Bool).unwrap();

    let mutex_peers: Vec<_> = (0..5)
        .map(|i| b.declare_base_var(format!("m_{i}"), VarKind::Bool).unwrap())
        .collect();
    let future_quota: Vec<_> = (1..6)
        .map(|w| {
            b.declare_base_var(format!("fq_{w}"), VarKind::Bool)
                .unwrap()
        })
        .collect();

    let e_loose = b.lin_expr(
        loose
            .iter()
            .map(|&v| (NodeId::Base(v), 1))
            .collect::<Vec<_>>(),
        0,
    );
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::geq(e_loose, 1)),
        "loose_demand".into(),
    );

    let e_tight = b.lin_expr([(NodeId::Base(t0), 1), (NodeId::Base(t1), 1)], 0);
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::geq(e_tight, 1)),
        "tight_demand".into(),
    );

    let mut mutex_terms = vec![(NodeId::Base(t0), 1)];
    mutex_terms.extend(mutex_peers.iter().map(|&v| (NodeId::Base(v), 1)));
    let e_mutex = b.lin_expr(mutex_terms, 0);
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::leq(e_mutex, 1)),
        "t0_hot_mutex".into(),
    );

    let mut quota_terms = vec![(NodeId::Base(t0), 1)];
    quota_terms.extend(future_quota.iter().map(|&v| (NodeId::Base(v), 1)));
    let e_quota = b.lin_expr(quota_terms, 0);
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::leq(e_quota, 1)),
        "t0_global_quota".into(),
    );

    let model = b.build().unwrap();
    let mut ep0_vars = loose;
    ep0_vars.push(t0);
    ep0_vars.push(t1);
    ep0_vars.extend(mutex_peers);
    let mut epochs = vec![Epoch {
        label: "E0".into(),
        vars: ep0_vars,
        visual_week: Some(0),
    }];
    for (idx, &fq) in future_quota.iter().enumerate() {
        epochs.push(Epoch {
            label: format!("E{}", idx + 1),
            vars: vec![fq],
            visual_week: Some(idx + 1),
        });
    }
    let plan = EpochPlan { epochs };

    // Probe the very first decision via max_nodes: Some(1).
    let probe_cfg = HeuristicConfig {
        max_nodes: Some(1),
        initial_noise: 0.0,
        ..Default::default()
    };
    let mut probe_events = Vec::new();
    let probe_out =
        HeuristicSolver::solve_with_events(&model, &plan, &probe_cfg, &CancelToken::new(), |ev| {
            probe_events.push(ev)
        })
        .unwrap();
    assert_eq!(probe_out.status, SolveStatus::Stopped);
    assert_eq!(probe_out.stats.nodes, 1);

    let final_snap = probe_events
        .iter()
        .rev()
        .find_map(|ev| match ev {
            IrSolverEvent::Snapshot(s) => Some(s),
            _ => None,
        })
        .expect("final snapshot present");
    assert_eq!(
        final_snap.base_states[t1.index()],
        BaseVarVisualState::Positive,
        "first decision must set tightest-demand lowest-scarcity candidate t1 = 1"
    );
    assert_eq!(
        final_snap.base_states[t0.index()],
        BaseVarVisualState::Unassigned
    );

    // Full solve must succeed cleanly and satisfy every constraint.
    let full_cfg = HeuristicConfig {
        stop_on_first_solution: true,
        initial_noise: 0.0,
        ..Default::default()
    };
    let full_out = HeuristicSolver::solve(&model, &plan, &full_cfg, &CancelToken::new()).unwrap();
    assert_eq!(full_out.status, SolveStatus::FirstSolutionFound);
    let sol = full_out.best_solution.as_ref().unwrap();
    assert_eq!(sol.base_values[t1.index()], 1);
    verify_solution_exact(&model, &sol.base_values, sol.objective);
}

#[test]
fn demand_mrv_fallback_handles_upper_bound_only_models() {
    // Upper-bound-only model (0 pure lower-bound constraints -> epoch_demand_constraints is empty
    // in every epoch, exercising 100% Pass 2 dom/wdeg + LCV choose_branches on both bool & int vars).
    let mut b: IrBuilder<String, &str, String, &str> = IrBuilder::new();
    let b0 = b.declare_base_var("b0".into(), VarKind::Bool).unwrap();
    let b1 = b.declare_base_var("b1".into(), VarKind::Bool).unwrap();
    let b2 = b.declare_base_var("b2".into(), VarKind::Bool).unwrap();
    let k = b
        .declare_base_var("k".into(), VarKind::Int { min: 0, max: 6 })
        .unwrap();
    let m = b
        .declare_base_var("m".into(), VarKind::Int { min: 0, max: 6 })
        .unwrap();

    // Upper bounds only:
    //   b0 + b1 + b2 <= 2
    //   2*k + m <= 9
    //   b0 + m <= 6
    let e_b = b.lin_expr(
        [
            (NodeId::Base(b0), 1),
            (NodeId::Base(b1), 1),
            (NodeId::Base(b2), 1),
        ],
        0,
    );
    b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e_b, 2)), "cap_b".into());

    let e_km = b.lin_expr([(NodeId::Base(k), 2), (NodeId::Base(m), 1)], 0);
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::leq(e_km, 9)),
        "cap_km".into(),
    );

    let e_bm = b.lin_expr([(NodeId::Base(b0), 1), (NodeId::Base(m), 1)], 0);
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::leq(e_bm, 6)),
        "cap_bm".into(),
    );

    // Objective: minimize -10*b0 - 8*b1 - 12*b2 - 5*k - 3*m.
    // Optimal feasible values: b2 = 1, b0 = 1, b1 = 0 (-22); k = 2, m = 5 (-25) -> total -47.
    let obj = b.lin_expr(
        [
            (NodeId::Base(b0), -10),
            (NodeId::Base(b1), -8),
            (NodeId::Base(b2), -12),
            (NodeId::Base(k), -5),
            (NodeId::Base(m), -3),
        ],
        0,
    );
    b.add_objective_tagged(ObjectiveWeight::integer(1), obj, "profit");

    let model = b.build().unwrap();
    let plan = EpochPlan {
        epochs: vec![
            Epoch {
                label: "Bools".into(),
                vars: vec![b0, b1, b2],
                visual_week: Some(0),
            },
            Epoch {
                label: "Ints".into(),
                vars: vec![k, m],
                visual_week: Some(1),
            },
        ],
    };

    // Sanity check: confirm epoch_demand_constraints is genuinely empty in every epoch.
    let compiled = crate::compile::CompiledProblem::compile(&model, &plan).unwrap();
    assert!(compiled.epoch_demand_constraints(0).is_empty());
    assert!(compiled.epoch_demand_constraints(1).is_empty());

    let cfg = HeuristicConfig {
        stop_on_first_solution: false,
        max_restarts: Some(10),
        initial_noise: 0.1,
        ..Default::default()
    };
    let mut events = Vec::new();
    let outcome =
        HeuristicSolver::solve_with_events(&model, &plan, &cfg, &CancelToken::new(), |ev| {
            events.push(ev)
        })
        .unwrap();
    verify_event_stream_invariants(&model, &events, &outcome);
    let sol = outcome.best_solution.as_ref().expect("feasible solution");
    assert!(
        sol.objective <= -40.0,
        "expected strong upper-bound-only objective via fallback + LCV, got {}",
        sol.objective
    );
}

// ---------------------------------------------------------------------------
// 13. Conflict-Directed Backjumping (CBJ) & Soundness Integration Tests
// ---------------------------------------------------------------------------

#[test]
fn cbj_jumps_directly_to_causal_epoch_past_four_unrelated_epochs() {
    // 6-epoch CBJ benchmark:
    //   - Epoch 0: `a in {0, 1}`, objective `+1000 * a` (search tries `a = 0` first).
    //   - Epochs 1..4: 4 completely independent epochs with 6 free bools each (2^24 combos!).
    //   - Epoch 5: 3 pigeons in `2 + a` holes (hole 2 capacity is `<= a`).
    //     While `a = 0`, epoch 5 is UNSAT; causal tracing through `BoundTrail` links the
    //     pigeonhole conflict directly back to `a = 0` in epoch 0, skipping epochs 1..4!
    let mut b: IrBuilder<String, &str, String, &str> = IrBuilder::new();
    let a = b.declare_base_var("a".into(), VarKind::Bool).unwrap();
    let e_obj = b.lin_expr([(NodeId::Base(a), 1)], 0);
    b.add_objective_tagged(ObjectiveWeight::integer(1000), e_obj, "prefer_a0");

    let mut unrelated_epochs: Vec<Vec<BaseVarId>> = Vec::with_capacity(4);
    for ep in 1..=4 {
        let mut vars = Vec::with_capacity(6);
        for k in 0..6 {
            vars.push(
                b.declare_base_var(format!("u_{ep}_{k}"), VarKind::Bool)
                    .unwrap(),
            );
        }
        // Mild local constraint so epochs 1..4 actively branch (still 2^5+ combos each).
        let e_u = b.lin_expr(
            vars.iter()
                .map(|&v| (NodeId::Base(v), 1))
                .collect::<Vec<_>>(),
            0,
        );
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::geq(e_u, 1)),
            format!("u_dem_{ep}"),
        );
        unrelated_epochs.push(vars);
    }

    // Epoch 5: 3 pigeons x 3 holes.
    let mut p = [[None; 3]; 3];
    let mut ep5_vars = Vec::with_capacity(9);
    for (i, row) in p.iter_mut().enumerate() {
        for (h, cell) in row.iter_mut().enumerate() {
            let v = b
                .declare_base_var(format!("p_{i}_{h}"), VarKind::Bool)
                .unwrap();
            *cell = Some(v);
            ep5_vars.push(v);
        }
    }
    let p = |i: usize, h: usize| p[i][h].unwrap();

    // Every pigeon must sit in exactly 1 hole.
    for i in 0..3 {
        let e = b.lin_expr(
            [
                (NodeId::Base(p(i, 0)), 1),
                (NodeId::Base(p(i, 1)), 1),
                (NodeId::Base(p(i, 2)), 1),
            ],
            0,
        );
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::eq(e, 1)),
            format!("pigeon_{i}"),
        );
    }
    // Holes 0 and 1 have capacity 1.
    for h in 0..2 {
        let e = b.lin_expr(
            [
                (NodeId::Base(p(0, h)), 1),
                (NodeId::Base(p(1, h)), 1),
                (NodeId::Base(p(2, h)), 1),
            ],
            0,
        );
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::leq(e, 1)),
            format!("hole_{h}"),
        );
    }
    // Hole 2 capacity is `a`: p(0, 2) + p(1, 2) + p(2, 2) - a <= 0.
    let e_h2 = b.lin_expr(
        [
            (NodeId::Base(p(0, 2)), 1),
            (NodeId::Base(p(1, 2)), 1),
            (NodeId::Base(p(2, 2)), 1),
            (NodeId::Base(a), -1),
        ],
        0,
    );
    b.add_constraint(
        ConstraintExpr::Linear(LinPred::leq(e_h2, 0)),
        "hole_2_gated_by_a".into(),
    );

    let model = b.build().unwrap();
    let mut epochs = vec![Epoch {
        label: "E0_cause".into(),
        vars: vec![a],
        visual_week: Some(0),
    }];
    for (idx, vars) in unrelated_epochs.into_iter().enumerate() {
        epochs.push(Epoch {
            label: format!("E{}_unrelated", idx + 1),
            vars,
            visual_week: Some(idx + 1),
        });
    }
    epochs.push(Epoch {
        label: "E5_trap".into(),
        vars: ep5_vars,
        visual_week: Some(5),
    });
    let plan = EpochPlan { epochs };

    let cfg = HeuristicConfig {
        stop_on_first_solution: true,
        initial_noise: 0.0,
        luby_unit: 512,
        ..Default::default()
    };

    let mut events = Vec::new();
    let outcome =
        HeuristicSolver::solve_with_events(&model, &plan, &cfg, &CancelToken::new(), |ev| {
            events.push(ev)
        })
        .unwrap();

    verify_event_stream_invariants(&model, &events, &outcome);
    assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
    let sol = outcome.best_solution.as_ref().expect("solution must exist");
    assert_eq!(sol.base_values[a.index()], 1, "CBJ must flip a = 1");
    assert_eq!(
        outcome.stats.restarts, 0,
        "CBJ must resolve directly without global restarts, stats: {:?}",
        outcome.stats
    );
    assert!(
        outcome.stats.inter_epoch_rollbacks <= 3,
        "CBJ must jump directly to epoch 0 in <= 3 rollbacks, got {}",
        outcome.stats.inter_epoch_rollbacks
    );
}

#[test]
fn cbj_preserves_soundness_never_returns_false_infeasible() {
    // Part A: Multi-epoch UNSAT instance triggering CBJ with a tight epoch_backtrack_budget.
    //   - Epoch 0: `a0, a1` in {0, 1}.
    //   - Epochs 1..3: unrelated free bool epochs.
    //   - Epoch 4: 5 pigeons in `3 + a0` holes (UNSAT for both a0 = 0 and a0 = 1).
    // Because CBJ / local budget cut sets `search_incomplete = true`, the solver MUST return
    // `SolveStatus::Stopped` (NEVER `SolveStatus::Infeasible`).
    {
        let mut b: IrBuilder<String, &str, String> = IrBuilder::new();
        let a0 = b.declare_base_var("a0".into(), VarKind::Bool).unwrap();
        let a1 = b.declare_base_var("a1".into(), VarKind::Bool).unwrap();

        let mut mid_epochs = Vec::new();
        for ep in 1..=3 {
            let mut vars = Vec::new();
            for k in 0..4 {
                vars.push(
                    b.declare_base_var(format!("m_{ep}_{k}"), VarKind::Bool)
                        .unwrap(),
                );
            }
            mid_epochs.push(vars);
        }

        const PIGEONS: usize = 5;
        const HOLES: usize = 4;
        let mut p = [[None; HOLES]; PIGEONS];
        let mut ep4_vars = Vec::with_capacity(PIGEONS * HOLES);
        for (i, row) in p.iter_mut().enumerate() {
            for (h, cell) in row.iter_mut().enumerate() {
                let v = b
                    .declare_base_var(format!("p_{i}_{h}"), VarKind::Bool)
                    .unwrap();
                *cell = Some(v);
                ep4_vars.push(v);
            }
        }
        let p = |i: usize, h: usize| p[i][h].unwrap();

        for i in 0..PIGEONS {
            let terms: Vec<_> = (0..HOLES).map(|h| (NodeId::Base(p(i, h)), 1)).collect();
            let e = b.lin_expr(terms, 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::eq(e, 1)),
                format!("pigeon_{i}"),
            );
        }
        for h in 0..(HOLES - 1) {
            let terms: Vec<_> = (0..PIGEONS).map(|i| (NodeId::Base(p(i, h)), 1)).collect();
            let e = b.lin_expr(terms, 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::leq(e, 1)),
                format!("hole_{h}"),
            );
        }
        let mut last_hole_terms: Vec<_> = (0..PIGEONS)
            .map(|i| (NodeId::Base(p(i, HOLES - 1)), 1))
            .collect();
        last_hole_terms.push((NodeId::Base(a0), -1));
        let e_last = b.lin_expr(last_hole_terms, 0);
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::leq(e_last, 0)),
            "hole_last_gated".into(),
        );

        let model = b.build().unwrap();
        let mut epochs = vec![Epoch {
            label: "E0".into(),
            vars: vec![a0, a1],
            visual_week: Some(0),
        }];
        for (idx, vars) in mid_epochs.into_iter().enumerate() {
            epochs.push(Epoch {
                label: format!("E{}", idx + 1),
                vars,
                visual_week: Some(idx + 1),
            });
        }
        epochs.push(Epoch {
            label: "E4_unsat".into(),
            vars: ep4_vars,
            visual_week: Some(4),
        });
        let plan = EpochPlan { epochs };

        let cfg = HeuristicConfig {
            epoch_backtrack_budget: 2,
            luby_unit: 200,
            max_restarts: Some(1),
            initial_noise: 0.0,
            ..Default::default()
        };
        let out = HeuristicSolver::solve(&model, &plan, &cfg, &CancelToken::new()).unwrap();
        assert_eq!(
            out.status,
            SolveStatus::Stopped,
            "incomplete CBJ search must NEVER claim Infeasible, got {:?}",
            out.status
        );
        assert!(out.best_solution.is_none());
        assert!(
            out.stats.inter_epoch_rollbacks >= 1,
            "expected at least one CBJ inter-epoch rollback"
        );
    }

    // Part B: Small exact multi-epoch UNSAT model with generous budgets MUST still prove
    // `SolveStatus::Infeasible` (preserving exactness when no incomplete jump occurs).
    {
        let mut b: IrBuilder<String, &str, String> = IrBuilder::new();
        let a = b.declare_base_var("a".into(), VarKind::Bool).unwrap();
        // 3 pigeons in 1 + a holes (max 2 holes even when a = 1 -> strictly UNSAT).
        let mut p = [[None; 2]; 3];
        let mut ep1_vars = Vec::with_capacity(6);
        for (i, row) in p.iter_mut().enumerate() {
            for (h, cell) in row.iter_mut().enumerate() {
                let v = b
                    .declare_base_var(format!("p_{i}_{h}"), VarKind::Bool)
                    .unwrap();
                *cell = Some(v);
                ep1_vars.push(v);
            }
        }
        let p = |i: usize, h: usize| p[i][h].unwrap();

        for i in 0..3 {
            let e = b.lin_expr([(NodeId::Base(p(i, 0)), 1), (NodeId::Base(p(i, 1)), 1)], 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::eq(e, 1)),
                format!("pigeon_{i}"),
            );
        }
        let e_h0 = b.lin_expr(
            [
                (NodeId::Base(p(0, 0)), 1),
                (NodeId::Base(p(1, 0)), 1),
                (NodeId::Base(p(2, 0)), 1),
            ],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e_h0, 1)), "h0".into());
        let e_h1 = b.lin_expr(
            [
                (NodeId::Base(p(0, 1)), 1),
                (NodeId::Base(p(1, 1)), 1),
                (NodeId::Base(p(2, 1)), 1),
                (NodeId::Base(a), -1),
            ],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e_h1, 0)), "h1".into());

        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "E0".into(),
                    vars: vec![a],
                    visual_week: Some(0),
                },
                Epoch {
                    label: "E1".into(),
                    vars: ep1_vars,
                    visual_week: Some(1),
                },
            ],
        };
        let cfg = HeuristicConfig {
            epoch_backtrack_budget: 1000,
            luby_unit: 1000,
            initial_noise: 0.0,
            ..Default::default()
        };
        let out = HeuristicSolver::solve(&model, &plan, &cfg, &CancelToken::new()).unwrap();
        assert_eq!(
            out.status,
            SolveStatus::Infeasible,
            "exact multi-epoch search without budget cuts must still prove Infeasible"
        );
        assert!(out.best_solution.is_none());
    }
}

// ---------------------------------------------------------------------------
// 14. Hard Synthetic Multi-Epoch Benchmarks (Plan 4b.5)
// ---------------------------------------------------------------------------

const MULTI_SEEDS: [u64; 3] = [
    0xC011_07A7_1C0E_0001,
    0xA1B2_C3D4_E5F6_0002,
    0x9E37_79B9_7F4A_7C15,
];

#[test]
fn hard_tight_block_capacity_11g_4s_6slots_12w() {
    // 11 groups, 4 streams, 6 slots/stream/week, 12 weeks (= 6 bi-weekly blocks).
    // Tight block capacity: 11 demands for 12 slot-weeks per (stream, block) => surrogate cuts
    // require >= 5 placements in each half-block. Coupled with inter-stream overlap mutexes,
    // daily limit <= 1 across 4 days, hard no-consecutive-block repeat, and an adversarial
    // positive objective biasing naively toward 0 and breaking slot symmetry.
    const G: usize = 11;
    const S: usize = 4;
    const T: usize = 6;
    const W: usize = 12;
    const B: usize = W / 2;
    const SLOT_DAYS: [usize; T] = [0, 1, 2, 3, 0, 1];
    const NUM_DAYS: usize = 4;

    let mut b: IrBuilder<(usize, usize, usize, usize), &str, String, &str> = IrBuilder::new();
    let mut vars = vec![vec![vec![vec![None; W]; T]; S]; G];
    let mut epoch_vars: Vec<Vec<BaseVarId>> =
        (0..W).map(|_| Vec::with_capacity(G * S * T)).collect();

    for (g, g_arr) in vars.iter_mut().enumerate() {
        for (s, s_arr) in g_arr.iter_mut().enumerate() {
            for (t, t_arr) in s_arr.iter_mut().enumerate() {
                let weight = if t < 3 { 115 } else { 100 };
                for (w, cell) in t_arr.iter_mut().enumerate() {
                    let v = b.declare_base_var((g, s, t, w), VarKind::Bool).unwrap();
                    *cell = Some(v);
                    epoch_vars[w].push(v);
                    let e_obj = b.lin_expr([(NodeId::Base(v), 1)], 0);
                    b.add_objective_tagged(ObjectiveWeight::integer(weight), e_obj, "bias");
                }
            }
        }
    }
    let x = |g: usize, s: usize, t: usize, w: usize| vars[g][s][t][w].unwrap();

    // 1. Bi-weekly demand == 1 per (g, s, block).
    for g in 0..G {
        for s in 0..S {
            for blk in 0..B {
                let w0 = 2 * blk;
                let w1 = w0 + 1;
                let mut terms = Vec::with_capacity(2 * T);
                for t in 0..T {
                    terms.push((NodeId::Base(x(g, s, t, w0)), 1));
                    terms.push((NodeId::Base(x(g, s, t, w1)), 1));
                }
                let e = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::eq(e, 1)),
                    format!("dem_{g}_{s}_{blk}"),
                );
            }
        }
    }

    // 2. Slot capacity <= 1 per (s, t, w).
    for s in 0..S {
        for t in 0..T {
            for w in 0..W {
                let terms: Vec<_> = (0..G).map(|g| (NodeId::Base(x(g, s, t, w)), 1)).collect();
                let e = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::leq(e, 1)),
                    format!("cap_{s}_{t}_{w}"),
                );
            }
        }
    }

    // 3. Inter-stream overlap mutex: x(g, s, t, w) + x(g, (s + 1) % S, t, w) <= 1.
    for g in 0..G {
        for s in 0..S {
            let s_next = (s + 1) % S;
            for t in 0..T {
                for w in 0..W {
                    let e = b.lin_expr(
                        [
                            (NodeId::Base(x(g, s, t, w)), 1),
                            (NodeId::Base(x(g, s_next, t, w)), 1),
                        ],
                        0,
                    );
                    b.add_constraint(
                        ConstraintExpr::Linear(LinPred::leq(e, 1)),
                        format!("ov_{g}_{s}_{t}_{w}"),
                    );
                }
            }
        }
    }

    // 4. Daily limit <= 1 per (g, d, w).
    for g in 0..G {
        for d in 0..NUM_DAYS {
            for w in 0..W {
                let mut terms = Vec::new();
                for s in 0..S {
                    for (t, &day) in SLOT_DAYS.iter().enumerate() {
                        if day == d {
                            terms.push((NodeId::Base(x(g, s, t, w)), 1));
                        }
                    }
                }
                let e = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::leq(e, 1)),
                    format!("day_{g}_{d}_{w}"),
                );
            }
        }
    }

    // 5. Hard no-consecutive-block repeat <= 1 per (g, s, t, blk in 0..B-1).
    for g in 0..G {
        for s in 0..S {
            for t in 0..T {
                for blk in 0..(B - 1) {
                    let w0 = 2 * blk;
                    let e = b.lin_expr(
                        [
                            (NodeId::Base(x(g, s, t, w0)), 1),
                            (NodeId::Base(x(g, s, t, w0 + 1)), 1),
                            (NodeId::Base(x(g, s, t, w0 + 2)), 1),
                            (NodeId::Base(x(g, s, t, w0 + 3)), 1),
                        ],
                        0,
                    );
                    b.add_constraint(
                        ConstraintExpr::Linear(LinPred::leq(e, 1)),
                        format!("norep_{g}_{s}_{t}_{blk}"),
                    );
                }
            }
        }
    }

    let model = b.build().unwrap();
    let plan = EpochPlan {
        epochs: epoch_vars
            .into_iter()
            .enumerate()
            .map(|(w, vars)| Epoch {
                label: format!("E{w}"),
                vars,
                visual_week: Some(w),
            })
            .collect(),
    };

    let compiled = crate::compile::CompiledProblem::compile(&model, &plan).unwrap();
    assert!(!compiled.root_infeasible, "instance must be feasible");
    assert!(
        compiled.surrogate_cuts_added >= 24,
        "expected >= 24 surrogate capacity cuts, got {}",
        compiled.surrogate_cuts_added
    );

    for &seed in &MULTI_SEEDS {
        let cfg = HeuristicConfig {
            seed,
            stop_on_first_solution: true,
            time_limit_ms: Some(5_000),
            ..Default::default()
        };
        let out = HeuristicSolver::solve(&model, &plan, &cfg, &CancelToken::new()).unwrap();
        println!(
            "[hard_tight_block_capacity_11g_4s_6slots_12w seed={seed:#x}] status={:?} cuts={} elapsed={}ms nodes={} bt={} rb={} rst={} obj={:?}",
            out.status,
            compiled.surrogate_cuts_added,
            out.stats.elapsed_ms,
            out.stats.nodes,
            out.stats.backtracks,
            out.stats.inter_epoch_rollbacks,
            out.stats.restarts,
            out.stats.best_objective,
        );
        assert_eq!(
            out.status,
            SolveStatus::FirstSolutionFound,
            "seed {seed:#x} failed to find first solution: {:?}",
            out.stats
        );
        let sol = out.best_solution.as_ref().expect("solution present");
        verify_solution_exact(&model, &sol.base_values, sol.objective);
        let total: i64 = sol.base_values.iter().sum();
        assert_eq!(total, (G * S * B) as i64);
    }
}

#[test]
fn hard_daily_bottleneck_and_annual_teacher_quotas_20w() {
    // 10 groups, 3 streams, 5 resources/slots per stream, 20 weeks (= 10 bi-weekly blocks).
    // Day 0 holds 2 of 5 slots per stream (weekday bottleneck <= 1 per (g, day, w)),
    // paired with zero-slack annual resource quotas (sum_w x(g, s, t, w) <= 2 for 10 blocks / 5 slots)
    // and hard no-consecutive-block repeat.
    const G: usize = 10;
    const S: usize = 3;
    const T: usize = 5;
    const W: usize = 20;
    const B: usize = W / 2;
    const SLOT_DAYS: [usize; T] = [0, 0, 1, 2, 3];
    const NUM_DAYS: usize = 4;

    let mut b: IrBuilder<(usize, usize, usize, usize), &str, String> = IrBuilder::new();
    let mut vars = vec![vec![vec![vec![None; W]; T]; S]; G];
    let mut epoch_vars: Vec<Vec<BaseVarId>> =
        (0..W).map(|_| Vec::with_capacity(G * S * T)).collect();

    for (g, g_arr) in vars.iter_mut().enumerate() {
        for (s, s_arr) in g_arr.iter_mut().enumerate() {
            for (t, t_arr) in s_arr.iter_mut().enumerate() {
                for (w, cell) in t_arr.iter_mut().enumerate() {
                    let v = b.declare_base_var((g, s, t, w), VarKind::Bool).unwrap();
                    *cell = Some(v);
                    epoch_vars[w].push(v);
                }
            }
        }
    }
    let x = |g: usize, s: usize, t: usize, w: usize| vars[g][s][t][w].unwrap();

    // 1. Bi-weekly demand == 1 per (g, s, block).
    for g in 0..G {
        for s in 0..S {
            for blk in 0..B {
                let w0 = 2 * blk;
                let w1 = w0 + 1;
                let mut terms = Vec::with_capacity(2 * T);
                for t in 0..T {
                    terms.push((NodeId::Base(x(g, s, t, w0)), 1));
                    terms.push((NodeId::Base(x(g, s, t, w1)), 1));
                }
                let e = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::eq(e, 1)),
                    format!("dem_{g}_{s}_{blk}"),
                );
            }
        }
    }

    // 2. Slot capacity <= 1 per (s, t, w).
    for s in 0..S {
        for t in 0..T {
            for w in 0..W {
                let terms: Vec<_> = (0..G).map(|g| (NodeId::Base(x(g, s, t, w)), 1)).collect();
                let e = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::leq(e, 1)),
                    format!("cap_{s}_{t}_{w}"),
                );
            }
        }
    }

    // 3. Weekday bottleneck <= 1 per (g, d, w).
    for g in 0..G {
        for d in 0..NUM_DAYS {
            for w in 0..W {
                let mut terms = Vec::new();
                for s in 0..S {
                    for (t, &day) in SLOT_DAYS.iter().enumerate() {
                        if day == d {
                            terms.push((NodeId::Base(x(g, s, t, w)), 1));
                        }
                    }
                }
                let e = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::leq(e, 1)),
                    format!("day_{g}_{d}_{w}"),
                );
            }
        }
    }

    // 4. Zero-slack annual resource quotas: sum_{w=0..20} x(g, s, t, w) <= 2 per (g, s, t).
    for g in 0..G {
        for s in 0..S {
            for t in 0..T {
                let terms: Vec<_> = (0..W).map(|w| (NodeId::Base(x(g, s, t, w)), 1)).collect();
                let e = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::leq(e, 2)),
                    format!("quota_{g}_{s}_{t}"),
                );
            }
        }
    }

    // 5. Hard no-consecutive-block repeat <= 1 per (g, s, t, blk in 0..B-1).
    for g in 0..G {
        for s in 0..S {
            for t in 0..T {
                for blk in 0..(B - 1) {
                    let w0 = 2 * blk;
                    let e = b.lin_expr(
                        [
                            (NodeId::Base(x(g, s, t, w0)), 1),
                            (NodeId::Base(x(g, s, t, w0 + 1)), 1),
                            (NodeId::Base(x(g, s, t, w0 + 2)), 1),
                            (NodeId::Base(x(g, s, t, w0 + 3)), 1),
                        ],
                        0,
                    );
                    b.add_constraint(
                        ConstraintExpr::Linear(LinPred::leq(e, 1)),
                        format!("norep_{g}_{s}_{t}_{blk}"),
                    );
                }
            }
        }
    }

    let model = b.build().unwrap();
    let plan = EpochPlan {
        epochs: epoch_vars
            .into_iter()
            .enumerate()
            .map(|(w, vars)| Epoch {
                label: format!("E{w}"),
                vars,
                visual_week: Some(w),
            })
            .collect(),
    };

    let compiled = crate::compile::CompiledProblem::compile(&model, &plan).unwrap();
    assert!(!compiled.root_infeasible, "instance must be feasible");
    assert!(
        compiled.surrogate_cuts_added >= 30,
        "expected >= 30 surrogate capacity cuts, got {}",
        compiled.surrogate_cuts_added
    );

    for &seed in &MULTI_SEEDS {
        let cfg = HeuristicConfig {
            seed,
            stop_on_first_solution: true,
            time_limit_ms: Some(5_000),
            ..Default::default()
        };
        let out = HeuristicSolver::solve(&model, &plan, &cfg, &CancelToken::new()).unwrap();
        println!(
            "[hard_daily_bottleneck_and_annual_teacher_quotas_20w seed={seed:#x}] status={:?} cuts={} elapsed={}ms nodes={} bt={} rb={} rst={}",
            out.status,
            compiled.surrogate_cuts_added,
            out.stats.elapsed_ms,
            out.stats.nodes,
            out.stats.backtracks,
            out.stats.inter_epoch_rollbacks,
            out.stats.restarts,
        );
        assert_eq!(
            out.status,
            SolveStatus::FirstSolutionFound,
            "seed {seed:#x} failed to find first solution: {:?}",
            out.stats
        );
        let sol = out.best_solution.as_ref().expect("solution present");
        verify_solution_exact(&model, &sol.base_values, sol.objective);
        let total: i64 = sol.base_values.iter().sum();
        assert_eq!(total, (G * S * B) as i64);
    }
}

#[test]
fn hard_shifted_midyear_pause_week_parity_shift_15w() {
    // 12 groups, 3 streams, 6 slots/stream/week, 15 weeks, 7 zero-slack blocks per stream.
    // Stream 1 pauses on week 7, bridging block 3 across (6, 8) and shifting parity on weeks 9..14.
    const G: usize = 12;
    const S: usize = 3;
    const T: usize = 6;
    const W: usize = 15;
    const B: usize = 7;

    let stream_blocks: [[(usize, usize); B]; S] = [
        [(0, 1), (2, 3), (4, 5), (6, 7), (8, 9), (10, 11), (12, 13)],
        [(0, 1), (2, 3), (4, 5), (6, 8), (9, 10), (11, 12), (13, 14)],
        [(0, 1), (2, 3), (4, 5), (6, 7), (8, 9), (10, 11), (12, 13)],
    ];

    let mut active = [[false; W]; S];
    for s in 0..S {
        for &(w0, w1) in &stream_blocks[s] {
            active[s][w0] = true;
            active[s][w1] = true;
        }
    }

    let mut b: IrBuilder<(usize, usize, usize, usize), &str, String> = IrBuilder::new();
    let mut vars = vec![vec![vec![vec![None; W]; T]; S]; G];
    let mut epoch_vars = vec![Vec::new(); W];

    for (g, g_arr) in vars.iter_mut().enumerate() {
        for (s, s_arr) in g_arr.iter_mut().enumerate() {
            for (t, t_arr) in s_arr.iter_mut().enumerate() {
                for (w, cell) in t_arr.iter_mut().enumerate() {
                    if active[s][w] {
                        let v = b.declare_base_var((g, s, t, w), VarKind::Bool).unwrap();
                        *cell = Some(v);
                        epoch_vars[w].push(v);
                    }
                }
            }
        }
    }
    let x = |g: usize, s: usize, t: usize, w: usize| vars[g][s][t][w].unwrap();

    // 1. Zero-slack block demand == 1 per (s, g, block).
    for (s, blocks) in stream_blocks.iter().enumerate() {
        for g in 0..G {
            for (blk, &(w0, w1)) in blocks.iter().enumerate() {
                let mut terms = Vec::with_capacity(2 * T);
                for t in 0..T {
                    terms.push((NodeId::Base(x(g, s, t, w0)), 1));
                    terms.push((NodeId::Base(x(g, s, t, w1)), 1));
                }
                let e = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::eq(e, 1)),
                    format!("dem_{s}_{g}_{blk}"),
                );
            }
        }
    }

    // 2. Slot capacity <= 1 per active (s, t, w).
    for (s, s_active) in active.iter().enumerate() {
        for (w, &is_active) in s_active.iter().enumerate() {
            if !is_active {
                continue;
            }
            for t in 0..T {
                let terms: Vec<_> = (0..G).map(|g| (NodeId::Base(x(g, s, t, w)), 1)).collect();
                let e = b.lin_expr(terms, 0);
                b.add_constraint(
                    ConstraintExpr::Linear(LinPred::leq(e, 1)),
                    format!("cap_{s}_{t}_{w}"),
                );
            }
        }
    }

    // 3. Inter-stream overlap mutex x(g, s, t, w) + x(g, (s + 1) % S, t, w) <= 1 when both active.
    for (s, s_active) in active.iter().enumerate() {
        let s_next = (s + 1) % S;
        for (w, (&a0, &a1)) in s_active.iter().zip(active[s_next].iter()).enumerate() {
            if !(a0 && a1) {
                continue;
            }
            for g in 0..G {
                for t in 0..T {
                    let e = b.lin_expr(
                        [
                            (NodeId::Base(x(g, s, t, w)), 1),
                            (NodeId::Base(x(g, s_next, t, w)), 1),
                        ],
                        0,
                    );
                    b.add_constraint(
                        ConstraintExpr::Linear(LinPred::leq(e, 1)),
                        format!("ov_{s}_{g}_{t}_{w}"),
                    );
                }
            }
        }
    }

    // 4. Hard no-consecutive-block repeat <= 1 per (s, g, t, blk in 0..B-1).
    for (s, blocks) in stream_blocks.iter().enumerate() {
        for g in 0..G {
            for t in 0..T {
                for blk in 0..(B - 1) {
                    let (w0, w1) = blocks[blk];
                    let (w2, w3) = blocks[blk + 1];
                    let e = b.lin_expr(
                        [
                            (NodeId::Base(x(g, s, t, w0)), 1),
                            (NodeId::Base(x(g, s, t, w1)), 1),
                            (NodeId::Base(x(g, s, t, w2)), 1),
                            (NodeId::Base(x(g, s, t, w3)), 1),
                        ],
                        0,
                    );
                    b.add_constraint(
                        ConstraintExpr::Linear(LinPred::leq(e, 1)),
                        format!("norep_{s}_{g}_{t}_{blk}"),
                    );
                }
            }
        }
    }

    let model = b.build().unwrap();
    let plan = EpochPlan {
        epochs: epoch_vars
            .into_iter()
            .enumerate()
            .map(|(w, vars)| Epoch {
                label: format!("E{w}"),
                vars,
                visual_week: Some(w),
            })
            .collect(),
    };

    let compiled = crate::compile::CompiledProblem::compile(&model, &plan).unwrap();
    assert!(!compiled.root_infeasible, "instance must be feasible");
    assert!(
        compiled.surrogate_cuts_added >= 21,
        "expected >= 21 surrogate capacity cuts, got {}",
        compiled.surrogate_cuts_added
    );

    for &seed in &MULTI_SEEDS {
        let cfg = HeuristicConfig {
            seed,
            stop_on_first_solution: true,
            time_limit_ms: Some(5_000),
            ..Default::default()
        };
        let out = HeuristicSolver::solve(&model, &plan, &cfg, &CancelToken::new()).unwrap();
        println!(
            "[hard_shifted_midyear_pause_week_parity_shift_15w seed={seed:#x}] status={:?} cuts={} elapsed={}ms nodes={} bt={} rb={} rst={}",
            out.status,
            compiled.surrogate_cuts_added,
            out.stats.elapsed_ms,
            out.stats.nodes,
            out.stats.backtracks,
            out.stats.inter_epoch_rollbacks,
            out.stats.restarts,
        );
        assert_eq!(
            out.status,
            SolveStatus::FirstSolutionFound,
            "seed {seed:#x} failed to find first solution: {:?}",
            out.stats
        );
        let sol = out.best_solution.as_ref().expect("solution present");
        verify_solution_exact(&model, &sol.base_values, sol.objective);
        let total: i64 = sol.base_values.iter().sum();
        assert_eq!(total, (G * S * B) as i64);
    }
}

// ---------------------------------------------------------------------------
// 15. LNS Safety, Reversibility & Synthetic Benchmarks (Plan 4c.4)
// ---------------------------------------------------------------------------

/// Build a tight 0%-slack multi-epoch bi-weekly schedule benchmark with deceptive
/// local slot costs, inter-block repeat penalties (`+40`), odd-week incompatibilities
/// (`+60`), and next-week couplings (`+50`).
fn build_tight_multi_epoch_lns_model() -> (IrModel<String, String, String, String>, EpochPlan) {
    const G: usize = 8;
    const S: usize = 4;
    const W: usize = 12;
    const B: usize = W / 2;

    let mut b: IrBuilder<String, String, String, String> = IrBuilder::new();
    let mut vars = vec![vec![vec![None; W]; S]; G];
    let mut epoch_vars = vec![Vec::new(); W];

    for (g, g_arr) in vars.iter_mut().enumerate() {
        for (s, s_arr) in g_arr.iter_mut().enumerate() {
            for (w, cell) in s_arr.iter_mut().enumerate() {
                let v = b
                    .declare_base_var(format!("x_{g}_{s}_{w}"), VarKind::Bool)
                    .unwrap();
                *cell = Some(v);
                epoch_vars[w].push(v);
            }
        }
    }
    let x = |g: usize, s: usize, w: usize| vars[g][s][w].unwrap();

    // 1. ExactlyPeriodic(2) demand: 8 groups for 8 slot-week places per bi-weekly block (0% slack).
    for g in 0..G {
        for blk in 0..B {
            let w0 = 2 * blk;
            let w1 = w0 + 1;
            let mut terms = Vec::with_capacity(2 * S);
            for s in 0..S {
                terms.push((NodeId::Base(x(g, s, w0)), 1));
                terms.push((NodeId::Base(x(g, s, w1)), 1));
            }
            let e = b.lin_expr(terms, 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::eq(e, 1)),
                format!("dem_{g}_{blk}"),
            );
        }
    }

    // 2. Slot capacity <= 1 per (s, w).
    for w in 0..W {
        for s in 0..S {
            let terms: Vec<_> = (0..G).map(|g| (NodeId::Base(x(g, s, w)), 1)).collect();
            let e = b.lin_expr(terms, 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::leq(e, 1)),
                format!("cap_{s}_{w}"),
            );
        }
    }

    // 3. Deceptive local slot costs favoring slots 0, 1 (and even groups) in even weeks.
    for w in 0..W {
        let is_even_w = w % 2 == 0;
        for g in 0..G {
            for s in 0..S {
                let base_cost = if is_even_w {
                    if s < 2 { 1 } else { 3 }
                } else if s < 2 {
                    3
                } else {
                    1
                };
                let group_bias = if is_even_w && g % 2 == 1 { 2 } else { 0 };
                let e = b.lin_expr([(NodeId::Base(x(g, s, w)), 1)], 0);
                b.add_objective_tagged(
                    ObjectiveWeight::integer(base_cost + group_bias),
                    e,
                    format!("local_{g}_{s}_{w}"),
                );
            }
        }
    }

    // 4. Inter-block AvoidTwiceInARow (+40): same (g, s) in consecutive blocks blk and blk + 1.
    let mut blk_used = vec![vec![Vec::new(); S]; G];
    for (g, g_blk) in blk_used.iter_mut().enumerate() {
        for (s, s_blk) in g_blk.iter_mut().enumerate() {
            for blk in 0..B {
                let lits = b.bool_lits([
                    BoolLit::Pos(NodeId::Base(x(g, s, 2 * blk))),
                    BoolLit::Pos(NodeId::Base(x(g, s, 2 * blk + 1))),
                ]);
                let ex = b
                    .define_extra(format!("blk_used_{g}_{s}_{blk}"), ExtraDef::BoolOr(lits))
                    .unwrap();
                s_blk.push(ex);
            }
        }
    }
    for (g, g_blk) in blk_used.iter().enumerate() {
        for (s, s_blk) in g_blk.iter().enumerate() {
            for blk in 0..(B - 1) {
                let lits = b.bool_lits([
                    BoolLit::Pos(NodeId::Extra(s_blk[blk])),
                    BoolLit::Pos(NodeId::Extra(s_blk[blk + 1])),
                ]);
                let rep = b
                    .define_extra(format!("rep_{g}_{s}_{blk}"), ExtraDef::BoolAnd(lits))
                    .unwrap();
                let e = b.lin_expr([(NodeId::Extra(rep), 1)], 0);
                b.add_objective_tagged(
                    ObjectiveWeight::integer(40),
                    e,
                    format!("avoid_twice_{g}_{s}_{blk}"),
                );
            }
        }
    }

    // 5. Incompatibility (g, s_bad) (+60) concentrated on odd weeks so deceptive even-week
    //    choices trap remaining groups into incompatibilities in the following odd week.
    for blk in 0..B {
        let w_odd = 2 * blk + 1;
        for g in 0..G {
            let s_bad1 = (g + blk) % S;
            let e1 = b.lin_expr([(NodeId::Base(x(g, s_bad1, w_odd)), 1)], 0);
            b.add_objective_tagged(
                ObjectiveWeight::integer(60),
                e1,
                format!("incompat1_{g}_{blk}"),
            );
            if g % 2 == 1 {
                let s_bad2 = (g + blk + 1) % S;
                let e2 = b.lin_expr([(NodeId::Base(x(g, s_bad2, w_odd)), 1)], 0);
                b.add_objective_tagged(
                    ObjectiveWeight::integer(60),
                    e2,
                    format!("incompat2_{g}_{blk}"),
                );
            }
        }
    }

    // 6. Next-week coupling (+50): closes at w + 1 so myopic constructive search at week w
    //    cannot see it, whereas LNS repair sees it via `eval_var_all_atoms`.
    for w in 0..(W - 1) {
        for g in 0..G {
            let g_next = (g + 1) % G;
            for s in 0..S {
                if (g + s + w) % 2 == 0 {
                    let lits = b.bool_lits([
                        BoolLit::Pos(NodeId::Base(x(g, s, w))),
                        BoolLit::Pos(NodeId::Base(x(g_next, s, w + 1))),
                    ]);
                    let cpl = b
                        .define_extra(format!("cpl_{g}_{s}_{w}"), ExtraDef::BoolAnd(lits))
                        .unwrap();
                    let e = b.lin_expr([(NodeId::Extra(cpl), 1)], 0);
                    b.add_objective_tagged(
                        ObjectiveWeight::integer(50),
                        e,
                        format!("next_week_cpl_{g}_{s}_{w}"),
                    );
                }
            }
        }
    }

    let model = b.build().unwrap();
    let plan = EpochPlan {
        epochs: epoch_vars
            .into_iter()
            .enumerate()
            .map(|(w, vars)| Epoch {
                label: format!("W{w}"),
                vars,
                visual_week: Some(w),
            })
            .collect(),
    };
    (model, plan)
}

#[test]
fn lns_bypassed_on_first_solution_exact_exhausted_zero_restarts_and_no_objective() {
    let assert_no_lns = |events: &[IrSolverEvent], out: &crate::SolveOutcome, case: &str| {
        assert_eq!(out.stats.lns_iterations, 0, "{case}: lns_iterations != 0");
        assert_eq!(
            out.stats.lns_improvements, 0,
            "{case}: lns_improvements != 0"
        );
        let lns_snaps = events
            .iter()
            .filter(|ev| {
                matches!(
                    ev,
                    IrSolverEvent::Snapshot(s) if s.phase == SolverPhase::Lns
                )
            })
            .count();
        assert_eq!(
            lns_snaps, 0,
            "{case}: unexpected SolverPhase::Lns snapshots ({lns_snaps})"
        );
    };

    let (sched_model, sched_plan) = build_tight_multi_epoch_lns_model();

    // Case 1: stop_on_first_solution: true (with non-empty objective and lns_enabled: true).
    let mut ev1 = Vec::new();
    let cfg1 = HeuristicConfig {
        seed: 0x1111,
        stop_on_first_solution: true,
        lns_enabled: true,
        snapshot_interval_ms: 0,
        ..Default::default()
    };
    let out1 = HeuristicSolver::solve_with_events(
        &sched_model,
        &sched_plan,
        &cfg1,
        &CancelToken::new(),
        |ev| ev1.push(ev),
    )
    .unwrap();
    assert_eq!(out1.status, SolveStatus::FirstSolutionFound);
    assert!(out1.best_solution.is_some());
    verify_event_stream_invariants(&sched_model, &ev1, &out1);
    assert_no_lns(&ev1, &out1, "stop_on_first_solution");

    // Case 2: Exact SolveStatus::Exhausted on unique solution with objective in anytime mode.
    let mut b_uniq: IrBuilder<&str, &str, &str, &str> = IrBuilder::new();
    let u0 = b_uniq.declare_base_var("u0", VarKind::Bool).unwrap();
    let u1 = b_uniq.declare_base_var("u1", VarKind::Bool).unwrap();
    let u2 = b_uniq.declare_base_var("u2", VarKind::Bool).unwrap();
    let eu0 = b_uniq.lin_expr([(NodeId::Base(u0), 1)], 0);
    b_uniq.add_objective_tagged(ObjectiveWeight::integer(10), eu0, "prefer_u0_0");
    let sum12 = b_uniq.lin_expr([(NodeId::Base(u1), 1), (NodeId::Base(u2), 1)], 0);
    b_uniq.add_constraint(
        ConstraintExpr::Implies {
            cond: BoolLit::Neg(NodeId::Base(u0)),
            target: LinPred::geq(sum12, 2),
        },
        "trap_if_u0_0",
    );
    b_uniq.add_constraint(ConstraintExpr::Linear(LinPred::leq(sum12, 1)), "cap12");
    b_uniq.add_constraint(
        ConstraintExpr::Implies {
            cond: BoolLit::Pos(NodeId::Base(u0)),
            target: LinPred::leq(sum12, 0),
        },
        "fix_if_u0_1",
    );
    let uniq_model = b_uniq.build().unwrap();
    let uniq_plan = EpochPlan {
        epochs: vec![
            Epoch {
                label: "E0".into(),
                vars: vec![u0],
                visual_week: Some(0),
            },
            Epoch {
                label: "E1".into(),
                vars: vec![u1, u2],
                visual_week: Some(1),
            },
        ],
    };
    let mut ev2 = Vec::new();
    let cfg2 = HeuristicConfig {
        seed: 0x2222,
        stop_on_first_solution: false,
        lns_enabled: true,
        initial_noise: 0.0,
        snapshot_interval_ms: 0,
        ..Default::default()
    };
    let out2 = HeuristicSolver::solve_with_events(
        &uniq_model,
        &uniq_plan,
        &cfg2,
        &CancelToken::new(),
        |ev| ev2.push(ev),
    )
    .unwrap();
    assert_eq!(out2.status, SolveStatus::Exhausted);
    assert_eq!(
        out2.best_solution.as_ref().unwrap().base_values,
        vec![1, 0, 0]
    );
    verify_event_stream_invariants(&uniq_model, &ev2, &out2);
    assert_no_lns(&ev2, &out2, "exact_exhausted");

    // Case 3: max_restarts: Some(0) in anytime mode with objective.
    let mut ev3 = Vec::new();
    let cfg3 = HeuristicConfig {
        seed: 0x3333,
        stop_on_first_solution: false,
        lns_enabled: true,
        max_restarts: Some(0),
        snapshot_interval_ms: 0,
        ..Default::default()
    };
    let out3 = HeuristicSolver::solve_with_events(
        &sched_model,
        &sched_plan,
        &cfg3,
        &CancelToken::new(),
        |ev| ev3.push(ev),
    )
    .unwrap();
    assert_eq!(out3.status, SolveStatus::Stopped);
    assert_eq!(out3.stats.restarts, 0);
    assert!(out3.best_solution.is_some());
    verify_event_stream_invariants(&sched_model, &ev3, &out3);
    assert_no_lns(&ev3, &out3, "max_restarts_zero");

    // Case 4: Pure feasibility (0-objective) multi-epoch model in anytime mode.
    let mut b_feas: IrBuilder<(usize, usize, usize), &str, String> = IrBuilder::new();
    let mut fvars = vec![vec![vec![None; 3]; 4]; 4];
    let mut fepochs = vec![Vec::new(); 3];
    for (g, g_arr) in fvars.iter_mut().enumerate() {
        for (s, s_arr) in g_arr.iter_mut().enumerate() {
            for (w, cell) in s_arr.iter_mut().enumerate() {
                let v = b_feas.declare_base_var((g, s, w), VarKind::Bool).unwrap();
                *cell = Some(v);
                fepochs[w].push(v);
            }
        }
    }
    let fv = |g: usize, s: usize, w: usize| fvars[g][s][w].unwrap();
    for w in 0..3 {
        for g in 0..4 {
            let terms: Vec<_> = (0..4).map(|s| (NodeId::Base(fv(g, s, w)), 1)).collect();
            let e = b_feas.lin_expr(terms, 0);
            b_feas.add_constraint(
                ConstraintExpr::Linear(LinPred::eq(e, 1)),
                format!("fdem_{g}_{w}"),
            );
        }
        for s in 0..4 {
            let terms: Vec<_> = (0..4).map(|g| (NodeId::Base(fv(g, s, w)), 1)).collect();
            let e = b_feas.lin_expr(terms, 0);
            b_feas.add_constraint(
                ConstraintExpr::Linear(LinPred::leq(e, 1)),
                format!("fcap_{s}_{w}"),
            );
        }
    }
    let feas_model = b_feas.build().unwrap();
    let feas_plan = EpochPlan {
        epochs: fepochs
            .into_iter()
            .enumerate()
            .map(|(w, vars)| Epoch {
                label: format!("F{w}"),
                vars,
                visual_week: Some(w),
            })
            .collect(),
    };
    let mut ev4 = Vec::new();
    let cfg4 = HeuristicConfig {
        seed: 0x4444,
        stop_on_first_solution: false,
        lns_enabled: true,
        max_restarts: Some(3),
        max_nodes: Some(500),
        snapshot_interval_ms: 0,
        ..Default::default()
    };
    let out4 = HeuristicSolver::solve_with_events(
        &feas_model,
        &feas_plan,
        &cfg4,
        &CancelToken::new(),
        |ev| ev4.push(ev),
    )
    .unwrap();
    assert_eq!(out4.status, SolveStatus::Stopped);
    assert!(out4.best_solution.is_some());
    assert!(
        out4.stats.restarts >= 1,
        "expected anytime restart loop to run on 0-objective model, got stats: {:?}",
        out4.stats
    );
    verify_event_stream_invariants(&feas_model, &ev4, &out4);
    assert_no_lns(&ev4, &out4, "pure_feasibility_no_objective");
}

#[test]
fn lns_preserves_soundness_and_stream_invariants_under_cancel_and_node_limits() {
    let (model, plan) = build_tight_multi_epoch_lns_model();
    let seed = 0x5A5A_1234;

    // (a) Callback-driven CancelToken triggered upon observing a SolverPhase::Lns snapshot.
    let cancel = CancelToken::new();
    let cancel_cb = cancel.clone();
    let mut events_cancel = Vec::new();
    let cfg_cancel = HeuristicConfig {
        seed,
        stop_on_first_solution: false,
        lns_enabled: true,
        snapshot_interval_ms: 0,
        time_limit_ms: Some(5_000),
        ..Default::default()
    };
    let out_cancel =
        HeuristicSolver::solve_with_events(&model, &plan, &cfg_cancel, &cancel, |ev| {
            if let IrSolverEvent::Snapshot(snap) = &ev
                && snap.phase == SolverPhase::Lns
                && snap.stats.lns_iterations >= 1
            {
                cancel_cb.cancel();
            }
            events_cancel.push(ev);
        })
        .unwrap();
    assert!(
        cancel.is_cancelled(),
        "expected callback to observe LNS snapshot and cancel"
    );
    assert_eq!(out_cancel.status, SolveStatus::Stopped);
    assert_ne!(out_cancel.status, SolveStatus::Exhausted);
    assert_ne!(out_cancel.status, SolveStatus::Infeasible);
    assert!(out_cancel.best_solution.is_some());
    assert!(out_cancel.stats.lns_iterations >= 1);
    let lns_snaps_cancel = events_cancel
        .iter()
        .filter(|ev| {
            matches!(
                ev,
                IrSolverEvent::Snapshot(s) if s.phase == SolverPhase::Lns
            )
        })
        .count();
    assert!(
        lns_snaps_cancel >= 1,
        "expected >= 1 SolverPhase::Lns snapshot during cancel run"
    );
    verify_event_stream_invariants(&model, &events_cancel, &out_cancel);

    // (b) Strict max_nodes cutoff mid-LNS (`first_nodes + 300`).
    let first_out = HeuristicSolver::solve(
        &model,
        &plan,
        &HeuristicConfig {
            seed,
            stop_on_first_solution: true,
            ..Default::default()
        },
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(first_out.status, SolveStatus::FirstSolutionFound);
    let node_cap = first_out.stats.nodes + 300;

    let mut events_nodes = Vec::new();
    let cfg_nodes = HeuristicConfig {
        seed,
        stop_on_first_solution: false,
        lns_enabled: true,
        max_nodes: Some(node_cap),
        time_limit_ms: Some(10_000),
        snapshot_interval_ms: 0,
        ..Default::default()
    };
    let out_nodes =
        HeuristicSolver::solve_with_events(&model, &plan, &cfg_nodes, &CancelToken::new(), |ev| {
            events_nodes.push(ev)
        })
        .unwrap();
    assert_eq!(out_nodes.status, SolveStatus::Stopped);
    assert_ne!(out_nodes.status, SolveStatus::Exhausted);
    assert_ne!(out_nodes.status, SolveStatus::Infeasible);
    assert!(out_nodes.best_solution.is_some());
    assert!(
        out_nodes.stats.lns_iterations > 0,
        "expected LNS to execute before max_nodes cutoff"
    );
    let lns_snaps_nodes = events_nodes
        .iter()
        .filter(|ev| {
            matches!(
                ev,
                IrSolverEvent::Snapshot(s) if s.phase == SolverPhase::Lns
            )
        })
        .count();
    assert!(
        lns_snaps_nodes >= 1,
        "expected >= 1 SolverPhase::Lns snapshot during max_nodes run"
    );
    for ev in &events_nodes {
        let nodes = match ev {
            IrSolverEvent::Snapshot(s) => s.stats.nodes,
            IrSolverEvent::Incumbent(i) => i.stats.nodes,
            IrSolverEvent::Finished(o) => o.stats.nodes,
            IrSolverEvent::ParetoArchive(_) => continue,
        };
        assert!(
            nodes <= node_cap,
            "stats.nodes ({nodes}) exceeded max_nodes ({node_cap}) on event {ev:?}"
        );
    }
    verify_event_stream_invariants(&model, &events_nodes, &out_nodes);
}

#[test]
fn lns_strictly_improves_tight_multi_epoch_schedule_over_pure_restarts() {
    let (model, plan) = build_tight_multi_epoch_lns_model();
    let seed = 0x4C4E_5301;
    let node_budget = 60_000;

    let mut ev_no_lns = Vec::new();
    let cfg_no_lns = HeuristicConfig {
        seed,
        stop_on_first_solution: false,
        lns_enabled: false,
        max_nodes: Some(node_budget),
        time_limit_ms: None,
        ..Default::default()
    };
    let out_no_lns =
        HeuristicSolver::solve_with_events(&model, &plan, &cfg_no_lns, &CancelToken::new(), |ev| {
            ev_no_lns.push(ev)
        })
        .unwrap();
    verify_event_stream_invariants(&model, &ev_no_lns, &out_no_lns);
    assert_eq!(out_no_lns.stats.lns_iterations, 0);
    assert_eq!(out_no_lns.stats.lns_improvements, 0);

    let mut ev_lns = Vec::new();
    let cfg_lns = HeuristicConfig {
        seed,
        stop_on_first_solution: false,
        lns_enabled: true,
        max_nodes: Some(node_budget),
        time_limit_ms: None,
        ..Default::default()
    };
    let out_lns =
        HeuristicSolver::solve_with_events(&model, &plan, &cfg_lns, &CancelToken::new(), |ev| {
            ev_lns.push(ev)
        })
        .unwrap();
    verify_event_stream_invariants(&model, &ev_lns, &out_lns);

    let sol_no_lns = out_no_lns
        .best_solution
        .as_ref()
        .expect("pure restarts sol");
    let sol_lns = out_lns.best_solution.as_ref().expect("lns sol");
    let first_obj = ev_lns
        .iter()
        .find_map(|ev| match ev {
            IrSolverEvent::Incumbent(i) => Some(i.objective),
            _ => None,
        })
        .expect("first incumbent");

    println!(
        "[bench_tight_multi_epoch] first={:.1} no_lns={:.1} ({}ms, nodes={}, rst={}) lns={:.1} ({}ms, nodes={}, lns_impr={}/{}, rst={})",
        first_obj,
        sol_no_lns.objective,
        out_no_lns.stats.elapsed_ms,
        out_no_lns.stats.nodes,
        out_no_lns.stats.restarts,
        sol_lns.objective,
        out_lns.stats.elapsed_ms,
        out_lns.stats.nodes,
        out_lns.stats.lns_improvements,
        out_lns.stats.lns_iterations,
        out_lns.stats.restarts,
    );

    assert!(
        out_lns.stats.lns_iterations > 0,
        "expected lns_iterations > 0"
    );
    assert!(
        out_lns.stats.lns_improvements > 0,
        "expected lns_improvements > 0"
    );
    assert!(
        sol_lns.objective < sol_no_lns.objective - 1e-6,
        "expected LNS ({:.3}) to strictly beat pure restarts ({:.3})",
        sol_lns.objective,
        sol_no_lns.objective
    );
}

#[test]
fn lns_distant_epoch_pair_optimizes_annual_rotation_balance() {
    // 6 groups, 3 teachers/slots, 12 weeks, 1/week + cap 2/slot = 0% slack.
    // Annual rotation excess: sum_{g, t} MaxZero(count(g, t) - 4) with weight +100.
    // Deceptive local slot cost biases weeks 0..5 toward t=0 and weeks 6..11 toward t=1.
    const G: usize = 6;
    const T: usize = 3;
    const W: usize = 12;

    let mut b: IrBuilder<String, String, String, String> = IrBuilder::new();
    let mut vars = vec![vec![vec![None; W]; T]; G];
    let mut epoch_vars = vec![Vec::new(); W];

    for (g, g_arr) in vars.iter_mut().enumerate() {
        for (t, t_arr) in g_arr.iter_mut().enumerate() {
            for (w, cell) in t_arr.iter_mut().enumerate() {
                let v = b
                    .declare_base_var(format!("r_{g}_{t}_{w}"), VarKind::Bool)
                    .unwrap();
                *cell = Some(v);
                epoch_vars[w].push(v);
            }
        }
    }
    let x = |g: usize, t: usize, w: usize| vars[g][t][w].unwrap();

    // 1. Each group has exactly 1 teacher per week.
    for w in 0..W {
        for g in 0..G {
            let terms: Vec<_> = (0..T).map(|t| (NodeId::Base(x(g, t, w)), 1)).collect();
            let e = b.lin_expr(terms, 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::eq(e, 1)),
                format!("dem_{g}_{w}"),
            );
        }
    }

    // 2. Each teacher takes at most 2 groups per week (3 * 2 = 6 == G -> 0% slack).
    for w in 0..W {
        for t in 0..T {
            let terms: Vec<_> = (0..G).map(|g| (NodeId::Base(x(g, t, w)), 1)).collect();
            let e = b.lin_expr(terms, 0);
            b.add_constraint(
                ConstraintExpr::Linear(LinPred::leq(e, 2)),
                format!("cap_{t}_{w}"),
            );
        }
    }

    // 3. Annual rotation balance objective: MaxZero(count(g, t) - 4) * 100.
    for g in 0..G {
        for t in 0..T {
            let terms: Vec<_> = (0..W).map(|w| (NodeId::Base(x(g, t, w)), 1)).collect();
            let diff = b.lin_expr(terms, -4);
            let ex = b
                .define_extra(format!("excess_{g}_{t}"), ExtraDef::MaxZero(diff))
                .unwrap();
            let e = b.lin_expr([(NodeId::Extra(ex), 1)], 0);
            b.add_objective_tagged(ObjectiveWeight::integer(100), e, format!("rot_{g}_{t}"));
        }
    }

    // 4. Deceptive local slot cost biasing weeks 0..5 toward t=0 and weeks 6..11 toward t=1.
    for w in 0..W {
        for g in 0..G {
            for t in 0..T {
                let local_cost = if w < 6 {
                    match t {
                        0 => 0,
                        1 => 2,
                        _ => 4,
                    }
                } else {
                    match t {
                        1 => 0,
                        2 => 2,
                        _ => 4,
                    }
                };
                if local_cost > 0 {
                    let e = b.lin_expr([(NodeId::Base(x(g, t, w)), 1)], 0);
                    b.add_objective_tagged(
                        ObjectiveWeight::integer(local_cost),
                        e,
                        format!("bias_{g}_{t}_{w}"),
                    );
                }
            }
        }
    }

    let model = b.build().unwrap();
    let plan = EpochPlan {
        epochs: epoch_vars
            .into_iter()
            .enumerate()
            .map(|(w, vars)| Epoch {
                label: format!("W{w}"),
                vars,
                visual_week: Some(w),
            })
            .collect(),
    };

    let seed = 0x4C4E_5302;
    let node_budget = 50_000;

    let mut ev_no_lns = Vec::new();
    let cfg_no_lns = HeuristicConfig {
        seed,
        stop_on_first_solution: false,
        lns_enabled: false,
        max_nodes: Some(node_budget),
        time_limit_ms: None,
        ..Default::default()
    };
    let out_no_lns =
        HeuristicSolver::solve_with_events(&model, &plan, &cfg_no_lns, &CancelToken::new(), |ev| {
            ev_no_lns.push(ev)
        })
        .unwrap();
    verify_event_stream_invariants(&model, &ev_no_lns, &out_no_lns);
    assert_eq!(out_no_lns.stats.lns_iterations, 0);
    assert_eq!(out_no_lns.stats.lns_improvements, 0);

    let mut ev_lns = Vec::new();
    let cfg_lns = HeuristicConfig {
        seed,
        stop_on_first_solution: false,
        lns_enabled: true,
        max_nodes: Some(node_budget),
        time_limit_ms: None,
        ..Default::default()
    };
    let out_lns =
        HeuristicSolver::solve_with_events(&model, &plan, &cfg_lns, &CancelToken::new(), |ev| {
            ev_lns.push(ev)
        })
        .unwrap();
    verify_event_stream_invariants(&model, &ev_lns, &out_lns);

    let sol_no_lns = out_no_lns
        .best_solution
        .as_ref()
        .expect("pure restarts sol");
    let sol_lns = out_lns.best_solution.as_ref().expect("lns sol");
    let first_obj = ev_lns
        .iter()
        .find_map(|ev| match ev {
            IrSolverEvent::Incumbent(i) => Some(i.objective),
            _ => None,
        })
        .expect("first incumbent");

    println!(
        "[bench_annual_rotation_balance] first={:.1} no_lns={:.1} ({}ms, nodes={}, rst={}) lns={:.1} ({}ms, nodes={}, lns_impr={}/{}, rst={})",
        first_obj,
        sol_no_lns.objective,
        out_no_lns.stats.elapsed_ms,
        out_no_lns.stats.nodes,
        out_no_lns.stats.restarts,
        sol_lns.objective,
        out_lns.stats.elapsed_ms,
        out_lns.stats.nodes,
        out_lns.stats.lns_improvements,
        out_lns.stats.lns_iterations,
        out_lns.stats.restarts,
    );

    assert!(
        out_lns.stats.lns_iterations > 0,
        "expected lns_iterations > 0"
    );
    assert!(
        out_lns.stats.lns_improvements > 0,
        "expected lns_improvements > 0"
    );
    assert!(
        sol_lns.objective < first_obj - 500.0,
        "expected LNS ({:.1}) to reduce objective by > 500 from 1st solution ({:.1})",
        sol_lns.objective,
        first_obj
    );
    assert!(
        sol_lns.objective < sol_no_lns.objective - 1e-6,
        "expected LNS ({:.3}) to strictly beat pure restarts ({:.3})",
        sol_lns.objective,
        sol_no_lns.objective
    );
}

#[test]
fn lns_snapshots_never_show_erased_level_zero_grid() {
    let (model, plan) = build_tight_multi_epoch_lns_model();
    let num_base = model.num_base_vars();
    let cfg = HeuristicConfig {
        seed: 0x4C4E_535F_534E_4150,
        stop_on_first_solution: false,
        lns_enabled: true,
        snapshot_interval_ms: 0,
        max_nodes: Some(5_000),
        time_limit_ms: Some(10_000),
        ..Default::default()
    };

    let mut events = Vec::new();
    let outcome =
        HeuristicSolver::solve_with_events(&model, &plan, &cfg, &CancelToken::new(), |ev| {
            events.push(ev);
        })
        .unwrap();

    verify_event_stream_invariants(&model, &events, &outcome);
    assert!(outcome.stats.lns_iterations >= 3);

    let lns_snapshots: Vec<_> = events
        .iter()
        .filter_map(|ev| match ev {
            IrSolverEvent::Snapshot(s) if s.phase == SolverPhase::Lns => Some(s),
            _ => None,
        })
        .collect();
    assert!(
        lns_snapshots.len() >= 3,
        "expected >= 3 SolverPhase::Lns snapshots, got {}",
        lns_snapshots.len()
    );

    let mut saw_pinned_with_destroyed_hole = false;
    for (idx, snap) in lns_snapshots.iter().enumerate() {
        assert_eq!(snap.base_states.len(), num_base);
        let unassigned = snap
            .base_states
            .iter()
            .filter(|&&st| st == BaseVarVisualState::Unassigned)
            .count();
        let assigned = num_base - unassigned;
        assert!(
            assigned > num_base / 2,
            "LNS snapshot #{idx} showed an erased grid ({assigned}/{num_base} assigned, {unassigned} unassigned)"
        );
        if unassigned > 0 {
            saw_pinned_with_destroyed_hole = true;
        }
    }
    assert!(
        saw_pinned_with_destroyed_hole,
        "expected at least one LNS snapshot showing the pinned grid with a localized destroyed hole"
    );
}

// ---------------------------------------------------------------------------
// 16. Plan 4d — ILS ElitePool + Large Ruin & Multi-Seed Portfolio Public API Contracts
// ---------------------------------------------------------------------------

#[test]
fn elite_pool_preserves_diversity_and_large_ruin_escapes_local_minimum() {
    use crate::lns::{DEFAULT_ELITE_POOL_CAPACITY, ElitePool, LNS_LARGE_RUIN_STAGNANT_ITERS};

    // Part A: ElitePool diversity, near-clone replacement, sorted capacity eviction.
    assert_eq!(
        ElitePool::new(60, 60).capacity(),
        DEFAULT_ELITE_POOL_CAPACITY
    );
    let mut pool = ElitePool::with_capacity(5, 60, 60);
    assert_eq!(pool.min_hamming(), 2);
    let root_fixed = vec![false; 60];

    let baseline = vec![0i64; 60];
    assert!(pool.try_insert(&baseline, 100.0, &root_fixed));
    assert_eq!(pool.len(), 1);

    // Near-clone (free Hamming distance 1 < min_hamming == 2): rejected at 100.0, replaces in place at 90.0.
    let mut near_clone = baseline.clone();
    near_clone[0] = 1;
    assert!(!pool.try_insert(&near_clone, 100.0, &root_fixed));
    assert_eq!(pool.len(), 1);
    assert!(pool.try_insert(&near_clone, 90.0, &root_fixed));
    assert_eq!(pool.len(), 1);
    assert!((pool.best().unwrap().objective - 90.0).abs() < 1e-12);
    assert_eq!(pool.best().unwrap().values, near_clone);

    // Insert 4 disjoint 4-variable-block entries -> reaches capacity (5), sorted ascending.
    let disjoint_objs = [80.0, 60.0, 40.0, 20.0];
    for (idx, &obj) in disjoint_objs.iter().enumerate() {
        let mut vals = vec![0i64; 60];
        let start = (idx + 1) * 4;
        for v in &mut vals[start..(start + 4)] {
            *v = 1;
        }
        assert!(
            pool.try_insert(&vals, obj, &root_fixed),
            "expected disjoint entry #{idx} (obj={obj}) to be accepted"
        );
    }
    assert_eq!(pool.len(), 5);
    let objs_after_5: Vec<f64> = pool.entries().iter().map(|e| e.objective).collect();
    assert_eq!(objs_after_5, vec![20.0, 40.0, 60.0, 80.0, 90.0]);

    // Insert 6th disjoint entry at 50.0 -> evicts worst (90.0), maintains sorted order.
    let mut sixth = vec![0i64; 60];
    for v in &mut sixth[24..28] {
        *v = 1;
    }
    assert!(pool.try_insert(&sixth, 50.0, &root_fixed));
    assert_eq!(pool.len(), 5);
    let objs_after_6: Vec<f64> = pool.entries().iter().map(|e| e.objective).collect();
    assert_eq!(objs_after_6, vec![20.0, 40.0, 50.0, 60.0, 80.0]);

    // Verify pairwise free Hamming distance >= min_hamming across all elite entries.
    let entries = pool.entries();
    for i in 0..entries.len() {
        for j in (i + 1)..entries.len() {
            let hamming = entries[i]
                .values
                .iter()
                .zip(entries[j].values.iter())
                .zip(root_fixed.iter())
                .filter(|&((&a, &b), &fixed)| !fixed && a != b)
                .count();
            assert!(
                hamming >= pool.min_hamming(),
                "elite pair ({i}, {j}) violated diversity: free Hamming {hamming} < {}",
                pool.min_hamming()
            );
        }
    }

    // Part B: 12-epoch Ising Double-Well trap (0 hard constraints).
    // Local EpochWindow maxes out at 4 epochs (< 5-spin ferromagnetic block 7..=11),
    // so only Level-2 Large Ruin can simultaneously flip spins 7..=11 from 0 to 1.
    const W: usize = 12;
    let mut b: IrBuilder<usize, String, String, String> = IrBuilder::new();
    let vars: Vec<BaseVarId> = (0..W)
        .map(|w| b.declare_base_var(w, VarKind::Bool).unwrap())
        .collect();

    for (w, &v) in vars.iter().enumerate().take(7) {
        let e = b.lin_expr([(NodeId::Base(v), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(2), e, format!("cold_{w}"));
    }

    let e7 = b.lin_expr([(NodeId::Base(vars[7]), 1)], 0);
    b.add_objective_tagged(ObjectiveWeight::integer(50), e7, "well_bias_7".into());

    for w in 7..11 {
        let lits_pn = b.bool_lits([
            BoolLit::Pos(NodeId::Base(vars[w])),
            BoolLit::Neg(NodeId::Base(vars[w + 1])),
        ]);
        let pn = b
            .define_extra(format!("ferro_pn_{w}"), ExtraDef::BoolAnd(lits_pn))
            .unwrap();
        let e_pn = b.lin_expr([(NodeId::Extra(pn), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(600), e_pn, format!("bar_pn_{w}"));

        let lits_np = b.bool_lits([
            BoolLit::Neg(NodeId::Base(vars[w])),
            BoolLit::Pos(NodeId::Base(vars[w + 1])),
        ]);
        let np = b
            .define_extra(format!("ferro_np_{w}"), ExtraDef::BoolAnd(lits_np))
            .unwrap();
        let e_np = b.lin_expr([(NodeId::Extra(np), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(600), e_np, format!("bar_np_{w}"));
    }

    let end_lits = b.bool_lits([
        BoolLit::Neg(NodeId::Base(vars[7])),
        BoolLit::Neg(NodeId::Base(vars[11])),
    ]);
    let end_pen = b
        .define_extra("endpoint_basin".into(), ExtraDef::BoolAnd(end_lits))
        .unwrap();
    let e_end = b.lin_expr([(NodeId::Extra(end_pen), 1)], 0);
    b.add_objective_tagged(ObjectiveWeight::integer(200), e_end, "basin_pen".into());

    let model = b.build().unwrap();
    let plan = EpochPlan {
        epochs: vars
            .iter()
            .enumerate()
            .map(|(w, &v)| Epoch {
                label: format!("E{w}"),
                vars: vec![v],
                visual_week: Some(w),
            })
            .collect(),
    };

    let cfg = HeuristicConfig {
        seed: 10,
        stop_on_first_solution: false,
        initial_noise: 0.0,
        lns_enabled: true,
        max_restarts: Some(1),
        snapshot_interval_ms: 0,
        elite_pool_capacity: 5,
        ..Default::default()
    };

    let mut events = Vec::new();
    let outcome =
        HeuristicSolver::solve_with_events(&model, &plan, &cfg, &CancelToken::new(), |ev| {
            events.push(ev);
        })
        .unwrap();

    verify_event_stream_invariants(&model, &events, &outcome);

    let incumbents: Vec<_> = events
        .iter()
        .filter_map(|ev| match ev {
            IrSolverEvent::Incumbent(inc) => Some(inc),
            _ => None,
        })
        .collect();
    assert!(
        incumbents.len() >= 2,
        "expected initial local-minimum incumbent + Large Ruin escape incumbent, got {} (status={:?}, stats={:?}, best={:?})",
        incumbents.len(),
        outcome.status,
        outcome.stats,
        outcome.best_solution,
    );

    let first = incumbents[0];
    assert!(
        (first.objective - 200.0).abs() < 1e-9,
        "expected first incumbent trapped at 200.0, got {}",
        first.objective
    );
    assert_eq!(first.stats.lns_iterations, 0);
    assert_eq!(first.stats.restarts, 0);

    let escaping = incumbents
        .iter()
        .find(|inc| inc.objective <= 55.0)
        .expect("expected Large Ruin to escape the Ising Double-Well to objective <= 55.0");
    assert_eq!(
        escaping.stats.restarts, 0,
        "escape must happen inside LNS round 0 (before constructive restart)"
    );
    assert!(
        escaping.stats.lns_iterations > LNS_LARGE_RUIN_STAGNANT_ITERS,
        "expected escape after > {} local stagnant LNS iterations, got {}",
        LNS_LARGE_RUIN_STAGNANT_ITERS,
        escaping.stats.lns_iterations
    );
    assert!(
        escaping.stats.lns_improvements >= 1,
        "expected lns_improvements >= 1 on escaping incumbent"
    );

    let best = outcome
        .best_solution
        .as_ref()
        .expect("outcome must contain global optimum");
    assert!(
        (best.objective - 50.0).abs() < 1e-9,
        "expected final best objective == 50.0, got {}",
        best.objective
    );
    assert_eq!(
        &best.base_values[7..12],
        &[1, 1, 1, 1, 1],
        "expected all 5 spins in 7..12 flipped to 1, got {:?}",
        &best.base_values[7..12]
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn portfolio_stops_all_workers_on_first_solution_and_maintains_monotone_incumbents() {
    let (model, plan) = build_tight_multi_epoch_lns_model();
    let num_base = model.num_base_vars();

    // Case A: stop_on_first_solution: true, threads: Some(4).
    let cfg_first = HeuristicConfig {
        seed: 0x4D04_1001,
        stop_on_first_solution: true,
        lns_enabled: true,
        threads: Some(4),
        time_limit_ms: Some(5_000),
        snapshot_interval_ms: 0,
        ..Default::default()
    };
    let mut events_first = Vec::new();
    let out_first = HeuristicSolver::solve_portfolio_with_events(
        &model,
        &plan,
        &cfg_first,
        &CancelToken::new(),
        |ev| events_first.push(ev),
    )
    .unwrap();

    assert_eq!(out_first.status, SolveStatus::FirstSolutionFound);
    verify_event_stream_invariants(&model, &events_first, &out_first);

    let incumbents_first: Vec<_> = events_first
        .iter()
        .filter_map(|ev| match ev {
            IrSolverEvent::Incumbent(inc) => Some(inc),
            _ => None,
        })
        .collect();
    assert_eq!(
        incumbents_first.len(),
        1,
        "stop_on_first_solution must emit strictly 1 Incumbent, got {}",
        incumbents_first.len()
    );
    assert_eq!(out_first.stats.lns_iterations, 0);
    assert_eq!(out_first.stats.lns_improvements, 0);
    let lns_snaps_first = events_first
        .iter()
        .filter(|ev| matches!(ev, IrSolverEvent::Snapshot(s) if s.phase == SolverPhase::Lns))
        .count();
    assert_eq!(
        lns_snaps_first, 0,
        "stop_on_first_solution must emit 0 SolverPhase::Lns snapshots"
    );
    assert_eq!(
        out_first.best_solution.as_ref(),
        Some(incumbents_first[0]),
        "best_solution must match the single emitted Incumbent"
    );

    // Case B: anytime portfolio with 4 workers and bounded restarts.
    let cfg_anytime = HeuristicConfig {
        seed: 0x4D04_1002,
        stop_on_first_solution: false,
        lns_enabled: true,
        threads: Some(4),
        max_restarts: Some(2),
        time_limit_ms: Some(5_000),
        snapshot_interval_ms: 0,
        ..Default::default()
    };
    let mut events_anytime = Vec::new();
    let out_anytime = HeuristicSolver::solve_portfolio_with_events(
        &model,
        &plan,
        &cfg_anytime,
        &CancelToken::new(),
        |ev| events_anytime.push(ev),
    )
    .unwrap();

    assert_eq!(out_anytime.status, SolveStatus::Stopped);
    verify_event_stream_invariants(&model, &events_anytime, &out_anytime);

    let incumbents_anytime: Vec<_> = events_anytime
        .iter()
        .filter_map(|ev| match ev {
            IrSolverEvent::Incumbent(inc) => Some(inc),
            _ => None,
        })
        .collect();
    assert!(
        incumbents_anytime.len() >= 2,
        "expected >= 2 incumbents in anytime portfolio run, got {}",
        incumbents_anytime.len()
    );
    let first_obj = incumbents_anytime.first().unwrap().objective;
    let last_obj = incumbents_anytime.last().unwrap().objective;
    assert!(
        last_obj < first_obj - 1e-6,
        "expected last incumbent ({last_obj}) strictly better than first ({first_obj})"
    );
    assert!(out_anytime.stats.lns_iterations > 0);
    assert!(out_anytime.stats.lns_improvements > 0);
    assert!(
        out_anytime.stats.solutions_found >= incumbents_anytime.len() as u64,
        "solutions_found ({}) < emitted incumbents ({})",
        out_anytime.stats.solutions_found,
        incumbents_anytime.len()
    );
    assert!(out_anytime.stats.nodes > 0);

    let lns_snaps_anytime: Vec<_> = events_anytime
        .iter()
        .filter_map(|ev| match ev {
            IrSolverEvent::Snapshot(s) if s.phase == SolverPhase::Lns => Some(s),
            _ => None,
        })
        .collect();
    assert!(
        !lns_snaps_anytime.is_empty(),
        "expected >= 1 SolverPhase::Lns snapshot during anytime portfolio run"
    );
    for (idx, snap) in lns_snaps_anytime.iter().enumerate() {
        assert_eq!(snap.base_states.len(), num_base);
        let assigned = snap
            .base_states
            .iter()
            .filter(|&&st| st != BaseVarVisualState::Unassigned)
            .count();
        assert!(
            assigned > num_base / 2,
            "portfolio LNS snapshot #{idx} showed erased grid ({assigned}/{num_base} assigned)"
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn portfolio_cancel_and_exact_infeasible_soundness() {
    // Case A: external CancelToken cancelled inside on_event upon first Incumbent.
    let (tight_model, tight_plan) = build_tight_multi_epoch_lns_model();
    let cancel = CancelToken::new();
    let cancel_cb = cancel.clone();
    let cfg_cancel = HeuristicConfig {
        seed: 0x4D04_2001,
        stop_on_first_solution: false,
        lns_enabled: true,
        threads: Some(4),
        time_limit_ms: Some(5_000),
        snapshot_interval_ms: 0,
        ..Default::default()
    };
    let mut events_cancel = Vec::new();
    let out_cancel = HeuristicSolver::solve_portfolio_with_events(
        &tight_model,
        &tight_plan,
        &cfg_cancel,
        &cancel,
        |ev| {
            if matches!(ev, IrSolverEvent::Incumbent(_)) {
                cancel_cb.cancel();
            }
            events_cancel.push(ev);
        },
    )
    .unwrap();
    assert!(cancel.is_cancelled());
    assert_eq!(out_cancel.status, SolveStatus::Stopped);
    assert!(out_cancel.best_solution.is_some());
    verify_event_stream_invariants(&tight_model, &events_cancel, &out_cancel);

    // Case B: 3-pigeons-in-2-holes with 2-epoch plan ([P0+P1, P2]) -> exact Infeasible.
    let (small_model, small_plan) = build_multi_epoch_pigeonhole(3, 2);
    let two_ep_plan = EpochPlan {
        epochs: vec![
            Epoch {
                label: "P0_P1".into(),
                vars: [
                    small_plan.epochs[0].vars.clone(),
                    small_plan.epochs[1].vars.clone(),
                ]
                .concat(),
                visual_week: Some(0),
            },
            small_plan.epochs[2].clone(),
        ],
    };
    let cfg_infeas = HeuristicConfig {
        seed: 0x4D04_2002,
        threads: Some(4),
        epoch_backtrack_budget: 10_000,
        luby_unit: 10_000,
        ..Default::default()
    };
    let mut events_infeas = Vec::new();
    let out_infeas = HeuristicSolver::solve_portfolio_with_events(
        &small_model,
        &two_ep_plan,
        &cfg_infeas,
        &CancelToken::new(),
        |ev| events_infeas.push(ev),
    )
    .unwrap();
    assert_eq!(out_infeas.status, SolveStatus::Infeasible);
    assert!(out_infeas.best_solution.is_none());
    verify_event_stream_invariants(&small_model, &events_infeas, &out_infeas);

    // Case C: 4-pigeons-in-3-holes (4 epochs) with tight incomplete cut -> Stopped, never false Infeasible.
    let (big_model, big_plan) = build_multi_epoch_pigeonhole(4, 3);
    let cfg_incomplete = HeuristicConfig {
        seed: 0x4D04_2003,
        threads: Some(4),
        epoch_backtrack_budget: 1,
        luby_unit: 4,
        max_restarts: Some(2),
        ..Default::default()
    };
    let mut events_incomplete = Vec::new();
    let out_incomplete = HeuristicSolver::solve_portfolio_with_events(
        &big_model,
        &big_plan,
        &cfg_incomplete,
        &CancelToken::new(),
        |ev| events_incomplete.push(ev),
    )
    .unwrap();
    assert_eq!(out_incomplete.status, SolveStatus::Stopped);
    assert_ne!(out_incomplete.status, SolveStatus::Infeasible);
    assert!(out_incomplete.best_solution.is_none());
    verify_event_stream_invariants(&big_model, &events_incomplete, &out_incomplete);

    // Case D: threads: Some(0) -> Err(SolveError::InvalidConfig(_)).
    let cfg_zero_threads = HeuristicConfig {
        threads: Some(0),
        ..Default::default()
    };
    assert!(matches!(
        HeuristicSolver::solve_portfolio(
            &small_model,
            &two_ep_plan,
            &cfg_zero_threads,
            &CancelToken::new(),
        ),
        Err(SolveError::InvalidConfig(_))
    ));
    assert!(matches!(
        HeuristicSolver::solve_portfolio_with_events(
            &small_model,
            &two_ep_plan,
            &cfg_zero_threads,
            &CancelToken::new(),
            |_| {},
        ),
        Err(SolveError::InvalidConfig(_))
    ));
}

fn build_bicriteria_tradeoff_model(
    n: usize,
) -> (
    IrModel<usize, String, String, usize>,
    EpochPlan,
    crate::ParetoPlan,
) {
    let mut b: IrBuilder<usize, String, String, usize> = IrBuilder::new();
    let vars: Vec<BaseVarId> = (0..n)
        .map(|i| b.declare_base_var(i, VarKind::Bool).unwrap())
        .collect();

    // At least one variable must be 1 so [0, ..., 0] is infeasible.
    let sum_all = b.lin_expr(vars.iter().map(|&v| (NodeId::Base(v), 1)), 0);
    b.add_linear_constraint(LinPred::geq(sum_all, 1), "at_least_one".to_string());

    // Conflicting bi-criteria objective:
    // - Axis 0 (tag 0): increasing cost for setting x[i] = 1
    // - Axis 1 (tag 1): decreasing cost for setting x[i] = 0 (i.e. 1 - x[i])
    // Net scalar weights w0[i] - w1[i] cross 0 in the middle, so the global scalar optimum
    // is an interior trade-off while Axis 0 / Axis 1 champions lie at the two extremes.
    let mut terms0 = Vec::with_capacity(n);
    let mut terms1 = Vec::with_capacity(n);
    let mut const1 = 0i64;
    for (i, &v) in vars.iter().enumerate() {
        let w0 = 10 + 2 * (i as i64);
        let w1 = 25 - 3 * (i as i64).min(7);
        terms0.push((NodeId::Base(v), w0));
        terms1.push((NodeId::Base(v), -w1));
        const1 += w1;
    }
    let expr0 = b.lin_expr(terms0, 0);
    let expr1 = b.lin_expr(terms1, const1);
    b.add_objective_tagged(ObjectiveWeight::ONE, expr0, 0usize);
    b.add_objective_tagged(ObjectiveWeight::ONE, expr1, 1usize);

    let model = b.build().expect("valid bi-criteria model");
    let epochs: Vec<Epoch> = vars
        .chunks(2)
        .enumerate()
        .map(|(ep_idx, chunk)| Epoch {
            label: format!("E{ep_idx}"),
            visual_week: Some(ep_idx),
            vars: chunk.to_vec(),
        })
        .collect();
    let plan = EpochPlan { epochs };
    let pareto_plan = crate::ParetoPlan::from_model(&model, 2, |&tag| Some(tag));
    (model, plan, pareto_plan)
}

#[test]
fn pareto_single_thread_captures_valid_tradeoffs_and_preserves_event_order() {
    let (model, plan, pareto_plan) = build_bicriteria_tradeoff_model(8);
    assert!(pareto_plan.is_meaningful());
    assert_eq!(pareto_plan.active_axes(), &[true, true]);

    let cfg = HeuristicConfig {
        seed: 0x8300_0001,
        max_restarts: Some(12),
        snapshot_interval_ms: 1,
        pareto: crate::ParetoConfig {
            emit_interval_ms: 0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut events = Vec::new();
    let outcome = HeuristicSolver::solve_with_pareto_events(
        &model,
        &plan,
        Some(&pareto_plan),
        &cfg,
        &CancelToken::new(),
        |ev| events.push(ev),
    )
    .expect("single-thread pareto solve must succeed");

    // Preserves `events[events.len() - 2] == Snapshot` and `events.last() == Finished(outcome)`.
    verify_event_stream_invariants(&model, &events, &outcome);

    let best = outcome
        .best_solution
        .as_ref()
        .expect("expected feasible best solution");
    let archive = &outcome.pareto_archive;
    assert!(
        archive.len() >= 2,
        "expected >= 2 Pareto trade-offs, got {}",
        archive.len()
    );
    assert_eq!(archive.active_axes, vec![true, true]);
    assert_eq!(archive.solutions[0].role, crate::ParetoRole::GlobalBest);
    assert_eq!(archive.solutions[0].base_values, best.base_values);
    assert!((archive.solutions[0].objective - best.objective).abs() < 1e-9);

    // Every ParetoSolution must be feasible with exact objective & axis_scores.
    let eval = CompiledEvaluator::from_model(&model);
    let mut scratch = eval.new_scratch();
    let mut expected_axes = vec![0.0; 2];
    for sol in &archive.solutions {
        let exact_obj = eval
            .check_and_eval_objective_with_axes(
                &sol.base_values,
                Some(pareto_plan.axis_map()),
                &mut expected_axes,
                &mut scratch,
            )
            .unwrap()
            .expect("every ParetoSolution must be strictly feasible");
        assert!((exact_obj - sol.objective).abs() < 1e-9);
        assert_eq!(sol.axis_scores.len(), 2);
        assert!((expected_axes[0] - sol.axis_scores[0]).abs() < 1e-9);
        assert!((expected_axes[1] - sol.axis_scores[1]).abs() < 1e-9);
    }

    // No pair in the curated archive may strictly dominate another on active axes.
    for (i, u) in archive.solutions.iter().enumerate() {
        for (j, v) in archive.solutions.iter().enumerate() {
            if i == j {
                continue;
            }
            let weakly_dom = (0..2).all(|a| u.axis_scores[a] <= v.axis_scores[a] + 1e-6);
            let strictly_better = (0..2).any(|a| u.axis_scores[a] < v.axis_scores[a] - 1e-6);
            assert!(
                !(weakly_dom && strictly_better),
                "solution {i} ({:?}) strictly dominates solution {j} ({:?})",
                u.axis_scores,
                v.axis_scores
            );
        }
    }

    // At least one ParetoArchive event was emitted, strictly before final Snapshot & Finished.
    let pareto_indices: Vec<usize> = events
        .iter()
        .enumerate()
        .filter_map(|(idx, ev)| matches!(ev, IrSolverEvent::ParetoArchive(_)).then_some(idx))
        .collect();
    assert!(!pareto_indices.is_empty(), "expected ParetoArchive events");
    let last_pareto_idx = *pareto_indices.last().unwrap();
    assert!(
        last_pareto_idx < events.len() - 2,
        "last ParetoArchive (idx {last_pareto_idx}) must precede final Snapshot (idx {}) and Finished",
        events.len() - 2
    );
    assert_eq!(
        events[last_pareto_idx],
        IrSolverEvent::ParetoArchive(archive.clone())
    );
}

#[test]
fn pareto_inactivity_rules_emit_zero_archives() {
    let (model, plan, pareto_plan) = build_bicriteria_tradeoff_model(6);

    // 1. `stop_on_first_solution == true` disables capture even with a 2-axis plan.
    let cfg_first = HeuristicConfig {
        seed: 0x8300_0002,
        stop_on_first_solution: true,
        ..Default::default()
    };
    let mut events_first = Vec::new();
    let out_first = HeuristicSolver::solve_with_pareto_events(
        &model,
        &plan,
        Some(&pareto_plan),
        &cfg_first,
        &CancelToken::new(),
        |ev| events_first.push(ev),
    )
    .unwrap();
    verify_event_stream_invariants(&model, &events_first, &out_first);
    assert!(out_first.pareto_archive.is_empty());
    assert!(
        !events_first
            .iter()
            .any(|ev| matches!(ev, IrSolverEvent::ParetoArchive(_)))
    );

    // 2. `pareto.enabled == false` disables capture.
    let cfg_disabled = HeuristicConfig {
        seed: 0x8300_0003,
        max_restarts: Some(6),
        pareto: crate::ParetoConfig {
            enabled: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut events_disabled = Vec::new();
    let out_disabled = HeuristicSolver::solve_with_pareto_events(
        &model,
        &plan,
        Some(&pareto_plan),
        &cfg_disabled,
        &CancelToken::new(),
        |ev| events_disabled.push(ev),
    )
    .unwrap();
    verify_event_stream_invariants(&model, &events_disabled, &out_disabled);
    assert!(out_disabled.pareto_archive.is_empty());
    assert!(
        !events_disabled
            .iter()
            .any(|ev| matches!(ev, IrSolverEvent::ParetoArchive(_)))
    );

    // 3. Single active axis (`<= 1`) disables capture.
    let one_axis_plan = crate::ParetoPlan::from_model(&model, 2, |_| Some(0));
    assert!(!one_axis_plan.is_meaningful());
    let cfg_anytime = HeuristicConfig {
        seed: 0x8300_0004,
        max_restarts: Some(6),
        ..Default::default()
    };
    let mut events_one = Vec::new();
    let out_one = HeuristicSolver::solve_with_pareto_events(
        &model,
        &plan,
        Some(&one_axis_plan),
        &cfg_anytime,
        &CancelToken::new(),
        |ev| events_one.push(ev),
    )
    .unwrap();
    verify_event_stream_invariants(&model, &events_one, &out_one);
    assert!(out_one.pareto_archive.is_empty());
    assert!(
        !events_one
            .iter()
            .any(|ev| matches!(ev, IrSolverEvent::ParetoArchive(_)))
    );

    // 4. Legacy `solve_with_events` (`pareto_plan = None`) disables capture.
    let mut events_none = Vec::new();
    let out_none = HeuristicSolver::solve_with_events(
        &model,
        &plan,
        &cfg_anytime,
        &CancelToken::new(),
        |ev| events_none.push(ev),
    )
    .unwrap();
    verify_event_stream_invariants(&model, &events_none, &out_none);
    assert!(out_none.pareto_archive.is_empty());
    assert!(
        !events_none
            .iter()
            .any(|ev| matches!(ev, IrSolverEvent::ParetoArchive(_)))
    );
}
