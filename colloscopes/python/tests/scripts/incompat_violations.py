import xml.etree.ElementTree as ET
import zipfile

import collomatique

# `source` is a synthetic document exercising saturated, below-threshold,
# at-threshold, per-period overridden (`HARD`, `SOFT`, `NOT_ENFORCED`), clean,
# empty, and inactive cells. `other_source` is another document for foreign
# handle checks, and `xlsx_dir` is a temp directory for XLSX export checks.
doc = collomatique.load(source)
other = collomatique.load(other_source)

weeks = list(doc.weeks)
w1, w2, w3, w4 = weeks[0], weeks[1], weeks[2], weeks[3]
slots = list(doc.slots)
mon, tue, wed = slots[0], slots[1], slots[2]
students = list(doc.students)
alice, bob = students[0], students[1]
incompats = list(doc.incompats)
inc_sat, inc_thresh = incompats[0], incompats[1]

level_names = {
    collomatique.IncompatLevel.HARD: "hard",
    collomatique.IncompatLevel.SOFT: "soft",
    collomatique.IncompatLevel.NOT_ENFORCED: "not_enforced",
}
student_idx = {s: i for i, s in enumerate(students)}
incompat_idx = {inc: i for i, inc in enumerate(incompats)}

# ---------------------------------------------------- Per-cell violation checks

# 1. Saturated incompat on week 1 (period 1):
#    - `inc_sat` is violated by Alice (overridden to SOFT) and Bob (default HARD).
#    - `inc_thresh` has 2 windows (Mon + Tue) and `minimum_free_slots = 1`;
#      only Mon is occupied on week 1, so `inc_thresh` is NOT violated.
v_mon_w1 = doc.incompat_violations(mon, w1)
assert isinstance(v_mon_w1, tuple)
assert len(v_mon_w1) == 2
assert [(v.student, v.incompat, v.level) for v in v_mon_w1] == [
    (alice, inc_sat, collomatique.IncompatLevel.SOFT),
    (bob, inc_sat, collomatique.IncompatLevel.HARD),
]

# Handles and ids are accepted interchangeably and yield equal tuples.
assert doc.incompat_violations(mon.id, w1.id) == v_mon_w1
assert doc.incompat_violations(mon, w1.id) == v_mon_w1
assert doc.incompat_violations(mon.id, w1) == v_mon_w1

# 2. Empty cell and clean cell: both answer `()`.
assert doc.incompat_violations(tue, w1) == ()
assert doc.incompat_violations(wed, w1) == ()
assert doc.incompat_violations(wed, w2) == ()

# 3. Threshold incompat reached on week 2 (both Mon and Tue occupied):
#    - Mon violates both `inc_sat` and `inc_thresh` for both students (4 total).
#    - Tue violates `inc_thresh` for both students (2 total).
v_mon_w2 = doc.incompat_violations(mon, w2)
assert len(v_mon_w2) == 4
assert [(v.student, v.incompat, v.level) for v in v_mon_w2] == [
    (alice, inc_sat, collomatique.IncompatLevel.SOFT),
    (alice, inc_thresh, collomatique.IncompatLevel.HARD),
    (bob, inc_sat, collomatique.IncompatLevel.HARD),
    (bob, inc_thresh, collomatique.IncompatLevel.HARD),
]
v_tue_w2 = doc.incompat_violations(tue, w2)
assert [(v.student, v.incompat, v.level) for v in v_tue_w2] == [
    (alice, inc_thresh, collomatique.IncompatLevel.HARD),
    (bob, inc_thresh, collomatique.IncompatLevel.HARD),
]

# 4. Inactive week (`interrogations = False`) answers `()`.
assert not doc.is_interrogation_possible(mon, w3)
assert doc.incompat_violations(mon, w3) == ()

# 5. Period 2 override: Alice's override on `inc_sat` is `NOT_ENFORCED`, which
#    is still reported with `level == IncompatLevel.NOT_ENFORCED`.
v_mon_w4 = doc.incompat_violations(mon, w4)
assert [(v.student, v.incompat, v.level) for v in v_mon_w4] == [
    (alice, inc_sat, collomatique.IncompatLevel.NOT_ENFORCED),
    (bob, inc_sat, collomatique.IncompatLevel.HARD),
]

# Record the full grid of violations for rust to compare verbatim against
# `InnerData::incompat_violations` (verifying deterministic ordering too).
recorded_grid = [
    [
        [
            (student_idx[v.student], incompat_idx[v.incompat], level_names[v.level])
            for v in doc.incompat_violations(slot, week)
        ]
        for week in weeks
    ]
    for slot in slots
]

# --------------------------------------------------- IncompatViolation surface

first = v_mon_w1[0]
second = v_mon_w1[1]
first_again = doc.incompat_violations(mon, w1)[0]

assert isinstance(first, collomatique.IncompatViolation)
assert first.student == alice
assert first.incompat == inc_sat
assert first.level == collomatique.IncompatLevel.SOFT
assert first == first_again
assert first is not first_again
assert hash(first) == hash(first_again)
assert first != second
assert first != (alice, inc_sat, collomatique.IncompatLevel.SOFT)
assert first != 3
assert len({first, first_again, second}) == 2

r = repr(first)
assert r.startswith("IncompatViolation(student=<Student ")
assert "incompat=<Incompat " in r
assert "level=IncompatLevel.SOFT)" in r

