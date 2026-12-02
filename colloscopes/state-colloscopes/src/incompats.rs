//! Incompats submodule
//!
//! This module defines the relevant types to describes the schedule incompatibilities

use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use collomatique_state::partial_order::vec_subsequence;
use collomatique_state::{ContentOrd, Join, References};

use crate::Table;
use crate::ids::{IncompatId, NewId, PeriodId, StudentId, SubjectId, WeekPatternId};
use crate::ops::AnnotatedIncompatOp;

/// Enforcement level of an incompatibility
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum IncompatLevel {
    /// Strict incompatibility: must be respected
    #[default]
    Hard,
    /// Soft incompatibility: respected when possible
    Soft,
    /// Not enforced: ignored by the solver
    NotEnforced,
}

collomatique_state::impl_content_ord_atom!(IncompatLevel);

/// One incompatibility violated by a student sitting at a colloscope cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IncompatViolation {
    /// Student whose incompatibility is violated on the cell
    pub student: StudentId,
    /// Incompatibility being violated
    pub incompat: IncompatId,
    /// Effective enforcement level resolved for `(period, student, incompat)`
    pub level: IncompatLevel,
}

/// Description of the schedule incompatibilities
#[derive(Clone, Debug, Default, PartialEq, Eq, ContentOrd)]
pub struct Incompats {
    /// Incompats for subjects
    ///
    /// Each item associates an incompat id to a schedule incompatibility
    pub incompat_map: Table<IncompatId, Incompatibility>,
    /// Per-`(period, student, incompat)` enforcement level overrides
    ///
    /// Sparse: a row exists iff an explicit override is set for that triple.
    /// Overrides are stored verbatim even when equal to the incompatibility's
    /// default level, so changing the default never silently alters an explicit
    /// per-student override.
    pub overrides: Table<(PeriodId, StudentId, IncompatId), IncompatLevel>,
}

impl Incompats {
    /// Effective enforcement level of `incompat` for `student` on `period`.
    ///
    /// Returns `None` if `incompat` does not exist in `incompat_map`.
    /// Otherwise returns the explicit override for `(period, student, incompat)`
    /// if present, falling back to the incompatibility's default `level`.
    pub fn level_for(
        &self,
        period: PeriodId,
        student: StudentId,
        incompat: IncompatId,
    ) -> Option<IncompatLevel> {
        let default_level = self.incompat_map.get(&incompat)?.level;
        Some(
            self.overrides
                .get(&(period, student, incompat))
                .copied()
                .unwrap_or(default_level),
        )
    }
}

/// Description of a single schedule incompat
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, References, Join, ContentOrd)]
#[join(error = NewId)]
pub struct Incompatibility {
    /// Subject the incompatibility is linked to
    ///
    /// Deliberately, this subject is *not* required to run interrogations of
    /// its own — unlike the subject references held by teachers, slots,
    /// balancing and group-list associations. This lets students be declared
    /// in a subject purely so that an incompatibility can block slots for them
    /// (the subject's own schedule creates the unavailability) without the
    /// subject having colles. Neither invariant checker enforces a
    /// "has interrogations" predicate on this edge, on purpose.
    #[fk(name = subject)]
    pub subject_id: SubjectId,
    /// Name of the incompatibility for clarity
    pub name: String,
    /// Slots of time when the students might not be available
    ///
    /// This is given as a weekday, a start time and a duration
    // Value-borne identity: a time window *is* its value, nothing points at
    // it by position, so dropping one anywhere in the list is removing
    // content (subsequence). The helper is needed because
    // `SlotWithDuration` is foreign and so carries no `ContentIdentity` for
    // the `Vec` blanket to use.
    #[ord(with = vec_subsequence)]
    pub slots: Vec<collomatique_time::SlotWithDuration>,
    /// Number of slots to force to be free in the above list
    pub minimum_free_slots: NonZeroU32,
    /// Week pattern for the incompatibility
    ///
    /// If `None`, this means every week
    #[fk(name = week_pattern)]
    pub week_pattern_id: Option<WeekPatternId>,
    /// Default enforcement level of the incompatibility
    pub level: IncompatLevel,
}

