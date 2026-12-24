import types
import collomatique

# `source` is a throwaway copy of a real colloscope, `target` is where the
# script saves the document for rust to verify persistence, and
# `update_associations_label` is the French description of
# `GroupListsUpdateOp::UpdateSubjectAssociations`.
doc = collomatique.load(source)
group_lists = doc.group_lists
initial_periods = list(doc.periods)
assert len(initial_periods) >= 3

p0, p1, p2 = initial_periods[0], initial_periods[1], initial_periods[2]

# Pick a subject with interrogations that runs on p0, p1, p2 and has a writable
# (slot, week) cell on both p0 and p1 so we can exercise cascade trimming,
# clearing, and atomicity later.
subject = None
cells = []
for candidate in doc.subjects:
    if candidate.interrogation is None:
        continue
    if any(p in candidate.excluded_periods for p in (p0, p1, p2)):
        continue
    found = []
    for period in (p0, p1):
        cell = next(
            (
                (slot, week)
                for slot in candidate.slots
                for week in period.weeks
                if doc.is_interrogation_possible(slot, week)
            ),
            None,
        )
        if cell is not None:
            found.append(cell)
    if len(found) == 2:
        subject = candidate
        cells = found
        break

assert subject is not None
assert len(cells) == 2

# Add a fourth period and exclude `subject` from it so we can test
# `SubjectDoesNotRunOnPeriod` while keeping three active periods (p0, p1 updated
# and p2 omitted).
excluded_period = doc.periods.add(1).created
doc.subjects.set_period_status(subject, excluded_period, False)
assert excluded_period in subject.excluded_periods
assert group_lists.association_for(excluded_period, subject) is None

all_periods = [p0, p1, p2, excluded_period]

# Create three fresh lists: wide (3 groups), narrow (1 group), and other (2 groups).
wide_list = group_lists.add(
    collomatique.GroupListData(
        "Liste large",
        students_per_group=(1, 4),
        group_names=["Alpha", "Beta", "Gamma"],
    )
).created
narrow_list = group_lists.add(
    collomatique.GroupListData(
        "Liste etroite",
        students_per_group=(1, 4),
        group_names=["Unique"],
    )
).created
other_list = group_lists.add(
    collomatique.GroupListData(
        "Liste autre",
        students_per_group=(1, 4),
        group_names=["Un", "Deux"],
    )
).created

# Start from a clean, known state on all three active periods.
group_lists.set_association_for_all_periods(subject, wide_list)
for period in (p0, p1, p2):
    assert group_lists.association_for(period, subject) == wide_list
assert group_lists.association_for(excluded_period, subject) is None

other_associations_before = {
    (period, other_subj): gl
    for period, other_subj, gl in group_lists.associations()
    if other_subj != subject
}
assert other_associations_before

# 1. Update multiple periods with mixed GroupList and None in one call,
#    leaving omitted period p2 untouched.
res = group_lists.set_subject_associations(subject, {p0: narrow_list, p1.id: None})
assert isinstance(res, collomatique.OpResult)
assert not isinstance(res, collomatique.AddResult)
assert not hasattr(res, "created")
assert res.warnings == []

assert group_lists.association_for(p0, subject) == narrow_list
assert group_lists.association_for(p1, subject) is None
assert group_lists.association_for(p2, subject) == wide_list
assert group_lists.association_for(excluded_period, subject) is None
assert wide_list in group_lists
assert {
    (period, other_subj): gl
    for period, other_subj, gl in group_lists.associations()
    if other_subj != subject
} == other_associations_before

# Persist to disk for rust to verify persisted associations.
doc.save(target)

# Single-step undo reverts every updated period at once, and redo restores them.
assert doc.undo_name == update_associations_label
doc.undo()
assert doc.redo_name == update_associations_label
for period in (p0, p1, p2):
    assert group_lists.association_for(period, subject) == wide_list
assert group_lists.association_for(excluded_period, subject) is None

doc.redo()
assert group_lists.association_for(p0, subject) == narrow_list
assert group_lists.association_for(p1, subject) is None
assert group_lists.association_for(p2, subject) == wide_list

# Passing ids, keyword arguments, and MappingProxyType works identically.
kw_res = group_lists.set_subject_associations(
    subject=subject.id,
    associations=types.MappingProxyType({p0.id: other_list.id, p1: narrow_list.id}),
)
assert isinstance(kw_res, collomatique.OpResult)
assert kw_res.warnings == []
assert doc.undo_name == update_associations_label
assert group_lists.association_for(p0, subject) == other_list
assert group_lists.association_for(p1, subject) == narrow_list
assert group_lists.association_for(p2, subject) == wide_list
doc.undo()

