import collomatique

# `source` is a colloscope document written by the test: a filled colloscope,
# with cells on several (slot, week) pairs, placements for one group list, and
# another group list left unplaced. `other` is the example file (no
# interrogations, existing placements on its lists), and `new_document()`
# provides an empty colloscope.
doc = collomatique.load(source)
other = collomatique.load(other_source)

colloscope = doc.colloscope
assert isinstance(colloscope, collomatique.Colloscope)
assert repr(colloscope) == "<collomatique.Colloscope>"

# The stored cells, as (Slot, Week, frozenset) triples, in key order. The
# frozenset holds group numbers — ints, not handles — and the two handles in
# the triple read the document.
cells = list(colloscope.interrogations())
assert len(cells) > 0
assert all(
    isinstance(slot, collomatique.Slot) and slot in doc.slots
    for slot, _week, _groups in cells
)
assert all(
    isinstance(week, collomatique.Week) and week in doc.weeks
    for _slot, week, _groups in cells
)
assert all(
    isinstance(groups, frozenset)
    and all(isinstance(group, int) for group in groups)
    and len(groups) > 0
    for _slot, _week, groups in cells
)

cell_reads = [
    (slot.index, week.index, tuple(sorted(groups)))
    for slot, week, groups in cells
]

# A handle and an id name the same cell.
first_slot, first_week, first_groups = cells[0]
assert colloscope.interrogation(first_slot, first_week) == first_groups
assert colloscope.interrogation(first_slot.id, first_week.id) == first_groups

# The empty cell is one thing, `None` — the single absent answer, whatever the
# cell could have held: the week right after the first cell's is a possible
# one nobody scheduled, and the fixture's last week is switched off entirely.
weeks = list(doc.weeks)
empty_possible = colloscope.interrogation(first_slot, weeks[1])
empty_impossible = colloscope.interrogation(first_slot, weeks[-1])
assert empty_possible is None
assert empty_impossible is None
empty_cell_reads = (empty_possible, empty_impossible)

# The placements of a filled list, as a read-only mapping of Student handles
# to group numbers — a `types.MappingProxyType` over a fresh dict.
filled = next(gl for gl in doc.group_lists if gl.name == "Automatique")
unfilled = next(gl for gl in doc.group_lists if gl.name == "Maisons")
placements = colloscope.group_list(filled)
assert type(placements).__name__ == "mappingproxy"
assert all(isinstance(student, collomatique.Student) for student in placements)
assert all(isinstance(group, int) for group in placements.values())
assert colloscope.group_list(filled.id) == placements

placement_items = sorted(
    (student.surname, group) for student, group in placements.items()
)

# Reading the mapping is reading the document; writing it is TypeError.
harry = next(student for student in doc.students if student.surname == "Potter")
assert placements[harry] == 0
try:
    placements[harry] = 0
except TypeError:
    pass
else:
    raise AssertionError("the placements mapping refuses assignment")
try:
    del placements[harry]
except TypeError:
    pass
else:
    raise AssertionError("the placements mapping refuses deletion")

# A group list with no placements stored answers `None`, not an empty mapping.
assert colloscope.group_list(unfilled) is None

# The stored rows, as (GroupList, mapping) pairs, in key order — the same
# read-only shape the single lookup hands out.
rows = list(colloscope.group_lists())
assert len(rows) > 0
assert all(
    isinstance(gl, collomatique.GroupList) and gl in doc.group_lists
    for gl, _placements in rows
)
assert all(type(placements).__name__ == "mappingproxy" for _gl, placements in rows)
list_order = list(doc.group_lists)
group_list_rows = [
    (
        list_order.index(gl),
        sorted((student.surname, group) for student, group in placements.items()),
    )
    for gl, placements in rows
]

# The example has no interrogations, and a fresh document has no group list
# placements either.
assert list(other.colloscope.interrogations()) == []
assert len(list(other.colloscope.group_lists())) == len(other.group_lists)
assert other.colloscope.interrogation(list(other.slots)[0], list(other.weeks)[0]) is None
empty_doc = collomatique.new_document()
assert list(empty_doc.colloscope.interrogations()) == []
assert list(empty_doc.colloscope.group_lists()) == []

# A reference that belongs to another document is stale, whatever its id says.
# The refusal must say « somebody else's » rather than « missing », because
# nothing is missing here.
other_slot = list(other.slots)[0]
other_week = list(other.weeks)[0]
other_group_list = list(other.group_lists)[0]
for call in (
    lambda: colloscope.interrogation(other_slot, first_week),
    lambda: colloscope.interrogation(first_slot, other_week),
    lambda: colloscope.group_list(other_group_list),
):
    try:
        call()
    except collomatique.StaleHandleError as error:
        assert "another document" in str(error)
        assert "is not in this document" not in str(error)
    else:
        raise AssertionError("an argument of another document must raise")

# A position that is not a reference at all was never a question about this
# document.
for bad in (3, "Maths"):
    try:
        colloscope.interrogation(bad, first_week)
    except TypeError:
        pass
    else:
        raise AssertionError("a slot argument takes a Slot or a SlotId")
    try:
        colloscope.interrogation(first_slot, bad)
    except TypeError:
        pass
    else:
        raise AssertionError("a week argument takes a Week or a WeekId")
for bad in (3, "Maths"):
    try:
        colloscope.group_list(bad)
    except TypeError:
        pass
    else:
        raise AssertionError("a group list argument takes a GroupList or a GroupListId")
