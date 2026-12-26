//! Miscellaneous constraints and objectives in the IR:
//! - Incompatibilities (saturated & non-saturated, hard & soft)
//! - Daily / weekly interrogation count limits (hard & soft)
//! - Interrogation slot costs (objective only)

use std::collections::{BTreeSet, HashMap};

use collomatique_model_ir::{ExtraDef, LinExprBuilder, LinPred, NodeId, ObjectiveWeight};
use collomatique_state_colloscopes::IncompatLevel;
use collomatique_state_colloscopes::ids::{SlotId, SubjectId};
use collomatique_time::Weekday;

use crate::types::{ExtraVarName, PreferenceConstraint, StructuralConstraint};

use super::{BASE_WEIGHT, ColloscopeIrBuilder, IrBuildCtx, ObjectiveTag};

pub(super) fn build(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    build_incompats(ctx, builder);
    build_limits(ctx, builder);
    build_interrogation_cost(ctx, builder);
}

fn build_incompats(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    let checker_only = builder.is_checker_only();

    for (incompat_id, incompat) in ctx.params.incompats.incompat_map.iter() {
        let Some(subject) = ctx.params.subjects.find_subject(incompat.subject_id) else {
            continue;
        };

        let incompat_weeks =
            ctx.weeks_for_week_pattern(incompat.week_pattern_id, &subject.excluded_periods);
        let num_incompat_slots = incompat.slots.len();
        let minimum_free_slots = incompat.minimum_free_slots.get() as usize;

        for &(week, period_id, week_id) in &incompat_weeks {
            let Some(enrolled_students) = ctx
                .params
                .assignments
                .students(period_id, incompat.subject_id)
            else {
                continue;
            };

            for &student in enrolled_students {
                let level = ctx
                    .params
                    .incompats
                    .level_for(period_id, student, incompat_id)
                    .expect("incompat_id comes from incompat_map");

                match level {
                    IncompatLevel::NotEnforced => continue,
                    IncompatLevel::Hard => {
                        if num_incompat_slots == minimum_free_slots {
                            for incompat_swd in &incompat.slots {
                                let overlapping = ctx.params.overlapping_interrog_slots(
                                    &ctx.all_interrog_slots,
                                    incompat_swd,
                                    student,
                                    week_id,
                                );
                                for slot in overlapping {
                                    let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                                        student,
                                        slot,
                                        week,
                                    });
                                    let expr = builder.var_expr(id);
                                    builder.add_linear_constraint(
                                        LinPred::leq(expr, 0),
                                        StructuralConstraint::IncompatSaturated {
                                            student,
                                            incompat: incompat_id,
                                            subject: incompat.subject_id,
                                            week,
                                        }
                                        .into(),
                                    );
                                }
                            }
                        } else {
                            let mut lin = LinExprBuilder::with_capacity(num_incompat_slots);
                            for idx in 0..num_incompat_slots {
                                let id = builder.extra(ExtraVarName::StudentNotAtIncompatSlot {
                                    student,
                                    incompat: incompat_id,
                                    incompat_slot_index: idx,
                                    week,
                                });
                                lin.add_var(id);
                            }
                            let sum = builder.push_lin_expr(&lin);
                            builder.add_linear_constraint(
                                LinPred::geq(sum, minimum_free_slots as i64),
                                StructuralConstraint::IncompatNonSaturated {
                                    student,
                                    incompat: incompat_id,
                                    subject: incompat.subject_id,
                                    week,
                                    minimum_free_slots: incompat.minimum_free_slots.get(),
                                }
                                .into(),
                            );
                        }
                    }
                    IncompatLevel::Soft => {
                        if checker_only {
                            continue;
                        }
                        if num_incompat_slots == minimum_free_slots {
                            let mut overlapping_slots: BTreeSet<SlotId> = BTreeSet::new();
                            for incompat_swd in &incompat.slots {
                                overlapping_slots.extend(ctx.params.overlapping_interrog_slots(
                                    &ctx.all_interrog_slots,
                                    incompat_swd,
                                    student,
                                    week_id,
                                ));
                            }
                            if !overlapping_slots.is_empty() {
                                let mut lin =
                                    LinExprBuilder::with_capacity(overlapping_slots.len());
                                for slot in overlapping_slots {
                                    let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                                        student,
                                        slot,
                                        week,
                                    });
                                    lin.add_var(id);
                                }
                                let expr = builder.push_lin_expr(&lin);
                                builder.add_objective_tagged(
                                    ObjectiveWeight::integer(BASE_WEIGHT),
                                    expr,
                                    ObjectiveTag::Incompat,
                                );
                            }
                        } else {
                            // excess = max(0, minimum_free_slots - sum(StudentNotAtIncompatSlot))
                            let mut lin = LinExprBuilder::with_capacity(num_incompat_slots);
                            lin.add_const(minimum_free_slots as i64);
                            for idx in 0..num_incompat_slots {
                                let id = builder.extra(ExtraVarName::StudentNotAtIncompatSlot {
                                    student,
                                    incompat: incompat_id,
                                    incompat_slot_index: idx,
                                    week,
                                });
                                lin.sub_var(id);
                            }
                            let deficit = builder.push_lin_expr(&lin);
                            let excess_id = builder
                                .define_extra(
                                    ExtraVarName::IncompatExcess {
                                        student,
                                        incompat: incompat_id,
                                        week,
                                    },
                                    ExtraDef::MaxZero(deficit),
                                )
                                .expect("no duplicate IncompatExcess");
                            let obj_expr = builder.var_expr(excess_id);
                            builder.add_objective_tagged(
                                ObjectiveWeight::integer(BASE_WEIGHT),
                                obj_expr,
                                ObjectiveTag::Incompat,
                            );
                        }
                    }
                }
            }
        }
    }
}

