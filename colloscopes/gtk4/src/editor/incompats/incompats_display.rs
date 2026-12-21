use std::collections::BTreeMap;
use std::num::NonZeroU32;

use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{adw, gtk};

#[derive(Debug, Clone)]
pub struct EntryData {
    pub subject_params: collomatique_state_colloscopes::SubjectParameters,
    pub subject_id: collomatique_state_colloscopes::SubjectId,
    pub week_patterns: collomatique_state_colloscopes::week_patterns::WeekPatterns,
    pub subject_incompats: BTreeMap<
        collomatique_state_colloscopes::IncompatId,
        collomatique_state_colloscopes::incompats::Incompatibility,
    >,
}

#[derive(Debug)]
pub struct Entry {
    subject_params: collomatique_state_colloscopes::SubjectParameters,
    subject_id: collomatique_state_colloscopes::SubjectId,
    week_patterns: collomatique_state_colloscopes::week_patterns::WeekPatterns,
    subject_incompats: BTreeMap<
        collomatique_state_colloscopes::IncompatId,
        collomatique_state_colloscopes::incompats::Incompatibility,
    >,
    incompats: FactoryVecDeque<Incompat>,
}

#[derive(Debug, Clone)]
pub enum EntryInput {
    UpdateData(EntryData),

    AddIncompatClicked,
}

#[derive(Debug)]
pub enum EntryOutput {
    DeleteIncompat(collomatique_state_colloscopes::IncompatId),
    AddIncompat(collomatique_state_colloscopes::SubjectId),
    EditIncompat(collomatique_state_colloscopes::IncompatId),
}

impl Entry {
    fn incompat_data_from_slot(
        &self,
        incompat_id: collomatique_state_colloscopes::IncompatId,
        incompat: &collomatique_state_colloscopes::incompats::Incompatibility,
    ) -> IncompatData {
        let week_pattern = incompat.week_pattern_id.map(|id| {
            self.week_patterns
                .week_pattern_map
                .get(&id)
                .expect("Week pattern ID should be valid")
        });
        let week_pattern_name = match week_pattern {
            Some(pattern) => pattern.name.clone(),
            None => "Toutes les semaines".into(),
        };
        IncompatData {
            incompat_id,
            incompat_name: incompat.name.clone(),
            week_pattern_name,
            slots: incompat.slots.clone(),
            minimum_free_slots: incompat.minimum_free_slots,
            level: incompat.level,
        }
    }
    fn generate_summary_text(&self) -> String {
        let count = self.subject_incompats.len();
        if count == 0 {
            String::from("Aucune incompatibilité")
        } else if count == 1 {
            String::from("1 incompatibilité")
        } else {
            format!("{count} incompatibilités")
        }
    }

