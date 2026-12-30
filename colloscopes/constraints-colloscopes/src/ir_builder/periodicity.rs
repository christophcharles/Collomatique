//! Periodicity constraints in the IR:
//! - `AmountInYear`
//! - `AmountForEveryArbitraryBlock`
//! - `ExactlyPeriodic`
//! - `OnceForEveryBlockOfWeeks`
//!
//! Whenever `count_min == count_max` (and the span is not empty for a positive minimum),
//! BOTH `Level3(PeriodicityInterrogationCountExact)` (`==`) AND
//! `Level2(PeriodicityInterrogationCountMax)` (`<=`) are emitted, matching the legacy
//! builders and `ViolationImplication` subsumption rules.

use collomatique_model_ir::{ConstraintExpr, LinPred};
use collomatique_state_colloscopes::ids::{SlotId, StudentId, SubjectId};
use collomatique_state_colloscopes::subjects::{Subject, SubjectPeriodicity, WeekBlock};

use crate::ids::GlobalWeek;
use crate::types::{InfeasibleConstraint, ProgressiveConstraint, QualityConstraint};

use super::{ColloscopeIrBuilder, IrBuildCtx, count_interrogations_expr, span_has_slot_week};

pub(super) fn build(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    build_amount_in_year(ctx, builder);
    build_amount_for_every_arbitrary_block(ctx, builder);
    build_exactly_periodic(ctx, builder);
    build_once_for_every_block_of_weeks(ctx, builder);
}

#[allow(clippy::too_many_arguments)]
fn emit_count_bounds(
    builder: &mut ColloscopeIrBuilder,
    slot_week_pairs: &[(SlotId, GlobalWeek)],
    student: StudentId,
    subject_id: SubjectId,
    first_week: GlobalWeek,
    last_week: GlobalWeek,
    count_min: u32,
    count_max: u32,
) {
    if count_min > 0 && !span_has_slot_week(slot_week_pairs, first_week, last_week) {
        builder.add_constraint(
            ConstraintExpr::Infeasible,
            InfeasibleConstraint::NoSlotsForWeekSpan {
                student,
                subject: subject_id,
                first_week,
                last_week,
                required_count: count_min,
            }
            .into(),
        );
        return;
    }

    let count_expr =
        count_interrogations_expr(builder, slot_week_pairs, student, first_week, last_week);

    if count_min == count_max {
        builder.add_linear_constraint(
            LinPred::eq(count_expr, i64::from(count_min)),
            ProgressiveConstraint::PeriodicityInterrogationCountExact {
                student,
                subject: subject_id,
                first_week,
                last_week,
                count: count_min,
            }
            .into(),
        );
        builder.add_linear_constraint(
            LinPred::leq(count_expr, i64::from(count_max)),
            QualityConstraint::PeriodicityInterrogationCountMax {
                student,
                subject: subject_id,
                first_week,
                last_week,
                max_count: count_max,
            }
            .into(),
        );
    } else {
        if count_min > 0 {
            builder.add_linear_constraint(
                LinPred::geq(count_expr, i64::from(count_min)),
                ProgressiveConstraint::PeriodicityInterrogationCountMin {
                    student,
                    subject: subject_id,
                    first_week,
                    last_week,
                    min_count: count_min,
                }
                .into(),
            );
        }
        builder.add_linear_constraint(
            LinPred::leq(count_expr, i64::from(count_max)),
            QualityConstraint::PeriodicityInterrogationCountMax {
                student,
                subject: subject_id,
                first_week,
                last_week,
                max_count: count_max,
            }
            .into(),
        );
    }
}

fn emit_separation_windows(
    ctx: &IrBuildCtx<'_>,
    builder: &mut ColloscopeIrBuilder,
    slot_week_pairs: &[(SlotId, GlobalWeek)],
    student: StudentId,
    subject_id: SubjectId,
    min_sep: usize,
) {
    if min_sep == 0 {
        return;
    }
    for window in ctx.all_active_weeks.windows(min_sep) {
        let win_first = window[0];
        let win_last = window[window.len() - 1];
        let sep_expr =
            count_interrogations_expr(builder, slot_week_pairs, student, win_first, win_last);
        builder.add_linear_constraint(
            LinPred::leq(sep_expr, 1),
            QualityConstraint::PeriodicitySeparation {
                student,
                subject: subject_id,
                first_week: win_first,
                last_week: win_last,
            }
            .into(),
        );
    }
}

