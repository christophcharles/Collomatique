use std::collections::{BTreeMap, BTreeSet};

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::display_config::DisplayConfig;
use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
use collomatique_state_colloscopes::{GroupListId, PeriodId, StudentId};

use crate::editor::colloscope::Rgb;
use crate::editor::colloscope_students::students_model::{
    StudentPresenceBadge, compute_student_presence_badge,
};

/// Result of editing student placements in a group list.
#[derive(Debug, Clone)]
pub struct GroupListEdit {
    pub group_list_id: GroupListId,
    pub placements: BTreeMap<StudentId, u32>,
}

/// Extract the current `StudentId -> group_index` placement map for any group list.
pub(crate) fn group_list_placements(
    params: &Parameters,
    colloscope: &Colloscope,
    group_list_id: GroupListId,
) -> BTreeMap<StudentId, u32> {
    if !params.group_lists.group_list_map.contains(&group_list_id) {
        return BTreeMap::new();
    }
    colloscope
        .group_list(group_list_id)
        .cloned()
        .unwrap_or_default()
}

/// Convert an edited `StudentId -> group_index` placement map into a [`GroupListEdit`],
/// filtering out any out-of-bounds group indices.
pub(crate) fn build_group_list_edit(
    params: &Parameters,
    group_list_id: GroupListId,
    placements: BTreeMap<StudentId, u32>,
) -> Option<GroupListEdit> {
    let group_list = params.group_lists.group_list_map.get(&group_list_id)?;
    let group_count = group_list.params().group_names.len() as u32;
    let filtered_placements: BTreeMap<StudentId, u32> = placements
        .into_iter()
        .filter(|&(_student_id, group_idx)| group_idx < group_count)
        .collect();
    Some(GroupListEdit {
        group_list_id,
        placements: filtered_placements,
    })
}

/// One subject associated with a group list, along with its period scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AssociatedSubjectInfo {
    pub subject_name: String,
    /// Period indicator shown on the right when the document has > 1 period:
    /// - `None` when the document has <= 1 period
    /// - `Some("Toutes".to_string())` when associated on all periods of the document
    /// - `Some("P1, P2".to_string())` otherwise (1-based period indices in document order)
    pub periods_label: Option<String>,
    /// Full tooltip for the row (subject name + period labels/ranges when multiple periods exist).
    pub tooltip: String,
}

/// Compact human-readable summary of a group list, shared by the overview header
/// popover, the per-list footer card, and the bottom tab bar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct GroupListSummary {
    pub name: String,
    pub status: String,
    pub compact_info: String,
    pub associated_subjects: Vec<AssociatedSubjectInfo>,
    pub has_assignments: bool,
}

/// Format a concise students-per-group range (e.g. `"3 élèves / groupe"` or
/// `"2 à 3 élèves / groupe"`).
pub(crate) fn format_students_per_group(start: u32, end: u32) -> String {
    if start == end {
        if start <= 1 {
            format!("{start} élève / groupe")
        } else {
            format!("{start} élèves / groupe")
        }
    } else {
        format!("{start} à {end} élèves / groupe")
    }
}

/// Format a concise structural summary for a group list (group count and size range).
pub(crate) fn format_group_list_compact_info(gl_params: &GroupListParameters) -> String {
    let group_count = gl_params.group_names.len();
    let group_part = if group_count <= 1 {
        format!("{group_count} groupe")
    } else {
        format!("{group_count} groupes")
    };

    let size_part = format_students_per_group(
        gl_params.students_per_group.start().get(),
        gl_params.students_per_group.end().get(),
    );

    format!("{group_part} · {size_part}")
}

