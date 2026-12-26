//! Balancing constraints and soft objectives in the IR:
//! - Hard & soft `avoid_twice_in_a_row` (windowed & recursive `IsLastTeacherSeen`)
//! - `year_teacher_rotation`
//! - Hard & soft `teacher_rotation` (windowed upper bounds & soft L1 cumulative ramp)
//! - Hard & soft `slot_rotation` (windowed upper bounds & soft L1 cumulative ramp)
//! - `period_teacher_rotation`

use std::collections::BTreeSet;

use collomatique_model_ir::{
    BoolLit, ConstraintExpr, ExtraDef, LinExprBuilder, LinPred, ObjectiveWeight,
};
use collomatique_state_colloscopes::ids::{SlotId, SubjectId, TeacherId};
use collomatique_state_colloscopes::subjects::SubjectPeriodicity;

use crate::ids::GlobalWeek;
use crate::types::{ExtraVarName, InfeasibleConstraint, PreferenceConstraint};

use super::{
    BASE_WEIGHT, ColloscopeIrBuilder, IrBuildCtx, ObjectiveTag, count_interrogations_expr,
    slice_pairs_in_range,
};

const ENABLE_RECURSIVE_SOFT_AVOID_TWICE: bool = true;

pub(super) fn build(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    build_avoid_twice_in_a_row_hard(ctx, builder);
    build_avoid_twice_in_a_row_soft(ctx, builder);
    build_year_rotation(ctx, builder);
    build_teacher_rotation(ctx, builder);
    build_slot_rotation(ctx, builder);
    build_period_rotation(ctx, builder);
}

// ---------------------------------------------------------------------------
// Shared balancing helpers
// ---------------------------------------------------------------------------

fn teachers_for_subject(ctx: &IrBuildCtx<'_>, subject_id: SubjectId) -> BTreeSet<TeacherId> {
    let Some(subject_slots) = ctx.params.slots.slots_for_subject(subject_id) else {
        return BTreeSet::new();
    };
    subject_slots
        .map(|(_, slot_data)| slot_data.teacher_id)
        .collect()
}

fn slot_week_pairs_for_teacher(
    all_pairs_sorted: &[(SlotId, GlobalWeek)],
    ctx: &IrBuildCtx<'_>,
    subject_id: SubjectId,
    teacher_id: TeacherId,
) -> Vec<(SlotId, GlobalWeek)> {
    let Some(subject_slots) = ctx.params.slots.slots_for_subject(subject_id) else {
        return Vec::new();
    };
    let teacher_slots: BTreeSet<SlotId> = subject_slots
        .filter(|(_, slot_data)| slot_data.teacher_id == teacher_id)
        .map(|(slot_id, _)| *slot_id)
        .collect();
    all_pairs_sorted
        .iter()
        .filter(|(slot_id, _)| teacher_slots.contains(slot_id))
        .copied()
        .collect()
}

fn slot_week_pairs_for_slot(
    all_pairs_sorted: &[(SlotId, GlobalWeek)],
    slot_id: SlotId,
) -> Vec<(SlotId, GlobalWeek)> {
    all_pairs_sorted
        .iter()
        .filter(|(s, _)| *s == slot_id)
        .copied()
        .collect()
}

/// Distinct active weeks present in a week-sorted `(SlotId, GlobalWeek)` slice.
fn subject_active_weeks(sorted_pairs: &[(SlotId, GlobalWeek)]) -> Vec<GlobalWeek> {
    let mut weeks = Vec::new();
    for &(_, week) in sorted_pairs {
        if weeks.last() != Some(&week) {
            weeks.push(week);
        }
    }
    weeks
}

fn rolling_windows(
    active_weeks: &[GlobalWeek],
    window_size: usize,
    step_size: usize,
) -> Vec<(GlobalWeek, GlobalWeek)> {
    let mut windows = Vec::new();
    let mut i = 0;
    while i + window_size <= active_weeks.len() {
        windows.push((active_weeks[i], active_weeks[i + window_size - 1]));
        i += step_size;
    }
    windows
}