fn build_amount_in_year(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    let first_week = GlobalWeek(0);
    let last_week = ctx.last_global_week;

    for (subject_id, _subject) in ctx.params.subjects.ordered_subject_list.iter() {
        let Some(params) = ctx.subject_interrogation_params(subject_id) else {
            continue;
        };
        let SubjectPeriodicity::AmountInYear {
            interrogation_count_in_year,
            minimum_week_separation,
        } = &params.periodicity
        else {
            continue;
        };

        let count_min = *interrogation_count_in_year.start();
        let count_max = *interrogation_count_in_year.end();
        let min_sep = *minimum_week_separation as usize;

        let slot_week_pairs = ctx.slot_week_pairs_for_subject(subject_id);
        let enrolled = ctx.enrolled_students_for_subject(subject_id);

        for &student in enrolled {
            emit_count_bounds(
                builder,
                slot_week_pairs,
                student,
                subject_id,
                first_week,
                last_week,
                count_min,
                count_max,
            );
            emit_separation_windows(ctx, builder, slot_week_pairs, student, subject_id, min_sep);
        }
    }
}

struct BlockRange {
    first_week: GlobalWeek,
    last_week: GlobalWeek,
    count_min: u32,
    count_max: u32,
}

fn compute_block_ranges(blocks: &[WeekBlock]) -> Vec<BlockRange> {
    let mut ranges = Vec::with_capacity(blocks.len());
    let mut prev_last: Option<u32> = None;
    for block in blocks {
        let first = match prev_last {
            None => block.delay_in_weeks,
            Some(pl) => pl + 1 + block.delay_in_weeks,
        };
        let last = first + block.size_in_weeks.get() - 1;
        ranges.push(BlockRange {
            first_week: GlobalWeek(first as usize),
            last_week: GlobalWeek(last as usize),
            count_min: *block.interrogation_count_in_block.start(),
            count_max: *block.interrogation_count_in_block.end(),
        });
        prev_last = Some(last);
    }
    ranges
}

fn compute_gap_ranges(
    block_ranges: &[BlockRange],
    last_week: GlobalWeek,
) -> Vec<(GlobalWeek, GlobalWeek)> {
    let mut gaps = Vec::new();
    if block_ranges.is_empty() {
        return gaps;
    }

    let first_block_start = block_ranges[0].first_week.0;
    if first_block_start > 0 {
        gaps.push((GlobalWeek(0), GlobalWeek(first_block_start - 1)));
    }

    for window in block_ranges.windows(2) {
        let gap_first = window[0].last_week.0 + 1;
        if let Some(gap_last) = window[1].first_week.0.checked_sub(1)
            && gap_first <= gap_last
        {
            gaps.push((GlobalWeek(gap_first), GlobalWeek(gap_last)));
        }
    }

    let last_block_end = block_ranges.last().unwrap().last_week.0;
    if last_block_end < last_week.0 {
        gaps.push((GlobalWeek(last_block_end + 1), last_week));
    }

    gaps
}

fn build_amount_for_every_arbitrary_block(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    let lw = ctx.last_global_week;

    for (subject_id, _subject) in ctx.params.subjects.ordered_subject_list.iter() {
        let Some(params) = ctx.subject_interrogation_params(subject_id) else {
            continue;
        };
        let SubjectPeriodicity::AmountForEveryArbitraryBlock {
            blocks,
            minimum_week_separation,
        } = &params.periodicity
        else {
            continue;
        };

        let min_sep = *minimum_week_separation as usize;
        let block_ranges = compute_block_ranges(blocks);
        let gap_ranges = compute_gap_ranges(&block_ranges, lw);
        let slot_week_pairs = ctx.slot_week_pairs_for_subject(subject_id);
        let enrolled = ctx.enrolled_students_for_subject(subject_id);

        for &student in enrolled {
            for br in &block_ranges {
                emit_count_bounds(
                    builder,
                    slot_week_pairs,
                    student,
                    subject_id,
                    br.first_week,
                    br.last_week,
                    br.count_min,
                    br.count_max,
                );
            }

            for &(gap_first, gap_last) in &gap_ranges {
                emit_count_bounds(
                    builder,
                    slot_week_pairs,
                    student,
                    subject_id,
                    gap_first,
                    gap_last,
                    0,
                    0,
                );
            }

            emit_separation_windows(ctx, builder, slot_week_pairs, student, subject_id, min_sep);
        }
    }
}

struct PeriodRunInfo {
    first_global_week: GlobalWeek,
    last_global_week: GlobalWeek,
    active_weeks: Vec<GlobalWeek>,
}

