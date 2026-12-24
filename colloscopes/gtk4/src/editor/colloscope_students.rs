use gtk::prelude::{BoxExt, ButtonExt, ObjectExt, OrientableExt, ToggleButtonExt, WidgetExt};
use relm4::gtk;
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, SimpleComponent,
};

use collomatique_state_colloscopes::colloscope_params::Parameters;

use crate::editor::entity_dialogs::DirectEditRequest;

mod cell_popover;
mod contact_popover;
mod info_canvas;
mod info_display;
mod info_layout;
mod info_model;
mod period_popover;
mod presence_popover;
pub(crate) mod student_popover;
mod students_canvas;
mod students_display;
pub(crate) mod students_header_popover;
mod students_layout;
pub(crate) mod students_model;
mod subject_popover;

pub(crate) use student_popover::{
    build_student_period_presence_op, build_student_popover_sync_data,
};
pub(crate) use students_model::{format_student_row_tooltip, students_header_summary};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Enrollments,
    Info,
}

#[derive(Debug)]
pub enum ColloscopeStudentsInput {
    Update(Parameters),
    ToggleFreezeHeaders(bool),
    SelectTab(ActiveTab),
    UpdateOp(collomatique_ops::UpdateOp),
    DirectEdit(DirectEditRequest),
    OpenImportPanel,
    OpenSubjects,
    OpenGeneralPlanning,
    PresentParent,
}

#[derive(Debug)]
pub enum ColloscopeStudentsOutput {
    UpdateOp(collomatique_ops::UpdateOp),
    DirectEdit(DirectEditRequest),
    OpenImportPanel,
    OpenSubjects,
    OpenGeneralPlanning,
    PresentParent,
}

pub struct ColloscopeStudents {
    freeze_headers: bool,
    active_tab: ActiveTab,
    students_display: Controller<students_display::Display>,
    info_display: Controller<info_display::Display>,
}

impl ColloscopeStudents {
    fn dismiss_all_popovers(&self) {
        self.students_display
            .sender()
            .send(students_display::DisplayInput::DismissPopover)
            .unwrap();
        self.info_display
            .sender()
            .send(info_display::DisplayInput::DismissPopover)
            .unwrap();
    }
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

