# Per-slot text orientation in the colloscope sheet export

*Temporary planning document. No code or comment may reference it; it is
deleted once the feature has landed.*

## 1. What we are building

Today the colloscope sheet writer (`colloscopes/xlsx/src/colloscope_sheet.rs`)
writes every interrogation cell horizontally: the group names of the cell are
joined with `", "` and written with `formats::week_cell`, which is a plain
centered `data_cell`. Only two rows are rotated, both through
`Format::set_rotation(90)` in `formats.rs`: the week-dates row and the
annotation row. Week columns are 5 characters wide, and no row height is ever
set anywhere in the crate, so the two rotated rows rely on the spreadsheet
application auto-fitting the row height.

The feature: each slot gets a text orientation for its cells in the colloscope
sheet. A slot either forces horizontal, forces vertical, or leaves the choice
to a default computed from the slot's subject. The default is vertical when the
subject allows more than one group per interrogation, horizontal otherwise.

Decisions taken with the user:

- **State.** A sparse table `Table<SlotId, TextOrientation>` in `params`, in
  its own module `export_orientations.rs`, field `params.export_orientations`
  of type `ExportOrientations`. An absent row means "use the default"; a
  present row is a forced value, kept verbatim even when it equals the default
  (the balancing rule: "a row is an override, whatever its values"). The
  table is id-keyed, so it takes part in the id walk, the invariant checker
  and the cascade: deleting a slot that forces an orientation shows the
  warning « L'orientation d'export du créneau … prendra la valeur par défaut », the
  way balancing overrides do. That visible cascade is wanted: it matches the
  user's mental model.
- **Elementary op family.** The export-config family, **not** the slot
  family: `ExportConfigOp::SetSlotOrientation(SlotId, Option<TextOrientation>)`
  next to `ExportConfigOp::Update`. `None` removes the row.
  `ExportConfigPrecheckError` stops being empty and gains `InvalidSlotId`.
- **Composite op.** Every user action is exactly one op from `ops/`; the ops
  crate does the multiplexing. So the existing
  `ExportConfigUpdateOp::UpdateColloscopeConfig` grows a second payload, the
  **full** desired set of forced orientations:
  `UpdateColloscopeConfig(ColloscopeConfig, BTreeMap<SlotId, TextOrientation>)`.
  The apply issues the whole-struct `ExportConfigOp::Update` as today, then
  one `SetSlotOrientation` per row that differs from the session's table
  (rows absent from the map are cleared). One dialog validation, one restore,
  one Python call: each is one history entry, category `ExportConfig`, so undo
  navigates back to the export panel. No separate "orientations only" op.
- **Default rule.** The bound "how many groups per interrogation" is per
  subject: `groups_per_interrogation` on `SubjectInterrogationParameters`
  (`state-colloscopes/src/subjects.rs`). Every slot of a subject shares the
  same default.
- **Storage.** The `Slots` block is a shipped spec-2 block with a frozen shape
  (spec §5), so the table goes into a **new spec-3 block**,
  `SlotExportOrientations`, a keyed collection keyed by `slot_id`, rows
  `{ "slot_id": 8, "orientation": "Vertical" }`, default `[]`. Spec 3 has not
  shipped (see `docs/todos/todo_soft_constraint_weights.md`), so a second
  spec-3 block needs no spec 4. The block declares **`needed_entry: false`**:
  it is pure presentation, and an older reader may skip it with a caveat
  rather than refuse the file. It is the first such block, so the canonical
  `needed_entry` becomes per block, as `minimum_spec_version` did in commit
  `73d0974d`.
- **Writer.** Row heights stay on auto-fit, the `", "` separator stays,
  rotation is 90 degrees bottom to top like the week-dates row. Nothing
  changes in the writer's `Config`: the table is state data the writer reads
  from `data.params` like the slots themselves.
- **GUI.** In the colloscope sheet configuration dialog, one
  `adw::PreferencesGroup` per subject with slots, one `adw::ComboRow` per slot
  titled « Teacher - Lundi 14h00 », three choices: the default (labelled with
  what it resolves to), horizontal, vertical.
- **Python.** Updated in the same feature, on the ops mirror: the value class
  `ExportColloscopeConfigData` gains `slot_orientations`, a dict of the forced
  rows, so `doc.export_config.set_colloscope_config(data)` carries it exactly
  like the op does, and the snapshot is complete through
  `ExportConfigData.colloscope_config`. Plus a `TextOrientation` value class
  and a resolved reader `doc.export_config.orientation_for(slot)`.

Decisions taken in this plan (Claude's recommendations, applied unless the
user objects):

- The enum is `TextOrientation { Horizontal, Vertical }`, defined in the new
  module, an atom in the document order. The table follows the `Table`
  blanket order (a removed row is a strictly smaller document), exactly like
  `Balancing::subjects`, which is what the cascade's termination check needs.
- The resolver lives on the table:
  `ExportOrientations::resolved(&self, slot_id, subject) -> TextOrientation`,
  plus `TextOrientation::default_for_subject(subject)` for the GUI's default
  label. The writer and the GUI both call these.
- "Valider" in the dialog emits one `UpdateColloscopeConfig` carrying the
  config and the full forced map, whatever changed. « Restaurer les valeurs
  par défaut » emits one `UpdateColloscopeConfig(default, empty map)`, which
  also clears every override.
- The « (modifié) » marker and the restore button of the colloscope section
  also light up when the table is not empty.
- The new reference-registry walk goes right after `walk_balancing_keys`, so
  in the fix order the new fix comes after the balancing fixes and before the
  colloscope cell fixes.

## 2. Phases

Each phase is one commit that compiles and passes the workspace suite on its
own. Order: the state carries the table before storage can persist it; storage
persists it before the random generators produce it; the writer, the composite
op and the two user surfaces come last.

| Phase | Crates | Commit subject |
|---|---|---|
| 1 (done, `bf533a4a`) | state-colloscopes, ops (warning text), python (reference site) | feat(state-colloscopes): per-slot export text orientations, with cascade |
| 2 (done, `a06c37ee`) | storage, testgen-colloscopes, property-tests, python (tests), docs/file_format | feat(storage): spec 3 — the SlotExportOrientations block |
| 3 (done, `e5b1f0eb`) | xlsx | feat(xlsx): interrogation cells follow the slot's text orientation |
| 4 (done, `15324e84`) | ops, property-tests, python (compile), gtk4 (compile) | feat(ops): UpdateColloscopeConfig carries the forced slot orientations |
| 5 (done, `d9ccbb61`) | python, docs/python | feat(python): slot export orientations in ExportColloscopeConfigData |
| 6 (done, `8ec5f395`) | gtk4 | feat(gtk4): per-slot text orientation in the colloscope sheet dialog |

Before every commit: `git status`, and if `Cargo.lock` moved, stop and tell
the user (the nix `cargoHash` is theirs to refresh).

---

## Phase 1 — the state table, its op, and the cascade

Template throughout: `balancing.rs` and the `BalancingOp::SetSubject` path
(state op, precheck, force_apply, id walk, registry site, fix, warning text).

