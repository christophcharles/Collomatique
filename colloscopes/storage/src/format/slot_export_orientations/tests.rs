use super::*;
use serde_json::json;

fn spec_example() -> serde_json::Value {
    json!([
        { "slot_id": 8, "orientation": "Vertical" }
    ])
}

#[test]
fn spec_example_round_trips() {
    let block: SlotExportOrientations = serde_json::from_value(spec_example()).unwrap();
    assert_eq!(serde_json::to_value(&block).unwrap(), spec_example());
}

#[test]
fn default_is_pinned() {
    assert_eq!(
        serde_json::to_value(SlotExportOrientations::default()).unwrap(),
        json!([])
    );
}

#[test]
fn duplicate_slot_id_is_rejected() {
    let value = json!([
        { "slot_id": 8, "orientation": "Vertical" },
        { "slot_id": 8, "orientation": "Horizontal" }
    ]);
    assert!(serde_json::from_value::<SlotExportOrientations>(value).is_err());
}

#[test]
fn missing_field_is_rejected() {
    let value = json!({ "slot_id": 8 });
    assert!(serde_json::from_value::<SlotExportOrientation>(value).is_err());
}

#[test]
fn unknown_field_is_rejected() {
    let value = json!({ "slot_id": 8, "orientation": "Vertical", "extra": 1 });
    assert!(serde_json::from_value::<SlotExportOrientation>(value).is_err());
}

#[test]
fn unknown_orientation_is_rejected() {
    let value = json!({ "slot_id": 8, "orientation": "Diagonal" });
    assert!(serde_json::from_value::<SlotExportOrientation>(value).is_err());
}
