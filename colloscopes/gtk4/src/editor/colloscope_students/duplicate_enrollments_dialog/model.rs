//! Pure data model and 3D diff calculation for the student enrollments period-duplication modal.

use std::collections::BTreeSet;

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::{PeriodId, StudentId, SubjectId};

/// Metadata for a selectable (non-source) target period.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TargetPeriodInfo {
    pub period_id: PeriodId,
    pub period_index: usize,
    pub title: String,
    pub short_label: String,
    pub full_label: String,
}

/// State of a `(student, subject)` cell on the source period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SourceCellState {
    /// Either the student is absent or the subject is inactive on the source period.
    /// `AssignmentsUpdateOp::DuplicatePeriod` never modifies targets for such cells.
    Inactive {
        student_absent: bool,
        subject_inactive: bool,
    },
    /// Both student and subject are active on the source period.
    Active { enrolled: bool },
}

/// Outcome of copying the source period's enrollment onto one specific target period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TargetCellOutcome {
    /// Student is absent or subject is inactive on that target period (ignored by duplication).
    Inactive {
        student_absent: bool,
        subject_inactive: bool,
    },
    /// Target period keeps its current enrollment status (either already equal to source,
    /// or source itself is inactive).
    Unchanged { enrolled: bool },
    /// Target period's enrollment will change from `before` to `after`.
    Changed { before: bool, after: bool },
}

/// One `(student, subject)` cell in the 3D enrollment duplication preview matrix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EnrollmentPreviewCell {
    pub source: SourceCellState,
    /// Aligned 1-to-1 with `DuplicateEnrollmentsDialogData::target_periods`.
    pub per_target: Vec<TargetCellOutcome>,
}

/// One subject column header in the preview matrix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EnrollmentPreviewSubject {
    pub name: String,
    pub sublabel: String,
    pub inactive_on_source: bool,
}

/// One student row in the preview matrix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EnrollmentPreviewRow {
    pub surname: String,
    pub firstname: String,
    pub full_name: String,
    pub student_absent_on_source: bool,
    pub cells: Vec<EnrollmentPreviewCell>,
}

/// Aggregated diff for one `(student, subject)` cell across currently selected target periods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EnrollmentCellDiff {
    /// Resulting enrollment status on every modified target period (`true` = enrolled, `false` = unenrolled).
    pub after: bool,
    /// Short labels (e.g. `"P2"`, `"P3"`) of every selected target period that will change, in document order.
    pub changed_target_labels: Vec<String>,
    /// Compact summary rendered on line 2 of the cell (`"P2, P3"` when `<= 3`, `"{n} pér."` when `> 3`).
    pub periods_summary: String,
}

/// Aggregate modification counts across all selected target periods.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DiffStats {
    pub total_changes: usize,
    pub enroll_count: usize,
    pub unenroll_count: usize,
    pub changed_cells: usize,
}

/// Pure input payload for [`super::Dialog`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DuplicateEnrollmentsDialogData {
    pub title: String,
    pub subtitle: String,
    pub source_period_id: PeriodId,
    pub source_index: usize,
    pub source_title: String,
    pub source_full_label: String,
    pub target_periods: Vec<TargetPeriodInfo>,
    pub subjects: Vec<EnrollmentPreviewSubject>,
    pub rows: Vec<EnrollmentPreviewRow>,
}

