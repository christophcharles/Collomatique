//! Script command-line arguments (`sys.argv`), `SystemExit`, and stdio flushing
//!
//! `run_python_script` exposes `script_name` and `args` through `sys.argv`,
//! flushes `sys.stdout` and `sys.stderr` unconditionally, restores the previous
//! `sys.argv` afterwards, and treats a zero/`None` `SystemExit` as a clean
//! completion so `argparse` scripts (including `--help`) behave like regular
//! CLI scripts.

use std::sync::{Mutex, Once};

use pyo3::prelude::*;

static INIT: Once = Once::new();

/// One script run at a time, whatever cargo does with its threads.
///
/// The embedded interpreter shares a single `sys` module across threads in this
/// test binary, so tests inspecting or temporarily mutating `sys` must not overlap.
static ONE_RUN_AT_A_TIME: Mutex<()> = Mutex::new(());

fn interpreter() {
    INIT.call_once(collomatique_python_runner::initialize);
}

fn lock_interpreter() -> std::sync::MutexGuard<'static, ()> {
    let guard = ONE_RUN_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    interpreter();
    guard
}

#[test]
fn sys_argv_receives_script_name_and_args() {
    let _guard = lock_interpreter();

    let script = r#"
import sys

expected = [
    "/chemin/avec espaces/import élèves.py",
    "--flag",
    "-v",
    "fichier avec espaces.csv",
    "élèves_2026_éàü.xlsx",
]
assert sys.argv == expected, f"got {sys.argv!r}, expected {expected!r}"
"#
    .to_string();

    let args = vec![
        "--flag".to_string(),
        "-v".to_string(),
        "fichier avec espaces.csv".to_string(),
        "élèves_2026_éàü.xlsx".to_string(),
    ];

    collomatique_python_runner::run_python_script(
        script,
        "/chemin/avec espaces/import élèves.py",
        &args,
        None,
        None,
    )
    .expect("script should receive script_name and all args in sys.argv");
}

#[test]
fn sys_argv_with_empty_args_contains_only_script_name() {
    let _guard = lock_interpreter();

    let script = r#"
import sys
assert sys.argv == ["-c"], f"unexpected sys.argv: {sys.argv!r}"
"#
    .to_string();

    collomatique_python_runner::run_python_script(script, "-c", &[], None, None)
        .expect("empty args should leave sys.argv with only script_name");
}

#[test]
fn argparse_parses_flags_options_and_positionals() {
    let _guard = lock_interpreter();

    let script = r#"
import argparse

parser = argparse.ArgumentParser()
parser.add_argument("input_file")
parser.add_argument("--sheet", required=True)
parser.add_argument("-v", "--verbose", action="store_true")

ns = parser.parse_args()
assert parser.prog == "import_eleves.py", parser.prog
assert ns.input_file == "données élèves.xlsx", ns.input_file
assert ns.sheet == "Feuil 1", ns.sheet
assert ns.verbose is True
"#
    .to_string();

    let args = vec![
        "données élèves.xlsx".to_string(),
        "--sheet".to_string(),
        "Feuil 1".to_string(),
        "-v".to_string(),
    ];

    collomatique_python_runner::run_python_script(
        script,
        "/tmp/scripts/import_eleves.py",
        &args,
        None,
        None,
    )
    .expect("argparse should parse sys.argv normally");
}

#[test]
fn argparse_help_succeeds_and_writes_usage() {
    let _guard = lock_interpreter();

    let script = r#"
import argparse
import io
import sys

buf = io.StringIO()
orig_stdout = sys.stdout
sys.stdout = buf
try:
    parser = argparse.ArgumentParser(description="Importe des élèves")
    parser.add_argument("--sheet", help="Nom de la feuille")
    parser.parse_args()
except SystemExit:
    sys.stdout = orig_stdout
    output = buf.getvalue()
    assert "import_eleves.py" in output, output
    assert "--sheet" in output, output
    assert "Importe des élèves" in output, output
    raise
"#
    .to_string();

    let args = vec!["--help".to_string()];

    collomatique_python_runner::run_python_script(script, "import_eleves.py", &args, None, None)
        .expect("argparse --help raises SystemExit(0) and should return Ok");
}

#[test]
fn system_exit_none_and_zero_succeed() {
    let _guard = lock_interpreter();

    for script in [
        "import sys\nsys.exit()",
        "import sys\nsys.exit(None)",
        "import sys\nsys.exit(0)",
        "import sys\nsys.exit(False)",
    ] {
        collomatique_python_runner::run_python_script(
            script.to_string(),
            "<exit-ok>",
            &[],
            None,
            None,
        )
        .unwrap_or_else(|e| panic!("script {script:?} should succeed, got {e:?}"));
    }
}

#[test]
fn system_exit_nonzero_and_message_fail() {
    let _guard = lock_interpreter();

    let err_code = collomatique_python_runner::run_python_script(
        "import sys\nsys.exit(2)".to_string(),
        "<exit-2>",
        &[],
        None,
        None,
    )
    .expect_err("sys.exit(2) should return Err");
    assert!(
        err_code.to_string().contains('2'),
        "error should mention exit code 2, got: {err_code}"
    );

    let err_msg = collomatique_python_runner::run_python_script(
        "import sys\nsys.exit('boom')".to_string(),
        "<exit-msg>",
        &[],
        None,
        None,
    )
    .expect_err("sys.exit('boom') should return Err");
    assert!(
        err_msg.to_string().contains("boom"),
        "error should carry the SystemExit message, got: {err_msg}"
    );
}

