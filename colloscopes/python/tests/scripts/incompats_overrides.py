import datetime
import types

import collomatique

# `source` is a synthetic document with two periods, two subjects, three
# students, and one incompatibility on subject 1. `other_source` is another
# document for foreign-handle checks. `target` is where the script saves the
# document for rust to reload and check. The `*_label` globals are the ops'
# French undo labels handed in from rust.
doc = collomatique.load(source)
other = collomatique.load(other_source)

periods = list(doc.periods)
p1, p2 = periods[0], periods[1]
subjects = list(doc.subjects)
s1, s2 = subjects[0], subjects[1]
students = list(doc.students)
alice, bob, charlie = students[0], students[1], students[2]
inc = list(doc.incompats)[0]

# ------------------------------------------------------- IncompatLevel surface

levels = (
    collomatique.IncompatLevel.HARD,
    collomatique.IncompatLevel.SOFT,
    collomatique.IncompatLevel.NOT_ENFORCED,
)
assert len(set(levels)) == 3
assert collomatique.IncompatLevel.HARD is collomatique.IncompatLevel.HARD
assert collomatique.IncompatLevel.HARD == collomatique.IncompatLevel.HARD
assert collomatique.IncompatLevel.HARD != collomatique.IncompatLevel.SOFT
assert collomatique.IncompatLevel.HARD != "HARD"
assert hash(collomatique.IncompatLevel.SOFT) == hash(collomatique.IncompatLevel.SOFT)
assert repr(collomatique.IncompatLevel.HARD) == "IncompatLevel.HARD"
assert repr(collomatique.IncompatLevel.SOFT) == "IncompatLevel.SOFT"
assert repr(collomatique.IncompatLevel.NOT_ENFORCED) == "IncompatLevel.NOT_ENFORCED"
assert str(collomatique.IncompatLevel.HARD) == "Stricte"
assert str(collomatique.IncompatLevel.SOFT) == "Souple"
assert str(collomatique.IncompatLevel.NOT_ENFORCED) == "Non appliquée"

try:
    collomatique.IncompatLevel()
except TypeError:
    pass
else:
    raise AssertionError("IncompatLevel must not be constructible")

# -------------------------------------- level_for / override_for / overrides()

# Initially: `inc.level` is HARD and no overrides exist.
assert inc.level == collomatique.IncompatLevel.HARD
assert doc.incompats.override_for(p1, alice, inc) is None
assert doc.incompats.override_for(p1.id, alice.id, inc.id) is None
assert doc.incompats.level_for(p1, alice, inc) == collomatique.IncompatLevel.HARD
assert doc.incompats.level_for(p1.id, alice.id, inc.id) == collomatique.IncompatLevel.HARD
assert doc.incompats.overrides() == ()
assert doc.incompats.overrides(p1) == ()
assert doc.incompats.overrides(p1.id) == ()
assert inc.referenced_by() == ()

# Explicit override equal to the default (`HARD`) is stored verbatim, so
# changing the incompatibility's default later leaves Alice at `HARD` while
# Bob shifts to `SOFT`.
r_eq = doc.incompats.set_student_level(p1, alice, inc, collomatique.IncompatLevel.HARD)
assert isinstance(r_eq, collomatique.OpResult)
assert not isinstance(r_eq, collomatique.AddResult)
assert r_eq.warnings == []
assert doc.undo_name == set_level_label
assert doc.incompats.override_for(p1, alice, inc) == collomatique.IncompatLevel.HARD
assert doc.incompats.level_for(p1, alice, inc) == collomatique.IncompatLevel.HARD

d = inc.to_data()
d.level = collomatique.IncompatLevel.SOFT
doc.incompats.update(inc, d)
assert inc.level == collomatique.IncompatLevel.SOFT
assert doc.incompats.level_for(p1, alice, inc) == collomatique.IncompatLevel.HARD
assert doc.incompats.override_for(p1, alice, inc) == collomatique.IncompatLevel.HARD
assert doc.incompats.level_for(p1, bob, inc) == collomatique.IncompatLevel.SOFT
assert doc.incompats.override_for(p1, bob, inc) is None

# Undo/redo on `update` and `set_student_level`.
doc.undo()
assert inc.level == collomatique.IncompatLevel.HARD
assert doc.incompats.override_for(p1, alice, inc) == collomatique.IncompatLevel.HARD
doc.undo()
assert doc.incompats.override_for(p1, alice, inc) is None
assert doc.incompats.overrides() == ()
doc.redo()
assert doc.incompats.override_for(p1, alice, inc) == collomatique.IncompatLevel.HARD
doc.redo()
assert inc.level == collomatique.IncompatLevel.SOFT

# Set overrides across both periods and verify `overrides()` and `overrides(period)`.
doc.incompats.set_student_level(p1.id, bob.id, inc.id, collomatique.IncompatLevel.NOT_ENFORCED)
doc.incompats.set_student_level(p2, alice, inc, collomatique.IncompatLevel.SOFT)

