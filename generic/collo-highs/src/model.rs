//! Safe RAII wrapper around a HiGHS solver instance (`HighsModel`).

use std::ffi::{CStr, c_void};
use std::ptr;

use highs_sys::{
    HighsInt, kHighsMatrixFormatRowwise, kHighsModelStatusHighsInterrupt,
    kHighsModelStatusInfeasible, kHighsModelStatusInterrupt, kHighsModelStatusIterationLimit,
    kHighsModelStatusLoadError, kHighsModelStatusMemoryLimit, kHighsModelStatusModelEmpty,
    kHighsModelStatusModelError, kHighsModelStatusNotset, kHighsModelStatusObjectiveBound,
    kHighsModelStatusObjectiveTarget, kHighsModelStatusOptimal, kHighsModelStatusPostsolveError,
    kHighsModelStatusPresolveError, kHighsModelStatusSolutionLimit, kHighsModelStatusSolveError,
    kHighsModelStatusTimeLimit, kHighsModelStatusUnbounded, kHighsModelStatusUnboundedOrInfeasible,
    kHighsObjSenseMaximize, kHighsObjSenseMinimize, kHighsSolutionStatusFeasible,
    kHighsStatusError, kHighsVarTypeContinuous, kHighsVarTypeInteger,
};

use crate::callback::{CallbackContext, CallbackGuard, is_in_highs_callback};
use crate::error::HighsError;
use crate::types::{
    ControlResponse, CsrMip, HighsOptions, HighsProgress, HighsSolution, HighsStatus, ObjSense,
    RowBound, StopReason, VarType, sanitize_scalar,
};

const DEFAULT_MIP_HEURISTIC_EFFORT: f64 = 0.05;

/// Safe, RAII-owned handle to an in-process HiGHS MIP solver instance.
///
/// `HighsModel` is [`Send`] (an instance may be moved across threads between
/// operations) and intentionally `!Sync` (concurrent access to a single HiGHS
/// instance is not permitted).
pub struct HighsModel {
    ptr: *mut c_void,
    num_cols: usize,
    sense: ObjSense,
    obj_constant: f64,
    has_integer_vars: bool,
    empty_model_feasible: bool,
}

// SAFETY: A HiGHS instance owns independent heap state with no thread-local
// affinity and may be moved safely to another thread when exclusively owned.
// It is NOT `Sync` because raw `*mut c_void` does not implement `Sync`.
unsafe impl Send for HighsModel {}

impl Drop for HighsModel {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                highs_sys::Highs_destroy(self.ptr);
            }
            self.ptr = ptr::null_mut();
        }
    }
}

#[inline]
fn slice_ptr_or_null<T>(slice: &[T]) -> *const T {
    if slice.is_empty() {
        ptr::null()
    } else {
        slice.as_ptr()
    }
}

#[inline]
fn check_status(call: &'static str, status: HighsInt) -> Result<(), HighsError> {
    if status == kHighsStatusError {
        Err(HighsError::ApiError { call, status })
    } else {
        Ok(())
    }
}

fn set_bool_opt(ptr: *mut c_void, name: &CStr, value: bool) -> Result<(), HighsError> {
    let status =
        unsafe { highs_sys::Highs_setBoolOptionValue(ptr, name.as_ptr(), HighsInt::from(value)) };
    check_status("Highs_setBoolOptionValue", status)
}

fn set_int_opt(ptr: *mut c_void, name: &CStr, value: HighsInt) -> Result<(), HighsError> {
    let status = unsafe { highs_sys::Highs_setIntOptionValue(ptr, name.as_ptr(), value) };
    check_status("Highs_setIntOptionValue", status)
}

fn set_double_opt(ptr: *mut c_void, name: &CStr, value: f64) -> Result<(), HighsError> {
    let status = unsafe { highs_sys::Highs_setDoubleOptionValue(ptr, name.as_ptr(), value) };
    check_status("Highs_setDoubleOptionValue", status)
}

fn map_bound_to_highs(val: f64, highs_inf: f64) -> f64 {
    if val.is_infinite() {
        if val.is_sign_negative() {
            -highs_inf
        } else {
            highs_inf
        }
    } else {
        val
    }
}

