//! Property-based differential equivalence tests for Step 4 of `docs/plans/solver_revamp.md`.
//!
//! Walks random valid documents using `collomatique-testgen-colloscopes` and at every
//! probe point verifies:
//! 1. **Oracle 1**: `ColloscopeEvaluator::check` == legacy `build_model` +
//!    `checker_solution_from_data_with` + `check_group_lists` + `merge_minimal_blame`.
//! 2. **Oracle 2**: `ColloscopeEvaluator::check_group_list*` ==
//!    `group_list_checker::check_group_list*` (both per-list and global, both raw
//!    `GroupListViolation` sets and `MinimalBlame`).
//! 3. **Oracle 3**: `ColloscopeEvaluator` hard incompatibility violations ==
//!    `state-colloscopes::all_incompat_violations` filtered to `IncompatLevel::Hard`.
//! 4. **IR pipeline smoke**: `build_ir(Full)` -> `specialize_for_fixed_group_lists` ->
//!    `lower_to_modeler_model` succeeds cleanly on both fixed and random mixed subsets.

use std::collections::{BTreeSet, HashSet};

use collomatique_constraints_colloscopes::convert::build_complete_config;
use collomatique_constraints_colloscopes::ids::GlobalWeek;
use collomatique_constraints_colloscopes::{
    BuildMode, ColloscopeEvaluator, ConstraintDesc, GroupListViolation, MinimalBlame,
    StructuralConstraint, build_ir, build_model, check_group_list, check_group_lists,
    fixed_all_group_lists, fixed_group_lists_subset, lower_to_modeler_model, merge_minimal_blame,
    specialize_for_fixed_group_lists,
};
use collomatique_ilp::solvers::collo_cbc::ColloCbcSolver;
use collomatique_ilp::solvers::{CallbackSolverModel, ProgressIncumbentInfo, Solver};
use collomatique_state::traits::Manager;
use collomatique_state_colloscopes::ids::{GroupListId, IncompatId, StudentId};
use collomatique_state_colloscopes::{IncompatLevel, InnerData};
use collomatique_testgen_colloscopes::rand::Rng;
use collomatique_testgen_colloscopes::{ChaCha8Rng, generator, harness};

use harness::RunConfig;

const CONFIG: RunConfig = RunConfig {
    seeds: 10,
    ops_per_run: 120,
    invalid_fraction: 0.0,
};

const PROBE_STRIDE: usize = 8;

