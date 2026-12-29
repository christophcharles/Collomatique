use anyhow::anyhow;
use collomatique_rpc::{
    AppProtocol, CmdMsg, InitMsg, ResultMsg, SerializedIlpProblem, SerializedStrategyRequest,
    SolverIncumbentInfo, SolverMsg, SolverProgressData, SolverResultData, SolverStatus,
    StrategyMsg, StrategyResultData, StrategyStatus, send_command,
};

#[cfg(test)]
mod tests;

/// Rate limiter for the solver's progress reports.
///
/// Each report is a blocking RPC round trip up to the conductor, and a solve
/// whose tree search restarts fires tens of thousands of events — around 19600
/// in the epoch that motivated this. Everything downstream of a report (the
/// strategies' distance cutoff, the debug view) is fine at 10 Hz.
///
/// This throttles reporting only. The solver's own time limits are checked on
/// every event, inside the solver and above the closure this guards, so they
/// keep their full resolution.
struct ProgressThrottle {
    last_sent: Option<std::time::Instant>,
}

impl ProgressThrottle {
    const MIN_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);

    fn new() -> Self {
        ProgressThrottle { last_sent: None }
    }

    /// Whether to report the event happening at `now`.
    ///
    /// `fresh_incumbent` must be true exactly when the event brought an
    /// incumbent that has not been reported yet. A strategy acts on those, so
    /// they are never dropped, however fast they arrive.
    fn should_send(&mut self, now: std::time::Instant, fresh_incumbent: bool) -> bool {
        let due = self
            .last_sent
            .is_none_or(|sent| now.duration_since(sent) >= Self::MIN_INTERVAL);
        if !due && !fresh_incumbent {
            return false;
        }
        self.last_sent = Some(now);
        true
    }
}

const DUAL_BOUND_SENTINEL: f64 = 1e30;

/// Filters out non-finite values and CBC's large sentinel bounds (`±1e50` / `COIN_DBL_MAX`).
fn valid_dual_bound(b: f64) -> Option<f64> {
    if b.is_finite() && b.abs() < DUAL_BOUND_SENTINEL {
        Some(b)
    } else {
        None
    }
}

fn encode_finite_values(
    var_indices: &[usize],
    get_val: impl Fn(usize) -> f64,
) -> Option<Vec<ordered_float::OrderedFloat<f64>>> {
    let mut out = Vec::with_capacity(var_indices.len());
    for &i in var_indices {
        let v = get_val(i);
        if !v.is_finite() {
            return None;
        }
        out.push(ordered_float::OrderedFloat(v));
    }
    Some(out)
}

/// Encodes a `ConfigData<usize>` in `var_indices` order for JSON RPC transport,
/// returning `None` if any value is non-finite.
fn encode_finite_solution(
    cfg: &collomatique_ilp::ConfigData<usize>,
    var_indices: &[usize],
) -> Option<Vec<ordered_float::OrderedFloat<f64>>> {
    encode_finite_values(var_indices, |i| cfg.get(i).unwrap_or(0.0))
}

/// Maps `ControlledSolveStatus` losslessly into `SolverStatus`.
fn map_controlled_status(status: collomatique_ilp::solvers::ControlledSolveStatus) -> SolverStatus {
    use collomatique_ilp::solvers::ControlledSolveStatus;
    match status {
        ControlledSolveStatus::Optimal => SolverStatus::Optimal,
        ControlledSolveStatus::Infeasible => SolverStatus::Infeasible,
        ControlledSolveStatus::Stopped(reason) => SolverStatus::Stopped(reason),
        ControlledSolveStatus::Error => SolverStatus::Error,
    }
}

/// Decodes the host's RPC answer to a progress report into a typed `ControlResponse`.
///
/// Any transport error or unexpected message stops the solve. A malformed incumbent
/// (wrong length or non-finite values) is silently dropped without aborting the solve.
fn decode_control_response<P: AppProtocol>(
    response: Result<ResultMsg<P>, collomatique_rpc::RpcError>,
    var_indices: &[usize],
) -> collomatique_ilp::solvers::ControlResponse<usize> {
    use collomatique_ilp::solvers::ControlResponse;
    match response {
        Ok(ResultMsg::SolverControl(keep_going)) => ControlResponse {
            keep_going,
            inject_incumbent: None,
        },
        Ok(ResultMsg::SolverControlWithIncumbent {
            keep_going,
            incumbent,
        }) => {
            let inject_incumbent = if keep_going
                && incumbent.len() == var_indices.len()
                && incumbent.iter().all(|v| v.into_inner().is_finite())
            {
                let raw: Vec<f64> = incumbent.into_iter().map(|v| v.into_inner()).collect();
                Some(collomatique_ilp::solution_to_config_data(&raw, var_indices))
            } else {
                None
            };
            ControlResponse {
                keep_going,
                inject_incumbent,
            }
        }
        _ => ControlResponse::stop(),
    }
}

