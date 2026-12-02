# Soft and non-enforced incompatibilities — roadmap

**This is a temporary document.** It exists to organise the work and it
will be deleted when the feature lands. **Nothing in the code may reference
it**: no comment, no doc-comment, no test name, no commit message that says
"see the roadmap". If the code needs to explain something, it explains it in
place.

All design questions are **Settled**. Out-of-scope follow-ups live in
`docs/todos/todo_incompat_cell_quick_action.md` and
`docs/todos/todo_incompat_level_colours.md`.

---

## 1. The goal

Today an incompatibility is **hard**: a registered student can never have an
interrogation inside its windows. Sometimes that is impossible to satisfy.
The teacher then wants:

1. to relax the incompat — either **soft** (the solver avoids violations but
   may accept some) or **not enforced** (the solver ignores it);
2. to *see* every violation anyway, so the student can go and negotiate with
   the teacher, case by case: a coloured cell in the GUI sheet, a coloured
   cell in the xlsx export, and a Python query for custom scripts.

Three levels:

```rust
pub enum IncompatLevel {
    Hard,        // today's behaviour, the default
    Soft,        // a penalty in the objective
    NotEnforced, // no constraint at all, but still reported
}
```

The level exists **per incompat** (a default) and **per `(period, student,
incompat)`** (an override). Absent override = the incompat's default. Absent
default = `Hard`. So a file that never touches this feature behaves exactly
as today.

Example. "Allemand" has one incompat "cours d'allemand, mardi 14h–16h".
Its default is `Soft`. On Period 1, Marie has an override `NotEnforced`
because she already agreed with her teacher to skip the last 30 minutes
during that period. Paul has no override, so he gets `Soft`. On Period 2,
conditions may differ and can be adjusted independently. Everyone not
registered to "Allemand" on a given period is not concerned on that period.

---

## 2. What the code does today

Facts, with paths, so the steps below can be checked against the code.

**State.** `colloscopes/state-colloscopes/src/incompats.rs:27-60` —
`Incompatibility { subject_id, name, slots, minimum_free_slots,
week_pattern_id }`. There is **no student list**. The affected students are
derived: everyone assigned to `subject_id` on that period
(`Assignments::students(period, subject)`). Currently nothing in the
document references an `IncompatId` (`refs.rs:261-266` says so), so ops'
`DeleteIncompat` has no cascade arm and Python's `referenced_by()` is
hard-wired to "never". This feature **changes that deliberately** (see §3.1).

**Model.** `colloscopes/constraints-colloscopes/src/misc/incompats.rs` emits
hard rows, all `Level1(Structural)`:

- *saturated* (`minimum_free_slots == slots.len()`, every window must stay
  free): for each window, for each interrogation slot overlapping it,
  `StudentAtInterrogation { student, slot, week } ≤ 0`;
- *non-saturated*: `Σ_idx StudentNotAtIncompatSlot { student, incompat,
  idx, week } ≥ minimum_free_slots`, where `StudentNotAtIncompatSlot` is a
  reified "no overlapping slot is occupied" (`extras.rs:603-673`).

The geometry — "which slots could this student be sitting at, during this
window, on this week" — is `overlapping_interrog_slots` in
`extras.rs:256-284`. It is `pub(crate)` and it is walked **twice**, once in
`misc/incompats.rs` and once when the extra is declared in `extras.rs`.

**Soft constraints elsewhere.** Every soft family goes through
`merge_objectified_weighted` (`helpers.rs:97`) with the single constant
`weights::BASE = 100.0` (`weights.rs:20`). Slot cost is the one objective
term written directly on variables: `misc/interrogation_cost.rs:33-45`
(`with_minimize(1.0, Σ cost · InterrogationHasGroups)`).

**Blame.** `ConstraintDesc` tiers are a *reporting* order, not a relaxation
mechanism. `minimal_blame()` lists violated hard rows. An objectified row is
not a constraint anymore, so **a soft violation never appears in the blame
dialog**. The `IncompatSaturated` / `IncompatNonSaturated` descs also carry
no `SlotId`, so even a hard violation cannot be mapped to a grid cell today.

