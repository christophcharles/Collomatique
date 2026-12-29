//! Real-document integration tests and release benchmark for the epoch-based IR
//! heuristic solver bridged by `collomatique_constraints_colloscopes::ir_solve`.
//!
//! Run unit/integration tests:
//! ```bash
//! cargo test -p collomatique-constraints-colloscopes --test ir_solver_real -- --nocapture
//! ```
//!
//! Run the ignored release benchmark (Hogwarts fixed & free groups + synthetic 48s & tight 33s classes):
//! ```bash
//! cargo test --release -p collomatique-constraints-colloscopes --test ir_solver_real -- --ignored --nocapture
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use collomatique_constraints_colloscopes::{
    BuildMode, ColloscopeEvaluator, ConfiguredColloscopeEvaluator, GroupListRecompute,
    PeriodSolveData, SolveConfig, Var, build_ir_epoch_plan, decode_ir_solution,
    solve_configured_ir, solve_configured_ir_portfolio, solve_configured_ir_portfolio_with_events,
    solve_configured_ir_with_events,
};
use collomatique_ir_solver::{
    CancelToken, HeuristicConfig, IncumbentSolution, IrSolverEvent, SolveOutcome, SolveStatus,
    SolverPhase,
};
use collomatique_state::{AppState, traits::Manager};
use collomatique_state_colloscopes::balancing::BalancingOptions;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
use collomatique_state_colloscopes::ids::{GroupListId, Id, StudentId, WeekId};
use collomatique_state_colloscopes::incompats::Incompatibility;
use collomatique_state_colloscopes::settings::Limits;
use collomatique_state_colloscopes::slots::Slot;
use collomatique_state_colloscopes::soft_param::SoftParam;
use collomatique_state_colloscopes::students::Student;
use collomatique_state_colloscopes::teachers::Teacher;
use collomatique_state_colloscopes::week_patterns::WeekPattern;
use collomatique_state_colloscopes::weeks::WeekDesc;
use collomatique_state_colloscopes::{
    AssignmentOp, BalancingOp, Data, GroupListOp, IncompatLevel, IncompatOp, InnerData, NewId,
    NonEmptyRangeInclusive, Op, PeriodOp, SettingsOp, SlotOp, StudentOp, Subject,
    SubjectInterrogationParameters, SubjectOp, SubjectParameters, SubjectPeriodicity, TeacherOp,
    WeekOp, WeekPatternOp,
};
use collomatique_storage::deserialize_data;
use collomatique_time::{NonZeroMinutes, SlotStart, SlotWithDuration, Weekday, WholeMinuteTime};

macro_rules! apply_new {
    ($app:expr, $op:expr, $variant:path, $msg:expr) => {{
        match $app.apply($op, $msg.into()).expect($msg) {
            Some($variant(id)) => id,
            other => panic!("{}: unexpected id {:?}", $msg, other),
        }
    }};
}

macro_rules! apply_ok {
    ($app:expr, $op:expr, $msg:expr) => {{
        $app.apply($op, $msg.into()).expect($msg);
    }};
}

fn load_hogwarts() -> InnerData {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/hogwarts.collomatique");
    let content = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let (inner, _caveats) = deserialize_data(&content).expect("hogwarts should deserialize");
    inner
}

fn load_fixture(name: &str) -> InnerData {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let content = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let (inner, _caveats) =
        deserialize_data(&content).unwrap_or_else(|e| panic!("cannot decode {name}: {e}"));
    inner
}

fn all_group_lists_free_config(params: &Parameters) -> SolveConfig {
    let mut cfg = SolveConfig::default().sanitize(params);
    for gd in cfg.group_lists.values_mut() {
        gd.recompute = Some(GroupListRecompute {
            previous_values_as_objective: false,
        });
    }
    cfg
}

fn encode_colloscope_to_ir_base_values(
    params: &Parameters,
    ir: &collomatique_constraints_colloscopes::ConfiguredIrModel,
    colloscope: &Colloscope,
) -> Vec<i64> {
    let week_ids: Vec<WeekId> = params.walk_weeks().map(|(_p, w, _d)| w).collect();
    let mut values = vec![0i64; ir.num_base_vars()];
    for (id, var, _kind) in ir.iter_base_vars() {
        match var {
            Var::StudentInGroup {
                group_list,
                student,
                group,
            } => {
                if colloscope
                    .group_list(*group_list)
                    .and_then(|m| m.get(student))
                    .is_some_and(|&g| g as usize == group.index())
                {
                    values[id.index()] = 1;
                }
            }
            Var::GroupInInterrogation { slot, week, group } => {
                let week_id = week_ids[week.0];
                if colloscope
                    .interrogation(*slot, week_id)
                    .is_some_and(|gs| gs.contains(&(group.index() as u32)))
                {
                    values[id.index()] = 1;
                }
            }
        }
    }
    values
}

#[test]
fn epoch_plan_hogwarts_fixed_vs_free_group_lists() {
    let inner = load_hogwarts();
    let params = &inner.params;

    // 1. Default config: all group lists are fixed/specialized -> 0 group-list epochs.
    let fixed_cfg = SolveConfig::default().sanitize(params);
    let fixed_ir = fixed_cfg
        .build_ir(&inner, &mut |_| {})
        .expect("fixed build_ir succeeds");
    let fixed_plan = build_ir_epoch_plan(params, &fixed_ir);

    assert!(
        !fixed_plan.epochs.is_empty(),
        "Hogwarts fixed IR must have week epochs"
    );
    assert!(
        fixed_plan.epochs.iter().all(|e| e.visual_week.is_some()),
        "all epochs must be week epochs when all group lists are fixed"
    );
    // Ascending visual_week and matching "Semaine {w + 1}" labels.
    let mut prev_week: Option<usize> = None;
    let mut seen_vars = BTreeSet::new();
    for epoch in &fixed_plan.epochs {
        let w = epoch.visual_week.expect("week epoch has visual_week");
        assert_eq!(epoch.label, format!("Semaine {}", w + 1));
        if let Some(pw) = prev_week {
            assert!(w > pw, "week epochs must be strictly ascending");
        }
        prev_week = Some(w);
        assert!(!epoch.vars.is_empty());
        for &vid in &epoch.vars {
            assert!(seen_vars.insert(vid), "duplicate var in fixed plan");
            let (var, _) = &fixed_ir.base_vars()[vid.index()];
            assert!(
                matches!(var, Var::GroupInInterrogation { week, .. } if week.0 == w),
                "week epoch {w} must only contain GroupInInterrogation vars of week {w}"
            );
        }
    }
    assert_eq!(
        seen_vars.len(),
        fixed_ir.num_base_vars(),
        "fixed epoch plan must cover every base variable exactly once"
    );

    // 2. All group lists free -> group-list epochs come first with visual_week == None.
    let free_cfg = all_group_lists_free_config(params);
    let free_ir = free_cfg
        .build_ir(&inner, &mut |_| {})
        .expect("free build_ir succeeds");
    let free_plan = build_ir_epoch_plan(params, &free_ir);

    let gl_epochs: Vec<_> = free_plan
        .epochs
        .iter()
        .take_while(|e| e.visual_week.is_none())
        .collect();
    let week_epochs: Vec<_> = free_plan.epochs.iter().skip(gl_epochs.len()).collect();

    assert!(
        !gl_epochs.is_empty(),
        "free group-list config must emit at least one group-list epoch"
    );
    assert!(
        week_epochs.iter().all(|e| e.visual_week.is_some()),
        "all epochs after group-list epochs must be week epochs"
    );
    for ep in &gl_epochs {
        assert!(
            ep.label.starts_with("Listes de groupes : "),
            "unexpected group-list epoch label: {}",
            ep.label
        );
        assert!(!ep.vars.is_empty());
        for &vid in &ep.vars {
            let (var, _) = &free_ir.base_vars()[vid.index()];
            assert!(
                matches!(var, Var::StudentInGroup { .. }),
                "group-list epoch must only contain StudentInGroup vars"
            );
        }
    }
    let total_free_vars: usize = free_plan.epochs.iter().map(|e| e.vars.len()).sum();
    assert_eq!(
        total_free_vars,
        free_ir.num_base_vars(),
        "free epoch plan must cover every base variable"
    );
}

