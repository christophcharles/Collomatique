//! Incremental epoch-based heuristic solver operating directly on
//! [`collomatique_model_ir::IrModel`].
//!
//! Pure Rust, zero C/FFI dependencies, WASM-compatible.

pub mod clock;
pub mod compile;
pub mod lns;
pub mod objective;
#[cfg(not(target_arch = "wasm32"))]
pub mod portfolio;
pub mod propagator;
pub mod rng;
pub mod search;
pub mod trail;
pub mod types;

#[cfg(test)]
mod tests;

pub use lns::{DEFAULT_ELITE_POOL_CAPACITY, MAX_ELITE_POOL_CAPACITY};
#[cfg(not(target_arch = "wasm32"))]
pub use portfolio::{CooperativeHub, run_cooperative_portfolio};
pub use search::HeuristicSolver;
pub use types::{
    BaseVarVisualState, CancelToken, CooperativeError, DEFAULT_AUTO_MAX_THREADS, Epoch, EpochPlan,
    ExactProof, HeuristicConfig, IncumbentSolution, IncumbentSource, IrSolverEvent, SolveError,
    SolveOutcome, SolveStatus, SolverPhase, SolverStats, VisualSnapshot, resolve_portfolio_threads,
};
