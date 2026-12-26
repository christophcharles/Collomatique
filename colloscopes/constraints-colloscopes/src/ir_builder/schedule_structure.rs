//! Schedule-structure constraints in the IR:
//! - `GroupCountPerInterrogationMin` / `GroupCountPerInterrogationMax`
//! - `OneInterrogationAtOnce`

use collomatique_model_ir::{BoolLit, LinPred, NodeId};

use crate::ids::GlobalWeek;
use crate::types::{ExtraVarName, ProgressiveConstraint, QualityConstraint, StructuralConstraint};

use super::{ColloscopeIrBuilder, IrBuildCtx};

pub(super) fn build(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    build_group_count_per_interrogation(ctx, builder);
    build_one_interrogation_at_once(ctx, builder);
}

fn build_group_count_per_interrogation(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    for subject_id in ctx.params.slots.subjects_with_slots() {
        let Some(subject) = ctx.params.subjects.find_subject(subject_id) else {
            continue;
        };
        let Some(params) = subject.parameters.interrogation_parameters.as_ref() else {
            continue;
        };
        let min_groups = params.groups_per_interrogation.start().get();
        let max_groups = params.groups_per_interrogation.end().get();

        for (slot_id, _slot_data) in ctx
            .params
            .slots
            .slots_for_subject(subject_id)
            .into_iter()
            .flatten()
        {
            let slot = *slot_id;
            for &week in ctx.weeks_for_slot(slot) {
                let gii_vars = ctx.gii_vars_for(slot, week);
                if gii_vars.is_empty() {
                    continue;
                }
                let sum = builder.sum_expr(gii_vars.iter().map(|&id| NodeId::from(id)));
                let has_groups = builder.extra(ExtraVarName::InterrogationHasGroups { slot, week });
                builder.add_implies_constraint(
                    BoolLit::Pos(has_groups.into()),
                    LinPred::geq(sum, i64::from(min_groups)),
                    ProgressiveConstraint::GroupCountPerInterrogationMin {
                        slot,
                        week,
                        min_groups,
                    }
                    .into(),
                );
                builder.add_linear_constraint(
                    LinPred::leq(sum, i64::from(max_groups)),
                    QualityConstraint::GroupCountPerInterrogationMax {
                        slot,
                        week,
                        max_groups,
                    }
                    .into(),
                );
            }
        }
    }
}

fn build_one_interrogation_at_once(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    let slots = &ctx.all_interrog_slots;

    for i in 0..slots.len() {
        for j in (i + 1)..slots.len() {
            let a = &slots[i];
            let b = &slots[j];

            if !a.window.overlaps_with(&b.window) {
                continue;
            }

            let weeks_a = ctx.weeks_for_slot(a.slot_id);
            let weeks_b = ctx.weeks_for_slot(b.slot_id);

            // Both week slices are sorted ascending; two-pointer intersection avoids allocations.
            let mut ia = 0usize;
            let mut ib = 0usize;
            while ia < weeks_a.len() && ib < weeks_b.len() {
                match weeks_a[ia].cmp(&weeks_b[ib]) {
                    std::cmp::Ordering::Less => ia += 1,
                    std::cmp::Ordering::Greater => ib += 1,
                    std::cmp::Ordering::Equal => {
                        let week: GlobalWeek = weeks_a[ia];
                        ia += 1;
                        ib += 1;

                        let Some((period_id, _)) = ctx.week_to_period(week) else {
                            continue;
                        };
                        let (Some(enrolled_a), Some(enrolled_b)) = (
                            ctx.params.assignments.students(period_id, a.subject_id),
                            ctx.params.assignments.students(period_id, b.subject_id),
                        ) else {
                            continue;
                        };

                        for &student in enrolled_a.intersection(enrolled_b) {
                            if !ctx.params.students.student_map.contains(&student) {
                                continue;
                            }
                            let ea = builder.extra(ExtraVarName::StudentAtInterrogation {
                                student,
                                slot: a.slot_id,
                                week,
                            });
                            let eb = builder.extra(ExtraVarName::StudentAtInterrogation {
                                student,
                                slot: b.slot_id,
                                week,
                            });
                            let sum = builder.lin_expr([(ea.into(), 1), (eb.into(), 1)], 0);
                            builder.add_linear_constraint(
                                LinPred::leq(sum, 1),
                                StructuralConstraint::OneInterrogationAtOnce {
                                    student,
                                    slot_a: a.slot_id,
                                    slot_b: b.slot_id,
                                    week,
                                }
                                .into(),
                            );
                        }
                    }
                }
            }
        }
    }
}
