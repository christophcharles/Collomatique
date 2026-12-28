# TODO: Audit period split/merge (`CutPeriod` / `MergeWithPreviousPeriod`) for `incompats.overrides`

`CutPeriod` and `MergeWithPreviousPeriod` in `colloscopes/ops/src/general_planning.rs`
were written when `PeriodRefSite` (`colloscopes/state-colloscopes/src/refs.rs`)
had 7 variants. When `PeriodRefSite::IncompatOverride` was added as the 8th
variant, neither operation was updated.

A full check of `PeriodRefSite` and `InnerData` confirms that `IncompatOverride`
is the **only** missing period-keyed reference (the other 7 sites —
`WeekPeriodFk`, `SubjectExcludedPeriods`, `StudentExcludedPeriods`,
`PairingRuleExcludedPeriods`, `SlotPairingRuleExcludedPeriods`,
`AssignmentsKey`, `AssociationEntry` — are already handled, and no other field
in `InnerData` is keyed by `PeriodId`). Both GTK4 and Python delegate directly
to `GeneralPlanningUpdateOp`.

## What needs fixing in `colloscopes/ops/src/general_planning.rs`

### 1. `CutPeriod`
- Copy all `incompats.overrides` entries on `period_id` onto `new_id` via
  `IncompatOp::SetOverride(new_id, student_id, incompat_id, Some(level))`.
- **Ordering constraint:** this must run **after** copying `assignments`
  (`AssignmentOp::SetRow`) to `new_id`, because
  `Convergence::IncompatOverrideStudentNotAssigned` requires the student to be
  enrolled in the incompatibility's subject on `new_id`.

### 2. `MergeWithPreviousPeriod` / `drop_material_the_previous_period_repeats`
- Update the stale doc comment claiming `PeriodRefSite` has seven variants.
- Silently drop every override on `merged` that `previous` repeats identically
  (`overrides.get(&(previous, student, incompat)) == Some(level)`), via
  `IncompatOp::SetOverride(merged, student, incompat, None)`.
  - Note: overrides are stored verbatim even when equal to `incompat.level`, so
    comparing exact stored `Option<IncompatLevel>` (not resolved `level_for`)
    preserves verbatim semantics — an explicit override on `merged` with no
    override on `previous` should still warn because losing it changes behavior
    if the default level is later edited.
- **Ordering trap with `assignments` clearing:**
  `drop_material_the_previous_period_repeats` currently clears covered
  assignment rows (`AssignmentOp::SetRow(merged, subject_id, empty)`) with the
  stale comment *"Both predicates that read a row need the row to be there."*
  Since `Convergence::IncompatOverrideStudentNotAssigned` reads assignment rows,
  clearing `(merged, subject_id)` now cascades `Fix::ClearIncompatOverride` for
  any remaining override on `merged` belonging to `subject_id`:
  1. Silent removal of repeated overrides **must run before** clearing covered
     assignment rows; otherwise repeated overrides are cascade-deleted with a
     spurious warning before they can be dropped silently.
  2. Check the warning-order subtlety for a *non-repeated* override on `merged`
     whose assignment row *is* covered by `previous`: clearing that row in
     `drop_material_the_previous_period_repeats` fires
     `Fix::ClearIncompatOverride` early (before `DeletePeriodAndWeeks` emits any
     remaining `PeriodRefSite` fixes). Decide whether to keep that or preserve
     strict canonical `PeriodRefSite` warning order, and update the stale
     comment on `AssignmentOp::SetRow`.

### 3. Prevent future drift
- Add a compile-time exhaustive `match` on `PeriodRefSite` (with no `_ =>`
  catchall) in `general_planning.rs` (for both `CutPeriod` and
  `drop_material_the_previous_period_repeats`, or a shared compile-time guard)
  so adding a future `PeriodRefSite` variant fails to compile until split and
  merge account for it.

## Regression tests to add

- **`colloscopes/ops/src/general_planning.rs`:**
  - `CutPeriod` copies `incompats.overrides` to the new tail period (including
    verbatim overrides equal to the incompatibility's default level) with 0
    warnings and matches `expected_document`.
  - `MergeWithPreviousPeriod` silently drops identical overrides shared by
    `previous` and `merged` (0 warnings, **including** when `previous` covers
    `merged`'s assignment rows) and emits `Fix::ClearIncompatOverride` only for
    overrides present solely on `merged` or differing in `IncompatLevel` between
    `previous` and `merged`.
  - `DeletePeriodAndWeeks` emits `Fix::ClearIncompatOverride` when the removed
    period has overrides.
- **`colloscopes/ops/tests/general_planning_content.rs`:**
  - Include an `IncompatOverride` in `cutting_a_period_preserves_tail_colloscope_and_pattern`
    so the `CutPeriod` -> `MergeWithPreviousPeriod` silent round-trip test
    guards overrides end to end.
