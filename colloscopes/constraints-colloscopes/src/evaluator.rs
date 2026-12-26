//! Native programmatic evaluator ([`ColloscopeEvaluator`]) for colloscope constraints
//! and objectives, backed directly by the canonical IR (`collomatique-model-ir`).
//!
//! Because the canonical IR depends only on [`Parameters`], editing a [`Colloscope`]
//! (interrogations or group placements) requires **zero** IR reconstruction: each
//! check encodes the `Colloscope` directly into a reusable [`ColloscopeEvalScratch`]
//! buffer and evaluates the compiled DAG in exact `i64` arithmetic.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use collomatique_ilp_modeler::ConstraintSource;
use collomatique_model_ir::{
    BaseVarId, BuildMode, CompiledEvaluator, ConstraintId, EvalScratch, MinimalBlame, VarKind,
};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::ids::{GroupListId, SlotId, StudentId, WeekId};
use ordered_float::OrderedFloat;

use crate::config::{ConfiguredConstraintDesc, ConfiguredObjectiveTag};
use crate::convert::ConvertError;
use crate::group_list_checker::GroupListViolation;
use crate::ir_builder::{
    ObjectiveTag, build_group_lists_ir, build_ir, compute_concerned_students_by_group_list,
    is_pure_group_list_constraint_for,
};
use crate::types::{
    ConstraintDesc, PreferenceConstraint, ProgressiveConstraint, QualityConstraint,
    StructuralConstraint,
};
use crate::vars::Var;
use crate::{ConfiguredColloscopeModel, ConfiguredIrModel};

/// Reusable scratch buffers for [`ColloscopeEvaluator`] evaluations.
///
/// Reusing the same `ColloscopeEvalScratch` across repeated `check_with_scratch` calls
/// avoids allocating base-value and DAG evaluation vectors on every edit.
#[derive(Debug, Clone)]
pub struct ColloscopeEvalScratch {
    full_base_values: Vec<i64>,
    full_eval_scratch: EvalScratch,
    gl_base_values: Vec<i64>,
    gl_eval_scratch: EvalScratch,
}

#[derive(Debug, Clone)]
struct GroupListMeta {
    group_count: usize,
    /// Map from every concerned student $s \in S(L)$ to the starting offset of its
    /// contiguous `StudentInGroup` slice in [`GroupListsCore::eval`] (length `group_count`).
    ///
    /// Concerned students are pre-inserted with the sentinel [`usize::MAX`] before scanning
    /// `eval.base_vars()`, so that even when `group_count == 0` (no `StudentInGroup`
    /// variables exist) `contains_key` remains the exact membership oracle distinguishing
    /// concerned students from `StudentNotConcernedByGroupList`, while any uninitialized
    /// offset when `group_count > 0` is caught immediately.
    student_offsets: HashMap<StudentId, usize>,
    /// All constraint IDs in [`GroupListsCore::eval`] belonging to this group list.
    constraint_ids: Vec<ConstraintId>,
}

/// Compiled pure group-lists IR evaluator shared by [`ColloscopeEvaluator`] and
/// [`crate::check_group_list`] / [`crate::check_group_lists`].
#[derive(Debug, Clone)]
pub(crate) struct GroupListsCore {
    pub(crate) eval: CompiledEvaluator<Var, ConstraintDesc, ObjectiveTag>,
    group_list_order: Vec<GroupListId>,
    group_lists: HashMap<GroupListId, GroupListMeta>,
}

impl GroupListsCore {
    pub(crate) fn new(params: &Parameters, only_group_list: Option<GroupListId>) -> Self {
        let eval = build_group_lists_ir(params, only_group_list).into_evaluator();

        let group_list_order: Vec<GroupListId> = match only_group_list {
            Some(gl_id) => {
                if params.group_lists.group_list_map.contains(&gl_id) {
                    vec![gl_id]
                } else {
                    Vec::new()
                }
            }
            None => params.group_lists.group_list_map.keys().collect(),
        };

        // Compute concerned students S(L) once across all (period, subject) associations
        // for the target group list(s).
        let concerned_by_gl = compute_concerned_students_by_group_list(params, only_group_list);

        let mut group_lists = HashMap::with_capacity(group_list_order.len());
        for &gl_id in &group_list_order {
            let gl = params
                .group_lists
                .group_list_map
                .get(&gl_id)
                .expect("group_list_order contains only existing group lists");
            let group_count = gl.params().group_names.len();
            let concerned = concerned_by_gl.get(&gl_id);
            let mut student_offsets = HashMap::with_capacity(concerned.map_or(0, BTreeSet::len));
            if let Some(students) = concerned {
                for &student in students {
                    student_offsets.insert(student, usize::MAX);
                }
            }
            group_lists.insert(
                gl_id,
                GroupListMeta {
                    group_count,
                    student_offsets,
                    constraint_ids: Vec::new(),
                },
            );
        }

        // Single linear pass over eval base variables to record contiguous offsets.
        for (idx, (var, _kind)) in eval.base_vars().iter().enumerate() {
            if let Var::StudentInGroup {
                group_list,
                student,
                group,
            } = var
            {
                let meta = group_lists
                    .get_mut(group_list)
                    .expect("group_lists eval StudentInGroup references known group list");
                let g_idx = group.index();
                if g_idx == 0 {
                    let prev = meta.student_offsets.insert(*student, idx);
                    debug_assert_eq!(
                        prev,
                        Some(usize::MAX),
                        "group_lists eval StudentInGroup g=0 must overwrite pre-inserted sentinel"
                    );
                } else {
                    debug_assert_eq!(
                        meta.student_offsets[student].checked_add(g_idx),
                        Some(idx),
                        "group_lists eval StudentInGroup base vars must be contiguous"
                    );
                }
            }
        }

        #[cfg(debug_assertions)]
        for meta in group_lists.values() {
            if meta.group_count == 0 {
                for &off in meta.student_offsets.values() {
                    debug_assert_eq!(
                        off,
                        usize::MAX,
                        "zero-group list must retain usize::MAX sentinel offsets"
                    );
                }
            } else {
                for &off in meta.student_offsets.values() {
                    debug_assert_ne!(
                        off,
                        usize::MAX,
                        "non-zero-group list must resolve every concerned student offset"
                    );
                    debug_assert!(
                        off + meta.group_count <= eval.num_base_vars(),
                        "resolved student offset slice must fit within eval base vars"
                    );
                }
            }
        }

        // Partition eval constraint IDs by GroupListId for targeted single-list checks.
        for (cid, _expr, desc) in eval.iter_constraints() {
            if let Some(gl_id) = group_list_id_of_desc(desc)
                && let Some(meta) = group_lists.get_mut(&gl_id)
            {
                meta.constraint_ids.push(cid);
            }
        }

        Self {
            eval,
            group_list_order,
            group_lists,
        }
    }

