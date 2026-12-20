//! Modal dialog to create or edit a [`VariableStep`] and its fallback chain.

use std::collections::BTreeMap;
use std::sync::Arc;

use collomatique_sheets::Sheet;
use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, CheckButtonExt, EditableExt, EntryExt, GtkWindowExt,
    OrientableExt, WidgetExt,
};
use relm4::factory::FactoryView;
use relm4::prelude::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, DynamicIndex,
    FactoryComponent, FactoryVecDeque, RelmWidgetExt, SimpleComponent,
};
use relm4::{FactorySender, adw, gtk};

use super::catalog;
use super::input_picker::{
    ConstantEditor, ConstantEditorInput, ConstantEditorOutput, InputPickerData, InputPickerInput,
    InputPickerOutput, InputPickerRow,
};
use super::model::{
    BaseType, ConstantValue, FullNameSplitMode, FunctionCall, FunctionKind, NamePart, ScalarType,
    Section, ValueInput, ValueType, VarId, VarInfo, VariableStep,
};

// ============================================================================
// TranslateEntryRow (FactoryComponent for FunctionCall::Translate)
// ============================================================================

#[derive(Debug)]
struct TranslateEntryRow {
    index: DynamicIndex,
    key: String,
    value: ConstantValue,
    editor: Controller<ConstantEditor>,
}

#[derive(Debug)]
enum TranslateEntryInput {
    Update(String, ConstantValue),
    KeyChanged(String),
    ValueChanged(ConstantValue),
    RemoveClicked,
}

#[derive(Debug)]
enum TranslateEntryOutput {
    Changed(usize, String, ConstantValue),
    Remove(usize),
}

#[relm4::factory]
impl FactoryComponent for TranslateEntryRow {
    type Init = (String, ConstantValue);
    type Input = TranslateEntryInput;
    type Output = TranslateEntryOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Horizontal,
            set_spacing: 6,
            set_hexpand: true,
            set_valign: gtk::Align::Center,

            #[name(key_entry)]
            gtk::Entry {
                set_width_chars: 14,
                set_placeholder_text: Some("Valeur texte"),
                #[track(self.key.as_str() != key_entry.text().as_str())]
                #[block_signal(key_changed)]
                set_text: &self.key,
                connect_changed[sender] => move |entry| {
                    sender.input(TranslateEntryInput::KeyChanged(entry.text().into()));
                } @key_changed,
            },

            gtk::Label {
                set_label: "→",
            },

            #[local_ref]
            editor_widget -> gtk::Box {
                set_hexpand: true,
            },

            gtk::Button {
                add_css_class: "flat",
                set_icon_name: "edit-delete-symbolic",
                set_tooltip_text: Some("Supprimer cette correspondance"),
                connect_clicked[sender] => move |_| {
                    sender.input(TranslateEntryInput::RemoveClicked);
                },
            },
        }
    }

    fn init_model(
        (key, value): Self::Init,
        index: &DynamicIndex,
        sender: FactorySender<Self>,
    ) -> Self {
        let editor =
            ConstantEditor::builder()
                .launch(value.clone())
                .forward(sender.input_sender(), |msg| match msg {
                    ConstantEditorOutput::Changed(v) => TranslateEntryInput::ValueChanged(v),
                });
        Self {
            index: index.clone(),
            key,
            value,
            editor,
        }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let editor_widget = self.editor.widget();
        let widgets = view_output!();
        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            TranslateEntryInput::Update(key, value) => {
                self.key = key;
                if self.value != value {
                    self.value = value.clone();
                    self.editor.emit(ConstantEditorInput::SetValue(value));
                }
            }
            TranslateEntryInput::KeyChanged(new_key) => {
                if self.key != new_key {
                    self.key = new_key.clone();
                    sender
                        .output_sender()
                        .send(TranslateEntryOutput::Changed(
                            self.index.current_index(),
                            new_key,
                            self.value.clone(),
                        ))
                        .unwrap();
                }
            }
            TranslateEntryInput::ValueChanged(new_val) => {
                if self.value != new_val {
                    self.value = new_val.clone();
                    sender
                        .output_sender()
                        .send(TranslateEntryOutput::Changed(
                            self.index.current_index(),
                            self.key.clone(),
                            new_val,
                        ))
                        .unwrap();
                }
            }
            TranslateEntryInput::RemoveClicked => {
                sender
                    .output_sender()
                    .send(TranslateEntryOutput::Remove(self.index.current_index()))
                    .unwrap();
            }
        }
    }
}

// ============================================================================
// FallbackRow (FactoryComponent inside VariableDialog)
// ============================================================================

#[derive(Clone, Debug)]
struct FallbackRowData {
    base_type: BaseType,
    section: Section,
    call: FunctionCall,
    available_vars: Vec<VarInfo>,
    sheet: Arc<Sheet>,
    can_move_up: bool,
    can_move_down: bool,
    can_remove: bool,
}

#[derive(Debug)]
struct FallbackRow {
    index: DynamicIndex,
    base_type: BaseType,
    section: Section,
    call: FunctionCall,
    available_vars: Vec<VarInfo>,
    sheet: Arc<Sheet>,
    can_move_up: bool,
    can_move_down: bool,
    can_remove: bool,

    available_kinds: Vec<FunctionKind>,
    kinds_model_dirty: bool,

    input_rows: FactoryVecDeque<InputPickerRow>,
    translate_rows: FactoryVecDeque<TranslateEntryRow>,
}

#[derive(Debug)]
enum FallbackRowInput {
    Update(FallbackRowData),
    KindSelected(u32),
    MoveUp,
    MoveDown,
    Remove,

    InputChanged(usize, ValueInput),
    InputRemoved(usize),
    AddCombineItem,

    CaseSensitiveToggled(bool),
    SplitFullNamePartSelected(u32),
    SplitFullNameModeSelected(u32),
    SplitFullNameSeparatorChanged(String),
    SplitTextSeparatorChanged(String),
    SplitTextTrimToggled(bool),
    TranslateEntryChanged(usize, String, ConstantValue),
    TranslateEntryRemoved(usize),
    AddTranslateEntry,
    CreateSubjectInterrogationToggled(bool),
    CreateSlotExtraInfoChanged(String),
    CreateSlotCostChanged(i32),
    CreateIncompatMinFreeSlotsChanged(u32),
    CreateGroupListMinChanged(u32),
    CreateGroupListMaxChanged(u32),
    CreateGroupListCountChanged(u32),
    CreateGroupListPrefilledToggled(bool),
}

