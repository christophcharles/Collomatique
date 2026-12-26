//! Canonical Intermediate Representation (IR) builders for colloscope constraints.
//!
//! [`build_ir`] depends **exclusively** on [`Parameters`] — never on a
//! [`Colloscope`](collomatique_state_colloscopes::colloscopes::Colloscope) or on
//! `fixed_group_lists`. Fixed group-list assignments are injected afterwards via
//! [`specialize_for_fixed_group_lists`] (using [`IrModel::specialize_filtered`]),
//! while the programmatic [`ColloscopeEvaluator`](crate::evaluator::ColloscopeEvaluator)
//! evaluates the canonical IR directly with zero rebuild cost on edits.

mod balancing;
mod groups;
mod misc;
mod pairings;
mod periodicity;
mod schedule_structure;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::convert::Infallible;

use collomatique_model_ir::{
    BaseVarId, BoolLit, BuildMode, ExtraCtx, ExtraDef, IrBuilder, IrModel, LinExprBuilder,
    LinExprRef, SliceRef, VarKind,
};
use collomatique_state_colloscopes::colloscope_params::{InterrogSlot, Parameters};
use collomatique_state_colloscopes::ids::{
    GroupListId, PeriodId, SlotId, StudentId, SubjectId, WeekId, WeekPatternId,
};
use collomatique_state_colloscopes::subjects::{
    SubjectInterrogationParameters, SubjectPeriodicity,
};

use crate::ids::{GlobalWeek, GroupNum};
use crate::types::{
    ConstraintDesc, ExtraVarName, PreferenceConstraint, ProgressiveConstraint, QualityConstraint,
    StructuralConstraint,
};
use crate::vars::Var;

/// Reference magnitude (`100`) for soft constraint penalties (balancing, limits,
/// pairings, and incompatibilities), stored as an integer for exact rational
/// [`collomatique_model_ir::ObjectiveWeight`]s.
///
/// Chosen well above `InterrogationCost` (unit weight `1`, see
/// `ir_builder/misc.rs`) so that soft constraints dominate and interrogation
/// costs act as a tie-breaker, while staying in the low hundreds for ILP
/// conditioning. Every family uses a plain weighted sum (no whole-year `L∞`
/// term) so incremental solving can pick penalties up epoch by epoch; the
/// rotation families weight each deviation by `BASE_WEIGHT / n` (where `n` is
/// the subject's active-week count) so each subject contributes `BASE_WEIGHT·Σ|dᵢ|`
/// independent of year length.
pub(crate) const BASE_WEIGHT: i64 = 100;

/// Tag attached to every [`collomatique_model_ir::ObjectiveTerm`] in a colloscope IR model,
/// allowing per-family objective breakdown in the programmatic evaluator.
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub enum ObjectiveTag {
    InterrogationCost,
    Incompat,
    Limits,
    SubjectPairing,
    SlotPairing,
    AvoidTwiceInARow,
    TeacherRotation,
    SlotRotation,
}

/// Canonical IR model type for colloscope scheduling and group-list constraints.
pub type ColloscopeIrModel = IrModel<Var, ExtraVarName, ConstraintDesc, ObjectiveTag>;

pub(crate) type ColloscopeIrBuilder = IrBuilder<Var, ExtraVarName, ConstraintDesc, ObjectiveTag>;

