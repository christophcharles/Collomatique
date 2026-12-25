use std::collections::BTreeMap;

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
    pub teachers: BTreeMap<
        collomatique_state_colloscopes::TeacherId,
        collomatique_state_colloscopes::teachers::Teacher,
    >,
    pub week_patterns: collomatique_state_colloscopes::week_patterns::WeekPatterns,
    pub subject_slots: Vec<(
        collomatique_state_colloscopes::SlotId,
        collomatique_state_colloscopes::slots::Slot,
    )>,
}

#[derive(Debug)]
pub struct Entry {
    subject_params: collomatique_state_colloscopes::SubjectParameters,
    subject_id: collomatique_state_colloscopes::SubjectId,
    teachers: BTreeMap<
        collomatique_state_colloscopes::TeacherId,
        collomatique_state_colloscopes::teachers::Teacher,
    >,
    week_patterns: collomatique_state_colloscopes::week_patterns::WeekPatterns,
    subject_slots: Vec<(
        collomatique_state_colloscopes::SlotId,
        collomatique_state_colloscopes::slots::Slot,
    )>,
    slots: FactoryVecDeque<Slot>,
}

#[derive(Debug, Clone)]
pub enum EntryInput {
    UpdateData(EntryData),

    AddSlotClicked,
}

#[derive(Debug)]
pub enum EntryOutput {
    MoveSlotUp(collomatique_state_colloscopes::SlotId),
    MoveSlotDown(collomatique_state_colloscopes::SlotId),
    DeleteSlot(collomatique_state_colloscopes::SlotId),
    AddSlot(collomatique_state_colloscopes::SubjectId),
    EditSlot(collomatique_state_colloscopes::SlotId),
}

impl Entry {
    fn slot_data_from_slot(
        &self,
        slot_id: collomatique_state_colloscopes::SlotId,
        slot: &collomatique_state_colloscopes::slots::Slot,
    ) -> SlotData {
        let teacher = self
            .teachers
            .get(&slot.teacher_id)
            .expect("Teacher Id should be valid")
            .clone();
        let week_pattern = slot.week_pattern.map(|id| {
            self.week_patterns
                .week_pattern_map
                .get(&id)
                .expect("Week pattern ID should be valid")
        });
        let week_pattern_name = match week_pattern {
            Some(pattern) => pattern.name.clone(),
            None => "Toutes les semaines".into(),
        };
        let slot_start = slot.start_time.clone();
        let slot_count = self.subject_slots.len();
        SlotData {
            slot_id,
            teacher,
            slot_start,
            slot_count,
            week_pattern_name,
            extra_info: slot.extra_info.clone(),
            cost: slot.cost,
        }
    }

    fn generate_summary_text(&self) -> String {
        let teacher_count = self.teachers.len();
        if teacher_count == 0 {
            return String::from("Aucun colleur associé à cette matière");
        }
        let slot_count = self.subject_slots.len();
        let slot_word = if slot_count <= 1 {
            "créneau"
        } else {
            "créneaux"
        };
        let teacher_word = if teacher_count <= 1 {
            "colleur"
        } else {
            "colleurs"
        };
        format!("{slot_count} {slot_word} · {teacher_count} {teacher_word}")
    }

    fn generate_tooltip_text(&self) -> String {
        if !self.teachers.is_empty() {
            return format!("Ajouter un créneau en « {} »", self.subject_params.name);
        }

        format!(
            "Ajoutez d'abord un colleur en « {} » dans le panneau Colloscope",
            self.subject_params.name,
        )
    }

