//! Colloscope parameters submodule
//!
//! This module defines the relevant types to describes the full set of parameters for colloscopes

use std::collections::BTreeSet;

use crate::ids::{
    GroupListId, IncompatId, NewId, PairingRuleId, PeriodId, SlotId, SlotPairingRuleId, StudentId,
    SubjectId, TeacherId, WeekId, WeekPatternId,
};

use super::*;

use collomatique_state::{ContentOrd, Lookup};

/// Full set of parameters to describe the constraints for colloscopes
///
/// This structure contains all the parameters we might want to adjust
/// to define the constraints for a colloscope.
///
/// This structure is used in two ways:
/// - a main version is used in [InnerData] to represent the currently edited parameters
/// - another version is used for each colloscope to store the parameters used for its generation
#[derive(Debug, Clone, Default, PartialEq, Eq, ContentOrd)]
pub struct Parameters {
    pub periods: periods::Periods,
    pub weeks: weeks::Weeks,
    pub subjects: subjects::Subjects,
    pub teachers: teachers::Teachers,
    pub students: students::Students,
    pub assignments: assignments::Assignments,
    pub week_patterns: week_patterns::WeekPatterns,
    pub slots: slots::Slots,
    pub incompats: incompats::Incompats,
    pub group_lists: group_lists::GroupLists,
    pub settings: settings::Settings,
    pub pairings: pairings::Pairings,
    pub slot_pairings: slot_pairings::SlotPairings,
    pub balancing: balancing::Balancing,
}

/// One interrogated slot paired with its owning subject and time window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterrogSlot<'a> {
    pub slot_id: SlotId,
    pub subject_id: SubjectId,
    pub slot: &'a slots::Slot,
    pub subject: &'a subjects::Subject,
    pub window: collomatique_time::SlotWithDuration,
}

impl Parameters {
    /// The single definition of "a slot can carry an interrogation on `week_id`":
    /// the week runs interrogations and is not excluded by the slot's pattern
    /// (or the slot has no pattern). Shared by the colloscope, the constraints
    /// layer and the Python glue.
    pub fn is_week_active(&self, week_id: WeekId, pattern: Option<WeekPatternId>) -> bool {
        self.week_patterns
            .is_week_active(&self.weeks, week_id, pattern)
    }

    /// The single definition of "slot `slot` can carry an interrogation on week
    /// `week`": the slot's subject runs interrogations, is not excluded on that
    /// week's period, and the week is active both for the subject's pattern and
    /// for the slot's own pattern.
    ///
    /// This mirrors exactly the dense skeleton's Some-cell rule
    /// (`ColloscopePeriod::new_empty_from_params` +
    /// `ColloscopeSlot::new_empty_from_params`): on validated data the predicate
    /// is true iff the dense cell exists and is `Some`. It is the possibility
    /// oracle behind the sparse colloscope surface and its consumers.
    pub fn is_interrogation_possible(&self, slot: SlotId, week: WeekId) -> bool {
        let Some((period_id, _pos)) = self.weeks.week_position(week) else {
            return false;
        };
        let Some((subject_id, slot_desc)) = self.slots.find_slot_with_subject(slot) else {
            return false;
        };
        let Some(subject) = self.subjects.find_subject(subject_id) else {
            return false;
        };
        if subject.parameters.interrogation_parameters.is_none() {
            return false;
        }
        if subject.excluded_periods.contains(&period_id) {
            return false;
        }
        self.is_week_active(week, subject.week_pattern)
            && self.is_week_active(week, slot_desc.week_pattern)
    }

    /// Active weeks in global week order for a week pattern and excluded-period set.
    ///
    /// Keeps every week whose period is not in `excluded_periods` and for which
    /// [`Self::is_week_active`] holds under `week_pattern_id` (so non-interrogation
    /// weeks and weeks disabled by the pattern are both skipped).
    pub fn weeks_for_week_pattern(
        &self,
        week_pattern_id: Option<WeekPatternId>,
        excluded_periods: &BTreeSet<PeriodId>,
    ) -> Vec<WeekId> {
        self.walk_weeks()
            .filter_map(|(period_id, week_id, _week_desc)| {
                (!excluded_periods.contains(&period_id)
                    && self.is_week_active(week_id, week_pattern_id))
                .then_some(week_id)
            })
            .collect()
    }