**Surfaces.**

- GUI incompat dialog: `colloscopes/gtk4/src/editor/incompats/incompat_params.rs`.
- GUI incompat page, one section per subject: `editor/incompats.rs:144-175`.
- GUI sheet cell: `editor/colloscope/colloscope_display.rs:419-495`,
  `WeekColumn::bind`. No per-cell colouring exists anywhere in the sheet.
- GUI student × subject checkbox matrix per period (the widget to copy):
  `editor/assignments.rs` + `editor/assignments/assignments_display.rs`, on
  `tools/dynamic_column_view.rs`.
- xlsx: `colloscopes/xlsx/src/colloscope_sheet.rs:335-378`, one `Format`
  per cell, background from the `week_bg` closure at `:154-172`.
- Python export script: `scripts/custom_export_xlsx.py:674-688`, same hook.
- Python API: `colloscopes/python/src/collections/incompats.rs` (handle +
  `IncompatData`), and the document-level predicates in
  `python/src/document.rs:647-667` (`is_interrogation_possible`).
- ops: `colloscopes/ops/src/incompatibilities.rs`
  (`AddNewIncompat` / `DeleteIncompat` / `UpdateIncompat`).
- Storage: `colloscopes/storage/src/format/incompatibilities.rs`. Spec 3 has
  **not shipped** in any release tag (`v0.1.0-alpha.4` is spec 2), so new
  blocks join spec 3 with no bump. The recipe commit for a spec-3 sidecar
  block is `a06c37ee`.

Aside, found while reading, not part of this work: nothing validates
`minimum_free_slots ≤ slots.len()`. With `m > k` the non-saturated row is
unconditionally infeasible.

---

## 3. The design

### 3.1 State, references, invariants, and resolution

`Incompatibility` gains the default level:

```rust
pub struct Incompatibility {
    pub subject_id: SubjectId,
    pub name: String,
    pub slots: Vec<SlotWithDuration>,
    pub minimum_free_slots: NonZeroU32,
    pub week_pattern_id: Option<WeekPatternId>,
    // new:
    pub level: IncompatLevel, // default: Hard
}
```

Per-period student overrides live in a **separate table** on `Incompats`
(mirroring `GroupLists { group_list_map, subjects_associations }`), keyed by
`(PeriodId, StudentId, IncompatId)`:

```rust
pub struct Incompats {
    pub incompat_map: Table<IncompatId, Incompatibility>,
    pub overrides: Table<(PeriodId, StudentId, IncompatId), IncompatLevel>,
}
```

One resolution function answers "what level applies to this student on this
period for this incompat". Everything else calls it:

```rust
impl Incompats {
    pub fn level_for(
        &self,
        period: PeriodId,
        student: StudentId,
        incompat: IncompatId,
    ) -> Option<IncompatLevel> {
        let base = self.incompat_map.get(&incompat)?.level;
        Some(self.overrides.get(&(period, student, incompat)).copied().unwrap_or(base))
    }
}
```

**Why a separate table with full references and cascades (Settled):**
Making overrides reference `IncompatId`, `PeriodId`, and `StudentId` — and
enforcing enrollment — gives the user immediate cascade warnings whenever a
deletion or unenrollment would silently drop an exception, so accidental
edits can be cancelled right away instead of discovering a forgotten
override later.

**References (`refs.rs`):**
- `IncompatId` becomes referenced for the first time: new `IncompatRefSite::OverrideEntry { period, student }`, `Reference::Incompat`, `RefVisitor::incompat_ref`, `InnerData::references_to_incompat`.
- `PeriodRefSite::IncompatOverride { student, incompat }`.
- `StudentRefSite::IncompatOverride { period, incompat }`.

**Invariants (`invariants.rs`):**
- Dangling FKs on all three key components (`period`, `student`, `incompat`).
- One `Convergence` invariant: `IncompatOverrideStudentNotAssigned { period, student, incompat }` — `student` must be assigned to `(period, incompat.subject_id)` in `Assignments`.
  - Because `Assignments` already enforces that `incompat.subject_id` runs on `period` and that `student` is present on `period`, this single predicate covers unenrollment, period exclusion on student or subject, and changing `incompat.subject_id`.
  - Deliberately **not** coupled to `incompat.week_pattern_id`: an override on a period where the incompat's week pattern has no active week stays legal (and simply has no effect on that period), so editing a week pattern never wipes overrides.

