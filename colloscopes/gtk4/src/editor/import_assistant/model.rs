//! Pure-Rust data model, type inference, and validation for Import Assistant v2.
//!
//! This module intentionally has no GTK, Relm4, or Libadwaita dependencies so
//! that plan manipulation, scoping, type inference, validation, and downstream
//! Python code generation can be tested without a display server.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{NaiveDate, NaiveTime, Timelike};
use collomatique_sheets::{ColId, HeaderLookupError, Sheet};
use collomatique_time::Weekday;
use serde::{Deserialize, Serialize};

// ============================================================================
// Closed type system
// ============================================================================

/// Scalar value types supported by the import assistant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScalarType {
    Text,
    Int,
    Float,
    Bool,
    Date,
    Time,
    Duration,
    Weekday,
}

impl ScalarType {
    #[allow(dead_code)]
    pub const ALL: [ScalarType; 8] = [
        ScalarType::Text,
        ScalarType::Int,
        ScalarType::Float,
        ScalarType::Bool,
        ScalarType::Date,
        ScalarType::Time,
        ScalarType::Duration,
        ScalarType::Weekday,
    ];

    pub fn french_name(self) -> &'static str {
        match self {
            ScalarType::Text => "Texte",
            ScalarType::Int => "Entier",
            ScalarType::Float => "Nombre",
            ScalarType::Bool => "Booléen",
            ScalarType::Date => "Date",
            ScalarType::Time => "Heure",
            ScalarType::Duration => "Durée",
            ScalarType::Weekday => "Jour",
        }
    }
}

/// Collomatique document entity types supported by the import assistant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EntityType {
    Student,
    Subject,
    Teacher,
    Slot,
    Incompat,
    GroupList,
    WeekPattern,
    Period,
}

impl EntityType {
    #[allow(dead_code)]
    pub const ALL: [EntityType; 8] = [
        EntityType::Student,
        EntityType::Subject,
        EntityType::Teacher,
        EntityType::Slot,
        EntityType::Incompat,
        EntityType::GroupList,
        EntityType::WeekPattern,
        EntityType::Period,
    ];

    pub fn french_name(self) -> &'static str {
        match self {
            EntityType::Student => "Élève",
            EntityType::Subject => "Matière",
            EntityType::Teacher => "Colleur",
            EntityType::Slot => "Créneau",
            EntityType::Incompat => "Incompatibilité",
            EntityType::GroupList => "Liste de groupes",
            EntityType::WeekPattern => "Motif de semaines",
            EntityType::Period => "Période",
        }
    }
}

/// Closed set of base types (8 scalars + 8 Collomatique entities).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BaseType {
    Scalar(ScalarType),
    Entity(EntityType),
}

impl BaseType {
    pub const ALL: [BaseType; 16] = [
        BaseType::Scalar(ScalarType::Text),
        BaseType::Scalar(ScalarType::Int),
        BaseType::Scalar(ScalarType::Float),
        BaseType::Scalar(ScalarType::Bool),
        BaseType::Scalar(ScalarType::Date),
        BaseType::Scalar(ScalarType::Time),
        BaseType::Scalar(ScalarType::Duration),
        BaseType::Scalar(ScalarType::Weekday),
        BaseType::Entity(EntityType::Student),
        BaseType::Entity(EntityType::Subject),
        BaseType::Entity(EntityType::Teacher),
        BaseType::Entity(EntityType::Slot),
        BaseType::Entity(EntityType::Incompat),
        BaseType::Entity(EntityType::GroupList),
        BaseType::Entity(EntityType::WeekPattern),
        BaseType::Entity(EntityType::Period),
    ];

    pub fn french_name(self) -> &'static str {
        match self {
            BaseType::Scalar(s) => s.french_name(),
            BaseType::Entity(e) => e.french_name(),
        }
    }

    #[allow(dead_code)]
    pub fn is_scalar(self) -> bool {
        matches!(self, BaseType::Scalar(_))
    }

    #[allow(dead_code)]
    pub fn is_entity(self) -> bool {
        matches!(self, BaseType::Entity(_))
    }

    pub fn as_scalar(self) -> Option<ScalarType> {
        match self {
            BaseType::Scalar(s) => Some(s),
            BaseType::Entity(_) => None,
        }
    }

    pub fn as_entity(self) -> Option<EntityType> {
        match self {
            BaseType::Scalar(_) => None,
            BaseType::Entity(e) => Some(e),
        }
    }
}

impl From<ScalarType> for BaseType {
    fn from(value: ScalarType) -> Self {
        BaseType::Scalar(value)
    }
}

impl From<EntityType> for BaseType {
    fn from(value: EntityType) -> Self {
        BaseType::Entity(value)
    }
}

/// The two value shapes in the import assistant: optional single value or flat
/// list of non-`None` values (never `List<Option<T>>` or `List<List<T>>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ValueType {
    Option(BaseType),
    List(BaseType),
}

impl ValueType {
    pub fn base_type(self) -> BaseType {
        match self {
            ValueType::Option(base) | ValueType::List(base) => base,
        }
    }

    #[allow(dead_code)]
    pub fn is_option(self) -> bool {
        matches!(self, ValueType::Option(_))
    }

    #[allow(dead_code)]
    pub fn is_list(self) -> bool {
        matches!(self, ValueType::List(_))
    }
}

// ============================================================================
// Identifiers, sections, column reference mode, constants, inputs
// ============================================================================

/// Stable identifier of a [`VariableStep`], monotonically allocated from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct VarId(u64);

impl VarId {
    pub const fn new(id: u64) -> Self {
        VarId(id)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Stable internal identifier of a column referenced by an [`ImportPlan`],
/// monotonically allocated from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PlanColId(u64);

impl PlanColId {
    #[allow(dead_code)]
    pub const fn new(id: u64) -> Self {
        PlanColId(id)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Portable column reference used for serialized plans and unresolved bindings.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ColumnRef {
    /// Column referenced by its header text (e.g. `row["Élèves"]`).
    ByHeader(String),
    /// Column referenced by its 0-based position in the sheet (matching `row[pos]`).
    ByIndex(usize),
}

/// Live binding of a [`PlanColId`] against the currently open [`Sheet`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LiveColumn {
    /// Bound to a physical column of the open [`Sheet`].
    Bound(ColId),
    /// Expected by a reloaded model but not uniquely found in the current [`Sheet`].
    Unresolved(ColumnRef),
}

/// Execution section of an [`ImportPlan`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Section {
    /// Executed once before iterating over rows (no access to sheet columns).
    BeforeLoop,
    /// Executed once per row inside `for row in sheet:`.
    PerRow,
}

/// How the generated Python script references columns of the input sheet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ColumnRefMode {
    /// Reference columns by their header text (e.g. `row["Élèves"]`).
    #[default]
    ByHeader,
    /// Reference columns by their 0-based position (e.g. `row[0]`).
    ByIndex,
}

/// A typed literal constant entered by the user.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ConstantValue {
    Text(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Date(NaiveDate),
    Time(NaiveTime),
    /// Duration in whole minutes.
    Duration(u32),
    Weekday(Weekday),
}

impl ConstantValue {
    pub fn scalar_type(&self) -> ScalarType {
        match self {
            ConstantValue::Text(_) => ScalarType::Text,
            ConstantValue::Int(_) => ScalarType::Int,
            ConstantValue::Float(_) => ScalarType::Float,
            ConstantValue::Bool(_) => ScalarType::Bool,
            ConstantValue::Date(_) => ScalarType::Date,
            ConstantValue::Time(_) => ScalarType::Time,
            ConstantValue::Duration(_) => ScalarType::Duration,
            ConstantValue::Weekday(_) => ScalarType::Weekday,
        }
    }

    pub fn default_for(scalar_type: ScalarType) -> Self {
        match scalar_type {
            ScalarType::Text => ConstantValue::Text(String::new()),
            ScalarType::Int => ConstantValue::Int(0),
            ScalarType::Float => ConstantValue::Float(0.0),
            ScalarType::Bool => ConstantValue::Bool(false),
            ScalarType::Date => ConstantValue::Date(
                NaiveDate::from_ymd_opt(2026, 9, 1).expect("2026-09-01 is a valid date"),
            ),
            ScalarType::Time => ConstantValue::Time(
                NaiveTime::from_hms_opt(8, 0, 0).expect("08:00:00 is a valid time"),
            ),
            ScalarType::Duration => ConstantValue::Duration(60),
            ScalarType::Weekday => ConstantValue::Weekday(Weekday(chrono::Weekday::Mon)),
        }
    }
}

/// One input slot of a [`FunctionCall`] or [`ActionCall`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum ValueInput {
    #[default]
    Unset,
    Column {
        id: PlanColId,
        #[serde(default)]
        required: bool,
    },
    Variable(VarId),
    Constant(ConstantValue),
}

#[allow(dead_code)]
impl ValueInput {
    /// Creates an optional (tolerated-when-absent) column input (`required: false`).
    pub fn column(id: PlanColId) -> Self {
        ValueInput::Column {
            id,
            required: false,
        }
    }

    /// Creates a required column input (`required: true`).
    pub fn required_column(id: PlanColId) -> Self {
        ValueInput::Column { id, required: true }
    }

    pub fn is_unset(&self) -> bool {
        matches!(self, ValueInput::Unset)
    }

    pub fn as_column(&self) -> Option<PlanColId> {
        match self {
            ValueInput::Column { id, .. } => Some(*id),
            _ => None,
        }
    }

    pub fn is_required_column(&self) -> bool {
        matches!(self, ValueInput::Column { required: true, .. })
    }

    pub fn as_variable(&self) -> Option<VarId> {
        match self {
            ValueInput::Variable(var_id) => Some(*var_id),
            _ => None,
        }
    }

    pub fn as_constant(&self) -> Option<&ConstantValue> {
        match self {
            ValueInput::Constant(c) => Some(c),
            _ => None,
        }
    }
}

/// Specification of one input parameter on a [`FunctionCall`] or [`ActionCall`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExpectedInputType {
    pub base_type: BaseType,
    pub field_label: &'static str,
    /// Whether passing a `List` variable here adds it to the step's Cartesian
    /// product iteration domain. `true` everywhere except `CombineToList`
    /// items, which concatenate/flatten directly into the output list.
    pub triggers_cartesian: bool,
}

// ============================================================================
// Functions (21 variants)
// ============================================================================

/// Which part of a full name to extract.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NamePart {
    Surname,
    Firstname,
}

impl NamePart {
    pub const ALL: [NamePart; 2] = [NamePart::Surname, NamePart::Firstname];
}

/// Strategy used by [`FunctionCall::SplitFullName`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FullNameSplitMode {
    /// Leading uppercase tokens form the surname (e.g. `"DUPONT DE LA TOUR Jean"`).
    UppercasePrefixSurname,
    /// Trailing uppercase tokens form the surname (e.g. `"Jean DUPONT DE LA TOUR"`).
    UppercaseSuffixSurname,
    /// Split on `separator`, surname before firstname (e.g. `"DUPONT, Jean"`).
    SeparatorSurnameFirst,
    /// Split on `separator`, firstname before surname (e.g. `"Jean, DUPONT"`).
    SeparatorFirstnameFirst,
}

impl FullNameSplitMode {
    pub const ALL: [FullNameSplitMode; 4] = [
        FullNameSplitMode::UppercasePrefixSurname,
        FullNameSplitMode::UppercaseSuffixSurname,
        FullNameSplitMode::SeparatorSurnameFirst,
        FullNameSplitMode::SeparatorFirstnameFirst,
    ];

    pub fn uses_separator(self) -> bool {
        matches!(
            self,
            FullNameSplitMode::SeparatorSurnameFirst | FullNameSplitMode::SeparatorFirstnameFirst
        )
    }
}

/// Discriminant for the 21 supported function primitives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FunctionKind {
    Value,
    SplitFullName,
    SplitText,
    CombineToList,
    Translate,
    AllEntities,
    LookupStudent,
    CreateStudent,
    LookupSubject,
    CreateSubject,
    LookupTeacher,
    CreateTeacher,
    CreateSlot,
    LookupIncompat,
    CreateIncompat,
    LookupGroupList,
    CreateGroupList,
    LookupWeekPattern,
    CreateWeekPattern,
    LookupPeriod,
    CreatePeriod,
}

impl FunctionKind {
    #[allow(dead_code)]
    pub const ALL: [FunctionKind; 21] = [
        FunctionKind::Value,
        FunctionKind::SplitFullName,
        FunctionKind::SplitText,
        FunctionKind::CombineToList,
        FunctionKind::Translate,
        FunctionKind::AllEntities,
        FunctionKind::LookupStudent,
        FunctionKind::CreateStudent,
        FunctionKind::LookupSubject,
        FunctionKind::CreateSubject,
        FunctionKind::LookupTeacher,
        FunctionKind::CreateTeacher,
        FunctionKind::CreateSlot,
        FunctionKind::LookupIncompat,
        FunctionKind::CreateIncompat,
        FunctionKind::LookupGroupList,
        FunctionKind::CreateGroupList,
        FunctionKind::LookupWeekPattern,
        FunctionKind::CreateWeekPattern,
        FunctionKind::LookupPeriod,
        FunctionKind::CreatePeriod,
    ];

    /// Whether evaluating this function modifies the Collomatique document.
    ///
    /// Returns `true` exclusively for entity-creation functions (`Create*`).
    pub fn has_side_effect(self) -> bool {
        match self {
            FunctionKind::CreateStudent
            | FunctionKind::CreateSubject
            | FunctionKind::CreateTeacher
            | FunctionKind::CreateSlot
            | FunctionKind::CreateIncompat
            | FunctionKind::CreateGroupList
            | FunctionKind::CreateWeekPattern
            | FunctionKind::CreatePeriod => true,
            FunctionKind::Value
            | FunctionKind::SplitFullName
            | FunctionKind::SplitText
            | FunctionKind::CombineToList
            | FunctionKind::Translate
            | FunctionKind::AllEntities
            | FunctionKind::LookupStudent
            | FunctionKind::LookupSubject
            | FunctionKind::LookupTeacher
            | FunctionKind::LookupIncompat
            | FunctionKind::LookupGroupList
            | FunctionKind::LookupWeekPattern
            | FunctionKind::LookupPeriod => false,
        }
    }

    /// Functions that can produce values of `base_type`, in UI display order.
    pub fn for_base_type(base_type: BaseType) -> Vec<FunctionKind> {
        match base_type {
            BaseType::Scalar(ScalarType::Text) => vec![
                FunctionKind::Value,
                FunctionKind::SplitFullName,
                FunctionKind::SplitText,
                FunctionKind::CombineToList,
                FunctionKind::Translate,
            ],
            BaseType::Scalar(_) => vec![
                FunctionKind::Value,
                FunctionKind::CombineToList,
                FunctionKind::Translate,
            ],
            BaseType::Entity(EntityType::Student) => vec![
                FunctionKind::LookupStudent,
                FunctionKind::CreateStudent,
                FunctionKind::AllEntities,
                FunctionKind::Value,
                FunctionKind::CombineToList,
            ],
            BaseType::Entity(EntityType::Subject) => vec![
                FunctionKind::LookupSubject,
                FunctionKind::CreateSubject,
                FunctionKind::AllEntities,
                FunctionKind::Value,
                FunctionKind::CombineToList,
            ],
            BaseType::Entity(EntityType::Teacher) => vec![
                FunctionKind::LookupTeacher,
                FunctionKind::CreateTeacher,
                FunctionKind::AllEntities,
                FunctionKind::Value,
                FunctionKind::CombineToList,
            ],
            BaseType::Entity(EntityType::Slot) => vec![
                FunctionKind::CreateSlot,
                FunctionKind::AllEntities,
                FunctionKind::Value,
                FunctionKind::CombineToList,
            ],
            BaseType::Entity(EntityType::Incompat) => vec![
                FunctionKind::LookupIncompat,
                FunctionKind::CreateIncompat,
                FunctionKind::AllEntities,
                FunctionKind::Value,
                FunctionKind::CombineToList,
            ],
            BaseType::Entity(EntityType::GroupList) => vec![
                FunctionKind::LookupGroupList,
                FunctionKind::CreateGroupList,
                FunctionKind::AllEntities,
                FunctionKind::Value,
                FunctionKind::CombineToList,
            ],
            BaseType::Entity(EntityType::WeekPattern) => vec![
                FunctionKind::LookupWeekPattern,
                FunctionKind::CreateWeekPattern,
                FunctionKind::AllEntities,
                FunctionKind::Value,
                FunctionKind::CombineToList,
            ],
            BaseType::Entity(EntityType::Period) => vec![
                FunctionKind::LookupPeriod,
                FunctionKind::CreatePeriod,
                FunctionKind::AllEntities,
                FunctionKind::Value,
                FunctionKind::CombineToList,
            ],
        }
    }
}