    /// Every slot of every subject that runs interrogations, with its time window.
    ///
    /// Preserves subject-id order and, within each subject, slot display order.
    /// Subjects without `interrogation_parameters` and slots whose `(start_time,
    /// duration)` window cannot form a [`collomatique_time::SlotWithDuration`]
    /// are skipped.
    pub fn all_interrog_slots(&self) -> Vec<InterrogSlot<'_>> {
        let mut result = Vec::new();
        for subject_id in self.slots.subjects_with_slots() {
            let Some(subject) = self.subjects.find_subject(subject_id) else {
                continue;
            };
            let Some(params) = subject.parameters.interrogation_parameters.as_ref() else {
                continue;
            };
            for (slot_id, slot) in self
                .slots
                .slots_for_subject(subject_id)
                .into_iter()
                .flatten()
            {
                let Some(window) = collomatique_time::SlotWithDuration::new(
                    slot.start_time.clone(),
                    params.duration,
                ) else {
                    continue;
                };
                result.push(InterrogSlot {
                    slot_id: *slot_id,
                    subject_id,
                    slot,
                    subject,
                    window,
                });
            }
        }
        result
    }

    /// Interrogated slots a student could be sitting at while `incompat_window`
    /// runs on `week`.
    ///
    /// Returns an empty vector if `week` is unknown or does not run
    /// interrogations. Otherwise preserves the order of `all_interrog_slots` and
    /// keeps slots whose time window overlaps `incompat_window`, whose subject
    /// runs on `week`'s period and has `student` assigned on that period, and
    /// for which `week` is active under both the slot's and the subject's week
    /// patterns.
    pub fn overlapping_interrog_slots(
        &self,
        all_interrog_slots: &[InterrogSlot<'_>],
        incompat_window: &collomatique_time::SlotWithDuration,
        student: StudentId,
        week: WeekId,
    ) -> Vec<SlotId> {
        let Some(week_desc) = self.weeks.find_week(week) else {
            return Vec::new();
        };
        if !week_desc.interrogations {
            return Vec::new();
        }
        let period_id = week_desc.period_id;

        all_interrog_slots
            .iter()
            .filter(|interrog_slot| {
                interrog_slot.window.overlaps_with(incompat_window)
                    && !interrog_slot.subject.excluded_periods.contains(&period_id)
                    && self
                        .assignments
                        .students(period_id, interrog_slot.subject_id)
                        .is_some_and(|students| students.contains(&student))
                    && self.is_week_active(week, interrog_slot.slot.week_pattern)
                    && self.is_week_active(week, interrog_slot.subject.week_pattern)
            })
            .map(|interrog_slot| interrog_slot.slot_id)
            .collect()
    }

    /// Students concerned by `group_list_id`, derived from its subject
    /// associations: the union of `assignments.students(period, subject)` over
    /// every `(period, subject)` associated with `group_list_id`.
    ///
    /// Returns an empty set when the list has no associations or is unknown.
    pub fn concerned_students_for_group_list(
        &self,
        group_list_id: GroupListId,
    ) -> BTreeSet<StudentId> {
        let mut concerned = BTreeSet::new();
        for ((period_id, subject_id), &gl_id) in self.group_lists.subjects_associations.iter() {
            if gl_id == group_list_id
                && let Some(students) = self.assignments.students(period_id, subject_id)
            {
                concerned.extend(students.iter().copied());
            }
        }
        concerned
    }
}

