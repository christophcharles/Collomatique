import collomatique

# `source` is a throwaway copy of a real colloscope, `target` is where the
# script leaves the document for rust to read back, and the five labels are the
# french names `ops` gives the operations this script runs — the colloscope's
# four, and the group list add it needs to have an automatic list at all —
# handed in from rust so that this pins the operations' own labels and not
# merely some strings.
#
# Everything else this script leans on it finds for itself, off the document;
# what rust asserts on its own side is that the example really holds those
# shapes. The two indices it leaves behind say which subject and which period
# the second stage's refusal is about, in the collections' own order.
doc = collomatique.load(source)
colloscope = doc.colloscope
group_lists = doc.group_lists

# The example carries no interrogations, and already holds placements for its
# existing group lists.
assert list(colloscope.interrogations()) == []
initial_group_list_rows = list(colloscope.group_lists())
assert len(initial_group_list_rows) == len(group_lists)

# The coordinate: a cell a colle can really sit on, whose subject holds a group
# list on that week's period — the list is what the group numbers are measured
# against, so a cell without one could hold nothing.
weeks = list(doc.weeks)
cell_slot, cell_week = next(
    (slot, week)
    for slot in doc.slots
    for week in weeks
    if doc.is_interrogation_possible(slot, week)
    and group_lists.association_for(week.period, slot.subject) is not None
)
cell_subject = cell_slot.subject
cell_period = cell_week.period
bound = group_lists.association_for(cell_period, cell_subject).group_count
assert bound > 2

# What the second stage needs to find the same subject and the same period from
# rust, in the collections' own order.
cell_subject_index = list(doc.subjects).index(cell_subject)
cell_period_index = list(doc.periods).index(cell_period)

# One cell, written whole. The groups are any iterable of numbers — here the
# set the read hands back the shape of.
written = colloscope.set_interrogation(cell_slot, cell_week, {0, 2})
assert isinstance(written, collomatique.OpResult)
# Nothing in the document points at a colloscope cell, so there is nothing for
# the cascade to repair. The result says so rather than the call saying nothing.
assert written.warnings == []
# A write that creates nothing has no `created` at all, rather than one holding
# `None`: different answers are different types.
assert not isinstance(written, collomatique.AddResult)
assert not hasattr(written, "created")

assert colloscope.interrogation(cell_slot, cell_week) == frozenset({0, 2})
assert list(colloscope.interrogations()) == [(cell_slot, cell_week, frozenset({0, 2}))]

# The coordinate is named by an id or by a handle, interchangeably — this is
# the write half of the argument convention — and the groups are a tuple this
# time: the cell becomes exactly what it is given, so the 0 and the 2 are gone.
colloscope.set_interrogation(cell_slot.id, cell_week.id, (1,))
assert colloscope.interrogation(cell_slot, cell_week) == frozenset({1})

# An empty iterable is the absent cell — the same `None` the read answers — so
# this is how a cell is cleared, and why there is no `remove` here.
cleared = colloscope.set_interrogation(cell_slot, cell_week, [])
assert cleared.warnings == []
assert colloscope.interrogation(cell_slot, cell_week) is None
assert list(colloscope.interrogations()) == []

# And back, from a list that names a group twice: the model stores a set, so
# what lands is the set.
colloscope.set_interrogation(cell_slot, cell_week, [0, 2, 2])
assert colloscope.interrogation(cell_slot, cell_week) == frozenset({0, 2})

# Add a fresh group list to exercise placement writes without disturbing the
# example's existing lists.
students = list(doc.students)
harry, ron = students[0], students[1]
added_list = group_lists.add(
    collomatique.GroupListData(
        "Colles automatiques",
        group_names=[None, None, None],
    )
).created
assert colloscope.group_list(added_list) is None

placed = colloscope.set_group_list(added_list, {harry: 0, ron: 2})
assert isinstance(placed, collomatique.OpResult)
assert placed.warnings == []

placements = colloscope.group_list(added_list)
assert dict(placements) == {harry: 0, ron: 2}
# The mapping is read-only: reading it is reading the document, and mutating it
# is a `TypeError`.
try:
    placements[harry] = 1
except TypeError:
    pass
else:
    raise AssertionError("the placements of a group list are read-only")

rows = list(colloscope.group_lists())
assert len(rows) == len(initial_group_list_rows) + 1
rows_by_list = dict(rows)
assert added_list in rows_by_list
assert dict(rows_by_list[added_list]) == {harry: 0, ron: 2}

# By id, and the row is written whole here too: the student the mapping leaves
# out is placed nowhere afterwards.
colloscope.set_group_list(added_list.id, {harry.id: 1})
assert dict(colloscope.group_list(added_list)) == {harry: 1}

