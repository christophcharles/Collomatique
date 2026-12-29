import datetime
import gc
import threading

import collomatique as clm

# ------------------------------------------------------ Legacy surface removed

for removed in (
    "NoEngine",
    "ConductorStrategy",
    "ConductorWarning",
    "DefaultConfig",
    "WarmStartConfig",
    "IncrementalConfig",
    "FuzzyConfig",
):
    assert not hasattr(clm, removed), f"{removed} should be removed from collomatique"

# ------------------------------------------------------- SolveStatus vocabulary

STATUS_NAMES = [
    "OPTIMAL",
    "FEASIBLE",
    "INFEASIBLE",
    "NO_SOLUTION",
    "ERROR",
]
status_members = [getattr(clm.SolveStatus, name) for name in STATUS_NAMES]
for member in status_members:
    assert isinstance(member, clm.SolveStatus)
assert len(set(status_members)) == len(STATUS_NAMES)
assert clm.SolveStatus.__module__ == "collomatique"
assert clm.SolveStatus.INFEASIBLE == clm.SolveStatus.INFEASIBLE
assert clm.SolveStatus.OPTIMAL != clm.SolveStatus.INFEASIBLE
assert len({clm.SolveStatus.OPTIMAL, clm.SolveStatus.OPTIMAL}) == 1
status_sentences = {
    name: str(member) for name, member in zip(STATUS_NAMES, status_members)
}


def tiny_document(*, slot_hours=(8, 10)):
    """Build a small colloscope document; 2 slots is feasible, 1 slot is infeasible."""
    doc = clm.new_document()
    with doc.transaction("Fixture"):
        period = doc.periods.add(2).created
        maths = doc.subjects.add(
            clm.SubjectData(
                "Maths",
                interrogation=clm.InterrogationData(
                    students_per_group=(2, 2),
                    groups_per_interrogation=(1, 1),
                    duration=60,
                    periodicity=clm.EveryNWeeks(1),
                ),
            )
        ).created
        teacher = doc.teachers.add(
            clm.TeacherData("Emmy", "Noether", subjects={maths})
        ).created
        students = [
            doc.students.add(clm.StudentData(f"Prenom{i}", f"Nom{i}")).created
            for i in range(4)
        ]
        for hour in slot_hours:
            doc.slots.add(
                clm.SlotData(
                    maths, teacher, clm.Weekday.MONDAY, datetime.time(hour, 0)
                )
            )
        group_list = doc.group_lists.add(
            clm.GroupListData(
                "Groupes",
                students_per_group=(2, 2),
                group_names=["A", "B"],
            )
        ).created
        doc.colloscope.set_group_list(
            group_list,
            {
                students[0]: 0,
                students[1]: 0,
                students[2]: 1,
                students[3]: 1,
            },
        )
        for student in students:
            doc.assignments.set(period, maths, student, True)
        doc.group_lists.set_association(period, maths, group_list)
    return doc


# ---------------------------------------------- Feasible solve: search() preset

doc = tiny_document()
model = doc.build_colloscope_model(clm.ColloscopeSolveConfig())

progress_events = []
run = model.solve(clm.SolverOptions.search(), on_progress=progress_events.append)
assert not hasattr(run, "kill"), "SolveRun no longer exposes kill()"
outcome = run.wait()
assert outcome.status in (clm.SolveStatus.FEASIBLE, clm.SolveStatus.OPTIMAL)
assert outcome.colloscope is not None
assert outcome.objective is not None
assert run.wait() is outcome
assert repr(run) == "<SolveRun: finished>"
assert progress_events, "expected at least one SolveProgress event"
assert isinstance(progress_events[-1], clm.SolveProgress)
assert isinstance(run.progress(), clm.SolveProgress)

doc.colloscope.install(outcome.colloscope)
assert model.blame(outcome.colloscope) == []

# ------------------------------------- Default options (optimize) + HiGHS logs

default_run = model.solve()
default_outcome = default_run.wait()
assert default_outcome.status == clm.SolveStatus.OPTIMAL
assert default_outcome.colloscope is not None
assert default_outcome.objective is not None
assert default_outcome.bound is not None