/// One function invocation in a [`VariableStep`]'s fallback chain.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum FunctionCall {
    /// Direct value read/conversion (column cell, variable, or constant).
    Value {
        base_type: BaseType,
        input: ValueInput,
    },
    /// Extracts surname or firstname from a full-name string.
    SplitFullName {
        input: ValueInput,
        part: NamePart,
        mode: FullNameSplitMode,
        separator: String,
    },
    /// Splits a text value into a `List<Text>` on `separator`.
    SplitText {
        input: ValueInput,
        separator: String,
        trim: bool,
    },
    /// Collects multiple columns, variables (optional or list), or constants
    /// into a single flat `List<base_type>`. Does not trigger Cartesian product.
    CombineToList {
        base_type: BaseType,
        items: Vec<ValueInput>,
    },
    /// Lookup table translating text values into typed scalar constants.
    Translate {
        output_type: ScalarType,
        input: ValueInput,
        entries: Vec<(String, ConstantValue)>,
        case_sensitive: bool,
    },
    /// Returns all existing entities of `entity_type` in the document as a list.
    AllEntities { entity_type: EntityType },

    /// Looks up a unique existing student by `(firstname, surname)`.
    LookupStudent {
        firstname: ValueInput,
        surname: ValueInput,
        case_sensitive: bool,
    },
    /// Creates a new student (`clm.StudentData(firstname, surname)`).
    CreateStudent {
        firstname: ValueInput,
        surname: ValueInput,
    },

    /// Looks up a unique existing subject by `name`.
    LookupSubject {
        name: ValueInput,
        case_sensitive: bool,
    },
    /// Creates a new subject (`clm.SubjectData(name, interrogation=...)`).
    CreateSubject {
        name: ValueInput,
        with_interrogation: bool,
    },

    /// Looks up a unique existing teacher by `(firstname, surname)`.
    LookupTeacher {
        firstname: ValueInput,
        surname: ValueInput,
        case_sensitive: bool,
    },
    /// Creates a new teacher (`clm.TeacherData(firstname, surname)`).
    CreateTeacher {
        firstname: ValueInput,
        surname: ValueInput,
    },

    /// Creates a new slot (`clm.SlotData(subject, teacher, weekday, start_time, ...)`).
    CreateSlot {
        subject: ValueInput,
        teacher: ValueInput,
        weekday: ValueInput,
        start_time: ValueInput,
        default_extra_info: String,
        default_cost: i32,
    },

    /// Looks up a unique existing incompatibility by `(name, subject)`.
    LookupIncompat {
        name: ValueInput,
        subject: ValueInput,
        case_sensitive: bool,
    },
    /// Creates a new incompatibility (`clm.IncompatData(name, subject, ...)`).
    CreateIncompat {
        name: ValueInput,
        subject: ValueInput,
        default_minimum_free_slots: u32,
    },

    /// Looks up a unique existing group list by `name`.
    LookupGroupList {
        name: ValueInput,
        case_sensitive: bool,
    },
    /// Creates a new group list (`clm.GroupListData(name, ...)`).
    CreateGroupList {
        name: ValueInput,
        students_per_group_min: u32,
        students_per_group_max: u32,
        group_count: u32,
        prefilled: bool,
    },

    /// Looks up a unique existing week pattern by `name`.
    LookupWeekPattern {
        name: ValueInput,
        case_sensitive: bool,
    },
    /// Creates a new week pattern (`clm.WeekPatternData(name)`).
    CreateWeekPattern { name: ValueInput },

    /// Looks up an existing period by 1-based rank (`1` = first period).
    LookupPeriod { rank: ValueInput },
    /// Creates a new period (`doc.periods.add(week_count)`).
    CreatePeriod { week_count: ValueInput },
}

impl FunctionCall {
    pub fn kind(&self) -> FunctionKind {
        match self {
            FunctionCall::Value { .. } => FunctionKind::Value,
            FunctionCall::SplitFullName { .. } => FunctionKind::SplitFullName,
            FunctionCall::SplitText { .. } => FunctionKind::SplitText,
            FunctionCall::CombineToList { .. } => FunctionKind::CombineToList,
            FunctionCall::Translate { .. } => FunctionKind::Translate,
            FunctionCall::AllEntities { .. } => FunctionKind::AllEntities,
            FunctionCall::LookupStudent { .. } => FunctionKind::LookupStudent,
            FunctionCall::CreateStudent { .. } => FunctionKind::CreateStudent,
            FunctionCall::LookupSubject { .. } => FunctionKind::LookupSubject,
            FunctionCall::CreateSubject { .. } => FunctionKind::CreateSubject,
            FunctionCall::LookupTeacher { .. } => FunctionKind::LookupTeacher,
            FunctionCall::CreateTeacher { .. } => FunctionKind::CreateTeacher,
            FunctionCall::CreateSlot { .. } => FunctionKind::CreateSlot,
            FunctionCall::LookupIncompat { .. } => FunctionKind::LookupIncompat,
            FunctionCall::CreateIncompat { .. } => FunctionKind::CreateIncompat,
            FunctionCall::LookupGroupList { .. } => FunctionKind::LookupGroupList,
            FunctionCall::CreateGroupList { .. } => FunctionKind::CreateGroupList,
            FunctionCall::LookupWeekPattern { .. } => FunctionKind::LookupWeekPattern,
            FunctionCall::CreateWeekPattern { .. } => FunctionKind::CreateWeekPattern,
            FunctionCall::LookupPeriod { .. } => FunctionKind::LookupPeriod,
            FunctionCall::CreatePeriod { .. } => FunctionKind::CreatePeriod,
        }
    }

    pub fn return_base_type(&self) -> BaseType {
        match self {
            FunctionCall::Value { base_type, .. } => *base_type,
            FunctionCall::SplitFullName { .. } | FunctionCall::SplitText { .. } => {
                BaseType::Scalar(ScalarType::Text)
            }
            FunctionCall::CombineToList { base_type, .. } => *base_type,
            FunctionCall::Translate { output_type, .. } => BaseType::Scalar(*output_type),
            FunctionCall::AllEntities { entity_type } => BaseType::Entity(*entity_type),
            FunctionCall::LookupStudent { .. } | FunctionCall::CreateStudent { .. } => {
                BaseType::Entity(EntityType::Student)
            }
            FunctionCall::LookupSubject { .. } | FunctionCall::CreateSubject { .. } => {
                BaseType::Entity(EntityType::Subject)
            }
            FunctionCall::LookupTeacher { .. } | FunctionCall::CreateTeacher { .. } => {
                BaseType::Entity(EntityType::Teacher)
            }
            FunctionCall::CreateSlot { .. } => BaseType::Entity(EntityType::Slot),
            FunctionCall::LookupIncompat { .. } | FunctionCall::CreateIncompat { .. } => {
                BaseType::Entity(EntityType::Incompat)
            }
            FunctionCall::LookupGroupList { .. } | FunctionCall::CreateGroupList { .. } => {
                BaseType::Entity(EntityType::GroupList)
            }
            FunctionCall::LookupWeekPattern { .. } | FunctionCall::CreateWeekPattern { .. } => {
                BaseType::Entity(EntityType::WeekPattern)
            }
            FunctionCall::LookupPeriod { .. } | FunctionCall::CreatePeriod { .. } => {
                BaseType::Entity(EntityType::Period)
            }
        }
    }

    /// Whether evaluating this function modifies the Collomatique document
    /// (true exclusively for `Create*` functions).
    pub fn has_side_effect(&self) -> bool {
        self.kind().has_side_effect()
    }

    /// Whether a single evaluation of this function yields a list of values
    /// (causing the owning variable step to always have [`ValueType::List`]).
    pub fn is_list_producer(&self) -> bool {
        matches!(
            self,
            FunctionCall::SplitText { .. }
                | FunctionCall::CombineToList { .. }
                | FunctionCall::AllEntities { .. }
        )
    }

    /// Ordered inputs of this function call along with their expected types.
    pub fn inputs(&self) -> Vec<(&ValueInput, ExpectedInputType)> {
        let cartesian = |base_type: BaseType, field_label: &'static str| ExpectedInputType {
            base_type,
            field_label,
            triggers_cartesian: true,
        };
        let scalar = |s: ScalarType, label: &'static str| cartesian(BaseType::Scalar(s), label);
        let entity = |e: EntityType, label: &'static str| cartesian(BaseType::Entity(e), label);

        match self {
            FunctionCall::Value { base_type, input } => {
                vec![(input, cartesian(*base_type, "Valeur"))]
            }
            FunctionCall::SplitFullName { input, .. } => {
                vec![(input, scalar(ScalarType::Text, "Nom complet"))]
            }
            FunctionCall::SplitText { input, .. } => {
                vec![(input, scalar(ScalarType::Text, "Texte"))]
            }
            FunctionCall::CombineToList { base_type, items } => items
                .iter()
                .map(|item| {
                    (
                        item,
                        ExpectedInputType {
                            base_type: *base_type,
                            field_label: "Élément",
                            triggers_cartesian: false,
                        },
                    )
                })
                .collect(),
            FunctionCall::Translate { input, .. } => {
                vec![(input, scalar(ScalarType::Text, "Valeur à traduire"))]
            }
            FunctionCall::AllEntities { .. } => Vec::new(),

            FunctionCall::LookupStudent {
                firstname, surname, ..
            }
            | FunctionCall::CreateStudent { firstname, surname } => vec![
                (firstname, scalar(ScalarType::Text, "Prénom")),
                (surname, scalar(ScalarType::Text, "Nom")),
            ],

            FunctionCall::LookupSubject { name, .. } | FunctionCall::CreateSubject { name, .. } => {
                vec![(name, scalar(ScalarType::Text, "Nom de la matière"))]
            }

            FunctionCall::LookupTeacher {
                firstname, surname, ..
            }
            | FunctionCall::CreateTeacher { firstname, surname } => vec![
                (firstname, scalar(ScalarType::Text, "Prénom")),
                (surname, scalar(ScalarType::Text, "Nom")),
            ],

            FunctionCall::CreateSlot {
                subject,
                teacher,
                weekday,
                start_time,
                ..
            } => vec![
                (subject, entity(EntityType::Subject, "Matière")),
                (teacher, entity(EntityType::Teacher, "Colleur")),
                (weekday, scalar(ScalarType::Weekday, "Jour")),
                (start_time, scalar(ScalarType::Time, "Heure de début")),
            ],

            FunctionCall::LookupIncompat { name, subject, .. }
            | FunctionCall::CreateIncompat { name, subject, .. } => vec![
                (name, scalar(ScalarType::Text, "Nom")),
                (subject, entity(EntityType::Subject, "Matière")),
            ],

            FunctionCall::LookupGroupList { name, .. }
            | FunctionCall::CreateGroupList { name, .. } => {
                vec![(name, scalar(ScalarType::Text, "Nom de la liste"))]
            }

            FunctionCall::LookupWeekPattern { name, .. }
            | FunctionCall::CreateWeekPattern { name } => {
                vec![(name, scalar(ScalarType::Text, "Nom du motif"))]
            }

            FunctionCall::LookupPeriod { rank } => {
                vec![(rank, scalar(ScalarType::Int, "Rang de la période"))]
            }
            FunctionCall::CreatePeriod { week_count } => {
                vec![(week_count, scalar(ScalarType::Int, "Nombre de semaines"))]
            }
        }
    }

    /// Mutable references to the inputs of this function call, in the exact
    /// same order as [`FunctionCall::inputs`].
    pub fn inputs_mut(&mut self) -> Vec<&mut ValueInput> {
        match self {
            FunctionCall::Value { input, .. }
            | FunctionCall::SplitFullName { input, .. }
            | FunctionCall::SplitText { input, .. }
            | FunctionCall::Translate { input, .. } => vec![input],

            FunctionCall::CombineToList { items, .. } => items.iter_mut().collect(),
            FunctionCall::AllEntities { .. } => Vec::new(),

            FunctionCall::LookupStudent {
                firstname, surname, ..
            }
            | FunctionCall::CreateStudent { firstname, surname }
            | FunctionCall::LookupTeacher {
                firstname, surname, ..
            }
            | FunctionCall::CreateTeacher { firstname, surname } => vec![firstname, surname],

            FunctionCall::LookupSubject { name, .. }
            | FunctionCall::CreateSubject { name, .. }
            | FunctionCall::LookupGroupList { name, .. }
            | FunctionCall::CreateGroupList { name, .. }
            | FunctionCall::LookupWeekPattern { name, .. }
            | FunctionCall::CreateWeekPattern { name } => vec![name],

            FunctionCall::CreateSlot {
                subject,
                teacher,
                weekday,
                start_time,
                ..
            } => vec![subject, teacher, weekday, start_time],

            FunctionCall::LookupIncompat { name, subject, .. }
            | FunctionCall::CreateIncompat { name, subject, .. } => vec![name, subject],

            FunctionCall::LookupPeriod { rank } => vec![rank],
            FunctionCall::CreatePeriod { week_count } => vec![week_count],
        }
    }
}

// ============================================================================
// Actions (19 variants: Student 4, Subject 5, Teacher 3, Slot 3, Incompat 3, GroupList 1)
// ============================================================================

/// Discriminant for the 19 supported Collomatique side-effect actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ActionKind {
    // Student (4)
    SetStudentEmail,
    SetStudentTel,
    SetStudentExcludedPeriod,
    AssignStudentToSubject,
    // Subject (5)
    AssociateSubjectGroupList,
    SetSubjectPeriodStatus,
    SetSubjectWeekPattern,
    SetSubjectDuration,
    SetSubjectPeriodicity,
    // Teacher (3)
    SetTeacherEmail,
    SetTeacherTel,
    AttachTeacherToSubject,
    // Slot (3)
    SetSlotExtraInfo,
    SetSlotWeekPattern,
    SetSlotCost,
    // Incompat (3)
    AddIncompatTimeSlot,
    SetIncompatWeekPattern,
    SetIncompatMinFreeSlots,
    // GroupList (1)
    AddStudentToGroup,
}

impl ActionKind {
    pub const ALL: [ActionKind; 19] = [
        // Student (4)
        ActionKind::SetStudentEmail,
        ActionKind::SetStudentTel,
        ActionKind::SetStudentExcludedPeriod,
        ActionKind::AssignStudentToSubject,
        // Subject (5)
        ActionKind::AssociateSubjectGroupList,
        ActionKind::SetSubjectPeriodStatus,
        ActionKind::SetSubjectWeekPattern,
        ActionKind::SetSubjectDuration,
        ActionKind::SetSubjectPeriodicity,
        // Teacher (3)
        ActionKind::SetTeacherEmail,
        ActionKind::SetTeacherTel,
        ActionKind::AttachTeacherToSubject,
        // Slot (3)
        ActionKind::SetSlotExtraInfo,
        ActionKind::SetSlotWeekPattern,
        ActionKind::SetSlotCost,
        // Incompat (3)
        ActionKind::AddIncompatTimeSlot,
        ActionKind::SetIncompatWeekPattern,
        ActionKind::SetIncompatMinFreeSlots,
        // GroupList (1)
        ActionKind::AddStudentToGroup,
    ];

    pub fn target_entity(self) -> EntityType {
        match self {
            ActionKind::SetStudentEmail
            | ActionKind::SetStudentTel
            | ActionKind::SetStudentExcludedPeriod
            | ActionKind::AssignStudentToSubject => EntityType::Student,

            ActionKind::AssociateSubjectGroupList
            | ActionKind::SetSubjectPeriodStatus
            | ActionKind::SetSubjectWeekPattern
            | ActionKind::SetSubjectDuration
            | ActionKind::SetSubjectPeriodicity => EntityType::Subject,

            ActionKind::SetTeacherEmail
            | ActionKind::SetTeacherTel
            | ActionKind::AttachTeacherToSubject => EntityType::Teacher,

            ActionKind::SetSlotExtraInfo
            | ActionKind::SetSlotWeekPattern
            | ActionKind::SetSlotCost => EntityType::Slot,

            ActionKind::AddIncompatTimeSlot
            | ActionKind::SetIncompatWeekPattern
            | ActionKind::SetIncompatMinFreeSlots => EntityType::Incompat,

            ActionKind::AddStudentToGroup => EntityType::GroupList,
        }
    }