#[test]
fn decode_ir_solution_roundtrip_and_rejection_cases() {
    let inner = load_hogwarts();
    let params = &inner.params;

    // --- Roundtrip 1: fixed group lists ---
    let fixed_cfg = SolveConfig::default().sanitize(params);
    let fixed_groups = fixed_cfg.fixed_group_lists(params, &inner.colloscope);
    let fixed_ir = fixed_cfg
        .build_ir(&inner, &mut |_| {})
        .expect("fixed build_ir succeeds");
    let encoded_fixed = encode_colloscope_to_ir_base_values(params, &fixed_ir, &inner.colloscope);
    let decoded_fixed = decode_ir_solution(params, &fixed_ir, &fixed_groups, &encoded_fixed)
        .expect("roundtrip decode on fixed Hogwarts must succeed");
    assert_eq!(
        decoded_fixed, inner.colloscope,
        "decoded fixed Hogwarts colloscope must match original"
    );

    // --- Roundtrip 2: free group lists ---
    let free_cfg = all_group_lists_free_config(params);
    let free_ir = free_cfg
        .build_ir(&inner, &mut |_| {})
        .expect("free build_ir succeeds");
    let empty_fixed = BTreeMap::new();
    let encoded_free = encode_colloscope_to_ir_base_values(params, &free_ir, &inner.colloscope);
    let decoded_free = decode_ir_solution(params, &free_ir, &empty_fixed, &encoded_free)
        .expect("roundtrip decode on free Hogwarts must succeed");
    assert_eq!(
        decoded_free, inner.colloscope,
        "decoded free Hogwarts colloscope must match original"
    );

    // --- Rejection 1: wrong base_values length ---
    assert!(
        decode_ir_solution(params, &fixed_ir, &fixed_groups, &encoded_fixed[..10]).is_none(),
        "wrong base_values length must be rejected"
    );

    // --- Rejection 2: value out of declared VarKind bounds ---
    let mut out_of_bounds = encoded_fixed.clone();
    out_of_bounds[0] = 2;
    assert!(
        decode_ir_solution(params, &fixed_ir, &fixed_groups, &out_of_bounds).is_none(),
        "out-of-bounds value (2 for Bool) must be rejected"
    );
    out_of_bounds[0] = -1;
    assert!(
        decode_ir_solution(params, &fixed_ir, &fixed_groups, &out_of_bounds).is_none(),
        "out-of-bounds value (-1 for Bool) must be rejected"
    );

    // --- Rejection 3: unknown group list / student / group in fixed_group_lists ---
    let unknown_gl = unsafe { GroupListId::new(u64::MAX) };
    let bad_fixed_gl = BTreeMap::from([(unknown_gl, BTreeMap::new())]);
    assert!(
        decode_ir_solution(params, &fixed_ir, &bad_fixed_gl, &encoded_fixed).is_none(),
        "unknown GroupListId in fixed_group_lists must be rejected"
    );

    let first_gl = *fixed_groups.keys().next().expect("at least one group list");
    let unknown_student = unsafe { StudentId::new(u64::MAX) };
    let bad_fixed_student = BTreeMap::from([(first_gl, BTreeMap::from([(unknown_student, 0u32)]))]);
    assert!(
        decode_ir_solution(params, &fixed_ir, &bad_fixed_student, &encoded_fixed).is_none(),
        "unknown StudentId in fixed_group_lists must be rejected"
    );

    let first_student = params
        .students
        .student_map
        .keys()
        .next()
        .expect("at least one student");
    let bad_fixed_group = BTreeMap::from([(first_gl, BTreeMap::from([(first_student, 9999u32)]))]);
    assert!(
        decode_ir_solution(params, &fixed_ir, &bad_fixed_group, &encoded_fixed).is_none(),
        "out-of-range group index in fixed_group_lists must be rejected"
    );

    // --- Rejection 4: conflict between free StudentInGroup == 1 and fixed_group_lists ---
    assert!(
        decode_ir_solution(params, &free_ir, &fixed_groups, &encoded_free).is_none(),
        "positive StudentInGroup conflicting with fixed_group_lists must be rejected"
    );

    // --- Rejection 5: same student assigned to >= 2 groups in the same group list ---
    let mut double_group = vec![0i64; free_ir.num_base_vars()];
    let mut target_pair: Option<(GroupListId, StudentId)> = None;
    let mut set_count = 0usize;
    for (id, var, _kind) in free_ir.iter_base_vars() {
        if let Var::StudentInGroup {
            group_list,
            student,
            ..
        } = *var
        {
            match target_pair {
                None => {
                    target_pair = Some((group_list, student));
                    double_group[id.index()] = 1;
                    set_count = 1;
                }
                Some((gl, st)) if gl == group_list && st == student && set_count < 2 => {
                    double_group[id.index()] = 1;
                    set_count += 1;
                }
                _ => {}
            }
        }
    }
    assert_eq!(set_count, 2, "must find 2 groups for a student in Hogwarts");
    assert!(
        decode_ir_solution(params, &free_ir, &empty_fixed, &double_group).is_none(),
        "student assigned to >= 2 groups must be rejected"
    );

    // --- Rejection 6: GroupInInterrogation on impossible week when params changed ---
    let mut app: AppState<Data, String> =
        AppState::new(Data::from_inner_data(inner.clone()).expect("hogwarts is valid Data"));
    let first_active_week = params
        .walk_weeks()
        .enumerate()
        .find(|(_, (_p, _w, d))| d.interrogations)
        .expect("Hogwarts must have at least one active week");
    let (first_active_gw, (_p_id, first_active_week_id, _)) = first_active_week;
    let mut with_interrog = encoded_fixed.clone();
    let mut set_one = false;
    for (id, var, _kind) in fixed_ir.iter_base_vars() {
        if matches!(var, Var::GroupInInterrogation { week, .. } if week.0 == first_active_gw) {
            with_interrog[id.index()] = 1;
            set_one = true;
            break;
        }
    }
    assert!(
        set_one,
        "Hogwarts must have a GroupInInterrogation var on first active week"
    );
    // Valid before disabling the week:
    assert!(
        decode_ir_solution(params, &fixed_ir, &fixed_groups, &with_interrog).is_some(),
        "single valid interrogation on active week must decode"
    );
    app.apply(
        Op::Week(WeekOp::Update(first_active_week_id, WeekDesc::new(false))),
        "disable week".into(),
    )
    .expect("WeekOp::Update succeeds");
    let modified_params = &app.get_data().get_inner_data().params;
    assert!(
        decode_ir_solution(modified_params, &fixed_ir, &fixed_groups, &with_interrog).is_none(),
        "GroupInInterrogation on a non-interrogation week must be rejected"
    );
}

#[test]
fn hogwarts_default_fixed_groups_finds_valid_solution() {
    let inner = load_hogwarts();
    let params = &inner.params;

    let solve_cfg = SolveConfig::default().sanitize(params);
    let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
    let ir = solve_cfg
        .build_ir(&inner, &mut |_| {})
        .expect("SolveConfig::build_ir succeeds on Hogwarts");

    let heuristic_cfg = HeuristicConfig {
        stop_on_first_solution: true,
        time_limit_ms: Some(15_000),
        ..Default::default()
    };
    let cancel = CancelToken::new();

    let t0 = Instant::now();
    let outcome = solve_configured_ir(params, &ir, &heuristic_cfg, &cancel)
        .expect("solve_configured_ir succeeds");
    let elapsed = t0.elapsed();

    println!(
        "[hogwarts_default_fixed_groups] status={:?} elapsed={:.1}ms nodes={} backtracks={} props={} rollbacks={} restarts={} presolved={}/{} obj={:?}",
        outcome.status,
        elapsed.as_secs_f64() * 1000.0,
        outcome.stats.nodes,
        outcome.stats.backtracks,
        outcome.stats.propagations,
        outcome.stats.inter_epoch_rollbacks,
        outcome.stats.restarts,
        outcome.stats.presolved_constraints,
        outcome.stats.original_constraints,
        outcome.stats.best_objective,
    );

    assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
    let sol = outcome
        .best_solution
        .as_ref()
        .expect("Hogwarts must find a valid solution");

    let colloscope = decode_ir_solution(params, &ir, &fixed_groups, &sol.base_values)
        .expect("decoded Hogwarts solution must be structurally valid");

    // Verify 0 hard violations on ConfiguredColloscopeEvaluator.
    let cfg_eval = ConfiguredColloscopeEvaluator::new(params, &ir, &fixed_groups);
    cfg_eval
        .validate_compatible(params, &colloscope, &fixed_groups)
        .expect("decoded colloscope is compatible with params and fixed group lists");
    let cfg_blame = cfg_eval.check(&colloscope);
    assert!(
        cfg_blame.is_empty(),
        "expected 0 hard violations on ConfiguredColloscopeEvaluator, got {}: {:?}",
        cfg_blame.len(),
        cfg_blame.iter().take(5).collect::<Vec<_>>()
    );

    // Verify 0 hard violations on full ColloscopeEvaluator as well!
    let full_eval = ColloscopeEvaluator::new_with_mode(params, BuildMode::Full);
    let full_blame = full_eval.check(&colloscope);
    assert!(
        full_blame.is_empty(),
        "expected 0 hard violations on ColloscopeEvaluator, got {}: {:?}",
        full_blame.len(),
        full_blame.iter().take(5).collect::<Vec<_>>()
    );

    // Verify exact objective match against both compiled IR evaluator and ColloscopeEvaluator.
    let ir_eval = ir.compile_evaluator();
    let mut scratch = ir_eval.new_scratch();
    let ir_obj = ir_eval
        .eval_objective(&sol.base_values, &mut scratch)
        .expect("eval_objective succeeds");
    assert!(
        (sol.objective - ir_obj).abs() < 1e-6,
        "solution objective {} != CompiledEvaluator objective {}",
        sol.objective,
        ir_obj
    );
    let full_obj = full_eval.eval_objective(&colloscope);
    assert!(
        (sol.objective - full_obj).abs() < 1e-6,
        "solution objective {} != ColloscopeEvaluator objective {}",
        sol.objective,
        full_obj
    );
}

#[test]
fn hogwarts_partial_period_with_anchors_and_cross_period() {
    let inner = load_hogwarts();
    let params = &inner.params;

    let mut solve_cfg = SolveConfig::default().sanitize(params);
    let period0 = params
        .periods
        .period_ids()
        .next()
        .expect("Hogwarts has at least one period");
    assert!(
        params.periods.period_ids().count() >= 2,
        "Hogwarts must have at least 2 periods for partial-period test"
    );

    // Fix Period 0 with current values; recompute remaining periods with cross-period objectification
    // and L1 anchors on Period 1 (if present).
    solve_cfg.periods.insert(
        period0,
        PeriodSolveData {
            recompute: false,
            use_current_values: true,
        },
    );
    if let Some(period1) = params.periods.period_ids().nth(1) {
        solve_cfg.periods.insert(
            period1,
            PeriodSolveData {
                recompute: true,
                use_current_values: true,
            },
        );
    }
    solve_cfg.objectify_cross_fixed_period = Some(1000.0);

    let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
    let ir = solve_cfg
        .build_ir(&inner, &mut |_| {})
        .expect("partial-period build_ir succeeds");

    let heuristic_cfg = HeuristicConfig {
        stop_on_first_solution: true,
        time_limit_ms: Some(15_000),
        ..Default::default()
    };
    let cancel = CancelToken::new();
    let outcome = solve_configured_ir(params, &ir, &heuristic_cfg, &cancel)
        .expect("partial-period solve succeeds");

    println!(
        "[hogwarts_partial_period] status={:?} nodes={} backtracks={} rollbacks={} restarts={} obj={:?}",
        outcome.status,
        outcome.stats.nodes,
        outcome.stats.backtracks,
        outcome.stats.inter_epoch_rollbacks,
        outcome.stats.restarts,
        outcome.stats.best_objective,
    );

    assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
    let sol = outcome
        .best_solution
        .as_ref()
        .expect("partial-period Hogwarts must find a valid solution");
    let decoded = decode_ir_solution(params, &ir, &fixed_groups, &sol.base_values)
        .expect("decoded partial-period colloscope must be valid");

    let cfg_eval = ConfiguredColloscopeEvaluator::new(params, &ir, &fixed_groups);
    let blame = cfg_eval.check(&decoded);
    assert!(
        blame.is_empty(),
        "expected 0 hard violations on ConfiguredColloscopeEvaluator, got {}: {:?}",
        blame.len(),
        blame.iter().take(5).collect::<Vec<_>>()
    );

    // Period 0 must be bit-for-bit identical to original `inner.colloscope`.
    let period0_weeks: Vec<WeekId> = params
        .weeks
        .weeks_for_period(period0)
        .into_iter()
        .flatten()
        .map(|(w_id, _)| *w_id)
        .collect();
    assert!(!period0_weeks.is_empty());

    for (slot_id, _slot) in params.slots.all_slots() {
        for &week_id in &period0_weeks {
            assert_eq!(
                decoded.interrogation(*slot_id, week_id),
                inner.colloscope.interrogation(*slot_id, week_id),
                "Period 0 cell (slot={slot_id:?}, week={week_id:?}) must be strictly preserved"
            );
        }
    }
    // Fixed group lists must also be strictly identical.
    for (&gl_id, expected_placements) in &fixed_groups {
        let empty = BTreeMap::new();
        assert_eq!(
            decoded.group_list(gl_id).unwrap_or(&empty),
            expected_placements,
            "fixed group list {gl_id:?} must be strictly preserved"
        );
    }
}

