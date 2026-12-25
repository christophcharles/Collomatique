use std::collections::BTreeMap;

use gtk::prelude::{BoxExt, OrientableExt, WidgetExt};
use relm4::factory::FactoryVecDeque;
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::{SlotsUpdateOp, WeekPatternsUpdateOp};

use crate::editor::week_patterns::WeekPatternContext;

pub(crate) mod slot_params;
mod slots_display;

#[derive(Debug)]
pub enum SlotsInput {
    Update(
        collomatique_state_colloscopes::subjects::Subjects,
        collomatique_state_colloscopes::teachers::Teachers,
        WeekPatternContext,
        collomatique_state_colloscopes::slots::Slots,
    ),

    SlotParamsSelected(collomatique_state_colloscopes::slots::Slot),
    WeekPatternOp(WeekPatternsUpdateOp),
    MoveSlotUp(collomatique_state_colloscopes::SlotId),
    MoveSlotDown(collomatique_state_colloscopes::SlotId),
    DeleteSlot(collomatique_state_colloscopes::SlotId),
    EditSlot(collomatique_state_colloscopes::SlotId),
    AddSlot(collomatique_state_colloscopes::SubjectId),
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum SlotsOutput {
    UpdateOp(SlotsUpdateOp),
    WeekPatternOp(WeekPatternsUpdateOp),
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

#[derive(Debug)]
enum SlotParamsSelectionReason {
    New(collomatique_state_colloscopes::SubjectId),
    Edit(collomatique_state_colloscopes::SlotId),
}

pub struct Slots {
    subjects: collomatique_state_colloscopes::subjects::Subjects,
    teachers: collomatique_state_colloscopes::teachers::Teachers,
    week_pattern_ctx: WeekPatternContext,
    slots: collomatique_state_colloscopes::slots::Slots,
    subjects_list: FactoryVecDeque<slots_display::Entry>,

    slot_params_dialog: Controller<slot_params::Dialog>,
    slot_params_selection_reason: Option<SlotParamsSelectionReason>,
}

#[relm4::component(pub)]
impl Component for Slots {
    type Input = SlotsInput;
    type Output = SlotsOutput;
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

                        gtk::Label {
                            add_css_class: "title-3",
                            set_halign: gtk::Align::Start,
                            set_label: "Créneaux de colle",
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
                        set_visible: model.has_subjects_with_interrogations(),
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
                        set_visible: !model.has_subjects_with_interrogations(),

                        gtk::Label {
                            add_css_class: "title-4",
                            add_css_class: "dimmed",
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            set_label: "Aucune matière avec colles",
                        },

                        gtk::Label {
                            add_css_class: "dimmed",
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            set_label: "Ajoutez d'abord une matière comportant des colles dans le panneau Colloscope.",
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
        let subjects_list = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                slots_display::EntryOutput::MoveSlotUp(slot_id) => SlotsInput::MoveSlotUp(slot_id),
                slots_display::EntryOutput::MoveSlotDown(slot_id) => {
                    SlotsInput::MoveSlotDown(slot_id)
                }
                slots_display::EntryOutput::DeleteSlot(slot_id) => SlotsInput::DeleteSlot(slot_id),
                slots_display::EntryOutput::EditSlot(slot_id) => SlotsInput::EditSlot(slot_id),
                slots_display::EntryOutput::AddSlot(subject_id) => SlotsInput::AddSlot(subject_id),
            });

        let slot_params_dialog = slot_params::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                slot_params::DialogOutput::Accepted(params) => {
                    SlotsInput::SlotParamsSelected(params)
                }
                slot_params::DialogOutput::WeekPatternOp(op) => SlotsInput::WeekPatternOp(op),
                slot_params::DialogOutput::PresentParent => SlotsInput::PresentParent,
            });

        let model = Slots {
            subjects: collomatique_state_colloscopes::subjects::Subjects::default(),
            teachers: collomatique_state_colloscopes::teachers::Teachers::default(),
            week_pattern_ctx: WeekPatternContext::default(),
            slots: collomatique_state_colloscopes::slots::Slots::default(),
            subjects_list,
            slot_params_dialog,
            slot_params_selection_reason: None,
        };

        let subjects_box = model.subjects_list.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            SlotsInput::Update(subjects, teachers, week_pattern_ctx, slots) => {
                self.subjects = subjects;
                self.teachers = teachers;
                self.week_pattern_ctx = week_pattern_ctx;
                self.slots = slots;

                self.slot_params_dialog
                    .sender()
                    .send(slot_params::DialogInput::RefreshWeekPatterns(
                        self.week_pattern_ctx.clone(),
                    ))
                    .unwrap();

                let new_data: Vec<_> = self
                    .subjects
                    .ordered_subject_list
                    .iter()
                    .filter_map(|(id, desc)| {
                        let id = &id;
                        desc.parameters.interrogation_parameters.as_ref()?;

                        // Sparse slots ordering: a subject with interrogations
                        // but no slots yet has no row; render it with an empty
                        // slot list (matching the pre-sparse dense behavior).
                        let subject_slots =
                            self.slots.slots_vec_for_subject(*id).unwrap_or_default();
                        Some(slots_display::EntryData {
                            subject_params: desc.parameters.clone(),
                            subject_id: *id,
                            teachers: self.filter_teachers(*id),
                            week_patterns: self.week_pattern_ctx.week_patterns.clone(),
                            subject_slots,
                        })
                    })
                    .collect();

                crate::tools::factories::update_vec_deque(
                    &mut self.subjects_list,
                    new_data.into_iter(),
                    slots_display::EntryInput::UpdateData,
                );
            }

