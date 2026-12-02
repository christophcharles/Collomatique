use std::collections::BTreeMap;
use std::num::NonZeroU32;

use gtk::prelude::{BoxExt, ButtonExt, OrientableExt, WidgetExt};
use relm4::FactorySender;
use relm4::RelmWidgetExt;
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
            set_spacing: 10,
            gtk::Label {
                set_halign: gtk::Align::Start,
                #[watch]
                set_label: &self.subject_params.name,
                set_attributes: Some(&gtk::pango::AttrList::from_string("weight bold, scale 1.2").unwrap()),
            },
            gtk::Label {
                set_halign: gtk::Align::Start,
                set_label: "<i>Aucune incompatibilité à afficher</i>",
                set_use_markup: true,
                #[watch]
                set_visible: self.incompats.is_empty(),
            },
            #[local_ref]
            incompats_list -> gtk::ListBox {
                set_hexpand: true,
                add_css_class: "boxed-list",
                set_selection_mode: gtk::SelectionMode::None,
                #[watch]
                set_visible: !self.incompats.is_empty(),
            },
            gtk::Button {
                set_margin_top: 10,
                adw::ButtonContent {
                    set_icon_name: "list-add-symbolic",
                    set_label: "Ajouter une incompatibilité",
                },
                connect_clicked => EntryInput::AddIncompatClicked,
            }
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
        root_widget = gtk::Box {
            set_hexpand: true,
            set_margin_all: 5,
            set_orientation: gtk::Orientation::Horizontal,
            set_spacing: 5,
            gtk::Button {
                set_icon_name: "document-edit-symbolic",
                add_css_class: "flat",
                connect_clicked => IncompatInput::EditIncompatClicked,
                set_tooltip_text: Some("Modifier l'incompatibilité"),
            },
            gtk::Separator {
                set_orientation: gtk::Orientation::Vertical,
            },
            gtk::Label {
                set_halign: gtk::Align::Start,
                set_xalign: 0.,
                set_margin_start: 5,
                set_margin_end: 5,
                set_ellipsize: gtk::pango::EllipsizeMode::End,
                set_width_chars: 20,
                set_max_width_chars: 20,
                #[watch]
                set_label: &self.data.incompat_name,
                #[watch]
                set_tooltip_text: Some(&self.data.incompat_name),
            },
            gtk::Separator {
                set_orientation: gtk::Orientation::Vertical,
            },
            gtk::Label {
                set_halign: gtk::Align::Start,
                set_xalign: 0.,
                set_margin_start: 5,
                set_margin_end: 5,
                set_ellipsize: gtk::pango::EllipsizeMode::End,
                set_width_chars: 20,
                set_max_width_chars: 20,
                #[watch]
                set_label: &self.data.week_pattern_name,
                #[watch]
                set_tooltip_text: Some(&self.data.week_pattern_name),
            },
            gtk::Separator {
                set_orientation: gtk::Orientation::Vertical,
            },
            gtk::Label {
                set_halign: gtk::Align::Start,
                set_xalign: 0.,
                set_margin_start: 5,
                set_margin_end: 5,
                #[watch]
                set_label: &self.generate_slots(),
            },
            gtk::Box {
                set_hexpand: true,
            },
            gtk::Label {
                set_halign: gtk::Align::End,
                set_margin_end: 5,
                #[watch]
                set_label: &self.generate_extra(),
                set_attributes: Some(&gtk::pango::AttrList::from_string("style italic, scale 0.8").unwrap()),
            },
            gtk::Separator {
                set_orientation: gtk::Orientation::Vertical,
            },
            gtk::Button {
                set_icon_name: "edit-delete-symbolic",
                add_css_class: "flat",
                connect_clicked => IncompatInput::DeleteClicked,
                set_tooltip_text: Some("Supprimer l'incompatibilité"),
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
