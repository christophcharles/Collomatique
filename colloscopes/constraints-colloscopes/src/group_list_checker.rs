use std::hash::Hash;

use collomatique_ilp_modeler::{MinimalBlame, ViolationImplication};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::ids::{GroupListId, PeriodId, StudentId, SubjectId};

use crate::evaluator::GroupListsCore;
use crate::ids::GroupNum;
use crate::types::{
    ConstraintDesc, PreferenceConstraint, ProgressiveConstraint, QualityConstraint, SeverityLevel,
    StructuralConstraint,
};

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub enum GroupListViolation {
    StudentHasGroup {
        student: StudentId,
        group_list: GroupListId,
    },
    StudentsPerGroupMax {
        group_list: GroupListId,
        group: GroupNum,
        max_students: u32,
    },
    StudentsPerGroupForSubjectMax {
        group_list: GroupListId,
        group: GroupNum,
        subject: SubjectId,
        period: PeriodId,
        max_students: u32,
    },
    StudentsPerGroupMin {
        group_list: GroupListId,
        group: GroupNum,
        min_students: u32,
    },
    StudentsPerGroupForSubjectMin {
        group_list: GroupListId,
        group: GroupNum,
        subject: SubjectId,
        period: PeriodId,
        min_students: u32,
    },
    GroupFilledByAscendingOrder {
        group_list: GroupListId,
        group: GroupNum,
    },
    StudentNotConcerned {
        student: StudentId,
        group_list: GroupListId,
    },
}

impl GroupListViolation {
    pub fn severity_level(&self) -> SeverityLevel {
        match self {
            GroupListViolation::StudentHasGroup { .. } => SeverityLevel::Structural,
            GroupListViolation::StudentsPerGroupMax { .. }
            | GroupListViolation::StudentsPerGroupForSubjectMax { .. } => SeverityLevel::Quality,
            GroupListViolation::StudentsPerGroupMin { .. }
            | GroupListViolation::StudentsPerGroupForSubjectMin { .. } => {
                SeverityLevel::Progressive
            }
            GroupListViolation::GroupFilledByAscendingOrder { .. }
            | GroupListViolation::StudentNotConcerned { .. } => SeverityLevel::Preference,
        }
    }

    pub fn group_list_id(&self) -> GroupListId {
        match self {
            GroupListViolation::StudentHasGroup { group_list, .. }
            | GroupListViolation::StudentsPerGroupMax { group_list, .. }
            | GroupListViolation::StudentsPerGroupForSubjectMax { group_list, .. }
            | GroupListViolation::StudentsPerGroupMin { group_list, .. }
            | GroupListViolation::StudentsPerGroupForSubjectMin { group_list, .. }
            | GroupListViolation::GroupFilledByAscendingOrder { group_list, .. }
            | GroupListViolation::StudentNotConcerned { group_list, .. } => *group_list,
        }
    }

    pub fn recommends_recompute(&self) -> bool {
        match self {
            GroupListViolation::StudentHasGroup { .. }
            | GroupListViolation::StudentsPerGroupMax { .. }
            | GroupListViolation::StudentsPerGroupForSubjectMax { .. }
            | GroupListViolation::StudentsPerGroupMin { .. }
            | GroupListViolation::StudentsPerGroupForSubjectMin { .. } => true,
            GroupListViolation::GroupFilledByAscendingOrder { .. }
            | GroupListViolation::StudentNotConcerned { .. } => false,
        }
    }

    pub fn user_readable(&self, env: &Parameters) -> String {
        ConstraintDesc::from(self.clone()).user_readable(env)
    }
}

