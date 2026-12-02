//! Colloscopes submodule
//!
//! This module defines the relevant types to describes the colloscopes

use std::collections::{BTreeMap, BTreeSet};

use thiserror::Error;

use collomatique_state::ContentOrd;

use crate::Table;
use crate::colloscope_params::{InterrogSlot, Parameters};
use crate::group_lists::GroupListFilling;
use crate::ids::{GroupListId, PeriodId, SlotId, StudentId, SubjectId, WeekId};
use crate::incompats::IncompatViolation;
use crate::ops::AnnotatedColloscopeOp;

/// Description of a colloscope
///
/// The colloscope is stored sparsely, in canonical form: a row exists in either
/// table *iff* it is non-empty. The two tables are the only representation —
/// there is no dense skeleton, no per-period/per-slot scaffolding and no
/// `None` cells. The ids in a row should be valid with respect to the
/// corresponding params.
#[derive(Clone, Debug, Default, PartialEq, Eq, ContentOrd)]
pub struct Colloscope {
    /// Assigned groups per `(slot, week)`. A row is present exactly when the
    /// group set is non-empty.
    interrogations: Table<(SlotId, WeekId), BTreeSet<u32>>,
    /// Student→group placements per non-prefilled group list. A row is present
    /// exactly when the placement map is non-empty.
    group_lists: Table<GroupListId, BTreeMap<StudentId, u32>>,
}

impl Colloscope {
    /// Whether there are no interrogation rows. Reads the interrogations table
    /// only — its twin [Self::are_group_lists_empty] covers the other half of
    /// the struct.
    pub fn are_interrogations_empty(&self) -> bool {
        self.interrogations.is_empty()
    }

    /// Whether no group list has any placements. Reads the group-lists table
    /// only — its twin [Self::are_interrogations_empty] covers the other half
    /// of the struct.
    pub fn are_group_lists_empty(&self) -> bool {
        self.group_lists.is_empty()
    }
}

// The colloscope's half of the dense renumbering walk (see [crate::compact]).
// The two methods must visit exactly the same id occurrences: both components
// of an interrogation key, and both the key and the placed students of a
// group-list row. The group *numbers* in either table are not ids.
impl Colloscope {
    pub(crate) fn collect_ids(&self, ids: &mut BTreeSet<u64>) {
        use crate::ids::Id as _;
        for ((slot_id, week_id), _assigned_groups) in self.interrogations.iter() {
            ids.insert(slot_id.inner());
            ids.insert(week_id.inner());
        }
        for (group_list_id, groups_for_students) in self.group_lists.iter() {
            ids.insert(group_list_id.inner());
            for student_id in groups_for_students.keys() {
                ids.insert(student_id.inner());
            }
        }
    }

    pub(crate) fn remap_ids(self, map: &crate::compact::IdMap) -> Self {
        use crate::compact::remap;
        Colloscope {
            interrogations: self
                .interrogations
                .into_iter()
                .map(|((slot_id, week_id), assigned_groups)| {
                    ((remap(map, slot_id), remap(map, week_id)), assigned_groups)
                })
                .collect(),
            group_lists: self
                .group_lists
                .into_iter()
                .map(|(group_list_id, groups_for_students)| {
                    (
                        remap(map, group_list_id),
                        groups_for_students
                            .into_iter()
                            .map(|(student_id, group)| (remap(map, student_id), group))
                            .collect(),
                    )
                })
                .collect(),
        }
    }
}

/// Sparse read/write surface (canonical view: a cell is a "row" iff it holds a
/// non-empty group set / non-empty placement map).
///
/// These are thin accessors over the two sparse tables. `None`/absent cells and
/// empty sets/maps all read as absent; the writers keep that canonical form (an
/// empty write clears the row).
impl Colloscope {
    /// The assigned groups on `(slot, week)`, or `None` when the cell is empty
    /// or absent.
    pub fn interrogation(&self, slot: SlotId, week: WeekId) -> Option<&BTreeSet<u32>> {
        self.interrogations.get(&(slot, week))
    }

    /// Non-empty rows for one slot, each with its week. Order unspecified.
    pub fn interrogations_for_slot(
        &self,
        slot: SlotId,
    ) -> impl Iterator<Item = (WeekId, &BTreeSet<u32>)> {
        self.interrogations
            .iter()
            .filter_map(move |((s, w), groups)| (s == slot).then_some((w, groups)))
    }

    /// Every non-empty interrogation row, keyed by `(slot, week)`. Iteration
    /// order is unspecified (currently `(slot, week)` id order).
    pub fn iter(&self) -> impl Iterator<Item = ((SlotId, WeekId), &BTreeSet<u32>)> {
        self.interrogations.iter()
    }

    /// The placements for a group list, or `None` when the list is empty or
    /// absent.
    pub fn group_list(&self, id: GroupListId) -> Option<&BTreeMap<StudentId, u32>> {
        self.group_lists.get(&id)
    }

    /// Every non-empty group list, keyed by its id.
    pub fn group_lists_iter(
        &self,
    ) -> impl Iterator<Item = (GroupListId, &BTreeMap<StudentId, u32>)> {
        self.group_lists.iter()
    }

    /// Sets the assigned groups on `(slot, week)`. An empty set clears the row
    /// (canonical form). Never panics — this is a plain table upsert.
    pub fn set_interrogation(&mut self, slot: SlotId, week: WeekId, groups: BTreeSet<u32>) {
        if groups.is_empty() {
            self.interrogations.remove(&(slot, week));
        } else {
            self.interrogations.insert((slot, week), groups);
        }
    }

    /// Sets the placements for a group list. An empty map clears the row
    /// (canonical form). Never panics — this is a plain table upsert.
    pub fn set_group_list(&mut self, id: GroupListId, placements: BTreeMap<StudentId, u32>) {
        if placements.is_empty() {
            self.group_lists.remove(&id);
        } else {
            self.group_lists.insert(id, placements);
        }
    }

    /// Test-only corruption: inserts an interrogation row verbatim, bypassing
    /// the canonicalizing [Self::set_interrogation] — a stored empty row is
    /// exactly the [crate::invariants::LogicError::EmptyInterrogationRow] (new
    /// checker) the invariant checker must detect, and no production surface can
    /// produce it.
    #[cfg(test)]
    pub(crate) fn forge_interrogation_row(
        &mut self,
        slot: SlotId,
        week: WeekId,
        groups: BTreeSet<u32>,
    ) {
        self.interrogations.insert((slot, week), groups);
    }

    /// Test-only corruption: inserts a group-list row verbatim, bypassing the
    /// canonicalizing [Self::set_group_list] — a stored empty row is exactly
    /// the [crate::invariants::LogicError::EmptyColloscopeGroupListRow] (new
    /// checker) the invariant checker must detect.
    #[cfg(test)]
    pub(crate) fn forge_group_list_row(
        &mut self,
        id: GroupListId,
        placements: BTreeMap<StudentId, u32>,
    ) {
        self.group_lists.insert(id, placements);
    }
}

