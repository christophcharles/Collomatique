use gtk::prelude::{BoxExt, OrientableExt, WidgetExt};
use relm4::factory::FactoryVecDeque;
use relm4::{Component, ComponentParts, ComponentSender};
use relm4::{adw, gtk};

use collomatique_ops::AssignmentsUpdateOp;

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

    period_factory: FactoryVecDeque<assignments_display::PeriodEntry>,
}

#[relm4::component(pub)]
impl Component for Assignments {
    type Input = AssignmentsInput;
    type Output = AssignmentsUpdateOp;
    type Init = ();
    type CommandOutput = ();

    view! {
        #[root]
        gtk::ScrolledWindow {
            set_hexpand: true,
            set_vexpand: true,
            set_policy: (gtk::PolicyType::Automatic, gtk::PolicyType::Automatic),

            // Wider clamp than text/row panels (840) so multi-column
            // student x subject matrices fit comfortably on large screens
            // without premature horizontal scrolling, while staying centered.
            adw::Clamp {
                set_maximum_size: 1100,
                set_tightening_threshold: 700,

                #[wrap(Some)]
                set_child = &gtk::Box {
                    set_hexpand: true,
                    set_orientation: gtk::Orientation::Vertical,
                    set_margin_top: 24,
                    set_margin_bottom: 32,
                    set_margin_start: 18,
                    set_margin_end: 18,
                    set_spacing: 24,

                    // Page header
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 2,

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

                    #[local_ref]
                    periods_widget -> gtk::Box {
                        set_hexpand: true,
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 24,
                        #[watch]
                        set_visible: !model.periods.is_empty(),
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
                            set_label: "Ajoutez d'abord des périodes dans le panneau Planning général pour gérer les inscriptions.",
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
        let period_factory = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                assignments_display::PeriodEntryOutput::UpdateStatus(
                    period_id,
                    student_id,
                    subject_id,
                    new_status,
                ) => AssignmentsInput::UpdateStatus(period_id, student_id, subject_id, new_status),
                assignments_display::PeriodEntryOutput::CopyPreviousPeriod(period_id) => {
                    AssignmentsInput::CopyPreviousPeriod(period_id)
                }
                assignments_display::PeriodEntryOutput::UpdateStatusAll(
                    period_id,
                    subject_id,
                    new_status,
                ) => AssignmentsInput::UpdateStatusAll(period_id, subject_id, new_status),
            });

        let model = Assignments {
            periods: collomatique_state_colloscopes::periods::Periods::default(),
            weeks: collomatique_state_colloscopes::weeks::Weeks::default(),
            subjects: collomatique_state_colloscopes::subjects::Subjects::default(),
            students: collomatique_state_colloscopes::students::Students::default(),
            assignments: collomatique_state_colloscopes::assignments::Assignments::default(),
            period_factory,
        };

        let periods_widget = model.period_factory.widget();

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

                self.update_period_factory();
            }
            AssignmentsInput::UpdateStatus(period_id, student_id, subject_id, new_status) => {
                sender
                    .output(AssignmentsUpdateOp::Assign(
                        period_id, student_id, subject_id, new_status,
                    ))
                    .unwrap();
            }
            AssignmentsInput::CopyPreviousPeriod(period_id) => {
                sender
                    .output(AssignmentsUpdateOp::DuplicatePreviousPeriod(period_id))
                    .unwrap();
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

    fn update_period_factory(&mut self) {
        let new_data = self
            .periods
            .period_ids()
            .enumerate()
            .map(|(period_index, id)| {
                let id = &id;

                let filtered_subjects = self
                    .subjects
                    .ordered_subject_list
                    .iter()
                    .filter(|(_subject_id, subject)| !subject.excluded_periods.contains(id))
                    .map(|(sid, s)| (sid, s.clone()))
                    .collect();

                let mut filtered_students: Vec<_> = self
                    .students
                    .student_map
                    .iter()
                    .filter_map(|(student_id, student)| {
                        if !student.excluded_periods.contains(id) {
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

                assignments_display::PeriodEntryData {
                    period_id: *id,
                    period_index,
                    title: collomatique_ui_text::rendering::render_period(
                        &self.periods,
                        &self.weeks,
                        *id,
                    )
                    .expect("the period comes from the document being displayed"),
                    filtered_subjects,
                    filtered_students,
                    period_assignments: self
                        .assignments
                        .subjects_for_period(*id)
                        .map(|(subject_id, students)| (subject_id, students.clone()))
                        .collect(),
                }
            })
            .collect::<Vec<_>>();

        crate::tools::factories::update_vec_deque(
            &mut self.period_factory,
            new_data.into_iter(),
            assignments_display::PeriodEntryInput::UpdateData,
        );
    }
}
