//! Domain bridge connecting [`ConfiguredIrModel`] and [`Parameters`] to the generic
//! epoch-based IR heuristic solver (`collomatique-ir-solver`).
//!
//! Provides:
//! - [`build_ir_epoch_plan`]: builds an [`EpochPlan`] tailored to `params` and `ir`
//!   (free group-list epochs first when present, zero group-list epochs when all lists
//!   are fixed/specialized, followed by one epoch per global week in ascending order).
//! - [`decode_ir_solution`]: decodes dense integer base-variable assignments directly
//!   into a validated [`Colloscope`] without routing through `ConfigData<Var>`.
//! - [`solve_configured_ir`] / [`solve_configured_ir_with_events`]: convenience
//!   facades invoking single-thread [`HeuristicSolver`].
//! - [`solve_configured_ir_portfolio`] / [`solve_configured_ir_portfolio_with_events`]:
//!   convenience facades invoking the cooperative multi-seed portfolio on
//!   [`HeuristicSolver`] (falling back directly to single-thread solving when
//!   `resolve_portfolio_threads(config.threads) <= 1`).
//! - [`solve_configured_ir_cooperative`] / [`solve_configured_ir_cooperative_with_events`] /
//!   [`solve_configured_ir_cooperative_with_telemetry`] (native targets only): convenience
//!   facades invoking the bidirectional cooperative IR + exact ILP orchestrator (CoinCBC / HiGHS)
//!   (`collomatique-ir-coop`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

#[cfg(not(target_arch = "wasm32"))]
use collomatique_ir_coop::{
    CooperativeConfig, CooperativeEvent, CooperativeSolveError, EngineExe, solve_ir_cooperative,
    solve_ir_cooperative_with_events, solve_ir_cooperative_with_telemetry,
};
use collomatique_ir_solver::{
    CancelToken, Epoch, EpochPlan, HeuristicConfig, HeuristicSolver, IrSolverEvent, SolveError,
    SolveOutcome,
};
use collomatique_model_ir::BaseVarId;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::ids::{GroupListId, PeriodId, SlotId, StudentId, WeekId};

use crate::ConfiguredIrModel;
use crate::ids::GroupNum;
use crate::tools;
use crate::vars::Var;

