//! Cooperative IR + CoinCBC solver UI (Plans 4 & 5), isolated from the legacy
//! `run_solver` module.

pub mod config_extension;
pub mod dialog;
pub mod minimap;

pub use config_extension::{IrSolveOptions, IrSolveStopMode};
pub use dialog::{Dialog, DialogInput, DialogOutput};
