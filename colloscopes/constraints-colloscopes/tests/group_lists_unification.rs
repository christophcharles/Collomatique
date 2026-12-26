//! Tests for unified group lists (Step 2 of `docs/plans/unify_group_lists.md`):
//! 1. Parameterized fixed vs free group-list ILP model: no `StudentInGroup` or
//!    `StudentAtInterrogation` BoolDot helper variables for fixed lists, concerned-student
//!    set $S(L)$ for free lists, and `StudentAtInterrogation` reduction.
//! 2. `StudentNotConcernedByGroupList` (Level 4, `!recommends_recompute()`) and
//!    non-pollution of `StudentsPerGroup*` and `GroupFilledByAscendingOrder`,
//!    including unassociated group lists.
//! 3. Exact equivalence between programmatic `check_group_lists` and the free-mode
//!    ILP checker on every group-list violation kind and edge case (including a
//!    zero-group list).
//! 4. Minimal blame deduplication: intra-group implications and end-to-end
//!    equivalence between `ColloscopeEvaluator`, fixed+checker, and free-mode
//!    ILP blame on a complete document.
//! 5. `SolveConfig::sanitize` and `convert::build_colloscope`.

mod common;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::num::NonZeroU32;
use std::ops::RangeInclusive;

use collomatique_constraints_colloscopes::convert::{build_colloscope, build_complete_config};
use collomatique_constraints_colloscopes::ids::{GlobalWeek, GroupNum};
use collomatique_constraints_colloscopes::{
    ColloscopeEvaluator, ColloscopeModel, ConfiguredExtra, ConstraintDesc, ConstraintSource,
    ExtraVarName, GroupListRecompute, GroupListSolveData, GroupListViolation, InternalVar,
    MinimalBlame, PreferenceConstraint, ProgressiveConstraint, QualityConstraint, SeverityLevel,
    SolveConfig, StructuralConstraint, Var, check_group_list, check_group_lists,
    fixed_all_group_lists, fixed_group_lists_subset,
};
use collomatique_ilp::ConfigData;
use collomatique_ilp::solvers::collo_cbc::ColloCbcSolver;
use collomatique_ilp::solvers::{CallbackSolverModel, ProgressIncumbentInfo, Solver};
use collomatique_state::{AppState, traits::Manager};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
use collomatique_state_colloscopes::ids::{
    GroupListId, Id, PeriodId, SlotId, StudentId, SubjectId, WeekId,
};
use collomatique_state_colloscopes::slots::Slot;
use collomatique_state_colloscopes::students::Student;
use collomatique_state_colloscopes::teachers::Teacher;
use collomatique_state_colloscopes::weeks::WeekDesc;
use collomatique_state_colloscopes::{
    AssignmentOp, Data, GroupListOp, InnerData, NewId, NonEmptyRangeInclusive, Op, PeriodOp,
    SlotOp, StudentOp, Subject, SubjectInterrogationParameters, SubjectOp, SubjectParameters,
    SubjectPeriodicity, TeacherOp, WeekOp,
};

fn nz(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).unwrap()
}

fn ner(range: RangeInclusive<NonZeroU32>) -> NonEmptyRangeInclusive<NonZeroU32> {
    NonEmptyRangeInclusive::try_from(range).unwrap()
}

fn new_app() -> AppState<Data, String> {
    AppState::new(Data::new())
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

fn make_subject(name: &str, min_students: u32, max_students: u32) -> Subject {
    Subject {
        parameters: SubjectParameters {
            name: name.into(),
            interrogation_parameters: Some(SubjectInterrogationParameters {
                students_per_group: ner(nz(min_students)..=nz(max_students)),
                groups_per_interrogation: ner(nz(1)..=nz(1)),
                duration: collomatique_time::NonZeroMinutes::new(60).unwrap(),
                take_duration_into_account: true,
                periodicity: SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(1),
                },
            }),
        },
        excluded_periods: BTreeSet::new(),
        week_pattern: None,
    }
}

fn make_slot(
    subject_id: SubjectId,
    teacher_id: collomatique_state_colloscopes::ids::TeacherId,
    weekday: chrono::Weekday,
    hour: u32,
) -> Slot {
    Slot {
        subject_id,
        teacher_id,
        start_time: collomatique_time::SlotStart {
            weekday: collomatique_time::Weekday(weekday),
            start_time: collomatique_time::WholeMinuteTime::new(
                chrono::NaiveTime::from_hms_opt(hour, 0, 0).unwrap(),
            )
            .unwrap(),
        },
        extra_info: String::new(),
        week_pattern: None,
        cost: 0,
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
        students_per_group: ner(nz(min_students)..=nz(max_students)),
        group_names: vec![None; group_count],
    })
}

/// Evaluate `colloscope` against `model` using `ColloCbcSolver` and return the
/// full set of violated user constraints (before minimal-blame dedup) and the
/// minimal blame set.
fn ilp_blame(
    model: &ColloscopeModel,
    params: &Parameters,
    colloscope: &Colloscope,
    fixed_ids: &BTreeSet<GroupListId>,
) -> (HashSet<ConstraintDesc>, HashSet<ConstraintDesc>) {
    let config_data = build_complete_config(params, colloscope, fixed_ids)
        .expect("colloscope should be compatible with parameters");
    let solver = ColloCbcSolver::new();
    let sol = model
        .checker_solution_from_data_with(&config_data, |pb| {
            solver
                .build_model(pb)
                .solve_with_callback(|progress| progress.incumbent_info().is_none())
                .config
        })
        .expect("checker solution reconstruction should succeed");

    let all_violated: HashSet<ConstraintDesc> = sol
        .blame()
        .filter_map(|(_, src)| match src {
            ConstraintSource::User(desc) => Some(desc.clone()),
            _ => None,
        })
        .collect();
    let minimal: HashSet<ConstraintDesc> =
        sol.minimal_blame().iter().map(|d| (*d).clone()).collect();
    (all_violated, minimal)
}