all_ov = doc.incompats.overrides()
assert isinstance(all_ov, tuple)
assert all_ov == (
    (p1, alice, inc, collomatique.IncompatLevel.HARD),
    (p1, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
    (p2, alice, inc, collomatique.IncompatLevel.SOFT),
)
assert doc.incompats.overrides(p1) == (
    (p1, alice, inc, collomatique.IncompatLevel.HARD),
    (p1, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)
assert doc.incompats.overrides(p2.id) == (
    (p2, alice, inc, collomatique.IncompatLevel.SOFT),
)

# `referenced_by()` on incompat, period, and student includes `IncompatOverride`.
site_p1_alice = collomatique.IncompatOverride(p1, alice, inc)
site_p1_bob = collomatique.IncompatOverride(p1, bob, inc)
site_p2_alice = collomatique.IncompatOverride(p2, alice, inc)
assert site_p1_alice in inc.referenced_by()
assert site_p1_bob in inc.referenced_by()
assert site_p2_alice in inc.referenced_by()
assert site_p1_alice in p1.referenced_by()
assert site_p1_alice in alice.referenced_by()
assert site_p2_alice in p2.referenced_by()

# Save this state for rust to reload and verify verbatim on disk.
doc.save(target)

# Clearing an override with `None` drops it and removes it from `referenced_by()`.
r_clear = doc.incompats.set_student_level(p2, alice, inc, None)
assert r_clear.warnings == []
assert doc.incompats.override_for(p2, alice, inc) is None
assert doc.incompats.level_for(p2, alice, inc) == collomatique.IncompatLevel.SOFT
assert site_p2_alice not in inc.referenced_by()
assert site_p2_alice not in p2.referenced_by()
assert site_p2_alice not in alice.referenced_by()

# Put p2/alice back for cascade checks below.
doc.incompats.set_student_level(p2, alice, inc, collomatique.IncompatLevel.SOFT)

# ------------------------------------------------------- Refusals & type checks

# Charlie is NOT assigned to `s1` on `p1` -> `IncompatibilitiesError(StudentNotAssigned)`.
try:
    doc.incompats.set_student_level(p1, charlie, inc, collomatique.IncompatLevel.SOFT)
except collomatique.IncompatibilitiesError as e:
    assert isinstance(e, collomatique.UpdateError)
    assert e.op == "SetStudentLevel"
    assert e.case == "StudentNotAssigned"
else:
    raise AssertionError("setting override for unassigned student must raise IncompatibilitiesError")

# Foreign handles raise `StaleHandleError`.
other_period = list(other.periods)[0]
other_student = list(other.students)[0]
other_incompat = list(other.incompats)[0]

for call in (
    lambda: doc.incompats.level_for(other_period, alice, inc),
    lambda: doc.incompats.level_for(p1, other_student, inc),
    lambda: doc.incompats.level_for(p1, alice, other_incompat),
    lambda: doc.incompats.override_for(other_period, alice, inc),
    lambda: doc.incompats.override_for(p1, other_student, inc),
    lambda: doc.incompats.override_for(p1, alice, other_incompat),
    lambda: doc.incompats.overrides(other_period),
    lambda: doc.incompats.set_student_level(other_period, alice, inc, collomatique.IncompatLevel.SOFT),
    lambda: doc.incompats.set_student_level(p1, other_student, inc, collomatique.IncompatLevel.SOFT),
    lambda: doc.incompats.set_student_level(p1, alice, other_incompat, collomatique.IncompatLevel.SOFT),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("a foreign handle must raise StaleHandleError")

# Wrong argument types raise `TypeError`.
for call in (
    lambda: doc.incompats.level_for(3, alice, inc),
    lambda: doc.incompats.level_for(p1, "alice", inc),
    lambda: doc.incompats.level_for(p1, alice, 3),
    lambda: doc.incompats.override_for(3, alice, inc),
    lambda: doc.incompats.overrides("p1"),
    lambda: doc.incompats.set_student_level(p1, alice, inc, "SOFT"),
    lambda: doc.incompats.set_student_level(p1, alice, inc, 1),
):
    try:
        call()
    except TypeError:
        pass
    else:
        raise AssertionError("an argument of the wrong type must raise TypeError")

# -------------------------------------------------------------------- Cascades

# 1. `doc.incompats.remove(inc)` cascades to clear every override on `inc`.
res_rm = doc.incompats.remove(inc)
assert len(res_rm.warnings) >= 3
assert doc.incompats.overrides() == ()
# Stale `inc` now raises `StaleHandleError`.
try:
    doc.incompats.level_for(p1, alice, inc)
except collomatique.StaleHandleError:
    pass
else:
    raise AssertionError("removed incompat must raise StaleHandleError")
doc.undo()
assert len(doc.incompats.overrides()) == 3

# 2. `doc.incompats.update` changing subject to `s2`:
#    In our fixture, on p1 Alice is assigned to s2 too, while Bob is NOT assigned to s2;
#    on p2 Alice is NOT assigned to s2. So only (p1, alice, inc) survives!
d2 = inc.to_data()
d2.subject = s2
res_upd = doc.incompats.update(inc, d2)
assert len(res_upd.warnings) >= 2
assert doc.incompats.overrides() == (
    (p1, alice, inc, collomatique.IncompatLevel.HARD),
)
doc.undo()
assert len(doc.incompats.overrides()) == 3

# 3. `doc.assignments.set(p1, s1, bob, False)` clears (p1, bob, inc).
res_unassign = doc.assignments.set(p1, s1, bob, False)
assert len(res_unassign.warnings) >= 1
assert doc.incompats.override_for(p1, bob, inc) is None
assert doc.incompats.override_for(p1, alice, inc) == collomatique.IncompatLevel.HARD
doc.undo()
assert doc.incompats.override_for(p1, bob, inc) == collomatique.IncompatLevel.NOT_ENFORCED

# 4. `doc.students.remove(alice)` clears all overrides for Alice (p1 and p2).
res_rm_student = doc.students.remove(alice)
assert len(res_rm_student.warnings) >= 2
assert doc.incompats.overrides() == (
    (p1, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)
doc.undo()
assert len(doc.incompats.overrides()) == 3

# 5. `doc.periods.remove_with_weeks(p2)` clears overrides on p2 and keeps p1's.
res_rm_period = doc.periods.remove_with_weeks(p2)
assert len(res_rm_period.warnings) >= 1
assert doc.incompats.overrides() == (
    (p1, alice, inc, collomatique.IncompatLevel.HARD),
    (p1, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)
# Stale period handle raises `StaleHandleError` on override period methods.
for call in (
    lambda: doc.incompats.duplicate_period_overrides(p2, [p1]),
    lambda: doc.incompats.duplicate_period_overrides(p2.id, [p1]),
    lambda: doc.incompats.duplicate_period_overrides(p2, []),
    lambda: doc.incompats.duplicate_period_overrides(p2, 123),
    lambda: doc.incompats.duplicate_period_overrides(p1, [p2]),
    lambda: doc.incompats.duplicate_period_overrides(p1, [p2.id]),
    lambda: doc.incompats.duplicate_period_overrides(p1, [p1, p2]),
    lambda: doc.incompats.set_student_period_levels(p2, alice, {inc: collomatique.IncompatLevel.SOFT}),
    lambda: doc.incompats.set_student_period_levels(p2.id, alice, {}),
    lambda: doc.incompats.clear_student_period_overrides(p2, alice),
    lambda: doc.incompats.clear_student_period_overrides(p2.id, alice),
    lambda: doc.incompats.clear_period_overrides(p2),
    lambda: doc.incompats.clear_period_overrides(p2.id),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("a removed period handle must raise StaleHandleError")
doc.undo()
assert len(doc.incompats.overrides()) == 3

# --------------------------------------------- duplicate_period_overrides()

# Add two more periods (p3 for multi-target copy, p4 omitted from targets) and
# a second incompatibility `inc2` on `s2` so we can exercise multi-target copy,
# enrollment filtering, clearing stale overrides, and untouched periods.
p3 = doc.periods.add(1).created
p4 = doc.periods.add(1).created
doc.assignments.set(p3, s1, alice, True)
doc.assignments.set(p3, s1, bob, True)
doc.assignments.set(p3, s2, alice, True)
doc.assignments.set(p4, s1, alice, True)

inc2 = doc.incompats.add(
    collomatique.IncompatData(
        "Mardi Midi",
        s2,
        slots=[
            collomatique.TimeSlot(
                collomatique.Weekday.TUESDAY, datetime.time(12, 0), 60
            )
        ],
        level=collomatique.IncompatLevel.HARD,
    )
).created

# Set up initial overrides across periods:
#   p1: (alice, inc, HARD), (bob, inc, NOT_ENFORCED), (alice, inc2, SOFT)
#   p2: (alice, inc, SOFT) [alice is NOT assigned to s2 on p2]
#   p3: (bob, inc, HARD) [stale override when bob has NOT_ENFORCED on p1]
#   p4: (alice, inc, NOT_ENFORCED) [omitted period -> must stay untouched]
doc.incompats.set_student_level(p1, alice, inc2, collomatique.IncompatLevel.SOFT)
doc.incompats.set_student_level(p3, bob, inc, collomatique.IncompatLevel.HARD)
doc.incompats.set_student_level(p4, alice, inc, collomatique.IncompatLevel.NOT_ENFORCED)

# 1. Single-target copy (handle): p1 -> [p2]
#    Alice's override on inc becomes HARD, Bob's NOT_ENFORCED is copied,
#    Alice's inc2 override is skipped on p2 (not assigned to s2 on p2).
r_dup_one = doc.incompats.duplicate_period_overrides(p1, [p2])
assert isinstance(r_dup_one, collomatique.OpResult)
assert not isinstance(r_dup_one, collomatique.AddResult)
assert not hasattr(r_dup_one, "created")
assert r_dup_one.warnings == []
assert doc.undo_name == duplicate_overrides_label
assert doc.incompats.overrides(p2) == (
    (p2, alice, inc, collomatique.IncompatLevel.HARD),
    (p2, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)
# Undo reverts in one step.
doc.undo()
assert doc.redo_name == duplicate_overrides_label
assert doc.incompats.overrides(p2) == (
    (p2, alice, inc, collomatique.IncompatLevel.SOFT),
)

# 2. Multi-target copy with mixed handle/id targets: p1 -> [p2, p3.id]
#    - p2 gets (alice, inc, HARD), (bob, inc, NOT_ENFORCED); inc2 skipped (unassigned)
#    - p3 gets (alice, inc, HARD), (alice, inc2, SOFT), (bob, inc, NOT_ENFORCED)
#    - p4 is omitted and stays untouched.
r_dup_multi = doc.incompats.duplicate_period_overrides(p1, [p2, p3.id])
assert isinstance(r_dup_multi, collomatique.OpResult)
assert r_dup_multi.warnings == []
assert doc.undo_name == duplicate_overrides_label
assert doc.incompats.overrides(p2) == (
    (p2, alice, inc, collomatique.IncompatLevel.HARD),
    (p2, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)
assert doc.incompats.overrides(p3) == (
    (p3, alice, inc, collomatique.IncompatLevel.HARD),
    (p3, alice, inc2, collomatique.IncompatLevel.SOFT),
    (p3, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)
assert doc.incompats.overrides(p4) == (
    (p4, alice, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)

# Single undo step reverts both p2 and p3; redo restores both.
doc.undo()
assert doc.incompats.overrides(p2) == (
    (p2, alice, inc, collomatique.IncompatLevel.SOFT),
)
assert doc.incompats.overrides(p3) == (
    (p3, bob, inc, collomatique.IncompatLevel.HARD),
)
doc.redo()
assert doc.incompats.overrides(p2) == (
    (p2, alice, inc, collomatique.IncompatLevel.HARD),
    (p2, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)
assert doc.incompats.overrides(p3) == (
    (p3, alice, inc, collomatique.IncompatLevel.HARD),
    (p3, alice, inc2, collomatique.IncompatLevel.SOFT),
    (p3, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)
doc.undo()

# 3. Clearing stale overrides + backwards copy + generator + keyword args + duplicate spellings:
#    Copying p2 -> (p1,) replaces p1 with only (alice, inc, SOFT), clearing
#    (bob, inc) and (alice, inc2) on p1!
r_dup_back = doc.incompats.duplicate_period_overrides(
    source=p2.id, targets=(p for p in [p1, p1.id])
)
assert isinstance(r_dup_back, collomatique.OpResult)
assert r_dup_back.warnings == []
assert doc.undo_name == duplicate_overrides_label
assert doc.incompats.overrides(p1) == (
    (p1, alice, inc, collomatique.IncompatLevel.SOFT),
)
doc.undo()
assert doc.incompats.overrides(p1) == (
    (p1, alice, inc, collomatique.IncompatLevel.HARD),
    (p1, alice, inc2, collomatique.IncompatLevel.SOFT),
    (p1, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)

# 4. Enrollment filtering: unassign Bob from s1 on p2, then duplicate p1 -> [p2]
#    -> Bob's override is skipped, only Alice's inc override lands on p2.
doc.assignments.set(p2, s1, bob, False)
r_dup_filtered = doc.incompats.duplicate_period_overrides(p1, [p2])
assert r_dup_filtered.warnings == []
assert doc.incompats.overrides(p2) == (
    (p2, alice, inc, collomatique.IncompatLevel.HARD),
)
doc.undo()
assert doc.incompats.overrides(p2) == (
    (p2, alice, inc, collomatique.IncompatLevel.SOFT),
)
doc.undo()  # re-assign Bob on p2

# 5. Empty targets is a valid no-op on a valid source period.
snapshot_before_noop = doc.incompats.overrides()
for empty in ([], (), set(), (p for p in [])):
    noop = doc.incompats.duplicate_period_overrides(p1, empty)
    assert isinstance(noop, collomatique.OpResult)
    assert noop.warnings == []
    assert doc.incompats.overrides() == snapshot_before_noop
    assert doc.undo_name == duplicate_overrides_label
    doc.undo()

# 6. SourceInTargets refusal -> `IncompatibilitiesError`, atomic.
undo_before_dup_err = doc.undo_name
for targets in ([p1], [p1.id], [p2, p1], [p2, p1.id, p3]):
    try:
        doc.incompats.duplicate_period_overrides(p1, targets)
    except collomatique.IncompatibilitiesError as e:
        assert isinstance(e, collomatique.UpdateError)
        assert isinstance(e, collomatique.Error)
        assert str(e)
        assert e.op == "DuplicatePeriodOverrides"
        assert e.case == "SourceInTargets"
        assert e.details == (p1.id,)
    else:
        raise AssertionError("naming source in targets must raise IncompatibilitiesError")
assert doc.incompats.overrides() == snapshot_before_noop
assert doc.undo_name == undo_before_dup_err

# 7. Foreign period handle raises `StaleHandleError`.
for call in (
    lambda: doc.incompats.duplicate_period_overrides(other_period, [p2]),
    lambda: doc.incompats.duplicate_period_overrides(other_period, []),
    lambda: doc.incompats.duplicate_period_overrides(p1, [p2, other_period]),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("a foreign period handle must raise StaleHandleError")

# 8. Wrong argument types raise `TypeError` (not `collomatique.Error`).
for call in (
    lambda: doc.incompats.duplicate_period_overrides(3, [p2]),
    lambda: doc.incompats.duplicate_period_overrides("p1", [p2]),
    lambda: doc.incompats.duplicate_period_overrides(None, [p2]),
    lambda: doc.incompats.duplicate_period_overrides(alice, [p2]),
    lambda: doc.incompats.duplicate_period_overrides(p1, None),
    lambda: doc.incompats.duplicate_period_overrides(p1, 123),
    lambda: doc.incompats.duplicate_period_overrides(p1, p2),
    lambda: doc.incompats.duplicate_period_overrides(p1, ""),
    lambda: doc.incompats.duplicate_period_overrides(p1, "p2"),
    lambda: doc.incompats.duplicate_period_overrides(p1, b""),
    lambda: doc.incompats.duplicate_period_overrides(p1, b"p2"),
    lambda: doc.incompats.duplicate_period_overrides(p1, [3]),
    lambda: doc.incompats.duplicate_period_overrides(p1, ["p2"]),
    lambda: doc.incompats.duplicate_period_overrides(p1, [alice]),
    lambda: doc.incompats.duplicate_period_overrides(p1, [p2, None]),
    lambda: doc.incompats.duplicate_period_overrides(p1),
):
    try:
        call()
    except TypeError as e:
        assert not isinstance(e, collomatique.Error)
        assert str(e)
    else:
        raise AssertionError("an argument of the wrong type must raise TypeError")

# ------------------------------------------- set_student_levels_all_periods()

# Currently:
#   Alice is assigned to s1 (`inc`) on p1, p2, p3, p4, and to s2 (`inc2`) on p1, p3 (NOT p2, p4).
#   p1: (alice, inc, HARD), (alice, inc2, SOFT), (bob, inc, NOT_ENFORCED)
#   p2: (alice, inc, SOFT)
#   p3: (bob, inc, HARD)
#   p4: (alice, inc, NOT_ENFORCED)

# 1. Set `inc` -> NOT_ENFORCED and clear `inc2` -> None across all periods in one dict.
#    - `inc` becomes NOT_ENFORCED for Alice on p1, p2, p3, p4
#    - `inc2` is cleared for Alice on p1 (and skipped on p2, p4 where Alice is unassigned)
#    - Bob's overrides are untouched.
r_all = doc.incompats.set_student_levels_all_periods(
    alice,
    {inc: collomatique.IncompatLevel.NOT_ENFORCED, inc2.id: None},
)
assert isinstance(r_all, collomatique.OpResult)
assert not isinstance(r_all, collomatique.AddResult)
assert not hasattr(r_all, "created")
assert r_all.warnings == []
assert doc.undo_name == set_levels_all_periods_label

for period in (p1, p2, p3, p4):
    assert doc.incompats.override_for(period, alice, inc) == collomatique.IncompatLevel.NOT_ENFORCED
    assert doc.incompats.override_for(period, alice, inc2) is None
# Bob untouched
assert doc.incompats.override_for(p1, bob, inc) == collomatique.IncompatLevel.NOT_ENFORCED
assert doc.incompats.override_for(p3, bob, inc) == collomatique.IncompatLevel.HARD

# Single undo step reverts all periods at once; redo re-applies.
doc.undo()
assert doc.redo_name == set_levels_all_periods_label
assert doc.incompats.overrides() == snapshot_before_noop
doc.redo()
for period in (p1, p2, p3, p4):
    assert doc.incompats.override_for(period, alice, inc) == collomatique.IncompatLevel.NOT_ENFORCED
    assert doc.incompats.override_for(period, alice, inc2) is None
doc.undo()

# 2. Enrollment filtering when setting: setting `inc2` -> HARD for Alice only
#    writes p1 and p3 (where Alice is assigned to s2), skipping p2 and p4, and
#    leaves `inc` untouched (omitted from mapping).
r_kw = doc.incompats.set_student_levels_all_periods(
    student=alice.id,
    levels=types.MappingProxyType({inc2: collomatique.IncompatLevel.HARD}),
)
assert isinstance(r_kw, collomatique.OpResult)
assert r_kw.warnings == []
assert doc.undo_name == set_levels_all_periods_label
assert doc.incompats.override_for(p1, alice, inc2) == collomatique.IncompatLevel.HARD
assert doc.incompats.override_for(p2, alice, inc2) is None
assert doc.incompats.override_for(p3, alice, inc2) == collomatique.IncompatLevel.HARD
assert doc.incompats.override_for(p4, alice, inc2) is None
# Omitted `inc` untouched
assert doc.incompats.override_for(p1, alice, inc) == collomatique.IncompatLevel.HARD
assert doc.incompats.override_for(p2, alice, inc) == collomatique.IncompatLevel.SOFT
assert doc.incompats.override_for(p3, alice, inc) is None
doc.undo()
assert doc.incompats.overrides() == snapshot_before_noop

# 3. Unassigned student (Charlie) and empty dict `{}` are valid no-ops.
r_unassigned = doc.incompats.set_student_levels_all_periods(
    charlie, {inc: collomatique.IncompatLevel.SOFT}
)
assert isinstance(r_unassigned, collomatique.OpResult)
assert r_unassigned.warnings == []
assert doc.incompats.overrides() == snapshot_before_noop
assert doc.undo_name == set_levels_all_periods_label
doc.undo()

r_empty_levels = doc.incompats.set_student_levels_all_periods(alice, {})
assert isinstance(r_empty_levels, collomatique.OpResult)
assert r_empty_levels.warnings == []
assert doc.incompats.overrides() == snapshot_before_noop
assert doc.undo_name == set_levels_all_periods_label
doc.undo()

# 4. Stale / foreign student and incompat handles raise `StaleHandleError`.
temp_student = doc.students.add(collomatique.StudentData("Temp", "Student")).created
doc.students.remove(temp_student)
temp_incompat = doc.incompats.add(
    collomatique.IncompatData(
        "Temp",
        s1,
        slots=[
            collomatique.TimeSlot(
                collomatique.Weekday.WEDNESDAY, datetime.time(12, 0), 60
            )
        ],
    )
).created
doc.incompats.remove(temp_incompat)
undo_after_temps = doc.undo_name

for call in (
    lambda: doc.incompats.set_student_levels_all_periods(temp_student, {inc: collomatique.IncompatLevel.SOFT}),
    lambda: doc.incompats.set_student_levels_all_periods(temp_student.id, {inc: collomatique.IncompatLevel.SOFT}),
    lambda: doc.incompats.set_student_levels_all_periods(temp_student, {}),
    lambda: doc.incompats.set_student_levels_all_periods(temp_student, 123),
    lambda: doc.incompats.set_student_levels_all_periods(other_student, {inc: collomatique.IncompatLevel.SOFT}),
    lambda: doc.incompats.set_student_levels_all_periods(other_student, {}),
    lambda: doc.incompats.set_student_levels_all_periods(alice, {inc: collomatique.IncompatLevel.SOFT, temp_incompat: None}),
    lambda: doc.incompats.set_student_levels_all_periods(alice, {inc: collomatique.IncompatLevel.SOFT, temp_incompat.id: None}),
    lambda: doc.incompats.set_student_levels_all_periods(alice, {inc: collomatique.IncompatLevel.SOFT, other_incompat: None}),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("stale or foreign handle must raise StaleHandleError")

# 5. Duplicate incompat key (handle and id) raises `ValueError` (not `collomatique.Error`).
for mapping in (
    {inc: collomatique.IncompatLevel.SOFT, inc.id: collomatique.IncompatLevel.HARD},
    {inc: None, inc.id: None},
):
    try:
        doc.incompats.set_student_levels_all_periods(alice, mapping)
    except ValueError as e:
        assert not isinstance(e, collomatique.Error)
        assert str(e)
    else:
        raise AssertionError("naming the same incompat twice must raise ValueError")

# 6. Wrong argument / key / value types raise `TypeError` (not `collomatique.Error`).
for call in (
    lambda: doc.incompats.set_student_levels_all_periods(3, {}),
    lambda: doc.incompats.set_student_levels_all_periods("alice", {}),
    lambda: doc.incompats.set_student_levels_all_periods(p1, {}),
    lambda: doc.incompats.set_student_levels_all_periods(alice, None),
    lambda: doc.incompats.set_student_levels_all_periods(alice, [inc]),
    lambda: doc.incompats.set_student_levels_all_periods(alice, 123),
    lambda: doc.incompats.set_student_levels_all_periods(alice, {"inc": None}),
    lambda: doc.incompats.set_student_levels_all_periods(alice, {p1: None}),
    lambda: doc.incompats.set_student_levels_all_periods(alice, {inc: "SOFT"}),
    lambda: doc.incompats.set_student_levels_all_periods(alice, {inc: 1}),
    lambda: doc.incompats.set_student_levels_all_periods(alice, {inc: p1}),
    lambda: doc.incompats.set_student_levels_all_periods(alice),
):
    try:
        call()
    except TypeError as e:
        assert not isinstance(e, collomatique.Error)
        assert str(e)
    else:
        raise AssertionError("invalid arguments must raise TypeError")

assert doc.incompats.overrides() == snapshot_before_noop
assert doc.undo_name == undo_after_temps

# ---------------------------------------------- set_student_period_levels()

# Currently on p1:
#   Alice is assigned to s1 (`inc`) and s2 (`inc2`), with:
#     (p1, alice, inc, HARD), (p1, alice, inc2, SOFT), (p1, bob, inc, NOT_ENFORCED)
#   On p2:
#     Alice is assigned to s1 (`inc`) only (NOT s2/`inc2`), with (p2, alice, inc, SOFT).

# 1. Set `inc` -> NOT_ENFORCED and clear `inc2` -> None on p1 in one atomic call
#    (mixing handle and id keys). Leaves other periods and other students untouched.
r_spl = doc.incompats.set_student_period_levels(
    p1,
    alice,
    {inc: collomatique.IncompatLevel.NOT_ENFORCED, inc2.id: None},
)
assert isinstance(r_spl, collomatique.OpResult)
assert not isinstance(r_spl, collomatique.AddResult)
assert not hasattr(r_spl, "created")
assert r_spl.warnings == []
assert doc.undo_name == set_period_levels_label
assert doc.incompats.override_for(p1, alice, inc) == collomatique.IncompatLevel.NOT_ENFORCED
assert doc.incompats.override_for(p1, alice, inc2) is None
# Other periods & students untouched
assert doc.incompats.override_for(p1, bob, inc) == collomatique.IncompatLevel.NOT_ENFORCED
assert doc.incompats.override_for(p2, alice, inc) == collomatique.IncompatLevel.SOFT
assert doc.incompats.override_for(p3, bob, inc) == collomatique.IncompatLevel.HARD
assert doc.incompats.override_for(p4, alice, inc) == collomatique.IncompatLevel.NOT_ENFORCED

# Single undo step reverts both changes on p1; redo restores both.
doc.undo()
assert doc.redo_name == set_period_levels_label
assert doc.incompats.overrides() == snapshot_before_noop
doc.redo()
assert doc.incompats.override_for(p1, alice, inc) == collomatique.IncompatLevel.NOT_ENFORCED
assert doc.incompats.override_for(p1, alice, inc2) is None
doc.undo()
assert doc.incompats.overrides() == snapshot_before_noop

# 2. Keyword args, ids, MappingProxyType, and omitted incompats left untouched.
r_spl_kw = doc.incompats.set_student_period_levels(
    period=p1.id,
    student=alice.id,
    levels=types.MappingProxyType({inc2: collomatique.IncompatLevel.HARD}),
)
assert isinstance(r_spl_kw, collomatique.OpResult)
assert r_spl_kw.warnings == []
assert doc.undo_name == set_period_levels_label
assert doc.incompats.override_for(p1, alice, inc2) == collomatique.IncompatLevel.HARD
assert doc.incompats.override_for(p1, alice, inc) == collomatique.IncompatLevel.HARD
doc.undo()
assert doc.incompats.overrides() == snapshot_before_noop

# 3. Empty dict `{}` is a valid no-op (even for a student with no enrollments like Charlie).
for st in (alice, charlie):
    r_spl_empty = doc.incompats.set_student_period_levels(p1, st, {})
    assert isinstance(r_spl_empty, collomatique.OpResult)
    assert r_spl_empty.warnings == []
    assert doc.incompats.overrides() == snapshot_before_noop
    assert doc.undo_name == set_period_levels_label
    doc.undo()

# 4. StudentNotAssigned error + atomicity: on p2, Alice is assigned to `inc` (s1)
#    but NOT to `inc2` (s2). Passing both must fail atomically without modifying `inc`!
undo_before_spl_err = doc.undo_name
for bad_level in (collomatique.IncompatLevel.HARD, None):
    try:
        doc.incompats.set_student_period_levels(
            p2,
            alice,
            {inc: collomatique.IncompatLevel.NOT_ENFORCED, inc2: bad_level},
        )
    except collomatique.IncompatibilitiesError as e:
        assert isinstance(e, collomatique.UpdateError)
        assert isinstance(e, collomatique.Error)
        assert str(e)
        assert e.op == "SetStudentPeriodLevels"
        assert e.case == "StudentNotAssigned"
        assert e.details == (p2.id, alice.id, s2.id)
    else:
        raise AssertionError("unassigned incompat on period must raise IncompatibilitiesError")
assert doc.incompats.overrides() == snapshot_before_noop
assert doc.undo_name == undo_before_spl_err

# 5. Duplicate incompat key (handle and id) raises `ValueError` (not `collomatique.Error`).
for mapping in (
    {inc: collomatique.IncompatLevel.SOFT, inc.id: collomatique.IncompatLevel.HARD},
    {inc: None, inc.id: None},
):
    try:
        doc.incompats.set_student_period_levels(p1, alice, mapping)
    except ValueError as e:
        assert not isinstance(e, collomatique.Error)
        assert str(e)
    else:
        raise AssertionError("naming the same incompat twice must raise ValueError")

# 6. Stale / foreign period, student, and incompat handles raise `StaleHandleError`.
for call in (
    lambda: doc.incompats.set_student_period_levels(other_period, alice, {inc: None}),
    lambda: doc.incompats.set_student_period_levels(other_period, alice, {}),
    lambda: doc.incompats.set_student_period_levels(p1, temp_student, {inc: None}),
    lambda: doc.incompats.set_student_period_levels(p1, temp_student.id, {}),
    lambda: doc.incompats.set_student_period_levels(p1, other_student, {inc: None}),
    lambda: doc.incompats.set_student_period_levels(p1, alice, {inc: None, temp_incompat: None}),
    lambda: doc.incompats.set_student_period_levels(p1, alice, {inc: None, temp_incompat.id: None}),
    lambda: doc.incompats.set_student_period_levels(p1, alice, {inc: None, other_incompat: None}),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("stale or foreign handle must raise StaleHandleError")

# 7. Wrong argument / key / value types raise `TypeError` (not `collomatique.Error`).
for call in (
    lambda: doc.incompats.set_student_period_levels(3, alice, {}),
    lambda: doc.incompats.set_student_period_levels("p1", alice, {}),
    lambda: doc.incompats.set_student_period_levels(alice, p1, {}),
    lambda: doc.incompats.set_student_period_levels(p1, 3, {}),
    lambda: doc.incompats.set_student_period_levels(p1, "alice", {}),
    lambda: doc.incompats.set_student_period_levels(p1, alice, None),
    lambda: doc.incompats.set_student_period_levels(p1, alice, [inc]),
    lambda: doc.incompats.set_student_period_levels(p1, alice, 123),
    lambda: doc.incompats.set_student_period_levels(p1, alice, {"inc": None}),
    lambda: doc.incompats.set_student_period_levels(p1, alice, {p1: None}),
    lambda: doc.incompats.set_student_period_levels(p1, alice, {inc: "SOFT"}),
    lambda: doc.incompats.set_student_period_levels(p1, alice, {inc: 1}),
    lambda: doc.incompats.set_student_period_levels(p1, alice),
):
    try:
        call()
    except TypeError as e:
        assert not isinstance(e, collomatique.Error)
        assert str(e)
    else:
        raise AssertionError("invalid arguments must raise TypeError")

assert doc.incompats.overrides() == snapshot_before_noop
assert doc.undo_name == undo_after_temps

# ------------------------------------------------------- clear_*_overrides()

# 1. `clear_student_period_overrides(period, student)`:
#    p1 holds (alice, inc, HARD), (alice, inc2, SOFT), (bob, inc, NOT_ENFORCED).
#    Clearing (p1, alice) removes both of Alice's overrides on p1 while leaving
#    Bob on p1 and Alice on p2 & p4 untouched.
r_csp = doc.incompats.clear_student_period_overrides(p1, alice)
assert isinstance(r_csp, collomatique.OpResult)
assert not isinstance(r_csp, collomatique.AddResult)
assert r_csp.warnings == []
assert doc.undo_name == clear_student_period_label
assert doc.incompats.overrides(p1) == (
    (p1, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)
assert doc.incompats.overrides(p2) == (
    (p2, alice, inc, collomatique.IncompatLevel.SOFT),
)
assert doc.incompats.overrides(p3) == (
    (p3, bob, inc, collomatique.IncompatLevel.HARD),
)
assert doc.incompats.overrides(p4) == (
    (p4, alice, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)

# No-op when student has no overrides on that period (also tests ids + kwargs).
r_csp_noop = doc.incompats.clear_student_period_overrides(period=p1.id, student=alice.id)
assert isinstance(r_csp_noop, collomatique.OpResult)
assert r_csp_noop.warnings == []
assert doc.undo_name == clear_student_period_label
doc.undo()

# Single undo reverts both cleared overrides on (p1, alice); redo re-clears.
doc.undo()
assert doc.redo_name == clear_student_period_label
assert doc.incompats.overrides() == snapshot_before_noop
doc.redo()
assert doc.incompats.overrides(p1) == (
    (p1, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)
doc.undo()
assert doc.incompats.overrides() == snapshot_before_noop

# 2. `clear_student_all_overrides(student)`:
#    Clears Alice across p1 (inc, inc2), p2 (inc), and p4 (inc) in one undo step,
#    leaving Bob's overrides on p1 and p3 untouched.
r_csa = doc.incompats.clear_student_all_overrides(alice)
assert isinstance(r_csa, collomatique.OpResult)
assert not isinstance(r_csa, collomatique.AddResult)
assert r_csa.warnings == []
assert doc.undo_name == clear_student_all_label
assert doc.incompats.overrides() == (
    (p1, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
    (p3, bob, inc, collomatique.IncompatLevel.HARD),
)

# No-op on student with no overrides (also tests id + kwarg).
r_csa_noop = doc.incompats.clear_student_all_overrides(student=charlie.id)
assert isinstance(r_csa_noop, collomatique.OpResult)
assert r_csa_noop.warnings == []
assert doc.undo_name == clear_student_all_label
doc.undo()

# Single undo restores all four cleared Alice overrides; redo re-clears.
doc.undo()
assert doc.redo_name == clear_student_all_label
assert doc.incompats.overrides() == snapshot_before_noop
doc.redo()
assert doc.incompats.overrides() == (
    (p1, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
    (p3, bob, inc, collomatique.IncompatLevel.HARD),
)
doc.undo()
assert doc.incompats.overrides() == snapshot_before_noop

# 3. `clear_period_overrides(period)`:
#    Clears all three overrides on p1 (Alice's two + Bob's one) in one undo step,
#    leaving p2, p3, and p4 untouched.
r_cp = doc.incompats.clear_period_overrides(p1)
assert isinstance(r_cp, collomatique.OpResult)
assert not isinstance(r_cp, collomatique.AddResult)
assert r_cp.warnings == []
assert doc.undo_name == clear_period_label
assert doc.incompats.overrides(p1) == ()
assert doc.incompats.overrides(p2) == (
    (p2, alice, inc, collomatique.IncompatLevel.SOFT),
)
assert doc.incompats.overrides(p3) == (
    (p3, bob, inc, collomatique.IncompatLevel.HARD),
)
assert doc.incompats.overrides(p4) == (
    (p4, alice, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)

# No-op on period with no overrides (also tests id + kwarg).
r_cp_noop = doc.incompats.clear_period_overrides(period=p1.id)
assert isinstance(r_cp_noop, collomatique.OpResult)
assert r_cp_noop.warnings == []
assert doc.undo_name == clear_period_label
doc.undo()

# Single undo restores all p1 overrides; redo re-clears.
doc.undo()
assert doc.redo_name == clear_period_label
assert doc.incompats.overrides() == snapshot_before_noop
doc.redo()
assert doc.incompats.overrides(p1) == ()
doc.undo()
assert doc.incompats.overrides() == snapshot_before_noop

# 4. `clear_all_overrides()`:
#    Clears every override across all periods, students, and incompats in one undo step.
r_ca = doc.incompats.clear_all_overrides()
assert isinstance(r_ca, collomatique.OpResult)
assert not isinstance(r_ca, collomatique.AddResult)
assert r_ca.warnings == []
assert doc.undo_name == clear_all_label
assert doc.incompats.overrides() == ()

# No-op when document has no overrides.
r_ca_noop = doc.incompats.clear_all_overrides()
assert isinstance(r_ca_noop, collomatique.OpResult)
assert r_ca_noop.warnings == []
assert doc.undo_name == clear_all_label
doc.undo()

# Single undo restores every override across all periods; redo re-clears.
doc.undo()
assert doc.redo_name == clear_all_label
assert doc.incompats.overrides() == snapshot_before_noop
doc.redo()
assert doc.incompats.overrides() == ()
doc.undo()
assert doc.incompats.overrides() == snapshot_before_noop

# 5. Stale / foreign handles on `clear_*_overrides` raise `StaleHandleError`.
for call in (
    lambda: doc.incompats.clear_student_period_overrides(other_period, alice),
    lambda: doc.incompats.clear_student_period_overrides(p1, temp_student),
    lambda: doc.incompats.clear_student_period_overrides(p1, temp_student.id),
    lambda: doc.incompats.clear_student_period_overrides(p1, other_student),
    lambda: doc.incompats.clear_student_all_overrides(temp_student),
    lambda: doc.incompats.clear_student_all_overrides(temp_student.id),
    lambda: doc.incompats.clear_student_all_overrides(other_student),
    lambda: doc.incompats.clear_period_overrides(other_period),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError("stale or foreign handle must raise StaleHandleError")

# 6. Wrong argument types on `clear_*_overrides` raise `TypeError` (not `collomatique.Error`).
for call in (
    lambda: doc.incompats.clear_student_period_overrides(3, alice),
    lambda: doc.incompats.clear_student_period_overrides(alice, p1),
    lambda: doc.incompats.clear_student_period_overrides(p1, "alice"),
    lambda: doc.incompats.clear_student_period_overrides(p1),
    lambda: doc.incompats.clear_student_all_overrides(3),
    lambda: doc.incompats.clear_student_all_overrides("alice"),
    lambda: doc.incompats.clear_student_all_overrides(p1),
    lambda: doc.incompats.clear_period_overrides(3),
    lambda: doc.incompats.clear_period_overrides("p1"),
    lambda: doc.incompats.clear_period_overrides(alice),
    lambda: doc.incompats.clear_all_overrides(p1),
):
    try:
        call()
    except TypeError as e:
        assert not isinstance(e, collomatique.Error)
        assert str(e)
    else:
        raise AssertionError("invalid arguments must raise TypeError")

assert doc.incompats.overrides() == snapshot_before_noop
