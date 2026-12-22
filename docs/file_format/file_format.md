# The Collomatique file format

This document specifies the Collomatique colloscope file format, **spec version 3**.
It is self-contained: it describes the format in the abstract, so that anyone can
write an independent loader, exporter or tool from this document alone.

## 1. Overview

A Collomatique file is a single JSON document encoded in UTF-8. It is a
**snapshot**: it stores the complete state of one colloscope project — planning
parameters, the colloscope itself, display configuration, and export settings —
and nothing else.
There is no undo history and no derived data; anything fully determined by other
stored data is reconstructed by readers rather than stored.

The document has a small **envelope** (§2) wrapping a list of independent
**blocks** (§4). Each block describes one aspect of the project and carries its own
versioning information, which is what makes the format evolvable (§5).

### Versioning

Two version numbers coexist, with different roles:

- `produced_with_version`, in the header, is the version of the application that
  wrote the file, as a Semantic Versioning 2.0.0 string. It is **informational
  only**: it never decides whether a file can be read.
- `minimum_spec_version`, on each block, is the format spec revision needed to
  understand that block, together with a `needed_entry` flag saying whether the
  document is meaningful without it. These two fields are what actually gate
  readability (§2, §5).

The spec version described by this document is **3**. The value **1 is permanently
retired**: it belonged to a pre-release format, and no valid file contains a block
declaring `minimum_spec_version: 1`. Spec numbering for this format effectively
starts at 2.

Spec 3 adds six blocks — `SubjectWeekPatterns` (§4.17),
`DisplayConfig` (§4.18), `IncompatLevels` (§4.19),
`IncompatOverrides` (§4.20), `ExportSettings` (§4.21), and
`UnifiedGroupLists` (§4.22) — and supersedes two spec-2 blocks: `GroupLists`
(§4.9, replaced by `UnifiedGroupLists` §4.22) and `ExportConfig` (§4.16,
replaced by `DisplayConfig` §4.18 and `ExportSettings` §4.21). Spec-3 writers
no longer emit either superseded block, while spec-3 readers still accept them
and automatically migrate them when opening spec-2 files. Spec-2 files stay
valid spec-3 files: when the spec-3 blocks are absent (and no legacy
`GroupLists` or `ExportConfig` is present), they mean their default state — no
subject is restricted by a week pattern, the display configuration uses its
default palette with no per-week color overrides and no per-slot text
orientation overrides, every incompatibility is strictly enforced (`"hard"`),
there are no per-student overrides, the export settings use their default
values, and there are no group lists (`[]`). A file only carries a block when
its feature is used (§3, *Canonical form*), so a document produced by a spec-3
writer that defines no group lists and uses no other spec-3 feature is a plain
spec-2 document, while any document defining at least one group list emits
`UnifiedGroupLists` (spec 3).

## 2. Envelope

The top-level document is:

```json
{
  "header": {
    "file_type": "Collomatique",
    "produced_with_version": "0.1.0-alpha.0.99",
    "file_content": "Colloscope"
  },
  "entries": [
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": { "<BlockName>": <block payload> }
    }
  ]
}
```

### Header

| Field | Type | Meaning |
|---|---|---|
| `file_type` | string | Always `"Collomatique"`. |
| `produced_with_version` | version string | Version of the writing application. Informational. |
| `file_content` | string | Kind of document. This document specifies the `"Colloscope"` kind. A reader that does not recognise the value must refuse the file. |

A reader may open a file whose `produced_with_version` is newer than itself, and
should let the user know it was produced by a newer application. Versions are
compared with semver precedence, so a prerelease sorts **below** its own release:
`0.1.0-alpha.0.99` is older than `0.1.0`.

### Blocks

Each element of `entries` is `{minimum_spec_version, needed_entry, content}`, where
`content` is an object with **exactly one key** — the block name — whose value is
the block's payload.

Spec 3 defines twenty-two block names (§4):

`GeneralPlanning`, `Subjects`, `Teachers`, `Students`, `Assignments`,
`WeekPatterns`, `Slots`, `Incompatibilities`, `GroupLists`,
`GroupListAssociations`, `Pairings`, `SlotPairings`, `Settings`, `Balancing`,
`Colloscope`, `ExportConfig`, `SubjectWeekPatterns`, `DisplayConfig`,
`IncompatLevels`, `IncompatOverrides`, `ExportSettings`, `UnifiedGroupLists`.

Each block name has canonical envelope values, frozen with the name itself: a
block declaring anything else is invalid. `needed_entry` is `true` for every block
except `DisplayConfig` and `ExportSettings`, which declare `false` (§5).
`minimum_spec_version` is the spec revision that introduced the block, so it is
**2** for every block above except the six spec-3 blocks, `SubjectWeekPatterns`,
`DisplayConfig`, `IncompatLevels`, `IncompatOverrides`, `ExportSettings`, and
`UnifiedGroupLists`, which declare **3**.

Rules for the block list:

- **A block name appears at most once.** A duplicated block name is invalid.
- **Legacy `GroupLists` (§4.9) must not coexist with `UnifiedGroupLists`
  (§4.22).** A file containing both blocks is invalid.
- **Legacy `ExportConfig` (§4.16) must not coexist with `DisplayConfig` (§4.18)
  or `ExportSettings` (§4.21).** A file containing `ExportConfig` alongside
  either of those spec-3 blocks is invalid.
- **A block may be absent.** An absent block means the block's **default state**,
  which is specified explicitly for every block in §4. Consequently,
  `"entries": []` is a valid document: a blank project, with every block in its
  default state.
- **Block order is not significant.** Readers identify blocks by name. (The
  canonical order is the list above; see §3, *Canonical form*.)
- **Unrecognised blocks** are handled by the forward-compatibility rules of §5.

## 3. Conventions

### Identifiers

Persistent objects — periods, weeks, subjects, teachers, students, week patterns,
slots, incompatibilities, group lists, pairing rules, slot pairing rules — are identified
by a bare JSON number holding a non-negative integer **at most 2⁶³ − 1**; larger
values make the file invalid. Ids are drawn from a **single
global id space**: an id value appears at most once across the whole file,
regardless of object kind. A subject and a teacher can never share id `3`.
Duplicate ids anywhere make the file invalid.

Nothing else is significant about id values: they need not be dense, ordered, or
small. No id counter is stored. Writers should nevertheless strive to keep ids
within the 32-bit range: small ids are easier on human readers, and we avoid
potential bugs if the IDs exceed 2^63 while the application is running.

### Scalar encodings

