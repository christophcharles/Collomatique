import collomatique

# `source` is a throwaway copy of a real colloscope, `target` is where the
# script saves the document for rust to verify persistence, and
# `assign_all_label` / `unassign_all_label` are the French descriptions of
# `AssignmentsUpdateOp::AssignAllForAllPeriods(..., true/false)`.
doc = collomatique.load(source)
assignments = doc.assignments

periods = list(doc.periods)
assert len(periods) >= 3
p0, p1, p2 = periods[0], periods[1], periods[2]

subject = list(doc.subjects)[0]
students = list(doc.students)
assert len(students) >= 4
everybody = frozenset(students)

# Exclude `subject` from p2 so we verify inactive subject periods are skipped.
doc.subjects.set_period_status(subject, p2, False)
assert p2 in subject.excluded_periods
assert assignments[p2, subject] == frozenset()

# Exclude a different student from each active period so we verify per-period
# student exclusions are respected.
excl_p0, excl_p1, keeper_p0, keeper_p1 = students[0], students[1], students[2], students[3]
doc.students.update(
    excl_p0,
    collomatique.StudentData(
        excl_p0.firstname,
        excl_p0.surname,
        tel=excl_p0.tel,
        email=excl_p0.email,
        excluded_periods={p0},
    ),
)
doc.students.update(
    excl_p1,
    collomatique.StudentData(
        excl_p1.firstname,
        excl_p1.surname,
        tel=excl_p1.tel,
        email=excl_p1.email,
        excluded_periods={p1},
    ),
)

# Establish an asymmetric partial starting state across p0 and p1.
assignments.set_all(p0, subject, False)
assignments.set(p0, subject, keeper_p0, True)
assignments.set_all(p1, subject, False)
assignments.set(p1, subject, keeper_p1, True)
assert assignments[p0, subject] == frozenset({keeper_p0})
assert assignments[p1, subject] == frozenset({keeper_p1})
assert assignments[p2, subject] == frozenset()

other_subjects_before = {
    (period, other_subj): members
    for period, other_subj, members in doc.assignments
    if other_subj != subject
}
assert other_subjects_before

# 1. Assign all non-excluded students across all active periods of `subject`.
filled = assignments.set_all_for_all_periods(subject, True)
assert isinstance(filled, collomatique.OpResult)
assert not isinstance(filled, collomatique.AddResult)
assert not hasattr(filled, "created")
assert filled.warnings == []

assert assignments[p0, subject] == everybody - {excl_p0}
assert assignments[p1, subject] == everybody - {excl_p1}
assert assignments[p2, subject] == frozenset()
assert {
    (period, other_subj): members
    for period, other_subj, members in doc.assignments
    if other_subj != subject
} == other_subjects_before

# Persist to disk for rust to verify the assignments table.
doc.save(target)

# Single-step undo restores exact asymmetric pre-state, and redo reapplies.
assert doc.undo_name == assign_all_label
doc.undo()
assert doc.redo_name == assign_all_label
assert assignments[p0, subject] == frozenset({keeper_p0})
assert assignments[p1, subject] == frozenset({keeper_p1})
assert assignments[p2, subject] == frozenset()

doc.redo()
assert assignments[p0, subject] == everybody - {excl_p0}
assert assignments[p1, subject] == everybody - {excl_p1}
assert assignments[p2, subject] == frozenset()

# 2. No-op when already full, using raw id and keyword arguments.
noop_fill = assignments.set_all_for_all_periods(subject=subject.id, assigned=True)
assert isinstance(noop_fill, collomatique.OpResult)
assert noop_fill.warnings == []
assert doc.undo_name == assign_all_label
assert assignments[p0, subject] == everybody - {excl_p0}
assert assignments[p1, subject] == everybody - {excl_p1}
assert assignments[p2, subject] == frozenset()
doc.undo()