/// Computes the final reported dual bound from the solver's terminal bound and the last
/// callback bound, tightening to `Some(obj)` whenever global optimality is proven
/// (`SolverStatus::Optimal`) and clamping floating-point drift against `obj_value`
/// (`b.min(obj)` for `Minimize`, `b.max(obj)` for `Maximize`) for non-optimal outcomes.
fn finalize_best_bound(
    status: &SolverStatus,
    obj_sense: collomatique_ilp::ObjectiveSense,
    result_best_bound: Option<f64>,
    last_best_bound: Option<f64>,
    obj_value: Option<f64>,
) -> Option<f64> {
    use collomatique_ilp::ObjectiveSense;

    let candidate = result_best_bound
        .and_then(valid_dual_bound)
        .or_else(|| last_best_bound.and_then(valid_dual_bound));

    match (candidate, status, obj_value.filter(|v| v.is_finite())) {
        (_, SolverStatus::Optimal, Some(obj)) => Some(obj),
        (Some(b), _, Some(obj)) => Some(match obj_sense {
            ObjectiveSense::Minimize => b.min(obj),
            ObjectiveSense::Maximize => b.max(obj),
        }),
        (Some(b), _, None) => Some(b),
        (None, _, _) => None,
    }
}

pub fn send_exit() {
    // The last thing this process does, so there is nothing left to abandon if
    // it fails; the host learns the same thing from the channel closing.
    if let Err(e) = collomatique_rpc::send_graceful_exit() {
        eprintln!("Erreur à l'envoi du message de sortie : {e}");
    }
}

// `P` only names the channel's protocol; nothing here sends or expects an `App`
// frame. It is carried so that one channel keeps one protocol from its init
// message to its last answer, rather than switching to `NoApp` halfway.
fn solve_ilp<P: AppProtocol>(serialized: SerializedIlpProblem) -> Result<(), anyhow::Error> {
    use collomatique_ilp::solvers::collo_cbc::ColloCbcSolver;
    use collomatique_ilp::solvers::{
        ControlResponse, ProgressBounds, ProgressIncumbentData, ProgressIncumbentInfo,
        ProgressStats, Solver, WarmSolver,
    };
    use collomatique_ilp::{DefaultRepr, ObjectiveSense, ProblemBuilder};
    use ordered_float::OrderedFloat;

    let t_decode = std::time::Instant::now();
    let request = collomatique_rpc::IlpSolveRequest::from(serialized);
    eprintln!("Request decoded ({:.2?})", t_decode.elapsed());

    eprintln!("Building problem from desc...");
    let t_build = std::time::Instant::now();
    let problem = ProblemBuilder::<usize, (), DefaultRepr<usize>>::from_desc(request.problem_desc)
        .build()
        .map_err(|e| anyhow!("Failed to build problem from desc: {:?}", e))?;
    eprintln!("Problem built ({:.2?})", t_build.elapsed());

    let solver = ColloCbcSolver::with_disable_logging(request.disable_logging)
        .with_disable_heuristics(request.disable_heuristics);
    let obj_sense = problem.get_objective().get_sense();

    let num_vars = problem.get_variables().len();
    let var_indices: Vec<usize> = (0..num_vars).collect();

    let t_model = std::time::Instant::now();
    let model = if let Some(ref warm_start) = request.warm_start {
        let hint = collomatique_ilp::solution_to_config_data(warm_start, &var_indices);
        solver.build_warm_model(&problem, &hint)
    } else {
        solver.build_model(&problem)
    };
    eprintln!("Solver model built ({:.2?})", t_model.elapsed());

    let mut last_best_bound: Option<f64> = None;
    let mut last_node_count = 0u64;

    let mut throttle = ProgressThrottle::new();
    // What we answer on an event we do not report: the parent's last word on
    // whether to carry on. Before the first round trip that is "carry on".
    let mut last_control = true;

    eprintln!("Solving...");
    let t_solve = std::time::Instant::now();
    // Both time limits are enforced by the solver itself; the callback reports
    // progress, relays the parent's stop request, and forwards any live-injected
    // incumbent back into CBC.
    let result = model.solve_with_time_limits_and_control(
        request.time_limit,
        request.incumbent_time_limit,
        |progress| {
            // These two feed the final result, so they track every event
            // whether or not it is reported upstream.
            if let Some(b) = valid_dual_bound(progress.best_bound()) {
                last_best_bound = Some(b);
            }
            last_node_count = progress.nodes();

            let is_fresh = progress.incumbent_is_fresh();
            if !throttle.should_send(std::time::Instant::now(), is_fresh) {
                return ControlResponse {
                    keep_going: last_control,
                    inject_incumbent: None,
                };
            }

            // Early tick events can carry `-f64::INFINITY`, which JSON would
            // serialize as `null` and fail to decode. Fall back to a finite
            // CBC-style sentinel until a real dual bound arrives.
            let wire_bound = last_best_bound.unwrap_or(match obj_sense {
                ObjectiveSense::Minimize => -1e50,
                ObjectiveSense::Maximize => 1e50,
            });

            let incumbent_solution = if is_fresh {
                progress
                    .incumbent_data()
                    .and_then(|cfg| encode_finite_solution(cfg, &var_indices))
            } else {
                None
            };

            let progress_data = SolverProgressData {
                best_obj: progress
                    .best_objective()
                    .filter(|v| v.is_finite())
                    .map(OrderedFloat),
                best_bound: OrderedFloat(wire_bound),
                node_count: progress.nodes(),
                solutions_found: progress.solutions(),
                incumbent_info: progress
                    .incumbent_info()
                    .filter(|info| info.objective.is_finite())
                    .map(|info| SolverIncumbentInfo {
                        objective: OrderedFloat(info.objective),
                        feasible: info.feasible,
                    }),
                incumbent_is_fresh: is_fresh && incumbent_solution.is_some(),
                incumbent_solution,
            };

            let response = send_command(CmdMsg::<P>::Solver(SolverMsg::Progress(progress_data)));
            let control = decode_control_response(response, &var_indices);
            last_control = control.keep_going;
            control
        },
    );

    eprintln!("Solve finished ({:.2?})", t_solve.elapsed());

    let t_encode = std::time::Instant::now();
    let status = map_controlled_status(result.status);

    let obj_value_f64 = result
        .config
        .as_ref()
        .map(|c| c.eval())
        .filter(|v| v.is_finite());
    let obj_value = obj_value_f64.map(OrderedFloat);

    let best_bound = finalize_best_bound(
        &status,
        obj_sense,
        result.best_bound,
        last_best_bound,
        obj_value_f64,
    )
    .map(OrderedFloat);

    let solution = result
        .config
        .as_ref()
        .and_then(|config| encode_finite_values(&var_indices, |i| config.get(i).unwrap_or(0.0)));

    let result_data = SolverResultData {
        status,
        obj_value,
        best_bound,
        node_count: last_node_count,
        solution,
    };

    eprintln!("Result encoded ({:.2?})", t_encode.elapsed());

    eprintln!("Sending result...");
    let t_send = std::time::Instant::now();
    send_command(CmdMsg::<P>::Solver(SolverMsg::Result(result_data)))
        .map_err(|e| anyhow!("Error sending SolverResult: {}", e))?;
    eprintln!("Result sent ({:.2?})", t_send.elapsed());

    Ok(())
}