/// Derive an ordered [`EpochPlan`] for a [`ConfiguredIrModel`]:
///
/// - For each group list that owns at least one `StudentInGroup` base variable in `ir`,
///   emits one epoch first, ordered by `(group_list_name, group_list_id)` with
///   `visual_week: None` and label `"Listes de groupes : {name}"`. When all group lists
///   are fixed/specialized by `SolveConfig::build_ir`, no `StudentInGroup` variables exist
///   in `ir` so zero group-list epochs are emitted; any root-fixed group-list epoch is
///   skipped in 0 decisions while staying ahead of the week epochs.
/// - For each global week that owns at least one `GroupInInterrogation` base variable in `ir`,
///   emits one epoch in ascending week order with `visual_week: Some(week)` and label
///   `"Semaine {week + 1}"`. Within each week, variables are ordered deterministically by
///   subject display order, slot display order, slot ID, group index, and base-variable index.
pub fn build_ir_epoch_plan(params: &Parameters, ir: &ConfiguredIrModel) -> EpochPlan {
    // Precompute display ordering `(subject_pos, slot_pos)` for deterministic intra-week ordering.
    let mut slot_order: HashMap<SlotId, (usize, usize)> = HashMap::new();
    for (subj_pos, (subject_id, _subject)) in
        params.subjects.ordered_subject_list.iter().enumerate()
    {
        if let Some(slots) = params.slots.slots_for_subject(subject_id) {
            for (slot_pos, (&slot_id, _slot)) in slots.enumerate() {
                slot_order.insert(slot_id, (subj_pos, slot_pos));
            }
        }
    }

    type GroupListVarEntry = (StudentId, usize, usize, BaseVarId);
    type WeekVarEntry = (usize, usize, SlotId, usize, usize, BaseVarId);

    // Group `StudentInGroup` variables by group list.
    let mut group_list_vars: BTreeMap<GroupListId, Vec<GroupListVarEntry>> = BTreeMap::new();
    // Group `GroupInInterrogation` variables by global week index.
    let mut week_vars: BTreeMap<usize, Vec<WeekVarEntry>> = BTreeMap::new();

    for (id, var, _kind) in ir.iter_base_vars() {
        match var {
            Var::StudentInGroup {
                group_list,
                student,
                group,
            } => {
                group_list_vars.entry(*group_list).or_default().push((
                    *student,
                    group.index(),
                    id.index(),
                    id,
                ));
            }
            Var::GroupInInterrogation { slot, week, group } => {
                let (subj_pos, slot_pos) = slot_order
                    .get(slot)
                    .copied()
                    .unwrap_or((usize::MAX, usize::MAX));
                week_vars.entry(week.0).or_default().push((
                    subj_pos,
                    slot_pos,
                    *slot,
                    group.index(),
                    id.index(),
                    id,
                ));
            }
        }
    }

    let mut epochs = Vec::with_capacity(group_list_vars.len() + week_vars.len());

    // Emit group-list epochs sorted by `(name, gl_id)`.
    let mut ordered_group_lists: Vec<(&str, GroupListId, Vec<GroupListVarEntry>)> = group_list_vars
        .into_iter()
        .map(|(gl_id, vars)| {
            let name = params
                .group_lists
                .group_list_map
                .get(&gl_id)
                .map(|gl| gl.params().name.as_str())
                .unwrap_or("");
            (name, gl_id, vars)
        })
        .collect();
    ordered_group_lists.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));

    for (name, _gl_id, mut entries) in ordered_group_lists {
        entries.sort_by_key(|&(student, group_idx, id_idx, _id)| (student, group_idx, id_idx));
        epochs.push(Epoch {
            label: format!("Listes de groupes : {name}"),
            vars: entries.into_iter().map(|(_, _, _, id)| id).collect(),
            visual_week: None,
        });
    }

    // Emit week epochs in ascending global-week order.
    for (w, mut entries) in week_vars {
        entries.sort_by_key(|&(subj_pos, slot_pos, slot, group_idx, id_idx, _id)| {
            (subj_pos, slot_pos, slot, group_idx, id_idx)
        });
        epochs.push(Epoch {
            label: format!("Semaine {}", w + 1),
            vars: entries.into_iter().map(|(_, _, _, _, _, id)| id).collect(),
            visual_week: Some(w),
        });
    }

    EpochPlan { epochs }
}

/// Decode a dense IR base-variable assignment (`base_values[id.index()]`) directly into a
/// [`Colloscope`], merging `fixed_group_lists` and validating all bounds and coordinates
/// against `params`.
///
/// Returns `None` if:
/// - `base_values.len() != ir.num_base_vars()`;
/// - any entry in `fixed_group_lists` references an unknown group list, unknown student, or
///   out-of-range group index;
/// - any base variable value lies outside its declared `VarKind::bounds()`;
/// - a positive `StudentInGroup` assignment conflicts with `fixed_group_lists`, references an
///   unknown group list/student/group, or places the same student in more than one group;
/// - a positive `GroupInInterrogation` assignment references an unknown week, an impossible
///   interrogation cell, a slot without an associated group list on that period, or an invalid
///   `GroupNum`.
pub fn decode_ir_solution(
    params: &Parameters,
    ir: &ConfiguredIrModel,
    fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    base_values: &[i64],
) -> Option<Colloscope> {
    if base_values.len() != ir.num_base_vars() {
        return None;
    }

    let mut group_lists: BTreeMap<GroupListId, BTreeMap<StudentId, u32>> = BTreeMap::new();
    for (&group_list_id, placements) in fixed_group_lists {
        if !params.group_lists.group_list_map.contains(&group_list_id) {
            return None;
        }
        for (&student_id, &group) in placements {
            if !params.students.student_map.contains(&student_id) {
                return None;
            }
            GroupNum::new(params, group_list_id, group as usize)?;
        }
        if !placements.is_empty() {
            group_lists.insert(group_list_id, placements.clone());
        }
    }

    // Global week index -> (PeriodId, WeekId) in canonical walk order.
    let week_info: Vec<(PeriodId, WeekId)> = params
        .walk_weeks()
        .map(|(period_id, week_id, _week)| (period_id, week_id))
        .collect();

    let mut interrogations: BTreeMap<(SlotId, WeekId), BTreeSet<u32>> = BTreeMap::new();

    for (id, var, kind) in ir.iter_base_vars() {
        let value = base_values[id.index()];
        let bounds = kind.bounds();
        if value < bounds.min || value > bounds.max {
            return None;
        }

        match var {
            Var::StudentInGroup {
                group_list,
                student,
                group,
            } => {
                if value <= 0 {
                    continue;
                }
                if !params.group_lists.group_list_map.contains(group_list) {
                    return None;
                }
                if fixed_group_lists.contains_key(group_list) {
                    return None;
                }
                if !params.students.student_map.contains(student) {
                    return None;
                }
                if GroupNum::new(params, *group_list, group.index()).as_ref() != Some(group) {
                    return None;
                }
                let prev = group_lists
                    .entry(*group_list)
                    .or_default()
                    .insert(*student, group.index() as u32);
                if prev.is_some() {
                    // Student assigned to >= 2 groups in the same group list.
                    return None;
                }
            }
            Var::GroupInInterrogation { slot, week, group } => {
                if value <= 0 {
                    continue;
                }
                let &(period_id, week_id) = week_info.get(week.0)?;
                if !params.is_interrogation_possible(*slot, week_id) {
                    return None;
                }
                let expected_gl = tools::group_list_for_slot(params, period_id, *slot)?;
                if GroupNum::new(params, expected_gl, group.index()).as_ref() != Some(group) {
                    return None;
                }
                interrogations
                    .entry((*slot, week_id))
                    .or_default()
                    .insert(group.index() as u32);
            }
        }
    }

    let mut colloscope = Colloscope::default();
    for ((slot_id, week_id), groups) in interrogations {
        colloscope.set_interrogation(slot_id, week_id, groups);
    }
    for (group_list_id, placements) in group_lists {
        colloscope.set_group_list(group_list_id, placements);
    }
    Some(colloscope)
}

