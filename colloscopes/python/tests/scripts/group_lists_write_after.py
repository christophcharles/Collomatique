import collomatique

# The stage before this one undid every write it made, so the document is the
# example again — and rust has since written four things the write surface
# cannot reach yet. Three of them are the colloscope's, which is a later piece
# of the mirror: the served list turned automatic, a placement row for it, and
# one colle at a coordinate that list bounds. The fourth is the subjects', also
# a later piece: the served subject stopped running on one period, which is
# what makes the last refusal reachable at all.
assert prepared_filling.warnings == []
assert prepared_placements.warnings == []
assert prepared_cell.warnings == []

group_lists = doc.group_lists

# The list is the only automatic one, and the cell is the only colle: rust
# cannot hand a script an id, so the script reads its own off the document.
served = next(
    group_list for group_list in group_lists if not group_list.is_prefilled
)
slot, week, groups = list(doc.colloscope.interrogations())[0]
cell_period, cell_subject = week.period, slot.subject

# The colle is measured against the list its coordinate uses — that is the hop
# every cascade below walks.
assert group_lists.association_for(cell_period, cell_subject) == served
assert groups == frozenset({0, 2})
assert served.group_count > 2

placements = doc.colloscope.group_list(served)
placed_low = next(student for student, group in placements.items() if group == 0)
placed_high = next(student for student, group in placements.items() if group == 2)

# The `update` cascade, both halves at once: a list with fewer groups leaves
# out of range both the colles that name a dropped group and the students
# placed in one. A read-modify-write is what a script does here, and it carries
# the filling along with the parameters, since the model seals the two.
narrowed = served.to_data()
assert len(narrowed.group_names) == served.group_count
narrowed.group_names = narrowed.group_names[:2]
result = group_lists.update(served, narrowed)

for w in result.warnings:
    assert isinstance(w, collomatique.Warning)
    assert str(w)
    assert isinstance(w.details, dict)
    # The whole-value argument the elementary op needed is not a coordinate.
    assert "rebuilt" not in w.details

# The colle goes first: the interrogation row is the predicate the model
# declares ahead of the placement one.
assert [w.kind for w in result.warnings] == [
    "RemoveGroupsFromInterrogationCell",
    "RemoveStudentColloscopePlacement",
]
trimmed, unplaced = result.warnings
assert trimmed.details == {"slot": slot.id, "week": week.id, "groups": [2]}
assert unplaced.details == {"group_list": served.id, "student": placed_high.id}
# The write asked for the list itself, so neither repair hangs off another.
assert all(w.parent is None for w in result.warnings)

# What still fits was left alone, in both tables.
assert doc.colloscope.interrogation(slot, week) == frozenset({0})
assert dict(doc.colloscope.group_list(served)) == {placed_low: 0}
assert served.group_count == 2

doc.undo()
assert doc.colloscope.interrogation(slot, week) == frozenset({0, 2})
assert dict(doc.colloscope.group_list(served)) == {placed_low: 0, placed_high: 2}

# Turning an automatic list prefilled replaces its placement row directly with
# the new prefilled groups (here all empty), so no cascade warning is emitted.
# The colles are untouched — they name group numbers, and the list still has as
# many groups as before.
whole = served.to_data()
whole.filling = collomatique.PrefilledGroups(
    [frozenset() for _name in whole.group_names]
)
result = group_lists.update(served, whole)

assert result.warnings == []
assert doc.colloscope.group_list(served) is None
assert doc.colloscope.interrogation(slot, week) == frozenset({0, 2})

doc.undo()
assert dict(doc.colloscope.group_list(served)) == {placed_low: 0, placed_high: 2}

# Taking the list away from the coordinate takes the group bound there to zero,
# so every group of every colle written at it is out of range and the cell
# empties in one repair naming all of them.
result = group_lists.set_association(cell_period, cell_subject, None)