impl DuplicateEnrollmentsDialogData {
    /// Build the preview model from document `params` for `source_period_id`.
    ///
    /// Returns `None` if fewer than 2 periods exist or `source_period_id` is not found.
    pub fn from_parameters(params: &Parameters, source_period_id: PeriodId) -> Option<Self> {
        let ordered_periods: Vec<PeriodId> = params.periods.period_ids().collect();
        if ordered_periods.len() < 2 {
            return None;
        }
        let source_index = ordered_periods
            .iter()
            .position(|&pid| pid == source_period_id)?;

        let source_title = format!("Période {}", source_index + 1);
        let source_rendered = collomatique_ui_text::rendering::render_period(
            &params.periods,
            &params.weeks,
            source_period_id,
        )
        .unwrap_or_else(|_| (source_index + 1).to_string());
        let source_full_label = format!("Période {source_rendered}");

        let target_periods: Vec<TargetPeriodInfo> = ordered_periods
            .iter()
            .enumerate()
            .filter(|(_, pid)| **pid != source_period_id)
            .map(|(idx, &period_id)| {
                let rendered = collomatique_ui_text::rendering::render_period(
                    &params.periods,
                    &params.weeks,
                    period_id,
                )
                .unwrap_or_else(|_| (idx + 1).to_string());
                TargetPeriodInfo {
                    period_id,
                    period_index: idx,
                    title: format!("Période {}", idx + 1),
                    short_label: format!("P{}", idx + 1),
                    full_label: format!("Période {rendered}"),
                }
            })
            .collect();

        // Sort students identically to students_model.rs: (surname, firstname, student_id).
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
            .filter(|(_, st)| !st.excluded_periods.contains(&source_period_id))
            .count();

        // Collect all subjects in document display order.
        let ordered_subjects: Vec<(
            SubjectId,
            &collomatique_state_colloscopes::subjects::Subject,
        )> = params.subjects.ordered_subject_list.iter().collect();

        let subjects: Vec<EnrollmentPreviewSubject> = ordered_subjects
            .iter()
            .map(|&(subject_id, subj)| {
                let inactive_on_source = subj.excluded_periods.contains(&source_period_id);
                let sublabel = if inactive_on_source {
                    String::from("Inactive")
                } else {
                    let enrolled_count = params
                        .assignments
                        .students(source_period_id, subject_id)
                        .map(|set| {
                            set.iter()
                                .filter(|sid| {
                                    params.students.student_map.get(sid).is_some_and(|st| {
                                        !st.excluded_periods.contains(&source_period_id)
                                    })
                                })
                                .count()
                        })
                        .unwrap_or(0);
                    format!("{enrolled_count}/{present_student_count}")
                };
                EnrollmentPreviewSubject {
                    name: subj.parameters.name.clone(),
                    sublabel,
                    inactive_on_source,
                }
            })
            .collect();

        let rows: Vec<EnrollmentPreviewRow> = sorted_students
            .into_iter()
            .map(|(student_id, student)| {
                let surname = student.desc.surname.clone();
                let firstname = student.desc.firstname.clone();
                let full_name = format!("{firstname} {surname}");
                let student_absent_on_source = student.excluded_periods.contains(&source_period_id);

                let cells: Vec<EnrollmentPreviewCell> = ordered_subjects
                    .iter()
                    .map(|&(subject_id, subj)| {
                        let subject_inactive_on_source =
                            subj.excluded_periods.contains(&source_period_id);
                        let source = if student_absent_on_source || subject_inactive_on_source {
                            SourceCellState::Inactive {
                                student_absent: student_absent_on_source,
                                subject_inactive: subject_inactive_on_source,
                            }
                        } else {
                            let enrolled = params
                                .assignments
                                .students(source_period_id, subject_id)
                                .is_some_and(|set| set.contains(&student_id));
                            SourceCellState::Active { enrolled }
                        };

                        let per_target: Vec<TargetCellOutcome> = target_periods
                            .iter()
                            .map(|target| {
                                let student_absent =
                                    student.excluded_periods.contains(&target.period_id);
                                let subject_inactive =
                                    subj.excluded_periods.contains(&target.period_id);
                                if student_absent || subject_inactive {
                                    return TargetCellOutcome::Inactive {
                                        student_absent,
                                        subject_inactive,
                                    };
                                }
                                let target_enrolled = params
                                    .assignments
                                    .students(target.period_id, subject_id)
                                    .is_some_and(|set| set.contains(&student_id));
                                match source {
                                    SourceCellState::Inactive { .. } => {
                                        TargetCellOutcome::Unchanged {
                                            enrolled: target_enrolled,
                                        }
                                    }
                                    SourceCellState::Active {
                                        enrolled: src_enrolled,
                                    } => {
                                        if target_enrolled == src_enrolled {
                                            TargetCellOutcome::Unchanged {
                                                enrolled: target_enrolled,
                                            }
                                        } else {
                                            TargetCellOutcome::Changed {
                                                before: target_enrolled,
                                                after: src_enrolled,
                                            }
                                        }
                                    }
                                }
                            })
                            .collect();

                        EnrollmentPreviewCell { source, per_target }
                    })
                    .collect();

                EnrollmentPreviewRow {
                    surname,
                    firstname,
                    full_name,
                    student_absent_on_source,
                    cells,
                }
            })
            .collect();

        Some(Self {
            title: format!("Dupliquer la période {}", source_index + 1),
            subtitle: format!(
                "Sélectionnez les périodes vers lesquelles copier les inscriptions de la période {}.",
                source_index + 1
            ),
            source_period_id,
            source_index,
            source_title,
            source_full_label,
            target_periods,
            subjects,
            rows,
        })
    }

