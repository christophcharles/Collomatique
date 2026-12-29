import collomatique
from collomatique import SolverOptions, SolverWarning

# The three non-blocking warnings, in fixed declaration order.
NAMES = [
    "FIRST_SOLUTION_WITH_EXACT_ONLY",
    "SEED_IGNORED_WITHOUT_HEURISTIC",
    "EXCEEDS_AVAILABLE_CPUS",
]

members = [getattr(SolverWarning, name) for name in NAMES]
for member in members:
    assert isinstance(member, SolverWarning)
assert len(set(members)) == len(NAMES)
assert SolverWarning.__module__ == "collomatique"

# Equality and hashing.
assert SolverWarning.EXCEEDS_AVAILABLE_CPUS == SolverWarning.EXCEEDS_AVAILABLE_CPUS
assert (
    SolverWarning.FIRST_SOLUTION_WITH_EXACT_ONLY
    != SolverWarning.SEED_IGNORED_WITHOUT_HEURISTIC
)
assert (
    len(
        {
            SolverWarning.SEED_IGNORED_WITHOUT_HEURISTIC,
            SolverWarning.SEED_IGNORED_WITHOUT_HEURISTIC,
        }
    )
    == 1
)

LOOKUP = {member: name for member, name in zip(members, NAMES)}


def names(warnings):
    assert isinstance(warnings, tuple)
    return tuple(LOOKUP[w] for w in warnings)


# Auto presets and default options never warn.
assert SolverOptions().warnings() == ()
assert SolverOptions.optimize().warnings() == ()
assert SolverOptions.search().warnings() == ()

# Pure auto mode `(None, None)` never warns even with stop_on_first_solution and seed.
assert (
    SolverOptions(
        heuristic_threads=None,
        highs_threads=None,
        stop_on_first_solution=True,
        seed=42,
    ).warnings()
    == ()
)

# Exact-only with auto HiGHS threads: warns on first_solution and seed, never on CPUs.
exact_auto = SolverOptions(
    heuristic_threads=0,
    highs_threads=None,
    stop_on_first_solution=True,
    seed=42,
)
assert names(exact_auto.warnings()) == (
    "FIRST_SOLUTION_WITH_EXACT_ONLY",
    "SEED_IGNORED_WITHOUT_HEURISTIC",
)

# Exact-only with huge explicit HiGHS threads: all three warnings in declaration order.
crowded_exact = SolverOptions(
    heuristic_threads=0,
    highs_threads=4096,
    stop_on_first_solution=True,
    seed=7,
)
assert names(crowded_exact.warnings()) == (
    "FIRST_SOLUTION_WITH_EXACT_ONLY",
    "SEED_IGNORED_WITHOUT_HEURISTIC",
    "EXCEEDS_AVAILABLE_CPUS",
)
assert SolverWarning.EXCEEDS_AVAILABLE_CPUS in crowded_exact.warnings()

# Hybrid with excessive thread count only emits EXCEEDS_AVAILABLE_CPUS.
crowded_hybrid = SolverOptions(
    heuristic_threads=2048,
    highs_threads=2048,
    stop_on_first_solution=True,
    seed=7,
)
assert crowded_hybrid.warnings() == (SolverWarning.EXCEEDS_AVAILABLE_CPUS,)

# The sentence of each warning, pinned in Rust against `collomatique_ui_text`.
sentences = {name: str(member) for member, name in LOOKUP.items()}

# `0 + 0` is refused at the boundary with ValueError, just as `model.solve` refuses it.
try:
    SolverOptions(heuristic_threads=0, highs_threads=0).warnings()
except ValueError as error:
    both_zero_error = str(error)
else:
    raise AssertionError("0 + 0 threads must raise ValueError")
