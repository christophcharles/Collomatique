//! Solving a colloscope from a script, on the real binary
//!
//! One fixture script, `scripts/solve_e2e.py`, run through `--python-file` once
//! per test. Solves execute 100% in-process on the cooperative IR + HiGHS
//! engine, with zero external subprocesses or `COLLOMATIQUE_ENGINE` lookup.

use std::path::PathBuf;
use std::process::Command;

use crate::{COLLOMATIQUE, succeeds};

/// The script every test here runs
fn script() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/e2e/scripts/solve_e2e.py")
}

/// A collomatique about to run the fixture script in `mode`
fn child(mode: &str) -> Command {
    let mut command = Command::new(COLLOMATIQUE);

    command
        .arg("--python-file")
        .arg(script())
        .env("E2E_MODE", mode);

    command
}

/// Full in-process solve: search preset, hybrid optimization with progress/logs,
/// cooperative stop, installation into the document, and explicit proof that a
/// bogus `COLLOMATIQUE_ENGINE` environment variable is completely ignored.
#[test]
fn a_solve_runs_in_process_and_installs() {
    let mut command = child("full");
    command.env("COLLOMATIQUE_ENGINE", "/nonexistent/collomatique");

    succeeds(command);
}

/// An infeasible colloscope problem reports `SolveStatus.INFEASIBLE` with no
/// colloscope.
#[test]
fn an_infeasible_problem_reports_infeasible() {
    succeeds(child("infeasible"));
}
