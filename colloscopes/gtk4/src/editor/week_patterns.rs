use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::WeekPatternsUpdateOp;

mod dialog;

#[derive(Debug)]
pub enum WeekPatternsInput {
    Update(
        collomatique_state_colloscopes::periods::Periods,
        collomatique_state_colloscopes::weeks::Weeks,
        collomatique_state_colloscopes::week_patterns::WeekPatterns,
    ),
    EditWeekPatternClicked(collomatique_state_colloscopes::WeekPatternId),
    DeleteWeekPatternClicked(collomatique_state_colloscopes::WeekPatternId),
    AddWeekPatternClicked,
    WeekPatternEditResult(collomatique_state_colloscopes::week_patterns::WeekPattern),
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum WeekPatternsOutput {
    UpdateOp(WeekPatternsUpdateOp),
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

#[derive(Debug)]
enum WeekPatternModificationReason {
    New,
    Edit(collomatique_state_colloscopes::WeekPatternId),
}

pub struct WeekPatterns {
    periods: collomatique_state_colloscopes::periods::Periods,
    weeks: collomatique_state_colloscopes::weeks::Weeks,
    week_patterns: collomatique_state_colloscopes::week_patterns::WeekPatterns,

    week_pattern_modification_reason: WeekPatternModificationReason,

    week_pattern_entries: FactoryVecDeque<Entry>,
    dialog: Controller<dialog::Dialog>,
}

#[relm4::component(pub)]
impl Component for WeekPatterns {
    type Input = WeekPatternsInput;
    type Output = WeekPatternsOutput;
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
                                set_label: "Modèles de périodicité",
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_wrap: true,
                                set_label: "Motifs de semaines réutilisables pour configurer les matières et les créneaux.",
                            },
                        },

                        gtk::Button {
                            add_css_class: "suggested-action",
                            set_valign: gtk::Align::Center,
                            set_tooltip_text: Some("Créer un nouveau modèle de périodicité"),
                            connect_clicked => WeekPatternsInput::AddWeekPatternClicked,
                            adw::ButtonContent {
                                set_icon_name: "list-add-symbolic",
                                set_label: "Ajouter un modèle",
                            },
                        },
                    },

                    #[local_ref]
                    week_patterns_widget -> gtk::ListBox {
                        set_hexpand: true,
                        add_css_class: "boxed-list",
                        set_selection_mode: gtk::SelectionMode::None,
                        #[watch]
                        set_visible: !model.week_patterns.week_pattern_map.is_empty(),
                    },

                    // Empty state card
                    gtk::Box {
                        add_css_class: "card",
                        set_orientation: gtk::Orientation::Vertical,
                        set_halign: gtk::Align::Fill,
                        #[watch]
                        set_visible: model.week_patterns.week_pattern_map.is_empty(),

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
                                set_label: "Aucun modèle de périodicité",
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                set_halign: gtk::Align::Center,
                                set_justify: gtk::Justification::Center,
                                set_wrap: true,
                                set_label: "Créez un modèle pour choisir les semaines actives (par exemple semaines paires, impaires ou quinzaines).",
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
        let week_pattern_entries = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.input_sender(), |msg| match msg {
                EntryOutput::EditWeekPattern(id) => WeekPatternsInput::EditWeekPatternClicked(id),
                EntryOutput::DeleteWeekPattern(id) => {
                    WeekPatternsInput::DeleteWeekPatternClicked(id)
                }
            });
        let dialog = dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                dialog::DialogOutput::Accepted(week_pattern) => {
                    WeekPatternsInput::WeekPatternEditResult(week_pattern)
                }
                dialog::DialogOutput::PresentParent => WeekPatternsInput::PresentParent,
            });
        let model = WeekPatterns {
            periods: collomatique_state_colloscopes::periods::Periods::default(),
            weeks: collomatique_state_colloscopes::weeks::Weeks::default(),
            week_patterns: collomatique_state_colloscopes::week_patterns::WeekPatterns::default(),
            week_pattern_modification_reason: WeekPatternModificationReason::New,
            week_pattern_entries,
            dialog,
        };
        let week_patterns_widget = model.week_pattern_entries.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            WeekPatternsInput::Update(new_periods, new_weeks, new_week_patterns) => {
                self.periods = new_periods;
                self.weeks = new_weeks;
                self.week_patterns = new_week_patterns;
                self.update_factory();
            }
            WeekPatternsInput::DeleteWeekPatternClicked(id) => {
                sender
                    .output(WeekPatternsOutput::UpdateOp(
                        WeekPatternsUpdateOp::DeleteWeekPattern(id),
                    ))
                    .unwrap();
            }
            WeekPatternsInput::EditWeekPatternClicked(id) => {
                self.week_pattern_modification_reason = WeekPatternModificationReason::Edit(id);
                let week_pattern_data = self
                    .week_patterns
                    .week_pattern_map
                    .get(&id)
                    .expect("Week pattern id should be valid on edit");
                self.dialog
                    .sender()
                    .send(dialog::DialogInput::Show(
                        self.periods.clone(),
                        self.weeks.clone(),
                        week_pattern_data.clone(),
                    ))
                    .unwrap();
            }
            WeekPatternsInput::AddWeekPatternClicked => {
                self.week_pattern_modification_reason = WeekPatternModificationReason::New;
                self.dialog
                    .sender()
                    .send(dialog::DialogInput::Show(
                        self.periods.clone(),
                        self.weeks.clone(),
                        collomatique_state_colloscopes::week_patterns::WeekPattern {
                            name: "Nouveau modèle".into(),
                            excluded_weeks: std::collections::BTreeSet::new(),
                        },
                    ))
                    .unwrap();
            }
            WeekPatternsInput::WeekPatternEditResult(week_pattern_data) => {
                sender
                    .output(WeekPatternsOutput::UpdateOp(
                        match self.week_pattern_modification_reason {
                            WeekPatternModificationReason::New => {
                                WeekPatternsUpdateOp::AddNewWeekPattern(week_pattern_data)
                            }
                            WeekPatternModificationReason::Edit(week_pattern_id) => {
                                WeekPatternsUpdateOp::UpdateWeekPattern(
                                    week_pattern_id,
                                    week_pattern_data,
                                )
                            }
                        },
                    ))
                    .unwrap();
            }
            WeekPatternsInput::PresentParent => {
                sender.output(WeekPatternsOutput::PresentParent).unwrap();
            }
        }
    }
}