| Value | JSON encoding | Constraints |
|---|---|---|
| id | number | non-negative integer ≤ 2⁶³ − 1, globally unique (see above) |
| week start | string `"YYYY-MM-DD"` | an ISO date that must be a Monday; anything else is invalid |
| time of day | string `"HH:MM"` | 24-hour, zero-padded, minute precision; `"9:00"` or `"09:00:00"` are invalid |
| weekday | string | lowercase English: `"monday"` … `"sunday"` |
| duration | number | integer minutes, 1 to 2³² − 1 |
| integer range | record `{"min": n, "max": n}` | `min <= max` |
| color | record `{"red": n, "green": n, "blue": n}` | each 0–255 |
| non-empty string | string | the empty string is invalid where "non-empty" is stated |
| version | string | Semantic Versioning 2.0.0: `MAJOR.MINOR.PATCH`, with an optional `-prerelease` and an optional `+build`; anything else is invalid |
| string | string | may be empty unless stated otherwise |

### Integer widths

Every integer field has a fixed width, and a value outside it makes the file
invalid. Ids have their own ceiling of 2⁶³ − 1 (above). Apart from ids, every
unsigned integer field must fit in 32 bits: 0 to 2³² − 1, or 1 to 2³² − 1 where
a minimum of 1 is stated. The single signed integer field — a slot's `cost`
(§4.7) — must fit in a signed 32-bit integer: −2³¹ to 2³¹ − 1. This covers,
among others, durations, group numbers, limit values, periodicity parameters, and
the envelope's `minimum_spec_version`.

### Records and keyed collections

The format distinguishes two composite shapes, with opposite strictness rules:

- A **record** is an object with a fixed set of fields (an assignment row, a slot,
  a limits object…). **Every field is always present.** A record with a missing
  field or an unknown field is invalid. Optional values are written as `null`,
  never omitted.
- A **keyed collection** is an array of items identified by a key — an id, or a
  combination like `(period_id, subject_id)`. Keyed collections are **sparse**: any
  subset of keys may be present, and an absent key means the neutral state for that
  key (stated per block in §4). A duplicated key is invalid. The block list itself
  (§2) is the outermost keyed collection, with block names as keys and the blocks'
  default states as neutral states.

Some keyed collections have a **derived key set**: the set of meaningful keys is
fully determined by other data (for instance, assignments have exactly one
meaningful key per period × subject pair). Keys outside that set are invalid. In
such collections, presence of a key carries no information by itself, so an entry
whose content equals the neutral state (an assignment row with no students, a slot
row with no slots…) encodes exactly the same state as its absence: it is **valid
but redundant**, and the canonical form omits it. §4 marks these collections
explicitly. In all other keyed collections the key set is free — an entry existing
*is* information — and entries are written exactly as they exist, whatever their
content.

### Enums

Values that are one of several named variants are encoded as:

- a bare string when the variant carries no data: `"Portrait"`, `"Landscape"`;
- an object with exactly one key — the variant name — otherwise:
  `{"ExactlyPeriodic": {"periodicity_in_weeks": 2}}`.

Soft parameters — values that can be enforced strictly or used as an optimisation
goal — are records `{"soft": bool, "value": ...}`; when the parameter carries no
value, the `value` field is dropped and the record is `{"soft": bool}`. An optional
soft parameter is `null` or that record.

### Ordering

Two kinds of arrays:

- **Order-significant arrays**, whose order is part of the state: `periods`, the
  per-period `weeks` arrays, `Subjects`, the per-subject `slots` arrays,
  `group_names`, prefilled `groups` in the legacy `GroupLists` block (§4.9),
  incompatibility `slots`, and periodicity `blocks`. Reordering them changes
  the document's meaning.
- **Unordered collections** (every keyed collection): readers must accept any
  order; only key uniqueness matters.

### Canonical form

Many equivalent serialisations of the same state are valid: blocks in default state
may be written or omitted, unordered collections may appear in any order, and JSON
whitespace is free. The **canonical form** of a document — recommended for writers,
and what the Collomatique application produces — is:

- blocks in default state are **omitted**; a document only contains the features
  actually used (this also maximises how far back the file remains readable, §5).
  In particular, spec-3 writers never emit the superseded `GroupLists` (§4.9) or
  `ExportConfig` (§4.16) blocks; they emit `UnifiedGroupLists` (§4.22) for group
  lists and `DisplayConfig` (§4.18) and `ExportSettings` (§4.21) for visual and
  export settings, omitting each when it equals its default state;
- in collections with a derived key set, entries in neutral state are **omitted**;
- present blocks appear in the canonical name order of §2;
- unordered collections are sorted: object rows by `id`, association rows by their
  full key ascending (e.g. `(period_id, subject_id)`, `(slot_id, week_id)`),
  `DisplayConfig` collections (`week_colors`, `slot_orientations`) by `week_id`
  and `slot_id` ascending, id sets and group-number sets ascending, and named
  entries (`extra_colors` in the historical `ExportConfig` block) by name (by
  Unicode code point);
- the JSON is pretty-printed with 2-space indentation.

In canonical form, one state has exactly one byte sequence.

## 4. Blocks

For each block: its purpose, its **default state** (the meaning of the block's
absence), its payload shape, and its validity constraints. A file violating any
constraint is invalid.

### 4.1 `GeneralPlanning`

The period structure and start date. Payload: record.

**Default:** `{"first_week": null, "periods": []}` — no start date, no periods.

```json
{
  "first_week": "2026-08-31",
  "periods": [
    {
      "id": 1,
      "weeks": [
        { "id": 4, "interrogations": true, "annotation": "Rentrée" },
        { "id": 5, "interrogations": false, "annotation": null }
      ]
    }
  ]
}
```

| Field | Type | Meaning |
|---|---|---|
| `first_week` | week start or `null` | Monday of the schedule's first week. `null` if not set. |
| `periods` | array, **order-significant** | The periods in user order. |
| `periods[].id` | id | Period id. |
| `periods[].weeks` | array, **order-significant** | The weeks of the period, in user order. |
| `weeks[].id` | id | Week id. This block defines it; §4.6, §4.15 and §4.18 reference it. |
| `weeks[].interrogations` | bool | `false` marks a week with no interrogations at all (holidays, exams). |
| `weeks[].annotation` | non-empty string or `null` | Free label displayed on exports. |

This block owns the schedule's display order: the period order, and the week
order inside each period.

Constraints: a period may have zero weeks.

### 4.2 `Subjects`

Payload: array, **order-significant** (user order).

**Default:** `[]` — no subjects.

```json
[
  {
    "id": 2,
    "name": "Mathématiques",
    "interrogation_parameters": {
      "students_per_group": { "min": 2, "max": 3 },
      "groups_per_interrogation": { "min": 1, "max": 1 },
      "duration_minutes": 60,
      "take_duration_into_account": true,
      "periodicity": { "ExactlyPeriodic": { "periodicity_in_weeks": 2 } }
    },
    "excluded_periods": []
  },
  {
    "id": 3,
    "name": "Sport",
    "interrogation_parameters": null,
    "excluded_periods": [1]
  }
]
```

