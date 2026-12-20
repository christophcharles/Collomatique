//! Collomatique GTK4 main executable
//!
//! At this date, the goal of this code is to be a gtk4 GUI
//! for the collomatique-state crate.

// Windows decides whether to give a process a console from a flag in the
// executable itself, not from how it is started. Without this, launching the
// GUI opens a console window beside it, and that window is what takes the
// focus.
//
// The `--rpc-engine` child is this same executable, so it loses its console
// too. That costs it nothing: its standard streams are pipes the parent
// creates and hands over, which need no console at either end.
//
// The cost is the command line: with no console, `--help` and `--version` have
// nowhere to print. `windows_stdio` stops that from being fatal, and
// `windows_cli` answers in a dialog instead of in silence. Unix is unaffected
// throughout, command line included.
#![cfg_attr(windows, windows_subsystem = "windows")]

use anyhow::Context as _;
use clap::{ArgGroup, Parser};
use collomatique_gtk4::AppModel;
use relm4::RelmApp;
use std::path::PathBuf;

mod cli_script;
#[cfg(windows)]
mod windows_cli;
#[cfg(windows)]
mod windows_stdio;

const WORKER_THREAD_COUNT: usize = 4;

#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
// The two python arguments name one script between them, so they exclude each
// other; and a script runs instead of the application, so it excludes the
// other whole mode, `--rpc-engine`. What the application would open, a script
// can be hosted with: `[FILE]` and `--new` name its document (see
// `cli_script`), so neither conflicts with the group. The group is also what
// `--python-no-engine` and `--out` hang off: those only mean anything about a
// script, so without one they are a mistake rather than a no-op.
#[command(group(
    ArgGroup::new("script")
        .args(["python", "python_file"])
        .conflicts_with_all(["rpc_engine"]),
))]
/// Collomatique gtk4 UI
struct Args {
    /// Ignore all other parameters and run the python engine
    #[arg(long, default_value_t = false)]
    rpc_engine: bool,

    /// Open Collomatique directly editing a new colloscope
    #[arg(short, long, default_value_t = false)]
    new: bool,

    /// Run the given python code with the collomatique module, no UI
    #[arg(long)]
    python: Option<String>,

    /// Run the given python script with the collomatique module, no UI
    #[arg(long)]
    python_file: Option<PathBuf>,

    /// With --python/--python-file: do not offer this executable as the
    /// solve engine (the script then needs engine= or COLLOMATIQUE_ENGINE)
    #[arg(long, default_value_t = false, requires = "script")]
    python_no_engine: bool,

    /// With --python/--python-file: save the script's document here when it
    /// ends (combine with [FILE] or --new for what it starts from)
    #[arg(long, requires = "script")]
    out: Option<PathBuf>,

    /// Pass a file as argument to open it with Collomatique
    file: Option<PathBuf>,

    /// Extra arguments after `--`: passed as `sys.argv[1:]` to `--python`/`--python-file`,
    /// or passed through to GTK otherwise.
    #[arg(last = true, allow_hyphen_values = true)]
    extra_args: Vec<String>,
}

fn main() -> Result<(), anyhow::Error> {
    // Before the parse, because clap reports a bad argument by printing, and
    // printing is what has to be made harmless.
    #[cfg(windows)]
    windows_stdio::discard_output();

    // On windows the parse can end in a dialog rather than in a return:
    // `--help`, `--version` and a mistyped option have no terminal to answer
    // in, so they answer in a message box and exit.
    #[cfg(windows)]
    let args = windows_cli::parse();
    #[cfg(not(windows))]
    let args = Args::parse();

    if args.rpc_engine {
        return collomatique_rpc_engine_colloscopes::run_rpc_engine();
    }

    if let Some(script) = python_script(&args)? {
        // This process is a collomatique binary, so it is an engine a solve
        // can re-execute, and it says so — unless `--python-no-engine`
        // withholds it, which is what lets a script (or a test) exercise the
        // other rungs of `python`'s engine resolution. Everything else — the
        // document `[FILE]` or `--new` gives the script, and where `--out`
        // saves it — is `cli_script`'s.
        let engine =
            (!args.python_no_engine).then_some(collomatique_python_runner::EngineExe::Current);
        return cli_script::run(
            script.code,
            script.script_name,
            args.extra_args,
            args.new,
            args.file,
            args.out,
            engine,
        );
    }

    let payload = collomatique_gtk4::AppInit {
        new: args.new,
        file_name: args.file,
    };

    let program_invocation = std::env::args().next().unwrap();
    let mut gtk_args = vec![program_invocation];
    gtk_args.extend(args.extra_args);

    relm4::RELM_THREADS
        .set(WORKER_THREAD_COUNT)
        .expect("RELM_THREADS should not have been set before");

    let app = RelmApp::new("fr.collomatique.Collomatique").with_args(gtk_args);
    app.allow_multiple_instances(true);
    app.run::<AppModel>(payload);

    Ok(())
}

