//! Running an in-process cooperative IR + HiGHS solve, as a script drives it
//!
//! What lives here is everything about *running* a solve rather than about the
//! document a solve recomputes: the preflight warnings a `SolverOptions` is
//! checked for, the terminal status vocabulary, live progress snapshots, the
//! finished outcome, and `SolveRun` — the handle on an in-process cooperative
//! worker thread running the IR heuristic portfolio alongside HiGHS.
//!
//! The options dataclass itself lives in `data.py` / `data.rs`, and the entry
//! point that starts a run is `ColloscopeModel::solve` in `model.rs`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pyo3::prelude::*;
use pyo3::types::PyTuple;

use collomatique_constraints_colloscopes::{
    CooperativeEvent, EngineExe, available_cpus, decode_ir_solution,
    solve_configured_ir_cooperative_with_telemetry,
};
use collomatique_ir_solver::{
    CancelToken, IncumbentSolution, IrSolverEvent, SolveOutcome as IrSolveOutcome,
    SolveStatus as IrSolveStatus,
};
use collomatique_ui_text::solver::{
    SolveVerdict as UiSolveVerdict, SolverWarning as UiSolverWarning,
};

use crate::data::ParsedSolverOptions;
use crate::errors::SolveError;
use crate::model::ModelSnapshot;

/// Absolute magnitude cutoff above which exact-solver dual bounds are treated as
/// sentinel/absent values.
const BOUND_SENTINEL_LIMIT: f64 = 1e30;

/// Filter out non-finite or sentinel exact-solver bounds (`|b| >= 1e30`).
#[inline]
fn valid_bound(bound: Option<f64>) -> Option<f64> {
    bound.filter(|v| v.is_finite() && v.abs() < BOUND_SENTINEL_LIMIT)
}

/// Generate a fresh non-deterministic seed when `SolverOptions.seed` is `None`.
fn fresh_fallback_seed() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    // SplitMix64 mixing so consecutive calls within the same clock tick get distinct seeds.
    let mut x = nanos ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    let mixed = x ^ (x >> 31);
    if mixed == 0 { 1 } else { mixed }
}

/// A non-blocking configuration warning for `SolverOptions`
///
/// The three warnings are class attributes — e.g.
/// `clm.SolverWarning.EXCEEDS_AVAILABLE_CPUS`. `str()` returns the exact French
/// sentence from `collomatique-ui-text` shared with the GTK4 configuration
/// dialog.
///
/// A warning is a remark, never a refusal: options that warn still run
/// (whereas `heuristic_threads=0, highs_threads=0` is refused outright with
/// `ValueError`).
#[pyclass(module = "collomatique", frozen, eq, hash, skip_from_py_object)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SolverWarning {
    #[pyo3(name = "FIRST_SOLUTION_WITH_EXACT_ONLY")]
    FirstSolutionWithExactOnly,
    #[pyo3(name = "SEED_IGNORED_WITHOUT_HEURISTIC")]
    SeedIgnoredWithoutHeuristic,
    #[pyo3(name = "EXCEEDS_AVAILABLE_CPUS")]
    ExceedsAvailableCpus,
}

#[pymethods]
impl SolverWarning {
    /// The French sentence the application shows for this warning
    fn __str__(&self) -> &'static str {
        collomatique_ui_text::solver::solver_warning_text(self.to_ui_text())
    }
}

impl SolverWarning {
    /// Map to the shared `collomatique-ui-text` warning enum.
    fn to_ui_text(self) -> UiSolverWarning {
        match self {
            SolverWarning::FirstSolutionWithExactOnly => {
                UiSolverWarning::FirstSolutionWithExactOnly
            }
            SolverWarning::SeedIgnoredWithoutHeuristic => {
                UiSolverWarning::SeedIgnoredWithoutHeuristic
            }
            SolverWarning::ExceedsAvailableCpus => UiSolverWarning::ExceedsAvailableCpus,
        }
    }
}

