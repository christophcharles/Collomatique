# Agent Guidelines for Collomatique

This file records core architectural and UX invariants that must be preserved across changes.

## GTK4 UI Interaction Model (Panels vs. Modals)

Keep the interaction model strictly uniform across the GTK4 application (`colloscopes/gtk4`):

- **Panels apply actions immediately.** Inside main panels, each user action directly emits an `UpdateOp`, records an undo/redo step, and triggers `warning_op_dialog` before applying a destructive change.
- **Modals are transactional and perform a single operation.** Inside modal dialogs, edits mutate only local form state and are applied all at once on **Valider** (as a single `UpdateOp` / undo entry) or discarded entirely on **Annuler** / `Escape`.
- **Destructive warnings (`warning_op_dialog`) only precede real document mutations**, never draft/uncommitted changes.
- Do not wrap multi-operation management panels in modal windows. When a dense or secondary management view should stay out of the default sidebar, mark it as an advanced panel (`PanelNumbers::is_advanced`) and navigate to it from shortcuts instead.

## `collomatique-ops` and Python API Parity

- Every operation added to or changed in `collomatique-ops` (`colloscopes/ops`) must have a corresponding Python API binding in `colloscopes/python`, with tests covering it.
