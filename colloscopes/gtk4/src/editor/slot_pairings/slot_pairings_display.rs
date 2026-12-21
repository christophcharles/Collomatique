use std::collections::BTreeMap;

use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{adw, gtk};

use crate::tools::messages::MessageIcon;

#[derive(Debug, Clone)]
pub struct EntryData {
    pub subject_id: collomatique_state_colloscopes::SubjectId,
    pub subject_name: String,
    pub rules: Vec<(
        collomatique_state_colloscopes::SlotPairingRuleId,
        collomatique_state_colloscopes::slot_pairings::SlotPairingRule,
    )>,
    pub slot_descriptions: Vec<(collomatique_state_colloscopes::SlotId, String)>,
    pub periods: collomatique_state_colloscopes::periods::Periods,
}

#[derive(Debug)]
pub struct Entry {
    subject_id: collomatique_state_colloscopes::SubjectId,
    subject_name: String,
    slot_descriptions: Vec<(collomatique_state_colloscopes::SlotId, String)>,
    periods: collomatique_state_colloscopes::periods::Periods,
    rules: FactoryVecDeque<Rule>,
}

#[derive(Debug, Clone)]
pub enum EntryInput {
    UpdateData(EntryData),

    AddSlotPairingClicked,
}

#[derive(Debug)]
pub enum EntryOutput {
    DeleteSlotPairing(collomatique_state_colloscopes::SlotPairingRuleId),
    EditSlotPairing(collomatique_state_colloscopes::SlotPairingRuleId),
    AddSlotPairing(collomatique_state_colloscopes::SubjectId),
}

impl Entry {
    fn build_rule_data(
        &self,
        rule_id: collomatique_state_colloscopes::SlotPairingRuleId,
        rule: &collomatique_state_colloscopes::slot_pairings::SlotPairingRule,
    ) -> RuleData {
        let slot_desc_map: BTreeMap<_, _> = self
            .slot_descriptions
            .iter()
            .map(|(id, desc)| (*id, desc.clone()))
            .collect();
        RuleData {
            rule_id,
            rule: rule.clone(),
            slot_desc_map,
            periods: self.periods.clone(),
        }
    }

    fn generate_summary_text(&self) -> String {
        let slot_count = self.slot_descriptions.len();
        if slot_count < 2 {
            return String::from("Moins de 2 créneaux dans cette matière");
        }
        let rule_count = self.rules.len();
        let rule_word = if rule_count <= 1 {
            "appariement"
        } else {
            "appariements"
        };
        format!("{rule_count} {rule_word} · {slot_count} créneaux")
    }

    fn generate_tooltip_text(&self) -> String {
        if self.slot_descriptions.len() >= 2 {
            return format!(
                "Ajouter un appariement de créneaux en « {} »",
                self.subject_name
            );
        }

        format!(
            "Ajoutez au moins deux créneaux en « {} » pour créer un appariement",
            self.subject_name,
        )
    }

    fn empty_state_text(&self) -> &'static str {
        if self.slot_descriptions.len() < 2 {
            "Au moins deux créneaux sont nécessaires dans cette matière pour créer un appariement."
        } else {
            "Aucun appariement configuré pour cette matière"
        }
    }
}

#[relm4::factory(pub)]
impl FactoryComponent for Entry {
    type Init = EntryData;
    type Input = EntryInput;
    type Output = EntryOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_hexpand: true,
            set_orientation: gtk::Orientation::Vertical,
            set_spacing: 8,

            gtk::Box {
                set_hexpand: true,
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 12,
                set_valign: gtk::Align::Center,

                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,
                    set_hexpand: true,
                    set_valign: gtk::Align::Center,

                    gtk::Label {
                        add_css_class: "heading",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        #[watch]
                        set_label: &self.subject_name,
                        #[watch]
                        set_tooltip_text: Some(&self.subject_name),
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        #[watch]
                        set_label: &self.generate_summary_text(),
                    },
                },

