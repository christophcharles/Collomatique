//! Display configuration submodule
//!
//! Visual presentation settings shared by the colloscope grid and the XLSX
//! export: color palette, per-week background color overrides, and per-slot
//! text orientation overrides.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::Table;
use crate::ids::{SlotId, WeekId};
use crate::ops::AnnotatedDisplayConfigOp;
use crate::subjects::Subject;
use collomatique_state::ContentOrd;

/// An RGB color with 8-bit channels
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Color {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

collomatique_state::impl_content_ord_atom!(Color);

/// How the text of a slot's interrogation cells is laid out in the colloscope
/// grid and sheet export
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextOrientation {
    Horizontal,
    Vertical,
}

collomatique_state::impl_content_ord_atom!(TextOrientation);

impl TextOrientation {
    /// The default for every slot of a subject: vertical when the subject
    /// allows several groups per interrogation, horizontal otherwise.
    pub fn default_for_subject(subject: &Subject) -> TextOrientation {
        let several_groups = subject
            .parameters
            .interrogation_parameters
            .as_ref()
            .is_some_and(|params| params.groups_per_interrogation.end().get() > 1);
        if several_groups {
            TextOrientation::Vertical
        } else {
            TextOrientation::Horizontal
        }
    }
}

/// Color palette shared by the colloscope grid and the XLSX export
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayPalette {
    pub background_color: Color,
    pub stripes_color_enabled: bool,
    pub stripes_color: Color,
    pub no_interrogation_color: Color,
    pub annotation_color_enabled: bool,
    pub annotation_color: Color,
    pub incompat_violation_color_enabled: bool,
    pub incompat_violation_color: Color,
}

// One composite presentation preference: colors and toggles are choices, not
// content that can be added or removed, so the document order treats the whole
// palette as one atom. Two different palettes are incomparable — including the
// default against a modified one.
collomatique_state::impl_content_ord_atom!(DisplayPalette);

impl Default for DisplayPalette {
    fn default() -> Self {
        Self {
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
        }
    }
}

/// Visual appearance configuration of the colloscope
///
/// Both override tables are sparse: a week or slot has a row iff an explicit
/// override was forced for it.
#[derive(Clone, Debug, Default, PartialEq, Eq, ContentOrd)]
pub struct DisplayConfig {
    pub palette: DisplayPalette,
    pub week_colors: Table<WeekId, Color>,
    pub slot_orientations: Table<SlotId, TextOrientation>,
}

impl DisplayConfig {
    /// The forced background color of a week, if any
    pub fn forced_week_color(&self, week_id: WeekId) -> Option<Color> {
        self.week_colors.get(&week_id).copied()
    }

    /// The forced text orientation of a slot, if any
    pub fn forced_slot_orientation(&self, slot_id: SlotId) -> Option<TextOrientation> {
        self.slot_orientations.get(&slot_id).copied()
    }

    /// The text orientation used for a slot: the forced one, or else the
    /// subject's default.
    pub fn resolved_slot_orientation(&self, slot_id: SlotId, subject: &Subject) -> TextOrientation {
        self.forced_slot_orientation(slot_id)
            .unwrap_or_else(|| TextOrientation::default_for_subject(subject))
    }
}

// The container's half of the dense renumbering walk (see [crate::compact]).
// Only the keys of the two sparse tables are ids; the palette and values are not.
impl DisplayConfig {
    pub(crate) fn collect_ids(&self, ids: &mut std::collections::BTreeSet<u64>) {
        use crate::ids::Id as _;
        for week_id in self.week_colors.keys() {
            ids.insert(week_id.inner());
        }
        for slot_id in self.slot_orientations.keys() {
            ids.insert(slot_id.inner());
        }
    }

    pub(crate) fn remap_ids(self, map: &crate::compact::IdMap) -> Self {
        use crate::compact::remap;
        DisplayConfig {
            palette: self.palette,
            week_colors: self
                .week_colors
                .into_iter()
                .map(|(week_id, color)| (remap(map, week_id), color))
                .collect(),
            slot_orientations: self
                .slot_orientations
                .into_iter()
                .map(|(slot_id, orientation)| (remap(map, slot_id), orientation))
                .collect(),
        }
    }
}

/// Precondition errors of the forced display-config ops — the carve-out subset.
/// `UpdatePalette` has no guards at all; the per-week and per-slot setters check
/// that their coordinate exists.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum DisplayConfigPrecheckError {
    /// A week id is invalid
    #[error("invalid week id ({0:?})")]
    InvalidWeekId(WeekId),
    /// A slot id is invalid
    #[error("invalid slot id ({0:?})")]
    InvalidSlotId(SlotId),
}