| Field | Type | Meaning |
|---|---|---|
| `id` | id | Subject id. |
| `name` | string | Descriptive name (may be empty). |
| `interrogation_parameters` | record or `null` | `null` means the subject has **no interrogations** (it still exists for assignments). |
| `excluded_periods` | array of period ids | Periods the subject does not run on. By default a subject runs on every period. |

`interrogation_parameters` fields:

| Field | Type | Meaning |
|---|---|---|
| `students_per_group` | range of integers ≥ 1 | Students per group for this subject (can differ from the group list's own range). |
| `groups_per_interrogation` | range of integers ≥ 1 | How many groups can share one interrogation slot. |
| `duration_minutes` | duration | Duration of one interrogation. |
| `take_duration_into_account` | bool | Whether this duration counts toward per-week/day time limits. |
| `periodicity` | enum | See below. |

`periodicity` variants:

- `{"OnceForEveryBlockOfWeeks": {"weeks_per_block": ≥1, "minimum_week_separation": ≥1}}`
  — one interrogation per fixed-size block; blocks tile the schedule from week 0.
  `minimum_week_separation` cannot be 0 (at most one interrogation per block already
  forbids two in the same week).
- `{"ExactlyPeriodic": {"periodicity_in_weeks": ≥1}}` — strict periodicity: an
  interrogation on week *w* forces the next on week *w + p*.
- `{"AmountInYear": {"interrogation_count_in_year": {"min": ≥0, "max": n}, "minimum_week_separation": ≥0}}`
  — fixes only the yearly total (as a range); `0` separation allows two in one week.
- `{"AmountForEveryArbitraryBlock": {"blocks": [...], "minimum_week_separation": ≥0}}`
  — generalisation of `OnceForEveryBlockOfWeeks` with explicit, possibly irregular
  blocks. `blocks` is order-significant; each block is
  `{"delay_in_weeks": ≥0, "size_in_weeks": ≥1, "interrogation_count_in_block": {"min": ≥0, "max": n}}`
  where `delay_in_weeks` counts weeks since the end of the previous block (or since
  week 0 for the first). Zero blocks is representable (and means no interrogations
  can be scheduled). Blocks may extend past the end of the schedule.

Constraints: every id in `excluded_periods` is an existing period; all ranges
satisfy `min <= max`.

A subject may additionally be restricted to a subset of weeks by a week pattern;
that link lives in its own block, `SubjectWeekPatterns` (§4.17).

### 4.3 `Teachers`

Payload: keyed collection (by `id`).

**Default:** `[]` — no teachers.

```json
[
  {
    "id": 4,
    "surname": "Rogue",
    "firstname": "Severus",
    "tel": "0605060708",
    "email": null,
    "subjects": [2]
  }
]
```

| Field | Type | Meaning |
|---|---|---|
| `id` | id | Teacher id. |
| `surname`, `firstname` | string | May be empty. |
| `tel`, `email` | non-empty string or `null` | Contact info, used only for exports. |
| `subjects` | array of subject ids | Subjects the teacher can interrogate in. |

Constraints: every id in `subjects` is an existing subject **and** that subject has
interrogations (`interrogation_parameters` is not `null`).

### 4.4 `Students`

Payload: keyed collection (by `id`).

**Default:** `[]` — no students.

```json
[
  {
    "id": 5,
    "surname": "Granger",
    "firstname": "Hermione",
    "tel": null,
    "email": "hermione@poudlard.fr",
    "excluded_periods": [1]
  }
]
```

Same person fields as teachers. `excluded_periods` (array of period ids) lists
periods the student does not attend at all.

Constraints: every id in `excluded_periods` is an existing period.

### 4.5 `Assignments`

Which students take which subject on which period. Payload: keyed collection of
association rows, keyed by `(period_id, subject_id)`, with a **derived key set**:
the meaningful keys are exactly the (period × subject not excluded from that
period) pairs — including subjects without interrogations.

**Default:** `[]` — no student is assigned to anything.

```json
[
  { "period_id": 1, "subject_id": 2, "students": [5, 6] }
]
```

An absent row means no students are assigned for that pair. A row whose `students`
array is empty encodes the same thing — it is valid but redundant, and omitted in
canonical form.

Constraints: `period_id` is an existing period; `subject_id` is an existing subject
not excluded from that period; each student in `students` exists and is not
excluded from the period.

### 4.6 `WeekPatterns`

Named week masks used by slots and incompatibilities. Payload: keyed collection
(by `id`).

**Default:** `[]` — no week patterns.

```json
[
  { "id": 7, "name": "Quinzaine A", "excluded_weeks": [5, 9] }
]
```

| Field | Type | Meaning |
|---|---|---|
| `id` | id | Week pattern id. |
| `name` | string | Display name. |
| `excluded_weeks` | id set | The weeks the pattern turns **off**. Every other week of the schedule is on. |

Constraints: every id in `excluded_weeks` is an existing week (§4.1). The set may
be empty, which is a pattern active on every week.

### 4.7 `Slots`

Interrogation slots, grouped by subject. Payload: keyed collection of per-subject
rows, keyed by `subject_id`, with a **derived key set**: the meaningful keys are
exactly the subjects with interrogations. Each row's inner `slots` array is
**order-significant** (user order).

**Default:** `[]` — no subject has any slots.

```json
[
  {
    "subject_id": 2,
    "slots": [
      {
        "id": 8,
        "teacher_id": 4,
        "start": { "day": "monday", "time": "14:00" },
        "extra_info": "Salle 101",
        "week_pattern_id": 7,
        "cost": 0
      }
    ]
  }
]
```

An absent row means the subject has no slots. A row whose `slots` array is empty
encodes the same thing — valid but redundant, omitted in canonical form.

Slot fields:

| Field | Type | Meaning |
|---|---|---|
| `id` | id | Slot id. |
| `teacher_id` | id | The interrogating teacher. |
| `start` | record `{"day", "time"}` | Weekday + start time. The duration comes from the subject's `duration_minutes`. |
| `extra_info` | string | Free info for exports (room number…). May be empty. |
| `week_pattern_id` | id or `null` | `null` = the slot exists every week. |
| `cost` | signed 32-bit integer | Solver preference: positive avoids the slot, negative favours it, 0 neutral. |

Constraints: `subject_id` is an existing subject with interrogations; `teacher_id`
exists and that teacher's `subjects` contains this subject; `week_pattern_id` (when
non-null) exists; `start` plus the subject's duration must not cross midnight.

### 4.8 `Incompatibilities`