fn year_interrogation_count(ctx: &IrBuildCtx<'_>, subject_id: SubjectId) -> Option<u32> {
    let params = ctx.subject_interrogation_params(subject_id)?;
    match &params.periodicity {
        SubjectPeriodicity::AmountInYear {
            interrogation_count_in_year,
            ..
        } => Some(*interrogation_count_in_year.end()),
        SubjectPeriodicity::AmountForEveryArbitraryBlock { blocks, .. } => Some(
            blocks
                .iter()
                .map(|b| *b.interrogation_count_in_block.end())
                .sum(),
        ),
        SubjectPeriodicity::ExactlyPeriodic {
            periodicity_in_weeks,
        } => {
            ctx.params.subjects.find_subject(subject_id)?;
            let pairs = ctx.slot_week_pairs_for_subject(subject_id);
            let n = subject_active_weeks(pairs).len() as u32;
            let p = periodicity_in_weeks.get();
            Some(n.div_ceil(p))
        }
        SubjectPeriodicity::OnceForEveryBlockOfWeeks {
            weeks_per_block, ..
        } => {
            ctx.params.subjects.find_subject(subject_id)?;
            let pairs = ctx.slot_week_pairs_for_subject(subject_id);
            let n = subject_active_weeks(pairs).len() as u32;
            let b = weeks_per_block.get();
            Some(n.div_ceil(b))
        }
    }
}

fn generate_rotation_windows(
    active_weeks: &[GlobalWeek],
    last_week: GlobalWeek,
    periodicity: &SubjectPeriodicity,
) -> Vec<(GlobalWeek, GlobalWeek, u32)> {
    let total = active_weeks.len();
    match periodicity {
        SubjectPeriodicity::AmountInYear {
            interrogation_count_in_year,
            ..
        } => {
            let nb_interr = *interrogation_count_in_year.end();
            if nb_interr == 0 {
                return Vec::new();
            }
            vec![(GlobalWeek(0), last_week, nb_interr)]
        }
        SubjectPeriodicity::AmountForEveryArbitraryBlock { blocks, .. } => {
            let nb_interr: u32 = blocks
                .iter()
                .map(|b| *b.interrogation_count_in_block.end())
                .sum();
            if nb_interr == 0 {
                return Vec::new();
            }
            vec![(GlobalWeek(0), last_week, nb_interr)]
        }
        SubjectPeriodicity::ExactlyPeriodic {
            periodicity_in_weeks,
        } => {
            let p = periodicity_in_weeks.get();
            let mut windows = Vec::new();
            for ws in 2..=total {
                let nb_interr = (ws as u32).div_ceil(p);
                for (fw, lw) in rolling_windows(active_weeks, ws, 1) {
                    windows.push((fw, lw, nb_interr));
                }
            }
            windows
        }
        SubjectPeriodicity::OnceForEveryBlockOfWeeks {
            weeks_per_block, ..
        } => {
            let b = weeks_per_block.get() as usize;
            let mut windows = Vec::new();
            for k in 2..=(total / b) {
                let nb_interr = k as u32;
                for (fw, lw) in rolling_windows(active_weeks, k * b, b) {
                    windows.push((fw, lw, nb_interr));
                }
            }
            windows
        }
    }
}

fn exactly_periodic_soft_windows(
    active_weeks: &[GlobalWeek],
    p: usize,
) -> Vec<(GlobalWeek, GlobalWeek)> {
    let n = active_weeks.len();
    let mut windows: BTreeSet<(GlobalWeek, GlobalWeek)> = rolling_windows(active_weeks, 2 * p, 1)
        .into_iter()
        .collect();
    for m in (p + 1)..(2 * p) {
        if m <= n {
            windows.insert((active_weeks[0], active_weeks[m - 1]));
            windows.insert((active_weeks[n - m], active_weeks[n - 1]));
        }
    }
    windows.into_iter().collect()
}

// ---------------------------------------------------------------------------
// 1 & 2. Avoid twice in a row (hard & soft)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum WindowMode {
    Hard,
    Soft { weight: ObjectiveWeight },
}

#[derive(Clone, Copy)]
enum RecursiveMode {
    Hard,
    Soft,
}

