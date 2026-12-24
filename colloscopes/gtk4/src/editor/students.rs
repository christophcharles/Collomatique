use gtk::prelude::{BoxExt, ButtonExt, OrientableExt, WidgetExt};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::StudentsUpdateOp;

pub(crate) mod dialog;

#[derive(Debug)]
pub enum StudentsInput {
    Update(
        collomatique_state_colloscopes::periods::Periods,
        collomatique_state_colloscopes::weeks::Weeks,
        collomatique_state_colloscopes::students::Students,
    ),
    EditStudentClicked(collomatique_state_colloscopes::StudentId),
    DeleteStudentClicked(collomatique_state_colloscopes::StudentId),
    AddStudentClicked,
    FilterChanged(Option<usize>),
    StudentEditResult(collomatique_state_colloscopes::students::Student),
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum StudentsOutput {
    UpdateOp(StudentsUpdateOp),
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

#[derive(Debug)]
enum StudentModificationReason {
    New,
    Edit(collomatique_state_colloscopes::StudentId),
}

#[derive(Debug, PartialEq, Eq)]
enum StudentFilter {
    NoFilter,
    NoPeriodLinked,
    Period(collomatique_state_colloscopes::PeriodId),
}

use crate::widgets::contact_list::ContactInfo;

pub struct Students {
    periods: collomatique_state_colloscopes::periods::Periods,
    weeks: collomatique_state_colloscopes::weeks::Weeks,
    students: collomatique_state_colloscopes::students::Students,

    student_modification_reason: StudentModificationReason,
    current_filter: StudentFilter,
    current_list: Vec<ContactInfo<collomatique_state_colloscopes::StudentId>>,

    contact_list:
        Controller<crate::widgets::contact_list::Widget<collomatique_state_colloscopes::StudentId>>,

    filter_dropdown: Controller<crate::widgets::droplist::Widget>,

    dialog: Controller<dialog::Dialog>,
}

impl Students {
    fn section_subtitle(&self) -> String {
        let total = self.students.student_map.len();
        if total == 0 {
            return String::from(
                "Gérez les élèves, leurs coordonnées et les périodes auxquelles ils participent.",
            );
        }
        let shown = self.current_list.len();
        if self.current_filter == StudentFilter::NoFilter {
            let word = if total <= 1 {
                "élève enregistré"
            } else {
                "élèves enregistrés"
            };
            format!("{total} {word}.")
        } else {
            let word = if shown <= 1 {
                "élève affiché"
            } else {
                "élèves affichés"
            };
            format!("{shown} {word} sur {total}.")
        }
    }

    fn empty_state_title(&self) -> &'static str {
        if self.students.student_map.is_empty() {
            "Aucun élève enregistré"
        } else {
            "Aucun élève pour ce filtre"
        }
    }

    fn empty_state_subtitle(&self) -> &'static str {
        if self.students.student_map.is_empty() {
            "Ajoutez un premier élève ou importez une liste depuis le panneau Importer."
        } else {
            "Changez le filtre de période ci-dessus pour afficher les autres élèves."
        }
    }
}

#[relm4::component(pub)]
impl Component for Students {
    type Input = StudentsInput;
    type Output = StudentsOutput;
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
                    set_spacing: 16,

                    // Section header
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 12,
                        set_valign: gtk::Align::Center,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_hexpand: true,
                            set_spacing: 2,
                            set_valign: gtk::Align::Center,

