use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use collomatique_rpc::{
    IlpSolveRequest, InitMsg, NoApp, ResultMsg, SerializedIlpProblem, SolverMsg,
};
use ordered_float::OrderedFloat;

use crate::worker::{EngineExe, RpcWriter, Worker, WorkerEvent, WorkerSpawnError, send_via_rpc};

pub struct IlpSolverConfig {
    pub problem_desc: collomatique_ilp::ProblemDesc,
    pub warm_start: Option<Vec<f64>>,
    pub time_limit: collomatique_time::TimeLimit,
    /// Time limit counted from the first feasible incumbent, independent of
    /// [IlpSolverConfig::time_limit]: the solve stops at whichever comes first.
    pub incumbent_time_limit: collomatique_time::TimeLimit,
    pub disable_logging: bool,
    /// Disable CoinCBC's built-in primal heuristics (`-heuristicsOnOff off`) while
    /// preserving presolve, cutting planes, branch-and-cut, and live incumbent injection.
    pub disable_heuristics: bool,
}

#[derive(Debug, Clone)]
pub struct IlpProgress {
    /// Objective of the current incumbent, or `None` if none has been found yet.
    pub best_obj: Option<f64>,
    pub best_bound: f64,
    pub node_count: u64,
    pub solutions_found: u64,
    pub incumbent_info: Option<IlpIncumbentInfo>,
    pub incumbent_solution: Option<Vec<f64>>,
    /// Whether this progress event brought a fresh incumbent from the solver.
    ///
    /// `incumbent_solution` carries the last known incumbent forward across
    /// subsequent events via a host-side cache, while `incumbent_is_fresh` is
    /// `true` only on the event that actually delivered the new incumbent.
    pub incumbent_is_fresh: bool,
}

impl fmt::Display for IlpProgress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "obj=")?;
        match self.best_obj {
            Some(obj) => write!(f, "{obj:.4}")?,
            None => write!(f, "—")?,
        }
        write!(
            f,
            " bound={:.4} nodes={} solutions={} incumbent={}",
            self.best_bound,
            self.node_count,
            self.solutions_found,
            if self.incumbent_solution.is_some() || self.incumbent_info.is_some() {
                "yes"
            } else {
                "no"
            },
        )
    }
}

#[derive(Debug, Clone)]
pub struct IlpIncumbentInfo {
    pub objective: f64,
    pub feasible: bool,
}

#[derive(Debug, Clone)]
pub struct IlpResult {
    pub status: IlpStatus,
    pub obj_value: Option<f64>,
    pub best_bound: Option<f64>,
    pub node_count: u64,
    pub solution: Option<Vec<f64>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IlpStatus {
    Optimal,
    Infeasible,
    Stopped(collomatique_ilp::solvers::StopReason),
    Error,
}

/// Cloneable control handle for a running [`SolverSubprocess`].
///
/// Can be used both asynchronously from outside the subprocess and directly
/// inside the `progress_callback` of [`SolverSubprocess::spawn_with_control`]
/// to stop the solve or queue a live incumbent injection on the same RPC round
/// trip.
#[derive(Clone, Debug)]
pub struct SolverControl {
    stop_flag: Arc<AtomicBool>,
    pending_incumbent: Arc<Mutex<Option<Vec<f64>>>>,
}

impl SolverControl {
    pub(crate) fn new() -> Self {
        Self {
            stop_flag: Arc::new(AtomicBool::new(false)),
            pending_incumbent: Arc::new(Mutex::new(None)),
        }
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::Release);
    }

    pub fn is_stopped(&self) -> bool {
        self.stop_flag.load(Ordering::Acquire)
    }

    /// Queue an external incumbent for live injection on the next progress RPC
    /// round trip.
    ///
    /// Uses a latest-wins policy: calling this again before the pending vector
    /// is sent overwrites the previous pending vector. Vectors containing any
    /// non-finite value are ignored to keep the JSON RPC framing valid.
    pub fn inject_incumbent(&self, solution: Vec<f64>) {
        if !solution.iter().all(|v| v.is_finite()) {
            return;
        }
        *self.pending_incumbent.lock().unwrap() = Some(solution);
    }

