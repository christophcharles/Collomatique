//! Differential oracles and unit tests for [`ConfiguredColloscopeEvaluator`] and
//! [`ColloscopeEvaluator::validate_compatible`].
//!
//! Verifies exact parity between [`ConfiguredColloscopeEvaluator::check`] /
//! [`ConfiguredColloscopeEvaluator::check_with_scratch`] and the reference ILP checker
//! (`checker_solution_from_data_with` + `check_group_lists`) across:
//! 1. `SolveConfig::default()` on empty and solved colloscopes,
//! 2. Non-recomputed period 0 (`recompute: false, use_current_values: false`),
//! 3. Non-recomputed period 0 (`recompute: false, use_current_values: true`) with
//!    `objectify_cross_fixed_period: Some(1000.0)`,
//! 4. Same with `objectify_cross_fixed_period: None`,
//! 5. Recomputed group lists (`previous_values_as_objective: false` and `true`) with
//!    broken placements (`StudentHasGroup`, `StudentsPerGroupMax`,
//!    `StudentNotConcernedByGroupList`),
//! 6. `examples/hogwarts.collomatique` as-is, partial, and with 1st period fixed,
//!    including `ColloscopeEvalScratch` reuse.
//!
//! Also exhaustively unit-tests `ColloscopeEvaluator::validate_compatible` and
//! `ConfiguredColloscopeEvaluator::validate_compatible`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::num::NonZeroU32;
use std::ops::RangeInclusive;
use std::path::PathBuf;

use collomatique_constraints_colloscopes::convert::{ConvertError, build_complete_config};
use collomatique_constraints_colloscopes::ids::GlobalWeek;
use collomatique_constraints_colloscopes::{
    ColloscopeEvaluator, ConfiguredColloscopeEvaluator, ConfiguredColloscopeModel,
    ConfiguredConstraintDesc, ConstraintDesc, GroupListRecompute, GroupListSolveData, MinimalBlame,
    PeriodSolveData, PreferenceConstraint, ProgressiveConstraint, QualityConstraint, SolveConfig,
    StructuralConstraint, Var, check_group_lists,
};
use collomatique_ilp::solvers::collo_cbc::ColloCbcSolver;
use collomatique_ilp::solvers::{CallbackSolverModel, ProgressIncumbentInfo, Solver};
use collomatique_state::{AppState, traits::Manager};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
use collomatique_state_colloscopes::ids::{
    GroupListId, Id, PeriodId, SlotId, StudentId, SubjectId, TeacherId, WeekId, WeekPatternId,
};
use collomatique_state_colloscopes::slots::Slot;
use collomatique_state_colloscopes::students::Student;
use collomatique_state_colloscopes::teachers::Teacher;
use collomatique_state_colloscopes::week_patterns::WeekPattern;
use collomatique_state_colloscopes::weeks::WeekDesc;
use collomatique_state_colloscopes::{
    AssignmentOp, Data, GroupListOp, InnerData, NewId, NonEmptyRangeInclusive, Op, PeriodOp,
    SlotOp, StudentOp, Subject, SubjectInterrogationParameters, SubjectOp, SubjectParameters,
    SubjectPeriodicity, TeacherOp, WeekOp, WeekPatternOp,
};
use collomatique_storage::deserialize_data;
use collomatique_time::{NonZeroMinutes, SlotStart, Weekday, WholeMinuteTime};

// Compile-time assertion that `ConfiguredColloscopeEvaluator` is `Send + Sync`.
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ConfiguredColloscopeEvaluator>();
};

fn nz(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).unwrap()
}

fn ner_nz(range: RangeInclusive<NonZeroU32>) -> NonEmptyRangeInclusive<NonZeroU32> {
    NonEmptyRangeInclusive::try_from(range).unwrap()
}

fn slot_start(weekday: chrono::Weekday, hour: u32, minute: u32) -> SlotStart {
    SlotStart {
        weekday: Weekday(weekday),
        start_time: WholeMinuteTime::new(chrono::NaiveTime::from_hms_opt(hour, minute, 0).unwrap())
            .unwrap(),
    }
}

fn make_slot(
    subject_id: SubjectId,
    teacher_id: TeacherId,
    weekday: chrono::Weekday,
    hour: u32,
    week_pattern: Option<WeekPatternId>,
) -> Slot {
    Slot {
        subject_id,
        teacher_id,
        start_time: slot_start(weekday, hour, 0),
        extra_info: String::new(),
        week_pattern,
        cost: 0,
    }
}

fn make_subject(
    name: &str,
    students_per_group: RangeInclusive<u32>,
    groups_per_interrogation: RangeInclusive<u32>,
    periodicity: SubjectPeriodicity,
    excluded_periods: BTreeSet<PeriodId>,
    week_pattern: Option<WeekPatternId>,
) -> Subject {
    Subject {
        parameters: SubjectParameters {
            name: name.into(),
            interrogation_parameters: Some(SubjectInterrogationParameters {
                students_per_group: ner_nz(
                    nz(*students_per_group.start())..=nz(*students_per_group.end()),
                ),
                groups_per_interrogation: ner_nz(
                    nz(*groups_per_interrogation.start())..=nz(*groups_per_interrogation.end()),
                ),
                duration: NonZeroMinutes::new(60).unwrap(),
                take_duration_into_account: true,
                periodicity,
            }),
        },
        excluded_periods,
        week_pattern,
    }
}

fn make_group_list(
    name: &str,
    min_students: u32,
    max_students: u32,
    group_count: usize,
) -> GroupList {
    GroupList::from_params(GroupListParameters {
        name: name.into(),
        students_per_group: ner_nz(nz(min_students)..=nz(max_students)),
        group_names: vec![None; group_count],
    })
}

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

fn add_period(app: &mut AppState<Data, String>, prev: Option<PeriodId>) -> PeriodId {
    match prev {
        None => apply_new!(
            app,
            Op::Period(PeriodOp::AddFront),
            NewId::PeriodId,
            "period"
        ),
        Some(p) => apply_new!(
            app,
            Op::Period(PeriodOp::AddAfter(p)),
            NewId::PeriodId,
            "period"
        ),
    }
}

fn add_week(
    app: &mut AppState<Data, String>,
    period: PeriodId,
    prev: Option<WeekId>,
    interrogations: bool,
) -> WeekId {
    match prev {
        None => apply_new!(
            app,
            Op::Week(WeekOp::AddFront(period, WeekDesc::new(interrogations))),
            NewId::WeekId,
            "week"
        ),
        Some(w) => apply_new!(
            app,
            Op::Week(WeekOp::AddAfter(w, WeekDesc::new(interrogations))),
            NewId::WeekId,
            "week"
        ),
    }
}

