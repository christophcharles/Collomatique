//! Export orientations submodule
//!
//! Per-slot text orientation of the interrogation cells in the colloscope
//! sheet export.

use crate::Table;
use crate::ids::SlotId;
use crate::subjects::Subject;
use collomatique_state::ContentOrd;

pub use crate::display_config::TextOrientation;

/// The slots forcing a text orientation in the export
///
/// Sparse: a slot has a row iff an orientation was forced for it. A row wins
/// verbatim, even when it equals the default.
#[derive(Clone, Debug, Default, PartialEq, Eq, ContentOrd)]
pub struct ExportOrientations {
    pub slots: Table<SlotId, TextOrientation>,
}

impl ExportOrientations {
    /// The forced orientation of a slot, if any
    pub fn forced(&self, slot_id: SlotId) -> Option<TextOrientation> {
        self.slots.get(&slot_id).copied()
    }

    /// The orientation the export uses for a slot: the forced one, or else
    /// the subject's default.
    pub fn resolved(&self, slot_id: SlotId, subject: &Subject) -> TextOrientation {
        self.forced(slot_id)
            .unwrap_or_else(|| TextOrientation::default_for_subject(subject))
    }
}

// The container's half of the dense renumbering walk (see [crate::compact]).
// Only the keys are ids; the orientations are not.
impl ExportOrientations {
    pub(crate) fn collect_ids(&self, ids: &mut std::collections::BTreeSet<u64>) {
        use crate::ids::Id as _;
        for slot_id in self.slots.keys() {
            ids.insert(slot_id.inner());
        }
    }

    pub(crate) fn remap_ids(self, map: &crate::compact::IdMap) -> Self {
        use crate::compact::remap;
        ExportOrientations {
            slots: self
                .slots
                .into_iter()
                .map(|(slot_id, orientation)| (remap(map, slot_id), orientation))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests;