/// The preflight warnings of one `SolverOptions`, in fixed declaration order
///
/// The private door `SolverOptions.warnings()` goes through. The options are
/// validated first, so malformed options (including `0 + 0` threads) raise the
/// same exception here as they would in `model.solve(...)`.
#[pyfunction]
fn _solver_warnings<'py>(
    py: Python<'py>,
    options: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyTuple>> {
    let parsed = crate::data::SolverOptions::from_py(options)?;
    let warnings = parsed.warnings(available_cpus());
    PyTuple::new(py, warnings)
}

/// What the run has reported so far, in the two numbers a script can act on
#[derive(Clone, Copy)]
struct Snapshot {
    /// The best incumbent's cost, or `None` while there is none
    objective: Option<f64>,
    /// The best proven dual bound on any colloscope's cost, or `None`
    bound: Option<f64>,
}

/// How a solve ended
///
/// `OPTIMAL` means the solver holds a colloscope and proved none is better.
/// `FEASIBLE` means a colloscope was found (e.g. stopped early, time limit, or
/// `stop_on_first_solution=True`) without an optimality proof.
/// `INFEASIBLE` means the solver proved no colloscope satisfies all hard
/// constraints.
/// `NO_SOLUTION` means the run ended without finding a colloscope and without
/// proving infeasibility.
/// `ERROR` means the solver encountered an error after already finding an
/// incumbent, preserving that best colloscope on `outcome.colloscope`.
#[pyclass(module = "collomatique", frozen, eq, hash, skip_from_py_object)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SolveStatus {
    /// A colloscope, and the proof that none is better
    #[pyo3(name = "OPTIMAL")]
    Optimal,
    /// A colloscope, with the question of a better one left open
    #[pyo3(name = "FEASIBLE")]
    Feasible,
    /// Proven that no colloscope satisfies all hard constraints
    #[pyo3(name = "INFEASIBLE")]
    Infeasible,
    /// Nothing in hand: stopped before finding one, without infeasibility proof
    #[pyo3(name = "NO_SOLUTION")]
    NoSolution,
    /// The run broke down after already capturing an incumbent
    #[pyo3(name = "ERROR")]
    Error,
}

#[pymethods]
impl SolveStatus {
    /// The French sentence the application shows for this status
    fn __str__(&self) -> &'static str {
        collomatique_ui_text::solver::solve_verdict_text(self.to_ui_text())
    }
}

impl SolveStatus {
    /// The name python knows this status by, for the reprs that spell one out
    fn name(self) -> &'static str {
        match self {
            SolveStatus::Optimal => "OPTIMAL",
            SolveStatus::Feasible => "FEASIBLE",
            SolveStatus::Infeasible => "INFEASIBLE",
            SolveStatus::NoSolution => "NO_SOLUTION",
            SolveStatus::Error => "ERROR",
        }
    }

    /// Exhaustive mapping from the cooperative IR solver's terminal status and
    /// incumbent presence to the Python [`SolveStatus`].
    fn from_ir_outcome(status: IrSolveStatus, has_solution: bool) -> SolveStatus {
        match (status, has_solution) {
            (IrSolveStatus::Optimal, true) => SolveStatus::Optimal,
            (IrSolveStatus::Optimal, false) => SolveStatus::NoSolution,
            (IrSolveStatus::Exhausted, true) => SolveStatus::Optimal,
            (IrSolveStatus::Exhausted, false) => SolveStatus::Infeasible,
            (IrSolveStatus::Infeasible, _) => SolveStatus::Infeasible,
            (IrSolveStatus::FirstSolutionFound, true) => SolveStatus::Feasible,
            (IrSolveStatus::FirstSolutionFound, false) => SolveStatus::NoSolution,
            (IrSolveStatus::Stopped, true) => SolveStatus::Feasible,
            (IrSolveStatus::Stopped, false) => SolveStatus::NoSolution,
        }
    }

    /// Map to the shared `collomatique-ui-text` verdict enum.
    fn to_ui_text(self) -> UiSolveVerdict {
        match self {
            SolveStatus::Optimal => UiSolveVerdict::Optimal,
            SolveStatus::Feasible => UiSolveVerdict::Feasible,
            SolveStatus::Infeasible => UiSolveVerdict::Infeasible,
            SolveStatus::NoSolution => UiSolveVerdict::NoSolution,
            SolveStatus::Error => UiSolveVerdict::Error,
        }
    }
}

