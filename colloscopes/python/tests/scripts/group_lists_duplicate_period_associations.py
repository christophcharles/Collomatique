import collomatique

# `source` is a throwaway copy of a real colloscope, `target` is where the
# script saves the document for rust to verify persistence, and
# `duplicate_associations_label` is the French description of
# `GroupListsUpdateOp::DuplicatePeriodAssociations`.
doc = collomatique.load(source)
group_lists = doc.group_lists
initial_periods = list(doc.periods)
assert len(initial_periods) >= 3

p0, p1, p2 = initial_periods[0], initial_periods[1], initial_periods[2]

# Pick two distinct subjects with interrogations that run on p0, p1, p2, where
# `subj_a` has writable interrogation cells on both p1 and p2 for cascade tests.
interrogated = [
    s
    for s in doc.subjects
    if s.interrogation is not None
    and not any(p in s.excluded_periods for p in (p0, p1, p2))
]
subj_a = None
cells_a = []
for candidate in interrogated:
    found = []
    for period in (p1, p2):
        cell = next(
            (
                (slot, week)
                for slot in candidate.slots
                for week in period.weeks
                if doc.is_interrogation_possible(slot, week)
            ),
            None,
        )
        if cell is not None:
            found.append(cell)
    if len(found) == 2:
        subj_a = candidate
        cells_a = found
        break

assert subj_a is not None
assert len(cells_a) == 2
subj_b = next(s for s in interrogated if s != subj_a)
no_colles = next(s for s in doc.subjects if s.interrogation is None)

# Add a fourth period p3 so we have an omitted period and can exclude `subj_b`
# on it to verify excluded-subject skipping in both directions.
p3 = doc.periods.add(1).created
doc.subjects.set_period_status(subj_b, p3, False)
assert p3 in subj_b.excluded_periods

# Create three fresh lists: wide (3 groups), narrow (1 group), other (2 groups).
wide_list = group_lists.add(
    collomatique.GroupListData(
        "Liste large",
        students_per_group=(1, 4),
        group_names=["Alpha", "Beta", "Gamma"],
    )
).created
narrow_list = group_lists.add(
    collomatique.GroupListData(
        "Liste etroite",
        students_per_group=(1, 4),
        group_names=["Unique"],
    )
).created
other_list = group_lists.add(
    collomatique.GroupListData(
        "Liste autre",
        students_per_group=(1, 4),
        group_names=["Un", "Deux"],
    )
).created

# Set up known associations across p0, p1, p2, p3.
group_lists.set_subject_associations(
    subj_a, {p0: narrow_list, p1: wide_list, p2: other_list, p3: other_list}
)
group_lists.set_subject_associations(
    subj_b, {p0: None, p1: other_list, p2: wide_list}
)

# 1. Happy path multi-target copy: copies both non-None and None associations
#    to multiple targets in one op, leaving omitted period p3 untouched.
res = group_lists.duplicate_period_associations(p0, [p1, p2.id])
assert isinstance(res, collomatique.OpResult)
assert not isinstance(res, collomatique.AddResult)
assert not hasattr(res, "created")
assert res.warnings == []

for target_period in (p1, p2):
    assert group_lists.association_for(target_period, subj_a) == narrow_list
    assert group_lists.association_for(target_period, subj_b) is None
    assert group_lists.association_for(target_period, no_colles) is None
    for subj in doc.subjects:
        if subj.interrogation is None:
            continue
        if p0 in subj.excluded_periods or target_period in subj.excluded_periods:
            continue
        assert group_lists.association_for(target_period, subj) == group_lists.association_for(
            p0, subj
        )

# Omitted period p3 is untouched.
assert group_lists.association_for(p3, subj_a) == other_list
assert group_lists.association_for(p3, subj_b) is None

# Persist to disk for rust to verify the duplicated associations.
doc.save(target)

# Single-step undo reverts both target periods at once; redo restores them.
assert doc.undo_name == duplicate_associations_label
doc.undo()
assert doc.redo_name == duplicate_associations_label
assert group_lists.association_for(p1, subj_a) == wide_list
assert group_lists.association_for(p2, subj_a) == other_list
assert group_lists.association_for(p1, subj_b) == other_list
assert group_lists.association_for(p2, subj_b) == wide_list
assert group_lists.association_for(p3, subj_a) == other_list

doc.redo()
assert group_lists.association_for(p1, subj_a) == narrow_list
assert group_lists.association_for(p2, subj_a) == narrow_list
assert group_lists.association_for(p1, subj_b) is None
assert group_lists.association_for(p2, subj_b) is None
doc.undo()

