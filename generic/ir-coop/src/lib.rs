//! Native generic cooperative orchestrator combining `collomatique-ir-solver`
//! (multi-seed heuristic + LNS portfolio threads) with an exact ILP backend
//! (CoinCBC isolated in [`collomatique_subprocesses::SolverSubprocess`], or HiGHS
//! in-process via `collo-highs`) around [`collomatique_ir_solver::CooperativeHub`].
//!
//! Strictly domain-agnostic with zero direct dependency on `collo-cbc`,
//! `collomatique-ilp-modeler`, `collomatique-strategies`, or `colloscopes/*`.

mod cbc_worker;
pub mod config;
pub mod error;
mod exact_common;
mod highs_worker;
pub mod telemetry;

use std::hash::Hash;
use std::sync::Mutex;

use collomatique_ir_solver::{
    CancelToken, CooperativeError, EpochPlan, HeuristicSolver, IrSolverEvent, SolveOutcome,
    run_cooperative_portfolio,
};
use collomatique_model_ir::IrModel;

pub use collomatique_subprocesses::EngineExe;
pub use config::{
    CooperativeConfig, DEFAULT_AUTO_CPU_DIVISOR, DEFAULT_AUTO_MAX_SLOTS,
    DEFAULT_EXACT_WARM_START_WAIT_MS, DEFAULT_HEURISTIC_AFFINITY, DEFAULT_HIGHS_AFFINITY,
    EngineMode, EngineSlotPlan, ExactBackend, TaskAffinity, allocate_threads_by_affinity,
    available_cpus, resolve_auto_total_slots, resolve_engine_slots,
    resolve_exact_disable_heuristics,
};
pub use error::CooperativeSolveError;
pub use telemetry::{CooperativeEvent, ExactPhase, ExactTelemetry};

/// Solve `model` cooperatively using the engine combination configured in `config`,
/// streaming unified [`CooperativeEvent`] telemetry (`IrSolverEvent`, `ExactStatus`, and
/// normalized batched `ExactLogLines` when `config.exact_disable_logging == false`) to `on_event`.
///
/// - [`EngineMode::HeuristicOnly`]: zero-`Mutex` fast path delegating directly to
///   [`HeuristicSolver::solve_portfolio_with_events`] with zero ILP lowering, zero
///   exact-solver launch, and zero exact-solver telemetry events.
/// - [`EngineMode::HybridCooperative`] / [`EngineMode::ExactOnly`]: runs
///   [`run_cooperative_portfolio`] alongside the bidirectional exact-solver coordinator
///   selected by `config.exact_backend`, deferring ILP lowering
///   ([`collomatique_model_ir::lower_to_ilp_problem_with_desc`]) into the coordinator thread
///   after the warm-start wait window so heuristic workers start at `t = 0` and fast
///   `FirstSolution` runs pay zero ILP lowering overhead.
/// - `engine: &EngineExe` is ONLY used to spawn the isolated RPC subprocess when
///   `config.exact_backend == ExactBackend::CoinCbc` and `config.engine_mode != EngineMode::HeuristicOnly`.
///   When `config.exact_backend == ExactBackend::Highs` (in-process) or
///   `config.engine_mode == EngineMode::HeuristicOnly`, `engine` is never inspected or spawned.
/// - Ordering invariant: the coordinator joins the scoped thread before `hub.finalize()`,
///   guaranteeing [`CooperativeEvent::Solver`]`(`[`IrSolverEvent::Finished`]`(_))` is always
///   the final event emitted on successful completion.
pub fn solve_ir_cooperative_with_telemetry<B, E, C, O, F>(
    model: &IrModel<B, E, C, O>,
    plan: &EpochPlan,
    engine: &EngineExe,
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
        return HeuristicSolver::solve_portfolio_with_events(
            model,
            plan,
            &effective_heuristic,
            cancel,
            |ev| on_event(CooperativeEvent::Solver(ev)),
        )
        .map_err(CooperativeSolveError::Solve);
    }

    let emit_lock = Mutex::new(on_event);
    let emit_ref = &emit_lock;
    let res = run_cooperative_portfolio(
        model,
        plan,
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
            match config.exact_backend {
                ExactBackend::CoinCbc => cbc_worker::run_cbc_coordinator(
                    model,
                    evaluator,
                    engine,
                    config,
                    hub,
                    cancel,
                    &emit_telemetry,
                ),
                ExactBackend::Highs => highs_worker::run_highs_coordinator(
                    model,
                    evaluator,
                    config,
                    slots.exact_threads,
                    hub,
                    cancel,
                    &emit_telemetry,
                ),
            }
        },
    );

    match res {
        Ok(outcome) => Ok(outcome),
        Err(CooperativeError::Solver(err)) => Err(CooperativeSolveError::Solve(err)),
        Err(CooperativeError::External(err)) => Err(err),
    }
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
    engine: &EngineExe,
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
    solve_ir_cooperative_with_telemetry(model, plan, engine, config, cancel, move |ev| {
        if let CooperativeEvent::Solver(solver_ev) = ev {
            on_event(solver_ev);
        }
    })
}