# An empty mapping is the absent row, exactly as an empty iterable is the
# absent cell.
emptied = colloscope.set_group_list(added_list, {})
assert emptied.warnings == []
assert colloscope.group_list(added_list) is None
assert list(colloscope.group_lists()) == initial_group_list_rows

colloscope.set_group_list(added_list, {harry: 0, ron: 2})

# This is what rust reads back off the disk: one cell and the added list's
# placement row alongside the example's existing placements.
doc.save(target)

# The refusals this family keeps for the model. Each of them is a statement
# about the document rather than about an argument's shape, so each arrives as
# the family's own exception rather than from the argument convention.
inactive = next(week for week in weeks if not week.interrogations)
for call, op, case, details in (
    (
        lambda: colloscope.set_group_list(added_list, {harry: added_list.group_count}),
        "UpdateColloscopeGroupList",
        "InvalidGroupNumForStudentInGroupList",
        (added_list.id, harry.id),
    ),
    # A week the slot does not run on carries no colle, whatever the groups
    # say.
    (
        lambda: colloscope.set_interrogation(cell_slot, inactive, {0}),
        "UpdateColloscopeInterrogation",
        "InterrogationOnInactiveWeek",
        (cell_slot.id, inactive.id),
    ),
    (
        lambda: colloscope.set_interrogation(cell_slot, cell_week, {bound}),
        "UpdateColloscopeInterrogation",
        "InvalidGroupNumInInterrogation",
        (cell_slot.id, cell_week.id),
    ),
):
    try:
        call()
    except collomatique.ColloscopeError as error:
        assert isinstance(error, collomatique.UpdateError)
        assert isinstance(error, collomatique.Error)
        assert str(error)
        assert error.op == op
        assert error.case == case
        # The entities the model named, as the id classes — the very ones this
        # script is holding.
        assert error.details == details
    else:
        raise AssertionError(f"{op}/{case} must refuse")

# The two writes are refused before any op is built when what they are given
# was never of the right shape.
for call in (
    lambda: colloscope.set_group_list(added_list, [harry]),
    lambda: colloscope.set_group_list(added_list, {harry: "premier"}),
    lambda: colloscope.set_group_list(added_list, {"Harry": 0}),
    lambda: colloscope.set_interrogation(cell_slot, cell_week, 3),
    lambda: colloscope.set_interrogation(cell_slot, cell_week, {"zéro"}),
):
    try:
        call()
    except TypeError as error:
        assert not isinstance(error, collomatique.Error)
        assert str(error)
    else:
        raise AssertionError("a placement or a group number of the wrong shape must refuse")

# A student named twice — once by handle and once by id, the only way one
# mapping can hold them both — is a call that says two things at once.
try:
    colloscope.set_group_list(added_list, {harry: 0, harry.id: 1})
except ValueError as error:
    assert not isinstance(error, collomatique.Error)
    assert str(error)
else:
    raise AssertionError("a student placed twice must refuse")

# Something that was never a reference to this document at all is a
# `TypeError`: it is not a stale anything.
for call in (
    lambda: colloscope.set_interrogation(3, cell_week, set()),
    lambda: colloscope.set_interrogation(cell_slot, "la première", set()),
    lambda: colloscope.set_group_list("Maisons", {}),
    lambda: colloscope.erase_group_list("Maisons"),
):
    try:
        call()
    except TypeError:
        pass
    else:
        raise AssertionError("a coordinate that is not a reference must not resolve")

# `other` is this same file loaded twice, so its slots, weeks, group lists and
# students carry the very ids this document uses — and still name nothing here.
other = collomatique.load(source)
foreign_slot = list(other.slots)[0]
foreign_week = list(other.weeks)[0]
foreign_list = list(other.group_lists)[0]
foreign_student = list(other.students)[0]