impl Parameters {
    /// The canonical global week order: every week of every period, in
    /// period-then-position order, each with its identity (delegates to
    /// [`weeks::Weeks::walk`], passing the sibling periods for display order).
    pub fn walk_weeks(&self) -> impl Iterator<Item = (PeriodId, WeekId, &weeks::Week)> + '_ {
        self.weeks.walk(&self.periods)
    }

    /// All week ids, in global week order (delegates to
    /// [`weeks::Weeks::week_ids`]).
    pub fn week_ids(&self) -> impl Iterator<Item = WeekId> + '_ {
        self.weeks.week_ids(&self.periods)
    }

    /// Total number of weeks across all periods (delegates to
    /// [`weeks::Weeks::count_weeks`]).
    ///
    /// This reads the week *table*, whereas [`Self::walk_weeks`] and
    /// [`Self::week_ids`] are period-keyed (they walk the ordering sidecar under
    /// the period display order). On a valid state the two conventions agree, but
    /// on a broken (dangling) state they disagree — an orphan week is counted
    /// here yet never walked. Never mix a `count_weeks`-derived total with a
    /// `walk_weeks`-derived index outside a validated state.
    pub fn count_weeks(&self) -> usize {
        self.weeks.count_weeks()
    }
}

// --- Keyed read interface (SQL-like lookup) ---
//
// One [`Lookup`] impl per entity kind, keyed on the matching typed id and
// resolving to the entity type declared in that id's `#[entity(…)]` attribute
// (`ids.rs`). Each delegates to the container accessor already used elsewhere
// in this module, so lookup borrows straight out of the table — no clone, no
// rebuild. These are the context impls the `Join` derives resolve against.

impl Lookup<PeriodId> for Parameters {
    type Entity = ();
    fn lookup(&self, id: PeriodId) -> Option<&()> {
        self.periods.ordered_period_list.get(&id)
    }
}

impl Lookup<WeekId> for Parameters {
    type Entity = weeks::Week;
    fn lookup(&self, id: WeekId) -> Option<&weeks::Week> {
        self.weeks.find_week(id)
    }
}

impl Lookup<SubjectId> for Parameters {
    type Entity = subjects::Subject;
    fn lookup(&self, id: SubjectId) -> Option<&subjects::Subject> {
        self.subjects.find_subject(id)
    }
}

impl Lookup<TeacherId> for Parameters {
    type Entity = teachers::Teacher;
    fn lookup(&self, id: TeacherId) -> Option<&teachers::Teacher> {
        self.teachers.teacher_map.get(&id)
    }
}

impl Lookup<StudentId> for Parameters {
    type Entity = students::Student;
    fn lookup(&self, id: StudentId) -> Option<&students::Student> {
        self.students.student_map.get(&id)
    }
}

impl Lookup<WeekPatternId> for Parameters {
    type Entity = week_patterns::WeekPattern;
    fn lookup(&self, id: WeekPatternId) -> Option<&week_patterns::WeekPattern> {
        self.week_patterns.week_pattern_map.get(&id)
    }
}

impl Lookup<SlotId> for Parameters {
    type Entity = slots::Slot;
    fn lookup(&self, id: SlotId) -> Option<&slots::Slot> {
        self.slots.find_slot(id)
    }
}

impl Lookup<IncompatId> for Parameters {
    type Entity = incompats::Incompatibility;
    fn lookup(&self, id: IncompatId) -> Option<&incompats::Incompatibility> {
        self.incompats.incompat_map.get(&id)
    }
}

impl Lookup<GroupListId> for Parameters {
    type Entity = group_lists::GroupList;
    fn lookup(&self, id: GroupListId) -> Option<&group_lists::GroupList> {
        self.group_lists.group_list_map.get(&id)
    }
}

impl Lookup<PairingRuleId> for Parameters {
    type Entity = pairings::PairingRule;
    fn lookup(&self, id: PairingRuleId) -> Option<&pairings::PairingRule> {
        self.pairings.pairing_rule_map.get(&id)
    }
}