fn emit_avoid_twice_windows(
    ctx: &IrBuildCtx<'_>,
    builder: &mut ColloscopeIrBuilder,
    subject_id: SubjectId,
    slot_week_pairs: &[(SlotId, GlobalWeek)],
    windows: &[(GlobalWeek, GlobalWeek)],
    mode: WindowMode,
) {
    let enrolled = ctx.enrolled_students_for_subject(subject_id);
    let teachers = teachers_for_subject(ctx, subject_id);

    let per_teacher: Vec<(TeacherId, Vec<(SlotId, GlobalWeek)>)> = teachers
        .into_iter()
        .map(|t| {
            (
                t,
                slot_week_pairs_for_teacher(slot_week_pairs, ctx, subject_id, t),
            )
        })
        .collect();

    for &(first_week, last_week) in windows {
        for &student in enrolled {
            for &(teacher, ref teacher_pairs) in &per_teacher {
                match mode {
                    WindowMode::Hard => {
                        let count = count_interrogations_expr(
                            builder,
                            teacher_pairs,
                            student,
                            first_week,
                            last_week,
                        );
                        builder.add_linear_constraint(
                            LinPred::leq(count, 1),
                            PreferenceConstraint::BalancingAvoidTwiceInARow {
                                student,
                                subject: subject_id,
                                teacher,
                                first_week,
                                last_week,
                            }
                            .into(),
                        );
                    }
                    WindowMode::Soft { weight } => {
                        let slice = slice_pairs_in_range(teacher_pairs, first_week, last_week);
                        let mut lin = LinExprBuilder::with_capacity(slice.len());
                        lin.add_const(-1);
                        for &(slot, week) in slice {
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
                                ExtraVarName::AvoidTwiceInARowPenalty {
                                    subject: subject_id,
                                    student,
                                    teacher,
                                    first_week,
                                    last_week,
                                },
                                ExtraDef::MaxZero(excess),
                            )
                            .expect("no duplicate AvoidTwiceInARowPenalty");
                        let obj_expr = builder.var_expr(pen);
                        builder.add_objective_tagged(
                            weight,
                            obj_expr,
                            ObjectiveTag::AvoidTwiceInARow,
                        );
                    }
                }
            }
        }
    }
}

fn emit_avoid_twice_recursive(
    ctx: &IrBuildCtx<'_>,
    builder: &mut ColloscopeIrBuilder,
    subject_id: SubjectId,
    slot_week_pairs: &[(SlotId, GlobalWeek)],
    mode: RecursiveMode,
) {
    let active_weeks = subject_active_weeks(slot_week_pairs);
    if active_weeks.len() <= 1 {
        return;
    }

    let enrolled = ctx.enrolled_students_for_subject(subject_id);
    let teachers: Vec<TeacherId> = teachers_for_subject(ctx, subject_id).into_iter().collect();

    let per_teacher_pairs: Vec<(TeacherId, Vec<(SlotId, GlobalWeek)>)> = teachers
        .iter()
        .map(|&t| {
            (
                t,
                slot_week_pairs_for_teacher(slot_week_pairs, ctx, subject_id, t),
            )
        })
        .collect();

    for &student in enrolled {
        for &(teacher, ref teacher_pairs) in &per_teacher_pairs {
            for (i, &week) in active_weeks.iter().enumerate() {
                let seen_slice = slice_pairs_in_range(teacher_pairs, week, week);

                if i == 0 {
                    let lits: Vec<BoolLit> = seen_slice
                        .iter()
                        .map(|&(slot, w)| {
                            let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                                student,
                                slot,
                                week: w,
                            });
                            BoolLit::Pos(id.into())
                        })
                        .collect();
                    let def = builder.extra_bool_or(lits);
                    builder
                        .define_extra(
                            ExtraVarName::IsLastTeacherSeen {
                                subject: subject_id,
                                student,
                                teacher,
                                week,
                            },
                            def,
                        )
                        .expect("no duplicate IsLastTeacherSeen");
                } else {
                    let prev_week = active_weeks[i - 1];
                    let prev_id = builder.extra(ExtraVarName::IsLastTeacherSeen {
                        subject: subject_id,
                        student,
                        teacher,
                        week: prev_week,
                    });

                    // combined = prev_id + seen_t(week) - sum_{t' != t} seen_{t'}(week) >= 1
                    let mut combined_lin = LinExprBuilder::new();
                    combined_lin.add_var(prev_id);
                    for &(slot, w) in seen_slice {
                        let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                            student,
                            slot,
                            week: w,
                        });
                        combined_lin.add_var(id);
                    }
                    for &(other_t, ref other_pairs) in &per_teacher_pairs {
                        if other_t == teacher {
                            continue;
                        }
                        for &(slot, w) in slice_pairs_in_range(other_pairs, week, week) {
                            let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                                student,
                                slot,
                                week: w,
                            });
                            combined_lin.sub_var(id);
                        }
                    }
                    let combined_expr = builder.push_lin_expr(&combined_lin);
                    builder
                        .define_extra(
                            ExtraVarName::IsLastTeacherSeen {
                                subject: subject_id,
                                student,
                                teacher,
                                week,
                            },
                            ExtraDef::Reify(LinPred::geq(combined_expr, 1)),
                        )
                        .expect("no duplicate IsLastTeacherSeen");

                    // Avoid constraint: seen_t(week) <= 1 - prev_id  <=>  seen_t(week) + prev_id <= 1
                    match mode {
                        RecursiveMode::Hard => {
                            let mut avoid_lin = LinExprBuilder::with_capacity(seen_slice.len() + 1);
                            avoid_lin.add_var(prev_id);
                            for &(slot, w) in seen_slice {
                                let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                                    student,
                                    slot,
                                    week: w,
                                });
                                avoid_lin.add_var(id);
                            }
                            let avoid_expr = builder.push_lin_expr(&avoid_lin);
                            builder.add_linear_constraint(
                                LinPred::leq(avoid_expr, 1),
                                PreferenceConstraint::BalancingAvoidTwiceInARowRecursive {
                                    student,
                                    subject: subject_id,
                                    teacher,
                                    week,
                                }
                                .into(),
                            );
                        }
                        RecursiveMode::Soft => {
                            let mut excess_lin =
                                LinExprBuilder::with_capacity(seen_slice.len() + 1);
                            excess_lin.add_const(-1);
                            excess_lin.add_var(prev_id);
                            for &(slot, w) in seen_slice {
                                let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                                    student,
                                    slot,
                                    week: w,
                                });
                                excess_lin.add_var(id);
                            }
                            let excess_expr = builder.push_lin_expr(&excess_lin);
                            let pen = builder
                                .define_extra(
                                    ExtraVarName::AvoidTwiceInARowPenalty {
                                        subject: subject_id,
                                        student,
                                        teacher,
                                        first_week: prev_week,
                                        last_week: week,
                                    },
                                    ExtraDef::MaxZero(excess_expr),
                                )
                                .expect("no duplicate AvoidTwiceInARowPenalty");
                            let obj_expr = builder.var_expr(pen);
                            builder.add_objective_tagged(
                                ObjectiveWeight::integer(BASE_WEIGHT),
                                obj_expr,
                                ObjectiveTag::AvoidTwiceInARow,
                            );
                        }
                    }
                }
            }
        }
    }
}

