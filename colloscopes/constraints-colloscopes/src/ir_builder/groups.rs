//! Group-list constraints in the IR:
//! - Pure group-list filling constraints (`build_filling`):
//!   1. `StudentHasGroup` (`>= 1`, including `0 >= 1` on zero-group lists) and
//!      `StudentInAtMostOneGroup` (`<= 1`, when `groups` is non-empty).
//!   2. `StudentsPerGroupMin` (`Implies(GroupHasStudents, count >= min)`) and
//!      `StudentsPerGroupMax` (`count <= max`).
//!   3. `StudentsPerGroupForSubjectMin` (`Implies(GroupHasStudentsForSubject, count >= min)`)
//!      and `StudentsPerGroupForSubjectMax` (`count <= max`).
//!   4. `GroupFilledByAscendingOrder` (`GroupHasStudents(g) - GroupHasStudents(g+1) >= 0`).
//! - Schedule-coupled group constraint (`build_forbidden_groups`):
//!   5. `ForbiddenGroup` (`GroupInInterrogation - sum(StudentInGroup for enrolled) <= 0`).

use collomatique_model_ir::{BoolLit, LinExprBuilder, LinExprRef, LinPred, NodeId};
use collomatique_state_colloscopes::ids::GroupListId;

use crate::types::{
    ExtraVarName, PreferenceConstraint, ProgressiveConstraint, QualityConstraint,
    StructuralConstraint,
};

use super::{ColloscopeIrBuilder, IrBuildCtx};

/// Emit all 5 group constraint families into `builder`.
pub(super) fn build(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    build_filling(ctx, builder, None);
    build_forbidden_groups(ctx, builder);
}

/// Emit ONLY the 4 pure group-list filling constraint families (everything except
/// `ForbiddenGroup`). When `only_group_list` is `Some(gl_id)`, only that list is built.
pub(super) fn build_filling(
    ctx: &IrBuildCtx<'_>,
    builder: &mut ColloscopeIrBuilder,
    only_group_list: Option<GroupListId>,
) {
    build_students_have_groups(ctx, builder, only_group_list);
    build_students_per_group(ctx, builder, only_group_list);
    build_students_per_group_for_subject(ctx, builder, only_group_list);
    build_groups_filled_by_ascending_order(ctx, builder, only_group_list);
}

fn target_group_lists(
    ctx: &IrBuildCtx<'_>,
    only_group_list: Option<GroupListId>,
) -> Vec<GroupListId> {
    match only_group_list {
        Some(gl_id) => {
            if ctx.params.group_lists.group_list_map.contains(&gl_id) {
                vec![gl_id]
            } else {
                Vec::new()
            }
        }
        None => ctx.params.group_lists.group_list_map.keys().collect(),
    }
}

fn build_students_have_groups(
    ctx: &IrBuildCtx<'_>,
    builder: &mut ColloscopeIrBuilder,
    only_group_list: Option<GroupListId>,
) {
    for gl_id in target_group_lists(ctx, only_group_list) {
        let groups = ctx.groups_for_group_list(gl_id);
        for &student in ctx.concerned_students(gl_id) {
            if groups.is_empty() {
                // Zero-group list: deliberately emit `0 >= 1` blamed on `StudentHasGroup`.
                builder.add_linear_constraint(
                    LinPred::geq(LinExprRef::ZERO, 1),
                    StructuralConstraint::StudentHasGroup {
                        student,
                        group_list: gl_id,
                    }
                    .into(),
                );
            } else {
                let sig_vars = ctx.sig_vars_for(gl_id, student);
                let sum = builder.sum_expr(sig_vars.iter().map(|&id| NodeId::from(id)));
                builder.add_linear_constraint(
                    LinPred::leq(sum, 1),
                    StructuralConstraint::StudentInAtMostOneGroup {
                        student,
                        group_list: gl_id,
                    }
                    .into(),
                );
                builder.add_linear_constraint(
                    LinPred::geq(sum, 1),
                    StructuralConstraint::StudentHasGroup {
                        student,
                        group_list: gl_id,
                    }
                    .into(),
                );
            }
        }
    }
}

fn build_students_per_group(
    ctx: &IrBuildCtx<'_>,
    builder: &mut ColloscopeIrBuilder,
    only_group_list: Option<GroupListId>,
) {
    for gl_id in target_group_lists(ctx, only_group_list) {
        let Some(gl) = ctx.params.group_lists.group_list_map.get(&gl_id) else {
            continue;
        };
        let min_students = gl.params().students_per_group.start().get();
        let max_students = gl.params().students_per_group.end().get();
        let students = ctx.concerned_students(gl_id);

        for &group in ctx.groups_for_group_list(gl_id) {
            let g_idx = group.index();
            let count = if students.is_empty() {
                LinExprRef::ZERO
            } else {
                builder.sum_expr(
                    students
                        .iter()
                        .map(|&s| NodeId::from(ctx.sig_var(gl_id, s, g_idx))),
                )
            };

            let group_has = builder.extra(ExtraVarName::GroupHasStudents {
                group_list: gl_id,
                group,
            });
            builder.add_implies_constraint(
                BoolLit::Pos(group_has.into()),
                LinPred::geq(count, i64::from(min_students)),
                ProgressiveConstraint::StudentsPerGroupMin {
                    group_list: gl_id,
                    group,
                    min_students,
                }
                .into(),
            );

            builder.add_linear_constraint(
                LinPred::leq(count, i64::from(max_students)),
                QualityConstraint::StudentsPerGroupMax {
                    group_list: gl_id,
                    group,
                    max_students,
                }
                .into(),
            );
        }
    }
}

