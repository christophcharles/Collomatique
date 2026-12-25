use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, ObjectExt, OrientableExt, WidgetExt};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

mod options_dialog;

use collomatique_ops::{BalancingUpdateOp, SettingsUpdateOp};
use collomatique_state_colloscopes::balancing::BalancingOptions;
use collomatique_state_colloscopes::ids::SubjectId;

#[derive(Debug)]
pub enum BalancingInput {
    Update(
        collomatique_state_colloscopes::subjects::Subjects,
        collomatique_state_colloscopes::balancing::Balancing,
        collomatique_state_colloscopes::settings::Settings,
    ),

    EditGlobalLimits,
    GlobalLimitsAccepted(collomatique_state_colloscopes::settings::Limits),
    OpenStudentSettings,

    EditGlobalOptions,
    EditSubjectOptions(SubjectId),
    DeleteSubjectOptions(SubjectId),
    OptionsAccepted(BalancingOptions),
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum BalancingOutput {
    UpdateOp(BalancingUpdateOp),
    UpdateSettingsOp(SettingsUpdateOp),
    OpenStudentSettings,
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

pub struct Balancing {
    subjects: collomatique_state_colloscopes::subjects::Subjects,
    balancing: collomatique_state_colloscopes::balancing::Balancing,
    settings: collomatique_state_colloscopes::settings::Settings,

    subject_entries: FactoryVecDeque<SubjectEntry>,
    edit_reason: Option<SubjectId>,
    dialog: Controller<options_dialog::Dialog>,
    limits_dialog: Controller<super::settings::limits_dialog::Dialog>,
}

#[relm4::component(pub)]
impl Component for Balancing {
    type Input = BalancingInput;
    type Output = BalancingOutput;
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
                    set_spacing: 32,

                    // Section 1: Global student limits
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
                                    set_label: "Limites par élève",
                                },

                                #[name(limits_menu_button)]
                                gtk::MenuButton {
                                    set_icon_name: "view-more-symbolic",
                                    add_css_class: "flat",
                                    add_css_class: "circular",
                                    set_valign: gtk::Align::Center,
                                    set_tooltip_text: Some("Options des limites par élève"),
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

                                            #[name(open_student_settings_btn)]
                                            gtk::Button {
                                                add_css_class: "flat",
                                                set_hexpand: true,
                                                set_tooltip_text: Some(
                                                    "Ouvrir le panneau Équilibrage par élève",
                                                ),

                                                gtk::Box {
                                                    set_orientation: gtk::Orientation::Horizontal,
                                                    set_spacing: 8,

                                                    gtk::Image {
                                                        set_icon_name: Some("preferences-system-symbolic"),
                                                    },

                                                    gtk::Label {
                                                        set_use_markup: false,
                                                        set_halign: gtk::Align::Start,
                                                        set_xalign: 0.0,
                                                        set_label: "Définir des limites individuelles",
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
                                #[watch]
                                set_label: &model.limits_section_subtitle(),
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
                                set_subtitle: &super::settings::limits_to_string(&model.settings.global),

                                add_suffix = &gtk::Button {
                                    set_icon_name: "document-edit-symbolic",
                                    add_css_class: "flat",
                                    add_css_class: "circular",
                                    set_valign: gtk::Align::Center,
                                    set_tooltip_text: Some("Modifier les limites par défaut"),
                                    connect_clicked => BalancingInput::EditGlobalLimits,
                                },
                            },
                        },
                    },

                    // Section 2: Subject balancing (global + per-subject)
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 20,

                        gtk::Label {
                            add_css_class: "title-3",
                            set_halign: gtk::Align::Start,
                            set_label: "Équilibrage des matières",
                        },

                        // Subsection 2a: Global balancing options
                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 12,

                            gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 2,

                                gtk::Label {
                                    add_css_class: "title-4",
                                    set_halign: gtk::Align::Start,
                                    set_label: "Paramètres globaux",
                                },

                                gtk::Label {
                                    add_css_class: "dimmed",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_wrap: true,
                                    set_label: "Options d'équilibrage appliquées par défaut à toutes les matières qui n'ont pas de paramètres spécifiques.",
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
                                    set_title: "Options par défaut",
                                    #[watch]
                                    set_subtitle: &options_to_string(&model.balancing.global),

                                    add_suffix = &gtk::Button {
                                        set_icon_name: "document-edit-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        set_tooltip_text: Some("Modifier les paramètres globaux d'équilibrage"),
                                        connect_clicked => BalancingInput::EditGlobalOptions,
                                    },
                                },
                            },
                        },

