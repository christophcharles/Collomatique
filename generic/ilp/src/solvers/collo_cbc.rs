#[cfg(test)]
mod tests;

use std::collections::HashMap;

use super::{
    CallbackSolution, CallbackSolverModel, ControlResponse, ControlledSolveSolution,
    ControlledSolveStatus, IncumbentInfo, IncumbentTimeLimitSolverModel, ProblemRepr,
    ProgressBounds, ProgressIncumbentData, ProgressIncumbentInfo, ProgressStats, Solver,
    SolverModel, StopReason, TimeLimitSolution, TimeLimitSolverModel, TimeLimitsSolution,
    WarmSolver,
};
use crate::{ConfigData, FeasibleConfig, ObjectiveSense, Problem, UsableData, linexpr::EqSymbol};
use collomatique_time::TimeLimit;

/// CBC reports large finite sentinels (e.g. `±1e50` / `COIN_DBL_MAX`) when no
/// valid dual bound is available yet. Any raw value with `|v| >= CBC_BOUND_SENTINEL`
/// (or non-finite) is treated as a sentinel and kept unshifted / filtered out.
const CBC_BOUND_SENTINEL: f64 = 1e30;

fn finite_non_sentinel_bound(raw: f64, obj_constant: f64) -> Option<f64> {
    if raw.is_finite() && raw.abs() < CBC_BOUND_SENTINEL {
        Some(raw + obj_constant)
    } else {
        None
    }
}

fn map_config_data_to_cols<V: UsableData>(
    data: &ConfigData<V>,
    col_indices: &HashMap<V, usize>,
    num_cols: usize,
) -> Vec<f64> {
    let mut values = vec![0.0f64; num_cols];
    for (var, &col) in col_indices {
        if let Some(v) = data.get(var.clone()) {
            values[col] = v;
        }
    }
    values
}

pub struct ColloCbcSolver {
    disable_logging: bool,
    disable_heuristics: bool,
}

pub struct ColloCbcBuiltModel<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>> {
    model: collo_cbc::Model,
    col_indices: HashMap<V, usize>,
    num_cols: usize,
    obj_constant: f64,
    problem: &'a Problem<V, C, P>,
}

pub struct Progress<V: UsableData> {
    best_objective: Option<f64>,
    best_bound: f64,
    nodes: u64,
    solutions: u64,
    incumbent: Option<IncumbentInfo>,
    incumbent_config: Option<ConfigData<V>>,
    /// Whether the event being reported is the one that brought
    /// `incumbent_config`. Unlike the fields above, this describes the event
    /// and is not carried forward.
    incumbent_is_fresh: bool,
}

impl<V: UsableData> Progress<V> {
    /// Folds one raw CBC event into the carried state.
    ///
    /// A tick is carried, not applied. It means "CBC is alive" and nothing
    /// more: it comes from a nested heuristic sub-MIP whose bound, node count
    /// and incumbent all live in that sub-MIP's own reduced column space, so
    /// none of them can be transmitted. Leaving the last authoritative values
    /// in place keeps what the caller sees coherent. The caller is still
    /// called, so its deadlines still run and its stop request still relays
    /// while such a model holds the solve.
    fn update_from(
        &mut self,
        raw: &collo_cbc::Progress,
        col_indices: &HashMap<V, usize>,
        obj_constant: f64,
    ) {
        // Freshness describes this event, so it is cleared first and set only
        // where an incumbent actually arrives. Everything else below is state
        // that carries forward.
        self.incumbent_is_fresh = false;

        if raw.event_type == collo_cbc::EventType::Tick {
            return;
        }

        self.best_bound =
            finite_non_sentinel_bound(raw.best_bound, obj_constant).unwrap_or(raw.best_bound);
        self.nodes = raw.node_count as u64;
        self.solutions = raw.solutions_found as u64;

        match &raw.incumbent {
            collo_cbc::IncumbentEvent::Reconstructed {
                objective,
                solution,
            } => {
                let adjusted_obj =
                    finite_non_sentinel_bound(*objective, obj_constant).unwrap_or(*objective);
                self.best_objective = Some(adjusted_obj);
                self.incumbent = Some(IncumbentInfo {
                    objective: adjusted_obj,
                    feasible: true,
                });
                self.incumbent_config = Some(
                    ConfigData::new().set_iter(
                        col_indices
                            .iter()
                            .map(|(var, &col)| (var.clone(), solution[col])),
                    ),
                );
                self.incumbent_is_fresh = true;
            }
            // No fresh incumbent this event: keep the last known objective
            // and incumbent (they carry forward through tree-status events).
            collo_cbc::IncumbentEvent::None => {}
            // CBC found an incumbent but it couldn't be reconstructed into
            // original column space. We keep the last good incumbent rather
            // than reporting a bogus one. The shim traces these under
            // COLLO_CBC_DEBUG_EVENTS; nothing is printed from here.
            collo_cbc::IncumbentEvent::ReconstructionFailed => {}
        }
    }
}