/// Reference ILP oracle using `checker_solution_from_data_with` + `check_group_lists`
/// merged directly into `MinimalBlame::new()`.
fn ilp_configured_blame(
    model: &ConfiguredColloscopeModel,
    params: &Parameters,
    colloscope: &Colloscope,
    fixed_ids: &BTreeSet<GroupListId>,
) -> HashSet<ConfiguredConstraintDesc> {
    let config = build_complete_config(params, colloscope, fixed_ids)
        .expect("colloscope compatible with params");
    let solver = ColloCbcSolver::new();
    let sol = model
        .checker_solution_from_data_with(&config, |pb| {
            solver
                .build_model(pb)
                .solve_with_callback(|progress| progress.incumbent_info().is_none())
                .config
        })
        .expect("ILP checker reconstruction should succeed");

    let mut blame: MinimalBlame<ConfiguredConstraintDesc> = MinimalBlame::new();
    for desc in sol.minimal_blame().iter() {
        blame.push((*desc).clone());
    }
    for v in check_group_lists(params, colloscope) {
        blame.push(ConfiguredConstraintDesc::Inner(ConstraintDesc::from(v)));
    }
    blame.iter().cloned().collect()
}

fn build_configured_model_and_evaluator(
    config: &SolveConfig,
    params: &Parameters,
    base_colloscope: &Colloscope,
) -> (
    ConfiguredColloscopeModel,
    ConfiguredColloscopeEvaluator,
    ConfiguredColloscopeEvaluator,
    BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
) {
    let inner = InnerData {
        params: params.clone(),
        colloscope: base_colloscope.clone(),
        ..Default::default()
    };
    let fixed = config.fixed_group_lists(params, base_colloscope);
    let mut noop_log = |_: &str| {};
    let ir = config
        .build_ir(&inner, &mut noop_log)
        .expect("SolveConfig::build_ir should succeed");
    let eval_ir = ConfiguredColloscopeEvaluator::from_ir(params, &ir, &fixed);
    let model = config
        .build_model(&inner, &mut noop_log)
        .expect("SolveConfig::build_model should succeed");
    let eval_legacy = ConfiguredColloscopeEvaluator::new(params, &model, &fixed);
    (model, eval_ir, eval_legacy, fixed)
}

fn assert_eval_matches_ilp(
    label: &str,
    model: &ConfiguredColloscopeModel,
    eval_ir: &ConfiguredColloscopeEvaluator,
    eval_legacy: &ConfiguredColloscopeEvaluator,
    params: &Parameters,
    colloscope: &Colloscope,
    fixed: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
) -> HashSet<ConfiguredConstraintDesc> {
    let fixed_ids: BTreeSet<GroupListId> = fixed.keys().copied().collect();
    let ir_blame: HashSet<ConfiguredConstraintDesc> =
        eval_ir.check(colloscope).iter().cloned().collect();
    let legacy_blame: HashSet<ConfiguredConstraintDesc> =
        eval_legacy.check(colloscope).iter().cloned().collect();
    let ilp_blame = ilp_configured_blame(model, params, colloscope, &fixed_ids);

    if ir_blame != legacy_blame {
        let only_ir: Vec<_> = ir_blame.difference(&legacy_blame).collect();
        let only_legacy: Vec<_> = legacy_blame.difference(&ir_blame).collect();
        panic!(
            "[{label}] ConfiguredColloscopeEvaluator::from_ir mismatch vs legacy ::new!\n\
             Only in from_ir ({}): {only_ir:#?}\n\
             Only in legacy ({}): {only_legacy:#?}",
            only_ir.len(),
            only_legacy.len()
        );
    }

    if ir_blame != ilp_blame {
        let only_eval: Vec<_> = ir_blame.difference(&ilp_blame).collect();
        let only_ilp: Vec<_> = ilp_blame.difference(&ir_blame).collect();
        panic!(
            "[{label}] ConfiguredColloscopeEvaluator::from_ir mismatch vs ILP oracle!\n\
             Only in evaluator ({}): {only_eval:#?}\n\
             Only in ILP oracle ({}): {only_ilp:#?}",
            only_eval.len(),
            only_ilp.len()
        );
    }
    ir_blame
}

/// Compact 2-period fixture with an exact periodicity of 2 weeks:
/// - `p0`: weeks `w0` (GlobalWeek 0), `w1` (GlobalWeek 1)
/// - `p1`: weeks `w2` (GlobalWeek 2), `w3` (GlobalWeek 3)
/// - Sliding windows: `[0, 1]` (pure `p0`), `[1, 2]` (cross-period), `[2, 3]` (pure `p1`).
/// - 2 concerned students (`s0`, `s1`) + 1 unconcerned student (`s_unconcerned`).
/// - 1 group list `gl` with 2 groups (`students_per_group: 1..=1`).
/// - 1 slot `slot0` (`groups_per_interrogation: 1..=1`).
struct TwoPeriodFixture {
    params: Parameters,
    p0: PeriodId,
    p1: PeriodId,
    w0: WeekId,
    w2: WeekId,
    w3: WeekId,
    gl: GroupListId,
    s0: StudentId,
    s1: StudentId,
    slot0: SlotId,
    solved: Colloscope,
}

fn make_two_period_fixture() -> TwoPeriodFixture {
    let mut app = AppState::new(Data::new());

    let p0 = add_period(&mut app, None);
    let p1 = add_period(&mut app, Some(p0));

    let w0 = add_week(&mut app, p0, None, true);
    let w1 = add_week(&mut app, p0, Some(w0), true);
    let w2 = add_week(&mut app, p1, None, true);
    let w3 = add_week(&mut app, p1, Some(w2), true);

    let s0 = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s0"
    );
    let s1 = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s1"
    );

    let subj = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            None,
            make_subject(
                "Maths",
                1..=1,
                1..=1,
                SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(2),
                },
                BTreeSet::new(),
                None,
            ),
        )),
        NewId::SubjectId,
        "subj"
    );

    let t0 = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: BTreeSet::from([subj]),
        })),
        NewId::TeacherId,
        "t0"
    );

    let slot0 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj, t0, chrono::Weekday::Mon, 10, None),
        )),
        NewId::SlotId,
        "slot0"
    );

    let gl = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("GL", 1, 1, 2))),
        NewId::GroupListId,
        "gl"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(p0, subj, Some(gl))),
        "assign gl p0"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(p1, subj, Some(gl))),
        "assign gl p1"
    );

    let enrolled = BTreeSet::from([s0, s1]);
    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(p0, subj, enrolled.clone())),
        "enroll p0"
    );
    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(p1, subj, enrolled)),
        "enroll p1"
    );

    let params = app.get_data().get_inner_data().params.clone();

    let mut solved = Colloscope::default();
    solved.set_group_list(gl, BTreeMap::from([(s0, 0), (s1, 1)]));
    solved.set_interrogation(slot0, w0, BTreeSet::from([0]));
    solved.set_interrogation(slot0, w1, BTreeSet::from([1]));
    solved.set_interrogation(slot0, w2, BTreeSet::from([0]));
    solved.set_interrogation(slot0, w3, BTreeSet::from([1]));

    TwoPeriodFixture {
        params,
        p0,
        p1,
        w0,
        w2,
        w3,
        gl,
        s0,
        s1,
        slot0,
        solved,
    }
}