/// One optional number, spelled the way python spells it
///
/// `{:?}` and not `{}`, so a whole cost reads `123.0` and not `123` — python's
/// own repr of a float, which is what these reprs are imitating.
fn number(value: Option<f64>) -> String {
    match value {
        Some(value) => format!("{value:?}"),
        None => "None".to_owned(),
    }
}

/// The best the run has found and proven so far
///
/// What `run.progress()` answers, and what `on_progress` is called with. Two
/// numbers and nothing else: the objective of the best colloscope found, and
/// the bound below which no colloscope can go. They meet when the solve is
/// over and proven.
#[pyclass(module = "collomatique", frozen)]
pub struct SolveProgress {
    /// The best colloscope's cost so far, or `None` while there is none
    #[pyo3(get)]
    objective: Option<f64>,
    /// The best proven bound on any colloscope's cost, or `None`
    #[pyo3(get)]
    bound: Option<f64>,
}

#[pymethods]
impl SolveProgress {
    fn __repr__(&self) -> String {
        format!(
            "SolveProgress(objective={}, bound={})",
            number(self.objective),
            number(self.bound)
        )
    }
}

/// What one finished solve produced
///
/// ```python
/// outcome = run.wait()
/// if outcome.colloscope is not None:
///     doc.colloscope.install(outcome.colloscope)
/// ```
///
/// The status, the two numbers, and the colloscope itself when there is one.
/// The colloscope is a `ColloscopeData` — a detached value like every other,
/// so it is `install`ed rather than written to, and editing it changes nothing
/// on its own.
#[pyclass(module = "collomatique", frozen)]
pub struct SolveOutcome {
    /// How the solve ended
    status: SolveStatus,
    /// The cost of the colloscope below, or `None` without one
    objective: Option<f64>,
    /// The best proven bound on any colloscope's cost, or `None`
    bound: Option<f64>,
    /// The solved colloscope as a `ColloscopeData`, or `None` without a
    /// solution
    colloscope: Option<Py<PyAny>>,
}

#[pymethods]
impl SolveOutcome {
    /// How the solve ended — a `SolveStatus`
    #[getter]
    fn status(&self) -> SolveStatus {
        self.status
    }

    /// The cost of the colloscope found, or `None` without one
    #[getter]
    fn objective(&self) -> Option<f64> {
        self.objective
    }

    /// The best proven bound on any colloscope's cost, or `None`
    ///
    /// A bound equal to the objective is the proof behind `OPTIMAL`.
    #[getter]
    fn bound(&self) -> Option<f64> {
        self.bound
    }

    /// The solved colloscope as a `ColloscopeData`, or `None`
    #[getter]
    fn colloscope(&self, py: Python<'_>) -> Option<Py<PyAny>> {
        self.colloscope
            .as_ref()
            .map(|colloscope| colloscope.clone_ref(py))
    }

    fn __repr__(&self) -> String {
        format!(
            "<SolveOutcome: SolveStatus.{}, objective={}, bound={}>",
            self.status.name(),
            number(self.objective),
            number(self.bound)
        )
    }
}

/// Terminal payload sent from the in-process solver thread to `SolveRun::wait`.
enum WorkerResult {
    Completed(IrSolveOutcome),
    Failed {
        message: String,
        last_incumbent: Option<IncumbentSolution>,
        last_bound: Option<f64>,
    },
}

