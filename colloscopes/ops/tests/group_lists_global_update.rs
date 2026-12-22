//! The global group-list ops: `UpdateGroupList` and the widened
//! `AddNewGroupList`.
//!
//! Both now carry a sealed [`GroupList`] — parameters *and* filling in one
//! payload — instead of one half each. That merge has to hold two lines at
//! once:
//!
//! * the *error* surface grows a student-existence sweep on both ops (the
//!   filling can name students, so `AddNewGroupList` can fail for the first
//!   time), and
//! * the *repair* surface must still fix everything that hangs off the
//!   list — colloscope placements and interrogation cells — while saying
//!   nothing about the payload itself.
//!
//! That second line is where the merge changes behaviour on purpose. The
//! split ops warned when a shrink dropped a prefilled group holding students,
//! because a parameters-only op had to guess what became of a filling its
//! caller could not touch. One payload ends the guessing: the caller describes
//! the whole list, so a group they deleted is their own edit and gets no
//! warning. The colloscope, which they never saw, still does.
//!
//! The tests below pin one case each: out-of-range placements, out-of-range
//! interrogation groups, newly-excluded students, and the non-prefilled →
//! prefilled transition — plus the silence of the shrink. The repairs are the
//! cascade's, so each is read back as the [Fix] it landed.

use collomatique_ops::{
    AddNewGroupListError, CascadeWarning, GroupListsUpdateError, GroupListsUpdateOp, OpCategory,
    UpdateError, UpdateGroupListError, UpdateOp,
};
use collomatique_state::{AppState, traits::Manager};
use collomatique_state_colloscopes::ids::{GroupListId, PeriodId, StudentId};
use collomatique_state_colloscopes::students::Student;
use collomatique_state_colloscopes::{
    ColloscopeOp, Data, Fix, GroupListOp, NewId, NonEmptyRangeInclusive, Op, PeriodOp, SlotOp,
    StudentOp, Subject, SubjectInterrogationParameters, SubjectOp, SubjectParameters,
    SubjectPeriodicity, TeacherOp, WeekOp,
    group_lists::{GroupList, GroupListParameters},
    slots::Slot,
    teachers::Teacher,
    weeks::WeekDesc,
};
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

type Desc = (OpCategory, String);

fn desc(text: &str) -> Desc {
    (OpCategory::None, text.to_string())
}

fn add_student(app: &mut AppState<Data, Desc>) -> StudentId {
    match app.apply(
        Op::Student(StudentOp::Add(Student::default())),
        desc("Add student"),
    ) {
        Ok(Some(NewId::StudentId(id))) => id,
        other => panic!("adding a student should return a student id, got {other:?}"),
    }
}

/// A `StudentId` that is not live: create one nothing references, then remove
/// it. An integration test has no other route — the id types are opaque and
/// carry no public constructor.
fn dead_student_id(app: &mut AppState<Data, Desc>) -> StudentId {
    let id = add_student(app);
    app.apply(Op::Student(StudentOp::Remove(id)), desc("Remove student"))
        .expect("removing an unreferenced student succeeds");
    id
}

/// Same trick for a group list: add one, then take it away.
fn dead_group_list_id(app: &mut AppState<Data, Desc>) -> GroupListId {
    let id = add_group_list(app, GroupList::from_params(params(1)), BTreeMap::new());
    app.apply(
        Op::GroupList(GroupListOp::Remove(id)),
        desc("Remove group list"),
    )
    .expect("removing an unreferenced group list succeeds");
    id
}

/// Group-list parameters with `count` unnamed groups.
fn params(count: usize) -> GroupListParameters {
    GroupListParameters {
        name: "Liste".into(),
        students_per_group: NonEmptyRangeInclusive::new(
            NonZeroU32::new(2).unwrap()..=NonZeroU32::new(3).unwrap(),
        )
        .expect("statically non-empty"),
        group_names: vec![None; count],
    }
}

fn prefilled(
    groups: impl IntoIterator<Item = BTreeSet<StudentId>>,
) -> (GroupList, BTreeMap<StudentId, u32>) {
    let mut count = 0usize;
    let mut placements = BTreeMap::new();
    for (idx, students) in groups.into_iter().enumerate() {
        count += 1;
        for s in students {
            placements.insert(s, idx as u32);
        }
    }
    let gl = GroupList {
        params: params(count),
        legacy_prefilled: true,
        legacy_excluded_students: BTreeSet::new(),
    };
    (gl, placements)
}

fn automatic(count: usize, excluded: impl IntoIterator<Item = StudentId>) -> GroupList {
    GroupList {
        params: params(count),
        legacy_prefilled: false,
        legacy_excluded_students: excluded.into_iter().collect(),
    }
}