highs_logs = []
exact_run = model.solve(
    clm.SolverOptions(heuristic_threads=0, highs_threads=1, time_limit=10),
    on_log=highs_logs.append,
)
exact_outcome = exact_run.wait()
assert exact_outcome.status == clm.SolveStatus.OPTIMAL
assert exact_outcome.colloscope is not None
assert highs_logs, "expected HiGHS console log lines when on_log is provided"

# ----------------------------------------------------------- Deterministic seed

seeded_opts = clm.SolverOptions(
    heuristic_threads=1,
    highs_threads=0,
    stop_on_first_solution=True,
    seed=12345,
)
seed_out_1 = model.solve(seeded_opts).wait()
seed_out_2 = model.solve(seeded_opts).wait()
assert seed_out_1.objective == seed_out_2.objective
assert seed_out_1.colloscope == seed_out_2.colloscope

# ---------------------------------------------------------- Cooperative stop()

stop_run = model.solve(clm.SolverOptions(heuristic_threads=1, highs_threads=0, time_limit=10))
stop_run.stop()
stop_outcome = stop_run.wait()
assert stop_outcome.status in set(status_members)
# Calling stop() again after completion is a safe no-op.
stop_run.stop()

# ---------------------------------------------- Callback exceptions propagate

def boom_progress(_progress):
    raise RuntimeError("progress boom")


failing_progress_run = model.solve(
    clm.SolverOptions.search(),
    on_progress=boom_progress,
)
try:
    failing_progress_run.wait()
except RuntimeError as exc:
    assert str(exc) == "progress boom", str(exc)
else:
    raise AssertionError("exception from on_progress must propagate out of wait()")
assert repr(failing_progress_run) == "<SolveRun: finished>"

# Repeated wait() keeps propagating the callback error.
try:
    failing_progress_run.wait()
except RuntimeError as exc:
    assert str(exc) == "progress boom", str(exc)
else:
    raise AssertionError("second wait() must also re-raise the callback exception")


def boom_log(_line):
    raise RuntimeError("log boom")


failing_log_run = model.solve(
    clm.SolverOptions(heuristic_threads=0, highs_threads=1, time_limit=10),
    on_log=boom_log,
)
try:
    failing_log_run.wait()
except RuntimeError as exc:
    assert str(exc) == "log boom", str(exc)
else:
    raise AssertionError("exception from on_log must propagate out of wait()")

# ---------------------------------------- Drop without wait() must not deadlock

abandoned_events = []
abandoned_run = model.solve(
    clm.SolverOptions(heuristic_threads=1, highs_threads=0, time_limit=30),
    on_progress=abandoned_events.append,
)
del abandoned_run
gc.collect()

# ----------------------------------------------- Concurrent wait() from threads

concurrent_run = model.solve(
    clm.SolverOptions(heuristic_threads=0, highs_threads=1, time_limit=10)
)
concurrent_results = [None, None]
concurrent_errors = []


def wait_into(slot):
    try:
        concurrent_results[slot] = concurrent_run.wait()
    except BaseException as exc:
        concurrent_errors.append(exc)


t0 = threading.Thread(target=wait_into, args=(0,))
t1 = threading.Thread(target=wait_into, args=(1,))
t0.start()
t1.start()
t0.join()
t1.join()
assert not concurrent_errors, f"concurrent wait() raised: {concurrent_errors}"
assert concurrent_results[0] is not None
assert concurrent_results[0] is concurrent_results[1]
assert concurrent_results[0].status == clm.SolveStatus.OPTIMAL
assert repr(concurrent_run) == "<SolveRun: finished>"

# ----------------------------------------------- Infeasible document detection

infeasible_doc = tiny_document(slot_hours=(8,))
infeasible_model = infeasible_doc.build_colloscope_model(clm.ColloscopeSolveConfig())
infeasible_outcome = infeasible_model.solve(
    clm.SolverOptions(heuristic_threads=0, highs_threads=1, time_limit=10)
).wait()
assert infeasible_outcome.status == clm.SolveStatus.INFEASIBLE
assert infeasible_outcome.colloscope is None
