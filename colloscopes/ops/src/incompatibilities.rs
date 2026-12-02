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
    DuplicatePreviousPeriodOverrides(collomatique_state_colloscopes::PeriodId),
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
    DuplicatePreviousPeriodOverrides(#[from] DuplicatePreviousPeriodOverridesError),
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
pub enum DuplicatePreviousPeriodOverridesError {
    #[error("invalid period id ({0:?})")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),
    #[error("given period ({0:?}) is the first period")]
    FirstPeriodHasNoPreviousPeriod(collomatique_state_colloscopes::PeriodId),
}

impl IncompatibilitiesUpdateOp {
    pub(crate) fn apply_to_session<
        T: collomatique_state::traits::Manager<Data = Data, Desc = Desc>,
    >(
        &self,
        session: &mut CascadeSession<T>,
    ) -> Result<Option<collomatique_state_colloscopes::IncompatId>, IncompatibilitiesUpdateError>
    {
        match self {
            Self::AddNewIncompat(incompat) => {
                let result = session
                    .apply(
                        collomatique_state_colloscopes::Op::Incompat(
                            collomatique_state_colloscopes::IncompatOp::Add(incompat.clone()),
                        ),
                        self.get_desc(),
                    )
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
                    .apply(
                        collomatique_state_colloscopes::Op::Incompat(
                            collomatique_state_colloscopes::IncompatOp::Update(
                                *incompat_id,
                                incompat.clone(),
                            ),
                        ),
                        self.get_desc(),
                    )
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
                    .apply(
                        collomatique_state_colloscopes::Op::Incompat(
                            collomatique_state_colloscopes::IncompatOp::Remove(*incompat_id),
                        ),
                        self.get_desc(),
                    )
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
                    .apply(
                        collomatique_state_colloscopes::Op::Incompat(
                            collomatique_state_colloscopes::IncompatOp::SetOverride(
                                *period_id,
                                *student_id,
                                *incompat_id,
                                *level,
                            ),
                        ),
                        self.get_desc(),
                    )
                    .unwrap_or_else(|e| panic!("Unexpected error during SetStudentLevel: {e:?}"));

                assert!(result.is_none());

                Ok(None)
            }
            Self::DuplicatePreviousPeriodOverrides(period_id) => {
                let (current, desired) = {
                    let params = &session.get_data().get_inner_data().params;
                    let Some(position) = params.periods.find_period_position(*period_id) else {
                        return Err(DuplicatePreviousPeriodOverridesError::InvalidPeriodId(
                            *period_id,
                        )
                        .into());
                    };
                    if position == 0 {
                        return Err(
                            DuplicatePreviousPeriodOverridesError::FirstPeriodHasNoPreviousPeriod(
                                *period_id,
                            )
                            .into(),
                        );
                    }
                    let previous_period_id = params
                        .periods
                        .period_id_at(position - 1)
                        .expect("position > 0 checked above");

                    let current: std::collections::BTreeMap<_, _> = params
                        .incompats
                        .overrides
                        .iter()
                        .filter(|((p, _, _), _)| *p == *period_id)
                        .map(|((_, student_id, incompat_id), level)| {
                            ((student_id, incompat_id), *level)
                        })
                        .collect();

                    let desired: std::collections::BTreeMap<_, _> = params
                        .incompats
                        .overrides
                        .iter()
                        .filter(|((p, _, _), _)| *p == previous_period_id)
                        .filter_map(|((_, student_id, incompat_id), level)| {
                            let incompat = params
                                .incompats
                                .incompat_map
                                .get(&incompat_id)
                                .expect("valid state overrides only reference live incompats");
                            params
                                .assignments
                                .students(*period_id, incompat.subject_id)
                                .is_some_and(|students| students.contains(&student_id))
                                .then_some(((student_id, incompat_id), *level))
                        })
                        .collect();

                    (current, desired)
                };

                for &(student_id, incompat_id) in current.keys() {
                    if !desired.contains_key(&(student_id, incompat_id)) {
                        let result = session
                            .apply(
                                collomatique_state_colloscopes::Op::Incompat(
                                    collomatique_state_colloscopes::IncompatOp::SetOverride(
                                        *period_id,
                                        student_id,
                                        incompat_id,
                                        None,
                                    ),
                                ),
                                self.get_desc(),
                            )
                            .unwrap_or_else(|e| {
                                panic!(
                                    "Unexpected error clearing override during DuplicatePreviousPeriodOverrides: {e:?}"
                                )
                            });
                        assert!(result.is_none());
                    }
                }

                for (&(student_id, incompat_id), &level) in &desired {
                    if current.get(&(student_id, incompat_id)) != Some(&level) {
                        let result = session
                            .apply(
                                collomatique_state_colloscopes::Op::Incompat(
                                    collomatique_state_colloscopes::IncompatOp::SetOverride(
                                        *period_id,
                                        student_id,
                                        incompat_id,
                                        Some(level),
                                    ),
                                ),
                                self.get_desc(),
                            )
                            .unwrap_or_else(|e| {
                                panic!(
                                    "Unexpected error setting override during DuplicatePreviousPeriodOverrides: {e:?}"
                                )
                            });
                        assert!(result.is_none());
                    }
                }

                Ok(None)
            }
        }
    }

    pub fn get_desc(&self) -> (OpCategory, String) {
        match self {
            IncompatibilitiesUpdateOp::AddNewIncompat(_) => (
                OpCategory::Incompatibilities,
                "Ajouter une incompatibilité horaire".into(),
            ),
            IncompatibilitiesUpdateOp::DeleteIncompat(_) => (
                OpCategory::Incompatibilities,
                "Supprimer une incompatibilité horaire".into(),
            ),
            IncompatibilitiesUpdateOp::UpdateIncompat(_, _) => (
                OpCategory::Incompatibilities,
                "Modifier une incompatibilité horaire".into(),
            ),
            IncompatibilitiesUpdateOp::SetStudentLevel(_, _, _, _) => (
                OpCategory::IncompatExceptions,
                "Modifier une exception d'incompatibilité".into(),
            ),
            IncompatibilitiesUpdateOp::DuplicatePreviousPeriodOverrides(_) => (
                OpCategory::IncompatExceptions,
                "Copier les exceptions d'incompatibilités de la période précédente".into(),
            ),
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
    fn expected_document(base: &AppState<Data, Desc>, ops: Vec<Op>) -> AppState<Data, Desc> {
        let mut expected = base.clone();
        for op in ops {
            expected
                .apply(op, (OpCategory::Incompatibilities, "Expected".into()))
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
        let (_state, warnings) = session.commit((OpCategory::Incompatibilities, "Rien".into()));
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
    ) -> (AppState<Data, Desc>, PeriodId, StudentId, IncompatId) {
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
        assert!(matches!(
            set_hard.get_desc().0,
            OpCategory::IncompatExceptions
        ));
        assert_eq!(
            set_hard.get_desc().1,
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

        // Undo restores the explicit Hard override with the right category and label.
        assert!(matches!(
            state_cleared.get_undo_name().map(|d| &d.0),
            Some(OpCategory::IncompatExceptions)
        ));
        assert_eq!(
            state_cleared.get_undo_name().map(|d| d.1.as_str()),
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
        let (state_unassigned, _) = prep_session.commit((OpCategory::Assignments, "Prep".into()));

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
        state: AppState<Data, Desc>,
        period: PeriodId,
        student: StudentId,
        incompat: IncompatId,
        level: Option<IncompatLevel>,
    ) -> AppState<Data, Desc> {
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

    #[test]
    fn duplicate_previous_period_overrides_copies_eligible_verbatim_with_label_and_empty_warnings()
    {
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

        let op = IncompatibilitiesUpdateOp::DuplicatePreviousPeriodOverrides(p1);
        assert!(matches!(op.get_desc().0, OpCategory::IncompatExceptions));
        assert_eq!(
            op.get_desc().1,
            "Copier les exceptions d'incompatibilités de la période précédente"
        );

        let mut session = CascadeSession::new(state);
        let res = op
            .apply_to_session(&mut session)
            .expect("duplicating from previous period should succeed");
        assert_eq!(res, None);
        let (after, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");

        assert!(matches!(
            after.get_undo_name().map(|d| &d.0),
            Some(OpCategory::IncompatExceptions)
        ));
        assert_eq!(
            after.get_undo_name().map(|d| d.1.as_str()),
            Some("Copier les exceptions d'incompatibilités de la période précédente")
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
        // Previous period's overrides remain intact.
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
    fn duplicate_previous_period_overrides_skips_students_unassigned_on_target_period() {
        let base = hogwarts();
        let p0 = period_at(base.get_data(), 0);
        let p1 = period_at(base.get_data(), 1);
        let (incompat, alice, bob) =
            incompat_with_two_students_across_periods(base.get_data(), p0, p1);
        let subject_id = incompat_of(base.get_data(), incompat).subject_id;

        let state = set_override_checked(base, p0, alice, incompat, Some(IncompatLevel::Soft));
        let state =
            set_override_checked(state, p0, bob, incompat, Some(IncompatLevel::NotEnforced));

        // Unassign Bob from the subject on target period p1.
        let mut prep = CascadeSession::new(state);
        AssignmentsUpdateOp::Assign(p1, bob, subject_id, false)
            .apply_to_session(&mut prep)
            .expect("unassigning bob on p1 should succeed");
        let (state, _) = prep.commit((OpCategory::Assignments, "Prep".into()));

        let op = IncompatibilitiesUpdateOp::DuplicatePreviousPeriodOverrides(p1);
        let mut session = CascadeSession::new(state);
        op.apply_to_session(&mut session)
            .expect("duplicating should skip unassigned students cleanly");
        let (after, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");

        let overrides = &after.get_data().get_inner_data().params.incompats.overrides;
        assert_eq!(
            overrides.get(&(p1, alice, incompat)),
            Some(&IncompatLevel::Soft)
        );
        assert_eq!(overrides.get(&(p1, bob, incompat)), None);
        assert!(Data::from_inner_data(after.get_data().get_inner_data().clone()).is_ok());
    }

    #[test]
    fn duplicate_previous_period_overrides_skips_subjects_excluded_on_target_period() {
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
        let (state, _) = prep.commit((OpCategory::Subjects, "Prep".into()));

        let op = IncompatibilitiesUpdateOp::DuplicatePreviousPeriodOverrides(p1);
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
    fn duplicate_previous_period_overrides_replaces_target_and_undoes_in_one_step() {
        let base = hogwarts();
        let p0 = period_at(base.get_data(), 0);
        let p1 = period_at(base.get_data(), 1);
        let (incompat, alice, bob) =
            incompat_with_two_students_across_periods(base.get_data(), p0, p1);

        // Previous period has only Alice -> Soft.
        let state = set_override_checked(base, p0, alice, incompat, Some(IncompatLevel::Soft));
        // Target period already has Alice -> NotEnforced (differs) and Bob -> Hard (unmatched).
        let state =
            set_override_checked(state, p1, alice, incompat, Some(IncompatLevel::NotEnforced));
        let before = set_override_checked(state, p1, bob, incompat, Some(IncompatLevel::Hard));

        let op = IncompatibilitiesUpdateOp::DuplicatePreviousPeriodOverrides(p1);
        let mut session = CascadeSession::new(before.clone());
        op.apply_to_session(&mut session)
            .expect("duplicating over pre-existing target overrides should succeed");
        let (mut after, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");

        let overrides = &after.get_data().get_inner_data().params.incompats.overrides;
        assert_eq!(
            overrides.get(&(p1, alice, incompat)),
            Some(&IncompatLevel::Soft)
        );
        assert_eq!(overrides.get(&(p1, bob, incompat)), None);

        // One single undo restores the entire pre-copy state on p1.
        after.undo().expect("single undo should succeed");
        assert_eq!(after.get_data(), before.get_data());
    }

    #[test]
    fn duplicate_previous_period_overrides_clears_from_empty_previous_and_allows_noop_repeat() {
        let base = hogwarts();
        let p0 = period_at(base.get_data(), 0);
        let p1 = period_at(base.get_data(), 1);
        let (incompat, alice, _) =
            incompat_with_two_students_across_periods(base.get_data(), p0, p1);

        // p0 has no overrides; p1 has one override.
        let state = set_override_checked(base, p1, alice, incompat, Some(IncompatLevel::Soft));

        let op = IncompatibilitiesUpdateOp::DuplicatePreviousPeriodOverrides(p1);
        let mut session = CascadeSession::new(state);
        op.apply_to_session(&mut session)
            .expect("copying from empty previous period should clear target");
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

        // Repeated copy with identical state (no-op diff) succeeds cleanly.
        let mut session = CascadeSession::new(after_clear.clone());
        op.apply_to_session(&mut session)
            .expect("repeating copy with no diff should succeed");
        let (after_repeat, warnings) = session.commit(op.get_desc());
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(after_repeat.get_data(), after_clear.get_data());

        // Also test repeated copy when overrides are non-empty and already match.
        let state_non_empty = set_override_checked(
            after_repeat,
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
    fn duplicate_previous_period_overrides_rejects_invalid_and_first_period() {
        let base = hogwarts();
        let first = period_at(base.get_data(), 0);
        let dangling = dangling_period();

        let mut session = CascadeSession::new(base.clone());

        assert_eq!(
            IncompatibilitiesUpdateOp::DuplicatePreviousPeriodOverrides(dangling)
                .apply_to_session(&mut session)
                .unwrap_err(),
            IncompatibilitiesUpdateError::DuplicatePreviousPeriodOverrides(
                DuplicatePreviousPeriodOverridesError::InvalidPeriodId(dangling)
            ),
        );
        assert_eq!(
            IncompatibilitiesUpdateOp::DuplicatePreviousPeriodOverrides(first)
                .apply_to_session(&mut session)
                .unwrap_err(),
            IncompatibilitiesUpdateError::DuplicatePreviousPeriodOverrides(
                DuplicatePreviousPeriodOverridesError::FirstPeriodHasNoPreviousPeriod(first)
            ),
        );

        assert_eq!(session.get_data(), base.get_data());
    }
}
