//! Group lists submodule
//!
//! This module defines the relevant types to describes the lists of groups

use std::collections::BTreeSet;
use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use collomatique_state::partial_order::{option_lift_discrete, prefix_pointwise};
use collomatique_state::{ContentOrd, References};

use crate::Table;
use crate::ids::{GroupListId, PeriodId, StudentId, SubjectId};
use crate::non_empty_range::NonEmptyRangeInclusive;
use crate::ops::AnnotatedGroupListOp;

/// Description of the group lists
#[derive(Clone, Debug, Default, PartialEq, Eq, ContentOrd)]
pub struct GroupLists {
    /// Group lists
    ///
    /// Each item associates a group list id to an actual group list
    pub group_list_map: Table<GroupListId, GroupList>,

    /// Associations between subjects and group lists
    ///
    /// A sparse junction table keyed by `(period, subject)`: a pair is present
    /// exactly when a group list has been associated to that subject on that
    /// period. Absent means no association.
    pub subjects_associations: Table<(PeriodId, SubjectId), GroupListId>,
}

/// Description of a single group list
///
/// Placements for all group lists (both legacy-prefilled and legacy-automatic)
/// live in [`crate::colloscopes::Colloscope`]. The `legacy_*` fields are
/// transitional spec-2 metadata preserved until Phase C.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, References, ContentOrd)]
pub struct GroupList {
    /// Structural parameters for the group list
    pub params: GroupListParameters,
    /// Transitional (spec 2): whether this list was stored as `Prefilled`.
    /// Removed in Phase C (Step 8).
    pub legacy_prefilled: bool,
    /// Transitional (spec 2): excluded students of an `Automatic` list.
    /// Removed in Phase C (Step 8).
    #[fk]
    pub legacy_excluded_students: BTreeSet<StudentId>,
}

// The container's half of the dense renumbering walk (see [crate::compact]).
// The two methods must visit exactly the same id occurrences — here the group
// lists themselves (including any legacy excluded students), and the
// association mirror whose *value* is an id too.
impl GroupLists {
    pub(crate) fn collect_ids(&self, ids: &mut BTreeSet<u64>) {
        use crate::ids::Id as _;
        for (group_list_id, group_list) in self.group_list_map.iter() {
            ids.insert(group_list_id.inner());
            for student_id in &group_list.legacy_excluded_students {
                ids.insert(student_id.inner());
            }
        }
        for ((period_id, subject_id), group_list_id) in self.subjects_associations.iter() {
            ids.insert(period_id.inner());
            ids.insert(subject_id.inner());
            ids.insert(group_list_id.inner());
        }
    }

    pub(crate) fn remap_ids(self, map: &crate::compact::IdMap) -> Self {
        use crate::compact::remap;
        GroupLists {
            group_list_map: self
                .group_list_map
                .into_iter()
                .map(|(group_list_id, group_list)| {
                    let GroupList {
                        params,
                        legacy_prefilled,
                        legacy_excluded_students,
                    } = group_list;
                    (
                        remap(map, group_list_id),
                        GroupList {
                            params,
                            legacy_prefilled,
                            legacy_excluded_students: legacy_excluded_students
                                .into_iter()
                                .map(|student_id| remap(map, student_id))
                                .collect(),
                        },
                    )
                })
                .collect(),
            subjects_associations: self
                .subjects_associations
                .into_iter()
                .map(|((period_id, subject_id), group_list_id)| {
                    (
                        (remap(map, period_id), remap(map, subject_id)),
                        remap(map, group_list_id),
                    )
                })
                .collect(),
        }
    }
}

/// Parameters for a single group list
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ContentOrd)]
pub struct GroupListParameters {
    /// Name for the list
    pub name: String,
    /// Range of possible count of students per group
    pub students_per_group: NonEmptyRangeInclusive<NonZeroU32>,
    /// Group names (length determines max group count, None = unnamed group)
    // Position-borne identity: entry i names group i. So the rule is prefix +
    // pointwise — truncating the list is below, un-naming an entry
    // (`Some` → `None`) is below, renaming one is incomparable, and a middle
    // removal shifts every later binding and is incomparable too. The element
    // type is foreign, hence the explicit inner lift.
    #[ord(with = |a, b| prefix_pointwise(a, b, option_lift_discrete))]
    pub group_names: Vec<Option<non_empty_string::NonEmptyString>>,
}

impl Default for GroupListParameters {
    fn default() -> Self {
        GroupListParameters {
            name: "Liste".into(),
            students_per_group: NonEmptyRangeInclusive::new(
                NonZeroU32::new(2).unwrap()..=NonZeroU32::new(3).unwrap(),
            )
            .expect("statically non-empty"),
            group_names: vec![None; 16], // 16 unnamed groups (typical for a class of 48 with 3 students per group)
        }
    }
}

impl GroupList {
    /// Builds a group list from structural parameters (non-prefilled, no legacy exclusions).
    pub fn from_params(params: GroupListParameters) -> Self {
        GroupList {
            params,
            legacy_prefilled: false,
            legacy_excluded_students: BTreeSet::new(),
        }
    }

    /// Read access to the parameters.
    pub fn params(&self) -> &GroupListParameters {
        &self.params
    }

    /// Transitional (spec 2): checks whether the group list was stored as `Prefilled`.
    pub fn is_prefilled(&self) -> bool {
        self.legacy_prefilled
    }