                        // Subsection 2b: Per-subject balancing options
                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 12,

                            gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 2,

                                gtk::Label {
                                    add_css_class: "title-4",
                                    set_halign: gtk::Align::Start,
                                    set_label: "Paramètres par matière",
                                },

                                gtk::Label {
                                    add_css_class: "dimmed",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_wrap: true,
                                    #[watch]
                                    set_label: &model.subjects_section_subtitle(),
                                },
                            },

                            #[local_ref]
                            subjects_widget -> gtk::ListBox {
                                set_hexpand: true,
                                add_css_class: "boxed-list",
                                set_selection_mode: gtk::SelectionMode::None,
                                #[watch]
                                set_visible: model.has_subjects_with_interrogations(),
                            },

                            // Empty state card
                            gtk::Box {
                                add_css_class: "card",
                                set_orientation: gtk::Orientation::Vertical,
                                set_halign: gtk::Align::Fill,
                                #[watch]
                                set_visible: !model.has_subjects_with_interrogations(),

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
                                        set_label: "Aucune matière avec des colles",
                                    },

                                    gtk::Label {
                                        add_css_class: "dimmed",
                                        set_halign: gtk::Align::Center,
                                        set_justify: gtk::Justification::Center,
                                        set_wrap: true,
                                        set_label: "Configurez des colles dans le panneau Colloscope pour définir des paramètres d'équilibrage spécifiques.",
                                    },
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
        let subject_entries = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.input_sender(), |msg| match msg {
                SubjectEntryOutput::EditClicked(id) => BalancingInput::EditSubjectOptions(id),
                SubjectEntryOutput::DeleteClicked(id) => BalancingInput::DeleteSubjectOptions(id),
            });

        let dialog = options_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                options_dialog::DialogOutput::Accepted(options) => {
                    BalancingInput::OptionsAccepted(options)
                }
                options_dialog::DialogOutput::PresentParent => BalancingInput::PresentParent,
            });

        let limits_dialog = super::settings::limits_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                super::settings::limits_dialog::DialogOutput::Accepted(limits) => {
                    BalancingInput::GlobalLimitsAccepted(limits)
                }
                super::settings::limits_dialog::DialogOutput::PresentParent => {
                    BalancingInput::PresentParent
                }
            });

        let model = Balancing {
            subjects: collomatique_state_colloscopes::subjects::Subjects::default(),
            balancing: collomatique_state_colloscopes::balancing::Balancing::default(),
            settings: collomatique_state_colloscopes::settings::Settings::default(),
            subject_entries,
            edit_reason: None,
            dialog,
            limits_dialog,
        };
        let subjects_widget = model.subject_entries.widget();
        let widgets = view_output!();

        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.limits_menu_button.downgrade();
            widgets.open_student_settings_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(BalancingInput::OpenStudentSettings);
            });
        }

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            BalancingInput::Update(subjects, balancing, settings) => {
                self.subjects = subjects;
                self.balancing = balancing;
                self.settings = settings;
                self.update_subject_entries();
            }
            BalancingInput::EditGlobalLimits => {
                self.limits_dialog
                    .sender()
                    .send(super::settings::limits_dialog::DialogInput::Show(
                        self.settings.global.clone(),
                        None,
                    ))
                    .unwrap();
            }
            BalancingInput::GlobalLimitsAccepted(limits) => {
                sender
                    .output(BalancingOutput::UpdateSettingsOp(
                        SettingsUpdateOp::UpdateGlobalLimits(limits),
                    ))
                    .unwrap();
            }
            BalancingInput::OpenStudentSettings => {
                sender.output(BalancingOutput::OpenStudentSettings).unwrap();
            }
            BalancingInput::EditGlobalOptions => {
                self.edit_reason = None;
                self.dialog
                    .sender()
                    .send(options_dialog::DialogInput::Show(
                        self.balancing.global.clone(),
                        None,
                    ))
                    .unwrap();
            }
            BalancingInput::EditSubjectOptions(subject_id) => {
                self.edit_reason = Some(subject_id);
                let subject = self
                    .subjects
                    .ordered_subject_list
                    .iter()
                    .find(|(id, _)| *id == subject_id)
                    .expect("Subject ID should be valid");
                self.dialog
                    .sender()
                    .send(options_dialog::DialogInput::Show(
                        self.balancing
                            .subjects
                            .get(&subject_id)
                            .cloned()
                            .unwrap_or(self.balancing.global.clone()),
                        Some(subject.1.parameters.name.clone()),
                    ))
                    .unwrap();
            }
            BalancingInput::DeleteSubjectOptions(subject_id) => {
                sender
                    .output(BalancingOutput::UpdateOp(
                        BalancingUpdateOp::RemoveSubjectOptions(subject_id),
                    ))
                    .unwrap();
            }
            BalancingInput::OptionsAccepted(options) => match self.edit_reason.take() {
                Some(subject_id) => {
                    sender
                        .output(BalancingOutput::UpdateOp(
                            BalancingUpdateOp::UpdateSubjectOptions(subject_id, options),
                        ))
                        .unwrap();
                }
                None => {
                    sender
                        .output(BalancingOutput::UpdateOp(
                            BalancingUpdateOp::UpdateGlobalOptions(options),
                        ))
                        .unwrap();
                }
            },
            BalancingInput::PresentParent => {
                sender.output(BalancingOutput::PresentParent).unwrap();
            }
        }
    }
}

