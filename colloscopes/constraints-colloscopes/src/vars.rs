use crate::ids::{GlobalWeek, GroupNum};
use collomatique_state_colloscopes::ids::{GroupListId, SlotId, StudentId};

#[derive(Debug, Clone, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub enum Var {
    GroupInInterrogation {
        slot: SlotId,
        week: GlobalWeek,
        group: GroupNum,
    },
    /// 1 ⟺ `student` sits in group `group` of `group_list`. Binary base variable:
    /// the assignment matrix *is* the base variable, so no channeling extra is needed
    /// to reach it from the constraints.
    ///
    /// The retired integer `StudentGroup` said "at most one group" through its domain
    /// and "no group" through the -1 sentinel; both are now rows of
    /// `ir_builder/groups.rs` (`Σ_g x <= 1` structural, and the blamable `Σ_g x >= 1`),
    /// with the all-zeros row playing the -1 role.
    StudentInGroup {
        group_list: GroupListId,
        student: StudentId,
        group: GroupNum,
    },
}