### 1.1 `colloscopes/state-colloscopes/src/export_orientations.rs` (new)

```rust
//! Export orientations submodule
//!
//! Per-slot text orientation of the interrogation cells in the colloscope
//! sheet export.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::Table;
use crate::ids::SlotId;
use crate::ops::AnnotatedExportConfigOp;
use crate::subjects::Subject;
use collomatique_state::ContentOrd;

/// How the text of a slot's interrogation cells is laid out in the
/// colloscope sheet export
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextOrientation {
    Horizontal,
    Vertical,
}

collomatique_state::impl_content_ord_atom!(TextOrientation);

impl TextOrientation {
    /// The default for every slot of a subject: vertical when the subject
    /// allows several groups per interrogation, horizontal otherwise.
    pub fn default_for_subject(subject: &Subject) -> TextOrientation {
        let several_groups = subject
            .parameters
            .interrogation_parameters
            .as_ref()
            .is_some_and(|params| params.groups_per_interrogation.end().get() > 1);
        if several_groups {
            TextOrientation::Vertical
        } else {
            TextOrientation::Horizontal
        }
    }
}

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
```

Unit tests in `export_orientations/tests.rs` (the crate keeps tests in their
own file):

- `default_is_vertical_only_when_several_groups_are_allowed`:
  `groups_per_interrogation` `1..=1` → `Horizontal`; `1..=2` and `2..=3` →
  `Vertical`; `interrogation_parameters: None` → `Horizontal`.
- `resolved_prefers_the_forced_value`: a row `Horizontal` on a several-groups
  subject resolves to `Horizontal`, the symmetric case, and an absent row
  resolves to the default.

### 1.2 `colloscopes/state-colloscopes/src/colloscope_params.rs`

```rust
    pub slot_pairings: slot_pairings::SlotPairings,
    pub balancing: balancing::Balancing,
    pub export_orientations: export_orientations::ExportOrientations,
}
```

`lib.rs` declares `pub mod export_orientations;` and re-exports
`export_orientations::TextOrientation` next to the other value types that are
re-exported at the root (check what `SubjectPeriodicity` does and follow it).
Every `Parameters { .. }` literal gains `export_orientations: Default::default()`
(the compiler lists them: `compact.rs`, tests).

### 1.3 The elementary op — `colloscopes/state-colloscopes/src/ops.rs`

Old:

```rust
pub enum ExportConfigOp {
    /// Replace the whole export configuration at once
    Update(export_config::ExportConfig),
}
...
pub enum AnnotatedExportConfigOp {
    /// Replace the whole export configuration at once
    Update(export_config::ExportConfig),
}
...
            ExportConfigOp::Update(v) => AnnotatedExportConfigOp::Update(v),
```

New:

```rust
pub enum ExportConfigOp {
    /// Replace the whole export configuration at once
    Update(export_config::ExportConfig),
    /// Force the text orientation of a slot's cells in the colloscope sheet
    /// export, or clear it (`None`) so the slot follows its subject's default
    SetSlotOrientation(SlotId, Option<export_orientations::TextOrientation>),
}
...
pub enum AnnotatedExportConfigOp {
    /// Replace the whole export configuration at once
    Update(export_config::ExportConfig),
    /// Force or clear the export text orientation of a slot
    SetSlotOrientation(SlotId, Option<export_orientations::TextOrientation>),
}
...
            ExportConfigOp::Update(v) => AnnotatedExportConfigOp::Update(v),
            ExportConfigOp::SetSlotOrientation(slot_id, orientation) => {
                AnnotatedExportConfigOp::SetSlotOrientation(slot_id, orientation)
            }
```

### 1.4 Precheck and force_apply — `colloscopes/state-colloscopes/src/export_config.rs`

The empty enum and its comment go. Old:

```rust
/// Precondition errors of the forced export-config op — the carve-out subset.
/// Export config is pure value data with no guards of any kind, so this enum is
/// empty; kept for uniformity across the [crate::PrecheckError] family.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ExportConfigPrecheckError {}
```

New:

```rust
/// Precondition errors of the forced export-config op — the carve-out subset.
/// The whole-struct `Update` has no guards at all; the per-slot
/// `SetSlotOrientation` adds the coordinate carve-out its key needs.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ExportConfigPrecheckError {
    /// A slot id is invalid
    #[error("invalid slot id ({0:?})")]
    InvalidSlotId(SlotId),
}
```

`force_apply_export_config` gets the arm, on the `force_apply_balancing`
`SetSubject` template:

```rust
            AnnotatedExportConfigOp::SetSlotOrientation(slot_id, new_orientation) => {
                if self.inner_data.params.slots.find_slot(*slot_id).is_none() {
                    return Err(ExportConfigPrecheckError::InvalidSlotId(*slot_id));
                }

                // Sparse canonical form: a slot has a row iff an orientation
                // was forced for it. `None` removes the row.
                let slots = &mut self.inner_data.params.export_orientations.slots;
                let old = match new_orientation {
                    Some(orientation) => slots.insert(*slot_id, *orientation),
                    None => slots.remove(slot_id),
                };

                AnnotatedExportConfigOp::SetSlotOrientation(*slot_id, old)
            }
```