// The container's half of the dense renumbering walk (see [crate::compact]).
// The two methods must visit exactly the same id occurrences. The `slots` of an
// incompatibility are time windows, not ids.
impl Incompats {
    pub(crate) fn collect_ids(&self, ids: &mut std::collections::BTreeSet<u64>) {
        use crate::ids::Id as _;
        for (incompat_id, incompat) in self.incompat_map.iter() {
            ids.insert(incompat_id.inner());
            ids.insert(incompat.subject_id.inner());
            if let Some(week_pattern_id) = incompat.week_pattern_id {
                ids.insert(week_pattern_id.inner());
            }
        }
        for (period_id, student_id, incompat_id) in self.overrides.keys() {
            ids.insert(period_id.inner());
            ids.insert(student_id.inner());
            ids.insert(incompat_id.inner());
        }
    }

    pub(crate) fn remap_ids(self, map: &crate::compact::IdMap) -> Self {
        use crate::compact::remap;
        Incompats {
            incompat_map: self
                .incompat_map
                .into_iter()
                .map(|(incompat_id, incompat)| {
                    let Incompatibility {
                        subject_id,
                        name,
                        slots,
                        minimum_free_slots,
                        week_pattern_id,
                        level,
                    } = incompat;
                    (
                        remap(map, incompat_id),
                        Incompatibility {
                            subject_id: remap(map, subject_id),
                            name,
                            slots,
                            minimum_free_slots,
                            week_pattern_id: week_pattern_id.map(|id| remap(map, id)),
                            level,
                        },
                    )
                })
                .collect(),
            overrides: self
                .overrides
                .into_iter()
                .map(|((period_id, student_id, incompat_id), level)| {
                    (
                        (
                            remap(map, period_id),
                            remap(map, student_id),
                            remap(map, incompat_id),
                        ),
                        level,
                    )
                })
                .collect(),
        }
    }
}

/// Precondition errors of the forced incompat ops — the carve-out subset. Only
/// no-clobber and op-target existence survive; `validate_incompat` is stripped.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum IncompatPrecheckError {
    /// An incompat id is invalid
    #[error("invalid incompat id ({0:?})")]
    InvalidIncompatId(IncompatId),

    /// The incompat id already exists
    #[error("incompat id ({0:?}) already exists")]
    IncompatIdAlreadyExists(IncompatId),

    /// A period id is invalid
    #[error("invalid period id ({0:?})")]
    InvalidPeriodId(PeriodId),

    /// A student id is invalid
    #[error("invalid student id ({0:?})")]
    InvalidStudentId(StudentId),
}

