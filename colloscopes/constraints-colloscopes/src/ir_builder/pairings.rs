//! Subject-pairing and slot-pairing constraints (hard and soft) in the IR.
//!
//! Preserves the exact `Linear` forms of the legacy builders (including the
//! `is_at_most_once_per_week` / `max_groups == 1` branches for `(true, false)`),
//! ensuring identical feasibility AND identical soft-penalty magnitudes.

use collomatique_model_ir::{ExtraDef, LinExprBuilder, LinPred, ObjectiveWeight};
use collomatique_state_colloscopes::ids::{PairingRuleId, SlotId, StudentId, SubjectId};

use crate::ids::GlobalWeek;
use crate::types::{
    ExtraVarName, PreferenceConstraint, ProgressiveConstraint, StructuralConstraint,
};

use super::{BASE_WEIGHT, ColloscopeIrBuilder, IrBuildCtx, ObjectiveTag};

pub(super) fn build(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    build_subject_pairings(ctx, builder);
    build_slot_pairings(ctx, builder);
}

fn add_student_slots(
    builder: &mut ColloscopeIrBuilder,
    lin: &mut LinExprBuilder,
    student: StudentId,
    slots: &[SlotId],
    week: GlobalWeek,
    coeff: i64,
) {
    for &slot in slots {
        let id = builder.extra(ExtraVarName::StudentAtInterrogation {
            student,
            slot,
            week,
        });
        lin.add_term(id, coeff);
    }
}

