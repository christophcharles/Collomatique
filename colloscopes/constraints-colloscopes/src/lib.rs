mod balancing;
mod builder;
pub mod config;
pub mod convert;
pub mod evaluator;
mod extras;
mod group_list_checker;
mod groups;
mod helpers;
pub mod ids;
mod incremental;
pub mod ir_builder;
mod misc;
mod pairings;
mod periodicity;
mod schedule_structure;
pub mod tools;
mod types;
pub mod vars;
mod weights;

pub use builder::{
    build_model, build_model_with_log, fixed_all_group_lists, fixed_group_lists_subset,
};
pub use config::{
    ConfiguredConstraintDesc, ConfiguredExtra, GroupListRecompute, GroupListSolveData,
    PeriodSolveData, SolveConfig,
};
pub use evaluator::{
    ColloscopeEvalScratch, ColloscopeEvaluator, constraint_desc_to_group_list_violation,
};
pub use group_list_checker::{
    GroupListViolation, check_group_list, check_group_lists, merge_minimal_blame,
};
pub use incremental::build_incremental_epochs;
pub use ir_builder::{
    ColloscopeIrModel, ObjectiveTag, build_group_lists_ir, build_ir, group_list_pins,
    specialize_for_fixed_group_lists,
};
pub use types::{
    ConstraintDesc, ExtraVarName, InfeasibleConstraint, PreferenceConstraint,
    ProgressiveConstraint, QualityConstraint, SEVERITY_LEVEL_COUNT, SeverityLevel,
    StructuralConstraint,
};

pub use collomatique_ilp_modeler::{
    ConstraintSource, FeasibleSolution, InternalVar, MinimalBlame, Model, ModelStats, Solution,
    SolutionFromDataError, ViolationImplication,
};
pub use collomatique_model_ir::{
    BuildMode, CompiledEvaluator, EvalScratch, IrModel, lower_to_ilp_problem,
    lower_to_modeler_model, lower_to_modeler_model_with_log,
};
pub use vars::Var;

pub type ColloscopeModel = Model<Var, ExtraVarName, ConstraintDesc>;
/// The model produced by [`SolveConfig::build_model`]: the base [`ColloscopeModel`]'s
/// variable/constraint spaces extended with the configuration wrappers
/// ([`ConfiguredExtra`] penalty variables and [`ConfiguredConstraintDesc`] pin/anchor
/// descriptions).
///
/// [`SolveConfig::build_model`]: config::SolveConfig::build_model
pub type ConfiguredColloscopeModel = Model<Var, ConfiguredExtra, ConfiguredConstraintDesc>;
pub type ProblemConstraintSource = ConstraintSource<ExtraVarName, ConstraintDesc>;
pub type ProblemInternalVar = InternalVar<Var, ExtraVarName>;
pub type IlpInnerProblem = collomatique_ilp::Problem<ProblemInternalVar, ProblemConstraintSource>;
