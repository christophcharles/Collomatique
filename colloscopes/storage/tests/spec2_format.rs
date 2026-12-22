//! Spec-2 format tests
//!
//! These tests exercise the spec-2 pipeline against hand-written
//! documents: the complete example of the spec (§6), the entry-level
//! validity rules, the derived-key-set completion, and the placement
//! errors of the sparse colloscope encoding.

use collomatique_state_colloscopes::ids::Id;
use collomatique_storage::*;

fn document(entries: &[String]) -> String {
    format!(
        r#"{{
    "header": {{
        "file_type": "Collomatique",
        "produced_with_version": "0.1.0-alpha.0.99",
        "file_content": "Colloscope"
    }},
    "entries": [{}]
}}"#,
        entries.join(",\n")
    )
}

fn entry_at_version(version: u32, content: &str) -> String {
    entry_at(version, true, content)
}

fn entry_at(version: u32, needed_entry: bool, content: &str) -> String {
    format!(
        r#"{{ "minimum_spec_version": {}, "needed_entry": {}, "content": {} }}"#,
        version, needed_entry, content
    )
}

/// An entry for a block introduced by spec 2, which is all of them but
/// `SubjectWeekPatterns`, `DisplayConfig`, `IncompatLevels`,
/// `IncompatOverrides`, `ExportSettings` and `UnifiedGroupLists`
fn entry(content: &str) -> String {
    entry_at_version(2, content)
}

/// Runs the in-memory invariant gate on a decoded document
///
/// The decoder returns a raw [InnerData](collomatique_state_colloscopes::InnerData)
/// and diagnoses every constraint of the file format itself, so this is
/// expected to always succeed — holding it to that is exactly why the
/// tests below call it.
fn gate(inner: collomatique_state_colloscopes::InnerData) -> collomatique_state_colloscopes::Data {
    collomatique_state_colloscopes::Data::from_inner_data(inner)
        .expect("decoded documents must pass the invariant gate")
}

fn expect_decode_error(content: &str) -> DecodeError {
    let error = deserialize_data(content).expect_err("Document should be rejected");
    let DeserializationError::Decode(decode_error) = error else {
        panic!("The error should be in the decode process, got {error:?}");
    };
    decode_error
}

const SETTINGS_BLOCK: &str = r#"{ "Settings": {
    "global": {
        "interrogations_per_week_min": null,
        "interrogations_per_week_max": { "soft": true, "value": 3 },
        "max_interrogations_per_day": null
    },
    "students": []
} }"#;

/// A minimal scheduling setup: one period of two weeks (ids 20 and 21),
/// one subject with interrogations, one teacher, one slot (id 7)
///
/// The second week's `interrogations` flag and the slot's week pattern
/// (excluding week 21 when enabled) are the two knobs that make weeks
/// inactive for the colloscope placement tests.
fn scheduling_entries(week1_interrogations: bool, with_pattern: bool) -> Vec<String> {
    let mut entries = vec![
        entry(&format!(
            r#"{{ "GeneralPlanning": {{
                "first_week": null,
                "periods": [
                    {{ "id": 1, "weeks": [
                        {{ "id": 20, "interrogations": true, "annotation": null }},
                        {{ "id": 21, "interrogations": {week1_interrogations}, "annotation": null }}
                    ] }}
                ]
            }} }}"#
        )),
        entry(
            r#"{ "Subjects": [
                {
                    "id": 2,
                    "name": "Mathématiques",
                    "interrogation_parameters": {
                        "students_per_group": { "min": 1, "max": 2 },
                        "groups_per_interrogation": { "min": 1, "max": 1 },
                        "duration_minutes": 60,
                        "take_duration_into_account": true,
                        "periodicity": { "ExactlyPeriodic": { "periodicity_in_weeks": 2 } }
                    },
                    "excluded_periods": []
                }
            ] }"#,
        ),
        entry(
            r#"{ "Teachers": [
                { "id": 3, "surname": "Rogue", "firstname": "Severus", "tel": null, "email": null, "subjects": [2] }
            ] }"#,
        ),
    ];
    if with_pattern {
        entries.push(entry(
            r#"{ "WeekPatterns": [ { "id": 6, "name": "Quinzaine", "excluded_weeks": [21] } ] }"#,
        ));
    }
    let week_pattern_id = if with_pattern { "6" } else { "null" };
    entries.push(entry(&format!(
        r#"{{ "Slots": [
            {{ "subject_id": 2, "slots": [
                {{ "id": 7, "teacher_id": 3, "start": {{ "day": "monday", "time": "14:00" }}, "extra_info": "", "week_pattern_id": {week_pattern_id}, "cost": 0 }}
            ] }}
        ] }}"#
    )));
    entries
}

fn scheduling_document(week1_interrogations: bool, with_pattern: bool, colloscope: &str) -> String {
    let mut entries = scheduling_entries(week1_interrogations, with_pattern);
    entries.push(entry(colloscope));
    document(&entries)
}

#[test]
fn blank_data_serializes_to_zero_blocks() {
    // Every block of a blank document is in default state, so the
    // canonical form omits them all. In particular this pins the
    // equivalence of the in-memory defaults and the frozen format
    // defaults for the blocks with non-trivial ones (Balancing,
    // DisplayConfig, ExportSettings).
    let data = collomatique_state_colloscopes::Data::new();

    let content = serialize_data(data.get_inner_data()).expect("Data should be writable");
    let value: serde_json::Value =
        serde_json::from_str(&content).expect("Serialized data should be valid JSON");
    assert_eq!(value["entries"], serde_json::json!([]));

    let (decoded, caveats) = deserialize_data(&content).expect("Blank document should decode");
    assert_eq!(gate(decoded), data);
    assert!(caveats.is_empty());
}

/// The complete example of the spec (§6), verbatim
const SPEC_COMPLETE_EXAMPLE: &str = r#"{
  "header": {
    "file_type": "Collomatique",
    "produced_with_version": "0.1.0-alpha.0.99",
    "file_content": "Colloscope"
  },
  "entries": [
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "GeneralPlanning": {
          "first_week": "2026-08-31",
          "periods": [
            {
              "id": 1,
              "weeks": [
                { "id": 9, "interrogations": true, "annotation": "Rentrée" },
                { "id": 10, "interrogations": true, "annotation": null }
              ]
            }
          ]
        }
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "Subjects": [
          {
            "id": 2,
            "name": "Mathématiques",
            "interrogation_parameters": {
              "students_per_group": { "min": 1, "max": 2 },
              "groups_per_interrogation": { "min": 1, "max": 1 },
              "duration_minutes": 60,
              "take_duration_into_account": true,
              "periodicity": { "ExactlyPeriodic": { "periodicity_in_weeks": 2 } }
            },
            "excluded_periods": []
          }
        ]
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "Teachers": [
          {
            "id": 3,
            "surname": "Rogue",
            "firstname": "Severus",
            "tel": null,
            "email": "rogue@poudlard.fr",
            "subjects": [2]
          }
        ]
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "Students": [
          {
            "id": 4,
            "surname": "Potter",
            "firstname": "Harry",
            "tel": "0601020304",
            "email": null,
            "excluded_periods": []
          },
          {
            "id": 5,
            "surname": "Granger",
            "firstname": "Hermione",
            "tel": null,
            "email": "hermione@poudlard.fr",
            "excluded_periods": []
          }
        ]
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "Assignments": [
          { "period_id": 1, "subject_id": 2, "students": [4, 5] }
        ]
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "WeekPatterns": [
          { "id": 6, "name": "Toutes les semaines", "excluded_weeks": [] }
        ]
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "Slots": [
          {
            "subject_id": 2,
            "slots": [
              {
                "id": 7,
                "teacher_id": 3,
                "start": { "day": "monday", "time": "14:00" },
                "extra_info": "Salle 101",
                "week_pattern_id": 6,
                "cost": 0
              }
            ]
          }
        ]
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "GroupListAssociations": [
          { "period_id": 1, "subject_id": 2, "group_list_id": 8 }
        ]
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "Settings": {
          "global": {
            "interrogations_per_week_min": null,
            "interrogations_per_week_max": { "soft": true, "value": 3 },
            "max_interrogations_per_day": null
          },
          "students": []
        }
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "Colloscope": {
          "interrogations": [
            { "slot_id": 7, "week_id": 9, "assigned_groups": [0] }
          ],
          "group_lists": [
            {
              "group_list_id": 8,
              "students": [
                { "student_id": 4, "group": 0 },
                { "student_id": 5, "group": 0 }
              ]
            }
          ]
        }
      }
    },
    {
      "minimum_spec_version": 3,
      "needed_entry": true,
      "content": {
        "UnifiedGroupLists": [
          {
            "id": 8,
            "name": "Groupes de maths",
            "students_per_group": { "min": 1, "max": 2 },
            "group_names": ["Groupe 1", null]
          }
        ]
      }
    }
  ]
}"#;

#[test]
fn spec_complete_example_decodes_and_reserializes_identically() {
    let (inner, caveats) =
        deserialize_data(SPEC_COMPLETE_EXAMPLE).expect("The spec §6 example should decode");
    assert!(caveats.is_empty());
    let data = gate(inner);

    // The example is in canonical form, so re-serializing must produce
    // the same document. The comparison is on JSON values (the doc
    // displays records more compactly than our pretty-printer does);
    // byte determinism itself is pinned just below and by
    // `populated_round_trip::reserialize_is_stable`.
    let reserialized =
        serialize_data(data.get_inner_data()).expect("The example should be writable");
    let mut expected: serde_json::Value = serde_json::from_str(SPEC_COMPLETE_EXAMPLE).unwrap();
    // One header field cannot match the document above: the writer stamps
    // `produced_with_version` with the version building it, while the spec text
    // shows the version it was written against. That string is the package
    // version, not a format decision, so a version bump must not edit a
    // document quoted verbatim from the spec — the same reasoning as
    // `populated_round_trip::mask_version`. Expect the current version rather
    // than masking the field, so the stamp itself stays under the comparison.
    expected["header"]["produced_with_version"] =
        collomatique_settings::current_version().to_string().into();
    let actual: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    assert_eq!(actual, expected);

    // Byte stability of the writer's own output
    let (decoded_again, _caveats) =
        deserialize_data(&reserialized).expect("Reserialized document should decode");
    let decoded_again = gate(decoded_again);
    assert_eq!(decoded_again, data);
    assert_eq!(
        serialize_data(decoded_again.get_inner_data()).expect("The example should be writable"),
        reserialized
    );
}

#[test]
fn known_block_with_bad_payload_fails_with_serde_detail() {
    let content = document(&[entry(r#"{ "Teachers": [ { "id": 4 } ] }"#)]);

    let error = expect_decode_error(&content);
    let DecodeError::IllformedBlock { block, detail } = error else {
        panic!("The error should be IllformedBlock, got {error:?}");
    };
    assert_eq!(block, "Teachers");
    assert!(
        detail.contains("missing field"),
        "The serde diagnostics should be surfaced, got {detail:?}"
    );
}

#[test]
fn subject_with_inverted_range_is_rejected() {
    // An empty (min > max) range in a file must be a hard decode error, never
    // silently repaired: `format::scalars::Range` rejects `min > max` at the
    // serde layer, which is what makes the in-memory `NonEmptyRangeInclusive`
    // non-empty by construction. This pins that contract at the document level.
    let content = document(&[entry(
        r#"{ "Subjects": [
                {
                    "id": 2,
                    "name": "Mathématiques",
                    "interrogation_parameters": {
                        "students_per_group": { "min": 3, "max": 2 },
                        "groups_per_interrogation": { "min": 1, "max": 1 },
                        "duration_minutes": 60,
                        "take_duration_into_account": true,
                        "periodicity": { "ExactlyPeriodic": { "periodicity_in_weeks": 2 } }
                    },
                    "excluded_periods": []
                }
            ] }"#,
    )]);

    let error = expect_decode_error(&content);
    let DecodeError::IllformedBlock { block, detail } = error else {
        panic!("The error should be IllformedBlock, got {error:?}");
    };
    assert_eq!(block, "Subjects");
    assert!(
        detail.contains("invalid range"),
        "The serde diagnostics should surface the inverted range, got {detail:?}"
    );
}

#[test]
fn duplicated_block_is_rejected() {
    let content = document(&[entry(SETTINGS_BLOCK), entry(SETTINGS_BLOCK)]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::DuplicatedBlock("Settings")
    );
}

#[test]
fn entry_content_must_be_an_object_with_exactly_one_key() {
    let two_keys = document(&[entry(
        r#"{
            "Colloscope": { "interrogations": [], "group_lists": [] },
            "Balancing": {
                "global": {
                    "teacher_rotation": { "soft": true },
                    "slot_rotation": { "soft": true },
                    "avoid_twice_in_a_row": { "soft": false },
                    "year_teacher_rotation": false,
                    "period_teacher_rotation": false
                },
                "subjects": []
            }
        }"#,
    )]);
    assert_eq!(
        expect_decode_error(&two_keys),
        DecodeError::MalformedEntryContent
    );

    let not_an_object = document(&[entry("42")]);
    assert_eq!(
        expect_decode_error(&not_an_object),
        DecodeError::MalformedEntryContent
    );
}

#[test]
fn known_block_with_non_canonical_envelope_values_is_rejected() {
    let wrong_spec = document(&[format!(
        r#"{{ "minimum_spec_version": 3, "needed_entry": true, "content": {} }}"#,
        SETTINGS_BLOCK
    )]);
    assert_eq!(
        expect_decode_error(&wrong_spec),
        DecodeError::MismatchedSpecRequirementInEntry("Settings")
    );

    let not_needed = document(&[format!(
        r#"{{ "minimum_spec_version": 2, "needed_entry": false, "content": {} }}"#,
        SETTINGS_BLOCK
    )]);
    assert_eq!(
        expect_decode_error(&not_needed),
        DecodeError::MismatchedSpecRequirementInEntry("Settings")
    );

    // The canonical spec level is per block, not per document: a spec-3
    // block claiming 2 is as invalid as a spec-2 block claiming 3.
    let too_old = document(&[entry(
        r#"{ "SubjectWeekPatterns": [ { "subject_id": 2, "week_pattern_id": 6 } ] }"#,
    )]);
    assert_eq!(
        expect_decode_error(&too_old),
        DecodeError::MismatchedSpecRequirementInEntry("SubjectWeekPatterns")
    );

    // `needed_entry` is per block too: `DisplayConfig` and `ExportSettings`
    // declare `minimum_spec_version: 3` and `needed_entry: false`, while
    // legacy `ExportConfig` declares `minimum_spec_version: 2` and
    // `needed_entry: true`.
    const DISPLAY_CONFIG_BLOCK: &str = r#"{ "DisplayConfig": {
        "background_color": { "red": 255, "green": 255, "blue": 255 },
        "stripes_color_enabled": true,
        "stripes_color": { "red": 220, "green": 220, "blue": 230 },
        "no_interrogation_color": { "red": 140, "green": 140, "blue": 140 },
        "annotation_color_enabled": true,
        "annotation_color": { "red": 255, "green": 255, "blue": 0 },
        "incompat_violation_color_enabled": false,
        "incompat_violation_color": { "red": 220, "green": 80, "blue": 60 },
        "week_colors": [],
        "slot_orientations": []
    } }"#;
    let display_needed = document(&[entry_at(3, true, DISPLAY_CONFIG_BLOCK)]);
    assert_eq!(
        expect_decode_error(&display_needed),
        DecodeError::MismatchedSpecRequirementInEntry("DisplayConfig")
    );
    let display_spec_2 = document(&[entry_at(2, false, DISPLAY_CONFIG_BLOCK)]);
    assert_eq!(
        expect_decode_error(&display_spec_2),
        DecodeError::MismatchedSpecRequirementInEntry("DisplayConfig")
    );

    // The two incompatibility level/override blocks are spec 3 and needed.
    const INCOMPAT_LEVELS_BLOCK: &str =
        r#"{ "IncompatLevels": [ { "incompat_id": 9, "level": "soft" } ] }"#;
    let levels_spec_2 = document(&[entry_at(2, true, INCOMPAT_LEVELS_BLOCK)]);
    assert_eq!(
        expect_decode_error(&levels_spec_2),
        DecodeError::MismatchedSpecRequirementInEntry("IncompatLevels")
    );
    let levels_not_needed = document(&[entry_at(3, false, INCOMPAT_LEVELS_BLOCK)]);
    assert_eq!(
        expect_decode_error(&levels_not_needed),
        DecodeError::MismatchedSpecRequirementInEntry("IncompatLevels")
    );

    const INCOMPAT_OVERRIDES_BLOCK: &str = r#"{ "IncompatOverrides": [ { "period_id": 1, "student_id": 4, "incompat_id": 9, "level": "soft" } ] }"#;
    let overrides_spec_2 = document(&[entry_at(2, true, INCOMPAT_OVERRIDES_BLOCK)]);
    assert_eq!(
        expect_decode_error(&overrides_spec_2),
        DecodeError::MismatchedSpecRequirementInEntry("IncompatOverrides")
    );
    let overrides_not_needed = document(&[entry_at(3, false, INCOMPAT_OVERRIDES_BLOCK)]);
    assert_eq!(
        expect_decode_error(&overrides_not_needed),
        DecodeError::MismatchedSpecRequirementInEntry("IncompatOverrides")
    );

    const EXPORT_SETTINGS_BLOCK: &str = r#"{ "ExportSettings": {
        "global": {
            "teacher_name_format": "InitialSurname",
            "student_name_format": "SurnameOnly"
        },
        "colloscope_enabled": true,
        "all_groups_enabled": true,
        "per_group_list_enabled": true,
        "colloscope_config": {
            "sheet_name": "Colloscope",
            "extra_info_column_enabled": true,
            "extra_info_column_name": "Info",
            "teacher_email_enabled": true,
            "teacher_email": "Contact",
            "teacher_tel_enabled": false,
            "teacher_tel": "",
            "orientation": "Landscape",
            "display_periods": false,
            "display_week_dates": true,
            "display_annotations": true
        },
        "all_groups_config": {
            "sheet_name": "Tous les groupes",
            "orientation": null,
            "show_emails": true,
            "show_tel": false
        },
        "per_group_list_config": {
            "orientation": "Portrait",
            "show_emails": true,
            "show_tel": false,
            "center_vertically": false
        }
    } }"#;
    let export_settings_spec_2 = document(&[entry_at(2, false, EXPORT_SETTINGS_BLOCK)]);
    assert_eq!(
        expect_decode_error(&export_settings_spec_2),
        DecodeError::MismatchedSpecRequirementInEntry("ExportSettings")
    );
    let export_settings_needed = document(&[entry_at(3, true, EXPORT_SETTINGS_BLOCK)]);
    assert_eq!(
        expect_decode_error(&export_settings_needed),
        DecodeError::MismatchedSpecRequirementInEntry("ExportSettings")
    );

    const UNIFIED_GROUP_LISTS_BLOCK: &str = r#"{ "UnifiedGroupLists": [
        {
            "id": 8,
            "name": "Liste A",
            "students_per_group": { "min": 2, "max": 3 },
            "group_names": [null]
        }
    ] }"#;
    let unified_gl_spec_2 = document(&[entry_at(2, true, UNIFIED_GROUP_LISTS_BLOCK)]);
    assert_eq!(
        expect_decode_error(&unified_gl_spec_2),
        DecodeError::MismatchedSpecRequirementInEntry("UnifiedGroupLists")
    );
    let unified_gl_not_needed = document(&[entry_at(3, false, UNIFIED_GROUP_LISTS_BLOCK)]);
    assert_eq!(
        expect_decode_error(&unified_gl_not_needed),
        DecodeError::MismatchedSpecRequirementInEntry("UnifiedGroupLists")
    );

    let legacy_export_spec_3 = document(&[entry_at(3, true, LEGACY_DEFAULT_EXPORT_CONFIG_BLOCK)]);
    assert_eq!(
        expect_decode_error(&legacy_export_spec_3),
        DecodeError::MismatchedSpecRequirementInEntry("ExportConfig")
    );
    let legacy_export_not_needed =
        document(&[entry_at(2, false, LEGACY_DEFAULT_EXPORT_CONFIG_BLOCK)]);
    assert_eq!(
        expect_decode_error(&legacy_export_not_needed),
        DecodeError::MismatchedSpecRequirementInEntry("ExportConfig")
    );
}