/// Solve `ir` with the epoch-based heuristic IR solver, streaming throttled
/// [`IrSolverEvent::Snapshot`]s, verified [`IrSolverEvent::Incumbent`]s, and the terminal
/// [`IrSolverEvent::Finished`] event to `on_event`.
pub fn solve_configured_ir_with_events<F>(
    params: &Parameters,
    ir: &ConfiguredIrModel,
    config: &HeuristicConfig,
    cancel: &CancelToken,
    on_event: F,
) -> Result<SolveOutcome, SolveError>
where
    F: FnMut(IrSolverEvent),
{
    let plan = build_ir_epoch_plan(params, ir);
    HeuristicSolver::solve_with_events(ir, &plan, config, cancel, on_event)
}

/// Convenience wrapper around [`solve_configured_ir_with_events`] ignoring intermediate events.
pub fn solve_configured_ir(
    params: &Parameters,
    ir: &ConfiguredIrModel,
    config: &HeuristicConfig,
    cancel: &CancelToken,
) -> Result<SolveOutcome, SolveError> {
    let plan = build_ir_epoch_plan(params, ir);
    HeuristicSolver::solve(ir, &plan, config, cancel)
}

/// Solve `ir` with the cooperative multi-seed portfolio heuristic solver according to
/// `config.threads`, streaming a strictly-decreasing [`IrSolverEvent::Incumbent`] stream,
/// leader [`collomatique_ir_solver::VisualSnapshot`]s with aggregated portfolio stats,
/// and the terminal [`IrSolverEvent::Finished`] event to `on_event`.
///
/// When `collomatique_ir_solver::resolve_portfolio_threads(config.threads) <= 1`
/// (including always on `wasm32`), delegates directly to the single-thread fast path.
pub fn solve_configured_ir_portfolio_with_events<F>(
    params: &Parameters,
    ir: &ConfiguredIrModel,
    config: &HeuristicConfig,
    cancel: &CancelToken,
    on_event: F,
) -> Result<SolveOutcome, SolveError>
where
    F: FnMut(IrSolverEvent) + Send,
{
    let plan = build_ir_epoch_plan(params, ir);
    HeuristicSolver::solve_portfolio_with_events(ir, &plan, config, cancel, on_event)
}

