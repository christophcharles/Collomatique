//! Conversion from the document's stored display and export configurations to
//! the resolved configuration this crate consumes.
//!
//! The two sides stay separate on purpose. `display_config::DisplayConfig` and
//! `export_config::ExportConfig` keep their `*_enabled` flags beside the values
//! they gate, so the interface can remember what was chosen before a section
//! was switched off. `Config` is the resolved, self-contained form (including
//! per-week colors and per-slot orientations) that [`crate::write_xlsx`]
//! consumes exclusively — sheet builders never see `DisplayConfig` or
//! `ExportConfig` directly, preventing dual sources of truth and letting
//! callers tweak a `Config` for a single export without altering the document.

use collomatique_state_colloscopes::{display_config, export_config};

fn optional<T>(enabled: bool, val: T) -> Option<T> {
    enabled.then_some(val)
}

impl From<&display_config::Color> for crate::Color {
    fn from(c: &display_config::Color) -> Self {
        crate::Color::new(c.red, c.green, c.blue)
    }
}

impl From<display_config::TextOrientation> for crate::TextOrientation {
    fn from(o: display_config::TextOrientation) -> Self {
        match o {
            display_config::TextOrientation::Horizontal => crate::TextOrientation::Horizontal,
            display_config::TextOrientation::Vertical => crate::TextOrientation::Vertical,
        }
    }
}

impl From<&export_config::PageOrientation> for crate::PageOrientation {
    fn from(o: &export_config::PageOrientation) -> Self {
        match o {
            export_config::PageOrientation::Portrait => crate::PageOrientation::Portrait,
            export_config::PageOrientation::Landscape => crate::PageOrientation::Landscape,
        }
    }
}

impl From<export_config::TeacherNameFormat> for crate::TeacherNameFormat {
    fn from(f: export_config::TeacherNameFormat) -> Self {
        match f {
            export_config::TeacherNameFormat::SurnameOnly => crate::TeacherNameFormat::SurnameOnly,
            export_config::TeacherNameFormat::FirstnameOnly => {
                crate::TeacherNameFormat::FirstnameOnly
            }
            export_config::TeacherNameFormat::SurnameFirstname => {
                crate::TeacherNameFormat::SurnameFirstname
            }
            export_config::TeacherNameFormat::FirstnameSurname => {
                crate::TeacherNameFormat::FirstnameSurname
            }
            export_config::TeacherNameFormat::InitialSurname => {
                crate::TeacherNameFormat::InitialSurname
            }
        }
    }
}

impl From<export_config::StudentNameFormat> for crate::StudentNameFormat {
    fn from(f: export_config::StudentNameFormat) -> Self {
        match f {
            export_config::StudentNameFormat::SurnameAndFirstname => {
                crate::StudentNameFormat::SurnameAndFirstname
            }
            export_config::StudentNameFormat::SurnameOnly => crate::StudentNameFormat::SurnameOnly,
            export_config::StudentNameFormat::FirstnameOnly => {
                crate::StudentNameFormat::FirstnameOnly
            }
        }
    }
}

impl From<&export_config::PerStudentGroupsConfig> for crate::PerStudentGroupsConfig {
    fn from(psg: &export_config::PerStudentGroupsConfig) -> Self {
        crate::PerStudentGroupsConfig {
            sheet_name: psg.sheet_name.clone(),
            orientation: psg.orientation.as_ref().map(Into::into),
            show_emails: psg.show_emails,
            show_tel: psg.show_tel,
        }
    }
}