/// Build a [`GroupListSummary`] for `group_list_id`, returning `None` if it does
/// not exist in `params`.
pub(crate) fn build_group_list_summary(
    params: &Parameters,
    colloscope: &Colloscope,
    group_list_id: GroupListId,
) -> Option<GroupListSummary> {
    let gl = params.group_lists.group_list_map.get(&group_list_id)?;
    let gl_params = gl.params();

    let group_count = gl_params.group_names.len();
    let compact_info = format_group_list_compact_info(gl_params);

    let ordered_periods: Vec<PeriodId> = params.periods.period_ids().collect();
    let total_periods = ordered_periods.len();

    let mut associated_subjects = Vec::new();
    for (subject_id, subject) in params.subjects.ordered_subject_list.iter() {
        let matched_periods: Vec<(usize, PeriodId)> = ordered_periods
            .iter()
            .enumerate()
            .filter_map(|(idx, &period_id)| {
                (params
                    .group_lists
                    .subjects_associations
                    .get(&(period_id, subject_id))
                    == Some(&group_list_id))
                .then_some((idx, period_id))
            })
            .collect();
        if matched_periods.is_empty() {
            continue;
        }

        let subject_name = subject.parameters.name.clone();
        let periods_label = if total_periods <= 1 {
            None
        } else if matched_periods.len() == total_periods {
            Some("Toutes".to_string())
        } else {
            Some(
                matched_periods
                    .iter()
                    .map(|(idx, _)| format!("P{}", idx + 1))
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        };

        let tooltip = if total_periods <= 1 {
            subject_name.clone()
        } else if matched_periods.len() == total_periods {
            format!("{subject_name}\nToutes les périodes")
        } else {
            let details = matched_periods
                .iter()
                .map(|&(idx, period_id)| {
                    let subtitle =
                        super::associations_model::format_period_subtitle(params, period_id);
                    if subtitle.is_empty() {
                        format!("Période {}", idx + 1)
                    } else {
                        format!("Période {} ({subtitle})", idx + 1)
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("{subject_name}\n{details}")
        };

        associated_subjects.push(AssociatedSubjectInfo {
            subject_name,
            periods_label,
            tooltip,
        });
    }
    let is_associated = !associated_subjects.is_empty();

    let concerned = params.concerned_students_for_group_list(group_list_id);
    let placements = group_list_placements(params, colloscope, group_list_id);
    let assigned_concerned = concerned
        .iter()
        .filter(|st_id| {
            placements
                .get(st_id)
                .is_some_and(|&g| (g as usize) < group_count)
        })
        .count();
    let unassigned_count = concerned.len().saturating_sub(assigned_concerned);
    let has_assignments = placements.values().any(|&g| (g as usize) < group_count);

    let status = if !is_associated {
        "Aucune matière associée".to_string()
    } else if concerned.is_empty() {
        "Aucun élève inscrit".to_string()
    } else {
        match unassigned_count {
            0 => "Complet".to_string(),
            1 => "1 sans groupe".to_string(),
            n => format!("{n} sans groupe"),
        }
    };

    Some(GroupListSummary {
        name: gl_params.name.clone(),
        status,
        compact_info,
        associated_subjects,
        has_assignments,
    })
}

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
    pub warning: Rgb,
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

        let is_dark = background.is_dark();
        let contrast_target = if is_dark {
            Rgb::new(255, 255, 255)
        } else {
            Rgb::new(20, 24, 36)
        };

        let header_bg = background.blend(contrast_target, 0.045);
        let border_light = background.blend(contrast_target, 0.16);
        let border_strong = background.blend(contrast_target, 0.36);
        let warning = if is_dark {
            Rgb::new(255, 163, 72)
        } else {
            Rgb::new(230, 97, 0)
        };

        Self {
            background,
            stripe,
            header_bg,
            border_light,
            border_strong,
            accent: Rgb::new(53, 132, 228),
            warning,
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
    /// Student is not concerned by this group list and is not placed in any group.
    NotConcerned,
    /// Student is concerned by this group list and currently has no assigned group.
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
        /// Whether the student belongs to S(L) (enrolled in at least one associated subject).
        is_concerned: bool,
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
        !matches!(self.state, OverviewCellState::NotConcerned)
    }

    pub fn text(&self) -> &str {
        match &self.state {
            OverviewCellState::Assigned { label, .. } => label,
            OverviewCellState::Unassigned | OverviewCellState::NotConcerned => "",
        }
    }

    pub fn tooltip(
        &self,
        student_full_name: &str,
        group_list_name: &str,
        is_associated: bool,
    ) -> String {
        let header = format!("{student_full_name} · {group_list_name}");
        match &self.state {
            OverviewCellState::NotConcerned => {
                if is_associated {
                    format!("{header}\nÉlève non inscrit dans les matières associées")
                } else {
                    format!("{header}\nAucune matière associée à cette liste")
                }
            }
            OverviewCellState::Unassigned => {
                format!("{header}\nAucun groupe affecté\nCliquer pour choisir un groupe")
            }
            OverviewCellState::Assigned {
                full_label,
                other_members,
                is_concerned,
                ..
            } => {
                let peers = if other_members.is_empty() {
                    "Aucun autre élève".to_string()
                } else {
                    format!("Avec : {}", other_members.join(", "))
                };
                if *is_concerned {
                    format!("{header}\n{full_label}\n{peers}\nCliquer pour modifier")
                } else {
                    let notice = if is_associated {
                        "Élève non inscrit dans les matières associées"
                    } else {
                        "Aucune matière associée à cette liste"
                    };
                    format!("{header}\n{full_label}\n{notice}\n{peers}\nCliquer pour modifier")
                }
            }
        }
    }
}

/// One column in the overview grid (one group list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OverviewColumn {
    pub group_list_id: GroupListId,
    pub name: String,
    pub is_associated: bool,
    pub status_label: String,
    pub unassigned_count: usize,
    pub misplaced_count: usize,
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
        if self.misplaced_count > 0 {
            let misplaced_str = if self.misplaced_count == 1 {
                "1 élève placé non inscrit dans les matières associées".to_string()
            } else {
                format!(
                    "{} élèves placés non inscrits dans les matières associées",
                    self.misplaced_count
                )
            };
            format!(
                "{}\n{} · {}\n{}\nCliquer pour gérer la liste de groupes",
                self.name, self.status_label, groups_str, misplaced_str
            )
        } else {
            format!(
                "{}\n{} · {}\nCliquer pour gérer la liste de groupes",
                self.name, self.status_label, groups_str
            )
        }
    }
}

/// One row in the overview grid (one student).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OverviewRow {
    pub student_id: StudentId,
    pub surname: String,
    pub firstname: String,
    pub full_name: String,
    pub all_periods_excluded: bool,
    pub presence_badge: Option<StudentPresenceBadge>,
    pub row_tooltip: String,
    pub row_bg: Rgb,
    pub cells: Vec<OverviewCell>,
}