fn validate_csr(mip: &CsrMip<'_>) -> Result<(HighsInt, HighsInt, HighsInt), HighsError> {
    if !mip.obj_constant.is_finite() {
        return Err(HighsError::InvalidModel(
            "objective constant must be finite".into(),
        ));
    }

    let num_cols = mip.col_cost.len();
    let num_cols_i = HighsInt::try_from(num_cols).map_err(|_| {
        HighsError::InvalidModel(format!("num_cols ({num_cols}) exceeds HighsInt::MAX"))
    })?;

    if mip.col_lower.len() != num_cols {
        return Err(HighsError::InvalidModel(format!(
            "col_lower length ({}) != num_cols ({num_cols})",
            mip.col_lower.len()
        )));
    }
    if mip.col_upper.len() != num_cols {
        return Err(HighsError::InvalidModel(format!(
            "col_upper length ({}) != num_cols ({num_cols})",
            mip.col_upper.len()
        )));
    }
    if mip.var_types.len() != num_cols {
        return Err(HighsError::InvalidModel(format!(
            "var_types length ({}) != num_cols ({num_cols})",
            mip.var_types.len()
        )));
    }

    for j in 0..num_cols {
        if !mip.col_cost[j].is_finite() {
            return Err(HighsError::InvalidModel(format!(
                "non-finite objective coefficient at column {j}"
            )));
        }
        let lb = mip.col_lower[j];
        let ub = mip.col_upper[j];
        if lb.is_nan() || ub.is_nan() {
            return Err(HighsError::InvalidModel(format!("NaN bound at column {j}")));
        }
        if lb == f64::INFINITY || ub == f64::NEG_INFINITY || lb > ub {
            return Err(HighsError::InvalidModel(format!(
                "invalid bounds [{lb}, {ub}] at column {j}"
            )));
        }
    }

    let num_rows = mip.row_bounds.len();
    let num_rows_i = HighsInt::try_from(num_rows).map_err(|_| {
        HighsError::InvalidModel(format!("num_rows ({num_rows}) exceeds HighsInt::MAX"))
    })?;

    for (i, &bound) in mip.row_bounds.iter().enumerate() {
        match bound {
            RowBound::Eq(v) | RowBound::Leq(v) | RowBound::Geq(v) => {
                if !v.is_finite() {
                    return Err(HighsError::InvalidModel(format!(
                        "non-finite RHS bound at row {i}"
                    )));
                }
            }
            RowBound::Range { lower, upper } => {
                if lower.is_nan()
                    || upper.is_nan()
                    || lower == f64::INFINITY
                    || upper == f64::NEG_INFINITY
                    || lower > upper
                {
                    return Err(HighsError::InvalidModel(format!(
                        "invalid range bounds [{lower}, {upper}] at row {i}"
                    )));
                }
            }
        }
    }

    let nnz = mip.col_indices.len();
    let nnz_i = HighsInt::try_from(nnz)
        .map_err(|_| HighsError::InvalidModel(format!("nnz ({nnz}) exceeds HighsInt::MAX")))?;
    if mip.values.len() != nnz {
        return Err(HighsError::InvalidModel(format!(
            "values length ({}) != col_indices length ({nnz})",
            mip.values.len()
        )));
    }
    if mip.row_starts.len() != num_rows + 1 {
        return Err(HighsError::InvalidModel(format!(
            "row_starts length ({}) != num_rows + 1 ({})",
            mip.row_starts.len(),
            num_rows + 1
        )));
    }
    if mip.row_starts[0] != 0 {
        return Err(HighsError::InvalidModel(format!(
            "row_starts[0] must be 0, got {}",
            mip.row_starts[0]
        )));
    }
    for i in 0..num_rows {
        if mip.row_starts[i] > mip.row_starts[i + 1] {
            return Err(HighsError::InvalidModel(format!(
                "row_starts not monotone at row {i}: {} > {}",
                mip.row_starts[i],
                mip.row_starts[i + 1]
            )));
        }
    }
    if mip.row_starts[num_rows] != nnz {
        return Err(HighsError::InvalidModel(format!(
            "row_starts[num_rows] ({}) != nnz ({nnz})",
            mip.row_starts[num_rows]
        )));
    }

    if nnz > 0 {
        let mut last_seen_row = vec![usize::MAX; num_cols];
        for row in 0..num_rows {
            let start = mip.row_starts[row];
            let end = mip.row_starts[row + 1];
            for k in start..end {
                let col = mip.col_indices[k];
                if col >= num_cols {
                    return Err(HighsError::InvalidModel(format!(
                        "row {row} references out-of-bounds column {col} (num_cols = {num_cols})"
                    )));
                }
                if last_seen_row[col] == row {
                    return Err(HighsError::InvalidModel(format!(
                        "row {row} contains duplicate entry for column {col}"
                    )));
                }
                last_seen_row[col] = row;
                if !mip.values[k].is_finite() {
                    return Err(HighsError::InvalidModel(format!(
                        "non-finite matrix value at row {row}, column {col}"
                    )));
                }
            }
        }
    }

    Ok((num_cols_i, num_rows_i, nnz_i))
}

