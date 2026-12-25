//! Pure data model, cell summary/tooltip formatting, and dialog payload builders
//! for the `Exceptions aux incompatibilités` canvas panel.

use std::collections::{BTreeMap, BTreeSet};

use collomatique_state_colloscopes::assignments::Assignments;
use collomatique_state_colloscopes::incompats::Incompats;
use collomatique_state_colloscopes::periods::Periods;
use collomatique_state_colloscopes::students::Students;
use collomatique_state_colloscopes::subjects::Subjects;
use collomatique_state_colloscopes::weeks::Weeks;
use collomatique_state_colloscopes::{IncompatId, IncompatLevel, PeriodId, StudentId, SubjectId};

use crate::editor::duplicate_period_dialog::{
    DuplicateCell, DuplicatePeriodColumn, DuplicatePeriodDialogData, DuplicatePeriodRow,
};

/// Single applicable incompatibility item for a student in a subject on a period.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StudentIncompatItem {
    pub incompat_id: IncompatId,
    pub name: String,
    pub default_level: IncompatLevel,
    pub override_level: Option<IncompatLevel>,
}

/// Group of applicable incompatibilities for a student under one subject on a period.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StudentSubjectIncompats {
    pub subject_id: SubjectId,
    pub subject_name: String,
    pub incompats: Vec<StudentIncompatItem>,
}

/// One active override row displayed in the cell summary popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CellOverrideSummaryRow {
    pub label: String,
    pub level_label: &'static str,
}

/// Content of an active `(student, period)` cell where the student has at least
/// one applicable incompatibility.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActiveCellData {
    pub subjects: Vec<StudentSubjectIncompats>,
    pub override_count: usize,
    pub summary: String,
    pub tooltip: String,
}

impl ActiveCellData {
    pub fn applicable_incompat_count(&self) -> usize {
        self.subjects.iter().map(|s| s.incompats.len()).sum()
    }

    pub fn active_override_rows(&self) -> Vec<CellOverrideSummaryRow> {
        let mut rows = Vec::with_capacity(self.override_count);
        for subject in &self.subjects {
            for item in &subject.incompats {
                if let Some(level) = item.override_level {
                    rows.push(CellOverrideSummaryRow {
                        label: format!(
                            "{} · {}",
                            subject.subject_name,
                            incompat_display_name(&item.name)
                        ),
                        level_label: format_incompat_level_title(level),
                    });
                }
            }
        }
        rows
    }
}

/// State of a `(student, period)` cell in the exceptions table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExceptionCell {
    /// Student has no applicable incompatibility on this period.
    Inactive,
    /// Student is enrolled in at least one active subject with incompatibilities.
    Active(ActiveCellData),
}

impl ExceptionCell {
    pub fn is_clickable(&self) -> bool {
        matches!(self, Self::Active(_))
    }

    pub fn as_active(&self) -> Option<&ActiveCellData> {
        match self {
            Self::Inactive => None,
            Self::Active(data) => Some(data),
        }
    }
}

/// One student row in the exceptions table, sorted by `(surname, firstname, student_id)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StudentRow {
    pub student_id: StudentId,
    pub surname: String,
    pub firstname: String,
    pub full_name: String,
    pub applicable_incompat_count: usize,
    pub total_override_count: usize,
    pub periods_with_overrides_count: usize,
    pub row_tooltip: String,
}

/// One period column in the exceptions table, in document order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PeriodColumn {
    pub period_id: PeriodId,
    pub period_index: usize,
    pub short_title: String,
    pub subtitle: String,
    pub full_label: String,
    pub concerned_student_count: usize,
    pub override_count: usize,
    pub header_tooltip: String,
    pub can_duplicate: bool,
    pub duplicate_tooltip: String,
}

impl PeriodColumn {
    pub fn summary(&self) -> String {
        format_period_summary(self.concerned_student_count, self.override_count)
    }
}

/// Initial state of an incompatibility across all periods where the student is
/// enrolled in its subject.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AllPeriodsInitialState {
    /// All concerned periods currently share the same stored override value.
    Uniform(Option<IncompatLevel>),
    /// Concerned periods have at least two distinct stored override values.
    Mixed,
}

/// One incompatibility row in the student all-periods modal dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AllPeriodsIncompatItem {
    pub incompat_id: IncompatId,
    pub name: String,
    pub default_level: IncompatLevel,
    pub initial_state: AllPeriodsInitialState,
}

/// One subject group in the student all-periods modal dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AllPeriodsSubjectGroup {
    pub subject_id: SubjectId,
    pub subject_name: String,
    /// Human-readable description of concerned periods (e.g. `"Toutes les périodes"` or `"Période 1, Période 3"`).
    pub periods_description: String,
    pub incompats: Vec<AllPeriodsIncompatItem>,
}

/// Payload for the student all-periods modal dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AllPeriodsDialogData {
    pub student_id: StudentId,
    pub student_name: String,
    pub subjects: Vec<AllPeriodsSubjectGroup>,
}

/// Payload for the student single-period modal dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SinglePeriodDialogData {
    pub period_id: PeriodId,
    pub student_id: StudentId,
    pub student_name: String,
    pub period_short_title: String,
    pub subjects: Vec<StudentSubjectIncompats>,
}

/// Pure data snapshot powering the `Élèves × Périodes` incompatibility exceptions table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct IncompatExceptionsModel {
    pub students: Vec<StudentRow>,
    pub periods: Vec<PeriodColumn>,
    /// Matrix indexed as `cells[student_idx][period_idx]`.
    pub cells: Vec<Vec<ExceptionCell>>,
    pub total_override_count: usize,
    pub incompat_count: usize,
    /// Ordered list of subject IDs that have at least one incompatibility (in `ordered_subject_list` order).
    subject_order: Vec<SubjectId>,
}

pub(crate) fn incompat_display_name(name: &str) -> String {
    if name.is_empty() {
        String::from("(Sans nom)")
    } else {
        name.to_string()
    }
}

pub(crate) fn override_to_dropdown_index(override_level: Option<IncompatLevel>) -> u32 {
    match override_level {
        None => 0,
        Some(IncompatLevel::Hard) => 1,
        Some(IncompatLevel::Soft) => 2,
        Some(IncompatLevel::NotEnforced) => 3,
    }
}

pub(crate) fn dropdown_index_to_override(selected: u32) -> Option<Option<IncompatLevel>> {
    match selected {
        0 => Some(None),
        1 => Some(Some(IncompatLevel::Hard)),
        2 => Some(Some(IncompatLevel::Soft)),
        3 => Some(Some(IncompatLevel::NotEnforced)),
        _ => None,
    }
}

