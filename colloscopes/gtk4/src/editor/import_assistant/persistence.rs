//! Pure-Rust persistence for [`ImportPlan`] embedded in generated Python scripts.
//!
//! Serializes `{ plan, columns }` directly via `serde` + `serde_json` (without
//! any format version tag) and embeds the compact JSON payload together with a
//! SHA-256 fingerprint of the preceding Python code in a delimited comment
//! block at the end of generated `.py` scripts.
//!
//! This module intentionally has zero GTK, Relm4, or Libadwaita dependencies so
//! all serialization, extraction, divergence detection, and cross-sheet
//! rebinding logic can be tested without a display server.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use collomatique_sheets::Sheet;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::model::{ColumnRef, ImportPlan, PlanColId};

/// Opening delimiter line of the embedded plan comment block.
pub const PLAN_BLOCK_START: &str = "# === COLLOMATIQUE IMPORT PLAN ===";

/// Closing delimiter line of the embedded plan comment block.
pub const PLAN_BLOCK_END: &str = "# === END COLLOMATIQUE IMPORT PLAN ===";

const HASH_PREFIX: &str = "# sha256: ";
const PAYLOAD_LINE_PREFIX: &str = "# ";
const JSON_CHUNK_CHARS: usize = 100;

/// Portable serialized form of an [`ImportPlan`] embedded in a generated script.
///
/// Only the [`PlanColId`]s actually referenced by `plan` are included in
/// `columns`, translated to portable [`ColumnRef`]s according to
/// `plan.column_ref_mode`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerializedImportPlan {
    pub plan: ImportPlan,
    pub columns: BTreeMap<PlanColId, ColumnRef>,
}

/// Result of extracting a valid embedded plan from a Python script.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedImportPlan {
    pub serialized: SerializedImportPlan,
    /// `true` when the Python code outside the embedded block no longer
    /// matches the SHA-256 fingerprint recorded when the script was generated.
    pub python_diverged: bool,
}

impl LoadedImportPlan {
    /// Clones the deserialized plan and binds its serialized column references
    /// against `sheet`, returning a ready-to-edit [`ImportPlan`].
    pub fn to_bound_plan(&self, sheet: &Sheet) -> ImportPlan {
        let mut plan = self.serialized.plan.clone();
        plan.bind_serialized_columns(self.serialized.columns.clone(), sheet);
        plan
    }
}

