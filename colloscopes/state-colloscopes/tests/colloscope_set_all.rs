//! Deterministic pins for `ColloscopeOp::SetAll`, the whole-colloscope
//! elementary op.
//!
//! `SetAll` replaces both colloscope tables in a single gate pass. It carries
//! no precheck at all — every id in the payload is *content*, left to the
//! dangling-fk net and the convergence sweeps — so these tests pin:
//!
//! * the replacement itself, and that its reverse restores the exact prior
//!   colloscope (history replay);
//! * that a payload with a bad row is rejected *whole*: the good rows of the
//!   same payload do not land, and the colloscope already in the document
//!   survives untouched.

use collomatique_state::{AppState, traits::Manager};
use collomatique_state_colloscopes::{
    ColloscopeOp, Convergence, Data, Error, FixableInvariant, GroupListOp, NewId,
    NonEmptyRangeInclusive, Op, PeriodOp, Reference, SlotOp, SlotRefSite, StudentOp,
    StudentRefSite, Subject, SubjectInterrogationParameters, SubjectOp, SubjectParameters,
    SubjectPeriodicity, TeacherOp, WeekOp, WeekRefSite,
    colloscopes::Colloscope,
    group_lists::{GroupList, GroupListFilling, GroupListParameters},
    ids::{GroupListId, Id, SlotId, StudentId, WeekId},
    slots::Slot,
    students::Student,
    teachers::Teacher,
    weeks::WeekDesc,
};
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

/// An id no document under test ever mints.
const DANGLING: u64 = 1u64 << 40;

/// A one-period document: week `active` runs interrogations, week `inactive`
/// does not. `Math` has one slot, and the two-group list `gl` is associated to
/// `(period, Math)` so group numbers 0 and 1 are in bounds. Two students are
/// available for placement.
struct Built {
    active: WeekId,
    inactive: WeekId,
    slot: SlotId,
    group_list: GroupListId,
    student1: StudentId,
    student2: StudentId,
}

fn build_document(app: &mut AppState<Data, String>) -> Built {
    macro_rules! apply_new {
        ($op:expr, $variant:path, $msg:expr) => {{
            let Ok(Some($variant(id))) = app.apply($op, $msg.into()) else {
                panic!(concat!("unexpected result: ", $msg));
            };
            id
        }};
    }

    let period = apply_new!(
        Op::Period(PeriodOp::AddFront),
        NewId::PeriodId,
        "add period"
    );
    let active = apply_new!(
        Op::Week(WeekOp::AddFront(period, WeekDesc::new(true))),
        NewId::WeekId,
        "add the active week"
    );
    let inactive = apply_new!(
        Op::Week(WeekOp::AddAfter(active, WeekDesc::new(false))),
        NewId::WeekId,
        "add the week without interrogations"
    );

    let math = apply_new!(
        Op::Subject(SubjectOp::AddAfter(
            None,
            Subject {
                parameters: SubjectParameters {
                    name: "Math".into(),
                    interrogation_parameters: Some(SubjectInterrogationParameters {
                        students_per_group: NonEmptyRangeInclusive::new(
                            NonZeroU32::new(1).unwrap()..=NonZeroU32::new(3).unwrap(),
                        )
                        .expect("statically non-empty"),
                        groups_per_interrogation: NonEmptyRangeInclusive::new(
                            NonZeroU32::new(1).unwrap()..=NonZeroU32::new(1).unwrap(),
                        )
                        .expect("statically non-empty"),
                        duration: collomatique_time::NonZeroMinutes::new(60).unwrap(),
                        take_duration_into_account: true,
                        periodicity: SubjectPeriodicity::ExactlyPeriodic {
                            periodicity_in_weeks: NonZeroU32::new(2).unwrap(),
                        },
                    }),
                },
                excluded_periods: BTreeSet::new(),
                week_pattern: None,
            },
        )),
        NewId::SubjectId,
        "add math"
    );
    let teacher = apply_new!(
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: BTreeSet::from([math]),
        })),
        NewId::TeacherId,
        "add the teacher"
    );
    let slot = apply_new!(
        Op::Slot(SlotOp::AddAfter(
            None,
            Slot {
                subject_id: math,
                teacher_id: teacher,
                start_time: collomatique_time::SlotStart {
                    weekday: collomatique_time::Weekday(chrono::Weekday::Mon),
                    start_time: collomatique_time::WholeMinuteTime::new(
                        chrono::NaiveTime::from_hms_opt(8, 0, 0).unwrap(),
                    )
                    .unwrap(),
                },
                extra_info: String::new(),
                week_pattern: None,
                cost: 0,
            },
        )),
        NewId::SlotId,
        "add the math slot"
    );

    let student1 = apply_new!(
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "add the first student"
    );
    let student2 = apply_new!(
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "add the second student"
    );

    let group_list = apply_new!(
        Op::GroupList(GroupListOp::Add(
            GroupList::new(
                GroupListParameters {
                    name: "GL".into(),
                    students_per_group: NonEmptyRangeInclusive::new(
                        NonZeroU32::new(1).unwrap()..=NonZeroU32::new(3).unwrap(),
                    )
                    .expect("statically non-empty"),
                    group_names: vec![None, None],
                },
                GroupListFilling::default(),
            )
            .expect("a two-group list with an empty filling is valid"),
        )),
        NewId::GroupListId,
        "add the group list"
    );
    let Ok(None) = app.apply(
        Op::GroupList(GroupListOp::AssignToSubject(period, math, Some(group_list))),
        "associate the group list to math".into(),
    ) else {
        panic!("unexpected result: associate the group list to math");
    };

    Built {
        active,
        inactive,
        slot,
        group_list,
        student1,
        student2,
    }
}