#[test]
fn unknown_block_within_supported_spec_is_probably_illformed() {
    let content = document(&[format!(
        r#"{{ "minimum_spec_version": 2, "needed_entry": false, "content": {{ "NotABlock": {{}} }} }}"#
    )]);
    assert_eq!(
        expect_decode_error(&content),
        DecodeError::ProbablyIllformedEntry
    );

    // The supported level is now 3, so an unknown name claiming it is
    // still a typo rather than a future block.
    let at_current = document(&[format!(
        r#"{{ "minimum_spec_version": 3, "needed_entry": false, "content": {{ "NotABlock": {{}} }} }}"#
    )]);
    assert_eq!(
        expect_decode_error(&at_current),
        DecodeError::ProbablyIllformedEntry
    );
}

#[test]
fn colloscope_row_on_unknown_slot_is_rejected() {
    let content = scheduling_document(
        true,
        false,
        r#"{ "Colloscope": {
            "interrogations": [ { "slot_id": 99, "week_id": 20, "assigned_groups": [] } ],
            "group_lists": []
        } }"#,
    );
    assert_eq!(
        expect_decode_error(&content),
        DecodeError::UnknownSlotInColloscope(99)
    );
}

#[test]
fn colloscope_row_on_unknown_week_is_rejected() {
    let content = scheduling_document(
        true,
        false,
        r#"{ "Colloscope": {
            "interrogations": [ { "slot_id": 7, "week_id": 99, "assigned_groups": [] } ],
            "group_lists": []
        } }"#,
    );
    assert_eq!(
        expect_decode_error(&content),
        DecodeError::UnknownWeekInColloscope { week_id: 99 }
    );
}

#[test]
fn colloscope_row_on_non_interrogation_week_is_rejected() {
    // Week 21 has its `interrogations` flag off
    let content = scheduling_document(
        false,
        false,
        r#"{ "Colloscope": {
            "interrogations": [ { "slot_id": 7, "week_id": 21, "assigned_groups": [] } ],
            "group_lists": []
        } }"#,
    );
    assert_eq!(
        expect_decode_error(&content),
        DecodeError::InvalidInterrogationCell {
            slot_id: 7,
            week_id: 21
        }
    );
}

#[test]
fn colloscope_row_on_week_pattern_off_week_is_rejected() {
    // Week 21 has interrogations, but the slot's week pattern excludes it
    let content = scheduling_document(
        true,
        true,
        r#"{ "Colloscope": {
            "interrogations": [ { "slot_id": 7, "week_id": 21, "assigned_groups": [] } ],
            "group_lists": []
        } }"#,
    );
    assert_eq!(
        expect_decode_error(&content),
        DecodeError::InvalidInterrogationCell {
            slot_id: 7,
            week_id: 21
        }
    );
}

#[test]
fn colloscope_row_on_active_cell_decodes() {
    let content = scheduling_document(
        true,
        true,
        r#"{ "Colloscope": {
            "interrogations": [ { "slot_id": 7, "week_id": 20, "assigned_groups": [] } ],
            "group_lists": []
        } }"#,
    );
    let (_data, caveats) = deserialize_data(&content).expect("Active cell should decode");
    assert!(caveats.is_empty());
}

#[test]
fn colloscope_group_list_row_on_unknown_list_is_rejected() {
    let content = document(&[entry(
        r#"{ "Colloscope": {
            "interrogations": [],
            "group_lists": [ { "group_list_id": 8, "students": [] } ]
        } }"#,
    )]);
    assert_eq!(
        expect_decode_error(&content),
        DecodeError::InvalidColloscopeGroupList(8)
    );
}

#[test]
fn colloscope_group_list_row_on_prefilled_list_is_rejected() {
    // A prefilled list carries its composition in GroupLists and never
    // appears in the colloscope
    let content = document(&[
        entry(
            r#"{ "GroupLists": [
                {
                    "id": 8,
                    "name": "Groupes",
                    "students_per_group": { "min": 1, "max": 2 },
                    "group_names": [null],
                    "filling": { "Prefilled": { "groups": [ { "students": [] } ] } }
                }
            ] }"#,
        ),
        entry(
            r#"{ "Colloscope": {
                "interrogations": [],
                "group_lists": [ { "group_list_id": 8, "students": [] } ]
            } }"#,
        ),
    ]);
    assert_eq!(
        expect_decode_error(&content),
        DecodeError::InvalidColloscopeGroupList(8)
    );
}

#[test]
fn derived_key_sets_are_completed() {
    // No Assignments block and no per-subject slots row. Both are sparse, so
    // the skeleton file yields zero assignment rows and zero slots ordering
    // rows: a subject with interrogations but no slots gets no ordering entry
    // (canonical absent).
    let entries = vec![
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [ { "id": 1, "weeks": [ { "id": 30, "interrogations": true, "annotation": null } ] } ]
            } }"#,
        ),
        entry(
            r#"{ "Subjects": [
                {
                    "id": 2,
                    "name": "Mathématiques",
                    "interrogation_parameters": {
                        "students_per_group": { "min": 1, "max": 2 },
                        "groups_per_interrogation": { "min": 1, "max": 1 },
                        "duration_minutes": 60,
                        "take_duration_into_account": true,
                        "periodicity": { "ExactlyPeriodic": { "periodicity_in_weeks": 2 } }
                    },
                    "excluded_periods": []
                }
            ] }"#,
        ),
    ];
    let content = document(&entries);

    let (inner, caveats) = deserialize_data(&content).expect("Document should decode");
    assert!(caveats.is_empty());
    let data = gate(inner);

    let params = &data.get_inner_data().params;
    assert_eq!(params.assignments.map.len(), 0);
    assert_eq!(params.slots.subjects_with_slots().count(), 0);
}

#[test]
fn neutral_rows_decode_identically_to_their_absence() {
    // Redundant neutral entries in derived-key-set collections are
    // valid and encode the same state as their absence (spec §3)
    let bare = document(&scheduling_entries(true, false));

    let mut entries = scheduling_entries(true, false);
    entries.push(entry(
        r#"{ "Assignments": [ { "period_id": 1, "subject_id": 2, "students": [] } ] }"#,
    ));
    entries.push(entry(
        r#"{ "Colloscope": { "interrogations": [], "group_lists": [] } }"#,
    ));
    let redundant = document(&entries);

    let (bare_data, _caveats) = deserialize_data(&bare).expect("Bare document should decode");
    let (redundant_data, _caveats) =
        deserialize_data(&redundant).expect("Redundant document should decode");
    let bare_data = gate(bare_data);
    let redundant_data = gate(redundant_data);
    assert_eq!(bare_data, redundant_data);

    // And the canonical form of both omits the neutral rows
    assert_eq!(
        serialize_data(bare_data.get_inner_data()).expect("The bare document should be writable"),
        serialize_data(redundant_data.get_inner_data())
            .expect("The redundant document should be writable")
    );
}

// The four tests below are the counterpart of the one above: a neutral
// entry is the redundant spelling of an absent row only when its key is
// *inside* the derived key set. "Keys outside that set are invalid"
// (§3) whatever the row content, so an empty row must not launder an
// invalid key past decode.

#[test]
fn neutral_slots_row_on_unknown_subject_is_rejected() {
    // The derived key set of §4.7 is the subjects with interrogations;
    // subject 9999 does not exist at all.
    let content = document(&[entry(
        r#"{ "Slots": [ { "subject_id": 9999, "slots": [] } ] }"#,
    )]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::UnknownSubjectInSlots(9999)
    );
}

#[test]
fn neutral_slots_row_on_subject_without_interrogations_is_rejected() {
    // Subject 2 exists but has no interrogations, so it is outside the
    // §4.7 key set just as firmly as an unknown id.
    let content = document(&[
        entry(
            r#"{ "Subjects": [
                {
                    "id": 2,
                    "name": "Mathématiques",
                    "interrogation_parameters": null,
                    "excluded_periods": []
                }
            ] }"#,
        ),
        entry(r#"{ "Slots": [ { "subject_id": 2, "slots": [] } ] }"#),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::SlotsForSubjectWithoutInterrogations(2)
    );
}

#[test]
fn neutral_assignments_row_on_unknown_subject_is_rejected() {
    // The §4.5 key set is (period × subject not excluded from it). The
    // period half of the key is already validated before the neutral-row
    // drop; the subject half is what this pins.
    let content = document(&[
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [ { "id": 1, "weeks": [ { "id": 31, "interrogations": true, "annotation": null } ] } ]
            } }"#,
        ),
        entry(r#"{ "Assignments": [ { "period_id": 1, "subject_id": 9999, "students": [] } ] }"#),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::UnknownSubjectInAssignments(9999)
    );
}

#[test]
fn neutral_assignments_row_on_excluded_subject_is_rejected() {
    // Subject 2 exists but excludes period 1, so the pair (1, 2) is
    // outside the §4.5 key set.
    let content = document(&[
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [
                    { "id": 1, "weeks": [ { "id": 32, "interrogations": true, "annotation": null } ] },
                    { "id": 4, "weeks": [ { "id": 33, "interrogations": true, "annotation": null } ] }
                ]
            } }"#,
        ),
        entry(
            r#"{ "Subjects": [
                {
                    "id": 2,
                    "name": "Mathématiques",
                    "interrogation_parameters": null,
                    "excluded_periods": [1]
                }
            ] }"#,
        ),
        entry(r#"{ "Assignments": [ { "period_id": 1, "subject_id": 2, "students": [] } ] }"#),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::AssignmentOnExcludedPeriod {
            period_id: 1,
            subject_id: 2
        }
    );
}

/// Subjects for the §4.11 pairing constraints: 2 has interrogations, 3 and 4
/// do not. Each test below stops at Subjects + Pairings on purpose: its error
/// is raised in `reconstruct`, so the document never has to be complete enough
/// to satisfy the invariant gate.
const PAIRING_SUBJECTS: &str = r#"{ "Subjects": [
    {
        "id": 2,
        "name": "Mathématiques",
        "interrogation_parameters": {
            "students_per_group": { "min": 1, "max": 2 },
            "groups_per_interrogation": { "min": 1, "max": 1 },
            "duration_minutes": 60,
            "take_duration_into_account": true,
            "periodicity": { "ExactlyPeriodic": { "periodicity_in_weeks": 2 } }
        },
        "excluded_periods": []
    },
    { "id": 3, "name": "Quidditch", "interrogation_parameters": null, "excluded_periods": [] },
    { "id": 4, "name": "Déjeuner", "interrogation_parameters": null, "excluded_periods": [] }
] }"#;

fn pairing_document(rule: &str) -> String {
    document(&[
        entry(PAIRING_SUBJECTS),
        entry(&format!(r#"{{ "Pairings": [ {rule} ] }}"#)),
    ])
}

fn pairing_rule(antecedent: u64, consequent: u64) -> String {
    format!(
        r#"{{ "id": 12,
              "antecedent": {{ "subject_id": {antecedent}, "should_have": true }},
              "consequent": {{ "subject_id": {consequent}, "should_have": true }},
              "excluded_periods": [], "soft": false }}"#
    )
}

/// §4.11 requires both subjects to have interrogations. Subject 3 exists but
/// runs none, so the rule is vacuous and the decoder refuses the file by name,
/// instead of letting the invariant gate report it in model vocabulary.
#[test]
fn pairing_rule_on_a_subject_without_interrogations_is_rejected() {
    assert_eq!(
        expect_decode_error(&pairing_document(&pairing_rule(3, 2))),
        DecodeError::PairingRuleForSubjectWithoutInterrogations {
            rule_id: 12,
            subject_id: 3
        }
    );
}

/// The consequent is checked too, and the subject reported is the offending
/// one, not simply the first part.
#[test]
fn pairing_rule_with_an_uninterrogated_consequent_is_rejected() {
    assert_eq!(
        expect_decode_error(&pairing_document(&pairing_rule(2, 3))),
        DecodeError::PairingRuleForSubjectWithoutInterrogations {
            rule_id: 12,
            subject_id: 3
        }
    );
}

/// §4.11 also requires both subjects to exist. Subject 99 does not.
#[test]
fn pairing_rule_on_an_unknown_subject_is_rejected() {
    assert_eq!(
        expect_decode_error(&pairing_document(&pairing_rule(99, 2))),
        DecodeError::DanglingReference {
            block: "Pairings",
            row: RowKey::Id(12),
            referenced: IdKind::Subject,
            id: 99
        }
    );
}

/// Both parts offend: the antecedent is reported, matching the scan order the
/// `ops` pairing errors already publish, so the two layers blame the same part
/// of the same rule.
#[test]
fn pairing_rule_with_both_parts_uninterrogated_reports_the_antecedent() {
    assert_eq!(
        expect_decode_error(&pairing_document(&pairing_rule(3, 4))),
        DecodeError::PairingRuleForSubjectWithoutInterrogations {
            rule_id: 12,
            subject_id: 3
        }
    );
}

/// The internal seal still runs first: a rule naming one subject twice is
/// incoherent on its own terms, whatever that subject is.
#[test]
fn a_rule_naming_one_uninterrogated_subject_twice_is_still_inconsistent() {
    assert_eq!(
        expect_decode_error(&pairing_document(&pairing_rule(3, 3))),
        DecodeError::InconsistentPairingRule(12)
    );
}

#[test]
fn incompatibility_slot_crossing_midnight_is_rejected() {
    let entries = vec![
        entry(
            r#"{ "Subjects": [
                {
                    "id": 2,
                    "name": "Mathématiques",
                    "interrogation_parameters": {
                        "students_per_group": { "min": 1, "max": 2 },
                        "groups_per_interrogation": { "min": 1, "max": 1 },
                        "duration_minutes": 60,
                        "take_duration_into_account": true,
                        "periodicity": { "ExactlyPeriodic": { "periodicity_in_weeks": 2 } }
                    },
                    "excluded_periods": []
                }
            ] }"#,
        ),
        entry(
            r#"{ "Incompatibilities": [
                {
                    "id": 9,
                    "subject_id": 2,
                    "name": "Option latin",
                    "slots": [ { "day": "monday", "time": "23:30", "duration_minutes": 60 } ],
                    "minimum_free_slots": 1,
                    "week_pattern_id": null
                }
            ] }"#,
        ),
    ];
    let content = document(&entries);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::IncompatibilitySlotCrossesMidnight { incompat_id: 9 }
    );
}

#[test]
fn object_id_above_the_id_space_is_rejected() {
    // The spec's id range rule (§3: ids above 2^63 - 1 make the file
    // invalid) is enforced by the decoder's id sweep, naming the block
    let content = document(&[entry(&format!(
        r#"{{ "Students": [
            {{ "id": {}, "surname": "Potter", "firstname": "Harry", "tel": null, "email": null, "excluded_periods": [] }}
        ] }}"#,
        u64::MAX
    ))]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::IdAboveCeiling {
            block: "Students",
            id: u64::MAX
        }
    );
}

#[test]
fn object_id_exactly_at_the_ceiling_is_accepted() {
    // 2^63 - 1 is the last legal id (§3): the ceiling check is strict
    let content = document(&[entry(&format!(
        r#"{{ "Students": [
            {{ "id": {}, "surname": "Potter", "firstname": "Harry", "tel": null, "email": null, "excluded_periods": [] }}
        ] }}"#,
        u64::MAX >> 1
    ))]);

    let (inner, caveats) = deserialize_data(&content).expect("boundary id should decode");
    assert!(caveats.is_empty());
    gate(inner);
}

#[test]
fn a_week_id_at_the_ceiling_is_accepted() {
    // A week id is an id like any other: the ceiling applies to it, and
    // sitting exactly on it is legal.
    let content = document(&[entry(&format!(
        r#"{{ "GeneralPlanning": {{
            "first_week": null,
            "periods": [
                {{ "id": 1, "weeks": [ {{ "id": {}, "interrogations": true, "annotation": null }} ] }}
            ]
        }} }}"#,
        u64::MAX >> 1
    ))]);

    let (inner, caveats) = deserialize_data(&content).expect("boundary week id should decode");
    assert!(caveats.is_empty());
    gate(inner);
}

