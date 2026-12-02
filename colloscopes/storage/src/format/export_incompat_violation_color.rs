//! The `ExportIncompatViolationColor` block (spec §4.21)

use serde::{Deserialize, Serialize};

use super::scalars::Color;

/// Highlight color for colloscope cells that violate an incompatibility
///
/// No field references ids; everything is local. The default is frozen
/// forever as specified in the spec (§4.21).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportIncompatViolationColor {
    pub enabled: bool,
    pub color: Color,
}

impl Default for ExportIncompatViolationColor {
    fn default() -> Self {
        ExportIncompatViolationColor {
            enabled: true,
            color: Color {
                red: 255,
                green: 140,
                blue: 105,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec_default() -> serde_json::Value {
        json!({
            "enabled": true,
            "color": { "red": 255, "green": 140, "blue": 105 }
        })
    }

    #[test]
    fn default_is_pinned() {
        assert_eq!(
            serde_json::to_value(ExportIncompatViolationColor::default()).unwrap(),
            spec_default()
        );
    }

    #[test]
    fn spec_default_round_trips() {
        let block: ExportIncompatViolationColor = serde_json::from_value(spec_default()).unwrap();
        assert_eq!(block, ExportIncompatViolationColor::default());
        assert_eq!(serde_json::to_value(&block).unwrap(), spec_default());
    }

    #[test]
    fn non_default_round_trips() {
        let value = json!({
            "enabled": false,
            "color": { "red": 220, "green": 80, "blue": 60 }
        });
        let block: ExportIncompatViolationColor = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            block,
            ExportIncompatViolationColor {
                enabled: false,
                color: Color {
                    red: 220,
                    green: 80,
                    blue: 60,
                },
            }
        );
        assert_eq!(serde_json::to_value(&block).unwrap(), value);
    }

    #[test]
    fn missing_field_is_rejected() {
        let missing_enabled = json!({
            "color": { "red": 220, "green": 80, "blue": 60 }
        });
        assert!(serde_json::from_value::<ExportIncompatViolationColor>(missing_enabled).is_err());

        let missing_color = json!({
            "enabled": false
        });
        assert!(serde_json::from_value::<ExportIncompatViolationColor>(missing_color).is_err());
    }

    #[test]
    fn unknown_field_is_rejected() {
        let mut value = spec_default();
        value
            .as_object_mut()
            .unwrap()
            .insert("extra".to_string(), json!(1));
        assert!(serde_json::from_value::<ExportIncompatViolationColor>(value).is_err());
    }
}
