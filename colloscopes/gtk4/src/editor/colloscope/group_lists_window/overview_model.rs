use std::collections::BTreeMap;

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::display_config::DisplayConfig;
use collomatique_state_colloscopes::{GroupListId, StudentId};

use super::super::colloscope_display::Rgb;

/// Color palette for the groups overview canvas, derived from [`DisplayConfig`]
/// so it stays visually consistent with both the colloscope grid and the XLSX export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OverviewPalette {
    pub background: Rgb,
    pub stripe: Rgb,
    pub header_bg: Rgb,
    pub border_light: Rgb,
    pub border_strong: Rgb,
    pub accent: Rgb,
}

impl OverviewPalette {
    pub fn from_display_config(config: &DisplayConfig) -> Self {
        let palette = &config.palette;
        let background = Rgb::from_color(palette.background_color);
        let stripe = if palette.stripes_color_enabled {
            Rgb::from_color(palette.stripes_color)
        } else {
            background
        };

        let contrast_target = if background.is_dark() {
            Rgb::new(255, 255, 255)
        } else {
            Rgb::new(20, 24, 36)
        };

        let header_bg = background.blend(contrast_target, 0.045);
        let border_light = background.blend(contrast_target, 0.16);
        let border_strong = background.blend(contrast_target, 0.36);

        Self {
            background,
            stripe,
            header_bg,
            border_light,
            border_strong,
            accent: Rgb::new(53, 132, 228),
        }
    }
}

impl Default for OverviewPalette {
    fn default() -> Self {
        Self::from_display_config(&DisplayConfig::default())
    }
}

/// Visual state of a single `(student, group_list)` cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OverviewCellState {
    /// Student is excluded from this automatic group list.
    Excluded,
    /// Student is eligible and currently has no assigned group.
    Unassigned,
    /// Student is assigned to a group in this list.
    Assigned {
        group_index: u32,
        /// Short label displayed inside the cell (custom name or 1-based number).
        label: String,
        /// Full label used in tooltips (e.g. `Groupe 2 : Binôme A` or `Groupe 2`).
        full_label: String,
        /// Other students currently assigned to the same group (sorted by surname, firstname).
        other_members: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OverviewCell {
    pub student_id: StudentId,
    pub group_list_id: GroupListId,
    pub state: OverviewCellState,
}

impl OverviewCell {
    pub fn is_clickable(&self) -> bool {
        !matches!(self.state, OverviewCellState::Excluded)
    }

    pub fn text(&self) -> &str {
        match &self.state {
            OverviewCellState::Assigned { label, .. } => label,
            OverviewCellState::Unassigned | OverviewCellState::Excluded => "",
        }
    }

    pub fn tooltip(&self, student_full_name: &str, group_list_name: &str) -> String {
        let header = format!("{student_full_name} · {group_list_name}");
        match &self.state {
            OverviewCellState::Excluded => {
                format!("{header}\nÉlève exclu de cette liste de groupes")
            }
            OverviewCellState::Unassigned => {
                format!("{header}\nAucun groupe affecté\nCliquer pour choisir un groupe")
            }
            OverviewCellState::Assigned {
                full_label,
                other_members,
                ..
            } => {
                let peers = if other_members.is_empty() {
                    "Aucun autre élève".to_string()
                } else {
                    format!("Avec : {}", other_members.join(", "))
                };
                format!("{header}\n{full_label}\n{peers}\nCliquer pour modifier")
            }
        }
    }
}

/// One column in the overview grid (one automatic group list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OverviewColumn {
    pub group_list_id: GroupListId,
    pub name: String,
    pub status_label: String,
    pub unassigned_count: usize,
    pub group_count: usize,
    /// All cell display labels used in this column (used to size the column width).
    pub group_short_labels: Vec<String>,
}

impl OverviewColumn {
    pub fn header_tooltip(&self) -> String {
        let groups_str = match self.group_count {
            0 => "aucun groupe".to_string(),
            1 => "1 groupe".to_string(),
            n => format!("{n} groupes"),
        };
        format!("{}\n{} · {}", self.name, self.status_label, groups_str)
    }
}

/// One row in the overview grid (one student).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OverviewRow {
    pub student_id: StudentId,
    pub surname: String,
    pub firstname: String,
    pub full_name: String,
    pub row_bg: Rgb,
    pub cells: Vec<OverviewCell>,
}

/// Pure data snapshot powering the groups overview grid canvas.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OverviewModel {
    pub palette: OverviewPalette,
    pub columns: Vec<OverviewColumn>,
    pub rows: Vec<OverviewRow>,
}

/// Format the short display label for a group inside a grid cell,
/// matching the XLSX export (`custom name` if set, else `1`-based index).
pub(crate) fn format_group_short_label(
    group_names: &[Option<non_empty_string::NonEmptyString>],
    group_index: u32,
) -> String {
    match group_names
        .get(group_index as usize)
        .and_then(|n| n.as_ref())
    {
        Some(name) => name.to_string(),
        None => (group_index + 1).to_string(),
    }
}