    pub(crate) fn check_single_minimal_blame(
        &self,
        colloscope: &Colloscope,
        gl_id: GroupListId,
        buf: &mut Vec<i64>,
        scratch: &mut EvalScratch,
    ) -> MinimalBlame<ConstraintDesc> {
        let Some(meta) = self.group_lists.get(&gl_id) else {
            return MinimalBlame::new();
        };
        self.encode_single(colloscope, gl_id, meta, buf);
        let ir_blame = self
            .eval
            .minimal_blame_subset(buf, &meta.constraint_ids, scratch)
            .expect("encoded group-list values and constraint IDs are valid");

        let mut blame = MinimalBlame::new();
        for desc in ir_blame.iter() {
            blame.push((*desc).clone());
        }
        Self::collect_not_concerned_for_list(colloscope, gl_id, meta, |student| {
            blame.push(
                PreferenceConstraint::StudentNotConcernedByGroupList {
                    student,
                    group_list: gl_id,
                }
                .into(),
            );
        });
        blame
    }

    pub(crate) fn check_all_minimal_blame(
        &self,
        colloscope: &Colloscope,
        buf: &mut Vec<i64>,
        scratch: &mut EvalScratch,
    ) -> MinimalBlame<ConstraintDesc> {
        self.encode_all(colloscope, buf);
        let ir_blame = self
            .eval
            .minimal_blame(buf, scratch)
            .expect("encoded group-list values are valid");

        let mut blame = MinimalBlame::new();
        for desc in ir_blame.iter() {
            blame.push((*desc).clone());
        }
        self.collect_all_not_concerned_descs(colloscope, |desc| {
            blame.push(desc);
        });
        blame
    }

    pub(crate) fn check_single_violations(
        &self,
        colloscope: &Colloscope,
        gl_id: GroupListId,
        buf: &mut Vec<i64>,
        scratch: &mut EvalScratch,
    ) -> Vec<GroupListViolation> {
        let Some(meta) = self.group_lists.get(&gl_id) else {
            return Vec::new();
        };
        self.encode_single(colloscope, gl_id, meta, buf);
        let violated_ids = self
            .eval
            .check_subset(buf, &meta.constraint_ids, scratch)
            .expect("encoded group-list values and constraint IDs are valid");

        let mut violations = Vec::with_capacity(violated_ids.len());
        for cid in violated_ids {
            let desc = self.eval.constraint_desc(cid);
            if let Some(v) = constraint_desc_to_group_list_violation(desc) {
                violations.push(v);
            } else {
                debug_assert!(
                    false,
                    "unexpected non-GroupListViolation constraint violated in group_lists_ir: {desc:?}"
                );
            }
        }
        Self::collect_not_concerned_for_list(colloscope, gl_id, meta, |student| {
            violations.push(GroupListViolation::StudentNotConcerned {
                student,
                group_list: gl_id,
            });
        });
        violations
    }

    pub(crate) fn check_all_violations(
        &self,
        colloscope: &Colloscope,
        buf: &mut Vec<i64>,
        scratch: &mut EvalScratch,
    ) -> Vec<GroupListViolation> {
        self.encode_all(colloscope, buf);
        let violated_ids = self
            .eval
            .check(buf, scratch)
            .expect("encoded group-list values are valid");

        let mut violations = Vec::with_capacity(violated_ids.len());
        for cid in violated_ids {
            let desc = self.eval.constraint_desc(cid);
            if let Some(v) = constraint_desc_to_group_list_violation(desc) {
                violations.push(v);
            } else {
                debug_assert!(
                    false,
                    "unexpected non-GroupListViolation constraint violated in group_lists_ir: {desc:?}"
                );
            }
        }
        for &gl_id in &self.group_list_order {
            if let Some(meta) = self.group_lists.get(&gl_id) {
                Self::collect_not_concerned_for_list(colloscope, gl_id, meta, |student| {
                    violations.push(GroupListViolation::StudentNotConcerned {
                        student,
                        group_list: gl_id,
                    });
                });
            }
        }
        violations
    }

