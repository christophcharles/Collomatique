//! Smoke test: the IR pipeline, direct ILP lowering (full & checker), and configured
//! evaluator must build and run cleanly for every file under the repo-root `examples/`
//! directory.
//!
//! The directory is walked at runtime, so any new `.collomatique` example is covered
//! automatically.

use collomatique_constraints_colloscopes::{
    BuildMode, ConfiguredColloscopeEvaluator, SolveConfig, build_ir, fixed_all_group_lists,
    lower_to_ilp_problem, specialize_for_fixed_group_lists,
};
use collomatique_storage::deserialize_data;
use std::path::PathBuf;

/// The repo-root `examples/` directory, relative to this crate's manifest.
fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

/// Sorted list of every `*.collomatique` file in `examples/`.
fn example_files() -> Vec<PathBuf> {
    let dir = examples_dir();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read examples dir {}: {e}", dir.display()))
        .map(|entry| entry.expect("cannot read dir entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "collomatique"))
        .collect();
    files.sort();
    files
}

#[test]
fn all_examples_build() {
    let files = example_files();
    assert!(
        !files.is_empty(),
        "no *.collomatique files found in {} — did the examples dir move?",
        examples_dir().display()
    );

    for path in files {
        let name = path.display();
        let content =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {name}: {e}"));
        let (inner, _caveats) =
            deserialize_data(&content).unwrap_or_else(|e| panic!("failed to load {name}: {e}"));

        let fixed = fixed_all_group_lists(&inner.params, &inner.colloscope);
        let ir = build_ir(&inner.params, BuildMode::Full);
        let spec = specialize_for_fixed_group_lists(&ir, &inner.params, &fixed);
        lower_to_ilp_problem(&spec)
            .unwrap_or_else(|e| panic!("specialized ILP lowering failed for {name}: {e}"));

        let config = SolveConfig::default();
        let cfg_ir = config
            .build_ir(&inner, &mut |_| {})
            .unwrap_or_else(|e| panic!("SolveConfig::default().build_ir failed for {name}: {e}"));
        let full_pb = lower_to_ilp_problem(&cfg_ir)
            .unwrap_or_else(|e| panic!("full ILP lowering failed for {name}: {e}"));
        let checker_pb = lower_to_ilp_problem(&cfg_ir.without_objectives())
            .unwrap_or_else(|e| panic!("checker ILP lowering failed for {name}: {e}"));
        assert!(
            checker_pb.get_variables().len() <= full_pb.get_variables().len(),
            "checker ILP must not have more variables than full ILP for {name}"
        );

        let cfg_fixed = config.fixed_group_lists(&inner.params, &inner.colloscope);
        let evaluator = ConfiguredColloscopeEvaluator::new(&inner.params, &cfg_ir, &cfg_fixed);
        assert_eq!(evaluator.compiled_evaluator().num_objectives(), 0);
        evaluator
            .validate_compatible(&inner.params, &inner.colloscope, &cfg_fixed)
            .unwrap_or_else(|e| panic!("validate_compatible failed for {name}: {e:?}"));
        let _blame = evaluator.check(&inner.colloscope);
    }
}