Recurring external commitments (e.g. an optional course) that make students
unavailable. Payload: keyed collection (by `id`).

**Default:** `[]` — no incompatibilities.

```json
[
  {
    "id": 9,
    "subject_id": 2,
    "name": "Option latin",
    "slots": [
      { "day": "monday", "time": "08:00", "duration_minutes": 60 },
      { "day": "thursday", "time": "10:00", "duration_minutes": 90 }
    ],
    "minimum_free_slots": 1,
    "week_pattern_id": null
  }
]
```

| Field | Type | Meaning |
|---|---|---|
| `id` | id | Incompatibility id. |
| `subject_id` | id | The subject this incompatibility is linked to. |
| `name` | string | Display name. |
| `slots` | array, **order-significant** | Time slots when students may be unavailable; each a record `{"day", "time", "duration_minutes"}`. |
| `minimum_free_slots` | integer ≥ 1 | How many of `slots` must be kept free. |
| `week_pattern_id` | id or `null` | `null` = applies every week. |

Constraints: `subject_id` exists; `week_pattern_id` (when non-null) exists; each
slot must not cross midnight.

An incompatibility's default enforcement level (when other than `"hard"`) lives in
`IncompatLevels` (§4.19), and per-student overrides live in `IncompatOverrides`
(§4.20).

### 4.9 `GroupLists`

*Superseded in spec 3 by `UnifiedGroupLists` (§4.22). Spec-3 writers no longer
emit this block, but spec-3 readers still accept it for backward compatibility
with spec-2 files and migrate it automatically.*

The group lists themselves (spec 2; their association to subjects is the
separate `GroupListAssociations` block). Payload: keyed collection (by `id`).

**Default:** `[]` — no group lists.

```json
[
  {
    "id": 10,
    "name": "Groupes de maths",
    "students_per_group": { "min": 2, "max": 3 },
    "group_names": ["Gryffondor", null],
    "filling": {
      "Prefilled": {
        "groups": [
          { "students": [5, 6] },
          { "students": [] }
        ]
      }
    }
  },
  {
    "id": 11,
    "name": "Groupes de physique",
    "students_per_group": { "min": 1, "max": 2 },
    "group_names": [null, null, null],
    "filling": { "Automatic": { "excluded_students": [6] } }
  }
]
```

| Field | Type | Meaning |
|---|---|---|
| `id` | id | Group list id. |
| `name` | string | Display name. |
| `students_per_group` | range of integers ≥ 1 | Allowed group size. |
| `group_names` | array of (non-empty string or `null`), **order-significant** | One element per group; its length **is** the group count. `null` = unnamed group. Group numbers used elsewhere are 0-based indices into this array. |
| `filling` | enum | See below. |

`filling` variants:

- `{"Prefilled": {"groups": [...]}}` — groups are fixed by hand. `groups` is
  order-significant and aligned with `group_names` (same length); each element is a
  record `{"students": [student ids]}`, possibly empty.
- `{"Automatic": {"excluded_students": [student ids]}}` — the solver fills the
  groups, skipping the excluded students.

#### Automatic migration to spec 3

When a spec-3 reader encounters `GroupLists`:

- Each entry's structural fields (`id`, `name`, `students_per_group`,
  `group_names`) become a unified group list (§4.22).
- For a `Prefilled` list, its `groups` placements are migrated losslessly into
  `Colloscope.group_lists` (§4.15), with no caveat.
- For an `Automatic` list, any placements already present in
  `Colloscope.group_lists` (§4.15) are preserved as-is, and `excluded_students`
  is dropped because concerned students are derived from `GroupListAssociations`
  (§4.10) and `Assignments` (§4.5): let `S(L)` be the union of students assigned
  to every `(period_id, subject_id)` pair associated with list `L`. A caveat
  (`LegacyDataIgnored::GroupListExcludedStudents`) is emitted if and only if
  `(AllStudents \ excluded_students) != S(L)`.

Constraints: for prefilled lists, `groups` has the same length as `group_names`, no
student appears in two groups, and all students exist; for automatic lists, all
excluded students exist. `GroupLists` must not coexist in the same document with
`UnifiedGroupLists` (§4.22).

### 4.10 `GroupListAssociations`

Which group list a subject uses on a period. Payload: keyed collection of
association rows, keyed by `(period_id, subject_id)`.

**Default:** `[]` — no associations.

```json
[
  { "period_id": 1, "subject_id": 2, "group_list_id": 10 }
]
```

An absent row means the subject has no group list on that period. The key set is
free: every present row carries real state (`group_list_id`), so there is no
neutral-content rule here.

Constraints: all three ids exist; the subject has interrogations; the subject runs
on that period (is not excluded from it).

### 4.11 `Pairings`

Implication rules between subjects: "if a student has an interrogation in the
antecedent subject on some week, then the consequent condition must hold that
week." Payload: keyed collection (by `id`).

**Default:** `[]` — no pairing rules.

```json
[
  {
    "id": 12,
    "antecedent": { "subject_id": 2, "should_have": true },
    "consequent": { "subject_id": 13, "should_have": false },
    "excluded_periods": [1],
    "soft": true
  }
]
```

| Field | Type | Meaning |
|---|---|---|
| `id` | id | Pairing rule id. |
| `antecedent`, `consequent` | record `{"subject_id", "should_have"}` | `should_have`: `true` = "has an interrogation that week", `false` = "has none". |
| `excluded_periods` | array of period ids | Periods where the rule does not apply. |
| `soft` | bool | `true` = best-effort (optimised), `false` = hard constraint. |

Constraints: both subjects exist **and** have interrogations
(`interrogation_parameters` is not `null`); antecedent and consequent subjects
differ; excluded periods exist. A rule naming a subject without interrogations
is vacuous or impossible, never meaningful. (Rules apply only to students
enrolled in both subjects — a solver semantic, not a file constraint.)

### 4.12 `SlotPairings`

The same implication shape between two **slots of the same subject**: "if the
antecedent slot is used on some week, the consequent condition must hold that
week." Payload: keyed collection (by `id`).

**Default:** `[]` — no slot pairing rules.

```json
[
  {
    "id": 14,
    "antecedent": { "slot_id": 8, "should_have": true },
    "consequent": { "slot_id": 15, "should_have": true },
    "excluded_periods": [],
    "soft": false
  }
]
```

Fields as in `Pairings` with `slot_id` in the rule parts.

Constraints: both slots exist; they differ; they belong to the same subject;
excluded periods exist.

### 4.13 `Settings`

Global and per-student interrogation-load limits. Payload: record.

**Default:** no limits at all —

```json
{
  "global": {
    "interrogations_per_week_min": null,
    "interrogations_per_week_max": null,
    "max_interrogations_per_day": null
  },
  "students": []
}
```

Populated example:

