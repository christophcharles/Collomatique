//! Pure-Rust Python script code generator for Import Assistant v2.
//!
//! Translates a validated [`ImportPlan`] plus the active [`Sheet`] and
//! [`SheetReadParams`] into a standalone, human-readable Python 3 script using
//! `collomatique` (`clm.open_sheet`, `clm.default_document`, `doc.transaction`,
//! `doc.save`).
//!
//! This module intentionally has zero GTK, Relm4, or Libadwaita imports so it
//! can be unit-tested and executed end-to-end against the embedded Python
//! interpreter without a display server.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};

use chrono::{Datelike, Timelike};
use collomatique_sheets::Sheet;

use crate::widgets::sheet_params::{SheetReadParams, SheetSourceParams};

use super::catalog;
#[cfg(test)]
use super::model::sanitize_base_identifier;
use super::model::{
    ActionCall, BaseType, ColumnRef, ConstantValue, DiagnosticSeverity, EntityType, ExpandedPlan,
    FullNameSplitMode, FunctionCall, ImportPlan, NamePart, PlanColId, PlanDiagnostic,
    RESERVED_IDENTIFIERS, ScalarType, Section, Step, ValueInput, ValueType, VarId, VariableStep,
    alloc_python_identifier,
};
use super::persistence;

// ============================================================================
// Public error type & entry point
// ============================================================================

/// Error returned when an [`ImportPlan`] cannot be compiled into Python code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodegenError {
    /// Plan validation reported one or more [`DiagnosticSeverity::Error`] findings.
    InvalidPlan(Vec<PlanDiagnostic>),
}

impl fmt::Display for CodegenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CodegenError::InvalidPlan(errors) => {
                writeln!(
                    f,
                    "Impossible de générer le script : le plan contient {} erreur(s) :",
                    errors.len()
                )?;
                for err in errors {
                    writeln!(f, "  - {}", err.message)?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for CodegenError {}

/// Generates a standalone Python 3 import script for `plan`.
///
/// Calls `plan.validate(sheet)` first and refuses generation with
/// [`CodegenError::InvalidPlan`] if any [`DiagnosticSeverity::Error`] is found.
/// Warnings do not block code generation; an empty `transaction_label` falls
/// back to `"Importation"`.
pub fn generate_script(
    plan: &ImportPlan,
    sheet: &Sheet,
    read_params: &SheetReadParams,
) -> Result<String, CodegenError> {
    let errors: Vec<PlanDiagnostic> = plan
        .validate(sheet)
        .into_iter()
        .filter(|d| d.severity == DiagnosticSeverity::Error)
        .collect();
    if !errors.is_empty() {
        return Err(CodegenError::InvalidPlan(errors));
    }

    let expanded = plan.expand_with_mapping();
    let elem_plan = &expanded.plan;

    let var_types = elem_plan.infer_var_types();
    let scope = IdentifierScope::from_plan(elem_plan);
    let col_usages = ColumnUsagePlan::analyze(plan, &expanded, sheet);
    let features = UsedFeatures::scan(elem_plan, sheet, &var_types, &col_usages);

    let tx_label = {
        let trimmed = plan.transaction_label.trim();
        if trimmed.is_empty() {
            "Importation"
        } else {
            trimmed
        }
    };

    let mut out = String::with_capacity(4096);

    emit_header_and_imports(&mut out, tx_label, &features);
    emit_constants(&mut out, tx_label, read_params);
    emit_helpers(&mut out, &features);
    emit_main(
        &mut out,
        elem_plan,
        sheet,
        read_params,
        &var_types,
        &scope,
        &col_usages,
    );

    let columns = plan
        .export_columns(sheet)
        .expect("validated plan guarantees every referenced column is exportable");
    let script_with_plan = persistence::append_embedded_plan(&out, plan, columns)
        .expect("validated plan guarantees JSON-serializable values");

    Ok(script_with_plan)
}

// ============================================================================
// Identifier sanitization & scoping
// ============================================================================

/// Allocates collision-free Python variable names for every [`VarId`] in a plan.
struct IdentifierScope {
    used: BTreeSet<String>,
    names: BTreeMap<VarId, String>,
}

impl IdentifierScope {
    fn new() -> Self {
        let mut used = BTreeSet::new();
        for &reserved in RESERVED_IDENTIFIERS {
            used.insert(reserved.to_owned());
        }
        IdentifierScope {
            used,
            names: BTreeMap::new(),
        }
    }

    fn from_plan(plan: &ImportPlan) -> Self {
        let mut scope = Self::new();
        for section in [Section::BeforeLoop, Section::PerRow] {
            for step in plan.section(section) {
                if let Step::Variable(var) = step
                    && let Some(ref name) = var.name
                {
                    scope.allocate(var.id, name);
                }
            }
        }
        scope
    }

    fn allocate(&mut self, var_id: VarId, raw_name: &str) -> String {
        let chosen = alloc_python_identifier(&mut self.used, raw_name);
        self.names.insert(var_id, chosen.clone());
        chosen
    }

    fn py_name(&self, var_id: VarId) -> &str {
        self.names
            .get(&var_id)
            .map(String::as_str)
            .expect("every VarId in a validated plan is allocated in IdentifierScope")
    }

    fn loop_item_name(&self, var_id: VarId) -> String {
        format!("_{}_item", self.py_name(var_id))
    }
}

// ============================================================================
// Static column usage analysis (required vs optional-only columns)
// ============================================================================

struct ColumnUsage {
    col_ref: ColumnRef,
    /// Deduplicated human-readable labels of steps requiring this column (`required: true`).
    required_by: Vec<String>,
}

struct ColumnUsagePlan {
    /// All referenced columns grouped by [`ColumnRef`] in first-seen order.
    usages: Vec<ColumnUsage>,
}

fn step_requirement_label(step: &Step) -> String {
    match step {
        Step::Variable(var) => match var.name.as_deref() {
            Some(raw) if !raw.trim().is_empty() => sanitize_comment(raw.trim()),
            _ => {
                let labels: Vec<&str> = var
                    .fallbacks
                    .iter()
                    .map(|f| catalog::function_meta(f.kind()).label)
                    .collect();
                if labels.is_empty() {
                    format!("var#{}", var.id.get())
                } else {
                    sanitize_comment(&labels.join(" puis "))
                }
            }
        },
        Step::Action(act) => sanitize_comment(catalog::action_meta(act.action.kind()).label),
        Step::Macro(m) => {
            if m.name.trim().is_empty() {
                format!("var#{}", m.id.get())
            } else {
                sanitize_comment(m.name.trim())
            }
        }
    }
}

impl ColumnUsagePlan {
    fn analyze(original: &ImportPlan, expanded: &ExpandedPlan, sheet: &Sheet) -> Self {
        let mut usages: Vec<ColumnUsage> = Vec::new();
        for section in [Section::BeforeLoop, Section::PerRow] {
            for (exp_idx, step) in expanded.plan.section(section).iter().enumerate() {
                let orig_step = &original.section(section)[expanded.origin(section, exp_idx)];
                let step_label = step_requirement_label(orig_step);
                for (input, _) in step.inputs() {
                    if let ValueInput::Column { id, required } = input {
                        let col_ref = expanded
                            .plan
                            .resolve_col_ref_for_codegen(*id, sheet)
                            .expect("validated plan guarantees column resolves for codegen");
                        let entry = match usages.iter_mut().find(|u| u.col_ref == col_ref) {
                            Some(existing) => existing,
                            None => {
                                usages.push(ColumnUsage {
                                    col_ref,
                                    required_by: Vec::new(),
                                });
                                usages.last_mut().expect("just pushed")
                            }
                        };
                        if *required && !entry.required_by.contains(&step_label) {
                            entry.required_by.push(step_label.clone());
                        }
                    }
                }
            }
        }
        ColumnUsagePlan { usages }
    }

    fn is_required(&self, col_ref: &ColumnRef) -> bool {
        self.usages
            .iter()
            .find(|u| &u.col_ref == col_ref)
            .is_some_and(|u| !u.required_by.is_empty())
    }

    fn required_columns(&self) -> impl Iterator<Item = &ColumnUsage> {
        self.usages.iter().filter(|u| !u.required_by.is_empty())
    }

    fn optional_only_columns(&self) -> impl Iterator<Item = &ColumnUsage> {
        self.usages.iter().filter(|u| u.required_by.is_empty())
    }
}

// ============================================================================
// Feature & helper usage scanner (minimal imports & helpers)
// ============================================================================

#[derive(Default)]
struct UsedFeatures {
    // Conditional stdlib imports
    datetime: bool,
    itertools: bool,
    unicodedata: bool,

    // Optional column cell readers
    read_text: bool,
    read_int: bool,
    read_float: bool,
    read_bool: bool,
    read_date: bool,
    read_time: bool,
    read_duration: bool,
    read_weekday: bool,

    // Helper functions
    duration_to_minutes: bool,
    split_full_name: bool,
    split_text: bool,
    lookup_student: bool,
    create_student: bool,
    lookup_subject: bool,
    create_subject: bool,
    lookup_teacher: bool,
    create_teacher: bool,
    lookup_incompat: bool,
    create_incompat: bool,
    lookup_group_list: bool,
    create_group_list: bool,
    lookup_week_pattern: bool,
    create_week_pattern: bool,
    lookup_period: bool,
    add_student_to_group: bool,
}

impl UsedFeatures {
    fn scan(
        plan: &ImportPlan,
        sheet: &Sheet,
        var_types: &BTreeMap<VarId, ValueType>,
        col_usages: &ColumnUsagePlan,
    ) -> Self {
        let mut used = UsedFeatures::default();

        for section in [Section::BeforeLoop, Section::PerRow] {
            for step in plan.section(section) {
                if step.list_domain(var_types).len() >= 2 {
                    used.itertools = true;
                }

                for (input, expected) in step.inputs() {
                    used.record_input(input, expected.base_type, plan, sheet, col_usages);
                }

                match step {
                    Step::Variable(var) => {
                        for func in &var.fallbacks {
                            used.record_function(func);
                        }
                    }
                    Step::Action(act) => {
                        used.record_action(&act.action);
                    }
                    Step::Macro(_) => {
                        unreachable!("macros must be expanded before feature scanning")
                    }
                }
            }
        }

        if used.read_weekday {
            used.unicodedata = true;
        }

        used
    }

    fn record_input(
        &mut self,
        input: &ValueInput,
        expected_base: BaseType,
        plan: &ImportPlan,
        sheet: &Sheet,
        col_usages: &ColumnUsagePlan,
    ) {
        match input {
            ValueInput::Column { id, .. } => {
                let scalar = expected_base
                    .as_scalar()
                    .expect("validated plan forbids reading a column as an entity");
                let col_ref = plan
                    .resolve_col_ref_for_codegen(*id, sheet)
                    .expect("validated plan guarantees column resolves for codegen");
                let is_required = col_usages.is_required(&col_ref);
                match scalar {
                    ScalarType::Weekday => self.read_weekday = true,
                    ScalarType::Text if !is_required => self.read_text = true,
                    ScalarType::Int if !is_required => self.read_int = true,
                    ScalarType::Float if !is_required => self.read_float = true,
                    ScalarType::Bool if !is_required => self.read_bool = true,
                    ScalarType::Date if !is_required => self.read_date = true,
                    ScalarType::Time if !is_required => self.read_time = true,
                    ScalarType::Duration if !is_required => self.read_duration = true,
                    _ => {}
                }
            }
            ValueInput::Constant(c) => self.record_constant(c),
            ValueInput::Variable(_) | ValueInput::Unset => {}
        }
    }

    fn record_constant(&mut self, c: &ConstantValue) {
        if matches!(
            c,
            ConstantValue::Date(_) | ConstantValue::Time(_) | ConstantValue::Duration(_)
        ) {
            self.datetime = true;
        }
    }

    fn record_function(&mut self, func: &FunctionCall) {
        match func {
            FunctionCall::SplitFullName { .. } => self.split_full_name = true,
            FunctionCall::SplitText { .. } => self.split_text = true,
            FunctionCall::Translate { entries, .. } => {
                for (_, val) in entries {
                    self.record_constant(val);
                }
            }
            FunctionCall::LookupStudent { .. } => self.lookup_student = true,
            FunctionCall::CreateStudent { .. } => self.create_student = true,
            FunctionCall::LookupSubject { .. } => self.lookup_subject = true,
            FunctionCall::CreateSubject { .. } => self.create_subject = true,
            FunctionCall::LookupTeacher { .. } => self.lookup_teacher = true,
            FunctionCall::CreateTeacher { .. } => self.create_teacher = true,
            FunctionCall::LookupIncompat { .. } => self.lookup_incompat = true,
            FunctionCall::CreateIncompat { .. } => self.create_incompat = true,
            FunctionCall::LookupGroupList { .. } => self.lookup_group_list = true,
            FunctionCall::CreateGroupList { .. } => self.create_group_list = true,
            FunctionCall::LookupWeekPattern { .. } => self.lookup_week_pattern = true,
            FunctionCall::CreateWeekPattern { .. } => self.create_week_pattern = true,
            FunctionCall::LookupPeriod { .. } => self.lookup_period = true,
            FunctionCall::Value { .. }
            | FunctionCall::CombineToList { .. }
            | FunctionCall::AllEntities { .. }
            | FunctionCall::CreateSlot { .. }
            | FunctionCall::CreatePeriod { .. } => {}
        }
    }

    fn record_action(&mut self, action: &ActionCall) {
        match action {
            ActionCall::SetSubjectDuration { .. } | ActionCall::AddIncompatTimeSlot { .. } => {
                self.duration_to_minutes = true;
            }
            ActionCall::AddStudentToGroup { .. } => {
                self.add_student_to_group = true;
            }
            _ => {}
        }
    }
}

// ============================================================================
// Python literals & formatting utilities
// ============================================================================

fn py_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\x00"),
            c if c.is_control() => {
                let code = c as u32;
                if code <= 0xFF {
                    let _ = write!(out, "\\x{code:02x}");
                } else if code <= 0xFFFF {
                    let _ = write!(out, "\\u{code:04x}");
                } else {
                    let _ = write!(out, "\\U{code:08x}");
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn py_bool(b: bool) -> &'static str {
    if b { "True" } else { "False" }
}

fn py_weekday(weekday: collomatique_time::Weekday) -> &'static str {
    match weekday.into_inner() {
        chrono::Weekday::Mon => "clm.Weekday.MONDAY",
        chrono::Weekday::Tue => "clm.Weekday.TUESDAY",
        chrono::Weekday::Wed => "clm.Weekday.WEDNESDAY",
        chrono::Weekday::Thu => "clm.Weekday.THURSDAY",
        chrono::Weekday::Fri => "clm.Weekday.FRIDAY",
        chrono::Weekday::Sat => "clm.Weekday.SATURDAY",
        chrono::Weekday::Sun => "clm.Weekday.SUNDAY",
    }
}

fn py_constant(constant: &ConstantValue) -> String {
    match constant {
        ConstantValue::Text(s) => py_str(s),
        ConstantValue::Int(i) => i.to_string(),
        ConstantValue::Float(x) => {
            if x.fract() == 0.0 {
                format!("{x:.1}")
            } else {
                format!("{x}")
            }
        }
        ConstantValue::Bool(b) => py_bool(*b).to_owned(),
        ConstantValue::Date(d) => {
            format!("datetime.date({}, {}, {})", d.year(), d.month(), d.day())
        }
        ConstantValue::Time(t) => {
            if t.second() == 0 && t.nanosecond() == 0 {
                format!("datetime.time({}, {})", t.hour(), t.minute())
            } else {
                format!(
                    "datetime.time({}, {}, {})",
                    t.hour(),
                    t.minute(),
                    t.second()
                )
            }
        }
        ConstantValue::Duration(mins) => format!("datetime.timedelta(minutes={mins})"),
        ConstantValue::Weekday(w) => py_weekday(*w).to_owned(),
    }
}

fn sanitize_comment(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

fn sanitize_docstring_title(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace("\"\"\"", "\\\"\\\"\\\"")
        .replace(['\r', '\n'], " ")
}

fn write_indented(out: &mut String, indent: usize, line: &str) {
    for _ in 0..indent {
        out.push_str("    ");
    }
    out.push_str(line);
    out.push('\n');
}

fn entity_collection_attr(entity: EntityType) -> &'static str {
    match entity {
        EntityType::Student => "students",
        EntityType::Subject => "subjects",
        EntityType::Teacher => "teachers",
        EntityType::Slot => "slots",
        EntityType::Incompat => "incompats",
        EntityType::GroupList => "group_lists",
        EntityType::WeekPattern => "week_patterns",
        EntityType::Period => "periods",
    }
}

fn col_key_literal(col_ref: &ColumnRef) -> String {
    match col_ref {
        ColumnRef::ByHeader(header) => py_str(header),
        ColumnRef::ByIndex(pos) => pos.to_string(),
    }
}

fn col_read_expr(
    plan_col_id: PlanColId,
    expected_base: BaseType,
    plan: &ImportPlan,
    sheet: &Sheet,
    col_usages: &ColumnUsagePlan,
) -> String {
    let col_ref = plan
        .resolve_col_ref_for_codegen(plan_col_id, sheet)
        .expect("validated plan guarantees column resolves for codegen");
    let key = col_key_literal(&col_ref);
    let is_required = col_usages.is_required(&col_ref);

    let scalar = expected_base
        .as_scalar()
        .expect("validated plan forbids reading a column as an entity");

    if scalar == ScalarType::Weekday {
        return format!("_read_weekday(row, {key})");
    }

    if is_required {
        let method = match scalar {
            ScalarType::Text => "to_text",
            ScalarType::Int => "to_int",
            ScalarType::Float => "to_float",
            ScalarType::Bool => "to_bool",
            ScalarType::Date => "to_date",
            ScalarType::Time => "to_time",
            ScalarType::Duration => "to_duration",
            ScalarType::Weekday => unreachable!(),
        };
        format!("row[{key}].{method}()")
    } else {
        let helper = match scalar {
            ScalarType::Text => "_read_text",
            ScalarType::Int => "_read_int",
            ScalarType::Float => "_read_float",
            ScalarType::Bool => "_read_bool",
            ScalarType::Date => "_read_date",
            ScalarType::Time => "_read_time",
            ScalarType::Duration => "_read_duration",
            ScalarType::Weekday => unreachable!(),
        };
        format!("{helper}(row, {key})")
    }
}

// ============================================================================
// Script sections: header, imports, constants, helpers, main
// ============================================================================

fn emit_header_and_imports(out: &mut String, tx_label: &str, features: &UsedFeatures) {
    out.push_str("#!/usr/bin/env python3\n");
    let display_name = sanitize_comment(tx_label);
    let display_name = display_name.trim();
    if !display_name.is_empty() {
        let _ = writeln!(out, "# name: {display_name}");
    }
    let _ = writeln!(
        out,
        "\"\"\"Script d'importation Collomatique — {}.\"\"\"",
        sanitize_docstring_title(tx_label)
    );
    out.push('\n');
    out.push_str("import argparse\n");
    if features.datetime {
        out.push_str("import datetime\n");
    }
    if features.itertools {
        out.push_str("import itertools\n");
    }
    out.push_str("from pathlib import Path\n");
    if features.unicodedata {
        out.push_str("import unicodedata\n");
    }
    out.push('\n');
    out.push_str("import collomatique as clm\n");
    out.push('\n');
}

fn emit_constants(out: &mut String, tx_label: &str, read_params: &SheetReadParams) {
    match &read_params.source {
        SheetSourceParams::Csv {
            encoding,
            delimiter,
        } => {
            let _ = writeln!(out, "DEFAULT_ENCODING = {}", py_str(encoding.name()));
            let delim_str = char::from(*delimiter).to_string();
            let _ = writeln!(out, "DEFAULT_DELIMITER = {}", py_str(&delim_str));
        }
        SheetSourceParams::Calc { sheet_name } => {
            let _ = writeln!(out, "DEFAULT_SHEET = {}", py_str(sheet_name));
        }
    }

    let header_default = if read_params.first_row_is_header {
        "1"
    } else {
        "None"
    };
    let _ = writeln!(out, "DEFAULT_HEADER_ROW = {header_default}");
    let _ = writeln!(out, "TRANSACTION_LABEL = {}", py_str(tx_label));
    out.push('\n');
}

fn emit_helpers(out: &mut String, features: &UsedFeatures) {
    if features.read_text {
        out.push_str(
            r#"def _read_text(row, key):
    cell = row.get(key)
    return cell.to_text() if cell is not None else None


"#,
        );
    }

    if features.read_int {
        out.push_str(
            r#"def _read_int(row, key):
    cell = row.get(key)
    return cell.to_int() if cell is not None else None


"#,
        );
    }

    if features.read_float {
        out.push_str(
            r#"def _read_float(row, key):
    cell = row.get(key)
    return cell.to_float() if cell is not None else None


"#,
        );
    }

    if features.read_bool {
        out.push_str(
            r#"def _read_bool(row, key):
    cell = row.get(key)
    return cell.to_bool() if cell is not None else None


"#,
        );
    }

    if features.read_date {
        out.push_str(
            r#"def _read_date(row, key):
    cell = row.get(key)
    return cell.to_date() if cell is not None else None


"#,
        );
    }

    if features.read_time {
        out.push_str(
            r#"def _read_time(row, key):
    cell = row.get(key)
    return cell.to_time() if cell is not None else None


"#,
        );
    }

    if features.read_duration {
        out.push_str(
            r#"def _read_duration(row, key):
    cell = row.get(key)
    return cell.to_duration() if cell is not None else None


"#,
        );
    }

    if features.read_weekday {
        out.push_str(
            r#"_WEEKDAYS = {
    "lundi": clm.Weekday.MONDAY,
    "lun": clm.Weekday.MONDAY,
    "lun.": clm.Weekday.MONDAY,
    "monday": clm.Weekday.MONDAY,
    "mon": clm.Weekday.MONDAY,
    "mon.": clm.Weekday.MONDAY,
    "mardi": clm.Weekday.TUESDAY,
    "mar": clm.Weekday.TUESDAY,
    "mar.": clm.Weekday.TUESDAY,
    "tuesday": clm.Weekday.TUESDAY,
    "tue": clm.Weekday.TUESDAY,
    "tue.": clm.Weekday.TUESDAY,
    "tues": clm.Weekday.TUESDAY,
    "mercredi": clm.Weekday.WEDNESDAY,
    "mer": clm.Weekday.WEDNESDAY,
    "mer.": clm.Weekday.WEDNESDAY,
    "wednesday": clm.Weekday.WEDNESDAY,
    "wed": clm.Weekday.WEDNESDAY,
    "wed.": clm.Weekday.WEDNESDAY,
    "jeudi": clm.Weekday.THURSDAY,
    "jeu": clm.Weekday.THURSDAY,
    "jeu.": clm.Weekday.THURSDAY,
    "thursday": clm.Weekday.THURSDAY,
    "thu": clm.Weekday.THURSDAY,
    "thu.": clm.Weekday.THURSDAY,
    "thur": clm.Weekday.THURSDAY,
    "thurs": clm.Weekday.THURSDAY,
    "vendredi": clm.Weekday.FRIDAY,
    "ven": clm.Weekday.FRIDAY,
    "ven.": clm.Weekday.FRIDAY,
    "friday": clm.Weekday.FRIDAY,
    "fri": clm.Weekday.FRIDAY,
    "fri.": clm.Weekday.FRIDAY,
    "samedi": clm.Weekday.SATURDAY,
    "sam": clm.Weekday.SATURDAY,
    "sam.": clm.Weekday.SATURDAY,
    "saturday": clm.Weekday.SATURDAY,
    "sat": clm.Weekday.SATURDAY,
    "sat.": clm.Weekday.SATURDAY,
    "dimanche": clm.Weekday.SUNDAY,
    "dim": clm.Weekday.SUNDAY,
    "dim.": clm.Weekday.SUNDAY,
    "sunday": clm.Weekday.SUNDAY,
    "sun": clm.Weekday.SUNDAY,
    "sun.": clm.Weekday.SUNDAY,
}


def _read_weekday(row, key):
    cell = row.get(key)
    if cell is None:
        return None
    text = cell.to_text()
    if text is None:
        return None
    normalized = "".join(
        c
        for c in unicodedata.normalize("NFKD", text.strip().casefold())
        if not unicodedata.combining(c)
    )
    if normalized in _WEEKDAYS:
        return _WEEKDAYS[normalized]
    raise ValueError(f"Jour de la semaine invalide : {text!r}")


"#,
        );
    }

    if features.duration_to_minutes {
        out.push_str(
            r#"def _duration_to_minutes(duration):
    if duration.microseconds != 0:
        raise ValueError(
            f"La durée doit être un nombre entier positif de minutes, reçu : {duration!r}"
        )
    total_seconds = duration.days * 86400 + duration.seconds
    if total_seconds <= 0 or total_seconds % 60 != 0:
        raise ValueError(
            f"La durée doit être un nombre entier positif de minutes, reçu : {duration!r}"
        )
    return total_seconds // 60


"#,
        );
    }

    if features.split_full_name {
        out.push_str(
            r#"def _split_full_name(text, part, mode, separator=","):
    if text is None:
        return None
    text = text.strip()
    if not text:
        return None
    if mode == "uppercase_prefix":
        tokens = text.split()
        i = 0
        while i < len(tokens) and tokens[i].isupper():
            i += 1
        surname = " ".join(tokens[:i])
        firstname = " ".join(tokens[i:])
    elif mode == "uppercase_suffix":
        tokens = text.split()
        i = len(tokens)
        while i > 0 and tokens[i - 1].isupper():
            i -= 1
        firstname = " ".join(tokens[:i])
        surname = " ".join(tokens[i:])
    elif mode == "separator_surname_first":
        if separator not in text:
            return None
        left, right = text.split(separator, 1)
        surname = left.strip()
        firstname = right.strip()
    elif mode == "separator_firstname_first":
        if separator not in text:
            return None
        left, right = text.split(separator, 1)
        firstname = left.strip()
        surname = right.strip()
    else:
        raise ValueError(f"Mode de découpage nom/prénom inconnu : {mode!r}")
    result = surname if part == "surname" else firstname
    return result or None


"#,
        );
    }

    if features.split_text {
        out.push_str(
            r#"def _split_text(text, separator, trim):
    if text is None:
        return []
    parts = text.split(separator)
    if trim:
        return [p.strip() for p in parts if p.strip()]
    return [p for p in parts if p]


"#,
        );
    }

    if features.lookup_student {
        out.push_str(
            r#"def _lookup_student(doc, firstname, surname, case_sensitive=False, line=None):
    if case_sensitive:
        matches = [
            s
            for s in doc.students
            if s.firstname == firstname and s.surname == surname
        ]
    else:
        fn = firstname.casefold()
        sn = surname.casefold()
        matches = [
            s
            for s in doc.students
            if s.firstname.casefold() == fn and s.surname.casefold() == sn
        ]
    if len(matches) == 1:
        return matches[0]
    if len(matches) > 1:
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : plusieurs élèves correspondent à "
            f"« {firstname} {surname} » ({len(matches)} trouvés) ; ignoré."
        )
    return None


"#,
        );
    }