/// Fixture with 1 period, 1 interrogation week, 2 subjects (Maths and Physics),
/// 1 slot per subject, 4 students (s0, s1, s2, s3):
/// - Maths enrolls {s0, s1, s2}
/// - Physics enrolls {s0, s1}
/// - s3 is enrolled in neither subject (so s3 is NOT in S(gl_main))
/// - gl_main (groups of 2..=3, 3 groups) associated to (period, Maths) and (period, Physics)
/// - gl_unused (groups of 1..=2, 2 groups) not associated to any subject (S = empty)
struct BaseFixture {
    inner: InnerData,
    period: PeriodId,
    week: WeekId,
    maths: SubjectId,
    physics: SubjectId,
    maths_slot: SlotId,
    physics_slot: SlotId,
    students: [StudentId; 4],
    gl_main: GroupListId,
    gl_unused: GroupListId,
}

fn build_base_fixture(
    gl_min: u32,
    gl_max: u32,
    maths_min: u32,
    maths_max: u32,
    physics_min: u32,
    physics_max: u32,
    group_count: usize,
) -> BaseFixture {
    let mut app = new_app();
    let period = apply_new!(
        app,
        Op::Period(PeriodOp::AddFront),
        NewId::PeriodId,
        "period"
    );
    let week = apply_new!(
        app,
        Op::Week(WeekOp::AddFront(period, WeekDesc::new(true))),
        NewId::WeekId,
        "week"
    );
    let maths = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            None,
            make_subject("Maths", maths_min, maths_max),
        )),
        NewId::SubjectId,
        "maths"
    );
    let physics = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(maths),
            make_subject("Physique", physics_min, physics_max),
        )),
        NewId::SubjectId,
        "physics"
    );
    let teacher = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: BTreeSet::from([maths, physics]),
        })),
        NewId::TeacherId,
        "teacher"
    );
    let maths_slot = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(maths, teacher, chrono::Weekday::Mon, 8),
        )),
        NewId::SlotId,
        "maths slot"
    );
    let physics_slot = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(physics, teacher, chrono::Weekday::Tue, 8),
        )),
        NewId::SlotId,
        "physics slot"
    );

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
    let s3 = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s3"
    );

    let gl_main = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list(
            "Principale",
            gl_min,
            gl_max,
            group_count,
        ))),
        NewId::GroupListId,
        "gl_main"
    );
    let gl_unused = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("Inutilisée", 1, 2, 2))),
        NewId::GroupListId,
        "gl_unused"
    );

    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(
            period,
            maths,
            BTreeSet::from([s0, s1, s2]),
        )),
        "enroll maths"
    );
    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(
            period,
            physics,
            BTreeSet::from([s0, s1]),
        )),
        "enroll physics"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(period, maths, Some(gl_main))),
        "assign gl_main to maths"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(period, physics, Some(gl_main))),
        "assign gl_main to physics"
    );

    BaseFixture {
        inner: app.get_data().get_inner_data().clone(),
        period,
        week,
        maths,
        physics,
        maths_slot,
        physics_slot,
        students: [s0, s1, s2, s3],
        gl_main,
        gl_unused,
    }
}

// ============================================================================
// 1. Fixed vs Free ILP variables and StudentAtInterrogation behavior
// ============================================================================