```json
{
  "global": {
    "interrogations_per_week_min": { "soft": false, "value": 1 },
    "interrogations_per_week_max": { "soft": true, "value": 4 },
    "max_interrogations_per_day": { "soft": false, "value": 2 }
  },
  "students": [
    {
      "student_id": 5,
      "limits": {
        "interrogations_per_week_min": null,
        "interrogations_per_week_max": { "soft": true, "value": 3 },
        "max_interrogations_per_day": null
      }
    }
  ]
}
```

A limits record has exactly the three fields shown; each is `null` (no limit) or a
soft parameter `{"soft": bool, "value": n}`. `value` is an integer ≥ 0 for the
per-week limits and ≥ 1 for `max_interrogations_per_day`.

`students` is a keyed collection (by `student_id`); each row **overrides** the
global limits for that student. The key set is free: a row existing is itself state
(an override exists), whatever its values.

Constraints: every `student_id` exists.

### 4.14 `Balancing`

Global and per-subject balancing options for the solver. Payload: record.

**Default:** teacher rotation as a soft goal, nothing else —

```json
{
  "global": {
    "teacher_rotation": { "soft": true },
    "slot_rotation": null,
    "avoid_twice_in_a_row": null,
    "year_teacher_rotation": false,
    "period_teacher_rotation": false
  },
  "subjects": []
}
```

A balancing-options record has exactly these five fields. The first three are
three-state: `null` means the goal is not pursued at all (no constraint and no
optimisation term), `{"soft": true}` makes it an optimisation goal and
`{"soft": false}` a strict constraint.

| Field | Type | Meaning |
|---|---|---|
| `teacher_rotation` | `null` or `{"soft": bool}` | Rotate teachers across groups. |
| `slot_rotation` | `null` or `{"soft": bool}` | Rotate time slots across groups. |
| `avoid_twice_in_a_row` | `null` or `{"soft": bool}` | Avoid the same teacher twice in a row for a group. |
| `year_teacher_rotation` | bool | Fair teacher distribution over the whole year. |
| `period_teacher_rotation` | bool | Fair teacher distribution within each period. |

`subjects` is a keyed collection (by `subject_id`) of records
`{"subject_id", "options"}`; each row overrides the global options for that
subject. The key set is free: a row is an override, whatever its values.

Constraints: every `subject_id` exists **and** has interrogations.

### 4.15 `Colloscope`

The colloscope itself: which groups sit which interrogation, and how group
lists are filled. Payload: record.

**Default:** `{"interrogations": [], "group_lists": []}` — an unsolved colloscope.

```json
{
  "interrogations": [
    { "slot_id": 8, "week_id": 4, "assigned_groups": [0] },
    { "slot_id": 8, "week_id": 6, "assigned_groups": [0, 1] }
  ],
  "group_lists": [
    {
      "group_list_id": 11,
      "students": [
        { "student_id": 5, "group": 0 },
        { "student_id": 6, "group": 1 }
      ]
    }
  ]
}
```

#### `interrogations`

A keyed collection of rows `{"slot_id", "week_id", "assigned_groups"}`, keyed by
`(slot_id, week_id)`. The week determines the period, so no period appears in the
row. `assigned_groups` is an array of 0-based group numbers.

The key set is derived: the (slot, week) cells that can host an interrogation are
fully determined by the other blocks. A cell exists exactly when

1. the slot's subject runs on the period containing that week (the period is not in
   the subject's `excluded_periods`), and
2. the week's `interrogations` flag (§4.1) is `true`, and
3. the slot's week pattern (when it has one) does not exclude that week.

A row on a non-existent cell — unknown slot, unknown week, or conditions 1–3
not met — is invalid, whatever its content. An absent row means no groups are
assigned to that cell; a row with an empty `assigned_groups` encodes the same
thing — valid but redundant, omitted in canonical form.

Constraints (in addition to cell existence): every group number in
`assigned_groups` is `<` the group count (`group_names` length) of the group list
associated to the slot's subject on the row's period; if no group list is
associated there, no group number is valid.

#### `group_lists`

How each group list is filled: a keyed collection of rows
`{"group_list_id", "students"}`, keyed by `group_list_id`, with a **derived key
set**. With `UnifiedGroupLists` (§4.22), the meaningful keys are **all** defined
group lists (student placements for every list live here).

An absent row means the list is unfilled. A row whose `students` array is empty
encodes the same thing — valid but redundant, omitted in canonical form.

`students` is a keyed collection (by `student_id`) of records
`{"student_id", "group"}` assigning the student a 0-based group number.

Constraints (with `UnifiedGroupLists`, §4.22): `group_list_id` is an existing
group list; every `student_id` exists; `group` is `<` the list's group count.
There is no structural file constraint requiring a placed student to be enrolled
in the subjects associated with the group list (membership in the derived
concerned-student set `S(L)` is a solver and UI consistency check, not a file
validity rule).

Legacy spec-2 constraints (when `GroupLists`, §4.9, is present): the derived key
set is restricted to the **automatic** (non-prefilled) group lists — prefilled
lists carry their composition in `GroupLists` and must not appear here — and
every placed student must not be in that list's `excluded_students`.

### 4.16 `ExportConfig`

*Superseded in spec 3 by `DisplayConfig` (§4.18) and `ExportSettings` (§4.21).
Spec-3 writers no longer emit this block, but spec-3 readers still accept it
for backward compatibility with spec-2 files and migrate it automatically.*

Presentation settings for spreadsheet export (spec 2). Payload: record. No field
references ids; everything is local.

**Default:**

```json
{
  "global": {
    "background_color": { "red": 255, "green": 255, "blue": 255 },
    "stripes_color_enabled": true,
    "stripes_color": { "red": 220, "green": 220, "blue": 230 }
  },
  "colloscope_enabled": true,
  "all_groups_enabled": true,
  "automatic_groups_enabled": false,
  "prefilled_groups_enabled": false,
  "per_group_list_enabled": true,
  "colloscope_config": {
    "sheet_name": "Colloscope",
    "extra_info_column_enabled": true,
    "extra_info_column_name": "Info",
    "teacher_email_enabled": true,
    "teacher_email": "Contact",
    "teacher_tel_enabled": false,
    "teacher_tel": "",
    "orientation": "Landscape",
    "display_week_dates": true,
    "display_annotations": true,
    "no_interrogation_color": { "red": 140, "green": 140, "blue": 140 },
    "annotation_color_enabled": true,
    "annotation_color": { "red": 255, "green": 255, "blue": 0 },
    "extra_colors": []
  },
  "all_groups_config": {
    "sheet_name": "Tous les groupes",
    "orientation": null,
    "show_emails": true,
    "show_tel": false
  },
  "automatic_groups_config": {
    "sheet_name": "Groupes automatiques",
    "orientation": null,
    "show_emails": true,
    "show_tel": false
  },
  "prefilled_groups_config": {
    "sheet_name": "Groupes préremplis",
    "orientation": null,
    "show_emails": true,
    "show_tel": false
  },
  "per_group_list_config": {
    "orientation": "Portrait",
    "show_emails": true,
    "show_tel": false,
    "center_vertically": false
  }
}
```

