//! python runner
//!
//! Interpreter lifecycle and script execution for the collomatique python module.

use std::sync::Arc;

use pyo3::prelude::*;

/// The application a hosted script talks to, re-exported for whoever runs one
///
/// Re-exported rather than reached for directly, so that a caller of
/// [run_python_script] needs this crate and nothing else.
pub use collomatique_python::{Host, SendError, TakenDocument};

/// What a script's solves re-execute as their engine, re-exported for the same reason
///
/// Which binary that is, is the caller's to decide — a hosted process is one
/// itself, a bare interpreter is not — so [run_python_script] takes it rather
/// than working it out.
pub use collomatique_python::EngineExe;

/// The version of the Python library this binary is linked against, as
/// `major.minor.micro`
///
/// Read from the library rather than from the headers pyo3 compiled against,
/// so a system that upgrades its Python under an installed Collomatique
/// reports what is really loaded.
///
/// No interpreter is started, and none is needed: `Py_GetVersion` fills a
/// static buffer from constants of its own translation unit and reads no
/// interpreter state (CPython's `Python/getversion.c`). That is what lets the
/// graphical interface show the version without paying for an interpreter it
/// may never use -- scripts run in another process entirely.
pub fn version() -> String {
    // SAFETY: the pointer is to a static buffer that lives as long as the
    // process, filled by the call itself. Valid before [initialize], per the
    // note above.
    let raw = unsafe { std::ffi::CStr::from_ptr(pyo3::ffi::Py_GetVersion()) };
    let full = raw.to_string_lossy();

    // "3.12.13 (main, Jun  3 2026, 09:12:41) [GCC 13.2.0]": the version is
    // everything up to the first space, the rest describes the build.
    full.split_whitespace().next().unwrap_or(&full).to_string()
}

/// Pre-initialization runs once per process; a second call is CPython's no-op
/// anyway, and this keeps the unsafe block to a single execution.
static PREINIT: std::sync::Once = std::sync::Once::new();

pub fn initialize() {
    use collomatique_python::collomatique;

    // Everything that reads a hosted interpreter's output reads UTF-8: the
    // parent decodes the child's stdout as UTF-8 and replaces whatever is not
    // (`OutputData::into_lossy_string`). Left to itself CPython encodes
    // `sys.stdout` -- and decodes a file opened without an `encoding=` -- in
    // the locale's encoding, which on windows is the ANSI code page, so the
    // console's own French banner would come back as replacement characters.
    // UTF-8 mode is the switch that makes windows behave the way unix already
    // does, and it has to be chosen before the interpreter exists.
    PREINIT.call_once(|| {
        // SAFETY: `PyPreConfig_InitPythonConfig` fills every field of the
        // config it is given, so `Py_PreInitialize` reads no uninitialized
        // memory. It needs no interpreter, and once one has been
        // pre-initialized the call is a no-op rather than an error.
        unsafe {
            let mut preconfig: pyo3::ffi::PyPreConfig = std::mem::zeroed();
            pyo3::ffi::PyPreConfig_InitPythonConfig(&mut preconfig);
            preconfig.utf8_mode = 1;
            let status = pyo3::ffi::Py_PreInitialize(&preconfig);
            assert!(
                pyo3::ffi::PyStatus_Exception(status) == 0,
                "Python pre-initialization failed"
            );
        }
    });

    pyo3::append_to_inittab!(collomatique);
    Python::initialize();
}