#[test]
fn fixed_group_lists_have_no_student_in_group_or_bool_dot_helpers() {
    let mut fx = build_base_fixture(2, 3, 2, 3, 2, 3, 3);
    let [s0, s1, s2, s3] = fx.students;
    // Place s0, s1 in group 0, leave s2 unplaced, place non-concerned s3 in group 1.
    fx.inner
        .colloscope
        .set_group_list(fx.gl_main, BTreeMap::from([(s0, 0), (s1, 0), (s3, 1)]));

    // (a) Direct `build_model` with all group lists fixed.
    let fixed = fixed_all_group_lists(&fx.inner.params, &fx.inner.colloscope);
    let fixed_model = common::build_legacy_model(&fx.inner.params, &fixed);

    for var in fixed_model.problem().get_variables().keys() {
        assert!(
            !matches!(var, InternalVar::Base(Var::StudentInGroup { .. })),
            "fixed model must contain no StudentInGroup variable, found {var:?}"
        );
        assert!(
            !matches!(
                var,
                InternalVar::Helper {
                    owner: ExtraVarName::StudentAtInterrogation { .. },
                    ..
                }
            ),
            "fixed model must contain no StudentAtInterrogation BoolDot helper variable, found {var:?}"
        );
    }

    // (b) `SolveConfig::build_model` with default config (all lists fixed by default).
    let configured = SolveConfig::default()
        .sanitize(&fx.inner.params)
        .build_model(&fx.inner, &mut |_| {})
        .expect("default SolveConfig build must succeed");

    for var in configured.problem().get_variables().keys() {
        assert!(
            !matches!(var, InternalVar::Base(Var::StudentInGroup { .. })),
            "default SolveConfig must fix all group lists with no StudentInGroup variable, found {var:?}"
        );
        assert!(
            !matches!(
                var,
                InternalVar::Helper {
                    owner: ConfiguredExtra::Inner(ExtraVarName::StudentAtInterrogation { .. }),
                    ..
                }
            ),
            "default SolveConfig must contain no StudentAtInterrogation BoolDot helper variable, found {var:?}"
        );
    }

    // (c) Direct `build_model` with all lists FREE: StudentInGroup exists ONLY for S(L).
    let free_model = common::build_legacy_model(&fx.inner.params, &BTreeMap::new());
    let mut sig_students_by_list: BTreeMap<GroupListId, BTreeSet<StudentId>> = BTreeMap::new();
    let mut has_at_interrog_extra = false;
    let mut has_at_interrog_helper = false;
    for var in free_model.problem().get_variables().keys() {
        match var {
            InternalVar::Base(Var::StudentInGroup {
                group_list,
                student,
                ..
            }) => {
                sig_students_by_list
                    .entry(*group_list)
                    .or_default()
                    .insert(*student);
            }
            InternalVar::Extra(ExtraVarName::StudentAtInterrogation { .. }) => {
                has_at_interrog_extra = true;
            }
            InternalVar::Helper {
                owner: ExtraVarName::StudentAtInterrogation { .. },
                ..
            } => {
                has_at_interrog_helper = true;
            }
            _ => {}
        }
    }

    assert_eq!(
        sig_students_by_list.get(&fx.gl_main),
        Some(&BTreeSet::from([s0, s1, s2])),
        "free gl_main must declare StudentInGroup exactly on S(gl_main) = {{s0, s1, s2}}"
    );
    assert!(
        !sig_students_by_list.contains_key(&fx.gl_unused),
        "unassociated gl_unused has S(L) = empty and must declare no StudentInGroup variables"
    );
    assert!(
        has_at_interrog_extra,
        "free gl_main must instantiate StudentAtInterrogation extras"
    );
    assert!(
        has_at_interrog_helper,
        "free gl_main must instantiate StudentAtInterrogation BoolDot helpers"
    );

    // (d) StudentAtInterrogation in fixed mode:
    // - s0 is in group 0 -> when group 0 is assigned on maths_slot, s0 satisfies maths periodicity.
    // - s2 is enrolled in maths but unplaced -> StudentAtInterrogation is infeasible -> s2 violates maths periodicity.
    // - s3 is NOT enrolled in maths -> no periodicity violation for s3 even though s3 is placed in group 1.
    fx.inner
        .colloscope
        .set_interrogation(fx.maths_slot, fx.week, BTreeSet::from([0]));
    fx.inner
        .colloscope
        .set_interrogation(fx.physics_slot, fx.week, BTreeSet::from([0]));

    let fixed_ids: BTreeSet<GroupListId> = fixed.keys().copied().collect();
    let (all_violated, _) = ilp_blame(
        &fixed_model,
        &fx.inner.params,
        &fx.inner.colloscope,
        &fixed_ids,
    );

    // s0 and s1 must NOT have any periodicity violation; s2 MUST have one; s3 must NOT.
    let violated_periodicity_students: BTreeSet<StudentId> = all_violated
        .iter()
        .filter_map(|d| match d {
            ConstraintDesc::Level3(ProgressiveConstraint::PeriodicityInterrogationCountExact {
                student,
                subject,
                ..
            }) if *subject == fx.maths => Some(*student),
            _ => None,
        })
        .collect();
    assert_eq!(
        violated_periodicity_students,
        BTreeSet::from([s2]),
        "in fixed mode, only unplaced concerned student s2 should miss their interrogation"
    );
}

// ============================================================================
// 2. StudentNotConcernedByGroupList & non-pollution of counts/ordering
// ============================================================================

