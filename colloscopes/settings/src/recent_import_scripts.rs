//! External import scripts this user ran last
//!
//! Alongside the local repository of managed import scripts, the Import panel
//! lets the user run arbitrary `.py` scripts straight from disk. This module
//! remembers the most recently executed external scripts using the exact same
//! dual-path (`access`/`display`) and locked atomic-write mechanism as
//! [`crate::recent_files`], stored separately in `recent-import-scripts.json`.

use std::path::Path;

use crate::recent_history;
pub use crate::recent_history::Entry;

/// How many external import scripts are remembered
pub const HISTORY_LENGTH: usize = 10;

const FILE_NAME: &str = "recent-import-scripts.json";
const ERROR_LABEL: &str = "les scripts d'importation récents";

/// Remembers `access` as the most recently executed external import script
///
/// Best effort: a failure is reported on stderr and otherwise ignored.
pub fn record(access: &Path) {
    recent_history::record(FILE_NAME, HISTORY_LENGTH, ERROR_LABEL, access);
}

/// Forgets every remembered external import script
///
/// Best effort: a failure is reported on stderr and otherwise ignored.
pub fn clear() {
    recent_history::clear(FILE_NAME, ERROR_LABEL);
}

/// The remembered external import scripts, newest first, or an empty list if
/// they cannot be read
pub fn list() -> Vec<Entry> {
    recent_history::list(FILE_NAME)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static NEXT_TEST_DIR: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let id = NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "collomatique-settings-{prefix}-{}-{id}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn entry(access: &str, display: &str) -> Entry {
        Entry {
            access: PathBuf::from(access),
            display: PathBuf::from(display),
        }
    }

    #[test]
    fn record_orders_newest_first_and_deduplicates_by_display_path() {
        let tmp = TempDir::new("recent-import-scripts-order");

        recent_history::record_in_dir(&tmp.0, FILE_NAME, HISTORY_LENGTH, Path::new("/tmp/a.py"))
            .unwrap();
        recent_history::record_in_dir(&tmp.0, FILE_NAME, HISTORY_LENGTH, Path::new("/tmp/b.py"))
            .unwrap();
        recent_history::record_entry_in_dir(
            &tmp.0,
            FILE_NAME,
            HISTORY_LENGTH,
            entry("/run/user/1000/doc/abc/a.py", "/tmp/a.py"),
        )
        .unwrap();

        assert_eq!(
            recent_history::list_in_dir(&tmp.0, FILE_NAME),
            vec![
                entry("/run/user/1000/doc/abc/a.py", "/tmp/a.py"),
                entry("/tmp/b.py", "/tmp/b.py"),
            ]
        );
    }

    #[test]
    fn record_truncates_at_history_length() {
        let tmp = TempDir::new("recent-import-scripts-truncate");

        for i in 0..(HISTORY_LENGTH + 3) {
            let path = PathBuf::from(format!("/scripts/s{i}.py"));
            recent_history::record_in_dir(&tmp.0, FILE_NAME, HISTORY_LENGTH, &path).unwrap();
        }

        let listed = recent_history::list_in_dir(&tmp.0, FILE_NAME);
        assert_eq!(listed.len(), HISTORY_LENGTH);
        assert_eq!(
            listed.first().unwrap().display,
            PathBuf::from(format!("/scripts/s{}.py", HISTORY_LENGTH + 2))
        );
        assert_eq!(
            listed.last().unwrap().display,
            PathBuf::from("/scripts/s3.py")
        );
    }

    #[test]
    fn clear_removes_recorded_scripts_and_is_idempotent() {
        let tmp = TempDir::new("recent-import-scripts-clear");

        recent_history::record_in_dir(&tmp.0, FILE_NAME, HISTORY_LENGTH, Path::new("/tmp/a.py"))
            .unwrap();
        assert_eq!(recent_history::list_in_dir(&tmp.0, FILE_NAME).len(), 1);

        recent_history::clear_in_dir(&tmp.0, FILE_NAME).unwrap();
        assert!(recent_history::list_in_dir(&tmp.0, FILE_NAME).is_empty());

        // Clearing an already-empty history is not an error.
        recent_history::clear_in_dir(&tmp.0, FILE_NAME).unwrap();
    }

    #[test]
    fn corrupt_or_missing_history_reads_as_empty() {
        let tmp = TempDir::new("recent-import-scripts-corrupt");

        assert!(recent_history::list_in_dir(&tmp.0, FILE_NAME).is_empty());

        std::fs::write(tmp.0.join(FILE_NAME), "{not valid json").unwrap();
        assert!(recent_history::list_in_dir(&tmp.0, FILE_NAME).is_empty());
    }
}