# 2. Empty dict is a no-op on a valid subject.
snapshot = {period: group_lists.association_for(period, subject) for period in all_periods}
noop = group_lists.set_subject_associations(subject, {})
assert isinstance(noop, collomatique.OpResult)
assert noop.warnings == []
assert doc.undo_name == update_associations_label
assert {
    period: group_lists.association_for(period, subject) for period in all_periods
} == snapshot
doc.undo()

# 3. Cascade trimming and clearing in a single batch, with omitted period untouched.
doc.undo()  # back to wide_list on p0, p1, p2
for period in (p0, p1, p2):
    assert group_lists.association_for(period, subject) == wide_list

slot0, week0 = cells[0]
slot1, week1 = cells[1]
for slot, week in cells:
    r = doc.colloscope.set_interrogation(slot, week, [0, 2])
    assert r.warnings == []
    assert doc.colloscope.interrogation(slot, week) == frozenset({0, 2})

batch = group_lists.set_subject_associations(subject, {p0: narrow_list, p1: None})
assert isinstance(batch, collomatique.OpResult)
assert [w.kind for w in batch.warnings] == [
    "RemoveGroupsFromInterrogationCell",
    "RemoveGroupsFromInterrogationCell",
]
assert {
    (w.details["slot"], w.details["week"], tuple(w.details["groups"]))
    for w in batch.warnings
} == {
    (slot0.id, week0.id, (2,)),
    (slot1.id, week1.id, (0, 2)),
}
assert all(w.parent is None for w in batch.warnings)

assert group_lists.association_for(p0, subject) == narrow_list
assert group_lists.association_for(p1, subject) is None
assert group_lists.association_for(p2, subject) == wide_list
assert doc.colloscope.interrogation(slot0, week0) == frozenset({0})
assert doc.colloscope.interrogation(slot1, week1) is None

# Single-step undo restores both associations and both interrogation cells.
assert doc.undo_name == update_associations_label
doc.undo()
for period in (p0, p1, p2):
    assert group_lists.association_for(period, subject) == wide_list
assert doc.colloscope.interrogation(slot0, week0) == frozenset({0, 2})
assert doc.colloscope.interrogation(slot1, week1) == frozenset({0, 2})

# 4. Model refusals (GroupListsError) and atomicity.
undo_before_errors = doc.undo_name
no_colles = next(s for s in doc.subjects if s.interrogation is None)
for mapping in ({p0: wide_list}, {p0: None}, {}):
    try:
        group_lists.set_subject_associations(no_colles, mapping)
    except collomatique.GroupListsError as error:
        assert isinstance(error, collomatique.UpdateError)
        assert isinstance(error, collomatique.Error)
        assert str(error)
        assert error.op == "UpdateSubjectAssociations"
        assert error.case == "SubjectHasNoInterrogation"
        assert error.details == (no_colles.id,)
    else:
        raise AssertionError(
            "updating associations for a subject with no interrogations must raise GroupListsError"
        )

# Excluded period mixed with valid periods that would otherwise mutate and
# trigger a cascade: must fail atomically with no partial mutation.
for mapping in (
    {p0: narrow_list, excluded_period: wide_list},
    {p0: None, excluded_period: None},
    {p0: narrow_list, p1: None, excluded_period.id: other_list.id},
):
    try:
        group_lists.set_subject_associations(subject, mapping)
    except collomatique.GroupListsError as error:
        assert isinstance(error, collomatique.UpdateError)
        assert isinstance(error, collomatique.Error)
        assert str(error)
        assert error.op == "UpdateSubjectAssociations"
        assert error.case == "SubjectDoesNotRunOnPeriod"
        assert error.details == (subject.id, excluded_period.id)
    else:
        raise AssertionError(
            "updating associations with an excluded period must raise GroupListsError"
        )

# Atomicity check: p0, p1, p2 and their interrogation cells are untouched.
for period in (p0, p1, p2):
    assert group_lists.association_for(period, subject) == wide_list
assert group_lists.association_for(excluded_period, subject) is None
assert doc.colloscope.interrogation(slot0, week0) == frozenset({0, 2})
assert doc.colloscope.interrogation(slot1, week1) == frozenset({0, 2})
assert doc.undo_name == undo_before_errors