#[test]
fn hogwarts_anytime_events_and_monotone_incumbents() {
    let inner = load_hogwarts();
    let params = &inner.params;

    let solve_cfg = SolveConfig::default().sanitize(params);
    let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
    let ir = solve_cfg
        .build_ir(&inner, &mut |_| {})
        .expect("build_ir succeeds");

    let heuristic_cfg = HeuristicConfig {
        stop_on_first_solution: false,
        time_limit_ms: Some(1_500),
        max_restarts: Some(8),
        snapshot_interval_ms: 50,
        ..Default::default()
    };
    let cancel = CancelToken::new();

    let mut snapshots = 0usize;
    let mut incumbents = Vec::new();
    let mut finished_count = 0usize;

    let outcome =
        solve_configured_ir_with_events(params, &ir, &heuristic_cfg, &cancel, |ev| match ev {
            IrSolverEvent::Snapshot(snap) => {
                assert_eq!(snap.base_states.len(), ir.num_base_vars());
                snapshots += 1;
            }
            IrSolverEvent::Incumbent(inc) => {
                incumbents.push(inc);
            }
            IrSolverEvent::ParetoArchive(_) => {}
            IrSolverEvent::Finished(_) => {
                finished_count += 1;
            }
        })
        .expect("anytime solve succeeds");

    println!(
        "[hogwarts_anytime] status={:?} snapshots={} incumbents={} solutions={} best_obj={:?}",
        outcome.status,
        snapshots,
        incumbents.len(),
        outcome.stats.solutions_found,
        outcome.stats.best_objective,
    );

    assert!(snapshots >= 1, "at least one snapshot must be emitted");
    assert_eq!(finished_count, 1, "Finished event must be emitted once");
    assert!(
        !incumbents.is_empty(),
        "anytime run must emit at least one valid incumbent"
    );

    let cfg_eval = ConfiguredColloscopeEvaluator::new(params, &ir, &fixed_groups);
    let mut prev_obj: Option<f64> = None;
    for inc in &incumbents {
        if let Some(prev) = prev_obj {
            assert!(
                inc.objective < prev - 1e-9,
                "incumbent objectives must strictly decrease: {} >= {}",
                inc.objective,
                prev
            );
        }
        prev_obj = Some(inc.objective);

        let collo = decode_ir_solution(params, &ir, &fixed_groups, &inc.base_values)
            .expect("each incumbent must decode cleanly");
        assert!(
            cfg_eval.check(&collo).is_empty(),
            "each incumbent must have 0 hard violations"
        );
    }

    let best = outcome
        .best_solution
        .as_ref()
        .expect("outcome must contain best_solution");
    assert_eq!(best.base_values, incumbents.last().unwrap().base_values);
    assert!((best.objective - incumbents.last().unwrap().objective).abs() < 1e-9);
}

#[test]
fn hogwarts_lns_improves_objective_and_preserves_validity() {
    let inner = load_hogwarts();
    let params = &inner.params;

    let solve_cfg = SolveConfig::default().sanitize(params);
    let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
    let ir = solve_cfg
        .build_ir(&inner, &mut |_| {})
        .expect("build_ir succeeds");

    let heuristic_cfg = HeuristicConfig {
        stop_on_first_solution: false,
        time_limit_ms: Some(2_000),
        lns_enabled: true,
        snapshot_interval_ms: 50,
        ..Default::default()
    };
    let cancel = CancelToken::new();

    let mut incumbents: Vec<IncumbentSolution> = Vec::new();
    let mut seen_lns_snapshot = false;
    let mut finished_count = 0usize;

    let t0 = Instant::now();
    let outcome =
        solve_configured_ir_with_events(params, &ir, &heuristic_cfg, &cancel, |ev| match ev {
            IrSolverEvent::Snapshot(snap) => {
                assert_eq!(snap.base_states.len(), ir.num_base_vars());
                assert!(
                    snap.stats.lns_improvements <= snap.stats.lns_iterations,
                    "snapshot invariant violated: lns_improvements ({}) > lns_iterations ({})",
                    snap.stats.lns_improvements,
                    snap.stats.lns_iterations
                );
                if snap.phase == SolverPhase::Lns {
                    seen_lns_snapshot = true;
                }
            }
            IrSolverEvent::Incumbent(inc) => {
                assert!(
                    inc.stats.lns_improvements <= inc.stats.lns_iterations,
                    "incumbent invariant violated: lns_improvements ({}) > lns_iterations ({})",
                    inc.stats.lns_improvements,
                    inc.stats.lns_iterations
                );
                incumbents.push(inc);
            }
            IrSolverEvent::ParetoArchive(_) => {}
            IrSolverEvent::Finished(fin) => {
                assert!(
                    fin.stats.lns_improvements <= fin.stats.lns_iterations,
                    "finished invariant violated: lns_improvements ({}) > lns_iterations ({})",
                    fin.stats.lns_improvements,
                    fin.stats.lns_iterations
                );
                finished_count += 1;
            }
        })
        .expect("Hogwarts LNS solve succeeds");
    let elapsed = t0.elapsed();

    println!(
        "[hogwarts_lns] status={:?} elapsed={:.1}ms incumbents={} lns={}/{} first_obj={:?} best_obj={:?}",
        outcome.status,
        elapsed.as_secs_f64() * 1000.0,
        incumbents.len(),
        outcome.stats.lns_improvements,
        outcome.stats.lns_iterations,
        incumbents.first().map(|i| i.objective),
        outcome.stats.best_objective,
    );

    assert!(
        seen_lns_snapshot,
        "at least one VisualSnapshot with SolverPhase::Lns must be emitted"
    );
    assert_eq!(finished_count, 1, "Finished event must be emitted once");
    assert_eq!(outcome.status, SolveStatus::Stopped);
    assert!(
        outcome.stats.lns_iterations > 0,
        "LNS must execute at least one iteration"
    );
    assert!(
        outcome.stats.lns_improvements > 0,
        "LNS must produce at least one improving incumbent"
    );
    assert!(
        incumbents.len() >= 2,
        "expected at least 2 incumbents (initial + LNS improvement), got {}",
        incumbents.len()
    );
    assert!(
        incumbents
            .iter()
            .any(|inc| inc.stats.lns_iterations > 0 && inc.stats.lns_improvements > 0),
        "at least one emitted incumbent must be produced during LNS"
    );

    let cfg_eval = ConfiguredColloscopeEvaluator::new(params, &ir, &fixed_groups);
    let full_eval = ColloscopeEvaluator::new_with_mode(params, BuildMode::Full);
    let ir_eval = ir.compile_evaluator();
    let mut scratch = ir_eval.new_scratch();

    let mut prev_obj: Option<f64> = None;
    for (idx, inc) in incumbents.iter().enumerate() {
        if let Some(prev) = prev_obj {
            assert!(
                inc.objective < prev - 1e-9,
                "incumbent #{idx} objective must strictly decrease: {} >= {}",
                inc.objective,
                prev
            );
        }
        prev_obj = Some(inc.objective);

        let collo = decode_ir_solution(params, &ir, &fixed_groups, &inc.base_values)
            .unwrap_or_else(|| panic!("incumbent #{idx} must decode cleanly"));

        cfg_eval
            .validate_compatible(params, &collo, &fixed_groups)
            .unwrap_or_else(|e| panic!("incumbent #{idx} incompatible with params: {e}"));
        let cfg_blame = cfg_eval.check(&collo);
        assert!(
            cfg_blame.is_empty(),
            "incumbent #{idx} has {} violations on ConfiguredColloscopeEvaluator: {:?}",
            cfg_blame.len(),
            cfg_blame.iter().take(5).collect::<Vec<_>>()
        );

        let full_blame = full_eval.check(&collo);
        assert!(
            full_blame.is_empty(),
            "incumbent #{idx} has {} violations on ColloscopeEvaluator: {:?}",
            full_blame.len(),
            full_blame.iter().take(5).collect::<Vec<_>>()
        );

        let ir_obj = ir_eval
            .eval_objective(&inc.base_values, &mut scratch)
            .expect("eval_objective succeeds");
        assert!(
            (inc.objective - ir_obj).abs() < 1e-6,
            "incumbent #{idx} objective {} != CompiledEvaluator objective {}",
            inc.objective,
            ir_obj
        );

        let full_obj = full_eval.eval_objective(&collo);
        assert!(
            (inc.objective - full_obj).abs() < 1e-6,
            "incumbent #{idx} objective {} != ColloscopeEvaluator objective {}",
            inc.objective,
            full_obj
        );
    }

    let first_obj = incumbents.first().unwrap().objective;
    let last_obj = incumbents.last().unwrap().objective;
    assert!(
        last_obj < first_obj - 1e-6,
        "last incumbent ({last_obj}) must strictly improve over first ({first_obj})"
    );

    let best = outcome
        .best_solution
        .as_ref()
        .expect("outcome must contain best_solution");
    let last = incumbents.last().unwrap();
    assert_eq!(best.base_values, last.base_values);
    assert!((best.objective - last.objective).abs() < 1e-9);
}

#[test]
fn ir_solver_portfolio_hogwarts_fixed_and_free_valid_and_monotone() {
    let inner = load_hogwarts();
    let params = &inner.params;

    let fixed_cfg = SolveConfig::default().sanitize(params);
    let mut free_anchored_cfg = SolveConfig::default().sanitize(params);
    for gd in free_anchored_cfg.group_lists.values_mut() {
        gd.recompute = Some(GroupListRecompute {
            previous_values_as_objective: true,
        });
    }

    for (label, solve_cfg) in [
        ("hogwarts_fixed", fixed_cfg),
        ("hogwarts_free_anchored", free_anchored_cfg),
    ] {
        let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .unwrap_or_else(|e| panic!("{label}: build_ir failed: {e:?}"));

        let heuristic_cfg = HeuristicConfig {
            stop_on_first_solution: false,
            lns_enabled: true,
            threads: Some(4),
            time_limit_ms: Some(10_000),
            max_restarts: Some(1),
            snapshot_interval_ms: 20,
            ..Default::default()
        };
        let cancel = CancelToken::new();

        let mut snapshots = 0usize;
        let mut incumbents: Vec<IncumbentSolution> = Vec::new();
        let mut finished_count = 0usize;

        let outcome =
            solve_configured_ir_portfolio_with_events(params, &ir, &heuristic_cfg, &cancel, |ev| {
                match ev {
                    IrSolverEvent::Snapshot(snap) => {
                        assert_eq!(
                            snap.base_states.len(),
                            ir.num_base_vars(),
                            "{label}: snapshot base_states length mismatch"
                        );
                        assert!(
                            snap.stats.lns_improvements <= snap.stats.lns_iterations,
                            "{label}: snapshot lns_improvements ({}) > lns_iterations ({})",
                            snap.stats.lns_improvements,
                            snap.stats.lns_iterations
                        );
                        snapshots += 1;
                    }
                    IrSolverEvent::Incumbent(inc) => {
                        assert!(
                            inc.stats.lns_improvements <= inc.stats.lns_iterations,
                            "{label}: incumbent lns_improvements ({}) > lns_iterations ({})",
                            inc.stats.lns_improvements,
                            inc.stats.lns_iterations
                        );
                        incumbents.push(inc);
                    }
                    IrSolverEvent::ParetoArchive(_) => {}
                    IrSolverEvent::Finished(fin) => {
                        assert!(
                            fin.stats.lns_improvements <= fin.stats.lns_iterations,
                            "{label}: finished lns_improvements ({}) > lns_iterations ({})",
                            fin.stats.lns_improvements,
                            fin.stats.lns_iterations
                        );
                        finished_count += 1;
                    }
                }
            })
            .unwrap_or_else(|e| panic!("{label}: portfolio solve failed: {e:?}"));

        assert_eq!(
            finished_count, 1,
            "{label}: Finished event must be emitted once"
        );
        assert!(
            snapshots >= 1,
            "{label}: at least one snapshot must be emitted"
        );
        assert!(
            !incumbents.is_empty(),
            "{label}: portfolio run must emit at least one valid incumbent"
        );
        assert!(
            outcome.stats.lns_improvements <= outcome.stats.lns_iterations,
            "{label}: outcome lns_improvements ({}) > lns_iterations ({})",
            outcome.stats.lns_improvements,
            outcome.stats.lns_iterations
        );

        let cfg_eval = ConfiguredColloscopeEvaluator::new(params, &ir, &fixed_groups);
        let ir_eval = ir.compile_evaluator();
        let mut scratch = ir_eval.new_scratch();

        let mut prev_obj: Option<f64> = None;
        for (idx, inc) in incumbents.iter().enumerate() {
            if let Some(prev) = prev_obj {
                assert!(
                    inc.objective < prev - 1e-9,
                    "{label}: incumbent #{idx} objective must strictly decrease: {} >= {}",
                    inc.objective,
                    prev
                );
            }
            prev_obj = Some(inc.objective);

            let collo = decode_ir_solution(params, &ir, &fixed_groups, &inc.base_values)
                .unwrap_or_else(|| panic!("{label}: incumbent #{idx} must decode cleanly"));
            cfg_eval
                .validate_compatible(params, &collo, &fixed_groups)
                .unwrap_or_else(|e| panic!("{label}: incumbent #{idx} incompatible: {e:?}"));
            let blame = cfg_eval.check(&collo);
            assert!(
                blame.is_empty(),
                "{label}: incumbent #{idx} has {} hard violations: {:?}",
                blame.len(),
                blame.iter().take(5).collect::<Vec<_>>()
            );

            let ir_obj = ir_eval
                .eval_objective(&inc.base_values, &mut scratch)
                .expect("eval_objective succeeds");
            assert!(
                (inc.objective - ir_obj).abs() < 1e-6,
                "{label}: incumbent #{idx} objective {} != CompiledEvaluator objective {}",
                inc.objective,
                ir_obj
            );
        }

        let best = outcome
            .best_solution
            .as_ref()
            .unwrap_or_else(|| panic!("{label}: outcome must contain best_solution"));
        let last = incumbents.last().unwrap();
        assert_eq!(best.base_values, last.base_values);
        assert!((best.objective - last.objective).abs() < 1e-9);
    }
}