#[test]
fn student_not_concerned_is_level4_no_recompute_and_does_not_pollute_counts_or_order() {
    let fx = build_base_fixture(2, 2, 2, 2, 2, 2, 3);
    let [s0, s1, s2, s3] = fx.students;
    // S(gl_main) = {s0, s1, s2}; s3 is NOT concerned.
    // Place s3 alone in group 0, and {s0, s1} in group 1, and s2 in group 2?
    // Wait: let's test BOTH count non-pollution and ascending order non-pollution cleanly!
    // Put {s0, s1} (2 concerned) + s3 (non-concerned) in group 1 -> concerned count is 2 (<= max 2!),
    // while total raw placements in group 1 is 3 (> max 2).
    // Leave group 0 with ONLY s3? No, s3 can only be in one group, so test two colloscopes!

    // Case A: Non-concerned student in same group as valid concerned students -> must NOT trigger Max!
    // Also place s2 in group 0, {s0, s1, s3} in group 1? Even cleaner:
    // Use group 0 = {s0, s1, s3}, leave s2 unplaced (or enroll only s0, s1):
    // Here s0, s1, s2 are in S(gl_main); put group 0 = {s0, s1, s3} and group 1 = {s2}:
    // - group 0 has 2 concerned students (in [2, 2]) + 1 non-concerned s3 => NO StudentsPerGroupMax!
    // - group 1 has 1 concerned student (< min 2) => StudentsPerGroupMin on group 1.
    // - s3 triggers StudentNotConcerned.
    let mut c_count = Colloscope::default();
    c_count.set_group_list(
        fx.gl_main,
        BTreeMap::from([(s0, 0), (s1, 0), (s3, 0), (s2, 1)]),
    );
    let violations = check_group_list(&fx.inner.params, &c_count, fx.gl_main);

    let not_concerned: Vec<_> = violations
        .iter()
        .filter(|v| matches!(v, GroupListViolation::StudentNotConcerned { .. }))
        .collect();
    assert_eq!(
        not_concerned,
        vec![&GroupListViolation::StudentNotConcerned {
            student: s3,
            group_list: fx.gl_main,
        }]
    );
    assert_eq!(not_concerned[0].severity_level(), SeverityLevel::Preference);
    assert!(!not_concerned[0].recommends_recompute());
    assert_eq!(not_concerned[0].group_list_id(), fx.gl_main);

    let readable = not_concerned[0].user_readable(&fx.inner.params);
    assert!(readable.contains("Principale"));
    assert!(!readable.contains('—') && !readable.contains('―'));
    assert_eq!(
        ConstraintDesc::from(not_concerned[0].clone()),
        ConstraintDesc::Level4(PreferenceConstraint::StudentNotConcernedByGroupList {
            student: s3,
            group_list: fx.gl_main,
        })
    );

    // Must NOT have StudentsPerGroupMax or StudentsPerGroupForSubjectMax on group 0!
    assert!(
        !violations.iter().any(|v| matches!(
            v,
            GroupListViolation::StudentsPerGroupMax { .. }
                | GroupListViolation::StudentsPerGroupForSubjectMax { .. }
        )),
        "non-concerned student s3 must not inflate StudentsPerGroupMax counts: {violations:?}"
    );

    // Case B: Group 0 has ONLY non-concerned student s3; group 1 has concerned students {s0, s1};
    // group 2 has nothing.
    // Because group 0 has 0 concerned students while group 1 has 2 concerned students:
    // - GroupFilledByAscendingOrder MUST fire for group 0 (non-concerned s3 does NOT fill group 0)
    // - StudentsPerGroupMin MUST NOT fire for group 0 (0 concerned students = empty group)
    let mut c_order = Colloscope::default();
    c_order.set_group_list(fx.gl_main, BTreeMap::from([(s3, 0), (s0, 1), (s1, 1)]));
    let violations_b = check_group_list(&fx.inner.params, &c_order, fx.gl_main);
    let g0 = GroupNum::new(&fx.inner.params, fx.gl_main, 0).unwrap();
    assert!(
        violations_b.contains(&GroupListViolation::GroupFilledByAscendingOrder {
            group_list: fx.gl_main,
            group: g0,
        }),
        "group 0 holding only a non-concerned student must count as empty for ascending order: {violations_b:?}"
    );
    assert!(
        !violations_b.iter().any(|v| matches!(
            v,
            GroupListViolation::StudentsPerGroupMin { group, .. } if *group == g0
        )),
        "group 0 holding only a non-concerned student must not trigger StudentsPerGroupMin: {violations_b:?}"
    );

    // Case C: Unassociated group list (S(gl_unused) = empty) with placed students:
    // ONLY StudentNotConcerned (Level 4, !recommends_recompute), zero Level 1/2/3 errors.
    let mut c_unused = Colloscope::default();
    c_unused.set_group_list(fx.gl_unused, BTreeMap::from([(s0, 1)]));
    let violations_unused = check_group_list(&fx.inner.params, &c_unused, fx.gl_unused);
    assert_eq!(
        violations_unused,
        vec![GroupListViolation::StudentNotConcerned {
            student: s0,
            group_list: fx.gl_unused,
        }]
    );
    assert!(violations_unused.iter().all(|v| !v.recommends_recompute()));
}

// ============================================================================
// 3. Exact equivalence: programmatic check_group_lists vs Free ILP checker
// ============================================================================

/// Filter ILP violations down to the pure group-list filling constraints.
fn group_list_constraints_only(descs: &HashSet<ConstraintDesc>) -> HashSet<ConstraintDesc> {
    descs
        .iter()
        .filter(|d| {
            matches!(
                d,
                ConstraintDesc::Level1(StructuralConstraint::StudentHasGroup { .. })
                    | ConstraintDesc::Level2(
                        QualityConstraint::StudentsPerGroupMax { .. }
                            | QualityConstraint::StudentsPerGroupForSubjectMax { .. }
                    )
                    | ConstraintDesc::Level3(
                        ProgressiveConstraint::StudentsPerGroupMin { .. }
                            | ProgressiveConstraint::StudentsPerGroupForSubjectMin { .. }
                    )
                    | ConstraintDesc::Level4(
                        PreferenceConstraint::GroupFilledByAscendingOrder { .. }
                    )
            )
        })
        .cloned()
        .collect()
}