            gtk::Box {
                set_hexpand: true,
                set_vexpand: true,
                set_orientation: gtk::Orientation::Vertical,
                set_margin_top: 16,
                set_margin_bottom: 12,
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

                                #[name(add_period_btn)]
                                gtk::Button {
                                    add_css_class: "flat",
                                    set_hexpand: true,
                                    set_tooltip_text: Some(
                                        "Ajouter une nouvelle période à la fin du planning",
                                    ),

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 8,

                                        gtk::Image {
                                            set_icon_name: Some("x-office-calendar-symbolic"),
                                        },

                                        gtk::Label {
                                            set_use_markup: false,
                                            set_halign: gtk::Align::Start,
                                            set_xalign: 0.0,
                                            set_label: "Nouvelle période…",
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

                                #[name(configure_periods_btn)]
                                gtk::Button {
                                    add_css_class: "flat",
                                    set_hexpand: true,
                                    set_tooltip_text: Some("Ouvrir le panneau Planning général"),

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 8,

                                        gtk::Image {
                                            set_icon_name: Some("x-office-calendar-symbolic"),
                                        },

                                        gtk::Label {
                                            set_use_markup: false,
                                            set_halign: gtk::Align::Start,
                                            set_xalign: 0.0,
                                            set_label: "Configurer les périodes",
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
                    #[watch]
                    set_visible: model.active_tab == ActiveTab::Enrollments,
                },

                #[local_ref]
                info_display_box -> gtk::Box {
                    set_hexpand: true,
                    set_vexpand: true,
                    #[watch]
                    set_visible: model.active_tab == ActiveTab::Info,
                },
            },

            gtk::Separator {
                set_orientation: gtk::Orientation::Horizontal,
            },

            gtk::Box {
                add_css_class: "toolbar",
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 6,

                #[name(enrollments_tab_btn)]
                gtk::ToggleButton {
                    add_css_class: "flat",
                    set_label: "Inscriptions",
                    set_tooltip_text: Some("Inscriptions des élèves dans les matières"),
                    #[track(enrollments_tab_btn.is_active() != (model.active_tab == ActiveTab::Enrollments))]
                    #[block_signal(enrollments_toggled)]
                    set_active: model.active_tab == ActiveTab::Enrollments,
                    connect_toggled[sender] => move |btn| {
                        if btn.is_active() {
                            sender.input(ColloscopeStudentsInput::SelectTab(
                                ActiveTab::Enrollments,
                            ));
                        } else {
                            // Keep the current tab active instead of untoggling to nothing.
                            btn.set_active(true);
                        }
                    } @ enrollments_toggled,
                },

                #[name(info_tab_btn)]
                gtk::ToggleButton {
                    add_css_class: "flat",
                    set_label: "Infos et présences",
                    set_tooltip_text: Some("Coordonnées des élèves et présences par période"),
                    #[track(info_tab_btn.is_active() != (model.active_tab == ActiveTab::Info))]
                    #[block_signal(info_toggled)]
                    set_active: model.active_tab == ActiveTab::Info,
                    connect_toggled[sender] => move |btn| {
                        if btn.is_active() {
                            sender.input(ColloscopeStudentsInput::SelectTab(ActiveTab::Info));
                        } else {
                            // Keep the current tab active instead of untoggling to nothing.
                            btn.set_active(true);
                        }
                    } @ info_toggled,
                },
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

        let info_display =
            info_display::Display::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    info_display::DisplayOutput::UpdateOp(op) => {
                        ColloscopeStudentsInput::UpdateOp(op)
                    }
                    info_display::DisplayOutput::DirectEdit(req) => {
                        ColloscopeStudentsInput::DirectEdit(req)
                    }
                    info_display::DisplayOutput::OpenImportPanel => {
                        ColloscopeStudentsInput::OpenImportPanel
                    }
                    info_display::DisplayOutput::OpenGeneralPlanning => {
                        ColloscopeStudentsInput::OpenGeneralPlanning
                    }
                    info_display::DisplayOutput::PresentParent => {
                        ColloscopeStudentsInput::PresentParent
                    }
                });

        let model = ColloscopeStudents {
            freeze_headers: true,
            active_tab: ActiveTab::Enrollments,
            students_display,
            info_display,
        };

        let students_display_box = model.students_display.widget();
        let info_display_box = model.info_display.widget();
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
            let menu_weak = widgets.add_menu_button.downgrade();
            widgets.add_period_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeStudentsInput::DirectEdit(
                    DirectEditRequest::AddPeriod,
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
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.configure_periods_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeStudentsInput::OpenGeneralPlanning);
            });
        }

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        match msg {
            ColloscopeStudentsInput::Update(params) => {
                self.students_display
                    .sender()
                    .send(students_display::DisplayInput::Update(params.clone()))
                    .unwrap();
                self.info_display
                    .sender()
                    .send(info_display::DisplayInput::Update(params))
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
                self.info_display
                    .sender()
                    .send(info_display::DisplayInput::SetFrozen(frozen))
                    .unwrap();
            }
            ColloscopeStudentsInput::SelectTab(new_tab) => {
                if self.active_tab == new_tab {
                    return;
                }
                self.dismiss_all_popovers();
                self.active_tab = new_tab;
            }
            ColloscopeStudentsInput::UpdateOp(op) => {
                sender
                    .output(ColloscopeStudentsOutput::UpdateOp(op))
                    .unwrap();
            }
            ColloscopeStudentsInput::DirectEdit(req) => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeStudentsOutput::DirectEdit(req))
                    .unwrap();
            }
            ColloscopeStudentsInput::OpenImportPanel => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeStudentsOutput::OpenImportPanel)
                    .unwrap();
            }
            ColloscopeStudentsInput::OpenSubjects => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeStudentsOutput::OpenSubjects)
                    .unwrap();
            }
            ColloscopeStudentsInput::OpenGeneralPlanning => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeStudentsOutput::OpenGeneralPlanning)
                    .unwrap();
            }
            ColloscopeStudentsInput::PresentParent => {
                sender
                    .output(ColloscopeStudentsOutput::PresentParent)
                    .unwrap();
            }
        }
    }
}
