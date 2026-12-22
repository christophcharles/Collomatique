import dataclasses

import collomatique

# `source` is a throwaway copy of a document holding two group lists side by
# side, one with unnamed groups and one with named groups.
doc = collomatique.load(source)

group_list_list = list(doc.group_lists)
assert len(group_list_list) == 2

# What a handle hands back detached, in the collection's order, which is the
# order rust compares them in.
gl_values = [gl.to_data() for gl in group_list_list]
assert all(isinstance(d, collomatique.GroupListData) for d in gl_values)

# The fields as python sees them, so that a conversion wrong in both
# directions at once — the name and a group name swapped, say — cannot pass
# rust's round-trip comparison by cancelling itself out.
gl_names = [d.name for d in gl_values]
gl_ranges = [d.students_per_group for d in gl_values]
group_names_lists = [d.group_names for d in gl_values]

# A fresh object every call. Two of them are equal and share nothing, so
# writing to one is invisible to the other and to the document.
first = group_list_list[0]
again = first.to_data()
assert again == gl_values[0]
assert again is not gl_values[0]
again.group_names.append("Héphaïstos")
assert gl_values[0].group_names != again.group_names

# A value is dumb: no `__post_init__`, no property setters, nothing refused at
# birth. All of these are answered for when the value is used, not here.
scratch = collomatique.GroupListData(name=3)
scratch.students_per_group = "beaucoup"

# And a value has no identity: an id names a place in a document, and a value
# has none. Updating an existing group list will pass the id as the method's
# argument.
assert not hasattr(gl_values[0], "id")

# The field order of each class, which is what a positional call depends on:
# required first, then the defaulted ones in the order the handle shows them.
assert [f.name for f in dataclasses.fields(collomatique.GroupListData)] == [
    "name",
    "students_per_group",
    "group_names",
]

# The class is the module's, not a private submodule's, whichever door a
# script comes in through.
from collomatique._data import GroupListData as _same_class  # noqa: E402

assert _same_class is collomatique.GroupListData
assert collomatique.GroupListData.__module__ == "collomatique"

# All the model's own defaults, at once: `clm.GroupListData()` is what the
# application creates when a user adds a group list.
bare = collomatique.GroupListData()
assert bare.name == "Liste"
assert bare.students_per_group == (2, 3)
assert bare.group_names == [None] * 16

# Built by hand, matching the fixture's named list.
by_hand = collomatique.GroupListData(
    "Maisons",
    students_per_group=(2, 3),
    group_names=["Aurore", None, "Serdaigle"],
)

# The values the boundary must refuse. They are built without complaint — that
# is the point — and rust extracts each one and reads the message.
not_a_name = collomatique.GroupListData(name=3)
not_a_range = collomatique.GroupListData(students_per_group=(5, 2))
not_a_names_list = collomatique.GroupListData(group_names=3)
not_an_entry = collomatique.GroupListData(group_names=["Aurore", ""])
