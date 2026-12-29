//! Cooperative IR + HiGHS exact ILP solver UI (Plans 4–6c), isolated from the legacy
//! `run_solver` module.

pub mod candidates;
pub mod cbc_console;
pub mod config_extension;
pub mod convergence_chart;
pub mod dialog;
pub mod minimap;
pub mod score_breakdown;
pub mod solver_config_dialog;
pub mod worker_views;

pub use config_extension::{
    IrSolveOptions, IrSolveStopMode, SolverConfigWarning, ThreadAllocation,
};
pub use dialog::{Dialog, DialogInput, DialogOutput};