assert [w.kind for w in result.warnings] == ["RemoveGroupsFromInterrogationCell"]
assert result.warnings[0].details == {
    "slot": slot.id,
    "week": week.id,
    "groups": [0, 2],
}
# An emptied cell is stored as no cell at all, which is what `None` reads.
assert doc.colloscope.interrogation(slot, week) is None
assert group_lists.association_for(cell_period, cell_subject) is None
# The list itself is untouched: a list nobody uses is an ordinary document.
assert served in group_lists
assert dict(doc.colloscope.group_list(served)) == {placed_low: 0, placed_high: 2}

doc.undo()
assert group_lists.association_for(cell_period, cell_subject) == served
assert doc.colloscope.interrogation(slot, week) == frozenset({0, 2})

# The family's second model refusal, and the one the example alone cannot show:
# a subject that does not run on a period holds no group list there. Rust
# stopped the subject from running on `gone_period` between the stages.
gone_period = next(
    period for period in doc.periods if period in cell_subject.excluded_periods
)
assert gone_period != cell_period
for group_list in (served, None):
    try:
        group_lists.set_association(gone_period, cell_subject, group_list)
    except collomatique.GroupListsError as error:
        assert isinstance(error, collomatique.UpdateError)
        assert str(error)
        assert error.op == "AssignGroupListToSubject"
        assert error.case == "SubjectDoesNotRunOnPeriod"
        # The subject the model named, then the period — the very ids this
        # script is holding, as the id classes.
        assert error.details == (cell_subject.id, gone_period.id)
        assert isinstance(error.details[0], collomatique.SubjectId)
        assert isinstance(error.details[1], collomatique.PeriodId)
    else:
        raise AssertionError(
            "a subject that does not run on a period takes no group list there"
        )

# The removal cascade, and the whole of what a group list drags along: every
# association that gave it to a subject, the colles those associations bounded,
# and its placement row.
rows = [
    (period, subject)
    for period, subject, group_list in group_lists.associations()
    if group_list == served
]
assert len(rows) > 1
lists_before = len(group_lists)

removed = group_lists.remove(served)
warnings = removed.warnings

for w in warnings:
    assert isinstance(w, collomatique.Warning)
    assert str(w)
    assert isinstance(w.details, dict)

assert [w.kind for w in warnings] == (
    ["RemoveGroupsFromInterrogationCell"]
    + ["UnassignGroupList"] * len(rows)
    + ["ClearColloscopeGroupListRow"]
)
assert [
    (w.details["period"], w.details["subject"])
    for w in warnings
    if w.kind == "UnassignGroupList"
] == [(period.id, subject.id) for period, subject in rows]
assert warnings[-1].details == {"group_list": served.id}

# The list is a tree, and this is where it says something: the colle went
# because the association that bounded it went, so the trim hangs off that
# unassignment — the object itself, and further down the list, since a repair
# lands before the one that needed it.
trimmed = warnings[0]
assert trimmed.details == {"slot": slot.id, "week": week.id, "groups": [0, 2]}
assert trimmed.parent is not None
assert trimmed.parent.kind == "UnassignGroupList"
assert trimmed.parent.details == {"period": cell_period.id, "subject": cell_subject.id}


def position(target):
    """Where `target` sits in `warnings`, by identity rather than by equality."""
    for index, warning in enumerate(warnings):
        if warning is target:
            return index
    raise AssertionError("a parent is one of the warnings of the same list")


assert position(trimmed.parent) > 0
# What the write asked for itself hangs off nothing.
assert all(
    w.parent is None
    for w in warnings
    if w.kind != "RemoveGroupsFromInterrogationCell"
)

assert served not in group_lists
assert len(group_lists) == lists_before - 1
assert all(
    group_lists.association_for(period, subject) is None for period, subject in rows
)
assert doc.colloscope.interrogation(slot, week) is None

try:
    served.name
except collomatique.StaleHandleError:
    pass
else:
    raise AssertionError("reading a removed group list must raise")

