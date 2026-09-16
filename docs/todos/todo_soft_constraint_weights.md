# TODO: Custom weights for soft constraints

Today every soft family is calibrated on one hard-coded constant,
`weights::BASE` in `constraints-colloscopes`. The rotations, the soft
avoid-twice-in-a-row, the soft limits and the soft pairings all use it. The user
should be able to change these weights.

This touches four layers:

- **constraints-colloscopes** — the weights become parameters of the model
  build instead of a constant.
- **state** — the colloscope state carries the weights.
- **storage** — spec 3 carries them. Spec 3 has not shipped in any release yet:
  it arrived with `73d0974d` (Sep 4), after `v0.1.0-alpha.4` (Aug 31), and no
  tag contains it. So we can still change spec 3 freely, without a spec 4.
- **GUI** — expose the weights.

Not settled yet: how fine the weights are (one per family? per subject?), and
their range and default values.