    fn generate_add_tooltip(&self) -> String {
        format!(
            "Ajouter une incompatibilité en « {} »",
            self.subject_params.name
        )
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
                        set_label: &self.subject_params.name,
                        #[watch]
                        set_tooltip_text: Some(&self.subject_params.name),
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
                    #[watch]
                    set_tooltip_text: Some(&self.generate_add_tooltip()),
                    adw::ButtonContent {
                        set_icon_name: "list-add-symbolic",
                        set_label: "Ajouter une incompatibilité",
                    },
                    connect_clicked => EntryInput::AddIncompatClicked,
                },
            },

            #[local_ref]
            incompats_list -> gtk::ListBox {
                set_hexpand: true,
                add_css_class: "boxed-list",
                set_selection_mode: gtk::SelectionMode::None,
                #[watch]
                set_visible: !self.incompats.is_empty(),
            },

            // Empty incompats card
            gtk::Box {
                add_css_class: "card",
                set_orientation: gtk::Orientation::Vertical,
                set_halign: gtk::Align::Fill,
                #[watch]
                set_visible: self.incompats.is_empty(),

                gtk::Label {
                    add_css_class: "dimmed",
                    set_halign: gtk::Align::Center,
                    set_justify: gtk::Justification::Center,
                    set_wrap: true,
                    set_margin_top: 16,
                    set_margin_bottom: 16,
                    set_margin_start: 16,
                    set_margin_end: 16,
                    set_label: "Aucune incompatibilité configurée pour cette matière",
                },
            },
        },
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, sender: FactorySender<Self>) -> Self {
        let incompats = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.output_sender(), |msg| match msg {
                IncompatOutput::DeleteIncompat(slot_id) => EntryOutput::DeleteIncompat(slot_id),
                IncompatOutput::EditIncompat(slot_id) => EntryOutput::EditIncompat(slot_id),
            });

        let mut model = Self {
            subject_params: data.subject_params,
            subject_id: data.subject_id,
            week_patterns: data.week_patterns,
            subject_incompats: data.subject_incompats,
            incompats,
        };

        let incompats_vec: Vec<_> = model
            .subject_incompats
            .iter()
            .map(|(incompat_id, incompat)| model.incompat_data_from_slot(*incompat_id, incompat))
            .collect();
        crate::tools::factories::update_vec_deque(
            &mut model.incompats,
            incompats_vec.into_iter(),
            IncompatInput::UpdateData,
        );

        model
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let incompats_list = self.incompats.widget();
        let widgets = view_output!();

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            EntryInput::UpdateData(new_data) => {
                self.subject_params = new_data.subject_params;
                self.subject_id = new_data.subject_id;
                self.subject_incompats = new_data.subject_incompats;
                self.week_patterns = new_data.week_patterns;

                let incompats_vec: Vec<_> = self
                    .subject_incompats
                    .iter()
                    .map(|(incompat_id, incompat)| {
                        self.incompat_data_from_slot(*incompat_id, incompat)
                    })
                    .collect();
                crate::tools::factories::update_vec_deque(
                    &mut self.incompats,
                    incompats_vec.into_iter(),
                    IncompatInput::UpdateData,
                );
            }
            EntryInput::AddIncompatClicked => {
                sender
                    .output(EntryOutput::AddIncompat(self.subject_id))
                    .unwrap();
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct IncompatData {
    pub incompat_id: collomatique_state_colloscopes::IncompatId,
    pub incompat_name: String,
    pub week_pattern_name: String,
    pub slots: Vec<collomatique_time::SlotWithDuration>,
    pub minimum_free_slots: NonZeroU32,
    pub level: collomatique_state_colloscopes::IncompatLevel,
}

#[derive(Debug)]
pub struct Incompat {
    data: IncompatData,
}

#[derive(Debug, Clone)]
pub enum IncompatInput {
    UpdateData(IncompatData),

    DeleteClicked,
    EditIncompatClicked,
}

#[derive(Debug)]
pub enum IncompatOutput {
    DeleteIncompat(collomatique_state_colloscopes::IncompatId),
    EditIncompat(collomatique_state_colloscopes::IncompatId),
}

fn format_extra(
    minimum_free_slots: NonZeroU32,
    level: collomatique_state_colloscopes::IncompatLevel,
) -> String {
    let base = if minimum_free_slots.get() == 1 {
        "1 créneau libre".to_string()
    } else {
        format!("{minimum_free_slots} créneaux libres")
    };
    match level {
        collomatique_state_colloscopes::IncompatLevel::Hard => base,
        collomatique_state_colloscopes::IncompatLevel::Soft => format!("{base}, souple"),
        collomatique_state_colloscopes::IncompatLevel::NotEnforced => {
            format!("{base}, non appliquée")
        }
    }
}

impl Incompat {
    fn generate_title(&self) -> String {
        let trimmed = self.data.incompat_name.trim();
        if trimmed.is_empty() {
            String::from("Incompatibilité sans nom")
        } else {
            self.data.incompat_name.clone()
        }
    }

    fn generate_extra(&self) -> String {
        format_extra(self.data.minimum_free_slots, self.data.level)
    }

    fn generate_slots(&self) -> String {
        let slots: Vec<_> = self
            .data
            .slots
            .iter()
            .enumerate()
            .map(|(i, slot)| {
                if i == 0 {
                    slot.capitalize()
                } else {
                    slot.to_string()
                }
            })
            .collect();
        slots.join(", ")
    }

    fn generate_subtitle(&self) -> String {
        let slots = self.generate_slots();
        if slots.is_empty() {
            format!("Aucun créneau · {}", self.data.week_pattern_name)
        } else {
            format!("{} · {}", slots, self.data.week_pattern_name)
        }
    }

    fn generate_tooltip(&self) -> String {
        format!(
            "{}\n{}\n{}",
            self.generate_title(),
            self.generate_subtitle(),
            self.generate_extra(),
        )
    }
}

#[relm4::factory(pub)]
impl FactoryComponent for Incompat {
    type Init = IncompatData;
    type Input = IncompatInput;
    type Output = IncompatOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::ListBox;

    view! {
        #[root]
        root_widget = adw::ActionRow {
            set_use_markup: false,
            set_activatable: false,
            set_title_lines: 1,
            set_subtitle_lines: 2,
            #[watch]
            set_title: &self.generate_title(),
            #[watch]
            set_subtitle: &self.generate_subtitle(),
            #[watch]
            set_tooltip_text: Some(&self.generate_tooltip()),

            add_suffix = &gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 2,
                set_valign: gtk::Align::Center,

                gtk::Label {
                    add_css_class: "dimmed",
                    add_css_class: "caption",
                    set_use_markup: false,
                    set_valign: gtk::Align::Center,
                    set_margin_end: 8,
                    #[watch]
                    set_label: &self.generate_extra(),
                },

                gtk::Button {
                    set_icon_name: "document-edit-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    connect_clicked => IncompatInput::EditIncompatClicked,
                    set_tooltip_text: Some("Modifier l'incompatibilité"),
                },

                gtk::Button {
                    set_icon_name: "user-trash-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    connect_clicked => IncompatInput::DeleteClicked,
                    set_tooltip_text: Some("Supprimer l'incompatibilité"),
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
            IncompatInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            IncompatInput::DeleteClicked => {
                sender
                    .output(IncompatOutput::DeleteIncompat(self.data.incompat_id))
                    .unwrap();
            }
            IncompatInput::EditIncompatClicked => {
                sender
                    .output(IncompatOutput::EditIncompat(self.data.incompat_id))
                    .unwrap();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collomatique_state_colloscopes::IncompatLevel;

    #[test]
    fn format_extra_singular_all_levels() {
        let one = NonZeroU32::new(1).unwrap();
        assert_eq!(format_extra(one, IncompatLevel::Hard), "1 créneau libre");
        assert_eq!(
            format_extra(one, IncompatLevel::Soft),
            "1 créneau libre, souple"
        );
        assert_eq!(
            format_extra(one, IncompatLevel::NotEnforced),
            "1 créneau libre, non appliquée"
        );
    }

    #[test]
    fn format_extra_plural_all_levels() {
        let three = NonZeroU32::new(3).unwrap();
        assert_eq!(
            format_extra(three, IncompatLevel::Hard),
            "3 créneaux libres"
        );
        assert_eq!(
            format_extra(three, IncompatLevel::Soft),
            "3 créneaux libres, souple"
        );
        assert_eq!(
            format_extra(three, IncompatLevel::NotEnforced),
            "3 créneaux libres, non appliquée"
        );
    }
}