The doc comment of the function ("pure value data with no guards … byte-
identical") is reworded: the whole-struct arm stays guardless, the per-slot
arm checks that its key exists.

The existing test `update_replaces_the_whole_config_and_is_reversible` stays.
Add `set_slot_orientation_inserts_removes_and_is_reversible` (a document with
one slot: set `Some(Vertical)`, the backward op is `SetSlotOrientation(id, None)`;
set `None`, the backward op carries `Some(Vertical)`; replaying the backward
ops restores the table) and `set_slot_orientation_refuses_a_dead_slot`.

### 1.5 Id walk — `colloscopes/state-colloscopes/src/compact.rs`

```rust
        self.params.balancing.collect_ids(ids);
        self.params.export_orientations.collect_ids(ids);
        self.colloscope.collect_ids(ids);
...
                balancing: params.balancing.remap_ids(map),
                export_orientations: params.export_orientations.remap_ids(map),
```

Extend the existing compaction test that builds a document with a balancing
override (around line 472) with one forced orientation, and assert its key is
renumbered with the slot.

### 1.6 Reference registry — `colloscopes/state-colloscopes/src/refs.rs`

`SlotRefSite` gains a variant, the walk gains a function, called right after
`walk_balancing_keys`:

```rust
pub enum SlotRefSite {
    ...
    ColloscopeInterrogation { week: WeekId },
    /// The key of an `export_orientations.slots` row → a slot
    ExportOrientationKey,
}
...
    walk_settings_keys(params, v);
    walk_balancing_keys(params, v);
    walk_export_orientation_keys(params, v);
...
fn walk_export_orientation_keys(params: &Parameters, v: &mut impl RefVisitor) {
    for slot_id in params.export_orientations.slots.keys() {
        v.slot_ref(slot_id, SlotRefSite::ExportOrientationKey);
    }
}
```

`tests/refs_registry.rs`: the two inventories that list
`BalancingSubjectKey` (the full walk around line 455 and
`references_to_subject` around line 570) get a forced orientation on one slot
and the matching `(slot, SlotRefSite::ExportOrientationKey)` entry, in the
`references_to_slot` inventory.

`invariants.rs` needs no new rule: a dangling key is a `DanglingFk` through
the registry. Add the pin `dangling_slot_in_export_orientations_is_reported`
on the `dangling_subject_in_balancing_is_reported` template
(`Reference::Slot { target, site: SlotRefSite::ExportOrientationKey }`).

### 1.7 The fix — `colloscopes/state-colloscopes/src/resolution.rs`

```rust
    /// A subject loses its own balancing options and falls back to the global
    /// ones.
    ClearSubjectBalancing { subject: SubjectId },
    /// A slot loses its forced export text orientation and falls back to its
    /// subject's default.
    ClearSlotExportOrientation { slot: SlotId },
```

Translation to the elementary op, next to `ClearSubjectBalancing`:

```rust
            Fix::ClearSlotExportOrientation { slot } => {
                AnnotatedExportConfigOp::SetSlotOrientation(*slot, None).into()
            }
```

The arm in `fix_slot_ref`:

```rust
            SlotRefSite::ExportOrientationKey => {
                if !params.export_orientations.slots.contains(&slot) {
                    return None;
                }
                // The slot falls back to its subject's default orientation.
                Some(Fix::ClearSlotExportOrientation { slot })
            }
```

Any exhaustive match over `Fix` elsewhere in the crate (the identity/blame
tables of `resolution.rs`, its test modules) gets its arm; the compiler lists
them.

`tests/cascade.rs`: one test on the balancing-override template (around line
1440): a slot with a forced orientation is removed through the cascade; the
receipt carries exactly `DeleteSlotPairingRule`/`ClearInterrogationCell` as
the base document implies plus `ClearSlotExportOrientation { slot }`, and the
table is empty afterwards.

### 1.8 Warning text — `colloscopes/ops/src/warning_text.rs`

```rust
        Fix::ClearSlotExportOrientation { slot } => {
            format!(
                "L'orientation d'export du créneau {} prendra la valeur par défaut",
                render_slot(&params.subjects, &params.teachers, &params.slots, *slot)?
            )
        }
```

`render_slot` (teacher, time, subject in parentheses) rather than the
in-subject form: the warning dialog has no subject context.

The ops-crate `DeleteSlot` tests build documents without overrides, so their
expected fix lists stay as they are.

### 1.9 Verification

`cargo test --workspace` once, output captured to the scratchpad. Nothing is
visible in the application yet.

### 1.10 As landed (commit `bf533a4a`)

Phase 1 is done. It differs from the sections above in these points, and the
later phases must take them into account.

- **Warning text.** The sentence is « L'orientation d'export **du créneau** {}
  prendra la valeur par défaut », not « de {} ». `render_slot` starts with the
  teacher's name, so « de M. Dupont - Lundi 8h00 (Maths) » reads badly; the
  other slot warnings also say « Le créneau {} ».
- **Walk order comment.** In the `refs.rs` module docs, step 11 became
  "`balancing.subjects` keys, then `export_orientations.slots` keys", so steps
  12 to 14 keep their numbers.
- **Resolution tests.** Every `Fix` has one pin in
  `src/resolution/attribution_tests.rs` and one in
  `src/resolution/innocent_tests.rs`. Both got theirs:
  `a_doomed_forced_export_orientation_answers_clear_slot_export_orientation`
  and `export_orientation_key_arm_spares_an_override_on_a_live_slot`. The
  shared `build_valid_document` now forces `Vertical` on `doc.slot`. Rule 4 of
  the `resolution.rs` module docs lists `SetSlotOrientation` among the ops
  that carry their target.
- **Cascade fixture.** `tests/cascade.rs` got
  `fixture_8_removing_a_slot_clears_its_forced_export_orientation`: two slots
  force an orientation, one is removed, exactly one fix lands, and the other
  slot keeps its row.
- **Python reference site.** `python/src/refs.rs` matches exhaustively on
  `SlotRefSite`, so the Python crate needed a site class to compile:
  `ExportOrientationOverride, one slot: Slot` (the name is Claude's choice, on
  the `BalancingOverride` template), registered next to `BalancingOverride`.
  `tests/module.rs` maps `SlotRefSite::ExportOrientationKey` to it, and
  `tests/scripts/refs.py` has its `COORDS` entry `("slot",)`. The fixture of
  that test does **not** hold an edge of the class yet: see 2.9.
- **Placeholders.** Two `Parameters` literals outside the state crate got
  `export_orientations: Default::default()`, only to compile:
  `storage/src/decode/spec2.rs` (replaced in 2.3) and
  `DocumentData::from_py` in `python/src/data.rs` (replaced in 5.2). Nothing
  can create a row before phase 2, so neither placeholder loses data today.

---

## Phase 2 — the storage block, spec §4.18

Template: commit `73d0974d` (`SubjectWeekPatterns`), plus the `needed_entry`
generalisation.

### 2.1 `colloscopes/storage/src/format/slot_export_orientations.rs` (new)

```rust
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
```

`format/slot_export_orientations/tests.rs` on the `subject_week_patterns/tests.rs`
template: `spec_example_round_trips`, `default_is_pinned` (`[]`),
`duplicate_slot_id_is_rejected`, `missing_field_is_rejected`,
`unknown_field_is_rejected`, `unknown_orientation_is_rejected`
(`"orientation": "Diagonal"`).

### 2.2 `colloscopes/storage/src/format.rs`

- `pub mod slot_export_orientations;`.
- `Block::SlotExportOrientations(..)` last; `BlockName::SlotExportOrientations`
  last; `ALL` becomes `[BlockName; 18]`; `as_str`, `Block::name` arms;
  `Blocks::slot_export_orientations: Option<..>`.
- `canonical_spec_version`: the new name answers `3`.
- New method beside it:

```rust
    /// Whether a reader that does not know this block must refuse the file
    /// — the canonical `needed_entry` of its entries (spec §2)
    ///
    /// Frozen with the block name itself, like the spec level. `false` only
    /// for pure presentation data an older reader can drop without misreading
    /// the document.
    pub(crate) fn canonical_needed_entry(self) -> bool {
        match self {
            BlockName::SlotExportOrientations => false,
            _ => true,
        }
    }
```

### 2.3 `colloscopes/storage/src/decode/spec2.rs`

The constant goes. Old:

```rust
/// Every block name declares canonical envelope values (spec §2), frozen
/// with the block name itself. `needed_entry` is `true` for all of them;
/// the spec level is per block — see
/// [BlockName::canonical_spec_version].
const CANONICAL_NEEDED_ENTRY: bool = true;
...
        if entry.minimum_spec_version != block_name.canonical_spec_version()
            || entry.needed_entry != CANONICAL_NEEDED_ENTRY
```

New:

```rust
        if entry.minimum_spec_version != block_name.canonical_spec_version()
            || entry.needed_entry != block_name.canonical_needed_entry()
```

with a two-line comment: both envelope values are per block, see the two
`BlockName` methods.

`store_block` gets its arm. The block is applied after the slots exist, on the
`reconstruct_subject_week_patterns` template, and the result goes into
`Parameters`:

```rust
    let slots = reconstruct_slots(...)?;
    let export_orientations = reconstruct_slot_export_orientations(
        blocks.slot_export_orientations.unwrap_or_default(),
        &slots,
    )?;
...
fn reconstruct_slot_export_orientations(
    block: format::slot_export_orientations::SlotExportOrientations,
    slots: &mem::slots::Slots,
) -> Result<mem::export_orientations::ExportOrientations, DecodeError> {
    let mut table = BTreeMap::new();
    for row in block.into_inner() {
        if slots.find_slot(id::<SlotId>(row.slot_id)).is_none() {
            return Err(DecodeError::DanglingReference {
                block: BlockName::SlotExportOrientations.as_str(),
                row: RowKey::Id(row.slot_id),
                referenced: IdKind::Slot,
                id: row.slot_id,
            });
        }
        table.insert(id(row.slot_id), text_orientation(row.orientation));
    }
    Ok(mem::export_orientations::ExportOrientations {
        slots: table.into(),
    })
}
```

`Table` is `pub(crate)` in the state crate, so storage builds a `BTreeMap` and
converts it with `.into()`, as `reconstruct_balancing` does.

Phase 1 left a placeholder in the `Parameters` literal of this file, only so
that storage compiles. It goes. Old:

```rust
        slot_pairings,
        balancing,
        export_orientations: Default::default(),
    };
```

New:

```rust
        slot_pairings,
        balancing,
        export_orientations,
    };
```

plus a two-arm `fn text_orientation(format) -> mem::export_orientations::TextOrientation`
next to the other scalar conversions.

### 2.4 `colloscopes/storage/src/encode/spec2.rs`

- `Blocks` filled with
  `slot_export_orientations: Some(build_slot_export_orientations(params))`,
  pushed last.
- `push` stamps the per-block value. Old:

```rust
        minimum_spec_version: content.name().canonical_spec_version(),
        needed_entry: true,
```

New:

```rust
        minimum_spec_version: content.name().canonical_spec_version(),
        needed_entry: content.name().canonical_needed_entry(),
```

- The builder:

```rust
fn build_slot_export_orientations(
    params: &mem::colloscope_params::Parameters,
) -> format::slot_export_orientations::SlotExportOrientations {
    // Sparse: a slot on the default has no row. The table iterates in id
    // order, which is the canonical order of an unordered collection.
    let rows: Vec<_> = params
        .export_orientations
        .slots
        .iter()
        .map(|(slot_id, orientation)| {
            format::slot_export_orientations::SlotExportOrientation {
                slot_id: slot_id.inner(),
                orientation: text_orientation(*orientation),
            }
        })
        .collect();
    keyed(rows)
}
```

with the mirror `text_orientation` conversion next to `orientation`.

### 2.5 `colloscopes/storage/src/format/id_visit.rs`

```rust
    if let Some(block) = &blocks.slot_export_orientations {
        for row in block.iter() {
            f(row.slot_id);
        }
    }
```

### 2.6 `colloscopes/testgen-colloscopes`

`synth.rs` gains `pub fn text_orientation(rng) -> TextOrientation`, and
`generator.rs`, after the slots are placed, forces an orientation on roughly
one slot in four through `Op::ExportConfig(ExportConfigOp::SetSlotOrientation(id, Some(..)))`,
next to where the balancing overrides are generated. From this commit the
fuzz and property suites, storage round trips included, exercise the table.

### 2.7 Storage tests

`colloscopes/storage/tests/spec2_format.rs`:

- The header doc (line ~33) and the `entry()` doc now name both spec-3 blocks.
  Add `entry_at(version, needed_entry, content)` under `entry_at_version`,
  since the existing helpers hard-code `needed_entry: true`.
- The envelope test that rejects `Settings` with `needed_entry: false`
  (line ~120) gains the mirror case: the new block with `needed_entry: true`
  is `MismatchedSpecRequirementInEntry("SlotExportOrientations")`, and so is a
  spec-2 stamp on it.
- A `slot_orientation_document(rows, extra)` fixture on the
  `subject_pattern_document` template (one subject, one teacher, slot id 7),
  and three tests: `slot_export_orientation_slot_must_exist` (dangling,
  `IdKind::Slot`, id 99); `slot_export_orientation_decodes_and_reserializes_identically`
  (the table holds `7 → Vertical`, the only entry declaring version 3 is this
  block, it is stamped `needed_entry: false`, byte-identical re-serialisation);
  `slot_export_orientation_block_is_omitted_when_the_table_is_empty`.
- `blank_data_serializes_to_zero_blocks` is unchanged and must stay green.

`colloscopes/storage/tests/populated_round_trip/builder.rs`: after the slots,
two `Op::ExportConfig(ExportConfigOp::SetSlotOrientation(..))` applications,
one `Vertical` and one `Horizontal`; `check_all_sections_populated` asserts
`!params.export_orientations.slots.is_empty()`. Then run the ignored
`regenerate_golden_fixture` test **once** and read the diff of
`tests/fixtures/spec2_populated_golden.json`: it must be exactly one added
entry, `minimum_spec_version: 3`, `needed_entry: false`, two rows. Anything
else in the diff is a bug to explain before committing.

### 2.8 `docs/file_format/file_format.md`

- §1: "Spec 3 adds two blocks, `SubjectWeekPatterns` (§4.17) and
  `SlotExportOrientations` (§4.18)"; the "spec-2 files stay valid" sentences
  stay true and are kept.
- §2: eighteen block names; the canonical-values paragraph says `needed_entry`
  is `true` for every block except `SlotExportOrientations`, which declares
  `false`, and `minimum_spec_version` is `3` for the two spec-3 blocks.
- New §4.18 on the §4.17 template: introduced by spec 3, entries declare
  `minimum_spec_version: 3` and `needed_entry: false`; payload; default `[]`;
  the example row; "an absent row means the writer picks the orientation from
  the slot's subject: vertical when the subject allows several groups per
  interrogation (§4.2 `groups_per_interrogation`), horizontal otherwise; a
  present row wins verbatim"; constraints: the slot exists, at most one row
  per slot.
- §5: the last paragraph becomes two: `SubjectWeekPatterns` is needed;
  `SlotExportOrientations` is not, a spec-2 reader skips it, informs the user,
  and rewriting the file drops it.
- §6: the omitted-defaults sentence lists the new block.

### 2.9 Tests that start to see the table (found while landing phase 1)

Once storage persists the table and the generator produces rows (2.6), two
tests that were blind to the table in phase 1 see it, and both must be updated
in this commit.

**`colloscopes/property-tests/tests/property_update_ops.rs`.** `FIX_VARIANTS`
is pinned both ways: a fix the walk renders must be on the list, and a fix on
the list must be rendered at least once. From this commit the walk deletes
slots that force an orientation, so it renders
`ClearSlotExportOrientation`. Old:

```rust
const FIX_VARIANTS: [&str; 25] = [
    ...
    "ClearSubjectBalancing",
    "RemoveStudentFromGroupListPrefill",
```

New:

```rust
const FIX_VARIANTS: [&str; 26] = [
    ...
    "ClearSubjectBalancing",
    "ClearSlotExportOrientation",
    "RemoveStudentFromGroupListPrefill",
```

If the run then says the variant is never rendered, the generator forces too
few orientations for the walk to reach one; raise the rate in 2.6 rather than
leaving the name off the list.

**`colloscopes/python/tests/module.rs`, `refs_document`.** This fixture must
hold at least one edge of every Python site class, and it reaches the script
through a saved file. Before this commit a forced orientation was lost on
save, so phase 1 could not put one in. Now it can. After the balancing
override (the `inner_data.params.balancing = Balancing { .. }` block), add one
forced row on a slot of the fixture:

```rust
    inner_data.params.export_orientations = ExportOrientations {
        slots: [(slot(73), TextOrientation::Vertical)]
            .into_iter()
            .collect(),
    };
```

with `ExportOrientations` and `TextOrientation` imported next to `Balancing`.
`slot(73)` is the fixture's slot that no slot pairing rule names. The doc comment's list
("settings and balancing overrides, …") gains "a forced export orientation".
The final check counts one more class. Old:

```rust
    // edge to read; the twenty-five names collected below are that check.
    ...
        seen.len(),
        25,
```

New:

```rust
    // edge to read; the twenty-six names collected below are that check.
    ...
        seen.len(),
        26,
```

### 2.10 Verification

`cargo test --workspace` once. Then with the application: open and re-save an
existing `.collomatique` file and confirm the file is byte-identical (the
table is empty, so no new block).

### 2.11 As landed (commit `a06c37ee`)

Phase 2 is done. It differs from the sections above in these points.

- **Generator (2.6).** The testgen generator does not place slots and then
  decorate them: it is a random walk that draws one op per step from the live
  id pools. So there is no "after the slots are placed" hook, and nothing
  forces "one slot in four". Instead `gen_export_config(rng, &pools, invalid)`,
  on the `gen_balancing` template, now draws:
  - when the state has no slot, or with probability 0.4, the whole-struct
    `ExportConfigOp::Update`, as before;
  - otherwise `SetSlotOrientation` on a live slot, forcing an orientation
    (0.75) or clearing one (0.25);
  - on an invalid draw, `SetSlotOrientation` on a dangling slot, which the
    precheck bounces. Before this commit the family ignored `invalid`.

  The family keeps its weight of 3. That rate was enough: the both-ways
  `FIX_VARIANTS` pin (2.9) is green, so the walk renders
  `ClearSlotExportOrientation`. `synth::text_orientation(rng)` is as planned.
- **Spec level.** `canonical_spec_version` answers 3 through one arm,
  `BlockName::SubjectWeekPatterns | BlockName::SlotExportOrientations => 3`.
- **Decoder placement.** `reconstruct_slot_export_orientations` is called
  right after `reconstruct_slots`, and the function sits just before
  `reconstruct_incompats`. The encoder's `text_orientation` takes
  `&TextOrientation`, like its neighbour `orientation`.
- **Storage tests (2.7).** The envelope test's two new cases share one
  `ORIENTATIONS_BLOCK` constant. The fixture `slot_orientation_document` has
  one period of one week (id 20), subject 2, teacher 3 and slot 7, and no week
  pattern. The golden fixture diff was exactly the one planned entry, with
  rows for slots 23 (`Vertical`) and 25 (`Horizontal`).
- **Mutation checks.** Flattening `canonical_needed_entry` to `true` turns
  five storage tests red (the golden fixture, the envelope test, and the three
  new decode tests); dropping the dangling-slot check turns one red. Note for
  later phases: run such checks with `cargo test --no-fail-fast`, otherwise
  cargo stops at the first red test binary and hides the others.
- **Python placeholder.** Storage now persists rows and the `refs_document`
  fixture carries one, so the `Default::default()` in
  `DocumentData::from_py` (5.2) can now erase real rows. Phase 5 must replace
  it.

---

## Phase 3 — the writer

### 3.1 `colloscopes/xlsx/src/formats.rs`

Old:

```rust
pub fn week_cell(top: u8, bottom: u8, left: u8, right: u8, bg: Color) -> Format {
    data_cell(top, bottom, left, right, bg)
}
```

New:

```rust
pub fn week_cell(top: u8, bottom: u8, left: u8, right: u8, bg: Color, vertical: bool) -> Format {
    let format = data_cell(top, bottom, left, right, bg);
    if vertical {
        format.set_rotation(90)
    } else {
        format
    }
}
```

### 3.2 `colloscopes/xlsx/src/colloscope_sheet.rs`

In the slot loop, where `subject` is bound by the outer loop, after
`let row_bg = ...`:

```rust
            let vertical = params
                .export_orientations
                .resolved(*slot_id, subject)
                == collomatique_state_colloscopes::TextOrientation::Vertical;
```

and at the single `week_cell` call site, `vertical` as the last argument.

### 3.3 Verification

The crate has no rendering tests to extend. The end-to-end check happens
through Python (phase 5) and the GUI (phase 6): a two-group subject exports
vertical cells, a one-group subject horizontal cells, a forced value overrides
both, and the spreadsheet application auto-fits the vertical rows on open
(what the existing week-dates row already relies on). If a row does not
auto-fit, that is reported to the user, not silently patched with explicit
heights.

### 3.4 As landed (commit `e5b1f0eb`)

Phase 3 is done as planned, with one small difference: `TextOrientation` is
imported from the crate root (`collomatique_state_colloscopes::{InnerData,
TextOrientation}`, where phase 1 re-exports it) instead of spelled with its
full path at the comparison. The workspace suite is green (1833 passed). No
exported sheet has been opened yet; the checks of 3.3 remain owed to phases 5
and 6.

---

## Phase 4 — the composite op

The rule: one user action is one op from `ops/`, and `ops/` multiplexes into
elementary ops. The colloscope sheet's action already exists,
`UpdateColloscopeConfig`; it grows the second payload. The op carries the
**full** desired set of forced rows, not a delta, in the read-patch-write
spirit of the family: the caller says what the document should hold, the op
reads the session and issues what differs.

### 4.1 `colloscopes/ops/src/export_config.rs`

Old:

```rust
    UpdateColloscopeConfig(export_config::ColloscopeConfig),
...
#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum ExportConfigUpdateError {}
```

New:

```rust
    /// The colloscope sheet: its configuration, and the full set of slots
    /// forcing a text orientation (a slot absent from the map follows its
    /// subject's default). One history entry for both.
    UpdateColloscopeConfig(
        export_config::ColloscopeConfig,
        BTreeMap<collomatique_state_colloscopes::SlotId, TextOrientation>,
    ),
...
#[derive(Clone, Debug, Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum ExportConfigUpdateError {
    #[error("Slot id ({0:?}) is invalid")]
    InvalidSlotId(collomatique_state_colloscopes::SlotId),
}
```

`apply_to_session` keeps the read-patch-write for the struct (the arm becomes
`Self::UpdateColloscopeConfig(v, _) => new_config.colloscope_config = v.clone()`)
and, after the whole-struct `Update` has been issued, multiplexes the map:

```rust
        if let Self::UpdateColloscopeConfig(_, forced) = self {
            // Ops-level address check, like the balancing one: it decides
            // whether there is an op to issue at all.
            for slot_id in forced.keys() {
                if session
                    .get_data()
                    .get_inner_data()
                    .params
                    .slots
                    .find_slot(*slot_id)
                    .is_none()
                {
                    return Err(ExportConfigUpdateError::InvalidSlotId(*slot_id));
                }
            }

            // The map is the desired table; issue one elementary op per row
            // that differs from what the session holds. Read on the session:
            // in a composite, the table to diff is the one the previous ops
            // left behind.
            let current = session
                .get_data()
                .get_inner_data()
                .params
                .export_orientations
                .slots
                .clone();
            let mut changes: Vec<(SlotId, Option<TextOrientation>)> = current
                .keys()
                .filter(|slot_id| !forced.contains_key(slot_id))
                .map(|slot_id| (slot_id, None))
                .collect();
            changes.extend(
                forced
                    .iter()
                    .filter(|(slot_id, orientation)| current.get(slot_id) != Some(*orientation))
                    .map(|(slot_id, orientation)| (*slot_id, Some(*orientation))),
            );
            for (slot_id, orientation) in changes {
                let result = session
                    .apply(
                        collomatique_state_colloscopes::Op::ExportConfig(
                            ExportConfigOp::SetSlotOrientation(slot_id, orientation),
                        ),
                        self.get_desc(),
                    )
                    .expect("SetSlotOrientation on a live slot should never fail");
                assert!(result.is_none());
            }
        }
        Ok(())
```

The address check runs before the whole-struct `Update` is issued, so a
refused op leaves the session untouched. `get_desc` keeps its existing French
label for the variant.

Every construction site of `UpdateColloscopeConfig` changes in this phase,
so the workspace compiles:

- `gtk4/src/editor/export_panel.rs`: the panel does not know the slots yet,
  so `ExportPanelInput::Update` gains the `ExportOrientations` clone now (the
  three other params follow in phase 6), and both `ColloscopeConfigAccepted`
  and `RestoreDefaultColloscopeConfigClicked` pass
  `self.export_orientations.slots.iter().map(|(id, o)| (id, *o)).collect()`
  — the current table, so a config-only edit changes no row until phase 6
  gives the dialog its rows.
- `python/src/collections/export_config.rs`: `set_colloscope_config` passes
  the current table the same way until phase 5 reads it off the value class.
- The ops test table (`every_variant_patches_its_own_field_and_leaves_the_rest_alone`)
  and the property-tests generator pass an empty map on their empty
  documents.

### 4.2 Tests, `colloscopes/ops/src/export_config.rs` test module

The module doc says an empty document suffices; that stays true for the
struct half. The new tests build one subject (`1..=2` groups), one teacher
and two slots through the ops path (`test_utils.rs`):

- `update_colloscope_config_installs_the_forced_map_in_one_history_entry`:
  apply with `{a: Horizontal, b: Vertical}`, assert the table and no warnings;
  apply with `{b: Vertical}` and the same config, assert `a` is gone and `b`
  untouched; undo once and assert both rows of the first map are gone.
- `update_colloscope_config_with_an_unchanged_map_issues_no_slot_op`: the
  same map twice leaves the history with the struct update only (compare the
  backward op list, or the table identity before and after).
- `update_colloscope_config_refuses_a_dead_slot`: a removed id yields
  `ExportConfigUpdateError::InvalidSlotId`, config and table untouched.
- `deleting_a_slot_clears_its_forced_orientation`: through
  `SlotsUpdateOp::DeleteSlot`, the warnings carry
  `Fix::ClearSlotExportOrientation` and the French text names the slot.

### 4.3 `colloscopes/property-tests/tests/property_update_ops.rs`

The `UpdateColloscopeConfig` arm of `gen_export_config` draws a map over zero
to three existing slot ids, picked the way the slots generator picks them,
with a random `TextOrientation` each.

### 4.4 `colloscopes/python/src/errors.rs`

The comment above `ExportConfig => ExportConfigError` says the error enum is
empty; it is no longer. Reword: one variant today, `InvalidSlotId`, reachable
from `set_colloscope_config` with a stale slot handle in `slot_orientations`.

### 4.5 Verification

`cargo test --workspace` once.

### 4.6 As landed (commit `15324e84`)

Phase 4 is done as planned, with these differences:

- In `apply_to_session`, the table is borrowed from the session, not
  cloned: the list of changes is collected before the first op is issued,
  so the borrow ends in time.
- The ops tests build their document with `UpdateOp::apply` (subject,
  teacher, two slots), not with a helper in `test_utils.rs`.
- The history test undoes **twice**, not once. After two updates, one undo
  brings back the first map; the second undo removes both of its rows at
  once, which is what shows the map is one history entry.
- The unchanged-map test reads the op count of the undone entry
  (`undo().inner().len() == 1`).
- Two mutation checks were run and reverted: rewriting unchanged rows turns
  the unchanged-map test red; skipping row removals turns the history test
  red.
- The gtk4 model stores the `ExportOrientations` in a new
  `export_orientations` field (initialised with `Default::default()`), and
  `editor.rs` sends the clone.
- Doc comments that said the export config family cannot be refused were
  reworded: the Anonymize comment in `python/src/errors.rs` (it began with
  "Same:"), the module doc of `python/src/collections/export_config.rs`,
  and the doc of `gen_anonymize` in the property tests (it pointed at
  `gen_export_config` as a family with no address).
- The property-test generator has no `invalid` branch for the new address:
  it never draws a dead slot id.

The workspace suite is green (1837 passed, 0 failed).

---

## Phase 5 — Python

### 5.1 `colloscopes/python/src/values.rs`

A `TextOrientation` pyclass on the `Orientation` template (`frozen, eq, hash,
from_py_object`, members `HORIZONTAL`/`VERTICAL`, `__repr__` spelling
`TextOrientation.VERTICAL`, `__str__` the French word « Horizontal » /
« Vertical », `from_model`/`to_model` as matches), registered next to
`m.add_class::<Orientation>()?`.

### 5.2 `colloscopes/python/src/data.rs` and `data.py`

`ExportColloscopeConfigData` gains the map, so the value class mirrors the op
payload one to one:

```python
    extra_colors: dict[str, Color] = field(default_factory=dict)
    slot_orientations: dict[Slot | SlotId, TextOrientation] = field(default_factory=dict)
```

with a docstring paragraph: the slots whose cells are forced horizontal or
vertical in the colloscope sheet; a slot absent from the dict follows its
subject's default, vertical when the subject allows several groups per colle,
horizontal otherwise. Keys take handles and ids interchangeably; `to_data()`
fills them with ids, like every entity-keyed dict of this API.

In `data.rs`, the value's model type becomes a pair
`(export_config::ColloscopeConfig, BTreeMap<SlotId, TextOrientation>)`:
`from_py` reads the dict with `entity_dict::<Slot, ..>` (a helper
`text_orientation(site, name, obj)` on the `orientation` template, message
"{field} is a TextOrientation, and {value} is not one"); `to_py` writes it
from the document's table. `ExportConfigData` carries it through
`colloscope_config`, so `DocumentData` needs no new field and
`doc.snapshot()` is complete; `DocumentData::from_py` installs the table into
`params.export_orientations.slots`. That replaces the phase-1 placeholder
(see 1.10). Old:

```rust
                balancing: balancing::Balancing {
                    global: global_balancing,
                    subjects: subject_balancing,
                },
                export_orientations: Default::default(),
            },
```

New: the field is built from the map read out of `export_config`'s
`colloscope_config`, with the same `.into_iter().collect()` as
`subject_balancing`. Until this is done, a whole-document write from Python
erases every forced row, which becomes reachable from phase 2 on (files carry
rows). So this placeholder must not survive phase 5.

`collections/export_config.rs`: `set_colloscope_config` passes the value's
map to `UpdateColloscopeConfig`; `to_data` fills it from the table. One new
read-only member on the `Balancing::options_for` template:
`orientation_for(slot) -> TextOrientation`, the resolved value through
`ExportOrientations::resolved` with the slot's subject; a stale handle raises
`StaleHandleError`.

`data.py` imports `TextOrientation` in the rust-classes import list.
`docs/python/new_api_design.md`: `TextOrientation` joins the value-class
list; the `doc.export_config` view row (line ~254) mentions `orientation_for`;
the §9.4 export paragraph mentions the map on the colloscope value.

### 5.3 `colloscopes/python/tests/module.rs`

- `set_colloscope_config` with two forced slots, then `to_data()` reads both
  back with ids, `orientation_for` resolves the third slot to its subject's
  default, a second call with one slot removes the other row, one undo
  reverts the whole call.
- A stale slot handle as a key raises the export-config error; a value that is
  not a `TextOrientation` is refused with the exact message.
- `doc.snapshot()` carries the map inside `export_config.colloscope_config`
  and a round trip through `DocumentData` restores it.

### 5.4 Verification

`cargo test --workspace` once. Then, with a small script the user runs
(`--python-file`), force `VERTICAL` on one slot of a one-group subject and
`HORIZONTAL` on one slot of a two-group subject, export, and open the file:
the end-to-end check of phase 3.

### 5.5 As landed (commit `d9ccbb61`)

Phase 5 is done, with these differences:

- **Stale slot key.** A slot key goes through `argument::<Slot>` like every
  other entity key, so a dead one raises `StaleHandleError` while the value is
  read, before any op is built. The op's `InvalidSlotId` is unreachable from
  Python; the comment in `python/src/errors.rs` says so now.
- **Reading the dict.** `entity_dict` needs a `Value` for its entries, and a
  bare `TextOrientation` has none. So `entity_dict` now calls a new
  `entity_dict_with`, which takes a reader function; `slot_orientations` in
  `data.rs` uses it. There is no `text_orientation` field helper.
- **Error message.** « an ExportColloscopeConfigData's slot_orientations holds
  TextOrientation values, and 'vertical' is not one », the wording of the
  time-slot lists, since the value sits in a dict, not in a field.
- **Model types.** `SlotOrientations = BTreeMap<state SlotId,
  TextOrientation>` in `data.rs`. Both `ExportColloscopeConfigData` and
  `ExportConfigData` have a `(config, SlotOrientations)` pair as model; the
  helper `forced_orientations` copies the table out. The existing
  `the_export_configuration_comes_back_detached` test compares with
  `(…, BTreeMap::new())` (its fixture has no slots).
- **`doc.export_xlsx(path, config)`.** Not in the plan: its `ExportConfigData`
  now carries the dict, and the export uses it for that call only, in the
  cloned `InnerData`. No test covers this.
- **No getter on the view.** `doc.export_config.colloscope_config` has no
  `slot_orientations` getter; only its `to_data()` shows the dict.
- **Tests.** The new test
  `the_forced_text_orientations_are_written_through_the_colloscope_value`
  (script `export_orientations.py`) runs on a copy of hogwarts, which has
  subjects with one group and with four. A deleted slot stands in for the
  stale handle. The snapshot fixture `snapshot_document` forces
  `slot(72)` horizontal, and `document_data.py` checks the dict holds
  `SlotId` keys and `TextOrientation` values; the whole-tree assertion covers
  the round trip. Mutation check: putting the `Default::default()`
  placeholder back turns `the_snapshot_holds_the_whole_document` red.
- **Docs.** `TextOrientation` joins the leaf-value list in §2,
  the `doc.export_config` row names `params.export_orientations` and
  `orientation_for`, and §9.4 has a paragraph on the dict.

The workspace suite is green (1838 passed, 0 failed). The manual export
check of 5.4 has not been run.

---

## Phase 6 — the GUI

### 6.1 `colloscopes/gtk4/src/editor.rs` and `export_panel.rs` — feed the params

`ExportPanelInput::Update` already carries the `ExportOrientations` clone
since phase 4; it now grows the three params the dialog needs to list the
slots, on the `SlotPairingsInput::Update` template:

```rust
    Update(
        export_config::ExportConfig,
        Option<PathBuf>,
        BTreeSet<String>,
        collomatique_state_colloscopes::subjects::Subjects,
        collomatique_state_colloscopes::teachers::Teachers,
        collomatique_state_colloscopes::slots::Slots,
        collomatique_state_colloscopes::export_orientations::ExportOrientations,
    ),
```

`editor.rs` (`send_msg_for_interface_update`, the export-panel send around
line 625) passes the four clones. The panel model stores them. The two
`#[watch]` conditions of the colloscope section (the « (modifié) » label
around line 209 and the restore button's `set_sensitive` around line 224)
become
`model.export_config.colloscope_enabled && (model.export_config.colloscope_config != ColloscopeConfig::default() || !model.export_orientations.slots.is_empty())`.

### 6.2 `export_panel.rs` — the three handlers

`EditColloscopeConfigClicked` sends
`DialogInput::Show(config, annotations, subjects, teachers, slots, export_orientations)`.

`ColloscopeConfigAccepted` carries the dialog's full forced map and emits the
one op, as it always did. Since phase 4 (old):

```rust
            ExportPanelInput::ColloscopeConfigAccepted(config) => {
                if self.export_config.colloscope_config == config {
                    return;
                }
                let forced = self.export_orientations.slots.iter().map(|(id, o)| (id, *o)).collect();
                sender.output(ExportPanelOutput::UpdateExportConfig(
                    collomatique_ops::ExportConfigUpdateOp::UpdateColloscopeConfig(config, forced),
                )).unwrap();
            }
```

New:

```rust
            ExportPanelInput::ColloscopeConfigAccepted(config, forced) => {
                let current: BTreeMap<_, _> =
                    self.export_orientations.slots.iter().map(|(id, o)| (id, *o)).collect();
                if self.export_config.colloscope_config == config && current == forced {
                    return;
                }
                sender.output(ExportPanelOutput::UpdateExportConfig(
                    collomatique_ops::ExportConfigUpdateOp::UpdateColloscopeConfig(config, forced),
                )).unwrap();
            }
```

`RestoreDefaultColloscopeConfigClicked` emits
`UpdateColloscopeConfig(ColloscopeConfig::default(), BTreeMap::new())`: one
op that resets the sheet and clears every override.

### 6.3 `export_panel/colloscope_config_dialog.rs` — the per-slot rows

Two factory levels on the `associations_display.rs` template (`PeriodEntry`
holding a `FactoryVecDeque<SubjectEntry>` on an `adw::PreferencesGroup`):

- `SubjectOrientationGroup` (`ParentWidget = gtk::Box`): root
  `adw::PreferencesGroup` titled `format!("Orientation des colles : {}", subject_name)`,
  `set_margin_all: 5`, `set_hexpand: true`, holding an inner
  `FactoryVecDeque<SlotOrientationEntry>` launched on the group with
  `#[local_ref]`. Init data: `subject_name` and the ordered
  `Vec<SlotOrientationEntryData>` of its slots.
- `SlotOrientationEntry` (`ParentWidget = adw::PreferencesGroup`): root
  `adw::ComboRow`, title from
  `collomatique_ui_text::rendering::render_slot_in_subject(&teachers, &slots, slot_id)`
  (the list is grouped by subject, so the subject is not repeated). Data:

```rust
#[derive(Debug, Clone, PartialEq)]
struct SlotOrientationEntryData {
    slot_id: collomatique_state_colloscopes::SlotId,
    title: String,
    default: TextOrientation,
    value: Option<TextOrientation>,
}
```

  Model list and index mapping, in the `mandatory_orientation_to_selected`
  style:

```rust
fn generate_model(default: TextOrientation) -> gtk::StringList {
    let default_label = match default {
        TextOrientation::Horizontal => "Par défaut (horizontal)",
        TextOrientation::Vertical => "Par défaut (vertical)",
    };
    gtk::StringList::new(&[default_label, "Horizontal", "Vertical"])
}

fn value_to_selected(value: Option<TextOrientation>) -> u32 {
    match value {
        None => 0,
        Some(TextOrientation::Horizontal) => 1,
        Some(TextOrientation::Vertical) => 2,
    }
}

fn selected_to_value(selected: u32) -> Option<TextOrientation> {
    match selected {
        0 => None,
        1 => Some(TextOrientation::Horizontal),
        2 => Some(TextOrientation::Vertical),
        _ => panic!("Invalid selection for slot text orientation"),
    }
}
```

  The `#[track(self.should_redraw)]` / "ignore the messages a redraw
  generates" guard is copied from `SubjectEntry::update`. Output
  `SlotOrientationOutput::Update(SlotId, Option<TextOrientation>)`, forwarded
  by the group and then by the dialog into
  `DialogInput::UpdateSlotOrientation(SlotId, Option<TextOrientation>)`.

Dialog model additions:

```rust
    subjects: collomatique_state_colloscopes::subjects::Subjects,
    teachers: collomatique_state_colloscopes::teachers::Teachers,
    slots: collomatique_state_colloscopes::slots::Slots,
    // What the document holds, to diff against on Accept.
    export_orientations: collomatique_state_colloscopes::export_orientations::ExportOrientations,
    // Working copy, one entry per slot of the document.
    orientation_state: BTreeMap<collomatique_state_colloscopes::SlotId, Option<TextOrientation>>,
    subject_groups: FactoryVecDeque<SubjectOrientationGroup>,
```

`DialogInput::Show(..)` stores the four, seeds `orientation_state` from
`slots.all_slots()` and `export_orientations.forced(id)`, and refills
`subject_groups` with `crate::tools::factories::refill_vec_deque`: one group
per `(subject_id, subject)` of `subjects.ordered_subject_list` whose
`slots.slots_for_subject(subject_id)` is `Some`, rows in slot order, `default`
from `TextOrientation::default_for_subject(subject)`. A subject capped at one
group still lists its slots (the user may force vertical).

`DialogInput::UpdateSlotOrientation(slot_id, value)` writes
`orientation_state`. `DialogInput::Accept` hands back the full forced map,
the rows whose working value is `Some`:

```rust
                    let forced: BTreeMap<_, _> = self
                        .orientation_state
                        .iter()
                        .filter_map(|(slot_id, value)| value.map(|o| (*slot_id, o)))
                        .collect();
                    sender
                        .output(DialogOutput::Accepted(self.config.clone(), forced))
                        .unwrap();
```

`DialogOutput::Accepted(ColloscopeConfig, BTreeMap<SlotId, TextOrientation>)`.
The `export_orientations` field of the dialog model is then only needed to
seed the working copy on Show; the diff lives in `ops/`.

In the `view!`, the groups' `gtk::Box` goes after the
« Couleurs des annotations » group:

```rust
                        #[local_ref]
                        subject_groups_widget -> gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 10,
                        },
```

### 6.4 Verification

`cargo test --workspace` once (compile check for gtk4 plus the unchanged
suites). Then, in the application, the user walks through:

1. Open a document with a one-group subject and a two-group subject. Open the
   colloscope sheet configuration: one group per subject, one drop list per
   slot whose first choice reads « Par défaut (horizontal) » or
   « Par défaut (vertical) » according to the subject.
2. Force one slot each way, validate: one history entry
   « Modifier l'orientation des colles dans l'export »; the section shows
   « (modifié) ». Change the sheet name and an orientation in the same visit:
   still one entry, and one undo reverts both.
3. Undo: the export panel is the one shown, the values revert.
4. Delete a forced slot in the Créneaux tab: the warning dialog lists
   « L'orientation d'export du créneau … prendra la valeur par défaut » with the
   slot's other consequences; confirm, then undo restores the row.
5. Export: forced cells and defaults render as expected, rows auto-fit.
6. « Restaurer les valeurs par défaut »: every override cleared, marker off.
7. Save, reopen: the values are back; save a document with no override and
   confirm the file has no `SlotExportOrientations` entry.

### 6.5 As landed (commit `8ec5f395`)

Phase 6 is done as planned, with these differences:

- `SlotOrientationEntry` has no `should_redraw` guard. The dialog refills
  `subject_groups` on every `Show`, so a row is always built fresh and
  never receives an update in place; the guard would never run. Instead,
  `update` ignores a selection equal to the row's current value. If GTK
  fires the notify while the row is being built, the last message still
  carries the right value.
- The dialog model stores neither the subjects, teachers and slots nor the
  `ExportOrientations`: they are only read inside `Show`, and fields that
  are never read would warn. The model gains only `orientation_state` and
  `subject_groups`.
- `SubjectOrientationGroup` has a vertical `gtk::Box` as root, holding the
  `adw::PreferencesGroup` through `#[local_ref]`, the way `PeriodEntry`
  does in `associations_display.rs`. The group has no input enum of its own:
  its `Input` and `Output` are both `SlotOrientationOutput`, and `update`
  passes the message on.
- The rows set `set_use_markup: false`, like `ExtraColorEntry`, so a
  teacher name holding `&` or `<` shows as written.

The workspace suite is green (1838 passed, 0 failed). The walk-through of
§6.4 in the application has not been run.
