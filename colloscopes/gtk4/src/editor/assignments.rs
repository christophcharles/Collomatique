use gtk::prelude::{BoxExt, OrientableExt, WidgetExt};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::AssignmentsUpdateOp;

use crate::widgets::period_selector;

mod assignments_display;

#[derive(Debug)]
pub enum AssignmentsInput {
    Update(
        collomatique_state_colloscopes::periods::Periods,
        collomatique_state_colloscopes::weeks::Weeks,
        collomatique_state_colloscopes::subjects::Subjects,
        collomatique_state_colloscopes::students::Students,
        collomatique_state_colloscopes::assignments::Assignments,
    ),
    SelectPeriod(collomatique_state_colloscopes::PeriodId),
    UpdateStatus(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::SubjectId,
        bool,
    ),
    UpdateStatusAll(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::SubjectId,
        bool,
    ),
    CopyPreviousPeriod(collomatique_state_colloscopes::PeriodId),
}

pub struct Assignments {
    periods: collomatique_state_colloscopes::periods::Periods,
    weeks: collomatique_state_colloscopes::weeks::Weeks,
    subjects: collomatique_state_colloscopes::subjects::Subjects,
    students: collomatique_state_colloscopes::students::Students,
    assignments: collomatique_state_colloscopes::assignments::Assignments,

    selected_period: Option<collomatique_state_colloscopes::PeriodId>,
    period_selector: Controller<period_selector::Widget>,
    period_display: Controller<assignments_display::PeriodDisplay>,
}

#[relm4::component(pub)]
impl Component for Assignments {
    type Input = AssignmentsInput;
    type Output = AssignmentsUpdateOp;
    type Init = ();
    type CommandOutput = ();

    view! {
        #[root]
        // Wider clamp than text/row panels (840) so multi-column
        // student x subject matrices fit comfortably on large screens
        // without premature horizontal scrolling, while staying centered.
        adw::Clamp {
            set_maximum_size: 1100,
            set_tightening_threshold: 700,
            set_hexpand: true,
            set_vexpand: true,

            #[wrap(Some)]
            set_child = &gtk::Box {
                set_hexpand: true,
                set_vexpand: true,
                set_orientation: gtk::Orientation::Vertical,
                set_margin_top: 24,
                set_margin_bottom: 24,
                set_margin_start: 18,
                set_margin_end: 18,
                set_spacing: 16,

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
                            set_label: "Inscriptions dans les matières",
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

                    // Period selector (only when there are 2+ periods)
                    append: model.period_selector.widget(),
                },

                // Active period display (fills remaining vertical space)
                gtk::Box {
                    set_hexpand: true,
                    set_vexpand: true,
                    #[watch]
                    set_visible: !model.periods.is_empty(),
                    append: model.period_display.widget(),
                },

                // Empty state (directly on background, no card, since items are period groups)
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 8,
                    set_halign: gtk::Align::Center,
                    set_valign: gtk::Align::Center,
                    set_vexpand: true,
                    set_margin_top: 32,
                    set_margin_bottom: 32,
                    set_margin_start: 24,
                    set_margin_end: 24,
                    #[watch]
                    set_visible: model.periods.is_empty(),

                    gtk::Label {
                        add_css_class: "title-4",
                        add_css_class: "dimmed",
                        set_halign: gtk::Align::Center,
                        set_justify: gtk::Justification::Center,
                        set_wrap: true,
                        set_label: "Aucune période configurée",
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        set_halign: gtk::Align::Center,
                        set_justify: gtk::Justification::Center,
                        set_wrap: true,
                        set_label: "Ajoutez d'abord des périodes dans le panneau Colloscope pour gérer les inscriptions.",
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
                        AssignmentsInput::SelectPeriod(period_id)
                    }
                });

