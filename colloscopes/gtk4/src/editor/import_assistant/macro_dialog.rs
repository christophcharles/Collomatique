//! Modal dialog to create or edit a [`MacroStep`] (`EnsurePeriods` or `LookupOrCreate`).

use std::collections::BTreeMap;
use std::sync::Arc;

use collomatique_sheets::Sheet;
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, CheckButtonExt, EditableExt, EntryExt, GtkWindowExt,
    OrientableExt, WidgetExt,
};
use relm4::prelude::{
    ComponentParts, ComponentSender, FactoryVecDeque, RelmWidgetExt, SimpleComponent,
};
use relm4::{adw, gtk};

use super::catalog;
use super::input_picker::{InputPickerData, InputPickerInput, InputPickerOutput, InputPickerRow};
use super::model::{
    BaseType, FullNameSplitMode, LiveColumn, LookupOrCreateEntity, LookupOrCreateTarget, MacroKind,
    MacroStep, PersonNameInput, PlanColId, ScalarType, Section, Step, ValueInput, ValueType, VarId,
    VarInfo,
};

// ============================================================================
// Pure helpers (unit-tested without a GTK display server)
// ============================================================================

const PERSON_INPUT_MODE_LABELS: [&str; 2] =
    ["1 colonne (Nom complet)", "2 entrées (Prénom et Nom)"];

const UNFOLD_TOOLTIP: &str = "Remplacer cette macro dans le plan par les étapes élémentaires équivalentes afin de les personnaliser librement.";