impl From<GroupListViolation> for ConstraintDesc {
    fn from(violation: GroupListViolation) -> Self {
        match violation {
            GroupListViolation::StudentHasGroup {
                student,
                group_list,
            } => ConstraintDesc::Level1(StructuralConstraint::StudentHasGroup {
                student,
                group_list,
            }),
            GroupListViolation::StudentsPerGroupMax {
                group_list,
                group,
                max_students,
            } => ConstraintDesc::Level2(QualityConstraint::StudentsPerGroupMax {
                group_list,
                group,
                max_students,
            }),
            GroupListViolation::StudentsPerGroupForSubjectMax {
                group_list,
                group,
                subject,
                period,
                max_students,
            } => ConstraintDesc::Level2(QualityConstraint::StudentsPerGroupForSubjectMax {
                group_list,
                group,
                subject,
                period,
                max_students,
            }),
            GroupListViolation::StudentsPerGroupMin {
                group_list,
                group,
                min_students,
            } => ConstraintDesc::Level3(ProgressiveConstraint::StudentsPerGroupMin {
                group_list,
                group,
                min_students,
            }),
            GroupListViolation::StudentsPerGroupForSubjectMin {
                group_list,
                group,
                subject,
                period,
                min_students,
            } => ConstraintDesc::Level3(ProgressiveConstraint::StudentsPerGroupForSubjectMin {
                group_list,
                group,
                subject,
                period,
                min_students,
            }),
            GroupListViolation::GroupFilledByAscendingOrder { group_list, group } => {
                ConstraintDesc::Level4(PreferenceConstraint::GroupFilledByAscendingOrder {
                    group_list,
                    group,
                })
            }
            GroupListViolation::StudentNotConcerned {
                student,
                group_list,
            } => ConstraintDesc::Level4(PreferenceConstraint::StudentNotConcernedByGroupList {
                student,
                group_list,
            }),
        }
    }
}

pub fn check_group_list(
    params: &Parameters,
    colloscope: &Colloscope,
    group_list: GroupListId,
) -> Vec<GroupListViolation> {
    if !params.group_lists.group_list_map.contains(&group_list) {
        return Vec::new();
    }
    let core = GroupListsCore::new(params, Some(group_list));
    let mut base_values = vec![0; core.eval.num_base_vars()];
    let mut scratch = core.eval.new_scratch();
    core.check_all_violations(colloscope, &mut base_values, &mut scratch)
}

pub fn check_group_lists(params: &Parameters, colloscope: &Colloscope) -> Vec<GroupListViolation> {
    let core = GroupListsCore::new(params, None);
    let mut base_values = vec![0; core.eval.num_base_vars()];
    let mut scratch = core.eval.new_scratch();
    core.check_all_violations(colloscope, &mut base_values, &mut scratch)
}