**Resolution & cascade (`resolution.rs`, `ops`):**
- Elementary op: `IncompatOp::SetOverride(PeriodId, StudentId, IncompatId, Option<IncompatLevel>)`.
- Single fix variant: `Fix::ClearIncompatOverride { period, student, incompat }` (carrying all three coordinates in the op, so every arm is a plain presence check), with French warning text in `ops/src/warning_text.rs`.
- `DeleteIncompat` now runs the cascade (warning when overrides are cleared).
- New ops variant: `IncompatibilitiesUpdateOp::SetStudentLevel(PeriodId, StudentId, IncompatId, Option<IncompatLevel>)` — undo label `"Modifier une exception d'incompatibilité"`. Rejects unknown ids or a student not assigned to `(period, incompat.subject_id)`.
- Python's `incompat.referenced_by()` becomes real and reports override entries.

### 3.2 The model

Both builders (`misc/incompats.rs` and the declaration loop in `extras.rs`)
keep the same iteration (which already has `period_id`, `student`, and
`incompat_id` in hand!) and add one `match level_for(period_id, student, incompat_id)`.

`Hard` — unchanged.

`NotEnforced` — emit nothing. The declaration loop in `extras.rs` may stay
as it is: extras are registered lazily (the definition closure runs only
when the variable is referenced), so a declared-but-unused extra is
harmless. The dangerous direction is used-but-undeclared, and nothing here
creates it.

`Soft`, saturated case — a cost straight on the variable, no penalty
variable. The hard row `x ≤ 0` would objectify into `λ ≥ x, λ ≥ 0,
minimise λ`, and at the optimum `λ = x`: pure overhead. So:

```rust
// misc/incompats.rs, saturated branch, Soft
let x = LinExpr::var(extra_var(ExtraVarName::StudentAtInterrogation { student, slot, week }));
soft_expr = soft_expr + crate::weights::BASE * x;
// ... at the end of build():
bundle.with_minimize(1.0, soft_expr)
```

This is exactly the `interrogation_cost.rs` pattern: a cost on using a slot
inside the window, counted per student.

`Soft`, non-saturated case — one non-negative integer *excess* variable per
`(student, incompat, week)`, and a cost on it. "Excess" = occupied windows
beyond the allowed `k − m` = `m − Σ free`, clipped at zero:

```rust
// new extra
ExtraVarName::IncompatExcess { student, incompat, week }

// rows
//   excess ≥ m − Σ_idx StudentNotAtIncompatSlot { student, incompat, idx, week }
//   excess ≥ 0
// objective
//   minimise BASE · excess
```

Example: incompat with 3 windows, `minimum_free_slots = 2`. Marie sits in
windows 1 and 2. `Σ free = 1`, so `excess ≥ 2 − 1 = 1`. She pays `BASE`. If
she sits only in window 1, `Σ free = 2`, `excess = 0`, no cost.

This is what `objectify_weighted_sum` would emit too, minus one wrapper
variable and one equality row per key. Writing it by hand is ten lines and
gives the excess an honest name.

The weight stays `weights::BASE`. User-settable weights are
`docs/todos/todo_soft_constraint_weights.md`, a separate later job.

Why not count interrogations instead of windows? A window can hold two
interrogations (two subjects at different times inside it). The hard rule
counts *windows*, so the soft rule must count the same thing.

### 3.3 The violation predicate

One function, defined in `state-colloscopes`, used by the GUI, the xlsx
exporter, the export script and Python. This follows the rule already
written for `is_interrogation_possible` (`python/src/document.rs:654-658`):
the API exposes *the model's own definition*, never a second copy.