/// Minimal fixtures like `single_teacher_single_slot` and `consecutive_teachers_recursive`
/// omit `GroupLists` in their JSON. Attach a single-group list covering all students to
/// every (period, interrogated subject) pair so the scheduling problem is feasible.
fn attach_default_group_list_if_empty(inner: InnerData) -> InnerData {
    if !inner.params.group_lists.group_list_map.is_empty() {
        return inner;
    }
    let mut app: AppState<Data, String> =
        AppState::new(Data::from_inner_data(inner).expect("fixture is valid Data"));
    let student_ids: Vec<StudentId> = app
        .get_data()
        .get_inner_data()
        .params
        .students
        .student_map
        .keys()
        .collect();
    let max_students = NonZeroU32::new(student_ids.len().max(1) as u32).unwrap();
    let gl = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(GroupList::from_params(
            GroupListParameters {
                name: "Groupe unique".into(),
                students_per_group: ner(nz(1)..=max_students),
                group_names: vec![None],
            },
        ))),
        NewId::GroupListId,
        "add default group list"
    );
    let periods: Vec<_> = app
        .get_data()
        .get_inner_data()
        .params
        .periods
        .period_ids()
        .collect();
    let subjects: Vec<_> = app
        .get_data()
        .get_inner_data()
        .params
        .subjects
        .ordered_subject_list
        .iter()
        .filter(|(_, s)| s.parameters.interrogation_parameters.is_some())
        .map(|(id, _)| id)
        .collect();
    for p in periods {
        for &s in &subjects {
            apply_ok!(
                app,
                Op::GroupList(GroupListOp::AssignToSubject(p, s, Some(gl))),
                "assign default group list"
            );
        }
    }
    let mut result = app.get_data().get_inner_data().clone();
    let placements: BTreeMap<_, _> = student_ids.into_iter().map(|s| (s, 0u32)).collect();
    result.colloscope.set_group_list(gl, placements);
    result
}

#[test]
fn fixtures_suite_heuristic_validity() {
    let fixed_fixtures = [
        "single_teacher_single_slot.collomatique",
        "consecutive_teachers_recursive.collomatique",
        "consecutive_teachers_off.collomatique",
        "period_with_group_list_association.collomatique",
    ];

    for fixture_name in fixed_fixtures {
        let inner = attach_default_group_list_if_empty(load_fixture(fixture_name));
        let params = &inner.params;
        let solve_cfg = SolveConfig::default().sanitize(params);
        let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .unwrap_or_else(|e| panic!("{fixture_name}: build_ir failed: {e}"));

        let heuristic_cfg = HeuristicConfig {
            stop_on_first_solution: true,
            time_limit_ms: Some(10_000),
            ..Default::default()
        };
        let cancel = CancelToken::new();
        let outcome = solve_configured_ir(params, &ir, &heuristic_cfg, &cancel)
            .unwrap_or_else(|e| panic!("{fixture_name}: solve failed: {e}"));

        println!(
            "[fixture fixed: {fixture_name}] status={:?} nodes={} backtracks={} obj={:?}",
            outcome.status,
            outcome.stats.nodes,
            outcome.stats.backtracks,
            outcome.stats.best_objective,
        );

        let sol = outcome.best_solution.as_ref().unwrap_or_else(|| {
            panic!(
                "{fixture_name}: expected valid solution, got {:?}",
                outcome.status
            )
        });
        let collo = decode_ir_solution(params, &ir, &fixed_groups, &sol.base_values)
            .unwrap_or_else(|| panic!("{fixture_name}: decode_ir_solution returned None"));

        let cfg_eval = ConfiguredColloscopeEvaluator::new(params, &ir, &fixed_groups);
        let blame = cfg_eval.check(&collo);
        assert!(
            blame.is_empty(),
            "{fixture_name}: expected 0 violations, got {}: {:?}",
            blame.len(),
            blame.iter().take(5).collect::<Vec<_>>()
        );
    }

    // Free group lists (unspecialized BoolDot IR, softly anchored) on `period_with_group_list_association.collomatique`.
    {
        let inner = load_fixture("period_with_group_list_association.collomatique");
        let params = &inner.params;
        let mut solve_cfg = SolveConfig::default().sanitize(params);
        for gd in solve_cfg.group_lists.values_mut() {
            gd.recompute = Some(GroupListRecompute {
                previous_values_as_objective: true,
            });
        }
        let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
        assert!(fixed_groups.is_empty());

        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .expect("free group-list fixture build_ir succeeds");
        let plan = build_ir_epoch_plan(params, &ir);
        assert!(
            plan.epochs.iter().any(|e| e.visual_week.is_none()),
            "free group-list fixture must have at least one group-list epoch"
        );

        let heuristic_cfg = HeuristicConfig {
            stop_on_first_solution: true,
            time_limit_ms: Some(15_000),
            ..Default::default()
        };
        let cancel = CancelToken::new();
        let outcome = solve_configured_ir(params, &ir, &heuristic_cfg, &cancel)
            .expect("free group-list fixture solve succeeds");

        println!(
            "[fixture free (unspecialized BoolDot): period_with_group_list_association] status={:?} nodes={} backtracks={} rollbacks={} restarts={} obj={:?}",
            outcome.status,
            outcome.stats.nodes,
            outcome.stats.backtracks,
            outcome.stats.inter_epoch_rollbacks,
            outcome.stats.restarts,
            outcome.stats.best_objective,
        );

        let sol = outcome.best_solution.as_ref().unwrap_or_else(|| {
            panic!(
                "free group-list fixture expected valid solution, got {:?}",
                outcome.status
            )
        });
        let collo = decode_ir_solution(params, &ir, &fixed_groups, &sol.base_values)
            .expect("decoded free fixture colloscope must be valid");
        let cfg_eval = ConfiguredColloscopeEvaluator::new(params, &ir, &fixed_groups);
        let blame = cfg_eval.check(&collo);
        assert!(
            blame.is_empty(),
            "free group-list fixture: expected 0 violations, got {}: {:?}",
            blame.len(),
            blame.iter().take(5).collect::<Vec<_>>()
        );
    }

    // Completely unanchored free group list (from scratch, 0 hints) on a 4-student / 2-group fixture.
    {
        let base_inner = load_fixture("consecutive_teachers_recursive.collomatique");
        let mut app: AppState<Data, String> =
            AppState::new(Data::from_inner_data(base_inner).expect("fixture is valid Data"));
        for _ in 0..3 {
            apply_new!(
                app,
                Op::Student(StudentOp::Add(Student::default())),
                NewId::StudentId,
                "add student"
            );
        }
        let all_students: BTreeSet<_> = app
            .get_data()
            .get_inner_data()
            .params
            .students
            .student_map
            .keys()
            .collect();
        let gl = apply_new!(
            app,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Classe libre".into(),
                    students_per_group: ner(nz(2)..=nz(2)),
                    group_names: vec![None, None],
                },
            ))),
            NewId::GroupListId,
            "add 2-group list"
        );
        let periods: Vec<_> = app
            .get_data()
            .get_inner_data()
            .params
            .periods
            .period_ids()
            .collect();
        let subjects: Vec<_> = app
            .get_data()
            .get_inner_data()
            .params
            .subjects
            .ordered_subject_list
            .iter()
            .filter(|(_, s)| s.parameters.interrogation_parameters.is_some())
            .map(|(id, _)| id)
            .collect();
        for p in periods {
            for &s in &subjects {
                apply_ok!(
                    app,
                    Op::Assignment(AssignmentOp::SetRow(p, s, all_students.clone())),
                    "assign all students"
                );
                apply_ok!(
                    app,
                    Op::GroupList(GroupListOp::AssignToSubject(p, s, Some(gl))),
                    "assign 2-group list"
                );
            }
        }
        let inner = app.get_data().get_inner_data().clone();
        let params = &inner.params;
        let solve_cfg = all_group_lists_free_config(params);
        let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
        assert!(fixed_groups.is_empty());

        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .expect("unanchored free group-list build_ir succeeds");
        let heuristic_cfg = HeuristicConfig {
            stop_on_first_solution: true,
            time_limit_ms: Some(5_000),
            ..Default::default()
        };
        let cancel = CancelToken::new();
        let outcome = solve_configured_ir(params, &ir, &heuristic_cfg, &cancel)
            .expect("unanchored free group-list solve succeeds");
        println!(
            "[fixture free (unanchored from scratch): 4s/2g] status={:?} nodes={} backtracks={} obj={:?}",
            outcome.status,
            outcome.stats.nodes,
            outcome.stats.backtracks,
            outcome.stats.best_objective,
        );
        let sol = outcome
            .best_solution
            .as_ref()
            .expect("unanchored 4s/2g free group list must find a valid solution");
        let collo = decode_ir_solution(params, &ir, &fixed_groups, &sol.base_values)
            .expect("decoded 4s/2g colloscope must be valid");
        let cfg_eval = ConfiguredColloscopeEvaluator::new(params, &ir, &fixed_groups);
        let blame = cfg_eval.check(&collo);
        assert!(
            blame.is_empty(),
            "unanchored 4s/2g free group list: expected 0 violations, got {:?}",
            blame.iter().take(5).collect::<Vec<_>>()
        );
    }

    // Infeasible case -> SolveStatus::Infeasible.
    {
        let base_inner = load_fixture("single_teacher_single_slot.collomatique");
        let mut app: AppState<Data, String> =
            AppState::new(Data::from_inner_data(base_inner).expect("fixture is valid Data"));
        let (subj_id, mut subj) = app
            .get_data()
            .get_inner_data()
            .params
            .subjects
            .ordered_subject_list
            .iter()
            .find(|(_, s)| s.parameters.interrogation_parameters.is_some())
            .map(|(id, s)| (id, s.clone()))
            .expect("fixture must have an interrogated subject");
        subj.parameters
            .interrogation_parameters
            .as_mut()
            .unwrap()
            .periodicity = SubjectPeriodicity::AmountInYear {
            interrogation_count_in_year: NonEmptyRangeInclusive::try_from(500..=500).unwrap(),
            minimum_week_separation: 0,
        };
        app.apply(
            Op::Subject(SubjectOp::Update(subj_id, subj)),
            "make infeasible".into(),
        )
        .expect("SubjectOp::Update succeeds");
        let inner = app.get_data().get_inner_data().clone();

        let solve_cfg = SolveConfig::default().sanitize(&inner.params);
        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .expect("infeasible build_ir succeeds");

        let heuristic_cfg = HeuristicConfig {
            stop_on_first_solution: true,
            time_limit_ms: Some(5_000),
            ..Default::default()
        };
        let cancel = CancelToken::new();
        let outcome = solve_configured_ir(&inner.params, &ir, &heuristic_cfg, &cancel)
            .expect("infeasible solve returns Ok(Infeasible)");

        println!(
            "[fixture infeasible] status={:?} nodes={} backtracks={}",
            outcome.status, outcome.stats.nodes, outcome.stats.backtracks,
        );
        assert_eq!(outcome.status, SolveStatus::Infeasible);
        assert!(outcome.best_solution.is_none());
    }
}

