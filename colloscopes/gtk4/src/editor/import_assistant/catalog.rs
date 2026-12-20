//! Pure-Rust French catalog, formatting, one-line summaries, and default
//! factories for Import Assistant v2.
//!
//! Keeps all French labels, discrete Python API hints, summary formatting, and
//! Collomatique-verified default builders decoupled from GTK4 widgets.

use std::collections::BTreeMap;

use chrono::Timelike;
use collomatique_sheets::{HeaderLookupError, Sheet};

use super::model::{
    ActionCall, ActionKind, ActionStep, BaseType, ColumnRef, ColumnRefMode, ConstantValue,
    EntityType, FullNameSplitMode, FunctionCall, FunctionKind, ImportPlan, LiveColumn,
    LookupOrCreateEntity, LookupOrCreateTarget, MacroKind, MacroStep, NamePart, PersonNameInput,
    PlanColId, ScalarType, Section, Step, ValueInput, ValueType, VarInfo, VariableStep,
};

// ============================================================================
// Types, badges, and tooltips
// ============================================================================

/// French display name of a [`BaseType`].
pub fn base_type_name(base_type: BaseType) -> &'static str {
    base_type.french_name()
}

/// French plural label for [`FunctionCall::AllEntities`] (e.g. `"Tous les élèves"`).
pub fn entity_plural_label(entity: EntityType) -> &'static str {
    match entity {
        EntityType::Student => "Tous les élèves",
        EntityType::Subject => "Toutes les matières",
        EntityType::Teacher => "Tous les colleurs",
        EntityType::Slot => "Tous les créneaux",
        EntityType::Incompat => "Toutes les incompatibilités",
        EntityType::GroupList => "Toutes les listes de groupes",
        EntityType::WeekPattern => "Tous les motifs de semaines",
        EntityType::Period => "Toutes les périodes",
    }
}

/// Concrete Python expression corresponding to [`FunctionCall::AllEntities`].
pub fn all_entities_python_hint(entity: EntityType) -> &'static str {
    match entity {
        EntityType::Student => "list(doc.students)",
        EntityType::Subject => "list(doc.subjects)",
        EntityType::Teacher => "list(doc.teachers)",
        EntityType::Slot => "list(doc.slots)",
        EntityType::Incompat => "list(doc.incompats)",
        EntityType::GroupList => "list(doc.group_lists)",
        EntityType::WeekPattern => "list(doc.week_patterns)",
        EntityType::Period => "list(doc.periods)",
    }
}

/// Compact French type badge shown next to variables: `?Élève` or `[Matière]`.
pub fn format_type_badge(value_type: ValueType) -> String {
    match value_type {
        ValueType::Option(base) => format!("?{}", base_type_name(base)),
        ValueType::List(base) => format!("[{}]", base_type_name(base)),
    }
}

/// French explanatory tooltip for a variable's type badge.
pub fn type_badge_tooltip(value_type: ValueType) -> String {
    match value_type {
        ValueType::Option(base) => format!(
            "Valeur optionnelle de type {} (peut être absente / None ; les étapes qui l'utilisent sont ignorées si elle vaut None).",
            base_type_name(base)
        ),
        ValueType::List(base) => format!(
            "Liste de valeurs de type {} (sans None ; déclenche une itération / produit cartésien sur les étapes qui l'utilisent).",
            base_type_name(base)
        ),
    }
}

// ============================================================================
// Function & Action metadata + enum labels
// ============================================================================

/// French UI metadata and discrete Python API hint for one [`FunctionKind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FunctionMeta {
    pub kind: FunctionKind,
    pub label: &'static str,
    pub description: &'static str,
    pub python_hint: &'static str,
}

/// Returns the catalog metadata for `kind`.
pub fn function_meta(kind: FunctionKind) -> FunctionMeta {
    let (label, description, python_hint) = match kind {
        FunctionKind::Value => (
            "Valeur directe / lecture",
            "Lit et convertit une colonne du tableau, reprend une variable ou renvoie une constante.",
            "cell.to_*() / valeur directe",
        ),
        FunctionKind::SplitFullName => (
            "Extraire nom ou prénom",
            "Sépare le nom de famille et le prénom depuis un nom complet.",
            "split_full_name(...)",
        ),
        FunctionKind::SplitText => (
            "Découper en liste",
            "Découpe une chaîne de texte en liste selon un séparateur.",
            "text.split(sep)",
        ),
        FunctionKind::CombineToList => (
            "Regrouper en liste",
            "Regroupe plusieurs colonnes, variables ou constantes en une seule liste plate.",
            "[x for x in (...) if x is not None]",
        ),
        FunctionKind::Translate => (
            "Traduire (table de correspondance)",
            "Associe des valeurs texte à des valeurs cibles ; renvoie None si absente.",
            "table.get(x)",
        ),
        FunctionKind::AllEntities => (
            "Toutes les entités du document",
            "Récupère la liste complète des entités déjà présentes dans le document.",
            "list(doc.<collection>)",
        ),
        FunctionKind::LookupStudent => (
            "Rechercher un élève",
            "Recherche un élève existant par prénom et nom (correspondance unique).",
            "doc.students",
        ),
        FunctionKind::CreateStudent => (
            "Créer un élève",
            "Crée un nouvel élève dans le document s'il n'existe pas déjà.",
            "doc.students.add(clm.StudentData(firstname, surname))",
        ),
        FunctionKind::LookupSubject => (
            "Rechercher une matière",
            "Recherche une matière existante par son nom (correspondance unique).",
            "doc.subjects",
        ),
        FunctionKind::CreateSubject => (
            "Créer une matière",
            "Crée une nouvelle matière dans le document si elle n'existe pas déjà.",
            "doc.subjects.add(clm.SubjectData(name))",
        ),
        FunctionKind::LookupTeacher => (
            "Rechercher un colleur",
            "Recherche un colleur existant par prénom et nom (correspondance unique).",
            "doc.teachers",
        ),
        FunctionKind::CreateTeacher => (
            "Créer un colleur",
            "Crée un nouveau colleur dans le document s'il n'existe pas déjà.",
            "doc.teachers.add(clm.TeacherData(firstname, surname))",
        ),
        FunctionKind::CreateSlot => (
            "Créer un créneau",
            "Crée un nouveau créneau horaire pour une matière et un colleur.",
            "doc.slots.add(clm.SlotData(subject, teacher, weekday, start_time))",
        ),
        FunctionKind::LookupIncompat => (
            "Rechercher une incompatibilité",
            "Recherche une incompatibilité existante par nom et matière.",
            "doc.incompats",
        ),
        FunctionKind::CreateIncompat => (
            "Créer une incompatibilité",
            "Crée une nouvelle incompatibilité horaire pour une matière.",
            "doc.incompats.add(clm.IncompatData(name, subject))",
        ),
        FunctionKind::LookupGroupList => (
            "Rechercher une liste de groupes",
            "Recherche une liste de groupes existante par son nom.",
            "doc.group_lists",
        ),
        FunctionKind::CreateGroupList => (
            "Créer une liste de groupes",
            "Crée une nouvelle liste de groupes dans le document.",
            "doc.group_lists.add(clm.GroupListData(name))",
        ),
        FunctionKind::LookupWeekPattern => (
            "Rechercher un motif de semaines",
            "Recherche un motif de semaines existant par son nom.",
            "doc.week_patterns",
        ),
        FunctionKind::CreateWeekPattern => (
            "Créer un motif de semaines",
            "Crée un nouveau motif de semaines dans le document.",
            "doc.week_patterns.add(clm.WeekPatternData(name))",
        ),
        FunctionKind::LookupPeriod => (
            "Rechercher une période",
            "Recherche une période existante par son rang (1 pour la première période).",
            "list(doc.periods)[rang - 1]",
        ),
        FunctionKind::CreatePeriod => (
            "Créer une période",
            "Ajoute une nouvelle période avec le nombre de semaines indiqué.",
            "doc.periods.add(week_count)",
        ),
    };

    FunctionMeta {
        kind,
        label,
        description,
        python_hint,
    }
}

/// Returns the most specific Python API hint for a concrete [`FunctionCall`].
pub fn function_python_hint(call: &FunctionCall) -> &'static str {
    match call {
        FunctionCall::AllEntities { entity_type } => all_entities_python_hint(*entity_type),
        FunctionCall::Value { base_type, .. } => match base_type {
            BaseType::Scalar(ScalarType::Text) => "cell.to_text()",
            BaseType::Scalar(ScalarType::Int) => "cell.to_int()",
            BaseType::Scalar(ScalarType::Float) => "cell.to_float()",
            BaseType::Scalar(ScalarType::Bool) => "cell.to_bool()",
            BaseType::Scalar(ScalarType::Date) => "cell.to_date()",
            BaseType::Scalar(ScalarType::Time) => "cell.to_time()",
            BaseType::Scalar(ScalarType::Duration) => "cell.to_duration()",
            BaseType::Scalar(ScalarType::Weekday) => "parse_weekday(cell.to_text())",
            BaseType::Entity(_) => "valeur directe",
        },
        FunctionCall::CreateSubject {
            with_interrogation: false,
            ..
        } => "doc.subjects.add(clm.SubjectData(name, interrogation=None))",
        _ => function_meta(call.kind()).python_hint,
    }
}

/// French UI metadata and discrete Python API hint for one [`ActionKind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActionMeta {
    pub kind: ActionKind,
    pub target_entity: EntityType,
    pub label: &'static str,
    pub description: &'static str,
    pub python_hint: &'static str,
}

