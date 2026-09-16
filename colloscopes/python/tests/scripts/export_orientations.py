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
export_config = doc.export_config
assert export_config.colloscope_config.to_data().slot_orientations == {}
assert export_config.orientation_for(single_a) == HORIZONTAL
assert export_config.orientation_for(multi_a.id) == VERTICAL

# Two slots forced against their defaults, one by handle and one by id.
config = export_config.colloscope_config.to_data()
config.slot_orientations = {single_a: VERTICAL, multi_a.id: HORIZONTAL}
assert export_config.set_colloscope_config(config).warnings == []

read = export_config.colloscope_config.to_data().slot_orientations
assert read == {single_a.id: VERTICAL, multi_a.id: HORIZONTAL}
assert all(isinstance(key, collomatique.SlotId) for key in read)
assert export_config.to_data().colloscope_config.slot_orientations == read
assert export_config.orientation_for(single_a) == VERTICAL
assert export_config.orientation_for(multi_a) == HORIZONTAL
assert export_config.orientation_for(single_b) == HORIZONTAL

# The map is the whole of the forced rows: a slot left out goes back to its
# default.
config.slot_orientations = {single_a: VERTICAL}
assert export_config.set_colloscope_config(config).warnings == []
assert export_config.colloscope_config.to_data().slot_orientations == {
    single_a.id: VERTICAL
}
assert export_config.orientation_for(multi_a) == VERTICAL

# This is what rust reads back off the disk.
doc.save(target)

# One call is one undo slot, however many rows it changed.
doc.undo()
assert export_config.colloscope_config.to_data().slot_orientations == read
doc.undo()
assert export_config.colloscope_config.to_data().slot_orientations == {}

# A slot the document no longer holds is refused as an argument, before any
# write, and so is asking for its orientation.
doc.slots.remove(single_b)
config.slot_orientations = {single_b.id: VERTICAL}
try:
    export_config.set_colloscope_config(config)
except collomatique.StaleHandleError:
    pass
else:
    raise AssertionError("a dead slot key must be refused")
try:
    export_config.orientation_for(single_b)
except collomatique.StaleHandleError:
    pass
else:
    raise AssertionError("a dead slot must be refused")

# A value that is not a TextOrientation, for rust to extract and read the
# message.
not_an_orientation = collomatique.ExportColloscopeConfigData(
    slot_orientations={single_a: "vertical"}
)