fn add_group_list(
    app: &mut AppState<Data, Desc>,
    group_list: GroupList,
    placements: BTreeMap<StudentId, u32>,
) -> GroupListId {
    let id = match app.apply(
        Op::GroupList(GroupListOp::Add(group_list)),
        desc("Add list"),
    ) {
        Ok(Some(NewId::GroupListId(id))) => id,
        other => panic!("adding a group list should return a group list id, got {other:?}"),
    };
    if !placements.is_empty() {
        set_placements(app, id, placements);
    }
    id
}

fn set_placements(
    app: &mut AppState<Data, Desc>,
    id: GroupListId,
    placements: BTreeMap<StudentId, u32>,
) {
    app.apply(
        Op::Colloscope(ColloscopeOp::SetGroupList(id, placements)),
        desc("Place students"),
    )
    .expect("placing students in a live group list succeeds");
}

/// Runs `UpdateGroupList` and returns the error it produced, failing the test
/// on success or on any other error shape.
fn update_err(
    app: &AppState<Data, Desc>,
    id: GroupListId,
    group_list: GroupList,
    placements: Option<BTreeMap<StudentId, u32>>,
) -> UpdateGroupListError {
    let op = UpdateOp::GroupLists(GroupListsUpdateOp::UpdateGroupList(
        id, group_list, placements,
    ));
    match op.dry_apply(app).map(|_| ()) {
        Err(UpdateError::GroupLists(GroupListsUpdateError::UpdateGroupList(e))) => e,
        other => panic!("expected an UpdateGroupList error, got {other:?}"),
    }
}

/// The repairs a cascade logged, read back as the [Fix] values the fixtures
/// write down.
fn fixes(warnings: &[CascadeWarning]) -> Vec<Fix> {
    warnings.iter().map(|w| w.fix().clone()).collect()
}

#[test]
fn replacing_a_group_list_that_does_not_exist_reports_the_id() {
    let mut app = AppState::<Data, Desc>::new(Data::new());
    let dead = dead_group_list_id(&mut app);

    assert_eq!(
        update_err(&app, dead, GroupList::from_params(params(2)), None),
        UpdateGroupListError::InvalidGroupListId(dead),
    );
}

#[test]
fn a_prefilled_payload_naming_a_dead_student_reports_the_student() {
    let mut app = AppState::<Data, Desc>::new(Data::new());
    let id = add_group_list(&mut app, GroupList::from_params(params(2)), BTreeMap::new());
    let dead = dead_student_id(&mut app);

    let (gl, pl) = prefilled([BTreeSet::from([dead]), BTreeSet::new()]);
    assert_eq!(
        update_err(&app, id, gl, Some(pl)),
        UpdateGroupListError::InvalidStudentId(dead),
    );
}

#[test]
fn an_automatic_payload_excluding_a_dead_student_reports_the_student() {
    let mut app = AppState::<Data, Desc>::new(Data::new());
    let id = add_group_list(&mut app, GroupList::from_params(params(2)), BTreeMap::new());
    let dead = dead_student_id(&mut app);

    assert_eq!(
        update_err(&app, id, automatic(2, [dead]), None),
        UpdateGroupListError::InvalidStudentId(dead),
    );
}

#[test]
fn shrinking_a_prefilled_list_lands_verbatim_and_says_nothing() {
    let mut app = AppState::<Data, Desc>::new(Data::new());
    let s0 = add_student(&mut app);
    let s1 = add_student(&mut app);
    let s2 = add_student(&mut app);
    let (init_gl, init_pl) = prefilled([
        BTreeSet::from([s0]),
        BTreeSet::from([s1]),
        BTreeSet::from([s2]),
    ]);
    let id = add_group_list(&mut app, init_gl, init_pl);

    let (payload, new_pl) = prefilled([BTreeSet::from([s0]), BTreeSet::from([s1])]);
    let outcome = UpdateOp::GroupLists(GroupListsUpdateOp::UpdateGroupList(
        id,
        payload.clone(),
        Some(new_pl.clone()),
    ))
    .dry_apply(&app)
    .expect("shrinking a prefilled list must succeed");

    assert_eq!(fixes(&outcome.warnings), Vec::new());

    let stored = outcome
        .new_state
        .get_data()
        .get_inner_data()
        .params
        .group_lists
        .group_list_map
        .get(&id)
        .expect("the list is still there")
        .clone();
    assert_eq!(stored, payload);
    assert_eq!(
        outcome
            .new_state
            .get_data()
            .get_inner_data()
            .colloscope
            .group_list(id),
        Some(&new_pl),
    );
}