/// What one slice of waiting came back with
enum Waited {
    /// The result is off the channel and parked in [SolveRun::arrived]
    Arrived,
    /// Nothing yet — the solver is still working
    Nothing,
    /// Every sender is gone: the worker thread exited unexpectedly
    Gone,
}

/// One running (or finished) in-process solve
///
/// ```python
/// run = model.solve(collomatique.SolverOptions.optimize())
/// outcome = run.wait()
/// ```
///
/// `model.solve(...)` is the only way to get one. The cooperative IR + HiGHS
/// solver runs on native worker threads in-process: `progress()` asks what it
/// has found so far, `stop()` requests an immediate cooperative stop, and
/// `wait()` blocks until it finishes and hands back the [SolveOutcome].
///
/// **Dropping the run cancels the solve.** A script that means the solve to
/// keep going holds on to the handle until `wait()`.
///
/// `wait()` must not be called from inside `on_progress` or `on_log`.
///
/// A callback that raises cancels the solve immediately, stops being called,
/// and its exception comes out of `wait()` in place of an outcome.
#[pyclass(module = "collomatique", frozen)]
pub struct SolveRun {
    /// Shared cancellation token driving both IR workers and HiGHS user interrupt.
    cancel: CancelToken,
    /// Set to `true` in `Drop` so callbacks never acquire the GIL after drop.
    dropped: Arc<AtomicBool>,
    /// Where the worker thread's one result arrives.
    receiver: Mutex<mpsc::Receiver<WorkerResult>>,
    /// The raw worker result, off the channel and waiting to be turned into a
    /// Python `SolveOutcome` on the caller thread.
    arrived: Mutex<Option<WorkerResult>>,
    /// The outcome `wait()` built, so a second `wait()` answers the same object.
    finished: Mutex<Option<Py<SolveOutcome>>>,
    /// Cached fatal error message if `wait()` failed with `SolveError`, so a
    /// repeated `wait()` answers the same error.
    failed_message: Mutex<Option<String>>,
    /// The best objective and bound reported so far; what `progress()` reads.
    progress: Arc<Mutex<Option<Snapshot>>>,
    /// The first exception a callback raised. Set once; callbacks go quiet and
    /// cancel the solve, and `wait()` re-raises it instead of an outcome.
    failure: Arc<Mutex<Option<PyErr>>>,
    /// Shared snapshot of `(ir, params, fixed_group_lists)` used to decode the
    /// final solution back into a `ColloscopeData`.
    snapshot: Arc<ModelSnapshot>,
    /// Join handle for the worker thread, joined only inside `wait()` under
    /// `py.detach(...)` — never in `Drop`.
    worker_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// Set to `true` with Release ordering once `worker_thread` has been joined.
    joined: AtomicBool,
}

impl Drop for SolveRun {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::Release);
        self.cancel.cancel();
        // Never call `JoinHandle::join()` here: `Drop` runs with the Python GIL
        // held, and a live `on_progress`/`on_log` callback waiting on
        // `Python::attach` would deadlock.
    }
}

