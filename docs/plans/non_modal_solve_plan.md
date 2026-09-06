# Non-modal solver window — three-phase plan

> **Temporary document.** It exists only to coordinate the work on the
> `non_modal_solve` branch and will be deleted when the work is done. It must
> not be referenced from any part of the code, comments included.

## Why

Today, running the solver on a colloscope (`colloscopes/gtk4/src/editor/run_solver.rs`)
opens a *modal* window. While the solver runs, the document is frozen. The only
interaction with an incumbent is "Valider les modifications", which kills the
solver, closes the window, and installs the best solution found so far. There
is no way to *look* at an incumbent — inspect the colloscope it produces, keep
it or undo it — while the solver keeps searching for a better one.

The goal: after the (still modal) configuration chain, the solver window
becomes non-modal. The user can import the current incumbent into the document
at any time, examine it, undo it, save it — and the solver keeps running. When
a better incumbent arrives, they can import again. Each import is one normal
undo slot.

## Settled design decisions

These were discussed and decided; implementation plans for each phase must not
reopen them.

**The configuration chain stays modal.** The `config_dialog` → `loading_dialog`
(model build) sequence keeps its current modality. Only the solve window
itself (`run_solver::Dialog`) becomes non-modal. Consequence: the config chain
can only ever happen once at a time, which is what scopes phase 3 cleanly.

**Buttons.** In the solver window's header bar:

- "Annuler" becomes **"Fermer"**. Always sensitive. It is the close button of
  the window (the header keeps `set_show_start_title_buttons: false` /
  `set_show_end_title_buttons: false`; no separate WM close button is added).
  While the solver is running, clicking it shows the existing
  `warning_running` confirmation, with a *generic* body text along the lines
  of « Êtes-vous sûr de vouloir fermer ? Toute donnée non importée sera
  perdue. ». Deliberately generic: whether a previous import "landed" is
  unknowable in general (the user may have imported then undone, or imported
  from another run), so the text does not try to be smart about it.
- "Valider les modifications" becomes **"Importer la solution"**, styled
  `suggested-action` (not `destructive-action` — the action is now additive
  and undoable). Sensitive iff an incumbent exists. Clicking it does **not**
  close the window and does **not** kill the solver: it emits the incumbent's
  config (a clone — no `.take()`) so the parent installs it as an op. The
  current « pas encore prouvé l'optimalité » confirmation is **dropped** for
  this button: importing is undoable and the solve continues, so the warning
  is pure friction.
- When the solve ends naturally, the button relabels to **"Accepter la
  solution"**; clicking it imports the final solution and *does* close the
  window. With no usable solution (infeasible / error), it stays insensitive
  and "Fermer" is the only exit.

**WM close requests route through "Fermer".** The window currently has no
`connect_close_request` handler at all, so Alt-F4 / a WM close is unhandled.
Non-modal, that path becomes reachable and must go through the same
confirmation as "Fermer" (the `warning_changed.rs` pattern:
`connect_close_request` → input message → `Propagation::Stop`).

**Import is all-or-nothing.** The imported solution becomes a normal
`ColloscopeUpdateOp::InstallColloscope`. If the document changed since the
solve was launched and the solution no longer fits (deleted student, removed
week, …), the state layer rejects the whole op with a precise
`InstallColloscopeError`, `dry_apply` works on a clone so the document is
untouched, and the editor's existing error dialog shows the reason. No partial
or filtered import: a solution with holes punched in it looks valid but is not
one the solver produced.

**The decode env is pinned at solve launch.** `ColloscopeInput::SolveResult`
currently decodes the solution with `self.get_ilp_problem()` — the *current*
computation artifact. That is only correct because modality freezes the
document. Non-modal, the artifact can be rebuilt (or absent, mid-debounce)
while the solve runs, so the `Parameters` snapshot that the model was built
from must be captured when the solve is launched and used for
`convert::build_colloscope` on every import from that solve. Validation
against the *current* document then belongs to the state layer (previous
point). Pinning per solve is also exactly the per-instance state phase 3
needs.

**Silent drops become errors.** The two `if let Some(...)` silent drops in the
`SolveResult` path (`get_ilp_problem()` returning `None`, `build_colloscope`
returning `None`) must not survive: with a pinned env the first disappears,
and the second becomes an error dialog (the Python binding already treats it
as an error).

**Panic audit.** Several places in the current code assume that generated ops
always land (`unwrap`/`expect` on apply paths, and the op's own `panic!` arms
for errors outside its vocabulary). Once the document can change under a
running solve, a rejected `InstallColloscope` is a *normal* outcome. Each
phase-1 implementation step that touches the op path must check that the
failure surfaces as the error dialog, never as a panic.

## Phase 1 — single-instance non-modal solve

The feature above, with the single, long-lived `run_solver::Dialog` controller
kept as is:

- `set_modal: true` removed; button relabels, styling, sensitivity and the
  new import-without-closing flow; `connect_close_request`; new warning texts.
- Pinned env in the `Colloscope` parent; `SolveResult` decodes against it;
  error dialogs replace the silent drops; panic audit of the op path.
- Re-entry guard: with the window non-modal, the solve launch path is
  reachable while a solve runs. Until phase 3, launching a new solve must be
  insensitive while one is in flight.
- "Importer la solution" stays sensitive after an import (no gray-out yet —
  that is phase 2). Importing the same incumbent twice produces an empty diff,
  which is harmless.

## Phase 2 — gray out "Importer" when there is nothing to import

Desired behavior: the button is insensitive when the *current document
colloscope* is already equal to what the incumbent would install. This is the
correct criterion (rather than "already imported once"): after an import
followed by an undo, or an import from another run, the button must come back.

This needs the incumbent converted to a `Colloscope` eagerly (on arrival) and
compared against the document's colloscope on every data update, with the
result pushed into the dialog as a sensitivity input. Kept out of phase 1
because getting it right involves the parent watching document updates on
behalf of the dialog.

## Phase 3 — multiple simultaneous solves

The config chain stays modal, so configuration is serialized; but at the end
of the chain, instead of reusing one long-lived dialog controller, a **new
`run_solver::Dialog` controller is spawned per solve** and kept in a
collection in the parent (first dynamic multi-window pattern in the codebase;
Relm4 supports creating controllers outside `init` and dropping them on
close). Each instance owns its pinned env and its subprocess, so solves are
independent; imports from different solves are just successive
`InstallColloscope` ops. The phase-1 re-entry guard is then lifted.

Open points to settle in the phase-3 implementation plan (not before):
lifecycle of closed controllers, routing of `SolveResult` per instance,
window titles distinguishing the runs, and how phase 2's equality tracking
fans out to several dialogs.