/// A valid colloscope for the fixture: one interrogation row on the active
/// week, one group-list row placing both students.
fn valid_colloscope(ids: &Built) -> Colloscope {
    let mut colloscope = Colloscope::default();
    colloscope.set_interrogation(ids.slot, ids.active, BTreeSet::from([0]));
    colloscope.set_group_list(
        ids.group_list,
        BTreeMap::from([(ids.student1, 0), (ids.student2, 1)]),
    );
    colloscope
}

/// Lands the valid colloscope of [valid_colloscope] and returns the fixture.
fn app_with_a_colloscope() -> (AppState<Data, String>, Built) {
    let mut app = AppState::<_, String>::new(Data::new());
    let ids = build_document(&mut app);
    let Ok(None) = app.apply(
        Op::Colloscope(ColloscopeOp::SetAll(valid_colloscope(&ids))),
        "install the colloscope".into(),
    ) else {
        panic!("a valid whole colloscope should install");
    };
    (app, ids)
}

/// One `SetAll` writes both tables at once, and undo restores the exact prior
/// colloscope — the op's reverse is the whole pre-op value, so replay must be
/// bit-identical.
#[test]
fn set_all_writes_both_tables_and_undo_restores_identity() {
    let mut app = AppState::<_, String>::new(Data::new());
    let ids = build_document(&mut app);

    // Start from a document that already holds a colloscope, so the undo has
    // real content to restore rather than an empty table.
    let Ok(None) = app.apply(
        Op::Colloscope(ColloscopeOp::SetAll(valid_colloscope(&ids))),
        "install the first colloscope".into(),
    ) else {
        panic!("a valid whole colloscope should install");
    };
    let before = app.get_data().clone();

    // A second, different whole colloscope: the interrogation moves group, and
    // the group-list row drops one student.
    let mut next = Colloscope::default();
    next.set_interrogation(ids.slot, ids.active, BTreeSet::from([1]));
    next.set_group_list(ids.group_list, BTreeMap::from([(ids.student1, 1)]));

    let Ok(None) = app.apply(
        Op::Colloscope(ColloscopeOp::SetAll(next.clone())),
        "replace the whole colloscope".into(),
    ) else {
        panic!("a valid whole colloscope should replace the previous one");
    };
    assert_eq!(
        app.get_data().get_inner_data().colloscope,
        next,
        "the payload is the colloscope, verbatim",
    );

    app.undo().expect("the replacement is undoable");
    assert!(
        app.get_data() == &before,
        "undoing a SetAll must restore the exact prior colloscope",
    );

    app.redo().expect("the replacement is redoable");
    assert_eq!(
        app.get_data().get_inner_data().colloscope,
        next,
        "redo must land the same payload again",
    );
}