                gtk::Button {
                    set_valign: gtk::Align::Center,
                    adw::ButtonContent {
                        set_icon_name: "list-add-symbolic",
                        set_label: "Ajouter un appariement",
                    },
                    #[watch]
                    set_sensitive: self.slot_descriptions.len() >= 2,
                    #[watch]
                    set_tooltip_text: Some(&self.generate_tooltip_text()),
                    connect_clicked => EntryInput::AddSlotPairingClicked,
                },
            },

            #[local_ref]
            rules_list -> gtk::ListBox {
                set_hexpand: true,
                add_css_class: "boxed-list",
                set_selection_mode: gtk::SelectionMode::None,
                #[watch]
                set_visible: !self.rules.is_empty(),
            },

            // Empty rules card
            gtk::Box {
                add_css_class: "card",
                set_orientation: gtk::Orientation::Vertical,
                set_halign: gtk::Align::Fill,
                #[watch]
                set_visible: self.rules.is_empty(),

                gtk::Label {
                    add_css_class: "dimmed",
                    set_halign: gtk::Align::Center,
                    set_justify: gtk::Justification::Center,
                    set_wrap: true,
                    set_margin_top: 16,
                    set_margin_bottom: 16,
                    set_margin_start: 16,
                    set_margin_end: 16,
                    #[watch]
                    set_label: self.empty_state_text(),
                },
            },
        },
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, sender: FactorySender<Self>) -> Self {
        let rules = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.output_sender(), |msg| match msg {
                RuleOutput::EditSlotPairing(rule_id) => EntryOutput::EditSlotPairing(rule_id),
                RuleOutput::DeleteSlotPairing(rule_id) => EntryOutput::DeleteSlotPairing(rule_id),
            });

        let mut model = Self {
            subject_id: data.subject_id,
            subject_name: data.subject_name,
            slot_descriptions: data.slot_descriptions,
            periods: data.periods,
            rules,
        };

        let rules_vec: Vec<_> = data
            .rules
            .iter()
            .map(|(rule_id, rule)| model.build_rule_data(*rule_id, rule))
            .collect();
        crate::tools::factories::update_vec_deque(&mut model.rules, rules_vec.into_iter(), |x| {
            RuleInput::UpdateData(x)
        });

        model
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let rules_list = self.rules.widget();
        let widgets = view_output!();

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            EntryInput::UpdateData(new_data) => {
                self.subject_id = new_data.subject_id;
                self.subject_name = new_data.subject_name;
                self.slot_descriptions = new_data.slot_descriptions;
                self.periods = new_data.periods;

                let rules_vec: Vec<_> = new_data
                    .rules
                    .iter()
                    .map(|(rule_id, rule)| self.build_rule_data(*rule_id, rule))
                    .collect();
                crate::tools::factories::update_vec_deque(
                    &mut self.rules,
                    rules_vec.into_iter(),
                    RuleInput::UpdateData,
                );
            }
            EntryInput::AddSlotPairingClicked => {
                sender
                    .output(EntryOutput::AddSlotPairing(self.subject_id))
                    .unwrap();
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct RuleData {
    pub rule_id: collomatique_state_colloscopes::SlotPairingRuleId,
    pub rule: collomatique_state_colloscopes::slot_pairings::SlotPairingRule,
    pub slot_desc_map: BTreeMap<collomatique_state_colloscopes::SlotId, String>,
    pub periods: collomatique_state_colloscopes::periods::Periods,
}

#[derive(Debug)]
pub struct Rule {
    data: RuleData,
    messages: FactoryVecDeque<MessageIcon>,
}

#[derive(Debug, Clone)]
pub enum RuleInput {
    UpdateData(RuleData),
    EditClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum RuleOutput {
    EditSlotPairing(collomatique_state_colloscopes::SlotPairingRuleId),
    DeleteSlotPairing(collomatique_state_colloscopes::SlotPairingRuleId),
}

impl Rule {
    fn generate_summary(&self) -> String {
        let ant_desc = self.slot_desc(&self.data.rule.antecedent().slot_id);
        let con_desc = self.slot_desc(&self.data.rule.consequent().slot_id);
        let ant_cond = if self.data.rule.antecedent().should_have {
            "utilisé"
        } else {
            "non utilisé"
        };
        let con_cond = if self.data.rule.consequent().should_have {
            "utilisé"
        } else {
            "non utilisé"
        };
        format!(
            "[{}] {} \u{27F9} [{}] {}",
            ant_cond, ant_desc, con_cond, con_desc
        )
    }

    fn slot_desc(&self, slot_id: &collomatique_state_colloscopes::SlotId) -> String {
        self.data
            .slot_desc_map
            .get(slot_id)
            .cloned()
            .expect("the rule's slots are slots of the subject this row was built from")
    }

    fn generate_subtitle(&self) -> String {
        let mut parts = Vec::new();
        if self.data.rule.soft() {
            parts.push(String::from("Contrainte souple"));
        }
        let excluded = self.generate_excluded_periods_info();
        if !excluded.is_empty() {
            parts.push(excluded);
        }
        parts.join(" · ")
    }

    fn generate_excluded_periods_info(&self) -> String {
        let mut excluded_period_list: Vec<_> = self
            .data
            .rule
            .excluded_periods()
            .iter()
            .map(|period_id| {
                self.data
                    .periods
                    .find_period_position(*period_id)
                    .expect("Period referenced by slot pairing rule should be valid")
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
            1 => format!("Désactivée sur la période {}", excluded_period_list[0]),
            _ => format!(
                "Désactivée sur les périodes {}",
                collomatique_ui_text::rendering::join_french(&excluded_period_list)
            ),
        }
    }

    /// Refills the icon strip, so it always describes the rule currently shown.
    ///
    /// The remarks are the ones the edition dialog spells out in full; here they
    /// are only icons, with the text as tooltip. A recorded rule always names
    /// two distinct slots, hence `slots_are_same = false` — the error variant
    /// cannot fire on a row.
    fn update_messages(&mut self) {
        let messages: Vec<_> = super::rule_messages(super::rule_shape(&self.data.rule), false)
            .into_iter()
            .map(|message| (message.severity(), message.text().to_string()))
            .collect();

        crate::tools::factories::refill_vec_deque(&mut self.messages, messages);
    }
}

#[relm4::factory(pub)]
impl FactoryComponent for Rule {
    type Init = RuleData;
    type Input = RuleInput;
    type Output = RuleOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::ListBox;

    view! {
        #[root]
        root_widget = adw::ActionRow {
            set_use_markup: false,
            set_activatable: false,
            set_title_lines: 2,
            set_subtitle_lines: 1,
            #[watch]
            set_title: &self.generate_summary(),
            #[watch]
            set_subtitle: &self.generate_subtitle(),
            #[watch]
            set_tooltip_text: Some(&self.generate_summary()),

            add_suffix = &gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 4,
                set_valign: gtk::Align::Center,

                #[local_ref]
                messages_box -> gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 4,
                    set_valign: gtk::Align::Center,
                    set_margin_end: 4,
                },

                gtk::Button {
                    set_icon_name: "document-edit-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    set_tooltip_text: Some("Modifier l'appariement de créneaux"),
                    connect_clicked => RuleInput::EditClicked,
                },

                gtk::Button {
                    set_icon_name: "user-trash-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    set_tooltip_text: Some("Supprimer l'appariement de créneaux"),
                    connect_clicked => RuleInput::DeleteClicked,
                },
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        let mut model = Self {
            data,
            messages: FactoryVecDeque::builder()
                .launch(gtk::Box::default())
                .detach(),
        };
        model.update_messages();

        model
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let messages_box = self.messages.widget();
        let widgets = view_output!();

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            RuleInput::UpdateData(new_data) => {
                self.data = new_data;
                self.update_messages();
            }
            RuleInput::EditClicked => {
                sender
                    .output(RuleOutput::EditSlotPairing(self.data.rule_id))
                    .unwrap();
            }
            RuleInput::DeleteClicked => {
                sender
                    .output(RuleOutput::DeleteSlotPairing(self.data.rule_id))
                    .unwrap();
            }
        }
    }
}
