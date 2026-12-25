use adw::prelude::{ComboRowExt, PreferencesRowExt};
use gtk::prelude::{AdjustmentExt, BoxExt, ButtonExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::{ComponentParts, ComponentSender, SimpleComponent};
use relm4::{adw, gtk};

use collomatique_state_colloscopes::export_config;

const TEACHER_NAME_FORMAT_LABELS: [&str; 5] =
    ["Nom", "Prénom", "Nom Prénom", "Prénom Nom", "P. Nom"];

const STUDENT_NAME_FORMAT_LABELS: [&str; 3] =
    ["Nom et prénom", "Nom uniquement", "Prénom uniquement"];

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    should_redraw: bool,
    config: export_config::GlobalConfig,
}

#[derive(Debug)]
pub enum DialogInput {
    Show(export_config::GlobalConfig),
    Cancel,
    Accept,

    UpdateTeacherNameFormat(export_config::TeacherNameFormat),
    UpdateStudentNameFormat(export_config::StudentNameFormat),
}

#[derive(Debug)]
pub enum DialogOutput {
    Accepted(export_config::GlobalConfig),
    /// The dialog just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

impl Dialog {
    fn generate_teacher_name_format_model() -> gtk::StringList {
        gtk::StringList::new(&TEACHER_NAME_FORMAT_LABELS)
    }

    fn teacher_name_format_to_selected(format: export_config::TeacherNameFormat) -> u32 {
        match format {
            export_config::TeacherNameFormat::SurnameOnly => 0,
            export_config::TeacherNameFormat::FirstnameOnly => 1,
            export_config::TeacherNameFormat::SurnameFirstname => 2,
            export_config::TeacherNameFormat::FirstnameSurname => 3,
            export_config::TeacherNameFormat::InitialSurname => 4,
        }
    }

    fn selected_to_teacher_name_format(selected: u32) -> export_config::TeacherNameFormat {
        match selected {
            0 => export_config::TeacherNameFormat::SurnameOnly,
            1 => export_config::TeacherNameFormat::FirstnameOnly,
            2 => export_config::TeacherNameFormat::SurnameFirstname,
            3 => export_config::TeacherNameFormat::FirstnameSurname,
            4 => export_config::TeacherNameFormat::InitialSurname,
            _ => panic!("Invalid selection for teacher name format"),
        }
    }

    fn generate_student_name_format_model() -> gtk::StringList {
        gtk::StringList::new(&STUDENT_NAME_FORMAT_LABELS)
    }

    fn student_name_format_to_selected(format: export_config::StudentNameFormat) -> u32 {
        match format {
            export_config::StudentNameFormat::SurnameAndFirstname => 0,
            export_config::StudentNameFormat::SurnameOnly => 1,
            export_config::StudentNameFormat::FirstnameOnly => 2,
        }
    }

    fn selected_to_student_name_format(selected: u32) -> export_config::StudentNameFormat {
        match selected {
            0 => export_config::StudentNameFormat::SurnameAndFirstname,
            1 => export_config::StudentNameFormat::SurnameOnly,
            2 => export_config::StudentNameFormat::FirstnameOnly,
            _ => panic!("Invalid selection for student name format"),
        }
    }
}

#[relm4::component(pub)]
impl SimpleComponent for Dialog {
    type Init = ();

    type Input = DialogInput;
    type Output = DialogOutput;