    pub fn for_entity(entity: EntityType) -> Vec<ActionKind> {
        ActionKind::ALL
            .into_iter()
            .filter(|kind| kind.target_entity() == entity)
            .collect()
    }
}

/// One side-effect action modifying the Collomatique document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ActionCall {
    // Student (4)
    SetStudentEmail {
        student: ValueInput,
        email: ValueInput,
    },
    SetStudentTel {
        student: ValueInput,
        tel: ValueInput,
    },
    SetStudentExcludedPeriod {
        student: ValueInput,
        period: ValueInput,
        excluded: ValueInput,
    },
    AssignStudentToSubject {
        student: ValueInput,
        subject: ValueInput,
        period: ValueInput,
        assigned: ValueInput,
    },

    // Subject (5)
    AssociateSubjectGroupList {
        period: ValueInput,
        subject: ValueInput,
        group_list: ValueInput,
    },
    SetSubjectPeriodStatus {
        subject: ValueInput,
        period: ValueInput,
        active: ValueInput,
    },
    SetSubjectWeekPattern {
        subject: ValueInput,
        week_pattern: ValueInput,
    },
    SetSubjectDuration {
        subject: ValueInput,
        duration: ValueInput,
    },
    SetSubjectPeriodicity {
        subject: ValueInput,
        every_n_weeks: ValueInput,
    },

    // Teacher (3)
    SetTeacherEmail {
        teacher: ValueInput,
        email: ValueInput,
    },
    SetTeacherTel {
        teacher: ValueInput,
        tel: ValueInput,
    },
    AttachTeacherToSubject {
        teacher: ValueInput,
        subject: ValueInput,
    },

    // Slot (3)
    SetSlotExtraInfo {
        slot: ValueInput,
        extra_info: ValueInput,
    },
    SetSlotWeekPattern {
        slot: ValueInput,
        week_pattern: ValueInput,
    },
    SetSlotCost {
        slot: ValueInput,
        cost: ValueInput,
    },

    // Incompat (3)
    AddIncompatTimeSlot {
        incompat: ValueInput,
        weekday: ValueInput,
        start_time: ValueInput,
        duration: ValueInput,
    },
    SetIncompatWeekPattern {
        incompat: ValueInput,
        week_pattern: ValueInput,
    },
    SetIncompatMinFreeSlots {
        incompat: ValueInput,
        min_free_slots: ValueInput,
    },

    // GroupList (1)
    AddStudentToGroup {
        group_list: ValueInput,
        group_name: ValueInput,
        student: ValueInput,
    },
}

impl ActionCall {
    pub fn kind(&self) -> ActionKind {
        match self {
            ActionCall::SetStudentEmail { .. } => ActionKind::SetStudentEmail,
            ActionCall::SetStudentTel { .. } => ActionKind::SetStudentTel,
            ActionCall::SetStudentExcludedPeriod { .. } => ActionKind::SetStudentExcludedPeriod,
            ActionCall::AssignStudentToSubject { .. } => ActionKind::AssignStudentToSubject,
            ActionCall::AssociateSubjectGroupList { .. } => ActionKind::AssociateSubjectGroupList,
            ActionCall::SetSubjectPeriodStatus { .. } => ActionKind::SetSubjectPeriodStatus,
            ActionCall::SetSubjectWeekPattern { .. } => ActionKind::SetSubjectWeekPattern,
            ActionCall::SetSubjectDuration { .. } => ActionKind::SetSubjectDuration,
            ActionCall::SetSubjectPeriodicity { .. } => ActionKind::SetSubjectPeriodicity,
            ActionCall::SetTeacherEmail { .. } => ActionKind::SetTeacherEmail,
            ActionCall::SetTeacherTel { .. } => ActionKind::SetTeacherTel,
            ActionCall::AttachTeacherToSubject { .. } => ActionKind::AttachTeacherToSubject,
            ActionCall::SetSlotExtraInfo { .. } => ActionKind::SetSlotExtraInfo,
            ActionCall::SetSlotWeekPattern { .. } => ActionKind::SetSlotWeekPattern,
            ActionCall::SetSlotCost { .. } => ActionKind::SetSlotCost,
            ActionCall::AddIncompatTimeSlot { .. } => ActionKind::AddIncompatTimeSlot,
            ActionCall::SetIncompatWeekPattern { .. } => ActionKind::SetIncompatWeekPattern,
            ActionCall::SetIncompatMinFreeSlots { .. } => ActionKind::SetIncompatMinFreeSlots,
            ActionCall::AddStudentToGroup { .. } => ActionKind::AddStudentToGroup,
        }
    }

    pub fn target_entity(&self) -> EntityType {
        self.kind().target_entity()
    }

    /// Ordered inputs of this action along with their expected types.
    pub fn inputs(&self) -> Vec<(&ValueInput, ExpectedInputType)> {
        let scalar = |s: ScalarType, field_label: &'static str| ExpectedInputType {
            base_type: BaseType::Scalar(s),
            field_label,
            triggers_cartesian: true,
        };
        let entity = |e: EntityType, field_label: &'static str| ExpectedInputType {
            base_type: BaseType::Entity(e),
            field_label,
            triggers_cartesian: true,
        };

        match self {
            ActionCall::SetStudentEmail { student, email } => vec![
                (student, entity(EntityType::Student, "Élève")),
                (email, scalar(ScalarType::Text, "E-mail")),
            ],
            ActionCall::SetStudentTel { student, tel } => vec![
                (student, entity(EntityType::Student, "Élève")),
                (tel, scalar(ScalarType::Text, "Téléphone")),
            ],
            ActionCall::SetStudentExcludedPeriod {
                student,
                period,
                excluded,
            } => vec![
                (student, entity(EntityType::Student, "Élève")),
                (period, entity(EntityType::Period, "Période")),
                (excluded, scalar(ScalarType::Bool, "Exclure")),
            ],
            ActionCall::AssignStudentToSubject {
                student,
                subject,
                period,
                assigned,
            } => vec![
                (student, entity(EntityType::Student, "Élève")),
                (subject, entity(EntityType::Subject, "Matière")),
                (period, entity(EntityType::Period, "Période")),
                (assigned, scalar(ScalarType::Bool, "Inscrit")),
            ],

            ActionCall::AssociateSubjectGroupList {
                period,
                subject,
                group_list,
            } => vec![
                (period, entity(EntityType::Period, "Période")),
                (subject, entity(EntityType::Subject, "Matière")),
                (
                    group_list,
                    entity(EntityType::GroupList, "Liste de groupes"),
                ),
            ],
            ActionCall::SetSubjectPeriodStatus {
                subject,
                period,
                active,
            } => vec![
                (subject, entity(EntityType::Subject, "Matière")),
                (period, entity(EntityType::Period, "Période")),
                (active, scalar(ScalarType::Bool, "Active")),
            ],
            ActionCall::SetSubjectWeekPattern {
                subject,
                week_pattern,
            } => vec![
                (subject, entity(EntityType::Subject, "Matière")),
                (
                    week_pattern,
                    entity(EntityType::WeekPattern, "Motif de semaines"),
                ),
            ],
            ActionCall::SetSubjectDuration { subject, duration } => vec![
                (subject, entity(EntityType::Subject, "Matière")),
                (duration, scalar(ScalarType::Duration, "Durée")),
            ],
            ActionCall::SetSubjectPeriodicity {
                subject,
                every_n_weeks,
            } => vec![
                (subject, entity(EntityType::Subject, "Matière")),
                (
                    every_n_weeks,
                    scalar(ScalarType::Int, "Toutes les N semaines"),
                ),
            ],

            ActionCall::SetTeacherEmail { teacher, email } => vec![
                (teacher, entity(EntityType::Teacher, "Colleur")),
                (email, scalar(ScalarType::Text, "E-mail")),
            ],
            ActionCall::SetTeacherTel { teacher, tel } => vec![
                (teacher, entity(EntityType::Teacher, "Colleur")),
                (tel, scalar(ScalarType::Text, "Téléphone")),
            ],
            ActionCall::AttachTeacherToSubject { teacher, subject } => vec![
                (teacher, entity(EntityType::Teacher, "Colleur")),
                (subject, entity(EntityType::Subject, "Matière")),
            ],

            ActionCall::SetSlotExtraInfo { slot, extra_info } => vec![
                (slot, entity(EntityType::Slot, "Créneau")),
                (extra_info, scalar(ScalarType::Text, "Salle / information")),
            ],
            ActionCall::SetSlotWeekPattern { slot, week_pattern } => vec![
                (slot, entity(EntityType::Slot, "Créneau")),
                (
                    week_pattern,
                    entity(EntityType::WeekPattern, "Motif de semaines"),
                ),
            ],
            ActionCall::SetSlotCost { slot, cost } => vec![
                (slot, entity(EntityType::Slot, "Créneau")),
                (cost, scalar(ScalarType::Int, "Coût")),
            ],

            ActionCall::AddIncompatTimeSlot {
                incompat,
                weekday,
                start_time,
                duration,
            } => vec![
                (incompat, entity(EntityType::Incompat, "Incompatibilité")),
                (weekday, scalar(ScalarType::Weekday, "Jour")),
                (start_time, scalar(ScalarType::Time, "Heure de début")),
                (duration, scalar(ScalarType::Duration, "Durée")),
            ],
            ActionCall::SetIncompatWeekPattern {
                incompat,
                week_pattern,
            } => vec![
                (incompat, entity(EntityType::Incompat, "Incompatibilité")),
                (
                    week_pattern,
                    entity(EntityType::WeekPattern, "Motif de semaines"),
                ),
            ],
            ActionCall::SetIncompatMinFreeSlots {
                incompat,
                min_free_slots,
            } => vec![
                (incompat, entity(EntityType::Incompat, "Incompatibilité")),
                (
                    min_free_slots,
                    scalar(ScalarType::Int, "Nb min de créneaux libres"),
                ),
            ],

            ActionCall::AddStudentToGroup {
                group_list,
                group_name,
                student,
            } => vec![
                (
                    group_list,
                    entity(EntityType::GroupList, "Liste de groupes"),
                ),
                (group_name, scalar(ScalarType::Text, "Nom du groupe")),
                (student, entity(EntityType::Student, "Élève")),
            ],
        }
    }

    /// Mutable references to the inputs of this action, in the exact same
    /// order as [`ActionCall::inputs`].
    pub fn inputs_mut(&mut self) -> Vec<&mut ValueInput> {
        match self {
            ActionCall::SetStudentEmail { student, email } => vec![student, email],
            ActionCall::SetStudentTel { student, tel } => vec![student, tel],
            ActionCall::SetStudentExcludedPeriod {
                student,
                period,
                excluded,
            } => vec![student, period, excluded],
            ActionCall::AssignStudentToSubject {
                student,
                subject,
                period,
                assigned,
            } => vec![student, subject, period, assigned],

            ActionCall::AssociateSubjectGroupList {
                period,
                subject,
                group_list,
            } => vec![period, subject, group_list],
            ActionCall::SetSubjectPeriodStatus {
                subject,
                period,
                active,
            } => vec![subject, period, active],
            ActionCall::SetSubjectWeekPattern {
                subject,
                week_pattern,
            } => vec![subject, week_pattern],
            ActionCall::SetSubjectDuration { subject, duration } => vec![subject, duration],
            ActionCall::SetSubjectPeriodicity {
                subject,
                every_n_weeks,
            } => vec![subject, every_n_weeks],

            ActionCall::SetTeacherEmail { teacher, email } => vec![teacher, email],
            ActionCall::SetTeacherTel { teacher, tel } => vec![teacher, tel],
            ActionCall::AttachTeacherToSubject { teacher, subject } => vec![teacher, subject],

            ActionCall::SetSlotExtraInfo { slot, extra_info } => vec![slot, extra_info],
            ActionCall::SetSlotWeekPattern { slot, week_pattern } => vec![slot, week_pattern],
            ActionCall::SetSlotCost { slot, cost } => vec![slot, cost],

            ActionCall::AddIncompatTimeSlot {
                incompat,
                weekday,
                start_time,
                duration,
            } => vec![incompat, weekday, start_time, duration],
            ActionCall::SetIncompatWeekPattern {
                incompat,
                week_pattern,
            } => vec![incompat, week_pattern],
            ActionCall::SetIncompatMinFreeSlots {
                incompat,
                min_free_slots,
            } => vec![incompat, min_free_slots],

            ActionCall::AddStudentToGroup {
                group_list,
                group_name,
                student,
            } => vec![group_list, group_name, student],
        }
    }
}

// ============================================================================
// Steps & ImportPlan
// ============================================================================

/// A variable step (named, or anonymous when `name` is `None` for
/// side-effect-only steps) with an ordered fallback chain of functions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VariableStep {
    pub id: VarId,
    pub name: Option<String>,
    pub base_type: BaseType,
    pub fallbacks: Vec<FunctionCall>,
}

fn list_domain_from_inputs<'a>(
    inputs: impl IntoIterator<Item = (&'a ValueInput, ExpectedInputType)>,
    var_types: &BTreeMap<VarId, ValueType>,
) -> Vec<VarId> {
    let mut domain = Vec::new();
    for (input, expected) in inputs {
        if !expected.triggers_cartesian {
            continue;
        }
        if let ValueInput::Variable(var_id) = input
            && matches!(var_types.get(var_id), Some(ValueType::List(_)))
            && !domain.contains(var_id)
        {
            domain.push(*var_id);
        }
    }
    domain
}

impl VariableStep {
    /// Whether at least one fallback in this step modifies the Collomatique
    /// document (i.e. contains a `Create*` function).
    pub fn has_side_effect(&self) -> bool {
        self.fallbacks.iter().any(|f| f.has_side_effect())
    }

    /// Infers the [`ValueType`] (`Option` vs `List`) of this variable given
    /// the types of variables currently in scope.
    pub fn infer_value_type(&self, var_types: &BTreeMap<VarId, ValueType>) -> ValueType {
        let is_list = self.fallbacks.iter().any(|f| f.is_list_producer())
            || !list_domain_from_inputs(self.fallbacks.iter().flat_map(|f| f.inputs()), var_types)
                .is_empty();
        if is_list {
            ValueType::List(self.base_type)
        } else {
            ValueType::Option(self.base_type)
        }
    }
}

/// A side-effect action step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionStep {
    pub action: ActionCall,
}

/// One ordered step in either section of an [`ImportPlan`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Step {
    Variable(VariableStep),
    Action(ActionStep),
}

impl Step {
    /// All inputs referenced by this step in evaluation order.
    pub fn inputs(&self) -> Vec<(&ValueInput, ExpectedInputType)> {
        match self {
            Step::Variable(var) => var.fallbacks.iter().flat_map(|f| f.inputs()).collect(),
            Step::Action(act) => act.action.inputs(),
        }
    }

    /// Distinct `List` variables that trigger Cartesian-product iteration for
    /// this step, in first-appearance order.
    pub fn list_domain(&self, var_types: &BTreeMap<VarId, ValueType>) -> Vec<VarId> {
        list_domain_from_inputs(self.inputs(), var_types)
    }
}

/// Summary of an in-scope variable, used by UI pickers and validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VarInfo {
    pub id: VarId,
    pub name: String,
    pub value_type: ValueType,
    pub section: Section,
    pub step_index: usize,
}

/// Severity of a plan validation diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
}

/// Where a diagnostic originates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticLocation {
    Plan,
    Step { section: Section, index: usize },
}

/// One validation finding on an [`ImportPlan`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanDiagnostic {
    pub location: DiagnosticLocation,
    pub severity: DiagnosticSeverity,
    pub message: String,
}

fn default_next_id() -> u64 {
    1
}

/// Complete configuration of an Import Assistant v2 script.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportPlan {
    pub column_ref_mode: ColumnRefMode,
    pub transaction_label: String,
    pub before_loop: Vec<Step>,
    pub per_row: Vec<Step>,
    #[serde(skip)]
    columns: BTreeMap<PlanColId, LiveColumn>,
    next_var_id: u64,
    #[serde(skip, default = "default_next_id")]
    next_col_id: u64,
}

impl Default for ImportPlan {
    fn default() -> Self {
        Self::new()
    }
}