    /// All selectable (non-source) target period IDs.
    pub fn target_period_ids(&self) -> BTreeSet<PeriodId> {
        self.target_periods.iter().map(|t| t.period_id).collect()
    }

    /// Number of selectable (non-source) target periods.
    pub fn target_count(&self) -> usize {
        self.target_periods.len()
    }

    /// Whether `period_id` is a valid selectable target period.
    pub fn is_selectable_target(&self, period_id: PeriodId) -> bool {
        self.target_periods
            .iter()
            .any(|t| t.period_id == period_id && period_id != self.source_period_id)
    }

    /// Toggle `period_id` in `selected` if it is a valid target period.
    /// Returns `true` if `selected` was modified.
    #[cfg(test)]
    pub fn toggle_target(&self, selected: &mut BTreeSet<PeriodId>, period_id: PeriodId) -> bool {
        if !self.is_selectable_target(period_id) {
            return false;
        }
        if !selected.remove(&period_id) {
            selected.insert(period_id);
        }
        true
    }

    /// Set whether `period_id` is in `selected` if it is a valid target period.
    /// Returns `true` if `selected` was modified.
    pub fn set_target_selected(
        &self,
        selected: &mut BTreeSet<PeriodId>,
        period_id: PeriodId,
        active: bool,
    ) -> bool {
        if !self.is_selectable_target(period_id) {
            return false;
        }
        if active {
            selected.insert(period_id)
        } else {
            selected.remove(&period_id)
        }
    }

    /// Select all target periods. Returns `true` if `selected` changed.
    pub fn select_all_targets(&self, selected: &mut BTreeSet<PeriodId>) -> bool {
        let all = self.target_period_ids();
        if *selected == all {
            return false;
        }
        *selected = all;
        true
    }

    /// Deselect all target periods. Returns `true` if `selected` changed.
    pub fn deselect_all_targets(selected: &mut BTreeSet<PeriodId>) -> bool {
        if selected.is_empty() {
            return false;
        }
        selected.clear();
        true
    }

    /// Whether every selectable target period is currently selected.
    pub fn all_targets_selected(&self, selected: &BTreeSet<PeriodId>) -> bool {
        let count = self.target_count();
        count > 0 && selected.len() == count && self.target_period_ids() == *selected
    }

    /// Compute the aggregated diff for `(row_idx, col_idx)` across `selected_targets`.
    pub fn cell_diff(
        &self,
        row_idx: usize,
        col_idx: usize,
        selected_targets: &BTreeSet<PeriodId>,
    ) -> Option<EnrollmentCellDiff> {
        let cell = self.rows.get(row_idx)?.cells.get(col_idx)?;
        let SourceCellState::Active { enrolled: after } = cell.source else {
            return None;
        };

        let mut changed_target_labels = Vec::new();
        for (target, outcome) in self.target_periods.iter().zip(&cell.per_target) {
            if !selected_targets.contains(&target.period_id) {
                continue;
            }
            if matches!(outcome, TargetCellOutcome::Changed { .. }) {
                changed_target_labels.push(target.short_label.clone());
            }
        }
        if changed_target_labels.is_empty() {
            return None;
        }
        let periods_summary = format_periods_summary(&changed_target_labels);
        Some(EnrollmentCellDiff {
            after,
            changed_target_labels,
            periods_summary,
        })
    }

    /// Compute the potential diff for `(row_idx, col_idx)` assuming all target periods are selected.
    /// Used to pre-measure stable column widths so toggling target checkboxes never shifts columns.
    pub fn potential_cell_diff(
        &self,
        row_idx: usize,
        col_idx: usize,
    ) -> Option<EnrollmentCellDiff> {
        let cell = self.rows.get(row_idx)?.cells.get(col_idx)?;
        let SourceCellState::Active { enrolled: after } = cell.source else {
            return None;
        };

        let mut changed_target_labels = Vec::new();
        for (target, outcome) in self.target_periods.iter().zip(&cell.per_target) {
            if matches!(outcome, TargetCellOutcome::Changed { .. }) {
                changed_target_labels.push(target.short_label.clone());
            }
        }
        if changed_target_labels.is_empty() {
            return None;
        }
        let periods_summary = format_periods_summary(&changed_target_labels);
        Some(EnrollmentCellDiff {
            after,
            changed_target_labels,
            periods_summary,
        })
    }

