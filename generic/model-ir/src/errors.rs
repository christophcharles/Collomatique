//! Error types for building, specializing, and evaluating IR models.

use collomatique_ilp::UsableData;
use thiserror::Error;

use crate::types::{BaseVarId, Bounds, ConstraintId, NodeRef};

/// Error returned when declaring a base variable.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BaseVarError<B: UsableData> {
    #[error("base variable `{0:?}` declared more than once")]
    DuplicateBaseVar(B),
    #[error("invalid bounds [{min}, {max}] for base variable `{var:?}`")]
    InvalidBounds { var: B, min: i64, max: i64 },
}

/// Error returned when defining an extra more than once.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("extra `{0:?}` defined more than once")]
pub struct DuplicateExtra<E: UsableData>(pub E);

/// Error returned when constructing an [`crate::ObjectiveWeight`] with denominator `0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("objective weight denominator must be non-zero")]
pub struct InvalidObjectiveWeight;

/// Error returned by [`crate::IrBuilder::build`] or [`crate::IrBuilder::build_with_resolver`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BuildError<B: UsableData, E: UsableData, Err = std::convert::Infallible> {
    #[error("extra `{0:?}` was referenced but never defined")]
    UndeclaredExtra(E),
    #[error("resolver failed for extra `{extra:?}`: {source:?}")]
    ExtraResolverError { extra: E, source: Err },
    #[error("cyclic extra dependency: {cycle:?}")]
    CyclicExtra { cycle: Vec<E> },
    #[error("non-boolean node `{node:?}` used as a boolean literal")]
    NonBooleanLiteral { node: NodeRef<B, E> },
    #[error("empty integer aggregate for extra `{extra:?}`")]
    EmptyIntAggregate { extra: E },
    #[error("objective term at index {index} has invalid weight (denominator 0)")]
    InvalidObjectiveWeight { index: usize },
    #[error("arithmetic overflow while building linear expressions")]
    ArithmeticOverflow,
    #[error("propagated bounds overflow i64 for extra `{extra:?}`")]
    BoundOverflow { extra: E },
}

/// Error returned by [`crate::IrModel::specialize`] or [`crate::IrModel::specialize_by_name`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SpecializeError<B: UsableData> {
    #[error("invalid base variable id `{0:?}`")]
    InvalidBaseVarId(BaseVarId),
    #[error("unknown base variable `{0:?}`")]
    UnknownBaseVar(B),
    #[error(
        "value {value} is out of bounds [{}, {}] for base variable `{var:?}`",
        bounds.min,
        bounds.max
    )]
    ValueOutOfBounds { var: B, value: i64, bounds: Bounds },
    #[error("conflicting pin values ({first} vs {second}) for base variable `{var:?}`")]
    ConflictingPin { var: B, first: i64, second: i64 },
    #[error("arithmetic overflow during specialization")]
    ArithmeticOverflow,
}

/// Error returned when evaluating a [`crate::CompiledEvaluator`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum EvalError {
    #[error("expected {expected} base variable values, got {got}")]
    WrongBaseVarCount { expected: usize, got: usize },
    #[error(
        "value {value} is out of bounds [{}, {}] for base variable {var:?}",
        bounds.min,
        bounds.max
    )]
    ValueOutOfBounds {
        var: BaseVarId,
        value: i64,
        bounds: Bounds,
    },
    #[error("invalid constraint id {0:?}")]
    InvalidConstraintId(ConstraintId),
}

/// Error returned when lowering an [`crate::IrModel`] to an ILP problem or model.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IlpLoweringError {
    #[error("integer value {value} exceeds exact f64 integer range (±2^53)")]
    IntegerPrecisionOverflow { value: i128 },
    #[error("arithmetic overflow while computing ILP linearization bounds")]
    ArithmeticOverflow,
    #[error("non-finite floating-point value in objective")]
    NonFiniteObjective,
}
