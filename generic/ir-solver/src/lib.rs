//! Incremental epoch-based heuristic solver operating directly on
//! [`collomatique_model_ir::IrModel`].
//!
//! Pure Rust, zero C/FFI dependencies, WASM-compatible.

pub mod clock;
pub mod compile;
pub mod lns;
pub mod objective;
pub mod pareto;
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
pub use pareto::{
    DEFAULT_PARETO_CURATED_SOLUTIONS, DEFAULT_PARETO_EMIT_INTERVAL_MS, DEFAULT_PARETO_FRONT_SIZE,
    DEFAULT_PARETO_MAX_COMPROMISE_DEGRADATION_RATIO, MAX_PARETO_CURATED_SOLUTIONS,
    MAX_PARETO_FRONT_SIZE, ParetoArchive, ParetoConfig, ParetoPlan, ParetoRole, ParetoSolution,
    is_pareto_active,
};
#[cfg(not(target_arch = "wasm32"))]
pub use portfolio::{
    CooperativeHub, run_cooperative_portfolio, run_cooperative_portfolio_with_pareto,
};
pub use search::HeuristicSolver;
pub use types::{
    BaseVarVisualState, CancelToken, CooperativeError, DEFAULT_AUTO_MAX_THREADS, Epoch, EpochPlan,
    ExactProof, HeuristicConfig, IncumbentSolution, IncumbentSource, IrSolverEvent, SolveError,
    SolveOutcome, SolveStatus, SolverPhase, SolverStats, VisualSnapshot, resolve_portfolio_threads,
};
