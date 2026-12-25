use gtk::prelude::{BoxExt, ButtonExt, ObjectExt, OrientableExt, WidgetExt};
use relm4::factory::FactoryVecDeque;
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use std::num::NonZeroU32;

use collomatique_ops::{IncompatibilitiesUpdateOp, WeekPatternsUpdateOp};

use crate::editor::week_patterns::WeekPatternContext;

mod incompat_params;
mod incompats_display;

#[derive(Debug)]
pub enum IncompatsInput {
    Update(
        collomatique_state_colloscopes::subjects::Subjects,
        WeekPatternContext,
        collomatique_state_colloscopes::incompats::Incompats,
    ),

    IncompatParamsSelected(collomatique_state_colloscopes::incompats::Incompatibility),
    WeekPatternOp(WeekPatternsUpdateOp),
    DeleteIncompat(collomatique_state_colloscopes::IncompatId),
    EditIncompat(collomatique_state_colloscopes::IncompatId),
    AddIncompat(collomatique_state_colloscopes::SubjectId),
    OpenExceptions,
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum IncompatsOutput {
    UpdateOp(IncompatibilitiesUpdateOp),
    WeekPatternOp(WeekPatternsUpdateOp),
    OpenExceptions,
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

#[derive(Debug)]
enum IncompatParamsSelectionReason {
    New,
    Edit(collomatique_state_colloscopes::IncompatId),
}

pub struct Incompats {
    subjects: collomatique_state_colloscopes::subjects::Subjects,
    week_pattern_ctx: WeekPatternContext,
    incompats: collomatique_state_colloscopes::incompats::Incompats,
    incompats_list: FactoryVecDeque<incompats_display::Entry>,

    incompat_params_dialog: Controller<incompat_params::Dialog>,
    incompat_params_selection_reason: IncompatParamsSelectionReason,
}

impl Incompats {
    fn section_subtitle(&self) -> String {
        let subject_count = self.subjects.ordered_subject_list.len();
        if subject_count == 0 {
            return String::from(
                "Déclarez les créneaux de cours, TD ou TP qui empêchent de placer une colle.",
            );
        }
        let incompat_count = self.incompats.incompat_map.len();
        let subject_word = if subject_count <= 1 {
            "matière"
        } else {
            "matières"
        };
        if incompat_count == 0 {
            format!("Aucune incompatibilité configurée ({subject_count} {subject_word}).")
        } else {
            let incompat_word = if incompat_count <= 1 {
                "incompatibilité configurée"
            } else {
                "incompatibilités configurées"
            };
            format!("{incompat_count} {incompat_word} sur {subject_count} {subject_word}.")
        }
    }
}

#[relm4::component(pub)]
impl Component for Incompats {
    type Input = IncompatsInput;
    type Output = IncompatsOutput;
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
                    set_spacing: 20,

                    // Section header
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
                                set_label: "Incompatibilités horaires",
                            },

                            #[name(options_menu_button)]
                            gtk::MenuButton {
                                set_icon_name: "view-more-symbolic",
                                add_css_class: "flat",
                                add_css_class: "circular",
                                set_valign: gtk::Align::Center,
                                set_tooltip_text: Some("Options des incompatibilités horaires"),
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

                                        #[name(open_exceptions_btn)]
                                        gtk::Button {
                                            add_css_class: "flat",
                                            set_hexpand: true,
                                            set_tooltip_text: Some(
                                                "Ouvrir le panneau Exceptions d'incompatibilités",
                                            ),

                                            gtk::Box {
                                                set_orientation: gtk::Orientation::Horizontal,
                                                set_spacing: 8,

                                                gtk::Image {
                                                    set_icon_name: Some("emblem-important-symbolic"),
                                                },

                                                gtk::Label {
                                                    set_use_markup: false,
                                                    set_halign: gtk::Align::Start,
                                                    set_xalign: 0.0,
                                                    set_label: "Définir des exceptions par élève",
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
                            set_label: &model.section_subtitle(),
                        },
                    },

                    #[local_ref]
                    subjects_box -> gtk::Box {
                        set_hexpand: true,
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 26,
                        #[watch]
                        set_visible: !model.subjects.ordered_subject_list.is_empty(),
                    },

                    // Empty state (directly on background, no card, since items are subject groups)
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 8,
                        set_halign: gtk::Align::Center,
                        set_margin_top: 32,
                        set_margin_bottom: 32,
                        set_margin_start: 24,
                        set_margin_end: 24,
                        #[watch]
                        set_visible: model.subjects.ordered_subject_list.is_empty(),

                        gtk::Label {
                            add_css_class: "title-4",
                            add_css_class: "dimmed",
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            set_label: "Aucune matière configurée",
                        },

                        gtk::Label {
                            add_css_class: "dimmed",
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            set_label: "Ajoutez d'abord des matières dans le panneau Colloscope pour déclarer des incompatibilités horaires.",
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
        let incompats_list = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                incompats_display::EntryOutput::DeleteIncompat(slot_id) => {
                    IncompatsInput::DeleteIncompat(slot_id)
                }
                incompats_display::EntryOutput::EditIncompat(slot_id) => {
                    IncompatsInput::EditIncompat(slot_id)
                }
                incompats_display::EntryOutput::AddIncompat(subject_id) => {
                    IncompatsInput::AddIncompat(subject_id)
                }
            });

        let incompat_params_dialog = incompat_params::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                incompat_params::DialogOutput::Accepted(params) => {
                    IncompatsInput::IncompatParamsSelected(params)
                }
                incompat_params::DialogOutput::WeekPatternOp(op) => {
                    IncompatsInput::WeekPatternOp(op)
                }
                incompat_params::DialogOutput::PresentParent => IncompatsInput::PresentParent,
            });

