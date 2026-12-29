//! Core data types for describing MIP models, solver options, progress events,
//! control responses, and solutions in `collo-highs`.

/// Magnitude threshold at or above which HiGHS objective/bound scalars are
/// treated as infinite/unset sentinels rather than valid numerical bounds.
pub const BOUND_SENTINEL: f64 = 1e30;

/// Filters out non-finite values and sentinel magnitudes (`|v| >= BOUND_SENTINEL`).
///
/// Returns `Some(v)` when `v` is finite and strictly below [`BOUND_SENTINEL`]
/// in absolute value, or `None` otherwise.
#[inline]
pub fn sanitize_scalar(v: f64) -> Option<f64> {
    if v.is_finite() && v.abs() < BOUND_SENTINEL {
        Some(v)
    } else {
        None
    }
}

/// Optimization objective sense.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObjSense {
    Minimize,
    Maximize,
}

/// Variable integrality type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VarType {
    Continuous,
    Integer,
}

/// Constraint row bound specification.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RowBound {
    /// Equality constraint: `a^T x == rhs`.
    Eq(f64),
    /// Upper-bounded constraint: `a^T x <= rhs`.
    Leq(f64),
    /// Lower-bounded constraint: `a^T x >= rhs`.
    Geq(f64),
    /// Two-sided range constraint: `lower <= a^T x <= upper`.
    /// `lower` may be `f64::NEG_INFINITY` and `upper` may be `f64::INFINITY`.
    Range { lower: f64, upper: f64 },
}

/// Borrowed compressed-sparse-row (CSR) representation of a mixed-integer
/// linear program (MILP).
#[derive(Debug, Clone, Copy)]
pub struct CsrMip<'a> {
    /// Objective optimization sense.
    pub sense: ObjSense,
    /// Constant offset added to the objective value.
    pub obj_constant: f64,
    /// Objective coefficients for each column, length `num_cols`.
    pub col_cost: &'a [f64],
    /// Column lower bounds (`f64::NEG_INFINITY` for unbounded below), length `num_cols`.
    pub col_lower: &'a [f64],
    /// Column upper bounds (`f64::INFINITY` for unbounded above), length `num_cols`.
    pub col_upper: &'a [f64],
    /// Variable integrality types, length `num_cols`.
    pub var_types: &'a [VarType],
    /// Row constraint bounds, length `num_rows`.
    pub row_bounds: &'a [RowBound],
    /// CSR row start offsets, length `num_rows + 1`, with `row_starts[0] == 0`
    /// and `row_starts[num_rows] == col_indices.len()`.
    pub row_starts: &'a [usize],
    /// CSR column indices, length `nnz`.
    pub col_indices: &'a [usize],
    /// CSR matrix nonzero values, length `nnz`.
    pub values: &'a [f64],
}

/// Solver options applied at the start of every [`crate::HighsModel::solve`] /
/// [`crate::HighsModel::solve_with_control`] call.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HighsOptions {
    /// Wall-clock time limit in seconds (`None` = unlimited). Must be finite and `>= 0.0`.
    pub time_limit_secs: Option<f64>,
    /// Maximum number of threads (`None` = HiGHS automatic default `0`). Must be `>= 1` when `Some`.
    /// Passing `None` (`0`) reuses an already-initialized thread-local HiGHS scheduler if present.
    pub threads: Option<usize>,
    /// When `true`, disables MIP primal heuristics (`mip_heuristic_effort = 0.0`).
    /// When `false`, restores the HiGHS default (`mip_heuristic_effort = 0.05`).
    pub disable_heuristics: bool,
    /// When `true`, disables solver log generation (`output_flag = false`).
    /// When `false`, enables callback-based logging (`output_flag = true`,
    /// `log_to_console = false` always so nothing is written to stdout).
    pub disable_logging: bool,
    /// Deterministic RNG seed (`None` = HiGHS default `0`). Must be `>= 0`.
    pub random_seed: Option<i32>,
}

/// Specific reason HiGHS stopped before proving optimality or infeasibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StopReason {
    /// Cooperative user interrupt via callback (`user_interrupt = 1`).
    UserInterrupt,
    /// Reached `time_limit`.
    TimeLimit,
    /// Reached iteration limit.
    IterationLimit,
    /// Reached solution count limit.
    SolutionLimit,
    /// Reached memory limit.
    MemoryLimit,
    /// Reached objective bound limit.
    ObjectiveBound,
    /// Reached objective target.
    ObjectiveTarget,
    /// Problem is unbounded.
    Unbounded,
    /// Problem is unbounded or infeasible.
    UnboundedOrInfeasible,
    /// Any other HiGHS model status code.
    Other(i32),
}