/// Runs one script, hosted or not
///
/// `script_name` and `args` populate `sys.argv` as `[script_name, ...args]`
/// for the duration of the run; the previous `sys.argv` is restored
/// unconditionally afterwards, and `sys.stdout` / `sys.stderr` are flushed
/// even when the script exits via `SystemExit` or raises an error.
/// A `SystemExit` with `None` or integer `0` (such as `argparse --help` or
/// `sys.exit(0)`) is treated as a normal completion (`Ok(())`).
///
/// `host` is the application a hosted script talks to. `engine` is the
/// collomatique binary the script's solves re-execute, when the caller is in a
/// position to know one — a script may still name its own, or the environment
/// may. Both are `None` for a script that runs on its own, and both are cleared
/// afterwards, so a second run in the same process starts clean.
pub fn run_python_script(
    script: String,
    script_name: &str,
    args: &[String],
    host: Option<Arc<dyn Host>>,
    engine: Option<EngineExe>,
) -> anyhow::Result<()> {
    // Validate the script before mutating process-global state so an interior
    // NUL byte cannot leave `host` or `engine` installed.
    let cscript = std::ffi::CString::new(script)?;

    // Store shared state for Python to access
    collomatique_python::set_host(host);
    collomatique_python::set_engine(engine);

    let result = Python::attach(|py| -> anyhow::Result<()> {
        let sys = py.import("sys")?;
        let prev_argv = sys.getattr("argv").ok();
        let argv = pyo3::types::PyList::new(
            py,
            std::iter::once(script_name).chain(args.iter().map(String::as_str)),
        )?;
        sys.setattr("argv", argv)?;

        let run_result = py.run(&cscript, None, None);

        // Flush stdout and stderr unconditionally (even on `SystemExit` or an
        // exception), so output written before exit is not lost on a pipe.
        flush_stdio(&sys);

        // Restore `sys.argv` unconditionally so subsequent runs in the same
        // interpreter start clean even if the script mutated or deleted it.
        match prev_argv {
            Some(prev) => {
                let _ = sys.setattr("argv", prev);
            }
            None => {
                let _ = sys.delattr("argv");
            }
        }

        match run_result {
            Ok(()) => Ok(()),
            Err(err) if is_zero_system_exit(py, &err) => Ok(()),
            Err(err) => Err(err.into()),
        }
    });

    // Clear the shared state
    collomatique_python::set_host(None);
    collomatique_python::set_engine(None);

    result
}

fn flush_stdio(sys: &Bound<'_, pyo3::types::PyModule>) {
    for stream_name in ["stdout", "stderr"] {
        if let Ok(stream) = sys.getattr(stream_name)
            && !stream.is_none()
        {
            let _ = stream.call_method0("flush");
        }
    }
}

fn is_zero_system_exit(py: Python<'_>, err: &PyErr) -> bool {
    if !err.is_instance_of::<pyo3::exceptions::PySystemExit>(py) {
        return false;
    }
    let Ok(code) = err.value(py).getattr("code") else {
        return false;
    };
    code.is_none() || code.extract::<i64>().is_ok_and(|n| n == 0)
}

/// Where an interactive console's lines come from
///
/// Blocking, like [Host::send]: the real implementation is one round trip to
/// the application per line.
pub trait ReplIo: Send + Sync {
    /// The next line the user typed, without its newline
    ///
    /// The `Err` ends the console, the way end of input does.
    fn read_line(&self, prompt: &str) -> Result<String, String>;
}

/// Runs an interactive console until its input ends
///
/// `host` and `engine` are [run_python_script]'s, and cleared the same way
/// afterwards. The statements arrive one at a time from `io` and share one set
/// of globals for the whole session.
pub fn run_python_repl(
    host: Option<Arc<dyn Host>>,
    engine: Option<EngineExe>,
    io: Arc<dyn ReplIo>,
) -> anyhow::Result<()> {
    collomatique_python::set_host(host);
    collomatique_python::set_engine(engine);

    let result = Python::attach(|py| -> PyResult<()> {
        let read_line = pyo3::types::PyCFunction::new_closure(
            py,
            Some(c"_collomatique_read_line"),
            None,
            move |args, _kwargs: Option<&Bound<'_, pyo3::types::PyDict>>| -> PyResult<String> {
                let py = args.py();
                let prompt: String = args.get_item(0)?.extract()?;
                // The GIL goes back for the trip: the console may have started
                // threads of its own.
                py.detach(|| io.read_line(&prompt))
                    .map_err(pyo3::exceptions::PyEOFError::new_err)
            },
        )?;

        let code =
            std::ffi::CString::new(include_str!("repl.py")).expect("repl.py has no interior nul");
        let module = pyo3::types::PyModule::from_code(
            py,
            &code,
            c"collomatique/_repl.py",
            c"collomatique._repl",
        )?;
        module.getattr("run")?.call1((read_line,))?;
        Ok(())
    });

    collomatique_python::set_host(None);
    collomatique_python::set_engine(None);

    result.map_err(Into::into)
}