    #[inline]
    fn encode_list_into(
        colloscope: &Colloscope,
        gl_id: GroupListId,
        meta: &GroupListMeta,
        buf: &mut [i64],
    ) {
        if meta.group_count == 0 {
            return;
        }
        if let Some(placements) = colloscope.group_list(gl_id) {
            for (&student, &g) in placements {
                let g = g as usize;
                if g < meta.group_count
                    && let Some(&offset) = meta.student_offsets.get(&student)
                {
                    buf[offset + g] = 1;
                }
            }
        }
    }

    fn encode_all(&self, colloscope: &Colloscope, buf: &mut Vec<i64>) {
        let expected = self.eval.num_base_vars();
        if buf.len() != expected {
            buf.resize(expected, 0);
        }
        buf.fill(0);

        for &gl_id in &self.group_list_order {
            if let Some(meta) = self.group_lists.get(&gl_id) {
                Self::encode_list_into(colloscope, gl_id, meta, buf);
            }
        }
    }

    fn encode_single(
        &self,
        colloscope: &Colloscope,
        gl_id: GroupListId,
        meta: &GroupListMeta,
        buf: &mut Vec<i64>,
    ) {
        let expected = self.eval.num_base_vars();
        if buf.len() != expected {
            buf.resize(expected, 0);
        }
        buf.fill(0);

        Self::encode_list_into(colloscope, gl_id, meta, buf);
    }

    #[inline]
    fn collect_not_concerned_for_list(
        colloscope: &Colloscope,
        gl_id: GroupListId,
        meta: &GroupListMeta,
        mut emit: impl FnMut(StudentId),
    ) {
        if let Some(placements) = colloscope.group_list(gl_id) {
            for &student in placements.keys() {
                if !meta.student_offsets.contains_key(&student) {
                    emit(student);
                }
            }
        }
    }

    pub(crate) fn collect_all_not_concerned_descs(
        &self,
        colloscope: &Colloscope,
        mut emit: impl FnMut(ConstraintDesc),
    ) {
        for &gl_id in &self.group_list_order {
            if let Some(meta) = self.group_lists.get(&gl_id) {
                Self::collect_not_concerned_for_list(colloscope, gl_id, meta, |student| {
                    emit(
                        PreferenceConstraint::StudentNotConcernedByGroupList {
                            student,
                            group_list: gl_id,
                        }
                        .into(),
                    );
                });
            }
        }
    }
}

#[derive(Debug, Clone)]
struct EncodedGroupList {
    group_count: usize,
    student_offsets: HashMap<StudentId, usize>,
}

/// Shared zero-allocation base-variable encoder and structural validator for
/// [`ColloscopeEvaluator`] and [`ConfiguredColloscopeEvaluator`].
#[derive(Debug, Clone)]
struct BaseVarEncoder {
    num_base_vars: usize,
    /// Maps free group lists present in `base_vars` to their contiguous offsets.
    group_lists: HashMap<GroupListId, EncodedGroupList>,
    slot_index: HashMap<SlotId, usize>,
    week_index: HashMap<WeekId, usize>,
    num_weeks: usize,
    /// Flat 2D table `[slot_idx * num_weeks + week_idx] -> Option<(base_offset, group_count)>`
    /// into the evaluator's base-variable array.
    cell_offsets: Vec<Option<(usize, usize)>>,
}

impl BaseVarEncoder {
    fn from_base_vars(params: &Parameters, base_vars: &[(Var, VarKind)]) -> Self {
        let num_base_vars = base_vars.len();
        let mut group_lists: HashMap<GroupListId, EncodedGroupList> = HashMap::new();

        // Dense slot and week indices for O(1) GroupInInterrogation encoding.
        let mut slot_index = HashMap::new();
        for (slot_id, _) in params.slots.all_slots() {
            let idx = slot_index.len();
            slot_index.insert(*slot_id, idx);
        }
        let num_slots = slot_index.len();

        let mut week_index = HashMap::new();
        for (global_week, (_period_id, week_id, _week_desc)) in params.walk_weeks().enumerate() {
            week_index.insert(week_id, global_week);
        }
        let num_weeks = week_index.len();
        let mut cell_offsets: Vec<Option<(usize, usize)>> = vec![None; num_slots * num_weeks];

        // Single linear pass over base variables to populate contiguous offsets.
        for (idx, (var, _kind)) in base_vars.iter().enumerate() {
            match var {
                Var::StudentInGroup {
                    group_list,
                    student,
                    group,
                } => {
                    let entry = group_lists.entry(*group_list).or_insert_with(|| {
                        let group_count = params
                            .group_lists
                            .group_list_map
                            .get(group_list)
                            .expect("StudentInGroup references known group list")
                            .params()
                            .group_names
                            .len();
                        EncodedGroupList {
                            group_count,
                            student_offsets: HashMap::new(),
                        }
                    });
                    let g_idx = group.index();
                    if g_idx == 0 {
                        entry.student_offsets.insert(*student, idx);
                    } else {
                        debug_assert_eq!(
                            entry.student_offsets[student] + g_idx,
                            idx,
                            "StudentInGroup base vars must be contiguous per (group_list, student)"
                        );
                    }
                }
                Var::GroupInInterrogation { slot, week, group } => {
                    let si = slot_index[slot];
                    let wi = week.0;
                    let slot_cell = &mut cell_offsets[si * num_weeks + wi];
                    let g_idx = group.index();
                    if g_idx == 0 {
                        *slot_cell = Some((idx, 1));
                    } else {
                        let (base_off, count) = slot_cell
                            .as_mut()
                            .expect("group 0 must precede higher group indices");
                        debug_assert_eq!(
                            *base_off + g_idx,
                            idx,
                            "GroupInInterrogation base vars must be contiguous per (slot, week)"
                        );
                        *count = g_idx + 1;
                    }
                }
            }
        }

        Self {
            num_base_vars,
            group_lists,
            slot_index,
            week_index,
            num_weeks,
            cell_offsets,
        }
    }

