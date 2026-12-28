//! Cooperative IR + CoinCBC solver UI (Plans 4–6), isolated from the legacy
//! `run_solver` module.

#[allow(dead_code)] // Wired into dialog.rs in Step 6.5.
pub mod candidates;
pub mod config_extension;
#[allow(dead_code)] // Wired into dialog.rs in Step 6.5.
pub mod convergence_chart;
pub mod dialog;
pub mod minimap;
#[allow(dead_code)] // Wired into dialog.rs in Step 6.5.
pub mod score_breakdown;

pub use config_extension::{IrSolveOptions, IrSolveStopMode};
pub use dialog::{Dialog, DialogInput, DialogOutput};