/// Convenience wrapper around [`solve_ir_cooperative_with_events`] that ignores intermediate events.
pub fn solve_ir_cooperative<B, E, C, O>(
    model: &IrModel<B, E, C, O>,
    plan: &EpochPlan,
    engine: &EngineExe,
    config: &CooperativeConfig,
    cancel: &CancelToken,
) -> Result<SolveOutcome, CooperativeSolveError>
where
    B: Hash + Eq + Clone + Sync,
    E: Hash + Eq + Sync,
    C: Clone + Sync,
    O: Clone + Sync,
{
    solve_ir_cooperative_with_events(model, plan, engine, config, cancel, |_| {})
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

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
    fn heuristic_only_fast_path_never_spawns_subprocess_or_lowers_ilp() {
        let model = build_simple_model();
        let plan = EpochPlan::single(&model);
        let bogus_engine = EngineExe::Explicit(PathBuf::from(
            "/nonexistent/collomatique-engine-must-never-be-spawned",
        ));

        // Single-worker fast path (total_threads = Some(1)).
        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HeuristicOnly,
            total_threads: Some(1),
            ..Default::default()
        };
        cfg.heuristic.time_limit_ms = Some(2_000);

        let mut events = Vec::new();
        let outcome = solve_ir_cooperative_with_events(
            &model,
            &plan,
            &bogus_engine,
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .expect("HeuristicOnly must succeed without touching EngineExe");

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
        let outcome_multi = solve_ir_cooperative(
            &model,
            &plan,
            &bogus_engine,
            &cfg_multi,
            &CancelToken::new(),
        )
        .expect("multi-worker HeuristicOnly must succeed without touching EngineExe");
        assert_eq!(outcome_multi.status, SolveStatus::FirstSolutionFound);
        assert!(outcome_multi.best_solution.is_some());
    }

    #[test]
    fn invalid_config_is_rejected_before_solving() {
        let model = build_simple_model();
        let plan = EpochPlan::single(&model);
        let engine = EngineExe::Explicit(PathBuf::from("/nonexistent/engine"));

        let bad_threads = CooperativeConfig {
            total_threads: Some(0),
            ..Default::default()
        };
        assert!(matches!(
            solve_ir_cooperative(&model, &plan, &engine, &bad_threads, &CancelToken::new()),
            Err(CooperativeSolveError::InvalidConfig(_))
        ));

        let bad_exact_threads = CooperativeConfig {
            exact_threads_override: Some(0),
            ..Default::default()
        };
        assert!(matches!(
            solve_ir_cooperative(
                &model,
                &plan,
                &engine,
                &bad_exact_threads,
                &CancelToken::new()
            ),
            Err(CooperativeSolveError::InvalidConfig(_))
        ));

        let mut bad_heuristic = CooperativeConfig {
            engine_mode: EngineMode::HeuristicOnly,
            ..Default::default()
        };
        bad_heuristic.heuristic.luby_unit = 0;
        assert!(matches!(
            solve_ir_cooperative(&model, &plan, &engine, &bad_heuristic, &CancelToken::new()),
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
        let engine = EngineExe::Explicit(PathBuf::from("/nonexistent/engine"));

        for backend in [ExactBackend::CoinCbc, ExactBackend::Highs] {
            for mode in [EngineMode::ExactOnly, EngineMode::HybridCooperative] {
                let cfg = CooperativeConfig {
                    engine_mode: mode,
                    exact_backend: backend,
                    exact_warm_start_wait_ms: 0,
                    ..Default::default()
                };
                let err = solve_ir_cooperative(&model, &plan, &engine, &cfg, &CancelToken::new())
                    .expect_err("expected IlpLoweringError before launching exact backend");
                assert!(
                    matches!(
                        err,
                        CooperativeSolveError::IlpLowering(
                            IlpLoweringError::IntegerPrecisionOverflow { .. }
                        )
                    ),
                    "unexpected error for ({backend:?}, {mode:?}): {err:?}"
                );
            }

            // Fast `FirstSolution` in `HybridCooperative` skips deferred ILP lowering completely
            // once a heuristic worker solves the model within the warm-start window.
            let mut first_sol_cfg = CooperativeConfig {
                engine_mode: EngineMode::HybridCooperative,
                exact_backend: backend,
                total_threads: Some(2),
                exact_warm_start_wait_ms: 5_000,
                ..Default::default()
            };
            first_sol_cfg.heuristic.stop_on_first_solution = true;
            let outcome =
                solve_ir_cooperative(&model, &plan, &engine, &first_sol_cfg, &CancelToken::new())
                    .expect("fast FirstSolution must finish before deferred ILP lowering runs");
            assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
            assert!(outcome.best_solution.is_some());
        }
    }

    #[test]
    fn telemetry_heuristic_only_emits_no_exact_events_and_lowering_error_emits_failed_status() {
        let model = build_simple_model();
        let plan = EpochPlan::single(&model);
        let bogus_engine = EngineExe::Explicit(PathBuf::from(
            "/nonexistent/collomatique-engine-must-never-be-spawned",
        ));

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
            &bogus_engine,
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
            &bogus_engine,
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
    fn highs_backend_runs_in_process_across_engine_modes_without_touching_engine_exe() {
        let model = build_simple_model();
        let plan = EpochPlan::single(&model);
        let evaluator = CompiledEvaluator::from_model(&model);
        let mut scratch = evaluator.new_scratch();
        let bogus_engine = EngineExe::Explicit(PathBuf::from(
            "/nonexistent/collomatique-engine-must-never-be-spawned",
        ));

        // 1. HeuristicOnly with ExactBackend::Highs succeeds cleanly with zero ExactStatus events.
        let mut cfg_heur = CooperativeConfig {
            engine_mode: EngineMode::HeuristicOnly,
            exact_backend: ExactBackend::Highs,
            total_threads: Some(2),
            ..Default::default()
        };
        cfg_heur.heuristic.stop_on_first_solution = true;
        let mut heur_events = Vec::new();
        let heur_out = solve_ir_cooperative_with_telemetry(
            &model,
            &plan,
            &bogus_engine,
            &cfg_heur,
            &CancelToken::new(),
            |ev| heur_events.push(ev),
        )
        .expect("HeuristicOnly must ignore exact_backend");
        assert_eq!(heur_out.status, SolveStatus::FirstSolutionFound);
        assert!(
            heur_events
                .iter()
                .all(|ev| matches!(ev, CooperativeEvent::Solver(_)))
        );

        // 2. ExactOnly with ExactBackend::Highs runs in-process without touching EngineExe,
        //    proves Optimal, and reports Highs telemetry phases cleanly.
        let mut cfg_exact = CooperativeConfig {
            engine_mode: EngineMode::ExactOnly,
            exact_backend: ExactBackend::Highs,
            total_threads: Some(1),
            exact_disable_logging: true,
            ..Default::default()
        };
        cfg_exact.heuristic.time_limit_ms = Some(10_000);
        let mut exact_events = Vec::new();
        let exact_out = solve_ir_cooperative_with_telemetry(
            &model,
            &plan,
            &bogus_engine,
            &cfg_exact,
            &CancelToken::new(),
            |ev| exact_events.push(ev),
        )
        .expect("ExactOnly Highs must succeed in-process without touching EngineExe");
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
        assert!(
            exact_statuses
                .iter()
                .all(|t| t.backend == ExactBackend::Highs)
        );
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

        // 3. HybridCooperative with ExactBackend::Highs runs heuristic + in-process HiGHS
        //    cooperatively and proves Optimal without touching EngineExe.
        let mut cfg_hybrid = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            exact_backend: ExactBackend::Highs,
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
            &bogus_engine,
            &cfg_hybrid,
            &CancelToken::new(),
            |ev| hybrid_events.push(ev),
        )
        .expect("HybridCooperative Highs must succeed in-process without touching EngineExe");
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
        assert!(
            hybrid_statuses
                .iter()
                .all(|t| t.backend == ExactBackend::Highs)
        );
        assert_eq!(
            hybrid_statuses.last().map(|t| t.phase),
            Some(ExactPhase::Done)
        );
    }
}
