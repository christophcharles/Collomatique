use std::collections::BTreeSet;

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::{PeriodId, StudentId, SubjectId};

/// Compact presence badge shown next to a student's firstname when the student
/// is not present across all document periods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StudentPresenceBadge {
    /// Present on a non-empty strict subset of the document's periods.
    Partial(String),
    /// Excluded from all periods in the document (label: `"Aucune"`).
    None,
    /// Excluded from the focused period in single-period view (label: `"Absent"`).
    AbsentOnPeriod,
}

impl StudentPresenceBadge {
    pub(crate) fn label(&self) -> &str {
        match self {
            Self::Partial(label) => label.as_str(),
            Self::None => "Aucune",
            Self::AbsentOnPeriod => "Absent",
        }
    }
}

/// Compute the compact presence badge for a student given the document's ordered
/// periods and the student's excluded periods.
///
/// Returns `None` when there are 0 periods or when the student is present on every period.
pub(crate) fn compute_student_presence_badge(
    ordered_periods: &[PeriodId],
    excluded_periods: &BTreeSet<PeriodId>,
) -> Option<StudentPresenceBadge> {
    let period_count = ordered_periods.len();
    if period_count == 0 {
        return None;
    }
    let present_indices: Vec<usize> = ordered_periods
        .iter()
        .enumerate()
        .filter(|(_, pid)| !excluded_periods.contains(pid))
        .map(|(idx, _)| idx)
        .collect();
    if present_indices.len() == period_count {
        None
    } else if present_indices.is_empty() {
        Some(StudentPresenceBadge::None)
    } else {
        Some(StudentPresenceBadge::Partial(
            format_compact_period_indices(&present_indices, period_count),
        ))
    }
}

/// Enrollment state of a single `(student, subject)` cell across all document periods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CellState {
    /// Zero common active periods (either 0 periods in the document, or no period
    /// where both the student is present and the subject is active).
    Unavailable,
    /// At least 1 common active period, enrolled in 0 of them.
    None,
    /// Enrolled in every period of the document (requires at least 1 period,
    /// and both the student and subject active on all of them).
    All,
    /// Enrolled in a non-empty strict subset of the document's periods
    /// (whether due to selective enrollment, student absence, or subject inactivity).
    Partial {
        /// 0-based document period indices where the student is enrolled.
        assigned_period_indices: Vec<usize>,
        /// Total number of periods in the document.
        total_period_count: usize,
    },
}

impl CellState {
    /// Compact label displayed inside the cell for [`CellState::Partial`]:
    /// `"P1, P3"` when `assigned_period_indices.len() <= 3` (1-based indices),
    /// otherwise `"{k}/{n}"` (e.g. `"4/6"` out of total document periods).
    pub fn partial_label(&self) -> Option<String> {
        match self {
            Self::Partial {
                assigned_period_indices,
                total_period_count,
            } => Some(format_compact_period_indices(
                assigned_period_indices,
                *total_period_count,
            )),
            Self::Unavailable | Self::None | Self::All => None,
        }
    }

    pub fn tooltip(
        &self,
        student_full_name: &str,
        subject_name: &str,
        period_count: usize,
    ) -> String {
        let header = format!("{student_full_name} · {subject_name}");
        match self {
            Self::Unavailable => {
                if period_count == 0 {
                    format!("{header}\nAucune période configurée")
                } else {
                    format!(
                        "{header}\nAucune période commune disponible\nCliquer pour voir le détail par période"
                    )
                }
            }
            Self::None => {
                format!("{header}\nNon inscrit\nCliquer pour modifier les inscriptions")
            }
            Self::All => {
                if period_count <= 1 {
                    format!("{header}\nInscrit\nCliquer pour modifier")
                } else {
                    format!("{header}\nInscrit sur toutes les périodes\nCliquer pour modifier")
                }
            }
            Self::Partial {
                assigned_period_indices,
                total_period_count,
            } => {
                let periods_list: Vec<String> = assigned_period_indices
                    .iter()
                    .map(|&idx| format!("Période {}", idx + 1))
                    .collect();
                format!(
                    "{header}\nInscrit sur {} / {} périodes ({})\nCliquer pour modifier",
                    assigned_period_indices.len(),
                    total_period_count,
                    periods_list.join(", ")
                )
            }
        }
    }
}

/// One cell in the students/subjects enrollment grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StudentCell {
    pub student_id: StudentId,
    pub subject_id: SubjectId,
    pub state: CellState,
}

/// One subject column in the students grid (in document display order,
/// including subjects without interrogations).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SubjectColumn {
    pub subject_id: SubjectId,
    pub name: String,
    pub has_interrogations: bool,
    pub active_period_count: usize,
    pub all_periods_inactive: bool,
    pub has_partial_periods: bool,
    pub periods_label: String,
    pub enrollment_summary: String,
    pub header_tooltip: String,
}

/// One student row in the students grid (sorted by `(surname, firstname, student_id)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StudentRow {
    pub student_id: StudentId,
    pub surname: String,
    pub firstname: String,
    pub full_name: String,
    pub email: Option<String>,
    pub tel: Option<String>,
    pub excluded_period_count: usize,
    pub all_periods_excluded: bool,
    pub is_dimmed: bool,
    pub presence_badge: Option<StudentPresenceBadge>,
    pub row_tooltip: String,
    pub cells: Vec<StudentCell>,
}

/// Scope metadata when [`StudentsGridModel`] represents a single period tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PeriodScope {
    pub period_id: PeriodId,
    pub period_index: usize,
    pub title: String,
    pub in_label: String,
    pub full_label: String,
}

/// Pure data snapshot powering the students/subjects grid canvas.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct StudentsGridModel {
    pub period_count: usize,
    pub period_scope: Option<PeriodScope>,
    pub subjects: Vec<SubjectColumn>,
    pub students: Vec<StudentRow>,
}

