use std::collections::BTreeMap;

use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::WeekPatternsUpdateOp;

pub(crate) mod dialog;
pub(crate) mod picker;

/// Identifies the entity currently being edited so usage warnings can exclude it
/// from the count of *other* entities sharing the same week pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeekPatternOwner {
    Subject(collomatique_state_colloscopes::SubjectId),
    Slot(collomatique_state_colloscopes::SlotId),
    Incompat(collomatique_state_colloscopes::IncompatId),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WeekPatternUsage {
    pub subjects: Vec<collomatique_state_colloscopes::SubjectId>,
    pub slots: Vec<collomatique_state_colloscopes::SlotId>,
    pub incompats: Vec<collomatique_state_colloscopes::IncompatId>,
}

/// Snapshot of the document data needed to pick, summarize, create, or edit
/// week patterns from any panel or dialog.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WeekPatternContext {
    pub periods: collomatique_state_colloscopes::periods::Periods,
    pub weeks: collomatique_state_colloscopes::weeks::Weeks,
    pub week_patterns: collomatique_state_colloscopes::week_patterns::WeekPatterns,
    pub usage: BTreeMap<collomatique_state_colloscopes::WeekPatternId, WeekPatternUsage>,
}

impl WeekPatternContext {
    pub fn from_params(
        params: &collomatique_state_colloscopes::colloscope_params::Parameters,
    ) -> Self {
        let mut usage: BTreeMap<collomatique_state_colloscopes::WeekPatternId, WeekPatternUsage> =
            BTreeMap::new();

        for (subject_id, subject) in params.subjects.ordered_subject_list.iter() {
            if let Some(wp_id) = subject.week_pattern {
                usage.entry(wp_id).or_default().subjects.push(subject_id);
            }
        }
        for (slot_id, slot) in params.slots.all_slots() {
            if let Some(wp_id) = slot.week_pattern {
                usage.entry(wp_id).or_default().slots.push(*slot_id);
            }
        }
        for (incompat_id, incompat) in params.incompats.incompat_map.iter() {
            if let Some(wp_id) = incompat.week_pattern_id {
                usage.entry(wp_id).or_default().incompats.push(incompat_id);
            }
        }

        Self {
            periods: params.periods.clone(),
            weeks: params.weeks.clone(),
            week_patterns: params.week_patterns.clone(),
            usage,
        }
    }

    pub fn format_pattern_subtitle(
        &self,
        week_pattern: &collomatique_state_colloscopes::week_patterns::WeekPattern,
    ) -> String {
        format_pattern_subtitle(&self.periods, &self.weeks, week_pattern)
    }

    /// Build a human-readable warning when modifying `id` affects other items
    /// (excluding `exclude_owner`, if editing from inside that item's dialog).
    pub fn format_usage_warning(
        &self,
        id: collomatique_state_colloscopes::WeekPatternId,
        exclude_owner: Option<WeekPatternOwner>,
    ) -> Option<String> {
        let usage = self.usage.get(&id)?;
        let subject_count = usage
            .subjects
            .iter()
            .filter(|&&sid| exclude_owner != Some(WeekPatternOwner::Subject(sid)))
            .count();
        let slot_count = usage
            .slots
            .iter()
            .filter(|&&sid| exclude_owner != Some(WeekPatternOwner::Slot(sid)))
            .count();
        let incompat_count = usage
            .incompats
            .iter()
            .filter(|&&iid| exclude_owner != Some(WeekPatternOwner::Incompat(iid)))
            .count();

        let total = subject_count + slot_count + incompat_count;
        if total == 0 {
            return None;
        }

        let mut parts = Vec::new();
        if slot_count > 0 {
            parts.push(if slot_count == 1 {
                String::from("1 créneau")
            } else {
                format!("{slot_count} créneaux")
            });
        }
        if subject_count > 0 {
            parts.push(if subject_count == 1 {
                String::from("1 matière")
            } else {
                format!("{subject_count} matières")
            });
        }
        if incompat_count > 0 {
            parts.push(if incompat_count == 1 {
                String::from("1 incompatibilité")
            } else {
                format!("{incompat_count} incompatibilités")
            });
        }

        let joined = match parts.as_slice() {
            [a] => a.clone(),
            [a, b] => format!("{a} et {b}"),
            [a, b, c] => format!("{a}, {b} et {c}"),
            _ => unreachable!(),
        };

        let pronoun = if total == 1 { "l'" } else { "les " };
        let suffix = if exclude_owner.is_some() {
            format!(
                "Ce modèle est également utilisé par {joined} : le modifier {pronoun}affectera aussi."
            )
        } else if total == 1 {
            format!("Ce modèle est utilisé par {joined} : le modifier l'affectera.")
        } else {
            format!("Ce modèle est utilisé par {joined} : le modifier les affectera tous.")
        };
        Some(suffix)
    }
}

pub(crate) fn format_pattern_subtitle(
    periods: &collomatique_state_colloscopes::periods::Periods,
    weeks: &collomatique_state_colloscopes::weeks::Weeks,
    week_pattern: &collomatique_state_colloscopes::week_patterns::WeekPattern,
) -> String {
    let mut total_interrogation_weeks = 0usize;
    let mut active_in_pattern = 0usize;

    for (_period_id, week_id, week) in weeks.walk(periods) {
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

#[derive(Debug)]
pub enum WeekPatternsInput {
    Update(WeekPatternContext),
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
    ctx: WeekPatternContext,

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
                        set_visible: !model.ctx.week_patterns.week_pattern_map.is_empty(),
                    },

                    // Empty state card
                    gtk::Box {
                        add_css_class: "card",
                        set_orientation: gtk::Orientation::Vertical,
                        set_halign: gtk::Align::Fill,
                        #[watch]
                        set_visible: model.ctx.week_patterns.week_pattern_map.is_empty(),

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
            ctx: WeekPatternContext::default(),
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
            WeekPatternsInput::Update(new_ctx) => {
                self.ctx = new_ctx;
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
                    .ctx
                    .week_patterns
                    .week_pattern_map
                    .get(&id)
                    .expect("Week pattern id should be valid on edit");
                let usage_warning = self.ctx.format_usage_warning(id, None);
                self.dialog
                    .sender()
                    .send(dialog::DialogInput::Show {
                        periods: self.ctx.periods.clone(),
                        weeks: self.ctx.weeks.clone(),
                        week_pattern: week_pattern_data.clone(),
                        usage_warning,
                    })
                    .unwrap();
            }
            WeekPatternsInput::AddWeekPatternClicked => {
                self.week_pattern_modification_reason = WeekPatternModificationReason::New;
                self.dialog
                    .sender()
                    .send(dialog::DialogInput::Show {
                        periods: self.ctx.periods.clone(),
                        weeks: self.ctx.weeks.clone(),
                        week_pattern: collomatique_state_colloscopes::week_patterns::WeekPattern {
                            name: "Nouveau modèle".into(),
                            excluded_weeks: std::collections::BTreeSet::new(),
                        },
                        usage_warning: None,
                    })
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
    fn update_factory(&mut self) {
        let mut week_patterns_vec: Vec<_> = self
            .ctx
            .week_patterns
            .week_pattern_map
            .iter()
            .map(|(id, week_pattern)| EntryData {
                id,
                name: week_pattern.name.clone(),
                subtitle: self.ctx.format_pattern_subtitle(week_pattern),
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