/// Resolves the live student members of each group in `group_list_id`,
/// indexed by group number `0..group_names.len()`.
///
/// Handles both [`GroupListFilling::Prefilled`] and [`GroupListFilling::Automatic`]:
/// only live students in `params.students.student_map` are included, excluded
/// students on automatic lists are omitted, and out-of-range group numbers are
/// ignored.
fn members_by_group(
    params: &Parameters,
    colloscope: &Colloscope,
    group_list_id: GroupListId,
) -> Option<Vec<Vec<StudentId>>> {
    let group_list = params.group_lists.group_list_map.get(&group_list_id)?;
    let group_count = group_list.params().group_names.len();
    let mut by_group = vec![Vec::new(); group_count];

    match group_list.filling() {
        GroupListFilling::Prefilled { groups } => {
            for (group_idx, prefilled_group) in groups.iter().enumerate() {
                let Some(bucket) = by_group.get_mut(group_idx) else {
                    continue;
                };
                for &student_id in &prefilled_group.students {
                    if params.students.student_map.contains(&student_id) {
                        bucket.push(student_id);
                    }
                }
            }
        }
        GroupListFilling::Automatic { excluded_students } => {
            if let Some(placements) = colloscope.group_list(group_list_id) {
                for (&student_id, &group_num) in placements {
                    if !params.students.student_map.contains(&student_id)
                        || excluded_students.contains(&student_id)
                    {
                        continue;
                    }
                    if let Some(bucket) = by_group.get_mut(group_num as usize) {
                        bucket.push(student_id);
                    }
                }
            }
        }
    }

    Some(by_group)
}

/// Live students sitting in any of `assigned_groups` who are also enrolled in
/// `(period_id, subject_id)`.
fn students_from_groups(
    params: &Parameters,
    period_id: PeriodId,
    subject_id: SubjectId,
    by_group: &[Vec<StudentId>],
    assigned_groups: &BTreeSet<u32>,
) -> BTreeSet<StudentId> {
    let Some(enrolled) = params.assignments.students(period_id, subject_id) else {
        return BTreeSet::new();
    };
    let mut students = BTreeSet::new();
    for &group_num in assigned_groups {
        let Some(members) = by_group.get(group_num as usize) else {
            continue;
        };
        for &student_id in members {
            if enrolled.contains(&student_id) {
                students.insert(student_id);
            }
        }
    }
    students
}

/// Whether `student` sits at `(slot, week)` in `colloscope`.
///
/// Requires a non-empty group assignment on `(slot, week)`, a possible
/// interrogation, a live period and student, enrollment of `student` in
/// `(period_id, subject_id)`, and membership of `student` in one of the
/// assigned groups of the subject's associated group list (both `Prefilled`
/// and `Automatic`).
fn student_sits_at_interrogation(
    params: &Parameters,
    colloscope: &Colloscope,
    student: StudentId,
    slot: SlotId,
    week: WeekId,
) -> bool {
    let Some(assigned_groups) = colloscope.interrogation(slot, week) else {
        return false;
    };
    if assigned_groups.is_empty() || !params.is_interrogation_possible(slot, week) {
        return false;
    }
    let Some(week_desc) = params.weeks.find_week(week) else {
        return false;
    };
    let period_id = week_desc.period_id;
    if params.periods.find_period_position(period_id).is_none() {
        return false;
    }
    if !params.students.student_map.contains(&student) {
        return false;
    }
    let Some((subject_id, _)) = params.slots.find_slot_with_subject(slot) else {
        return false;
    };
    if !params
        .assignments
        .students(period_id, subject_id)
        .is_some_and(|students| students.contains(&student))
    {
        return false;
    }
    let Some(&group_list_id) = params
        .group_lists
        .subjects_associations
        .get(&(period_id, subject_id))
    else {
        return false;
    };
    let Some(group_list) = params.group_lists.group_list_map.get(&group_list_id) else {
        return false;
    };
    let group_count = group_list.params().group_names.len();

    let student_group = match group_list.filling() {
        GroupListFilling::Prefilled { groups } => {
            groups.iter().enumerate().find_map(|(idx, group)| {
                (idx < group_count && group.students.contains(&student))
                    .then(|| u32::try_from(idx).ok())
                    .flatten()
            })
        }
        GroupListFilling::Automatic { excluded_students } => {
            if excluded_students.contains(&student) {
                None
            } else {
                colloscope
                    .group_list(group_list_id)
                    .and_then(|placements| placements.get(&student).copied())
                    .filter(|&group_num| (group_num as usize) < group_count)
            }
        }
    };

    student_group.is_some_and(|group_num| assigned_groups.contains(&group_num))
}

