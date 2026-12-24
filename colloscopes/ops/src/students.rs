use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum StudentsUpdateOp {
    AddNewStudent(collomatique_state_colloscopes::students::Student),
    UpdateStudent(
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::students::Student,
    ),
    DeleteStudent(collomatique_state_colloscopes::StudentId),
    /// Copies every student's presence/exclusion status from the source period
    /// to each target period in one undo slot.
    DuplicatePeriodPresence(
        collomatique_state_colloscopes::PeriodId,
        std::collections::BTreeSet<collomatique_state_colloscopes::PeriodId>,
    ),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum StudentsUpdateError {
    #[error(transparent)]
    AddNewStudent(#[from] AddNewStudentError),
    #[error(transparent)]
    UpdateStudent(#[from] UpdateStudentError),
    #[error(transparent)]
    DeleteStudent(#[from] DeleteStudentError),
    #[error(transparent)]
    DuplicatePeriodPresence(#[from] DuplicatePeriodPresenceError),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum AddNewStudentError {
    #[error("Period ID {0:?} is invalid")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum UpdateStudentError {
    #[error("Student ID {0:?} is invalid")]
    InvalidStudentId(collomatique_state_colloscopes::StudentId),
    #[error("Period ID {0:?} is invalid")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum DeleteStudentError {
    #[error("Student ID {0:?} is invalid")]
    InvalidStudentId(collomatique_state_colloscopes::StudentId),
}

#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum DuplicatePeriodPresenceError {
    #[error("Period ID {0:?} is invalid")]
    InvalidPeriodId(collomatique_state_colloscopes::PeriodId),
    #[error("Source period ID {0:?} cannot also be a target period")]
    SourceInTargets(collomatique_state_colloscopes::PeriodId),
}

impl StudentsUpdateOp {
    pub(crate) fn apply_to_session<T: collomatique_state::traits::Manager<Data = Data>>(
        &self,
        session: &mut CascadeSession<T>,
    ) -> Result<Option<collomatique_state_colloscopes::StudentId>, StudentsUpdateError> {
        match self {
            Self::AddNewStudent(student) => {
                let result = session
                    .apply(collomatique_state_colloscopes::Op::Student(
                        collomatique_state_colloscopes::StudentOp::Add(student.clone()),
                    ))
                    .map_err(|e| {
                        use collomatique_state_colloscopes::{
                            Error, FixableInvariant, PeriodRefSite, Reference,
                        };
                        match &e {
                            // The pre-op state was valid, so any period dangle
                            // in the set was introduced by this Add: it is the
                            // bad excluded-period id of its own payload. And
                            // the cascade cannot take it back out — the student
                            // went back with the rolled-back op, so the map
                            // finds nobody holding that exclusion and the
                            // target is convicted.
                            Error::BrokenInvariants(set) => {
                                for inv in set {
                                    if let FixableInvariant::DanglingFk(Reference::Period {
                                        target,
                                        site: PeriodRefSite::StudentExcludedPeriods(_),
                                    }) = inv
                                    {
                                        return AddNewStudentError::InvalidPeriodId(*target);
                                    }
                                }
                                panic!("Unexpected invariant breaks during AddNewStudent: {set:?}");
                            }
                            _ => panic!("Unexpected error during AddNewStudent: {e:?}"),
                        }
                    })?;
                let Some(collomatique_state_colloscopes::NewId::StudentId(new_id)) = result else {
                    panic!("Unexpected result from StudentOp::Add");
                };
                Ok(Some(new_id))
            }
            Self::UpdateStudent(student_id, student) => {
                let result = session
                    .apply(collomatique_state_colloscopes::Op::Student(
                        collomatique_state_colloscopes::StudentOp::Update(
                            *student_id,
                            student.clone(),
                        ),
                    ))
                    .map_err(|e| {
                        use collomatique_state_colloscopes::{
                            Error, FixableInvariant, InvalidOp, PeriodRefSite, PrecheckError,
                            Reference, StudentPrecheckError,
                        };
                        match &e {
                            Error::InvalidOp(InvalidOp::Precheck(PrecheckError::Student(se))) => {
                                match se {
                                    StudentPrecheckError::InvalidStudentId(id) => {
                                        UpdateStudentError::InvalidStudentId(*id)
                                    }
                                    StudentPrecheckError::StudentIdAlreadyExists(_) => panic!(
                                        "Unexpected StudentPrecheckError during UpdateStudent: {e:?}"
                                    ),
                                }
                            }
                            Error::BrokenInvariants(set) => {
                                // Same shape as the Add: the excluded-period
                                // ids are the payload's own, and the student in
                                // the state still holds their old set, so there
                                // is nothing there for the map to take out.
                                for inv in set {
                                    if let FixableInvariant::DanglingFk(Reference::Period {
                                        target,
                                        site: PeriodRefSite::StudentExcludedPeriods(_),
                                    }) = inv
                                    {
                                        return UpdateStudentError::InvalidPeriodId(*target);
                                    }
                                }
                                // The old body's second scan is gone with the
                                // cleaning: a student who now excludes a period
                                // they were assigned on is repaired by the
                                // cascade (`AssignedStudentNotPresentForPeriod`
                                // -> the row is rebuilt without them), never
                                // returned here.
                                panic!("Unexpected invariant breaks during UpdateStudent: {set:?}");
                            }
                            _ => panic!("Unexpected error during UpdateStudent: {e:?}"),
                        }
                    })?;

                assert!(result.is_none());

                Ok(None)
            }
            Self::DeleteStudent(student_id) => {
                let result = session
                    .apply(collomatique_state_colloscopes::Op::Student(
                        collomatique_state_colloscopes::StudentOp::Remove(*student_id),
                    ))
                    .map_err(|e| {
                        use collomatique_state_colloscopes::{
                            Error, InvalidOp, PrecheckError, StudentPrecheckError,
                        };
                        match &e {
                            Error::InvalidOp(InvalidOp::Precheck(PrecheckError::Student(se))) => {
                                match se {
                                    StudentPrecheckError::InvalidStudentId(id) => {
                                        DeleteStudentError::InvalidStudentId(*id)
                                    }
                                    StudentPrecheckError::StudentIdAlreadyExists(_) => panic!(
                                        "Unexpected StudentPrecheckError during DeleteStudent: {e:?}"
                                    ),
                                }
                            }
                            // The old `BrokenInvariants` arm — three
                            // cleaned-before panics and a catch-all — is gone:
                            // every place that named the student is repaired by
                            // the cascade, each repair logged.
                            _ => panic!("Unexpected error during DeleteStudent: {e:?}"),
                        }
                    })?;

                assert!(result.is_none());

                Ok(None)
            }
            Self::DuplicatePeriodPresence(source_period_id, target_period_ids) => {
                {
                    let params = &session.get_data().get_inner_data().params;
                    if params
                        .periods
                        .find_period_position(*source_period_id)
                        .is_none()
                    {
                        return Err(DuplicatePeriodPresenceError::InvalidPeriodId(
                            *source_period_id,
                        )
                        .into());
                    }

                    for target_id in target_period_ids {
                        if params.periods.find_period_position(*target_id).is_none() {
                            return Err(
                                DuplicatePeriodPresenceError::InvalidPeriodId(*target_id).into()
                            );
                        }
                    }

                    if target_period_ids.contains(source_period_id) {
                        return Err(DuplicatePeriodPresenceError::SourceInTargets(
                            *source_period_id,
                        )
                        .into());
                    }
                }

                if target_period_ids.is_empty() {
                    return Ok(None);
                }

                // Snapshot once before the loop (the frame rule): updating a
                // student's excluded periods may cascade assignment/override
                // repairs, but never adds/removes students or periods.
                let students: Vec<_> = session
                    .get_data()
                    .get_inner_data()
                    .params
                    .students
                    .student_map
                    .iter()
                    .map(|(student_id, student)| (student_id, student.clone()))
                    .collect();

                for (student_id, mut student) in students {
                    let source_excluded = student.excluded_periods.contains(source_period_id);
                    let mut changed = false;
                    for &target_id in target_period_ids {
                        if source_excluded {
                            changed |= student.excluded_periods.insert(target_id);
                        } else {
                            changed |= student.excluded_periods.remove(&target_id);
                        }
                    }

                    if changed {
                        let result = session
                            .apply(collomatique_state_colloscopes::Op::Student(
                                collomatique_state_colloscopes::StudentOp::Update(
                                    student_id, student,
                                ),
                            ))
                            .expect(
                                "the cascade repairs whatever newly excluded periods contradict",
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
            StudentsUpdateOp::AddNewStudent(_desc) => "Ajouter un élève".into(),
            StudentsUpdateOp::UpdateStudent(_id, _desc) => "Modifier un élève".into(),
            StudentsUpdateOp::DeleteStudent(_id) => "Supprimer un élève".into(),
            StudentsUpdateOp::DuplicatePeriodPresence(_source, _targets) => {
                "Dupliquer les présences d'une période".into()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! A student is named from five different places — the prefilled groups of
    //! a group list, the excluded set of an automatic one, the per-student
    //! settings, the assignments rows, and the colloscope's group placements —
    //! and references only the periods they are away for. So this is the
    //! family with the widest deletion cascade of all, and the one where the
    //! old world's three cleaned-before panics were doing the most work.
    //!
    //! Two of those five sites the frozen hogwarts base cannot show: both of
    //! its group lists are prefilled (so nobody is excluded from one) and it
    //! carries no colloscope at all. The delete fixture on hogwarts pins the
    //! other three, and a tiny in-process document — whose whole content reads
    //! at a glance — pins those two.
    //!
    //! What the fixtures pin, family-wide: the repairs the cascade had to make
    //! (as the exact [Fix] list, in application order) *and* the document they
    //! produced (rebuilt by replaying those very ops on the base), plus the
    //! whole error surface — the state layer's student precheck, translated by
    //! the update and the delete, and the dangling-period scan the payload
    //! causes on the add and the update.

    use super::*;
    use crate::test_utils::{fixes, hogwarts};
    use collomatique_state::AppState;
    use collomatique_state::traits::Manager;
    use collomatique_state_colloscopes::{
        AnnotatedOp, AssignmentOp, ColloscopeOp, Fix, GroupListOp, NewId, NonEmptyRangeInclusive,
        Op, PersonWithContact, SettingsOp, StudentOp,
        group_lists::{GroupList, GroupListParameters},
        ids::{GroupListId, Id, PeriodId, StudentId, SubjectId},
        ops::AnnotatedStudentOp,
        students::Student,
    };
    use std::collections::{BTreeMap, BTreeSet};
    use std::num::NonZeroU32;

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

    fn student_of(data: &Data, student: StudentId) -> Student {
        data.get_inner_data()
            .params
            .students
            .student_map
            .get(&student)
            .expect("the fixture's student should be live")
            .clone()
    }

    /// The group lists holding `student` in the colloscope, in id order.
    fn placed_lists_holding(data: &Data, student: StudentId) -> Vec<GroupListId> {
        data.get_inner_data()
            .colloscope
            .group_lists_iter()
            .filter(|(_id, placements)| placements.contains_key(&student))
            .map(|(id, _placements)| id)
            .collect()
    }

    /// A colloscope placement map with `student` removed — the value the
    /// cascade is expected to write back.
    fn placements_without(
        data: &Data,
        group_list: GroupListId,
        student: StudentId,
    ) -> BTreeMap<StudentId, u32> {
        let mut rebuilt = data
            .get_inner_data()
            .colloscope
            .group_list(group_list)
            .cloned()
            .expect("the fixture's group list should carry placements");
        rebuilt.remove(&student);
        rebuilt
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

    /// Every assignments row holding `student`, in key order — which is the
    /// order the cascade meets them — each already rebuilt without them.
    fn rows_holding(
        data: &Data,
        student: StudentId,
    ) -> Vec<(PeriodId, SubjectId, BTreeSet<StudentId>)> {
        data.get_inner_data()
            .params
            .assignments
            .iter()
            .filter(|(_period, _subject, students)| students.contains(&student))
            .map(|(period, subject, students)| {
                let mut rebuilt = students.clone();
                rebuilt.remove(&student);
                (period, subject, rebuilt)
            })
            .collect()
    }

    fn new_student(
        surname: &str,
        firstname: &str,
        excluded_periods: BTreeSet<PeriodId>,
    ) -> Student {
        Student {
            desc: PersonWithContact {
                surname: surname.into(),
                firstname: firstname.into(),
                tel: None,
                email: None,
            },
            excluded_periods,
        }
    }

    /// Ids no document ever issued.
    fn dangling_student() -> StudentId {
        unsafe { StudentId::new(1u64 << 40) }
    }

    fn dangling_period() -> PeriodId {
        unsafe { PeriodId::new(1u64 << 40) }
    }

    /// Replays `ops` on a clone of `base`: the document a fixture expects,
    /// written as the elementary ops it expects the cascade to have landed —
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

    /// Runs one op alone on `base` and hands back what the document became and
    /// what the cascade had to repair on the way.
    fn apply_alone(
        base: &AppState<Data, String>,
        op: &StudentsUpdateOp,
    ) -> (AppState<Data, String>, Vec<CascadeWarning>) {
        let mut session = CascadeSession::new(base.clone());
        op.apply_to_session(&mut session)
            .unwrap_or_else(|e| panic!("{op:?} should land, got {e:?}"));

        session.commit(op.get_desc())
    }

    /// A new student references only the periods they are away for, so nothing
    /// in the document can need repairing: the id comes back and the warning
    /// log stays empty.
    #[test]
    fn adding_a_student_creates_them_and_warns_about_nothing() {
        let base = hogwarts();
        let second_period = period_at(base.get_data(), 1);
        let luna = new_student("Lovegood", "Lucy", BTreeSet::from([second_period]));

        let mut session = CascadeSession::new(base.clone());
        let op = StudentsUpdateOp::AddNewStudent(luna.clone());
        let new_id = op
            .apply_to_session(&mut session)
            .expect("a live period is all this student names");
        let (state, warnings) = session.commit(op.get_desc());

        let new_id = new_id.expect("adding a student returns the id it issued");
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(student_of(state.get_data(), new_id), luna);
    }

    /// Changing a student's name touches nothing that anything else depends
    /// on: the update lands alone.
    #[test]
    fn renaming_a_student_warns_about_nothing() {
        let base = hogwarts();
        let hermione = student_by_name(base.get_data(), "Granger", "Hermione");

        let mut renamed = student_of(base.get_data(), hermione);
        renamed.desc.surname = "Granger-Weasley".into();

        let op = StudentsUpdateOp::UpdateStudent(hermione, renamed.clone());
        let (state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![Op::Student(StudentOp::Update(hermione, renamed))],
            )
            .get_data(),
        );
    }

    /// Deleting Hermione Granger cannot land alone: she is in a prefilled
    /// group of both group lists, she is the one student with limits of her
    /// own, and she is enrolled in seven subjects on each of the three
    /// periods. Every one of those is a reference to her, and the cascade
    /// takes them out one at a time, in the canonical order of the sites —
    /// prefilled groups (by list id), then settings, then the assignments rows
    /// (by period, then subject).
    ///
    /// Where the old world refused the removal until its own cleaning loop had
    /// emptied the way — and panicked with « … should be cleaned before
    /// removing students » if it had missed one — the family op now issues the
    /// single elementary removal and reports what it cost.
    #[test]
    fn deleting_a_student_takes_every_reference_to_them_with_it() {
        let base = hogwarts();
        let hermione = student_by_name(base.get_data(), "Granger", "Hermione");
        let lists = placed_lists_holding(base.get_data(), hermione);
        let rows = rows_holding(base.get_data(), hermione);
        assert_eq!(
            lists,
            vec![
                group_list_by_name(base.get_data(), "Liste principale"),
                group_list_by_name(base.get_data(), "Divination"),
            ],
            "the fixture should hold Hermione in both of its placed lists"
        );
        assert!(
            base.get_data()
                .get_inner_data()
                .params
                .settings
                .students
                .contains(&hermione),
            "the fixture's Hermione should be the one student with limits of her own"
        );
        assert_eq!(rows.len(), 21, "seven subjects on each of three periods");

        let mut expected_fixes = vec![Fix::ClearStudentSettings { student: hermione }];
        let mut expected_ops = vec![Op::Settings(SettingsOp::SetStudent(hermione, None))];
        for (period, subject, rebuilt) in rows {
            expected_fixes.push(Fix::RemoveStudentFromAssignmentRow {
                period,
                subject,
                student: hermione,
                rebuilt: rebuilt.clone(),
            });
            expected_ops.push(Op::Assignment(AssignmentOp::SetRow(
                period, subject, rebuilt,
            )));
        }
        for gl_id in lists {
            let rebuilt = placements_without(base.get_data(), gl_id, hermione);
            expected_fixes.push(Fix::RemoveStudentColloscopePlacement {
                group_list: gl_id,
                student: hermione,
                rebuilt: rebuilt.clone(),
            });
            expected_ops.push(Op::Colloscope(ColloscopeOp::SetGroupList(gl_id, rebuilt)));
        }
        expected_ops.push(Op::Student(StudentOp::Remove(hermione)));

        let op = StudentsUpdateOp::DeleteStudent(hermione);
        let (state, warnings) = apply_alone(&base, &op);

        assert_eq!(fixes(&warnings), expected_fixes);
        assert_eq!(
            state.get_data(),
            expected_document(&base, expected_ops).get_data(),
        );
    }

    /// Deleting a student takes their placement out of a colloscope row — the
    /// other placed student stays, which is what makes the rebuilt map worth
    /// asserting.
    #[test]
    fn deleting_a_student_takes_their_colloscope_place() {
        let mut base = AppState::new(Data::default());
        let hermione = add_student(&mut base, "Granger", "Hermione");
        let ron = add_student(&mut base, "Weasley", "Ron");
        let placing = add_group_list(&mut base, "Astronomie");
        set_placements(
            &mut base,
            placing,
            BTreeMap::from([(hermione, 0), (ron, 1)]),
        );

        let op = StudentsUpdateOp::DeleteStudent(hermione);
        let (state, warnings) = apply_alone(&base, &op);

        assert_eq!(
            fixes(&warnings),
            vec![Fix::RemoveStudentColloscopePlacement {
                group_list: placing,
                student: hermione,
                rebuilt: BTreeMap::from([(ron, 1)]),
            }],
        );
        assert_eq!(
            state.get_data(),
            expected_document(
                &base,
                vec![
                    Op::Colloscope(ColloscopeOp::SetGroupList(
                        placing,
                        BTreeMap::from([(ron, 1)]),
                    )),
                    Op::Student(StudentOp::Remove(hermione)),
                ],
            )
            .get_data(),
        );
    }

    /// Marking a student away for a period contradicts every enrolment they
    /// hold on it — the checker's `AssignedStudentNotPresentForPeriod`. The old
    /// world cleaned those rows first and panicked if it had missed one; the
    /// cascade rebuilds each row without her, in subject order, and says so.
    /// Her enrolments on the other two periods are untouched.
    #[test]
    fn excluding_a_period_takes_the_student_out_of_that_period_s_rows() {
        let base = hogwarts();
        let hermione = student_by_name(base.get_data(), "Granger", "Hermione");
        let first_period = period_at(base.get_data(), 0);
        let rows: Vec<_> = rows_holding(base.get_data(), hermione)
            .into_iter()
            .filter(|(period, _subject, _rebuilt)| *period == first_period)
            .collect();
        assert_eq!(rows.len(), 7, "Hermione takes seven subjects on the period");

        let mut away = student_of(base.get_data(), hermione);
        away.excluded_periods.insert(first_period);

        let op = StudentsUpdateOp::UpdateStudent(hermione, away.clone());
        let (state, warnings) = apply_alone(&base, &op);

        assert_eq!(
            fixes(&warnings),
            rows.iter()
                .map(
                    |(period, subject, rebuilt)| Fix::RemoveStudentFromAssignmentRow {
                        period: *period,
                        subject: *subject,
                        student: hermione,
                        rebuilt: rebuilt.clone(),
                    }
                )
                .collect::<Vec<_>>(),
        );
        let mut expected_ops: Vec<_> = rows
            .into_iter()
            .map(|(period, subject, rebuilt)| {
                Op::Assignment(AssignmentOp::SetRow(period, subject, rebuilt))
            })
            .collect();
        expected_ops.push(Op::Student(StudentOp::Update(hermione, away)));
        assert_eq!(
            state.get_data(),
            expected_document(&base, expected_ops).get_data(),
        );
    }

    /// The state layer's own precheck, translated by the two ops that name an
    /// existing student. A rejected op changes nothing and logs nothing: the
    /// engine put the document back before the error came out.
    #[test]
    fn a_dead_student_id_is_rejected_by_update_and_by_delete() {
        let base = hogwarts();
        let dangling = dangling_student();

        let mut session = CascadeSession::new(base.clone());

        assert_eq!(
            StudentsUpdateOp::UpdateStudent(
                dangling,
                new_student("Rusard", "Argus", BTreeSet::new())
            )
            .apply_to_session(&mut session)
            .unwrap_err(),
            StudentsUpdateError::UpdateStudent(UpdateStudentError::InvalidStudentId(dangling)),
        );
        assert_eq!(
            StudentsUpdateOp::DeleteStudent(dangling)
                .apply_to_session(&mut session)
                .unwrap_err(),
            StudentsUpdateError::DeleteStudent(DeleteStudentError::InvalidStudentId(dangling)),
        );

        assert_eq!(session.get_data(), base.get_data());
        let (_state, warnings) = session.commit("Rien".into());
        assert!(warnings.is_empty(), "nothing was applied: {warnings:?}");
    }

    /// A period id the payload made up dangles the moment the op lands. No
    /// student in the state excludes that period — the payload went back with
    /// the rolled-back op — so no repair can help: the map answers nothing,
    /// the engine convicts the op, and the scan turns the break back into the
    /// bad input it came from.
    #[test]
    fn a_dead_period_id_is_rejected_on_add_and_on_update() {
        let base = hogwarts();
        let hermione = student_by_name(base.get_data(), "Granger", "Hermione");
        let dangling = dangling_period();

        let mut hermione_away_forever = student_of(base.get_data(), hermione);
        hermione_away_forever.excluded_periods.insert(dangling);

        let mut session = CascadeSession::new(base.clone());

        assert_eq!(
            StudentsUpdateOp::AddNewStudent(new_student(
                "Rusard",
                "Argus",
                BTreeSet::from([dangling])
            ))
            .apply_to_session(&mut session)
            .unwrap_err(),
            StudentsUpdateError::AddNewStudent(AddNewStudentError::InvalidPeriodId(dangling)),
        );
        assert_eq!(
            StudentsUpdateOp::UpdateStudent(hermione, hermione_away_forever)
                .apply_to_session(&mut session)
                .unwrap_err(),
            StudentsUpdateError::UpdateStudent(UpdateStudentError::InvalidPeriodId(dangling)),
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

    /// Copying presence from one period to multiple targets updates both
    /// directions (present -> excluded and excluded -> present) in a single
    /// undo slot, and skips students whose exclusion status already matches.
    #[test]
    fn duplicating_period_presence_copies_both_directions_to_multiple_targets_in_one_undo_slot() {
        let mut base = hogwarts();
        let first = period_at(base.get_data(), 0);
        let second = period_at(base.get_data(), 1);
        let third = period_at(base.get_data(), 2);

        let hermione = student_by_name(base.get_data(), "Granger", "Hermione");
        let harry = student_by_name(base.get_data(), "Potter", "Harry");
        let ron = student_by_name(base.get_data(), "Weasley", "Ron");

        // Exclude Hermione from `first` (she will become excluded on `second` and `third`).
        // Exclude Harry from `second` and `third` (he is present on `first`, so he becomes
        // present on both `second` and `third`).
        // Leave Ron present on all three periods (untouched).
        for (student_id, excluded_periods) in [
            (hermione, BTreeSet::from([first])),
            (harry, BTreeSet::from([second, third])),
        ] {
            for &period_id in &excluded_periods {
                for (_p, subject, rebuilt) in rows_holding(base.get_data(), student_id)
                    .into_iter()
                    .filter(|(p, _, _)| *p == period_id)
                {
                    base.apply(
                        Op::Assignment(AssignmentOp::SetRow(period_id, subject, rebuilt)),
                        "Préparation".into(),
                    )
                    .expect("clearing assignments before excluding student");
                }
            }
            let mut updated = student_of(base.get_data(), student_id);
            updated.excluded_periods = excluded_periods;
            base.apply(
                Op::Student(StudentOp::Update(student_id, updated)),
                "Préparation".into(),
            )
            .expect("updating student exclusions");
        }

        // Also clear Hermione's assignments on `second` and `third` beforehand so this test
        // checks pure presence duplication without cascade warnings.
        for target in [second, third] {
            for (_p, subject, rebuilt) in rows_holding(base.get_data(), hermione)
                .into_iter()
                .filter(|(p, _, _)| *p == target)
            {
                base.apply(
                    Op::Assignment(AssignmentOp::SetRow(target, subject, rebuilt)),
                    "Préparation".into(),
                )
                .expect("clearing Hermione's target assignments");
            }
        }

        let op = StudentsUpdateOp::DuplicatePeriodPresence(first, BTreeSet::from([second, third]));
        let (mut state, warnings) = apply_alone(&base, &op);

        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(
            state.get_undo_name().map(String::as_str),
            Some("Dupliquer les présences d'une période"),
        );

        let mut expected_hermione = student_of(base.get_data(), hermione);
        expected_hermione.excluded_periods = BTreeSet::from([first, second, third]);
        let mut expected_harry = student_of(base.get_data(), harry);
        expected_harry.excluded_periods = BTreeSet::new();

        assert_eq!(student_of(state.get_data(), hermione), expected_hermione);
        assert_eq!(student_of(state.get_data(), harry), expected_harry);
        assert_eq!(
            student_of(state.get_data(), ron),
            student_of(base.get_data(), ron),
        );

        // Only Hermione and Harry changed; untouched students must not emit ops.
        let ops = landed_ops(&state);
        assert_eq!(
            ops.len(),
            2,
            "only the two changed students emit updates: {ops:?}"
        );
        assert!(
            ops.contains(&AnnotatedOp::Student(AnnotatedStudentOp::Update(
                hermione,
                expected_hermione,
            )))
        );
        assert!(
            ops.contains(&AnnotatedOp::Student(AnnotatedStudentOp::Update(
                harry,
                expected_harry,
            )))
        );

        // One undo restores all students completely.
        state
            .undo()
            .expect("duplicating period presence lands as a single undo slot");
        assert_eq!(state.get_data(), base.get_data());
    }

    /// When a student is excluded on the source period and assigned to subjects
    /// on a target period, duplicating presence cascades the removal of their
    /// assignments on the target period and reports the repairs, while leaving
    /// non-target periods untouched.
    #[test]
    fn duplicating_period_presence_cascades_assignment_cleanup_for_newly_excluded_student() {
        let mut base = hogwarts();
        let first = period_at(base.get_data(), 0);
        let second = period_at(base.get_data(), 1);
        let third = period_at(base.get_data(), 2);
        let hermione = student_by_name(base.get_data(), "Granger", "Hermione");

        // Exclude Hermione from `first` only.
        for (_p, subject, rebuilt) in rows_holding(base.get_data(), hermione)
            .into_iter()
            .filter(|(p, _, _)| *p == first)
        {
            base.apply(
                Op::Assignment(AssignmentOp::SetRow(first, subject, rebuilt)),
                "Préparation".into(),
            )
            .expect("clearing Hermione's first-period assignments");
        }
        let mut hermione_away_first = student_of(base.get_data(), hermione);
        hermione_away_first.excluded_periods.insert(first);
        base.apply(
            Op::Student(StudentOp::Update(hermione, hermione_away_first)),
            "Préparation".into(),
        )
        .expect("excluding Hermione from first period");

        let second_rows: Vec<_> = rows_holding(base.get_data(), hermione)
            .into_iter()
            .filter(|(p, _, _)| *p == second)
            .collect();
        assert_eq!(second_rows.len(), 7, "Hermione takes seven subjects on P2");
        let third_rows_before: Vec<_> = rows_holding(base.get_data(), hermione)
            .into_iter()
            .filter(|(p, _, _)| *p == third)
            .collect();
        assert_eq!(
            third_rows_before.len(),
            7,
            "Hermione takes seven subjects on P3"
        );

        let op = StudentsUpdateOp::DuplicatePeriodPresence(first, BTreeSet::from([second]));
        let (mut state, warnings) = apply_alone(&base, &op);

        assert_eq!(
            fixes(&warnings),
            second_rows
                .iter()
                .map(
                    |(period, subject, rebuilt)| Fix::RemoveStudentFromAssignmentRow {
                        period: *period,
                        subject: *subject,
                        student: hermione,
                        rebuilt: rebuilt.clone(),
                    }
                )
                .collect::<Vec<_>>(),
        );

        let mut expected_hermione = student_of(base.get_data(), hermione);
        expected_hermione.excluded_periods.insert(second);
        let mut expected_ops: Vec<_> = second_rows
            .into_iter()
            .map(|(period, subject, rebuilt)| {
                Op::Assignment(AssignmentOp::SetRow(period, subject, rebuilt))
            })
            .collect();
        expected_ops.push(Op::Student(StudentOp::Update(hermione, expected_hermione)));

        assert_eq!(
            state.get_data(),
            expected_document(&base, expected_ops).get_data(),
        );
        // Third period assignments remain untouched.
        assert_eq!(
            rows_holding(state.get_data(), hermione)
                .into_iter()
                .filter(|(p, _, _)| *p == third)
                .count(),
            7,
        );

        // Single undo restores both exclusions and cascaded assignment rows.
        state.undo().expect("single undo should succeed");
        assert_eq!(state.get_data(), base.get_data());
    }

    /// When all students already have the same presence status on targets as on
    /// the source, no elementary ops and no warnings are emitted.
    #[test]
    fn duplicating_period_presence_with_no_differences_or_empty_targets_is_a_no_op() {
        let base = hogwarts();
        let first = period_at(base.get_data(), 0);
        let second = period_at(base.get_data(), 1);
        let third = period_at(base.get_data(), 2);

        // In Hogwarts, every student is present on all periods, so copying P1 -> {P2, P3}
        // touches nobody.
        let (state, warnings) = apply_alone(
            &base,
            &StudentsUpdateOp::DuplicatePeriodPresence(first, BTreeSet::from([second, third])),
        );
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(state.get_data(), base.get_data());
        assert!(landed_ops(&state).is_empty());

        // Empty targets on a valid source is also a clean no-op.
        let (state, warnings) = apply_alone(
            &base,
            &StudentsUpdateOp::DuplicatePeriodPresence(first, BTreeSet::new()),
        );
        assert!(warnings.is_empty(), "nothing to repair: {warnings:?}");
        assert_eq!(state.get_data(), base.get_data());
        assert!(landed_ops(&state).is_empty());
    }

    /// Invalid source, invalid target, and source-in-targets are rejected
    /// atomically before any student is mutated.
    #[test]
    fn duplicating_period_presence_rejects_invalid_periods_and_source_in_targets_atomically() {
        let mut base = hogwarts();
        let first = period_at(base.get_data(), 0);
        let second = period_at(base.get_data(), 1);
        let hermione = student_by_name(base.get_data(), "Granger", "Hermione");

        // Give Hermione an exclusion on `first` so a non-atomic implementation
        // would have mutated `second` before noticing a later bad target.
        for (_p, subject, rebuilt) in rows_holding(base.get_data(), hermione)
            .into_iter()
            .filter(|(p, _, _)| *p == first)
        {
            base.apply(
                Op::Assignment(AssignmentOp::SetRow(first, subject, rebuilt)),
                "Préparation".into(),
            )
            .expect("clearing Hermione's first-period assignments");
        }
        let mut hermione_away = student_of(base.get_data(), hermione);
        hermione_away.excluded_periods.insert(first);
        base.apply(
            Op::Student(StudentOp::Update(hermione, hermione_away)),
            "Préparation".into(),
        )
        .expect("excluding Hermione from first period");

        let mut session = CascadeSession::new(base.clone());
        for (op, expected) in [
            (
                StudentsUpdateOp::DuplicatePeriodPresence(dangling_period(), BTreeSet::new()),
                DuplicatePeriodPresenceError::InvalidPeriodId(dangling_period()),
            ),
            (
                StudentsUpdateOp::DuplicatePeriodPresence(
                    dangling_period(),
                    BTreeSet::from([second]),
                ),
                DuplicatePeriodPresenceError::InvalidPeriodId(dangling_period()),
            ),
            (
                StudentsUpdateOp::DuplicatePeriodPresence(
                    dangling_period(),
                    BTreeSet::from([dangling_period()]),
                ),
                DuplicatePeriodPresenceError::InvalidPeriodId(dangling_period()),
            ),
            (
                StudentsUpdateOp::DuplicatePeriodPresence(
                    first,
                    BTreeSet::from([second, dangling_period()]),
                ),
                DuplicatePeriodPresenceError::InvalidPeriodId(dangling_period()),
            ),
            (
                StudentsUpdateOp::DuplicatePeriodPresence(first, BTreeSet::from([first])),
                DuplicatePeriodPresenceError::SourceInTargets(first),
            ),
            (
                StudentsUpdateOp::DuplicatePeriodPresence(first, BTreeSet::from([second, first])),
                DuplicatePeriodPresenceError::SourceInTargets(first),
            ),
            (
                StudentsUpdateOp::DuplicatePeriodPresence(
                    first,
                    BTreeSet::from([first, dangling_period()]),
                ),
                DuplicatePeriodPresenceError::InvalidPeriodId(dangling_period()),
            ),
        ] {
            assert_eq!(
                op.apply_to_session(&mut session).unwrap_err(),
                StudentsUpdateError::DuplicatePeriodPresence(expected),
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

    // ---- The tiny document of the exclusion/colloscope fixture.

    fn add_student(base: &mut AppState<Data, String>, surname: &str, firstname: &str) -> StudentId {
        match base.apply(
            Op::Student(StudentOp::Add(new_student(
                surname,
                firstname,
                BTreeSet::new(),
            ))),
            "Préparation".into(),
        ) {
            Ok(Some(NewId::StudentId(id))) => id,
            other => panic!("adding a student should hand back its id, got {other:?}"),
        }
    }

    /// A group list with two unnamed groups.
    fn make_group_list(name: &str) -> GroupList {
        GroupList::from_params(GroupListParameters {
            name: name.into(),
            students_per_group: NonEmptyRangeInclusive::new(
                NonZeroU32::new(1).unwrap()..=NonZeroU32::new(3).unwrap(),
            )
            .expect("statically non-empty"),
            group_names: vec![None, None],
        })
    }

    fn add_group_list(base: &mut AppState<Data, String>, name: &str) -> GroupListId {
        match base.apply(
            Op::GroupList(GroupListOp::Add(make_group_list(name))),
            "Préparation".into(),
        ) {
            Ok(Some(NewId::GroupListId(id))) => id,
            other => panic!("adding a group list should hand back its id, got {other:?}"),
        }
    }

    fn set_placements(
        base: &mut AppState<Data, String>,
        group_list: GroupListId,
        placements: BTreeMap<StudentId, u32>,
    ) {
        base.apply(
            Op::Colloscope(ColloscopeOp::SetGroupList(group_list, placements)),
            "Préparation".into(),
        )
        .expect("placing live students in a live automatic list breaks nothing");
    }
}