#[test]
fn programmatic_checker_matches_free_ilp_across_all_violation_kinds_and_edge_cases() {
    // Group list range 2..=3, Maths range 2..=2, Physics range 2..=2, 3 groups.
    // Maths enrolls {s0, s1, s2}, Physics enrolls {s0, s1}.
    let fx = build_base_fixture(2, 3, 2, 2, 2, 2, 3);
    let [s0, s1, s2, _s3] = fx.students;
    let free_model = common::build_legacy_model(&fx.inner.params, &BTreeMap::new());
    let empty_fixed = BTreeSet::new();

    // Helper: assert exact set equality between programmatic checker (excluding
    // StudentNotConcerned, which ILP never emits) and Free ILP blame.
    let assert_exact_match = |label: &str, placements: BTreeMap<StudentId, u32>| {
        let mut colloscope = Colloscope::default();
        colloscope.set_group_list(fx.gl_main, placements);

        let prog_all: HashSet<ConstraintDesc> = check_group_lists(&fx.inner.params, &colloscope)
            .into_iter()
            .filter(|v| !matches!(v, GroupListViolation::StudentNotConcerned { .. }))
            .map(ConstraintDesc::from)
            .collect();

        let (ilp_all, _) = ilp_blame(&free_model, &fx.inner.params, &colloscope, &empty_fixed);
        let ilp_gl = group_list_constraints_only(&ilp_all);

        assert_eq!(
            prog_all, ilp_gl,
            "mismatch between programmatic checker and free ILP on scenario '{label}'"
        );
        prog_all
    };

    // Scenario 1: Empty placements -> StudentHasGroup for all 3 concerned students.
    let v1 = assert_exact_match("all unplaced", BTreeMap::new());
    assert_eq!(v1.len(), 3);
    assert!(v1.iter().all(|d| matches!(
        d,
        ConstraintDesc::Level1(StructuralConstraint::StudentHasGroup { .. })
    )));

    // Scenario 2: All 3 concerned students in group 0 ->
    // gl_main count = 3 (ok for 2..=3), Maths count = 3 (> max 2 -> StudentsPerGroupForSubjectMax),
    // Physics count = 2 (ok for 2..=2).
    let v2 = assert_exact_match(
        "subject max exceeded",
        BTreeMap::from([(s0, 0), (s1, 0), (s2, 0)]),
    );
    assert!(v2.iter().any(|d| matches!(
        d,
        ConstraintDesc::Level2(QualityConstraint::StudentsPerGroupForSubjectMax { subject, .. })
            if *subject == fx.maths
    )));

    // Scenario 3: Ascending order gap + min violations:
    // Group 0 empty, group 1 has {s0, s2} (gl=2 ok, maths=2 ok, physics=1 < min 2!),
    // group 2 has {s1} (gl=1 < min 2, maths=1 < min 2, physics=1 < min 2).
    let v3 = assert_exact_match("gap + mins", BTreeMap::from([(s0, 1), (s2, 1), (s1, 2)]));
    assert!(v3.iter().any(|d| matches!(
        d,
        ConstraintDesc::Level4(PreferenceConstraint::GroupFilledByAscendingOrder { .. })
    )));
    assert!(v3.iter().any(|d| matches!(
        d,
        ConstraintDesc::Level3(ProgressiveConstraint::StudentsPerGroupMin { .. })
    )));
    assert!(v3.iter().any(|d| matches!(
        d,
        ConstraintDesc::Level3(ProgressiveConstraint::StudentsPerGroupForSubjectMin { subject, .. })
            if *subject == fx.physics
    )));

    // Scenario 4: General StudentsPerGroupMax exceeded (using a list with gl_max = 1).
    let fx_small_max = build_base_fixture(1, 1, 1, 2, 1, 2, 3);
    let [a0, a1, a2, _] = fx_small_max.students;
    let small_free = common::build_legacy_model(&fx_small_max.inner.params, &BTreeMap::new());
    let mut c4 = Colloscope::default();
    c4.set_group_list(
        fx_small_max.gl_main,
        BTreeMap::from([(a0, 0), (a1, 0), (a2, 1)]),
    );
    let prog4: HashSet<ConstraintDesc> = check_group_lists(&fx_small_max.inner.params, &c4)
        .into_iter()
        .map(ConstraintDesc::from)
        .collect();
    let (ilp4, _) = ilp_blame(&small_free, &fx_small_max.inner.params, &c4, &empty_fixed);
    assert_eq!(prog4, group_list_constraints_only(&ilp4));
    assert!(prog4.iter().any(|d| matches!(
        d,
        ConstraintDesc::Level2(QualityConstraint::StudentsPerGroupMax { .. })
    )));

    // Scenario 5: Clean valid placement -> zero group-list violations on both sides.
    let fx_clean = build_base_fixture(1, 3, 1, 3, 1, 3, 2);
    let [c0, c1, c2, _] = fx_clean.students;
    let clean_free = common::build_legacy_model(&fx_clean.inner.params, &BTreeMap::new());
    let mut c5 = Colloscope::default();
    c5.set_group_list(
        fx_clean.gl_main,
        BTreeMap::from([(c0, 0), (c1, 0), (c2, 1)]),
    );
    let prog5: HashSet<ConstraintDesc> = check_group_lists(&fx_clean.inner.params, &c5)
        .into_iter()
        .map(ConstraintDesc::from)
        .collect();
    let (ilp5, _) = ilp_blame(&clean_free, &fx_clean.inner.params, &c5, &empty_fixed);
    assert!(prog5.is_empty());
    assert!(group_list_constraints_only(&ilp5).is_empty());

    // Scenario 6: Zero-group list -> StudentHasGroup for every concerned student on both sides.
    let fx_zero = build_base_fixture(1, 2, 1, 2, 1, 2, 0);
    let zero_free = common::build_legacy_model(&fx_zero.inner.params, &BTreeMap::new());
    let c6 = Colloscope::default();
    let prog6: HashSet<ConstraintDesc> = check_group_lists(&fx_zero.inner.params, &c6)
        .into_iter()
        .map(ConstraintDesc::from)
        .collect();
    let (ilp6, _) = ilp_blame(&zero_free, &fx_zero.inner.params, &c6, &empty_fixed);
    assert_eq!(prog6.len(), 3);
    assert_eq!(prog6, group_list_constraints_only(&ilp6));
}