/// Terminal optimization status returned by HiGHS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HighsStatus {
    /// Proven optimal solution found.
    Optimal,
    /// Model proven infeasible.
    Infeasible,
    /// Solver stopped early without proving optimality or infeasibility.
    Stopped(StopReason),
    /// Solver reported an error model status.
    Error,
}

/// Event kind delivered to the progress callback during `solve_with_control`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProgressKind {
    /// Fired on `kHighsCallbackMipImprovingSolution` when HiGHS discovers a
    /// strictly better primal incumbent.
    ImprovingSolution,
    /// Fired periodically on `kHighsCallbackMipInterrupt` during branch-and-cut.
    Interrupt,
    /// Fired on `kHighsCallbackCallbackMipUserSolution` when HiGHS queries for
    /// an externally discovered primal incumbent.
    UserSolutionQuery,
}

/// Snapshot of MIP search progress delivered to the control callback.
#[derive(Debug, Clone)]
pub struct HighsProgress {
    /// Which HiGHS callback event triggered this progress update.
    pub kind: ProgressKind,
    /// Best known dual bound (sanitized via [`sanitize_scalar`]).
    pub dual_bound: Option<f64>,
    /// Best known primal bound (sanitized via [`sanitize_scalar`]).
    pub primal_bound: Option<f64>,
    /// Number of branch-and-bound nodes explored so far.
    pub node_count: u64,
    /// Elapsed solver wall-clock time in seconds.
    pub running_time_secs: f64,
    /// `true` iff `kind == ProgressKind::ImprovingSolution` and a fresh
    /// full primal vector is attached in `solution`.
    pub incumbent_is_fresh: bool,
    /// Fresh primal column vector (length `num_cols`) when `incumbent_is_fresh`
    /// is `true`.
    pub solution: Option<Vec<f64>>,
}

/// Control directive returned by the progress callback.
#[derive(Debug, Clone, Default)]
pub struct ControlResponse {
    /// If `true`, requests cooperative interruption (`user_interrupt = 1`).
    pub stop: bool,
    /// Optional external primal incumbent (length `num_cols`, all finite values)
    /// to inject into HiGHS via `Highs_setCallbackSolution`.
    pub inject_incumbent: Option<Vec<f64>>,
}

/// Result of a HiGHS solve.
#[derive(Debug, Clone)]
pub struct HighsSolution {
    /// Terminal solve status.
    pub status: HighsStatus,
    /// Primal column solution vector, present iff HiGHS holds a feasible primal
    /// solution (`primal_solution_status == kHighsSolutionStatusFeasible`) or
    /// the model is a trivially feasible 0-column model.
    pub solution: Option<Vec<f64>>,
    /// Objective value of the terminal primal solution (sanitized).
    pub obj_value: Option<f64>,
    /// Terminal dual bound (sanitized).
    pub best_bound: Option<f64>,
    /// Total branch-and-bound nodes explored.
    pub node_count: u64,
    /// Number of external incumbents submitted to HiGHS via
    /// `Highs_setCallbackSolution` with `user_has_solution != 0`.
    pub injected_incumbents: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_scalar_filters_non_finite_and_sentinels() {
        assert_eq!(sanitize_scalar(0.0), Some(0.0));
        assert_eq!(sanitize_scalar(-42.5), Some(-42.5));
        assert_eq!(sanitize_scalar(1e29), Some(1e29));
        assert_eq!(sanitize_scalar(-1e29), Some(-1e29));
        assert_eq!(sanitize_scalar(BOUND_SENTINEL), None);
        assert_eq!(sanitize_scalar(-BOUND_SENTINEL), None);
        assert_eq!(sanitize_scalar(1e31), None);
        assert_eq!(sanitize_scalar(-1e31), None);
        assert_eq!(sanitize_scalar(f64::INFINITY), None);
        assert_eq!(sanitize_scalar(f64::NEG_INFINITY), None);
        assert_eq!(sanitize_scalar(f64::NAN), None);
    }
}