    if features.create_student {
        out.push_str(
            r#"def _create_student(doc, firstname, surname, line=None):
    if any(
        s.firstname == firstname and s.surname == surname
        for s in doc.students
    ):
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : l'élève « {firstname} {surname} » existe déjà ; "
            f"création ignorée."
        )
        return None
    return doc.students.add(clm.StudentData(firstname, surname)).created


"#,
        );
    }

    if features.lookup_subject {
        out.push_str(
            r#"def _lookup_subject(doc, name, case_sensitive=False, line=None):
    if case_sensitive:
        matches = [s for s in doc.subjects if s.name == name]
    else:
        key = name.casefold()
        matches = [s for s in doc.subjects if s.name.casefold() == key]
    if len(matches) == 1:
        return matches[0]
    if len(matches) > 1:
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : plusieurs matières correspondent à "
            f"« {name} » ({len(matches)} trouvées) ; ignoré."
        )
    return None


"#,
        );
    }

    if features.create_subject {
        out.push_str(
            r#"def _create_subject(doc, name, with_interrogation=True, line=None):
    if any(s.name == name for s in doc.subjects):
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : la matière « {name} » existe déjà ; "
            f"création ignorée."
        )
        return None
    data = (
        clm.SubjectData(name)
        if with_interrogation
        else clm.SubjectData(name, interrogation=None)
    )
    return doc.subjects.add(data).created


"#,
        );
    }

    if features.lookup_teacher {
        out.push_str(
            r#"def _lookup_teacher(doc, firstname, surname, case_sensitive=False, line=None):
    if case_sensitive:
        matches = [
            t
            for t in doc.teachers
            if t.firstname == firstname and t.surname == surname
        ]
    else:
        fn = firstname.casefold()
        sn = surname.casefold()
        matches = [
            t
            for t in doc.teachers
            if t.firstname.casefold() == fn and t.surname.casefold() == sn
        ]
    if len(matches) == 1:
        return matches[0]
    if len(matches) > 1:
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : plusieurs colleurs correspondent à "
            f"« {firstname} {surname} » ({len(matches)} trouvés) ; ignoré."
        )
    return None


"#,
        );
    }

    if features.create_teacher {
        out.push_str(
            r#"def _create_teacher(doc, firstname, surname, line=None):
    if any(
        t.firstname == firstname and t.surname == surname
        for t in doc.teachers
    ):
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : le colleur « {firstname} {surname} » existe déjà ; "
            f"création ignorée."
        )
        return None
    return doc.teachers.add(clm.TeacherData(firstname, surname)).created


"#,
        );
    }

    if features.lookup_incompat {
        out.push_str(
            r#"def _lookup_incompat(doc, name, subject, case_sensitive=False, line=None):
    if case_sensitive:
        matches = [
            inc
            for inc in doc.incompats
            if inc.name == name and inc.subject.id == subject.id
        ]
    else:
        key = name.casefold()
        matches = [
            inc
            for inc in doc.incompats
            if inc.name.casefold() == key and inc.subject.id == subject.id
        ]
    if len(matches) == 1:
        return matches[0]
    if len(matches) > 1:
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : plusieurs incompatibilités correspondent à "
            f"« {name} » ({len(matches)} trouvées) ; ignoré."
        )
    return None


"#,
        );
    }

    if features.create_incompat {
        out.push_str(
            r#"def _create_incompat(doc, name, subject, minimum_free_slots=1, line=None):
    if any(
        inc.name == name and inc.subject.id == subject.id
        for inc in doc.incompats
    ):
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : l'incompatibilité « {name} » existe déjà pour cette matière ; "
            f"création ignorée."
        )
        return None
    return doc.incompats.add(
        clm.IncompatData(name, subject, minimum_free_slots=minimum_free_slots)
    ).created


"#,
        );
    }

    if features.lookup_group_list {
        out.push_str(
            r#"def _lookup_group_list(doc, name, case_sensitive=False, line=None):
    if case_sensitive:
        matches = [g for g in doc.group_lists if g.name == name]
    else:
        key = name.casefold()
        matches = [g for g in doc.group_lists if g.name.casefold() == key]
    if len(matches) == 1:
        return matches[0]
    if len(matches) > 1:
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : plusieurs listes de groupes correspondent à "
            f"« {name} » ({len(matches)} trouvées) ; ignoré."
        )
    return None


"#,
        );
    }

    if features.create_group_list {
        out.push_str(
            r#"def _create_group_list(
    doc, name, students_per_group, group_count, line=None
):
    if any(g.name == name for g in doc.group_lists):
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : la liste de groupes « {name} » existe déjà ; "
            f"création ignorée."
        )
        return None
    group_names = [None] * group_count
    return doc.group_lists.add(
        clm.GroupListData(
            name,
            students_per_group=students_per_group,
            group_names=group_names,
        )
    ).created


"#,
        );
    }

    if features.lookup_week_pattern {
        out.push_str(
            r#"def _lookup_week_pattern(doc, name, case_sensitive=False, line=None):
    if case_sensitive:
        matches = [wp for wp in doc.week_patterns if wp.name == name]
    else:
        key = name.casefold()
        matches = [wp for wp in doc.week_patterns if wp.name.casefold() == key]
    if len(matches) == 1:
        return matches[0]
    if len(matches) > 1:
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : plusieurs motifs de semaines correspondent à "
            f"« {name} » ({len(matches)} trouvés) ; ignoré."
        )
    return None


"#,
        );
    }

    if features.create_week_pattern {
        out.push_str(
            r#"def _create_week_pattern(doc, name, line=None):
    if any(wp.name == name for wp in doc.week_patterns):
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : le motif de semaines « {name} » existe déjà ; "
            f"création ignorée."
        )
        return None
    return doc.week_patterns.add(clm.WeekPatternData(name)).created


"#,
        );
    }

    if features.lookup_period {
        out.push_str(
            r#"def _lookup_period(doc, rank):
    periods = list(doc.periods)
    if 1 <= rank <= len(periods):
        return periods[rank - 1]
    return None


"#,
        );
    }

    if features.add_student_to_group {
        out.push_str(
            r#"def _add_student_to_group(doc, group_list, group_name, student):
    data = group_list.to_data()
    existing = doc.colloscope.group_list(group_list)
    placements = dict(existing) if existing is not None else {}
    placements.pop(student, None)
    occupied = set(placements.values())
    target_idx = None
    for idx, name in enumerate(data.group_names):
        if name == group_name:
            target_idx = idx
            break
    names_changed = False
    if target_idx is None:
        for idx, name in enumerate(data.group_names):
            if name is None and idx not in occupied:
                data.group_names[idx] = group_name
                target_idx = idx
                names_changed = True
                break
    if target_idx is None:
        data.group_names.append(group_name)
        target_idx = len(data.group_names) - 1
        names_changed = True
    if names_changed:
        doc.group_lists.update(group_list, data)
    placements[student] = target_idx
    doc.colloscope.set_group_list(group_list, placements)


"#,
        );
    }
}

fn emit_column_checks(out: &mut String, col_usages: &ColumnUsagePlan) {
    let required: Vec<&ColumnUsage> = col_usages.required_columns().collect();
    if !required.is_empty() {
        out.push('\n');
        write_indented(out, 1, "# Colonnes obligatoires");
        for usage in required {
            let req_list = usage.required_by.join(", ");
            write_indented(out, 1, &format!("# Exigée par : {req_list}"));
            match &usage.col_ref {
                ColumnRef::ByHeader(header) => {
                    let key = py_str(header);
                    write_indented(out, 1, &format!("if {key} not in sheet.headers:"));
                    let missing_msg =
                        format!("Colonne obligatoire introuvable dans le fichier : « {header} ».");
                    write_indented(
                        out,
                        2,
                        &format!("raise ValueError({})", py_str(&missing_msg)),
                    );
                    write_indented(out, 1, &format!("elif sheet.headers.count({key}) > 1:"));
                    let ambig_msg = format!(
                        "En-tête de colonne « {header} » ambigu : plusieurs colonnes portent ce nom."
                    );
                    write_indented(out, 2, &format!("raise ValueError({})", py_str(&ambig_msg)));
                }
                ColumnRef::ByIndex(pos) => {
                    write_indented(out, 1, &format!("if sheet.column_count <= {pos}:"));
                    let msg = format!(
                        "Colonne obligatoire introuvable dans le fichier : colonne n° {}.",
                        pos + 1
                    );
                    write_indented(out, 2, &format!("raise ValueError({})", py_str(&msg)));
                }
            }
        }
    }

    let optional: Vec<&ColumnUsage> = col_usages.optional_only_columns().collect();
    if !optional.is_empty() {
        out.push('\n');
        write_indented(out, 1, "# Colonnes facultatives");
        for usage in optional {
            match &usage.col_ref {
                ColumnRef::ByHeader(header) => {
                    let key = py_str(header);
                    write_indented(out, 1, &format!("if sheet.headers.count({key}) > 1:"));
                    let ambig_msg = format!(
                        "En-tête de colonne « {header} » ambigu : plusieurs colonnes portent ce nom."
                    );
                    write_indented(out, 2, &format!("raise ValueError({})", py_str(&ambig_msg)));
                    write_indented(out, 1, &format!("elif {key} not in sheet.headers:"));
                    let missing_msg = format!(
                        "Avertissement : colonne absente dans le fichier (ignorée) : « {header} »."
                    );
                    write_indented(out, 2, &format!("print({})", py_str(&missing_msg)));
                }
                ColumnRef::ByIndex(pos) => {
                    write_indented(out, 1, &format!("if sheet.column_count <= {pos}:"));
                    let msg = format!(
                        "Avertissement : colonne absente dans le fichier (ignorée) : colonne n° {}.",
                        pos + 1
                    );
                    write_indented(out, 2, &format!("print({})", py_str(&msg)));
                }
            }
        }
    }
}

fn emit_main(
    out: &mut String,
    plan: &ImportPlan,
    sheet: &Sheet,
    read_params: &SheetReadParams,
    var_types: &BTreeMap<VarId, ValueType>,
    scope: &IdentifierScope,
    col_usages: &ColumnUsagePlan,
) {
    out.push_str(
        r#"def main():
    parser = argparse.ArgumentParser(
        description="Importe des données tabulaires dans un document Collomatique."
    )
    parser.add_argument(
        "fichier",
        help="Chemin du fichier tabulaire (CSV, ODS, XLSX, XLS) à importer.",
    )
    parser.add_argument(
        "--encoding",
        default=None,
        help="Encodage du fichier CSV (ex. UTF-8, windows-1252).",
    )
    parser.add_argument(
        "--delimiter",
        default=None,
        help="Séparateur de colonnes CSV (un caractère ASCII, ex. ';').",
    )
    parser.add_argument(
        "--sheet",
        default=None,
        help="Nom de la feuille à lire (classeur ODS/XLSX/XLS).",
    )
    header_group = parser.add_mutually_exclusive_group()
    header_group.add_argument(
        "--header-row",
        type=int,
        default=None,
        help="Numéro de la ligne d'en-tête (à partir de 1).",
    )
    header_group.add_argument(
        "--no-header",
        action="store_true",
        help="Indique que le fichier ne contient pas de ligne d'en-tête.",
    )
    parser.add_argument(
        "--rows",
        default=None,
        help="Sélection de lignes à importer (ex. '2-10, 15').",
    )
    parser.add_argument(
        "--doc",
        default=None,
        help="Chemin du document Collomatique (si exécuté hors de l'application).",
    )
    parser.add_argument(
        "-v",
        "--verbose",
        action="store_true",
        help="Affiche la progression de l'importation.",
    )
    args = parser.parse_args()

    is_calc = Path(args.fichier).suffix.lower() in {".ods", ".xlsx", ".xls"}
"#,
    );

    match &read_params.source {
        SheetSourceParams::Csv { .. } => {
            out.push_str(
                r#"    encoding = (
        args.encoding
        if args.encoding is not None
        else (None if is_calc else DEFAULT_ENCODING)
    )
    delimiter = (
        args.delimiter
        if args.delimiter is not None
        else (None if is_calc else DEFAULT_DELIMITER)
    )
    sheet_name = args.sheet
"#,
            );
        }
        SheetSourceParams::Calc { .. } => {
            out.push_str(
                r#"    encoding = args.encoding
    delimiter = args.delimiter
    sheet_name = (
        args.sheet
        if args.sheet is not None
        else (DEFAULT_SHEET if is_calc else None)
    )
"#,
            );
        }
    }

    out.push_str(
        r#"    if args.no_header:
        header_row = None
    elif args.header_row is not None:
        header_row = args.header_row
    else:
        header_row = DEFAULT_HEADER_ROW

    sheet = clm.open_sheet(
        args.fichier,
        encoding=encoding,
        delimiter=delimiter,
        sheet=sheet_name,
        header_row=header_row,
        rows=args.rows,
    )
    if args.verbose:
        print(f"Fichier ouvert : {len(sheet)} ligne(s) à traiter.")
"#,
    );

    emit_column_checks(out, col_usages);

    out.push_str(
        r#"
    doc = clm.default_document(args.doc)

    with doc.transaction(TRANSACTION_LABEL):
"#,
    );

    let ctx = EmitContext {
        plan,
        sheet,
        var_types,
        scope,
        col_usages,
    };

    if plan.before_loop.is_empty() && plan.per_row.is_empty() {
        write_indented(out, 2, "pass");
    } else {
        for (idx, step) in plan.before_loop.iter().enumerate() {
            if idx > 0 {
                out.push('\n');
            }
            ctx.emit_step(out, Section::BeforeLoop, step, 2);
        }

        if !plan.per_row.is_empty() {
            if !plan.before_loop.is_empty() {
                out.push('\n');
            }
            write_indented(out, 2, "for row in sheet:");
            write_indented(out, 3, "if args.verbose:");
            write_indented(
                out,
                4,
                "print(f\"Traitement de la ligne {row.line_number}...\")",
            );
            for step in &plan.per_row {
                out.push('\n');
                ctx.emit_step(out, Section::PerRow, step, 3);
            }
        }
    }

    out.push_str(
        r#"
    doc.save()
    if args.verbose:
        print("Importation terminée.")


if __name__ == "__main__":
    main()
"#,
    );
}

// ============================================================================
// Step, function, and action emission
// ============================================================================

struct EmitContext<'a> {
    plan: &'a ImportPlan,
    sheet: &'a Sheet,
    var_types: &'a BTreeMap<VarId, ValueType>,
    scope: &'a IdentifierScope,
    col_usages: &'a ColumnUsagePlan,
}

enum InputSource {
    /// Guaranteed non-`None` expression (constant or Cartesian loop item).
    NonNull(String),
    /// Existing Python variable in scope that may hold `None`.
    NullableVar(String),
    /// Sheet cell read expression that may return `None` and must be evaluated
    /// at most once.
    NullableExpr(String),
}

impl<'a> EmitContext<'a> {
    fn resolve_input(
        &self,
        input: &ValueInput,
        expected_base: BaseType,
        domain_set: &BTreeSet<VarId>,
    ) -> InputSource {
        match input {
            ValueInput::Constant(c) => InputSource::NonNull(py_constant(c)),
            ValueInput::Variable(vid) => {
                if domain_set.contains(vid) {
                    InputSource::NonNull(self.scope.loop_item_name(*vid))
                } else {
                    InputSource::NullableVar(self.scope.py_name(*vid).to_owned())
                }
            }
            ValueInput::Column {
                id: plan_col_id, ..
            } => InputSource::NullableExpr(col_read_expr(
                *plan_col_id,
                expected_base,
                self.plan,
                self.sheet,
                self.col_usages,
            )),
            ValueInput::Unset => unreachable!("validated plan cannot contain Unset inputs"),
        }
    }

    fn emit_step(&self, out: &mut String, section: Section, step: &Step, indent: usize) {
        let summary = sanitize_comment(&catalog::summarize_step(step, self.plan, self.sheet));
        write_indented(out, indent, &format!("# {summary}"));

        match step {
            Step::Variable(var) => self.emit_variable_step(out, section, step, var, indent),
            Step::Action(act) => self.emit_action_step(out, step, &act.action, indent),
            Step::Macro(_) => unreachable!("macros must be expanded before code generation"),
        }
    }

    fn emit_domain_loop_header(&self, out: &mut String, domain: &[VarId], indent: usize) {
        debug_assert!(!domain.is_empty());
        if domain.len() == 1 {
            let vid = domain[0];
            write_indented(
                out,
                indent,
                &format!(
                    "for {} in {}:",
                    self.scope.loop_item_name(vid),
                    self.scope.py_name(vid),
                ),
            );
        } else {
            let item_vars: Vec<String> = domain
                .iter()
                .map(|vid| self.scope.loop_item_name(*vid))
                .collect();
            let list_vars: Vec<&str> = domain.iter().map(|vid| self.scope.py_name(*vid)).collect();
            write_indented(
                out,
                indent,
                &format!(
                    "for {} in itertools.product({}):",
                    item_vars.join(", "),
                    list_vars.join(", "),
                ),
            );
        }
    }