/// Convenience wrapper around [`solve_configured_ir_portfolio_with_events`] ignoring
/// intermediate events.
pub fn solve_configured_ir_portfolio(
    params: &Parameters,
    ir: &ConfiguredIrModel,
    config: &HeuristicConfig,
    cancel: &CancelToken,
) -> Result<SolveOutcome, SolveError> {
    let plan = build_ir_epoch_plan(params, ir);
    HeuristicSolver::solve_portfolio(ir, &plan, config, cancel)
}

/// Solve `ir` cooperatively using the engine combination configured in `config`
/// (`HybridCooperative`, `HeuristicOnly`, or `ExactOnly`), streaming unified
/// [`CooperativeEvent`] telemetry (`IrSolverEvent`, `ExactStatus`, and normalized batched
/// `ExactLogLines`) to `on_event`.
///
/// `engine` is only used to spawn the isolated solver subprocess when
/// `config.exact_backend == ExactBackend::CoinCbc` and
/// `config.engine_mode != EngineMode::HeuristicOnly`; HiGHS runs in-process without
/// inspecting or spawning `engine`.
///
/// Builds the domain [`EpochPlan`] via [`build_ir_epoch_plan`] and delegates to
/// [`collomatique_ir_coop::solve_ir_cooperative_with_telemetry`].
#[cfg(not(target_arch = "wasm32"))]
pub fn solve_configured_ir_cooperative_with_telemetry<F>(
    params: &Parameters,
    ir: &ConfiguredIrModel,
    engine: &EngineExe,
    config: &CooperativeConfig,
    cancel: &CancelToken,
    on_event: F,
) -> Result<SolveOutcome, CooperativeSolveError>
where
    F: FnMut(CooperativeEvent) + Send,
{
    let plan = build_ir_epoch_plan(params, ir);
    solve_ir_cooperative_with_telemetry(ir, &plan, engine, config, cancel, on_event)
}

/// Solve `ir` cooperatively using the engine combination configured in `config`
/// (`HybridCooperative`, `HeuristicOnly`, or `ExactOnly`), streaming strictly-decreasing
/// [`IrSolverEvent::Incumbent`] events, throttled
/// [`collomatique_ir_solver::VisualSnapshot`] updates, and the single terminal
/// [`IrSolverEvent::Finished`] event to `on_event`.
///
/// `engine` is only used when `config.exact_backend == ExactBackend::CoinCbc` and
/// `config.engine_mode != EngineMode::HeuristicOnly` (HiGHS runs in-process).
///
/// Builds the domain [`EpochPlan`] via [`build_ir_epoch_plan`] and delegates to
/// [`collomatique_ir_coop::solve_ir_cooperative_with_events`].
#[cfg(not(target_arch = "wasm32"))]
pub fn solve_configured_ir_cooperative_with_events<F>(
    params: &Parameters,
    ir: &ConfiguredIrModel,
    engine: &EngineExe,
    config: &CooperativeConfig,
    cancel: &CancelToken,
    on_event: F,
) -> Result<SolveOutcome, CooperativeSolveError>
where
    F: FnMut(IrSolverEvent) + Send,
{
    let plan = build_ir_epoch_plan(params, ir);
    solve_ir_cooperative_with_events(ir, &plan, engine, config, cancel, on_event)
}