impl crate::Data {
    /// Used internally by [crate::Data::force_apply]
    ///
    /// Force-applies an incompat op: carve-out guards kept (returned as
    /// [IncompatPrecheckError]), invariant guards stripped. May leave the state
    /// invalid; the caller owns checking and rollback.
    pub(crate) fn force_apply_incompat(
        &mut self,
        incompat_op: &AnnotatedIncompatOp,
    ) -> std::result::Result<AnnotatedIncompatOp, IncompatPrecheckError> {
        match incompat_op {
            AnnotatedIncompatOp::Add(new_id, incompat) => {
                if self
                    .inner_data
                    .params
                    .incompats
                    .incompat_map
                    .contains(new_id)
                {
                    return Err(IncompatPrecheckError::IncompatIdAlreadyExists(*new_id));
                }
                // stripped: validate_incompat

                self.inner_data
                    .params
                    .incompats
                    .incompat_map
                    .insert(*new_id, incompat.clone());

                Ok(AnnotatedIncompatOp::Remove(*new_id))
            }
            AnnotatedIncompatOp::Remove(id) => {
                let Some(old_incompat) = self.inner_data.params.incompats.incompat_map.remove(id)
                else {
                    return Err(IncompatPrecheckError::InvalidIncompatId(*id));
                };

                Ok(AnnotatedIncompatOp::Add(*id, old_incompat))
            }
            AnnotatedIncompatOp::Update(incompat_id, new_incompat) => {
                // stripped: validate_incompat

                let Some(incompat) = self
                    .inner_data
                    .params
                    .incompats
                    .incompat_map
                    .get_mut(incompat_id)
                else {
                    return Err(IncompatPrecheckError::InvalidIncompatId(*incompat_id));
                };

                let old_incompat = std::mem::replace(incompat, new_incompat.clone());

                Ok(AnnotatedIncompatOp::Update(*incompat_id, old_incompat))
            }
            AnnotatedIncompatOp::SetOverride(period_id, student_id, incompat_id, new_level) => {
                if self
                    .inner_data
                    .params
                    .periods
                    .find_period_position(*period_id)
                    .is_none()
                {
                    return Err(IncompatPrecheckError::InvalidPeriodId(*period_id));
                }
                if !self
                    .inner_data
                    .params
                    .students
                    .student_map
                    .contains(student_id)
                {
                    return Err(IncompatPrecheckError::InvalidStudentId(*student_id));
                }
                if !self
                    .inner_data
                    .params
                    .incompats
                    .incompat_map
                    .contains(incompat_id)
                {
                    return Err(IncompatPrecheckError::InvalidIncompatId(*incompat_id));
                }
                // stripped: student assignment check (owned by Layer C
                // `Convergence::IncompatOverrideStudentNotAssigned`)

                let key = (*period_id, *student_id, *incompat_id);
                let overrides = &mut self.inner_data.params.incompats.overrides;
                let old_level = match new_level {
                    Some(level) => overrides.insert(key, *level),
                    None => overrides.remove(&key),
                };

                Ok(AnnotatedIncompatOp::SetOverride(
                    *period_id,
                    *student_id,
                    *incompat_id,
                    old_level,
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::Id;

    fn sample_incompat(subject_id: SubjectId, level: IncompatLevel) -> Incompatibility {
        Incompatibility {
            subject_id,
            name: "Sport".into(),
            slots: vec![],
            minimum_free_slots: NonZeroU32::new(1).unwrap(),
            week_pattern_id: None,
            level,
        }
    }

    #[test]
    fn level_for_returns_none_for_unknown_incompat() {
        let incompats = Incompats::default();
        let period = unsafe { PeriodId::new(1) };
        let student = unsafe { StudentId::new(2) };
        let incompat = unsafe { IncompatId::new(3) };
        assert_eq!(incompats.level_for(period, student, incompat), None);
    }

    #[test]
    fn level_for_falls_back_to_default_and_respects_override_verbatim() {
        let period = unsafe { PeriodId::new(1) };
        let student = unsafe { StudentId::new(2) };
        let other_student = unsafe { StudentId::new(3) };
        let subject = unsafe { SubjectId::new(4) };
        let incompat = unsafe { IncompatId::new(5) };

        let mut incompats = Incompats::default();
        incompats
            .incompat_map
            .insert(incompat, sample_incompat(subject, IncompatLevel::Hard));

        // No override -> falls back to default `Hard`.
        assert_eq!(
            incompats.level_for(period, student, incompat),
            Some(IncompatLevel::Hard)
        );

        // Explicit override equal to default is stored verbatim...
        incompats
            .overrides
            .insert((period, student, incompat), IncompatLevel::Hard);
        assert_eq!(
            incompats.overrides.get(&(period, student, incompat)),
            Some(&IncompatLevel::Hard)
        );

        // ...so changing the default to `Soft` changes `other_student` to
        // `Soft` while `student` stays explicitly `Hard`.
        incompats.incompat_map.get_mut(&incompat).unwrap().level = IncompatLevel::Soft;
        assert_eq!(
            incompats.level_for(period, other_student, incompat),
            Some(IncompatLevel::Soft)
        );
        assert_eq!(
            incompats.level_for(period, student, incompat),
            Some(IncompatLevel::Hard)
        );
    }
}
