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
use crate::{
    ConfigData, FeasibleConfig, LinExpr, ObjectiveSense, Problem, UsableData, linexpr::EqSymbol,
};
use collomatique_time::TimeLimit;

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

fn eval_objective_from_cols<V: UsableData>(
    func: &LinExpr<V>,
    col_indices: &HashMap<V, usize>,
    solution: &[f64],
) -> f64 {
    let mut sum = func.get_constant();
    for (var, coef) in func.coefficients() {
        if let Some(&col) = col_indices.get(var) {
            sum += coef * solution[col];
        }
    }
    sum
}

fn status_forbids_primal(status: collo_highs::HighsStatus) -> bool {
    matches!(
        status,
        collo_highs::HighsStatus::Infeasible
            | collo_highs::HighsStatus::Error
            | collo_highs::HighsStatus::Stopped(
                collo_highs::StopReason::MemoryLimit
                    | collo_highs::StopReason::Unbounded
                    | collo_highs::StopReason::UnboundedOrInfeasible
                    | collo_highs::StopReason::Other(_)
            )
    )
}

fn map_highs_status(
    status: collo_highs::HighsStatus,
    callback_stopped: bool,
    limit_stop: Option<StopReason>,
) -> ControlledSolveStatus {
    match status {
        collo_highs::HighsStatus::Optimal => ControlledSolveStatus::Optimal,
        collo_highs::HighsStatus::Infeasible => ControlledSolveStatus::Infeasible,
        collo_highs::HighsStatus::Stopped(collo_highs::StopReason::TimeLimit) => {
            ControlledSolveStatus::Stopped(StopReason::TimeLimit)
        }
        collo_highs::HighsStatus::Stopped(collo_highs::StopReason::UserInterrupt) => {
            let reason = if callback_stopped {
                StopReason::Callback
            } else {
                limit_stop.unwrap_or(StopReason::Callback)
            };
            ControlledSolveStatus::Stopped(reason)
        }
        collo_highs::HighsStatus::Stopped(
            collo_highs::StopReason::IterationLimit
            | collo_highs::StopReason::SolutionLimit
            | collo_highs::StopReason::ObjectiveBound
            | collo_highs::StopReason::ObjectiveTarget,
        ) => ControlledSolveStatus::Stopped(StopReason::Callback),
        collo_highs::HighsStatus::Stopped(
            collo_highs::StopReason::MemoryLimit
            | collo_highs::StopReason::Unbounded
            | collo_highs::StopReason::UnboundedOrInfeasible
            | collo_highs::StopReason::Other(_),
        )
        | collo_highs::HighsStatus::Error => ControlledSolveStatus::Error,
    }
}

#[derive(Debug, Clone)]
pub struct ColloHighsSolver {
    disable_logging: bool,
    disable_heuristics: bool,
    threads: Option<usize>,
}

enum BuiltModelState {
    Ready(collo_highs::HighsModel),
    TriviallyInfeasible,
    BuildError,
}

pub struct ColloHighsBuiltModel<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>> {
    state: BuiltModelState,
    col_indices: HashMap<V, usize>,
    num_cols: usize,
    disable_logging: bool,
    disable_heuristics: bool,
    threads: Option<usize>,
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
    fn initial(sense: ObjectiveSense) -> Self {
        let best_bound = match sense {
            ObjectiveSense::Minimize => -f64::INFINITY,
            ObjectiveSense::Maximize => f64::INFINITY,
        };
        Self {
            best_objective: None,
            best_bound,
            nodes: 0,
            solutions: 0,
            incumbent: None,
            incumbent_config: None,
            incumbent_is_fresh: false,
        }
    }

