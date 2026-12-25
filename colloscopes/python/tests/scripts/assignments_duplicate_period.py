import collomatique

# `source` is a throwaway copy of a real colloscope, `target` is where the
# script saves the document for rust to verify persistence, and
# `duplicate_label` is the French description of
# `AssignmentsUpdateOp::DuplicatePeriod`.
doc = collomatique.load(source)
assignments = doc.assignments
initial_periods = list(doc.periods)
assert len(initial_periods) >= 3

p0, p1, p2 = initial_periods[0], initial_periods[1], initial_periods[2]

subjects = list(doc.subjects)
assert len(subjects) >= 3
subj_a, subj_b, subj_c = subjects[0], subjects[1], subjects[2]

students = list(doc.students)
assert len(students) >= 4
s0, s1, s2, s3 = students[0], students[1], students[2], students[3]

# Add a fourth period p3 so we have an omitted period and can exclude `subj_c`
# on it to verify excluded-subject skipping in both directions.
p3 = doc.periods.add(1).created
doc.subjects.set_period_status(subj_c, p3, False)
assert p3 in subj_c.excluded_periods

# Exclude `s2` on `p0` and `s3` on `p1` so we can verify that students excluded
# on either source or target keep their current status on the target period.
doc.students.update(
    s2,
    collomatique.StudentData(
        s2.firstname,
        s2.surname,
        tel=s2.tel,
        email=s2.email,
        excluded_periods={p0},
    ),
)
doc.students.update(
    s3,
    collomatique.StudentData(
        s3.firstname,
        s3.surname,
        tel=s3.tel,
        email=s3.email,
        excluded_periods={p1},
    ),
)

# Clear the three controlled subjects across all periods and set known rows.
for subj in (subj_a, subj_b, subj_c):
    assignments.set_all_for_all_periods(subj, False)

# p0: subj_a={s0, s3}, subj_b=empty, subj_c={s0, s1} (s2 excluded on p0)
assignments.set(p0, subj_a, s0, True)
assignments.set(p0, subj_a, s3, True)
assignments.set(p0, subj_c, s0, True)
assignments.set(p0, subj_c, s1, True)

# p1: subj_a={s1, s2}, subj_b={s0, s1, s2}, subj_c={s1} (s3 excluded on p1)
assignments.set(p1, subj_a, s1, True)
assignments.set(p1, subj_a, s2, True)
assignments.set(p1, subj_b, s0, True)
assignments.set(p1, subj_b, s1, True)
assignments.set(p1, subj_b, s2, True)
assignments.set(p1, subj_c, s1, True)

# p2: subj_a={s1}, subj_b={s0, s1}, subj_c={s2, s3}
assignments.set(p2, subj_a, s1, True)
assignments.set(p2, subj_b, s0, True)
assignments.set(p2, subj_b, s1, True)
assignments.set(p2, subj_c, s2, True)
assignments.set(p2, subj_c, s3, True)

# p3: subj_a={s1, s2}, subj_b={s1}, subj_c=excluded
assignments.set(p3, subj_a, s1, True)
assignments.set(p3, subj_a, s2, True)
assignments.set(p3, subj_b, s1, True)


def snapshot():
    return {
        (period.id, subject.id): frozenset(student.id for student in members)
        for period, subject, members in doc.assignments
    }


baseline = snapshot()

# 1. Copying to a single target (handles & ids interchangeably).
for single_call in (
    lambda: assignments.duplicate_period(p0, [p2]),
    lambda: assignments.duplicate_period(p0.id, [p2.id]),
):
    single = single_call()
    assert isinstance(single, collomatique.OpResult)
    assert not isinstance(single, collomatique.AddResult)
    assert not hasattr(single, "created")
    assert single.warnings == []

    # On p2: s2 is excluded on p0 so keeps its p2 status (False on subj_a/subj_b,
    # True on subj_c); non-excluded students take p0's membership.
    assert assignments[p2, subj_a] == frozenset({s0, s3})
    assert assignments[p2, subj_b] == frozenset()
    assert assignments[p2, subj_c] == frozenset({s0, s1, s2})
    # Other periods are untouched.
    assert assignments[p1, subj_a] == frozenset({s1, s2})
    assert assignments[p3, subj_a] == frozenset({s1, s2})

    assert doc.undo_name == duplicate_label
    doc.undo()
    assert snapshot() == baseline