/// Returns the catalog metadata for `kind`.
pub fn action_meta(kind: ActionKind) -> ActionMeta {
    let (label, description, python_hint) = match kind {
        // Student (4)
        ActionKind::SetStudentEmail => (
            "Définir l'e-mail d'un élève",
            "Renseigne l'adresse e-mail de l'élève.",
            "doc.students.update(student, data)",
        ),
        ActionKind::SetStudentTel => (
            "Définir le téléphone d'un élève",
            "Renseigne le numéro de téléphone de l'élève.",
            "doc.students.update(student, data)",
        ),
        ActionKind::SetStudentExcludedPeriod => (
            "Exclure / inclure un élève d'une période",
            "Exclut l'élève d'une période ou l'y réintègre.",
            "doc.students.update(student, data)",
        ),
        ActionKind::AssignStudentToSubject => (
            "Inscrire / désinscrire un élève",
            "Inscrit ou désinscrit un élève dans une matière pour une période.",
            "doc.assignments.set(period, subject, student, assigned)",
        ),

        // Subject (5)
        ActionKind::AssociateSubjectGroupList => (
            "Associer une liste de groupes",
            "Associe une liste de groupes à une matière sur une période.",
            "doc.group_lists.set_association(period, subject, group_list)",
        ),
        ActionKind::SetSubjectPeriodStatus => (
            "Activer / désactiver une matière sur une période",
            "Indique si la matière a lieu pendant la période donnée.",
            "doc.subjects.set_period_status(subject, period, active)",
        ),
        ActionKind::SetSubjectWeekPattern => (
            "Définir le motif de semaines d'une matière",
            "Applique un motif de semaines aux interrogations de la matière.",
            "doc.subjects.update(subject, data)",
        ),
        ActionKind::SetSubjectDuration => (
            "Définir la durée d'interrogation",
            "Règle la durée (en minutes) des interrogations de la matière.",
            "doc.subjects.update(subject, data)",
        ),
        ActionKind::SetSubjectPeriodicity => (
            "Définir la périodicité d'interrogation",
            "Règle la périodicité des interrogations (toutes les N semaines).",
            "doc.subjects.update(subject, data)",
        ),

        // Teacher (3)
        ActionKind::SetTeacherEmail => (
            "Définir l'e-mail d'un colleur",
            "Renseigne l'adresse e-mail du colleur.",
            "doc.teachers.update(teacher, data)",
        ),
        ActionKind::SetTeacherTel => (
            "Définir le téléphone d'un colleur",
            "Renseigne le numéro de téléphone du colleur.",
            "doc.teachers.update(teacher, data)",
        ),
        ActionKind::AttachTeacherToSubject => (
            "Rattacher un colleur à une matière",
            "Déclare que le colleur interroge dans la matière indiquée.",
            "doc.teachers.update(teacher, data)",
        ),

        // Slot (3)
        ActionKind::SetSlotExtraInfo => (
            "Définir la salle / info d'un créneau",
            "Renseigne l'information complémentaire (salle, remarque) du créneau.",
            "doc.slots.update(slot, data)",
        ),
        ActionKind::SetSlotWeekPattern => (
            "Définir le motif de semaines d'un créneau",
            "Applique un motif de semaines au créneau.",
            "doc.slots.update(slot, data)",
        ),
        ActionKind::SetSlotCost => (
            "Définir le coût d'un créneau",
            "Règle le coût (préférence solveur) du créneau.",
            "doc.slots.update(slot, data)",
        ),

        // Incompat (3)
        ActionKind::AddIncompatTimeSlot => (
            "Ajouter un créneau d'incompatibilité",
            "Ajoute une plage horaire indisponible à l'incompatibilité.",
            "doc.incompats.update(incompat, data)",
        ),
        ActionKind::SetIncompatWeekPattern => (
            "Définir le motif de semaines d'une incompatibilité",
            "Applique un motif de semaines à l'incompatibilité.",
            "doc.incompats.update(incompat, data)",
        ),
        ActionKind::SetIncompatMinFreeSlots => (
            "Définir le nb min de créneaux libres",
            "Fixe le nombre minimal de créneaux devant rester libres.",
            "doc.incompats.update(incompat, data)",
        ),

        // GroupList (1)
        ActionKind::AddStudentToGroup => (
            "Ajouter un élève à un groupe",
            "Ajoute un élève dans le groupe nommé d'une liste pré-remplie.",
            "doc.group_lists.update(group_list, data)",
        ),
    };

    ActionMeta {
        kind,
        target_entity: kind.target_entity(),
        label,
        description,
        python_hint,
    }
}

pub fn name_part_label(part: NamePart) -> &'static str {
    match part {
        NamePart::Surname => "Nom de famille",
        NamePart::Firstname => "Prénom",
    }
}

pub fn split_mode_label(mode: FullNameSplitMode) -> &'static str {
    match mode {
        FullNameSplitMode::UppercasePrefixSurname => "NOM en majuscules au début (ex. DUPONT Jean)",
        FullNameSplitMode::UppercaseSuffixSurname => "NOM en majuscules à la fin (ex. Jean DUPONT)",
        FullNameSplitMode::SeparatorSurnameFirst => {
            "Séparateur : Nom puis Prénom (ex. DUPONT, Jean)"
        }
        FullNameSplitMode::SeparatorFirstnameFirst => {
            "Séparateur : Prénom puis Nom (ex. Jean, DUPONT)"
        }
    }
}

pub fn section_label(section: Section) -> &'static str {
    match section {
        Section::BeforeLoop => "Avant la boucle",
        Section::PerRow => "Pour chaque ligne",
    }
}

pub fn column_ref_mode_label(mode: ColumnRefMode) -> &'static str {
    match mode {
        ColumnRefMode::ByHeader => "Par nom d'en-tête",
        ColumnRefMode::ByIndex => "Par numéro de colonne",
    }
}

/// French display label for a [`LookupOrCreateEntity`] target.
#[allow(dead_code)]
pub fn lookup_or_create_entity_label(entity: LookupOrCreateEntity) -> &'static str {
    entity.french_name()
}

/// French display label for a [`MacroKind`].
#[allow(dead_code)]
pub fn macro_kind_label(kind: &MacroKind) -> &'static str {
    match kind {
        MacroKind::EnsurePeriods { .. } => "Périodes",
        MacroKind::LookupOrCreate { .. } => "Chercher ou créer",
    }
}

/// Suggested default variable name for a newly created [`MacroKind`].
#[allow(dead_code)]
pub fn macro_default_var_name(kind: &MacroKind) -> &'static str {
    match kind {
        MacroKind::EnsurePeriods { .. } => "periodes",
        MacroKind::LookupOrCreate { target } => match target {
            LookupOrCreateTarget::Student { .. } => "eleve",
            LookupOrCreateTarget::Teacher { .. } => "colleur",
            LookupOrCreateTarget::Subject { .. } => "matiere",
            LookupOrCreateTarget::Incompat { .. } => "incompatibilite",
            LookupOrCreateTarget::GroupList { .. } => "liste_groupes",
            LookupOrCreateTarget::WeekPattern { .. } => "motif",
        },
    }
}

// ============================================================================
// Formatting & concise one-line French summaries
// ============================================================================

/// Full column label for dropdown pickers (e.g. `"Col. 1 — Élèves"` or `"« Élèves » (introuvable)"`).
pub fn format_plan_column_label(
    sheet: &Sheet,
    columns: &BTreeMap<PlanColId, LiveColumn>,
    plan_col_id: PlanColId,
) -> String {
    match columns.get(&plan_col_id) {
        Some(LiveColumn::Bound(col_id)) => match sheet.column_position(*col_id) {
            Some(pos) => match sheet.header(*col_id) {
                Some(header) => format!("Col. {} — {header}", pos + 1),
                None => format!("Col. {}", pos + 1),
            },
            None => format!("Colonne absente (#{})", col_id.get() + 1),
        },
        Some(LiveColumn::Unresolved(ColumnRef::ByHeader(header))) => {
            if matches!(
                sheet.column_with_header(header),
                Err(HeaderLookupError::Ambiguous { .. })
            ) {
                format!("« {header} » (ambiguë)")
            } else {
                format!("« {header} » (introuvable)")
            }
        }
        Some(LiveColumn::Unresolved(ColumnRef::ByIndex(pos))) => {
            format!("Col. {} (introuvable)", pos + 1)
        }
        None => format!("Colonne inconnue (#{})", plan_col_id.get()),
    }
}

/// Compact column label for one-line step summaries (e.g. `"col « Élèves »"`).
pub fn format_plan_column_short(
    sheet: &Sheet,
    columns: &BTreeMap<PlanColId, LiveColumn>,
    plan_col_id: PlanColId,
) -> String {
    match columns.get(&plan_col_id) {
        Some(LiveColumn::Bound(col_id)) => match sheet.column_position(*col_id) {
            Some(pos) => match sheet.header(*col_id) {
                Some(header) => format!("col « {header} »"),
                None => format!("col #{}", pos + 1),
            },
            None => format!("col #{} (absente)", col_id.get() + 1),
        },
        Some(LiveColumn::Unresolved(ColumnRef::ByHeader(header))) => {
            if matches!(
                sheet.column_with_header(header),
                Err(HeaderLookupError::Ambiguous { .. })
            ) {
                format!("col « {header} » (ambiguë)")
            } else {
                format!("col « {header} » (introuvable)")
            }
        }
        Some(LiveColumn::Unresolved(ColumnRef::ByIndex(pos))) => {
            format!("col #{} (introuvable)", pos + 1)
        }
        None => format!("col #{} (?)", plan_col_id.get()),
    }
}

