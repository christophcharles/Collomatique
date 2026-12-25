use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::{PeriodId, StudentId};

use crate::editor::duplicate_period_dialog::{
    DuplicateCell, DuplicatePeriodColumn, DuplicatePeriodDialogData, DuplicatePeriodRow,
};

use super::students_model::{format_student_row_tooltip, format_students_header_summary};

/// One period column in the students info & presence grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InfoPeriodColumn {
    pub period_id: PeriodId,
    pub index: usize,
    pub full_title: String,
    pub subtitle: String,
    pub full_label: String,
    pub present_count: usize,
    pub header_tooltip: String,
    pub can_duplicate: bool,
    pub duplicate_tooltip: String,
}

/// One student row in the students info & presence grid (sorted identically to
/// `StudentsGridModel` by `(surname, firstname, student_id)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InfoStudentRow {
    pub student_id: StudentId,
    pub surname: String,
    pub firstname: String,
    pub full_name: String,
    pub email: Option<String>,
    pub tel: Option<String>,
    pub all_periods_excluded: bool,
    pub row_tooltip: String,
    pub period_present: Vec<bool>,
}

/// Pure data snapshot powering the "Infos et présences" canvas.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct StudentsInfoModel {
    pub periods: Vec<InfoPeriodColumn>,
    pub email_filled_count: usize,
    pub tel_filled_count: usize,
    pub students: Vec<InfoStudentRow>,
}

/// Format a human-readable presence summary for a period column.
pub(crate) fn format_period_presence_summary(
    present_count: usize,
    total_students: usize,
) -> String {
    if total_students == 0 {
        String::from("Aucun élève enregistré")
    } else if total_students == 1 {
        format!("{present_count} / 1 élève présent")
    } else {
        format!("{present_count} / {total_students} élèves présents")
    }
}

impl StudentsInfoModel {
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

        let total_students = sorted_students.len();
        let mut present_counts = vec![0usize; period_count];
        let mut email_filled_count = 0usize;
        let mut tel_filled_count = 0usize;

        // 2. Build student rows and accumulate contact/presence counts.
        let students: Vec<InfoStudentRow> = sorted_students
            .into_iter()
            .map(|(student_id, student)| {
                let surname = student.desc.surname.clone();
                let firstname = student.desc.firstname.clone();
                let full_name = format!("{firstname} {surname}");
                let email = student.desc.email.as_ref().map(|e| e.to_string());
                let tel = student.desc.tel.as_ref().map(|t| t.to_string());

                if email.is_some() {
                    email_filled_count += 1;
                }
                if tel.is_some() {
                    tel_filled_count += 1;
                }

                let mut excluded_period_indices = Vec::new();
                let mut period_present = Vec::with_capacity(period_count);
                for (idx, &period_id) in ordered_periods.iter().enumerate() {
                    let present = !student.excluded_periods.contains(&period_id);
                    period_present.push(present);
                    if present {
                        present_counts[idx] += 1;
                    } else {
                        excluded_period_indices.push(idx);
                    }
                }

                let all_periods_excluded =
                    period_count > 0 && excluded_period_indices.len() == period_count;

                let row_tooltip = format_student_row_tooltip(
                    &full_name,
                    email.as_deref(),
                    tel.as_deref(),
                    &excluded_period_indices,
                    all_periods_excluded,
                );

                InfoStudentRow {
                    student_id,
                    surname,
                    firstname,
                    full_name,
                    email,
                    tel,
                    all_periods_excluded,
                    row_tooltip,
                    period_present,
                }
            })
            .collect();

        // 3. Build period columns in document order.
        let can_duplicate = period_count >= 2;
        let periods: Vec<InfoPeriodColumn> = ordered_periods
            .into_iter()
            .enumerate()
            .map(|(index, period_id)| {
                let full_title = format!("Période {}", index + 1);
                let subtitle = crate::editor::colloscope_group_lists::format_period_subtitle(
                    params, period_id,
                );
                let rendered = collomatique_ui_text::rendering::render_period(
                    &params.periods,
                    &params.weeks,
                    period_id,
                )
                .unwrap_or_else(|_| (index + 1).to_string());
                let full_label = format!("Période {rendered}");
                let present_count = present_counts[index];
                let presence_summary =
                    format_period_presence_summary(present_count, total_students);
                let header_tooltip =
                    format!("{full_label}\n{presence_summary}\nCliquer pour gérer la période");
                let duplicate_tooltip = if can_duplicate {
                    format!(
                        "Copier les présences de la période {} vers d'autres périodes",
                        index + 1
                    )
                } else {
                    String::from("Au moins deux périodes sont nécessaires pour dupliquer")
                };

                InfoPeriodColumn {
                    period_id,
                    index,
                    full_title,
                    subtitle,
                    full_label,
                    present_count,
                    header_tooltip,
                    can_duplicate,
                    duplicate_tooltip,
                }
            })
            .collect();