    fn emit_variable_step(
        &self,
        out: &mut String,
        section: Section,
        step: &Step,
        var: &VariableStep,
        indent: usize,
    ) {
        let target = var.name.as_ref().map(|_| self.scope.py_name(var.id));
        let domain = step.list_domain(self.var_types);
        let domain_set: BTreeSet<VarId> = domain.iter().copied().collect();
        let any_list_producer = var.fallbacks.iter().any(|f| f.is_list_producer());
        let is_list = any_list_producer || !domain.is_empty();

        if !is_list {
            // Option<T>: evaluate fallback chain directly into `target` (or disposable `_tmp`).
            let (dest, init_first_none) = match target {
                Some(name) => (name, true),
                None => ("_tmp", var.fallbacks.len() > 1),
            };
            self.emit_scalar_fallback_chain(
                out,
                section,
                dest,
                &var.fallbacks,
                &domain_set,
                indent,
                init_first_none,
            );
            return;
        }

        // List<T>
        if domain.is_empty() {
            if let Some(target) = target {
                // Fast paths for single list-producing fallback with no Cartesian loop.
                if var.fallbacks.len() == 1 {
                    match &var.fallbacks[0] {
                        FunctionCall::AllEntities { entity_type } => {
                            write_indented(
                                out,
                                indent,
                                &format!(
                                    "{target} = list(doc.{})",
                                    entity_collection_attr(*entity_type)
                                ),
                            );
                            return;
                        }
                        FunctionCall::SplitText {
                            input,
                            separator,
                            trim,
                        } => {
                            let expr = self.single_input_expr_allow_none(
                                input,
                                BaseType::Scalar(ScalarType::Text),
                                &domain_set,
                            );
                            write_indented(
                                out,
                                indent,
                                &format!(
                                    "{target} = _split_text({expr}, {}, {})",
                                    py_str(separator),
                                    py_bool(*trim),
                                ),
                            );
                            return;
                        }
                        FunctionCall::CombineToList { base_type, items } => {
                            write_indented(out, indent, &format!("{target} = []"));
                            self.emit_combine_to_list(out, target, *base_type, items, indent);
                            return;
                        }
                        _ => {}
                    }
                }

                // Multiple fallbacks with at least one list producer, no Cartesian domain.
                write_indented(out, indent, &format!("{target} = []"));
                self.emit_list_fallback_chain(
                    out,
                    section,
                    target,
                    &var.fallbacks,
                    &domain_set,
                    indent,
                );
            } else {
                // Anonymous list fallback chain (e.g. AllEntities |> Create*):
                // use disposable `_tmp` so fallback short-circuiting works identically.
                write_indented(out, indent, "_tmp = []");
                self.emit_list_fallback_chain(
                    out,
                    section,
                    "_tmp",
                    &var.fallbacks,
                    &domain_set,
                    indent,
                );
            }
        } else if !any_list_producer {
            // Non-empty Cartesian domain, every fallback produces `Option<T>`.
            if let Some(target) = target {
                write_indented(out, indent, &format!("{target} = []"));
                self.emit_domain_loop_header(out, &domain, indent);
                self.emit_scalar_fallback_chain(
                    out,
                    section,
                    "_val",
                    &var.fallbacks,
                    &domain_set,
                    indent + 1,
                    true,
                );
                write_indented(out, indent + 1, "if _val is not None:");
                write_indented(out, indent + 2, &format!("{target}.append(_val)"));
            } else {
                // Anonymous Cartesian step: execute side-effect chain per item without
                // building a discarded output list.
                self.emit_domain_loop_header(out, &domain, indent);
                self.emit_scalar_fallback_chain(
                    out,
                    section,
                    "_val",
                    &var.fallbacks,
                    &domain_set,
                    indent + 1,
                    var.fallbacks.len() > 1,
                );
            }
        } else {
            // Non-empty Cartesian domain AND at least one fallback produces `List<T>`.
            if let Some(target) = target {
                write_indented(out, indent, &format!("{target} = []"));
                self.emit_domain_loop_header(out, &domain, indent);
                if var.fallbacks.len() == 1 {
                    self.emit_list_producer_into(
                        out,
                        target,
                        &var.fallbacks[0],
                        &domain_set,
                        indent + 1,
                    );
                } else {
                    write_indented(out, indent + 1, "_items = []");
                    self.emit_list_fallback_chain(
                        out,
                        section,
                        "_items",
                        &var.fallbacks,
                        &domain_set,
                        indent + 1,
                    );
                    write_indented(out, indent + 1, &format!("{target}.extend(_items)"));
                }
            } else {
                self.emit_domain_loop_header(out, &domain, indent);
                write_indented(out, indent + 1, "_items = []");
                self.emit_list_fallback_chain(
                    out,
                    section,
                    "_items",
                    &var.fallbacks,
                    &domain_set,
                    indent + 1,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_scalar_fallback_chain(
        &self,
        out: &mut String,
        section: Section,
        target: &str,
        fallbacks: &[FunctionCall],
        domain_set: &BTreeSet<VarId>,
        indent: usize,
        initialize_first_none: bool,
    ) {
        for (idx, func) in fallbacks.iter().enumerate() {
            if idx == 0 {
                self.emit_scalar_function_assignment(
                    out,
                    section,
                    target,
                    func,
                    domain_set,
                    indent,
                    initialize_first_none,
                );
            } else {
                self.emit_guarded_scalar_fallback(out, section, target, func, domain_set, indent);
            }
        }
    }

    fn emit_list_fallback_chain(
        &self,
        out: &mut String,
        section: Section,
        target_list: &str,
        fallbacks: &[FunctionCall],
        domain_set: &BTreeSet<VarId>,
        indent: usize,
    ) {
        for (idx, func) in fallbacks.iter().enumerate() {
            let body_indent = if idx == 0 {
                indent
            } else {
                write_indented(out, indent, &format!("if not {target_list}:"));
                indent + 1
            };

            if func.is_list_producer() {
                self.emit_list_producer_into(out, target_list, func, domain_set, body_indent);
            } else {
                self.emit_scalar_function_assignment(
                    out,
                    section,
                    "_val",
                    func,
                    domain_set,
                    body_indent,
                    true,
                );
                write_indented(out, body_indent, "if _val is not None:");
                write_indented(out, body_indent + 1, &format!("{target_list}.append(_val)"));
            }
        }
    }

    fn emit_list_producer_into(
        &self,
        out: &mut String,
        target_list: &str,
        func: &FunctionCall,
        domain_set: &BTreeSet<VarId>,
        indent: usize,
    ) {
        match func {
            FunctionCall::AllEntities { entity_type } => {
                write_indented(
                    out,
                    indent,
                    &format!(
                        "{target_list}.extend(doc.{})",
                        entity_collection_attr(*entity_type)
                    ),
                );
            }
            FunctionCall::SplitText {
                input,
                separator,
                trim,
            } => {
                let expr = self.single_input_expr_allow_none(
                    input,
                    BaseType::Scalar(ScalarType::Text),
                    domain_set,
                );
                write_indented(
                    out,
                    indent,
                    &format!(
                        "{target_list}.extend(_split_text({expr}, {}, {}))",
                        py_str(separator),
                        py_bool(*trim),
                    ),
                );
            }
            FunctionCall::CombineToList { base_type, items } => {
                self.emit_combine_to_list(out, target_list, *base_type, items, indent);
            }
            _ => unreachable!("emit_list_producer_into called on non-list-producing function"),
        }
    }

    fn emit_combine_to_list(
        &self,
        out: &mut String,
        target_list: &str,
        base_type: BaseType,
        items: &[ValueInput],
        indent: usize,
    ) {
        let has_list_var = items.iter().any(|item| {
            matches!(
                item,
                ValueInput::Variable(vid) if matches!(self.var_types.get(vid), Some(ValueType::List(_)))
            )
        });

        // Clean tuple loop when every item is a scalar/option/column (e.g. Pronote options).
        if !has_list_var && items.len() > 1 {
            write_indented(out, indent, "for _val in (");
            for item in items {
                let expr = match item {
                    ValueInput::Column {
                        id: plan_col_id, ..
                    } => col_read_expr(
                        *plan_col_id,
                        base_type,
                        self.plan,
                        self.sheet,
                        self.col_usages,
                    ),
                    ValueInput::Variable(vid) => self.scope.py_name(*vid).to_owned(),
                    ValueInput::Constant(c) => py_constant(c),
                    ValueInput::Unset => unreachable!("validated plan has no Unset inputs"),
                };
                write_indented(out, indent + 1, &format!("{expr},"));
            }
            write_indented(out, indent, "):");
            write_indented(out, indent + 1, "if _val is not None:");
            write_indented(out, indent + 2, &format!("{target_list}.append(_val)"));
            return;
        }

        for item in items {
            match item {
                ValueInput::Variable(vid) => {
                    let name = self.scope.py_name(*vid);
                    match self.var_types.get(vid) {
                        Some(ValueType::List(_)) => {
                            write_indented(out, indent, &format!("{target_list}.extend({name})"));
                        }
                        _ => {
                            write_indented(out, indent, &format!("if {name} is not None:"));
                            write_indented(
                                out,
                                indent + 1,
                                &format!("{target_list}.append({name})"),
                            );
                        }
                    }
                }
                ValueInput::Column {
                    id: plan_col_id, ..
                } => {
                    let expr = col_read_expr(
                        *plan_col_id,
                        base_type,
                        self.plan,
                        self.sheet,
                        self.col_usages,
                    );
                    write_indented(out, indent, &format!("_val = {expr}"));
                    write_indented(out, indent, "if _val is not None:");
                    write_indented(out, indent + 1, &format!("{target_list}.append(_val)"));
                }
                ValueInput::Constant(c) => {
                    write_indented(
                        out,
                        indent,
                        &format!("{target_list}.append({})", py_constant(c)),
                    );
                }
                ValueInput::Unset => unreachable!("validated plan has no Unset inputs"),
            }
        }
    }

    fn single_input_expr_allow_none(
        &self,
        input: &ValueInput,
        expected_base: BaseType,
        domain_set: &BTreeSet<VarId>,
    ) -> String {
        match self.resolve_input(input, expected_base, domain_set) {
            InputSource::NonNull(e)
            | InputSource::NullableVar(e)
            | InputSource::NullableExpr(e) => e,
        }
    }

    /// Emits a fallback `idx > 0` guarded by `target is None`, collapsing
    /// `if target is None:` with pure variable null-checks when possible.
    fn emit_guarded_scalar_fallback(
        &self,
        out: &mut String,
        section: Section,
        target: &str,
        func: &FunctionCall,
        domain_set: &BTreeSet<VarId>,
        indent: usize,
    ) {
        if matches!(
            func,
            FunctionCall::Value { .. } | FunctionCall::SplitFullName { .. }
        ) {
            write_indented(out, indent, &format!("if {target} is None:"));
            self.emit_scalar_function_assignment(
                out,
                section,
                target,
                func,
                domain_set,
                indent + 1,
                false,
            );
            return;
        }

        let resolved: Vec<InputSource> = func
            .inputs()
            .into_iter()
            .map(|(inp, exp)| self.resolve_input(inp, exp.base_type, domain_set))
            .collect();

        let has_nullable_expr = resolved
            .iter()
            .any(|src| matches!(src, InputSource::NullableExpr(_)));

        if !has_nullable_expr {
            let mut conditions = vec![format!("{target} is None")];
            let mut arg_exprs = Vec::with_capacity(resolved.len());
            for src in resolved {
                match src {
                    InputSource::NonNull(expr) => arg_exprs.push(expr),
                    InputSource::NullableVar(var_name) => {
                        let cond = format!("{var_name} is not None");
                        if !conditions.contains(&cond) {
                            conditions.push(cond);
                        }
                        arg_exprs.push(var_name);
                    }
                    InputSource::NullableExpr(_) => unreachable!(),
                }
            }
            write_indented(out, indent, &format!("if {}:", conditions.join(" and ")));
            let call_expr = self.format_scalar_function_call(section, func, &arg_exprs);
            write_indented(out, indent + 1, &format!("{target} = {call_expr}"));
        } else {
            write_indented(out, indent, &format!("if {target} is None:"));
            self.emit_scalar_function_assignment(
                out,
                section,
                target,
                func,
                domain_set,
                indent + 1,
                false,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_scalar_function_assignment(
        &self,
        out: &mut String,
        section: Section,
        target: &str,
        func: &FunctionCall,
        domain_set: &BTreeSet<VarId>,
        indent: usize,
        initialize_none: bool,
    ) {
        // Fast paths that accept `None` directly and always assign `target`.
        match func {
            FunctionCall::Value { base_type, input } => {
                let expr = self.single_input_expr_allow_none(input, *base_type, domain_set);
                write_indented(out, indent, &format!("{target} = {expr}"));
                return;
            }
            FunctionCall::SplitFullName {
                input,
                part,
                mode,
                separator,
            } => {
                let expr = self.single_input_expr_allow_none(
                    input,
                    BaseType::Scalar(ScalarType::Text),
                    domain_set,
                );
                let part_str = match part {
                    NamePart::Surname => "surname",
                    NamePart::Firstname => "firstname",
                };
                let mode_str = match mode {
                    FullNameSplitMode::UppercasePrefixSurname => "uppercase_prefix",
                    FullNameSplitMode::UppercaseSuffixSurname => "uppercase_suffix",
                    FullNameSplitMode::SeparatorSurnameFirst => "separator_surname_first",
                    FullNameSplitMode::SeparatorFirstnameFirst => "separator_firstname_first",
                };
                if mode.uses_separator() {
                    write_indented(
                        out,
                        indent,
                        &format!(
                            "{target} = _split_full_name({expr}, {}, {}, {})",
                            py_str(part_str),
                            py_str(mode_str),
                            py_str(separator),
                        ),
                    );
                } else {
                    write_indented(
                        out,
                        indent,
                        &format!(
                            "{target} = _split_full_name({expr}, {}, {})",
                            py_str(part_str),
                            py_str(mode_str),
                        ),
                    );
                }
                return;
            }
            _ => {}
        }

        let resolved: Vec<InputSource> = func
            .inputs()
            .into_iter()
            .map(|(inp, exp)| self.resolve_input(inp, exp.base_type, domain_set))
            .collect();

        let mut arg_exprs = Vec::with_capacity(resolved.len());
        let mut null_checks = Vec::new();
        let mut temp_bindings = Vec::new();

        for (i, src) in resolved.into_iter().enumerate() {
            match src {
                InputSource::NonNull(expr) => arg_exprs.push(expr),
                InputSource::NullableVar(var_name) => {
                    let check = format!("{var_name} is not None");
                    if !null_checks.contains(&check) {
                        null_checks.push(check);
                    }
                    arg_exprs.push(var_name);
                }
                InputSource::NullableExpr(expr) => {
                    let temp = format!("_arg{i}");
                    temp_bindings.push((temp.clone(), expr));
                    null_checks.push(format!("{temp} is not None"));
                    arg_exprs.push(temp);
                }
            }
        }

        let call_expr = self.format_scalar_function_call(section, func, &arg_exprs);

        if null_checks.is_empty() {
            write_indented(out, indent, &format!("{target} = {call_expr}"));
        } else {
            if initialize_none {
                write_indented(out, indent, &format!("{target} = None"));
            }
            for (temp, expr) in temp_bindings {
                write_indented(out, indent, &format!("{temp} = {expr}"));
            }
            write_indented(out, indent, &format!("if {}:", null_checks.join(" and ")));
            write_indented(out, indent + 1, &format!("{target} = {call_expr}"));
        }
    }

    fn format_scalar_function_call(
        &self,
        section: Section,
        func: &FunctionCall,
        args: &[String],
    ) -> String {
        let line_arg = match section {
            Section::BeforeLoop => "",
            Section::PerRow => ", row.line_number",
        };

        match func {
            FunctionCall::Translate {
                entries,
                case_sensitive,
                ..
            } => {
                let mut seen = BTreeSet::new();
                let mut pairs = Vec::with_capacity(entries.len());
                for (key, value) in entries {
                    let map_key = if *case_sensitive {
                        key.clone()
                    } else {
                        key.to_lowercase()
                    };
                    if seen.insert(map_key.clone()) {
                        pairs.push(format!("{}: {}", py_str(&map_key), py_constant(value)));
                    }
                }
                let dict_lit = format!("{{{}}}", pairs.join(", "));
                let lookup_key = if *case_sensitive {
                    args[0].clone()
                } else {
                    format!("{}.lower()", args[0])
                };
                format!("{dict_lit}.get({lookup_key})")
            }

            FunctionCall::LookupStudent { case_sensitive, .. } => format!(
                "_lookup_student(doc, {}, {}, {}{line_arg})",
                args[0],
                args[1],
                py_bool(*case_sensitive),
            ),
            FunctionCall::CreateStudent { .. } => {
                format!("_create_student(doc, {}, {}{line_arg})", args[0], args[1])
            }

            FunctionCall::LookupSubject { case_sensitive, .. } => format!(
                "_lookup_subject(doc, {}, {}{line_arg})",
                args[0],
                py_bool(*case_sensitive),
            ),
            FunctionCall::CreateSubject {
                with_interrogation, ..
            } => format!(
                "_create_subject(doc, {}, {}{line_arg})",
                args[0],
                py_bool(*with_interrogation),
            ),

            FunctionCall::LookupTeacher { case_sensitive, .. } => format!(
                "_lookup_teacher(doc, {}, {}, {}{line_arg})",
                args[0],
                args[1],
                py_bool(*case_sensitive),
            ),
            FunctionCall::CreateTeacher { .. } => {
                format!("_create_teacher(doc, {}, {}{line_arg})", args[0], args[1])
            }

            FunctionCall::CreateSlot {
                default_extra_info,
                default_cost,
                ..
            } => {
                let mut slot_args = vec![
                    args[0].clone(),
                    args[1].clone(),
                    args[2].clone(),
                    args[3].clone(),
                ];
                if !default_extra_info.is_empty() {
                    slot_args.push(format!("extra_info={}", py_str(default_extra_info)));
                }
                if *default_cost != 0 {
                    slot_args.push(format!("cost={default_cost}"));
                }
                format!(
                    "doc.slots.add(clm.SlotData({})).created",
                    slot_args.join(", ")
                )
            }

            FunctionCall::LookupIncompat { case_sensitive, .. } => format!(
                "_lookup_incompat(doc, {}, {}, {}{line_arg})",
                args[0],
                args[1],
                py_bool(*case_sensitive),
            ),
            FunctionCall::CreateIncompat {
                default_minimum_free_slots,
                ..
            } => format!(
                "_create_incompat(doc, {}, {}, {default_minimum_free_slots}{line_arg})",
                args[0], args[1],
            ),

            FunctionCall::LookupGroupList { case_sensitive, .. } => format!(
                "_lookup_group_list(doc, {}, {}{line_arg})",
                args[0],
                py_bool(*case_sensitive),
            ),
            FunctionCall::CreateGroupList {
                students_per_group_min,
                students_per_group_max,
                group_count,
                ..
            } => format!(
                "_create_group_list(doc, {}, ({students_per_group_min}, {students_per_group_max}), {group_count}{line_arg})",
                args[0],
            ),

            FunctionCall::LookupWeekPattern { case_sensitive, .. } => format!(
                "_lookup_week_pattern(doc, {}, {}{line_arg})",
                args[0],
                py_bool(*case_sensitive),
            ),
            FunctionCall::CreateWeekPattern { .. } => {
                format!("_create_week_pattern(doc, {}{line_arg})", args[0])
            }

            FunctionCall::LookupPeriod { .. } => format!("_lookup_period(doc, {})", args[0]),
            FunctionCall::CreatePeriod { .. } => format!("doc.periods.add({}).created", args[0]),

            FunctionCall::Value { .. }
            | FunctionCall::SplitFullName { .. }
            | FunctionCall::SplitText { .. }
            | FunctionCall::CombineToList { .. }
            | FunctionCall::AllEntities { .. } => {
                unreachable!("handled directly before format_scalar_function_call")
            }
        }
    }

    fn emit_action_step(&self, out: &mut String, step: &Step, action: &ActionCall, indent: usize) {
        let domain = step.list_domain(self.var_types);
        let domain_set: BTreeSet<VarId> = domain.iter().copied().collect();

        let resolved: Vec<InputSource> = action
            .inputs()
            .into_iter()
            .map(|(inp, exp)| self.resolve_input(inp, exp.base_type, &domain_set))
            .collect();

        let mut arg_exprs = Vec::with_capacity(resolved.len());
        let mut var_null_checks = Vec::new();
        let mut expr_bindings = Vec::new();
        let mut expr_null_checks = Vec::new();

        for (i, src) in resolved.into_iter().enumerate() {
            match src {
                InputSource::NonNull(expr) => arg_exprs.push(expr),
                InputSource::NullableVar(var_name) => {
                    let check = format!("{var_name} is not None");
                    if !var_null_checks.contains(&check) {
                        var_null_checks.push(check);
                    }
                    arg_exprs.push(var_name);
                }
                InputSource::NullableExpr(expr) => {
                    let temp = format!("_arg{i}");
                    expr_bindings.push((temp.clone(), expr));
                    expr_null_checks.push(format!("{temp} is not None"));
                    arg_exprs.push(temp);
                }
            }
        }

        let mut cur_indent = indent;

        if !var_null_checks.is_empty() {
            write_indented(
                out,
                cur_indent,
                &format!("if {}:", var_null_checks.join(" and ")),
            );
            cur_indent += 1;
        }

        if !expr_bindings.is_empty() {
            for (temp, expr) in expr_bindings {
                write_indented(out, cur_indent, &format!("{temp} = {expr}"));
            }
            write_indented(
                out,
                cur_indent,
                &format!("if {}:", expr_null_checks.join(" and ")),
            );
            cur_indent += 1;
        }

        if !domain.is_empty() {
            self.emit_domain_loop_header(out, &domain, cur_indent);
            cur_indent += 1;
        }

        self.emit_action_body(out, action, &arg_exprs, cur_indent);
    }

    fn emit_action_body(
        &self,
        out: &mut String,
        action: &ActionCall,
        args: &[String],
        indent: usize,
    ) {
        match action {
            // Student (4)
            ActionCall::SetStudentEmail { .. } => {
                let (student, email) = (&args[0], &args[1]);
                write_indented(out, indent, &format!("_data = {student}.to_data()"));
                write_indented(out, indent, &format!("_data.email = {email}"));
                write_indented(
                    out,
                    indent,
                    &format!("doc.students.update({student}, _data)"),
                );
            }
            ActionCall::SetStudentTel { .. } => {
                let (student, tel) = (&args[0], &args[1]);
                write_indented(out, indent, &format!("_data = {student}.to_data()"));
                write_indented(out, indent, &format!("_data.tel = {tel}"));
                write_indented(
                    out,
                    indent,
                    &format!("doc.students.update({student}, _data)"),
                );
            }
            ActionCall::SetStudentExcludedPeriod { .. } => {
                let (student, period, excluded) = (&args[0], &args[1], &args[2]);
                write_indented(out, indent, &format!("_data = {student}.to_data()"));
                write_indented(out, indent, &format!("if {excluded}:"));
                write_indented(
                    out,
                    indent + 1,
                    &format!("_data.excluded_periods.add({period}.id)"),
                );
                write_indented(out, indent, "else:");
                write_indented(
                    out,
                    indent + 1,
                    &format!("_data.excluded_periods.discard({period}.id)"),
                );
                write_indented(
                    out,
                    indent,
                    &format!("doc.students.update({student}, _data)"),
                );
            }
            ActionCall::AssignStudentToSubject { .. } => {
                // Model input order: (student, subject, period, assigned)
                // Python API order:  doc.assignments.set(period, subject, student, assigned)
                let (student, subject, period, assigned) = (&args[0], &args[1], &args[2], &args[3]);
                write_indented(
                    out,
                    indent,
                    &format!("doc.assignments.set({period}, {subject}, {student}, {assigned})"),
                );
            }

            // Subject (5)
            ActionCall::AssociateSubjectGroupList { .. } => {
                // Python API order: doc.group_lists.set_association(period, subject, group_list)
                let (period, subject, group_list) = (&args[0], &args[1], &args[2]);
                write_indented(
                    out,
                    indent,
                    &format!("doc.group_lists.set_association({period}, {subject}, {group_list})"),
                );
            }
            ActionCall::SetSubjectPeriodStatus { .. } => {
                // Python API order: doc.subjects.set_period_status(subject, period, active)
                let (subject, period, active) = (&args[0], &args[1], &args[2]);
                write_indented(
                    out,
                    indent,
                    &format!("doc.subjects.set_period_status({subject}, {period}, {active})"),
                );
            }
            ActionCall::SetSubjectWeekPattern { .. } => {
                let (subject, week_pattern) = (&args[0], &args[1]);
                write_indented(out, indent, &format!("_data = {subject}.to_data()"));
                write_indented(
                    out,
                    indent,
                    &format!("_data.week_pattern = {week_pattern}.id"),
                );
                write_indented(
                    out,
                    indent,
                    &format!("doc.subjects.update({subject}, _data)"),
                );
            }
            ActionCall::SetSubjectDuration { .. } => {
                let (subject, duration) = (&args[0], &args[1]);
                write_indented(out, indent, &format!("_data = {subject}.to_data()"));
                write_indented(out, indent, "if _data.interrogation is None:");
                write_indented(
                    out,
                    indent + 1,
                    &format!(
                        "raise ValueError(f\"La matière « {{{subject}.name}} » n'a pas d'interrogations : impossible de définir la durée.\")"
                    ),
                );
                write_indented(
                    out,
                    indent,
                    &format!("_data.interrogation.duration = _duration_to_minutes({duration})"),
                );
                write_indented(
                    out,
                    indent,
                    &format!("doc.subjects.update({subject}, _data)"),
                );
            }
            ActionCall::SetSubjectPeriodicity { .. } => {
                let (subject, every_n_weeks) = (&args[0], &args[1]);
                write_indented(out, indent, &format!("_data = {subject}.to_data()"));
                write_indented(out, indent, "if _data.interrogation is None:");
                write_indented(
                    out,
                    indent + 1,
                    &format!(
                        "raise ValueError(f\"La matière « {{{subject}.name}} » n'a pas d'interrogations : impossible de définir la périodicité.\")"
                    ),
                );
                write_indented(
                    out,
                    indent,
                    &format!("_data.interrogation.periodicity = clm.EveryNWeeks({every_n_weeks})"),
                );
                write_indented(
                    out,
                    indent,
                    &format!("doc.subjects.update({subject}, _data)"),
                );
            }

            // Teacher (3)
            ActionCall::SetTeacherEmail { .. } => {
                let (teacher, email) = (&args[0], &args[1]);
                write_indented(out, indent, &format!("_data = {teacher}.to_data()"));
                write_indented(out, indent, &format!("_data.email = {email}"));
                write_indented(
                    out,
                    indent,
                    &format!("doc.teachers.update({teacher}, _data)"),
                );
            }
            ActionCall::SetTeacherTel { .. } => {
                let (teacher, tel) = (&args[0], &args[1]);
                write_indented(out, indent, &format!("_data = {teacher}.to_data()"));
                write_indented(out, indent, &format!("_data.tel = {tel}"));
                write_indented(
                    out,
                    indent,
                    &format!("doc.teachers.update({teacher}, _data)"),
                );
            }
            ActionCall::AttachTeacherToSubject { .. } => {
                let (teacher, subject) = (&args[0], &args[1]);
                write_indented(out, indent, &format!("_data = {teacher}.to_data()"));
                write_indented(out, indent, &format!("_data.subjects.add({subject}.id)"));
                write_indented(
                    out,
                    indent,
                    &format!("doc.teachers.update({teacher}, _data)"),
                );
            }

            // Slot (3)
            ActionCall::SetSlotExtraInfo { .. } => {
                let (slot, extra_info) = (&args[0], &args[1]);
                write_indented(out, indent, &format!("_data = {slot}.to_data()"));
                write_indented(out, indent, &format!("_data.extra_info = {extra_info}"));
                write_indented(out, indent, &format!("doc.slots.update({slot}, _data)"));
            }
            ActionCall::SetSlotWeekPattern { .. } => {
                let (slot, week_pattern) = (&args[0], &args[1]);
                write_indented(out, indent, &format!("_data = {slot}.to_data()"));
                write_indented(
                    out,
                    indent,
                    &format!("_data.week_pattern = {week_pattern}.id"),
                );
                write_indented(out, indent, &format!("doc.slots.update({slot}, _data)"));
            }
            ActionCall::SetSlotCost { .. } => {
                let (slot, cost) = (&args[0], &args[1]);
                write_indented(out, indent, &format!("_data = {slot}.to_data()"));
                write_indented(out, indent, &format!("_data.cost = {cost}"));
                write_indented(out, indent, &format!("doc.slots.update({slot}, _data)"));
            }

            // Incompat (3)
            ActionCall::AddIncompatTimeSlot { .. } => {
                let (incompat, weekday, start_time, duration) =
                    (&args[0], &args[1], &args[2], &args[3]);
                write_indented(out, indent, &format!("_data = {incompat}.to_data()"));
                write_indented(
                    out,
                    indent,
                    &format!(
                        "_time_slot = clm.TimeSlot({weekday}, {start_time}, _duration_to_minutes({duration}))"
                    ),
                );
                write_indented(out, indent, "if _time_slot not in _data.slots:");
                write_indented(out, indent + 1, "_data.slots.append(_time_slot)");
                write_indented(
                    out,
                    indent + 1,
                    &format!("doc.incompats.update({incompat}, _data)"),
                );
            }
            ActionCall::SetIncompatWeekPattern { .. } => {
                let (incompat, week_pattern) = (&args[0], &args[1]);
                write_indented(out, indent, &format!("_data = {incompat}.to_data()"));
                write_indented(
                    out,
                    indent,
                    &format!("_data.week_pattern = {week_pattern}.id"),
                );
                write_indented(
                    out,
                    indent,
                    &format!("doc.incompats.update({incompat}, _data)"),
                );
            }
            ActionCall::SetIncompatMinFreeSlots { .. } => {
                let (incompat, min_free_slots) = (&args[0], &args[1]);
                write_indented(out, indent, &format!("_data = {incompat}.to_data()"));
                write_indented(
                    out,
                    indent,
                    &format!("_data.minimum_free_slots = {min_free_slots}"),
                );
                write_indented(
                    out,
                    indent,
                    &format!("doc.incompats.update({incompat}, _data)"),
                );
            }

            // GroupList (1)
            ActionCall::AddStudentToGroup { .. } => {
                let (group_list, group_name, student) = (&args[0], &args[1], &args[2]);
                write_indented(
                    out,
                    indent,
                    &format!("_add_student_to_group(doc, {group_list}, {group_name}, {student})"),
                );
            }
        }
    }
}

// ============================================================================
// Unit tests & real embedded-Python end-to-end execution tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, Once};

    use chrono::NaiveTime;
    use collomatique_python_runner::{Host, SendError, TakenDocument};
    use collomatique_sheets::{Cell, ColId, RowId};
    use collomatique_state_colloscopes::{Data, SubjectPeriodicity};
    use collomatique_time::Weekday;

    use crate::editor::import_assistant::model::tests::{pronote_plan, pronote_sheet};
    use crate::editor::import_assistant::model::{ActionStep, ColumnRefMode};

    fn col(plan: &mut ImportPlan, index: u32) -> ValueInput {
        ValueInput::column(plan.ensure_sheet_col(ColId::new(index)))
    }

    // ------------------------------------------------------------------------
    // Embedded Python execution harness (FakeHost + stdout capture + RAII tmp)
    // ------------------------------------------------------------------------

    static PYTHON_INIT: Once = Once::new();
    static PYTHON_LOCK: Mutex<()> = Mutex::new(());
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "collomatique-codegen-test-{prefix}-{}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("failed to create temp test dir");
            TempDir { path }
        }

        fn write_file(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let file_path = self.path.join(name);
            std::fs::write(&file_path, bytes).expect("failed to write temp test file");
            file_path
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    struct FakeHostState {
        data: Data,
        save_count: usize,
    }

    struct FakeHost {
        state: Mutex<FakeHostState>,
    }

    impl FakeHost {
        fn new(data: Data) -> Arc<Self> {
            Arc::new(FakeHost {
                state: Mutex::new(FakeHostState {
                    data,
                    save_count: 0,
                }),
            })
        }

        fn data(&self) -> Data {
            self.state.lock().unwrap().data.clone()
        }

        fn save_count(&self) -> usize {
            self.state.lock().unwrap().save_count
        }
    }

    impl Host for FakeHost {
        fn live(&self) -> bool {
            false
        }

        fn data(&self) -> Result<TakenDocument, String> {
            Ok(TakenDocument {
                data: self.state.lock().unwrap().data.clone(),
                token: None,
            })
        }

        fn send(&self, data: &Data, _token: Option<u64>) -> Result<Option<u64>, SendError> {
            let mut state = self.state.lock().unwrap();
            state.data = data.clone();
            state.save_count += 1;
            Ok(None)
        }
    }

    struct RunOutcome {
        result: anyhow::Result<()>,
        data: Data,
        save_count: usize,
        stdout: String,
    }

    fn run_script(script: &str, args: &[String], initial_data: Data) -> RunOutcome {
        run_script_in_dir(script, args, initial_data, None)
    }

    fn run_script_in_dir(
        script: &str,
        args: &[String],
        initial_data: Data,
        cwd: Option<&Path>,
    ) -> RunOutcome {
        let _guard = PYTHON_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        PYTHON_INIT.call_once(collomatique_python_runner::initialize);

        let tmp = TempDir::new("stdout");
        let capture_path = tmp.path().join("stdout.txt");
        let host = FakeHost::new(initial_data);

        let cwd_literal = match cwd {
            Some(dir) => py_str(&dir.to_string_lossy()),
            None => String::from("None"),
        };

        // Execute the generated script in a fresh `__main__` globals dict while
        // unconditionally capturing and restoring `sys.stdout` (and CWD if set)
        // even on `SystemExit(0)` (`--help`) or raised exceptions.
        let wrapper = format!(
            concat!(
                "import io as _io, os as _os, sys as _sys\n",
                "_orig_stdout = _sys.stdout\n",
                "_orig_cwd = _os.getcwd()\n",
                "_target_cwd = {}\n",
                "_buf = _io.StringIO()\n",
                "_sys.stdout = _buf\n",
                "try:\n",
                "    if _target_cwd is not None:\n",
                "        _os.chdir(_target_cwd)\n",
                "    _code = compile({}, \"import_test.py\", \"exec\")\n",
                "    exec(_code, {{\"__name__\": \"__main__\", \"__file__\": \"import_test.py\"}})\n",
                "finally:\n",
                "    if _target_cwd is not None:\n",
                "        _os.chdir(_orig_cwd)\n",
                "    _sys.stdout = _orig_stdout\n",
                "    with open({}, \"w\", encoding=\"utf-8\") as _f:\n",
                "        _f.write(_buf.getvalue())\n",
            ),
            cwd_literal,
            py_str(script),
            py_str(&capture_path.to_string_lossy()),
        );

        let result = collomatique_python_runner::run_python_script(
            wrapper,
            "import_test.py",
            args,
            Some(host.clone() as Arc<dyn Host>),
            None,
        );

        let stdout = std::fs::read_to_string(&capture_path).unwrap_or_default();
        RunOutcome {
            result,
            data: host.data(),
            save_count: host.save_count(),
            stdout,
        }
    }

    fn run_helper_python(snippet: &str, initial_data: Data) -> Data {
        let outcome = run_script(snippet, &[], initial_data);
        outcome
            .result
            .unwrap_or_else(|e| panic!("helper python failed: {e:?}\nstdout:\n{}", outcome.stdout));
        outcome.data
    }

    fn csv_read_params(delimiter: u8, first_row_is_header: bool) -> SheetReadParams {
        SheetReadParams {
            source: SheetSourceParams::Csv {
                encoding: encoding_rs::UTF_8,
                delimiter,
            },
            first_row_is_header,
            row_selection: None,
        }
    }

    fn calc_read_params(sheet_name: &str, first_row_is_header: bool) -> SheetReadParams {
        SheetReadParams {
            source: SheetSourceParams::Calc {
                sheet_name: sheet_name.to_owned(),
            },
            first_row_is_header,
            row_selection: None,
        }
    }

    fn make_sheet(headers: &[Option<&str>]) -> Sheet {
        let cols: Vec<(ColId, Option<String>)> = headers
            .iter()
            .enumerate()
            .map(|(i, h)| (ColId::new(i as u32), h.map(str::to_owned)))
            .collect();
        let row = vec![Cell::Empty; headers.len()];
        Sheet::new(cols, vec![(RowId::new(1), row)]).expect("valid test sheet")
    }

    fn fixture_path(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../generic/sheets/tests/fixtures")
            .join(name)
    }

    // ------------------------------------------------------------------------
    // 1. Identifier sanitization unit tests
    // ------------------------------------------------------------------------

    #[test]
    fn identifier_sanitization_transliterates_deduplicates_and_avoids_reserved() {
        assert_eq!(sanitize_base_identifier("Élève"), "eleve");
        assert_eq!(
            sanitize_base_identifier("Cœur d'Ægir — Çà & ß"),
            "coeur_d_aegir_ca_ss"
        );
        assert_eq!(
            sanitize_base_identifier("ÀÁÂÃÄÅ ÈÉÊË ÌÍÎÏ ÒÓÔÕÖØ ÙÚÛÜ ÝŸ Ñ"),
            "aaaaaa_eeee_iiii_oooooo_uuuu_yy_n"
        );
        assert_eq!(
            sanitize_base_identifier("1er trimestre"),
            "var_1er_trimestre"
        );
        assert_eq!(sanitize_base_identifier("42"), "var_42");
        assert_eq!(sanitize_base_identifier(""), "var");
        assert_eq!(sanitize_base_identifier("   !!! --- ___  "), "var");
        assert_eq!(sanitize_base_identifier("_private"), "private");
        assert_eq!(sanitize_base_identifier("__dunder__"), "dunder");

        let mut scope = IdentifierScope::new();
        let mut next = 1u64;
        let mut alloc = |name: &str| {
            let id = VarId::new(next);
            next += 1;
            scope.allocate(id, name)
        };

        // Deduplication of French names collapsing to the same ASCII snake_case.
        assert_eq!(alloc("Élève"), "eleve");
        assert_eq!(alloc("eleve"), "eleve_2");
        assert_eq!(alloc("ELEVE"), "eleve_3");

        // Empty / punctuation-only names deduplicate cleanly.
        assert_eq!(alloc("!!!"), "var");
        assert_eq!(alloc("???"), "var_2");

        // Python 3 keywords and script-reserved names never collide and never start with `_`.
        for reserved in [
            "class",
            "for",
            "def",
            "import",
            "return",
            "lambda",
            "async",
            "clm",
            "doc",
            "sheet",
            "row",
            "args",
            "parser",
            "header_group",
            "sys",
            "argparse",
            "datetime",
            "itertools",
            "unicodedata",
            "Path",
            "main",
            "is_calc",
            "encoding",
            "delimiter",
            "sheet_name",
            "header_row",
            "DEFAULT_ENCODING",
            "TRANSACTION_LABEL",
            "list",
            "print",
        ] {
            let py_name = alloc(reserved);
            assert!(
                !py_name.starts_with('_'),
                "{reserved} -> {py_name} must never start with '_'"
            );
            assert_ne!(
                py_name.to_lowercase(),
                reserved.to_lowercase(),
                "reserved name {reserved} must not collide with itself"
            );
        }
    }

    // ------------------------------------------------------------------------
    // 2. Validation gate, warnings-still-compile, minimal imports & helpers
    // ------------------------------------------------------------------------

    #[test]
    fn invalid_plan_returns_error_and_warnings_still_compile() {
        let sheet = pronote_sheet();

        // Invalid plan (unset input) -> Err(CodegenError::InvalidPlan)
        let mut bad_plan = ImportPlan::new();
        let v = bad_plan.alloc_var_id();
        bad_plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v,
                name: Some(String::from("x")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::Unset,
                }],
            }),
        );
        let err = generate_script(&bad_plan, &sheet, &csv_read_params(b';', true))
            .expect_err("invalid plan must fail codegen");
        let CodegenError::InvalidPlan(diags) = &err;
        assert!(!diags.is_empty());
        assert!(
            diags
                .iter()
                .all(|d| d.severity == DiagnosticSeverity::Error)
        );
        assert!(err.to_string().contains("erreur"));

        // Warnings only (empty plan + empty transaction_label) -> succeeds with default label.
        let mut empty_plan = ImportPlan::new();
        empty_plan.transaction_label = String::from("   ");
        let script = generate_script(&empty_plan, &sheet, &csv_read_params(b';', true))
            .expect("warnings must not block codegen");
        assert!(script.contains("TRANSACTION_LABEL = \"Importation\""));
        assert!(script.contains("pass"));
        // Minimal imports & helpers for empty plan.
        assert!(!script.contains("import datetime"));
        assert!(!script.contains("import itertools"));
        assert!(!script.contains("import unicodedata"));
        assert!(!script.contains("def _"));
    }

    #[test]
    fn minimal_helper_and_default_constant_emission() {
        let sheet = make_sheet(&[Some("Prénom"), Some("Nom")]);
        let mut plan = ImportPlan::new();
        let eleve = plan.alloc_var_id();
        let c0 = col(&mut plan, 0);
        let c1 = col(&mut plan, 1);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: eleve,
                name: Some(String::from("eleve")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![FunctionCall::CreateStudent {
                    firstname: c0,
                    surname: c1,
                }],
            }),
        );

        let mut csv_params = csv_read_params(b',', true);
        csv_params.row_selection = Some(String::from("2-5"));
        let csv_script =
            generate_script(&plan, &sheet, &csv_params).expect("CSV script should generate");

        assert!(csv_script.contains("DEFAULT_ENCODING = \"UTF-8\""));
        assert!(csv_script.contains("DEFAULT_DELIMITER = \",\""));
        assert!(csv_script.contains("DEFAULT_HEADER_ROW = 1"));
        assert!(!csv_script.contains("DEFAULT_SHEET"));
        assert!(!csv_script.contains("DEFAULT_ROWS"));
        assert!(!csv_script.contains("\"2-5\""));
        assert!(!csv_script.contains("import datetime"));
        assert!(!csv_script.contains("import itertools"));
        assert!(!csv_script.contains("import unicodedata"));
        assert!(csv_script.contains("def _create_student("));
        assert!(!csv_script.contains("def _lookup_student("));
        assert!(!csv_script.contains("def _split_full_name("));
        assert!(!csv_script.contains("def _read_weekday("));
        assert!(!csv_script.contains("def _add_student_to_group("));

        let calc_params = calc_read_params("Élèves", false);
        let calc_script = generate_script(&plan, &make_sheet(&[None, None]), &calc_params);
        // ByHeader fails without headers, switch to ByIndex for Calc no-header check.
        assert!(calc_script.is_err());

        plan.column_ref_mode = ColumnRefMode::ByIndex;
        let calc_script = generate_script(&plan, &make_sheet(&[None, None]), &calc_params)
            .expect("Calc script should generate");
        assert!(calc_script.contains("DEFAULT_SHEET = \"Élèves\""));
        assert!(calc_script.contains("DEFAULT_HEADER_ROW = None"));
        assert!(!calc_script.contains("DEFAULT_ENCODING"));
        assert!(!calc_script.contains("DEFAULT_DELIMITER"));
    }