To make that true, the geometry moves down: `all_interrog_slots`,
`overlapping_interrog_slots` and `weeks_for_week_pattern` leave
`constraints-colloscopes/src/extras.rs` for `state-colloscopes`, and the
model builder calls them from there. Pure move, no behaviour change.

Then, on the document (parameters + colloscope):

```rust
pub struct IncompatViolation {
    pub student: StudentId,
    pub incompat: IncompatId,
    pub level: IncompatLevel, // resolved for (week's period, student, incompat)
}

/// Every (student, incompat) pair this cell puts in violation.
/// Reports at **every** level, `NotEnforced` included.
pub fn incompat_violations(&self, slot: SlotId, week: WeekId) -> Vec<IncompatViolation>
```

Semantics per case:

- *saturated*: the cell's interrogation overlaps a window of the incompat,
  and the student is in one of the cell's groups → violation.
- *non-saturated*: for that student and week, count the windows with no
  interrogation. If that count is below `minimum_free_slots`, **every**
  overlapping cell of that student that week is a violation. Nobody can say
  which one is "the wrong one"; the teacher sees "one of these has to move".

Example, 3 windows, `minimum_free_slots = 2`, Marie in windows 1 and 2:
both cells are coloured. Marie only in window 1: nothing is coloured.

Two consequences worth stating:

- this predicate is the **only** channel that reports soft violations (see
  §2, blame), so it is a first-class piece, not a display nicety;
- it is pure data, no model build. But the sheet display rebuild is already
  ~150 ms and runs often, so the GUI computes it **once per rebuild** into
  the per-cell payload, never inside `bind`.

### 3.4 Storage — spec 3, no bump

Two independent spec-3 sidecar blocks (`needed_entry: true`, canonically
absent when empty), leaving the frozen `Incompatibilities` block untouched:

1. **`IncompatLevels`** — one row per incompat whose default level ≠ `Hard`.
   Decode merges into the `Incompatibility` records; encode splits it out.
   ```json
   "IncompatLevels": [
     { "incompat_id": 3, "level": "soft" }
   ]
   ```
   Decode checks: `incompat_id` exists, no duplicate `incompat_id`, `level`
   is valid (not `"hard"`? or any valid level — check canonical-absent rule
   when implementing step 2).

2. **`IncompatOverrides`** — flat list of per-period student overrides:
   ```json
   "IncompatOverrides": [
     { "period_id": 1, "student_id": 12, "incompat_id": 3, "level": "not_enforced" }
   ]
   ```
   Decode checks (mirroring `invariants.rs` so `Data::from_inner_data` never
   panics): `period_id`, `student_id`, and `incompat_id` exist; `(period_id,
   student_id, incompat_id)` keys are unique; `student_id` is assigned to
   `(period_id, incompat.subject_id)`.

No `serde(default)`: a missing field is a hard error, as everywhere else.
`docs/file_format/file_format.md` gains both sections in the same step.

### 3.5 GUI

**Incompat dialog** (`incompat_params.rs`): one dropdown *Niveau :
stricte / souple / non appliquée*, default *stricte*. It rides
`UpdateIncompat`; no new op.

**Exceptions panel** (new panel, beside "Paramètres par élève" — right after
`ExtraSettings`, before `Balancing`):
- Organised **per period** (following the layout of *Inscriptions dans les
  matières*).
- Inside each period, one section per subject that has at least one incompat
  and runs on that period (or has enrolled students on that period).
- In each section, a matrix: rows = students registered to that subject **on
  that period**, columns = the subject's incompats, each cell a
  `gtk::DropDown` with four entries: *Par défaut (<effective level>)* /
  *Stricte* / *Souple* / *Non appliquée*.
- Built on `DynamicColumnView` like the assignments page. A cell change
  emits one `SetStudentLevel` op.
- **Last step (step 11)**: add a *"Copier la période précédente"* button per
  period (matching the assignments panel), with a matching bulk op (copying
  overrides from the previous period for students still assigned on the
  target period).

