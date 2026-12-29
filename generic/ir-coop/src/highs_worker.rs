//! In-process bidirectional HiGHS coordinator for [`collomatique_ir_solver::CooperativeHub`].
//!
//! Delegates backend-agnostic Phase A (warm-start grace window), Phase B (deferred ILP lowering,
//! residual budget, MIP start), progress validation, live-injection selection, and Phase D
//! (final validation & exact proof reporting) to [`crate::exact_common`], focusing exclusively
//! on Phase C: converting [`ProblemDesc`] directly to CSR in $O(\text{cols} + \text{rows} + \text{nnz})$
//! time, driving [`collo_highs::HighsModel::solve_with_control`] directly in the coordinator
//! thread, and streaming bounded console logs outside the queue lock.

use std::hash::Hash;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use collo_highs::{
    ControlResponse, CsrMip, HighsModel, HighsOptions, HighsProgress, HighsSolution, HighsStatus,
    LIVE_INJECTION_SUPPORTED, ObjSense, ProgressKind, RowBound, StopReason as HighsStopReason,
    VarType,
};
use collomatique_ilp::linexpr::EqSymbol;
use collomatique_ilp::solvers::StopReason as IlpStopReason;
use collomatique_ilp::{ObjectiveSense, ProblemDesc};
use collomatique_ir_solver::{CancelToken, CooperativeHub};
use collomatique_model_ir::{CompiledEvaluator, IrModel};

use crate::config::{CooperativeConfig, ExactBackend};
use crate::error::CooperativeSolveError;
use crate::exact_common::{
    BoundedLogQueue, ExactOutcomeStatus, ExactProgressUpdate, ExactResult, LOG_BATCH_LIMIT,
    PhaseOutcome, PreparedExactProblem, ResidualBudget, STATUS_EMIT_INTERVAL_MS,
    apply_exact_progress, drain_one_log_batch, drain_remaining_logs_bounded, emit_status,
    finalize_exact_result, handle_exact_failure, normalize_exact_log_line, prepare_exact_problem,
    run_warm_start_wait, select_hub_incumbent_for_injection,
};
use crate::telemetry::{CooperativeEvent, ExactPhase, ExactTelemetry};

/// Maximum wall-clock interval before flushing buffered HiGHS log lines during quiet phases.
const LOG_FLUSH_INTERVAL: Duration = Duration::from_millis(50);

/// Owned compressed-sparse-row (CSR) MIP representation converted from [`ProblemDesc`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OwnedCsrMip {
    pub(crate) sense: ObjSense,
    pub(crate) obj_constant: f64,
    pub(crate) col_cost: Vec<f64>,
    pub(crate) col_lower: Vec<f64>,
    pub(crate) col_upper: Vec<f64>,
    pub(crate) var_types: Vec<VarType>,
    pub(crate) row_bounds: Vec<RowBound>,
    pub(crate) row_starts: Vec<usize>,
    pub(crate) col_indices: Vec<usize>,
    pub(crate) values: Vec<f64>,
}

impl OwnedCsrMip {
    /// Borrow all CSR buffers as a [`CsrMip`] ready for [`HighsModel::from_csr`].
    pub(crate) fn as_csr_mip(&self) -> CsrMip<'_> {
        CsrMip {
            sense: self.sense,
            obj_constant: self.obj_constant,
            col_cost: &self.col_cost,
            col_lower: &self.col_lower,
            col_upper: &self.col_upper,
            var_types: &self.var_types,
            row_bounds: &self.row_bounds,
            row_starts: &self.row_starts,
            col_indices: &self.col_indices,
            values: &self.values,
        }
    }
}