impl ImportPlan {
    pub fn new() -> Self {
        ImportPlan {
            column_ref_mode: ColumnRefMode::default(),
            transaction_label: String::from("Importation"),
            before_loop: Vec::new(),
            per_row: Vec::new(),
            columns: BTreeMap::new(),
            next_var_id: 1,
            next_col_id: 1,
        }
    }

    /// Allocates a fresh monotonically increasing [`VarId`] starting at 1.
    pub fn alloc_var_id(&mut self) -> VarId {
        let id = VarId(self.next_var_id);
        self.next_var_id = self.next_var_id.saturating_add(1);
        id
    }

    /// Allocates a fresh monotonically increasing [`PlanColId`] starting at 1.
    pub fn alloc_col_id(&mut self) -> PlanColId {
        let id = PlanColId(self.next_col_id);
        self.next_col_id = self.next_col_id.saturating_add(1);
        id
    }

    /// Returns the live column binding table (`PlanColId -> LiveColumn`).
    pub fn columns(&self) -> &BTreeMap<PlanColId, LiveColumn> {
        &self.columns
    }

    /// Looks up the [`LiveColumn`] binding for `id`.
    #[allow(dead_code)]
    pub fn live_column(&self, id: PlanColId) -> Option<&LiveColumn> {
        self.columns.get(&id)
    }

    /// Finds an existing [`PlanColId`] bound to `col_id`, choosing the lowest
    /// [`PlanColId`] deterministically if multiple entries bind the same column.
    pub fn plan_col_id_for_sheet_col(&self, col_id: ColId) -> Option<PlanColId> {
        self.columns
            .iter()
            .find_map(|(plan_col_id, live)| match live {
                LiveColumn::Bound(bound) if *bound == col_id => Some(*plan_col_id),
                _ => None,
            })
    }

    /// Returns the existing [`PlanColId`] bound to `col_id`, or allocates a new
    /// one bound to `col_id`.
    pub fn ensure_sheet_col(&mut self, col_id: ColId) -> PlanColId {
        if let Some(existing) = self.plan_col_id_for_sheet_col(col_id) {
            return existing;
        }
        let id = self.alloc_col_id();
        self.columns.insert(id, LiveColumn::Bound(col_id));
        id
    }

    /// Synchronizes the live column table against `sheet`:
    ///
    /// 1. Re-attempts resolution of every [`LiveColumn::Unresolved`] entry
    ///    against `sheet`, promoting it to [`LiveColumn::Bound`] when uniquely
    ///    matched.
    /// 2. Ensures every column currently present in `sheet` has a bound
    ///    [`PlanColId`].
    ///
    /// Existing entries (including bound columns currently absent from `sheet`
    /// or still-unresolved entries) are intentionally kept during editing so
    /// round-trips across Panel 1 ↔ Panel 2 never lose bindings.
    pub fn sync_columns(&mut self, sheet: &Sheet) {
        for live in self.columns.values_mut() {
            let resolved = match live {
                LiveColumn::Unresolved(ColumnRef::ByHeader(header)) => {
                    sheet.column_with_header(header).ok()
                }
                LiveColumn::Unresolved(ColumnRef::ByIndex(pos)) => sheet.column_id_at(*pos),
                LiveColumn::Bound(_) => None,
            };
            if let Some(col_id) = resolved {
                *live = LiveColumn::Bound(col_id);
            }
        }
        for col_id in sheet.column_ids() {
            self.ensure_sheet_col(col_id);
        }
    }

    /// Ensures `next_var_id` and `next_col_id` are at least `1` and strictly
    /// greater than every identifier already present in the plan.
    pub(crate) fn ensure_next_id_invariants(&mut self) {
        let mut next_var = self.next_var_id.max(1);
        let mut next_col = self.next_col_id.max(1);
        for step in self.before_loop.iter().chain(self.per_row.iter()) {
            if let Step::Variable(var) = step
                && var.id.get() >= next_var
            {
                next_var = var.id.get().saturating_add(1);
            }
            for (input, _) in step.inputs() {
                match input {
                    ValueInput::Column {
                        id: plan_col_id, ..
                    } if plan_col_id.get() >= next_col => {
                        next_col = plan_col_id.get().saturating_add(1);
                    }
                    ValueInput::Variable(var_id) if var_id.get() >= next_var => {
                        next_var = var_id.get().saturating_add(1);
                    }
                    _ => {}
                }
            }
        }
        for plan_col_id in self.columns.keys() {
            if plan_col_id.get() >= next_col {
                next_col = plan_col_id.get().saturating_add(1);
            }
        }
        self.next_var_id = next_var;
        self.next_col_id = next_col;
    }

    /// Replaces the live column table by binding each serialized
    /// `(PlanColId, ColumnRef)` pair against `sheet` (`Bound` when uniquely
    /// matched, `Unresolved` otherwise), advancing `next_col_id` past all seen
    /// identifiers, and then syncing all remaining columns of `sheet`.
    pub fn bind_serialized_columns(
        &mut self,
        serialized: BTreeMap<PlanColId, ColumnRef>,
        sheet: &Sheet,
    ) {
        self.columns.clear();
        self.ensure_next_id_invariants();
        for (plan_col_id, col_ref) in serialized {
            if plan_col_id.get() >= self.next_col_id {
                self.next_col_id = plan_col_id.get().saturating_add(1);
            }
            let live = match &col_ref {
                ColumnRef::ByHeader(header) => match sheet.column_with_header(header) {
                    Ok(col_id) => LiveColumn::Bound(col_id),
                    Err(_) => LiveColumn::Unresolved(col_ref),
                },
                ColumnRef::ByIndex(pos) => match sheet.column_id_at(*pos) {
                    Some(col_id) => LiveColumn::Bound(col_id),
                    None => LiveColumn::Unresolved(col_ref),
                },
            };
            self.columns.insert(plan_col_id, live);
        }
        self.sync_columns(sheet);
    }

    /// Collects all [`PlanColId`]s actually referenced anywhere in `before_loop`
    /// or `per_row`.
    pub fn referenced_col_ids(&self) -> BTreeSet<PlanColId> {
        let mut ids = BTreeSet::new();
        for section in [Section::BeforeLoop, Section::PerRow] {
            for step in self.section(section) {
                for (input, _) in step.inputs() {
                    if let ValueInput::Column {
                        id: plan_col_id, ..
                    } = input
                    {
                        ids.insert(*plan_col_id);
                    }
                }
            }
        }
        ids
    }

    /// Resolves `plan_col_id` to a physical [`ColId`] currently present in `sheet`.
    #[allow(dead_code)]
    pub fn resolve_col_for_sheet(&self, plan_col_id: PlanColId, sheet: &Sheet) -> Option<ColId> {
        match self.columns.get(&plan_col_id)? {
            LiveColumn::Bound(col_id) if sheet.column_position(*col_id).is_some() => Some(*col_id),
            _ => None,
        }
    }

    /// Resolves `plan_col_id` to a portable [`ColumnRef`] suitable for Python
    /// code generation and embedded plan export.
    ///
    /// - [`LiveColumn::Bound`] translates using `self.column_ref_mode` against `sheet`.
    /// - [`LiveColumn::Unresolved`] preserves its stored [`ColumnRef`] unless it is
    ///   an ambiguous header in `sheet`.
    pub fn resolve_col_ref_for_codegen(
        &self,
        plan_col_id: PlanColId,
        sheet: &Sheet,
    ) -> Option<ColumnRef> {
        match self.columns.get(&plan_col_id)? {
            LiveColumn::Bound(col_id) => {
                let pos = sheet.column_position(*col_id)?;
                match self.column_ref_mode {
                    ColumnRefMode::ByHeader => {
                        let header = sheet.header(*col_id)?;
                        if sheet.column_with_header(header).ok()? != *col_id {
                            return None;
                        }
                        Some(ColumnRef::ByHeader(header.to_owned()))
                    }
                    ColumnRefMode::ByIndex => Some(ColumnRef::ByIndex(pos)),
                }
            }
            LiveColumn::Unresolved(col_ref) => {
                if let ColumnRef::ByHeader(header) = col_ref
                    && matches!(
                        sheet.column_with_header(header),
                        Err(HeaderLookupError::Ambiguous { .. })
                    )
                {
                    return None;
                }
                Some(col_ref.clone())
            }
        }
    }

    /// Exports portable [`ColumnRef`] entries for ONLY the [`PlanColId`]s
    /// actually referenced by this plan, using `sheet` and `self.column_ref_mode`.
    ///
    /// Returns `None` if any referenced column is unknown, bound to a physical
    /// column absent from `sheet`, lacks a header in [`ColumnRefMode::ByHeader`],
    /// or has an ambiguous header. Guaranteed to return `Some` for any
    /// validated plan (including plans with non-blocking optional missing columns).
    pub fn export_columns(&self, sheet: &Sheet) -> Option<BTreeMap<PlanColId, ColumnRef>> {
        let mut exported = BTreeMap::new();
        for plan_col_id in self.referenced_col_ids() {
            let col_ref = self.resolve_col_ref_for_codegen(plan_col_id, sheet)?;
            exported.insert(plan_col_id, col_ref);
        }
        Some(exported)
    }

    pub fn section(&self, section: Section) -> &[Step] {
        match section {
            Section::BeforeLoop => &self.before_loop,
            Section::PerRow => &self.per_row,
        }
    }

    pub fn section_mut(&mut self, section: Section) -> &mut Vec<Step> {
        match section {
            Section::BeforeLoop => &mut self.before_loop,
            Section::PerRow => &mut self.per_row,
        }
    }

    pub fn has_steps(&self) -> bool {
        !self.before_loop.is_empty() || !self.per_row.is_empty()
    }

    fn record_step_ids(&mut self, step: &Step) {
        if let Step::Variable(var) = step
            && var.id.get() >= self.next_var_id
        {
            self.next_var_id = var.id.get() + 1;
        }
        for (input, _) in step.inputs() {
            if let ValueInput::Column {
                id: plan_col_id, ..
            } = input
                && plan_col_id.get() >= self.next_col_id
            {
                self.next_col_id = plan_col_id.get() + 1;
            }
        }
    }

    /// Appends a step to `section` and returns its index.
    pub fn push_step(&mut self, section: Section, step: Step) -> usize {
        self.record_step_ids(&step);
        let steps = self.section_mut(section);
        let idx = steps.len();
        steps.push(step);
        idx
    }

    /// Replaces the step at `(section, index)`. Returns `false` if out of bounds.
    pub fn update_step(&mut self, section: Section, index: usize, step: Step) -> bool {
        self.record_step_ids(&step);
        let steps = self.section_mut(section);
        if let Some(slot) = steps.get_mut(index) {
            *slot = step;
            true
        } else {
            false
        }
    }

    /// Removes and returns the step at `(section, index)`, if in bounds.
    pub fn remove_step(&mut self, section: Section, index: usize) -> Option<Step> {
        let steps = self.section_mut(section);
        if index < steps.len() {
            Some(steps.remove(index))
        } else {
            None
        }
    }

    /// Swaps `(section, index)` with `(section, index - 1)`.
    pub fn move_step_up(&mut self, section: Section, index: usize) -> bool {
        let steps = self.section_mut(section);
        if index > 0 && index < steps.len() {
            steps.swap(index - 1, index);
            true
        } else {
            false
        }
    }

    /// Swaps `(section, index)` with `(section, index + 1)`.
    pub fn move_step_down(&mut self, section: Section, index: usize) -> bool {
        let steps = self.section_mut(section);
        if index + 1 < steps.len() {
            steps.swap(index, index + 1);
            true
        } else {
            false
        }
    }

    /// Finds the variable step with `id`, returning its `(section, index, step)`.
    pub fn find_variable(&self, id: VarId) -> Option<(Section, usize, &VariableStep)> {
        for section in [Section::BeforeLoop, Section::PerRow] {
            for (index, step) in self.section(section).iter().enumerate() {
                if let Step::Variable(var) = step
                    && var.id == id
                {
                    return Some((section, index, var));
                }
            }
        }
        None
    }

    /// Returns the display name of variable `id`, if it exists in the plan and is named.
    #[allow(dead_code)]
    pub fn variable_name(&self, id: VarId) -> Option<&str> {
        self.find_variable(id)
            .and_then(|(_, _, var)| var.name.as_deref())
    }

    /// Infers the [`ValueType`] (`Option` vs `List`) of every variable step in
    /// execution order (`BeforeLoop`, then `PerRow`).
    ///
    /// Anonymous steps (`name: None`) are still recorded in the returned map
    /// (e.g. for UI type badges), but only named steps enter scope for
    /// downstream inference.
    pub fn infer_var_types(&self) -> BTreeMap<VarId, ValueType> {
        let mut all_types = BTreeMap::new();
        let mut in_scope_types = BTreeMap::new();
        for section in [Section::BeforeLoop, Section::PerRow] {
            for step in self.section(section) {
                if let Step::Variable(var) = step {
                    let value_type = var.infer_value_type(&in_scope_types);
                    all_types.insert(var.id, value_type);
                    if var.name.is_some() {
                        in_scope_types.insert(var.id, value_type);
                    }
                }
            }
        }
        all_types
    }

    /// Returns the distinct `List` variables driving Cartesian-product iteration
    /// for `step`, preserving first-appearance order.
    #[allow(dead_code)]
    pub fn step_list_domain(&self, step: &Step) -> Vec<VarId> {
        let var_types = self.infer_var_types();
        step.list_domain(&var_types)
    }

    /// Returns all variables in scope strictly before `(section, index)`.
    ///
    /// Passing `index == self.section(section).len()` returns all variables
    /// available to a new step appended at the end of `section`.
    pub fn available_vars_before(&self, section: Section, index: usize) -> Vec<VarInfo> {
        let var_types = self.infer_var_types();
        let mut vars = Vec::new();

        let before_limit = match section {
            Section::BeforeLoop => index.min(self.before_loop.len()),
            Section::PerRow => self.before_loop.len(),
        };
        for (i, step) in self.before_loop.iter().take(before_limit).enumerate() {
            if let Step::Variable(var) = step
                && let Some(ref name) = var.name
            {
                let value_type = var_types
                    .get(&var.id)
                    .copied()
                    .unwrap_or(ValueType::Option(var.base_type));
                vars.push(VarInfo {
                    id: var.id,
                    name: name.clone(),
                    value_type,
                    section: Section::BeforeLoop,
                    step_index: i,
                });
            }
        }

        if section == Section::PerRow {
            let per_row_limit = index.min(self.per_row.len());
            for (i, step) in self.per_row.iter().take(per_row_limit).enumerate() {
                if let Step::Variable(var) = step
                    && let Some(ref name) = var.name
                {
                    let value_type = var_types
                        .get(&var.id)
                        .copied()
                        .unwrap_or(ValueType::Option(var.base_type));
                    vars.push(VarInfo {
                        id: var.id,
                        name: name.clone(),
                        value_type,
                        section: Section::PerRow,
                        step_index: i,
                    });
                }
            }
        }

        vars
    }

