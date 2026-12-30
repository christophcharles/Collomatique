import dataclasses

import collomatique

# No document is opened here. `SolverOptions` names no entity — it says how a
# solve is run, not what it recomputes — so it crosses the boundary with
# nothing to resolve against.

# The field order, which positional construction depends on.
assert [f.name for f in dataclasses.fields(collomatique.SolverOptions)] == [
    "heuristic_threads",
    "highs_threads",
    "stop_on_first_solution",
    "time_limit",
    "seed",
]

assert collomatique.SolverOptions.__module__ == "collomatique"

# Defaults match « Optimisation complète »: automatic thread allocation,
# continuous optimization, no time limit, fresh seed per run.
bare = collomatique.SolverOptions()
assert bare.heuristic_threads is None
assert bare.highs_threads is None
assert bare.stop_on_first_solution is False
assert bare.time_limit is None
assert bare.seed is None

optimize = collomatique.SolverOptions.optimize()
assert isinstance(optimize, collomatique.SolverOptions)
assert optimize == bare

search = collomatique.SolverOptions.search()
assert isinstance(search, collomatique.SolverOptions)
assert search == collomatique.SolverOptions(
    heuristic_threads=1,
    highs_threads=0,
    stop_on_first_solution=True,
    time_limit=None,
    seed=None,
)

# Spelled-out non-default values, including seed=0 and max u64 seed.
spelled_out = collomatique.SolverOptions(
    heuristic_threads=2,
    highs_threads=4,
    stop_on_first_solution=True,
    time_limit=60,
    seed=42,
)
exact_only = collomatique.SolverOptions(
    heuristic_threads=0,
    highs_threads=2,
    stop_on_first_solution=False,
    time_limit=1,
    seed=0,
)
max_seed = collomatique.SolverOptions(
    heuristic_threads=2,
    highs_threads=0,
    stop_on_first_solution=False,
    time_limit=None,
    seed=(1 << 64) - 1,
)

# The values the boundary must refuse. They construct without complaint (a dumb
# dataclass) and Rust extracts each one and checks both exception type and text.
both_zero = collomatique.SolverOptions(heuristic_threads=0, highs_threads=0)
negative_heuristic = collomatique.SolverOptions(heuristic_threads=-1)
negative_highs = collomatique.SolverOptions(highs_threads=-2)
bool_heuristic = collomatique.SolverOptions(heuristic_threads=True)
bool_highs = collomatique.SolverOptions(highs_threads=False)
str_heuristic = collomatique.SolverOptions(heuristic_threads="x")
float_highs = collomatique.SolverOptions(highs_threads=1.5)
bad_stop = collomatique.SolverOptions(stop_on_first_solution=1)
zero_limit = collomatique.SolverOptions(time_limit=0)
negative_limit = collomatique.SolverOptions(time_limit=-5)
bool_limit = collomatique.SolverOptions(time_limit=True)
str_limit = collomatique.SolverOptions(time_limit="x")
negative_seed = collomatique.SolverOptions(seed=-1)
huge_seed = collomatique.SolverOptions(seed=1 << 64)
bool_seed = collomatique.SolverOptions(seed=False)
str_seed = collomatique.SolverOptions(seed="x")
not_an_options = 42