impl SolveRun {
    /// Spawns the in-process cooperative IR + HiGHS worker thread and returns
    /// the handle on it.
    pub(crate) fn start(
        snapshot: Arc<ModelSnapshot>,
        options: ParsedSolverOptions,
        on_progress: Option<Py<PyAny>>,
        on_log: Option<Py<PyAny>>,
    ) -> PyResult<SolveRun> {
        let coop_cfg = options.to_cooperative_config(fresh_fallback_seed(), on_log.is_none());
        if let Err(err) = coop_cfg.validate() {
            return Err(SolveError::new_err(format!(
                "invalid solver configuration: {err}"
            )));
        }

        let cancel = CancelToken::new();
        let dropped = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let progress: Arc<Mutex<Option<Snapshot>>> = Arc::new(Mutex::new(None));
        let failure: Arc<Mutex<Option<PyErr>>> = Arc::new(Mutex::new(None));

        let worker_snapshot = Arc::clone(&snapshot);
        let worker_cancel = cancel.clone();
        let worker_dropped = Arc::clone(&dropped);
        let worker_progress = Arc::clone(&progress);
        let worker_failure = Arc::clone(&failure);

        let handle = std::thread::Builder::new()
            .name("collomatique-py-solve".into())
            .spawn(move || {
                let mut last_incumbent: Option<IncumbentSolution> = None;

                // `ExactBackend::Highs` runs 100% in-process and never inspects
                // or spawns `EngineExe::Current`.
                let res = solve_configured_ir_cooperative_with_telemetry(
                    &worker_snapshot.params,
                    &worker_snapshot.ir,
                    &EngineExe::Current,
                    &coop_cfg,
                    &worker_cancel,
                    |ev| match ev {
                        CooperativeEvent::Solver(IrSolverEvent::Incumbent(sol)) => {
                            last_incumbent = Some(sol.clone());
                            let next = {
                                let mut guard = worker_progress.lock().unwrap();
                                let prev_bound = guard.and_then(|s| s.bound);
                                let next = Snapshot {
                                    objective: Some(sol.objective),
                                    bound: valid_bound(sol.stats.best_bound).or(prev_bound),
                                };
                                *guard = Some(next);
                                next
                            };
                            notify_progress(
                                on_progress.as_ref(),
                                next,
                                &worker_dropped,
                                &worker_failure,
                                &worker_cancel,
                            );
                        }
                        CooperativeEvent::ExactStatus(tel) => {
                            if let Some(bound) = valid_bound(tel.dual_bound) {
                                let changed = {
                                    let mut guard = worker_progress.lock().unwrap();
                                    let prev = *guard;
                                    if prev.and_then(|s| s.bound) != Some(bound) {
                                        let next = Snapshot {
                                            objective: prev.and_then(|s| s.objective),
                                            bound: Some(bound),
                                        };
                                        *guard = Some(next);
                                        Some(next)
                                    } else {
                                        None
                                    }
                                };
                                if let Some(next) = changed {
                                    notify_progress(
                                        on_progress.as_ref(),
                                        next,
                                        &worker_dropped,
                                        &worker_failure,
                                        &worker_cancel,
                                    );
                                }
                            }
                        }
                        CooperativeEvent::ExactLogLines(lines) => {
                            if let Some(callback) = on_log.as_ref()
                                && !worker_dropped.load(Ordering::Acquire)
                                && worker_failure.lock().unwrap().is_none()
                            {
                                Python::attach(|py| {
                                    for line in lines {
                                        if worker_dropped.load(Ordering::Acquire)
                                            || worker_failure.lock().unwrap().is_some()
                                        {
                                            break;
                                        }
                                        if let Err(error) = callback.call1(py, (line,)) {
                                            let mut slot = worker_failure.lock().unwrap();
                                            if slot.is_none() {
                                                *slot = Some(error);
                                            }
                                            worker_cancel.cancel();
                                            break;
                                        }
                                    }
                                });
                            }
                        }
                        CooperativeEvent::Solver(
                            IrSolverEvent::Snapshot(_) | IrSolverEvent::Finished(_),
                        ) => {}
                    },
                );

                let payload = match res {
                    Ok(outcome) => WorkerResult::Completed(outcome),
                    Err(err) => {
                        let last_bound = worker_progress.lock().unwrap().and_then(|s| s.bound);
                        WorkerResult::Failed {
                            message: err.to_string(),
                            last_incumbent,
                            last_bound,
                        }
                    }
                };
                let _ = sender.send(payload);
            })
            .map_err(|e| SolveError::new_err(format!("failed to start solver thread: {e}")))?;

        Ok(SolveRun {
            cancel,
            dropped,
            receiver: Mutex::new(receiver),
            arrived: Mutex::new(None),
            finished: Mutex::new(None),
            failed_message: Mutex::new(None),
            progress,
            failure,
            snapshot,
            worker_thread: Mutex::new(Some(handle)),
            joined: AtomicBool::new(false),
        })
    }