/// Deduplicates `base` against `existing_names`, returning `base`, `base_2`, `base_3`, …
pub fn deduplicate_var_name(base: &str, existing_names: &[String]) -> String {
    if !existing_names.iter().any(|n| n == base) {
        return base.to_owned();
    }
    let mut n = 2u64;
    loop {
        let candidate = format!("{base}_{n}");
        if !existing_names.iter().any(|existing| existing == &candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// Computes a new auto-suggested variable name when switching `LookupOrCreate`
/// entity in add mode, *only if* `current_name` still equals `last_auto_name`.
fn auto_updated_var_name(
    current_name: &str,
    last_auto_name: Option<&str>,
    new_kind: &MacroKind,
    existing_var_names: &[String],
) -> Option<String> {
    if last_auto_name == Some(current_name) {
        Some(deduplicate_var_name(
            catalog::macro_default_var_name(new_kind),
            existing_var_names,
        ))
    } else {
        None
    }
}

/// Validates the macro's output variable name against emptiness, control
/// characters, and collisions in `existing_var_names`.
fn var_name_validation_error(name: &str, existing_var_names: &[String]) -> Option<&'static str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Some("Saisissez un nom de variable pour valider.");
    }
    if trimmed.chars().any(char::is_control) {
        return Some("Le nom de la variable contient des caractères invalides.");
    }
    if existing_var_names.iter().any(|n| n == trimmed) {
        return Some("Une autre variable porte déjà ce nom.");
    }
    None
}

/// Validates macro-specific parameters (independently of the variable name).
fn macro_params_validation_error(
    kind: &MacroKind,
    var_types: &BTreeMap<VarId, ValueType>,
) -> Option<String> {
    match kind {
        MacroKind::EnsurePeriods { week_count } => {
            if *week_count == 0 {
                return Some(String::from(
                    "Le nombre de semaines doit être supérieur ou égal à 1.",
                ));
            }
        }
        MacroKind::LookupOrCreate { target } => match target {
            LookupOrCreateTarget::Student {
                name_input:
                    PersonNameInput::FullName {
                        input,
                        mode,
                        separator,
                    },
                ..
            }
            | LookupOrCreateTarget::Teacher {
                name_input:
                    PersonNameInput::FullName {
                        input,
                        mode,
                        separator,
                    },
                ..
            } => {
                if mode.uses_separator() && separator.is_empty() {
                    return Some(String::from(
                        "Le séparateur de découpage nom/prénom ne peut pas être vide.",
                    ));
                }
                if let ValueInput::Variable(var_id) = input
                    && matches!(var_types.get(var_id), Some(ValueType::List(_)))
                {
                    return Some(String::from(
                        "Le mode « 1 colonne (Nom complet) » n'accepte pas une variable liste ([Texte]).",
                    ));
                }
            }
            LookupOrCreateTarget::Incompat {
                subject,
                default_minimum_free_slots,
                ..
            } => {
                if subject.is_unset() {
                    return Some(String::from(
                        "Aucune variable « Matière » disponible : créez ou recherchez d'abord une matière.",
                    ));
                }
                if *default_minimum_free_slots == 0 {
                    return Some(String::from(
                        "Le nombre minimal de créneaux libres doit être d'au moins 1.",
                    ));
                }
            }
            LookupOrCreateTarget::GroupList {
                students_per_group_min,
                students_per_group_max,
                ..
            } => {
                if *students_per_group_min == 0 {
                    return Some(String::from(
                        "Le nombre minimal d'élèves par groupe doit être d'au moins 1.",
                    ));
                }
                if *students_per_group_min > *students_per_group_max {
                    return Some(String::from(
                        "Le nombre minimal d'élèves par groupe ne peut pas dépasser le maximum.",
                    ));
                }
            }
            LookupOrCreateTarget::Student { .. }
            | LookupOrCreateTarget::Teacher { .. }
            | LookupOrCreateTarget::Subject { .. }
            | LookupOrCreateTarget::WeekPattern { .. } => {}
        },
    }

    for (input, expected) in kind.inputs() {
        if input.is_unset() {
            return Some(format!(
                "Le paramètre « {} » n'est pas défini.",
                expected.field_label
            ));
        }
    }

    None
}

/// Returns the reason why `Valider` (and `Déplier`) is disabled, or `None` when valid.
fn accept_disabled_reason_for(
    name: &str,
    kind: &MacroKind,
    existing_var_names: &[String],
    var_types: &BTreeMap<VarId, ValueType>,
) -> Option<String> {
    var_name_validation_error(name, existing_var_names)
        .map(str::to_owned)
        .or_else(|| macro_params_validation_error(kind, var_types))
}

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

/// Produces a concise French explanation of what the macro returns and how it
/// evaluates (including Cartesian list promotion when a list input is selected).
fn describe_macro_semantics(
    kind: &MacroKind,
    available_vars: &[VarInfo],
    var_types: &BTreeMap<VarId, ValueType>,
) -> String {
    match kind {
        MacroKind::EnsurePeriods { .. } => String::from(
            "Renvoie toutes les périodes existantes, ou en crée une si le document n'en contient aucune.",
        ),
        MacroKind::LookupOrCreate { target } => match kind.infer_value_type(var_types) {
            ValueType::Option(_) => {
                let is_full_name = matches!(
                    target,
                    LookupOrCreateTarget::Student {
                        name_input: PersonNameInput::FullName { .. },
                        ..
                    } | LookupOrCreateTarget::Teacher {
                        name_input: PersonNameInput::FullName { .. },
                        ..
                    }
                );
                if is_full_name {
                    String::from(
                        "Valeur unique : découpe le nom complet, puis recherche l'entité existante ou la crée si absente.",
                    )
                } else {
                    String::from(
                        "Valeur unique : recherche l'entité existante correspondante, ou la crée si absente.",
                    )
                }
            }
            ValueType::List(_) => {
                let domain = Step::Macro(MacroStep {
                    id: VarId::new(0),
                    name: String::new(),
                    kind: kind.clone(),
                })
                .list_domain(var_types);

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

                match domain_names.as_slice() {
                    [only] => format!(
                        "Liste : pour chaque élément de « {only} », recherche l'entité existante ou la crée si absente."
                    ),
                    _ => format!(
                        "Liste : pour chaque combinaison de {}, recherche l'entité existante ou la crée si absente.",
                        format_french_var_list(&domain_names)
                    ),
                }
            }
        },
    }
}

/// Switches a [`PersonNameInput`] between `FullName` and `TwoInputs`,
/// preserving a compatible scalar input where possible and returning `None`
/// if already in the requested mode.
fn switch_person_name_mode(
    current: &PersonNameInput,
    want_full_name: bool,
    section: Section,
    available_vars: &[VarInfo],
    var_types: &BTreeMap<VarId, ValueType>,
    sheet: &Sheet,
    columns: &BTreeMap<PlanColId, LiveColumn>,
) -> Option<PersonNameInput> {
    let default_text = || {
        catalog::default_input_for(
            BaseType::Scalar(ScalarType::Text),
            section,
            available_vars,
            sheet,
            columns,
        )
    };

    match (current, want_full_name) {
        (PersonNameInput::FullName { .. }, true) | (PersonNameInput::TwoInputs { .. }, false) => {
            None
        }
        (PersonNameInput::TwoInputs { firstname, .. }, true) => {
            let is_scalar_usable = !firstname.is_unset()
                && !matches!(
                    firstname,
                    ValueInput::Variable(id) if matches!(var_types.get(id), Some(ValueType::List(_)))
                );
            let input = if is_scalar_usable {
                firstname.clone()
            } else {
                default_text()
            };
            Some(PersonNameInput::FullName {
                input,
                mode: FullNameSplitMode::UppercasePrefixSurname,
                separator: String::from(","),
            })
        }
        (PersonNameInput::FullName { input, .. }, false) => {
            let firstname = if !input.is_unset() {
                input.clone()
            } else {
                default_text()
            };
            Some(PersonNameInput::TwoInputs {
                firstname,
                surname: default_text(),
            })
        }
    }
}

fn target_case_sensitive(target: &LookupOrCreateTarget) -> bool {
    match target {
        LookupOrCreateTarget::Student { case_sensitive, .. }
        | LookupOrCreateTarget::Teacher { case_sensitive, .. }
        | LookupOrCreateTarget::Subject { case_sensitive, .. }
        | LookupOrCreateTarget::Incompat { case_sensitive, .. }
        | LookupOrCreateTarget::GroupList { case_sensitive, .. }
        | LookupOrCreateTarget::WeekPattern { case_sensitive, .. } => *case_sensitive,
    }
}

fn set_target_case_sensitive(target: &mut LookupOrCreateTarget, value: bool) {
    match target {
        LookupOrCreateTarget::Student { case_sensitive, .. }
        | LookupOrCreateTarget::Teacher { case_sensitive, .. }
        | LookupOrCreateTarget::Subject { case_sensitive, .. }
        | LookupOrCreateTarget::Incompat { case_sensitive, .. }
        | LookupOrCreateTarget::GroupList { case_sensitive, .. }
        | LookupOrCreateTarget::WeekPattern { case_sensitive, .. } => *case_sensitive = value,
    }
}

// ============================================================================
// MacroDialog (SimpleComponent, modal adw::Window)
// ============================================================================

pub struct MacroDialog {
    hidden: bool,
    move_front: bool,
    reset_scroll: bool,

    section: Section,
    edit_index: Option<usize>,
    var_id: VarId,
    name: String,
    last_auto_name: Option<String>,
    kind: MacroKind,

    available_vars: Vec<VarInfo>,
    existing_var_names: Vec<String>,
    var_types: BTreeMap<VarId, ValueType>,
    sheet: Arc<Sheet>,
    columns: Arc<BTreeMap<PlanColId, LiveColumn>>,

    input_rows: FactoryVecDeque<InputPickerRow>,
}

#[derive(Debug)]
pub enum MacroDialogInput {
    Show {
        section: Section,
        edit_index: Option<usize>,
        step: MacroStep,
        available_vars: Vec<VarInfo>,
        existing_var_names: Vec<String>,
        sheet: Arc<Sheet>,
        columns: Arc<BTreeMap<PlanColId, LiveColumn>>,
    },
    Cancel,
    Accept,
    Unfold,

    NameChanged(String),
    EnsurePeriodsWeekCountChanged(u32),
    LookupEntitySelected(u32),
    PersonInputModeSelected(u32),
    FullNameModeSelected(u32),
    FullNameSeparatorChanged(String),
    CaseSensitiveToggled(bool),
    SubjectInterrogationToggled(bool),
    IncompatMinFreeSlotsChanged(u32),
    GroupListMinChanged(u32),
    GroupListMaxChanged(u32),
    GroupListCountChanged(u32),
    GroupListPrefilledToggled(bool),
    InputChanged(usize, ValueInput),
    Ignore,
}

#[derive(Debug)]
pub enum MacroDialogOutput {
    Saved {
        section: Section,
        edit_index: Option<usize>,
        step: MacroStep,
    },
    Unfold {
        section: Section,
        index: usize,
        step: MacroStep,
    },
    PresentParent,
}

impl MacroDialog {
    fn entities_model() -> gtk::StringList {
        let labels: Vec<&str> = LookupOrCreateEntity::ALL
            .iter()
            .map(|e| catalog::lookup_or_create_entity_label(*e))
            .collect();
        gtk::StringList::new(&labels)
    }

    fn person_input_modes_model() -> gtk::StringList {
        gtk::StringList::new(&PERSON_INPUT_MODE_LABELS)
    }

    fn split_modes_model() -> gtk::StringList {
        let labels: Vec<&str> = FullNameSplitMode::ALL
            .iter()
            .map(|m| catalog::split_mode_label(*m))
            .collect();
        gtk::StringList::new(&labels)
    }

    fn window_title_prefix(&self) -> &'static str {
        if self.edit_index.is_none() {
            "Nouvelle macro"
        } else {
            "Modifier la macro"
        }
    }

    fn window_subtitle(&self) -> &'static str {
        catalog::macro_kind_label(&self.kind)
    }

    fn window_title(&self) -> String {
        format!(
            "{} : {}",
            self.window_title_prefix(),
            self.window_subtitle()
        )
    }

    fn is_ensure_periods(&self) -> bool {
        matches!(self.kind, MacroKind::EnsurePeriods { .. })
    }

    fn is_lookup_or_create(&self) -> bool {
        matches!(self.kind, MacroKind::LookupOrCreate { .. })
    }

    fn ensure_periods_week_count(&self) -> u32 {
        match self.kind {
            MacroKind::EnsurePeriods { week_count } => week_count,
            _ => 10,
        }
    }

    fn selected_entity_index(&self) -> u32 {
        match &self.kind {
            MacroKind::LookupOrCreate { target } => {
                let entity = target.entity();
                LookupOrCreateEntity::ALL
                    .iter()
                    .position(|e| *e == entity)
                    .map(|i| i as u32)
                    .unwrap_or(0)
            }
            MacroKind::EnsurePeriods { .. } => 0,
        }
    }

    fn is_person_target(&self) -> bool {
        matches!(
            &self.kind,
            MacroKind::LookupOrCreate {
                target: LookupOrCreateTarget::Student { .. } | LookupOrCreateTarget::Teacher { .. }
            }
        )
    }

    fn is_full_name_mode(&self) -> bool {
        matches!(
            &self.kind,
            MacroKind::LookupOrCreate {
                target: LookupOrCreateTarget::Student {
                    name_input: PersonNameInput::FullName { .. },
                    ..
                } | LookupOrCreateTarget::Teacher {
                    name_input: PersonNameInput::FullName { .. },
                    ..
                }
            }
        )
    }

    fn person_input_mode_index(&self) -> u32 {
        if self.is_full_name_mode() { 0 } else { 1 }
    }

    fn full_name_split_mode_index(&self) -> u32 {
        match &self.kind {
            MacroKind::LookupOrCreate {
                target:
                    LookupOrCreateTarget::Student {
                        name_input: PersonNameInput::FullName { mode, .. },
                        ..
                    }
                    | LookupOrCreateTarget::Teacher {
                        name_input: PersonNameInput::FullName { mode, .. },
                        ..
                    },
            } => FullNameSplitMode::ALL
                .iter()
                .position(|m| m == mode)
                .map(|i| i as u32)
                .unwrap_or(0),
            _ => 0,
        }
    }

    fn full_name_uses_separator(&self) -> bool {
        matches!(
            &self.kind,
            MacroKind::LookupOrCreate {
                target: LookupOrCreateTarget::Student {
                    name_input: PersonNameInput::FullName { mode, .. },
                    ..
                } | LookupOrCreateTarget::Teacher {
                    name_input: PersonNameInput::FullName { mode, .. },
                    ..
                }
            } if mode.uses_separator()
        )
    }

    fn full_name_separator(&self) -> &str {
        match &self.kind {
            MacroKind::LookupOrCreate {
                target:
                    LookupOrCreateTarget::Student {
                        name_input: PersonNameInput::FullName { separator, .. },
                        ..
                    }
                    | LookupOrCreateTarget::Teacher {
                        name_input: PersonNameInput::FullName { separator, .. },
                        ..
                    },
            } => separator.as_str(),
            _ => ",",
        }
    }

    fn case_sensitive_value(&self) -> bool {
        match &self.kind {
            MacroKind::LookupOrCreate { target } => target_case_sensitive(target),
            MacroKind::EnsurePeriods { .. } => false,
        }
    }

    fn is_subject_target(&self) -> bool {
        matches!(
            &self.kind,
            MacroKind::LookupOrCreate {
                target: LookupOrCreateTarget::Subject { .. }
            }
        )
    }

    fn subject_with_interrogation(&self) -> bool {
        match &self.kind {
            MacroKind::LookupOrCreate {
                target:
                    LookupOrCreateTarget::Subject {
                        with_interrogation, ..
                    },
            } => *with_interrogation,
            _ => true,
        }
    }

    fn is_incompat_target(&self) -> bool {
        matches!(
            &self.kind,
            MacroKind::LookupOrCreate {
                target: LookupOrCreateTarget::Incompat { .. }
            }
        )
    }

    fn incompat_min_free_slots(&self) -> u32 {
        match &self.kind {
            MacroKind::LookupOrCreate {
                target:
                    LookupOrCreateTarget::Incompat {
                        default_minimum_free_slots,
                        ..
                    },
            } => *default_minimum_free_slots,
            _ => 1,
        }
    }

    fn is_group_list_target(&self) -> bool {
        matches!(
            &self.kind,
            MacroKind::LookupOrCreate {
                target: LookupOrCreateTarget::GroupList { .. }
            }
        )
    }

    fn group_list_params(&self) -> (u32, u32, u32, bool) {
        match &self.kind {
            MacroKind::LookupOrCreate {
                target:
                    LookupOrCreateTarget::GroupList {
                        students_per_group_min,
                        students_per_group_max,
                        group_count,
                        prefilled,
                        ..
                    },
            } => (
                *students_per_group_min,
                *students_per_group_max,
                *group_count,
                *prefilled,
            ),
            _ => (2, 3, 16, false),
        }
    }

    fn name_validation_error(&self) -> Option<&'static str> {
        var_name_validation_error(&self.name, &self.existing_var_names)
    }

    fn params_validation_error(&self) -> Option<String> {
        macro_params_validation_error(&self.kind, &self.var_types)
    }

    fn accept_disabled_reason(&self) -> Option<String> {
        accept_disabled_reason_for(
            &self.name,
            &self.kind,
            &self.existing_var_names,
            &self.var_types,
        )
    }

    fn can_accept(&self) -> bool {
        self.accept_disabled_reason().is_none()
    }

    fn unfold_tooltip(&self) -> String {
        self.accept_disabled_reason()
            .unwrap_or_else(|| UNFOLD_TOOLTIP.to_owned())
    }

    fn inferred_value_type(&self) -> ValueType {
        self.kind.infer_value_type(&self.var_types)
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
        describe_macro_semantics(&self.kind, &self.available_vars, &self.var_types)
    }

    fn current_step(&self) -> MacroStep {
        MacroStep {
            id: self.var_id,
            name: self.name.trim().to_owned(),
            kind: self.kind.clone(),
        }
    }

    fn sync_input_rows(&mut self) {
        let allow_list_vars = !self.is_full_name_mode();
        let items: Vec<InputPickerData> = self
            .kind
            .inputs()
            .into_iter()
            .map(|(val, expected)| InputPickerData {
                label: expected.field_label.to_owned(),
                base_type: expected.base_type,
                section: self.section,
                value: val.clone(),
                available_vars: self.available_vars.clone(),
                sheet: Arc::clone(&self.sheet),
                columns: Arc::clone(&self.columns),
                removable: false,
                can_remove: false,
                allow_list_vars,
            })
            .collect();

        crate::tools::factories::update_vec_deque(
            &mut self.input_rows,
            items.into_iter(),
            InputPickerInput::Update,
        );
    }
}