# 2. Copying to multiple targets in one op (single undo slot), leaving omitted
#    period p3 untouched.
multi = assignments.duplicate_period(p0, [p1, p2.id])
assert isinstance(multi, collomatique.OpResult)
assert not isinstance(multi, collomatique.AddResult)
assert not hasattr(multi, "created")
assert multi.warnings == []

# p1: s2 (excluded on p0) keeps True on subj_a and subj_b, False on subj_c;
#     s3 (excluded on p1) stays absent everywhere on p1;
#     s0, s1 take p0's membership (so subj_b drops s0, s1 while keeping s2).
assert assignments[p1, subj_a] == frozenset({s0, s2})
assert assignments[p1, subj_b] == frozenset({s2})
assert assignments[p1, subj_c] == frozenset({s0, s1})

# p2: subj_b was emptied (copy, not merge) and its sparse row is absent.
assert assignments[p2, subj_a] == frozenset({s0, s3})
assert assignments[p2, subj_b] == frozenset()
assert (p2, subj_b) not in {
    (period, subject) for period, subject, _members in doc.assignments
}
assert assignments[p2, subj_c] == frozenset({s0, s1, s2})

# Omitted period p3 is untouched.
assert assignments[p3, subj_a] == frozenset({s1, s2})
assert assignments[p3, subj_b] == frozenset({s1})
assert assignments[p3, subj_c] == frozenset()

# Persist to disk for rust to verify the duplicated assignments.
doc.save(target)

# Single-step undo reverts both target periods at once; redo restores them.
assert doc.undo_name == duplicate_label
doc.undo()
assert doc.redo_name == duplicate_label
assert snapshot() == baseline

doc.redo()
assert assignments[p1, subj_a] == frozenset({s0, s2})
assert assignments[p1, subj_b] == frozenset({s2})
assert assignments[p2, subj_a] == frozenset({s0, s3})
assert assignments[p2, subj_b] == frozenset()
doc.undo()
assert snapshot() == baseline

# 3. Reverse direction copying (p2 -> p0).
rev = assignments.duplicate_period(p2, (p0,))
assert rev.warnings == []
# s2 is excluded on p0 so stays absent on p0 even though assigned on p2/subj_c.
assert assignments[p0, subj_a] == frozenset({s1})
assert assignments[p0, subj_b] == frozenset({s0, s1})
assert assignments[p0, subj_c] == frozenset({s3})
assert doc.undo_name == duplicate_label
doc.undo()
assert snapshot() == baseline

# 4. Deduplicated targets, generator iterables, and keyword arguments.
dedup = assignments.duplicate_period(
    source=p0.id, targets=(p for p in [p2, p2.id, p1, p1])
)
assert dedup.warnings == []
assert assignments[p1, subj_a] == frozenset({s0, s2})
assert assignments[p1, subj_b] == frozenset({s2})
assert assignments[p1, subj_c] == frozenset({s0, s1})
assert assignments[p2, subj_a] == frozenset({s0, s3})
assert assignments[p2, subj_b] == frozenset()
assert assignments[p2, subj_c] == frozenset({s0, s1, s2})
assert doc.undo_name == duplicate_label
doc.undo()
assert snapshot() == baseline

# 5. Excluded subject on target or source is left untouched.
# Excluded on target: subj_c is excluded on p3, so copying p0 -> {p3} updates
# subj_a and subj_b on p3 while leaving subj_c empty without error.
excl_target = assignments.duplicate_period(p0, {p3})
assert excl_target.warnings == []
assert assignments[p3, subj_a] == frozenset({s0, s2, s3})
assert assignments[p3, subj_b] == frozenset()
assert assignments[p3, subj_c] == frozenset()
doc.undo()
assert snapshot() == baseline