impl From<(&display_config::DisplayConfig, &export_config::ExportConfig)> for crate::Config {
    fn from((dc, ec): (&display_config::DisplayConfig, &export_config::ExportConfig)) -> Self {
        let palette = &dc.palette;
        crate::Config {
            global: crate::GlobalConfig {
                background_color: (&palette.background_color).into(),
                stripes_color: optional(
                    palette.stripes_color_enabled,
                    (&palette.stripes_color).into(),
                ),
                teacher_name_format: ec.global.teacher_name_format.into(),
                student_name_format: ec.global.student_name_format.into(),
            },
            colloscope: if ec.colloscope_enabled {
                let cc = &ec.colloscope_config;
                Some(crate::ColloscopeConfig {
                    sheet_name: cc.sheet_name.clone(),
                    extra_info_column_name: optional(
                        cc.extra_info_column_enabled,
                        cc.extra_info_column_name.clone(),
                    ),
                    teacher_email: optional(cc.teacher_email_enabled, cc.teacher_email.clone()),
                    teacher_tel: optional(cc.teacher_tel_enabled, cc.teacher_tel.clone()),
                    orientation: (&cc.orientation).into(),
                    display_periods: cc.display_periods,
                    display_week_dates: cc.display_week_dates,
                    display_annotations: cc.display_annotations,
                    no_interrogation_color: (&palette.no_interrogation_color).into(),
                    annotation_color: optional(
                        palette.annotation_color_enabled,
                        (&palette.annotation_color).into(),
                    ),
                    incompat_violation_color: optional(
                        palette.incompat_violation_color_enabled,
                        (&palette.incompat_violation_color).into(),
                    ),
                    week_colors: dc
                        .week_colors
                        .iter()
                        .map(|(week_id, color)| (week_id, color.into()))
                        .collect(),
                    slot_orientations: dc
                        .slot_orientations
                        .iter()
                        .map(|(slot_id, &orientation)| (slot_id, orientation.into()))
                        .collect(),
                })
            } else {
                None
            },
            all_groups: if ec.all_groups_enabled {
                Some((&ec.all_groups_config).into())
            } else {
                None
            },
            automatic_groups: if ec.automatic_groups_enabled {
                Some((&ec.automatic_groups_config).into())
            } else {
                None
            },
            prefilled_groups: if ec.prefilled_groups_enabled {
                Some((&ec.prefilled_groups_config).into())
            } else {
                None
            },
            per_group_list: if ec.per_group_list_enabled {
                let pgl = &ec.per_group_list_config;
                Some(crate::PerGroupListConfig {
                    orientation: (&pgl.orientation).into(),
                    show_emails: pgl.show_emails,
                    show_tel: pgl.show_tel,
                    center_vertically: pgl.center_vertically,
                })
            } else {
                None
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_enables_incompat_violation_color() {
        let dc = display_config::DisplayConfig::default();
        let ec = export_config::ExportConfig::default();
        let config = crate::Config::from((&dc, &ec));
        assert_eq!(
            config.global.background_color,
            crate::Color::new(255, 255, 255)
        );
        assert_eq!(
            config.global.stripes_color,
            Some(crate::Color::new(220, 220, 230))
        );
        assert_eq!(
            config.global.teacher_name_format,
            crate::TeacherNameFormat::SurnameOnly
        );
        assert_eq!(
            config.global.student_name_format,
            crate::StudentNameFormat::SurnameAndFirstname
        );
        let cc = config
            .colloscope
            .expect("colloscope sheet is enabled by default");
        assert!(cc.display_periods);
        assert_eq!(cc.no_interrogation_color, crate::Color::new(140, 140, 140));
        assert_eq!(cc.annotation_color, Some(crate::Color::new(255, 255, 0)));
        assert_eq!(
            cc.incompat_violation_color,
            Some(crate::Color::new(255, 140, 105))
        );
    }

    #[test]
    fn disabled_incompat_violation_color_maps_to_none() {
        let mut dc = display_config::DisplayConfig::default();
        dc.palette.incompat_violation_color_enabled = false;
        dc.palette.incompat_violation_color = display_config::Color {
            red: 220,
            green: 80,
            blue: 60,
        };
        let ec = export_config::ExportConfig::default();
        let config = crate::Config::from((&dc, &ec));
        let cc = config
            .colloscope
            .expect("colloscope sheet is enabled by default");
        assert_eq!(cc.incompat_violation_color, None);
    }

    #[test]
    fn custom_incompat_violation_color_is_forwarded_when_enabled() {
        let mut dc = display_config::DisplayConfig::default();
        dc.palette.incompat_violation_color_enabled = true;
        dc.palette.incompat_violation_color = display_config::Color {
            red: 220,
            green: 80,
            blue: 60,
        };
        let ec = export_config::ExportConfig::default();
        let config = crate::Config::from((&dc, &ec));
        let cc = config
            .colloscope
            .expect("colloscope sheet is enabled by default");
        assert_eq!(
            cc.incompat_violation_color,
            Some(crate::Color::new(220, 80, 60))
        );
    }

    #[test]
    fn full_palette_comes_from_display_config() {
        let mut dc = display_config::DisplayConfig::default();
        dc.palette = display_config::DisplayPalette {
            background_color: display_config::Color {
                red: 10,
                green: 20,
                blue: 30,
            },
            stripes_color_enabled: true,
            stripes_color: display_config::Color {
                red: 40,
                green: 50,
                blue: 60,
            },
            no_interrogation_color: display_config::Color {
                red: 70,
                green: 80,
                blue: 90,
            },
            annotation_color_enabled: true,
            annotation_color: display_config::Color {
                red: 100,
                green: 110,
                blue: 120,
            },
            incompat_violation_color_enabled: true,
            incompat_violation_color: display_config::Color {
                red: 130,
                green: 140,
                blue: 150,
            },
        };

        let ec = export_config::ExportConfig::default();

        let config = crate::Config::from((&dc, &ec));
        assert_eq!(
            config.global.background_color,
            crate::Color::new(10, 20, 30)
        );
        assert_eq!(
            config.global.stripes_color,
            Some(crate::Color::new(40, 50, 60))
        );
        let cc = config.colloscope.expect("colloscope enabled");
        assert_eq!(cc.no_interrogation_color, crate::Color::new(70, 80, 90));
        assert_eq!(cc.annotation_color, Some(crate::Color::new(100, 110, 120)));
        assert_eq!(
            cc.incompat_violation_color,
            Some(crate::Color::new(130, 140, 150))
        );

        // Now disable stripes and annotation colors on DisplayConfig.
        dc.palette.stripes_color_enabled = false;
        dc.palette.annotation_color_enabled = false;
        let config_disabled = crate::Config::from((&dc, &ec));
        assert_eq!(config_disabled.global.stripes_color, None);
        assert_eq!(
            config_disabled
                .colloscope
                .expect("colloscope enabled")
                .annotation_color,
            None
        );
    }

    #[test]
    fn display_periods_and_name_formats_are_forwarded() {
        let dc = display_config::DisplayConfig::default();

        let teacher_cases = [
            (
                export_config::TeacherNameFormat::SurnameOnly,
                crate::TeacherNameFormat::SurnameOnly,
            ),
            (
                export_config::TeacherNameFormat::FirstnameOnly,
                crate::TeacherNameFormat::FirstnameOnly,
            ),
            (
                export_config::TeacherNameFormat::SurnameFirstname,
                crate::TeacherNameFormat::SurnameFirstname,
            ),
            (
                export_config::TeacherNameFormat::FirstnameSurname,
                crate::TeacherNameFormat::FirstnameSurname,
            ),
            (
                export_config::TeacherNameFormat::InitialSurname,
                crate::TeacherNameFormat::InitialSurname,
            ),
        ];
        for (src, expected) in teacher_cases {
            let mut ec = export_config::ExportConfig::default();
            ec.global.teacher_name_format = src;
            let config = crate::Config::from((&dc, &ec));
            assert_eq!(config.global.teacher_name_format, expected);
        }

        let student_cases = [
            (
                export_config::StudentNameFormat::SurnameAndFirstname,
                crate::StudentNameFormat::SurnameAndFirstname,
            ),
            (
                export_config::StudentNameFormat::SurnameOnly,
                crate::StudentNameFormat::SurnameOnly,
            ),
            (
                export_config::StudentNameFormat::FirstnameOnly,
                crate::StudentNameFormat::FirstnameOnly,
            ),
        ];
        for (src, expected) in student_cases {
            let mut ec = export_config::ExportConfig::default();
            ec.global.student_name_format = src;
            let config = crate::Config::from((&dc, &ec));
            assert_eq!(config.global.student_name_format, expected);
        }

        let mut ec = export_config::ExportConfig::default();
        ec.colloscope_config.display_periods = false;
        let config = crate::Config::from((&dc, &ec));
        assert!(
            !config
                .colloscope
                .expect("colloscope enabled")
                .display_periods
        );

        ec.colloscope_enabled = false;
        ec.all_groups_enabled = false;
        ec.automatic_groups_enabled = true;
        ec.prefilled_groups_enabled = true;
        ec.per_group_list_enabled = false;
        let config_toggled = crate::Config::from((&dc, &ec));
        assert!(config_toggled.colloscope.is_none());
        assert!(config_toggled.all_groups.is_none());
        assert!(config_toggled.automatic_groups.is_some());
        assert!(config_toggled.prefilled_groups.is_some());
        assert!(config_toggled.per_group_list.is_none());
    }

    #[test]
    fn week_colors_and_slot_orientations_are_forwarded() {
        use collomatique_state_colloscopes::ids::{Id, SlotId, WeekId};

        let w1 = unsafe { WeekId::new(1) };
        let w2 = unsafe { WeekId::new(2) };
        let sl1 = unsafe { SlotId::new(10) };
        let sl2 = unsafe { SlotId::new(20) };

        let dc = display_config::DisplayConfig {
            week_colors: [
                (
                    w1,
                    display_config::Color {
                        red: 11,
                        green: 22,
                        blue: 33,
                    },
                ),
                (
                    w2,
                    display_config::Color {
                        red: 44,
                        green: 55,
                        blue: 66,
                    },
                ),
            ]
            .into_iter()
            .collect(),
            slot_orientations: [
                (sl1, display_config::TextOrientation::Vertical),
                (sl2, display_config::TextOrientation::Horizontal),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        };

        let ec = export_config::ExportConfig::default();
        let config = crate::Config::from((&dc, &ec));
        let cc = config.colloscope.expect("colloscope enabled");

        assert_eq!(cc.week_colors.len(), 2);
        assert_eq!(
            cc.week_colors.get(&w1),
            Some(&crate::Color::new(11, 22, 33))
        );
        assert_eq!(
            cc.week_colors.get(&w2),
            Some(&crate::Color::new(44, 55, 66))
        );

        assert_eq!(cc.slot_orientations.len(), 2);
        assert_eq!(
            cc.slot_orientations.get(&sl1),
            Some(&crate::TextOrientation::Vertical)
        );
        assert_eq!(
            cc.slot_orientations.get(&sl2),
            Some(&crate::TextOrientation::Horizontal)
        );
    }
}