                            gtk::Label {
                                add_css_class: "title-4",
                                set_halign: gtk::Align::Start,
                                set_label: "Élèves",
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
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,
                            set_valign: gtk::Align::Center,

                            gtk::Box {
                                set_valign: gtk::Align::Center,
                                set_tooltip_text: Some("Filtrer les élèves par période"),
                                #[watch]
                                set_visible: !model.students.student_map.is_empty() && !model.periods.is_empty(),
                                append: model.filter_dropdown.widget(),
                            },

                            gtk::Button {
                                add_css_class: "suggested-action",
                                set_valign: gtk::Align::Center,
                                set_tooltip_text: Some("Ajouter un nouvel élève"),
                                connect_clicked => StudentsInput::AddStudentClicked,
                                adw::ButtonContent {
                                    set_icon_name: "list-add-symbolic",
                                    set_label: "Ajouter un élève",
                                },
                            },
                        },
                    },

                    #[local_ref]
                    contact_list_widget -> gtk::Box {
                        set_hexpand: true,
                    },

                    // Empty state card
                    gtk::Box {
                        add_css_class: "card",
                        set_orientation: gtk::Orientation::Vertical,
                        set_halign: gtk::Align::Fill,
                        #[watch]
                        set_visible: model.current_list.is_empty(),

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 8,
                            set_margin_top: 28,
                            set_margin_bottom: 28,
                            set_margin_start: 24,
                            set_margin_end: 24,

                            gtk::Label {
                                add_css_class: "title-4",
                                set_halign: gtk::Align::Center,
                                set_justify: gtk::Justification::Center,
                                set_wrap: true,
                                #[watch]
                                set_label: model.empty_state_title(),
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                set_halign: gtk::Align::Center,
                                set_justify: gtk::Justification::Center,
                                set_wrap: true,
                                #[watch]
                                set_label: model.empty_state_subtitle(),
                            },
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
        let contact_list = crate::widgets::contact_list::Widget::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                crate::widgets::contact_list::WidgetOutput::EditContact(id) => {
                    StudentsInput::EditStudentClicked(id)
                }
                crate::widgets::contact_list::WidgetOutput::DeleteContact(id) => {
                    StudentsInput::DeleteStudentClicked(id)
                }
            });
        let filter_dropdown = crate::widgets::droplist::Widget::builder()
            .launch(crate::widgets::droplist::WidgetParams {
                initial_list: vec!["Toutes les périodes".into(), "Aucune période".into()],
                initial_selected: Some(0),
                enable_search: false,
                width_request: 160,
            })
            .forward(sender.input_sender(), |msg| match msg {
                crate::widgets::droplist::WidgetOutput::SelectionChanged(num) => {
                    StudentsInput::FilterChanged(num)
                }
            });
        let dialog = dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                dialog::DialogOutput::Accepted(student_data) => {
                    StudentsInput::StudentEditResult(student_data)
                }
                dialog::DialogOutput::PresentParent => StudentsInput::PresentParent,
            });
        let model = Students {
            periods: collomatique_state_colloscopes::periods::Periods::default(),
            weeks: collomatique_state_colloscopes::weeks::Weeks::default(),
            students: collomatique_state_colloscopes::students::Students::default(),
            student_modification_reason: StudentModificationReason::New,
            current_filter: StudentFilter::NoFilter,
            current_list: vec![],
            contact_list,
            filter_dropdown,
            dialog,
        };
        let contact_list_widget = model.contact_list.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            StudentsInput::Update(new_periods, new_weeks, new_students) => {
                self.periods = new_periods;
                self.weeks = new_weeks;
                self.students = new_students;
                self.fix_current_filter_if_necessary();
                self.update_filter_droplist();
                self.update_current_list();
            }
            StudentsInput::DeleteStudentClicked(id) => {
                sender
                    .output(StudentsOutput::UpdateOp(StudentsUpdateOp::DeleteStudent(
                        id,
                    )))
                    .unwrap();
            }
            StudentsInput::EditStudentClicked(id) => {
                self.student_modification_reason = StudentModificationReason::Edit(id);
                let student_data = self
                    .students
                    .student_map
                    .get(&id)
                    .expect("Student id should be valid on edit");
                self.dialog
                    .sender()
                    .send(dialog::DialogInput::Show(
                        self.periods.clone(),
                        self.weeks.clone(),
                        student_data.clone(),
                    ))
                    .unwrap();
            }
            StudentsInput::AddStudentClicked => {
                self.student_modification_reason = StudentModificationReason::New;
                self.dialog
                    .sender()
                    .send(dialog::DialogInput::Show(
                        self.periods.clone(),
                        self.weeks.clone(),
                        collomatique_state_colloscopes::students::Student::default(),
                    ))
                    .unwrap();
            }
            StudentsInput::FilterChanged(num) => {
                self.current_filter = match num {
                    None => StudentFilter::NoFilter,
                    Some(0) => StudentFilter::NoFilter,
                    Some(1) => StudentFilter::NoPeriodLinked,
                    Some(x) => {
                        let index = x - 2;

                        StudentFilter::Period(
                            self.periods
                                .period_id_at(index)
                                .expect("index within bounds"),
                        )
                    }
                };
                self.update_current_list();
            }
            StudentsInput::StudentEditResult(student_data) => {
                sender
                    .output(StudentsOutput::UpdateOp(
                        match self.student_modification_reason {
                            StudentModificationReason::New => {
                                StudentsUpdateOp::AddNewStudent(student_data)
                            }
                            StudentModificationReason::Edit(student_id) => {
                                StudentsUpdateOp::UpdateStudent(student_id, student_data)
                            }
                        },
                    ))
                    .unwrap();
            }
            StudentsInput::PresentParent => {
                sender.output(StudentsOutput::PresentParent).unwrap();
            }
        }
    }
}

