import collomatique

# `source` is a small, solvable 2-period document with a valid solved colloscope:
# - periods p0 = [w0, w1], p1 = [w2, w3] (all weeks active)
# - subject "Maths" with ExactlyPeriodic(2), 1 teacher, 1 slot
# - 2 enrolled students (s0, s1) + 1 unenrolled student (s_extra)
# - 1 group list "Groupes" with 2 groups (1..=1 student per group), s0 -> 0, s1 -> 1
# - interrogations: w0 -> {0}, w1 -> {1}, w2 -> {0}, w3 -> {1}
doc = collomatique.load(source)

p0, p1 = list(doc.periods)
w0, w1, w2, w3 = list(doc.weeks)
(slot0,) = list(doc.slots)
(group_list,) = list(doc.group_lists)

solved = doc.colloscope.to_data()
placed_students = set(solved.group_lists[group_list.id])
all_students = {s.id for s in doc.students}
(s_extra,) = all_students - placed_students
s0 = next(s for s, g in solved.group_lists[group_list.id].items() if g == 0)
s1 = next(s for s, g in solved.group_lists[group_list.id].items() if g == 1)

# ------------------------------------------------ 1. Default model: solved vs empty

default_model = doc.build_colloscope_model(collomatique.ColloscopeSolveConfig())

assert default_model.blame(solved) == []

empty = doc.colloscope.to_data()
empty.interrogations.clear()

empty_violations = default_model.blame(empty)
empty_count = len(empty_violations)
assert empty_count > 0
assert all(isinstance(v, collomatique.ConstraintViolation) for v in empty_violations)
for v in empty_violations:
    assert str(v) == v.message
    assert v.message.strip()
assert empty_violations == sorted(
    empty_violations, key=lambda v: (v.severity, v.message)
)
assert all(
    v.severity >= collomatique.SeverityLevel.STRUCTURAL for v in empty_violations
)

# ------------------------------------------------ 2. Fixed period (use_current_values=False)

fixed_p0_model = doc.build_colloscope_model(
    collomatique.ColloscopeSolveConfig(
        periods={
            p0: collomatique.PeriodSolveConfig(
                recompute=False, use_current_values=False
            ),
        },
    )
)

assert fixed_p0_model.blame(solved) == []

broken_p0_only = doc.colloscope.to_data()
broken_p0_only.interrogations[(slot0.id, w0.id)] = {1}
broken_p0_only.interrogations[(slot0.id, w1.id)] = {0}

fixed_only_violations = fixed_p0_model.blame(broken_p0_only)
fixed_only_count = len(fixed_only_violations)
assert fixed_only_count > 0
assert all(
    v.severity == collomatique.SeverityLevel.FIXED for v in fixed_only_violations
)

broken_p0_and_p1 = doc.colloscope.to_data()
broken_p0_and_p1.interrogations.clear()

fixed_and_more = fixed_p0_model.blame(broken_p0_and_p1)
assert fixed_and_more[0].severity == collomatique.SeverityLevel.FIXED
assert any(v.severity > collomatique.SeverityLevel.FIXED for v in fixed_and_more)
assert fixed_and_more == sorted(
    fixed_and_more, key=lambda v: (v.severity, v.message)
)

# ------------------------------------------------ 3. Cross-period boundary (use_current_values=True)

swapped_p1 = doc.colloscope.to_data()
swapped_p1.interrogations[(slot0.id, w2.id)] = {1}
swapped_p1.interrogations[(slot0.id, w3.id)] = {0}

cross_soft_model = doc.build_colloscope_model(
    collomatique.ColloscopeSolveConfig(
        periods={
            p0: collomatique.PeriodSolveConfig(
                recompute=False, use_current_values=True
            ),
        },
        objectify_cross_fixed_period=1000.0,
    )
)
assert cross_soft_model.blame(swapped_p1) == []

cross_hard_model = doc.build_colloscope_model(
    collomatique.ColloscopeSolveConfig(
        periods={
            p0: collomatique.PeriodSolveConfig(
                recompute=False, use_current_values=True
            ),
        },
        objectify_cross_fixed_period=None,
    )
)
cross_hard_violations = cross_hard_model.blame(swapped_p1)
cross_hard_count = len(cross_hard_violations)
assert cross_hard_count > 0
assert all(
    v.severity != collomatique.SeverityLevel.FIXED for v in cross_hard_violations
)

# ------------------------------------------------ 4. Recomputed group list

recomputed_gl_model = doc.build_colloscope_model(
    collomatique.ColloscopeSolveConfig(
        group_lists={
            group_list: collomatique.GroupListSolveConfig(
                recompute=True, previous_values_as_objective=False
            ),
        },
    )
)

# 4a. Unenrolled student placed in a recomputed group list is accepted and
#     reported as a single PREFERENCE violation.
with_extra = doc.colloscope.to_data()
with_extra.group_lists[group_list.id][s_extra] = 0

not_concerned_violations = recomputed_gl_model.blame(with_extra)
not_concerned_count = len(not_concerned_violations)
assert not_concerned_count == 1
assert not_concerned_violations[0].severity == collomatique.SeverityLevel.PREFERENCE

# 4b. Overloaded group -> QUALITY; missing student placement -> STRUCTURAL.
overloaded = doc.colloscope.to_data()
overloaded.group_lists[group_list.id][s1] = 0
overloaded_violations = recomputed_gl_model.blame(overloaded)
assert any(
    v.severity == collomatique.SeverityLevel.QUALITY for v in overloaded_violations
)

missing_student = doc.colloscope.to_data()
del missing_student.group_lists[group_list.id][s1]
missing_violations = recomputed_gl_model.blame(missing_student)
assert any(
    v.severity == collomatique.SeverityLevel.STRUCTURAL for v in missing_violations
)

# 4c. previous_values_as_objective=True adds only an L1 objective anchor and
#     must not leak into hard blame when groups 0 and 1 are permuted globally.
anchored_gl_model = doc.build_colloscope_model(
    collomatique.ColloscopeSolveConfig(
        group_lists={
            group_list: collomatique.GroupListSolveConfig(
                recompute=True, previous_values_as_objective=True
            ),
        },
    )
)
permuted = doc.colloscope.to_data()
permuted.group_lists[group_list.id][s0] = 1
permuted.group_lists[group_list.id][s1] = 0
for key, groups in list(permuted.interrogations.items()):
    permuted.interrogations[key] = {1 - g for g in groups}
assert anchored_gl_model.blame(permuted) == []

# ------------------------------------------------ 5. OnceLock cache, determinism & purity

first = default_model.blame(empty)
second = default_model.blame(empty)
third = default_model.blame(empty)
assert first == second == third

assert doc.can_undo is False
assert doc.can_redo is False