/// Format the full display title for a group inside popovers and tooltips.
pub(crate) fn format_group_full_label(
    group_names: &[Option<non_empty_string::NonEmptyString>],
    group_index: u32,
) -> String {
    match group_names
        .get(group_index as usize)
        .and_then(|n| n.as_ref())
    {
        Some(name) => format!("Groupe {} : {}", group_index + 1, name),
        None => format!("Groupe {}", group_index + 1),
    }
}

impl OverviewModel {
    pub fn from_document(
        params: &Parameters,
        colloscope: &Colloscope,
        display_config: &DisplayConfig,
    ) -> Self {
        let palette = OverviewPalette::from_display_config(display_config);

        // 1. Collect students sorted by (surname, firstname, id).
        let mut students: Vec<(StudentId, String, String)> = params
            .students
            .student_map
            .iter()
            .map(|(id, st)| (id, st.desc.surname.clone(), st.desc.firstname.clone()))
            .collect();
        students.sort_by(|a, b| (&a.1, &a.2, a.0).cmp(&(&b.1, &b.2, b.0)));

        let total_student_count = students.len();

        // 2. Collect automatic group lists sorted by (name, id).
        let mut auto_lists: Vec<(
            GroupListId,
            &collomatique_state_colloscopes::group_lists::GroupList,
        )> = params
            .group_lists
            .group_list_map
            .iter()
            .filter(|(_id, gl)| !gl.is_prefilled())
            .collect();
        auto_lists.sort_by(|(id_a, gl_a), (id_b, gl_b)| {
            (&gl_a.params().name, *id_a).cmp(&(&gl_b.params().name, *id_b))
        });

        // Precompute members per (col_idx, group_index) in student sort order for fast tooltip lookup.
        let mut members_per_col_group: Vec<BTreeMap<u32, Vec<(StudentId, String)>>> =
            Vec::with_capacity(auto_lists.len());
        let mut columns = Vec::with_capacity(auto_lists.len());

        for &(gl_id, gl) in &auto_lists {
            let excluded = gl.filling().excluded_students();
            let placements = colloscope.group_list(gl_id);
            let assigned_count = placements.map_or(0, |m| m.len());
            let eligible_count = total_student_count.saturating_sub(excluded.len());
            let unassigned_count = eligible_count.saturating_sub(assigned_count);

            let status_label = match unassigned_count {
                0 => "Complet".to_string(),
                1 => "1 sans groupe".to_string(),
                n => format!("{n} sans groupe"),
            };

            let group_names = &gl.params().group_names;
            let group_short_labels: Vec<String> = (0..group_names.len() as u32)
                .map(|idx| format_group_short_label(group_names, idx))
                .collect();

            let mut by_group: BTreeMap<u32, Vec<(StudentId, String)>> = BTreeMap::new();
            if let Some(map) = placements {
                for &(student_id, ref surname, ref firstname) in &students {
                    if let Some(&group_idx) = map.get(&student_id) {
                        by_group
                            .entry(group_idx)
                            .or_default()
                            .push((student_id, format!("{firstname} {surname}")));
                    }
                }
            }
            members_per_col_group.push(by_group);

            columns.push(OverviewColumn {
                group_list_id: gl_id,
                name: gl.params().name.clone(),
                status_label,
                unassigned_count,
                group_count: group_names.len(),
                group_short_labels,
            });
        }

        // 3. Build rows.
        let mut rows = Vec::with_capacity(students.len());
        for (row_idx, (student_id, surname, firstname)) in students.into_iter().enumerate() {
            let row_bg = if row_idx % 2 == 0 {
                palette.stripe
            } else {
                palette.background
            };
            let full_name = format!("{firstname} {surname}");

            let mut cells = Vec::with_capacity(auto_lists.len());
            for (col_idx, &(gl_id, gl)) in auto_lists.iter().enumerate() {
                let state = if gl.filling().excluded_students().contains(&student_id) {
                    OverviewCellState::Excluded
                } else if let Some(&group_index) = colloscope
                    .group_list(gl_id)
                    .and_then(|map| map.get(&student_id))
                {
                    let group_names = &gl.params().group_names;
                    let label = format_group_short_label(group_names, group_index);
                    let full_label = format_group_full_label(group_names, group_index);
                    let other_members = members_per_col_group[col_idx]
                        .get(&group_index)
                        .map(|members| {
                            members
                                .iter()
                                .filter(|(id, _)| *id != student_id)
                                .map(|(_, name)| name.clone())
                                .collect()
                        })
                        .unwrap_or_default();
                    OverviewCellState::Assigned {
                        group_index,
                        label,
                        full_label,
                        other_members,
                    }
                } else {
                    OverviewCellState::Unassigned
                };

                cells.push(OverviewCell {
                    student_id,
                    group_list_id: gl_id,
                    state,
                });
            }

            rows.push(OverviewRow {
                student_id,
                surname,
                firstname,
                full_name,
                row_bg,
                cells,
            });
        }

        OverviewModel {
            palette,
            columns,
            rows,
        }
    }