    /// One slice of waiting, with the Python GIL released.
    fn wait_a_slice(&self, py: Python<'_>) -> Waited {
        py.detach(|| {
            let receiver = self.receiver.lock().unwrap();
            match receiver.recv_timeout(Duration::from_millis(100)) {
                Ok(result) => {
                    *self.arrived.lock().unwrap() = Some(result);
                    Waited::Arrived
                }
                Err(mpsc::RecvTimeoutError::Timeout) => Waited::Nothing,
                Err(mpsc::RecvTimeoutError::Disconnected) => Waited::Gone,
            }
        })
    }

    /// Join the worker thread if it has not been joined yet, with the GIL released.
    ///
    /// Keeps the `worker_thread` mutex guard held across `handle.join()` so a
    /// concurrent `wait()` blocks until the thread has actually exited, and
    /// sets `joined` with Release ordering before releasing the lock.
    fn join_worker(&self, py: Python<'_>) {
        py.detach(|| {
            let mut guard = self.worker_thread.lock().unwrap();
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
            self.joined.store(true, Ordering::Release);
        });
    }

    /// Decode a verified IR base assignment into a Python `ColloscopeData`.
    fn decode_colloscope(&self, py: Python<'_>, base_values: &[i64]) -> PyResult<Py<PyAny>> {
        use crate::data::Value as _;

        let colloscope = decode_ir_solution(
            &self.snapshot.params,
            &self.snapshot.ir,
            &self.snapshot.fixed_group_lists,
            base_values,
        )
        .ok_or_else(|| {
            SolveError::new_err("the solver returned a solution that does not form a colloscope")
        })?;

        let contents = collomatique_ops::ColloscopeContents::from(&colloscope);
        Ok(crate::data::ColloscopeData::to_py(py, &contents)?.unbind())
    }

    /// Build the Python [`SolveOutcome`] from the raw worker result.
    fn build_outcome(&self, py: Python<'_>, result: WorkerResult) -> PyResult<SolveOutcome> {
        match result {
            WorkerResult::Completed(outcome) => {
                let has_solution = outcome.best_solution.is_some();
                let status = SolveStatus::from_ir_outcome(outcome.status, has_solution);
                let (objective, colloscope) = match &outcome.best_solution {
                    Some(sol) => (
                        Some(sol.objective),
                        Some(self.decode_colloscope(py, &sol.base_values)?),
                    ),
                    None => (None, None),
                };
                let bound = valid_bound(outcome.stats.best_bound)
                    .or_else(|| self.progress.lock().unwrap().and_then(|s| s.bound));

                Ok(SolveOutcome {
                    status,
                    objective,
                    bound,
                    colloscope,
                })
            }
            WorkerResult::Failed {
                message,
                last_incumbent,
                last_bound,
            } => match last_incumbent {
                Some(sol) => {
                    let colloscope = self.decode_colloscope(py, &sol.base_values)?;
                    Ok(SolveOutcome {
                        status: SolveStatus::Error,
                        objective: Some(sol.objective),
                        bound: valid_bound(sol.stats.best_bound).or(last_bound),
                        colloscope: Some(colloscope),
                    })
                }
                None => Err(SolveError::new_err(message)),
            },
        }
    }
}