for call in (
    lambda: colloscope.set_interrogation(foreign_slot, cell_week, set()),
    lambda: colloscope.set_interrogation(cell_slot, foreign_week, set()),
    lambda: colloscope.set_group_list(foreign_list, {}),
    lambda: colloscope.erase_group_list(foreign_list),
    lambda: colloscope.set_group_list(added_list, {foreign_student: 0}),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("a reference of another document must not resolve")

# Nothing of that was written: the document is what the last accepted write
# left.
assert colloscope.interrogation(cell_slot, cell_week) == frozenset({0, 2})
assert dict(colloscope.group_list(added_list)) == {harry: 0, ron: 2}

# Per-list erase: clears only the targeted list's placements, leaving other
# lists and interrogations untouched.
second_list = group_lists.add(
    collomatique.GroupListData(
        "Colles automatiques 2",
        group_names=[None, None],
    )
).created
colloscope.set_group_list(second_list, {harry: 1})
assert dict(colloscope.group_list(second_list)) == {harry: 1}

erased_one = colloscope.erase_group_list(added_list)
assert isinstance(erased_one, collomatique.OpResult)
assert not isinstance(erased_one, collomatique.AddResult)
assert not hasattr(erased_one, "created")
assert erased_one.warnings == []
assert colloscope.group_list(added_list) is None
assert dict(colloscope.group_list(second_list)) == {harry: 1}
assert colloscope.interrogation(cell_slot, cell_week) == frozenset({0, 2})

assert doc.undo_name == erase_group_list_label
doc.undo()
assert doc.redo_name == erase_group_list_label
assert dict(colloscope.group_list(added_list)) == {harry: 0, ron: 2}
assert dict(colloscope.group_list(second_list)) == {harry: 1}

doc.redo()
assert doc.undo_name == erase_group_list_label
assert colloscope.group_list(added_list) is None
assert dict(colloscope.group_list(second_list)) == {harry: 1}

# Clearing an already-empty list is not a refusal and succeeds with empty
# warnings; handles and ids work interchangeably.
erased_empty = colloscope.erase_group_list(added_list.id)
assert isinstance(erased_empty, collomatique.OpResult)
assert erased_empty.warnings == []
assert colloscope.group_list(added_list) is None
assert dict(colloscope.group_list(second_list)) == {harry: 1}
assert doc.undo_name == erase_group_list_label

# Clearing a populated list by id clears only that row and keeps interrogations
# intact.
erased_second = colloscope.erase_group_list(second_list.id)
assert erased_second.warnings == []
assert colloscope.group_list(second_list) is None
assert list(colloscope.group_lists()) == initial_group_list_rows
assert colloscope.interrogation(cell_slot, cell_week) == frozenset({0, 2})
assert doc.undo_name == erase_group_list_label

# Removing the list makes both its handle and its id stale for erase_group_list.
group_lists.remove(second_list)
for call in (
    lambda: colloscope.erase_group_list(second_list),
    lambda: colloscope.erase_group_list(second_list.id),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("a removed group list must not be erased")

# Undo the per-list erase block to return to the single added list.
for _ in range(6):
    doc.undo()
assert second_list not in group_lists
assert colloscope.interrogation(cell_slot, cell_week) == frozenset({0, 2})
assert dict(colloscope.group_list(added_list)) == {harry: 0, ron: 2}

# Erasing the colloscope empties the cells and leaves the placements standing.
# It is one operation however many rows it emptied.
erased = colloscope.erase()
assert erased.warnings == []
assert list(colloscope.interrogations()) == []
assert colloscope.interrogation(cell_slot, cell_week) is None
assert dict(colloscope.group_list(added_list)) == {harry: 0, ron: 2}

# Each accepted call was its own undo slot, named by the operation itself.
assert doc.undo_name == erase_label
doc.undo()
assert doc.redo_name == erase_label
assert colloscope.interrogation(cell_slot, cell_week) == frozenset({0, 2})

assert doc.undo_name == set_group_list_label
doc.undo()
assert colloscope.group_list(added_list) is None

doc.undo()
assert dict(colloscope.group_list(added_list)) == {harry: 1}

doc.undo()
assert dict(colloscope.group_list(added_list)) == {harry: 0, ron: 2}

doc.undo()
assert colloscope.group_list(added_list) is None

assert doc.undo_name == add_group_list_label
doc.undo()
assert added_list not in group_lists

assert doc.undo_name == set_interrogation_label
doc.undo()
assert colloscope.interrogation(cell_slot, cell_week) is None

doc.undo()
assert colloscope.interrogation(cell_slot, cell_week) == frozenset({1})

doc.undo()
assert colloscope.interrogation(cell_slot, cell_week) == frozenset({0, 2})

doc.undo()
assert list(colloscope.interrogations()) == []
assert doc.can_undo is False

# The added list went with its own undo, so the handle naming it is dead — and
# a dead group list is refused by the argument convention, not by the model.
for call in (
    lambda: colloscope.set_group_list(added_list, {harry: 0}),
    lambda: colloscope.set_group_list(added_list.id, {harry: 0}),
    lambda: colloscope.erase_group_list(added_list),
    lambda: colloscope.erase_group_list(added_list.id),
    # A call that is wrong about both names the *list*: a mapping meant for
    # nothing is moot, so the addressee is resolved first.
    lambda: colloscope.set_group_list(added_list, {"Harry": 0}),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("a dead group list must not be written through")

assert doc.can_undo is False