        let model = Incompats {
            subjects: collomatique_state_colloscopes::subjects::Subjects::default(),
            week_pattern_ctx: WeekPatternContext::default(),
            incompats: collomatique_state_colloscopes::incompats::Incompats::default(),
            incompats_list,
            incompat_params_dialog,
            incompat_params_selection_reason: IncompatParamsSelectionReason::New,
        };

        let subjects_box = model.incompats_list.widget();
        let widgets = view_output!();

        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.open_exceptions_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(IncompatsInput::OpenExceptions);
            });
        }

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            IncompatsInput::Update(subjects, week_pattern_ctx, incompats) => {
                self.subjects = subjects;
                self.week_pattern_ctx = week_pattern_ctx;
                self.incompats = incompats;

                self.incompat_params_dialog
                    .sender()
                    .send(incompat_params::DialogInput::RefreshWeekPatterns(
                        self.week_pattern_ctx.clone(),
                    ))
                    .unwrap();

                let new_data: Vec<_> = self
                    .subjects
                    .ordered_subject_list
                    .iter()
                    .map(|(id, desc)| {
                        let id = &id;
                        let subject_incompats = self
                            .incompats
                            .incompat_map
                            .iter()
                            .filter_map(|(incompat_id, incompat)| {
                                if incompat.subject_id != *id {
                                    return None;
                                }
                                Some((incompat_id, incompat.clone()))
                            })
                            .collect();
                        incompats_display::EntryData {
                            subject_params: desc.parameters.clone(),
                            subject_id: *id,
                            week_patterns: self.week_pattern_ctx.week_patterns.clone(),
                            subject_incompats,
                        }
                    })
                    .collect();

                crate::tools::factories::update_vec_deque(
                    &mut self.incompats_list,
                    new_data.into_iter(),
                    incompats_display::EntryInput::UpdateData,
                );
            }

            IncompatsInput::DeleteIncompat(incompat_id) => {
                sender
                    .output(IncompatsOutput::UpdateOp(
                        IncompatibilitiesUpdateOp::DeleteIncompat(incompat_id),
                    ))
                    .unwrap();
            }
            IncompatsInput::EditIncompat(incompat_id) => {
                self.incompat_params_selection_reason =
                    IncompatParamsSelectionReason::Edit(incompat_id);
                let current_incompat = self
                    .incompats
                    .incompat_map
                    .get(&incompat_id)
                    .expect("Incompat ID should be valid")
                    .clone();
                self.incompat_params_dialog
                    .sender()
                    .send(incompat_params::DialogInput::Show(
                        self.subjects.clone(),
                        self.week_pattern_ctx.clone(),
                        Some(incompat_id),
                        current_incompat,
                    ))
                    .unwrap();
            }
            IncompatsInput::AddIncompat(subject_id) => {
                self.incompat_params_selection_reason = IncompatParamsSelectionReason::New;
                let default_incompat = collomatique_state_colloscopes::incompats::Incompatibility {
                    subject_id,
                    name: String::new(),
                    slots: Vec::new(),
                    minimum_free_slots: NonZeroU32::new(1).unwrap(),
                    week_pattern_id: None,
                    level: collomatique_state_colloscopes::IncompatLevel::Hard,
                };
                self.incompat_params_dialog
                    .sender()
                    .send(incompat_params::DialogInput::Show(
                        self.subjects.clone(),
                        self.week_pattern_ctx.clone(),
                        None,
                        default_incompat,
                    ))
                    .unwrap();
            }
            IncompatsInput::WeekPatternOp(op) => {
                sender.output(IncompatsOutput::WeekPatternOp(op)).unwrap();
            }
            IncompatsInput::IncompatParamsSelected(params) => {
                match self.incompat_params_selection_reason {
                    IncompatParamsSelectionReason::Edit(incompat_id) => {
                        sender
                            .output(IncompatsOutput::UpdateOp(
                                IncompatibilitiesUpdateOp::UpdateIncompat(incompat_id, params),
                            ))
                            .unwrap();
                    }
                    IncompatParamsSelectionReason::New => {
                        sender
                            .output(IncompatsOutput::UpdateOp(
                                IncompatibilitiesUpdateOp::AddNewIncompat(params),
                            ))
                            .unwrap();
                    }
                }
            }
            IncompatsInput::OpenExceptions => {
                sender.output(IncompatsOutput::OpenExceptions).unwrap();
            }
            IncompatsInput::PresentParent => {
                sender.output(IncompatsOutput::PresentParent).unwrap();
            }
        }
    }
}
