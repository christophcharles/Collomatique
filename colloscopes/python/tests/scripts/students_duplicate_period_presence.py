import collomatique

# `source` is a throwaway copy of a real colloscope, `target` is where the
# script saves the document for rust to verify persistence, and
# `duplicate_presence_label` is the French description of
# `StudentsUpdateOp::DuplicatePeriodPresence`.
doc = collomatique.load(source)
students = doc.students
initial_periods = list(doc.periods)
assert len(initial_periods) >= 3

p0, p1, p2 = initial_periods[0], initial_periods[1], initial_periods[2]

# Add a fourth period p3 so we have an omitted period to verify it stays untouched.
p3 = doc.periods.add(1).created

# Pick an existing student who is assigned on both p1 and p2 and placed in at
# least one group list, so excluding them on p1 and p2 exercises assignment
# cascade cleanup while leaving group-list placements untouched.
s_exclude = None
for candidate in students:
    assigned_p1 = any(
        p == p1 and candidate in members for p, _s, members in doc.assignments
    )
    assigned_p2 = any(
        p == p2 and candidate in members for p, _s, members in doc.assignments
    )
    placed = any(
        (placements := doc.colloscope.group_list(gl)) is not None
        and candidate in placements
        for gl in doc.group_lists
    )
    if assigned_p1 and assigned_p2 and placed and candidate.excluded_periods == frozenset():
        s_exclude = candidate
        break

assert s_exclude is not None

# Exclude `s_exclude` on p0 (and p3, omitted from targets) while keeping them
# present (and assigned) on p1 and p2.
data_exclude = s_exclude.to_data()
data_exclude.excluded_periods = {p0, p3}
students.update(s_exclude, data_exclude)
assert s_exclude.excluded_periods == frozenset({p0, p3})

# Create a student `s_include` who is present on p0, excluded on p1, p2, and p3.
# Copying p0 -> [p1, p2] must re-include them on p1 and p2 while keeping p3 excluded.
s_include = students.add(
    collomatique.StudentData(
        "Hermione", "Granger-Presence", excluded_periods={p1, p2, p3}
    )
).created
assert s_include.excluded_periods == frozenset({p1, p2, p3})

# Create a student `s_untouched` who already matches p0 on p1 and p2 (excluded on
# p0, p1, p2; present on p3).
s_untouched = students.add(
    collomatique.StudentData(
        "Neville", "Longbottom-Presence", excluded_periods={p0, p1, p2}
    )
).created
assert s_untouched.excluded_periods == frozenset({p0, p1, p2})

# Snapshot `s_exclude`'s assignments on p1 & p2 and group-list placements before copy.
expected_removed_rows = {
    (period.id, subject.id)
    for period, subject, members in doc.assignments
    if s_exclude in members and period in (p1, p2)
}
assert any(p == p1.id for p, _s in expected_removed_rows)
assert any(p == p2.id for p, _s in expected_removed_rows)

kept_rows_exclude = {
    (period.id, subject.id)
    for period, subject, members in doc.assignments
    if s_exclude in members and period not in (p1, p2)
}
groups_before_exclude = {
    gl.id
    for gl in doc.group_lists
    if (placements := doc.colloscope.group_list(gl)) is not None
    and s_exclude in placements
}
assert groups_before_exclude

# 1. Happy path multi-target copy: both present->excluded (with assignment
#    cascade warnings) and excluded->present in one operation and one undo slot.
res = students.duplicate_period_presence(p0, [p1, p2.id])
assert isinstance(res, collomatique.OpResult)
assert not isinstance(res, collomatique.AddResult)
assert not hasattr(res, "created")

assert [w.kind for w in res.warnings] == ["RemoveStudentFromAssignmentRow"] * len(
    expected_removed_rows
)
assert {
    (w.details["period"], w.details["subject"]) for w in res.warnings
} == expected_removed_rows
assert all(w.details["student"] == s_exclude.id for w in res.warnings)
assert all(w.parent is None for w in res.warnings)

# `s_exclude` is now excluded on p0, p1, p2, p3; assignments on p1 & p2 are gone,
# other periods and group-list placements are untouched.
assert s_exclude.excluded_periods == frozenset({p0, p1, p2, p3})
assert {
    (period.id, subject.id)
    for period, subject, members in doc.assignments
    if s_exclude in members
} == kept_rows_exclude
assert {
    gl.id
    for gl in doc.group_lists
    if (placements := doc.colloscope.group_list(gl)) is not None
    and s_exclude in placements
} == groups_before_exclude

# `s_include` became present on p1 & p2 while keeping p3 excluded.
assert s_include.excluded_periods == frozenset({p3})

# `s_untouched` kept its exact set.
assert s_untouched.excluded_periods == frozenset({p0, p1, p2})

# Every student's presence on p1 and p2 matches p0.
for st in students:
    in_p0 = p0 in st.excluded_periods
    assert (p1 in st.excluded_periods) == in_p0
    assert (p2 in st.excluded_periods) == in_p0

# Persist to disk for rust to verify the duplicated excluded periods.
doc.save(target)

# Single-step undo reverts all students and restores all cascaded assignment rows.
assert doc.undo_name == duplicate_presence_label
doc.undo()
assert doc.redo_name == duplicate_presence_label
assert s_exclude.excluded_periods == frozenset({p0, p3})
assert s_include.excluded_periods == frozenset({p1, p2, p3})
assert s_untouched.excluded_periods == frozenset({p0, p1, p2})
assert {
    (period.id, subject.id)
    for period, subject, members in doc.assignments
    if s_exclude in members
} == expected_removed_rows | kept_rows_exclude