/// Formats a [`ConstantValue`] concisely in French.
pub fn format_constant(constant: &ConstantValue) -> String {
    match constant {
        ConstantValue::Text(s) => format!("« {s} »"),
        ConstantValue::Int(i) => i.to_string(),
        ConstantValue::Float(x) => format!("{x}"),
        ConstantValue::Bool(true) => String::from("Vrai"),
        ConstantValue::Bool(false) => String::from("Faux"),
        ConstantValue::Date(d) => d.format("%d/%m/%Y").to_string(),
        ConstantValue::Time(t) => {
            if t.second() == 0 && t.nanosecond() == 0 {
                format!("{:02}h{:02}", t.hour(), t.minute())
            } else {
                t.format("%H:%M:%S").to_string()
            }
        }
        ConstantValue::Duration(mins) => {
            if *mins == 0 {
                String::from("0 min")
            } else if mins % 60 == 0 {
                format!("{}h", mins / 60)
            } else if *mins >= 60 {
                format!("{}h{:02}", mins / 60, mins % 60)
            } else {
                format!("{mins} min")
            }
        }
        ConstantValue::Weekday(w) => w.capitalize().to_owned(),
    }
}

/// Formats a [`ValueInput`] concisely for step summaries.
pub fn summarize_input(input: &ValueInput, plan: &ImportPlan, sheet: &Sheet) -> String {
    match input {
        ValueInput::Unset => String::from("(non défini)"),
        ValueInput::Column { id, required } => {
            let base = format_plan_column_short(sheet, plan.columns(), *id);
            if *required {
                format!("{base} (obligatoire)")
            } else {
                base
            }
        }
        ValueInput::Variable(var_id) => match plan.find_var_step(*var_id) {
            Some((_, _, step)) => match step.var_name() {
                Some(name) if !name.trim().is_empty() => name.trim().to_owned(),
                Some(_) => format!("var#{}", var_id.get()),
                None => format!("var#{} (sans nom)", var_id.get()),
            },
            None => format!("var#{} (supprimée)", var_id.get()),
        },
        ValueInput::Constant(c) => format_constant(c),
    }
}

/// Concise one-line French summary of a [`FunctionCall`].
pub fn summarize_function(call: &FunctionCall, plan: &ImportPlan, sheet: &Sheet) -> String {
    let inp = |input: &ValueInput| summarize_input(input, plan, sheet);

    match call {
        FunctionCall::Value { input, .. } => inp(input),
        FunctionCall::SplitFullName { input, part, .. } => {
            let tag = match part {
                NamePart::Surname => "Nom",
                NamePart::Firstname => "Prénom",
            };
            format!("{tag}({})", inp(input))
        }
        FunctionCall::SplitText {
            input, separator, ..
        } => format!("Découper({}, « {separator} »)", inp(input)),
        FunctionCall::CombineToList { items, .. } => {
            let parts: Vec<String> = items.iter().map(inp).collect();
            format!("Regrouper({})", parts.join(", "))
        }
        FunctionCall::Translate { input, entries, .. } => {
            format!("Traduire({}, {} corresp.)", inp(input), entries.len())
        }
        FunctionCall::AllEntities { entity_type } => entity_plural_label(*entity_type).to_owned(),
        FunctionCall::LookupStudent {
            firstname, surname, ..
        } => format!("Rechercher élève({}, {})", inp(firstname), inp(surname)),
        FunctionCall::CreateStudent { firstname, surname } => {
            format!("Créer élève({}, {})", inp(firstname), inp(surname))
        }
        FunctionCall::LookupSubject { name, .. } => format!("Rechercher matière({})", inp(name)),
        FunctionCall::CreateSubject {
            name,
            with_interrogation,
        } => {
            if *with_interrogation {
                format!("Créer matière({})", inp(name))
            } else {
                format!("Créer matière({}, sans colle)", inp(name))
            }
        }
        FunctionCall::LookupTeacher {
            firstname, surname, ..
        } => format!("Rechercher colleur({}, {})", inp(firstname), inp(surname)),
        FunctionCall::CreateTeacher { firstname, surname } => {
            format!("Créer colleur({}, {})", inp(firstname), inp(surname))
        }
        FunctionCall::CreateSlot {
            subject,
            teacher,
            weekday,
            start_time,
            ..
        } => format!(
            "Créer créneau({}, {}, {}, {})",
            inp(subject),
            inp(teacher),
            inp(weekday),
            inp(start_time),
        ),
        FunctionCall::LookupIncompat { name, subject, .. } => {
            format!(
                "Rechercher incompatibilité({}, {})",
                inp(name),
                inp(subject)
            )
        }
        FunctionCall::CreateIncompat { name, subject, .. } => {
            format!("Créer incompatibilité({}, {})", inp(name), inp(subject))
        }
        FunctionCall::LookupGroupList { name, .. } => {
            format!("Rechercher liste de groupes({})", inp(name))
        }
        FunctionCall::CreateGroupList { name, .. } => {
            format!("Créer liste de groupes({})", inp(name))
        }
        FunctionCall::LookupWeekPattern { name, .. } => {
            format!("Rechercher motif({})", inp(name))
        }
        FunctionCall::CreateWeekPattern { name } => format!("Créer motif({})", inp(name)),
        FunctionCall::LookupPeriod { rank } => format!("Rechercher période(rang {})", inp(rank)),
        FunctionCall::CreatePeriod { week_count } => {
            format!("Créer période({} sem.)", inp(week_count))
        }
    }
}

/// Concise one-line French summary of a [`VariableStep`]'s fallback chain.
pub fn summarize_variable_step(step: &VariableStep, plan: &ImportPlan, sheet: &Sheet) -> String {
    if step.fallbacks.is_empty() {
        return String::from("(aucune fonction)");
    }
    step.fallbacks
        .iter()
        .map(|f| summarize_function(f, plan, sheet))
        .collect::<Vec<_>>()
        .join(" puis ")
}

/// Concise one-line French summary of an [`ActionStep`].
pub fn summarize_action_step(step: &ActionStep, plan: &ImportPlan, sheet: &Sheet) -> String {
    let inp = |input: &ValueInput| summarize_input(input, plan, sheet);

    match &step.action {
        ActionCall::SetStudentEmail { student, email } => {
            format!("E-mail de {} ← {}", inp(student), inp(email))
        }
        ActionCall::SetStudentTel { student, tel } => {
            format!("Téléphone de {} ← {}", inp(student), inp(tel))
        }
        ActionCall::SetStudentExcludedPeriod {
            student,
            period,
            excluded,
        } => match excluded {
            ValueInput::Constant(ConstantValue::Bool(true)) => {
                format!("Exclure {} de {}", inp(student), inp(period))
            }
            ValueInput::Constant(ConstantValue::Bool(false)) => {
                format!("Inclure {} dans {}", inp(student), inp(period))
            }
            _ => format!(
                "Exclusion({}, {}, {})",
                inp(student),
                inp(period),
                inp(excluded)
            ),
        },
        ActionCall::AssignStudentToSubject {
            student,
            subject,
            period,
            assigned,
        } => match assigned {
            ValueInput::Constant(ConstantValue::Bool(true)) => {
                format!(
                    "Inscrire {} en {} ({})",
                    inp(student),
                    inp(subject),
                    inp(period)
                )
            }
            ValueInput::Constant(ConstantValue::Bool(false)) => {
                format!(
                    "Désinscrire {} de {} ({})",
                    inp(student),
                    inp(subject),
                    inp(period)
                )
            }
            _ => format!(
                "Inscription({}, {}, {}, {})",
                inp(student),
                inp(subject),
                inp(period),
                inp(assigned)
            ),
        },

        ActionCall::AssociateSubjectGroupList {
            period,
            subject,
            group_list,
        } => format!(
            "Associer {} à {} ({})",
            inp(group_list),
            inp(subject),
            inp(period)
        ),
        ActionCall::SetSubjectPeriodStatus {
            subject,
            period,
            active,
        } => match active {
            ValueInput::Constant(ConstantValue::Bool(true)) => {
                format!("Activer {} sur {}", inp(subject), inp(period))
            }
            ValueInput::Constant(ConstantValue::Bool(false)) => {
                format!("Désactiver {} sur {}", inp(subject), inp(period))
            }
            _ => format!(
                "Statut période({}, {}, {})",
                inp(subject),
                inp(period),
                inp(active)
            ),
        },
        ActionCall::SetSubjectWeekPattern {
            subject,
            week_pattern,
        } => format!("Motif de {} ← {}", inp(subject), inp(week_pattern)),
        ActionCall::SetSubjectDuration { subject, duration } => {
            format!("Durée de {} ← {}", inp(subject), inp(duration))
        }
        ActionCall::SetSubjectPeriodicity {
            subject,
            every_n_weeks,
        } => format!(
            "Périodicité de {} ← toutes les {} sem.",
            inp(subject),
            inp(every_n_weeks)
        ),

        ActionCall::SetTeacherEmail { teacher, email } => {
            format!("E-mail de {} ← {}", inp(teacher), inp(email))
        }
        ActionCall::SetTeacherTel { teacher, tel } => {
            format!("Téléphone de {} ← {}", inp(teacher), inp(tel))
        }
        ActionCall::AttachTeacherToSubject { teacher, subject } => {
            format!("Rattacher {} à {}", inp(teacher), inp(subject))
        }

        ActionCall::SetSlotExtraInfo { slot, extra_info } => {
            format!("Salle / info de {} ← {}", inp(slot), inp(extra_info))
        }
        ActionCall::SetSlotWeekPattern { slot, week_pattern } => {
            format!("Motif de {} ← {}", inp(slot), inp(week_pattern))
        }
        ActionCall::SetSlotCost { slot, cost } => {
            format!("Coût de {} ← {}", inp(slot), inp(cost))
        }

        ActionCall::AddIncompatTimeSlot {
            incompat,
            weekday,
            start_time,
            duration,
        } => format!(
            "Ajouter créneau à {} : {} {} ({})",
            inp(incompat),
            inp(weekday),
            inp(start_time),
            inp(duration)
        ),
        ActionCall::SetIncompatWeekPattern {
            incompat,
            week_pattern,
        } => format!("Motif de {} ← {}", inp(incompat), inp(week_pattern)),
        ActionCall::SetIncompatMinFreeSlots {
            incompat,
            min_free_slots,
        } => format!(
            "Créneaux libres min de {} ← {}",
            inp(incompat),
            inp(min_free_slots)
        ),

        ActionCall::AddStudentToGroup {
            group_list,
            group_name,
            student,
        } => format!(
            "Ajouter {} au groupe {} ({})",
            inp(student),
            inp(group_name),
            inp(group_list)
        ),
    }
}

