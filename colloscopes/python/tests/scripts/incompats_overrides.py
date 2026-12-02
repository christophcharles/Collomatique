import datetime

import collomatique

# `source` is a synthetic document with two periods, two subjects, three
# students, and one incompatibility on subject 1. `other_source` is another
# document for foreign-handle checks. `target` is where the script saves the
# document for rust to reload and check. `set_level_label` and
# `duplicate_overrides_label` are the ops' French undo labels handed in from
# rust.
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
# Stale period handle raises `StaleHandleError` on `duplicate_previous_period_overrides`.
try:
    doc.incompats.duplicate_previous_period_overrides(p2)
except collomatique.StaleHandleError:
    pass
else:
    raise AssertionError("a removed period handle must raise StaleHandleError")
doc.undo()
assert len(doc.incompats.overrides()) == 3

# -------------------------------------- duplicate_previous_period_overrides()

# At this point:
#   p1 overrides: (alice, HARD), (bob, NOT_ENFORCED)
#   p2 overrides: (alice, SOFT)
# Copying p1 into p2 via handle replaces p2's existing override for Alice
# (SOFT -> HARD) and copies Bob (NOT_ENFORCED), with empty warnings and the
# expected undo label.
r_dup = doc.incompats.duplicate_previous_period_overrides(p2)
assert isinstance(r_dup, collomatique.OpResult)
assert not isinstance(r_dup, collomatique.AddResult)
assert r_dup.warnings == []
assert doc.undo_name == duplicate_overrides_label
assert doc.incompats.overrides(p2) == (
    (p2, alice, inc, collomatique.IncompatLevel.HARD),
    (p2, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)

# A single undo reverts both the overwritten and newly-added p2 overrides.
doc.undo()
assert doc.incompats.overrides(p2) == (
    (p2, alice, inc, collomatique.IncompatLevel.SOFT),
)

# Also accepts a bare `PeriodId`.
r_dup_id = doc.incompats.duplicate_previous_period_overrides(p2.id)
assert isinstance(r_dup_id, collomatique.OpResult)
assert r_dup_id.warnings == []
assert doc.incompats.overrides(p2) == (
    (p2, alice, inc, collomatique.IncompatLevel.HARD),
    (p2, bob, inc, collomatique.IncompatLevel.NOT_ENFORCED),
)
doc.undo()
assert doc.incompats.overrides(p2) == (
    (p2, alice, inc, collomatique.IncompatLevel.SOFT),
)

# Filtering unassigned students on the target period: unassign Bob from s1 on
# p2, then duplicate from p1 -> only Alice's override is copied to p2.
doc.assignments.set(p2, s1, bob, False)
r_dup_filtered = doc.incompats.duplicate_previous_period_overrides(p2)
assert r_dup_filtered.warnings == []
assert doc.incompats.overrides(p2) == (
    (p2, alice, inc, collomatique.IncompatLevel.HARD),
)
doc.undo()
assert doc.incompats.overrides(p2) == (
    (p2, alice, inc, collomatique.IncompatLevel.SOFT),
)
doc.undo()

# First period refusal -> `IncompatibilitiesError`.
try:
    doc.incompats.duplicate_previous_period_overrides(p1)
except collomatique.IncompatibilitiesError as e:
    assert isinstance(e, collomatique.UpdateError)
    assert e.op == "DuplicatePreviousPeriodOverrides"
    assert e.case == "FirstPeriodHasNoPreviousPeriod"
    assert e.details == (p1.id,)
else:
    raise AssertionError("first period has no previous period to copy overrides from")

# Foreign period handle raises `StaleHandleError`.
try:
    doc.incompats.duplicate_previous_period_overrides(other_period)
except collomatique.StaleHandleError:
    pass
else:
    raise AssertionError("a foreign period handle must raise StaleHandleError")

# Wrong argument types raise `TypeError`.
for bad_period in (3, "p2", alice):
    try:
        doc.incompats.duplicate_previous_period_overrides(bad_period)
    except TypeError:
        pass
    else:
        raise AssertionError("an argument of the wrong type must raise TypeError")
