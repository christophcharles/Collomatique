use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, ObjectExt, OrientableExt, WidgetExt};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

pub(crate) mod limits_dialog;

use collomatique_ops::SettingsUpdateOp;

#[derive(Debug)]
pub enum SettingsInput {
    Update(
        collomatique_state_colloscopes::students::Students,
        collomatique_state_colloscopes::settings::Settings,
    ),

    EditStudentLimits(collomatique_state_colloscopes::StudentId),
    DeleteStudentLimits(collomatique_state_colloscopes::StudentId),
    LimitsAccepted(collomatique_state_colloscopes::settings::Limits),
    OpenBalancing,
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum SettingsOutput {
    UpdateOp(SettingsUpdateOp),
    OpenBalancing,
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

pub struct Settings {
    students: collomatique_state_colloscopes::students::Students,
    settings: collomatique_state_colloscopes::settings::Settings,

    student_entries: FactoryVecDeque<StudentEntry>,
    edit_reason: Option<collomatique_state_colloscopes::StudentId>,
    dialog: Controller<limits_dialog::Dialog>,
}

#[relm4::component(pub)]
impl Component for Settings {
    type Input = SettingsInput;
    type Output = SettingsOutput;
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
                    set_spacing: 30,

                    // Section 1: Global settings (read-only summary + link to Balancing)
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 16,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,

                            gtk::Box {
                                set_hexpand: true,
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 8,
                                set_valign: gtk::Align::Center,

                                gtk::Label {
                                    add_css_class: "title-3",
                                    set_halign: gtk::Align::Start,
                                    set_valign: gtk::Align::Center,
                                    set_label: "Paramètres globaux",
                                },

                                #[name(options_menu_button)]
                                gtk::MenuButton {
                                    set_icon_name: "view-more-symbolic",
                                    add_css_class: "flat",
                                    add_css_class: "circular",
                                    set_valign: gtk::Align::Center,
                                    set_tooltip_text: Some("Options des paramètres globaux"),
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

                                            #[name(open_balancing_btn)]
                                            gtk::Button {
                                                add_css_class: "flat",
                                                set_hexpand: true,
                                                set_tooltip_text: Some(
                                                    "Ouvrir le panneau Équilibrage des colles",
                                                ),

                                                gtk::Box {
                                                    set_orientation: gtk::Orientation::Horizontal,
                                                    set_spacing: 8,

                                                    gtk::Image {
                                                        set_icon_name: Some("media-playlist-shuffle-symbolic"),
                                                    },

                                                    gtk::Label {
                                                        set_use_markup: false,
                                                        set_halign: gtk::Align::Start,
                                                        set_xalign: 0.0,
                                                        set_label: "Modifier dans Équilibrage des colles",
                                                    },
                                                },
                                            },
                                        },
                                    },
                                },
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_wrap: true,
                                set_label: "Limites appliquées par défaut à tous les élèves qui n'ont pas de paramètres individuels.",
                            },
                        },

                        gtk::ListBox {
                            set_hexpand: true,
                            add_css_class: "boxed-list",
                            set_selection_mode: gtk::SelectionMode::None,

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_subtitle_lines: 0,
                                set_title: "Limites par défaut",
                                #[watch]
                                set_subtitle: &limits_to_string(&model.settings.global),
                            },
                        },
                    },

                    // Section 2: Per-student settings
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 16,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,

                            gtk::Label {
                                add_css_class: "title-3",
                                set_halign: gtk::Align::Start,
                                set_label: "Paramètres par élève",
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_wrap: true,
                                #[watch]
                                set_label: &model.students_section_subtitle(),
                            },
                        },

                        #[local_ref]
                        students_widget -> gtk::ListBox {
                            set_hexpand: true,
                            add_css_class: "boxed-list",
                            set_selection_mode: gtk::SelectionMode::None,
                            #[watch]
                            set_visible: !model.students.student_map.is_empty(),
                        },

                        // Empty state card
                        gtk::Box {
                            add_css_class: "card",
                            set_orientation: gtk::Orientation::Vertical,
                            set_halign: gtk::Align::Fill,
                            #[watch]
                            set_visible: model.students.student_map.is_empty(),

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
                                    set_label: "Aucun élève enregistré",
                                },

                                gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Center,
                                    set_justify: gtk::Justification::Center,
                                    set_wrap: true,
                                    set_label: "Ajoutez des élèves depuis le panneau Élèves pour définir des limites individuelles.",
                                },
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
        let student_entries = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.input_sender(), |msg| match msg {
                StudentEntryOutput::EditClicked(id) => SettingsInput::EditStudentLimits(id),
                StudentEntryOutput::DeleteClicked(id) => SettingsInput::DeleteStudentLimits(id),
            });

        let dialog = limits_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                limits_dialog::DialogOutput::Accepted(limits) => {
                    SettingsInput::LimitsAccepted(limits)
                }
                limits_dialog::DialogOutput::PresentParent => SettingsInput::PresentParent,
            });

        let model = Settings {
            students: collomatique_state_colloscopes::students::Students::default(),
            settings: collomatique_state_colloscopes::settings::Settings::default(),
            student_entries,
            edit_reason: None,
            dialog,
        };
        let students_widget = model.student_entries.widget();
        let widgets = view_output!();

        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.open_balancing_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(SettingsInput::OpenBalancing);
            });
        }

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            SettingsInput::Update(students, settings) => {
                self.students = students;
                self.settings = settings;
                self.update_student_entries();
            }
            SettingsInput::EditStudentLimits(student_id) => {
                self.edit_reason = Some(student_id);
                let student = self
                    .students
                    .student_map
                    .get(&student_id)
                    .expect("Student ID should be valid");
                self.dialog
                    .sender()
                    .send(limits_dialog::DialogInput::Show(
                        self.settings
                            .students
                            .get(&student_id)
                            .cloned()
                            .unwrap_or(self.settings.global.clone()),
                        Some(format!(
                            "{} {}",
                            student.desc.firstname, student.desc.surname
                        )),
                    ))
                    .unwrap();
            }
            SettingsInput::DeleteStudentLimits(student_id) => {
                sender
                    .output(SettingsOutput::UpdateOp(
                        SettingsUpdateOp::RemoveStudentLimits(student_id),
                    ))
                    .unwrap();
            }
            SettingsInput::LimitsAccepted(limits) => {
                if let Some(student_id) = self.edit_reason.take() {
                    sender
                        .output(SettingsOutput::UpdateOp(
                            SettingsUpdateOp::UpdateStudentLimits(student_id, limits),
                        ))
                        .unwrap();
                }
            }
            SettingsInput::OpenBalancing => {
                sender.output(SettingsOutput::OpenBalancing).unwrap();
            }
            SettingsInput::PresentParent => {
                sender.output(SettingsOutput::PresentParent).unwrap();
            }
        }
    }
}