/// A payload whose interrogation key names a slot and a week that do not exist
/// is rejected whole: both dangling edges are reported, and the colloscope
/// already in the document is untouched — including the *valid* group-list row
/// carried by the same payload.
#[test]
fn set_all_with_a_dangling_interrogation_key_is_rejected_whole() {
    let (mut app, ids) = app_with_a_colloscope();
    let before = app.get_data().clone();

    let dangling_slot = unsafe { SlotId::new(DANGLING) };
    let dangling_week = unsafe { WeekId::new(DANGLING) };
    let mut payload = Colloscope::default();
    payload.set_interrogation(dangling_slot, dangling_week, BTreeSet::from([0]));
    // A perfectly valid row in the same payload — it must not land either.
    payload.set_group_list(ids.group_list, BTreeMap::from([(ids.student1, 0)]));

    let result = app.apply(
        Op::Colloscope(ColloscopeOp::SetAll(payload)),
        "install a colloscope with a dangling key".into(),
    );
    assert_eq!(
        result,
        Err(Error::BrokenInvariants(BTreeSet::from([
            FixableInvariant::DanglingFk(Reference::Slot {
                target: dangling_slot,
                site: SlotRefSite::ColloscopeInterrogation {
                    week: dangling_week
                },
            }),
            FixableInvariant::DanglingFk(Reference::Week {
                target: dangling_week,
                site: WeekRefSite::ColloscopeInterrogation {
                    slot: dangling_slot
                },
            }),
        ]))),
        "a dangling interrogation key must sink the whole payload, got {result:?}",
    );
    assert!(
        app.get_data() == &before,
        "the rejected payload must leave the document bit-identical",
    );
}

/// A payload placing a student that does not exist is rejected whole on the
/// dangling edge alone: the convergence checks on that row (excluded student,
/// group bound) have nothing to say about an id that resolves to nothing.
#[test]
fn set_all_with_a_dangling_student_is_rejected_whole() {
    let (mut app, ids) = app_with_a_colloscope();
    let before = app.get_data().clone();

    let dangling_student = unsafe { StudentId::new(DANGLING) };
    let mut payload = Colloscope::default();
    payload.set_interrogation(ids.slot, ids.active, BTreeSet::from([0]));
    payload.set_group_list(
        ids.group_list,
        BTreeMap::from([(ids.student1, 0), (dangling_student, 1)]),
    );

    let result = app.apply(
        Op::Colloscope(ColloscopeOp::SetAll(payload)),
        "install a colloscope placing an unknown student".into(),
    );
    assert_eq!(
        result,
        Err(Error::BrokenInvariants(BTreeSet::from([
            FixableInvariant::DanglingFk(Reference::Student {
                target: dangling_student,
                site: StudentRefSite::ColloscopeGroupListStudent(ids.group_list),
            }),
        ]))),
        "an unknown placed student must sink the whole payload, got {result:?}",
    );
    assert!(
        app.get_data() == &before,
        "the rejected payload must leave the document bit-identical",
    );
}

/// Every id in the payload can resolve and the payload still be refused: an
/// interrogation on a week that carries none is a convergence break. Same
/// all-or-nothing outcome — nothing is cleaned, the target is convicted.
#[test]
fn set_all_on_an_inactive_week_is_rejected_whole() {
    let (mut app, ids) = app_with_a_colloscope();
    let before = app.get_data().clone();

    let mut payload = Colloscope::default();
    payload.set_interrogation(ids.slot, ids.inactive, BTreeSet::from([0]));

    let result = app.apply(
        Op::Colloscope(ColloscopeOp::SetAll(payload)),
        "install a colloscope with an interrogation on an inactive week".into(),
    );
    assert_eq!(
        result,
        Err(Error::BrokenInvariants(BTreeSet::from([
            FixableInvariant::Convergence(Convergence::InterrogationOnInactiveWeek(
                ids.slot,
                ids.inactive
            )),
        ]))),
        "an interrogation on a week without interrogations must be refused, got {result:?}",
    );
    assert!(
        app.get_data() == &before,
        "the rejected payload must leave the document bit-identical",
    );
}

/// A payload placing a student in a group the list does not have is refused on
/// the group bound — the other half of the group-list convergence family.
#[test]
fn set_all_with_an_out_of_bounds_group_is_rejected_whole() {
    let (mut app, ids) = app_with_a_colloscope();
    let before = app.get_data().clone();

    let mut payload = Colloscope::default();
    // The list has two groups, so 2 is one past the last.
    payload.set_group_list(ids.group_list, BTreeMap::from([(ids.student1, 2)]));

    let result = app.apply(
        Op::Colloscope(ColloscopeOp::SetAll(payload)),
        "install a colloscope with an out-of-bounds group".into(),
    );
    assert_eq!(
        result,
        Err(Error::BrokenInvariants(BTreeSet::from([
            FixableInvariant::Convergence(Convergence::ColloscopeStudentGroupOutOfBounds(
                ids.group_list,
                ids.student1,
                2
            )),
        ]))),
        "an out-of-bounds group must be refused, got {result:?}",
    );
    assert!(
        app.get_data() == &before,
        "the rejected payload must leave the document bit-identical",
    );
}
