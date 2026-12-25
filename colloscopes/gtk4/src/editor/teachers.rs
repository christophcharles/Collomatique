use gtk::prelude::{BoxExt, ButtonExt, OrientableExt, WidgetExt};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::TeachersUpdateOp;

pub(crate) mod dialog;

#[derive(Debug)]
pub enum TeachersInput {
    Update(
        collomatique_state_colloscopes::subjects::Subjects,
        collomatique_state_colloscopes::teachers::Teachers,
    ),
    EditTeacherClicked(collomatique_state_colloscopes::TeacherId),
    DeleteTeacherClicked(collomatique_state_colloscopes::TeacherId),
    AddTeacherClicked,
    FilterChanged(Option<usize>),
    TeacherEditResult(collomatique_state_colloscopes::teachers::Teacher),
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum TeachersOutput {
    UpdateOp(TeachersUpdateOp),
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

#[derive(Debug)]
enum TeacherModificationReason {
    New,
    Edit(collomatique_state_colloscopes::TeacherId),
}

#[derive(Debug, PartialEq, Eq)]
enum TeacherFilter {
    NoFilter,
    NoSubjectLinked,
    Subject(collomatique_state_colloscopes::SubjectId),
}

use crate::widgets::contact_list::ContactInfo;

pub struct Teachers {
    subjects: collomatique_state_colloscopes::subjects::Subjects,
    teachers: collomatique_state_colloscopes::teachers::Teachers,

    teacher_modification_reason: TeacherModificationReason,
    current_filter: TeacherFilter,
    current_list: Vec<ContactInfo<collomatique_state_colloscopes::TeacherId>>,

    contact_list:
        Controller<crate::widgets::contact_list::Widget<collomatique_state_colloscopes::TeacherId>>,

    filter_dropdown: Controller<crate::widgets::droplist::Widget>,

    dialog: Controller<dialog::Dialog>,
}

impl Teachers {
    fn section_subtitle(&self) -> String {
        let total = self.teachers.teacher_map.len();
        if total == 0 {
            return String::from(
                "Gérez les colleurs, leurs coordonnées et les matières dans lesquelles ils interviennent.",
            );
        }
        let shown = self.current_list.len();
        if self.current_filter == TeacherFilter::NoFilter {
            let word = if total <= 1 {
                "colleur enregistré"
            } else {
                "colleurs enregistrés"
            };
            format!("{total} {word}.")
        } else {
            let word = if shown <= 1 {
                "colleur affiché"
            } else {
                "colleurs affichés"
            };
            format!("{shown} {word} sur {total}.")
        }
    }

    fn empty_state_title(&self) -> &'static str {
        if self.teachers.teacher_map.is_empty() {
            "Aucun colleur enregistré"
        } else {
            "Aucun colleur pour ce filtre"
        }
    }

    fn empty_state_subtitle(&self) -> &'static str {
        if self.teachers.teacher_map.is_empty() {
            "Ajoutez un premier colleur ou importez une liste depuis le panneau Importer."
        } else {
            "Changez le filtre de matière ci-dessus pour afficher les autres colleurs."
        }
    }
}

