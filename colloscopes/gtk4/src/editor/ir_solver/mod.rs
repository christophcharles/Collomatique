//! New epoch-based IR heuristic solver UI (Plan 4), isolated from the legacy
//! `run_solver` module.

pub mod config_extension;
pub mod dialog;
pub mod minimap;

pub use config_extension::{IrSolveOptions, IrSolveStopMode};
pub use dialog::{Dialog, DialogInput, DialogOutput};
