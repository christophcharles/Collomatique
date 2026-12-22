//! The `ExportSettings` block (spec §4.21)

use serde::{Deserialize, Serialize};

pub use super::export_config::{Orientation, PerGroupListConfig, PerStudentGroupsConfig};

/// Spreadsheet export settings (spec 3)
///
/// No field references ids; everything is local. Visual palette and override
/// settings live in `DisplayConfig` (§4.18). The default is the full record
/// spelled out in the spec (§4.21), frozen forever.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportSettings {
    pub global: GlobalConfig,
    pub colloscope_enabled: bool,
    pub all_groups_enabled: bool,
    pub automatic_groups_enabled: bool,
    pub prefilled_groups_enabled: bool,
    pub per_group_list_enabled: bool,
    pub colloscope_config: ColloscopeConfig,
    pub all_groups_config: PerStudentGroupsConfig,
    pub automatic_groups_config: PerStudentGroupsConfig,
    pub prefilled_groups_config: PerStudentGroupsConfig,
    pub per_group_list_config: PerGroupListConfig,
}

impl Default for ExportSettings {
    fn default() -> Self {
        ExportSettings {
            global: GlobalConfig::default(),
            colloscope_enabled: true,
            all_groups_enabled: true,
            automatic_groups_enabled: false,
            prefilled_groups_enabled: false,
            per_group_list_enabled: true,
            colloscope_config: ColloscopeConfig::default(),
            all_groups_config: PerStudentGroupsConfig {
                sheet_name: "Tous les groupes".to_string(),
                orientation: None,
                show_emails: true,
                show_tel: false,
            },
            automatic_groups_config: PerStudentGroupsConfig {
                sheet_name: "Groupes automatiques".to_string(),
                orientation: None,
                show_emails: true,
                show_tel: false,
            },
            prefilled_groups_config: PerStudentGroupsConfig {
                sheet_name: "Groupes préremplis".to_string(),
                orientation: None,
                show_emails: true,
                show_tel: false,
            },
            per_group_list_config: PerGroupListConfig::default(),
        }
    }
}

/// How teacher names are formatted in exported sheets, encoded as a bare string
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TeacherNameFormat {
    #[default]
    SurnameOnly,
    FirstnameOnly,
    SurnameFirstname,
    FirstnameSurname,
    InitialSurname,
}

/// How student names are laid out in exported sheets, encoded as a bare string
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StudentNameFormat {
    #[default]
    SurnameAndFirstname,
    SurnameOnly,
    FirstnameOnly,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlobalConfig {
    pub teacher_name_format: TeacherNameFormat,
    pub student_name_format: StudentNameFormat,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColloscopeConfig {
    pub sheet_name: String,
    pub extra_info_column_enabled: bool,
    pub extra_info_column_name: String,
    pub teacher_email_enabled: bool,
    pub teacher_email: String,
    pub teacher_tel_enabled: bool,
    pub teacher_tel: String,
    pub orientation: Orientation,
    pub display_periods: bool,
    pub display_week_dates: bool,
    pub display_annotations: bool,
}

impl Default for ColloscopeConfig {
    fn default() -> Self {
        ColloscopeConfig {
            sheet_name: "Colloscope".to_string(),
            extra_info_column_enabled: true,
            extra_info_column_name: "Info".to_string(),
            teacher_email_enabled: true,
            teacher_email: "Contact".to_string(),
            teacher_tel_enabled: false,
            teacher_tel: String::new(),
            orientation: Orientation::Landscape,
            display_periods: true,
            display_week_dates: true,
            display_annotations: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec_default() -> serde_json::Value {
        json!({
            "global": {
                "teacher_name_format": "SurnameOnly",
                "student_name_format": "SurnameAndFirstname"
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
        })
    }

    #[test]
    fn default_is_pinned() {
        assert_eq!(
            serde_json::to_value(ExportSettings::default()).unwrap(),
            spec_default()
        );
    }

    #[test]
    fn spec_default_round_trips() {
        let block: ExportSettings = serde_json::from_value(spec_default()).unwrap();
        assert_eq!(block, ExportSettings::default());
        assert_eq!(serde_json::to_value(&block).unwrap(), spec_default());
    }

    #[test]
    fn teacher_name_format_variants_are_bare_strings() {
        for (variant, expected) in [
            (TeacherNameFormat::SurnameOnly, "SurnameOnly"),
            (TeacherNameFormat::FirstnameOnly, "FirstnameOnly"),
            (TeacherNameFormat::SurnameFirstname, "SurnameFirstname"),
            (TeacherNameFormat::FirstnameSurname, "FirstnameSurname"),
            (TeacherNameFormat::InitialSurname, "InitialSurname"),
        ] {
            let value = serde_json::to_value(variant).unwrap();
            assert_eq!(value, json!(expected));
            assert_eq!(
                serde_json::from_value::<TeacherNameFormat>(value).unwrap(),
                variant
            );
        }
        assert!(serde_json::from_value::<TeacherNameFormat>(json!("surname_only")).is_err());
    }

    #[test]
    fn student_name_format_variants_are_bare_strings() {
        for (variant, expected) in [
            (
                StudentNameFormat::SurnameAndFirstname,
                "SurnameAndFirstname",
            ),
            (StudentNameFormat::SurnameOnly, "SurnameOnly"),
            (StudentNameFormat::FirstnameOnly, "FirstnameOnly"),
        ] {
            let value = serde_json::to_value(variant).unwrap();
            assert_eq!(value, json!(expected));
            assert_eq!(
                serde_json::from_value::<StudentNameFormat>(value).unwrap(),
                variant
            );
        }
        assert!(serde_json::from_value::<StudentNameFormat>(json!("surname_only")).is_err());
    }

    #[test]
    fn missing_field_is_rejected() {
        let mut value = spec_default();
        value.as_object_mut().unwrap().remove("colloscope_config");
        assert!(serde_json::from_value::<ExportSettings>(value).is_err());

        let mut missing_display_periods = spec_default();
        missing_display_periods["colloscope_config"]
            .as_object_mut()
            .unwrap()
            .remove("display_periods");
        assert!(serde_json::from_value::<ExportSettings>(missing_display_periods).is_err());

        let mut missing_teacher_format = spec_default();
        missing_teacher_format["global"]
            .as_object_mut()
            .unwrap()
            .remove("teacher_name_format");
        assert!(serde_json::from_value::<ExportSettings>(missing_teacher_format).is_err());
    }

    #[test]
    fn unknown_field_is_rejected() {
        let mut value = spec_default();
        value
            .as_object_mut()
            .unwrap()
            .insert("extra".to_string(), json!(1));
        assert!(serde_json::from_value::<ExportSettings>(value).is_err());

        let mut color_in_global = spec_default();
        color_in_global["global"].as_object_mut().unwrap().insert(
            "background_color".to_string(),
            json!({ "red": 255, "green": 255, "blue": 255 }),
        );
        assert!(serde_json::from_value::<ExportSettings>(color_in_global).is_err());
    }

    #[test]
    fn missing_per_student_groups_orientation_is_rejected() {
        for section in [
            "all_groups_config",
            "automatic_groups_config",
            "prefilled_groups_config",
        ] {
            let mut value = spec_default();
            value
                .as_object_mut()
                .unwrap()
                .get_mut(section)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("orientation");
            assert!(
                serde_json::from_value::<ExportSettings>(value).is_err(),
                "a missing orientation in {section} should be rejected"
            );
        }
    }
}