/// Precomputed lookup tables shared across all constraint-family IR builders and the
/// lazy extra resolver.
pub(crate) struct IrBuildCtx<'a> {
    pub(crate) params: &'a Parameters,
    /// Global week index -> `(period_id, week_id, has_interrogations)`.
    pub(crate) walk_weeks: Vec<(PeriodId, WeekId, bool)>,
    pub(crate) last_global_week: GlobalWeek,
    /// All global weeks with `week_desc.interrogations == true`, in ascending order.
    pub(crate) all_active_weeks: Vec<GlobalWeek>,
    /// All global weeks with `week_desc.interrogations == true` paired with their `PeriodId`.
    pub(crate) all_interrogation_weeks_with_period: Vec<(GlobalWeek, PeriodId)>,
    /// `(period_id, first_global_week, period_len)` in `params.periods.period_ids()` order.
    pub(crate) period_ranges: Vec<(PeriodId, usize, usize)>,
    /// Global week index -> `(period_id, local_idx_in_period)`.
    pub(crate) week_to_period: Vec<(PeriodId, usize)>,
    /// Cached active-week bitmaps indexed by `Option<WeekPatternId>`.
    week_pattern_cache: HashMap<Option<WeekPatternId>, Vec<bool>>,
    /// Sorted list of concerned students $S(L)$ per group list.
    concerned_students: BTreeMap<GroupListId, Vec<StudentId>>,
    /// Set form of $S(L)$ per group list for $O(\log |S|)$ membership queries.
    concerned_students_sets: BTreeMap<GroupListId, BTreeSet<StudentId>>,
    /// Precomputed `GroupNum` list for every group list in `group_list_map`.
    group_nums: BTreeMap<GroupListId, Vec<GroupNum>>,
    /// All valid interrogation slots with their time windows.
    pub(crate) all_interrog_slots: Vec<InterrogSlot<'a>>,
    /// Active global weeks for each slot (ascending).
    slot_weeks: HashMap<SlotId, Vec<GlobalWeek>>,
    /// `(slot, week)` pairs per subject, sorted by `(week, slot)` for $O(\log N)$ range queries.
    subject_slot_week_pairs: HashMap<SubjectId, Vec<(SlotId, GlobalWeek)>>,
    /// Active slots per `(subject, week)` (in slot display order).
    active_slots_by_subject_week: HashMap<(SubjectId, GlobalWeek), Vec<SlotId>>,
    /// Union of students enrolled in a subject across all periods, sorted ascending.
    enrolled_students_by_subject: HashMap<SubjectId, Vec<StudentId>>,
    /// Flat storage of `GroupInInterrogation` base-var IDs, contiguous per `(slot, week)`.
    gii_vars: Vec<BaseVarId>,
    /// `(slot, week)` -> `(offset, len)` into `gii_vars`.
    gii_offsets: HashMap<(SlotId, GlobalWeek), (usize, usize)>,
    /// Flat storage of `StudentInGroup` base-var IDs, contiguous per `(group_list, student)`.
    sig_vars: Vec<BaseVarId>,
    /// `(group_list, student)` -> `(offset, len)` into `sig_vars`.
    sig_offsets: HashMap<(GroupListId, StudentId), (usize, usize)>,
}

