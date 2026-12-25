//! Format structs
//!
//! This module mirrors, field for field, the JSON shapes of the spec. It
//! is layer 1 of the decoding
//! pipeline: serde derives (plus a few custom scalar parsers) enforce the
//! purely *local* validity rules — shapes, scalar encodings, key uniqueness
//! within a collection. Referential rules (dangling ids, derived key sets,
//! global id uniqueness) belong to the later layers.
//!
//! Records deny unknown fields and have no serde defaults: a missing field
//! is a hard error and optional values are an explicit `null`. Keyed
//! collections are sparse and reject duplicate keys (see [keyed]).
//!
//! The `Default` impl of every block type encodes the block's default state
//! (the meaning of the block's absence) as specified in the spec. These
//! defaults are frozen forever; the in-module tests pin them.

pub mod id_visit;
pub mod keyed;
pub mod scalars;

pub mod assignments;
pub mod balancing;
pub mod colloscope;
pub mod display_config;
pub mod export_config;
pub mod export_settings;
pub mod general_planning;
pub mod group_list_associations;
pub mod group_lists;
pub mod incompat_levels;
pub mod incompat_overrides;
pub mod incompatibilities;
pub mod pairings;
pub mod settings;
pub mod slot_pairings;
pub mod slots;
pub mod students;
pub mod subject_week_patterns;
pub mod subjects;
pub mod teachers;
pub mod unified_group_lists;
pub mod week_patterns;

use serde::{Deserialize, Serialize};

/// One block payload, externally tagged by its block name
///
/// Serde's external tagging produces exactly the spec encoding for an
/// entry `content`: an object with exactly one key — the block name —
/// whose value is the block payload.
///
/// The variant declaration order is the canonical block order of the
/// spec (§2); the writer relies on it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Block {
    GeneralPlanning(general_planning::GeneralPlanning),
    Subjects(subjects::Subjects),
    Teachers(teachers::Teachers),
    Students(students::Students),
    Assignments(assignments::Assignments),
    WeekPatterns(week_patterns::WeekPatterns),
    Slots(slots::Slots),
    Incompatibilities(incompatibilities::Incompatibilities),
    GroupLists(group_lists::GroupLists),
    GroupListAssociations(group_list_associations::GroupListAssociations),
    Pairings(pairings::Pairings),
    SlotPairings(slot_pairings::SlotPairings),
    Settings(settings::Settings),
    Balancing(balancing::Balancing),
    Colloscope(colloscope::Colloscope),
    ExportConfig(export_config::ExportConfig),
    SubjectWeekPatterns(subject_week_patterns::SubjectWeekPatterns),
    DisplayConfig(display_config::DisplayConfig),
    IncompatLevels(incompat_levels::IncompatLevels),
    IncompatOverrides(incompat_overrides::IncompatOverrides),
    ExportSettings(export_settings::ExportSettings),
    UnifiedGroupLists(unified_group_lists::UnifiedGroupLists),
}

/// The name of a spec-2 block, without its payload
///
/// The variant declaration order is the canonical block order of the
/// spec (§2), like in [Block].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BlockName {
    GeneralPlanning,
    Subjects,
    Teachers,
    Students,
    Assignments,
    WeekPatterns,
    Slots,
    Incompatibilities,
    GroupLists,
    GroupListAssociations,
    Pairings,
    SlotPairings,
    Settings,
    Balancing,
    Colloscope,
    ExportConfig,
    SubjectWeekPatterns,
    DisplayConfig,
    IncompatLevels,
    IncompatOverrides,
    ExportSettings,
    UnifiedGroupLists,
}

