import collomatique

# `source` is a document written by the test: one group list without placements
# and one with placements and named groups, side by side. The example has only
# unnamed groups, so the stored-name half of group_name and an unplaced list
# need a document of their own.
doc = collomatique.load(source)

group_lists = doc.group_lists
assert len(group_lists) == 2
assert repr(group_lists) == "<collomatique.GroupLists count=2>"

by_name = {group_list.name: group_list for group_list in group_lists}
unplaced = by_name["Automatique"]
placed = by_name["Maisons"]

# The unplaced list has no placements row on the colloscope.
assert doc.colloscope.group_list(unplaced) is None
assert unplaced.concerned_students == frozenset()

# The placed list has placements on doc.colloscope.
placements = doc.colloscope.group_list(placed)
assert placements is not None
assert all(isinstance(student, collomatique.Student) for student in placements)
assert placed.concerned_students == frozenset()
placed_members = [[] for _ in range(placed.group_count)]
for student, group_idx in placements.items():
    placed_members[group_idx].append(student.surname)
placed_members = [sorted(bucket) for bucket in placed_members]

# group_name reads the stored name where there is one, and falls back to the
# application's « Groupe N » only for an unnamed group — here the middle one,
# so the fallback is « Groupe 2 ».
assert any(name is None for name in placed.group_names)
assert any(name is not None for name in placed.group_names)
shown_names = [placed.group_name(i) for i in range(placed.group_count)]
assert "Groupe 2" in shown_names
assert any("Groupe" not in name for name in shown_names)

# Both lists read their own shape: a named list, a range, a count.
unplaced_name = unplaced.name
unplaced_students_per_group = unplaced.students_per_group
unplaced_group_count = unplaced.group_count
placed_name = placed.name
placed_students_per_group = placed.students_per_group
placed_group_count = placed.group_count

# The associations reach both lists.
rows = list(group_lists.associations())
row_count = len(rows)
assert any(group_list == unplaced for _period, _subject, group_list in rows)
assert any(group_list == placed for _period, _subject, group_list in rows)