impl Balancing {
    fn limits_section_subtitle(&self) -> String {
        let custom_count = self.settings.students.len();
        if custom_count == 0 {
            String::from("Limites de colles appliquées par défaut à tous les élèves.")
        } else {
            let word = if custom_count == 1 {
                "élève avec des limites individuelles"
            } else {
                "élèves avec des limites individuelles"
            };
            format!("Limites de colles appliquées par défaut ({custom_count} {word}).")
        }
    }

    fn has_subjects_with_interrogations(&self) -> bool {
        self.subjects
            .ordered_subject_list
            .iter()
            .any(|(_, subject)| subject.parameters.interrogation_parameters.is_some())
    }

    fn subjects_section_subtitle(&self) -> String {
        let total = self
            .subjects
            .ordered_subject_list
            .iter()
            .filter(|(_, subject)| subject.parameters.interrogation_parameters.is_some())
            .count();
        if total == 0 {
            return String::from(
                "Définissez des options d'équilibrage spécifiques pour déroger aux paramètres globaux pour certaines matières.",
            );
        }
        let custom_count = self
            .subjects
            .ordered_subject_list
            .iter()
            .filter(|(id, subject)| {
                subject.parameters.interrogation_parameters.is_some()
                    && self.balancing.subjects.get(id).is_some()
            })
            .count();
        if custom_count == 0 {
            let word = if total <= 1 { "matière" } else { "matières" };
            format!("Aucun paramètre spécifique ({total} {word} avec les paramètres globaux).")
        } else {
            let word = if custom_count <= 1 {
                "matière avec des paramètres personnalisés"
            } else {
                "matières avec des paramètres personnalisés"
            };
            format!("{custom_count} {word} sur {total}.")
        }
    }

    fn update_subject_entries(&mut self) {
        let mut subjects: Vec<_> = self
            .subjects
            .ordered_subject_list
            .iter()
            .filter(|(_, subject)| subject.parameters.interrogation_parameters.is_some())
            .map(|(id, subject)| (id, subject.parameters.name.clone()))
            .collect();

        subjects.sort_by_key(|(id, name)| (name.clone(), *id));

        crate::tools::factories::update_vec_deque(
            &mut self.subject_entries,
            subjects
                .into_iter()
                .map(|(subject_id, subject_name)| SubjectEntryData {
                    subject_id,
                    subject_name,
                    options: self.balancing.subjects.get(&subject_id).cloned(),
                }),
            SubjectEntryInput::UpdateData,
        );
    }
}