/// Concise one-line French summary of a [`MacroStep`].
pub fn summarize_macro_step(step: &MacroStep, plan: &ImportPlan, sheet: &Sheet) -> String {
    let inp = |input: &ValueInput| summarize_input(input, plan, sheet);

    match &step.kind {
        MacroKind::EnsurePeriods { week_count } => {
            format!("Périodes existantes, sinon créer ({week_count} sem.)")
        }
        MacroKind::LookupOrCreate { target } => match target {
            LookupOrCreateTarget::Student { name_input, .. } => match name_input {
                PersonNameInput::TwoInputs { firstname, surname } => {
                    format!(
                        "Chercher ou créer élève({}, {})",
                        inp(firstname),
                        inp(surname)
                    )
                }
                PersonNameInput::FullName { input, .. } => {
                    format!("Chercher ou créer élève(Nom complet : {})", inp(input))
                }
            },
            LookupOrCreateTarget::Teacher { name_input, .. } => match name_input {
                PersonNameInput::TwoInputs { firstname, surname } => {
                    format!(
                        "Chercher ou créer colleur({}, {})",
                        inp(firstname),
                        inp(surname)
                    )
                }
                PersonNameInput::FullName { input, .. } => {
                    format!("Chercher ou créer colleur(Nom complet : {})", inp(input))
                }
            },
            LookupOrCreateTarget::Subject {
                name,
                with_interrogation,
                ..
            } => {
                if *with_interrogation {
                    format!("Chercher ou créer matière({})", inp(name))
                } else {
                    format!("Chercher ou créer matière({}, sans colle)", inp(name))
                }
            }
            LookupOrCreateTarget::Incompat { name, subject, .. } => {
                format!(
                    "Chercher ou créer incompatibilité({}, {})",
                    inp(name),
                    inp(subject)
                )
            }
            LookupOrCreateTarget::GroupList { name, .. } => {
                format!("Chercher ou créer liste de groupes({})", inp(name))
            }
            LookupOrCreateTarget::WeekPattern { name, .. } => {
                format!("Chercher ou créer motif({})", inp(name))
            }
        },
    }
}

/// Concise one-line French summary of any [`Step`].
pub fn summarize_step(step: &Step, plan: &ImportPlan, sheet: &Sheet) -> String {
    match step {
        Step::Variable(var) => {
            let rhs = summarize_variable_step(var, plan, sheet);
            match var.name.as_deref() {
                Some(raw) => {
                    let name = if raw.trim().is_empty() {
                        format!("var#{}", var.id.get())
                    } else {
                        raw.trim().to_owned()
                    };
                    format!("{name} = {rhs}")
                }
                None => rhs,
            }
        }
        Step::Action(act) => summarize_action_step(act, plan, sheet),
        Step::Macro(m) => {
            let rhs = summarize_macro_step(m, plan, sheet);
            let name = if m.name.trim().is_empty() {
                format!("var#{}", m.id.get())
            } else {
                m.name.trim().to_owned()
            };
            format!("{name} = {rhs}")
        }
    }
}

// ============================================================================
// Default factories (with verified Collomatique defaults)
// ============================================================================

/// Returns the [`PlanColId`] bound to the first real column of `sheet`, if any.
pub fn first_sheet_plan_col_id(
    sheet: &Sheet,
    columns: &BTreeMap<PlanColId, LiveColumn>,
) -> Option<PlanColId> {
    sheet.column_ids().find_map(|col_id| {
        columns.iter().find_map(|(plan_col_id, live)| match live {
            LiveColumn::Bound(bound) if *bound == col_id => Some(*plan_col_id),
            _ => None,
        })
    })
}

/// Default [`ValueInput`] for a parameter expecting `base_type` in `section`.
///
/// - For Collomatique entities, pre-selects the most recently defined in-scope
///   variable of that entity type when one exists; otherwise returns
///   [`ValueInput::Unset`] (displayed as a dimmed hint in the picker).
/// - For scalars in [`Section::PerRow`], pre-selects the first sheet column's
///   [`PlanColId`] when the sheet has at least one bound column, or the
///   scalar's default constant otherwise.
/// - For scalars in [`Section::BeforeLoop`], pre-selects the scalar's default
///   constant (sheet columns are unavailable outside the row loop).
pub fn default_input_for(
    base_type: BaseType,
    section: Section,
    available_vars: &[VarInfo],
    sheet: &Sheet,
    columns: &BTreeMap<PlanColId, LiveColumn>,
) -> ValueInput {
    match base_type {
        BaseType::Entity(_) => {
            if let Some(var) = available_vars
                .iter()
                .rev()
                .find(|v| v.value_type.base_type() == base_type)
            {
                ValueInput::Variable(var.id)
            } else {
                ValueInput::Unset
            }
        }
        BaseType::Scalar(scalar) => match section {
            Section::PerRow => match first_sheet_plan_col_id(sheet, columns) {
                Some(first_col) => ValueInput::column(first_col),
                None => ValueInput::Constant(ConstantValue::default_for(scalar)),
            },
            Section::BeforeLoop => ValueInput::Constant(ConstantValue::default_for(scalar)),
        },
    }
}

/// Replaces any [`ValueInput::Unset`] slot in `call` with
/// [`default_input_for`] so the dialog model stays synchronized with what
/// `InputPickerRow` displays.
pub fn resolve_unset_function_inputs(
    call: &mut FunctionCall,
    section: Section,
    available_vars: &[VarInfo],
    sheet: &Sheet,
    columns: &BTreeMap<PlanColId, LiveColumn>,
) {
    let expected_types: Vec<BaseType> = call
        .inputs()
        .into_iter()
        .map(|(_, expected)| expected.base_type)
        .collect();
    for (slot, base_type) in call.inputs_mut().into_iter().zip(expected_types) {
        if slot.is_unset() {
            *slot = default_input_for(base_type, section, available_vars, sheet, columns);
        }
    }
}

/// Replaces any [`ValueInput::Unset`] slot in `call` with
/// [`default_input_for`] so the dialog model stays synchronized with what
/// `InputPickerRow` displays.
pub fn resolve_unset_action_inputs(
    call: &mut ActionCall,
    section: Section,
    available_vars: &[VarInfo],
    sheet: &Sheet,
    columns: &BTreeMap<PlanColId, LiveColumn>,
) {
    let expected_types: Vec<BaseType> = call
        .inputs()
        .into_iter()
        .map(|(_, expected)| expected.base_type)
        .collect();
    for (slot, base_type) in call.inputs_mut().into_iter().zip(expected_types) {
        if slot.is_unset() {
            *slot = default_input_for(base_type, section, available_vars, sheet, columns);
        }
    }
}

