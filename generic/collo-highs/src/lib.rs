//! Safe, OS-agnostic in-process Rust wrapper over `highs-sys` (HiGHS C API).
//!
//! Designed for bidirectional MIP cooperation: single-call CSR model loading,
//! primal warm-start injection, streaming dual bounds & incumbents, cooperative
//! interruption, live incumbent injection, and stdout-free callback logging.

mod callback;
mod error;
mod model;
mod types;

pub use error::HighsError;
pub use model::HighsModel;
pub use types::{
    BOUND_SENTINEL, ControlResponse, CsrMip, HighsOptions, HighsProgress, HighsSolution,
    HighsStatus, ObjSense, ProgressKind, RowBound, StopReason, VarType, sanitize_scalar,
};

/// Indicates whether live incumbent injection via `Highs_setCallbackSolution`
/// inside `kHighsCallbackCallbackMipUserSolution` is supported and empirically
/// verified on the embedded `highs-sys` version (HiGHS C-API issue #3381 fixed
/// in `highs-sys 1.16.1`).
pub const LIVE_INJECTION_SUPPORTED: bool = true;
