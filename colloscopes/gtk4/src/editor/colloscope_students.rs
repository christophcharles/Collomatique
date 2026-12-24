use gtk::prelude::{BoxExt, ButtonExt, ObjectExt, OrientableExt, ToggleButtonExt, WidgetExt};
use relm4::gtk;
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, SimpleComponent,
};

use collomatique_state_colloscopes::colloscope_params::Parameters;

use crate::editor::entity_dialogs::DirectEditRequest;

mod cell_popover;
pub(crate) mod student_popover;
mod students_canvas;
mod students_display;
pub(crate) mod students_header_popover;
mod students_layout;
mod students_model;
mod subject_popover;

pub(crate) use student_popover::{
    build_student_period_presence_op, build_student_popover_sync_data,
};
pub(crate) use students_model::{format_student_row_tooltip, students_header_summary};

#[derive(Debug)]
pub enum ColloscopeStudentsInput {
    Update(Parameters),
    ToggleFreezeHeaders(bool),
    UpdateOp(collomatique_ops::UpdateOp),
    DirectEdit(DirectEditRequest),
    OpenImportPanel,
    OpenSubjects,
}

#[derive(Debug)]
pub enum ColloscopeStudentsOutput {
    UpdateOp(collomatique_ops::UpdateOp),
    DirectEdit(DirectEditRequest),
    OpenImportPanel,
    OpenSubjects,
}

pub struct ColloscopeStudents {
    freeze_headers: bool,
    students_display: Controller<students_display::Display>,
}

#[relm4::component(pub)]
impl SimpleComponent for ColloscopeStudents {
    type Init = ();
    type Input = ColloscopeStudentsInput;
    type Output = ColloscopeStudentsOutput;

