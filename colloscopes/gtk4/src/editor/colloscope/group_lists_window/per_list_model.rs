use std::collections::BTreeMap;

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::display_config::DisplayConfig;
use collomatique_state_colloscopes::{GroupListId, StudentId};

use super::super::colloscope_display::Rgb;
use super::overview_model::{
    OverviewPalette, format_group_full_label, format_group_short_label, group_list_placements,
};

/// One student displayed either inside a group or in the floating "Sans groupe" vessel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StudentEntry {
    pub student_id: StudentId,
    pub surname: String,
    pub firstname: String,
    pub full_name: String,
    /// Whether the student belongs to S(L) (enrolled in at least one associated subject).
    pub is_concerned: bool,
}

/// One group block in the per-group-list table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GroupBlock {
    pub group_index: u32,
    /// Short label shown in the `Groupe` column (custom name or `Groupe N`).
    pub label: String,
    /// Full label used in tooltips and popovers (`Groupe N : <name>` or `Groupe N`).
    pub full_label: String,
    /// Subtle count line (`Vide`, `1 élève`, `N élèves`).
    pub count_label: String,
    pub row_bg: Rgb,
    pub students: Vec<StudentEntry>,
}

impl GroupBlock {
    pub fn header_tooltip(&self, expected_min: u32, expected_max: u32) -> String {
        let range = if expected_min == expected_max {
            format!("{expected_min}")
        } else {
            format!("{expected_min} à {expected_max}")
        };
        format!(
            "{}\n{} (attendu : {range})\nCliquer pour choisir les élèves de ce groupe",
            self.full_label, self.count_label
        )
    }
}

/// Pure data snapshot powering the per-group-list canvas.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PerListModel {
    pub palette: OverviewPalette,
    pub group_list_id: Option<GroupListId>,
    pub list_name: String,
    pub is_associated: bool,
    pub concerned_count: usize,
    pub has_assignments: bool,
    pub expected_min: u32,
    pub expected_max: u32,
    pub groups: Vec<GroupBlock>,
    pub unassigned: Vec<StudentEntry>,
}

/// Drop target for dragging a student inside the per-group-list canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DropTarget {
    Group(u32),
    Unassigned,
}

impl PerListModel {
    pub fn from_document(
        params: &Parameters,
        colloscope: &Colloscope,
        display_config: &DisplayConfig,
        group_list_id: GroupListId,
    ) -> Option<Self> {
        let group_list = params.group_lists.group_list_map.get(&group_list_id)?;

        let palette = OverviewPalette::from_display_config(display_config);
        let is_associated = params
            .group_lists
            .subjects_associations
            .iter()
            .any(|(_, &gl_id)| gl_id == group_list_id);
        let concerned = params.concerned_students_for_group_list(group_list_id);
        let concerned_count = concerned.len();
        let placements = group_list_placements(params, colloscope, group_list_id);
        let group_names = &group_list.params().group_names;
        let expected_min = group_list.params().students_per_group.start().get();
        let expected_max = group_list.params().students_per_group.end().get();

        // Collect all students sorted by (surname, firstname, id).
        let mut all_students: Vec<StudentEntry> = params
            .students
            .student_map
            .iter()
            .map(|(id, st)| StudentEntry {
                student_id: id,
                surname: st.desc.surname.clone(),
                firstname: st.desc.firstname.clone(),
                full_name: format!("{} {}", st.desc.firstname, st.desc.surname),
                is_concerned: concerned.contains(&id),
            })
            .collect();
        all_students.sort_by(|a, b| {
            (&a.surname, &a.firstname, a.student_id).cmp(&(&b.surname, &b.firstname, b.student_id))
        });

        let mut by_group: BTreeMap<u32, Vec<StudentEntry>> = BTreeMap::new();
        let mut unassigned = Vec::new();

        for entry in all_students {
            if let Some(&group_idx) = placements.get(&entry.student_id)
                && (group_idx as usize) < group_names.len()
            {
                by_group.entry(group_idx).or_default().push(entry);
            } else if entry.is_concerned {
                unassigned.push(entry);
            }
        }

        let mut groups = Vec::with_capacity(group_names.len());
        for group_index in 0..group_names.len() as u32 {
            let students = by_group.remove(&group_index).unwrap_or_default();
            let count_label = match students.len() {
                0 => "Vide".to_string(),
                1 => "1 élève".to_string(),
                n => format!("{n} élèves"),
            };
            let label = match group_names
                .get(group_index as usize)
                .and_then(|n| n.as_ref())
            {
                Some(_) => format_group_short_label(group_names, group_index),
                None => format!("Groupe {}", group_index + 1),
            };
            let full_label = format_group_full_label(group_names, group_index);
            let row_bg = if group_index % 2 == 0 {
                palette.stripe
            } else {
                palette.background
            };
            groups.push(GroupBlock {
                group_index,
                label,
                full_label,
                count_label,
                row_bg,
                students,
            });
        }

        let has_assignments = groups.iter().any(|g| !g.students.is_empty());

        Some(PerListModel {
            palette,
            group_list_id: Some(group_list_id),
            list_name: group_list.params().name.clone(),
            is_associated,
            concerned_count,
            has_assignments,
            expected_min,
            expected_max,
            groups,
            unassigned,
        })
    }

