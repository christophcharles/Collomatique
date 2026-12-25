use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{adw, gtk};

use crate::tools::messages::MessageIcon;

#[derive(Debug, Clone)]
pub struct EntryData {
    pub rule_id: collomatique_state_colloscopes::PairingRuleId,
    pub rule: collomatique_state_colloscopes::pairings::PairingRule,
    /// The rule as [collomatique_ui_text::rendering::render_pairing_rule] names it.
    /// Softness is not part of it — this row appends « (souple) » itself.
    pub summary: String,
    pub periods: collomatique_state_colloscopes::periods::Periods,
}

#[derive(Debug)]
pub struct Entry {
    data: EntryData,
    messages: FactoryVecDeque<MessageIcon>,
}

#[derive(Debug, Clone)]
pub enum EntryInput {
    UpdateData(EntryData),
    EditClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum EntryOutput {
    DeletePairing(collomatique_state_colloscopes::PairingRuleId),
    EditPairing(collomatique_state_colloscopes::PairingRuleId),
}

impl Entry {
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
                    .expect("Period referenced by pairing rule should be valid")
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
    /// two distinct subjects, hence `subjects_are_same = false` — the error
    /// variant cannot fire on a row.
    fn update_messages(&mut self) {
        let messages: Vec<_> = super::rule_messages(super::rule_shape(&self.data.rule), false)
            .into_iter()
            .map(|message| (message.severity(), message.text().to_string()))
            .collect();

        crate::tools::factories::refill_vec_deque(&mut self.messages, messages);
    }
}

#[relm4::factory(pub)]
impl FactoryComponent for Entry {
    type Init = EntryData;
    type Input = EntryInput;
    type Output = EntryOutput;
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
            set_title: &self.data.summary,
            #[watch]
            set_subtitle: &self.generate_subtitle(),
            #[watch]
            set_tooltip_text: Some(&self.data.summary),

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
                    set_tooltip_text: Some("Modifier l'appariement"),
                    connect_clicked => EntryInput::EditClicked,
                },

                gtk::Button {
                    set_icon_name: "user-trash-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    set_tooltip_text: Some("Supprimer l'appariement"),
                    connect_clicked => EntryInput::DeleteClicked,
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
            EntryInput::UpdateData(new_data) => {
                self.data = new_data;
                self.update_messages();
            }
            EntryInput::EditClicked => {
                sender
                    .output(EntryOutput::EditPairing(self.data.rule_id))
                    .unwrap();
            }
            EntryInput::DeleteClicked => {
                sender
                    .output(EntryOutput::DeletePairing(self.data.rule_id))
                    .unwrap();
            }
        }
    }
}
