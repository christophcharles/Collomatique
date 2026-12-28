//! Compact declarative Intermediate Representation (IR) for constraint and
//! optimization models in Collomatique.

pub mod arena;
pub mod builder;
pub mod dep_graph;
pub mod desc;
pub mod errors;
pub mod eval;
pub mod ilp;
pub mod model;
pub mod polarity;
pub mod specialize;
pub mod transform;
pub mod types;

pub use collomatique_ilp::UsableData;
pub use collomatique_ilp_modeler::{DescribeVar, MinimalBlame, ViolationImplication};

pub use arena::LinExprBuilder;
pub use builder::{ExtraCtx, IrBuilder};
pub use dep_graph::DependencyGraph;
pub use desc::{IrModelDesc, IrModelDescMaps};
pub use errors::{
    BaseVarError, BuildError, DescError, DuplicateExtra, EvalError, IlpLoweringError,
    InvalidObjectiveWeight, ObjectifyError, SpecializeError,
};
pub use eval::{CompiledEvaluator, EvalScratch};
pub use ilp::{
    IlpColumnMap, IlpConstraintSource, IlpVar, lower_to_ilp_problem,
    lower_to_ilp_problem_with_desc, lower_to_modeler_model, lower_to_modeler_model_with_log,
};
pub use model::IrModel;
pub use polarity::{Polarity, analyze_polarities, constraint_reachable_extras};
pub use transform::ConstraintAction;
pub use types::{
    BaseVarId, BoolLit, Bounds, BuildMode, CmpOp, ConstraintExpr, ConstraintId, ExtraDef, ExtraId,
    IrStats, LinExprRef, LinPred, NodeId, NodeRef, ObjectiveTerm, ObjectiveWeight, SliceRef,
    VarKind,
};

#[cfg(test)]
mod eval_tests;
#[cfg(test)]
mod ilp_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod transform_tests;
