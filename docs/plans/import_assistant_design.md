# Import assistant — design document

> **Outdated — do not take this document at face value.**
> Parts of this design (in particular pass 1, tuples, and how import parameters
> are passed to generated scripts) have been reconsidered. A new design document
> is currently being written in `docs/plans/import_assistant_design_v2.md`.
> Keep this file only as historical context for the reading layer (`generic/sheets`)
> and the `sheet_params` widget already implemented.

## Context

Entering data into Collomatique by hand is painful. The Python API and scripting
support solve this for well-known cases (the Pronote web export import), but any
deviation from those cases is painful again.

The import assistant addresses the general case. Starting from a CSV file or a
calc sheet (xlsx, ods), it offers an interface to define importation rules.
These rules are used to build a **Python script** that actually performs the
import. Generating a script — rather than importing directly — means the user
can adjust the script afterwards, and reuse it with several files or over
several years.

This supersedes the sketch in `docs/todos/todo_csv_import_dialog.md` and the
old students-only CSV dialog from the CollesAssist prototype. The closest
existing model for the *generated script* is
`scripts/import_pronote_web_2026_05_06.py`.

## Settled decisions

### Reading layer

- Calc sheets are read in Rust with the `calamine` crate; CSV with the `csv`
  crate. The document import code presents a **generic table view** independent
  of the underlying format, so everything downstream is format-agnostic.
- This code lives in its own crate (not in the gtk4 crate): `generic/sheets`.
- The same code is exposed in the Collomatique Python module, so generated
  scripts read files through the exact same path as the assistant's preview.
  One parser, two consumers — this limits divergence errors between what the
  assistant showed and what the script reads.
- A cell is a **typed** value (text, number, boolean, date, time, duration,
  error, empty), faithful to what the document holds. Format uniformity is
  the job of the **accessors**, which *convert*: asking a cell for a date
  returns the native date on a calc sheet and parses the text on a CSV, in
  ISO or French form. That way one generated script eats CSV, ods and xlsx
  alike.
- Rows and columns have both a **stable identity** — the position in the
  original document, header row included in the numbering — and a current
  position. The assistant works with identities, so re-parsing with other
  parameters does not silently rebind anything; the generated script, which
  is self-sufficient, works with positions.
- **CSV encoding is an import parameter** (French exports are often
  Windows-1252). The chosen encoding always wins; the assistant merely
  pre-fills it with a guess.

### Python entry point

- The Python module provides a `current_sheet`-like function (name can be
  adjusted) that works like `current_document`: it gets the file from the RPC
  when the host provides one, and opens a file dialog otherwise.
- At least for the first version, "open csv" and "open sheet" are probably
  distinct entry points in the API, so that the burnt-in parameters make sense
  for each format and the file dialog gets the correct file-type filters.
- **First version:** the import parameters chosen in the assistant (CSV
  separator, header line, sheet selection, etc.) are **burnt into the generated
  script**. Only the file path travels: on a rerun through "Exécuter un
  script", no path is provided, so the script opens a file dialog. A true
  import dialog on rerun would depend on the GUI-for-Python-scripts question,
  which is not solved; future versions will do better.

### Execution

- "Exécuter" runs the script through the existing run-python-script path
  (subprocess worker, result committed back as one undo slot). The only new
  need is feeding the selected file's path along.
- The generated script uses the standard shape: `clm.default_document(...)`
  then `doc.save()`. This works identically hosted and standalone —
  `default_document` takes the document from the host and `save` sends it back.
- A `doc.transaction(...)` wrapper is not needed for undo when run as a script,
  but it is included anyway: it makes the script well-behaved if someone runs
  it through the REPL.

### Rule model: two passes

The rules definition decomposes into two passes.

**Pass 1 is typing.** The content of columns is mapped to typed data — this
can be an entity (Subject, Student, Teacher, …) or a plain value (Time, Date,
String, …). Because the source is a CSV/sheet cell, an empty value is always
possible, so the natural shape is `Option<T>`.

- The data for one typed value can be taken from a **view** reading *several*
  columns. The columns systematically go through a **transformer**, whose
  output can also be a tuple (one column can therefore produce several typed
  values — e.g. a full-name column yielding surname + firstname).
