//! Native programmatic evaluator ([`ColloscopeEvaluator`]) for colloscope constraints
//! and objectives, backed directly by the canonical IR (`collomatique-model-ir`).
//!
//! Because the canonical IR depends only on [`Parameters`], editing a [`Colloscope`]
//! (interrogations or group placements) requires **zero** IR reconstruction: each
//! check encodes the `Colloscope` directly into a reusable [`ColloscopeEvalScratch`]
//! buffer and evaluates the compiled DAG in exact `i64` arithmetic.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use collomatique_model_ir::{
    BuildMode, CompiledEvaluator, ConstraintId, EvalScratch, MinimalBlame,
};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::ids::{GroupListId, SlotId, StudentId, WeekId};

use crate::group_list_checker::GroupListViolation;
use crate::ir_builder::{ObjectiveTag, build_group_lists_ir, build_ir};
use crate::types::{
    ConstraintDesc, PreferenceConstraint, ProgressiveConstraint, QualityConstraint,
    StructuralConstraint,
};
use crate::vars::Var;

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
struct GroupListEncoding {
    group_count: usize,
    /// Map from every concerned student $s \in S(L)$ to the starting offset of its
    /// contiguous `StudentInGroup` slice in `full_eval` (length `group_count`).
    ///
    /// Concerned students are inserted even when `group_count == 0` so that membership
    /// checks (`contains_key`) distinguish concerned students from
    /// `StudentNotConcernedByGroupList`.
    full_student_offsets: HashMap<StudentId, usize>,
    /// Same mapping for `group_lists_eval`.
    gl_student_offsets: HashMap<StudentId, usize>,
    /// All constraint IDs in `group_lists_eval` belonging to this group list.
    gl_constraint_ids: Vec<ConstraintId>,
}

/// Programmatic constraint checker and objective evaluator for a fixed [`Parameters`].
#[derive(Debug, Clone)]
pub struct ColloscopeEvaluator {
    full_eval: CompiledEvaluator<Var, ConstraintDesc, ObjectiveTag>,
    group_lists_eval: CompiledEvaluator<Var, ConstraintDesc, ObjectiveTag>,
    group_list_order: Vec<GroupListId>,
    group_lists: HashMap<GroupListId, GroupListEncoding>,
    slot_index: HashMap<SlotId, usize>,
    week_index: HashMap<WeekId, usize>,
    num_weeks: usize,
    /// Flat 2D table `[slot_idx * num_weeks + week_idx] -> Option<(base_offset, group_count)>`
    /// into `full_eval`'s base-variable array.
    cell_offsets: Vec<Option<(usize, usize)>>,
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
        let group_lists_eval = build_group_lists_ir(params, None).into_evaluator();

        // Compute concerned students S(L) once across all (period, subject) associations.
        let mut concerned_by_gl: BTreeMap<GroupListId, BTreeSet<StudentId>> = BTreeMap::new();
        for ((period_id, subject_id), &gl_id) in params.group_lists.subjects_associations.iter() {
            if let Some(students) = params.assignments.students(period_id, subject_id) {
                concerned_by_gl
                    .entry(gl_id)
                    .or_default()
                    .extend(students.iter().copied());
            }
        }

        let mut group_list_order = Vec::with_capacity(params.group_lists.group_list_map.len());
        let mut group_lists = HashMap::with_capacity(params.group_lists.group_list_map.len());
        for (gl_id, gl) in params.group_lists.group_list_map.iter() {
            group_list_order.push(gl_id);
            let group_count = gl.params().group_names.len();
            let concerned = concerned_by_gl.get(&gl_id);
            let cap = concerned.map_or(0, BTreeSet::len);
            let mut full_student_offsets = HashMap::with_capacity(cap);
            let mut gl_student_offsets = HashMap::with_capacity(cap);
            if let Some(students) = concerned {
                for &student in students {
                    full_student_offsets.insert(student, 0);
                    gl_student_offsets.insert(student, 0);
                }
            }
            group_lists.insert(
                gl_id,
                GroupListEncoding {
                    group_count,
                    full_student_offsets,
                    gl_student_offsets,
                    gl_constraint_ids: Vec::new(),
                },
            );
        }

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

