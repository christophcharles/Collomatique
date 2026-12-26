use std::collections::BTreeMap;

use collomatique_constraints_colloscopes::{
    BuildMode, ColloscopeModel, build_ir, lower_to_modeler_model, specialize_for_fixed_group_lists,
};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::ids::{GroupListId, StudentId};

/// Shared helper for legacy `ColloscopeModel` non-regression integration tests
/// (retained until Plan 5 removes `ilp-modeler`).
pub fn build_legacy_model(
    params: &Parameters,
    fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
) -> ColloscopeModel {
    let ir = build_ir(params, BuildMode::Full);
    let specialized = if fixed_group_lists.is_empty() {
        ir
    } else {
        specialize_for_fixed_group_lists(&ir, params, fixed_group_lists)
    };
    lower_to_modeler_model(&specialized)
        .unwrap_or_else(|e| panic!("model build should succeed: {:?}", e))
}