#[test]
fn stdio_is_flushed_on_system_exit() {
    let _guard = lock_interpreter();

    let log_dir = std::env::temp_dir().join(format!(
        "collomatique-python-runner-flush-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&log_dir);
    std::fs::create_dir_all(&log_dir).expect("temp dir should be creatable");

    for (case_name, exit_arg, expect_ok) in [("zero", "0", true), ("nonzero", "2", false)] {
        let log_path = log_dir.join(format!("{case_name}.log"));
        let script = format!(
            r#"
import sys

class TrackingStream:
    def __init__(self, log_path, name):
        self._log_path = log_path
        self._name = name

    def write(self, data):
        return len(data)

    def flush(self):
        with open(self._log_path, "a", encoding="utf-8") as f:
            f.write(self._name + "\n")

log_path = sys.argv[1]
sys._test_orig_streams = (sys.stdout, sys.stderr)
sys.stdout = TrackingStream(log_path, "stdout")
sys.stderr = TrackingStream(log_path, "stderr")
print("buffered stdout")
print("buffered stderr", file=sys.stderr)
sys.exit({exit_arg})
"#
        );

        let args = vec![log_path.to_string_lossy().into_owned()];
        let result = collomatique_python_runner::run_python_script(
            script,
            "<flush-test>",
            &args,
            None,
            None,
        );

        // Always restore real stdout/stderr even before checking assertions.
        Python::attach(|py| {
            let sys = py.import("sys").unwrap();
            if let Ok(orig) = sys.getattr("_test_orig_streams") {
                let _ = sys.setattr("stdout", orig.get_item(0).unwrap());
                let _ = sys.setattr("stderr", orig.get_item(1).unwrap());
                let _ = sys.delattr("_test_orig_streams");
            }
        });

        if expect_ok {
            result.expect("sys.exit(0) should succeed");
        } else {
            result.expect_err("sys.exit(2) should fail");
        }

        let logged = std::fs::read_to_string(&log_path)
            .expect("flush() should have written to the log file");
        let flushed: Vec<&str> = logged.lines().collect();
        assert!(
            flushed.contains(&"stdout"),
            "stdout was not flushed on SystemExit({exit_arg}): {flushed:?}"
        );
        assert!(
            flushed.contains(&"stderr"),
            "stderr was not flushed on SystemExit({exit_arg}): {flushed:?}"
        );
    }

    let _ = std::fs::remove_dir_all(&log_dir);
}

#[test]
fn sys_argv_is_restored_after_mutation_and_errors() {
    let _guard = lock_interpreter();

    let sentinel = vec!["sentinel".to_string(), "before".to_string()];

    // Save whatever sys.argv the interpreter started with, and install a sentinel.
    let original_argv: Option<Vec<String>> = Python::attach(|py| {
        let sys = py.import("sys").unwrap();
        let prev = sys
            .getattr("argv")
            .ok()
            .and_then(|v| v.extract::<Vec<String>>().ok());
        let list = pyo3::types::PyList::new(py, &sentinel).unwrap();
        sys.setattr("argv", list).unwrap();
        prev
    });

    let read_argv = || -> Option<Vec<String>> {
        Python::attach(|py| {
            let sys = py.import("sys").unwrap();
            sys.getattr("argv")
                .ok()
                .map(|v| v.extract::<Vec<String>>().unwrap())
        })
    };

    // 1. Normal completion after mutating sys.argv in-place.
    collomatique_python_runner::run_python_script(
        "import sys\nsys.argv[0] = 'mutated'\nsys.argv.append('extra')".to_string(),
        "run1.py",
        &["a".to_string()],
        None,
        None,
    )
    .expect("mutating script should succeed");
    assert_eq!(read_argv(), Some(sentinel.clone()));

    // 2. Raising an exception after clearing sys.argv.
    collomatique_python_runner::run_python_script(
        "import sys\nsys.argv.clear()\nraise RuntimeError('boom')".to_string(),
        "run2.py",
        &["b".to_string()],
        None,
        None,
    )
    .expect_err("script raising RuntimeError should fail");
    assert_eq!(read_argv(), Some(sentinel.clone()));

    // 3. Deleting sys.argv and exiting with SystemExit(0).
    collomatique_python_runner::run_python_script(
        "import sys\ndel sys.argv\nsys.exit(0)".to_string(),
        "run3.py",
        &[],
        None,
        None,
    )
    .expect("deleting sys.argv then sys.exit(0) should succeed");
    assert_eq!(read_argv(), Some(sentinel.clone()));

    // 4. When sys.argv did not exist before the run, it is removed again afterwards.
    Python::attach(|py| {
        let sys = py.import("sys").unwrap();
        sys.delattr("argv").unwrap();
    });
    collomatique_python_runner::run_python_script(
        "import sys\nassert sys.argv == ['run4.py', 'x']".to_string(),
        "run4.py",
        &["x".to_string()],
        None,
        None,
    )
    .expect("script should still see sys.argv when none existed beforehand");
    assert_eq!(read_argv(), None);

    // Restore whatever the interpreter originally had.
    Python::attach(|py| {
        let sys = py.import("sys").unwrap();
        if let Some(orig) = original_argv {
            let list = pyo3::types::PyList::new(py, orig).unwrap();
            let _ = sys.setattr("argv", list);
        }
    });
}