/// Forward a progress snapshot to `on_progress`, cancelling immediately on Python exception.
fn notify_progress(
    callback: Option<&Py<PyAny>>,
    snapshot: Snapshot,
    dropped: &AtomicBool,
    failure: &Mutex<Option<PyErr>>,
    cancel: &CancelToken,
) {
    let Some(callback) = callback else {
        return;
    };
    if dropped.load(Ordering::Acquire) || failure.lock().unwrap().is_some() {
        return;
    }

    Python::attach(|py| {
        if dropped.load(Ordering::Acquire) || failure.lock().unwrap().is_some() {
            return;
        }
        let called = Py::new(
            py,
            SolveProgress {
                objective: snapshot.objective,
                bound: snapshot.bound,
            },
        )
        .and_then(|progress| callback.call1(py, (progress,)));

        if let Err(error) = called {
            let mut slot = failure.lock().unwrap();
            if slot.is_none() {
                *slot = Some(error);
            }
            cancel.cancel();
        }
    });
}

#[pymethods]
impl SolveRun {
    /// The best the run has found so far, or `None` before its first report
    ///
    /// Never blocks and never raises: it reads the latest reported snapshot.
    fn progress(&self) -> Option<SolveProgress> {
        (*self.progress.lock().unwrap()).map(|snapshot| SolveProgress {
            objective: snapshot.objective,
            bound: snapshot.bound,
        })
    }

    /// Requests an immediate cooperative stop, keeping the best colloscope found so far.
    ///
    /// Infallible and idempotent (safe to call multiple times or after completion).
    fn stop(&self) {
        self.cancel.cancel();
    }

    /// Waits for the solve to end, and hands back what it produced
    ///
    /// ```python
    /// outcome = run.wait()
    /// if outcome.colloscope is not None:
    ///     doc.colloscope.install(outcome.colloscope)
    /// ```
    ///
    /// Releases the GIL while waiting so Ctrl-C and other Python threads remain
    /// responsive. Waiting twice returns the exact same `SolveOutcome` object.
    /// An exception raised by `on_progress` or `on_log` is re-raised here.
    fn wait(&self, py: Python<'_>) -> PyResult<Py<SolveOutcome>> {
        loop {
            // A second wait answers the first: the same object, not a rebuild.
            if let Some(outcome) = self.finished.lock().unwrap().as_ref() {
                return Ok(outcome.clone_ref(py));
            }

            // If the worker already terminated with a fatal SolveError, repeat it.
            if let Some(message) = self.failed_message.lock().unwrap().as_ref() {
                return Err(SolveError::new_err(message.clone()));
            }

            // If the worker thread has already been joined and a callback raised,
            // re-raise that exception immediately on repeated `wait()`.
            if self.joined.load(Ordering::Acquire)
                && let Some(error) = self.failure.lock().unwrap().as_ref()
            {
                return Err(error.clone_ref(py));
            }

            // Once the worker's result has arrived on the channel, join the
            // thread cleanly with the GIL released BEFORE taking `arrived`.
            // After re-acquiring the GIL, re-check terminal slots so concurrent
            // `wait()` callers never race on `arrived.take()` vs `finished`.
            if self.arrived.lock().unwrap().is_some() {
                self.join_worker(py);

                if let Some(outcome) = self.finished.lock().unwrap().as_ref() {
                    return Ok(outcome.clone_ref(py));
                }
                if let Some(message) = self.failed_message.lock().unwrap().as_ref() {
                    return Err(SolveError::new_err(message.clone()));
                }
                if let Some(error) = self.failure.lock().unwrap().as_ref() {
                    return Err(error.clone_ref(py));
                }

                if let Some(result) = self.arrived.lock().unwrap().take() {
                    match self.build_outcome(py, result) {
                        Ok(built) => {
                            let outcome = Py::new(py, built)?;
                            *self.finished.lock().unwrap() = Some(outcome.clone_ref(py));
                            return Ok(outcome);
                        }
                        Err(err) => {
                            if err.is_instance_of::<SolveError>(py) {
                                *self.failed_message.lock().unwrap() =
                                    Some(err.value(py).to_string());
                            }
                            return Err(err);
                        }
                    }
                }
                continue;
            }

            match self.wait_a_slice(py) {
                Waited::Arrived => {}
                Waited::Nothing => py.check_signals()?,
                Waited::Gone => {
                    self.join_worker(py);

                    if self.arrived.lock().unwrap().is_some()
                        || self.finished.lock().unwrap().is_some()
                        || self.failed_message.lock().unwrap().is_some()
                    {
                        continue;
                    }
                    if let Some(error) = self.failure.lock().unwrap().as_ref() {
                        return Err(error.clone_ref(py));
                    }

                    let message = "the solver exited without an outcome".to_owned();
                    *self.failed_message.lock().unwrap() = Some(message.clone());
                    return Err(SolveError::new_err(message));
                }
            }
        }
    }