impl<V: UsableData> ProgressBounds for Progress<V> {
    fn best_bound(&self) -> f64 {
        self.best_bound
    }
    fn best_objective(&self) -> Option<f64> {
        self.best_objective
    }
}

impl<V: UsableData> ProgressStats for Progress<V> {
    fn nodes(&self) -> u64 {
        self.nodes
    }
    fn solutions(&self) -> u64 {
        self.solutions
    }
}

impl<V: UsableData> ProgressIncumbentInfo for Progress<V> {
    fn incumbent_info(&self) -> Option<&IncumbentInfo> {
        self.incumbent.as_ref()
    }
}

impl<V: UsableData> ProgressIncumbentData<V> for Progress<V> {
    fn incumbent_data(&self) -> Option<&ConfigData<V>> {
        self.incumbent_config.as_ref()
    }
    fn incumbent_is_fresh(&self) -> bool {
        self.incumbent_is_fresh
    }
}

impl Default for ColloCbcSolver {
    fn default() -> Self {
        ColloCbcSolver::new()
    }
}

/// Whoever prints CBC's log decides how it is buffered, and that is this type:
/// it is what turns the log on. CBC prints through C stdout, which the runtime
/// block-buffers as soon as it is a pipe rather than a terminal — so a log meant
/// to be watched live would arrive in lumps of several kilobytes, or only once
/// the solve ended. The setting is process-wide, hence the [`Once`].
fn unbuffer_cbc_output() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(collo_cbc::unbuffer_output);
}

impl ColloCbcSolver {
    pub fn new() -> Self {
        unbuffer_cbc_output();
        ColloCbcSolver {
            disable_logging: true,
            disable_heuristics: false,
        }
    }

    pub fn with_disable_logging(disable_logging: bool) -> Self {
        unbuffer_cbc_output();
        ColloCbcSolver {
            disable_logging,
            disable_heuristics: false,
        }
    }

    /// Disable CoinCBC's built-in primal heuristics (`-heuristicsOnOff off`) while
    /// keeping presolve, cutting planes, branch-and-cut, and live incumbent
    /// injection (`ColloMailboxHeuristic`) active.
    pub fn with_disable_heuristics(mut self, disable_heuristics: bool) -> Self {
        self.disable_heuristics = disable_heuristics;
        self
    }

    fn build_model_internal<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>>(
        &self,
        problem: &'a Problem<V, C, P>,
        hint: Option<&ConfigData<V>>,
    ) -> ColloCbcBuiltModel<'a, V, C, P> {
        let variables = problem.get_variables();
        let constraints = problem.get_constraints();
        let objective = problem.get_objective();

        let var_order: Vec<V> = variables.keys().cloned().collect();
        let col_indices: HashMap<V, usize> = var_order
            .iter()
            .enumerate()
            .map(|(i, v)| (v.clone(), i))
            .collect();

        let num_cols_usize = var_order.len();
        let num_cols = num_cols_usize as i32;
        let num_rows = constraints.len() as i32;
        let obj_constant = objective.get_function().get_constant();