/// Evaluates incompatibility violations for `students` sitting at `interrog_slot`
/// on `(period_id, week)`.
fn collect_cell_incompat_violations(
    params: &Parameters,
    all_interrog_slots: &[InterrogSlot<'_>],
    interrog_slot: &InterrogSlot<'_>,
    period_id: PeriodId,
    week: WeekId,
    students: &BTreeSet<StudentId>,
    student_sits_at: impl Fn(StudentId, SlotId) -> bool,
) -> Vec<IncompatViolation> {
    let mut violations = Vec::new();
    for (incompat_id, incompat) in params.incompats.incompat_map.iter() {
        let Some(incompat_subject) = params.subjects.find_subject(incompat.subject_id) else {
            continue;
        };
        if incompat_subject.excluded_periods.contains(&period_id) {
            continue;
        }
        if !params.is_week_active(week, incompat.week_pattern_id) {
            continue;
        }
        if !incompat
            .slots
            .iter()
            .any(|window| interrog_slot.window.overlaps_with(window))
        {
            continue;
        }
        let Some(enrolled_in_incompat) =
            params.assignments.students(period_id, incompat.subject_id)
        else {
            continue;
        };

        let min_free = incompat.minimum_free_slots.get() as usize;
        let saturated = min_free >= incompat.slots.len();

        for &student in students {
            if !enrolled_in_incompat.contains(&student) {
                continue;
            }
            let violated = if saturated {
                true
            } else {
                let free_windows = incompat
                    .slots
                    .iter()
                    .filter(|window| {
                        !params
                            .overlapping_interrog_slots(all_interrog_slots, window, student, week)
                            .into_iter()
                            .any(|other_slot| student_sits_at(student, other_slot))
                    })
                    .count();
                free_windows < min_free
            };
            if violated {
                let Some(level) = params.incompats.level_for(period_id, student, incompat_id)
                else {
                    continue;
                };
                violations.push(IncompatViolation {
                    student,
                    incompat: incompat_id,
                    level,
                });
            }
        }
    }
    violations.sort();
    violations
}

impl Colloscope {
    /// Incompatibility violations for the students sitting at `(slot, week)`.
    ///
    /// Returns an empty vector when the cell is empty, not a possible
    /// interrogation, or refers to unknown or dangling parameters. Violations
    /// are reported at every effective enforcement level (including
    /// [`crate::incompats::IncompatLevel::NotEnforced`]), deduplicated per
    /// `(student, incompat)` and sorted deterministically.
    pub fn incompat_violations(
        &self,
        params: &Parameters,
        slot: SlotId,
        week: WeekId,
    ) -> Vec<IncompatViolation> {
        let Some(assigned_groups) = self.interrogation(slot, week) else {
            return Vec::new();
        };
        if assigned_groups.is_empty() || !params.is_interrogation_possible(slot, week) {
            return Vec::new();
        }
        let Some(week_desc) = params.weeks.find_week(week) else {
            return Vec::new();
        };
        let period_id = week_desc.period_id;
        if params.periods.find_period_position(period_id).is_none() {
            return Vec::new();
        }

        let all_interrog_slots = params.all_interrog_slots();
        let Some(interrog_slot) = all_interrog_slots.iter().find(|s| s.slot_id == slot) else {
            return Vec::new();
        };
        let Some(&group_list_id) = params
            .group_lists
            .subjects_associations
            .get(&(period_id, interrog_slot.subject_id))
        else {
            return Vec::new();
        };
        let Some(by_group) = members_by_group(params, self, group_list_id) else {
            return Vec::new();
        };
        let students = students_from_groups(
            params,
            period_id,
            interrog_slot.subject_id,
            &by_group,
            assigned_groups,
        );
        if students.is_empty() {
            return Vec::new();
        }

        collect_cell_incompat_violations(
            params,
            &all_interrog_slots,
            interrog_slot,
            period_id,
            week,
            &students,
            |student, other_slot| {
                student_sits_at_interrogation(params, self, student, other_slot, week)
            },
        )
    }

    /// Sparse map of incompatibility violations across every occupied cell of
    /// the colloscope.
    ///
    /// Cells with no violations are omitted. For every `(slot, week)`,
    /// `all.get(&(slot, week)).cloned().unwrap_or_default()` matches
    /// [`Self::incompat_violations`]`(params, slot, week)` identically.
    pub fn all_incompat_violations(
        &self,
        params: &Parameters,
    ) -> BTreeMap<(SlotId, WeekId), Vec<IncompatViolation>> {
        let all_interrog_slots = params.all_interrog_slots();
        let slot_map: BTreeMap<SlotId, &InterrogSlot<'_>> = all_interrog_slots
            .iter()
            .map(|interrog_slot| (interrog_slot.slot_id, interrog_slot))
            .collect();

        let mut group_members_cache: BTreeMap<GroupListId, Option<Vec<Vec<StudentId>>>> =
            BTreeMap::new();
        let mut student_week_slots: BTreeMap<(StudentId, WeekId), BTreeSet<SlotId>> =
            BTreeMap::new();
        let mut occupied_cells = Vec::new();

        for ((slot_id, week_id), assigned_groups) in self.iter() {
            if assigned_groups.is_empty() || !params.is_interrogation_possible(slot_id, week_id) {
                continue;
            }
            let Some(week_desc) = params.weeks.find_week(week_id) else {
                continue;
            };
            let period_id = week_desc.period_id;
            if params.periods.find_period_position(period_id).is_none() {
                continue;
            }
            let Some(&interrog_slot) = slot_map.get(&slot_id) else {
                continue;
            };
            let Some(&group_list_id) = params
                .group_lists
                .subjects_associations
                .get(&(period_id, interrog_slot.subject_id))
            else {
                continue;
            };
            let Some(by_group) = group_members_cache
                .entry(group_list_id)
                .or_insert_with(|| members_by_group(params, self, group_list_id))
                .as_deref()
            else {
                continue;
            };
            let students = students_from_groups(
                params,
                period_id,
                interrog_slot.subject_id,
                by_group,
                assigned_groups,
            );
            if students.is_empty() {
                continue;
            }
            for &student in &students {
                student_week_slots
                    .entry((student, week_id))
                    .or_default()
                    .insert(slot_id);
            }
            occupied_cells.push((slot_id, week_id, period_id, interrog_slot, students));
        }

        let mut result = BTreeMap::new();
        for (slot_id, week_id, period_id, interrog_slot, students) in occupied_cells {
            let violations = collect_cell_incompat_violations(
                params,
                &all_interrog_slots,
                interrog_slot,
                period_id,
                week_id,
                &students,
                |student, other_slot| {
                    student_week_slots
                        .get(&(student, week_id))
                        .is_some_and(|slots| slots.contains(&other_slot))
                },
            );
            if !violations.is_empty() {
                result.insert((slot_id, week_id), violations);
            }
        }
        result
    }
}

impl crate::InnerData {
    /// Incompatibility violations for the students sitting at `(slot, week)`.
    ///
    /// Forwards to [`Colloscope::incompat_violations`].
    pub fn incompat_violations(&self, slot: SlotId, week: WeekId) -> Vec<IncompatViolation> {
        self.colloscope
            .incompat_violations(&self.params, slot, week)
    }

    /// Sparse map of incompatibility violations across every occupied cell of
    /// the colloscope.
    ///
    /// Forwards to [`Colloscope::all_incompat_violations`].
    pub fn all_incompat_violations(&self) -> BTreeMap<(SlotId, WeekId), Vec<IncompatViolation>> {
        self.colloscope.all_incompat_violations(&self.params)
    }
}

/// Precondition errors of the forced colloscope ops — the carve-out subset.
/// Kept: the `SetGroupList` target existence
/// ([Self::InvalidGroupListId]) and the `SetInterrogation` coordinate existence
/// ([Self::InvalidWeekId] / [Self::InvalidSlotId]). The `SetGroupList`
/// prefilled/placement guards and all three `SetInterrogation` semantic guards
/// are stripped.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ColloscopePrecheckError {
    /// Group list original id is invalid
    #[error("invalid group list id ({0:?})")]
    InvalidGroupListId(GroupListId),

    /// The week id in a colloscope op does not resolve to any period
    #[error("invalid week id ({0:?})")]
    InvalidWeekId(WeekId),

    /// Slot original id is invalid
    #[error("invalid slot id ({0:?})")]
    InvalidSlotId(SlotId),
}

