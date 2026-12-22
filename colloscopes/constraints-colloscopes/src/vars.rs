use std::collections::{BTreeMap, BTreeSet};

use crate::ids::{GlobalWeek, GroupNum};
use crate::tools::*;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::ids::{GroupListId, SlotId, StudentId};

static EMPTY_STUDENTS: BTreeSet<StudentId> = BTreeSet::new();

#[derive(Debug, Clone)]
pub struct VarEnv {
    pub params: Parameters,
    pub fixed_group_lists: BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    concerned_students: BTreeMap<GroupListId, BTreeSet<StudentId>>,
}

impl std::ops::Deref for VarEnv {
    type Target = Parameters;
    fn deref(&self) -> &Parameters {
        &self.params
    }
}

impl VarEnv {
    pub fn new(
        params: Parameters,
        fixed_group_lists: BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    ) -> VarEnv {
        let mut concerned_students: BTreeMap<GroupListId, BTreeSet<StudentId>> = BTreeMap::new();
        for ((period_id, subject_id), &gl_id) in params.group_lists.subjects_associations.iter() {
            if let Some(students) = params.assignments.students(period_id, subject_id) {
                concerned_students
                    .entry(gl_id)
                    .or_default()
                    .extend(students.iter().copied());
            }
        }
        VarEnv {
            params,
            fixed_group_lists,
            concerned_students,
        }
    }

    pub fn is_group_list_fixed(&self, gl_id: GroupListId) -> bool {
        self.fixed_group_lists.contains_key(&gl_id)
    }

    pub fn concerned_students(&self, gl_id: GroupListId) -> &BTreeSet<StudentId> {
        self.concerned_students
            .get(&gl_id)
            .unwrap_or(&EMPTY_STUDENTS)
    }

    pub fn is_student_concerned(&self, gl_id: GroupListId, student: StudentId) -> bool {
        self.concerned_students(gl_id).contains(&student)
    }

    pub fn fixed_student_group(&self, gl_id: GroupListId, student: StudentId) -> Option<usize> {
        if !self.is_student_concerned(gl_id, student) {
            return None;
        }
        self.fixed_group_lists
            .get(&gl_id)
            .and_then(|placements| placements.get(&student).map(|&g| g as usize))
    }

    pub fn fixed_group_has_students(&self, gl_id: GroupListId, group_index: usize) -> bool {
        let concerned = self.concerned_students(gl_id);
        self.fixed_group_lists
            .get(&gl_id)
            .is_some_and(|placements| {
                placements
                    .iter()
                    .any(|(student, &g)| g as usize == group_index && concerned.contains(student))
            })
    }

    pub fn fixed_group_has_enrolled(
        &self,
        gl_id: GroupListId,
        group_index: usize,
        enrolled: Option<&BTreeSet<StudentId>>,
    ) -> bool {
        let Some(enrolled) = enrolled else {
            return false;
        };
        let concerned = self.concerned_students(gl_id);
        self.fixed_group_lists
            .get(&gl_id)
            .is_some_and(|placements| {
                placements.iter().any(|(student, &g)| {
                    g as usize == group_index
                        && enrolled.contains(student)
                        && concerned.contains(student)
                })
            })
    }
}

#[derive(
    Debug, Clone, Hash, PartialEq, Eq, PartialOrd, Ord, collomatique_ilp_modeler::DescribeVar,
)]
#[env(VarEnv)]
pub enum Var {
    #[defer_fix(Self::fix_group_in_interrogation(env, slot, week, group))]
    GroupInInterrogation {
        #[range(Self::compute_slot_range(env))]
        slot: SlotId,
        #[range(Self::compute_week_range(env, slot))]
        week: GlobalWeek,
        #[range(Self::compute_group_range(env, slot, week))]
        group: GroupNum,
    },
    /// 1 ⟺ `student` sits in group `group` of `group_list`. Binary (the
    /// derive default): the assignment matrix *is* the base variable, so no
    /// channeling extra is needed to reach it from the constraints.
    ///
    /// The retired integer `StudentGroup` said "at most one group" through
    /// its domain and "no group" through the -1 sentinel; both are now rows
    /// of `groups/students_have_groups.rs` (`Σ_g x <= 1` structural, and the
    /// blamable `Σ_g x >= 1`), with the all-zeros row playing the -1 role.
    #[defer_fix(Self::fix_student_in_group(env, student, group_list, group))]
    StudentInGroup {
        #[range(Self::compute_group_list_range(env))]
        group_list: GroupListId,
        #[range(Self::compute_student_range(env, group_list))]
        student: StudentId,
        #[range(Self::compute_group_range_for_list(env, group_list))]
        group: GroupNum,
    },
}

