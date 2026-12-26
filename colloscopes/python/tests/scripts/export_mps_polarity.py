import collomatique

# `source` is a two-period fixture with cross-period constraints, current
# interrogations, and a group list. Fixing period 0 with `use_current_values`
# and objectifying cross-period constraints exercises polarity-aware direct IR
# lowering (MaxZero penalties under PosOnly polarity) alongside L1 anchors.
doc = collomatique.load(source)

periods = list(doc.periods)
p0, p1 = periods[0], periods[1]
group_list = next(iter(doc.group_lists))

config = collomatique.ColloscopeSolveConfig(
    periods={
        p0: collomatique.PeriodSolveConfig(recompute=False, use_current_values=True),
        p1: collomatique.PeriodSolveConfig(recompute=True, use_current_values=True),
    },
    group_lists={
        group_list: collomatique.GroupListSolveConfig(
            recompute=True,
            previous_values_as_objective=True,
        ),
    },
    objectify_cross_fixed_period=1000.0,
    l1_anchor_weight=500.0,
)

model = doc.build_colloscope_model(config)
model.export_mps(full_target)
model.export_mps(checker_target, checker=True)