impl crate::Data {
    /// Used internally by [crate::Data::force_apply]
    ///
    /// Force-applies a colloscope op: the coordinate-existence carve-outs
    /// are kept (returned as [ColloscopePrecheckError] — `SetGroupList` target,
    /// `SetInterrogation` week + slot), the `SetGroupList` prefilled/placement
    /// guards and the three `SetInterrogation` semantic guards are stripped.
    /// `SetAll` has no precheck at all. Sparse writers copied verbatim. May
    /// leave the state invalid; the caller owns checking and rollback.
    pub(crate) fn force_apply_colloscope(
        &mut self,
        colloscope_op: &AnnotatedColloscopeOp,
    ) -> std::result::Result<AnnotatedColloscopeOp, ColloscopePrecheckError> {
        match colloscope_op {
            AnnotatedColloscopeOp::SetGroupList(group_list_id, placements) => {
                if self
                    .inner_data
                    .params
                    .group_lists
                    .group_list_map
                    .get(group_list_id)
                    .is_none()
                {
                    return Err(ColloscopePrecheckError::InvalidGroupListId(*group_list_id));
                }

                // stripped: is_prefilled guard + validate_group_list_placements

                // Read the prior placements for the reverse op, then write.
                let old_placements = self
                    .inner_data
                    .colloscope
                    .group_list(*group_list_id)
                    .cloned()
                    .unwrap_or_default();
                self.inner_data
                    .colloscope
                    .set_group_list(*group_list_id, placements.clone());

                Ok(AnnotatedColloscopeOp::SetGroupList(
                    *group_list_id,
                    old_placements,
                ))
            }
            AnnotatedColloscopeOp::SetInterrogation(slot_id, week_id, assigned_groups) => {
                // Resolve the week to its (period, position) coordinate (kept).
                if self
                    .inner_data
                    .params
                    .weeks
                    .week_position(*week_id)
                    .is_none()
                {
                    return Err(ColloscopePrecheckError::InvalidWeekId(*week_id));
                }

                // The slot must exist (kept).
                if self
                    .inner_data
                    .params
                    .slots
                    .find_slot_with_subject(*slot_id)
                    .is_none()
                {
                    return Err(ColloscopePrecheckError::InvalidSlotId(*slot_id));
                }

                // stripped: SlotNotRunningOnPeriod + InterrogationOnInactiveWeek
                // + InvalidGroupNumInInterrogation group-bound guard

                // Read the prior groups for the reverse op, then write.
                let old_groups = self
                    .inner_data
                    .colloscope
                    .interrogation(*slot_id, *week_id)
                    .cloned()
                    .unwrap_or_default();
                self.inner_data.colloscope.set_interrogation(
                    *slot_id,
                    *week_id,
                    assigned_groups.clone(),
                );

                Ok(AnnotatedColloscopeOp::SetInterrogation(
                    *slot_id, *week_id, old_groups,
                ))
            }
            AnnotatedColloscopeOp::SetAll(new_colloscope) => {
                // No precheck: the op has no address to verify (it targets the
                // document's one colloscope) and every id it carries is
                // *content*, left to the dangling-fk net and the convergence
                // sweeps. The inverse is the whole pre-op colloscope.
                let old_colloscope =
                    std::mem::replace(&mut self.inner_data.colloscope, new_colloscope.clone());

                Ok(AnnotatedColloscopeOp::SetAll(old_colloscope))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::Id;
    use crate::refs::{Reference, SlotRefSite, WeekRefSite};
    use crate::{FixableInvariant, InnerData, LogicError};

    /// Stage-6 backfill: a stored empty interrogation row — unreachable through
    /// any public path — is a tier-2 logic error.
    #[test]
    fn empty_interrogation_row_rejected() {
        let mut data = InnerData::default();
        let slot = unsafe { SlotId::new(1) };
        let week = unsafe { WeekId::new(2) };
        data.colloscope
            .forge_interrogation_row(slot, week, BTreeSet::new());
        assert_eq!(
            data.broken_invariants(),
            Err(BTreeSet::from([LogicError::EmptyInterrogationRow(
                slot, week
            )]))
        );
    }

    /// Stage-6 backfill: a stored empty group-list row is likewise a tier-2
    /// logic error.
    #[test]
    fn empty_group_list_row_rejected() {
        let mut data = InnerData::default();
        let group_list = unsafe { GroupListId::new(1) };
        data.colloscope
            .forge_group_list_row(group_list, BTreeMap::new());
        assert_eq!(
            data.broken_invariants(),
            Err(BTreeSet::from([LogicError::EmptyColloscopeGroupListRow(
                group_list
            )]))
        );
    }

    /// A non-empty forged row with dangling coordinates reports *both* dangling
    /// ids — and nothing else: the convergence checks on the cell all skip when
    /// the slot or week fails to resolve.
    #[test]
    fn non_empty_forged_row_reports_dangling_ids() {
        let mut data = InnerData::default();
        let slot = unsafe { SlotId::new(1) };
        let week = unsafe { WeekId::new(2) };
        data.colloscope
            .forge_interrogation_row(slot, week, BTreeSet::from([0]));
        assert_eq!(
            data.broken_invariants(),
            Ok(BTreeSet::from([
                FixableInvariant::DanglingFk(Reference::Week {
                    target: week,
                    site: WeekRefSite::ColloscopeInterrogation { slot },
                }),
                FixableInvariant::DanglingFk(Reference::Slot {
                    target: slot,
                    site: SlotRefSite::ColloscopeInterrogation { week },
                }),
            ]))
        );
    }
}

#[cfg(test)]
mod incompat_violations_tests {
    use super::*;
    use crate::InnerData;
    use crate::group_lists::{GroupList, GroupListParameters, PrefilledGroup};
    use crate::ids::{Id, IncompatId, TeacherId, WeekPatternId};
    use crate::incompats::{IncompatLevel, Incompatibility};
    use crate::periods::Periods;
    use crate::slots::{Slot, Slots};
    use crate::students::Student;
    use crate::subjects::{Subject, SubjectInterrogationParameters, SubjectParameters};
    use crate::teachers::Teacher;
    use crate::week_patterns::WeekPattern;
    use crate::weeks::{WeekDesc, Weeks};
    use chrono::{NaiveTime, Weekday as ChronoWeekday};
    use collomatique_time::{
        NonZeroMinutes, SlotStart, SlotWithDuration, Weekday, WholeMinuteTime,
    };
    use std::num::NonZeroU32;

    fn pid(n: u64) -> PeriodId {
        unsafe { PeriodId::new(n) }
    }
    fn wid(n: u64) -> WeekId {
        unsafe { WeekId::new(n) }
    }
    fn sid(n: u64) -> SubjectId {
        unsafe { SubjectId::new(n) }
    }
    fn tid(n: u64) -> TeacherId {
        unsafe { TeacherId::new(n) }
    }
    fn stid(n: u64) -> StudentId {
        unsafe { StudentId::new(n) }
    }
    fn sl_id(n: u64) -> SlotId {
        unsafe { SlotId::new(n) }
    }
    fn glid(n: u64) -> GroupListId {
        unsafe { GroupListId::new(n) }
    }
    fn wpid(n: u64) -> WeekPatternId {
        unsafe { WeekPatternId::new(n) }
    }
    fn inc_id(n: u64) -> IncompatId {
        unsafe { IncompatId::new(n) }
    }

    fn slot_start(day: ChronoWeekday, hour: u32, min: u32) -> SlotStart {
        SlotStart {
            weekday: Weekday(day),
            start_time: WholeMinuteTime::new(NaiveTime::from_hms_opt(hour, min, 0).unwrap())
                .unwrap(),
        }
    }

    fn window(day: ChronoWeekday, hour: u32, min: u32, duration_mins: u32) -> SlotWithDuration {
        SlotWithDuration::new(
            slot_start(day, hour, min),
            NonZeroMinutes::new(duration_mins).unwrap(),
        )
        .unwrap()
    }

    fn make_subject(
        name: &str,
        duration_mins: Option<u32>,
        excluded_periods: BTreeSet<PeriodId>,
    ) -> Subject {
        Subject {
            parameters: SubjectParameters {
                name: name.to_string(),
                interrogation_parameters: duration_mins.map(|mins| {
                    SubjectInterrogationParameters {
                        duration: NonZeroMinutes::new(mins).unwrap(),
                        ..SubjectInterrogationParameters::default()
                    }
                }),
            },
            excluded_periods,
            week_pattern: None,
        }
    }

    fn make_slot(subject_id: SubjectId, teacher_id: TeacherId, start_time: SlotStart) -> Slot {
        Slot {
            subject_id,
            teacher_id,
            start_time,
            extra_info: String::new(),
            week_pattern: None,
            cost: 0,
        }
    }

    fn make_teacher(subjects: impl IntoIterator<Item = SubjectId>) -> Teacher {
        Teacher {
            desc: Default::default(),
            subjects: subjects.into_iter().collect(),
        }
    }

    fn make_auto_group_list(group_count: usize) -> GroupList {
        GroupList::new(
            GroupListParameters {
                name: "Auto".into(),
                group_names: vec![None; group_count],
                ..GroupListParameters::default()
            },
            GroupListFilling::Automatic {
                excluded_students: BTreeSet::new(),
            },
        )
        .unwrap()
    }

    fn assert_batch_matches_per_cell(data: &InnerData, slots: &[SlotId], weeks: &[WeekId]) {
        let all = data.all_incompat_violations();
        for (&(slot, week), batch_violations) in &all {
            assert!(
                !batch_violations.is_empty(),
                "sparse batch map must omit empty violation vectors for ({slot:?}, {week:?})"
            );
            assert_eq!(
                batch_violations,
                &data.incompat_violations(slot, week),
                "batch map entry disagrees with per-cell query at ({slot:?}, {week:?})"
            );
        }
        for &slot in slots {
            for &week in weeks {
                let expected = data.incompat_violations(slot, week);
                let from_batch = all.get(&(slot, week)).cloned().unwrap_or_default();
                assert_eq!(
                    from_batch, expected,
                    "batch map disagrees with per-cell query at ({slot:?}, {week:?})"
                );
            }
        }
    }

    #[test]
    fn saturated_incompat_flags_overlapping_enrolled_active_cells_only() {
        let mut data = InnerData::default();
        let p1 = pid(1);
        let p2 = pid(2);
        let w1 = wid(10);
        let w_pat_excl = wid(11);
        let w_no_interrog = wid(12);
        let w2 = wid(13);

        let subj_math = sid(20);
        let subj_german = sid(21);
        let teacher = tid(30);

        let st_enrolled = stid(40);
        let st_not_enrolled = stid(41);

        let sl_overlap = sl_id(50);
        let sl_adj_before = sl_id(51);
        let sl_adj_after = sl_id(52);
        let sl_other_day = sl_id(53);

        let gl = glid(60);
        let wp_excl = wpid(70);
        let inc_german = inc_id(80);

        data.params.periods = Periods::from_ordered_ids(None, vec![p1, p2]).unwrap();
        data.params.weeks = Weeks::from_period_rows([
            (
                p1,
                vec![
                    (w1, WeekDesc::new(true)),
                    (w_pat_excl, WeekDesc::new(true)),
                    (w_no_interrog, WeekDesc::new(false)),
                ],
            ),
            (p2, vec![(w2, WeekDesc::new(true))]),
        ])
        .unwrap();

        data.params.subjects.ordered_subject_list = vec![
            (subj_math, make_subject("Math", Some(60), BTreeSet::new())),
            // Non-interrogated subject excluded on p2.
            (
                subj_german,
                make_subject("Allemand", None, BTreeSet::from([p2])),
            ),
        ]
        .try_into()
        .unwrap();

        data.params
            .teachers
            .teacher_map
            .insert(teacher, make_teacher([subj_math]));

        data.params
            .students
            .student_map
            .insert(st_enrolled, Student::default());
        data.params
            .students
            .student_map
            .insert(st_not_enrolled, Student::default());

        data.params.assignments.map.insert(
            (p1, subj_math),
            BTreeSet::from([st_enrolled, st_not_enrolled]),
        );
        data.params.assignments.map.insert(
            (p2, subj_math),
            BTreeSet::from([st_enrolled, st_not_enrolled]),
        );
        data.params
            .assignments
            .map
            .insert((p1, subj_german), BTreeSet::from([st_enrolled]));

        data.params.slots = Slots::from_subject_rows([(
            subj_math,
            vec![
                (
                    sl_overlap,
                    make_slot(subj_math, teacher, slot_start(ChronoWeekday::Mon, 9, 30)),
                ),
                (
                    sl_adj_before,
                    make_slot(subj_math, teacher, slot_start(ChronoWeekday::Mon, 9, 0)),
                ),
                (
                    sl_adj_after,
                    make_slot(subj_math, teacher, slot_start(ChronoWeekday::Mon, 11, 0)),
                ),
                (
                    sl_other_day,
                    make_slot(subj_math, teacher, slot_start(ChronoWeekday::Tue, 10, 0)),
                ),
            ],
        )])
        .unwrap();

        data.params
            .group_lists
            .group_list_map
            .insert(gl, make_auto_group_list(2));
        data.params
            .group_lists
            .subjects_associations
            .insert((p1, subj_math), gl);
        data.params
            .group_lists
            .subjects_associations
            .insert((p2, subj_math), gl);

        data.params.week_patterns.week_pattern_map.insert(
            wp_excl,
            WeekPattern {
                name: "Skip w_pat_excl".into(),
                excluded_weeks: BTreeSet::from([w_pat_excl]),
            },
        );

        data.params.incompats.incompat_map.insert(
            inc_german,
            Incompatibility {
                subject_id: subj_german,
                name: "Cours Allemand".into(),
                slots: vec![window(ChronoWeekday::Mon, 10, 0, 60)],
                minimum_free_slots: NonZeroU32::new(1).unwrap(),
                week_pattern_id: Some(wp_excl),
                level: IncompatLevel::Hard,
            },
        );

        data.colloscope
            .set_group_list(gl, BTreeMap::from([(st_enrolled, 0), (st_not_enrolled, 0)]));

        let all_slots = [sl_overlap, sl_adj_before, sl_adj_after, sl_other_day];
        for &slot in &all_slots {
            for &week in &[w1, w_pat_excl, w2] {
                data.colloscope
                    .set_interrogation(slot, week, BTreeSet::from([0]));
            }
        }

        assert_eq!(data.broken_invariants(), Ok(BTreeSet::new()));

        let all_weeks = [w1, w_pat_excl, w_no_interrog, w2];
        assert_batch_matches_per_cell(&data, &all_slots, &all_weeks);

        assert_eq!(
            data.all_incompat_violations(),
            BTreeMap::from([(
                (sl_overlap, w1),
                vec![IncompatViolation {
                    student: st_enrolled,
                    incompat: inc_german,
                    level: IncompatLevel::Hard,
                }]
            )])
        );

        // Even if a non-interrogation week carries a row in an unvalidated state,
        // it must never report a violation.
        let mut with_inactive_week = data.clone();
        with_inactive_week.colloscope.set_interrogation(
            sl_overlap,
            w_no_interrog,
            BTreeSet::from([0]),
        );
        assert!(
            with_inactive_week
                .incompat_violations(sl_overlap, w_no_interrog)
                .is_empty()
        );
        assert_batch_matches_per_cell(&with_inactive_week, &all_slots, &all_weeks);
    }

    #[test]
    fn non_saturated_incompat_counts_distinct_free_windows() {
        let mut data = InnerData::default();
        let p1 = pid(1);
        let w1 = wid(10);
        let subj = sid(20);
        let teacher = tid(30);
        let student = stid(40);
        let gl = glid(60);
        let inc = inc_id(80);

        let sl_w1_a = sl_id(50);
        let sl_w1_b = sl_id(51);
        let sl_w2 = sl_id(52);
        let sl_outside = sl_id(53);

        data.params.periods = Periods::from_ordered_ids(None, vec![p1]).unwrap();
        data.params.weeks =
            Weeks::from_period_rows([(p1, vec![(w1, WeekDesc::new(true))])]).unwrap();
        data.params.subjects.ordered_subject_list =
            vec![(subj, make_subject("Phys", Some(60), BTreeSet::new()))]
                .try_into()
                .unwrap();
        data.params
            .teachers
            .teacher_map
            .insert(teacher, make_teacher([subj]));
        data.params
            .students
            .student_map
            .insert(student, Student::default());
        data.params
            .assignments
            .map
            .insert((p1, subj), BTreeSet::from([student]));

        data.params.slots = Slots::from_subject_rows([(
            subj,
            vec![
                (
                    sl_w1_a,
                    make_slot(subj, teacher, slot_start(ChronoWeekday::Mon, 9, 30)),
                ),
                (
                    sl_w1_b,
                    make_slot(subj, teacher, slot_start(ChronoWeekday::Mon, 10, 30)),
                ),
                (
                    sl_w2,
                    make_slot(subj, teacher, slot_start(ChronoWeekday::Tue, 10, 0)),
                ),
                (
                    sl_outside,
                    make_slot(subj, teacher, slot_start(ChronoWeekday::Thu, 10, 0)),
                ),
            ],
        )])
        .unwrap();

        data.params
            .group_lists
            .group_list_map
            .insert(gl, make_auto_group_list(2));
        data.params
            .group_lists
            .subjects_associations
            .insert((p1, subj), gl);
        data.colloscope
            .set_group_list(gl, BTreeMap::from([(student, 0)]));

        // 3 disjoint windows, minimum_free_slots = 2 -> at most 1 window may be occupied.
        data.params.incompats.incompat_map.insert(
            inc,
            Incompatibility {
                subject_id: subj,
                name: "Sport".into(),
                slots: vec![
                    window(ChronoWeekday::Mon, 10, 0, 60),
                    window(ChronoWeekday::Tue, 10, 0, 60),
                    window(ChronoWeekday::Wed, 10, 0, 60),
                ],
                minimum_free_slots: NonZeroU32::new(2).unwrap(),
                week_pattern_id: None,
                level: IncompatLevel::Soft,
            },
        );

        let all_slots = [sl_w1_a, sl_w1_b, sl_w2, sl_outside];
        let all_weeks = [w1];
        let expected_violation = vec![IncompatViolation {
            student,
            incompat: inc,
            level: IncompatLevel::Soft,
        }];

        // 1 slot in 1 window -> 2 free windows -> no violation.
        data.colloscope
            .set_interrogation(sl_w1_a, w1, BTreeSet::from([0]));
        assert_eq!(data.broken_invariants(), Ok(BTreeSet::new()));
        assert!(data.all_incompat_violations().is_empty());
        assert_batch_matches_per_cell(&data, &all_slots, &all_weeks);

        // 2 slots in the SAME window -> still 2 distinct free windows -> no violation.
        data.colloscope
            .set_interrogation(sl_w1_b, w1, BTreeSet::from([0]));
        assert_eq!(data.broken_invariants(), Ok(BTreeSet::new()));
        assert!(data.all_incompat_violations().is_empty());
        assert_batch_matches_per_cell(&data, &all_slots, &all_weeks);

        // Slots in 2 windows + outside slot -> BOTH overlapping cells flagged, outside not flagged.
        data.colloscope
            .set_interrogation(sl_w1_b, w1, BTreeSet::new());
        data.colloscope
            .set_interrogation(sl_w2, w1, BTreeSet::from([0]));
        data.colloscope
            .set_interrogation(sl_outside, w1, BTreeSet::from([0]));
        assert_eq!(data.broken_invariants(), Ok(BTreeSet::new()));
        assert_eq!(
            data.all_incompat_violations(),
            BTreeMap::from([
                ((sl_w1_a, w1), expected_violation.clone()),
                ((sl_w2, w1), expected_violation.clone()),
            ])
        );
        assert_batch_matches_per_cell(&data, &all_slots, &all_weeks);

        // 3 slots across 2 windows -> all 3 overlapping cells flagged (outside still clean).
        data.colloscope
            .set_interrogation(sl_w1_b, w1, BTreeSet::from([0]));
        assert_eq!(data.broken_invariants(), Ok(BTreeSet::new()));
        assert_eq!(
            data.all_incompat_violations(),
            BTreeMap::from([
                ((sl_w1_a, w1), expected_violation.clone()),
                ((sl_w1_b, w1), expected_violation.clone()),
                ((sl_w2, w1), expected_violation),
            ])
        );
        assert_batch_matches_per_cell(&data, &all_slots, &all_weeks);
    }

    #[test]
    fn per_period_override_and_not_enforced_reported_with_resolved_level() {
        let mut data = InnerData::default();
        let p1 = pid(1);
        let p2 = pid(2);
        let w1 = wid(10);
        let w2 = wid(11);
        let subj = sid(20);
        let teacher = tid(30);
        let st1 = stid(40);
        let st2 = stid(41);
        let sl = sl_id(50);
        let gl = glid(60);
        let inc_soft = inc_id(80);
        let inc_not_enforced = inc_id(81);

        data.params.periods = Periods::from_ordered_ids(None, vec![p1, p2]).unwrap();
        data.params.weeks = Weeks::from_period_rows([
            (p1, vec![(w1, WeekDesc::new(true))]),
            (p2, vec![(w2, WeekDesc::new(true))]),
        ])
        .unwrap();
        data.params.subjects.ordered_subject_list =
            vec![(subj, make_subject("Math", Some(60), BTreeSet::new()))]
                .try_into()
                .unwrap();
        data.params
            .teachers
            .teacher_map
            .insert(teacher, make_teacher([subj]));
        data.params
            .students
            .student_map
            .insert(st1, Student::default());
        data.params
            .students
            .student_map
            .insert(st2, Student::default());
        data.params
            .assignments
            .map
            .insert((p1, subj), BTreeSet::from([st1, st2]));
        data.params
            .assignments
            .map
            .insert((p2, subj), BTreeSet::from([st1, st2]));
        data.params.slots = Slots::from_subject_rows([(
            subj,
            vec![(
                sl,
                make_slot(subj, teacher, slot_start(ChronoWeekday::Mon, 10, 0)),
            )],
        )])
        .unwrap();
        data.params
            .group_lists
            .group_list_map
            .insert(gl, make_auto_group_list(2));
        data.params
            .group_lists
            .subjects_associations
            .insert((p1, subj), gl);
        data.params
            .group_lists
            .subjects_associations
            .insert((p2, subj), gl);
        data.colloscope
            .set_group_list(gl, BTreeMap::from([(st1, 0), (st2, 0)]));
        data.colloscope
            .set_interrogation(sl, w1, BTreeSet::from([0]));
        data.colloscope
            .set_interrogation(sl, w2, BTreeSet::from([0]));

        data.params.incompats.incompat_map.insert(
            inc_soft,
            Incompatibility {
                subject_id: subj,
                name: "Soft default".into(),
                slots: vec![window(ChronoWeekday::Mon, 10, 0, 60)],
                minimum_free_slots: NonZeroU32::new(1).unwrap(),
                week_pattern_id: None,
                level: IncompatLevel::Soft,
            },
        );
        data.params.incompats.incompat_map.insert(
            inc_not_enforced,
            Incompatibility {
                subject_id: subj,
                name: "Not enforced default".into(),
                slots: vec![window(ChronoWeekday::Mon, 10, 0, 60)],
                minimum_free_slots: NonZeroU32::new(1).unwrap(),
                week_pattern_id: None,
                level: IncompatLevel::NotEnforced,
            },
        );

        data.params
            .incompats
            .overrides
            .insert((p1, st1, inc_soft), IncompatLevel::Hard);
        data.params
            .incompats
            .overrides
            .insert((p1, st2, inc_soft), IncompatLevel::NotEnforced);
        data.params
            .incompats
            .overrides
            .insert((p2, st2, inc_soft), IncompatLevel::Hard);

        assert_eq!(data.broken_invariants(), Ok(BTreeSet::new()));
        assert_batch_matches_per_cell(&data, &[sl], &[w1, w2]);

        assert_eq!(
            data.incompat_violations(sl, w1),
            vec![
                IncompatViolation {
                    student: st1,
                    incompat: inc_soft,
                    level: IncompatLevel::Hard,
                },
                IncompatViolation {
                    student: st1,
                    incompat: inc_not_enforced,
                    level: IncompatLevel::NotEnforced,
                },
                IncompatViolation {
                    student: st2,
                    incompat: inc_soft,
                    level: IncompatLevel::NotEnforced,
                },
                IncompatViolation {
                    student: st2,
                    incompat: inc_not_enforced,
                    level: IncompatLevel::NotEnforced,
                },
            ]
        );

        assert_eq!(
            data.incompat_violations(sl, w2),
            vec![
                IncompatViolation {
                    student: st1,
                    incompat: inc_soft,
                    level: IncompatLevel::Soft,
                },
                IncompatViolation {
                    student: st1,
                    incompat: inc_not_enforced,
                    level: IncompatLevel::NotEnforced,
                },
                IncompatViolation {
                    student: st2,
                    incompat: inc_soft,
                    level: IncompatLevel::Hard,
                },
                IncompatViolation {
                    student: st2,
                    incompat: inc_not_enforced,
                    level: IncompatLevel::NotEnforced,
                },
            ]
        );
    }

    #[test]
    fn overlapping_windows_of_same_incompat_deduplicated() {
        let mut data = InnerData::default();
        let p1 = pid(1);
        let w1 = wid(10);
        let subj = sid(20);
        let teacher = tid(30);
        let student = stid(40);
        let sl = sl_id(50);
        let gl = glid(60);
        let inc_sat = inc_id(80);
        let inc_nonsat = inc_id(81);

        data.params.periods = Periods::from_ordered_ids(None, vec![p1]).unwrap();
        data.params.weeks =
            Weeks::from_period_rows([(p1, vec![(w1, WeekDesc::new(true))])]).unwrap();
        data.params.subjects.ordered_subject_list =
            vec![(subj, make_subject("Math", Some(60), BTreeSet::new()))]
                .try_into()
                .unwrap();
        data.params
            .teachers
            .teacher_map
            .insert(teacher, make_teacher([subj]));
        data.params
            .students
            .student_map
            .insert(student, Student::default());
        data.params
            .assignments
            .map
            .insert((p1, subj), BTreeSet::from([student]));
        data.params.slots = Slots::from_subject_rows([(
            subj,
            vec![(
                sl,
                make_slot(subj, teacher, slot_start(ChronoWeekday::Mon, 10, 0)),
            )],
        )])
        .unwrap();
        data.params
            .group_lists
            .group_list_map
            .insert(gl, make_auto_group_list(2));
        data.params
            .group_lists
            .subjects_associations
            .insert((p1, subj), gl);
        data.colloscope
            .set_group_list(gl, BTreeMap::from([(student, 0)]));
        data.colloscope
            .set_interrogation(sl, w1, BTreeSet::from([0]));

        // Saturated incompat: two windows both overlap Mon 10:00-11:00.
        data.params.incompats.incompat_map.insert(
            inc_sat,
            Incompatibility {
                subject_id: subj,
                name: "Saturated double overlap".into(),
                slots: vec![
                    window(ChronoWeekday::Mon, 9, 30, 60),
                    window(ChronoWeekday::Mon, 10, 30, 60),
                ],
                minimum_free_slots: NonZeroU32::new(2).unwrap(),
                week_pattern_id: None,
                level: IncompatLevel::Hard,
            },
        );

        // Non-saturated incompat: 3 windows, min_free = 2; two windows overlap Mon 10:00-11:00,
        // leaving only the Tue window free (1 < 2). Must still emit a single violation.
        data.params.incompats.incompat_map.insert(
            inc_nonsat,
            Incompatibility {
                subject_id: subj,
                name: "Non-saturated double overlap".into(),
                slots: vec![
                    window(ChronoWeekday::Mon, 9, 30, 60),
                    window(ChronoWeekday::Mon, 10, 30, 60),
                    window(ChronoWeekday::Tue, 10, 0, 60),
                ],
                minimum_free_slots: NonZeroU32::new(2).unwrap(),
                week_pattern_id: None,
                level: IncompatLevel::Soft,
            },
        );

        assert_eq!(data.broken_invariants(), Ok(BTreeSet::new()));
        assert_batch_matches_per_cell(&data, &[sl], &[w1]);

        assert_eq!(
            data.incompat_violations(sl, w1),
            vec![
                IncompatViolation {
                    student,
                    incompat: inc_sat,
                    level: IncompatLevel::Hard,
                },
                IncompatViolation {
                    student,
                    incompat: inc_nonsat,
                    level: IncompatLevel::Soft,
                },
            ]
        );
    }

    #[test]
    fn impossible_threshold_flags_only_overlapping_occupied_cells() {
        let mut data = InnerData::default();
        let p1 = pid(1);
        let w1 = wid(10);
        let subj = sid(20);
        let teacher = tid(30);
        let student = stid(40);
        let sl_overlap_occupied = sl_id(50);
        let sl_overlap_empty = sl_id(51);
        let sl_outside_occupied = sl_id(52);
        let gl = glid(60);
        let inc = inc_id(80);

        data.params.periods = Periods::from_ordered_ids(None, vec![p1]).unwrap();
        data.params.weeks =
            Weeks::from_period_rows([(p1, vec![(w1, WeekDesc::new(true))])]).unwrap();
        data.params.subjects.ordered_subject_list =
            vec![(subj, make_subject("Math", Some(60), BTreeSet::new()))]
                .try_into()
                .unwrap();
        data.params
            .teachers
            .teacher_map
            .insert(teacher, make_teacher([subj]));
        data.params
            .students
            .student_map
            .insert(student, Student::default());
        data.params
            .assignments
            .map
            .insert((p1, subj), BTreeSet::from([student]));
        data.params.slots = Slots::from_subject_rows([(
            subj,
            vec![
                (
                    sl_overlap_occupied,
                    make_slot(subj, teacher, slot_start(ChronoWeekday::Mon, 10, 0)),
                ),
                (
                    sl_overlap_empty,
                    make_slot(subj, teacher, slot_start(ChronoWeekday::Mon, 10, 30)),
                ),
                (
                    sl_outside_occupied,
                    make_slot(subj, teacher, slot_start(ChronoWeekday::Tue, 10, 0)),
                ),
            ],
        )])
        .unwrap();
        data.params
            .group_lists
            .group_list_map
            .insert(gl, make_auto_group_list(2));
        data.params
            .group_lists
            .subjects_associations
            .insert((p1, subj), gl);
        data.colloscope
            .set_group_list(gl, BTreeMap::from([(student, 0)]));
        data.colloscope
            .set_interrogation(sl_overlap_occupied, w1, BTreeSet::from([0]));
        data.colloscope
            .set_interrogation(sl_outside_occupied, w1, BTreeSet::from([0]));

        // Impossible threshold: minimum_free_slots (2) > slots.len() (1).
        data.params.incompats.incompat_map.insert(
            inc,
            Incompatibility {
                subject_id: subj,
                name: "Impossible".into(),
                slots: vec![window(ChronoWeekday::Mon, 10, 0, 60)],
                minimum_free_slots: NonZeroU32::new(2).unwrap(),
                week_pattern_id: None,
                level: IncompatLevel::Hard,
            },
        );

        assert_eq!(data.broken_invariants(), Ok(BTreeSet::new()));
        let all_slots = [sl_overlap_occupied, sl_overlap_empty, sl_outside_occupied];
        assert_batch_matches_per_cell(&data, &all_slots, &[w1]);

        assert_eq!(
            data.all_incompat_violations(),
            BTreeMap::from([(
                (sl_overlap_occupied, w1),
                vec![IncompatViolation {
                    student,
                    incompat: inc,
                    level: IncompatLevel::Hard,
                }]
            )])
        );
    }

    #[test]
    fn prefilled_group_list_and_shared_list_enrollment_filtering() {
        let mut data = InnerData::default();
        let p1 = pid(1);
        let w1 = wid(10);
        let subj_a = sid(20);
        let subj_b = sid(21);
        let subj_incompat = sid(22);
        let teacher = tid(30);
        let st_both = stid(40);
        let st_only_a = stid(41);
        let sl_a = sl_id(50);
        let sl_b = sl_id(51);
        let gl_prefilled = glid(60);
        let inc = inc_id(80);

        data.params.periods = Periods::from_ordered_ids(None, vec![p1]).unwrap();
        data.params.weeks =
            Weeks::from_period_rows([(p1, vec![(w1, WeekDesc::new(true))])]).unwrap();
        data.params.subjects.ordered_subject_list = vec![
            (subj_a, make_subject("Math", Some(60), BTreeSet::new())),
            (subj_b, make_subject("Phys", Some(60), BTreeSet::new())),
            (subj_incompat, make_subject("Option", None, BTreeSet::new())),
        ]
        .try_into()
        .unwrap();
        data.params
            .teachers
            .teacher_map
            .insert(teacher, make_teacher([subj_a, subj_b]));
        data.params
            .students
            .student_map
            .insert(st_both, Student::default());
        data.params
            .students
            .student_map
            .insert(st_only_a, Student::default());

        // Both students attend subj_a and subj_incompat; only st_both attends subj_b.
        data.params
            .assignments
            .map
            .insert((p1, subj_a), BTreeSet::from([st_both, st_only_a]));
        data.params
            .assignments
            .map
            .insert((p1, subj_b), BTreeSet::from([st_both]));
        data.params
            .assignments
            .map
            .insert((p1, subj_incompat), BTreeSet::from([st_both, st_only_a]));

        data.params.slots = Slots::from_subject_rows([
            (
                subj_a,
                vec![(
                    sl_a,
                    make_slot(subj_a, teacher, slot_start(ChronoWeekday::Mon, 10, 0)),
                )],
            ),
            (
                subj_b,
                vec![(
                    sl_b,
                    make_slot(subj_b, teacher, slot_start(ChronoWeekday::Mon, 10, 0)),
                )],
            ),
        ])
        .unwrap();

        // Prefilled group list shared between subj_a and subj_b with both students in group 0.
        let prefilled = GroupList::new(
            GroupListParameters {
                name: "Prefilled shared".into(),
                group_names: vec![None, None],
                ..GroupListParameters::default()
            },
            GroupListFilling::Prefilled {
                groups: vec![
                    PrefilledGroup {
                        students: BTreeSet::from([st_both, st_only_a]),
                    },
                    PrefilledGroup::default(),
                ],
            },
        )
        .unwrap();
        data.params
            .group_lists
            .group_list_map
            .insert(gl_prefilled, prefilled);
        data.params
            .group_lists
            .subjects_associations
            .insert((p1, subj_a), gl_prefilled);
        data.params
            .group_lists
            .subjects_associations
            .insert((p1, subj_b), gl_prefilled);

        data.params.incompats.incompat_map.insert(
            inc,
            Incompatibility {
                subject_id: subj_incompat,
                name: "Option Monday".into(),
                slots: vec![window(ChronoWeekday::Mon, 10, 0, 60)],
                minimum_free_slots: NonZeroU32::new(1).unwrap(),
                week_pattern_id: None,
                level: IncompatLevel::Hard,
            },
        );

        data.colloscope
            .set_interrogation(sl_a, w1, BTreeSet::from([0]));
        data.colloscope
            .set_interrogation(sl_b, w1, BTreeSet::from([0]));

        assert_eq!(data.broken_invariants(), Ok(BTreeSet::new()));
        assert_batch_matches_per_cell(&data, &[sl_a, sl_b], &[w1]);

        assert_eq!(
            data.incompat_violations(sl_a, w1),
            vec![
                IncompatViolation {
                    student: st_both,
                    incompat: inc,
                    level: IncompatLevel::Hard,
                },
                IncompatViolation {
                    student: st_only_a,
                    incompat: inc,
                    level: IncompatLevel::Hard,
                },
            ]
        );
        // st_only_a is in group 0 of the shared prefilled list, but is NOT enrolled in subj_b.
        assert_eq!(
            data.incompat_violations(sl_b, w1),
            vec![IncompatViolation {
                student: st_both,
                incompat: inc,
                level: IncompatLevel::Hard,
            }]
        );
    }

    #[test]
    fn unknown_ids_return_empty_without_panicking() {
        let empty = InnerData::default();
        let unknown_slot = sl_id(900);
        let unknown_week = wid(901);

        assert_eq!(empty.broken_invariants(), Ok(BTreeSet::new()));
        assert!(
            empty
                .incompat_violations(unknown_slot, unknown_week)
                .is_empty()
        );
        assert!(empty.all_incompat_violations().is_empty());
        assert_batch_matches_per_cell(&empty, &[unknown_slot], &[unknown_week]);

        // Populated valid state queried with unknown slot / unknown week.
        let mut data = InnerData::default();
        let p1 = pid(1);
        let w1 = wid(10);
        let subj = sid(20);
        let teacher = tid(30);
        let student = stid(40);
        let sl = sl_id(50);
        let gl = glid(60);
        let inc = inc_id(80);

        data.params.periods = Periods::from_ordered_ids(None, vec![p1]).unwrap();
        data.params.weeks =
            Weeks::from_period_rows([(p1, vec![(w1, WeekDesc::new(true))])]).unwrap();
        data.params.subjects.ordered_subject_list =
            vec![(subj, make_subject("Math", Some(60), BTreeSet::new()))]
                .try_into()
                .unwrap();
        data.params
            .teachers
            .teacher_map
            .insert(teacher, make_teacher([subj]));
        data.params
            .students
            .student_map
            .insert(student, Student::default());
        data.params
            .assignments
            .map
            .insert((p1, subj), BTreeSet::from([student]));
        data.params.slots = Slots::from_subject_rows([(
            subj,
            vec![(
                sl,
                make_slot(subj, teacher, slot_start(ChronoWeekday::Mon, 10, 0)),
            )],
        )])
        .unwrap();
        data.params
            .group_lists
            .group_list_map
            .insert(gl, make_auto_group_list(2));
        data.params
            .group_lists
            .subjects_associations
            .insert((p1, subj), gl);
        data.colloscope
            .set_group_list(gl, BTreeMap::from([(student, 0)]));
        data.colloscope
            .set_interrogation(sl, w1, BTreeSet::from([0]));
        data.params.incompats.incompat_map.insert(
            inc,
            Incompatibility {
                subject_id: subj,
                name: "Conflict".into(),
                slots: vec![window(ChronoWeekday::Mon, 10, 0, 60)],
                minimum_free_slots: NonZeroU32::new(1).unwrap(),
                week_pattern_id: None,
                level: IncompatLevel::Hard,
            },
        );

        assert_eq!(data.broken_invariants(), Ok(BTreeSet::new()));
        assert!(data.incompat_violations(unknown_slot, w1).is_empty());
        assert!(data.incompat_violations(sl, unknown_week).is_empty());
        assert!(
            data.incompat_violations(unknown_slot, unknown_week)
                .is_empty()
        );
        assert_batch_matches_per_cell(&data, &[sl, unknown_slot], &[w1, unknown_week]);
    }
}