impl Lookup<SlotPairingRuleId> for Parameters {
    type Entity = slot_pairings::SlotPairingRule;
    fn lookup(&self, id: SlotPairingRuleId) -> Option<&slot_pairings::SlotPairingRule> {
        self.slot_pairings.slot_pairing_rule_map.get(&id)
    }
}

impl Parameters {
    /// Typed keyed lookup — the fallible entry point.
    ///
    /// Resolves any typed id against its table, returning `None` when the id
    /// dangles. Use this for candidate/unvalidated data where a missing target
    /// is a legitimate outcome. The concrete entity type is inferred from the
    /// id kind through the [`Lookup`] impls above.
    pub fn lookup<I>(&self, id: I) -> Option<&<Self as Lookup<I>>::Entity>
    where
        Self: Lookup<I>,
    {
        <Self as Lookup<I>>::lookup(self, id)
    }

    /// Infallible resolution for already-validated data.
    ///
    /// The invariant checks guarantee no reference dangles once a document is
    /// committed, so on that data every id resolves. This variant unwraps that
    /// guarantee and **panics** (printing the offending id) if it is ever
    /// violated — a dangling id here is a bug, not an expected input.
    pub fn resolve<I: Id>(&self, id: I) -> &<Self as Lookup<I>>::Entity
    where
        Self: Lookup<I>,
    {
        <Self as Lookup<I>>::lookup(self, id)
            .unwrap_or_else(|| panic!("dangling {id:?} in validated data"))
    }
}