    /// Best-effort status representation: `"<SolveRun: finished>"` or `"<SolveRun: running>"`.
    fn __repr__(&self) -> &'static str {
        if self.finished.lock().unwrap().is_some()
            || self.failed_message.lock().unwrap().is_some()
            || self.joined.load(Ordering::Acquire)
        {
            "<SolveRun: finished>"
        } else {
            "<SolveRun: running>"
        }
    }
}

/// Puts what a script drives a solve with in the module
pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<SolverWarning>()?;
    // Registered so `isinstance` and `repr` say something useful, like the
    // model class is; `model.solve(...)` is the only way to get a run, and a
    // run is the only way to get the other three.
    m.add_class::<SolveOutcome>()?;
    m.add_class::<SolveProgress>()?;
    m.add_class::<SolveRun>()?;
    m.add_class::<SolveStatus>()?;

    m.add_function(wrap_pyfunction!(_solver_warnings, m)?)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solve_status_from_ir_outcome_covers_exhaustive_matrix() {
        assert_eq!(
            SolveStatus::from_ir_outcome(IrSolveStatus::Optimal, true),
            SolveStatus::Optimal
        );
        assert_eq!(
            SolveStatus::from_ir_outcome(IrSolveStatus::Optimal, false),
            SolveStatus::NoSolution
        );
        assert_eq!(
            SolveStatus::from_ir_outcome(IrSolveStatus::Exhausted, true),
            SolveStatus::Optimal
        );
        assert_eq!(
            SolveStatus::from_ir_outcome(IrSolveStatus::Exhausted, false),
            SolveStatus::Infeasible
        );
        assert_eq!(
            SolveStatus::from_ir_outcome(IrSolveStatus::Infeasible, false),
            SolveStatus::Infeasible
        );
        assert_eq!(
            SolveStatus::from_ir_outcome(IrSolveStatus::Infeasible, true),
            SolveStatus::Infeasible
        );
        assert_eq!(
            SolveStatus::from_ir_outcome(IrSolveStatus::FirstSolutionFound, true),
            SolveStatus::Feasible
        );
        assert_eq!(
            SolveStatus::from_ir_outcome(IrSolveStatus::FirstSolutionFound, false),
            SolveStatus::NoSolution
        );
        assert_eq!(
            SolveStatus::from_ir_outcome(IrSolveStatus::Stopped, true),
            SolveStatus::Feasible
        );
        assert_eq!(
            SolveStatus::from_ir_outcome(IrSolveStatus::Stopped, false),
            SolveStatus::NoSolution
        );
    }

    #[test]
    fn valid_bound_filters_non_finite_and_sentinel_values() {
        assert_eq!(valid_bound(None), None);
        assert_eq!(valid_bound(Some(0.0)), Some(0.0));
        assert_eq!(valid_bound(Some(-42.5)), Some(-42.5));
        assert_eq!(valid_bound(Some(1e29)), Some(1e29));
        assert_eq!(valid_bound(Some(1e30)), None);
        assert_eq!(valid_bound(Some(-1e30)), None);
        assert_eq!(valid_bound(Some(1e50)), None);
        assert_eq!(valid_bound(Some(f64::INFINITY)), None);
        assert_eq!(valid_bound(Some(f64::NEG_INFINITY)), None);
        assert_eq!(valid_bound(Some(f64::NAN)), None);
    }
}