#[test]
fn a_week_id_above_the_ceiling_is_rejected() {
    let content = document(&[entry(&format!(
        r#"{{ "GeneralPlanning": {{
            "first_week": null,
            "periods": [
                {{ "id": 1, "weeks": [ {{ "id": {}, "interrogations": true, "annotation": null }} ] }}
            ]
        }} }}"#,
        (u64::MAX >> 1) + 1
    ))]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::IdAboveCeiling {
            block: "GeneralPlanning",
            id: (u64::MAX >> 1) + 1
        }
    );
}

#[test]
fn a_week_id_clashing_with_another_block_is_rejected() {
    // §3: week ids share the one global id space, so a week cannot reuse
    // a subject's id.
    let content = document(&[
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [
                    { "id": 1, "weeks": [ { "id": 2, "interrogations": true, "annotation": null } ] }
                ]
            } }"#,
        ),
        entry(
            r#"{ "Subjects": [
                { "id": 2, "name": "Mathématiques", "interrogation_parameters": null, "excluded_periods": [] }
            ] }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::DuplicatedIdAcrossBlocks {
            first: "GeneralPlanning",
            second: "Subjects",
            id: 2
        }
    );
}

#[test]
fn a_week_id_duplicated_within_the_block_is_rejected() {
    let content = document(&[entry(
        r#"{ "GeneralPlanning": {
            "first_week": null,
            "periods": [
                { "id": 1, "weeks": [
                    { "id": 30, "interrogations": true, "annotation": null },
                    { "id": 30, "interrogations": true, "annotation": null }
                ] }
            ]
        } }"#,
    )]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::DuplicatedIdInBlock {
            block: "GeneralPlanning",
            id: 30
        }
    );
}

#[test]
fn duplicate_id_across_blocks_is_rejected() {
    // §3: an id value is defined at most once across the whole file, not
    // just within its own block. The error names both defining blocks, in
    // canonical block order.
    let entries = vec![
        entry(
            r#"{ "Subjects": [
                { "id": 3, "name": "Mathématiques", "interrogation_parameters": null, "excluded_periods": [] }
            ] }"#,
        ),
        entry(
            r#"{ "Teachers": [
                { "id": 3, "surname": "Rogue", "firstname": "Severus", "tel": null, "email": null, "subjects": [] }
            ] }"#,
        ),
    ];
    let content = document(&entries);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::DuplicatedIdAcrossBlocks {
            first: "Subjects",
            second: "Teachers",
            id: 3
        }
    );
}

#[test]
fn duplicate_slot_id_across_subjects_is_rejected() {
    // A slot id shared by two subjects must be rejected explicitly. Since
    // the flat slot-table restructure the slots are keyed by id, so
    // collapsing two rows onto the same id would silently drop a slot;
    // decode detects the duplicate instead.
    let subject = |id: u64, name: &str| {
        format!(
            r#"{{ "id": {id}, "name": "{name}", "interrogation_parameters": {{
                "students_per_group": {{ "min": 1, "max": 2 }},
                "groups_per_interrogation": {{ "min": 1, "max": 1 }},
                "duration_minutes": 60,
                "take_duration_into_account": true,
                "periodicity": {{ "ExactlyPeriodic": {{ "periodicity_in_weeks": 2 }} }}
            }}, "excluded_periods": [] }}"#
        )
    };
    let entries = vec![
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [
                    { "id": 1, "weeks": [
                        { "id": 36, "interrogations": true, "annotation": null },
                        { "id": 37, "interrogations": true, "annotation": null }
                    ] }
                ]
            } }"#,
        ),
        entry(&format!(
            r#"{{ "Subjects": [ {}, {} ] }}"#,
            subject(2, "Mathématiques"),
            subject(4, "Physique")
        )),
        entry(
            r#"{ "Teachers": [
                { "id": 3, "surname": "Rogue", "firstname": "Severus", "tel": null, "email": null, "subjects": [2, 4] }
            ] }"#,
        ),
        // Both subject rows reference the same slot id 8.
        entry(
            r#"{ "Slots": [
                { "subject_id": 2, "slots": [
                    { "id": 8, "teacher_id": 3, "start": { "day": "monday", "time": "14:00" }, "extra_info": "", "week_pattern_id": null, "cost": 0 }
                ] },
                { "subject_id": 4, "slots": [
                    { "id": 8, "teacher_id": 3, "start": { "day": "tuesday", "time": "15:00" }, "extra_info": "", "week_pattern_id": null, "cost": 0 }
                ] }
            ] }"#,
        ),
    ];
    let content = document(&entries);
    assert_eq!(
        expect_decode_error(&content),
        DecodeError::DuplicatedIdInBlock {
            block: "Slots",
            id: 8
        }
    );
}

// The two tests below are the siblings of the one above for the other
// blocks whose row keys are read straight from the file: the diagnostic
// names the block and the offending id, not just "duplicated ID".

#[test]
fn duplicate_period_id_names_its_block() {
    let content = document(&[entry(
        r#"{ "GeneralPlanning": {
            "first_week": null,
            "periods": [
                { "id": 1, "weeks": [ { "id": 38, "interrogations": true, "annotation": null } ] },
                { "id": 1, "weeks": [ { "id": 39, "interrogations": true, "annotation": null } ] }
            ]
        } }"#,
    )]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::DuplicatedIdInBlock {
            block: "GeneralPlanning",
            id: 1
        }
    );
}

#[test]
fn duplicate_subject_id_names_its_block() {
    let content = document(&[entry(
        r#"{ "Subjects": [
            { "id": 2, "name": "Mathématiques", "interrogation_parameters": null, "excluded_periods": [] },
            { "id": 2, "name": "Physique", "interrogation_parameters": null, "excluded_periods": [] }
        ] }"#,
    )]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::DuplicatedIdInBlock {
            block: "Subjects",
            id: 2
        }
    );
}

// Integer widths (§3 of the spec). Apart from ids, every integer field
// of the format is 32 bits wide: unsigned 0..=2^32 - 1 (or 1..=2^32 - 1
// where a minimum of 1 is stated), and the one signed field — a slot's
// `cost` — is -2^31..=2^31 - 1. The format structs carry those widths,
// so an out-of-width value is a plain serde failure and comes out as
// `IllformedBlock` naming its block, like an inverted range does. The
// four tests below pin one value per width family.

/// The scheduling setup of [scheduling_entries], with the slot's `cost`
/// written verbatim (so a test can put an out-of-width literal there)
fn document_with_slot_cost(cost: &str) -> String {
    let mut entries = scheduling_entries(true, false);
    entries.pop().expect("The Slots entry is pushed last");
    entries.push(entry(&format!(
        r#"{{ "Slots": [
            {{ "subject_id": 2, "slots": [
                {{ "id": 7, "teacher_id": 3, "start": {{ "day": "monday", "time": "14:00" }}, "extra_info": "", "week_pattern_id": null, "cost": {cost} }}
            ] }}
        ] }}"#
    )));
    document(&entries)
}

#[test]
fn slot_cost_out_of_signed_32_bits_is_rejected() {
    // Both boundaries of the signed 32-bit range decode...
    for cost in ["-2147483648", "2147483647"] {
        let content = document_with_slot_cost(cost);
        let (_data, caveats) = deserialize_data(&content)
            .unwrap_or_else(|error| panic!("Cost {cost} should decode, got {error:?}"));
        assert!(caveats.is_empty());
    }

    // ... and one step past the top does not.
    let content = document_with_slot_cost("2147483648");
    let error = expect_decode_error(&content);
    let DecodeError::IllformedBlock { block, detail } = error else {
        panic!("The error should be IllformedBlock, got {error:?}");
    };
    assert_eq!(block, "Slots");
    assert!(
        detail.contains("2147483648"),
        "The serde diagnostics should surface the out-of-width cost, got {detail:?}"
    );
}

#[test]
fn duration_out_of_32_bits_is_rejected() {
    // The `0` end of the duration range is pinned by the `scalars` unit
    // test `duration_is_a_positive_number_of_minutes`; this is the top end.
    let content = document(&[entry(
        r#"{ "Subjects": [
                {
                    "id": 2,
                    "name": "Mathématiques",
                    "interrogation_parameters": {
                        "students_per_group": { "min": 1, "max": 2 },
                        "groups_per_interrogation": { "min": 1, "max": 1 },
                        "duration_minutes": 4294967296,
                        "take_duration_into_account": true,
                        "periodicity": { "ExactlyPeriodic": { "periodicity_in_weeks": 2 } }
                    },
                    "excluded_periods": []
                }
            ] }"#,
    )]);

    let error = expect_decode_error(&content);
    let DecodeError::IllformedBlock { block, detail } = error else {
        panic!("The error should be IllformedBlock, got {error:?}");
    };
    assert_eq!(block, "Subjects");
    assert!(
        detail.contains("4294967296"),
        "The serde diagnostics should surface the out-of-width duration, got {detail:?}"
    );
}

#[test]
fn settings_limit_value_out_of_32_bits_is_rejected() {
    let content = document(&[entry(
        r#"{ "Settings": {
            "global": {
                "interrogations_per_week_min": null,
                "interrogations_per_week_max": { "soft": true, "value": 4294967296 },
                "max_interrogations_per_day": null
            },
            "students": []
        } }"#,
    )]);

    let error = expect_decode_error(&content);
    let DecodeError::IllformedBlock { block, detail } = error else {
        panic!("The error should be IllformedBlock, got {error:?}");
    };
    assert_eq!(block, "Settings");
    assert!(
        detail.contains("4294967296"),
        "The serde diagnostics should surface the out-of-width limit, got {detail:?}"
    );
}

// Dangling references (spec §4). Every "id in this field must be an
// existing X" constraint is checked while decoding and reported through
// the shared `DanglingReference` variant, naming the block, the row and
// the kind of entity the id failed to name. Each fixture below is the
// smallest document that reaches its check: the error is raised in
// `reconstruct`, so the document never has to be complete enough to
// satisfy the invariant gate.

/// A subject row with interrogation parameters, for the fixtures that
/// need a subject inside a derived key set
fn subject_with_interrogations(id: u64, name: &str) -> String {
    format!(
        r#"{{ "id": {id}, "name": "{name}", "interrogation_parameters": {{
            "students_per_group": {{ "min": 1, "max": 2 }},
            "groups_per_interrogation": {{ "min": 1, "max": 1 }},
            "duration_minutes": 60,
            "take_duration_into_account": true,
            "periodicity": {{ "ExactlyPeriodic": {{ "periodicity_in_weeks": 2 }} }}
        }}, "excluded_periods": [] }}"#
    )
}

fn dangling(block: &'static str, row: RowKey, referenced: IdKind, id: u64) -> DecodeError {
    DecodeError::DanglingReference {
        block,
        row,
        referenced,
        id,
    }
}

#[test]
fn subject_excluded_period_must_exist() {
    let content = document(&[entry(
        r#"{ "Subjects": [
            { "id": 2, "name": "Mathématiques", "interrogation_parameters": null, "excluded_periods": [99] }
        ] }"#,
    )]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("Subjects", RowKey::Id(2), IdKind::Period, 99)
    );
}

#[test]
fn teacher_subject_must_exist() {
    let content = document(&[entry(
        r#"{ "Teachers": [
            { "id": 3, "surname": "Rogue", "firstname": "Severus", "tel": null, "email": null, "subjects": [99] }
        ] }"#,
    )]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("Teachers", RowKey::Id(3), IdKind::Subject, 99)
    );
}

#[test]
fn student_excluded_period_must_exist() {
    let content = document(&[entry(
        r#"{ "Students": [
            { "id": 4, "surname": "Potter", "firstname": "Harry", "tel": null, "email": null, "excluded_periods": [99] }
        ] }"#,
    )]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("Students", RowKey::Id(4), IdKind::Period, 99)
    );
}

#[test]
fn assigned_student_must_exist() {
    let content = document(&[
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [ { "id": 1, "weeks": [ { "id": 40, "interrogations": true, "annotation": null } ] } ]
            } }"#,
        ),
        entry(
            r#"{ "Subjects": [
                { "id": 2, "name": "Mathématiques", "interrogation_parameters": null, "excluded_periods": [] }
            ] }"#,
        ),
        entry(r#"{ "Assignments": [ { "period_id": 1, "subject_id": 2, "students": [99] } ] }"#),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        dangling(
            "Assignments",
            RowKey::PeriodSubject {
                period_id: 1,
                subject_id: 2
            },
            IdKind::Student,
            99
        )
    );
}

#[test]
fn slot_teacher_must_exist() {
    let content = document(&[
        entry(&format!(
            r#"{{ "Subjects": [ {} ] }}"#,
            subject_with_interrogations(2, "Mathématiques")
        )),
        entry(
            r#"{ "Slots": [
                { "subject_id": 2, "slots": [
                    { "id": 7, "teacher_id": 99, "start": { "day": "monday", "time": "14:00" }, "extra_info": "", "week_pattern_id": null, "cost": 0 }
                ] }
            ] }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("Slots", RowKey::Id(7), IdKind::Teacher, 99)
    );
}

#[test]
fn slot_week_pattern_must_exist() {
    let content = document(&[
        entry(&format!(
            r#"{{ "Subjects": [ {} ] }}"#,
            subject_with_interrogations(2, "Mathématiques")
        )),
        entry(
            r#"{ "Teachers": [
                { "id": 3, "surname": "Rogue", "firstname": "Severus", "tel": null, "email": null, "subjects": [2] }
            ] }"#,
        ),
        entry(
            r#"{ "Slots": [
                { "subject_id": 2, "slots": [
                    { "id": 7, "teacher_id": 3, "start": { "day": "monday", "time": "14:00" }, "extra_info": "", "week_pattern_id": 99, "cost": 0 }
                ] }
            ] }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("Slots", RowKey::Id(7), IdKind::WeekPattern, 99)
    );
}

#[test]
fn incompatibility_subject_must_exist() {
    let content = document(&[entry(
        r#"{ "Incompatibilities": [
            {
                "id": 9,
                "subject_id": 99,
                "name": "Option latin",
                "slots": [],
                "minimum_free_slots": 1,
                "week_pattern_id": null
            }
        ] }"#,
    )]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("Incompatibilities", RowKey::Id(9), IdKind::Subject, 99)
    );
}

#[test]
fn incompatibility_week_pattern_must_exist() {
    let content = document(&[
        entry(
            r#"{ "Subjects": [
                { "id": 2, "name": "Mathématiques", "interrogation_parameters": null, "excluded_periods": [] }
            ] }"#,
        ),
        entry(
            r#"{ "Incompatibilities": [
                {
                    "id": 9,
                    "subject_id": 2,
                    "name": "Option latin",
                    "slots": [],
                    "minimum_free_slots": 1,
                    "week_pattern_id": 99
                }
            ] }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("Incompatibilities", RowKey::Id(9), IdKind::WeekPattern, 99)
    );
}

/// A scheduling setup whose subject carries a week pattern
///
/// One period of two weeks (ids 20 and 21), one subject (id 2) with
/// interrogations, one teacher, one slot (id 7) with no pattern of its
/// own, and a « Pause colles » pattern (id 6) excluding week 21.
/// `subject_week_patterns` is the block under test, spelled out so the
/// dangling cases can point it at ids that do not exist.
fn subject_pattern_document(subject_week_patterns: &str, extra: &[String]) -> String {
    let mut entries = vec![
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [
                    { "id": 1, "weeks": [
                        { "id": 20, "interrogations": true, "annotation": null },
                        { "id": 21, "interrogations": true, "annotation": null }
                    ] }
                ]
            } }"#,
        ),
        entry(&format!(
            r#"{{ "Subjects": [ {} ] }}"#,
            subject_with_interrogations(2, "Mathématiques")
        )),
        entry(
            r#"{ "Teachers": [
                { "id": 3, "surname": "Rogue", "firstname": "Severus", "tel": null, "email": null, "subjects": [2] }
            ] }"#,
        ),
        entry(
            r#"{ "WeekPatterns": [ { "id": 6, "name": "Pause colles", "excluded_weeks": [21] } ] }"#,
        ),
        entry(
            r#"{ "Slots": [
                { "subject_id": 2, "slots": [
                    { "id": 7, "teacher_id": 3, "start": { "day": "monday", "time": "14:00" }, "extra_info": "", "week_pattern_id": null, "cost": 0 }
                ] }
            ] }"#,
        ),
        entry_at_version(
            3,
            &format!(r#"{{ "SubjectWeekPatterns": {subject_week_patterns} }}"#),
        ),
    ];
    entries.extend_from_slice(extra);
    document(&entries)
}

#[test]
fn subject_week_pattern_subject_must_exist() {
    let content =
        subject_pattern_document(r#"[ { "subject_id": 99, "week_pattern_id": 6 } ]"#, &[]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("SubjectWeekPatterns", RowKey::Id(99), IdKind::Subject, 99)
    );
}

#[test]
fn subject_week_pattern_week_pattern_must_exist() {
    let content =
        subject_pattern_document(r#"[ { "subject_id": 2, "week_pattern_id": 99 } ]"#, &[]);

    assert_eq!(
        expect_decode_error(&content),
        dangling(
            "SubjectWeekPatterns",
            RowKey::Id(2),
            IdKind::WeekPattern,
            99
        )
    );
}

#[test]
fn subject_week_pattern_decodes_and_reserializes_identically() {
    let content = subject_pattern_document(r#"[ { "subject_id": 2, "week_pattern_id": 6 } ]"#, &[]);

    let (inner, caveats) = deserialize_data(&content).expect("The document should decode");
    assert!(caveats.is_empty());
    let subject = inner
        .params
        .subjects
        .ordered_subject_list
        .iter()
        .find(|(id, _)| id.inner() == 2)
        .expect("subject 2 is in the document")
        .1;
    assert_eq!(subject.week_pattern.map(|id| id.inner()), Some(6));

    // The writer stamps the block's own spec level, not the document's:
    // this is the only entry declaring 3.
    let reserialized =
        serialize_data(gate(inner).get_inner_data()).expect("The document should be writable");
    let value: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    let versions: Vec<_> = value["entries"]
        .as_array()
        .expect("entries is an array")
        .iter()
        .filter(|entry| entry["content"].get("SubjectWeekPatterns").is_some())
        .map(|entry| entry["minimum_spec_version"].clone())
        .collect();
    assert_eq!(versions, vec![serde_json::json!(3)]);

    let (decoded_again, _caveats) =
        deserialize_data(&reserialized).expect("Reserialized document should decode");
    assert_eq!(
        serialize_data(gate(decoded_again).get_inner_data()).expect("still writable"),
        reserialized
    );
}

#[test]
fn colloscope_row_on_a_subject_pattern_off_week_is_rejected() {
    // Week 21 has interrogations and the slot has no pattern of its own,
    // but the subject's pattern excludes it. Pins that the block is
    // applied before the colloscope is reconstructed.
    let content = subject_pattern_document(
        r#"[ { "subject_id": 2, "week_pattern_id": 6 } ]"#,
        &[entry(
            r#"{ "Colloscope": {
                "interrogations": [ { "slot_id": 7, "week_id": 21, "assigned_groups": [] } ],
                "group_lists": []
            } }"#,
        )],
    );

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::InvalidInterrogationCell {
            slot_id: 7,
            week_id: 21
        }
    );
}

