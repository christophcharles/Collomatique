//! Input side of the translation layer: from the document state and the
//! user's request to the deduplicated list specs the model is built from.

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::{
    GroupListId, NonEmptyRangeInclusive, PeriodId, StudentId, SubjectId,
};
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

/// What one generated group list must satisfy. The solver knows nothing
/// about subjects: one list is built per distinct spec. `Ord` (via the
/// `NonEmptyRangeInclusive` ordering) makes the spec its own dedup key.
///
/// The fields are private and the constructor is fallible: an unsatisfiable
/// (student count, size range) combination is unrepresentable, so everything
/// downstream — the group count of `VarEnv`, the model, the conversion — may
/// assume a feasible spec.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct GroupListSpec {
    students: BTreeSet<StudentId>,
    students_per_group: NonEmptyRangeInclusive<NonZeroU32>,
}

/// Why a [`GroupListSpec`] cannot exist. Splitting `n` students into `k`
/// groups of `min` to `max` needs `k·min <= n <= k·max`, so the feasible
/// counts are the interval `⌈n/max⌉ ..= ⌊n/min⌋`, and the spec is
/// satisfiable exactly when that interval is non-empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GroupListSpecError {
    #[error("a group list spec needs at least one student")]
    NoStudents,
    #[error("{students} students cannot be split into groups of {min} to {max} students")]
    UnsatisfiableSize {
        students: u32,
        min: NonZeroU32,
        max: NonZeroU32,
    },
}

impl GroupListSpec {
    /// The single feasibility gate of the crate: at least one student, and
    /// `⌈n/max⌉ · min <= n` (the minimal group count must not undershoot the
    /// minimum size). The config dialog runs it before offering a pair for
    /// rebuild, so a failure downstream is a caller bug.
    pub fn new(
        students: BTreeSet<StudentId>,
        students_per_group: NonEmptyRangeInclusive<NonZeroU32>,
    ) -> Result<GroupListSpec, GroupListSpecError> {
        let n = u32::try_from(students.len()).unwrap_or(u32::MAX);
        if n == 0 {
            return Err(GroupListSpecError::NoStudents);
        }
        let min = *students_per_group.start();
        let max = *students_per_group.end();
        // The minimal count is the only one worth testing: below it the
        // groups overflow `max`, above it they only get emptier.
        let count = n.div_ceil(max.get());
        if u64::from(count) * u64::from(min.get()) > u64::from(n) {
            return Err(GroupListSpecError::UnsatisfiableSize {
                students: n,
                min,
                max,
            });
        }
        Ok(GroupListSpec {
            students,
            students_per_group,
        })
    }

    /// Exactly the students that must be placed. Every one gets a group.
    pub fn students(&self) -> &BTreeSet<StudentId> {
        &self.students
    }

    /// The allowed group size range, from the subject's
    /// `SubjectInterrogationParameters.students_per_group`.
    pub fn students_per_group(&self) -> &NonEmptyRangeInclusive<NonZeroU32> {
        &self.students_per_group
    }
}

/// The user's selection, as assembled by the config dialog (piece 2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GenerationRequest {
    /// (period, subject) pairs to build new lists for.
    pub rebuild: BTreeSet<(PeriodId, SubjectId)>,
    /// Existing non-empty lists the objective reads as fixed groupings: the
    /// meetings they already impose count, and are not undone.
    pub kept_lists: BTreeSet<GroupListId>,
}