/// Builds a default [`FunctionCall`] of `kind` targeting `base_type` with
/// Collomatique-verified defaults and direct pre-selection of valid inputs.
pub fn default_function_call(
    kind: FunctionKind,
    base_type: BaseType,
    section: Section,
    available_vars: &[VarInfo],
    sheet: &Sheet,
    columns: &BTreeMap<PlanColId, LiveColumn>,
) -> FunctionCall {
    let input_for = |bt: BaseType| default_input_for(bt, section, available_vars, sheet, columns);
    let entity_input = |e: EntityType| input_for(BaseType::Entity(e));
    let scalar_input = |s: ScalarType| input_for(BaseType::Scalar(s));

    match kind {
        FunctionKind::Value => FunctionCall::Value {
            base_type,
            input: input_for(base_type),
        },
        FunctionKind::SplitFullName => FunctionCall::SplitFullName {
            input: scalar_input(ScalarType::Text),
            part: NamePart::Firstname,
            mode: FullNameSplitMode::UppercasePrefixSurname,
            separator: String::from(","),
        },
        FunctionKind::SplitText => FunctionCall::SplitText {
            input: scalar_input(ScalarType::Text),
            separator: String::from(","),
            trim: true,
        },
        FunctionKind::CombineToList => FunctionCall::CombineToList {
            base_type,
            items: vec![input_for(base_type), input_for(base_type)],
        },
        FunctionKind::Translate => FunctionCall::Translate {
            output_type: base_type.as_scalar().unwrap_or(ScalarType::Text),
            input: scalar_input(ScalarType::Text),
            entries: Vec::new(),
            case_sensitive: false,
        },
        FunctionKind::AllEntities => FunctionCall::AllEntities {
            entity_type: base_type.as_entity().unwrap_or(EntityType::Student),
        },
        FunctionKind::LookupStudent => FunctionCall::LookupStudent {
            firstname: scalar_input(ScalarType::Text),
            surname: scalar_input(ScalarType::Text),
            case_sensitive: false,
        },
        FunctionKind::CreateStudent => FunctionCall::CreateStudent {
            firstname: scalar_input(ScalarType::Text),
            surname: scalar_input(ScalarType::Text),
        },
        FunctionKind::LookupSubject => FunctionCall::LookupSubject {
            name: scalar_input(ScalarType::Text),
            case_sensitive: false,
        },
        FunctionKind::CreateSubject => FunctionCall::CreateSubject {
            name: scalar_input(ScalarType::Text),
            // Matches `clm.SubjectData(name)` default (interrogation enabled).
            with_interrogation: true,
        },
        FunctionKind::LookupTeacher => FunctionCall::LookupTeacher {
            firstname: scalar_input(ScalarType::Text),
            surname: scalar_input(ScalarType::Text),
            case_sensitive: false,
        },
        FunctionKind::CreateTeacher => FunctionCall::CreateTeacher {
            firstname: scalar_input(ScalarType::Text),
            surname: scalar_input(ScalarType::Text),
        },
        FunctionKind::CreateSlot => FunctionCall::CreateSlot {
            subject: entity_input(EntityType::Subject),
            teacher: entity_input(EntityType::Teacher),
            weekday: scalar_input(ScalarType::Weekday),
            start_time: scalar_input(ScalarType::Time),
            // Matches `clm.SlotData` defaults (`extra_info=""`, `cost=0`).
            default_extra_info: String::new(),
            default_cost: 0,
        },
        FunctionKind::LookupIncompat => FunctionCall::LookupIncompat {
            name: scalar_input(ScalarType::Text),
            subject: entity_input(EntityType::Subject),
            case_sensitive: false,
        },
        FunctionKind::CreateIncompat => FunctionCall::CreateIncompat {
            name: scalar_input(ScalarType::Text),
            subject: entity_input(EntityType::Subject),
            // Matches `clm.IncompatData` default (`minimum_free_slots=1`).
            default_minimum_free_slots: 1,
        },
        FunctionKind::LookupGroupList => FunctionCall::LookupGroupList {
            name: scalar_input(ScalarType::Text),
            case_sensitive: false,
        },
        FunctionKind::CreateGroupList => FunctionCall::CreateGroupList {
            name: scalar_input(ScalarType::Text),
            // Matches `clm.GroupListData` defaults: `(2, 3)`, 16 groups, automatic.
            students_per_group_min: 2,
            students_per_group_max: 3,
            group_count: 16,
            prefilled: false,
        },
        FunctionKind::LookupWeekPattern => FunctionCall::LookupWeekPattern {
            name: scalar_input(ScalarType::Text),
            case_sensitive: false,
        },
        FunctionKind::CreateWeekPattern => FunctionCall::CreateWeekPattern {
            name: scalar_input(ScalarType::Text),
        },
        FunctionKind::LookupPeriod => FunctionCall::LookupPeriod {
            // 1-based rank: first period.
            rank: ValueInput::Constant(ConstantValue::Int(1)),
        },
        FunctionKind::CreatePeriod => FunctionCall::CreatePeriod {
            week_count: ValueInput::Constant(ConstantValue::Int(10)),
        },
    }
}

/// Builds a default [`ActionCall`] of `kind` with Collomatique-verified
/// defaults, direct pre-selection of valid scalar inputs, and automatic
/// pre-binding of matching in-scope entity variables.
pub fn default_action_call(
    kind: ActionKind,
    section: Section,
    available_vars: &[VarInfo],
    sheet: &Sheet,
    columns: &BTreeMap<PlanColId, LiveColumn>,
) -> ActionCall {
    let entity_input = |e: EntityType| {
        default_input_for(BaseType::Entity(e), section, available_vars, sheet, columns)
    };
    let scalar_input = |s: ScalarType| {
        default_input_for(BaseType::Scalar(s), section, available_vars, sheet, columns)
    };

    match kind {
        ActionKind::SetStudentEmail => ActionCall::SetStudentEmail {
            student: entity_input(EntityType::Student),
            email: scalar_input(ScalarType::Text),
        },
        ActionKind::SetStudentTel => ActionCall::SetStudentTel {
            student: entity_input(EntityType::Student),
            tel: scalar_input(ScalarType::Text),
        },
        ActionKind::SetStudentExcludedPeriod => ActionCall::SetStudentExcludedPeriod {
            student: entity_input(EntityType::Student),
            period: entity_input(EntityType::Period),
            excluded: ValueInput::Constant(ConstantValue::Bool(true)),
        },
        ActionKind::AssignStudentToSubject => ActionCall::AssignStudentToSubject {
            student: entity_input(EntityType::Student),
            subject: entity_input(EntityType::Subject),
            period: entity_input(EntityType::Period),
            assigned: ValueInput::Constant(ConstantValue::Bool(true)),
        },

        ActionKind::AssociateSubjectGroupList => ActionCall::AssociateSubjectGroupList {
            period: entity_input(EntityType::Period),
            subject: entity_input(EntityType::Subject),
            group_list: entity_input(EntityType::GroupList),
        },
        ActionKind::SetSubjectPeriodStatus => ActionCall::SetSubjectPeriodStatus {
            subject: entity_input(EntityType::Subject),
            period: entity_input(EntityType::Period),
            active: ValueInput::Constant(ConstantValue::Bool(false)),
        },
        ActionKind::SetSubjectWeekPattern => ActionCall::SetSubjectWeekPattern {
            subject: entity_input(EntityType::Subject),
            week_pattern: entity_input(EntityType::WeekPattern),
        },
        ActionKind::SetSubjectDuration => ActionCall::SetSubjectDuration {
            subject: entity_input(EntityType::Subject),
            // Matches `clm.InterrogationData` default (`duration=60`).
            duration: ValueInput::Constant(ConstantValue::Duration(60)),
        },
        ActionKind::SetSubjectPeriodicity => ActionCall::SetSubjectPeriodicity {
            subject: entity_input(EntityType::Subject),
            // Matches `clm.InterrogationData` default (`EveryNWeeks(2)`).
            every_n_weeks: ValueInput::Constant(ConstantValue::Int(2)),
        },

        ActionKind::SetTeacherEmail => ActionCall::SetTeacherEmail {
            teacher: entity_input(EntityType::Teacher),
            email: scalar_input(ScalarType::Text),
        },
        ActionKind::SetTeacherTel => ActionCall::SetTeacherTel {
            teacher: entity_input(EntityType::Teacher),
            tel: scalar_input(ScalarType::Text),
        },
        ActionKind::AttachTeacherToSubject => ActionCall::AttachTeacherToSubject {
            teacher: entity_input(EntityType::Teacher),
            subject: entity_input(EntityType::Subject),
        },

        ActionKind::SetSlotExtraInfo => ActionCall::SetSlotExtraInfo {
            slot: entity_input(EntityType::Slot),
            extra_info: scalar_input(ScalarType::Text),
        },
        ActionKind::SetSlotWeekPattern => ActionCall::SetSlotWeekPattern {
            slot: entity_input(EntityType::Slot),
            week_pattern: entity_input(EntityType::WeekPattern),
        },
        ActionKind::SetSlotCost => ActionCall::SetSlotCost {
            slot: entity_input(EntityType::Slot),
            // Matches `clm.SlotData` default (`cost=0`).
            cost: ValueInput::Constant(ConstantValue::Int(0)),
        },

        ActionKind::AddIncompatTimeSlot => ActionCall::AddIncompatTimeSlot {
            incompat: entity_input(EntityType::Incompat),
            weekday: scalar_input(ScalarType::Weekday),
            start_time: scalar_input(ScalarType::Time),
            duration: ValueInput::Constant(ConstantValue::Duration(60)),
        },
        ActionKind::SetIncompatWeekPattern => ActionCall::SetIncompatWeekPattern {
            incompat: entity_input(EntityType::Incompat),
            week_pattern: entity_input(EntityType::WeekPattern),
        },
        ActionKind::SetIncompatMinFreeSlots => ActionCall::SetIncompatMinFreeSlots {
            incompat: entity_input(EntityType::Incompat),
            // Matches `clm.IncompatData` default (`minimum_free_slots=1`).
            min_free_slots: ValueInput::Constant(ConstantValue::Int(1)),
        },

        ActionKind::AddStudentToGroup => ActionCall::AddStudentToGroup {
            group_list: entity_input(EntityType::GroupList),
            group_name: scalar_input(ScalarType::Text),
            student: entity_input(EntityType::Student),
        },
    }
}

/// Default [`MacroKind::EnsurePeriods`] (10 weeks).
#[allow(dead_code)]
pub fn default_ensure_periods() -> MacroKind {
    MacroKind::EnsurePeriods { week_count: 10 }
}