# 3. Clear all students across all active periods using raw id.
cleared = assignments.set_all_for_all_periods(subject.id, False)
assert isinstance(cleared, collomatique.OpResult)
assert not isinstance(cleared, collomatique.AddResult)
assert cleared.warnings == []

for period in periods:
    assert assignments[period, subject] == frozenset()
assert all(subj != subject for _period, subj, _members in doc.assignments)
assert {
    (period, other_subj): members
    for period, other_subj, members in doc.assignments
    if other_subj != subject
} == other_subjects_before

# Single-step undo restores both active rows, and redo clears them again.
assert doc.undo_name == unassign_all_label
doc.undo()
assert doc.redo_name == unassign_all_label
assert assignments[p0, subject] == everybody - {excl_p0}
assert assignments[p1, subject] == everybody - {excl_p1}
assert assignments[p2, subject] == frozenset()

doc.redo()
for period in periods:
    assert assignments[period, subject] == frozenset()

# 4. No-op when already empty.
noop_clear = assignments.set_all_for_all_periods(subject, False)
assert isinstance(noop_clear, collomatique.OpResult)
assert noop_clear.warnings == []
assert doc.undo_name == unassign_all_label
for period in periods:
    assert assignments[period, subject] == frozenset()

# 5. No-op when the subject has no active periods at all.
dormant = doc.subjects.add(collomatique.SubjectData("Matiere inactive")).created
for period in periods:
    doc.subjects.set_period_status(dormant, period, False)
assert dormant.excluded_periods == frozenset(periods)
table_before_dormant = {
    (period.id, subj.id): frozenset(s.id for s in members)
    for period, subj, members in doc.assignments
}
for flag, expected_label in ((True, assign_all_label), (False, unassign_all_label)):
    res = assignments.set_all_for_all_periods(dormant, flag)
    assert isinstance(res, collomatique.OpResult)
    assert res.warnings == []
    assert doc.undo_name == expected_label
    for period in periods:
        assert assignments[period, dormant] == frozenset()
    assert {
        (period.id, subj.id): frozenset(s.id for s in members)
        for period, subj, members in doc.assignments
    } == table_before_dormant

# 6. Stale / foreign handles and invalid argument types leave state untouched.
temp_subject = doc.subjects.add(collomatique.SubjectData("Temporaire")).created
doc.subjects.remove(temp_subject)

table_before_errors = {
    (period.id, subj.id): frozenset(s.id for s in members)
    for period, subj, members in doc.assignments
}
undo_before_errors = doc.undo_name

for call in (
    lambda: assignments.set_all_for_all_periods(temp_subject, True),
    lambda: assignments.set_all_for_all_periods(temp_subject.id, False),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("stale subject must raise StaleHandleError")

other = collomatique.load(source)
foreign_subject = list(other.subjects)[0]
for call in (
    lambda: assignments.set_all_for_all_periods(foreign_subject, True),
    lambda: assignments.set_all_for_all_periods(foreign_subject, False),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("foreign subject must raise StaleHandleError")

for call in (
    lambda: assignments.set_all_for_all_periods(3, True),
    lambda: assignments.set_all_for_all_periods("Maths", False),
    lambda: assignments.set_all_for_all_periods(p0, True),
    lambda: assignments.set_all_for_all_periods(students[0], True),
    # Non-bool assigned flag.
    lambda: assignments.set_all_for_all_periods(subject, 1),
    lambda: assignments.set_all_for_all_periods(subject, "oui"),
    lambda: assignments.set_all_for_all_periods(subject, None),
    # Missing argument.
    lambda: assignments.set_all_for_all_periods(subject),
):
    try:
        call()
    except TypeError:
        pass
    else:
        raise AssertionError(
            "invalid arguments to set_all_for_all_periods must raise TypeError"
        )

assert {
    (period.id, subj.id): frozenset(s.id for s in members)
    for period, subj, members in doc.assignments
} == table_before_errors
assert doc.undo_name == undo_before_errors
