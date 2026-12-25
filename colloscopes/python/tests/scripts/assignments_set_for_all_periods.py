import collomatique

# `source` is a throwaway copy of a real colloscope, `target` is where the
# script saves the document for rust to verify persistence, and
# `assign_label` / `unassign_label` are the French descriptions of
# `AssignmentsUpdateOp::AssignAllPeriods(..., true/false)`.
doc = collomatique.load(source)
assignments = doc.assignments

initial_periods = list(doc.periods)
assert len(initial_periods) >= 3
p0, p1, p2 = initial_periods[0], initial_periods[1], initial_periods[2]

# Add a fourth period so each kind of period exclusion is exercised distinctly:
#   - p0, p1: both subject and student are active
#   - p2: subject does not run (skipped)
#   - p3: student is excluded (skipped)
p3 = doc.periods.add(1).created
all_periods = [p0, p1, p2, p3]

subject = list(doc.subjects)[0]
student = list(doc.students)[0]

doc.subjects.set_period_status(subject, p2, False)
assert p2 in subject.excluded_periods
assert assignments[p2, subject] == frozenset()

doc.students.update(
    student,
    collomatique.StudentData(
        student.firstname,
        student.surname,
        tel=student.tel,
        email=student.email,
        excluded_periods={p3},
    ),
)
assert p3 in student.excluded_periods
assert student not in assignments[p3, subject]

# Build an asymmetric starting state on the two common active periods:
# student is assigned on p0, absent on p1.
assignments.set(p0, subject, student, True)
assignments.set(p1, subject, student, False)
assert student in assignments[p0, subject]
assert student not in assignments[p1, subject]

before_p0 = assignments[p0, subject]
before_p1 = assignments[p1, subject]
before_p2 = assignments[p2, subject]
before_p3 = assignments[p3, subject]
other_subjects_before = {
    (period, other_subj): members
    for period, other_subj, members in doc.assignments
    if other_subj != subject
}
assert other_subjects_before

# 1. Assign across all common active periods in one op, skipping p2 and p3.
res = assignments.set_for_all_periods(subject, student, True)
assert isinstance(res, collomatique.OpResult)
assert not isinstance(res, collomatique.AddResult)
assert not hasattr(res, "created")
assert res.warnings == []

assert assignments[p0, subject] == before_p0
assert assignments[p1, subject] == before_p1 | {student}
assert assignments[p2, subject] == frozenset()
assert assignments[p3, subject] == before_p3
assert student not in assignments[p3, subject]
assert {
    (period, other_subj): members
    for period, other_subj, members in doc.assignments
    if other_subj != subject
} == other_subjects_before

# Persist to disk for rust to verify the assignments table.
doc.save(target)

# Single-step undo restores the exact asymmetric pre-state, and redo reapplies.
assert doc.undo_name == assign_label
doc.undo()
assert doc.redo_name == assign_label
assert assignments[p0, subject] == before_p0
assert assignments[p1, subject] == before_p1
assert assignments[p2, subject] == before_p2
assert assignments[p3, subject] == before_p3

doc.redo()
assert assignments[p0, subject] == before_p0
assert assignments[p1, subject] == before_p1 | {student}
assert assignments[p2, subject] == frozenset()
assert assignments[p3, subject] == before_p3

# 2. No-op when already assigned everywhere qualifying, using raw ids + kwargs.
noop_assign = assignments.set_for_all_periods(
    subject=subject.id, student=student.id, assigned=True
)
assert isinstance(noop_assign, collomatique.OpResult)
assert noop_assign.warnings == []
assert doc.undo_name == assign_label
assert assignments[p0, subject] == before_p0
assert assignments[p1, subject] == before_p1 | {student}
assert assignments[p2, subject] == frozenset()
assert assignments[p3, subject] == before_p3
doc.undo()

# 3. Unassign across all common active periods using raw ids.
removed = assignments.set_for_all_periods(subject.id, student.id, False)
assert isinstance(removed, collomatique.OpResult)
assert not isinstance(removed, collomatique.AddResult)
assert removed.warnings == []

assert assignments[p0, subject] == before_p0 - {student}
assert assignments[p1, subject] == before_p1
assert assignments[p2, subject] == frozenset()
assert assignments[p3, subject] == before_p3
assert {
    (period, other_subj): members
    for period, other_subj, members in doc.assignments
    if other_subj != subject
} == other_subjects_before