/// Convert a [`ProblemDesc`] directly into an [`OwnedCsrMip`] in strict
/// $O(\text{num\_cols} + \text{num\_rows} + \text{nnz})$ time with zero `HashMap`
/// allocations and zero sorting.
///
/// - Duplicate column entries within the same constraint row are summed in $O(1)$
///   using flat column-indexed scratch buffers, and explicit or cancelling `0.0`
///   entries are compacted out in-place.
/// - Duplicate objective entries are summed into `col_cost`.
/// - `ConstraintDesc` semantics (`sum(a_j x_j) + constant {==, <=} 0`) are mapped
///   to `sum(a_j x_j) {==, <=} -constant` (preserving `+0.0` when `constant == 0.0`).
/// - Handles 0-column, 0-row, and empty-row models cleanly.
pub(crate) fn problem_desc_to_csr_mip(desc: &ProblemDesc) -> Result<OwnedCsrMip, String> {
    let num_cols = desc.variables.len();
    let num_rows = desc.constraints.len();

    let mut col_lower = Vec::with_capacity(num_cols);
    let mut col_upper = Vec::with_capacity(num_cols);
    let mut var_types = Vec::with_capacity(num_cols);

    for (j, var) in desc.variables.iter().enumerate() {
        let lb = var.get_min().unwrap_or(f64::NEG_INFINITY);
        let ub = var.get_max().unwrap_or(f64::INFINITY);
        if lb.is_nan() || ub.is_nan() {
            return Err(format!("variable {j} has NaN bound"));
        }
        if lb == f64::INFINITY || ub == f64::NEG_INFINITY || lb > ub {
            return Err(format!("variable {j} has invalid bounds [{lb}, {ub}]"));
        }
        col_lower.push(lb);
        col_upper.push(ub);
        var_types.push(if var.is_integer() {
            VarType::Integer
        } else {
            VarType::Continuous
        });
    }

    let sense = match desc.objective.sense {
        ObjectiveSense::Minimize => ObjSense::Minimize,
        ObjectiveSense::Maximize => ObjSense::Maximize,
    };
    let obj_constant = desc.objective.constant;
    if !obj_constant.is_finite() {
        return Err(format!(
            "objective constant must be finite, got {obj_constant}"
        ));
    }

    let mut col_cost = vec![0.0_f64; num_cols];
    for &(col, coeff) in &desc.objective.coeffs {
        if col >= num_cols {
            return Err(format!(
                "objective references out-of-bounds column {col} (num_cols = {num_cols})"
            ));
        }
        if !coeff.is_finite() {
            return Err(format!(
                "objective has non-finite coefficient at column {col}"
            ));
        }
        col_cost[col] += coeff;
        if !col_cost[col].is_finite() {
            return Err(format!(
                "objective coefficient overflowed while accumulating column {col}"
            ));
        }
    }

    let mut row_bounds = Vec::with_capacity(num_rows);
    let mut row_starts = Vec::with_capacity(num_rows + 1);
    row_starts.push(0);

    let approx_nnz: usize = desc.constraints.iter().map(|c| c.coeffs.len()).sum();
    let mut col_indices: Vec<usize> = Vec::with_capacity(approx_nnz);
    let mut values: Vec<f64> = Vec::with_capacity(approx_nnz);

    // O(1) per-row duplicate-column deduplication scratch arrays (valid for all `row < usize::MAX`).
    let mut last_seen_row = vec![usize::MAX; num_cols];
    let mut col_entry_idx = vec![0usize; num_cols];

    for (row, c) in desc.constraints.iter().enumerate() {
        if !c.constant.is_finite() {
            return Err(format!(
                "constraint {row} has non-finite constant {}",
                c.constant
            ));
        }
        let rhs = if c.constant == 0.0 { 0.0 } else { -c.constant };
        let bound = match c.eq_symbol {
            EqSymbol::Equals => RowBound::Eq(rhs),
            EqSymbol::LessThan => RowBound::Leq(rhs),
        };

        let row_start = col_indices.len();
        for &(col, coeff) in &c.coeffs {
            if col >= num_cols {
                return Err(format!(
                    "constraint {row} references out-of-bounds column {col} (num_cols = {num_cols})"
                ));
            }
            if !coeff.is_finite() {
                return Err(format!(
                    "constraint {row} has non-finite coefficient at column {col}"
                ));
            }
            if coeff == 0.0 {
                continue;
            }
            if last_seen_row[col] == row {
                let idx = col_entry_idx[col];
                values[idx] += coeff;
                if !values[idx].is_finite() {
                    return Err(format!(
                        "constraint {row} overflowed merging duplicate column {col}"
                    ));
                }
            } else {
                last_seen_row[col] = row;
                col_entry_idx[col] = col_indices.len();
                col_indices.push(col);
                values.push(coeff);
            }
        }

        // Compact out any merged entries that cancelled to exact 0.0 in-place.
        let mut write = row_start;
        for read in row_start..col_indices.len() {
            let val = values[read];
            if val != 0.0 {
                if write != read {
                    col_indices[write] = col_indices[read];
                    values[write] = val;
                }
                write += 1;
            }
        }
        col_indices.truncate(write);
        values.truncate(write);

        row_bounds.push(bound);
        row_starts.push(col_indices.len());
    }

    Ok(OwnedCsrMip {
        sense,
        obj_constant,
        col_cost,
        col_lower,
        col_upper,
        var_types,
        row_bounds,
        row_starts,
        col_indices,
        values,
    })
}