        Self {
            periods,
            email_filled_count,
            tel_filled_count,
            students,
        }
    }

    pub fn students_header_summary(&self) -> String {
        let partial_absences = self
            .students
            .iter()
            .filter(|row| row.period_present.iter().any(|&present| !present))
            .count();
        format_students_header_summary(self.students.len(), partial_absences)
    }

    pub fn email_header_summary(&self) -> String {
        if self.students.is_empty() {
            String::new()
        } else {
            format!("{}/{}", self.email_filled_count, self.students.len())
        }
    }

    pub fn tel_header_summary(&self) -> String {
        if self.students.is_empty() {
            String::new()
        } else {
            format!("{}/{}", self.tel_filled_count, self.students.len())
        }
    }

    pub fn period_presence_summary(&self, period_col: usize) -> String {
        let Some(period) = self.periods.get(period_col) else {
            return String::new();
        };
        format_period_presence_summary(period.present_count, self.students.len())
    }

    pub fn email_cell_tooltip(&self, row: usize) -> String {
        let Some(student) = self.students.get(row) else {
            return String::new();
        };
        let header = format!("{} · E-mail", student.full_name);
        match &student.email {
            Some(email) => format!("{header}\n{email}\nCliquer pour modifier"),
            None => format!("{header}\nNon renseigné\nCliquer pour ajouter"),
        }
    }

    pub fn tel_cell_tooltip(&self, row: usize) -> String {
        let Some(student) = self.students.get(row) else {
            return String::new();
        };
        let header = format!("{} · Téléphone", student.full_name);
        match &student.tel {
            Some(tel) => format!("{header}\n{tel}\nCliquer pour modifier"),
            None => format!("{header}\nNon renseigné\nCliquer pour ajouter"),
        }
    }

    pub fn period_cell_tooltip(&self, row: usize, period_col: usize) -> String {
        let (Some(student), Some(period)) = (self.students.get(row), self.periods.get(period_col))
        else {
            return String::new();
        };
        let present = student
            .period_present
            .get(period_col)
            .copied()
            .unwrap_or(false);
        let header = format!("{} · {}", student.full_name, period.full_title);
        if present {
            format!("{header}\nPrésent\nCliquer pour modifier")
        } else {
            format!("{header}\nAbsent\nCliquer pour modifier")
        }
    }

    pub fn find_student(&self, id: StudentId) -> Option<usize> {
        self.students.iter().position(|r| r.student_id == id)
    }

    pub fn find_period(&self, id: PeriodId) -> Option<usize> {
        self.periods.iter().position(|p| p.period_id == id)
    }

    /// Build the data payload for the reusable period-duplication modal dialog.
    ///
    /// Returns `None` if fewer than 2 periods exist or `source_period_id` is not found.
    pub(crate) fn build_duplicate_period_dialog_data(
        &self,
        source_period_id: PeriodId,
    ) -> Option<DuplicatePeriodDialogData> {
        if self.periods.len() < 2 {
            return None;
        }
        let source_col = self
            .periods
            .iter()
            .find(|p| p.period_id == source_period_id)?;

        let periods = self
            .periods
            .iter()
            .map(|p| DuplicatePeriodColumn {
                period_id: p.period_id,
                short_title: p.full_title.clone(),
                subtitle: p.subtitle.clone(),
                full_label: p.full_label.clone(),
                is_source: p.period_id == source_period_id,
            })
            .collect();

        let rows = self
            .students
            .iter()
            .map(|student| DuplicatePeriodRow {
                labels: vec![student.surname.clone(), student.firstname.clone()],
                sublabel: None,
                row_title: student.full_name.clone(),
                row_bg: None,
                is_relevant: true,
                cells: student
                    .period_present
                    .iter()
                    .map(|&present| DuplicateCell::Presence(present))
                    .collect(),
            })
            .collect();

        Some(DuplicatePeriodDialogData {
            title: format!("Dupliquer la période {}", source_col.index + 1),
            subtitle: format!(
                "Cochez les périodes vers lesquelles copier les présences de la période {}.",
                source_col.index + 1
            ),
            source_period_id,
            row_header_titles: vec![String::from("Nom"), String::from("Prénom")],
            periods,
            rows,
            inactive_tooltip: None,
            filter_relevant_label: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use collomatique_state::InMemoryData;
    use collomatique_state_colloscopes::ids::{NewId, PeriodId, StudentId};
    use collomatique_state_colloscopes::students::Student;
    use collomatique_state_colloscopes::weeks::WeekDesc;
    use collomatique_state_colloscopes::{
        Data, Op, PeriodOp, PersonWithContact, StudentOp, WeekOp,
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

    fn add_student(
        data: &mut Data,
        surname: &str,
        firstname: &str,
        email: Option<&str>,
        tel: Option<&str>,
        excluded_periods: BTreeSet<PeriodId>,
    ) -> StudentId {
        match apply(
            data,
            Op::Student(StudentOp::Add(Student {
                desc: PersonWithContact {
                    surname: surname.into(),
                    firstname: firstname.into(),
                    email: email.map(|s| NonEmptyString::new(s.into()).unwrap()),
                    tel: tel.map(|s| NonEmptyString::new(s.into()).unwrap()),
                },
                excluded_periods,
            })),
        ) {
            Some(NewId::StudentId(id)) => id,
            other => panic!("expected StudentId, got {other:?}"),
        }
    }

    #[test]
    fn empty_document_produces_empty_summaries() {
        let data = Data::new();
        let model = StudentsInfoModel::from_document(&data.get_inner_data().params);
        assert!(model.students.is_empty());
        assert!(model.periods.is_empty());
        assert_eq!(model.email_filled_count, 0);
        assert_eq!(model.tel_filled_count, 0);
        assert_eq!(model.students_header_summary(), "Aucun élève");
        assert_eq!(model.email_header_summary(), "");
        assert_eq!(model.tel_header_summary(), "");
    }

    #[test]
    fn students_sorted_and_contact_counts_and_tooltips() {
        let mut data = Data::new();
        let p1 = add_period_after(&mut data, None);
        let p2 = add_period_after(&mut data, Some(p1));
        add_weeks(&mut data, p1, 2);
        add_weeks(&mut data, p2, 1);

        let s_zola = add_student(
            &mut data,
            "Zola",
            "Alice",
            Some("alice.zola@example.fr"),
            None,
            BTreeSet::from([p1, p2]),
        );
        let s_adam_b = add_student(
            &mut data,
            "Adam",
            "Bruno",
            None,
            Some("0601020304"),
            BTreeSet::from([p2]),
        );
        let s_adam_a = add_student(
            &mut data,
            "Adam",
            "Alice",
            Some("alice.adam@example.fr"),
            Some("0611223344"),
            BTreeSet::new(),
        );

        let model = StudentsInfoModel::from_document(&data.get_inner_data().params);

        // Sorting matches StudentsGridModel: (surname, firstname, id)
        let ids: Vec<StudentId> = model.students.iter().map(|r| r.student_id).collect();
        assert_eq!(ids, vec![s_adam_a, s_adam_b, s_zola]);

        assert_eq!(model.find_student(s_adam_a), Some(0));
        assert_eq!(model.find_student(s_adam_b), Some(1));
        assert_eq!(model.find_student(s_zola), Some(2));
        assert_eq!(model.find_period(p1), Some(0));
        assert_eq!(model.find_period(p2), Some(1));

        // Contact counts & summaries
        assert_eq!(model.email_filled_count, 2);
        assert_eq!(model.tel_filled_count, 2);
        assert_eq!(model.email_header_summary(), "2/3");
        assert_eq!(model.tel_header_summary(), "2/3");
        assert_eq!(
            model.students_header_summary(),
            "3 élèves · 2 absents sur certaines périodes"
        );

        // Period columns & presence counts
        assert_eq!(model.periods.len(), 2);
        assert_eq!(model.periods[0].full_title, "Période 1");
        assert_eq!(model.periods[0].subtitle, "Semaines 1 à 2");
        assert_eq!(model.periods[0].present_count, 2);
        assert_eq!(model.period_presence_summary(0), "2 / 3 élèves présents");
        assert!(
            model.periods[0]
                .header_tooltip
                .contains("2 / 3 élèves présents")
        );
        assert!(
            model.periods[0]
                .header_tooltip
                .contains("Cliquer pour gérer la période")
        );

        assert_eq!(model.periods[1].full_title, "Période 2");
        assert_eq!(model.periods[1].subtitle, "Semaine 3");
        assert_eq!(model.periods[1].present_count, 1);
        assert_eq!(model.period_presence_summary(1), "1 / 3 élèves présents");

        // Student rows presence flags
        assert_eq!(model.students[0].period_present, vec![true, true]);
        assert!(!model.students[0].all_periods_excluded);
        assert_eq!(model.students[1].period_present, vec![true, false]);
        assert!(!model.students[1].all_periods_excluded);
        assert_eq!(model.students[2].period_present, vec![false, false]);
        assert!(model.students[2].all_periods_excluded);

        // Tooltips
        assert_eq!(
            model.email_cell_tooltip(0),
            "Alice Adam · E-mail\nalice.adam@example.fr\nCliquer pour modifier"
        );
        assert_eq!(
            model.email_cell_tooltip(1),
            "Bruno Adam · E-mail\nNon renseigné\nCliquer pour ajouter"
        );
        assert_eq!(
            model.tel_cell_tooltip(1),
            "Bruno Adam · Téléphone\n0601020304\nCliquer pour modifier"
        );
        assert_eq!(
            model.tel_cell_tooltip(2),
            "Alice Zola · Téléphone\nNon renseigné\nCliquer pour ajouter"
        );
        assert_eq!(
            model.period_cell_tooltip(1, 0),
            "Bruno Adam · Période 1\nPrésent\nCliquer pour modifier"
        );
        assert_eq!(
            model.period_cell_tooltip(1, 1),
            "Bruno Adam · Période 2\nAbsent\nCliquer pour modifier"
        );
    }

    #[test]
    fn zero_periods_never_marks_students_as_all_excluded() {
        let mut data = Data::new();
        add_student(&mut data, "Dupont", "Jean", None, None, BTreeSet::new());

        let model = StudentsInfoModel::from_document(&data.get_inner_data().params);
        assert_eq!(model.students.len(), 1);
        assert!(model.periods.is_empty());
        assert!(!model.students[0].all_periods_excluded);
        assert!(model.students[0].period_present.is_empty());
        assert_eq!(model.students_header_summary(), "1 élève");
        assert_eq!(model.email_header_summary(), "0/1");
        assert_eq!(model.tel_header_summary(), "0/1");
    }

    #[test]
    fn duplicate_period_dialog_data_requires_at_least_two_periods_and_maps_presences() {
        let mut data = Data::new();
        let p1 = add_period_after(&mut data, None);
        add_weeks(&mut data, p1, 2);
        add_student(&mut data, "Adam", "Alice", None, None, BTreeSet::new());

        // Single period -> cannot duplicate
        let model_one = StudentsInfoModel::from_document(&data.get_inner_data().params);
        assert!(!model_one.periods[0].can_duplicate);
        assert!(model_one.build_duplicate_period_dialog_data(p1).is_none());

        // Add second period and a student absent on P2
        let p2 = add_period_after(&mut data, Some(p1));
        add_weeks(&mut data, p2, 2);
        add_student(
            &mut data,
            "Benoît",
            "Bruno",
            None,
            None,
            BTreeSet::from([p2]),
        );

        let model = StudentsInfoModel::from_document(&data.get_inner_data().params);
        assert!(model.periods[0].can_duplicate);
        assert!(model.periods[1].can_duplicate);

        let dialog_data = model
            .build_duplicate_period_dialog_data(p1)
            .expect("2 periods allow duplication");
        assert_eq!(dialog_data.title, "Dupliquer la période 1");
        assert_eq!(
            dialog_data.subtitle,
            "Cochez les périodes vers lesquelles copier les présences de la période 1."
        );
        assert_eq!(dialog_data.source_period_id, p1);
        assert_eq!(dialog_data.row_header_titles, vec!["Nom", "Prénom"]);
        assert_eq!(dialog_data.periods.len(), 2);
        assert_eq!(dialog_data.periods[0].short_title, "Période 1");
        assert_eq!(dialog_data.periods[1].short_title, "Période 2");
        assert!(dialog_data.periods[0].is_source);
        assert!(!dialog_data.periods[1].is_source);
        assert_eq!(dialog_data.rows.len(), 2);
        assert_eq!(dialog_data.rows[0].labels, vec!["Adam", "Alice"]);
        assert_eq!(
            dialog_data.rows[0].cells,
            vec![DuplicateCell::Presence(true), DuplicateCell::Presence(true)]
        );
        assert_eq!(dialog_data.rows[1].labels, vec!["Benoît", "Bruno"]);
        assert_eq!(
            dialog_data.rows[1].cells,
            vec![
                DuplicateCell::Presence(true),
                DuplicateCell::Presence(false)
            ]
        );

        // Selecting P2 produces 1 modification (Bruno becomes present on P2).
        let targets = BTreeSet::from([p2]);
        assert_eq!(dialog_data.count_modifications(&targets), 1);
    }
}