impl Var {
    pub fn compute_slot_range(env: &VarEnv) -> Vec<SlotId> {
        env.slots.all_slots().map(|(id, _)| *id).collect()
    }

    pub fn enumerate_weeks_for_slot(env: &VarEnv, slot: &SlotId) -> Vec<GlobalWeek> {
        crate::tools::enumerate_weeks_for_slot_id(env, *slot)
            .into_iter()
            .map(GlobalWeek)
            .collect()
    }

    pub fn compute_week_range(env: &VarEnv, slot: &SlotId) -> Vec<GlobalWeek> {
        Self::enumerate_weeks_for_slot(env, slot)
    }

    pub fn compute_group_range(env: &VarEnv, slot: &SlotId, week: &GlobalWeek) -> Vec<GroupNum> {
        let default = vec![];
        let subject_id = match env.slots.find_slot_subject_and_position(*slot) {
            Some((subject_id, _pos)) => subject_id,
            None => return default,
        };
        let period_id = match week_to_period_id(env, week.0) {
            Some((id, _)) => id,
            None => return default,
        };
        let group_list_id = match env
            .group_lists
            .subjects_associations
            .get(&(period_id, subject_id))
        {
            Some(id) => id,
            None => return default,
        };
        if !env.group_lists.group_list_map.contains(group_list_id) {
            return default;
        }
        GroupNum::enumerate(env, *group_list_id).collect()
    }

    pub fn compute_group_list_range(env: &VarEnv) -> Vec<GroupListId> {
        env.group_lists
            .group_list_map
            .keys()
            .filter(|gl_id| !env.is_group_list_fixed(*gl_id))
            .collect()
    }

    pub fn compute_student_ids(env: &VarEnv, group_list: &GroupListId) -> Vec<StudentId> {
        if !env.group_lists.group_list_map.contains(group_list)
            || env.is_group_list_fixed(*group_list)
        {
            return Vec::new();
        }
        env.concerned_students(*group_list)
            .iter()
            .copied()
            .collect()
    }

    pub fn compute_student_range(env: &VarEnv, group_list: &GroupListId) -> Vec<StudentId> {
        Self::compute_student_ids(env, group_list)
    }

    /// Defensive against a stale `group_list` too — `GroupNum::enumerate`
    /// yields nothing for a list absent from the map.
    pub fn compute_group_range_for_list(env: &VarEnv, group_list: &GroupListId) -> Vec<GroupNum> {
        GroupNum::enumerate(env, *group_list).collect()
    }

    fn fix_student_in_group(
        env: &VarEnv,
        student: &StudentId,
        group_list: &GroupListId,
        group: &GroupNum,
    ) -> Option<f64> {
        if !env.group_lists.group_list_map.contains(group_list) {
            return Some(0.0);
        }

        // Stale group coordinate: an out-of-range index, or an embedded shape
        // (`last_group`, `group_list`) that no longer matches the live list —
        // `GroupNum` equality covers all of it.
        if GroupNum::new(env, *group_list, group.index()).as_ref() != Some(group) {
            return Some(0.0);
        }

        if !env.is_student_concerned(*group_list, *student) {
            return Some(0.0);
        }

        if !env.is_group_list_fixed(*group_list) {
            // Free list: the variable is free.
            return None;
        }

        match env.fixed_student_group(*group_list, *student) {
            Some(num) if num == group.index() => Some(1.0),
            _ => Some(0.0),
        }
    }

    fn fix_group_in_interrogation(
        env: &VarEnv,
        slot: &SlotId,
        week: &GlobalWeek,
        group: &GroupNum,
    ) -> Option<f64> {
        if env.slots.find_slot(*slot).is_none() {
            return Some(0.0);
        };

        let weeks = Self::enumerate_weeks_for_slot(env, slot);
        if !weeks.contains(week) {
            return Some(0.0);
        }

        let groups = Self::compute_group_range(env, slot, week);
        if !groups.contains(group) {
            return Some(0.0);
        }

        None
    }
}