/// The request the config dialog opens with: rebuild every (period, subject)
/// pair that could take a list and has none — the subject holds
/// interrogations and does not exclude the period, and no association exists
/// for the pair — and keep every non-empty list (one with at least one
/// placement in `colloscope.group_lists`) as a stability anchor.
///
/// Deliberately *not* filtered through [`GroupListSpec::new`]: an infeasible
/// pair is defaulted on like any other, the dialog paints it red and blocks
/// « Valider » until it is deselected, and [`build_generation_plan`] refuses
/// it with [`GenerationPlanError::InvalidSpec`]. That is the same gate, run
/// once, downstream of the default.
///
/// Pairs nobody is registered for are defaulted on too, for the same reason:
/// the plan reports them as `skipped`, which is not an error.
pub fn default_generation_request(
    params: &Parameters,
    colloscope: &Colloscope,
) -> GenerationRequest {
    GenerationRequest {
        rebuild: params
            .periods
            .period_ids()
            .flat_map(|period| {
                params
                    .subjects
                    .ordered_subject_list
                    .iter()
                    .filter(move |(_id, subject)| {
                        subject.parameters.interrogation_parameters.is_some()
                            && !subject.excluded_periods.contains(&period)
                    })
                    .filter(move |(id, _subject)| {
                        !params
                            .group_lists
                            .subjects_associations
                            .contains(&(period, *id))
                    })
                    .map(move |(id, _subject)| (period, id))
            })
            .collect(),
        kept_lists: params
            .group_lists
            .group_list_map
            .iter()
            .filter(|(id, _list)| colloscope.group_list(*id).is_some_and(|m| !m.is_empty()))
            .map(|(id, _list)| id)
            .collect(),
    }
}

/// One kept list, as the greedy objective sees it: its actual
/// groups and how many (period, subject) pairs currently use it. Partner
/// counts come from the actual group sizes, never from the list's size
/// range — kept lists may be user-made and unbalanced. A list
/// associated to zero pairs has `use_count == 0` and is naturally inert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptList {
    /// The groups, as student sets, in the list's own group order.
    pub groups: Vec<BTreeSet<StudentId>>,
    /// Number of (period, subject) pairs associated to this list, read off
    /// `GroupLists::subjects_associations` when the plan was built.
    pub use_count: usize,
}

/// The deduplicated, model-ready form of a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationPlan {
    /// Deduplicated specs, each with the (period, subject) pairs it covers.
    /// The order is deterministic (sorted by the dedup key); `GroupListIdx`
    /// indexes into this vector.
    pub specs: Vec<(GroupListSpec, BTreeSet<(PeriodId, SubjectId)>)>,
    /// (period, subject) pairs skipped because nobody is registered —
    /// reported so the UI can warn instead of silently dropping them.
    pub skipped: BTreeSet<(PeriodId, SubjectId)>,
    /// The kept lists, in ascending `GroupListId` order (the
    /// request's `kept_lists` is a `BTreeSet`). Both generators read them the
    /// same way: real, immutable list-uses, whose meetings enter the collision
    /// objective as constant mass.
    pub kept_lists: Vec<KeptList>,
}

/// A malformed request. These are caller bugs (the config dialog only
/// offers valid choices), as opposed to the legitimate `skipped` pairs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GenerationPlanError {
    #[error("rebuild pair references unknown period {0:?}")]
    UnknownPeriod(PeriodId),
    #[error("rebuild pair references unknown subject {0:?}")]
    UnknownSubject(SubjectId),
    #[error("rebuild pair references subject {0:?} which has no interrogations")]
    SubjectWithoutInterrogations(SubjectId),
    #[error("kept list {0:?} does not exist")]
    UnknownKeptList(GroupListId),
    #[error("kept list {0:?} is empty")]
    KeptListEmpty(GroupListId),
    #[error("rebuild pair ({0:?}, {1:?}) has an unusable spec: {2}")]
    InvalidSpec(PeriodId, SubjectId, GroupListSpecError),
}