impl<'a> IrBuildCtx<'a> {
    fn new_full(params: &'a Parameters, builder: &mut ColloscopeIrBuilder) -> Self {
        let mut walk_weeks = Vec::new();
        let mut all_active_weeks = Vec::new();
        let mut all_interrogation_weeks_with_period = Vec::new();
        let mut period_ranges = Vec::new();
        let mut week_to_period = Vec::new();

        let mut current_week = 0usize;
        for period_id in params.periods.period_ids() {
            let first_week = current_week;
            let mut period_len = 0usize;
            for (local_idx, (week_id, week_desc)) in params
                .weeks
                .weeks_for_period(period_id)
                .into_iter()
                .flatten()
                .enumerate()
            {
                let gw = GlobalWeek(current_week);
                walk_weeks.push((period_id, *week_id, week_desc.interrogations));
                week_to_period.push((period_id, local_idx));
                if week_desc.interrogations {
                    all_active_weeks.push(gw);
                    all_interrogation_weeks_with_period.push((gw, period_id));
                }
                current_week += 1;
                period_len += 1;
            }
            period_ranges.push((period_id, first_week, period_len));
        }
        let last_global_week = GlobalWeek(walk_weeks.len().saturating_sub(1));

        // Precompute week patterns once (None + every declared WeekPatternId).
        let mut week_pattern_cache: HashMap<Option<WeekPatternId>, Vec<bool>> =
            HashMap::with_capacity(params.week_patterns.week_pattern_map.len() + 1);
        let build_pattern = |wp: Option<WeekPatternId>| -> Vec<bool> {
            walk_weeks
                .iter()
                .map(|&(_pid, wid, _interrog)| params.is_week_active(wid, wp))
                .collect()
        };
        week_pattern_cache.insert(None, build_pattern(None));
        for wp_id in params.week_patterns.week_pattern_map.keys() {
            week_pattern_cache.insert(Some(wp_id), build_pattern(Some(wp_id)));
        }

        // Concerned students & group numbers per group list.
        let (concerned_students, concerned_students_sets, group_nums) =
            compute_group_list_tables(params, None);

        let all_interrog_slots = params.all_interrog_slots();

        // Precompute active weeks per slot, slot-week pairs per subject, and active slots per (subject, week).
        let mut slot_weeks: HashMap<SlotId, Vec<GlobalWeek>> = HashMap::new();
        let mut subject_slot_week_pairs: HashMap<SubjectId, Vec<(SlotId, GlobalWeek)>> =
            HashMap::new();
        let mut active_slots_by_subject_week: HashMap<(SubjectId, GlobalWeek), Vec<SlotId>> =
            HashMap::new();

        for subject_id in params.slots.subjects_with_slots() {
            let Some(subject) = params.subjects.find_subject(subject_id) else {
                continue;
            };
            let subj_pat = week_pattern_cache.get(&subject.week_pattern);
            let mut pairs = Vec::new();
            for (slot_id, slot_data) in params
                .slots
                .slots_for_subject(subject_id)
                .into_iter()
                .flatten()
            {
                let slot_pat = week_pattern_cache.get(&slot_data.week_pattern);
                let mut weeks = Vec::new();
                for (w_idx, &(period_id, week_id, _)) in walk_weeks.iter().enumerate() {
                    if subject.excluded_periods.contains(&period_id) {
                        continue;
                    }
                    let subj_ok = subj_pat
                        .and_then(|v| v.get(w_idx).copied())
                        .unwrap_or_else(|| params.is_week_active(week_id, subject.week_pattern));
                    if !subj_ok {
                        continue;
                    }
                    let slot_ok = slot_pat
                        .and_then(|v| v.get(w_idx).copied())
                        .unwrap_or_else(|| params.is_week_active(week_id, slot_data.week_pattern));
                    if !slot_ok {
                        continue;
                    }
                    let gw = GlobalWeek(w_idx);
                    weeks.push(gw);
                    pairs.push((*slot_id, gw));
                    active_slots_by_subject_week
                        .entry((subject_id, gw))
                        .or_default()
                        .push(*slot_id);
                }
                slot_weeks.insert(*slot_id, weeks);
            }
            pairs.sort_unstable_by_key(|&(slot, week)| (week, slot));
            subject_slot_week_pairs.insert(subject_id, pairs);
        }

        // Enrolled students per subject (union across all periods, sorted).
        let mut enrolled_sets: HashMap<SubjectId, BTreeSet<StudentId>> = HashMap::new();
        for (_period, subject_id, students) in params.assignments.iter() {
            enrolled_sets
                .entry(subject_id)
                .or_default()
                .extend(students.iter().copied());
        }
        let enrolled_students_by_subject: HashMap<SubjectId, Vec<StudentId>> = enrolled_sets
            .into_iter()
            .map(|(s, set)| (s, set.into_iter().collect()))
            .collect();

        // Declare base variables:
        // 1. GroupInInterrogation (contiguous per (slot, week))
        let mut gii_vars = Vec::new();
        let mut gii_offsets = HashMap::new();
        for (slot_id, _slot_data) in params.slots.all_slots() {
            let slot = *slot_id;
            let Some((subject_id, _)) = params.slots.find_slot_subject_and_position(slot) else {
                continue;
            };
            let weeks = slot_weeks.get(&slot).map(Vec::as_slice).unwrap_or(&[]);
            for &week in weeks {
                let Some(&(period_id, _)) = week_to_period.get(week.0) else {
                    continue;
                };
                let Some(&gl_id) = params
                    .group_lists
                    .subjects_associations
                    .get(&(period_id, subject_id))
                else {
                    continue;
                };
                let Some(groups) = group_nums.get(&gl_id) else {
                    continue;
                };
                let offset = gii_vars.len();
                for &group in groups {
                    let id = builder
                        .declare_base_var(
                            Var::GroupInInterrogation { slot, week, group },
                            VarKind::Bool,
                        )
                        .expect("no duplicate GroupInInterrogation base var");
                    gii_vars.push(id);
                }
                gii_offsets.insert((slot, week), (offset, groups.len()));
            }
        }

        // 2. StudentInGroup (contiguous per (group_list, student))
        let (sig_vars, sig_offsets) =
            declare_student_in_group_vars(params, &concerned_students, &group_nums, None, builder);

        Self {
            params,
            walk_weeks,
            last_global_week,
            all_active_weeks,
            all_interrogation_weeks_with_period,
            period_ranges,
            week_to_period,
            week_pattern_cache,
            concerned_students,
            concerned_students_sets,
            group_nums,
            all_interrog_slots,
            slot_weeks,
            subject_slot_week_pairs,
            active_slots_by_subject_week,
            enrolled_students_by_subject,
            gii_vars,
            gii_offsets,
            sig_vars,
            sig_offsets,
        }
    }