    /// Compute aggregate diff statistics across all currently selected target periods.
    pub fn diff_stats(&self, selected_targets: &BTreeSet<PeriodId>) -> DiffStats {
        let mut stats = DiffStats::default();
        if selected_targets.is_empty() {
            return stats;
        }
        for row in &self.rows {
            for cell in &row.cells {
                if !matches!(cell.source, SourceCellState::Active { .. }) {
                    continue;
                }
                let mut cell_changed = false;
                for (target, outcome) in self.target_periods.iter().zip(&cell.per_target) {
                    if !selected_targets.contains(&target.period_id) {
                        continue;
                    }
                    if let TargetCellOutcome::Changed { after, .. } = outcome {
                        stats.total_changes += 1;
                        if *after {
                            stats.enroll_count += 1;
                        } else {
                            stats.unenroll_count += 1;
                        }
                        cell_changed = true;
                    }
                }
                if cell_changed {
                    stats.changed_cells += 1;
                }
            }
        }
        stats
    }

    /// Live human-readable summary shown in the dialog header.
    pub fn selection_summary(&self, selected_targets: &BTreeSet<PeriodId>) -> String {
        let selected_count = self
            .target_periods
            .iter()
            .filter(|t| selected_targets.contains(&t.period_id))
            .count();
        if selected_count == 0 {
            return String::from("Sélectionnez une ou plusieurs périodes cibles ci-dessous");
        }
        let period_part = if selected_count == 1 {
            String::from("1 période sélectionnée")
        } else {
            format!("{selected_count} périodes sélectionnées")
        };

        let stats = self.diff_stats(selected_targets);
        if stats.total_changes == 0 {
            return format!("Aucune modification sur {period_part}");
        }

        let mod_part = if stats.total_changes == 1 {
            String::from("1 modification")
        } else {
            format!("{} modifications", stats.total_changes)
        };

        let mut detail_parts = Vec::new();
        if stats.enroll_count == 1 {
            detail_parts.push(String::from("1 inscription"));
        } else if stats.enroll_count > 1 {
            detail_parts.push(format!("{} inscriptions", stats.enroll_count));
        }
        if stats.unenroll_count == 1 {
            detail_parts.push(String::from("1 désinscription"));
        } else if stats.unenroll_count > 1 {
            detail_parts.push(format!("{} désinscriptions", stats.unenroll_count));
        }

        format!("{mod_part} sur {period_part} ({})", detail_parts.join(", "))
    }

    /// Rich per-period tooltip for a body cell.
    pub fn cell_tooltip(
        &self,
        row_idx: usize,
        col_idx: usize,
        selected_targets: &BTreeSet<PeriodId>,
    ) -> Option<String> {
        let row = self.rows.get(row_idx)?;
        let subject = self.subjects.get(col_idx)?;
        let cell = row.cells.get(col_idx)?;

        let mut lines = vec![format!("{} · {}", row.full_name, subject.name)];

        let source_line = match cell.source {
            SourceCellState::Active { enrolled: true } => {
                format!("Source ({}) : Inscrit", self.source_title)
            }
            SourceCellState::Active { enrolled: false } => {
                format!("Source ({}) : Non inscrit", self.source_title)
            }
            SourceCellState::Inactive {
                student_absent,
                subject_inactive,
            } => {
                let reason = format_inactive_reason(student_absent, subject_inactive);
                format!("Source ({}) : {reason}", self.source_title)
            }
        };
        lines.push(source_line);

        let source_is_inactive = matches!(cell.source, SourceCellState::Inactive { .. });

        for (target, outcome) in self.target_periods.iter().zip(&cell.per_target) {
            if !selected_targets.contains(&target.period_id) {
                continue;
            }
            let target_line = match outcome {
                TargetCellOutcome::Changed { before, after } => {
                    let b = if *before { "Inscrit" } else { "Non inscrit" };
                    let a = if *after { "Inscrit" } else { "Non inscrit" };
                    format!("{} : {b} → {a}", target.title)
                }
                TargetCellOutcome::Unchanged { enrolled } => {
                    if source_is_inactive {
                        let st = if *enrolled { "Inscrit" } else { "Non inscrit" };
                        format!("{} : {st} (inchangé)", target.title)
                    } else if *enrolled {
                        format!("{} : Déjà inscrit (inchangé)", target.title)
                    } else {
                        format!("{} : Déjà non inscrit (inchangé)", target.title)
                    }
                }
                TargetCellOutcome::Inactive {
                    student_absent,
                    subject_inactive,
                } => {
                    let reason = format_inactive_reason(*student_absent, *subject_inactive);
                    format!("{} : {reason}", target.title)
                }
            };
            lines.push(target_line);
        }

        Some(lines.join("\n"))
    }