# Redo re-applies both presence changes and assignment cleanups in one step.
doc.redo()
assert s_exclude.excluded_periods == frozenset({p0, p1, p2, p3})
assert s_include.excluded_periods == frozenset({p3})
assert {
    (period.id, subject.id)
    for period, subject, members in doc.assignments
    if s_exclude in members
} == kept_rows_exclude
doc.undo()

# 2. Backwards, non-adjacent, generator/tuple/set, keyword args, and duplicate
#    target spellings.
# Backwards: p2 -> (p0,) brings `s_exclude` back to present on p0 and excludes
# `s_include` on p0.
back = students.duplicate_period_presence(p2, (p0,))
assert isinstance(back, collomatique.OpResult)
assert s_exclude.excluded_periods == frozenset({p3})
assert s_include.excluded_periods == frozenset({p0, p1, p2, p3})
assert doc.undo_name == duplicate_presence_label
doc.undo()
assert s_exclude.excluded_periods == frozenset({p0, p3})
assert s_include.excluded_periods == frozenset({p1, p2, p3})

# Non-adjacent with generator, keyword args, and duplicate spellings [p2, p2.id].
non_adj = students.duplicate_period_presence(
    source=p0.id, targets=(p for p in [p2, p2.id])
)
assert s_exclude.excluded_periods == frozenset({p0, p2, p3})
assert s_include.excluded_periods == frozenset({p1, p3})
assert all(w.details["period"] == p2.id for w in non_adj.warnings)
doc.undo()
assert s_exclude.excluded_periods == frozenset({p0, p3})
assert s_include.excluded_periods == frozenset({p1, p2, p3})

# 3. Empty targets is a valid no-op on a valid source period.
for empty in ([], (), set(), (p for p in [])):
    noop = students.duplicate_period_presence(p0, empty)
    assert isinstance(noop, collomatique.OpResult)
    assert noop.warnings == []
    assert s_exclude.excluded_periods == frozenset({p0, p3})
    assert s_include.excluded_periods == frozenset({p1, p2, p3})
    assert doc.undo_name == duplicate_presence_label
    doc.undo()

# 4. Model refusal: SourceInTargets raises StudentsError atomically.
undo_before_errors = doc.undo_name
for targets in ([p0], [p0.id], [p1, p0], [p1, p0.id, p2]):
    try:
        students.duplicate_period_presence(p0, targets)
    except collomatique.StudentsError as error:
        assert isinstance(error, collomatique.UpdateError)
        assert isinstance(error, collomatique.Error)
        assert str(error)
        assert error.op == "DuplicatePeriodPresence"
        assert error.case == "SourceInTargets"
        assert error.details == (p0.id,)
    else:
        raise AssertionError("naming source in targets must raise StudentsError")

# Atomicity check: neither students nor assignments changed.
assert s_exclude.excluded_periods == frozenset({p0, p3})
assert s_include.excluded_periods == frozenset({p1, p2, p3})
assert {
    (period.id, subject.id)
    for period, subject, members in doc.assignments
    if s_exclude in members
} == expected_removed_rows | kept_rows_exclude
assert doc.undo_name == undo_before_errors

# 5. Stale and foreign period handles raise StaleHandleError.
temp_period = doc.periods.add(1).created
doc.periods.remove_with_weeks(temp_period)
undo_after_temp = doc.undo_name

other = collomatique.load(source)
foreign_period = list(other.periods)[0]

for call in (
    lambda: students.duplicate_period_presence(temp_period, [p1]),
    lambda: students.duplicate_period_presence(temp_period.id, [p1]),
    lambda: students.duplicate_period_presence(temp_period, []),
    lambda: students.duplicate_period_presence(temp_period, 123),
    lambda: students.duplicate_period_presence(p0, [p1, temp_period]),
    lambda: students.duplicate_period_presence(p0, [p1, temp_period.id]),
    lambda: students.duplicate_period_presence(p0, [p0, temp_period]),
    lambda: students.duplicate_period_presence(foreign_period, [p1]),
    lambda: students.duplicate_period_presence(foreign_period, []),
    lambda: students.duplicate_period_presence(p0, [p1, foreign_period]),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("stale or foreign period must raise StaleHandleError")

# 6. Invalid types raise TypeError (not collomatique.Error).
for call in (
    lambda: students.duplicate_period_presence(3, [p1]),
    lambda: students.duplicate_period_presence("P1", [p1]),
    lambda: students.duplicate_period_presence(None, [p1]),
    lambda: students.duplicate_period_presence(s_exclude, [p1]),
    lambda: students.duplicate_period_presence(p0, None),
    lambda: students.duplicate_period_presence(p0, 123),
    lambda: students.duplicate_period_presence(p0, p1),
    lambda: students.duplicate_period_presence(p0, ""),
    lambda: students.duplicate_period_presence(p0, "P1"),
    lambda: students.duplicate_period_presence(p0, b""),
    lambda: students.duplicate_period_presence(p0, b"P1"),
    lambda: students.duplicate_period_presence(p0, [3]),
    lambda: students.duplicate_period_presence(p0, ["P1"]),
    lambda: students.duplicate_period_presence(p0, [s_exclude]),
    lambda: students.duplicate_period_presence(p0, [p1, None]),
    lambda: students.duplicate_period_presence(p0),
):
    try:
        call()
    except TypeError as error:
        assert not isinstance(error, collomatique.Error)
        assert str(error)
    else:
        raise AssertionError("invalid arguments must raise TypeError")

assert s_exclude.excluded_periods == frozenset({p0, p3})
assert s_include.excluded_periods == frozenset({p1, p2, p3})
assert {
    (period.id, subject.id)
    for period, subject, members in doc.assignments
    if s_exclude in members
} == expected_removed_rows | kept_rows_exclude
assert doc.undo_name == undo_after_temp