impl crate::Data {
    /// Used internally by [crate::Data::force_apply]
    ///
    /// Force-applies a display-config op. `UpdatePalette` is pure value data
    /// with no guards; `SetWeekColor` and `SetSlotOrientation` check that their
    /// target week or slot exists.
    pub(crate) fn force_apply_display_config(
        &mut self,
        display_config_op: &AnnotatedDisplayConfigOp,
    ) -> std::result::Result<AnnotatedDisplayConfigOp, DisplayConfigPrecheckError> {
        let backward = match display_config_op {
            AnnotatedDisplayConfigOp::UpdatePalette(palette) => {
                let old =
                    std::mem::replace(&mut self.inner_data.display_config.palette, palette.clone());
                AnnotatedDisplayConfigOp::UpdatePalette(old)
            }
            AnnotatedDisplayConfigOp::SetWeekColor(week_id, new_color) => {
                if self.inner_data.params.weeks.find_week(*week_id).is_none() {
                    return Err(DisplayConfigPrecheckError::InvalidWeekId(*week_id));
                }

                // Sparse canonical form: a week has a row iff a color was
                // forced for it. `None` removes the row.
                let week_colors = &mut self.inner_data.display_config.week_colors;
                let old = match new_color {
                    Some(color) => week_colors.insert(*week_id, *color),
                    None => week_colors.remove(week_id),
                };

                AnnotatedDisplayConfigOp::SetWeekColor(*week_id, old)
            }
            AnnotatedDisplayConfigOp::SetSlotOrientation(slot_id, new_orientation) => {
                if self.inner_data.params.slots.find_slot(*slot_id).is_none() {
                    return Err(DisplayConfigPrecheckError::InvalidSlotId(*slot_id));
                }

                // Sparse canonical form: a slot has a row iff an orientation
                // was forced for it. `None` removes the row.
                let slot_orientations = &mut self.inner_data.display_config.slot_orientations;
                let old = match new_orientation {
                    Some(orientation) => slot_orientations.insert(*slot_id, *orientation),
                    None => slot_orientations.remove(slot_id),
                };

                AnnotatedDisplayConfigOp::SetSlotOrientation(*slot_id, old)
            }
        };
        Ok(backward)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Data;
    use crate::NonEmptyRangeInclusive;
    use crate::ids::{Id, PeriodId, SubjectId, TeacherId};
    use crate::slots::Slot;
    use crate::subjects::{SubjectInterrogationParameters, SubjectParameters};
    use crate::weeks::WeekDesc;
    use collomatique_time::{SlotStart, WholeMinuteTime};
    use std::num::NonZeroU32;

    fn subject_with_groups(min: u32, max: u32) -> Subject {
        Subject {
            parameters: SubjectParameters {
                name: "Physique".into(),
                interrogation_parameters: Some(SubjectInterrogationParameters {
                    groups_per_interrogation: NonEmptyRangeInclusive::new(
                        NonZeroU32::new(min).unwrap()..=NonZeroU32::new(max).unwrap(),
                    )
                    .expect("non-empty range"),
                    ..Default::default()
                }),
            },
            ..Default::default()
        }
    }

    fn non_default_palette() -> DisplayPalette {
        DisplayPalette {
            background_color: Color {
                red: 1,
                green: 2,
                blue: 3,
            },
            stripes_color_enabled: false,
            stripes_color: Color {
                red: 4,
                green: 5,
                blue: 6,
            },
            no_interrogation_color: Color {
                red: 7,
                green: 8,
                blue: 9,
            },
            annotation_color_enabled: false,
            annotation_color: Color {
                red: 10,
                green: 11,
                blue: 12,
            },
            incompat_violation_color_enabled: false,
            incompat_violation_color: Color {
                red: 13,
                green: 14,
                blue: 15,
            },
        }
    }

    fn data_with_one_week_and_one_slot() -> (Data, WeekId, SlotId) {
        let period_id = unsafe { PeriodId::new(1) };
        let week_id = unsafe { WeekId::new(2) };
        let slot_id = unsafe { SlotId::new(5) };
        let slot = Slot {
            subject_id: unsafe { SubjectId::new(3) },
            teacher_id: unsafe { TeacherId::new(4) },
            start_time: SlotStart {
                weekday: chrono::Weekday::Mon.into(),
                start_time: WholeMinuteTime::new(chrono::NaiveTime::from_hms_opt(8, 0, 0).unwrap())
                    .unwrap(),
            },
            extra_info: String::new(),
            week_pattern: None,
            cost: 0,
        };
        let mut data = Data::default();
        data.inner_data
            .params
            .weeks
            .insert_week_at(week_id, period_id, 0, WeekDesc::default());
        data.inner_data
            .params
            .slots
            .insert_slot_at(slot_id, slot, 0);
        (data, week_id, slot_id)
    }

    #[test]
    fn default_palette_matches_documented_values() {
        let palette = DisplayPalette::default();
        assert_eq!(
            palette.background_color,
            Color {
                red: 255,
                green: 255,
                blue: 255,
            }
        );
        assert!(palette.stripes_color_enabled);
        assert_eq!(
            palette.stripes_color,
            Color {
                red: 220,
                green: 220,
                blue: 230,
            }
        );
        assert_eq!(
            palette.no_interrogation_color,
            Color {
                red: 140,
                green: 140,
                blue: 140,
            }
        );
        assert!(palette.annotation_color_enabled);
        assert_eq!(
            palette.annotation_color,
            Color {
                red: 255,
                green: 255,
                blue: 0,
            }
        );
        assert!(palette.incompat_violation_color_enabled);
        assert_eq!(
            palette.incompat_violation_color,
            Color {
                red: 255,
                green: 140,
                blue: 105,
            }
        );
    }

    #[test]
    fn default_is_vertical_only_when_several_groups_are_allowed() {
        assert_eq!(
            TextOrientation::default_for_subject(&subject_with_groups(1, 1)),
            TextOrientation::Horizontal
        );
        assert_eq!(
            TextOrientation::default_for_subject(&subject_with_groups(1, 2)),
            TextOrientation::Vertical
        );
        assert_eq!(
            TextOrientation::default_for_subject(&subject_with_groups(2, 3)),
            TextOrientation::Vertical
        );

        let no_interrogations = Subject {
            parameters: SubjectParameters {
                name: "Sport".into(),
                interrogation_parameters: None,
            },
            ..Default::default()
        };
        assert_eq!(
            TextOrientation::default_for_subject(&no_interrogations),
            TextOrientation::Horizontal
        );
    }

    #[test]
    fn resolved_slot_orientation_prefers_forced_value() {
        let several = subject_with_groups(1, 3);
        let single = subject_with_groups(1, 1);
        let forced_horizontal = unsafe { SlotId::new(1) };
        let forced_vertical = unsafe { SlotId::new(2) };
        let free = unsafe { SlotId::new(3) };

        let mut config = DisplayConfig::default();
        config
            .slot_orientations
            .insert(forced_horizontal, TextOrientation::Horizontal);
        config
            .slot_orientations
            .insert(forced_vertical, TextOrientation::Vertical);

        assert_eq!(
            config.resolved_slot_orientation(forced_horizontal, &several),
            TextOrientation::Horizontal
        );
        assert_eq!(
            config.resolved_slot_orientation(forced_vertical, &single),
            TextOrientation::Vertical
        );
        assert_eq!(config.forced_slot_orientation(free), None);
        assert_eq!(
            config.resolved_slot_orientation(free, &several),
            TextOrientation::Vertical
        );
        assert_eq!(
            config.resolved_slot_orientation(free, &single),
            TextOrientation::Horizontal
        );
    }

    #[test]
    fn update_palette_replaces_and_is_reversible() {
        let mut data = Data::default();
        let original = data.get_inner_data().display_config.palette.clone();
        let updated = non_default_palette();
        assert_ne!(original, updated);

        let backward = data
            .force_apply_display_config(&AnnotatedDisplayConfigOp::UpdatePalette(updated.clone()))
            .expect("palette update has no preconditions");
        assert_eq!(data.get_inner_data().display_config.palette, updated);
        assert_eq!(
            backward,
            AnnotatedDisplayConfigOp::UpdatePalette(original.clone())
        );

        data.force_apply_display_config(&backward)
            .expect("palette update has no preconditions");
        assert_eq!(data.get_inner_data().display_config.palette, original);
    }

    #[test]
    fn set_week_color_inserts_removes_and_is_reversible() {
        let (mut data, week_id, _) = data_with_one_week_and_one_slot();
        let color = Color {
            red: 200,
            green: 220,
            blue: 255,
        };

        let backward_set = data
            .force_apply_display_config(&AnnotatedDisplayConfigOp::SetWeekColor(
                week_id,
                Some(color),
            ))
            .expect("the week exists");
        assert_eq!(
            backward_set,
            AnnotatedDisplayConfigOp::SetWeekColor(week_id, None)
        );
        assert_eq!(
            data.get_inner_data()
                .display_config
                .forced_week_color(week_id),
            Some(color)
        );

        let backward_clear = data
            .force_apply_display_config(&AnnotatedDisplayConfigOp::SetWeekColor(week_id, None))
            .expect("the week exists");
        assert_eq!(
            backward_clear,
            AnnotatedDisplayConfigOp::SetWeekColor(week_id, Some(color))
        );
        assert!(data.get_inner_data().display_config.week_colors.is_empty());

        data.force_apply_display_config(&backward_clear)
            .expect("the week exists");
        assert_eq!(
            data.get_inner_data()
                .display_config
                .forced_week_color(week_id),
            Some(color)
        );
        data.force_apply_display_config(&backward_set)
            .expect("the week exists");
        assert!(data.get_inner_data().display_config.week_colors.is_empty());
    }

    #[test]
    fn set_week_color_refuses_a_dead_week() {
        let (mut data, _, _) = data_with_one_week_and_one_slot();
        let dead = unsafe { WeekId::new(99) };
        let color = Color {
            red: 10,
            green: 20,
            blue: 30,
        };
        assert_eq!(
            data.force_apply_display_config(&AnnotatedDisplayConfigOp::SetWeekColor(
                dead,
                Some(color),
            )),
            Err(DisplayConfigPrecheckError::InvalidWeekId(dead))
        );
        assert!(data.get_inner_data().display_config.week_colors.is_empty());
    }

    #[test]
    fn set_slot_orientation_inserts_removes_and_is_reversible() {
        let (mut data, _, slot_id) = data_with_one_week_and_one_slot();

        let backward_set = data
            .force_apply_display_config(&AnnotatedDisplayConfigOp::SetSlotOrientation(
                slot_id,
                Some(TextOrientation::Vertical),
            ))
            .expect("the slot exists");
        assert_eq!(
            backward_set,
            AnnotatedDisplayConfigOp::SetSlotOrientation(slot_id, None)
        );
        assert_eq!(
            data.get_inner_data()
                .display_config
                .forced_slot_orientation(slot_id),
            Some(TextOrientation::Vertical)
        );

        let backward_clear = data
            .force_apply_display_config(&AnnotatedDisplayConfigOp::SetSlotOrientation(
                slot_id, None,
            ))
            .expect("the slot exists");
        assert_eq!(
            backward_clear,
            AnnotatedDisplayConfigOp::SetSlotOrientation(slot_id, Some(TextOrientation::Vertical))
        );
        assert!(
            data.get_inner_data()
                .display_config
                .slot_orientations
                .is_empty()
        );

        data.force_apply_display_config(&backward_clear)
            .expect("the slot exists");
        assert_eq!(
            data.get_inner_data()
                .display_config
                .forced_slot_orientation(slot_id),
            Some(TextOrientation::Vertical)
        );
        data.force_apply_display_config(&backward_set)
            .expect("the slot exists");
        assert!(
            data.get_inner_data()
                .display_config
                .slot_orientations
                .is_empty()
        );
    }

    #[test]
    fn set_slot_orientation_refuses_a_dead_slot() {
        let (mut data, _, _) = data_with_one_week_and_one_slot();
        let dead = unsafe { SlotId::new(99) };
        assert_eq!(
            data.force_apply_display_config(&AnnotatedDisplayConfigOp::SetSlotOrientation(
                dead,
                Some(TextOrientation::Horizontal),
            )),
            Err(DisplayConfigPrecheckError::InvalidSlotId(dead))
        );
        assert!(
            data.get_inner_data()
                .display_config
                .slot_orientations
                .is_empty()
        );
    }
}
