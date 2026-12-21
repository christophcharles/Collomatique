use std::collections::{BTreeMap, BTreeSet};

use gtk::prelude::{BoxExt, OrientableExt, WidgetExt};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::IncompatibilitiesUpdateOp;

use crate::widgets::period_selector;

mod edit_dialog;
mod exceptions_display;

#[derive(Debug)]
pub enum IncompatExceptionsInput {
    Update(
        collomatique_state_colloscopes::periods::Periods,
        collomatique_state_colloscopes::weeks::Weeks,
        collomatique_state_colloscopes::subjects::Subjects,
        collomatique_state_colloscopes::students::Students,
        collomatique_state_colloscopes::assignments::Assignments,
        collomatique_state_colloscopes::incompats::Incompats,
    ),
    SelectPeriod(collomatique_state_colloscopes::PeriodId),
    EditStudent(
        collomatique_state_colloscopes::PeriodId,
        usize,
        exceptions_display::StudentPeriodRowData,
    ),
    ResetStudent(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::StudentId,
        Vec<collomatique_state_colloscopes::IncompatId>,
    ),
    ApplyStudentChanges {
        period_id: collomatique_state_colloscopes::PeriodId,
        student_id: collomatique_state_colloscopes::StudentId,
        changes: Vec<(
            collomatique_state_colloscopes::IncompatId,
            Option<collomatique_state_colloscopes::IncompatLevel>,
        )>,
    },
    CopyPreviousPeriod(collomatique_state_colloscopes::PeriodId),
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum IncompatExceptionsOutput {
    UpdateOp(IncompatibilitiesUpdateOp),
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

pub struct IncompatExceptions {
    periods: collomatique_state_colloscopes::periods::Periods,
    weeks: collomatique_state_colloscopes::weeks::Weeks,
    subjects: collomatique_state_colloscopes::subjects::Subjects,
    students: collomatique_state_colloscopes::students::Students,
    assignments: collomatique_state_colloscopes::assignments::Assignments,
    incompats: collomatique_state_colloscopes::incompats::Incompats,

    selected_period: Option<collomatique_state_colloscopes::PeriodId>,
    period_selector: Controller<period_selector::Widget>,
    period_display: Controller<exceptions_display::PeriodDisplay>,
    edit_dialog: Controller<edit_dialog::Dialog>,
}

#[relm4::component(pub)]
impl Component for IncompatExceptions {
    type Input = IncompatExceptionsInput;
    type Output = IncompatExceptionsOutput;
    type Init = ();
    type CommandOutput = ();

    view! {
        #[root]
        gtk::ScrolledWindow {
            set_hexpand: true,
            set_vexpand: true,
            set_policy: (gtk::PolicyType::Automatic, gtk::PolicyType::Automatic),

            adw::Clamp {
                set_maximum_size: 840,
                set_tightening_threshold: 600,

                #[wrap(Some)]
                set_child = &gtk::Box {
                    set_hexpand: true,
                    set_orientation: gtk::Orientation::Vertical,
                    set_margin_top: 24,
                    set_margin_bottom: 32,
                    set_margin_start: 18,
                    set_margin_end: 18,
                    set_spacing: 24,

                    // Page header (title + subtitle on the left, period selector on the right)
                    gtk::Box {
                        set_hexpand: true,
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 12,
                        set_valign: gtk::Align::Center,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,
                            set_hexpand: true,
                            set_valign: gtk::Align::Center,

                            gtk::Label {
                                add_css_class: "title-3",
                                set_halign: gtk::Align::Start,
                                set_label: "Exceptions aux incompatibilités",
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_wrap: true,
                                #[watch]
                                set_label: &model.section_subtitle(),
                            },
                        },

                        gtk::Box {
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_visible: !model.incompats.incompat_map.is_empty(),
                            append: model.period_selector.widget(),
                        },
                    },

                    // Active period display
                    gtk::Box {
                        set_hexpand: true,
                        set_orientation: gtk::Orientation::Vertical,
                        #[watch]
                        set_visible: !model.periods.is_empty() && !model.incompats.incompat_map.is_empty(),
                        append: model.period_display.widget(),
                    },

                    // Empty state (directly on background, no card, since items are period groups)
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 8,
                        set_halign: gtk::Align::Center,
                        set_margin_top: 32,
                        set_margin_bottom: 32,
                        set_margin_start: 24,
                        set_margin_end: 24,
                        #[watch]
                        set_visible: model.periods.is_empty() || model.incompats.incompat_map.is_empty(),

                        gtk::Label {
                            add_css_class: "title-4",
                            add_css_class: "dimmed",
                            set_use_markup: false,
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            #[watch]
                            set_label: model.empty_state_title(),
                        },

                        gtk::Label {
                            add_css_class: "dimmed",
                            set_use_markup: false,
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            #[watch]
                            set_label: model.empty_state_body(),
                        },
                    },
                },
            },
        }
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let period_selector =
            period_selector::Widget::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    period_selector::WidgetOutput::Selected(period_id) => {
                        IncompatExceptionsInput::SelectPeriod(period_id)
                    }
                });

        let period_display = exceptions_display::PeriodDisplay::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                exceptions_display::PeriodDisplayOutput::EditStudent(
                    period_id,
                    period_number,
                    student,
                ) => IncompatExceptionsInput::EditStudent(period_id, period_number, student),
                exceptions_display::PeriodDisplayOutput::ResetStudent(
                    period_id,
                    student_id,
                    incompat_ids,
                ) => IncompatExceptionsInput::ResetStudent(period_id, student_id, incompat_ids),
                exceptions_display::PeriodDisplayOutput::CopyPreviousPeriod(period_id) => {
                    IncompatExceptionsInput::CopyPreviousPeriod(period_id)
                }
            });

        let edit_dialog = edit_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                edit_dialog::DialogOutput::Accepted {
                    period_id,
                    student_id,
                    changes,
                } => IncompatExceptionsInput::ApplyStudentChanges {
                    period_id,
                    student_id,
                    changes,
                },
                edit_dialog::DialogOutput::PresentParent => IncompatExceptionsInput::PresentParent,
            });

        let model = IncompatExceptions {
            periods: collomatique_state_colloscopes::periods::Periods::default(),
            weeks: collomatique_state_colloscopes::weeks::Weeks::default(),
            subjects: collomatique_state_colloscopes::subjects::Subjects::default(),
            students: collomatique_state_colloscopes::students::Students::default(),
            assignments: collomatique_state_colloscopes::assignments::Assignments::default(),
            incompats: collomatique_state_colloscopes::incompats::Incompats::default(),
            selected_period: None,
            period_selector,
            period_display,
            edit_dialog,
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            IncompatExceptionsInput::Update(
                new_periods,
                new_weeks,
                new_subjects,
                new_students,
                new_assignments,
                new_incompats,
            ) => {
                self.periods = new_periods;
                self.weeks = new_weeks;
                self.subjects = new_subjects;
                self.students = new_students;
                self.assignments = new_assignments;
                self.incompats = new_incompats;

                period_selector::reconcile_selected_period(
                    &self.periods,
                    &mut self.selected_period,
                );
                self.update_period_selector();
                self.update_period_display();
            }
            IncompatExceptionsInput::SelectPeriod(period_id) => {
                if self.selected_period == Some(period_id) {
                    return;
                }
                if !self.periods.period_ids().any(|id| id == period_id) {
                    return;
                }
                self.selected_period = Some(period_id);
                self.update_period_selector();
                self.update_period_display();
            }
            IncompatExceptionsInput::EditStudent(period_id, period_number, student) => {
                self.edit_dialog
                    .sender()
                    .send(edit_dialog::DialogInput::Show(
                        edit_dialog::DialogShowData {
                            period_id,
                            period_number,
                            student,
                        },
                    ))
                    .unwrap();
            }
            IncompatExceptionsInput::ResetStudent(period_id, student_id, incompat_ids) => {
                for incompat_id in incompat_ids {
                    sender
                        .output(IncompatExceptionsOutput::UpdateOp(
                            IncompatibilitiesUpdateOp::SetStudentLevel(
                                period_id,
                                student_id,
                                incompat_id,
                                None,
                            ),
                        ))
                        .unwrap();
                }
            }
            IncompatExceptionsInput::ApplyStudentChanges {
                period_id,
                student_id,
                changes,
            } => {
                for (incompat_id, new_level) in changes {
                    sender
                        .output(IncompatExceptionsOutput::UpdateOp(
                            IncompatibilitiesUpdateOp::SetStudentLevel(
                                period_id,
                                student_id,
                                incompat_id,
                                new_level,
                            ),
                        ))
                        .unwrap();
                }
            }
            IncompatExceptionsInput::CopyPreviousPeriod(period_id) => {
                sender
                    .output(IncompatExceptionsOutput::UpdateOp(
                        IncompatibilitiesUpdateOp::DuplicatePreviousPeriodOverrides(period_id),
                    ))
                    .unwrap();
            }
            IncompatExceptionsInput::PresentParent => {
                sender
                    .output(IncompatExceptionsOutput::PresentParent)
                    .unwrap();
            }
        }
    }
}