// ============================================================================
// 4. Minimal blame deduplication & end-to-end equivalence
// ============================================================================

#[test]
fn minimal_blame_deduplicates_group_implications_and_matches_free_ilp_end_to_end() {
    // (a) Direct unit check of intra-group implications through `MinimalBlame`:
    // - StudentsPerGroupForSubjectMax(max=2) implies StudentsPerGroupMax(max=2) -> only ForSubjectMax survives.
    // - StudentsPerGroupMin(min=2) implies StudentsPerGroupForSubjectMin(min=2) -> only GroupMin survives.
    let fx_impl = build_base_fixture(2, 2, 2, 2, 2, 2, 3);
    let g0 = GroupNum::new(&fx_impl.inner.params, fx_impl.gl_main, 0).unwrap();

    let mut merged_max: MinimalBlame<ConstraintDesc> = MinimalBlame::new();
    for v in [
        GroupListViolation::StudentsPerGroupMax {
            group_list: fx_impl.gl_main,
            group: g0,
            max_students: 2,
        },
        GroupListViolation::StudentsPerGroupForSubjectMax {
            group_list: fx_impl.gl_main,
            group: g0,
            subject: fx_impl.maths,
            period: fx_impl.period,
            max_students: 2,
        },
    ] {
        merged_max.push(ConstraintDesc::from(v));
    }
    assert_eq!(
        merged_max.into_vec(),
        vec![ConstraintDesc::Level2(
            QualityConstraint::StudentsPerGroupForSubjectMax {
                group_list: fx_impl.gl_main,
                group: g0,
                subject: fx_impl.maths,
                period: fx_impl.period,
                max_students: 2,
            }
        )]
    );

    let mut merged_min: MinimalBlame<ConstraintDesc> = MinimalBlame::new();
    for v in [
        GroupListViolation::StudentsPerGroupMin {
            group_list: fx_impl.gl_main,
            group: g0,
            min_students: 2,
        },
        GroupListViolation::StudentsPerGroupForSubjectMin {
            group_list: fx_impl.gl_main,
            group: g0,
            subject: fx_impl.maths,
            period: fx_impl.period,
            min_students: 2,
        },
    ] {
        merged_min.push(ConstraintDesc::from(v));
    }
    assert_eq!(
        merged_min.into_vec(),
        vec![ConstraintDesc::Level3(
            ProgressiveConstraint::StudentsPerGroupMin {
                group_list: fx_impl.gl_main,
                group: g0,
                min_students: 2,
            }
        )]
    );

    // (b) End-to-end equivalence on a complete document with BOTH interrogation
    // violations and group-list violations (overfull group 0 + missing
    // interrogations for all enrolled students):
    // Both `ColloscopeEvaluator::check` AND fixed-mode ILP + `check_group_lists`
    // merged into `MinimalBlame<ConstraintDesc>` MUST yield the exact same
    // `MinimalBlame<ConstraintDesc>` as Free-mode ILP alone!
    let mut fx = build_base_fixture(2, 2, 2, 2, 2, 2, 3);
    let [s0, s1, s2, _s3] = fx.students;
    // Place all 3 concerned students in group 0 (violates both GroupMax and MathsMax)
    // and assign NO interrogations (violates periodicity for all enrolled students).
    fx.inner
        .colloscope
        .set_group_list(fx.gl_main, BTreeMap::from([(s0, 0), (s1, 0), (s2, 0)]));

    // Free-mode ILP
    let free_model = common::build_legacy_model(&fx.inner.params, &BTreeMap::new());
    let (_, free_minimal) = ilp_blame(
        &free_model,
        &fx.inner.params,
        &fx.inner.colloscope,
        &BTreeSet::new(),
    );

    // Direct IR evaluator (`ColloscopeEvaluator::check`)
    let eval_minimal: HashSet<ConstraintDesc> = ColloscopeEvaluator::new(&fx.inner.params)
        .check(&fx.inner.colloscope)
        .into_vec()
        .into_iter()
        .collect();

    // Fixed-mode ILP + programmatic checker merged into `MinimalBlame`
    let fixed = fixed_all_group_lists(&fx.inner.params, &fx.inner.colloscope);
    let fixed_ids: BTreeSet<GroupListId> = fixed.keys().copied().collect();
    let fixed_model = common::build_legacy_model(&fx.inner.params, &fixed);
    let fixed_config = build_complete_config(&fx.inner.params, &fx.inner.colloscope, &fixed_ids)
        .expect("fixed complete config builds");
    let solver = ColloCbcSolver::new();
    let fixed_sol = fixed_model
        .checker_solution_from_data_with(&fixed_config, |pb| {
            solver
                .build_model(pb)
                .solve_with_callback(|progress| progress.incumbent_info().is_none())
                .config
        })
        .expect("fixed checker solution should succeed");

    let mut merged = MinimalBlame::new();
    for desc in fixed_sol.minimal_blame().iter() {
        merged.push((*desc).clone());
    }
    for violation in check_group_lists(&fx.inner.params, &fx.inner.colloscope) {
        merged.push(ConstraintDesc::from(violation));
    }
    let merged_fixed: HashSet<ConstraintDesc> = merged.into_vec().into_iter().collect();

    assert!(
        !free_minimal.is_empty(),
        "scenario must produce non-trivial violations"
    );
    assert_eq!(
        eval_minimal, free_minimal,
        "ColloscopeEvaluator::check must equal free ILP minimal_blame"
    );
    assert_eq!(
        merged_fixed, free_minimal,
        "fixed ILP + check_group_lists merged into MinimalBlame must equal free ILP minimal_blame"
    );
}