#[derive(Debug)]
enum FallbackRowOutput {
    Changed(usize, FunctionCall),
    MoveUp(usize),
    MoveDown(usize),
    Remove(usize),
}

impl FallbackRow {
    fn index_label(&self) -> String {
        format!("#{}", self.index.current_index() + 1)
    }

    fn kinds_model(&self) -> gtk::StringList {
        let labels: Vec<&str> = self
            .available_kinds
            .iter()
            .map(|k| catalog::function_meta(*k).label)
            .collect();
        gtk::StringList::new(&labels)
    }

    fn selected_kind_index(&self) -> u32 {
        let cur = self.call.kind();
        self.available_kinds
            .iter()
            .position(|k| *k == cur)
            .map(|i| i as u32)
            .unwrap_or(0)
    }

    fn description_text(&self) -> &'static str {
        catalog::function_meta(self.call.kind()).description
    }

    fn python_hint_text(&self) -> String {
        format!("Python : {}", catalog::function_python_hint(&self.call))
    }

    fn has_inputs(&self) -> bool {
        !self.call.inputs().is_empty()
    }

    fn is_combine_to_list(&self) -> bool {
        matches!(self.call, FunctionCall::CombineToList { .. })
    }

    fn case_sensitive_value(&self) -> Option<bool> {
        match &self.call {
            FunctionCall::Translate { case_sensitive, .. }
            | FunctionCall::LookupStudent { case_sensitive, .. }
            | FunctionCall::LookupSubject { case_sensitive, .. }
            | FunctionCall::LookupTeacher { case_sensitive, .. }
            | FunctionCall::LookupIncompat { case_sensitive, .. }
            | FunctionCall::LookupGroupList { case_sensitive, .. }
            | FunctionCall::LookupWeekPattern { case_sensitive, .. } => Some(*case_sensitive),
            _ => None,
        }
    }

    fn split_full_name_part_idx(&self) -> u32 {
        match &self.call {
            FunctionCall::SplitFullName { part, .. } => NamePart::ALL
                .iter()
                .position(|p| p == part)
                .map(|i| i as u32)
                .unwrap_or(0),
            _ => 0,
        }
    }

    fn split_full_name_mode_idx(&self) -> u32 {
        match &self.call {
            FunctionCall::SplitFullName { mode, .. } => FullNameSplitMode::ALL
                .iter()
                .position(|m| m == mode)
                .map(|i| i as u32)
                .unwrap_or(0),
            _ => 0,
        }
    }

    fn split_full_name_uses_separator(&self) -> bool {
        matches!(
            &self.call,
            FunctionCall::SplitFullName { mode, .. } if mode.uses_separator()
        )
    }

    fn split_full_name_separator(&self) -> &str {
        match &self.call {
            FunctionCall::SplitFullName { separator, .. } => separator.as_str(),
            _ => ",",
        }
    }

    fn split_text_separator(&self) -> &str {
        match &self.call {
            FunctionCall::SplitText { separator, .. } => separator.as_str(),
            _ => ",",
        }
    }

    fn split_text_trim(&self) -> bool {
        match &self.call {
            FunctionCall::SplitText { trim, .. } => *trim,
            _ => true,
        }
    }

    fn create_subject_interrogation(&self) -> bool {
        match &self.call {
            FunctionCall::CreateSubject {
                with_interrogation, ..
            } => *with_interrogation,
            _ => true,
        }
    }

    fn create_slot_extra_info(&self) -> &str {
        match &self.call {
            FunctionCall::CreateSlot {
                default_extra_info, ..
            } => default_extra_info.as_str(),
            _ => "",
        }
    }

    fn create_slot_cost(&self) -> i32 {
        match &self.call {
            FunctionCall::CreateSlot { default_cost, .. } => *default_cost,
            _ => 0,
        }
    }

    fn create_incompat_min_free_slots(&self) -> u32 {
        match &self.call {
            FunctionCall::CreateIncompat {
                default_minimum_free_slots,
                ..
            } => *default_minimum_free_slots,
            _ => 1,
        }
    }

    fn create_group_list_params(&self) -> (u32, u32, u32, bool) {
        match &self.call {
            FunctionCall::CreateGroupList {
                students_per_group_min,
                students_per_group_max,
                group_count,
                prefilled,
                ..
            } => (
                *students_per_group_min,
                *students_per_group_max,
                *group_count,
                *prefilled,
            ),
            _ => (2, 3, 16, false),
        }
    }

    fn name_part_model() -> gtk::StringList {
        let labels: Vec<&str> = NamePart::ALL
            .iter()
            .map(|p| catalog::name_part_label(*p))
            .collect();
        gtk::StringList::new(&labels)
    }

    fn split_mode_model() -> gtk::StringList {
        let labels: Vec<&str> = FullNameSplitMode::ALL
            .iter()
            .map(|m| catalog::split_mode_label(*m))
            .collect();
        gtk::StringList::new(&labels)
    }

    fn sync_input_rows(&mut self) {
        let is_combine = self.is_combine_to_list();
        let inputs = self.call.inputs();
        let can_remove = is_combine && inputs.len() > 1;
        let items: Vec<InputPickerData> = inputs
            .into_iter()
            .enumerate()
            .map(|(i, (val, expected))| {
                let label = if is_combine {
                    format!("Élément {}", i + 1)
                } else {
                    expected.field_label.to_owned()
                };
                InputPickerData {
                    label,
                    base_type: expected.base_type,
                    section: self.section,
                    value: val.clone(),
                    available_vars: self.available_vars.clone(),
                    sheet: Arc::clone(&self.sheet),
                    removable: is_combine,
                    can_remove,
                }
            })
            .collect();

        crate::tools::factories::update_vec_deque(
            &mut self.input_rows,
            items.into_iter(),
            InputPickerInput::Update,
        );
    }

    fn sync_translate_rows(&mut self) {
        let entries: Vec<(String, ConstantValue)> = match &self.call {
            FunctionCall::Translate { entries, .. } => entries.clone(),
            _ => Vec::new(),
        };
        crate::tools::factories::update_vec_deque(
            &mut self.translate_rows,
            entries.into_iter(),
            |(k, v)| TranslateEntryInput::Update(k, v),
        );
    }

    fn emit_changed(&self, sender: &FactorySender<Self>) {
        sender
            .output_sender()
            .send(FallbackRowOutput::Changed(
                self.index.current_index(),
                self.call.clone(),
            ))
            .unwrap();
    }
}