/// Outcome of scanning a Python script for an embedded Collomatique import plan.
#[derive(Clone, Debug, PartialEq)]
pub enum EmbeddedPlanStatus {
    /// A valid embedded plan was found and deserialized.
    Valid(LoadedImportPlan),
    /// No embedded plan marker block was found in the script.
    None,
    /// An embedded plan marker was found, but the block is truncated,
    /// malformed, or incompatible with this version of Collomatique.
    Incompatible(#[allow(dead_code)] String),
}

fn normalize_line_endings(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Canonical form of the Python body preceding the embedded plan block:
///
/// 1. All line endings (`\r\n`, stray `\r`) are normalized to `\n`.
/// 2. Trailing blank lines (empty or whitespace-only lines right before the
///    embedded block) are stripped.
///
/// Both [`append_embedded_plan`] and [`extract_embedded_plan`] hash this exact
/// canonical representation so CRLF/LF conversion or trailing blank lines
/// between the code and the comment block do not trigger false divergence.
fn normalize_python_body(python_code: &str) -> String {
    let normalized = normalize_line_endings(python_code);
    let mut lines: Vec<&str> = normalized.split('\n').collect();
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

/// Computes the lowercase 64-character hex SHA-256 fingerprint of the canonical
/// Python body.
pub fn compute_python_sha256(python_code: &str) -> String {
    let canonical = normalize_python_body(python_code);
    let digest = Sha256::digest(canonical.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn write_wrapped_json_comments(out: &mut String, json: &str) {
    let mut rest = json;
    while !rest.is_empty() {
        let mut chars_seen = 0usize;
        let mut limit_byte = rest.len();
        let mut last_non_ws_end = 0usize;

        for (byte_idx, ch) in rest.char_indices() {
            if chars_seen == JSON_CHUNK_CHARS {
                limit_byte = byte_idx;
                break;
            }
            chars_seen += 1;
            if !ch.is_whitespace() {
                last_non_ws_end = byte_idx + ch.len_utf8();
            }
        }

        // Never end a `# ...` line on trailing whitespace (external editors
        // often trim trailing spaces on save, which would silently drop spaces
        // inside JSON string literals). Break at the last non-whitespace char
        // within `JSON_CHUNK_CHARS`; only if the entire chunk is whitespace,
        // extend forward until the first non-whitespace char (compact JSON
        // always ends with a non-whitespace token like `}`).
        let split_at = if limit_byte == rest.len() {
            rest.len()
        } else if last_non_ws_end > 0 {
            last_non_ws_end
        } else {
            rest[limit_byte..]
                .char_indices()
                .find_map(|(rel_idx, ch)| {
                    (!ch.is_whitespace()).then_some(limit_byte + rel_idx + ch.len_utf8())
                })
                .unwrap_or(rest.len())
        };

        out.push_str(PAYLOAD_LINE_PREFIX);
        out.push_str(&rest[..split_at]);
        out.push('\n');
        rest = &rest[split_at..];
    }
}

/// Appends the delimited Collomatique import plan comment block (including the
/// SHA-256 fingerprint of `python_code`) to the end of `python_code`.
pub fn append_embedded_plan(
    python_code: &str,
    plan: &ImportPlan,
    columns: BTreeMap<PlanColId, ColumnRef>,
) -> Result<String, serde_json::Error> {
    let serialized = SerializedImportPlan {
        plan: plan.clone(),
        columns,
    };
    let json = serde_json::to_string(&serialized)?;
    let hash = compute_python_sha256(python_code);

    let mut out = String::with_capacity(python_code.len() + json.len() + 256);
    if !python_code.is_empty() {
        out.push_str(python_code);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.ends_with("\n\n") {
            out.push('\n');
        }
    }

    out.push_str(PLAN_BLOCK_START);
    out.push('\n');
    out.push_str(HASH_PREFIX);
    out.push_str(&hash);
    out.push('\n');
    write_wrapped_json_comments(&mut out, &json);
    out.push_str(PLAN_BLOCK_END);
    out.push('\n');

    Ok(out)
}

/// Scans `script` for an embedded Collomatique import plan comment block,
/// deserializes it without needing an open spreadsheet, and checks whether the
/// surrounding Python code has diverged from the recorded SHA-256 fingerprint.
pub fn extract_embedded_plan(script: &str) -> EmbeddedPlanStatus {
    let normalized = normalize_line_endings(script);
    let lines: Vec<&str> = normalized.split('\n').collect();

    let Some(start_idx) = lines.iter().rposition(|&line| line == PLAN_BLOCK_START) else {
        if lines.contains(&PLAN_BLOCK_END) {
            return EmbeddedPlanStatus::Incompatible(String::from(
                "Balise de fin de modèle sans balise de début.",
            ));
        }
        return EmbeddedPlanStatus::None;
    };

    let Some(rel_end) = lines[start_idx + 1..]
        .iter()
        .position(|&line| line == PLAN_BLOCK_END)
    else {
        return EmbeddedPlanStatus::Incompatible(String::from(
            "Bloc de modèle tronqué (balise de fin absente).",
        ));
    };
    let end_idx = start_idx + 1 + rel_end;

    let block_lines = &lines[start_idx + 1..end_idx];
    if block_lines.len() < 2 {
        return EmbeddedPlanStatus::Incompatible(String::from(
            "Bloc de modèle incomplet (empreinte ou données JSON absentes).",
        ));
    }

    let Some(recorded_hash_raw) = block_lines[0].strip_prefix(HASH_PREFIX) else {
        return EmbeddedPlanStatus::Incompatible(String::from(
            "En-tête d'empreinte SHA-256 absent dans le bloc de modèle.",
        ));
    };
    let recorded_hash = recorded_hash_raw.trim();
    if recorded_hash.len() != 64 || !recorded_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return EmbeddedPlanStatus::Incompatible(String::from(
            "Empreinte SHA-256 malformée dans le bloc de modèle.",
        ));
    }

    let mut json = String::new();
    for &line in &block_lines[1..] {
        if let Some(chunk) = line.strip_prefix(PAYLOAD_LINE_PREFIX) {
            json.push_str(chunk);
        } else if line == "#" {
            // Empty comment line contributes no characters.
        } else {
            return EmbeddedPlanStatus::Incompatible(String::from(
                "Ligne invalide dans le bloc JSON du modèle.",
            ));
        }
    }

    let mut serialized: SerializedImportPlan = match serde_json::from_str(&json) {
        Ok(parsed) => parsed,
        Err(err) => {
            return EmbeddedPlanStatus::Incompatible(format!(
                "Modèle JSON illisible ou incompatible : {err}"
            ));
        }
    };

    for referenced_col in serialized.plan.referenced_col_ids() {
        if !serialized.columns.contains_key(&referenced_col) {
            return EmbeddedPlanStatus::Incompatible(format!(
                "Colonne référencée (#{}) absente de la table des colonnes embarquée.",
                referenced_col.get()
            ));
        }
    }

    serialized.plan.ensure_next_id_invariants();

    let before_block = lines[..start_idx].join("\n");
    let computed_hash = compute_python_sha256(&before_block);
    let after_has_code = lines[end_idx + 1..]
        .iter()
        .any(|line| !line.trim().is_empty());
    let python_diverged = !recorded_hash.eq_ignore_ascii_case(&computed_hash) || after_has_code;

    EmbeddedPlanStatus::Valid(LoadedImportPlan {
        serialized,
        python_diverged,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{NaiveDate, NaiveTime};
    use collomatique_sheets::{ColId, Sheet};
    use collomatique_time::Weekday;

    use crate::editor::import_assistant::model::{
        ActionCall, ActionStep, BaseType, ColumnRefMode, ConstantValue, EntityType,
        FullNameSplitMode, FunctionCall, LiveColumn, NamePart, ScalarType, Section, Step,
        ValueInput, VariableStep,
    };

    fn make_sheet(headers: &[Option<&str>]) -> Sheet {
        let columns: Vec<(ColId, Option<String>)> = headers
            .iter()
            .enumerate()
            .map(|(i, h)| (ColId::new(i as u32), h.map(str::to_owned)))
            .collect();
        Sheet::new(columns, Vec::new()).expect("test sheet should construct")
    }

    fn build_rich_plan(sheet: &Sheet, mode: ColumnRefMode) -> (ImportPlan, PlanColId) {
        let mut plan = ImportPlan::new();
        plan.column_ref_mode = mode;
        plan.transaction_label =
            String::from("Importation des élèves « MP2I » — été 2026 🎓 \"quotes\"");
        plan.sync_columns(sheet);

        let cols: Vec<ColId> = sheet.column_ids().collect();
        let p_fullname = plan.ensure_sheet_col(cols[0]);
        let p_email = plan.ensure_sheet_col(cols[1]);
        let p_opt1 = plan.ensure_sheet_col(cols[2]);
        let p_opt2 = plan.ensure_sheet_col(cols[3]);
        let p_unused = plan.ensure_sheet_col(cols[4]);

        // BeforeLoop: anonymous side-effect step ensuring at least one period exists
        let v_anon_period = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: v_anon_period,
                name: None,
                base_type: BaseType::Entity(EntityType::Period),
                fallbacks: vec![
                    FunctionCall::AllEntities {
                        entity_type: EntityType::Period,
                    },
                    FunctionCall::CreatePeriod {
                        week_count: ValueInput::Constant(ConstantValue::Int(12)),
                    },
                ],
            }),
        );

        // BeforeLoop: named period variable
        let v_period = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: v_period,
                name: Some(String::from("période_1")),
                base_type: BaseType::Entity(EntityType::Period),
                fallbacks: vec![FunctionCall::LookupPeriod {
                    rank: ValueInput::Constant(ConstantValue::Int(1)),
                }],
            }),
        );

        // BeforeLoop: constants exercising Date, Time, Duration, Weekday, Float, Bool, Text
        let v_date = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: v_date,
                name: Some(String::from("date_rentrée")),
                base_type: BaseType::Scalar(ScalarType::Date),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Date),
                    input: ValueInput::Constant(ConstantValue::Date(
                        NaiveDate::from_ymd_opt(2026, 9, 1).unwrap(),
                    )),
                }],
            }),
        );
        let v_float = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: v_float,
                name: Some(String::from("coeff")),
                base_type: BaseType::Scalar(ScalarType::Float),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Float),
                    input: ValueInput::Constant(ConstantValue::Float(1.5)),
                }],
            }),
        );
        let v_incompat_subj = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: v_incompat_subj,
                name: Some(String::from("matière_ref")),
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
        let v_incompat = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Variable(VariableStep {
                id: v_incompat,
                name: Some(String::from("incompat")),
                base_type: BaseType::Entity(EntityType::Incompat),
                fallbacks: vec![FunctionCall::CreateIncompat {
                    name: ValueInput::Constant(ConstantValue::Text(String::from("DS samedi"))),
                    subject: ValueInput::Variable(v_incompat_subj),
                    default_minimum_free_slots: 2,
                }],
            }),
        );
        plan.push_step(
            Section::BeforeLoop,
            Step::Action(ActionStep {
                action: ActionCall::AddIncompatTimeSlot {
                    incompat: ValueInput::Variable(v_incompat),
                    weekday: ValueInput::Constant(ConstantValue::Weekday(Weekday(
                        chrono::Weekday::Sat,
                    ))),
                    start_time: ValueInput::Constant(ConstantValue::Time(
                        NaiveTime::from_hms_opt(8, 30, 0).unwrap(),
                    )),
                    duration: ValueInput::Constant(ConstantValue::Duration(240)),
                },
            }),
        );

        // PerRow: split full name, lookup/create student, combine options, translate, assign
        let v_surname = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_surname,
                name: Some(String::from("nom")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::SplitFullName {
                    input: ValueInput::required_column(p_fullname),
                    part: NamePart::Surname,
                    mode: FullNameSplitMode::UppercasePrefixSurname,
                    separator: String::from(","),
                }],
            }),
        );
        let v_firstname = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_firstname,
                name: Some(String::from("prénom")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::SplitFullName {
                    input: ValueInput::required_column(p_fullname),
                    part: NamePart::Firstname,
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
                name: Some(String::from("élève")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![
                    FunctionCall::LookupStudent {
                        firstname: ValueInput::Variable(v_firstname),
                        surname: ValueInput::Variable(v_surname),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateStudent {
                        firstname: ValueInput::Variable(v_firstname),
                        surname: ValueInput::Variable(v_surname),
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

        let v_opts = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_opts,
                name: Some(String::from("options_brutes")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::CombineToList {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    items: vec![ValueInput::column(p_opt1), ValueInput::column(p_opt2)],
                }],
            }),
        );
        let v_translated = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_translated,
                name: Some(String::from("options_matières")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Translate {
                    output_type: ScalarType::Text,
                    input: ValueInput::Variable(v_opts),
                    entries: vec![
                        (
                            String::from("LV1-ALL"),
                            ConstantValue::Text(String::from("Allemand « LV1 »")),
                        ),
                        (
                            String::from("LV2-ESP"),
                            ConstantValue::Text(String::from("Espagnol — LV2")),
                        ),
                    ],
                    case_sensitive: false,
                }],
            }),
        );
        let v_subj = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_subj,
                name: Some(String::from("matières")),
                base_type: BaseType::Entity(EntityType::Subject),
                fallbacks: vec![
                    FunctionCall::LookupSubject {
                        name: ValueInput::Variable(v_translated),
                        case_sensitive: false,
                    },
                    FunctionCall::CreateSubject {
                        name: ValueInput::Variable(v_translated),
                        with_interrogation: true,
                    },
                ],
            }),
        );
        plan.push_step(
            Section::PerRow,
            Step::Action(ActionStep {
                action: ActionCall::AssignStudentToSubject {
                    student: ValueInput::Variable(v_student),
                    subject: ValueInput::Variable(v_subj),
                    period: ValueInput::Variable(v_period),
                    assigned: ValueInput::Constant(ConstantValue::Bool(true)),
                },
            }),
        );

        (plan, p_unused)
    }

    #[test]
    fn round_trip_rich_plan_by_header_and_by_index() {
        let sheet = make_sheet(&[
            Some("Élève"),
            Some("E-mail"),
            Some("Option 1"),
            Some("Option 2"),
            Some("Colonne inutilisée"),
        ]);

        for mode in [ColumnRefMode::ByHeader, ColumnRefMode::ByIndex] {
            let (plan, p_unused) = build_rich_plan(&sheet, mode);
            let exported_cols = plan
                .export_columns(&sheet)
                .expect("rich plan should export columns");
            assert!(
                !exported_cols.contains_key(&p_unused),
                "unused column must not be exported"
            );

            let python_body = "#!/usr/bin/env python3\nprint(\"Bonjour\")\n";
            let script = append_embedded_plan(python_body, &plan, exported_cols.clone())
                .expect("embedding should succeed");

            // Ensure no schema version field is serialized anywhere in the block.
            assert!(!script.contains("\"version\""));
            assert!(!script.contains("\"schema_version\""));
            assert!(!script.contains("\"format_version\""));
            // Unused column header must never appear in the serialized block.
            assert!(!script.contains("Colonne inutilisée"));

            // Verify every wrapped JSON payload line stays within `# ` + JSON_CHUNK_CHARS chars.
            let start_pos = script
                .lines()
                .position(|l| l == PLAN_BLOCK_START)
                .expect("start marker present");
            let end_pos = script
                .lines()
                .position(|l| l == PLAN_BLOCK_END)
                .expect("end marker present");
            let block_lines: Vec<&str> = script.lines().collect();
            for &payload_line in &block_lines[start_pos + 2..end_pos] {
                assert!(payload_line.starts_with(PAYLOAD_LINE_PREFIX));
                assert!(
                    payload_line.chars().count() <= PAYLOAD_LINE_PREFIX.len() + JSON_CHUNK_CHARS,
                    "wrapped JSON line exceeded max width: {payload_line}"
                );
            }

            match extract_embedded_plan(&script) {
                EmbeddedPlanStatus::Valid(loaded) => {
                    assert!(!loaded.python_diverged);
                    assert_eq!(loaded.serialized.columns, exported_cols);
                    assert_eq!(loaded.serialized.plan.column_ref_mode, plan.column_ref_mode);
                    assert_eq!(
                        loaded.serialized.plan.transaction_label,
                        plan.transaction_label
                    );
                    assert_eq!(loaded.serialized.plan.before_loop, plan.before_loop);
                    assert_eq!(loaded.serialized.plan.per_row, plan.per_row);

                    // Bind back onto the same sheet and confirm fresh ID allocation never collides.
                    let mut rebound = loaded.to_bound_plan(&sheet);
                    let new_var = rebound.alloc_var_id();
                    let new_col = rebound.alloc_col_id();
                    assert!(new_var.get() > 1);
                    assert!(new_col.get() > 1);
                    assert_eq!(rebound.export_columns(&sheet), Some(exported_cols));
                }
                other => panic!("expected Valid, got {other:?}"),
            }
        }
    }

    #[test]
    fn utf8_multibyte_chars_across_wrap_boundary_never_panic_or_corrupt() {
        let sheet = make_sheet(&[Some("Élève « spécial » 🎓")]);
        let mut plan = ImportPlan::new();
        plan.sync_columns(&sheet);
        let col = plan.ensure_sheet_col(sheet.column_id_at(0).unwrap());
        let v = plan.alloc_var_id();

        // Construct strings of varying offsets so multi-byte characters (2-, 3-, 4-byte)
        // land directly on and around the 100-char chunk boundary.
        for pad in 0..16 {
            let mut p = plan.clone();
            let prefix = "a".repeat(pad);
            let label = format!("{prefix}{}", "é«œ—🎓".repeat(60));
            p.transaction_label = label.clone();
            p.push_step(
                Section::PerRow,
                Step::Variable(VariableStep {
                    id: v,
                    name: Some(String::from("texte")),
                    base_type: BaseType::Scalar(ScalarType::Text),
                    fallbacks: vec![FunctionCall::Value {
                        base_type: BaseType::Scalar(ScalarType::Text),
                        input: ValueInput::column(col),
                    }],
                }),
            );
            let cols = p.export_columns(&sheet).unwrap();
            let script = append_embedded_plan("print('ok')\n", &p, cols).unwrap();
            // Verify every wrapped JSON payload line stays within `# ` + JSON_CHUNK_CHARS chars.
            let start_pos = script
                .lines()
                .position(|l| l == PLAN_BLOCK_START)
                .expect("start marker present");
            let end_pos = script
                .lines()
                .position(|l| l == PLAN_BLOCK_END)
                .expect("end marker present");
            let block_lines: Vec<&str> = script.lines().collect();
            for &payload_line in &block_lines[start_pos + 2..end_pos] {
                assert!(payload_line.starts_with(PAYLOAD_LINE_PREFIX));
                assert!(
                    payload_line.chars().count() <= PAYLOAD_LINE_PREFIX.len() + JSON_CHUNK_CHARS,
                    "wrapped JSON line exceeded max width: {payload_line}"
                );
            }

            match extract_embedded_plan(&script) {
                EmbeddedPlanStatus::Valid(loaded) => {
                    assert!(!loaded.python_diverged);
                    assert_eq!(loaded.serialized.plan.transaction_label, label);
                }
                other => panic!("pad={pad}: expected Valid, got {other:?}"),
            }
        }
    }

    #[test]
    fn crlf_and_trailing_blank_lines_do_not_trigger_divergence() {
        let sheet = make_sheet(&[Some("Nom")]);
        let mut plan = ImportPlan::new();
        plan.sync_columns(&sheet);
        let col = plan.ensure_sheet_col(sheet.column_id_at(0).unwrap());
        let v = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v,
                name: Some(String::from("nom")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(col),
                }],
            }),
        );

        let cols = plan.export_columns(&sheet).unwrap();
        let script = append_embedded_plan("def main():\n    pass\n", &plan, cols).unwrap();

        // LF -> CRLF conversion
        let crlf_script = script.replace('\n', "\r\n");
        match extract_embedded_plan(&crlf_script) {
            EmbeddedPlanStatus::Valid(loaded) => assert!(!loaded.python_diverged),
            other => panic!("CRLF should be valid without divergence, got {other:?}"),
        }

        // LF -> stray CR conversion
        let cr_script = script.replace('\n', "\r");
        match extract_embedded_plan(&cr_script) {
            EmbeddedPlanStatus::Valid(loaded) => assert!(!loaded.python_diverged),
            other => panic!("CR should be valid without divergence, got {other:?}"),
        }

        // Trailing blank lines after PLAN_BLOCK_END
        let with_trailing_blanks = format!("{script}\n   \n\t\n");
        match extract_embedded_plan(&with_trailing_blanks) {
            EmbeddedPlanStatus::Valid(loaded) => assert!(!loaded.python_diverged),
            other => panic!("trailing blank lines should not diverge, got {other:?}"),
        }

        // Extra blank line right before PLAN_BLOCK_START
        let with_blank_before =
            script.replacen(PLAN_BLOCK_START, &format!("\n   \n{PLAN_BLOCK_START}"), 1);
        match extract_embedded_plan(&with_blank_before) {
            EmbeddedPlanStatus::Valid(loaded) => assert!(!loaded.python_diverged),
            other => panic!("blank lines before block should not diverge, got {other:?}"),
        }
    }

    #[test]
    fn detects_python_divergence_before_and_after_block() {
        let sheet = make_sheet(&[Some("Nom")]);
        let mut plan = ImportPlan::new();
        plan.sync_columns(&sheet);
        let col = plan.ensure_sheet_col(sheet.column_id_at(0).unwrap());
        let v = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v,
                name: Some(String::from("nom")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(col),
                }],
            }),
        );

        let cols = plan.export_columns(&sheet).unwrap();
        let script = append_embedded_plan("def main():\n    print('a')\n", &plan, cols).unwrap();

        // Edit Python code before the block
        let edited_before = script.replace("print('a')", "print('b')");
        match extract_embedded_plan(&edited_before) {
            EmbeddedPlanStatus::Valid(loaded) => assert!(loaded.python_diverged),
            other => panic!("edited python before block should be Valid+diverged, got {other:?}"),
        }

        // Add Python code after PLAN_BLOCK_END
        let edited_after = format!("{script}\nprint('extra')\n");
        match extract_embedded_plan(&edited_after) {
            EmbeddedPlanStatus::Valid(loaded) => assert!(loaded.python_diverged),
            other => panic!("code appended after block should be Valid+diverged, got {other:?}"),
        }
    }

    #[test]
    fn plain_handwritten_script_returns_none() {
        let script = "#!/usr/bin/env python3\nimport collomatique as clm\nprint('hello')\n";
        assert_eq!(extract_embedded_plan(script), EmbeddedPlanStatus::None);
    }

    #[test]
    fn malformed_corrupted_truncated_or_incompatible_blocks_return_incompatible() {
        let sheet = make_sheet(&[Some("Nom")]);
        let mut plan = ImportPlan::new();
        plan.sync_columns(&sheet);
        let col = plan.ensure_sheet_col(sheet.column_id_at(0).unwrap());
        let v = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v,
                name: Some(String::from("nom")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(col),
                }],
            }),
        );
        let cols = plan.export_columns(&sheet).unwrap();
        let valid_script = append_embedded_plan("print('ok')\n", &plan, cols).unwrap();
        let hash = compute_python_sha256("print('ok')\n");

        // 1. Truncated block (start without end)
        let truncated = valid_script.replace(PLAN_BLOCK_END, "");
        assert!(matches!(
            extract_embedded_plan(&truncated),
            EmbeddedPlanStatus::Incompatible(_)
        ));

        // 2. End marker without start marker
        let only_end = format!("print('ok')\n{PLAN_BLOCK_END}\n");
        assert!(matches!(
            extract_embedded_plan(&only_end),
            EmbeddedPlanStatus::Incompatible(_)
        ));

        // 3. Corrupted JSON syntax
        let bad_json = format!(
            "print('ok')\n\n{PLAN_BLOCK_START}\n# sha256: {hash}\n# {{not valid json\n{PLAN_BLOCK_END}\n"
        );
        assert!(matches!(
            extract_embedded_plan(&bad_json),
            EmbeddedPlanStatus::Incompatible(_)
        ));

        // 4. Unknown top-level field (incompatible future shape)
        let unknown_top_field = format!(
            "print('ok')\n\n{PLAN_BLOCK_START}\n# sha256: {hash}\n# {{\"plan\":{{\"column_ref_mode\":\"ByHeader\",\"transaction_label\":\"X\",\"before_loop\":[],\"per_row\":[],\"next_var_id\":1}},\"columns\":{{}},\"future_field\":42}}\n{PLAN_BLOCK_END}\n"
        );
        assert!(matches!(
            extract_embedded_plan(&unknown_top_field),
            EmbeddedPlanStatus::Incompatible(_)
        ));

        // 5. Unknown field inside ImportPlan
        let unknown_plan_field = format!(
            "print('ok')\n\n{PLAN_BLOCK_START}\n# sha256: {hash}\n# {{\"plan\":{{\"column_ref_mode\":\"ByHeader\",\"transaction_label\":\"X\",\"before_loop\":[],\"per_row\":[],\"next_var_id\":1,\"extra\":true}},\"columns\":{{}}}}\n{PLAN_BLOCK_END}\n"
        );
        assert!(matches!(
            extract_embedded_plan(&unknown_plan_field),
            EmbeddedPlanStatus::Incompatible(_)
        ));

        // 6. Missing referenced column entry in `columns`
        let missing_col_entry = format!(
            "print('ok')\n\n{PLAN_BLOCK_START}\n# sha256: {hash}\n# {{\"plan\":{{\"column_ref_mode\":\"ByHeader\",\"transaction_label\":\"X\",\"before_loop\":[],\"per_row\":[{{\"Variable\":{{\"id\":1,\"name\":\"x\",\"base_type\":{{\"Scalar\":\"Text\"}},\"fallbacks\":[{{\"Value\":{{\"base_type\":{{\"Scalar\":\"Text\"}},\"input\":{{\"Column\":{{\"id\":1,\"required\":false}}}}}}}}]}}}}],\"next_var_id\":2}},\"columns\":{{}}}}\n{PLAN_BLOCK_END}\n"
        );
        assert!(matches!(
            extract_embedded_plan(&missing_col_entry),
            EmbeddedPlanStatus::Incompatible(_)
        ));

        // 7. Missing sha256 header
        let missing_hash = format!(
            "print('ok')\n\n{PLAN_BLOCK_START}\n# {{\"plan\":{{}},\"columns\":{{}}}}\n{PLAN_BLOCK_END}\n"
        );
        assert!(matches!(
            extract_embedded_plan(&missing_hash),
            EmbeddedPlanStatus::Incompatible(_)
        ));

        // 8. Malformed sha256 header
        let bad_hash = format!(
            "print('ok')\n\n{PLAN_BLOCK_START}\n# sha256: not-a-real-sha256\n# {{\"plan\":{{}},\"columns\":{{}}}}\n{PLAN_BLOCK_END}\n"
        );
        assert!(matches!(
            extract_embedded_plan(&bad_hash),
            EmbeddedPlanStatus::Incompatible(_)
        ));

        // 9. Non-comment line inside the block
        let non_comment = format!(
            "print('ok')\n\n{PLAN_BLOCK_START}\n# sha256: {hash}\nfoo = 1\n{PLAN_BLOCK_END}\n"
        );
        assert!(matches!(
            extract_embedded_plan(&non_comment),
            EmbeddedPlanStatus::Incompatible(_)
        ));
    }

    #[test]
    fn reopening_on_different_sheet_rebinds_or_marks_unresolved() {
        let orig_sheet = make_sheet(&[
            Some("Prénom"),
            Some("Nom"),
            Some("Option"),
            Some("Remarques"),
        ]);
        let mut plan = ImportPlan::new();
        plan.column_ref_mode = ColumnRefMode::ByHeader;
        plan.sync_columns(&orig_sheet);

        let cols: Vec<ColId> = orig_sheet.column_ids().collect();
        let p_first = plan.ensure_sheet_col(cols[0]);
        let p_last = plan.ensure_sheet_col(cols[1]);
        let p_opt = plan.ensure_sheet_col(cols[2]);

        let v_student = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_student,
                name: Some(String::from("eleve")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![FunctionCall::CreateStudent {
                    firstname: ValueInput::required_column(p_first),
                    surname: ValueInput::column(p_last),
                }],
            }),
        );
        let v_opt = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_opt,
                name: Some(String::from("opt")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::Value {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    input: ValueInput::column(p_opt),
                }],
            }),
        );

        let exported = plan.export_columns(&orig_sheet).unwrap();
        let script = append_embedded_plan("pass\n", &plan, exported).unwrap();
        let EmbeddedPlanStatus::Valid(loaded) = extract_embedded_plan(&script) else {
            panic!("expected valid embedded plan");
        };

        // Target sheet:
        // - "Nom" moved to index 0 (should bind to col 0)
        // - "Prénom" renamed to "Prénom élève" (should be Unresolved::ByHeader("Prénom"))
        // - "Option" duplicated twice (should be Unresolved::ByHeader("Option"))
        let target_sheet = make_sheet(&[
            Some("Nom"),
            Some("Prénom élève"),
            Some("Option"),
            Some("Option"),
        ]);
        let bound = loaded.to_bound_plan(&target_sheet);
        let target_cols: Vec<ColId> = target_sheet.column_ids().collect();

        assert_eq!(
            bound.live_column(p_last),
            Some(&LiveColumn::Bound(target_cols[0]))
        );
        assert_eq!(
            bound.live_column(p_first),
            Some(&LiveColumn::Unresolved(ColumnRef::ByHeader(String::from(
                "Prénom"
            ))))
        );
        assert_eq!(
            bound.live_column(p_opt),
            Some(&LiveColumn::Unresolved(ColumnRef::ByHeader(String::from(
                "Option"
            ))))
        );

        // Now test ByIndex reopening on a narrower sheet: index 0 binds, index 2 becomes Unresolved.
        let mut idx_plan = ImportPlan::new();
        idx_plan.column_ref_mode = ColumnRefMode::ByIndex;
        idx_plan.sync_columns(&orig_sheet);
        let i0 = idx_plan.ensure_sheet_col(cols[0]);
        let i2 = idx_plan.ensure_sheet_col(cols[2]);
        let v = idx_plan.alloc_var_id();
        idx_plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v,
                name: Some(String::from("s")),
                base_type: BaseType::Entity(EntityType::Student),
                fallbacks: vec![FunctionCall::CreateStudent {
                    firstname: ValueInput::column(i0),
                    surname: ValueInput::column(i2),
                }],
            }),
        );
        let idx_exported = idx_plan.export_columns(&orig_sheet).unwrap();
        let idx_script = append_embedded_plan("pass\n", &idx_plan, idx_exported).unwrap();
        let EmbeddedPlanStatus::Valid(idx_loaded) = extract_embedded_plan(&idx_script) else {
            panic!("expected valid embedded index plan");
        };

        let narrow_sheet = make_sheet(&[Some("Col A"), Some("Col B")]);
        let narrow_bound = idx_loaded.to_bound_plan(&narrow_sheet);
        assert_eq!(
            narrow_bound.live_column(i0),
            Some(&LiveColumn::Bound(narrow_sheet.column_id_at(0).unwrap()))
        );
        assert_eq!(
            narrow_bound.live_column(i2),
            Some(&LiveColumn::Unresolved(ColumnRef::ByIndex(2)))
        );
    }

    #[test]
    fn deserialization_sanitizes_next_ids() {
        // Hand-crafted JSON with next_var_id = 0 while VarId(5) exists;
        // next_col_id is skipped so serde defaults it to 1 and ensure_next_id_invariants bumps it.
        let hash = compute_python_sha256("pass\n");
        let script = format!(
            "pass\n\n{PLAN_BLOCK_START}\n# sha256: {hash}\n# {{\"plan\":{{\"column_ref_mode\":\"ByIndex\",\"transaction_label\":\"T\",\"before_loop\":[],\"per_row\":[{{\"Variable\":{{\"id\":5,\"name\":\"v\",\"base_type\":{{\"Scalar\":\"Text\"}},\"fallbacks\":[{{\"Value\":{{\"base_type\":{{\"Scalar\":\"Text\"}},\"input\":{{\"Column\":{{\"id\":7}}}}}}}}]}}}}],\"next_var_id\":0}},\"columns\":{{\"7\":{{\"ByIndex\":0}}}}}}\n{PLAN_BLOCK_END}\n"
        );
        let EmbeddedPlanStatus::Valid(mut loaded) = extract_embedded_plan(&script) else {
            panic!("expected valid plan");
        };
        assert!(!loaded.python_diverged);
        // Omitted `required` field defaults to `false` via `#[serde(default)]`.
        assert_eq!(
            loaded.serialized.plan.per_row[0].inputs()[0].0,
            &ValueInput::column(PlanColId::new(7))
        );
        assert_eq!(loaded.serialized.plan.alloc_var_id().get(), 6);
        assert_eq!(loaded.serialized.plan.alloc_col_id().get(), 8);
    }

    #[test]
    fn wrapped_json_lines_have_no_trailing_whitespace_and_survive_trimming() {
        // Construct a plan with spaces landing across the 100-char wrap
        // boundary so a naive split would leave trailing spaces on `# ...` lines.
        let mut plan = ImportPlan::new();
        plan.transaction_label = "A ".repeat(140);
        let script = append_embedded_plan("pass\n", &plan, BTreeMap::new()).unwrap();

        let mut in_block = false;
        for line in script.lines() {
            if line == PLAN_BLOCK_START {
                in_block = true;
                continue;
            }
            if line == PLAN_BLOCK_END {
                break;
            }
            if in_block {
                assert!(
                    !line.ends_with(char::is_whitespace),
                    "comment line must not end with trailing whitespace: {line:?}"
                );
            }
        }

        // Simulate an external editor that strips trailing whitespace from every line.
        let stripped: String = script
            .lines()
            .map(|l| l.trim_end())
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let EmbeddedPlanStatus::Valid(loaded) = extract_embedded_plan(&stripped) else {
            panic!("expected valid plan after trimming trailing whitespace");
        };
        assert!(!loaded.python_diverged);
        assert_eq!(loaded.serialized.plan.transaction_label, "A ".repeat(140));
    }

    #[test]
    fn round_trip_pronote_web_plan_and_all_macro_variants_survive_intact() {
        use crate::editor::import_assistant::model::{
            LookupOrCreateTarget, MacroKind, MacroStep, PersonNameInput,
        };

        let sheet = make_sheet(&[
            Some("Élèves"),
            Some("Option 1"),
            Some("Option 2"),
            Some("Colleur Prénom"),
            Some("Colleur Nom"),
            Some("Incompat"),
            Some("Groupes"),
            Some("Motif"),
            Some("Inutilisée"),
        ]);

        let mut plan = ImportPlan::new();
        plan.column_ref_mode = ColumnRefMode::ByHeader;
        plan.transaction_label = String::from("Importation Pronote Web (macros)");
        plan.sync_columns(&sheet);

        let cols: Vec<ColId> = sheet.column_ids().collect();
        let p_eleves = plan.ensure_sheet_col(cols[0]);
        let p_opt1 = plan.ensure_sheet_col(cols[1]);
        let p_opt2 = plan.ensure_sheet_col(cols[2]);
        let p_t_first = plan.ensure_sheet_col(cols[3]);
        let p_t_last = plan.ensure_sheet_col(cols[4]);
        let p_incompat = plan.ensure_sheet_col(cols[5]);
        let p_groups = plan.ensure_sheet_col(cols[6]);
        let p_wp = plan.ensure_sheet_col(cols[7]);
        let p_unused = plan.ensure_sheet_col(cols[8]);

        // BeforeLoop: EnsurePeriods
        let v_periods = plan.alloc_var_id();
        plan.push_step(
            Section::BeforeLoop,
            Step::Macro(MacroStep {
                id: v_periods,
                name: String::from("periodes"),
                kind: MacroKind::EnsurePeriods { week_count: 10 },
            }),
        );

        // PerRow: Student FullName + CombineToList + Subject + Assign + Teacher TwoInputs + Incompat + GroupList + WeekPattern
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
        let v_opts = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Variable(VariableStep {
                id: v_opts,
                name: Some(String::from("noms_matieres")),
                base_type: BaseType::Scalar(ScalarType::Text),
                fallbacks: vec![FunctionCall::CombineToList {
                    base_type: BaseType::Scalar(ScalarType::Text),
                    items: vec![ValueInput::column(p_opt1), ValueInput::column(p_opt2)],
                }],
            }),
        );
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
        let v_teacher = plan.alloc_var_id();
        plan.push_step(
            Section::PerRow,
            Step::Macro(MacroStep {
                id: v_teacher,
                name: String::from("colleur"),
                kind: MacroKind::LookupOrCreate {
                    target: LookupOrCreateTarget::Teacher {
                        name_input: PersonNameInput::TwoInputs {
                            firstname: ValueInput::column(p_t_first),
                            surname: ValueInput::column(p_t_last),
                        },
                        case_sensitive: true,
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
                        name: ValueInput::column(p_incompat),
                        subject: ValueInput::Variable(v_subjects),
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
                        name: ValueInput::column(p_groups),
                        case_sensitive: false,
                        students_per_group_min: 2,
                        students_per_group_max: 3,
                        group_count: 16,
                        prefilled: true,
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
                        name: ValueInput::column(p_wp),
                        case_sensitive: false,
                    },
                },
            }),
        );

        let exported_cols = plan
            .export_columns(&sheet)
            .expect("valid macro plan export");
        assert!(exported_cols.contains_key(&p_eleves));
        assert!(exported_cols.contains_key(&p_t_first));
        assert!(exported_cols.contains_key(&p_wp));
        assert!(!exported_cols.contains_key(&p_unused));

        let script = append_embedded_plan("def main():\n    pass\n", &plan, exported_cols.clone())
            .expect("embedding macro plan should succeed");
        let EmbeddedPlanStatus::Valid(mut loaded) = extract_embedded_plan(&script) else {
            panic!("expected Valid embedded macro plan");
        };
        assert!(!loaded.python_diverged);
        assert_eq!(loaded.serialized.columns, exported_cols);
        assert_eq!(loaded.serialized.plan.before_loop, plan.before_loop);
        assert_eq!(loaded.serialized.plan.per_row, plan.per_row);
        assert!(matches!(
            loaded.serialized.plan.before_loop[0],
            Step::Macro(_)
        ));
        assert!(matches!(loaded.serialized.plan.per_row[0], Step::Macro(_)));

        // Next VarId allocated after reload is strictly greater than all macro VarIds.
        let fresh_var = loaded.serialized.plan.alloc_var_id();
        assert!(fresh_var.get() > v_wp.get());

        // Unknown field inside a MacroStep is rejected by #[serde(deny_unknown_fields)].
        let hash = compute_python_sha256("pass\n");
        let bad_macro_json = format!(
            "pass\n\n{PLAN_BLOCK_START}\n# sha256: {hash}\n# {{\"plan\":{{\"column_ref_mode\":\"ByHeader\",\"transaction_label\":\"T\",\"before_loop\":[{{\"Macro\":{{\"id\":1,\"name\":\"p\",\"kind\":{{\"EnsurePeriods\":{{\"week_count\":10}}}},\"unknown\":1}}}}],\"per_row\":[],\"next_var_id\":2}},\"columns\":{{}}}}\n{PLAN_BLOCK_END}\n"
        );
        assert!(matches!(
            extract_embedded_plan(&bad_macro_json),
            EmbeddedPlanStatus::Incompatible(_)
        ));
    }

    #[test]
    fn unknown_field_on_value_input_column_returns_incompatible() {
        let hash = compute_python_sha256("pass\n");
        let bad_col_input_json = format!(
            "pass\n\n{PLAN_BLOCK_START}\n# sha256: {hash}\n# {{\"plan\":{{\"column_ref_mode\":\"ByHeader\",\"transaction_label\":\"T\",\"before_loop\":[],\"per_row\":[{{\"Variable\":{{\"id\":1,\"name\":\"x\",\"base_type\":{{\"Scalar\":\"Text\"}},\"fallbacks\":[{{\"Value\":{{\"base_type\":{{\"Scalar\":\"Text\"}},\"input\":{{\"Column\":{{\"id\":1,\"required\":false,\"future_field\":1}}}}}}}}]}}}}],\"next_var_id\":2}},\"columns\":{{\"1\":{{\"ByHeader\":\"Nom\"}}}}}}\n{PLAN_BLOCK_END}\n"
        );
        assert!(matches!(
            extract_embedded_plan(&bad_col_input_json),
            EmbeddedPlanStatus::Incompatible(_)
        ));
    }

    #[test]
    fn all_builtin_scripts_have_valid_non_diverged_embedded_plans() {
        let builtins = collomatique_settings::import_scripts::builtin_scripts();
        assert!(
            !builtins.is_empty(),
            "expected at least one built-in import script in scripts/builtin/"
        );
        for script in builtins {
            assert!(
                !script.name.trim().is_empty(),
                "built-in script `{}` has an empty display name",
                script.id
            );
            assert_ne!(
                script.name, script.id,
                "built-in script `{}` is missing a `# name: ...` header directive",
                script.id
            );
            match extract_embedded_plan(script.content) {
                EmbeddedPlanStatus::Valid(loaded) => {
                    assert!(
                        !loaded.python_diverged,
                        "built-in script `{}` has a diverged SHA-256 fingerprint",
                        script.id
                    );
                }
                EmbeddedPlanStatus::None => {
                    panic!(
                        "built-in script `{}` has no embedded Collomatique import plan",
                        script.id
                    );
                }
                EmbeddedPlanStatus::Incompatible(err) => {
                    panic!(
                        "built-in script `{}` has an incompatible embedded plan: {err}",
                        script.id
                    );
                }
            }
        }
    }
}