fn build_subject_pairings(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    for (rule_id, rule) in ctx.params.pairings.pairing_rule_map.iter() {
        let ant_subject = rule.antecedent().subject_id;
        let con_subject = rule.consequent().subject_id;

        let Some(ant_subj) = ctx.params.subjects.find_subject(ant_subject) else {
            continue;
        };
        let Some(con_subj) = ctx.params.subjects.find_subject(con_subject) else {
            continue;
        };

        let is_soft = rule.soft();
        if is_soft && builder.is_checker_only() {
            continue;
        }

        let ant_should_have = rule.antecedent().should_have;
        let con_should_have = rule.consequent().should_have;
        let ant_at_most_once = ctx.is_at_most_once_per_week(ant_subject);

        for &(period_id, global_week_offset, period_len) in &ctx.period_ranges {
            if rule.excluded_periods().contains(&period_id)
                || ant_subj.excluded_periods.contains(&period_id)
                || con_subj.excluded_periods.contains(&period_id)
            {
                continue;
            }

            let (Some(ant_set), Some(con_set)) = (
                ctx.params.assignments.students(period_id, ant_subject),
                ctx.params.assignments.students(period_id, con_subject),
            ) else {
                continue;
            };

            let both_students: Vec<StudentId> = ant_set.intersection(con_set).copied().collect();
            if both_students.is_empty() {
                continue;
            }

            for local_idx in 0..period_len {
                let week = GlobalWeek(global_week_offset + local_idx);
                if !ctx.walk_weeks[week.0].2 {
                    continue;
                }

                let ant_slots = ctx.active_slots_for_subject_week(ant_subject, week);
                let con_slots = ctx.active_slots_for_subject_week(con_subject, week);
                if ant_slots.is_empty() || con_slots.is_empty() {
                    continue;
                }

                for &student in &both_students {
                    emit_subject_pairing(
                        builder,
                        rule_id,
                        student,
                        ant_subject,
                        ant_slots,
                        con_slots,
                        ant_should_have,
                        con_should_have,
                        ant_at_most_once,
                        week,
                        is_soft,
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_subject_pairing(
    builder: &mut ColloscopeIrBuilder,
    rule_id: PairingRuleId,
    student: StudentId,
    ant_subject: SubjectId,
    ant_slots: &[SlotId],
    con_slots: &[SlotId],
    ant_should_have: bool,
    con_should_have: bool,
    ant_at_most_once: bool,
    week: GlobalWeek,
    is_soft: bool,
) {
    let mut lin = LinExprBuilder::with_capacity(ant_slots.len() + con_slots.len());

    match (ant_should_have, con_should_have) {
        (true, true) => {
            // ant_expr - max_ant * con_expr <= 0
            let max_ant = ant_slots.len() as i64;
            add_student_slots(builder, &mut lin, student, ant_slots, week, 1);
            add_student_slots(builder, &mut lin, student, con_slots, week, -max_ant);
            let expr = builder.push_lin_expr(&lin);
            if is_soft {
                let pen = builder
                    .define_extra(
                        ExtraVarName::PairingsPenalty {
                            rule: rule_id,
                            student,
                            week,
                        },
                        ExtraDef::MaxZero(expr),
                    )
                    .expect("no duplicate PairingsPenalty");
                let obj_expr = builder.var_expr(pen);
                builder.add_objective_tagged(
                    ObjectiveWeight::integer(BASE_WEIGHT),
                    obj_expr,
                    ObjectiveTag::SubjectPairing,
                );
            } else {
                builder.add_linear_constraint(
                    LinPred::leq(expr, 0),
                    PreferenceConstraint::PairingHavingImpliesHaving {
                        student,
                        week,
                        rule: rule_id,
                    }
                    .into(),
                );
            }
        }
        (true, false) => {
            // con_expr <= max_con * (1 - ant_term)  <=>  con_expr + max_con * ant_term <= max_con
            let max_con = con_slots.len() as i64;
            add_student_slots(builder, &mut lin, student, con_slots, week, 1);
            if ant_at_most_once {
                add_student_slots(builder, &mut lin, student, ant_slots, week, max_con);
            } else {
                let reif = builder.extra(ExtraVarName::StudentHasInterrogationIn {
                    student,
                    subject: ant_subject,
                    week,
                });
                lin.add_term(reif, max_con);
            }
            if is_soft {
                lin.add_const(-max_con);
                let excess = builder.push_lin_expr(&lin);
                let pen = builder
                    .define_extra(
                        ExtraVarName::PairingsPenalty {
                            rule: rule_id,
                            student,
                            week,
                        },
                        ExtraDef::MaxZero(excess),
                    )
                    .expect("no duplicate PairingsPenalty");
                let obj_expr = builder.var_expr(pen);
                builder.add_objective_tagged(
                    ObjectiveWeight::integer(BASE_WEIGHT),
                    obj_expr,
                    ObjectiveTag::SubjectPairing,
                );
            } else {
                let expr = builder.push_lin_expr(&lin);
                builder.add_linear_constraint(
                    LinPred::leq(expr, max_con),
                    PreferenceConstraint::PairingHavingImpliesNotHaving {
                        student,
                        week,
                        rule: rule_id,
                    }
                    .into(),
                );
            }
        }
        (false, true) => {
            // ant_expr + con_expr >= 1  (soft violation: max(0, 1 - ant_expr - con_expr))
            if is_soft {
                lin.add_const(1);
                add_student_slots(builder, &mut lin, student, ant_slots, week, -1);
                add_student_slots(builder, &mut lin, student, con_slots, week, -1);
                let excess = builder.push_lin_expr(&lin);
                let pen = builder
                    .define_extra(
                        ExtraVarName::PairingsPenalty {
                            rule: rule_id,
                            student,
                            week,
                        },
                        ExtraDef::MaxZero(excess),
                    )
                    .expect("no duplicate PairingsPenalty");
                let obj_expr = builder.var_expr(pen);
                builder.add_objective_tagged(
                    ObjectiveWeight::integer(BASE_WEIGHT),
                    obj_expr,
                    ObjectiveTag::SubjectPairing,
                );
            } else {
                add_student_slots(builder, &mut lin, student, ant_slots, week, 1);
                add_student_slots(builder, &mut lin, student, con_slots, week, 1);
                let expr = builder.push_lin_expr(&lin);
                builder.add_linear_constraint(
                    LinPred::geq(expr, 1),
                    PreferenceConstraint::PairingNotHavingImpliesHaving {
                        student,
                        week,
                        rule: rule_id,
                    }
                    .into(),
                );
            }
        }
        (false, false) => {
            // con_expr - max_con * ant_expr <= 0
            let max_con = con_slots.len() as i64;
            add_student_slots(builder, &mut lin, student, con_slots, week, 1);
            add_student_slots(builder, &mut lin, student, ant_slots, week, -max_con);
            let expr = builder.push_lin_expr(&lin);
            if is_soft {
                let pen = builder
                    .define_extra(
                        ExtraVarName::PairingsPenalty {
                            rule: rule_id,
                            student,
                            week,
                        },
                        ExtraDef::MaxZero(expr),
                    )
                    .expect("no duplicate PairingsPenalty");
                let obj_expr = builder.var_expr(pen);
                builder.add_objective_tagged(
                    ObjectiveWeight::integer(BASE_WEIGHT),
                    obj_expr,
                    ObjectiveTag::SubjectPairing,
                );
            } else {
                builder.add_linear_constraint(
                    LinPred::leq(expr, 0),
                    PreferenceConstraint::PairingNotHavingImpliesNotHaving {
                        student,
                        week,
                        rule: rule_id,
                    }
                    .into(),
                );
            }
        }
    }
}

fn build_slot_pairings(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    for (rule_id, rule) in ctx.params.slot_pairings.slot_pairing_rule_map.iter() {
        let ant_slot_id = rule.antecedent().slot_id;
        let con_slot_id = rule.consequent().slot_id;

        let Some((subject_id, _)) = ctx.params.slots.find_slot_subject_and_position(ant_slot_id)
        else {
            continue;
        };
        if ctx.params.subjects.find_subject(subject_id).is_none() {
            continue;
        }
        let Some(params) = ctx.subject_interrogation_params(subject_id) else {
            continue;
        };
        let max_groups = i64::from(params.groups_per_interrogation.end().get());

        if ctx.params.slots.find_slot(ant_slot_id).is_none() {
            continue;
        }
        let Some((con_subject_id, _)) = ctx.params.slots.find_slot_with_subject(con_slot_id) else {
            continue;
        };
        if con_subject_id != subject_id {
            continue;
        }

        let is_soft = rule.soft();
        if is_soft && builder.is_checker_only() {
            continue;
        }

        let rule_excluded = rule.excluded_periods();
        let weeks_ant = ctx.weeks_for_slot(ant_slot_id);
        let weeks_con = ctx.weeks_for_slot(con_slot_id);

        let ant_should_have = rule.antecedent().should_have;
        let con_should_have = rule.consequent().should_have;

        let mut ia = 0usize;
        let mut ic = 0usize;
        while ia < weeks_ant.len() && ic < weeks_con.len() {
            match weeks_ant[ia].cmp(&weeks_con[ic]) {
                std::cmp::Ordering::Less => ia += 1,
                std::cmp::Ordering::Greater => ic += 1,
                std::cmp::Ordering::Equal => {
                    let week = weeks_ant[ia];
                    ia += 1;
                    ic += 1;

                    let kept = ctx
                        .week_to_period(week)
                        .is_some_and(|(period, _)| !rule_excluded.contains(&period));
                    if !kept {
                        continue;
                    }

                    let ant_gii = ctx.gii_vars_for(ant_slot_id, week);
                    let con_gii = ctx.gii_vars_for(con_slot_id, week);
                    if ant_gii.is_empty() {
                        continue;
                    }

                    let mut lin = LinExprBuilder::with_capacity(ant_gii.len() + con_gii.len());

                    match (ant_should_have, con_should_have) {
                        (true, true) => {
                            // ant_count - max_groups * con_count <= 0
                            for &id in ant_gii {
                                lin.add_var(id);
                            }
                            for &id in con_gii {
                                lin.add_term(id, -max_groups);
                            }
                            let expr = builder.push_lin_expr(&lin);
                            if is_soft {
                                let pen = builder
                                    .define_extra(
                                        ExtraVarName::SlotPairingsPenalty {
                                            rule: rule_id,
                                            week,
                                        },
                                        ExtraDef::MaxZero(expr),
                                    )
                                    .expect("no duplicate SlotPairingsPenalty");
                                let obj_expr = builder.var_expr(pen);
                                builder.add_objective_tagged(
                                    ObjectiveWeight::integer(BASE_WEIGHT),
                                    obj_expr,
                                    ObjectiveTag::SlotPairing,
                                );
                            } else {
                                builder.add_linear_constraint(
                                    LinPred::leq(expr, 0),
                                    ProgressiveConstraint::SlotPairingUsedImpliesUsed {
                                        rule: rule_id,
                                        week,
                                    }
                                    .into(),
                                );
                            }
                        }
                        (true, false) => {
                            // con_count <= max_groups * (1 - ant_term)
                            // <=> con_count + max_groups * ant_term <= max_groups
                            for &id in con_gii {
                                lin.add_var(id);
                            }
                            if max_groups == 1 {
                                for &id in ant_gii {
                                    lin.add_term(id, max_groups);
                                }
                            } else {
                                let has_groups =
                                    builder.extra(ExtraVarName::InterrogationHasGroups {
                                        slot: ant_slot_id,
                                        week,
                                    });
                                lin.add_term(has_groups, max_groups);
                            }
                            if is_soft {
                                lin.add_const(-max_groups);
                                let excess = builder.push_lin_expr(&lin);
                                let pen = builder
                                    .define_extra(
                                        ExtraVarName::SlotPairingsPenalty {
                                            rule: rule_id,
                                            week,
                                        },
                                        ExtraDef::MaxZero(excess),
                                    )
                                    .expect("no duplicate SlotPairingsPenalty");
                                let obj_expr = builder.var_expr(pen);
                                builder.add_objective_tagged(
                                    ObjectiveWeight::integer(BASE_WEIGHT),
                                    obj_expr,
                                    ObjectiveTag::SlotPairing,
                                );
                            } else {
                                let expr = builder.push_lin_expr(&lin);
                                builder.add_linear_constraint(
                                    LinPred::leq(expr, max_groups),
                                    StructuralConstraint::SlotPairingUsedImpliesNotUsed {
                                        rule: rule_id,
                                        week,
                                    }
                                    .into(),
                                );
                            }
                        }
                        (false, true) => {
                            // ant_count + con_count >= 1
                            // (soft violation: max(0, 1 - ant_count - con_count))
                            if is_soft {
                                lin.add_const(1);
                                for &id in ant_gii {
                                    lin.sub_var(id);
                                }
                                for &id in con_gii {
                                    lin.sub_var(id);
                                }
                                let excess = builder.push_lin_expr(&lin);
                                let pen = builder
                                    .define_extra(
                                        ExtraVarName::SlotPairingsPenalty {
                                            rule: rule_id,
                                            week,
                                        },
                                        ExtraDef::MaxZero(excess),
                                    )
                                    .expect("no duplicate SlotPairingsPenalty");
                                let obj_expr = builder.var_expr(pen);
                                builder.add_objective_tagged(
                                    ObjectiveWeight::integer(BASE_WEIGHT),
                                    obj_expr,
                                    ObjectiveTag::SlotPairing,
                                );
                            } else {
                                for &id in ant_gii {
                                    lin.add_var(id);
                                }
                                for &id in con_gii {
                                    lin.add_var(id);
                                }
                                let expr = builder.push_lin_expr(&lin);
                                builder.add_linear_constraint(
                                    LinPred::geq(expr, 1),
                                    ProgressiveConstraint::SlotPairingNotUsedImpliesUsed {
                                        rule: rule_id,
                                        week,
                                    }
                                    .into(),
                                );
                            }
                        }
                        (false, false) => {
                            // con_count - max_groups * ant_count <= 0
                            for &id in con_gii {
                                lin.add_var(id);
                            }
                            for &id in ant_gii {
                                lin.add_term(id, -max_groups);
                            }
                            let expr = builder.push_lin_expr(&lin);
                            if is_soft {
                                let pen = builder
                                    .define_extra(
                                        ExtraVarName::SlotPairingsPenalty {
                                            rule: rule_id,
                                            week,
                                        },
                                        ExtraDef::MaxZero(expr),
                                    )
                                    .expect("no duplicate SlotPairingsPenalty");
                                let obj_expr = builder.var_expr(pen);
                                builder.add_objective_tagged(
                                    ObjectiveWeight::integer(BASE_WEIGHT),
                                    obj_expr,
                                    ObjectiveTag::SlotPairing,
                                );
                            } else {
                                builder.add_linear_constraint(
                                    LinPred::leq(expr, 0),
                                    StructuralConstraint::SlotPairingNotUsedImpliesNotUsed {
                                        rule: rule_id,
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
}