impl StudentsGridModel {
    pub fn from_document(params: &Parameters) -> Self {
        let ordered_periods: Vec<PeriodId> = params.periods.period_ids().collect();
        let period_count = ordered_periods.len();

        // 1. Collect all students sorted by (surname, firstname, student_id).
        let mut sorted_students: Vec<(
            StudentId,
            &collomatique_state_colloscopes::students::Student,
        )> = params.students.student_map.iter().collect();
        sorted_students.sort_by(|&(id_a, st_a), &(id_b, st_b)| {
            (&st_a.desc.surname, &st_a.desc.firstname, id_a).cmp(&(
                &st_b.desc.surname,
                &st_b.desc.firstname,
                id_b,
            ))
        });

        // 2. Collect all subjects in document display order (including subjects without interrogations).
        let ordered_subjects: Vec<(
            SubjectId,
            &collomatique_state_colloscopes::subjects::Subject,
        )> = params.subjects.ordered_subject_list.iter().collect();

        let subjects: Vec<SubjectColumn> = ordered_subjects
            .iter()
            .map(|&(subject_id, subj)| {
                let has_interrogations = subj.parameters.interrogation_parameters.is_some();
                let active_period_indices: Vec<usize> = ordered_periods
                    .iter()
                    .enumerate()
                    .filter(|(_, pid)| !subj.excluded_periods.contains(pid))
                    .map(|(idx, _)| idx)
                    .collect();
                let active_period_count = active_period_indices.len();
                let all_periods_inactive = period_count > 0 && active_period_count == 0;
                let has_partial_periods =
                    active_period_count > 0 && active_period_count < period_count;
                let periods_label = if period_count == 0 {
                    "Aucune période".to_string()
                } else if active_period_count == 0 {
                    "Inactive".to_string()
                } else {
                    active_period_indices
                        .iter()
                        .map(|&idx| format!("P{}", idx + 1))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let enrollment_summary = format_subject_enrollment_summary(params, subject_id);

                let mut tooltip_lines = vec![subj.parameters.name.clone()];
                if !has_interrogations {
                    tooltip_lines.push("Matière sans colle".to_string());
                }
                tooltip_lines.push(enrollment_summary.clone());
                tooltip_lines.push("Cliquer pour gérer la matière".to_string());

                SubjectColumn {
                    subject_id,
                    name: subj.parameters.name.clone(),
                    has_interrogations,
                    active_period_count,
                    all_periods_inactive,
                    has_partial_periods,
                    periods_label,
                    enrollment_summary,
                    header_tooltip: tooltip_lines.join("\n"),
                }
            })
            .collect();

        // 3. Build student rows and cells.
        let students: Vec<StudentRow> = sorted_students
            .into_iter()
            .map(|(student_id, student)| {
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
                let excluded_period_count = excluded_period_indices.len();
                let all_periods_excluded =
                    period_count > 0 && excluded_period_count == period_count;
                let presence_badge =
                    compute_student_presence_badge(&ordered_periods, &student.excluded_periods);

                let row_tooltip = format_student_row_tooltip(
                    &full_name,
                    email.as_deref(),
                    tel.as_deref(),
                    &excluded_period_indices,
                    all_periods_excluded,
                );

                let cells: Vec<StudentCell> = ordered_subjects
                    .iter()
                    .map(|&(subject_id, subj)| {
                        let state = compute_cell_state(
                            params,
                            &ordered_periods,
                            student_id,
                            student,
                            subject_id,
                            subj,
                        );
                        StudentCell {
                            student_id,
                            subject_id,
                            state,
                        }
                    })
                    .collect();

                StudentRow {
                    student_id,
                    surname,
                    firstname,
                    full_name,
                    email,
                    tel,
                    excluded_period_count,
                    all_periods_excluded,
                    is_dimmed: all_periods_excluded,
                    presence_badge,
                    row_tooltip,
                    cells,
                }
            })
            .collect();

        Self {
            period_count,
            period_scope: None,
            subjects,
            students,
        }
    }

    pub fn from_parameters_for_period(params: &Parameters, period_id: PeriodId) -> Self {
        let ordered_periods: Vec<PeriodId> = params.periods.period_ids().collect();
        let Some(period_index) = ordered_periods.iter().position(|&pid| pid == period_id) else {
            return Self::default();
        };
        let period_count = ordered_periods.len();

        let title = format!("Période {}", period_index + 1);
        let in_label = format!("période {}", period_index + 1);
        let rendered = collomatique_ui_text::rendering::render_period(
            &params.periods,
            &params.weeks,
            period_id,
        )
        .unwrap_or_else(|_| (period_index + 1).to_string());
        let full_label = format!("Période {rendered}");

        // 1. Collect all students sorted by (surname, firstname, student_id).
        let mut sorted_students: Vec<(
            StudentId,
            &collomatique_state_colloscopes::students::Student,
        )> = params.students.student_map.iter().collect();
        sorted_students.sort_by(|&(id_a, st_a), &(id_b, st_b)| {
            (&st_a.desc.surname, &st_a.desc.firstname, id_a).cmp(&(
                &st_b.desc.surname,
                &st_b.desc.firstname,
                id_b,
            ))
        });

        let present_student_count = sorted_students
            .iter()
            .filter(|(_, st)| !st.excluded_periods.contains(&period_id))
            .count();

        // 2. Collect all subjects in document display order.
        let ordered_subjects: Vec<(
            SubjectId,
            &collomatique_state_colloscopes::subjects::Subject,
        )> = params.subjects.ordered_subject_list.iter().collect();

        let subjects: Vec<SubjectColumn> = ordered_subjects
            .iter()
            .map(|&(subject_id, subj)| {
                let has_interrogations = subj.parameters.interrogation_parameters.is_some();
                let subject_excluded = subj.excluded_periods.contains(&period_id);
                let (all_periods_inactive, active_period_count, periods_label, enrollment_summary) =
                    if subject_excluded {
                        (
                            true,
                            0,
                            "Inactive".to_string(),
                            format!("Matière inactive en {in_label}"),
                        )
                    } else {
                        let enrolled_count = params
                            .assignments
                            .students(period_id, subject_id)
                            .map(|set| {
                                set.iter()
                                    .filter(|sid| {
                                        params
                                            .students
                                            .student_map
                                            .get(sid)
                                            .is_some_and(|st| !st.excluded_periods.contains(&period_id))
                                    })
                                    .count()
                            })
                            .unwrap_or(0);
                        let summary = if sorted_students.is_empty() {
                            format!("Matière active en {in_label} · aucun élève enregistré")
                        } else if present_student_count == 0 {
                            format!("Aucun élève présent en {in_label}")
                        } else if present_student_count == 1 {
                            format!("{enrolled_count} / 1 élève inscrit en {in_label}")
                        } else {
                            format!(
                                "{enrolled_count} / {present_student_count} élèves inscrits en {in_label}"
                            )
                        };
                        (
                            false,
                            1,
                            format!("{enrolled_count}/{present_student_count}"),
                            summary,
                        )
                    };

                let mut tooltip_lines = vec![subj.parameters.name.clone()];
                if !has_interrogations {
                    tooltip_lines.push("Matière sans colle".to_string());
                }
                tooltip_lines.push(enrollment_summary.clone());
                tooltip_lines.push("Cliquer pour gérer la matière".to_string());

                SubjectColumn {
                    subject_id,
                    name: subj.parameters.name.clone(),
                    has_interrogations,
                    active_period_count,
                    all_periods_inactive,
                    has_partial_periods: false,
                    periods_label,
                    enrollment_summary,
                    header_tooltip: tooltip_lines.join("\n"),
                }
            })
            .collect();

        // 3. Build student rows and single-period cells.
        let students: Vec<StudentRow> = sorted_students
            .into_iter()
            .map(|(student_id, student)| {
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
                let excluded_period_count = excluded_period_indices.len();
                let all_periods_excluded =
                    period_count > 0 && excluded_period_count == period_count;

                let excluded_on_period = student.excluded_periods.contains(&period_id);
                let presence_badge =
                    excluded_on_period.then_some(StudentPresenceBadge::AbsentOnPeriod);

                let row_tooltip = format_student_row_tooltip(
                    &full_name,
                    email.as_deref(),
                    tel.as_deref(),
                    &excluded_period_indices,
                    all_periods_excluded,
                );

                let cells: Vec<StudentCell> = ordered_subjects
                    .iter()
                    .map(|&(subject_id, subj)| {
                        let state =
                            if excluded_on_period || subj.excluded_periods.contains(&period_id) {
                                CellState::Unavailable
                            } else if params
                                .assignments
                                .students(period_id, subject_id)
                                .is_some_and(|set| set.contains(&student_id))
                            {
                                CellState::All
                            } else {
                                CellState::None
                            };
                        StudentCell {
                            student_id,
                            subject_id,
                            state,
                        }
                    })
                    .collect();

                StudentRow {
                    student_id,
                    surname,
                    firstname,
                    full_name,
                    email,
                    tel,
                    excluded_period_count,
                    all_periods_excluded,
                    is_dimmed: excluded_on_period,
                    presence_badge,
                    row_tooltip,
                    cells,
                }
            })
            .collect();

        Self {
            period_count,
            period_scope: Some(PeriodScope {
                period_id,
                period_index,
                title,
                in_label,
                full_label,
            }),
            subjects,
            students,
        }
    }

    pub fn cell_tooltip(&self, row_idx: usize, col_idx: usize) -> String {
        let row = &self.students[row_idx];
        let col = &self.subjects[col_idx];
        let state = &row.cells[col_idx].state;

        if let Some(scope) = &self.period_scope {
            let header = format!("{} · {}", row.full_name, col.name);
            let in_period = &scope.in_label;
            match state {
                CellState::All => {
                    format!("{header}\nInscrit en {in_period}\nCliquer pour modifier")
                }
                CellState::None => {
                    format!("{header}\nNon inscrit en {in_period}\nCliquer pour modifier")
                }
                CellState::Unavailable => {
                    let reason = match (row.is_dimmed, col.all_periods_inactive) {
                        (true, true) => {
                            format!("Élève absent et matière inactive en {in_period}")
                        }
                        (true, false) => format!("Élève absent en {in_period}"),
                        (false, true) => format!("Matière inactive en {in_period}"),
                        (false, false) => format!("Indisponible en {in_period}"),
                    };
                    format!("{header}\n{reason}\nCliquer pour voir le détail")
                }
                CellState::Partial { .. } => {
                    state.tooltip(&row.full_name, &col.name, self.period_count)
                }
            }
        } else {
            state.tooltip(&row.full_name, &col.name, self.period_count)
        }
    }

    pub fn find_student(&self, student_id: StudentId) -> Option<usize> {
        self.students
            .iter()
            .position(|r| r.student_id == student_id)
    }

    pub fn find_subject(&self, subject_id: SubjectId) -> Option<usize> {
        self.subjects
            .iter()
            .position(|c| c.subject_id == subject_id)
    }

    pub fn find_cell(
        &self,
        student_id: StudentId,
        subject_id: SubjectId,
    ) -> Option<(usize, usize)> {
        let row = self.find_student(student_id)?;
        let col = self.find_subject(subject_id)?;
        Some((row, col))
    }

    /// Summary string for the `Élèves` corner header popover and tooltip.
    pub fn students_header_summary(&self) -> String {
        if let Some(scope) = &self.period_scope {
            let total = self.students.len();
            let absent_on_period = self.students.iter().filter(|r| r.is_dimmed).count();
            let count_str = match total {
                0 => "Aucun élève".to_string(),
                1 => "1 élève".to_string(),
                n => format!("{n} élèves"),
            };
            return if absent_on_period == 0 {
                count_str
            } else if absent_on_period == 1 {
                format!("{count_str} · 1 absent en {}", scope.in_label)
            } else {
                format!(
                    "{count_str} · {absent_on_period} absents en {}",
                    scope.in_label
                )
            };
        }
        let partial_absences = self
            .students
            .iter()
            .filter(|r| r.excluded_period_count > 0)
            .count();
        format_students_header_summary(self.students.len(), partial_absences)
    }
}

pub(crate) fn format_students_header_summary(total: usize, partial_absences: usize) -> String {
    let count_str = match total {
        0 => "Aucun élève".to_string(),
        1 => "1 élève".to_string(),
        n => format!("{n} élèves"),
    };

    if partial_absences == 0 {
        count_str
    } else if partial_absences == 1 {
        format!("{count_str} · 1 absent sur certaines périodes")
    } else {
        format!("{count_str} · {partial_absences} absents sur certaines périodes")
    }
}

/// Summary string for the `Élèves` corner header popover and tooltip,
/// computed directly from the document [`Parameters`].
pub(crate) fn students_header_summary(params: &Parameters) -> String {
    let total = params.students.student_map.len();
    let partial_absences = params
        .students
        .student_map
        .iter()
        .filter(|(_, st)| {
            params
                .periods
                .period_ids()
                .any(|pid| st.excluded_periods.contains(&pid))
        })
        .count();
    format_students_header_summary(total, partial_absences)
}

/// Format the multi-line tooltip for a student row header (name, optional contact details,
/// optional period absence summary, and click action hint).
pub(crate) fn format_student_row_tooltip(
    full_name: &str,
    email: Option<&str>,
    tel: Option<&str>,
    excluded_period_indices: &[usize],
    all_periods_excluded: bool,
) -> String {
    let mut tooltip_lines = vec![full_name.to_string()];
    if let Some(email_str) = email {
        tooltip_lines.push(format!("E-mail : {email_str}"));
    }
    if let Some(tel_str) = tel {
        tooltip_lines.push(format!("Téléphone : {tel_str}"));
    }
    if all_periods_excluded {
        tooltip_lines.push("Absent sur toutes les périodes".to_string());
    } else if !excluded_period_indices.is_empty() {
        let labels: Vec<String> = excluded_period_indices
            .iter()
            .map(|&idx| format!("Période {}", idx + 1))
            .collect();
        tooltip_lines.push(format!("Absent sur : {}", labels.join(", ")));
    }
    tooltip_lines.push("Cliquer pour gérer l'élève".to_string());
    tooltip_lines.join("\n")
}

fn format_compact_period_indices(indices: &[usize], total_period_count: usize) -> String {
    if indices.len() <= 3 {
        indices
            .iter()
            .map(|&idx| format!("P{}", idx + 1))
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        format!("{}/{}", indices.len(), total_period_count)
    }
}

fn compute_cell_state(
    params: &Parameters,
    ordered_periods: &[PeriodId],
    student_id: StudentId,
    student: &collomatique_state_colloscopes::students::Student,
    subject_id: SubjectId,
    subject: &collomatique_state_colloscopes::subjects::Subject,
) -> CellState {
    let mut common_active_count = 0usize;
    let mut assigned_period_indices = Vec::new();

    for (idx, &period_id) in ordered_periods.iter().enumerate() {
        if student.excluded_periods.contains(&period_id)
            || subject.excluded_periods.contains(&period_id)
        {
            continue;
        }
        common_active_count += 1;
        if params
            .assignments
            .students(period_id, subject_id)
            .is_some_and(|set| set.contains(&student_id))
        {
            assigned_period_indices.push(idx);
        }
    }

    if common_active_count == 0 {
        CellState::Unavailable
    } else if assigned_period_indices.is_empty() {
        CellState::None
    } else if assigned_period_indices.len() == ordered_periods.len() {
        CellState::All
    } else {
        CellState::Partial {
            assigned_period_indices,
            total_period_count: ordered_periods.len(),
        }
    }
}

/// Format a human-readable enrollment summary for `subject_id` across its active periods.
pub(crate) fn format_subject_enrollment_summary(
    params: &Parameters,
    subject_id: SubjectId,
) -> String {
    let Some(subject) = params.subjects.find_subject(subject_id) else {
        return String::new();
    };
    let ordered_periods: Vec<PeriodId> = params.periods.period_ids().collect();
    if ordered_periods.is_empty() {
        return "Aucune période configurée".to_string();
    }

    let active_periods: Vec<PeriodId> = ordered_periods
        .into_iter()
        .filter(|pid| !subject.excluded_periods.contains(pid))
        .collect();
    if active_periods.is_empty() {
        return "Matière inactive sur toutes les périodes".to_string();
    }

    if params.students.student_map.is_empty() {
        return "Aucun élève enregistré".to_string();
    }

    let mut per_period_stats: Vec<(usize, usize, Vec<StudentId>)> =
        Vec::with_capacity(active_periods.len());
    for &period_id in &active_periods {
        let present_count = params
            .students
            .student_map
            .iter()
            .filter(|(_, st)| !st.excluded_periods.contains(&period_id))
            .count();
        let enrolled: Vec<StudentId> = params
            .assignments
            .students(period_id, subject_id)
            .map(|set| set.iter().copied().collect())
            .unwrap_or_default();
        per_period_stats.push((enrolled.len(), present_count, enrolled));
    }

    let (first_enrolled_count, first_present_count, first_enrolled) = &per_period_stats[0];
    let uniform = per_period_stats.iter().all(|(ec, pc, enrolled)| {
        ec == first_enrolled_count && pc == first_present_count && enrolled == first_enrolled
    });

    if !uniform {
        return "Inscriptions variables selon les périodes".to_string();
    }

    if *first_present_count == 0 {
        return "Aucun élève présent sur les périodes actives".to_string();
    }

    if *first_present_count == 1 {
        format!("{first_enrolled_count} / 1 élève inscrit")
    } else {
        format!("{first_enrolled_count} / {first_present_count} élèves inscrits")
    }
}

/// Checks whether "Inscrire tous les élèves" is currently actionable for `subject_id`.
/// Returns `Ok(())` when at least one `(active period, present student)` pair is not yet enrolled,
/// or `Err(reason_tooltip)` explaining why the action is insensitive.
pub(crate) fn subject_bulk_enroll_availability(
    params: &Parameters,
    subject_id: SubjectId,
) -> Result<(), &'static str> {
    let Some(subject) = params.subjects.find_subject(subject_id) else {
        return Err("Matière introuvable");
    };
    if params.students.student_map.is_empty() {
        return Err("Aucun élève enregistré");
    }
    if params.periods.is_empty() {
        return Err("Aucune période configurée");
    }
    let active_periods: Vec<PeriodId> = params
        .periods
        .period_ids()
        .filter(|pid| !subject.excluded_periods.contains(pid))
        .collect();
    if active_periods.is_empty() {
        return Err("Matière inactive sur toutes les périodes");
    }