    /// Build the RPC response for the current `SolverMsg::Progress` round trip,
    /// consuming any pending incumbent (single-shot).
    pub(crate) fn build_progress_response(&self) -> ResultMsg<NoApp> {
        if self.is_stopped() {
            let _ = self.pending_incumbent.lock().unwrap().take();
            return ResultMsg::SolverControl(false);
        }
        let pending = self.pending_incumbent.lock().unwrap().take();
        match pending {
            Some(incumbent) => ResultMsg::SolverControlWithIncumbent {
                keep_going: true,
                incumbent: incumbent.into_iter().map(OrderedFloat).collect(),
            },
            None => ResultMsg::SolverControl(true),
        }
    }
}

struct IlpEventHandler<R, P, L, S> {
    control: SolverControl,
    last_progress: Arc<Mutex<Option<IlpProgress>>>,
    last_incumbent: Mutex<Option<Vec<f64>>>,
    result_sent: AtomicBool,
    result_callback: R,
    progress_callback: P,
    log_callback: L,
    send_response: S,
}

impl<R, P, L, S> IlpEventHandler<R, P, L, S>
where
    R: Fn(IlpResult) + Send + 'static,
    P: Fn(&IlpProgress, &SolverControl) + Send + 'static,
    L: Fn(&str) + Send + 'static,
    S: Fn(ResultMsg<NoApp>) + Send + 'static,
{
    fn new(
        control: SolverControl,
        last_progress: Arc<Mutex<Option<IlpProgress>>>,
        result_callback: R,
        progress_callback: P,
        log_callback: L,
        send_response: S,
    ) -> Self {
        Self {
            control,
            last_progress,
            last_incumbent: Mutex::new(None),
            result_sent: AtomicBool::new(false),
            result_callback,
            progress_callback,
            log_callback,
            send_response,
        }
    }

    fn emit_error_if_needed(&self) {
        if !self.result_sent.swap(true, Ordering::AcqRel) {
            (self.result_callback)(IlpResult {
                status: IlpStatus::Error,
                obj_value: None,
                best_bound: None,
                node_count: 0,
                solution: None,
            });
        }
    }

    fn handle_event(&self, event: WorkerEvent<NoApp>) {
        match event {
            WorkerEvent::RpcCommand(Ok(cmd)) => match cmd {
                collomatique_rpc::CmdMsg::Solver(SolverMsg::Progress(data)) => {
                    let incoming_solution: Option<Vec<f64>> = data
                        .incumbent_solution
                        .map(|s| s.into_iter().map(|v| v.into_inner()).collect());

                    // Strictly leaf lock on `last_incumbent`: release before invoking any callback.
                    let (incumbent_solution, incumbent_is_fresh) = {
                        let mut cache = self.last_incumbent.lock().unwrap();
                        match incoming_solution {
                            Some(sol) => {
                                *cache = Some(sol.clone());
                                (Some(sol), data.incumbent_is_fresh)
                            }
                            None => (cache.clone(), false),
                        }
                    };

                    let progress = IlpProgress {
                        best_obj: data.best_obj.map(|v| v.into_inner()),
                        best_bound: data.best_bound.into_inner(),
                        node_count: data.node_count,
                        solutions_found: data.solutions_found,
                        incumbent_info: data.incumbent_info.map(|info| IlpIncumbentInfo {
                            objective: info.objective.into_inner(),
                            feasible: info.feasible,
                        }),
                        incumbent_solution,
                        incumbent_is_fresh,
                    };

                    (self.progress_callback)(&progress, &self.control);
                    *self.last_progress.lock().unwrap() = Some(progress);

                    let response = self.control.build_progress_response();
                    (self.send_response)(response);
                }
                collomatique_rpc::CmdMsg::Solver(SolverMsg::Result(data)) => {
                    // Claim single-shot `result_sent` BEFORE sending `Ack`, so a
                    // concurrent `ProcessExited` triggered by the worker exiting
                    // right after `Ack` can never emit a spurious `IlpStatus::Error`.
                    let already_sent = self.result_sent.swap(true, Ordering::AcqRel);
                    (self.send_response)(ResultMsg::<NoApp>::Ack);

                    if !already_sent {
                        let result = IlpResult {
                            status: match data.status {
                                collomatique_rpc::SolverStatus::Optimal => IlpStatus::Optimal,
                                collomatique_rpc::SolverStatus::Infeasible => IlpStatus::Infeasible,
                                collomatique_rpc::SolverStatus::Stopped(reason) => {
                                    IlpStatus::Stopped(reason)
                                }
                                collomatique_rpc::SolverStatus::Error => IlpStatus::Error,
                            },
                            obj_value: data.obj_value.map(|v| v.into_inner()),
                            best_bound: data.best_bound.map(|v| v.into_inner()),
                            node_count: data.node_count,
                            solution: data
                                .solution
                                .map(|s| s.into_iter().map(|v| v.into_inner()).collect()),
                        };
                        (self.result_callback)(result);
                    }
                }
                _ => {
                    (self.send_response)(ResultMsg::<NoApp>::InvalidMsg);
                }
            },
            WorkerEvent::RpcCommand(Err(_)) => {
                (self.send_response)(ResultMsg::<NoApp>::InvalidMsg);
            }
            WorkerEvent::LogLine(line) => {
                (self.log_callback)(&line);
            }
            WorkerEvent::GracefulExit | WorkerEvent::ProcessExited(_) | WorkerEvent::Error(_) => {
                self.emit_error_if_needed();
            }
        }
    }
}