impl Settings {
    fn students_section_subtitle(&self) -> String {
        let total = self.students.student_map.len();
        if total == 0 {
            return String::from(
                "Définissez des limites individuelles pour déroger aux paramètres globaux pour certains élèves.",
            );
        }
        let custom_count = self
            .students
            .student_map
            .iter()
            .filter(|(id, _)| self.settings.students.get(id).is_some())
            .count();
        if custom_count == 0 {
            let word = if total <= 1 { "élève" } else { "élèves" };
            format!("Aucun paramètre individuel ({total} {word} avec les paramètres globaux).")
        } else {
            let word = if custom_count <= 1 {
                "élève avec des paramètres personnalisés"
            } else {
                "élèves avec des paramètres personnalisés"
            };
            format!("{custom_count} {word} sur {total}.")
        }
    }

    fn update_student_entries(&mut self) {
        let mut students: Vec<_> = self
            .students
            .student_map
            .iter()
            .map(|(id, student)| {
                (
                    id,
                    student.desc.firstname.clone(),
                    student.desc.surname.clone(),
                )
            })
            .collect();

        students.sort_by_key(|(id, firstname, surname)| (surname.clone(), firstname.clone(), *id));

        crate::tools::factories::update_vec_deque(
            &mut self.student_entries,
            students
                .into_iter()
                .map(|(student_id, firstname, surname)| StudentEntryData {
                    student_id,
                    student_name: format!("{} {}", firstname, surname),
                    limits: self.settings.students.get(&student_id).cloned(),
                }),
            StudentEntryInput::UpdateData,
        );
    }
}

fn soft_less_than(soft: bool) -> String {
    if soft {
        String::from("⪅")
    } else {
        String::from("⩽")
    }
}