        let mut col_lb = Vec::with_capacity(num_cols as usize);
        let mut col_ub = Vec::with_capacity(num_cols as usize);
        let mut obj_coeffs = vec![0.0f64; num_cols as usize];
        let mut is_integer = Vec::with_capacity(num_cols as usize);

        for var in &var_order {
            let desc = &variables[var];
            col_lb.push(desc.get_min().unwrap_or(-f64::INFINITY));
            col_ub.push(desc.get_max().unwrap_or(f64::INFINITY));
            is_integer.push(if desc.is_integer() { 1 } else { 0 });
        }

        for (var, coef) in objective.get_function().coefficients() {
            obj_coeffs[col_indices[var]] = coef;
        }

        let obj_sense = match objective.get_sense() {
            ObjectiveSense::Minimize => 1,
            ObjectiveSense::Maximize => -1,
        };

        // Build column-major sparse constraint matrix.
        // mat_start[j] = index into mat_index/mat_value where column j begins.
        let mut col_entries: Vec<Vec<(i32, f64)>> = vec![vec![]; num_cols as usize];
        let mut row_lb = Vec::with_capacity(num_rows as usize);
        let mut row_ub = Vec::with_capacity(num_rows as usize);

        for (row_idx, (constraint, _desc)) in constraints.iter().enumerate() {
            let rhs = -constraint.get_constant();
            match constraint.get_symbol() {
                EqSymbol::Equals => {
                    row_lb.push(rhs);
                    row_ub.push(rhs);
                }
                EqSymbol::LessThan => {
                    row_lb.push(-f64::INFINITY);
                    row_ub.push(rhs);
                }
            }
            for (var, coef) in constraint.coefficients() {
                let col = col_indices[var];
                col_entries[col].push((row_idx as i32, coef));
            }
        }

        let mut mat_start = Vec::with_capacity(num_cols as usize + 1);
        let mut mat_index = Vec::new();
        let mut mat_value = Vec::new();

        for col_entry in &col_entries {
            mat_start.push(mat_index.len() as i32);
            for &(row, val) in col_entry {
                mat_index.push(row);
                mat_value.push(val);
            }
        }
        mat_start.push(mat_index.len() as i32);

        let desc = collo_cbc::ProblemDesc {
            num_cols,
            num_rows,
            obj_sense,
            col_lb,
            col_ub,
            obj_coeffs,
            is_integer,
            mat_start,
            mat_index,
            mat_value,
            row_lb,
            row_ub,
        };

        let mut model = collo_cbc::Model::new();
        model.load_problem(&desc);

        if self.disable_logging {
            model.set_parameter("log", "0");
            model.set_parameter("slog", "0");
            model.set_log_level(0);
        } else {
            model.set_parameter("log", "1");
        }

        if self.disable_heuristics {
            model.set_disable_heuristics(true);
        }

        if let Some(hint) = hint {
            let values = map_config_data_to_cols(hint, &col_indices, num_cols_usize);
            model.set_mip_start(&values);
        }

        ColloCbcBuiltModel {
            model,
            col_indices,
            num_cols: num_cols_usize,
            obj_constant,
            problem,
        }
    }
}

impl<V: UsableData, C: UsableData, P: ProblemRepr<V>> Solver<V, C, P> for ColloCbcSolver {
    type Model<'a>
        = ColloCbcBuiltModel<'a, V, C, P>
    where
        V: 'a,
        C: 'a,
        P: 'a;

    fn build_model<'a>(&self, problem: &'a Problem<V, C, P>) -> Self::Model<'a> {
        self.build_model_internal(problem, None)
    }
}

impl<V: UsableData, C: UsableData, P: ProblemRepr<V>> WarmSolver<V, C, P> for ColloCbcSolver {
    fn build_warm_model<'a>(
        &self,
        problem: &'a Problem<V, C, P>,
        hint: &ConfigData<V>,
    ) -> Self::Model<'a> {
        self.build_model_internal(problem, Some(hint))
    }
}