    /// Returns `true` if [`ImportPlan::validate`] reports at least one
    /// [`DiagnosticSeverity::Error`].
    pub fn has_errors(&self, sheet: &Sheet) -> bool {
        self.validate(sheet)
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error)
    }

    /// Validates the entire plan against `sheet`, checking structural, scoping,
    /// column/header, type, and Collomatique domain constraints.
    pub fn validate(&self, sheet: &Sheet) -> Vec<PlanDiagnostic> {
        let mut diagnostics = Vec::new();

        if !self.has_steps() {
            diagnostics.push(PlanDiagnostic {
                location: DiagnosticLocation::Plan,
                severity: DiagnosticSeverity::Warning,
                message: String::from(
                    "Aucune étape configurée : le script généré n'effectuera aucune opération.",
                ),
            });
        }

        if self.transaction_label.trim().is_empty() {
            diagnostics.push(PlanDiagnostic {
                location: DiagnosticLocation::Plan,
                severity: DiagnosticSeverity::Warning,
                message: String::from("Le libellé de transaction est vide."),
            });
        }

        // Track variables defined so far in execution order for scoping + type checks.
        let mut in_scope: BTreeMap<VarId, (String, ValueType)> = BTreeMap::new();
        let mut seen_ids: BTreeSet<VarId> = BTreeSet::new();
        let mut seen_names: BTreeSet<String> = BTreeSet::new();

        for section in [Section::BeforeLoop, Section::PerRow] {
            for (index, step) in self.section(section).iter().enumerate() {
                let loc = DiagnosticLocation::Step { section, index };
                match step {
                    Step::Variable(var) => {
                        match var.name.as_deref() {
                            Some(name) => {
                                let trimmed_name = name.trim();
                                if trimmed_name.is_empty() {
                                    diagnostics.push(PlanDiagnostic {
                                        location: loc,
                                        severity: DiagnosticSeverity::Error,
                                        message: String::from("Le nom de la variable est vide."),
                                    });
                                } else if !seen_names.insert(trimmed_name.to_owned()) {
                                    diagnostics.push(PlanDiagnostic {
                                        location: loc,
                                        severity: DiagnosticSeverity::Error,
                                        message: format!(
                                            "Une autre variable porte déjà le nom « {trimmed_name} »."
                                        ),
                                    });
                                }
                            }
                            None => {
                                if !var.has_side_effect() {
                                    diagnostics.push(PlanDiagnostic {
                                        location: loc,
                                        severity: DiagnosticSeverity::Error,
                                        message: String::from(
                                            "Cette étape sans nom ne contient aucune fonction modifiant le document : donnez-lui un nom ou ajoutez une fonction de création.",
                                        ),
                                    });
                                }
                            }
                        }

                        if !seen_ids.insert(var.id) {
                            diagnostics.push(PlanDiagnostic {
                                location: loc,
                                severity: DiagnosticSeverity::Error,
                                message: format!(
                                    "Identifiant interne de variable dupliqué (#{}).",
                                    var.id.get()
                                ),
                            });
                        }

                        if var.fallbacks.is_empty() {
                            diagnostics.push(PlanDiagnostic {
                                location: loc,
                                severity: DiagnosticSeverity::Error,
                                message: String::from(
                                    "La variable doit contenir au moins une fonction.",
                                ),
                            });
                        }

                        for func in &var.fallbacks {
                            if func.return_base_type() != var.base_type {
                                diagnostics.push(PlanDiagnostic {
                                    location: loc,
                                    severity: DiagnosticSeverity::Error,
                                    message: format!(
                                        "Une fonction produit le type « {} », incompatible avec le type « {} » de la variable.",
                                        func.return_base_type().french_name(),
                                        var.base_type.french_name(),
                                    ),
                                });
                            }

                            for (input, expected) in func.inputs() {
                                self.validate_input(
                                    sheet,
                                    section,
                                    loc,
                                    Some(var.id),
                                    input,
                                    expected,
                                    &in_scope,
                                    &mut diagnostics,
                                );
                            }

                            validate_function_domain(loc, func, &mut diagnostics);
                        }

                        // Compute inferred type from variables already in scope;
                        // only named variables enter scope for subsequent steps.
                        if let Some(ref name) = var.name {
                            let scope_types: BTreeMap<VarId, ValueType> =
                                in_scope.iter().map(|(id, (_, vt))| (*id, *vt)).collect();
                            let value_type = var.infer_value_type(&scope_types);
                            in_scope.insert(var.id, (name.clone(), value_type));
                        }
                    }
                    Step::Action(act) => {
                        for (input, expected) in act.action.inputs() {
                            self.validate_input(
                                sheet,
                                section,
                                loc,
                                None,
                                input,
                                expected,
                                &in_scope,
                                &mut diagnostics,
                            );
                        }
                        validate_action_domain(loc, &act.action, &mut diagnostics);
                    }
                }
            }
        }

        diagnostics
    }

    #[allow(clippy::too_many_arguments)]
    fn validate_input(
        &self,
        sheet: &Sheet,
        section: Section,
        loc: DiagnosticLocation,
        current_var_id: Option<VarId>,
        input: &ValueInput,
        expected: ExpectedInputType,
        in_scope: &BTreeMap<VarId, (String, ValueType)>,
        diagnostics: &mut Vec<PlanDiagnostic>,
    ) {
        let label = expected.field_label;
        match input {
            ValueInput::Unset => {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: format!("Le champ « {label} » n'est pas renseigné."),
                });
            }
            ValueInput::Column {
                id: plan_col_id,
                required,
            } => {
                if section == Section::BeforeLoop {
                    diagnostics.push(PlanDiagnostic {
                        location: loc,
                        severity: DiagnosticSeverity::Error,
                        message: format!(
                            "Le champ « {label} » lit une colonne du tableau, ce qui n'est pas autorisé dans « Avant la boucle »."
                        ),
                    });
                }
                if let BaseType::Entity(entity) = expected.base_type {
                    diagnostics.push(PlanDiagnostic {
                        location: loc,
                        severity: DiagnosticSeverity::Error,
                        message: format!(
                            "Le champ « {label} » attend une entité « {} » et ne peut pas lire directement une colonne.",
                            entity.french_name()
                        ),
                    });
                }
                match self.columns.get(plan_col_id) {
                    Some(LiveColumn::Bound(col_id)) => match sheet.column_position(*col_id) {
                        None => {
                            diagnostics.push(PlanDiagnostic {
                                location: loc,
                                severity: DiagnosticSeverity::Error,
                                message: format!(
                                    "La colonne n° {} référencée par « {label} » n'existe plus dans le tableau.",
                                    col_id.get() + 1
                                ),
                            });
                        }
                        Some(pos) => {
                            if self.column_ref_mode == ColumnRefMode::ByHeader {
                                match sheet.header(*col_id) {
                                    None => {
                                        diagnostics.push(PlanDiagnostic {
                                            location: loc,
                                            severity: DiagnosticSeverity::Error,
                                            message: format!(
                                                "La colonne n° {} référencée par « {label} » n'a pas d'en-tête ; activez les en-têtes ou passez en référence par numéro de colonne.",
                                                pos + 1
                                            ),
                                        });
                                    }
                                    Some(header) => {
                                        if let Err(HeaderLookupError::Ambiguous { count, .. }) =
                                            sheet.column_with_header(header)
                                        {
                                            diagnostics.push(PlanDiagnostic {
                                                location: loc,
                                                severity: DiagnosticSeverity::Error,
                                                message: format!(
                                                    "L'en-tête « {header} » référencé par « {label} » apparaît {count} fois ; passez en référence par numéro de colonne."
                                                ),
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    },
                    Some(LiveColumn::Unresolved(ColumnRef::ByHeader(header))) => {
                        match sheet.column_with_header(header) {
                            Err(HeaderLookupError::Ambiguous { count, .. }) => {
                                diagnostics.push(PlanDiagnostic {
                                    location: loc,
                                    severity: DiagnosticSeverity::Error,
                                    message: format!(
                                        "L'en-tête « {header} » référencé par « {label} » est ambigu ({count} colonnes portent ce nom)."
                                    ),
                                });
                            }
                            Err(HeaderLookupError::NotFound(_)) | Ok(_) => {
                                if *required {
                                    diagnostics.push(PlanDiagnostic {
                                        location: loc,
                                        severity: DiagnosticSeverity::Error,
                                        message: format!(
                                            "La colonne obligatoire « {header} » référencée par « {label} » est introuvable dans ce fichier."
                                        ),
                                    });
                                } else {
                                    diagnostics.push(PlanDiagnostic {
                                        location: loc,
                                        severity: DiagnosticSeverity::Warning,
                                        message: format!(
                                            "La colonne « {header} » référencée par « {label} » est absente de ce fichier et sera ignorée."
                                        ),
                                    });
                                }
                            }
                        }
                    }
                    Some(LiveColumn::Unresolved(ColumnRef::ByIndex(pos))) => {
                        if *required {
                            diagnostics.push(PlanDiagnostic {
                                location: loc,
                                severity: DiagnosticSeverity::Error,
                                message: format!(
                                    "La colonne obligatoire n° {} référencée par « {label} » est introuvable dans ce fichier.",
                                    pos + 1
                                ),
                            });
                        } else {
                            diagnostics.push(PlanDiagnostic {
                                location: loc,
                                severity: DiagnosticSeverity::Warning,
                                message: format!(
                                    "La colonne n° {} référencée par « {label} » est absente de ce fichier et sera ignorée.",
                                    pos + 1
                                ),
                            });
                        }
                    }
                    None => {
                        diagnostics.push(PlanDiagnostic {
                            location: loc,
                            severity: DiagnosticSeverity::Error,
                            message: format!(
                                "La colonne référencée (#{}) par « {label} » est introuvable.",
                                plan_col_id.get()
                            ),
                        });
                    }
                }
            }
            ValueInput::Variable(var_id) => match in_scope.get(var_id) {
                Some((var_name, value_type)) => {
                    if value_type.base_type() != expected.base_type {
                        diagnostics.push(PlanDiagnostic {
                            location: loc,
                            severity: DiagnosticSeverity::Error,
                            message: format!(
                                "Le champ « {label} » attend le type « {} », mais la variable « {var_name} » est de type « {} ».",
                                expected.base_type.french_name(),
                                value_type.base_type().french_name(),
                            ),
                        });
                    }
                }
                None => {
                    if current_var_id == Some(*var_id) {
                        diagnostics.push(PlanDiagnostic {
                            location: loc,
                            severity: DiagnosticSeverity::Error,
                            message: format!(
                                "Le champ « {label} » référence la variable elle-même."
                            ),
                        });
                    } else if let Some((_, _, later_var)) = self.find_variable(*var_id) {
                        match later_var.name.as_deref() {
                            None => {
                                diagnostics.push(PlanDiagnostic {
                                    location: loc,
                                    severity: DiagnosticSeverity::Error,
                                    message: format!(
                                        "Le champ « {label} » référence une étape dont le résultat n'est pas stocké dans une variable."
                                    ),
                                });
                            }
                            Some(name) => {
                                diagnostics.push(PlanDiagnostic {
                                    location: loc,
                                    severity: DiagnosticSeverity::Error,
                                    message: format!(
                                        "Le champ « {label} » référence la variable « {name} » qui n'est pas encore définie à cet endroit."
                                    ),
                                });
                            }
                        }
                    } else {
                        diagnostics.push(PlanDiagnostic {
                            location: loc,
                            severity: DiagnosticSeverity::Error,
                            message: format!(
                                "Le champ « {label} » référence une variable qui n'existe plus."
                            ),
                        });
                    }
                }
            },
            ValueInput::Constant(constant) => match expected.base_type {
                BaseType::Entity(entity) => {
                    diagnostics.push(PlanDiagnostic {
                        location: loc,
                        severity: DiagnosticSeverity::Error,
                        message: format!(
                            "Le champ « {label} » attend une entité « {} » et ne peut pas recevoir une constante scalaire.",
                            entity.french_name()
                        ),
                    });
                }
                BaseType::Scalar(expected_scalar) => {
                    if constant.scalar_type() != expected_scalar {
                        diagnostics.push(PlanDiagnostic {
                            location: loc,
                            severity: DiagnosticSeverity::Error,
                            message: format!(
                                "Le champ « {label} » attend une constante de type « {} », mais reçoit « {} ».",
                                expected_scalar.french_name(),
                                constant.scalar_type().french_name(),
                            ),
                        });
                    } else if let ConstantValue::Float(x) = constant
                        && !x.is_finite()
                    {
                        diagnostics.push(PlanDiagnostic {
                            location: loc,
                            severity: DiagnosticSeverity::Error,
                            message: format!(
                                "La valeur numérique du champ « {label} » doit être finie."
                            ),
                        });
                    }
                }
            },
        }
    }
}

fn is_whole_minute(time: NaiveTime) -> bool {
    time.second() == 0 && time.nanosecond() == 0
}

fn validate_function_domain(
    loc: DiagnosticLocation,
    func: &FunctionCall,
    diagnostics: &mut Vec<PlanDiagnostic>,
) {
    match func {
        FunctionCall::SplitFullName {
            mode, separator, ..
        } => {
            if mode.uses_separator() && separator.is_empty() {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from("Le séparateur de découpage nom/prénom est vide."),
                });
            }
        }
        FunctionCall::SplitText { separator, .. } => {
            if separator.is_empty() {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from("Le séparateur de découpage de texte est vide."),
                });
            }
        }
        FunctionCall::CombineToList { items, .. } => {
            if items.is_empty() {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from(
                        "Le regroupement en liste doit contenir au moins un élément.",
                    ),
                });
            }
        }
        FunctionCall::Translate {
            output_type,
            entries,
            case_sensitive,
            ..
        } => {
            if entries.is_empty() {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Warning,
                    message: String::from(
                        "La table de traduction est vide et ne produira aucune correspondance.",
                    ),
                });
            }
            let mut seen_keys = BTreeSet::new();
            for (key, value) in entries {
                if value.scalar_type() != *output_type {
                    diagnostics.push(PlanDiagnostic {
                        location: loc,
                        severity: DiagnosticSeverity::Error,
                        message: format!(
                            "Dans la table de traduction, la valeur associée à « {key} » est de type « {} » au lieu de « {} ».",
                            value.scalar_type().french_name(),
                            output_type.french_name(),
                        ),
                    });
                } else if let ConstantValue::Float(x) = value
                    && !x.is_finite()
                {
                    diagnostics.push(PlanDiagnostic {
                        location: loc,
                        severity: DiagnosticSeverity::Error,
                        message: format!(
                            "Dans la table de traduction, la valeur numérique associée à « {key} » doit être finie."
                        ),
                    });
                }

                let normalized_key = if *case_sensitive {
                    key.clone()
                } else {
                    key.to_lowercase()
                };
                if !seen_keys.insert(normalized_key) {
                    diagnostics.push(PlanDiagnostic {
                        location: loc,
                        severity: DiagnosticSeverity::Warning,
                        message: format!("Clé dupliquée « {key} » dans la table de traduction."),
                    });
                }
            }
        }
        FunctionCall::CreateSlot { start_time, .. } => {
            if let ValueInput::Constant(ConstantValue::Time(t)) = start_time
                && !is_whole_minute(*t)
            {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from(
                        "L'heure de début d'un créneau doit tomber sur une minute entière (sans secondes).",
                    ),
                });
            }
        }
        FunctionCall::CreateIncompat {
            default_minimum_free_slots,
            ..
        } => {
            if *default_minimum_free_slots < 1 {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from(
                        "Le nombre minimal de créneaux libres d'une incompatibilité doit être d'au moins 1.",
                    ),
                });
            }
        }
        FunctionCall::CreateGroupList {
            students_per_group_min,
            students_per_group_max,
            group_count,
            prefilled,
            ..
        } => {
            if *students_per_group_min < 1 {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from(
                        "Le nombre minimal d'élèves par groupe doit être d'au moins 1.",
                    ),
                });
            }
            if *students_per_group_max < *students_per_group_min {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from(
                        "Le nombre maximal d'élèves par groupe doit être supérieur ou égal au minimum.",
                    ),
                });
            }
            if *group_count == 0 && !*prefilled {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Warning,
                    message: String::from(
                        "Une liste de groupes automatique avec 0 groupe ne pourra contenir aucun élève.",
                    ),
                });
            }
        }
        FunctionCall::LookupPeriod { rank } => {
            if let ValueInput::Constant(ConstantValue::Int(r)) = rank
                && *r < 1
            {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from(
                        "Le rang d'une période doit être supérieur ou égal à 1 (1 pour la première période).",
                    ),
                });
            }
        }
        FunctionCall::CreatePeriod { week_count } => {
            if let ValueInput::Constant(ConstantValue::Int(n)) = week_count
                && *n < 0
            {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from(
                        "Le nombre de semaines d'une période ne peut pas être négatif.",
                    ),
                });
            }
        }
        FunctionCall::Value { .. }
        | FunctionCall::AllEntities { .. }
        | FunctionCall::LookupStudent { .. }
        | FunctionCall::CreateStudent { .. }
        | FunctionCall::LookupSubject { .. }
        | FunctionCall::CreateSubject { .. }
        | FunctionCall::LookupTeacher { .. }
        | FunctionCall::CreateTeacher { .. }
        | FunctionCall::LookupIncompat { .. }
        | FunctionCall::LookupGroupList { .. }
        | FunctionCall::LookupWeekPattern { .. }
        | FunctionCall::CreateWeekPattern { .. } => {}
    }
}

