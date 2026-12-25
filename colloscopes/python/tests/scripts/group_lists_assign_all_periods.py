import collomatique

# `source` is a throwaway copy of a real colloscope, `target` is where the
# script saves the document for rust to verify persistence, and
# `assign_all_label` / `unassign_all_label` are the French descriptions of
# `GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(..., Some/None)`.
doc = collomatique.load(source)
group_lists = doc.group_lists
periods = list(doc.periods)
assert len(periods) >= 3

active_periods = periods[:2]
excluded_period = periods[2]

# Pick a subject with interrogations that has a writable (slot, week) cell on
# both active periods so we can exercise cascade trimming and clearing later.
subject = None
cells = []
for candidate in doc.subjects:
    if candidate.interrogation is None:
        continue
    found = []
    for period in active_periods:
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
    if len(found) == len(active_periods):
        subject = candidate
        cells = found
        break

assert subject is not None
assert len(cells) == 2

# Exclude the subject from the third period so we verify excluded periods are
# skipped rather than refused.
doc.subjects.set_period_status(subject, excluded_period, False)
assert excluded_period in subject.excluded_periods
assert group_lists.association_for(excluded_period, subject) is None

# Capture original associations for this subject and for all other subjects.
original_for_subject = {
    period: group_lists.association_for(period, subject) for period in periods
}
other_associations_before = {
    (period, other_subj): gl
    for period, other_subj, gl in group_lists.associations()
    if other_subj != subject
}
assert other_associations_before

# Create two fresh lists: a wide list (3 groups) and a narrow list (1 group).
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

# 1. Assign across all active periods in one op, skipping the excluded period.
res = group_lists.set_association_for_all_periods(subject, wide_list)
assert isinstance(res, collomatique.OpResult)
assert not isinstance(res, collomatique.AddResult)
assert not hasattr(res, "created")
assert res.warnings == []

for period in active_periods:
    assert group_lists.association_for(period, subject) == wide_list
assert group_lists.association_for(excluded_period, subject) is None
assert {
    (period, other_subj): gl
    for period, other_subj, gl in group_lists.associations()
    if other_subj != subject
} == other_associations_before

# Persist to disk for rust to verify persisted associations.
doc.save(target)

# Single-step undo reverts every active period at once, and redo restores them.
assert doc.undo_name == assign_all_label
doc.undo()
assert doc.redo_name == assign_all_label
for period in periods:
    assert group_lists.association_for(period, subject) == original_for_subject[period]

doc.redo()
for period in active_periods:
    assert group_lists.association_for(period, subject) == wide_list
assert group_lists.association_for(excluded_period, subject) is None

# Passing ids and keyword arguments works identically.
kw_res = group_lists.set_association_for_all_periods(
    subject=subject.id, group_list=wide_list.id
)
assert isinstance(kw_res, collomatique.OpResult)
assert kw_res.warnings == []
assert doc.undo_name == assign_all_label
doc.undo()

# 2. Cascade trimming when switching to a narrower list, and clearing with None.
for slot, week in cells:
    r = doc.colloscope.set_interrogation(slot, week, [0, 2])
    assert r.warnings == []
    assert doc.colloscope.interrogation(slot, week) == frozenset({0, 2})

trimmed = group_lists.set_association_for_all_periods(subject, narrow_list)
assert isinstance(trimmed, collomatique.OpResult)
assert [w.kind for w in trimmed.warnings] == [
    "RemoveGroupsFromInterrogationCell",
    "RemoveGroupsFromInterrogationCell",
]
assert {
    (w.details["slot"], w.details["week"], tuple(w.details["groups"]))
    for w in trimmed.warnings
} == {(slot.id, week.id, (2,)) for slot, week in cells}
assert all(w.parent is None for w in trimmed.warnings)
for slot, week in cells:
    assert doc.colloscope.interrogation(slot, week) == frozenset({0})
for period in active_periods:
    assert group_lists.association_for(period, subject) == narrow_list
assert group_lists.association_for(excluded_period, subject) is None

# Undo restores the wide list and both interrogation cells in one step.
assert doc.undo_name == assign_all_label
doc.undo()
for period in active_periods:
    assert group_lists.association_for(period, subject) == wide_list