#[relm4::factory]
impl FactoryComponent for FallbackRow {
    type Init = FallbackRowData;
    type Input = FallbackRowInput;
    type Output = FallbackRowOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            add_css_class: "card",
            set_orientation: gtk::Orientation::Vertical,
            set_hexpand: true,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 8,
                set_margin_all: 12,
                set_hexpand: true,

                // Header: #N, FunctionKind dropdown, Up/Down/Delete
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 8,
                    set_valign: gtk::Align::Center,

                    gtk::Label {
                        add_css_class: "heading",
                        add_css_class: "dimmed",
                        #[watch]
                        set_label: &self.index_label(),
                    },

                    #[name(kind_dropdown)]
                    gtk::DropDown {
                        set_hexpand: true,
                        #[track(self.kinds_model_dirty)]
                        #[block_signal(kind_changed)]
                        set_model: Some(&self.kinds_model()),
                        #[track(self.selected_kind_index() != kind_dropdown.selected() || self.kinds_model_dirty)]
                        #[block_signal(kind_changed)]
                        set_selected: self.selected_kind_index(),
                        connect_selected_notify[sender] => move |dd| {
                            let selected = dd.selected();
                            if selected != gtk::INVALID_LIST_POSITION {
                                sender.input(FallbackRowInput::KindSelected(selected));
                            }
                        } @kind_changed,
                    },

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 2,