#[test]
fn colloscope_row_on_a_subject_pattern_on_week_decodes() {
    let content = subject_pattern_document(
        r#"[ { "subject_id": 2, "week_pattern_id": 6 } ]"#,
        &[entry(
            r#"{ "Colloscope": {
                "interrogations": [ { "slot_id": 7, "week_id": 20, "assigned_groups": [] } ],
                "group_lists": []
            } }"#,
        )],
    );

    let (_inner, caveats) = deserialize_data(&content).expect("Active cell should decode");
    assert!(caveats.is_empty());
}

/// A scheduling setup for `DisplayConfig` tests
///
/// One period of two weeks (ids 20 and 21), one subject (id 2) with
/// interrogations, one teacher, and two slots (ids 7 and 8).
fn display_config_document(display_config: &str, extra: &[String]) -> String {
    let mut entries = vec![
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [
                    { "id": 1, "weeks": [
                        { "id": 20, "interrogations": true, "annotation": "Rentrée" },
                        { "id": 21, "interrogations": false, "annotation": "Vacances" }
                    ] }
                ]
            } }"#,
        ),
        entry(&format!(
            r#"{{ "Subjects": [ {} ] }}"#,
            subject_with_interrogations(2, "Mathématiques")
        )),
        entry(
            r#"{ "Teachers": [
                { "id": 3, "surname": "Rogue", "firstname": "Severus", "tel": null, "email": null, "subjects": [2] }
            ] }"#,
        ),
        entry(
            r#"{ "Slots": [
                { "subject_id": 2, "slots": [
                    { "id": 7, "teacher_id": 3, "start": { "day": "monday", "time": "14:00" }, "extra_info": "", "week_pattern_id": null, "cost": 0 },
                    { "id": 8, "teacher_id": 3, "start": { "day": "tuesday", "time": "14:00" }, "extra_info": "", "week_pattern_id": null, "cost": 0 }
                ] }
            ] }"#,
        ),
        entry_at(
            3,
            false,
            &format!(r#"{{ "DisplayConfig": {display_config} }}"#),
        ),
    ];
    entries.extend_from_slice(extra);
    document(&entries)
}

const DEFAULT_DISPLAY_CONFIG_PAYLOAD: &str = r#"{
    "background_color": { "red": 255, "green": 255, "blue": 255 },
    "stripes_color_enabled": true,
    "stripes_color": { "red": 220, "green": 220, "blue": 230 },
    "no_interrogation_color": { "red": 140, "green": 140, "blue": 140 },
    "annotation_color_enabled": true,
    "annotation_color": { "red": 255, "green": 255, "blue": 0 },
    "incompat_violation_color_enabled": true,
    "incompat_violation_color": { "red": 255, "green": 140, "blue": 105 },
    "week_colors": [],
    "slot_orientations": []
}"#;

#[test]
fn display_config_week_color_week_must_exist() {
    let payload = DEFAULT_DISPLAY_CONFIG_PAYLOAD.replace(
        r#""week_colors": []"#,
        r#""week_colors": [ { "week_id": 99, "color": { "red": 0, "green": 128, "blue": 0 } } ]"#,
    );
    let content = display_config_document(&payload, &[]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("DisplayConfig", RowKey::Id(99), IdKind::Week, 99)
    );
}

#[test]
fn display_config_slot_orientation_slot_must_exist() {
    let payload = DEFAULT_DISPLAY_CONFIG_PAYLOAD.replace(
        r#""slot_orientations": []"#,
        r#""slot_orientations": [ { "slot_id": 99, "orientation": "Vertical" } ]"#,
    );
    let content = display_config_document(&payload, &[]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("DisplayConfig", RowKey::Id(99), IdKind::Slot, 99)
    );
}

#[test]
fn display_config_decodes_and_reserializes_canonically() {
    // Deliberately unsorted week_colors and slot_orientations in input to
    // verify that canonical re-serialization sorts both by ascending id.
    let content = display_config_document(
        r#"{
            "background_color": { "red": 240, "green": 240, "blue": 255 },
            "stripes_color_enabled": false,
            "stripes_color": { "red": 200, "green": 200, "blue": 200 },
            "no_interrogation_color": { "red": 128, "green": 128, "blue": 128 },
            "annotation_color_enabled": false,
            "annotation_color": { "red": 255, "green": 230, "blue": 100 },
            "incompat_violation_color_enabled": false,
            "incompat_violation_color": { "red": 220, "green": 80, "blue": 60 },
            "week_colors": [
                { "week_id": 21, "color": { "red": 0, "green": 128, "blue": 0 } },
                { "week_id": 20, "color": { "red": 10, "green": 20, "blue": 30 } }
            ],
            "slot_orientations": [
                { "slot_id": 8, "orientation": "Horizontal" },
                { "slot_id": 7, "orientation": "Vertical" }
            ]
        }"#,
        &[],
    );

    let (inner, caveats) = deserialize_data(&content).expect("The document should decode");
    assert!(caveats.is_empty());
    let data = gate(inner);
    let dc = &data.get_inner_data().display_config;
    assert_eq!(
        dc.palette.background_color,
        collomatique_state_colloscopes::display_config::Color {
            red: 240,
            green: 240,
            blue: 255
        }
    );
    assert!(!dc.palette.stripes_color_enabled);
    assert!(!dc.palette.annotation_color_enabled);
    assert!(!dc.palette.incompat_violation_color_enabled);
    assert_eq!(
        dc.palette.incompat_violation_color,
        collomatique_state_colloscopes::display_config::Color {
            red: 220,
            green: 80,
            blue: 60
        }
    );
    let week_colors: Vec<_> = dc
        .week_colors
        .iter()
        .map(|(w, c)| (w.inner(), *c))
        .collect();
    assert_eq!(
        week_colors,
        vec![
            (
                20,
                collomatique_state_colloscopes::display_config::Color {
                    red: 10,
                    green: 20,
                    blue: 30
                }
            ),
            (
                21,
                collomatique_state_colloscopes::display_config::Color {
                    red: 0,
                    green: 128,
                    blue: 0
                }
            ),
        ]
    );
    let orientations: Vec<_> = dc
        .slot_orientations
        .iter()
        .map(|(s, o)| (s.inner(), *o))
        .collect();
    assert_eq!(
        orientations,
        vec![
            (7, collomatique_state_colloscopes::TextOrientation::Vertical),
            (
                8,
                collomatique_state_colloscopes::TextOrientation::Horizontal
            ),
        ]
    );

    let reserialized =
        serialize_data(data.get_inner_data()).expect("The document should be writable");
    let value: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    let entries = value["entries"].as_array().expect("entries is an array");
    let dc_entry = entries
        .iter()
        .find(|entry| entry["content"].get("DisplayConfig").is_some())
        .expect("DisplayConfig block should be present");
    assert_eq!(dc_entry["minimum_spec_version"], serde_json::json!(3));
    assert_eq!(dc_entry["needed_entry"], serde_json::json!(false));
    assert_eq!(
        dc_entry["content"]["DisplayConfig"]["week_colors"],
        serde_json::json!([
            { "week_id": 20, "color": { "red": 10, "green": 20, "blue": 30 } },
            { "week_id": 21, "color": { "red": 0, "green": 128, "blue": 0 } }
        ])
    );
    assert_eq!(
        dc_entry["content"]["DisplayConfig"]["slot_orientations"],
        serde_json::json!([
            { "slot_id": 7, "orientation": "Vertical" },
            { "slot_id": 8, "orientation": "Horizontal" }
        ])
    );

    let (decoded_again, caveats_again) =
        deserialize_data(&reserialized).expect("Reserialized document should decode");
    assert!(caveats_again.is_empty());
    assert_eq!(gate(decoded_again), data);
    assert_eq!(
        serialize_data(data.get_inner_data()).expect("still writable"),
        reserialized
    );
}

#[test]
fn display_config_is_omitted_when_default() {
    let content = display_config_document(DEFAULT_DISPLAY_CONFIG_PAYLOAD, &[]);

    let (inner, caveats) = deserialize_data(&content).expect("The document should decode");
    assert!(caveats.is_empty());
    let data = gate(inner);
    assert_eq!(
        data.get_inner_data().display_config,
        collomatique_state_colloscopes::display_config::DisplayConfig::default()
    );

    let reserialized =
        serialize_data(data.get_inner_data()).expect("The document should be writable");
    let value: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    assert!(
        value["entries"]
            .as_array()
            .expect("entries is an array")
            .iter()
            .all(|entry| entry["content"].get("DisplayConfig").is_none())
    );
}

#[test]
fn display_config_rejects_missing_and_unknown_fields() {
    let missing_field = document(&[entry_at(
        3,
        false,
        r#"{ "DisplayConfig": { "week_colors": [], "slot_orientations": [] } }"#,
    )]);
    let error = expect_decode_error(&missing_field);
    let DecodeError::IllformedBlock { block, .. } = error else {
        panic!("The error should be IllformedBlock, got {error:?}");
    };
    assert_eq!(block, "DisplayConfig");

    let unknown_payload = DEFAULT_DISPLAY_CONFIG_PAYLOAD.replace(
        r#""slot_orientations": []"#,
        r#""slot_orientations": [], "extra": 1"#,
    );
    let unknown_field = document(&[entry_at(
        3,
        false,
        &format!(r#"{{ "DisplayConfig": {unknown_payload} }}"#),
    )]);
    let error = expect_decode_error(&unknown_field);
    let DecodeError::IllformedBlock { block, .. } = error else {
        panic!("The error should be IllformedBlock, got {error:?}");
    };
    assert_eq!(block, "DisplayConfig");
}

/// A minimal setup for `IncompatLevels` and `IncompatOverrides` tests:
/// one period (id 1) with one week (id 20), one subject (id 2), two students
/// (id 4 assigned to subject 2 on period 1, id 5 unassigned), and two
/// incompatibilities on subject 2 (id 9 and id 10).
fn incompat_base_entries(week_pattern_excludes_all: bool) -> Vec<String> {
    let mut entries = vec![
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [
                    { "id": 1, "weeks": [
                        { "id": 20, "interrogations": true, "annotation": null }
                    ] }
                ]
            } }"#,
        ),
        entry(&format!(
            r#"{{ "Subjects": [ {} ] }}"#,
            subject_with_interrogations(2, "Mathématiques")
        )),
        entry(
            r#"{ "Students": [
                { "id": 4, "surname": "Potter", "firstname": "Harry", "tel": null, "email": null, "excluded_periods": [] },
                { "id": 5, "surname": "Granger", "firstname": "Hermione", "tel": null, "email": null, "excluded_periods": [] }
            ] }"#,
        ),
        entry(r#"{ "Assignments": [ { "period_id": 1, "subject_id": 2, "students": [4] } ] }"#),
    ];
    let wp_field = if week_pattern_excludes_all {
        entries.push(entry(
            r#"{ "WeekPatterns": [ { "id": 6, "name": "Aucune semaine", "excluded_weeks": [20] } ] }"#,
        ));
        "6"
    } else {
        "null"
    };
    entries.push(entry(&format!(
        r#"{{ "Incompatibilities": [
            {{
                "id": 9,
                "subject_id": 2,
                "name": "Option latin",
                "slots": [ {{ "day": "monday", "time": "08:00", "duration_minutes": 60 }} ],
                "minimum_free_slots": 1,
                "week_pattern_id": {wp_field}
            }},
            {{
                "id": 10,
                "subject_id": 2,
                "name": "Option grec",
                "slots": [ {{ "day": "tuesday", "time": "10:00", "duration_minutes": 60 }} ],
                "minimum_free_slots": 1,
                "week_pattern_id": null
            }}
        ] }}"#
    )));
    entries
}

#[test]
fn incompat_level_incompat_must_exist() {
    let mut entries = incompat_base_entries(false);
    entries.push(entry_at_version(
        3,
        r#"{ "IncompatLevels": [ { "incompat_id": 99, "level": "soft" } ] }"#,
    ));
    assert_eq!(
        expect_decode_error(&document(&entries)),
        dangling("IncompatLevels", RowKey::Id(99), IdKind::Incompat, 99)
    );

    // Even a redundant `"hard"` row for an unknown id must be rejected.
    let mut entries_hard = incompat_base_entries(false);
    entries_hard.push(entry_at_version(
        3,
        r#"{ "IncompatLevels": [ { "incompat_id": 99, "level": "hard" } ] }"#,
    ));
    assert_eq!(
        expect_decode_error(&document(&entries_hard)),
        dangling("IncompatLevels", RowKey::Id(99), IdKind::Incompat, 99)
    );
}

#[test]
fn incompat_levels_decode_and_reserialize_identically() {
    let mut entries = incompat_base_entries(false);
    entries.push(entry_at_version(
        3,
        r#"{ "IncompatLevels": [
            { "incompat_id": 9, "level": "soft" },
            { "incompat_id": 10, "level": "not_enforced" }
        ] }"#,
    ));
    let content = document(&entries);

    let (inner, caveats) = deserialize_data(&content).expect("The document should decode");
    assert!(caveats.is_empty());
    let data = gate(inner);
    let levels: Vec<_> = data
        .get_inner_data()
        .params
        .incompats
        .incompat_map
        .iter()
        .map(|(id, incompat)| (id.inner(), incompat.level))
        .collect();
    assert_eq!(
        levels,
        vec![
            (9, collomatique_state_colloscopes::IncompatLevel::Soft),
            (
                10,
                collomatique_state_colloscopes::IncompatLevel::NotEnforced
            ),
        ]
    );

    let reserialized =
        serialize_data(data.get_inner_data()).expect("The document should be writable");
    let value: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    let spec_3: Vec<_> = value["entries"]
        .as_array()
        .expect("entries is an array")
        .iter()
        .filter(|e| e["minimum_spec_version"] == serde_json::json!(3))
        .map(|e| {
            (
                e["content"].get("IncompatLevels").is_some(),
                e["needed_entry"].clone(),
            )
        })
        .collect();
    assert_eq!(spec_3, vec![(true, serde_json::json!(true))]);

    let (decoded_again, _caveats) =
        deserialize_data(&reserialized).expect("Reserialized document should decode");
    assert_eq!(gate(decoded_again), data);
    assert_eq!(
        serialize_data(data.get_inner_data()).expect("still writable"),
        reserialized
    );
}

#[test]
fn incompat_levels_hard_row_is_redundant_and_omitted_in_canonical_form() {
    // An explicit `"hard"` row for an existing incompatibility decodes
    // identically to its absence and is omitted when reserialized.
    let bare = document(&incompat_base_entries(false));

    let mut entries = incompat_base_entries(false);
    entries.push(entry_at_version(
        3,
        r#"{ "IncompatLevels": [ { "incompat_id": 9, "level": "hard" } ] }"#,
    ));
    let redundant = document(&entries);

    let (bare_inner, bare_caveats) = deserialize_data(&bare).expect("Bare should decode");
    let (red_inner, red_caveats) = deserialize_data(&redundant).expect("Redundant should decode");
    assert!(bare_caveats.is_empty());
    assert!(red_caveats.is_empty());
    let bare_data = gate(bare_inner);
    let red_data = gate(red_inner);
    assert_eq!(bare_data, red_data);

    let reserialized = serialize_data(red_data.get_inner_data()).expect("Should be writable");
    let value: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    assert!(
        value["entries"]
            .as_array()
            .expect("entries is an array")
            .iter()
            .all(|e| e["content"].get("IncompatLevels").is_none()),
        "All-hard IncompatLevels block must be omitted in canonical form"
    );

    // Mixed `"hard"` and `"soft"` drops only the `"hard"` row.
    let mut mixed_entries = incompat_base_entries(false);
    mixed_entries.push(entry_at_version(
        3,
        r#"{ "IncompatLevels": [
            { "incompat_id": 9, "level": "hard" },
            { "incompat_id": 10, "level": "soft" }
        ] }"#,
    ));
    let (mixed_inner, _) =
        deserialize_data(&document(&mixed_entries)).expect("Mixed should decode");
    let mixed_data = gate(mixed_inner);
    let mixed_serialized =
        serialize_data(mixed_data.get_inner_data()).expect("Mixed should be writable");
    let mixed_value: serde_json::Value = serde_json::from_str(&mixed_serialized).unwrap();
    let levels_entry = mixed_value["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|e| e["content"].get("IncompatLevels"))
        .expect("IncompatLevels block should be present for the soft entry");
    assert_eq!(
        levels_entry,
        &serde_json::json!([ { "incompat_id": 10, "level": "soft" } ])
    );
}

#[test]
fn incompat_levels_empty_block_is_omitted_on_reserialize() {
    let mut entries = incompat_base_entries(false);
    entries.push(entry_at_version(3, r#"{ "IncompatLevels": [] }"#));
    let (inner, caveats) =
        deserialize_data(&document(&entries)).expect("Empty block should decode");
    assert!(caveats.is_empty());
    let data = gate(inner);

    let reserialized = serialize_data(data.get_inner_data()).expect("Should be writable");
    let value: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    assert!(
        value["entries"]
            .as_array()
            .expect("entries is an array")
            .iter()
            .all(|e| e["content"].get("IncompatLevels").is_none())
    );
}

#[test]
fn incompat_override_period_must_exist() {
    let mut entries = incompat_base_entries(false);
    entries.push(entry_at_version(
        3,
        r#"{ "IncompatOverrides": [
            { "period_id": 99, "student_id": 4, "incompat_id": 9, "level": "soft" }
        ] }"#,
    ));
    assert_eq!(
        expect_decode_error(&document(&entries)),
        dangling(
            "IncompatOverrides",
            RowKey::PeriodStudentIncompat {
                period_id: 99,
                student_id: 4,
                incompat_id: 9,
            },
            IdKind::Period,
            99,
        )
    );
}

