//! Regression tests for IR building and direct ILP lowering against real `.collomatique` documents.
//!
//! Both fixtures are the same colloscope; they differ only in whether the last
//! period carries its group-list associations. The state layer accepts both (they
//! decode and pass all invariants), so the IR builder and ILP lowerer must handle both too.

use collomatique_constraints_colloscopes::{
    BuildMode, SolveConfig, build_ir, fixed_all_group_lists, lower_to_ilp_problem,
    specialize_for_fixed_group_lists,
};
use collomatique_storage::deserialize_data;

const WITH_ASSOC: &str = include_str!("fixtures/period_with_group_list_association.collomatique");
const WITHOUT_ASSOC: &str =
    include_str!("fixtures/period_without_group_list_association.collomatique");
const EXCLUDED_STUDENT: &str =
    include_str!("fixtures/excluded_student_in_automatic_group_list.collomatique");

#[test]
fn builds_with_group_list_association() {
    let (inner, _caveats) = deserialize_data(WITH_ASSOC).expect("fixture should decode");
    // Every period has a group-list association -> IR and ILP build cleanly.
    let fixed = fixed_all_group_lists(&inner.params, &inner.colloscope);
    let ir = build_ir(&inner.params, BuildMode::Full);
    let spec = specialize_for_fixed_group_lists(&ir, &inner.params, &fixed);
    lower_to_ilp_problem(&spec).expect("specialized direct ILP lowering should succeed");

    let cfg_ir = SolveConfig::default()
        .build_ir(&inner, &mut |_| {})
        .expect("SolveConfig::default().build_ir should succeed");
    lower_to_ilp_problem(&cfg_ir).expect("configured direct ILP lowering should succeed");
}

#[test]
fn builds_without_group_list_association() {
    // Regression: the last period has interrogated subjects (e.g. Divination slot 169,
    // cost 50) but no GroupListAssociations. Building IR and lowering to ILP must NOT panic.
    let (inner, _caveats) = deserialize_data(WITHOUT_ASSOC).expect("fixture should decode");
    let fixed = fixed_all_group_lists(&inner.params, &inner.colloscope);
    let ir = build_ir(&inner.params, BuildMode::Full);
    let spec = specialize_for_fixed_group_lists(&ir, &inner.params, &fixed);
    lower_to_ilp_problem(&spec).expect("specialized direct ILP lowering should succeed");

    let cfg_ir = SolveConfig::default()
        .build_ir(&inner, &mut |_| {})
        .expect("SolveConfig::default().build_ir should succeed");
    lower_to_ilp_problem(&cfg_ir).expect("configured direct ILP lowering should succeed");
}

#[test]
fn builds_with_a_student_excluded_from_the_automatic_group_list() {
    // Regression: legacy fixture decoded with an automatic group list whose
    // `excluded_students` contained enrolled students. With the unified
    // $S(L)$ model, IR building and ILP lowering must succeed in both free and fixed modes.
    let (inner, _caveats) = deserialize_data(EXCLUDED_STUDENT).expect("fixture should decode");
    let ir = build_ir(&inner.params, BuildMode::Full);
    lower_to_ilp_problem(&ir).expect("free direct ILP lowering should succeed");

    let fixed = fixed_all_group_lists(&inner.params, &inner.colloscope);
    let spec = specialize_for_fixed_group_lists(&ir, &inner.params, &fixed);
    lower_to_ilp_problem(&spec).expect("specialized direct ILP lowering should succeed");

    let cfg_ir = SolveConfig::default()
        .build_ir(&inner, &mut |_| {})
        .expect("SolveConfig::default().build_ir should succeed");
    lower_to_ilp_problem(&cfg_ir).expect("configured direct ILP lowering should succeed");
}