impl BlockName {
    /// All block names in canonical order
    pub const ALL: [BlockName; 22] = [
        BlockName::GeneralPlanning,
        BlockName::Subjects,
        BlockName::Teachers,
        BlockName::Students,
        BlockName::Assignments,
        BlockName::WeekPatterns,
        BlockName::Slots,
        BlockName::Incompatibilities,
        BlockName::GroupLists,
        BlockName::GroupListAssociations,
        BlockName::Pairings,
        BlockName::SlotPairings,
        BlockName::Settings,
        BlockName::Balancing,
        BlockName::Colloscope,
        BlockName::ExportConfig,
        BlockName::SubjectWeekPatterns,
        BlockName::DisplayConfig,
        BlockName::IncompatLevels,
        BlockName::IncompatOverrides,
        BlockName::ExportSettings,
        BlockName::UnifiedGroupLists,
    ];

    /// The spec level at which this block was introduced — the canonical
    /// `minimum_spec_version` of its entries (spec §2)
    ///
    /// Frozen with the block name itself: the reader rejects an entry
    /// declaring anything else, and the writer stamps exactly this.
    pub(crate) fn canonical_spec_version(self) -> u32 {
        match self {
            BlockName::SubjectWeekPatterns
            | BlockName::DisplayConfig
            | BlockName::IncompatLevels
            | BlockName::IncompatOverrides
            | BlockName::ExportSettings
            | BlockName::UnifiedGroupLists => 3,
            _ => 2,
        }
    }

    /// Whether a reader that does not know this block must refuse the file
    /// — the canonical `needed_entry` of its entries (spec §2)
    ///
    /// Frozen with the block name itself, like the spec level. `false` only
    /// for pure presentation data an older reader can drop without misreading
    /// the document.
    pub(crate) fn canonical_needed_entry(self) -> bool {
        match self {
            BlockName::DisplayConfig | BlockName::ExportSettings => false,
            _ => true,
        }
    }

    /// The block name as it appears in the file
    pub fn as_str(self) -> &'static str {
        match self {
            BlockName::GeneralPlanning => "GeneralPlanning",
            BlockName::Subjects => "Subjects",
            BlockName::Teachers => "Teachers",
            BlockName::Students => "Students",
            BlockName::Assignments => "Assignments",
            BlockName::WeekPatterns => "WeekPatterns",
            BlockName::Slots => "Slots",
            BlockName::Incompatibilities => "Incompatibilities",
            BlockName::GroupLists => "GroupLists",
            BlockName::GroupListAssociations => "GroupListAssociations",
            BlockName::Pairings => "Pairings",
            BlockName::SlotPairings => "SlotPairings",
            BlockName::Settings => "Settings",
            BlockName::Balancing => "Balancing",
            BlockName::Colloscope => "Colloscope",
            BlockName::ExportConfig => "ExportConfig",
            BlockName::SubjectWeekPatterns => "SubjectWeekPatterns",
            BlockName::DisplayConfig => "DisplayConfig",
            BlockName::IncompatLevels => "IncompatLevels",
            BlockName::IncompatOverrides => "IncompatOverrides",
            BlockName::ExportSettings => "ExportSettings",
            BlockName::UnifiedGroupLists => "UnifiedGroupLists",
        }
    }

    /// Recognize a block name as it appears in the file
    ///
    /// Returns `None` for unrecognized names, which are subject to the
    /// forward-compatibility rules (spec §5).
    pub fn from_name(name: &str) -> Option<BlockName> {
        BlockName::ALL.into_iter().find(|b| b.as_str() == name)
    }
}

