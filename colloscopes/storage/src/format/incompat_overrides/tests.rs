use super::*;
use serde_json::json;

fn spec_example() -> serde_json::Value {
    json!([
        { "period_id": 1, "student_id": 5, "incompat_id": 9, "level": "not_enforced" }
    ])
}

#[test]
fn spec_example_round_trips() {
    let block: IncompatOverrides = serde_json::from_value(spec_example()).unwrap();
    assert_eq!(serde_json::to_value(&block).unwrap(), spec_example());
}

#[test]
fn default_is_pinned() {
    assert_eq!(
        serde_json::to_value(IncompatOverrides::default()).unwrap(),
        json!([])
    );
}

#[test]
fn duplicate_triple_key_is_rejected() {
    let value = json!([
        { "period_id": 1, "student_id": 5, "incompat_id": 9, "level": "soft" },
        { "period_id": 1, "student_id": 5, "incompat_id": 9, "level": "hard" }
    ]);
    assert!(serde_json::from_value::<IncompatOverrides>(value).is_err());
}

#[test]
fn same_incompat_on_different_periods_or_students_is_accepted() {
    let value = json!([
        { "period_id": 1, "student_id": 5, "incompat_id": 9, "level": "soft" },
        { "period_id": 2, "student_id": 5, "incompat_id": 9, "level": "hard" },
        { "period_id": 1, "student_id": 6, "incompat_id": 9, "level": "not_enforced" }
    ]);
    assert!(serde_json::from_value::<IncompatOverrides>(value).is_ok());
}

#[test]
fn missing_field_is_rejected() {
    let value = json!({ "period_id": 1, "student_id": 5, "incompat_id": 9 });
    assert!(serde_json::from_value::<IncompatOverride>(value).is_err());
}

#[test]
fn unknown_field_is_rejected() {
    let value = json!({
        "period_id": 1,
        "student_id": 5,
        "incompat_id": 9,
        "level": "soft",
        "extra": 1
    });
    assert!(serde_json::from_value::<IncompatOverride>(value).is_err());
}

#[test]
fn unknown_level_is_rejected() {
    let value = json!({
        "period_id": 1,
        "student_id": 5,
        "incompat_id": 9,
        "level": "strict"
    });
    assert!(serde_json::from_value::<IncompatOverride>(value).is_err());
}