# Single-step undo restores student on both p0 and p1, and redo removes again.
assert doc.undo_name == unassign_label
doc.undo()
assert doc.redo_name == unassign_label
assert assignments[p0, subject] == before_p0
assert assignments[p1, subject] == before_p1 | {student}
assert assignments[p2, subject] == frozenset()
assert assignments[p3, subject] == before_p3

doc.redo()
assert assignments[p0, subject] == before_p0 - {student}
assert assignments[p1, subject] == before_p1

# 4. No-op when already unassigned across all qualifying periods.
noop_unassign = assignments.set_for_all_periods(subject, student, False)
assert isinstance(noop_unassign, collomatique.OpResult)
assert noop_unassign.warnings == []
assert doc.undo_name == unassign_label
assert assignments[p0, subject] == before_p0 - {student}
assert assignments[p1, subject] == before_p1

# 5. No-op when student and subject share no common active period at all.
#    `subject` runs on {p0, p1, p3}; `disjoint_student` runs only on {p2}.
disjoint_student = doc.students.add(
    collomatique.StudentData(
        "Luna",
        "Lovegood",
        excluded_periods={p0, p1, p3},
    )
).created
table_before_disjoint = {
    (period.id, subj.id): frozenset(s.id for s in members)
    for period, subj, members in doc.assignments
}
for flag, expected_label in ((True, assign_label), (False, unassign_label)):
    res = assignments.set_for_all_periods(subject, disjoint_student, flag)
    assert isinstance(res, collomatique.OpResult)
    assert res.warnings == []
    assert doc.undo_name == expected_label
    assert {
        (period.id, subj.id): frozenset(s.id for s in members)
        for period, subj, members in doc.assignments
    } == table_before_disjoint

# 6. Stale / foreign handles and invalid argument types leave state untouched.
temp_subject = doc.subjects.add(collomatique.SubjectData("Temporaire")).created
doc.subjects.remove(temp_subject)
temp_student = doc.students.add(collomatique.StudentData("Nymphadora", "Tonks")).created
doc.students.remove(temp_student)

table_before_errors = {
    (period.id, subj.id): frozenset(s.id for s in members)
    for period, subj, members in doc.assignments
}
undo_before_errors = doc.undo_name

for call in (
    lambda: assignments.set_for_all_periods(temp_subject, student, True),
    lambda: assignments.set_for_all_periods(temp_subject.id, student, True),
    lambda: assignments.set_for_all_periods(subject, temp_student, True),
    lambda: assignments.set_for_all_periods(subject, temp_student.id, False),
    # Subject is resolved before student.
    lambda: assignments.set_for_all_periods(temp_subject, 123, True),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError(
            "stale subject or student must raise StaleHandleError"
        )

other = collomatique.load(source)
foreign_subject = list(other.subjects)[0]
foreign_student = list(other.students)[0]
for call in (
    lambda: assignments.set_for_all_periods(foreign_subject, student, True),
    lambda: assignments.set_for_all_periods(subject, foreign_student, False),
    lambda: assignments.set_for_all_periods(foreign_subject, 123, True),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError(
            "foreign subject or student must raise StaleHandleError"
        )

for call in (
    lambda: assignments.set_for_all_periods(3, student, True),
    lambda: assignments.set_for_all_periods("Maths", student, True),
    lambda: assignments.set_for_all_periods(p0, student, True),
    lambda: assignments.set_for_all_periods(subject, 3, True),
    lambda: assignments.set_for_all_periods(subject, p0, True),
    # Swapped handle kinds: student is not a subject.
    lambda: assignments.set_for_all_periods(student, subject, True),
    # Non-bool assigned flag.
    lambda: assignments.set_for_all_periods(subject, student, 1),
    lambda: assignments.set_for_all_periods(subject, student, "oui"),
    lambda: assignments.set_for_all_periods(subject, student, None),
    # Missing argument.
    lambda: assignments.set_for_all_periods(subject, student),
):
    try:
        call()
    except TypeError:
        pass
    else:
        raise AssertionError(
            "invalid arguments to set_for_all_periods must raise TypeError"
        )

assert {
    (period.id, subj.id): frozenset(s.id for s in members)
    for period, subj, members in doc.assignments
} == table_before_errors
assert doc.undo_name == undo_before_errors