        // Single linear pass over full_eval base variables to populate contiguous offsets.
        for (idx, (var, _kind)) in full_eval.base_vars().iter().enumerate() {
            match var {
                Var::StudentInGroup {
                    group_list,
                    student,
                    group,
                } => {
                    let enc = group_lists
                        .get_mut(group_list)
                        .expect("StudentInGroup references known group list");
                    let g_idx = group.index();
                    if g_idx == 0 {
                        enc.full_student_offsets.insert(*student, idx);
                    } else {
                        debug_assert_eq!(
                            enc.full_student_offsets[student] + g_idx,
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

        // Single linear pass over group_lists_eval base variables.
        for (idx, (var, _kind)) in group_lists_eval.base_vars().iter().enumerate() {
            if let Var::StudentInGroup {
                group_list,
                student,
                group,
            } = var
            {
                let enc = group_lists
                    .get_mut(group_list)
                    .expect("group_lists_eval StudentInGroup references known group list");
                let g_idx = group.index();
                if g_idx == 0 {
                    enc.gl_student_offsets.insert(*student, idx);
                } else {
                    debug_assert_eq!(
                        enc.gl_student_offsets[student] + g_idx,
                        idx,
                        "group_lists_eval StudentInGroup base vars must be contiguous"
                    );
                }
            }
        }

        // Partition group_lists_eval constraint IDs by GroupListId for check_group_list.
        for (cid, _expr, desc) in group_lists_eval.iter_constraints() {
            if let Some(gl_id) = group_list_id_of_desc(desc)
                && let Some(enc) = group_lists.get_mut(&gl_id)
            {
                enc.gl_constraint_ids.push(cid);
            }
        }

        Self {
            full_eval,
            group_lists_eval,
            group_list_order,
            group_lists,
            slot_index,
            week_index,
            num_weeks,
            cell_offsets,
        }
    }

    /// Allocate a reusable [`ColloscopeEvalScratch`] sized for this evaluator.
    pub fn new_scratch(&self) -> ColloscopeEvalScratch {
        ColloscopeEvalScratch {
            full_base_values: vec![0; self.full_eval.num_base_vars()],
            full_eval_scratch: self.full_eval.new_scratch(),
            gl_base_values: vec![0; self.group_lists_eval.num_base_vars()],
            gl_eval_scratch: self.group_lists_eval.new_scratch(),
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
        &self.group_lists_eval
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
        self.collect_all_not_concerned_descs(colloscope, |desc| {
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
        self.collect_all_not_concerned_descs(colloscope, |desc| {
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
        let Some(enc) = self.group_lists.get(&gl_id) else {
            return MinimalBlame::new();
        };
        self.encode_single_group_list(colloscope, gl_id, enc, &mut scratch.gl_base_values);
        let ir_blame = self
            .group_lists_eval
            .minimal_blame_subset(
                &scratch.gl_base_values,
                &enc.gl_constraint_ids,
                &mut scratch.gl_eval_scratch,
            )
            .expect("encoded group-list values and constraint IDs are valid");

        let mut blame = MinimalBlame::new();
        for desc in ir_blame.iter() {
            blame.push((*desc).clone());
        }
        Self::collect_not_concerned_for_list(colloscope, gl_id, enc, |student| {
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
        self.encode_all_group_lists(colloscope, &mut scratch.gl_base_values);
        let ir_blame = self
            .group_lists_eval
            .minimal_blame(&scratch.gl_base_values, &mut scratch.gl_eval_scratch)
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
        let Some(enc) = self.group_lists.get(&gl_id) else {
            return Vec::new();
        };
        self.encode_single_group_list(colloscope, gl_id, enc, &mut scratch.gl_base_values);
        let violated_ids = self
            .group_lists_eval
            .check_subset(
                &scratch.gl_base_values,
                &enc.gl_constraint_ids,
                &mut scratch.gl_eval_scratch,
            )
            .expect("encoded group-list values and constraint IDs are valid");

        let mut violations = Vec::with_capacity(violated_ids.len());
        for cid in violated_ids {
            let desc = self.group_lists_eval.constraint_desc(cid);
            if let Some(v) = constraint_desc_to_group_list_violation(desc) {
                violations.push(v);
            }
        }
        Self::collect_not_concerned_for_list(colloscope, gl_id, enc, |student| {
            violations.push(GroupListViolation::StudentNotConcerned {
                student,
                group_list: gl_id,
            });
        });
        violations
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
        self.encode_all_group_lists(colloscope, &mut scratch.gl_base_values);
        let violated_ids = self
            .group_lists_eval
            .check(&scratch.gl_base_values, &mut scratch.gl_eval_scratch)
            .expect("encoded group-list values are valid");

        let mut violations = Vec::with_capacity(violated_ids.len());
        for cid in violated_ids {
            let desc = self.group_lists_eval.constraint_desc(cid);
            if let Some(v) = constraint_desc_to_group_list_violation(desc) {
                violations.push(v);
            }
        }
        for &gl_id in &self.group_list_order {
            if let Some(enc) = self.group_lists.get(&gl_id) {
                Self::collect_not_concerned_for_list(colloscope, gl_id, enc, |student| {
                    violations.push(GroupListViolation::StudentNotConcerned {
                        student,
                        group_list: gl_id,
                    });
                });
            }
        }
        violations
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
        let expected = self.full_eval.num_base_vars();
        if buf.len() != expected {
            buf.resize(expected, 0);
        }
        buf.fill(0);

        for (gl_id, placements) in colloscope.group_lists_iter() {
            let Some(enc) = self.group_lists.get(&gl_id) else {
                continue;
            };
            if enc.group_count == 0 {
                continue;
            }
            for (&student, &g) in placements {
                let g = g as usize;
                if g < enc.group_count
                    && let Some(&offset) = enc.full_student_offsets.get(&student)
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

    fn encode_all_group_lists(&self, colloscope: &Colloscope, buf: &mut Vec<i64>) {
        let expected = self.group_lists_eval.num_base_vars();
        if buf.len() != expected {
            buf.resize(expected, 0);
        }
        buf.fill(0);

        for (gl_id, placements) in colloscope.group_lists_iter() {
            let Some(enc) = self.group_lists.get(&gl_id) else {
                continue;
            };
            if enc.group_count == 0 {
                continue;
            }
            for (&student, &g) in placements {
                let g = g as usize;
                if g < enc.group_count
                    && let Some(&offset) = enc.gl_student_offsets.get(&student)
                {
                    buf[offset + g] = 1;
                }
            }
        }
    }

    fn encode_single_group_list(
        &self,
        colloscope: &Colloscope,
        gl_id: GroupListId,
        enc: &GroupListEncoding,
        buf: &mut Vec<i64>,
    ) {
        let expected = self.group_lists_eval.num_base_vars();
        if buf.len() != expected {
            buf.resize(expected, 0);
        }
        buf.fill(0);

        if enc.group_count == 0 {
            return;
        }
        if let Some(placements) = colloscope.group_list(gl_id) {
            for (&student, &g) in placements {
                let g = g as usize;
                if g < enc.group_count
                    && let Some(&offset) = enc.gl_student_offsets.get(&student)
                {
                    buf[offset + g] = 1;
                }
            }
        }
    }

    #[inline]
    fn collect_not_concerned_for_list(
        colloscope: &Colloscope,
        gl_id: GroupListId,
        enc: &GroupListEncoding,
        mut emit: impl FnMut(StudentId),
    ) {
        if let Some(placements) = colloscope.group_list(gl_id) {
            for &student in placements.keys() {
                if !enc.full_student_offsets.contains_key(&student) {
                    emit(student);
                }
            }
        }
    }

    fn collect_all_not_concerned_descs(
        &self,
        colloscope: &Colloscope,
        mut emit: impl FnMut(ConstraintDesc),
    ) {
        for &gl_id in &self.group_list_order {
            if let Some(enc) = self.group_lists.get(&gl_id) {
                Self::collect_not_concerned_for_list(colloscope, gl_id, enc, |student| {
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