#[relm4::component(pub)]
impl Component for Teachers {
    type Input = TeachersInput;
    type Output = TeachersOutput;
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
                                set_label: "Colleurs",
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
                                set_tooltip_text: Some("Filtrer les colleurs par matière"),
                                #[watch]
                                set_visible: !model.teachers.teacher_map.is_empty(),
                                append: model.filter_dropdown.widget(),
                            },

                            gtk::Button {
                                add_css_class: "suggested-action",
                                set_valign: gtk::Align::Center,
                                set_tooltip_text: Some("Ajouter un nouveau colleur"),
                                connect_clicked => TeachersInput::AddTeacherClicked,
                                adw::ButtonContent {
                                    set_icon_name: "list-add-symbolic",
                                    set_label: "Ajouter un colleur",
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
                    TeachersInput::EditTeacherClicked(id)
                }
                crate::widgets::contact_list::WidgetOutput::DeleteContact(id) => {
                    TeachersInput::DeleteTeacherClicked(id)
                }
            });
        let filter_dropdown = crate::widgets::droplist::Widget::builder()
            .launch(crate::widgets::droplist::WidgetParams {
                initial_list: vec!["Toutes les matières".into(), "Aucune matière".into()],
                initial_selected: Some(0),
                enable_search: false,
                width_request: 160,
            })
            .forward(sender.input_sender(), |msg| match msg {
                crate::widgets::droplist::WidgetOutput::SelectionChanged(num) => {
                    TeachersInput::FilterChanged(num)
                }
            });
        let dialog = dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                dialog::DialogOutput::Accepted(teacher_data) => {
                    TeachersInput::TeacherEditResult(teacher_data)
                }
                dialog::DialogOutput::PresentParent => TeachersInput::PresentParent,
            });
        let model = Teachers {
            subjects: collomatique_state_colloscopes::subjects::Subjects::default(),
            teachers: collomatique_state_colloscopes::teachers::Teachers::default(),
            teacher_modification_reason: TeacherModificationReason::New,
            current_filter: TeacherFilter::NoFilter,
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
            TeachersInput::Update(new_subjects, new_teachers) => {
                self.subjects = new_subjects;
                self.teachers = new_teachers;
                self.fix_current_filter_if_necessary();
                self.update_filter_droplist();
                self.update_current_list();
            }
            TeachersInput::DeleteTeacherClicked(id) => {
                sender
                    .output(TeachersOutput::UpdateOp(TeachersUpdateOp::DeleteTeacher(
                        id,
                    )))
                    .unwrap();
            }
            TeachersInput::EditTeacherClicked(id) => {
                self.teacher_modification_reason = TeacherModificationReason::Edit(id);
                let teacher_data = self
                    .teachers
                    .teacher_map
                    .get(&id)
                    .expect("Teacher id should be valid on edit");
                self.dialog
                    .sender()
                    .send(dialog::DialogInput::Show(
                        self.subjects.clone(),
                        teacher_data.clone(),
                    ))
                    .unwrap();
            }
            TeachersInput::AddTeacherClicked => {
                self.teacher_modification_reason = TeacherModificationReason::New;
                self.dialog
                    .sender()
                    .send(dialog::DialogInput::Show(
                        self.subjects.clone(),
                        collomatique_state_colloscopes::teachers::Teacher::default(),
                    ))
                    .unwrap();
            }
            TeachersInput::FilterChanged(num) => {
                self.current_filter = match num {
                    None => TeacherFilter::NoFilter,
                    Some(0) => TeacherFilter::NoFilter,
                    Some(1) => TeacherFilter::NoSubjectLinked,
                    Some(x) => {
                        let index = x - 2;
                        TeacherFilter::Subject(
                            self.filtered_list_position_to_subject_id(index)
                                .expect("Index in subject list should be valid"),
                        )
                    }
                };
                self.update_current_list();
            }
            TeachersInput::TeacherEditResult(teacher_data) => {
                sender
                    .output(TeachersOutput::UpdateOp(
                        match self.teacher_modification_reason {
                            TeacherModificationReason::New => {
                                TeachersUpdateOp::AddNewTeacher(teacher_data)
                            }
                            TeacherModificationReason::Edit(teacher_id) => {
                                TeachersUpdateOp::UpdateTeacher(teacher_id, teacher_data)
                            }
                        },
                    ))
                    .unwrap();
            }
            TeachersInput::PresentParent => {
                sender.output(TeachersOutput::PresentParent).unwrap();
            }
        }
    }
}

impl Teachers {
    fn fix_current_filter_if_necessary(&mut self) {
        let TeacherFilter::Subject(subject_id) = self.current_filter else {
            return;
        };

        if let Some(subject) = self.subjects.find_subject(subject_id)
            && subject.parameters.interrogation_parameters.is_some()
        {
            return;
        }

        self.current_filter = TeacherFilter::NoFilter;
    }

    fn find_subject_position_in_filtered_list(
        &self,
        subject_id: collomatique_state_colloscopes::SubjectId,
    ) -> Option<usize> {
        let mut pos = 0usize;
        for (id, subject) in self.subjects.ordered_subject_list.iter() {
            if subject.parameters.interrogation_parameters.is_none() {
                continue;
            }
            if subject_id == id {
                return Some(pos);
            }
            pos += 1;
        }
        None
    }

    fn filtered_list_position_to_subject_id(
        &self,
        pos: usize,
    ) -> Option<collomatique_state_colloscopes::SubjectId> {
        let mut current_pos = 0usize;
        for (subject_id, subject) in self.subjects.ordered_subject_list.iter() {
            if subject.parameters.interrogation_parameters.is_none() {
                continue;
            }
            if current_pos == pos {
                return Some(subject_id);
            }
            current_pos += 1;
        }
        None
    }

    fn update_filter_droplist(&mut self) {
        let mut list = vec!["Toutes les matières".into(), "Aucune matière".into()];

        for (_subject_id, subject) in self.subjects.ordered_subject_list.iter() {
            if subject.parameters.interrogation_parameters.is_none() {
                continue;
            }
            list.push(subject.parameters.name.clone());
        }

        let num = match self.current_filter {
            TeacherFilter::NoFilter => 0usize,
            TeacherFilter::NoSubjectLinked => 1usize,
            TeacherFilter::Subject(subject_id) => {
                let pos = self
                    .find_subject_position_in_filtered_list(subject_id)
                    .expect("Current filter should always point to a valid subject");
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

        for (teacher_id, teacher) in self.teachers.teacher_map.iter() {
            let keep_teacher = match self.current_filter {
                TeacherFilter::NoFilter => true,
                TeacherFilter::NoSubjectLinked => teacher.subjects.is_empty(),
                TeacherFilter::Subject(subject_id) => teacher.subjects.contains(&subject_id),
            };

            if keep_teacher {
                self.current_list.push(ContactInfo {
                    id: teacher_id,
                    contact: teacher.desc.clone(),
                    extra: {
                        let subject_list: Vec<_> = teacher
                            .subjects
                            .iter()
                            .map(|subject_id| {
                                self.subjects
                                    .find_subject(*subject_id)
                                    .expect("Subject referenced by teachers should be valid")
                                    .parameters
                                    .name
                                    .clone()
                            })
                            .collect();

                        subject_list.join(", ")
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