/// Turns a user request into the input both generators read: deduplicated
/// specs, the (period, subject) pairs nobody is registered for, and the kept
/// lists whose groupings already put mass on the objective.
pub fn build_generation_plan(
    params: &Parameters,
    colloscope: &Colloscope,
    request: &GenerationRequest,
) -> Result<GenerationPlan, GenerationPlanError> {
    for list_id in &request.kept_lists {
        if params.group_lists.group_list_map.get(list_id).is_none() {
            return Err(GenerationPlanError::UnknownKeptList(*list_id));
        }
        if !colloscope
            .group_list(*list_id)
            .is_some_and(|m| !m.is_empty())
        {
            return Err(GenerationPlanError::KeptListEmpty(*list_id));
        }
    }

    let mut skipped = BTreeSet::new();
    // Dedup key: the spec itself. The `BTreeMap` makes the final spec
    // order deterministic (sorted by student set, then range).
    let mut spec_map: BTreeMap<GroupListSpec, BTreeSet<(PeriodId, SubjectId)>> = BTreeMap::new();

    for &(period, subject) in &request.rebuild {
        if params.periods.find_period_position(period).is_none() {
            return Err(GenerationPlanError::UnknownPeriod(period));
        }
        let subject_data = params
            .subjects
            .find_subject(subject)
            .ok_or(GenerationPlanError::UnknownSubject(subject))?;
        let interrogation_params = subject_data
            .parameters
            .interrogation_parameters
            .as_ref()
            .ok_or(GenerationPlanError::SubjectWithoutInterrogations(subject))?;

        // An absent row is the canonical form of "nobody assigned"; the
        // emptiness guard is defensive against a non-canonical one.
        let students = match params.assignments.students(period, subject) {
            Some(students) if !students.is_empty() => students.clone(),
            _ => {
                skipped.insert((period, subject));
                continue;
            }
        };

        // The config dialog gates on the very same constructor, so a
        // failure here is a caller bug like the variants above.
        let spec = GroupListSpec::new(students, interrogation_params.students_per_group.clone())
            .map_err(|e| GenerationPlanError::InvalidSpec(period, subject, e))?;
        spec_map.entry(spec).or_default().insert((period, subject));
    }

    let specs: Vec<(GroupListSpec, BTreeSet<(PeriodId, SubjectId)>)> =
        spec_map.into_iter().collect();

    // One reverse pass: how many (period, subject) pairs each kept list
    // currently serves. `subjects_associations` has no reverse index.
    let mut use_counts: BTreeMap<GroupListId, usize> = BTreeMap::new();
    for (_pair, list_id) in params.group_lists.subjects_associations.iter() {
        *use_counts.entry(*list_id).or_default() += 1;
    }

    let mut kept_lists = Vec::new();
    for list_id in &request.kept_lists {
        let list = params
            .group_lists
            .group_list_map
            .get(list_id)
            .expect("kept lists were validated above");
        let group_count = list.params().group_names.len();
        let mut groups = vec![BTreeSet::new(); group_count];
        if let Some(placements) = colloscope.group_list(*list_id) {
            for (&student_id, &group_num) in placements {
                if let Some(bucket) = groups.get_mut(group_num as usize) {
                    bucket.insert(student_id);
                }
            }
        }
        // Recorded faithfully, zero uses included: dropping the inert ones
        // is the generators' business, not the plan builder's. The list's own
        // size range is not recorded at all — the mass of a kept meeting comes
        // from the *actual* group sizes, since a user-made list may be
        // unbalanced.
        kept_lists.push(KeptList {
            groups,
            use_count: use_counts.get(list_id).copied().unwrap_or(0),
        });
    }

    Ok(GenerationPlan {
        specs,
        skipped,
        kept_lists,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
    use collomatique_state_colloscopes::ids::Id;
    use collomatique_state_colloscopes::{
        Subject, SubjectInterrogationParameters, SubjectParameters,
    };

    pub(crate) fn student(n: u64) -> StudentId {
        unsafe { StudentId::new(n) }
    }
    pub(crate) fn subject_id(n: u64) -> SubjectId {
        unsafe { SubjectId::new(n) }
    }
    pub(crate) fn period_id(n: u64) -> PeriodId {
        unsafe { PeriodId::new(n) }
    }
    pub(crate) fn group_list_id(n: u64) -> GroupListId {
        unsafe { GroupListId::new(n) }
    }

    pub(crate) fn set(ns: &[u64]) -> BTreeSet<StudentId> {
        ns.iter().map(|&n| student(n)).collect()
    }

    pub(crate) fn range(min: u32, max: u32) -> NonEmptyRangeInclusive<NonZeroU32> {
        NonEmptyRangeInclusive::new(
            NonZeroU32::new(min).expect("non-zero")..=NonZeroU32::new(max).expect("non-zero"),
        )
        .expect("non-empty")
    }

    /// `count` distinct (period, subject) pairs, so a spec can be given a
    /// multiplicity. Coverage is read honestly — a spec covering nothing
    /// weighs nothing in the objective — so anything that exercises scoring
    /// must supply pairs.
    fn covered(spec: usize, count: usize) -> BTreeSet<(PeriodId, SubjectId)> {
        (0..count as u64)
            .map(|i| (period_id(1), subject_id(spec as u64 * 100 + i + 1)))
            .collect()
    }

    /// A hand-built plan: `specs` are `(students, (min, max), use count)` and
    /// `kept` are `(groups, use count)`. The specs must be feasible — an
    /// unsatisfiable one has no place in a plan at all.
    ///
    /// The coverage is what the collision objective reads, so it is spelled
    /// out rather than defaulted: a multiplicity-0 list is placed like any
    /// other but weighs nothing.
    pub(crate) fn plan_with_uses(
        specs: &[(&[u64], (u32, u32), usize)],
        kept: &[(&[&[u64]], usize)],
    ) -> GenerationPlan {
        GenerationPlan {
            specs: specs
                .iter()
                .enumerate()
                .map(|(i, &(students, (min, max), uses))| {
                    let spec =
                        GroupListSpec::new(set(students), range(min, max)).expect("feasible spec");
                    (spec, covered(i, uses))
                })
                .collect(),
            skipped: BTreeSet::new(),
            kept_lists: kept
                .iter()
                .map(|&(groups, use_count)| KeptList {
                    groups: groups.iter().map(|group| set(group)).collect(),
                    use_count,
                })
                .collect(),
        }
    }

    fn subject_with_range(min: u32, max: u32) -> Subject {
        Subject {
            parameters: SubjectParameters {
                name: "S".to_string(),
                interrogation_parameters: Some(SubjectInterrogationParameters {
                    students_per_group: range(min, max),
                    ..Default::default()
                }),
            },
            excluded_periods: BTreeSet::new(),
            week_pattern: None,
        }
    }

    fn subject_without_interrogations() -> Subject {
        Subject {
            parameters: SubjectParameters {
                name: "S".to_string(),
                interrogation_parameters: None,
            },
            excluded_periods: BTreeSet::new(),
            week_pattern: None,
        }
    }

    /// A group list with the given placements, unnamed, at the range of
    /// subjects 1 and 2 — so its pins land in the class those subjects build.
    pub(crate) fn group_list_with_placements(
        groups: &[&[u64]],
    ) -> (GroupList, BTreeMap<StudentId, u32>) {
        group_list_with_placements_with_range(groups, range(2, 3))
    }

    /// Two periods; subjects 1 and 2 share the range 2..=3, subject 3 has
    /// 1..=2, subject 4 has no interrogations and subject 5 has the range
    /// 5..=6, unsatisfiable for the four students it is assigned; four
    /// assignment rows, all on period 1.
    pub(crate) fn base_params() -> Parameters {
        let mut params = Parameters::default();
        params.periods.ordered_period_list = vec![(period_id(1), ()), (period_id(2), ())]
            .try_into()
            .expect("distinct period ids");
        params.subjects.ordered_subject_list = vec![
            (subject_id(1), subject_with_range(2, 3)),
            (subject_id(2), subject_with_range(2, 3)),
            (subject_id(3), subject_with_range(1, 2)),
            (subject_id(4), subject_without_interrogations()),
            (subject_id(5), subject_with_range(5, 6)),
        ]
        .try_into()
        .expect("distinct subject ids");
        params.assignments.map = vec![
            ((period_id(1), subject_id(1)), set(&[1, 2, 3, 4])),
            ((period_id(1), subject_id(2)), set(&[1, 2, 3, 4])),
            ((period_id(1), subject_id(3)), set(&[1, 2, 3, 4])),
            ((period_id(1), subject_id(5)), set(&[1, 2, 3, 4])),
        ]
        .into_iter()
        .collect();
        params
    }

    fn request(rebuild: &[(u64, u64)], kept: &[u64]) -> GenerationRequest {
        GenerationRequest {
            rebuild: rebuild
                .iter()
                .map(|&(p, s)| (period_id(p), subject_id(s)))
                .collect(),
            kept_lists: kept.iter().map(|&id| group_list_id(id)).collect(),
        }
    }

    /// A group list with the given placements and size range, unnamed.
    pub(crate) fn group_list_with_placements_with_range(
        groups: &[&[u64]],
        students_per_group: NonEmptyRangeInclusive<NonZeroU32>,
    ) -> (GroupList, BTreeMap<StudentId, u32>) {
        let mut placements = BTreeMap::new();
        for (group_idx, students) in groups.iter().enumerate() {
            for &s in *students {
                placements.insert(student(s), group_idx as u32);
            }
        }
        let gl = GroupList::from_params(GroupListParameters {
            name: "Kept".to_string(),
            students_per_group,
            group_names: vec![None; groups.len()],
        });
        (gl, placements)
    }

    #[test]
    fn spec_needs_students() {
        assert_eq!(
            GroupListSpec::new(BTreeSet::new(), range(1, 2)),
            Err(GroupListSpecError::NoStudents)
        );
    }

    #[test]
    fn spec_rejects_unsatisfiable_sizes() {
        // 2 students in groups of 3 to 4: the minimal count is
        // ceil(2 / 4) = 1 group, which then needs 3 students.
        assert_eq!(
            GroupListSpec::new(set(&[1, 2]), range(3, 4)),
            Err(GroupListSpecError::UnsatisfiableSize {
                students: 2,
                min: NonZeroU32::new(3).expect("non-zero"),
                max: NonZeroU32::new(4).expect("non-zero"),
            })
        );
    }

    #[test]
    fn spec_feasibility_is_exact_at_the_boundary() {
        // Fixed size 2: ceil(5 / 2) = 3 groups need 6 students, so 5 is
        // rejected and 6 is accepted. A loose `n >= min` test would accept
        // both, and a `n % min == 0` test would reject sizes that a wider
        // range makes perfectly splittable (7 students in groups of 2 to 3).
        assert_eq!(
            GroupListSpec::new(set(&[1, 2, 3, 4, 5]), range(2, 2)),
            Err(GroupListSpecError::UnsatisfiableSize {
                students: 5,
                min: NonZeroU32::new(2).expect("non-zero"),
                max: NonZeroU32::new(2).expect("non-zero"),
            })
        );
        assert!(GroupListSpec::new(set(&[1, 2, 3, 4, 5, 6]), range(2, 2)).is_ok());
        assert!(GroupListSpec::new(set(&[1, 2, 3, 4, 5, 6, 7]), range(2, 3)).is_ok());
    }

    #[test]
    fn unsatisfiable_sizes_error() {
        let params = base_params();
        let colloscope = Colloscope::default();
        // Subject 5 wants groups of 5 to 6 students out of the four
        // registered ones.
        assert_eq!(
            build_generation_plan(&params, &colloscope, &request(&[(1, 5)], &[])),
            Err(GenerationPlanError::InvalidSpec(
                period_id(1),
                subject_id(5),
                GroupListSpecError::UnsatisfiableSize {
                    students: 4,
                    min: NonZeroU32::new(5).expect("non-zero"),
                    max: NonZeroU32::new(6).expect("non-zero"),
                }
            ))
        );
    }

    #[test]
    fn identical_pairs_dedup_into_one_spec() {
        let params = base_params();
        let colloscope = Colloscope::default();
        let plan = build_generation_plan(&params, &colloscope, &request(&[(1, 1), (1, 2)], &[]))
            .expect("well-formed request");

        assert_eq!(plan.specs.len(), 1);
        let (spec, covered) = &plan.specs[0];
        assert_eq!(*spec.students(), set(&[1, 2, 3, 4]));
        assert_eq!(*spec.students_per_group(), range(2, 3));
        assert_eq!(
            *covered,
            BTreeSet::from([(period_id(1), subject_id(1)), (period_id(1), subject_id(2)),])
        );
        assert!(plan.skipped.is_empty());
    }

    #[test]
    fn different_ranges_stay_separate() {
        let params = base_params();
        let colloscope = Colloscope::default();
        // Same student set, different students-per-group range.
        let plan = build_generation_plan(&params, &colloscope, &request(&[(1, 1), (1, 3)], &[]))
            .expect("well-formed request");

        assert_eq!(plan.specs.len(), 2);
        assert_eq!(plan.specs[0].0.students(), plan.specs[1].0.students());
        assert_ne!(
            plan.specs[0].0.students_per_group(),
            plan.specs[1].0.students_per_group()
        );
    }

    #[test]
    fn missing_assignment_row_is_skipped() {
        let params = base_params();
        let colloscope = Colloscope::default();
        // Period 2 exists but carries no assignment row at all.
        let plan = build_generation_plan(&params, &colloscope, &request(&[(2, 1)], &[]))
            .expect("well-formed request");

        assert!(plan.specs.is_empty());
        assert_eq!(
            plan.skipped,
            BTreeSet::from([(period_id(2), subject_id(1))])
        );
    }

    #[test]
    fn unknown_period_errors() {
        let params = base_params();
        let colloscope = Colloscope::default();
        assert_eq!(
            build_generation_plan(&params, &colloscope, &request(&[(9, 1)], &[])),
            Err(GenerationPlanError::UnknownPeriod(period_id(9)))
        );
    }

    #[test]
    fn unknown_subject_errors() {
        let params = base_params();
        let colloscope = Colloscope::default();
        assert_eq!(
            build_generation_plan(&params, &colloscope, &request(&[(1, 9)], &[])),
            Err(GenerationPlanError::UnknownSubject(subject_id(9)))
        );
    }

    #[test]
    fn no_interrogations_errors() {
        let params = base_params();
        let colloscope = Colloscope::default();
        assert_eq!(
            build_generation_plan(&params, &colloscope, &request(&[(1, 4)], &[])),
            Err(GenerationPlanError::SubjectWithoutInterrogations(
                subject_id(4)
            ))
        );
    }

    #[test]
    fn kept_list_validation_errors() {
        let mut params = base_params();
        let mut colloscope = Colloscope::default();
        assert_eq!(
            build_generation_plan(&params, &colloscope, &request(&[], &[7])),
            Err(GenerationPlanError::UnknownKeptList(group_list_id(7)))
        );

        // A list with no entry in `colloscope.group_lists` is empty.
        params
            .group_lists
            .group_list_map
            .insert(group_list_id(7), GroupList::default());
        assert_eq!(
            build_generation_plan(&params, &colloscope, &request(&[], &[7])),
            Err(GenerationPlanError::KeptListEmpty(group_list_id(7)))
        );

        // A list with an explicit empty map in `colloscope.group_lists` is also empty.
        colloscope.set_group_list(group_list_id(7), BTreeMap::new());
        assert_eq!(
            build_generation_plan(&params, &colloscope, &request(&[], &[7])),
            Err(GenerationPlanError::KeptListEmpty(group_list_id(7)))
        );
    }

    #[test]
    fn kept_lists_carry_their_groups_and_use_counts() {
        let mut params = base_params();
        let mut colloscope = Colloscope::default();
        let (gl7, pl7) = group_list_with_placements(&[&[1, 2], &[3, 4]]);
        let (gl8, pl8) = group_list_with_placements(&[&[1, 3], &[2, 4]]);
        params
            .group_lists
            .group_list_map
            .insert(group_list_id(7), gl7);
        colloscope.set_group_list(group_list_id(7), pl7);
        params
            .group_lists
            .group_list_map
            .insert(group_list_id(8), gl8);
        colloscope.set_group_list(group_list_id(8), pl8);
        // List 7 serves two pairs; list 8 is stored but associated to none.
        params
            .group_lists
            .subjects_associations
            .insert((period_id(1), subject_id(1)), group_list_id(7));
        params
            .group_lists
            .subjects_associations
            .insert((period_id(1), subject_id(2)), group_list_id(7));

        let plan = build_generation_plan(&params, &colloscope, &request(&[(1, 1)], &[7, 8]))
            .expect("well-formed request");

        // Ascending id order, actual groups, honest use counts.
        assert_eq!(
            plan.kept_lists,
            vec![
                KeptList {
                    groups: vec![set(&[1, 2]), set(&[3, 4])],
                    use_count: 2,
                },
                KeptList {
                    groups: vec![set(&[1, 3]), set(&[2, 4])],
                    use_count: 0,
                },
            ]
        );
    }

    #[test]
    fn kept_list_with_empty_groups_and_unregistered_students() {
        let mut params = base_params();
        let mut colloscope = Colloscope::default();
        // Group 0 is empty, group 1 mixes registered student 1 with unregistered
        // student 99, and group 2 is a singleton.
        let (gl7, pl7) = group_list_with_placements(&[&[], &[1, 99], &[2]]);
        params
            .group_lists
            .group_list_map
            .insert(group_list_id(7), gl7);
        colloscope.set_group_list(group_list_id(7), pl7);
        params
            .group_lists
            .subjects_associations
            .insert((period_id(1), subject_id(1)), group_list_id(7));

        let plan = build_generation_plan(&params, &colloscope, &request(&[(1, 1)], &[7]))
            .expect("well-formed request");

        assert_eq!(
            plan.kept_lists,
            vec![KeptList {
                groups: vec![set(&[]), set(&[1, 99]), set(&[2])],
                use_count: 1,
            }]
        );
    }

    #[test]
    fn no_kept_lists_means_no_kept_list_descriptions() {
        let params = base_params();
        let colloscope = Colloscope::default();
        let plan = build_generation_plan(&params, &colloscope, &request(&[(1, 1)], &[]))
            .expect("well-formed request");
        assert!(plan.kept_lists.is_empty());
    }

    #[test]
    fn default_request_rebuilds_every_eligible_unassociated_pair() {
        let params = base_params();
        let colloscope = Colloscope::default();
        let request = default_generation_request(&params, &colloscope);

        // Both periods, every subject that has interrogations and excludes
        // neither of them: subject 4 has none, so it never appears.
        //
        // Two pins that mirror the dialog rather than the planner. Subject 5
        // is in, although its sizes cannot split the four students assigned
        // to it: the default does not gate on feasibility, `Valider` and
        // `build_generation_plan` do. And period 2 carries no assignment row
        // at all, yet its pairs are defaulted on the same way — the plan
        // reports them as `skipped`, which is not an error.
        assert_eq!(
            request.rebuild,
            BTreeSet::from([
                (period_id(1), subject_id(1)),
                (period_id(1), subject_id(2)),
                (period_id(1), subject_id(3)),
                (period_id(1), subject_id(5)),
                (period_id(2), subject_id(1)),
                (period_id(2), subject_id(2)),
                (period_id(2), subject_id(3)),
                (period_id(2), subject_id(5)),
            ])
        );
        assert!(request.kept_lists.is_empty());
    }

    #[test]
    fn default_request_leaves_out_pairs_that_already_have_a_list() {
        let mut params = base_params();
        let mut colloscope = Colloscope::default();
        let (gl7, pl7) = group_list_with_placements(&[&[1, 2], &[3, 4]]);
        params
            .group_lists
            .group_list_map
            .insert(group_list_id(7), gl7);
        colloscope.set_group_list(group_list_id(7), pl7);
        params
            .group_lists
            .subjects_associations
            .insert((period_id(1), subject_id(1)), group_list_id(7));

        let request = default_generation_request(&params, &colloscope);

        assert!(!request.rebuild.contains(&(period_id(1), subject_id(1))));
        // The association is per pair: the same subject on the other period
        // still has no list, so it keeps its default.
        assert!(request.rebuild.contains(&(period_id(2), subject_id(1))));
    }

    #[test]
    fn default_request_ignores_periods_a_subject_excludes() {
        let mut params = base_params();
        let colloscope = Colloscope::default();
        let mut subject = subject_with_range(2, 3);
        subject.excluded_periods = BTreeSet::from([period_id(2)]);
        params.subjects.ordered_subject_list = vec![(subject_id(1), subject)]
            .try_into()
            .expect("distinct subject ids");

        let request = default_generation_request(&params, &colloscope);

        assert_eq!(
            request.rebuild,
            BTreeSet::from([(period_id(1), subject_id(1))])
        );
    }

    #[test]
    fn default_request_keeps_non_empty_lists_only() {
        let mut params = base_params();
        let mut colloscope = Colloscope::default();
        let (gl7, pl7) = group_list_with_placements(&[&[1, 2], &[3, 4]]);
        params
            .group_lists
            .group_list_map
            .insert(group_list_id(7), gl7);
        colloscope.set_group_list(group_list_id(7), pl7);
        // A list absent from `colloscope.group_lists` is empty, and is no anchor.
        params
            .group_lists
            .group_list_map
            .insert(group_list_id(8), GroupList::default());
        // A list with an empty placement map in `colloscope.group_lists` is also no anchor.
        params
            .group_lists
            .group_list_map
            .insert(group_list_id(9), GroupList::default());
        colloscope.set_group_list(group_list_id(9), BTreeMap::new());

        let request = default_generation_request(&params, &colloscope);

        assert_eq!(request.kept_lists, BTreeSet::from([group_list_id(7)]));
    }
}
