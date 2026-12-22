//! Regression tests for `build_model` against real `.collomatique` documents.
//!
//! Both fixtures are the same colloscope; they differ only in whether the last
//! period carries its group-list associations. The state layer accepts both (they
//! decode and pass all invariants), so the model builder must handle both too.

use collomatique_constraints_colloscopes::{build_model, fixed_all_group_lists};
use collomatique_storage::deserialize_data;
use std::collections::BTreeMap;

const WITH_ASSOC: &str = include_str!("fixtures/period_with_group_list_association.collomatique");
const WITHOUT_ASSOC: &str =
    include_str!("fixtures/period_without_group_list_association.collomatique");
const EXCLUDED_STUDENT: &str =
    include_str!("fixtures/excluded_student_in_automatic_group_list.collomatique");

#[test]
fn builds_with_group_list_association() {
    let (inner, _caveats) = deserialize_data(WITH_ASSOC).expect("fixture should decode");
    // Every period has a group-list association -> model builds. Passes today.
    let fixed = fixed_all_group_lists(&inner.params, &inner.colloscope);
    let _ = build_model(&inner.params, &fixed);
}

#[test]
fn builds_without_group_list_association() {
    // Regression: the last period has interrogated subjects (e.g. Divination slot 169,
    // cost 50) but no GroupListAssociations. `build_model` must NOT panic.
    let (inner, _caveats) = deserialize_data(WITHOUT_ASSOC).expect("fixture should decode");
    let fixed = fixed_all_group_lists(&inner.params, &inner.colloscope);
    let _ = build_model(&inner.params, &fixed);
}

#[test]
fn builds_with_a_student_excluded_from_the_automatic_group_list() {
    // Regression: legacy fixture decoded with an automatic group list whose
    // `legacy_excluded_students` contained enrolled students. With the unified
    // $S(L)$ model, `build_model` must build cleanly in both free and fixed modes.
    let (inner, _caveats) = deserialize_data(EXCLUDED_STUDENT).expect("fixture should decode");
    let _ = build_model(&inner.params, &BTreeMap::new());
    let fixed = fixed_all_group_lists(&inner.params, &inner.colloscope);
    let _ = build_model(&inner.params, &fixed);
}