/// Returns `true` iff `desc` is a pure `p0` constraint (only touching global weeks 0 and/or 1).
fn is_pure_p0_inner_desc(desc: &ConfiguredConstraintDesc) -> bool {
    let ConfiguredConstraintDesc::Inner(inner) = desc else {
        return false;
    };
    let in_p0 = |w: GlobalWeek| w.0 <= 1;
    match inner {
        ConstraintDesc::Level1(StructuralConstraint::ForbiddenGroup { week, .. })
        | ConstraintDesc::Level2(QualityConstraint::GroupCountPerInterrogationMax {
            week, ..
        })
        | ConstraintDesc::Level3(ProgressiveConstraint::GroupCountPerInterrogationMin {
            week,
            ..
        }) => in_p0(*week),
        ConstraintDesc::Level2(QualityConstraint::PeriodicityInterrogationCountMax {
            first_week,
            last_week,
            ..
        })
        | ConstraintDesc::Level2(QualityConstraint::PeriodicitySeparation {
            first_week,
            last_week,
            ..
        })
        | ConstraintDesc::Level3(ProgressiveConstraint::PeriodicityInterrogationCountMin {
            first_week,
            last_week,
            ..
        })
        | ConstraintDesc::Level3(ProgressiveConstraint::PeriodicityInterrogationCountExact {
            first_week,
            last_week,
            ..
        }) => in_p0(*first_week) && in_p0(*last_week),
        _ => false,
    }
}

/// Returns `true` iff `desc` is a pure `p1` constraint (only touching global weeks 2 and/or 3).
fn is_pure_p1_inner_desc(desc: &ConfiguredConstraintDesc) -> bool {
    let ConfiguredConstraintDesc::Inner(inner) = desc else {
        return false;
    };
    let in_p1 = |w: GlobalWeek| w.0 >= 2;
    match inner {
        ConstraintDesc::Level1(StructuralConstraint::ForbiddenGroup { week, .. })
        | ConstraintDesc::Level2(QualityConstraint::GroupCountPerInterrogationMax {
            week, ..
        })
        | ConstraintDesc::Level3(ProgressiveConstraint::GroupCountPerInterrogationMin {
            week,
            ..
        }) => in_p1(*week),
        ConstraintDesc::Level2(QualityConstraint::PeriodicityInterrogationCountMax {
            first_week,
            last_week,
            ..
        })
        | ConstraintDesc::Level2(QualityConstraint::PeriodicitySeparation {
            first_week,
            last_week,
            ..
        })
        | ConstraintDesc::Level3(ProgressiveConstraint::PeriodicityInterrogationCountMin {
            first_week,
            last_week,
            ..
        })
        | ConstraintDesc::Level3(ProgressiveConstraint::PeriodicityInterrogationCountExact {
            first_week,
            last_week,
            ..
        }) => in_p1(*first_week) && in_p1(*last_week),
        _ => false,
    }
}

/// Returns `true` iff `desc` is a cross-period constraint spanning `p0` (<= 1) and `p1` (>= 2).
fn is_cross_period_inner_desc(desc: &ConfiguredConstraintDesc) -> bool {
    let ConfiguredConstraintDesc::Inner(inner) = desc else {
        return false;
    };
    match inner {
        ConstraintDesc::Level2(QualityConstraint::PeriodicityInterrogationCountMax {
            first_week,
            last_week,
            ..
        })
        | ConstraintDesc::Level3(ProgressiveConstraint::PeriodicityInterrogationCountMin {
            first_week,
            last_week,
            ..
        })
        | ConstraintDesc::Level3(ProgressiveConstraint::PeriodicityInterrogationCountExact {
            first_week,
            last_week,
            ..
        }) => first_week.0 <= 1 && last_week.0 >= 2,
        _ => false,
    }
}

// ===========================================================================
// Differential Oracles 1..6
// ===========================================================================

#[test]
fn oracle_1_default_config_empty_and_solved() {
    let fx = make_two_period_fixture();
    let config = SolveConfig::default().sanitize(&fx.params);

    // 1a. Solved colloscope: 0 violations.
    let (model_solved, eval_ir_solved, eval_legacy_solved, fixed_solved) =
        build_configured_model_and_evaluator(&config, &fx.params, &fx.solved);
    let blame_solved = assert_eval_matches_ilp(
        "default_solved",
        &model_solved,
        &eval_ir_solved,
        &eval_legacy_solved,
        &fx.params,
        &fx.solved,
        &fixed_solved,
    );
    assert!(
        blame_solved.is_empty(),
        "solved colloscope should have empty blame, got {blame_solved:#?}"
    );

    // 1b. Empty colloscope (with group placements kept empty): non-empty blame matching ILP.
    let empty = Colloscope::default();
    let (model_empty, eval_ir_empty, eval_legacy_empty, fixed_empty) =
        build_configured_model_and_evaluator(&config, &fx.params, &empty);
    let blame_empty = assert_eval_matches_ilp(
        "default_empty",
        &model_empty,
        &eval_ir_empty,
        &eval_legacy_empty,
        &fx.params,
        &empty,
        &fixed_empty,
    );
    assert!(
        !blame_empty.is_empty(),
        "empty colloscope should report violations"
    );

    // 1c. Empty interrogations with valid fixed group placements checked on `model_solved`.
    let mut empty_interrog = Colloscope::default();
    empty_interrog.set_group_list(fx.gl, BTreeMap::from([(fx.s0, 0), (fx.s1, 1)]));
    let blame_empty_interrog = assert_eval_matches_ilp(
        "default_empty_interrogations",
        &model_solved,
        &eval_ir_solved,
        &eval_legacy_solved,
        &fx.params,
        &empty_interrog,
        &fixed_solved,
    );
    assert!(
        !blame_empty_interrog.is_empty(),
        "colloscope with missing interrogations should report violations"
    );
}

