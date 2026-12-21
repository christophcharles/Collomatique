use std::collections::BTreeMap;

use super::*;

use collomatique_state_colloscopes::display_config::{Color, DisplayConfig, DisplayPalette};
use collomatique_state_colloscopes::{SlotId, TextOrientation, WeekId};

/// The whole contents of a display configuration, in plain `BTreeMap` form so
/// it can serialize as part of an [crate::UpdateOp] payload.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DisplayConfigContents {
    pub palette: DisplayPalette,
    pub week_colors: BTreeMap<WeekId, Color>,
    pub slot_orientations: BTreeMap<SlotId, TextOrientation>,
}

impl From<&DisplayConfig> for DisplayConfigContents {
    fn from(config: &DisplayConfig) -> Self {
        Self {
            palette: config.palette.clone(),
            week_colors: config
                .week_colors
                .iter()
                .map(|(week_id, color)| (week_id, *color))
                .collect(),
            slot_orientations: config
                .slot_orientations
                .iter()
                .map(|(slot_id, orientation)| (slot_id, *orientation))
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum DisplayConfigUpdateOp {
    /// Replace the shared color palette
    UpdatePalette(DisplayPalette),
    /// Force the background color of a week, or reset it to default (`None`)
    SetWeekColor(WeekId, Option<Color>),
    /// Force the text orientation of a slot, or reset it to default (`None`)
    SetSlotOrientation(SlotId, Option<TextOrientation>),
    /// Replace the whole display configuration (palette and both override maps)
    /// as a minimal diff in one history entry
    UpdateDisplayConfig(DisplayConfigContents),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum DisplayConfigUpdateError {
    #[error("Week id ({0:?}) is invalid")]
    InvalidWeekId(WeekId),
    #[error("Slot id ({0:?}) is invalid")]
    InvalidSlotId(SlotId),
}

impl DisplayConfigUpdateOp {
    pub(crate) fn apply_to_session<
        T: collomatique_state::traits::Manager<Data = Data, Desc = Desc>,
    >(
        &self,
        session: &mut CascadeSession<T>,
    ) -> Result<(), DisplayConfigUpdateError> {
        use collomatique_state_colloscopes::{
            DisplayConfigOp, DisplayConfigPrecheckError, Error, InvalidOp, Op, PrecheckError,
        };

        match self {
            Self::UpdatePalette(palette) => {
                let result = session
                    .apply(
                        Op::DisplayConfig(DisplayConfigOp::UpdatePalette(palette.clone())),
                        self.get_desc(),
                    )
                    .expect("DisplayConfigOp::UpdatePalette should never fail");
                assert!(result.is_none());
            }
            Self::SetWeekColor(week_id, color) => {
                let result = session
                    .apply(
                        Op::DisplayConfig(DisplayConfigOp::SetWeekColor(*week_id, *color)),
                        self.get_desc(),
                    )
                    .map_err(|e| match &e {
                        Error::InvalidOp(InvalidOp::Precheck(PrecheckError::DisplayConfig(
                            DisplayConfigPrecheckError::InvalidWeekId(id),
                        ))) => DisplayConfigUpdateError::InvalidWeekId(*id),
                        _ => panic!("Unexpected error during SetWeekColor: {e:?}"),
                    })?;
                assert!(result.is_none());
            }
            Self::SetSlotOrientation(slot_id, orientation) => {
                let result = session
                    .apply(
                        Op::DisplayConfig(DisplayConfigOp::SetSlotOrientation(
                            *slot_id,
                            *orientation,
                        )),
                        self.get_desc(),
                    )
                    .map_err(|e| match &e {
                        Error::InvalidOp(InvalidOp::Precheck(PrecheckError::DisplayConfig(
                            DisplayConfigPrecheckError::InvalidSlotId(id),
                        ))) => DisplayConfigUpdateError::InvalidSlotId(*id),
                        _ => panic!("Unexpected error during SetSlotOrientation: {e:?}"),
                    })?;
                assert!(result.is_none());
            }
            Self::UpdateDisplayConfig(contents) => {
                // Precheck every referenced key before issuing any mutation so
                // a refused op leaves the session completely untouched.
                {
                    let inner = session.get_data().get_inner_data();
                    for week_id in contents.week_colors.keys() {
                        if inner.params.weeks.find_week(*week_id).is_none() {
                            return Err(DisplayConfigUpdateError::InvalidWeekId(*week_id));
                        }
                    }
                    for slot_id in contents.slot_orientations.keys() {
                        if inner.params.slots.find_slot(*slot_id).is_none() {
                            return Err(DisplayConfigUpdateError::InvalidSlotId(*slot_id));
                        }
                    }
                }

                // Compute the minimal diff against the current session state.
                let (palette_changed, week_changes, slot_changes) = {
                    let current = &session.get_data().get_inner_data().display_config;
                    let palette_changed = current.palette != contents.palette;

                    let mut week_changes: Vec<(WeekId, Option<Color>)> = current
                        .week_colors
                        .keys()
                        .filter(|week_id| !contents.week_colors.contains_key(week_id))
                        .map(|week_id| (week_id, None))
                        .collect();
                    week_changes.extend(
                        contents
                            .week_colors
                            .iter()
                            .filter(|(week_id, color)| {
                                current.week_colors.get(week_id) != Some(color)
                            })
                            .map(|(week_id, color)| (*week_id, Some(*color))),
                    );

                    let mut slot_changes: Vec<(SlotId, Option<TextOrientation>)> = current
                        .slot_orientations
                        .keys()
                        .filter(|slot_id| !contents.slot_orientations.contains_key(slot_id))
                        .map(|slot_id| (slot_id, None))
                        .collect();
                    slot_changes.extend(
                        contents
                            .slot_orientations
                            .iter()
                            .filter(|(slot_id, orientation)| {
                                current.slot_orientations.get(slot_id) != Some(orientation)
                            })
                            .map(|(slot_id, orientation)| (*slot_id, Some(*orientation))),
                    );

                    (palette_changed, week_changes, slot_changes)
                };

                let desc = self.get_desc();
                if palette_changed {
                    let result = session
                        .apply(
                            Op::DisplayConfig(DisplayConfigOp::UpdatePalette(
                                contents.palette.clone(),
                            )),
                            desc.clone(),
                        )
                        .expect("DisplayConfigOp::UpdatePalette should never fail");
                    assert!(result.is_none());
                }
                for (week_id, color) in week_changes {
                    let result = session
                        .apply(
                            Op::DisplayConfig(DisplayConfigOp::SetWeekColor(week_id, color)),
                            desc.clone(),
                        )
                        .expect("SetWeekColor on a live week should never fail");
                    assert!(result.is_none());
                }
                for (slot_id, orientation) in slot_changes {
                    let result = session
                        .apply(
                            Op::DisplayConfig(DisplayConfigOp::SetSlotOrientation(
                                slot_id,
                                orientation,
                            )),
                            desc.clone(),
                        )
                        .expect("SetSlotOrientation on a live slot should never fail");
                    assert!(result.is_none());
                }
            }
        }

        Ok(())
    }

    pub fn get_desc(&self) -> (OpCategory, String) {
        (
            OpCategory::DisplayConfig,
            match self {
                DisplayConfigUpdateOp::UpdatePalette(_) => {
                    "Mettre à jour la palette d'affichage du colloscope".into()
                }
                DisplayConfigUpdateOp::SetWeekColor(_, Some(_)) => {
                    "Définir la couleur personnalisée d'une semaine".into()
                }
                DisplayConfigUpdateOp::SetWeekColor(_, None) => {
                    "Réinitialiser la couleur d'une semaine".into()
                }
                DisplayConfigUpdateOp::SetSlotOrientation(_, Some(_)) => {
                    "Définir l'orientation d'affichage d'un créneau".into()
                }
                DisplayConfigUpdateOp::SetSlotOrientation(_, None) => {
                    "Réinitialiser l'orientation d'affichage d'un créneau".into()
                }
                DisplayConfigUpdateOp::UpdateDisplayConfig(_) => {
                    "Mettre à jour l'apparence du colloscope".into()
                }
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::fixes;
    use collomatique_state::AppState;
    use collomatique_state::traits::Manager;
    use collomatique_state_colloscopes::{
        Fix, NewId, NonEmptyRangeInclusive, PersonWithContact, SubjectInterrogationParameters,
        SubjectPeriodicity, subjects::SubjectParameters, teachers::Teacher,
    };
    use std::collections::BTreeSet;
    use std::num::NonZeroU32;

    fn apply_op(state: &mut AppState<Data, Desc>, op: UpdateOp) -> Option<NewId> {
        op.apply(state)
            .unwrap_or_else(|e| panic!("{op:?} should land, got {e:?}"))
    }

    fn small_document() -> (AppState<Data, Desc>, WeekId, WeekId, SlotId, SlotId) {
        let mut state = AppState::new(Data::default());

        let Some(NewId::PeriodId(period_id)) = apply_op(
            &mut state,
            UpdateOp::GeneralPlanning(GeneralPlanningUpdateOp::AddNewPeriod(2)),
        ) else {
            panic!("adding a period should return a period id");
        };

        let week_ids: Vec<WeekId> = state
            .get_data()
            .get_inner_data()
            .params
            .weeks
            .weeks_for_period(period_id)
            .expect("the period exists")
            .map(|(id, _)| *id)
            .collect();
        let (w1, w2) = (week_ids[0], week_ids[1]);

        let Some(NewId::SubjectId(subject_id)) = apply_op(
            &mut state,
            UpdateOp::Subjects(SubjectsUpdateOp::AddNewSubject(
                SubjectParameters {
                    name: "Potions".into(),
                    interrogation_parameters: Some(SubjectInterrogationParameters {
                        students_per_group: NonEmptyRangeInclusive::new(
                            NonZeroU32::new(2).unwrap()..=NonZeroU32::new(3).unwrap(),
                        )
                        .expect("statically non-empty"),
                        groups_per_interrogation: NonEmptyRangeInclusive::new(
                            NonZeroU32::new(1).unwrap()..=NonZeroU32::new(2).unwrap(),
                        )
                        .expect("statically non-empty"),
                        duration: collomatique_time::NonZeroMinutes::new(60).unwrap(),
                        take_duration_into_account: true,
                        periodicity: SubjectPeriodicity::ExactlyPeriodic {
                            periodicity_in_weeks: NonZeroU32::new(2).unwrap(),
                        },
                    }),
                },
                None,
            )),
        ) else {
            panic!("adding a subject should return a subject id");
        };

        let Some(NewId::TeacherId(teacher_id)) = apply_op(
            &mut state,
            UpdateOp::Teachers(TeachersUpdateOp::AddNewTeacher(Teacher {
                desc: PersonWithContact {
                    surname: "Rogue".into(),
                    firstname: "Séverus".into(),
                    tel: None,
                    email: None,
                },
                subjects: BTreeSet::from([subject_id]),
            })),
        ) else {
            panic!("adding a teacher should return a teacher id");
        };

        let mut add_slot = |hour: u32| {
            let slot = collomatique_state_colloscopes::slots::Slot {
                subject_id,
                teacher_id,
                start_time: collomatique_time::SlotStart {
                    weekday: collomatique_time::Weekday(chrono::Weekday::Mon),
                    start_time: collomatique_time::WholeMinuteTime::new(
                        chrono::NaiveTime::from_hms_opt(hour, 0, 0)
                            .expect("a whole hour is a time"),
                    )
                    .expect("a whole hour is a whole minute"),
                },
                extra_info: String::new(),
                week_pattern: None,
                cost: 0,
            };
            let Some(NewId::SlotId(slot_id)) = apply_op(
                &mut state,
                UpdateOp::Slots(SlotsUpdateOp::AddNewSlot(subject_id, slot)),
            ) else {
                panic!("adding a slot should return a slot id");
            };
            slot_id
        };
        let s1 = add_slot(14);
        let s2 = add_slot(16);

        (state, w1, w2, s1, s2)
    }

    fn contents_of<T: Manager<Data = Data, Desc = Desc>>(state: &T) -> DisplayConfigContents {
        DisplayConfigContents::from(&state.get_data().get_inner_data().display_config)
    }

    #[test]
    fn update_palette_set_week_color_and_set_slot_orientation_work_and_undo() {
        let (mut state, w1, _w2, s1, _s2) = small_document();
        let palette = DisplayPalette {
            stripes_color_enabled: false,
            background_color: Color {
                red: 245,
                green: 245,
                blue: 250,
            },
            ..DisplayPalette::default()
        };
        let week_color = Color {
            red: 200,
            green: 230,
            blue: 255,
        };

        apply_op(
            &mut state,
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::UpdatePalette(palette.clone())),
        );
        apply_op(
            &mut state,
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::SetWeekColor(w1, Some(week_color))),
        );
        apply_op(
            &mut state,
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::SetSlotOrientation(
                s1,
                Some(TextOrientation::Vertical),
            )),
        );

        assert_eq!(
            contents_of(&state),
            DisplayConfigContents {
                palette: palette.clone(),
                week_colors: BTreeMap::from([(w1, week_color)]),
                slot_orientations: BTreeMap::from([(s1, TextOrientation::Vertical)]),
            }
        );

        apply_op(
            &mut state,
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::SetWeekColor(w1, None)),
        );
        apply_op(
            &mut state,
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::SetSlotOrientation(s1, None)),
        );
        assert_eq!(
            contents_of(&state),
            DisplayConfigContents {
                palette: palette.clone(),
                week_colors: BTreeMap::new(),
                slot_orientations: BTreeMap::new(),
            }
        );

        state.undo().expect("undo clear slot orientation");
        state.undo().expect("undo clear week color");
        assert_eq!(
            contents_of(&state),
            DisplayConfigContents {
                palette: palette.clone(),
                week_colors: BTreeMap::from([(w1, week_color)]),
                slot_orientations: BTreeMap::from([(s1, TextOrientation::Vertical)]),
            }
        );

        state.undo().expect("undo set slot orientation");
        state.undo().expect("undo set week color");
        state.undo().expect("undo update palette");
        assert_eq!(contents_of(&state), DisplayConfigContents::default());

        state.redo().expect("redo update palette");
        assert_eq!(
            contents_of(&state),
            DisplayConfigContents {
                palette,
                week_colors: BTreeMap::new(),
                slot_orientations: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn single_setters_refuse_dead_ids() {
        let (mut state, _w1, w2, _s1, s2) = small_document();
        let period_id = state
            .get_data()
            .get_inner_data()
            .params
            .periods
            .period_ids()
            .next()
            .unwrap();
        apply_op(
            &mut state,
            UpdateOp::GeneralPlanning(GeneralPlanningUpdateOp::UpdatePeriodWeekCount(period_id, 1)),
        );
        apply_op(&mut state, UpdateOp::Slots(SlotsUpdateOp::DeleteSlot(s2)));

        let before = state.get_data().clone();
        let err_week = UpdateOp::DisplayConfig(DisplayConfigUpdateOp::SetWeekColor(
            w2,
            Some(Color {
                red: 1,
                green: 2,
                blue: 3,
            }),
        ))
        .apply(&mut state)
        .unwrap_err();
        assert_eq!(
            err_week,
            UpdateError::DisplayConfig(DisplayConfigUpdateError::InvalidWeekId(w2))
        );

        let err_slot = UpdateOp::DisplayConfig(DisplayConfigUpdateOp::SetSlotOrientation(
            s2,
            Some(TextOrientation::Horizontal),
        ))
        .apply(&mut state)
        .unwrap_err();
        assert_eq!(
            err_slot,
            UpdateError::DisplayConfig(DisplayConfigUpdateError::InvalidSlotId(s2))
        );
        assert_eq!(state.get_data(), &before);
    }

    #[test]
    fn update_display_config_applies_minimal_diff_in_one_history_entry() {
        let (mut state, w1, w2, s1, s2) = small_document();

        let color_a = Color {
            red: 10,
            green: 20,
            blue: 30,
        };
        let color_b = Color {
            red: 40,
            green: 50,
            blue: 60,
        };
        let first = DisplayConfigContents {
            palette: DisplayPalette {
                annotation_color_enabled: false,
                ..DisplayPalette::default()
            },
            week_colors: BTreeMap::from([(w1, color_a), (w2, color_b)]),
            slot_orientations: BTreeMap::from([
                (s1, TextOrientation::Horizontal),
                (s2, TextOrientation::Vertical),
            ]),
        };

        apply_op(
            &mut state,
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::UpdateDisplayConfig(first.clone())),
        );
        assert_eq!(contents_of(&state), first);

        // Re-applying identical contents emits 0 elementary ops.
        apply_op(
            &mut state,
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::UpdateDisplayConfig(first.clone())),
        );
        let undone_noop = state.undo().expect("noop entry in history");
        assert!(
            undone_noop.inner().is_empty(),
            "an unchanged display config should issue no elementary op"
        );

        // Changing only one week color and dropping one slot orientation emits
        // only those 2 elementary ops, all in one history entry.
        let second = DisplayConfigContents {
            palette: first.palette.clone(),
            week_colors: BTreeMap::from([(w1, color_b), (w2, color_b)]),
            slot_orientations: BTreeMap::from([(s2, TextOrientation::Vertical)]),
        };
        apply_op(
            &mut state,
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::UpdateDisplayConfig(second.clone())),
        );
        assert_eq!(contents_of(&state), second);

        let undone_second = state.undo().expect("second update in history");
        assert_eq!(undone_second.inner().len(), 2);
        assert_eq!(contents_of(&state), first);

        let undone_first = state.undo().expect("first update in history");
        assert_eq!(undone_first.inner().len(), 5);
        assert_eq!(contents_of(&state), DisplayConfigContents::default());
    }

    #[test]
    fn update_display_config_refuses_dead_keys_without_mutating() {
        let (mut state, w1, w2, s1, s2) = small_document();
        let period_id = state
            .get_data()
            .get_inner_data()
            .params
            .periods
            .period_ids()
            .next()
            .unwrap();
        apply_op(
            &mut state,
            UpdateOp::GeneralPlanning(GeneralPlanningUpdateOp::UpdatePeriodWeekCount(period_id, 1)),
        );
        apply_op(&mut state, UpdateOp::Slots(SlotsUpdateOp::DeleteSlot(s2)));
        let before = state.get_data().clone();

        let bad_week = DisplayConfigContents {
            palette: DisplayPalette {
                stripes_color_enabled: false,
                ..DisplayPalette::default()
            },
            week_colors: BTreeMap::from([
                (
                    w1,
                    Color {
                        red: 1,
                        green: 2,
                        blue: 3,
                    },
                ),
                (
                    w2,
                    Color {
                        red: 4,
                        green: 5,
                        blue: 6,
                    },
                ),
            ]),
            slot_orientations: BTreeMap::from([(s1, TextOrientation::Vertical)]),
        };
        assert_eq!(
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::UpdateDisplayConfig(bad_week))
                .apply(&mut state),
            Err(UpdateError::DisplayConfig(
                DisplayConfigUpdateError::InvalidWeekId(w2)
            ))
        );
        assert_eq!(state.get_data(), &before);

        let bad_slot = DisplayConfigContents {
            palette: DisplayPalette {
                stripes_color_enabled: false,
                ..DisplayPalette::default()
            },
            week_colors: BTreeMap::from([(
                w1,
                Color {
                    red: 1,
                    green: 2,
                    blue: 3,
                },
            )]),
            slot_orientations: BTreeMap::from([
                (s1, TextOrientation::Vertical),
                (s2, TextOrientation::Horizontal),
            ]),
        };
        assert_eq!(
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::UpdateDisplayConfig(bad_slot))
                .apply(&mut state),
            Err(UpdateError::DisplayConfig(
                DisplayConfigUpdateError::InvalidSlotId(s2)
            ))
        );
        assert_eq!(state.get_data(), &before);
    }

