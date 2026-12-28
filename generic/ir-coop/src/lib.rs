//! Native generic cooperative orchestrator combining `collomatique-ir-solver`
//! (multi-seed heuristic + LNS portfolio threads) with CoinCBC (isolated in a
//! [`collomatique_subprocesses::SolverSubprocess`]) around
//! [`collomatique_ir_solver::CooperativeHub`].
//!
//! Strictly domain-agnostic with zero direct dependency on `collo-cbc`,
//! `collomatique-ilp-modeler`, `collomatique-strategies`, or `colloscopes/*`.

mod cbc_worker;
pub mod config;
pub mod error;

use std::hash::Hash;

use collomatique_ir_solver::{
    CancelToken, CooperativeError, EpochPlan, HeuristicSolver, IrSolverEvent, SolveOutcome,
    run_cooperative_portfolio,
};
use collomatique_model_ir::IrModel;

pub use collomatique_subprocesses::EngineExe;
pub use config::{
    CooperativeConfig, DEFAULT_AUTO_CPU_DIVISOR, DEFAULT_AUTO_MAX_SLOTS,
    DEFAULT_CBC_WARM_START_WAIT_MS, EngineMode, EngineSlotPlan, available_cpus,
    resolve_auto_total_slots, resolve_engine_slots,
};
pub use error::CooperativeSolveError;

/// Solve `model` cooperatively using the engine combination configured in `config`,
/// streaming strictly-decreasing [`IrSolverEvent::Incumbent`] events, throttled
/// [`IrSolverEvent::Snapshot`] updates, and a single terminal [`IrSolverEvent::Finished`]
/// event to `on_event`.
///
/// - [`EngineMode::HeuristicOnly`]: fast path delegating directly to
///   [`HeuristicSolver::solve_portfolio_with_events`] with zero ILP lowering and zero
///   subprocess spawning (and single-threaded direct execution when resolved workers == 1).
/// - [`EngineMode::HybridCooperative`] / [`EngineMode::CbcOnly`]: runs
///   [`run_cooperative_portfolio`] alongside the bidirectional CoinCBC subprocess coordinator,
///   deferring ILP lowering ([`collomatique_model_ir::lower_to_ilp_problem_with_desc`]) into
///   the coordinator thread after the warm-start wait window so heuristic workers start at
///   `t = 0` and fast `FirstSolution` runs pay zero ILP lowering overhead.
pub fn solve_ir_cooperative_with_events<B, E, C, O, F>(
    model: &IrModel<B, E, C, O>,
    plan: &EpochPlan,
    engine: &EngineExe,
    config: &CooperativeConfig,
    cancel: &CancelToken,
    on_event: F,
) -> Result<SolveOutcome, CooperativeSolveError>
where
    B: Hash + Eq + Clone + Sync,
    E: Hash + Eq + Sync,
    C: Clone + Sync,
    O: Clone + Sync,
    F: FnMut(IrSolverEvent) + Send,
{
    config.validate()?;
    let slots = config.resolve_slots();
    let effective_heuristic = config.effective_heuristic_config(slots);

    if !slots.run_cbc {
        return HeuristicSolver::solve_portfolio_with_events(
            model,
            plan,
            &effective_heuristic,
            cancel,
            on_event,
        )
        .map_err(CooperativeSolveError::Solve);
    }

    let res = run_cooperative_portfolio(
        model,
        plan,
        &effective_heuristic,
        slots.heuristic_workers,
        cancel,
        on_event,
        move |hub, evaluator| {
            cbc_worker::run_cbc_coordinator(model, evaluator, engine, config, hub, cancel)
        },
    );

    match res {
        Ok(outcome) => Ok(outcome),
        Err(CooperativeError::Solver(err)) => Err(CooperativeSolveError::Solve(err)),
        Err(CooperativeError::External(err)) => Err(err),
    }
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

        for mode in [EngineMode::CbcOnly, EngineMode::HybridCooperative] {
            let cfg = CooperativeConfig {
                engine_mode: mode,
                ..Default::default()
            };
            let err = solve_ir_cooperative(&model, &plan, &engine, &cfg, &CancelToken::new())
                .expect_err("expected IlpLoweringError before spawning subprocess");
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
            cbc_warm_start_wait_ms: 5_000,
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