fn build_avoid_twice_in_a_row_hard(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    for (subject_id, _subject) in ctx.params.subjects.ordered_subject_list.iter() {
        let Some(params) = ctx.subject_interrogation_params(subject_id) else {
            continue;
        };
        let strict = matches!(
            ctx.params.balancing.options_for(subject_id).avoid_twice_in_a_row,
            Some(ref param) if !param.soft
        );
        if !strict {
            continue;
        }

        // Note: hard path does NOT skip `teachers.len() < 2` (matches legacy builder).
        let slot_week_pairs = ctx.slot_week_pairs_for_subject(subject_id);

        match &params.periodicity {
            SubjectPeriodicity::ExactlyPeriodic {
                periodicity_in_weeks,
            } => {
                let p = periodicity_in_weeks.get() as usize;
                let active_weeks = subject_active_weeks(slot_week_pairs);
                let windows = rolling_windows(&active_weeks, 2 * p, 1);
                emit_avoid_twice_windows(
                    ctx,
                    builder,
                    subject_id,
                    slot_week_pairs,
                    &windows,
                    WindowMode::Hard,
                );
            }
            SubjectPeriodicity::OnceForEveryBlockOfWeeks {
                weeks_per_block, ..
            } => {
                let b = weeks_per_block.get() as usize;
                let active_weeks = subject_active_weeks(slot_week_pairs);
                let windows = rolling_windows(&active_weeks, 2 * b, b);
                emit_avoid_twice_windows(
                    ctx,
                    builder,
                    subject_id,
                    slot_week_pairs,
                    &windows,
                    WindowMode::Hard,
                );
            }
            SubjectPeriodicity::AmountInYear { .. }
            | SubjectPeriodicity::AmountForEveryArbitraryBlock { .. } => {
                if !ctx.is_at_most_once_per_week(subject_id) {
                    builder.add_constraint(
                        ConstraintExpr::Infeasible,
                        InfeasibleConstraint::BalancingAvoidTwiceUnsupported {
                            subject: subject_id,
                        }
                        .into(),
                    );
                    continue;
                }
                emit_avoid_twice_recursive(
                    ctx,
                    builder,
                    subject_id,
                    slot_week_pairs,
                    RecursiveMode::Hard,
                );
            }
        }
    }
}