impl IncompatExceptions {
    fn section_subtitle(&self) -> String {
        let period_count = self.periods.period_count();
        let incompat_count = self.incompats.incompat_map.len();
        if period_count == 0 || incompat_count == 0 {
            return String::from(
                "Définissez des exceptions individuelles aux incompatibilités horaires par période et par élève.",
            );
        }
        let override_count = self.incompats.overrides.len();
        let period_word = if period_count <= 1 {
            "période"
        } else {
            "périodes"
        };
        let incompat_word = if incompat_count <= 1 {
            "incompatibilité"
        } else {
            "incompatibilités"
        };
        let override_part = if override_count == 0 {
            String::from("aucune exception")
        } else if override_count == 1 {
            String::from("1 exception")
        } else {
            format!("{override_count} exceptions")
        };
        format!(
            "{period_count} {period_word} · {incompat_count} {incompat_word} · {override_part}."
        )
    }

    fn empty_state_title(&self) -> &'static str {
        if self.periods.is_empty() {
            "Aucune période configurée"
        } else {
            "Aucune incompatibilité horaire définie"
        }
    }

    fn empty_state_body(&self) -> &'static str {
        if self.periods.is_empty() {
            "Ajoutez d'abord des périodes dans le panneau Planning général pour gérer les exceptions."
        } else {
            "Définissez d'abord des incompatibilités dans le panneau Incompatibilités horaires pour y ajouter des exceptions."
        }
    }

    fn update_period_selector(&self) {
        self.period_selector
            .sender()
            .send(period_selector::WidgetInput::Update {
                periods: self.periods.clone(),
                weeks: self.weeks.clone(),
                selected_period: self.selected_period,
            })
            .unwrap();
    }

    fn update_period_display(&mut self) {
        let data = if self.periods.is_empty() || self.incompats.incompat_map.is_empty() {
            None
        } else {
            let selected = self.selected_period;
            build_period_entries(
                &self.periods,
                &self.weeks,
                &self.subjects,
                &self.students,
                &self.assignments,
                &self.incompats,
            )
            .into_iter()
            .find(|entry| Some(entry.period_id) == selected)
        };

        let copy_previous_tooltip = self.selected_period.and_then(|sel| {
            let prev_title =
                period_selector::previous_period_title(&self.periods, &self.weeks, sel)?;
            Some(format!(
                "Dupliquer les exceptions de la période {prev_title}"
            ))
        });

        self.period_display
            .sender()
            .send(exceptions_display::PeriodDisplayInput::UpdateData {
                data,
                copy_previous_tooltip,
            })
            .unwrap();
    }
}