    let mut any_available_slot = false;
    let mut any_missing_enrollment = false;
    for period_id in active_periods {
        let enrolled = params.assignments.students(period_id, subject_id);
        for (student_id, student) in params.students.student_map.iter() {
            if student.excluded_periods.contains(&period_id) {
                continue;
            }
            any_available_slot = true;
            if !enrolled.is_some_and(|set| set.contains(&student_id)) {
                any_missing_enrollment = true;
                break;
            }
        }
        if any_missing_enrollment {
            break;
        }
    }

    if !any_available_slot {
        Err("Aucun élève présent sur les périodes actives")
    } else if !any_missing_enrollment {
        Err("Tous les élèves sont déjà inscrits")
    } else {
        Ok(())
    }
}

/// Checks whether "Désinscrire tous les élèves" is currently actionable for `subject_id`.
/// Returns `Ok(())` when at least one student is enrolled on at least one period,
/// or `Err(reason_tooltip)` explaining why the action is insensitive.
pub(crate) fn subject_bulk_unenroll_availability(
    params: &Parameters,
    subject_id: SubjectId,
) -> Result<(), &'static str> {
    let Some(subject) = params.subjects.find_subject(subject_id) else {
        return Err("Matière introuvable");
    };
    let has_any_enrollment = params
        .periods
        .period_ids()
        .filter(|pid| !subject.excluded_periods.contains(pid))
        .any(|pid| {
            params
                .assignments
                .students(pid, subject_id)
                .is_some_and(|set| !set.is_empty())
        });
    if has_any_enrollment {
        Ok(())
    } else {
        Err("Aucun élève inscrit dans cette matière")
    }
}

