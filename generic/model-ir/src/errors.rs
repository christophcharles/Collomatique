//! Error types for building, specializing, and evaluating IR models.

use collomatique_ilp::UsableData;
use thiserror::Error;

use crate::types::{BaseVarId, Bounds, ConstraintId, ExtraId, NodeId, NodeRef};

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

/// Error returned when constructing an invalid [`crate::ObjectiveWeight`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("invalid objective weight")]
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
    #[error("expected {expected} objective axes, got {got}")]
    WrongAxisCount { expected: usize, got: usize },
    #[error("axis map was compiled for {expected} objectives, but evaluator has {got}")]
    AxisMapObjectiveMismatch { expected: usize, got: usize },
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

/// Error returned by [`crate::IrModel::objectify`] or [`crate::IrModel::filter_and_objectify`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ObjectifyError<E: UsableData> {
    #[error("invalid objective weight (denominator 0 or negative) for constraint {constraint:?}")]
    InvalidObjectiveWeight { constraint: ConstraintId },
    #[error("duplicate extra name `{0:?}` produced during objectification")]
    DuplicateExtra(E),
    #[error("arithmetic overflow while objectifying constraint {constraint:?}")]
    ArithmeticOverflow { constraint: ConstraintId },
    #[error("propagated bounds overflow i64 for objectified penalty extra `{extra:?}`")]
    BoundOverflow { extra: E },
}

/// Error returned by [`crate::IrModelDesc::to_model`] when deserialized IR data violates
/// an [`crate::IrModel`] invariant.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DescError {
    #[error("extra_defs length ({defs}) does not match extra_bounds length ({bounds})")]
    ExtraBoundsLenMismatch { defs: usize, bounds: usize },
    #[error("invalid bounds [{min}, {max}] for base variable {index}")]
    InvalidBaseBounds { index: usize, min: i64, max: i64 },
    #[error("arena slice out of bounds: {kind} offset={offset} len={len} exceeds {arena_len}")]
    SliceOutOfBounds {
        kind: &'static str,
        offset: u32,
        len: u32,
        arena_len: usize,
    },
    #[error("invalid base variable id {id:?}")]
    InvalidBaseVarId { id: BaseVarId },
    #[error("invalid or non-topological extra id {id:?} (limit {limit})")]
    InvalidExtraId { id: ExtraId, limit: usize },
    #[error("non-canonical linear terms slice (unsorted, duplicate, or zero coefficient)")]
    NonCanonicalLinTerms,
    #[error("empty integer aggregate for extra {index}")]
    EmptyIntAggregate { index: usize },
    #[error("non-boolean node {node:?} used as boolean literal")]
    NonBooleanLiteral { node: NodeId },
    #[error(
        "propagated bounds mismatch for extra {index}: declared {declared:?}, expected {expected:?}"
    )]
    ExtraBoundsMismatch {
        index: usize,
        declared: Bounds,
        expected: Bounds,
    },
    #[error("objective term at index {index} has invalid weight (denominator 0)")]
    InvalidObjectiveWeight { index: usize },
    #[error("arithmetic or bound overflow while validating IR model description")]
    ArithmeticOverflow,
}