The shape is frozen as above; notes:

- `orientation` is `"Portrait"` or `"Landscape"`; in the three per-student-groups
  configs it may be `null`, meaning auto-detect from the group count.
- `extra_colors` maps annotation names to colors: a keyed collection of records
  `{"name", "color"}` keyed by `name`.
- All strings are plain strings and may be empty. Every `..._enabled` field is a
  bool.

#### Automatic migration to spec 3

When a spec-3 reader encounters `ExportConfig`:

- `global.background_color`, `global.stripes_color_enabled`,
  `global.stripes_color`, `colloscope_config.no_interrogation_color`,
  `colloscope_config.annotation_color_enabled`, and
  `colloscope_config.annotation_color` populate the `DisplayConfig` (§4.18)
  palette, while `incompat_violation_color_enabled` (`true`) and
  `incompat_violation_color` (`{"red": 255, "green": 140, "blue": 105}`) take
  their defaults and `slot_orientations` is empty.
- `colloscope_config.extra_colors` is converted into `DisplayConfig.week_colors`
  by walking all weeks of `GeneralPlanning` (§4.1): every week whose
  `annotation` matches an entry's `name` gets a `(week_id, color)` entry.
  Orphan keys that match no week's annotation are ignored.
- `automatic_groups_enabled`, `prefilled_groups_enabled`,
  `automatic_groups_config`, and `prefilled_groups_config` have no separate
  counterparts in `ExportSettings` (§4.21):
  - if both `automatic_groups_enabled` and `prefilled_groups_enabled` are
    `false`, `all_groups_enabled` and `all_groups_config` are copied verbatim
    with no caveat;
  - otherwise, the split group sheets are merged into the unified `all_groups`
    sheet: `all_groups_enabled` is set to `true`, `all_groups_config` is chosen
    with priority `all_groups_config` (if `all_groups_enabled` was `true`) >
    `prefilled_groups_config` (if `prefilled_groups_enabled` was `true`) >
    `automatic_groups_config`, and a caveat
    (`LegacyDataIgnored::SplitGroupExportSheets`) is emitted.
- All remaining export fields populate `ExportSettings` (§4.21), with
  `global.teacher_name_format` defaulting to `"SurnameOnly"`,
  `global.student_name_format` defaulting to `"SurnameAndFirstname"`, and
  `colloscope_config.display_periods` defaulting to `true`.

Constraints: `ExportConfig` must not coexist in the same document with
`DisplayConfig` (§4.18) or `ExportSettings` (§4.21).

### 4.17 `SubjectWeekPatterns`

*Introduced by spec 3; its entries declare `minimum_spec_version: 3`.*

Which week pattern restricts a subject's active weeks. Payload: keyed collection
of association rows, keyed by `subject_id`.

**Default:** `[]` — no subject is restricted by a week pattern.

```json
[
  { "subject_id": 3, "week_pattern_id": 12 }
]
```

An absent row means the subject follows the weeks' `interrogations` flags alone.
The key set is free: every present row carries real state (`week_pattern_id`), so
there is no neutral-content rule here.

Like every week pattern (§4.6), a subject's pattern can only **disable** weeks,
never enable one the schedule has off. A week is available for interrogations in
a subject only if the week's `interrogations` flag is set, the week's period is
not in the subject's `excluded_periods` (§4.2), the subject's pattern (if any)
does not exclude it, and the slot's own pattern (§4.7) does not exclude it. A week
the subject's pattern excludes is as unavailable for that subject as a week of an
excluded period.

The same pattern may be referenced by any number of subjects, and by slots and
incompatibilities as well: a single "interrogation pause" pattern is meant to be
shared.

Constraints: both ids exist; at most one row per subject (the keyed-collection
rule). A row may name a pattern that excludes weeks already unavailable to the
subject for another reason; that is redundant but valid.

### 4.18 `DisplayConfig`

*Introduced by spec 3; its entries declare `minimum_spec_version: 3` and
`needed_entry: false`.*

Visual presentation settings shared by the colloscope grid and spreadsheet
exports: color palette, per-week background color overrides, and per-slot text
orientation overrides. Payload: record.

**Default:**

```json
{
  "background_color": { "red": 255, "green": 255, "blue": 255 },
  "stripes_color_enabled": true,
  "stripes_color": { "red": 220, "green": 220, "blue": 230 },
  "no_interrogation_color": { "red": 140, "green": 140, "blue": 140 },
  "annotation_color_enabled": true,
  "annotation_color": { "red": 255, "green": 255, "blue": 0 },
  "incompat_violation_color_enabled": true,
  "incompat_violation_color": { "red": 255, "green": 140, "blue": 105 },
  "week_colors": [],
  "slot_orientations": []
}
```

Populated example:

```json
{
  "background_color": { "red": 240, "green": 240, "blue": 255 },
  "stripes_color_enabled": false,
  "stripes_color": { "red": 200, "green": 200, "blue": 200 },
  "no_interrogation_color": { "red": 128, "green": 128, "blue": 128 },
  "annotation_color_enabled": true,
  "annotation_color": { "red": 255, "green": 255, "blue": 0 },
  "incompat_violation_color_enabled": false,
  "incompat_violation_color": { "red": 220, "green": 80, "blue": 60 },
  "week_colors": [
    { "week_id": 9, "color": { "red": 0, "green": 128, "blue": 0 } }
  ],
  "slot_orientations": [
    { "slot_id": 8, "orientation": "Vertical" }
  ]
}
```

Fields:

- The eight palette fields are flat fields of the record: `background_color`,
  `stripes_color`, `no_interrogation_color`, `annotation_color`, and
  `incompat_violation_color` are colors (§3); `stripes_color_enabled`,
  `annotation_color_enabled`, and `incompat_violation_color_enabled` are bools.
- `week_colors` is a keyed collection of records `{"week_id", "color"}`, keyed
  by `week_id`. An absent row means the week has no explicit color override. The
  key set is free: a row is an override, whatever its color, so there is no
  neutral-content rule here.
- `slot_orientations` is a keyed collection of records
  `{"slot_id", "orientation"}`, keyed by `slot_id`, where `orientation` is
  `"Horizontal"` or `"Vertical"`. An absent row means the reader picks the
  orientation from the slot's subject: vertical when the subject allows several
  groups per interrogation (§4.2 `groups_per_interrogation`), horizontal
  otherwise. A present row wins verbatim, even when it equals that default. The
  key set is free: there is no neutral-content rule here.