                        gtk::Button {
                            add_css_class: "flat",
                            set_icon_name: "go-up-symbolic",
                            set_tooltip_text: Some("Monter ce repli"),
                            #[watch]
                            set_sensitive: self.can_move_up,
                            connect_clicked[sender] => move |_| {
                                sender.input(FallbackRowInput::MoveUp);
                            },
                        },
                        gtk::Button {
                            add_css_class: "flat",
                            set_icon_name: "go-down-symbolic",
                            set_tooltip_text: Some("Descendre ce repli"),
                            #[watch]
                            set_sensitive: self.can_move_down,
                            connect_clicked[sender] => move |_| {
                                sender.input(FallbackRowInput::MoveDown);
                            },
                        },
                        gtk::Button {
                            add_css_class: "flat",
                            set_icon_name: "edit-delete-symbolic",
                            set_tooltip_text: Some("Supprimer ce repli"),
                            #[watch]
                            set_sensitive: self.can_remove,
                            connect_clicked[sender] => move |_| {
                                sender.input(FallbackRowInput::Remove);
                            },
                        },
                    },
                },

                // Description + discrete Python API hint
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_xalign: 0.0,
                        set_wrap: true,
                        #[watch]
                        set_label: self.description_text(),
                    },
                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        add_css_class: "monospace",
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        #[watch]
                        set_label: &self.python_hint_text(),
                        #[watch]
                        set_tooltip_text: Some(&self.python_hint_text()),
                    },
                },

                // Dynamic InputPickerRows
                #[local_ref]
                inputs_box -> gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 6,
                    #[watch]
                    set_visible: self.has_inputs(),
                },

                // CombineToList: "+ Ajouter un élément"
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    #[watch]
                    set_visible: self.is_combine_to_list(),

                    gtk::Button {
                        #[wrap(Some)]
                        set_child = &adw::ButtonContent {
                            set_icon_name: "list-add-symbolic",
                            set_label: "Ajouter un élément",
                        },
                        connect_clicked[sender] => move |_| {
                            sender.input(FallbackRowInput::AddCombineItem);
                        },
                    },
                },

                // SplitFullName static controls
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 6,
                    #[watch]
                    set_visible: matches!(self.call, FunctionCall::SplitFullName { .. }),

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 8,
                        set_valign: gtk::Align::Center,

                        gtk::Label {
                            set_width_chars: 16,
                            set_xalign: 0.0,
                            set_label: "Partie à extraire",
                        },
                        #[name(part_dropdown)]
                        gtk::DropDown {
                            set_hexpand: true,
                            set_model: Some(&Self::name_part_model()),
                            #[track(self.split_full_name_part_idx() != part_dropdown.selected())]
                            #[block_signal(part_changed)]
                            set_selected: self.split_full_name_part_idx(),
                            connect_selected_notify[sender] => move |dd| {
                                let selected = dd.selected();
                                if selected != gtk::INVALID_LIST_POSITION {
                                    sender.input(FallbackRowInput::SplitFullNamePartSelected(selected));
                                }
                            } @part_changed,
                        },
                    },

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 8,
                        set_valign: gtk::Align::Center,

                        gtk::Label {
                            set_width_chars: 16,
                            set_xalign: 0.0,
                            set_label: "Méthode",
                        },
                        #[name(mode_dropdown)]
                        gtk::DropDown {
                            set_hexpand: true,
                            set_model: Some(&Self::split_mode_model()),
                            #[track(self.split_full_name_mode_idx() != mode_dropdown.selected())]
                            #[block_signal(mode_changed)]
                            set_selected: self.split_full_name_mode_idx(),
                            connect_selected_notify[sender] => move |dd| {
                                let selected = dd.selected();
                                if selected != gtk::INVALID_LIST_POSITION {
                                    sender.input(FallbackRowInput::SplitFullNameModeSelected(selected));
                                }
                            } @mode_changed,
                        },
                    },

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 8,
                        set_valign: gtk::Align::Center,
                        #[watch]
                        set_visible: self.split_full_name_uses_separator(),

                        gtk::Label {
                            set_width_chars: 16,
                            set_xalign: 0.0,
                            set_label: "Séparateur",
                        },
                        #[name(fullname_sep_entry)]
                        gtk::Entry {
                            set_width_chars: 8,
                            #[track(self.split_full_name_separator() != fullname_sep_entry.text().as_str())]
                            #[block_signal(fullname_sep_changed)]
                            set_text: self.split_full_name_separator(),
                            connect_changed[sender] => move |entry| {
                                sender.input(FallbackRowInput::SplitFullNameSeparatorChanged(
                                    entry.text().into(),
                                ));
                            } @fullname_sep_changed,
                        },
                    },
                },

                // SplitText static controls
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 12,
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_visible: matches!(self.call, FunctionCall::SplitText { .. }),

                    gtk::Label {
                        set_width_chars: 16,
                        set_xalign: 0.0,
                        set_label: "Séparateur",
                    },
                    #[name(split_text_sep_entry)]
                    gtk::Entry {
                        set_width_chars: 8,
                        #[track(self.split_text_separator() != split_text_sep_entry.text().as_str())]
                        #[block_signal(split_text_sep_changed)]
                        set_text: self.split_text_separator(),
                        connect_changed[sender] => move |entry| {
                            sender.input(FallbackRowInput::SplitTextSeparatorChanged(
                                entry.text().into(),
                            ));
                        } @split_text_sep_changed,
                    },
                    #[name(split_text_trim_check)]
                    gtk::CheckButton {
                        set_label: Some("Supprimer les espaces autour"),
                        #[track(self.split_text_trim() != split_text_trim_check.is_active())]
                        #[block_signal(split_text_trim_toggled)]
                        set_active: self.split_text_trim(),
                        connect_toggled[sender] => move |cb| {
                            sender.input(FallbackRowInput::SplitTextTrimToggled(cb.is_active()));
                        } @split_text_trim_toggled,
                    },
                },

                // Shared case_sensitive checkbox (Lookup* and Translate)
                #[name(case_sensitive_check)]
                gtk::CheckButton {
                    set_label: Some("Sensible à la casse"),
                    #[watch]
                    set_visible: self.case_sensitive_value().is_some(),
                    #[track(self.case_sensitive_value().unwrap_or(false) != case_sensitive_check.is_active())]
                    #[block_signal(case_sensitive_toggled)]
                    set_active: self.case_sensitive_value().unwrap_or(false),
                    connect_toggled[sender] => move |cb| {
                        sender.input(FallbackRowInput::CaseSensitiveToggled(cb.is_active()));
                    } @case_sensitive_toggled,
                },

                // Translate entries table + "+ Ajouter une correspondance"
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 6,
                    #[watch]
                    set_visible: matches!(self.call, FunctionCall::Translate { .. }),

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_xalign: 0.0,
                        set_label: "Correspondances :",
                    },
                    #[local_ref]
                    translate_box -> gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 4,
                    },
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,

                        gtk::Button {
                            #[wrap(Some)]
                            set_child = &adw::ButtonContent {
                                set_icon_name: "list-add-symbolic",
                                set_label: "Ajouter une correspondance",
                            },
                            connect_clicked[sender] => move |_| {
                                sender.input(FallbackRowInput::AddTranslateEntry);
                            },
                        },
                    },
                },

                // CreateSubject: with_interrogation
                #[name(with_interrogation_check)]
                gtk::CheckButton {
                    set_label: Some("Avec interrogations (colles)"),
                    #[watch]
                    set_visible: matches!(self.call, FunctionCall::CreateSubject { .. }),
                    #[track(self.create_subject_interrogation() != with_interrogation_check.is_active())]
                    #[block_signal(with_interrogation_toggled)]
                    set_active: self.create_subject_interrogation(),
                    connect_toggled[sender] => move |cb| {
                        sender.input(FallbackRowInput::CreateSubjectInterrogationToggled(
                            cb.is_active(),
                        ));
                    } @with_interrogation_toggled,
                },

                // CreateSlot: default_extra_info + default_cost
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 6,
                    #[watch]
                    set_visible: matches!(self.call, FunctionCall::CreateSlot { .. }),

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 8,
                        set_valign: gtk::Align::Center,

                        gtk::Label {
                            set_width_chars: 16,
                            set_xalign: 0.0,
                            set_label: "Salle / info défaut",
                        },
                        #[name(slot_extra_entry)]
                        gtk::Entry {
                            set_hexpand: true,
                            set_placeholder_text: Some("Optionnel (ex. salle)"),
                            #[track(self.create_slot_extra_info() != slot_extra_entry.text().as_str())]
                            #[block_signal(slot_extra_changed)]
                            set_text: self.create_slot_extra_info(),
                            connect_changed[sender] => move |entry| {
                                sender.input(FallbackRowInput::CreateSlotExtraInfoChanged(
                                    entry.text().into(),
                                ));
                            } @slot_extra_changed,
                        },
                    },
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 8,
                        set_valign: gtk::Align::Center,

                        gtk::Label {
                            set_width_chars: 16,
                            set_xalign: 0.0,
                            set_label: "Coût par défaut",
                        },
                        #[name(slot_cost_spin)]
                        gtk::SpinButton {
                            set_range: (-10_000.0, 10_000.0),
                            set_increments: (1.0, 10.0),
                            set_digits: 0,
                            set_numeric: true,
                            set_snap_to_ticks: true,
                            #[track(self.create_slot_cost() != slot_cost_spin.value().round() as i32)]
                            #[block_signal(slot_cost_changed)]
                            set_value: self.create_slot_cost() as f64,
                            connect_value_changed[sender] => move |spin| {
                                sender.input(FallbackRowInput::CreateSlotCostChanged(
                                    spin.value().round() as i32,
                                ));
                            } @slot_cost_changed,
                        },
                    },
                },

                // CreateIncompat: default_minimum_free_slots
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 8,
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_visible: matches!(self.call, FunctionCall::CreateIncompat { .. }),

                    gtk::Label {
                        set_width_chars: 26,
                        set_xalign: 0.0,
                        set_label: "Nb min de créneaux libres",
                    },
                    #[name(incompat_min_spin)]
                    gtk::SpinButton {
                        set_range: (1.0, 100.0),
                        set_increments: (1.0, 5.0),
                        set_digits: 0,
                        set_numeric: true,
                        set_snap_to_ticks: true,
                        #[track(self.create_incompat_min_free_slots() != incompat_min_spin.value().round() as u32)]
                        #[block_signal(incompat_min_changed)]
                        set_value: self.create_incompat_min_free_slots() as f64,
                        connect_value_changed[sender] => move |spin| {
                            sender.input(FallbackRowInput::CreateIncompatMinFreeSlotsChanged(
                                spin.value().round() as u32,
                            ));
                        } @incompat_min_changed,
                    },
                },

                // CreateGroupList: min, max, group_count, prefilled
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 6,
                    #[watch]
                    set_visible: matches!(self.call, FunctionCall::CreateGroupList { .. }),

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 12,
                        set_valign: gtk::Align::Center,

                        gtk::Label {
                            set_label: "Élèves / groupe : min",
                        },
                        #[name(gl_min_spin)]
                        gtk::SpinButton {
                            set_range: (1.0, 100.0),
                            set_increments: (1.0, 5.0),
                            set_digits: 0,
                            set_numeric: true,
                            set_snap_to_ticks: true,
                            #[track(self.create_group_list_params().0 != gl_min_spin.value().round() as u32)]
                            #[block_signal(gl_min_changed)]
                            set_value: self.create_group_list_params().0 as f64,
                            connect_value_changed[sender] => move |spin| {
                                sender.input(FallbackRowInput::CreateGroupListMinChanged(
                                    spin.value().round() as u32,
                                ));
                            } @gl_min_changed,
                        },
                        gtk::Label {
                            set_label: "max",
                        },
                        #[name(gl_max_spin)]
                        gtk::SpinButton {
                            set_range: (1.0, 100.0),
                            set_increments: (1.0, 5.0),
                            set_digits: 0,
                            set_numeric: true,
                            set_snap_to_ticks: true,
                            #[track(self.create_group_list_params().1 != gl_max_spin.value().round() as u32)]
                            #[block_signal(gl_max_changed)]
                            set_value: self.create_group_list_params().1 as f64,
                            connect_value_changed[sender] => move |spin| {
                                sender.input(FallbackRowInput::CreateGroupListMaxChanged(
                                    spin.value().round() as u32,
                                ));
                            } @gl_max_changed,
                        },
                    },

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 12,
                        set_valign: gtk::Align::Center,

                        gtk::Label {
                            set_label: "Nombre de groupes :",
                        },
                        #[name(gl_count_spin)]
                        gtk::SpinButton {
                            set_range: (0.0, 200.0),
                            set_increments: (1.0, 5.0),
                            set_digits: 0,
                            set_numeric: true,
                            set_snap_to_ticks: true,
                            #[track(self.create_group_list_params().2 != gl_count_spin.value().round() as u32)]
                            #[block_signal(gl_count_changed)]
                            set_value: self.create_group_list_params().2 as f64,
                            connect_value_changed[sender] => move |spin| {
                                sender.input(FallbackRowInput::CreateGroupListCountChanged(
                                    spin.value().round() as u32,
                                ));
                            } @gl_count_changed,
                        },
                        #[name(gl_prefilled_check)]
                        gtk::CheckButton {
                            set_label: Some("Liste pré-remplie"),
                            #[track(self.create_group_list_params().3 != gl_prefilled_check.is_active())]
                            #[block_signal(gl_prefilled_toggled)]
                            set_active: self.create_group_list_params().3,
                            connect_toggled[sender] => move |cb| {
                                sender.input(FallbackRowInput::CreateGroupListPrefilledToggled(
                                    cb.is_active(),
                                ));
                            } @gl_prefilled_toggled,
                        },
                    },
                },
            },
        }
    }

    fn init_model(data: Self::Init, index: &DynamicIndex, sender: FactorySender<Self>) -> Self {
        let input_rows = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                InputPickerOutput::Changed(idx, val) => FallbackRowInput::InputChanged(idx, val),
                InputPickerOutput::Remove(idx) => FallbackRowInput::InputRemoved(idx),
            });

        let translate_rows = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                TranslateEntryOutput::Changed(idx, k, v) => {
                    FallbackRowInput::TranslateEntryChanged(idx, k, v)
                }
                TranslateEntryOutput::Remove(idx) => FallbackRowInput::TranslateEntryRemoved(idx),
            });

        let available_kinds = FunctionKind::for_base_type(data.base_type);

        let mut model = Self {
            index: index.clone(),
            base_type: data.base_type,
            section: data.section,
            call: data.call,
            available_vars: data.available_vars,
            sheet: data.sheet,
            can_move_up: data.can_move_up,
            can_move_down: data.can_move_down,
            can_remove: data.can_remove,
            available_kinds,
            kinds_model_dirty: true,
            input_rows,
            translate_rows,
        };
        model.sync_input_rows();
        model.sync_translate_rows();
        model
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let inputs_box = self.input_rows.widget();
        let translate_box = self.translate_rows.widget();
        let widgets = view_output!();
        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        self.kinds_model_dirty = false;

        match msg {
            FallbackRowInput::Update(data) => {
                if data.base_type != self.base_type {
                    self.base_type = data.base_type;
                    self.available_kinds = FunctionKind::for_base_type(self.base_type);
                    self.kinds_model_dirty = true;
                }
                self.section = data.section;
                self.call = data.call;
                self.available_vars = data.available_vars;
                self.sheet = data.sheet;
                self.can_move_up = data.can_move_up;
                self.can_move_down = data.can_move_down;
                self.can_remove = data.can_remove;
                self.sync_input_rows();
                self.sync_translate_rows();
            }
            FallbackRowInput::KindSelected(idx) => {
                let Some(&new_kind) = self.available_kinds.get(idx as usize) else {
                    return;
                };
                if new_kind == self.call.kind() {
                    return;
                }
                self.call = catalog::default_function_call(
                    new_kind,
                    self.base_type,
                    self.section,
                    &self.available_vars,
                    &self.sheet,
                );
                self.sync_input_rows();
                self.sync_translate_rows();
                self.emit_changed(&sender);
            }
            FallbackRowInput::MoveUp => {
                sender
                    .output_sender()
                    .send(FallbackRowOutput::MoveUp(self.index.current_index()))
                    .unwrap();
            }
            FallbackRowInput::MoveDown => {
                sender
                    .output_sender()
                    .send(FallbackRowOutput::MoveDown(self.index.current_index()))
                    .unwrap();
            }
            FallbackRowInput::Remove => {
                sender
                    .output_sender()
                    .send(FallbackRowOutput::Remove(self.index.current_index()))
                    .unwrap();
            }
            FallbackRowInput::InputChanged(input_idx, new_val) => {
                let mut slots = self.call.inputs_mut();
                if let Some(slot) = slots.get_mut(input_idx)
                    && **slot != new_val
                {
                    **slot = new_val;
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::InputRemoved(input_idx) => {
                if let FunctionCall::CombineToList { items, .. } = &mut self.call
                    && items.len() > 1
                    && input_idx < items.len()
                {
                    items.remove(input_idx);
                    self.sync_input_rows();
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::AddCombineItem => {
                if let FunctionCall::CombineToList { base_type, items } = &mut self.call {
                    items.push(catalog::default_input_for(
                        *base_type,
                        self.section,
                        &self.available_vars,
                        &self.sheet,
                    ));
                    self.sync_input_rows();
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::CaseSensitiveToggled(val) => {
                let changed = match &mut self.call {
                    FunctionCall::Translate { case_sensitive, .. }
                    | FunctionCall::LookupStudent { case_sensitive, .. }
                    | FunctionCall::LookupSubject { case_sensitive, .. }
                    | FunctionCall::LookupTeacher { case_sensitive, .. }
                    | FunctionCall::LookupIncompat { case_sensitive, .. }
                    | FunctionCall::LookupGroupList { case_sensitive, .. }
                    | FunctionCall::LookupWeekPattern { case_sensitive, .. }
                        if *case_sensitive != val =>
                    {
                        *case_sensitive = val;
                        true
                    }
                    _ => false,
                };
                if changed {
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::SplitFullNamePartSelected(idx) => {
                if let Some(&new_part) = NamePart::ALL.get(idx as usize)
                    && let FunctionCall::SplitFullName { part, .. } = &mut self.call
                    && *part != new_part
                {
                    *part = new_part;
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::SplitFullNameModeSelected(idx) => {
                if let Some(&new_mode) = FullNameSplitMode::ALL.get(idx as usize)
                    && let FunctionCall::SplitFullName { mode, .. } = &mut self.call
                    && *mode != new_mode
                {
                    *mode = new_mode;
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::SplitFullNameSeparatorChanged(sep) => {
                if let FunctionCall::SplitFullName { separator, .. } = &mut self.call
                    && *separator != sep
                {
                    *separator = sep;
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::SplitTextSeparatorChanged(sep) => {
                if let FunctionCall::SplitText { separator, .. } = &mut self.call
                    && *separator != sep
                {
                    *separator = sep;
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::SplitTextTrimToggled(val) => {
                if let FunctionCall::SplitText { trim, .. } = &mut self.call
                    && *trim != val
                {
                    *trim = val;
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::TranslateEntryChanged(entry_idx, key, val) => {
                if let FunctionCall::Translate { entries, .. } = &mut self.call
                    && let Some(slot) = entries.get_mut(entry_idx)
                    && (slot.0 != key || slot.1 != val)
                {
                    *slot = (key, val);
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::TranslateEntryRemoved(entry_idx) => {
                if let FunctionCall::Translate { entries, .. } = &mut self.call
                    && entry_idx < entries.len()
                {
                    entries.remove(entry_idx);
                    self.sync_translate_rows();
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::AddTranslateEntry => {
                if let FunctionCall::Translate {
                    output_type,
                    entries,
                    ..
                } = &mut self.call
                {
                    entries.push((String::new(), ConstantValue::default_for(*output_type)));
                    self.sync_translate_rows();
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::CreateSubjectInterrogationToggled(val) => {
                if let FunctionCall::CreateSubject {
                    with_interrogation, ..
                } = &mut self.call
                    && *with_interrogation != val
                {
                    *with_interrogation = val;
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::CreateSlotExtraInfoChanged(info) => {
                if let FunctionCall::CreateSlot {
                    default_extra_info, ..
                } = &mut self.call
                    && *default_extra_info != info
                {
                    *default_extra_info = info;
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::CreateSlotCostChanged(cost) => {
                if let FunctionCall::CreateSlot { default_cost, .. } = &mut self.call
                    && *default_cost != cost
                {
                    *default_cost = cost;
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::CreateIncompatMinFreeSlotsChanged(n) => {
                if let FunctionCall::CreateIncompat {
                    default_minimum_free_slots,
                    ..
                } = &mut self.call
                    && *default_minimum_free_slots != n
                {
                    *default_minimum_free_slots = n;
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::CreateGroupListMinChanged(n) => {
                if let FunctionCall::CreateGroupList {
                    students_per_group_min,
                    ..
                } = &mut self.call
                    && *students_per_group_min != n
                {
                    *students_per_group_min = n;
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::CreateGroupListMaxChanged(n) => {
                if let FunctionCall::CreateGroupList {
                    students_per_group_max,
                    ..
                } = &mut self.call
                    && *students_per_group_max != n
                {
                    *students_per_group_max = n;
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::CreateGroupListCountChanged(n) => {
                if let FunctionCall::CreateGroupList { group_count, .. } = &mut self.call
                    && *group_count != n
                {
                    *group_count = n;
                    self.emit_changed(&sender);
                }
            }
            FallbackRowInput::CreateGroupListPrefilledToggled(val) => {
                if let FunctionCall::CreateGroupList { prefilled, .. } = &mut self.call
                    && *prefilled != val
                {
                    *prefilled = val;
                    self.emit_changed(&sender);
                }
            }
        }
    }
}

// ============================================================================
// VariableDialog (SimpleComponent, modal adw::Window)
// ============================================================================

pub struct VariableDialog {
    hidden: bool,
    move_front: bool,
    focus_name: bool,
    is_new: bool,

    section: Section,
    var_id: VarId,
    name: String,
    base_type: BaseType,
    fallbacks: Vec<FunctionCall>,

    available_vars: Vec<VarInfo>,
    var_types: BTreeMap<VarId, ValueType>,
    sheet: Arc<Sheet>,

    fallback_rows: FactoryVecDeque<FallbackRow>,
}

#[derive(Debug)]
pub enum VariableDialogInput {
    Show {
        section: Section,
        step: VariableStep,
        is_new: bool,
        available_vars: Vec<VarInfo>,
        sheet: Arc<Sheet>,
    },
    Cancel,
    Accept,

    NameChanged(String),
    BaseTypeSelected(u32),
    AddFallback,
    FallbackChanged(usize, FunctionCall),
    FallbackMoveUp(usize),
    FallbackMoveDown(usize),
    FallbackRemove(usize),
}

#[derive(Debug)]
pub enum VariableDialogOutput {
    Accepted(VariableStep),
    PresentParent,
}

impl VariableDialog {
    fn base_types_model() -> gtk::StringList {
        let labels: Vec<&str> = BaseType::ALL
            .iter()
            .map(|bt| catalog::base_type_name(*bt))
            .collect();
        gtk::StringList::new(&labels)
    }

    fn selected_base_type_index(&self) -> u32 {
        BaseType::ALL
            .iter()
            .position(|bt| *bt == self.base_type)
            .map(|i| i as u32)
            .unwrap_or(0)
    }

    fn window_title(&self) -> &'static str {
        if self.is_new {
            "Nouvelle variable"
        } else {
            "Modifier la variable"
        }
    }

    fn can_accept(&self) -> bool {
        !self.name.trim().is_empty() && !self.fallbacks.is_empty()
    }

    fn current_step(&self) -> VariableStep {
        VariableStep {
            id: self.var_id,
            name: Some(self.name.clone()),
            base_type: self.base_type,
            fallbacks: self.fallbacks.clone(),
        }
    }

    fn inferred_value_type(&self) -> ValueType {
        self.current_step().infer_value_type(&self.var_types)
    }

    fn inferred_badge_text(&self) -> String {
        catalog::format_type_badge(self.inferred_value_type())
    }

    fn inferred_badge_tooltip(&self) -> String {
        catalog::type_badge_tooltip(self.inferred_value_type())
    }

    fn inferred_badge_css_classes(&self) -> [&'static str; 2] {
        match self.inferred_value_type() {
            ValueType::Option(_) => ["caption", "accent"],
            ValueType::List(_) => ["caption", "warning"],
        }
    }

    fn sync_fallback_rows(&mut self) {
        let len = self.fallbacks.len();
        let items: Vec<FallbackRowData> = self
            .fallbacks
            .iter()
            .enumerate()
            .map(|(i, call)| FallbackRowData {
                base_type: self.base_type,
                section: self.section,
                call: call.clone(),
                available_vars: self.available_vars.clone(),
                sheet: Arc::clone(&self.sheet),
                can_move_up: i > 0,
                can_move_down: i + 1 < len,
                can_remove: len > 1,
            })
            .collect();

        crate::tools::factories::update_vec_deque(
            &mut self.fallback_rows,
            items.into_iter(),
            FallbackRowInput::Update,
        );
    }

    fn next_fallback_kind(&self) -> FunctionKind {
        let kinds = FunctionKind::for_base_type(self.base_type);
        let last_kind = self.fallbacks.last().map(|f| f.kind());
        if let Some(last) = last_kind
            && let Some(next) = kinds.iter().copied().find(|k| *k != last)
        {
            return next;
        }
        kinds[0]
    }
}

#[relm4::component(pub)]
impl SimpleComponent for VariableDialog {
    type Init = ();
    type Input = VariableDialogInput;
    type Output = VariableDialogOutput;

    view! {
        #[root]
        root_window = adw::Window {
            set_modal: true,
            set_resizable: true,
            set_default_size: (740, 600),
            #[watch]
            set_visible: !model.hidden,
            #[watch]
            set_title: Some(model.window_title()),
            connect_close_request[sender] => move |_| {
                sender.input(VariableDialogInput::Cancel);
                gtk::glib::Propagation::Stop
            },

            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => VariableDialogInput::Cancel,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Valider",
                        add_css_class: "suggested-action",
                        #[watch]
                        set_sensitive: model.can_accept(),
                        connect_clicked => VariableDialogInput::Accept,
                    },
                },

                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 12,
                    set_margin_all: 16,
                    set_hexpand: true,
                    set_vexpand: true,

                    // Top bar: Name, BaseType, live inferred type badge
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 10,
                        set_valign: gtk::Align::Center,

                        gtk::Label {
                            set_label: "Nom :",
                        },
                        #[name(name_entry)]
                        gtk::Entry {
                            set_hexpand: true,
                            set_placeholder_text: Some("ex. eleve, matieres, p1"),
                            #[track(model.name.as_str() != name_entry.text().as_str())]
                            #[block_signal(name_changed)]
                            set_text: &model.name,
                            connect_changed[sender] => move |entry| {
                                sender.input(VariableDialogInput::NameChanged(entry.text().into()));
                            } @name_changed,
                        },

                        gtk::Label {
                            set_label: "Type :",
                        },
                        #[name(base_type_dropdown)]
                        gtk::DropDown {
                            set_model: Some(&Self::base_types_model()),
                            #[track(model.selected_base_type_index() != base_type_dropdown.selected())]
                            #[block_signal(base_type_changed)]
                            set_selected: model.selected_base_type_index(),
                            connect_selected_notify[sender] => move |dd| {
                                let selected = dd.selected();
                                if selected != gtk::INVALID_LIST_POSITION {
                                    sender.input(VariableDialogInput::BaseTypeSelected(selected));
                                }
                            } @base_type_changed,
                        },

                        gtk::Box {
                            add_css_class: "card",
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_tooltip_text: Some(&model.inferred_badge_tooltip()),

                            gtk::Label {
                                set_margin_start: 8,
                                set_margin_end: 8,
                                set_margin_top: 4,
                                set_margin_bottom: 4,
                                #[watch]
                                set_label: &model.inferred_badge_text(),
                                #[watch]
                                set_css_classes: &model.inferred_badge_css_classes(),
                            },
                        },
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_xalign: 0.0,
                        set_wrap: true,
                        set_label: "Chaîne de replis : les fonctions sont essayées dans l'ordre jusqu'à obtenir une valeur (ex. rechercher puis créer).",
                    },

                    #[name(scrolled_window)]
                    gtk::ScrolledWindow {
                        set_hexpand: true,
                        set_vexpand: true,
                        set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 10,
                            set_margin_bottom: 4,

                            #[local_ref]
                            fallbacks_box -> gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 10,
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,

                                gtk::Button {
                                    #[wrap(Some)]
                                    set_child = &adw::ButtonContent {
                                        set_icon_name: "list-add-symbolic",
                                        set_label: "Ajouter un repli",
                                    },
                                    connect_clicked => VariableDialogInput::AddFallback,
                                },
                            },
                        },
                    },
                },
            },
        }
    }

    fn init(
        _init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let fallback_rows = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                FallbackRowOutput::Changed(idx, call) => {
                    VariableDialogInput::FallbackChanged(idx, call)
                }
                FallbackRowOutput::MoveUp(idx) => VariableDialogInput::FallbackMoveUp(idx),
                FallbackRowOutput::MoveDown(idx) => VariableDialogInput::FallbackMoveDown(idx),
                FallbackRowOutput::Remove(idx) => VariableDialogInput::FallbackRemove(idx),
            });

        let empty_sheet = Arc::new(Sheet::new(Vec::new(), Vec::new()).expect("empty sheet valid"));

        let model = VariableDialog {
            hidden: true,
            move_front: false,
            focus_name: false,
            is_new: true,
            section: Section::PerRow,
            var_id: VarId::new(1),
            name: String::new(),
            base_type: BaseType::Scalar(ScalarType::Text),
            fallbacks: Vec::new(),
            available_vars: Vec::new(),
            var_types: BTreeMap::new(),
            sheet: empty_sheet,
            fallback_rows,
        };

        let fallbacks_box = model.fallback_rows.widget();
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        self.focus_name = false;

        match msg {
            VariableDialogInput::Show {
                section,
                step,
                is_new,
                available_vars,
                sheet,
            } => {
                self.hidden = false;
                self.move_front = true;
                self.focus_name = true;
                self.is_new = is_new;
                self.section = section;
                self.var_id = step.id;
                self.name = step.name.unwrap_or_default();
                self.base_type = step.base_type;
                self.var_types = available_vars
                    .iter()
                    .map(|v| (v.id, v.value_type))
                    .collect();
                self.available_vars = available_vars;
                self.sheet = sheet;
                self.fallbacks = if step.fallbacks.is_empty() {
                    let default_kind = FunctionKind::for_base_type(self.base_type)[0];
                    vec![catalog::default_function_call(
                        default_kind,
                        self.base_type,
                        self.section,
                        &self.available_vars,
                        &self.sheet,
                    )]
                } else {
                    let mut fallbacks = step.fallbacks;
                    for call in &mut fallbacks {
                        catalog::resolve_unset_function_inputs(
                            call,
                            self.section,
                            &self.available_vars,
                            &self.sheet,
                        );
                    }
                    fallbacks
                };
                self.fallback_rows.guard().clear();
                self.sync_fallback_rows();
            }
            VariableDialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(VariableDialogOutput::PresentParent).unwrap();
                }
            }
            VariableDialogInput::Accept => {
                if !self.hidden && self.can_accept() {
                    let step = self.current_step();
                    self.hidden = true;
                    sender.output(VariableDialogOutput::PresentParent).unwrap();
                    sender.output(VariableDialogOutput::Accepted(step)).unwrap();
                }
            }
            VariableDialogInput::NameChanged(name) => {
                self.name = name;
            }
            VariableDialogInput::BaseTypeSelected(idx) => {
                let Some(&new_type) = BaseType::ALL.get(idx as usize) else {
                    return;
                };
                if new_type == self.base_type {
                    return;
                }
                self.base_type = new_type;
                let default_kind = FunctionKind::for_base_type(self.base_type)[0];
                self.fallbacks = vec![catalog::default_function_call(
                    default_kind,
                    self.base_type,
                    self.section,
                    &self.available_vars,
                    &self.sheet,
                )];
                self.sync_fallback_rows();
            }
            VariableDialogInput::AddFallback => {
                let kind = self.next_fallback_kind();
                self.fallbacks.push(catalog::default_function_call(
                    kind,
                    self.base_type,
                    self.section,
                    &self.available_vars,
                    &self.sheet,
                ));
                self.sync_fallback_rows();
            }
            // Deliberately does NOT push `Update` back into `FallbackRow` so we
            // avoid update bounce loops while keeping the live type badge fresh.
            VariableDialogInput::FallbackChanged(idx, call) => {
                if let Some(slot) = self.fallbacks.get_mut(idx) {
                    *slot = call;
                }
            }
            VariableDialogInput::FallbackMoveUp(idx) => {
                if idx > 0 && idx < self.fallbacks.len() {
                    self.fallbacks.swap(idx - 1, idx);
                    self.sync_fallback_rows();
                }
            }
            VariableDialogInput::FallbackMoveDown(idx) => {
                if idx + 1 < self.fallbacks.len() {
                    self.fallbacks.swap(idx, idx + 1);
                    self.sync_fallback_rows();
                }
            }
            VariableDialogInput::FallbackRemove(idx) => {
                if self.fallbacks.len() > 1 && idx < self.fallbacks.len() {
                    self.fallbacks.remove(idx);
                    self.sync_fallback_rows();
                }
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
        if self.focus_name {
            widgets.scrolled_window.vadjustment().set_value(0.0);
            widgets.name_entry.grab_focus();
        }
    }
}
