//! The global group-list ops: `UpdateGroupList` and `AddNewGroupList`.
//!
//! Both carry a [`GroupList`] (structural parameters only; placements live in
//! the colloscope). `UpdateGroupList` repairs everything that hangs off the
//! list — colloscope placements and interrogation cells — via the cascade.

use collomatique_ops::{
    CascadeWarning, GroupListsUpdateError, GroupListsUpdateOp, OpCategory, UpdateError,
    UpdateGroupListError, UpdateOp,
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
) -> UpdateGroupListError {
    let op = UpdateOp::GroupLists(GroupListsUpdateOp::UpdateGroupList(id, group_list));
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
        update_err(&app, dead, GroupList::from_params(params(2))),
        UpdateGroupListError::InvalidGroupListId(dead),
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
    let outcome = UpdateOp::GroupLists(GroupListsUpdateOp::UpdateGroupList(id, payload))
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
    let outcome = UpdateOp::GroupLists(GroupListsUpdateOp::UpdateGroupList(id, payload))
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
fn adding_a_list_stores_its_parameters_with_empty_placements() {
    let app = AppState::<Data, Desc>::new(Data::new());

    let payload = GroupList::from_params(params(2));
    let outcome = UpdateOp::GroupLists(GroupListsUpdateOp::AddNewGroupList(payload.clone()))
        .dry_apply(&app)
        .expect("adding a list must succeed");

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
        None,
    );
}
