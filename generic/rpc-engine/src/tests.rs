use std::time::Instant;

use super::ProgressThrottle;

/// `Instant` cannot be built from nothing, so the tests start from a real one
/// and move forward from it. Nothing here reads the clock again.
fn origin() -> Instant {
    Instant::now()
}

#[test]
fn progress_throttle_sends_the_first_event() {
    let mut throttle = ProgressThrottle::new();

    assert!(throttle.should_send(origin(), false));
}

#[test]
fn progress_throttle_drops_events_inside_the_interval() {
    let start = origin();
    let mut throttle = ProgressThrottle::new();

    assert!(throttle.should_send(start, false));
    assert!(!throttle.should_send(start, false));
    assert!(!throttle.should_send(start + ProgressThrottle::MIN_INTERVAL / 2, false));
}

#[test]
fn progress_throttle_sends_again_once_the_interval_has_passed() {
    let start = origin();
    let mut throttle = ProgressThrottle::new();

    assert!(throttle.should_send(start, false));
    assert!(throttle.should_send(start + ProgressThrottle::MIN_INTERVAL, false));

    // The clock restarts from the event that was sent, not from the last one
    // offered, so a burst in between does not bring the next send forward.
    let later = start + ProgressThrottle::MIN_INTERVAL;
    assert!(!throttle.should_send(later + ProgressThrottle::MIN_INTERVAL / 2, false));
    assert!(throttle.should_send(later + ProgressThrottle::MIN_INTERVAL, false));
}

#[test]
fn progress_throttle_never_drops_a_fresh_incumbent() {
    let start = origin();
    let mut throttle = ProgressThrottle::new();

    assert!(throttle.should_send(start, false));

    // Well inside the interval: a heartbeat is dropped, an incumbent is not.
    // The strategies act on incumbents, so losing one to a rate limiter would
    // change what the solve produces, not just how often it reports.
    assert!(!throttle.should_send(start, false));
    assert!(throttle.should_send(start, true));
    assert!(throttle.should_send(start, true));
}

#[test]
fn progress_throttle_incumbent_resets_the_interval() {
    let start = origin();
    let mut throttle = ProgressThrottle::new();

    assert!(throttle.should_send(start, false));

    // An incumbent halfway through the interval is sent, and counts as the
    // last report: the conductor has just heard from us, so the heartbeat that
    // would have been due at `start + MIN_INTERVAL` is not.
    let half = start + ProgressThrottle::MIN_INTERVAL / 2;
    assert!(throttle.should_send(half, true));
    assert!(!throttle.should_send(start + ProgressThrottle::MIN_INTERVAL, false));
    assert!(throttle.should_send(half + ProgressThrottle::MIN_INTERVAL, false));
}

#[test]
fn valid_dual_bound_filters_non_finite_and_sentinels() {
    use super::valid_dual_bound;

    assert_eq!(valid_dual_bound(f64::NAN), None);
    assert_eq!(valid_dual_bound(f64::INFINITY), None);
    assert_eq!(valid_dual_bound(f64::NEG_INFINITY), None);
    assert_eq!(valid_dual_bound(1e30), None);
    assert_eq!(valid_dual_bound(-1e30), None);
    assert_eq!(valid_dual_bound(1e50), None);
    assert_eq!(valid_dual_bound(-1e50), None);
    assert_eq!(valid_dual_bound(f64::MAX), None);

    assert_eq!(valid_dual_bound(0.0), Some(0.0));
    assert_eq!(valid_dual_bound(42.5), Some(42.5));
    assert_eq!(valid_dual_bound(-1234.5), Some(-1234.5));
    assert_eq!(valid_dual_bound(1e29), Some(1e29));
    assert_eq!(valid_dual_bound(-1e29), Some(-1e29));
}