fn build_limits(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    let checker_only = builder.is_checker_only();

    // Precompute duration-counted subjects and their per-slot weekdays.
    let mut counted_subjects: Vec<SubjectId> = Vec::new();
    let mut slot_weekday: HashMap<SlotId, Weekday> = HashMap::new();
    for subject_id in ctx.params.slots.subjects_with_slots() {
        let Some(subject) = ctx.params.subjects.find_subject(subject_id) else {
            continue;
        };
        let Some(params) = subject.parameters.interrogation_parameters.as_ref() else {
            continue;
        };
        if !params.take_duration_into_account {
            continue;
        }
        counted_subjects.push(subject_id);
        for (slot_id, slot_data) in ctx
            .params
            .slots
            .slots_for_subject(subject_id)
            .into_iter()
            .flatten()
        {
            slot_weekday.insert(*slot_id, slot_data.start_time.weekday);
        }
    }

    if counted_subjects.is_empty() {
        return;
    }

    let mut counted_slots: Vec<(SlotId, Weekday)> = Vec::new();
    let mut day_slots: Vec<SlotId> = Vec::new();

    for (student, student_data) in ctx.params.students.student_map.iter() {
        let limits = ctx.params.settings.limits_for(student);
        let max_per_day = limits
            .max_interrogations_per_day
            .as_ref()
            .filter(|sp| !checker_only || !sp.soft);
        let max_per_week = limits
            .interrogations_per_week_max
            .as_ref()
            .filter(|sp| !checker_only || !sp.soft);
        let min_per_week = limits
            .interrogations_per_week_min
            .as_ref()
            .filter(|sp| !checker_only || !sp.soft);

        if max_per_day.is_none() && max_per_week.is_none() && min_per_week.is_none() {
            continue;
        }

        for &(week, period) in &ctx.all_interrogation_weeks_with_period {
            if student_data.excluded_periods.contains(&period) {
                continue;
            }

            counted_slots.clear();
            for &subject_id in &counted_subjects {
                let enrolled = ctx
                    .params
                    .assignments
                    .students(period, subject_id)
                    .is_some_and(|students| students.contains(&student));
                if !enrolled {
                    continue;
                }
                for &slot_id in ctx.active_slots_for_subject_week(subject_id, week) {
                    if let Some(&day) = slot_weekday.get(&slot_id) {
                        counted_slots.push((slot_id, day));
                    }
                }
            }
            if counted_slots.is_empty() {
                continue;
            }

            if let Some(sp) = max_per_day {
                let max = sp.value.get();
                for day in Weekday::iter() {
                    day_slots.clear();
                    day_slots.extend(
                        counted_slots
                            .iter()
                            .filter(|(_, d)| *d == day)
                            .map(|(s, _)| *s),
                    );
                    if day_slots.is_empty() {
                        continue;
                    }
                    if sp.soft {
                        let mut lin = LinExprBuilder::with_capacity(day_slots.len());
                        lin.add_const(-i64::from(max));
                        for &slot in &day_slots {
                            let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                                student,
                                slot,
                                week,
                            });
                            lin.add_var(id);
                        }
                        let excess = builder.push_lin_expr(&lin);
                        let pen = builder
                            .define_extra(
                                ExtraVarName::LimitsMaxPerDayPenalty { student, week, day },
                                ExtraDef::MaxZero(excess),
                            )
                            .expect("no duplicate LimitsMaxPerDayPenalty");
                        let obj_expr = builder.var_expr(pen);
                        builder.add_objective_tagged(
                            ObjectiveWeight::integer(BASE_WEIGHT),
                            obj_expr,
                            ObjectiveTag::Limits,
                        );
                    } else {
                        let mut lin = LinExprBuilder::with_capacity(day_slots.len());
                        for &slot in &day_slots {
                            let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                                student,
                                slot,
                                week,
                            });
                            lin.add_var(id);
                        }
                        let sum = builder.push_lin_expr(&lin);
                        builder.add_linear_constraint(
                            LinPred::leq(sum, i64::from(max)),
                            PreferenceConstraint::MaxInterrogationsPerDay {
                                student,
                                week,
                                day,
                                max,
                            }
                            .into(),
                        );
                    }
                }
            }

            if let Some(sp) = max_per_week {
                let max = sp.value;
                if sp.soft {
                    let mut lin = LinExprBuilder::with_capacity(counted_slots.len());
                    lin.add_const(-i64::from(max));
                    for &(slot, _) in &counted_slots {
                        let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                            student,
                            slot,
                            week,
                        });
                        lin.add_var(id);
                    }
                    let excess = builder.push_lin_expr(&lin);
                    let pen = builder
                        .define_extra(
                            ExtraVarName::LimitsMaxPerWeekPenalty { student, week },
                            ExtraDef::MaxZero(excess),
                        )
                        .expect("no duplicate LimitsMaxPerWeekPenalty");
                    let obj_expr = builder.var_expr(pen);
                    builder.add_objective_tagged(
                        ObjectiveWeight::integer(BASE_WEIGHT),
                        obj_expr,
                        ObjectiveTag::Limits,
                    );
                } else {
                    let mut lin = LinExprBuilder::with_capacity(counted_slots.len());
                    for &(slot, _) in &counted_slots {
                        let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                            student,
                            slot,
                            week,
                        });
                        lin.add_var(id);
                    }
                    let sum = builder.push_lin_expr(&lin);
                    builder.add_linear_constraint(
                        LinPred::leq(sum, i64::from(max)),
                        PreferenceConstraint::MaxInterrogationsPerWeek { student, week, max }
                            .into(),
                    );
                }
            }

            if let Some(sp) = min_per_week {
                let min = sp.value;
                if sp.soft {
                    let mut lin = LinExprBuilder::with_capacity(counted_slots.len());
                    lin.add_const(i64::from(min));
                    for &(slot, _) in &counted_slots {
                        let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                            student,
                            slot,
                            week,
                        });
                        lin.sub_var(id);
                    }
                    let shortfall = builder.push_lin_expr(&lin);
                    let pen = builder
                        .define_extra(
                            ExtraVarName::LimitsMinPerWeekPenalty { student, week },
                            ExtraDef::MaxZero(shortfall),
                        )
                        .expect("no duplicate LimitsMinPerWeekPenalty");
                    let obj_expr = builder.var_expr(pen);
                    builder.add_objective_tagged(
                        ObjectiveWeight::integer(BASE_WEIGHT),
                        obj_expr,
                        ObjectiveTag::Limits,
                    );
                } else {
                    let mut lin = LinExprBuilder::with_capacity(counted_slots.len());
                    for &(slot, _) in &counted_slots {
                        let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                            student,
                            slot,
                            week,
                        });
                        lin.add_var(id);
                    }
                    let sum = builder.push_lin_expr(&lin);
                    builder.add_linear_constraint(
                        LinPred::geq(sum, i64::from(min)),
                        PreferenceConstraint::MinInterrogationsPerWeek { student, week, min }
                            .into(),
                    );
                }
            }
        }
    }
}

fn build_interrogation_cost(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    if builder.is_checker_only() {
        return;
    }

    let mut lin = LinExprBuilder::new();
    for subject_id in ctx.params.slots.subjects_with_slots() {
        if ctx.params.subjects.find_subject(subject_id).is_none() {
            continue;
        }
        for (slot_id, slot_data) in ctx
            .params
            .slots
            .slots_for_subject(subject_id)
            .into_iter()
            .flatten()
        {
            if slot_data.cost == 0 {
                continue;
            }
            let slot = *slot_id;
            let cost = i64::from(slot_data.cost);
            for &week in ctx.weeks_for_slot(slot) {
                if ctx.gii_vars_for(slot, week).is_empty() {
                    continue;
                }
                let has_groups = builder.extra(ExtraVarName::InterrogationHasGroups { slot, week });
                lin.add_term(NodeId::from(has_groups), cost);
            }
        }
    }

    if !lin.is_empty() {
        let expr = builder.push_lin_expr(&lin);
        builder.add_objective_tagged(ObjectiveWeight::ONE, expr, ObjectiveTag::InterrogationCost);
    }
}