- Some default transformers are provided: decompose a name into surname +
  firstname, read a time, etc.
- The transformer *idea* is settled; its precise shape is **not**. It is not
  decided whether a transformer outputs tuples of strings or directly typed
  data, and if the latter, whether it can include a lookup phase. To be
  explored but not settled: letting the user *rewrite* some values here, and
  some facility to write your own transformer.
- Types must accommodate NULL/None values. It *might* be useful to let a view
  refuse None (a time column that *must* contain a time), but the option to
  allow None must exist.

**Pass 2 is actions.** A few actions fed by the typed data are applied in
succession, once per row. Some actions (e.g. add student) return a value that
can be reused by later rules, so rules execute in a specific order.

- The entry data for each rule is presented with drop-down lists offering all
  the *things* of the correct type: tuple elements from views, results from
  previous rules, etc.
- Rules reference their inputs by stable identity, never by positional index
  into a list that gets rebuilt when the user goes back and re-parses. This is
  an improvement over the CollesAssist dialog, which had neither a generated
  script nor a back-and-forth workflow: going back to an earlier panel and
  changing it is precisely what stable identity buys. For **views**, stable
  identity across edits still has edge cases to discuss.

**Idempotency of pass 1.** In the first pass it is useful to match existing
values and to add missing ones — for instance auto-creating subjects. It is
settled that a second execution must **not** add them again (typical case: two
ECG classes sharing a colloscope run the same script; shared subjects must not
be duplicated). So the behaviour is a kind of lookup-or-create. The precise
API for this is not yet defined — and the generated code for it must stay
clear to a user reading the script, which is a constraint on the design, not an
afterthought.

**Pass 2 makes no idempotency promise** in the first version. Importing a
class adds its students; rerunning on the same file adds them again. Not
overengineered for now; future versions may do better.

**None handling, first implementation (may evolve):** when a value needed by a
rule is None, the rule is ignored — presumably the whole row is. Ignored rows
are **counted and reported** (settled).

**Row subsetting** is kept from the old CollesAssist behaviour: import all
rows, a line range, or a hand-picked selection.

### GUI

- The assistant opens from a button in the header bar, to the right of the
  undo/redo buttons: a blue button (yellow while the feature is being
  developed) titled "Assistant d'importation".
- Clicking it opens a file dialog for a CSV/calc sheet, then the assistant
  window opens. It has several panels in a stack with left/right animation:
  1. **Import parameters**, adapted to the document being imported: CSV gets
     separator, header-line switch, etc.; sheets get sheet selection; a column
     separator is irrelevant to an ods file.
  2. **Pass 1 configuration** (typing/views).
  3. **Pass 2 configuration** (rules).
  4. **The Python code.** Intentionally minimal for the first version: it
     shows the generated script; "Exécuter" sits in the top right corner
     (replacing the "Suivant" button of the earlier panels), and "Enregistrer
     le script" (probably at the bottom) just saves the file. Editing the
     script is done in an external editor for now.
- Navigation is bidirectional: "Précédent" in the top left corner on most
  panels, and the panels preserve their configuration as much as possible when
  earlier ones are modified.
- There is an option *somewhere* to cancel the assistant (placement not
  decided), preceded by a warning dialog.
- The details of panels 2 and 3 are not settled yet.
- The import-parameters logic is reusable: the document-reading logic is in its
  own crate (see above), and the configuration *widget* lives in its own module
  so it can be reused elsewhere if needed.

## Open questions

- Precise shape of transformers (strings vs typed output, lookup phase or not,
  user-defined transformers, value rewriting).
- Precise lookup-or-create API, including the identity key per entity kind
  (name for subjects; teachers, etc. to be decided), and how to keep the
  generated code readable.
- Stable identity for views when earlier panels are edited (edge cases).
- Drift reporting — should the script report file values that have no mapping
  at all (a new option value appears next year)? To be discussed, not settled.
- Detailed design of panels 2 and 3.
- Placement of the cancel control.
- Final names of the Python entry points (open csv vs open sheet).