# Undoing the removal puts back everything it took: the list, the associations
# that named it, the colle at the bounded coordinate and the placement row.
doc.undo()
assert served in group_lists
assert len(group_lists) == lists_before
assert all(
    group_lists.association_for(period, subject) == served for period, subject in rows
)
assert doc.colloscope.interrogation(slot, week) == frozenset({0, 2})
assert dict(doc.colloscope.group_list(served)) == {placed_low: 0, placed_high: 2}

# Clearing a period drops every association it holds and nothing beyond them:
# the lists themselves stay, since a list nobody uses is an ordinary document,
# and the other periods keep their own rows.
all_rows = list(group_lists.associations())
cleared_rows = [
    (period, subject)
    for period, subject, _group_list in all_rows
    if period == cell_period
]
kept_rows = [row for row in all_rows if row[0] != cell_period]
assert cleared_rows
assert kept_rows
count_before = len(group_lists)

result = group_lists.clear_associations(cell_period)
assert isinstance(result, collomatique.OpResult)
assert not hasattr(result, "created")

# The one colle the document holds sits on the cleared period, and losing its
# association takes its group bound to zero — the very repair the single
# `set_association(…, None)` above draws, once per cleared coordinate that held
# a colle. The unassignments are what the call asked for rather than repairs,
# so the trim hangs off nothing.
assert [w.kind for w in result.warnings] == ["RemoveGroupsFromInterrogationCell"]
assert result.warnings[0].details == {
    "slot": slot.id,
    "week": week.id,
    "groups": [0, 2],
}
assert result.warnings[0].parent is None

assert all(
    group_lists.association_for(period, subject) is None
    for period, subject in cleared_rows
)
assert list(group_lists.associations()) == kept_rows
assert len(group_lists) == count_before
assert doc.colloscope.interrogation(slot, week) is None
# The placement row is the list's own and no association ever held it up, so it
# is untouched.
assert dict(doc.colloscope.group_list(served)) == {placed_low: 0, placed_high: 2}

# A period with nothing left to clear is no refusal: the call has nothing to
# address and repairs nothing.
again = group_lists.clear_associations(cell_period.id)
assert again.warnings == []
assert list(group_lists.associations()) == kept_rows

assert doc.undo_name == clear_label
doc.undo()
doc.undo()
assert list(group_lists.associations()) == all_rows
assert doc.colloscope.interrogation(slot, week) == frozenset({0, 2})

# Clearing a prefilled list empties every group while keeping its parameters,
# names, associations, other lists and the colloscope intact.
other_period = next(
    period for period in doc.periods if period != cell_period and period != gone_period
)
prefilled = group_lists.add(
    collomatique.GroupListData(
        "Maisons",
        students_per_group=(1, 4),
        group_names=["Gryffondor", None, "Serpentard"],
        filling=collomatique.PrefilledGroups(
            ({placed_low}, {placed_high}, frozenset())
        ),
    )
).created
group_lists.set_association(other_period, cell_subject, prefilled)

associations_before_clear = list(group_lists.associations())
other_lists_before = [
    (gl.id, gl.name, gl.is_prefilled, gl.groups)
    for gl in group_lists
    if gl != prefilled
]

cleared = group_lists.clear_groups(prefilled)
assert isinstance(cleared, collomatique.OpResult)
assert not isinstance(cleared, collomatique.AddResult)
assert not hasattr(cleared, "created")
assert cleared.warnings == []

assert prefilled.is_prefilled is True
assert prefilled.groups == (frozenset(), frozenset(), frozenset())
assert prefilled.group_count == 3
assert prefilled.group_names == ("Gryffondor", None, "Serpentard")
assert prefilled.name == "Maisons"
assert prefilled.students_per_group == (1, 4)
assert group_lists.association_for(other_period, cell_subject) == prefilled
assert list(group_lists.associations()) == associations_before_clear
assert [
    (gl.id, gl.name, gl.is_prefilled, gl.groups)
    for gl in group_lists
    if gl != prefilled
] == other_lists_before
assert doc.colloscope.interrogation(slot, week) == frozenset({0, 2})
assert dict(doc.colloscope.group_list(served)) == {placed_low: 0, placed_high: 2}

