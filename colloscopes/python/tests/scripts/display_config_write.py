import collomatique

# `source` is a synthetic display-config fixture; `target` is where the script
# saves the rewritten document for Rust to reload; `labels` are the expected
# French undo labels for:
#   [update_palette, set_week_color, clear_week_color,
#    set_slot_orientation, clear_slot_orientation, update_display_config]
doc = collomatique.load(source)
dc = doc.display_config
palette_view = dc.palette

opened = dc.to_data()
weeks = list(doc.weeks)
slots = list(doc.slots)
w0, w1, w2, w3, w4 = weeks[0], weeks[1], weeks[2], weeks[3], weeks[4]
s0, s1, s2, s3 = slots[0], slots[1], slots[2], slots[3]

# 1. `set_palette`
new_palette = collomatique.DisplayPaletteData(
    background_color=collomatique.Color(240, 242, 244),
    stripes_color_enabled=False,
    stripes_color=collomatique.Color(210, 212, 214),
    no_interrogation_color=collomatique.Color(100, 101, 102),
    annotation_color_enabled=False,
    annotation_color=collomatique.Color(250, 240, 10),
    incompat_violation_color_enabled=False,
    incompat_violation_color=collomatique.Color(200, 50, 40),
)
res = dc.set_palette(new_palette)
assert isinstance(res, collomatique.OpResult)
assert not isinstance(res, collomatique.AddResult)
assert not hasattr(res, "created")
assert res.warnings == []
assert palette_view.to_data() == new_palette
assert doc.undo_name == labels[0]

# 2. `set_week_color` (set then clear)
c_new = collomatique.Color(77, 88, 99)
assert dc.set_week_color(w0, c_new).warnings == []
assert dc.forced_week_color(w0) == c_new
assert dc.color_for(w0) == c_new
assert doc.undo_name == labels[1]

assert dc.set_week_color(w0.id, None).warnings == []
assert dc.forced_week_color(w0) is None
assert doc.undo_name == labels[2]

# 3. `set_slot_orientation` (set then clear)
assert dc.set_slot_orientation(s0, collomatique.TextOrientation.VERTICAL).warnings == []
assert dc.forced_slot_orientation(s0) == collomatique.TextOrientation.VERTICAL
assert dc.orientation_for(s0) == collomatique.TextOrientation.VERTICAL
assert doc.undo_name == labels[3]

assert dc.set_slot_orientation(s0.id, None).warnings == []
assert dc.forced_slot_orientation(s0) is None
assert dc.orientation_for(s0) == collomatique.TextOrientation.HORIZONTAL
assert doc.undo_name == labels[4]

# 4. `set` (wholesale update in one undo slot)
whole = collomatique.DisplayConfigData(
    palette=new_palette,
    week_colors={w1: collomatique.Color(11, 22, 33), w4.id: collomatique.Color(44, 55, 66)},
    slot_orientations={s2: collomatique.TextOrientation.HORIZONTAL},
)
assert dc.set(whole).warnings == []
assert dc.to_data() == collomatique.DisplayConfigData(
    palette=new_palette,
    week_colors={w1.id: collomatique.Color(11, 22, 33), w4.id: collomatique.Color(44, 55, 66)},
    slot_orientations={s2.id: collomatique.TextOrientation.HORIZONTAL},
)
assert doc.undo_name == labels[5]

# Save for Rust to verify round-trip on disk.
doc.save(target)

# 5. Cascade warnings when deleting a week with a forced color or a slot with a
#    forced orientation, plus undo restoration.
period = w4.period
shrink_res = doc.periods.set_week_count(period, len(period.weeks) - 1)
clear_week_warnings = [w for w in shrink_res.warnings if w.kind == "ClearWeekColor"]
assert len(clear_week_warnings) == 1
assert w4 not in dc.week_colors
doc.undo()
assert dc.forced_week_color(w4) == collomatique.Color(44, 55, 66)

remove_slot_res = doc.slots.remove(s2)
clear_slot_warnings = [
    w for w in remove_slot_res.warnings if w.kind == "ClearSlotOrientation"
]
assert len(clear_slot_warnings) == 1
assert s2 not in dc.slot_orientations
doc.undo()
assert dc.forced_slot_orientation(s2) == collomatique.TextOrientation.HORIZONTAL

# 6. Refusals leave state untouched and take no undo slot.
snapshot_before_refusals = dc.to_data()
for call in (
    lambda: dc.set_palette(collomatique.DisplayPaletteData(background_color="blanc")),
    lambda: dc.set_week_color(w0, "rouge"),
    lambda: dc.set_slot_orientation(s0, "vertical"),
    lambda: dc.set(3),
):
    try:
        call()
    except TypeError:
        pass
    else:
        raise AssertionError("invalid type must raise TypeError")

assert dc.to_data() == snapshot_before_refusals
assert doc.undo_name == labels[5]

# 7. Undo all 6 writes back to the initial state, then redo one step.
for label in reversed(labels):
    assert doc.undo_name == label
    doc.undo()

assert doc.can_undo is False
assert dc.to_data() == opened

doc.redo()
assert palette_view.to_data() == new_palette