    /// Tooltip text for a subject column header.
    pub fn subject_header_tooltip(&self, col_idx: usize) -> Option<String> {
        let subj = self.subjects.get(col_idx)?;
        if subj.inactive_on_source {
            Some(format!(
                "{}\nMatière inactive en période {}",
                subj.name,
                self.source_index + 1
            ))
        } else {
            Some(format!(
                "{}\nInscrits en période {} : {}",
                subj.name,
                self.source_index + 1,
                subj.sublabel
            ))
        }
    }

    /// Tooltip text for a student row header.
    pub fn row_header_tooltip(&self, row_idx: usize) -> Option<String> {
        let row = self.rows.get(row_idx)?;
        if row.student_absent_on_source {
            Some(format!(
                "{}\nÉlève absent en période {}",
                row.full_name,
                self.source_index + 1
            ))
        } else {
            Some(row.full_name.clone())
        }
    }
}

fn format_periods_summary(labels: &[String]) -> String {
    if labels.len() <= 3 {
        labels.join(", ")
    } else {
        format!("{} pér.", labels.len())
    }
}

fn format_inactive_reason(student_absent: bool, subject_inactive: bool) -> &'static str {
    match (student_absent, subject_inactive) {
        (true, true) => "Élève absent et matière inactive (ignoré)",
        (true, false) => "Élève absent (ignoré)",
        (false, true) => "Matière inactive (ignorée)",
        (false, false) => "Indisponible (ignoré)",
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
        excluded_periods: BTreeSet<PeriodId>,
    ) -> SubjectId {
        match apply(
            data,
            Op::Subject(SubjectOp::AddAfter(
                after,
                Subject {
                    parameters: SubjectParameters {
                        name: name.into(),
                        interrogation_parameters: Some(SubjectInterrogationParameters::default()),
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

    fn set_assignments(
        data: &mut Data,
        period_id: PeriodId,
        subject_id: SubjectId,
        students: BTreeSet<StudentId>,
    ) {
        apply(
            data,
            Op::Assignment(AssignmentOp::SetRow(period_id, subject_id, students)),
        );
    }

    #[test]
    fn from_parameters_requires_at_least_two_periods_and_valid_source() {
        let mut doc = Data::new();
        let p1 = add_period_after(&mut doc, None);
        assert!(
            DuplicateEnrollmentsDialogData::from_parameters(&doc.get_inner_data().params, p1)
                .is_none()
        );

        let _p2 = add_period_after(&mut doc, Some(p1));
        let invalid = unsafe { <PeriodId as collomatique_state::Id>::new(999_999) };
        assert!(
            DuplicateEnrollmentsDialogData::from_parameters(&doc.get_inner_data().params, invalid)
                .is_none()
        );
    }

    #[test]
    fn builds_sorted_rows_subjects_and_handles_active_and_inactive_states() {
        let mut doc = Data::new();
        let p1 = add_period_after(&mut doc, None);
        let p2 = add_period_after(&mut doc, Some(p1));
        let p3 = add_period_after(&mut doc, Some(p2));
        let p4 = add_period_after(&mut doc, Some(p3));

        // Add students out of alphabetical order to verify sorting.
        let s_charlie = add_student(&mut doc, "Curie", "Charlie", BTreeSet::from([p1]));
        let s_alice = add_student(&mut doc, "Adam", "Alice", BTreeSet::from([p4]));
        let s_bruno = add_student(&mut doc, "Benoit", "Bruno", BTreeSet::new());

        // Subjects: Maths (active all), Physique (inactive on P4), Chimie (inactive on P1).
        let subj_maths = add_subject(&mut doc, None, "Maths", BTreeSet::new());
        let subj_phys = add_subject(&mut doc, Some(subj_maths), "Physique", BTreeSet::from([p4]));
        let subj_chimie = add_subject(&mut doc, Some(subj_phys), "Chimie", BTreeSet::from([p1]));

        // Source P1 enrollments (present students: Alice, Bruno):
        // Maths: Alice enrolled, Bruno not enrolled -> 1/2
        set_assignments(&mut doc, p1, subj_maths, BTreeSet::from([s_alice]));
        // Physique: Bruno enrolled, Alice not enrolled -> 1/2
        set_assignments(&mut doc, p1, subj_phys, BTreeSet::from([s_bruno]));

        // Target P2 enrollments:
        // Maths: Bruno enrolled (Alice: false->true, Bruno: true->false)
        set_assignments(&mut doc, p2, subj_maths, BTreeSet::from([s_bruno]));
        // Physique: Alice enrolled, Bruno enrolled (Alice: true->false, Bruno: true->true unchanged)
        set_assignments(&mut doc, p2, subj_phys, BTreeSet::from([s_alice, s_bruno]));
        // Chimie: Alice enrolled (source inactive -> stays unchanged)
        set_assignments(&mut doc, p2, subj_chimie, BTreeSet::from([s_alice]));

        // Target P3 enrollments:
        // Maths: Alice enrolled (unchanged), Bruno not enrolled (unchanged)
        set_assignments(&mut doc, p3, subj_maths, BTreeSet::from([s_alice]));
        // Physique: nobody enrolled (Alice: false==false unchanged, Bruno: false->true)
        // Chimie: Charlie enrolled (source inactive -> stays unchanged)
        set_assignments(&mut doc, p3, subj_chimie, BTreeSet::from([s_charlie]));

        // Target P4 enrollments:
        // Alice absent on P4, Physique inactive on P4.
        // Maths: Bruno enrolled (Bruno: true->false)
        set_assignments(&mut doc, p4, subj_maths, BTreeSet::from([s_bruno]));

        let model =
            DuplicateEnrollmentsDialogData::from_parameters(&doc.get_inner_data().params, p1)
                .expect("should build dialog data");

        assert_eq!(model.title, "Dupliquer la période 1");
        assert_eq!(
            model.subtitle,
            "Sélectionnez les périodes vers lesquelles copier les inscriptions de la période 1."
        );
        assert_eq!(model.source_title, "Période 1");
        assert_eq!(model.target_count(), 3);
        let target_titles: Vec<&str> = model
            .target_periods
            .iter()
            .map(|t| t.title.as_str())
            .collect();
        assert_eq!(target_titles, vec!["Période 2", "Période 3", "Période 4"]);
        let target_labels: Vec<&str> = model
            .target_periods
            .iter()
            .map(|t| t.short_label.as_str())
            .collect();
        assert_eq!(target_labels, vec!["P2", "P3", "P4"]);

        // Subject headers
        assert_eq!(model.subjects.len(), 3);
        assert_eq!(model.subjects[0].name, "Maths");
        assert_eq!(model.subjects[0].sublabel, "1/2");
        assert!(!model.subjects[0].inactive_on_source);
        assert_eq!(model.subjects[1].name, "Physique");
        assert_eq!(model.subjects[1].sublabel, "1/2");
        assert!(!model.subjects[1].inactive_on_source);
        assert_eq!(model.subjects[2].name, "Chimie");
        assert_eq!(model.subjects[2].sublabel, "Inactive");
        assert!(model.subjects[2].inactive_on_source);

        // Row ordering: Adam Alice, Benoit Bruno, Curie Charlie
        let names: Vec<&str> = model.rows.iter().map(|r| r.full_name.as_str()).collect();
        assert_eq!(names, vec!["Alice Adam", "Bruno Benoit", "Charlie Curie"]);
        assert!(!model.rows[0].student_absent_on_source);
        assert!(!model.rows[1].student_absent_on_source);
        assert!(model.rows[2].student_absent_on_source);

        // Alice x Maths: source Active(true), P2 Changed(false->true), P3 Unchanged(true), P4 Inactive(student_absent)
        assert_eq!(
            model.rows[0].cells[0].source,
            SourceCellState::Active { enrolled: true }
        );
        assert_eq!(
            model.rows[0].cells[0].per_target,
            vec![
                TargetCellOutcome::Changed {
                    before: false,
                    after: true
                },
                TargetCellOutcome::Unchanged { enrolled: true },
                TargetCellOutcome::Inactive {
                    student_absent: true,
                    subject_inactive: false
                },
            ]
        );

        // Alice x Physique: source Active(false), P2 Changed(true->false), P3 Unchanged(false), P4 Inactive(both!)
        assert_eq!(
            model.rows[0].cells[1].per_target[2],
            TargetCellOutcome::Inactive {
                student_absent: true,
                subject_inactive: true
            }
        );

        // Alice x Chimie: source Inactive(subject_inactive), P2 Unchanged(true) -> never produces diff
        assert_eq!(
            model.rows[0].cells[2].source,
            SourceCellState::Inactive {
                student_absent: false,
                subject_inactive: true
            }
        );
        assert_eq!(
            model.rows[0].cells[2].per_target[0],
            TargetCellOutcome::Unchanged { enrolled: true }
        );

        // Charlie x Chimie: source Inactive(both!)
        assert_eq!(
            model.rows[2].cells[2].source,
            SourceCellState::Inactive {
                student_absent: true,
                subject_inactive: true
            }
        );

        // Selection helpers
        let mut selected = BTreeSet::new();
        assert_eq!(
            model.selection_summary(&selected),
            "Sélectionnez une ou plusieurs périodes cibles ci-dessous"
        );
        assert!(!model.is_selectable_target(p1));
        assert!(model.is_selectable_target(p2));
        assert!(!model.toggle_target(&mut selected, p1));
        assert!(selected.is_empty());

        // Select P3 only: only Bruno x Physique changes (false -> true): 1 inscription
        assert!(model.toggle_target(&mut selected, p3));
        assert_eq!(
            model.diff_stats(&selected),
            DiffStats {
                total_changes: 1,
                enroll_count: 1,
                unenroll_count: 0,
                changed_cells: 1,
            }
        );
        assert_eq!(
            model.selection_summary(&selected),
            "1 modification sur 1 période sélectionnée (1 inscription)"
        );

        // Select all targets (P2, P3, P4):
        // Alice x Maths: P2 (false->true) [1 enroll]
        // Alice x Physique: P2 (true->false) [1 unenroll]
        // Bruno x Maths: P2 (true->false), P4 (true->false) [2 unenrolls, 1 cell]
        // Bruno x Physique: P3 (false->true) [1 enroll]
        // Total: 5 changes (2 inscriptions, 3 désinscriptions), 4 changed cells.
        assert!(model.select_all_targets(&mut selected));
        assert!(model.all_targets_selected(&selected));
        assert!(!model.select_all_targets(&mut selected));

        assert_eq!(
            model.diff_stats(&selected),
            DiffStats {
                total_changes: 5,
                enroll_count: 2,
                unenroll_count: 3,
                changed_cells: 4,
            }
        );
        assert_eq!(
            model.selection_summary(&selected),
            "5 modifications sur 3 périodes sélectionnées (2 inscriptions, 3 désinscriptions)"
        );

        // Check Bruno x Maths cell_diff
        assert_eq!(
            model.cell_diff(1, 0, &selected),
            Some(EnrollmentCellDiff {
                after: false,
                changed_target_labels: vec![String::from("P2"), String::from("P4")],
                periods_summary: String::from("P2, P4"),
            })
        );
        // Inactive source cells never produce a diff
        assert_eq!(model.cell_diff(0, 2, &selected), None);
        assert_eq!(model.potential_cell_diff(2, 0), None);

        // Check rich tooltips
        assert_eq!(
            model.cell_tooltip(0, 0, &selected).as_deref(),
            Some(
                "Alice Adam · Maths\n\
                 Source (Période 1) : Inscrit\n\
                 Période 2 : Non inscrit → Inscrit\n\
                 Période 3 : Déjà inscrit (inchangé)\n\
                 Période 4 : Élève absent (ignoré)"
            )
        );
        assert_eq!(
            model.cell_tooltip(1, 1, &selected).as_deref(),
            Some(
                "Bruno Benoit · Physique\n\
                 Source (Période 1) : Inscrit\n\
                 Période 2 : Déjà inscrit (inchangé)\n\
                 Période 3 : Non inscrit → Inscrit\n\
                 Période 4 : Matière inactive (ignorée)"
            )
        );
        assert_eq!(
            model.cell_tooltip(0, 2, &selected).as_deref(),
            Some(
                "Alice Adam · Chimie\n\
                 Source (Période 1) : Matière inactive (ignorée)\n\
                 Période 2 : Inscrit (inchangé)\n\
                 Période 3 : Non inscrit (inchangé)\n\
                 Période 4 : Élève absent (ignoré)"
            )
        );
        assert_eq!(
            model.subject_header_tooltip(0).as_deref(),
            Some("Maths\nInscrits en période 1 : 1/2")
        );
        assert_eq!(
            model.subject_header_tooltip(2).as_deref(),
            Some("Chimie\nMatière inactive en période 1")
        );
        assert_eq!(
            model.row_header_tooltip(2).as_deref(),
            Some("Charlie Curie\nÉlève absent en période 1")
        );

        // Deselect all
        assert!(DuplicateEnrollmentsDialogData::deselect_all_targets(
            &mut selected
        ));
        assert!(selected.is_empty());
        assert!(!DuplicateEnrollmentsDialogData::deselect_all_targets(
            &mut selected
        ));

        // Explicit set_target_selected (idempotent & rejects source)
        assert!(!model.set_target_selected(&mut selected, p1, true));
        assert!(model.set_target_selected(&mut selected, p2, true));
        assert!(!model.set_target_selected(&mut selected, p2, true));
        assert!(model.set_target_selected(&mut selected, p2, false));
        assert!(!model.set_target_selected(&mut selected, p2, false));
        assert!(selected.is_empty());
    }

    #[test]
    fn periods_summary_compacts_above_three_and_zero_changes_summary_pluralizes() {
        let mut doc = Data::new();
        let p1 = add_period_after(&mut doc, None);
        let p2 = add_period_after(&mut doc, Some(p1));
        let p3 = add_period_after(&mut doc, Some(p2));
        let p4 = add_period_after(&mut doc, Some(p3));
        let p5 = add_period_after(&mut doc, Some(p4));

        let s1 = add_student(&mut doc, "Adam", "Alice", BTreeSet::new());
        let subj = add_subject(&mut doc, None, "Maths", BTreeSet::new());

        // Enrolled on P1 only -> P2, P3, P4, P5 all change (4 periods -> "4 pér.")
        set_assignments(&mut doc, p1, subj, BTreeSet::from([s1]));

        let model =
            DuplicateEnrollmentsDialogData::from_parameters(&doc.get_inner_data().params, p1)
                .unwrap();

        let all = model.target_period_ids();
        assert_eq!(all, BTreeSet::from([p2, p3, p4, p5]));
        let diff = model.cell_diff(0, 0, &all).unwrap();
        assert_eq!(diff.changed_target_labels, vec!["P2", "P3", "P4", "P5"]);
        assert_eq!(diff.periods_summary, "4 pér.");
        assert_eq!(model.potential_cell_diff(0, 0), Some(diff));

        // 3 targets -> "P2, P3, P4"
        let three = BTreeSet::from([p2, p3, p4]);
        let diff3 = model.cell_diff(0, 0, &three).unwrap();
        assert_eq!(diff3.periods_summary, "P2, P3, P4");

        // Now test 0 changes across 1 and 2 periods (P2 as source, P3 & P4 targets all unenrolled)
        let model_p2 =
            DuplicateEnrollmentsDialogData::from_parameters(&doc.get_inner_data().params, p2)
                .unwrap();
        assert_eq!(
            model_p2.selection_summary(&BTreeSet::from([p3])),
            "Aucune modification sur 1 période sélectionnée"
        );
        assert_eq!(
            model_p2.selection_summary(&BTreeSet::from([p3, p4])),
            "Aucune modification sur 2 périodes sélectionnées"
        );

        // Single unenrollment only (omit enroll half)
        assert_eq!(
            model_p2.selection_summary(&BTreeSet::from([p1])),
            "1 modification sur 1 période sélectionnée (1 désinscription)"
        );
        assert_eq!(
            model_p2.selection_summary(&BTreeSet::from([p1, p3])),
            "1 modification sur 2 périodes sélectionnées (1 désinscription)"
        );
    }
}