impl WeekPatterns {
    fn format_pattern_subtitle(
        &self,
        week_pattern: &collomatique_state_colloscopes::week_patterns::WeekPattern,
    ) -> String {
        let mut total_interrogation_weeks = 0usize;
        let mut active_in_pattern = 0usize;

        for (_period_id, week_id, week) in self.weeks.walk(&self.periods) {
            if week.interrogations {
                total_interrogation_weeks += 1;
                if !week_pattern.excluded_weeks.contains(&week_id) {
                    active_in_pattern += 1;
                }
            }
        }

        if total_interrogation_weeks == 0 {
            return String::from("Aucune semaine de colles configurée");
        }
        if active_in_pattern == total_interrogation_weeks {
            let word = if total_interrogation_weeks <= 1 {
                "semaine de colles"
            } else {
                "semaines de colles"
            };
            return format!("Toutes les {total_interrogation_weeks} {word}");
        }
        if active_in_pattern == 0 {
            return format!("Aucune semaine active (sur {total_interrogation_weeks})");
        }
        let word = if active_in_pattern <= 1 {
            "semaine de colles active"
        } else {
            "semaines de colles actives"
        };
        format!("{active_in_pattern} {word} sur {total_interrogation_weeks}")
    }

    fn update_factory(&mut self) {
        let mut week_patterns_vec: Vec<_> = self
            .week_patterns
            .week_pattern_map
            .iter()
            .map(|(id, week_pattern)| EntryData {
                id,
                name: week_pattern.name.clone(),
                subtitle: self.format_pattern_subtitle(week_pattern),
            })
            .collect();

        week_patterns_vec.sort_by(|a, b| a.name.cmp(&b.name));

        crate::tools::factories::update_vec_deque(
            &mut self.week_pattern_entries,
            week_patterns_vec.into_iter(),
            EntryInput::UpdateData,
        );
    }
}

#[derive(Debug)]
struct EntryData {
    id: collomatique_state_colloscopes::WeekPatternId,
    name: String,
    subtitle: String,
}

struct Entry {
    data: EntryData,
}

#[derive(Debug)]
enum EntryInput {
    UpdateData(EntryData),

    EditClicked,
    DeleteClicked,
}

#[derive(Debug)]
enum EntryOutput {
    EditWeekPattern(collomatique_state_colloscopes::WeekPatternId),
    DeleteWeekPattern(collomatique_state_colloscopes::WeekPatternId),
}

#[relm4::factory]
impl FactoryComponent for Entry {
    type Init = EntryData;
    type Input = EntryInput;
    type Output = EntryOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::ListBox;

    view! {
        #[root]
        adw::ActionRow {
            set_use_markup: false,
            set_activatable: false,
            set_title_lines: 1,
            set_subtitle_lines: 1,
            #[watch]
            set_title: &self.data.name,
            #[watch]
            set_subtitle: &self.data.subtitle,
            #[watch]
            set_tooltip_text: Some(&self.data.name),

            add_suffix = &gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 2,
                set_valign: gtk::Align::Center,

                gtk::Button {
                    set_icon_name: "document-edit-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    connect_clicked => EntryInput::EditClicked,
                    set_tooltip_text: Some("Modifier le modèle"),
                },

                gtk::Button {
                    set_icon_name: "user-trash-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    connect_clicked => EntryInput::DeleteClicked,
                    set_tooltip_text: Some("Supprimer le modèle"),
                },
            },
        },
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
            EntryInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            EntryInput::EditClicked => {
                sender
                    .output(EntryOutput::EditWeekPattern(self.data.id))
                    .unwrap();
            }
            EntryInput::DeleteClicked => {
                sender
                    .output(EntryOutput::DeleteWeekPattern(self.data.id))
                    .unwrap();
            }
        }
    }
}