for slot, week in cells:
    assert doc.colloscope.interrogation(slot, week) == frozenset({0, 2})

# Clear with None across all active periods: empties both cells, keeps the list.
cleared = group_lists.set_association_for_all_periods(subject, None)
assert isinstance(cleared, collomatique.OpResult)
assert [w.kind for w in cleared.warnings] == [
    "RemoveGroupsFromInterrogationCell",
    "RemoveGroupsFromInterrogationCell",
]
assert {
    (w.details["slot"], w.details["week"], tuple(w.details["groups"]))
    for w in cleared.warnings
} == {(slot.id, week.id, (0, 2)) for slot, week in cells}
assert all(w.parent is None for w in cleared.warnings)
for period in periods:
    assert group_lists.association_for(period, subject) is None
for slot, week in cells:
    assert doc.colloscope.interrogation(slot, week) is None
assert wide_list in group_lists

# Single-step undo reverts the clear and restores both cells.
assert doc.undo_name == unassign_all_label
doc.undo()
assert doc.redo_name == unassign_all_label
for period in active_periods:
    assert group_lists.association_for(period, subject) == wide_list
assert group_lists.association_for(excluded_period, subject) is None
for slot, week in cells:
    assert doc.colloscope.interrogation(slot, week) == frozenset({0, 2})

# Clearing by id when already cleared is accepted with no warnings.
doc.redo()
cleared_again = group_lists.set_association_for_all_periods(subject.id, None)
assert cleared_again.warnings == []
assert doc.undo_name == unassign_all_label

# 3. Model refusal: subject with no interrogations raises GroupListsError.
no_colles = next(s for s in doc.subjects if s.interrogation is None)
for gl_arg in (wide_list, None):
    try:
        group_lists.set_association_for_all_periods(no_colles, gl_arg)
    except collomatique.GroupListsError as error:
        assert isinstance(error, collomatique.UpdateError)
        assert isinstance(error, collomatique.Error)
        assert str(error)
        assert error.op == "AssignGroupListToSubjectAllPeriods"
        assert error.case == "SubjectHasNoInterrogation"
        assert error.details == (no_colles.id,)
    else:
        raise AssertionError(
            "assigning across all periods for a subject with no interrogations must raise GroupListsError"
        )

# 4. Stale / foreign handles and invalid argument types.
group_lists.remove(narrow_list)
temp_subject = doc.subjects.add(collomatique.SubjectData("Temporaire")).created
doc.subjects.remove(temp_subject)

for call in (
    lambda: group_lists.set_association_for_all_periods(subject, narrow_list),
    lambda: group_lists.set_association_for_all_periods(subject, narrow_list.id),
    lambda: group_lists.set_association_for_all_periods(temp_subject, wide_list),
    lambda: group_lists.set_association_for_all_periods(temp_subject.id, wide_list),
    lambda: group_lists.set_association_for_all_periods(temp_subject, None),
    # Doubly wrong: subject is resolved before group_list.
    lambda: group_lists.set_association_for_all_periods(temp_subject, 123),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError(
            "stale subject or group list must raise StaleHandleError"
        )

other = collomatique.load(source)
foreign_subject = next(s for s in other.subjects if s.interrogation is not None)
foreign_list = list(other.group_lists)[0]
for call in (
    lambda: group_lists.set_association_for_all_periods(foreign_subject, wide_list),
    lambda: group_lists.set_association_for_all_periods(foreign_subject, None),
    lambda: group_lists.set_association_for_all_periods(subject, foreign_list),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError(
            "foreign subject or group list must raise StaleHandleError"
        )

for call in (
    lambda: group_lists.set_association_for_all_periods(3, wide_list),
    lambda: group_lists.set_association_for_all_periods("Maths", None),
    lambda: group_lists.set_association_for_all_periods(periods[0], wide_list),
    lambda: group_lists.set_association_for_all_periods(subject, 123),
    lambda: group_lists.set_association_for_all_periods(subject, periods[0]),
    lambda: group_lists.set_association_for_all_periods(subject),
):
    try:
        call()
    except TypeError:
        pass
    else:
        raise AssertionError(
            "invalid arguments to set_association_for_all_periods must raise TypeError"
        )
