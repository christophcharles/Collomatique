//! Native generic cooperative orchestrator combining `collomatique-ir-solver`
//! (multi-seed heuristic + LNS portfolio threads) with in-process HiGHS
//! (via `collo-highs`) around [`collomatique_ir_solver::CooperativeHub`].
//!
//! Strictly domain-agnostic with zero dependency on subprocesses,
//! `collomatique-ilp-modeler`, or `colloscopes/*`.

pub mod config;
pub mod error;
mod exact_common;
mod highs_worker;
pub mod telemetry;

use std::hash::Hash;
use std::sync::Mutex;

use collomatique_ir_solver::{
    CancelToken, CooperativeError, EpochPlan, HeuristicSolver, IrSolverEvent, ParetoPlan,
    SolveOutcome, run_cooperative_portfolio_with_pareto,
};
use collomatique_model_ir::IrModel;

pub use config::{
    CooperativeConfig, DEFAULT_AUTO_CPU_DIVISOR, DEFAULT_AUTO_MAX_SLOTS,
    DEFAULT_EXACT_WARM_START_WAIT_MS, DEFAULT_HEURISTIC_AFFINITY, DEFAULT_HIGHS_AFFINITY,
    EngineMode, EngineSlotPlan, TaskAffinity, allocate_threads_by_affinity, available_cpus,
    resolve_auto_total_slots, resolve_engine_slots, resolve_exact_disable_heuristics,
};
pub use error::CooperativeSolveError;
pub use telemetry::{CooperativeEvent, ExactPhase, ExactTelemetry};

/// Solve `model` cooperatively using the engine combination configured in `config`, with optional
/// passive multi-criteria [`ParetoPlan`] capture, streaming unified [`CooperativeEvent`] telemetry
/// (`IrSolverEvent`, `ExactStatus`, and normalized batched `ExactLogLines` when
/// `config.exact_disable_logging == false`) to `on_event`.
///
/// - [`EngineMode::HeuristicOnly`]: zero-`Mutex` fast path delegating directly to
///   [`HeuristicSolver::solve_portfolio_with_pareto_events`] with zero ILP lowering, zero
///   exact-solver launch, and zero exact-solver telemetry events.
/// - [`EngineMode::HybridCooperative`] / [`EngineMode::ExactOnly`]: runs
///   [`run_cooperative_portfolio_with_pareto`] alongside the in-process bidirectional HiGHS
///   coordinator, deferring ILP lowering ([`collomatique_model_ir::lower_to_ilp_problem_with_desc`])
///   into the coordinator thread after the warm-start wait window so heuristic workers start at
///   `t = 0` and fast `FirstSolution` runs pay zero ILP lowering overhead.
/// - Ordering invariant: the coordinator joins the scoped thread before `hub.finalize()`,
///   guaranteeing [`CooperativeEvent::Solver`]`(`[`IrSolverEvent::Finished`]`(_))` is always
///   the final event emitted on successful completion.
pub fn solve_ir_cooperative_with_pareto_telemetry<B, E, C, O, F>(
    model: &IrModel<B, E, C, O>,
    plan: &EpochPlan,
    pareto_plan: Option<&ParetoPlan>,
    config: &CooperativeConfig,
    cancel: &CancelToken,
    mut on_event: F,
) -> Result<SolveOutcome, CooperativeSolveError>
where
    B: Hash + Eq + Clone + Sync,
    E: Hash + Eq + Sync,
    C: Clone + Sync,
    O: Clone + Sync,
    F: FnMut(CooperativeEvent) + Send,
{
    config.validate()?;
    let slots = config.resolve_slots();
    let effective_heuristic = config.effective_heuristic_config(slots);

    if !slots.run_exact {
        return HeuristicSolver::solve_portfolio_with_pareto_events(
            model,
            plan,
            pareto_plan,
            &effective_heuristic,
            cancel,
            |ev| on_event(CooperativeEvent::Solver(ev)),
        )
        .map_err(CooperativeSolveError::Solve);
    }

    let emit_lock = Mutex::new(on_event);
    let emit_ref = &emit_lock;
    let res = run_cooperative_portfolio_with_pareto(
        model,
        plan,
        pareto_plan,
        &effective_heuristic,
        slots.heuristic_workers,
        cancel,
        |ev| {
            if let Ok(mut cb) = emit_ref.lock() {
                cb(CooperativeEvent::Solver(ev));
            }
        },
        move |hub, evaluator| {
            let emit_telemetry = |ev: CooperativeEvent| {
                if let Ok(mut cb) = emit_ref.lock() {
                    cb(ev);
                }
            };
            highs_worker::run_highs_coordinator(
                model,
                evaluator,
                config,
                slots.exact_threads,
                hub,
                cancel,
                &emit_telemetry,
            )
        },
    );

    match res {
        Ok(outcome) => Ok(outcome),
        Err(CooperativeError::Solver(err)) => Err(CooperativeSolveError::Solve(err)),
        Err(CooperativeError::External(err)) => Err(err),
    }
}

