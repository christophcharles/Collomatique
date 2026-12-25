//! The `IncompatLevels` block (spec §4.19)

use serde::{Deserialize, Serialize};

use super::keyed::{KeyedRow, KeyedVec};

/// Default enforcement level of each incompatibility whose level is not the
/// implicit `"hard"` default, keyed by `incompat_id`
///
/// The key set is derived (the incompatibilities defined in §4.8): an absent
/// row means `"hard"`. A row with `"hard"` is valid but redundant and omitted
/// in canonical form.
///
/// Default: every incompatibility is `"hard"`.
pub type IncompatLevels = KeyedVec<IncompatLevelEntry>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IncompatLevelEntry {
    pub incompat_id: u64,
    pub level: IncompatLevel,
}

/// Enforcement level of an incompatibility, encoded as a snake_case bare string
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncompatLevel {
    Hard,
    Soft,
    NotEnforced,
}

impl KeyedRow for IncompatLevelEntry {
    type Key = u64;

    fn key(&self) -> u64 {
        self.incompat_id
    }
}

#[cfg(test)]
mod tests;