pub(crate) fn format_incompat_level_title(level: IncompatLevel) -> &'static str {
    match level {
        IncompatLevel::Hard => "Stricte",
        IncompatLevel::Soft => "Souple",
        IncompatLevel::NotEnforced => "Non appliquée",
    }
}

pub(crate) fn dropdown_entries(default_level: IncompatLevel) -> [String; 4] {
    let effective = collomatique_ui_text::rendering::render_incompat_level(default_level);
    [
        format!("Par défaut ({effective})"),
        String::from(format_incompat_level_title(IncompatLevel::Hard)),
        String::from(format_incompat_level_title(IncompatLevel::Soft)),
        String::from(format_incompat_level_title(IncompatLevel::NotEnforced)),
    ]
}

pub(crate) fn mixed_dropdown_entries(default_level: IncompatLevel) -> [String; 5] {
    let effective = collomatique_ui_text::rendering::render_incompat_level(default_level);
    [
        String::from("Ne pas modifier (mixte)"),
        format!("Par défaut ({effective})"),
        String::from(format_incompat_level_title(IncompatLevel::Hard)),
        String::from(format_incompat_level_title(IncompatLevel::Soft)),
        String::from(format_incompat_level_title(IncompatLevel::NotEnforced)),
    ]
}

pub(crate) fn format_student_override_summary(
    total_override_count: usize,
    periods_with_overrides_count: usize,
) -> String {
    if total_override_count == 0 {
        return String::from("Aucune exception");
    }
    let exc_word = if total_override_count == 1 {
        "exception"
    } else {
        "exceptions"
    };
    let period_word = if periods_with_overrides_count == 1 {
        "période"
    } else {
        "périodes"
    };
    format!("{total_override_count} {exc_word} sur {periods_with_overrides_count} {period_word}")
}

pub(crate) fn format_period_summary(
    concerned_student_count: usize,
    override_count: usize,
) -> String {
    let student_part = if concerned_student_count == 0 {
        String::from("Aucun élève concerné")
    } else if concerned_student_count == 1 {
        String::from("1 élève concerné")
    } else {
        format!("{concerned_student_count} élèves concernés")
    };
    let exc_part = if override_count == 0 {
        String::from("aucune exception")
    } else if override_count == 1 {
        String::from("1 exception")
    } else {
        format!("{override_count} exceptions")
    };
    format!("{student_part} · {exc_part}")
}

pub(crate) fn format_period_subtitle(
    periods: &Periods,
    weeks: &Weeks,
    period_id: PeriodId,
) -> String {
    let week_count = weeks.week_count_for_period(period_id).unwrap_or(0);
    if week_count == 0 {
        return String::from("Vide");
    }
    let first_week_num = weeks
        .find_period_position_and_first_week(periods, period_id)
        .map(|(_, first)| first)
        .unwrap_or(0);

    match &periods.first_week {
        Some(global_start_date) => {
            let start_date = global_start_date
                .monday()
                .checked_add_days(chrono::Days::new(7 * first_week_num as u64))
                .expect("valid period start date");
            let end_date = start_date
                .checked_add_days(chrono::Days::new(7 * week_count as u64 - 1))
                .expect("valid period end date");
            format!(
                "{} - {}",
                start_date.format("%d/%m"),
                end_date.format("%d/%m")
            )
        }
        None => {
            let start_week = first_week_num + 1;
            let end_week = first_week_num + week_count;
            if start_week == end_week {
                format!("Semaine {start_week}")
            } else {
                format!("Semaines {start_week} à {end_week}")
            }
        }
    }
}

fn format_level_or_default(level: Option<IncompatLevel>, default_level: IncompatLevel) -> String {
    match level {
        None => format!(
            "Par défaut ({})",
            collomatique_ui_text::rendering::render_incompat_level(default_level)
        ),
        Some(l) => collomatique_ui_text::rendering::render_incompat_level(l).to_string(),
    }
}

/// Compute the compact cell summary for a set of applicable subject incompats
/// given a lookup for each incompat's override level.
fn compute_cell_summary(
    subjects: &[StudentSubjectIncompats],
    override_for: impl Fn(&StudentIncompatItem) -> Option<IncompatLevel>,
) -> String {
    let mut active_overrides: Vec<(SubjectId, &str, String, IncompatLevel)> = Vec::new();
    for subject in subjects {
        for item in &subject.incompats {
            if let Some(level) = override_for(item) {
                active_overrides.push((
                    subject.subject_id,
                    subject.subject_name.as_str(),
                    incompat_display_name(&item.name),
                    level,
                ));
            }
        }
    }

    match active_overrides.len() {
        0 => String::from("Aucune"),
        1 => {
            let (subject_id, subject_name, disp_name, level) = &active_overrides[0];
            let level_label = collomatique_ui_text::rendering::render_incompat_level(*level);
            let ambiguous = subjects.iter().any(|other_subject| {
                other_subject.subject_id != *subject_id
                    && other_subject
                        .incompats
                        .iter()
                        .any(|other_item| incompat_display_name(&other_item.name) == *disp_name)
            });
            if ambiguous {
                format!("{subject_name} ({disp_name}) : {level_label}")
            } else {
                format!("{disp_name} : {level_label}")
            }
        }
        n => format!("{n} exceptions"),
    }
}

fn format_override_lines(
    subjects: &[StudentSubjectIncompats],
    override_for: impl Fn(&StudentIncompatItem) -> Option<IncompatLevel>,
) -> Vec<String> {
    let mut lines = Vec::new();
    for subject in subjects {
        for item in &subject.incompats {
            if let Some(level) = override_for(item) {
                let disp = incompat_display_name(&item.name);
                let level_label = collomatique_ui_text::rendering::render_incompat_level(level);
                lines.push(format!("{} · {disp} : {level_label}", subject.subject_name));
            }
        }
    }
    lines
}