pub struct SolverSubprocess {
    /// Held only for its `Drop`: dropping the handle kills the worker if still running.
    ///
    /// `NoApp`: this channel runs one ILP and speaks nothing else.
    _worker: Worker<NoApp>,
    control: SolverControl,
    last_progress: Arc<Mutex<Option<IlpProgress>>>,
}

impl SolverSubprocess {
    pub fn stop(&self) {
        self.control.stop();
    }

    pub fn control(&self) -> SolverControl {
        self.control.clone()
    }

    pub fn inject_incumbent(&self, solution: Vec<f64>) {
        self.control.inject_incumbent(solution);
    }

    /// Forcefully terminate the worker. Equivalent to dropping the handle: the kill happens
    /// in the owned [`Worker`]'s `Drop`.
    pub fn kill(self) {
        // `self` is dropped here, killing the worker.
    }

    pub fn last_progress(&self) -> Option<IlpProgress> {
        self.last_progress.lock().unwrap().clone()
    }

    pub fn spawn(
        engine: &EngineExe,
        config: IlpSolverConfig,
        result_callback: impl Fn(IlpResult) + Send + 'static,
        progress_callback: impl Fn(&IlpProgress) + Send + 'static,
        log_callback: impl Fn(&str) + Send + 'static,
    ) -> Result<SolverSubprocess, WorkerSpawnError> {
        Self::spawn_with_control(
            engine,
            config,
            result_callback,
            move |progress, _control| progress_callback(progress),
            log_callback,
        )
    }