#[test]
fn incompat_override_student_must_exist() {
    let mut entries = incompat_base_entries(false);
    entries.push(entry_at_version(
        3,
        r#"{ "IncompatOverrides": [
            { "period_id": 1, "student_id": 99, "incompat_id": 9, "level": "soft" }
        ] }"#,
    ));
    assert_eq!(
        expect_decode_error(&document(&entries)),
        dangling(
            "IncompatOverrides",
            RowKey::PeriodStudentIncompat {
                period_id: 1,
                student_id: 99,
                incompat_id: 9,
            },
            IdKind::Student,
            99,
        )
    );
}

#[test]
fn incompat_override_incompat_must_exist() {
    let mut entries = incompat_base_entries(false);
    entries.push(entry_at_version(
        3,
        r#"{ "IncompatOverrides": [
            { "period_id": 1, "student_id": 4, "incompat_id": 99, "level": "soft" }
        ] }"#,
    ));
    assert_eq!(
        expect_decode_error(&document(&entries)),
        dangling(
            "IncompatOverrides",
            RowKey::PeriodStudentIncompat {
                period_id: 1,
                student_id: 4,
                incompat_id: 99,
            },
            IdKind::Incompat,
            99,
        )
    );
}

#[test]
fn incompat_override_dangling_checks_follow_field_order() {
    // Unknown period and unknown student -> period is reported first.
    let mut entries_ps = incompat_base_entries(false);
    entries_ps.push(entry_at_version(
        3,
        r#"{ "IncompatOverrides": [
            { "period_id": 98, "student_id": 99, "incompat_id": 9, "level": "soft" }
        ] }"#,
    ));
    assert_eq!(
        expect_decode_error(&document(&entries_ps)),
        dangling(
            "IncompatOverrides",
            RowKey::PeriodStudentIncompat {
                period_id: 98,
                student_id: 99,
                incompat_id: 9,
            },
            IdKind::Period,
            98,
        )
    );

    // Valid period, unknown student and unknown incompat -> student is reported first.
    let mut entries_si = incompat_base_entries(false);
    entries_si.push(entry_at_version(
        3,
        r#"{ "IncompatOverrides": [
            { "period_id": 1, "student_id": 98, "incompat_id": 99, "level": "soft" }
        ] }"#,
    ));
    assert_eq!(
        expect_decode_error(&document(&entries_si)),
        dangling(
            "IncompatOverrides",
            RowKey::PeriodStudentIncompat {
                period_id: 1,
                student_id: 98,
                incompat_id: 99,
            },
            IdKind::Student,
            98,
        )
    );
}

#[test]
fn incompat_override_student_not_assigned_is_rejected() {
    // Student 5 exists, period 1 exists, incompat 9 (on subject 2) exists,
    // but student 5 is not assigned to subject 2 on period 1.
    let mut entries = incompat_base_entries(false);
    entries.push(entry_at_version(
        3,
        r#"{ "IncompatOverrides": [
            { "period_id": 1, "student_id": 5, "incompat_id": 9, "level": "not_enforced" }
        ] }"#,
    ));
    assert_eq!(
        expect_decode_error(&document(&entries)),
        DecodeError::IncompatOverrideStudentNotAssigned {
            period_id: 1,
            student_id: 5,
            incompat_id: 9,
        }
    );
}

#[test]
fn incompat_overrides_decode_and_reserialize_verbatim_including_hard() {
    // Incompat 9 has default `Hard` (absent from `IncompatLevels`), and
    // incompat 10 has default `Soft`. An explicit `"hard"` override on
    // incompat 9 is preserved verbatim — never dropped as neutral.
    let mut entries = incompat_base_entries(false);
    entries.push(entry_at_version(
        3,
        r#"{ "IncompatLevels": [ { "incompat_id": 10, "level": "soft" } ] }"#,
    ));
    entries.push(entry_at_version(
        3,
        r#"{ "IncompatOverrides": [
            { "period_id": 1, "student_id": 4, "incompat_id": 9, "level": "hard" },
            { "period_id": 1, "student_id": 4, "incompat_id": 10, "level": "not_enforced" }
        ] }"#,
    ));
    let content = document(&entries);

    let (inner, caveats) = deserialize_data(&content).expect("The document should decode");
    assert!(caveats.is_empty());
    let data = gate(inner);
    let overrides: Vec<_> = data
        .get_inner_data()
        .params
        .incompats
        .overrides
        .iter()
        .map(|((p, s, i), lvl)| (p.inner(), s.inner(), i.inner(), *lvl))
        .collect();
    assert_eq!(
        overrides,
        vec![
            (1, 4, 9, collomatique_state_colloscopes::IncompatLevel::Hard),
            (
                1,
                4,
                10,
                collomatique_state_colloscopes::IncompatLevel::NotEnforced
            ),
        ]
    );

    let reserialized =
        serialize_data(data.get_inner_data()).expect("The document should be writable");
    let value: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    let overrides_entry = value["entries"]
        .as_array()
        .expect("entries is an array")
        .iter()
        .find(|e| e["content"].get("IncompatOverrides").is_some())
        .expect("IncompatOverrides block should be present");
    assert_eq!(
        overrides_entry["minimum_spec_version"],
        serde_json::json!(3)
    );
    assert_eq!(overrides_entry["needed_entry"], serde_json::json!(true));
    assert_eq!(
        overrides_entry["content"]["IncompatOverrides"],
        serde_json::json!([
            { "period_id": 1, "student_id": 4, "incompat_id": 9, "level": "hard" },
            { "period_id": 1, "student_id": 4, "incompat_id": 10, "level": "not_enforced" }
        ])
    );

    let (decoded_again, _caveats) =
        deserialize_data(&reserialized).expect("Reserialized document should decode");
    assert_eq!(gate(decoded_again), data);
    assert_eq!(
        serialize_data(data.get_inner_data()).expect("still writable"),
        reserialized
    );
}

#[test]
fn incompat_overrides_empty_block_is_omitted_on_reserialize() {
    let mut entries = incompat_base_entries(false);
    entries.push(entry_at_version(3, r#"{ "IncompatOverrides": [] }"#));
    let (inner, caveats) =
        deserialize_data(&document(&entries)).expect("Empty block should decode");
    assert!(caveats.is_empty());
    let data = gate(inner);

    let reserialized = serialize_data(data.get_inner_data()).expect("Should be writable");
    let value: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    assert!(
        value["entries"]
            .as_array()
            .expect("entries is an array")
            .iter()
            .all(|e| e["content"].get("IncompatOverrides").is_none())
    );
}

#[test]
fn incompat_override_on_inactive_week_pattern_decodes() {
    // Incompat 9 carries week pattern 6, which excludes every week of period 1.
    // An override for student 4 (assigned to subject 2 on period 1) is still
    // valid: `week_pattern_id` is deliberately not checked.
    let mut entries = incompat_base_entries(true);
    entries.push(entry_at_version(
        3,
        r#"{ "IncompatOverrides": [
            { "period_id": 1, "student_id": 4, "incompat_id": 9, "level": "soft" }
        ] }"#,
    ));
    let (inner, caveats) =
        deserialize_data(&document(&entries)).expect("Override on inactive pattern should decode");
    assert!(caveats.is_empty());
    let data = gate(inner);
    assert_eq!(data.get_inner_data().params.incompats.overrides.len(), 1);
}

#[test]
fn prefilled_group_student_must_exist() {
    let content = document(&[entry(
        r#"{ "GroupLists": [
            {
                "id": 8,
                "name": "Groupes",
                "students_per_group": { "min": 1, "max": 2 },
                "group_names": [null],
                "filling": { "Prefilled": { "groups": [ { "students": [99] } ] } }
            }
        ] }"#,
    )]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("GroupLists", RowKey::Id(8), IdKind::Student, 99)
    );
}

#[test]
fn automatic_excluded_student_must_exist() {
    let content = document(&[entry(
        r#"{ "GroupLists": [
            {
                "id": 8,
                "name": "Groupes",
                "students_per_group": { "min": 1, "max": 2 },
                "group_names": [null],
                "filling": { "Automatic": { "excluded_students": [99] } }
            }
        ] }"#,
    )]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("GroupLists", RowKey::Id(8), IdKind::Student, 99)
    );
}

/// A one-entry GroupLists block for the association fixtures: automatic,
/// no exclusions, a single unnamed group
const SIMPLE_GROUP_LIST: &str = r#"{ "GroupLists": [
    {
        "id": 8,
        "name": "Groupes",
        "students_per_group": { "min": 1, "max": 2 },
        "group_names": [null],
        "filling": { "Automatic": { "excluded_students": [] } }
    }
] }"#;

#[test]
fn association_period_must_exist() {
    let content = document(&[
        entry(
            r#"{ "Subjects": [
                { "id": 2, "name": "Mathématiques", "interrogation_parameters": null, "excluded_periods": [] }
            ] }"#,
        ),
        entry(SIMPLE_GROUP_LIST),
        entry(
            r#"{ "GroupListAssociations": [ { "period_id": 99, "subject_id": 2, "group_list_id": 8 } ] }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        dangling(
            "GroupListAssociations",
            RowKey::PeriodSubject {
                period_id: 99,
                subject_id: 2
            },
            IdKind::Period,
            99
        )
    );
}

#[test]
fn association_subject_must_exist() {
    let content = document(&[
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [ { "id": 1, "weeks": [ { "id": 41, "interrogations": true, "annotation": null } ] } ]
            } }"#,
        ),
        entry(SIMPLE_GROUP_LIST),
        entry(
            r#"{ "GroupListAssociations": [ { "period_id": 1, "subject_id": 99, "group_list_id": 8 } ] }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        dangling(
            "GroupListAssociations",
            RowKey::PeriodSubject {
                period_id: 1,
                subject_id: 99
            },
            IdKind::Subject,
            99
        )
    );
}

#[test]
fn association_group_list_must_exist() {
    let content = document(&[
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [ { "id": 1, "weeks": [ { "id": 42, "interrogations": true, "annotation": null } ] } ]
            } }"#,
        ),
        entry(
            r#"{ "Subjects": [
                { "id": 2, "name": "Mathématiques", "interrogation_parameters": null, "excluded_periods": [] }
            ] }"#,
        ),
        entry(
            r#"{ "GroupListAssociations": [ { "period_id": 1, "subject_id": 2, "group_list_id": 99 } ] }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        dangling(
            "GroupListAssociations",
            RowKey::PeriodSubject {
                period_id: 1,
                subject_id: 2
            },
            IdKind::GroupList,
            99
        )
    );
}

#[test]
fn pairing_rule_excluded_period_must_exist() {
    let content = document(&[
        entry(&format!(
            r#"{{ "Subjects": [ {}, {} ] }}"#,
            subject_with_interrogations(2, "Mathématiques"),
            subject_with_interrogations(20, "Physique")
        )),
        entry(
            r#"{ "Pairings": [
                { "id": 12,
                  "antecedent": { "subject_id": 2, "should_have": true },
                  "consequent": { "subject_id": 20, "should_have": true },
                  "excluded_periods": [99], "soft": false }
            ] }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("Pairings", RowKey::Id(12), IdKind::Period, 99)
    );
}

#[test]
fn slot_pairing_slot_must_exist() {
    let content = document(&[entry(
        r#"{ "SlotPairings": [
            { "id": 14,
              "antecedent": { "slot_id": 99, "should_have": true },
              "consequent": { "slot_id": 98, "should_have": true },
              "excluded_periods": [], "soft": false }
        ] }"#,
    )]);

    // The antecedent is checked first, matching the pairings convention
    assert_eq!(
        expect_decode_error(&content),
        dangling("SlotPairings", RowKey::Id(14), IdKind::Slot, 99)
    );
}

#[test]
fn slot_pairing_excluded_period_must_exist() {
    let content = document(&[
        entry(&format!(
            r#"{{ "Subjects": [ {} ] }}"#,
            subject_with_interrogations(2, "Mathématiques")
        )),
        entry(
            r#"{ "Teachers": [
                { "id": 3, "surname": "Rogue", "firstname": "Severus", "tel": null, "email": null, "subjects": [2] }
            ] }"#,
        ),
        entry(
            r#"{ "Slots": [
                { "subject_id": 2, "slots": [
                    { "id": 7, "teacher_id": 3, "start": { "day": "monday", "time": "14:00" }, "extra_info": "", "week_pattern_id": null, "cost": 0 },
                    { "id": 8, "teacher_id": 3, "start": { "day": "tuesday", "time": "14:00" }, "extra_info": "", "week_pattern_id": null, "cost": 0 }
                ] }
            ] }"#,
        ),
        entry(
            r#"{ "SlotPairings": [
                { "id": 14,
                  "antecedent": { "slot_id": 7, "should_have": true },
                  "consequent": { "slot_id": 8, "should_have": true },
                  "excluded_periods": [99], "soft": false }
            ] }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("SlotPairings", RowKey::Id(14), IdKind::Period, 99)
    );
}

#[test]
fn settings_override_student_must_exist() {
    let content = document(&[entry(
        r#"{ "Settings": {
            "global": {
                "interrogations_per_week_min": null,
                "interrogations_per_week_max": null,
                "max_interrogations_per_day": null
            },
            "students": [
                { "student_id": 99, "limits": {
                    "interrogations_per_week_min": null,
                    "interrogations_per_week_max": null,
                    "max_interrogations_per_day": null
                } }
            ]
        } }"#,
    )]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("Settings", RowKey::Id(99), IdKind::Student, 99)
    );
}

#[test]
fn balancing_override_subject_must_exist() {
    let content = document(&[entry(
        r#"{ "Balancing": {
            "global": {
                "teacher_rotation": { "soft": true },
                "slot_rotation": { "soft": true },
                "avoid_twice_in_a_row": { "soft": false },
                "year_teacher_rotation": false,
                "period_teacher_rotation": false
            },
            "subjects": [
                { "subject_id": 99, "options": {
                    "teacher_rotation": { "soft": false },
                    "slot_rotation": { "soft": true },
                    "avoid_twice_in_a_row": { "soft": false },
                    "year_teacher_rotation": false,
                    "period_teacher_rotation": false
                } }
            ]
        } }"#,
    )]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("Balancing", RowKey::Id(99), IdKind::Subject, 99)
    );
}

#[test]
fn colloscope_placed_student_must_exist() {
    let content = document(&[
        entry(SIMPLE_GROUP_LIST),
        entry(
            r#"{ "Colloscope": {
                "interrogations": [],
                "group_lists": [
                    { "group_list_id": 8, "students": [ { "student_id": 99, "group": 0 } ] }
                ]
            } }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        dangling("Colloscope", RowKey::Id(8), IdKind::Student, 99)
    );
}