    pub fn student_group(&self, student_id: StudentId) -> Option<u32> {
        self.groups.iter().find_map(|g| {
            g.students
                .iter()
                .any(|s| s.student_id == student_id)
                .then_some(g.group_index)
        })
    }

    pub fn find_student_entry(&self, student_id: StudentId) -> Option<&StudentEntry> {
        self.groups
            .iter()
            .flat_map(|g| g.students.iter())
            .chain(self.unassigned.iter())
            .find(|s| s.student_id == student_id)
    }

    pub fn unassigned_header_label(&self) -> String {
        match self.unassigned.len() {
            0 => "Sans groupe".to_string(),
            n => format!("Sans groupe ({n})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use collomatique_state::InMemoryData;
    use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
    use collomatique_state_colloscopes::ids::{NewId, PeriodId, StudentId, SubjectId};
    use collomatique_state_colloscopes::students::Student;
    use collomatique_state_colloscopes::subjects::{
        Subject, SubjectInterrogationParameters, SubjectParameters,
    };
    use collomatique_state_colloscopes::{
        AssignmentOp, ColloscopeOp, Data, GroupListOp, Op, PeriodOp, PersonWithContact, StudentOp,
        SubjectOp,
    };
    use non_empty_string::NonEmptyString;

    use super::*;

    fn apply(data: &mut Data, op: Op) -> Option<NewId> {
        let (annotated, new_id) = data.annotate(op);
        data.apply(&annotated).unwrap();
        new_id
    }

    fn add_student(data: &mut Data, surname: &str, firstname: &str) -> StudentId {
        match apply(
            data,
            Op::Student(StudentOp::Add(Student {
                desc: PersonWithContact {
                    surname: surname.into(),
                    firstname: firstname.into(),
                    tel: None,
                    email: None,
                },
                excluded_periods: BTreeSet::new(),
            })),
        ) {
            Some(NewId::StudentId(id)) => id,
            other => panic!("expected StudentId, got {other:?}"),
        }
    }

    fn add_period(data: &mut Data) -> PeriodId {
        match apply(data, Op::Period(PeriodOp::AddFront)) {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        }
    }

    fn add_subject(data: &mut Data, name: &str) -> SubjectId {
        match apply(
            data,
            Op::Subject(SubjectOp::AddAfter(
                None,
                Subject {
                    parameters: SubjectParameters {
                        name: name.into(),
                        interrogation_parameters: Some(SubjectInterrogationParameters::default()),
                    },
                    excluded_periods: BTreeSet::new(),
                    week_pattern: None,
                },
            )),
        ) {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        }
    }

    #[test]
    fn partitions_concerned_unassigned_misplaced_and_omits_unplaced_non_concerned() {
        let mut data = Data::new();
        let period = add_period(&mut data);
        let subj = add_subject(&mut data, "Allemand");

        let st_zola = add_student(&mut data, "Zola", "Alice");
        let st_alpha = add_student(&mut data, "Alpha", "Bob");
        let st_beta = add_student(&mut data, "Beta", "Claire");
        let st_gamma = add_student(&mut data, "Gamma", "David");
        let st_delta = add_student(&mut data, "Delta", "Eva");

        // Enrolled in Allemand: Alpha, Beta, Zola. Gamma and Delta are NOT enrolled.
        apply(
            &mut data,
            Op::Assignment(AssignmentOp::SetRow(
                period,
                subj,
                BTreeSet::from([st_alpha, st_beta, st_zola]),
            )),
        );

        let gl = GroupList::from_params(GroupListParameters {
            name: "Allemand".into(),
            group_names: vec![
                Some(NonEmptyString::new("Binôme A".into()).unwrap()),
                None,
                None,
            ],
            ..Default::default()
        });
        let gl_id = match apply(&mut data, Op::GroupList(GroupListOp::Add(gl))) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(period, subj, Some(gl_id))),
        );

        // Place Alpha, Zola (concerned) and Delta (not concerned!) in group 0.
        // Beta (concerned) is unplaced; Gamma (not concerned) is unplaced.
        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetGroupList(
                gl_id,
                BTreeMap::from([(st_zola, 0), (st_alpha, 0), (st_delta, 0)]),
            )),
        );