/// Exhaustively map a [`HighsSolution`] into a backend-agnostic [`ExactResult`].
///
/// Soundness invariant: [`HighsStopReason::UnboundedOrInfeasible`] MUST map to
/// [`ExactOutcomeStatus::Error`] and never to [`ExactOutcomeStatus::Infeasible`].
fn highs_solution_to_exact_result(sol: HighsSolution) -> ExactResult {
    let status = match sol.status {
        HighsStatus::Optimal => ExactOutcomeStatus::Optimal,
        HighsStatus::Infeasible => ExactOutcomeStatus::Infeasible,
        HighsStatus::Error => {
            ExactOutcomeStatus::Error("HiGHS terminated with HighsStatus::Error".into())
        }
        HighsStatus::Stopped(reason) => match reason {
            HighsStopReason::UserInterrupt => ExactOutcomeStatus::Stopped(IlpStopReason::Callback),
            HighsStopReason::TimeLimit => ExactOutcomeStatus::Stopped(IlpStopReason::TimeLimit),
            HighsStopReason::IterationLimit => ExactOutcomeStatus::Stopped(IlpStopReason::Callback),
            HighsStopReason::SolutionLimit => ExactOutcomeStatus::Stopped(IlpStopReason::Callback),
            HighsStopReason::ObjectiveBound => ExactOutcomeStatus::Stopped(IlpStopReason::Callback),
            HighsStopReason::ObjectiveTarget => {
                ExactOutcomeStatus::Stopped(IlpStopReason::Callback)
            }
            HighsStopReason::MemoryLimit => {
                ExactOutcomeStatus::Error("HiGHS reached memory limit".into())
            }
            HighsStopReason::Unbounded => {
                ExactOutcomeStatus::Error("HiGHS reported unbounded model".into())
            }
            HighsStopReason::UnboundedOrInfeasible => {
                ExactOutcomeStatus::Error("HiGHS reported unbounded or infeasible model".into())
            }
            HighsStopReason::Other(code) => ExactOutcomeStatus::Error(format!(
                "HiGHS stopped with unexpected model status code {code}"
            )),
        },
    };

    ExactResult {
        status,
        obj_value: sol.obj_value,
        best_bound: sol.best_bound,
        node_count: sol.node_count,
        solution: sol.solution,
    }
}