**Sheet colouring** (`colloscope_display.rs`): `SlotPeriodData.slots` grows
a flag + tooltip data next to the group names; `WeekColumn::bind` does
`add_css_class("error")` and `unbind` removes it (widgets are recycled —
`blame_dialog.rs:404-406` is the pattern). One colour for all violated cells
in the MVP (differentiated colours by level are tracked in
`docs/todos/todo_incompat_level_colours.md`). Tooltip lists the students and
incompats.

### 3.6 Exports

`colloscope_sheet.rs`: a fourth branch in `week_bg`, or one more argument to
`formats::week_cell`, giving violated cells a colour (single colour in MVP).
`scripts/custom_export_xlsx.py:674-688`: the same, so the script stays a
faithful mirror.

### 3.7 Python

- `IncompatData` gains `level` (field order = the dataclass order, both
  `from_py` and `to_py`).
- Override access & mutation on `doc.incompats`: read overrides (e.g.
  `overrides(period)` / `level_for(period, student, incompat)`),
  `set_student_level(period, student, incompat, level | None)` mirroring the
  new op (and `copy_overrides_from_previous_period` if step 11 adds an op).
- `incompat.referenced_by()` reports override entries referencing it.
- `Document.incompat_violations(slot, week)` next to
  `is_interrogation_possible`, returning a tuple of small objects
  `(student, incompat, level)`.

---

## 4. Steps

Each step is one session with its own plan. Order matters: the geometry
move (3) must land before the predicate (4) and before the model changes
(5), and the model must be able to *read* levels (1) before any surface
shows them.

1. **State & ops.** `IncompatLevel` on `Incompatibility`; `overrides:
   Table<(PeriodId, StudentId, IncompatId), IncompatLevel>` on `Incompats`;
   `ContentOrd` rules; `collect_ids` / `remap_ids`; `IncompatRefSite` +
   `PeriodRefSite::IncompatOverride` + `StudentRefSite::IncompatOverride` in
   `refs.rs`; `Convergence::IncompatOverrideStudentNotAssigned` in
   `invariants.rs`; `Fix::ClearIncompatOverride` in `resolution.rs` + French
   warning text in `ops/src/warning_text.rs`; `IncompatOp::SetOverride` and
   `IncompatibilitiesUpdateOp::SetStudentLevel`; cascade on `DeleteIncompat`;
   `level_for`. Tests: ops fixtures (cascade on delete/unenroll/subject
   change), ops fuzz, resolution fixtures, `testgen-colloscopes` synth for
   levels and overrides.
2. **Storage.** The two spec-3 sidecar blocks (`IncompatLevels`,
   `IncompatOverrides`), decode/encode with full validation matching
   `invariants.rs`, `id_visit`, round-trip and rejection tests,
   byte-stability goldens (regenerated deliberately, diff reviewed),
   `docs/file_format/file_format.md`. `examples/` must still load with no
   errors and no caveats.
3. **Geometry move.** `all_interrog_slots`, `overlapping_interrog_slots`,
   `weeks_for_week_pattern` to `state-colloscopes`; the model builder calls
   them there. No behaviour change; the existing model tests are the guard.
4. **Predicate.** `incompat_violations` in state, with hand-written
   colloscopes as tests (saturated, non-saturated below and at the
   threshold, per-period override vs default, a `NotEnforced` override still
   reported).
5. **Model.** `Soft` and `NotEnforced` in both builders (using `period_id`
   for `level_for`). Test-first: a fixture that is infeasible with `Hard`
   and feasible with `Soft`; a fixture where `NotEnforced` emits no row;
   per-period override differing between two periods; the extras declare/use
   regression tests on the new `IncompatExcess`. Feasibility searches only,
   no optimum proofs.
6. **GUI — dialog dropdown.**
7. **GUI — sheet colouring** and tooltip, computed once per rebuild.
8. **Exports** — xlsx crate and `custom_export_xlsx.py`.
9. **Python** — `IncompatData.level`, override accessors + op mirror,
   `referenced_by()`, `incompat_violations`, tests in
   `python/tests/scripts/`.
10. **GUI — exceptions panel** (per period, beside *Paramètres par élève*).
11. **Copy previous period** — bulk op + *"Copier la période précédente"*
    button in the exceptions panel (and Python mirror if appropriate).