# Excluded on source: subj_c is excluded on p3, so copying p3 -> [p2] updates
# subj_a and subj_b on p2 while leaving subj_c's existing row on p2 untouched.
excl_source = assignments.duplicate_period(p3, [p2])
assert excl_source.warnings == []
assert assignments[p2, subj_a] == frozenset({s1, s2})
assert assignments[p2, subj_b] == frozenset({s1})
assert assignments[p2, subj_c] == frozenset({s2, s3})
doc.undo()
assert snapshot() == baseline

# 6. Empty targets is a valid no-op on a valid source period.
for empty in ([], (), set(), (p for p in [])):
    noop = assignments.duplicate_period(p0, empty)
    assert isinstance(noop, collomatique.OpResult)
    assert noop.warnings == []
    assert snapshot() == baseline
    assert doc.undo_name == duplicate_label
    doc.undo()

# 7. Model refusal: SourceInTargets raises AssignmentsError atomically.
undo_before_errors = doc.undo_name
for targets in ([p0], [p0.id], [p1, p0], [p1, p0.id, p2]):
    try:
        assignments.duplicate_period(p0, targets)
    except collomatique.AssignmentsError as error:
        assert isinstance(error, collomatique.UpdateError)
        assert isinstance(error, collomatique.Error)
        assert str(error)
        assert error.op == "DuplicatePeriod"
        assert error.case == "SourceInTargets"
        assert error.details == (p0.id,)
    else:
        raise AssertionError("naming source in targets must raise AssignmentsError")

assert snapshot() == baseline
assert doc.undo_name == undo_before_errors

# 8. Stale and foreign period handles raise StaleHandleError.
temp_period = doc.periods.add(1).created
doc.periods.remove_with_weeks(temp_period)
undo_after_temp = doc.undo_name

other = collomatique.load(source)
foreign_period = list(other.periods)[0]

for call in (
    lambda: assignments.duplicate_period(temp_period, [p1]),
    lambda: assignments.duplicate_period(temp_period.id, [p1]),
    lambda: assignments.duplicate_period(temp_period, []),
    lambda: assignments.duplicate_period(temp_period, 123),
    lambda: assignments.duplicate_period(p0, [p1, temp_period]),
    lambda: assignments.duplicate_period(p0, [p1, temp_period.id]),
    lambda: assignments.duplicate_period(p0, [p0, temp_period]),
    lambda: assignments.duplicate_period(foreign_period, [p1]),
    lambda: assignments.duplicate_period(foreign_period, []),
    lambda: assignments.duplicate_period(p0, [p1, foreign_period]),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("stale or foreign period must raise StaleHandleError")

# 9. Invalid types raise TypeError (not collomatique.Error).
for call in (
    lambda: assignments.duplicate_period(3, [p1]),
    lambda: assignments.duplicate_period("P1", [p1]),
    lambda: assignments.duplicate_period(None, [p1]),
    lambda: assignments.duplicate_period(subj_a, [p1]),
    lambda: assignments.duplicate_period(p0, None),
    lambda: assignments.duplicate_period(p0, 123),
    lambda: assignments.duplicate_period(p0, p1),
    lambda: assignments.duplicate_period(p0, ""),
    lambda: assignments.duplicate_period(p0, "P1"),
    lambda: assignments.duplicate_period(p0, b""),
    lambda: assignments.duplicate_period(p0, b"P1"),
    lambda: assignments.duplicate_period(p0, [3]),
    lambda: assignments.duplicate_period(p0, ["P1"]),
    lambda: assignments.duplicate_period(p0, [subj_a]),
    lambda: assignments.duplicate_period(p0, [p1, None]),
    lambda: assignments.duplicate_period(p0),
):
    try:
        call()
    except TypeError as error:
        assert not isinstance(error, collomatique.Error)
        assert str(error)
    else:
        raise AssertionError("invalid arguments must raise TypeError")

assert snapshot() == baseline
assert doc.undo_name == undo_after_temp