    fn empty_state_text(&self) -> &'static str {
        if self.teachers.is_empty() {
            "Aucun colleur associé à cette matière. Ajoutez-en un dans le panneau Colloscope pour créer des créneaux."
        } else {
            "Aucun créneau configuré pour cette matière"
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
                    adw::ButtonContent {
                        set_icon_name: "list-add-symbolic",
                        set_label: "Ajouter un créneau",
                    },
                    #[watch]
                    set_sensitive: !self.teachers.is_empty(),
                    #[watch]
                    set_tooltip_text: Some(&self.generate_tooltip_text()),
                    connect_clicked => EntryInput::AddSlotClicked,
                },
            },

            #[local_ref]
            slots_list -> gtk::ListBox {
                set_hexpand: true,
                add_css_class: "boxed-list",
                set_selection_mode: gtk::SelectionMode::None,
                #[watch]
                set_visible: !self.slots.is_empty(),
            },

            // Empty slots card
            gtk::Box {
                add_css_class: "card",
                set_orientation: gtk::Orientation::Vertical,
                set_halign: gtk::Align::Fill,
                #[watch]
                set_visible: self.slots.is_empty(),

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
        let slots = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.output_sender(), |msg| match msg {
                SlotOutput::MoveSlotUp(slot_id) => EntryOutput::MoveSlotUp(slot_id),
                SlotOutput::MoveSlotDown(slot_id) => EntryOutput::MoveSlotDown(slot_id),
                SlotOutput::DeleteSlot(slot_id) => EntryOutput::DeleteSlot(slot_id),
                SlotOutput::EditSlot(slot_id) => EntryOutput::EditSlot(slot_id),
            });

        let mut model = Self {
            subject_params: data.subject_params,
            subject_id: data.subject_id,
            teachers: data.teachers,
            week_patterns: data.week_patterns,
            subject_slots: data.subject_slots,
            slots,
        };

        let slots_vec: Vec<_> = model
            .subject_slots
            .iter()
            .map(|(slot_id, slot)| model.slot_data_from_slot(*slot_id, slot))
            .collect();
        crate::tools::factories::update_vec_deque(&mut model.slots, slots_vec.into_iter(), |x| {
            SlotInput::UpdateData(x)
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
        let slots_list = self.slots.widget();
        let widgets = view_output!();

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            EntryInput::UpdateData(new_data) => {
                self.subject_params = new_data.subject_params;
                self.subject_id = new_data.subject_id;
                self.teachers = new_data.teachers;
                self.week_patterns = new_data.week_patterns;
                self.subject_slots = new_data.subject_slots;

                let slots_vec: Vec<_> = self
                    .subject_slots
                    .iter()
                    .map(|(slot_id, slot)| self.slot_data_from_slot(*slot_id, slot))
                    .collect();
                crate::tools::factories::update_vec_deque(
                    &mut self.slots,
                    slots_vec.into_iter(),
                    SlotInput::UpdateData,
                );
            }
            EntryInput::AddSlotClicked => {
                sender
                    .output(EntryOutput::AddSlot(self.subject_id))
                    .unwrap();
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct SlotData {
    pub slot_id: collomatique_state_colloscopes::SlotId,
    pub teacher: collomatique_state_colloscopes::teachers::Teacher,
    pub slot_start: collomatique_time::SlotStart,
    pub week_pattern_name: String,
    pub slot_count: usize,
    pub extra_info: String,
    pub cost: i32,
}

#[derive(Debug)]
pub struct Slot {
    index: DynamicIndex,
    data: SlotData,
}

#[derive(Debug, Clone)]
pub enum SlotInput {
    UpdateData(SlotData),

    MoveUpClicked,
    MoveDownClicked,
    DeleteClicked,
    EditSlotClicked,
}

#[derive(Debug)]
pub enum SlotOutput {
    MoveSlotUp(collomatique_state_colloscopes::SlotId),
    MoveSlotDown(collomatique_state_colloscopes::SlotId),
    DeleteSlot(collomatique_state_colloscopes::SlotId),
    EditSlot(collomatique_state_colloscopes::SlotId),
}

impl Slot {
    fn generate_teacher_name(&self) -> String {
        format!(
            "{} {}",
            self.data.teacher.desc.firstname, self.data.teacher.desc.surname,
        )
    }

    fn generate_slot_start_text(&self) -> String {
        self.data.slot_start.capitalize()
    }

    fn generate_subtitle(&self) -> String {
        let mut parts = vec![self.data.week_pattern_name.clone()];
        if !self.data.extra_info.is_empty() {
            parts.push(self.data.extra_info.clone());
        }
        if self.data.cost != 0 {
            parts.push(format!("coût : {}", self.data.cost));
        }
        parts.join(" · ")
    }

    fn generate_tooltip(&self) -> String {
        format!(
            "{} ({})\n{}",
            self.generate_teacher_name(),
            self.generate_slot_start_text(),
            self.generate_subtitle(),
        )
    }
}

#[relm4::factory(pub)]
impl FactoryComponent for Slot {
    type Init = SlotData;
    type Input = SlotInput;
    type Output = SlotOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::ListBox;

    view! {
        #[root]
        root_widget = adw::ActionRow {
            set_use_markup: false,
            set_activatable: false,
            set_title_lines: 1,
            set_subtitle_lines: 1,
            #[watch]
            set_title: &self.generate_teacher_name(),
            #[watch]
            set_subtitle: &self.generate_subtitle(),
            #[watch]
            set_tooltip_text: Some(&self.generate_tooltip()),

            add_suffix = &gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 2,
                set_valign: gtk::Align::Center,

                gtk::Label {
                    add_css_class: "numeric",
                    set_use_markup: false,
                    set_valign: gtk::Align::Center,
                    set_margin_end: 8,
                    #[watch]
                    set_label: &self.generate_slot_start_text(),
                },

                gtk::Button {
                    set_icon_name: "document-edit-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    connect_clicked => SlotInput::EditSlotClicked,
                    set_tooltip_text: Some("Modifier le créneau"),
                },
                gtk::Button {
                    set_icon_name: "go-up-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    #[watch]
                    set_sensitive: self.index.current_index() != 0,
                    set_tooltip_text: Some("Remonter dans la liste"),
                    connect_clicked => SlotInput::MoveUpClicked,
                },
                gtk::Button {
                    set_icon_name: "go-down-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    #[watch]
                    set_sensitive: self.index.current_index() + 1 < self.data.slot_count,
                    set_tooltip_text: Some("Descendre dans la liste"),
                    connect_clicked => SlotInput::MoveDownClicked,
                },
                gtk::Button {
                    set_icon_name: "user-trash-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    connect_clicked => SlotInput::DeleteClicked,
                    set_tooltip_text: Some("Supprimer le créneau"),
                },
            },
        }
    }

    fn init_model(data: Self::Init, index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self {
            index: index.clone(),
            data,
        }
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
            SlotInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            SlotInput::MoveUpClicked => {
                sender
                    .output(SlotOutput::MoveSlotUp(self.data.slot_id))
                    .unwrap();
            }
            SlotInput::MoveDownClicked => {
                sender
                    .output(SlotOutput::MoveSlotDown(self.data.slot_id))
                    .unwrap();
            }
            SlotInput::DeleteClicked => {
                sender
                    .output(SlotOutput::DeleteSlot(self.data.slot_id))
                    .unwrap();
            }
            SlotInput::EditSlotClicked => {
                sender
                    .output(SlotOutput::EditSlot(self.data.slot_id))
                    .unwrap();
            }
        }
    }
}
