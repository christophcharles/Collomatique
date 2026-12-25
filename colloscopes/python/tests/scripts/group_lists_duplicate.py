import collomatique

# `source` is a throwaway copy of a real colloscope, `target` is where the
# script saves the document for rust to verify persistence, and
# `duplicate_list_label` is `GroupListsUpdateOp::DuplicateGroupList(...).get_desc()`.
doc = collomatique.load(source)
group_lists = doc.group_lists

before = len(group_lists)
rows_before = list(group_lists.associations())

# Pick a group list from the example that has both associations and colloscope
# placements.
source_list = next(
    gl
    for gl in group_lists
    if doc.colloscope.group_list(gl) is not None
    and any(bound == gl for _p, _s, bound in rows_before)
)
source_name = source_list.name
source_range = source_list.students_per_group
source_group_names = source_list.group_names
source_placements = dict(doc.colloscope.group_list(source_list))
assert source_placements

# 1. Explicit name: returns AddResult, copies parameters and placements, does
#    NOT copy subject associations, and records one undo slot.
result = group_lists.duplicate(source_list, "Nouveau nom")
assert isinstance(result, collomatique.AddResult)
assert isinstance(result, collomatique.OpResult)
assert result.warnings == []

copy = result.created
assert isinstance(copy, collomatique.GroupList)
assert isinstance(copy.id, collomatique.GroupListId)
assert copy != source_list
assert copy.id != source_list.id
assert copy in group_lists
assert group_lists[copy.id] == copy
assert len(group_lists) == before + 1

assert copy.name == "Nouveau nom"
assert copy.students_per_group == source_range
assert copy.group_count == len(source_group_names)
assert copy.group_names == source_group_names
assert dict(doc.colloscope.group_list(copy)) == source_placements

# Associations stay on the source list only.
assert list(group_lists.associations()) == rows_before
assert copy.concerned_students == frozenset()

# Source list is untouched.
assert source_list.name == source_name
assert dict(doc.colloscope.group_list(source_list)) == source_placements

# Undoable in one step with the exact op description, and redoable.
assert doc.undo_name == duplicate_list_label
doc.undo()
assert doc.redo_name == duplicate_list_label
assert copy not in group_lists
assert len(group_lists) == before
assert list(group_lists.associations()) == rows_before
try:
    copy.name
except collomatique.StaleHandleError:
    pass
else:
    raise AssertionError("undone duplicate handle must be stale")

doc.redo()
assert copy in group_lists
assert copy.name == "Nouveau nom"
assert dict(doc.colloscope.group_list(copy)) == source_placements
assert list(group_lists.associations()) == rows_before

# Persist to disk for rust to verify the duplicated list and its placements.
doc.save(target)

# Keyword argument `name=` works the same way, and duplicating by id works too.
kw_result = group_lists.duplicate(source_list.id, name="Copie par id")
assert isinstance(kw_result, collomatique.AddResult)
assert kw_result.warnings == []
kw_copy = kw_result.created
assert kw_copy.name == "Copie par id"
assert kw_copy.students_per_group == source_range
assert kw_copy.group_names == source_group_names
assert dict(doc.colloscope.group_list(kw_copy)) == source_placements
assert doc.undo_name == duplicate_list_label
doc.undo()
assert kw_copy not in group_lists

# 2. `name=None` (omitted or explicit): auto-disambiguates using the ops helper.
auto_first = group_lists.duplicate(source_list)
assert isinstance(auto_first, collomatique.AddResult)
assert auto_first.warnings == []
first_copy = auto_first.created
assert first_copy.name == f"{source_name} (2)"
assert first_copy.students_per_group == source_range
assert first_copy.group_names == source_group_names
assert dict(doc.colloscope.group_list(first_copy)) == source_placements
assert list(group_lists.associations()) == rows_before
assert doc.undo_name == duplicate_list_label

auto_second = group_lists.duplicate(source_list, None)
assert isinstance(auto_second, collomatique.AddResult)
assert auto_second.warnings == []
second_copy = auto_second.created
assert second_copy.name == f"{source_name} (3)"
assert dict(doc.colloscope.group_list(second_copy)) == source_placements

# Duplicating a copy that already carries a numeric suffix strips it and picks
# the next free number rather than stacking "(2) (2)".
auto_from_copy = group_lists.duplicate(first_copy)
assert auto_from_copy.created.name == f"{source_name} (4)"

# 3. Duplicating a list with no placements works cleanly and creates no
#    placement row in the colloscope.
empty_list = group_lists.add(
    collomatique.GroupListData(
        "Sans placements",
        students_per_group=(1, 4),
        group_names=["Alpha", None, "Gamma"],
    )
).created
assert doc.colloscope.group_list(empty_list) is None

empty_dup_result = group_lists.duplicate(empty_list)
assert isinstance(empty_dup_result, collomatique.AddResult)
assert empty_dup_result.warnings == []
empty_dup = empty_dup_result.created
assert empty_dup.name == "Sans placements (2)"
assert empty_dup.students_per_group == (1, 4)
assert empty_dup.group_names == ("Alpha", None, "Gamma")
assert doc.colloscope.group_list(empty_dup) is None
assert empty_dup.concerned_students == frozenset()
assert doc.undo_name == duplicate_list_label

# 4. Error handling: stale handle, stale id, foreign doc handle, wrong types.
group_lists.remove(empty_dup)
for call in (
    lambda: group_lists.duplicate(empty_dup),
    lambda: group_lists.duplicate(empty_dup.id),
    lambda: group_lists.duplicate(empty_dup, "Autre nom"),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("duplicating a removed group list must raise StaleHandleError")

other = collomatique.load(source)
foreign_list = list(other.group_lists)[0]
for call in (
    lambda: group_lists.duplicate(foreign_list),
    lambda: group_lists.duplicate(foreign_list, "Etranger"),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("duplicating a foreign group list must raise StaleHandleError")

for call in (
    lambda: group_lists.duplicate(3),
    lambda: group_lists.duplicate("not a handle"),
    lambda: group_lists.duplicate(list(doc.periods)[0]),
    lambda: group_lists.duplicate(source_list, 123),
):
    try:
        call()
    except TypeError:
        pass
    else:
        raise AssertionError("invalid duplicate arguments must raise TypeError")
