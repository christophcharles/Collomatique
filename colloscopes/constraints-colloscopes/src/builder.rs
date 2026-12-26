use std::collections::{BTreeMap, BTreeSet};

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::ids::{GroupListId, StudentId};

pub fn fixed_all_group_lists(
    params: &Parameters,
    colloscope: &Colloscope,
) -> BTreeMap<GroupListId, BTreeMap<StudentId, u32>> {
    params
        .group_lists
        .group_list_map
        .keys()
        .map(|gl_id| {
            (
                gl_id,
                colloscope.group_list(gl_id).cloned().unwrap_or_default(),
            )
        })
        .collect()
}

pub fn fixed_group_lists_subset(
    params: &Parameters,
    colloscope: &Colloscope,
    fixed_ids: &BTreeSet<GroupListId>,
) -> BTreeMap<GroupListId, BTreeMap<StudentId, u32>> {
    params
        .group_lists
        .group_list_map
        .keys()
        .filter(|gl_id| fixed_ids.contains(gl_id))
        .map(|gl_id| {
            (
                gl_id,
                colloscope.group_list(gl_id).cloned().unwrap_or_default(),
            )
        })
        .collect()
}