#[test]
fn oracle_2_fixed_period_0_ignore_current_values() {
    let fx = make_two_period_fixture();
    let mut config = SolveConfig::default().sanitize(&fx.params);
    config.periods.insert(
        fx.p0,
        PeriodSolveData {
            recompute: false,
            use_current_values: false,
        },
    );
    config.periods.insert(
        fx.p1,
        PeriodSolveData {
            recompute: true,
            use_current_values: false,
        },
    );

    let (model, eval_ir, eval_legacy, fixed) =
        build_configured_model_and_evaluator(&config, &fx.params, &fx.solved);

    // Modify p0 (clear w0, breaking its Fixed pin and pure-p0 periodicity) AND empty p1.
    let mut candidate = fx.solved.clone();
    candidate.set_interrogation(fx.slot0, fx.w0, BTreeSet::new());
    candidate.set_interrogation(fx.slot0, fx.w2, BTreeSet::new());
    candidate.set_interrogation(fx.slot0, fx.w3, BTreeSet::new());

    let blame = assert_eval_matches_ilp(
        "fixed_p0_ignore_current",
        &model,
        &eval_ir,
        &eval_legacy,
        &fx.params,
        &candidate,
        &fixed,
    );

    assert!(
        blame
            .iter()
            .any(|d| matches!(d, ConfiguredConstraintDesc::Fixed { var: Var::GroupInInterrogation { week, .. }, .. } if *week == GlobalWeek(0))),
        "expected Fixed pin violation on modified p0 week 0, got {blame:#?}"
    );
    assert!(
        !blame.iter().any(is_pure_p0_inner_desc),
        "pure p0 Inner constraints must be dropped when p0 has recompute=false, use_current_values=false; got {blame:#?}"
    );
    assert!(
        blame.iter().any(is_pure_p1_inner_desc),
        "expected Inner violation on empty recomputed p1, got {blame:#?}"
    );
}

#[test]
fn oracle_3_fixed_period_0_use_current_objectify_cross_period() {
    let fx = make_two_period_fixture();
    let mut config = SolveConfig::default().sanitize(&fx.params);
    config.periods.insert(
        fx.p0,
        PeriodSolveData {
            recompute: false,
            use_current_values: true,
        },
    );
    config.periods.insert(
        fx.p1,
        PeriodSolveData {
            recompute: true,
            use_current_values: false,
        },
    );
    config.objectify_cross_fixed_period = Some(1000.0);

    let (model, eval_ir, eval_legacy, fixed) =
        build_configured_model_and_evaluator(&config, &fx.params, &fx.solved);

    // Keep p0 intact (w0 -> {0}, w1 -> {1}) and swap p1 (w2 -> {1}, w3 -> {0}):
    // pure p0 [0,1] and pure p1 [2,3] are both satisfied, ONLY cross-period [1,2] is violated.
    let mut candidate = fx.solved.clone();
    candidate.set_interrogation(fx.slot0, fx.w2, BTreeSet::from([1]));
    candidate.set_interrogation(fx.slot0, fx.w3, BTreeSet::from([0]));

    let blame = assert_eval_matches_ilp(
        "fixed_p0_objectify_cross_some",
        &model,
        &eval_ir,
        &eval_legacy,
        &fx.params,
        &candidate,
        &fixed,
    );

    assert!(
        !blame.iter().any(is_cross_period_inner_desc),
        "objectified cross-period constraints must NOT appear in hard blame, got {blame:#?}"
    );
    assert!(
        blame.is_empty(),
        "only cross-period constraints were broken and they are objectified; got {blame:#?}"
    );
}

#[test]
fn oracle_4_fixed_period_0_use_current_hard_cross_period() {
    let fx = make_two_period_fixture();
    let mut config = SolveConfig::default().sanitize(&fx.params);
    config.periods.insert(
        fx.p0,
        PeriodSolveData {
            recompute: false,
            use_current_values: true,
        },
    );
    config.periods.insert(
        fx.p1,
        PeriodSolveData {
            recompute: true,
            use_current_values: false,
        },
    );
    config.objectify_cross_fixed_period = None;

    let (model, eval_ir, eval_legacy, fixed) =
        build_configured_model_and_evaluator(&config, &fx.params, &fx.solved);

    // Same candidate: p0 intact, p1 swapped -> cross-period [1,2] violated.
    let mut candidate = fx.solved.clone();
    candidate.set_interrogation(fx.slot0, fx.w2, BTreeSet::from([1]));
    candidate.set_interrogation(fx.slot0, fx.w3, BTreeSet::from([0]));

    let blame = assert_eval_matches_ilp(
        "fixed_p0_objectify_cross_none",
        &model,
        &eval_ir,
        &eval_legacy,
        &fx.params,
        &candidate,
        &fixed,
    );

    assert!(
        blame.iter().any(is_cross_period_inner_desc),
        "hard cross-period constraints must appear in blame when objectify_cross_fixed_period is None; got {blame:#?}"
    );
}

