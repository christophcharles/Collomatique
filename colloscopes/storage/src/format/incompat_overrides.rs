//! The `IncompatOverrides` block (spec §4.20)

use serde::{Deserialize, Serialize};

use super::incompat_levels::IncompatLevel;
use super::keyed::{KeyedRow, KeyedVec};

/// Per-`(period, student, incompat)` enforcement level overrides, keyed by
/// `(period_id, student_id, incompat_id)`
///
/// The key set is free: a row is an explicit override, whatever its value
/// (including `"hard"`, or matching the incompatibility's default level), so
/// there is no neutral-content rule here.
///
/// Default: no overrides.
pub type IncompatOverrides = KeyedVec<IncompatOverride>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IncompatOverride {
    pub period_id: u64,
    pub student_id: u64,
    pub incompat_id: u64,
    pub level: IncompatLevel,
}

impl KeyedRow for IncompatOverride {
    type Key = (u64, u64, u64);

    fn key(&self) -> (u64, u64, u64) {
        (self.period_id, self.student_id, self.incompat_id)
    }
}

#[cfg(test)]
mod tests;
