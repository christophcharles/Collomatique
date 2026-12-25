use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum IncompatibilitiesUpdateOp {
    AddNewIncompat(collomatique_state_colloscopes::incompats::Incompatibility),
    DeleteIncompat(collomatique_state_colloscopes::IncompatId),
    UpdateIncompat(
        collomatique_state_colloscopes::IncompatId,
        collomatique_state_colloscopes::incompats::Incompatibility,
    ),
    SetStudentLevel(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::IncompatId,
        Option<collomatique_state_colloscopes::IncompatLevel>,
    ),
    /// Sets or clears incompatibility overrides for a student on a single
    /// period in one atomic undo slot.
    SetStudentPeriodLevels(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::StudentId,
        std::collections::BTreeMap<
            collomatique_state_colloscopes::IncompatId,
            Option<collomatique_state_colloscopes::IncompatLevel>,
        >,
    ),
    /// Sets or clears incompatibility overrides for a student across every
    /// period where the student is assigned to each incompatibility's subject,
    /// in one undo slot.
    SetStudentLevelsAllPeriods(
        collomatique_state_colloscopes::StudentId,
        std::collections::BTreeMap<
            collomatique_state_colloscopes::IncompatId,
            Option<collomatique_state_colloscopes::IncompatLevel>,
        >,
    ),
    /// Copies all incompatibility overrides from the source period to each
    /// target period in one undo slot, skipping students not assigned to an
    /// incompatibility's subject on the target period and clearing unmatched
    /// target overrides.
    DuplicatePeriodOverrides(
        collomatique_state_colloscopes::PeriodId,
        std::collections::BTreeSet<collomatique_state_colloscopes::PeriodId>,
    ),
    /// Clears every incompatibility override for a student on a single period
    /// in one undo slot.
    ClearStudentPeriodOverrides(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::StudentId,
    ),
    /// Clears every incompatibility override for a student across all periods
    /// in one undo slot.
    ClearStudentAllOverrides(collomatique_state_colloscopes::StudentId),
    /// Clears every incompatibility override on a single period in one undo
    /// slot.
    ClearPeriodOverrides(collomatique_state_colloscopes::PeriodId),
    /// Clears every incompatibility override in the document in one undo slot.
    ClearAllOverrides,
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum IncompatibilitiesUpdateError {
    #[error(transparent)]
    AddNewIncompat(#[from] AddNewIncompatError),
    #[error(transparent)]
    DeleteIncompat(#[from] DeleteIncompatError),
    #[error(transparent)]
    UpdateIncompat(#[from] UpdateIncompatError),
    #[error(transparent)]
    SetStudentLevel(#[from] SetStudentLevelError),
    #[error(transparent)]
    SetStudentPeriodLevels(#[from] SetStudentPeriodLevelsError),
    #[error(transparent)]
    SetStudentLevelsAllPeriods(#[from] SetStudentLevelsAllPeriodsError),
    #[error(transparent)]
    DuplicatePeriodOverrides(#[from] DuplicatePeriodOverridesError),
    #[error(transparent)]
    ClearStudentPeriodOverrides(#[from] ClearStudentPeriodOverridesError),
    #[error(transparent)]
    ClearStudentAllOverrides(#[from] ClearStudentAllOverridesError),
    #[error(transparent)]
    ClearPeriodOverrides(#[from] ClearPeriodOverridesError),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum AddNewIncompatError {
    #[error("invalid subject id ({0:?})")]
    InvalidSubjectId(collomatique_state_colloscopes::SubjectId),
    #[error("invalid week pattern id ({0:?})")]
    InvalidWeekPatternId(collomatique_state_colloscopes::WeekPatternId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum DeleteIncompatError {
    #[error("invalid incompat id ({0:?})")]
    InvalidIncompatId(collomatique_state_colloscopes::IncompatId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum UpdateIncompatError {
    #[error("invalid incompat id ({0:?})")]
    InvalidIncompatId(collomatique_state_colloscopes::IncompatId),
    #[error("invalid subject id ({0:?})")]
    InvalidSubjectId(collomatique_state_colloscopes::SubjectId),
    #[error("invalid week pattern id ({0:?})")]
    InvalidWeekPatternId(collomatique_state_colloscopes::WeekPatternId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum SetStudentLevelError {
    #[error("invalid period id ({0:?})")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),
    #[error("invalid student id ({0:?})")]
    InvalidStudentId(collomatique_state_colloscopes::StudentId),
    #[error("invalid incompat id ({0:?})")]
    InvalidIncompatId(collomatique_state_colloscopes::IncompatId),
    #[error("student {1:?} is not assigned to subject {2:?} on period {0:?}")]
    StudentNotAssigned(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::SubjectId,
    ),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum SetStudentPeriodLevelsError {
    #[error("invalid period id ({0:?})")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),
    #[error("invalid student id ({0:?})")]
    InvalidStudentId(collomatique_state_colloscopes::StudentId),
    #[error("invalid incompat id ({0:?})")]
    InvalidIncompatId(collomatique_state_colloscopes::IncompatId),
    #[error("student {1:?} is not assigned to subject {2:?} on period {0:?}")]
    StudentNotAssigned(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::SubjectId,
    ),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum SetStudentLevelsAllPeriodsError {
    #[error("invalid student id ({0:?})")]
    InvalidStudentId(collomatique_state_colloscopes::StudentId),
    #[error("invalid incompat id ({0:?})")]
    InvalidIncompatId(collomatique_state_colloscopes::IncompatId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum DuplicatePeriodOverridesError {
    #[error("invalid period id ({0:?})")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),
    #[error("source period id ({0:?}) cannot also be a target period")]
    SourceInTargets(collomatique_state_colloscopes::PeriodId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum ClearStudentPeriodOverridesError {
    #[error("invalid period id ({0:?})")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),
    #[error("invalid student id ({0:?})")]
    InvalidStudentId(collomatique_state_colloscopes::StudentId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum ClearStudentAllOverridesError {
    #[error("invalid student id ({0:?})")]
    InvalidStudentId(collomatique_state_colloscopes::StudentId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum ClearPeriodOverridesError {
    #[error("invalid period id ({0:?})")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),
}

impl IncompatibilitiesUpdateOp {
    pub(crate) fn apply_to_session<T: collomatique_state::traits::Manager<Data = Data>>(
        &self,
        session: &mut CascadeSession<T>,
    ) -> Result<Option<collomatique_state_colloscopes::IncompatId>, IncompatibilitiesUpdateError>
    {
        match self {
            Self::AddNewIncompat(incompat) => {
                let result = session
                    .apply(collomatique_state_colloscopes::Op::Incompat(
                        collomatique_state_colloscopes::IncompatOp::Add(incompat.clone()),
                    ))
                    .map_err(|e| {
                        use collomatique_state_colloscopes::{
                            Error, FixableInvariant, Reference, SubjectRefSite, WeekPatternRefSite,
                        };
                        match &e {
                            // Whatever the cascade could repair is repaired by
                            // the time this arm runs, so what is left was caused
                            // by the Add's own payload: the incompat it names
                            // went back with the rolled-back op, the map finds
                            // nothing to take out, and the target is convicted.
                            //
                            // The pre-op state was valid, so any dangle in the
                            // set was introduced by this Add. Old validator
                            // order: subject id before week pattern id.
                            Error::BrokenInvariants(set) => {
                                for inv in set {
                                    if let FixableInvariant::DanglingFk(Reference::Subject {
                                        target,
                                        site: SubjectRefSite::IncompatSubject(_),
                                    }) = inv
                                    {
                                        return AddNewIncompatError::InvalidSubjectId(*target);
                                    }
                                }
                                for inv in set {
                                    if let FixableInvariant::DanglingFk(Reference::WeekPattern {
                                        target,
                                        site: WeekPatternRefSite::IncompatWeekPattern(_),
                                    }) = inv
                                    {
                                        return AddNewIncompatError::InvalidWeekPatternId(*target);
                                    }
                                }
                                // Nothing else can break: the subject an
                                // incompat names is deliberately *not* required
                                // to run interrogations of its own (the whole
                                // point of the edge — see
                                // `incompats::Incompatibility::subject_id`), so
                                // this family has no convergence to answer for.
                                panic!(
                                    "Unexpected invariant breaks during AddNewIncompat: {set:?}"
                                );
                            }
                            _ => panic!("Unexpected error during AddNewIncompat: {e:?}"),
                        }
                    })?;
                let Some(collomatique_state_colloscopes::NewId::IncompatId(new_id)) = result else {
                    panic!("Unexpected result from IncompatOp::Add");
                };
                Ok(Some(new_id))
            }
            Self::UpdateIncompat(incompat_id, incompat) => {
                let result = session
                    .apply(collomatique_state_colloscopes::Op::Incompat(
                        collomatique_state_colloscopes::IncompatOp::Update(
                            *incompat_id,
                            incompat.clone(),
                        ),
                    ))
                    .map_err(|e| {
                        use collomatique_state_colloscopes::{
                            Error, FixableInvariant, IncompatPrecheckError, InvalidOp,
                            PrecheckError, Reference, SubjectRefSite, WeekPatternRefSite,
                        };
                        match &e {
                            Error::InvalidOp(InvalidOp::Precheck(PrecheckError::Incompat(ie))) => {
                                match ie {
                                    IncompatPrecheckError::InvalidIncompatId(id) => {
                                        UpdateIncompatError::InvalidIncompatId(*id)
                                    }
                                    IncompatPrecheckError::IncompatIdAlreadyExists(_)
                                    | IncompatPrecheckError::InvalidPeriodId(_)
                                    | IncompatPrecheckError::InvalidStudentId(_) => panic!(
                                        "Unexpected IncompatPrecheckError during UpdateIncompat: {e:?}"
                                    ),
                                }
                            }
                            // Any override for a student not assigned to the new
                            // subject is cleared by the cascade before this arm
                            // runs, so the only unrepairable breaks left are the
                            // payload's own dangling references. Old validator
                            // order kept: subject id before week pattern id.
                            Error::BrokenInvariants(set) => {
                                for inv in set {
                                    if let FixableInvariant::DanglingFk(Reference::Subject {
                                        target,
                                        site: SubjectRefSite::IncompatSubject(_),
                                    }) = inv
                                    {
                                        return UpdateIncompatError::InvalidSubjectId(*target);
                                    }
                                }
                                for inv in set {
                                    if let FixableInvariant::DanglingFk(Reference::WeekPattern {
                                        target,
                                        site: WeekPatternRefSite::IncompatWeekPattern(_),
                                    }) = inv
                                    {
                                        return UpdateIncompatError::InvalidWeekPatternId(*target);
                                    }
                                }
                                panic!(
                                    "Unexpected invariant breaks during UpdateIncompat: {set:?}"
                                );
                            }
                            _ => panic!("Unexpected error during UpdateIncompat: {e:?}"),
                        }
                    })?;

                assert!(result.is_none());

                Ok(None)
            }
            Self::DeleteIncompat(incompat_id) => {
                let result = session
                    .apply(collomatique_state_colloscopes::Op::Incompat(
                        collomatique_state_colloscopes::IncompatOp::Remove(*incompat_id),
                    ))
                    .map_err(|e| {
                        use collomatique_state_colloscopes::{
                            Error, IncompatPrecheckError, InvalidOp, PrecheckError,
                        };
                        match &e {
                            Error::InvalidOp(InvalidOp::Precheck(PrecheckError::Incompat(ie))) => {
                                match ie {
                                    IncompatPrecheckError::InvalidIncompatId(id) => {
                                        DeleteIncompatError::InvalidIncompatId(*id)
                                    }
                                    IncompatPrecheckError::IncompatIdAlreadyExists(_)
                                    | IncompatPrecheckError::InvalidPeriodId(_)
                                    | IncompatPrecheckError::InvalidStudentId(_) => panic!(
                                        "Unexpected IncompatPrecheckError during DeleteIncompat: {e:?}"
                                    ),
                                }
                            }
                            // Per-student overrides referencing this incompat are
                            // cleared by the cascade before the removal lands, so
                            // no invariant break can survive to convict it.
                            _ => panic!("Unexpected error during DeleteIncompat: {e:?}"),
                        }
                    })?;

                assert!(result.is_none());

                Ok(None)
            }
            Self::SetStudentLevel(period_id, student_id, incompat_id, level) => {
                let params = &session.get_data().get_inner_data().params;
                if params.periods.find_period_position(*period_id).is_none() {
                    return Err(SetStudentLevelError::InvalidPeriodId(*period_id).into());
                }
                if !params.students.student_map.contains(student_id) {
                    return Err(SetStudentLevelError::InvalidStudentId(*student_id).into());
                }
                let Some(incompat) = params.incompats.incompat_map.get(incompat_id) else {
                    return Err(SetStudentLevelError::InvalidIncompatId(*incompat_id).into());
                };
                let subject_id = incompat.subject_id;
                if !params
                    .assignments
                    .students(*period_id, subject_id)
                    .is_some_and(|s| s.contains(student_id))
                {
                    return Err(SetStudentLevelError::StudentNotAssigned(
                        *period_id,
                        *student_id,
                        subject_id,
                    )
                    .into());
                }

                let result = session
                    .apply(collomatique_state_colloscopes::Op::Incompat(
                        collomatique_state_colloscopes::IncompatOp::SetOverride(
                            *period_id,
                            *student_id,
                            *incompat_id,
                            *level,
                        ),
                    ))
                    .unwrap_or_else(|e| panic!("Unexpected error during SetStudentLevel: {e:?}"));

                assert!(result.is_none());

                Ok(None)
            }
            Self::SetStudentPeriodLevels(period_id, student_id, levels) => {
                let changes: Vec<_> = {
                    let params = &session.get_data().get_inner_data().params;
                    if params.periods.find_period_position(*period_id).is_none() {
                        return Err(SetStudentPeriodLevelsError::InvalidPeriodId(*period_id).into());
                    }
                    if !params.students.student_map.contains(student_id) {
                        return Err(
                            SetStudentPeriodLevelsError::InvalidStudentId(*student_id).into()
                        );
                    }

                    let mut changes = Vec::new();
                    for (&incompat_id, &new_level) in levels {
                        let Some(incompat) = params.incompats.incompat_map.get(&incompat_id) else {
                            return Err(SetStudentPeriodLevelsError::InvalidIncompatId(
                                incompat_id,
                            )
                            .into());
                        };
                        let subject_id = incompat.subject_id;
                        if !params
                            .assignments
                            .students(*period_id, subject_id)
                            .is_some_and(|students| students.contains(student_id))
                        {
                            return Err(SetStudentPeriodLevelsError::StudentNotAssigned(
                                *period_id,
                                *student_id,
                                subject_id,
                            )
                            .into());
                        }
                        let current_level = params
                            .incompats
                            .overrides
                            .get(&(*period_id, *student_id, incompat_id))
                            .copied();
                        if current_level != new_level {
                            changes.push((incompat_id, new_level));
                        }
                    }
                    changes
                };

                for (incompat_id, new_level) in changes {
                    let result = session
                        .apply(collomatique_state_colloscopes::Op::Incompat(
                            collomatique_state_colloscopes::IncompatOp::SetOverride(
                                *period_id,
                                *student_id,
                                incompat_id,
                                new_level,
                            ),
                        ))
                        .unwrap_or_else(|e| {
                            panic!("Unexpected error during SetStudentPeriodLevels: {e:?}")
                        });
                    assert!(result.is_none());
                }

                Ok(None)
            }
            Self::SetStudentLevelsAllPeriods(student_id, levels) => {
                let changes: Vec<_> = {
                    let params = &session.get_data().get_inner_data().params;
                    if !params.students.student_map.contains(student_id) {
                        return Err(
                            SetStudentLevelsAllPeriodsError::InvalidStudentId(*student_id).into(),
                        );
                    }
                    for &incompat_id in levels.keys() {
                        if !params.incompats.incompat_map.contains(&incompat_id) {
                            return Err(SetStudentLevelsAllPeriodsError::InvalidIncompatId(
                                incompat_id,
                            )
                            .into());
                        }
                    }

                    let mut changes = Vec::new();
                    for period_id in params.periods.period_ids() {
                        for (&incompat_id, &new_level) in levels {
                            let incompat = params
                                .incompats
                                .incompat_map
                                .get(&incompat_id)
                                .expect("incompat id validated above");
                            if params
                                .assignments
                                .students(period_id, incompat.subject_id)
                                .is_some_and(|students| students.contains(student_id))
                            {
                                let current_level = params
                                    .incompats
                                    .overrides
                                    .get(&(period_id, *student_id, incompat_id))
                                    .copied();
                                if current_level != new_level {
                                    changes.push((period_id, incompat_id, new_level));
                                }
                            }
                        }
                    }
                    changes
                };

                for (period_id, incompat_id, new_level) in changes {
                    let result = session
                        .apply(collomatique_state_colloscopes::Op::Incompat(
                            collomatique_state_colloscopes::IncompatOp::SetOverride(
                                period_id,
                                *student_id,
                                incompat_id,
                                new_level,
                            ),
                        ))
                        .unwrap_or_else(|e| {
                            panic!("Unexpected error during SetStudentLevelsAllPeriods: {e:?}")
                        });
                    assert!(result.is_none());
                }

                Ok(None)
            }
            Self::DuplicatePeriodOverrides(source_period_id, target_period_ids) => {
                {
                    let params = &session.get_data().get_inner_data().params;
                    if params
                        .periods
                        .find_period_position(*source_period_id)
                        .is_none()
                    {
                        return Err(DuplicatePeriodOverridesError::InvalidPeriodId(
                            *source_period_id,
                        )
                        .into());
                    }

                    for target_period_id in target_period_ids {
                        if params
                            .periods
                            .find_period_position(*target_period_id)
                            .is_none()
                        {
                            return Err(DuplicatePeriodOverridesError::InvalidPeriodId(
                                *target_period_id,
                            )
                            .into());
                        }
                    }

                    if target_period_ids.contains(source_period_id) {
                        return Err(DuplicatePeriodOverridesError::SourceInTargets(
                            *source_period_id,
                        )
                        .into());
                    }
                }

                if target_period_ids.is_empty() {
                    return Ok(None);
                }

                // Read once, before mutating (the frame rule): setting or
                // clearing overrides on distinct target periods never touches
                // the source period, assignments, or incompatibilities.
                let source_overrides: std::collections::BTreeMap<_, _> = {
                    let params = &session.get_data().get_inner_data().params;
                    params
                        .incompats
                        .overrides
                        .iter()
                        .filter(|((p, _, _), _)| *p == *source_period_id)
                        .map(|((_, student_id, incompat_id), level)| {
                            let incompat = params
                                .incompats
                                .incompat_map
                                .get(&incompat_id)
                                .expect("valid state overrides only reference live incompats");
                            ((student_id, incompat_id), (incompat.subject_id, *level))
                        })
                        .collect()
                };

                for &target_period_id in target_period_ids {
                    let (current, desired) = {
                        let params = &session.get_data().get_inner_data().params;
                        let current: std::collections::BTreeMap<_, _> = params
                            .incompats
                            .overrides
                            .iter()
                            .filter(|((p, _, _), _)| *p == target_period_id)
                            .map(|((_, student_id, incompat_id), level)| {
                                ((student_id, incompat_id), *level)
                            })
                            .collect();

                        let desired: std::collections::BTreeMap<_, _> = source_overrides
                            .iter()
                            .filter_map(|(&(student_id, incompat_id), &(subject_id, level))| {
                                params
                                    .assignments
                                    .students(target_period_id, subject_id)
                                    .is_some_and(|students| students.contains(&student_id))
                                    .then_some(((student_id, incompat_id), level))
                            })
                            .collect();

                        (current, desired)
                    };

                    for &(student_id, incompat_id) in current.keys() {
                        if !desired.contains_key(&(student_id, incompat_id)) {
                            let result = session
                                .apply(collomatique_state_colloscopes::Op::Incompat(
                                    collomatique_state_colloscopes::IncompatOp::SetOverride(
                                        target_period_id,
                                        student_id,
                                        incompat_id,
                                        None,
                                    ),
                                ))
                                .unwrap_or_else(|e| {
                                    panic!(
                                        "Unexpected error clearing override during DuplicatePeriodOverrides: {e:?}"
                                    )
                                });
                            assert!(result.is_none());
                        }
                    }

                    for (&(student_id, incompat_id), &level) in &desired {
                        if current.get(&(student_id, incompat_id)) != Some(&level) {
                            let result = session
                                .apply(collomatique_state_colloscopes::Op::Incompat(
                                    collomatique_state_colloscopes::IncompatOp::SetOverride(
                                        target_period_id,
                                        student_id,
                                        incompat_id,
                                        Some(level),
                                    ),
                                ))
                                .unwrap_or_else(|e| {
                                    panic!(
                                        "Unexpected error setting override during DuplicatePeriodOverrides: {e:?}"
                                    )
                                });
                            assert!(result.is_none());
                        }
                    }
                }

                Ok(None)
            }
            Self::ClearStudentPeriodOverrides(period_id, student_id) => {
                let incompat_ids: Vec<_> = {
                    let params = &session.get_data().get_inner_data().params;
                    if params.periods.find_period_position(*period_id).is_none() {
                        return Err(
                            ClearStudentPeriodOverridesError::InvalidPeriodId(*period_id).into(),
                        );
                    }
                    if !params.students.student_map.contains(student_id) {
                        return Err(ClearStudentPeriodOverridesError::InvalidStudentId(
                            *student_id,
                        )
                        .into());
                    }

                    params
                        .incompats
                        .overrides
                        .iter()
                        .filter_map(|((p, s, incompat_id), _)| {
                            (p == *period_id && s == *student_id).then_some(incompat_id)
                        })
                        .collect()
                };

                for incompat_id in incompat_ids {
                    let result = session
                        .apply(collomatique_state_colloscopes::Op::Incompat(
                            collomatique_state_colloscopes::IncompatOp::SetOverride(
                                *period_id,
                                *student_id,
                                incompat_id,
                                None,
                            ),
                        ))
                        .unwrap_or_else(|e| {
                            panic!("Unexpected error during ClearStudentPeriodOverrides: {e:?}")
                        });
                    assert!(result.is_none());
                }

                Ok(None)
            }
            Self::ClearStudentAllOverrides(student_id) => {
                let entries: Vec<_> = {
                    let params = &session.get_data().get_inner_data().params;
                    if !params.students.student_map.contains(student_id) {
                        return Err(
                            ClearStudentAllOverridesError::InvalidStudentId(*student_id).into()
                        );
                    }

                    params
                        .incompats
                        .overrides
                        .iter()
                        .filter_map(|((period_id, s, incompat_id), _)| {
                            (s == *student_id).then_some((period_id, incompat_id))
                        })
                        .collect()
                };

                for (period_id, incompat_id) in entries {
                    let result = session
                        .apply(collomatique_state_colloscopes::Op::Incompat(
                            collomatique_state_colloscopes::IncompatOp::SetOverride(
                                period_id,
                                *student_id,
                                incompat_id,
                                None,
                            ),
                        ))
                        .unwrap_or_else(|e| {
                            panic!("Unexpected error during ClearStudentAllOverrides: {e:?}")
                        });
                    assert!(result.is_none());
                }

                Ok(None)
            }
            Self::ClearPeriodOverrides(period_id) => {
                let entries: Vec<_> = {
                    let params = &session.get_data().get_inner_data().params;
                    if params.periods.find_period_position(*period_id).is_none() {
                        return Err(ClearPeriodOverridesError::InvalidPeriodId(*period_id).into());
                    }

                    params
                        .incompats
                        .overrides
                        .iter()
                        .filter_map(|((p, student_id, incompat_id), _)| {
                            (p == *period_id).then_some((student_id, incompat_id))
                        })
                        .collect()
                };

                for (student_id, incompat_id) in entries {
                    let result = session
                        .apply(collomatique_state_colloscopes::Op::Incompat(
                            collomatique_state_colloscopes::IncompatOp::SetOverride(
                                *period_id,
                                student_id,
                                incompat_id,
                                None,
                            ),
                        ))
                        .unwrap_or_else(|e| {
                            panic!("Unexpected error during ClearPeriodOverrides: {e:?}")
                        });
                    assert!(result.is_none());
                }

                Ok(None)
            }
            Self::ClearAllOverrides => {
                let entries: Vec<_> = session
                    .get_data()
                    .get_inner_data()
                    .params
                    .incompats
                    .overrides
                    .iter()
                    .map(|((period_id, student_id, incompat_id), _)| {
                        (period_id, student_id, incompat_id)
                    })
                    .collect();

                for (period_id, student_id, incompat_id) in entries {
                    let result = session
                        .apply(collomatique_state_colloscopes::Op::Incompat(
                            collomatique_state_colloscopes::IncompatOp::SetOverride(
                                period_id,
                                student_id,
                                incompat_id,
                                None,
                            ),
                        ))
                        .unwrap_or_else(|e| {
                            panic!("Unexpected error during ClearAllOverrides: {e:?}")
                        });
                    assert!(result.is_none());
                }

                Ok(None)
            }
        }
    }

    pub fn get_desc(&self) -> String {
        match self {
            IncompatibilitiesUpdateOp::AddNewIncompat(_) => {
                "Ajouter une incompatibilité horaire".into()
            }
            IncompatibilitiesUpdateOp::DeleteIncompat(_) => {
                "Supprimer une incompatibilité horaire".into()
            }
            IncompatibilitiesUpdateOp::UpdateIncompat(_, _) => {
                "Modifier une incompatibilité horaire".into()
            }
            IncompatibilitiesUpdateOp::SetStudentLevel(_, _, _, _) => {
                "Modifier une exception d'incompatibilité".into()
            }
            IncompatibilitiesUpdateOp::SetStudentPeriodLevels(_, _, _) => {
                "Modifier les exceptions d'incompatibilités d'un élève sur une période".into()
            }
            IncompatibilitiesUpdateOp::SetStudentLevelsAllPeriods(_, _) => {
                "Modifier les exceptions d'incompatibilités d'un élève".into()
            }
            IncompatibilitiesUpdateOp::DuplicatePeriodOverrides(_, _) => {
                "Dupliquer les exceptions d'incompatibilités d'une période".into()
            }
            IncompatibilitiesUpdateOp::ClearStudentPeriodOverrides(_, _) => {
                "Effacer les exceptions d'incompatibilités d'un élève sur une période".into()
            }
            IncompatibilitiesUpdateOp::ClearStudentAllOverrides(_) => {
                "Effacer toutes les exceptions d'incompatibilités d'un élève".into()
            }
            IncompatibilitiesUpdateOp::ClearPeriodOverrides(_) => {
                "Effacer les exceptions d'incompatibilités d'une période".into()
            }
            IncompatibilitiesUpdateOp::ClearAllOverrides => {
                "Effacer toutes les exceptions d'incompatibilités".into()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! An incompatibility points at a subject and (optionally) at a week
    //! pattern, while per-student overrides (`incompats.overrides`) point back
    //! at a period, a student, and an incompatibility. Without overrides, adding,
    //! updating or deleting an incompatibility produces an empty warning log;
    //! when overrides exist, deleting an incompatibility, changing its subject,
    //! unassigning a student, excluding a period, or deleting a period cascades
    //! `Fix::ClearIncompatOverride`.
    //!
    //! The fixtures run on the frozen hogwarts base, which already holds what
    //! the family needs: six incompats, two week patterns, and — the point of
    //! the asymmetry fixture — subjects that run no interrogations at all.
    //! Payloads are built by cloning an incompat out of the base and changing
    //! the one field the test is about, so a test says what it changes.

    use super::*;
    use crate::test_utils::hogwarts;
    use collomatique_state::AppState;
    use collomatique_state::traits::Manager;
    use collomatique_state_colloscopes::{
        Fix, IncompatLevel, IncompatOp, Op,
        ids::{Id, IncompatId, PeriodId, StudentId, SubjectId, WeekPatternId},
        incompats::Incompatibility,
    };

    fn incompat_by_name(data: &Data, name: &str) -> IncompatId {
        data.get_inner_data()
            .params
            .incompats
            .incompat_map
            .iter()
            .find(|(_id, incompat)| incompat.name == name)
            .map(|(id, _incompat)| id)
            .unwrap_or_else(|| panic!("the fixture should have an incompat named {name}"))
    }

    fn incompat_of(data: &Data, incompat: IncompatId) -> Incompatibility {
        data.get_inner_data()
            .params
            .incompats
            .incompat_map
            .get(&incompat)
            .expect("the fixture's incompat should be live")
            .clone()
    }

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

    fn week_pattern_by_name(data: &Data, name: &str) -> WeekPatternId {
        data.get_inner_data()
            .params
            .week_patterns
            .week_pattern_map
            .iter()
            .find(|(_id, pattern)| pattern.name == name)
            .map(|(id, _pattern)| id)
            .unwrap_or_else(|| panic!("the fixture should have a week pattern named {name}"))
    }

    /// Ids no document ever issued.
    fn dangling_incompat() -> IncompatId {
        unsafe { IncompatId::new(1u64 << 40) }
    }

    fn dangling_subject() -> SubjectId {
        unsafe { SubjectId::new(1u64 << 40) }
    }

    fn dangling_week_pattern() -> WeekPatternId {
        unsafe { WeekPatternId::new(1u64 << 40) }
    }

    /// Replays `ops` on a clone of `base`: the document a fixture expects,
    /// written as the elementary ops it expects to have landed.
    fn expected_document(base: &AppState<Data, String>, ops: Vec<Op>) -> AppState<Data, String> {
        let mut expected = base.clone();
        for op in ops {
            expected
                .apply(op, "Expected".into())
                .expect("each expected op lands in the order the cascade landed it");
        }

        expected
    }

    /// An incompat names only material that already exists, so nothing in the
    /// document can need repairing: the id comes back and the log stays empty.
    #[test]
    fn adding_an_incompat_creates_it_and_warns_about_nothing() {
        let base = hogwarts();
        let potions = subject_by_name(base.get_data(), "Potions");
        let even_weeks = week_pattern_by_name(base.get_data(), "Semaines paires");

        let mut new_incompat = incompat_of(
            base.get_data(),
            incompat_by_name(base.get_data(), "Lundi Midi"),
        );
        new_incompat.name = "Lundi Midi (potions)".into();
        new_incompat.subject_id = potions;
        new_incompat.week_pattern_id = Some(even_weeks);

        let mut session = CascadeSession::new(base.clone());
        let op = IncompatibilitiesUpdateOp::AddNewIncompat(new_incompat.clone());
        let new_id = op
            .apply_to_session(&mut session)
            .expect("the subject and the week pattern are both live");
        let (state, warnings) = session.commit(op.get_desc());

        let new_id = new_id.expect("adding an incompat returns the id it issued");
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(incompat_of(state.get_data(), new_id), new_incompat);
    }

    /// The edge this family is deliberately loose about: unlike a teacher, a
    /// slot, a balancing override or a group-list association, an incompat may
    /// name a subject that runs **no interrogations** — the subject is there to
    /// carry a schedule that blocks colles elsewhere, not to have colles of its
    /// own (`incompats::Incompatibility::subject_id`). The teacher family gets
    /// a typed rejection for exactly this shape; here it must simply land.
    #[test]
    fn an_incompat_may_name_a_subject_without_interrogations() {
        let base = hogwarts();
        let quidditch = subject_by_name(base.get_data(), "Entrainement de Quidditch");
        assert!(
            base.get_data()
                .get_inner_data()
                .params
                .subjects
                .find_subject(quidditch)
                .expect("just looked up by name")
                .parameters
                .interrogation_parameters
                .is_none(),
            "the fixture's Quidditch training should run no interrogations"
        );

        let mut on_quidditch = incompat_of(
            base.get_data(),
            incompat_by_name(base.get_data(), "Lundi Midi"),
        );
        on_quidditch.name = "Lundi Midi (quidditch)".into();
        on_quidditch.subject_id = quidditch;

        let mut session = CascadeSession::new(base.clone());
        let op = IncompatibilitiesUpdateOp::AddNewIncompat(on_quidditch.clone());
        let new_id = op
            .apply_to_session(&mut session)
            .expect("an incompat's subject needs no interrogations of its own");
        let (state, warnings) = session.commit(op.get_desc());

        let new_id = new_id.expect("adding an incompat returns the id it issued");
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(incompat_of(state.get_data(), new_id), on_quidditch);
    }

    /// Rewriting an incompat replaces its whole value; the material it used to
    /// name is not referenced by anything else it leaves behind, so again there
    /// is nothing to repair.
    #[test]
    fn updating_an_incompat_rewrites_it_and_warns_about_nothing() {
        let base = hogwarts();
        let tuesday = incompat_by_name(base.get_data(), "Mardi Midi");
        let odd_weeks = week_pattern_by_name(base.get_data(), "Semaines impaires");

        let mut every_other_tuesday = incompat_of(base.get_data(), tuesday);
        every_other_tuesday.week_pattern_id = Some(odd_weeks);

        let mut session = CascadeSession::new(base.clone());
        let op = IncompatibilitiesUpdateOp::UpdateIncompat(tuesday, every_other_tuesday.clone());
        let new_id = op
            .apply_to_session(&mut session)
            .expect("the incompat and the week pattern are both live");
        let (state, warnings) = session.commit(op.get_desc());

        assert_eq!(new_id, None, "an update creates nothing");
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![Op::Incompat(IncompatOp::Update(
                    tuesday,
                    every_other_tuesday
                ))],
            )
            .get_data(),
        );
    }

    /// The removal is the interesting empty log: deleting a teacher takes their
    /// slots with them, but nothing at all points at an incompat, so the single
    /// elementary op lands alone and the document is the base minus that one
    /// entry.
    #[test]
    fn deleting_an_incompat_takes_nothing_with_it() {
        let base = hogwarts();
        let wednesday = incompat_by_name(base.get_data(), "Mercredi Midi");

        let mut session = CascadeSession::new(base.clone());
        let op = IncompatibilitiesUpdateOp::DeleteIncompat(wednesday);
        let new_id = op
            .apply_to_session(&mut session)
            .expect("nothing stands in the way of removing an incompat");
        let (state, warnings) = session.commit(op.get_desc());

        assert_eq!(new_id, None, "a removal creates nothing");
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            state.get_data(),
            expected_document(&base, vec![Op::Incompat(IncompatOp::Remove(wednesday))]).get_data(),
        );
    }

    /// The state layer's own precheck, translated by the two ops that name an
    /// existing incompat. A rejected op changes nothing and logs nothing.
    #[test]
    fn a_dead_incompat_id_is_rejected_by_update_and_by_delete() {
        let base = hogwarts();
        let dangling = dangling_incompat();
        let monday = incompat_of(
            base.get_data(),
            incompat_by_name(base.get_data(), "Lundi Midi"),
        );

        let mut session = CascadeSession::new(base.clone());

        assert_eq!(
            IncompatibilitiesUpdateOp::UpdateIncompat(dangling, monday)
                .apply_to_session(&mut session)
                .unwrap_err(),
            IncompatibilitiesUpdateError::UpdateIncompat(UpdateIncompatError::InvalidIncompatId(
                dangling
            )),
        );
        assert_eq!(
            IncompatibilitiesUpdateOp::DeleteIncompat(dangling)
                .apply_to_session(&mut session)
                .unwrap_err(),
            IncompatibilitiesUpdateError::DeleteIncompat(DeleteIncompatError::InvalidIncompatId(
                dangling
            )),
        );

        assert_eq!(session.get_data(), base.get_data());
        let (_state, warnings) = session.commit("Rien".into());
        assert!(warnings.is_empty(), "nothing was applied: {warnings:?}");
    }

    /// A subject id the payload made up dangles the moment the op lands. No
    /// state holds that subject, so no repair can help — the map answers
    /// nothing, the engine convicts the op, and the scan turns the break back
    /// into the bad input it came from.
    #[test]
    fn a_dead_subject_id_is_rejected_on_add_and_on_update() {
        let base = hogwarts();
        let monday = incompat_by_name(base.get_data(), "Lundi Midi");
        let dangling = dangling_subject();

        let mut on_a_ghost_subject = incompat_of(base.get_data(), monday);
        on_a_ghost_subject.subject_id = dangling;

        let mut session = CascadeSession::new(base.clone());

        assert_eq!(
            IncompatibilitiesUpdateOp::AddNewIncompat(on_a_ghost_subject.clone())
                .apply_to_session(&mut session)
                .unwrap_err(),
            IncompatibilitiesUpdateError::AddNewIncompat(AddNewIncompatError::InvalidSubjectId(
                dangling
            )),
        );
        assert_eq!(
            IncompatibilitiesUpdateOp::UpdateIncompat(monday, on_a_ghost_subject)
                .apply_to_session(&mut session)
                .unwrap_err(),
            IncompatibilitiesUpdateError::UpdateIncompat(UpdateIncompatError::InvalidSubjectId(
                dangling
            )),
        );

        assert_eq!(session.get_data(), base.get_data());
    }

    /// The second edge, same route: a made-up week pattern id dangles from the
    /// payload and comes back as the input it was.
    #[test]
    fn a_dead_week_pattern_id_is_rejected_on_add_and_on_update() {
        let base = hogwarts();
        let monday = incompat_by_name(base.get_data(), "Lundi Midi");
        let dangling = dangling_week_pattern();

        let mut on_a_ghost_pattern = incompat_of(base.get_data(), monday);
        on_a_ghost_pattern.week_pattern_id = Some(dangling);

        let mut session = CascadeSession::new(base.clone());

        assert_eq!(
            IncompatibilitiesUpdateOp::AddNewIncompat(on_a_ghost_pattern.clone())
                .apply_to_session(&mut session)
                .unwrap_err(),
            IncompatibilitiesUpdateError::AddNewIncompat(
                AddNewIncompatError::InvalidWeekPatternId(dangling)
            ),
        );
        assert_eq!(
            IncompatibilitiesUpdateOp::UpdateIncompat(monday, on_a_ghost_pattern)
                .apply_to_session(&mut session)
                .unwrap_err(),
            IncompatibilitiesUpdateError::UpdateIncompat(
                UpdateIncompatError::InvalidWeekPatternId(dangling)
            ),
        );

        assert_eq!(session.get_data(), base.get_data());
    }

    /// Which break wins when a payload carries both is public API: the old
    /// validator checked the subject id before the week pattern id, and the two
    /// scans are copied in that order. The set the engine hands over holds both
    /// dangles at once, so only the scan order decides.
    #[test]
    fn a_payload_naming_two_ghosts_reports_the_subject_first() {
        let base = hogwarts();
        let monday = incompat_by_name(base.get_data(), "Lundi Midi");
        let dead_subject = dangling_subject();

        let mut on_two_ghosts = incompat_of(base.get_data(), monday);
        on_two_ghosts.subject_id = dead_subject;
        on_two_ghosts.week_pattern_id = Some(dangling_week_pattern());

        let mut session = CascadeSession::new(base.clone());

        assert_eq!(
            IncompatibilitiesUpdateOp::AddNewIncompat(on_two_ghosts.clone())
                .apply_to_session(&mut session)
                .unwrap_err(),
            IncompatibilitiesUpdateError::AddNewIncompat(AddNewIncompatError::InvalidSubjectId(
                dead_subject
            )),
        );
        assert_eq!(
            IncompatibilitiesUpdateOp::UpdateIncompat(monday, on_two_ghosts)
                .apply_to_session(&mut session)
                .unwrap_err(),
            IncompatibilitiesUpdateError::UpdateIncompat(UpdateIncompatError::InvalidSubjectId(
                dead_subject
            )),
        );

        assert_eq!(session.get_data(), base.get_data());
    }

    fn dangling_period() -> PeriodId {
        unsafe { PeriodId::new(1u64 << 40) }
    }

    fn dangling_student() -> StudentId {
        unsafe { StudentId::new(1u64 << 40) }
    }

    /// Finds `(period, assigned_student, incompat)` in `base` where
    /// `assigned_student` is assigned to `incompat.subject_id` on `period`.
    fn assigned_triple(data: &Data) -> (PeriodId, StudentId, IncompatId) {
        let params = &data.get_inner_data().params;
        for (incompat_id, incompat) in params.incompats.incompat_map.iter() {
            for period_id in params.periods.period_ids() {
                if let Some(students) = params.assignments.students(period_id, incompat.subject_id)
                    && let Some(&student_id) = students.iter().next()
                {
                    return (period_id, student_id, incompat_id);
                }
            }
        }
        panic!("hogwarts should have at least one student assigned to an incompat's subject");
    }

    /// Builds a state derived from `hogwarts()` with an explicit override set
    /// for `(period, student, incompat)` to `level`.
    fn hogwarts_with_override(
        level: IncompatLevel,
    ) -> (AppState<Data, String>, PeriodId, StudentId, IncompatId) {
        let base = hogwarts();
        let (period, student, incompat) = assigned_triple(base.get_data());
        let mut session = CascadeSession::new(base);
        let op = IncompatibilitiesUpdateOp::SetStudentLevel(period, student, incompat, Some(level));
        op.apply_to_session(&mut session)
            .expect("setting an override on an assigned student should succeed");
        let (state, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        (state, period, student, incompat)
    }

    #[test]
    fn set_student_level_stores_explicit_override_even_when_equal_to_default_and_clears_on_none() {
        let base = hogwarts();
        let (period, student, incompat) = assigned_triple(base.get_data());
        let default_level = incompat_of(base.get_data(), incompat).level;
        assert_eq!(default_level, IncompatLevel::Hard);

        // Setting an override equal to the default level stores it verbatim.
        let mut session = CascadeSession::new(base.clone());
        let set_hard = IncompatibilitiesUpdateOp::SetStudentLevel(
            period,
            student,
            incompat,
            Some(IncompatLevel::Hard),
        );
        assert_eq!(
            set_hard.get_desc(),
            "Modifier une exception d'incompatibilité"
        );
        let res = set_hard
            .apply_to_session(&mut session)
            .expect("setting override should succeed");
        assert_eq!(res, None);
        let (state_with_hard, warnings) = session.commit(set_hard.get_desc());
        assert!(warnings.is_empty());
        assert_eq!(
            state_with_hard
                .get_data()
                .get_inner_data()
                .params
                .incompats
                .overrides
                .get(&(period, student, incompat)),
            Some(&IncompatLevel::Hard),
            "override equal to default must still be stored verbatim"
        );

        // Changing the incompatibility's default level to Soft leaves the
        // explicit Hard override intact.
        let mut updated_incompat = incompat_of(state_with_hard.get_data(), incompat);
        updated_incompat.level = IncompatLevel::Soft;
        let mut session = CascadeSession::new(state_with_hard.clone());
        let update_op = IncompatibilitiesUpdateOp::UpdateIncompat(incompat, updated_incompat);
        update_op
            .apply_to_session(&mut session)
            .expect("updating default level should succeed");
        let (state_after_default_change, warnings) = session.commit(update_op.get_desc());
        assert!(warnings.is_empty());
        assert_eq!(
            state_after_default_change
                .get_data()
                .get_inner_data()
                .params
                .incompats
                .level_for(period, student, incompat),
            Some(IncompatLevel::Hard),
            "explicit override must survive default level change"
        );

        // Clearing with None removes the entry so level_for falls back to Soft.
        let mut session = CascadeSession::new(state_after_default_change.clone());
        let clear_op = IncompatibilitiesUpdateOp::SetStudentLevel(period, student, incompat, None);
        clear_op
            .apply_to_session(&mut session)
            .expect("clearing override should succeed");
        let (mut state_cleared, warnings) = session.commit(clear_op.get_desc());
        assert!(warnings.is_empty());
        assert!(
            state_cleared
                .get_data()
                .get_inner_data()
                .params
                .incompats
                .overrides
                .get(&(period, student, incompat))
                .is_none()
        );
        assert_eq!(
            state_cleared
                .get_data()
                .get_inner_data()
                .params
                .incompats
                .level_for(period, student, incompat),
            Some(IncompatLevel::Soft)
        );

        // Undo restores the explicit Hard override with the right label.
        assert_eq!(
            state_cleared.get_undo_name().map(String::as_str),
            Some("Modifier une exception d'incompatibilité")
        );
        state_cleared.undo().expect("undo should succeed");
        assert_eq!(
            state_cleared.get_data(),
            state_after_default_change.get_data()
        );
    }

    #[test]
    fn set_student_level_rejects_bad_ids_and_unassigned_student_for_some_and_none() {
        let base = hogwarts();
        let (period, assigned_student, incompat) = assigned_triple(base.get_data());
        let subject_id = incompat_of(base.get_data(), incompat).subject_id;

        // Unassign `assigned_student` from `subject_id` on `period` so we have
        // a guaranteed unassigned live student.
        let mut prep_session = CascadeSession::new(base.clone());
        AssignmentsUpdateOp::Assign(period, assigned_student, subject_id, false)
            .apply_to_session(&mut prep_session)
            .expect("unassigning student should succeed");
        let (state_unassigned, _) = prep_session.commit("Prep".into());

        for level in [Some(IncompatLevel::Soft), None] {
            let mut session = CascadeSession::new(state_unassigned.clone());

            assert_eq!(
                IncompatibilitiesUpdateOp::SetStudentLevel(
                    dangling_period(),
                    assigned_student,
                    incompat,
                    level
                )
                .apply_to_session(&mut session)
                .unwrap_err(),
                IncompatibilitiesUpdateError::SetStudentLevel(
                    SetStudentLevelError::InvalidPeriodId(dangling_period())
                ),
            );
            assert_eq!(
                IncompatibilitiesUpdateOp::SetStudentLevel(
                    period,
                    dangling_student(),
                    incompat,
                    level
                )
                .apply_to_session(&mut session)
                .unwrap_err(),
                IncompatibilitiesUpdateError::SetStudentLevel(
                    SetStudentLevelError::InvalidStudentId(dangling_student())
                ),
            );
            assert_eq!(
                IncompatibilitiesUpdateOp::SetStudentLevel(
                    period,
                    assigned_student,
                    dangling_incompat(),
                    level
                )
                .apply_to_session(&mut session)
                .unwrap_err(),
                IncompatibilitiesUpdateError::SetStudentLevel(
                    SetStudentLevelError::InvalidIncompatId(dangling_incompat())
                ),
            );
            assert_eq!(
                IncompatibilitiesUpdateOp::SetStudentLevel(
                    period,
                    assigned_student,
                    incompat,
                    level
                )
                .apply_to_session(&mut session)
                .unwrap_err(),
                IncompatibilitiesUpdateError::SetStudentLevel(
                    SetStudentLevelError::StudentNotAssigned(period, assigned_student, subject_id,)
                ),
            );
            assert_eq!(session.get_data(), state_unassigned.get_data());
        }
    }

    #[test]
    fn delete_incompat_cascades_clear_incompat_override_warning() {
        let (base, period, student, incompat) = hogwarts_with_override(IncompatLevel::Soft);

        let mut session = CascadeSession::new(base.clone());
        let op = IncompatibilitiesUpdateOp::DeleteIncompat(incompat);
        op.apply_to_session(&mut session)
            .expect("deleting incompat with override should cascade cleanly");
        let (state, warnings) = session.commit(op.get_desc());

        let fixes: Vec<Fix> = warnings.iter().map(|w| w.fix().clone()).collect();
        assert_eq!(
            fixes,
            vec![Fix::ClearIncompatOverride {
                period,
                student,
                incompat,
            }]
        );
        assert!(warnings[0].text(base.get_data()).is_ok());
        assert!(
            state
                .get_data()
                .get_inner_data()
                .params
                .incompats
                .overrides
                .is_empty()
        );
    }

    #[test]
    fn unassigning_student_cascades_clear_incompat_override_warning() {
        let (base, period, student, incompat) = hogwarts_with_override(IncompatLevel::NotEnforced);
        let subject_id = incompat_of(base.get_data(), incompat).subject_id;

        let mut session = CascadeSession::new(base.clone());
        let op = AssignmentsUpdateOp::Assign(period, student, subject_id, false);
        op.apply_to_session(&mut session)
            .expect("unassigning student should cascade cleanly");
        let (state, warnings) = session.commit(op.get_desc());

        let fixes: Vec<Fix> = warnings.iter().map(|w| w.fix().clone()).collect();
        assert_eq!(
            fixes,
            vec![Fix::ClearIncompatOverride {
                period,
                student,
                incompat,
            }]
        );
        assert!(warnings[0].text(base.get_data()).is_ok());
        assert!(
            state
                .get_data()
                .get_inner_data()
                .params
                .incompats
                .overrides
                .is_empty()
        );
    }

    #[test]
    fn excluding_period_on_student_cascades_clear_incompat_override_warning() {
        let (base, period, student, incompat) = hogwarts_with_override(IncompatLevel::Soft);
        let mut updated_student = base
            .get_data()
            .get_inner_data()
            .params
            .students
            .student_map
            .get(&student)
            .expect("student should exist")
            .clone();
        updated_student.excluded_periods.insert(period);

        let mut session = CascadeSession::new(base.clone());
        let op = StudentsUpdateOp::UpdateStudent(student, updated_student);
        op.apply_to_session(&mut session)
            .expect("excluding period on student should cascade cleanly");
        let (state, warnings) = session.commit(op.get_desc());

        let expected_fix = Fix::ClearIncompatOverride {
            period,
            student,
            incompat,
        };
        assert!(
            warnings.iter().any(|w| w.fix() == &expected_fix),
            "expected ClearIncompatOverride in warnings: {warnings:?}"
        );
        for w in &warnings {
            assert!(w.text(base.get_data()).is_ok());
        }
        assert!(
            state
                .get_data()
                .get_inner_data()
                .params
                .incompats
                .overrides
                .is_empty()
        );
    }

    #[test]
    fn deleting_period_cascades_clear_incompat_override_warning() {
        let (base, period, student, incompat) = hogwarts_with_override(IncompatLevel::Soft);

        let mut session = CascadeSession::new(base.clone());
        let op = GeneralPlanningUpdateOp::DeletePeriodAndWeeks(period);
        op.apply_to_session(&mut session)
            .expect("deleting period should cascade cleanly");
        let (state, warnings) = session.commit(op.get_desc());

        let expected_fix = Fix::ClearIncompatOverride {
            period,
            student,
            incompat,
        };
        assert!(
            warnings.iter().any(|w| w.fix() == &expected_fix),
            "expected ClearIncompatOverride in warnings: {warnings:?}"
        );
        for w in &warnings {
            assert!(w.text(base.get_data()).is_ok());
        }
        assert!(
            state
                .get_data()
                .get_inner_data()
                .params
                .incompats
                .overrides
                .is_empty()
        );
    }

    #[test]
    fn updating_incompat_subject_cascades_clear_incompat_override_warning() {
        let (base, period, student, incompat) = hogwarts_with_override(IncompatLevel::Soft);
        let original = incompat_of(base.get_data(), incompat);

        // Pick a subject where `student` is NOT assigned on `period`.
        let other_subject = base
            .get_data()
            .get_inner_data()
            .params
            .subjects
            .ordered_subject_list
            .keys()
            .find(|&s| {
                s != original.subject_id
                    && !base
                        .get_data()
                        .get_inner_data()
                        .params
                        .assignments
                        .students(period, s)
                        .is_some_and(|set| set.contains(&student))
            })
            .expect("hogwarts should have a subject where the student is not assigned");

        let mut moved = original;
        moved.subject_id = other_subject;

        let mut session = CascadeSession::new(base.clone());
        let op = IncompatibilitiesUpdateOp::UpdateIncompat(incompat, moved);
        op.apply_to_session(&mut session)
            .expect("moving incompat to another subject should cascade cleanly");
        let (state, warnings) = session.commit(op.get_desc());

        let fixes: Vec<Fix> = warnings.iter().map(|w| w.fix().clone()).collect();
        assert_eq!(
            fixes,
            vec![Fix::ClearIncompatOverride {
                period,
                student,
                incompat,
            }]
        );
        assert!(warnings[0].text(base.get_data()).is_ok());
        assert!(
            state
                .get_data()
                .get_inner_data()
                .params
                .incompats
                .overrides
                .is_empty()
        );
    }

    fn period_at(data: &Data, index: usize) -> PeriodId {
        data.get_inner_data()
            .params
            .periods
            .period_ids()
            .nth(index)
            .unwrap_or_else(|| panic!("hogwarts should have at least {} periods", index + 1))
    }

    /// Returns `(incompat, two_students)` where both students are assigned to
    /// `incompat.subject_id` on both `p0` and `p1`.
    fn incompat_with_two_students_across_periods(
        data: &Data,
        p0: PeriodId,
        p1: PeriodId,
    ) -> (IncompatId, StudentId, StudentId) {
        let params = &data.get_inner_data().params;
        for (incompat_id, incompat) in params.incompats.incompat_map.iter() {
            let (Some(s0), Some(s1)) = (
                params.assignments.students(p0, incompat.subject_id),
                params.assignments.students(p1, incompat.subject_id),
            ) else {
                continue;
            };
            let mut common = s0.intersection(s1).copied();
            if let (Some(a), Some(b)) = (common.next(), common.next()) {
                return (incompat_id, a, b);
            }
        }
        panic!("hogwarts should have an incompat with two students assigned on both periods");
    }

    fn set_override_checked(
        state: AppState<Data, String>,
        period: PeriodId,
        student: StudentId,
        incompat: IncompatId,
        level: Option<IncompatLevel>,
    ) -> AppState<Data, String> {
        let mut session = CascadeSession::new(state);
        let op = IncompatibilitiesUpdateOp::SetStudentLevel(period, student, incompat, level);
        op.apply_to_session(&mut session)
            .expect("setting override in test setup should succeed");
        let (next, warnings) = session.commit(op.get_desc());
        assert!(
            warnings.is_empty(),
            "setup should not cascade: {warnings:?}"
        );
        next
    }

    /// Returns `(incompat_a, incompat_b, alice, bob)` where both students are
    /// assigned to both incompats' subjects on all three periods `p0`, `p1`, `p2`.
    fn two_incompats_and_two_students_across_three_periods(
        data: &Data,
        p0: PeriodId,
        p1: PeriodId,
        p2: PeriodId,
    ) -> (IncompatId, IncompatId, StudentId, StudentId) {
        let params = &data.get_inner_data().params;
        let incompats: Vec<_> = params
            .incompats
            .incompat_map
            .iter()
            .map(|(id, inc)| (id, inc.subject_id))
            .collect();
        for i in 0..incompats.len() {
            for j in (i + 1)..incompats.len() {
                let (inc_a, subj_a) = incompats[i];
                let (inc_b, subj_b) = incompats[j];
                let sets = [
                    params.assignments.students(p0, subj_a),
                    params.assignments.students(p1, subj_a),
                    params.assignments.students(p2, subj_a),
                    params.assignments.students(p0, subj_b),
                    params.assignments.students(p1, subj_b),
                    params.assignments.students(p2, subj_b),
                ];
                let Some(first) = sets[0] else {
                    continue;
                };
                let mut common = first.iter().copied().filter(|student| {
                    sets[1..]
                        .iter()
                        .all(|s| s.is_some_and(|set| set.contains(student)))
                });
                if let (Some(a), Some(b)) = (common.next(), common.next()) {
                    return (inc_a, inc_b, a, b);
                }
            }
        }
        panic!(
            "hogwarts should have two incompats with two students assigned on all three periods"
        );
    }

    #[test]
    fn duplicate_period_overrides_copies_eligible_verbatim_to_single_target() {
        let base = hogwarts();
        let p0 = period_at(base.get_data(), 0);
        let p1 = period_at(base.get_data(), 1);
        let (incompat, alice, bob) =
            incompat_with_two_students_across_periods(base.get_data(), p0, p1);
        assert_eq!(
            incompat_of(base.get_data(), incompat).level,
            IncompatLevel::Hard
        );

        // Include an explicit Hard override equal to the incompat's default.
        let state = set_override_checked(base, p0, alice, incompat, Some(IncompatLevel::Hard));
        let state = set_override_checked(state, p0, bob, incompat, Some(IncompatLevel::Soft));

        let op = IncompatibilitiesUpdateOp::DuplicatePeriodOverrides(
            p0,
            std::collections::BTreeSet::from([p1]),
        );
        assert_eq!(
            op.get_desc(),
            "Dupliquer les exceptions d'incompatibilités d'une période"
        );

        let mut session = CascadeSession::new(state);
        let res = op
            .apply_to_session(&mut session)
            .expect("duplicating to a single target period should succeed");
        assert_eq!(res, None);
        let (after, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");

        assert_eq!(
            after.get_undo_name().map(String::as_str),
            Some("Dupliquer les exceptions d'incompatibilités d'une période")
        );

        let overrides = &after.get_data().get_inner_data().params.incompats.overrides;
        assert_eq!(
            overrides.get(&(p1, alice, incompat)),
            Some(&IncompatLevel::Hard)
        );
        assert_eq!(
            overrides.get(&(p1, bob, incompat)),
            Some(&IncompatLevel::Soft)
        );
        // Source period's overrides remain intact.
        assert_eq!(
            overrides.get(&(p0, alice, incompat)),
            Some(&IncompatLevel::Hard)
        );
        assert_eq!(
            overrides.get(&(p0, bob, incompat)),
            Some(&IncompatLevel::Soft)
        );
    }

    #[test]
    fn duplicate_period_overrides_copies_to_multiple_targets_replaces_stale_and_undoes_in_one_step()
    {
        let base = hogwarts();
        let p0 = period_at(base.get_data(), 0);
        let p1 = period_at(base.get_data(), 1);
        let p2 = period_at(base.get_data(), 2);
        let (incompat, _, alice, bob) =
            two_incompats_and_two_students_across_three_periods(base.get_data(), p0, p1, p2);
        let subject_id = incompat_of(base.get_data(), incompat).subject_id;

        // Source p0 has Alice -> Soft and Bob -> NotEnforced.
        let state = set_override_checked(base, p0, alice, incompat, Some(IncompatLevel::Soft));
        let state =
            set_override_checked(state, p0, bob, incompat, Some(IncompatLevel::NotEnforced));
        // Target p1 has stale Alice -> Hard and Bob is unassigned on p1.
        let state = set_override_checked(state, p1, alice, incompat, Some(IncompatLevel::Hard));
        let mut prep = CascadeSession::new(state);
        AssignmentsUpdateOp::Assign(p1, bob, subject_id, false)
            .apply_to_session(&mut prep)
            .expect("unassigning bob on p1 should succeed");
        let (state, _) = prep.commit("Prep".into());
        // Target p2 has stale Bob -> Hard.
        let before = set_override_checked(state, p2, bob, incompat, Some(IncompatLevel::Hard));

        let op = IncompatibilitiesUpdateOp::DuplicatePeriodOverrides(
            p0,
            std::collections::BTreeSet::from([p1, p2]),
        );
        let mut session = CascadeSession::new(before.clone());
        op.apply_to_session(&mut session)
            .expect("duplicating to multiple targets should succeed");
        let (mut after, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");

        let overrides = &after.get_data().get_inner_data().params.incompats.overrides;
        assert_eq!(
            overrides.get(&(p1, alice, incompat)),
            Some(&IncompatLevel::Soft)
        );
        assert_eq!(overrides.get(&(p1, bob, incompat)), None);
        assert_eq!(
            overrides.get(&(p2, alice, incompat)),
            Some(&IncompatLevel::Soft)
        );
        assert_eq!(
            overrides.get(&(p2, bob, incompat)),
            Some(&IncompatLevel::NotEnforced)
        );
        assert!(Data::from_inner_data(after.get_data().get_inner_data().clone()).is_ok());

        // One single undo restores both target periods.
        after.undo().expect("single undo should succeed");
        assert_eq!(after.get_data(), before.get_data());
    }

    #[test]
    fn duplicate_period_overrides_skips_subjects_excluded_on_target_period() {
        let base = hogwarts();
        let p0 = period_at(base.get_data(), 0);
        let p1 = period_at(base.get_data(), 1);
        let (incompat, alice, bob) =
            incompat_with_two_students_across_periods(base.get_data(), p0, p1);
        let subject_id = incompat_of(base.get_data(), incompat).subject_id;

        let state = set_override_checked(base, p0, alice, incompat, Some(IncompatLevel::Soft));
        let state = set_override_checked(state, p0, bob, incompat, Some(IncompatLevel::Hard));

        // Exclude the subject on target period p1 (which also clears its p1 assignment row).
        let mut prep = CascadeSession::new(state);
        SubjectsUpdateOp::UpdatePeriodStatus(subject_id, p1, false)
            .apply_to_session(&mut prep)
            .expect("excluding subject on p1 should succeed");
        let (state, _) = prep.commit("Prep".into());

        let op = IncompatibilitiesUpdateOp::DuplicatePeriodOverrides(
            p0,
            std::collections::BTreeSet::from([p1]),
        );
        let mut session = CascadeSession::new(state);
        op.apply_to_session(&mut session)
            .expect("duplicating should skip excluded subject cleanly");
        let (after, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");

        let overrides = &after.get_data().get_inner_data().params.incompats.overrides;
        assert_eq!(overrides.get(&(p1, alice, incompat)), None);
        assert_eq!(overrides.get(&(p1, bob, incompat)), None);
        assert_eq!(
            overrides.get(&(p0, alice, incompat)),
            Some(&IncompatLevel::Soft)
        );
        assert_eq!(
            overrides.get(&(p0, bob, incompat)),
            Some(&IncompatLevel::Hard)
        );
        assert!(Data::from_inner_data(after.get_data().get_inner_data().clone()).is_ok());
    }

    #[test]
    fn duplicate_period_overrides_clears_from_empty_source_and_allows_empty_targets_and_noop_repeat()
     {
        let base = hogwarts();
        let p0 = period_at(base.get_data(), 0);
        let p1 = period_at(base.get_data(), 1);
        let (incompat, alice, _) =
            incompat_with_two_students_across_periods(base.get_data(), p0, p1);

        // Empty targets set is a valid no-op.
        let state = set_override_checked(base, p1, alice, incompat, Some(IncompatLevel::Soft));
        let empty_targets_op = IncompatibilitiesUpdateOp::DuplicatePeriodOverrides(
            p0,
            std::collections::BTreeSet::new(),
        );
        let mut session = CascadeSession::new(state.clone());
        empty_targets_op
            .apply_to_session(&mut session)
            .expect("empty targets should be a valid no-op");
        let (after_noop, warnings) = session.commit(empty_targets_op.get_desc());
        assert!(warnings.is_empty());
        assert_eq!(after_noop.get_data(), state.get_data());

        // Copying from empty p0 clears p1.
        let op = IncompatibilitiesUpdateOp::DuplicatePeriodOverrides(
            p0,
            std::collections::BTreeSet::from([p1]),
        );
        let mut session = CascadeSession::new(state);
        op.apply_to_session(&mut session)
            .expect("copying from empty source period should clear target");
        let (after_clear, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert!(
            after_clear
                .get_data()
                .get_inner_data()
                .params
                .incompats
                .overrides
                .is_empty()
        );

        // Repeated copy with identical non-empty overrides succeeds as a no-op.
        let state_non_empty = set_override_checked(
            after_clear,
            p0,
            alice,
            incompat,
            Some(IncompatLevel::NotEnforced),
        );
        let mut session = CascadeSession::new(state_non_empty);
        op.apply_to_session(&mut session)
            .expect("first copy succeeds");
        let (copied_once, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty());

        let mut session = CascadeSession::new(copied_once.clone());
        op.apply_to_session(&mut session)
            .expect("second identical copy succeeds");
        let (copied_twice, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty());
        assert_eq!(copied_twice.get_data(), copied_once.get_data());
    }

    #[test]
    fn duplicate_period_overrides_rejects_invalid_source_invalid_target_and_source_in_targets() {
        let base = hogwarts();
        let p0 = period_at(base.get_data(), 0);
        let p1 = period_at(base.get_data(), 1);
        let dangling = dangling_period();
        let (incompat, alice, _) =
            incompat_with_two_students_across_periods(base.get_data(), p0, p1);
        let state = set_override_checked(base, p0, alice, incompat, Some(IncompatLevel::Soft));

        let mut session = CascadeSession::new(state.clone());

        assert_eq!(
            IncompatibilitiesUpdateOp::DuplicatePeriodOverrides(
                dangling,
                std::collections::BTreeSet::from([p1]),
            )
            .apply_to_session(&mut session)
            .unwrap_err(),
            IncompatibilitiesUpdateError::DuplicatePeriodOverrides(
                DuplicatePeriodOverridesError::InvalidPeriodId(dangling)
            ),
        );
        // Invalid source is rejected even when targets is empty.
        assert_eq!(
            IncompatibilitiesUpdateOp::DuplicatePeriodOverrides(
                dangling,
                std::collections::BTreeSet::new(),
            )
            .apply_to_session(&mut session)
            .unwrap_err(),
            IncompatibilitiesUpdateError::DuplicatePeriodOverrides(
                DuplicatePeriodOverridesError::InvalidPeriodId(dangling)
            ),
        );
        assert_eq!(
            IncompatibilitiesUpdateOp::DuplicatePeriodOverrides(
                p0,
                std::collections::BTreeSet::from([p1, dangling]),
            )
            .apply_to_session(&mut session)
            .unwrap_err(),
            IncompatibilitiesUpdateError::DuplicatePeriodOverrides(
                DuplicatePeriodOverridesError::InvalidPeriodId(dangling)
            ),
        );
        assert_eq!(
            IncompatibilitiesUpdateOp::DuplicatePeriodOverrides(
                p0,
                std::collections::BTreeSet::from([p0, p1]),
            )
            .apply_to_session(&mut session)
            .unwrap_err(),
            IncompatibilitiesUpdateError::DuplicatePeriodOverrides(
                DuplicatePeriodOverridesError::SourceInTargets(p0)
            ),
        );

        assert_eq!(session.get_data(), state.get_data());
    }

    #[test]
    fn set_student_levels_all_periods_sets_and_clears_respecting_enrollment_in_one_undo_slot() {
        let base = hogwarts();
        let p0 = period_at(base.get_data(), 0);
        let p1 = period_at(base.get_data(), 1);
        let p2 = period_at(base.get_data(), 2);
        let (inc_a, inc_b, alice, bob) =
            two_incompats_and_two_students_across_three_periods(base.get_data(), p0, p1, p2);
        let subj_a = incompat_of(base.get_data(), inc_a).subject_id;

        // Unassign Alice from inc_a's subject on p1 so p1 must be skipped for inc_a.
        let mut prep = CascadeSession::new(base);
        AssignmentsUpdateOp::Assign(p1, alice, subj_a, false)
            .apply_to_session(&mut prep)
            .expect("unassigning alice on p1 should succeed");
        let (state, _) = prep.commit("Prep".into());

        // Seed pre-existing overrides: Alice has inc_b on p0 and p2 (to be cleared),
        // and Bob has inc_a on p0 (must remain untouched).
        let state = set_override_checked(state, p0, alice, inc_b, Some(IncompatLevel::Soft));
        let state = set_override_checked(state, p2, alice, inc_b, Some(IncompatLevel::Hard));
        let before = set_override_checked(state, p0, bob, inc_a, Some(IncompatLevel::NotEnforced));

        let op = IncompatibilitiesUpdateOp::SetStudentLevelsAllPeriods(
            alice,
            std::collections::BTreeMap::from([(inc_a, Some(IncompatLevel::Soft)), (inc_b, None)]),
        );
        assert_eq!(
            op.get_desc(),
            "Modifier les exceptions d'incompatibilités d'un élève"
        );

        let mut session = CascadeSession::new(before.clone());
        let res = op
            .apply_to_session(&mut session)
            .expect("setting student levels across all periods should succeed");
        assert_eq!(res, None);
        let (mut after, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");

        let overrides = &after.get_data().get_inner_data().params.incompats.overrides;
        assert_eq!(
            overrides.get(&(p0, alice, inc_a)),
            Some(&IncompatLevel::Soft)
        );
        assert_eq!(
            overrides.get(&(p1, alice, inc_a)),
            None,
            "unassigned period p1 must be skipped"
        );
        assert_eq!(
            overrides.get(&(p2, alice, inc_a)),
            Some(&IncompatLevel::Soft)
        );
        assert_eq!(overrides.get(&(p0, alice, inc_b)), None);
        assert_eq!(overrides.get(&(p1, alice, inc_b)), None);
        assert_eq!(overrides.get(&(p2, alice, inc_b)), None);
        assert_eq!(
            overrides.get(&(p0, bob, inc_a)),
            Some(&IncompatLevel::NotEnforced),
            "other student's overrides must remain untouched"
        );
        assert!(Data::from_inner_data(after.get_data().get_inner_data().clone()).is_ok());

        // Empty map is a valid no-op.
        let noop = IncompatibilitiesUpdateOp::SetStudentLevelsAllPeriods(
            alice,
            std::collections::BTreeMap::new(),
        );
        let mut session = CascadeSession::new(after.clone());
        noop.apply_to_session(&mut session)
            .expect("empty map should be a valid no-op");
        let (after_noop, warnings) = session.commit(noop.get_desc());
        assert!(warnings.is_empty());
        assert_eq!(after_noop.get_data(), after.get_data());

        // Single undo restores the whole pre-op state.
        after.undo().expect("single undo should succeed");
        assert_eq!(after.get_data(), before.get_data());
    }

    #[test]
    fn set_student_levels_all_periods_rejects_invalid_ids() {
        let base = hogwarts();
        let (_, alice, incompat) = assigned_triple(base.get_data());
        let bad_student = dangling_student();
        let bad_incompat = dangling_incompat();

        let mut session = CascadeSession::new(base.clone());
        assert_eq!(
            IncompatibilitiesUpdateOp::SetStudentLevelsAllPeriods(
                bad_student,
                std::collections::BTreeMap::from([(incompat, Some(IncompatLevel::Soft))]),
            )
            .apply_to_session(&mut session)
            .unwrap_err(),
            IncompatibilitiesUpdateError::SetStudentLevelsAllPeriods(
                SetStudentLevelsAllPeriodsError::InvalidStudentId(bad_student)
            ),
        );
        assert_eq!(
            IncompatibilitiesUpdateOp::SetStudentLevelsAllPeriods(
                alice,
                std::collections::BTreeMap::from([
                    (incompat, Some(IncompatLevel::Soft)),
                    (bad_incompat, None),
                ]),
            )
            .apply_to_session(&mut session)
            .unwrap_err(),
            IncompatibilitiesUpdateError::SetStudentLevelsAllPeriods(
                SetStudentLevelsAllPeriodsError::InvalidIncompatId(bad_incompat)
            ),
        );
        assert_eq!(session.get_data(), base.get_data());
    }

    #[test]
    fn clear_student_period_overrides_clears_matching_entries_handles_noop_and_rejects_bad_ids() {
        let base = hogwarts();
        let p0 = period_at(base.get_data(), 0);
        let p1 = period_at(base.get_data(), 1);
        let p2 = period_at(base.get_data(), 2);
        let (inc_a, inc_b, alice, bob) =
            two_incompats_and_two_students_across_three_periods(base.get_data(), p0, p1, p2);

        let state = set_override_checked(base.clone(), p0, alice, inc_a, Some(IncompatLevel::Soft));
        let state = set_override_checked(state, p0, alice, inc_b, Some(IncompatLevel::NotEnforced));
        let state = set_override_checked(state, p1, alice, inc_a, Some(IncompatLevel::Hard));
        let before = set_override_checked(state, p0, bob, inc_a, Some(IncompatLevel::Soft));

        let op = IncompatibilitiesUpdateOp::ClearStudentPeriodOverrides(p0, alice);
        assert_eq!(
            op.get_desc(),
            "Effacer les exceptions d'incompatibilités d'un élève sur une période"
        );
        let mut session = CascadeSession::new(before.clone());
        let res = op
            .apply_to_session(&mut session)
            .expect("clearing student period overrides should succeed");
        assert_eq!(res, None);
        let (mut after, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty());

        let overrides = &after.get_data().get_inner_data().params.incompats.overrides;
        assert_eq!(overrides.get(&(p0, alice, inc_a)), None);
        assert_eq!(overrides.get(&(p0, alice, inc_b)), None);
        assert_eq!(
            overrides.get(&(p1, alice, inc_a)),
            Some(&IncompatLevel::Hard)
        );
        assert_eq!(overrides.get(&(p0, bob, inc_a)), Some(&IncompatLevel::Soft));

        // No-op when nothing matches.
        let mut session = CascadeSession::new(after.clone());
        op.apply_to_session(&mut session)
            .expect("repeating clear should be a no-op");
        let (after_noop, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty());
        assert_eq!(after_noop.get_data(), after.get_data());

        // Single undo restores both cleared overrides.
        after.undo().expect("undo should succeed");
        assert_eq!(after.get_data(), before.get_data());

        // Rejects invalid period id and invalid student id.
        let mut session = CascadeSession::new(base.clone());
        assert_eq!(
            IncompatibilitiesUpdateOp::ClearStudentPeriodOverrides(dangling_period(), alice)
                .apply_to_session(&mut session)
                .unwrap_err(),
            IncompatibilitiesUpdateError::ClearStudentPeriodOverrides(
                ClearStudentPeriodOverridesError::InvalidPeriodId(dangling_period())
            ),
        );
        assert_eq!(
            IncompatibilitiesUpdateOp::ClearStudentPeriodOverrides(p0, dangling_student())
                .apply_to_session(&mut session)
                .unwrap_err(),
            IncompatibilitiesUpdateError::ClearStudentPeriodOverrides(
                ClearStudentPeriodOverridesError::InvalidStudentId(dangling_student())
            ),
        );
        assert_eq!(session.get_data(), base.get_data());
    }

    #[test]
    fn clear_student_all_overrides_clears_all_periods_handles_noop_and_rejects_bad_student() {
        let base = hogwarts();
        let p0 = period_at(base.get_data(), 0);
        let p1 = period_at(base.get_data(), 1);
        let p2 = period_at(base.get_data(), 2);
        let (inc_a, inc_b, alice, bob) =
            two_incompats_and_two_students_across_three_periods(base.get_data(), p0, p1, p2);

        let state = set_override_checked(base.clone(), p0, alice, inc_a, Some(IncompatLevel::Soft));
        let state = set_override_checked(state, p1, alice, inc_b, Some(IncompatLevel::NotEnforced));
        let before = set_override_checked(state, p0, bob, inc_a, Some(IncompatLevel::Hard));

        let op = IncompatibilitiesUpdateOp::ClearStudentAllOverrides(alice);
        assert_eq!(
            op.get_desc(),
            "Effacer toutes les exceptions d'incompatibilités d'un élève"
        );
        let mut session = CascadeSession::new(before.clone());
        let res = op
            .apply_to_session(&mut session)
            .expect("clearing all overrides for student should succeed");
        assert_eq!(res, None);
        let (mut after, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty());

        let overrides = &after.get_data().get_inner_data().params.incompats.overrides;
        assert_eq!(overrides.get(&(p0, alice, inc_a)), None);
        assert_eq!(overrides.get(&(p1, alice, inc_b)), None);
        assert_eq!(overrides.get(&(p0, bob, inc_a)), Some(&IncompatLevel::Hard));

        // No-op when already cleared.
        let mut session = CascadeSession::new(after.clone());
        op.apply_to_session(&mut session)
            .expect("repeating clear should be a no-op");
        let (after_noop, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty());
        assert_eq!(after_noop.get_data(), after.get_data());

        // Single undo restores all cleared overrides.
        after.undo().expect("undo should succeed");
        assert_eq!(after.get_data(), before.get_data());

        // Rejects invalid student id.
        let mut session = CascadeSession::new(base.clone());
        assert_eq!(
            IncompatibilitiesUpdateOp::ClearStudentAllOverrides(dangling_student())
                .apply_to_session(&mut session)
                .unwrap_err(),
            IncompatibilitiesUpdateError::ClearStudentAllOverrides(
                ClearStudentAllOverridesError::InvalidStudentId(dangling_student())
            ),
        );
        assert_eq!(session.get_data(), base.get_data());
    }

    #[test]
    fn clear_period_overrides_clears_matching_period_handles_noop_and_rejects_bad_period() {
        let base = hogwarts();
        let p0 = period_at(base.get_data(), 0);
        let p1 = period_at(base.get_data(), 1);
        let p2 = period_at(base.get_data(), 2);
        let (inc_a, inc_b, alice, bob) =
            two_incompats_and_two_students_across_three_periods(base.get_data(), p0, p1, p2);

        let state = set_override_checked(base.clone(), p0, alice, inc_a, Some(IncompatLevel::Soft));
        let state = set_override_checked(state, p0, bob, inc_b, Some(IncompatLevel::NotEnforced));
        let before = set_override_checked(state, p1, alice, inc_a, Some(IncompatLevel::Hard));

        let op = IncompatibilitiesUpdateOp::ClearPeriodOverrides(p0);
        assert_eq!(
            op.get_desc(),
            "Effacer les exceptions d'incompatibilités d'une période"
        );
        let mut session = CascadeSession::new(before.clone());
        let res = op
            .apply_to_session(&mut session)
            .expect("clearing period overrides should succeed");
        assert_eq!(res, None);
        let (mut after, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty());

        let overrides = &after.get_data().get_inner_data().params.incompats.overrides;
        assert_eq!(overrides.get(&(p0, alice, inc_a)), None);
        assert_eq!(overrides.get(&(p0, bob, inc_b)), None);
        assert_eq!(
            overrides.get(&(p1, alice, inc_a)),
            Some(&IncompatLevel::Hard)
        );

        // No-op when period has no overrides.
        let mut session = CascadeSession::new(after.clone());
        op.apply_to_session(&mut session)
            .expect("repeating clear should be a no-op");
        let (after_noop, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty());
        assert_eq!(after_noop.get_data(), after.get_data());

        // Single undo restores all cleared overrides.
        after.undo().expect("undo should succeed");
        assert_eq!(after.get_data(), before.get_data());

        // Rejects invalid period id.
        let mut session = CascadeSession::new(base.clone());
        assert_eq!(
            IncompatibilitiesUpdateOp::ClearPeriodOverrides(dangling_period())
                .apply_to_session(&mut session)
                .unwrap_err(),
            IncompatibilitiesUpdateError::ClearPeriodOverrides(
                ClearPeriodOverridesError::InvalidPeriodId(dangling_period())
            ),
        );
        assert_eq!(session.get_data(), base.get_data());
    }

    #[test]
    fn clear_all_overrides_clears_entire_map_and_handles_empty_noop() {
        let base = hogwarts();
        let p0 = period_at(base.get_data(), 0);
        let p1 = period_at(base.get_data(), 1);
        let p2 = period_at(base.get_data(), 2);
        let (inc_a, inc_b, alice, bob) =
            two_incompats_and_two_students_across_three_periods(base.get_data(), p0, p1, p2);

        let op = IncompatibilitiesUpdateOp::ClearAllOverrides;
        assert_eq!(
            op.get_desc(),
            "Effacer toutes les exceptions d'incompatibilités"
        );

        // No-op when already empty.
        let mut session = CascadeSession::new(base.clone());
        let res = op
            .apply_to_session(&mut session)
            .expect("clearing empty overrides should succeed");
        assert_eq!(res, None);
        let (after_noop, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty());
        assert_eq!(after_noop.get_data(), base.get_data());

        let state = set_override_checked(base, p0, alice, inc_a, Some(IncompatLevel::Soft));
        let before = set_override_checked(state, p1, bob, inc_b, Some(IncompatLevel::NotEnforced));

        let mut session = CascadeSession::new(before.clone());
        op.apply_to_session(&mut session)
            .expect("clearing all overrides should succeed");
        let (mut after, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty());
        assert!(
            after
                .get_data()
                .get_inner_data()
                .params
                .incompats
                .overrides
                .is_empty()
        );

        // Single undo restores all cleared overrides.
        after.undo().expect("undo should succeed");
        assert_eq!(after.get_data(), before.get_data());
    }

    #[test]
    fn set_student_period_levels_sets_and_clears_multiple_incompats_in_one_undo_slot() {
        let base = hogwarts();
        let p0 = period_at(base.get_data(), 0);
        let p1 = period_at(base.get_data(), 1);
        let p2 = period_at(base.get_data(), 2);
        let (inc_a, inc_b, alice, bob) =
            two_incompats_and_two_students_across_three_periods(base.get_data(), p0, p1, p2);

        // Seed pre-existing overrides:
        // - (p0, alice, inc_b) = Soft (will be cleared to None)
        // - (p1, alice, inc_a) = NotEnforced (other period -> must remain untouched)
        // - (p0, bob, inc_a) = Soft (other student -> must remain untouched)
        let state = set_override_checked(base, p0, alice, inc_b, Some(IncompatLevel::Soft));
        let state = set_override_checked(state, p1, alice, inc_a, Some(IncompatLevel::NotEnforced));
        let before = set_override_checked(state, p0, bob, inc_a, Some(IncompatLevel::Soft));

        // Explicitly set inc_a to Hard (even if equal to default) and clear inc_b.
        let op = IncompatibilitiesUpdateOp::SetStudentPeriodLevels(
            p0,
            alice,
            std::collections::BTreeMap::from([(inc_a, Some(IncompatLevel::Hard)), (inc_b, None)]),
        );
        assert_eq!(
            op.get_desc(),
            "Modifier les exceptions d'incompatibilités d'un élève sur une période"
        );

        let mut session = CascadeSession::new(before.clone());
        let res = op
            .apply_to_session(&mut session)
            .expect("setting student period levels should succeed");
        assert_eq!(res, None);
        let (mut after, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");

        assert_eq!(
            after.get_undo_name().map(String::as_str),
            Some("Modifier les exceptions d'incompatibilités d'un élève sur une période")
        );

        let overrides = &after.get_data().get_inner_data().params.incompats.overrides;
        assert_eq!(
            overrides.get(&(p0, alice, inc_a)),
            Some(&IncompatLevel::Hard)
        );
        assert_eq!(overrides.get(&(p0, alice, inc_b)), None);
        assert_eq!(
            overrides.get(&(p1, alice, inc_a)),
            Some(&IncompatLevel::NotEnforced),
            "other period must remain untouched"
        );
        assert_eq!(
            overrides.get(&(p0, bob, inc_a)),
            Some(&IncompatLevel::Soft),
            "other student must remain untouched"
        );
        assert!(Data::from_inner_data(after.get_data().get_inner_data().clone()).is_ok());

        // Empty map is a valid no-op.
        let empty_op = IncompatibilitiesUpdateOp::SetStudentPeriodLevels(
            p0,
            alice,
            std::collections::BTreeMap::new(),
        );
        let mut session = CascadeSession::new(after.clone());
        empty_op
            .apply_to_session(&mut session)
            .expect("empty map should be a valid no-op");
        let (after_empty, warnings) = session.commit(empty_op.get_desc());
        assert!(warnings.is_empty());
        assert_eq!(after_empty.get_data(), after.get_data());

        // Repeating unchanged values is a valid no-op.
        let mut session = CascadeSession::new(after.clone());
        op.apply_to_session(&mut session)
            .expect("unchanged values should be a valid no-op");
        let (after_unchanged, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty());
        assert_eq!(after_unchanged.get_data(), after.get_data());

        // Single undo restores both inc_a and inc_b on p0.
        after.undo().expect("single undo should succeed");
        assert_eq!(after.get_data(), before.get_data());
    }

    #[test]
    fn set_student_period_levels_rejects_bad_ids_and_unassigned_student_atomically() {
        let base = hogwarts();
        let p0 = period_at(base.get_data(), 0);
        let (_, alice, assigned_inc) = assigned_triple(base.get_data());
        let assigned_subj = incompat_of(base.get_data(), assigned_inc).subject_id;

        // Ensure Alice is assigned to `assigned_subj` on p0.
        let mut prep = CascadeSession::new(base);
        AssignmentsUpdateOp::Assign(p0, alice, assigned_subj, true)
            .apply_to_session(&mut prep)
            .expect("assigning alice to assigned_subj on p0");
        let (state, _) = prep.commit("Prep".into());

        // Add a second incompat on a distinct subject where Alice is unassigned on p0.
        let unassigned_subj = state
            .get_data()
            .get_inner_data()
            .params
            .subjects
            .ordered_subject_list
            .keys()
            .find(|&s| s != assigned_subj)
            .expect("hogwarts has at least 2 subjects");
        let mut extra = incompat_of(state.get_data(), assigned_inc);
        extra.name = "Extra".into();
        extra.subject_id = unassigned_subj;
        let mut prep2 = CascadeSession::new(state);
        let unassigned_inc = IncompatibilitiesUpdateOp::AddNewIncompat(extra)
            .apply_to_session(&mut prep2)
            .expect("add extra incompat")
            .expect("new incompat id");
        AssignmentsUpdateOp::Assign(p0, alice, unassigned_subj, false)
            .apply_to_session(&mut prep2)
            .expect("unassign alice from unassigned_subj on p0");
        let (state, _) = prep2.commit("Prep".into());

        // Seed an override on `assigned_inc` so we can verify rejected calls don't touch it.
        let state = set_override_checked(state, p0, alice, assigned_inc, Some(IncompatLevel::Hard));
        let mut session = CascadeSession::new(state.clone());

        // Invalid period id (even with empty map or invalid student/incompat: period checked first)
        assert_eq!(
            IncompatibilitiesUpdateOp::SetStudentPeriodLevels(
                dangling_period(),
                dangling_student(),
                std::collections::BTreeMap::new(),
            )
            .apply_to_session(&mut session)
            .unwrap_err(),
            IncompatibilitiesUpdateError::SetStudentPeriodLevels(
                SetStudentPeriodLevelsError::InvalidPeriodId(dangling_period())
            ),
        );

        // Invalid student id (even with invalid incompat: student checked before incompats)
        assert_eq!(
            IncompatibilitiesUpdateOp::SetStudentPeriodLevels(
                p0,
                dangling_student(),
                std::collections::BTreeMap::from([(dangling_incompat(), None)]),
            )
            .apply_to_session(&mut session)
            .unwrap_err(),
            IncompatibilitiesUpdateError::SetStudentPeriodLevels(
                SetStudentPeriodLevelsError::InvalidStudentId(dangling_student())
            ),
        );

        // Invalid incompat id alongside a valid assigned incompat -> rejected atomically
        assert_eq!(
            IncompatibilitiesUpdateOp::SetStudentPeriodLevels(
                p0,
                alice,
                std::collections::BTreeMap::from([
                    (assigned_inc, Some(IncompatLevel::Soft)),
                    (dangling_incompat(), None),
                ]),
            )
            .apply_to_session(&mut session)
            .unwrap_err(),
            IncompatibilitiesUpdateError::SetStudentPeriodLevels(
                SetStudentPeriodLevelsError::InvalidIncompatId(dangling_incompat())
            ),
        );

        // Unassigned student alongside a valid assigned incompat -> rejected atomically (for both Some and None)
        for level in [Some(IncompatLevel::Soft), None] {
            assert_eq!(
                IncompatibilitiesUpdateOp::SetStudentPeriodLevels(
                    p0,
                    alice,
                    std::collections::BTreeMap::from([
                        (assigned_inc, Some(IncompatLevel::Soft)),
                        (unassigned_inc, level),
                    ]),
                )
                .apply_to_session(&mut session)
                .unwrap_err(),
                IncompatibilitiesUpdateError::SetStudentPeriodLevels(
                    SetStudentPeriodLevelsError::StudentNotAssigned(p0, alice, unassigned_subj)
                ),
            );
        }

        assert_eq!(
            session.get_data(),
            state.get_data(),
            "rejected SetStudentPeriodLevels must not partially mutate state"
        );
    }
}