# Undo and redo work and carry the op's own label.
assert doc.undo_name == clear_groups_label
doc.undo()
assert doc.redo_name == clear_groups_label
assert prefilled.groups == (frozenset({placed_low}), frozenset({placed_high}), frozenset())

doc.redo()
assert doc.undo_name == clear_groups_label
assert prefilled.groups == (frozenset(), frozenset(), frozenset())

# Clearing an already-empty prefilled list succeeds with empty warnings.
again = group_lists.clear_groups(prefilled.id)
assert isinstance(again, collomatique.OpResult)
assert again.warnings == []
assert prefilled.groups == (frozenset(), frozenset(), frozenset())
assert doc.undo_name == clear_groups_label

# Clearing by id also empties a populated prefilled list.
doc.undo()
doc.undo()
assert prefilled.groups == (frozenset({placed_low}), frozenset({placed_high}), frozenset())
cleared_by_id = group_lists.clear_groups(prefilled.id)
assert isinstance(cleared_by_id, collomatique.OpResult)
assert cleared_by_id.warnings == []
assert prefilled.groups == (frozenset(), frozenset(), frozenset())
assert doc.undo_name == clear_groups_label

# Calling clear_groups on an automatic list refuses with GroupListsError.
for automatic_arg in (served, served.id):
    try:
        group_lists.clear_groups(automatic_arg)
    except collomatique.GroupListsError as error:
        assert isinstance(error, collomatique.UpdateError)
        assert isinstance(error, collomatique.Error)
        assert str(error)
        assert error.op == "ClearPrefilledGroupList"
        assert error.case == "AutomaticGroupList"
        assert error.details == (served.id,)
    else:
        raise AssertionError("an automatic group list has no prefilled groups to clear")

assert dict(doc.colloscope.group_list(served)) == {placed_low: 0, placed_high: 2}

# Undo the prefilled clear block back to the state before `remove_all`.
doc.undo()
doc.undo()
doc.undo()
assert prefilled not in group_lists
assert len(group_lists) == count_before
assert list(group_lists.associations()) == all_rows
assert doc.colloscope.interrogation(slot, week) == frozenset({0, 2})

# Removing every list at once is the single removal run over the whole
# collection, so each list drags along the same material: the associations that
# named it, the colles those associations bounded, and every non-empty placement
# row (both automatic and prefilled lists live in `colloscope.group_lists`).
non_empty_lists = sum(
    1
    for gl in group_lists
    if (gl.is_prefilled and any(gl.groups))
    or (not gl.is_prefilled and doc.colloscope.group_list(gl) is not None)
)
result = group_lists.remove_all()
assert isinstance(result, collomatique.OpResult)
assert not hasattr(result, "created")

kinds = [w.kind for w in result.warnings]
assert kinds.count("UnassignGroupList") == len(all_rows)
assert kinds.count("ClearColloscopeGroupListRow") == non_empty_lists
assert kinds.count("RemoveGroupsFromInterrogationCell") == 1

assert len(group_lists) == 0
assert list(group_lists.associations()) == []
assert doc.colloscope.interrogation(slot, week) is None
assert list(doc.colloscope.group_lists()) == []

# Every handle naming a list went stale with the list.
try:
    served.name
except collomatique.StaleHandleError:
    pass
else:
    raise AssertionError("reading a removed group list must raise")

# One operation, and so one undo slot, however many lists it removed.
assert doc.undo_name == remove_all_label
doc.undo()
assert len(group_lists) == count_before
assert list(group_lists.associations()) == all_rows
assert doc.colloscope.interrogation(slot, week) == frozenset({0, 2})
assert dict(doc.colloscope.group_list(served)) == {placed_low: 0, placed_high: 2}