        let period_display = assignments_display::PeriodDisplay::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                assignments_display::PeriodDisplayOutput::UpdateStatus(
                    period_id,
                    student_id,
                    subject_id,
                    new_status,
                ) => AssignmentsInput::UpdateStatus(period_id, student_id, subject_id, new_status),
                assignments_display::PeriodDisplayOutput::UpdateStatusAll(
                    period_id,
                    subject_id,
                    new_status,
                ) => AssignmentsInput::UpdateStatusAll(period_id, subject_id, new_status),
                assignments_display::PeriodDisplayOutput::CopyPreviousPeriod(period_id) => {
                    AssignmentsInput::CopyPreviousPeriod(period_id)
                }
            });

        let model = Assignments {
            periods: collomatique_state_colloscopes::periods::Periods::default(),
            weeks: collomatique_state_colloscopes::weeks::Weeks::default(),
            subjects: collomatique_state_colloscopes::subjects::Subjects::default(),
            students: collomatique_state_colloscopes::students::Students::default(),
            assignments: collomatique_state_colloscopes::assignments::Assignments::default(),
            selected_period: None,
            period_selector,
            period_display,
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            AssignmentsInput::Update(
                new_periods,
                new_weeks,
                new_subjects,
                new_students,
                new_assignments,
            ) => {
                self.periods = new_periods;
                self.weeks = new_weeks;
                self.subjects = new_subjects;
                self.students = new_students;
                self.assignments = new_assignments;

                period_selector::reconcile_selected_period(
                    &self.periods,
                    &mut self.selected_period,
                );
                self.update_period_selector();
                self.update_period_display();
            }
            AssignmentsInput::SelectPeriod(period_id) => {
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
            AssignmentsInput::UpdateStatus(period_id, student_id, subject_id, new_status) => {
                sender
                    .output(AssignmentsUpdateOp::Assign(
                        period_id, student_id, subject_id, new_status,
                    ))
                    .unwrap();
            }
            AssignmentsInput::CopyPreviousPeriod(period_id) => {
                if let Some(pos) = self.periods.find_period_position(period_id)
                    && pos > 0
                    && let Some(prev_id) = self.periods.period_id_at(pos - 1)
                {
                    sender
                        .output(AssignmentsUpdateOp::DuplicatePeriod(
                            prev_id,
                            std::collections::BTreeSet::from([period_id]),
                        ))
                        .unwrap();
                }
            }
            AssignmentsInput::UpdateStatusAll(period_id, subject_id, new_status) => {
                sender
                    .output(AssignmentsUpdateOp::AssignAll(
                        period_id, subject_id, new_status,
                    ))
                    .unwrap();
            }
        }
    }
}

impl Assignments {
    fn selected_period_index(&self) -> Option<usize> {
        let selected = self.selected_period?;
        self.periods.period_ids().position(|id| id == selected)
    }

    fn copy_previous_tooltip(&self) -> Option<String> {
        let selected = self.selected_period?;
        let prev_title =
            period_selector::previous_period_title(&self.periods, &self.weeks, selected)?;
        Some(format!(
            "Remplacer par les inscriptions de la période {prev_title}"
        ))
    }

    fn section_subtitle(&self) -> String {
        let period_count = self.periods.period_count();
        if period_count == 0 {
            return String::from(
                "Indiquez pour chaque période les matières suivies par chaque élève.",
            );
        }
        let student_count = self.students.student_map.len();
        let subject_count = self.subjects.ordered_subject_list.len();
        let period_word = if period_count <= 1 {
            "période"
        } else {
            "périodes"
        };
        let student_word = if student_count <= 1 {
            "élève"
        } else {
            "élèves"
        };
        let subject_word = if subject_count <= 1 {
            "matière"
        } else {
            "matières"
        };
        format!(
            "{period_count} {period_word} · {student_count} {student_word} · {subject_count} {subject_word}."
        )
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
        let data = self.selected_period.map(|id| {
            let filtered_subjects = self
                .subjects
                .ordered_subject_list
                .iter()
                .filter(|(_subject_id, subject)| !subject.excluded_periods.contains(&id))
                .map(|(sid, s)| (sid, s.clone()))
                .collect();

            let mut filtered_students: Vec<_> = self
                .students
                .student_map
                .iter()
                .filter_map(|(student_id, student)| {
                    if !student.excluded_periods.contains(&id) {
                        Some((student_id, student.clone()))
                    } else {
                        None
                    }
                })
                .collect();

            filtered_students.sort_by(|a, b| {
                let surname_cmp = a.1.desc.surname.cmp(&b.1.desc.surname);
                if surname_cmp != std::cmp::Ordering::Equal {
                    return surname_cmp;
                }

                let firstname_cmp = a.1.desc.firstname.cmp(&b.1.desc.firstname);
                if firstname_cmp != std::cmp::Ordering::Equal {
                    return firstname_cmp;
                }

                a.0.cmp(&b.0)
            });

            let period_index = self.selected_period_index().unwrap_or(0);
            assignments_display::PeriodDisplayData {
                period_id: id,
                title: collomatique_ui_text::rendering::render_period(
                    &self.periods,
                    &self.weeks,
                    id,
                )
                .expect("the period comes from the document being displayed"),
                has_previous_period: period_index > 0,
                copy_previous_tooltip: self.copy_previous_tooltip(),
                filtered_subjects,
                filtered_students,
                period_assignments: self
                    .assignments
                    .subjects_for_period(id)
                    .map(|(subject_id, students)| (subject_id, students.clone()))
                    .collect(),
            }
        });

        self.period_display
            .sender()
            .send(assignments_display::PeriodDisplayInput::UpdateData(data))
            .unwrap();
    }
}