// The parenthetical qualifies the constraint itself, so it stays feminine
// whatever the goal it is appended to.
fn soft_constraint_symbol(soft: bool) -> &'static str {
    if soft { "(souple)" } else { "(stricte)" }
}

fn options_to_string(options: &BalancingOptions) -> String {
    // Only the goals that are actually pursued get an entry, soft ones
    // included. A goal that is off is not a constraint, so it says nothing.
    let mut parts = vec![];

    if let Some(param) = &options.teacher_rotation {
        parts.push(format!(
            "rotation des colleurs {}",
            soft_constraint_symbol(param.soft)
        ));
    }
    if let Some(param) = &options.slot_rotation {
        parts.push(format!(
            "rotation des créneaux {}",
            soft_constraint_symbol(param.soft)
        ));
    }
    if let Some(param) = &options.avoid_twice_in_a_row {
        parts.push(format!(
            "éviter 2× de suite le même colleur {}",
            soft_constraint_symbol(param.soft)
        ));
    }

    // The year and period rotations are plain strictness booleans with no soft
    // mode, so they carry no symbol.
    if options.year_teacher_rotation {
        parts.push(String::from("rotation annuelle des colleurs"));
    }
    if options.period_teacher_rotation {
        parts.push(String::from("rotation des colleurs par période"));
    }

    if parts.is_empty() {
        String::from("Aucune contrainte")
    } else {
        parts.join(" · ")
    }
}

#[derive(Debug)]
pub struct SubjectEntryData {
    subject_id: SubjectId,
    subject_name: String,
    options: Option<BalancingOptions>,
}

pub struct SubjectEntry {
    data: SubjectEntryData,
}

#[derive(Debug)]
pub enum SubjectEntryInput {
    UpdateData(SubjectEntryData),

    EditClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum SubjectEntryOutput {
    EditClicked(SubjectId),
    DeleteClicked(SubjectId),
}

impl SubjectEntry {
    fn generate_edit_tooltip_text(&self) -> String {
        format!(
            "Modifier les paramètres d'équilibrage de {}",
            self.data.subject_name,
        )
    }

    fn generate_delete_tooltip_text(&self) -> String {
        if self.data.options.is_some() {
            format!(
                "Réinitialiser les paramètres de {} aux paramètres globaux",
                self.data.subject_name,
            )
        } else {
            String::from("Cette matière utilise déjà les paramètres globaux")
        }
    }

    fn generate_options_text(&self) -> String {
        match &self.data.options {
            Some(options) => options_to_string(options),
            None => "Paramètres globaux appliqués".into(),
        }
    }

    fn generate_row_tooltip(&self) -> String {
        format!(
            "{}\n{}",
            self.data.subject_name,
            self.generate_options_text()
        )
    }
}

#[relm4::factory(pub)]
impl FactoryComponent for SubjectEntry {
    type Init = SubjectEntryData;
    type Input = SubjectEntryInput;
    type Output = SubjectEntryOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::ListBox;

    view! {
        #[root]
        adw::ActionRow {
            set_use_markup: false,
            set_activatable: false,
            set_title_lines: 1,
            set_subtitle_lines: 0,
            #[watch]
            set_title: &self.data.subject_name,
            #[watch]
            set_subtitle: &self.generate_options_text(),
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
                    set_visible: self.data.options.is_some(),
                },

                gtk::Button {
                    set_icon_name: "document-edit-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    connect_clicked => SubjectEntryInput::EditClicked,
                    #[watch]
                    set_tooltip_text: Some(&self.generate_edit_tooltip_text()),
                },

                gtk::Button {
                    set_icon_name: "edit-delete-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    connect_clicked => SubjectEntryInput::DeleteClicked,
                    #[watch]
                    set_sensitive: self.data.options.is_some(),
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
            SubjectEntryInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            SubjectEntryInput::EditClicked => {
                sender
                    .output(SubjectEntryOutput::EditClicked(self.data.subject_id))
                    .unwrap();
            }
            SubjectEntryInput::DeleteClicked => {
                sender
                    .output(SubjectEntryOutput::DeleteClicked(self.data.subject_id))
                    .unwrap();
            }
        }
    }
}
