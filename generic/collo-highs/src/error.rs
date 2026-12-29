//! Error types for the `collo-highs` safe wrapper over `highs-sys`.

use thiserror::Error;

/// Error returned by [`crate::HighsModel`] operations.
#[derive(Debug, Error)]
pub enum HighsError {
    /// `Highs_create()` returned a null pointer.
    #[error("failed to allocate HiGHS solver instance")]
    AllocationFailed,

    /// The input CSR MIP model failed structural or numerical validation.
    #[error("invalid MIP model: {0}")]
    InvalidModel(String),

    /// A solver option had an invalid value.
    #[error("invalid HiGHS option '{name}': {detail}")]
    InvalidOption { name: &'static str, detail: String },

    /// An initial primal warm-start vector did not match `num_cols`.
    #[error("invalid initial solution length: expected {expected}, got {actual}")]
    InvalidSolutionLength { expected: usize, actual: usize },

    /// An initial primal warm-start vector contained a non-finite entry.
    #[error("invalid initial solution value at column {col}: must be finite")]
    InvalidSolutionValue { col: usize },

    /// A HiGHS C API call returned an error status (`kHighsStatusError`).
    #[error("HiGHS C API call '{call}' failed with status {status}")]
    ApiError { call: &'static str, status: i32 },
}