            SlotsInput::MoveSlotUp(slot_id) => {
                sender
                    .output(SlotsOutput::UpdateOp(SlotsUpdateOp::MoveSlotUp(slot_id)))
                    .unwrap();
            }
            SlotsInput::MoveSlotDown(slot_id) => {
                sender
                    .output(SlotsOutput::UpdateOp(SlotsUpdateOp::MoveSlotDown(slot_id)))
                    .unwrap();
            }
            SlotsInput::DeleteSlot(slot_id) => {
                sender
                    .output(SlotsOutput::UpdateOp(SlotsUpdateOp::DeleteSlot(slot_id)))
                    .unwrap();
            }
            SlotsInput::EditSlot(slot_id) => {
                self.slot_params_selection_reason = Some(SlotParamsSelectionReason::Edit(slot_id));
                let current_slot = self
                    .slots
                    .find_slot(slot_id)
                    .expect("Slot ID should be valid")
                    .clone();
                let (subject_id, _pos) = self
                    .slots
                    .find_slot_subject_and_position(slot_id)
                    .expect("Slot ID should be valid");
                let subject_name = self
                    .subjects
                    .find_subject(subject_id)
                    .expect("Subject ID should be valid")
                    .parameters
                    .name
                    .clone();
                let teachers = self.filter_teachers(subject_id);
                self.slot_params_dialog
                    .sender()
                    .send(slot_params::DialogInput::Show(
                        subject_name,
                        teachers,
                        self.week_pattern_ctx.clone(),
                        Some(slot_id),
                        current_slot,
                    ))
                    .unwrap();
            }
            SlotsInput::AddSlot(subject_id) => {
                self.slot_params_selection_reason =
                    Some(SlotParamsSelectionReason::New(subject_id));
                let subject_name = self
                    .subjects
                    .find_subject(subject_id)
                    .expect("Subject ID should be valid")
                    .parameters
                    .name
                    .clone();
                let teachers = self.filter_teachers(subject_id);
                let teacher_id = *teachers
                    .iter()
                    .next()
                    .expect("There should be at least one teacher for the subject")
                    .0;
                let default_slot = collomatique_state_colloscopes::slots::Slot {
                    subject_id,
                    teacher_id,
                    start_time: collomatique_time::SlotStart {
                        weekday: collomatique_time::Weekday(chrono::Weekday::Mon),
                        start_time: collomatique_time::WholeMinuteTime::new(
                            chrono::NaiveTime::from_hms_opt(18, 0, 0).unwrap(),
                        )
                        .unwrap(),
                    },
                    extra_info: String::new(),
                    week_pattern: None,
                    cost: 0,
                };
                self.slot_params_dialog
                    .sender()
                    .send(slot_params::DialogInput::Show(
                        subject_name,
                        teachers,
                        self.week_pattern_ctx.clone(),
                        None,
                        default_slot,
                    ))
                    .unwrap();
            }
            SlotsInput::WeekPatternOp(op) => {
                sender.output(SlotsOutput::WeekPatternOp(op)).unwrap();
            }
            SlotsInput::SlotParamsSelected(params) => {
                let reason = self
                    .slot_params_selection_reason
                    .take()
                    .expect("There should be a reason for slot parameter edition");

                match reason {
                    SlotParamsSelectionReason::Edit(slot_id) => {
                        sender
                            .output(SlotsOutput::UpdateOp(SlotsUpdateOp::UpdateSlot(
                                slot_id, params,
                            )))
                            .unwrap();
                    }
                    SlotParamsSelectionReason::New(subject_id) => {
                        sender
                            .output(SlotsOutput::UpdateOp(SlotsUpdateOp::AddNewSlot(
                                subject_id, params,
                            )))
                            .unwrap();
                    }
                }
            }
            SlotsInput::PresentParent => {
                sender.output(SlotsOutput::PresentParent).unwrap();
            }
        }
    }
}

impl Slots {
    fn section_subtitle(&self) -> String {
        let subjects_with_interrogations: Vec<_> = self
            .subjects
            .ordered_subject_list
            .iter()
            .filter(|(_, subject)| subject.parameters.interrogation_parameters.is_some())
            .collect();
        let subject_count = subjects_with_interrogations.len();
        if subject_count == 0 {
            return String::from("Définissez les créneaux horaires de colles pour chaque matière.");
        }
        let total_slots: usize = subjects_with_interrogations
            .iter()
            .map(|(id, _)| {
                self.slots
                    .slots_vec_for_subject(*id)
                    .map(|v| v.len())
                    .unwrap_or(0)
            })
            .sum();
        let subject_word = if subject_count <= 1 {
            "matière"
        } else {
            "matières"
        };
        if total_slots == 0 {
            format!("Aucun créneau configuré ({subject_count} {subject_word}).")
        } else {
            let slot_word = if total_slots <= 1 {
                "créneau configuré"
            } else {
                "créneaux configurés"
            };
            format!("{total_slots} {slot_word} sur {subject_count} {subject_word}.")
        }
    }

    /// Whether the panel has anything to show
    ///
    /// The same predicate the subject list is built on: a subject without
    /// interrogations gets no row, and one with interrogations gets one even
    /// before it has a single slot.
    fn has_subjects_with_interrogations(&self) -> bool {
        self.subjects
            .ordered_subject_list
            .iter()
            .any(|(_, subject)| subject.parameters.interrogation_parameters.is_some())
    }

    fn filter_teachers(
        &self,
        subject_id: collomatique_state_colloscopes::SubjectId,
    ) -> BTreeMap<
        collomatique_state_colloscopes::TeacherId,
        collomatique_state_colloscopes::teachers::Teacher,
    > {
        self.teachers
            .teacher_map
            .iter()
            .filter_map(|(teacher_id, teacher)| {
                if teacher.subjects.contains(&subject_id) {
                    Some((teacher_id, teacher.clone()))
                } else {
                    None
                }
            })
            .collect()
    }
}
