//! Ops module
//!
//! This modules defines all modification operations that can
//! be done *in UI*. These are *natural* oeprations that a user
//! might want to do rather than elementary operations that appear
//! in [collomatique_state_colloscopes] and that are assembled into
//! more complete operations.
//!
//! Concretly any op defined here is consistituted of [collomatique_state_colloscopes::Op]
//! but these are more *natural* operations that will correspond
//! to a simple command in a cli or a click of a button in a gui.
//!

use collomatique_state_colloscopes::Data;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub mod cascade;
pub use cascade::*;

// The entity renderers live in `collomatique-ui-text`, not here: this crate's
// warning texts, gtk4's panel titles and the python module's reprs all call
// the same vocabulary, so every user of this crate describes the same entity
// with the same words.

// Private: the crate's only rendering door for warnings is
// [cascade::CascadeWarning::text].
mod warning_text;

#[cfg(test)]
mod test_utils;

pub mod general_planning;
pub use general_planning::*;
pub mod subjects;
pub use subjects::*;
pub mod teachers;
pub use teachers::*;
pub mod students;
pub use students::*;
pub mod assignments;
pub use assignments::*;
pub mod week_patterns;
pub use week_patterns::*;
pub mod slots;
pub use slots::*;
pub mod incompatibilities;
pub use incompatibilities::*;
pub mod pairings;
pub use pairings::*;
pub mod slot_pairings;
pub use slot_pairings::*;
pub mod group_lists;
pub use group_lists::*;
pub mod settings;
pub use settings::*;
pub mod balancing;
pub use balancing::*;
pub mod colloscope;
pub use colloscope::*;
pub mod display_config;
pub use display_config::*;
pub mod export_config;
pub use export_config::*;
pub mod anonymize;
pub use anonymize::*;

pub type Desc = (OpCategory, String);