    fn encode(&self, colloscope: &Colloscope, buf: &mut Vec<i64>) {
        if buf.len() != self.num_base_vars {
            buf.resize(self.num_base_vars, 0);
        }
        buf.fill(0);

        for (gl_id, placements) in colloscope.group_lists_iter() {
            let Some(gl) = self.group_lists.get(&gl_id) else {
                continue;
            };
            if gl.group_count == 0 {
                continue;
            }
            for (&student, &g) in placements {
                let g = g as usize;
                if g < gl.group_count
                    && let Some(&offset) = gl.student_offsets.get(&student)
                {
                    buf[offset + g] = 1;
                }
            }
        }

        if self.num_weeks > 0 {
            for ((slot_id, week_id), assigned_groups) in colloscope.iter() {
                let (Some(&si), Some(&wi)) =
                    (self.slot_index.get(&slot_id), self.week_index.get(&week_id))
                else {
                    continue;
                };
                let Some((offset, group_count)) = self.cell_offsets[si * self.num_weeks + wi]
                else {
                    continue;
                };
                for &g in assigned_groups {
                    let g = g as usize;
                    if g < group_count {
                        buf[offset + g] = 1;
                    }
                }
            }
        }
    }

    fn validate_compatible(
        &self,
        params: &Parameters,
        colloscope: &Colloscope,
        fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    ) -> Result<(), ConvertError> {
        // 1. Validate group-list placements.
        for (gl_id, placements) in colloscope.group_lists_iter() {
            let Some(gl) = params.group_lists.group_list_map.get(&gl_id) else {
                return Err(ConvertError::ColloscopeNotCompatibleWithParams);
            };
            let group_count = gl.params().group_names.len();
            for (&student_id, &g) in placements {
                if !params.students.student_map.contains(&student_id) {
                    return Err(ConvertError::ColloscopeNotCompatibleWithParams);
                }
                if (g as usize) >= group_count {
                    return Err(ConvertError::ColloscopeNotCompatibleWithParams);
                }
            }
        }

        // 2. Validate exact agreement with fixed_group_lists.
        let empty = BTreeMap::new();
        for (&gl_id, fixed_placements) in fixed_group_lists {
            if colloscope.group_list(gl_id).unwrap_or(&empty) != fixed_placements {
                return Err(ConvertError::ColloscopeNotCompatibleWithParams);
            }
        }

        // 3. Validate interrogation rows.
        for ((slot_id, week_id), assigned_groups) in colloscope.iter() {
            let (Some(&si), Some(&wi)) =
                (self.slot_index.get(&slot_id), self.week_index.get(&week_id))
            else {
                return Err(ConvertError::ColloscopeNotCompatibleWithParams);
            };
            if !params.is_interrogation_possible(slot_id, week_id) {
                return Err(ConvertError::ColloscopeNotCompatibleWithParams);
            }
            let Some((_, group_count)) = self.cell_offsets[si * self.num_weeks + wi] else {
                return Err(ConvertError::ColloscopeNotCompatibleWithParams);
            };
            for &g in assigned_groups {
                if (g as usize) >= group_count {
                    return Err(ConvertError::ColloscopeNotCompatibleWithParams);
                }
            }
        }

        Ok(())
    }
}

/// Programmatic constraint checker and objective evaluator for a fixed [`Parameters`].
#[derive(Debug, Clone)]
pub struct ColloscopeEvaluator {
    full_eval: CompiledEvaluator<Var, ConstraintDesc, ObjectiveTag>,
    gl_core: GroupListsCore,
    encoder: BaseVarEncoder,
}

impl ColloscopeEvaluator {
    /// Compile an evaluator in [`BuildMode::CheckerOnly`] (omitting objective terms and
    /// objective-only extras for minimal build and evaluation cost).
    pub fn new(params: &Parameters) -> Self {
        Self::new_with_mode(params, BuildMode::CheckerOnly)
    }

    /// Compile an evaluator with an explicit [`BuildMode`] (`CheckerOnly` or `Full`).
    ///
    /// Use [`BuildMode::Full`] when calling [`Self::eval_objective`] or
    /// [`Self::eval_objective_by_tag`].
    pub fn new_with_mode(params: &Parameters, mode: BuildMode) -> Self {
        let full_eval = build_ir(params, mode).into_evaluator();
        let gl_core = GroupListsCore::new(params, None);
        let encoder = BaseVarEncoder::from_base_vars(params, full_eval.base_vars());

        Self {
            full_eval,
            gl_core,
            encoder,
        }
    }