    fn new_group_lists(
        params: &'a Parameters,
        only_group_list: Option<GroupListId>,
        builder: &mut ColloscopeIrBuilder,
    ) -> Self {
        let (concerned_students, concerned_students_sets, group_nums) =
            compute_group_list_tables(params, only_group_list);
        let (sig_vars, sig_offsets) = declare_student_in_group_vars(
            params,
            &concerned_students,
            &group_nums,
            only_group_list,
            builder,
        );

        Self {
            params,
            walk_weeks: Vec::new(),
            last_global_week: GlobalWeek(0),
            all_active_weeks: Vec::new(),
            all_interrogation_weeks_with_period: Vec::new(),
            period_ranges: Vec::new(),
            week_to_period: Vec::new(),
            week_pattern_cache: HashMap::new(),
            concerned_students,
            concerned_students_sets,
            group_nums,
            all_interrog_slots: Vec::new(),
            slot_weeks: HashMap::new(),
            subject_slot_week_pairs: HashMap::new(),
            active_slots_by_subject_week: HashMap::new(),
            enrolled_students_by_subject: HashMap::new(),
            gii_vars: Vec::new(),
            gii_offsets: HashMap::new(),
            sig_vars,
            sig_offsets,
        }
    }

    #[inline]
    pub(crate) fn week_to_period(&self, week: GlobalWeek) -> Option<(PeriodId, usize)> {
        self.week_to_period.get(week.0).copied()
    }

    #[inline]
    pub(crate) fn is_week_active(
        &self,
        week: GlobalWeek,
        week_pattern: Option<WeekPatternId>,
    ) -> bool {
        if let Some(pat) = self.week_pattern_cache.get(&week_pattern) {
            return pat.get(week.0).copied().unwrap_or(false);
        }
        self.walk_weeks
            .get(week.0)
            .is_some_and(|&(_, wid, _)| self.params.is_week_active(wid, week_pattern))
    }

    pub(crate) fn weeks_for_week_pattern(
        &self,
        week_pattern_id: Option<WeekPatternId>,
        excluded_periods: &BTreeSet<PeriodId>,
    ) -> Vec<(GlobalWeek, PeriodId, WeekId)> {
        let pat = self.week_pattern_cache.get(&week_pattern_id);
        let mut out = Vec::new();
        for (w_idx, &(period_id, week_id, _)) in self.walk_weeks.iter().enumerate() {
            if excluded_periods.contains(&period_id) {
                continue;
            }
            let active = pat
                .and_then(|v| v.get(w_idx).copied())
                .unwrap_or_else(|| self.params.is_week_active(week_id, week_pattern_id));
            if active {
                out.push((GlobalWeek(w_idx), period_id, week_id));
            }
        }
        out
    }

