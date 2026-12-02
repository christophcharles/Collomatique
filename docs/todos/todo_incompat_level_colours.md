# TODO: Differentiated colours by incompatibility level

In the initial soft-incompatibilities implementation, every violated cell in
the colloscope grid and in the xlsx export uses a single highlight colour
regardless of whether the violation is `Hard`, `Soft`, or `NotEnforced`.

`incompat_violations(slot, week)` already returns the resolved
`IncompatLevel` for each violation, so both surfaces can later distinguish
levels visually:

- **GUI (`colloscope_display.rs`)**: distinct CSS classes / colours for hard
  vs soft vs not-enforced violations (and a clear priority rule when a single
  cell carries violations of mixed levels, e.g. hardest level wins).
- **XLSX (`colloscopes/xlsx` and `scripts/custom_export_xlsx.py`)**: matching
  cell background palette and optional legend note.
