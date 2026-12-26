use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use collomatique_model_ir::BuildMode;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::ids::{GroupListId, StudentId};

use crate::ColloscopeModel;
use crate::ir_builder::{build_ir, specialize_for_fixed_group_lists};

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

pub fn build_model(
    params: &Parameters,
    fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
) -> ColloscopeModel {
    build_model_with_log(params, fixed_group_lists, &mut |_: &str| {})
}

pub fn build_model_with_log(
    params: &Parameters,
    fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    log: &mut (dyn FnMut(&str) + Send),
) -> ColloscopeModel {
    let t_total = Instant::now();

    log("[build_model] Building canonical IR...");
    let t = Instant::now();
    let ir = build_ir(params, BuildMode::Full);
    let ir_stats = ir.stats();
    log(&format!(
        "[build_model] Canonical IR built ({:.2?}: {} base vars, {} extras, {} constraints, {} objectives)",
        t.elapsed(),
        ir_stats.num_base_vars,
        ir_stats.num_extras,
        ir_stats.num_constraints,
        ir_stats.num_objectives,
    ));

    let specialized = if fixed_group_lists.is_empty() {
        ir
    } else {
        log(&format!(
            "[build_model] Specializing IR for {} fixed group list(s)...",
            fixed_group_lists.len()
        ));
        let t = Instant::now();
        let spec = specialize_for_fixed_group_lists(&ir, params, fixed_group_lists);
        let spec_stats = spec.stats();
        log(&format!(
            "[build_model] IR specialized ({:.2?}: {} base vars, {} extras, {} constraints, {} objectives)",
            t.elapsed(),
            spec_stats.num_base_vars,
            spec_stats.num_extras,
            spec_stats.num_constraints,
            spec_stats.num_objectives,
        ));
        spec
    };

    log("[build_model] Lowering IR to ILP model...");
    let t = Instant::now();
    let model =
        collomatique_model_ir::lower_to_modeler_model_with_log(&specialized, &mut |line| log(line))
            .unwrap_or_else(|e| panic!("model build should succeed: {:?}", e));
    log(&format!(
        "[build_model] Lowering complete ({:.2?})",
        t.elapsed()
    ));

    log(&format!("[build_model] Total ({:.2?})", t_total.elapsed()));
    model
}