// `P` is carried for the same reason as in `solve_ilp` above.
fn run_strategy<P: AppProtocol>(
    serialized: SerializedStrategyRequest,
) -> Result<(), anyhow::Error> {
    use collomatique_ilp_modeler::InternalVar;
    use collomatique_rpc::{SerializedStrategyProgress, StrategyProgressRaw};
    use collomatique_strategies::{
        Strategy, StrategyContext, StrategyPayload, StrategyProgress, StrategyRequest,
        VarOrderSerializable,
    };
    use collomatique_subprocesses::{EngineExe, SubprocessSolveBackend};
    use ordered_float::OrderedFloat;
    use std::sync::Arc;

    let request_str: String = serialized.into();
    let t_decode = std::time::Instant::now();
    let request = StrategyRequest::deserialize(&request_str)
        .map_err(|e| anyhow!("Failed to deserialize strategy request: {e}"))?;
    eprintln!(
        "Strategy request decoded: {} bytes ({:.2?})",
        request_str.len(),
        t_decode.elapsed()
    );

    eprintln!("Building model from desc...");
    let t_model = std::time::Instant::now();
    let (model, var_order) = request.model_desc.to_model();
    eprintln!("Model built from desc ({:.2?})", t_model.elapsed());

    let warm_start = request
        .warm_start
        .as_ref()
        .map(|raw| collomatique_ilp::solution_to_config_data(raw, &var_order));

    // Reconstruct the typed payload from its erased form against this subprocess's var_order,
    // mirroring how progress is erased on the way back out.
    let payload = <StrategyPayload<usize, usize> as VarOrderSerializable<
        InternalVar<usize, usize>,
    >>::from_data(&request.payload, &var_order)
    .unwrap_or_else(|e| match e {});

    // Nested workers spawned from inside the engine process: `Current` is right even when
    // this engine was itself launched by explicit path, since `current_exe()` here is the
    // very binary that was named.
    //
    // Each one binds its own listener and sets COLLOMATIQUE_RPC_CHANNEL for the child it
    // spawns, overriding the value this process inherited. So a nested worker talks to this
    // engine, not past it to the GUI.
    let backend = Arc::new(SubprocessSolveBackend::new(EngineExe::Current));
    let strategy_name = request.strategy.name();
    let on_echo: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |line: String| {
        eprint!("[{strategy_name} strategy] {}", line);
    });
    let ctx = StrategyContext::with_echo(backend, on_echo);

    let progress_callback = |progress: StrategyProgress<InternalVar<usize, usize>>| -> bool {
        // Erase the typed progress to its serializable form for the IPC barrier.
        let data =
            VarOrderSerializable::into_data(&progress, &var_order).unwrap_or_else(|e| match e {});
        eprintln!("[{strategy_name} strategy progress] {data}");
        let serialized_progress = data.serialize();
        let progress_raw = StrategyProgressRaw {
            progress: SerializedStrategyProgress::from(serialized_progress),
        };
        let response = send_command(CmdMsg::<P>::Strategy(StrategyMsg::Progress(progress_raw)));
        match response {
            Ok(ResultMsg::StrategyControl(cont)) => cont,
            _ => false,
        }
    };

    let rt = tokio::runtime::Runtime::new().unwrap();
    eprintln!("Running strategy...");
    let outcome = rt
        .block_on(request.strategy.run_with_callback(
            &ctx,
            &model,
            warm_start,
            payload,
            &progress_callback,
        ))
        .map_err(|e| anyhow!("Strategy failed: {e}"))?;

    let status = match outcome.status {
        collomatique_strategies::SolveStatus::Optimal => StrategyStatus::Optimal,
        collomatique_strategies::SolveStatus::Infeasible => StrategyStatus::Infeasible,
        collomatique_strategies::SolveStatus::Stopped(reason) => StrategyStatus::Stopped(reason),
        collomatique_strategies::SolveStatus::Error => StrategyStatus::Error,
    };

    let solution = outcome.solution.map(|config| {
        var_order
            .iter()
            .map(|iv: &InternalVar<usize, usize>| {
                OrderedFloat(config.get(iv.clone()).unwrap_or(0.0))
            })
            .collect::<Vec<_>>()
    });

    let result_data = StrategyResultData {
        status,
        objective: outcome.objective.map(OrderedFloat),
        best_bound: outcome.best_bound.map(OrderedFloat),
        solution,
    };

    eprintln!("Sending strategy result...");
    send_command(CmdMsg::<P>::Strategy(StrategyMsg::Result(result_data)))
        .map_err(|e| anyhow!("Error sending StrategyResult: {e}"))?;

    Ok(())
}

