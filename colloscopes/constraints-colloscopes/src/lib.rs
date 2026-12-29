mod builder;
pub mod config;
pub mod convert;
pub mod evaluator;
mod group_list_checker;
pub mod ids;
mod incremental;
pub mod ir_builder;
pub mod ir_solve;
pub mod tools;
mod types;
pub mod vars;

pub use builder::{fixed_all_group_lists, fixed_group_lists_subset};
#[cfg(not(target_arch = "wasm32"))]
pub use collomatique_ir_coop::{
    CooperativeConfig, CooperativeEvent, CooperativeSolveError, DEFAULT_HEURISTIC_AFFINITY,
    DEFAULT_HIGHS_AFFINITY, EngineExe, EngineMode, EngineSlotPlan, ExactBackend, ExactPhase,
    ExactTelemetry, TaskAffinity, allocate_threads_by_affinity, available_cpus,
    resolve_auto_total_slots, resolve_engine_slots, resolve_exact_disable_heuristics,
};
pub use config::{
    ConfiguredConstraintDesc, ConfiguredExtra, ConfiguredObjectiveTag, GroupListRecompute,
    GroupListSolveData, PeriodSolveData, SolveConfig,
};
pub use evaluator::{
    ColloscopeEvalScratch, ColloscopeEvaluator, ConfiguredColloscopeEvaluator,
    constraint_desc_to_group_list_violation,
};
pub use group_list_checker::{GroupListViolation, check_group_list, check_group_lists};
pub use incremental::build_incremental_epochs;
pub use ir_builder::{
    ColloscopeIrModel, ObjectiveTag, build_group_lists_ir, build_ir, group_list_pins,
    specialize_for_fixed_group_lists,
};
pub use ir_solve::{
    build_ir_epoch_plan, decode_ir_solution, solve_configured_ir, solve_configured_ir_portfolio,
    solve_configured_ir_portfolio_with_events, solve_configured_ir_with_events,
};
#[cfg(not(target_arch = "wasm32"))]
pub use ir_solve::{
    solve_configured_ir_cooperative, solve_configured_ir_cooperative_with_events,
    solve_configured_ir_cooperative_with_telemetry,
};
pub use types::{
    ConstraintDesc, ExtraVarName, InfeasibleConstraint, PreferenceConstraint,
    ProgressiveConstraint, QualityConstraint, SEVERITY_LEVEL_COUNT, SeverityLevel,
    StructuralConstraint,
};

pub use collomatique_ilp_modeler::{
    ConstraintSource, FeasibleSolution, InternalVar, MinimalBlame, Model, ModelStats, Solution,
    ViolationImplication,
};
pub use collomatique_model_ir::{
    BuildMode, CompiledEvaluator, EvalScratch, IlpConstraintSource, IlpVar, IrModel, IrStats,
    lower_to_ilp_problem, lower_to_modeler_model, lower_to_modeler_model_with_log,
};
pub use vars::Var;

pub type ColloscopeModel = Model<Var, ExtraVarName, ConstraintDesc>;
/// Configured IR model produced by [`SolveConfig::build_ir`].
pub type ConfiguredIrModel =
    IrModel<Var, ConfiguredExtra, ConfiguredConstraintDesc, ConfiguredObjectiveTag>;
/// The model produced by [`SolveConfig::build_model`]: the base [`ColloscopeModel`]'s
/// variable/constraint spaces extended with the configuration wrappers
/// ([`ConfiguredExtra`] penalty variables and [`ConfiguredConstraintDesc`] pin/anchor
/// descriptions).
///
/// [`SolveConfig::build_model`]: config::SolveConfig::build_model
pub type ConfiguredColloscopeModel = Model<Var, ConfiguredExtra, ConfiguredConstraintDesc>;
