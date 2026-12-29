//! Cooperative IR + CoinCBC solver UI (Plans 4–6), isolated from the legacy
//! `run_solver` module.

pub mod candidates;
pub mod cbc_console;
pub mod config_extension;
pub mod convergence_chart;
pub mod dialog;
pub mod minimap;
pub mod score_breakdown;
pub mod worker_views;

pub use config_extension::{IrSolveOptions, IrSolveStopMode};
pub use dialog::{Dialog, DialogInput, DialogOutput};