# Positional and keyword pattern matching via `__match_args__`.
match first:
    case collomatique.IncompatViolation(st, inc, lvl):
        assert st == alice
        assert inc == inc_sat
        assert lvl == collomatique.IncompatLevel.SOFT
    case _:
        raise AssertionError("IncompatViolation must support positional pattern matching")

match second:
    case collomatique.IncompatViolation(level=lvl, student=st, incompat=inc):
        assert st == bob
        assert inc == inc_sat
        assert lvl == collomatique.IncompatLevel.HARD
    case _:
        raise AssertionError("IncompatViolation must support keyword pattern matching")

# Frozen and non-constructible.
try:
    collomatique.IncompatViolation()
except TypeError:
    pass
else:
    raise AssertionError("IncompatViolation must not be constructible")

try:
    first.level = collomatique.IncompatLevel.HARD
except AttributeError:
    pass
else:
    raise AssertionError("IncompatViolation must be immutable")

# ------------------------------------------------------- Refusals & type checks

other_slot = list(other.slots)[0]
other_week = list(other.weeks)[0]

for call in (
    lambda: doc.incompat_violations(other_slot, w1),
    lambda: doc.incompat_violations(mon, other_week),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("foreign handles must raise StaleHandleError")

for call in (
    lambda: doc.incompat_violations(3, w1),
    lambda: doc.incompat_violations(mon, "w1"),
):
    try:
        call()
    except TypeError:
        pass
    else:
        raise AssertionError("wrong argument types must raise TypeError")

# Stale slot after removal raises `StaleHandleError`.
doc.slots.remove(wed)
try:
    doc.incompat_violations(wed, w1)
except collomatique.StaleHandleError:
    pass
else:
    raise AssertionError("removed slot must raise StaleHandleError")
doc.undo()

# ----------------------------------------------- XLSX violation highlight check

NS = {"main": "http://schemas.openxmlformats.org/spreadsheetml/2006/main"}


def cell_fill_rgb(xlsx_path, cell_ref):
    with zipfile.ZipFile(xlsx_path, "r") as zf:
        styles = ET.fromstring(zf.read("xl/styles.xml"))
        sheet = ET.fromstring(zf.read("xl/worksheets/sheet1.xml"))

    cell = sheet.find(f".//main:c[@r='{cell_ref}']", NS)
    assert cell is not None, f"cell {cell_ref} missing from sheet1.xml"
    xf_index = int(cell.attrib["s"])

    xfs = styles.findall(".//main:cellXfs/main:xf", NS)
    fill_id = int(xfs[xf_index].attrib["fillId"])

    fills = styles.findall(".//main:fills/main:fill", NS)
    fg = fills[fill_id].find(".//main:fgColor", NS)
    return None if fg is None else fg.attrib.get("rgb")


# Fixed columns: A=Matière, B=Colleur, C=Contact, D=Créneau, E=Info ->
# F=S1 (w1, annotated), G=S2 (w2), H=S3 (w3, inactive), I=S4 (w4).
# Row 2: headers (F2 = S1 header, annotated).
# Row 3: mon (F3 violated+annotated, G3 violated, I3 violated).
# Row 4: tue (F4 clean+annotated, G4 violated).
# Row 5: wed (G5 clean+unannotated, stripe row).

# 1. Default config (enabled, #FF8C69):
default_cfg = collomatique.ExportConfigData(
    all_groups_enabled=False,
    per_group_list_enabled=False,
)
default_xlsx = f"{xlsx_dir}/default.xlsx"
doc.export_xlsx(default_xlsx, default_cfg)
assert cell_fill_rgb(default_xlsx, "F3") == "FFFF8C69"
assert cell_fill_rgb(default_xlsx, "G3") == "FFFF8C69"
assert cell_fill_rgb(default_xlsx, "G4") == "FFFF8C69"
assert cell_fill_rgb(default_xlsx, "I3") == "FFFF8C69"
assert cell_fill_rgb(default_xlsx, "F2") == "FFFFFF00"
assert cell_fill_rgb(default_xlsx, "F4") == "FFFFFF00"
assert cell_fill_rgb(default_xlsx, "G5") == "FFDCDCE6"

# 2. Disabled violation color: F3 falls back to annotation yellow, G3 to stripe.
disabled_cfg = collomatique.ExportConfigData(
    all_groups_enabled=False,
    per_group_list_enabled=False,
)
disabled_cfg.colloscope_config.incompat_violation_color_enabled = False
disabled_xlsx = f"{xlsx_dir}/disabled.xlsx"
doc.export_xlsx(disabled_xlsx, disabled_cfg)
assert cell_fill_rgb(disabled_xlsx, "F3") == "FFFFFF00"
assert cell_fill_rgb(disabled_xlsx, "G3") == "FFDCDCE6"

# 3. Custom violation color: violated cells use the configured color.
custom_cfg = collomatique.ExportConfigData(
    all_groups_enabled=False,
    per_group_list_enabled=False,
)
custom_cfg.colloscope_config.incompat_violation_color = collomatique.Color(0x12, 0x34, 0x56)
custom_xlsx = f"{xlsx_dir}/custom.xlsx"
doc.export_xlsx(custom_xlsx, custom_cfg)
assert cell_fill_rgb(custom_xlsx, "F3") == "FF123456"
assert cell_fill_rgb(custom_xlsx, "G4") == "FF123456"
assert cell_fill_rgb(custom_xlsx, "F2") == "FFFFFF00"