    /// Folds one raw HiGHS progress event into the carried state.
    ///
    /// Note: `collo-highs` already includes `obj_constant` in `raw.dual_bound`
    /// and `raw.primal_bound`, so it must NOT be added again here.
    fn update_from(
        &mut self,
        raw: &collo_highs::HighsProgress,
        col_indices: &HashMap<V, usize>,
        obj_func: &LinExpr<V>,
    ) {
        self.incumbent_is_fresh = false;

        if let Some(bound) = raw.dual_bound {
            self.best_bound = bound;
        }
        self.nodes = raw.node_count;

        if raw.incumbent_is_fresh
            && let Some(solution) = &raw.solution
        {
            let obj = raw
                .primal_bound
                .unwrap_or_else(|| eval_objective_from_cols(obj_func, col_indices, solution));
            self.solutions += 1;
            self.best_objective = Some(obj);
            self.incumbent = Some(IncumbentInfo {
                objective: obj,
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

impl Default for ColloHighsSolver {
    fn default() -> Self {
        ColloHighsSolver::new()
    }
}

impl ColloHighsSolver {
    pub fn new() -> Self {
        ColloHighsSolver {
            disable_logging: true,
            disable_heuristics: false,
            threads: Some(1),
        }
    }

    pub fn with_disable_logging(disable_logging: bool) -> Self {
        ColloHighsSolver {
            disable_logging,
            disable_heuristics: false,
            threads: Some(1),
        }
    }

    /// Disable HiGHS's built-in MIP primal heuristics (`mip_heuristic_effort = 0.0`)
    /// while keeping presolve, cutting planes, branch-and-cut, and live incumbent
    /// injection active.
    pub fn with_disable_heuristics(mut self, disable_heuristics: bool) -> Self {
        self.disable_heuristics = disable_heuristics;
        self
    }

    /// Configure the number of HiGHS solver threads (`None` = HiGHS automatic
    /// default, `Some(n)` = `n` threads; defaults to `Some(1)`).
    pub fn with_threads(mut self, threads: Option<usize>) -> Self {
        self.threads = threads;
        self
    }

    fn build_model_internal<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>>(
        &self,
        problem: &'a Problem<V, C, P>,
        hint: Option<&ConfigData<V>>,
    ) -> ColloHighsBuiltModel<'a, V, C, P> {
        let variables = problem.get_variables();
        let constraints = problem.get_constraints();
        let objective = problem.get_objective();

        let var_order: Vec<V> = variables.keys().cloned().collect();
        let col_indices: HashMap<V, usize> = var_order
            .iter()
            .enumerate()
            .map(|(i, v)| (v.clone(), i))
            .collect();

        let num_cols = var_order.len();
        let obj_constant = objective.get_function().get_constant();

        let mut col_lower = Vec::with_capacity(num_cols);
        let mut col_upper = Vec::with_capacity(num_cols);
        let mut var_types = Vec::with_capacity(num_cols);
        let mut has_nan_bound = false;
        let mut trivially_infeasible = false;

        for var in &var_order {
            let desc = &variables[var];
            let lb = desc.get_min().unwrap_or(-f64::INFINITY);
            let ub = desc.get_max().unwrap_or(f64::INFINITY);
            if lb.is_nan() || ub.is_nan() {
                has_nan_bound = true;
            } else if lb > ub || lb == f64::INFINITY || ub == f64::NEG_INFINITY {
                trivially_infeasible = true;
            }
            col_lower.push(lb);
            col_upper.push(ub);
            var_types.push(if desc.is_integer() {
                collo_highs::VarType::Integer
            } else {
                collo_highs::VarType::Continuous
            });
        }

        let state = if has_nan_bound {
            BuiltModelState::BuildError
        } else if trivially_infeasible {
            BuiltModelState::TriviallyInfeasible
        } else {
            let mut col_cost = vec![0.0f64; num_cols];
            for (var, coef) in objective.get_function().coefficients() {
                col_cost[col_indices[var]] = coef;
            }

            let sense = match objective.get_sense() {
                ObjectiveSense::Minimize => collo_highs::ObjSense::Minimize,
                ObjectiveSense::Maximize => collo_highs::ObjSense::Maximize,
            };

            let num_rows = constraints.len();
            let mut row_bounds = Vec::with_capacity(num_rows);
            let mut row_starts = Vec::with_capacity(num_rows + 1);
            let mut csr_col_indices = Vec::new();
            let mut csr_values = Vec::new();

            for (constraint, _desc) in constraints {
                row_starts.push(csr_col_indices.len());
                let raw_c = constraint.get_constant();
                let rhs = if raw_c == 0.0 { 0.0 } else { -raw_c };
                match constraint.get_symbol() {
                    EqSymbol::Equals => row_bounds.push(collo_highs::RowBound::Eq(rhs)),
                    EqSymbol::LessThan => row_bounds.push(collo_highs::RowBound::Leq(rhs)),
                }
                for (var, coef) in constraint.coefficients() {
                    if coef == 0.0 {
                        continue;
                    }
                    csr_col_indices.push(col_indices[var]);
                    csr_values.push(coef);
                }
            }
            row_starts.push(csr_col_indices.len());

            let csr = collo_highs::CsrMip {
                sense,
                obj_constant,
                col_cost: &col_cost,
                col_lower: &col_lower,
                col_upper: &col_upper,
                var_types: &var_types,
                row_bounds: &row_bounds,
                row_starts: &row_starts,
                col_indices: &csr_col_indices,
                values: &csr_values,
            };

            match collo_highs::HighsModel::from_csr(&csr) {
                Ok(mut model) => {
                    if let Some(hint) = hint {
                        let values = map_config_data_to_cols(hint, &col_indices, num_cols);
                        if values.iter().all(|v| v.is_finite()) {
                            let _ = model.set_initial_solution(&values);
                        }
                    }
                    BuiltModelState::Ready(model)
                }
                Err(_) => BuiltModelState::BuildError,
            }
        };

        ColloHighsBuiltModel {
            state,
            col_indices,
            num_cols,
            disable_logging: self.disable_logging,
            disable_heuristics: self.disable_heuristics,
            threads: self.threads,
            problem,
        }
    }
}

impl<V: UsableData, C: UsableData, P: ProblemRepr<V>> Solver<V, C, P> for ColloHighsSolver {
    type Model<'a>
        = ColloHighsBuiltModel<'a, V, C, P>
    where
        V: 'a,
        C: 'a,
        P: 'a;

    fn build_model<'a>(&self, problem: &'a Problem<V, C, P>) -> Self::Model<'a> {
        self.build_model_internal(problem, None)
    }
}

impl<V: UsableData, C: UsableData, P: ProblemRepr<V>> WarmSolver<V, C, P> for ColloHighsSolver {
    fn build_warm_model<'a>(
        &self,
        problem: &'a Problem<V, C, P>,
        hint: &ConfigData<V>,
    ) -> Self::Model<'a> {
        self.build_model_internal(problem, Some(hint))
    }
}