#[test]
fn shrinking_removes_the_placements_of_groups_that_disappear() {
    let mut app = AppState::<Data, Desc>::new(Data::new());
    let s0 = add_student(&mut app);
    let s1 = add_student(&mut app);
    let id = add_group_list(&mut app, GroupList::from_params(params(3)), BTreeMap::new());
    set_placements(&mut app, id, BTreeMap::from([(s0, 0), (s1, 2)]));

    let payload = GroupList::from_params(params(2));
    let outcome = UpdateOp::GroupLists(GroupListsUpdateOp::UpdateGroupList(id, payload, None))
        .dry_apply(&app)
        .expect("shrinking past a placement must auto-clean, not fail");

    assert_eq!(
        fixes(&outcome.warnings),
        vec![Fix::RemoveStudentColloscopePlacement {
            group_list: id,
            student: s1,
            rebuilt: BTreeMap::from([(s0, 0)]),
        }],
    );
    assert_eq!(
        outcome
            .new_state
            .get_data()
            .get_inner_data()
            .colloscope
            .group_list(id),
        Some(&BTreeMap::from([(s0, 0)])),
    );
}

#[test]
fn excluding_a_placed_student_removes_the_placement() {
    let mut app = AppState::<Data, Desc>::new(Data::new());
    let s0 = add_student(&mut app);
    let s1 = add_student(&mut app);
    let id = add_group_list(&mut app, GroupList::from_params(params(2)), BTreeMap::new());
    set_placements(&mut app, id, BTreeMap::from([(s0, 0), (s1, 1)]));

    let payload = automatic(2, [s1]);
    let outcome = UpdateOp::GroupLists(GroupListsUpdateOp::UpdateGroupList(id, payload, None))
        .dry_apply(&app)
        .expect("excluding a placed student must auto-clean, not fail");

    assert_eq!(
        fixes(&outcome.warnings),
        vec![Fix::RemoveStudentColloscopePlacement {
            group_list: id,
            student: s1,
            rebuilt: BTreeMap::from([(s0, 0)]),
        }],
    );
    assert_eq!(
        outcome
            .new_state
            .get_data()
            .get_inner_data()
            .colloscope
            .group_list(id),
        Some(&BTreeMap::from([(s0, 0)])),
    );
}

#[test]
fn becoming_prefilled_replaces_the_colloscope_placement_row() {
    let mut app = AppState::<Data, Desc>::new(Data::new());
    let s0 = add_student(&mut app);
    let s1 = add_student(&mut app);
    let id = add_group_list(&mut app, GroupList::from_params(params(2)), BTreeMap::new());
    set_placements(&mut app, id, BTreeMap::from([(s0, 0), (s1, 1)]));

    let (payload, new_pl) = prefilled([BTreeSet::from([s0]), BTreeSet::from([s1])]);
    let outcome = UpdateOp::GroupLists(GroupListsUpdateOp::UpdateGroupList(
        id,
        payload,
        Some(new_pl.clone()),
    ))
    .dry_apply(&app)
    .expect("prefilling a placed list must succeed");

    assert_eq!(fixes(&outcome.warnings), Vec::new());
    assert_eq!(
        outcome
            .new_state
            .get_data()
            .get_inner_data()
            .colloscope
            .group_list(id),
        Some(&new_pl),
    );
}

/// A period holding `weeks` active weeks, spliced in one at a time — periods
/// are created empty.
fn add_active_period(app: &mut AppState<Data, Desc>, weeks: usize) -> PeriodId {
    let period = match app.apply(Op::Period(PeriodOp::AddFront), desc("Add period")) {
        Ok(Some(NewId::PeriodId(id))) => id,
        other => panic!("adding a period should return a period id, got {other:?}"),
    };
    let mut prev = None;
    for _ in 0..weeks {
        let op = match prev {
            None => WeekOp::AddFront(period, WeekDesc::new(true)),
            Some(w) => WeekOp::AddAfter(w, WeekDesc::new(true)),
        };
        match app.apply(Op::Week(op), desc("Add week")) {
            Ok(Some(NewId::WeekId(w))) => prev = Some(w),
            other => panic!("adding a week should return a week id, got {other:?}"),
        }
    }
    period
}