#[relm4::component(pub)]
impl SimpleComponent for MacroDialog {
    type Init = ();
    type Input = MacroDialogInput;
    type Output = MacroDialogOutput;

    view! {
        #[root]
        root_window = adw::Window {
            set_modal: true,
            set_resizable: true,
            set_default_size: (680, 480),
            #[watch]
            set_visible: !model.hidden,
            #[watch]
            set_title: Some(&model.window_title()),
            connect_close_request[sender] => move |_| {
                sender.input(MacroDialogInput::Cancel);
                gtk::glib::Propagation::Stop
            },
            add_controller = gtk::EventControllerKey {
                connect_key_pressed[sender] => move |_, key, _, _| {
                    if key == gtk::gdk::Key::Escape {
                        sender.input(MacroDialogInput::Cancel);
                        gtk::glib::Propagation::Stop
                    } else {
                        gtk::glib::Propagation::Proceed
                    }
                }
            },

            adw::ToolbarView {
                set_bottom_bar_style: adw::ToolbarStyle::Raised,

                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        #[watch]
                        set_title: model.window_title_prefix(),
                        #[watch]
                        set_subtitle: model.window_subtitle(),
                    },
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => MacroDialogInput::Cancel,
                    },
                    pack_end = &gtk::Box {
                        #[watch]
                        set_tooltip_text: model.accept_disabled_reason().as_deref(),

                        gtk::Button {
                            set_label: "Valider",
                            add_css_class: "suggested-action",
                            #[watch]
                            set_sensitive: model.can_accept(),
                            connect_clicked => MacroDialogInput::Accept,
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

                    // Variable name row
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 10,
                        set_valign: gtk::Align::Center,

                        gtk::Label {
                            set_label: "Nom de la variable :",
                        },
                        #[name(name_entry)]
                        gtk::Entry {
                            set_hexpand: true,
                            set_placeholder_text: Some("ex. eleve, matiere, periodes"),
                            #[track(model.name.as_str() != name_entry.text().as_str())]
                            #[block_signal(name_changed)]
                            set_text: &model.name,
                            connect_changed[sender] => move |entry| {
                                sender.input(MacroDialogInput::NameChanged(entry.text().into()));
                            } @name_changed,
                        },
                    },

                    // Inline variable-name validation hint
                    gtk::Label {
                        add_css_class: "error",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_xalign: 0.0,
                        set_wrap: true,
                        #[watch]
                        set_visible: model.name_validation_error().is_some(),
                        #[watch]
                        set_label: model.name_validation_error().unwrap_or(""),
                    },

                    // Output type badge & semantics explanation line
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
                                set_use_markup: false,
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
                            set_use_markup: false,
                            set_hexpand: true,
                            set_xalign: 0.0,
                            set_wrap: true,
                            #[watch]
                            set_label: &model.inferred_semantics_text(),
                        },
                    },