# 5. Stale / foreign handles, duplicate period keys, and invalid types (atomic).
temp_list = group_lists.add(
    collomatique.GroupListData("Temporaire", group_names=["A"])
).created
group_lists.remove(temp_list)

temp_subject = doc.subjects.add(collomatique.SubjectData("Temporaire")).created
doc.subjects.remove(temp_subject)

temp_period = doc.periods.add(1).created
doc.periods.remove_with_weeks(temp_period)

undo_after_temps = doc.undo_name

for call in (
    # Invalid / stale subject (handle and id, plus doubly wrong: subject is checked first).
    lambda: group_lists.set_subject_associations(temp_subject, {p0: wide_list}),
    lambda: group_lists.set_subject_associations(temp_subject.id, {p0: wide_list}),
    lambda: group_lists.set_subject_associations(temp_subject, {}),
    lambda: group_lists.set_subject_associations(temp_subject, 123),
    # Invalid / stale period (mixed with a valid period entry).
    lambda: group_lists.set_subject_associations(subject, {p0: narrow_list, temp_period: wide_list}),
    lambda: group_lists.set_subject_associations(subject, {p0: narrow_list, temp_period.id: None}),
    # Invalid / stale group list (mixed with a valid period entry).
    lambda: group_lists.set_subject_associations(subject, {p0: narrow_list, p1: temp_list}),
    lambda: group_lists.set_subject_associations(subject, {p0: narrow_list, p1: temp_list.id}),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError(
            "stale subject, period, or group list must raise StaleHandleError"
        )

other = collomatique.load(source)
foreign_subject = next(s for s in other.subjects if s.interrogation is not None)
foreign_period = list(other.periods)[0]
foreign_list = list(other.group_lists)[0]
for call in (
    lambda: group_lists.set_subject_associations(foreign_subject, {p0: wide_list}),
    lambda: group_lists.set_subject_associations(foreign_subject, {}),
    lambda: group_lists.set_subject_associations(subject, {p0: narrow_list, foreign_period: wide_list}),
    lambda: group_lists.set_subject_associations(subject, {p0: narrow_list, p1: foreign_list}),
):
    try:
        call()
    except collomatique.StaleHandleError:
        pass
    else:
        raise AssertionError(
            "foreign subject, period, or group list must raise StaleHandleError"
        )

# Duplicate period key (once by handle, once by id) raises ValueError.
for mapping in (
    {p0: narrow_list, p0.id: other_list},
    {p0: None, p0.id: None},
):
    try:
        group_lists.set_subject_associations(subject, mapping)
    except ValueError as error:
        assert not isinstance(error, collomatique.Error)
        assert str(error)
    else:
        raise AssertionError(
            "naming the same period twice must raise ValueError"
        )

# Wrong argument / key / value types raise TypeError.
for call in (
    lambda: group_lists.set_subject_associations(3, {}),
    lambda: group_lists.set_subject_associations("Maths", {}),
    lambda: group_lists.set_subject_associations(p0, {}),
    lambda: group_lists.set_subject_associations(subject, None),
    lambda: group_lists.set_subject_associations(subject, [p0]),
    lambda: group_lists.set_subject_associations(subject, 123),
    lambda: group_lists.set_subject_associations(subject, {"P1": wide_list}),
    lambda: group_lists.set_subject_associations(subject, {0: None}),
    lambda: group_lists.set_subject_associations(subject, {subject: wide_list}),
    lambda: group_lists.set_subject_associations(subject, {p0: 123}),
    lambda: group_lists.set_subject_associations(subject, {p0: "Liste"}),
    lambda: group_lists.set_subject_associations(subject, {p0: p1}),
    lambda: group_lists.set_subject_associations(subject),
):
    try:
        call()
    except TypeError as error:
        assert not isinstance(error, collomatique.Error)
        assert str(error)
    else:
        raise AssertionError(
            "invalid arguments to set_subject_associations must raise TypeError"
        )

# Verify nothing was partially mutated by any of the refused calls.
for period in (p0, p1, p2):
    assert group_lists.association_for(period, subject) == wide_list
assert group_lists.association_for(excluded_period, subject) is None
assert doc.colloscope.interrogation(slot0, week0) == frozenset({0, 2})
assert doc.colloscope.interrogation(slot1, week1) == frozenset({0, 2})
assert doc.undo_name == undo_after_temps