impl Students {
    fn fix_current_filter_if_necessary(&mut self) {
        if self.periods.is_empty() {
            self.current_filter = StudentFilter::NoFilter;
            return;
        }

        let StudentFilter::Period(period_id) = self.current_filter else {
            return;
        };

        if self.periods.find_period_position(period_id).is_some() {
            return;
        }

        self.current_filter = StudentFilter::NoFilter;
    }

    fn update_filter_droplist(&mut self) {
        let mut list = vec!["Toutes les périodes".into(), "Aucune période".into()];

        for period_id in self.periods.period_ids() {
            let period = collomatique_ui_text::rendering::render_period(
                &self.periods,
                &self.weeks,
                period_id,
            )
            .expect("the period comes from the document being displayed");
            list.push(format!("Période {}", period));
        }

        let num = match self.current_filter {
            StudentFilter::NoFilter => 0usize,
            StudentFilter::NoPeriodLinked => 1usize,
            StudentFilter::Period(period_id) => {
                let pos = self
                    .periods
                    .find_period_position(period_id)
                    .expect("Current filter should always point to a valid period");
                pos + 2
            }
        };

        self.filter_dropdown
            .sender()
            .send(crate::widgets::droplist::WidgetInput::UpdateList(
                list,
                Some(num),
            ))
            .unwrap();
    }

    fn update_current_list(&mut self) {
        self.current_list = vec![];

        for (student_id, student) in self.students.student_map.iter() {
            let keep_student = match self.current_filter {
                StudentFilter::NoFilter => true,
                StudentFilter::NoPeriodLinked => {
                    student.excluded_periods.len() == self.periods.period_count()
                }
                StudentFilter::Period(period_id) => !student.excluded_periods.contains(&period_id),
            };

            if keep_student {
                self.current_list.push(ContactInfo {
                    id: student_id,
                    contact: student.desc.clone(),
                    extra: {
                        let mut excluded_period_list: Vec<_> = student
                            .excluded_periods
                            .iter()
                            .map(|period_id| {
                                self.periods
                                    .find_period_position(*period_id)
                                    .expect("Period referenced by students should be valid")
                                    + 1
                            })
                            .collect();

                        excluded_period_list.sort();

                        let excluded_period_list: Vec<_> = excluded_period_list
                            .into_iter()
                            .map(|x| x.to_string())
                            .collect();

                        match excluded_period_list.len() {
                            0 => String::new(),
                            1 => format!("Exclu de la période {}", excluded_period_list[0]),
                            _ => format!(
                                "Exclu des périodes {} et {}",
                                excluded_period_list[..excluded_period_list.len() - 1].join(", "),
                                excluded_period_list.last().unwrap()
                            ),
                        }
                    },
                });
            }
        }

        self.current_list.sort();

        self.contact_list
            .sender()
            .send(crate::widgets::contact_list::WidgetInput::UpdateList(
                self.current_list.clone(),
            ))
            .unwrap();
    }
}