#[derive(Debug, Clone)]
pub enum OpCategory {
    None,
    GeneralPlanning,
    Subjects,
    Teachers,
    Students,
    Assignments,
    WeekPatterns,
    Slots,
    Incompatibilities,
    IncompatExceptions,
    Pairings,
    SlotPairings,
    GroupLists,
    Settings,
    Balancing,
    Colloscope,
    DisplayConfig,
    ExportConfig,
    Anonymize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum UpdateOp {
    GeneralPlanning(GeneralPlanningUpdateOp),
    Subjects(SubjectsUpdateOp),
    Teachers(TeachersUpdateOp),
    Students(StudentsUpdateOp),
    Assignments(AssignmentsUpdateOp),
    WeekPatterns(WeekPatternsUpdateOp),
    Slots(SlotsUpdateOp),
    Incompatibilities(IncompatibilitiesUpdateOp),
    Pairings(PairingsUpdateOp),
    SlotPairings(SlotPairingsUpdateOp),
    GroupLists(GroupListsUpdateOp),
    Settings(SettingsUpdateOp),
    Balancing(BalancingUpdateOp),
    Colloscope(ColloscopeUpdateOp),
    DisplayConfig(DisplayConfigUpdateOp),
    ExportConfig(ExportConfigUpdateOp),
    Anonymize(AnonymizeUpdateOp),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum UpdateError {
    #[error(transparent)]
    GeneralPlanning(#[from] GeneralPlanningUpdateError),
    #[error(transparent)]
    Subjects(#[from] SubjectsUpdateError),
    #[error(transparent)]
    Teachers(#[from] TeachersUpdateError),
    #[error(transparent)]
    Students(#[from] StudentsUpdateError),
    #[error(transparent)]
    Assignments(#[from] AssignmentsUpdateError),
    #[error(transparent)]
    WeekPatterns(#[from] WeekPatternsUpdateError),
    #[error(transparent)]
    Slots(#[from] SlotsUpdateError),
    #[error(transparent)]
    Incompatibilities(#[from] IncompatibilitiesUpdateError),
    #[error(transparent)]
    Pairings(#[from] PairingsUpdateError),
    #[error(transparent)]
    SlotPairings(#[from] SlotPairingsUpdateError),
    #[error(transparent)]
    GroupLists(#[from] GroupListsUpdateError),
    #[error(transparent)]
    Settings(#[from] SettingsUpdateError),
    #[error(transparent)]
    Balancing(#[from] BalancingUpdateError),
    #[error(transparent)]
    Colloscope(#[from] ColloscopeUpdateError),
    #[error(transparent)]
    DisplayConfig(#[from] DisplayConfigUpdateError),
    #[error(transparent)]
    ExportConfig(#[from] ExportConfigUpdateError),
    #[error(transparent)]
    Anonymize(#[from] AnonymizeUpdateError),
}

impl UpdateOp {
    /// Applies the op to `session`: the seventeen families all know how to write
    /// themselves as elementary ops on a [CascadeSession], and this is the
    /// dispatch that reaches the right one.
    ///
    /// The id the op created, if any, comes back widened to a
    /// [collomatique_state_colloscopes::NewId] — the families answer with their
    /// own id type.
    fn apply_to_session<T: collomatique_state::traits::Manager<Data = Data>>(
        &self,
        session: &mut CascadeSession<T>,
    ) -> Result<Option<collomatique_state_colloscopes::NewId>, UpdateError> {
        match self {
            UpdateOp::GeneralPlanning(period_op) => {
                let result = period_op.apply_to_session(session)?;
                Ok(result.map(|x| x.into()))
            }
            UpdateOp::Subjects(subject_op) => {
                let result = subject_op.apply_to_session(session)?;
                Ok(result.map(|x| x.into()))
            }
            UpdateOp::Teachers(teacher_op) => {
                let result = teacher_op.apply_to_session(session)?;
                Ok(result.map(|x| x.into()))
            }
            UpdateOp::Students(student_op) => {
                let result = student_op.apply_to_session(session)?;
                Ok(result.map(|x| x.into()))
            }
            UpdateOp::Assignments(assignment_op) => {
                assignment_op.apply_to_session(session)?;
                Ok(None)
            }
            UpdateOp::WeekPatterns(week_pattern_op) => {
                let result = week_pattern_op.apply_to_session(session)?;
                Ok(result.map(|x| x.into()))
            }
            UpdateOp::Slots(slot_op) => {
                let result = slot_op.apply_to_session(session)?;
                Ok(result.map(|x| x.into()))
            }
            UpdateOp::Incompatibilities(incompat_op) => {
                let result = incompat_op.apply_to_session(session)?;
                Ok(result.map(|x| x.into()))
            }
            UpdateOp::Pairings(pairing_op) => {
                let result = pairing_op.apply_to_session(session)?;
                Ok(result.map(|x| x.into()))
            }
            UpdateOp::SlotPairings(slot_pairing_op) => {
                let result = slot_pairing_op.apply_to_session(session)?;
                Ok(result.map(|x| x.into()))
            }
            UpdateOp::GroupLists(group_list_op) => {
                let result = group_list_op.apply_to_session(session)?;
                Ok(result.map(|x| x.into()))
            }
            UpdateOp::Settings(settings_op) => {
                settings_op.apply_to_session(session)?;
                Ok(None)
            }
            UpdateOp::Balancing(balancing_op) => {
                balancing_op.apply_to_session(session)?;
                Ok(None)
            }
            UpdateOp::Colloscope(colloscope_op) => {
                colloscope_op.apply_to_session(session)?;
                Ok(None)
            }
            UpdateOp::DisplayConfig(display_config_op) => {
                display_config_op.apply_to_session(session)?;
                Ok(None)
            }
            UpdateOp::ExportConfig(export_config_op) => {
                export_config_op.apply_to_session(session)?;
                Ok(None)
            }
            UpdateOp::Anonymize(anonymize_op) => {
                anonymize_op.apply_to_session(session)?;
                Ok(None)
            }
        }
    }
}

impl UpdateOp {
    pub fn get_desc(&self) -> (OpCategory, String) {
        match self {
            UpdateOp::GeneralPlanning(period_op) => period_op.get_desc(),
            UpdateOp::Subjects(subject_op) => subject_op.get_desc(),
            UpdateOp::Teachers(teacher_op) => teacher_op.get_desc(),
            UpdateOp::Students(student_op) => student_op.get_desc(),
            UpdateOp::Assignments(assignment_op) => assignment_op.get_desc(),
            UpdateOp::WeekPatterns(week_pattern_op) => week_pattern_op.get_desc(),
            UpdateOp::Slots(slot_op) => slot_op.get_desc(),
            UpdateOp::Incompatibilities(incompat_op) => incompat_op.get_desc(),
            UpdateOp::Pairings(pairing_op) => pairing_op.get_desc(),
            UpdateOp::SlotPairings(slot_pairing_op) => slot_pairing_op.get_desc(),
            UpdateOp::GroupLists(group_list_op) => group_list_op.get_desc(),
            UpdateOp::Settings(settings_op) => settings_op.get_desc(),
            UpdateOp::Balancing(balancing_op) => balancing_op.get_desc(),
            UpdateOp::Colloscope(colloscope_op) => colloscope_op.get_desc(),
            UpdateOp::DisplayConfig(display_config_op) => display_config_op.get_desc(),
            UpdateOp::ExportConfig(export_config_op) => export_config_op.get_desc(),
            UpdateOp::Anonymize(anonymize_op) => anonymize_op.get_desc(),
        }
    }

    /// Applies the op on a copy of `data` and hands the outcome back *without*
    /// installing it: the caller sees the repairs the cascade had to make
    /// ([CascadeResult::warnings]) before deciding whether to keep the new
    /// state. That is what the gui does — it shows them and lets the user
    /// cancel.
    ///
    /// The whole update — the composite's own elementary ops and every repair
    /// they cascaded — lands as a single history slot on
    /// [CascadeResult::new_state], so one undo takes the document back to where
    /// the op found it.
    ///
    /// On `Err` there is nothing to unwind: the session owns a clone of `data`
    /// and is dropped with it.
    pub fn dry_apply<T: collomatique_state::traits::Manager<Data = Data, Desc = Desc>>(
        &self,
        data: &T,
    ) -> Result<CascadeResult<T>, UpdateError> {
        self.dry_apply_with_category(data, None)
    }

    /// Like [UpdateOp::dry_apply], but records `category_override` as the
    /// history slot's [OpCategory] when `Some`. Useful when a UI panel applies
    /// an op belonging to another domain (e.g. annotating a week from the
    /// colloscope grid) so undo/redo keeps the user on the originating panel.
    pub fn dry_apply_with_category<
        T: collomatique_state::traits::Manager<Data = Data, Desc = Desc>,
    >(
        &self,
        data: &T,
        category_override: Option<OpCategory>,
    ) -> Result<CascadeResult<T>, UpdateError> {
        let tag = category_override.unwrap_or_else(|| self.get_desc().0);
        self.dry_apply_with_tag(data, tag)
    }

    /// Like [UpdateOp::dry_apply], but records an arbitrary caller-supplied
    /// `tag` alongside the op's description label in the history slot
    /// (`Desc = (Tag, String)`).
    pub fn dry_apply_with_tag<
        Tag,
        T: collomatique_state::traits::Manager<Data = Data, Desc = (Tag, String)>,
    >(
        &self,
        data: &T,
        tag: Tag,
    ) -> Result<CascadeResult<T>, UpdateError> {
        let mut session = CascadeSession::new(data.clone());

        let new_id = self.apply_to_session(&mut session)?;

        let (_default_cat, label) = self.get_desc();
        let (new_state, warnings) = session.commit((tag, label));

        Ok(CascadeResult {
            warnings,
            new_id,
            new_state,
        })
    }

    /// Applies the op to `data` in place, dropping the warnings — for callers
    /// that have no way of showing them (the scripting api).
    /// [UpdateOp::dry_apply] is the one that keeps them.
    pub fn apply<T: collomatique_state::traits::Manager<Data = Data, Desc = Desc>>(
        &self,
        data: &mut T,
    ) -> Result<Option<collomatique_state_colloscopes::NewId>, UpdateError> {
        let result = self.dry_apply(data)?;

        *data = result.new_state;

        Ok(result.new_id)
    }

    /// Like [UpdateOp::apply], but records an arbitrary caller-supplied `tag`
    /// alongside the op's description label in the history slot
    /// (`Desc = (Tag, String)`).
    pub fn apply_with_tag<
        Tag,
        T: collomatique_state::traits::Manager<Data = Data, Desc = (Tag, String)>,
    >(
        &self,
        data: &mut T,
        tag: Tag,
    ) -> Result<Option<collomatique_state_colloscopes::NewId>, UpdateError> {
        let result = self.dry_apply_with_tag(data, tag)?;

        *data = result.new_state;

        Ok(result.new_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collomatique_state::AppState;
    use collomatique_state::traits::Manager;

    #[test]
    fn dry_apply_with_category_overrides_recorded_category() {
        let mut state = AppState::<Data, Desc>::new(Data::default());
        let Some(collomatique_state_colloscopes::NewId::PeriodId(period_id)) =
            UpdateOp::GeneralPlanning(GeneralPlanningUpdateOp::AddNewPeriod(1))
                .apply(&mut state)
                .unwrap()
        else {
            panic!("expected period id");
        };

        let op = UpdateOp::GeneralPlanning(GeneralPlanningUpdateOp::UpdateWeekAnnotation(
            period_id,
            0,
            Some(non_empty_string::NonEmptyString::new("DS".into()).unwrap()),
        ));

        let default_res = op.dry_apply(&state).unwrap();
        let (default_cat, default_label) = default_res.new_state.get_undo_name().unwrap();
        assert!(matches!(default_cat, OpCategory::GeneralPlanning));

        let override_res = op
            .dry_apply_with_category(&state, Some(OpCategory::Colloscope))
            .unwrap();
        let (override_cat, override_label) = override_res.new_state.get_undo_name().unwrap();
        assert!(matches!(override_cat, OpCategory::Colloscope));
        assert_eq!(override_label, default_label);
    }

    #[test]
    fn dry_apply_and_apply_with_tag_record_custom_tag() {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum CustomTag {
            Planning,
            Annotation,
        }

        let mut state = AppState::<Data, (CustomTag, String)>::new(Data::default());
        let add_period = UpdateOp::GeneralPlanning(GeneralPlanningUpdateOp::AddNewPeriod(1));
        let Some(collomatique_state_colloscopes::NewId::PeriodId(period_id)) = add_period
            .apply_with_tag(&mut state, CustomTag::Planning)
            .unwrap()
        else {
            panic!("expected period id");
        };

        let (recorded_tag, recorded_label) = state.get_undo_name().unwrap();
        assert_eq!(*recorded_tag, CustomTag::Planning);
        assert_eq!(*recorded_label, add_period.get_desc().1);

        let annotate = UpdateOp::GeneralPlanning(GeneralPlanningUpdateOp::UpdateWeekAnnotation(
            period_id,
            0,
            Some(non_empty_string::NonEmptyString::new("DS".into()).unwrap()),
        ));
        let res = annotate
            .dry_apply_with_tag(&state, CustomTag::Annotation)
            .unwrap();
        assert!(res.warnings.is_empty());
        assert!(res.new_id.is_none());

        let (dry_tag, dry_label) = res.new_state.get_undo_name().unwrap();
        assert_eq!(*dry_tag, CustomTag::Annotation);
        assert_eq!(*dry_label, annotate.get_desc().1);
        // `dry_apply_with_tag` leaves the original state untouched.
        assert_eq!(state.get_undo_name().unwrap().0, CustomTag::Planning);
    }
}
