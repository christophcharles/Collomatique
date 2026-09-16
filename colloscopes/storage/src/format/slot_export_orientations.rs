//! The `SlotExportOrientations` block (spec §4.18)

use serde::{Deserialize, Serialize};

use super::keyed::{KeyedRow, KeyedVec};

/// Which slots force a text orientation in the colloscope sheet export,
/// keyed by `slot_id`
///
/// Sparse: only the slots forcing an orientation have a row; every other
/// slot takes the default the writer computes from its subject. The key set
/// is free: a row is an override, whatever its value, so there is no
/// neutral-content rule here.
///
/// Default: no slot forces anything.
pub type SlotExportOrientations = KeyedVec<SlotExportOrientation>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlotExportOrientation {
    pub slot_id: u64,
    pub orientation: TextOrientation,
}

/// A text orientation, encoded as a bare string
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextOrientation {
    Horizontal,
    Vertical,
}

impl KeyedRow for SlotExportOrientation {
    type Key = u64;

    fn key(&self) -> u64 {
        self.slot_id
    }
}

#[cfg(test)]
mod tests;