#[test]
fn oracle_5_recomputed_group_list_broken_placements() {
    // 3 concerned students (s0, s1, s2) + 1 unconcerned (s_extra), 3 groups of max 1 student:
    // placing s0->0, s1->0, s2 unplaced, s_extra->2 triggers StudentHasGroup,
    // StudentsPerGroupMax, and StudentNotConcernedByGroupList all at once.
    let mut app = AppState::new(Data::new());
    let p0 = add_period(&mut app, None);
    let w0 = add_week(&mut app, p0, None, true);

    let s0 = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s0"
    );
    let s1 = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s1"
    );
    let s2 = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s2"
    );
    let s_extra = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s_extra"
    );

    let subj = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            None,
            make_subject(
                "Phys",
                1..=3,
                1..=1,
                SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(1),
                },
                BTreeSet::new(),
                None,
            ),
        )),
        NewId::SubjectId,
        "subj"
    );
    let t0 = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: BTreeSet::from([subj]),
        })),
        NewId::TeacherId,
        "t0"
    );
    let slot0 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj, t0, chrono::Weekday::Tue, 14, None),
        )),
        NewId::SlotId,
        "slot0"
    );
    let gl = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("GL3", 1, 1, 3))),
        NewId::GroupListId,
        "gl"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(p0, subj, Some(gl))),
        "assign gl"
    );
    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(p0, subj, BTreeSet::from([s0, s1, s2]))),
        "enroll"
    );

    let params = app.get_data().get_inner_data().params.clone();

    let mut base = Colloscope::default();
    base.set_group_list(gl, BTreeMap::from([(s0, 0), (s1, 1), (s2, 2)]));
    base.set_interrogation(slot0, w0, BTreeSet::from([0]));

    let mut broken = base.clone();
    broken.set_group_list(gl, BTreeMap::from([(s0, 0), (s1, 0), (s_extra, 2)]));

    for previous_values_as_objective in [false, true] {
        let mut config = SolveConfig::default().sanitize(&params);
        config.group_lists.insert(
            gl,
            GroupListSolveData {
                recompute: Some(GroupListRecompute {
                    previous_values_as_objective,
                }),
            },
        );

        let (model, eval_ir, eval_legacy, fixed) =
            build_configured_model_and_evaluator(&config, &params, &base);
        assert!(
            fixed.is_empty(),
            "recomputed group list must not be in fixed_group_lists"
        );

        let label = format!("recomputed_gl_prev_obj_{previous_values_as_objective}");
        let blame = assert_eval_matches_ilp(
            &label,
            &model,
            &eval_ir,
            &eval_legacy,
            &params,
            &broken,
            &fixed,
        );

        // Soft anchors must never become hard Fixed pins.
        assert!(
            !blame
                .iter()
                .any(|d| matches!(d, ConfiguredConstraintDesc::Fixed { .. })),
            "[{label}] recomputed group list must not emit Fixed pin violations; got {blame:#?}"
        );

        assert!(
            blame.iter().any(|d| matches!(
                d,
                ConfiguredConstraintDesc::Inner(ConstraintDesc::Level1(
                    StructuralConstraint::StudentHasGroup {
                        student,
                        group_list,
                    }
                )) if *student == s2 && *group_list == gl
            )),
            "[{label}] expected StudentHasGroup for s2, got {blame:#?}"
        );
        assert!(
            blame.iter().any(|d| matches!(
                d,
                ConfiguredConstraintDesc::Inner(ConstraintDesc::Level2(
                    QualityConstraint::StudentsPerGroupMax {
                        group_list,
                        group,
                        ..
                    }
                )) if *group_list == gl && group.index() == 0
            )),
            "[{label}] expected StudentsPerGroupMax for group 0, got {blame:#?}"
        );
        assert!(
            blame.iter().any(|d| matches!(
                d,
                ConfiguredConstraintDesc::Inner(ConstraintDesc::Level4(
                    PreferenceConstraint::StudentNotConcernedByGroupList {
                        student,
                        group_list,
                    }
                )) if *student == s_extra && *group_list == gl
            )),
            "[{label}] expected StudentNotConcernedByGroupList for s_extra, got {blame:#?}"
        );
    }
}