/// The control for the whole family: a document exercising every
/// reference field checked above, with every id resolving, decodes with
/// no errors and no caveats.
#[test]
fn document_with_all_references_resolving_decodes() {
    let entries = vec![
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [
                    { "id": 1, "weeks": [
                        { "id": 43, "interrogations": true, "annotation": null },
                        { "id": 44, "interrogations": true, "annotation": null }
                    ] },
                    { "id": 10, "weeks": [ { "id": 45, "interrogations": true, "annotation": null } ] }
                ]
            } }"#,
        ),
        entry(&format!(
            r#"{{ "Subjects": [
                {{ "id": 2, "name": "Mathématiques", "interrogation_parameters": {{
                    "students_per_group": {{ "min": 1, "max": 2 }},
                    "groups_per_interrogation": {{ "min": 1, "max": 1 }},
                    "duration_minutes": 60,
                    "take_duration_into_account": true,
                    "periodicity": {{ "ExactlyPeriodic": {{ "periodicity_in_weeks": 2 }} }}
                }}, "excluded_periods": [10] }},
                {}
            ] }}"#,
            subject_with_interrogations(20, "Physique")
        )),
        entry(
            r#"{ "Teachers": [
                { "id": 3, "surname": "Rogue", "firstname": "Severus", "tel": null, "email": null, "subjects": [2, 20] }
            ] }"#,
        ),
        entry(
            r#"{ "Students": [
                { "id": 4, "surname": "Potter", "firstname": "Harry", "tel": null, "email": null, "excluded_periods": [10] },
                { "id": 5, "surname": "Granger", "firstname": "Hermione", "tel": null, "email": null, "excluded_periods": [] }
            ] }"#,
        ),
        entry(r#"{ "Assignments": [ { "period_id": 1, "subject_id": 2, "students": [4, 5] } ] }"#),
        entry(
            r#"{ "WeekPatterns": [ { "id": 6, "name": "Toutes les semaines", "excluded_weeks": [] } ] }"#,
        ),
        entry(
            r#"{ "Slots": [
                { "subject_id": 2, "slots": [
                    { "id": 7, "teacher_id": 3, "start": { "day": "monday", "time": "14:00" }, "extra_info": "", "week_pattern_id": 6, "cost": 0 },
                    { "id": 8, "teacher_id": 3, "start": { "day": "tuesday", "time": "14:00" }, "extra_info": "", "week_pattern_id": null, "cost": 0 }
                ] },
                { "subject_id": 20, "slots": [
                    { "id": 21, "teacher_id": 3, "start": { "day": "friday", "time": "10:00" }, "extra_info": "", "week_pattern_id": null, "cost": 0 }
                ] }
            ] }"#,
        ),
        entry(
            r#"{ "Incompatibilities": [
                {
                    "id": 9,
                    "subject_id": 2,
                    "name": "Option latin",
                    "slots": [ { "day": "monday", "time": "08:00", "duration_minutes": 60 } ],
                    "minimum_free_slots": 1,
                    "week_pattern_id": 6
                }
            ] }"#,
        ),
        entry(
            r#"{ "GroupLists": [
                {
                    "id": 11,
                    "name": "Groupes de maths",
                    "students_per_group": { "min": 1, "max": 2 },
                    "group_names": ["Groupe 1", null],
                    "filling": { "Automatic": { "excluded_students": [5] } }
                },
                {
                    "id": 13,
                    "name": "Groupes fixes",
                    "students_per_group": { "min": 1, "max": 2 },
                    "group_names": [null, null],
                    "filling": { "Prefilled": { "groups": [ { "students": [4] }, { "students": [5] } ] } }
                }
            ] }"#,
        ),
        entry(
            r#"{ "GroupListAssociations": [ { "period_id": 1, "subject_id": 2, "group_list_id": 11 } ] }"#,
        ),
        entry(
            r#"{ "Pairings": [
                { "id": 12,
                  "antecedent": { "subject_id": 2, "should_have": true },
                  "consequent": { "subject_id": 20, "should_have": true },
                  "excluded_periods": [10], "soft": true }
            ] }"#,
        ),
        entry(
            r#"{ "SlotPairings": [
                { "id": 14,
                  "antecedent": { "slot_id": 7, "should_have": true },
                  "consequent": { "slot_id": 8, "should_have": true },
                  "excluded_periods": [10], "soft": true }
            ] }"#,
        ),
        entry(
            r#"{ "Settings": {
                "global": {
                    "interrogations_per_week_min": null,
                    "interrogations_per_week_max": null,
                    "max_interrogations_per_day": null
                },
                "students": [
                    { "student_id": 4, "limits": {
                        "interrogations_per_week_min": null,
                        "interrogations_per_week_max": null,
                        "max_interrogations_per_day": null
                    } }
                ]
            } }"#,
        ),
        entry(
            r#"{ "Balancing": {
                "global": {
                    "teacher_rotation": { "soft": true },
                    "slot_rotation": { "soft": true },
                    "avoid_twice_in_a_row": { "soft": false },
                    "year_teacher_rotation": false,
                    "period_teacher_rotation": false
                },
                "subjects": [
                    { "subject_id": 2, "options": {
                        "teacher_rotation": { "soft": false },
                        "slot_rotation": { "soft": true },
                        "avoid_twice_in_a_row": { "soft": false },
                        "year_teacher_rotation": false,
                        "period_teacher_rotation": false
                    } }
                ]
            } }"#,
        ),
        entry(
            r#"{ "Colloscope": {
                "interrogations": [ { "slot_id": 7, "week_id": 43, "assigned_groups": [0] } ],
                "group_lists": [
                    { "group_list_id": 11, "students": [ { "student_id": 4, "group": 0 } ] }
                ]
            } }"#,
        ),
        entry_at(
            3,
            false,
            r#"{ "DisplayConfig": {
                "background_color": { "red": 255, "green": 255, "blue": 255 },
                "stripes_color_enabled": true,
                "stripes_color": { "red": 220, "green": 220, "blue": 230 },
                "no_interrogation_color": { "red": 140, "green": 140, "blue": 140 },
                "annotation_color_enabled": true,
                "annotation_color": { "red": 255, "green": 255, "blue": 0 },
                "incompat_violation_color_enabled": true,
                "incompat_violation_color": { "red": 255, "green": 140, "blue": 105 },
                "week_colors": [ { "week_id": 43, "color": { "red": 0, "green": 128, "blue": 0 } } ],
                "slot_orientations": [ { "slot_id": 7, "orientation": "Vertical" } ]
            } }"#,
        ),
        entry_at_version(
            3,
            r#"{ "IncompatLevels": [ { "incompat_id": 9, "level": "soft" } ] }"#,
        ),
        entry_at_version(
            3,
            r#"{ "IncompatOverrides": [
                { "period_id": 1, "student_id": 4, "incompat_id": 9, "level": "not_enforced" }
            ] }"#,
        ),
    ];
    let content = document(&entries);

    let (inner, caveats) =
        deserialize_data(&content).expect("Document with resolving references should decode");
    assert_eq!(
        caveats,
        std::collections::BTreeSet::from([Caveat::LegacyDataIgnored(
            collomatique_storage::LegacyDataIgnored::GroupListExcludedStudents {
                group_list_name: "Groupes de maths".to_string(),
            }
        )])
    );
    let _data = gate(inner);
}

// Semantic constraints (spec §4). Beyond existence, several constraints
// bear on the *state* of a referenced entity (it has interrogations, it
// runs on the row's period, a number is within its bounds…). Each gets
// its own per-constraint variant, mirroring its invariant-sweep
// counterpart so the decoder and the gate agree on semantics. As with
// the dangling-reference family, each fixture is the smallest document
// that reaches its check.

/// §4.3: every subject of a teacher has interrogations
#[test]
fn teacher_subject_without_interrogations_is_rejected() {
    let content = document(&[
        entry(&format!(
            r#"{{ "Subjects": [
                {},
                {{ "id": 20, "name": "Quidditch", "interrogation_parameters": null, "excluded_periods": [] }}
            ] }}"#,
            subject_with_interrogations(2, "Mathématiques")
        )),
        entry(
            r#"{ "Teachers": [
                { "id": 3, "surname": "Rogue", "firstname": "Severus", "tel": null, "email": null, "subjects": [20] }
            ] }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::TeacherSubjectWithoutInterrogations {
            teacher_id: 3,
            subject_id: 20
        }
    );
}

/// §4.5: an assigned student is present for the row's period
#[test]
fn assigned_student_excluded_from_the_period_is_rejected() {
    let content = document(&[
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [ { "id": 1, "weeks": [ { "id": 46, "interrogations": true, "annotation": null } ] } ]
            } }"#,
        ),
        entry(
            r#"{ "Subjects": [
                { "id": 2, "name": "Mathématiques", "interrogation_parameters": null, "excluded_periods": [] }
            ] }"#,
        ),
        entry(
            r#"{ "Students": [
                { "id": 4, "surname": "Potter", "firstname": "Harry", "tel": null, "email": null, "excluded_periods": [1] }
            ] }"#,
        ),
        entry(r#"{ "Assignments": [ { "period_id": 1, "subject_id": 2, "students": [4] } ] }"#),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::AssignedStudentExcludedFromPeriod {
            period_id: 1,
            subject_id: 2,
            student_id: 4
        }
    );
}

/// §4.7: the slot's teacher teaches the slot's subject
#[test]
fn slot_whose_teacher_does_not_teach_the_subject_is_rejected() {
    let content = document(&[
        entry(&format!(
            r#"{{ "Subjects": [ {} ] }}"#,
            subject_with_interrogations(2, "Mathématiques")
        )),
        entry(
            r#"{ "Teachers": [
                { "id": 3, "surname": "Rogue", "firstname": "Severus", "tel": null, "email": null, "subjects": [] }
            ] }"#,
        ),
        entry(
            r#"{ "Slots": [
                { "subject_id": 2, "slots": [
                    { "id": 7, "teacher_id": 3, "start": { "day": "monday", "time": "14:00" }, "extra_info": "", "week_pattern_id": null, "cost": 0 }
                ] }
            ] }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::SlotTeacherDoesNotTeachSubject {
            slot_id: 7,
            teacher_id: 3,
            subject_id: 2
        }
    );
}

/// The scheduling setup of [scheduling_entries] with the slot's start
/// time written verbatim (the subject's interrogations last 60 minutes)
fn document_with_slot_start_time(time: &str) -> String {
    let mut entries = scheduling_entries(true, false);
    entries.pop().expect("The Slots entry is pushed last");
    entries.push(entry(&format!(
        r#"{{ "Slots": [
            {{ "subject_id": 2, "slots": [
                {{ "id": 7, "teacher_id": 3, "start": {{ "day": "monday", "time": "{time}" }}, "extra_info": "", "week_pattern_id": null, "cost": 0 }}
            ] }}
        ] }}"#
    )));
    document(&entries)
}

/// §4.7: the slot plus its subject's interrogation duration stays within
/// the day
#[test]
fn slot_overflowing_the_day_is_rejected() {
    let content = document_with_slot_start_time("23:30");

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::SlotOverflowsDay { slot_id: 7 }
    );
}

/// The boundary: an interrogation ending exactly at midnight does not
/// cross it
#[test]
fn slot_ending_exactly_at_midnight_decodes() {
    let content = document_with_slot_start_time("23:00");

    let (_data, caveats) =
        deserialize_data(&content).expect("A slot ending at midnight should decode");
    assert!(caveats.is_empty());
}

/// §4.10: an association's subject has interrogations
#[test]
fn association_for_a_subject_without_interrogations_is_rejected() {
    let content = document(&[
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [ { "id": 1, "weeks": [ { "id": 47, "interrogations": true, "annotation": null } ] } ]
            } }"#,
        ),
        entry(
            r#"{ "Subjects": [
                { "id": 2, "name": "Mathématiques", "interrogation_parameters": null, "excluded_periods": [] }
            ] }"#,
        ),
        entry(SIMPLE_GROUP_LIST),
        entry(
            r#"{ "GroupListAssociations": [ { "period_id": 1, "subject_id": 2, "group_list_id": 8 } ] }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::AssociationForSubjectWithoutInterrogations {
            period_id: 1,
            subject_id: 2
        }
    );
}

/// §4.10: an association's subject runs on the association's period. The
/// subject here has interrogations, isolating the exclusion constraint
/// (a subject failing both reports the interrogations variant first).
#[test]
fn association_on_an_excluded_period_is_rejected() {
    let subject = subject_with_interrogations(2, "Mathématiques")
        .replace(r#""excluded_periods": []"#, r#""excluded_periods": [1]"#);
    let content = document(&[
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [ { "id": 1, "weeks": [ { "id": 48, "interrogations": true, "annotation": null } ] } ]
            } }"#,
        ),
        entry(&format!(r#"{{ "Subjects": [ {subject} ] }}"#)),
        entry(SIMPLE_GROUP_LIST),
        entry(
            r#"{ "GroupListAssociations": [ { "period_id": 1, "subject_id": 2, "group_list_id": 8 } ] }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::AssociationOnExcludedPeriod {
            period_id: 1,
            subject_id: 2
        }
    );
}

/// §4.12: both slots of a slot pairing belong to the same subject
#[test]
fn slot_pairing_across_subjects_is_rejected() {
    let content = document(&[
        entry(&format!(
            r#"{{ "Subjects": [ {}, {} ] }}"#,
            subject_with_interrogations(2, "Mathématiques"),
            subject_with_interrogations(20, "Physique")
        )),
        entry(
            r#"{ "Teachers": [
                { "id": 3, "surname": "Rogue", "firstname": "Severus", "tel": null, "email": null, "subjects": [2, 20] }
            ] }"#,
        ),
        entry(
            r#"{ "Slots": [
                { "subject_id": 2, "slots": [
                    { "id": 7, "teacher_id": 3, "start": { "day": "monday", "time": "14:00" }, "extra_info": "", "week_pattern_id": null, "cost": 0 }
                ] },
                { "subject_id": 20, "slots": [
                    { "id": 21, "teacher_id": 3, "start": { "day": "friday", "time": "10:00" }, "extra_info": "", "week_pattern_id": null, "cost": 0 }
                ] }
            ] }"#,
        ),
        entry(
            r#"{ "SlotPairings": [
                { "id": 14,
                  "antecedent": { "slot_id": 7, "should_have": true },
                  "consequent": { "slot_id": 21, "should_have": true },
                  "excluded_periods": [], "soft": false }
            ] }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::SlotPairingAcrossSubjects {
            rule_id: 14,
            antecedent_slot_id: 7,
            consequent_slot_id: 21
        }
    );
}

/// §4.14: a balancing override names a subject with interrogations
#[test]
fn balancing_override_for_a_subject_without_interrogations_is_rejected() {
    let content = document(&[
        entry(
            r#"{ "Subjects": [
                { "id": 2, "name": "Mathématiques", "interrogation_parameters": null, "excluded_periods": [] }
            ] }"#,
        ),
        entry(
            r#"{ "Balancing": {
                "global": {
                    "teacher_rotation": { "soft": true },
                    "slot_rotation": { "soft": true },
                    "avoid_twice_in_a_row": { "soft": false },
                    "year_teacher_rotation": false,
                    "period_teacher_rotation": false
                },
                "subjects": [
                    { "subject_id": 2, "options": {
                        "teacher_rotation": { "soft": false },
                        "slot_rotation": { "soft": true },
                        "avoid_twice_in_a_row": { "soft": false },
                        "year_teacher_rotation": false,
                        "period_teacher_rotation": false
                    } }
                ]
            } }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::BalancingForSubjectWithoutInterrogations { subject_id: 2 }
    );
}

/// §4.15: an assigned group number is within the bounds of the group
/// list associated at (the week's period, the slot's subject)
#[test]
fn interrogation_group_out_of_bounds_is_rejected() {
    let mut entries = scheduling_entries(true, false);
    entries.push(entry(
        r#"{ "GroupLists": [
            {
                "id": 8,
                "name": "Groupes",
                "students_per_group": { "min": 1, "max": 2 },
                "group_names": [null],
                "filling": { "Automatic": { "excluded_students": [] } }
            }
        ] }"#,
    ));
    entries.push(entry(
        r#"{ "GroupListAssociations": [ { "period_id": 1, "subject_id": 2, "group_list_id": 8 } ] }"#,
    ));
    entries.push(entry(
        r#"{ "Colloscope": {
            "interrogations": [ { "slot_id": 7, "week_id": 20, "assigned_groups": [1] } ],
            "group_lists": []
        } }"#,
    ));
    let content = document(&entries);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::InterrogationGroupOutOfBounds {
            slot_id: 7,
            week_id: 20,
            group: 1,
            group_count: 1
        }
    );
}

/// §4.15: with no group list associated at (period, subject), no group
/// number is valid at all — the bound is zero
#[test]
fn interrogation_group_without_an_association_is_rejected() {
    let content = scheduling_document(
        true,
        false,
        r#"{ "Colloscope": {
            "interrogations": [ { "slot_id": 7, "week_id": 20, "assigned_groups": [0] } ],
            "group_lists": []
        } }"#,
    );

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::InterrogationGroupOutOfBounds {
            slot_id: 7,
            week_id: 20,
            group: 0,
            group_count: 0
        }
    );
}

/// §4.15: a placed student is not excluded from the automatic list
#[test]
fn colloscope_placement_of_an_excluded_student_is_rejected() {
    let content = document(&[
        entry(
            r#"{ "Students": [
                { "id": 4, "surname": "Potter", "firstname": "Harry", "tel": null, "email": null, "excluded_periods": [] }
            ] }"#,
        ),
        entry(
            r#"{ "GroupLists": [
                {
                    "id": 8,
                    "name": "Groupes",
                    "students_per_group": { "min": 1, "max": 2 },
                    "group_names": [null],
                    "filling": { "Automatic": { "excluded_students": [4] } }
                }
            ] }"#,
        ),
        entry(
            r#"{ "Colloscope": {
                "interrogations": [],
                "group_lists": [
                    { "group_list_id": 8, "students": [ { "student_id": 4, "group": 0 } ] }
                ]
            } }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::ColloscopeStudentExcluded {
            group_list_id: 8,
            student_id: 4
        }
    );
}

/// §4.15: a placed student's group number is within the list's bounds
#[test]
fn colloscope_placement_group_out_of_bounds_is_rejected() {
    let content = document(&[
        entry(
            r#"{ "Students": [
                { "id": 4, "surname": "Potter", "firstname": "Harry", "tel": null, "email": null, "excluded_periods": [] }
            ] }"#,
        ),
        entry(
            r#"{ "GroupLists": [
                {
                    "id": 8,
                    "name": "Groupes",
                    "students_per_group": { "min": 1, "max": 2 },
                    "group_names": [null, null],
                    "filling": { "Automatic": { "excluded_students": [] } }
                }
            ] }"#,
        ),
        entry(
            r#"{ "Colloscope": {
                "interrogations": [],
                "group_lists": [
                    { "group_list_id": 8, "students": [ { "student_id": 4, "group": 2 } ] }
                ]
            } }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::ColloscopeStudentGroupOutOfBounds {
            group_list_id: 8,
            student_id: 4,
            group: 2,
            group_count: 2
        }
    );
}

/// Cell condition 1 of §4.15: an interrogation on a week whose period
/// the slot's subject excludes lands on a nonexistent cell
#[test]
fn colloscope_row_on_a_week_of_an_excluded_period_is_rejected() {
    let subject = subject_with_interrogations(2, "Mathématiques")
        .replace(r#""excluded_periods": []"#, r#""excluded_periods": [10]"#);
    let content = document(&[
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [
                    { "id": 1, "weeks": [ { "id": 49, "interrogations": true, "annotation": null } ] },
                    { "id": 10, "weeks": [ { "id": 50, "interrogations": true, "annotation": null } ] }
                ]
            } }"#,
        ),
        entry(&format!(r#"{{ "Subjects": [ {subject} ] }}"#)),
        entry(
            r#"{ "Teachers": [
                { "id": 3, "surname": "Rogue", "firstname": "Severus", "tel": null, "email": null, "subjects": [2] }
            ] }"#,
        ),
        entry(
            r#"{ "Slots": [
                { "subject_id": 2, "slots": [
                    { "id": 7, "teacher_id": 3, "start": { "day": "monday", "time": "14:00" }, "extra_info": "", "week_pattern_id": null, "cost": 0 }
                ] }
            ] }"#,
        ),
        // Week 50 is the single week of period 10, which subject 2 excludes.
        entry(
            r#"{ "Colloscope": {
                "interrogations": [ { "slot_id": 7, "week_id": 50, "assigned_groups": [] } ],
                "group_lists": []
            } }"#,
        ),
    ]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::InvalidInterrogationCell {
            slot_id: 7,
            week_id: 50
        }
    );
}

// The three tests below cover decoder variants that predate this test
// corpus: the diagnostics existed but nothing pinned them.

#[test]
fn assignments_row_on_an_unknown_period_is_rejected() {
    let content = document(&[entry(
        r#"{ "Assignments": [ { "period_id": 99, "subject_id": 2, "students": [] } ] }"#,
    )]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::UnknownPeriodInAssignments(99)
    );
}

#[test]
fn group_list_with_wrong_prefilled_group_count_is_rejected() {
    // One group name but two prefilled groups: the (params, filling)
    // pair is internally inconsistent.
    let content = document(&[entry(
        r#"{ "GroupLists": [
            {
                "id": 8,
                "name": "Groupes",
                "students_per_group": { "min": 1, "max": 2 },
                "group_names": [null],
                "filling": { "Prefilled": { "groups": [ { "students": [] }, { "students": [] } ] } }
            }
        ] }"#,
    )]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::InconsistentGroupList(8)
    );
}