// ============================================================================
// 5. SolveConfig::sanitize and convert::build_colloscope
// ============================================================================

#[test]
fn solve_config_sanitize_includes_all_group_lists_with_default_fixed() {
    let mut fx = build_base_fixture(1, 2, 1, 2, 1, 2, 2);

    let stale_id = unsafe { GroupListId::new(999_999) };
    let mut cfg = SolveConfig::default();
    cfg.group_lists.insert(
        fx.gl_main,
        GroupListSolveData {
            recompute: Some(GroupListRecompute {
                previous_values_as_objective: true,
            }),
        },
    );
    cfg.group_lists
        .insert(stale_id, GroupListSolveData { recompute: None });

    let sanitized = cfg.sanitize(&fx.inner.params);
    assert_eq!(
        sanitized
            .group_lists
            .keys()
            .copied()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([fx.gl_main, fx.gl_unused]),
        "sanitize must retain all live lists and drop stale ids"
    );
    assert_eq!(
        sanitized.group_lists[&fx.gl_main].recompute,
        Some(GroupListRecompute {
            previous_values_as_objective: true,
        }),
        "existing setting on gl_main must be preserved"
    );
    assert_eq!(
        sanitized.group_lists[&fx.gl_unused].recompute, None,
        "unspecified list must default to recompute: None (fixed)"
    );

    // `fixed_group_lists` must contain only gl_unused, NOT gl_main.
    let fixed = sanitized.fixed_group_lists(&fx.inner.params, &fx.inner.colloscope);
    assert_eq!(
        fixed.keys().copied().collect::<BTreeSet<_>>(),
        BTreeSet::from([fx.gl_unused])
    );

    // And with `previous_values_as_objective: true` on gl_main, `SolveConfig::build_model`
    // must keep the soft anchor objective for gl_main while fixing gl_unused.
    fx.inner.colloscope.set_group_list(
        fx.gl_main,
        BTreeMap::from([(fx.students[0], 0), (fx.students[1], 1)]),
    );
    let configured = sanitized
        .build_model(&fx.inner, &mut |_| {})
        .expect("mixed fixed/recompute+anchor SolveConfig build must succeed");
    assert!(
        configured
            .problem()
            .get_variables()
            .keys()
            .any(|v| matches!(
                v,
                InternalVar::Extra(ConfiguredExtra::AnchorGroupList(gl)) if *gl == fx.gl_main
            )),
        "anchored recomputed list gl_main must carry AnchorGroupList penalty extra"
    );
}

#[test]
fn build_colloscope_reinjects_fixed_lists_and_rejects_invalid_configs() {
    let fx = build_base_fixture(1, 2, 1, 2, 1, 2, 2);
    let [s0, s1, s2, _s3] = fx.students;
    let params = &fx.inner.params;

    let mut source_colloscope = Colloscope::default();
    source_colloscope.set_group_list(fx.gl_unused, BTreeMap::from([(s0, 1)]));

    // Fix gl_unused, leave gl_main free.
    let fixed =
        fixed_group_lists_subset(params, &source_colloscope, &BTreeSet::from([fx.gl_unused]));
    assert_eq!(fixed.len(), 1);

    let g0 = GroupNum::new(params, fx.gl_main, 0).unwrap();
    let g1 = GroupNum::new(params, fx.gl_main, 1).unwrap();
    let mut cfg = ConfigData::new();
    cfg = cfg.set(
        Var::StudentInGroup {
            student: s1,
            group_list: fx.gl_main,
            group: g0,
        },
        1.0,
    );
    cfg = cfg.set(
        Var::StudentInGroup {
            student: s2,
            group_list: fx.gl_main,
            group: g1,
        },
        1.0,
    );
    cfg = cfg.set(
        Var::GroupInInterrogation {
            slot: fx.maths_slot,
            week: GlobalWeek(0),
            group: g0,
        },
        1.0,
    );

    // Happy path: fixed gl_unused is reinjected alongside decoded free gl_main and interrogations.
    let decoded =
        build_colloscope(params, &cfg, &fixed).expect("valid mixed fixed+free config must decode");
    assert_eq!(
        decoded.group_list(fx.gl_unused),
        Some(&BTreeMap::from([(s0, 1)]))
    );
    assert_eq!(
        decoded.group_list(fx.gl_main),
        Some(&BTreeMap::from([(s1, 0), (s2, 1)]))
    );
    assert_eq!(
        decoded.interrogation(fx.maths_slot, fx.week),
        Some(&BTreeSet::from([0]))
    );

    // Reject active Var::StudentInGroup belonging to a fixed group list.
    let g_unused = GroupNum::new(params, fx.gl_unused, 0).unwrap();
    let cfg_fixed_var = cfg.clone().set(
        Var::StudentInGroup {
            student: s0,
            group_list: fx.gl_unused,
            group: g_unused,
        },
        1.0,
    );
    assert!(
        build_colloscope(params, &cfg_fixed_var, &fixed).is_none(),
        "active StudentInGroup on a fixed list must be rejected"
    );

    // Reject active Var::StudentInGroup belonging to an unknown group list.
    let unknown_gl = unsafe { GroupListId::new(888_888) };
    let cfg_unknown_gl = cfg.clone().set(
        Var::StudentInGroup {
            student: s0,
            group_list: unknown_gl,
            group: g0,
        },
        1.0,
    );
    assert!(
        build_colloscope(params, &cfg_unknown_gl, &fixed).is_none(),
        "active StudentInGroup on an unknown list must be rejected"
    );

    // Reject invalid entries in `fixed_group_lists` (unknown list, unknown student, out-of-range group).
    let bad_fixed_list = BTreeMap::from([(unknown_gl, BTreeMap::from([(s0, 0)]))]);
    assert!(build_colloscope(params, &cfg, &bad_fixed_list).is_none());

    let unknown_student = unsafe { StudentId::new(777_777) };
    let bad_fixed_student =
        BTreeMap::from([(fx.gl_unused, BTreeMap::from([(unknown_student, 0)]))]);
    assert!(build_colloscope(params, &cfg, &bad_fixed_student).is_none());

    let bad_fixed_group = BTreeMap::from([(fx.gl_unused, BTreeMap::from([(s0, 99)]))]);
    assert!(build_colloscope(params, &cfg, &bad_fixed_group).is_none());
}

