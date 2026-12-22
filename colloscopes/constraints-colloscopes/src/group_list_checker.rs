use std::collections::{BTreeMap, BTreeSet};
use std::hash::Hash;

use collomatique_ilp_modeler::{MinimalBlame, ViolationImplication};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::ids::{GroupListId, PeriodId, StudentId, SubjectId};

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

fn check_group_list_with_associations(
    params: &Parameters,
    colloscope: &Colloscope,
    group_list: GroupListId,
    associations: &[(PeriodId, SubjectId)],
) -> Vec<GroupListViolation> {
    let Some(gl) = params.group_lists.group_list_map.get(&group_list) else {
        return Vec::new();
    };

    let mut concerned = BTreeSet::new();
    for &(period, subject) in associations {
        if let Some(enrolled) = params.assignments.students(period, subject) {
            concerned.extend(enrolled.iter().copied());
        }
    }

    let groups: Vec<GroupNum> = GroupNum::enumerate(params, group_list).collect();
    let group_count = groups.len();
    let placements = colloscope.group_list(group_list);

    let mut violations = Vec::new();

    // 1. Every concerned student must sit in a valid group of this list.
    for &student in &concerned {
        let has_valid_group = placements
            .and_then(|p| p.get(&student))
            .is_some_and(|&g| (g as usize) < group_count);
        if !has_valid_group {
            violations.push(GroupListViolation::StudentHasGroup {
                student,
                group_list,
            });
        }
    }

    // 2. Count concerned students per group; flag non-concerned placed students.
    let mut concerned_counts = vec![0u32; group_count];
    if let Some(placements) = placements {
        for (&student, &g) in placements {
            if !concerned.contains(&student) {
                violations.push(GroupListViolation::StudentNotConcerned {
                    student,
                    group_list,
                });
            } else if (g as usize) < group_count {
                concerned_counts[g as usize] += 1;
            }
        }
    }

    // 3. Per-group min/max student counts (counting only concerned students S(L)).
    let min_students = gl.params().students_per_group.start().get();
    let max_students = gl.params().students_per_group.end().get();
    for &group in &groups {
        let count = concerned_counts[group.index()];
        if count > 0 && count < min_students {
            violations.push(GroupListViolation::StudentsPerGroupMin {
                group_list,
                group,
                min_students,
            });
        }
        if count > max_students {
            violations.push(GroupListViolation::StudentsPerGroupMax {
                group_list,
                group,
                max_students,
            });
        }
    }

    // 4. Per-(period, subject) min/max student counts for every associated subject.
    for &(period, subject) in associations {
        let Some(interrog_params) = params
            .subjects
            .find_subject(subject)
            .and_then(|s| s.parameters.interrogation_parameters.as_ref())
        else {
            continue;
        };
        let subj_min = interrog_params.students_per_group.start().get();
        let subj_max = interrog_params.students_per_group.end().get();

        let mut subject_counts = vec![0u32; group_count];
        if let (Some(enrolled), Some(placements)) =
            (params.assignments.students(period, subject), placements)
        {
            for &student in enrolled {
                if let Some(&g) = placements.get(&student)
                    && (g as usize) < group_count
                {
                    subject_counts[g as usize] += 1;
                }
            }
        }

        for &group in &groups {
            let count = subject_counts[group.index()];
            if count > 0 && count < subj_min {
                violations.push(GroupListViolation::StudentsPerGroupForSubjectMin {
                    group_list,
                    group,
                    subject,
                    period,
                    min_students: subj_min,
                });
            }
            if count > subj_max {
                violations.push(GroupListViolation::StudentsPerGroupForSubjectMax {
                    group_list,
                    group,
                    subject,
                    period,
                    max_students: subj_max,
                });
            }
        }
    }

    // 5. Groups filled by ascending order (counting only concerned students S(L)).
    if groups.len() >= 2 {
        for &group in &groups[..groups.len() - 1] {
            if concerned_counts[group.index()] == 0 && concerned_counts[group.index() + 1] > 0 {
                violations
                    .push(GroupListViolation::GroupFilledByAscendingOrder { group_list, group });
            }
        }
    }

    violations
}

pub fn check_group_list(
    params: &Parameters,
    colloscope: &Colloscope,
    group_list: GroupListId,
) -> Vec<GroupListViolation> {
    if !params.group_lists.group_list_map.contains(&group_list) {
        return Vec::new();
    }
    let associations: Vec<(PeriodId, SubjectId)> = params
        .group_lists
        .subjects_associations
        .iter()
        .filter(|&(_, &gl_id)| gl_id == group_list)
        .map(|(pair, _)| pair)
        .collect();
    check_group_list_with_associations(params, colloscope, group_list, &associations)
}

pub fn check_group_lists(params: &Parameters, colloscope: &Colloscope) -> Vec<GroupListViolation> {
    let mut associations_by_list: BTreeMap<GroupListId, Vec<(PeriodId, SubjectId)>> =
        BTreeMap::new();
    for (pair, &gl_id) in params.group_lists.subjects_associations.iter() {
        associations_by_list.entry(gl_id).or_default().push(pair);
    }

    let mut violations = Vec::new();
    for group_list in params.group_lists.group_list_map.keys() {
        let assocs = associations_by_list
            .get(&group_list)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        violations.extend(check_group_list_with_associations(
            params, colloscope, group_list, assocs,
        ));
    }
    violations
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
