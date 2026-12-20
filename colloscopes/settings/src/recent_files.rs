//! The files this user opened last
//!
//! The welcome screen offers the last few colloscopes the user worked on, so
//! that coming back to one is a click rather than a trip through a file
//! dialog. What is remembered is a short ordered list, newest first, of the
//! files that were successfully opened or saved.
//!
//! An entry holds *two* paths, because under a sandbox they are not the same
//! one. When Collomatique runs as a Flatpak it never sees the user's
//! filesystem: the file chooser goes through the XDG document portal, which
//! exposes the chosen file at a path of its own,
//! `/run/user/<uid>/doc/<id>/<name>`, and grants access to it. That grant is
//! persistent — it survives the end of the session — so the portal path is
//! exactly what has to be stored to be able to reopen the file later. It is
//! also unspeakable to a human, so the path the user knows is kept beside it.
//! Outside a sandbox the two are simply equal.
//!
//! Entries are never dropped for having become unreachable. A file on an
//! unplugged USB key is not a mistake to be cleaned up; the caller is expected
//! to show such an entry as unavailable and leave it in place. An entry leaves
//! the list by being pushed off the end of it, or because the user asked for
//! the whole list to be forgotten -- never on its own.
//!
//! Like the rest of this crate, all of this is best effort: a history that
//! cannot be read is treated as empty, and one that cannot be written is
//! reported on stderr and otherwise dropped.

use std::path::Path;

use crate::recent_history;
pub use crate::recent_history::Entry;

#[cfg(test)]
mod tests;

/// How many files are remembered
pub const HISTORY_LENGTH: usize = 5;

const FILE_NAME: &str = "recent-files.json";
const ERROR_LABEL: &str = "les fichiers récents";

/// Remembers `access` as the most recently used file
///
/// Best effort: a failure is reported on stderr and otherwise ignored. The
/// stored history is re-read first, so an entry another running instance added
/// meanwhile is not lost.
pub fn record(access: &Path) {
    recent_history::record(FILE_NAME, HISTORY_LENGTH, ERROR_LABEL, access);
}

/// Forgets every remembered file
///
/// Best effort like `record`: a failure is reported on stderr and otherwise
/// ignored, and the history is then still there the next time it is read, which
/// is the honest outcome.
pub fn clear() {
    recent_history::clear(FILE_NAME, ERROR_LABEL);
}

/// The remembered files, newest first, or an empty list if they cannot be read
///
/// Whether each file is still reachable is not answered here: that is a
/// question about the world right now, which the caller asks when it draws the
/// list.
pub fn list() -> Vec<Entry> {
    recent_history::list(FILE_NAME)
}

#[cfg(test)]
use std::path::PathBuf;

#[cfg(test)]
fn merge(history: Vec<Entry>, entry: Entry) -> Vec<Entry> {
    recent_history::merge(history, entry, HISTORY_LENGTH)
}

#[cfg(test)]
use crate::recent_history::{parse, render};
