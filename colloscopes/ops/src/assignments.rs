use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum AssignmentsUpdateOp {
    Assign(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::SubjectId,
        bool,
    ),
    /// Copies all student assignments from the source period to each target
    /// period in one undo slot, skipping subjects excluded on either period and
    /// preserving the current status of students excluded on either period.
    DuplicatePeriod(
        collomatique_state_colloscopes::PeriodId,
        std::collections::BTreeSet<collomatique_state_colloscopes::PeriodId>,
    ),
    AssignAll(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::SubjectId,
        bool,
    ),
    AssignAllPeriods(
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::SubjectId,
        bool,
    ),
    AssignAllForAllPeriods(collomatique_state_colloscopes::SubjectId, bool),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum AssignmentsUpdateError {
    #[error(transparent)]
    Assign(#[from] AssignError),
    #[error(transparent)]
    DuplicatePeriod(#[from] DuplicatePeriodError),
    #[error(transparent)]
    AssignAll(#[from] AssignAllError),
    #[error(transparent)]
    AssignAllPeriods(#[from] AssignAllPeriodsError),
    #[error(transparent)]
    AssignAllForAllPeriods(#[from] AssignAllForAllPeriodsError),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum AssignError {
    /// period id is invalid
    #[error("invalid period id ({0:?})")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),

    /// subject id is invalid
    #[error("invalid subject id ({0:?})")]
    InvalidSubjectId(collomatique_state_colloscopes::SubjectId),

    /// student id is invalid
    #[error("invalid student id ({0:?})")]
    InvalidStudentId(collomatique_state_colloscopes::StudentId),

    /// Subject does not run on given period
    #[error("invalid subject id {0:?} for period {1:?}")]
    SubjectDoesNotRunOnPeriod(
        collomatique_state_colloscopes::SubjectId,
        collomatique_state_colloscopes::PeriodId,
    ),

    /// Student is not present on given period
    #[error("invalid subject id {0:?} for period {1:?}")]
    StudentIsNotPresentOnPeriod(
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::PeriodId,
    ),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum AssignAllError {
    /// period id is invalid
    #[error("invalid period id ({0:?})")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),

    /// subject id is invalid
    #[error("invalid subject id ({0:?})")]
    InvalidSubjectId(collomatique_state_colloscopes::SubjectId),

    /// Subject does not run on given period
    #[error("invalid subject id {0:?} for period {1:?}")]
    SubjectDoesNotRunOnPeriod(
        collomatique_state_colloscopes::SubjectId,
        collomatique_state_colloscopes::PeriodId,
    ),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum DuplicatePeriodError {
    /// period id is invalid
    #[error("invalid period id ({0:?})")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),

    /// source period is also listed among target periods
    #[error("source period ({0:?}) cannot also be a target period")]
    SourceInTargets(collomatique_state_colloscopes::PeriodId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum AssignAllPeriodsError {
    /// student id is invalid
    #[error("invalid student id ({0:?})")]
    InvalidStudentId(collomatique_state_colloscopes::StudentId),

    /// subject id is invalid
    #[error("invalid subject id ({0:?})")]
    InvalidSubjectId(collomatique_state_colloscopes::SubjectId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum AssignAllForAllPeriodsError {
    /// subject id is invalid
    #[error("invalid subject id ({0:?})")]
    InvalidSubjectId(collomatique_state_colloscopes::SubjectId),
}

impl AssignmentsUpdateOp {
    pub(crate) fn apply_to_session<T: collomatique_state::traits::Manager<Data = Data>>(
        &self,
        session: &mut CascadeSession<T>,
    ) -> Result<(), AssignmentsUpdateError> {
        match self {
            Self::Assign(period_id, student_id, subject_id, status) => {
                // Build the whole target row from the current one — the row the
                // session has *now*, so two Assigns in one composite accumulate
                // instead of overwriting each other. The rest of it came from a
                // valid state, so the only id `SetRow` can reject as invalid is
                // this op's own student.
                let mut new_row = session
                    .get_data()
                    .get_inner_data()
                    .params
                    .assignments
                    .students(*period_id, *subject_id)
                    .cloned()
                    .unwrap_or_default();
                if *status {
                    new_row.insert(*student_id);
                } else {
                    new_row.remove(student_id);
                }

                let result = session
                    .apply(collomatique_state_colloscopes::Op::Assignment(
                        collomatique_state_colloscopes::AssignmentOp::SetRow(
                            *period_id,
                            *subject_id,
                            new_row,
                        ),
                    ))
                    .map_err(|e| {
                        use collomatique_state_colloscopes::{
                            AssignmentPrecheckError, Convergence, Error, FixableInvariant,
                            InvalidOp, PrecheckError, Reference, StudentRefSite,
                        };
                        match &e {
                            Error::InvalidOp(InvalidOp::Precheck(PrecheckError::Assignment(
                                pe,
                            ))) => match pe {
                                AssignmentPrecheckError::InvalidPeriodId(id) => {
                                    AssignError::InvalidPeriodId(*id)
                                }
                                AssignmentPrecheckError::InvalidSubjectId(id) => {
                                    AssignError::InvalidSubjectId(*id)
                                }
                            },
                            // The pre-op state was valid, so any break in the
                            // set was introduced by this Assign — and the
                            // cascade could repair none of them, which is why
                            // this arm still exists. Each of the three names
                            // the row the op just wrote, and the row went back
                            // with the rolled-back op: the map then finds
                            // either no row at all (a subject that does not run
                            // on the period has none in a valid state) or the
                            // *old* row, which holds neither a dead student nor
                            // a student the period excludes. So every arm
                            // answers `None`, the engine convicts the target,
                            // and the scans below turn the break back into the
                            // bad input it came from.
                            //
                            // The dangling-student scan comes first, and that
                            // order is the whole point: the state layer used to
                            // sweep `SetRow`'s payload students in its precheck,
                            // so a dead student was reported *before* the op could
                            // land and no convergence break was ever visible
                            // alongside it. The sweep moved to the FK net (op
                            // *address* is prechecked, op *content* belongs to the
                            // checker), which means both kinds of break can now
                            // arrive in one set — e.g. a dead student on a subject
                            // that does not run on the period. Scanning FK-first
                            // keeps this public error surface exactly what it was.
                            //
                            // The two convergence scans then follow the old
                            // validator order (colloscope_params validate):
                            // subject-not-running before student-not-present.
                            Error::BrokenInvariants(set) => {
                                for inv in set {
                                    if let FixableInvariant::DanglingFk(Reference::Student {
                                        target,
                                        site: StudentRefSite::AssignmentsStudent { .. },
                                    }) = inv
                                    {
                                        return AssignError::InvalidStudentId(*target);
                                    }
                                }
                                for inv in set {
                                    if let FixableInvariant::Convergence(
                                        Convergence::AssignmentForSubjectNotRunningOnPeriod(
                                            period,
                                            subject,
                                        ),
                                    ) = inv
                                    {
                                        return AssignError::SubjectDoesNotRunOnPeriod(
                                            *subject, *period,
                                        );
                                    }
                                }
                                for inv in set {
                                    if let FixableInvariant::Convergence(
                                        Convergence::AssignedStudentNotPresentForPeriod {
                                            period,
                                            student,
                                            ..
                                        },
                                    ) = inv
                                    {
                                        return AssignError::StudentIsNotPresentOnPeriod(
                                            *student, *period,
                                        );
                                    }
                                }
                                panic!("Unexpected invariant breaks during Assign: {set:?}");
                            }
                            _ => panic!("Unexpected error during Assign: {e:?}"),
                        }
                    })?;

                assert!(result.is_none());

                Ok(())
            }
            Self::DuplicatePeriod(source_period_id, target_period_ids) => {
                // Ops-level address checks: two-pass deterministic atomic
                // validation before any writes.
                {
                    let params = &session.get_data().get_inner_data().params;
                    if params
                        .periods
                        .find_period_position(*source_period_id)
                        .is_none()
                    {
                        return Err(DuplicatePeriodError::InvalidPeriodId(*source_period_id).into());
                    }

                    for target_period_id in target_period_ids {
                        if params
                            .periods
                            .find_period_position(*target_period_id)
                            .is_none()
                        {
                            return Err(
                                DuplicatePeriodError::InvalidPeriodId(*target_period_id).into()
                            );
                        }
                    }

                    if target_period_ids.contains(source_period_id) {
                        return Err(DuplicatePeriodError::SourceInTargets(*source_period_id).into());
                    }
                }

                if target_period_ids.is_empty() {
                    return Ok(());
                }

                // Read once, before the loop (the frame rule): every iteration
                // writes only assignment rows for distinct target periods,
                // never touching the source period, subjects, or students.
                let source_assignments: std::collections::BTreeMap<_, _> = session
                    .get_data()
                    .get_inner_data()
                    .params
                    .assignments
                    .subjects_for_period(*source_period_id)
                    .map(|(subject_id, students)| (subject_id, students.clone()))
                    .collect();

                let subjects = session
                    .get_data()
                    .get_inner_data()
                    .params
                    .subjects
                    .ordered_subject_list
                    .clone();

                let student_map = session
                    .get_data()
                    .get_inner_data()
                    .params
                    .students
                    .student_map
                    .clone();

                // One SetRow per changed subject running on both periods:
                // non-excluded students copy the source period's membership;
                // students excluded from either period keep their current
                // status. The rows themselves decide nothing — the table is
                // sparse, so a period with no enrolments yet has no rows at
                // all; whether a subject runs on a period is
                // `excluded_periods`' business.
                for target_period_id in target_period_ids {
                    let current_period_assignments: std::collections::BTreeMap<_, _> = session
                        .get_data()
                        .get_inner_data()
                        .params
                        .assignments
                        .subjects_for_period(*target_period_id)
                        .map(|(subject_id, students)| (subject_id, students.clone()))
                        .collect();

                    for (subject_id, subject) in subjects.iter() {
                        if subject.excluded_periods.contains(source_period_id)
                            || subject.excluded_periods.contains(target_period_id)
                        {
                            continue;
                        }

                        let current_students = current_period_assignments
                            .get(&subject_id)
                            .cloned()
                            .unwrap_or_default();
                        let source_students = source_assignments
                            .get(&subject_id)
                            .cloned()
                            .unwrap_or_default();

                        let mut new_row = std::collections::BTreeSet::new();
                        for (student_id, student) in student_map.iter() {
                            let excluded = student.excluded_periods.contains(source_period_id)
                                || student.excluded_periods.contains(target_period_id);
                            let assigned = if excluded {
                                current_students.contains(&student_id)
                            } else {
                                source_students.contains(&student_id)
                            };
                            if assigned {
                                new_row.insert(student_id);
                            }
                        }

                        if new_row == current_students {
                            continue;
                        }

                        // Nothing here can be rejected and nothing can cascade:
                        // the row is keyed on a subject the exclusion check
                        // above just proved runs on this period, and every
                        // student it names is live and, by the exclusion test
                        // above, present for the period.
                        let result = session
                            .apply(collomatique_state_colloscopes::Op::Assignment(
                                collomatique_state_colloscopes::AssignmentOp::SetRow(
                                    *target_period_id,
                                    subject_id,
                                    new_row,
                                ),
                            ))
                            .expect("a copied row names only live, present students");
                        assert!(result.is_none());
                    }
                }

                Ok(())
            }
            Self::AssignAll(period_id, subject_id, status) => {
                if session
                    .get_data()
                    .get_inner_data()
                    .params
                    .periods
                    .find_period_position(*period_id)
                    .is_none()
                {
                    return Err(AssignAllError::InvalidPeriodId(*period_id).into());
                };

                let Some(subject) = session
                    .get_data()
                    .get_inner_data()
                    .params
                    .subjects
                    .find_subject(*subject_id)
                else {
                    return Err(AssignAllError::InvalidSubjectId(*subject_id).into());
                };

                if subject.excluded_periods.contains(period_id) {
                    return Err(
                        AssignAllError::SubjectDoesNotRunOnPeriod(*subject_id, *period_id).into(),
                    );
                }

                // One SetRow for the whole row: every non-excluded student for
                // `status == true`, the empty set (row removal) for `false` —
                // every assigned student in a valid state is non-excluded, so
                // clearing them all is exactly the row's removal.
                let new_row: std::collections::BTreeSet<_> = if *status {
                    session
                        .get_data()
                        .get_inner_data()
                        .params
                        .students
                        .student_map
                        .iter()
                        .filter(|(_, student)| !student.excluded_periods.contains(period_id))
                        .map(|(student_id, _)| student_id)
                        .collect()
                } else {
                    std::collections::BTreeSet::new()
                };

                // The three prechecks above cover everything this op could
                // break: the row's key is live and running, and the students it
                // names are live and present for the period — the filter is
                // what makes the second half true.
                let result = session
                    .apply(collomatique_state_colloscopes::Op::Assignment(
                        collomatique_state_colloscopes::AssignmentOp::SetRow(
                            *period_id,
                            *subject_id,
                            new_row,
                        ),
                    ))
                    .expect("the row names only live students present for the period");

                assert!(result.is_none());

                Ok(())
            }
            Self::AssignAllPeriods(student_id, subject_id, status) => {
                // Prechecks follow parameter order: `student_id` before
                // `subject_id`. Read once before the loop (the frame rule):
                // nothing a cascade can answer alters periods, students, or
                // subject exclusions, so the qualifying periods planned
                // against the pre-state stay valid op after op.
                let qualifying_periods: Vec<_> = {
                    let params = &session.get_data().get_inner_data().params;
                    let Some(student) = params.students.student_map.get(student_id) else {
                        return Err(AssignAllPeriodsError::InvalidStudentId(*student_id).into());
                    };
                    let Some(subject) = params.subjects.find_subject(*subject_id) else {
                        return Err(AssignAllPeriodsError::InvalidSubjectId(*subject_id).into());
                    };

                    params
                        .periods
                        .period_ids()
                        .filter(|period_id| {
                            !subject.excluded_periods.contains(period_id)
                                && !student.excluded_periods.contains(period_id)
                        })
                        .collect()
                };

                for period_id in qualifying_periods {
                    let current_row = session
                        .get_data()
                        .get_inner_data()
                        .params
                        .assignments
                        .students(period_id, *subject_id)
                        .cloned()
                        .unwrap_or_default();
                    let mut new_row = current_row.clone();
                    let changed = if *status {
                        new_row.insert(*student_id)
                    } else {
                        new_row.remove(student_id)
                    };
                    if !changed {
                        continue;
                    }

                    let result = session
                        .apply(collomatique_state_colloscopes::Op::Assignment(
                            collomatique_state_colloscopes::AssignmentOp::SetRow(
                                period_id,
                                *subject_id,
                                new_row,
                            ),
                        ))
                        .expect(
                            "the row names only live students present for an active period of the subject",
                        );
                    assert!(result.is_none());
                }

                Ok(())
            }
            Self::AssignAllForAllPeriods(subject_id, status) => {
                // Read once before the loop (the frame rule): nothing a
                // cascade can answer alters periods, students, or subject
                // exclusions, so the active periods planned against the
                // pre-state stay valid op after op.
                let active_periods: Vec<_> = {
                    let params = &session.get_data().get_inner_data().params;
                    let Some(subject) = params.subjects.find_subject(*subject_id) else {
                        return Err(
                            AssignAllForAllPeriodsError::InvalidSubjectId(*subject_id).into()
                        );
                    };

                    params
                        .periods
                        .period_ids()
                        .filter(|period_id| !subject.excluded_periods.contains(period_id))
                        .collect()
                };

                for period_id in active_periods {
                    let current_row = session
                        .get_data()
                        .get_inner_data()
                        .params
                        .assignments
                        .students(period_id, *subject_id)
                        .cloned()
                        .unwrap_or_default();
                    let new_row: std::collections::BTreeSet<_> = if *status {
                        session
                            .get_data()
                            .get_inner_data()
                            .params
                            .students
                            .student_map
                            .iter()
                            .filter(|(_, student)| !student.excluded_periods.contains(&period_id))
                            .map(|(student_id, _)| student_id)
                            .collect()
                    } else {
                        std::collections::BTreeSet::new()
                    };
                    if new_row == current_row {
                        continue;
                    }

                    let result = session
                        .apply(collomatique_state_colloscopes::Op::Assignment(
                            collomatique_state_colloscopes::AssignmentOp::SetRow(
                                period_id,
                                *subject_id,
                                new_row,
                            ),
                        ))
                        .expect(
                            "the row names only live students present for an active period of the subject",
                        );
                    assert!(result.is_none());
                }

                Ok(())
            }
        }
    }

    pub fn get_desc(&self) -> String {
        match self {
            AssignmentsUpdateOp::Assign(_, _, _, status) => {
                if *status {
                    "Inscrire un élève à une matière".into()
                } else {
                    "Désinscrire un élève d'une matière".into()
                }
            }
            AssignmentsUpdateOp::DuplicatePeriod(_, _) => {
                "Dupliquer les inscriptions d'une période".into()
            }
            AssignmentsUpdateOp::AssignAll(_, _, status) => {
                if *status {
                    "Inscrire tous les élèves à une matière".into()
                } else {
                    "Désinscrire tous les élèves d'une matière".into()
                }
            }
            AssignmentsUpdateOp::AssignAllPeriods(_, _, status) => {
                if *status {
                    "Inscrire un élève à une matière sur toutes les périodes".into()
                } else {
                    "Désinscrire un élève d'une matière sur toutes les périodes".into()
                }
            }
            AssignmentsUpdateOp::AssignAllForAllPeriods(_, status) => {
                if *status {
                    "Inscrire tous les élèves à une matière sur toutes les périodes".into()
                } else {
                    "Désinscrire tous les élèves d'une matière sur toutes les périodes".into()
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! An assignments row is the only thing in the document that this family
    //! writes, and a row *points at* three things — a period, a subject and the
    //! students it holds — while nothing points back at a row. So no op here
    //! ever makes the cascade repair anything, and every fixture that lands
    //! something asserts an empty warning log.
    //!
    //! That is not because the row cannot break anything: it can break three
    //! things, and all three are ones the map knows a repair for in general —
    //! [collomatique_state_colloscopes::Fix::ClearAssignmentRow] when a period
    //! or a subject disappears under a settled row, and
    //! [collomatique_state_colloscopes::Fix::RemoveStudentFromAssignmentRow]
    //! when a student does. What keeps them from firing on the user's own bad
    //! payload is the presence test at the head of each arm: a rejected op
    //! changes nothing, so the map sees either no row at all or the *old* row,
    //! which holds neither a dead student nor one the period excludes, and
    //! answers `None`. The engine convicts the target and the scans turn the
    //! break back into the bad input it came from.
    //!
    //! The three composites are read-modify-write, so their fixtures also pin
    //! *which* state they read: `Assign` builds its row from the one the
    //! session has now (two Assigns in a row accumulate), `AssignAll` skips the
    //! students the period excludes, and `DuplicatePeriod` copies the
    //! source period's membership to each target period except for students
    //! either period excludes, who keep what they have. The last two rules are
    //! what makes the two
    //! `.expect`s below true, and the mutations say so plainly: drop either one
    //! and the row it writes breaks a convergence *the cascade cannot repair* —
    //! the break is the op's own payload, so the map answers `None`, the engine
    //! convicts, and the composite dies on its expect rather than warning about
    //! anything. Which is the point: `colloscopes/ops/` may not hand the state layer a row
    //! it knows is wrong and let the repair machinery clean up after it.
    //!
    //! The base is the frozen hogwarts copy: three periods, twenty-four
    //! students, eight subjects, and a full assignments table on every period.
    //! Nothing in it is excluded from anything, so the fixtures that need an
    //! exclusion set one up with the elementary op, in plain sight.

    use super::*;
    use crate::test_utils::{fixes, hogwarts};
    use collomatique_state::AppState;
    use collomatique_state::traits::Manager;
    use collomatique_state_colloscopes::{
        AnnotatedOp, AssignmentOp, Op, StudentOp, SubjectOp,
        ids::{Id, PeriodId, StudentId, SubjectId},
    };
    use std::collections::BTreeSet;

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

    fn student_by_surname(data: &Data, surname: &str, firstname: &str) -> StudentId {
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

    /// The `n`-th period in display order.
    fn period_at(data: &Data, index: usize) -> PeriodId {
        data.get_inner_data()
            .params
            .periods
            .period_ids()
            .nth(index)
            .unwrap_or_else(|| panic!("the fixture should have at least {} periods", index + 1))
    }

    /// The row at `(period, subject)`, absent rows included — an absent row is
    /// « personne n'est inscrit », the canonical form of an empty one.
    fn row(data: &Data, period: PeriodId, subject: SubjectId) -> Option<BTreeSet<StudentId>> {
        data.get_inner_data()
            .params
            .assignments
            .students(period, subject)
            .cloned()
    }

    fn live_row(data: &Data, period: PeriodId, subject: SubjectId) -> BTreeSet<StudentId> {
        row(data, period, subject).expect("the fixture should have a row there")
    }

    fn all_students(data: &Data) -> BTreeSet<StudentId> {
        data.get_inner_data()
            .params
            .students
            .student_map
            .keys()
            .collect()
    }

    /// Ids no document ever issued.
    fn dangling_student() -> StudentId {
        unsafe { StudentId::new(1u64 << 40) }
    }

    fn dangling_period() -> PeriodId {
        unsafe { PeriodId::new(1u64 << 40) }
    }

    fn dangling_subject() -> SubjectId {
        unsafe { SubjectId::new(1u64 << 40) }
    }

    /// Applies a setup op through the cascade and throws away whatever it had
    /// to repair. Excluding a student from a period, for instance, takes them
    /// out of every row they were in — that is the students family's business,
    /// not this one's, and here it is only how the fixture gets the document it
    /// wants to talk about.
    fn seed(state: &mut AppState<Data, String>, op: Op) {
        state
            .apply_cascade(op, "Préparation".into())
            .expect("the fixture's setup op should land");
    }

    /// Marks `student` as absent for `period`, cascading them out of the rows
    /// they were in.
    fn exclude_student(state: &mut AppState<Data, String>, student: StudentId, period: PeriodId) {
        let mut updated = state
            .get_data()
            .get_inner_data()
            .params
            .students
            .student_map
            .get(&student)
            .expect("the fixture's student should be live")
            .clone();
        updated.excluded_periods.insert(period);

        seed(state, Op::Student(StudentOp::Update(student, updated)));
    }

    /// Stops `subject` from running on `period`, cascading its row away.
    fn exclude_subject(state: &mut AppState<Data, String>, subject: SubjectId, period: PeriodId) {
        let mut updated = state
            .get_data()
            .get_inner_data()
            .params
            .subjects
            .find_subject(subject)
            .expect("the fixture's subject should be live")
            .clone();
        updated.excluded_periods.insert(period);

        seed(state, Op::Subject(SubjectOp::Update(subject, updated)));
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

    /// Runs one op alone on `base` and hands back what the document became and
    /// what the cascade had to repair on the way.
    fn apply_alone(
        base: &AppState<Data, String>,
        op: &AssignmentsUpdateOp,
    ) -> (AppState<Data, String>, Vec<CascadeWarning>) {
        let mut session = CascadeSession::new(base.clone());
        op.apply_to_session(&mut session)
            .unwrap_or_else(|e| panic!("{op:?} should land, got {e:?}"));

        session.commit(op.get_desc())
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

    /// The plain case: a student who was not in the row joins it, and nothing
    /// in the document has to move for that.
    #[test]
    fn assigning_a_student_adds_them_to_the_row_and_warns_about_nothing() {
        let base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let first_period = period_at(base.get_data(), 0);
        let harry = student_by_surname(base.get_data(), "Potter", "Harry");

        let before = live_row(base.get_data(), first_period, arithmancie);
        assert!(
            !before.contains(&harry),
            "the fixture's Harry should not take Arithmancie yet"
        );
        let mut after = before.clone();
        after.insert(harry);

        let op = AssignmentsUpdateOp::Assign(first_period, harry, arithmancie, true);
        let (state, warnings) = apply_alone(&base, &op);

        // Said once in the vocabulary every other family's fixtures use — the
        // repairs, read back through [crate::CascadeWarning::fix]. The fixtures
        // below say the same thing the short way.
        assert_eq!(fixes(&warnings), vec![], "nothing to repair");
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![Op::Assignment(AssignmentOp::SetRow(
                    first_period,
                    arithmancie,
                    after
                ))],
            )
            .get_data(),
        );
    }

    /// Unassignments one student at a time, all in one session. Every one of
    /// them rebuilds the *whole* row, so each has to read the row its
    /// predecessor left — hence the assert halfway through, where all but one
    /// student are gone: an op reading the composite's pre-state instead would
    /// leave the five it did not name behind, and an op starting from an empty
    /// row would already have wiped the last one. The final op empties the row,
    /// which the state layer stores as no row at all.
    #[test]
    fn unassigning_students_one_by_one_reads_the_row_the_previous_op_left() {
        let base = hogwarts();
        let quidditch = subject_by_name(base.get_data(), "Entrainement de Quidditch");
        let first_period = period_at(base.get_data(), 0);

        let members = live_row(base.get_data(), first_period, quidditch);
        assert!(
            members.len() > 2,
            "the point of this fixture is several ops in one session"
        );
        let last_one_standing = *members.first().expect("the row is not empty");

        let mut session = CascadeSession::new(base.clone());
        for student in members.iter().filter(|s| **s != last_one_standing) {
            AssignmentsUpdateOp::Assign(first_period, *student, quidditch, false)
                .apply_to_session(&mut session)
                .expect("unassigning a student who is in the row cannot fail");
        }

        assert_eq!(
            live_row(session.get_data(), first_period, quidditch),
            BTreeSet::from([last_one_standing]),
            "each op should have shrunk the row its predecessor left"
        );

        AssignmentsUpdateOp::Assign(first_period, last_one_standing, quidditch, false)
            .apply_to_session(&mut session)
            .expect("unassigning the last student cannot fail either");
        let (state, warnings) = session.commit("Vider le Quidditch".into());

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            row(state.get_data(), first_period, quidditch),
            None,
            "an emptied row is stored as no row at all"
        );
        // The six ops the composite issued shrink the row one student at a
        // time; the document they leave is the one the last of them wrote.
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![Op::Assignment(AssignmentOp::SetRow(
                    first_period,
                    quidditch,
                    BTreeSet::new()
                ))],
            )
            .get_data(),
        );
    }

    /// The row's *address* is the state layer's precheck, and it is the one
    /// thing the dangling-FK net is structurally blind to: with an empty
    /// payload nothing lands in the document for it to see.
    #[test]
    fn a_dead_period_or_subject_is_rejected_by_assign() {
        let base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let first_period = period_at(base.get_data(), 0);
        let harry = student_by_surname(base.get_data(), "Potter", "Harry");

        let mut session = CascadeSession::new(base.clone());

        assert_eq!(
            AssignmentsUpdateOp::Assign(dangling_period(), harry, arithmancie, true)
                .apply_to_session(&mut session)
                .unwrap_err(),
            AssignmentsUpdateError::Assign(AssignError::InvalidPeriodId(dangling_period())),
        );
        assert_eq!(
            AssignmentsUpdateOp::Assign(first_period, harry, dangling_subject(), true)
                .apply_to_session(&mut session)
                .unwrap_err(),
            AssignmentsUpdateError::Assign(AssignError::InvalidSubjectId(dangling_subject())),
        );

        assert_eq!(session.get_data(), base.get_data());
        let (_state, warnings) = session.commit("Rien".into());
        assert!(warnings.is_empty(), "nothing was applied: {warnings:?}");
    }

    /// A made-up student is *content*, not address: the row lands, the checker
    /// answers `DanglingFk @ AssignmentsStudent`, and the scan turns it back
    /// into the error this surface has always produced.
    #[test]
    fn a_dead_student_is_rejected_by_assign() {
        let base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let first_period = period_at(base.get_data(), 0);

        let mut session = CascadeSession::new(base.clone());

        assert_eq!(
            AssignmentsUpdateOp::Assign(first_period, dangling_student(), arithmancie, true)
                .apply_to_session(&mut session)
                .unwrap_err(),
            AssignmentsUpdateError::Assign(AssignError::InvalidStudentId(dangling_student())),
        );

        assert_eq!(session.get_data(), base.get_data());
    }

    /// Assigning to a subject the period does not run. The map's arm for that
    /// break asks whether there is a row at `(period, subject)` — after the
    /// rollback there is none, since a valid document never has one for a
    /// subject that does not run there — so it answers `None` and the op is
    /// convicted rather than quietly cleared away.
    #[test]
    fn a_subject_that_does_not_run_on_the_period_is_rejected() {
        let mut base = hogwarts();
        let quidditch = subject_by_name(base.get_data(), "Entrainement de Quidditch");
        let last_period = period_at(base.get_data(), 2);
        let harry = student_by_surname(base.get_data(), "Potter", "Harry");
        exclude_subject(&mut base, quidditch, last_period);

        let mut session = CascadeSession::new(base.clone());

        assert_eq!(
            AssignmentsUpdateOp::Assign(last_period, harry, quidditch, true)
                .apply_to_session(&mut session)
                .unwrap_err(),
            AssignmentsUpdateError::Assign(AssignError::SubjectDoesNotRunOnPeriod(
                quidditch,
                last_period
            )),
        );

        assert_eq!(session.get_data(), base.get_data());
    }

    /// Assigning a student the period excludes. Same shape, one level deeper:
    /// the map's arm looks for the student *in* the row, and the row it finds
    /// after the rollback is the old one, which does not hold them.
    #[test]
    fn a_student_absent_from_the_period_is_rejected() {
        let mut base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let last_period = period_at(base.get_data(), 2);
        let ginny = student_by_surname(base.get_data(), "Weasley", "Ginny");
        exclude_student(&mut base, ginny, last_period);

        let mut session = CascadeSession::new(base.clone());

        assert_eq!(
            AssignmentsUpdateOp::Assign(last_period, ginny, arithmancie, true)
                .apply_to_session(&mut session)
                .unwrap_err(),
            AssignmentsUpdateError::Assign(AssignError::StudentIsNotPresentOnPeriod(
                ginny,
                last_period
            )),
        );

        assert_eq!(session.get_data(), base.get_data());
    }

    /// Which break wins when a payload carries several is public API, and here
    /// it is more than a matter of taste: the dangling-student scan runs
    /// *first* because the state layer used to settle that case in its precheck,
    /// before any convergence break was visible. Since the payload sweep moved
    /// to the FK net both kinds arrive in one set, and only the scan order keeps
    /// the surface what it was. `colloscopes/ops/tests/assignments_error_surface.rs` pins
    /// the same thing on the old path; this is its twin on the new one.
    #[test]
    fn a_payload_naming_several_bad_things_reports_them_in_the_old_order() {
        let mut base = hogwarts();
        let quidditch = subject_by_name(base.get_data(), "Entrainement de Quidditch");
        let last_period = period_at(base.get_data(), 2);
        let ginny = student_by_surname(base.get_data(), "Weasley", "Ginny");
        exclude_subject(&mut base, quidditch, last_period);
        exclude_student(&mut base, ginny, last_period);

        let mut session = CascadeSession::new(base.clone());

        // A dead student on a subject that does not run: both breaks land in
        // one set, and the student wins.
        assert_eq!(
            AssignmentsUpdateOp::Assign(last_period, dangling_student(), quidditch, true)
                .apply_to_session(&mut session)
                .unwrap_err(),
            AssignmentsUpdateError::Assign(AssignError::InvalidStudentId(dangling_student())),
        );

        // A live student the period excludes, on that same subject: the
        // subject wins, which is the old validator's order
        // (subject-not-running before student-not-present).
        assert_eq!(
            AssignmentsUpdateOp::Assign(last_period, ginny, quidditch, true)
                .apply_to_session(&mut session)
                .unwrap_err(),
            AssignmentsUpdateError::Assign(AssignError::SubjectDoesNotRunOnPeriod(
                quidditch,
                last_period
            )),
        );

        assert_eq!(session.get_data(), base.get_data());
    }

    /// `AssignAll(.., true)` writes the whole row at once — every student the
    /// period does not exclude. The exclusion filter is what keeps the row
    /// valid, and its mutation shows how little slack there is: without it the
    /// row names a student the period excludes,
    /// `AssignedStudentNotPresentForPeriod` breaks, and the cascade *cannot*
    /// clean up after the op — the break is the op's own payload, so the map
    /// answers `None` and the whole thing is convicted, which the composite's
    /// `.expect` turns into a crash.
    #[test]
    fn assign_all_fills_the_row_with_every_student_the_period_does_not_exclude() {
        let mut base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let first_period = period_at(base.get_data(), 0);
        let ginny = student_by_surname(base.get_data(), "Weasley", "Ginny");
        exclude_student(&mut base, ginny, first_period);

        let mut expected_row = all_students(base.get_data());
        expected_row.remove(&ginny);
        assert!(
            live_row(base.get_data(), first_period, arithmancie).len() < expected_row.len(),
            "the fixture's Arithmancie row should not already hold everybody"
        );

        let op = AssignmentsUpdateOp::AssignAll(first_period, arithmancie, true);
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![Op::Assignment(AssignmentOp::SetRow(
                    first_period,
                    arithmancie,
                    expected_row
                ))],
            )
            .get_data(),
        );
    }

    /// `AssignAll(.., false)` is the row's removal: every assigned student in a
    /// valid state is one the period does not exclude, so clearing them all
    /// leaves nothing behind.
    #[test]
    fn assign_all_false_removes_the_row() {
        let base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let first_period = period_at(base.get_data(), 0);

        let op = AssignmentsUpdateOp::AssignAll(first_period, arithmancie, false);
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(row(state.get_data(), first_period, arithmancie), None);
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![Op::Assignment(AssignmentOp::SetRow(
                    first_period,
                    arithmancie,
                    BTreeSet::new()
                ))],
            )
            .get_data(),
        );
    }

    /// `AssignAll`'s three checks are all ops-level: they decide whether there
    /// is an op to issue at all, so they are answered here and the state layer
    /// never sees the op. The third one is the interesting one — it is the
    /// same mistake the `Assign` fixture above lets the checker catch, refused
    /// one layer earlier because this composite would otherwise write a row for
    /// a subject that does not run.
    #[test]
    fn assign_all_refuses_a_dead_period_a_dead_subject_and_a_subject_that_does_not_run() {
        let mut base = hogwarts();
        let quidditch = subject_by_name(base.get_data(), "Entrainement de Quidditch");
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let first_period = period_at(base.get_data(), 0);
        let last_period = period_at(base.get_data(), 2);
        exclude_subject(&mut base, quidditch, last_period);

        let mut session = CascadeSession::new(base.clone());

        assert_eq!(
            AssignmentsUpdateOp::AssignAll(dangling_period(), arithmancie, true)
                .apply_to_session(&mut session)
                .unwrap_err(),
            AssignmentsUpdateError::AssignAll(AssignAllError::InvalidPeriodId(dangling_period())),
        );
        assert_eq!(
            AssignmentsUpdateOp::AssignAll(first_period, dangling_subject(), true)
                .apply_to_session(&mut session)
                .unwrap_err(),
            AssignmentsUpdateError::AssignAll(AssignAllError::InvalidSubjectId(dangling_subject())),
        );
        assert_eq!(
            AssignmentsUpdateOp::AssignAll(last_period, quidditch, true)
                .apply_to_session(&mut session)
                .unwrap_err(),
            AssignmentsUpdateError::AssignAll(AssignAllError::SubjectDoesNotRunOnPeriod(
                quidditch,
                last_period
            )),
        );

        assert_eq!(session.get_data(), base.get_data());
    }

    /// The composite: copying to a single target works both forward (P1 -> P2)
    /// and in reverse (P3 -> P1), skipping rows that are already identical.
    #[test]
    fn duplicate_period_copies_to_single_target_forward_and_reverse() {
        let mut base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let first_period = period_at(base.get_data(), 0);
        let second_period = period_at(base.get_data(), 1);
        let third_period = period_at(base.get_data(), 2);
        let harry = student_by_surname(base.get_data(), "Potter", "Harry");
        let hermione = student_by_surname(base.get_data(), "Granger", "Hermione");

        // Harry joins Arithmancie on the first period, Hermione leaves it.
        let mut changed = live_row(base.get_data(), first_period, arithmancie);
        changed.insert(harry);
        changed.remove(&hermione);
        seed(
            &mut base,
            Op::Assignment(AssignmentOp::SetRow(
                first_period,
                arithmancie,
                changed.clone(),
            )),
        );
        assert_ne!(
            live_row(base.get_data(), second_period, arithmancie),
            changed,
            "the two periods should differ before the copy"
        );

        // Forward copy: P1 -> {P2}.
        let op =
            AssignmentsUpdateOp::DuplicatePeriod(first_period, BTreeSet::from([second_period]));
        assert_eq!(op.get_desc(), "Dupliquer les inscriptions d'une période");
        let (mut state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        // Only Arithmancie changed; the seven other subjects already matched
        // and must not emit ops.
        assert_eq!(landed_ops(&state).len(), 1);
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![Op::Assignment(AssignmentOp::SetRow(
                    second_period,
                    arithmancie,
                    changed.clone(),
                ))],
            )
            .get_data(),
        );

        // Reverse copy: P3 -> {P1} restores P1's Arithmancie row from P3.
        let p3_row = live_row(state.get_data(), third_period, arithmancie);
        assert_ne!(p3_row, changed);
        let reverse_op =
            AssignmentsUpdateOp::DuplicatePeriod(third_period, BTreeSet::from([first_period]));
        let (mut reversed, warnings) = apply_alone(&state, &reverse_op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(landed_ops(&reversed).len(), 1);
        assert_eq!(
            reversed.get_data(),
            expected_document(
                &state,
                vec![Op::Assignment(AssignmentOp::SetRow(
                    first_period,
                    arithmancie,
                    p3_row,
                ))],
            )
            .get_data(),
        );

        reversed.undo().expect("single undo should restore P1");
        assert_eq!(reversed.get_data(), state.get_data());
        state.undo().expect("single undo should restore P2");
        assert_eq!(state.get_data(), base.get_data());
    }

    /// Copying to multiple targets updates every target period in one undo
    /// slot, while skipping unchanged rows.
    #[test]
    fn duplicate_period_copies_to_multiple_targets_in_one_op() {
        let mut base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let first_period = period_at(base.get_data(), 0);
        let second_period = period_at(base.get_data(), 1);
        let third_period = period_at(base.get_data(), 2);
        let harry = student_by_surname(base.get_data(), "Potter", "Harry");
        let hermione = student_by_surname(base.get_data(), "Granger", "Hermione");

        let mut changed = live_row(base.get_data(), first_period, arithmancie);
        changed.insert(harry);
        changed.remove(&hermione);
        seed(
            &mut base,
            Op::Assignment(AssignmentOp::SetRow(
                first_period,
                arithmancie,
                changed.clone(),
            )),
        );

        let op = AssignmentsUpdateOp::DuplicatePeriod(
            first_period,
            BTreeSet::from([second_period, third_period]),
        );
        let (mut state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            state.get_undo_name().map(String::as_str),
            Some("Dupliquer les inscriptions d'une période"),
        );
        // Exactly two SetRows: Arithmancie on P2 and Arithmancie on P3.
        assert_eq!(landed_ops(&state).len(), 2);
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![
                    Op::Assignment(AssignmentOp::SetRow(
                        second_period,
                        arithmancie,
                        changed.clone(),
                    )),
                    Op::Assignment(AssignmentOp::SetRow(third_period, arithmancie, changed)),
                ],
            )
            .get_data(),
        );

        // One undo restores both target periods at once.
        state
            .undo()
            .expect("duplicating to multiple targets lands as a single undo slot");
        assert_eq!(state.get_data(), base.get_data());
    }

    /// Empty target set on a valid source period is a clean no-op.
    #[test]
    fn duplicate_period_with_empty_targets_is_a_noop() {
        let base = hogwarts();
        let first_period = period_at(base.get_data(), 0);

        let op = AssignmentsUpdateOp::DuplicatePeriod(first_period, BTreeSet::new());
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(state.get_data(), base.get_data());
        assert!(landed_ops(&state).is_empty());
    }

    /// The reported bug: duplicating into a period with no enrolments yet —
    /// the state a fresh period or a newly added subject is in — copied
    /// nothing. The table is sparse, a row with nobody in it is absent, and
    /// the composite iterated the *target* period's rows to decide what to
    /// copy; an absent row was skipped, so the one situation the button
    /// exists for was the one it did nothing in.
    #[test]
    fn duplicate_period_fills_a_row_the_target_period_does_not_have_yet() {
        let mut base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let first_period = period_at(base.get_data(), 0);
        let second_period = period_at(base.get_data(), 1);

        // Nobody is enrolled in Arithmancie on the second period: no row.
        seed(
            &mut base,
            Op::Assignment(AssignmentOp::SetRow(
                second_period,
                arithmancie,
                BTreeSet::new(),
            )),
        );
        assert_eq!(
            row(base.get_data(), second_period, arithmancie),
            None,
            "an emptied row is stored as no row at all"
        );

        let op =
            AssignmentsUpdateOp::DuplicatePeriod(first_period, BTreeSet::from([second_period]));
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        let expected_row = live_row(base.get_data(), first_period, arithmancie);
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![Op::Assignment(AssignmentOp::SetRow(
                    second_period,
                    arithmancie,
                    expected_row
                ))],
            )
            .get_data(),
        );
    }

    /// The mirror image: duplication makes the target period match the source
    /// one, so a subject with nobody enrolled on the source period gets its
    /// target row cleared, not left as it was.
    #[test]
    fn duplicate_period_clears_a_row_the_source_period_does_not_have() {
        let mut base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let first_period = period_at(base.get_data(), 0);
        let second_period = period_at(base.get_data(), 1);

        // Nobody is enrolled in Arithmancie on the first period: no row.
        seed(
            &mut base,
            Op::Assignment(AssignmentOp::SetRow(
                first_period,
                arithmancie,
                BTreeSet::new(),
            )),
        );
        assert!(
            row(base.get_data(), second_period, arithmancie).is_some(),
            "the target period should still have a row to clear"
        );

        let op =
            AssignmentsUpdateOp::DuplicatePeriod(first_period, BTreeSet::from([second_period]));
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![Op::Assignment(AssignmentOp::SetRow(
                    second_period,
                    arithmancie,
                    BTreeSet::new()
                ))],
            )
            .get_data(),
        );
    }

    /// The exclusion rule: a student either period excludes keeps whatever
    /// status they have instead of copying the source period's. Copying
    /// blindly would put Ginny — who is not there for the target period — back
    /// into the row, which the state layer would refuse outright; and Ron —
    /// who is excluded on the source period — must keep his enrolment on the
    /// target period instead of being unenrolled.
    #[test]
    fn duplicate_period_keeps_the_current_status_of_a_student_excluded_on_source_or_target() {
        let mut base = hogwarts();
        let quidditch = subject_by_name(base.get_data(), "Entrainement de Quidditch");
        let first_period = period_at(base.get_data(), 0);
        let second_period = period_at(base.get_data(), 1);
        let harry = student_by_surname(base.get_data(), "Potter", "Harry");
        let ginny = student_by_surname(base.get_data(), "Weasley", "Ginny");
        let ron = student_by_surname(base.get_data(), "Weasley", "Ron");

        // Ginny drops out of the target period; the cascade takes her out of
        // the rows she was in there.
        exclude_student(&mut base, ginny, second_period);
        // Ron drops out of the source period; he stays enrolled in Quidditch
        // on the target period and must keep that enrolment.
        exclude_student(&mut base, ron, first_period);
        // Harry leaves the second period's Quidditch, so the copy has
        // something visible to restore.
        let mut without_harry = live_row(base.get_data(), second_period, quidditch);
        without_harry.remove(&harry);
        seed(
            &mut base,
            Op::Assignment(AssignmentOp::SetRow(
                second_period,
                quidditch,
                without_harry,
            )),
        );
        assert!(
            live_row(base.get_data(), first_period, quidditch).contains(&ginny),
            "Ginny should still be in the source period's row"
        );
        assert!(
            !live_row(base.get_data(), first_period, quidditch).contains(&ron),
            "Ron should be absent from the source period's row"
        );
        assert!(
            live_row(base.get_data(), second_period, quidditch).contains(&ron),
            "Ron should still be enrolled on the target period"
        );

        let op =
            AssignmentsUpdateOp::DuplicatePeriod(first_period, BTreeSet::from([second_period]));
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        let mut expected_row = live_row(base.get_data(), first_period, quidditch);
        expected_row.remove(&ginny);
        expected_row.insert(ron);
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![Op::Assignment(AssignmentOp::SetRow(
                    second_period,
                    quidditch,
                    expected_row
                ))],
            )
            .get_data(),
        );
    }

    /// A subject excluded from the target period is skipped — writing a row
    /// there would break `AssignmentForSubjectNotRunningOnPeriod`.
    #[test]
    fn duplicate_period_leaves_alone_a_subject_excluded_from_target_period() {
        let mut base = hogwarts();
        let quidditch = subject_by_name(base.get_data(), "Entrainement de Quidditch");
        let first_period = period_at(base.get_data(), 0);
        let second_period = period_at(base.get_data(), 1);
        exclude_subject(&mut base, quidditch, second_period);

        assert!(
            row(base.get_data(), first_period, quidditch).is_some(),
            "the source period should still run Quidditch — that is what could be copied"
        );

        let op =
            AssignmentsUpdateOp::DuplicatePeriod(first_period, BTreeSet::from([second_period]));
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(row(state.get_data(), second_period, quidditch), None);
        assert_eq!(state.get_data(), base.get_data());
        assert!(landed_ops(&state).is_empty());
    }

    /// The other skip: a subject excluded from the *source* period has
    /// nothing to copy from, so its target row stays as it is instead of
    /// being cleared.
    #[test]
    fn duplicate_period_leaves_alone_a_subject_excluded_from_source_period() {
        let mut base = hogwarts();
        let quidditch = subject_by_name(base.get_data(), "Entrainement de Quidditch");
        let first_period = period_at(base.get_data(), 0);
        let second_period = period_at(base.get_data(), 1);
        exclude_subject(&mut base, quidditch, first_period);

        assert!(
            row(base.get_data(), second_period, quidditch).is_some(),
            "the target period should still run Quidditch, row intact"
        );

        let op =
            AssignmentsUpdateOp::DuplicatePeriod(first_period, BTreeSet::from([second_period]));
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(state.get_data(), base.get_data());
        assert!(landed_ops(&state).is_empty());
    }

    /// Invalid source, invalid target, and source-in-targets are rejected
    /// atomically before any row is mutated, with deterministic error
    /// precedence (`InvalidPeriodId` before `SourceInTargets`).
    #[test]
    fn duplicate_period_rejects_invalid_periods_and_source_in_targets_atomically() {
        let mut base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let first_period = period_at(base.get_data(), 0);
        let second_period = period_at(base.get_data(), 1);
        let harry = student_by_surname(base.get_data(), "Potter", "Harry");

        // Make `first_period` differ from `second_period` so a non-atomic
        // implementation would visibly mutate `second_period` before failing on
        // a later target.
        let mut changed = live_row(base.get_data(), first_period, arithmancie);
        changed.insert(harry);
        seed(
            &mut base,
            Op::Assignment(AssignmentOp::SetRow(first_period, arithmancie, changed)),
        );

        let mut session = CascadeSession::new(base.clone());
        for (op, expected) in [
            (
                AssignmentsUpdateOp::DuplicatePeriod(dangling_period(), BTreeSet::new()),
                DuplicatePeriodError::InvalidPeriodId(dangling_period()),
            ),
            (
                AssignmentsUpdateOp::DuplicatePeriod(
                    dangling_period(),
                    BTreeSet::from([second_period]),
                ),
                DuplicatePeriodError::InvalidPeriodId(dangling_period()),
            ),
            (
                AssignmentsUpdateOp::DuplicatePeriod(
                    dangling_period(),
                    BTreeSet::from([dangling_period()]),
                ),
                DuplicatePeriodError::InvalidPeriodId(dangling_period()),
            ),
            (
                AssignmentsUpdateOp::DuplicatePeriod(
                    first_period,
                    BTreeSet::from([second_period, dangling_period()]),
                ),
                DuplicatePeriodError::InvalidPeriodId(dangling_period()),
            ),
            (
                AssignmentsUpdateOp::DuplicatePeriod(first_period, BTreeSet::from([first_period])),
                DuplicatePeriodError::SourceInTargets(first_period),
            ),
            (
                AssignmentsUpdateOp::DuplicatePeriod(
                    first_period,
                    BTreeSet::from([second_period, first_period]),
                ),
                DuplicatePeriodError::SourceInTargets(first_period),
            ),
            (
                AssignmentsUpdateOp::DuplicatePeriod(
                    first_period,
                    BTreeSet::from([first_period, dangling_period()]),
                ),
                DuplicatePeriodError::InvalidPeriodId(dangling_period()),
            ),
        ] {
            assert_eq!(
                op.apply_to_session(&mut session).unwrap_err(),
                AssignmentsUpdateError::DuplicatePeriod(expected),
                "{op:?}",
            );
            assert_eq!(
                session.get_data(),
                base.get_data(),
                "failed op must not mutate session: {op:?}",
            );
        }

        let (_state, warnings) = session.commit("Rien".into());
        assert!(warnings.is_empty(), "nothing was applied: {warnings:?}");
    }

    #[test]
    fn assign_all_periods_true_assigns_student_across_all_periods() {
        let base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let harry = student_by_surname(base.get_data(), "Potter", "Harry");
        let periods: Vec<_> = (0..3).map(|i| period_at(base.get_data(), i)).collect();

        let mut expected_ops = Vec::new();
        for &period in &periods {
            let before = live_row(base.get_data(), period, arithmancie);
            assert!(
                !before.contains(&harry),
                "the fixture's Harry should not take Arithmancie on period {period:?} yet"
            );
            let mut after = before;
            after.insert(harry);
            expected_ops.push(Op::Assignment(AssignmentOp::SetRow(
                period,
                arithmancie,
                after,
            )));
        }

        let op = AssignmentsUpdateOp::AssignAllPeriods(harry, arithmancie, true);
        assert_eq!(
            op.get_desc(),
            "Inscrire un élève à une matière sur toutes les périodes"
        );
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            state.get_data(),
            expected_document(&base, expected_ops).get_data(),
        );
    }

    #[test]
    fn assign_all_periods_false_unassigns_student_across_all_periods() {
        let base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let hermione = student_by_surname(base.get_data(), "Granger", "Hermione");
        let periods: Vec<_> = (0..3).map(|i| period_at(base.get_data(), i)).collect();

        let mut expected_ops = Vec::new();
        for &period in &periods {
            let before = live_row(base.get_data(), period, arithmancie);
            assert!(
                before.contains(&hermione),
                "the fixture's Hermione should take Arithmancie on period {period:?}"
            );
            let mut after = before;
            after.remove(&hermione);
            expected_ops.push(Op::Assignment(AssignmentOp::SetRow(
                period,
                arithmancie,
                after,
            )));
        }

        let op = AssignmentsUpdateOp::AssignAllPeriods(hermione, arithmancie, false);
        assert_eq!(
            op.get_desc(),
            "Désinscrire un élève d'une matière sur toutes les périodes"
        );
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            state.get_data(),
            expected_document(&base, expected_ops).get_data(),
        );
    }

    #[test]
    fn assign_all_periods_skips_excluded_subject_and_student_periods() {
        let mut base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let harry = student_by_surname(base.get_data(), "Potter", "Harry");
        let first_period = period_at(base.get_data(), 0);
        let second_period = period_at(base.get_data(), 1);
        let third_period = period_at(base.get_data(), 2);

        exclude_subject(&mut base, arithmancie, second_period);
        exclude_student(&mut base, harry, third_period);

        let mut expected_first = live_row(base.get_data(), first_period, arithmancie);
        assert!(!expected_first.contains(&harry));
        expected_first.insert(harry);

        let assign_op = AssignmentsUpdateOp::AssignAllPeriods(harry, arithmancie, true);
        let (assigned_state, warnings) = apply_alone(&base, &assign_op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            row(assigned_state.get_data(), second_period, arithmancie),
            None
        );
        assert!(
            !live_row(assigned_state.get_data(), third_period, arithmancie).contains(&harry),
            "Harry is excluded from the third period and must not be added there"
        );
        assert_eq!(
            assigned_state.get_data(),
            expected_document(
                &base,
                vec![Op::Assignment(AssignmentOp::SetRow(
                    first_period,
                    arithmancie,
                    expected_first
                ))],
            )
            .get_data(),
        );

        let unassign_op = AssignmentsUpdateOp::AssignAllPeriods(harry, arithmancie, false);
        let (unassigned_state, warnings) = apply_alone(&assigned_state, &unassign_op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(unassigned_state.get_data(), base.get_data());
    }

    #[test]
    fn assign_all_periods_is_a_noop_when_already_in_target_state_or_no_common_active_periods() {
        // Already unassigned on every period.
        let base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let harry = student_by_surname(base.get_data(), "Potter", "Harry");

        let (state, warnings) = apply_alone(
            &base,
            &AssignmentsUpdateOp::AssignAllPeriods(harry, arithmancie, false),
        );
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(state.get_data(), base.get_data());

        // No period where both student and subject are active.
        let mut disjoint = hogwarts();
        let first_period = period_at(disjoint.get_data(), 0);
        let second_period = period_at(disjoint.get_data(), 1);
        let third_period = period_at(disjoint.get_data(), 2);
        exclude_subject(&mut disjoint, arithmancie, first_period);
        exclude_student(&mut disjoint, harry, second_period);
        exclude_student(&mut disjoint, harry, third_period);

        for status in [true, false] {
            let (state, warnings) = apply_alone(
                &disjoint,
                &AssignmentsUpdateOp::AssignAllPeriods(harry, arithmancie, status),
            );
            assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
            assert_eq!(state.get_data(), disjoint.get_data());
        }

        // Document with zero periods.
        let mut empty_periods = AppState::<Data, String>::new(Data::new());
        let Some(collomatique_state_colloscopes::NewId::StudentId(student_id)) = empty_periods
            .apply(
                Op::Student(StudentOp::Add(
                    collomatique_state_colloscopes::students::Student::default(),
                )),
                "Add student".into(),
            )
            .expect("adding student succeeds")
        else {
            panic!("expected StudentId");
        };
        let Some(collomatique_state_colloscopes::NewId::SubjectId(subject_id)) = empty_periods
            .apply(
                Op::Subject(SubjectOp::AddAfter(
                    None,
                    collomatique_state_colloscopes::Subject {
                        parameters: collomatique_state_colloscopes::SubjectParameters {
                            name: "Math".into(),
                            interrogation_parameters: None,
                        },
                        excluded_periods: BTreeSet::new(),
                        week_pattern: None,
                    },
                )),
                "Add subject".into(),
            )
            .expect("adding subject succeeds")
        else {
            panic!("expected SubjectId");
        };

        for status in [true, false] {
            let (state, warnings) = apply_alone(
                &empty_periods,
                &AssignmentsUpdateOp::AssignAllPeriods(student_id, subject_id, status),
            );
            assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
            assert_eq!(state.get_data(), empty_periods.get_data());
        }
    }

    #[test]
    fn assign_all_periods_refuses_dead_student_and_dead_subject_in_parameter_order() {
        let base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let harry = student_by_surname(base.get_data(), "Potter", "Harry");

        let mut session = CascadeSession::new(base.clone());

        assert_eq!(
            AssignmentsUpdateOp::AssignAllPeriods(dangling_student(), arithmancie, true)
                .apply_to_session(&mut session)
                .unwrap_err(),
            AssignmentsUpdateError::AssignAllPeriods(AssignAllPeriodsError::InvalidStudentId(
                dangling_student()
            )),
        );
        assert_eq!(
            AssignmentsUpdateOp::AssignAllPeriods(harry, dangling_subject(), true)
                .apply_to_session(&mut session)
                .unwrap_err(),
            AssignmentsUpdateError::AssignAllPeriods(AssignAllPeriodsError::InvalidSubjectId(
                dangling_subject()
            )),
        );
        // When both ids are invalid, student_id is checked first (matching parameter order).
        assert_eq!(
            AssignmentsUpdateOp::AssignAllPeriods(dangling_student(), dangling_subject(), false)
                .apply_to_session(&mut session)
                .unwrap_err(),
            AssignmentsUpdateError::AssignAllPeriods(AssignAllPeriodsError::InvalidStudentId(
                dangling_student()
            )),
        );

        assert_eq!(session.get_data(), base.get_data());
        let (_state, warnings) = session.commit("Rien".into());
        assert!(warnings.is_empty(), "nothing was applied: {warnings:?}");
    }

    #[test]
    fn assign_all_for_all_periods_true_fills_active_periods_and_skips_exclusions() {
        let mut base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let first_period = period_at(base.get_data(), 0);
        let second_period = period_at(base.get_data(), 1);
        let third_period = period_at(base.get_data(), 2);
        let ginny = student_by_surname(base.get_data(), "Weasley", "Ginny");

        exclude_subject(&mut base, arithmancie, second_period);
        exclude_student(&mut base, ginny, third_period);

        let all = all_students(base.get_data());
        let mut all_without_ginny = all.clone();
        all_without_ginny.remove(&ginny);

        let op = AssignmentsUpdateOp::AssignAllForAllPeriods(arithmancie, true);
        assert_eq!(
            op.get_desc(),
            "Inscrire tous les élèves à une matière sur toutes les périodes"
        );
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(row(state.get_data(), second_period, arithmancie), None);
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![
                    Op::Assignment(AssignmentOp::SetRow(first_period, arithmancie, all)),
                    Op::Assignment(AssignmentOp::SetRow(
                        third_period,
                        arithmancie,
                        all_without_ginny,
                    )),
                ],
            )
            .get_data(),
        );
    }

    #[test]
    fn assign_all_for_all_periods_false_clears_every_active_period() {
        let mut base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        let first_period = period_at(base.get_data(), 0);
        let second_period = period_at(base.get_data(), 1);
        let third_period = period_at(base.get_data(), 2);

        exclude_subject(&mut base, arithmancie, second_period);

        let op = AssignmentsUpdateOp::AssignAllForAllPeriods(arithmancie, false);
        assert_eq!(
            op.get_desc(),
            "Désinscrire tous les élèves d'une matière sur toutes les périodes"
        );
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(row(state.get_data(), first_period, arithmancie), None);
        assert_eq!(row(state.get_data(), second_period, arithmancie), None);
        assert_eq!(row(state.get_data(), third_period, arithmancie), None);
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![
                    Op::Assignment(AssignmentOp::SetRow(
                        first_period,
                        arithmancie,
                        BTreeSet::new(),
                    )),
                    Op::Assignment(AssignmentOp::SetRow(
                        third_period,
                        arithmancie,
                        BTreeSet::new(),
                    )),
                ],
            )
            .get_data(),
        );
    }

    #[test]
    fn assign_all_for_all_periods_is_a_noop_when_subject_has_no_active_periods() {
        // Subject excluded from every period in the document.
        let mut base = hogwarts();
        let arithmancie = subject_by_name(base.get_data(), "Arithmancie");
        for i in 0..3 {
            let period = period_at(base.get_data(), i);
            exclude_subject(&mut base, arithmancie, period);
        }

        for status in [true, false] {
            let (state, warnings) = apply_alone(
                &base,
                &AssignmentsUpdateOp::AssignAllForAllPeriods(arithmancie, status),
            );
            assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
            assert_eq!(state.get_data(), base.get_data());
        }

        // Document with zero periods.
        let mut empty_periods = AppState::<Data, String>::new(Data::new());
        let Some(collomatique_state_colloscopes::NewId::SubjectId(subject_id)) = empty_periods
            .apply(
                Op::Subject(SubjectOp::AddAfter(
                    None,
                    collomatique_state_colloscopes::Subject {
                        parameters: collomatique_state_colloscopes::SubjectParameters {
                            name: "Math".into(),
                            interrogation_parameters: None,
                        },
                        excluded_periods: BTreeSet::new(),
                        week_pattern: None,
                    },
                )),
                "Add subject".into(),
            )
            .expect("adding subject succeeds")
        else {
            panic!("expected SubjectId");
        };

        for status in [true, false] {
            let (state, warnings) = apply_alone(
                &empty_periods,
                &AssignmentsUpdateOp::AssignAllForAllPeriods(subject_id, status),
            );
            assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
            assert_eq!(state.get_data(), empty_periods.get_data());
        }
    }

    #[test]
    fn assign_all_for_all_periods_refuses_a_dead_subject() {
        let base = hogwarts();
        let mut session = CascadeSession::new(base.clone());

        for status in [true, false] {
            assert_eq!(
                AssignmentsUpdateOp::AssignAllForAllPeriods(dangling_subject(), status)
                    .apply_to_session(&mut session)
                    .unwrap_err(),
                AssignmentsUpdateError::AssignAllForAllPeriods(
                    AssignAllForAllPeriodsError::InvalidSubjectId(dangling_subject())
                ),
            );
        }

        assert_eq!(session.get_data(), base.get_data());
        let (_state, warnings) = session.commit("Rien".into());
        assert!(warnings.is_empty(), "nothing was applied: {warnings:?}");
    }
}