#[test]
fn decode_control_response_handles_all_variants() {
    use super::decode_control_response;
    use collomatique_rpc::{NoApp, ResultMsg, RpcError};
    use ordered_float::OrderedFloat;

    let var_indices = [0usize, 1, 2];

    // Plain continue / stop
    let cont = decode_control_response::<NoApp>(Ok(ResultMsg::SolverControl(true)), &var_indices);
    assert!(cont.keep_going);
    assert!(cont.inject_incumbent.is_none());

    let stop = decode_control_response::<NoApp>(Ok(ResultMsg::SolverControl(false)), &var_indices);
    assert!(!stop.keep_going);
    assert!(stop.inject_incumbent.is_none());

    // Valid incumbent injection
    let inj = decode_control_response::<NoApp>(
        Ok(ResultMsg::SolverControlWithIncumbent {
            keep_going: true,
            incumbent: vec![OrderedFloat(1.0), OrderedFloat(2.5), OrderedFloat(-3.0)],
        }),
        &var_indices,
    );
    assert!(inj.keep_going);
    let cfg = inj.inject_incumbent.expect("valid incumbent must decode");
    assert_eq!(cfg.get(0usize), Some(1.0));
    assert_eq!(cfg.get(1usize), Some(2.5));
    assert_eq!(cfg.get(2usize), Some(-3.0));

    // Wrong length: ignored without stopping the solve
    let wrong_len = decode_control_response::<NoApp>(
        Ok(ResultMsg::SolverControlWithIncumbent {
            keep_going: true,
            incumbent: vec![OrderedFloat(1.0)],
        }),
        &var_indices,
    );
    assert!(wrong_len.keep_going);
    assert!(wrong_len.inject_incumbent.is_none());

    // Non-finite entry: ignored without stopping the solve
    let non_finite = decode_control_response::<NoApp>(
        Ok(ResultMsg::SolverControlWithIncumbent {
            keep_going: true,
            incumbent: vec![OrderedFloat(1.0), OrderedFloat(f64::NAN), OrderedFloat(3.0)],
        }),
        &var_indices,
    );
    assert!(non_finite.keep_going);
    assert!(non_finite.inject_incumbent.is_none());

    let infinite = decode_control_response::<NoApp>(
        Ok(ResultMsg::SolverControlWithIncumbent {
            keep_going: true,
            incumbent: vec![
                OrderedFloat(1.0),
                OrderedFloat(f64::INFINITY),
                OrderedFloat(3.0),
            ],
        }),
        &var_indices,
    );
    assert!(infinite.keep_going);
    assert!(infinite.inject_incumbent.is_none());

    // Stop with incumbent: stops without injecting
    let stop_with_inc = decode_control_response::<NoApp>(
        Ok(ResultMsg::SolverControlWithIncumbent {
            keep_going: false,
            incumbent: vec![OrderedFloat(1.0), OrderedFloat(2.0), OrderedFloat(3.0)],
        }),
        &var_indices,
    );
    assert!(!stop_with_inc.keep_going);
    assert!(stop_with_inc.inject_incumbent.is_none());

    // Unexpected message or RPC error: stops the solve
    let unexpected = decode_control_response::<NoApp>(Ok(ResultMsg::Ack), &var_indices);
    assert!(!unexpected.keep_going);
    assert!(unexpected.inject_incumbent.is_none());

    let wrong_control =
        decode_control_response::<NoApp>(Ok(ResultMsg::StrategyControl(true)), &var_indices);
    assert!(!wrong_control.keep_going);
    assert!(wrong_control.inject_incumbent.is_none());

    let err = decode_control_response::<NoApp>(Err(RpcError::Closed), &var_indices);
    assert!(!err.keep_going);
    assert!(err.inject_incumbent.is_none());
}