/// Main RPC Engine function
///
/// Runs the RPC engine on the channel named in the environment by whoever
/// spawned it. `SolveIlp` and `RunStrategy` are answered here; an `App` init
/// message is handed to `app_handler`, which is the application's half of the
/// engine.
///
/// A channel carries one job from start to finish, so `app_handler` is called
/// at most once and takes ownership of what it is given.
pub fn run_engine<P, F>(app_handler: F) -> Result<(), anyhow::Error>
where
    P: AppProtocol,
    F: FnOnce(P::Init) -> Result<(), anyhow::Error>,
{
    // Insurance for the Unix subprocess-teardown mechanism: children die when their
    // parent dies because closing the parent-held pty master hangs up the child's
    // controlling terminal, delivering SIGHUP (default disposition: terminate). Reset
    // SIGHUP to SIG_DFL up front so that a signal handler installed by a linked library
    // (e.g. a future CBC build) can never leave a worker alive through the hangup.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_DFL);
    }

    // Before anything else: the protocol lives on its own channel, and nothing
    // below can say a word until this process has joined it. stdout and stderr
    // stay what they look like — output for whoever is watching.
    collomatique_rpc::connect_channel()
        .map_err(|e| anyhow!("Impossible de rejoindre le canal RPC : {e}"))?;

    eprintln!("Waiting for initial payload...");
    // Covers the whole wait plus the decode: the parent may not have finished
    // writing yet, so this is an upper bound on the channel's own cost, not a
    // measurement of deserialization alone.
    let t_payload = std::time::Instant::now();
    let init_msg = collomatique_rpc::receive_init::<P>()
        .map_err(|e| anyhow!("Unknown initial payload: {}", e))?;
    eprintln!("Payload received! ({:.2?})", t_payload.elapsed());

    match init_msg {
        InitMsg::SolveIlp(serialized) => {
            solve_ilp::<P>(serialized)?;
        }
        InitMsg::RunStrategy(serialized) => {
            run_strategy::<P>(serialized)?;
        }
        InitMsg::App(app) => {
            app_handler(app)?;
        }
    }

    eprintln!("Exiting...");
    send_exit();

    Ok(())
}