#[test]
fn slot_pairing_naming_one_slot_twice_is_inconsistent() {
    // The internal seal runs before the existence checks, like the
    // pairings block: the slot does not even have to exist.
    let content = document(&[entry(
        r#"{ "SlotPairings": [
            { "id": 14,
              "antecedent": { "slot_id": 7, "should_have": true },
              "consequent": { "slot_id": 7, "should_have": true },
              "excluded_periods": [], "soft": false }
        ] }"#,
    )]);

    assert_eq!(
        expect_decode_error(&content),
        DecodeError::InconsistentSlotPairingRule(14)
    );
}

#[test]
fn colloscope_week_id_out_of_64_bits_is_rejected() {
    // A week id wider than the id type is a malformed block, caught by
    // serde before any referential check. Distinct from
    // `colloscope_row_on_unknown_week_is_rejected`, which uses an in-width
    // id that simply names no week and is caught by the placement check.
    let content = scheduling_document(
        true,
        false,
        r#"{ "Colloscope": {
            "interrogations": [ { "slot_id": 7, "week_id": 18446744073709551616, "assigned_groups": [] } ],
            "group_lists": []
        } }"#,
    );

    let error = expect_decode_error(&content);
    let DecodeError::IllformedBlock { block, detail } = error else {
        panic!("The error should be IllformedBlock, got {error:?}");
    };
    assert_eq!(block, "Colloscope");
    assert!(
        detail.contains("u64"),
        "The serde diagnostics should name the expected width, got {detail:?}"
    );
}

/// A week with no `id` is not a week: the field is required, like every
/// other field of every record
#[test]
fn a_week_without_an_id_is_rejected() {
    let content = document(&[entry(
        r#"{ "GeneralPlanning": {
            "first_week": null,
            "periods": [ { "id": 1, "weeks": [ { "interrogations": true, "annotation": null } ] } ]
        } }"#,
    )]);

    let error = expect_decode_error(&content);
    let DecodeError::IllformedBlock { block, detail } = error else {
        panic!("The error should be IllformedBlock, got {error:?}");
    };
    assert_eq!(block, "GeneralPlanning");
    assert!(
        detail.contains("id"),
        "The diagnostics should name the missing field, got {detail:?}"
    );
}

const DEFAULT_EXPORT_SETTINGS_BLOCK: &str = r#"{ "ExportSettings": {
    "global": {
        "teacher_name_format": "SurnameOnly",
        "student_name_format": "SurnameAndFirstname"
    },
    "colloscope_enabled": true,
    "all_groups_enabled": true,
    "per_group_list_enabled": true,
    "colloscope_config": {
        "sheet_name": "Colloscope",
        "extra_info_column_enabled": true,
        "extra_info_column_name": "Info",
        "teacher_email_enabled": true,
        "teacher_email": "Contact",
        "teacher_tel_enabled": false,
        "teacher_tel": "",
        "orientation": "Landscape",
        "display_periods": true,
        "display_week_dates": true,
        "display_annotations": true
    },
    "all_groups_config": {
        "sheet_name": "Tous les groupes",
        "orientation": null,
        "show_emails": true,
        "show_tel": false
    },
    "per_group_list_config": {
        "orientation": "Portrait",
        "show_emails": true,
        "show_tel": false,
        "center_vertically": false
    }
} }"#;

const LEGACY_DEFAULT_EXPORT_CONFIG_BLOCK: &str = r#"{ "ExportConfig": {
    "global": {
        "background_color": { "red": 255, "green": 255, "blue": 255 },
        "stripes_color_enabled": true,
        "stripes_color": { "red": 220, "green": 220, "blue": 230 }
    },
    "colloscope_enabled": true,
    "all_groups_enabled": true,
    "automatic_groups_enabled": false,
    "prefilled_groups_enabled": false,
    "per_group_list_enabled": true,
    "colloscope_config": {
        "sheet_name": "Colloscope",
        "extra_info_column_enabled": true,
        "extra_info_column_name": "Info",
        "teacher_email_enabled": true,
        "teacher_email": "Contact",
        "teacher_tel_enabled": false,
        "teacher_tel": "",
        "orientation": "Landscape",
        "display_week_dates": true,
        "display_annotations": true,
        "no_interrogation_color": { "red": 140, "green": 140, "blue": 140 },
        "annotation_color_enabled": true,
        "annotation_color": { "red": 255, "green": 255, "blue": 0 },
        "extra_colors": []
    },
    "all_groups_config": {
        "sheet_name": "Tous les groupes",
        "orientation": null,
        "show_emails": true,
        "show_tel": false
    },
    "automatic_groups_config": {
        "sheet_name": "Groupes automatiques",
        "orientation": null,
        "show_emails": true,
        "show_tel": false
    },
    "prefilled_groups_config": {
        "sheet_name": "Groupes préremplis",
        "orientation": null,
        "show_emails": true,
        "show_tel": false
    },
    "per_group_list_config": {
        "orientation": "Portrait",
        "show_emails": true,
        "show_tel": false,
        "center_vertically": false
    }
} }"#;

#[test]
fn export_settings_round_trips_with_canonical_envelope() {
    let content = document(&[entry_at(
        3,
        false,
        r#"{ "ExportSettings": {
            "global": {
                "teacher_name_format": "InitialSurname",
                "student_name_format": "FirstnameOnly"
            },
            "colloscope_enabled": false,
            "all_groups_enabled": true,
            "per_group_list_enabled": false,
            "colloscope_config": {
                "sheet_name": "Feuille colles",
                "extra_info_column_enabled": false,
                "extra_info_column_name": "Salle",
                "teacher_email_enabled": false,
                "teacher_email": "Email",
                "teacher_tel_enabled": true,
                "teacher_tel": "Tél",
                "orientation": "Portrait",
                "display_periods": false,
                "display_week_dates": false,
                "display_annotations": false
            },
            "all_groups_config": {
                "sheet_name": "Tous",
                "orientation": "Landscape",
                "show_emails": false,
                "show_tel": true
            },
            "per_group_list_config": {
                "orientation": "Landscape",
                "show_emails": false,
                "show_tel": true,
                "center_vertically": true
            }
        } }"#,
    )]);

    let (inner, caveats) = deserialize_data(&content).expect("The document should decode");
    assert!(caveats.is_empty());
    let data = gate(inner);
    let ec = &data.get_inner_data().export_config;
    assert_eq!(
        ec.global.teacher_name_format,
        collomatique_state_colloscopes::export_config::TeacherNameFormat::InitialSurname
    );
    assert_eq!(
        ec.global.student_name_format,
        collomatique_state_colloscopes::export_config::StudentNameFormat::FirstnameOnly
    );
    assert!(!ec.colloscope_enabled);
    assert!(ec.all_groups_enabled);
    assert!(!ec.colloscope_config.display_periods);
    assert_eq!(ec.colloscope_config.sheet_name, "Feuille colles");
    assert!(ec.per_group_list_config.center_vertically);

    let reserialized =
        serialize_data(data.get_inner_data()).expect("The document should be writable");
    let value: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    let entries = value["entries"].as_array().expect("entries is an array");
    assert!(
        entries
            .iter()
            .all(|e| e["content"].get("ExportConfig").is_none()),
        "spec-3 writer must never emit legacy ExportConfig"
    );
    let settings_entry = entries
        .iter()
        .find(|e| e["content"].get("ExportSettings").is_some())
        .expect("ExportSettings block should be present");
    assert_eq!(settings_entry["minimum_spec_version"], serde_json::json!(3));
    assert_eq!(settings_entry["needed_entry"], serde_json::json!(false));
    assert_eq!(
        settings_entry["content"]["ExportSettings"]["global"],
        serde_json::json!({
            "teacher_name_format": "InitialSurname",
            "student_name_format": "FirstnameOnly"
        })
    );
    assert_eq!(
        settings_entry["content"]["ExportSettings"]["colloscope_config"]["display_periods"],
        serde_json::json!(false)
    );

    let (decoded_again, caveats_again) =
        deserialize_data(&reserialized).expect("Reserialized document should decode");
    assert!(caveats_again.is_empty());
    assert_eq!(gate(decoded_again), data);
    assert_eq!(
        serialize_data(data.get_inner_data()).expect("still writable"),
        reserialized
    );
}

#[test]
fn export_settings_is_omitted_when_default() {
    let absent = document(&[]);
    let (inner_absent, caveats_absent) =
        deserialize_data(&absent).expect("Empty document should decode");
    assert!(caveats_absent.is_empty());
    let data_absent = gate(inner_absent);
    assert_eq!(
        data_absent.get_inner_data().export_config,
        collomatique_state_colloscopes::export_config::ExportConfig::default()
    );

    let explicit_default = document(&[entry_at(3, false, DEFAULT_EXPORT_SETTINGS_BLOCK)]);
    let (inner_explicit, caveats_explicit) =
        deserialize_data(&explicit_default).expect("Explicit default block should decode");
    assert!(caveats_explicit.is_empty());
    let data_explicit = gate(inner_explicit);
    assert_eq!(data_explicit, data_absent);

    let reserialized = serialize_data(data_explicit.get_inner_data()).expect("Should be writable");
    let value: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    assert!(
        value["entries"]
            .as_array()
            .expect("entries is an array")
            .iter()
            .all(|e| e["content"].get("ExportSettings").is_none())
    );
}

#[test]
fn export_settings_rejects_missing_and_unknown_fields() {
    let missing_field = document(&[entry_at(
        3,
        false,
        r#"{ "ExportSettings": { "colloscope_enabled": false } }"#,
    )]);
    let error = expect_decode_error(&missing_field);
    let DecodeError::IllformedBlock { block, .. } = error else {
        panic!("The error should be IllformedBlock, got {error:?}");
    };
    assert_eq!(block, "ExportSettings");

    let unknown_field = document(&[entry_at(
        3,
        false,
        &DEFAULT_EXPORT_SETTINGS_BLOCK.replace(
            r#""colloscope_enabled": true,"#,
            r#""colloscope_enabled": true, "extra": 1,"#,
        ),
    )]);
    let error = expect_decode_error(&unknown_field);
    let DecodeError::IllformedBlock { block, .. } = error else {
        panic!("The error should be IllformedBlock, got {error:?}");
    };
    assert_eq!(block, "ExportSettings");
}

#[test]
fn legacy_spec2_export_config_migrates_fully_and_reserializes_to_spec3() {
    use collomatique_state_colloscopes::display_config::{Color, DisplayPalette};
    use collomatique_state_colloscopes::export_config::{
        PageOrientation, StudentNameFormat, TeacherNameFormat,
    };

    let content = document(&[
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [
                    { "id": 1, "weeks": [
                        { "id": 20, "interrogations": true, "annotation": "DS" },
                        { "id": 21, "interrogations": true, "annotation": null },
                        { "id": 22, "interrogations": false, "annotation": "Vacances" },
                        { "id": 23, "interrogations": true, "annotation": "DS" }
                    ] }
                ]
            } }"#,
        ),
        entry(
            r#"{ "ExportConfig": {
                "global": {
                    "background_color": { "red": 240, "green": 240, "blue": 255 },
                    "stripes_color_enabled": false,
                    "stripes_color": { "red": 200, "green": 200, "blue": 200 }
                },
                "colloscope_enabled": false,
                "all_groups_enabled": true,
                "automatic_groups_enabled": true,
                "prefilled_groups_enabled": false,
                "per_group_list_enabled": true,
                "colloscope_config": {
                    "sheet_name": "Colloscope 2025",
                    "extra_info_column_enabled": false,
                    "extra_info_column_name": "Salle",
                    "teacher_email_enabled": true,
                    "teacher_email": "Courriel",
                    "teacher_tel_enabled": true,
                    "teacher_tel": "Tél",
                    "orientation": "Portrait",
                    "display_week_dates": false,
                    "display_annotations": true,
                    "no_interrogation_color": { "red": 120, "green": 120, "blue": 120 },
                    "annotation_color_enabled": false,
                    "annotation_color": { "red": 250, "green": 220, "blue": 10 },
                    "extra_colors": [
                        { "name": "DS", "color": { "red": 255, "green": 200, "blue": 200 } },
                        { "name": "Orphan", "color": { "red": 1, "green": 2, "blue": 3 } },
                        { "name": "Vacances", "color": { "red": 0, "green": 128, "blue": 0 } }
                    ]
                },
                "all_groups_config": {
                    "sheet_name": "Groupes",
                    "orientation": "Portrait",
                    "show_emails": false,
                    "show_tel": true
                },
                "automatic_groups_config": {
                    "sheet_name": "Groupes automatiques",
                    "orientation": null,
                    "show_emails": true,
                    "show_tel": false
                },
                "prefilled_groups_config": {
                    "sheet_name": "Groupes préremplis",
                    "orientation": null,
                    "show_emails": true,
                    "show_tel": false
                },
                "per_group_list_config": {
                    "orientation": "Landscape",
                    "show_emails": false,
                    "show_tel": true,
                    "center_vertically": true
                }
            } }"#,
        ),
    ]);

    let (inner, caveats) = deserialize_data(&content).expect("Legacy spec-2 file should decode");
    assert_eq!(
        caveats,
        std::collections::BTreeSet::from([Caveat::LegacyDataIgnored(
            collomatique_storage::LegacyDataIgnored::SplitGroupExportSheets
        )])
    );
    let data = gate(inner);
    let inner = data.get_inner_data();

    // Palette fields migrated; incompat violation color takes its default.
    let default_palette = DisplayPalette::default();
    assert_eq!(
        inner.display_config.palette,
        DisplayPalette {
            background_color: Color {
                red: 240,
                green: 240,
                blue: 255
            },
            stripes_color_enabled: false,
            stripes_color: Color {
                red: 200,
                green: 200,
                blue: 200
            },
            no_interrogation_color: Color {
                red: 120,
                green: 120,
                blue: 120
            },
            annotation_color_enabled: false,
            annotation_color: Color {
                red: 250,
                green: 220,
                blue: 10
            },
            incompat_violation_color_enabled: default_palette.incompat_violation_color_enabled,
            incompat_violation_color: default_palette.incompat_violation_color,
        }
    );

    // `extra_colors` migrated onto matching weeks; unannotated week 21 skipped;
    // orphan key "Orphan" ignored.
    let week_colors: Vec<_> = inner
        .display_config
        .week_colors
        .iter()
        .map(|(w, c)| (w.inner(), *c))
        .collect();
    assert_eq!(
        week_colors,
        vec![
            (
                20,
                Color {
                    red: 255,
                    green: 200,
                    blue: 200
                }
            ),
            (
                22,
                Color {
                    red: 0,
                    green: 128,
                    blue: 0
                }
            ),
            (
                23,
                Color {
                    red: 255,
                    green: 200,
                    blue: 200
                }
            ),
        ]
    );
    assert!(inner.display_config.slot_orientations.is_empty());

    // Pure export settings migrated with spec-3 defaults for new options.
    assert_eq!(
        inner.export_config.global.teacher_name_format,
        TeacherNameFormat::SurnameOnly
    );
    assert_eq!(
        inner.export_config.global.student_name_format,
        StudentNameFormat::SurnameAndFirstname
    );
    assert!(!inner.export_config.colloscope_enabled);
    assert!(inner.export_config.all_groups_enabled);
    assert_eq!(inner.export_config.all_groups_config.sheet_name, "Groupes");
    assert_eq!(
        inner.export_config.colloscope_config.sheet_name,
        "Colloscope 2025"
    );
    assert_eq!(
        inner.export_config.colloscope_config.orientation,
        PageOrientation::Portrait
    );
    assert!(inner.export_config.colloscope_config.display_periods);
    assert!(!inner.export_config.colloscope_config.display_week_dates);
    assert!(inner.export_config.per_group_list_config.center_vertically);

    // Re-encoding writes canonical spec 3 (`DisplayConfig` + `ExportSettings`),
    // never the superseded `ExportConfig`.
    let reserialized = serialize_data(inner).expect("Migrated document should be writable");
    let value: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    let entries = value["entries"].as_array().expect("entries is an array");
    assert!(
        entries
            .iter()
            .all(|e| e["content"].get("ExportConfig").is_none())
    );
    assert!(
        entries
            .iter()
            .any(|e| e["content"].get("DisplayConfig").is_some()
                && e["minimum_spec_version"] == serde_json::json!(3)
                && e["needed_entry"] == serde_json::json!(false))
    );
    assert!(
        entries
            .iter()
            .any(|e| e["content"].get("ExportSettings").is_some()
                && e["minimum_spec_version"] == serde_json::json!(3)
                && e["needed_entry"] == serde_json::json!(false))
    );

    let (reloaded, reloaded_caveats) =
        deserialize_data(&reserialized).expect("Re-encoded spec-3 document should decode");
    assert!(reloaded_caveats.is_empty());
    assert_eq!(gate(reloaded), data);
}

#[test]
fn legacy_spec2_export_config_with_only_defaults_or_orphan_extra_colors_omits_spec3_blocks() {
    // A spec-2 ExportConfig identical to defaults except an orphan extra_colors
    // entry matching no week migrates to default DisplayConfig + default
    // ExportSettings, so both blocks are omitted on canonical re-serialization.
    let legacy_with_orphan = LEGACY_DEFAULT_EXPORT_CONFIG_BLOCK.replace(
        r#""extra_colors": []"#,
        r#""extra_colors": [ { "name": "Introuvable", "color": { "red": 10, "green": 20, "blue": 30 } } ]"#,
    );
    let content = document(&[entry(&legacy_with_orphan)]);
    let (inner, caveats) = deserialize_data(&content).expect("Legacy spec-2 file should decode");
    assert!(caveats.is_empty());
    let data = gate(inner);
    assert_eq!(
        data.get_inner_data().display_config,
        collomatique_state_colloscopes::display_config::DisplayConfig::default()
    );
    assert_eq!(
        data.get_inner_data().export_config,
        collomatique_state_colloscopes::export_config::ExportConfig::default()
    );

    let reserialized = serialize_data(data.get_inner_data()).expect("Should be writable");
    let value: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    assert_eq!(value["entries"], serde_json::json!([]));

    // A spec-2 ExportConfig with only a non-default export field (and default
    // palette) re-encodes with `ExportSettings` only, omitting `DisplayConfig`.
    let legacy_export_only = LEGACY_DEFAULT_EXPORT_CONFIG_BLOCK.replace(
        r#""colloscope_enabled": true"#,
        r#""colloscope_enabled": false"#,
    );
    let (inner_export, caveats_export) =
        deserialize_data(&document(&[entry(&legacy_export_only)])).expect("Should decode");
    assert!(caveats_export.is_empty());
    let data_export = gate(inner_export);
    let reserialized_export =
        serialize_data(data_export.get_inner_data()).expect("Should be writable");
    let value_export: serde_json::Value = serde_json::from_str(&reserialized_export).unwrap();
    let entries_export = value_export["entries"].as_array().unwrap();
    assert_eq!(entries_export.len(), 1);
    assert!(entries_export[0]["content"].get("ExportSettings").is_some());
}