    /// Allocate a reusable [`ColloscopeEvalScratch`] sized for this evaluator.
    pub fn new_scratch(&self) -> ColloscopeEvalScratch {
        ColloscopeEvalScratch {
            full_base_values: vec![0; self.full_eval.num_base_vars()],
            full_eval_scratch: self.full_eval.new_scratch(),
            gl_base_values: vec![0; self.gl_core.eval.num_base_vars()],
            gl_eval_scratch: self.gl_core.eval.new_scratch(),
        }
    }

    /// Access the underlying compiled evaluator for the full colloscope model.
    #[inline]
    pub fn full_evaluator(&self) -> &CompiledEvaluator<Var, ConstraintDesc, ObjectiveTag> {
        &self.full_eval
    }

    /// Access the underlying compiled evaluator for the pure group-lists model.
    #[inline]
    pub fn group_lists_evaluator(&self) -> &CompiledEvaluator<Var, ConstraintDesc, ObjectiveTag> {
        &self.gl_core.eval
    }

    /// Validate that `colloscope` is structurally compatible with `params` and
    /// agrees exactly with `fixed_group_lists`.
    ///
    /// Rejects unknown group lists/students/slots/weeks, out-of-range group indices,
    /// disagreements with `fixed_group_lists`, and interrogations placed on impossible
    /// or unassociated/zero-group `(slot, week)` cells. Existing students who are not
    /// concerned by a free group list are accepted here (and reported as
    /// `StudentNotConcernedByGroupList` violations during checking).
    pub fn validate_compatible(
        &self,
        params: &Parameters,
        colloscope: &Colloscope,
        fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    ) -> Result<(), ConvertError> {
        self.encoder
            .validate_compatible(params, colloscope, fixed_group_lists)
    }

    // -----------------------------------------------------------------------
    // Full colloscope checks
    // -----------------------------------------------------------------------

    /// Check all constraints (schedule + group lists + non-concerned placements) on
    /// `colloscope` and return the minimal blame set.
    pub fn check(&self, colloscope: &Colloscope) -> MinimalBlame<ConstraintDesc> {
        let mut scratch = self.new_scratch();
        self.check_with_scratch(colloscope, &mut scratch)
    }

    /// Allocation-free (for DAG evaluation) version of [`Self::check`] using `scratch`.
    pub fn check_with_scratch(
        &self,
        colloscope: &Colloscope,
        scratch: &mut ColloscopeEvalScratch,
    ) -> MinimalBlame<ConstraintDesc> {
        self.encode_full(colloscope, &mut scratch.full_base_values);
        let ir_blame = self
            .full_eval
            .minimal_blame(&scratch.full_base_values, &mut scratch.full_eval_scratch)
            .expect("encoded base values are always valid");

        let mut blame = MinimalBlame::new();
        for desc in ir_blame.iter() {
            blame.push((*desc).clone());
        }
        self.gl_core
            .collect_all_not_concerned_descs(colloscope, |desc| {
                blame.push(desc);
            });
        blame
    }

    /// Check all constraints and return every violated [`ConstraintDesc`] without
    /// [`MinimalBlame`] subsumption pruning.
    pub fn check_all_violations(&self, colloscope: &Colloscope) -> Vec<ConstraintDesc> {
        let mut scratch = self.new_scratch();
        self.check_all_violations_with_scratch(colloscope, &mut scratch)
    }

    /// Reusable-scratch version of [`Self::check_all_violations`].
    pub fn check_all_violations_with_scratch(
        &self,
        colloscope: &Colloscope,
        scratch: &mut ColloscopeEvalScratch,
    ) -> Vec<ConstraintDesc> {
        self.encode_full(colloscope, &mut scratch.full_base_values);
        let violated_ids = self
            .full_eval
            .check(&scratch.full_base_values, &mut scratch.full_eval_scratch)
            .expect("encoded base values are always valid");

        let mut violations: Vec<ConstraintDesc> = violated_ids
            .into_iter()
            .map(|cid| self.full_eval.constraint_desc(cid).clone())
            .collect();
        self.gl_core
            .collect_all_not_concerned_descs(colloscope, |desc| {
                violations.push(desc);
            });
        violations
    }

    // -----------------------------------------------------------------------
    // Targeted group-list checks
    // -----------------------------------------------------------------------

    /// Check a single group list and return its [`MinimalBlame<ConstraintDesc>`].
    pub fn check_group_list(
        &self,
        colloscope: &Colloscope,
        gl_id: GroupListId,
    ) -> MinimalBlame<ConstraintDesc> {
        let mut scratch = self.new_scratch();
        self.check_group_list_with_scratch(colloscope, gl_id, &mut scratch)
    }

    /// Reusable-scratch version of [`Self::check_group_list`].
    pub fn check_group_list_with_scratch(
        &self,
        colloscope: &Colloscope,
        gl_id: GroupListId,
        scratch: &mut ColloscopeEvalScratch,
    ) -> MinimalBlame<ConstraintDesc> {
        self.gl_core.check_single_minimal_blame(
            colloscope,
            gl_id,
            &mut scratch.gl_base_values,
            &mut scratch.gl_eval_scratch,
        )
    }

    /// Check all group lists and return their combined [`MinimalBlame<ConstraintDesc>`].
    pub fn check_group_lists(&self, colloscope: &Colloscope) -> MinimalBlame<ConstraintDesc> {
        let mut scratch = self.new_scratch();
        self.check_group_lists_with_scratch(colloscope, &mut scratch)
    }

