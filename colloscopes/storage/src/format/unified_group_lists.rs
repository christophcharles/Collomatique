//! The `UnifiedGroupLists` block (spec §4.22, spec 3)

use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

use super::keyed::{KeyedRow, KeyedVec};
use super::scalars::Range;
use non_empty_string::NonEmptyString;

/// The unified group list definitions, keyed by `id` (their association to
/// subjects is the separate `GroupListAssociations` block, and their student
/// placements live in `Colloscope.group_lists`)
///
/// Default: no group lists.
pub type UnifiedGroupLists = KeyedVec<UnifiedGroupList>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnifiedGroupList {
    pub id: u64,
    pub name: String,
    pub students_per_group: Range<NonZeroU32>,
    /// Order-significant; its length is the group count and group
    /// numbers used elsewhere are 0-based indices into it. `null` =
    /// unnamed group.
    pub group_names: Vec<Option<NonEmptyString>>,
}

impl KeyedRow for UnifiedGroupList {
    type Key = u64;

    fn key(&self) -> u64 {
        self.id
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec_example() -> serde_json::Value {
        json!([
            {
                "id": 10,
                "name": "Groupes de maths",
                "students_per_group": { "min": 2, "max": 3 },
                "group_names": ["Gryffondor", null]
            },
            {
                "id": 11,
                "name": "Groupes de physique",
                "students_per_group": { "min": 1, "max": 2 },
                "group_names": [null, null, null]
            }
        ])
    }

    #[test]
    fn spec_example_round_trips() {
        let block: UnifiedGroupLists = serde_json::from_value(spec_example()).unwrap();
        assert_eq!(serde_json::to_value(&block).unwrap(), spec_example());
    }

    #[test]
    fn default_is_pinned() {
        assert_eq!(
            serde_json::to_value(UnifiedGroupLists::default()).unwrap(),
            json!([])
        );
    }

    #[test]
    fn duplicate_id_is_rejected() {
        let value = json!([
            {
                "id": 10,
                "name": "A",
                "students_per_group": { "min": 1, "max": 2 },
                "group_names": []
            },
            {
                "id": 10,
                "name": "B",
                "students_per_group": { "min": 1, "max": 2 },
                "group_names": []
            }
        ]);
        assert!(serde_json::from_value::<UnifiedGroupLists>(value).is_err());
    }

    #[test]
    fn empty_group_name_is_rejected() {
        let value = json!({
            "id": 10,
            "name": "A",
            "students_per_group": { "min": 1, "max": 2 },
            "group_names": [""]
        });
        assert!(serde_json::from_value::<UnifiedGroupList>(value).is_err());
    }

    #[test]
    fn missing_field_is_rejected() {
        let value = json!({
            "id": 10,
            "name": "A",
            "students_per_group": { "min": 1, "max": 2 }
        });
        assert!(serde_json::from_value::<UnifiedGroupList>(value).is_err());
    }

    #[test]
    fn filling_field_is_rejected() {
        let value = json!({
            "id": 10,
            "name": "A",
            "students_per_group": { "min": 1, "max": 2 },
            "group_names": [],
            "filling": { "Automatic": { "excluded_students": [] } }
        });
        assert!(serde_json::from_value::<UnifiedGroupList>(value).is_err());
    }

    #[test]
    fn unknown_field_is_rejected() {
        let value = json!({
            "id": 10,
            "name": "A",
            "students_per_group": { "min": 1, "max": 2 },
            "group_names": [],
            "extra": 1
        });
        assert!(serde_json::from_value::<UnifiedGroupList>(value).is_err());
    }
}
