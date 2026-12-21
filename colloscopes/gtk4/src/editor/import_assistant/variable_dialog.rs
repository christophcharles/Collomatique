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
    BaseType, ConstantValue, FullNameSplitMode, FunctionCall, FunctionKind, LiveColumn, NamePart,
    PlanColId, ScalarType, Section, Step, ValueInput, ValueType, VarId, VarInfo, VariableStep,
};

// ============================================================================
// Pure helpers
// ============================================================================

fn format_french_var_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [only] => format!("« {only} »"),
        [first, second] => format!("« {first} » et « {second} »"),
        [head @ .., last] => {
            let joined = head
                .iter()
                .map(|n| format!("« {n} »"))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{joined} et « {last} »")
        }
    }
}

/// Produces a clear French explanation of the active evaluation semantics of a
/// [`VariableStep`] (single optional value, Cartesian iteration over list
/// variable(s), list producer chain, or mixed list + scalar promotion).
fn describe_variable_semantics(
    step: &VariableStep,
    available_vars: &[VarInfo],
    var_types: &BTreeMap<VarId, ValueType>,
) -> String {
    match step.infer_value_type(var_types) {
        ValueType::Option(_) => String::from(
            "Valeur unique : les fonctions sont essayées dans l'ordre jusqu'à obtenir une valeur.",
        ),
        ValueType::List(_) => {
            let domain = Step::Variable(step.clone()).list_domain(var_types);
            let any_list_producer = step.fallbacks.iter().any(|f| f.is_list_producer());
            let all_list_producers =
                !step.fallbacks.is_empty() && step.fallbacks.iter().all(|f| f.is_list_producer());

            let domain_names: Vec<String> = domain
                .iter()
                .map(|id| {
                    available_vars
                        .iter()
                        .find(|v| v.id == *id)
                        .map(|v| {
                            let trimmed = v.name.trim();
                            if trimmed.is_empty() {
                                format!("var#{}", id.get())
                            } else {
                                trimmed.to_owned()
                            }
                        })
                        .unwrap_or_else(|| format!("var#{}", id.get()))
                })
                .collect();

            let domain_phrase = match domain_names.as_slice() {
                [only] => format!("chaque élément de « {only} »"),
                _ => format!(
                    "chaque combinaison de {}",
                    format_french_var_list(&domain_names)
                ),
            };

            if !any_list_producer {
                match domain_names.as_slice() {
                    [only] => format!(
                        "Liste : la chaîne de replis est appliquée à chaque élément de « {only} »."
                    ),
                    _ => format!(
                        "Liste : la chaîne de replis est appliquée au produit cartésien de {}.",
                        format_french_var_list(&domain_names)
                    ),
                }
            } else if all_list_producers {
                if domain_names.is_empty() {
                    String::from(
                        "Liste : les fonctions sont essayées dans l'ordre jusqu'à obtenir une liste non vide.",
                    )
                } else {
                    format!(
                        "Liste : pour {domain_phrase}, les fonctions sont essayées jusqu'à obtenir une liste non vide, puis les résultats sont rassemblés."
                    )
                }
            } else if domain_names.is_empty() {
                String::from(
                    "Liste : les fonctions sont essayées dans l'ordre jusqu'à obtenir une liste non vide. Les fonctions renvoyant une valeur unique sont promues en liste à 1 élément.",
                )
            } else {
                format!(
                    "Liste : pour {domain_phrase}, les fonctions sont essayées jusqu'à obtenir une liste non vide (les fonctions renvoyant une valeur unique sont promues en liste à 1 élément), puis les résultats sont rassemblés."
                )
            }
        }
    }
}

/// Returns whether the anonymous (side-effect-only) checkbox should be
/// interactive given the current name, checked state, and fallback chain.
///
/// The checkbox can only be checked when the name is empty and at least one
/// fallback has a side effect; once checked, it always remains interactive so
/// the user can uncheck it.
fn can_toggle_anonymous(name: &str, anonymous: bool, fallbacks: &[FunctionCall]) -> bool {
    anonymous || (name.trim().is_empty() && fallbacks.iter().any(|f| f.has_side_effect()))
}

/// Returns whether the anonymous (side-effect-only) checkbox should remain
/// checked given the current name and fallback chain.
fn should_keep_anonymous(name: &str, anonymous: bool, fallbacks: &[FunctionCall]) -> bool {
    anonymous && name.trim().is_empty() && fallbacks.iter().any(|f| f.has_side_effect())
}