    /// Reusable-scratch version of [`Self::check_group_lists`].
    pub fn check_group_lists_with_scratch(
        &self,
        colloscope: &Colloscope,
        scratch: &mut ColloscopeEvalScratch,
    ) -> MinimalBlame<ConstraintDesc> {
        self.gl_core.check_all_minimal_blame(
            colloscope,
            &mut scratch.gl_base_values,
            &mut scratch.gl_eval_scratch,
        )
    }

    /// Check a single group list and return all [`GroupListViolation`]s (unpruned, matching
    /// [`crate::check_group_list`]).
    pub fn check_group_list_violations(
        &self,
        colloscope: &Colloscope,
        gl_id: GroupListId,
    ) -> Vec<GroupListViolation> {
        let mut scratch = self.new_scratch();
        self.check_group_list_violations_with_scratch(colloscope, gl_id, &mut scratch)
    }

    /// Reusable-scratch version of [`Self::check_group_list_violations`].
    pub fn check_group_list_violations_with_scratch(
        &self,
        colloscope: &Colloscope,
        gl_id: GroupListId,
        scratch: &mut ColloscopeEvalScratch,
    ) -> Vec<GroupListViolation> {
        self.gl_core.check_single_violations(
            colloscope,
            gl_id,
            &mut scratch.gl_base_values,
            &mut scratch.gl_eval_scratch,
        )
    }

    /// Check all group lists and return all [`GroupListViolation`]s (unpruned, matching
    /// [`crate::check_group_lists`]).
    pub fn check_group_lists_violations(&self, colloscope: &Colloscope) -> Vec<GroupListViolation> {
        let mut scratch = self.new_scratch();
        self.check_group_lists_violations_with_scratch(colloscope, &mut scratch)
    }

    /// Reusable-scratch version of [`Self::check_group_lists_violations`].
    pub fn check_group_lists_violations_with_scratch(
        &self,
        colloscope: &Colloscope,
        scratch: &mut ColloscopeEvalScratch,
    ) -> Vec<GroupListViolation> {
        self.gl_core.check_all_violations(
            colloscope,
            &mut scratch.gl_base_values,
            &mut scratch.gl_eval_scratch,
        )
    }

    // -----------------------------------------------------------------------
    // Objective evaluation (meaningful when built with BuildMode::Full)
    // -----------------------------------------------------------------------

    /// Evaluate the total objective value on `colloscope`.
    ///
    /// Returns `0.0` if this evaluator was constructed in [`BuildMode::CheckerOnly`].
    pub fn eval_objective(&self, colloscope: &Colloscope) -> f64 {
        let mut scratch = self.new_scratch();
        self.eval_objective_with_scratch(colloscope, &mut scratch)
    }

    /// Reusable-scratch version of [`Self::eval_objective`].
    pub fn eval_objective_with_scratch(
        &self,
        colloscope: &Colloscope,
        scratch: &mut ColloscopeEvalScratch,
    ) -> f64 {
        self.encode_full(colloscope, &mut scratch.full_base_values);
        self.full_eval
            .eval_objective(&scratch.full_base_values, &mut scratch.full_eval_scratch)
            .expect("encoded base values are valid")
    }

    /// Evaluate the objective decomposed by [`ObjectiveTag`].
    ///
    /// Returns an empty map if this evaluator was constructed in [`BuildMode::CheckerOnly`].
    pub fn eval_objective_by_tag(&self, colloscope: &Colloscope) -> HashMap<ObjectiveTag, f64> {
        let mut scratch = self.new_scratch();
        self.eval_objective_by_tag_with_scratch(colloscope, &mut scratch)
    }

    /// Reusable-scratch version of [`Self::eval_objective_by_tag`].
    pub fn eval_objective_by_tag_with_scratch(
        &self,
        colloscope: &Colloscope,
        scratch: &mut ColloscopeEvalScratch,
    ) -> HashMap<ObjectiveTag, f64> {
        self.encode_full(colloscope, &mut scratch.full_base_values);
        self.full_eval
            .eval_objective_by_tag(&scratch.full_base_values, &mut scratch.full_eval_scratch)
            .expect("encoded base values are valid")
    }

    // -----------------------------------------------------------------------
    // Internal zero-allocation encoding helpers
    // -----------------------------------------------------------------------

    fn encode_full(&self, colloscope: &Colloscope, buf: &mut Vec<i64>) {
        self.encoder.encode(colloscope, buf);
    }
}

#[derive(Debug, Clone)]
enum ConfiguredEvalBackend {
    Legacy {
        evaluator: ColloscopeEvaluator,
        active_constraint_ids: Vec<ConstraintId>,
        fixed_pins: Vec<(BaseVarId, Var, OrderedFloat<f64>)>,
    },
    IrNative {
        eval: CompiledEvaluator<Var, ConfiguredConstraintDesc, ConfiguredObjectiveTag>,
        encoder: BaseVarEncoder,
        gl_core: GroupListsCore,
        fixed_group_list_ids: Vec<GroupListId>,
    },
}

/// Programmatic constraint evaluator for a [`ConfiguredIrModel`] (or legacy
/// [`ConfiguredColloscopeModel`]).
///
/// Mirrors the exact active hard-constraint subset and fixed variable pins of
/// the configured model, combined with all pure group-list constraints for
/// `fixed_group_lists` and `StudentNotConcernedByGroupList` checks, without
/// invoking an ILP solver.
#[derive(Debug, Clone)]
pub struct ConfiguredColloscopeEvaluator {
    backend: ConfiguredEvalBackend,
}

