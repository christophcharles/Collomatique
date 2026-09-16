use super::*;

use std::collections::BTreeMap;

use collomatique_state_colloscopes::{SlotId, TextOrientation};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum ExportConfigUpdateOp {
    UpdateGlobalConfig(collomatique_state_colloscopes::export_config::GlobalConfig),
    UpdateColloscopeEnabled(bool),
    UpdateAllGroupsEnabled(bool),
    UpdatePrefilledGroupsEnabled(bool),
    UpdateAutomaticGroupsEnabled(bool),
    UpdatePerGroupListEnabled(bool),
    /// The colloscope sheet: its configuration, and the full set of slots
    /// forcing a text orientation (a slot absent from the map follows its
    /// subject's default). One history entry for both.
    UpdateColloscopeConfig(
        collomatique_state_colloscopes::export_config::ColloscopeConfig,
        BTreeMap<SlotId, TextOrientation>,
    ),
    UpdateAllGroupsConfig(collomatique_state_colloscopes::export_config::PerStudentGroupsConfig),
    UpdatePrefilledGroupsConfig(
        collomatique_state_colloscopes::export_config::PerStudentGroupsConfig,
    ),
    UpdateAutomaticGroupsConfig(
        collomatique_state_colloscopes::export_config::PerStudentGroupsConfig,
    ),
    UpdatePerGroupListConfig(collomatique_state_colloscopes::export_config::PerGroupListConfig),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum ExportConfigUpdateError {
    #[error("Slot id ({0:?}) is invalid")]
    InvalidSlotId(SlotId),
}

impl ExportConfigUpdateOp {
    pub(crate) fn apply_to_session<
        T: collomatique_state::traits::Manager<Data = Data, Desc = Desc>,
    >(
        &self,
        session: &mut CascadeSession<T>,
    ) -> Result<(), ExportConfigUpdateError> {
        use collomatique_state_colloscopes::ExportConfigOp;

        // Ops-level address check, like the balancing one: it decides whether
        // there is an op to issue at all. It runs before anything is issued,
        // so a refused op leaves the session untouched.
        if let Self::UpdateColloscopeConfig(_, forced) = self {
            for slot_id in forced.keys() {
                if session
                    .get_data()
                    .get_inner_data()
                    .params
                    .slots
                    .find_slot(*slot_id)
                    .is_none()
                {
                    return Err(ExportConfigUpdateError::InvalidSlotId(*slot_id));
                }
            }
        }

        // The eleven variants are the user-facing granularity (each carries its
        // own history description); the elementary op is one whole-struct
        // replace, so every variant reads the current config, patches its one
        // field and issues that single op.
        //
        // The read is on the *session*: in a composite, the config to patch is
        // the one the previous ops left behind, not the one the composite
        // started on.
        let mut new_config = session.get_data().get_inner_data().export_config.clone();
        match self {
            Self::UpdateGlobalConfig(v) => new_config.global = v.clone(),
            Self::UpdateColloscopeEnabled(v) => new_config.colloscope_enabled = *v,
            Self::UpdateAllGroupsEnabled(v) => new_config.all_groups_enabled = *v,
            Self::UpdatePrefilledGroupsEnabled(v) => new_config.prefilled_groups_enabled = *v,
            Self::UpdateAutomaticGroupsEnabled(v) => new_config.automatic_groups_enabled = *v,
            Self::UpdatePerGroupListEnabled(v) => new_config.per_group_list_enabled = *v,
            Self::UpdateColloscopeConfig(v, _) => new_config.colloscope_config = v.clone(),
            Self::UpdateAllGroupsConfig(v) => new_config.all_groups_config = v.clone(),
            Self::UpdatePrefilledGroupsConfig(v) => new_config.prefilled_groups_config = v.clone(),
            Self::UpdateAutomaticGroupsConfig(v) => new_config.automatic_groups_config = v.clone(),
            Self::UpdatePerGroupListConfig(v) => new_config.per_group_list_config = v.clone(),
        }

        // Export config is pure presentation data: it references no entity, so
        // it can neither be rejected nor make the cascade repair anything.
        let result = session
            .apply(
                collomatique_state_colloscopes::Op::ExportConfig(ExportConfigOp::Update(
                    new_config,
                )),
                self.get_desc(),
            )
            .expect("ExportConfigOp::Update should never fail");
        assert!(result.is_none());

        if let Self::UpdateColloscopeConfig(_, forced) = self {
            // The map is the desired table; issue one elementary op per row
            // that differs from what the session holds. Read on the session:
            // in a composite, the table to diff is the one the previous ops
            // left behind.
            let current = &session
                .get_data()
                .get_inner_data()
                .params
                .export_orientations
                .slots;
            let mut changes: Vec<(SlotId, Option<TextOrientation>)> = current
                .keys()
                .filter(|slot_id| !forced.contains_key(slot_id))
                .map(|slot_id| (slot_id, None))
                .collect();
            changes.extend(
                forced
                    .iter()
                    .filter(|(slot_id, orientation)| current.get(slot_id) != Some(orientation))
                    .map(|(slot_id, orientation)| (*slot_id, Some(*orientation))),
            );

            for (slot_id, orientation) in changes {
                let result = session
                    .apply(
                        collomatique_state_colloscopes::Op::ExportConfig(
                            ExportConfigOp::SetSlotOrientation(slot_id, orientation),
                        ),
                        self.get_desc(),
                    )
                    .expect("SetSlotOrientation on a live slot should never fail");
                assert!(result.is_none());
            }
        }

        Ok(())
    }

    pub fn get_desc(&self) -> (OpCategory, String) {
        (
            OpCategory::ExportConfig,
            match self {
                ExportConfigUpdateOp::UpdateGlobalConfig(_) => {
                    "Mettre à jour la configuration globale d'export".into()
                }
                ExportConfigUpdateOp::UpdateColloscopeEnabled(_) => {
                    "Mettre à jour l'activation de l'export du colloscope".into()
                }
                ExportConfigUpdateOp::UpdateAllGroupsEnabled(_) => {
                    "Mettre à jour l'activation de l'export de tous les groupes".into()
                }
                ExportConfigUpdateOp::UpdatePrefilledGroupsEnabled(_) => {
                    "Mettre à jour l'activation de l'export des groupes préremplis".into()
                }
                ExportConfigUpdateOp::UpdateAutomaticGroupsEnabled(_) => {
                    "Mettre à jour l'activation de l'export des groupes automatiques".into()
                }
                ExportConfigUpdateOp::UpdatePerGroupListEnabled(_) => {
                    "Mettre à jour l'activation de l'export de la liste par groupe".into()
                }
                ExportConfigUpdateOp::UpdateColloscopeConfig(_, _) => {
                    "Mettre à jour la configuration d'export du colloscope".into()
                }
                ExportConfigUpdateOp::UpdateAllGroupsConfig(_) => {
                    "Mettre à jour la configuration d'export de tous les groupes".into()
                }
                ExportConfigUpdateOp::UpdatePrefilledGroupsConfig(_) => {
                    "Mettre à jour la configuration d'export des groupes préremplis".into()
                }
                ExportConfigUpdateOp::UpdateAutomaticGroupsConfig(_) => {
                    "Mettre à jour la configuration d'export des groupes automatiques".into()
                }
                ExportConfigUpdateOp::UpdatePerGroupListConfig(_) => {
                    "Mettre à jour la configuration d'export de la liste par groupe".into()
                }
            },
        )
    }
}

#[cfg(test)]
mod tests {
    //! The export config references no entity, so the whole family is a
    //! read-patch-write over one struct: a document with nothing in it says
    //! everything these tests have to say, and the frozen hogwarts base
    //! (`tests/fixtures/`) would only add noise.
    //!
    //! The forced orientations are the exception: they name slots. Their tests
    //! build a small document with one subject, one teacher and two slots.

    use super::*;
    use crate::test_utils::fixes;
    use collomatique_state::AppState;
    use collomatique_state::traits::Manager;
    use collomatique_state_colloscopes::export_config::{
        ColloscopeConfig, Color, ExportConfig, GlobalConfig, PageOrientation, PerGroupListConfig,
        PerStudentGroupsConfig,
    };
    use collomatique_state_colloscopes::{
        Fix, NewId, NonEmptyRangeInclusive, PersonWithContact, SubjectInterrogationParameters,
        SubjectPeriodicity, subjects::SubjectParameters, teachers::Teacher,
    };
    use std::collections::BTreeSet;
    use std::num::NonZeroU32;

    fn empty_document() -> CascadeSession<AppState<Data, Desc>> {
        CascadeSession::new(AppState::new(Data::default()))
    }

    fn export_config_of<T: Manager<Data = Data, Desc = Desc>>(state: &T) -> ExportConfig {
        state.get_data().get_inner_data().export_config.clone()
    }

    /// Applies `op` alone to an empty document and hands back what the document
    /// ended up with, warnings included.
    fn apply_alone(op: &ExportConfigUpdateOp) -> (ExportConfig, Vec<CascadeWarning>) {
        let mut session = empty_document();
        op.apply_to_session(&mut session)
            .expect("an export config op cannot be rejected");
        let (state, warnings) = session.commit(op.get_desc());

        (export_config_of(&state), warnings)
    }

    /// Each of the eleven user-facing variants writes its own field and copies
    /// the ten others over untouched — the point of reading the current config
    /// before issuing the whole-struct op. And no variant can warn: the config
    /// names no entity, so the cascade has nothing to repair.
    #[test]
    fn every_variant_patches_its_own_field_and_leaves_the_rest_alone() {
        let base = ExportConfig::default();

        // A distinguishable value for every field: flipped booleans, and
        // structs the defaults cannot be mistaken for.
        let global = GlobalConfig {
            background_color: Color {
                red: 1,
                green: 2,
                blue: 3,
            },
            ..GlobalConfig::default()
        };
        let colloscope_config = collomatique_state_colloscopes::export_config::ColloscopeConfig {
            sheet_name: "Colles".into(),
            ..Default::default()
        };
        let per_student_config = PerStudentGroupsConfig {
            sheet_name: "Groupes".into(),
            orientation: Some(PageOrientation::Landscape),
            show_emails: false,
            show_tel: true,
        };
        let per_group_list_config = PerGroupListConfig {
            center_vertically: true,
            ..PerGroupListConfig::default()
        };

        let cases = [
            (
                ExportConfigUpdateOp::UpdateGlobalConfig(global.clone()),
                ExportConfig {
                    global: global.clone(),
                    ..base.clone()
                },
            ),
            (
                ExportConfigUpdateOp::UpdateColloscopeEnabled(!base.colloscope_enabled),
                ExportConfig {
                    colloscope_enabled: !base.colloscope_enabled,
                    ..base.clone()
                },
            ),
            (
                ExportConfigUpdateOp::UpdateAllGroupsEnabled(!base.all_groups_enabled),
                ExportConfig {
                    all_groups_enabled: !base.all_groups_enabled,
                    ..base.clone()
                },
            ),
            (
                ExportConfigUpdateOp::UpdatePrefilledGroupsEnabled(!base.prefilled_groups_enabled),
                ExportConfig {
                    prefilled_groups_enabled: !base.prefilled_groups_enabled,
                    ..base.clone()
                },
            ),
            (
                ExportConfigUpdateOp::UpdateAutomaticGroupsEnabled(!base.automatic_groups_enabled),
                ExportConfig {
                    automatic_groups_enabled: !base.automatic_groups_enabled,
                    ..base.clone()
                },
            ),
            (
                ExportConfigUpdateOp::UpdatePerGroupListEnabled(!base.per_group_list_enabled),
                ExportConfig {
                    per_group_list_enabled: !base.per_group_list_enabled,
                    ..base.clone()
                },
            ),
            (
                ExportConfigUpdateOp::UpdateColloscopeConfig(
                    colloscope_config.clone(),
                    BTreeMap::new(),
                ),
                ExportConfig {
                    colloscope_config: colloscope_config.clone(),
                    ..base.clone()
                },
            ),
            (
                ExportConfigUpdateOp::UpdateAllGroupsConfig(per_student_config.clone()),
                ExportConfig {
                    all_groups_config: per_student_config.clone(),
                    ..base.clone()
                },
            ),
            (
                ExportConfigUpdateOp::UpdatePrefilledGroupsConfig(per_student_config.clone()),
                ExportConfig {
                    prefilled_groups_config: per_student_config.clone(),
                    ..base.clone()
                },
            ),
            (
                ExportConfigUpdateOp::UpdateAutomaticGroupsConfig(per_student_config.clone()),
                ExportConfig {
                    automatic_groups_config: per_student_config.clone(),
                    ..base.clone()
                },
            ),
            (
                ExportConfigUpdateOp::UpdatePerGroupListConfig(per_group_list_config.clone()),
                ExportConfig {
                    per_group_list_config: per_group_list_config.clone(),
                    ..base.clone()
                },
            ),
        ];

        for (op, expected) in &cases {
            let (config, warnings) = apply_alone(op);

            assert!(
                warnings.is_empty(),
                "the export config references nothing, so {op:?} cannot warn: {warnings:?}"
            );
            assert_eq!(config, *expected, "unexpected result for {op:?}");
        }
    }

    /// Two ops in one session: the second reads what the first left behind, so
    /// both patches survive. Reading the *pre-state* instead would silently
    /// undo the first one.
    #[test]
    fn a_second_op_patches_the_config_the_first_one_left() {
        let base = ExportConfig::default();

        let mut session = empty_document();
        ExportConfigUpdateOp::UpdateColloscopeEnabled(!base.colloscope_enabled)
            .apply_to_session(&mut session)
            .expect("an export config op cannot be rejected");
        ExportConfigUpdateOp::UpdateAllGroupsEnabled(!base.all_groups_enabled)
            .apply_to_session(&mut session)
            .expect("an export config op cannot be rejected");
        let (state, warnings) = session.commit((OpCategory::ExportConfig, "Deux réglages".into()));

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            export_config_of(&state),
            ExportConfig {
                colloscope_enabled: !base.colloscope_enabled,
                all_groups_enabled: !base.all_groups_enabled,
                ..base
            },
        );
    }

    /// Applies a user-facing op to `state` through the ops path, as its own
    /// history entry, and returns the id it created, if any.
    fn apply_op(state: &mut AppState<Data, Desc>, op: UpdateOp) -> Option<NewId> {
        op.apply(state)
            .unwrap_or_else(|e| panic!("{op:?} should land, got {e:?}"))
    }

    /// One subject (one or two groups per interrogation), one teacher of that
    /// subject and two slots, `a` and `b`.
    fn two_slots() -> (AppState<Data, Desc>, SlotId, SlotId) {
        let mut state = AppState::new(Data::default());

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
        let a = add_slot(14);
        let b = add_slot(16);

        (state, a, b)
    }

    fn forced_of<T: Manager<Data = Data, Desc = Desc>>(
        state: &T,
    ) -> BTreeMap<SlotId, TextOrientation> {
        state
            .get_data()
            .get_inner_data()
            .params
            .export_orientations
            .slots
            .iter()
            .map(|(id, orientation)| (id, *orientation))
            .collect()
    }

    fn update_colloscope(forced: BTreeMap<SlotId, TextOrientation>) -> UpdateOp {
        UpdateOp::ExportConfig(ExportConfigUpdateOp::UpdateColloscopeConfig(
            ColloscopeConfig::default(),
            forced,
        ))
    }

    /// The map is the whole table afterwards: rows it leaves out are dropped,
    /// rows it names are written. And all of it is one history entry, so one
    /// undo takes back the whole map.
    #[test]
    fn update_colloscope_config_installs_the_forced_map_in_one_history_entry() {
        let (mut state, a, b) = two_slots();

        let first = BTreeMap::from([
            (a, TextOrientation::Horizontal),
            (b, TextOrientation::Vertical),
        ]);
        let op = ExportConfigUpdateOp::UpdateColloscopeConfig(
            ColloscopeConfig::default(),
            first.clone(),
        );
        let mut session = CascadeSession::new(state);
        op.apply_to_session(&mut session)
            .expect("both slots are live");
        let (new_state, warnings) = session.commit(op.get_desc());
        state = new_state;
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(forced_of(&state), first);

        let second = BTreeMap::from([(b, TextOrientation::Vertical)]);
        apply_op(&mut state, update_colloscope(second.clone()));
        assert_eq!(forced_of(&state), second);

        state.undo().expect("the second update is in the history");
        assert_eq!(forced_of(&state), first);
        state.undo().expect("the first update is in the history");
        assert_eq!(
            forced_of(&state),
            BTreeMap::new(),
            "one undo should take back both rows of the first map"
        );
    }

    /// When the map already matches the table, only the struct update is
    /// issued: the history entry holds one op.
    #[test]
    fn update_colloscope_config_with_an_unchanged_map_issues_no_slot_op() {
        let (mut state, a, b) = two_slots();
        let forced = BTreeMap::from([
            (a, TextOrientation::Horizontal),
            (b, TextOrientation::Vertical),
        ]);

        apply_op(&mut state, update_colloscope(forced.clone()));
        apply_op(&mut state, update_colloscope(forced.clone()));

        let undone = state.undo().expect("the second update is in the history");
        assert_eq!(
            undone.inner().len(),
            1,
            "an unchanged map should add no slot op to the struct update"
        );
        assert_eq!(forced_of(&state), forced);
    }

    /// A slot id that is not live is refused before anything is issued: the
    /// config and the table stay as they were.
    #[test]
    fn update_colloscope_config_refuses_a_dead_slot() {
        let (mut state, a, b) = two_slots();
        apply_op(&mut state, UpdateOp::Slots(SlotsUpdateOp::DeleteSlot(b)));
        let before = state.get_data().clone();

        let op = ExportConfigUpdateOp::UpdateColloscopeConfig(
            ColloscopeConfig {
                sheet_name: "Colles".into(),
                ..Default::default()
            },
            BTreeMap::from([
                (a, TextOrientation::Horizontal),
                (b, TextOrientation::Vertical),
            ]),
        );
        let mut session = CascadeSession::new(state);
        assert_eq!(
            op.apply_to_session(&mut session),
            Err(ExportConfigUpdateError::InvalidSlotId(b)),
        );
        let state = session.cancel();

        assert_eq!(state.get_data(), &before);
    }

    /// Deleting a slot drops its forced orientation, and the warning says so.
    #[test]
    fn deleting_a_slot_clears_its_forced_orientation() {
        let (mut state, a, b) = two_slots();
        apply_op(
            &mut state,
            update_colloscope(BTreeMap::from([
                (a, TextOrientation::Horizontal),
                (b, TextOrientation::Vertical),
            ])),
        );
        let before = state.clone();

        let op = SlotsUpdateOp::DeleteSlot(a);
        let mut session = CascadeSession::new(state);
        op.apply_to_session(&mut session).expect("the slot is live");
        let (state, warnings) = session.commit(op.get_desc());

        assert_eq!(
            fixes(&warnings),
            vec![Fix::ClearSlotExportOrientation { slot: a }]
        );
        assert_eq!(
            warnings[0]
                .text(before.get_data())
                .expect("the slot is live in the pre-state"),
            "L'orientation d'export du créneau Séverus Rogue - Lundi 14h00 (Potions) prendra la valeur par défaut",
        );
        assert_eq!(
            forced_of(&state),
            BTreeMap::from([(b, TextOrientation::Vertical)])
        );
    }
}
