import dataclasses

import collomatique

doc = collomatique.load(source)
other = collomatique.load(other_source)

dc = doc.display_config
tree = dc.to_data()
assert isinstance(tree, collomatique.DisplayConfigData)
assert isinstance(tree.palette, collomatique.DisplayPaletteData)
assert type(tree.week_colors).__name__ == "dict"
assert type(tree.slot_orientations).__name__ == "dict"
assert all(
    isinstance(k, collomatique.WeekId) and isinstance(v, collomatique.Color)
    for k, v in tree.week_colors.items()
)
assert all(
    isinstance(k, collomatique.SlotId) and isinstance(v, collomatique.TextOrientation)
    for k, v in tree.slot_orientations.items()
)

palette_value = dc.palette.to_data()
assert isinstance(palette_value, collomatique.DisplayPaletteData)
assert palette_value == tree.palette

# Fresh objects every call, detached and mutable without affecting doc.
fresh = dc.to_data()
assert fresh == tree
assert fresh is not tree
assert fresh.palette is not tree.palette
assert fresh.week_colors is not tree.week_colors
assert fresh.slot_orientations is not tree.slot_orientations

mutated = dc.to_data()
mutated.palette.stripes_color = collomatique.Color(9, 9, 9)
assert dc.palette.stripes_color != mutated.palette.stripes_color

assert not hasattr(tree, "id")

# Field orders and module provenance.
assert [f.name for f in dataclasses.fields(collomatique.DisplayPaletteData)] == [
    "background_color",
    "stripes_color_enabled",
    "stripes_color",
    "no_interrogation_color",
    "annotation_color_enabled",
    "annotation_color",
    "incompat_violation_color_enabled",
    "incompat_violation_color",
]
assert [f.name for f in dataclasses.fields(collomatique.DisplayConfigData)] == [
    "palette",
    "week_colors",
    "slot_orientations",
]

from collomatique._data import DisplayConfigData as _same_dc  # noqa: E402
from collomatique._data import DisplayPaletteData as _same_dp  # noqa: E402

assert _same_dc is collomatique.DisplayConfigData
assert _same_dp is collomatique.DisplayPaletteData
assert collomatique.DisplayConfigData.__module__ == "collomatique"
assert collomatique.DisplayPaletteData.__module__ == "collomatique"

# Defaults match the model's defaults (checked on the Rust side too).
defaults_palette = collomatique.DisplayPaletteData()
defaults_config = collomatique.DisplayConfigData()
assert defaults_config.palette == defaults_palette
assert defaults_config.week_colors == {}
assert defaults_config.slot_orientations == {}

# Handle-keyed and id-keyed spellings do not compare equal as dicts, but
# extract to the same model contents.
w0 = next(iter(doc.weeks))
s0 = next(iter(doc.slots))
by_handles = collomatique.DisplayConfigData(
    week_colors={w0: collomatique.Color(10, 20, 30)},
    slot_orientations={s0: collomatique.TextOrientation.VERTICAL},
)
by_ids = collomatique.DisplayConfigData(
    week_colors={w0.id: collomatique.Color(10, 20, 30)},
    slot_orientations={s0.id: collomatique.TextOrientation.VERTICAL},
)
assert by_handles != by_ids

# Dumb values refused on extraction, checked on the Rust side.
bad_palette_color = collomatique.DisplayPaletteData(background_color="blanc")
bad_palette_flag = collomatique.DisplayPaletteData(incompat_violation_color_enabled="oui")
bad_nested_color = collomatique.DisplayConfigData(
    palette=collomatique.DisplayPaletteData(annotation_color="jaune")
)
bad_week_map = collomatique.DisplayConfigData(week_colors=[w0])
bad_week_color = collomatique.DisplayConfigData(week_colors={w0: "rouge"})
doubled_week = collomatique.DisplayConfigData(
    week_colors={
        w0: collomatique.Color(1, 2, 3),
        w0.id: collomatique.Color(4, 5, 6),
    }
)
bad_slot_orientation = collomatique.DisplayConfigData(slot_orientations={s0: "vertical"})
doubled_slot = collomatique.DisplayConfigData(
    slot_orientations={
        s0: collomatique.TextOrientation.VERTICAL,
        s0.id: collomatique.TextOrientation.HORIZONTAL,
    }
)
foreign_week = collomatique.DisplayConfigData(
    week_colors={next(iter(other.weeks)): collomatique.Color(1, 2, 3)}
)