impl ConfiguredColloscopeEvaluator {
    /// Compile a configured evaluator matching a legacy [`ConfiguredColloscopeModel`]
    /// and `fixed_group_lists` on `params`.
    pub fn new(
        params: &Parameters,
        model: &ConfiguredColloscopeModel,
        fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    ) -> Self {
        let evaluator = ColloscopeEvaluator::new(params);

        let mut kept_descs: HashSet<&ConstraintDesc> = HashSet::new();
        let mut seen_pins: HashSet<(Var, OrderedFloat<f64>)> = HashSet::new();
        let mut fixed_pins: Vec<(BaseVarId, Var, OrderedFloat<f64>)> = Vec::new();

        for (_constraint, source) in model.checker_problem().get_constraints() {
            match source {
                ConstraintSource::User(ConfiguredConstraintDesc::Inner(inner)) => {
                    kept_descs.insert(inner);
                }
                ConstraintSource::User(ConfiguredConstraintDesc::Fixed { var, value }) => {
                    if seen_pins.insert((var.clone(), *value)) {
                        if let Some(base_id) = evaluator.full_evaluator().base_var_id(var) {
                            fixed_pins.push((base_id, var.clone(), *value));
                        } else {
                            debug_assert!(
                                false,
                                "Fixed pin references variable absent from canonical evaluator: {var:?}"
                            );
                        }
                    }
                }
                ConstraintSource::DefiningExtra { .. } => {}
            }
        }

        let active_constraint_ids: Vec<ConstraintId> = evaluator
            .full_evaluator()
            .iter_constraints()
            .filter_map(|(cid, _expr, desc)| {
                (kept_descs.contains(desc)
                    || is_pure_group_list_constraint_for(desc, fixed_group_lists))
                .then_some(cid)
            })
            .collect();

        Self {
            backend: ConfiguredEvalBackend::Legacy {
                evaluator,
                active_constraint_ids,
                fixed_pins,
            },
        }
    }

    /// Compile a configured evaluator directly from a [`ConfiguredIrModel`] and
    /// `fixed_group_lists` on `params` without touching `ilp-modeler` or rebuilding
    /// the canonical IR.
    pub fn from_ir(
        params: &Parameters,
        ir: &ConfiguredIrModel,
        fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    ) -> Self {
        let checker_ir = ir.without_objectives();
        let eval = CompiledEvaluator::from_owned_model(checker_ir);
        let encoder = BaseVarEncoder::from_base_vars(params, eval.base_vars());
        let gl_core = GroupListsCore::new(params, None);
        let fixed_group_list_ids: Vec<GroupListId> = fixed_group_lists.keys().copied().collect();

        Self {
            backend: ConfiguredEvalBackend::IrNative {
                eval,
                encoder,
                gl_core,
                fixed_group_list_ids,
            },
        }
    }

    /// Allocate a reusable [`ColloscopeEvalScratch`] sized for this evaluator.
    pub fn new_scratch(&self) -> ColloscopeEvalScratch {
        match &self.backend {
            ConfiguredEvalBackend::Legacy { evaluator, .. } => evaluator.new_scratch(),
            ConfiguredEvalBackend::IrNative { eval, gl_core, .. } => ColloscopeEvalScratch {
                full_base_values: vec![0; eval.num_base_vars()],
                full_eval_scratch: eval.new_scratch(),
                gl_base_values: vec![0; gl_core.eval.num_base_vars()],
                gl_eval_scratch: gl_core.eval.new_scratch(),
            },
        }
    }

    /// Validate that `colloscope` is structurally compatible with `params` and
    /// agrees with `fixed_group_lists`.
    pub fn validate_compatible(
        &self,
        params: &Parameters,
        colloscope: &Colloscope,
        fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    ) -> Result<(), ConvertError> {
        match &self.backend {
            ConfiguredEvalBackend::Legacy { evaluator, .. } => {
                evaluator.validate_compatible(params, colloscope, fixed_group_lists)
            }
            ConfiguredEvalBackend::IrNative { encoder, .. } => {
                encoder.validate_compatible(params, colloscope, fixed_group_lists)
            }
        }
    }

    /// Check all active configured constraints, group lists, and fixed pins on `colloscope`
    /// and return the minimal blame set.
    pub fn check(&self, colloscope: &Colloscope) -> MinimalBlame<ConfiguredConstraintDesc> {
        let mut scratch = self.new_scratch();
        self.check_with_scratch(colloscope, &mut scratch)
    }