    pub fn find_cell(
        &self,
        student_id: StudentId,
        group_list_id: GroupListId,
    ) -> Option<(usize, usize)> {
        let row = self.rows.iter().position(|r| r.student_id == student_id)?;
        let col = self
            .columns
            .iter()
            .position(|c| c.group_list_id == group_list_id)?;
        Some((row, col))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use collomatique_state::InMemoryData;
    use collomatique_state_colloscopes::group_lists::{
        GroupList, GroupListFilling, GroupListParameters, PrefilledGroup,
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
        data.apply(&annotated)
            .unwrap_or_else(|e| panic!("test setup op failed: {e}"));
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
    fn builds_auto_lists_only_with_assigned_unassigned_and_excluded_states() {
        let mut data = Data::new();
        let st_zola = add_student(&mut data, "Zola", "Alice");
        let st_alpha = add_student(&mut data, "Alpha", "Bob");
        let st_beta = add_student(&mut data, "Beta", "Claire");

        // Prefilled list must be ignored in step 1.
        let prefilled = GroupList::new(
            GroupListParameters {
                name: "AA Prefilled".into(),
                group_names: vec![None],
                ..Default::default()
            },
            GroupListFilling::Prefilled {
                groups: vec![PrefilledGroup {
                    students: BTreeSet::from([st_alpha]),
                }],
            },
        )
        .unwrap();
        apply(&mut data, Op::GroupList(GroupListOp::Add(prefilled)));

        // Two automatic lists (inserted out of alphabetical order).
        let auto_phys = GroupList::new(
            GroupListParameters {
                name: "Physique".into(),
                group_names: vec![Some(NonEmptyString::new("P-A".into()).unwrap()), None],
                ..Default::default()
            },
            GroupListFilling::Automatic {
                excluded_students: BTreeSet::from([st_beta]),
            },
        )
        .unwrap();
        let phys_id = match apply(&mut data, Op::GroupList(GroupListOp::Add(auto_phys))) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };

        let auto_maths = GroupList::new(
            GroupListParameters {
                name: "Maths".into(),
                group_names: vec![None, None],
                ..Default::default()
            },
            GroupListFilling::Automatic {
                excluded_students: BTreeSet::new(),
            },
        )
        .unwrap();
        let maths_id = match apply(&mut data, Op::GroupList(GroupListOp::Add(auto_maths))) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };

        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetGroupList(
                phys_id,
                BTreeMap::from([(st_alpha, 0), (st_zola, 0)]),
            )),
        );
        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetGroupList(
                maths_id,
                BTreeMap::from([(st_alpha, 1)]),
            )),
        );

        let inner = data.get_inner_data();
        let model =
            OverviewModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);

        // Columns: Maths then Physique (alphabetical, prefilled excluded).
        assert_eq!(model.columns.len(), 2);
        assert_eq!(model.columns[0].name, "Maths");
        assert_eq!(model.columns[0].unassigned_count, 2);
        assert_eq!(model.columns[0].status_label, "2 sans groupe");
        assert_eq!(model.columns[1].name, "Physique");
        assert_eq!(model.columns[1].unassigned_count, 0);
        assert_eq!(model.columns[1].status_label, "Complet");

        // Rows sorted by (surname, firstname): Alpha, Beta, Zola.
        assert_eq!(model.rows.len(), 3);
        assert_eq!(model.rows[0].surname, "Alpha");
        assert_eq!(model.rows[1].surname, "Beta");
        assert_eq!(model.rows[2].surname, "Zola");

        // Alpha in Maths -> group 1 ("2"); in Physique -> group 0 ("P-A", with Alice Zola).
        assert_eq!(model.rows[0].cells[0].text(), "2");
        assert_eq!(
            model.rows[0].cells[1].state,
            OverviewCellState::Assigned {
                group_index: 0,
                label: "P-A".into(),
                full_label: "Groupe 1 : P-A".into(),
                other_members: vec!["Alice Zola".into()],
            }
        );

        // Beta in Maths -> Unassigned; in Physique -> Excluded.
        assert_eq!(model.rows[1].cells[0].state, OverviewCellState::Unassigned);
        assert!(model.rows[1].cells[0].is_clickable());
        assert_eq!(model.rows[1].cells[1].state, OverviewCellState::Excluded);
        assert!(!model.rows[1].cells[1].is_clickable());

        // Zola in Maths -> Unassigned; in Physique -> group 0 ("P-A", with Bob Alpha).
        assert_eq!(model.rows[2].cells[0].state, OverviewCellState::Unassigned);
        assert_eq!(
            model.rows[2].cells[1].state,
            OverviewCellState::Assigned {
                group_index: 0,
                label: "P-A".into(),
                full_label: "Groupe 1 : P-A".into(),
                other_members: vec!["Bob Alpha".into()],
            }
        );
    }
}