In canonical form, the block is omitted when equal to the default above;
otherwise `week_colors` is sorted by `week_id` ascending and `slot_orientations`
is sorted by `slot_id` ascending.

Constraints: every `week_id` in `week_colors` exists (§4.1); every `slot_id` in
`slot_orientations` exists (§4.7); keys are unique in each collection (the
keyed-collection rule); `DisplayConfig` must not coexist in the same document
with `ExportConfig` (§4.16).

### 4.19 `IncompatLevels`

*Introduced by spec 3; its entries declare `minimum_spec_version: 3`.*

Default enforcement level of incompatibilities defined in `Incompatibilities`
(§4.8). Payload: keyed collection of rows, keyed by `incompat_id`, with a
**derived key set**: the meaningful keys are exactly the incompatibilities defined
in §4.8.

**Default:** `[]` — every incompatibility is `"hard"`.

```json
[
  { "incompat_id": 9, "level": "soft" },
  { "incompat_id": 10, "level": "not_enforced" }
]
```

`level` is `"hard"`, `"soft"`, or `"not_enforced"`:

- `"hard"` — strict incompatibility: must be respected;
- `"soft"` — best-effort incompatibility: respected when possible;
- `"not_enforced"` — disabled: ignored by the solver.

An absent row means `"hard"`. A row whose `level` is `"hard"` encodes the same
state — valid (provided `incompat_id` exists) but redundant, and omitted in
canonical form.

Constraints: `incompat_id` exists; at most one row per incompatibility (the
keyed-collection rule).

### 4.20 `IncompatOverrides`

*Introduced by spec 3; its entries declare `minimum_spec_version: 3`.*

Per-`(period, student, incompat)` enforcement level overrides. Payload: keyed
collection of rows, keyed by `(period_id, student_id, incompat_id)`.

**Default:** `[]` — no overrides.

```json
[
  { "period_id": 1, "student_id": 5, "incompat_id": 9, "level": "not_enforced" }
]
```

`level` uses the same encoding as in `IncompatLevels` (§4.19): `"hard"`, `"soft"`,
or `"not_enforced"`.

An absent row means the student follows the incompatibility's default level
(§4.19, `"hard"` when absent there). A present row wins verbatim — even when its
`level` is `"hard"` or matches the incompatibility's default level, so changing
the default never silently alters an explicit per-student override. The key set
is free: a row is an override, whatever its value, so there is no neutral-content
rule here.

Constraints: `period_id`, `student_id`, and `incompat_id` all exist; `student_id`
is assigned (§4.5) to the incompatibility's subject on `period_id`; at most one
row per `(period_id, student_id, incompat_id)` triple (the keyed-collection
rule). The incompatibility's `week_pattern_id` is not checked: an override is
valid even if the week pattern excludes every week of the period.

### 4.21 `ExportSettings`

*Introduced by spec 3; its entries declare `minimum_spec_version: 3` and
`needed_entry: false`.*

Spreadsheet export settings, free of visual palette data (which lives in
`DisplayConfig`, §4.18). Payload: record. No field references ids; everything is
local.

**Default:**

```json
{
  "global": {
    "teacher_name_format": "SurnameOnly",
    "student_name_format": "SurnameAndFirstname"
  },
  "colloscope_enabled": true,
  "all_groups_enabled": true,
  "per_group_list_enabled": true,
  "colloscope_config": {
    "sheet_name": "Colloscope",
    "extra_info_column_enabled": true,
    "extra_info_column_name": "Info",
    "teacher_email_enabled": true,
    "teacher_email": "Contact",
    "teacher_tel_enabled": false,
    "teacher_tel": "",
    "orientation": "Landscape",
    "display_periods": true,
    "display_week_dates": true,
    "display_annotations": true
  },
  "all_groups_config": {
    "sheet_name": "Tous les groupes",
    "orientation": null,
    "show_emails": true,
    "show_tel": false
  },
  "per_group_list_config": {
    "orientation": "Portrait",
    "show_emails": true,
    "show_tel": false,
    "center_vertically": false
  }
}
```

The shape is exactly the default above; notes:

- `global.teacher_name_format` is a bare string, one of `"SurnameOnly"`,
  `"FirstnameOnly"`, `"SurnameFirstname"`, `"FirstnameSurname"`, or
  `"InitialSurname"`.
- `global.student_name_format` is a bare string, one of `"SurnameAndFirstname"`,
  `"SurnameOnly"`, or `"FirstnameOnly"`.
- `orientation` is `"Portrait"` or `"Landscape"`; in `all_groups_config` it may
  be `null`, meaning auto-detect from the group count.
- `colloscope_config.display_periods` is a bool controlling whether the top
  period header row is written on the colloscope sheet.
- All strings are plain strings and may be empty. Every `..._enabled` field is a
  bool.

In canonical form, the block is omitted when equal to the default above.

Constraints: `ExportSettings` must not coexist in the same document with
`ExportConfig` (§4.16).

### 4.22 `UnifiedGroupLists`

*Introduced by spec 3; its entries declare `minimum_spec_version: 3` and
`needed_entry: true`. Supersedes `GroupLists` (§4.9).*

The unified group list definitions (their association to subjects is the
separate `GroupListAssociations` block, §4.10, and their student placements live
in `Colloscope.group_lists`, §4.15). Payload: keyed collection (by `id`).

**Default:** `[]` — no group lists.

```json
[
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
]
```

| Field | Type | Meaning |
|---|---|---|
| `id` | id | Group list id. |
| `name` | string | Display name (may be empty). |
| `students_per_group` | range of integers ≥ 1 | Allowed group size. |
| `group_names` | array of (non-empty string or `null`), **order-significant** | One element per group; its length **is** the group count. `null` = unnamed group. Group numbers used elsewhere are 0-based indices into this array. |

Unlike the legacy `GroupLists` block (§4.9), `UnifiedGroupLists` makes no
distinction between prefilled and automatic lists and stores neither placements
nor an explicit `excluded_students` set:

- **Placements** for every group list live in `Colloscope.group_lists` (§4.15).
- **Concerned students** for a list `L` are derived from `GroupListAssociations`
  (§4.10) and `Assignments` (§4.5): the union `S(L)` of students assigned to
  every `(period_id, subject_id)` pair associated with `L` (empty when `L` has
  no associations).

In canonical form, the block is omitted when empty (`[]`); otherwise entries are
sorted by `id` ascending.

Constraints: `students_per_group` satisfies `min <= max` (with `min >= 1`);
every non-null element of `group_names` is a non-empty string; ids are globally
unique (§3); `UnifiedGroupLists` must not coexist in the same document with
`GroupLists` (§4.9).