#[test]
fn oracle_6_hogwarts_as_is_partial_and_fixed_period_with_scratch_reuse() {
    let hogwarts_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/hogwarts.collomatique");
    let content = std::fs::read_to_string(&hogwarts_path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", hogwarts_path.display()));
    let (inner, _caveats) =
        deserialize_data(&content).expect("failed to deserialize hogwarts.collomatique");
    let params = &inner.params;
    let as_is = &inner.colloscope;

    // 6a & 6b: SolveConfig::default() on as-is and partial colloscope with shared scratch.
    let default_cfg = SolveConfig::default().sanitize(params);
    let (model_default, eval_ir_default, eval_legacy_default, fixed_default) =
        build_configured_model_and_evaluator(&default_cfg, params, as_is);
    let fixed_default_ids: BTreeSet<GroupListId> = fixed_default.keys().copied().collect();

    let mut scratch_ir = eval_ir_default.new_scratch();
    let mut scratch_legacy = eval_legacy_default.new_scratch();

    let eval_ir_as_is: HashSet<_> = eval_ir_default
        .check_with_scratch(as_is, &mut scratch_ir)
        .iter()
        .cloned()
        .collect();
    let eval_legacy_as_is: HashSet<_> = eval_legacy_default
        .check_with_scratch(as_is, &mut scratch_legacy)
        .iter()
        .cloned()
        .collect();
    let ilp_as_is = ilp_configured_blame(&model_default, params, as_is, &fixed_default_ids);
    assert_eq!(
        eval_ir_as_is, ilp_as_is,
        "hogwarts default as-is from_ir mismatch"
    );
    assert_eq!(
        eval_legacy_as_is, ilp_as_is,
        "hogwarts default as-is legacy mismatch"
    );

    // Build a partial colloscope by populating valid `(slot, week)` cells in both period 0
    // and later periods (hogwarts.collomatique ships with an empty interrogation table).
    let periods: Vec<PeriodId> = params.periods.period_ids().collect();
    assert!(
        !periods.is_empty(),
        "hogwarts example is expected to have at least 1 period"
    );
    let p0 = periods[0];
    let p0_weeks: BTreeSet<WeekId> = params
        .weeks
        .weeks_for_period(p0)
        .into_iter()
        .flatten()
        .map(|(w, _)| *w)
        .collect();

    let mut partial = as_is.clone();
    let mut first_p0_cell: Option<(SlotId, WeekId)> = None;
    let mut populated_p0 = 0usize;
    let mut populated_other = 0usize;
    for (period_id, week_id, _week_desc) in params.walk_weeks() {
        for (slot_id, _slot_desc) in params.slots.all_slots() {
            if !params.is_interrogation_possible(*slot_id, week_id) {
                continue;
            }
            let Some((subject_id, _)) = params.slots.find_slot_subject_and_position(*slot_id)
            else {
                continue;
            };
            let Some(&gl_id) = params
                .group_lists
                .subjects_associations
                .get(&(period_id, subject_id))
            else {
                continue;
            };
            let Some(gl) = params.group_lists.group_list_map.get(&gl_id) else {
                continue;
            };
            if gl.params().group_names.is_empty() {
                continue;
            }
            if p0_weeks.contains(&week_id) && populated_p0 < 5 {
                partial.set_interrogation(*slot_id, week_id, BTreeSet::from([0]));
                if first_p0_cell.is_none() {
                    first_p0_cell = Some((*slot_id, week_id));
                }
                populated_p0 += 1;
            } else if !p0_weeks.contains(&week_id) && populated_other < 5 {
                partial.set_interrogation(*slot_id, week_id, BTreeSet::from([0]));
                populated_other += 1;
            }
        }
    }
    assert!(
        populated_p0 > 0,
        "expected to populate valid interrogation cells in period 0 of hogwarts"
    );

    let eval_ir_partial: HashSet<_> = eval_ir_default
        .check_with_scratch(&partial, &mut scratch_ir)
        .iter()
        .cloned()
        .collect();
    let eval_legacy_partial: HashSet<_> = eval_legacy_default
        .check_with_scratch(&partial, &mut scratch_legacy)
        .iter()
        .cloned()
        .collect();
    let ilp_partial = ilp_configured_blame(&model_default, params, &partial, &fixed_default_ids);
    assert_eq!(
        eval_ir_partial, ilp_partial,
        "hogwarts default partial from_ir mismatch"
    );
    assert_eq!(
        eval_legacy_partial, ilp_partial,
        "hogwarts default partial legacy mismatch"
    );

    // Re-checking `as_is` with the same reused scratch must reproduce the exact first result.
    let eval_ir_as_is_again: HashSet<_> = eval_ir_default
        .check_with_scratch(as_is, &mut scratch_ir)
        .iter()
        .cloned()
        .collect();
    let eval_legacy_as_is_again: HashSet<_> = eval_legacy_default
        .check_with_scratch(as_is, &mut scratch_legacy)
        .iter()
        .cloned()
        .collect();
    assert_eq!(
        eval_ir_as_is_again, eval_ir_as_is,
        "from_ir scratch reuse must not leak state between checks"
    );
    assert_eq!(
        eval_legacy_as_is_again, eval_legacy_as_is,
        "legacy scratch reuse must not leak state between checks"
    );

    // 6c: First period fixed (recompute=false, use_current_values=false) built from `partial`,
    // scratch reused across `partial` and a mutated colloscope breaking a p0 pin.
    let mut fixed_p0_cfg = SolveConfig::default().sanitize(params);
    fixed_p0_cfg.periods.insert(
        p0,
        PeriodSolveData {
            recompute: false,
            use_current_values: false,
        },
    );
    let (model_p0, eval_ir_p0, eval_legacy_p0, fixed_p0) =
        build_configured_model_and_evaluator(&fixed_p0_cfg, params, &partial);
    let fixed_p0_ids: BTreeSet<GroupListId> = fixed_p0.keys().copied().collect();

    let mut scratch_ir_p0 = eval_ir_p0.new_scratch();
    let mut scratch_legacy_p0 = eval_legacy_p0.new_scratch();

    let eval_ir_p0_base: HashSet<_> = eval_ir_p0
        .check_with_scratch(&partial, &mut scratch_ir_p0)
        .iter()
        .cloned()
        .collect();
    let eval_legacy_p0_base: HashSet<_> = eval_legacy_p0
        .check_with_scratch(&partial, &mut scratch_legacy_p0)
        .iter()
        .cloned()
        .collect();
    let ilp_p0_base = ilp_configured_blame(&model_p0, params, &partial, &fixed_p0_ids);
    assert_eq!(
        eval_ir_p0_base, ilp_p0_base,
        "hogwarts fixed-p0 base from_ir mismatch"
    );
    assert_eq!(
        eval_legacy_p0_base, ilp_p0_base,
        "hogwarts fixed-p0 base legacy mismatch"
    );

    let mut mutated_p0 = partial.clone();
    let (first_p0_slot, first_p0_week) =
        first_p0_cell.expect("hogwarts should have at least one populated cell in period 0");
    mutated_p0.set_interrogation(first_p0_slot, first_p0_week, BTreeSet::new());

    let eval_ir_p0_mutated: HashSet<_> = eval_ir_p0
        .check_with_scratch(&mutated_p0, &mut scratch_ir_p0)
        .iter()
        .cloned()
        .collect();
    let eval_legacy_p0_mutated: HashSet<_> = eval_legacy_p0
        .check_with_scratch(&mutated_p0, &mut scratch_legacy_p0)
        .iter()
        .cloned()
        .collect();
    let ilp_p0_mutated = ilp_configured_blame(&model_p0, params, &mutated_p0, &fixed_p0_ids);
    assert_eq!(
        eval_ir_p0_mutated, ilp_p0_mutated,
        "hogwarts fixed-p0 mutated from_ir mismatch"
    );
    assert_eq!(
        eval_legacy_p0_mutated, ilp_p0_mutated,
        "hogwarts fixed-p0 mutated legacy mismatch"
    );
    assert!(
        eval_ir_p0_mutated
            .iter()
            .any(|d| matches!(d, ConfiguredConstraintDesc::Fixed { .. })),
        "mutating a p0 cell should trigger Fixed pin violation(s)"
    );

    // Re-check base on the same scratch to confirm zero stale state.
    let eval_ir_p0_base_again: HashSet<_> = eval_ir_p0
        .check_with_scratch(&partial, &mut scratch_ir_p0)
        .iter()
        .cloned()
        .collect();
    let eval_legacy_p0_base_again: HashSet<_> = eval_legacy_p0
        .check_with_scratch(&partial, &mut scratch_legacy_p0)
        .iter()
        .cloned()
        .collect();
    assert_eq!(eval_ir_p0_base_again, eval_ir_p0_base);
    assert_eq!(eval_legacy_p0_base_again, eval_legacy_p0_base);
}

// ===========================================================================
// Exhaustive unit tests for `validate_compatible`
// ===========================================================================

struct ValidateFixture {
    params: Parameters,
    evaluator: ColloscopeEvaluator,
    w_active: WeekId,
    w_no_interrog: WeekId,
    w_p1: WeekId,
    w_subj_pat_off: WeekId,
    w_slot_pat_off: WeekId,
    s_concerned: StudentId,
    s_unconcerned: StudentId,
    gl_normal: GroupListId,
    gl_zero: GroupListId,
    slot_normal: SlotId,
    slot_excluded_p1: SlotId,
    slot_subj_pat: SlotId,
    slot_slot_pat: SlotId,
    slot_no_gl: SlotId,
    slot_zero_gl: SlotId,
    valid: Colloscope,
}

fn make_validate_fixture() -> ValidateFixture {
    let mut app = AppState::new(Data::new());

    let p0 = add_period(&mut app, None);
    let p1 = add_period(&mut app, Some(p0));

    let w_active = add_week(&mut app, p0, None, true);
    let w_no_interrog = add_week(&mut app, p0, Some(w_active), false);
    let w_subj_pat_off = add_week(&mut app, p0, Some(w_no_interrog), true);
    let w_slot_pat_off = add_week(&mut app, p0, Some(w_subj_pat_off), true);
    let w_p1 = add_week(&mut app, p1, None, true);

    let wp_subj = apply_new!(
        app,
        Op::WeekPattern(WeekPatternOp::Add(WeekPattern {
            name: "subj_pat".into(),
            excluded_weeks: BTreeSet::from([w_subj_pat_off]),
        })),
        NewId::WeekPatternId,
        "wp_subj"
    );
    let wp_slot = apply_new!(
        app,
        Op::WeekPattern(WeekPatternOp::Add(WeekPattern {
            name: "slot_pat".into(),
            excluded_weeks: BTreeSet::from([w_slot_pat_off]),
        })),
        NewId::WeekPatternId,
        "wp_slot"
    );

    let s_concerned = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s_concerned"
    );
    let s_unconcerned = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s_unconcerned"
    );

    let periodicity = SubjectPeriodicity::ExactlyPeriodic {
        periodicity_in_weeks: nz(1),
    };

    let subj_normal = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            None,
            make_subject(
                "Normal",
                1..=2,
                1..=1,
                periodicity.clone(),
                BTreeSet::new(),
                None
            ),
        )),
        NewId::SubjectId,
        "subj_normal"
    );
    let subj_excluded_p1 = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(subj_normal),
            make_subject(
                "ExclP1",
                1..=2,
                1..=1,
                periodicity.clone(),
                BTreeSet::from([p1]),
                None,
            ),
        )),
        NewId::SubjectId,
        "subj_excluded_p1"
    );
    let subj_with_pat = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(subj_excluded_p1),
            make_subject(
                "SubjPat",
                1..=2,
                1..=1,
                periodicity.clone(),
                BTreeSet::new(),
                Some(wp_subj),
            ),
        )),
        NewId::SubjectId,
        "subj_with_pat"
    );
    let subj_no_gl = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(subj_with_pat),
            make_subject(
                "NoGL",
                1..=2,
                1..=1,
                periodicity.clone(),
                BTreeSet::new(),
                None
            ),
        )),
        NewId::SubjectId,
        "subj_no_gl"
    );
    let subj_zero_gl = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(subj_no_gl),
            make_subject("ZeroGL", 1..=2, 1..=1, periodicity, BTreeSet::new(), None),
        )),
        NewId::SubjectId,
        "subj_zero_gl"
    );

    let all_subjs = BTreeSet::from([
        subj_normal,
        subj_excluded_p1,
        subj_with_pat,
        subj_no_gl,
        subj_zero_gl,
    ]);
    let t0 = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: all_subjs,
        })),
        NewId::TeacherId,
        "t0"
    );

    let slot_normal = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj_normal, t0, chrono::Weekday::Mon, 8, None),
        )),
        NewId::SlotId,
        "slot_normal"
    );
    let slot_excluded_p1 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj_excluded_p1, t0, chrono::Weekday::Mon, 9, None),
        )),
        NewId::SlotId,
        "slot_excluded_p1"
    );
    let slot_subj_pat = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj_with_pat, t0, chrono::Weekday::Mon, 10, None),
        )),
        NewId::SlotId,
        "slot_subj_pat"
    );
    let slot_slot_pat = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            Some(slot_normal),
            make_slot(subj_normal, t0, chrono::Weekday::Mon, 11, Some(wp_slot)),
        )),
        NewId::SlotId,
        "slot_slot_pat"
    );
    let slot_no_gl = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj_no_gl, t0, chrono::Weekday::Mon, 12, None),
        )),
        NewId::SlotId,
        "slot_no_gl"
    );
    let slot_zero_gl = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj_zero_gl, t0, chrono::Weekday::Mon, 13, None),
        )),
        NewId::SlotId,
        "slot_zero_gl"
    );

    let gl_normal = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("Normal", 1, 2, 2))),
        NewId::GroupListId,
        "gl_normal"
    );
    let gl_zero = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("Zero", 1, 2, 0))),
        NewId::GroupListId,
        "gl_zero"
    );

    for p in [p0, p1] {
        apply_ok!(
            app,
            Op::GroupList(GroupListOp::AssignToSubject(
                p,
                subj_normal,
                Some(gl_normal)
            )),
            "assign normal"
        );
        apply_ok!(
            app,
            Op::GroupList(GroupListOp::AssignToSubject(
                p,
                subj_with_pat,
                Some(gl_normal)
            )),
            "assign subj_pat"
        );
        apply_ok!(
            app,
            Op::GroupList(GroupListOp::AssignToSubject(p, subj_zero_gl, Some(gl_zero))),
            "assign zero_gl"
        );
    }
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(
            p0,
            subj_excluded_p1,
            Some(gl_normal)
        )),
        "assign excl p0"
    );
    // Deliberately do NOT assign a group list to `subj_no_gl`.

    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(
            p0,
            subj_normal,
            BTreeSet::from([s_concerned])
        )),
        "enroll s_concerned"
    );

    let params = app.get_data().get_inner_data().params.clone();
    let evaluator = ColloscopeEvaluator::new(&params);

    let mut valid = Colloscope::default();
    valid.set_group_list(gl_normal, BTreeMap::from([(s_concerned, 0)]));
    valid.set_interrogation(slot_normal, w_active, BTreeSet::from([0]));

    ValidateFixture {
        params,
        evaluator,
        w_active,
        w_no_interrog,
        w_p1,
        w_subj_pat_off,
        w_slot_pat_off,
        s_concerned,
        s_unconcerned,
        gl_normal,
        gl_zero,
        slot_normal,
        slot_excluded_p1,
        slot_subj_pat,
        slot_slot_pat,
        slot_no_gl,
        slot_zero_gl,
        valid,
    }
}