#[test]
fn legacy_export_config_conflicts_with_display_config_and_export_settings_in_any_order() {
    let legacy_entry = entry(LEGACY_DEFAULT_EXPORT_CONFIG_BLOCK);
    let display_entry = entry_at(
        3,
        false,
        &format!(r#"{{ "DisplayConfig": {DEFAULT_DISPLAY_CONFIG_PAYLOAD} }}"#),
    );
    let settings_entry = entry_at(3, false, DEFAULT_EXPORT_SETTINGS_BLOCK);

    // ExportConfig + DisplayConfig (both orders)
    for entries in [
        vec![legacy_entry.clone(), display_entry.clone()],
        vec![display_entry.clone(), legacy_entry.clone()],
    ] {
        assert_eq!(
            expect_decode_error(&document(&entries)),
            DecodeError::ConflictingBlocks {
                first: "ExportConfig",
                second: "DisplayConfig",
            }
        );
    }

    // ExportConfig + ExportSettings (both orders)
    for entries in [
        vec![legacy_entry.clone(), settings_entry.clone()],
        vec![settings_entry.clone(), legacy_entry.clone()],
    ] {
        assert_eq!(
            expect_decode_error(&document(&entries)),
            DecodeError::ConflictingBlocks {
                first: "ExportConfig",
                second: "ExportSettings",
            }
        );
    }

    // All three together (independent of JSON order, DisplayConfig is reported first)
    for entries in [
        vec![
            legacy_entry.clone(),
            display_entry.clone(),
            settings_entry.clone(),
        ],
        vec![
            settings_entry.clone(),
            display_entry.clone(),
            legacy_entry.clone(),
        ],
        vec![
            settings_entry.clone(),
            legacy_entry.clone(),
            display_entry.clone(),
        ],
    ] {
        assert_eq!(
            expect_decode_error(&document(&entries)),
            DecodeError::ConflictingBlocks {
                first: "ExportConfig",
                second: "DisplayConfig",
            }
        );
    }
}

#[test]
fn unified_group_lists_round_trips_with_canonical_envelope() {
    let content = document(&[
        entry(
            r#"{ "Students": [
                { "id": 5, "surname": "Potter", "firstname": "Harry", "tel": null, "email": null, "excluded_periods": [] },
                { "id": 6, "surname": "Granger", "firstname": "Hermione", "tel": null, "email": null, "excluded_periods": [] }
            ] }"#,
        ),
        entry_at(
            3,
            true,
            r#"{ "UnifiedGroupLists": [
                {
                    "id": 10,
                    "name": "Groupes de maths",
                    "students_per_group": { "min": 2, "max": 3 },
                    "group_names": ["Gryffondor", null]
                },
                {
                    "id": 11,
                    "name": "Groupes de physique",
                    "students_per_group": { "min": 1, "max": 2 },
                    "group_names": [null, null]
                }
            ] }"#,
        ),
        entry(
            r#"{ "Colloscope": {
                "interrogations": [],
                "group_lists": [
                    { "group_list_id": 10, "students": [{ "student_id": 5, "group": 0 }, { "student_id": 6, "group": 1 }] },
                    { "group_list_id": 11, "students": [{ "student_id": 5, "group": 1 }] }
                ]
            } }"#,
        ),
    ]);

    let (inner, caveats) = deserialize_data(&content).expect("UnifiedGroupLists should decode");
    assert!(caveats.is_empty());
    let data = gate(inner);
    assert_eq!(
        data.get_inner_data()
            .params
            .group_lists
            .group_list_map
            .len(),
        2
    );

    let reserialized =
        serialize_data(data.get_inner_data()).expect("The document should be writable");
    let value: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    let entries = value["entries"].as_array().unwrap();
    assert!(
        entries
            .iter()
            .all(|e| e["content"].get("GroupLists").is_none()),
        "spec-3 writer must never emit legacy GroupLists"
    );
    let unified_entry = entries
        .iter()
        .find(|e| e["content"].get("UnifiedGroupLists").is_some())
        .expect("UnifiedGroupLists block should be present");
    assert_eq!(unified_entry["minimum_spec_version"], serde_json::json!(3));
    assert_eq!(unified_entry["needed_entry"], serde_json::json!(true));

    let (decoded_again, caveats_again) =
        deserialize_data(&reserialized).expect("Reserialized document should decode");
    assert!(caveats_again.is_empty());
    assert_eq!(gate(decoded_again), data);
    assert_eq!(
        serialize_data(data.get_inner_data()).expect("still writable"),
        reserialized
    );
}

#[test]
fn unified_group_lists_is_omitted_when_empty() {
    let explicit_empty = document(&[entry_at(3, true, r#"{ "UnifiedGroupLists": [] }"#)]);
    let (inner, caveats) = deserialize_data(&explicit_empty).expect("Empty block should decode");
    assert!(caveats.is_empty());
    let data = gate(inner);
    let reserialized = serialize_data(data.get_inner_data()).expect("Should be writable");
    let value: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    assert_eq!(value["entries"], serde_json::json!([]));
}

#[test]
fn unified_group_lists_rejects_missing_and_unknown_fields_including_filling() {
    let with_filling = document(&[entry_at(
        3,
        true,
        r#"{ "UnifiedGroupLists": [{
            "id": 10,
            "name": "Liste",
            "students_per_group": { "min": 1, "max": 2 },
            "group_names": [],
            "filling": { "Automatic": { "excluded_students": [] } }
        }] }"#,
    )]);
    let DecodeError::IllformedBlock { block, .. } = expect_decode_error(&with_filling) else {
        panic!("expected IllformedBlock");
    };
    assert_eq!(block, "UnifiedGroupLists");

    let missing_group_names = document(&[entry_at(
        3,
        true,
        r#"{ "UnifiedGroupLists": [{
            "id": 10,
            "name": "Liste",
            "students_per_group": { "min": 1, "max": 2 }
        }] }"#,
    )]);
    let DecodeError::IllformedBlock { block, .. } = expect_decode_error(&missing_group_names)
    else {
        panic!("expected IllformedBlock");
    };
    assert_eq!(block, "UnifiedGroupLists");
}

#[test]
fn legacy_group_lists_and_unified_group_lists_conflict_in_any_order() {
    let legacy = entry(r#"{ "GroupLists": [] }"#);
    let unified = entry_at(3, true, r#"{ "UnifiedGroupLists": [] }"#);
    for entries in [vec![legacy.clone(), unified.clone()], vec![unified, legacy]] {
        assert_eq!(
            expect_decode_error(&document(&entries)),
            DecodeError::ConflictingBlocks {
                first: "GroupLists",
                second: "UnifiedGroupLists",
            }
        );
    }
}

#[test]
fn legacy_spec2_prefilled_group_list_migrates_without_caveat_and_moves_placements_to_colloscope() {
    let content = document(&[
        entry(
            r#"{ "Students": [
                { "id": 5, "surname": "Potter", "firstname": "Harry", "tel": null, "email": null, "excluded_periods": [] },
                { "id": 6, "surname": "Granger", "firstname": "Hermione", "tel": null, "email": null, "excluded_periods": [] }
            ] }"#,
        ),
        entry(
            r#"{ "GroupLists": [{
                "id": 10,
                "name": "Préremplie",
                "students_per_group": { "min": 1, "max": 2 },
                "group_names": ["A", "B"],
                "filling": {
                    "Prefilled": {
                        "groups": [
                            { "students": [5] },
                            { "students": [6] }
                        ]
                    }
                }
            }] }"#,
        ),
    ]);

    let (inner, caveats) = deserialize_data(&content).expect("Legacy prefilled should decode");
    assert!(caveats.is_empty(), "prefilled migration must emit 0 caveat");
    let data = gate(inner);

    let placements: Vec<(u64, u32)> = data
        .get_inner_data()
        .colloscope
        .group_lists_iter()
        .flat_map(|(_gl, map)| map.iter().map(|(s, &g)| (s.inner(), g)))
        .collect();
    assert_eq!(placements, vec![(5, 0), (6, 1)]);

    let reserialized = serialize_data(data.get_inner_data()).expect("Should write spec 3");
    let value: serde_json::Value = serde_json::from_str(&reserialized).unwrap();
    let entries = value["entries"].as_array().unwrap();
    assert!(
        entries
            .iter()
            .any(|e| e["content"].get("UnifiedGroupLists").is_some())
    );
    assert!(
        entries
            .iter()
            .any(|e| e["content"].get("Colloscope").is_some())
    );
    assert!(
        entries
            .iter()
            .all(|e| e["content"].get("GroupLists").is_none())
    );

    let (reloaded, reloaded_caveats) = deserialize_data(&reserialized).expect("Should reload");
    assert!(reloaded_caveats.is_empty());
    assert_eq!(gate(reloaded), data);
}

#[test]
fn legacy_spec2_automatic_group_list_caveat_depends_on_concerned_students_match() {
    use collomatique_storage::LegacyDataIgnored;

    let base_entries = vec![
        entry(
            r#"{ "GeneralPlanning": {
                "first_week": null,
                "periods": [{ "id": 1, "weeks": [{ "id": 2, "interrogations": true, "annotation": null }] }]
            } }"#,
        ),
        entry(
            r#"{ "Subjects": [{
                "id": 3,
                "name": "Maths",
                "interrogation_parameters": {
                    "students_per_group": { "min": 1, "max": 2 },
                    "groups_per_interrogation": { "min": 1, "max": 1 },
                    "duration_minutes": 60,
                    "take_duration_into_account": true,
                    "periodicity": { "ExactlyPeriodic": { "periodicity_in_weeks": 1 } }
                },
                "excluded_periods": []
            }] }"#,
        ),
        entry(
            r#"{ "Students": [
                { "id": 5, "surname": "Potter", "firstname": "Harry", "tel": null, "email": null, "excluded_periods": [] },
                { "id": 6, "surname": "Granger", "firstname": "Hermione", "tel": null, "email": null, "excluded_periods": [] }
            ] }"#,
        ),
        // Only student 5 is enrolled in Maths on period 1 => S(L) = {5}.
        entry(r#"{ "Assignments": [{ "period_id": 1, "subject_id": 3, "students": [5] }] }"#),
        entry(
            r#"{ "GroupListAssociations": [{ "period_id": 1, "subject_id": 3, "group_list_id": 10 }] }"#,
        ),
    ];

    // Case 1: excluded_students = [6] => All \ {6} = {5} == S(L) => NO caveat.
    let mut matching_entries = base_entries.clone();
    matching_entries.push(entry(
        r#"{ "GroupLists": [{
            "id": 10,
            "name": "Maths auto",
            "students_per_group": { "min": 1, "max": 2 },
            "group_names": [null],
            "filling": { "Automatic": { "excluded_students": [6] } }
        }] }"#,
    ));
    let (inner_match, caveats_match) =
        deserialize_data(&document(&matching_entries)).expect("Matching legacy should decode");
    let _ = gate(inner_match);
    assert!(
        caveats_match.is_empty(),
        "no caveat when (All \\ excluded) == S(L), got {caveats_match:?}"
    );

    // Case 2: excluded_students = [] => All \ {} = {5, 6} != {5} == S(L) => caveat!
    let mut mismatch_entries = base_entries;
    mismatch_entries.push(entry(
        r#"{ "GroupLists": [{
            "id": 10,
            "name": "Maths auto",
            "students_per_group": { "min": 1, "max": 2 },
            "group_names": [null],
            "filling": { "Automatic": { "excluded_students": [] } }
        }] }"#,
    ));
    let (inner_mismatch, caveats_mismatch) =
        deserialize_data(&document(&mismatch_entries)).expect("Mismatch legacy should decode");
    let data = gate(inner_mismatch);
    assert_eq!(
        caveats_mismatch,
        std::collections::BTreeSet::from([Caveat::LegacyDataIgnored(
            LegacyDataIgnored::GroupListExcludedStudents {
                group_list_name: "Maths auto".to_string(),
            }
        )])
    );

    // Re-serializing into spec 3 drops the caveat on reload.
    let reserialized = serialize_data(data.get_inner_data()).expect("Should serialize to spec 3");
    let (reloaded, caveats_reloaded) =
        deserialize_data(&reserialized).expect("Reserialized should decode");
    assert!(caveats_reloaded.is_empty());
    assert_eq!(gate(reloaded), data);
}

#[test]
fn legacy_spec2_export_config_split_sheets_migration_priority_and_caveats() {
    use collomatique_storage::LegacyDataIgnored;

    let make_legacy = |all: bool, auto: bool, prefilled: bool| {
        document(&[entry(&format!(
            r#"{{ "ExportConfig": {{
                "global": {{
                    "background_color": {{ "red": 255, "green": 255, "blue": 255 }},
                    "stripes_color_enabled": true,
                    "stripes_color": {{ "red": 220, "green": 220, "blue": 230 }}
                }},
                "colloscope_enabled": true,
                "all_groups_enabled": {all},
                "automatic_groups_enabled": {auto},
                "prefilled_groups_enabled": {prefilled},
                "per_group_list_enabled": true,
                "colloscope_config": {{
                    "sheet_name": "Colloscope",
                    "extra_info_column_enabled": true,
                    "extra_info_column_name": "Info",
                    "teacher_email_enabled": true,
                    "teacher_email": "Contact",
                    "teacher_tel_enabled": false,
                    "teacher_tel": "",
                    "orientation": "Landscape",
                    "display_week_dates": true,
                    "display_annotations": true,
                    "no_interrogation_color": {{ "red": 140, "green": 140, "blue": 140 }},
                    "annotation_color_enabled": true,
                    "annotation_color": {{ "red": 255, "green": 255, "blue": 0 }},
                    "extra_colors": []
                }},
                "all_groups_config": {{
                    "sheet_name": "Feuille Tous",
                    "orientation": null,
                    "show_emails": true,
                    "show_tel": false
                }},
                "automatic_groups_config": {{
                    "sheet_name": "Feuille Auto",
                    "orientation": "Portrait",
                    "show_emails": false,
                    "show_tel": true
                }},
                "prefilled_groups_config": {{
                    "sheet_name": "Feuille Prefilled",
                    "orientation": "Landscape",
                    "show_emails": true,
                    "show_tel": true
                }},
                "per_group_list_config": {{
                    "orientation": "Portrait",
                    "show_emails": true,
                    "show_tel": false,
                    "center_vertically": false
                }}
            }} }}"#
        ))])
    };

    // 1. Neither split enabled -> no caveat, all_groups_enabled preserved.
    let (inner, caveats) = deserialize_data(&make_legacy(false, false, false)).unwrap();
    assert!(caveats.is_empty());
    assert!(!inner.export_config.all_groups_enabled);
    assert_eq!(
        inner.export_config.all_groups_config.sheet_name,
        "Feuille Tous"
    );

    // 2. all_groups_enabled + prefilled -> keeps all_groups_config + caveat.
    let (inner, caveats) = deserialize_data(&make_legacy(true, false, true)).unwrap();
    assert_eq!(
        caveats,
        std::collections::BTreeSet::from([Caveat::LegacyDataIgnored(
            LegacyDataIgnored::SplitGroupExportSheets
        )])
    );
    assert!(inner.export_config.all_groups_enabled);
    assert_eq!(
        inner.export_config.all_groups_config.sheet_name,
        "Feuille Tous"
    );

    // 3. all_groups_enabled=false, only automatic -> takes automatic_groups_config + caveat.
    let (inner, caveats) = deserialize_data(&make_legacy(false, true, false)).unwrap();
    assert_eq!(
        caveats,
        std::collections::BTreeSet::from([Caveat::LegacyDataIgnored(
            LegacyDataIgnored::SplitGroupExportSheets
        )])
    );
    assert!(inner.export_config.all_groups_enabled);
    assert_eq!(
        inner.export_config.all_groups_config.sheet_name,
        "Feuille Auto"
    );

    // 4. all_groups_enabled=false, both prefilled & automatic -> prefilled wins + caveat.
    let (inner, caveats) = deserialize_data(&make_legacy(false, true, true)).unwrap();
    assert_eq!(
        caveats,
        std::collections::BTreeSet::from([Caveat::LegacyDataIgnored(
            LegacyDataIgnored::SplitGroupExportSheets
        )])
    );
    assert!(inner.export_config.all_groups_enabled);
    assert_eq!(
        inner.export_config.all_groups_config.sheet_name,
        "Feuille Prefilled"
    );
}

#[test]
fn export_settings_rejects_removed_split_group_fields() {
    for extra in [
        r#""automatic_groups_enabled": false,"#,
        r#""prefilled_groups_enabled": false,"#,
        r#""automatic_groups_config": { "sheet_name": "A", "orientation": null, "show_emails": true, "show_tel": false },"#,
        r#""prefilled_groups_config": { "sheet_name": "P", "orientation": null, "show_emails": true, "show_tel": false },"#,
    ] {
        let content = document(&[entry_at(
            3,
            false,
            &DEFAULT_EXPORT_SETTINGS_BLOCK.replace(
                r#""colloscope_enabled": true,"#,
                &format!(r#""colloscope_enabled": true, {extra}"#),
            ),
        )]);
        let DecodeError::IllformedBlock { block, .. } = expect_decode_error(&content) else {
            panic!("expected IllformedBlock for {extra}");
        };
        assert_eq!(block, "ExportSettings");
    }
}