    #[test]
    fn deleting_week_or_slot_cascades_and_renders_warnings() {
        let (mut state, w1, w2, s1, s2) = small_document();
        let period_id = state
            .get_data()
            .get_inner_data()
            .params
            .periods
            .period_ids()
            .next()
            .unwrap();
        let color = Color {
            red: 180,
            green: 220,
            blue: 255,
        };
        apply_op(
            &mut state,
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::SetWeekColor(w2, Some(color))),
        );
        apply_op(
            &mut state,
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::SetSlotOrientation(
                s1,
                Some(TextOrientation::Horizontal),
            )),
        );

        let before_week = state.clone();
        let result_week =
            UpdateOp::GeneralPlanning(GeneralPlanningUpdateOp::UpdatePeriodWeekCount(period_id, 1))
                .dry_apply(&state)
                .expect("shrinking period should cascade");
        assert_eq!(
            fixes(&result_week.warnings),
            vec![Fix::ClearWeekColor { week: w2 }]
        );
        assert_eq!(
            result_week.warnings[0]
                .text(before_week.get_data())
                .expect("the week is live in pre-state"),
            "La couleur personnalisée de la semaine 2 sera réinitialisée",
        );
        state = result_week.new_state;
        assert!(
            state
                .get_data()
                .get_inner_data()
                .display_config
                .week_colors
                .is_empty()
        );
        assert!(
            state
                .get_data()
                .get_inner_data()
                .params
                .weeks
                .find_week(w1)
                .is_some()
        );

        let before_slot = state.clone();
        let result_slot = UpdateOp::Slots(SlotsUpdateOp::DeleteSlot(s1))
            .dry_apply(&state)
            .expect("deleting slot should cascade");
        assert_eq!(
            fixes(&result_slot.warnings),
            vec![Fix::ClearSlotOrientation { slot: s1 }]
        );
        assert_eq!(
            result_slot.warnings[0]
                .text(before_slot.get_data())
                .expect("the slot is live in pre-state"),
            "L'orientation du créneau Séverus Rogue - Lundi 14h00 (Potions) prendra la valeur par défaut",
        );
        state = result_slot.new_state;
        assert!(
            state
                .get_data()
                .get_inner_data()
                .display_config
                .slot_orientations
                .is_empty()
        );
        assert!(
            state
                .get_data()
                .get_inner_data()
                .params
                .slots
                .find_slot(s2)
                .is_some()
        );
    }
}
