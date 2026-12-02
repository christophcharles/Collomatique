# TODO: Quick-override incompatibility from a violated colloscope cell

Once soft and non-enforced incompatibilities highlight violated cells in the
colloscope grid (with a tooltip listing the conflicting students and
incompatibilities), offer a direct shortcut from the cell itself:

- Clicking (or right-clicking) a violated cell shows the conflicting
  `(student, incompat)` pairs for that cell's period and offers a quick
  action such as *Ne plus appliquer pour X sur cette période*.
- The action emits the existing `SetStudentLevel` op (one undo slot), so the
  "case by case" negotiation workflow can happen right where the teacher
  reads the colloscope, while the dedicated exceptions panel remains the
  place to review and manage the full set.