/// Solve `model` cooperatively using the engine combination configured in `config`,
/// streaming unified [`CooperativeEvent`] telemetry (`IrSolverEvent`, `ExactStatus`, and
/// normalized batched `ExactLogLines` when `config.exact_disable_logging == false`) to `on_event`.
///
/// Convenience delegation over [`solve_ir_cooperative_with_pareto_telemetry`] with
/// `pareto_plan = None`.
pub fn solve_ir_cooperative_with_telemetry<B, E, C, O, F>(
    model: &IrModel<B, E, C, O>,
    plan: &EpochPlan,
    config: &CooperativeConfig,
    cancel: &CancelToken,
    on_event: F,
) -> Result<SolveOutcome, CooperativeSolveError>
where
    B: Hash + Eq + Clone + Sync,
    E: Hash + Eq + Sync,
    C: Clone + Sync,
    O: Clone + Sync,
    F: FnMut(CooperativeEvent) + Send,
{
    solve_ir_cooperative_with_pareto_telemetry(model, plan, None, config, cancel, on_event)
}

/// Solve `model` cooperatively using the engine combination configured in `config`,
/// streaming strictly-decreasing [`IrSolverEvent::Incumbent`] events, throttled
/// [`IrSolverEvent::Snapshot`] updates, and a single terminal [`IrSolverEvent::Finished`]
/// event to `on_event`.
///
/// Convenience delegation over [`solve_ir_cooperative_with_telemetry`] filtering for
/// [`CooperativeEvent::Solver`].
pub fn solve_ir_cooperative_with_events<B, E, C, O, F>(
    model: &IrModel<B, E, C, O>,
    plan: &EpochPlan,
    config: &CooperativeConfig,
    cancel: &CancelToken,
    mut on_event: F,
) -> Result<SolveOutcome, CooperativeSolveError>
where
    B: Hash + Eq + Clone + Sync,
    E: Hash + Eq + Sync,
    C: Clone + Sync,
    O: Clone + Sync,
    F: FnMut(IrSolverEvent) + Send,
{
    solve_ir_cooperative_with_telemetry(model, plan, config, cancel, move |ev| {
        if let CooperativeEvent::Solver(solver_ev) = ev {
            on_event(solver_ev);
        }
    })
}

/// Convenience wrapper around [`solve_ir_cooperative_with_events`] that ignores intermediate events.
pub fn solve_ir_cooperative<B, E, C, O>(
    model: &IrModel<B, E, C, O>,
    plan: &EpochPlan,
    config: &CooperativeConfig,
    cancel: &CancelToken,
) -> Result<SolveOutcome, CooperativeSolveError>
where
    B: Hash + Eq + Clone + Sync,
    E: Hash + Eq + Sync,
    C: Clone + Sync,
    O: Clone + Sync,
{
    solve_ir_cooperative_with_events(model, plan, config, cancel, |_| {})
}

#[cfg(test)]
mod tests {
    use collomatique_ir_solver::{SolveError, SolveStatus};
    use collomatique_model_ir::{
        CompiledEvaluator, IlpLoweringError, IrBuilder, LinPred, ObjectiveWeight, VarKind,
    };