/// Default [`LookupOrCreateTarget`] for `entity` with Collomatique-verified
/// creation defaults and direct pre-selection of valid inputs.
#[allow(dead_code)]
pub fn default_lookup_or_create_target(
    entity: LookupOrCreateEntity,
    section: Section,
    available_vars: &[VarInfo],
    sheet: &Sheet,
    columns: &BTreeMap<PlanColId, LiveColumn>,
) -> LookupOrCreateTarget {
    let entity_input = |e: EntityType| {
        default_input_for(BaseType::Entity(e), section, available_vars, sheet, columns)
    };
    let scalar_input = |s: ScalarType| {
        default_input_for(BaseType::Scalar(s), section, available_vars, sheet, columns)
    };

    match entity {
        LookupOrCreateEntity::Student => LookupOrCreateTarget::Student {
            name_input: PersonNameInput::TwoInputs {
                firstname: scalar_input(ScalarType::Text),
                surname: scalar_input(ScalarType::Text),
            },
            case_sensitive: false,
        },
        LookupOrCreateEntity::Teacher => LookupOrCreateTarget::Teacher {
            name_input: PersonNameInput::TwoInputs {
                firstname: scalar_input(ScalarType::Text),
                surname: scalar_input(ScalarType::Text),
            },
            case_sensitive: false,
        },
        LookupOrCreateEntity::Subject => LookupOrCreateTarget::Subject {
            name: scalar_input(ScalarType::Text),
            case_sensitive: false,
            with_interrogation: true,
        },
        LookupOrCreateEntity::Incompat => LookupOrCreateTarget::Incompat {
            name: scalar_input(ScalarType::Text),
            subject: entity_input(EntityType::Subject),
            case_sensitive: false,
            default_minimum_free_slots: 1,
        },
        LookupOrCreateEntity::GroupList => LookupOrCreateTarget::GroupList {
            name: scalar_input(ScalarType::Text),
            case_sensitive: false,
            students_per_group_min: 2,
            students_per_group_max: 3,
            group_count: 16,
            prefilled: false,
        },
        LookupOrCreateEntity::WeekPattern => LookupOrCreateTarget::WeekPattern {
            name: scalar_input(ScalarType::Text),
            case_sensitive: false,
        },
    }
}

/// Default [`MacroKind::LookupOrCreate`] targeting `entity`.
#[allow(dead_code)]
pub fn default_lookup_or_create(
    entity: LookupOrCreateEntity,
    section: Section,
    available_vars: &[VarInfo],
    sheet: &Sheet,
    columns: &BTreeMap<PlanColId, LiveColumn>,
) -> MacroKind {
    MacroKind::LookupOrCreate {
        target: default_lookup_or_create_target(entity, section, available_vars, sheet, columns),
    }
}