impl Parameters {
    /// Every primary-key id in the document, typed as [`NewId`], in the
    /// canonical table order.
    ///
    /// This is the single declared enumeration of the ten entity tables. The
    /// order — students, periods, subjects, teachers, week patterns, slots,
    /// incompats, group lists, pairing rules, slot pairing rules — is kept
    /// identical to the historical `Parameters::ids` chain, which now defers
    /// to this method.
    pub fn all_ids(&self) -> impl Iterator<Item = NewId> + '_ {
        self.students
            .student_map
            .keys()
            .map(NewId::from)
            .chain(self.periods.period_ids().map(NewId::from))
            .chain(self.week_ids().map(NewId::from))
            .chain(self.subjects.ordered_subject_list.keys().map(NewId::from))
            .chain(self.teachers.teacher_map.keys().map(NewId::from))
            .chain(self.week_patterns.week_pattern_map.keys().map(NewId::from))
            .chain(self.slots.slot_ids().map(NewId::from))
            .chain(self.incompats.incompat_map.keys().map(NewId::from))
            .chain(self.group_lists.group_list_map.keys().map(NewId::from))
            .chain(self.pairings.pairing_rule_map.keys().map(NewId::from))
            .chain(
                self.slot_pairings
                    .slot_pairing_rule_map
                    .keys()
                    .map(NewId::from),
            )
    }

    /// USED INTERNALLY
    ///
    /// Returns an iterator on all ids that appear in the colloscope params, as
    /// raw `u64`. A thin numeric adapter over [`Parameters::all_ids`].
    pub(crate) fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.all_ids().map(|id| id.inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::periods::Periods;
    use crate::slots::{Slot, Slots};
    use crate::subjects::{Subject, SubjectInterrogationParameters, SubjectParameters};
    use crate::week_patterns::WeekPattern;
    use crate::weeks::{WeekDesc, Weeks};
    use chrono::{NaiveTime, Weekday as ChronoWeekday};
    use collomatique_time::{
        NonZeroMinutes, SlotStart, SlotWithDuration, Weekday, WholeMinuteTime,
    };

    fn pid(n: u64) -> PeriodId {
        unsafe { PeriodId::new(n) }
    }
    fn wid(n: u64) -> WeekId {
        unsafe { WeekId::new(n) }
    }
    fn sid(n: u64) -> SubjectId {
        unsafe { SubjectId::new(n) }
    }
    fn tid(n: u64) -> TeacherId {
        unsafe { TeacherId::new(n) }
    }
    fn slot_id(n: u64) -> SlotId {
        unsafe { SlotId::new(n) }
    }
    fn stid(n: u64) -> StudentId {
        unsafe { StudentId::new(n) }
    }
    fn wpid(n: u64) -> WeekPatternId {
        unsafe { WeekPatternId::new(n) }
    }

    fn slot_start(day: ChronoWeekday, hour: u32, min: u32) -> SlotStart {
        SlotStart {
            weekday: Weekday(day),
            start_time: WholeMinuteTime::new(NaiveTime::from_hms_opt(hour, min, 0).unwrap())
                .unwrap(),
        }
    }

    fn window(day: ChronoWeekday, hour: u32, min: u32, duration_mins: u32) -> SlotWithDuration {
        SlotWithDuration::new(
            slot_start(day, hour, min),
            NonZeroMinutes::new(duration_mins).unwrap(),
        )
        .unwrap()
    }

    fn make_subject(
        name: &str,
        duration_mins: Option<u32>,
        excluded_periods: BTreeSet<PeriodId>,
        week_pattern: Option<WeekPatternId>,
    ) -> Subject {
        Subject {
            parameters: SubjectParameters {
                name: name.to_string(),
                interrogation_parameters: duration_mins.map(|mins| {
                    SubjectInterrogationParameters {
                        duration: NonZeroMinutes::new(mins).unwrap(),
                        ..SubjectInterrogationParameters::default()
                    }
                }),
            },
            excluded_periods,
            week_pattern,
        }
    }

    fn make_slot(
        subject_id: SubjectId,
        teacher_id: TeacherId,
        start_time: SlotStart,
        week_pattern: Option<WeekPatternId>,
    ) -> Slot {
        Slot {
            subject_id,
            teacher_id,
            start_time,
            extra_info: String::new(),
            week_pattern,
            cost: 0,
        }
    }

    #[test]
    fn weeks_for_week_pattern_respects_interrogations_patterns_and_excluded_periods() {
        let mut params = Parameters::default();
        let p1 = pid(1);
        let p2 = pid(2);
        let w1 = wid(10);
        let w2 = wid(11);
        let w3 = wid(12);
        let w4 = wid(13);
        let w5 = wid(14);
        let wp = wpid(20);
        let unknown_wp = wpid(21);

        // Period display order: p2 before p1 to check global walk order.
        params.periods = Periods::from_ordered_ids(None, vec![p2, p1]).unwrap();
        params.weeks = Weeks::from_period_rows([
            (
                p1,
                vec![
                    (w1, WeekDesc::new(true)),
                    (w2, WeekDesc::new(false)),
                    (w3, WeekDesc::new(true)),
                ],
            ),
            (
                p2,
                vec![(w4, WeekDesc::new(true)), (w5, WeekDesc::new(false))],
            ),
        ])
        .unwrap();
        params.week_patterns.week_pattern_map.insert(
            wp,
            WeekPattern {
                name: "skip w3".into(),
                excluded_weeks: BTreeSet::from([w3]),
            },
        );

        let no_excl = BTreeSet::new();
        // None pattern: all interrogation weeks in global order (p2 then p1), skipping w5 and w2.
        assert_eq!(
            params.weeks_for_week_pattern(None, &no_excl),
            vec![w4, w1, w3]
        );

        // Some pattern: also excludes w3.
        assert_eq!(
            params.weeks_for_week_pattern(Some(wp), &no_excl),
            vec![w4, w1]
        );

        // Unknown pattern id behaves as no exclusions (matching is_week_active).
        assert_eq!(
            params.weeks_for_week_pattern(Some(unknown_wp), &no_excl),
            vec![w4, w1, w3]
        );

        // Excluded period skips all weeks belonging to that period.
        let excl_p2 = BTreeSet::from([p2]);
        assert_eq!(params.weeks_for_week_pattern(None, &excl_p2), vec![w1, w3]);
        assert_eq!(params.weeks_for_week_pattern(Some(wp), &excl_p2), vec![w1]);

        // Excluding all periods yields empty.
        let excl_all = BTreeSet::from([p1, p2]);
        assert!(params.weeks_for_week_pattern(None, &excl_all).is_empty());
    }

    #[test]
    fn all_interrog_slots_preserves_order_and_skips_non_interrog_or_midnight_slots() {
        let mut params = Parameters::default();
        let subj_low = sid(1);
        let subj_no_interrog = sid(2);
        let subj_high = sid(3);
        let teacher = tid(10);

        let sl_a = slot_id(100);
        let sl_b = slot_id(101);
        let sl_midnight = slot_id(102);
        let sl_no_interrog = slot_id(103);
        let sl_c = slot_id(104);

        // Insert subjects in display order [subj_high, subj_no_interrog, subj_low]
        // to confirm subject-id order comes from Slots::subjects_with_slots.
        params.subjects.ordered_subject_list = vec![
            (
                subj_high,
                make_subject("High", Some(60), BTreeSet::new(), None),
            ),
            (
                subj_no_interrog,
                make_subject("NoInterrog", None, BTreeSet::new(), None),
            ),
            (
                subj_low,
                make_subject("Low", Some(60), BTreeSet::new(), None),
            ),
        ]
        .try_into()
        .unwrap();

        // Within subj_low, put sl_b before sl_a in display order, plus a midnight-crossing slot.
        params.slots = Slots::from_subject_rows([
            (
                subj_high,
                vec![(
                    sl_c,
                    make_slot(
                        subj_high,
                        teacher,
                        slot_start(ChronoWeekday::Tue, 14, 0),
                        None,
                    ),
                )],
            ),
            (
                subj_no_interrog,
                vec![(
                    sl_no_interrog,
                    make_slot(
                        subj_no_interrog,
                        teacher,
                        slot_start(ChronoWeekday::Mon, 10, 0),
                        None,
                    ),
                )],
            ),
            (
                subj_low,
                vec![
                    (
                        sl_b,
                        make_slot(
                            subj_low,
                            teacher,
                            slot_start(ChronoWeekday::Mon, 10, 0),
                            None,
                        ),
                    ),
                    (
                        sl_midnight,
                        make_slot(
                            subj_low,
                            teacher,
                            slot_start(ChronoWeekday::Mon, 23, 30),
                            None,
                        ),
                    ),
                    (
                        sl_a,
                        make_slot(
                            subj_low,
                            teacher,
                            slot_start(ChronoWeekday::Mon, 8, 0),
                            None,
                        ),
                    ),
                ],
            ),
        ])
        .unwrap();

        let all = params.all_interrog_slots();
        let ids: Vec<(SubjectId, SlotId)> = all.iter().map(|s| (s.subject_id, s.slot_id)).collect();
        assert_eq!(
            ids,
            vec![(subj_low, sl_b), (subj_low, sl_a), (subj_high, sl_c)]
        );
        assert_eq!(all[0].window, window(ChronoWeekday::Mon, 10, 0, 60));
        assert_eq!(all[1].window, window(ChronoWeekday::Mon, 8, 0, 60));
        assert_eq!(all[2].window, window(ChronoWeekday::Tue, 14, 0, 60));
        assert_eq!(all[0].slot, params.slots.find_slot(sl_b).unwrap());
        assert_eq!(
            all[0].subject,
            params.subjects.find_subject(subj_low).unwrap()
        );
    }

    #[test]
    fn overlapping_interrog_slots_filters_geometry_enrollment_periods_and_patterns() {
        let mut params = Parameters::default();
        let p1 = pid(1);
        let p2 = pid(2);
        let w1 = wid(10);
        let w_no_interrog = wid(11);
        let w2 = wid(12);
        let w_unknown = wid(99);

        let st_enrolled = stid(20);
        let st_unassigned = stid(21);
        let teacher = tid(30);

        let wp_skip_w1_slot = wpid(40);
        let wp_skip_w1_subj = wpid(41);

        let subj_main = sid(50);
        let subj_excl_p1 = sid(51);
        let subj_pat_skip_w1 = sid(52);

        let sl_overlap = slot_id(60);
        let sl_adjacent_before = slot_id(61);
        let sl_adjacent_after = slot_id(62);
        let sl_other_day = slot_id(63);
        let sl_slot_pat_skip_w1 = slot_id(64);
        let sl_excl_p1 = slot_id(65);
        let sl_subj_pat_skip_w1 = slot_id(66);

        params.periods = Periods::from_ordered_ids(None, vec![p1, p2]).unwrap();
        params.weeks = Weeks::from_period_rows([
            (
                p1,
                vec![
                    (w1, WeekDesc::new(true)),
                    (w_no_interrog, WeekDesc::new(false)),
                ],
            ),
            (p2, vec![(w2, WeekDesc::new(true))]),
        ])
        .unwrap();

        params.week_patterns.week_pattern_map.insert(
            wp_skip_w1_slot,
            WeekPattern {
                name: "skip w1 slot".into(),
                excluded_weeks: BTreeSet::from([w1]),
            },
        );
        params.week_patterns.week_pattern_map.insert(
            wp_skip_w1_subj,
            WeekPattern {
                name: "skip w1 subj".into(),
                excluded_weeks: BTreeSet::from([w1]),
            },
        );

        params.subjects.ordered_subject_list = vec![
            (
                subj_main,
                make_subject("Main", Some(60), BTreeSet::new(), None),
            ),
            (
                subj_excl_p1,
                make_subject("ExclP1", Some(60), BTreeSet::from([p1]), None),
            ),
            (
                subj_pat_skip_w1,
                make_subject("SubjPat", Some(60), BTreeSet::new(), Some(wp_skip_w1_subj)),
            ),
        ]
        .try_into()
        .unwrap();

        // Incompat window under test: Monday 10:00 - 11:00.
        let incompat_win = window(ChronoWeekday::Mon, 10, 0, 60);

        params.slots = Slots::from_subject_rows([
            (
                subj_main,
                vec![
                    // Overlaps Mon 10:00-11:00 (09:30-10:30)
                    (
                        sl_overlap,
                        make_slot(
                            subj_main,
                            teacher,
                            slot_start(ChronoWeekday::Mon, 9, 30),
                            None,
                        ),
                    ),
                    // Adjacent before: Mon 09:00-10:00
                    (
                        sl_adjacent_before,
                        make_slot(
                            subj_main,
                            teacher,
                            slot_start(ChronoWeekday::Mon, 9, 0),
                            None,
                        ),
                    ),
                    // Adjacent after: Mon 11:00-12:00
                    (
                        sl_adjacent_after,
                        make_slot(
                            subj_main,
                            teacher,
                            slot_start(ChronoWeekday::Mon, 11, 0),
                            None,
                        ),
                    ),
                    // Different day, same time: Tue 10:00-11:00
                    (
                        sl_other_day,
                        make_slot(
                            subj_main,
                            teacher,
                            slot_start(ChronoWeekday::Tue, 10, 0),
                            None,
                        ),
                    ),
                    // Overlaps, but disabled on w1 by slot week pattern
                    (
                        sl_slot_pat_skip_w1,
                        make_slot(
                            subj_main,
                            teacher,
                            slot_start(ChronoWeekday::Mon, 10, 0),
                            Some(wp_skip_w1_slot),
                        ),
                    ),
                ],
            ),
            (
                subj_excl_p1,
                vec![
                    // Overlaps, but subject excludes p1
                    (
                        sl_excl_p1,
                        make_slot(
                            subj_excl_p1,
                            teacher,
                            slot_start(ChronoWeekday::Mon, 10, 0),
                            None,
                        ),
                    ),
                ],
            ),
            (
                subj_pat_skip_w1,
                vec![
                    // Overlaps, but subject week pattern disables w1
                    (
                        sl_subj_pat_skip_w1,
                        make_slot(
                            subj_pat_skip_w1,
                            teacher,
                            slot_start(ChronoWeekday::Mon, 10, 0),
                            None,
                        ),
                    ),
                ],
            ),
        ])
        .unwrap();

        // Enroll st_enrolled in all three subjects on both periods.
        for period in [p1, p2] {
            for subj in [subj_main, subj_excl_p1, subj_pat_skip_w1] {
                params
                    .assignments
                    .map
                    .insert((period, subj), BTreeSet::from([st_enrolled]));
            }
        }

        let all = params.all_interrog_slots();

        // On w1 (in p1): only sl_overlap survives; adjacent, other day, slot pattern,
        // excluded period, and subject pattern are all filtered out.
        assert_eq!(
            params.overlapping_interrog_slots(&all, &incompat_win, st_enrolled, w1),
            vec![sl_overlap]
        );

        // On w2 (in p2): p1 exclusion no longer applies, and both week patterns only
        // exclude w1, so sl_overlap, sl_slot_pat_skip_w1, sl_excl_p1, sl_subj_pat_skip_w1
        // all match in all_interrog_slots order.
        assert_eq!(
            params.overlapping_interrog_slots(&all, &incompat_win, st_enrolled, w2),
            vec![
                sl_overlap,
                sl_slot_pat_skip_w1,
                sl_excl_p1,
                sl_subj_pat_skip_w1
            ]
        );

        // Unassigned student gets nothing.
        assert!(
            params
                .overlapping_interrog_slots(&all, &incompat_win, st_unassigned, w1)
                .is_empty()
        );
        assert!(
            params
                .overlapping_interrog_slots(&all, &incompat_win, st_unassigned, w2)
                .is_empty()
        );

        // Non-interrogation week returns empty.
        assert!(
            params
                .overlapping_interrog_slots(&all, &incompat_win, st_enrolled, w_no_interrog)
                .is_empty()
        );

        // Unknown WeekId returns empty.
        assert!(
            params
                .overlapping_interrog_slots(&all, &incompat_win, st_enrolled, w_unknown)
                .is_empty()
        );
    }

    #[test]
    fn concerned_students_for_group_list_is_union_over_associations() {
        let mut params = Parameters::default();
        let p1 = pid(1);
        let p2 = pid(2);
        let s1 = sid(10);
        let s2 = sid(11);
        let st1 = stid(20);
        let st2 = stid(21);
        let st3 = stid(22);
        let gl1 = unsafe { GroupListId::new(30) };
        let gl2 = unsafe { GroupListId::new(31) };
        let gl_unused = unsafe { GroupListId::new(32) };
        let gl_empty_assoc = unsafe { GroupListId::new(33) };

        params
            .assignments
            .map
            .insert((p1, s1), BTreeSet::from([st1, st2]));
        params
            .assignments
            .map
            .insert((p2, s2), BTreeSet::from([st2, st3]));
        params
            .assignments
            .map
            .insert((p1, s2), BTreeSet::from([st3]));
        // (p2, s1) intentionally has no entry in `assignments`.

        params
            .group_lists
            .subjects_associations
            .insert((p1, s1), gl1);
        params
            .group_lists
            .subjects_associations
            .insert((p2, s2), gl1);
        params
            .group_lists
            .subjects_associations
            .insert((p1, s2), gl2);
        params
            .group_lists
            .subjects_associations
            .insert((p2, s1), gl_empty_assoc);

        assert_eq!(
            params.concerned_students_for_group_list(gl1),
            BTreeSet::from([st1, st2, st3])
        );
        assert_eq!(
            params.concerned_students_for_group_list(gl2),
            BTreeSet::from([st3])
        );
        assert!(
            params
                .concerned_students_for_group_list(gl_unused)
                .is_empty()
        );
        assert!(
            params
                .concerned_students_for_group_list(gl_empty_assoc)
                .is_empty()
        );
    }
}
