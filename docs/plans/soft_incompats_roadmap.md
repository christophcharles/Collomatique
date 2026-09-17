# Soft and non-enforced incompatibilities — roadmap

**This is a temporary document.** It exists to organise the work and it
will be deleted when the feature lands. **Nothing in the code may reference
it**: no comment, no doc-comment, no test name, no commit message that says
"see the roadmap". If the code needs to explain something, it explains it in
place.

Markers: **Settled** = the user said so. **Open** = needs a ruling before the
step that touches it. **Claude's recommendation** = an opinion, not a
decision.

---

## 0. Unsettled questions

Read these first. Each one blocks a step below.

### Q1 — The override key is `(student, incompat)`, not `(student, subject)` — Open

Earlier in the discussion the key was going to be `(student, subject)`, to
avoid a wide matrix. The current design keys on the incompat instead. This
is fine because an incompat record is *already* the grouping primitive: it
holds several time windows and one `minimum_free_slots`. "These two windows
go together" is one incompat with two slots. "These two are independent" is
two incompats. So the matrix stays narrow (one to three columns per
subject) without any trick.

This reverses an earlier position, so it must be a conscious choice. Blocks
step 1.

### Q2 — Where the per-student overrides live — Open

Two options. Same behaviour, very different cost.

**Option A — on the `Incompatibility` record** (Claude's recommendation):

```rust
pub struct Incompatibility {
    pub subject_id: SubjectId,
    pub name: String,
    pub slots: Vec<SlotWithDuration>,
    pub minimum_free_slots: NonZeroU32,
    pub week_pattern_id: Option<WeekPatternId>,
    // new:
    pub level: IncompatLevel,                              // the default for every student
    pub student_overrides: Table<StudentId, IncompatLevel>, // absent = `level`
}
```

Deleting the incompat deletes its overrides for free. Only `StudentId` gets a
new reference site (`StudentRefSite::IncompatOverride { incompat }`), plus one
resolution arm that rewrites the record minus the dead entry. `IncompatId`
stays *never referenced* in the document, so ops' `DeleteIncompat`, Python's
`referenced_by()` and the resolution map are untouched.

**Option B — a separate table**:

```rust
pub struct IncompatOverrides {
    pub map: Table<(StudentId, IncompatId), IncompatLevel>,
}
```

`IncompatId` becomes referenced for the first time. That means: a new
reference-site family in `refs.rs`, a new `Fix` variant in `resolution.rs`,
a cascade in ops' `DeleteIncompat` with French warning text, Python's
`referenced_by()` becoming real, a new container in `Parameters`, and a new
op family. Four more surfaces for the same behaviour.

Blocks step 1.

### Q3 — Where the exceptions panel sits — Open

Either position 10 (right after "Inscriptions dans les matières", before
"Groupes de colles"), or beside "Paramètres par élève" (11). Both respect
the top-down flow: the panel needs students *and* registrations, which come
before it either way. Blocks step 10 only.

### Q4 — Two small UI choices — Claude's recommendations, not settled

- The "Par défaut" entry of a matrix cell shows what it resolves to, e.g.
  *Par défaut (souple)*. The matrix then always shows the effective level.
- The matrix rows are the **union over periods** of the students registered
  to the subject. The override is per year, so a period selector would
  suggest something false.
- One colour for every violated cell, whatever the level. Differentiating
  hard / soft / not-enforced by colour is possible later (the predicate
  returns the level), but not in the MVP.

Blocks step 10 (first two) and step 7 (third).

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

Three levels — Settled:

```rust
pub enum IncompatLevel {
    Hard,        // today's behaviour, the default
    Soft,        // a penalty in the objective
    NotEnforced, // no constraint at all, but still reported
}
```

The level exists **per incompat** (a default) and **per (student, incompat)**
(an override). Absent override = the incompat's default. Absent default =
`Hard`. So a file that never touches this feature behaves exactly as today.

Example. "Allemand" has one incompat "cours d'allemand, mardi 14h–16h".
Its default is `Soft`. Marie has an override `NotEnforced` because she
already agreed with her teacher to skip the last 30 minutes. Paul has no
override, so he gets `Soft`. Everyone not registered to "Allemand" is not
concerned at all.

---

## 2. What the code does today

Facts, with paths, so the steps below can be checked against the code.

**State.** `colloscopes/state-colloscopes/src/incompats.rs:27-60` —
`Incompatibility { subject_id, name, slots, minimum_free_slots,
week_pattern_id }`. There is **no student list**. The affected students are
derived: everyone assigned to `subject_id` on that period
(`Assignments::students(period, subject)`). Nothing in the document
references an `IncompatId` (`refs.rs:261-266` says so), and every layer
relies on that: ops' `DeleteIncompat` has no cascade arm, Python's
`referenced_by()` is hard-wired to "never".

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
- GUI student × subject checkbox matrix (the widget to copy):
  `editor/assignments/assignments_display.rs`, on `tools/dynamic_column_view.rs`.
- xlsx: `colloscopes/xlsx/src/colloscope_sheet.rs:335-378`, one `Format`
  per cell, background from the `week_bg` closure at `:154-172`.
- Python export script: `scripts/custom_export_xlsx.py:674-688`, same hook.
- Python API: `colloscopes/python/src/collections/incompats.rs` (handle +
  `IncompatData`), and the document-level predicates in
  `python/src/document.rs:647-667` (`is_interrogation_possible`).
- ops: `colloscopes/ops/src/incompatibilities.rs`
  (`AddNewIncompat` / `DeleteIncompat` / `UpdateIncompat`).
- Storage: `colloscopes/storage/src/format/incompatibilities.rs`. Spec 3 has
  **not shipped** in any release tag, so new blocks join spec 3 with no bump.
  The recipe commit for a spec-3 sidecar block is `a06c37ee`.

Aside, found while reading, not part of this work: nothing validates
`minimum_free_slots ≤ slots.len()`. With `m > k` the non-saturated row is
unconditionally infeasible.

---

## 3. The design

### 3.1 Resolution

One function answers "what level applies to this student for this
incompat". Everything else calls it.

```rust
impl Incompatibility {
    pub fn level_for(&self, student: StudentId) -> IncompatLevel {
        self.student_overrides.get(&student).copied().unwrap_or(self.level)
    }
}
```

(With option B of Q2 the function moves to the container, same shape.)

An override for a student who is not registered to the incompat's subject
is **legal and vacuous**. Registrations are per period, the override is per
year; coupling them would make the cascade reconcile them on every
registration change, for nothing. No invariant, no cascade, no warning.

### 3.2 The model — Settled

Both builders (`misc/incompats.rs` and the declaration loop in `extras.rs`)
keep the same iteration and add one `match level_for(student)`.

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
(student, incompat, week), and a cost on it. "Excess" = occupied windows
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

The weight stays `weights::BASE` — Settled. User-settable weights are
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
    pub level: IncompatLevel, // the level that applied, so the caller may style it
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

A sidecar block in the `SubjectWeekPatterns` mould. The frozen
`Incompatibilities` block is untouched; decode merges the sidecar into the
records, encode splits it out. One row per incompat that has anything
non-default; the block is canonically absent when empty, so a file that
never uses the feature keeps its exact shape.

```json
"IncompatLevels": [
  {
    "incompat_id": 3,
    "level": "soft",
    "students": [
      { "student_id": 12, "level": "not_enforced" }
    ]
  }
]
```

Constraints on decode: every `incompat_id` and `student_id` exists;
`students` keys are unique. No `serde(default)`: a missing field is a hard
error, as everywhere else. `docs/file_format/file_format.md` gains the
section in the same step.

(With option B of Q2 the block is flat, one row per `(student_id,
incompat_id)`, and the incompat default is a second small block.)

### 3.5 GUI

**Incompat dialog** (`incompat_params.rs`): one dropdown *Niveau :
stricte / souple / non appliquée*, default *stricte*. It rides
`UpdateIncompat`; no new op. — Settled.

**Exceptions panel** (new panel, name to pick, e.g. "Exceptions aux
incompatibilités"): one section per subject that has at least one incompat.
In each section a matrix: rows = students registered to the subject (see
Q4), columns = the subject's incompats, each cell a `gtk::DropDown` with
four entries *Par défaut / stricte / souple / non appliquée*. Built on
`DynamicColumnView` like the assignments page. A cell change emits **one**
op. — Settled (position: Q3).

Recommended op for the cell, whatever Q2 says:

```rust
IncompatibilitiesUpdateOp::SetStudentLevel(IncompatId, StudentId, Option<IncompatLevel>)
// None removes the override. Undo label: "Modifier une exception d'incompatibilité".
```

With option A it wraps the same `IncompatOp::Update` with the record minus
or plus the entry; the panel holds the current records, as the dialog does.

**Sheet colouring** (`colloscope_display.rs`): `SlotPeriodData.slots` grows
a flag next to the group names; `WeekColumn::bind` does
`add_css_class("error")` and `unbind` removes it (widgets are recycled —
`blame_dialog.rs:404-406` is the pattern). Tooltip lists the students and
incompats. Every relevant cell, clearly. — Settled.

### 3.6 Exports

`colloscope_sheet.rs`: a fourth branch in `week_bg`, or one more argument to
`formats::week_cell`, giving the violated cells a colour.
`scripts/custom_export_xlsx.py:674-688`: the same, so the script stays a
faithful mirror.

### 3.7 Python

- `IncompatData` gains `level` and `student_overrides` (field order = the
  dataclass order, both `from_py` and `to_py`).
- `doc.incompats.set_student_level(incompat, student, level | None)` mirrors
  the new op.
- `Document.incompat_violations(slot, week)` next to
  `is_interrogation_possible`, returning a tuple of small objects
  `(student, incompat, level)`.

---

## 4. Steps

Each step is one session with its own plan. Order matters: the geometry
move (3) must land before the predicate (4) and before the model changes
(5), and the model must be able to *read* levels (1) before any surface
shows them.

1. **State.** `IncompatLevel`; the new field(s) per Q2; `ContentOrd` rule
   for each new field (`level` is an atom; the override table uses the
   `Table` rule); the new `StudentRefSite`; the resolution arm; the
   `SetStudentLevel` op in ops; `level_for`. Tests: ops fuzz, resolution
   fixtures, the testgen crate must generate the new fields so the
   fuzz-build net covers them. Blocked by Q1, Q2.
2. **Storage.** The sidecar block, decode/encode, `id_visit`, round-trip
   tests, byte-stability goldens (regenerated deliberately, diff reviewed),
   `docs/file_format/file_format.md`. `examples/` must still load with no
   errors and no caveats.
3. **Geometry move.** `all_interrog_slots`, `overlapping_interrog_slots`,
   `weeks_for_week_pattern` to `state-colloscopes`; the model builder calls
   them there. No behaviour change; the existing model tests are the
   guard.
4. **Predicate.** `incompat_violations` in state, with hand-written
   colloscopes as tests (saturated, non-saturated below and at the
   threshold, a student without override, a `NotEnforced` override still
   reported).
5. **Model.** `Soft` and `NotEnforced` in both builders. Test-first: a
   fixture that is infeasible with `Hard` and feasible with `Soft`; a
   fixture where `NotEnforced` emits no row; the extras declare/use
   regression tests on the new `IncompatExcess`. Feasibility searches
   only, no optimum proofs.
6. **GUI — dialog dropdown.**
7. **GUI — sheet colouring** and tooltip, computed once per rebuild.
8. **Exports** — xlsx crate and `custom_export_xlsx.py`.
9. **Python** — data fields, the op mirror, the predicate, tests in
   `python/tests/scripts/`.
10. **GUI — exceptions panel.** Blocked by Q3, Q4.
11. **Later, not MVP — the cell-click flow.** On a coloured cell, the
    tooltip names the student(s) and the incompat, and a click offers *Ne
    plus appliquer pour X*, emitting the same `SetStudentLevel` op. This is
    the "case by case" workflow done where the teacher looks; the panel of
    step 10 stays the place to review the whole set.