impl<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>> ColloCbcBuiltModel<'a, V, C, P> {
    fn reconstruct_config(
        &self,
        result: &collo_cbc::SolveResult,
    ) -> Option<FeasibleConfig<'a, V, C, P>> {
        let solution = result.solution.as_ref()?;

        let config_data = ConfigData::new().set_iter(
            self.col_indices
                .iter()
                .map(|(var, &col)| (var.clone(), solution[col])),
        );

        let config = match self.problem.build_config(config_data) {
            Ok(c) => c,
            Err(check) => {
                if result.status == collo_cbc::Status::Optimal {
                    panic!(
                        "CBC reported optimal but build_config failed. \
                         missing={}, excess={}, non_conforming={}. \
                         This should never happen.",
                        check.missing_variables.len(),
                        check.excess_variables.len(),
                        check.non_conforming_variables.len(),
                    );
                }
                return None;
            }
        };

        if !config.is_feasible() && result.status == collo_cbc::Status::Optimal {
            let violated_count = config.blame().len();
            panic!(
                "CBC reported optimal solution but {violated_count} constraint(s) violated. \
                 This indicates a numerical tolerance mismatch (TOLERANCE = {}).",
                crate::TOLERANCE
            );
        }

        config.into_feasible()
    }

    /// Solve the model with both cooperative time limits and a control
    /// callback that can stop the search or live-inject an external incumbent
    /// (remapped through `self.col_indices` into CBC's column order).
    ///
    /// Preserves CBC's exact terminal status (`Optimal`, `Infeasible`,
    /// `Stopped(reason)`, `Error`) and returns the final dual bound in problem
    /// objective space (including the objective constant) when finite and
    /// non-sentinel.
    pub fn solve_with_time_limits_and_control<F>(
        mut self,
        time_limit: TimeLimit,
        incumbent_time_limit: TimeLimit,
        mut callback: F,
    ) -> ControlledSolveSolution<'a, V, C, P>
    where
        F: FnMut(&Progress<V>) -> ControlResponse<V>,
    {
        let mut deadlines =
            SolveDeadlines::new(time_limit.duration(), incumbent_time_limit.duration());
        let mut limit_stop = None;
        let mut callback_stopped = false;

        let mut progress = Progress {
            best_objective: None,
            best_bound: -f64::INFINITY,
            nodes: 0,
            solutions: 0,
            incumbent: None,
            incumbent_config: None,
            incumbent_is_fresh: false,
        };

        let col_indices = &self.col_indices;
        let num_cols = self.num_cols;
        let obj_constant = self.obj_constant;

        let result = self.model.solve_with_control(|raw_progress| {
            progress.update_from(raw_progress, col_indices, obj_constant);

            // The caller comes first, so a stop it asked for is attributed to
            // it rather than to a deadline that passed on the same event.
            let resp = callback(&progress);
            if !resp.keep_going {
                callback_stopped = true;
                return collo_cbc::CallbackResponse::stop();
            }

            limit_stop = deadlines.check(progress.incumbent_info().is_some());
            if limit_stop.is_some() {
                return collo_cbc::CallbackResponse::stop();
            }

            let inject_incumbent = resp
                .inject_incumbent
                .as_ref()
                .map(|data| map_config_data_to_cols(data, col_indices, num_cols));

            collo_cbc::CallbackResponse {
                keep_going: true,
                inject_incumbent,
            }
        });

        let status = match result.status {
            collo_cbc::Status::Optimal => ControlledSolveStatus::Optimal,
            collo_cbc::Status::Infeasible => ControlledSolveStatus::Infeasible,
            collo_cbc::Status::Stopped => {
                let reason = if callback_stopped {
                    StopReason::Callback
                } else if let Some(reason) = limit_stop {
                    reason
                } else {
                    StopReason::Callback
                };
                ControlledSolveStatus::Stopped(reason)
            }
            collo_cbc::Status::Error => ControlledSolveStatus::Error,
        };

        let config = self.reconstruct_config(&result);
        let best_bound = finite_non_sentinel_bound(result.best_bound, self.obj_constant);

        ControlledSolveSolution {
            status,
            config,
            best_bound,
        }
    }
}