    view! {
        #[root]
        root_window = adw::Window {
            set_modal: true,
            set_resizable: true,
            #[watch]
            set_visible: !model.hidden,
            set_title: Some("Options générales"),
            set_default_size: (500, 220),
            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        set_title: "Options générales",
                    },
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => DialogInput::Cancel,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Valider",
                        add_css_class: "suggested-action",
                        connect_clicked => DialogInput::Accept,
                    },
                },
                #[name(scrolled_window)]
                #[wrap(Some)]
                set_content = &gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),
                    gtk::Box {
                        set_hexpand: true,
                        set_margin_top: 16,
                        set_margin_bottom: 20,
                        set_margin_start: 16,
                        set_margin_end: 16,
                        set_spacing: 18,
                        set_orientation: gtk::Orientation::Vertical,
                        adw::PreferencesGroup {
                            set_hexpand: true,

                            #[name(teacher_name_format_combo)]
                            adw::ComboRow {
                                set_use_markup: false,
                                set_title: "Format du nom des colleurs",
                                set_model: Some(&Self::generate_teacher_name_format_model()),
                                #[track(Self::teacher_name_format_to_selected(model.config.teacher_name_format) != teacher_name_format_combo.selected())]
                                set_selected: Self::teacher_name_format_to_selected(model.config.teacher_name_format),
                                connect_selected_notify[sender] => move |widget| {
                                    let selected = widget.selected();
                                    sender.input(DialogInput::UpdateTeacherNameFormat(
                                        Self::selected_to_teacher_name_format(selected)
                                    ));
                                },
                            },

                            #[name(student_name_format_combo)]
                            adw::ComboRow {
                                set_use_markup: false,
                                set_title: "Format du nom des élèves",
                                set_model: Some(&Self::generate_student_name_format_model()),
                                #[track(Self::student_name_format_to_selected(model.config.student_name_format) != student_name_format_combo.selected())]
                                set_selected: Self::student_name_format_to_selected(model.config.student_name_format),
                                connect_selected_notify[sender] => move |widget| {
                                    let selected = widget.selected();
                                    sender.input(DialogInput::UpdateStudentNameFormat(
                                        Self::selected_to_student_name_format(selected)
                                    ));
                                },
                            },
                        },
                    },
                },
            }
        }
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let model = Dialog {
            hidden: true,
            move_front: false,
            should_redraw: false,
            config: export_config::GlobalConfig::default(),
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.should_redraw = false;
        self.move_front = false;
        match msg {
            DialogInput::Show(config) => {
                self.config = config;
                self.hidden = false;
                self.move_front = true;
                self.should_redraw = true;
            }
            DialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
            DialogInput::Accept => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    sender
                        .output(DialogOutput::Accepted(self.config.clone()))
                        .unwrap();
                }
            }
            DialogInput::UpdateTeacherNameFormat(format) => {
                if self.config.teacher_name_format == format {
                    return;
                }
                self.config.teacher_name_format = format;
            }
            DialogInput::UpdateStudentNameFormat(format) => {
                if self.config.student_name_format == format {
                    return;
                }
                self.config.student_name_format = format;
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
        if self.should_redraw {
            let adj = widgets.scrolled_window.vadjustment();
            adj.set_value(0.);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teacher_name_format_selection_roundtrip() {
        let variants = [
            export_config::TeacherNameFormat::SurnameOnly,
            export_config::TeacherNameFormat::FirstnameOnly,
            export_config::TeacherNameFormat::SurnameFirstname,
            export_config::TeacherNameFormat::FirstnameSurname,
            export_config::TeacherNameFormat::InitialSurname,
        ];
        assert_eq!(variants.len(), TEACHER_NAME_FORMAT_LABELS.len());
        for (expected_idx, variant) in variants.into_iter().enumerate() {
            let selected = Dialog::teacher_name_format_to_selected(variant);
            assert_eq!(selected, expected_idx as u32);
            assert_eq!(Dialog::selected_to_teacher_name_format(selected), variant);
        }
    }

    #[test]
    fn student_name_format_selection_roundtrip() {
        let variants = [
            export_config::StudentNameFormat::SurnameAndFirstname,
            export_config::StudentNameFormat::SurnameOnly,
            export_config::StudentNameFormat::FirstnameOnly,
        ];
        assert_eq!(variants.len(), STUDENT_NAME_FORMAT_LABELS.len());
        for (expected_idx, variant) in variants.into_iter().enumerate() {
            let selected = Dialog::student_name_format_to_selected(variant);
            assert_eq!(selected, expected_idx as u32);
            assert_eq!(Dialog::selected_to_student_name_format(selected), variant);
        }
    }
}