pub fn merge_minimal_blame<C>(
    ilp_blame: MinimalBlame<&C>,
    group_list_violations: impl IntoIterator<Item = GroupListViolation>,
) -> MinimalBlame<C>
where
    C: ViolationImplication + Hash + Eq + Clone + From<GroupListViolation>,
{
    let mut merged = MinimalBlame::new();
    for desc in ilp_blame.iter() {
        merged.push((*desc).clone());
    }
    for violation in group_list_violations {
        merged.push(C::from(violation));
    }
    merged
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet, HashSet};
    use std::num::NonZeroU32;

    use collomatique_state::{AppState, traits::Manager};
    use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
    use collomatique_state_colloscopes::ids::Id;
    use collomatique_state_colloscopes::students::Student;
    use collomatique_state_colloscopes::{
        AssignmentOp, Data, GroupListOp, NewId, NonEmptyRangeInclusive, Op, PeriodOp, StudentOp,
        Subject, SubjectInterrogationParameters, SubjectOp, SubjectParameters, SubjectPeriodicity,
    };
    use collomatique_time::NonZeroMinutes;

    use super::*;
    use crate::evaluator::{ColloscopeEvaluator, constraint_desc_to_group_list_violation};

    fn nz(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).unwrap()
    }

    #[test]
    fn group_list_violation_round_trip_with_constraint_desc() {
        let student = unsafe { StudentId::new(1) };
        let group_list = unsafe { GroupListId::new(2) };
        let subject = unsafe { SubjectId::new(3) };
        let period = unsafe { PeriodId::new(4) };
        let group = GroupNum::new_for_test(group_list, 0);

        let all_variants = [
            GroupListViolation::StudentHasGroup {
                student,
                group_list,
            },
            GroupListViolation::StudentsPerGroupMax {
                group_list,
                group,
                max_students: 3,
            },
            GroupListViolation::StudentsPerGroupForSubjectMax {
                group_list,
                group,
                subject,
                period,
                max_students: 2,
            },
            GroupListViolation::StudentsPerGroupMin {
                group_list,
                group,
                min_students: 2,
            },
            GroupListViolation::StudentsPerGroupForSubjectMin {
                group_list,
                group,
                subject,
                period,
                min_students: 1,
            },
            GroupListViolation::GroupFilledByAscendingOrder { group_list, group },
            GroupListViolation::StudentNotConcerned {
                student,
                group_list,
            },
        ];

        for violation in all_variants {
            let desc = ConstraintDesc::from(violation.clone());
            assert_eq!(desc.severity_level(), violation.severity_level());
            assert_eq!(
                constraint_desc_to_group_list_violation(&desc),
                Some(violation.clone()),
                "round-trip failed for {violation:?}"
            );
        }

        let at_most_one: ConstraintDesc = StructuralConstraint::StudentInAtMostOneGroup {
            student,
            group_list,
        }
        .into();
        assert_eq!(constraint_desc_to_group_list_violation(&at_most_one), None);
    }

    #[test]
    fn check_group_list_unknown_id_and_empty_params() {
        let bogus_gl = unsafe { GroupListId::new(42_424) };
        let bogus_student = unsafe { StudentId::new(1) };

        let empty_params = Parameters::default();
        let mut colloscope = Colloscope::default();
        colloscope.set_group_list(bogus_gl, BTreeMap::from([(bogus_student, 0)]));

        assert!(check_group_list(&empty_params, &colloscope, bogus_gl).is_empty());
        assert!(check_group_lists(&empty_params, &colloscope).is_empty());

        let eval_empty = ColloscopeEvaluator::new(&empty_params);
        assert!(
            eval_empty
                .check_group_list_violations(&colloscope, bogus_gl)
                .is_empty()
        );
        assert!(
            eval_empty
                .check_group_lists_violations(&colloscope)
                .is_empty()
        );

        // Also verify with non-empty params containing a real group list alongside stale placements.
        let mut app: AppState<Data, String> = AppState::new(Data::new());
        let gl_real = match app
            .apply(
                Op::GroupList(GroupListOp::Add(GroupList::from_params(
                    GroupListParameters {
                        name: "Real".into(),
                        students_per_group: NonEmptyRangeInclusive::try_from(nz(1)..=nz(2))
                            .unwrap(),
                        group_names: vec![None, None],
                    },
                ))),
                "gl".into(),
            )
            .unwrap()
        {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("unexpected id {other:?}"),
        };
        let params = app.get_data().get_inner_data().params.clone();

        assert!(check_group_list(&params, &colloscope, bogus_gl).is_empty());
        assert!(check_group_lists(&params, &colloscope).is_empty());
        assert!(check_group_list(&params, &colloscope, gl_real).is_empty());
    }

    #[test]
    fn check_group_list_deterministic_and_deduplicated() {
        let mut app: AppState<Data, String> = AppState::new(Data::new());

        let p0 = match app
            .apply(Op::Period(PeriodOp::AddFront), "p0".into())
            .unwrap()
        {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("unexpected id {other:?}"),
        };

        let mut students = Vec::new();
        for _ in 0..5 {
            let s = match app
                .apply(Op::Student(StudentOp::Add(Student::default())), "s".into())
                .unwrap()
            {
                Some(NewId::StudentId(id)) => id,
                other => panic!("unexpected id {other:?}"),
            };
            students.push(s);
        }

        let make_subj = |name: &str, min_s: u32, max_s: u32| Subject {
            parameters: SubjectParameters {
                name: name.into(),
                interrogation_parameters: Some(SubjectInterrogationParameters {
                    students_per_group: NonEmptyRangeInclusive::try_from(nz(min_s)..=nz(max_s))
                        .unwrap(),
                    groups_per_interrogation: NonEmptyRangeInclusive::try_from(nz(1)..=nz(1))
                        .unwrap(),
                    duration: NonZeroMinutes::new(60).unwrap(),
                    take_duration_into_account: true,
                    periodicity: SubjectPeriodicity::ExactlyPeriodic {
                        periodicity_in_weeks: nz(1),
                    },
                }),
            },
            excluded_periods: BTreeSet::new(),
            week_pattern: None,
        };

        let subj_a = match app
            .apply(
                Op::Subject(SubjectOp::AddAfter(None, make_subj("A", 2, 2))),
                "subj_a".into(),
            )
            .unwrap()
        {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("unexpected id {other:?}"),
        };
        let subj_b = match app
            .apply(
                Op::Subject(SubjectOp::AddAfter(Some(subj_a), make_subj("B", 2, 2))),
                "subj_b".into(),
            )
            .unwrap()
        {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("unexpected id {other:?}"),
        };

        let make_gl = |name: &str| {
            GroupList::from_params(GroupListParameters {
                name: name.into(),
                students_per_group: NonEmptyRangeInclusive::try_from(nz(2)..=nz(2)).unwrap(),
                group_names: vec![None; 3],
            })
        };
        let gl_a = match app
            .apply(Op::GroupList(GroupListOp::Add(make_gl("A"))), "gl_a".into())
            .unwrap()
        {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("unexpected id {other:?}"),
        };
        let gl_b = match app
            .apply(Op::GroupList(GroupListOp::Add(make_gl("B"))), "gl_b".into())
            .unwrap()
        {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("unexpected id {other:?}"),
        };

        // s0..s3 enrolled in subj_a & subj_b; s4 is not concerned by either list.
        let enrolled: BTreeSet<StudentId> = students[0..4].iter().copied().collect();
        app.apply(
            Op::Assignment(AssignmentOp::SetRow(p0, subj_a, enrolled.clone())),
            "assign a".into(),
        )
        .unwrap();
        app.apply(
            Op::Assignment(AssignmentOp::SetRow(p0, subj_b, enrolled)),
            "assign b".into(),
        )
        .unwrap();
        app.apply(
            Op::GroupList(GroupListOp::AssignToSubject(p0, subj_a, Some(gl_a))),
            "assoc a".into(),
        )
        .unwrap();
        app.apply(
            Op::GroupList(GroupListOp::AssignToSubject(p0, subj_b, Some(gl_b))),
            "assoc b".into(),
        )
        .unwrap();

        let params = app.get_data().get_inner_data().params.clone();

        // Trigger every violation family on both lists:
        // - s3 unplaced -> StudentHasGroup
        // - group 0 empty while group 1 has 3 students -> GroupFilledByAscendingOrder + Max (list & subject)
        // - group 2 empty; s4 placed -> StudentNotConcerned
        // And on gl_b: group 0 has 1 student (Min), group 2 has 3 students (Max + AscendingOrder on g1), s4 placed.
        let mut colloscope = Colloscope::default();
        colloscope.set_group_list(
            gl_a,
            BTreeMap::from([
                (students[0], 1),
                (students[1], 1),
                (students[2], 1),
                (students[4], 0),
            ]),
        );
        colloscope.set_group_list(
            gl_b,
            BTreeMap::from([
                (students[0], 0),
                (students[1], 2),
                (students[2], 2),
                (students[3], 2),
                (students[4], 1),
            ]),
        );

        let expected_a = check_group_list(&params, &colloscope, gl_a);
        let expected_b = check_group_list(&params, &colloscope, gl_b);
        let expected_all = check_group_lists(&params, &colloscope);

        assert!(!expected_a.is_empty());
        assert!(!expected_b.is_empty());
        assert_eq!(expected_all.len(), expected_a.len() + expected_b.len());

        // Deduplicated
        assert_eq!(
            expected_a.len(),
            expected_a.iter().collect::<HashSet<_>>().len(),
            "check_group_list(gl_a) returned duplicate violations"
        );
        assert_eq!(
            expected_b.len(),
            expected_b.iter().collect::<HashSet<_>>().len(),
            "check_group_list(gl_b) returned duplicate violations"
        );
        assert_eq!(
            expected_all.len(),
            expected_all.iter().collect::<HashSet<_>>().len(),
            "check_group_lists returned duplicate violations"
        );

        // Exact determinism across repeated calls and parity with ColloscopeEvaluator
        let evaluator = ColloscopeEvaluator::new(&params);
        for _ in 0..8 {
            assert_eq!(check_group_list(&params, &colloscope, gl_a), expected_a);
            assert_eq!(check_group_list(&params, &colloscope, gl_b), expected_b);
            assert_eq!(check_group_lists(&params, &colloscope), expected_all);
            assert_eq!(
                evaluator.check_group_list_violations(&colloscope, gl_a),
                expected_a
            );
            assert_eq!(
                evaluator.check_group_list_violations(&colloscope, gl_b),
                expected_b
            );
            assert_eq!(
                evaluator.check_group_lists_violations(&colloscope),
                expected_all
            );
        }
    }
}