// ============================================================================
// Synthetic 48-student class builder & release benchmark (`#[ignore]`)
// ============================================================================

fn nz(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).unwrap()
}

fn ner(range: RangeInclusive<NonZeroU32>) -> NonEmptyRangeInclusive<NonZeroU32> {
    NonEmptyRangeInclusive::try_from(range).unwrap()
}

fn hard<T>(value: T) -> SoftParam<T> {
    SoftParam { soft: false, value }
}

fn build_large_synthetic_class() -> InnerData {
    let mut app: AppState<Data, String> = AppState::new(Data::new());

    let mut periods = Vec::new();
    let mut all_weeks = Vec::new();
    let mut prev_p = None;
    for _ in 0..3 {
        let p = match prev_p {
            None => apply_new!(
                app,
                Op::Period(PeriodOp::AddFront),
                NewId::PeriodId,
                "period"
            ),
            Some(prev) => apply_new!(
                app,
                Op::Period(PeriodOp::AddAfter(prev)),
                NewId::PeriodId,
                "period"
            ),
        };
        periods.push(p);
        prev_p = Some(p);

        let mut prev_w = None;
        for _ in 0..10 {
            let w = match prev_w {
                None => apply_new!(
                    app,
                    Op::Week(WeekOp::AddFront(p, WeekDesc::new(true))),
                    NewId::WeekId,
                    "week"
                ),
                Some(prev) => apply_new!(
                    app,
                    Op::Week(WeekOp::AddAfter(prev, WeekDesc::new(true))),
                    NewId::WeekId,
                    "week"
                ),
            };
            all_weeks.push(w);
            prev_w = Some(w);
        }
    }

    let mut students = Vec::with_capacity(48);
    for _ in 0..48 {
        let s = apply_new!(
            app,
            Op::Student(StudentOp::Add(Student::default())),
            NewId::StudentId,
            "student"
        );
        students.push(s);
    }
    let all_students: BTreeSet<_> = students.iter().copied().collect();

    let gl = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(GroupList::from_params(
            GroupListParameters {
                name: "Classe".into(),
                students_per_group: ner(nz(3)..=nz(3)),
                group_names: vec![None; 16],
            },
        ))),
        NewId::GroupListId,
        "gl"
    );

    let weekdays = [
        chrono::Weekday::Mon,
        chrono::Weekday::Tue,
        chrono::Weekday::Wed,
        chrono::Weekday::Thu,
        chrono::Weekday::Fri,
    ];

    let mut slots_by_subject = Vec::with_capacity(5);
    let mut prev_subj = None;

    for s_idx in 0..5 {
        let subj = apply_new!(
            app,
            Op::Subject(SubjectOp::AddAfter(
                prev_subj,
                Subject {
                    parameters: SubjectParameters {
                        name: format!("Subject{s_idx}"),
                        interrogation_parameters: Some(SubjectInterrogationParameters {
                            students_per_group: ner(nz(3)..=nz(3)),
                            groups_per_interrogation: ner(nz(1)..=nz(1)),
                            duration: NonZeroMinutes::new(60).unwrap(),
                            take_duration_into_account: true,
                            periodicity: SubjectPeriodicity::ExactlyPeriodic {
                                periodicity_in_weeks: nz(2),
                            },
                        }),
                    },
                    excluded_periods: BTreeSet::new(),
                    week_pattern: None,
                },
            )),
            NewId::SubjectId,
            "subject"
        );
        prev_subj = Some(subj);

        apply_ok!(
            app,
            Op::Balancing(BalancingOp::SetSubject(
                subj,
                Some(BalancingOptions {
                    avoid_twice_in_a_row: Some(hard(())),
                    year_teacher_rotation: false,
                    period_teacher_rotation: false,
                    teacher_rotation: Some(hard(())),
                    slot_rotation: None,
                }),
            )),
            "balancing"
        );

        let mut teachers = Vec::with_capacity(4);
        for _ in 0..4 {
            let t = apply_new!(
                app,
                Op::Teacher(TeacherOp::Add(Teacher {
                    desc: Default::default(),
                    subjects: BTreeSet::from([subj]),
                })),
                NewId::TeacherId,
                "teacher"
            );
            teachers.push(t);
        }

        let mut subj_slots = Vec::with_capacity(8);
        let mut prev_slot = None;
        for sl_idx in 0..8 {
            let t = teachers[sl_idx % teachers.len()];
            let day = weekdays[(s_idx + sl_idx) % weekdays.len()];
            let hour = 8 + ((s_idx * 2 + sl_idx) % 10) as u32;
            let sl = apply_new!(
                app,
                Op::Slot(SlotOp::AddAfter(
                    prev_slot,
                    Slot {
                        subject_id: subj,
                        teacher_id: t,
                        start_time: SlotStart {
                            weekday: Weekday(day),
                            start_time: WholeMinuteTime::new(
                                chrono::NaiveTime::from_hms_opt(hour, 0, 0).unwrap(),
                            )
                            .unwrap(),
                        },
                        extra_info: String::new(),
                        week_pattern: None,
                        cost: 0,
                    },
                )),
                NewId::SlotId,
                "slot"
            );
            subj_slots.push(sl);
            prev_slot = Some(sl);
        }
        slots_by_subject.push(subj_slots);

        for &p in &periods {
            apply_ok!(
                app,
                Op::Assignment(AssignmentOp::SetRow(p, subj, all_students.clone())),
                "assign"
            );
            apply_ok!(
                app,
                Op::GroupList(GroupListOp::AssignToSubject(p, subj, Some(gl))),
                "assoc"
            );
        }
    }

    let params = app.get_data().get_inner_data().params.clone();
    let mut colloscope = Colloscope::default();
    let placements: BTreeMap<_, _> = students
        .iter()
        .enumerate()
        .map(|(i, &st)| (st, (i / 3) as u32))
        .collect();
    colloscope.set_group_list(gl, placements);

    for (s_idx, subj_slots) in slots_by_subject.iter().enumerate() {
        for (w_idx, &week_id) in all_weeks.iter().enumerate() {
            let parity = w_idx % 2;
            for (sl_idx, &slot_id) in subj_slots.iter().enumerate() {
                let g = ((sl_idx * 2 + parity + w_idx / 2 + s_idx) % 16) as u32;
                colloscope.set_interrogation(slot_id, week_id, BTreeSet::from([g]));
            }
        }
    }

    InnerData {
        params,
        colloscope,
        ..Default::default()
    }
}

