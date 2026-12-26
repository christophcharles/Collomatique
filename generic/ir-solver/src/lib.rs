//! Incremental epoch-based heuristic solver operating directly on
//! [`collomatique_model_ir::IrModel`].
//!
//! Pure Rust, zero C/FFI dependencies, WASM-compatible.

pub mod clock;
pub mod compile;
pub mod propagator;
pub mod rng;
pub mod trail;
pub mod types;

pub use types::{
    BaseVarVisualState, CancelToken, Epoch, EpochPlan, HeuristicConfig, IncumbentSolution,
    IrSolverEvent, SolveError, SolveOutcome, SolveStatus, SolverStats, VisualSnapshot,
};