    /// Transitional (spec 2): returns the legacy excluded students set.
    pub fn excluded_students(&self) -> &BTreeSet<StudentId> {
        &self.legacy_excluded_students
    }
}

/// Precondition errors of the forced group-list ops — the carve-out subset.
/// Kept: no-clobber, op-target existence, and the `AssignToSubject`
/// coordinate-existence checks
/// ([Self::InvalidSubjectId] / [Self::InvalidPeriodId] / [Self::InvalidGroupListId]).
/// `validate_group_list*`, the Remove/Update scans and the `AssignToSubject`
/// semantic guards are stripped.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum GroupListPrecheckError {
    /// group list id is invalid
    #[error("invalid group list id ({0:?})")]
    InvalidGroupListId(GroupListId),

    /// The group list id already exists
    #[error("group list id ({0:?}) already exists")]
    GroupListIdAlreadyExists(GroupListId),

    /// subject id is invalid
    #[error("invalid subject id ({0:?})")]
    InvalidSubjectId(SubjectId),

    /// period id is invalid
    #[error("invalid period id ({0:?})")]
    InvalidPeriodId(PeriodId),
}

impl crate::Data {
    /// Used internally by [crate::Data::force_apply]
    ///
    /// Force-applies a group list op: carve-out guards kept (returned as
    /// [GroupListPrecheckError] — no-clobber, target existence, and the
    /// `AssignToSubject` coordinate existence), invariant guards stripped. May
    /// leave the state invalid; the caller owns checking and rollback.
    pub(crate) fn force_apply_group_list(
        &mut self,
        group_list_op: &AnnotatedGroupListOp,
    ) -> std::result::Result<AnnotatedGroupListOp, GroupListPrecheckError> {
        match group_list_op {
            AnnotatedGroupListOp::Add(new_id, new_group_list) => {
                if self
                    .inner_data
                    .params
                    .group_lists
                    .group_list_map
                    .contains(new_id)
                {
                    return Err(GroupListPrecheckError::GroupListIdAlreadyExists(*new_id));
                };
                // force inserts the value verbatim: no student-existence check
                // (fixes nothing).
                self.inner_data
                    .params
                    .group_lists
                    .group_list_map
                    .insert(*new_id, new_group_list.clone());

                Ok(AnnotatedGroupListOp::Remove(*new_id))
            }
            AnnotatedGroupListOp::Remove(id) => {
                // Target existence only: the whole value is removed atomically
                // and carried in the reverse `Add`.
                if !self
                    .inner_data
                    .params
                    .group_lists
                    .group_list_map
                    .contains(id)
                {
                    return Err(GroupListPrecheckError::InvalidGroupListId(*id));
                }

                // stripped: NotEmptyGroupListInColloscope + RemainingAssociatedSubjects scans

                let old_group_list = self
                    .inner_data
                    .params
                    .group_lists
                    .group_list_map
                    .remove(id)
                    .expect("Group list ID was checked above");

                Ok(AnnotatedGroupListOp::Add(*id, old_group_list))
            }
            AnnotatedGroupListOp::Update(group_list_id, new_group_list) => {
                // Target existence only; the value replaces the old one verbatim.
                if !self
                    .inner_data
                    .params
                    .group_lists
                    .group_list_map
                    .contains(group_list_id)
                {
                    return Err(GroupListPrecheckError::InvalidGroupListId(*group_list_id));
                }

                // stripped: colloscope placement compat guard + interrogation
                // group-bound scan + validate_group_list

                let old_group_list = self
                    .inner_data
                    .params
                    .group_lists
                    .group_list_map
                    .insert(*group_list_id, new_group_list.clone())
                    .expect("Group list ID was checked above");

                Ok(AnnotatedGroupListOp::Update(*group_list_id, old_group_list))
            }
            AnnotatedGroupListOp::AssignToSubject(period_id, subject_id, group_list_id) => {
                if self
                    .inner_data
                    .params
                    .subjects
                    .find_subject(*subject_id)
                    .is_none()
                {
                    return Err(GroupListPrecheckError::InvalidSubjectId(*subject_id));
                }
                // stripped: SubjectHasNoInterrogation + SubjectDoesNotRunOnPeriod
                if self
                    .inner_data
                    .params
                    .periods
                    .find_period_position(*period_id)
                    .is_none()
                {
                    return Err(GroupListPrecheckError::InvalidPeriodId(*period_id));
                }

                // Keep the group-list existence carve-out; the bound value it also
                // computed was only used by the stripped group-bound scan.
                if let Some(id) = group_list_id
                    && !self
                        .inner_data
                        .params
                        .group_lists
                        .group_list_map
                        .contains(id)
                {
                    return Err(GroupListPrecheckError::InvalidGroupListId(*id));
                }

                // stripped: check_interrogations_group_bound

                let associations = &mut self.inner_data.params.group_lists.subjects_associations;

                let old_group_list_id = match group_list_id {
                    Some(id) => associations.insert((*period_id, *subject_id), *id),
                    None => associations.remove(&(*period_id, *subject_id)),
                };

                Ok(AnnotatedGroupListOp::AssignToSubject(
                    *period_id,
                    *subject_id,
                    old_group_list_id,
                ))
            }
        }
    }
}