#[test]
fn validate_compatible_accepts_valid_empty_and_unconcerned_on_free_list() {
    let fx = make_validate_fixture();
    let empty_fixed = BTreeMap::new();

    // Valid colloscope.
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &fx.valid, &empty_fixed),
        Ok(())
    );

    // Empty colloscope.
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &Colloscope::default(), &empty_fixed),
        Ok(())
    );

    // Existing student NOT concerned by free group list is accepted.
    let mut with_unconcerned = fx.valid.clone();
    with_unconcerned.set_group_list(
        fx.gl_normal,
        BTreeMap::from([(fx.s_concerned, 0), (fx.s_unconcerned, 1)]),
    );
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &with_unconcerned, &empty_fixed),
        Ok(())
    );

    // Exact match with fixed_group_lists (including empty fixed list for gl_zero).
    let exact_fixed = BTreeMap::from([
        (fx.gl_normal, BTreeMap::from([(fx.s_concerned, 0)])),
        (fx.gl_zero, BTreeMap::new()),
    ]);
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &fx.valid, &exact_fixed),
        Ok(())
    );
}

#[test]
fn validate_compatible_rejects_bad_group_list_placements() {
    let fx = make_validate_fixture();
    let empty_fixed = BTreeMap::new();

    // Unknown group list ID.
    let unknown_gl = unsafe { GroupListId::new(999_999) };
    let mut c = fx.valid.clone();
    c.set_group_list(unknown_gl, BTreeMap::from([(fx.s_concerned, 0)]));
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &c, &empty_fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );

    // Unknown student ID.
    let unknown_student = unsafe { StudentId::new(999_999) };
    let mut c = fx.valid.clone();
    c.set_group_list(fx.gl_normal, BTreeMap::from([(unknown_student, 0)]));
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &c, &empty_fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );

    // Out-of-bounds group index on normal list (group_count == 2 -> group 2 is out of bounds).
    let mut c = fx.valid.clone();
    c.set_group_list(fx.gl_normal, BTreeMap::from([(fx.s_concerned, 2)]));
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &c, &empty_fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );

    // Out-of-bounds group index on 0-group list (group 0 is already out of bounds).
    let mut c = fx.valid.clone();
    c.set_group_list(fx.gl_zero, BTreeMap::from([(fx.s_concerned, 0)]));
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &c, &empty_fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );
}