fn build_tight_coupled_synthetic_class() -> InnerData {
    let mut app: AppState<Data, String> = AppState::new(Data::new());

    // 2 periods x 10 active weeks = 20 weeks.
    let mut periods = Vec::with_capacity(2);
    let mut all_weeks = Vec::with_capacity(20);
    let mut prev_p = None;
    for _ in 0..2 {
        let p = match prev_p {
            None => apply_new!(
                app,
                Op::Period(PeriodOp::AddFront),
                NewId::PeriodId,
                "period"
            ),
            Some(prev) => apply_new!(
                app,
                Op::Period(PeriodOp::AddAfter(prev)),
                NewId::PeriodId,
                "period"
            ),
        };
        periods.push(p);
        prev_p = Some(p);

        let mut prev_w = None;
        for _ in 0..10 {
            let w = match prev_w {
                None => apply_new!(
                    app,
                    Op::Week(WeekOp::AddFront(p, WeekDesc::new(true))),
                    NewId::WeekId,
                    "week"
                ),
                Some(prev) => apply_new!(
                    app,
                    Op::Week(WeekOp::AddAfter(prev, WeekDesc::new(true))),
                    NewId::WeekId,
                    "week"
                ),
            };
            all_weeks.push(w);
            prev_w = Some(w);
        }
    }

    // Mid-year shifted pause week pattern excluding week index 9 (attached to Subject 1 only).
    let pause_pattern = apply_new!(
        app,
        Op::WeekPattern(WeekPatternOp::Add(WeekPattern {
            name: "Pause mi-annee".into(),
            excluded_weeks: BTreeSet::from([all_weeks[9]]),
        })),
        NewId::WeekPatternId,
        "pause week pattern"
    );

    // 33 students -> 11 fixed groups of 3.
    let mut students = Vec::with_capacity(33);
    for _ in 0..33 {
        let s = apply_new!(
            app,
            Op::Student(StudentOp::Add(Student::default())),
            NewId::StudentId,
            "student"
        );
        students.push(s);
    }
    let all_students: BTreeSet<_> = students.iter().copied().collect();

    let gl = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(GroupList::from_params(
            GroupListParameters {
                name: "Classe".into(),
                students_per_group: ner(nz(3)..=nz(3)),
                group_names: vec![None; 11],
            },
        ))),
        NewId::GroupListId,
        "group list"
    );

    // 4 interrogated subjects: ExactlyPeriodic(2), 3 teachers x 2 slots concentrated on 4 days,
    // hard avoid_twice_in_a_row + hard annual teacher rotation.
    let four_days = [
        chrono::Weekday::Mon,
        chrono::Weekday::Tue,
        chrono::Weekday::Wed,
        chrono::Weekday::Thu,
    ];
    let slot_schedule: [(usize, usize, u32); 6] = [
        (0, 0, 17),
        (0, 2, 17),
        (1, 1, 17),
        (1, 3, 17),
        (2, 0, 18),
        (2, 1, 18),
    ];

    let mut prev_subj = None;
    for s_idx in 0..4 {
        let subj = apply_new!(
            app,
            Op::Subject(SubjectOp::AddAfter(
                prev_subj,
                Subject {
                    parameters: SubjectParameters {
                        name: format!("Subject{s_idx}"),
                        interrogation_parameters: Some(SubjectInterrogationParameters {
                            students_per_group: ner(nz(3)..=nz(3)),
                            groups_per_interrogation: ner(nz(1)..=nz(1)),
                            duration: NonZeroMinutes::new(60).unwrap(),
                            take_duration_into_account: true,
                            periodicity: SubjectPeriodicity::ExactlyPeriodic {
                                periodicity_in_weeks: nz(2),
                            },
                        }),
                    },
                    excluded_periods: BTreeSet::new(),
                    week_pattern: if s_idx == 1 {
                        Some(pause_pattern)
                    } else {
                        None
                    },
                },
            )),
            NewId::SubjectId,
            "subject"
        );
        prev_subj = Some(subj);

        apply_ok!(
            app,
            Op::Balancing(BalancingOp::SetSubject(
                subj,
                Some(BalancingOptions {
                    avoid_twice_in_a_row: Some(hard(())),
                    year_teacher_rotation: true,
                    period_teacher_rotation: false,
                    teacher_rotation: Some(hard(())),
                    slot_rotation: None,
                }),
            )),
            "balancing"
        );

        let mut teachers = Vec::with_capacity(3);
        for _ in 0..3 {
            let t = apply_new!(
                app,
                Op::Teacher(TeacherOp::Add(Teacher {
                    desc: Default::default(),
                    subjects: BTreeSet::from([subj]),
                })),
                NewId::TeacherId,
                "teacher"
            );
            teachers.push(t);
        }

        let mut prev_slot = None;
        for &(t_idx, day_offset, hour) in &slot_schedule {
            let day = four_days[(day_offset + s_idx) % four_days.len()];
            let sl = apply_new!(
                app,
                Op::Slot(SlotOp::AddAfter(
                    prev_slot,
                    Slot {
                        subject_id: subj,
                        teacher_id: teachers[t_idx],
                        start_time: SlotStart {
                            weekday: Weekday(day),
                            start_time: WholeMinuteTime::new(
                                chrono::NaiveTime::from_hms_opt(hour, 0, 0).unwrap(),
                            )
                            .unwrap(),
                        },
                        extra_info: String::new(),
                        week_pattern: None,
                        cost: 0,
                    },
                )),
                NewId::SlotId,
                "slot"
            );
            prev_slot = Some(sl);
        }

        for &p in &periods {
            apply_ok!(
                app,
                Op::Assignment(AssignmentOp::SetRow(p, subj, all_students.clone())),
                "assign subject"
            );
            apply_ok!(
                app,
                Op::GroupList(GroupListOp::AssignToSubject(p, subj, Some(gl))),
                "assoc group list"
            );
        }
    }

    // Global daily limit: <= 1 interrogation per day per student.
    apply_ok!(
        app,
        Op::Settings(SettingsOp::SetGlobal(Limits {
            interrogations_per_week_min: None,
            interrogations_per_week_max: None,
            max_interrogations_per_day: Some(hard(nz(1))),
        })),
        "global daily limit"
    );

    // 3 non-interrogated option subjects assigned to Groups 0, 1, 2 with hard saturated incompats.
    let option_specs: [(&str, usize, chrono::Weekday, u32); 3] = [
        ("OptionA", 0, chrono::Weekday::Mon, 17),
        ("OptionB", 1, chrono::Weekday::Tue, 17),
        ("OptionC", 2, chrono::Weekday::Mon, 18),
    ];
    for (opt_name, group_idx, day, hour) in option_specs {
        let opt_subj = apply_new!(
            app,
            Op::Subject(SubjectOp::AddAfter(
                prev_subj,
                Subject {
                    parameters: SubjectParameters {
                        name: opt_name.into(),
                        interrogation_parameters: None,
                    },
                    excluded_periods: BTreeSet::new(),
                    week_pattern: None,
                },
            )),
            NewId::SubjectId,
            "option subject"
        );
        prev_subj = Some(opt_subj);

        let group_students: BTreeSet<_> = students[(group_idx * 3)..((group_idx + 1) * 3)]
            .iter()
            .copied()
            .collect();
        for &p in &periods {
            apply_ok!(
                app,
                Op::Assignment(AssignmentOp::SetRow(p, opt_subj, group_students.clone())),
                "assign option subject"
            );
        }

        let incompat_window = SlotWithDuration::new(
            SlotStart {
                weekday: Weekday(day),
                start_time: WholeMinuteTime::new(
                    chrono::NaiveTime::from_hms_opt(hour, 0, 0).unwrap(),
                )
                .unwrap(),
            },
            NonZeroMinutes::new(60).unwrap(),
        )
        .unwrap();
        apply_ok!(
            app,
            Op::Incompat(IncompatOp::Add(Incompatibility {
                subject_id: opt_subj,
                name: format!("Incompat {opt_name}"),
                slots: vec![incompat_window],
                minimum_free_slots: nz(1),
                week_pattern_id: None,
                level: IncompatLevel::Hard,
            })),
            "add hard incompat"
        );
    }

    let params = app.get_data().get_inner_data().params.clone();
    let mut colloscope = Colloscope::default();
    let placements: BTreeMap<_, _> = students
        .iter()
        .enumerate()
        .map(|(i, &st)| (st, (i / 3) as u32))
        .collect();
    colloscope.set_group_list(gl, placements);

    InnerData {
        params,
        colloscope,
        ..Default::default()
    }
}

#[test]
fn tight_coupled_synthetic_class_finds_valid_solution() {
    let inner = build_tight_coupled_synthetic_class();
    let params = &inner.params;

    let solve_cfg = SolveConfig::default().sanitize(params);
    let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
    let ir = solve_cfg
        .build_ir(&inner, &mut |_| {})
        .expect("build_ir succeeds on tight coupled synthetic class");

    let heuristic_cfg = HeuristicConfig {
        stop_on_first_solution: true,
        time_limit_ms: Some(15_000),
        ..Default::default()
    };
    let cancel = CancelToken::new();

    let t0 = Instant::now();
    let outcome = solve_configured_ir(params, &ir, &heuristic_cfg, &cancel)
        .expect("solve_configured_ir succeeds");
    let elapsed = t0.elapsed();

    println!(
        "[tight_coupled_synthetic_class] status={:?} elapsed={:.1}ms nodes={} backtracks={} props={} rollbacks={} restarts={} presolved={}/{} obj={:?}",
        outcome.status,
        elapsed.as_secs_f64() * 1000.0,
        outcome.stats.nodes,
        outcome.stats.backtracks,
        outcome.stats.propagations,
        outcome.stats.inter_epoch_rollbacks,
        outcome.stats.restarts,
        outcome.stats.presolved_constraints,
        outcome.stats.original_constraints,
        outcome.stats.best_objective,
    );

    assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
    let sol = outcome
        .best_solution
        .as_ref()
        .expect("tight coupled synthetic class must find a valid solution");

    // 1. CompiledEvaluator exact feasibility & objective verification.
    let ir_eval = ir.compile_evaluator();
    let mut scratch = ir_eval.new_scratch();
    assert!(
        ir_eval
            .is_feasible(&sol.base_values, &mut scratch)
            .expect("is_feasible succeeds"),
        "solution must be feasible according to CompiledEvaluator"
    );
    let ir_obj = ir_eval
        .eval_objective(&sol.base_values, &mut scratch)
        .expect("eval_objective succeeds");
    assert!(
        (sol.objective - ir_obj).abs() < 1e-6,
        "solution objective {} != CompiledEvaluator objective {}",
        sol.objective,
        ir_obj
    );

    // 2. Decode into Colloscope.
    let colloscope = decode_ir_solution(params, &ir, &fixed_groups, &sol.base_values)
        .expect("decoded tight coupled solution must be structurally valid");

    // 3. ConfiguredColloscopeEvaluator compatibility & 0 hard violations.
    let cfg_eval = ConfiguredColloscopeEvaluator::new(params, &ir, &fixed_groups);
    cfg_eval
        .validate_compatible(params, &colloscope, &fixed_groups)
        .expect("decoded colloscope is compatible with params and fixed group lists");
    let cfg_blame = cfg_eval.check(&colloscope);
    assert!(
        cfg_blame.is_empty(),
        "expected 0 hard violations on ConfiguredColloscopeEvaluator, got {}: {:?}",
        cfg_blame.len(),
        cfg_blame.iter().take(5).collect::<Vec<_>>()
    );

    // 4. Full ColloscopeEvaluator: 0 hard violations & exact objective match.
    let full_eval = ColloscopeEvaluator::new_with_mode(params, BuildMode::Full);
    let full_blame = full_eval.check(&colloscope);
    assert!(
        full_blame.is_empty(),
        "expected 0 hard violations on ColloscopeEvaluator, got {}: {:?}",
        full_blame.len(),
        full_blame.iter().take(5).collect::<Vec<_>>()
    );
    let full_obj = full_eval.eval_objective(&colloscope);
    assert!(
        (sol.objective - full_obj).abs() < 1e-6,
        "solution objective {} != ColloscopeEvaluator objective {}",
        sol.objective,
        full_obj
    );

    // 5. Verify Subject 1 has 0 interrogations on week index 9 (excluded by pause WeekPattern).
    let pause_week_id = params.walk_weeks().nth(9).expect("week index 9 exists").1;
    let subj1_id = params
        .subjects
        .ordered_subject_list
        .iter()
        .find(|(_, s)| s.parameters.name == "Subject1")
        .map(|(id, _)| id)
        .expect("Subject1 exists");
    let mut subj1_slot_count = 0usize;
    for (slot_id, slot) in params.slots.all_slots() {
        if slot.subject_id == subj1_id {
            subj1_slot_count += 1;
            let assigned = colloscope.interrogation(*slot_id, pause_week_id);
            assert!(
                assigned.is_none_or(|gs| gs.is_empty()),
                "Subject1 slot {slot_id:?} must have 0 interrogations on paused week 9, got {assigned:?}"
            );
        }
    }
    assert_eq!(subj1_slot_count, 6, "Subject1 must have 6 slots");
}

fn fmt_ms(d: Duration) -> String {
    format!("{:.2} ms", d.as_secs_f64() * 1000.0)
}

fn fmt_opt_obj(obj: Option<f64>) -> String {
    match obj {
        Some(v) => format!("{v:.2}"),
        None => "-".to_string(),
    }
}