fn validate_action_domain(
    loc: DiagnosticLocation,
    action: &ActionCall,
    diagnostics: &mut Vec<PlanDiagnostic>,
) {
    match action {
        ActionCall::SetStudentEmail { email, .. } | ActionCall::SetTeacherEmail { email, .. } => {
            if let ValueInput::Constant(ConstantValue::Text(s)) = email
                && s.trim().is_empty()
            {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from("L'adresse e-mail ne peut pas être vide."),
                });
            }
        }
        ActionCall::SetStudentTel { tel, .. } | ActionCall::SetTeacherTel { tel, .. } => {
            if let ValueInput::Constant(ConstantValue::Text(s)) = tel
                && s.trim().is_empty()
            {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from("Le numéro de téléphone ne peut pas être vide."),
                });
            }
        }
        ActionCall::SetSubjectDuration { duration, .. } => {
            if let ValueInput::Constant(ConstantValue::Duration(mins)) = duration {
                if *mins < 1 {
                    diagnostics.push(PlanDiagnostic {
                        location: loc,
                        severity: DiagnosticSeverity::Error,
                        message: String::from(
                            "La durée d'interrogation doit être d'au moins 1 minute.",
                        ),
                    });
                } else if *mins >= 24 * 60 {
                    diagnostics.push(PlanDiagnostic {
                        location: loc,
                        severity: DiagnosticSeverity::Error,
                        message: String::from(
                            "La durée d'interrogation doit être inférieure à 24 heures.",
                        ),
                    });
                }
            }
        }
        ActionCall::SetSubjectPeriodicity { every_n_weeks, .. } => {
            if let ValueInput::Constant(ConstantValue::Int(n)) = every_n_weeks
                && *n < 1
            {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from(
                        "La périodicité (toutes les N semaines) doit être d'au moins 1.",
                    ),
                });
            }
        }
        ActionCall::AddIncompatTimeSlot {
            start_time,
            duration,
            ..
        } => {
            if let ValueInput::Constant(ConstantValue::Time(t)) = start_time
                && !is_whole_minute(*t)
            {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from(
                        "L'heure de début d'un créneau d'incompatibilité doit tomber sur une minute entière (sans secondes).",
                    ),
                });
            }
            if let ValueInput::Constant(ConstantValue::Duration(mins)) = duration
                && *mins < 1
            {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from(
                        "La durée d'un créneau d'incompatibilité doit être d'au moins 1 minute.",
                    ),
                });
            }
            if let (
                ValueInput::Constant(ConstantValue::Time(t)),
                ValueInput::Constant(ConstantValue::Duration(mins)),
            ) = (start_time, duration)
                && *mins >= 1
            {
                let start_minutes = t.hour() * 60 + t.minute();
                if start_minutes.saturating_add(*mins) > 24 * 60 {
                    diagnostics.push(PlanDiagnostic {
                        location: loc,
                        severity: DiagnosticSeverity::Error,
                        message: String::from(
                            "Le créneau d'incompatibilité dépasse minuit (non autorisé dans Collomatique).",
                        ),
                    });
                }
            }
        }
        ActionCall::SetIncompatMinFreeSlots { min_free_slots, .. } => {
            if let ValueInput::Constant(ConstantValue::Int(n)) = min_free_slots
                && *n < 1
            {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from(
                        "Le nombre minimal de créneaux libres doit être d'au moins 1.",
                    ),
                });
            }
        }
        ActionCall::AddStudentToGroup { group_name, .. } => {
            if let ValueInput::Constant(ConstantValue::Text(s)) = group_name
                && s.trim().is_empty()
            {
                diagnostics.push(PlanDiagnostic {
                    location: loc,
                    severity: DiagnosticSeverity::Error,
                    message: String::from("Le nom du groupe ne peut pas être vide."),
                });
            }
        }
        ActionCall::SetStudentExcludedPeriod { .. }
        | ActionCall::AssignStudentToSubject { .. }
        | ActionCall::AssociateSubjectGroupList { .. }
        | ActionCall::SetSubjectPeriodStatus { .. }
        | ActionCall::SetSubjectWeekPattern { .. }
        | ActionCall::AttachTeacherToSubject { .. }
        | ActionCall::SetSlotExtraInfo { .. }
        | ActionCall::SetSlotWeekPattern { .. }
        | ActionCall::SetSlotCost { .. }
        | ActionCall::SetIncompatWeekPattern { .. } => {}
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use collomatique_sheets::{Cell, RowId};

    pub(crate) fn pronote_sheet() -> Sheet {
        Sheet::new(
            vec![
                (ColId::new(0), Some("Élèves".into())),
                (ColId::new(1), Some("Option 1".into())),
                (ColId::new(2), Some("Option 2".into())),
                (ColId::new(3), Some("Option 3".into())),
                (ColId::new(4), Some("Autres options".into())),
            ],
            vec![(
                RowId::new(1),
                vec![
                    Cell::text("DUPONT Jean"),
                    Cell::text("Maths"),
                    Cell::text("Anglais"),
                    Cell::Empty,
                    Cell::Empty,
                ],
            )],
        )
        .expect("valid pronote sheet")
    }

    /// Builds the canonical Pronote Web import plan (matching
    /// `scripts/examples/import_pronote_web_2026_08_31.py`).
    pub(crate) fn pronote_plan() -> ImportPlan {
        let mut plan = ImportPlan::new();
        plan.transaction_label = String::from("Import Pronote");
        let c0 = plan.ensure_sheet_col(ColId::new(0));
        let c1 = plan.ensure_sheet_col(ColId::new(1));
        let c2 = plan.ensure_sheet_col(ColId::new(2));
        let c3 = plan.ensure_sheet_col(ColId::new(3));
        let c4 = plan.ensure_sheet_col(ColId::new(4));

        // BeforeLoop: ensure at least one period exists, then fetch all periods.
        let p1_id = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: p1_id,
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
            }),
        );

        let periodes_id = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: periodes_id,
                name: Some(String::from("periodes")),
                base_type: BaseType::Entity(EntityType::Period),
                fallbacks: vec![FunctionCall::AllEntities {
                    entity_type: EntityType::Period,
                }],
            }),
        );

        // PerRow: split full name -> lookup/create student -> collect options -> lookup/create subjects -> assign.
        let prenom_id = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: prenom_id,
                name: Some(String::from("prenom")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::SplitFullName {
                    input: ValueInput::column(c0),
                    part: NamePart::Firstname,
                    mode: FullNameSplitMode::UppercasePrefixSurname,
                    separator: String::from(","),
                }],
            }),
        );

        let nom_id = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: nom_id,
                name: Some(String::from("nom")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::SplitFullName {
                    input: ValueInput::column(c0),
                    part: NamePart::Surname,
                    mode: FullNameSplitMode::UppercasePrefixSurname,
                    separator: String::from(","),
                }],
            }),
        );

        let eleve_id = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: eleve_id,
                name: Some(String::from("eleve")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![
                    FunctionCall::LookupStudent {
                        firstname: ValueInput::Variable(prenom_id),
                        surname: ValueInput::Variable(nom_id),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateStudent {
                        firstname: ValueInput::Variable(prenom_id),
                        surname: ValueInput::Variable(nom_id),
                    },
                ],
            }),
        );

        let noms_options_id = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: noms_options_id,
                name: Some(String::from("noms_options")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::CombineToList {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    items: vec![
                        ValueInput::column(c1),
                        ValueInput::column(c2),
                        ValueInput::column(c3),
                        ValueInput::column(c4),
                    ],
                }],
            }),
        );

        let matieres_id = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: matieres_id,
                name: Some(String::from("matieres")),
                base_type: BaseType::Entity(EntityType::Subject),
                fallbacks: vec![
                    FunctionCall::LookupSubject {
                        name: ValueInput::Variable(noms_options_id),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateSubject {
                        name: ValueInput::Variable(noms_options_id),
                        with_interrogation: true,
                    },
                ],
            }),
        );

        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::AssignStudentToSubject {
                    student: ValueInput::Variable(eleve_id),
                    subject: ValueInput::Variable(matieres_id),
                    period: ValueInput::Variable(periodes_id),
                    assigned: ValueInput::Constant(ConstantValue::Bool(true)),
                },
            }),
        );

        plan
    }

    #[test]
    fn pronote_web_plan_validates_with_zero_diagnostics_and_inferred_types() {
        let sheet = pronote_sheet();
        let plan = pronote_plan();

        let diagnostics = plan.validate(&sheet);
        assert!(
            diagnostics.is_empty(),
            "Expected 0 diagnostics, got: {diagnostics:#?}"
        );
        assert!(!plan.has_errors(&sheet));

        let types = plan.infer_var_types();
        assert_eq!(
            types.get(&VarId::new(1)),
            Some(&ValueType::Option(BaseType::Entity(EntityType::Period)))
        );
        assert_eq!(
            types.get(&VarId::new(2)),
            Some(&ValueType::List(BaseType::Entity(EntityType::Period)))
        );
        assert_eq!(
            types.get(&VarId::new(3)),
            Some(&ValueType::Option(BaseType::Scalar(ScalarType::Text)))
        );
        assert_eq!(
            types.get(&VarId::new(4)),
            Some(&ValueType::Option(BaseType::Scalar(ScalarType::Text)))
        );
        assert_eq!(
            types.get(&VarId::new(5)),
            Some(&ValueType::Option(BaseType::Entity(EntityType::Student)))
        );
        assert_eq!(
            types.get(&VarId::new(6)),
            Some(&ValueType::List(BaseType::Scalar(ScalarType::Text)))
        );
        assert_eq!(
            types.get(&VarId::new(7)),
            Some(&ValueType::List(BaseType::Entity(EntityType::Subject)))
        );

        // `matieres` references `noms_options` twice (lookup + create), deduplicated to 1 entry.
        let matieres_step = &plan.per_row[4];
        assert_eq!(plan.step_list_domain(matieres_step), vec![VarId::new(6)]);

        // Action step iterates over `matieres` then `periodes` in first-appearance order.
        let assign_step = &plan.per_row[5];
        assert_eq!(
            plan.step_list_domain(assign_step),
            vec![VarId::new(7), VarId::new(2)]
        );
    }

    #[test]
    fn closed_type_system_completeness() {
        assert_eq!(ScalarType::ALL.len(), 8);
        assert_eq!(EntityType::ALL.len(), 8);
        assert_eq!(BaseType::ALL.len(), 16);
        assert_eq!(FunctionKind::ALL.len(), 21);
        assert_eq!(ActionKind::ALL.len(), 19);

        for s in ScalarType::ALL {
            assert!(!s.french_name().is_empty());
            let c = ConstantValue::default_for(s);
            assert_eq!(c.scalar_type(), s);
            let bt: BaseType = s.into();
            assert!(bt.is_scalar());
            assert!(!bt.is_entity());
            assert_eq!(bt.as_scalar(), Some(s));
            assert_eq!(bt.as_entity(), None);
        }

        for e in EntityType::ALL {
            assert!(!e.french_name().is_empty());
            let bt: BaseType = e.into();
            assert!(bt.is_entity());
            assert!(!bt.is_scalar());
            assert_eq!(bt.as_entity(), Some(e));
            assert_eq!(bt.as_scalar(), None);
        }

        // Verify action counts per entity match the specification: 4, 5, 3, 3, 3, 1.
        assert_eq!(ActionKind::for_entity(EntityType::Student).len(), 4);
        assert_eq!(ActionKind::for_entity(EntityType::Subject).len(), 5);
        assert_eq!(ActionKind::for_entity(EntityType::Teacher).len(), 3);
        assert_eq!(ActionKind::for_entity(EntityType::Slot).len(), 3);
        assert_eq!(ActionKind::for_entity(EntityType::Incompat).len(), 3);
        assert_eq!(ActionKind::for_entity(EntityType::GroupList).len(), 1);
        assert_eq!(ActionKind::for_entity(EntityType::WeekPattern).len(), 0);
        assert_eq!(ActionKind::for_entity(EntityType::Period).len(), 0);
    }

    #[test]
    fn combine_to_list_does_not_trigger_cartesian_product() {
        let mut plan = ImportPlan::new();
        let c1 = plan.ensure_sheet_col(ColId::new(1));
        let c2 = plan.ensure_sheet_col(ColId::new(2));
        let list_a = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: list_a,
                name: Some(String::from("a")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::SplitText {
                    input: ValueInput::column(c1),
                    separator: String::from(","),
                    trim: true,
                }],
            }),
        );
        let combined = plan.alloc_var_id();
        let combined_step = Step::Variable(VariableStep {
            id: combined,
            name: Some(String::from("toutes_options")),
            base_type: BaseType::Scalar(ScalarType::Text),
            fallbacks: vec![FunctionCall::CombineToList {
                base_type: BaseType::Scalar(ScalarType::Text),
                items: vec![ValueInput::Variable(list_a), ValueInput::column(c2)],
            }],
        });
        plan.push_step(Section::PerRow, combined_step.clone());

        // `CombineToList` items have `triggers_cartesian: false`, so domain is empty,
        // while `is_list_producer()` still infers `ValueType::List(Text)`.
        assert!(plan.step_list_domain(&combined_step).is_empty());
        assert_eq!(
            plan.infer_var_types().get(&combined),
            Some(&ValueType::List(BaseType::Scalar(ScalarType::Text)))
        );
        assert!(plan.validate(&pronote_sheet()).is_empty());
    }

    #[test]
    fn plan_manipulation_and_scoping_on_reorder() {
        let sheet = pronote_sheet();
        let mut plan = pronote_plan();

        // Available vars before `eleve` (PerRow index 2): p1, periodes, prenom, nom.
        let avail = plan.available_vars_before(Section::PerRow, 2);
        let avail_names: Vec<&str> = avail.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(avail_names, vec!["p1", "periodes", "prenom", "nom"]);

        // Moving `eleve` up past `nom` creates a forward-reference scoping error.
        assert!(plan.move_step_up(Section::PerRow, 2));
        let diags = plan.validate(&sheet);
        assert!(diags.iter().any(|d| {
            d.severity == DiagnosticSeverity::Error
                && d.location
                    == DiagnosticLocation::Step {
                        section: Section::PerRow,
                        index: 1,
                    }
                && d.message.contains("pas encore définie")
        }));

        // Moving it back down restores a clean plan.
        assert!(plan.move_step_down(Section::PerRow, 1));
        assert!(plan.validate(&sheet).is_empty());

        // Boundary moves return false.
        assert!(!plan.move_step_up(Section::PerRow, 0));
        assert!(!plan.move_step_down(Section::PerRow, plan.per_row.len() - 1));
    }

    #[test]
    fn column_validation_by_header_vs_by_index_and_before_loop() {
        let sheet_with_dups = Sheet::new(
            vec![
                (ColId::new(0), Some("Option".into())),
                (ColId::new(1), Some("Option".into())),
                (ColId::new(2), None),
            ],
            vec![(
                RowId::new(0),
                vec![Cell::text("Maths"), Cell::text("Physique"), Cell::text("X")],
            )],
        )
        .unwrap();

        let mut plan = ImportPlan::new();
        let c0 = plan.ensure_sheet_col(ColId::new(0));
        let c2 = plan.ensure_sheet_col(ColId::new(2));
        let v1 = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v1,
                name: Some(String::from("opt")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(c0),
                }],
            }),
        );
        let v2 = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v2,
                name: Some(String::from("sans_entete")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(c2),
                }],
            }),
        );

        // ByHeader flags both ambiguous header and missing header.
        plan.column_ref_mode = ColumnRefMode::ByHeader;
        let diags = plan.validate(&sheet_with_dups);
        assert_eq!(diags.len(), 2);
        assert!(diags[0].message.contains("apparaît 2 fois"));
        assert!(diags[1].message.contains("n'a pas d'en-tête"));

        // ByIndex accepts both cleanly.
        plan.column_ref_mode = ColumnRefMode::ByIndex;
        assert!(plan.validate(&sheet_with_dups).is_empty());

        // Column reference in BeforeLoop is always an error.
        let v3 = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: v3,
                name: Some(String::from("bad_before")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(c0),
                }],
            }),
        );
        let diags = plan.validate(&sheet_with_dups);
        assert!(diags.iter().any(|d| {
            d.severity == DiagnosticSeverity::Error
                && d.location
                    == DiagnosticLocation::Step {
                        section: Section::BeforeLoop,
                        index: 0,
                    }
                && d.message.contains("Avant la boucle")
        }));
    }

    #[test]
    fn validation_catches_type_and_domain_constraints() {
        let sheet = pronote_sheet();

        // 1. Empty plan produces a warning, not an error.
        let empty = ImportPlan::new();
        let diags = empty.validate(&sheet);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].severity, DiagnosticSeverity::Warning);
        assert!(!empty.has_errors(&sheet));

        // 2. Domain constraints across functions and actions.
        let mut plan = ImportPlan::new();

        // LookupPeriod rank 0, CreatePeriod week_count -1
        let p_id = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: p_id,
                name: Some(String::from("p")),
                base_type: BaseType::Entity(EntityType::Period),
                fallbacks: vec![
                    FunctionCall::LookupPeriod {
                        rank: ValueInput::Constant(ConstantValue::Int(0)),
                    },
                    FunctionCall::CreatePeriod {
                        week_count: ValueInput::Constant(ConstantValue::Int(-2)),
                    },
                ],
            }),
        );

        // CreateSubject valid so actions below have a valid subject in scope.
        let subj_id = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: subj_id,
                name: Some(String::from("maths")),
                base_type: BaseType::Entity(EntityType::Subject),
                fallbacks: vec![FunctionCall::CreateSubject {
                    name: ValueInput::Constant(ConstantValue::Text(String::from("Maths"))),
                    with_interrogation: true,
                }],
            }),
        );

        // CreateIncompat with minimum_free_slots = 0.
        let inc_id = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: inc_id,
                name: Some(String::from("inc")),
                base_type: BaseType::Entity(EntityType::Incompat),
                fallbacks: vec![FunctionCall::CreateIncompat {
                    name: ValueInput::Constant(ConstantValue::Text(String::from("Midi"))),
                    subject: ValueInput::Variable(subj_id),
                    default_minimum_free_slots: 0,
                }],
            }),
        );

        // AddIncompatTimeSlot crossing midnight + non-whole-minute seconds.
        plan.push_step(
            Section::BeforeLoop,
            Step::Action(ActionStep {
                action: ActionCall::AddIncompatTimeSlot {
                    incompat: ValueInput::Variable(inc_id),
                    weekday: ValueInput::Constant(ConstantValue::Weekday(Weekday(
                        chrono::Weekday::Mon,
                    ))),
                    start_time: ValueInput::Constant(ConstantValue::Time(
                        NaiveTime::from_hms_opt(23, 30, 15).unwrap(),
                    )),
                    duration: ValueInput::Constant(ConstantValue::Duration(60)),
                },
            }),
        );

        // SetSubjectDuration = 0 and SetSubjectPeriodicity = 0.
        plan.push_step(
            Section::BeforeLoop,
            Step::Action(ActionStep {
                action: ActionCall::SetSubjectDuration {
                    subject: ValueInput::Variable(subj_id),
                    duration: ValueInput::Constant(ConstantValue::Duration(0)),
                },
            }),
        );
        plan.push_step(
            Section::BeforeLoop,
            Step::Action(ActionStep {
                action: ActionCall::SetSubjectPeriodicity {
                    subject: ValueInput::Variable(subj_id),
                    every_n_weeks: ValueInput::Constant(ConstantValue::Int(0)),
                },
            }),
        );

        // CreateGroupList with invalid range (3..=2) and 0 groups.
        let gl_id = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: gl_id,
                name: Some(String::from("gl")),
                base_type: BaseType::Entity(EntityType::GroupList),
                fallbacks: vec![FunctionCall::CreateGroupList {
                    name: ValueInput::Constant(ConstantValue::Text(String::from("G"))),
                    students_per_group_min: 3,
                    students_per_group_max: 2,
                    group_count: 0,
                    prefilled: false,
                }],
            }),
        );

        let diags = plan.validate(&sheet);
        let errors: Vec<&str> = diags
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Error)
            .map(|d| d.message.as_str())
            .collect();
        let warnings: Vec<&str> = diags
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Warning)
            .map(|d| d.message.as_str())
            .collect();

        assert!(errors.iter().any(|m| m.contains("rang d'une période")));
        assert!(errors.iter().any(|m| m.contains("négatif")));
        assert!(errors.iter().any(|m| m.contains("créneaux libres")));
        assert!(errors.iter().any(|m| m.contains("minute entière")));
        assert!(errors.iter().any(|m| m.contains("dépasse minuit")));
        assert!(errors.iter().any(|m| m.contains("au moins 1 minute")));
        assert!(errors.iter().any(|m| m.contains("périodicité")));
        assert!(errors.iter().any(|m| m.contains("supérieur ou égal")));
        assert!(warnings.iter().any(|m| m.contains("0 groupe")));
    }

    #[test]
    fn validation_catches_translate_and_empty_name_and_duplicates() {
        let sheet = pronote_sheet();
        let mut plan = ImportPlan::new();
        let c0 = plan.ensure_sheet_col(ColId::new(0));

        let v1 = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v1,
                name: Some(String::from("code")),
                base_type: BaseType::Scalar(ScalarType::Int),
                fallbacks: vec![FunctionCall::Translate {
                    output_type: ScalarType::Int,
                    input: ValueInput::column(c0),
                    entries: vec![
                        (String::from("A"), ConstantValue::Int(1)),
                        (String::from("a"), ConstantValue::Text(String::from("bad"))),
                    ],
                    case_sensitive: false,
                }],
            }),
        );

        let v2 = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v2,
                name: Some(String::from("code")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![],
            }),
        );

        let diags = plan.validate(&sheet);
        assert!(
            diags
                .iter()
                .any(|d| d.severity == DiagnosticSeverity::Warning
                    && d.message.contains("Clé dupliquée"))
        );
        assert!(
            diags.iter().any(
                |d| d.severity == DiagnosticSeverity::Error && d.message.contains("au lieu de")
            )
        );
        assert!(
            diags.iter().any(|d| d.severity == DiagnosticSeverity::Error
                && d.message.contains("porte déjà le nom"))
        );
        assert!(diags.iter().any(|d| d.severity == DiagnosticSeverity::Error
            && d.message.contains("au moins une fonction")));
    }

    #[test]
    fn validation_catches_self_reference_deleted_var_and_entity_from_column() {
        let sheet = pronote_sheet();
        let mut plan = ImportPlan::new();
        let c0 = plan.ensure_sheet_col(ColId::new(0));

        let v1 = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v1,
                name: Some(String::from("self_ref")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::Variable(v1),
                }],
            }),
        );

        let v2 = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v2,
                name: Some(String::from("bad_entity")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Entity(EntityType::Student),
                    input: ValueInput::column(c0),
                }],
            }),
        );

        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetStudentEmail {
                    student: ValueInput::Variable(VarId::new(999)),
                    email: ValueInput::Constant(ConstantValue::Text(String::from("  "))),
                },
            }),
        );

        let diags = plan.validate(&sheet);
        assert!(diags.iter().any(|d| d.message.contains("elle-même")));
        assert!(diags.iter().any(|d| {
            d.message
                .contains("ne peut pas lire directement une colonne")
        }));
        assert!(diags.iter().any(|d| d.message.contains("n'existe plus")));
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("e-mail ne peut pas être vide"))
        );
    }

    #[test]
    fn function_and_action_inputs_mut_match_inputs_order() {
        use super::super::catalog::{default_action_call, default_function_call};
        let sheet = pronote_sheet();
        let mut plan = ImportPlan::new();
        plan.sync_columns(&sheet);

        for kind in FunctionKind::ALL {
            let base = BaseType::ALL
                .into_iter()
                .find(|bt| FunctionKind::for_base_type(*bt).contains(&kind))
                .expect("every FunctionKind belongs to at least one BaseType");
            let mut call =
                default_function_call(kind, base, Section::PerRow, &[], &sheet, plan.columns());
            let expected_len = call.inputs().len();
            assert_eq!(
                call.inputs_mut().len(),
                expected_len,
                "inputs_mut len mismatch for {kind:?}"
            );

            for (idx, slot) in call.inputs_mut().into_iter().enumerate() {
                *slot = ValueInput::Variable(VarId::new((idx as u64) + 100));
            }
            let read_back: Vec<ValueInput> =
                call.inputs().into_iter().map(|(v, _)| v.clone()).collect();
            for (idx, val) in read_back.into_iter().enumerate() {
                assert_eq!(
                    val,
                    ValueInput::Variable(VarId::new((idx as u64) + 100)),
                    "order mismatch at slot {idx} for {kind:?}"
                );
            }
        }

        for kind in ActionKind::ALL {
            let mut call = default_action_call(kind, Section::PerRow, &[], &sheet, plan.columns());
            let expected_len = call.inputs().len();
            assert_eq!(
                call.inputs_mut().len(),
                expected_len,
                "inputs_mut len mismatch for {kind:?}"
            );

            for (idx, slot) in call.inputs_mut().into_iter().enumerate() {
                *slot = ValueInput::Variable(VarId::new((idx as u64) + 200));
            }
            let read_back: Vec<ValueInput> =
                call.inputs().into_iter().map(|(v, _)| v.clone()).collect();
            for (idx, val) in read_back.into_iter().enumerate() {
                assert_eq!(
                    val,
                    ValueInput::Variable(VarId::new((idx as u64) + 200)),
                    "order mismatch at slot {idx} for {kind:?}"
                );
            }
        }
    }

    #[test]
    fn variable_step_infer_value_type_covers_option_list_producer_and_cartesian() {
        let mut scope = BTreeMap::new();
        let opt_var = VarId::new(1);
        let list_var = VarId::new(2);
        scope.insert(
            opt_var,
            ValueType::Option(BaseType::Scalar(ScalarType::Text)),
        );
        scope.insert(
            list_var,
            ValueType::List(BaseType::Scalar(ScalarType::Text)),
        );

        // Direct scalar read -> Option
        let step_opt = VariableStep {
            id: VarId::new(3),
            name: Some(String::from("s")),
            base_type: BaseType::Scalar(ScalarType::Text),
            fallbacks: vec![FunctionCall::Value {
                base_type: BaseType::Scalar(ScalarType::Text),
                input: ValueInput::Variable(opt_var),
            }],
        };
        assert_eq!(
            step_opt.infer_value_type(&scope),
            ValueType::Option(BaseType::Scalar(ScalarType::Text))
        );

        // List producer (AllEntities) -> List
        let step_all = VariableStep {
            id: VarId::new(4),
            name: Some(String::from("p")),
            base_type: BaseType::Entity(EntityType::Period),
            fallbacks: vec![FunctionCall::AllEntities {
                entity_type: EntityType::Period,
            }],
        };
        assert_eq!(
            step_all.infer_value_type(&scope),
            ValueType::List(BaseType::Entity(EntityType::Period))
        );

        // Cartesian propagation from list_var into LookupSubject -> List<Subject>
        let step_cartesian = VariableStep {
            id: VarId::new(5),
            name: Some(String::from("m")),
            base_type: BaseType::Entity(EntityType::Subject),
            fallbacks: vec![FunctionCall::LookupSubject {
                name: ValueInput::Variable(list_var),
                case_sensitive: false,
            }],
        };
        assert_eq!(
            step_cartesian.infer_value_type(&scope),
            ValueType::List(BaseType::Entity(EntityType::Subject))
        );

        // CombineToList produces List directly even with only optional inputs
        let step_combine = VariableStep {
            id: VarId::new(6),
            name: Some(String::from("c")),
            base_type: BaseType::Scalar(ScalarType::Text),
            fallbacks: vec![FunctionCall::CombineToList {
                base_type: BaseType::Scalar(ScalarType::Text),
                items: vec![ValueInput::Variable(opt_var)],
            }],
        };
        assert_eq!(
            step_combine.infer_value_type(&scope),
            ValueType::List(BaseType::Scalar(ScalarType::Text))
        );
    }

    #[test]
    fn has_side_effect_classification_on_kind_call_and_step() {
        use super::super::catalog::default_function_call;

        let expected_side_effects = [
            FunctionKind::CreateStudent,
            FunctionKind::CreateSubject,
            FunctionKind::CreateTeacher,
            FunctionKind::CreateSlot,
            FunctionKind::CreateIncompat,
            FunctionKind::CreateGroupList,
            FunctionKind::CreateWeekPattern,
            FunctionKind::CreatePeriod,
        ];

        let sheet = pronote_sheet();
        let mut plan = ImportPlan::new();
        plan.sync_columns(&sheet);
        let mut side_effect_count = 0usize;
        for kind in FunctionKind::ALL {
            let expected = expected_side_effects.contains(&kind);
            assert_eq!(
                kind.has_side_effect(),
                expected,
                "unexpected has_side_effect for {kind:?}"
            );
            if expected {
                side_effect_count += 1;
            }

            let base = BaseType::ALL
                .into_iter()
                .find(|bt| FunctionKind::for_base_type(*bt).contains(&kind))
                .expect("every FunctionKind belongs to at least one BaseType");
            let call =
                default_function_call(kind, base, Section::PerRow, &[], &sheet, plan.columns());
            assert_eq!(call.has_side_effect(), expected);
        }
        assert_eq!(side_effect_count, 8);

        let empty_step = VariableStep {
            id: VarId::new(1),
            name: None,
            base_type: BaseType::Entity(EntityType::Period),
            fallbacks: vec![],
        };
        assert!(!empty_step.has_side_effect());

        let lookup_only = VariableStep {
            id: VarId::new(2),
            name: None,
            base_type: BaseType::Entity(EntityType::Period),
            fallbacks: vec![FunctionCall::LookupPeriod {
                rank: ValueInput::Constant(ConstantValue::Int(1)),
            }],
        };
        assert!(!lookup_only.has_side_effect());

        let lookup_or_create = VariableStep {
            id: VarId::new(3),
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
        };
        assert!(lookup_or_create.has_side_effect());
    }

    #[test]
    fn anonymous_variable_step_validation_and_scoping() {
        let sheet = pronote_sheet();

        // 1. Valid plan with multiple anonymous side-effect steps (BeforeLoop + PerRow)
        //    and named steps: 0 diagnostics, anonymous steps excluded from scope.
        let mut plan = ImportPlan::new();
        let anon_period = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: anon_period,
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
            }),
        );
        let anon_subj = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: anon_subj,
                name: None,
                base_type: BaseType::Entity(EntityType::Subject),
                fallbacks: vec![FunctionCall::CreateSubject {
                    name: ValueInput::Constant(ConstantValue::Text(String::from("Maths"))),
                    with_interrogation: true,
                }],
            }),
        );
        let periodes_id = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: periodes_id,
                name: Some(String::from("periodes")),
                base_type: BaseType::Entity(EntityType::Period),
                fallbacks: vec![FunctionCall::AllEntities {
                    entity_type: EntityType::Period,
                }],
            }),
        );
        let anon_row_subj = plan.alloc_var_id();
        let c1 = plan.ensure_sheet_col(ColId::new(1));
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: anon_row_subj,
                name: None,
                base_type: BaseType::Entity(EntityType::Subject),
                fallbacks: vec![FunctionCall::CreateSubject {
                    name: ValueInput::column(c1),
                    with_interrogation: true,
                }],
            }),
        );

        let diags = plan.validate(&sheet);
        assert!(diags.is_empty(), "Expected 0 diagnostics, got: {diags:#?}");

        // Anonymous steps are findable by ID, have variable_name() == None, and
        // are NEVER exposed in available_vars_before().
        assert!(plan.find_variable(anon_period).is_some());
        assert_eq!(plan.variable_name(anon_period), None);
        assert_eq!(plan.variable_name(periodes_id), Some("periodes"));

        let before_avail = plan.available_vars_before(Section::BeforeLoop, plan.before_loop.len());
        assert_eq!(
            before_avail.iter().map(|v| v.id).collect::<Vec<_>>(),
            vec![periodes_id]
        );
        let per_row_avail = plan.available_vars_before(Section::PerRow, plan.per_row.len());
        assert_eq!(
            per_row_avail.iter().map(|v| v.id).collect::<Vec<_>>(),
            vec![periodes_id]
        );

        // 2. Anonymous step without any side-effect function -> Error.
        let mut no_side_effect_plan = ImportPlan::new();
        let pure_anon = no_side_effect_plan.alloc_var_id();
        no_side_effect_plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: pure_anon,
                name: None,
                base_type: BaseType::Entity(EntityType::Period),
                fallbacks: vec![FunctionCall::LookupPeriod {
                    rank: ValueInput::Constant(ConstantValue::Int(1)),
                }],
            }),
        );
        let diags = no_side_effect_plan.validate(&sheet);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].severity, DiagnosticSeverity::Error);
        assert_eq!(
            diags[0].message,
            "Cette étape sans nom ne contient aucune fonction modifiant le document : donnez-lui un nom ou ajoutez une fonction de création."
        );

        // 3. Downstream reference to an anonymous step -> clear error message.
        let mut bad_ref_plan = plan.clone();
        bad_ref_plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetSubjectDuration {
                    subject: ValueInput::Variable(anon_subj),
                    duration: ValueInput::Constant(ConstantValue::Duration(60)),
                },
            }),
        );
        let diags = bad_ref_plan.validate(&sheet);
        assert_eq!(diags.len(), 1, "Expected 1 error, got: {diags:#?}");
        assert_eq!(diags[0].severity, DiagnosticSeverity::Error);
        assert_eq!(
            diags[0].message,
            "Le champ « Matière » référence une étape dont le résultat n'est pas stocké dans une variable."
        );

        // 4. Anonymous step still validates empty fallbacks, type mismatch, and domain rules.
        let mut bad_anon_details = ImportPlan::new();
        let bad_id = bad_anon_details.alloc_var_id();
        bad_anon_details.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: bad_id,
                name: None,
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![FunctionCall::CreatePeriod {
                    week_count: ValueInput::Constant(ConstantValue::Int(-1)),
                }],
            }),
        );
        let diags = bad_anon_details.validate(&sheet);
        assert!(
            diags
                .iter()
                .any(|d| d.severity == DiagnosticSeverity::Error
                    && d.message.contains("incompatible")),
            "expected return type mismatch error: {diags:#?}"
        );
        assert!(
            diags
                .iter()
                .any(|d| d.severity == DiagnosticSeverity::Error && d.message.contains("négatif")),
            "expected domain constraint error: {diags:#?}"
        );
    }

    #[test]
    fn plan_col_id_allocation_sync_and_export_only_referenced() {
        let sheet = pronote_sheet();
        let mut plan = ImportPlan::new();
        plan.sync_columns(&sheet);

        // All 5 columns of pronote_sheet got deterministic PlanColIds 1..=5.
        assert_eq!(plan.columns().len(), 5);
        for i in 0..5u32 {
            let plan_col = plan
                .plan_col_id_for_sheet_col(ColId::new(i))
                .expect("every sheet column must be bound");
            assert_eq!(plan_col, PlanColId::new((i as u64) + 1));
            assert_eq!(
                plan.live_column(plan_col),
                Some(&LiveColumn::Bound(ColId::new(i)))
            );
            assert_eq!(
                plan.resolve_col_for_sheet(plan_col, &sheet),
                Some(ColId::new(i))
            );
        }

        // Re-syncing is idempotent and does not allocate duplicates.
        plan.sync_columns(&sheet);
        assert_eq!(plan.columns().len(), 5);
        assert_eq!(plan.ensure_sheet_col(ColId::new(2)), PlanColId::new(3));

        // Reference only col 0 ("Élèves") and col 3 ("Option 3").
        let c0 = plan.ensure_sheet_col(ColId::new(0));
        let c3 = plan.ensure_sheet_col(ColId::new(3));
        let v1 = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v1,
                name: Some(String::from("a")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(c0),
                }],
            }),
        );
        let v2 = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v2,
                name: Some(String::from("b")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(c3),
                }],
            }),
        );

        assert_eq!(
            plan.referenced_col_ids(),
            BTreeSet::from([c0, c3]),
            "only referenced columns should be reported"
        );

        // Export in ByHeader mode contains ONLY referenced columns as ByHeader.
        plan.column_ref_mode = ColumnRefMode::ByHeader;
        let exported_header = plan.export_columns(&sheet).expect("valid ByHeader export");
        assert_eq!(
            exported_header,
            BTreeMap::from([
                (c0, ColumnRef::ByHeader(String::from("Élèves"))),
                (c3, ColumnRef::ByHeader(String::from("Option 3"))),
            ])
        );

        // Export in ByIndex mode contains ONLY referenced columns as 0-based positions.
        plan.column_ref_mode = ColumnRefMode::ByIndex;
        let exported_index = plan.export_columns(&sheet).expect("valid ByIndex export");
        assert_eq!(
            exported_index,
            BTreeMap::from([(c0, ColumnRef::ByIndex(0)), (c3, ColumnRef::ByIndex(3))])
        );
    }

    #[test]
    fn bind_serialized_columns_unresolved_validation_and_reresolution() {
        let mut plan = ImportPlan::new();
        let p_missing_hdr = PlanColId::new(10);
        let p_ambig_hdr = PlanColId::new(20);
        let p_oob_idx = PlanColId::new(30);
        let p_ok_hdr = PlanColId::new(40);
        let p_unknown = PlanColId::new(99);

        let add_var = |plan: &mut ImportPlan, name: &str, col: PlanColId| {
            let id = plan.alloc_var_id();
            plan.push_step(
                Section::PerRow,
                Step::Variable(VariableStep {
                    id,
                    name: Some(String::from(name)),
                    base_type: BaseType::Scalar(ScalarType::Text),
                    fallbacks: vec![FunctionCall::Value {
                        base_type: BaseType::Scalar(ScalarType::Text),
                        input: ValueInput::required_column(col),
                    }],
                }),
            );
        };
        add_var(&mut plan, "v_missing", p_missing_hdr);
        add_var(&mut plan, "v_ambig", p_ambig_hdr);
        add_var(&mut plan, "v_oob", p_oob_idx);
        add_var(&mut plan, "v_ok", p_ok_hdr);
        add_var(&mut plan, "v_unknown", p_unknown);

        // Sheet 1: has "Élèves" (unique), two "Option" (ambiguous), and only 3 columns total.
        let sheet1 = Sheet::new(
            vec![
                (ColId::new(0), Some("Élèves".into())),
                (ColId::new(1), Some("Option".into())),
                (ColId::new(2), Some("Option".into())),
            ],
            Vec::new(),
        )
        .unwrap();

        let serialized = BTreeMap::from([
            (p_missing_hdr, ColumnRef::ByHeader(String::from("Classe"))),
            (p_ambig_hdr, ColumnRef::ByHeader(String::from("Option"))),
            (p_oob_idx, ColumnRef::ByIndex(5)),
            (p_ok_hdr, ColumnRef::ByHeader(String::from("Élèves"))),
        ]);

        plan.bind_serialized_columns(serialized, &sheet1);

        assert_eq!(
            plan.live_column(p_missing_hdr),
            Some(&LiveColumn::Unresolved(ColumnRef::ByHeader(String::from(
                "Classe"
            ))))
        );
        assert_eq!(
            plan.live_column(p_ambig_hdr),
            Some(&LiveColumn::Unresolved(ColumnRef::ByHeader(String::from(
                "Option"
            ))))
        );
        assert_eq!(
            plan.live_column(p_oob_idx),
            Some(&LiveColumn::Unresolved(ColumnRef::ByIndex(5)))
        );
        assert_eq!(
            plan.live_column(p_ok_hdr),
            Some(&LiveColumn::Bound(ColId::new(0)))
        );
        assert_eq!(plan.live_column(p_unknown), None);

        // Remaining sheet1 columns (ColId 1 and 2) got fresh IDs > max seen (99).
        let col1_id = plan
            .plan_col_id_for_sheet_col(ColId::new(1))
            .expect("sheet col 1 synced");
        let col2_id = plan
            .plan_col_id_for_sheet_col(ColId::new(2))
            .expect("sheet col 2 synced");
        assert!(col1_id.get() > 99);
        assert!(col2_id.get() > col1_id.get());

        // Validation reports clear French diagnostics for each broken column, and none for v_ok.
        let diags = plan.validate(&sheet1);
        assert_eq!(diags.len(), 4, "expected 4 errors, got: {diags:#?}");
        assert!(
            diags[0].message.contains("« Classe »") && diags[0].message.contains("introuvable")
        );
        assert!(
            diags[1].message.contains("« Option »")
                && diags[1].message.contains("ambigu")
                && diags[1].message.contains("2 colonnes")
        );
        assert!(diags[2].message.contains("n° 6") && diags[2].message.contains("introuvable"));
        assert!(diags[3].message.contains("#99") && diags[3].message.contains("introuvable"));

        // export_columns returns None while unresolved/unknown columns are referenced.
        assert!(plan.export_columns(&sheet1).is_none());

        // Sheet 2 fixes "Classe", deduplicates "Option", and adds a 6th column (index 5).
        let sheet2 = Sheet::new(
            vec![
                (ColId::new(0), Some("Élèves".into())),
                (ColId::new(1), Some("Classe".into())),
                (ColId::new(2), Some("Option".into())),
                (ColId::new(3), Some("Autre 1".into())),
                (ColId::new(4), Some("Autre 2".into())),
                (ColId::new(5), Some("Sixième".into())),
            ],
            Vec::new(),
        )
        .unwrap();

        // sync_columns re-attempts Unresolved entries and promotes all three to Bound!
        plan.sync_columns(&sheet2);
        assert_eq!(
            plan.live_column(p_missing_hdr),
            Some(&LiveColumn::Bound(ColId::new(1)))
        );
        assert_eq!(
            plan.live_column(p_ambig_hdr),
            Some(&LiveColumn::Bound(ColId::new(2)))
        );
        assert_eq!(
            plan.live_column(p_oob_idx),
            Some(&LiveColumn::Bound(ColId::new(5)))
        );

        // Remove the unknown-id step; now all remaining steps validate cleanly!
        plan.remove_step(Section::PerRow, 4);
        assert!(plan.validate(&sheet2).is_empty());
        assert!(plan.export_columns(&sheet2).is_some());
    }

    #[test]
    fn hidden_column_round_trip_preserves_binding_and_validates_absence() {
        let full_sheet = pronote_sheet();
        let mut plan = ImportPlan::new();
        plan.sync_columns(&full_sheet);

        let c1 = plan.ensure_sheet_col(ColId::new(1));
        let v1 = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v1,
                name: Some(String::from("opt1")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(c1),
                }],
            }),
        );
        assert!(plan.validate(&full_sheet).is_empty());

        // Hide ColId(1) via subtable (only ColId(0) and ColId(2) remain).
        let hidden_sheet = full_sheet
            .subtable(&[RowId::new(1)], &[ColId::new(0), ColId::new(2)])
            .unwrap();
        plan.sync_columns(&hidden_sheet);

        // Binding is NOT pruned during editing, so c1 still points to Bound(ColId(1)).
        assert_eq!(
            plan.live_column(c1),
            Some(&LiveColumn::Bound(ColId::new(1)))
        );
        let diags = plan.validate(&hidden_sheet);
        assert_eq!(diags.len(), 1);
        assert!(diags[0].message.contains("n'existe plus dans le tableau"));

        // Restoring the full sheet makes the plan valid again with zero user intervention!
        plan.sync_columns(&full_sheet);
        assert!(plan.validate(&full_sheet).is_empty());
    }

    #[test]
    fn missing_column_required_vs_optional_validation_and_ambiguous_always_error() {
        let p_missing_hdr = PlanColId::new(10);
        let p_missing_idx = PlanColId::new(20);
        let p_ambig_hdr = PlanColId::new(30);
        let p_ok_hdr = PlanColId::new(40);

        // Convenience helpers check.
        assert_eq!(
            ValueInput::column(p_missing_hdr).as_column(),
            Some(p_missing_hdr)
        );
        assert!(!ValueInput::column(p_missing_hdr).is_required_column());
        assert_eq!(
            ValueInput::required_column(p_missing_hdr).as_column(),
            Some(p_missing_hdr)
        );
        assert!(ValueInput::required_column(p_missing_hdr).is_required_column());
        assert!(!ValueInput::Unset.is_required_column());

        let sheet = Sheet::new(
            vec![
                (ColId::new(0), Some("Élèves".into())),
                (ColId::new(1), Some("Option".into())),
                (ColId::new(2), Some("Option".into())),
            ],
            Vec::new(),
        )
        .unwrap();

        let serialized = BTreeMap::from([
            (p_missing_hdr, ColumnRef::ByHeader(String::from("Option 3"))),
            (p_missing_idx, ColumnRef::ByIndex(5)),
            (p_ambig_hdr, ColumnRef::ByHeader(String::from("Option"))),
            (p_ok_hdr, ColumnRef::ByHeader(String::from("Élèves"))),
        ]);

        // 1. Optional missing columns (ByHeader and ByIndex) -> non-blocking Warning!
        let mut opt_plan = ImportPlan::new();
        let v1 = opt_plan.alloc_var_id();
        opt_plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v1,
                name: Some(String::from("opt_hdr")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(p_missing_hdr),
                }],
            }),
        );
        let v2 = opt_plan.alloc_var_id();
        opt_plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v2,
                name: Some(String::from("opt_idx")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(p_missing_idx),
                }],
            }),
        );
        let v3 = opt_plan.alloc_var_id();
        opt_plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v3,
                name: Some(String::from("ok")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(p_ok_hdr),
                }],
            }),
        );
        opt_plan.bind_serialized_columns(serialized.clone(), &sheet);

        let diags = opt_plan.validate(&sheet);
        assert_eq!(diags.len(), 2, "expected 2 warnings, got: {diags:#?}");
        assert!(!opt_plan.has_errors(&sheet));
        assert_eq!(diags[0].severity, DiagnosticSeverity::Warning);
        assert!(diags[0].message.contains("« Option 3 »") && diags[0].message.contains("ignorée"));
        assert_eq!(diags[1].severity, DiagnosticSeverity::Warning);
        assert!(diags[1].message.contains("n° 6") && diags[1].message.contains("ignorée"));

        // Codegen resolution & export succeed for non-blocking optional missing columns.
        assert_eq!(
            opt_plan.resolve_col_ref_for_codegen(p_missing_hdr, &sheet),
            Some(ColumnRef::ByHeader(String::from("Option 3")))
        );
        assert_eq!(
            opt_plan.resolve_col_ref_for_codegen(p_missing_idx, &sheet),
            Some(ColumnRef::ByIndex(5))
        );
        assert_eq!(
            opt_plan.resolve_col_ref_for_codegen(p_ok_hdr, &sheet),
            Some(ColumnRef::ByHeader(String::from("Élèves")))
        );
        assert!(opt_plan.export_columns(&sheet).is_some());

        // 2. Ambiguous header is ALWAYS an Error, even when required == false.
        let mut ambig_plan = ImportPlan::new();
        let va = ambig_plan.alloc_var_id();
        ambig_plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: va,
                name: Some(String::from("ambig")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(p_ambig_hdr),
                }],
            }),
        );
        ambig_plan.bind_serialized_columns(serialized.clone(), &sheet);

        let diags = ambig_plan.validate(&sheet);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].severity, DiagnosticSeverity::Error);
        assert!(diags[0].message.contains("« Option »") && diags[0].message.contains("ambigu"));
        assert!(ambig_plan.has_errors(&sheet));
        assert_eq!(
            ambig_plan.resolve_col_ref_for_codegen(p_ambig_hdr, &sheet),
            None
        );
        assert!(ambig_plan.export_columns(&sheet).is_none());

        // 3. Same missing column required in step A and optional in step B -> Error on A, Warning on B.
        let mut mixed_plan = ImportPlan::new();
        let v_req = mixed_plan.alloc_var_id();
        mixed_plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_req,
                name: Some(String::from("step_a")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::required_column(p_missing_hdr),
                }],
            }),
        );
        let v_opt = mixed_plan.alloc_var_id();
        mixed_plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_opt,
                name: Some(String::from("step_b")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(p_missing_hdr),
                }],
            }),
        );
        mixed_plan.bind_serialized_columns(serialized, &sheet);

        let diags = mixed_plan.validate(&sheet);
        assert_eq!(
            diags.len(),
            2,
            "expected 1 error + 1 warning, got: {diags:#?}"
        );
        assert!(mixed_plan.has_errors(&sheet));
        assert_eq!(
            diags[0].location,
            DiagnosticLocation::Step {
                section: Section::PerRow,
                index: 0,
            }
        );
        assert_eq!(diags[0].severity, DiagnosticSeverity::Error);
        assert!(
            diags[0].message.contains("obligatoire") && diags[0].message.contains("« Option 3 »")
        );
        assert_eq!(
            diags[1].location,
            DiagnosticLocation::Step {
                section: Section::PerRow,
                index: 1,
            }
        );
        assert_eq!(diags[1].severity, DiagnosticSeverity::Warning);
        assert!(diags[1].message.contains("« Option 3 »") && diags[1].message.contains("ignorée"));
    }
}