#[test]
fn shrinking_trims_out_of_range_interrogation_groups() {
    let mut app = AppState::<Data, Desc>::new(Data::new());
    let period = add_active_period(&mut app, 1);

    let Ok(Some(NewId::SubjectId(subject_id))) = app.apply(
        Op::Subject(SubjectOp::AddAfter(
            None,
            Subject {
                parameters: SubjectParameters {
                    name: "Math".into(),
                    interrogation_parameters: Some(SubjectInterrogationParameters {
                        students_per_group: NonEmptyRangeInclusive::new(
                            NonZeroU32::new(2).unwrap()..=NonZeroU32::new(3).unwrap(),
                        )
                        .expect("statically non-empty"),
                        groups_per_interrogation: NonEmptyRangeInclusive::new(
                            NonZeroU32::new(1).unwrap()..=NonZeroU32::new(2).unwrap(),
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
        desc("Add subject"),
    ) else {
        panic!("Unexpected result after adding the subject");
    };

    let Ok(Some(NewId::TeacherId(teacher_id))) = app.apply(
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: BTreeSet::from([subject_id]),
        })),
        desc("Add teacher"),
    ) else {
        panic!("Unexpected result after adding the teacher");
    };

    let Ok(Some(NewId::SlotId(slot_id))) = app.apply(
        Op::Slot(SlotOp::AddAfter(
            None,
            Slot {
                subject_id,
                teacher_id,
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
        desc("Add slot"),
    ) else {
        panic!("Unexpected result after adding the slot");
    };

    let id = add_group_list(&mut app, GroupList::from_params(params(3)), BTreeMap::new());
    app.apply(
        Op::GroupList(GroupListOp::AssignToSubject(period, subject_id, Some(id))),
        desc("Assign group list to subject"),
    )
    .expect("assigning a live group list to a running subject succeeds");

    let week0 = app
        .get_data()
        .get_inner_data()
        .params
        .weeks
        .week_id_at(period, 0)
        .expect("the period has a first week");
    app.apply(
        Op::Colloscope(ColloscopeOp::SetInterrogation(
            slot_id,
            week0,
            BTreeSet::from([0, 2]),
        )),
        desc("Put an interrogation on the first week"),
    )
    .expect("interrogating groups 0 and 2 of a three-group list succeeds");

    // Down to two groups: group 2 no longer exists, so the interrogation cell
    // that names it has to be trimmed before the replacement lands.
    let payload = GroupList::from_params(params(2));
    let outcome = UpdateOp::GroupLists(GroupListsUpdateOp::UpdateGroupList(id, payload, None))
        .dry_apply(&app)
        .expect("shrinking past an interrogation group must auto-clean, not fail");

    assert_eq!(
        fixes(&outcome.warnings),
        vec![Fix::RemoveGroupsFromInterrogationCell {
            slot: slot_id,
            week: week0,
            groups: BTreeSet::from([2]),
            rebuilt: BTreeSet::from([0]),
        }],
    );
    assert_eq!(
        outcome
            .new_state
            .get_data()
            .get_inner_data()
            .colloscope
            .interrogation(slot_id, week0),
        Some(&BTreeSet::from([0])),
    );
}

#[test]
fn adding_a_list_whose_filling_names_a_dead_student_reports_the_student() {
    let mut app = AppState::<Data, Desc>::new(Data::new());
    let dead = dead_student_id(&mut app);

    let (payload, pl) = prefilled([BTreeSet::from([dead]), BTreeSet::new()]);
    let op = UpdateOp::GroupLists(GroupListsUpdateOp::AddNewGroupList(payload, pl));
    match op.dry_apply(&app).map(|_| ()) {
        Err(UpdateError::GroupLists(GroupListsUpdateError::AddNewGroupList(e))) => {
            assert_eq!(e, AddNewGroupListError::InvalidStudentId(dead))
        }
        other => panic!("expected an AddNewGroupList error, got {other:?}"),
    }
}

#[test]
fn adding_a_list_keeps_the_prefilled_filling_it_was_given() {
    let mut app = AppState::<Data, Desc>::new(Data::new());
    let s0 = add_student(&mut app);
    let s1 = add_student(&mut app);

    let (payload, pl) = prefilled([BTreeSet::from([s0]), BTreeSet::from([s1])]);
    let outcome = UpdateOp::GroupLists(GroupListsUpdateOp::AddNewGroupList(
        payload.clone(),
        pl.clone(),
    ))
    .dry_apply(&app)
    .expect("adding a prefilled list must succeed");

    let Some(NewId::GroupListId(new_id)) = outcome.new_id else {
        panic!(
            "adding a group list should return its id, got {:?}",
            outcome.new_id
        );
    };
    assert_eq!(
        outcome
            .new_state
            .get_data()
            .get_inner_data()
            .params
            .group_lists
            .group_list_map
            .get(&new_id),
        Some(&payload),
    );
    assert_eq!(
        outcome
            .new_state
            .get_data()
            .get_inner_data()
            .colloscope
            .group_list(new_id),
        Some(&pl),
    );
}