fn fmt_delta_3s(baseline_3s: Option<f64>, lns_3s: Option<f64>) -> String {
    match (baseline_3s, lns_3s) {
        (Some(base), Some(lns)) => {
            let diff = lns - base;
            if base.abs() > 1e-9 {
                let rel_pct = (diff / base.abs()) * 100.0;
                format!("{diff:+.2} ({rel_pct:+.2}%)")
            } else {
                format!("{diff:+.2} (n/a)")
            }
        }
        _ => "n/a".to_string(),
    }
}

struct AnytimeBenchRun {
    outcome: SolveOutcome,
    obj_first: Option<f64>,
    obj_1s: Option<f64>,
    obj_3s: Option<f64>,
    violations: Option<usize>,
}

fn run_anytime_bench(
    params: &Parameters,
    ir: &collomatique_constraints_colloscopes::ConfiguredIrModel,
    fixed_groups: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    lns_enabled: bool,
    time_limit_ms: u64,
) -> AnytimeBenchRun {
    let cfg = HeuristicConfig {
        stop_on_first_solution: false,
        time_limit_ms: Some(time_limit_ms),
        lns_enabled,
        ..Default::default()
    };
    let cancel = CancelToken::new();
    let mut obj_first: Option<f64> = None;
    let mut obj_1s: Option<f64> = None;
    let mut obj_3s: Option<f64> = None;

    let outcome = solve_configured_ir_with_events(params, ir, &cfg, &cancel, |ev| match ev {
        IrSolverEvent::Snapshot(snap) => {
            assert!(
                snap.stats.lns_improvements <= snap.stats.lns_iterations,
                "snapshot invariant violated: {} > {}",
                snap.stats.lns_improvements,
                snap.stats.lns_iterations
            );
        }
        IrSolverEvent::Incumbent(inc) => {
            assert!(
                inc.stats.lns_improvements <= inc.stats.lns_iterations,
                "incumbent invariant violated: {} > {}",
                inc.stats.lns_improvements,
                inc.stats.lns_iterations
            );
            if obj_first.is_none() {
                obj_first = Some(inc.objective);
            }
            if inc.stats.elapsed_ms <= 1_000 {
                obj_1s = Some(inc.objective);
            }
            if inc.stats.elapsed_ms <= time_limit_ms {
                obj_3s = Some(inc.objective);
            }
        }
        IrSolverEvent::ParetoArchive(_) => {}
        IrSolverEvent::Finished(fin) => {
            assert!(
                fin.stats.lns_improvements <= fin.stats.lns_iterations,
                "finished invariant violated: {} > {}",
                fin.stats.lns_improvements,
                fin.stats.lns_iterations
            );
        }
    })
    .expect("anytime solve succeeds");

    if obj_3s.is_none() {
        obj_3s = outcome.stats.best_objective;
    }

    let violations = outcome.best_solution.as_ref().map(|sol| {
        let collo = decode_ir_solution(params, ir, fixed_groups, &sol.base_values)
            .expect("decoded anytime benchmark solution must be structurally valid");
        let eval = ConfiguredColloscopeEvaluator::new(params, ir, fixed_groups);
        eval.check(&collo).len()
    });

    AnytimeBenchRun {
        outcome,
        obj_first,
        obj_1s,
        obj_3s,
        violations,
    }
}

fn bench_scenario(label: &str, inner: &InnerData, solve_cfg: SolveConfig, budget_ms: u64) {
    let params = &inner.params;
    let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);

    let t0 = Instant::now();
    let ir = solve_cfg
        .build_ir(inner, &mut |_| {})
        .expect("build_ir succeeds");
    let dt_build_ir = t0.elapsed();
    let ir_stats = ir.stats();

    let plan = build_ir_epoch_plan(params, &ir);

    // 1. First-solution run (stop_on_first_solution: true -> LNS must never run)
    let first_cfg = HeuristicConfig {
        stop_on_first_solution: true,
        time_limit_ms: Some(budget_ms),
        ..Default::default()
    };
    let cancel = CancelToken::new();
    let t_first = Instant::now();
    let first_outcome = solve_configured_ir(params, &ir, &first_cfg, &cancel)
        .expect("first-solution solve succeeds");
    let dt_first = t_first.elapsed();

    assert_eq!(
        first_outcome.stats.lns_iterations, 0,
        "{label}: stop_on_first_solution must execute 0 LNS iterations"
    );
    assert_eq!(
        first_outcome.stats.lns_improvements, 0,
        "{label}: stop_on_first_solution must report 0 LNS improvements"
    );

    let orig_c = first_outcome.stats.original_constraints;
    let pres_c = first_outcome.stats.presolved_constraints;
    let dedup_ratio = if pres_c > 0 {
        orig_c as f64 / pres_c as f64
    } else {
        0.0
    };
    let nodes_per_sec = if dt_first.as_secs_f64() > 0.0 {
        first_outcome.stats.nodes as f64 / dt_first.as_secs_f64()
    } else {
        0.0
    };

    // 2. Anytime 3-second baseline run without LNS (Plan 4b baseline)
    let no_lns = run_anytime_bench(params, &ir, &fixed_groups, false, 3_000);
    assert_eq!(
        no_lns.outcome.stats.lns_iterations, 0,
        "{label}: lns_enabled=false must execute 0 LNS iterations"
    );
    assert_eq!(
        no_lns.outcome.stats.lns_improvements, 0,
        "{label}: lns_enabled=false must report 0 LNS improvements"
    );
    if let Some(v) = no_lns.violations {
        assert_eq!(v, 0, "{label}: no-LNS anytime best solution has violations");
    }

    // 3. Anytime 3-second run with LNS (Plan 4c)
    let with_lns = run_anytime_bench(params, &ir, &fixed_groups, true, 3_000);
    assert!(
        with_lns.outcome.stats.lns_improvements <= with_lns.outcome.stats.lns_iterations,
        "{label}: lns_improvements ({}) > lns_iterations ({})",
        with_lns.outcome.stats.lns_improvements,
        with_lns.outcome.stats.lns_iterations
    );
    if ir_stats.num_objectives == 0 {
        assert_eq!(
            with_lns.outcome.stats.lns_iterations, 0,
            "{label}: pure feasibility problem (0 objectives) must execute 0 LNS iterations"
        );
        assert_eq!(
            with_lns.outcome.stats.lns_improvements, 0,
            "{label}: pure feasibility problem (0 objectives) must report 0 LNS improvements"
        );
    }
    if let Some(v) = with_lns.violations {
        assert_eq!(v, 0, "{label}: LNS anytime best solution has violations");
    }

    let valid_note = match first_outcome.best_solution.as_ref() {
        Some(sol) => {
            let collo = decode_ir_solution(params, &ir, &fixed_groups, &sol.base_values)
                .expect("decoded benchmark solution valid");
            let eval = ConfiguredColloscopeEvaluator::new(params, &ir, &fixed_groups);
            let violations = eval.check(&collo).len();
            assert_eq!(
                violations, 0,
                "{label}: first-solution run produced {violations} violations"
            );
            format!("valid (violations={violations})")
        }
        None => "NO SOLUTION".to_string(),
    };

    println!("\n================================================================");
    println!("IR SOLVER BENCHMARK: {label}");
    println!("================================================================");
    println!(
        "  IR build:          {} (base={}, extras={}, constraints={}, objectives={}, epochs={})",
        fmt_ms(dt_build_ir),
        ir_stats.num_base_vars,
        ir_stats.num_extras,
        ir_stats.num_constraints,
        ir_stats.num_objectives,
        plan.epochs.len(),
    );
    println!(
        "  Presolve dedup:    {} -> {} constraints ({:.2}x reduction)",
        orig_c, pres_c, dedup_ratio,
    );
    println!(
        "  1st solution:      status={:?} ({valid_note}) in {}",
        first_outcome.status,
        fmt_ms(dt_first),
    );
    println!(
        "  1st sol counters:  nodes={} ({:.0} nodes/s) backtracks={} propagations={} rollbacks={} restarts={} max_epoch={}/{}",
        first_outcome.stats.nodes,
        nodes_per_sec,
        first_outcome.stats.backtracks,
        first_outcome.stats.propagations,
        first_outcome.stats.inter_epoch_rollbacks,
        first_outcome.stats.restarts,
        first_outcome.stats.max_epoch_reached,
        plan.epochs.len(),
    );
    println!(
        "  Anytime 3s no-LNS: solutions={} nodes={} backtracks={} rollbacks={} restarts={} max_epoch={}/{} violations={:?}",
        no_lns.outcome.stats.solutions_found,
        no_lns.outcome.stats.nodes,
        no_lns.outcome.stats.backtracks,
        no_lns.outcome.stats.inter_epoch_rollbacks,
        no_lns.outcome.stats.restarts,
        no_lns.outcome.stats.max_epoch_reached,
        plan.epochs.len(),
        no_lns.violations,
    );
    println!(
        "    Obj (no-LNS):    1st={} | 1s={} | 3s={}",
        fmt_opt_obj(no_lns.obj_first),
        fmt_opt_obj(no_lns.obj_1s),
        fmt_opt_obj(no_lns.obj_3s),
    );
    println!(
        "  Anytime 3s LNS:    solutions={} nodes={} backtracks={} rollbacks={} restarts={} lns={}/{} max_epoch={}/{} violations={:?}",
        with_lns.outcome.stats.solutions_found,
        with_lns.outcome.stats.nodes,
        with_lns.outcome.stats.backtracks,
        with_lns.outcome.stats.inter_epoch_rollbacks,
        with_lns.outcome.stats.restarts,
        with_lns.outcome.stats.lns_improvements,
        with_lns.outcome.stats.lns_iterations,
        with_lns.outcome.stats.max_epoch_reached,
        plan.epochs.len(),
        with_lns.violations,
    );
    println!(
        "    Obj (LNS):       1st={} | 1s={} | 3s={} | delta_3s={}",
        fmt_opt_obj(with_lns.obj_first),
        fmt_opt_obj(with_lns.obj_1s),
        fmt_opt_obj(with_lns.obj_3s),
        fmt_delta_3s(no_lns.obj_3s, with_lns.obj_3s),
    );
}

#[test]
#[ignore]
fn bench_hogwarts_and_synthetic_48s_release() {
    let hogwarts = load_hogwarts();

    // 1. Hogwarts (fixed group lists — default)
    let fixed_cfg = SolveConfig::default().sanitize(&hogwarts.params);
    bench_scenario("Hogwarts (fixed group lists)", &hogwarts, fixed_cfg, 10_000);

    // 2. Hogwarts (free group lists, softly anchored — unspecialized BoolDot IR)
    let mut free_anchored_cfg = SolveConfig::default().sanitize(&hogwarts.params);
    for gd in free_anchored_cfg.group_lists.values_mut() {
        gd.recompute = Some(GroupListRecompute {
            previous_values_as_objective: true,
        });
    }
    bench_scenario(
        "Hogwarts (free group lists, L1 anchored / unspecialized BoolDot)",
        &hogwarts,
        free_anchored_cfg,
        10_000,
    );

    // 3. Synthetic 48-student class (fixed group lists)
    let synthetic = build_large_synthetic_class();
    let synth_cfg = SolveConfig::default().sanitize(&synthetic.params);
    bench_scenario(
        "synthetic_48s_5subj_16g_30w_hard_all_windows (fixed groups)",
        &synthetic,
        synth_cfg,
        10_000,
    );

    // 4. Tight coupled synthetic 33-student class (fixed group lists)
    let tight_synthetic = build_tight_coupled_synthetic_class();
    let tight_cfg = SolveConfig::default().sanitize(&tight_synthetic.params);
    bench_scenario(
        "tight_coupled_synthetic_33s_4subj_11g_20w (fixed groups)",
        &tight_synthetic,
        tight_cfg,
        10_000,
    );
}

