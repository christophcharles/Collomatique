//! Error types for the native cooperative IR + exact-solver orchestrator.

use collomatique_ir_solver::SolveError;
use collomatique_model_ir::IlpLoweringError;
use collomatique_subprocesses::WorkerSpawnError;

/// Error returned by cooperative solving over an [`collomatique_model_ir::IrModel`].
#[derive(Debug, thiserror::Error)]
pub enum CooperativeSolveError {
    /// Error originating from IR heuristic compilation, validation, or evaluation.
    #[error(transparent)]
    Solve(#[from] SolveError),
    /// Error originating from lowering the [`collomatique_model_ir::IrModel`] to an ILP problem.
    #[error(transparent)]
    IlpLowering(#[from] IlpLoweringError),
    /// Failure to spawn the exact-solver RPC subprocess.
    #[error("failed to spawn exact solver subprocess: {0}")]
    SubprocessSpawn(#[from] WorkerSpawnError),
    /// Runtime failure reported by the exact solver (fatal in `ExactOnly` mode).
    #[error("exact solver failed: {0}")]
    ExactSolverFailed(String),
    /// Invalid [`crate::CooperativeConfig`] parameter.
    #[error("invalid cooperative config: {0}")]
    InvalidConfig(&'static str),
}