impl<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>> ColloHighsBuiltModel<'a, V, C, P> {
    fn highs_options(&self, time_limit_secs: Option<f64>) -> collo_highs::HighsOptions {
        collo_highs::HighsOptions {
            time_limit_secs,
            threads: self.threads,
            disable_heuristics: self.disable_heuristics,
            disable_logging: self.disable_logging,
            random_seed: None,
        }
    }

    fn reconstruct_config(
        &self,
        result: &collo_highs::HighsSolution,
    ) -> Option<FeasibleConfig<'a, V, C, P>> {
        if status_forbids_primal(result.status) {
            return None;
        }

        let solution = result.solution.as_ref()?;

        let config_data = ConfigData::new().set_iter(
            self.col_indices
                .iter()
                .map(|(var, &col)| (var.clone(), solution[col])),
        );

        let config = match self.problem.build_config(config_data) {
            Ok(c) => c,
            Err(check) => {
                if result.status == collo_highs::HighsStatus::Optimal {
                    panic!(
                        "HiGHS reported optimal but build_config failed. \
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

        if !config.is_feasible() && result.status == collo_highs::HighsStatus::Optimal {
            let violated_count = config.blame().len();
            panic!(
                "HiGHS reported optimal solution but {violated_count} constraint(s) violated. \
                 This indicates a numerical tolerance mismatch (TOLERANCE = {}).",
                crate::TOLERANCE
            );
        }

        config.into_feasible()
    }

    /// Solve the model with both time limits (native HiGHS `time_limit_secs`
    /// plus cooperative `SolveDeadlines` for `incumbent_time_limit`) and a
    /// control callback that can stop the search or live-inject an external
    /// incumbent (remapped through `self.col_indices` into HiGHS's column order).
    ///
    /// Preserves HiGHS's exact terminal status (`Optimal`, `Infeasible`,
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
        F: FnMut(&Progress<V>) -> ControlResponse<V> + Send,
    {
        let options = self.highs_options(time_limit.duration().map(|d| d.as_secs_f64()));

        let mut deadlines =
            SolveDeadlines::new(time_limit.duration(), incumbent_time_limit.duration());
        let mut limit_stop = None;
        let mut callback_stopped = false;
        let mut progress = Progress::initial(self.problem.get_objective().get_sense());

        let result = {
            let Self {
                state,
                col_indices,
                num_cols,
                disable_logging,
                problem,
                ..
            } = &mut self;

            let model = match state {
                BuiltModelState::Ready(model) => model,
                BuiltModelState::TriviallyInfeasible => {
                    return ControlledSolveSolution {
                        status: ControlledSolveStatus::Infeasible,
                        config: None,
                        best_bound: None,
                    };
                }
                BuiltModelState::BuildError => {
                    return ControlledSolveSolution {
                        status: ControlledSolveStatus::Error,
                        config: None,
                        best_bound: None,
                    };
                }
            };

            let col_indices = &*col_indices;
            let num_cols = *num_cols;
            let disable_logging = *disable_logging;
            let obj_func = problem.get_objective().get_function();

            match model.solve_with_control(
                &options,
                move |line| {
                    if !disable_logging {
                        println!("{line}");
                    }
                },
                |raw_progress| {
                    if callback_stopped || limit_stop.is_some() {
                        return collo_highs::ControlResponse {
                            stop: true,
                            inject_incumbent: None,
                        };
                    }

                    progress.update_from(raw_progress, col_indices, obj_func);

                    // The caller comes first, so a stop it asked for is attributed to
                    // it rather than to a deadline that passed on the same event.
                    let resp = callback(&progress);
                    if !resp.keep_going {
                        callback_stopped = true;
                        return collo_highs::ControlResponse {
                            stop: true,
                            inject_incumbent: None,
                        };
                    }

                    limit_stop = deadlines.check(progress.incumbent_info().is_some());
                    if limit_stop.is_some() {
                        return collo_highs::ControlResponse {
                            stop: true,
                            inject_incumbent: None,
                        };
                    }

                    // Forward `inject_incumbent` on EVERY `ProgressKind` (do NOT gate
                    // on `UserSolutionQuery`): `collo-highs` buffers it in
                    // `pending_injection` and submits it at the next `UserSolutionQuery`.
                    let inject_incumbent = resp.inject_incumbent.as_ref().and_then(|data| {
                        let cols = map_config_data_to_cols(data, col_indices, num_cols);
                        cols.iter().all(|v| v.is_finite()).then_some(cols)
                    });

                    collo_highs::ControlResponse {
                        stop: false,
                        inject_incumbent,
                    }
                },
            ) {
                Ok(sol) => sol,
                Err(_) => {
                    return ControlledSolveSolution {
                        status: ControlledSolveStatus::Error,
                        config: None,
                        best_bound: None,
                    };
                }
            }
        };

        let status = map_highs_status(result.status, callback_stopped, limit_stop);
        let config = self.reconstruct_config(&result);
        let best_bound = if status_forbids_primal(result.status) {
            None
        } else {
            result.best_bound
        };

        ControlledSolveSolution {
            status,
            config,
            best_bound,
        }
    }
}

impl<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>> SolverModel<'a, V, C, P>
    for ColloHighsBuiltModel<'a, V, C, P>
{
    fn solve(self) -> Option<FeasibleConfig<'a, V, C, P>> {
        self.solve_with_time_limit(TimeLimit::none()).config
    }
}

impl<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>> TimeLimitSolverModel<'a, V, C, P>
    for ColloHighsBuiltModel<'a, V, C, P>
{
    fn solve_with_time_limit(mut self, time_limit: TimeLimit) -> TimeLimitSolution<'a, V, C, P> {
        let options = self.highs_options(time_limit.duration().map(|d| d.as_secs_f64()));
        let disable_logging = self.disable_logging;

        let result = match &mut self.state {
            BuiltModelState::Ready(model) => {
                let res = if disable_logging {
                    model.solve(&options)
                } else {
                    model.solve_with_control(
                        &options,
                        |line| println!("{line}"),
                        |_| collo_highs::ControlResponse::default(),
                    )
                };
                match res {
                    Ok(sol) => sol,
                    Err(_) => {
                        return TimeLimitSolution {
                            config: None,
                            time_limit_reached: false,
                        };
                    }
                }
            }
            BuiltModelState::TriviallyInfeasible | BuiltModelState::BuildError => {
                return TimeLimitSolution {
                    config: None,
                    time_limit_reached: false,
                };
            }
        };

        let time_limit_reached = matches!(
            result.status,
            collo_highs::HighsStatus::Stopped(collo_highs::StopReason::TimeLimit)
        );
        let config = self.reconstruct_config(&result);
        TimeLimitSolution {
            config,
            time_limit_reached,
        }
    }
}

impl<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>> CallbackSolverModel<'a, V, C, P>
    for ColloHighsBuiltModel<'a, V, C, P>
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
    for ColloHighsBuiltModel<'a, V, C, P>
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
