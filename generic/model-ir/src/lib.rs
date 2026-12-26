//! Compact declarative Intermediate Representation (IR) for constraint and
//! optimization models in Collomatique.

pub mod arena;
pub mod builder;
pub mod errors;
pub mod eval;
pub mod model;
pub mod specialize;
pub mod types;

pub use collomatique_ilp::UsableData;
pub use collomatique_ilp_modeler::{DescribeVar, MinimalBlame, ViolationImplication};

pub use arena::LinExprBuilder;
pub use builder::{ExtraCtx, IrBuilder};
pub use errors::{
    BaseVarError, BuildError, DuplicateExtra, EvalError, InvalidObjectiveWeight, SpecializeError,
};
pub use eval::{CompiledEvaluator, EvalScratch};
pub use model::IrModel;
pub use types::{
    BaseVarId, BoolLit, Bounds, BuildMode, CmpOp, ConstraintExpr, ConstraintId, ExtraDef, ExtraId,
    IrStats, LinExprRef, LinPred, NodeId, NodeRef, ObjectiveTerm, ObjectiveWeight, SliceRef,
    VarKind,
};

#[cfg(test)]
mod eval_tests;
#[cfg(test)]
mod tests;