fn check_state_equivalence(rng: &mut ChaCha8Rng, inner: &InnerData) {
    let params = &inner.params;
    let colloscope = &inner.colloscope;

    let evaluator = ColloscopeEvaluator::new(params);
    let mut scratch = evaluator.new_scratch();

    // --- Oracle 1: ColloscopeEvaluator::check vs legacy ILP checker + check_group_lists ---
    let eval_blame: HashSet<ConstraintDesc> = evaluator
        .check_with_scratch(colloscope, &mut scratch)
        .iter()
        .cloned()
        .collect();

    let fixed = fixed_all_group_lists(params, colloscope);
    let fixed_ids: BTreeSet<GroupListId> = fixed.keys().copied().collect();
    let old_model = build_model(params, &fixed);
    let config = build_complete_config(params, colloscope, &fixed_ids)
        .expect("valid state colloscope must be compatible with params");
    let solver = ColloCbcSolver::new();
    let sol = old_model
        .checker_solution_from_data_with(&config, |pb| {
            solver
                .build_model(pb)
                .solve_with_callback(|progress| progress.incumbent_info().is_none())
                .config
        })
        .expect("legacy checker reconstruction must succeed");
    let legacy_gl_violations = check_group_lists(params, colloscope);
    let legacy_blame: HashSet<ConstraintDesc> =
        merge_minimal_blame(sol.minimal_blame(), legacy_gl_violations.clone())
            .iter()
            .cloned()
            .collect();

    assert_eq!(
        eval_blame,
        legacy_blame,
        "Oracle 1 mismatch!\n  only in evaluator: {:?}\n  only in legacy: {:?}",
        eval_blame.difference(&legacy_blame).collect::<Vec<_>>(),
        legacy_blame.difference(&eval_blame).collect::<Vec<_>>(),
    );

    // --- Oracle 2: check_group_lists / check_group_list vs group_list_checker ---
    let eval_gl_all: HashSet<GroupListViolation> = evaluator
        .check_group_lists_violations_with_scratch(colloscope, &mut scratch)
        .into_iter()
        .collect();
    let legacy_gl_all: HashSet<GroupListViolation> = legacy_gl_violations.into_iter().collect();
    assert_eq!(
        eval_gl_all, legacy_gl_all,
        "Oracle 2 check_group_lists_violations mismatch"
    );

    for gl_id in params.group_lists.group_list_map.keys() {
        let eval_one: HashSet<GroupListViolation> = evaluator
            .check_group_list_violations_with_scratch(colloscope, gl_id, &mut scratch)
            .into_iter()
            .collect();
        let legacy_one: HashSet<GroupListViolation> = check_group_list(params, colloscope, gl_id)
            .into_iter()
            .collect();
        assert_eq!(
            eval_one, legacy_one,
            "Oracle 2 check_group_list_violations mismatch for {gl_id:?}"
        );

        let eval_one_blame: HashSet<ConstraintDesc> = evaluator
            .check_group_list_with_scratch(colloscope, gl_id, &mut scratch)
            .iter()
            .cloned()
            .collect();
        let mut legacy_one_mb = MinimalBlame::new();
        for v in &legacy_one {
            legacy_one_mb.push(ConstraintDesc::from(v.clone()));
        }
        let legacy_one_blame: HashSet<ConstraintDesc> = legacy_one_mb.iter().cloned().collect();
        assert_eq!(
            eval_one_blame, legacy_one_blame,
            "Oracle 2 check_group_list MinimalBlame mismatch for {gl_id:?}"
        );
    }

    // --- Oracle 3: Hard incompat violations vs state-colloscopes::all_incompat_violations ---
    let eval_incompats: BTreeSet<(StudentId, IncompatId, GlobalWeek)> = eval_blame
        .iter()
        .filter_map(|desc| match desc {
            ConstraintDesc::Level1(
                StructuralConstraint::IncompatSaturated {
                    student,
                    incompat,
                    week,
                    ..
                }
                | StructuralConstraint::IncompatNonSaturated {
                    student,
                    incompat,
                    week,
                    ..
                },
            ) => Some((*student, *incompat, *week)),
            _ => None,
        })
        .collect();

    let state_incompats: BTreeSet<(StudentId, IncompatId, GlobalWeek)> = colloscope
        .all_incompat_violations(params)
        .into_iter()
        .flat_map(|((_slot_id, week_id), violations)| {
            let gw = GlobalWeek(
                params
                    .weeks
                    .global_week_position(&params.periods, week_id)
                    .expect("week_id valid"),
            );
            violations.into_iter().filter_map(move |v| {
                (v.level == IncompatLevel::Hard).then_some((v.student, v.incompat, gw))
            })
        })
        .collect();

    assert_eq!(
        eval_incompats, state_incompats,
        "Oracle 3 Hard incompat mismatch"
    );

    // --- IR Full build + specialize (random subset of fixed group lists) + lower_to_modeler_model ---
    let subset_ids: BTreeSet<GroupListId> = params
        .group_lists
        .group_list_map
        .keys()
        .filter(|_| rng.random_bool(0.5))
        .collect();
    let subset_fixed = fixed_group_lists_subset(params, colloscope, &subset_ids);
    let ir_full = build_ir(params, BuildMode::Full);
    let ir_spec = specialize_for_fixed_group_lists(&ir_full, params, &subset_fixed);
    let _new_model = lower_to_modeler_model(&ir_spec)
        .expect("IR lowering must succeed on every reachable valid state");
}

#[test]
fn property_ir_equivalence_along_random_walks() {
    harness::for_each_seed(
        "property_ir_equivalence_along_random_walks",
        &CONFIG,
        |rng, log, stats| {
            let (mut state, _) = harness::bootstrap(rng);
            let mut snapshots: Vec<InnerData> = vec![state.get_data().get_inner_data().clone()];

            check_state_equivalence(rng, state.get_data().get_inner_data());

            let mut since_probe = 0usize;
            for _ in 0..CONFIG.ops_per_run {
                let (category, op) = generator::gen_op(
                    rng,
                    state.get_data().get_inner_data(),
                    &snapshots,
                    CONFIG.invalid_fraction,
                );
                log.push(category, &op);

                match state.apply(op, category.to_string()) {
                    Ok(_) => {
                        stats.record(category, true);
                        let inner = state.get_data().get_inner_data();
                        assert_eq!(
                            inner.broken_invariants(),
                            Ok(BTreeSet::new()),
                            "invariants must hold after a successful op",
                        );
                        if snapshots.len() < 8 && rng.random_bool(0.02) {
                            snapshots.push(inner.clone());
                        }
                        since_probe += 1;
                        if since_probe >= PROBE_STRIDE {
                            since_probe = 0;
                            check_state_equivalence(rng, inner);
                        }
                    }
                    Err(_) => {
                        stats.record(category, false);
                    }
                }
            }

            check_state_equivalence(rng, state.get_data().get_inner_data());
        },
    );
}
