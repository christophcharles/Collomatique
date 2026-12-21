import collomatique

# `source` is a synthetic document with a non-default display palette, weeks
# exercising every branch of `color_for` priority, and slots exercising both
# subject kinds and forced orientations. `other_source` is another document for
# foreign-handle checks.
doc = collomatique.load(source)
other = collomatique.load(other_source)

dc = doc.display_config
assert isinstance(dc, collomatique.DisplayConfig)
assert repr(dc) == "<collomatique.DisplayConfig>"

palette = dc.palette
assert isinstance(palette, collomatique.DisplayPalette)
assert repr(palette) == "<collomatique.DisplayPalette>"
assert palette == dc.palette
assert hash(palette) == hash(dc.palette)
assert palette != other.display_config.palette
assert palette != 3

palette_reading = (
    (palette.background_color.red, palette.background_color.green, palette.background_color.blue),
    palette.stripes_color_enabled,
    (palette.stripes_color.red, palette.stripes_color.green, palette.stripes_color.blue),
    (
        palette.no_interrogation_color.red,
        palette.no_interrogation_color.green,
        palette.no_interrogation_color.blue,
    ),
    palette.annotation_color_enabled,
    (palette.annotation_color.red, palette.annotation_color.green, palette.annotation_color.blue),
    palette.incompat_violation_color_enabled,
    (
        palette.incompat_violation_color.red,
        palette.incompat_violation_color.green,
        palette.incompat_violation_color.blue,
    ),
)

# Color value checks (0-255 per channel).
for bad in (256, -1):
    try:
        collomatique.Color(bad, 0, 0)
    except ValueError:
        pass
    else:
        raise AssertionError("a channel of a Color is 0-255")

# `week_colors` and `slot_orientations` are read-only `MappingProxyType` views
# keyed by live handles.
week_colors = dc.week_colors
assert type(week_colors).__name__ == "mappingproxy"
assert all(
    isinstance(w, collomatique.Week) and isinstance(c, collomatique.Color)
    for w, c in week_colors.items()
)
try:
    week_colors[next(iter(doc.weeks))] = collomatique.Color(1, 2, 3)
except TypeError:
    pass
else:
    raise AssertionError("week_colors mapping must be read-only")

slot_orientations = dc.slot_orientations
assert type(slot_orientations).__name__ == "mappingproxy"
assert all(
    isinstance(s, collomatique.Slot) and isinstance(o, collomatique.TextOrientation)
    for s, o in slot_orientations.items()
)
try:
    slot_orientations[next(iter(doc.slots))] = collomatique.TextOrientation.VERTICAL
except TypeError:
    pass
else:
    raise AssertionError("slot_orientations mapping must be read-only")

# Weeks in order from the fixture:
#   w0: active, plain, no forced color -> color_for == None
#   w1: active, annotated, no forced color -> annotation_color (if enabled)
#   w2: inactive, annotated, no forced color -> no_interrogation_color (beats annotation)
#   w3: inactive, annotated, forced color -> forced color (beats everything)
#   w4: active, plain, forced color -> forced color
weeks = list(doc.weeks)
w0, w1, w2, w3, w4 = weeks[0], weeks[1], weeks[2], weeks[3], weeks[4]

assert dc.forced_week_color(w0) is None
assert dc.forced_week_color(w1.id) is None
assert dc.forced_week_color(w2) is None
assert dc.forced_week_color(w3) == week_colors[w3]
assert dc.forced_week_color(w4.id) == week_colors[w4]

# Full `color_for` priority when `annotation_color_enabled` is True.
assert palette.annotation_color_enabled is True
assert dc.color_for(w0) is None
assert dc.color_for(w1) == palette.annotation_color
assert dc.color_for(w1.id) == palette.annotation_color
assert dc.color_for(w2) == palette.no_interrogation_color
assert dc.color_for(w3) == week_colors[w3]
assert dc.color_for(w4) == week_colors[w4]

# Turning `annotation_color_enabled` off makes w1 resolve to None while keeping
# w2 (no_interrogation_color) and w3/w4 (forced) unchanged.
p_off = palette.to_data()
p_off.annotation_color_enabled = False
dc.set_palette(p_off)
assert dc.color_for(w0) is None
assert dc.color_for(w1) is None
assert dc.color_for(w2) == palette.no_interrogation_color
assert dc.color_for(w3) == week_colors[w3]
assert dc.color_for(w4) == week_colors[w4]
doc.undo()

# Slots from the fixture:
#   s0: single-group subject, unforced -> HORIZONTAL
#   s1: single-group subject, forced VERTICAL -> VERTICAL
#   s2: multi-group subject, unforced -> VERTICAL
#   s3: multi-group subject, forced HORIZONTAL -> HORIZONTAL
slots = list(doc.slots)
s0, s1, s2, s3 = slots[0], slots[1], slots[2], slots[3]

assert dc.forced_slot_orientation(s0) is None
assert dc.forced_slot_orientation(s1) == collomatique.TextOrientation.VERTICAL
assert dc.forced_slot_orientation(s2.id) is None
assert dc.forced_slot_orientation(s3.id) == collomatique.TextOrientation.HORIZONTAL

assert dc.orientation_for(s0) == collomatique.TextOrientation.HORIZONTAL
assert dc.orientation_for(s1.id) == collomatique.TextOrientation.VERTICAL
assert dc.orientation_for(s2) == collomatique.TextOrientation.VERTICAL
assert dc.orientation_for(s3.id) == collomatique.TextOrientation.HORIZONTAL

# Foreign handles raise `StaleHandleError`.
other_week = next(iter(other.weeks))
other_slot = next(iter(other.slots))
for call in (
    lambda: dc.color_for(other_week),
    lambda: dc.forced_week_color(other_week),
    lambda: dc.orientation_for(other_slot),
    lambda: dc.forced_slot_orientation(other_slot),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("foreign handle must raise StaleHandleError")