# 2. Backwards and non-adjacent copying, generators/tuples/sets, keyword args,
#    duplicate spellings in targets, and skipping excluded subjects.
# Backwards: p2 -> (p0,)
back = group_lists.duplicate_period_associations(p2, (p0,))
assert back.warnings == []
assert group_lists.association_for(p0, subj_a) == other_list
assert group_lists.association_for(p0, subj_b) == wide_list
assert doc.undo_name == duplicate_associations_label
doc.undo()
assert group_lists.association_for(p0, subj_a) == narrow_list
assert group_lists.association_for(p0, subj_b) is None

# Non-adjacent with generator, keyword args, and duplicate spellings [p2, p2.id].
non_adj = group_lists.duplicate_period_associations(
    source=p0.id, targets=(p for p in [p2, p2.id])
)
assert non_adj.warnings == []
assert group_lists.association_for(p2, subj_a) == narrow_list
assert group_lists.association_for(p2, subj_b) is None
assert group_lists.association_for(p1, subj_a) == wide_list
doc.undo()

# Excluded on target: `subj_b` is excluded on p3, so copying p1 -> {p3} updates
# `subj_a` on p3 while skipping `subj_b`.
excl_target = group_lists.duplicate_period_associations(p1, {p3})
assert excl_target.warnings == []
assert group_lists.association_for(p3, subj_a) == wide_list
assert group_lists.association_for(p3, subj_b) is None
doc.undo()

# Excluded on source: `subj_b` is excluded on p3, so copying p3 -> [p1] updates
# `subj_a` on p1 while leaving `subj_b`'s association on p1 untouched.
excl_source = group_lists.duplicate_period_associations(p3, [p1])
assert excl_source.warnings == []
assert group_lists.association_for(p1, subj_a) == other_list
assert group_lists.association_for(p1, subj_b) == other_list
doc.undo()

# 3. Empty targets is a valid no-op on a valid source period.
snapshot = list(group_lists.associations())
for empty in ([], (), set(), (p for p in [])):
    noop = group_lists.duplicate_period_associations(p0, empty)
    assert isinstance(noop, collomatique.OpResult)
    assert noop.warnings == []
    assert list(group_lists.associations()) == snapshot
    assert doc.undo_name == duplicate_associations_label
    doc.undo()

# 4. Cascade warnings on multi-target duplication + single-step undo.
group_lists.set_subject_associations(subj_a, {p1: wide_list, p2: wide_list})
slot1, week1 = cells_a[0]
slot2, week2 = cells_a[1]
for slot, week in cells_a:
    r = doc.colloscope.set_interrogation(slot, week, [0, 2])
    assert r.warnings == []
    assert doc.colloscope.interrogation(slot, week) == frozenset({0, 2})

# Copy narrow_list (1 group) from p0 onto [p1, p2]: trims group 2 from both cells.
trimmed = group_lists.duplicate_period_associations(p0, [p1, p2])
assert [w.kind for w in trimmed.warnings] == [
    "RemoveGroupsFromInterrogationCell",
    "RemoveGroupsFromInterrogationCell",
]
assert {
    (w.details["slot"], w.details["week"], tuple(w.details["groups"]))
    for w in trimmed.warnings
} == {
    (slot1.id, week1.id, (2,)),
    (slot2.id, week2.id, (2,)),
}
assert all(w.parent is None for w in trimmed.warnings)
assert doc.colloscope.interrogation(slot1, week1) == frozenset({0})
assert doc.colloscope.interrogation(slot2, week2) == frozenset({0})

# Single undo restores both target periods' associations and interrogation cells.
assert doc.undo_name == duplicate_associations_label
doc.undo()
assert group_lists.association_for(p1, subj_a) == wide_list
assert group_lists.association_for(p2, subj_a) == wide_list
assert doc.colloscope.interrogation(slot1, week1) == frozenset({0, 2})
assert doc.colloscope.interrogation(slot2, week2) == frozenset({0, 2})

# Copy None from p0 onto [p1, p2]: clears both cells completely.
group_lists.set_association(p0, subj_a, None)
cleared = group_lists.duplicate_period_associations(p0, [p1, p2])
assert [w.kind for w in cleared.warnings] == [
    "RemoveGroupsFromInterrogationCell",
    "RemoveGroupsFromInterrogationCell",
]
assert {
    (w.details["slot"], w.details["week"], tuple(w.details["groups"]))
    for w in cleared.warnings
} == {
    (slot1.id, week1.id, (0, 2)),
    (slot2.id, week2.id, (0, 2)),
}
assert all(w.parent is None for w in cleared.warnings)
assert group_lists.association_for(p1, subj_a) is None
assert group_lists.association_for(p2, subj_a) is None
assert doc.colloscope.interrogation(slot1, week1) is None
assert doc.colloscope.interrogation(slot2, week2) is None