pub(crate) fn build_period_entries(
    periods: &collomatique_state_colloscopes::periods::Periods,
    weeks: &collomatique_state_colloscopes::weeks::Weeks,
    subjects: &collomatique_state_colloscopes::subjects::Subjects,
    students: &collomatique_state_colloscopes::students::Students,
    assignments: &collomatique_state_colloscopes::assignments::Assignments,
    incompats: &collomatique_state_colloscopes::incompats::Incompats,
) -> Vec<exceptions_display::PeriodEntryData> {
    let mut incompats_by_subject: BTreeMap<
        collomatique_state_colloscopes::SubjectId,
        Vec<(
            collomatique_state_colloscopes::IncompatId,
            String,
            collomatique_state_colloscopes::IncompatLevel,
        )>,
    > = BTreeMap::new();

    for (incompat_id, incompat) in incompats.incompat_map.iter() {
        incompats_by_subject
            .entry(incompat.subject_id)
            .or_default()
            .push((incompat_id, incompat.name.clone(), incompat.level));
    }

    periods
        .period_ids()
        .enumerate()
        .map(|(period_index, period_id)| {
            let title = collomatique_ui_text::rendering::render_period(periods, weeks, period_id)
                .expect("the period comes from the document being displayed");

            let mut running_subjects = Vec::new();
            let mut enrolled_student_ids = BTreeSet::new();

            for (subject_id, subject) in subjects.ordered_subject_list.iter() {
                if subject.excluded_periods.contains(&period_id) {
                    continue;
                }

                let Some(subject_incompats) = incompats_by_subject.get(&subject_id) else {
                    continue;
                };
                if subject_incompats.is_empty() {
                    continue;
                }

                let assigned_set = assignments.students(period_id, subject_id);
                if let Some(set) = assigned_set {
                    for student_id in set {
                        if students.student_map.contains(student_id) {
                            enrolled_student_ids.insert(*student_id);
                        }
                    }
                }

                running_subjects.push((
                    subject_id,
                    subject.parameters.name.clone(),
                    subject_incompats,
                    assigned_set,
                ));
            }

            let has_running_subject_with_incompats = !running_subjects.is_empty();

            let mut student_list: Vec<_> = enrolled_student_ids
                .into_iter()
                .filter_map(|student_id| {
                    students
                        .student_map
                        .get(&student_id)
                        .map(|student| (student_id, student))
                })
                .collect();

            student_list.sort_by(|(id_a, a), (id_b, b)| {
                a.desc
                    .surname
                    .cmp(&b.desc.surname)
                    .then_with(|| a.desc.firstname.cmp(&b.desc.firstname))
                    .then_with(|| id_a.cmp(id_b))
            });

            let student_rows: Vec<_> = student_list
                .into_iter()
                .map(|(student_id, student)| {
                    let student_subjects: Vec<_> = running_subjects
                        .iter()
                        .filter_map(
                            |(subject_id, subject_name, subject_incompats, assigned_set)| {
                                let assigned =
                                    assigned_set.is_some_and(|set| set.contains(&student_id));
                                if !assigned {
                                    return None;
                                }

                                let items = subject_incompats
                                    .iter()
                                    .map(|(incompat_id, name, default_level)| {
                                        let override_level = incompats
                                            .overrides
                                            .get(&(period_id, student_id, *incompat_id))
                                            .copied();
                                        exceptions_display::StudentIncompatItem {
                                            incompat_id: *incompat_id,
                                            name: name.clone(),
                                            default_level: *default_level,
                                            override_level,
                                        }
                                    })
                                    .collect();

                                Some(exceptions_display::StudentSubjectIncompats {
                                    subject_id: *subject_id,
                                    subject_name: subject_name.clone(),
                                    incompats: items,
                                })
                            },
                        )
                        .collect();

                    exceptions_display::StudentPeriodRowData {
                        student_id,
                        surname: student.desc.surname.clone(),
                        firstname: student.desc.firstname.clone(),
                        subjects: student_subjects,
                    }
                })
                .collect();

            let empty_reason = if !student_rows.is_empty() {
                None
            } else if has_running_subject_with_incompats {
                Some(exceptions_display::PeriodEmptyReason::NoEnrolledStudents)
            } else {
                Some(exceptions_display::PeriodEmptyReason::NoSubjectsWithIncompats)
            };

            exceptions_display::PeriodEntryData {
                period_id,
                period_index,
                title,
                students: student_rows,
                empty_reason,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::num::NonZeroU32;

    use collomatique_ops::{Desc, OpCategory};
    use collomatique_state::AppState;
    use collomatique_state::traits::Manager;
    use collomatique_state_colloscopes::{
        AssignmentOp, Data, IncompatId, IncompatLevel, IncompatOp, NewId, Op, PeriodId, PeriodOp,
        PersonWithContact, StudentId, StudentOp, Subject, SubjectId, SubjectOp, SubjectParameters,
        incompats::Incompatibility, students::Student,
    };

    use super::*;
    use exceptions_display::PeriodEmptyReason;

    fn desc() -> Desc {
        (OpCategory::None, "Test".into())
    }

    fn add_period(state: &mut AppState<Data, Desc>, after: Option<PeriodId>) -> PeriodId {
        let op = match after {
            None => PeriodOp::AddFront,
            Some(prev) => PeriodOp::AddAfter(prev),
        };
        match state.apply(Op::Period(op), desc()).unwrap() {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        }
    }

    fn add_subject(
        state: &mut AppState<Data, Desc>,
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
        match state
            .apply(Op::Subject(SubjectOp::AddAfter(after, subject)), desc())
            .unwrap()
        {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        }
    }

    fn add_student(state: &mut AppState<Data, Desc>, surname: &str, firstname: &str) -> StudentId {
        let student = Student {
            desc: PersonWithContact {
                surname: surname.to_string(),
                firstname: firstname.to_string(),
                ..Default::default()
            },
            excluded_periods: BTreeSet::new(),
        };
        match state
            .apply(Op::Student(StudentOp::Add(student)), desc())
            .unwrap()
        {
            Some(NewId::StudentId(id)) => id,
            other => panic!("expected StudentId, got {other:?}"),
        }
    }

    fn add_incompat(
        state: &mut AppState<Data, Desc>,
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
        match state
            .apply(Op::Incompat(IncompatOp::Add(incompat)), desc())
            .unwrap()
        {
            Some(NewId::IncompatId(id)) => id,
            other => panic!("expected IncompatId, got {other:?}"),
        }
    }

    fn assign(
        state: &mut AppState<Data, Desc>,
        period_id: PeriodId,
        student_id: StudentId,
        subject_id: SubjectId,
    ) {
        let mut set = state
            .get_data()
            .get_inner_data()
            .params
            .assignments
            .students(period_id, subject_id)
            .cloned()
            .unwrap_or_default();
        set.insert(student_id);
        state
            .apply(
                Op::Assignment(AssignmentOp::SetRow(period_id, subject_id, set)),
                desc(),
            )
            .unwrap();
    }

    fn set_override(
        state: &mut AppState<Data, Desc>,
        period_id: PeriodId,
        student_id: StudentId,
        incompat_id: IncompatId,
        level: Option<IncompatLevel>,
    ) {
        state
            .apply(
                Op::Incompat(IncompatOp::SetOverride(
                    period_id,
                    student_id,
                    incompat_id,
                    level,
                )),
                desc(),
            )
            .unwrap();
    }

    fn entries_for(state: &AppState<Data, Desc>) -> Vec<exceptions_display::PeriodEntryData> {
        let params = &state.get_data().get_inner_data().params;
        build_period_entries(
            &params.periods,
            &params.weeks,
            &params.subjects,
            &params.students,
            &params.assignments,
            &params.incompats,
        )
    }

    #[test]
    fn empty_reasons_distinguish_no_running_subjects_from_no_enrolled_students() {
        let mut state = AppState::<Data, Desc>::new(Data::default());
        let p1 = add_period(&mut state, None);
        let p2 = add_period(&mut state, Some(p1));
        let p3 = add_period(&mut state, Some(p2));

        // Subject without any incompatibility: should never appear or count as
        // a running subject with incompats.
        let s_no_incompat = add_subject(&mut state, None, "Histoire", BTreeSet::new());

        // Subject with an incompatibility, excluded on p1, running on p2 and p3.
        let s_with_incompat = add_subject(
            &mut state,
            Some(s_no_incompat),
            "Maths",
            BTreeSet::from([p1]),
        );
        let _inc = add_incompat(&mut state, s_with_incompat, "Lundi", IncompatLevel::Hard);

        let alice = add_student(&mut state, "Dupont", "Alice");
        // Alice is enrolled in s_no_incompat on p1 (still no incompats on p1)
        // and in s_with_incompat only on p3 (so p2 has a running subject with
        // incompats but 0 enrolled students).
        assign(&mut state, p1, alice, s_no_incompat);
        assign(&mut state, p3, alice, s_with_incompat);

        let entries = entries_for(&state);
        assert_eq!(entries.len(), 3);

        assert_eq!(entries[0].period_id, p1);
        assert_eq!(entries[0].period_index, 0);
        assert!(entries[0].students.is_empty());
        assert_eq!(
            entries[0].empty_reason,
            Some(PeriodEmptyReason::NoSubjectsWithIncompats)
        );

        assert_eq!(entries[1].period_id, p2);
        assert_eq!(entries[1].period_index, 1);
        assert!(entries[1].students.is_empty());
        assert_eq!(
            entries[1].empty_reason,
            Some(PeriodEmptyReason::NoEnrolledStudents)
        );

        assert_eq!(entries[2].period_id, p3);
        assert_eq!(entries[2].period_index, 2);
        assert_eq!(entries[2].students.len(), 1);
        assert_eq!(entries[2].students[0].student_id, alice);
        assert_eq!(entries[2].students[0].subjects.len(), 1);
        assert_eq!(
            entries[2].students[0].subjects[0].subject_id,
            s_with_incompat
        );
        assert_eq!(entries[2].empty_reason, None);
    }

    #[test]
    fn preserves_document_subject_order_student_sort_and_incompat_id_order() {
        let mut state = AppState::<Data, Desc>::new(Data::default());
        let p1 = add_period(&mut state, None);

        // Insert subjects at front so document order is [s_second, s_first],
        // opposite to SubjectId order.
        let s_first = add_subject(&mut state, None, "Z-Première créée", BTreeSet::new());
        let s_second = add_subject(&mut state, None, "A-Deuxième créée", BTreeSet::new());
        let s_empty = add_subject(&mut state, None, "Sans élèves", BTreeSet::new());
        assert!(s_first < s_second);

        let inc_b = add_incompat(&mut state, s_second, "Mardi", IncompatLevel::Soft);
        let inc_a = add_incompat(&mut state, s_second, "Lundi", IncompatLevel::Hard);
        let inc_first = add_incompat(&mut state, s_first, "Mercredi", IncompatLevel::NotEnforced);
        let _inc_empty = add_incompat(&mut state, s_empty, "Jeudi", IncompatLevel::Hard);
        assert!(inc_b < inc_a);

        // Students with surname and firstname collisions to test all 3 sort keys.
        let st_martin_b_1 = add_student(&mut state, "Martin", "Bruno");
        let st_martin_a = add_student(&mut state, "Martin", "Alice");
        let st_bernard = add_student(&mut state, "Bernard", "Zoe");
        let st_martin_b_2 = add_student(&mut state, "Martin", "Bruno");
        assert!(st_martin_b_1 < st_martin_b_2);

        for student in [st_martin_b_2, st_martin_b_1, st_martin_a, st_bernard] {
            assign(&mut state, p1, student, s_second);
        }
        assign(&mut state, p1, st_bernard, s_first);

        let entries = entries_for(&state);
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry.empty_reason, None);

        // Students sorted by (surname, firstname, student_id).
        let student_ids: Vec<_> = entry.students.iter().map(|row| row.student_id).collect();
        assert_eq!(
            student_ids,
            vec![st_bernard, st_martin_a, st_martin_b_1, st_martin_b_2]
        );

        // Bernard is enrolled in both s_second and s_first; document order is preserved.
        let bernard_subjects: Vec<_> = entry.students[0]
            .subjects
            .iter()
            .map(|s| s.subject_id)
            .collect();
        assert_eq!(bernard_subjects, vec![s_second, s_first]);

        // Incompats follow ascending IncompatId order (inc_b before inc_a even
        // though "Mardi" > "Lundi").
        let col_ids: Vec<_> = entry.students[0].subjects[0]
            .incompats
            .iter()
            .map(|c| c.incompat_id)
            .collect();
        assert_eq!(col_ids, vec![inc_b, inc_a]);

        assert_eq!(entry.students[0].subjects[1].incompats.len(), 1);
        assert_eq!(
            entry.students[0].subjects[1].incompats[0].incompat_id,
            inc_first
        );
    }

    #[test]
    fn isolates_overrides_across_periods_and_preserves_override_equal_to_default_verbatim() {
        let mut state = AppState::<Data, Desc>::new(Data::default());
        let p1 = add_period(&mut state, None);
        let p2 = add_period(&mut state, Some(p1));

        let subj = add_subject(&mut state, None, "Physique", BTreeSet::new());
        let inc_hard = add_incompat(&mut state, subj, "Sport", IncompatLevel::Hard);
        let inc_soft = add_incompat(&mut state, subj, "Musique", IncompatLevel::Soft);

        let alice = add_student(&mut state, "Curie", "Marie");
        let bob = add_student(&mut state, "Newton", "Isaac");

        assign(&mut state, p1, alice, subj);
        assign(&mut state, p1, bob, subj);
        assign(&mut state, p2, alice, subj);

        // On p1: Alice has an explicit override equal to the default level (Hard),
        // and another override (NotEnforced) on inc_soft. Bob has no overrides.
        set_override(&mut state, p1, alice, inc_hard, Some(IncompatLevel::Hard));
        set_override(
            &mut state,
            p1,
            alice,
            inc_soft,
            Some(IncompatLevel::NotEnforced),
        );
        // On p2: Alice has a different override on inc_hard only.
        set_override(&mut state, p2, alice, inc_hard, Some(IncompatLevel::Soft));

        let entries = entries_for(&state);
        assert_eq!(entries.len(), 2);

        // Period 1
        let p1_students = &entries[0].students;
        assert_eq!(p1_students.len(), 2);
        assert_eq!(p1_students[0].student_id, alice);
        let alice_p1_overrides: BTreeMap<_, _> = p1_students[0].subjects[0]
            .incompats
            .iter()
            .filter_map(|item| item.override_level.map(|lvl| (item.incompat_id, lvl)))
            .collect();
        assert_eq!(
            alice_p1_overrides,
            BTreeMap::from([
                (inc_hard, IncompatLevel::Hard),
                (inc_soft, IncompatLevel::NotEnforced),
            ])
        );
        assert_eq!(p1_students[1].student_id, bob);
        assert_eq!(p1_students[1].override_count(), 0);

        // Period 2: only Alice is assigned, and p1's overrides do not leak.
        let p2_students = &entries[1].students;
        assert_eq!(p2_students.len(), 1);
        assert_eq!(p2_students[0].student_id, alice);
        let alice_p2_overrides: BTreeMap<_, _> = p2_students[0].subjects[0]
            .incompats
            .iter()
            .filter_map(|item| item.override_level.map(|lvl| (item.incompat_id, lvl)))
            .collect();
        assert_eq!(
            alice_p2_overrides,
            BTreeMap::from([(inc_hard, IncompatLevel::Soft)])
        );
    }
}
