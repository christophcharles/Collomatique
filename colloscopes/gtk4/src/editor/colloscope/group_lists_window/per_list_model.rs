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
}

/// One group block in the per-group-list table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GroupBlock {
    pub group_index: u32,
    /// Short label shown in the `Groupe` column (custom name or `Groupe N`).
    pub label: String,
    /// Full label used in tooltips and popovers (`Groupe N : <name>` or `Groupe N`).
    pub full_label: String,
    /// Subtle count line (`Aucun élève`, `1 élève`, `N élèves`).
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
    pub is_prefilled: bool,
    pub has_assignments: bool,
    pub expected_min: u32,
    pub expected_max: u32,
    pub groups: Vec<GroupBlock>,
    pub unassigned: Vec<StudentEntry>,
    pub excluded_names: Vec<String>,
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
        let is_prefilled = group_list.is_prefilled();

        let palette = OverviewPalette::from_display_config(display_config);
        let excluded = group_list.filling().excluded_students();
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
            })
            .collect();
        all_students.sort_by(|a, b| {
            (&a.surname, &a.firstname, a.student_id).cmp(&(&b.surname, &b.firstname, b.student_id))
        });

        let mut by_group: BTreeMap<u32, Vec<StudentEntry>> = BTreeMap::new();
        let mut unassigned = Vec::new();
        let mut excluded_names = Vec::new();

        for entry in all_students {
            if !is_prefilled && excluded.contains(&entry.student_id) {
                excluded_names.push(entry.full_name);
                continue;
            }
            if let Some(&group_idx) = placements.get(&entry.student_id) {
                if (group_idx as usize) < group_names.len() {
                    by_group.entry(group_idx).or_default().push(entry);
                } else {
                    unassigned.push(entry);
                }
            } else {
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
            is_prefilled,
            has_assignments,
            expected_min,
            expected_max,
            groups,
            unassigned,
            excluded_names,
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

    pub fn excluded_footer_label(&self) -> Option<String> {
        match self.excluded_names.len() {
            0 => None,
            1 => Some("1 élève exclu".to_string()),
            n => Some(format!("{n} élèves exclus")),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use collomatique_state::InMemoryData;
    use collomatique_state_colloscopes::group_lists::{
        GroupList, GroupListFilling, GroupListParameters,
    };
    use collomatique_state_colloscopes::ids::{NewId, StudentId};
    use collomatique_state_colloscopes::students::Student;
    use collomatique_state_colloscopes::{
        ColloscopeOp, Data, GroupListOp, Op, PersonWithContact, StudentOp,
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

    #[test]
    fn partitions_students_into_groups_unassigned_and_excluded() {
        let mut data = Data::new();
        let st_zola = add_student(&mut data, "Zola", "Alice");
        let st_alpha = add_student(&mut data, "Alpha", "Bob");
        let st_beta = add_student(&mut data, "Beta", "Claire");
        let st_gamma = add_student(&mut data, "Gamma", "David");

        let gl = GroupList::new(
            GroupListParameters {
                name: "Allemand".into(),
                group_names: vec![
                    Some(NonEmptyString::new("Binôme A".into()).unwrap()),
                    None,
                    None,
                ],
                ..Default::default()
            },
            GroupListFilling::Automatic {
                excluded_students: BTreeSet::from([st_gamma]),
            },
        )
        .unwrap();
        let gl_id = match apply(&mut data, Op::GroupList(GroupListOp::Add(gl))) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };

        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetGroupList(
                gl_id,
                BTreeMap::from([(st_zola, 0), (st_alpha, 0)]),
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
        assert_eq!(model.groups.len(), 3);
        assert_eq!(model.groups[0].label, "Binôme A");
        assert_eq!(model.groups[0].full_label, "Groupe 1 : Binôme A");
        assert_eq!(model.groups[0].count_label, "2 élèves");
        assert_eq!(model.groups[0].students.len(), 2);
        // Sorted by surname: Alpha then Zola
        assert_eq!(model.groups[0].students[0].surname, "Alpha");
        assert_eq!(model.groups[0].students[1].surname, "Zola");

        // Empty groups stay visible
        assert_eq!(model.groups[1].label, "Groupe 2");
        assert_eq!(model.groups[1].count_label, "Vide");
        assert!(model.groups[1].students.is_empty());

        // Unassigned & excluded
        assert!(!model.is_prefilled);
        assert!(model.has_assignments);
        assert_eq!(model.unassigned.len(), 1);
        assert_eq!(model.unassigned[0].student_id, st_beta);
        assert_eq!(model.excluded_names, vec!["David Gamma"]);
    }

    #[test]
    fn builds_prefilled_list_with_unplaced_students_in_vessel() {
        use collomatique_state_colloscopes::group_lists::PrefilledGroup;

        let mut data = Data::new();
        let st_alpha = add_student(&mut data, "Alpha", "Bob");
        let st_beta = add_student(&mut data, "Beta", "Claire");

        let gl = GroupList::new(
            GroupListParameters {
                name: "Maths".into(),
                group_names: vec![None, None],
                ..Default::default()
            },
            GroupListFilling::Prefilled {
                groups: vec![
                    PrefilledGroup {
                        students: BTreeSet::from([st_alpha]),
                    },
                    PrefilledGroup {
                        students: BTreeSet::new(),
                    },
                ],
            },
        )
        .unwrap();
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

        assert!(model.is_prefilled);
        assert!(model.has_assignments);
        assert_eq!(model.groups.len(), 2);
        assert_eq!(model.groups[0].students.len(), 1);
        assert_eq!(model.groups[0].students[0].student_id, st_alpha);
        assert!(model.groups[1].students.is_empty());
        assert_eq!(model.unassigned.len(), 1);
        assert_eq!(model.unassigned[0].student_id, st_beta);
        assert!(model.excluded_names.is_empty());
    }

    #[test]
    fn has_assignments_is_false_when_all_groups_are_empty() {
        use collomatique_state_colloscopes::group_lists::PrefilledGroup;

        let mut data = Data::new();
        let _st = add_student(&mut data, "Alpha", "Bob");

        let auto_gl = GroupList::new(
            GroupListParameters {
                name: "Auto".into(),
                group_names: vec![None, None],
                ..Default::default()
            },
            GroupListFilling::Automatic {
                excluded_students: BTreeSet::new(),
            },
        )
        .unwrap();
        let auto_id = match apply(&mut data, Op::GroupList(GroupListOp::Add(auto_gl))) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };

        let prefilled_gl = GroupList::new(
            GroupListParameters {
                name: "Prefilled".into(),
                group_names: vec![None, None],
                ..Default::default()
            },
            GroupListFilling::Prefilled {
                groups: vec![
                    PrefilledGroup {
                        students: BTreeSet::new(),
                    },
                    PrefilledGroup {
                        students: BTreeSet::new(),
                    },
                ],
            },
        )
        .unwrap();
        let prefilled_id = match apply(&mut data, Op::GroupList(GroupListOp::Add(prefilled_gl))) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };

        let inner = data.get_inner_data();
        let auto_model = PerListModel::from_document(
            &inner.params,
            &inner.colloscope,
            &inner.display_config,
            auto_id,
        )
        .unwrap();
        let prefilled_model = PerListModel::from_document(
            &inner.params,
            &inner.colloscope,
            &inner.display_config,
            prefilled_id,
        )
        .unwrap();

        assert!(!auto_model.has_assignments);
        assert!(!prefilled_model.has_assignments);
    }
}
