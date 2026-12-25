//! The `DisplayConfig` block (spec §4.18)

use serde::{Deserialize, Serialize};

use super::keyed::{KeyedRow, KeyedVec};
use super::scalars::Color;

/// Visual presentation settings shared by the colloscope grid and spreadsheet
/// exports: color palette, per-week background color overrides, and per-slot
/// text orientation overrides.
///
/// The default is the full record spelled out in the spec (§4.18), frozen
/// forever.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayConfig {
    pub background_color: Color,
    pub stripes_color_enabled: bool,
    pub stripes_color: Color,
    pub no_interrogation_color: Color,
    pub annotation_color_enabled: bool,
    pub annotation_color: Color,
    pub incompat_violation_color_enabled: bool,
    pub incompat_violation_color: Color,
    pub week_colors: KeyedVec<WeekColor>,
    pub slot_orientations: KeyedVec<SlotOrientation>,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        DisplayConfig {
            background_color: Color {
                red: 255,
                green: 255,
                blue: 255,
            },
            stripes_color_enabled: true,
            stripes_color: Color {
                red: 220,
                green: 220,
                blue: 230,
            },
            no_interrogation_color: Color {
                red: 140,
                green: 140,
                blue: 140,
            },
            annotation_color_enabled: true,
            annotation_color: Color {
                red: 255,
                green: 255,
                blue: 0,
            },
            incompat_violation_color_enabled: true,
            incompat_violation_color: Color {
                red: 255,
                green: 140,
                blue: 105,
            },
            week_colors: KeyedVec::default(),
            slot_orientations: KeyedVec::default(),
        }
    }
}

/// An explicit background color override for a week, keyed by `week_id`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeekColor {
    pub week_id: u64,
    pub color: Color,
}

impl KeyedRow for WeekColor {
    type Key = u64;

    fn key(&self) -> u64 {
        self.week_id
    }
}

/// An explicit text orientation override for a slot, keyed by `slot_id`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlotOrientation {
    pub slot_id: u64,
    pub orientation: TextOrientation,
}

impl KeyedRow for SlotOrientation {
    type Key = u64;

    fn key(&self) -> u64 {
        self.slot_id
    }
}

/// A text orientation, encoded as a bare string
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextOrientation {
    Horizontal,
    Vertical,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec_default() -> serde_json::Value {
        json!({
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
        })
    }

    fn spec_example() -> serde_json::Value {
        json!({
            "background_color": { "red": 240, "green": 240, "blue": 255 },
            "stripes_color_enabled": false,
            "stripes_color": { "red": 200, "green": 200, "blue": 200 },
            "no_interrogation_color": { "red": 128, "green": 128, "blue": 128 },
            "annotation_color_enabled": true,
            "annotation_color": { "red": 255, "green": 255, "blue": 0 },
            "incompat_violation_color_enabled": false,
            "incompat_violation_color": { "red": 220, "green": 80, "blue": 60 },
            "week_colors": [
                { "week_id": 9, "color": { "red": 0, "green": 128, "blue": 0 } }
            ],
            "slot_orientations": [
                { "slot_id": 8, "orientation": "Vertical" }
            ]
        })
    }

    #[test]
    fn default_is_pinned() {
        assert_eq!(
            serde_json::to_value(DisplayConfig::default()).unwrap(),
            spec_default()
        );
    }

    #[test]
    fn spec_default_round_trips() {
        let block: DisplayConfig = serde_json::from_value(spec_default()).unwrap();
        assert_eq!(block, DisplayConfig::default());
        assert_eq!(serde_json::to_value(&block).unwrap(), spec_default());
    }

    #[test]
    fn spec_example_round_trips() {
        let block: DisplayConfig = serde_json::from_value(spec_example()).unwrap();
        assert_eq!(serde_json::to_value(&block).unwrap(), spec_example());
    }

    #[test]
    fn duplicate_week_id_is_rejected() {
        let mut value = spec_default();
        value["week_colors"] = json!([
            { "week_id": 9, "color": { "red": 0, "green": 128, "blue": 0 } },
            { "week_id": 9, "color": { "red": 255, "green": 0, "blue": 0 } }
        ]);
        assert!(serde_json::from_value::<DisplayConfig>(value).is_err());
    }

    #[test]
    fn duplicate_slot_id_is_rejected() {
        let mut value = spec_default();
        value["slot_orientations"] = json!([
            { "slot_id": 8, "orientation": "Vertical" },
            { "slot_id": 8, "orientation": "Horizontal" }
        ]);
        assert!(serde_json::from_value::<DisplayConfig>(value).is_err());
    }

    #[test]
    fn missing_field_is_rejected() {
        let mut value = spec_default();
        value
            .as_object_mut()
            .unwrap()
            .remove("incompat_violation_color");
        assert!(serde_json::from_value::<DisplayConfig>(value).is_err());

        let missing_week_color = json!({ "week_id": 9 });
        assert!(serde_json::from_value::<WeekColor>(missing_week_color).is_err());

        let missing_orientation = json!({ "slot_id": 8 });
        assert!(serde_json::from_value::<SlotOrientation>(missing_orientation).is_err());
    }

    #[test]
    fn unknown_field_is_rejected() {
        let mut value = spec_default();
        value
            .as_object_mut()
            .unwrap()
            .insert("extra".to_string(), json!(1));
        assert!(serde_json::from_value::<DisplayConfig>(value).is_err());

        let extra_week_color = json!({
            "week_id": 9,
            "color": { "red": 0, "green": 128, "blue": 0 },
            "extra": 1
        });
        assert!(serde_json::from_value::<WeekColor>(extra_week_color).is_err());

        let extra_slot_orientation = json!({
            "slot_id": 8,
            "orientation": "Vertical",
            "extra": 1
        });
        assert!(serde_json::from_value::<SlotOrientation>(extra_slot_orientation).is_err());
    }

    #[test]
    fn unknown_orientation_is_rejected() {
        let value = json!({ "slot_id": 8, "orientation": "Diagonal" });
        assert!(serde_json::from_value::<SlotOrientation>(value).is_err());

        let lowercase = json!({ "slot_id": 8, "orientation": "vertical" });
        assert!(serde_json::from_value::<SlotOrientation>(lowercase).is_err());
    }
}
