use std::collections::BTreeMap;

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum GroupListsUpdateOp {
    AddNewGroupList(collomatique_state_colloscopes::group_lists::GroupList),
    /// Replaces a whole group list's definition; any existing colloscope
    /// placements or interrogation cells left out of range are repaired by the
    /// cascade.
    UpdateGroupList(
        collomatique_state_colloscopes::GroupListId,
        collomatique_state_colloscopes::group_lists::GroupList,
    ),
    /// Duplicates an existing group list's structural parameters with a new
    /// name and copies all of its student placements, without copying subject
    /// associations.
    DuplicateGroupList(collomatique_state_colloscopes::GroupListId, String),
    DeleteGroupList(collomatique_state_colloscopes::GroupListId),
    AssignGroupListToSubject(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::SubjectId,
        Option<collomatique_state_colloscopes::GroupListId>,
    ),
    /// Assigns a group list (or clears it with `None`) for a subject on every
    /// period where that subject is active, in one undo slot.
    AssignGroupListToSubjectAllPeriods(
        collomatique_state_colloscopes::SubjectId,
        Option<collomatique_state_colloscopes::GroupListId>,
    ),
    /// Sets the associated group list (or clears it with `None`) for a subject on
    /// a batch of periods in one undo slot.
    UpdateSubjectAssociations(
        collomatique_state_colloscopes::SubjectId,
        BTreeMap<
            collomatique_state_colloscopes::PeriodId,
            Option<collomatique_state_colloscopes::GroupListId>,
        >,
    ),
    /// Copies all group list associations from the source period to each target
    /// period in one undo slot, skipping subjects excluded on either period or
    /// without interrogations.
    DuplicatePeriodAssociations(
        collomatique_state_colloscopes::PeriodId,
        std::collections::BTreeSet<collomatique_state_colloscopes::PeriodId>,
    ),
    /// Removes every group list the document holds, one `DeleteGroupList` at a
    /// time. Everything that named a list goes with it — the associations, the
    /// colloscope placement rows, the colles left out of range — all of it the
    /// cascade's business, exactly as for the single removal.
    DeleteAllGroupLists,
    /// Drops every `(this period, subject) → group list` association, leaving
    /// the lists themselves alone: a list no association names any more is an
    /// ordinary document.
    ClearPeriodAssociations(collomatique_state_colloscopes::PeriodId),
    /// Lands the output of the automatic group-list generation as one undo
    /// slot: each entry is a group list, its placements, and the `(period,
    /// subject)` coordinates it must be associated to. Associations overwrite
    /// whatever the coordinate held; a list orphaned that way is kept, not
    /// deleted.
    AddGeneratedGroupLists(
        Vec<(
            collomatique_state_colloscopes::group_lists::GroupList,
            BTreeMap<collomatique_state_colloscopes::StudentId, u32>,
            std::collections::BTreeSet<(
                collomatique_state_colloscopes::PeriodId,
                collomatique_state_colloscopes::SubjectId,
            )>,
        )>,
    ),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum GroupListsUpdateError {
    #[error(transparent)]
    UpdateGroupList(#[from] UpdateGroupListError),
    #[error(transparent)]
    DuplicateGroupList(#[from] DuplicateGroupListError),
    #[error(transparent)]
    DeleteGroupList(#[from] DeleteGroupListError),
    #[error(transparent)]
    AssignGroupListToSubject(#[from] AssignGroupListToSubjectError),
    #[error(transparent)]
    AssignGroupListToSubjectAllPeriods(#[from] AssignGroupListToSubjectAllPeriodsError),
    #[error(transparent)]
    UpdateSubjectAssociations(#[from] UpdateSubjectAssociationsError),
    #[error(transparent)]
    DuplicatePeriodAssociations(#[from] DuplicatePeriodAssociationsError),
    #[error(transparent)]
    ClearPeriodAssociations(#[from] ClearPeriodAssociationsError),
    #[error(transparent)]
    AddGeneratedGroupLists(#[from] AddGeneratedGroupListsError),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum UpdateGroupListError {
    #[error("Group list id ({0:?}) is invalid")]
    InvalidGroupListId(collomatique_state_colloscopes::GroupListId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum DuplicateGroupListError {
    #[error("Group list ID {0:?} is invalid")]
    InvalidGroupListId(collomatique_state_colloscopes::GroupListId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum DeleteGroupListError {
    #[error("Group list ID {0:?} is invalid")]
    InvalidGroupListId(collomatique_state_colloscopes::GroupListId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum AssignGroupListToSubjectError {
    #[error("Group list ID {0:?} is invalid")]
    InvalidGroupListId(collomatique_state_colloscopes::GroupListId),
    #[error("Subject ID {0:?} is invalid")]
    InvalidSubjectId(collomatique_state_colloscopes::SubjectId),
    #[error("Period ID {0:?} is invalid")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),
    #[error("Subject {0:?} has no interrogation and does not need a group list")]
    SubjectHasNoInterrogation(collomatique_state_colloscopes::SubjectId),
    #[error("invalid subject id {0:?} for period {1:?}")]
    SubjectDoesNotRunOnPeriod(
        collomatique_state_colloscopes::SubjectId,
        collomatique_state_colloscopes::PeriodId,
    ),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum AssignGroupListToSubjectAllPeriodsError {
    #[error("Group list ID {0:?} is invalid")]
    InvalidGroupListId(collomatique_state_colloscopes::GroupListId),
    #[error("Subject ID {0:?} is invalid")]
    InvalidSubjectId(collomatique_state_colloscopes::SubjectId),
    #[error("Subject {0:?} has no interrogation and does not need a group list")]
    SubjectHasNoInterrogation(collomatique_state_colloscopes::SubjectId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum UpdateSubjectAssociationsError {
    #[error("Group list ID {0:?} is invalid")]
    InvalidGroupListId(collomatique_state_colloscopes::GroupListId),
    #[error("Subject ID {0:?} is invalid")]
    InvalidSubjectId(collomatique_state_colloscopes::SubjectId),
    #[error("Period ID {0:?} is invalid")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),
    #[error("Subject {0:?} has no interrogation and does not need a group list")]
    SubjectHasNoInterrogation(collomatique_state_colloscopes::SubjectId),
    #[error("invalid subject id {0:?} for period {1:?}")]
    SubjectDoesNotRunOnPeriod(
        collomatique_state_colloscopes::SubjectId,
        collomatique_state_colloscopes::PeriodId,
    ),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum DuplicatePeriodAssociationsError {
    #[error("invalid period id ({0:?})")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),
    #[error("source period id ({0:?}) cannot also be a target period")]
    SourceInTargets(collomatique_state_colloscopes::PeriodId),
}

/// The one way clearing a period can be wrong. Everything else the coordinates
/// could be blamed for — a subject with no interrogations, a subject excluded
/// from the period — is implied by there *being* an association to clear.
#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum ClearPeriodAssociationsError {
    /// period id is invalid
    #[error("invalid period id ({0:?})")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),
}

/// The ways the generated payload can be wrong: a placement naming a student
/// the document does not have or an out-of-bounds group number, or a coverage
/// pair naming a coordinate no association can be written at.
///
/// There is no `InvalidGroupListId` arm: every association the composite writes
/// names the list the session has just issued, so a caller cannot name a bad
/// one.
#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum AddGeneratedGroupListsError {
    #[error("Student id ({0:?}) is invalid")]
    InvalidStudentId(collomatique_state_colloscopes::StudentId),
    #[error("Group number {1} is out of bounds for student {0:?}")]
    GroupNumOutOfBounds(collomatique_state_colloscopes::StudentId, u32),
    #[error("Subject ID {0:?} is invalid")]
    InvalidSubjectId(collomatique_state_colloscopes::SubjectId),
    #[error("Period ID {0:?} is invalid")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),
    #[error("Subject {0:?} has no interrogation and does not need a group list")]
    SubjectHasNoInterrogation(collomatique_state_colloscopes::SubjectId),
    #[error("invalid subject id {0:?} for period {1:?}")]
    SubjectDoesNotRunOnPeriod(
        collomatique_state_colloscopes::SubjectId,
        collomatique_state_colloscopes::PeriodId,
    ),
}

impl GroupListsUpdateOp {
    pub(crate) fn apply_to_session<T: collomatique_state::traits::Manager<Data = Data>>(
        &self,
        session: &mut CascadeSession<T>,
    ) -> Result<Option<collomatique_state_colloscopes::GroupListId>, GroupListsUpdateError> {
        match self {
            Self::AddNewGroupList(group_list) => {
                let result = session
                    .apply(collomatique_state_colloscopes::Op::GroupList(
                        collomatique_state_colloscopes::GroupListOp::Add(group_list.clone()),
                    ))
                    .expect("a list nothing names yet contradicts nothing");
                let Some(collomatique_state_colloscopes::NewId::GroupListId(new_id)) = result
                else {
                    panic!("Unexpected result from GroupListOp::Add");
                };
                Ok(Some(new_id))
            }
            Self::UpdateGroupList(group_list_id, group_list) => {
                if !session
                    .get_data()
                    .get_inner_data()
                    .params
                    .group_lists
                    .group_list_map
                    .contains(group_list_id)
                {
                    return Err(UpdateGroupListError::InvalidGroupListId(*group_list_id).into());
                }

                let result = session
                    .apply(collomatique_state_colloscopes::Op::GroupList(
                        collomatique_state_colloscopes::GroupListOp::Update(
                            *group_list_id,
                            group_list.clone(),
                        ),
                    ))
                    .expect("the cascade repairs whatever a new payload contradicts");
                assert!(result.is_none());

                Ok(None)
            }
            Self::DuplicateGroupList(source_id, new_name) => {
                let Some(source) = session
                    .get_data()
                    .get_inner_data()
                    .params
                    .group_lists
                    .group_list_map
                    .get(source_id)
                else {
                    return Err(DuplicateGroupListError::InvalidGroupListId(*source_id).into());
                };

                let mut copied = source.clone();
                copied.params.name = new_name.clone();

                let source_placements = session
                    .get_data()
                    .get_inner_data()
                    .colloscope
                    .group_list(*source_id)
                    .cloned()
                    .unwrap_or_default();

                let result = session
                    .apply(collomatique_state_colloscopes::Op::GroupList(
                        collomatique_state_colloscopes::GroupListOp::Add(copied),
                    ))
                    .expect("a list nothing names yet contradicts nothing");
                let Some(collomatique_state_colloscopes::NewId::GroupListId(new_id)) = result
                else {
                    panic!("Unexpected result from GroupListOp::Add");
                };

                if !source_placements.is_empty() {
                    let result = session
                        .apply(collomatique_state_colloscopes::Op::Colloscope(
                            collomatique_state_colloscopes::ColloscopeOp::SetGroupList(
                                new_id,
                                source_placements,
                            ),
                        ))
                        .expect("copied placements are in-bounds for the cloned group count");
                    assert!(result.is_none());
                }

                Ok(Some(new_id))
            }
            Self::DeleteGroupList(group_list_id) => {
                if !session
                    .get_data()
                    .get_inner_data()
                    .params
                    .group_lists
                    .group_list_map
                    .contains(group_list_id)
                {
                    return Err(DeleteGroupListError::InvalidGroupListId(*group_list_id).into());
                };

                let result = session
                    .apply(collomatique_state_colloscopes::Op::GroupList(
                        collomatique_state_colloscopes::GroupListOp::Remove(*group_list_id),
                    ))
                    // The old body panicked here when a subject association
                    // still named the list — five cleaning scans were supposed
                    // to have emptied the way, three of them undoing the doomed
                    // list's own filling first, which the removal takes with it
                    // anyway. Both sites a removal leaves dangling are the
                    // cascade's business now: every association goes, the
                    // colloscope placement row goes, and each dropped
                    // association takes the group numbers of the colles at its
                    // coordinate with it.
                    .expect("the cascade repairs everything a removed list leaves behind");
                assert!(result.is_none());

                Ok(None)
            }
            Self::AssignGroupListToSubject(period_id, subject_id, group_list_id_opt) => {
                let Some(subject) = session
                    .get_data()
                    .get_inner_data()
                    .params
                    .subjects
                    .find_subject(*subject_id)
                else {
                    return Err(AssignGroupListToSubjectError::InvalidSubjectId(*subject_id).into());
                };

                if subject.parameters.interrogation_parameters.is_none() {
                    return Err(AssignGroupListToSubjectError::SubjectHasNoInterrogation(
                        *subject_id,
                    )
                    .into());
                }

                if subject.excluded_periods.contains(period_id) {
                    return Err(AssignGroupListToSubjectError::SubjectDoesNotRunOnPeriod(
                        *subject_id,
                        *period_id,
                    )
                    .into());
                }

                if session
                    .get_data()
                    .get_inner_data()
                    .params
                    .periods
                    .find_period_position(*period_id)
                    .is_none()
                {
                    return Err(AssignGroupListToSubjectError::InvalidPeriodId(*period_id).into());
                }

                if let Some(group_list_id) = group_list_id_opt
                    && !session
                        .get_data()
                        .get_inner_data()
                        .params
                        .group_lists
                        .group_list_map
                        .contains(group_list_id)
                {
                    return Err(
                        AssignGroupListToSubjectError::InvalidGroupListId(*group_list_id).into(),
                    );
                }

                let result = session
                    .apply(collomatique_state_colloscopes::Op::GroupList(
                        collomatique_state_colloscopes::GroupListOp::AssignToSubject(
                            *period_id,
                            *subject_id,
                            *group_list_id_opt,
                        ),
                    ))
                    // The three ids the entry carries are checked just above,
                    // and the two predicates watching an association — a
                    // subject with no interrogations, a subject that does not
                    // run on the period — are the two prechecks between them.
                    // What is left is the colles already written at this
                    // coordinate: a list with fewer groups than they name (or no
                    // list at all, which puts the bound at zero) leaves them out
                    // of range, and the cascade trims them one group at a time.
                    .expect("the cascade trims whatever colles the new bound leaves out of range");
                assert!(result.is_none());

                Ok(None)
            }
            Self::AssignGroupListToSubjectAllPeriods(subject_id, group_list_id_opt) => {
                let active_periods: Vec<_> = {
                    let params = &session.get_data().get_inner_data().params;
                    let Some(subject) = params.subjects.find_subject(*subject_id) else {
                        return Err(AssignGroupListToSubjectAllPeriodsError::InvalidSubjectId(
                            *subject_id,
                        )
                        .into());
                    };

                    if subject.parameters.interrogation_parameters.is_none() {
                        return Err(
                            AssignGroupListToSubjectAllPeriodsError::SubjectHasNoInterrogation(
                                *subject_id,
                            )
                            .into(),
                        );
                    }

                    if let Some(group_list_id) = group_list_id_opt
                        && !params.group_lists.group_list_map.contains(group_list_id)
                    {
                        return Err(AssignGroupListToSubjectAllPeriodsError::InvalidGroupListId(
                            *group_list_id,
                        )
                        .into());
                    }

                    // Read once, before the loop (the frame rule): no repair a
                    // cascade can make alters periods, subject exclusions, or
                    // group list existence, so the active periods planned
                    // against the pre-state stay valid op after op.
                    params
                        .periods
                        .period_ids()
                        .filter(|period_id| !subject.excluded_periods.contains(period_id))
                        .collect()
                };

                for period_id in active_periods {
                    let result = session
                        .apply(collomatique_state_colloscopes::Op::GroupList(
                            collomatique_state_colloscopes::GroupListOp::AssignToSubject(
                                period_id,
                                *subject_id,
                                *group_list_id_opt,
                            ),
                        ))
                        .expect(
                            "the cascade trims whatever colles the new bound leaves out of range",
                        );
                    assert!(result.is_none());
                }

                Ok(None)
            }
            Self::UpdateSubjectAssociations(subject_id, associations) => {
                {
                    let params = &session.get_data().get_inner_data().params;
                    let Some(subject) = params.subjects.find_subject(*subject_id) else {
                        return Err(
                            UpdateSubjectAssociationsError::InvalidSubjectId(*subject_id).into(),
                        );
                    };

                    if subject.parameters.interrogation_parameters.is_none() {
                        return Err(UpdateSubjectAssociationsError::SubjectHasNoInterrogation(
                            *subject_id,
                        )
                        .into());
                    }

                    for (period_id, group_list_id_opt) in associations {
                        if params.periods.find_period_position(*period_id).is_none() {
                            return Err(UpdateSubjectAssociationsError::InvalidPeriodId(
                                *period_id,
                            )
                            .into());
                        }

                        if subject.excluded_periods.contains(period_id) {
                            return Err(UpdateSubjectAssociationsError::SubjectDoesNotRunOnPeriod(
                                *subject_id,
                                *period_id,
                            )
                            .into());
                        }

                        if let Some(group_list_id) = group_list_id_opt
                            && !params.group_lists.group_list_map.contains(group_list_id)
                        {
                            return Err(UpdateSubjectAssociationsError::InvalidGroupListId(
                                *group_list_id,
                            )
                            .into());
                        }
                    }
                }

                // All entries were validated against the pre-state (the frame
                // rule): no repair a cascade can make alters periods, subject
                // exclusions, or group list existence, so every entry stays
                // valid op after op.
                for (&period_id, &group_list_id_opt) in associations {
                    let result = session
                        .apply(collomatique_state_colloscopes::Op::GroupList(
                            collomatique_state_colloscopes::GroupListOp::AssignToSubject(
                                period_id,
                                *subject_id,
                                group_list_id_opt,
                            ),
                        ))
                        .expect(
                            "the cascade trims whatever colles the new bound leaves out of range",
                        );
                    assert!(result.is_none());
                }

                Ok(None)
            }
            Self::DuplicatePeriodAssociations(source_period_id, target_period_ids) => {
                {
                    let params = &session.get_data().get_inner_data().params;
                    if params
                        .periods
                        .find_period_position(*source_period_id)
                        .is_none()
                    {
                        return Err(DuplicatePeriodAssociationsError::InvalidPeriodId(
                            *source_period_id,
                        )
                        .into());
                    }

                    for target_id in target_period_ids {
                        if params.periods.find_period_position(*target_id).is_none() {
                            return Err(DuplicatePeriodAssociationsError::InvalidPeriodId(
                                *target_id,
                            )
                            .into());
                        }
                    }

                    if target_period_ids.contains(source_period_id) {
                        return Err(DuplicatePeriodAssociationsError::SourceInTargets(
                            *source_period_id,
                        )
                        .into());
                    }
                }

                if target_period_ids.is_empty() {
                    return Ok(None);
                }

                // Read once, before the loop: nothing a cascade can answer
                // touches the subject list or the source period's associations
                // — no fix creates a subject, excludes one from a period or
                // removes a group list — so what the loop plans against the
                // pre-state stays true op after op (the frame rule).
                let source_period_associations: BTreeMap<_, _> = session
                    .get_data()
                    .get_inner_data()
                    .params
                    .group_lists
                    .subjects_associations
                    .iter()
                    .filter_map(|((period, subject), group_list)| {
                        (period == *source_period_id).then_some((subject, *group_list))
                    })
                    .collect();

                let subjects = session
                    .get_data()
                    .get_inner_data()
                    .params
                    .subjects
                    .ordered_subject_list
                    .clone();

                for &target_period_id in target_period_ids {
                    for (subject_id, subject) in subjects.iter() {
                        if subject.excluded_periods.contains(&target_period_id) {
                            continue;
                        }
                        if subject.excluded_periods.contains(source_period_id) {
                            continue;
                        }
                        if subject.parameters.interrogation_parameters.is_none() {
                            continue;
                        }

                        let source_group_list_id =
                            source_period_associations.get(&subject_id).copied();

                        let result = session
                            .apply(collomatique_state_colloscopes::Op::GroupList(
                                collomatique_state_colloscopes::GroupListOp::AssignToSubject(
                                    target_period_id,
                                    subject_id,
                                    source_group_list_id,
                                ),
                            ))
                            // The same reasoning as the single assignment above,
                            // with the three prechecks replaced by the loop's own
                            // filters: the subject runs on both periods and holds
                            // interrogations, and the group list comes out of a live
                            // association. Only the colles of the target period can
                            // be left out of range, and those the cascade trims.
                            .expect(
                                "the cascade trims whatever colles the new bound leaves out of range",
                            );
                        assert!(result.is_none());
                    }
                }

                Ok(None)
            }
            Self::DeleteAllGroupLists => {
                // Only the lists that are there need removing, and the map
                // yields exactly those, so nothing here can fail. The ids are
                // collected up front so the mutable `session.apply` loop does
                // not overlap the shared read borrow.
                let group_list_ids: Vec<_> = session
                    .get_data()
                    .get_inner_data()
                    .params
                    .group_lists
                    .group_list_map
                    .keys()
                    .collect();

                for group_list_id in group_list_ids {
                    let result = session
                        .apply(collomatique_state_colloscopes::Op::GroupList(
                            collomatique_state_colloscopes::GroupListOp::Remove(group_list_id),
                        ))
                        // The same reasoning as the single removal above: both
                        // sites a removal leaves dangling are the cascade's.
                        .expect("the cascade repairs everything a removed list leaves behind");
                    assert!(result.is_none());
                }

                Ok(None)
            }
            Self::ClearPeriodAssociations(period_id) => {
                if session
                    .get_data()
                    .get_inner_data()
                    .params
                    .periods
                    .find_period_position(*period_id)
                    .is_none()
                {
                    return Err(ClearPeriodAssociationsError::InvalidPeriodId(*period_id).into());
                }

                // Read once, before the loop (the frame rule): no repair a
                // cascade can make creates or removes an association, so the
                // coordinates planned against the pre-state stay true op after
                // op.
                let subject_ids: Vec<_> = session
                    .get_data()
                    .get_inner_data()
                    .params
                    .group_lists
                    .subjects_associations
                    .iter()
                    .filter_map(|((period, subject), _group_list)| {
                        (period == *period_id).then_some(subject)
                    })
                    .collect();

                for subject_id in subject_ids {
                    let result = session
                        .apply(collomatique_state_colloscopes::Op::GroupList(
                            collomatique_state_colloscopes::GroupListOp::AssignToSubject(
                                *period_id, subject_id, None,
                            ),
                        ))
                        // The two predicates watching an association — a
                        // subject with no interrogations, a subject that does
                        // not run on the period — are implied by there being an
                        // association to clear. What is left is the colles
                        // written at the coordinate: taking the list away puts
                        // their bound at zero, and the cascade empties them.
                        .expect(
                            "the cascade trims whatever colles the new bound leaves out of range",
                        );
                    assert!(result.is_none());
                }

                Ok(None)
            }
            Self::AddGeneratedGroupLists(entries) => {
                // The whole payload is prechecked before anything lands, and
                // the answers survive the loop below (the frame rule): adding a
                // list and overwriting an association never touch students,
                // subjects or periods, and the only cascade an association can
                // trigger trims colles at its own coordinate.
                for (group_list, placements, coverage) in entries {
                    let group_count = group_list.params().group_names.len();
                    for (&student_id, &group_num) in placements {
                        if !session
                            .get_data()
                            .get_inner_data()
                            .params
                            .students
                            .student_map
                            .contains(&student_id)
                        {
                            return Err(
                                AddGeneratedGroupListsError::InvalidStudentId(student_id).into()
                            );
                        }
                        if (group_num as usize) >= group_count {
                            return Err(AddGeneratedGroupListsError::GroupNumOutOfBounds(
                                student_id, group_num,
                            )
                            .into());
                        }
                    }

                    for (period_id, subject_id) in coverage {
                        let Some(subject) = session
                            .get_data()
                            .get_inner_data()
                            .params
                            .subjects
                            .find_subject(*subject_id)
                        else {
                            return Err(
                                AddGeneratedGroupListsError::InvalidSubjectId(*subject_id).into()
                            );
                        };

                        if subject.parameters.interrogation_parameters.is_none() {
                            return Err(AddGeneratedGroupListsError::SubjectHasNoInterrogation(
                                *subject_id,
                            )
                            .into());
                        }

                        if subject.excluded_periods.contains(period_id) {
                            return Err(AddGeneratedGroupListsError::SubjectDoesNotRunOnPeriod(
                                *subject_id,
                                *period_id,
                            )
                            .into());
                        }

                        if session
                            .get_data()
                            .get_inner_data()
                            .params
                            .periods
                            .find_period_position(*period_id)
                            .is_none()
                        {
                            return Err(
                                AddGeneratedGroupListsError::InvalidPeriodId(*period_id).into()
                            );
                        }
                    }
                }

                for (group_list, placements, coverage) in entries {
                    let result = session
                        .apply(collomatique_state_colloscopes::Op::GroupList(
                            collomatique_state_colloscopes::GroupListOp::Add(group_list.clone()),
                        ))
                        .expect("a list nothing names yet contradicts nothing");
                    let Some(collomatique_state_colloscopes::NewId::GroupListId(new_id)) = result
                    else {
                        panic!("Unexpected result from GroupListOp::Add");
                    };

                    if !placements.is_empty() {
                        let result = session
                            .apply(collomatique_state_colloscopes::Op::Colloscope(
                                collomatique_state_colloscopes::ColloscopeOp::SetGroupList(
                                    new_id,
                                    placements.clone(),
                                ),
                            ))
                            .expect("generated placements should be valid");
                        assert!(result.is_none());
                    }

                    for (period_id, subject_id) in coverage {
                        let result = session
                            .apply(collomatique_state_colloscopes::Op::GroupList(
                                collomatique_state_colloscopes::GroupListOp::AssignToSubject(
                                    *period_id,
                                    *subject_id,
                                    Some(new_id),
                                ),
                            ))
                            .expect(
                                "the cascade trims whatever colles the new bound leaves out of range",
                            );
                        assert!(result.is_none());
                    }
                }

                Ok(None)
            }
        }
    }

    pub fn get_desc(&self) -> String {
        match self {
            GroupListsUpdateOp::AddNewGroupList(_group_list) => {
                "Ajouter une liste de groupes".into()
            }
            GroupListsUpdateOp::UpdateGroupList(_id, _group_list) => {
                "Modifier une liste de groupes".into()
            }
            GroupListsUpdateOp::DuplicateGroupList(_, _) => "Dupliquer une liste de groupes".into(),
            GroupListsUpdateOp::DeleteGroupList(_id) => "Supprimer une liste de groupes".into(),
            GroupListsUpdateOp::AssignGroupListToSubject(
                _period_id,
                _subject_id,
                group_list_id,
            ) => {
                if group_list_id.is_some() {
                    "Affecter une liste de groupes à une matière".into()
                } else {
                    "Supprimer l'affectation d'une liste de groupes à une matière".into()
                }
            }
            GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(_subject_id, group_list_id) => {
                if group_list_id.is_some() {
                    "Affecter une liste de groupes à une matière (toutes périodes)".into()
                } else {
                    "Supprimer l'affectation d'une liste de groupes à une matière (toutes périodes)"
                        .into()
                }
            }
            GroupListsUpdateOp::UpdateSubjectAssociations(_subject_id, _associations) => {
                "Modifier les affectations de listes de groupes d'une matière".into()
            }
            GroupListsUpdateOp::DuplicatePeriodAssociations(
                _source_period_id,
                _target_period_ids,
            ) => "Dupliquer les associations d'une période".into(),
            GroupListsUpdateOp::DeleteAllGroupLists => {
                "Supprimer toutes les listes de groupes".into()
            }
            GroupListsUpdateOp::ClearPeriodAssociations(_period_id) => {
                "Effacer les listes de groupes d'une période".into()
            }
            GroupListsUpdateOp::AddGeneratedGroupLists(_entries) => {
                "Ajouter des listes de groupes générées automatiquement".into()
            }
        }
    }
}

/// Computes a disambiguated name for a duplicated group list.
///
/// Strips a trailing `" (<N>)"` suffix from `source_name` only when `<N>` is
/// non-empty ASCII digits parsing as a positive `u32` (`>= 1`) and the prefix
/// before `" ("` is non-empty. Then finds the smallest `n >= 2` whose candidate
/// (`format!("{base} ({n})")`, or `format!("({n})")` when `base` is empty) is
/// not present in `existing_names`.
pub fn disambiguate_group_list_name<'a>(
    source_name: &str,
    existing_names: impl IntoIterator<Item = &'a str>,
) -> String {
    let base = strip_numeric_duplicate_suffix(source_name);
    let existing: std::collections::BTreeSet<&str> = existing_names.into_iter().collect();

    for n in 2u32.. {
        let candidate = if base.is_empty() {
            format!("({n})")
        } else {
            format!("{base} ({n})")
        };
        if !existing.contains(candidate.as_str()) {
            return candidate;
        }
    }

    unreachable!("existing_names cannot contain every u32 suffix")
}

fn strip_numeric_duplicate_suffix(name: &str) -> &str {
    if let Some(without_paren) = name.strip_suffix(')')
        && let Some((prefix, digits)) = without_paren.rsplit_once(" (")
        && !prefix.is_empty()
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && matches!(digits.parse::<u32>(), Ok(n) if n >= 1)
    {
        prefix
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    //! A group list is the one entity of the document that sits between two
    //! worlds. Above it, the *parameters*: how many groups there are and who is
    //! in them, which the caller describes whole. Below it, everything the
    //! colloscope wrote against those groups: the students placed in them and
    //! the group numbers the colles name. The two are what every fixture below
    //! separates.
    //!
    //! The caller's half is silent. Since the merge of July 31 2026 the payload
    //! is one sealed [`GroupList`] carrying parameters *and* filling, so a group
    //! they deleted and a student they took out of a group are their own edits:
    //! the op lands them verbatim and says nothing. The old split ops had to
    //! guess, and warned.
    //!
    //! The colloscope's half is the cascade's, and it is where the eleven
    //! cleaning scans of the old module went. Four of them are one convergence
    //! each — a placement out of the new count's range, a colle group out of
    //! range, a placement of a newly-excluded student, a placement row on a list
    //! that just became prefilled — and the remaining two dangle arms answer the
    //! removal. The panic the old removal kept for an association it had failed
    //! to clean (« Associated subjects should be properly cleaned ») has no
    //! reachable input left: the associations are dropped by the cascade now.
    //!
    //! Two shapes of the base document shape the fixtures. Its two group lists
    //! are **prefilled**, and a prefilled list may hold no colloscope placement
    //! row at all, so every fixture that needs a placement builds an automatic
    //! list of its own on top, in plain sight at its head. And it carries no
    //! colloscope, so the colles a fixture is about are written there too.
    //!
    //! One order is worth reading twice, in
    //! [deleting_a_list_takes_the_colles_its_associations_bounded_with_it]: the
    //! colles of a coordinate die *before* the association that bounded them,
    //! because dropping the association is what makes them out of range and the
    //! engine lands a repair's own repairs first. One group at a time, which is
    //! deliberate — here the user asked for the list to go, so the colles going
    //! with it is no surprise.

    use super::*;
    use crate::test_utils::{fixes, hogwarts};
    use collomatique_state::AppState;
    use collomatique_state::traits::Manager;
    use collomatique_state_colloscopes::{
        AnnotatedOp, AssignmentOp, ColloscopeOp, Fix, GroupListOp, NewId, NonEmptyRangeInclusive,
        Op, SubjectOp,
        group_lists::{GroupList, GroupListParameters},
        ids::{GroupListId, Id, PeriodId, SlotId, StudentId, SubjectId, WeekId},
        ops::{AnnotatedColloscopeOp, AnnotatedGroupListOp},
        subjects::Subject,
    };
    use std::collections::{BTreeMap, BTreeSet};
    use std::num::NonZeroU32;

    fn subject_by_name(data: &Data, name: &str) -> SubjectId {
        data.get_inner_data()
            .params
            .subjects
            .ordered_subject_list
            .iter()
            .find(|(_id, subject)| subject.parameters.name == name)
            .map(|(id, _subject)| id)
            .unwrap_or_else(|| panic!("the fixture should have a subject named {name}"))
    }

    fn student_by_name(data: &Data, surname: &str, firstname: &str) -> StudentId {
        data.get_inner_data()
            .params
            .students
            .student_map
            .iter()
            .find(|(_id, student)| {
                student.desc.surname == surname && student.desc.firstname == firstname
            })
            .map(|(id, _student)| id)
            .unwrap_or_else(|| {
                panic!("the fixture should have a student named {firstname} {surname}")
            })
    }

    fn group_list_by_name(data: &Data, name: &str) -> GroupListId {
        data.get_inner_data()
            .params
            .group_lists
            .group_list_map
            .iter()
            .find(|(_id, group_list)| group_list.params().name == name)
            .map(|(id, _group_list)| id)
            .unwrap_or_else(|| panic!("the fixture should have a group list named {name}"))
    }

    fn list_of(data: &Data, group_list: GroupListId) -> GroupList {
        data.get_inner_data()
            .params
            .group_lists
            .group_list_map
            .get(&group_list)
            .expect("the fixture's group list should be live")
            .clone()
    }

    /// The `(period, subject)` coordinates `group_list` is used at, in key
    /// order — the order the reference site carries.
    fn associations_of(data: &Data, group_list: GroupListId) -> Vec<(PeriodId, SubjectId)> {
        data.get_inner_data()
            .params
            .group_lists
            .subjects_associations
            .iter()
            .filter(|(_coordinate, assigned)| **assigned == group_list)
            .map(|(coordinate, _assigned)| coordinate)
            .collect()
    }

    /// The `n`-th period in display order.
    fn period_at(data: &Data, index: usize) -> PeriodId {
        data.get_inner_data()
            .params
            .periods
            .period_ids()
            .nth(index)
            .unwrap_or_else(|| panic!("the fixture should have at least {} periods", index + 1))
    }

    /// The subject's slots, in display order.
    fn slots_of_subject(data: &Data, subject: SubjectId) -> Vec<SlotId> {
        data.get_inner_data()
            .params
            .slots
            .slots_for_subject(subject)
            .into_iter()
            .flatten()
            .map(|(id, _slot)| *id)
            .collect()
    }

    /// The weeks of `period` a colle may be written on for `slot`, in id order.
    fn writable_weeks(data: &Data, slot: SlotId, period: PeriodId) -> Vec<WeekId> {
        let params = &data.get_inner_data().params;
        let mut weeks: Vec<_> = params
            .week_ids()
            .filter(|week| {
                params.weeks.week_position(*week).map(|(p, _pos)| p) == Some(period)
                    && params.is_interrogation_possible(slot, *week)
            })
            .collect();
        weeks.sort();

        weeks
    }

    /// Group-list parameters with `count` unnamed groups.
    fn list_params(name: &str, count: usize) -> GroupListParameters {
        GroupListParameters {
            name: name.into(),
            students_per_group: NonEmptyRangeInclusive::new(
                NonZeroU32::new(2).unwrap()..=NonZeroU32::new(3).unwrap(),
            )
            .expect("statically non-empty"),
            group_names: vec![None; count],
        }
    }

    fn make_group_list(name: &str, count: usize) -> GroupList {
        GroupList::from_params(list_params(name, count))
    }

    fn group_list_with_placements(
        name: &str,
        groups: Vec<BTreeSet<StudentId>>,
    ) -> (GroupList, BTreeMap<StudentId, u32>) {
        let mut placements = BTreeMap::new();
        for (group_idx, students) in groups.iter().enumerate() {
            for &student_id in students {
                placements.insert(student_id, group_idx as u32);
            }
        }
        let gl = GroupList::from_params(list_params(name, groups.len()));
        (gl, placements)
    }

    /// Ids no document ever issued.
    fn dangling_group_list() -> GroupListId {
        unsafe { GroupListId::new(1u64 << 40) }
    }

    fn dangling_student() -> StudentId {
        unsafe { StudentId::new(1u64 << 40) }
    }

    fn dangling_subject() -> SubjectId {
        unsafe { SubjectId::new(1u64 << 40) }
    }

    fn dangling_period() -> PeriodId {
        unsafe { PeriodId::new(1u64 << 40) }
    }

    /// Replays `ops` on a clone of `base`: the document a fixture expects,
    /// written as the elementary ops it expects the composite to have landed —
    /// each of them valid in that order, exactly as the cascade lands them.
    fn expected_document(base: &AppState<Data, String>, ops: Vec<Op>) -> AppState<Data, String> {
        let mut expected = base.clone();
        for op in ops {
            expected
                .apply(op, "Expected".into())
                .expect("each expected op lands in the order the cascade landed it");
        }

        expected
    }

    /// Applies one preparation op to the base a fixture builds on.
    fn prepare(base: &mut AppState<Data, String>, op: Op) {
        base.apply(op.clone(), "Préparation".into())
            .unwrap_or_else(|e| panic!("the preparation op {op:?} should land, got {e:?}"));
    }

    /// Runs one op alone on `base` and hands back what the document became and
    /// what the cascade had to repair on the way.
    fn apply_alone(
        base: &AppState<Data, String>,
        op: &GroupListsUpdateOp,
    ) -> (AppState<Data, String>, Vec<CascadeWarning>) {
        let mut session = CascadeSession::new(base.clone());
        op.apply_to_session(&mut session)
            .unwrap_or_else(|e| panic!("{op:?} should land, got {e:?}"));

        session.commit(op.get_desc())
    }

    /// The number of groups the automatic list of [placed_list] offers.
    const AUTOMATIC_GROUPS: usize = 3;

    /// The corner the base document does not carry, since both of its lists are
    /// prefilled: an **automatic** list — the only shape that may hold a
    /// colloscope placement row — used by Divination on the first period in
    /// place of the base's own list, with two students placed in it and one
    /// colle written on two of its groups.
    struct PlacedList {
        base: AppState<Data, String>,
        list: GroupListId,
        subject: SubjectId,
        period: PeriodId,
        slot: SlotId,
        week: WeekId,
        harry: StudentId,
        ron: StudentId,
    }

    fn placed_list() -> PlacedList {
        let mut base = hogwarts();
        let subject = subject_by_name(base.get_data(), "Divination");
        let period = period_at(base.get_data(), 0);
        let harry = student_by_name(base.get_data(), "Potter", "Harry");
        let ron = student_by_name(base.get_data(), "Weasley", "Ron");

        let list = match base.apply(
            Op::GroupList(GroupListOp::Add(make_group_list(
                "Liste automatique",
                AUTOMATIC_GROUPS,
            ))),
            "Préparation".into(),
        ) {
            Ok(Some(NewId::GroupListId(id))) => id,
            other => panic!("adding a group list should hand back its id, got {other:?}"),
        };
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(period, subject, Some(list))),
        );

        let slot = slots_of_subject(base.get_data(), subject)[0];
        let week = writable_weeks(base.get_data(), slot, period)[0];
        prepare(
            &mut base,
            Op::Colloscope(ColloscopeOp::SetGroupList(
                list,
                BTreeMap::from([(harry, 0), (ron, 1)]),
            )),
        );
        prepare(
            &mut base,
            Op::Colloscope(ColloscopeOp::SetInterrogation(
                slot,
                week,
                BTreeSet::from([0, 2]),
            )),
        );

        PlacedList {
            base,
            list,
            subject,
            period,
            slot,
            week,
            harry,
            ron,
        }
    }

    #[test]
    fn adding_a_list_lands_verbatim_and_warns_about_nothing() {
        let base = hogwarts();
        let payload = make_group_list("Liste de rattrapage", 2);

        let mut session = CascadeSession::new(base.clone());
        let op = GroupListsUpdateOp::AddNewGroupList(payload.clone());
        let new_id = op
            .apply_to_session(&mut session)
            .expect("adding a fresh list is infallible");
        let (state, warnings) = session.commit(op.get_desc());

        let new_id = new_id.expect("adding a group list returns the id it issued");
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(list_of(state.get_data(), new_id), payload);
        assert_eq!(
            state
                .get_data()
                .get_inner_data()
                .colloscope
                .group_list(new_id),
            None,
        );
    }

    #[test]
    fn updating_or_deleting_a_dead_list_reports_its_id() {
        let base = hogwarts();
        let live = group_list_by_name(base.get_data(), "Divination");
        let mut session = CascadeSession::new(base.clone());

        assert_eq!(
            GroupListsUpdateOp::UpdateGroupList(
                dangling_group_list(),
                make_group_list("Liste", 2),
            )
            .apply_to_session(&mut session)
            .unwrap_err(),
            GroupListsUpdateError::UpdateGroupList(UpdateGroupListError::InvalidGroupListId(
                dangling_group_list()
            )),
        );
        assert_eq!(
            GroupListsUpdateOp::DeleteGroupList(dangling_group_list())
                .apply_to_session(&mut session)
                .unwrap_err(),
            GroupListsUpdateError::DeleteGroupList(DeleteGroupListError::InvalidGroupListId(
                dangling_group_list()
            )),
        );
        GroupListsUpdateOp::UpdateGroupList(live, make_group_list("Liste", 2))
            .apply_to_session(&mut session)
            .expect("updating a live list succeeds");
    }

    #[test]
    fn shrinking_a_list_trims_the_colles_and_the_placements_the_dropped_groups_held() {
        let placed = placed_list();
        let payload = make_group_list("Liste automatique", 1);

        let op = GroupListsUpdateOp::UpdateGroupList(placed.list, payload.clone());
        let (state, warnings) = apply_alone(&placed.base, &op);

        assert_eq!(
            fixes(&warnings),
            vec![
                Fix::RemoveGroupsFromInterrogationCell {
                    slot: placed.slot,
                    week: placed.week,
                    groups: BTreeSet::from([2]),
                    rebuilt: BTreeSet::from([0]),
                },
                Fix::RemoveStudentColloscopePlacement {
                    group_list: placed.list,
                    student: placed.ron,
                    rebuilt: BTreeMap::from([(placed.harry, 0)]),
                },
            ],
        );
        assert_eq!(
            state.get_data(),
            expected_document(
                &placed.base,
                vec![
                    Op::Colloscope(ColloscopeOp::SetInterrogation(
                        placed.slot,
                        placed.week,
                        BTreeSet::from([0]),
                    )),
                    Op::Colloscope(ColloscopeOp::SetGroupList(
                        placed.list,
                        BTreeMap::from([(placed.harry, 0)]),
                    )),
                    Op::GroupList(GroupListOp::Update(placed.list, payload)),
                ],
            )
            .get_data(),
        );
    }

    #[test]
    fn deleting_a_list_unassigns_every_subject_that_used_it() {
        let base = hogwarts();
        let list = group_list_by_name(base.get_data(), "Divination");
        let divination = subject_by_name(base.get_data(), "Divination");
        let coordinates = associations_of(base.get_data(), list);
        assert_eq!(
            coordinates,
            (0..3)
                .map(|index| (period_at(base.get_data(), index), divination))
                .collect::<Vec<_>>(),
            "the fixture's Divination list should serve its subject on all three periods",
        );

        let op = GroupListsUpdateOp::DeleteGroupList(list);
        let (state, warnings) = apply_alone(&base, &op);

        let mut expected_fixes: Vec<_> = coordinates
            .iter()
            .map(|(period, subject)| Fix::UnassignGroupList {
                period: *period,
                subject: *subject,
            })
            .collect();
        expected_fixes.push(Fix::ClearColloscopeGroupListRow { group_list: list });
        assert_eq!(fixes(&warnings), expected_fixes);

        let mut expected_ops: Vec<_> = coordinates
            .iter()
            .map(|(period, subject)| {
                Op::GroupList(GroupListOp::AssignToSubject(*period, *subject, None))
            })
            .collect();
        expected_ops.push(Op::Colloscope(ColloscopeOp::SetGroupList(
            list,
            BTreeMap::new(),
        )));
        expected_ops.push(Op::GroupList(GroupListOp::Remove(list)));
        assert_eq!(
            state.get_data(),
            expected_document(&base, expected_ops).get_data(),
        );
    }

    /// The removal's second dangle site, and the order that is worth reading
    /// twice. Dropping the association is what takes the group bound of that
    /// coordinate to zero, so the colles written there become out of range —
    /// and the engine lands a repair's own repairs before the repair itself.
    /// The colles therefore die *first*, each cell emptied of all its groups in
    /// one go, then the association, then the placement row, and only then the
    /// list.
    #[test]
    fn deleting_a_list_takes_the_colles_its_associations_bounded_with_it() {
        let placed = placed_list();

        let op = GroupListsUpdateOp::DeleteGroupList(placed.list);
        let (state, warnings) = apply_alone(&placed.base, &op);

        assert_eq!(
            fixes(&warnings),
            vec![
                Fix::RemoveGroupsFromInterrogationCell {
                    slot: placed.slot,
                    week: placed.week,
                    groups: BTreeSet::from([0, 2]),
                    rebuilt: BTreeSet::new(),
                },
                Fix::UnassignGroupList {
                    period: placed.period,
                    subject: placed.subject,
                },
                Fix::ClearColloscopeGroupListRow {
                    group_list: placed.list,
                },
            ],
        );
        assert_eq!(
            state.get_data(),
            expected_document(
                &placed.base,
                vec![
                    Op::Colloscope(ColloscopeOp::SetInterrogation(
                        placed.slot,
                        placed.week,
                        BTreeSet::new(),
                    )),
                    Op::GroupList(GroupListOp::AssignToSubject(
                        placed.period,
                        placed.subject,
                        None,
                    )),
                    Op::Colloscope(ColloscopeOp::SetGroupList(placed.list, BTreeMap::new())),
                    Op::GroupList(GroupListOp::Remove(placed.list)),
                ],
            )
            .get_data(),
        );
    }

    /// Swapping in a shorter list: the colles that named a group the new list
    /// does not have are trimmed, the ones that fit are left alone.
    #[test]
    fn assigning_a_shorter_list_trims_the_colles_that_overflow_it() {
        let placed = placed_list();
        let mut base = placed.base;
        let short = match base.apply(
            Op::GroupList(GroupListOp::Add(make_group_list("Petite liste", 2))),
            "Préparation".into(),
        ) {
            Ok(Some(NewId::GroupListId(id))) => id,
            other => panic!("adding a group list should hand back its id, got {other:?}"),
        };

        let op = GroupListsUpdateOp::AssignGroupListToSubject(
            placed.period,
            placed.subject,
            Some(short),
        );
        let (state, warnings) = apply_alone(&base, &op);

        assert_eq!(
            fixes(&warnings),
            vec![Fix::RemoveGroupsFromInterrogationCell {
                slot: placed.slot,
                week: placed.week,
                groups: BTreeSet::from([2]),
                rebuilt: BTreeSet::from([0]),
            }],
        );
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![
                    Op::Colloscope(ColloscopeOp::SetInterrogation(
                        placed.slot,
                        placed.week,
                        BTreeSet::from([0]),
                    )),
                    Op::GroupList(GroupListOp::AssignToSubject(
                        placed.period,
                        placed.subject,
                        Some(short),
                    )),
                ],
            )
            .get_data(),
        );
    }

    /// Taking the list away outright takes the bound to zero, so every group of
    /// every colle at that coordinate is out of range and the cell empties in a
    /// single fix naming all of them: here it reads the user's own edit back to
    /// them.
    #[test]
    fn unassigning_a_list_empties_the_colles_it_bounded_in_one_go() {
        let placed = placed_list();

        let op = GroupListsUpdateOp::AssignGroupListToSubject(placed.period, placed.subject, None);
        let (state, warnings) = apply_alone(&placed.base, &op);

        assert_eq!(
            fixes(&warnings),
            vec![Fix::RemoveGroupsFromInterrogationCell {
                slot: placed.slot,
                week: placed.week,
                groups: BTreeSet::from([0, 2]),
                rebuilt: BTreeSet::new(),
            }],
        );
        assert_eq!(
            state.get_data(),
            expected_document(
                &placed.base,
                vec![
                    Op::Colloscope(ColloscopeOp::SetInterrogation(
                        placed.slot,
                        placed.week,
                        BTreeSet::new(),
                    )),
                    Op::GroupList(GroupListOp::AssignToSubject(
                        placed.period,
                        placed.subject,
                        None,
                    )),
                ],
            )
            .get_data(),
        );
    }

    /// The assignment's five ops-level prechecks, in the order they run — which
    /// is the surface: a call wrong in two ways at once gets the first answer.
    /// The subject comes before the period, and the two predicates the state
    /// layer would break on (a subject with no interrogations, a subject that
    /// does not run on the period) are pre-empted here rather than translated,
    /// because the cascade's answer to either would be to undo the caller's own
    /// association.
    #[test]
    fn the_assignment_op_reports_every_way_its_coordinates_can_be_wrong() {
        let mut base = hogwarts();
        let divination = subject_by_name(base.get_data(), "Divination");
        let quidditch = subject_by_name(base.get_data(), "Entrainement de Quidditch");
        let list = group_list_by_name(base.get_data(), "Liste principale");
        let first = period_at(base.get_data(), 0);
        let last = period_at(base.get_data(), 2);

        // A subject that skips a period: the enrolments and the association it
        // holds there have to go before the exclusion is legal.
        prepare(
            &mut base,
            Op::Assignment(AssignmentOp::SetRow(last, divination, BTreeSet::new())),
        );
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(last, divination, None)),
        );
        let excluding = Subject {
            excluded_periods: BTreeSet::from([last]),
            ..base
                .get_data()
                .get_inner_data()
                .params
                .subjects
                .find_subject(divination)
                .expect("the fixture's Divination subject should be live")
                .clone()
        };
        prepare(
            &mut base,
            Op::Subject(SubjectOp::Update(divination, excluding)),
        );

        let mut session = CascadeSession::new(base.clone());
        for (op, expected) in [
            (
                GroupListsUpdateOp::AssignGroupListToSubject(first, dangling_subject(), Some(list)),
                AssignGroupListToSubjectError::InvalidSubjectId(dangling_subject()),
            ),
            // Wrong in two ways: the subject is checked first, so it answers.
            (
                GroupListsUpdateOp::AssignGroupListToSubject(
                    dangling_period(),
                    dangling_subject(),
                    Some(list),
                ),
                AssignGroupListToSubjectError::InvalidSubjectId(dangling_subject()),
            ),
            (
                GroupListsUpdateOp::AssignGroupListToSubject(first, quidditch, Some(list)),
                AssignGroupListToSubjectError::SubjectHasNoInterrogation(quidditch),
            ),
            // Likewise between the interrogation check and the period one.
            (
                GroupListsUpdateOp::AssignGroupListToSubject(
                    dangling_period(),
                    quidditch,
                    Some(list),
                ),
                AssignGroupListToSubjectError::SubjectHasNoInterrogation(quidditch),
            ),
            (
                GroupListsUpdateOp::AssignGroupListToSubject(last, divination, Some(list)),
                AssignGroupListToSubjectError::SubjectDoesNotRunOnPeriod(divination, last),
            ),
            (
                GroupListsUpdateOp::AssignGroupListToSubject(
                    dangling_period(),
                    divination,
                    Some(list),
                ),
                AssignGroupListToSubjectError::InvalidPeriodId(dangling_period()),
            ),
            (
                GroupListsUpdateOp::AssignGroupListToSubject(
                    first,
                    divination,
                    Some(dangling_group_list()),
                ),
                AssignGroupListToSubjectError::InvalidGroupListId(dangling_group_list()),
            ),
        ] {
            assert_eq!(
                op.apply_to_session(&mut session).unwrap_err(),
                GroupListsUpdateError::AssignGroupListToSubject(expected),
                "{op:?}",
            );
        }
    }

    /// The composite: one assignment per (target period, subject) that runs on
    /// both source and target periods and holds interrogations, copying what
    /// the source period says — including when what it says is « no list at all ».
    ///
    /// One of the loop's three filters is structurally shadowed, and no fixture
    /// can catch it: dropping the `interrogation_parameters.is_none()` skip
    /// changes nothing. A subject without interrogations may hold no
    /// association on *any* period — that is
    /// `Conv:AssociationForSubjectWithoutInterrogations` — so the source period
    /// has nothing to copy for it and the assignment it would then write is
    /// `None` onto a coordinate that is already empty: a perfect no-op.
    #[test]
    fn duplicating_copies_source_period_associations_to_multiple_targets_including_absent_ones() {
        let mut base = hogwarts();
        let first = period_at(base.get_data(), 0);
        let second = period_at(base.get_data(), 1);
        let third = period_at(base.get_data(), 2);
        let potions = subject_by_name(base.get_data(), "Potions");
        let defense = subject_by_name(base.get_data(), "Défense contre les forces du Mal");
        let metamorphose = subject_by_name(base.get_data(), "Métamorphose");
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let divination = subject_by_name(base.get_data(), "Divination");
        let potions_tp = subject_by_name(base.get_data(), "Potions - TP");
        let main = group_list_by_name(base.get_data(), "Liste principale");
        let divination_list = group_list_by_name(base.get_data(), "Divination");

        // Arithmancie uses no list on `first`, so duplicating `first` -> `{second, third}`
        // removes Arithmancie's associations on both targets, while restoring modified
        // associations on `second` and `third`.
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(first, arithmancie, None)),
        );
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(second, potions, None)),
        );
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(second, divination, Some(main))),
        );
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(third, potions, None)),
        );
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(third, divination, Some(main))),
        );

        let op =
            GroupListsUpdateOp::DuplicatePeriodAssociations(first, BTreeSet::from([second, third]));
        let (mut state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            state.get_undo_name().map(String::as_str),
            Some("Dupliquer les associations d'une période"),
        );

        let mut expected_ops = Vec::new();
        for target in [second, third] {
            expected_ops.extend([
                Op::GroupList(GroupListOp::AssignToSubject(target, potions, Some(main))),
                Op::GroupList(GroupListOp::AssignToSubject(target, defense, Some(main))),
                Op::GroupList(GroupListOp::AssignToSubject(
                    target,
                    metamorphose,
                    Some(main),
                )),
                Op::GroupList(GroupListOp::AssignToSubject(target, arithmancie, None)),
                Op::GroupList(GroupListOp::AssignToSubject(
                    target,
                    divination,
                    Some(divination_list),
                )),
                Op::GroupList(GroupListOp::AssignToSubject(target, potions_tp, Some(main))),
            ]);
        }

        assert_eq!(
            state.get_data(),
            expected_document(&base, expected_ops).get_data(),
        );

        // Single undo restores both target periods at once.
        state
            .undo()
            .expect("duplicating period associations lands as a single undo slot");
        assert_eq!(state.get_data(), base.get_data());
    }

    /// Duplicating works in any direction (backwards e.g. P2 -> P1, or
    /// non-adjacent e.g. P1 -> P3) and skips subjects excluded on either the
    /// source or the target period.
    #[test]
    fn duplicating_works_backwards_and_non_adjacently_and_skips_excluded_subjects() {
        let mut base = hogwarts();
        let first = period_at(base.get_data(), 0);
        let second = period_at(base.get_data(), 1);
        let third = period_at(base.get_data(), 2);
        let potions = subject_by_name(base.get_data(), "Potions");
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let divination = subject_by_name(base.get_data(), "Divination");
        let main = group_list_by_name(base.get_data(), "Liste principale");
        let divination_list = group_list_by_name(base.get_data(), "Divination");

        // Exclude Arithmancie from `second` (source) and Divination from `first` (target).
        for (period, subject) in [(second, arithmancie), (first, divination)] {
            prepare(
                &mut base,
                Op::Assignment(AssignmentOp::SetRow(period, subject, BTreeSet::new())),
            );
            prepare(
                &mut base,
                Op::GroupList(GroupListOp::AssignToSubject(period, subject, None)),
            );
            let excluding = Subject {
                excluded_periods: BTreeSet::from([period]),
                ..base
                    .get_data()
                    .get_inner_data()
                    .params
                    .subjects
                    .find_subject(subject)
                    .expect("subject should be live")
                    .clone()
            };
            prepare(
                &mut base,
                Op::Subject(SubjectOp::Update(subject, excluding)),
            );
        }

        // Change Potions on `second` to `divination_list`, and clear Potions on `first` and `third`.
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(
                second,
                potions,
                Some(divination_list),
            )),
        );
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(first, potions, None)),
        );
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(third, potions, None)),
        );

        // Copy backwards from `second` -> `first`:
        // - Potions gets `divination_list` on `first`
        // - Arithmancie is excluded on `second`, so its `first` association (`main`) is untouched
        // - Divination is excluded on `first`, so it is skipped (stays `None`)
        let (state_back, warnings) = apply_alone(
            &base,
            &GroupListsUpdateOp::DuplicatePeriodAssociations(second, BTreeSet::from([first])),
        );
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        let assocs = &state_back
            .get_data()
            .get_inner_data()
            .params
            .group_lists
            .subjects_associations;
        assert_eq!(assocs.get(&(first, potions)), Some(&divination_list));
        assert_eq!(assocs.get(&(first, arithmancie)), Some(&main));
        assert_eq!(assocs.get(&(first, divination)), None);

        // Copy non-adjacently from `first` -> `third`:
        // - Potions is `None` on `first`, stays `None` on `third`
        // - Divination is excluded on `first`, so its `third` association (`divination_list`) is untouched
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(third, potions, Some(main))),
        );
        let (state_skip, warnings) = apply_alone(
            &base,
            &GroupListsUpdateOp::DuplicatePeriodAssociations(first, BTreeSet::from([third])),
        );
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        let assocs = &state_skip
            .get_data()
            .get_inner_data()
            .params
            .group_lists
            .subjects_associations;
        assert_eq!(assocs.get(&(third, potions)), None);
        assert_eq!(assocs.get(&(third, divination)), Some(&divination_list));
    }

    /// The composite's assignments cascade like any other: a copied list with
    /// fewer groups than the colles of the target period name trims them.
    #[test]
    fn duplicating_trims_the_colles_the_copied_lists_no_longer_bound() {
        let mut base = hogwarts();
        let first = period_at(base.get_data(), 0);
        let second = period_at(base.get_data(), 1);
        let divination = subject_by_name(base.get_data(), "Divination");
        let main = group_list_by_name(base.get_data(), "Liste principale");
        let divination_list = group_list_by_name(base.get_data(), "Divination");

        // Divination runs on the eight-group list for the second period, and a
        // colle there names its group 6. The first period's five-group list is
        // what the duplication copies back.
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(second, divination, Some(main))),
        );
        let slot = slots_of_subject(base.get_data(), divination)[0];
        let week = writable_weeks(base.get_data(), slot, second)[0];
        prepare(
            &mut base,
            Op::Colloscope(ColloscopeOp::SetInterrogation(
                slot,
                week,
                BTreeSet::from([1, 6]),
            )),
        );

        let op = GroupListsUpdateOp::DuplicatePeriodAssociations(first, BTreeSet::from([second]));
        let (state, warnings) = apply_alone(&base, &op);

        assert_eq!(
            fixes(&warnings),
            vec![Fix::RemoveGroupsFromInterrogationCell {
                slot,
                week,
                groups: BTreeSet::from([6]),
                rebuilt: BTreeSet::from([1]),
            }],
        );
        assert_eq!(
            state
                .get_data()
                .get_inner_data()
                .colloscope
                .interrogation(slot, week),
            Some(&BTreeSet::from([1])),
        );
        assert_eq!(
            state
                .get_data()
                .get_inner_data()
                .params
                .group_lists
                .subjects_associations
                .get(&(second, divination)),
            Some(&divination_list),
        );
    }

    /// Empty targets on a valid source is a clean no-op, while invalid source,
    /// invalid target, and source-in-targets are rejected atomically.
    #[test]
    fn duplicating_period_associations_validates_atomically_and_accepts_empty_targets() {
        let mut base = hogwarts();
        let first = period_at(base.get_data(), 0);
        let second = period_at(base.get_data(), 1);
        let potions = subject_by_name(base.get_data(), "Potions");

        // Make `first` differ from `second` so any partial mutation would be observable.
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(first, potions, None)),
        );

        // Empty targets is a clean no-op.
        let (state, warnings) = apply_alone(
            &base,
            &GroupListsUpdateOp::DuplicatePeriodAssociations(first, BTreeSet::new()),
        );
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(state.get_data(), base.get_data());
        assert!(landed_ops(&state).is_empty());

        let mut session = CascadeSession::new(base.clone());
        for (op, expected) in [
            (
                GroupListsUpdateOp::DuplicatePeriodAssociations(dangling_period(), BTreeSet::new()),
                DuplicatePeriodAssociationsError::InvalidPeriodId(dangling_period()),
            ),
            (
                GroupListsUpdateOp::DuplicatePeriodAssociations(
                    dangling_period(),
                    BTreeSet::from([second]),
                ),
                DuplicatePeriodAssociationsError::InvalidPeriodId(dangling_period()),
            ),
            (
                GroupListsUpdateOp::DuplicatePeriodAssociations(
                    dangling_period(),
                    BTreeSet::from([dangling_period()]),
                ),
                DuplicatePeriodAssociationsError::InvalidPeriodId(dangling_period()),
            ),
            (
                GroupListsUpdateOp::DuplicatePeriodAssociations(
                    first,
                    BTreeSet::from([second, dangling_period()]),
                ),
                DuplicatePeriodAssociationsError::InvalidPeriodId(dangling_period()),
            ),
            (
                GroupListsUpdateOp::DuplicatePeriodAssociations(first, BTreeSet::from([first])),
                DuplicatePeriodAssociationsError::SourceInTargets(first),
            ),
            (
                GroupListsUpdateOp::DuplicatePeriodAssociations(
                    first,
                    BTreeSet::from([second, first]),
                ),
                DuplicatePeriodAssociationsError::SourceInTargets(first),
            ),
            (
                GroupListsUpdateOp::DuplicatePeriodAssociations(
                    first,
                    BTreeSet::from([first, dangling_period()]),
                ),
                DuplicatePeriodAssociationsError::InvalidPeriodId(dangling_period()),
            ),
        ] {
            assert_eq!(
                op.apply_to_session(&mut session).unwrap_err(),
                GroupListsUpdateError::DuplicatePeriodAssociations(expected),
                "{op:?}",
            );
            assert_eq!(
                session.get_data(),
                base.get_data(),
                "failed op must not mutate session: {op:?}",
            );
        }
    }

    /// The wholesale removal, on the fixture that carries every dangle site at
    /// once: three lists, associations on all three periods, a placement row
    /// and colles written against it. What comes out is what the same removals
    /// one at a time come out as, which is the whole claim — and, read on the
    /// document itself, a base with no list, no association and no placement.
    #[test]
    fn deleting_every_list_leaves_no_association_and_no_placement() {
        let placed = placed_list();
        let base = placed.base;
        let list_ids: Vec<_> = base
            .get_data()
            .get_inner_data()
            .params
            .group_lists
            .group_list_map
            .keys()
            .collect();
        assert_eq!(
            list_ids.len(),
            3,
            "the fixture should carry the base's two prefilled lists and its own automatic one",
        );

        let op = GroupListsUpdateOp::DeleteAllGroupLists;
        let (state, warnings) = apply_alone(&base, &op);

        // The reference is the single removal run once per list, in the order
        // the map yields them — not a replay of elementary `Remove` ops, which
        // would leave every association dangling: the cleaning up is the
        // cascade's, and only a session runs it.
        let mut expected = base.clone();
        let mut expected_fixes = Vec::new();
        for group_list_id in &list_ids {
            let (next, step_warnings) = apply_alone(
                &expected,
                &GroupListsUpdateOp::DeleteGroupList(*group_list_id),
            );
            expected = next;
            expected_fixes.extend(fixes(&step_warnings));
        }

        assert_eq!(fixes(&warnings), expected_fixes);
        assert_eq!(state.get_data(), expected.get_data());
        let params = &state.get_data().get_inner_data().params;
        assert!(params.group_lists.group_list_map.is_empty());
        assert!(params.group_lists.subjects_associations.is_empty());
        assert_eq!(
            state
                .get_data()
                .get_inner_data()
                .colloscope
                .group_list(placed.list),
            None,
        );
        assert!(
            expected_fixes.contains(&Fix::ClearColloscopeGroupListRow {
                group_list: placed.list,
            }),
            "the fixture should exercise the placement-row dangle site: {expected_fixes:?}",
        );
    }

    /// Clearing one period: its associations go, the other periods keep theirs,
    /// and every list survives — an orphaned list is legal state, and nothing
    /// here deletes one.
    #[test]
    fn clearing_a_period_leaves_the_other_periods_and_the_lists_alone() {
        let base = hogwarts();
        let first = period_at(base.get_data(), 0);
        let second = period_at(base.get_data(), 1);
        let cleared: Vec<_> = base
            .get_data()
            .get_inner_data()
            .params
            .group_lists
            .subjects_associations
            .iter()
            .filter_map(|((period, subject), _list)| (period == first).then_some(subject))
            .collect();
        assert!(
            !cleared.is_empty(),
            "the fixture's first period should hold associations to clear",
        );
        let lists_before = base
            .get_data()
            .get_inner_data()
            .params
            .group_lists
            .group_list_map
            .clone();

        let op = GroupListsUpdateOp::ClearPeriodAssociations(first);
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                cleared
                    .iter()
                    .map(|subject| Op::GroupList(GroupListOp::AssignToSubject(
                        first, *subject, None
                    )))
                    .collect(),
            )
            .get_data(),
        );
        let group_lists = &state.get_data().get_inner_data().params.group_lists;
        assert!(
            !group_lists
                .subjects_associations
                .keys()
                .any(|(period, _subject)| period == first),
        );
        assert!(
            group_lists
                .subjects_associations
                .keys()
                .any(|(period, _subject)| period == second),
            "the second period should keep its own associations",
        );
        assert_eq!(group_lists.group_list_map, lists_before);
    }

    /// The composite's one ops-level precheck.
    #[test]
    fn clearing_a_dead_period_is_refused() {
        let base = hogwarts();
        let mut session = CascadeSession::new(base);

        assert_eq!(
            GroupListsUpdateOp::ClearPeriodAssociations(dangling_period())
                .apply_to_session(&mut session)
                .unwrap_err(),
            GroupListsUpdateError::ClearPeriodAssociations(
                ClearPeriodAssociationsError::InvalidPeriodId(dangling_period())
            ),
        );
    }

    /// Replays one generated entry on `expected`: the add, whose issued id the
    /// caller cannot know beforehand, then the associations that name it.
    ///
    /// Both sides of a comparison clone the same base, and the id issuer clones
    /// with it, so as long as neither side retries an add the ids agree.
    fn replay_generated_entry(
        expected: &mut AppState<Data, String>,
        group_list: GroupList,
        placements: BTreeMap<StudentId, u32>,
        coverage: &[(PeriodId, SubjectId)],
    ) {
        let new_id = match expected.apply(
            Op::GroupList(GroupListOp::Add(group_list)),
            "Expected".into(),
        ) {
            Ok(Some(NewId::GroupListId(id))) => id,
            other => panic!("adding a group list should hand back its id, got {other:?}"),
        };
        if !placements.is_empty() {
            expected
                .apply(
                    Op::Colloscope(ColloscopeOp::SetGroupList(new_id, placements)),
                    "Expected".into(),
                )
                .expect("generated placements should land");
        }
        for (period, subject) in coverage {
            expected
                .apply(
                    Op::GroupList(GroupListOp::AssignToSubject(
                        *period,
                        *subject,
                        Some(new_id),
                    )),
                    "Expected".into(),
                )
                .expect("the coordinate is live and the list was added a moment ago");
        }
    }

    #[test]
    fn generated_lists_land_with_their_associations_as_one_undo_slot() {
        let base = hogwarts();
        let first = period_at(base.get_data(), 0);
        let second = period_at(base.get_data(), 1);
        let third = period_at(base.get_data(), 2);
        let potions = subject_by_name(base.get_data(), "Potions");
        let divination = subject_by_name(base.get_data(), "Divination");
        let harry = student_by_name(base.get_data(), "Potter", "Harry");
        let ron = student_by_name(base.get_data(), "Weasley", "Ron");
        let displaced = group_list_by_name(base.get_data(), "Divination");
        assert_eq!(
            associations_of(base.get_data(), displaced).len(),
            3,
            "the fixture's Divination list should serve its subject on all three periods",
        );

        let (for_potions, potions_placements) = group_list_with_placements(
            "Potions (générée)",
            vec![BTreeSet::from([harry]), BTreeSet::from([ron])],
        );
        let (for_divination, divination_placements) =
            group_list_with_placements("Divination (générée)", vec![BTreeSet::from([harry, ron])]);
        let potions_coverage = [(first, potions), (second, potions)];
        let divination_coverage = [
            (first, divination),
            (second, divination),
            (third, divination),
        ];

        let op = GroupListsUpdateOp::AddGeneratedGroupLists(vec![
            (
                for_potions.clone(),
                potions_placements.clone(),
                potions_coverage.into(),
            ),
            (
                for_divination.clone(),
                divination_placements.clone(),
                divination_coverage.into(),
            ),
        ]);
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        let mut expected = base.clone();
        replay_generated_entry(
            &mut expected,
            for_potions,
            potions_placements,
            &potions_coverage,
        );
        replay_generated_entry(
            &mut expected,
            for_divination,
            divination_placements,
            &divination_coverage,
        );
        assert_eq!(state.get_data(), expected.get_data());

        // The orphan rule, read off the result rather than through the replay.
        assert!(
            state
                .get_data()
                .get_inner_data()
                .params
                .group_lists
                .group_list_map
                .contains(&displaced),
            "a list this op displaces is kept, not deleted",
        );
        assert_eq!(associations_of(state.get_data(), displaced), vec![]);
    }

    #[test]
    fn generated_lists_trim_the_colles_their_new_bound_leaves_out_of_range() {
        let placed = placed_list();
        let (payload, placements) = group_list_with_placements(
            "Liste générée",
            vec![BTreeSet::from([placed.harry]), BTreeSet::from([placed.ron])],
        );
        let coverage = [(placed.period, placed.subject)];

        let op = GroupListsUpdateOp::AddGeneratedGroupLists(vec![(
            payload.clone(),
            placements.clone(),
            coverage.into(),
        )]);
        let (state, warnings) = apply_alone(&placed.base, &op);

        assert_eq!(
            fixes(&warnings),
            vec![Fix::RemoveGroupsFromInterrogationCell {
                slot: placed.slot,
                week: placed.week,
                groups: BTreeSet::from([2]),
                rebuilt: BTreeSet::from([0]),
            }],
        );

        let mut expected = placed.base.clone();
        let new_id =
            match expected.apply(Op::GroupList(GroupListOp::Add(payload)), "Expected".into()) {
                Ok(Some(NewId::GroupListId(id))) => id,
                other => panic!("adding a group list should hand back its id, got {other:?}"),
            };
        prepare(
            &mut expected,
            Op::Colloscope(ColloscopeOp::SetGroupList(new_id, placements)),
        );
        prepare(
            &mut expected,
            Op::Colloscope(ColloscopeOp::SetInterrogation(
                placed.slot,
                placed.week,
                BTreeSet::from([0]),
            )),
        );
        prepare(
            &mut expected,
            Op::GroupList(GroupListOp::AssignToSubject(
                placed.period,
                placed.subject,
                Some(new_id),
            )),
        );
        assert_eq!(state.get_data(), expected.get_data());
    }

    #[test]
    fn the_generated_lists_op_reports_every_way_its_payload_can_be_wrong() {
        let mut base = hogwarts();
        let divination = subject_by_name(base.get_data(), "Divination");
        let quidditch = subject_by_name(base.get_data(), "Entrainement de Quidditch");
        let first = period_at(base.get_data(), 0);
        let last = period_at(base.get_data(), 2);

        prepare(
            &mut base,
            Op::Assignment(AssignmentOp::SetRow(last, divination, BTreeSet::new())),
        );
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(last, divination, None)),
        );
        let excluding = Subject {
            excluded_periods: BTreeSet::from([last]),
            ..base
                .get_data()
                .get_inner_data()
                .params
                .subjects
                .find_subject(divination)
                .expect("the fixture's Divination subject should be live")
                .clone()
        };
        prepare(
            &mut base,
            Op::Subject(SubjectOp::Update(divination, excluding)),
        );

        let sound = || (make_group_list("Liste générée", 2), BTreeMap::new());
        let with_dead_student = || {
            group_list_with_placements("Liste générée", vec![BTreeSet::from([dangling_student()])])
        };

        let mut session = CascadeSession::new(base.clone());
        for (op, expected) in [
            (
                {
                    let (gl, pl) = with_dead_student();
                    GroupListsUpdateOp::AddGeneratedGroupLists(vec![(gl, pl, BTreeSet::new())])
                },
                AddGeneratedGroupListsError::InvalidStudentId(dangling_student()),
            ),
            (
                {
                    let (gl, pl) = sound();
                    GroupListsUpdateOp::AddGeneratedGroupLists(vec![(
                        gl,
                        pl,
                        BTreeSet::from([(first, dangling_subject())]),
                    )])
                },
                AddGeneratedGroupListsError::InvalidSubjectId(dangling_subject()),
            ),
            (
                {
                    let (gl, pl) = sound();
                    GroupListsUpdateOp::AddGeneratedGroupLists(vec![(
                        gl,
                        pl,
                        BTreeSet::from([(first, quidditch)]),
                    )])
                },
                AddGeneratedGroupListsError::SubjectHasNoInterrogation(quidditch),
            ),
            (
                {
                    let (gl, pl) = sound();
                    GroupListsUpdateOp::AddGeneratedGroupLists(vec![(
                        gl,
                        pl,
                        BTreeSet::from([(last, divination)]),
                    )])
                },
                AddGeneratedGroupListsError::SubjectDoesNotRunOnPeriod(divination, last),
            ),
            (
                {
                    let (gl, pl) = sound();
                    GroupListsUpdateOp::AddGeneratedGroupLists(vec![(
                        gl,
                        pl,
                        BTreeSet::from([(dangling_period(), divination)]),
                    )])
                },
                AddGeneratedGroupListsError::InvalidPeriodId(dangling_period()),
            ),
            // The entries are swept in payload order, so the first entry's
            // dead student answers before the second entry's dead subject.
            (
                {
                    let (gl1, pl1) = with_dead_student();
                    let (gl2, pl2) = sound();
                    GroupListsUpdateOp::AddGeneratedGroupLists(vec![
                        (gl1, pl1, BTreeSet::new()),
                        (gl2, pl2, BTreeSet::from([(first, dangling_subject())])),
                    ])
                },
                AddGeneratedGroupListsError::InvalidStudentId(dangling_student()),
            ),
            // And within one entry, the filling answers before the coverage.
            (
                {
                    let (gl, pl) = with_dead_student();
                    GroupListsUpdateOp::AddGeneratedGroupLists(vec![(
                        gl,
                        pl,
                        BTreeSet::from([(first, dangling_subject())]),
                    )])
                },
                AddGeneratedGroupListsError::InvalidStudentId(dangling_student()),
            ),
            // A pair wrong in two ways: the subject is checked first.
            (
                {
                    let (gl, pl) = sound();
                    GroupListsUpdateOp::AddGeneratedGroupLists(vec![(
                        gl,
                        pl,
                        BTreeSet::from([(dangling_period(), dangling_subject())]),
                    )])
                },
                AddGeneratedGroupListsError::InvalidSubjectId(dangling_subject()),
            ),
        ] {
            assert_eq!(
                op.apply_to_session(&mut session).unwrap_err(),
                GroupListsUpdateError::AddGeneratedGroupLists(expected),
                "{op:?}",
            );
        }
    }

    #[test]
    fn an_empty_payload_is_a_no_op_and_an_uncovered_entry_just_adds_its_list() {
        let base = hogwarts();

        let (state, warnings) =
            apply_alone(&base, &GroupListsUpdateOp::AddGeneratedGroupLists(vec![]));
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(state.get_data(), base.get_data());

        let payload = make_group_list("Liste orpheline", 2);
        let op = GroupListsUpdateOp::AddGeneratedGroupLists(vec![(
            payload.clone(),
            BTreeMap::new(),
            BTreeSet::new(),
        )]);
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        let new_id = group_list_by_name(state.get_data(), "Liste orpheline");
        assert_eq!(list_of(state.get_data(), new_id), payload);
        assert_eq!(associations_of(state.get_data(), new_id), vec![]);
    }

    #[test]
    fn invalid_placements_are_rejected_before_mutating_session() {
        let base = placed_list().base;
        let inner = base.get_data().get_inner_data();
        let student = inner
            .params
            .students
            .student_map
            .keys()
            .next()
            .expect("the example has students");

        let two_groups = GroupList::from_params(GroupListParameters {
            name: "Test".into(),
            group_names: vec![None, None],
            ..Default::default()
        });

        let out_of_bounds = BTreeMap::from([(student, 2)]);

        let mut session = CascadeSession::new(base.clone());

        // AddGeneratedGroupLists
        assert_eq!(
            GroupListsUpdateOp::AddGeneratedGroupLists(vec![(
                two_groups,
                out_of_bounds,
                BTreeSet::new(),
            )])
            .apply_to_session(&mut session)
            .unwrap_err(),
            GroupListsUpdateError::AddGeneratedGroupLists(
                AddGeneratedGroupListsError::GroupNumOutOfBounds(student, 2),
            ),
        );

        assert_eq!(session.get_data(), base.get_data());
    }

    fn landed_ops(state: &AppState<Data, String>) -> Vec<AnnotatedOp> {
        state
            .get_last_op()
            .expect("a committed composite always leaves its history slot")
            .inner()
            .iter()
            .map(|reversible| reversible.inner().clone())
            .collect()
    }

    #[test]
    fn duplicating_a_list_copies_parameters_and_placements_without_associations_in_one_undo_slot() {
        let mut placed = placed_list();
        let custom_params = GroupListParameters {
            name: "Liste automatique".into(),
            students_per_group: NonEmptyRangeInclusive::new(
                NonZeroU32::new(3).unwrap()..=NonZeroU32::new(4).unwrap(),
            )
            .expect("statically non-empty"),
            group_names: vec![
                Some(non_empty_string::NonEmptyString::new("Gryffondor".into()).unwrap()),
                None,
                Some(non_empty_string::NonEmptyString::new("Serdaigle".into()).unwrap()),
            ],
        };
        prepare(
            &mut placed.base,
            Op::GroupList(GroupListOp::Update(
                placed.list,
                GroupList::from_params(custom_params.clone()),
            )),
        );

        let expected_placements = BTreeMap::from([(placed.harry, 0), (placed.ron, 1)]);
        let expected_copied = GroupList::from_params(GroupListParameters {
            name: "Liste automatique (2)".into(),
            ..custom_params
        });
        let source_associations_before = associations_of(placed.base.get_data(), placed.list);
        assert!(
            !source_associations_before.is_empty(),
            "the fixture's source list should have at least one association",
        );

        let op =
            GroupListsUpdateOp::DuplicateGroupList(placed.list, "Liste automatique (2)".into());
        let mut session = CascadeSession::new(placed.base.clone());
        let new_id = op
            .apply_to_session(&mut session)
            .expect("duplicating a live list should succeed");
        let (mut state, warnings) = session.commit(op.get_desc());

        let new_id = new_id.expect("duplicating a group list returns the new id");
        assert_ne!(new_id, placed.list);
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            state.get_undo_name().map(String::as_str),
            Some("Dupliquer une liste de groupes"),
        );
        assert_eq!(
            landed_ops(&state),
            vec![
                AnnotatedOp::GroupList(AnnotatedGroupListOp::Add(new_id, expected_copied.clone())),
                AnnotatedOp::Colloscope(AnnotatedColloscopeOp::SetGroupList(
                    new_id,
                    expected_placements.clone(),
                )),
            ],
        );
        assert_eq!(list_of(state.get_data(), new_id), expected_copied);
        assert_eq!(
            state
                .get_data()
                .get_inner_data()
                .colloscope
                .group_list(new_id),
            Some(&expected_placements),
        );
        assert!(
            associations_of(state.get_data(), new_id).is_empty(),
            "subject associations must not be copied",
        );
        assert_eq!(
            associations_of(state.get_data(), placed.list),
            source_associations_before,
            "source associations must remain untouched",
        );

        // Single undo restores the prior state completely.
        state
            .undo()
            .expect("duplicating a group list lands as a single undo slot");
        assert_eq!(state.get_data(), placed.base.get_data());
    }

    #[test]
    fn duplicating_a_list_with_no_placements_emits_only_add() {
        let mut base = hogwarts();
        let source_params = GroupListParameters {
            name: "Liste vide".into(),
            students_per_group: NonEmptyRangeInclusive::new(
                NonZeroU32::new(2).unwrap()..=NonZeroU32::new(2).unwrap(),
            )
            .expect("statically non-empty"),
            group_names: vec![
                Some(non_empty_string::NonEmptyString::new("Alpha".into()).unwrap()),
                None,
            ],
        };
        let source_id = match base.apply(
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                source_params.clone(),
            ))),
            "Préparation".into(),
        ) {
            Ok(Some(NewId::GroupListId(id))) => id,
            other => panic!("adding a group list should hand back its id, got {other:?}"),
        };
        assert_eq!(
            base.get_data()
                .get_inner_data()
                .colloscope
                .group_list(source_id),
            None,
        );

        let op = GroupListsUpdateOp::DuplicateGroupList(source_id, "Liste vide (2)".into());
        let mut session = CascadeSession::new(base.clone());
        let new_id = op
            .apply_to_session(&mut session)
            .expect("duplicating an empty live list should succeed");
        let (mut state, warnings) = session.commit(op.get_desc());

        let new_id = new_id.expect("duplicating a group list returns the new id");
        assert_ne!(new_id, source_id);
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");

        let expected_copied = GroupList::from_params(GroupListParameters {
            name: "Liste vide (2)".into(),
            ..source_params
        });
        assert_eq!(
            landed_ops(&state),
            vec![AnnotatedOp::GroupList(AnnotatedGroupListOp::Add(
                new_id,
                expected_copied.clone(),
            ))],
        );
        assert_eq!(list_of(state.get_data(), new_id), expected_copied);
        assert_eq!(
            state
                .get_data()
                .get_inner_data()
                .colloscope
                .group_list(new_id),
            None,
        );

        state.undo().expect("single undo should succeed");
        assert_eq!(state.get_data(), base.get_data());
    }

    #[test]
    fn duplicating_a_dangling_list_is_refused() {
        let base = hogwarts();
        let dead = dangling_group_list();
        let mut session = CascadeSession::new(base.clone());

        assert_eq!(
            GroupListsUpdateOp::DuplicateGroupList(dead, "Copie".into())
                .apply_to_session(&mut session)
                .unwrap_err(),
            GroupListsUpdateError::DuplicateGroupList(DuplicateGroupListError::InvalidGroupListId(
                dead
            ),),
        );
        assert_eq!(session.get_data(), base.get_data());
    }

    #[test]
    fn disambiguate_group_list_name_handles_suffixes_gaps_and_edge_cases() {
        // Plain name and repeated duplicates.
        assert_eq!(
            disambiguate_group_list_name("Maths", ["Maths"]),
            "Maths (2)"
        );
        assert_eq!(
            disambiguate_group_list_name("Maths", ["Maths", "Maths (2)"]),
            "Maths (3)",
        );

        // Duplicating an already-numbered duplicate strips its trailing " (<N>)".
        assert_eq!(
            disambiguate_group_list_name("Maths (2)", ["Maths", "Maths (2)"]),
            "Maths (3)",
        );
        assert_eq!(
            disambiguate_group_list_name("Maths (2)", ["Maths"]),
            "Maths (2)",
        );
        assert_eq!(
            disambiguate_group_list_name("Maths (1)", ["Maths (1)"]),
            "Maths (2)",
        );

        // Non-numeric parentheses are preserved verbatim.
        assert_eq!(
            disambiguate_group_list_name("Anglais (LV1)", ["Anglais (LV1)"]),
            "Anglais (LV1) (2)",
        );
        assert_eq!(
            disambiguate_group_list_name(
                "Anglais (LV1) (2)",
                ["Anglais (LV1)", "Anglais (LV1) (2)"],
            ),
            "Anglais (LV1) (3)",
        );

        // Zero, signed, empty, overflowing, or prefix-less suffixes are not stripped.
        assert_eq!(
            disambiguate_group_list_name("Maths (0)", ["Maths (0)"]),
            "Maths (0) (2)",
        );
        assert_eq!(
            disambiguate_group_list_name("Maths (+2)", ["Maths (+2)"]),
            "Maths (+2) (2)",
        );
        assert_eq!(
            disambiguate_group_list_name("Maths ()", ["Maths ()"]),
            "Maths () (2)",
        );
        assert_eq!(
            disambiguate_group_list_name(
                "Maths (99999999999999999999)",
                ["Maths (99999999999999999999)"],
            ),
            "Maths (99999999999999999999) (2)",
        );
        assert_eq!(disambiguate_group_list_name(" (2)", [" (2)"]), " (2) (2)",);

        // Gaps pick the smallest available n >= 2.
        assert_eq!(
            disambiguate_group_list_name("Maths", ["Maths", "Maths (2)", "Maths (4)"]),
            "Maths (3)",
        );
        assert_eq!(
            disambiguate_group_list_name("Maths", ["Maths", "Maths (3)"]),
            "Maths (2)",
        );

        // Empty source name.
        assert_eq!(disambiguate_group_list_name("", [""]), "(2)");
        assert_eq!(disambiguate_group_list_name("", ["", "(2)"]), "(3)");
        assert_eq!(disambiguate_group_list_name("(2)", ["(2)"]), "(2) (2)");
    }

    #[test]
    fn assigning_all_periods_sets_active_periods_and_skips_excluded_in_one_undo_slot() {
        let mut base = hogwarts();
        let first = period_at(base.get_data(), 0);
        let second = period_at(base.get_data(), 1);
        let third = period_at(base.get_data(), 2);
        let divination = subject_by_name(base.get_data(), "Divination");
        let main = group_list_by_name(base.get_data(), "Liste principale");

        // Exclude the middle period from Divination.
        prepare(
            &mut base,
            Op::Assignment(AssignmentOp::SetRow(second, divination, BTreeSet::new())),
        );
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(second, divination, None)),
        );
        let excluding = Subject {
            excluded_periods: BTreeSet::from([second]),
            ..base
                .get_data()
                .get_inner_data()
                .params
                .subjects
                .find_subject(divination)
                .expect("the fixture's Divination subject should be live")
                .clone()
        };
        prepare(
            &mut base,
            Op::Subject(SubjectOp::Update(divination, excluding)),
        );

        let op = GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(divination, Some(main));
        let (mut state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            state.get_undo_name().map(String::as_str),
            Some("Affecter une liste de groupes à une matière (toutes périodes)"),
        );
        assert_eq!(
            landed_ops(&state),
            vec![
                AnnotatedOp::GroupList(AnnotatedGroupListOp::AssignToSubject(
                    first,
                    divination,
                    Some(main),
                )),
                AnnotatedOp::GroupList(AnnotatedGroupListOp::AssignToSubject(
                    third,
                    divination,
                    Some(main),
                )),
            ],
        );
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![
                    Op::GroupList(GroupListOp::AssignToSubject(first, divination, Some(main))),
                    Op::GroupList(GroupListOp::AssignToSubject(third, divination, Some(main))),
                ],
            )
            .get_data(),
        );
        let assocs = &state
            .get_data()
            .get_inner_data()
            .params
            .group_lists
            .subjects_associations;
        assert_eq!(assocs.get(&(first, divination)), Some(&main));
        assert_eq!(assocs.get(&(second, divination)), None);
        assert_eq!(assocs.get(&(third, divination)), Some(&main));

        // Single undo restores all active periods at once.
        state
            .undo()
            .expect("assigning across all periods lands as a single undo slot");
        assert_eq!(state.get_data(), base.get_data());
    }

    #[test]
    fn clearing_all_periods_unassigns_active_periods_trims_colles_and_undoes_cleanly() {
        let placed = placed_list();
        let mut base = placed.base;
        let first = placed.period;
        let second = period_at(base.get_data(), 1);
        let third = period_at(base.get_data(), 2);
        let divination = placed.subject;

        let week_second = writable_weeks(base.get_data(), placed.slot, second)[0];
        prepare(
            &mut base,
            Op::Colloscope(ColloscopeOp::SetInterrogation(
                placed.slot,
                week_second,
                BTreeSet::from([1, 3]),
            )),
        );

        let op = GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(divination, None);
        let (mut state, warnings) = apply_alone(&base, &op);

        assert_eq!(
            state.get_undo_name().map(String::as_str),
            Some("Supprimer l'affectation d'une liste de groupes à une matière (toutes périodes)"),
        );
        assert_eq!(
            fixes(&warnings),
            vec![
                Fix::RemoveGroupsFromInterrogationCell {
                    slot: placed.slot,
                    week: placed.week,
                    groups: BTreeSet::from([0, 2]),
                    rebuilt: BTreeSet::new(),
                },
                Fix::RemoveGroupsFromInterrogationCell {
                    slot: placed.slot,
                    week: week_second,
                    groups: BTreeSet::from([1, 3]),
                    rebuilt: BTreeSet::new(),
                },
            ],
        );
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![
                    Op::Colloscope(ColloscopeOp::SetInterrogation(
                        placed.slot,
                        placed.week,
                        BTreeSet::new(),
                    )),
                    Op::GroupList(GroupListOp::AssignToSubject(first, divination, None)),
                    Op::Colloscope(ColloscopeOp::SetInterrogation(
                        placed.slot,
                        week_second,
                        BTreeSet::new(),
                    )),
                    Op::GroupList(GroupListOp::AssignToSubject(second, divination, None)),
                    Op::GroupList(GroupListOp::AssignToSubject(third, divination, None)),
                ],
            )
            .get_data(),
        );
        let assocs = &state
            .get_data()
            .get_inner_data()
            .params
            .group_lists
            .subjects_associations;
        assert_eq!(assocs.get(&(first, divination)), None);
        assert_eq!(assocs.get(&(second, divination)), None);
        assert_eq!(assocs.get(&(third, divination)), None);

        // Single undo restores both the associations and the trimmed colles.
        state
            .undo()
            .expect("clearing across all periods lands as a single undo slot");
        assert_eq!(state.get_data(), base.get_data());
    }

    #[test]
    fn assigning_all_periods_reports_every_validation_error() {
        let base = hogwarts();
        let divination = subject_by_name(base.get_data(), "Divination");
        let quidditch = subject_by_name(base.get_data(), "Entrainement de Quidditch");
        let list = group_list_by_name(base.get_data(), "Liste principale");

        let mut session = CascadeSession::new(base.clone());
        for (op, expected) in [
            (
                GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(
                    dangling_subject(),
                    Some(list),
                ),
                AssignGroupListToSubjectAllPeriodsError::InvalidSubjectId(dangling_subject()),
            ),
            (
                GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(
                    dangling_subject(),
                    Some(dangling_group_list()),
                ),
                AssignGroupListToSubjectAllPeriodsError::InvalidSubjectId(dangling_subject()),
            ),
            (
                GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(dangling_subject(), None),
                AssignGroupListToSubjectAllPeriodsError::InvalidSubjectId(dangling_subject()),
            ),
            (
                GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(quidditch, Some(list)),
                AssignGroupListToSubjectAllPeriodsError::SubjectHasNoInterrogation(quidditch),
            ),
            (
                GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(
                    quidditch,
                    Some(dangling_group_list()),
                ),
                AssignGroupListToSubjectAllPeriodsError::SubjectHasNoInterrogation(quidditch),
            ),
            (
                GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(quidditch, None),
                AssignGroupListToSubjectAllPeriodsError::SubjectHasNoInterrogation(quidditch),
            ),
            (
                GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(
                    divination,
                    Some(dangling_group_list()),
                ),
                AssignGroupListToSubjectAllPeriodsError::InvalidGroupListId(dangling_group_list()),
            ),
        ] {
            assert_eq!(
                op.apply_to_session(&mut session).unwrap_err(),
                GroupListsUpdateError::AssignGroupListToSubjectAllPeriods(expected),
                "{op:?}",
            );
        }
        assert_eq!(session.get_data(), base.get_data());
    }

    #[test]
    fn assigning_all_periods_is_a_no_op_without_active_periods_but_still_validates() {
        // Case 1: subject excluded from all existing periods.
        let mut base = hogwarts();
        let all_periods: BTreeSet<_> = base
            .get_data()
            .get_inner_data()
            .params
            .periods
            .period_ids()
            .collect();
        let divination = subject_by_name(base.get_data(), "Divination");
        let main = group_list_by_name(base.get_data(), "Liste principale");

        for &period_id in &all_periods {
            prepare(
                &mut base,
                Op::Assignment(AssignmentOp::SetRow(period_id, divination, BTreeSet::new())),
            );
            prepare(
                &mut base,
                Op::GroupList(GroupListOp::AssignToSubject(period_id, divination, None)),
            );
        }
        let excluding_all = Subject {
            excluded_periods: all_periods,
            ..base
                .get_data()
                .get_inner_data()
                .params
                .subjects
                .find_subject(divination)
                .expect("the fixture's Divination subject should be live")
                .clone()
        };
        prepare(
            &mut base,
            Op::Subject(SubjectOp::Update(divination, excluding_all)),
        );

        let mut session = CascadeSession::new(base.clone());
        assert_eq!(
            GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(
                divination,
                Some(dangling_group_list()),
            )
            .apply_to_session(&mut session)
            .unwrap_err(),
            GroupListsUpdateError::AssignGroupListToSubjectAllPeriods(
                AssignGroupListToSubjectAllPeriodsError::InvalidGroupListId(dangling_group_list()),
            ),
        );

        let (state, warnings) = apply_alone(
            &base,
            &GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(divination, Some(main)),
        );
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(state.get_data(), base.get_data());

        let (state, warnings) = apply_alone(
            &base,
            &GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(divination, None),
        );
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(state.get_data(), base.get_data());

        // Case 2: document with zero periods.
        let mut empty_periods = AppState::<Data, String>::new(Data::default());
        let subject_payload = Subject {
            excluded_periods: BTreeSet::new(),
            week_pattern: None,
            ..base
                .get_data()
                .get_inner_data()
                .params
                .subjects
                .find_subject(divination)
                .expect("the fixture's Divination subject should be live")
                .clone()
        };
        let subject_id = match empty_periods.apply(
            Op::Subject(SubjectOp::AddAfter(None, subject_payload)),
            "Préparation".into(),
        ) {
            Ok(Some(NewId::SubjectId(id))) => id,
            other => panic!("adding a subject should hand back its id, got {other:?}"),
        };
        let list_id = match empty_periods.apply(
            Op::GroupList(GroupListOp::Add(make_group_list("Liste", 2))),
            "Préparation".into(),
        ) {
            Ok(Some(NewId::GroupListId(id))) => id,
            other => panic!("adding a group list should hand back its id, got {other:?}"),
        };

        let mut session = CascadeSession::new(empty_periods.clone());
        assert_eq!(
            GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(
                subject_id,
                Some(dangling_group_list()),
            )
            .apply_to_session(&mut session)
            .unwrap_err(),
            GroupListsUpdateError::AssignGroupListToSubjectAllPeriods(
                AssignGroupListToSubjectAllPeriodsError::InvalidGroupListId(dangling_group_list()),
            ),
        );

        let (state, warnings) = apply_alone(
            &empty_periods,
            &GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(subject_id, Some(list_id)),
        );
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(state.get_data(), empty_periods.get_data());
    }

    #[test]
    fn updating_subject_associations_applies_mixed_entries_trims_colles_and_undoes_in_one_slot() {
        let placed = placed_list();
        let mut base = placed.base;
        let first = placed.period;
        let second = period_at(base.get_data(), 1);
        let third = period_at(base.get_data(), 2);
        let divination = placed.subject;

        let small_list = match base.apply(
            Op::GroupList(GroupListOp::Add(make_group_list("Petite liste", 2))),
            "Préparation".into(),
        ) {
            Ok(Some(NewId::GroupListId(id))) => id,
            other => panic!("adding a group list should hand back its id, got {other:?}"),
        };
        let other_list = match base.apply(
            Op::GroupList(GroupListOp::Add(make_group_list("Autre liste", 4))),
            "Préparation".into(),
        ) {
            Ok(Some(NewId::GroupListId(id))) => id,
            other => panic!("adding a group list should hand back its id, got {other:?}"),
        };

        let week_second = writable_weeks(base.get_data(), placed.slot, second)[0];
        prepare(
            &mut base,
            Op::Colloscope(ColloscopeOp::SetInterrogation(
                placed.slot,
                week_second,
                BTreeSet::from([1, 3]),
            )),
        );

        let batch = BTreeMap::from([
            (first, Some(small_list)),
            (second, None),
            (third, Some(other_list)),
        ]);
        let op = GroupListsUpdateOp::UpdateSubjectAssociations(divination, batch);
        let (mut state, warnings) = apply_alone(&base, &op);

        assert_eq!(
            state.get_undo_name().map(String::as_str),
            Some("Modifier les affectations de listes de groupes d'une matière"),
        );
        assert_eq!(
            fixes(&warnings),
            vec![
                Fix::RemoveGroupsFromInterrogationCell {
                    slot: placed.slot,
                    week: placed.week,
                    groups: BTreeSet::from([2]),
                    rebuilt: BTreeSet::from([0]),
                },
                Fix::RemoveGroupsFromInterrogationCell {
                    slot: placed.slot,
                    week: week_second,
                    groups: BTreeSet::from([1, 3]),
                    rebuilt: BTreeSet::new(),
                },
            ],
        );
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![
                    Op::Colloscope(ColloscopeOp::SetInterrogation(
                        placed.slot,
                        placed.week,
                        BTreeSet::from([0]),
                    )),
                    Op::GroupList(GroupListOp::AssignToSubject(
                        first,
                        divination,
                        Some(small_list),
                    )),
                    Op::Colloscope(ColloscopeOp::SetInterrogation(
                        placed.slot,
                        week_second,
                        BTreeSet::new(),
                    )),
                    Op::GroupList(GroupListOp::AssignToSubject(second, divination, None)),
                    Op::GroupList(GroupListOp::AssignToSubject(
                        third,
                        divination,
                        Some(other_list),
                    )),
                ],
            )
            .get_data(),
        );
        let assocs = &state
            .get_data()
            .get_inner_data()
            .params
            .group_lists
            .subjects_associations;
        assert_eq!(assocs.get(&(first, divination)), Some(&small_list));
        assert_eq!(assocs.get(&(second, divination)), None);
        assert_eq!(assocs.get(&(third, divination)), Some(&other_list));

        // Single undo restores all updated associations and trimmed colles.
        state
            .undo()
            .expect("updating subject associations lands as a single undo slot");
        assert_eq!(state.get_data(), base.get_data());
    }

    #[test]
    fn updating_subject_associations_handles_empty_map_and_leaves_omitted_periods_untouched() {
        let mut base = hogwarts();
        let first = period_at(base.get_data(), 0);
        let second = period_at(base.get_data(), 1);
        let third = period_at(base.get_data(), 2);
        let divination = subject_by_name(base.get_data(), "Divination");
        let original_second = base
            .get_data()
            .get_inner_data()
            .params
            .group_lists
            .subjects_associations
            .get(&(second, divination))
            .copied();
        let original_third = base
            .get_data()
            .get_inner_data()
            .params
            .group_lists
            .subjects_associations
            .get(&(third, divination))
            .copied();

        // Empty map on a valid subject with interrogations is a no-op.
        let (state, warnings) = apply_alone(
            &base,
            &GroupListsUpdateOp::UpdateSubjectAssociations(divination, BTreeMap::new()),
        );
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(state.get_data(), base.get_data());

        // Partial map updates only the specified period and leaves others untouched.
        let new_list = match base.apply(
            Op::GroupList(GroupListOp::Add(make_group_list("Nouvelle liste", 4))),
            "Préparation".into(),
        ) {
            Ok(Some(NewId::GroupListId(id))) => id,
            other => panic!("adding a group list should hand back its id, got {other:?}"),
        };
        let (state, warnings) = apply_alone(
            &base,
            &GroupListsUpdateOp::UpdateSubjectAssociations(
                divination,
                BTreeMap::from([(first, Some(new_list))]),
            ),
        );
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        let assocs = &state
            .get_data()
            .get_inner_data()
            .params
            .group_lists
            .subjects_associations;
        assert_eq!(assocs.get(&(first, divination)), Some(&new_list));
        assert_eq!(assocs.get(&(second, divination)).copied(), original_second);
        assert_eq!(assocs.get(&(third, divination)).copied(), original_third);
    }

    #[test]
    fn updating_subject_associations_reports_every_validation_error_atomically() {
        let mut base = hogwarts();
        let first = period_at(base.get_data(), 0);
        let second = period_at(base.get_data(), 1);
        let third = period_at(base.get_data(), 2);
        assert!(first < second && second < third);
        assert!(third < dangling_period());

        let divination = subject_by_name(base.get_data(), "Divination");
        let quidditch = subject_by_name(base.get_data(), "Entrainement de Quidditch");
        let main = group_list_by_name(base.get_data(), "Liste principale");
        let other_list = match base.apply(
            Op::GroupList(GroupListOp::Add(make_group_list("Autre liste", 4))),
            "Préparation".into(),
        ) {
            Ok(Some(NewId::GroupListId(id))) => id,
            other => panic!("adding a group list should hand back its id, got {other:?}"),
        };

        // Exclude the middle period from Divination so `first` is valid and precedes
        // the excluded `second` in BTreeMap order.
        prepare(
            &mut base,
            Op::Assignment(AssignmentOp::SetRow(second, divination, BTreeSet::new())),
        );
        prepare(
            &mut base,
            Op::GroupList(GroupListOp::AssignToSubject(second, divination, None)),
        );
        let excluding = Subject {
            excluded_periods: BTreeSet::from([second]),
            ..base
                .get_data()
                .get_inner_data()
                .params
                .subjects
                .find_subject(divination)
                .expect("the fixture's Divination subject should be live")
                .clone()
        };
        prepare(
            &mut base,
            Op::Subject(SubjectOp::Update(divination, excluding)),
        );

        let mut session = CascadeSession::new(base.clone());
        for (op, expected) in [
            (
                GroupListsUpdateOp::UpdateSubjectAssociations(dangling_subject(), BTreeMap::new()),
                UpdateSubjectAssociationsError::InvalidSubjectId(dangling_subject()),
            ),
            (
                GroupListsUpdateOp::UpdateSubjectAssociations(
                    dangling_subject(),
                    BTreeMap::from([(dangling_period(), Some(dangling_group_list()))]),
                ),
                UpdateSubjectAssociationsError::InvalidSubjectId(dangling_subject()),
            ),
            (
                GroupListsUpdateOp::UpdateSubjectAssociations(quidditch, BTreeMap::new()),
                UpdateSubjectAssociationsError::SubjectHasNoInterrogation(quidditch),
            ),
            (
                GroupListsUpdateOp::UpdateSubjectAssociations(
                    quidditch,
                    BTreeMap::from([(dangling_period(), Some(dangling_group_list()))]),
                ),
                UpdateSubjectAssociationsError::SubjectHasNoInterrogation(quidditch),
            ),
            // Valid first entry followed by a dangling period: must fail atomically.
            (
                GroupListsUpdateOp::UpdateSubjectAssociations(
                    divination,
                    BTreeMap::from([(first, Some(other_list)), (dangling_period(), Some(main))]),
                ),
                UpdateSubjectAssociationsError::InvalidPeriodId(dangling_period()),
            ),
            // Dangling period with dangling group list reports InvalidPeriodId first.
            (
                GroupListsUpdateOp::UpdateSubjectAssociations(
                    divination,
                    BTreeMap::from([(dangling_period(), Some(dangling_group_list()))]),
                ),
                UpdateSubjectAssociationsError::InvalidPeriodId(dangling_period()),
            ),
            // Valid first entry followed by an excluded period: must fail atomically.
            (
                GroupListsUpdateOp::UpdateSubjectAssociations(
                    divination,
                    BTreeMap::from([(first, Some(other_list)), (second, Some(main))]),
                ),
                UpdateSubjectAssociationsError::SubjectDoesNotRunOnPeriod(divination, second),
            ),
            (
                GroupListsUpdateOp::UpdateSubjectAssociations(
                    divination,
                    BTreeMap::from([(first, Some(other_list)), (second, None)]),
                ),
                UpdateSubjectAssociationsError::SubjectDoesNotRunOnPeriod(divination, second),
            ),
            // Excluded period with dangling group list reports SubjectDoesNotRunOnPeriod first.
            (
                GroupListsUpdateOp::UpdateSubjectAssociations(
                    divination,
                    BTreeMap::from([(second, Some(dangling_group_list()))]),
                ),
                UpdateSubjectAssociationsError::SubjectDoesNotRunOnPeriod(divination, second),
            ),
            // Valid first entry followed by a dangling group list: must fail atomically.
            (
                GroupListsUpdateOp::UpdateSubjectAssociations(
                    divination,
                    BTreeMap::from([
                        (first, Some(other_list)),
                        (third, Some(dangling_group_list())),
                    ]),
                ),
                UpdateSubjectAssociationsError::InvalidGroupListId(dangling_group_list()),
            ),
        ] {
            assert_eq!(
                op.apply_to_session(&mut session).unwrap_err(),
                GroupListsUpdateError::UpdateSubjectAssociations(expected),
                "{op:?}",
            );
            assert_eq!(
                session.get_data(),
                base.get_data(),
                "failed op must not mutate session: {op:?}",
            );
        }
    }
}