    use super::*;

    fn build_simple_model() -> IrModel<String, String, String, ()> {
        let mut b = IrBuilder::<String, String, String, ()>::new();
        let x0 = b.declare_base_var("x0".into(), VarKind::Bool).unwrap();
        let x1 = b.declare_base_var("x1".into(), VarKind::Bool).unwrap();
        let x2 = b.declare_base_var("x2".into(), VarKind::Bool).unwrap();
        let sum = b.lin_expr([(x0.into(), 1), (x1.into(), 1), (x2.into(), 1)], 0);
        b.add_linear_constraint(LinPred::geq(sum, 2), "at_least_two".into());
        let obj = b.lin_expr([(x0.into(), 5), (x1.into(), 2), (x2.into(), 1)], 0);
        b.add_objective(ObjectiveWeight::ONE, obj);
        b.build().expect("valid model")
    }

    #[test]
    fn heuristic_only_fast_path_never_lowers_ilp() {
        let model = build_simple_model();
        let plan = EpochPlan::single(&model);

        // Single-worker fast path (total_threads = Some(1)).
        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HeuristicOnly,
            total_threads: Some(1),
            ..Default::default()
        };
        cfg.heuristic.time_limit_ms = Some(2_000);

        let mut events = Vec::new();
        let outcome =
            solve_ir_cooperative_with_events(&model, &plan, &cfg, &CancelToken::new(), |ev| {
                events.push(ev)
            })
            .expect("HeuristicOnly must succeed");

        assert!(matches!(
            outcome.status,
            SolveStatus::Exhausted | SolveStatus::Stopped
        ));
        let best = outcome.best_solution.expect("expected feasible solution");
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut scratch = evaluator.new_scratch();
        assert_eq!(
            evaluator.is_feasible(&best.base_values, &mut scratch),
            Ok(true)
        );
        assert!((best.objective - 3.0).abs() < 1e-9);
        assert_eq!(outcome.stats.exact_nodes, 0);
        assert_eq!(outcome.stats.best_bound, None);
        assert!(matches!(events.last(), Some(IrSolverEvent::Finished(_))));