/// Explains why the "Valider" button is disabled, or returns `None` when the
/// dialog can be accepted.
fn accept_disabled_reason_for(
    name: &str,
    anonymous: bool,
    fallbacks: &[FunctionCall],
) -> Option<&'static str> {
    if fallbacks.is_empty() {
        return Some("Ajoutez au moins une fonction.");
    }
    let has_side_effect = fallbacks.iter().any(|f| f.has_side_effect());
    if anonymous && !has_side_effect {
        return Some(
            "Aucune fonction de la chaîne ne modifie le document : donnez un nom à la variable ou ajoutez une fonction de création.",
        );
    }
    if !anonymous && name.trim().is_empty() {
        return if has_side_effect {
            Some("Saisissez un nom de variable ou cochez « Ne pas stocker le résultat ».")
        } else {
            Some("Saisissez un nom de variable pour valider.")
        };
    }
    None
}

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
    columns: Arc<BTreeMap<PlanColId, LiveColumn>>,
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
    columns: Arc<BTreeMap<PlanColId, LiveColumn>>,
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

    fn return_shape_badge_text(&self) -> String {
        let shape = if self.call.is_list_producer() {
            ValueType::List(self.base_type)
        } else {
            ValueType::Option(self.base_type)
        };
        catalog::format_type_badge(shape)
    }

    fn return_shape_badge_tooltip(&self) -> &'static str {
        if self.call.is_list_producer() {
            "Cette fonction produit une liste."
        } else {
            "Cette fonction produit une valeur unique (ou vide)."
        }
    }

    fn return_shape_badge_css_classes(&self) -> [&'static str; 2] {
        if self.call.is_list_producer() {
            ["caption", "warning"]
        } else {
            ["caption", "dimmed"]
        }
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
                    columns: Arc::clone(&self.columns),
                    removable: is_combine,
                    can_remove,
                    allow_list_vars: true,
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

                    // Compact per-fallback return shape badge (?T / [T])
                    gtk::Box {
                        add_css_class: "card",
                        set_valign: gtk::Align::Center,
                        #[watch]
                        set_tooltip_text: Some(self.return_shape_badge_tooltip()),

                        gtk::Label {
                            set_margin_start: 6,
                            set_margin_end: 6,
                            set_margin_top: 2,
                            set_margin_bottom: 2,
                            #[watch]
                            set_label: &self.return_shape_badge_text(),
                            #[watch]
                            set_css_classes: &self.return_shape_badge_css_classes(),
                        },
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
            columns: data.columns,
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
                self.columns = data.columns;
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
                    &self.columns,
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
                    catalog::resolve_unset_function_inputs(
                        &mut self.call,
                        self.section,
                        &self.available_vars,
                        &self.sheet,
                        &self.columns,
                    );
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
                        &self.columns,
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
    anonymous: bool,
    base_type: BaseType,
    fallbacks: Vec<FunctionCall>,

    available_vars: Vec<VarInfo>,
    existing_var_names: Vec<String>,
    var_types: BTreeMap<VarId, ValueType>,
    sheet: Arc<Sheet>,
    columns: Arc<BTreeMap<PlanColId, LiveColumn>>,

    fallback_rows: FactoryVecDeque<FallbackRow>,
}

#[derive(Debug)]
pub enum VariableDialogInput {
    Show {
        section: Section,
        step: VariableStep,
        is_new: bool,
        available_vars: Vec<VarInfo>,
        existing_var_names: Vec<String>,
        sheet: Arc<Sheet>,
        columns: Arc<BTreeMap<PlanColId, LiveColumn>>,
    },
    Cancel,
    Accept,

    NameChanged(String),
    AnonymousToggled(bool),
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

    fn has_side_effect(&self) -> bool {
        self.fallbacks.iter().any(|f| f.has_side_effect())
    }

    fn can_toggle_anonymous(&self) -> bool {
        can_toggle_anonymous(&self.name, self.anonymous, &self.fallbacks)
    }

    fn enforce_anonymous_invariant(&mut self) {
        self.anonymous = should_keep_anonymous(&self.name, self.anonymous, &self.fallbacks);
    }

    fn anonymous_checkbox_tooltip(&self) -> &'static str {
        if !self.has_side_effect() {
            "Impossible d'ignorer le résultat : aucune fonction de la chaîne ne modifie le document."
        } else if !self.anonymous && !self.name.trim().is_empty() {
            "Effacez le nom de la variable pour pouvoir ignorer le résultat."
        } else {
            "Exécute la chaîne pour ses effets de bord (création d'entités) sans créer de variable."
        }
    }

    fn accept_disabled_reason(&self) -> Option<&'static str> {
        accept_disabled_reason_for(&self.name, self.anonymous, &self.fallbacks)
    }

    fn can_accept(&self) -> bool {
        self.accept_disabled_reason().is_none()
    }

    fn is_duplicate_name(&self) -> bool {
        if self.anonymous {
            return false;
        }
        let trimmed = self.name.trim();
        !trimmed.is_empty() && self.existing_var_names.iter().any(|n| n == trimmed)
    }

    fn current_step(&self) -> VariableStep {
        VariableStep {
            id: self.var_id,
            name: if self.anonymous {
                None
            } else {
                Some(self.name.clone())
            },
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

    fn inferred_semantics_text(&self) -> String {
        describe_variable_semantics(&self.current_step(), &self.available_vars, &self.var_types)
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
                columns: Arc::clone(&self.columns),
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
            add_controller = gtk::EventControllerKey {
                connect_key_pressed[sender] => move |_, key, _, _| {
                    if key == gtk::gdk::Key::Escape {
                        sender.input(VariableDialogInput::Cancel);
                        gtk::glib::Propagation::Stop
                    } else {
                        gtk::glib::Propagation::Proceed
                    }
                }
            },

            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        #[watch]
                        set_title: model.window_title(),
                    },
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => VariableDialogInput::Cancel,
                    },
                    pack_end = &gtk::Box {
                        #[watch]
                        set_tooltip_text: model.accept_disabled_reason(),

                        gtk::Button {
                            set_label: "Valider",
                            add_css_class: "suggested-action",
                            #[watch]
                            set_sensitive: model.can_accept(),
                            connect_clicked => VariableDialogInput::Accept,
                        },
                    },
                },

                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 12,
                    set_margin_all: 16,
                    set_hexpand: true,
                    set_vexpand: true,

                    // Top bar: Name and BaseType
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
                            #[watch]
                            set_sensitive: !model.anonymous,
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
                    },

                    // Inline duplicate-name hint
                    gtk::Label {
                        add_css_class: "warning",
                        add_css_class: "caption",
                        set_xalign: 0.0,
                        set_wrap: true,
                        set_label: "Une autre variable porte déjà ce nom.",
                        #[watch]
                        set_visible: model.is_duplicate_name(),
                    },

                    // Side-effect-only anonymous checkbox (wrapped in Box so tooltip works when insensitive)
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_halign: gtk::Align::Start,
                        #[watch]
                        set_tooltip_text: Some(model.anonymous_checkbox_tooltip()),

                        #[name(anonymous_check)]
                        gtk::CheckButton {
                            set_label: Some(
                                "Ne pas stocker le résultat dans une variable (effets de bord uniquement)",
                            ),
                            #[watch]
                            set_sensitive: model.can_toggle_anonymous(),
                            #[track(model.anonymous != anonymous_check.is_active())]
                            #[block_signal(anonymous_toggled)]
                            set_active: model.anonymous,
                            connect_toggled[sender] => move |cb| {
                                sender.input(VariableDialogInput::AnonymousToggled(cb.is_active()));
                            } @anonymous_toggled,
                        },
                    },

                    // Dedicated inferred-type explanation line
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 8,
                        set_valign: gtk::Align::Center,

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

                        gtk::Label {
                            add_css_class: "dimmed",
                            add_css_class: "caption",
                            set_hexpand: true,
                            set_xalign: 0.0,
                            set_wrap: true,
                            #[watch]
                            set_label: &model.inferred_semantics_text(),
                        },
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
            anonymous: false,
            base_type: BaseType::Scalar(ScalarType::Text),
            fallbacks: Vec::new(),
            available_vars: Vec::new(),
            existing_var_names: Vec::new(),
            var_types: BTreeMap::new(),
            sheet: empty_sheet,
            columns: Arc::new(BTreeMap::new()),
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
                existing_var_names,
                sheet,
                columns,
            } => {
                self.hidden = false;
                self.move_front = true;
                self.focus_name = true;
                self.is_new = is_new;
                self.section = section;
                self.var_id = step.id;
                self.anonymous = step.name.is_none();
                self.name = step.name.unwrap_or_default();
                self.base_type = step.base_type;
                self.var_types = available_vars
                    .iter()
                    .map(|v| (v.id, v.value_type))
                    .collect();
                self.available_vars = available_vars;
                self.existing_var_names = existing_var_names;
                self.sheet = sheet;
                self.columns = columns;
                self.fallbacks = if step.fallbacks.is_empty() {
                    let default_kind = FunctionKind::for_base_type(self.base_type)[0];
                    vec![catalog::default_function_call(
                        default_kind,
                        self.base_type,
                        self.section,
                        &self.available_vars,
                        &self.sheet,
                        &self.columns,
                    )]
                } else {
                    let mut fallbacks = step.fallbacks;
                    for call in &mut fallbacks {
                        catalog::resolve_unset_function_inputs(
                            call,
                            self.section,
                            &self.available_vars,
                            &self.sheet,
                            &self.columns,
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
            VariableDialogInput::AnonymousToggled(active) => {
                self.anonymous = should_keep_anonymous(&self.name, active, &self.fallbacks);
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
                    &self.columns,
                )];
                self.enforce_anonymous_invariant();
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
                    &self.columns,
                ));
                self.enforce_anonymous_invariant();
                self.sync_fallback_rows();
            }
            // Deliberately does NOT push `Update` back into `FallbackRow` so we
            // avoid update bounce loops while keeping the live type badge fresh.
            VariableDialogInput::FallbackChanged(idx, call) => {
                if let Some(slot) = self.fallbacks.get_mut(idx) {
                    *slot = call;
                    self.enforce_anonymous_invariant();
                }
            }
            VariableDialogInput::FallbackMoveUp(idx) => {
                if idx > 0 && idx < self.fallbacks.len() {
                    self.fallbacks.swap(idx - 1, idx);
                    for call in &mut self.fallbacks {
                        catalog::resolve_unset_function_inputs(
                            call,
                            self.section,
                            &self.available_vars,
                            &self.sheet,
                            &self.columns,
                        );
                    }
                    self.sync_fallback_rows();
                }
            }
            VariableDialogInput::FallbackMoveDown(idx) => {
                if idx + 1 < self.fallbacks.len() {
                    self.fallbacks.swap(idx, idx + 1);
                    for call in &mut self.fallbacks {
                        catalog::resolve_unset_function_inputs(
                            call,
                            self.section,
                            &self.available_vars,
                            &self.sheet,
                            &self.columns,
                        );
                    }
                    self.sync_fallback_rows();
                }
            }
            VariableDialogInput::FallbackRemove(idx) => {
                if self.fallbacks.len() > 1 && idx < self.fallbacks.len() {
                    self.fallbacks.remove(idx);
                    self.enforce_anonymous_invariant();
                    for call in &mut self.fallbacks {
                        catalog::resolve_unset_function_inputs(
                            call,
                            self.section,
                            &self.available_vars,
                            &self.sheet,
                            &self.columns,
                        );
                    }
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
            if !self.anonymous {
                widgets.name_entry.grab_focus();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::import_assistant::model::EntityType;

    fn var_info(id: u64, name: &str, value_type: ValueType) -> VarInfo {
        VarInfo {
            id: VarId::new(id),
            name: String::from(name),
            value_type,
            section: Section::PerRow,
            step_index: 0,
        }
    }

    fn var_types_from(vars: &[VarInfo]) -> BTreeMap<VarId, ValueType> {
        vars.iter().map(|v| (v.id, v.value_type)).collect()
    }

    #[test]
    fn describe_semantics_option() {
        let step = VariableStep {
            id: VarId::new(1),
            name: Some(String::from("p1")),
            base_type: BaseType::Entity(EntityType::Period),
            fallbacks: vec![
                FunctionCall::LookupPeriod {
                    rank: ValueInput::Constant(ConstantValue::Int(1)),
                },
                FunctionCall::CreatePeriod {
                    week_count: ValueInput::Constant(ConstantValue::Int(10)),
                },
            ],
        };
        assert_eq!(
            describe_variable_semantics(&step, &[], &BTreeMap::new()),
            "Valeur unique : les fonctions sont essayées dans l'ordre jusqu'à obtenir une valeur."
        );
    }

    #[test]
    fn describe_semantics_list_cartesian_single_var() {
        let vars = vec![var_info(
            1,
            "noms_matieres",
            ValueType::List(BaseType::Scalar(ScalarType::Text)),
        )];
        let var_types = var_types_from(&vars);
        let step = VariableStep {
            id: VarId::new(2),
            name: Some(String::from("matieres")),
            base_type: BaseType::Entity(EntityType::Subject),
            fallbacks: vec![FunctionCall::LookupSubject {
                name: ValueInput::Variable(VarId::new(1)),
                case_sensitive: false,
            }],
        };
        assert_eq!(
            describe_variable_semantics(&step, &vars, &var_types),
            "Liste : la chaîne de replis est appliquée à chaque élément de « noms_matieres »."
        );
    }

    #[test]
    fn describe_semantics_list_cartesian_multiple_vars() {
        let vars = vec![
            var_info(
                1,
                "prenoms",
                ValueType::List(BaseType::Scalar(ScalarType::Text)),
            ),
            var_info(
                2,
                "noms",
                ValueType::List(BaseType::Scalar(ScalarType::Text)),
            ),
        ];
        let var_types = var_types_from(&vars);
        let step = VariableStep {
            id: VarId::new(3),
            name: Some(String::from("eleves")),
            base_type: BaseType::Entity(EntityType::Student),
            fallbacks: vec![FunctionCall::LookupStudent {
                firstname: ValueInput::Variable(VarId::new(1)),
                surname: ValueInput::Variable(VarId::new(2)),
                case_sensitive: false,
            }],
        };
        assert_eq!(
            describe_variable_semantics(&step, &vars, &var_types),
            "Liste : la chaîne de replis est appliquée au produit cartésien de « prenoms » et « noms »."
        );
    }

    #[test]
    fn describe_semantics_list_pure_producer_without_and_with_domain() {
        let step_no_domain = VariableStep {
            id: VarId::new(1),
            name: Some(String::from("tags")),
            base_type: BaseType::Scalar(ScalarType::Text),
            fallbacks: vec![FunctionCall::SplitText {
                input: ValueInput::column(PlanColId::new(1)),
                separator: String::from(","),
                trim: true,
            }],
        };
        assert_eq!(
            describe_variable_semantics(&step_no_domain, &[], &BTreeMap::new()),
            "Liste : les fonctions sont essayées dans l'ordre jusqu'à obtenir une liste non vide."
        );

        let vars = vec![var_info(
            1,
            "lignes",
            ValueType::List(BaseType::Scalar(ScalarType::Text)),
        )];
        let var_types = var_types_from(&vars);
        let step_with_domain = VariableStep {
            id: VarId::new(2),
            name: Some(String::from("mots")),
            base_type: BaseType::Scalar(ScalarType::Text),
            fallbacks: vec![FunctionCall::SplitText {
                input: ValueInput::Variable(VarId::new(1)),
                separator: String::from(";"),
                trim: true,
            }],
        };
        assert_eq!(
            describe_variable_semantics(&step_with_domain, &vars, &var_types),
            "Liste : pour chaque élément de « lignes », les fonctions sont essayées jusqu'à obtenir une liste non vide, puis les résultats sont rassemblés."
        );
    }

    #[test]
    fn describe_semantics_list_mixed_without_and_with_domain() {
        let step_no_domain = VariableStep {
            id: VarId::new(1),
            name: Some(String::from("periodes")),
            base_type: BaseType::Entity(EntityType::Period),
            fallbacks: vec![
                FunctionCall::AllEntities {
                    entity_type: EntityType::Period,
                },
                FunctionCall::CreatePeriod {
                    week_count: ValueInput::Constant(ConstantValue::Int(12)),
                },
            ],
        };
        assert_eq!(
            describe_variable_semantics(&step_no_domain, &[], &BTreeMap::new()),
            "Liste : les fonctions sont essayées dans l'ordre jusqu'à obtenir une liste non vide. Les fonctions renvoyant une valeur unique sont promues en liste à 1 élément."
        );

        let vars = vec![var_info(
            1,
            "groupes",
            ValueType::List(BaseType::Scalar(ScalarType::Text)),
        )];
        let var_types = var_types_from(&vars);
        let step_with_domain = VariableStep {
            id: VarId::new(2),
            name: Some(String::from("tokens")),
            base_type: BaseType::Scalar(ScalarType::Text),
            fallbacks: vec![
                FunctionCall::SplitText {
                    input: ValueInput::Variable(VarId::new(1)),
                    separator: String::from(","),
                    trim: true,
                },
                FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::Constant(ConstantValue::Text(String::from("defaut"))),
                },
            ],
        };
        assert_eq!(
            describe_variable_semantics(&step_with_domain, &vars, &var_types),
            "Liste : pour chaque élément de « groupes », les fonctions sont essayées jusqu'à obtenir une liste non vide (les fonctions renvoyant une valeur unique sont promues en liste à 1 élément), puis les résultats sont rassemblés."
        );

        let multi_vars = vec![
            var_info(
                1,
                "groupes",
                ValueType::List(BaseType::Scalar(ScalarType::Text)),
            ),
            var_info(
                2,
                "defauts",
                ValueType::List(BaseType::Scalar(ScalarType::Text)),
            ),
        ];
        let multi_var_types = var_types_from(&multi_vars);
        let step_multi_domain = VariableStep {
            id: VarId::new(3),
            name: Some(String::from("tokens")),
            base_type: BaseType::Scalar(ScalarType::Text),
            fallbacks: vec![
                FunctionCall::SplitText {
                    input: ValueInput::Variable(VarId::new(1)),
                    separator: String::from(","),
                    trim: true,
                },
                FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::Variable(VarId::new(2)),
                },
            ],
        };
        assert_eq!(
            describe_variable_semantics(&step_multi_domain, &multi_vars, &multi_var_types),
            "Liste : pour chaque combinaison de « groupes » et « defauts », les fonctions sont essayées jusqu'à obtenir une liste non vide (les fonctions renvoyant une valeur unique sont promues en liste à 1 élément), puis les résultats sont rassemblés."
        );
    }

    #[test]
    fn accept_disabled_reason_covers_all_cases() {
        let lookup = FunctionCall::LookupPeriod {
            rank: ValueInput::Constant(ConstantValue::Int(1)),
        };
        let create = FunctionCall::CreatePeriod {
            week_count: ValueInput::Constant(ConstantValue::Int(10)),
        };

        assert_eq!(
            accept_disabled_reason_for("p1", false, &[]),
            Some("Ajoutez au moins une fonction.")
        );
        assert_eq!(
            accept_disabled_reason_for("", true, std::slice::from_ref(&lookup)),
            Some(
                "Aucune fonction de la chaîne ne modifie le document : donnez un nom à la variable ou ajoutez une fonction de création."
            )
        );
        assert_eq!(
            accept_disabled_reason_for("   ", false, std::slice::from_ref(&lookup)),
            Some("Saisissez un nom de variable pour valider.")
        );
        assert_eq!(
            accept_disabled_reason_for("", false, &[lookup.clone(), create.clone()]),
            Some("Saisissez un nom de variable ou cochez « Ne pas stocker le résultat ».")
        );
        assert_eq!(
            accept_disabled_reason_for("", true, &[lookup.clone(), create.clone()]),
            None
        );
        assert_eq!(accept_disabled_reason_for("p1", false, &[lookup]), None);
    }

    #[test]
    fn anonymous_checkbox_requires_empty_name_and_side_effect() {
        let lookup = FunctionCall::LookupPeriod {
            rank: ValueInput::Constant(ConstantValue::Int(1)),
        };
        let create = FunctionCall::CreatePeriod {
            week_count: ValueInput::Constant(ConstantValue::Int(10)),
        };

        // Can check only when name is empty (or whitespace) and a Create* is present.
        assert!(can_toggle_anonymous(
            "",
            false,
            &[lookup.clone(), create.clone()]
        ));
        assert!(can_toggle_anonymous(
            "   ",
            false,
            std::slice::from_ref(&create)
        ));
        assert!(!can_toggle_anonymous(
            "p1",
            false,
            &[lookup.clone(), create.clone()]
        ));
        assert!(!can_toggle_anonymous(
            "",
            false,
            std::slice::from_ref(&lookup)
        ));
        // Already checked stays interactive so the user can always uncheck it.
        assert!(can_toggle_anonymous(
            "",
            true,
            std::slice::from_ref(&lookup)
        ));

        assert!(should_keep_anonymous(
            "",
            true,
            &[lookup.clone(), create.clone()]
        ));
        assert!(!should_keep_anonymous(
            "p1",
            true,
            &[lookup.clone(), create.clone()]
        ));
        assert!(!should_keep_anonymous("", true, &[lookup]));
        assert!(!should_keep_anonymous("", false, &[create]));
        assert!(!should_keep_anonymous("", true, &[]));
    }
}