fn format_concerned_periods_description(
    period_indices_1_based: &[usize],
    total_periods: usize,
) -> String {
    if total_periods > 0 && period_indices_1_based.len() == total_periods {
        String::from("Toutes les périodes")
    } else {
        period_indices_1_based
            .iter()
            .map(|n| format!("Période {n}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl IncompatExceptionsModel {
    pub fn build(
        periods: &Periods,
        weeks: &Weeks,
        subjects: &Subjects,
        students: &Students,
        assignments: &Assignments,
        incompats: &Incompats,
    ) -> Self {
        let mut incompats_by_subject: BTreeMap<
            SubjectId,
            Vec<(IncompatId, String, IncompatLevel)>,
        > = BTreeMap::new();
        for (incompat_id, incompat) in incompats.incompat_map.iter() {
            incompats_by_subject
                .entry(incompat.subject_id)
                .or_default()
                .push((incompat_id, incompat.name.clone(), incompat.level));
        }

        let ordered_periods: Vec<PeriodId> = periods.period_ids().collect();
        let period_count = ordered_periods.len();

        let subject_order: Vec<SubjectId> = subjects
            .ordered_subject_list
            .iter()
            .filter_map(|(subject_id, _)| {
                incompats_by_subject
                    .get(&subject_id)
                    .filter(|list| !list.is_empty())
                    .map(|_| subject_id)
            })
            .collect();

        // Precompute active subjects with incompatibilities for each period.
        let running_subjects_per_period: Vec<
            Vec<(
                SubjectId,
                &str,
                &[(IncompatId, String, IncompatLevel)],
                Option<&BTreeSet<StudentId>>,
            )>,
        > = ordered_periods
            .iter()
            .map(|&period_id| {
                subjects
                    .ordered_subject_list
                    .iter()
                    .filter_map(|(subject_id, subject)| {
                        if subject.excluded_periods.contains(&period_id) {
                            return None;
                        }
                        let list = incompats_by_subject.get(&subject_id)?;
                        if list.is_empty() {
                            return None;
                        }
                        let assigned = assignments.students(period_id, subject_id);
                        Some((
                            subject_id,
                            subject.parameters.name.as_str(),
                            list.as_slice(),
                            assigned,
                        ))
                    })
                    .collect()
            })
            .collect();

        // Sort ALL students by (surname, firstname, student_id).
        let mut sorted_students: Vec<(
            StudentId,
            &collomatique_state_colloscopes::students::Student,
        )> = students.student_map.iter().collect();
        sorted_students.sort_by(|&(id_a, st_a), &(id_b, st_b)| {
            (&st_a.desc.surname, &st_a.desc.firstname, id_a).cmp(&(
                &st_b.desc.surname,
                &st_b.desc.firstname,
                id_b,
            ))
        });

        let mut period_concerned_counts = vec![0usize; period_count];
        let mut period_override_counts = vec![0usize; period_count];

        let mut student_rows = Vec::with_capacity(sorted_students.len());
        let mut cells = Vec::with_capacity(sorted_students.len());
        let mut total_override_count = 0usize;

        for (student_id, student) in sorted_students {
            let surname = student.desc.surname.clone();
            let firstname = student.desc.firstname.clone();
            let full_name = format!("{firstname} {surname}");

            let mut row_cells = Vec::with_capacity(period_count);
            let mut applicable_incompat_ids = BTreeSet::new();
            let mut student_override_count = 0usize;
            let mut student_periods_with_overrides = 0usize;

            for (period_idx, &period_id) in ordered_periods.iter().enumerate() {
                let mut cell_subjects = Vec::new();
                let mut cell_override_count = 0usize;

                for &(subject_id, subject_name, subject_incompats, assigned_set) in
                    &running_subjects_per_period[period_idx]
                {
                    if !assigned_set.is_some_and(|set| set.contains(&student_id)) {
                        continue;
                    }

                    let mut items = Vec::with_capacity(subject_incompats.len());
                    for (incompat_id, name, default_level) in subject_incompats {
                        applicable_incompat_ids.insert(*incompat_id);
                        let override_level = incompats
                            .overrides
                            .get(&(period_id, student_id, *incompat_id))
                            .copied();
                        if override_level.is_some() {
                            cell_override_count += 1;
                        }
                        items.push(StudentIncompatItem {
                            incompat_id: *incompat_id,
                            name: name.clone(),
                            default_level: *default_level,
                            override_level,
                        });
                    }

                    cell_subjects.push(StudentSubjectIncompats {
                        subject_id,
                        subject_name: subject_name.to_string(),
                        incompats: items,
                    });
                }

                if cell_subjects.is_empty() {
                    row_cells.push(ExceptionCell::Inactive);
                } else {
                    period_concerned_counts[period_idx] += 1;
                    period_override_counts[period_idx] += cell_override_count;
                    student_override_count += cell_override_count;
                    if cell_override_count > 0 {
                        student_periods_with_overrides += 1;
                    }
                    total_override_count += cell_override_count;

                    let summary = compute_cell_summary(&cell_subjects, |item| item.override_level);
                    let header = format!("{full_name} · Période {}", period_idx + 1);
                    let tooltip = if cell_override_count == 0 {
                        format!("{header}\nAucune exception\nCliquer pour modifier")
                    } else {
                        let lines =
                            format_override_lines(&cell_subjects, |item| item.override_level);
                        format!("{header}\n{}\nCliquer pour modifier", lines.join("\n"))
                    };

                    row_cells.push(ExceptionCell::Active(ActiveCellData {
                        subjects: cell_subjects,
                        override_count: cell_override_count,
                        summary,
                        tooltip,
                    }));
                }
            }

            let applicable_incompat_count = applicable_incompat_ids.len();
            let row_tooltip = if applicable_incompat_count == 0 {
                format!(
                    "{full_name}\nAucune incompatibilité applicable\nCliquer pour gérer l'élève"
                )
            } else {
                let exc_summary = format_student_override_summary(
                    student_override_count,
                    student_periods_with_overrides,
                );
                format!("{full_name}\n{exc_summary}\nCliquer pour gérer l'élève")
            };

            student_rows.push(StudentRow {
                student_id,
                surname,
                firstname,
                full_name,
                applicable_incompat_count,
                total_override_count: student_override_count,
                periods_with_overrides_count: student_periods_with_overrides,
                row_tooltip,
            });
            cells.push(row_cells);
        }

        let can_duplicate = period_count >= 2;
        let period_columns: Vec<PeriodColumn> = ordered_periods
            .into_iter()
            .enumerate()
            .map(|(period_index, period_id)| {
                let short_title = format!("Période {}", period_index + 1);
                let subtitle = format_period_subtitle(periods, weeks, period_id);
                let rendered =
                    collomatique_ui_text::rendering::render_period(periods, weeks, period_id)
                        .unwrap_or_else(|_| (period_index + 1).to_string());
                let full_label = format!("Période {rendered}");
                let concerned_student_count = period_concerned_counts[period_index];
                let override_count = period_override_counts[period_index];
                let period_summary = format_period_summary(concerned_student_count, override_count);
                let header_tooltip =
                    format!("{full_label}\n{period_summary}\nCliquer pour gérer la période");
                let duplicate_tooltip = if can_duplicate {
                    format!(
                        "Copier les exceptions de la période {} vers d'autres périodes",
                        period_index + 1
                    )
                } else {
                    String::from("Ajoutez une autre période pour dupliquer")
                };

                PeriodColumn {
                    period_id,
                    period_index,
                    short_title,
                    subtitle,
                    full_label,
                    concerned_student_count,
                    override_count,
                    header_tooltip,
                    can_duplicate,
                    duplicate_tooltip,
                }
            })
            .collect();

        Self {
            students: student_rows,
            periods: period_columns,
            cells,
            total_override_count,
            incompat_count: incompats.incompat_map.len(),
            subject_order,
        }
    }

    pub fn find_student(&self, student_id: StudentId) -> Option<usize> {
        self.students
            .iter()
            .position(|row| row.student_id == student_id)
    }

    pub fn find_period(&self, period_id: PeriodId) -> Option<usize> {
        self.periods
            .iter()
            .position(|col| col.period_id == period_id)
    }

    pub fn cell(&self, student_idx: usize, period_idx: usize) -> Option<&ExceptionCell> {
        self.cells.get(student_idx)?.get(period_idx)
    }

    pub fn cell_by_ids(
        &self,
        student_id: StudentId,
        period_id: PeriodId,
    ) -> Option<&ExceptionCell> {
        let s = self.find_student(student_id)?;
        let p = self.find_period(period_id)?;
        self.cell(s, p)
    }

    pub fn is_cell_active(&self, student_id: StudentId, period_id: PeriodId) -> bool {
        self.cell_by_ids(student_id, period_id)
            .is_some_and(ExceptionCell::is_clickable)
    }

    pub fn cell_tooltip(&self, student_idx: usize, period_idx: usize) -> Option<String> {
        let student = self.students.get(student_idx)?;
        let period = self.periods.get(period_idx)?;
        let cell = self.cell(student_idx, period_idx)?;
        match cell {
            ExceptionCell::Inactive => Some(format!(
                "{} · {}\nAucune incompatibilité applicable sur cette période",
                student.full_name, period.short_title
            )),
            ExceptionCell::Active(active) => Some(active.tooltip.clone()),
        }
    }

    /// Return `(applicable_incompat_count, total_override_count, periods_with_overrides_count)`
    /// for a student, or `(0, 0, 0)` if not found.
    pub fn student_summary(&self, student_id: StudentId) -> (usize, usize, usize) {
        self.find_student(student_id)
            .map(|idx| {
                let row = &self.students[idx];
                (
                    row.applicable_incompat_count,
                    row.total_override_count,
                    row.periods_with_overrides_count,
                )
            })
            .unwrap_or((0, 0, 0))
    }

    /// Build the payload for the reusable period-duplication modal dialog.
    ///
    /// Returns `None` if fewer than 2 periods exist or `source_period_id` is not found.
    pub fn build_duplicate_period_dialog_data(
        &self,
        source_period_id: PeriodId,
    ) -> Option<DuplicatePeriodDialogData> {
        if self.periods.len() < 2 {
            return None;
        }
        let source_idx = self.find_period(source_period_id)?;

        let periods = self
            .periods
            .iter()
            .map(|p| DuplicatePeriodColumn {
                period_id: p.period_id,
                short_title: p.short_title.clone(),
                subtitle: p.subtitle.clone(),
                full_label: p.full_label.clone(),
                is_source: p.period_id == source_period_id,
            })
            .collect();

        let mut rows = Vec::with_capacity(self.students.len());
        for (s_idx, student) in self.students.iter().enumerate() {
            let is_relevant = student.total_override_count > 0;

            let mut source_overrides: BTreeMap<IncompatId, (String, String, IncompatLevel)> =
                BTreeMap::new();
            let mut source_override_order: Vec<IncompatId> = Vec::new();
            if let ExceptionCell::Active(src_active) = &self.cells[s_idx][source_idx] {
                for subject in &src_active.subjects {
                    for item in &subject.incompats {
                        if let Some(level) = item.override_level {
                            source_overrides.insert(
                                item.incompat_id,
                                (
                                    subject.subject_name.clone(),
                                    incompat_display_name(&item.name),
                                    level,
                                ),
                            );
                            source_override_order.push(item.incompat_id);
                        }
                    }
                }
            }

            let mut dup_cells = Vec::with_capacity(self.periods.len());
            for col_idx in 0..self.periods.len() {
                match &self.cells[s_idx][col_idx] {
                    ExceptionCell::Inactive => dup_cells.push(DuplicateCell::Inactive),
                    ExceptionCell::Active(active) => {
                        let mut current_map: BTreeMap<IncompatId, IncompatLevel> = BTreeMap::new();
                        let mut after_map: BTreeMap<IncompatId, IncompatLevel> = BTreeMap::new();
                        let mut applicable_ids: BTreeSet<IncompatId> = BTreeSet::new();

                        for subject in &active.subjects {
                            for item in &subject.incompats {
                                applicable_ids.insert(item.incompat_id);
                                if let Some(cur) = item.override_level {
                                    current_map.insert(item.incompat_id, cur);
                                }
                                if let Some(&(_, _, src_level)) =
                                    source_overrides.get(&item.incompat_id)
                                {
                                    after_map.insert(item.incompat_id, src_level);
                                }
                            }
                        }

                        let is_changed = col_idx != source_idx && current_map != after_map;
                        let current_label = active.summary.clone();
                        let current_is_empty = active.override_count == 0;
                        let after_label = compute_cell_summary(&active.subjects, |item| {
                            after_map.get(&item.incompat_id).copied()
                        });
                        let after_is_empty = after_map.is_empty();

                        let tooltip_current = if current_map.is_empty() {
                            String::from("Aucune exception")
                        } else {
                            format_override_lines(&active.subjects, |item| item.override_level)
                                .join("\n")
                        };

                        let tooltip_diff = if is_changed {
                            let mut diff_lines = Vec::new();
                            for subject in &active.subjects {
                                for item in &subject.incompats {
                                    let before = current_map.get(&item.incompat_id).copied();
                                    let after = after_map.get(&item.incompat_id).copied();
                                    if before != after {
                                        let disp = incompat_display_name(&item.name);
                                        let before_str =
                                            format_level_or_default(before, item.default_level);
                                        let after_str =
                                            format_level_or_default(after, item.default_level);
                                        diff_lines.push(format!(
                                            "{} · {disp} : {before_str} → {after_str}",
                                            subject.subject_name
                                        ));
                                    }
                                }
                            }
                            let skipped: Vec<String> = source_override_order
                                .iter()
                                .filter(|id| !applicable_ids.contains(id))
                                .filter_map(|id| source_overrides.get(id))
                                .map(|(subj, name, _)| format!("{subj} · {name}"))
                                .collect();
                            if skipped.len() == 1 {
                                diff_lines
                                    .push(format!("Ignorée (non applicable) : {}", skipped[0]));
                            } else if skipped.len() > 1 {
                                diff_lines.push(format!(
                                    "Ignorées (non applicable) : {}",
                                    skipped.join(", ")
                                ));
                            }
                            diff_lines.join("\n")
                        } else {
                            String::new()
                        };

                        dup_cells.push(DuplicateCell::Projected {
                            current_label,
                            current_is_empty,
                            after_label,
                            after_is_empty,
                            is_changed,
                            tooltip_current,
                            tooltip_diff,
                        });
                    }
                }
            }

            rows.push(DuplicatePeriodRow {
                labels: vec![student.surname.clone(), student.firstname.clone()],
                sublabel: None,
                row_title: student.full_name.clone(),
                row_bg: None,
                is_relevant,
                cells: dup_cells,
            });
        }

        Some(DuplicatePeriodDialogData {
            title: format!("Dupliquer la période {}", source_idx + 1),
            subtitle: format!(
                "Cochez les périodes vers lesquelles copier les exceptions de la période {}.",
                source_idx + 1
            ),
            source_period_id,
            row_header_titles: vec![String::from("Nom"), String::from("Prénom")],
            periods,
            rows,
            inactive_tooltip: Some(String::from(
                "Aucune incompatibilité applicable sur cette période",
            )),
            filter_relevant_label: Some(String::from("Uniquement les élèves concernés")),
        })
    }

    /// Build the payload for the student all-periods modal dialog.
    ///
    /// Returns `None` if the student does not exist or has no applicable
    /// incompatibilities on any period.
    pub fn build_all_periods_dialog_data(
        &self,
        student_id: StudentId,
    ) -> Option<AllPeriodsDialogData> {
        let s_idx = self.find_student(student_id)?;
        let student = &self.students[s_idx];

        struct SubjectAccum {
            subject_name: String,
            period_indices_1_based: Vec<usize>,
            /// Ordered incompat metadata: `(incompat_id, name, default_level)`.
            incompat_meta: Vec<(IncompatId, String, IncompatLevel)>,
            /// Values observed per incompat across all concerned periods.
            values: BTreeMap<IncompatId, Vec<Option<IncompatLevel>>>,
        }

        let mut by_subject: BTreeMap<SubjectId, SubjectAccum> = BTreeMap::new();

        for (period_idx, cell) in self.cells[s_idx].iter().enumerate() {
            let ExceptionCell::Active(active) = cell else {
                continue;
            };
            for subject in &active.subjects {
                let entry = by_subject
                    .entry(subject.subject_id)
                    .or_insert_with(|| SubjectAccum {
                        subject_name: subject.subject_name.clone(),
                        period_indices_1_based: Vec::new(),
                        incompat_meta: subject
                            .incompats
                            .iter()
                            .map(|item| (item.incompat_id, item.name.clone(), item.default_level))
                            .collect(),
                        values: BTreeMap::new(),
                    });
                entry.period_indices_1_based.push(period_idx + 1);
                for item in &subject.incompats {
                    entry
                        .values
                        .entry(item.incompat_id)
                        .or_default()
                        .push(item.override_level);
                }
            }
        }

        if by_subject.is_empty() {
            return None;
        }

        let total_periods = self.periods.len();
        let mut subjects = Vec::with_capacity(by_subject.len());
        for &subject_id in &self.subject_order {
            let Some(accum) = by_subject.remove(&subject_id) else {
                continue;
            };
            let periods_description =
                format_concerned_periods_description(&accum.period_indices_1_based, total_periods);
            let incompats = accum
                .incompat_meta
                .into_iter()
                .map(|(incompat_id, name, default_level)| {
                    let vals = accum
                        .values
                        .get(&incompat_id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let initial_state = match vals.first().copied() {
                        Some(first) if vals.iter().all(|&v| v == first) => {
                            AllPeriodsInitialState::Uniform(first)
                        }
                        Some(_) => AllPeriodsInitialState::Mixed,
                        None => AllPeriodsInitialState::Uniform(None),
                    };
                    AllPeriodsIncompatItem {
                        incompat_id,
                        name,
                        default_level,
                        initial_state,
                    }
                })
                .collect();

            subjects.push(AllPeriodsSubjectGroup {
                subject_id,
                subject_name: accum.subject_name,
                periods_description,
                incompats,
            });
        }

        if subjects.is_empty() {
            return None;
        }

        Some(AllPeriodsDialogData {
            student_id,
            student_name: student.full_name.clone(),
            subjects,
        })
    }

    /// Build the payload for the student single-period modal dialog.
    ///
    /// Returns `None` if the student or period does not exist, or if the cell
    /// is inactive (no applicable incompatibilities on that period).
    pub fn build_single_period_dialog_data(
        &self,
        student_id: StudentId,
        period_id: PeriodId,
    ) -> Option<SinglePeriodDialogData> {
        let s_idx = self.find_student(student_id)?;
        let p_idx = self.find_period(period_id)?;
        let active = self.cells[s_idx][p_idx].as_active()?;
        Some(SinglePeriodDialogData {
            period_id,
            student_id,
            student_name: self.students[s_idx].full_name.clone(),
            period_short_title: self.periods[p_idx].short_title.clone(),
            subjects: active.subjects.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::num::NonZeroU32;

    use collomatique_state::InMemoryData;
    use collomatique_state_colloscopes::incompats::Incompatibility;
    use collomatique_state_colloscopes::students::Student;
    use collomatique_state_colloscopes::subjects::{Subject, SubjectParameters};
    use collomatique_state_colloscopes::weeks::WeekDesc;
    use collomatique_state_colloscopes::{
        AssignmentOp, Data, IncompatId, IncompatLevel, IncompatOp, NewId, Op, PeriodId, PeriodOp,
        PersonWithContact, StudentId, StudentOp, SubjectId, SubjectOp, WeekOp,
    };

    use super::*;

    fn apply(data: &mut Data, op: Op) -> Option<NewId> {
        let (annotated, new_id) = data.annotate(op);
        data.apply(&annotated)
            .unwrap_or_else(|e| panic!("test setup op failed: {e}"));
        new_id
    }

    fn add_period(data: &mut Data, after: Option<PeriodId>) -> PeriodId {
        let op = match after {
            None => PeriodOp::AddFront,
            Some(prev) => PeriodOp::AddAfter(prev),
        };
        match apply(data, Op::Period(op)) {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        }
    }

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

    fn add_subject(
        data: &mut Data,
        after: Option<SubjectId>,
        name: &str,
        excluded_periods: BTreeSet<PeriodId>,
    ) -> SubjectId {
        let subject = Subject {
            parameters: SubjectParameters {
                name: name.to_string(),
                ..Default::default()
            },
            excluded_periods,
            ..Default::default()
        };
        match apply(data, Op::Subject(SubjectOp::AddAfter(after, subject))) {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        }
    }

    fn add_student(data: &mut Data, surname: &str, firstname: &str) -> StudentId {
        let student = Student {
            desc: PersonWithContact {
                surname: surname.to_string(),
                firstname: firstname.to_string(),
                ..Default::default()
            },
            excluded_periods: BTreeSet::new(),
        };
        match apply(data, Op::Student(StudentOp::Add(student))) {
            Some(NewId::StudentId(id)) => id,
            other => panic!("expected StudentId, got {other:?}"),
        }
    }

    fn add_incompat(
        data: &mut Data,
        subject_id: SubjectId,
        name: &str,
        level: IncompatLevel,
    ) -> IncompatId {
        let incompat = Incompatibility {
            subject_id,
            name: name.to_string(),
            slots: Vec::new(),
            minimum_free_slots: NonZeroU32::new(1).unwrap(),
            week_pattern_id: None,
            level,
        };
        match apply(data, Op::Incompat(IncompatOp::Add(incompat))) {
            Some(NewId::IncompatId(id)) => id,
            other => panic!("expected IncompatId, got {other:?}"),
        }
    }

    fn assign(data: &mut Data, period_id: PeriodId, student_id: StudentId, subject_id: SubjectId) {
        let mut set = data
            .get_inner_data()
            .params
            .assignments
            .students(period_id, subject_id)
            .cloned()
            .unwrap_or_default();
        set.insert(student_id);
        apply(
            data,
            Op::Assignment(AssignmentOp::SetRow(period_id, subject_id, set)),
        );
    }

    fn set_override(
        data: &mut Data,
        period_id: PeriodId,
        student_id: StudentId,
        incompat_id: IncompatId,
        level: Option<IncompatLevel>,
    ) {
        apply(
            data,
            Op::Incompat(IncompatOp::SetOverride(
                period_id,
                student_id,
                incompat_id,
                level,
            )),
        );
    }

    fn build_model(data: &Data) -> IncompatExceptionsModel {
        let p = &data.get_inner_data().params;
        IncompatExceptionsModel::build(
            &p.periods,
            &p.weeks,
            &p.subjects,
            &p.students,
            &p.assignments,
            &p.incompats,
        )
    }

    #[test]
    fn dropdown_round_trip_and_entries() {
        for (level, idx) in [
            (None, 0),
            (Some(IncompatLevel::Hard), 1),
            (Some(IncompatLevel::Soft), 2),
            (Some(IncompatLevel::NotEnforced), 3),
        ] {
            assert_eq!(override_to_dropdown_index(level), idx);
            assert_eq!(dropdown_index_to_override(idx), Some(level));
        }
        assert_eq!(dropdown_index_to_override(4), None);
        assert_eq!(
            dropdown_index_to_override(relm4::gtk::INVALID_LIST_POSITION),
            None
        );
        assert_eq!(
            dropdown_entries(IncompatLevel::Hard),
            ["Par défaut (stricte)", "Stricte", "Souple", "Non appliquée"]
        );
        assert_eq!(
            mixed_dropdown_entries(IncompatLevel::Soft),
            [
                "Ne pas modifier (mixte)",
                "Par défaut (souple)",
                "Stricte",
                "Souple",
                "Non appliquée"
            ]
        );
        assert_eq!(incompat_display_name(""), "(Sans nom)");
        assert_eq!(incompat_display_name("Lundi Midi"), "Lundi Midi");
    }

    #[test]
    fn includes_all_students_sorted_with_inactive_and_active_cells_and_summaries() {
        let mut data = Data::new();
        let p1 = add_period(&mut data, None);
        let p2 = add_period(&mut data, Some(p1));
        add_weeks(&mut data, p1, 2);
        add_weeks(&mut data, p2, 1);

        let s_maths = add_subject(&mut data, None, "Maths", BTreeSet::new());
        let s_phys = add_subject(&mut data, Some(s_maths), "Physique", BTreeSet::from([p2]));

        let inc_maths_lundi = add_incompat(&mut data, s_maths, "Lundi Midi", IncompatLevel::Hard);
        let inc_maths_mardi = add_incompat(&mut data, s_maths, "", IncompatLevel::Soft);
        let inc_phys_lundi = add_incompat(&mut data, s_phys, "Lundi Midi", IncompatLevel::Hard);

        // Students inserted out of alphabetical order
        let s_zola = add_student(&mut data, "Zola", "Zoé");
        let s_adam = add_student(&mut data, "Adam", "Alice");
        let s_benoit = add_student(&mut data, "Benoît", "Bruno");

        // Alice: enrolled in Maths & Physique on P1, only Maths on P2
        assign(&mut data, p1, s_adam, s_maths);
        assign(&mut data, p1, s_adam, s_phys);
        assign(&mut data, p2, s_adam, s_maths);

        // Bruno: enrolled in Maths on P1 only
        assign(&mut data, p1, s_benoit, s_maths);

        // Zoé: enrolled nowhere -> all cells Inactive, still appears in table!

        // Overrides:
        // Alice P1: 1 override on "Lundi Midi" in Maths -> ambiguous with Physique's "Lundi Midi"!
        set_override(
            &mut data,
            p1,
            s_adam,
            inc_maths_lundi,
            Some(IncompatLevel::Soft),
        );
        // Alice P2: 2 overrides on Maths -> "2 exceptions"
        set_override(
            &mut data,
            p2,
            s_adam,
            inc_maths_lundi,
            Some(IncompatLevel::Soft),
        );
        set_override(
            &mut data,
            p2,
            s_adam,
            inc_maths_mardi,
            Some(IncompatLevel::NotEnforced),
        );
        // Bruno P1: 1 override on "" -> "(Sans nom) : non appliquée" (not ambiguous)
        set_override(
            &mut data,
            p1,
            s_benoit,
            inc_maths_mardi,
            Some(IncompatLevel::NotEnforced),
        );

        let _ = inc_phys_lundi;

        let model = build_model(&data);
        let ids: Vec<_> = model.students.iter().map(|s| s.student_id).collect();
        assert_eq!(ids, vec![s_adam, s_benoit, s_zola]);

        // Period headers & counts
        assert_eq!(model.periods[0].short_title, "Période 1");
        assert_eq!(model.periods[0].subtitle, "Semaines 1 à 2");
        assert_eq!(model.periods[0].concerned_student_count, 2);
        assert_eq!(model.periods[0].override_count, 2);

        assert_eq!(model.periods[1].short_title, "Période 2");
        assert_eq!(model.periods[1].subtitle, "Semaine 3");
        assert_eq!(model.periods[1].concerned_student_count, 1);
        assert_eq!(model.periods[1].override_count, 2);

        // Alice P1: disambiguated 1 override
        let alice_p1 = model.cells[0][0].as_active().expect("active");
        assert_eq!(alice_p1.override_count, 1);
        assert_eq!(alice_p1.summary, "Maths (Lundi Midi) : souple");
        assert_eq!(
            alice_p1.tooltip,
            "Alice Adam · Période 1\nMaths · Lundi Midi : souple\nCliquer pour modifier"
        );

        // Alice P2: 2 overrides
        let alice_p2 = model.cells[0][1].as_active().expect("active");
        assert_eq!(alice_p2.override_count, 2);
        assert_eq!(alice_p2.summary, "2 exceptions");
        assert!(alice_p2.tooltip.contains("Maths · Lundi Midi : souple"));
        assert!(
            alice_p2
                .tooltip
                .contains("Maths · (Sans nom) : non appliquée")
        );

        // Bruno P1: 1 non-ambiguous override with empty name fallback
        let bruno_p1 = model.cells[1][0].as_active().expect("active");
        assert_eq!(bruno_p1.summary, "(Sans nom) : non appliquée");
        // Bruno P2: Inactive
        assert_eq!(model.cells[1][1], ExceptionCell::Inactive);
        assert_eq!(
            model.cell_tooltip(1, 1).as_deref(),
            Some("Bruno Benoît · Période 2\nAucune incompatibilité applicable sur cette période")
        );

        // Zoé: Inactive everywhere, still in model
        assert_eq!(model.cells[2][0], ExceptionCell::Inactive);
        assert_eq!(model.cells[2][1], ExceptionCell::Inactive);
        assert_eq!(model.student_summary(s_zola), (0, 0, 0));
        assert_eq!(model.student_summary(s_adam), (3, 3, 2));
        assert_eq!(model.student_summary(s_benoit), (2, 1, 1));
    }

    #[test]
    fn duplicate_period_dialog_data_projects_diffs_and_relevance() {
        let mut data = Data::new();
        let p1 = add_period(&mut data, None);
        let p2 = add_period(&mut data, Some(p1));
        let p3 = add_period(&mut data, Some(p2));
        add_weeks(&mut data, p1, 2);
        add_weeks(&mut data, p2, 2);
        add_weeks(&mut data, p3, 2);

        let s_maths = add_subject(&mut data, None, "Maths", BTreeSet::new());
        let s_phys = add_subject(&mut data, Some(s_maths), "Physique", BTreeSet::new());
        let inc_m = add_incompat(&mut data, s_maths, "Lundi", IncompatLevel::Hard);
        let inc_p = add_incompat(&mut data, s_phys, "Mardi", IncompatLevel::Hard);

        // Alice: same count (1 override) on P1 (Soft) and P2 (NotEnforced) -> MUST detect diff!
        // On P3: only enrolled in Maths (not Physique), P1 has both Maths & Physique overrides -> projection skips Physique!
        let s_alice = add_student(&mut data, "Adam", "Alice");
        // Bruno: Inactive on P1, Active with override on P2 -> copying P1 onto P2 clears P2!
        let s_bruno = add_student(&mut data, "Benoît", "Bruno");
        // Claire: Active on P1 and P2, 0 overrides everywhere -> not relevant!
        let s_claire = add_student(&mut data, "Caron", "Claire");

        assign(&mut data, p1, s_alice, s_maths);
        assign(&mut data, p1, s_alice, s_phys);
        assign(&mut data, p2, s_alice, s_maths);
        assign(&mut data, p2, s_alice, s_phys);
        assign(&mut data, p3, s_alice, s_maths); // not Physique

        assign(&mut data, p2, s_bruno, s_maths);
        assign(&mut data, p3, s_bruno, s_maths);

        assign(&mut data, p1, s_claire, s_maths);
        assign(&mut data, p2, s_claire, s_maths);

        set_override(&mut data, p1, s_alice, inc_m, Some(IncompatLevel::Soft));
        set_override(&mut data, p1, s_alice, inc_p, Some(IncompatLevel::Soft));
        set_override(
            &mut data,
            p2,
            s_alice,
            inc_m,
            Some(IncompatLevel::NotEnforced),
        );
        set_override(&mut data, p2, s_alice, inc_p, Some(IncompatLevel::Soft));

        set_override(&mut data, p2, s_bruno, inc_m, Some(IncompatLevel::Soft));

        let model = build_model(&data);
        let dialog = model
            .build_duplicate_period_dialog_data(p1)
            .expect("3 periods allow duplication");

        assert_eq!(dialog.title, "Dupliquer la période 1");
        assert_eq!(
            dialog.subtitle,
            "Cochez les périodes vers lesquelles copier les exceptions de la période 1."
        );
        assert_eq!(dialog.row_header_titles, vec!["Nom", "Prénom"]);
        assert_eq!(
            dialog.inactive_tooltip.as_deref(),
            Some("Aucune incompatibilité applicable sur cette période")
        );
        assert_eq!(
            dialog.filter_relevant_label.as_deref(),
            Some("Uniquement les élèves concernés")
        );

        // Relevance flags
        assert!(dialog.rows[0].is_relevant); // Alice
        assert!(dialog.rows[1].is_relevant); // Bruno (override on P2)
        assert!(!dialog.rows[2].is_relevant); // Claire (0 overrides everywhere)

        // Alice P2: same summary "2 exceptions" before and after, yet is_changed MUST be true!
        match &dialog.rows[0].cells[1] {
            DuplicateCell::Projected {
                current_label,
                after_label,
                is_changed,
                tooltip_diff,
                ..
            } => {
                assert_eq!(current_label, "2 exceptions");
                assert_eq!(after_label, "2 exceptions");
                assert!(*is_changed);
                assert!(tooltip_diff.contains("Maths · Lundi : non appliquée → souple"));
                assert!(!tooltip_diff.contains("Physique"));
            }
            other => panic!("expected Projected, got {other:?}"),
        }

        // Alice P3: Physique override from P1 is projected out because Alice is not enrolled in Physique on P3
        match &dialog.rows[0].cells[2] {
            DuplicateCell::Projected {
                current_label,
                current_is_empty,
                after_label,
                after_is_empty,
                is_changed,
                tooltip_diff,
                ..
            } => {
                assert_eq!(current_label, "Aucune");
                assert!(*current_is_empty);
                assert_eq!(after_label, "Lundi : souple");
                assert!(!*after_is_empty);
                assert!(*is_changed);
                assert!(tooltip_diff.contains("Maths · Lundi : Par défaut (stricte) → souple"));
                assert!(tooltip_diff.contains("Ignorée (non applicable) : Physique · Mardi"));
            }
            other => panic!("expected Projected, got {other:?}"),
        }

        // Bruno: source P1 is Inactive; target P2 has Soft -> copying P1 clears P2 (is_changed == true)
        assert_eq!(dialog.rows[1].cells[0], DuplicateCell::Inactive);
        match &dialog.rows[1].cells[1] {
            DuplicateCell::Projected {
                current_label,
                after_label,
                after_is_empty,
                is_changed,
                tooltip_diff,
                ..
            } => {
                assert_eq!(current_label, "Lundi : souple");
                assert_eq!(after_label, "Aucune");
                assert!(*after_is_empty);
                assert!(*is_changed);
                assert!(tooltip_diff.contains("Maths · Lundi : souple → Par défaut (stricte)"));
            }
            other => panic!("expected Projected, got {other:?}"),
        }
        // Bruno P3: already Aucune -> not changed
        match &dialog.rows[1].cells[2] {
            DuplicateCell::Projected { is_changed, .. } => assert!(!*is_changed),
            other => panic!("expected Projected, got {other:?}"),
        }

        // Claire P3: target Inactive -> stays DuplicateCell::Inactive
        assert_eq!(dialog.rows[2].cells[2], DuplicateCell::Inactive);

        // Selecting P2+P3 counts Alice(P2), Alice(P3), Bruno(P2) = 3 modifications
        assert_eq!(dialog.count_modifications(&BTreeSet::from([p2, p3])), 3);
    }

    #[test]
    fn all_periods_dialog_data_detects_uniform_mixed_and_subject_order() {
        let mut data = Data::new();
        let p1 = add_period(&mut data, None);
        let p2 = add_period(&mut data, Some(p1));
        let p3 = add_period(&mut data, Some(p2));

        // Subject order: Maths first, then Physique
        let s_maths = add_subject(&mut data, None, "Maths", BTreeSet::new());
        let s_phys = add_subject(&mut data, Some(s_maths), "Physique", BTreeSet::new());

        let inc_m1 = add_incompat(&mut data, s_maths, "M1", IncompatLevel::Hard);
        let inc_m2 = add_incompat(&mut data, s_maths, "M2", IncompatLevel::Soft);
        let inc_p1 = add_incompat(&mut data, s_phys, "P1", IncompatLevel::Hard);

        let alice = add_student(&mut data, "Adam", "Alice");
        let bob = add_student(&mut data, "Benoît", "Bob");

        // Alice enrolled in Physique on P1, and in Maths on P2 & P3 (notice Physique appears earlier by period,
        // but Maths MUST come first in the dialog because of ordered_subject_list!).
        // Also enroll Alice in Physique on P2 & P3 so Physique covers all 3 periods.
        assign(&mut data, p1, alice, s_phys);
        assign(&mut data, p2, alice, s_phys);
        assign(&mut data, p3, alice, s_phys);
        assign(&mut data, p2, alice, s_maths);
        assign(&mut data, p3, alice, s_maths);

        // M1: Soft on both P2 and P3 -> Uniform(Some(Soft))
        set_override(&mut data, p2, alice, inc_m1, Some(IncompatLevel::Soft));
        set_override(&mut data, p3, alice, inc_m1, Some(IncompatLevel::Soft));
        // M2: None on P2, NotEnforced on P3 -> Mixed
        set_override(
            &mut data,
            p3,
            alice,
            inc_m2,
            Some(IncompatLevel::NotEnforced),
        );
        // P1: None on P1, P2, P3 -> Uniform(None)

        let model = build_model(&data);

        // Bob has no enrollments -> None
        assert!(model.build_all_periods_dialog_data(bob).is_none());

        let dialog = model
            .build_all_periods_dialog_data(alice)
            .expect("Alice has applicable incompats");
        assert_eq!(dialog.student_id, alice);
        assert_eq!(dialog.student_name, "Alice Adam");
        assert_eq!(dialog.subjects.len(), 2);

        // Maths first (ordered_subject_list order)
        assert_eq!(dialog.subjects[0].subject_id, s_maths);
        assert_eq!(
            dialog.subjects[0].periods_description,
            "Période 2, Période 3"
        );
        assert_eq!(dialog.subjects[0].incompats.len(), 2);
        assert_eq!(
            dialog.subjects[0].incompats[0].initial_state,
            AllPeriodsInitialState::Uniform(Some(IncompatLevel::Soft))
        );
        assert_eq!(
            dialog.subjects[0].incompats[1].initial_state,
            AllPeriodsInitialState::Mixed
        );

        // Physique second (covers all 3 periods)
        assert_eq!(dialog.subjects[1].subject_id, s_phys);
        assert_eq!(
            dialog.subjects[1].periods_description,
            "Toutes les périodes"
        );
        assert_eq!(dialog.subjects[1].incompats.len(), 1);
        assert_eq!(dialog.subjects[1].incompats[0].incompat_id, inc_p1);
        assert_eq!(
            dialog.subjects[1].incompats[0].initial_state,
            AllPeriodsInitialState::Uniform(None)
        );

        // Single-period dialog data: Alice P2 has Maths (M1=Soft, M2=None) and Physique (P1=None)
        assert!(model.build_single_period_dialog_data(bob, p1).is_none());
        let sp = model
            .build_single_period_dialog_data(alice, p2)
            .expect("Alice P2 is active");
        assert_eq!(sp.period_id, p2);
        assert_eq!(sp.student_id, alice);
        assert_eq!(sp.student_name, "Alice Adam");
        assert_eq!(sp.period_short_title, "Période 2");
        assert_eq!(sp.subjects.len(), 2);
        assert_eq!(sp.subjects[0].subject_id, s_maths);
        assert_eq!(
            sp.subjects[0].incompats[0].override_level,
            Some(IncompatLevel::Soft)
        );
        assert_eq!(sp.subjects[0].incompats[1].override_level, None);
        assert_eq!(sp.subjects[1].subject_id, s_phys);
        assert_eq!(sp.subjects[1].incompats[0].override_level, None);

        // ActiveCellData summary helpers
        let active_p2 = model.cell_by_ids(alice, p2).unwrap().as_active().unwrap();
        assert_eq!(active_p2.applicable_incompat_count(), 3);
        assert_eq!(
            active_p2.active_override_rows(),
            vec![CellOverrideSummaryRow {
                label: String::from("Maths · M1"),
                level_label: "Souple",
            }]
        );
    }
}