#[test]
fn validate_compatible_rejects_fixed_group_list_disagreements() {
    let fx = make_validate_fixture();
    let fixed = BTreeMap::from([(fx.gl_normal, BTreeMap::from([(fx.s_concerned, 0)]))]);

    // Student moved to a different group.
    let mut moved = fx.valid.clone();
    moved.set_group_list(fx.gl_normal, BTreeMap::from([(fx.s_concerned, 1)]));
    assert_eq!(
        fx.evaluator.validate_compatible(&fx.params, &moved, &fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );

    // Student removed from fixed group list.
    let mut removed = fx.valid.clone();
    removed.set_group_list(fx.gl_normal, BTreeMap::new());
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &removed, &fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );

    // Extra student added to fixed group list.
    let mut added = fx.valid.clone();
    added.set_group_list(
        fx.gl_normal,
        BTreeMap::from([(fx.s_concerned, 0), (fx.s_unconcerned, 1)]),
    );
    assert_eq!(
        fx.evaluator.validate_compatible(&fx.params, &added, &fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );
}

#[test]
fn validate_compatible_rejects_invalid_interrogation_rows() {
    let fx = make_validate_fixture();
    let empty_fixed = BTreeMap::new();

    // Unknown slot ID.
    let unknown_slot = unsafe { SlotId::new(999_999) };
    let mut c = fx.valid.clone();
    c.set_interrogation(unknown_slot, fx.w_active, BTreeSet::from([0]));
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &c, &empty_fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );

    // Unknown week ID.
    let unknown_week = unsafe { WeekId::new(999_999) };
    let mut c = fx.valid.clone();
    c.set_interrogation(fx.slot_normal, unknown_week, BTreeSet::from([0]));
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &c, &empty_fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );

    // Week without interrogations.
    let mut c = fx.valid.clone();
    c.set_interrogation(fx.slot_normal, fx.w_no_interrog, BTreeSet::from([0]));
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &c, &empty_fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );

    // Subject excluded period (p1).
    let mut c = fx.valid.clone();
    c.set_interrogation(fx.slot_excluded_p1, fx.w_p1, BTreeSet::from([0]));
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &c, &empty_fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );

    // Subject week_pattern disables week.
    let mut c = fx.valid.clone();
    c.set_interrogation(fx.slot_subj_pat, fx.w_subj_pat_off, BTreeSet::from([0]));
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &c, &empty_fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );

    // Slot week_pattern disables week.
    let mut c = fx.valid.clone();
    c.set_interrogation(fx.slot_slot_pat, fx.w_slot_pat_off, BTreeSet::from([0]));
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &c, &empty_fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );

    // Subject without associated group list.
    let mut c = fx.valid.clone();
    c.set_interrogation(fx.slot_no_gl, fx.w_active, BTreeSet::from([0]));
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &c, &empty_fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );

    // Subject associated with a 0-group list.
    let mut c = fx.valid.clone();
    c.set_interrogation(fx.slot_zero_gl, fx.w_active, BTreeSet::from([0]));
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &c, &empty_fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );

    // Out-of-bounds group index in interrogation cell (group_count == 2 -> group 2 invalid).
    let mut c = fx.valid.clone();
    c.set_interrogation(fx.slot_normal, fx.w_active, BTreeSet::from([2]));
    assert_eq!(
        fx.evaluator
            .validate_compatible(&fx.params, &c, &empty_fixed),
        Err(ConvertError::ColloscopeNotCompatibleWithParams)
    );
}

#[test]
fn configured_evaluator_validate_compatible_delegates() {
    let fx = make_two_period_fixture();
    let config = SolveConfig::default().sanitize(&fx.params);
    let (_model, eval_ir, eval_legacy, fixed) =
        build_configured_model_and_evaluator(&config, &fx.params, &fx.solved);

    for evaluator in [&eval_ir, &eval_legacy] {
        assert_eq!(
            evaluator.validate_compatible(&fx.params, &fx.solved, &fixed),
            Ok(())
        );

        // Mismatch on fixed group list is rejected.
        let mut bad_gl = fx.solved.clone();
        bad_gl.set_group_list(fx.gl, BTreeMap::from([(fx.s0, 1), (fx.s1, 0)]));
        assert_eq!(
            evaluator.validate_compatible(&fx.params, &bad_gl, &fixed),
            Err(ConvertError::ColloscopeNotCompatibleWithParams)
        );

        // Out-of-bounds group in interrogation cell is rejected.
        let mut bad_cell = fx.solved.clone();
        bad_cell.set_interrogation(fx.slot0, fx.w0, BTreeSet::from([99]));
        assert_eq!(
            evaluator.validate_compatible(&fx.params, &bad_cell, &fixed),
            Err(ConvertError::ColloscopeNotCompatibleWithParams)
        );
    }
}