    view! {
        #[root]
        gtk::Box {
            set_hexpand: true,
            set_vexpand: true,
            set_orientation: gtk::Orientation::Vertical,
            set_margin_top: 16,
            set_margin_bottom: 16,
            set_margin_start: 18,
            set_margin_end: 18,
            set_spacing: 12,

            gtk::Box {
                set_hexpand: true,
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 8,
                set_valign: gtk::Align::Center,

                gtk::Label {
                    add_css_class: "title-3",
                    set_halign: gtk::Align::Start,
                    set_valign: gtk::Align::Center,
                    set_label: "Élèves",
                },

                #[name(add_menu_button)]
                gtk::MenuButton {
                    set_icon_name: "list-add-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    set_tooltip_text: Some("Ajouter…"),
                    #[wrap(Some)]
                    set_popover = &gtk::Popover {
                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,
                            set_margin_top: 6,
                            set_margin_bottom: 6,
                            set_margin_start: 6,
                            set_margin_end: 6,

                            #[name(add_student_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                set_hexpand: true,
                                set_tooltip_text: Some("Ajouter un nouvel élève"),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,

                                    gtk::Image {
                                        set_icon_name: Some("avatar-default-symbolic"),
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Nouvel élève…",
                                    },
                                },
                            },

                            #[name(add_subject_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                set_hexpand: true,
                                set_tooltip_text: Some("Ajouter une nouvelle matière"),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,

                                    gtk::Image {
                                        set_icon_name: Some("accessories-dictionary-symbolic"),
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Nouvelle matière…",
                                    },
                                },
                            },
                        },
                    },
                },

                gtk::ToggleButton {
                    set_active: true,
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_icon_name: if model.freeze_headers {
                        "changes-prevent-symbolic"
                    } else {
                        "changes-allow-symbolic"
                    },
                    #[watch]
                    set_tooltip_text: Some(if model.freeze_headers {
                        "Volets figés : cliquer pour déverrouiller les en-têtes"
                    } else {
                        "Volets libres : cliquer pour figer les en-têtes"
                    }),
                    connect_toggled[sender] => move |btn| {
                        sender.input(ColloscopeStudentsInput::ToggleFreezeHeaders(
                            btn.is_active(),
                        ));
                    },
                },

                #[name(options_menu_button)]
                gtk::MenuButton {
                    set_icon_name: "view-more-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    set_tooltip_text: Some("Options des élèves"),
                    #[wrap(Some)]
                    set_popover = &gtk::Popover {
                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,
                            set_margin_top: 6,
                            set_margin_bottom: 6,
                            set_margin_start: 6,
                            set_margin_end: 6,
                            set_width_request: 260,

                            #[name(import_students_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                set_hexpand: true,
                                set_tooltip_text: Some("Ouvrir le panneau Importer"),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,

                                    gtk::Image {
                                        set_icon_name: Some("document-open-symbolic"),
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Importer des élèves",
                                    },
                                },
                            },

                            #[name(configure_subjects_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                set_hexpand: true,
                                set_tooltip_text: Some("Ouvrir le panneau Matières"),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,

                                    gtk::Image {
                                        set_icon_name: Some("accessories-dictionary-symbolic"),
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Configurer les matières",
                                    },
                                },
                            },
                        },
                    },
                },
            },

            #[local_ref]
            students_display_box -> gtk::Box {
                set_hexpand: true,
                set_vexpand: true,
            },
        }
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let students_display =
            students_display::Display::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    students_display::DisplayOutput::UpdateOp(op) => {
                        ColloscopeStudentsInput::UpdateOp(op)
                    }
                    students_display::DisplayOutput::DirectEdit(req) => {
                        ColloscopeStudentsInput::DirectEdit(req)
                    }
                    students_display::DisplayOutput::OpenImportPanel => {
                        ColloscopeStudentsInput::OpenImportPanel
                    }
                });

        let model = ColloscopeStudents {
            freeze_headers: true,
            students_display,
        };

        let students_display_box = model.students_display.widget();
        let widgets = view_output!();

        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.add_menu_button.downgrade();
            widgets.add_student_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeStudentsInput::DirectEdit(
                    DirectEditRequest::AddStudent,
                ));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.add_menu_button.downgrade();
            widgets.add_subject_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeStudentsInput::DirectEdit(
                    DirectEditRequest::AddSubject,
                ));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.import_students_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeStudentsInput::OpenImportPanel);
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.configure_subjects_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeStudentsInput::OpenSubjects);
            });
        }

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        match msg {
            ColloscopeStudentsInput::Update(params) => {
                self.students_display
                    .sender()
                    .send(students_display::DisplayInput::Update(params))
                    .unwrap();
            }
            ColloscopeStudentsInput::ToggleFreezeHeaders(frozen) => {
                if self.freeze_headers == frozen {
                    return;
                }
                self.freeze_headers = frozen;
                self.students_display
                    .sender()
                    .send(students_display::DisplayInput::SetFrozen(frozen))
                    .unwrap();
            }
            ColloscopeStudentsInput::UpdateOp(op) => {
                sender
                    .output(ColloscopeStudentsOutput::UpdateOp(op))
                    .unwrap();
            }
            ColloscopeStudentsInput::DirectEdit(req) => {
                self.students_display
                    .sender()
                    .send(students_display::DisplayInput::DismissPopover)
                    .unwrap();
                sender
                    .output(ColloscopeStudentsOutput::DirectEdit(req))
                    .unwrap();
            }
            ColloscopeStudentsInput::OpenImportPanel => {
                self.students_display
                    .sender()
                    .send(students_display::DisplayInput::DismissPopover)
                    .unwrap();
                sender
                    .output(ColloscopeStudentsOutput::OpenImportPanel)
                    .unwrap();
            }
            ColloscopeStudentsInput::OpenSubjects => {
                self.students_display
                    .sender()
                    .send(students_display::DisplayInput::DismissPopover)
                    .unwrap();
                sender
                    .output(ColloscopeStudentsOutput::OpenSubjects)
                    .unwrap();
            }
        }
    }
}