struct PythonScript {
    code: String,
    script_name: String,
}

/// The script the two python arguments name between them, if either was given
///
/// `--python` is the code itself (with `sys.argv[0] == "-c"`, matching Python);
/// `--python-file` is a path to read it from (with `sys.argv[0]` set to that
/// path). The clap group above has already made sure at most one of them is
/// here, so the order of the two tests is not a precedence.
///
/// A file that cannot be read is an ordinary error naming the path: the script
/// never starts, and nothing has been done yet that would need undoing.
fn python_script(args: &Args) -> Result<Option<PythonScript>, anyhow::Error> {
    if let Some(code) = &args.python {
        return Ok(Some(PythonScript {
            code: code.clone(),
            script_name: "-c".to_string(),
        }));
    }

    let Some(path) = &args.python_file else {
        return Ok(None);
    };

    let code = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read the python script {}", path.display()))?;

    Ok(Some(PythonScript {
        code,
        script_name: path.to_string_lossy().into_owned(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_gui_without_args() {
        let args = Args::try_parse_from(["collomatique"]).unwrap();
        assert!(!args.rpc_engine);
        assert!(!args.new);
        assert!(args.python.is_none());
        assert!(args.python_file.is_none());
        assert!(args.file.is_none());
        assert!(args.extra_args.is_empty());
    }

    #[test]
    fn parse_gui_with_file_and_gtk_options_after_double_dash() {
        let args = Args::try_parse_from([
            "collomatique",
            "doc.collomatique",
            "--",
            "--gapplication-service",
            "--gtk-debug=interactive",
        ])
        .unwrap();
        assert_eq!(args.file, Some(PathBuf::from("doc.collomatique")));
        assert_eq!(
            args.extra_args,
            vec!["--gapplication-service", "--gtk-debug=interactive"]
        );
    }

    #[test]
    fn parse_gui_with_gtk_options_only_after_double_dash() {
        let args = Args::try_parse_from(["collomatique", "--", "--gapplication-service"]).unwrap();
        assert!(args.file.is_none());
        assert_eq!(args.extra_args, vec!["--gapplication-service"]);
    }

    #[test]
    fn parse_inline_python_with_hyphenated_script_args() {
        let args = Args::try_parse_from([
            "collomatique",
            "--python",
            "import sys",
            "--",
            "--help",
            "-n",
            "3",
        ])
        .unwrap();
        assert_eq!(args.python.as_deref(), Some("import sys"));
        assert!(args.file.is_none());
        assert_eq!(args.extra_args, vec!["--help", "-n", "3"]);
    }

    #[test]
    fn parse_python_file_with_document_out_after_file_and_script_args() {
        let args = Args::try_parse_from([
            "collomatique",
            "--python-file",
            "import.py",
            "doc.collomatique",
            "--out",
            "out.collomatique",
            "--",
            "data.csv",
            "--sheet",
            "Feuil 1",
        ])
        .unwrap();
        assert_eq!(args.python_file, Some(PathBuf::from("import.py")));
        assert_eq!(args.file, Some(PathBuf::from("doc.collomatique")));
        assert_eq!(args.out, Some(PathBuf::from("out.collomatique")));
        assert_eq!(args.extra_args, vec!["data.csv", "--sheet", "Feuil 1"]);
    }

    #[test]
    fn parse_python_file_with_new_out_and_script_args_requires_double_dash() {
        let args = Args::try_parse_from([
            "collomatique",
            "--python-file",
            "import.py",
            "--new",
            "--out",
            "out.collomatique",
            "--",
            "data.csv",
        ])
        .unwrap();
        assert_eq!(args.python_file, Some(PathBuf::from("import.py")));
        assert!(args.new);
        assert_eq!(args.out, Some(PathBuf::from("out.collomatique")));
        assert!(args.file.is_none());
        assert_eq!(args.extra_args, vec!["data.csv"]);

        // Without `--`, a second positional is rejected rather than silently swallowed.
        assert!(
            Args::try_parse_from([
                "collomatique",
                "--python-file",
                "import.py",
                "doc.collomatique",
                "unexpected.csv",
            ])
            .is_err()
        );
    }
}