        // Multi-worker HeuristicOnly fast path (total_threads = Some(2)).
        let mut cfg_multi = CooperativeConfig {
            engine_mode: EngineMode::HeuristicOnly,
            total_threads: Some(2),
            ..Default::default()
        };
        cfg_multi.heuristic.stop_on_first_solution = true;
        let outcome_multi = solve_ir_cooperative(&model, &plan, &cfg_multi, &CancelToken::new())
            .expect("multi-worker HeuristicOnly must succeed");
        assert_eq!(outcome_multi.status, SolveStatus::FirstSolutionFound);
        assert!(outcome_multi.best_solution.is_some());
    }

    #[test]
    fn invalid_config_is_rejected_before_solving() {
        let model = build_simple_model();
        let plan = EpochPlan::single(&model);

        let bad_threads = CooperativeConfig {
            total_threads: Some(0),
            ..Default::default()
        };
        assert!(matches!(
            solve_ir_cooperative(&model, &plan, &bad_threads, &CancelToken::new()),
            Err(CooperativeSolveError::InvalidConfig(_))
        ));

        let bad_exact_threads = CooperativeConfig {
            exact_threads_override: Some(0),
            ..Default::default()
        };
        assert!(matches!(
            solve_ir_cooperative(&model, &plan, &bad_exact_threads, &CancelToken::new()),
            Err(CooperativeSolveError::InvalidConfig(_))
        ));

        let mut bad_heuristic = CooperativeConfig {
            engine_mode: EngineMode::HeuristicOnly,
            ..Default::default()
        };
        bad_heuristic.heuristic.luby_unit = 0;
        assert!(matches!(
            solve_ir_cooperative(&model, &plan, &bad_heuristic, &CancelToken::new()),
            Err(CooperativeSolveError::Solve(SolveError::InvalidConfig(_)))
        ));
    }

    #[test]
    fn ilp_lowering_error_propagates_cleanly() {
        // Variable upper bound 2^54 exceeds exact f64 integer precision (±2^53).
        let mut b = IrBuilder::<String, String, String, ()>::new();
        let _huge = b
            .declare_base_var(
                "huge".into(),
                VarKind::Int {
                    min: 0,
                    max: 1i64 << 54,
                },
            )
            .unwrap();
        let model = b.build().expect("IR model itself is valid");
        let plan = EpochPlan::single(&model);

        for mode in [EngineMode::ExactOnly, EngineMode::HybridCooperative] {
            let cfg = CooperativeConfig {
                engine_mode: mode,
                exact_warm_start_wait_ms: 0,
                ..Default::default()
            };
            let err = solve_ir_cooperative(&model, &plan, &cfg, &CancelToken::new())
                .expect_err("expected IlpLoweringError before launching HiGHS");
            assert!(
                matches!(
                    err,
                    CooperativeSolveError::IlpLowering(
                        IlpLoweringError::IntegerPrecisionOverflow { .. }
                    )
                ),
                "unexpected error for {mode:?}: {err:?}"
            );
        }

        // Fast `FirstSolution` in `HybridCooperative` skips deferred ILP lowering completely
        // once a heuristic worker solves the model within the warm-start window.
        let mut first_sol_cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(2),
            exact_warm_start_wait_ms: 5_000,
            ..Default::default()
        };
        first_sol_cfg.heuristic.stop_on_first_solution = true;
        let outcome = solve_ir_cooperative(&model, &plan, &first_sol_cfg, &CancelToken::new())
            .expect("fast FirstSolution must finish before deferred ILP lowering runs");
        assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
        assert!(outcome.best_solution.is_some());
    }

    #[test]
    fn telemetry_heuristic_only_emits_no_exact_events_and_lowering_error_emits_failed_status() {
        let model = build_simple_model();
        let plan = EpochPlan::single(&model);

        // 1. HeuristicOnly emits only Solver events (zero ExactStatus, zero ExactLogLines).
        let mut cfg_heur = CooperativeConfig {
            engine_mode: EngineMode::HeuristicOnly,
            total_threads: Some(2),
            exact_disable_logging: false,
            ..Default::default()
        };
        cfg_heur.heuristic.stop_on_first_solution = true;

        let mut heur_events = Vec::new();
        let outcome = solve_ir_cooperative_with_telemetry(
            &model,
            &plan,
            &cfg_heur,
            &CancelToken::new(),
            |ev| heur_events.push(ev),
        )
        .expect("HeuristicOnly telemetry solve succeeds");
        assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
        assert!(
            heur_events
                .iter()
                .all(|ev| matches!(ev, CooperativeEvent::Solver(_))),
            "HeuristicOnly must not emit any ExactStatus or ExactLogLines events"
        );
        assert!(matches!(
            heur_events.last(),
            Some(CooperativeEvent::Solver(IrSolverEvent::Finished(_)))
        ));

        // 2. ILP lowering error in ExactOnly emits LoweringIlp -> Failed ExactStatus before returning Err.
        let mut b = IrBuilder::<String, String, String, ()>::new();
        let _huge = b
            .declare_base_var(
                "huge".into(),
                VarKind::Int {
                    min: 0,
                    max: 1i64 << 54,
                },
            )
            .unwrap();
        let huge_model = b.build().expect("IR model valid");
        let huge_plan = EpochPlan::single(&huge_model);

        let cfg_exact = CooperativeConfig {
            engine_mode: EngineMode::ExactOnly,
            ..Default::default()
        };
        let mut exact_events = Vec::new();
        let err = solve_ir_cooperative_with_telemetry(
            &huge_model,
            &huge_plan,
            &cfg_exact,
            &CancelToken::new(),
            |ev| exact_events.push(ev),
        )
        .expect_err("expected IlpLoweringError");
        assert!(matches!(
            err,
            CooperativeSolveError::IlpLowering(IlpLoweringError::IntegerPrecisionOverflow { .. })
        ));
        let phases: Vec<ExactPhase> = exact_events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::ExactStatus(t) => Some(t.phase),
                _ => None,
            })
            .collect();
        assert_eq!(phases, vec![ExactPhase::LoweringIlp, ExactPhase::Failed]);
        let failed_detail = exact_events.iter().rev().find_map(|ev| match ev {
            CooperativeEvent::ExactStatus(t) if t.phase == ExactPhase::Failed => {
                t.status_detail.clone()
            }
            _ => None,
        });
        assert!(
            failed_detail.is_some(),
            "Failed ExactStatus must include a diagnostic status_detail"
        );
    }

    #[test]
    fn highs_runs_in_process_across_engine_modes() {
        let model = build_simple_model();
        let plan = EpochPlan::single(&model);
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut scratch = evaluator.new_scratch();

        // 1. HeuristicOnly succeeds cleanly with zero ExactStatus events.
        let mut cfg_heur = CooperativeConfig {
            engine_mode: EngineMode::HeuristicOnly,
            total_threads: Some(2),
            ..Default::default()
        };
        cfg_heur.heuristic.stop_on_first_solution = true;
        let mut heur_events = Vec::new();
        let heur_out = solve_ir_cooperative_with_telemetry(
            &model,
            &plan,
            &cfg_heur,
            &CancelToken::new(),
            |ev| heur_events.push(ev),
        )
        .expect("HeuristicOnly must succeed");
        assert_eq!(heur_out.status, SolveStatus::FirstSolutionFound);
        assert!(
            heur_events
                .iter()
                .all(|ev| matches!(ev, CooperativeEvent::Solver(_)))
        );

        // 2. ExactOnly runs in-process HiGHS, proves Optimal, and reports telemetry phases cleanly.
        let mut cfg_exact = CooperativeConfig {
            engine_mode: EngineMode::ExactOnly,
            total_threads: Some(1),
            exact_disable_logging: true,
            ..Default::default()
        };
        cfg_exact.heuristic.time_limit_ms = Some(10_000);
        let mut exact_events = Vec::new();
        let exact_out = solve_ir_cooperative_with_telemetry(
            &model,
            &plan,
            &cfg_exact,
            &CancelToken::new(),
            |ev| exact_events.push(ev),
        )
        .expect("ExactOnly HiGHS must succeed in-process");
        assert_eq!(exact_out.status, SolveStatus::Optimal);
        let exact_best = exact_out
            .best_solution
            .as_ref()
            .expect("ExactOnly Optimal must return best_solution");
        assert_eq!(
            evaluator.is_feasible(&exact_best.base_values, &mut scratch),
            Ok(true)
        );
        assert!((exact_best.objective - 3.0).abs() < 1e-9);
        assert!(matches!(
            exact_events.last(),
            Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out)))
                if out.status == SolveStatus::Optimal
        ));
        let exact_statuses: Vec<&ExactTelemetry> = exact_events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::ExactStatus(t) => Some(t),
                _ => None,
            })
            .collect();
        assert!(!exact_statuses.is_empty());
        let mut exact_phases = Vec::new();
        for t in &exact_statuses {
            if exact_phases.last().copied() != Some(t.phase) {
                exact_phases.push(t.phase);
            }
        }
        assert_eq!(
            exact_phases,
            vec![
                ExactPhase::LoweringIlp,
                ExactPhase::Starting,
                ExactPhase::Running,
                ExactPhase::Done,
            ]
        );

        // 3. HybridCooperative runs heuristic + in-process HiGHS cooperatively and proves Optimal.
        let mut cfg_hybrid = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(2),
            exact_warm_start_wait_ms: 100,
            exact_disable_logging: true,
            ..Default::default()
        };
        cfg_hybrid.heuristic.time_limit_ms = Some(10_000);
        let mut hybrid_events = Vec::new();
        let hybrid_out = solve_ir_cooperative_with_telemetry(
            &model,
            &plan,
            &cfg_hybrid,
            &CancelToken::new(),
            |ev| hybrid_events.push(ev),
        )
        .expect("HybridCooperative HiGHS must succeed in-process");
        assert_eq!(hybrid_out.status, SolveStatus::Optimal);
        let hybrid_best = hybrid_out
            .best_solution
            .as_ref()
            .expect("HybridCooperative Optimal must return best_solution");
        assert_eq!(
            evaluator.is_feasible(&hybrid_best.base_values, &mut scratch),
            Ok(true)
        );
        assert!((hybrid_best.objective - 3.0).abs() < 1e-9);
        assert!(matches!(
            hybrid_events.last(),
            Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out)))
                if out.status == SolveStatus::Optimal
        ));
        let hybrid_statuses: Vec<&ExactTelemetry> = hybrid_events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::ExactStatus(t) => Some(t),
                _ => None,
            })
            .collect();
        assert!(!hybrid_statuses.is_empty());
        assert_eq!(
            hybrid_statuses.last().map(|t| t.phase),
            Some(ExactPhase::Done)
        );
    }

    fn build_bicriteria_coop_model() -> (
        IrModel<String, String, String, usize>,
        EpochPlan,
        ParetoPlan,
    ) {
        let mut b = IrBuilder::<String, String, String, usize>::new();
        let vars: Vec<_> = (0..8)
            .map(|i| b.declare_base_var(format!("x{i}"), VarKind::Bool).unwrap())
            .collect();
        let sum = b.lin_expr(vars.iter().map(|&v| (v.into(), 1)), 0);
        b.add_linear_constraint(LinPred::geq(sum, 1), "at_least_one".into());

        let mut terms0 = Vec::with_capacity(vars.len());
        let mut terms1 = Vec::with_capacity(vars.len());
        let mut const1 = 0i64;
        for (i, &v) in vars.iter().enumerate() {
            let w0 = 10 + 2 * (i as i64);
            let w1 = 25 - 3 * (i as i64);
            terms0.push((v.into(), w0));
            terms1.push((v.into(), -w1));
            const1 += w1;
        }
        let expr0 = b.lin_expr(terms0, 0);
        let expr1 = b.lin_expr(terms1, const1);
        b.add_objective_tagged(ObjectiveWeight::ONE, expr0, 0usize);
        b.add_objective_tagged(ObjectiveWeight::ONE, expr1, 1usize);

        let model = b.build().expect("valid bi-criteria model");
        let plan = EpochPlan::single(&model);
        let pareto_plan = ParetoPlan::from_model(&model, 2, |&tag| Some(tag));
        (model, plan, pareto_plan)
    }

    #[test]
    fn cooperative_pareto_works_across_heuristic_only_hybrid_and_exact_only() {
        use collomatique_ir_solver::{IncumbentSource, ParetoConfig, ParetoRole};

        let (model, plan, pareto_plan) = build_bicriteria_coop_model();
        let eval = CompiledEvaluator::from_model(&model);
        let mut scratch = eval.new_scratch();
        let mut expected_axes = vec![0.0; 2];

        let verify_archive = |outcome: &SolveOutcome,
                              scratch: &mut _,
                              expected_axes: &mut Vec<f64>| {
            let best = outcome
                .best_solution
                .as_ref()
                .expect("expected feasible best_solution");
            assert!(
                !outcome.pareto_archive.is_empty(),
                "expected non-empty pareto_archive"
            );
            assert_eq!(
                outcome.pareto_archive.solutions[0].role,
                ParetoRole::GlobalBest
            );
            assert_eq!(
                outcome.pareto_archive.solutions[0].base_values,
                best.base_values
            );
            assert!((outcome.pareto_archive.solutions[0].objective - best.objective).abs() < 1e-9);
            for sol in &outcome.pareto_archive.solutions {
                let exact_obj = eval
                    .check_and_eval_objective_with_axes(
                        &sol.base_values,
                        Some(pareto_plan.axis_map()),
                        expected_axes,
                        scratch,
                    )
                    .unwrap()
                    .expect("every ParetoSolution must be feasible");
                assert!((exact_obj - sol.objective).abs() < 1e-9);
                assert!((expected_axes[0] - sol.axis_scores[0]).abs() < 1e-9);
                assert!((expected_axes[1] - sol.axis_scores[1]).abs() < 1e-9);
            }
        };

        // 1. HeuristicOnly (multi-worker fast path).
        let mut cfg_heur = CooperativeConfig {
            engine_mode: EngineMode::HeuristicOnly,
            total_threads: Some(2),
            ..Default::default()
        };
        cfg_heur.heuristic.seed = 0x8302_0001;
        cfg_heur.heuristic.max_restarts = Some(10);
        cfg_heur.heuristic.pareto = ParetoConfig {
            emit_interval_ms: 0,
            ..Default::default()
        };
        let mut heur_events = Vec::new();
        let heur_out = solve_ir_cooperative_with_pareto_telemetry(
            &model,
            &plan,
            Some(&pareto_plan),
            &cfg_heur,
            &CancelToken::new(),
            |ev| heur_events.push(ev),
        )
        .expect("HeuristicOnly pareto must succeed");
        verify_archive(&heur_out, &mut scratch, &mut expected_axes);
        assert!(
            heur_out.pareto_archive.len() >= 2,
            "HeuristicOnly should capture >= 2 trade-offs, got {}",
            heur_out.pareto_archive.len()
        );
        assert!(matches!(
            heur_events.last(),
            Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out))) if out == &heur_out
        ));

        // 2. HybridCooperative (heuristic + HiGHS).
        let mut cfg_hybrid = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(2),
            exact_warm_start_wait_ms: 20,
            exact_disable_logging: true,
            ..Default::default()
        };
        cfg_hybrid.heuristic.seed = 0x8302_0002;
        cfg_hybrid.heuristic.time_limit_ms = Some(10_000);
        let mut hybrid_events = Vec::new();
        let hybrid_out = solve_ir_cooperative_with_pareto_telemetry(
            &model,
            &plan,
            Some(&pareto_plan),
            &cfg_hybrid,
            &CancelToken::new(),
            |ev| hybrid_events.push(ev),
        )
        .expect("HybridCooperative pareto must succeed");
        assert_eq!(hybrid_out.status, SolveStatus::Optimal);
        verify_archive(&hybrid_out, &mut scratch, &mut expected_axes);
        assert!((hybrid_out.best_solution.as_ref().unwrap().objective - 86.0).abs() < 1e-9);
        assert!(matches!(
            hybrid_events.last(),
            Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out))) if out == &hybrid_out
        ));

        // 3. ExactOnly (HiGHS only).
        let mut cfg_exact = CooperativeConfig {
            engine_mode: EngineMode::ExactOnly,
            total_threads: Some(1),
            exact_disable_logging: true,
            ..Default::default()
        };
        cfg_exact.heuristic.time_limit_ms = Some(10_000);
        let mut exact_events = Vec::new();
        let exact_out = solve_ir_cooperative_with_pareto_telemetry(
            &model,
            &plan,
            Some(&pareto_plan),
            &cfg_exact,
            &CancelToken::new(),
            |ev| exact_events.push(ev),
        )
        .expect("ExactOnly pareto must succeed");
        assert_eq!(exact_out.status, SolveStatus::Optimal);
        verify_archive(&exact_out, &mut scratch, &mut expected_axes);
        assert!((exact_out.best_solution.as_ref().unwrap().objective - 86.0).abs() < 1e-9);
        assert_eq!(
            exact_out.pareto_archive.solutions[0].source,
            IncumbentSource::ExternalExact
        );
        assert!(matches!(
            exact_events.last(),
            Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out))) if out == &exact_out
        ));

        // 4. Legacy `solve_ir_cooperative_with_telemetry` (no plan) has zero Pareto overhead.
        let mut legacy_events = Vec::new();
        let legacy_out = solve_ir_cooperative_with_telemetry(
            &model,
            &plan,
            &cfg_exact,
            &CancelToken::new(),
            |ev| legacy_events.push(ev),
        )
        .expect("legacy telemetry solve must succeed");
        assert!(legacy_out.pareto_archive.is_empty());
        assert!(!legacy_events.iter().any(|ev| matches!(
            ev,
            CooperativeEvent::Solver(IrSolverEvent::ParetoArchive(_))
        )));
    }
}