impl HighsModel {
    /// Constructs a [`HighsModel`] from a validated CSR MIP description in a
    /// single `Highs_passMip` call.
    pub fn from_csr(mip: &CsrMip<'_>) -> Result<Self, HighsError> {
        let (num_cols_i, num_rows_i, nnz_i) = validate_csr(mip)?;
        let num_cols = mip.col_cost.len();
        let num_rows = mip.row_bounds.len();

        let ptr = unsafe { highs_sys::Highs_create() };
        if ptr.is_null() {
            return Err(HighsError::AllocationFailed);
        }

        let has_integer_vars = mip.var_types.contains(&VarType::Integer);
        let empty_model_feasible = if num_cols == 0 {
            mip.row_bounds.iter().all(|&b| match b {
                RowBound::Eq(v) => v == 0.0,
                RowBound::Leq(v) => 0.0 <= v,
                RowBound::Geq(v) => 0.0 >= v,
                RowBound::Range { lower, upper } => lower <= 0.0 && 0.0 <= upper,
            })
        } else {
            true
        };

        // Wrap in `Self` immediately so `Drop` frees `ptr` on any error path.
        let model = Self {
            ptr,
            num_cols,
            sense: mip.sense,
            obj_constant: mip.obj_constant,
            has_integer_vars,
            empty_model_feasible,
        };

        // Silence console output immediately BEFORE `Highs_passMip`, because
        // `Highs::passModel` calls `logHeader()`.
        set_bool_opt(model.ptr, c"log_to_console", false)?;
        set_bool_opt(model.ptr, c"output_flag", false)?;

        let highs_inf = unsafe { highs_sys::Highs_getInfinity(model.ptr) };

        let col_lower: Vec<f64> = mip
            .col_lower
            .iter()
            .map(|&v| map_bound_to_highs(v, highs_inf))
            .collect();
        let col_upper: Vec<f64> = mip
            .col_upper
            .iter()
            .map(|&v| map_bound_to_highs(v, highs_inf))
            .collect();

        let mut row_lower = Vec::with_capacity(num_rows);
        let mut row_upper = Vec::with_capacity(num_rows);
        for &b in mip.row_bounds {
            match b {
                RowBound::Eq(v) => {
                    row_lower.push(v);
                    row_upper.push(v);
                }
                RowBound::Leq(v) => {
                    row_lower.push(-highs_inf);
                    row_upper.push(v);
                }
                RowBound::Geq(v) => {
                    row_lower.push(v);
                    row_upper.push(highs_inf);
                }
                RowBound::Range { lower, upper } => {
                    row_lower.push(map_bound_to_highs(lower, highs_inf));
                    row_upper.push(map_bound_to_highs(upper, highs_inf));
                }
            }
        }

        let integrality: Vec<HighsInt> = mip
            .var_types
            .iter()
            .map(|&vt| match vt {
                VarType::Continuous => kHighsVarTypeContinuous,
                VarType::Integer => kHighsVarTypeInteger,
            })
            .collect();

        // HiGHS expects `a_start` of length `num_row` (appending `num_nz` internally).
        let a_start: Vec<HighsInt> = mip.row_starts[..num_rows]
            .iter()
            .map(|&s| s as HighsInt)
            .collect();
        let a_index: Vec<HighsInt> = mip.col_indices.iter().map(|&c| c as HighsInt).collect();

        let sense = match mip.sense {
            ObjSense::Minimize => kHighsObjSenseMinimize,
            ObjSense::Maximize => kHighsObjSenseMaximize,
        };

        let status = unsafe {
            highs_sys::Highs_passMip(
                model.ptr,
                num_cols_i,
                num_rows_i,
                nnz_i,
                kHighsMatrixFormatRowwise,
                sense,
                mip.obj_constant,
                slice_ptr_or_null(mip.col_cost),
                slice_ptr_or_null(&col_lower),
                slice_ptr_or_null(&col_upper),
                slice_ptr_or_null(&row_lower),
                slice_ptr_or_null(&row_upper),
                slice_ptr_or_null(&a_start),
                slice_ptr_or_null(&a_index),
                slice_ptr_or_null(mip.values),
                slice_ptr_or_null(&integrality),
            )
        };
        check_status("Highs_passMip", status)?;

        Ok(model)
    }