doc.undo()
assert group_lists.association_for(p1, subj_a) == wide_list
assert group_lists.association_for(p2, subj_a) == wide_list
assert doc.colloscope.interrogation(slot1, week1) == frozenset({0, 2})
assert doc.colloscope.interrogation(slot2, week2) == frozenset({0, 2})

# 5. Model refusal: SourceInTargets raises GroupListsError atomically.
undo_before_errors = doc.undo_name
for targets in ([p0], [p0.id], [p1, p0], [p1, p0.id, p2]):
    try:
        group_lists.duplicate_period_associations(p0, targets)
    except collomatique.GroupListsError as error:
        assert isinstance(error, collomatique.UpdateError)
        assert isinstance(error, collomatique.Error)
        assert str(error)
        assert error.op == "DuplicatePeriodAssociations"
        assert error.case == "SourceInTargets"
        assert error.details == (p0.id,)
    else:
        raise AssertionError("naming source in targets must raise GroupListsError")

# Atomicity check: p1, p2, and their cells were not modified.
assert group_lists.association_for(p1, subj_a) == wide_list
assert group_lists.association_for(p2, subj_a) == wide_list
assert doc.colloscope.interrogation(slot1, week1) == frozenset({0, 2})
assert doc.colloscope.interrogation(slot2, week2) == frozenset({0, 2})
assert doc.undo_name == undo_before_errors

# 6. Stale and foreign period handles raise StaleHandleError.
temp_period = doc.periods.add(1).created
doc.periods.remove_with_weeks(temp_period)
undo_after_temp = doc.undo_name

other = collomatique.load(source)
foreign_period = list(other.periods)[0]

for call in (
    lambda: group_lists.duplicate_period_associations(temp_period, [p1]),
    lambda: group_lists.duplicate_period_associations(temp_period.id, [p1]),
    lambda: group_lists.duplicate_period_associations(temp_period, []),
    lambda: group_lists.duplicate_period_associations(temp_period, 123),
    lambda: group_lists.duplicate_period_associations(p0, [p1, temp_period]),
    lambda: group_lists.duplicate_period_associations(p0, [p1, temp_period.id]),
    lambda: group_lists.duplicate_period_associations(p0, [p0, temp_period]),
    lambda: group_lists.duplicate_period_associations(foreign_period, [p1]),
    lambda: group_lists.duplicate_period_associations(foreign_period, []),
    lambda: group_lists.duplicate_period_associations(p0, [p1, foreign_period]),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("stale or foreign period must raise StaleHandleError")

# 7. Invalid types raise TypeError (not collomatique.Error).
for call in (
    lambda: group_lists.duplicate_period_associations(3, [p1]),
    lambda: group_lists.duplicate_period_associations("P1", [p1]),
    lambda: group_lists.duplicate_period_associations(None, [p1]),
    lambda: group_lists.duplicate_period_associations(subj_a, [p1]),
    lambda: group_lists.duplicate_period_associations(p0, None),
    lambda: group_lists.duplicate_period_associations(p0, 123),
    lambda: group_lists.duplicate_period_associations(p0, p1),
    lambda: group_lists.duplicate_period_associations(p0, ""),
    lambda: group_lists.duplicate_period_associations(p0, "P1"),
    lambda: group_lists.duplicate_period_associations(p0, b""),
    lambda: group_lists.duplicate_period_associations(p0, b"P1"),
    lambda: group_lists.duplicate_period_associations(p0, [3]),
    lambda: group_lists.duplicate_period_associations(p0, ["P1"]),
    lambda: group_lists.duplicate_period_associations(p0, [subj_a]),
    lambda: group_lists.duplicate_period_associations(p0, [p1, None]),
    lambda: group_lists.duplicate_period_associations(p0),
):
    try:
        call()
    except TypeError as error:
        assert not isinstance(error, collomatique.Error)
        assert str(error)
    else:
        raise AssertionError("invalid arguments must raise TypeError")

assert group_lists.association_for(p1, subj_a) == wide_list
assert group_lists.association_for(p2, subj_a) == wide_list
assert doc.colloscope.interrogation(slot1, week1) == frozenset({0, 2})
assert doc.colloscope.interrogation(slot2, week2) == frozenset({0, 2})
assert doc.undo_name == undo_after_temp
