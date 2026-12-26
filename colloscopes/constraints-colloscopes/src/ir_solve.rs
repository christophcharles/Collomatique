//! Domain bridge connecting [`ConfiguredIrModel`] and [`Parameters`] to the generic
//! epoch-based IR heuristic solver (`collomatique-ir-solver`).
//!
//! Provides:
//! - [`build_ir_epoch_plan`]: builds an [`EpochPlan`] tailored to `params` and `ir`
//!   (free group-list epochs first when present, zero group-list epochs when all lists
//!   are fixed/specialized, followed by one epoch per global week in ascending order).
//! - [`decode_ir_solution`]: decodes dense integer base-variable assignments directly
//!   into a validated [`Colloscope`] without routing through `ConfigData<Var>`.
//! - [`solve_configured_ir`] / [`solve_configured_ir_with_events`]: convenience
//!   facades invoking [`HeuristicSolver`].

use std::collections::{BTreeMap, BTreeSet, HashMap};

use collomatique_ir_solver::{
    CancelToken, Epoch, EpochPlan, HeuristicConfig, HeuristicSolver, IrSolverEvent, SolveError,
    SolveOutcome,
};
use collomatique_model_ir::BaseVarId;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::ids::{GroupListId, PeriodId, SlotId, StudentId, WeekId};

use crate::ConfiguredIrModel;
use crate::ids::GroupNum;
use crate::tools;
use crate::vars::Var;

/// Derive an ordered [`EpochPlan`] for a [`ConfiguredIrModel`]:
///
/// - For each group list that owns at least one `StudentInGroup` base variable in `ir`,
///   emits one epoch first, ordered by `(group_list_name, group_list_id)` with
///   `visual_week: None` and label `"Listes de groupes : {name}"`. When all group lists
///   are fixed/specialized by `SolveConfig::build_ir`, no `StudentInGroup` variables exist
///   in `ir` so zero group-list epochs are emitted; any root-fixed group-list epoch is
///   skipped in 0 decisions while staying ahead of the week epochs.
/// - For each global week that owns at least one `GroupInInterrogation` base variable in `ir`,
///   emits one epoch in ascending week order with `visual_week: Some(week)` and label
///   `"Semaine {week + 1}"`. Within each week, variables are ordered deterministically by
///   subject display order, slot display order, slot ID, group index, and base-variable index.
pub fn build_ir_epoch_plan(params: &Parameters, ir: &ConfiguredIrModel) -> EpochPlan {
    // Precompute display ordering `(subject_pos, slot_pos)` for deterministic intra-week ordering.
    let mut slot_order: HashMap<SlotId, (usize, usize)> = HashMap::new();
    for (subj_pos, (subject_id, _subject)) in
        params.subjects.ordered_subject_list.iter().enumerate()
    {
        if let Some(slots) = params.slots.slots_for_subject(subject_id) {
            for (slot_pos, (&slot_id, _slot)) in slots.enumerate() {
                slot_order.insert(slot_id, (subj_pos, slot_pos));
            }
        }
    }

    type GroupListVarEntry = (StudentId, usize, usize, BaseVarId);
    type WeekVarEntry = (usize, usize, SlotId, usize, usize, BaseVarId);

    // Group `StudentInGroup` variables by group list.
    let mut group_list_vars: BTreeMap<GroupListId, Vec<GroupListVarEntry>> = BTreeMap::new();
    // Group `GroupInInterrogation` variables by global week index.
    let mut week_vars: BTreeMap<usize, Vec<WeekVarEntry>> = BTreeMap::new();

    for (id, var, _kind) in ir.iter_base_vars() {
        match var {
            Var::StudentInGroup {
                group_list,
                student,
                group,
            } => {
                group_list_vars.entry(*group_list).or_default().push((
                    *student,
                    group.index(),
                    id.index(),
                    id,
                ));
            }
            Var::GroupInInterrogation { slot, week, group } => {
                let (subj_pos, slot_pos) = slot_order
                    .get(slot)
                    .copied()
                    .unwrap_or((usize::MAX, usize::MAX));
                week_vars.entry(week.0).or_default().push((
                    subj_pos,
                    slot_pos,
                    *slot,
                    group.index(),
                    id.index(),
                    id,
                ));
            }
        }
    }

    let mut epochs = Vec::with_capacity(group_list_vars.len() + week_vars.len());

    // Emit group-list epochs sorted by `(name, gl_id)`.
    let mut ordered_group_lists: Vec<(&str, GroupListId, Vec<GroupListVarEntry>)> = group_list_vars
        .into_iter()
        .map(|(gl_id, vars)| {
            let name = params
                .group_lists
                .group_list_map
                .get(&gl_id)
                .map(|gl| gl.params().name.as_str())
                .unwrap_or("");
            (name, gl_id, vars)
        })
        .collect();
    ordered_group_lists.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));

    for (name, _gl_id, mut entries) in ordered_group_lists {
        entries.sort_by_key(|&(student, group_idx, id_idx, _id)| (student, group_idx, id_idx));
        epochs.push(Epoch {
            label: format!("Listes de groupes : {name}"),
            vars: entries.into_iter().map(|(_, _, _, id)| id).collect(),
            visual_week: None,
        });
    }

    // Emit week epochs in ascending global-week order.
    for (w, mut entries) in week_vars {
        entries.sort_by_key(|&(subj_pos, slot_pos, slot, group_idx, id_idx, _id)| {
            (subj_pos, slot_pos, slot, group_idx, id_idx)
        });
        epochs.push(Epoch {
            label: format!("Semaine {}", w + 1),
            vars: entries.into_iter().map(|(_, _, _, _, _, id)| id).collect(),
            visual_week: Some(w),
        });
    }

    EpochPlan { epochs }
}