fn build_students_per_group_for_subject(
    ctx: &IrBuildCtx<'_>,
    builder: &mut ColloscopeIrBuilder,
    only_group_list: Option<GroupListId>,
) {
    for ((period, subject), &gl_id) in ctx.params.group_lists.subjects_associations.iter() {
        if only_group_list.is_some_and(|only| only != gl_id) {
            continue;
        }
        let Some(interrog_params) = ctx.subject_interrogation_params(subject) else {
            continue;
        };
        if !ctx.params.group_lists.group_list_map.contains(&gl_id) {
            continue;
        }
        let min_students = interrog_params.students_per_group.start().get();
        let max_students = interrog_params.students_per_group.end().get();
        let students = ctx.students_for_subject_period_group_list(gl_id, subject, period);

        for &group in ctx.groups_for_group_list(gl_id) {
            let g_idx = group.index();
            let count = if students.is_empty() {
                LinExprRef::ZERO
            } else {
                builder.sum_expr(
                    students
                        .iter()
                        .map(|&s| NodeId::from(ctx.sig_var(gl_id, s, g_idx))),
                )
            };

            let group_has = builder.extra(ExtraVarName::GroupHasStudentsForSubject {
                group_list: gl_id,
                group,
                subject,
                period,
            });
            builder.add_implies_constraint(
                BoolLit::Pos(group_has.into()),
                LinPred::geq(count, i64::from(min_students)),
                ProgressiveConstraint::StudentsPerGroupForSubjectMin {
                    group_list: gl_id,
                    group,
                    subject,
                    period,
                    min_students,
                }
                .into(),
            );

            builder.add_linear_constraint(
                LinPred::leq(count, i64::from(max_students)),
                QualityConstraint::StudentsPerGroupForSubjectMax {
                    group_list: gl_id,
                    group,
                    subject,
                    period,
                    max_students,
                }
                .into(),
            );
        }
    }
}

fn build_groups_filled_by_ascending_order(
    ctx: &IrBuildCtx<'_>,
    builder: &mut ColloscopeIrBuilder,
    only_group_list: Option<GroupListId>,
) {
    for gl_id in target_group_lists(ctx, only_group_list) {
        let groups = ctx.groups_for_group_list(gl_id);
        if groups.len() < 2 {
            continue;
        }
        for &group in &groups[..groups.len() - 1] {
            let current = builder.extra(ExtraVarName::GroupHasStudents {
                group_list: gl_id,
                group,
            });
            let next = builder.extra(ExtraVarName::GroupHasStudents {
                group_list: gl_id,
                group: group.next().expect("not the last group"),
            });
            let expr = builder.lin_expr([(current.into(), 1), (next.into(), -1)], 0);
            builder.add_linear_constraint(
                LinPred::geq(expr, 0),
                PreferenceConstraint::GroupFilledByAscendingOrder {
                    group_list: gl_id,
                    group,
                }
                .into(),
            );
        }
    }
}

fn build_forbidden_groups(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    for subject_id in ctx.params.slots.subjects_with_slots() {
        if ctx.params.subjects.find_subject(subject_id).is_none() {
            continue;
        }
        for (slot_id, _slot_data) in ctx
            .params
            .slots
            .slots_for_subject(subject_id)
            .into_iter()
            .flatten()
        {
            let slot = *slot_id;
            for &week in ctx.weeks_for_slot(slot) {
                let Some(gl_id) = ctx.group_list_for_interrogation(subject_id, week) else {
                    continue;
                };
                if !ctx.params.group_lists.group_list_map.contains(&gl_id) {
                    continue;
                }
                let (period, _) = ctx.week_to_period(week).unwrap();
                let students =
                    ctx.students_for_subject_period_group_list(gl_id, subject_id, period);
                let gii_vars = ctx.gii_vars_for(slot, week);

                let mut lin = LinExprBuilder::with_capacity(students.len() + 1);
                for &group in ctx.groups_for_group_list(gl_id) {
                    let g_idx = group.index();
                    lin.clear();
                    lin.add_var(gii_vars[g_idx]);
                    for &student in &students {
                        lin.sub_var(ctx.sig_var(gl_id, student, g_idx));
                    }
                    let expr = builder.push_lin_expr(&lin);
                    builder.add_linear_constraint(
                        LinPred::leq(expr, 0),
                        StructuralConstraint::ForbiddenGroup {
                            group_list: gl_id,
                            group,
                            slot,
                            week,
                            subject: subject_id,
                        }
                        .into(),
                    );
                }
            }
        }
    }
}