## 5. Forward compatibility

The format evolves by these rules, which a robust reader or writer can rely on:

- **Block names are permanent.** The meaning and shape of a block name never
  changes once published. When a block's shape must change, a **new block name** is
  introduced with a higher `minimum_spec_version`. Likewise, a block's **default
  state is frozen forever**: changing a default also requires a new block name.
- **New aspects of the state get new blocks**, with `minimum_spec_version` set to
  the spec revision that introduces them.

How future spec revisions use this mechanism — which names they introduce, whether
they keep emitting superseded names alongside new ones for the benefit of older
readers, which blocks are needed — is decided by those revisions; this document
only fixes the mechanism itself.

A conforming reader therefore behaves as follows:

- A block whose name it recognises is read per its spec; the block must declare
  that name's canonical `minimum_spec_version` and `needed_entry` values.
- The **absence** of any block it recognises means that block's default state.
  This is what keeps older files readable by newer applications: they simply lack
  the newer blocks.
- A block whose name it does **not** recognise: if `needed_entry` is `true`, the
  reader must refuse the file (it cannot faithfully represent the document); if
  `false`, the reader may skip the block and proceed, and should inform the user —
  in particular, rewriting the file will drop the skipped block.

Writers get the mirror-image benefit from the canonical form's omit-defaults rule
(§3): a document only carries blocks for the features actually used, so a file
demands the spec level of its *content*, not of the application that wrote it. A
newer application that never uses a newer feature keeps producing files that older
readers open cleanly.

The spec-3 blocks `SubjectWeekPatterns` (§4.17), `IncompatLevels` (§4.19),
`IncompatOverrides` (§4.20), and `UnifiedGroupLists` (§4.22) declare
`needed_entry: true`. A spec-2 reader must therefore **refuse** a file carrying
any of them rather than skip it: they define core scheduling parameters (active
weeks, incompatibility enforcement, or group lists), so dropping them would
silently misread the document.

The spec-3 blocks `DisplayConfig` (§4.18) and `ExportSettings` (§4.21) declare
`needed_entry: false`. They are pure presentation and export-formatting data, so
a spec-2 reader skips them and informs the user; rewriting the file drops them,
falling back to the default display configuration and default export settings.

In the reverse direction, spec-3 readers maintain backward compatibility with
spec-2 files by automatically migrating superseded blocks (`GroupLists` §4.9 and
`ExportConfig` §4.16). When a migration cannot preserve deprecated spec-2
semantics losslessly — an automatic group list whose `excluded_students`
complement differs from the derived concerned students (§4.9), or an
`ExportConfig` enabling the retired split group sheets (§4.16) — the reader
still opens the file and surfaces a legacy-data caveat (`LegacyDataIgnored`) so
the user or caller is warned before overwriting the original file.

## 6. Complete example

A small, internally consistent document in canonical form: one period of two weeks,
one subject, one teacher, two students, one week pattern, one slot, one group list,
and a partially filled colloscope. `Incompatibilities`, `Pairings`, `SlotPairings`,
`Balancing`, `SubjectWeekPatterns`, `DisplayConfig`, `IncompatLevels`,
`IncompatOverrides`, and `ExportSettings` are in their default state and therefore
omitted (and the superseded `GroupLists` and `ExportConfig` blocks are never
emitted by spec-3 writers). Because the document defines a group list, it carries
`UnifiedGroupLists` (`minimum_spec_version: 3`, last in canonical block order) and
therefore requires a spec-3 reader.

```json
{
  "header": {
    "file_type": "Collomatique",
    "produced_with_version": "0.1.0-alpha.0.99",
    "file_content": "Colloscope"
  },
  "entries": [
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "GeneralPlanning": {
          "first_week": "2026-08-31",
          "periods": [
            {
              "id": 1,
              "weeks": [
                { "id": 9, "interrogations": true, "annotation": "Rentrée" },
                { "id": 10, "interrogations": true, "annotation": null }
              ]
            }
          ]
        }
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "Subjects": [
          {
            "id": 2,
            "name": "Mathématiques",
            "interrogation_parameters": {
              "students_per_group": { "min": 1, "max": 2 },
              "groups_per_interrogation": { "min": 1, "max": 1 },
              "duration_minutes": 60,
              "take_duration_into_account": true,
              "periodicity": { "ExactlyPeriodic": { "periodicity_in_weeks": 2 } }
            },
            "excluded_periods": []
          }
        ]
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "Teachers": [
          {
            "id": 3,
            "surname": "Rogue",
            "firstname": "Severus",
            "tel": null,
            "email": "rogue@poudlard.fr",
            "subjects": [2]
          }
        ]
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "Students": [
          {
            "id": 4,
            "surname": "Potter",
            "firstname": "Harry",
            "tel": "0601020304",
            "email": null,
            "excluded_periods": []
          },
          {
            "id": 5,
            "surname": "Granger",
            "firstname": "Hermione",
            "tel": null,
            "email": "hermione@poudlard.fr",
            "excluded_periods": []
          }
        ]
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "Assignments": [
          { "period_id": 1, "subject_id": 2, "students": [4, 5] }
        ]
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "WeekPatterns": [
          { "id": 6, "name": "Toutes les semaines", "excluded_weeks": [] }
        ]
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "Slots": [
          {
            "subject_id": 2,
            "slots": [
              {
                "id": 7,
                "teacher_id": 3,
                "start": { "day": "monday", "time": "14:00" },
                "extra_info": "Salle 101",
                "week_pattern_id": 6,
                "cost": 0
              }
            ]
          }
        ]
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "GroupListAssociations": [
          { "period_id": 1, "subject_id": 2, "group_list_id": 8 }
        ]
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "Settings": {
          "global": {
            "interrogations_per_week_min": null,
            "interrogations_per_week_max": { "soft": true, "value": 3 },
            "max_interrogations_per_day": null
          },
          "students": []
        }
      }
    },
    {
      "minimum_spec_version": 2,
      "needed_entry": true,
      "content": {
        "Colloscope": {
          "interrogations": [
            { "slot_id": 7, "week_id": 9, "assigned_groups": [0] }
          ],
          "group_lists": [
            {
              "group_list_id": 8,
              "students": [
                { "student_id": 4, "group": 0 },
                { "student_id": 5, "group": 0 }
              ]
            }
          ]
        }
      }
    },
    {
      "minimum_spec_version": 3,
      "needed_entry": true,
      "content": {
        "UnifiedGroupLists": [
          {
            "id": 8,
            "name": "Groupes de maths",
            "students_per_group": { "min": 1, "max": 2 },
            "group_names": ["Groupe 1", null]
          }
        ]
      }
    }
  ]
}
```