    pub fn spawn_with_control(
        engine: &EngineExe,
        config: IlpSolverConfig,
        result_callback: impl Fn(IlpResult) + Send + 'static,
        progress_callback: impl Fn(&IlpProgress, &SolverControl) + Send + 'static,
        log_callback: impl Fn(&str) + Send + 'static,
    ) -> Result<SolverSubprocess, WorkerSpawnError> {
        let request = IlpSolveRequest {
            problem_desc: config.problem_desc,
            warm_start: config.warm_start,
            time_limit: config.time_limit,
            incumbent_time_limit: config.incumbent_time_limit,
            disable_logging: config.disable_logging,
            disable_heuristics: config.disable_heuristics,
        };
        let serialized = SerializedIlpProblem::from(request);
        let init_msg = InitMsg::<NoApp>::SolveIlp(serialized);

        let control = SolverControl::new();
        let last_progress: Arc<Mutex<Option<IlpProgress>>> = Arc::new(Mutex::new(None));
        let rpc_slot: Arc<(Mutex<Option<RpcWriter>>, Condvar)> =
            Arc::new((Mutex::new(None), Condvar::new()));

        let rpc_slot_cb = rpc_slot.clone();
        let handler = IlpEventHandler::new(
            control.clone(),
            last_progress.clone(),
            result_callback,
            progress_callback,
            log_callback,
            move |msg| {
                let writer = {
                    let (lock, cvar) = &*rpc_slot_cb;
                    let mut guard = lock.lock().unwrap();
                    while guard.is_none() {
                        guard = cvar.wait(guard).unwrap();
                    }
                    guard.as_ref().unwrap().clone()
                };
                let _ = send_via_rpc(&writer, msg);
            },
        );

        let worker = Worker::spawn(engine, init_msg, move |event| {
            handler.handle_event(event);
        })?;

        {
            let (lock, cvar) = &*rpc_slot;
            *lock.lock().unwrap() = Some(worker.get_rpc_writer());
            cvar.notify_all();
        }

        Ok(SolverSubprocess {
            _worker: worker,
            control,
            last_progress,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::WorkerError;
    use collomatique_rpc::{
        CmdMsg, SolverIncumbentInfo, SolverProgressData, SolverResultData, SolverStatus,
    };

    fn make_progress_event(
        node_count: u64,
        best_obj: Option<f64>,
        incumbent_solution: Option<Vec<f64>>,
        incumbent_is_fresh: bool,
    ) -> WorkerEvent<NoApp> {
        WorkerEvent::RpcCommand(Ok(CmdMsg::Solver(SolverMsg::Progress(
            SolverProgressData {
                best_obj: best_obj.map(OrderedFloat),
                best_bound: OrderedFloat(0.0),
                node_count,
                solutions_found: u64::from(best_obj.is_some()),
                incumbent_info: best_obj.map(|obj| SolverIncumbentInfo {
                    objective: OrderedFloat(obj),
                    feasible: true,
                }),
                incumbent_solution: incumbent_solution
                    .map(|sol| sol.into_iter().map(OrderedFloat).collect()),
                incumbent_is_fresh,
            },
        ))))
    }

    #[test]
    fn incumbent_cache_preserves_last_solution_and_tracks_freshness() {
        let control = SolverControl::new();
        let last_progress = Arc::new(Mutex::new(None));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_cb = seen.clone();

        let handler = IlpEventHandler::new(
            control,
            last_progress.clone(),
            |_| {},
            move |progress, _ctrl| {
                seen_cb.lock().unwrap().push((
                    progress.incumbent_solution.clone(),
                    progress.incumbent_is_fresh,
                ));
            },
            |_| {},
            |_| {},
        );

        // 1. Before any incumbent arrives
        handler.handle_event(make_progress_event(1, None, None, false));
        // 2. Fresh incumbent arrives
        handler.handle_event(make_progress_event(
            2,
            Some(10.0),
            Some(vec![1.0, 2.0]),
            true,
        ));
        // 3. Heartbeat omits incumbent_solution on the wire -> host cache fills it in, fresh = false
        handler.handle_event(make_progress_event(3, Some(10.0), None, false));
        // 4. Newer fresh incumbent arrives -> cache updated
        handler.handle_event(make_progress_event(
            4,
            Some(8.0),
            Some(vec![3.0, 4.0]),
            true,
        ));
        // 5. Subsequent heartbeat uses the updated cache
        handler.handle_event(make_progress_event(5, Some(8.0), None, false));

        let recorded = seen.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec![
                (None, false),
                (Some(vec![1.0, 2.0]), true),
                (Some(vec![1.0, 2.0]), false),
                (Some(vec![3.0, 4.0]), true),
                (Some(vec![3.0, 4.0]), false),
            ]
        );

        let last = last_progress.lock().unwrap().clone().unwrap();
        assert_eq!(last.incumbent_solution, Some(vec![3.0, 4.0]));
        assert!(!last.incumbent_is_fresh);
    }

    #[test]
    fn solver_control_inject_incumbent_is_latest_wins_and_single_shot() {
        let control = SolverControl::new();
        let cloned = control.clone();

        assert!(!control.is_stopped());
        assert_eq!(
            control.build_progress_response(),
            ResultMsg::SolverControl(true)
        );

        // Latest-wins overwrite before response is built
        control.inject_incumbent(vec![1.0, 0.0]);
        cloned.inject_incumbent(vec![0.0, 1.0]);
        // Non-finite solution must be ignored rather than overwriting with invalid JSON data
        control.inject_incumbent(vec![f64::NAN, 1.0]);

        assert_eq!(
            control.build_progress_response(),
            ResultMsg::SolverControlWithIncumbent {
                keep_going: true,
                incumbent: vec![OrderedFloat(0.0), OrderedFloat(1.0)],
            }
        );

        // Single-shot: next round trip has no pending incumbent
        assert_eq!(
            control.build_progress_response(),
            ResultMsg::SolverControl(true)
        );

        // Stop takes precedence over any pending incumbent
        control.inject_incumbent(vec![2.0, 3.0]);
        cloned.stop();
        assert!(control.is_stopped());
        assert_eq!(
            control.build_progress_response(),
            ResultMsg::SolverControl(false)
        );
    }

    #[test]
    fn progress_callback_can_inject_or_stop_on_same_round_trip() {
        let control = SolverControl::new();
        let last_progress = Arc::new(Mutex::new(None));
        let sent_responses: Arc<Mutex<Vec<ResultMsg<NoApp>>>> = Arc::new(Mutex::new(Vec::new()));
        let sent_cb = sent_responses.clone();

        let handler = IlpEventHandler::new(
            control,
            last_progress,
            |_| {},
            |progress, ctrl| match progress.node_count {
                1 => ctrl.inject_incumbent(vec![1.0, 2.0]),
                3 => ctrl.stop(),
                _ => {}
            },
            |_| {},
            move |msg| sent_cb.lock().unwrap().push(msg),
        );

        handler.handle_event(make_progress_event(1, None, None, false));
        handler.handle_event(make_progress_event(2, None, None, false));
        handler.handle_event(make_progress_event(3, None, None, false));

        let responses = sent_responses.lock().unwrap().clone();
        assert_eq!(
            responses,
            vec![
                ResultMsg::SolverControlWithIncumbent {
                    keep_going: true,
                    incumbent: vec![OrderedFloat(1.0), OrderedFloat(2.0)],
                },
                ResultMsg::SolverControl(true),
                ResultMsg::SolverControl(false),
            ]
        );
    }

    #[test]
    fn anti_deadlock_guard_emits_error_once_on_crash_or_channel_error() {
        // Case 1: Process crash followed by channel error emits IlpStatus::Error exactly once.
        let results_crash: Arc<Mutex<Vec<IlpResult>>> = Arc::new(Mutex::new(Vec::new()));
        let results_crash_cb = results_crash.clone();
        let handler_crash = IlpEventHandler::new(
            SolverControl::new(),
            Arc::new(Mutex::new(None)),
            move |res| results_crash_cb.lock().unwrap().push(res),
            |_, _| {},
            |_| {},
            |_| {},
        );

        handler_crash.handle_event(WorkerEvent::ProcessExited(Some(1)));
        handler_crash.handle_event(WorkerEvent::Error(WorkerError::Channel("eof".into())));
        handler_crash.handle_event(WorkerEvent::ProcessExited(None));

        let crash_res = results_crash.lock().unwrap();
        assert_eq!(crash_res.len(), 1);
        assert_eq!(crash_res[0].status, IlpStatus::Error);
        assert!(crash_res[0].obj_value.is_none());
        assert!(crash_res[0].best_bound.is_none());
        assert_eq!(crash_res[0].node_count, 0);
        assert!(crash_res[0].solution.is_none());

        // Case 2: Channel error before process exit emits IlpStatus::Error exactly once.
        let results_err: Arc<Mutex<Vec<IlpResult>>> = Arc::new(Mutex::new(Vec::new()));
        let results_err_cb = results_err.clone();
        let handler_err = IlpEventHandler::new(
            SolverControl::new(),
            Arc::new(Mutex::new(None)),
            move |res| results_err_cb.lock().unwrap().push(res),
            |_, _| {},
            |_| {},
            |_| {},
        );

        handler_err.handle_event(WorkerEvent::Error(WorkerError::NoConnection(
            "timeout".into(),
        )));
        handler_err.handle_event(WorkerEvent::ProcessExited(Some(137)));

        let err_res = results_err.lock().unwrap();
        assert_eq!(err_res.len(), 1);
        assert_eq!(err_res[0].status, IlpStatus::Error);

        // Case 3: Normal Result followed by ProcessExited and Error must NOT emit Error.
        let results_ok: Arc<Mutex<Vec<IlpResult>>> = Arc::new(Mutex::new(Vec::new()));
        let results_ok_cb = results_ok.clone();
        let acks: Arc<Mutex<Vec<ResultMsg<NoApp>>>> = Arc::new(Mutex::new(Vec::new()));
        let acks_cb = acks.clone();
        let handler_ok = IlpEventHandler::new(
            SolverControl::new(),
            Arc::new(Mutex::new(None)),
            move |res| results_ok_cb.lock().unwrap().push(res),
            |_, _| {},
            |_| {},
            move |msg| acks_cb.lock().unwrap().push(msg),
        );

        handler_ok.handle_event(WorkerEvent::RpcCommand(Ok(CmdMsg::Solver(
            SolverMsg::Result(SolverResultData {
                status: SolverStatus::Optimal,
                obj_value: Some(OrderedFloat(42.0)),
                best_bound: Some(OrderedFloat(42.0)),
                node_count: 7,
                solution: Some(vec![OrderedFloat(1.0)]),
            }),
        ))));
        handler_ok.handle_event(WorkerEvent::ProcessExited(Some(0)));
        handler_ok.handle_event(WorkerEvent::Error(WorkerError::Channel("closed".into())));

        assert_eq!(*acks.lock().unwrap(), vec![ResultMsg::Ack]);
        let ok_res = results_ok.lock().unwrap();
        assert_eq!(ok_res.len(), 1);
        assert_eq!(ok_res[0].status, IlpStatus::Optimal);
        assert_eq!(ok_res[0].obj_value, Some(42.0));
        assert_eq!(ok_res[0].best_bound, Some(42.0));
        assert_eq!(ok_res[0].node_count, 7);
        assert_eq!(ok_res[0].solution, Some(vec![1.0]));
    }

    #[test]
    fn undecodable_and_unexpected_rpc_commands_reply_with_invalid_msg() {
        use collomatique_rpc::{
            RpcDecodeError, SerializedStrategyProgress, StrategyMsg, StrategyProgressRaw,
        };

        let sent = Arc::new(Mutex::new(Vec::new()));
        let sent_cb = sent.clone();
        let handler = IlpEventHandler::new(
            SolverControl::new(),
            Arc::new(Mutex::new(None)),
            |_| {},
            |_, _| {},
            |_| {},
            move |msg| sent_cb.lock().unwrap().push(msg),
        );

        // Undecodable RPC frame -> replies with InvalidMsg
        handler.handle_event(WorkerEvent::RpcCommand(Err(RpcDecodeError::InvalidJson(
            "not-json".into(),
        ))));

        // Valid RPC frame for a non-Solver command -> replies with InvalidMsg
        handler.handle_event(WorkerEvent::RpcCommand(Ok(CmdMsg::Strategy(
            StrategyMsg::Progress(StrategyProgressRaw {
                progress: SerializedStrategyProgress::from("{}".to_string()),
            }),
        ))));

        assert_eq!(
            *sent.lock().unwrap(),
            vec![ResultMsg::InvalidMsg, ResultMsg::InvalidMsg]
        );
    }

    #[test]
    fn graceful_exit_emits_error_only_when_no_prior_result_was_received() {
        // Without a prior SolverMsg::Result, GracefulExit triggers a single Error
        let results_no_res = Arc::new(Mutex::new(Vec::new()));
        let results_no_res_cb = results_no_res.clone();
        let handler_no_res = IlpEventHandler::new(
            SolverControl::new(),
            Arc::new(Mutex::new(None)),
            move |res| results_no_res_cb.lock().unwrap().push(res),
            |_, _| {},
            |_| {},
            |_| {},
        );

        handler_no_res.handle_event(WorkerEvent::GracefulExit);
        handler_no_res.handle_event(WorkerEvent::ProcessExited(Some(0)));

        let emitted = results_no_res.lock().unwrap();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].status, IlpStatus::Error);

        // With a prior SolverMsg::Result, GracefulExit does NOT emit an Error
        let results_with_res = Arc::new(Mutex::new(Vec::new()));
        let results_with_res_cb = results_with_res.clone();
        let handler_with_res = IlpEventHandler::new(
            SolverControl::new(),
            Arc::new(Mutex::new(None)),
            move |res| results_with_res_cb.lock().unwrap().push(res),
            |_, _| {},
            |_| {},
            |_| {},
        );

        handler_with_res.handle_event(WorkerEvent::RpcCommand(Ok(CmdMsg::Solver(
            SolverMsg::Result(SolverResultData {
                status: SolverStatus::Infeasible,
                obj_value: None,
                best_bound: None,
                node_count: 3,
                solution: None,
            }),
        ))));
        handler_with_res.handle_event(WorkerEvent::GracefulExit);
        handler_with_res.handle_event(WorkerEvent::ProcessExited(Some(0)));

        let emitted_ok = results_with_res.lock().unwrap();
        assert_eq!(emitted_ok.len(), 1);
        assert_eq!(emitted_ok[0].status, IlpStatus::Infeasible);
        assert_eq!(emitted_ok[0].node_count, 3);
    }
}