fn build_avoid_twice_in_a_row_soft(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    if builder.is_checker_only() {
        return;
    }

    for (subject_id, _subject) in ctx.params.subjects.ordered_subject_list.iter() {
        let Some(params) = ctx.subject_interrogation_params(subject_id) else {
            continue;
        };
        let soft = matches!(
            ctx.params.balancing.options_for(subject_id).avoid_twice_in_a_row,
            Some(ref param) if param.soft
        );
        if !soft {
            continue;
        }
        let teachers = teachers_for_subject(ctx, subject_id);
        if teachers.len() < 2 {
            continue;
        }

        let slot_week_pairs = ctx.slot_week_pairs_for_subject(subject_id);
        let active_weeks = subject_active_weeks(slot_week_pairs);

        match &params.periodicity {
            SubjectPeriodicity::ExactlyPeriodic {
                periodicity_in_weeks,
            } => {
                let p = periodicity_in_weeks.get() as usize;
                let windows = exactly_periodic_soft_windows(&active_weeks, p);
                let weight =
                    ObjectiveWeight::new(BASE_WEIGHT, p as u64).expect("p is NonZeroU32 (> 0)");
                emit_avoid_twice_windows(
                    ctx,
                    builder,
                    subject_id,
                    slot_week_pairs,
                    &windows,
                    WindowMode::Soft { weight },
                );
            }
            SubjectPeriodicity::OnceForEveryBlockOfWeeks {
                weeks_per_block, ..
            } => {
                let b = weeks_per_block.get() as usize;
                let windows = rolling_windows(&active_weeks, 2 * b, b);
                emit_avoid_twice_windows(
                    ctx,
                    builder,
                    subject_id,
                    slot_week_pairs,
                    &windows,
                    WindowMode::Soft {
                        weight: ObjectiveWeight::integer(BASE_WEIGHT),
                    },
                );
            }
            SubjectPeriodicity::AmountInYear { .. }
            | SubjectPeriodicity::AmountForEveryArbitraryBlock { .. } => {
                if ENABLE_RECURSIVE_SOFT_AVOID_TWICE && ctx.is_at_most_once_per_week(subject_id) {
                    emit_avoid_twice_recursive(
                        ctx,
                        builder,
                        subject_id,
                        slot_week_pairs,
                        RecursiveMode::Soft,
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Year teacher rotation
// ---------------------------------------------------------------------------

fn build_year_rotation(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    let first_week = GlobalWeek(0);
    let last_week = ctx.last_global_week;

    for (subject_id, _subject) in ctx.params.subjects.ordered_subject_list.iter() {
        if ctx.subject_interrogation_params(subject_id).is_none() {
            continue;
        }
        if !ctx
            .params
            .balancing
            .options_for(subject_id)
            .year_teacher_rotation
        {
            continue;
        }
        let Some(nb_interr) = year_interrogation_count(ctx, subject_id) else {
            continue;
        };
        if nb_interr == 0 {
            continue;
        }

        let slot_week_pairs = ctx.slot_week_pairs_for_subject(subject_id);
        let ntot = slice_pairs_in_range(slot_week_pairs, first_week, last_week).len();
        if ntot == 0 {
            continue;
        }

        let enrolled = ctx.enrolled_students_for_subject(subject_id);
        let teachers = teachers_for_subject(ctx, subject_id);

        for teacher in teachers {
            let teacher_pairs =
                slot_week_pairs_for_teacher(slot_week_pairs, ctx, subject_id, teacher);
            let nt = slice_pairs_in_range(&teacher_pairs, first_week, last_week).len();
            let max_count = ((nt as u64) * (nb_interr as u64)).div_ceil(ntot as u64) as u32;

            for &student in enrolled {
                let count = count_interrogations_expr(
                    builder,
                    &teacher_pairs,
                    student,
                    first_week,
                    last_week,
                );
                builder.add_linear_constraint(
                    LinPred::leq(count, i64::from(max_count)),
                    PreferenceConstraint::BalancingYearRotation {
                        student,
                        subject: subject_id,
                        teacher,
                        max_count,
                    }
                    .into(),
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 4. Teacher rotation (hard windows & soft L1 cumulative ramp)
// ---------------------------------------------------------------------------

fn build_teacher_rotation(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    let last_week = ctx.last_global_week;

    for (subject_id, _subject) in ctx.params.subjects.ordered_subject_list.iter() {
        let Some(params) = ctx.subject_interrogation_params(subject_id) else {
            continue;
        };
        let Some(param) = ctx
            .params
            .balancing
            .options_for(subject_id)
            .teacher_rotation
            .as_ref()
        else {
            continue;
        };
        let is_soft = param.soft;
        if is_soft && builder.is_checker_only() {
            continue;
        }

        let slot_week_pairs = ctx.slot_week_pairs_for_subject(subject_id);
        let active_weeks = subject_active_weeks(slot_week_pairs);
        if active_weeks.is_empty() {
            continue;
        }

        let enrolled = ctx.enrolled_students_for_subject(subject_id);
        let teachers = teachers_for_subject(ctx, subject_id);
        if teachers.len() < 2 {
            continue;
        }

        if is_soft {
            let n = active_weeks.len();
            if n >= 2 {
                let w0 = active_weeks[0];
                for teacher in teachers {
                    let teacher_pairs =
                        slot_week_pairs_for_teacher(slot_week_pairs, ctx, subject_id, teacher);
                    for &student in enrolled {
                        for &week in &active_weeks {
                            let all_prefix = slice_pairs_in_range(slot_week_pairs, w0, week);
                            let teacher_prefix = slice_pairs_in_range(&teacher_pairs, w0, week);
                            let a = all_prefix.len() as i64;
                            let a_t = teacher_prefix.len() as i64;
                            if a == 0 || a_t == 0 {
                                continue;
                            }

                            // lhs = a * u_t - a_t * u
                            let mut lin = LinExprBuilder::with_capacity(
                                all_prefix.len() + teacher_prefix.len(),
                            );
                            for &(slot, w) in teacher_prefix {
                                let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                                    student,
                                    slot,
                                    week: w,
                                });
                                lin.add_term(id, a);
                            }
                            for &(slot, w) in all_prefix {
                                let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                                    student,
                                    slot,
                                    week: w,
                                });
                                lin.add_term(id, -a_t);
                            }
                            let lhs = builder.push_lin_expr(&lin);
                            let pen = builder
                                .define_extra(
                                    ExtraVarName::BalancingRotationPenalty {
                                        subject: subject_id,
                                        student,
                                        teacher,
                                        week,
                                    },
                                    ExtraDef::Abs(lhs),
                                )
                                .expect("no duplicate BalancingRotationPenalty");
                            let obj_expr = builder.var_expr(pen);
                            let weight = ObjectiveWeight::new(BASE_WEIGHT, (n as u64) * (a as u64))
                                .expect("n >= 2 and a >= 1");
                            builder.add_objective_tagged(
                                weight,
                                obj_expr,
                                ObjectiveTag::TeacherRotation,
                            );
                        }
                    }
                }
            }
        } else {
            let windows = generate_rotation_windows(&active_weeks, last_week, &params.periodicity);
            let per_teacher: Vec<(TeacherId, Vec<(SlotId, GlobalWeek)>)> = teachers
                .into_iter()
                .map(|t| {
                    (
                        t,
                        slot_week_pairs_for_teacher(slot_week_pairs, ctx, subject_id, t),
                    )
                })
                .collect();

            for &(first_week, last_week, nb_interr) in &windows {
                let ntot = slice_pairs_in_range(slot_week_pairs, first_week, last_week).len();
                if ntot == 0 {
                    continue;
                }
                for &(teacher, ref teacher_pairs) in &per_teacher {
                    let nt = slice_pairs_in_range(teacher_pairs, first_week, last_week).len();
                    let max_count = ((nt as u64) * (nb_interr as u64)).div_ceil(ntot as u64) as u32;

                    for &student in enrolled {
                        let count = count_interrogations_expr(
                            builder,
                            teacher_pairs,
                            student,
                            first_week,
                            last_week,
                        );
                        builder.add_linear_constraint(
                            LinPred::leq(count, i64::from(max_count)),
                            PreferenceConstraint::BalancingRotation {
                                student,
                                subject: subject_id,
                                teacher,
                                first_week,
                                last_week,
                                max_count,
                            }
                            .into(),
                        );
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 5. Slot rotation (hard windows & soft L1 cumulative ramp)
// ---------------------------------------------------------------------------

fn build_slot_rotation(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    let last_week = ctx.last_global_week;

    for (subject_id, _subject) in ctx.params.subjects.ordered_subject_list.iter() {
        let Some(params) = ctx.subject_interrogation_params(subject_id) else {
            continue;
        };
        let Some(param) = ctx
            .params
            .balancing
            .options_for(subject_id)
            .slot_rotation
            .as_ref()
        else {
            continue;
        };
        let is_soft = param.soft;
        if is_soft && builder.is_checker_only() {
            continue;
        }

        let slot_week_pairs = ctx.slot_week_pairs_for_subject(subject_id);
        let active_weeks = subject_active_weeks(slot_week_pairs);
        if active_weeks.is_empty() {
            continue;
        }

        let enrolled = ctx.enrolled_students_for_subject(subject_id);
        let Some(subject_slots) = ctx.params.slots.slots_vec_for_subject(subject_id) else {
            continue;
        };
        if subject_slots.len() < 2 {
            continue;
        }

        if is_soft {
            let n = active_weeks.len();
            if n >= 2 {
                let w0 = active_weeks[0];
                for (slot_id, _slot_data) in &subject_slots {
                    let slot_id = *slot_id;
                    let slot_pairs = slot_week_pairs_for_slot(slot_week_pairs, slot_id);
                    for &student in enrolled {
                        for &week in &active_weeks {
                            let all_prefix = slice_pairs_in_range(slot_week_pairs, w0, week);
                            let slot_prefix = slice_pairs_in_range(&slot_pairs, w0, week);
                            let a = all_prefix.len() as i64;
                            let a_s = slot_prefix.len() as i64;
                            if a == 0 || a_s == 0 {
                                continue;
                            }

                            // lhs = a * u_s - a_s * u
                            let mut lin =
                                LinExprBuilder::with_capacity(all_prefix.len() + slot_prefix.len());
                            for &(slot, w) in slot_prefix {
                                let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                                    student,
                                    slot,
                                    week: w,
                                });
                                lin.add_term(id, a);
                            }
                            for &(slot, w) in all_prefix {
                                let id = builder.extra(ExtraVarName::StudentAtInterrogation {
                                    student,
                                    slot,
                                    week: w,
                                });
                                lin.add_term(id, -a_s);
                            }
                            let lhs = builder.push_lin_expr(&lin);
                            let pen = builder
                                .define_extra(
                                    ExtraVarName::BalancingSlotRotationPenalty {
                                        subject: subject_id,
                                        student,
                                        slot: slot_id,
                                        week,
                                    },
                                    ExtraDef::Abs(lhs),
                                )
                                .expect("no duplicate BalancingSlotRotationPenalty");
                            let obj_expr = builder.var_expr(pen);
                            let weight = ObjectiveWeight::new(BASE_WEIGHT, (n as u64) * (a as u64))
                                .expect("n >= 2 and a >= 1");
                            builder.add_objective_tagged(
                                weight,
                                obj_expr,
                                ObjectiveTag::SlotRotation,
                            );
                        }
                    }
                }
            }
        } else {
            let windows = generate_rotation_windows(&active_weeks, last_week, &params.periodicity);
            let per_slot: Vec<(SlotId, Vec<(SlotId, GlobalWeek)>)> = subject_slots
                .iter()
                .map(|(slot_id, _)| {
                    (
                        *slot_id,
                        slot_week_pairs_for_slot(slot_week_pairs, *slot_id),
                    )
                })
                .collect();

            for &(first_week, last_week, nb_interr) in &windows {
                let ntot = slice_pairs_in_range(slot_week_pairs, first_week, last_week).len();
                if ntot == 0 {
                    continue;
                }
                for &(slot_id, ref slot_pairs) in &per_slot {
                    let ns = slice_pairs_in_range(slot_pairs, first_week, last_week).len();
                    let max_count = ((ns as u64) * (nb_interr as u64)).div_ceil(ntot as u64) as u32;

                    for &student in enrolled {
                        let count = count_interrogations_expr(
                            builder, slot_pairs, student, first_week, last_week,
                        );
                        builder.add_linear_constraint(
                            LinPred::leq(count, i64::from(max_count)),
                            PreferenceConstraint::BalancingSlotRotation {
                                student,
                                subject: subject_id,
                                slot: slot_id,
                                first_week,
                                last_week,
                                max_count,
                            }
                            .into(),
                        );
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 6. Period teacher rotation
// ---------------------------------------------------------------------------

fn period_interrogation_windows(
    ctx: &IrBuildCtx<'_>,
    subject_id: SubjectId,
) -> Vec<(GlobalWeek, GlobalWeek, u32, u32)> {
    let Some(year_nb_interr) = year_interrogation_count(ctx, subject_id) else {
        return Vec::new();
    };
    if year_nb_interr == 0 {
        return Vec::new();
    }

    let Some(subject) = ctx.params.subjects.find_subject(subject_id) else {
        return Vec::new();
    };

    let mut period_active_weeks: Vec<(Vec<GlobalWeek>, u32)> = Vec::new();
    for (i, &(period_id, global_week_offset, period_len)) in ctx.period_ranges.iter().enumerate() {
        if subject.excluded_periods.contains(&period_id) {
            continue;
        }
        let mut weeks = Vec::new();
        for local_idx in 0..period_len {
            let gw = GlobalWeek(global_week_offset + local_idx);
            if ctx.walk_weeks[gw.0].2 {
                weeks.push(gw);
            }
        }
        if !weeks.is_empty() {
            // Preserve 1-based index across ALL periods (including excluded ones).
            period_active_weeks.push((weeks, (i + 1) as u32));
        }
    }

    let total_active: u64 = period_active_weeks
        .iter()
        .map(|(w, _)| w.len() as u64)
        .sum();
    if total_active == 0 {
        return Vec::new();
    }

    period_active_weeks
        .iter()
        .map(|(weeks, period)| {
            let first_week = *weeks.first().unwrap();
            let last_week = *weeks.last().unwrap();
            let period_weeks = weeks.len() as u64;
            let nb_interr = std::cmp::max(
                1,
                ((year_nb_interr as u64) * period_weeks).div_ceil(total_active),
            ) as u32;
            (first_week, last_week, nb_interr, *period)
        })
        .collect()
}

fn build_period_rotation(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    for (subject_id, _subject) in ctx.params.subjects.ordered_subject_list.iter() {
        if ctx.subject_interrogation_params(subject_id).is_none() {
            continue;
        }
        if !ctx
            .params
            .balancing
            .options_for(subject_id)
            .period_teacher_rotation
        {
            continue;
        }

        let slot_week_pairs = ctx.slot_week_pairs_for_subject(subject_id);
        let windows = period_interrogation_windows(ctx, subject_id);
        if windows.is_empty() {
            continue;
        }

        let enrolled = ctx.enrolled_students_for_subject(subject_id);
        let teachers = teachers_for_subject(ctx, subject_id);
        let per_teacher: Vec<(TeacherId, Vec<(SlotId, GlobalWeek)>)> = teachers
            .into_iter()
            .map(|t| {
                (
                    t,
                    slot_week_pairs_for_teacher(slot_week_pairs, ctx, subject_id, t),
                )
            })
            .collect();

        for &(first_week, last_week, nb_interr, period) in &windows {
            let ntot = slice_pairs_in_range(slot_week_pairs, first_week, last_week).len();
            if ntot == 0 {
                continue;
            }
            for &(teacher, ref teacher_pairs) in &per_teacher {
                let nt = slice_pairs_in_range(teacher_pairs, first_week, last_week).len();
                let max_count = ((nt as u64) * (nb_interr as u64)).div_ceil(ntot as u64) as u32;

                for &student in enrolled {
                    let count = count_interrogations_expr(
                        builder,
                        teacher_pairs,
                        student,
                        first_week,
                        last_week,
                    );
                    builder.add_linear_constraint(
                        LinPred::leq(count, i64::from(max_count)),
                        PreferenceConstraint::BalancingPeriodRotation {
                            student,
                            subject: subject_id,
                            teacher,
                            period,
                            first_week,
                            last_week,
                            max_count,
                        }
                        .into(),
                    );
                }
            }
        }
    }
}