pub(crate) fn limits_to_string(
    limits: &collomatique_state_colloscopes::settings::Limits,
) -> String {
    let mut parts = vec![];

    if limits.interrogations_per_week_max.is_some() || limits.interrogations_per_week_min.is_some()
    {
        let mut text = String::new();

        if let Some(min_per_week) = &limits.interrogations_per_week_min {
            text += &format!(
                "{} {} ",
                min_per_week.value,
                soft_less_than(min_per_week.soft),
            );
        }

        text += "colles par semaine";

        if let Some(max_per_week) = &limits.interrogations_per_week_max {
            text += &format!(
                " {} {}",
                soft_less_than(max_per_week.soft),
                max_per_week.value,
            );
        }

        parts.push(text);
    }

    if let Some(max_per_day) = &limits.max_interrogations_per_day {
        parts.push(format!(
            "colles par jour {} {}",
            soft_less_than(max_per_day.soft),
            max_per_day.value,
        ));
    }

    if parts.is_empty() {
        String::from("Aucune contrainte")
    } else {
        parts.join(" · ")
    }
}

#[derive(Debug)]
pub struct StudentEntryData {
    student_id: collomatique_state_colloscopes::StudentId,
    student_name: String,
    limits: Option<collomatique_state_colloscopes::settings::Limits>,
}

pub struct StudentEntry {
    data: StudentEntryData,
}

#[derive(Debug)]
pub enum StudentEntryInput {
    UpdateData(StudentEntryData),

    EditClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum StudentEntryOutput {
    EditClicked(collomatique_state_colloscopes::StudentId),
    DeleteClicked(collomatique_state_colloscopes::StudentId),
}

impl StudentEntry {
    fn generate_edit_tooltip_text(&self) -> String {
        format!("Modifier les paramètres de {}", self.data.student_name)
    }

    fn generate_delete_tooltip_text(&self) -> String {
        if self.data.limits.is_some() {
            format!(
                "Réinitialiser les paramètres de {} aux paramètres globaux",
                self.data.student_name,
            )
        } else {
            String::from("Cet élève utilise déjà les paramètres globaux")
        }
    }

    fn generate_limits_text(&self) -> String {
        match &self.data.limits {
            Some(limits) => limits_to_string(limits),
            None => "Paramètres globaux appliqués".into(),
        }
    }

    fn generate_row_tooltip(&self) -> String {
        format!(
            "{}\n{}",
            self.data.student_name,
            self.generate_limits_text()
        )
    }
}

#[relm4::factory(pub)]
impl FactoryComponent for StudentEntry {
    type Init = StudentEntryData;
    type Input = StudentEntryInput;
    type Output = StudentEntryOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::ListBox;

    view! {
        #[root]
        adw::ActionRow {
            set_use_markup: false,
            set_activatable: false,
            set_title_lines: 1,
            #[watch]
            set_title: &self.data.student_name,
            #[watch]
            set_subtitle: &self.generate_limits_text(),
            #[watch]
            set_tooltip_text: Some(&self.generate_row_tooltip()),

            add_suffix = &gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 4,
                set_valign: gtk::Align::Center,

                gtk::Label {
                    add_css_class: "accent",
                    add_css_class: "caption-heading",
                    set_use_markup: false,
                    set_valign: gtk::Align::Center,
                    set_margin_end: 6,
                    set_label: "Personnalisé",
                    #[watch]
                    set_visible: self.data.limits.is_some(),
                },

                gtk::Button {
                    set_icon_name: "document-edit-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    connect_clicked => StudentEntryInput::EditClicked,
                    #[watch]
                    set_tooltip_text: Some(&self.generate_edit_tooltip_text()),
                },

                gtk::Button {
                    set_icon_name: "edit-delete-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    connect_clicked => StudentEntryInput::DeleteClicked,
                    #[watch]
                    set_sensitive: self.data.limits.is_some(),
                    #[watch]
                    set_tooltip_text: Some(&self.generate_delete_tooltip_text()),
                },
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self { data }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let widgets = view_output!();

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            StudentEntryInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            StudentEntryInput::EditClicked => {
                sender
                    .output(StudentEntryOutput::EditClicked(self.data.student_id))
                    .unwrap();
            }
            StudentEntryInput::DeleteClicked => {
                sender
                    .output(StudentEntryOutput::DeleteClicked(self.data.student_id))
                    .unwrap();
            }
        }
    }
}
