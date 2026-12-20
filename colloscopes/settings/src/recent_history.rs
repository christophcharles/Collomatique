//! Shared storage for short, newest-first path histories
//!
//! Both recently opened colloscopes (`recent_files`) and recently executed
//! external import scripts (`recent_import_scripts`) follow the exact same
//! rules: each entry carries both the sandbox access path and the user-visible
//! display path (resolved from the XDG document portal extended attribute when
//! present), updates run under an exclusive lock on a sidecar `.lock` file and
//! replace the JSON list atomically via a `.tmp` file + rename, and reads take
//! no lock at all.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config_dir;

/// One remembered file
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The path to open the file with, which under a sandbox is the document
    /// portal's own and not one the user would recognize.
    pub access: PathBuf,
    /// The path as the user knows it, which is what to show them. It is also
    /// what tells two entries apart: the same document reopened through the
    /// portal may well come back under a different `access` path.
    pub display: PathBuf,
}

/// Remembers `access` as the most recently used path in `file_name`
///
/// Best effort: a failure is reported on stderr with `label` and otherwise
/// ignored.
pub(crate) fn record(file_name: &str, max_len: usize, label: &str, access: &Path) {
    if let Err(e) = try_record(file_name, max_len, access) {
        eprintln!("Impossible d'enregistrer {label} : {e}");
    }
}

/// Forgets every remembered path in `file_name`
///
/// Best effort: a failure is reported on stderr with `label` and otherwise
/// ignored.
pub(crate) fn clear(file_name: &str, label: &str) {
    if let Err(e) = try_clear(file_name) {
        eprintln!("Impossible d'effacer {label} : {e}");
    }
}

/// Reads the remembered paths from `file_name`, newest first, or returns an
/// empty list if the file cannot be read or parsed
pub(crate) fn list(file_name: &str) -> Vec<Entry> {
    let Some(dir) = config_dir() else {
        return Vec::new();
    };
    list_in_dir(&dir, file_name)
}

/// Reads the remembered paths from `dir/file_name`, newest first
pub(crate) fn list_in_dir(dir: &Path, file_name: &str) -> Vec<Entry> {
    let path = dir.join(file_name);
    let Ok(contents) = std::fs::read_to_string(path) else {
        return Vec::new();
    };

    parse(&contents)
}

fn try_record(file_name: &str, max_len: usize, access: &Path) -> Result<(), String> {
    let dir =
        config_dir().ok_or_else(|| String::from("aucun dossier de configuration disponible"))?;
    record_in_dir(&dir, file_name, max_len, access)
}

/// Writes `access` to the front of `dir/file_name` under an exclusive lock
pub(crate) fn record_in_dir(
    dir: &Path,
    file_name: &str,
    max_len: usize,
    access: &Path,
) -> Result<(), String> {
    record_entry_in_dir(dir, file_name, max_len, entry_for(access))
}

/// Writes `entry` to the front of `dir/file_name` under an exclusive lock
///
/// The whole read-modify-write is done while holding the lock, and the file
/// itself is replaced by an atomic rename so that a reader — which takes no
/// lock at all — sees either the old history or the new one and never half of
/// either.
pub(crate) fn record_entry_in_dir(
    dir: &Path,
    file_name: &str,
    max_len: usize,
    entry: Entry,
) -> Result<(), String> {
    let (_lock, path) = lock_history(dir, file_name)?;

    // Re-read from disk under the lock rather than trusting anything read
    // before it: what another instance wrote while we were waiting is exactly
    // what must not be lost.
    let history = match std::fs::read_to_string(&path) {
        Ok(contents) => parse(&contents),
        Err(_) => Vec::new(),
    };
    let history = merge(history, entry, max_len);

    // A fixed temporary name is safe: only the holder of the lock writes it,
    // and the write truncates whatever an interrupted earlier run left behind.
    let temp = dir.join(format!("{file_name}.tmp"));
    std::fs::write(&temp, render(&history)?).map_err(|e| e.to_string())?;
    std::fs::rename(&temp, &path).map_err(|e| e.to_string())?;

    // The lock is released by dropping `_lock` here.
    Ok(())
}