#[test]
fn fixed_build_model_handles_unknown_group_list_and_out_of_range_group_without_panicking() {
    let fx = build_base_fixture(1, 2, 1, 2, 1, 2, 2);
    let [s0, s1, _s2, _s3] = fx.students;
    let unknown_gl = unsafe { GroupListId::new(999_123) };

    // Unknown GroupListId + out-of-range group index (99 >= 2) on a known fixed list.
    let fixed = BTreeMap::from([
        (unknown_gl, BTreeMap::from([(s0, 0)])),
        (fx.gl_main, BTreeMap::from([(s0, 0), (s1, 99)])),
    ]);
    let model = common::build_legacy_model(&fx.inner.params, &fixed);

    for var in model.problem().get_variables().keys() {
        assert!(
            !matches!(
                var,
                InternalVar::Base(Var::StudentInGroup { group_list, .. })
                    if *group_list == fx.gl_main || *group_list == unknown_gl
            ),
            "fixed/unknown lists must declare no StudentInGroup variable, found {var:?}"
        );
    }

    // Out-of-range placement for s1 makes s1 unplaced in fixed mode (infeasible
    // StudentAtInterrogation), while s0 in group 0 still works normally.
    let mut colloscope = Colloscope::default();
    colloscope.set_interrogation(fx.maths_slot, fx.week, BTreeSet::from([0]));
    colloscope.set_interrogation(fx.physics_slot, fx.week, BTreeSet::from([0]));
    let fixed_ids = BTreeSet::from([fx.gl_main]);
    let (all_violated, _) = ilp_blame(&model, &fx.inner.params, &colloscope, &fixed_ids);

    let missed_maths_students: BTreeSet<StudentId> = all_violated
        .iter()
        .filter_map(|d| match d {
            ConstraintDesc::Level3(ProgressiveConstraint::PeriodicityInterrogationCountExact {
                student,
                subject,
                ..
            }) if *subject == fx.maths => Some(*student),
            _ => None,
        })
        .collect();
    assert!(
        !missed_maths_students.contains(&s0),
        "s0 is validly placed in group 0 and must satisfy maths periodicity"
    );
    assert!(
        missed_maths_students.contains(&s1),
        "s1 has an out-of-range fixed group index and must be treated as unplaced"
    );
}

#[test]
fn build_complete_config_on_free_list_skips_non_concerned_student_vars() {
    let fx = build_base_fixture(1, 3, 1, 3, 1, 3, 2);
    let [s0, s1, s2, s3] = fx.students;
    // s3 is NOT in S(gl_main), yet placed in group 0 of gl_main.
    let mut colloscope = Colloscope::default();
    colloscope.set_group_list(
        fx.gl_main,
        BTreeMap::from([(s0, 0), (s1, 0), (s2, 1), (s3, 0)]),
    );
    colloscope.set_interrogation(fx.maths_slot, fx.week, BTreeSet::from([0]));
    colloscope.set_interrogation(fx.physics_slot, fx.week, BTreeSet::from([0]));

    let empty_fixed = BTreeSet::new();
    let config = build_complete_config(&fx.inner.params, &colloscope, &empty_fixed)
        .expect("non-concerned placed student must pass compatibility validation");

    assert!(
        !config.get_values().keys().any(|v| matches!(
            v,
            Var::StudentInGroup {
                student,
                group_list,
                ..
            } if *student == s3 && *group_list == fx.gl_main
        )),
        "build_complete_config must not emit StudentInGroup for non-concerned student s3"
    );

    // And the resulting ConfigData must be accepted by the free-mode ILP checker.
    let free_model = common::build_legacy_model(&fx.inner.params, &BTreeMap::new());
    let _ = ilp_blame(&free_model, &fx.inner.params, &colloscope, &empty_fixed);
}