#[test]
fn finalize_best_bound_cases() {
    use super::finalize_best_bound;
    use collomatique_ilp::ObjectiveSense;
    use collomatique_ilp::solvers::StopReason;
    use collomatique_rpc::SolverStatus;

    // 0-node Optimal without any bound reported by callbacks or result
    assert_eq!(
        finalize_best_bound(
            &SolverStatus::Optimal,
            ObjectiveSense::Minimize,
            None,
            None,
            Some(15.0),
        ),
        Some(15.0)
    );
    assert_eq!(
        finalize_best_bound(
            &SolverStatus::Optimal,
            ObjectiveSense::Maximize,
            None,
            None,
            Some(15.0),
        ),
        Some(15.0)
    );

    // Proven Optimal tightens a stale root LP bound (e.g. warm-started root proof) to obj
    assert_eq!(
        finalize_best_bound(
            &SolverStatus::Optimal,
            ObjectiveSense::Minimize,
            Some(0.0),
            None,
            Some(150.0),
        ),
        Some(150.0)
    );
    assert_eq!(
        finalize_best_bound(
            &SolverStatus::Optimal,
            ObjectiveSense::Minimize,
            None,
            Some(0.0),
            Some(150.0),
        ),
        Some(150.0)
    );
    assert_eq!(
        finalize_best_bound(
            &SolverStatus::Optimal,
            ObjectiveSense::Maximize,
            Some(300.0),
            None,
            Some(150.0),
        ),
        Some(150.0)
    );
    assert_eq!(
        finalize_best_bound(
            &SolverStatus::Optimal,
            ObjectiveSense::Maximize,
            None,
            Some(300.0),
            Some(150.0),
        ),
        Some(150.0)
    );

    // Clamping floating-point drift on Minimize (b.min(obj))
    assert_eq!(
        finalize_best_bound(
            &SolverStatus::Optimal,
            ObjectiveSense::Minimize,
            Some(15.0001),
            None,
            Some(15.0),
        ),
        Some(15.0)
    );
    assert_eq!(
        finalize_best_bound(
            &SolverStatus::Stopped(StopReason::TimeLimit),
            ObjectiveSense::Minimize,
            Some(12.5),
            Some(10.0),
            Some(15.0),
        ),
        Some(12.5)
    );

    // Clamping floating-point drift on Maximize (b.max(obj))
    assert_eq!(
        finalize_best_bound(
            &SolverStatus::Optimal,
            ObjectiveSense::Maximize,
            Some(14.9999),
            None,
            Some(15.0),
        ),
        Some(15.0)
    );
    assert_eq!(
        finalize_best_bound(
            &SolverStatus::Stopped(StopReason::TimeLimit),
            ObjectiveSense::Maximize,
            Some(18.5),
            Some(20.0),
            Some(15.0),
        ),
        Some(18.5)
    );

    // Falls back to last_best_bound when result_best_bound is missing or sentinel
    assert_eq!(
        finalize_best_bound(
            &SolverStatus::Stopped(StopReason::Callback),
            ObjectiveSense::Minimize,
            Some(-1e50),
            Some(9.0),
            Some(15.0),
        ),
        Some(9.0)
    );

    // Preserves dual bound when stopped before finding any incumbent
    assert_eq!(
        finalize_best_bound(
            &SolverStatus::Stopped(StopReason::TimeLimit),
            ObjectiveSense::Minimize,
            None,
            Some(9.0),
            None,
        ),
        Some(9.0)
    );

    // Does not invent a dual bound for non-Optimal statuses when none is valid
    assert_eq!(
        finalize_best_bound(
            &SolverStatus::Stopped(StopReason::Callback),
            ObjectiveSense::Minimize,
            None,
            None,
            Some(15.0),
        ),
        None
    );
    assert_eq!(
        finalize_best_bound(
            &SolverStatus::Infeasible,
            ObjectiveSense::Minimize,
            None,
            None,
            None,
        ),
        None
    );
    assert_eq!(
        finalize_best_bound(
            &SolverStatus::Error,
            ObjectiveSense::Minimize,
            Some(1e50),
            Some(f64::NEG_INFINITY),
            Some(15.0),
        ),
        None
    );
}

#[test]
fn map_controlled_status_is_lossless() {
    use super::map_controlled_status;
    use collomatique_ilp::solvers::{ControlledSolveStatus, StopReason};
    use collomatique_rpc::SolverStatus;

    assert_eq!(
        map_controlled_status(ControlledSolveStatus::Optimal),
        SolverStatus::Optimal
    );
    assert_eq!(
        map_controlled_status(ControlledSolveStatus::Infeasible),
        SolverStatus::Infeasible
    );
    assert_eq!(
        map_controlled_status(ControlledSolveStatus::Stopped(StopReason::Callback)),
        SolverStatus::Stopped(StopReason::Callback)
    );
    assert_eq!(
        map_controlled_status(ControlledSolveStatus::Stopped(StopReason::TimeLimit)),
        SolverStatus::Stopped(StopReason::TimeLimit)
    );
    assert_eq!(
        map_controlled_status(ControlledSolveStatus::Stopped(
            StopReason::IncumbentTimeLimit
        )),
        SolverStatus::Stopped(StopReason::IncumbentTimeLimit)
    );
    assert_eq!(
        map_controlled_status(ControlledSolveStatus::Error),
        SolverStatus::Error
    );
}

#[test]
fn encode_finite_solution_rejects_non_finite_entries() {
    use super::encode_finite_solution;
    use collomatique_ilp::ConfigData;
    use ordered_float::OrderedFloat;

    let var_indices = [0usize, 1, 2];

    // Finite values (including missing index defaulting to 0.0) encode cleanly
    let valid = ConfigData::new().set(0usize, 1.5).set(2usize, -3.0);
    assert_eq!(
        encode_finite_solution(&valid, &var_indices),
        Some(vec![
            OrderedFloat(1.5),
            OrderedFloat(0.0),
            OrderedFloat(-3.0),
        ])
    );

    // NaN yields None
    let with_nan = ConfigData::new()
        .set(0usize, 1.0)
        .set(1usize, f64::NAN)
        .set(2usize, 2.0);
    assert_eq!(encode_finite_solution(&with_nan, &var_indices), None);

    // +Infinity and -Infinity yield None
    let with_inf = ConfigData::new()
        .set(0usize, 1.0)
        .set(1usize, f64::INFINITY)
        .set(2usize, 2.0);
    assert_eq!(encode_finite_solution(&with_inf, &var_indices), None);

    let with_neg_inf = ConfigData::new()
        .set(0usize, 1.0)
        .set(1usize, 2.0)
        .set(2usize, f64::NEG_INFINITY);
    assert_eq!(encode_finite_solution(&with_neg_inf, &var_indices), None);
}