struct Plan4dFirstRun {
    outcome: SolveOutcome,
    elapsed: Duration,
    violations: Option<usize>,
}

struct Plan4dAnytimeRun {
    outcome: SolveOutcome,
    obj_first: Option<f64>,
    obj_1s: Option<f64>,
    obj_3s: Option<f64>,
    violations: Option<usize>,
}

fn run_plan4d_first(
    label: &str,
    params: &Parameters,
    ir: &collomatique_constraints_colloscopes::ConfiguredIrModel,
    fixed_groups: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    threads: usize,
    time_limit_ms: u64,
) -> Plan4dFirstRun {
    let cfg = HeuristicConfig {
        stop_on_first_solution: true,
        lns_enabled: true,
        threads: Some(threads),
        time_limit_ms: Some(time_limit_ms),
        ..Default::default()
    };
    let cancel = CancelToken::new();
    let t0 = Instant::now();
    let outcome = solve_configured_ir_portfolio(params, ir, &cfg, &cancel)
        .unwrap_or_else(|e| panic!("{label} ({threads}t first): solve failed: {e:?}"));
    let elapsed = t0.elapsed();

    assert_eq!(
        outcome.stats.lns_iterations, 0,
        "{label} ({threads}t first): stop_on_first_solution must execute 0 LNS iterations"
    );
    assert_eq!(
        outcome.stats.lns_improvements, 0,
        "{label} ({threads}t first): stop_on_first_solution must report 0 LNS improvements"
    );

    let violations = outcome.best_solution.as_ref().map(|sol| {
        let collo = decode_ir_solution(params, ir, fixed_groups, &sol.base_values)
            .unwrap_or_else(|| panic!("{label} ({threads}t first): decoded solution invalid"));
        let eval = ConfiguredColloscopeEvaluator::new(params, ir, fixed_groups);
        let v = eval.check(&collo).len();
        assert_eq!(
            v, 0,
            "{label} ({threads}t first): expected 0 hard violations, got {v}"
        );
        v
    });

    Plan4dFirstRun {
        outcome,
        elapsed,
        violations,
    }
}

fn run_plan4d_anytime(
    label: &str,
    params: &Parameters,
    ir: &collomatique_constraints_colloscopes::ConfiguredIrModel,
    fixed_groups: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    threads: usize,
    time_limit_ms: u64,
) -> Plan4dAnytimeRun {
    let cfg = HeuristicConfig {
        stop_on_first_solution: false,
        lns_enabled: true,
        threads: Some(threads),
        time_limit_ms: Some(time_limit_ms),
        ..Default::default()
    };
    let cancel = CancelToken::new();
    let mut obj_first: Option<f64> = None;
    let mut obj_1s: Option<f64> = None;
    let mut obj_3s: Option<f64> = None;
    let mut prev_obj: Option<f64> = None;

    let outcome =
        solve_configured_ir_portfolio_with_events(params, ir, &cfg, &cancel, |ev| match ev {
            IrSolverEvent::Snapshot(snap) => {
                assert!(
                    snap.stats.lns_improvements <= snap.stats.lns_iterations,
                    "{label} ({threads}t): snapshot lns_improvements ({}) > lns_iterations ({})",
                    snap.stats.lns_improvements,
                    snap.stats.lns_iterations
                );
            }
            IrSolverEvent::Incumbent(inc) => {
                assert!(
                    inc.stats.lns_improvements <= inc.stats.lns_iterations,
                    "{label} ({threads}t): incumbent lns_improvements ({}) > lns_iterations ({})",
                    inc.stats.lns_improvements,
                    inc.stats.lns_iterations
                );
                if let Some(prev) = prev_obj {
                    assert!(
                        inc.objective < prev - 1e-9,
                        "{label} ({threads}t): incumbents must strictly decrease: {} >= {}",
                        inc.objective,
                        prev
                    );
                }
                prev_obj = Some(inc.objective);
                if obj_first.is_none() {
                    obj_first = Some(inc.objective);
                }
                if inc.stats.elapsed_ms <= 1_000 {
                    obj_1s = Some(inc.objective);
                }
                if inc.stats.elapsed_ms <= time_limit_ms {
                    obj_3s = Some(inc.objective);
                }
            }
            IrSolverEvent::ParetoArchive(_) => {}
            IrSolverEvent::Finished(fin) => {
                assert!(
                    fin.stats.lns_improvements <= fin.stats.lns_iterations,
                    "{label} ({threads}t): finished lns_improvements ({}) > lns_iterations ({})",
                    fin.stats.lns_improvements,
                    fin.stats.lns_iterations
                );
            }
        })
        .unwrap_or_else(|e| panic!("{label} ({threads}t anytime): solve failed: {e:?}"));

    assert!(
        outcome.stats.lns_improvements <= outcome.stats.lns_iterations,
        "{label} ({threads}t anytime): outcome lns_improvements ({}) > lns_iterations ({})",
        outcome.stats.lns_improvements,
        outcome.stats.lns_iterations
    );

    if obj_3s.is_none() {
        obj_3s = outcome.stats.best_objective;
    }

    let violations = outcome.best_solution.as_ref().map(|sol| {
        let collo = decode_ir_solution(params, ir, fixed_groups, &sol.base_values)
            .unwrap_or_else(|| panic!("{label} ({threads}t anytime): decoded solution invalid"));
        let eval = ConfiguredColloscopeEvaluator::new(params, ir, fixed_groups);
        let v = eval.check(&collo).len();
        assert_eq!(
            v, 0,
            "{label} ({threads}t anytime): expected 0 hard violations, got {v}"
        );
        v
    });

    Plan4dAnytimeRun {
        outcome,
        obj_first,
        obj_1s,
        obj_3s,
        violations,
    }
}

fn bench_plan4d_scenario(label: &str, inner: &InnerData, solve_cfg: SolveConfig) {
    let params = &inner.params;
    let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);

    let t0 = Instant::now();
    let ir = solve_cfg
        .build_ir(inner, &mut |_| {})
        .expect("build_ir succeeds");
    let dt_build_ir = t0.elapsed();
    let ir_stats = ir.stats();
    let plan = build_ir_epoch_plan(params, &ir);

    let first_1t = run_plan4d_first(label, params, &ir, &fixed_groups, 1, 10_000);
    let first_4t = run_plan4d_first(label, params, &ir, &fixed_groups, 4, 10_000);

    let any_1t = run_plan4d_anytime(label, params, &ir, &fixed_groups, 1, 3_000);
    let any_4t = run_plan4d_anytime(label, params, &ir, &fixed_groups, 4, 3_000);

    let speedup = if first_4t.elapsed.as_secs_f64() > 0.0 {
        format!(
            "{:.2}x",
            first_1t.elapsed.as_secs_f64() / first_4t.elapsed.as_secs_f64()
        )
    } else {
        "n/a".to_string()
    };

    let fmt_v = |v: Option<usize>| match v {
        Some(n) => format!("violations={n}"),
        None => "NO_SOLUTION".to_string(),
    };

    println!("\n================================================================");
    println!("PLAN 4d BENCHMARK (1t ILS vs 4t Portfolio): {label}");
    println!("================================================================");
    println!(
        "  IR build:     {} (base={}, extras={}, constraints={}, objectives={}, epochs={})",
        fmt_ms(dt_build_ir),
        ir_stats.num_base_vars,
        ir_stats.num_extras,
        ir_stats.num_constraints,
        ir_stats.num_objectives,
        plan.epochs.len(),
    );
    println!(
        "  1st (1t ILS): status={:?} time={} obj={} nodes={} restarts={} {}",
        first_1t.outcome.status,
        fmt_ms(first_1t.elapsed),
        fmt_opt_obj(first_1t.outcome.stats.best_objective),
        first_1t.outcome.stats.nodes,
        first_1t.outcome.stats.restarts,
        fmt_v(first_1t.violations),
    );
    println!(
        "  1st (4t Prt): status={:?} time={} obj={} nodes={} restarts={} {} | speedup={}",
        first_4t.outcome.status,
        fmt_ms(first_4t.elapsed),
        fmt_opt_obj(first_4t.outcome.stats.best_objective),
        first_4t.outcome.stats.nodes,
        first_4t.outcome.stats.restarts,
        fmt_v(first_4t.violations),
        speedup,
    );
    println!(
        "  3s  (1t ILS): 1st={} | 1s={} | 3s={} | lns={}/{} restarts={} nodes={} {}",
        fmt_opt_obj(any_1t.obj_first),
        fmt_opt_obj(any_1t.obj_1s),
        fmt_opt_obj(any_1t.obj_3s),
        any_1t.outcome.stats.lns_improvements,
        any_1t.outcome.stats.lns_iterations,
        any_1t.outcome.stats.restarts,
        any_1t.outcome.stats.nodes,
        fmt_v(any_1t.violations),
    );
    println!(
        "  3s  (4t Prt): 1st={} | 1s={} | 3s={} | delta_3s={} | lns={}/{} restarts={} nodes={} {}",
        fmt_opt_obj(any_4t.obj_first),
        fmt_opt_obj(any_4t.obj_1s),
        fmt_opt_obj(any_4t.obj_3s),
        fmt_delta_3s(any_1t.obj_3s, any_4t.obj_3s),
        any_4t.outcome.stats.lns_improvements,
        any_4t.outcome.stats.lns_iterations,
        any_4t.outcome.stats.restarts,
        any_4t.outcome.stats.nodes,
        fmt_v(any_4t.violations),
    );
}

#[test]
#[ignore]
fn bench_plan4d_ils_1t_vs_portfolio_4t() {
    let hogwarts = load_hogwarts();

    // 1. hogwarts_fixed
    let fixed_cfg = SolveConfig::default().sanitize(&hogwarts.params);
    bench_plan4d_scenario("hogwarts_fixed", &hogwarts, fixed_cfg);

    // 2. hogwarts_free (softly anchored / unspecialized BoolDot)
    let mut free_anchored_cfg = SolveConfig::default().sanitize(&hogwarts.params);
    for gd in free_anchored_cfg.group_lists.values_mut() {
        gd.recompute = Some(GroupListRecompute {
            previous_values_as_objective: true,
        });
    }
    bench_plan4d_scenario("hogwarts_free", &hogwarts, free_anchored_cfg);

    // 3. synthetic_48s
    let synthetic = build_large_synthetic_class();
    let synth_cfg = SolveConfig::default().sanitize(&synthetic.params);
    bench_plan4d_scenario("synthetic_48s", &synthetic, synth_cfg);

    // 4. tight_coupled_synthetic_33s
    let tight_synthetic = build_tight_coupled_synthetic_class();
    let tight_cfg = SolveConfig::default().sanitize(&tight_synthetic.params);
    bench_plan4d_scenario("tight_coupled_synthetic_33s", &tight_synthetic, tight_cfg);
}