/// Decode a dense IR base-variable assignment (`base_values[id.index()]`) directly into a
/// [`Colloscope`], merging `fixed_group_lists` and validating all bounds and coordinates
/// against `params`.
///
/// Returns `None` if:
/// - `base_values.len() != ir.num_base_vars()`;
/// - any entry in `fixed_group_lists` references an unknown group list, unknown student, or
///   out-of-range group index;
/// - any base variable value lies outside its declared `VarKind::bounds()`;
/// - a positive `StudentInGroup` assignment conflicts with `fixed_group_lists`, references an
///   unknown group list/student/group, or places the same student in more than one group;
/// - a positive `GroupInInterrogation` assignment references an unknown week, an impossible
///   interrogation cell, a slot without an associated group list on that period, or an invalid
///   `GroupNum`.
pub fn decode_ir_solution(
    params: &Parameters,
    ir: &ConfiguredIrModel,
    fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    base_values: &[i64],
) -> Option<Colloscope> {
    if base_values.len() != ir.num_base_vars() {
        return None;
    }

    let mut group_lists: BTreeMap<GroupListId, BTreeMap<StudentId, u32>> = BTreeMap::new();
    for (&group_list_id, placements) in fixed_group_lists {
        if !params.group_lists.group_list_map.contains(&group_list_id) {
            return None;
        }
        for (&student_id, &group) in placements {
            if !params.students.student_map.contains(&student_id) {
                return None;
            }
            GroupNum::new(params, group_list_id, group as usize)?;
        }
        if !placements.is_empty() {
            group_lists.insert(group_list_id, placements.clone());
        }
    }

    // Global week index -> (PeriodId, WeekId) in canonical walk order.
    let week_info: Vec<(PeriodId, WeekId)> = params
        .walk_weeks()
        .map(|(period_id, week_id, _week)| (period_id, week_id))
        .collect();

    let mut interrogations: BTreeMap<(SlotId, WeekId), BTreeSet<u32>> = BTreeMap::new();

    for (id, var, kind) in ir.iter_base_vars() {
        let value = base_values[id.index()];
        let bounds = kind.bounds();
        if value < bounds.min || value > bounds.max {
            return None;
        }

        match var {
            Var::StudentInGroup {
                group_list,
                student,
                group,
            } => {
                if value <= 0 {
                    continue;
                }
                if !params.group_lists.group_list_map.contains(group_list) {
                    return None;
                }
                if fixed_group_lists.contains_key(group_list) {
                    return None;
                }
                if !params.students.student_map.contains(student) {
                    return None;
                }
                if GroupNum::new(params, *group_list, group.index()).as_ref() != Some(group) {
                    return None;
                }
                let prev = group_lists
                    .entry(*group_list)
                    .or_default()
                    .insert(*student, group.index() as u32);
                if prev.is_some() {
                    // Student assigned to >= 2 groups in the same group list.
                    return None;
                }
            }
            Var::GroupInInterrogation { slot, week, group } => {
                if value <= 0 {
                    continue;
                }
                let &(period_id, week_id) = week_info.get(week.0)?;
                if !params.is_interrogation_possible(*slot, week_id) {
                    return None;
                }
                let expected_gl = tools::group_list_for_slot(params, period_id, *slot)?;
                if GroupNum::new(params, expected_gl, group.index()).as_ref() != Some(group) {
                    return None;
                }
                interrogations
                    .entry((*slot, week_id))
                    .or_default()
                    .insert(group.index() as u32);
            }
        }
    }

    let mut colloscope = Colloscope::default();
    for ((slot_id, week_id), groups) in interrogations {
        colloscope.set_interrogation(slot_id, week_id, groups);
    }
    for (group_list_id, placements) in group_lists {
        colloscope.set_group_list(group_list_id, placements);
    }
    Some(colloscope)
}

/// Solve `ir` with the epoch-based heuristic IR solver, streaming throttled
/// [`IrSolverEvent::Snapshot`]s, verified [`IrSolverEvent::Incumbent`]s, and the terminal
/// [`IrSolverEvent::Finished`] event to `on_event`.
pub fn solve_configured_ir_with_events<F>(
    params: &Parameters,
    ir: &ConfiguredIrModel,
    config: &HeuristicConfig,
    cancel: &CancelToken,
    on_event: F,
) -> Result<SolveOutcome, SolveError>
where
    F: FnMut(IrSolverEvent),
{
    let plan = build_ir_epoch_plan(params, ir);
    HeuristicSolver::solve_with_events(ir, &plan, config, cancel, on_event)
}

/// Convenience wrapper around [`solve_configured_ir_with_events`] ignoring intermediate events.
pub fn solve_configured_ir(
    params: &Parameters,
    ir: &ConfiguredIrModel,
    config: &HeuristicConfig,
    cancel: &CancelToken,
) -> Result<SolveOutcome, SolveError> {
    let plan = build_ir_epoch_plan(params, ir);
    HeuristicSolver::solve(ir, &plan, config, cancel)
}