impl Block {
    /// The name of this block
    pub fn name(&self) -> BlockName {
        match self {
            Block::GeneralPlanning(_) => BlockName::GeneralPlanning,
            Block::Subjects(_) => BlockName::Subjects,
            Block::Teachers(_) => BlockName::Teachers,
            Block::Students(_) => BlockName::Students,
            Block::Assignments(_) => BlockName::Assignments,
            Block::WeekPatterns(_) => BlockName::WeekPatterns,
            Block::Slots(_) => BlockName::Slots,
            Block::Incompatibilities(_) => BlockName::Incompatibilities,
            Block::GroupLists(_) => BlockName::GroupLists,
            Block::GroupListAssociations(_) => BlockName::GroupListAssociations,
            Block::Pairings(_) => BlockName::Pairings,
            Block::SlotPairings(_) => BlockName::SlotPairings,
            Block::Settings(_) => BlockName::Settings,
            Block::Balancing(_) => BlockName::Balancing,
            Block::Colloscope(_) => BlockName::Colloscope,
            Block::ExportConfig(_) => BlockName::ExportConfig,
            Block::SubjectWeekPatterns(_) => BlockName::SubjectWeekPatterns,
            Block::DisplayConfig(_) => BlockName::DisplayConfig,
            Block::IncompatLevels(_) => BlockName::IncompatLevels,
            Block::IncompatOverrides(_) => BlockName::IncompatOverrides,
            Block::ExportSettings(_) => BlockName::ExportSettings,
            Block::UnifiedGroupLists(_) => BlockName::UnifiedGroupLists,
        }
    }
}

/// The typed payloads of a document, at most one per block name
///
/// `None` means the block is absent: its default state.
///
/// This is the shared shape of a document at layer 1, used by both
/// directions: the decoder sorts the entries of a file into it before
/// reconstructing, and the encoder fills it from the in-memory data
/// before writing the entries out. Having one shape for both lets the id
/// machinery of [id_visit] serve reading and writing alike.
#[derive(Default)]
pub struct Blocks {
    pub general_planning: Option<general_planning::GeneralPlanning>,
    pub subjects: Option<subjects::Subjects>,
    pub teachers: Option<teachers::Teachers>,
    pub students: Option<students::Students>,
    pub assignments: Option<assignments::Assignments>,
    pub week_patterns: Option<week_patterns::WeekPatterns>,
    pub slots: Option<slots::Slots>,
    pub incompatibilities: Option<incompatibilities::Incompatibilities>,
    pub group_lists: Option<group_lists::GroupLists>,
    pub group_list_associations: Option<group_list_associations::GroupListAssociations>,
    pub pairings: Option<pairings::Pairings>,
    pub slot_pairings: Option<slot_pairings::SlotPairings>,
    pub settings: Option<settings::Settings>,
    pub balancing: Option<balancing::Balancing>,
    pub colloscope: Option<colloscope::Colloscope>,
    pub export_config: Option<export_config::ExportConfig>,
    pub subject_week_patterns: Option<subject_week_patterns::SubjectWeekPatterns>,
    pub display_config: Option<display_config::DisplayConfig>,
    pub incompat_levels: Option<incompat_levels::IncompatLevels>,
    pub incompat_overrides: Option<incompat_overrides::IncompatOverrides>,
    pub export_settings: Option<export_settings::ExportSettings>,
    pub unified_group_lists: Option<unified_group_lists::UnifiedGroupLists>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn block_is_externally_tagged() {
        let block = Block::Settings(settings::Settings::default());

        let value = serde_json::to_value(&block).unwrap();
        let expected = json!({
            "Settings": {
                "global": {
                    "interrogations_per_week_min": null,
                    "interrogations_per_week_max": null,
                    "max_interrogations_per_day": null
                },
                "students": []
            }
        });
        assert_eq!(value, expected);

        let round_tripped: Block = serde_json::from_value(value).unwrap();
        assert_eq!(round_tripped, block);
    }

    #[test]
    fn unknown_block_name_is_rejected() {
        let value = json!({ "NotABlock": {} });
        assert!(serde_json::from_value::<Block>(value).is_err());
    }

    #[test]
    fn block_name_round_trips_through_str() {
        for name in BlockName::ALL {
            assert_eq!(BlockName::from_name(name.as_str()), Some(name));
        }
        assert_eq!(BlockName::from_name("NotABlock"), None);
    }

    #[test]
    fn block_serialized_tag_matches_block_name() {
        let block = Block::Colloscope(colloscope::Colloscope::default());

        let value = serde_json::to_value(&block).unwrap();
        let object = value.as_object().unwrap();
        assert_eq!(object.len(), 1);
        assert!(object.contains_key(block.name().as_str()));
    }
}
