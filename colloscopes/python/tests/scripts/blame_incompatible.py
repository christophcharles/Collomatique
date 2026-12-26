import collomatique

# `source` is the filled synthetic colloscope: a document written by the test,
# with cells on several (slot, week) pairs, an inactive week, and placements
# for one group list. `model.blame` runs in memory without an engine and refuses
# incompatible colloscopes or ill-typed arguments at the boundary.
doc = collomatique.load(source)
model = doc.build_colloscope_model(collomatique.ColloscopeSolveConfig())

intact = doc.colloscope.to_data()
assert intact.group_lists, "the fixture places students"
assert intact.interrogations, "the fixture holds cells"

# ------------------------------------------------- a colloscope of another shape

# A group number past the last group of the list it is placed in: the value
# crosses the boundary — the group numbers are plain ints, and nothing at the
# boundary knows how many groups a list has — and the model refuses it.
group_list, placements = next(iter(intact.group_lists.items()))
student = next(iter(placements))

broken = doc.colloscope.to_data()
broken.group_lists[group_list][student] = 99

try:
    model.blame(broken)
except ValueError as e:
    out_of_range = str(e)
else:
    raise AssertionError("a group number the model has no group for must be refused")

# A valid group number that disagrees with a fixed group list in the model:
# the default ColloscopeSolveConfig fixes all group lists, so moving a placed
# student to another valid group is refused.
mismatched = doc.colloscope.to_data()
group_count = doc.group_lists[group_list].group_count
mismatched.group_lists[group_list][student] = (
    mismatched.group_lists[group_list][student] + 1
) % group_count

try:
    model.blame(mismatched)
except ValueError as e:
    fixed_mismatch = str(e)
else:
    raise AssertionError("a colloscope disagreeing with a fixed group list must be refused")

# An interrogation placed on a week that runs no interrogations: the cell is
# impossible for this model and must be refused.
off_week = next(week for week in doc.weeks if not week.interrogations)
first_slot, _ = next(iter(intact.interrogations))
on_off_week = doc.colloscope.to_data()
on_off_week.interrogations[(first_slot, off_week.id)] = {0}

try:
    model.blame(on_off_week)
except ValueError as e:
    impossible_cell = str(e)
else:
    raise AssertionError("an interrogation on a week without colles must be refused")

# ------------------------------------------------------------ what a key may be

# The model is detached: it holds a snapshot of the parameters and no document,
# so there is nothing here to check a handle against. Ids are what `to_data()`
# hands back, and ids are what a blame reads.
handle_keyed = doc.colloscope.to_data()
cell, groups = next(iter(handle_keyed.interrogations.items()))
slot, week = cell
del handle_keyed.interrogations[cell]
handle_keyed.interrogations[(doc.slots[slot], week)] = groups

try:
    model.blame(handle_keyed)
except TypeError as e:
    handle_refused = str(e)
else:
    raise AssertionError("a detached colloscope names entities by id alone")

# ------------------------------------------------------------- what is refused

# Not a colloscope at all, refused where every other value is — at the
# boundary, by the field it does not have.
try:
    model.blame(3)
except TypeError as e:
    not_a_colloscope = str(e)
else:
    raise AssertionError("blame takes a ColloscopeData")

# The colloscope is required: there is no second meaning for its absence.
try:
    model.blame()
except TypeError:
    pass
else:
    raise AssertionError("blame takes a colloscope")

# `blame` runs in memory and takes only the colloscope: extra positional
# arguments and the former `engine=` / `on_log=` keywords are all refused.
try:
    model.blame(intact, None)
except TypeError:
    pass
else:
    raise AssertionError("blame takes a single argument")

try:
    model.blame(intact, engine=None)
except TypeError:
    pass
else:
    raise AssertionError("blame does not accept engine=")

try:
    model.blame(intact, on_log=None)
except TypeError:
    pass
else:
    raise AssertionError("blame does not accept on_log=")

# ---------------------------------------------------------------- and the rest

# A blame reads; it writes nothing, to a document this model is not attached to
# anyway.
assert doc.can_undo is False
assert doc.can_redo is False

# A violation is something a blame hands back, not something a script writes.
try:
    collomatique.ConstraintViolation()
except TypeError:
    pass
else:
    raise AssertionError("ConstraintViolation has no constructor")