    /// Number of columns (variables) in the model.
    #[inline]
    pub fn num_cols(&self) -> usize {
        self.num_cols
    }

    /// Objective optimization sense.
    #[inline]
    pub fn sense(&self) -> ObjSense {
        self.sense
    }

    /// Constant offset in the objective function.
    #[inline]
    pub fn obj_constant(&self) -> f64 {
        self.obj_constant
    }

    /// Supplies a complete primal warm-start vector to HiGHS via
    /// `Highs_setSolution`.
    pub fn set_initial_solution(&mut self, col_values: &[f64]) -> Result<(), HighsError> {
        if col_values.len() != self.num_cols {
            return Err(HighsError::InvalidSolutionLength {
                expected: self.num_cols,
                actual: col_values.len(),
            });
        }
        for (col, &val) in col_values.iter().enumerate() {
            if !val.is_finite() {
                return Err(HighsError::InvalidSolutionValue { col });
            }
        }
        if self.num_cols == 0 {
            return Ok(());
        }

        // Ensure no output goes to console if HiGHS emits a header/warning here.
        set_bool_opt(self.ptr, c"log_to_console", false)?;
        let status = unsafe {
            highs_sys::Highs_setSolution(
                self.ptr,
                col_values.as_ptr(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
            )
        };
        check_status("Highs_setSolution", status)
    }

    /// Solves the model without interactive progress/log callbacks.
    pub fn solve(&mut self, options: &HighsOptions) -> Result<HighsSolution, HighsError> {
        self.solve_with_control(options, |_| {}, |_| ControlResponse::default())
    }

    /// Solves the model while streaming log lines to `on_log` and MIP progress
    /// / interruption / live-injection control to `on_progress`.
    pub fn solve_with_control<FLog, FProgress>(
        &mut self,
        options: &HighsOptions,
        mut on_log: FLog,
        mut on_progress: FProgress,
    ) -> Result<HighsSolution, HighsError>
    where
        FLog: FnMut(&str) + Send,
        FProgress: FnMut(&HighsProgress) -> ControlResponse + Send,
    {
        self.apply_options(options)?;

        let zero_status = unsafe { highs_sys::Highs_zeroAllClocks(self.ptr) };
        check_status("Highs_zeroAllClocks", zero_status)?;

        // Heap-box `CallbackContext` so its address is stable and outlives
        // `CallbackGuard`. Derive the raw pointer from a shared reference
        // (`CallbackContext` uses internal `Mutex` mutability) to keep aliasing
        // strictly sound across threads.
        let ctx = Box::new(CallbackContext::new(
            self.num_cols,
            &mut on_log,
            &mut on_progress,
        ));
        let ctx_ptr = ptr::from_ref(&*ctx).cast_mut();

        // SAFETY: `self.ptr` is exclusively owned by `&mut self`, and `ctx` is
        // heap-boxed and declared before `guard` so it strictly outlives `guard`.
        let guard = unsafe { CallbackGuard::install(self.ptr, ctx_ptr, !options.disable_logging) }?;
        // Enable `output_flag` only after `CallbackGuard` is installed; `guard`'s
        // `Drop` unconditionally resets `output_flag = false` on every exit path.
        set_bool_opt(self.ptr, c"output_flag", !options.disable_logging)?;
        let run_status = unsafe { highs_sys::Highs_run(self.ptr) };
        drop(guard);

        let mut inner = ctx.into_inner();
        if let Some(payload) = inner.panic_payload.take() {
            std::panic::resume_unwind(payload);
        }

        // Flush any remaining partial log line safely outside FFI.
        inner.flush_logs();

        check_status("Highs_run", run_status)?;

        self.extract_solution(inner.injected_incumbents)
    }

    fn apply_options(&mut self, options: &HighsOptions) -> Result<(), HighsError> {
        let highs_inf = unsafe { highs_sys::Highs_getInfinity(self.ptr) };

        let time_limit = match options.time_limit_secs {
            Some(secs) => {
                if !secs.is_finite() || secs < 0.0 {
                    return Err(HighsError::InvalidOption {
                        name: "time_limit_secs",
                        detail: format!("must be finite and >= 0.0, got {secs}"),
                    });
                }
                secs
            }
            None => highs_inf,
        };

        let threads: HighsInt = match options.threads {
            Some(0) => {
                return Err(HighsError::InvalidOption {
                    name: "threads",
                    detail: "must be >= 1".into(),
                });
            }
            Some(t) => HighsInt::try_from(t).map_err(|_| HighsError::InvalidOption {
                name: "threads",
                detail: format!("value {t} exceeds HighsInt::MAX"),
            })?,
            None => 0,
        };

        let random_seed: HighsInt = match options.random_seed {
            Some(s) if s < 0 => {
                return Err(HighsError::InvalidOption {
                    name: "random_seed",
                    detail: format!("must be >= 0, got {s}"),
                });
            }
            Some(s) => HighsInt::from(s),
            None => 0,
        };

        let heuristic_effort = if options.disable_heuristics {
            0.0
        } else {
            DEFAULT_MIP_HEURISTIC_EFFORT
        };

        // HiGHS maintains a thread-local task scheduler shared across models solved on
        // the same thread, and rejects `Highs_run` if a subsequent solve requests a
        // different nonzero `threads` count without resetting the scheduler first.
        if threads > 0 {
            let active_threads = unsafe { highs_sys::Highs_getThreadSchedulerNumThreads() };
            if active_threads > 0 && active_threads != threads {
                if is_in_highs_callback() {
                    return Err(HighsError::InvalidOption {
                        name: "threads",
                        detail:
                            "cannot reset HiGHS thread scheduler from inside an active HiGHS callback"
                                .to_string(),
                    });
                }
                unsafe { highs_sys::Highs_resetThreadScheduler(1) };
            }
        }

        // Always disable console stdout output and keep `output_flag = false`
        // until `CallbackGuard` is installed.
        set_bool_opt(self.ptr, c"log_to_console", false)?;
        set_bool_opt(self.ptr, c"output_flag", false)?;
        set_double_opt(self.ptr, c"mip_heuristic_effort", heuristic_effort)?;
        set_double_opt(self.ptr, c"time_limit", time_limit)?;
        set_int_opt(self.ptr, c"threads", threads)?;
        set_int_opt(self.ptr, c"random_seed", random_seed)?;

        Ok(())
    }

    fn extract_solution(&self, injected_incumbents: u64) -> Result<HighsSolution, HighsError> {
        let raw_status = unsafe { highs_sys::Highs_getModelStatus(self.ptr) };

        // HiGHS returns `kHighsModelStatusModelEmpty` immediately for 0-column
        // models without populating solution/info or checking 0-column rows.
        if raw_status == kHighsModelStatusModelEmpty {
            if self.empty_model_feasible {
                let obj = sanitize_scalar(self.obj_constant);
                return Ok(HighsSolution {
                    status: HighsStatus::Optimal,
                    solution: Some(Vec::new()),
                    obj_value: obj,
                    best_bound: obj,
                    node_count: 0,
                    injected_incumbents,
                });
            } else {
                return Ok(HighsSolution {
                    status: HighsStatus::Infeasible,
                    solution: None,
                    obj_value: None,
                    best_bound: None,
                    node_count: 0,
                    injected_incumbents,
                });
            }
        }

        let status = map_model_status(raw_status);

        let mut primal_status: HighsInt = 0;
        let ps_ret = unsafe {
            highs_sys::Highs_getIntInfoValue(
                self.ptr,
                c"primal_solution_status".as_ptr(),
                &mut primal_status,
            )
        };
        let has_feasible_primal =
            ps_ret != kHighsStatusError && primal_status == kHighsSolutionStatusFeasible;

        let solution = if has_feasible_primal {
            if self.num_cols == 0 {
                Some(Vec::new())
            } else {
                let mut col_values = vec![0.0_f64; self.num_cols];
                let sol_ret = unsafe {
                    highs_sys::Highs_getSolution(
                        self.ptr,
                        col_values.as_mut_ptr(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                    )
                };
                check_status("Highs_getSolution", sol_ret)?;
                Some(col_values)
            }
        } else {
            None
        };

        let obj_value = if has_feasible_primal {
            let raw_obj = unsafe { highs_sys::Highs_getObjectiveValue(self.ptr) };
            sanitize_scalar(raw_obj)
        } else {
            None
        };

        let mut raw_nodes: i64 = 0;
        let nodes_ret = unsafe {
            highs_sys::Highs_getInt64InfoValue(self.ptr, c"mip_node_count".as_ptr(), &mut raw_nodes)
        };
        let node_count = if nodes_ret != kHighsStatusError {
            u64::try_from(raw_nodes).unwrap_or(0)
        } else {
            0
        };

        let best_bound = if status == HighsStatus::Infeasible {
            // Never report a finite LP relaxation bound on an infeasible model.
            None
        } else if self.has_integer_vars {
            let mut raw_dual = f64::NAN;
            let dual_ret = unsafe {
                highs_sys::Highs_getDoubleInfoValue(
                    self.ptr,
                    c"mip_dual_bound".as_ptr(),
                    &mut raw_dual,
                )
            };
            let mip_bound = if dual_ret != kHighsStatusError {
                sanitize_scalar(raw_dual)
            } else {
                None
            };
            if mip_bound.is_some() {
                mip_bound
            } else if status == HighsStatus::Optimal {
                obj_value
            } else {
                None
            }
        } else if status == HighsStatus::Optimal {
            // Pure LP: `mip_dual_bound` is not populated by the LP solver, and
            // strong duality guarantees `best_bound == obj_value` at optimality.
            obj_value
        } else {
            None
        };

        Ok(HighsSolution {
            status,
            solution,
            obj_value,
            best_bound,
            node_count,
            injected_incumbents,
        })
    }
}

fn map_model_status(raw: HighsInt) -> HighsStatus {
    match raw {
        x if x == kHighsModelStatusOptimal => HighsStatus::Optimal,
        x if x == kHighsModelStatusInfeasible => HighsStatus::Infeasible,
        x if x == kHighsModelStatusInterrupt || x == kHighsModelStatusHighsInterrupt => {
            HighsStatus::Stopped(StopReason::UserInterrupt)
        }
        x if x == kHighsModelStatusTimeLimit => HighsStatus::Stopped(StopReason::TimeLimit),
        x if x == kHighsModelStatusIterationLimit => {
            HighsStatus::Stopped(StopReason::IterationLimit)
        }
        x if x == kHighsModelStatusSolutionLimit => HighsStatus::Stopped(StopReason::SolutionLimit),
        x if x == kHighsModelStatusMemoryLimit => HighsStatus::Stopped(StopReason::MemoryLimit),
        x if x == kHighsModelStatusObjectiveBound => {
            HighsStatus::Stopped(StopReason::ObjectiveBound)
        }
        x if x == kHighsModelStatusObjectiveTarget => {
            HighsStatus::Stopped(StopReason::ObjectiveTarget)
        }
        x if x == kHighsModelStatusUnbounded => HighsStatus::Stopped(StopReason::Unbounded),
        x if x == kHighsModelStatusUnboundedOrInfeasible => {
            HighsStatus::Stopped(StopReason::UnboundedOrInfeasible)
        }
        x if x == kHighsModelStatusNotset
            || x == kHighsModelStatusLoadError
            || x == kHighsModelStatusModelError
            || x == kHighsModelStatusPresolveError
            || x == kHighsModelStatusSolveError
            || x == kHighsModelStatusPostsolveError =>
        {
            HighsStatus::Error
        }
        other => HighsStatus::Stopped(StopReason::Other(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highs_model_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<HighsModel>();
    }

    #[test]
    fn csr_validation_rejects_malformed_models() {
        let base = CsrMip {
            sense: ObjSense::Minimize,
            obj_constant: 0.0,
            col_cost: &[1.0, 2.0],
            col_lower: &[0.0, 0.0],
            col_upper: &[1.0, 1.0],
            var_types: &[VarType::Integer, VarType::Integer],
            row_bounds: &[RowBound::Leq(1.0)],
            row_starts: &[0, 2],
            col_indices: &[0, 1],
            values: &[1.0, 1.0],
        };

        // Non-finite objective constant
        assert!(matches!(
            HighsModel::from_csr(&CsrMip {
                obj_constant: f64::NAN,
                ..base
            }),
            Err(HighsError::InvalidModel(_))
        ));

        // Mismatched column slice lengths
        assert!(matches!(
            HighsModel::from_csr(&CsrMip {
                col_lower: &[0.0],
                ..base
            }),
            Err(HighsError::InvalidModel(_))
        ));

        // Inverted column bounds
        assert!(matches!(
            HighsModel::from_csr(&CsrMip {
                col_lower: &[2.0, 0.0],
                ..base
            }),
            Err(HighsError::InvalidModel(_))
        ));

        // NaN column cost
        assert!(matches!(
            HighsModel::from_csr(&CsrMip {
                col_cost: &[f64::INFINITY, 2.0],
                ..base
            }),
            Err(HighsError::InvalidModel(_))
        ));

        // Invalid range row bound
        assert!(matches!(
            HighsModel::from_csr(&CsrMip {
                row_bounds: &[RowBound::Range {
                    lower: 5.0,
                    upper: 2.0,
                }],
                ..base
            }),
            Err(HighsError::InvalidModel(_))
        ));

        // Wrong row_starts length
        assert!(matches!(
            HighsModel::from_csr(&CsrMip {
                row_starts: &[0],
                ..base
            }),
            Err(HighsError::InvalidModel(_))
        ));

        // Non-zero row_starts[0]
        assert!(matches!(
            HighsModel::from_csr(&CsrMip {
                row_starts: &[1, 2],
                ..base
            }),
            Err(HighsError::InvalidModel(_))
        ));

        // Non-monotone row_starts
        assert!(matches!(
            HighsModel::from_csr(&CsrMip {
                row_bounds: &[RowBound::Leq(1.0), RowBound::Leq(1.0)],
                row_starts: &[0, 2, 1],
                ..base
            }),
            Err(HighsError::InvalidModel(_))
        ));

        // row_starts last != nnz
        assert!(matches!(
            HighsModel::from_csr(&CsrMip {
                row_starts: &[0, 1],
                ..base
            }),
            Err(HighsError::InvalidModel(_))
        ));

        // Out-of-bounds column index
        assert!(matches!(
            HighsModel::from_csr(&CsrMip {
                col_indices: &[0, 2],
                ..base
            }),
            Err(HighsError::InvalidModel(_))
        ));

        // Duplicate column index in same row
        assert!(matches!(
            HighsModel::from_csr(&CsrMip {
                col_indices: &[1, 1],
                ..base
            }),
            Err(HighsError::InvalidModel(_))
        ));

        // Non-finite matrix value
        assert!(matches!(
            HighsModel::from_csr(&CsrMip {
                values: &[1.0, f64::NAN],
                ..base
            }),
            Err(HighsError::InvalidModel(_))
        ));
    }

    #[test]
    fn invalid_options_and_initial_solution_are_rejected() {
        let mip = CsrMip {
            sense: ObjSense::Minimize,
            obj_constant: 0.0,
            col_cost: &[1.0],
            col_lower: &[0.0],
            col_upper: &[1.0],
            var_types: &[VarType::Integer],
            row_bounds: &[],
            row_starts: &[0],
            col_indices: &[],
            values: &[],
        };
        let mut model = HighsModel::from_csr(&mip).expect("valid model");

        assert!(matches!(
            model.solve(&HighsOptions {
                time_limit_secs: Some(-1.0),
                ..Default::default()
            }),
            Err(HighsError::InvalidOption {
                name: "time_limit_secs",
                ..
            })
        ));
        assert!(matches!(
            model.solve(&HighsOptions {
                time_limit_secs: Some(f64::NAN),
                ..Default::default()
            }),
            Err(HighsError::InvalidOption {
                name: "time_limit_secs",
                ..
            })
        ));
        assert!(matches!(
            model.solve(&HighsOptions {
                threads: Some(0),
                ..Default::default()
            }),
            Err(HighsError::InvalidOption {
                name: "threads",
                ..
            })
        ));
        assert!(matches!(
            model.solve(&HighsOptions {
                random_seed: Some(-5),
                ..Default::default()
            }),
            Err(HighsError::InvalidOption {
                name: "random_seed",
                ..
            })
        ));

        assert!(matches!(
            model.set_initial_solution(&[0.0, 1.0]),
            Err(HighsError::InvalidSolutionLength {
                expected: 1,
                actual: 2
            })
        ));
        assert!(matches!(
            model.set_initial_solution(&[f64::NAN]),
            Err(HighsError::InvalidSolutionValue { col: 0 })
        ));
    }

    #[test]
    fn empty_and_zero_nnz_models_solve_cleanly() {
        // 0 cols, 0 rows, with objective offset
        let empty = CsrMip {
            sense: ObjSense::Minimize,
            obj_constant: 7.5,
            col_cost: &[],
            col_lower: &[],
            col_upper: &[],
            var_types: &[],
            row_bounds: &[],
            row_starts: &[0],
            col_indices: &[],
            values: &[],
        };
        let mut model = HighsModel::from_csr(&empty).expect("valid empty model");
        assert_eq!(model.num_cols(), 0);
        assert_eq!(model.sense(), ObjSense::Minimize);
        assert_eq!(model.obj_constant(), 7.5);
        model.set_initial_solution(&[]).expect("empty warm start");
        let sol = model.solve(&HighsOptions::default()).expect("solve empty");
        assert_eq!(sol.status, HighsStatus::Optimal);
        assert_eq!(sol.solution.as_deref(), Some(&[][..]));
        assert_eq!(sol.obj_value, Some(7.5));
        assert_eq!(sol.best_bound, Some(7.5));

        // 0 cols with violated row 0 >= 1 -> Infeasible
        let empty_infeas = CsrMip {
            row_bounds: &[RowBound::Geq(1.0)],
            row_starts: &[0, 0],
            ..empty
        };
        let mut model_inf = HighsModel::from_csr(&empty_infeas).expect("valid 0-col infeas");
        let sol_inf = model_inf
            .solve(&HighsOptions::default())
            .expect("solve 0-col infeas");
        assert_eq!(sol_inf.status, HighsStatus::Infeasible);
        assert!(sol_inf.solution.is_none());

        // 2 integer cols, 1 empty row (0 nnz)
        let zero_nnz = CsrMip {
            sense: ObjSense::Minimize,
            obj_constant: 3.0,
            col_cost: &[2.0, -5.0],
            col_lower: &[0.0, 0.0],
            col_upper: &[1.0, 1.0],
            var_types: &[VarType::Integer, VarType::Integer],
            row_bounds: &[RowBound::Leq(1.0)],
            row_starts: &[0, 0],
            col_indices: &[],
            values: &[],
        };
        let mut model_znz = HighsModel::from_csr(&zero_nnz).expect("valid zero-nnz model");
        let sol_znz = model_znz
            .solve(&HighsOptions::default())
            .expect("solve zero-nnz");
        assert_eq!(sol_znz.status, HighsStatus::Optimal);
        assert_eq!(sol_znz.solution.as_deref(), Some(&[0.0, 1.0][..]));
        assert!((sol_znz.obj_value.unwrap() - (-2.0)).abs() < 1e-9);
        assert!((sol_znz.best_bound.unwrap() - (-2.0)).abs() < 1e-9);
    }
}