/// Pure data snapshot powering the groups overview grid canvas.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OverviewModel {
    pub palette: OverviewPalette,
    pub students_header_summary: String,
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
        let ordered_periods: Vec<PeriodId> = params.periods.period_ids().collect();
        let period_count = ordered_periods.len();
        let students_header_summary =
            crate::editor::colloscope_students::students_header_summary(params);

        // 1. Collect students sorted by (surname, firstname, id).
        let mut students: Vec<(
            StudentId,
            &collomatique_state_colloscopes::students::Student,
        )> = params.students.student_map.iter().collect();
        students.sort_by(|&(id_a, st_a), &(id_b, st_b)| {
            (&st_a.desc.surname, &st_a.desc.firstname, id_a).cmp(&(
                &st_b.desc.surname,
                &st_b.desc.firstname,
                id_b,
            ))
        });

        // 2. Collect all group lists sorted uniformly by (name, id).
        let mut ordered_lists: Vec<(GroupListId, &GroupList)> =
            params.group_lists.group_list_map.iter().collect();
        ordered_lists.sort_by(|(id_a, gl_a), (id_b, gl_b)| {
            (&gl_a.params().name, *id_a).cmp(&(&gl_b.params().name, *id_b))
        });

        let associated_lists: BTreeSet<GroupListId> = params
            .group_lists
            .subjects_associations
            .iter()
            .map(|(_, &gl_id)| gl_id)
            .collect();

        // Precompute placements, concerned sets, and members per (col_idx, group_index).
        let mut placements_per_col: Vec<BTreeMap<StudentId, u32>> =
            Vec::with_capacity(ordered_lists.len());
        let mut concerned_per_col: Vec<BTreeSet<StudentId>> =
            Vec::with_capacity(ordered_lists.len());
        let mut members_per_col_group: Vec<BTreeMap<u32, Vec<(StudentId, String)>>> =
            Vec::with_capacity(ordered_lists.len());
        let mut columns = Vec::with_capacity(ordered_lists.len());

        for &(gl_id, gl) in &ordered_lists {
            let is_associated = associated_lists.contains(&gl_id);
            let concerned = params.concerned_students_for_group_list(gl_id);
            let placements = group_list_placements(params, colloscope, gl_id);
            let group_names = &gl.params().group_names;
            let group_count = group_names.len();

            let assigned_concerned = concerned
                .iter()
                .filter(|st_id| {
                    placements
                        .get(st_id)
                        .is_some_and(|&g| (g as usize) < group_count)
                })
                .count();
            let unassigned_count = concerned.len().saturating_sub(assigned_concerned);
            let misplaced_count = placements
                .iter()
                .filter(|&(st_id, &g)| (g as usize) < group_count && !concerned.contains(st_id))
                .count();

            let status_label = if !is_associated {
                "Aucune matière associée".to_string()
            } else if concerned.is_empty() {
                "Aucun élève inscrit".to_string()
            } else {
                match unassigned_count {
                    0 => "Complet".to_string(),
                    1 => "1 sans groupe".to_string(),
                    n => format!("{n} sans groupe"),
                }
            };

            let group_short_labels: Vec<String> = (0..group_count as u32)
                .map(|idx| format_group_short_label(group_names, idx))
                .collect();

            let mut by_group: BTreeMap<u32, Vec<(StudentId, String)>> = BTreeMap::new();
            for &(student_id, student) in &students {
                if let Some(&group_idx) = placements.get(&student_id)
                    && (group_idx as usize) < group_count
                {
                    by_group.entry(group_idx).or_default().push((
                        student_id,
                        format!("{} {}", student.desc.firstname, student.desc.surname),
                    ));
                }
            }
            placements_per_col.push(placements);
            concerned_per_col.push(concerned);
            members_per_col_group.push(by_group);

            columns.push(OverviewColumn {
                group_list_id: gl_id,
                name: gl.params().name.clone(),
                is_associated,
                status_label,
                unassigned_count,
                misplaced_count,
                group_count,
                group_short_labels,
            });
        }

        // 3. Build rows.
        let mut rows = Vec::with_capacity(students.len());
        for (row_idx, (student_id, student)) in students.into_iter().enumerate() {
            let row_bg = if row_idx % 2 == 0 {
                palette.stripe
            } else {
                palette.background
            };
            let surname = student.desc.surname.clone();
            let firstname = student.desc.firstname.clone();
            let full_name = format!("{firstname} {surname}");
            let email = student.desc.email.as_ref().map(|e| e.to_string());
            let tel = student.desc.tel.as_ref().map(|t| t.to_string());
            let excluded_period_indices: Vec<usize> = ordered_periods
                .iter()
                .enumerate()
                .filter(|(_, pid)| student.excluded_periods.contains(pid))
                .map(|(idx, _)| idx)
                .collect();
            let all_periods_excluded =
                period_count > 0 && excluded_period_indices.len() == period_count;
            let presence_badge =
                compute_student_presence_badge(&ordered_periods, &student.excluded_periods);
            let row_tooltip = crate::editor::colloscope_students::format_student_row_tooltip(
                &full_name,
                email.as_deref(),
                tel.as_deref(),
                &excluded_period_indices,
                all_periods_excluded,
            );

            let mut cells = Vec::with_capacity(ordered_lists.len());
            for (col_idx, &(gl_id, gl)) in ordered_lists.iter().enumerate() {
                let group_names = &gl.params().group_names;
                let is_concerned = concerned_per_col[col_idx].contains(&student_id);
                let state = if let Some(&group_index) = placements_per_col[col_idx].get(&student_id)
                    && (group_index as usize) < group_names.len()
                {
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
                        is_concerned,
                    }
                } else if is_concerned {
                    OverviewCellState::Unassigned
                } else {
                    OverviewCellState::NotConcerned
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
                all_periods_excluded,
                presence_badge,
                row_tooltip,
                row_bg,
                cells,
            });
        }

        OverviewModel {
            palette,
            students_header_summary,
            columns,
            rows,
        }
    }

    pub fn find_row(&self, student_id: StudentId) -> Option<usize> {
        self.rows.iter().position(|r| r.student_id == student_id)
    }

    pub fn find_col(&self, group_list_id: GroupListId) -> Option<usize> {
        self.columns
            .iter()
            .position(|c| c.group_list_id == group_list_id)
    }

    pub fn find_cell(
        &self,
        student_id: StudentId,
        group_list_id: GroupListId,
    ) -> Option<(usize, usize)> {
        let row = self.find_row(student_id)?;
        let col = self.find_col(group_list_id)?;
        Some((row, col))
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
    fn sorts_lists_uniformly_and_tracks_concerned_unassigned_and_misplaced_students() {
        let mut data = Data::new();
        let period = add_period(&mut data);
        let subj_maths = add_subject(&mut data, "Maths");
        let subj_phys = add_subject(&mut data, "Physique");

        let st_zola = add_student(&mut data, "Zola", "Alice");
        let st_alpha = add_student(&mut data, "Alpha", "Bob");
        let st_beta = add_student(&mut data, "Beta", "Claire");

        // Maths: all 3 students enrolled. Physique: Alpha and Zola enrolled (Beta not enrolled).
        apply(
            &mut data,
            Op::Assignment(AssignmentOp::SetRow(
                period,
                subj_maths,
                BTreeSet::from([st_alpha, st_beta, st_zola]),
            )),
        );
        apply(
            &mut data,
            Op::Assignment(AssignmentOp::SetRow(
                period,
                subj_phys,
                BTreeSet::from([st_alpha, st_zola]),
            )),
        );

        // Unassociated list with a name sorting first ("AA Orpheline"), with one placed student.
        let orphan_id = match apply(
            &mut data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "AA Orpheline".into(),
                    group_names: vec![Some(NonEmptyString::new("G-A".into()).unwrap()), None],
                    ..Default::default()
                },
            ))),
        ) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };
        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetGroupList(
                orphan_id,
                BTreeMap::from([(st_alpha, 0)]),
            )),
        );

        let phys_id = match apply(
            &mut data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Physique".into(),
                    group_names: vec![Some(NonEmptyString::new("P-A".into()).unwrap()), None],
                    ..Default::default()
                },
            ))),
        ) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(
                period,
                subj_phys,
                Some(phys_id),
            )),
        );

        let maths_id = match apply(
            &mut data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Maths".into(),
                    group_names: vec![None, None],
                    ..Default::default()
                },
            ))),
        ) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(
                period,
                subj_maths,
                Some(maths_id),
            )),
        );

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

        // Columns sorted uniformly by name: AA Orpheline, Maths, Physique.
        assert_eq!(model.columns.len(), 3);
        assert_eq!(model.columns[0].name, "AA Orpheline");
        assert!(!model.columns[0].is_associated);
        assert_eq!(model.columns[0].status_label, "Aucune matière associée");
        assert_eq!(model.columns[0].unassigned_count, 0);
        assert_eq!(model.columns[0].misplaced_count, 1);

        assert_eq!(model.columns[1].name, "Maths");
        assert!(model.columns[1].is_associated);
        assert_eq!(model.columns[1].unassigned_count, 2);
        assert_eq!(model.columns[1].misplaced_count, 0);
        assert_eq!(model.columns[1].status_label, "2 sans groupe");

        assert_eq!(model.columns[2].name, "Physique");
        assert!(model.columns[2].is_associated);
        assert_eq!(model.columns[2].unassigned_count, 0);
        assert_eq!(model.columns[2].misplaced_count, 0);
        assert_eq!(model.columns[2].status_label, "Complet");

        // Rows sorted by (surname, firstname): Alpha, Beta, Zola.
        assert_eq!(model.rows.len(), 3);
        assert_eq!(model.rows[0].surname, "Alpha");
        assert_eq!(model.rows[1].surname, "Beta");
        assert_eq!(model.rows[2].surname, "Zola");

        // Alpha: AA Orpheline -> Assigned (is_concerned: false, clickable), Maths -> "2", Physique -> "P-A"
        assert_eq!(
            model.rows[0].cells[0].state,
            OverviewCellState::Assigned {
                group_index: 0,
                label: "G-A".into(),
                full_label: "Groupe 1 : G-A".into(),
                other_members: vec![],
                is_concerned: false,
            }
        );
        assert!(model.rows[0].cells[0].is_clickable());
        assert_eq!(model.rows[0].cells[1].text(), "2");
        assert_eq!(
            model.rows[0].cells[2].state,
            OverviewCellState::Assigned {
                group_index: 0,
                label: "P-A".into(),
                full_label: "Groupe 1 : P-A".into(),
                other_members: vec!["Alice Zola".into()],
                is_concerned: true,
            }
        );

        // Beta: AA Orpheline -> NotConcerned, Maths -> Unassigned, Physique -> NotConcerned
        assert_eq!(
            model.rows[1].cells[0].state,
            OverviewCellState::NotConcerned
        );
        assert!(!model.rows[1].cells[0].is_clickable());
        assert_eq!(model.rows[1].cells[1].state, OverviewCellState::Unassigned);
        assert!(model.rows[1].cells[1].is_clickable());
        assert_eq!(
            model.rows[1].cells[2].state,
            OverviewCellState::NotConcerned
        );
        assert!(!model.rows[1].cells[2].is_clickable());

        // Zola: AA Orpheline -> NotConcerned, Maths -> Unassigned, Physique -> "P-A"
        assert_eq!(
            model.rows[2].cells[0].state,
            OverviewCellState::NotConcerned
        );
        assert_eq!(model.rows[2].cells[1].state, OverviewCellState::Unassigned);
        assert_eq!(
            model.rows[2].cells[2].state,
            OverviewCellState::Assigned {
                group_index: 0,
                label: "P-A".into(),
                full_label: "Groupe 1 : P-A".into(),
                other_members: vec!["Bob Alpha".into()],
                is_concerned: true,
            }
        );

        // Verify build_group_list_edit filters out-of-bounds indices
        let edit = build_group_list_edit(
            &inner.params,
            orphan_id,
            BTreeMap::from([(st_alpha, 0), (st_beta, 1), (st_zola, 5)]),
        )
        .unwrap();
        assert_eq!(edit.group_list_id, orphan_id);
        assert_eq!(
            edit.placements,
            BTreeMap::from([(st_alpha, 0), (st_beta, 1)])
        );
    }

    #[test]
    fn status_labels_cover_unassociated_and_zero_enrolled_lists() {
        let mut data = Data::new();
        let period = add_period(&mut data);
        let subj = add_subject(&mut data, "Info");
        let _st = add_student(&mut data, "Alpha", "Bob");

        let unassoc_id = match apply(
            &mut data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Liste A".into(),
                    group_names: vec![None, None],
                    ..Default::default()
                },
            ))),
        ) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };

        let empty_enrolled_id = match apply(
            &mut data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Liste B".into(),
                    group_names: vec![None, None],
                    ..Default::default()
                },
            ))),
        ) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(
                period,
                subj,
                Some(empty_enrolled_id),
            )),
        );

        let inner = data.get_inner_data();
        let model =
            OverviewModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);

        assert_eq!(model.columns.len(), 2);
        assert_eq!(model.columns[0].group_list_id, unassoc_id);
        assert_eq!(model.columns[0].status_label, "Aucune matière associée");

        assert_eq!(model.columns[1].group_list_id, empty_enrolled_id);
        assert_eq!(model.columns[1].status_label, "Aucun élève inscrit");
    }

    #[test]
    fn build_group_list_summary_formats_counts_subjects_and_statuses() {
        use collomatique_state_colloscopes::NonEmptyRangeInclusive;
        use std::num::NonZeroU32;

        let mut data = Data::new();
        let p1 = add_period(&mut data);
        let p2 = add_period(&mut data);
        let subj_maths = add_subject(&mut data, "Maths");
        let subj_phys = add_subject(&mut data, "Physique");
        let st1 = add_student(&mut data, "Alpha", "Alice");
        let st2 = add_student(&mut data, "Beta", "Bob");

        apply(
            &mut data,
            Op::Assignment(AssignmentOp::SetRow(
                p1,
                subj_maths,
                BTreeSet::from([st1, st2]),
            )),
        );
        apply(
            &mut data,
            Op::Assignment(AssignmentOp::SetRow(p1, subj_phys, BTreeSet::from([st1]))),
        );

        // 1 group, 1..=1 student per group, unassociated
        let gl_single = match apply(
            &mut data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Solo".into(),
                    students_per_group: NonEmptyRangeInclusive::new(
                        NonZeroU32::new(1).unwrap()..=NonZeroU32::new(1).unwrap(),
                    )
                    .unwrap(),
                    group_names: vec![None],
                },
            ))),
        ) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };

        // 3 groups, 2..=3 students per group, associated with Maths and Physique (across 2 periods)
        let gl_multi = match apply(
            &mut data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Trinômes".into(),
                    students_per_group: NonEmptyRangeInclusive::new(
                        NonZeroU32::new(2).unwrap()..=NonZeroU32::new(3).unwrap(),
                    )
                    .unwrap(),
                    group_names: vec![None, None, None],
                },
            ))),
        ) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(p1, subj_phys, Some(gl_multi))),
        );
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(p1, subj_maths, Some(gl_multi))),
        );
        // Duplicate association on p2 should not duplicate subject name.
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(p2, subj_maths, Some(gl_multi))),
        );
        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetGroupList(
                gl_multi,
                BTreeMap::from([(st1, 0)]),
            )),
        );

        // 2 groups, 2..=2 students per group, single subject
        let gl_one_subj = match apply(
            &mut data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Binômes".into(),
                    students_per_group: NonEmptyRangeInclusive::new(
                        NonZeroU32::new(2).unwrap()..=NonZeroU32::new(2).unwrap(),
                    )
                    .unwrap(),
                    group_names: vec![None, None],
                },
            ))),
        ) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(
                p2,
                subj_phys,
                Some(gl_one_subj),
            )),
        );

        let inner = data.get_inner_data();

        let s_single = build_group_list_summary(&inner.params, &inner.colloscope, gl_single)
            .expect("summary should exist");
        assert_eq!(s_single.name, "Solo");
        assert_eq!(s_single.status, "Aucune matière associée");
        assert_eq!(s_single.compact_info, "1 groupe · 1 élève / groupe");
        assert!(s_single.associated_subjects.is_empty());
        assert!(!s_single.has_assignments);

        let s_multi = build_group_list_summary(&inner.params, &inner.colloscope, gl_multi)
            .expect("summary should exist");
        assert_eq!(s_multi.name, "Trinômes");
        assert_eq!(s_multi.status, "1 sans groupe");
        assert_eq!(s_multi.compact_info, "3 groupes · 2 à 3 élèves / groupe");
        // Canonical ordered_subject_list order (`add_subject` uses `AddAfter(None)`, so
        // Physique is ordered before Maths), with p2 added before p1 via `AddFront`
        // (so p2 is P1 and p1 is P2).
        assert_eq!(s_multi.associated_subjects.len(), 2);
        assert_eq!(s_multi.associated_subjects[0].subject_name, "Physique");
        assert_eq!(
            s_multi.associated_subjects[0].periods_label.as_deref(),
            Some("P2")
        );
        assert_eq!(
            s_multi.associated_subjects[0].tooltip,
            "Physique\nPériode 2 (Vide)"
        );
        assert_eq!(s_multi.associated_subjects[1].subject_name, "Maths");
        assert_eq!(
            s_multi.associated_subjects[1].periods_label.as_deref(),
            Some("Toutes")
        );
        assert_eq!(
            s_multi.associated_subjects[1].tooltip,
            "Maths\nToutes les périodes"
        );
        assert!(s_multi.has_assignments);

        let s_one = build_group_list_summary(&inner.params, &inner.colloscope, gl_one_subj)
            .expect("summary should exist");
        assert_eq!(s_one.compact_info, "2 groupes · 2 élèves / groupe");
        assert_eq!(
            s_one.associated_subjects,
            vec![AssociatedSubjectInfo {
                subject_name: "Physique".into(),
                periods_label: Some("P1".into()),
                tooltip: "Physique\nPériode 1 (Vide)".into(),
            }]
        );
        assert_eq!(s_one.status, "Aucun élève inscrit");
        assert!(!s_one.has_assignments);

        // Verify OverviewColumn::header_tooltip ends with action hint on both branches.
        let model =
            OverviewModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);
        for col in &model.columns {
            assert!(
                col.header_tooltip()
                    .ends_with("\nCliquer pour gérer la liste de groupes")
            );
        }
    }

    #[test]
    fn associated_subjects_handles_single_period_and_multiple_period_subsets() {
        use collomatique_state_colloscopes::weeks::WeekDesc;
        use collomatique_state_colloscopes::{PeriodOp, WeekOp};

        fn add_weeks(data: &mut Data, period_id: PeriodId, count: usize) {
            let mut last = None;
            for _ in 0..count {
                let op = match last {
                    None => WeekOp::AddFront(period_id, WeekDesc::default()),
                    Some(prev) => WeekOp::AddAfter(prev, WeekDesc::default()),
                };
                match apply(data, Op::Week(op)) {
                    Some(NewId::WeekId(id)) => last = Some(id),
                    other => panic!("expected WeekId, got {other:?}"),
                }
            }
        }

        // 1. Single period: periods_label is None and tooltip is just the subject name.
        let mut single_data = Data::new();
        let p_only = add_period(&mut single_data);
        let subj_a = add_subject(&mut single_data, "Maths");
        let subj_b = add_subject(&mut single_data, "Physique");
        let gl_single_period = match apply(
            &mut single_data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Liste unique".into(),
                    group_names: vec![None],
                    ..Default::default()
                },
            ))),
        ) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };
        apply(
            &mut single_data,
            Op::GroupList(GroupListOp::AssignToSubject(
                p_only,
                subj_a,
                Some(gl_single_period),
            )),
        );
        apply(
            &mut single_data,
            Op::GroupList(GroupListOp::AssignToSubject(
                p_only,
                subj_b,
                Some(gl_single_period),
            )),
        );
        let single_inner = single_data.get_inner_data();
        let summary_single_period = build_group_list_summary(
            &single_inner.params,
            &single_inner.colloscope,
            gl_single_period,
        )
        .expect("summary should exist");
        assert_eq!(
            summary_single_period.associated_subjects,
            vec![
                AssociatedSubjectInfo {
                    subject_name: "Physique".into(),
                    periods_label: None,
                    tooltip: "Physique".into(),
                },
                AssociatedSubjectInfo {
                    subject_name: "Maths".into(),
                    periods_label: None,
                    tooltip: "Maths".into(),
                },
            ]
        );

        // 2. Three periods in document order P1, P2, P3 with weeks configured.
        let mut multi_data = Data::new();
        let p1 = add_period(&mut multi_data);
        let p2 = match apply(&mut multi_data, Op::Period(PeriodOp::AddAfter(p1))) {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        };
        let p3 = match apply(&mut multi_data, Op::Period(PeriodOp::AddAfter(p2))) {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        };
        add_weeks(&mut multi_data, p1, 2);
        add_weeks(&mut multi_data, p2, 1);
        add_weeks(&mut multi_data, p3, 3);

        // Add subjects in document order: Chimie, Info, Maths (each AddAfter(None) prepends).
        let s_maths = add_subject(&mut multi_data, "Maths");
        let s_info = add_subject(&mut multi_data, "Info");
        let s_chimie = add_subject(&mut multi_data, "Chimie");

        let gl = match apply(
            &mut multi_data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Trinômes".into(),
                    group_names: vec![None, None],
                    ..Default::default()
                },
            ))),
        ) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };

        // Chimie -> P1 & P3; Info -> not associated; Maths -> all 3 periods.
        apply(
            &mut multi_data,
            Op::GroupList(GroupListOp::AssignToSubject(p1, s_chimie, Some(gl))),
        );
        apply(
            &mut multi_data,
            Op::GroupList(GroupListOp::AssignToSubject(p3, s_chimie, Some(gl))),
        );
        for p in [p1, p2, p3] {
            apply(
                &mut multi_data,
                Op::GroupList(GroupListOp::AssignToSubject(p, s_maths, Some(gl))),
            );
        }
        let _ = s_info;

        let multi_inner = multi_data.get_inner_data();
        let summary_multi =
            build_group_list_summary(&multi_inner.params, &multi_inner.colloscope, gl)
                .expect("summary should exist");
        assert_eq!(
            summary_multi.associated_subjects,
            vec![
                AssociatedSubjectInfo {
                    subject_name: "Chimie".into(),
                    periods_label: Some("P1, P3".into()),
                    tooltip: "Chimie\nPériode 1 (Semaines 1 à 2), Période 3 (Semaines 4 à 6)"
                        .into(),
                },
                AssociatedSubjectInfo {
                    subject_name: "Maths".into(),
                    periods_label: Some("Toutes".into()),
                    tooltip: "Maths\nToutes les périodes".into(),
                },
            ]
        );
    }

    #[test]
    fn student_row_exclusions_tooltips_and_header_summary_match_students_panel() {
        let mut data = Data::new();
        let p1 = add_period(&mut data);
        let p2 = match apply(&mut data, Op::Period(PeriodOp::AddAfter(p1))) {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        };

        let _st_present = add_student(&mut data, "Alpha", "Alice");
        let _st_partial = apply(
            &mut data,
            Op::Student(StudentOp::Add(Student {
                desc: PersonWithContact {
                    surname: "Beta".into(),
                    firstname: "Bob".into(),
                    tel: Some(NonEmptyString::new("0601020304".into()).unwrap()),
                    email: Some(NonEmptyString::new("bob@example.org".into()).unwrap()),
                },
                excluded_periods: BTreeSet::from([p1]),
            })),
        );
        let _st_all_absent = apply(
            &mut data,
            Op::Student(StudentOp::Add(Student {
                desc: PersonWithContact {
                    surname: "Gamma".into(),
                    firstname: "Claire".into(),
                    tel: None,
                    email: None,
                },
                excluded_periods: BTreeSet::from([p1, p2]),
            })),
        );

        let inner = data.get_inner_data();
        let model =
            OverviewModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);

        assert_eq!(
            model.students_header_summary,
            "3 élèves · 2 absents sur certaines périodes"
        );
        assert_eq!(model.rows.len(), 3);

        // Alpha: present on all periods
        assert!(!model.rows[0].all_periods_excluded);
        assert_eq!(model.rows[0].presence_badge, None);
        assert_eq!(
            model.rows[0].row_tooltip,
            "Alice Alpha\nCliquer pour gérer l'élève"
        );

        // Beta: absent on P1, with contact info
        assert!(!model.rows[1].all_periods_excluded);
        assert_eq!(
            model.rows[1].presence_badge,
            Some(StudentPresenceBadge::Partial("P2".into()))
        );
        assert_eq!(
            model.rows[1].row_tooltip,
            "Bob Beta\nE-mail : bob@example.org\nTéléphone : 0601020304\nAbsent sur : Période 1\nCliquer pour gérer l'élève"
        );

        // Gamma: absent on all periods
        assert!(model.rows[2].all_periods_excluded);
        assert_eq!(
            model.rows[2].presence_badge,
            Some(StudentPresenceBadge::None)
        );
        assert_eq!(
            model.rows[2].row_tooltip,
            "Claire Gamma\nAbsent sur toutes les périodes\nCliquer pour gérer l'élève"
        );
    }
}