/// Checks whether "Inscrire tous les élèves" is currently actionable for `(period_id, subject_id)`.
pub(crate) fn subject_bulk_enroll_availability_for_period(
    params: &Parameters,
    period_id: PeriodId,
    subject_id: SubjectId,
) -> Result<(), &'static str> {
    let Some(subject) = params.subjects.find_subject(subject_id) else {
        return Err("Matière introuvable");
    };
    if subject.excluded_periods.contains(&period_id) {
        return Err("La matière est inactive sur cette période");
    }

    let enrolled = params.assignments.students(period_id, subject_id);
    let mut any_present = false;
    let mut any_missing_enrollment = false;
    for (student_id, student) in params.students.student_map.iter() {
        if student.excluded_periods.contains(&period_id) {
            continue;
        }
        any_present = true;
        if !enrolled.is_some_and(|set| set.contains(&student_id)) {
            any_missing_enrollment = true;
            break;
        }
    }

    if !any_present {
        Err("Aucun élève présent sur cette période")
    } else if !any_missing_enrollment {
        Err("Tous les élèves présents sont déjà inscrits sur cette période")
    } else {
        Ok(())
    }
}

/// Checks whether "Désinscrire tous les élèves" is currently actionable for `(period_id, subject_id)`.
pub(crate) fn subject_bulk_unenroll_availability_for_period(
    params: &Parameters,
    period_id: PeriodId,
    subject_id: SubjectId,
) -> Result<(), &'static str> {
    let Some(subject) = params.subjects.find_subject(subject_id) else {
        return Err("Matière introuvable");
    };
    if subject.excluded_periods.contains(&period_id) {
        return Err("La matière est inactive sur cette période");
    }

    let has_any_enrollment = params
        .assignments
        .students(period_id, subject_id)
        .is_some_and(|set| !set.is_empty());
    if has_any_enrollment {
        Ok(())
    } else {
        Err("Aucun élève inscrit sur cette période")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use collomatique_state::InMemoryData;
    use collomatique_state_colloscopes::ids::{NewId, PeriodId, StudentId, SubjectId};
    use collomatique_state_colloscopes::students::Student;
    use collomatique_state_colloscopes::subjects::{
        Subject, SubjectInterrogationParameters, SubjectParameters,
    };
    use collomatique_state_colloscopes::{
        AssignmentOp, Data, Op, PeriodOp, PersonWithContact, StudentOp, SubjectOp,
    };
    use non_empty_string::NonEmptyString;

    use super::*;

    fn apply(data: &mut Data, op: Op) -> Option<NewId> {
        let (annotated, new_id) = data.annotate(op);
        data.apply(&annotated)
            .unwrap_or_else(|e| panic!("test setup op failed: {e}"));
        new_id
    }

    fn add_period_after(data: &mut Data, after: Option<PeriodId>) -> PeriodId {
        let op = match after {
            None => PeriodOp::AddFront,
            Some(prev) => PeriodOp::AddAfter(prev),
        };
        match apply(data, Op::Period(op)) {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        }
    }

    fn add_student(
        data: &mut Data,
        surname: &str,
        firstname: &str,
        excluded_periods: BTreeSet<PeriodId>,
    ) -> StudentId {
        match apply(
            data,
            Op::Student(StudentOp::Add(Student {
                desc: PersonWithContact {
                    surname: surname.into(),
                    firstname: firstname.into(),
                    tel: None,
                    email: None,
                },
                excluded_periods,
            })),
        ) {
            Some(NewId::StudentId(id)) => id,
            other => panic!("expected StudentId, got {other:?}"),
        }
    }

    fn add_subject(
        data: &mut Data,
        after: Option<SubjectId>,
        name: &str,
        with_interrogations: bool,
        excluded_periods: BTreeSet<PeriodId>,
    ) -> SubjectId {
        match apply(
            data,
            Op::Subject(SubjectOp::AddAfter(
                after,
                Subject {
                    parameters: SubjectParameters {
                        name: name.into(),
                        interrogation_parameters: with_interrogations
                            .then(SubjectInterrogationParameters::default),
                    },
                    excluded_periods,
                    week_pattern: None,
                },
            )),
        ) {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        }
    }

    #[test]
    fn students_sorted_and_subjects_preserve_order_including_non_interrogation() {
        let mut data = Data::new();
        let s_zola = add_student(&mut data, "Zola", "Alice", BTreeSet::new());
        let s_adam_b = add_student(&mut data, "Adam", "Bruno", BTreeSet::new());
        let s_adam_a = add_student(&mut data, "Adam", "Alice", BTreeSet::new());

        let subj_maths = add_subject(&mut data, None, "Maths", true, BTreeSet::new());
        let subj_eps = add_subject(&mut data, Some(subj_maths), "EPS", false, BTreeSet::new());
        let subj_phys = add_subject(&mut data, Some(subj_eps), "Physique", true, BTreeSet::new());

        let model = StudentsGridModel::from_document(&data.get_inner_data().params);
        assert_eq!(model.period_count, 0);

        let student_ids: Vec<StudentId> = model.students.iter().map(|r| r.student_id).collect();
        assert_eq!(student_ids, vec![s_adam_a, s_adam_b, s_zola]);

        let subject_ids: Vec<SubjectId> = model.subjects.iter().map(|c| c.subject_id).collect();
        assert_eq!(subject_ids, vec![subj_maths, subj_eps, subj_phys]);
        assert!(model.subjects[0].has_interrogations);
        assert!(!model.subjects[1].has_interrogations);
        assert!(model.subjects[2].has_interrogations);

        // With 0 periods, every cell is Unavailable.
        for row in &model.students {
            assert!(!row.all_periods_excluded);
            for cell in &row.cells {
                assert_eq!(cell.state, CellState::Unavailable);
            }
        }
        assert_eq!(model.students_header_summary(), "3 élèves");
    }

    #[test]
    fn cell_states_cover_unavailable_none_all_and_partial_labels() {
        let mut data = Data::new();
        let p1 = add_period_after(&mut data, None);
        let p2 = add_period_after(&mut data, Some(p1));
        let p3 = add_period_after(&mut data, Some(p2));
        let p4 = add_period_after(&mut data, Some(p3));
        let p5 = add_period_after(&mut data, Some(p4));
        let p6 = add_period_after(&mut data, Some(p5));

        let subj_all = add_subject(&mut data, None, "Maths", true, BTreeSet::new());
        let subj_p1_only = add_subject(
            &mut data,
            Some(subj_all),
            "Option P1",
            false,
            BTreeSet::from([p2, p3, p4, p5, p6]),
        );
        let subj_inactive = add_subject(
            &mut data,
            Some(subj_p1_only),
            "Inactive",
            true,
            BTreeSet::from([p1, p2, p3, p4, p5, p6]),
        );

        let st_all = add_student(&mut data, "Alpha", "Alice", BTreeSet::new());
        let st_none = add_student(&mut data, "Beta", "Bob", BTreeSet::new());
        let st_partial_short = add_student(&mut data, "Gamma", "Claire", BTreeSet::new());
        let st_partial_long = add_student(&mut data, "Delta", "David", BTreeSet::new());
        let st_absent_p1 = add_student(&mut data, "Epsilon", "Eve", BTreeSet::from([p1]));
        let st_absent_all = add_student(
            &mut data,
            "Zeta",
            "Frank",
            BTreeSet::from([p1, p2, p3, p4, p5, p6]),
        );

        // Enroll st_all on all 6 periods in Maths.
        // Enroll st_partial_short on p1 and p3 in Maths -> "P1, P3".
        // Enroll st_partial_long on p1, p2, p4, p5 in Maths -> "4/6".
        for p in [p1, p2, p3, p4, p5, p6] {
            let mut set = BTreeSet::from([st_all]);
            if p == p1 || p == p3 {
                set.insert(st_partial_short);
            }
            if p == p1 || p == p2 || p == p4 || p == p5 {
                set.insert(st_partial_long);
            }
            if p != p1 {
                set.insert(st_absent_p1);
            }
            apply(
                &mut data,
                Op::Assignment(AssignmentOp::SetRow(p, subj_all, set)),
            );
        }

        // Enroll st_all on p1 in Option P1.
        apply(
            &mut data,
            Op::Assignment(AssignmentOp::SetRow(
                p1,
                subj_p1_only,
                BTreeSet::from([st_all]),
            )),
        );

        let model = StudentsGridModel::from_document(&data.get_inner_data().params);
        assert_eq!(model.period_count, 6);
        assert!(model.subjects[2].all_periods_inactive);
        assert!(!model.subjects[0].all_periods_inactive);
        assert_eq!(model.subjects[0].periods_label, "P1, P2, P3, P4, P5, P6");
        assert!(!model.subjects[0].has_partial_periods);
        assert_eq!(model.subjects[1].periods_label, "P1");
        assert!(model.subjects[1].has_partial_periods);
        assert_eq!(model.subjects[2].periods_label, "Inactive");
        assert!(!model.subjects[2].has_partial_periods);

        let cell = |st: StudentId, subj: SubjectId| {
            let (r, c) = model.find_cell(st, subj).unwrap();
            &model.students[r].cells[c].state
        };

        assert_eq!(cell(st_all, subj_all), &CellState::All);
        assert_eq!(cell(st_none, subj_all), &CellState::None);
        assert_eq!(
            cell(st_partial_short, subj_all),
            &CellState::Partial {
                assigned_period_indices: vec![0, 2],
                total_period_count: 6,
            }
        );
        assert_eq!(
            cell(st_partial_short, subj_all).partial_label().as_deref(),
            Some("P1, P3")
        );

        assert_eq!(
            cell(st_partial_long, subj_all),
            &CellState::Partial {
                assigned_period_indices: vec![0, 1, 3, 4],
                total_period_count: 6,
            }
        );
        assert_eq!(
            cell(st_partial_long, subj_all).partial_label().as_deref(),
            Some("4/6")
        );

        // st_absent_p1 is enrolled on all 5 periods they are present, but absent on p1 -> Partial ("5/6"), not All.
        assert_eq!(
            cell(st_absent_p1, subj_all),
            &CellState::Partial {
                assigned_period_indices: vec![1, 2, 3, 4, 5],
                total_period_count: 6,
            }
        );
        assert_eq!(
            cell(st_absent_p1, subj_all).partial_label().as_deref(),
            Some("5/6")
        );

        // st_absent_p1 has no common active period with subj_p1_only -> Unavailable.
        assert_eq!(cell(st_absent_p1, subj_p1_only), &CellState::Unavailable);
        // st_all is enrolled on p1 (the only active period of subj_p1_only), out of 6 total periods -> Partial ("P1"), not All.
        assert_eq!(
            cell(st_all, subj_p1_only),
            &CellState::Partial {
                assigned_period_indices: vec![0],
                total_period_count: 6,
            }
        );
        assert_eq!(
            cell(st_all, subj_p1_only).partial_label().as_deref(),
            Some("P1")
        );
        // subj_inactive has 0 active periods -> Unavailable for everyone.
        assert_eq!(cell(st_all, subj_inactive), &CellState::Unavailable);
        // st_absent_all is excluded from all periods -> Unavailable for every subject & dimmed row.
        assert_eq!(cell(st_absent_all, subj_all), &CellState::Unavailable);
        assert!(model.students[model.find_student(st_absent_all).unwrap()].all_periods_excluded);
        assert!(!model.students[model.find_student(st_absent_p1).unwrap()].all_periods_excluded);
        assert_eq!(
            model.students_header_summary(),
            "6 élèves · 2 absents sur certaines périodes"
        );
    }

    #[test]
    fn enrollment_summary_and_bulk_availability() {
        let mut data = Data::new();
        let p1 = add_period_after(&mut data, None);
        let p2 = add_period_after(&mut data, Some(p1));
        let subj = add_subject(&mut data, None, "Maths", true, BTreeSet::new());

        let params = &data.get_inner_data().params;
        assert_eq!(
            format_subject_enrollment_summary(params, subj),
            "Aucun élève enregistré"
        );
        assert!(subject_bulk_enroll_availability(params, subj).is_err());
        assert!(subject_bulk_unenroll_availability(params, subj).is_err());

        let st1 = add_student(&mut data, "Alpha", "Alice", BTreeSet::new());
        let st2 = add_student(&mut data, "Beta", "Bob", BTreeSet::new());

        // Initially 0 / 2 enrolled on both periods.
        let params = &data.get_inner_data().params;
        assert_eq!(
            format_subject_enrollment_summary(params, subj),
            "0 / 2 élèves inscrits"
        );
        assert!(subject_bulk_enroll_availability(params, subj).is_ok());
        assert!(subject_bulk_unenroll_availability(params, subj).is_err());

        // Enroll st1 on p1 only -> variable across periods.
        apply(
            &mut data,
            Op::Assignment(AssignmentOp::SetRow(p1, subj, BTreeSet::from([st1]))),
        );
        let params = &data.get_inner_data().params;
        assert_eq!(
            format_subject_enrollment_summary(params, subj),
            "Inscriptions variables selon les périodes"
        );
        assert!(subject_bulk_enroll_availability(params, subj).is_ok());
        assert!(subject_bulk_unenroll_availability(params, subj).is_ok());

        // Enroll both students on both periods -> 2 / 2 and enroll-all becomes insensitive.
        for p in [p1, p2] {
            apply(
                &mut data,
                Op::Assignment(AssignmentOp::SetRow(p, subj, BTreeSet::from([st1, st2]))),
            );
        }
        let params = &data.get_inner_data().params;
        assert_eq!(
            format_subject_enrollment_summary(params, subj),
            "2 / 2 élèves inscrits"
        );
        assert_eq!(
            subject_bulk_enroll_availability(params, subj),
            Err("Tous les élèves sont déjà inscrits")
        );
        assert!(subject_bulk_unenroll_availability(params, subj).is_ok());
    }

    #[test]
    fn student_tooltip_includes_contact_and_has_no_em_dashes() {
        let mut data = Data::new();
        let p1 = add_period_after(&mut data, None);
        let _p2 = add_period_after(&mut data, Some(p1));
        apply(
            &mut data,
            Op::Student(StudentOp::Add(Student {
                desc: PersonWithContact {
                    surname: "Curie".into(),
                    firstname: "Marie".into(),
                    tel: Some(NonEmptyString::new("0601020304".into()).unwrap()),
                    email: Some(NonEmptyString::new("marie@example.com".into()).unwrap()),
                },
                excluded_periods: BTreeSet::from([p1]),
            })),
        );
        let subj = add_subject(&mut data, None, "Physique", true, BTreeSet::new());

        let model = StudentsGridModel::from_document(&data.get_inner_data().params);
        let row = &model.students[0];
        assert!(row.row_tooltip.contains("marie@example.com"));
        assert!(row.row_tooltip.contains("0601020304"));
        assert!(row.row_tooltip.contains("Période 1"));
        assert!(!row.row_tooltip.contains('—') && !row.row_tooltip.contains('―'));

        let col = &model.subjects[model.find_subject(subj).unwrap()];
        assert!(!col.header_tooltip.contains('—') && !col.header_tooltip.contains('―'));

        let summary = model.students_header_summary();
        assert!(!summary.contains('—') && !summary.contains('―'));
    }

    #[test]
    fn compute_student_presence_badge_covers_all_cases() {
        use collomatique_state::Id;

        let p1 = unsafe { PeriodId::new(1) };
        let p2 = unsafe { PeriodId::new(2) };
        let p3 = unsafe { PeriodId::new(3) };
        let p4 = unsafe { PeriodId::new(4) };
        let p5 = unsafe { PeriodId::new(5) };
        let p6 = unsafe { PeriodId::new(6) };

        // 0 periods -> None
        assert_eq!(compute_student_presence_badge(&[], &BTreeSet::new()), None);

        // All periods present -> None
        assert_eq!(
            compute_student_presence_badge(&[p1, p2, p3], &BTreeSet::new()),
            None
        );

        // 1 of 3 periods (only P2 present) -> Partial("P2")
        let badge_one = compute_student_presence_badge(&[p1, p2, p3], &BTreeSet::from([p1, p3]));
        assert_eq!(badge_one, Some(StudentPresenceBadge::Partial("P2".into())));
        assert_eq!(badge_one.as_ref().unwrap().label(), "P2");

        // 2 of 3 periods (P1 and P3 present) -> Partial("P1, P3")
        let badge_two = compute_student_presence_badge(&[p1, p2, p3], &BTreeSet::from([p2]));
        assert_eq!(
            badge_two,
            Some(StudentPresenceBadge::Partial("P1, P3".into()))
        );
        assert_eq!(badge_two.as_ref().unwrap().label(), "P1, P3");

        // 4 of 6 periods -> Partial("4/6")
        let badge_four =
            compute_student_presence_badge(&[p1, p2, p3, p4, p5, p6], &BTreeSet::from([p2, p5]));
        assert_eq!(
            badge_four,
            Some(StudentPresenceBadge::Partial("4/6".into()))
        );
        assert_eq!(badge_four.as_ref().unwrap().label(), "4/6");

        // 0 of 2 periods -> None ("Aucune")
        let badge_none = compute_student_presence_badge(&[p1, p2], &BTreeSet::from([p1, p2]));
        assert_eq!(badge_none, Some(StudentPresenceBadge::None));
        assert_eq!(badge_none.as_ref().unwrap().label(), "Aucune");
    }

    #[test]
    fn students_grid_model_populates_presence_badge() {
        let mut data = Data::new();
        let p1 = add_period_after(&mut data, None);
        let p2 = add_period_after(&mut data, Some(p1));
        let p3 = add_period_after(&mut data, Some(p2));

        let st_all = add_student(&mut data, "Alpha", "Alice", BTreeSet::new());
        let st_partial = add_student(&mut data, "Beta", "Bob", BTreeSet::from([p2]));
        let st_none = add_student(&mut data, "Gamma", "Claire", BTreeSet::from([p1, p2, p3]));

        let model = StudentsGridModel::from_document(&data.get_inner_data().params);
        assert_eq!(
            model.students[model.find_student(st_all).unwrap()].presence_badge,
            None
        );
        assert_eq!(
            model.students[model.find_student(st_partial).unwrap()].presence_badge,
            Some(StudentPresenceBadge::Partial("P1, P3".into()))
        );
        assert_eq!(
            model.students[model.find_student(st_none).unwrap()].presence_badge,
            Some(StudentPresenceBadge::None)
        );
    }

    #[test]
    fn per_period_bulk_availability_checks_subject_presence_and_enrollments() {
        use collomatique_state::Id;

        let mut data = Data::new();
        let p1 = add_period_after(&mut data, None);
        let p2 = add_period_after(&mut data, Some(p1));
        let p3 = add_period_after(&mut data, Some(p2));

        let subj = add_subject(&mut data, None, "Maths", true, BTreeSet::from([p3]));
        let missing_subj = unsafe { SubjectId::new(999_999) };

        // Missing subject
        let params = &data.get_inner_data().params;
        assert_eq!(
            subject_bulk_enroll_availability_for_period(params, p1, missing_subj),
            Err("Matière introuvable")
        );
        assert_eq!(
            subject_bulk_unenroll_availability_for_period(params, p1, missing_subj),
            Err("Matière introuvable")
        );

        // Inactive subject on p3
        assert_eq!(
            subject_bulk_enroll_availability_for_period(params, p3, subj),
            Err("La matière est inactive sur cette période")
        );
        assert_eq!(
            subject_bulk_unenroll_availability_for_period(params, p3, subj),
            Err("La matière est inactive sur cette période")
        );

        // No students at all -> 0 present on p1
        assert_eq!(
            subject_bulk_enroll_availability_for_period(params, p1, subj),
            Err("Aucun élève présent sur cette période")
        );
        assert_eq!(
            subject_bulk_unenroll_availability_for_period(params, p1, subj),
            Err("Aucun élève inscrit sur cette période")
        );

        // st1 present on p1 only (absent on p2), st2 absent on p2 as well -> 0 present on p2
        let st1 = add_student(&mut data, "Alpha", "Alice", BTreeSet::from([p2]));
        let st2 = add_student(&mut data, "Beta", "Bob", BTreeSet::from([p2]));
        let params = &data.get_inner_data().params;
        assert_eq!(
            subject_bulk_enroll_availability_for_period(params, p2, subj),
            Err("Aucun élève présent sur cette période")
        );
        assert_eq!(
            subject_bulk_enroll_availability_for_period(params, p1, subj),
            Ok(())
        );
        assert_eq!(
            subject_bulk_unenroll_availability_for_period(params, p1, subj),
            Err("Aucun élève inscrit sur cette période")
        );

        // Enroll st1 on p1 -> partial enrollment on p1: both actions enabled
        apply(
            &mut data,
            Op::Assignment(AssignmentOp::SetRow(p1, subj, BTreeSet::from([st1]))),
        );
        let params = &data.get_inner_data().params;
        assert_eq!(
            subject_bulk_enroll_availability_for_period(params, p1, subj),
            Ok(())
        );
        assert_eq!(
            subject_bulk_unenroll_availability_for_period(params, p1, subj),
            Ok(())
        );

        // Add st3 absent on p1 and enroll st2 on p1 -> all present students on p1 are enrolled
        let _st3 = add_student(&mut data, "Gamma", "Claire", BTreeSet::from([p1]));
        apply(
            &mut data,
            Op::Assignment(AssignmentOp::SetRow(p1, subj, BTreeSet::from([st1, st2]))),
        );
        let params = &data.get_inner_data().params;
        assert_eq!(
            subject_bulk_enroll_availability_for_period(params, p1, subj),
            Err("Tous les élèves présents sont déjà inscrits sur cette période")
        );
        assert_eq!(
            subject_bulk_unenroll_availability_for_period(params, p1, subj),
            Ok(())
        );
    }

    #[test]
    fn from_parameters_for_period_unknown_period_returns_empty_model() {
        use collomatique_state::Id;

        let mut data = Data::new();
        let _p1 = add_period_after(&mut data, None);
        let _st = add_student(&mut data, "Alpha", "Alice", BTreeSet::new());
        let _subj = add_subject(&mut data, None, "Maths", true, BTreeSet::new());

        let unknown = unsafe { PeriodId::new(999_999) };
        let model =
            StudentsGridModel::from_parameters_for_period(&data.get_inner_data().params, unknown);
        assert!(model.period_scope.is_none());
        assert!(model.students.is_empty());
        assert!(model.subjects.is_empty());
    }

    #[test]
    fn from_parameters_for_period_builds_single_period_grid_and_tooltips() {
        let mut data = Data::new();
        let p1 = add_period_after(&mut data, None);
        let p2 = add_period_after(&mut data, Some(p1));

        let subj_active = add_subject(&mut data, None, "Maths", true, BTreeSet::new());
        let subj_inactive_p2 = add_subject(
            &mut data,
            Some(subj_active),
            "Option",
            false,
            BTreeSet::from([p2]),
        );

        // Sorted order: Adam Alice (present), Beta Bob (present), Gamma Claire (absent on p2).
        let st_absent_p2 = add_student(&mut data, "Gamma", "Claire", BTreeSet::from([p2]));
        let st_enrolled = add_student(&mut data, "Adam", "Alice", BTreeSet::new());
        let st_not_enrolled = add_student(&mut data, "Beta", "Bob", BTreeSet::new());

        apply(
            &mut data,
            Op::Assignment(AssignmentOp::SetRow(
                p2,
                subj_active,
                BTreeSet::from([st_enrolled]),
            )),
        );

        let model =
            StudentsGridModel::from_parameters_for_period(&data.get_inner_data().params, p2);

        let scope = model.period_scope.as_ref().expect("period scope present");
        assert_eq!(scope.period_id, p2);
        assert_eq!(scope.period_index, 1);
        assert_eq!(scope.title, "Période 2");
        assert_eq!(scope.in_label, "période 2");
        assert!(scope.full_label.starts_with("Période 2"));

        // Student ordering matches from_document
        let student_ids: Vec<StudentId> = model.students.iter().map(|r| r.student_id).collect();
        assert_eq!(
            student_ids,
            vec![st_enrolled, st_not_enrolled, st_absent_p2]
        );

        // Present vs absent student metadata
        let r_enrolled = model.find_student(st_enrolled).unwrap();
        let r_not_enrolled = model.find_student(st_not_enrolled).unwrap();
        let r_absent = model.find_student(st_absent_p2).unwrap();

        assert!(!model.students[r_enrolled].is_dimmed);
        assert_eq!(model.students[r_enrolled].presence_badge, None);
        assert!(!model.students[r_not_enrolled].is_dimmed);
        assert_eq!(model.students[r_not_enrolled].presence_badge, None);
        assert!(model.students[r_absent].is_dimmed);
        assert_eq!(
            model.students[r_absent].presence_badge,
            Some(StudentPresenceBadge::AbsentOnPeriod)
        );
        assert_eq!(
            model.students[r_absent]
                .presence_badge
                .as_ref()
                .unwrap()
                .label(),
            "Absent"
        );

        // Subject columns: active shows enrolled/present, inactive shows "Inactive"
        let c_active = model.find_subject(subj_active).unwrap();
        let c_inactive = model.find_subject(subj_inactive_p2).unwrap();

        assert!(!model.subjects[c_active].all_periods_inactive);
        assert!(!model.subjects[c_active].has_partial_periods);
        assert_eq!(model.subjects[c_active].periods_label, "1/2");
        assert!(
            model.subjects[c_active]
                .header_tooltip
                .contains("en période 2")
        );
        assert!(model.subjects[c_active].header_tooltip.contains("1 / 2"));

        assert!(model.subjects[c_inactive].all_periods_inactive);
        assert!(!model.subjects[c_inactive].has_partial_periods);
        assert_eq!(model.subjects[c_inactive].periods_label, "Inactive");
        assert!(
            model.subjects[c_inactive]
                .header_tooltip
                .contains("Matière inactive en période 2")
        );

        // Cell states
        assert_eq!(
            model.students[r_enrolled].cells[c_active].state,
            CellState::All
        );
        assert_eq!(
            model.students[r_not_enrolled].cells[c_active].state,
            CellState::None
        );
        assert_eq!(
            model.students[r_absent].cells[c_active].state,
            CellState::Unavailable
        );
        assert_eq!(
            model.students[r_enrolled].cells[c_inactive].state,
            CellState::Unavailable
        );
        assert_eq!(
            model.students[r_absent].cells[c_inactive].state,
            CellState::Unavailable
        );

        // Single-period cell tooltips
        assert_eq!(
            model.cell_tooltip(r_enrolled, c_active),
            "Alice Adam · Maths\nInscrit en période 2\nCliquer pour modifier"
        );
        assert_eq!(
            model.cell_tooltip(r_not_enrolled, c_active),
            "Bob Beta · Maths\nNon inscrit en période 2\nCliquer pour modifier"
        );
        assert_eq!(
            model.cell_tooltip(r_absent, c_active),
            "Claire Gamma · Maths\nÉlève absent en période 2\nCliquer pour voir le détail"
        );
        assert_eq!(
            model.cell_tooltip(r_enrolled, c_inactive),
            "Alice Adam · Option\nMatière inactive en période 2\nCliquer pour voir le détail"
        );
        assert_eq!(
            model.cell_tooltip(r_absent, c_inactive),
            "Claire Gamma · Option\nÉlève absent et matière inactive en période 2\nCliquer pour voir le détail"
        );

        // Header summary and no em-dashes
        assert_eq!(
            model.students_header_summary(),
            "3 élèves · 1 absent en période 2"
        );
        for col in &model.subjects {
            assert!(!col.header_tooltip.contains('—') && !col.header_tooltip.contains('―'));
        }
    }
}