        let inner = data.get_inner_data();
        let model = PerListModel::from_document(
            &inner.params,
            &inner.colloscope,
            &inner.display_config,
            gl_id,
        )
        .unwrap();

        assert_eq!(model.list_name, "Allemand");
        assert!(model.is_associated);
        assert_eq!(model.concerned_count, 3);
        assert!(model.has_assignments);
        assert_eq!(model.groups.len(), 3);
        assert_eq!(model.groups[0].label, "Binôme A");
        assert_eq!(model.groups[0].full_label, "Groupe 1 : Binôme A");
        assert_eq!(model.groups[0].count_label, "3 élèves");
        assert_eq!(model.groups[0].students.len(), 3);
        // Sorted by surname: Alpha (concerned), Delta (not concerned), Zola (concerned)
        assert_eq!(model.groups[0].students[0].surname, "Alpha");
        assert!(model.groups[0].students[0].is_concerned);
        assert_eq!(model.groups[0].students[1].surname, "Delta");
        assert!(!model.groups[0].students[1].is_concerned);
        assert_eq!(model.groups[0].students[2].surname, "Zola");
        assert!(model.groups[0].students[2].is_concerned);

        // Empty groups stay visible
        assert_eq!(model.groups[1].label, "Groupe 2");
        assert_eq!(model.groups[1].count_label, "Vide");
        assert!(model.groups[1].students.is_empty());

        // Only Beta is in unassigned; Gamma (not concerned, unplaced) is omitted.
        assert_eq!(model.unassigned.len(), 1);
        assert_eq!(model.unassigned[0].student_id, st_beta);
        assert!(model.unassigned[0].is_concerned);
        assert!(model.find_student_entry(st_gamma).is_none());
    }

    #[test]
    fn unassociated_list_has_empty_unassigned_and_keeps_placed_students_visible() {
        let mut data = Data::new();
        let st_alpha = add_student(&mut data, "Alpha", "Bob");
        let _st_beta = add_student(&mut data, "Beta", "Claire");

        let gl = GroupList::from_params(GroupListParameters {
            name: "Maths".into(),
            group_names: vec![None, None],
            ..Default::default()
        });
        let gl_id = match apply(&mut data, Op::GroupList(GroupListOp::Add(gl))) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };
        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetGroupList(
                gl_id,
                BTreeMap::from([(st_alpha, 0)]),
            )),
        );

        let inner = data.get_inner_data();
        let model = PerListModel::from_document(
            &inner.params,
            &inner.colloscope,
            &inner.display_config,
            gl_id,
        )
        .unwrap();

        assert!(!model.is_associated);
        assert_eq!(model.concerned_count, 0);
        assert!(model.has_assignments);
        assert_eq!(model.groups.len(), 2);
        assert_eq!(model.groups[0].students.len(), 1);
        assert_eq!(model.groups[0].students[0].student_id, st_alpha);
        assert!(!model.groups[0].students[0].is_concerned);
        assert!(model.groups[1].students.is_empty());
        assert!(model.unassigned.is_empty());
    }

    #[test]
    fn has_assignments_is_false_when_all_groups_are_empty() {
        let mut data = Data::new();
        let _st = add_student(&mut data, "Alpha", "Bob");

        let gl = GroupList::from_params(GroupListParameters {
            name: "Vide".into(),
            group_names: vec![None, None],
            ..Default::default()
        });
        let gl_id = match apply(&mut data, Op::GroupList(GroupListOp::Add(gl))) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };

        let inner = data.get_inner_data();
        let model = PerListModel::from_document(
            &inner.params,
            &inner.colloscope,
            &inner.display_config,
            gl_id,
        )
        .unwrap();

        assert!(!model.has_assignments);
    }
}