/// Replaces any [`ValueInput::Unset`] slot in `kind` with [`default_input_for`].
#[allow(dead_code)]
pub fn resolve_unset_macro_inputs(
    kind: &mut MacroKind,
    section: Section,
    available_vars: &[VarInfo],
    sheet: &Sheet,
    columns: &BTreeMap<PlanColId, LiveColumn>,
) {
    let expected_types: Vec<BaseType> = kind
        .inputs()
        .into_iter()
        .map(|(_, expected)| expected.base_type)
        .collect();
    for (slot, base_type) in kind.inputs_mut().into_iter().zip(expected_types) {
        if slot.is_unset() {
            *slot = default_input_for(base_type, section, available_vars, sheet, columns);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::import_assistant::model::VarId;
    use crate::editor::import_assistant::model::tests::{pronote_plan, pronote_sheet};
    use chrono::{NaiveDate, NaiveTime};
    use collomatique_sheets::ColId;
    use collomatique_time::Weekday;

    fn synced_columns(sheet: &Sheet) -> BTreeMap<PlanColId, LiveColumn> {
        let mut plan = ImportPlan::new();
        plan.sync_columns(sheet);
        plan.columns().clone()
    }

    #[test]
    fn all_16_base_types_x_2_shapes_badges_and_tooltips() {
        for base in BaseType::ALL {
            let name = base_type_name(base);
            assert!(!name.is_empty());

            let opt = ValueType::Option(base);
            assert_eq!(format_type_badge(opt), format!("?{name}"));
            let opt_tip = type_badge_tooltip(opt);
            assert!(opt_tip.contains(name));
            assert!(opt_tip.contains("None"));

            let list = ValueType::List(base);
            assert_eq!(format_type_badge(list), format!("[{name}]"));
            let list_tip = type_badge_tooltip(list);
            assert!(list_tip.contains(name));
            assert!(list_tip.contains("produit cartésien"));
        }

        // Spot-check design v2 examples.
        assert_eq!(
            format_type_badge(ValueType::Option(BaseType::Entity(EntityType::Student))),
            "?Élève"
        );
        assert_eq!(
            format_type_badge(ValueType::List(BaseType::Entity(EntityType::Subject))),
            "[Matière]"
        );

        for entity in EntityType::ALL {
            assert!(!entity_plural_label(entity).is_empty());
            assert!(all_entities_python_hint(entity).starts_with("list(doc."));
        }
    }

    #[test]
    fn all_21_functions_catalog_defaults_and_summaries() {
        let sheet = pronote_sheet();
        let plan = pronote_plan();

        for kind in FunctionKind::ALL {
            let meta = function_meta(kind);
            assert_eq!(meta.kind, kind);
            assert!(!meta.label.is_empty());
            assert!(!meta.description.is_empty());
            assert!(!meta.python_hint.is_empty());
        }

        // For every BaseType, every compatible FunctionKind produces a matching return_base_type.
        for base in BaseType::ALL {
            let kinds = FunctionKind::for_base_type(base);
            assert!(!kinds.is_empty());
            for kind in kinds {
                let call =
                    default_function_call(kind, base, Section::PerRow, &[], &sheet, plan.columns());
                assert_eq!(call.kind(), kind);
                assert_eq!(call.return_base_type(), base);
                assert!(!function_python_hint(&call).is_empty());
                assert!(!summarize_function(&call, &plan, &sheet).is_empty());
            }
        }
    }

    #[test]
    fn all_19_actions_catalog_defaults_and_summaries() {
        let sheet = pronote_sheet();
        let plan = pronote_plan();
        let all_vars = plan.available_vars_before(Section::PerRow, plan.per_row.len());

        for kind in ActionKind::ALL {
            let meta = action_meta(kind);
            assert_eq!(meta.kind, kind);
            assert_eq!(meta.target_entity, kind.target_entity());
            assert!(!meta.label.is_empty());
            assert!(!meta.description.is_empty());
            assert!(!meta.python_hint.is_empty());

            let call =
                default_action_call(kind, Section::PerRow, &all_vars, &sheet, plan.columns());
            assert_eq!(call.kind(), kind);
            assert_eq!(call.target_entity(), kind.target_entity());

            let summary = summarize_action_step(&ActionStep { action: call }, &plan, &sheet);
            assert!(!summary.is_empty());
        }
    }

    #[test]
    fn default_input_for_preselects_valid_inputs_across_sections_and_sheets() {
        let sheet = pronote_sheet();
        let columns = synced_columns(&sheet);
        let empty_sheet = Sheet::new(Vec::new(), Vec::new()).unwrap();
        let empty_columns = BTreeMap::new();
        let first_col = first_sheet_plan_col_id(&sheet, &columns).unwrap();

        let vars = vec![
            VarInfo {
                id: VarId::new(1),
                name: String::from("p1"),
                value_type: ValueType::Option(BaseType::Entity(EntityType::Period)),
                section: Section::BeforeLoop,
                step_index: 0,
            },
            VarInfo {
                id: VarId::new(2),
                name: String::from("periodes"),
                value_type: ValueType::List(BaseType::Entity(EntityType::Period)),
                section: Section::BeforeLoop,
                step_index: 1,
            },
        ];

        // Entity with compatible vars -> most recent matching variable (`periodes`, not `p1`).
        assert_eq!(
            default_input_for(
                BaseType::Entity(EntityType::Period),
                Section::PerRow,
                &vars,
                &sheet,
                &columns,
            ),
            ValueInput::Variable(VarId::new(2))
        );
        assert_eq!(
            default_input_for(
                BaseType::Entity(EntityType::Period),
                Section::BeforeLoop,
                &vars,
                &empty_sheet,
                &empty_columns,
            ),
            ValueInput::Variable(VarId::new(2))
        );

        // Entity without compatible vars -> Unset (shows dimmed hint in picker).
        assert_eq!(
            default_input_for(
                BaseType::Entity(EntityType::Student),
                Section::PerRow,
                &vars,
                &sheet,
                &columns,
            ),
            ValueInput::Unset
        );

        // Scalar in PerRow with non-empty sheet -> first column.
        for scalar in ScalarType::ALL {
            assert_eq!(
                default_input_for(
                    BaseType::Scalar(scalar),
                    Section::PerRow,
                    &vars,
                    &sheet,
                    &columns,
                ),
                ValueInput::column(first_col)
            );
            // Scalar in PerRow with empty sheet -> default constant.
            assert_eq!(
                default_input_for(
                    BaseType::Scalar(scalar),
                    Section::PerRow,
                    &vars,
                    &empty_sheet,
                    &empty_columns,
                ),
                ValueInput::Constant(ConstantValue::default_for(scalar))
            );
            // Scalar in BeforeLoop (even with non-empty sheet) -> default constant.
            assert_eq!(
                default_input_for(
                    BaseType::Scalar(scalar),
                    Section::BeforeLoop,
                    &vars,
                    &sheet,
                    &columns,
                ),
                ValueInput::Constant(ConstantValue::default_for(scalar))
            );
        }
    }

    #[test]
    fn default_factories_prebind_most_recent_entity_and_keep_collomatique_defaults() {
        let sheet = pronote_sheet();
        let columns = synced_columns(&sheet);
        let empty_sheet = Sheet::new(Vec::new(), Vec::new()).unwrap();
        let empty_columns = BTreeMap::new();
        let first_col = first_sheet_plan_col_id(&sheet, &columns).unwrap();

        let vars = vec![
            VarInfo {
                id: VarId::new(1),
                name: String::from("p1"),
                value_type: ValueType::Option(BaseType::Entity(EntityType::Period)),
                section: Section::BeforeLoop,
                step_index: 0,
            },
            VarInfo {
                id: VarId::new(2),
                name: String::from("periodes"),
                value_type: ValueType::List(BaseType::Entity(EntityType::Period)),
                section: Section::BeforeLoop,
                step_index: 1,
            },
            VarInfo {
                id: VarId::new(3),
                name: String::from("eleve"),
                value_type: ValueType::Option(BaseType::Entity(EntityType::Student)),
                section: Section::PerRow,
                step_index: 0,
            },
            VarInfo {
                id: VarId::new(4),
                name: String::from("matieres"),
                value_type: ValueType::List(BaseType::Entity(EntityType::Subject)),
                section: Section::PerRow,
                step_index: 1,
            },
        ];

        // AssignStudentToSubject prebinds eleve, matieres, periodes and preserves assigned=true.
        assert_eq!(
            default_action_call(
                ActionKind::AssignStudentToSubject,
                Section::PerRow,
                &vars,
                &sheet,
                &columns,
            ),
            ActionCall::AssignStudentToSubject {
                student: ValueInput::Variable(VarId::new(3)),
                subject: ValueInput::Variable(VarId::new(4)),
                period: ValueInput::Variable(VarId::new(2)),
                assigned: ValueInput::Constant(ConstantValue::Bool(true)),
            }
        );

        // SetStudentEmail prebinds student and preselects first column in PerRow,
        // or empty Text constant in BeforeLoop / empty sheet.
        assert_eq!(
            default_action_call(
                ActionKind::SetStudentEmail,
                Section::PerRow,
                &vars,
                &sheet,
                &columns,
            ),
            ActionCall::SetStudentEmail {
                student: ValueInput::Variable(VarId::new(3)),
                email: ValueInput::column(first_col),
            }
        );
        assert_eq!(
            default_action_call(
                ActionKind::SetStudentEmail,
                Section::BeforeLoop,
                &vars,
                &sheet,
                &columns,
            ),
            ActionCall::SetStudentEmail {
                student: ValueInput::Variable(VarId::new(3)),
                email: ValueInput::Constant(ConstantValue::Text(String::new())),
            }
        );
        assert_eq!(
            default_action_call(
                ActionKind::SetStudentEmail,
                Section::PerRow,
                &vars,
                &empty_sheet,
                &empty_columns,
            ),
            ActionCall::SetStudentEmail {
                student: ValueInput::Variable(VarId::new(3)),
                email: ValueInput::Constant(ConstantValue::Text(String::new())),
            }
        );

        // AddIncompatTimeSlot preserves duration=60 while preselecting weekday & start_time.
        assert_eq!(
            default_action_call(
                ActionKind::AddIncompatTimeSlot,
                Section::PerRow,
                &vars,
                &sheet,
                &columns,
            ),
            ActionCall::AddIncompatTimeSlot {
                incompat: ValueInput::Unset,
                weekday: ValueInput::column(first_col),
                start_time: ValueInput::column(first_col),
                duration: ValueInput::Constant(ConstantValue::Duration(60)),
            }
        );
        assert_eq!(
            default_action_call(
                ActionKind::AddIncompatTimeSlot,
                Section::BeforeLoop,
                &vars,
                &sheet,
                &columns,
            ),
            ActionCall::AddIncompatTimeSlot {
                incompat: ValueInput::Unset,
                weekday: ValueInput::Constant(ConstantValue::default_for(ScalarType::Weekday)),
                start_time: ValueInput::Constant(ConstantValue::default_for(ScalarType::Time)),
                duration: ValueInput::Constant(ConstantValue::Duration(60)),
            }
        );

        // Verified Collomatique defaults on creation and lookup functions.
        assert_eq!(
            default_function_call(
                FunctionKind::CreateGroupList,
                BaseType::Entity(EntityType::GroupList),
                Section::PerRow,
                &[],
                &sheet,
                &columns,
            ),
            FunctionCall::CreateGroupList {
                name: ValueInput::column(first_col),
                students_per_group_min: 2,
                students_per_group_max: 3,
                group_count: 16,
                prefilled: false,
            }
        );
        assert_eq!(
            default_function_call(
                FunctionKind::CreateSubject,
                BaseType::Entity(EntityType::Subject),
                Section::BeforeLoop,
                &[],
                &sheet,
                &columns,
            ),
            FunctionCall::CreateSubject {
                name: ValueInput::Constant(ConstantValue::Text(String::new())),
                with_interrogation: true,
            }
        );
        assert_eq!(
            default_function_call(
                FunctionKind::LookupPeriod,
                BaseType::Entity(EntityType::Period),
                Section::PerRow,
                &[],
                &sheet,
                &columns,
            ),
            FunctionCall::LookupPeriod {
                rank: ValueInput::Constant(ConstantValue::Int(1)),
            }
        );
        assert_eq!(
            default_function_call(
                FunctionKind::CreatePeriod,
                BaseType::Entity(EntityType::Period),
                Section::PerRow,
                &[],
                &sheet,
                &columns,
            ),
            FunctionCall::CreatePeriod {
                week_count: ValueInput::Constant(ConstantValue::Int(10)),
            }
        );
        // Every scalar input across all default function & action calls is never Unset.
        for section in [Section::BeforeLoop, Section::PerRow] {
            for (s, cols) in [(&sheet, &columns), (&empty_sheet, &empty_columns)] {
                for base in BaseType::ALL {
                    for kind in FunctionKind::for_base_type(base) {
                        let call = default_function_call(kind, base, section, &vars, s, cols);
                        for (val, expected) in call.inputs() {
                            if expected.base_type.is_scalar() {
                                assert!(
                                    !val.is_unset(),
                                    "scalar input {:?} on {kind:?} should not be Unset",
                                    expected.field_label
                                );
                            }
                        }
                    }
                }
                for kind in ActionKind::ALL {
                    let call = default_action_call(kind, section, &vars, s, cols);
                    for (val, expected) in call.inputs() {
                        if expected.base_type.is_scalar() {
                            assert!(
                                !val.is_unset(),
                                "scalar input {:?} on {kind:?} should not be Unset",
                                expected.field_label
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn resolve_unset_inputs_replaces_only_unset_slots_with_defaults() {
        let sheet = pronote_sheet();
        let columns = synced_columns(&sheet);
        let first_col = PlanColId::new(1);
        let second_col = PlanColId::new(2);
        let vars = vec![VarInfo {
            id: VarId::new(10),
            name: String::from("matiere"),
            value_type: ValueType::Option(BaseType::Entity(EntityType::Subject)),
            section: Section::PerRow,
            step_index: 0,
        }];

        // FunctionCall: Unset subject resolves to var#10, Unset teacher stays Unset
        // (no Teacher var in scope), Unset weekday resolves to first_col,
        // while already-set start_time is left untouched.
        let mut fn_call = FunctionCall::CreateSlot {
            subject: ValueInput::Unset,
            teacher: ValueInput::Unset,
            weekday: ValueInput::Unset,
            start_time: ValueInput::column(second_col),
            default_extra_info: String::from("B12"),
            default_cost: 5,
        };
        resolve_unset_function_inputs(&mut fn_call, Section::PerRow, &vars, &sheet, &columns);
        assert_eq!(
            fn_call,
            FunctionCall::CreateSlot {
                subject: ValueInput::Variable(VarId::new(10)),
                teacher: ValueInput::Unset,
                weekday: ValueInput::column(first_col),
                start_time: ValueInput::column(second_col),
                default_extra_info: String::from("B12"),
                default_cost: 5,
            }
        );

        // ActionCall in BeforeLoop: Unset subject resolves to var#10, Unset student
        // stays Unset, Unset scalar resolves to default constant, while set slots remain.
        let mut act_call = ActionCall::SetStudentEmail {
            student: ValueInput::Unset,
            email: ValueInput::Unset,
        };
        resolve_unset_action_inputs(&mut act_call, Section::BeforeLoop, &vars, &sheet, &columns);
        assert_eq!(
            act_call,
            ActionCall::SetStudentEmail {
                student: ValueInput::Unset,
                email: ValueInput::Constant(ConstantValue::Text(String::new())),
            }
        );

        let mut act_keep = ActionCall::SetSubjectDuration {
            subject: ValueInput::Unset,
            duration: ValueInput::Constant(ConstantValue::Duration(90)),
        };
        resolve_unset_action_inputs(&mut act_keep, Section::PerRow, &vars, &sheet, &columns);
        assert_eq!(
            act_keep,
            ActionCall::SetSubjectDuration {
                subject: ValueInput::Variable(VarId::new(10)),
                duration: ValueInput::Constant(ConstantValue::Duration(90)),
            }
        );
    }

    #[test]
    fn enum_labels_and_formatting_helpers() {
        for part in NamePart::ALL {
            assert!(!name_part_label(part).is_empty());
        }
        for mode in FullNameSplitMode::ALL {
            assert!(!split_mode_label(mode).is_empty());
        }
        assert_eq!(section_label(Section::BeforeLoop), "Avant la boucle");
        assert_eq!(section_label(Section::PerRow), "Pour chaque ligne");
        assert_eq!(
            column_ref_mode_label(ColumnRefMode::ByHeader),
            "Par nom d'en-tête"
        );
        assert_eq!(
            column_ref_mode_label(ColumnRefMode::ByIndex),
            "Par numéro de colonne"
        );

        let sheet = Sheet::new(
            vec![
                (ColId::new(0), Some("Élèves".into())),
                (ColId::new(1), None),
                (ColId::new(2), Some("Option".into())),
                (ColId::new(3), Some("Option".into())),
            ],
            Vec::new(),
        )
        .unwrap();
        let columns = BTreeMap::from([
            (PlanColId::new(1), LiveColumn::Bound(ColId::new(0))),
            (PlanColId::new(2), LiveColumn::Bound(ColId::new(1))),
            (PlanColId::new(3), LiveColumn::Bound(ColId::new(99))),
            (
                PlanColId::new(4),
                LiveColumn::Unresolved(ColumnRef::ByHeader(String::from("Classe"))),
            ),
            (
                PlanColId::new(5),
                LiveColumn::Unresolved(ColumnRef::ByHeader(String::from("Option"))),
            ),
            (
                PlanColId::new(6),
                LiveColumn::Unresolved(ColumnRef::ByIndex(5)),
            ),
        ]);

        // Dropdown labels
        assert_eq!(
            format_plan_column_label(&sheet, &columns, PlanColId::new(1)),
            "Col. 1 — Élèves"
        );
        assert_eq!(
            format_plan_column_label(&sheet, &columns, PlanColId::new(2)),
            "Col. 2"
        );
        assert_eq!(
            format_plan_column_label(&sheet, &columns, PlanColId::new(3)),
            "Colonne absente (#100)"
        );
        assert_eq!(
            format_plan_column_label(&sheet, &columns, PlanColId::new(4)),
            "« Classe » (introuvable)"
        );
        assert_eq!(
            format_plan_column_label(&sheet, &columns, PlanColId::new(5)),
            "« Option » (ambiguë)"
        );
        assert_eq!(
            format_plan_column_label(&sheet, &columns, PlanColId::new(6)),
            "Col. 6 (introuvable)"
        );
        assert_eq!(
            format_plan_column_label(&sheet, &columns, PlanColId::new(77)),
            "Colonne inconnue (#77)"
        );

        // Short summary labels
        assert_eq!(
            format_plan_column_short(&sheet, &columns, PlanColId::new(1)),
            "col « Élèves »"
        );
        assert_eq!(
            format_plan_column_short(&sheet, &columns, PlanColId::new(2)),
            "col #2"
        );
        assert_eq!(
            format_plan_column_short(&sheet, &columns, PlanColId::new(3)),
            "col #100 (absente)"
        );
        assert_eq!(
            format_plan_column_short(&sheet, &columns, PlanColId::new(4)),
            "col « Classe » (introuvable)"
        );
        assert_eq!(
            format_plan_column_short(&sheet, &columns, PlanColId::new(5)),
            "col « Option » (ambiguë)"
        );
        assert_eq!(
            format_plan_column_short(&sheet, &columns, PlanColId::new(6)),
            "col #6 (introuvable)"
        );
        assert_eq!(
            format_plan_column_short(&sheet, &columns, PlanColId::new(77)),
            "col #77 (?)"
        );

        assert_eq!(
            format_constant(&ConstantValue::Text(String::from("Maths"))),
            "« Maths »"
        );
        assert_eq!(format_constant(&ConstantValue::Int(42)), "42");
        assert_eq!(format_constant(&ConstantValue::Bool(true)), "Vrai");
        assert_eq!(format_constant(&ConstantValue::Bool(false)), "Faux");
        assert_eq!(
            format_constant(&ConstantValue::Date(
                NaiveDate::from_ymd_opt(2026, 9, 7).unwrap()
            )),
            "07/09/2026"
        );
        assert_eq!(
            format_constant(&ConstantValue::Time(
                NaiveTime::from_hms_opt(14, 30, 0).unwrap()
            )),
            "14h30"
        );
        assert_eq!(format_constant(&ConstantValue::Duration(60)), "1h");
        assert_eq!(format_constant(&ConstantValue::Duration(90)), "1h30");
        assert_eq!(format_constant(&ConstantValue::Duration(45)), "45 min");
        assert_eq!(
            format_constant(&ConstantValue::Weekday(Weekday(chrono::Weekday::Thu))),
            "Jeudi"
        );
    }

    #[test]
    fn pronote_web_plan_summaries_are_concise_and_readable() {
        let sheet = pronote_sheet();
        let plan = pronote_plan();

        let before_summaries: Vec<String> = plan
            .before_loop
            .iter()
            .map(|s| summarize_step(s, &plan, &sheet))
            .collect();
        assert_eq!(
            before_summaries,
            vec![
                "p1 = Rechercher période(rang 1) puis Créer période(10 sem.)",
                "periodes = Toutes les périodes",
            ]
        );

        let per_row_summaries: Vec<String> = plan
            .per_row
            .iter()
            .map(|s| summarize_step(s, &plan, &sheet))
            .collect();
        assert_eq!(
            per_row_summaries,
            vec![
                "prenom = Prénom(col « Élèves »)",
                "nom = Nom(col « Élèves »)",
                "eleve = Rechercher élève(prenom, nom) puis Créer élève(prenom, nom)",
                "noms_options = Regrouper(col « Option 1 », col « Option 2 », col « Option 3 », col « Autres options »)",
                "matieres = Rechercher matière(noms_options) puis Créer matière(noms_options)",
                "Inscrire eleve en matieres (periodes)",
            ]
        );
    }

    #[test]
    fn anonymous_variable_step_summary_omits_assignment_prefix() {
        let sheet = pronote_sheet();
        let mut plan = ImportPlan::new();
        let anon_id = plan.alloc_var_id();
        let anon_step = Step::Variable(VariableStep {
            id: anon_id,
            name: None,
            base_type: BaseType::Entity(EntityType::Period),
            fallbacks: vec![
                FunctionCall::LookupPeriod {
                    rank: ValueInput::Constant(ConstantValue::Int(1)),
                },
                FunctionCall::CreatePeriod {
                    week_count: ValueInput::Constant(ConstantValue::Int(10)),
                },
            ],
        });
        plan.push_step(Section::BeforeLoop, anon_step.clone());

        assert_eq!(
            summarize_step(&anon_step, &plan, &sheet),
            "Rechercher période(rang 1) puis Créer période(10 sem.)"
        );
        assert_eq!(
            summarize_input(&ValueInput::Variable(anon_id), &plan, &sheet),
            "var#1 (sans nom)"
        );

        let c0 = plan.ensure_sheet_col(ColId::new(0));
        assert_eq!(
            summarize_input(&ValueInput::column(c0), &plan, &sheet),
            "col « Élèves »"
        );
        assert_eq!(
            summarize_input(&ValueInput::required_column(c0), &plan, &sheet),
            "col « Élèves » (obligatoire)"
        );
    }

    #[test]
    fn macro_catalog_labels_defaults_and_summaries() {
        let sheet = pronote_sheet();
        let mut plan = ImportPlan::new();
        plan.sync_columns(&sheet);
        let c0 = plan.ensure_sheet_col(ColId::new(0));
        let c1 = plan.ensure_sheet_col(ColId::new(1));

        let ensure = default_ensure_periods();
        assert_eq!(ensure, MacroKind::EnsurePeriods { week_count: 10 });
        assert_eq!(macro_kind_label(&ensure), "Périodes");
        assert_eq!(macro_default_var_name(&ensure), "periodes");

        let v_p = plan.alloc_var_id();
        let p_step = MacroStep {
            id: v_p,
            name: String::from("periodes"),
            kind: ensure,
        };
        plan.push_step(Section::BeforeLoop, Step::Macro(p_step.clone()));
        assert_eq!(
            summarize_macro_step(&p_step, &plan, &sheet),
            "Périodes existantes, sinon créer (10 sem.)"
        );
        assert_eq!(
            summarize_step(&Step::Macro(p_step), &plan, &sheet),
            "periodes = Périodes existantes, sinon créer (10 sem.)"
        );

        let v_s = plan.alloc_var_id();
        let stu_full = MacroStep {
            id: v_s,
            name: String::from("eleve"),
            kind: MacroKind::LookupOrCreate {
                target: LookupOrCreateTarget::Student {
                    name_input: PersonNameInput::FullName {
                        input: ValueInput::required_column(c0),
                        mode: FullNameSplitMode::UppercasePrefixSurname,
                        separator: String::from(","),
                    },
                    case_sensitive: false,
                },
            },
        };
        plan.push_step(Section::PerRow, Step::Macro(stu_full.clone()));
        assert_eq!(
            summarize_step(&Step::Macro(stu_full), &plan, &sheet),
            "eleve = Chercher ou créer élève(Nom complet : col « Élèves » (obligatoire))"
        );

        // Referencing a macro variable from a downstream step displays the macro's name.
        assert_eq!(
            summarize_input(&ValueInput::Variable(v_s), &plan, &sheet),
            "eleve"
        );
        assert_eq!(
            summarize_input(&ValueInput::Variable(v_p), &plan, &sheet),
            "periodes"
        );

        let available = plan.available_vars_before(Section::PerRow, 1);
        for entity in LookupOrCreateEntity::ALL {
            assert!(!lookup_or_create_entity_label(entity).is_empty());
            let kind = default_lookup_or_create(
                entity,
                Section::PerRow,
                &available,
                &sheet,
                plan.columns(),
            );
            assert_eq!(macro_kind_label(&kind), "Chercher ou créer");
            assert!(!macro_default_var_name(&kind).is_empty());
            let m = MacroStep {
                id: VarId::new(99),
                name: macro_default_var_name(&kind).to_owned(),
                kind,
            };
            let summary = summarize_macro_step(&m, &plan, &sheet);
            assert!(summary.starts_with("Chercher ou créer"));
        }

        // Check Subject without interrogation summary wording.
        let subj_no_int = MacroStep {
            id: VarId::new(100),
            name: String::from("mat"),
            kind: MacroKind::LookupOrCreate {
                target: LookupOrCreateTarget::Subject {
                    name: ValueInput::column(c1),
                    case_sensitive: false,
                    with_interrogation: false,
                },
            },
        };
        assert_eq!(
            summarize_macro_step(&subj_no_int, &plan, &sheet),
            "Chercher ou créer matière(col « Option 1 », sans colle)"
        );
    }
}
