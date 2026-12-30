"""The one script the end-to-end solve tests run.

It is started as `collomatique --python-file <this>`, once per test, in a child
process of its own. The test selects the scenario through `E2E_MODE`.

Everything this asserts, it asserts itself: the Rust side reads only the exit
status, which is zero exactly when every assertion below held.
"""

import datetime
import os
import sys

import collomatique as clm

sys.stdout.reconfigure(line_buffering=True)

EVERY_STATUS = frozenset(
    {
        clm.SolveStatus.OPTIMAL,
        clm.SolveStatus.FEASIBLE,
        clm.SolveStatus.INFEASIBLE,
        clm.SolveStatus.NO_SOLUTION,
        clm.SolveStatus.ERROR,
    }
)


def tiny_document(*, slot_hours=(8, 10)):
    """A document holding one small colloscope problem (2 slots feasible, 1 infeasible)."""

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
            doc.students.add(clm.StudentData(f"Prénom{i}", f"Nom{i}")).created
            for i in range(4)
        ]

        for hour in slot_hours:
            doc.slots.add(
                clm.SlotData(maths, teacher, clm.Weekday.MONDAY, datetime.time(hour, 0))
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


def built_model(doc, on_log=None):
    """The colloscope problem of `doc`, with the default config."""

    return doc.build_colloscope_model(clm.ColloscopeSolveConfig(), on_log=on_log)


def full():
    """The whole road: warnings, search preset, hybrid optimization with logs, install, and stop."""

    preset = clm.SolverOptions.search()
    assert preset.warnings() == ()

    doc = tiny_document()

    build_lines = []
    model = built_model(doc, on_log=build_lines.append)
    assert build_lines, "the build says something on the way"
    print(f"model: {model!r}")

    # 1. `SolverOptions.search()` runs in-process (ignoring COLLOMATIQUE_ENGINE).
    run = model.solve(preset)
    outcome = run.wait()
    print(f"search outcome: {outcome!r}")

    assert outcome.status in (clm.SolveStatus.OPTIMAL, clm.SolveStatus.FEASIBLE), (
        f"a feasible problem is solved, not {outcome.status!r}"
    )
    assert outcome.colloscope is not None, "a solved problem hands back a colloscope"
    assert run.wait() is outcome

    # 2. Hybrid optimization with `SolverOptions(time_limit=2)` streams progress & HiGHS logs.
    progress_events = []
    solver_logs = []
    opt_run = model.solve(
        clm.SolverOptions(time_limit=2),
        on_progress=progress_events.append,
        on_log=solver_logs.append,
    )
    opt_outcome = opt_run.wait()
    print(
        f"optimize outcome: {opt_outcome!r}, "
        f"{len(progress_events)} progress event(s), {len(solver_logs)} log line(s)"
    )
    assert opt_outcome.status in (clm.SolveStatus.OPTIMAL, clm.SolveStatus.FEASIBLE)
    assert opt_outcome.colloscope is not None
    assert progress_events, "expected at least one progress event"

    doc.colloscope.install(opt_outcome.colloscope)

    for week in doc.weeks:
        placed = [doc.colloscope.interrogation(slot, week) for slot in doc.slots]
        assert all(cell is not None for cell in placed), (
            f"week {week.index} leaves a slot empty: {placed}"
        )
        assert sorted(g for cell in placed for g in cell) == [0, 1], (
            f"week {week.index} does not interrogate each group once: {placed}"
        )

    # 3. Cooperative `stop()` is safe and idempotent.
    events = []
    stopped_run = model.solve(preset, on_progress=events.append)
    stopped_run.stop()
    stopped_outcome = stopped_run.wait()
    print(f"stopped: {stopped_outcome!r}, {len(events)} progress event(s)")

    assert stopped_outcome.status in EVERY_STATUS
    assert repr(stopped_run) == "<SolveRun: finished>"
    stopped_run.stop()


def infeasible():
    """An infeasible problem is proven `SolveStatus.INFEASIBLE` with no colloscope."""

    doc = tiny_document(slot_hours=(8,))
    model = built_model(doc)

    outcome = model.solve(
        clm.SolverOptions(heuristic_threads=0, highs_threads=1, time_limit=5)
    ).wait()
    print(f"infeasible outcome: {outcome!r}")

    assert outcome.status == clm.SolveStatus.INFEASIBLE, (
        f"expected INFEASIBLE, got {outcome.status!r}"
    )
    assert outcome.colloscope is None


MODES = {
    "full": full,
    "infeasible": infeasible,
}

mode = os.environ["E2E_MODE"]
MODES[mode]()
print(f"{mode}: ok")