/// Convenience wrapper around [`solve_configured_ir_cooperative_with_events`] ignoring
/// intermediate events.
///
/// `engine` is only used for `ExactBackend::CoinCbc` (HiGHS runs in-process).
#[cfg(not(target_arch = "wasm32"))]
pub fn solve_configured_ir_cooperative(
    params: &Parameters,
    ir: &ConfiguredIrModel,
    engine: &EngineExe,
    config: &CooperativeConfig,
    cancel: &CancelToken,
) -> Result<SolveOutcome, CooperativeSolveError> {
    let plan = build_ir_epoch_plan(params, ir);
    solve_ir_cooperative(ir, &plan, engine, config, cancel)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use collomatique_ir_solver::SolveStatus;
    use collomatique_storage::deserialize_data;

    use super::*;
    use crate::{ConfiguredColloscopeEvaluator, SolveConfig};

    #[test]
    fn portfolio_facade_solves_hogwarts_single_and_multi_thread() {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/hogwarts.collomatique");
        let content = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let (inner, _caveats) = deserialize_data(&content).expect("hogwarts should deserialize");
        let params = &inner.params;

        let solve_cfg = SolveConfig::default().sanitize(params);
        let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .expect("SolveConfig::build_ir succeeds on Hogwarts");
        let cfg_eval = ConfiguredColloscopeEvaluator::new(params, &ir, &fixed_groups);

        let verify_solution = |outcome: &SolveOutcome, label: &str| {
            assert_eq!(
                outcome.status,
                SolveStatus::FirstSolutionFound,
                "{label}: expected FirstSolutionFound"
            );
            let sol = outcome
                .best_solution
                .as_ref()
                .unwrap_or_else(|| panic!("{label}: expected a verified solution"));
            let colloscope = decode_ir_solution(params, &ir, &fixed_groups, &sol.base_values)
                .unwrap_or_else(|| panic!("{label}: decoded colloscope must be valid"));
            cfg_eval
                .validate_compatible(params, &colloscope, &fixed_groups)
                .unwrap_or_else(|e| panic!("{label}: incompatible colloscope: {e:?}"));
            let blame = cfg_eval.check(&colloscope);
            assert!(
                blame.is_empty(),
                "{label}: expected 0 hard violations, got {}: {:?}",
                blame.len(),
                blame.iter().take(5).collect::<Vec<_>>()
            );
        };

        // 1. Single-thread portfolio fast path (`threads: Some(1)`).
        let cfg_single = HeuristicConfig {
            stop_on_first_solution: true,
            time_limit_ms: Some(15_000),
            threads: Some(1),
            ..Default::default()
        };
        let outcome_single =
            solve_configured_ir_portfolio(params, &ir, &cfg_single, &CancelToken::new())
                .expect("single-thread portfolio facade succeeds");
        verify_solution(&outcome_single, "threads=1");

        // 2. Multi-thread portfolio (`threads: Some(2)`) with events.
        let cfg_multi = HeuristicConfig {
            stop_on_first_solution: true,
            time_limit_ms: Some(15_000),
            threads: Some(2),
            ..Default::default()
        };
        let mut incumbent_events = 0usize;
        let mut finished_events = 0usize;
        let outcome_multi_events = solve_configured_ir_portfolio_with_events(
            params,
            &ir,
            &cfg_multi,
            &CancelToken::new(),
            |ev| match ev {
                IrSolverEvent::Incumbent(_) => incumbent_events += 1,
                IrSolverEvent::Finished(_) => finished_events += 1,
                IrSolverEvent::Snapshot(_) => {}
            },
        )
        .expect("multi-thread portfolio facade with events succeeds");
        verify_solution(&outcome_multi_events, "threads=2 with_events");
        assert!(
            incumbent_events >= 1,
            "expected at least one Incumbent event"
        );
        assert_eq!(finished_events, 1, "expected exactly one Finished event");

        // 3. Multi-thread portfolio (`threads: Some(2)`) without events.
        let outcome_multi =
            solve_configured_ir_portfolio(params, &ir, &cfg_multi, &CancelToken::new())
                .expect("multi-thread portfolio facade without events succeeds");
        verify_solution(&outcome_multi, "threads=2 no_events");

        // 4. Invalid thread count (`threads: Some(0)`) is rejected by config validation.
        let cfg_invalid = HeuristicConfig {
            threads: Some(0),
            ..Default::default()
        };
        let err = solve_configured_ir_portfolio(params, &ir, &cfg_invalid, &CancelToken::new())
            .expect_err("threads=0 must return InvalidConfig");
        assert!(
            matches!(err, SolveError::InvalidConfig(_)),
            "expected SolveError::InvalidConfig, got {err:?}"
        );
        let err_events = solve_configured_ir_portfolio_with_events(
            params,
            &ir,
            &cfg_invalid,
            &CancelToken::new(),
            |_| {},
        )
        .expect_err("threads=0 with_events must return InvalidConfig");
        assert!(
            matches!(err_events, SolveError::InvalidConfig(_)),
            "expected SolveError::InvalidConfig, got {err_events:?}"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn cooperative_facade_heuristic_only_and_validation() {
        use collomatique_ir_coop::EngineMode;

        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/hogwarts.collomatique");
        let content = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let (inner, _caveats) = deserialize_data(&content).expect("hogwarts should deserialize");
        let params = &inner.params;

        let solve_cfg = SolveConfig::default().sanitize(params);
        let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .expect("SolveConfig::build_ir succeeds on Hogwarts");
        let cfg_eval = ConfiguredColloscopeEvaluator::new(params, &ir, &fixed_groups);

        // Nonexistent EngineExe proves HeuristicOnly never spawns a subprocess.
        let bogus_engine = EngineExe::Explicit(PathBuf::from(
            "/nonexistent/collomatique-engine-must-never-be-spawned",
        ));

        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HeuristicOnly,
            total_threads: Some(2),
            ..Default::default()
        };
        cfg.heuristic.stop_on_first_solution = true;
        cfg.heuristic.time_limit_ms = Some(15_000);

        let mut incumbent_events = 0usize;
        let mut finished_events = 0usize;
        let outcome = solve_configured_ir_cooperative_with_events(
            params,
            &ir,
            &bogus_engine,
            &cfg,
            &CancelToken::new(),
            |ev| match ev {
                IrSolverEvent::Incumbent(_) => incumbent_events += 1,
                IrSolverEvent::Finished(_) => finished_events += 1,
                IrSolverEvent::Snapshot(_) => {}
            },
        )
        .expect("HeuristicOnly cooperative facade with events succeeds");

        assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
        assert!(incumbent_events >= 1);
        assert_eq!(finished_events, 1);
        let sol = outcome
            .best_solution
            .as_ref()
            .expect("expected a verified solution");
        let colloscope = decode_ir_solution(params, &ir, &fixed_groups, &sol.base_values)
            .expect("decoded colloscope must be valid");
        cfg_eval
            .validate_compatible(params, &colloscope, &fixed_groups)
            .expect("compatible colloscope");
        assert!(
            cfg_eval.check(&colloscope).is_empty(),
            "expected 0 hard violations"
        );

        let outcome_no_events =
            solve_configured_ir_cooperative(params, &ir, &bogus_engine, &cfg, &CancelToken::new())
                .expect("HeuristicOnly cooperative facade without events succeeds");
        assert_eq!(outcome_no_events.status, SolveStatus::FirstSolutionFound);
        assert!(outcome_no_events.best_solution.is_some());

        // Telemetry facade in HeuristicOnly emits only Solver events and ends with Finished.
        let mut tel_events = Vec::new();
        let outcome_tel = solve_configured_ir_cooperative_with_telemetry(
            params,
            &ir,
            &bogus_engine,
            &cfg,
            &CancelToken::new(),
            |ev| tel_events.push(ev),
        )
        .expect("HeuristicOnly cooperative telemetry facade succeeds");
        assert_eq!(outcome_tel.status, SolveStatus::FirstSolutionFound);
        assert!(outcome_tel.best_solution.is_some());
        assert!(
            tel_events
                .iter()
                .all(|ev| matches!(ev, CooperativeEvent::Solver(_))),
            "HeuristicOnly telemetry facade must not emit ExactStatus or ExactLogLines"
        );
        assert!(matches!(
            tel_events.last(),
            Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out)))
                if out.status == SolveStatus::FirstSolutionFound
        ));

        // Validation errors propagate before solving or spawning.
        let bad_threads = CooperativeConfig {
            total_threads: Some(0),
            ..Default::default()
        };
        let err = solve_configured_ir_cooperative(
            params,
            &ir,
            &bogus_engine,
            &bad_threads,
            &CancelToken::new(),
        )
        .expect_err("total_threads=0 must return InvalidConfig");
        assert!(
            matches!(err, CooperativeSolveError::InvalidConfig(_)),
            "expected CooperativeSolveError::InvalidConfig, got {err:?}"
        );

        let mut bad_heuristic = CooperativeConfig {
            engine_mode: EngineMode::HeuristicOnly,
            ..Default::default()
        };
        bad_heuristic.heuristic.luby_unit = 0;
        let err_h = solve_configured_ir_cooperative_with_events(
            params,
            &ir,
            &bogus_engine,
            &bad_heuristic,
            &CancelToken::new(),
            |_| {},
        )
        .expect_err("luby_unit=0 must return Solve(InvalidConfig)");
        assert!(
            matches!(
                err_h,
                CooperativeSolveError::Solve(SolveError::InvalidConfig(_))
            ),
            "expected Solve(InvalidConfig), got {err_h:?}"
        );
    }
}