    // ------------------------------------------------------------------------
    // 3. E2E 1 — Full Pronote Web reproduction & idempotency
    // ------------------------------------------------------------------------

    #[test]
    fn e2e_pronote_web_reproduction_and_idempotency() {
        let sheet = pronote_sheet();
        let plan = pronote_plan();
        let script = generate_script(&plan, &sheet, &csv_read_params(b';', true))
            .expect("pronote plan should generate valid Python");

        // Pronote uses itertools.product(matieres, periodes), but NOT datetime/unicodedata.
        assert!(script.contains("import itertools"));
        assert!(!script.contains("import datetime"));
        assert!(!script.contains("import unicodedata"));

        let tmp = TempDir::new("pronote");
        let mut csv_bytes = vec![0xEF, 0xBB, 0xBF]; // UTF-8 BOM like real Pronote export
        csv_bytes.extend_from_slice(
            concat!(
                "Élèves;Option 1;Option 2;Option 3;Autres options\n",
                "DUPONT DE LA TOUR Jean-Luc;Maths;Anglais;;\n",
                "MARTIN Chloé;Physique;Maths;SI;\n",
                "BERNARD Paul;;;;Anglais\n",
                ";Maths;;;\n",
            )
            .as_bytes(),
        );
        let csv_path = tmp.write_file("pronote.csv", &csv_bytes);
        let args = vec![csv_path.to_string_lossy().into_owned()];

        // Run 1: empty document -> creates 1 period (10 weeks), 3 students, 4 subjects, exact assignments.
        let run1 = run_script(&script, &args, Data::new());
        assert!(
            run1.result.is_ok(),
            "Run 1 failed: {:?}\nScript:\n{script}\nStdout:\n{}",
            run1.result,
            run1.stdout
        );
        assert_eq!(run1.save_count, 1);
        assert!(run1.stdout.is_empty(), "unexpected stdout: {}", run1.stdout);

        let d1 = run1.data.get_inner_data();
        assert_eq!(d1.params.periods.period_count(), 1);
        let p1 = d1.params.periods.period_ids().next().unwrap();
        assert_eq!(d1.params.weeks.weeks_for_period(p1).unwrap().count(), 10);

        let student_names: BTreeSet<(String, String)> = d1
            .params
            .students
            .student_map
            .values()
            .map(|s| (s.desc.firstname.clone(), s.desc.surname.clone()))
            .collect();
        assert_eq!(
            student_names,
            BTreeSet::from([
                ("Jean-Luc".into(), "DUPONT DE LA TOUR".into()),
                ("Chloé".into(), "MARTIN".into()),
                ("Paul".into(), "BERNARD".into()),
            ])
        );

        let subject_names: BTreeSet<String> = d1
            .params
            .subjects
            .ordered_subject_list
            .values()
            .map(|s| {
                assert!(s.parameters.interrogation_parameters.is_some());
                s.parameters.name.clone()
            })
            .collect();
        assert_eq!(
            subject_names,
            BTreeSet::from([
                "Maths".into(),
                "Anglais".into(),
                "Physique".into(),
                "SI".into(),
            ])
        );

        let find_student = |data: &Data, firstname: &str| {
            data.get_inner_data()
                .params
                .students
                .student_map
                .iter()
                .find(|(_, s)| s.desc.firstname == firstname)
                .map(|(id, _)| id)
                .unwrap()
        };
        let find_subject = |data: &Data, name: &str| {
            data.get_inner_data()
                .params
                .subjects
                .ordered_subject_list
                .iter()
                .find(|(_, s)| s.parameters.name == name)
                .map(|(id, _)| id)
                .unwrap()
        };

        let s_jl = find_student(&run1.data, "Jean-Luc");
        let s_chloe = find_student(&run1.data, "Chloé");
        let s_paul = find_student(&run1.data, "Paul");
        let sub_maths = find_subject(&run1.data, "Maths");
        let sub_anglais = find_subject(&run1.data, "Anglais");
        let sub_phys = find_subject(&run1.data, "Physique");
        let sub_si = find_subject(&run1.data, "SI");

        assert_eq!(
            d1.params.assignments.students(p1, sub_maths),
            Some(&BTreeSet::from([s_jl, s_chloe]))
        );
        assert_eq!(
            d1.params.assignments.students(p1, sub_anglais),
            Some(&BTreeSet::from([s_jl, s_paul]))
        );
        assert_eq!(
            d1.params.assignments.students(p1, sub_phys),
            Some(&BTreeSet::from([s_chloe]))
        );
        assert_eq!(
            d1.params.assignments.students(p1, sub_si),
            Some(&BTreeSet::from([s_chloe]))
        );

        // Run 2: re-run on populated document -> exact idempotency, zero duplicates.
        let run2 = run_script(&script, &args, run1.data.clone());
        assert!(run2.result.is_ok(), "Run 2 failed: {:?}", run2.result);
        assert_eq!(run2.save_count, 1);
        assert!(run2.stdout.is_empty(), "unexpected stdout: {}", run2.stdout);
        assert_eq!(run2.data.get_inner_data(), run1.data.get_inner_data());

        // Run 3: add a 2nd period and re-run -> still 2 periods, 3 students, 4 subjects,
        // and assignments now exist on BOTH periods!
        let with_p2 = run_helper_python(
            "import collomatique as clm\ndoc = clm.default_document()\ndoc.periods.add(8)\ndoc.save()\n",
            run1.data.clone(),
        );
        assert_eq!(with_p2.get_inner_data().params.periods.period_count(), 2);

        let run3 = run_script(&script, &args, with_p2);
        assert!(run3.result.is_ok(), "Run 3 failed: {:?}", run3.result);
        let d3 = run3.data.get_inner_data();
        assert_eq!(d3.params.periods.period_count(), 2);
        assert_eq!(d3.params.students.student_map.len(), 3);
        assert_eq!(d3.params.subjects.ordered_subject_list.len(), 4);

        let periods: Vec<_> = d3.params.periods.period_ids().collect();
        for p in periods {
            assert_eq!(
                d3.params.assignments.students(p, sub_maths),
                Some(&BTreeSet::from([s_jl, s_chloe]))
            );
            assert_eq!(
                d3.params.assignments.students(p, sub_anglais),
                Some(&BTreeSet::from([s_jl, s_paul]))
            );
        }
    }

    // ------------------------------------------------------------------------
    // 4. E2E 2 — Cross-format smart defaults & incompatible explicit flags
    // ------------------------------------------------------------------------

    #[test]
    fn e2e_cross_format_smart_defaults_and_explicit_flag_errors() {
        let sheet = make_sheet(&[Some("Prénom"), Some("Nom")]);
        let mut plan = ImportPlan::new();
        let eleve = plan.alloc_var_id();
        let c0 = col(&mut plan, 0);
        let c1 = col(&mut plan, 1);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: eleve,
                name: Some(String::from("eleve")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![
                    FunctionCall::LookupStudent {
                        firstname: c0.clone(),
                        surname: c1.clone(),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateStudent {
                        firstname: c0,
                        surname: c1,
                    },
                ],
            }),
        );

        let ods_path = fixture_path("eleves.ods");
        let xlsx_path = fixture_path("eleves.xlsx");

        // CSV-generated script works directly on .ods and .xlsx without extra flags.
        let csv_script = generate_script(&plan, &sheet, &csv_read_params(b';', true))
            .expect("CSV script should generate");

        for calc_path in [&ods_path, &xlsx_path] {
            let outcome = run_script(
                &csv_script,
                &[calc_path.to_string_lossy().into_owned()],
                Data::new(),
            );
            assert!(
                outcome.result.is_ok(),
                "CSV script on {} failed: {:?}",
                calc_path.display(),
                outcome.result
            );
            assert_eq!(
                outcome
                    .data
                    .get_inner_data()
                    .params
                    .students
                    .student_map
                    .len(),
                6,
                "expected 6 students from {}",
                calc_path.display()
            );
        }

        // Explicit --encoding UTF-8 on .ods MUST fail with ValueError.
        let bad_ods = run_script(
            &csv_script,
            &[
                ods_path.to_string_lossy().into_owned(),
                String::from("--encoding"),
                String::from("UTF-8"),
            ],
            Data::new(),
        );
        let err = bad_ods
            .result
            .expect_err("explicit --encoding on .ods must fail");
        assert!(
            err.to_string().contains("ValueError"),
            "expected ValueError, got: {err}"
        );
        assert_eq!(bad_ods.save_count, 0);

        // Calc-generated script works directly on a CSV file without extra flags.
        let calc_script = generate_script(&plan, &sheet, &calc_read_params("Élèves", true))
            .expect("Calc script should generate");
        let tmp = TempDir::new("cross_format");
        let csv_file = tmp.write_file(
            "eleves.csv",
            "Prénom;Nom\nAlice;Durand\nBob;Moreau\n".as_bytes(),
        );
        let on_csv = run_script(
            &calc_script,
            &[csv_file.to_string_lossy().into_owned()],
            Data::new(),
        );
        assert!(
            on_csv.result.is_ok(),
            "Calc script on CSV failed: {:?}",
            on_csv.result
        );
        assert_eq!(
            on_csv
                .data
                .get_inner_data()
                .params
                .students
                .student_map
                .len(),
            2
        );