    /// Reusable-scratch version of [`Self::check`].
    pub fn check_with_scratch(
        &self,
        colloscope: &Colloscope,
        scratch: &mut ColloscopeEvalScratch,
    ) -> MinimalBlame<ConfiguredConstraintDesc> {
        match &self.backend {
            ConfiguredEvalBackend::Legacy {
                evaluator,
                active_constraint_ids,
                fixed_pins,
            } => {
                evaluator.encode_full(colloscope, &mut scratch.full_base_values);
                let ir_blame = evaluator
                    .full_eval
                    .minimal_blame_subset(
                        &scratch.full_base_values,
                        active_constraint_ids,
                        &mut scratch.full_eval_scratch,
                    )
                    .expect("encoded base values and active constraint IDs are valid");

                let mut blame = MinimalBlame::new();
                for desc in ir_blame.iter() {
                    blame.push(ConfiguredConstraintDesc::Inner((*desc).clone()));
                }
                evaluator
                    .gl_core
                    .collect_all_not_concerned_descs(colloscope, |desc| {
                        blame.push(ConfiguredConstraintDesc::Inner(desc));
                    });
                for &(base_id, ref var, expected) in fixed_pins {
                    let actual = scratch.full_base_values[base_id.index()] as f64;
                    if (actual - expected.into_inner()).abs() > 0.5 {
                        blame.push(ConfiguredConstraintDesc::Fixed {
                            var: var.clone(),
                            value: expected,
                        });
                    }
                }
                blame
            }
            ConfiguredEvalBackend::IrNative {
                eval,
                encoder,
                gl_core,
                fixed_group_list_ids,
            } => {
                encoder.encode(colloscope, &mut scratch.full_base_values);
                let ir_blame = eval
                    .minimal_blame(&scratch.full_base_values, &mut scratch.full_eval_scratch)
                    .expect("encoded base values are always valid");

                let mut blame = MinimalBlame::new();
                for desc in ir_blame.iter() {
                    blame.push((*desc).clone());
                }
                for &gl_id in fixed_group_list_ids {
                    let gl_blame = gl_core.check_single_minimal_blame(
                        colloscope,
                        gl_id,
                        &mut scratch.gl_base_values,
                        &mut scratch.gl_eval_scratch,
                    );
                    for desc in gl_blame.iter() {
                        blame.push(ConfiguredConstraintDesc::Inner((*desc).clone()));
                    }
                }
                gl_core.collect_all_not_concerned_descs(colloscope, |desc| {
                    blame.push(ConfiguredConstraintDesc::Inner(desc));
                });
                blame
            }
        }
    }
}

fn group_list_id_of_desc(desc: &ConstraintDesc) -> Option<GroupListId> {
    match desc {
        ConstraintDesc::Level1(
            StructuralConstraint::StudentHasGroup { group_list, .. }
            | StructuralConstraint::StudentInAtMostOneGroup { group_list, .. },
        )
        | ConstraintDesc::Level2(
            QualityConstraint::StudentsPerGroupMax { group_list, .. }
            | QualityConstraint::StudentsPerGroupForSubjectMax { group_list, .. },
        )
        | ConstraintDesc::Level3(
            ProgressiveConstraint::StudentsPerGroupMin { group_list, .. }
            | ProgressiveConstraint::StudentsPerGroupForSubjectMin { group_list, .. },
        )
        | ConstraintDesc::Level4(
            PreferenceConstraint::GroupFilledByAscendingOrder { group_list, .. }
            | PreferenceConstraint::StudentNotConcernedByGroupList { group_list, .. },
        ) => Some(*group_list),
        _ => None,
    }
}

/// Convert a pure group-list [`ConstraintDesc`] into its corresponding
/// [`GroupListViolation`], returning `None` for non-group-list constraints and for
/// `StudentInAtMostOneGroup`.
pub fn constraint_desc_to_group_list_violation(
    desc: &ConstraintDesc,
) -> Option<GroupListViolation> {
    match desc {
        ConstraintDesc::Level1(StructuralConstraint::StudentHasGroup {
            student,
            group_list,
        }) => Some(GroupListViolation::StudentHasGroup {
            student: *student,
            group_list: *group_list,
        }),
        ConstraintDesc::Level2(QualityConstraint::StudentsPerGroupMax {
            group_list,
            group,
            max_students,
        }) => Some(GroupListViolation::StudentsPerGroupMax {
            group_list: *group_list,
            group: *group,
            max_students: *max_students,
        }),
        ConstraintDesc::Level2(QualityConstraint::StudentsPerGroupForSubjectMax {
            group_list,
            group,
            subject,
            period,
            max_students,
        }) => Some(GroupListViolation::StudentsPerGroupForSubjectMax {
            group_list: *group_list,
            group: *group,
            subject: *subject,
            period: *period,
            max_students: *max_students,
        }),
        ConstraintDesc::Level3(ProgressiveConstraint::StudentsPerGroupMin {
            group_list,
            group,
            min_students,
        }) => Some(GroupListViolation::StudentsPerGroupMin {
            group_list: *group_list,
            group: *group,
            min_students: *min_students,
        }),
        ConstraintDesc::Level3(ProgressiveConstraint::StudentsPerGroupForSubjectMin {
            group_list,
            group,
            subject,
            period,
            min_students,
        }) => Some(GroupListViolation::StudentsPerGroupForSubjectMin {
            group_list: *group_list,
            group: *group,
            subject: *subject,
            period: *period,
            min_students: *min_students,
        }),
        ConstraintDesc::Level4(PreferenceConstraint::GroupFilledByAscendingOrder {
            group_list,
            group,
        }) => Some(GroupListViolation::GroupFilledByAscendingOrder {
            group_list: *group_list,
            group: *group,
        }),
        ConstraintDesc::Level4(PreferenceConstraint::StudentNotConcernedByGroupList {
            student,
            group_list,
        }) => Some(GroupListViolation::StudentNotConcerned {
            student: *student,
            group_list: *group_list,
        }),
        _ => None,
    }
}