impl<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>> SolverModel<'a, V, C, P>
    for ColloCbcBuiltModel<'a, V, C, P>
{
    fn solve(self) -> Option<FeasibleConfig<'a, V, C, P>> {
        self.solve_with_time_limit(TimeLimit::none()).config
    }
}

impl<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>> TimeLimitSolverModel<'a, V, C, P>
    for ColloCbcBuiltModel<'a, V, C, P>
{
    fn solve_with_time_limit(self, time_limit: TimeLimit) -> TimeLimitSolution<'a, V, C, P> {
        match time_limit.duration() {
            Some(duration) => {
                let start = std::time::Instant::now();
                let result = self.solve_with_callback(|_| start.elapsed() < duration);
                TimeLimitSolution {
                    config: result.config,
                    time_limit_reached: result.stopped_by_callback,
                }
            }
            None => TimeLimitSolution {
                config: self.solve_with_callback(|_| true).config,
                time_limit_reached: false,
            },
        }
    }
}

impl<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>> CallbackSolverModel<'a, V, C, P>
    for ColloCbcBuiltModel<'a, V, C, P>
{
    type Progress = Progress<V>;

    fn solve_with_callback<F>(self, mut callback: F) -> CallbackSolution<'a, V, C, P>
    where
        F: FnMut(&Self::Progress) -> bool + Send,
    {
        let result = self.solve_with_time_limits_and_control(
            TimeLimit::none(),
            TimeLimit::none(),
            |progress| ControlResponse {
                keep_going: callback(progress),
                inject_incumbent: None,
            },
        );

        CallbackSolution {
            config: result.config,
            stopped_by_callback: matches!(result.status, ControlledSolveStatus::Stopped(_)),
        }
    }
}

/// Tracks the two solve deadlines: the global one (armed at construction) and
/// the incumbent one (armed on the first incumbent).
///
/// See [IncumbentTimeLimitSolverModel] for the min-composition contract.
struct SolveDeadlines {
    global_deadline: Option<std::time::Instant>,
    incumbent_duration: Option<std::time::Duration>,
    incumbent_deadline: Option<std::time::Instant>,
}

impl SolveDeadlines {
    fn new(
        time_limit: Option<std::time::Duration>,
        incumbent_time_limit: Option<std::time::Duration>,
    ) -> Self {
        SolveDeadlines {
            global_deadline: time_limit.map(|d| std::time::Instant::now() + d),
            incumbent_duration: incumbent_time_limit,
            incumbent_deadline: None,
        }
    }

    /// Call on every progress event. `Some` once a deadline has passed.
    ///
    /// The global deadline is checked first, so it wins when both have passed —
    /// that is the `min` of the two.
    fn check(&mut self, has_incumbent: bool) -> Option<StopReason> {
        let now = std::time::Instant::now();

        if self.incumbent_deadline.is_none() && has_incumbent {
            self.incumbent_deadline = self.incumbent_duration.map(|d| now + d);
        }

        if self.global_deadline.is_some_and(|d| now >= d) {
            return Some(StopReason::TimeLimit);
        }
        if self.incumbent_deadline.is_some_and(|d| now >= d) {
            return Some(StopReason::IncumbentTimeLimit);
        }

        None
    }
}

impl<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>> IncumbentTimeLimitSolverModel<'a, V, C, P>
    for ColloCbcBuiltModel<'a, V, C, P>
{
    fn solve_with_time_limits<F>(
        self,
        time_limit: TimeLimit,
        incumbent_time_limit: TimeLimit,
        mut callback: F,
    ) -> TimeLimitsSolution<'a, V, C, P>
    where
        F: FnMut(&Self::Progress) -> bool + Send,
    {
        let result =
            self.solve_with_time_limits_and_control(time_limit, incumbent_time_limit, |progress| {
                ControlResponse {
                    keep_going: callback(progress),
                    inject_incumbent: None,
                }
            });

        TimeLimitsSolution {
            config: result.config,
            stopped: match result.status {
                ControlledSolveStatus::Stopped(reason) => Some(reason),
                ControlledSolveStatus::Optimal
                | ControlledSolveStatus::Infeasible
                | ControlledSolveStatus::Error => None,
            },
        }
    }
}