    #[inline]
    pub(crate) fn concerned_students(&self, gl_id: GroupListId) -> &[StudentId] {
        self.concerned_students
            .get(&gl_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    #[inline]
    pub(crate) fn groups_for_group_list(&self, gl_id: GroupListId) -> &[GroupNum] {
        self.group_nums
            .get(&gl_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    #[inline]
    pub(crate) fn group_list_for_interrogation(
        &self,
        subject: SubjectId,
        week: GlobalWeek,
    ) -> Option<GroupListId> {
        let (period_id, _) = self.week_to_period(week)?;
        self.params
            .group_lists
            .subjects_associations
            .get(&(period_id, subject))
            .copied()
    }

    #[inline]
    pub(crate) fn is_student_enrolled(
        &self,
        student: StudentId,
        subject: SubjectId,
        week: GlobalWeek,
    ) -> bool {
        let Some((period_id, _)) = self.week_to_period(week) else {
            return false;
        };
        self.params
            .assignments
            .students(period_id, subject)
            .is_some_and(|students| students.contains(&student))
    }

    pub(crate) fn students_for_subject_period_group_list(
        &self,
        gl_id: GroupListId,
        subject: SubjectId,
        period: PeriodId,
    ) -> Vec<StudentId> {
        let Some(enrolled) = self.params.assignments.students(period, subject) else {
            return Vec::new();
        };
        let Some(concerned) = self.concerned_students_sets.get(&gl_id) else {
            return Vec::new();
        };
        enrolled
            .iter()
            .copied()
            .filter(|s| concerned.contains(s))
            .collect()
    }

    #[inline]
    pub(crate) fn subject_interrogation_params(
        &self,
        subject: SubjectId,
    ) -> Option<&'a SubjectInterrogationParameters> {
        self.params
            .subjects
            .find_subject(subject)
            .and_then(|s| s.parameters.interrogation_parameters.as_ref())
    }

    #[inline]
    pub(crate) fn is_at_most_once_per_week(&self, subject: SubjectId) -> bool {
        let Some(params) = self.subject_interrogation_params(subject) else {
            return true;
        };
        match &params.periodicity {
            SubjectPeriodicity::ExactlyPeriodic { .. }
            | SubjectPeriodicity::OnceForEveryBlockOfWeeks { .. } => true,
            SubjectPeriodicity::AmountInYear {
                minimum_week_separation,
                ..
            }
            | SubjectPeriodicity::AmountForEveryArbitraryBlock {
                minimum_week_separation,
                ..
            } => *minimum_week_separation >= 1,
        }
    }

    #[inline]
    pub(crate) fn weeks_for_slot(&self, slot: SlotId) -> &[GlobalWeek] {
        self.slot_weeks.get(&slot).map(Vec::as_slice).unwrap_or(&[])
    }

    #[inline]
    pub(crate) fn slot_week_pairs_for_subject(
        &self,
        subject_id: SubjectId,
    ) -> &[(SlotId, GlobalWeek)] {
        self.subject_slot_week_pairs
            .get(&subject_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    #[inline]
    pub(crate) fn active_slots_for_subject_week(
        &self,
        subject_id: SubjectId,
        week: GlobalWeek,
    ) -> &[SlotId] {
        self.active_slots_by_subject_week
            .get(&(subject_id, week))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    #[inline]
    pub(crate) fn enrolled_students_for_subject(&self, subject_id: SubjectId) -> &[StudentId] {
        self.enrolled_students_by_subject
            .get(&subject_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    #[inline]
    pub(crate) fn gii_vars_for(&self, slot: SlotId, week: GlobalWeek) -> &[BaseVarId] {
        match self.gii_offsets.get(&(slot, week)) {
            Some(&(offset, len)) => &self.gii_vars[offset..offset + len],
            None => &[],
        }
    }

    #[inline]
    pub(crate) fn sig_vars_for(&self, gl_id: GroupListId, student: StudentId) -> &[BaseVarId] {
        match self.sig_offsets.get(&(gl_id, student)) {
            Some(&(offset, len)) => &self.sig_vars[offset..offset + len],
            None => &[],
        }
    }

    #[inline]
    pub(crate) fn sig_var(
        &self,
        gl_id: GroupListId,
        student: StudentId,
        group_index: usize,
    ) -> BaseVarId {
        self.sig_vars_for(gl_id, student)[group_index]
    }

    /// Lazy resolver passed to [`IrBuilder::build_with_resolver`].
    fn resolve_extra(
        &self,
        extra: &ExtraVarName,
        extra_ctx: &mut ExtraCtx<'_, Var, ExtraVarName>,
    ) -> Result<Option<ExtraDef>, Infallible> {
        match *extra {
            ExtraVarName::InterrogationHasGroups { slot, week } => {
                let gii = self.gii_vars_for(slot, week);
                if gii.is_empty() {
                    Ok(Some(ExtraDef::BoolOr(SliceRef::EMPTY)))
                } else {
                    Ok(Some(extra_ctx.extra_bool_or(
                        gii.iter().map(|&id| BoolLit::Pos(id.into())),
                    )))
                }
            }
            ExtraVarName::GroupHasStudents { group_list, group } => {
                let students = self.concerned_students(group_list);
                let idx = group.index();
                let mut lits = Vec::with_capacity(students.len());
                for &student in students {
                    if let Some(&id) = self.sig_vars_for(group_list, student).get(idx) {
                        lits.push(BoolLit::Pos(id.into()));
                    }
                }
                Ok(Some(extra_ctx.extra_bool_or(lits)))
            }
            ExtraVarName::GroupHasStudentsForSubject {
                group_list,
                group,
                subject,
                period,
            } => {
                let students =
                    self.students_for_subject_period_group_list(group_list, subject, period);
                let idx = group.index();
                let mut lits = Vec::with_capacity(students.len());
                for &student in &students {
                    if let Some(&id) = self.sig_vars_for(group_list, student).get(idx) {
                        lits.push(BoolLit::Pos(id.into()));
                    }
                }
                Ok(Some(extra_ctx.extra_bool_or(lits)))
            }
            ExtraVarName::StudentAtInterrogation {
                student,
                slot,
                week,
            } => {
                let Some((subject_id, _)) = self.params.slots.find_slot_subject_and_position(slot)
                else {
                    return Ok(Some(ExtraDef::BoolOr(SliceRef::EMPTY)));
                };
                if !self.is_student_enrolled(student, subject_id, week) {
                    return Ok(Some(ExtraDef::BoolOr(SliceRef::EMPTY)));
                }
                let Some(group_list) = self.group_list_for_interrogation(subject_id, week) else {
                    return Ok(Some(ExtraDef::BoolOr(SliceRef::EMPTY)));
                };
                if !self.params.group_lists.group_list_map.contains(&group_list) {
                    return Ok(Some(ExtraDef::BoolOr(SliceRef::EMPTY)));
                }
                let gii_vars = self.gii_vars_for(slot, week);
                let sig_vars = self.sig_vars_for(group_list, student);
                if gii_vars.is_empty() || sig_vars.is_empty() {
                    return Ok(Some(ExtraDef::BoolOr(SliceRef::EMPTY)));
                }
                debug_assert_eq!(gii_vars.len(), sig_vars.len());
                let pairs = sig_vars
                    .iter()
                    .zip(gii_vars.iter())
                    .map(|(&sig, &gii)| (BoolLit::Pos(sig.into()), BoolLit::Pos(gii.into())));
                Ok(Some(extra_ctx.extra_bool_dot(pairs)))
            }
            ExtraVarName::StudentNotAtIncompatSlot {
                student,
                incompat,
                incompat_slot_index,
                week,
            } => {
                let Some(incompat_data) = self.params.incompats.incompat_map.get(&incompat) else {
                    return Ok(Some(ExtraDef::BoolAnd(SliceRef::EMPTY)));
                };
                let Some(incompat_swd) = incompat_data.slots.get(incompat_slot_index) else {
                    return Ok(Some(ExtraDef::BoolAnd(SliceRef::EMPTY)));
                };
                let Some(&(_period_id, week_id, _)) = self.walk_weeks.get(week.0) else {
                    return Ok(Some(ExtraDef::BoolAnd(SliceRef::EMPTY)));
                };
                let overlapping = self.params.overlapping_interrog_slots(
                    &self.all_interrog_slots,
                    incompat_swd,
                    student,
                    week_id,
                );
                let lits: Vec<BoolLit> = overlapping
                    .into_iter()
                    .map(|slot| {
                        let id = extra_ctx.extra(ExtraVarName::StudentAtInterrogation {
                            student,
                            slot,
                            week,
                        });
                        BoolLit::Neg(id.into())
                    })
                    .collect();
                Ok(Some(extra_ctx.extra_bool_and(lits)))
            }
            ExtraVarName::StudentHasInterrogationIn {
                student,
                subject,
                week,
            } => {
                let slots = self.active_slots_for_subject_week(subject, week);
                let lits: Vec<BoolLit> = slots
                    .iter()
                    .map(|&slot| {
                        let id = extra_ctx.extra(ExtraVarName::StudentAtInterrogation {
                            student,
                            slot,
                            week,
                        });
                        BoolLit::Pos(id.into())
                    })
                    .collect();
                Ok(Some(extra_ctx.extra_bool_or(lits)))
            }
            _ => Ok(None),
        }
    }
}

/// Slice a week-sorted `(SlotId, GlobalWeek)` slice to entries with
/// `first_week <= week <= last_week` in $O(\log N)$.
#[inline]
pub(crate) fn slice_pairs_in_range(
    sorted_pairs: &[(SlotId, GlobalWeek)],
    first_week: GlobalWeek,
    last_week: GlobalWeek,
) -> &[(SlotId, GlobalWeek)] {
    if first_week > last_week || sorted_pairs.is_empty() {
        return &[];
    }
    let start = sorted_pairs.partition_point(|&(_, w)| w < first_week);
    let end = sorted_pairs.partition_point(|&(_, w)| w <= last_week);
    &sorted_pairs[start..end]
}

/// Sum of `StudentAtInterrogation { student, slot, week }` over all `(slot, week)` in
/// `sorted_pairs` with `first_week <= week <= last_week`.
pub(crate) fn count_interrogations_expr(
    builder: &mut ColloscopeIrBuilder,
    sorted_pairs: &[(SlotId, GlobalWeek)],
    student: StudentId,
    first_week: GlobalWeek,
    last_week: GlobalWeek,
) -> LinExprRef {
    let slice = slice_pairs_in_range(sorted_pairs, first_week, last_week);
    if slice.is_empty() {
        return LinExprRef::ZERO;
    }
    let mut lin = LinExprBuilder::with_capacity(slice.len());
    for &(slot, week) in slice {
        let id = builder.extra(ExtraVarName::StudentAtInterrogation {
            student,
            slot,
            week,
        });
        lin.add_var(id);
    }
    builder.push_lin_expr(&lin)
}

#[inline]
pub(crate) fn span_has_slot_week(
    sorted_pairs: &[(SlotId, GlobalWeek)],
    first_week: GlobalWeek,
    last_week: GlobalWeek,
) -> bool {
    !slice_pairs_in_range(sorted_pairs, first_week, last_week).is_empty()
}

/// Compute the concerned student set $S(L)$ for all group lists (or only `only_group_list`).
pub(crate) fn compute_concerned_students_by_group_list(
    params: &Parameters,
    only_group_list: Option<GroupListId>,
) -> BTreeMap<GroupListId, BTreeSet<StudentId>> {
    let mut concerned_sets: BTreeMap<GroupListId, BTreeSet<StudentId>> = BTreeMap::new();
    for ((period_id, subject_id), &gl_id) in params.group_lists.subjects_associations.iter() {
        if only_group_list.is_some_and(|only| only != gl_id) {
            continue;
        }
        if let Some(students) = params.assignments.students(period_id, subject_id) {
            concerned_sets
                .entry(gl_id)
                .or_default()
                .extend(students.iter().copied());
        }
    }
    concerned_sets
}

/// Compute `concerned_students` and `group_nums` for all group lists (or only `only_group_list`).
#[allow(clippy::type_complexity)]
fn compute_group_list_tables(
    params: &Parameters,
    only_group_list: Option<GroupListId>,
) -> (
    BTreeMap<GroupListId, Vec<StudentId>>,
    BTreeMap<GroupListId, BTreeSet<StudentId>>,
    BTreeMap<GroupListId, Vec<GroupNum>>,
) {
    let concerned_sets = compute_concerned_students_by_group_list(params, only_group_list);

    let mut group_nums = BTreeMap::new();
    match only_group_list {
        Some(gl_id) => {
            if params.group_lists.group_list_map.contains(&gl_id) {
                group_nums.insert(gl_id, GroupNum::enumerate(params, gl_id).collect());
            }
        }
        None => {
            for gl_id in params.group_lists.group_list_map.keys() {
                group_nums.insert(gl_id, GroupNum::enumerate(params, gl_id).collect());
            }
        }
    }

    let concerned_vecs: BTreeMap<GroupListId, Vec<StudentId>> = concerned_sets
        .iter()
        .map(|(&gl_id, set)| (gl_id, set.iter().copied().collect()))
        .collect();

    (concerned_vecs, concerned_sets, group_nums)
}

#[allow(clippy::type_complexity)]
fn declare_student_in_group_vars(
    params: &Parameters,
    concerned_students: &BTreeMap<GroupListId, Vec<StudentId>>,
    group_nums: &BTreeMap<GroupListId, Vec<GroupNum>>,
    only_group_list: Option<GroupListId>,
    builder: &mut ColloscopeIrBuilder,
) -> (
    Vec<BaseVarId>,
    HashMap<(GroupListId, StudentId), (usize, usize)>,
) {
    let mut sig_vars = Vec::new();
    let mut sig_offsets = HashMap::new();

    let mut declare_for_list = |gl_id: GroupListId| {
        let Some(groups) = group_nums.get(&gl_id) else {
            return;
        };
        let students = concerned_students
            .get(&gl_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for &student in students {
            let offset = sig_vars.len();
            for &group in groups {
                let id = builder
                    .declare_base_var(
                        Var::StudentInGroup {
                            group_list: gl_id,
                            student,
                            group,
                        },
                        VarKind::Bool,
                    )
                    .expect("no duplicate StudentInGroup base var");
                sig_vars.push(id);
            }
            sig_offsets.insert((gl_id, student), (offset, groups.len()));
        }
    };

    match only_group_list {
        Some(gl_id) => {
            if params.group_lists.group_list_map.contains(&gl_id) {
                declare_for_list(gl_id);
            }
        }
        None => {
            for gl_id in params.group_lists.group_list_map.keys() {
                declare_for_list(gl_id);
            }
        }
    }

    (sig_vars, sig_offsets)
}

/// Build the canonical, `Colloscope`-independent IR model for all colloscope constraints
/// (and objectives when `mode == BuildMode::Full`).
pub fn build_ir(params: &Parameters, mode: BuildMode) -> ColloscopeIrModel {
    let mut builder = ColloscopeIrBuilder::with_mode(mode);
    let ctx = IrBuildCtx::new_full(params, &mut builder);

    groups::build(&ctx, &mut builder);
    schedule_structure::build(&ctx, &mut builder);
    pairings::build(&ctx, &mut builder);
    misc::build(&ctx, &mut builder);
    periodicity::build(&ctx, &mut builder);
    balancing::build(&ctx, &mut builder);

    builder
        .build_with_resolver(|extra, extra_ctx| ctx.resolve_extra(extra, extra_ctx))
        .unwrap_or_else(|e| panic!("canonical IR build should succeed: {:?}", e))
}

/// Build an IR model containing **only** `StudentInGroup` base variables and the 4 pure
/// group-list filling constraint families (membership, global min/max size, per-subject
/// min/max size, and ascending fill order — excluding `ForbiddenGroup`).
///
/// If `only_group_list` is `Some(gl_id)`, only that group list is included.
pub fn build_group_lists_ir(
    params: &Parameters,
    only_group_list: Option<GroupListId>,
) -> ColloscopeIrModel {
    let mut builder = ColloscopeIrBuilder::with_mode(BuildMode::CheckerOnly);
    let ctx = IrBuildCtx::new_group_lists(params, only_group_list, &mut builder);

    groups::build_filling(&ctx, &mut builder, only_group_list);

    builder
        .build_with_resolver(|extra, extra_ctx| ctx.resolve_extra(extra, extra_ctx))
        .unwrap_or_else(|e| panic!("group-lists IR build should succeed: {:?}", e))
}

/// Compute the `(BaseVarId, 0|1)` pin list corresponding to `fixed_group_lists` on a
/// canonical IR model built from `params`.
///
/// Unknown `GroupListId`s are ignored; an out-of-range group index for a concerned student
/// is treated as unplaced (all `StudentInGroup` bits pinned to `0`).
pub fn group_list_pins(
    ir: &ColloscopeIrModel,
    params: &Parameters,
    fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
) -> Vec<(BaseVarId, i64)> {
    let mut pins = Vec::new();
    for (&gl_id, placements) in fixed_group_lists {
        if !params.group_lists.group_list_map.contains(&gl_id) {
            continue;
        }
        let groups: Vec<GroupNum> = GroupNum::enumerate(params, gl_id).collect();
        let group_count = groups.len();
        if group_count == 0 {
            continue;
        }
        let concerned = params.concerned_students_for_group_list(gl_id);
        for student in concerned {
            let assigned = placements
                .get(&student)
                .map(|&g| g as usize)
                .filter(|&g| g < group_count);
            for &group in &groups {
                if let Some(id) = ir.base_var_id(&Var::StudentInGroup {
                    group_list: gl_id,
                    student,
                    group,
                }) {
                    let val = i64::from(assigned == Some(group.index()));
                    pins.push((id, val));
                }
            }
        }
    }
    pins
}

/// Returns `true` iff `desc` is one of the 7 pure group-list constraints for a group list
/// present in `fixed_group_lists`.
///
/// [`StructuralConstraint::ForbiddenGroup`] is **not** a pure group-list constraint and is
/// deliberately retained so that empty groups remain forbidden from interrogations.
pub(crate) fn is_pure_group_list_constraint_for(
    desc: &ConstraintDesc,
    fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
) -> bool {
    let gl_id = match desc {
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
        | ConstraintDesc::Level4(PreferenceConstraint::GroupFilledByAscendingOrder {
            group_list,
            ..
        }) => group_list,
        _ => return false,
    };
    fixed_group_lists.contains_key(gl_id)
}

/// Specialize a canonical [`ColloscopeIrModel`] for a set of fixed group lists:
/// pins all `StudentInGroup` variables for those lists, drops their 7 pure group-list
/// constraint families before simplification (so invalid fixed placements do not turn the
/// schedule model infeasible), simplifies `BoolDot` extras and `ForbiddenGroup` rows, and
/// prunes dead extras.
pub fn specialize_for_fixed_group_lists(
    ir: &ColloscopeIrModel,
    params: &Parameters,
    fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
) -> ColloscopeIrModel {
    if fixed_group_lists.is_empty() {
        return ir.clone();
    }
    let pins = group_list_pins(ir, params, fixed_group_lists);
    ir.specialize_filtered(&pins, |desc| {
        !is_pure_group_list_constraint_for(desc, fixed_group_lists)
    })
    .unwrap_or_else(|e| panic!("specialize_for_fixed_group_lists should succeed: {:?}", e))
}