        // Explicit --sheet on CSV MUST fail with ValueError.
        let bad_csv = run_script(
            &calc_script,
            &[
                csv_file.to_string_lossy().into_owned(),
                String::from("--sheet"),
                String::from("Élèves"),
            ],
            Data::new(),
        );
        let err = bad_csv
            .result
            .expect_err("explicit --sheet on CSV must fail");
        assert!(
            err.to_string().contains("ValueError"),
            "expected ValueError, got: {err}"
        );
        assert_eq!(bad_csv.save_count, 0);
    }

    // ------------------------------------------------------------------------
    // 5. E2E 3 — --rows filtering, ByIndex + --no-header, --help, --verbose
    // ------------------------------------------------------------------------

    #[test]
    fn e2e_cli_rows_by_index_no_header_help_and_verbose() {
        let sheet = make_sheet(&[Some("Prénom"), Some("Nom")]);
        let mut plan = ImportPlan::new();
        let eleve = plan.alloc_var_id();
        let c0 = col(&mut plan, 0);
        let c1 = col(&mut plan, 1);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: eleve,
                name: Some(String::from("eleve")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![FunctionCall::CreateStudent {
                    firstname: c0,
                    surname: c1,
                }],
            }),
        );

        // Even with row_selection set in SheetReadParams, --rows is NOT baked as default.
        let mut read_params = csv_read_params(b';', true);
        read_params.row_selection = Some(String::from("2"));
        let script = generate_script(&plan, &sheet, &read_params).expect("script should generate");

        let tmp = TempDir::new("cli_flags");
        let csv_file = tmp.write_file(
            "students.csv",
            "Prénom;Nom\nAlice;A\nBob;B\nChloé;C\nDavid;D\n".as_bytes(),
        );

        // Without --rows -> imports all 4 rows (row_selection was NOT baked in!).
        let all_rows = run_script(
            &script,
            &[csv_file.to_string_lossy().into_owned()],
            Data::new(),
        );
        assert!(all_rows.result.is_ok(), "{:?}", all_rows.result);
        assert_eq!(
            all_rows
                .data
                .get_inner_data()
                .params
                .students
                .student_map
                .len(),
            4
        );
        assert!(all_rows.stdout.is_empty());

        // With --rows "2, 4" -> imports only lines 2 (Alice) and 4 (Chloé).
        let filtered = run_script(
            &script,
            &[
                csv_file.to_string_lossy().into_owned(),
                String::from("--rows"),
                String::from("2, 4"),
            ],
            Data::new(),
        );
        assert!(filtered.result.is_ok(), "{:?}", filtered.result);
        let names: BTreeSet<String> = filtered
            .data
            .get_inner_data()
            .params
            .students
            .student_map
            .values()
            .map(|s| s.desc.firstname.clone())
            .collect();
        assert_eq!(names, BTreeSet::from(["Alice".into(), "Chloé".into()]));

        // With --verbose -> prints French progress messages including line numbers.
        let verbose = run_script(
            &script,
            &[
                csv_file.to_string_lossy().into_owned(),
                String::from("--verbose"),
            ],
            Data::new(),
        );
        assert!(verbose.result.is_ok(), "{:?}", verbose.result);
        assert!(verbose.stdout.contains("4 ligne(s)"), "{}", verbose.stdout);
        assert!(verbose.stdout.contains("ligne 2"), "{}", verbose.stdout);
        assert!(
            verbose.stdout.contains("Importation terminée"),
            "{}",
            verbose.stdout
        );

        // With --help -> exits cleanly (SystemExit(0)), prints usage, never saves.
        let help = run_script(&script, &[String::from("--help")], Data::new());
        assert!(
            help.result.is_ok(),
            "--help should succeed: {:?}",
            help.result
        );
        assert_eq!(help.save_count, 0);
        assert!(help.stdout.contains("--encoding"), "{}", help.stdout);
        assert!(help.stdout.contains("--delimiter"), "{}", help.stdout);
        assert!(help.stdout.contains("--sheet"), "{}", help.stdout);
        assert!(help.stdout.contains("--header-row"), "{}", help.stdout);
        assert!(help.stdout.contains("--no-header"), "{}", help.stdout);
        assert!(help.stdout.contains("--rows"), "{}", help.stdout);
        assert!(help.stdout.contains("--doc"), "{}", help.stdout);
        assert!(help.stdout.contains("--verbose"), "{}", help.stdout);

        // ByIndex + --no-header on a headerless CSV.
        plan.column_ref_mode = ColumnRefMode::ByIndex;
        let no_hdr_sheet = make_sheet(&[None, None]);
        let no_hdr_script = generate_script(&plan, &no_hdr_sheet, &csv_read_params(b';', true))
            .expect("ByIndex script should generate");
        let headerless_csv = tmp.write_file("no_header.csv", "Eva;E\nFranck;F\n".as_bytes());
        let no_hdr_run = run_script(
            &no_hdr_script,
            &[
                headerless_csv.to_string_lossy().into_owned(),
                String::from("--no-header"),
            ],
            Data::new(),
        );
        assert!(no_hdr_run.result.is_ok(), "{:?}", no_hdr_run.result);
        let names: BTreeSet<String> = no_hdr_run
            .data
            .get_inner_data()
            .params
            .students
            .student_map
            .values()
            .map(|s| s.desc.firstname.clone())
            .collect();
        assert_eq!(names, BTreeSet::from(["Eva".into(), "Franck".into()]));
    }

    // ------------------------------------------------------------------------
    // 6. E2E 4 — Translate + fallbacks, SplitText, SplitFullName (4 modes),
    //            SetStudentEmail / Tel / ExcludedPeriod (exclude & re-include)
    // ------------------------------------------------------------------------

    #[test]
    fn e2e_translate_split_text_split_full_name_and_student_actions() {
        // Part A: SplitFullName in all 4 modes!
        let modes_sheet = make_sheet(&[Some("Nom1"), Some("Nom2"), Some("Nom3"), Some("Nom4")]);
        let mut modes_plan = ImportPlan::new();

        for (col_idx, mode, sep, tag) in [
            (0u32, FullNameSplitMode::UppercasePrefixSurname, ",", "m1"),
            (1u32, FullNameSplitMode::UppercaseSuffixSurname, ",", "m2"),
            (2u32, FullNameSplitMode::SeparatorSurnameFirst, ",", "m3"),
            (3u32, FullNameSplitMode::SeparatorFirstnameFirst, "/", "m4"),
        ] {
            let c = col(&mut modes_plan, col_idx);
            let fn_id = modes_plan.alloc_var_id();
            modes_plan.push_step(
                Section::PerRow,
                Step::Variable(VariableStep {
                    id: fn_id,
                    name: Some(format!("prenom_{tag}")),
                    base_type: BaseType::Scalar(ScalarType::Text),
                    fallbacks: vec![FunctionCall::SplitFullName {
                        input: c.clone(),
                        part: NamePart::Firstname,
                        mode,
                        separator: sep.to_owned(),
                    }],
                }),
            );
            let sn_id = modes_plan.alloc_var_id();
            modes_plan.push_step(
                Section::PerRow,
                Step::Variable(VariableStep {
                    id: sn_id,
                    name: Some(format!("nom_{tag}")),
                    base_type: BaseType::Scalar(ScalarType::Text),
                    fallbacks: vec![FunctionCall::SplitFullName {
                        input: c,
                        part: NamePart::Surname,
                        mode,
                        separator: sep.to_owned(),
                    }],
                }),
            );
            let st_id = modes_plan.alloc_var_id();
            modes_plan.push_step(
                Section::PerRow,
                Step::Variable(VariableStep {
                    id: st_id,
                    name: Some(format!("eleve_{tag}")),
                    base_type: BaseType::Entity(EntityType::Student),
                    fallbacks: vec![FunctionCall::CreateStudent {
                        firstname: ValueInput::Variable(fn_id),
                        surname: ValueInput::Variable(sn_id),
                    }],
                }),
            );
        }

        let modes_script = generate_script(&modes_plan, &modes_sheet, &csv_read_params(b';', true))
            .expect("split modes script should generate");
        let tmp = TempDir::new("transforms");
        let modes_csv = tmp.write_file(
            "modes.csv",
            "Nom1;Nom2;Nom3;Nom4\nDUPONT DE LA TOUR Jean;Marie LE GRAND;CURIE, Pierre;Ada / LOVELACE\n"
                .as_bytes(),
        );
        let modes_run = run_script(
            &modes_script,
            &[modes_csv.to_string_lossy().into_owned()],
            Data::new(),
        );
        assert!(modes_run.result.is_ok(), "{:?}", modes_run.result);
        let students: BTreeSet<(String, String)> = modes_run
            .data
            .get_inner_data()
            .params
            .students
            .student_map
            .values()
            .map(|s| (s.desc.firstname.clone(), s.desc.surname.clone()))
            .collect();
        assert_eq!(
            students,
            BTreeSet::from([
                ("Jean".into(), "DUPONT DE LA TOUR".into()),
                ("Marie".into(), "LE GRAND".into()),
                ("Pierre".into(), "CURIE".into()),
                ("Ada".into(), "LOVELACE".into()),
            ])
        );

        // Part B: Translate + fallback chain (including False!), SplitText,
        // SetStudentEmail, SetStudentTel, SetStudentExcludedPeriod (exclude AND re-include).
        let sheet = make_sheet(&[
            Some("Prénom"),
            Some("Nom"),
            Some("Email"),
            Some("Tel"),
            Some("Options"),
            Some("Absent"),
        ]);
        let mut plan = ImportPlan::new();

        let p1 = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: p1,
                name: Some(String::from("p1")),
                base_type: BaseType::Entity(EntityType::Period),
                fallbacks: vec![
                    FunctionCall::LookupPeriod {
                        rank: ValueInput::Constant(ConstantValue::Int(1)),
                    },
                    FunctionCall::CreatePeriod {
                        week_count: ValueInput::Constant(ConstantValue::Int(6)),
                    },
                ],
            }),
        );

        let eleve = plan.alloc_var_id();
        let c0 = col(&mut plan, 0);
        let c1 = col(&mut plan, 1);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: eleve,
                name: Some(String::from("eleve")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![
                    FunctionCall::LookupStudent {
                        firstname: c0.clone(),
                        surname: c1.clone(),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateStudent {
                        firstname: c0,
                        surname: c1,
                    },
                ],
            }),
        );

        let c2 = col(&mut plan, 2);
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetStudentEmail {
                    student: ValueInput::Variable(eleve),
                    email: c2,
                },
            }),
        );
        let c3 = col(&mut plan, 3);
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetStudentTel {
                    student: ValueInput::Variable(eleve),
                    tel: c3,
                },
            }),
        );

        // SplitText -> Translate (with fallback to original token!) -> CreateSubject
        let raw_opts = plan.alloc_var_id();
        let c4 = col(&mut plan, 4);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: raw_opts,
                name: Some(String::from("codes_options")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::SplitText {
                    input: c4,
                    separator: String::from(","),
                    trim: true,
                }],
            }),
        );
        let opt_names = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: opt_names,
                name: Some(String::from("noms_matieres")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![
                    FunctionCall::Translate {
                        output_type: ScalarType::Text,
                        input: ValueInput::Variable(raw_opts),
                        entries: vec![
                            ("M".into(), ConstantValue::Text("Mathématiques".into())),
                            ("P".into(), ConstantValue::Text("Physique".into())),
                        ],
                        case_sensitive: false,
                    },
                    FunctionCall::Value {
                        base_type: BaseType::Scalar(ScalarType::Text),
                        input: ValueInput::Variable(raw_opts),
                    },
                ],
            }),
        );
        let matieres = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: matieres,
                name: Some(String::from("matieres")),
                base_type: BaseType::Entity(EntityType::Subject),
                fallbacks: vec![
                    FunctionCall::LookupSubject {
                        name: ValueInput::Variable(opt_names),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateSubject {
                        name: ValueInput::Variable(opt_names),
                        with_interrogation: true,
                    },
                ],
            }),
        );

        // Translate text -> Bool (testing that `False` is NOT overwritten by fallback `True`!)
        let est_exclu = plan.alloc_var_id();
        let c5 = col(&mut plan, 5);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: est_exclu,
                name: Some(String::from("est_exclu")),
                base_type: BaseType::Scalar(ScalarType::Bool),
                fallbacks: vec![
                    FunctionCall::Translate {
                        output_type: ScalarType::Bool,
                        input: c5,
                        entries: vec![
                            ("oui".into(), ConstantValue::Bool(true)),
                            ("non".into(), ConstantValue::Bool(false)),
                        ],
                        case_sensitive: false,
                    },
                    FunctionCall::Value {
                        base_type: BaseType::Scalar(ScalarType::Bool),
                        input: ValueInput::Constant(ConstantValue::Bool(true)),
                    },
                ],
            }),
        );

        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetStudentExcludedPeriod {
                    student: ValueInput::Variable(eleve),
                    period: ValueInput::Variable(p1),
                    excluded: ValueInput::Variable(est_exclu),
                },
            }),
        );

        let script = generate_script(&plan, &sheet, &csv_read_params(b';', true))
            .expect("transforms script should generate");

        // Pass 1: Alice excluded ("OUI"), Bob not excluded ("non" -> False, fallback True must NOT override!).
        let csv1 = tmp.write_file(
            "pass1.csv",
            "Prénom;Nom;Email;Tel;Options;Absent\nAlice;Durand;alice@ecole.fr;0601020304;m , P , Anglais;OUI\nBob;Martin;;;p;non\n"
                .as_bytes(),
        );
        let run1 = run_script(&script, &[csv1.to_string_lossy().into_owned()], Data::new());
        assert!(run1.result.is_ok(), "Pass 1 failed: {:?}", run1.result);

        let d1 = run1.data.get_inner_data();
        let p1_id = d1.params.periods.period_ids().next().unwrap();
        let subjects: BTreeSet<String> = d1
            .params
            .subjects
            .ordered_subject_list
            .values()
            .map(|s| s.parameters.name.clone())
            .collect();
        assert_eq!(
            subjects,
            BTreeSet::from(["Mathématiques".into(), "Physique".into(), "Anglais".into(),])
        );

        let alice = d1
            .params
            .students
            .student_map
            .values()
            .find(|s| s.desc.firstname == "Alice")
            .unwrap();
        assert_eq!(
            alice.desc.email.as_ref().map(|e| e.as_str()),
            Some("alice@ecole.fr")
        );
        assert_eq!(
            alice.desc.tel.as_ref().map(|t| t.as_str()),
            Some("0601020304")
        );
        assert!(alice.excluded_periods.contains(&p1_id));

        let bob = d1
            .params
            .students
            .student_map
            .values()
            .find(|s| s.desc.firstname == "Bob")
            .unwrap();
        assert!(bob.desc.email.is_none());
        assert!(bob.desc.tel.is_none());
        assert!(
            bob.excluded_periods.is_empty(),
            "Translate returning False must not fall back to True!"
        );

        // Pass 2: re-include Alice ("non") -> proves `excluded_periods.discard(period.id)` works!
        let csv2 = tmp.write_file(
            "pass2.csv",
            "Prénom;Nom;Email;Tel;Options;Absent\nAlice;Durand;;;;non\n".as_bytes(),
        );
        let run2 = run_script(
            &script,
            &[csv2.to_string_lossy().into_owned()],
            run1.data.clone(),
        );
        assert!(run2.result.is_ok(), "Pass 2 failed: {:?}", run2.result);
        let alice2 = run2
            .data
            .get_inner_data()
            .params
            .students
            .student_map
            .values()
            .find(|s| s.desc.firstname == "Alice")
            .unwrap();
        assert!(
            alice2.excluded_periods.is_empty(),
            "Alice should be re-included in period 1"
        );
        // Existing contact info was preserved since CSV cells were empty (`None` skipped).
        assert_eq!(
            alice2.desc.email.as_ref().map(|e| e.as_str()),
            Some("alice@ecole.fr")
        );
    }

    // ------------------------------------------------------------------------
    // 7. E2E 5 — All remaining entities & actions
    // ------------------------------------------------------------------------

    #[test]
    fn e2e_all_remaining_entities_and_actions() {
        let sheet = make_sheet(&[
            Some("Matière"),
            Some("Durée"),
            Some("Périodicité"),
            Some("PrénomColleur"),
            Some("NomColleur"),
            Some("EmailColleur"),
            Some("TelColleur"),
            Some("Jour"),
            Some("Heure"),
            Some("Salle"),
            Some("Coût"),
            Some("Motif"),
            Some("Incompat"),
            Some("IncompatJour"),
            Some("IncompatHeure"),
            Some("IncompatDurée"),
            Some("IncompatMinLibres"),
            Some("ÉlèvePrénom"),
            Some("ÉlèveNom"),
            Some("Groupe"),
        ]);

        let mut plan = ImportPlan::new();
        plan.transaction_label = String::from("Import complet");

        // BeforeLoop: Period + Subject without interrogation + Automatic GroupList + Prefilled GroupList
        let p1 = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: p1,
                name: Some(String::from("p1")),
                base_type: BaseType::Entity(EntityType::Period),
                fallbacks: vec![
                    FunctionCall::LookupPeriod {
                        rank: ValueInput::Constant(ConstantValue::Int(1)),
                    },
                    FunctionCall::CreatePeriod {
                        week_count: ValueInput::Constant(ConstantValue::Int(12)),
                    },
                ],
            }),
        );

        let sport = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: sport,
                name: Some(String::from("sport")),
                base_type: BaseType::Entity(EntityType::Subject),
                fallbacks: vec![
                    FunctionCall::LookupSubject {
                        name: ValueInput::Constant(ConstantValue::Text("EPS".into())),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateSubject {
                        name: ValueInput::Constant(ConstantValue::Text("EPS".into())),
                        with_interrogation: false,
                    },
                ],
            }),
        );

        // Disable EPS on p1
        plan.push_step(
            Section::BeforeLoop,
            Step::Action(ActionStep {
                action: ActionCall::SetSubjectPeriodStatus {
                    subject: ValueInput::Variable(sport),
                    period: ValueInput::Variable(p1),
                    active: ValueInput::Constant(ConstantValue::Bool(false)),
                },
            }),
        );

        let gl_auto = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: gl_auto,
                name: Some(String::from("liste_auto")),
                base_type: BaseType::Entity(EntityType::GroupList),
                fallbacks: vec![
                    FunctionCall::LookupGroupList {
                        name: ValueInput::Constant(ConstantValue::Text("Automatique".into())),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateGroupList {
                        name: ValueInput::Constant(ConstantValue::Text("Automatique".into())),
                        students_per_group_min: 2,
                        students_per_group_max: 4,
                        group_count: 8,
                        prefilled: false,
                    },
                ],
            }),
        );

        let gl_prefilled = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: gl_prefilled,
                name: Some(String::from("liste_fixe")),
                base_type: BaseType::Entity(EntityType::GroupList),
                fallbacks: vec![
                    FunctionCall::LookupGroupList {
                        name: ValueInput::Constant(ConstantValue::Text("Trinômes".into())),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateGroupList {
                        name: ValueInput::Constant(ConstantValue::Text("Trinômes".into())),
                        students_per_group_min: 2,
                        students_per_group_max: 3,
                        group_count: 2,
                        prefilled: true,
                    },
                ],
            }),
        );

        // PerRow: WeekPattern, Subject (+ duration, periodicity, week_pattern, associate group list),
        // Teacher (+ email, tel, attach), Slot (+ extra_info, week_pattern, cost),
        // Incompat (+ time slot, week_pattern, min_free_slots), Student (+ AddStudentToGroup)
        let wp = plan.alloc_var_id();
        let c11 = col(&mut plan, 11);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: wp,
                name: Some(String::from("motif")),
                base_type: BaseType::Entity(EntityType::WeekPattern),
                fallbacks: vec![
                    FunctionCall::LookupWeekPattern {
                        name: c11.clone(),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateWeekPattern { name: c11 },
                ],
            }),
        );

        let subj = plan.alloc_var_id();
        let c0 = col(&mut plan, 0);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: subj,
                name: Some(String::from("matiere")),
                base_type: BaseType::Entity(EntityType::Subject),
                fallbacks: vec![
                    FunctionCall::LookupSubject {
                        name: c0.clone(),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateSubject {
                        name: c0,
                        with_interrogation: true,
                    },
                ],
            }),
        );

        let c1 = col(&mut plan, 1);
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetSubjectDuration {
                    subject: ValueInput::Variable(subj),
                    duration: c1,
                },
            }),
        );
        let c2 = col(&mut plan, 2);
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetSubjectPeriodicity {
                    subject: ValueInput::Variable(subj),
                    every_n_weeks: c2,
                },
            }),
        );
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetSubjectWeekPattern {
                    subject: ValueInput::Variable(subj),
                    week_pattern: ValueInput::Variable(wp),
                },
            }),
        );
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::AssociateSubjectGroupList {
                    period: ValueInput::Variable(p1),
                    subject: ValueInput::Variable(subj),
                    group_list: ValueInput::Variable(gl_prefilled),
                },
            }),
        );

        let teacher = plan.alloc_var_id();
        let c3 = col(&mut plan, 3);
        let c4 = col(&mut plan, 4);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: teacher,
                name: Some(String::from("colleur")),
                base_type: BaseType::Entity(EntityType::Teacher),
                fallbacks: vec![
                    FunctionCall::LookupTeacher {
                        firstname: c3.clone(),
                        surname: c4.clone(),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateTeacher {
                        firstname: c3,
                        surname: c4,
                    },
                ],
            }),
        );
        let c5 = col(&mut plan, 5);
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetTeacherEmail {
                    teacher: ValueInput::Variable(teacher),
                    email: c5,
                },
            }),
        );
        let c6 = col(&mut plan, 6);
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetTeacherTel {
                    teacher: ValueInput::Variable(teacher),
                    tel: c6,
                },
            }),
        );
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::AttachTeacherToSubject {
                    teacher: ValueInput::Variable(teacher),
                    subject: ValueInput::Variable(subj),
                },
            }),
        );

        let slot = plan.alloc_var_id();
        let c7 = col(&mut plan, 7);
        let c8 = col(&mut plan, 8);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: slot,
                name: Some(String::from("creneau")),
                base_type: BaseType::Entity(EntityType::Slot),
                fallbacks: vec![FunctionCall::CreateSlot {
                    subject: ValueInput::Variable(subj),
                    teacher: ValueInput::Variable(teacher),
                    weekday: c7,
                    start_time: c8,
                    default_extra_info: String::from("Par défaut"),
                    default_cost: 0,
                }],
            }),
        );
        let c9 = col(&mut plan, 9);
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetSlotExtraInfo {
                    slot: ValueInput::Variable(slot),
                    extra_info: c9,
                },
            }),
        );
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetSlotWeekPattern {
                    slot: ValueInput::Variable(slot),
                    week_pattern: ValueInput::Variable(wp),
                },
            }),
        );
        let c10 = col(&mut plan, 10);
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetSlotCost {
                    slot: ValueInput::Variable(slot),
                    cost: c10,
                },
            }),
        );

        let incompat = plan.alloc_var_id();
        let c12 = col(&mut plan, 12);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: incompat,
                name: Some(String::from("incompat")),
                base_type: BaseType::Entity(EntityType::Incompat),
                fallbacks: vec![
                    FunctionCall::LookupIncompat {
                        name: c12.clone(),
                        subject: ValueInput::Variable(subj),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateIncompat {
                        name: c12,
                        subject: ValueInput::Variable(subj),
                        default_minimum_free_slots: 1,
                    },
                ],
            }),
        );
        let c13 = col(&mut plan, 13);
        let c14 = col(&mut plan, 14);
        let c15 = col(&mut plan, 15);
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::AddIncompatTimeSlot {
                    incompat: ValueInput::Variable(incompat),
                    weekday: c13,
                    start_time: c14,
                    duration: c15,
                },
            }),
        );
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetIncompatWeekPattern {
                    incompat: ValueInput::Variable(incompat),
                    week_pattern: ValueInput::Variable(wp),
                },
            }),
        );
        let c16 = col(&mut plan, 16);
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetIncompatMinFreeSlots {
                    incompat: ValueInput::Variable(incompat),
                    min_free_slots: c16,
                },
            }),
        );

        let student = plan.alloc_var_id();
        let c17 = col(&mut plan, 17);
        let c18 = col(&mut plan, 18);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: student,
                name: Some(String::from("eleve")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![
                    FunctionCall::LookupStudent {
                        firstname: c17.clone(),
                        surname: c18.clone(),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateStudent {
                        firstname: c17,
                        surname: c18,
                    },
                ],
            }),
        );
        let c19 = col(&mut plan, 19);
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::AddStudentToGroup {
                    group_list: ValueInput::Variable(gl_prefilled),
                    group_name: c19,
                    student: ValueInput::Variable(student),
                },
            }),
        );

        let script = generate_script(&plan, &sheet, &csv_read_params(b';', true))
            .expect("full entities script should generate");
        assert!(script.contains("import unicodedata"));
        assert!(script.contains("def _read_weekday("));
        assert!(script.contains("def _duration_to_minutes("));
        assert!(script.contains("def _add_student_to_group("));

        let tmp = TempDir::new("all_entities");
        let csv_pass1 = tmp.write_file(
            "full1.csv",
            concat!(
                "Matière;Durée;Périodicité;PrénomColleur;NomColleur;EmailColleur;TelColleur;Jour;Heure;Salle;Coût;Motif;Incompat;IncompatJour;IncompatHeure;IncompatDurée;IncompatMinLibres;ÉlèvePrénom;ÉlèveNom;Groupe\n",
                "Maths;1:30;1;Emmy;Noether;emmy@math.fr;0102030405;Jeudi;14h00;B204;-5;Semaines A;DS;Mon;08:00;2:00;2;Alice;A;G1\n",
                "Maths;;;Emmy;Noether;;;Mércredi;16h30;B205;0;Semaines A;DS;lundi;08:00;2:00;;Bob;B;G1\n",
                ";;;;;;;;;;;;;;;;;Chloé;C;G2\n",
                ";;;;;;;;;;;;;;;;;David;D;G3\n",
            )
            .as_bytes(),
        );

        let run1 = run_script(
            &script,
            &[csv_pass1.to_string_lossy().into_owned()],
            Data::new(),
        );
        assert!(
            run1.result.is_ok(),
            "Run 1 failed: {:?}\nScript:\n{script}\nStdout:\n{}",
            run1.result,
            run1.stdout
        );

        let d1 = run1.data.get_inner_data();
        let p1_id = d1.params.periods.period_ids().next().unwrap();

        // WeekPattern
        assert_eq!(d1.params.week_patterns.week_pattern_map.len(), 1);
        let (wp_id, wp_val) = d1
            .params
            .week_patterns
            .week_pattern_map
            .iter()
            .next()
            .unwrap();
        assert_eq!(wp_val.name, "Semaines A");

        // Subjects: EPS (no interrogation, excluded on p1) + Maths (duration 90, EveryNWeeks(1), week_pattern)
        assert_eq!(d1.params.subjects.ordered_subject_list.len(), 2);
        let (_, eps) = d1
            .params
            .subjects
            .ordered_subject_list
            .iter()
            .find(|(_, s)| s.parameters.name == "EPS")
            .unwrap();
        assert!(eps.parameters.interrogation_parameters.is_none());
        assert!(eps.excluded_periods.contains(&p1_id));

        let (maths_id, maths) = d1
            .params
            .subjects
            .ordered_subject_list
            .iter()
            .find(|(_, s)| s.parameters.name == "Maths")
            .unwrap();
        let interrog = maths.parameters.interrogation_parameters.as_ref().unwrap();
        assert_eq!(interrog.duration.get().get(), 90);
        assert_eq!(
            interrog.periodicity,
            SubjectPeriodicity::ExactlyPeriodic {
                periodicity_in_weeks: std::num::NonZeroU32::new(1).unwrap()
            }
        );
        assert_eq!(maths.week_pattern, Some(wp_id));

        // Teacher: Emmy Noether with email, tel, attached to Maths
        assert_eq!(d1.params.teachers.teacher_map.len(), 1);
        let (_, emmy) = d1.params.teachers.teacher_map.iter().next().unwrap();
        assert_eq!(emmy.desc.firstname, "Emmy");
        assert_eq!(emmy.desc.surname, "Noether");
        assert_eq!(
            emmy.desc.email.as_ref().map(|e| e.as_str()),
            Some("emmy@math.fr")
        );
        assert_eq!(
            emmy.desc.tel.as_ref().map(|t| t.as_str()),
            Some("0102030405")
        );
        assert!(emmy.subjects.contains(&maths_id));

        // Slots: 2 slots (Thursday 14:00 cost -5 B204, Wednesday 16:30 cost 0 B205)
        let maths_slots: Vec<_> = d1
            .params
            .slots
            .slots_for_subject(maths_id)
            .unwrap()
            .collect();
        assert_eq!(maths_slots.len(), 2);
        assert_eq!(
            maths_slots[0].1.start_time.weekday,
            Weekday(chrono::Weekday::Thu)
        );
        assert_eq!(
            *maths_slots[0].1.start_time.start_time.inner(),
            NaiveTime::from_hms_opt(14, 0, 0).unwrap()
        );
        assert_eq!(maths_slots[0].1.extra_info, "B204");
        assert_eq!(maths_slots[0].1.cost, -5);
        assert_eq!(maths_slots[0].1.week_pattern, Some(wp_id));
        assert_eq!(
            maths_slots[1].1.start_time.weekday,
            Weekday(chrono::Weekday::Wed)
        );
        assert_eq!(
            *maths_slots[1].1.start_time.start_time.inner(),
            NaiveTime::from_hms_opt(16, 30, 0).unwrap()
        );
        assert_eq!(maths_slots[1].1.extra_info, "B205");
        assert_eq!(maths_slots[1].1.cost, 0);

        // Incompat: DS with EXACTLY 1 time slot (row 2 tried adding the same Monday 08:00 2h slot -> idempotent!)
        assert_eq!(d1.params.incompats.incompat_map.len(), 1);
        let (_, ds) = d1.params.incompats.incompat_map.iter().next().unwrap();
        assert_eq!(ds.name, "DS");
        assert_eq!(ds.subject_id, maths_id);
        assert_eq!(
            ds.slots.len(),
            1,
            "duplicate time slot must be deduplicated"
        );
        assert_eq!(ds.slots[0].start().weekday, Weekday(chrono::Weekday::Mon));
        assert_eq!(ds.slots[0].duration().get().get(), 120);
        assert_eq!(ds.week_pattern_id, Some(wp_id));
        assert_eq!(ds.minimum_free_slots.get(), 2);

        // GroupLists: Automatique (8 groups) + Trinômes (grew from 2 to 3 groups: G1, G2, G3)
        assert_eq!(d1.params.group_lists.group_list_map.len(), 2);
        let (_, auto_gl) = d1
            .params
            .group_lists
            .group_list_map
            .iter()
            .find(|(_, g)| g.params().name == "Automatique")
            .unwrap();
        assert_eq!(auto_gl.params().group_names.len(), 8);

        let (pref_id, pref_gl) = d1
            .params
            .group_lists
            .group_list_map
            .iter()
            .find(|(_, g)| g.params().name == "Trinômes")
            .unwrap();
        // Association (p1, Maths) -> Trinômes
        assert_eq!(
            d1.params
                .group_lists
                .subjects_associations
                .get(&(p1_id, maths_id)),
            Some(&pref_id)
        );
        let group_names: Vec<Option<String>> = pref_gl
            .params()
            .group_names
            .iter()
            .map(|n| n.as_ref().map(|s| s.to_string()))
            .collect();
        assert_eq!(
            group_names,
            vec![Some("G1".into()), Some("G2".into()), Some("G3".into())]
        );

        let student_id = |data: &Data, firstname: &str| {
            data.get_inner_data()
                .params
                .students
                .student_map
                .iter()
                .find(|(_, s)| s.desc.firstname == firstname)
                .map(|(id, _)| id)
                .unwrap()
        };
        let s_alice = student_id(&run1.data, "Alice");
        let s_bob = student_id(&run1.data, "Bob");
        let s_chloe = student_id(&run1.data, "Chloé");
        let s_david = student_id(&run1.data, "David");

        let placements = run1
            .data
            .get_inner_data()
            .colloscope
            .group_list(pref_id)
            .expect("expected placements");
        assert_eq!(
            placements,
            &std::collections::BTreeMap::from([
                (s_alice, 0),
                (s_bob, 0),
                (s_chloe, 1),
                (s_david, 2),
            ])
        );

        // Pass 2: Move Alice from G1 to G2 and keep Bob in G1 (idempotency + move!)
        let csv_pass2 = tmp.write_file(
            "full2.csv",
            concat!(
                "Matière;Durée;Périodicité;PrénomColleur;NomColleur;EmailColleur;TelColleur;Jour;Heure;Salle;Coût;Motif;Incompat;IncompatJour;IncompatHeure;IncompatDurée;IncompatMinLibres;ÉlèvePrénom;ÉlèveNom;Groupe\n",
                ";;;;;;;;;;;;;;;;;Alice;A;G2\n",
                ";;;;;;;;;;;;;;;;;Bob;B;G1\n",
            )
            .as_bytes(),
        );
        let run2 = run_script(
            &script,
            &[csv_pass2.to_string_lossy().into_owned()],
            run1.data.clone(),
        );
        assert!(run2.result.is_ok(), "Run 2 failed: {:?}", run2.result);
        let placements2 = run2
            .data
            .get_inner_data()
            .colloscope
            .group_list(pref_id)
            .expect("expected placements");
        assert_eq!(
            placements2,
            &std::collections::BTreeMap::from([
                (s_bob, 0),
                (s_chloe, 1),
                (s_alice, 1),
                (s_david, 2),
            ])
        );

        // Verify error guards:
        // 1. Invalid weekday cell -> ValueError
        let csv_bad_day = tmp.write_file(
            "bad_day.csv",
            concat!(
                "Matière;Durée;Périodicité;PrénomColleur;NomColleur;EmailColleur;TelColleur;Jour;Heure;Salle;Coût;Motif;Incompat;IncompatJour;IncompatHeure;IncompatDurée;IncompatMinLibres;ÉlèvePrénom;ÉlèveNom;Groupe\n",
                "Maths;;;Emmy;Noether;;;NotADay;14h00;;;;;;;;;;;\n",
            )
            .as_bytes(),
        );
        let bad_day_run = run_script(
            &script,
            &[csv_bad_day.to_string_lossy().into_owned()],
            run2.data.clone(),
        );
        assert!(
            bad_day_run
                .result
                .expect_err("invalid weekday must raise ValueError")
                .to_string()
                .contains("ValueError")
        );

        // 2. Non-whole-minute duration -> ValueError
        let csv_bad_dur = tmp.write_file(
            "bad_dur.csv",
            concat!(
                "Matière;Durée;Périodicité;PrénomColleur;NomColleur;EmailColleur;TelColleur;Jour;Heure;Salle;Coût;Motif;Incompat;IncompatJour;IncompatHeure;IncompatDurée;IncompatMinLibres;ÉlèvePrénom;ÉlèveNom;Groupe\n",
                "Maths;0:30:15;;;;;;;;;;;;;;;;;;\n",
            )
            .as_bytes(),
        );
        let bad_dur_run = run_script(
            &script,
            &[csv_bad_dur.to_string_lossy().into_owned()],
            run2.data.clone(),
        );
        assert!(
            bad_dur_run
                .result
                .expect_err("non-whole-minute duration must raise ValueError")
                .to_string()
                .contains("ValueError")
        );
    }

    // ------------------------------------------------------------------------
    // 8. E2E 6 — Ambiguity (lookup >1) & duplicate (create existing) warnings
    // ------------------------------------------------------------------------

    #[test]
    fn e2e_ambiguity_and_duplicate_warnings_return_none_without_crashing() {
        // Pre-populate document with 2 subjects differing only in case ("Maths", "maths")
        // and 1 subject "Physique".
        let populated = run_helper_python(
            concat!(
                "import collomatique as clm\n",
                "doc = clm.default_document()\n",
                "doc.subjects.add(clm.SubjectData('Maths'))\n",
                "doc.subjects.add(clm.SubjectData('maths'))\n",
                "doc.subjects.add(clm.SubjectData('Physique'))\n",
                "doc.save()\n",
            ),
            Data::new(),
        );
        assert_eq!(
            populated
                .get_inner_data()
                .params
                .subjects
                .ordered_subject_list
                .len(),
            3
        );

        let sheet = make_sheet(&[Some("Chercher"), Some("Créer")]);
        let mut plan = ImportPlan::new();

        // BeforeLoop ambiguity & duplicate (no "Ligne N : " prefix)
        let before_ambig = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: before_ambig,
                name: Some(String::from("avant_ambig")),
                base_type: BaseType::Entity(EntityType::Subject),
                fallbacks: vec![FunctionCall::LookupSubject {
                    name: ValueInput::Constant(ConstantValue::Text("MATHS".into())),
                    case_sensitive: false,
                }],
            }),
        );

        // PerRow ambiguity (with "Ligne N : " prefix) and duplicate create (no Lookup fallback)
        let row_ambig = plan.alloc_var_id();
        let c0 = col(&mut plan, 0);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: row_ambig,
                name: Some(String::from("trouvee")),
                base_type: BaseType::Entity(EntityType::Subject),
                fallbacks: vec![FunctionCall::LookupSubject {
                    name: c0,
                    case_sensitive: false,
                }],
            }),
        );
        let row_dup = plan.alloc_var_id();
        let c1 = col(&mut plan, 1);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: row_dup,
                name: Some(String::from("creee")),
                base_type: BaseType::Entity(EntityType::Subject),
                fallbacks: vec![FunctionCall::CreateSubject {
                    name: c1,
                    with_interrogation: true,
                }],
            }),
        );

        let script = generate_script(&plan, &sheet, &csv_read_params(b';', true))
            .expect("warning test script should generate");
        let tmp = TempDir::new("warnings");
        let csv_file = tmp.write_file(
            "warnings.csv",
            "Chercher;Créer\nMATHS;\n;Physique\n;Chimie\n".as_bytes(),
        );

        let outcome = run_script(
            &script,
            &[csv_file.to_string_lossy().into_owned()],
            populated,
        );
        assert!(
            outcome.result.is_ok(),
            "ambiguity/duplicate must not crash: {:?}",
            outcome.result
        );

        // BeforeLoop warning has no "Ligne" prefix
        assert!(
            outcome.stdout.lines().any(|l| {
                l.starts_with("Attention : plusieurs matières correspondent à « MATHS »")
            }),
            "expected BeforeLoop ambiguity warning, got:\n{}",
            outcome.stdout
        );
        // Line 2: ambiguity warning with "Ligne 2 : "
        assert!(
            outcome
                .stdout
                .contains("Ligne 2 : Attention : plusieurs matières"),
            "expected Line 2 ambiguity warning, got:\n{}",
            outcome.stdout
        );
        // Line 3: duplicate creation warning with "Ligne 3 : "
        assert!(
            outcome
                .stdout
                .contains("Ligne 3 : Attention : la matière « Physique » existe déjà"),
            "expected Line 3 duplicate warning, got:\n{}",
            outcome.stdout
        );

        // Only "Chimie" (line 4) was added -> total 4 subjects (no duplicate "Physique").
        let subject_names: Vec<String> = outcome
            .data
            .get_inner_data()
            .params
            .subjects
            .ordered_subject_list
            .values()
            .map(|s| s.parameters.name.clone())
            .collect();
        assert_eq!(subject_names, vec!["Maths", "maths", "Physique", "Chimie"]);
    }

    #[test]
    fn e2e_combine_to_list_flattening_constants_and_runtime_guards() {
        // Test CombineToList flattening a SplitText list + Option var + Constant + Column,
        // plus ConstantValue::Duration / Time / Weekday / empty-string extra_info (no truthiness bug!).
        let sheet = make_sheet(&[Some("ListeA"), Some("Extra")]);
        let mut plan = ImportPlan::new();

        let split_a = plan.alloc_var_id();
        let c0 = col(&mut plan, 0);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: split_a,
                name: Some(String::from("split_a")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::SplitText {
                    input: c0,
                    separator: String::from(","),
                    trim: true,
                }],
            }),
        );
        let opt_extra = plan.alloc_var_id();
        let c1 = col(&mut plan, 1);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: opt_extra,
                name: Some(String::from("opt_extra")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: c1,
                }],
            }),
        );
        let combined = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: combined,
                name: Some(String::from("toutes_matieres")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::CombineToList {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    items: vec![
                        ValueInput::Variable(split_a),
                        ValueInput::Variable(opt_extra),
                        ValueInput::Constant(ConstantValue::Text("Philosophie".into())),
                    ],
                }],
            }),
        );
        let matieres = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: matieres,
                name: Some(String::from("matieres")),
                base_type: BaseType::Entity(EntityType::Subject),
                fallbacks: vec![
                    FunctionCall::LookupSubject {
                        name: ValueInput::Variable(combined),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateSubject {
                        name: ValueInput::Variable(combined),
                        with_interrogation: true,
                    },
                ],
            }),
        );
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetSubjectDuration {
                    subject: ValueInput::Variable(matieres),
                    duration: ValueInput::Constant(ConstantValue::Duration(45)),
                },
            }),
        );

        let teacher = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: teacher,
                name: Some(String::from("prof")),
                base_type: BaseType::Entity(EntityType::Teacher),
                fallbacks: vec![FunctionCall::CreateTeacher {
                    firstname: ValueInput::Constant(ConstantValue::Text("Alan".into())),
                    surname: ValueInput::Constant(ConstantValue::Text("Turing".into())),
                }],
            }),
        );
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::AttachTeacherToSubject {
                    teacher: ValueInput::Variable(teacher),
                    subject: ValueInput::Variable(matieres),
                },
            }),
        );
        let slots = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: slots,
                name: Some(String::from("creneaux")),
                base_type: BaseType::Entity(EntityType::Slot),
                fallbacks: vec![FunctionCall::CreateSlot {
                    subject: ValueInput::Variable(matieres),
                    teacher: ValueInput::Variable(teacher),
                    weekday: ValueInput::Constant(ConstantValue::Weekday(Weekday(
                        chrono::Weekday::Fri,
                    ))),
                    start_time: ValueInput::Constant(ConstantValue::Time(
                        NaiveTime::from_hms_opt(10, 15, 0).unwrap(),
                    )),
                    default_extra_info: String::from("Initiale"),
                    default_cost: 0,
                }],
            }),
        );
        // Clearing extra_info to "" must work (not skipped by truthiness!)
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetSlotExtraInfo {
                    slot: ValueInput::Variable(slots),
                    extra_info: ValueInput::Constant(ConstantValue::Text(String::new())),
                },
            }),
        );

        let script = generate_script(&plan, &sheet, &csv_read_params(b';', true))
            .expect("script should generate");
        assert!(script.contains("import datetime"));
        assert!(!script.contains("import itertools"));
        assert!(!script.contains("import unicodedata"));

        let tmp = TempDir::new("flatten");
        let csv = tmp.write_file(
            "flat.csv",
            "ListeA;Extra\nMaths, Physique;Chimie\n".as_bytes(),
        );
        let run = run_script(&script, &[csv.to_string_lossy().into_owned()], Data::new());
        assert!(run.result.is_ok(), "{:?}", run.result);

        let data = run.data.get_inner_data();
        let names: BTreeSet<String> = data
            .params
            .subjects
            .ordered_subject_list
            .values()
            .map(|s| {
                assert_eq!(
                    s.parameters
                        .interrogation_parameters
                        .as_ref()
                        .unwrap()
                        .duration
                        .get()
                        .get(),
                    45
                );
                s.parameters.name.clone()
            })
            .collect();
        assert_eq!(
            names,
            BTreeSet::from([
                "Maths".into(),
                "Physique".into(),
                "Chimie".into(),
                "Philosophie".into(),
            ])
        );
        for (sid, _) in data.params.subjects.ordered_subject_list.iter() {
            let sub_slots: Vec<_> = data.params.slots.slots_for_subject(sid).unwrap().collect();
            assert_eq!(sub_slots.len(), 1);
            assert_eq!(
                sub_slots[0].1.extra_info, "",
                "empty string Constant must clear extra_info rather than being skipped"
            );
        }

        // Unified group lists: AddStudentToGroup works on any group list
        // regardless of the legacy `prefilled` flag on `CreateGroupList`.
        let mut unified_gl_plan = ImportPlan::new();
        let gl = unified_gl_plan.alloc_var_id();
        unified_gl_plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: gl,
                name: Some(String::from("auto_gl")),
                base_type: BaseType::Entity(EntityType::GroupList),
                fallbacks: vec![FunctionCall::CreateGroupList {
                    name: ValueInput::Constant(ConstantValue::Text("Auto".into())),
                    students_per_group_min: 2,
                    students_per_group_max: 3,
                    group_count: 4,
                    prefilled: false,
                }],
            }),
        );
        let st = unified_gl_plan.alloc_var_id();
        unified_gl_plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: st,
                name: Some(String::from("st")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![FunctionCall::CreateStudent {
                    firstname: ValueInput::Constant(ConstantValue::Text("A".into())),
                    surname: ValueInput::Constant(ConstantValue::Text("B".into())),
                }],
            }),
        );
        unified_gl_plan.push_step(
            Section::BeforeLoop,
            Step::Action(ActionStep {
                action: ActionCall::AddStudentToGroup {
                    group_list: ValueInput::Variable(gl),
                    group_name: ValueInput::Constant(ConstantValue::Text("G1".into())),
                    student: ValueInput::Variable(st),
                },
            }),
        );
        let unified_gl_script =
            generate_script(&unified_gl_plan, &sheet, &csv_read_params(b';', true))
                .expect("script should generate");
        let unified_gl_run = run_script(
            &unified_gl_script,
            &[csv.to_string_lossy().into_owned()],
            Data::new(),
        );
        assert!(
            unified_gl_run.result.is_ok(),
            "AddStudentToGroup must succeed on any unified group list: {:?}",
            unified_gl_run.result
        );
        let unified_inner = unified_gl_run.data.get_inner_data();
        let (auto_id, auto_gl) = unified_inner
            .params
            .group_lists
            .group_list_map
            .iter()
            .next()
            .expect("group list should exist");
        assert_eq!(
            auto_gl.params().group_names[0]
                .as_ref()
                .map(|s| s.to_string()),
            Some(String::from("G1"))
        );
        let (st_id, _) = unified_inner
            .params
            .students
            .student_map
            .iter()
            .next()
            .expect("student should exist");
        assert_eq!(
            unified_inner.colloscope.group_list(auto_id),
            Some(&std::collections::BTreeMap::from([(st_id, 0)]))
        );
    }

    #[test]
    fn e2e_to_cli_args_with_leading_hyphens_csv_and_calc() {
        let sheet = make_sheet(&[Some("Prénom"), Some("Nom")]);
        let mut plan = ImportPlan::new();
        let eleve = plan.alloc_var_id();
        let c0 = col(&mut plan, 0);
        let c1 = col(&mut plan, 1);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: eleve,
                name: Some(String::from("eleve")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![FunctionCall::CreateStudent {
                    firstname: c0,
                    surname: c1,
                }],
            }),
        );

        // CSV with hyphen delimiter (`-`) and a filename starting with `-`.
        let csv_params = SheetReadParams {
            source: SheetSourceParams::Csv {
                encoding: encoding_rs::UTF_8,
                delimiter: b'-',
            },
            first_row_is_header: true,
            row_selection: None,
        };
        let csv_script =
            generate_script(&plan, &sheet, &csv_params).expect("CSV hyphen script should generate");

        let tmp = TempDir::new("hyphen_cli_args");
        tmp.write_file(
            "-eleves.csv",
            "Prénom-Nom\nAlice-Martin\nBob-Durand\n".as_bytes(),
        );

        let cli_args = csv_params.to_cli_args(Path::new("-eleves.csv"), true);
        assert!(cli_args.contains(&String::from("--delimiter=-")));
        assert!(cli_args.contains(&String::from("--verbose")));
        assert!(cli_args.ends_with(&[String::from("--"), String::from("-eleves.csv")]));

        let outcome = run_script_in_dir(&csv_script, &cli_args, Data::new(), Some(tmp.path()));
        assert!(
            outcome.result.is_ok(),
            "generated script failed with hyphen delimiter and hyphen filename: {:?}\nstdout:\n{}",
            outcome.result,
            outcome.stdout,
        );
        assert!(
            outcome.stdout.contains("Importation terminée"),
            "expected verbose output from GUI CLI args, got:\n{}",
            outcome.stdout,
        );
        assert_eq!(outcome.save_count, 1);

        let students: BTreeSet<(String, String)> = outcome
            .data
            .get_inner_data()
            .params
            .students
            .student_map
            .values()
            .map(|s| (s.desc.firstname.clone(), s.desc.surname.clone()))
            .collect();
        assert_eq!(
            students,
            BTreeSet::from([
                ("Alice".into(), "Martin".into()),
                ("Bob".into(), "Durand".into()),
            ])
        );

        // Calc with sheet name `-v` (which collides with `-v/--verbose` if unguarded)
        // and hyphen-prefixed file path: argparse must pass both straight to `clm.open_sheet`
        // rather than failing with a `SystemExit` CLI parse error.
        let calc_params = SheetReadParams {
            source: SheetSourceParams::Calc {
                sheet_name: String::from("-v"),
            },
            first_row_is_header: true,
            row_selection: None,
        };
        let calc_script = generate_script(&plan, &sheet, &calc_params)
            .expect("Calc hyphen script should generate");
        std::fs::copy(
            fixture_path("eleves.xlsx"),
            tmp.path().join("-classeur.xlsx"),
        )
        .expect("copy eleves.xlsx fixture");

        let calc_args = calc_params.to_cli_args(Path::new("-classeur.xlsx"), true);
        let calc_outcome =
            run_script_in_dir(&calc_script, &calc_args, Data::new(), Some(tmp.path()));
        let err_msg = calc_outcome
            .result
            .expect_err("non-existent '-v' sheet should fail in open_sheet, not argparse")
            .to_string();
        assert!(
            !err_msg.contains("SystemExit"),
            "argparse rejected --sheet=-v or -classeur.xlsx: {err_msg}"
        );
        assert!(
            err_msg.contains("-v"),
            "expected open_sheet error mentioning sheet '-v', got: {err_msg}"
        );
    }

    // ------------------------------------------------------------------------
    // 9. E2E 7 — Anonymous side-effect-only variable steps
    // ------------------------------------------------------------------------

    #[test]
    fn e2e_anonymous_before_loop_and_multiple_anonymous_steps() {
        let sheet = make_sheet(&[Some("Prénom"), Some("Nom")]);
        let mut plan = ImportPlan::new();

        // Anonymous BeforeLoop step 1: ensure at least one period exists (LookupPeriod(1) |> CreatePeriod(10)).
        let anon_p1 = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: anon_p1,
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

        // Named step right after: fetch all periods.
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

        // Anonymous BeforeLoop step 2: single-fallback CreateSubject (no name collision!).
        let anon_maths = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: anon_maths,
                name: None,
                base_type: BaseType::Entity(EntityType::Subject),
                fallbacks: vec![
                    FunctionCall::LookupSubject {
                        name: ValueInput::Constant(ConstantValue::Text(String::from("Maths"))),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateSubject {
                        name: ValueInput::Constant(ConstantValue::Text(String::from("Maths"))),
                        with_interrogation: true,
                    },
                ],
            }),
        );

        // Named variable literally called "var" to prove anonymous steps do NOT
        // reserve user variable names in IdentifierScope.
        let var_subj = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: var_subj,
                name: Some(String::from("var")),
                base_type: BaseType::Entity(EntityType::Subject),
                fallbacks: vec![FunctionCall::LookupSubject {
                    name: ValueInput::Constant(ConstantValue::Text(String::from("Maths"))),
                    case_sensitive: false,
                }],
            }),
        );

        // PerRow: lookup/create student (named) and assign to `var` on `periodes`.
        let eleve_id = plan.alloc_var_id();
        let c0 = col(&mut plan, 0);
        let c1 = col(&mut plan, 1);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: eleve_id,
                name: Some(String::from("eleve")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![
                    FunctionCall::LookupStudent {
                        firstname: c0.clone(),
                        surname: c1.clone(),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateStudent {
                        firstname: c0,
                        surname: c1,
                    },
                ],
            }),
        );
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::AssignStudentToSubject {
                    student: ValueInput::Variable(eleve_id),
                    subject: ValueInput::Variable(var_subj),
                    period: ValueInput::Variable(periodes_id),
                    assigned: ValueInput::Constant(ConstantValue::Bool(true)),
                },
            }),
        );

        let script = generate_script(&plan, &sheet, &csv_read_params(b';', true))
            .expect("anonymous BeforeLoop plan should generate valid Python");

        // Verify anonymous step comment omits `name = `, uses `_tmp`, and `var` was not suffixed.
        assert!(
            script.contains("# Rechercher période(rang 1) puis Créer période(10 sem.)\n"),
            "expected clean comment without assignment prefix:\n{script}"
        );
        assert!(script.contains("_tmp = _lookup_period(doc, 1)"));
        assert!(script.contains("if _tmp is None:"));
        assert!(script.contains("        var = _lookup_subject("));
        assert!(!script.contains("var_2"));

        let tmp = TempDir::new("anon_before_loop");
        let csv_file = tmp.write_file("eleves.csv", "Prénom;Nom\nAlice;Durand\n".as_bytes());
        let args = vec![csv_file.to_string_lossy().into_owned()];

        // Run 1 on empty document: creates 1 period (10 weeks), Maths, Alice, and assigns Alice.
        let run1 = run_script(&script, &args, Data::new());
        assert!(
            run1.result.is_ok(),
            "Run 1 failed: {:?}\nScript:\n{script}\nStdout:\n{}",
            run1.result,
            run1.stdout
        );
        let d1 = run1.data.get_inner_data();
        assert_eq!(d1.params.periods.period_count(), 1);
        let p1 = d1.params.periods.period_ids().next().unwrap();
        assert_eq!(d1.params.weeks.weeks_for_period(p1).unwrap().count(), 10);
        assert_eq!(d1.params.subjects.ordered_subject_list.len(), 1);
        assert_eq!(d1.params.students.student_map.len(), 1);
        let s_alice = d1.params.students.student_map.iter().next().unwrap().0;
        let sub_maths = d1
            .params
            .subjects
            .ordered_subject_list
            .iter()
            .next()
            .unwrap()
            .0;
        assert_eq!(
            d1.params.assignments.students(p1, sub_maths),
            Some(&BTreeSet::from([s_alice]))
        );

        // Run 2 when a period already exists (with 6 weeks): must NOT create a second period!
        let existing_period_doc = run_helper_python(
            "import collomatique as clm\ndoc = clm.default_document()\ndoc.periods.add(6)\ndoc.save()\n",
            Data::new(),
        );
        let run2 = run_script(&script, &args, existing_period_doc);
        assert!(run2.result.is_ok(), "Run 2 failed: {:?}", run2.result);
        let d2 = run2.data.get_inner_data();
        assert_eq!(
            d2.params.periods.period_count(),
            1,
            "anonymous LookupPeriod |> CreatePeriod must not create a second period"
        );
        let p_existing = d2.params.periods.period_ids().next().unwrap();
        assert_eq!(
            d2.params
                .weeks
                .weeks_for_period(p_existing)
                .unwrap()
                .count(),
            6
        );
    }

    #[test]
    fn e2e_anonymous_per_row_cartesian_and_list_fallback() {
        let sheet = make_sheet(&[Some("Matières"), Some("Prénom"), Some("Nom")]);
        let mut plan = ImportPlan::new();

        // Anonymous BeforeLoop list fallback: AllEntities(Period) |> CreatePeriod(8).
        let anon_ensure_period = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: anon_ensure_period,
                name: None,
                base_type: BaseType::Entity(EntityType::Period),
                fallbacks: vec![
                    FunctionCall::AllEntities {
                        entity_type: EntityType::Period,
                    },
                    FunctionCall::CreatePeriod {
                        week_count: ValueInput::Constant(ConstantValue::Int(8)),
                    },
                ],
            }),
        );

        // Named PerRow list: split comma-separated subject names.
        let noms_matieres = plan.alloc_var_id();
        let c0 = col(&mut plan, 0);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: noms_matieres,
                name: Some(String::from("noms_matieres")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::SplitText {
                    input: c0,
                    separator: String::from(","),
                    trim: true,
                }],
            }),
        );

        // Anonymous PerRow Cartesian step: ensure every subject in `noms_matieres` exists
        // without storing a `[Subject]` variable.
        let anon_subjects = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: anon_subjects,
                name: None,
                base_type: BaseType::Entity(EntityType::Subject),
                fallbacks: vec![
                    FunctionCall::LookupSubject {
                        name: ValueInput::Variable(noms_matieres),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateSubject {
                        name: ValueInput::Variable(noms_matieres),
                        with_interrogation: true,
                    },
                ],
            }),
        );

        // Anonymous single-fallback PerRow scalar step with nullable column inputs.
        let anon_student = plan.alloc_var_id();
        let c1 = col(&mut plan, 1);
        let c2 = col(&mut plan, 2);
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: anon_student,
                name: None,
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![FunctionCall::CreateStudent {
                    firstname: c1,
                    surname: c2,
                }],
            }),
        );

        let script = generate_script(&plan, &sheet, &csv_read_params(b';', true))
            .expect("anonymous Cartesian plan should generate valid Python");

        // Cartesian anonymous step should loop without building a discarded result list,
        // and single-fallback anonymous step should not emit a dead `_tmp = None`.
        let per_row_part = script
            .split("for row in sheet:")
            .nth(1)
            .expect("script must contain per-row loop");
        assert!(per_row_part.contains("for _noms_matieres_item in noms_matieres:"));
        assert!(!per_row_part.contains(".append("));
        assert!(!script.contains("_tmp = None"));

        let tmp = TempDir::new("anon_cartesian");
        let csv_file = tmp.write_file(
            "items.csv",
            concat!(
                "Matières;Prénom;Nom\n",
                "Maths, Physique;Alice;Martin\n",
                "Physique, Chimie;;\n",
                ";Bob;Durand\n",
            )
            .as_bytes(),
        );
        let args = vec![csv_file.to_string_lossy().into_owned()];

        let run1 = run_script(&script, &args, Data::new());
        assert!(
            run1.result.is_ok(),
            "Run 1 failed: {:?}\nScript:\n{script}\nStdout:\n{}",
            run1.result,
            run1.stdout
        );
        let d1 = run1.data.get_inner_data();
        assert_eq!(d1.params.periods.period_count(), 1);
        let p1 = d1.params.periods.period_ids().next().unwrap();
        assert_eq!(d1.params.weeks.weeks_for_period(p1).unwrap().count(), 8);

        let subjects: BTreeSet<String> = d1
            .params
            .subjects
            .ordered_subject_list
            .values()
            .map(|s| s.parameters.name.clone())
            .collect();
        assert_eq!(
            subjects,
            BTreeSet::from(["Maths".into(), "Physique".into(), "Chimie".into()])
        );

        let students: BTreeSet<(String, String)> = d1
            .params
            .students
            .student_map
            .values()
            .map(|s| (s.desc.firstname.clone(), s.desc.surname.clone()))
            .collect();
        assert_eq!(
            students,
            BTreeSet::from([
                ("Alice".into(), "Martin".into()),
                ("Bob".into(), "Durand".into()),
            ])
        );

        // Re-running on populated doc: anonymous AllEntities |> CreatePeriod does not add a 2nd period,
        // and Cartesian LookupSubject |> CreateSubject does not duplicate subjects.
        let run2 = run_script(&script, &args, run1.data.clone());
        assert!(run2.result.is_ok(), "Run 2 failed: {:?}", run2.result);
        let d2 = run2.data.get_inner_data();
        assert_eq!(d2.params.periods.period_count(), 1);
        assert_eq!(d2.params.subjects.ordered_subject_list.len(), 3);
        assert_eq!(d2.params.students.student_map.len(), 2);
    }

    #[test]
    fn codegen_resolves_bound_plan_cols_and_rejects_unresolved() {
        let mut plan = ImportPlan::new();
        let p_first = PlanColId::new(10);
        let p_last = PlanColId::new(20);
        let v_id = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_id,
                name: Some(String::from("eleve")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![FunctionCall::CreateStudent {
                    firstname: ValueInput::required_column(p_first),
                    surname: ValueInput::required_column(p_last),
                }],
            }),
        );

        let serialized = BTreeMap::from([
            (p_first, ColumnRef::ByHeader(String::from("Prénom"))),
            (p_last, ColumnRef::ByHeader(String::from("Nom"))),
        ]);

        // Wrong delimiter in Panel 1 yields 1 headerless column -> both unresolved -> blocked.
        let wrong_delim_sheet = make_sheet(&[None]);
        plan.bind_serialized_columns(serialized.clone(), &wrong_delim_sheet);
        let err = generate_script(&plan, &wrong_delim_sheet, &csv_read_params(b';', false))
            .expect_err("unresolved columns must block codegen");
        let CodegenError::InvalidPlan(diags) = err;
        assert!(diags.iter().any(|d| d.message.contains("« Prénom »")));
        assert!(diags.iter().any(|d| d.message.contains("« Nom »")));

        // Fixing delimiter in Panel 1 produces a sheet where "Nom" is col 0 and "Prénom" is col 2.
        // `sync_columns` re-attempts both Unresolved entries and binds them cleanly.
        let reordered_sheet = make_sheet(&[Some("Nom"), Some("Classe"), Some("Prénom")]);
        plan.sync_columns(&reordered_sheet);

        // ByHeader emits row["Prénom"] and row["Nom"].
        plan.column_ref_mode = ColumnRefMode::ByHeader;
        let script_hdr = generate_script(&plan, &reordered_sheet, &csv_read_params(b';', true))
            .expect("re-resolved plan should generate in ByHeader mode");
        assert!(script_hdr.contains("row[\"Prénom\"].to_text()"));
        assert!(script_hdr.contains("row[\"Nom\"].to_text()"));

        // ByIndex emits row[2] (Prénom) and row[0] (Nom), matching physical positions!
        plan.column_ref_mode = ColumnRefMode::ByIndex;
        let script_idx = generate_script(&plan, &reordered_sheet, &csv_read_params(b';', true))
            .expect("re-resolved plan should generate in ByIndex mode");
        assert!(script_idx.contains("row[2].to_text()"));
        assert!(script_idx.contains("row[0].to_text()"));

        // Direct `bind_serialized_columns` on a partial sheet also rejects missing columns.
        let partial_sheet = make_sheet(&[Some("Prénom"), Some("Autre")]);
        plan.bind_serialized_columns(serialized, &partial_sheet);
        let err = generate_script(&plan, &partial_sheet, &csv_read_params(b';', true))
            .expect_err("partially unresolved plan must block codegen");
        let CodegenError::InvalidPlan(diags) = err;
        assert!(diags.iter().any(|d| d.message.contains("« Nom »")));
    }

    #[test]
    fn e2e_generated_script_embeds_valid_plan_and_executes_cleanly() {
        let sheet = make_sheet(&[
            Some("Prénom"),
            Some("Nom"),
            Some("E-mail"),
            Some("Colonne ignorée"),
        ]);
        let mut plan = ImportPlan::new();
        plan.column_ref_mode = ColumnRefMode::ByHeader;
        plan.transaction_label = String::from("Importation des élèves (test embarqué)");
        plan.sync_columns(&sheet);

        let cols: Vec<_> = sheet.column_ids().collect();
        let p_first = plan.ensure_sheet_col(cols[0]);
        let p_last = plan.ensure_sheet_col(cols[1]);
        let p_email = plan.ensure_sheet_col(cols[2]);

        let v_student = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_student,
                name: Some(String::from("élève")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![
                    FunctionCall::LookupStudent {
                        firstname: ValueInput::required_column(p_first),
                        surname: ValueInput::required_column(p_last),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateStudent {
                        firstname: ValueInput::required_column(p_first),
                        surname: ValueInput::required_column(p_last),
                    },
                ],
            }),
        );
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetStudentEmail {
                    student: ValueInput::Variable(v_student),
                    email: ValueInput::column(p_email),
                },
            }),
        );

        let read_params = csv_read_params(b';', true);
        let script = generate_script(&plan, &sheet, &read_params)
            .expect("valid plan should generate Python script with embedded plan");

        // Embedded block must be present and extract cleanly with zero divergence.
        assert!(script.contains(persistence::PLAN_BLOCK_START));
        assert!(script.contains(persistence::PLAN_BLOCK_END));
        assert!(!script.contains("Colonne ignorée"));

        let persistence::EmbeddedPlanStatus::Valid(loaded) =
            persistence::extract_embedded_plan(&script)
        else {
            panic!("generated script must contain a valid embedded plan");
        };
        assert!(!loaded.python_diverged);

        // Rebinding on the same sheet and regenerating produces a byte-for-byte identical script.
        let rebound = loaded.to_bound_plan(&sheet);
        let regenerated = generate_script(&rebound, &sheet, &read_params)
            .expect("rebound plan should regenerate cleanly");
        assert_eq!(regenerated, script);

        // Execute the generated script end-to-end in Python.
        let tmp = TempDir::new("embedded_plan_e2e");
        let csv_file = tmp.write_file(
            "students.csv",
            concat!(
                "Prénom;Nom;E-mail;Colonne ignorée\n",
                "Alice;Martin;alice@example.org;xyz\n",
                "Bob;Durand;bob@example.org;abc\n",
            )
            .as_bytes(),
        );
        let args = vec![csv_file.to_string_lossy().into_owned()];
        let run = run_script(&script, &args, Data::new());
        assert!(
            run.result.is_ok(),
            "Python execution failed: {:?}\nScript:\n{script}\nStdout:\n{}",
            run.result,
            run.stdout
        );

        let data = run.data.get_inner_data();
        let students: BTreeSet<(String, String, Option<String>)> = data
            .params
            .students
            .student_map
            .values()
            .map(|s| {
                (
                    s.desc.firstname.clone(),
                    s.desc.surname.clone(),
                    s.desc.email.as_ref().map(|e| e.to_string()),
                )
            })
            .collect();
        assert_eq!(
            students,
            BTreeSet::from([
                (
                    "Alice".into(),
                    "Martin".into(),
                    Some("alice@example.org".into())
                ),
                (
                    "Bob".into(),
                    "Durand".into(),
                    Some("bob@example.org".into())
                ),
            ])
        );
    }

    // ------------------------------------------------------------------------
    // Tolerated missing columns & per-usage `required` flag (Chantier 4.1)
    // ------------------------------------------------------------------------

    #[test]
    fn e2e_optional_missing_column_warns_once_and_succeeds_by_header_and_by_index() {
        let full_sheet = make_sheet(&[Some("Prénom"), Some("Nom"), Some("E-mail")]);

        for mode in [ColumnRefMode::ByHeader, ColumnRefMode::ByIndex] {
            let mut plan = ImportPlan::new();
            plan.column_ref_mode = mode;
            plan.sync_columns(&full_sheet);

            let p_first = plan.ensure_sheet_col(ColId::new(0));
            let p_last = plan.ensure_sheet_col(ColId::new(1));
            let p_email = plan.ensure_sheet_col(ColId::new(2));

            let v_student = plan.alloc_var_id();
            plan.push_step(
                Section::PerRow,
                Step::Variable(VariableStep {
                    id: v_student,
                    name: Some(String::from("eleve")),
                    base_type: BaseType::Entity(EntityType::Student),
                    fallbacks: vec![FunctionCall::CreateStudent {
                        firstname: ValueInput::required_column(p_first),
                        surname: ValueInput::required_column(p_last),
                    }],
                }),
            );
            plan.push_step(
                Section::PerRow,
                Step::Action(ActionStep {
                    action: ActionCall::SetStudentEmail {
                        student: ValueInput::Variable(v_student),
                        email: ValueInput::column(p_email),
                    },
                }),
            );

            let script = generate_script(&plan, &full_sheet, &csv_read_params(b';', true))
                .expect("plan with required + optional columns should generate");

            assert!(script.contains("# Colonnes obligatoires"));
            assert!(script.contains("# Colonnes facultatives"));
            assert!(script.contains("def _read_text(row, key):"));
            assert!(!script.contains("def _read_int(row, key):"));
            assert!(!script.contains("def _read_date(row, key):"));

            // Run against a 3-row CSV missing the 3rd column ("E-mail" / col 3).
            let tmp = TempDir::new("opt_missing");
            let csv_file = tmp.write_file(
                "students_no_email.csv",
                concat!(
                    "Prénom;Nom\n",
                    "Alice;Martin\n",
                    "Bob;Durand\n",
                    "Chloé;Bernard\n",
                )
                .as_bytes(),
            );
            let args = vec![csv_file.to_string_lossy().into_owned()];
            let outcome = run_script(&script, &args, Data::new());
            assert!(
                outcome.result.is_ok(),
                "mode={mode:?}: script should succeed with optional missing col: {:?}\nScript:\n{script}\nStdout:\n{}",
                outcome.result,
                outcome.stdout
            );
            assert_eq!(outcome.save_count, 1);

            // Single warning emitted once (NOT 3 times for 3 rows).
            let warn_lines: Vec<&str> = outcome
                .stdout
                .lines()
                .filter(|l| l.contains("Avertissement"))
                .collect();
            assert_eq!(
                warn_lines.len(),
                1,
                "mode={mode:?}: expected exactly 1 warning, got: {warn_lines:?}"
            );
            match mode {
                ColumnRefMode::ByHeader => assert!(warn_lines[0].contains("« E-mail »")),
                ColumnRefMode::ByIndex => assert!(warn_lines[0].contains("colonne n° 3")),
            }

            // All 3 students were created with email = None.
            let data = outcome.data.get_inner_data();
            let students: BTreeSet<(String, String, Option<String>)> = data
                .params
                .students
                .student_map
                .values()
                .map(|s| {
                    (
                        s.desc.firstname.clone(),
                        s.desc.surname.clone(),
                        s.desc.email.as_ref().map(|e| e.to_string()),
                    )
                })
                .collect();
            assert_eq!(
                students,
                BTreeSet::from([
                    ("Alice".into(), "Martin".into(), None),
                    ("Bob".into(), "Durand".into(), None),
                    ("Chloé".into(), "Bernard".into(), None),
                ])
            );
        }
    }

    #[test]
    fn e2e_required_missing_column_aborts_before_modifying_doc_by_header_and_by_index() {
        let full_sheet = make_sheet(&[Some("Prénom"), Some("Nom")]);

        for mode in [ColumnRefMode::ByHeader, ColumnRefMode::ByIndex] {
            let mut plan = ImportPlan::new();
            plan.column_ref_mode = mode;
            plan.sync_columns(&full_sheet);

            let p_first = plan.ensure_sheet_col(ColId::new(0));
            let p_last = plan.ensure_sheet_col(ColId::new(1));

            // Add a BeforeLoop mutation to prove required-column checks run BEFORE
            // touching the document or starting the transaction.
            let v_period = plan.alloc_var_id();
            plan.push_step(
                Section::BeforeLoop,
                Step::Variable(VariableStep {
                    id: v_period,
                    name: None,
                    base_type: BaseType::Entity(EntityType::Period),
                    fallbacks: vec![FunctionCall::CreatePeriod {
                        week_count: ValueInput::Constant(ConstantValue::Int(10)),
                    }],
                }),
            );

            let v_student = plan.alloc_var_id();
            plan.push_step(
                Section::PerRow,
                Step::Variable(VariableStep {
                    id: v_student,
                    name: Some(String::from("eleve")),
                    base_type: BaseType::Entity(EntityType::Student),
                    fallbacks: vec![FunctionCall::CreateStudent {
                        firstname: ValueInput::required_column(p_first),
                        surname: ValueInput::required_column(p_last),
                    }],
                }),
            );

            let script = generate_script(&plan, &full_sheet, &csv_read_params(b';', true))
                .expect("plan should generate");

            // Comment names the requiring step, and no optional block / _read_text helper is emitted.
            assert!(script.contains("# Exigée par : eleve"));
            assert!(!script.contains("# Colonnes facultatives"));
            assert!(!script.contains("def _read_text("));

            // Run against a CSV missing the 2nd column ("Nom" / col 2).
            let tmp = TempDir::new("req_missing");
            let csv_file = tmp.write_file("only_first.csv", "Prénom\nAlice\n".as_bytes());
            let args = vec![csv_file.to_string_lossy().into_owned()];
            let outcome = run_script(&script, &args, Data::new());

            let err = outcome
                .result
                .expect_err("missing required column must raise ValueError");
            let err_msg = format!("{err:#}");
            assert!(
                err_msg.contains("ValueError"),
                "mode={mode:?}: expected ValueError, got: {err_msg}"
            );
            match mode {
                ColumnRefMode::ByHeader => assert!(
                    err_msg.contains("« Nom »"),
                    "expected missing header in error: {err_msg}"
                ),
                ColumnRefMode::ByIndex => assert!(
                    err_msg.contains("colonne n° 2"),
                    "expected missing col index in error: {err_msg}"
                ),
            }

            // Document must remain completely untouched (save_count == 0, 0 periods, 0 students).
            assert_eq!(outcome.save_count, 0);
            let data = outcome.data.get_inner_data();
            assert_eq!(data.params.periods.period_count(), 0);
            assert!(data.params.students.student_map.is_empty());
        }
    }

    #[test]
    fn e2e_optional_unresolved_column_generates_and_runs_cleanly() {
        let p_first = PlanColId::new(1);
        let p_last = PlanColId::new(2);
        let p_opt_hdr = PlanColId::new(3);
        let p_opt_idx = PlanColId::new(4);

        let mut plan = ImportPlan::new();
        plan.column_ref_mode = ColumnRefMode::ByHeader;
        let v_student = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_student,
                name: Some(String::from("eleve")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![FunctionCall::CreateStudent {
                    firstname: ValueInput::required_column(p_first),
                    surname: ValueInput::required_column(p_last),
                }],
            }),
        );
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetStudentEmail {
                    student: ValueInput::Variable(v_student),
                    email: ValueInput::column(p_opt_hdr),
                },
            }),
        );
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetStudentTel {
                    student: ValueInput::Variable(v_student),
                    tel: ValueInput::column(p_opt_idx),
                },
            }),
        );

        // Bind onto a partial sheet lacking both "E-mail" and column index 3.
        let partial_sheet = make_sheet(&[Some("Prénom"), Some("Nom")]);
        plan.bind_serialized_columns(
            BTreeMap::from([
                (p_first, ColumnRef::ByHeader(String::from("Prénom"))),
                (p_last, ColumnRef::ByHeader(String::from("Nom"))),
                (p_opt_hdr, ColumnRef::ByHeader(String::from("E-mail"))),
                (p_opt_idx, ColumnRef::ByIndex(3)),
            ]),
            &partial_sheet,
        );

        // Non-blocking warnings only; codegen must succeed and embed the preserved ColumnRefs.
        let diags = plan.validate(&partial_sheet);
        assert_eq!(diags.len(), 2);
        assert!(
            diags
                .iter()
                .all(|d| d.severity == DiagnosticSeverity::Warning)
        );

        let script = generate_script(&plan, &partial_sheet, &csv_read_params(b';', true))
            .expect("optional unresolved columns must not block codegen");
        assert!(script.contains("_read_text(row, \"E-mail\")"));
        assert!(script.contains("_read_text(row, 3)"));

        // Embedded plan round-trip preserves both unresolved ColumnRefs!
        let persistence::EmbeddedPlanStatus::Valid(loaded) =
            persistence::extract_embedded_plan(&script)
        else {
            panic!("expected valid embedded plan");
        };
        assert_eq!(
            loaded.serialized.columns.get(&p_opt_hdr),
            Some(&ColumnRef::ByHeader(String::from("E-mail")))
        );
        assert_eq!(
            loaded.serialized.columns.get(&p_opt_idx),
            Some(&ColumnRef::ByIndex(3))
        );

        // 1. Run against the partial CSV (both optional columns absent): 2 warnings, student created.
        let tmp = TempDir::new("opt_unresolved");
        let partial_csv = tmp.write_file("partial.csv", "Prénom;Nom\nAlice;Martin\n".as_bytes());
        let run_partial = run_script(
            &script,
            &[partial_csv.to_string_lossy().into_owned()],
            Data::new(),
        );
        assert!(
            run_partial.result.is_ok(),
            "partial run failed: {:?}\nScript:\n{script}\nStdout:\n{}",
            run_partial.result,
            run_partial.stdout
        );
        assert!(run_partial.stdout.contains("« E-mail »"));
        assert!(run_partial.stdout.contains("colonne n° 4"));
        assert_eq!(
            run_partial
                .data
                .get_inner_data()
                .params
                .students
                .student_map
                .len(),
            1
        );

        // 2. Run the exact same script against a full CSV that HAS both columns: 0 warnings, fields populated!
        let full_csv = tmp.write_file(
            "full.csv",
            "Prénom;Nom;E-mail;Tel\nAlice;Martin;alice@example.org;0601020304\n".as_bytes(),
        );
        let run_full = run_script(
            &script,
            &[full_csv.to_string_lossy().into_owned()],
            Data::new(),
        );
        assert!(
            run_full.result.is_ok(),
            "full run failed: {:?}\nStdout:\n{}",
            run_full.result,
            run_full.stdout
        );
        assert!(!run_full.stdout.contains("Avertissement"));
        let student = run_full
            .data
            .get_inner_data()
            .params
            .students
            .student_map
            .values()
            .next()
            .expect("student created");
        assert_eq!(
            student.desc.email.as_ref().map(|e| e.to_string()),
            Some(String::from("alice@example.org"))
        );
        assert_eq!(
            student.desc.tel.as_ref().map(|t| t.to_string()),
            Some(String::from("0601020304"))
        );
    }

    #[test]
    fn e2e_column_optional_in_step1_and_required_in_step2_is_statically_required() {
        let sheet = make_sheet(&[Some("Nom complet")]);
        let mut plan = ImportPlan::new();
        plan.column_ref_mode = ColumnRefMode::ByHeader;
        plan.sync_columns(&sheet);
        let p_full = plan.ensure_sheet_col(ColId::new(0));

        // Step 1 uses "Nom complet" as optional (required: false).
        let v_prenom = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_prenom,
                name: Some(String::from("prenom")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::SplitFullName {
                    input: ValueInput::column(p_full),
                    part: NamePart::Firstname,
                    mode: FullNameSplitMode::UppercasePrefixSurname,
                    separator: String::from(","),
                }],
            }),
        );

        // Step 2 uses the same column as required (required: true).
        let v_nom = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_nom,
                name: Some(String::from("nom")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::SplitFullName {
                    input: ValueInput::required_column(p_full),
                    part: NamePart::Surname,
                    mode: FullNameSplitMode::UppercasePrefixSurname,
                    separator: String::from(","),
                }],
            }),
        );

        let v_student = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_student,
                name: Some(String::from("eleve")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![FunctionCall::CreateStudent {
                    firstname: ValueInput::Variable(v_prenom),
                    surname: ValueInput::Variable(v_nom),
                }],
            }),
        );

        let script = generate_script(&plan, &sheet, &csv_read_params(b';', true))
            .expect("mixed optional+required plan should generate");

        // Statically classified as required, naming ONLY step 2 (`nom`), with no optional block or `_read_text`.
        assert!(script.contains("# Colonnes obligatoires"));
        assert!(script.contains("# Exigée par : nom\n"));
        assert!(!script.contains("# Exigée par : prenom"));
        assert!(!script.contains("# Colonnes facultatives"));
        assert!(!script.contains("def _read_text("));
        assert!(script.contains("row[\"Nom complet\"].to_text()"));

        // Running against a CSV missing "Nom complet" fails with ValueError.
        let tmp = TempDir::new("mixed_req");
        let missing_csv = tmp.write_file("missing.csv", "Autre\nfoo\n".as_bytes());
        let bad_run = run_script(
            &script,
            &[missing_csv.to_string_lossy().into_owned()],
            Data::new(),
        );
        assert!(bad_run.result.is_err());
        assert_eq!(bad_run.save_count, 0);

        // Running against a CSV with "Nom complet" succeeds cleanly.
        let ok_csv = tmp.write_file("ok.csv", "Nom complet\nDUPONT Alice\n".as_bytes());
        let ok_run = run_script(
            &script,
            &[ok_csv.to_string_lossy().into_owned()],
            Data::new(),
        );
        assert!(ok_run.result.is_ok(), "ok run failed: {:?}", ok_run.result);
        assert_eq!(
            ok_run
                .data
                .get_inner_data()
                .params
                .students
                .student_map
                .len(),
            1
        );
    }

    // ------------------------------------------------------------------------
    // Internal macros E2E tests (Chantier 4.2)
    // ------------------------------------------------------------------------

    #[test]
    fn e2e_pronote_web_macro_plan_idempotent_embedded_intact_and_matches_unfolded() {
        use super::super::model::{LookupOrCreateTarget, MacroKind, MacroStep, PersonNameInput};

        // Template sheet has 4 columns including "Option 3", which will be absent from the CSV!
        let template_sheet = make_sheet(&[
            Some("Élèves"),
            Some("Option 1"),
            Some("Option 2"),
            Some("Option 3"),
        ]);

        let mut plan = ImportPlan::new();
        plan.column_ref_mode = ColumnRefMode::ByHeader;
        plan.transaction_label = String::from("Importation Pronote Web");
        plan.sync_columns(&template_sheet);

        let p_eleves = plan.ensure_sheet_col(ColId::new(0));
        let p_opt1 = plan.ensure_sheet_col(ColId::new(1));
        let p_opt2 = plan.ensure_sheet_col(ColId::new(2));
        let p_opt3 = plan.ensure_sheet_col(ColId::new(3));

        // BeforeLoop: EnsurePeriods (10 weeks)
        let v_periods = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Macro(MacroStep {
                id: v_periods,
                name: String::from("periodes"),
                kind: MacroKind::EnsurePeriods { week_count: 10 },
            }),
        );

        // PerRow[0]: LookupOrCreate Student (FullName, required column)
        let v_student = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Macro(MacroStep {
                id: v_student,
                name: String::from("eleve"),
                kind: MacroKind::LookupOrCreate {
                    target: LookupOrCreateTarget::Student {
                        name_input: PersonNameInput::FullName {
                            input: ValueInput::required_column(p_eleves),
                            mode: FullNameSplitMode::UppercasePrefixSurname,
                            separator: String::from(","),
                        },
                        case_sensitive: false,
                    },
                },
            }),
        );

        // PerRow[1]: CombineToList of Option 1, Option 2, Option 3 (all optional)
        let v_opts = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_opts,
                name: Some(String::from("noms_matieres")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::CombineToList {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    items: vec![
                        ValueInput::column(p_opt1),
                        ValueInput::column(p_opt2),
                        ValueInput::column(p_opt3),
                    ],
                }],
            }),
        );

        // PerRow[2]: LookupOrCreate Subject (Cartesian over noms_matieres -> [Matière])
        let v_subjects = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Macro(MacroStep {
                id: v_subjects,
                name: String::from("matieres"),
                kind: MacroKind::LookupOrCreate {
                    target: LookupOrCreateTarget::Subject {
                        name: ValueInput::Variable(v_opts),
                        case_sensitive: false,
                        with_interrogation: true,
                    },
                },
            }),
        );

        // PerRow[3]: AssignStudentToSubject
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::AssignStudentToSubject {
                    student: ValueInput::Variable(v_student),
                    subject: ValueInput::Variable(v_subjects),
                    period: ValueInput::Variable(v_periods),
                    assigned: ValueInput::Constant(ConstantValue::Bool(true)),
                },
            }),
        );

        let read_params = csv_read_params(b';', true);
        let macro_script = generate_script(&plan, &template_sheet, &read_params)
            .expect("macro plan should generate cleanly");

        // Required column attribution uses the original macro name (`eleve`), not internal helpers.
        assert!(
            macro_script.contains("# Exigée par : eleve\n"),
            "expected clean macro name in required column comment:\n{macro_script}"
        );
        assert!(!macro_script.contains("# Exigée par : eleve_prenom"));

        // Embedded JSON preserves the ORIGINAL unexpanded Step::Macro steps!
        let persistence::EmbeddedPlanStatus::Valid(loaded) =
            persistence::extract_embedded_plan(&macro_script)
        else {
            panic!("expected valid embedded macro plan");
        };
        assert!(!loaded.python_diverged);
        assert_eq!(loaded.serialized.plan.before_loop, plan.before_loop);
        assert_eq!(loaded.serialized.plan.per_row, plan.per_row);
        assert!(matches!(
            loaded.serialized.plan.before_loop[0],
            Step::Macro(_)
        ));
        assert!(matches!(loaded.serialized.plan.per_row[0], Step::Macro(_)));
        assert!(matches!(loaded.serialized.plan.per_row[2], Step::Macro(_)));

        // Run against a real CSV missing "Option 3".
        let tmp = TempDir::new("pronote_macros");
        let csv_file = tmp.write_file(
            "pronote.csv",
            concat!(
                "Élèves;Option 1;Option 2\n",
                "DUPONT Alice;Maths;Anglais\n",
                "DE LA TOUR Bob;Maths;Allemand\n",
                "MARTIN Chloé;Anglais;\n",
            )
            .as_bytes(),
        );
        let args = vec![csv_file.to_string_lossy().into_owned()];

        let run1 = run_script(&macro_script, &args, Data::new());
        assert!(
            run1.result.is_ok(),
            "run 1 failed: {:?}\nScript:\n{macro_script}\nStdout:\n{}",
            run1.result,
            run1.stdout
        );
        assert_eq!(run1.save_count, 1);
        assert_eq!(
            run1.stdout
                .lines()
                .filter(|l| l.contains("Avertissement"))
                .count(),
            1,
            "expected 1 warning for missing Option 3, got:\n{}",
            run1.stdout
        );

        let d1 = run1.data.get_inner_data();
        assert_eq!(d1.params.periods.period_count(), 1);
        let p1 = d1.params.periods.period_ids().next().unwrap();
        assert_eq!(d1.params.weeks.weeks_for_period(p1).unwrap().count(), 10);
        let students: BTreeSet<(String, String)> = d1
            .params
            .students
            .student_map
            .values()
            .map(|s| (s.desc.firstname.clone(), s.desc.surname.clone()))
            .collect();
        assert_eq!(
            students,
            BTreeSet::from([
                ("Alice".into(), "DUPONT".into()),
                ("Bob".into(), "DE LA TOUR".into()),
                ("Chloé".into(), "MARTIN".into()),
            ])
        );
        let subjects: BTreeSet<String> = d1
            .params
            .subjects
            .ordered_subject_list
            .iter()
            .map(|(_, s)| s.parameters.name.clone())
            .collect();
        assert_eq!(
            subjects,
            BTreeSet::from(["Maths".into(), "Anglais".into(), "Allemand".into()])
        );

        let collect_assignments = |data: &Data| -> BTreeSet<(String, String)> {
            let inner = data.get_inner_data();
            let period_id = inner.params.periods.period_ids().next().unwrap();
            let mut out = BTreeSet::new();
            for (subj_id, subj) in inner.params.subjects.ordered_subject_list.iter() {
                if let Some(stu_set) = inner.params.assignments.students(period_id, subj_id) {
                    for stu_id in stu_set {
                        let stu = inner.params.students.student_map.get(stu_id).unwrap();
                        out.insert((stu.desc.firstname.clone(), subj.parameters.name.clone()));
                    }
                }
            }
            out
        };

        let expected_assignments = BTreeSet::from([
            ("Alice".into(), "Maths".into()),
            ("Alice".into(), "Anglais".into()),
            ("Bob".into(), "Maths".into()),
            ("Bob".into(), "Allemand".into()),
            ("Chloé".into(), "Anglais".into()),
        ]);
        assert_eq!(collect_assignments(&run1.data), expected_assignments);

        // Run 2 on the resulting Data: completely idempotent!
        let run2 = run_script(&macro_script, &args, run1.data.clone());
        assert!(
            run2.result.is_ok(),
            "run 2 failed: {:?}\nStdout:\n{}",
            run2.result,
            run2.stdout
        );
        assert_eq!(run2.data.get_inner_data().params.periods.period_count(), 1);
        assert_eq!(
            run2.data.get_inner_data().params.students.student_map.len(),
            3
        );
        assert_eq!(
            run2.data
                .get_inner_data()
                .params
                .subjects
                .ordered_subject_list
                .len(),
            3
        );
        assert_eq!(collect_assignments(&run2.data), expected_assignments);

        // Unfold all macros in-place and compare Python code & E2E execution!
        let mut unfolded = plan.clone();
        assert!(unfolded.unfold_macro(Section::BeforeLoop, 0));
        assert!(unfolded.unfold_macro(Section::PerRow, 0));
        assert!(unfolded.unfold_macro(Section::PerRow, 4)); // shifted after FullName (3 steps) + CombineToList

        let unfolded_script = generate_script(&unfolded, &template_sheet, &read_params)
            .expect("unfolded plan should generate cleanly");

        // Strip embedded plan block and compare executable Python lines (everything except `# Exigée par : ...` comment).
        let python_code_lines = |script: &str| -> Vec<String> {
            script
                .split(persistence::PLAN_BLOCK_START)
                .next()
                .unwrap()
                .lines()
                .filter(|l| !l.trim_start().starts_with("# Exigée par :"))
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(
            python_code_lines(&macro_script),
            python_code_lines(&unfolded_script),
            "unfolding macros must produce identical Python code"
        );

        let run_unfolded = run_script(&unfolded_script, &args, Data::new());
        assert!(
            run_unfolded.result.is_ok(),
            "unfolded run failed: {:?}",
            run_unfolded.result
        );
        assert_eq!(run_unfolded.stdout, run1.stdout);
        assert_eq!(
            collect_assignments(&run_unfolded.data),
            expected_assignments
        );
        assert_eq!(
            run_unfolded
                .data
                .get_inner_data()
                .params
                .students
                .student_map
                .len(),
            3
        );
    }

    #[test]
    fn e2e_macro_fullname_helper_dedup_prevents_runtime_shadowing() {
        use super::super::model::{LookupOrCreateTarget, MacroKind, MacroStep, PersonNameInput};

        let sheet = make_sheet(&[Some("Élève"), Some("E-mail")]);
        let mut plan = ImportPlan::new();
        plan.column_ref_mode = ColumnRefMode::ByHeader;
        plan.sync_columns(&sheet);
        let p_eleve = plan.ensure_sheet_col(ColId::new(0));
        let p_email = plan.ensure_sheet_col(ColId::new(1));

        // User already defined a variable named `eleve_prenom` holding the email!
        let v_user_var = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_user_var,
                name: Some(String::from("eleve_prenom")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(p_email),
                }],
            }),
        );

        // FullName macro named `eleve` must allocate `eleve_prenom_2` and NOT clobber `eleve_prenom`.
        let v_student = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Macro(MacroStep {
                id: v_student,
                name: String::from("eleve"),
                kind: MacroKind::LookupOrCreate {
                    target: LookupOrCreateTarget::Student {
                        name_input: PersonNameInput::FullName {
                            input: ValueInput::column(p_eleve),
                            mode: FullNameSplitMode::UppercasePrefixSurname,
                            separator: String::from(","),
                        },
                        case_sensitive: false,
                    },
                },
            }),
        );

        // Downstream action uses BOTH `eleve` AND the user's `eleve_prenom` (email).
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetStudentEmail {
                    student: ValueInput::Variable(v_student),
                    email: ValueInput::Variable(v_user_var),
                },
            }),
        );

        let read_params = csv_read_params(b';', true);
        let script = generate_script(&plan, &sheet, &read_params)
            .expect("plan with colliding user var name should generate");

        // Since p_eleve is optional (not required), unfolding produces 100% byte-for-byte
        // identical Python body before PLAN_BLOCK_START!
        let mut unfolded = plan.clone();
        assert!(unfolded.unfold_macro(Section::PerRow, 1));
        let unfolded_script = generate_script(&unfolded, &sheet, &read_params).unwrap();
        assert_eq!(
            script.split(persistence::PLAN_BLOCK_START).next().unwrap(),
            unfolded_script
                .split(persistence::PLAN_BLOCK_START)
                .next()
                .unwrap()
        );

        let tmp = TempDir::new("macro_dedup_e2e");
        let csv_file = tmp.write_file(
            "data.csv",
            "Élève;E-mail\nDUPONT Alice;alice@example.org\n".as_bytes(),
        );
        let outcome = run_script(
            &script,
            &[csv_file.to_string_lossy().into_owned()],
            Data::new(),
        );
        assert!(
            outcome.result.is_ok(),
            "run failed: {:?}\nScript:\n{script}",
            outcome.result
        );

        let student = outcome
            .data
            .get_inner_data()
            .params
            .students
            .student_map
            .values()
            .next()
            .expect("student created");
        assert_eq!(student.desc.firstname, "Alice");
        assert_eq!(student.desc.surname, "DUPONT");
        assert_eq!(
            student.desc.email.as_ref().map(|e| e.to_string()),
            Some(String::from("alice@example.org"))
        );
    }

    #[test]
    fn e2e_macro_lookup_or_create_teacher_incompat_group_list_week_pattern() {
        use super::super::model::{LookupOrCreateTarget, MacroKind, MacroStep, PersonNameInput};

        let sheet = make_sheet(&[
            Some("Colleur"),
            Some("Matière"),
            Some("Incompat"),
            Some("Groupes"),
            Some("Motif"),
        ]);
        let mut plan = ImportPlan::new();
        plan.column_ref_mode = ColumnRefMode::ByHeader;
        plan.sync_columns(&sheet);
        let cols: Vec<PlanColId> = (0..5)
            .map(|idx| plan.ensure_sheet_col(ColId::new(idx)))
            .collect();
        let c = |idx: usize| cols[idx];

        let v_teacher = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Macro(MacroStep {
                id: v_teacher,
                name: String::from("colleur"),
                kind: MacroKind::LookupOrCreate {
                    target: LookupOrCreateTarget::Teacher {
                        name_input: PersonNameInput::FullName {
                            input: ValueInput::column(c(0)),
                            mode: FullNameSplitMode::SeparatorSurnameFirst,
                            separator: String::from(","),
                        },
                        case_sensitive: false,
                    },
                },
            }),
        );
        let v_subject = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Macro(MacroStep {
                id: v_subject,
                name: String::from("matiere"),
                kind: MacroKind::LookupOrCreate {
                    target: LookupOrCreateTarget::Subject {
                        name: ValueInput::column(c(1)),
                        case_sensitive: false,
                        with_interrogation: true,
                    },
                },
            }),
        );
        let v_incompat = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Macro(MacroStep {
                id: v_incompat,
                name: String::from("incompat"),
                kind: MacroKind::LookupOrCreate {
                    target: LookupOrCreateTarget::Incompat {
                        name: ValueInput::column(c(2)),
                        subject: ValueInput::Variable(v_subject),
                        case_sensitive: false,
                        default_minimum_free_slots: 2,
                    },
                },
            }),
        );
        let v_gl = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Macro(MacroStep {
                id: v_gl,
                name: String::from("groupes"),
                kind: MacroKind::LookupOrCreate {
                    target: LookupOrCreateTarget::GroupList {
                        name: ValueInput::column(c(3)),
                        case_sensitive: false,
                        students_per_group_min: 2,
                        students_per_group_max: 3,
                        group_count: 8,
                        prefilled: false,
                    },
                },
            }),
        );
        let v_wp = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Macro(MacroStep {
                id: v_wp,
                name: String::from("motif"),
                kind: MacroKind::LookupOrCreate {
                    target: LookupOrCreateTarget::WeekPattern {
                        name: ValueInput::column(c(4)),
                        case_sensitive: false,
                    },
                },
            }),
        );

        let script = generate_script(&plan, &sheet, &csv_read_params(b';', true))
            .expect("all-entities macro plan should generate");
        let tmp = TempDir::new("macro_entities_e2e");
        let csv_file = tmp.write_file(
            "entities.csv",
            "Colleur;Matière;Incompat;Groupes;Motif\nCURIE, Marie;Physique;DS samedi;Trinômes;Semaines paires\n".as_bytes(),
        );

        let outcome = run_script(
            &script,
            &[csv_file.to_string_lossy().into_owned()],
            Data::new(),
        );
        assert!(
            outcome.result.is_ok(),
            "run failed: {:?}\nScript:\n{script}",
            outcome.result
        );

        let inner = outcome.data.get_inner_data();
        assert_eq!(inner.params.teachers.teacher_map.len(), 1);
        let teacher = inner.params.teachers.teacher_map.values().next().unwrap();
        assert_eq!(teacher.desc.firstname, "Marie");
        assert_eq!(teacher.desc.surname, "CURIE");
        assert_eq!(inner.params.subjects.ordered_subject_list.len(), 1);
        assert_eq!(inner.params.incompats.incompat_map.len(), 1);
        assert_eq!(inner.params.group_lists.group_list_map.len(), 1);
        assert_eq!(inner.params.week_patterns.week_pattern_map.len(), 1);
    }

    #[test]
    fn e2e_ambiguous_header_fails_upfront_before_transaction_even_on_zero_row_csv() {
        use super::super::model::{LookupOrCreateTarget, MacroKind, MacroStep, PersonNameInput};

        let sheet = make_sheet(&[Some("Élève"), Some("E-mail")]);
        let mut plan = ImportPlan::new();
        plan.column_ref_mode = ColumnRefMode::ByHeader;
        plan.sync_columns(&sheet);
        let p_eleve = plan.ensure_sheet_col(ColId::new(0));
        let p_email = plan.ensure_sheet_col(ColId::new(1));

        // BeforeLoop: EnsurePeriods would create a period if doc.transaction() were entered!
        let v_periods = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Macro(MacroStep {
                id: v_periods,
                name: String::from("periodes"),
                kind: MacroKind::EnsurePeriods { week_count: 10 },
            }),
        );

        // PerRow: required "Élève" + optional "E-mail".
        let v_student = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Macro(MacroStep {
                id: v_student,
                name: String::from("eleve"),
                kind: MacroKind::LookupOrCreate {
                    target: LookupOrCreateTarget::Student {
                        name_input: PersonNameInput::FullName {
                            input: ValueInput::required_column(p_eleve),
                            mode: FullNameSplitMode::UppercasePrefixSurname,
                            separator: String::from(","),
                        },
                        case_sensitive: false,
                    },
                },
            }),
        );
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::SetStudentEmail {
                    student: ValueInput::Variable(v_student),
                    email: ValueInput::column(p_email),
                },
            }),
        );

        let script = generate_script(&plan, &sheet, &csv_read_params(b';', true))
            .expect("valid plan should generate");

        let tmp = TempDir::new("ambiguous_header_upfront");

        // 1. 0-row CSV with duplicate REQUIRED header -> fails with ValueError, 0 periods created!
        let dup_req_csv = tmp.write_file("dup_req.csv", "Élève;Élève;E-mail\n".as_bytes());
        let run_req = run_script(
            &script,
            &[dup_req_csv.to_string_lossy().into_owned()],
            Data::new(),
        );
        let err_req = format!(
            "{:#}",
            run_req
                .result
                .expect_err("duplicate required header must fail upfront")
        );
        assert!(
            err_req.contains("ValueError") && err_req.contains("ambigu"),
            "expected ValueError mentioning ambiguity, got: {err_req}"
        );
        assert_eq!(run_req.save_count, 0);
        assert_eq!(
            run_req.data.get_inner_data().params.periods.period_count(),
            0,
            "EnsurePeriods in BeforeLoop must NOT have run before upfront header check"
        );

        // 2. 0-row CSV with duplicate OPTIONAL header -> fails with ValueError, 0 periods created!
        let dup_opt_csv = tmp.write_file("dup_opt.csv", "Élève;E-mail;E-mail\n".as_bytes());
        let run_opt = run_script(
            &script,
            &[dup_opt_csv.to_string_lossy().into_owned()],
            Data::new(),
        );
        let err_opt = format!(
            "{:#}",
            run_opt
                .result
                .expect_err("duplicate optional header must fail upfront")
        );
        assert!(
            err_opt.contains("ValueError") && err_opt.contains("ambigu"),
            "expected ValueError mentioning ambiguity, got: {err_opt}"
        );
        assert_eq!(run_opt.save_count, 0);
        assert_eq!(
            run_opt.data.get_inner_data().params.periods.period_count(),
            0,
            "EnsurePeriods in BeforeLoop must NOT have run before upfront header check"
        );

        // 3. Sanity check: 0-row CSV with unique headers DOES run EnsurePeriods and saves.
        let ok_csv = tmp.write_file("ok.csv", "Élève;E-mail\n".as_bytes());
        let run_ok = run_script(
            &script,
            &[ok_csv.to_string_lossy().into_owned()],
            Data::new(),
        );
        assert!(
            run_ok.result.is_ok(),
            "unambiguous 0-row CSV should succeed: {:?}",
            run_ok.result
        );
        assert_eq!(run_ok.save_count, 1);
        assert_eq!(
            run_ok.data.get_inner_data().params.periods.period_count(),
            1
        );
    }

    #[test]
    fn emits_name_header_directive_for_builtin_discovery() {
        let sheet = make_sheet(&[Some("Élèves")]);
        let mut plan = ImportPlan::new();
        plan.transaction_label = String::from("Import Pronote Web");
        let script =
            generate_script(&plan, &sheet, &csv_read_params(b';', true)).expect("script generates");
        let lines: Vec<&str> = script.lines().collect();
        assert_eq!(lines[0], "#!/usr/bin/env python3");
        assert_eq!(lines[1], "# name: Import Pronote Web");
    }

    #[test]
    fn e2e_builtin_import_pronote_web_script() {
        let builtin = collomatique_settings::import_scripts::builtin_scripts()
            .iter()
            .find(|s| s.id == "import_pronote_web")
            .expect("import_pronote_web built-in script must be embedded");
        assert_eq!(builtin.name, "Import Pronote Web");

        let tmp = TempDir::new("builtin_pronote_web");

        // 1. Full CSV with 3 options + email (case-insensitive re-run too).
        let full_csv = tmp.write_file(
            "pronote_full.csv",
            "Élèves;Adresse E-mail;Option 1;Option 2;Option 3\n\
             DUPONT Jean;jean.dupont@example.com;Maths;Physique;Anglais\n\
             MARTIN Alice;;Maths;Informatique;\n"
                .as_bytes(),
        );
        let run1 = run_script(
            builtin.content,
            &[full_csv.to_string_lossy().into_owned()],
            Data::new(),
        );
        assert!(run1.result.is_ok(), "run1 failed: {:?}", run1.result);
        let d1 = run1.data.get_inner_data();
        assert_eq!(d1.params.periods.period_count(), 1);
        assert_eq!(d1.params.students.student_map.len(), 2);
        assert_eq!(d1.params.subjects.ordered_subject_list.len(), 4);
        assert!(
            d1.params
                .students
                .student_map
                .values()
                .any(|s| s.desc.surname == "DUPONT"
                    && s.desc.firstname == "Jean"
                    && s.desc.email.as_ref().map(|e| e.as_str())
                        == Some("jean.dupont@example.com"))
        );

        // 2. Partial CSV without Option 3 or Adresse E-mail, with different casing for existing student/subject.
        let partial_csv = tmp.write_file(
            "pronote_partial.csv",
            "Élèves;Option 1;Option 2\n\
             DUPONT jean;maths;Chimie\n"
                .as_bytes(),
        );
        let run2 = run_script(
            builtin.content,
            &[partial_csv.to_string_lossy().into_owned()],
            run1.data.clone(),
        );
        assert!(run2.result.is_ok(), "run2 failed: {:?}", run2.result);
        let d2 = run2.data.get_inner_data();
        // Existing student "DUPONT Jean" and subject "Maths" matched case-insensitively (no duplicates);
        // only "Chimie" is newly added.
        assert_eq!(d2.params.periods.period_count(), 1);
        assert_eq!(d2.params.students.student_map.len(), 2);
        assert_eq!(d2.params.subjects.ordered_subject_list.len(), 5);
    }

    #[test]
    fn e2e_create_duplicate_guard_is_case_sensitive() {
        use super::super::model::{LookupOrCreateTarget, MacroKind, MacroStep};

        let sheet = make_sheet(&[Some("Matière")]);
        let mut plan = ImportPlan::new();
        plan.column_ref_mode = ColumnRefMode::ByHeader;
        let c0 = col(&mut plan, 0);

        let v_mat = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Macro(MacroStep {
                id: v_mat,
                name: String::from("matiere"),
                kind: MacroKind::LookupOrCreate {
                    target: LookupOrCreateTarget::Subject {
                        name: c0,
                        case_sensitive: true,
                        with_interrogation: true,
                    },
                },
            }),
        );

        let script = generate_script(&plan, &sheet, &csv_read_params(b';', true))
            .expect("case-sensitive LookupOrCreate script should generate");
        let tmp = TempDir::new("create_guard_case_sensitive");
        let csv_path = tmp.write_file("subjects.csv", "Matière\nmaths\nMaths\nMaths\n".as_bytes());
        let run = run_script(
            &script,
            &[csv_path.to_string_lossy().into_owned()],
            Data::new(),
        );
        assert!(run.result.is_ok(), "script failed: {:?}", run.result);
        let names: Vec<String> = run
            .data
            .get_inner_data()
            .params
            .subjects
            .ordered_subject_list
            .iter()
            .map(|(_, s)| s.parameters.name.clone())
            .collect();
        // Both "maths" and "Maths" are created cleanly, while the duplicate "Maths" is matched without duplicating.
        assert_eq!(names, vec![String::from("maths"), String::from("Maths")]);
    }
}
