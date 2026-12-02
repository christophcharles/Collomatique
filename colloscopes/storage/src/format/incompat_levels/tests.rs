use super::*;
use serde_json::json;

fn spec_example() -> serde_json::Value {
    json!([
        { "incompat_id": 9, "level": "soft" },
        { "incompat_id": 10, "level": "not_enforced" }
    ])
}

#[test]
fn spec_example_round_trips() {
    let block: IncompatLevels = serde_json::from_value(spec_example()).unwrap();
    assert_eq!(serde_json::to_value(&block).unwrap(), spec_example());
}

#[test]
fn default_is_pinned() {
    assert_eq!(
        serde_json::to_value(IncompatLevels::default()).unwrap(),
        json!([])
    );
}

#[test]
fn duplicate_incompat_id_is_rejected() {
    let value = json!([
        { "incompat_id": 9, "level": "soft" },
        { "incompat_id": 9, "level": "not_enforced" }
    ]);
    assert!(serde_json::from_value::<IncompatLevels>(value).is_err());
}

#[test]
fn missing_field_is_rejected() {
    let value = json!({ "incompat_id": 9 });
    assert!(serde_json::from_value::<IncompatLevelEntry>(value).is_err());
}

#[test]
fn unknown_field_is_rejected() {
    let value = json!({ "incompat_id": 9, "level": "soft", "extra": 1 });
    assert!(serde_json::from_value::<IncompatLevelEntry>(value).is_err());
}

#[test]
fn unknown_level_is_rejected() {
    let value = json!({ "incompat_id": 9, "level": "strict" });
    assert!(serde_json::from_value::<IncompatLevelEntry>(value).is_err());
}