fn compute_period_runs(
    ctx: &IrBuildCtx<'_>,
    subject_id: SubjectId,
    student: StudentId,
    subject: &Subject,
) -> Vec<PeriodRunInfo> {
    let mut runs = Vec::new();
    let mut current_first: Option<GlobalWeek> = None;
    let mut current_last = GlobalWeek(0);
    let mut current_active_weeks = Vec::new();

    for &(period_id, global_week_offset, period_len) in &ctx.period_ranges {
        let first_of_period = GlobalWeek(global_week_offset);
        let last_of_period = GlobalWeek(global_week_offset + period_len.saturating_sub(1));

        let is_active = !subject.excluded_periods.contains(&period_id)
            && ctx
                .params
                .assignments
                .students(period_id, subject_id)
                .is_some_and(|students| students.contains(&student));

        if is_active {
            if current_first.is_none() {
                current_first = Some(first_of_period);
            }
            current_last = last_of_period;
            for local_idx in 0..period_len {
                let gw = GlobalWeek(global_week_offset + local_idx);
                if ctx.is_week_active(gw, subject.week_pattern) {
                    current_active_weeks.push(gw);
                }
            }
        } else if let Some(first) = current_first.take() {
            runs.push(PeriodRunInfo {
                first_global_week: first,
                last_global_week: current_last,
                active_weeks: std::mem::take(&mut current_active_weeks),
            });
        }
    }
    if let Some(first) = current_first {
        runs.push(PeriodRunInfo {
            first_global_week: first,
            last_global_week: current_last,
            active_weeks: current_active_weeks,
        });
    }

    runs
}

fn build_exactly_periodic(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    for (subject_id, subject) in ctx.params.subjects.ordered_subject_list.iter() {
        let Some(params) = ctx.subject_interrogation_params(subject_id) else {
            continue;
        };
        let SubjectPeriodicity::ExactlyPeriodic {
            periodicity_in_weeks,
        } = &params.periodicity
        else {
            continue;
        };

        let periodicity = periodicity_in_weeks.get() as usize;
        let slot_week_pairs = ctx.slot_week_pairs_for_subject(subject_id);
        let enrolled = ctx.enrolled_students_for_subject(subject_id);

        for &student in enrolled {
            let runs = compute_period_runs(ctx, subject_id, student, subject);

            for run in &runs {
                if run.active_weeks.len() < periodicity {
                    builder.add_constraint(
                        ConstraintExpr::Infeasible,
                        InfeasibleConstraint::PeriodicityExactlyPeriodicInfeasible {
                            student,
                            subject: subject_id,
                            first_week: run.first_global_week,
                            last_week: run.last_global_week,
                            periodicity: periodicity_in_weeks.get(),
                        }
                        .into(),
                    );
                } else {
                    for window in run.active_weeks.windows(periodicity) {
                        let win_first = window[0];
                        let win_last = window[window.len() - 1];
                        emit_count_bounds(
                            builder,
                            slot_week_pairs,
                            student,
                            subject_id,
                            win_first,
                            win_last,
                            1,
                            1,
                        );
                    }
                }
            }
        }
    }
}

fn build_once_for_every_block_of_weeks(ctx: &IrBuildCtx<'_>, builder: &mut ColloscopeIrBuilder) {
    for (subject_id, subject) in ctx.params.subjects.ordered_subject_list.iter() {
        let Some(params) = ctx.subject_interrogation_params(subject_id) else {
            continue;
        };
        let SubjectPeriodicity::OnceForEveryBlockOfWeeks {
            weeks_per_block,
            minimum_week_separation,
        } = &params.periodicity
        else {
            continue;
        };

        let wpb = weeks_per_block.get() as usize;
        let min_sep = minimum_week_separation.get() as usize;

        let slot_week_pairs = ctx.slot_week_pairs_for_subject(subject_id);
        let enrolled = ctx.enrolled_students_for_subject(subject_id);

        for &(period_id, global_week_offset, period_len) in &ctx.period_ranges {
            let first_global_week = GlobalWeek(global_week_offset);
            let last_global_week = GlobalWeek(global_week_offset + period_len.saturating_sub(1));

            if subject.excluded_periods.contains(&period_id) {
                continue;
            }

            let Some(period_students) = ctx.params.assignments.students(period_id, subject_id)
            else {
                continue;
            };

            let active_weeks_in_period: Vec<GlobalWeek> = (0..period_len)
                .map(|i| GlobalWeek(global_week_offset + i))
                .filter(|&gw| ctx.is_week_active(gw, subject.week_pattern))
                .collect();

            let active_count = active_weeks_in_period.len();

            for &student in period_students {
                if active_count == 0 {
                    // Nothing to constrain
                } else if !active_count.is_multiple_of(wpb) {
                    builder.add_constraint(
                        ConstraintExpr::Infeasible,
                        InfeasibleConstraint::PeriodicityOncePerBlockInfeasible {
                            student,
                            subject: subject_id,
                            first_week: first_global_week,
                            last_week: last_global_week,
                            weeks_per_block: weeks_per_block.get(),
                        }
                        .into(),
                    );
                } else {
                    for chunk in active_weeks_in_period.chunks(wpb) {
                        let block_first = chunk[0];
                        let block_last = chunk[chunk.len() - 1];
                        emit_count_bounds(
                            builder,
                            slot_week_pairs,
                            student,
                            subject_id,
                            block_first,
                            block_last,
                            1,
                            1,
                        );
                    }
                }
            }
        }

        // Separation constraints (across whole year)
        for &student in enrolled {
            emit_separation_windows(ctx, builder, slot_week_pairs, student, subject_id, min_sep);
        }
    }
}