                    // Scrollable macro parameters
                    #[name(scrolled_window)]
                    gtk::ScrolledWindow {
                        set_hexpand: true,
                        set_vexpand: true,
                        set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 12,
                            set_margin_bottom: 4,

                            // EnsurePeriods parameters
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 10,
                                set_valign: gtk::Align::Center,
                                #[watch]
                                set_visible: model.is_ensure_periods(),

                                gtk::Label {
                                    set_label: "Nombre de semaines si création :",
                                },
                                #[name(week_count_spin)]
                                gtk::SpinButton {
                                    set_range: (1.0, 100.0),
                                    set_increments: (1.0, 5.0),
                                    set_digits: 0,
                                    set_numeric: true,
                                    set_snap_to_ticks: true,
                                    #[track(
                                        model.ensure_periods_week_count().clamp(1, 100)
                                            != week_count_spin.value().round() as u32
                                    )]
                                    #[block_signal(week_count_changed)]
                                    set_value: model.ensure_periods_week_count().clamp(1, 100) as f64,
                                    connect_value_changed[sender] => move |spin| {
                                        sender.input(
                                            MacroDialogInput::EnsurePeriodsWeekCountChanged(
                                                spin.value().round() as u32,
                                            ),
                                        );
                                    } @week_count_changed,
                                },
                            },

                            // LookupOrCreate parameters
                            gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 10,
                                #[watch]
                                set_visible: model.is_lookup_or_create(),

                                // Entity selector
                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,
                                    set_valign: gtk::Align::Center,

                                    gtk::Label {
                                        set_width_chars: 16,
                                        set_xalign: 0.0,
                                        set_label: "Entité",
                                    },
                                    #[name(entity_dropdown)]
                                    gtk::DropDown {
                                        set_hexpand: true,
                                        set_model: Some(&Self::entities_model()),
                                        #[track(
                                            model.selected_entity_index() != entity_dropdown.selected()
                                        )]
                                        #[block_signal(entity_changed)]
                                        set_selected: model.selected_entity_index(),
                                        connect_selected_notify[sender] => move |dd| {
                                            let selected = dd.selected();
                                            if selected != gtk::INVALID_LIST_POSITION {
                                                sender.input(
                                                    MacroDialogInput::LookupEntitySelected(selected),
                                                );
                                            }
                                        } @entity_changed,
                                    },
                                },

                                // Student / Teacher: 1-column vs 2-input selector
                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    set_visible: model.is_person_target(),

                                    gtk::Label {
                                        set_width_chars: 16,
                                        set_xalign: 0.0,
                                        set_label: "Format du nom",
                                    },
                                    #[name(person_mode_dropdown)]
                                    gtk::DropDown {
                                        set_hexpand: true,
                                        set_model: Some(&Self::person_input_modes_model()),
                                        #[track(
                                            model.person_input_mode_index()
                                                != person_mode_dropdown.selected()
                                        )]
                                        #[block_signal(person_mode_changed)]
                                        set_selected: model.person_input_mode_index(),
                                        connect_selected_notify[sender] => move |dd| {
                                            let selected = dd.selected();
                                            if selected != gtk::INVALID_LIST_POSITION {
                                                sender.input(
                                                    MacroDialogInput::PersonInputModeSelected(selected),
                                                );
                                            }
                                        } @person_mode_changed,
                                    },
                                },

                                // Dynamic InputPickerRows for LookupOrCreate target
                                #[local_ref]
                                inputs_box -> gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_spacing: 8,
                                },

                                // Student / Teacher FullName split controls
                                gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_spacing: 8,
                                    #[watch]
                                    set_visible: model.is_full_name_mode(),

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 8,
                                        set_valign: gtk::Align::Center,

                                        gtk::Label {
                                            set_width_chars: 16,
                                            set_xalign: 0.0,
                                            set_label: "Méthode",
                                        },
                                        #[name(fullname_split_mode_dropdown)]
                                        gtk::DropDown {
                                            set_hexpand: true,
                                            set_model: Some(&Self::split_modes_model()),
                                            #[track(
                                                model.full_name_split_mode_index()
                                                    != fullname_split_mode_dropdown.selected()
                                            )]
                                            #[block_signal(fullname_split_mode_changed)]
                                            set_selected: model.full_name_split_mode_index(),
                                            connect_selected_notify[sender] => move |dd| {
                                                let selected = dd.selected();
                                                if selected != gtk::INVALID_LIST_POSITION {
                                                    sender.input(
                                                        MacroDialogInput::FullNameModeSelected(
                                                            selected,
                                                        ),
                                                    );
                                                }
                                            } @fullname_split_mode_changed,
                                        },
                                    },

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 8,
                                        set_valign: gtk::Align::Center,
                                        #[watch]
                                        set_visible: model.full_name_uses_separator(),

                                        gtk::Label {
                                            set_width_chars: 16,
                                            set_xalign: 0.0,
                                            set_label: "Séparateur",
                                        },
                                        #[name(fullname_sep_entry)]
                                        gtk::Entry {
                                            set_width_chars: 8,
                                            #[track(
                                                model.full_name_separator()
                                                    != fullname_sep_entry.text().as_str()
                                            )]
                                            #[block_signal(fullname_sep_changed)]
                                            set_text: model.full_name_separator(),
                                            connect_changed[sender] => move |entry| {
                                                sender.input(
                                                    MacroDialogInput::FullNameSeparatorChanged(
                                                        entry.text().into(),
                                                    ),
                                                );
                                            } @fullname_sep_changed,
                                        },
                                    },
                                },

                                // Shared case-sensitivity checkbox for all LookupOrCreate targets
                                #[name(case_sensitive_check)]
                                gtk::CheckButton {
                                    set_label: Some("Respecter la casse"),
                                    #[track(
                                        model.case_sensitive_value()
                                            != case_sensitive_check.is_active()
                                    )]
                                    #[block_signal(case_sensitive_toggled)]
                                    set_active: model.case_sensitive_value(),
                                    connect_toggled[sender] => move |cb| {
                                        sender.input(MacroDialogInput::CaseSensitiveToggled(
                                            cb.is_active(),
                                        ));
                                    } @case_sensitive_toggled,
                                },

                                // Subject: with_interrogation
                                #[name(with_interrogation_check)]
                                gtk::CheckButton {
                                    set_label: Some("Avec interrogations"),
                                    #[watch]
                                    set_visible: model.is_subject_target(),
                                    #[track(
                                        model.subject_with_interrogation()
                                            != with_interrogation_check.is_active()
                                    )]
                                    #[block_signal(with_interrogation_toggled)]
                                    set_active: model.subject_with_interrogation(),
                                    connect_toggled[sender] => move |cb| {
                                        sender.input(
                                            MacroDialogInput::SubjectInterrogationToggled(
                                                cb.is_active(),
                                            ),
                                        );
                                    } @with_interrogation_toggled,
                                },

                                // Incompat: default_minimum_free_slots
                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    set_visible: model.is_incompat_target(),

                                    gtk::Label {
                                        set_width_chars: 18,
                                        set_xalign: 0.0,
                                        set_label: "Créneaux libres min.",
                                    },
                                    #[name(incompat_min_spin)]
                                    gtk::SpinButton {
                                        set_range: (1.0, 100.0),
                                        set_increments: (1.0, 5.0),
                                        set_digits: 0,
                                        set_numeric: true,
                                        set_snap_to_ticks: true,
                                        #[track(
                                            model.incompat_min_free_slots().clamp(1, 100)
                                                != incompat_min_spin.value().round() as u32
                                        )]
                                        #[block_signal(incompat_min_changed)]
                                        set_value: model.incompat_min_free_slots().clamp(1, 100)
                                            as f64,
                                        connect_value_changed[sender] => move |spin| {
                                            sender.input(
                                                MacroDialogInput::IncompatMinFreeSlotsChanged(
                                                    spin.value().round() as u32,
                                                ),
                                            );
                                        } @incompat_min_changed,
                                    },
                                },

                                // GroupList: min, max, group_count, prefilled
                                gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_spacing: 8,
                                    #[watch]
                                    set_visible: model.is_group_list_target(),

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 12,
                                        set_valign: gtk::Align::Center,

                                        gtk::Label {
                                            set_label: "Élèves min. / groupe :",
                                        },
                                        #[name(gl_min_spin)]
                                        gtk::SpinButton {
                                            set_range: (1.0, 100.0),
                                            set_increments: (1.0, 5.0),
                                            set_digits: 0,
                                            set_numeric: true,
                                            set_snap_to_ticks: true,
                                            #[track(
                                                model.group_list_params().0.clamp(1, 100)
                                                    != gl_min_spin.value().round() as u32
                                            )]
                                            #[block_signal(gl_min_changed)]
                                            set_value: model.group_list_params().0.clamp(1, 100)
                                                as f64,
                                            connect_value_changed[sender] => move |spin| {
                                                sender.input(MacroDialogInput::GroupListMinChanged(
                                                    spin.value().round() as u32,
                                                ));
                                            } @gl_min_changed,
                                        },

                                        gtk::Label {
                                            set_label: "Élèves max. / groupe :",
                                        },
                                        #[name(gl_max_spin)]
                                        gtk::SpinButton {
                                            set_range: (1.0, 100.0),
                                            set_increments: (1.0, 5.0),
                                            set_digits: 0,
                                            set_numeric: true,
                                            set_snap_to_ticks: true,
                                            #[track(
                                                model.group_list_params().1.clamp(1, 100)
                                                    != gl_max_spin.value().round() as u32
                                            )]
                                            #[block_signal(gl_max_changed)]
                                            set_value: model.group_list_params().1.clamp(1, 100)
                                                as f64,
                                            connect_value_changed[sender] => move |spin| {
                                                sender.input(MacroDialogInput::GroupListMaxChanged(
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
                                            #[track(
                                                model.group_list_params().2.min(200)
                                                    != gl_count_spin.value().round() as u32
                                            )]
                                            #[block_signal(gl_count_changed)]
                                            set_value: model.group_list_params().2.min(200) as f64,
                                            connect_value_changed[sender] => move |spin| {
                                                sender.input(
                                                    MacroDialogInput::GroupListCountChanged(
                                                        spin.value().round() as u32,
                                                    ),
                                                );
                                            } @gl_count_changed,
                                        },

                                        #[name(gl_prefilled_check)]
                                        gtk::CheckButton {
                                            set_label: Some("Pré-remplie"),
                                            #[track(
                                                model.group_list_params().3
                                                    != gl_prefilled_check.is_active()
                                            )]
                                            #[block_signal(gl_prefilled_toggled)]
                                            set_active: model.group_list_params().3,
                                            connect_toggled[sender] => move |cb| {
                                                sender.input(
                                                    MacroDialogInput::GroupListPrefilledToggled(
                                                        cb.is_active(),
                                                    ),
                                                );
                                            } @gl_prefilled_toggled,
                                        },
                                    },
                                },
                            },

                            // Inline parameter validation hint
                            gtk::Label {
                                add_css_class: "error",
                                add_css_class: "caption",
                                set_use_markup: false,
                                set_xalign: 0.0,
                                set_wrap: true,
                                #[watch]
                                set_visible: model.params_validation_error().is_some(),
                                #[watch]
                                set_label: model.params_validation_error().as_deref().unwrap_or(""),
                            },
                        },
                    },
                },

                // Footer bar (edit mode only): [Déplier en étapes élémentaires]
                add_bottom_bar = &gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 8,
                    set_margin_top: 8,
                    set_margin_bottom: 10,
                    set_margin_start: 12,
                    set_margin_end: 12,
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_visible: model.edit_index.is_some(),

                    gtk::Box {
                        #[watch]
                        set_tooltip_text: Some(&model.unfold_tooltip()),

                        gtk::Button {
                            add_css_class: "flat",
                            set_label: "Déplier en étapes élémentaires",
                            #[watch]
                            set_sensitive: model.can_accept(),
                            connect_clicked => MacroDialogInput::Unfold,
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
        let input_rows = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                InputPickerOutput::Changed(idx, val) => MacroDialogInput::InputChanged(idx, val),
                InputPickerOutput::Remove(_) => MacroDialogInput::Ignore,
            });

        let empty_sheet = Arc::new(Sheet::new(Vec::new(), Vec::new()).expect("empty sheet valid"));
        let empty_columns = Arc::new(BTreeMap::new());

        let model = MacroDialog {
            hidden: true,
            move_front: false,
            reset_scroll: false,
            section: Section::PerRow,
            edit_index: None,
            var_id: VarId::new(0),
            name: String::from("periodes"),
            last_auto_name: None,
            kind: catalog::default_ensure_periods(),
            available_vars: Vec::new(),
            existing_var_names: Vec::new(),
            var_types: BTreeMap::new(),
            sheet: empty_sheet,
            columns: empty_columns,
            input_rows,
        };

        let inputs_box = model.input_rows.widget();
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        self.reset_scroll = false;

        match msg {
            MacroDialogInput::Show {
                section,
                edit_index,
                mut step,
                available_vars,
                existing_var_names,
                sheet,
                columns,
            } => {
                self.hidden = false;
                self.move_front = true;
                self.reset_scroll = true;
                self.section = section;
                self.edit_index = edit_index;
                self.var_id = step.id;
                self.name = step.name;
                self.last_auto_name = if edit_index.is_none() {
                    Some(self.name.clone())
                } else {
                    None
                };
                self.var_types = available_vars
                    .iter()
                    .map(|v| (v.id, v.value_type))
                    .collect();
                self.available_vars = available_vars;
                self.existing_var_names = existing_var_names;
                self.sheet = sheet;
                self.columns = columns;

                catalog::resolve_unset_macro_inputs(
                    &mut step.kind,
                    self.section,
                    &self.available_vars,
                    &self.sheet,
                    &self.columns,
                );
                self.kind = step.kind;
                self.input_rows.guard().clear();
                self.sync_input_rows();
            }
            MacroDialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(MacroDialogOutput::PresentParent).unwrap();
                }
            }
            MacroDialogInput::Accept => {
                if !self.hidden && self.can_accept() {
                    let step = self.current_step();
                    let section = self.section;
                    let edit_index = self.edit_index;
                    self.hidden = true;
                    sender.output(MacroDialogOutput::PresentParent).unwrap();
                    sender
                        .output(MacroDialogOutput::Saved {
                            section,
                            edit_index,
                            step,
                        })
                        .unwrap();
                }
            }
            MacroDialogInput::Unfold => {
                if !self.hidden
                    && self.can_accept()
                    && let Some(index) = self.edit_index
                {
                    let step = self.current_step();
                    let section = self.section;
                    self.hidden = true;
                    sender.output(MacroDialogOutput::PresentParent).unwrap();
                    sender
                        .output(MacroDialogOutput::Unfold {
                            section,
                            index,
                            step,
                        })
                        .unwrap();
                }
            }
            MacroDialogInput::NameChanged(name) => {
                self.name = name;
            }
            MacroDialogInput::EnsurePeriodsWeekCountChanged(n) => {
                if let MacroKind::EnsurePeriods { week_count } = &mut self.kind {
                    *week_count = n;
                }
            }
            MacroDialogInput::LookupEntitySelected(idx) => {
                let Some(&new_entity) = LookupOrCreateEntity::ALL.get(idx as usize) else {
                    return;
                };
                let prev_case_sensitive = match &self.kind {
                    MacroKind::LookupOrCreate { target } => {
                        if target.entity() == new_entity {
                            return;
                        }
                        target_case_sensitive(target)
                    }
                    MacroKind::EnsurePeriods { .. } => return,
                };

                let mut new_target = catalog::default_lookup_or_create_target(
                    new_entity,
                    self.section,
                    &self.available_vars,
                    &self.sheet,
                    &self.columns,
                );
                set_target_case_sensitive(&mut new_target, prev_case_sensitive);

                let mut new_kind = MacroKind::LookupOrCreate { target: new_target };
                catalog::resolve_unset_macro_inputs(
                    &mut new_kind,
                    self.section,
                    &self.available_vars,
                    &self.sheet,
                    &self.columns,
                );
                self.kind = new_kind;

                if self.edit_index.is_none()
                    && let Some(new_auto) = auto_updated_var_name(
                        &self.name,
                        self.last_auto_name.as_deref(),
                        &self.kind,
                        &self.existing_var_names,
                    )
                {
                    self.name = new_auto.clone();
                    self.last_auto_name = Some(new_auto);
                }

                self.sync_input_rows();
            }
            MacroDialogInput::PersonInputModeSelected(idx) => {
                let want_full_name = match idx {
                    0 => true,
                    1 => false,
                    _ => return,
                };
                let switched = match &mut self.kind {
                    MacroKind::LookupOrCreate {
                        target:
                            LookupOrCreateTarget::Student { name_input, .. }
                            | LookupOrCreateTarget::Teacher { name_input, .. },
                    } => {
                        if let Some(new_input) = switch_person_name_mode(
                            name_input,
                            want_full_name,
                            self.section,
                            &self.available_vars,
                            &self.var_types,
                            &self.sheet,
                            &self.columns,
                        ) {
                            *name_input = new_input;
                            true
                        } else {
                            false
                        }
                    }
                    _ => false,
                };
                if switched {
                    self.sync_input_rows();
                }
            }
            MacroDialogInput::FullNameModeSelected(idx) => {
                let Some(&new_mode) = FullNameSplitMode::ALL.get(idx as usize) else {
                    return;
                };
                if let MacroKind::LookupOrCreate {
                    target:
                        LookupOrCreateTarget::Student {
                            name_input: PersonNameInput::FullName { mode, .. },
                            ..
                        }
                        | LookupOrCreateTarget::Teacher {
                            name_input: PersonNameInput::FullName { mode, .. },
                            ..
                        },
                } = &mut self.kind
                {
                    *mode = new_mode;
                }
            }
            MacroDialogInput::FullNameSeparatorChanged(sep) => {
                if let MacroKind::LookupOrCreate {
                    target:
                        LookupOrCreateTarget::Student {
                            name_input: PersonNameInput::FullName { separator, .. },
                            ..
                        }
                        | LookupOrCreateTarget::Teacher {
                            name_input: PersonNameInput::FullName { separator, .. },
                            ..
                        },
                } = &mut self.kind
                {
                    *separator = sep;
                }
            }
            MacroDialogInput::CaseSensitiveToggled(val) => {
                if let MacroKind::LookupOrCreate { target } = &mut self.kind {
                    set_target_case_sensitive(target, val);
                }
            }
            MacroDialogInput::SubjectInterrogationToggled(val) => {
                if let MacroKind::LookupOrCreate {
                    target:
                        LookupOrCreateTarget::Subject {
                            with_interrogation, ..
                        },
                } = &mut self.kind
                {
                    *with_interrogation = val;
                }
            }
            MacroDialogInput::IncompatMinFreeSlotsChanged(n) => {
                if let MacroKind::LookupOrCreate {
                    target:
                        LookupOrCreateTarget::Incompat {
                            default_minimum_free_slots,
                            ..
                        },
                } = &mut self.kind
                {
                    *default_minimum_free_slots = n;
                }
            }
            MacroDialogInput::GroupListMinChanged(n) => {
                if let MacroKind::LookupOrCreate {
                    target:
                        LookupOrCreateTarget::GroupList {
                            students_per_group_min,
                            ..
                        },
                } = &mut self.kind
                {
                    *students_per_group_min = n;
                }
            }
            MacroDialogInput::GroupListMaxChanged(n) => {
                if let MacroKind::LookupOrCreate {
                    target:
                        LookupOrCreateTarget::GroupList {
                            students_per_group_max,
                            ..
                        },
                } = &mut self.kind
                {
                    *students_per_group_max = n;
                }
            }
            MacroDialogInput::GroupListCountChanged(n) => {
                if let MacroKind::LookupOrCreate {
                    target: LookupOrCreateTarget::GroupList { group_count, .. },
                } = &mut self.kind
                {
                    *group_count = n;
                }
            }
            MacroDialogInput::GroupListPrefilledToggled(val) => {
                if let MacroKind::LookupOrCreate {
                    target: LookupOrCreateTarget::GroupList { prefilled, .. },
                } = &mut self.kind
                {
                    *prefilled = val;
                }
            }
            // Deliberately does NOT push `Update` back into `InputPickerRow` so
            // we avoid update bounce loops while keeping the type badge and
            // validation live.
            MacroDialogInput::InputChanged(idx, new_val) => {
                let mut slots = self.kind.inputs_mut();
                if let Some(slot) = slots.get_mut(idx) {
                    **slot = new_val;
                }
            }
            MacroDialogInput::Ignore => {}
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
        if self.reset_scroll {
            widgets.scrolled_window.vadjustment().set_value(0.0);
            widgets.name_entry.grab_focus();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::import_assistant::model::{ConstantValue, EntityType};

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
    fn deduplicate_var_name_increments_suffix() {
        assert_eq!(deduplicate_var_name("eleve", &[]), "eleve");
        assert_eq!(
            deduplicate_var_name("eleve", &[String::from("eleve")]),
            "eleve_2"
        );
        assert_eq!(
            deduplicate_var_name("eleve", &[String::from("eleve"), String::from("eleve_2")]),
            "eleve_3"
        );
        assert_eq!(
            deduplicate_var_name("eleve", &[String::from("eleve"), String::from("eleve_3")]),
            "eleve_2"
        );
    }

    #[test]
    fn auto_updated_var_name_respects_manual_edits() {
        let subject_kind = MacroKind::LookupOrCreate {
            target: LookupOrCreateTarget::Subject {
                name: ValueInput::Constant(ConstantValue::Text(String::new())),
                case_sensitive: false,
                with_interrogation: true,
            },
        };
        let existing = vec![String::from("matiere")];

        // Still matches previous auto-suggested name -> updates and deduplicates.
        assert_eq!(
            auto_updated_var_name("eleve", Some("eleve"), &subject_kind, &existing),
            Some(String::from("matiere_2"))
        );

        // User typed a custom name -> never overwritten.
        assert_eq!(
            auto_updated_var_name("mon_eleve", Some("eleve"), &subject_kind, &existing),
            None
        );

        // Edit mode (last_auto_name = None) -> never overwritten.
        assert_eq!(
            auto_updated_var_name("eleve", None, &subject_kind, &existing),
            None
        );
    }

    #[test]
    fn validation_catches_name_and_macro_specific_errors() {
        let vars = vec![
            var_info(
                1,
                "nom_complet",
                ValueType::Option(BaseType::Scalar(ScalarType::Text)),
            ),
            var_info(
                2,
                "liste_noms",
                ValueType::List(BaseType::Scalar(ScalarType::Text)),
            ),
            var_info(
                3,
                "matiere",
                ValueType::Option(BaseType::Entity(EntityType::Subject)),
            ),
        ];
        let var_types = var_types_from(&vars);
        let existing = vec![String::from("deja_pris")];

        // Name validation: empty, control char, duplicate.
        let valid_ensure = MacroKind::EnsurePeriods { week_count: 10 };
        assert!(accept_disabled_reason_for("", &valid_ensure, &existing, &var_types).is_some());
        assert!(accept_disabled_reason_for("   ", &valid_ensure, &existing, &var_types).is_some());
        assert!(
            accept_disabled_reason_for("bad\nname", &valid_ensure, &existing, &var_types).is_some()
        );
        assert!(
            accept_disabled_reason_for("deja_pris", &valid_ensure, &existing, &var_types).is_some()
        );
        assert!(
            accept_disabled_reason_for("periodes", &valid_ensure, &existing, &var_types).is_none()
        );

        // EnsurePeriods: week_count == 0.
        assert!(
            accept_disabled_reason_for(
                "periodes",
                &MacroKind::EnsurePeriods { week_count: 0 },
                &[],
                &var_types,
            )
            .is_some()
        );

        // FullName: empty separator when separator mode is active.
        let empty_sep = MacroKind::LookupOrCreate {
            target: LookupOrCreateTarget::Student {
                name_input: PersonNameInput::FullName {
                    input: ValueInput::Variable(VarId::new(1)),
                    mode: FullNameSplitMode::SeparatorSurnameFirst,
                    separator: String::new(),
                },
                case_sensitive: false,
            },
        };
        assert!(accept_disabled_reason_for("eleve", &empty_sep, &[], &var_types).is_some());

        // FullName: empty separator is fine for UppercasePrefixSurname.
        let prefix_mode = MacroKind::LookupOrCreate {
            target: LookupOrCreateTarget::Student {
                name_input: PersonNameInput::FullName {
                    input: ValueInput::Variable(VarId::new(1)),
                    mode: FullNameSplitMode::UppercasePrefixSurname,
                    separator: String::new(),
                },
                case_sensitive: false,
            },
        };
        assert!(accept_disabled_reason_for("eleve", &prefix_mode, &[], &var_types).is_none());

        // FullName: [Texte] list variable is rejected.
        let list_in_full_name = MacroKind::LookupOrCreate {
            target: LookupOrCreateTarget::Teacher {
                name_input: PersonNameInput::FullName {
                    input: ValueInput::Variable(VarId::new(2)),
                    mode: FullNameSplitMode::UppercasePrefixSurname,
                    separator: String::from(","),
                },
                case_sensitive: false,
            },
        };
        assert!(
            accept_disabled_reason_for("colleur", &list_in_full_name, &[], &var_types).is_some()
        );

        // GroupList: min == 0 or min > max rejected; min <= max accepted.
        let gl_min_zero = MacroKind::LookupOrCreate {
            target: LookupOrCreateTarget::GroupList {
                name: ValueInput::Constant(ConstantValue::Text(String::from("G"))),
                case_sensitive: false,
                students_per_group_min: 0,
                students_per_group_max: 3,
                group_count: 16,
                prefilled: false,
            },
        };
        assert!(accept_disabled_reason_for("gl", &gl_min_zero, &[], &var_types).is_some());

        let gl_min_gt_max = MacroKind::LookupOrCreate {
            target: LookupOrCreateTarget::GroupList {
                name: ValueInput::Constant(ConstantValue::Text(String::from("G"))),
                case_sensitive: false,
                students_per_group_min: 4,
                students_per_group_max: 3,
                group_count: 16,
                prefilled: false,
            },
        };
        assert!(accept_disabled_reason_for("gl", &gl_min_gt_max, &[], &var_types).is_some());

        let gl_valid = MacroKind::LookupOrCreate {
            target: LookupOrCreateTarget::GroupList {
                name: ValueInput::Constant(ConstantValue::Text(String::from("G"))),
                case_sensitive: false,
                students_per_group_min: 2,
                students_per_group_max: 3,
                group_count: 16,
                prefilled: false,
            },
        };
        assert!(accept_disabled_reason_for("gl", &gl_valid, &[], &var_types).is_none());

        // Incompat: unset subject rejected, bound subject accepted.
        let incompat_unset = MacroKind::LookupOrCreate {
            target: LookupOrCreateTarget::Incompat {
                name: ValueInput::Constant(ConstantValue::Text(String::from("TP"))),
                subject: ValueInput::Unset,
                case_sensitive: false,
                default_minimum_free_slots: 1,
            },
        };
        assert!(accept_disabled_reason_for("inc", &incompat_unset, &[], &var_types).is_some());

        let incompat_valid = MacroKind::LookupOrCreate {
            target: LookupOrCreateTarget::Incompat {
                name: ValueInput::Constant(ConstantValue::Text(String::from("TP"))),
                subject: ValueInput::Variable(VarId::new(3)),
                case_sensitive: false,
                default_minimum_free_slots: 1,
            },
        };
        assert!(accept_disabled_reason_for("inc", &incompat_valid, &[], &var_types).is_none());

        // Any unset text input (e.g. Subject name = Unset) disables validation with a clear message.
        let subject_unset_name = MacroKind::LookupOrCreate {
            target: LookupOrCreateTarget::Subject {
                name: ValueInput::Unset,
                case_sensitive: false,
                with_interrogation: true,
            },
        };
        let reason = accept_disabled_reason_for("matiere", &subject_unset_name, &[], &var_types)
            .expect("unset Subject name must disable validation");
        assert!(
            reason.contains("Nom de la matière") && reason.contains("n'est pas défini"),
            "unexpected error message: {reason}"
        );

        // Incompat with bound subject but unset name also reports the generic unset-parameter error.
        let incompat_unset_name = MacroKind::LookupOrCreate {
            target: LookupOrCreateTarget::Incompat {
                name: ValueInput::Unset,
                subject: ValueInput::Variable(VarId::new(3)),
                case_sensitive: false,
                default_minimum_free_slots: 1,
            },
        };
        let incompat_name_reason =
            accept_disabled_reason_for("inc", &incompat_unset_name, &[], &var_types)
                .expect("unset Incompat name must disable validation");
        assert!(
            incompat_name_reason.contains("Nom")
                && incompat_name_reason.contains("n'est pas défini"),
            "unexpected error message: {incompat_name_reason}"
        );

        // Incompat with unset subject still keeps its specific French message.
        let incompat_subj_reason =
            accept_disabled_reason_for("inc", &incompat_unset, &[], &var_types)
                .expect("unset Incompat subject must disable validation");
        assert!(
            incompat_subj_reason.contains("Aucune variable « Matière » disponible"),
            "unexpected error message: {incompat_subj_reason}"
        );
    }

    #[test]
    fn describe_macro_semantics_handles_ensure_periods_option_and_cartesian_list() {
        let vars = vec![var_info(
            1,
            "noms_matieres",
            ValueType::List(BaseType::Scalar(ScalarType::Text)),
        )];
        let var_types = var_types_from(&vars);

        assert_eq!(
            describe_macro_semantics(
                &MacroKind::EnsurePeriods { week_count: 10 },
                &vars,
                &var_types
            ),
            "Renvoie toutes les périodes existantes, ou en crée une si le document n'en contient aucune."
        );

        let opt_subject = MacroKind::LookupOrCreate {
            target: LookupOrCreateTarget::Subject {
                name: ValueInput::Constant(ConstantValue::Text(String::from("Maths"))),
                case_sensitive: false,
                with_interrogation: true,
            },
        };
        assert!(
            describe_macro_semantics(&opt_subject, &vars, &var_types).starts_with("Valeur unique")
        );

        let list_subject = MacroKind::LookupOrCreate {
            target: LookupOrCreateTarget::Subject {
                name: ValueInput::Variable(VarId::new(1)),
                case_sensitive: false,
                with_interrogation: true,
            },
        };
        let desc = describe_macro_semantics(&list_subject, &vars, &var_types);
        assert!(desc.starts_with("Liste"));
        assert!(desc.contains("« noms_matieres »"));
    }

    #[test]
    fn switch_person_name_mode_avoids_copying_list_var_into_full_name() {
        use collomatique_sheets::ColId;

        let sheet = Sheet::new(vec![(ColId::new(0), Some("Nom".into()))], Vec::new()).unwrap();
        let columns = BTreeMap::from([(PlanColId::new(1), LiveColumn::Bound(ColId::new(0)))]);
        let vars = vec![
            var_info(
                1,
                "prenom",
                ValueType::Option(BaseType::Scalar(ScalarType::Text)),
            ),
            var_info(
                2,
                "prenoms_liste",
                ValueType::List(BaseType::Scalar(ScalarType::Text)),
            ),
        ];
        let var_types = var_types_from(&vars);

        // TwoInputs with scalar variable -> preserves it in FullName.
        let two_scalar = PersonNameInput::TwoInputs {
            firstname: ValueInput::Variable(VarId::new(1)),
            surname: ValueInput::column(PlanColId::new(1)),
        };
        let switched = switch_person_name_mode(
            &two_scalar,
            true,
            Section::PerRow,
            &vars,
            &var_types,
            &sheet,
            &columns,
        )
        .unwrap();
        assert!(matches!(
            switched,
            PersonNameInput::FullName {
                input: ValueInput::Variable(id),
                mode: FullNameSplitMode::UppercasePrefixSurname,
                ..
            } if id == VarId::new(1)
        ));

        // TwoInputs with list variable -> falls back to default column instead of carrying [Texte].
        let two_list = PersonNameInput::TwoInputs {
            firstname: ValueInput::Variable(VarId::new(2)),
            surname: ValueInput::column(PlanColId::new(1)),
        };
        let switched = switch_person_name_mode(
            &two_list,
            true,
            Section::PerRow,
            &vars,
            &var_types,
            &sheet,
            &columns,
        )
        .unwrap();
        assert!(matches!(
            switched,
            PersonNameInput::FullName {
                input: ValueInput::Column { id, required: false },
                ..
            } if id == PlanColId::new(1)
        ));

        // Switching back to TwoInputs succeeds and populates both slots.
        let back = switch_person_name_mode(
            &switched,
            false,
            Section::PerRow,
            &vars,
            &var_types,
            &sheet,
            &columns,
        )
        .unwrap();
        assert!(matches!(
            back,
            PersonNameInput::TwoInputs {
                firstname: ValueInput::Column { .. },
                surname: ValueInput::Column { .. },
            }
        ));
    }
}