/// Run the 4-phase in-process HiGHS coordinator inside `run_cooperative_portfolio`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_highs_coordinator<B, E, C, O>(
    model: &IrModel<B, E, C, O>,
    evaluator: &CompiledEvaluator<B, C, O>,
    config: &CooperativeConfig,
    exact_threads: usize,
    hub: &CooperativeHub<'_>,
    cancel: &CancelToken,
    on_telemetry: &(dyn Fn(CooperativeEvent) + Sync),
) -> Result<(), CooperativeSolveError>
where
    B: Hash + Eq + Sync,
    E: Hash + Eq + Sync,
    C: Sync,
    O: Sync,
{
    let time_limit_ms = config.heuristic.time_limit_ms;
    let mut telemetry = ExactTelemetry::new(ExactBackend::Highs);

    // -----------------------------------------------------------------------
    // Phase A — Warm-start grace window (HybridCooperative only)
    // -----------------------------------------------------------------------
    if let PhaseOutcome::EarlyExit =
        run_warm_start_wait(config, hub, cancel, &mut telemetry, on_telemetry)
    {
        return Ok(());
    }

    // -----------------------------------------------------------------------
    // Phase B — Deferred ILP lowering, residual time limit & initial MIP start
    // -----------------------------------------------------------------------
    let PreparedExactProblem {
        problem_desc,
        ilp_map,
        warm_start,
        disable_heuristics,
        cbc_time_limit: _,
        highs_time_limit_secs,
        mut sync,
        mut scratch,
    } = match prepare_exact_problem(
        model,
        evaluator,
        config,
        hub,
        cancel,
        &mut telemetry,
        on_telemetry,
    )? {
        PhaseOutcome::Continue(prepared) => prepared,
        PhaseOutcome::EarlyExit => return Ok(()),
    };

    // -----------------------------------------------------------------------
    // Phase C — CSR conversion, in-process HiGHS model setup & solve_with_control
    // -----------------------------------------------------------------------
    let num_cols = problem_desc.variables.len();

    let csr = match problem_desc_to_csr_mip(&problem_desc) {
        Ok(csr) => csr,
        Err(err) => {
            telemetry.phase = ExactPhase::Failed;
            telemetry.status_detail = Some(format!("Échec de conversion CSR HiGHS : {err}"));
            emit_status(&mut telemetry, hub, on_telemetry);
            return handle_exact_failure(
                config.engine_mode,
                ExactBackend::Highs,
                format!("failed to convert ProblemDesc to HiGHS CSR: {err}"),
            );
        }
    };
    // Free `problem_desc` immediately now that CSR arrays are built.
    drop(problem_desc);

    let mut highs_model = match HighsModel::from_csr(&csr.as_csr_mip()) {
        Ok(m) => m,
        Err(err) => {
            telemetry.phase = ExactPhase::Failed;
            telemetry.status_detail = Some(format!("Échec d'initialisation HiGHS : {err}"));
            emit_status(&mut telemetry, hub, on_telemetry);
            return handle_exact_failure(
                config.engine_mode,
                ExactBackend::Highs,
                format!("failed to load model into HiGHS: {err}"),
            );
        }
    };
    // Free CSR buffers before warm-start & presolve to minimize peak memory footprint.
    drop(csr);

    if let Some(ws) = warm_start {
        if let Err(err) = highs_model.set_initial_solution(&ws) {
            telemetry.phase = ExactPhase::Failed;
            telemetry.status_detail = Some(format!("Échec du warm-start HiGHS : {err}"));
            emit_status(&mut telemetry, hub, on_telemetry);
            return handle_exact_failure(
                config.engine_mode,
                ExactBackend::Highs,
                format!("failed to pass initial solution to HiGHS: {err}"),
            );
        }
        drop(ws);
    }

    if hub.is_cancelled(cancel) {
        telemetry.phase = ExactPhase::Skipped;
        telemetry.status_detail = Some("Résolution déjà terminée ou annulée".to_string());
        emit_status(&mut telemetry, hub, on_telemetry);
        return Ok(());
    }

    let fresh_budget = ResidualBudget::compute(time_limit_ms, hub.elapsed_ms());
    if fresh_budget.is_exhausted() {
        telemetry.phase = ExactPhase::Skipped;
        telemetry.status_detail = Some("Budget temps épuisé".to_string());
        emit_status(&mut telemetry, hub, on_telemetry);
        return Ok(());
    }
    let effective_time_limit_secs = match (highs_time_limit_secs, fresh_budget.to_secs_f64()) {
        (Some(prev), Some(fresh)) => Some(prev.min(fresh)),
        (Some(prev), None) => Some(prev),
        (None, fresh) => fresh,
    };

    let options = HighsOptions {
        time_limit_secs: effective_time_limit_secs,
        threads: Some(exact_threads.max(1)),
        disable_heuristics,
        disable_logging: config.exact_disable_logging,
        random_seed: None,
    };

    let log_queue: Option<Arc<Mutex<BoundedLogQueue>>> = if config.exact_disable_logging {
        None
    } else {
        Some(Arc::new(Mutex::new(BoundedLogQueue::new())))
    };

    telemetry.phase = ExactPhase::Running;
    telemetry.status_detail = None;
    emit_status(&mut telemetry, hub, on_telemetry);
    let mut last_status_emit_ms = telemetry.elapsed_ms;
    let mut stop_requested = false;

    let log_queue_cb = log_queue.clone();
    let mut last_log_flush = Instant::now();
    let on_log = move |line: &str| {
        let Some(queue) = &log_queue_cb else {
            return;
        };
        let normalized = normalize_exact_log_line(line);
        let should_flush = if let Ok(mut q) = queue.lock() {
            q.push(normalized);
            q.len() >= LOG_BATCH_LIMIT || last_log_flush.elapsed() >= LOG_FLUSH_INTERVAL
        } else {
            false
        };
        // CRITICAL LOCK-ORDER INVARIANT: the leaf `BoundedLogQueue` lock guard has been
        // dropped above, strictly BEFORE `drain_one_log_batch` invokes `on_telemetry`.
        if should_flush && drain_one_log_batch(&log_queue_cb, on_telemetry) {
            last_log_flush = Instant::now();
        }
    };

    let log_queue_prog = log_queue.clone();
    let on_progress = |progress: &HighsProgress| -> ControlResponse {
        // 1. Apply progress on all 3 ProgressKind variants (ImprovingSolution, Interrupt,
        //    UserSolutionQuery).
        let mut significant = apply_exact_progress(
            model,
            evaluator,
            &ilp_map,
            hub,
            &mut sync,
            &mut scratch,
            &mut telemetry,
            ExactProgressUpdate {
                best_bound: progress.dual_bound.unwrap_or(f64::NAN),
                best_obj: progress.primal_bound,
                node_count: progress.node_count,
                incumbent_is_fresh: progress.incumbent_is_fresh,
                incumbent_solution: progress.solution.as_deref(),
            },
        );

        // 2. Check cancellation and millisecond-accurate time limit AFTER accepting any fresh
        //    incumbent (e.g. `stop_on_first_solution` may have just triggered `internal_cancel`).
        let time_expired = time_limit_ms.is_some_and(|lim| hub.elapsed_ms() >= lim);
        let should_stop = hub.is_cancelled(cancel) || time_expired;
        if should_stop {
            stop_requested = true;
            return ControlResponse {
                stop: true,
                inject_incumbent: None,
            };
        }

        // 3. Offer a strictly better hub incumbent ONLY on `UserSolutionQuery` callbacks.
        let mut inject_incumbent = None;
        if progress.kind == ProgressKind::UserSolutionQuery
            && config.exact_live_injection
            && LIVE_INJECTION_SUPPORTED
            && num_cols > 0
            && let Some(incumbent) = select_hub_incumbent_for_injection(
                model,
                evaluator,
                &ilp_map,
                hub,
                &mut sync,
                &mut scratch,
            )
        {
            telemetry.live_injections_sent = telemetry.live_injections_sent.saturating_add(1);
            significant = true;
            inject_incumbent = Some(incumbent);
        }

        // 4. Drain one log batch and emit status when significant or throttled interval elapsed.
        drain_one_log_batch(&log_queue_prog, on_telemetry);

        let now_ms = hub.elapsed_ms();
        if significant || now_ms.saturating_sub(last_status_emit_ms) >= STATUS_EMIT_INTERVAL_MS {
            emit_status(&mut telemetry, hub, on_telemetry);
            last_status_emit_ms = telemetry.elapsed_ms;
        }

        ControlResponse {
            stop: false,
            inject_incumbent,
        }
    };

    let solve_res = highs_model.solve_with_control(&options, on_log, on_progress);
    drop(highs_model);

    // Flush any remaining buffered log lines before emitting terminal status.
    drain_remaining_logs_bounded(&log_queue, on_telemetry);

    let highs_sol = match solve_res {
        Ok(sol) => sol,
        Err(err) => {
            telemetry.phase = ExactPhase::Failed;
            telemetry.status_detail = Some(format!("Échec d'exécution HiGHS : {err}"));
            emit_status(&mut telemetry, hub, on_telemetry);
            return handle_exact_failure(
                config.engine_mode,
                ExactBackend::Highs,
                format!("HiGHS solve failed: {err}"),
            );
        }
    };

    // -----------------------------------------------------------------------
    // Phase D — Final result processing & exact termination proofs
    // -----------------------------------------------------------------------
    telemetry.live_injections_sent = highs_sol.injected_incumbents;

    let stop_expected = stop_requested
        || hub.is_cancelled(cancel)
        || time_limit_ms.is_some_and(|lim| hub.elapsed_ms() >= lim);

    let exact_result = highs_solution_to_exact_result(highs_sol);

    finalize_exact_result(
        model,
        evaluator,
        &ilp_map,
        hub,
        &mut sync,
        &mut scratch,
        config.engine_mode,
        stop_expected,
        Some(exact_result),
        &mut telemetry,
        on_telemetry,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EngineMode;
    use collomatique_ilp::{ConstraintDesc, ObjectiveDesc, Variable};
    use collomatique_ir_solver::{EpochPlan, SolveStatus, run_cooperative_portfolio};
    use collomatique_model_ir::{ExtraDef, IrBuilder, LinPred, ObjectiveWeight, VarKind};

    fn build_validation_model() -> IrModel<String, String, String, ()> {
        let mut b = IrBuilder::<String, String, String, ()>::new();
        let x0 = b.declare_base_var("x0".into(), VarKind::Bool).unwrap();
        let x1 = b.declare_base_var("x1".into(), VarKind::Bool).unwrap();
        let x2 = b.declare_base_var("x2".into(), VarKind::Bool).unwrap();

        let sum = b.lin_expr([(x0.into(), 1), (x1.into(), 1), (x2.into(), 1)], 0);
        b.add_linear_constraint(LinPred::geq(sum, 1), "at_least_one".into());

        let excess_arg = b.lin_expr([(x0.into(), 1), (x1.into(), 1)], -1);
        let excess = b
            .define_extra("excess".into(), ExtraDef::MaxZero(excess_arg))
            .unwrap();

        let obj = b.lin_expr(
            [
                (x0.into(), 3),
                (x1.into(), 2),
                (x2.into(), 1),
                (excess.into(), 10),
            ],
            5,
        );
        b.add_objective(ObjectiveWeight::ONE, obj);

        b.build().expect("valid model")
    }

    #[test]
    fn problem_desc_to_csr_mip_converts_bounds_sense_constant_and_constraints() {
        // Minimize: 17.5 + 3*x0 + 2*x1 - 1*x2 + 0.5*x3
        // Subject to:
        //   row 0: x0 + x1 - 1 == 0   => x0 + x1 == 1
        //   row 1: x1 + 2*x2 + 0 <= 0 => x1 + 2*x2 <= 0  (checks +0.0 sign)
        //   row 2: x0 - x3 + 4 <= 0   => x0 - x3 <= -4
        let desc = ProblemDesc {
            variables: vec![
                Variable::binary(),
                Variable::integer().min(-5.0),
                Variable::continuous().max(10.0),
                Variable::continuous(),
            ],
            constraints: vec![
                ConstraintDesc {
                    coeffs: vec![(0, 1.0), (1, 1.0)],
                    constant: -1.0,
                    eq_symbol: EqSymbol::Equals,
                },
                ConstraintDesc {
                    coeffs: vec![(1, 1.0), (2, 2.0)],
                    constant: 0.0,
                    eq_symbol: EqSymbol::LessThan,
                },
                ConstraintDesc {
                    coeffs: vec![(0, 1.0), (3, -1.0)],
                    constant: 4.0,
                    eq_symbol: EqSymbol::LessThan,
                },
            ],
            objective: ObjectiveDesc {
                coeffs: vec![(0, 3.0), (1, 2.0), (2, -1.0), (3, 0.5)],
                constant: 17.5,
                sense: ObjectiveSense::Minimize,
            },
        };

        let csr = problem_desc_to_csr_mip(&desc).expect("valid ProblemDesc");
        assert_eq!(csr.sense, ObjSense::Minimize);
        assert_eq!(csr.obj_constant, 17.5);
        assert_eq!(csr.col_cost, vec![3.0, 2.0, -1.0, 0.5]);
        assert_eq!(
            csr.col_lower,
            vec![0.0, -5.0, f64::NEG_INFINITY, f64::NEG_INFINITY]
        );
        assert_eq!(csr.col_upper, vec![1.0, f64::INFINITY, 10.0, f64::INFINITY]);
        assert_eq!(
            csr.var_types,
            vec![
                VarType::Integer,
                VarType::Integer,
                VarType::Continuous,
                VarType::Continuous,
            ]
        );
        assert_eq!(
            csr.row_bounds,
            vec![RowBound::Eq(1.0), RowBound::Leq(0.0), RowBound::Leq(-4.0)]
        );
        // Verify row 1 RHS is +0.0, not -0.0.
        match csr.row_bounds[1] {
            RowBound::Leq(v) => assert!(v == 0.0 && v.is_sign_positive()),
            other => panic!("expected Leq(0.0), got {other:?}"),
        }
        assert_eq!(csr.row_starts, vec![0, 2, 4, 6]);
        assert_eq!(csr.col_indices, vec![0, 1, 1, 2, 0, 3]);
        assert_eq!(csr.values, vec![1.0, 1.0, 1.0, 2.0, 1.0, -1.0]);

        // Also check Maximize sense & end-to-end load + solve via HighsModel::from_csr.
        let max_desc = ProblemDesc {
            variables: vec![Variable::binary(), Variable::binary()],
            constraints: vec![ConstraintDesc {
                coeffs: vec![(0, 1.0), (1, 1.0)],
                constant: -1.0,
                eq_symbol: EqSymbol::LessThan,
            }],
            objective: ObjectiveDesc {
                coeffs: vec![(0, 4.0), (1, 9.0)],
                constant: -2.0,
                sense: ObjectiveSense::Maximize,
            },
        };
        let max_csr = problem_desc_to_csr_mip(&max_desc).expect("valid Maximize ProblemDesc");
        assert_eq!(max_csr.sense, ObjSense::Maximize);
        assert_eq!(max_csr.obj_constant, -2.0);
        let mut model = HighsModel::from_csr(&max_csr.as_csr_mip()).expect("load into HiGHS");
        let sol = model
            .solve(&HighsOptions {
                disable_logging: true,
                ..Default::default()
            })
            .expect("solve maximize model");
        assert_eq!(sol.status, HighsStatus::Optimal);
        assert!((sol.obj_value.unwrap() - 7.0).abs() < 1e-6);
        assert_eq!(sol.solution.unwrap(), vec![0.0, 1.0]);
    }

    #[test]
    fn problem_desc_to_csr_mip_merges_duplicate_cols_and_drops_zeros() {
        let desc = ProblemDesc {
            variables: vec![Variable::binary(), Variable::binary(), Variable::binary()],
            constraints: vec![
                // Row 0: duplicates merged, explicit zero dropped.
                ConstraintDesc {
                    coeffs: vec![(0, 2.0), (2, 0.0), (1, 3.0), (0, 5.0)],
                    constant: -4.0,
                    eq_symbol: EqSymbol::LessThan,
                },
                // Row 1: duplicate column 0 cancels to exact 0.0 and is compacted out.
                ConstraintDesc {
                    coeffs: vec![(0, 2.5), (1, 4.0), (0, -2.5), (2, -1.0)],
                    constant: -1.0,
                    eq_symbol: EqSymbol::Equals,
                },
                // Row 2: all entries cancel or are 0.0 => empty row preserving bound.
                ConstraintDesc {
                    coeffs: vec![(1, 3.0), (1, -3.0), (2, 0.0)],
                    constant: -2.0,
                    eq_symbol: EqSymbol::LessThan,
                },
                // Row 3: cancel then re-add on the same column stays non-zero.
                ConstraintDesc {
                    coeffs: vec![(2, 1.0), (2, -1.0), (2, 6.0)],
                    constant: -6.0,
                    eq_symbol: EqSymbol::LessThan,
                },
            ],
            objective: ObjectiveDesc {
                coeffs: vec![(0, 1.5), (1, 2.0), (0, 2.5), (2, 0.0)],
                constant: 3.0,
                sense: ObjectiveSense::Minimize,
            },
        };

        let csr = problem_desc_to_csr_mip(&desc).expect("duplicate merge succeeds");
        assert_eq!(csr.col_cost, vec![4.0, 2.0, 0.0]);
        assert_eq!(
            csr.row_bounds,
            vec![
                RowBound::Leq(4.0),
                RowBound::Eq(1.0),
                RowBound::Leq(2.0),
                RowBound::Leq(6.0),
            ]
        );
        assert_eq!(csr.row_starts, vec![0, 2, 4, 4, 5]);
        assert_eq!(csr.col_indices, vec![0, 1, 1, 2, 2]);
        assert_eq!(csr.values, vec![7.0, 3.0, 4.0, -1.0, 6.0]);

        // Must pass strict HighsModel::from_csr validation (which forbids duplicate cols).
        HighsModel::from_csr(&csr.as_csr_mip()).expect("HiGHS accepts merged CSR");
    }

    #[test]
    fn problem_desc_to_csr_mip_handles_empty_model_and_rejects_malformed() {
        // 1. 0-column, 0-row model with nonzero constant.
        let empty = ProblemDesc {
            variables: vec![],
            constraints: vec![],
            objective: ObjectiveDesc {
                coeffs: vec![],
                constant: 12.25,
                sense: ObjectiveSense::Minimize,
            },
        };
        let empty_csr = problem_desc_to_csr_mip(&empty).expect("0-col 0-row valid");
        assert_eq!(empty_csr.row_starts, vec![0]);
        assert!(empty_csr.col_indices.is_empty());
        assert!(empty_csr.values.is_empty());
        let mut empty_model = HighsModel::from_csr(&empty_csr.as_csr_mip()).expect("load empty");
        let empty_sol = empty_model
            .solve(&HighsOptions {
                disable_logging: true,
                ..Default::default()
            })
            .expect("solve empty");
        assert_eq!(empty_sol.status, HighsStatus::Optimal);
        assert_eq!(empty_sol.obj_value, Some(12.25));
        assert_eq!(empty_sol.solution, Some(vec![]));

        // 2. 0-column model with empty constraints (feasible and infeasible).
        let zero_col_infeas = ProblemDesc {
            variables: vec![],
            constraints: vec![ConstraintDesc {
                coeffs: vec![],
                constant: -1.0, // 0 == 1 -> infeasible
                eq_symbol: EqSymbol::Equals,
            }],
            objective: ObjectiveDesc {
                coeffs: vec![],
                constant: 0.0,
                sense: ObjectiveSense::Minimize,
            },
        };
        let zc_csr = problem_desc_to_csr_mip(&zero_col_infeas).expect("0-col with empty row valid");
        assert_eq!(zc_csr.row_starts, vec![0, 0]);
        assert_eq!(zc_csr.row_bounds, vec![RowBound::Eq(1.0)]);
        let mut zc_model = HighsModel::from_csr(&zc_csr.as_csr_mip()).expect("load 0-col infeas");
        let zc_sol = zc_model
            .solve(&HighsOptions {
                disable_logging: true,
                ..Default::default()
            })
            .expect("solve 0-col infeas");
        assert_eq!(zc_sol.status, HighsStatus::Infeasible);

        // 3. Reject malformed variable bounds.
        let valid_obj = ObjectiveDesc {
            coeffs: vec![],
            constant: 0.0,
            sense: ObjectiveSense::Minimize,
        };
        for bad_var in [
            Variable::continuous().min(f64::NAN),
            Variable::continuous().max(f64::NAN),
            Variable::continuous().min(f64::INFINITY),
            Variable::continuous().max(f64::NEG_INFINITY),
            Variable::continuous().min(5.0).max(2.0),
        ] {
            let desc = ProblemDesc {
                variables: vec![bad_var],
                constraints: vec![],
                objective: valid_obj.clone(),
            };
            assert!(
                problem_desc_to_csr_mip(&desc).is_err(),
                "expected invalid variable bounds to be rejected"
            );
        }

        // 4. Reject non-finite objective constant, OOB objective col, non-finite/overflowing coeff.
        for bad_obj in [
            ObjectiveDesc {
                coeffs: vec![],
                constant: f64::NAN,
                sense: ObjectiveSense::Minimize,
            },
            ObjectiveDesc {
                coeffs: vec![],
                constant: f64::INFINITY,
                sense: ObjectiveSense::Minimize,
            },
            ObjectiveDesc {
                coeffs: vec![(1, 1.0)],
                constant: 0.0,
                sense: ObjectiveSense::Minimize,
            },
            ObjectiveDesc {
                coeffs: vec![(0, f64::NEG_INFINITY)],
                constant: 0.0,
                sense: ObjectiveSense::Minimize,
            },
            ObjectiveDesc {
                coeffs: vec![(0, f64::MAX), (0, f64::MAX)],
                constant: 0.0,
                sense: ObjectiveSense::Minimize,
            },
        ] {
            let desc = ProblemDesc {
                variables: vec![Variable::binary()],
                constraints: vec![],
                objective: bad_obj,
            };
            assert!(
                problem_desc_to_csr_mip(&desc).is_err(),
                "expected malformed objective to be rejected"
            );
        }

        // 5. Reject malformed constraints (non-finite constant, OOB col even with 0.0 coeff,
        //    non-finite coeff, overflowing duplicate merge).
        for bad_constraint in [
            ConstraintDesc {
                coeffs: vec![],
                constant: f64::NAN,
                eq_symbol: EqSymbol::LessThan,
            },
            ConstraintDesc {
                coeffs: vec![(5, 0.0)],
                constant: 0.0,
                eq_symbol: EqSymbol::LessThan,
            },
            ConstraintDesc {
                coeffs: vec![(0, f64::INFINITY)],
                constant: 0.0,
                eq_symbol: EqSymbol::LessThan,
            },
            ConstraintDesc {
                coeffs: vec![(0, f64::MAX), (0, f64::MAX)],
                constant: 0.0,
                eq_symbol: EqSymbol::LessThan,
            },
        ] {
            let desc = ProblemDesc {
                variables: vec![Variable::binary()],
                constraints: vec![bad_constraint],
                objective: valid_obj.clone(),
            };
            assert!(
                problem_desc_to_csr_mip(&desc).is_err(),
                "expected malformed constraint to be rejected"
            );
        }
    }

    #[test]
    fn highs_solution_to_exact_result_maps_all_statuses() {
        let make = |status: HighsStatus| HighsSolution {
            status,
            solution: Some(vec![1.0, 0.0]),
            obj_value: Some(42.0),
            best_bound: Some(40.0),
            node_count: 17,
            injected_incumbents: 2,
        };

        let opt = highs_solution_to_exact_result(make(HighsStatus::Optimal));
        assert_eq!(opt.status, ExactOutcomeStatus::Optimal);
        assert_eq!(opt.obj_value, Some(42.0));
        assert_eq!(opt.best_bound, Some(40.0));
        assert_eq!(opt.node_count, 17);
        assert_eq!(opt.solution, Some(vec![1.0, 0.0]));

        assert_eq!(
            highs_solution_to_exact_result(make(HighsStatus::Infeasible)).status,
            ExactOutcomeStatus::Infeasible
        );
        assert!(matches!(
            highs_solution_to_exact_result(make(HighsStatus::Error)).status,
            ExactOutcomeStatus::Error(_)
        ));
        assert_eq!(
            highs_solution_to_exact_result(make(HighsStatus::Stopped(
                HighsStopReason::UserInterrupt
            )))
            .status,
            ExactOutcomeStatus::Stopped(IlpStopReason::Callback)
        );
        assert_eq!(
            highs_solution_to_exact_result(make(HighsStatus::Stopped(HighsStopReason::TimeLimit)))
                .status,
            ExactOutcomeStatus::Stopped(IlpStopReason::TimeLimit)
        );
        for cb_stop in [
            HighsStopReason::IterationLimit,
            HighsStopReason::SolutionLimit,
            HighsStopReason::ObjectiveBound,
            HighsStopReason::ObjectiveTarget,
        ] {
            assert_eq!(
                highs_solution_to_exact_result(make(HighsStatus::Stopped(cb_stop))).status,
                ExactOutcomeStatus::Stopped(IlpStopReason::Callback),
                "unexpected mapping for {cb_stop:?}"
            );
        }
        for err_stop in [
            HighsStopReason::MemoryLimit,
            HighsStopReason::Unbounded,
            HighsStopReason::UnboundedOrInfeasible,
            HighsStopReason::Other(99),
        ] {
            let mapped = highs_solution_to_exact_result(make(HighsStatus::Stopped(err_stop)));
            assert!(
                matches!(mapped.status, ExactOutcomeStatus::Error(_)),
                "expected Error for {err_stop:?}, got {:?}",
                mapped.status
            );
            assert_ne!(
                mapped.status,
                ExactOutcomeStatus::Infeasible,
                "{err_stop:?} must never be reported as Infeasible"
            );
        }
    }

    #[test]
    fn coordinator_waiting_warm_start_to_skipped_on_fast_first_solution() {
        let model = build_validation_model();
        let plan = EpochPlan::single(&model);

        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            exact_backend: ExactBackend::Highs,
            total_threads: Some(2),
            exact_warm_start_wait_ms: 2_000,
            ..Default::default()
        };
        cfg.heuristic.stop_on_first_solution = true;
        let slots = cfg.resolve_slots();
        let eff_heur = cfg.effective_heuristic_config(slots);

        let phases: Mutex<Vec<ExactPhase>> = Mutex::new(Vec::new());
        let outcome = run_cooperative_portfolio(
            &model,
            &plan,
            &eff_heur,
            slots.heuristic_workers,
            &CancelToken::new(),
            |_| {},
            |hub, evaluator| {
                let emit = |ev: CooperativeEvent| {
                    if let CooperativeEvent::ExactStatus(t) = ev {
                        assert_eq!(t.backend, ExactBackend::Highs);
                        phases.lock().unwrap().push(t.phase);
                    }
                };
                run_highs_coordinator(
                    &model,
                    evaluator,
                    &cfg,
                    slots.exact_threads,
                    hub,
                    &CancelToken::new(),
                    &emit,
                )
            },
        )
        .expect("fast FirstSolution must finish without lowering or launching HiGHS");

        assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
        let phases = phases.lock().unwrap();
        assert_eq!(
            *phases,
            vec![ExactPhase::WaitingWarmStart, ExactPhase::Skipped],
            "expected WaitingWarmStart -> Skipped, got {phases:?}"
        );
    }
}
