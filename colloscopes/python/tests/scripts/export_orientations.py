import collomatique

# `source` is a throwaway copy of a real colloscope, whose subjects allow one
# group per colle or several; `target` is where the script saves, for rust to
# read back.
doc = collomatique.load(source)

VERTICAL = collomatique.TextOrientation.VERTICAL
HORIZONTAL = collomatique.TextOrientation.HORIZONTAL

assert repr(VERTICAL) == "TextOrientation.VERTICAL"
assert repr(HORIZONTAL) == "TextOrientation.HORIZONTAL"
assert str(VERTICAL) == "Vertical"
assert str(HORIZONTAL) == "Horizontal"
assert VERTICAL != HORIZONTAL
assert collomatique.TextOrientation.VERTICAL is VERTICAL


def several_groups(slot):
    return slot.subject.interrogation.groups_per_interrogation[1] > 1


single = [slot for slot in doc.slots if not several_groups(slot)]
multi = [slot for slot in doc.slots if several_groups(slot)]
assert len(single) >= 2 and len(multi) >= 1
single_a, single_b = single[0], single[1]
multi_a = multi[0]

# Nothing is forced yet, so every slot follows its subject's default.
display_config = doc.display_config
assert display_config.to_data().slot_orientations == {}
assert len(display_config.slot_orientations) == 0
assert display_config.forced_slot_orientation(single_a) is None
assert display_config.orientation_for(single_a) == HORIZONTAL
assert display_config.orientation_for(multi_a.id) == VERTICAL

# Two slots forced against their defaults, one by handle and one by id.
config = display_config.to_data()
config.slot_orientations = {single_a: VERTICAL, multi_a.id: HORIZONTAL}
assert display_config.set(config).warnings == []

read = display_config.to_data().slot_orientations
assert read == {single_a.id: VERTICAL, multi_a.id: HORIZONTAL}
assert all(isinstance(key, collomatique.SlotId) for key in read)
assert dict(display_config.slot_orientations) == {
    single_a: VERTICAL,
    multi_a: HORIZONTAL,
}
assert display_config.forced_slot_orientation(single_a) == VERTICAL
assert display_config.forced_slot_orientation(multi_a.id) == HORIZONTAL
assert display_config.forced_slot_orientation(single_b) is None
assert display_config.orientation_for(single_a) == VERTICAL
assert display_config.orientation_for(multi_a) == HORIZONTAL
assert display_config.orientation_for(single_b) == HORIZONTAL

# The map is the whole of the forced rows: a slot left out goes back to its
# default.
config.slot_orientations = {single_a: VERTICAL}
assert display_config.set(config).warnings == []
assert display_config.to_data().slot_orientations == {single_a.id: VERTICAL}
assert display_config.forced_slot_orientation(multi_a) is None
assert display_config.orientation_for(multi_a) == VERTICAL

# This is what rust reads back off the disk.
doc.save(target)

# One call is one undo slot, however many rows it changed.
doc.undo()
assert display_config.to_data().slot_orientations == read
doc.undo()
assert display_config.to_data().slot_orientations == {}

# A slot the document no longer holds is refused as an argument, before any
# write, and so is asking for its orientation.
doc.slots.remove(single_b)
config.slot_orientations = {single_b.id: VERTICAL}
try:
    display_config.set(config)
except collomatique.StaleHandleError:
    pass
else:
    raise AssertionError("a dead slot key must be refused")
try:
    display_config.orientation_for(single_b)
except collomatique.StaleHandleError:
    pass
else:
    raise AssertionError("a dead slot must be refused")

# A value that is not a TextOrientation, for rust to extract and read the
# message.
not_an_orientation = collomatique.DisplayConfigData(
    slot_orientations={single_a: "vertical"}
)