fn try_clear(file_name: &str) -> Result<(), String> {
    let dir =
        config_dir().ok_or_else(|| String::from("aucun dossier de configuration disponible"))?;
    clear_in_dir(&dir, file_name)
}

/// Removes `dir/file_name` under an exclusive lock
///
/// The file is deleted rather than rewritten empty: `list` already reads a
/// missing file as an empty history, and leaving nothing behind is what was
/// asked for. A history that is not there to begin with is not an error.
pub(crate) fn clear_in_dir(dir: &Path, file_name: &str) -> Result<(), String> {
    let (_lock, path) = lock_history(dir, file_name)?;

    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Takes the exclusive lock on `dir/file_name` and returns it along with the
/// target history path
///
/// Several instances of Collomatique can run at once, so everyone who changes
/// the history goes through this first and holds the returned file for as long
/// as they are changing it.
///
/// The lock is taken on a file of its own rather than on the history. A lock
/// belongs to the inode behind the file, and the rename in `record_entry_in_dir`
/// replaces that inode, so a second instance locking the history by name would
/// end up holding a lock on a file that no longer exists and would let both
/// writers through.
fn lock_history(dir: &Path, file_name: &str) -> Result<(std::fs::File, PathBuf), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;

    let lock = std::fs::File::create(dir.join(format!("{file_name}.lock")))
        .map_err(|e| format!("impossible d'ouvrir le verrou de l'historique : {e}"))?;
    fs4::fs_std::FileExt::lock_exclusive(&lock)
        .map_err(|e| format!("impossible de verrouiller l'historique : {e}"))?;

    Ok((lock, dir.join(file_name)))
}

/// The entry to remember for a file opened at `access`
pub(crate) fn entry_for(access: &Path) -> Entry {
    Entry {
        access: access.to_path_buf(),
        display: display_path(access),
    }
}

/// The path of `access` as the user knows it
///
/// The document portal records the real path of the file it exposes in an
/// extended attribute of the file it hands over, which is the supported way of
/// asking "what did the user actually pick?". Anything unexpected — no such
/// attribute, because the file was not handed over by a portal, or an empty
/// value — means the path we were given is already the user's own.
#[cfg(unix)]
fn display_path(access: &Path) -> PathBuf {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    match xattr::get(access, "user.document-portal.host-path") {
        Ok(Some(bytes)) if !bytes.is_empty() => PathBuf::from(OsString::from_vec(bytes)),
        _ => access.to_path_buf(),
    }
}

/// Outside unix there is no document portal, so nothing stands between the
/// application and the file the user picked.
#[cfg(not(unix))]
fn display_path(access: &Path) -> PathBuf {
    access.to_path_buf()
}

/// Puts `entry` at the front of `history` and truncates to `max_len`
///
/// The same file opened twice must appear once, and the deciding path is the
/// displayed one: a sandbox can hand the same file over under a new `access`
/// path each time, and two entries the user cannot tell apart would be a bug
/// to them whatever the paths say.
pub(crate) fn merge(mut history: Vec<Entry>, entry: Entry, max_len: usize) -> Vec<Entry> {
    history.retain(|e| e.display != entry.display);
    history.insert(0, entry);
    history.truncate(max_len);
    history
}

/// Reads the file body, treating anything unexpected as an empty history
pub(crate) fn parse(contents: &str) -> Vec<Entry> {
    serde_json::from_str(contents).unwrap_or_default()
}

/// Writes the file body
///
/// Fallible, unlike its neighbours elsewhere in this crate: a path is not
/// always text. Unix lets a file name be any bytes at all, and serde refuses
/// to write one that is not valid UTF-8 rather than mangle it. That file
/// simply does not get remembered, which is worth an unwritten history entry
/// and not a crash.
pub(crate) fn render(history: &[Entry]) -> Result<String, String> {
    // A slice serializes as a JSON array, so the file is a bare list of
    // `{"access": ..., "display": ...}` objects, newest first.
    serde_json::to_string(history).map_err(|e| e.to_string())
}
