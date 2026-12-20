//! Managed local and built-in import scripts
//!
//! Collomatique stores user-managed import scripts under
//! `<config_dir>/import-scripts/`:
//!
//! - `index.json` keeps metadata for every local script (`id`, display `name`,
//!   `created_at`, `last_used_at`) together with a `builtin_last_used` map for
//!   compile-time embedded built-in scripts.
//! - Each local script's Python source lives in its own `<id>.py` file, where
//!   `id` is a safe ASCII identifier independent of the display name so special
//!   characters, accents, case-sensitivity differences, and renames never touch
//!   the filesystem layout.
//!
//! Concurrent writers serialize on `index.json.lock` via `fs4` and replace both
//! `<id>.py` and `index.json` atomically through `.tmp` files + rename, so
//! lock-free readers always observe a consistent snapshot.
//!
//! Two distinct lifecycles are exposed:
//! - **Creation** ([`save_generated`] from the assistant, [`import_local`] when
//!   importing a `.py` file): always creates a new local entry with a unique
//!   display name (`"Name (2)"`, `"Name (3)"`, …) and performs no content
//!   deduplication.
//! - **Execution** ([`record_used`]): updates `last_used_at` on an existing
//!   local or built-in script and never creates a new entry.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config_dir;

const SCRIPTS_SUBDIR: &str = "import-scripts";
const INDEX_FILE_NAME: &str = "index.json";
const INDEX_LOCK_NAME: &str = "index.json.lock";
const INDEX_TMP_NAME: &str = "index.json.tmp";
const DEFAULT_SCRIPT_NAME: &str = "Import";

/// A built-in import script discovered in `scripts/builtin/*.py` and embedded
/// at compile time
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinScript {
    /// Stable identifier derived from the `.py` filename stem
    pub id: &'static str,
    /// Human-readable display name (from `# name: ...` or fallback to `id`)
    pub name: &'static str,
    /// Python source code of the script
    pub content: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/builtin_scripts.rs"));

/// Returns all built-in import scripts embedded in this build
pub fn builtin_scripts() -> &'static [BuiltinScript] {
    BUILTIN_SCRIPTS
}

/// Identifies a script in the unified import-script repository
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ScriptId {
    /// A script managed locally in `<config_dir>/import-scripts/<id>.py`
    Local(String),
    /// A compile-time embedded script shipped with Collomatique
    Builtin(String),
}

/// Metadata for a script listed in the Import panel
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptEntry {
    pub id: ScriptId,
    pub name: String,
    /// Creation or import timestamp (Unix seconds) for local scripts; `None`
    /// for built-in scripts
    pub created_at: Option<u64>,
    /// Last execution timestamp (Unix seconds), or `None` if never executed
    pub last_used_at: Option<u64>,
}

impl ScriptEntry {
    /// Recency timestamp used for default sorting (`last_used_at`, falling back
    /// to `created_at`)
    ///
    /// A newly imported local script (`last_used_at == None`,
    /// `created_at == Some(ts)`) therefore sorts right at the top until newer
    /// executions overtake it, while never-used built-in scripts return `None`
    /// and sort at the bottom by name.
    pub fn recency_key(&self) -> Option<u64> {
        self.last_used_at.or(self.created_at)
    }

    /// Returns `true` if this entry is a compile-time embedded built-in script
    pub fn is_builtin(&self) -> bool {
        matches!(self.id, ScriptId::Builtin(_))
    }

    /// Compares two entries by recency (newest first), placing never-used
    /// built-in scripts at the end, breaking ties by display name and then id
    pub fn cmp_by_recency(&self, other: &Self) -> Ordering {
        match (self.recency_key(), other.recency_key()) {
            (Some(a), Some(b)) => b.cmp(&a),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
        .then_with(|| self.cmp_by_name(other))
    }

    /// Compares two entries alphabetically by display name (case-insensitive,
    /// breaking ties by exact name and then id)
    pub fn cmp_by_name(&self, other: &Self) -> Ordering {
        self.name
            .to_lowercase()
            .cmp(&other.name.to_lowercase())
            .then_with(|| self.name.cmp(&other.name))
            .then_with(|| self.id.cmp(&other.id))
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Index {
    #[serde(default)]
    local: Vec<LocalScriptMeta>,
    #[serde(default)]
    builtin_last_used: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LocalScriptMeta {
    id: String,
    name: String,
    created_at: u64,
    #[serde(default)]
    last_used_at: Option<u64>,
}

/// Lists all local and built-in scripts, sorted by recency (newest first)
///
/// Best effort: a missing or corrupt `index.json` is treated as an empty local
/// list while still returning all built-in scripts.
pub fn list() -> Vec<ScriptEntry> {
    match scripts_dir() {
        Some(dir) => list_in_dir(&dir, builtin_scripts()),
        None => entries_from_index(Index::default(), builtin_scripts()),
    }
}

/// Reads the Python source code of a local or built-in script
pub fn read_content(id: &ScriptId) -> Result<String, String> {
    match id {
        ScriptId::Builtin(builtin_id) => read_builtin_content(builtin_id, builtin_scripts()),
        ScriptId::Local(local_id) => {
            let dir = scripts_dir()
                .ok_or_else(|| String::from("aucun dossier de configuration disponible"))?;
            read_local_content_in_dir(&dir, local_id)
        }
    }
}

/// Returns the on-disk path `<config_dir>/import-scripts/<id>.py` for a local
/// script identifier, or `None` if no config directory is available or `id` is
/// not a valid safe identifier
pub fn local_script_path(id: &str) -> Option<PathBuf> {
    if !is_safe_id(id) {
        return None;
    }
    Some(script_path_in_dir(&scripts_dir()?, id))
}

/// Saves a newly generated script from the Import Assistant into the local
/// repository
///
/// Always creates a new entry (no content deduplication), disambiguating
/// colliding names with ` (2)`, ` (3)`, … and setting both `created_at` and
/// `last_used_at` to the current Unix timestamp.
pub fn save_generated(preferred_name: &str, content: &str) -> Result<ScriptEntry, String> {
    let dir =
        scripts_dir().ok_or_else(|| String::from("aucun dossier de configuration disponible"))?;
    create_local_in_dir(&dir, preferred_name, content, now_unix_secs(), true)
}

/// Imports an external `.py` script into the local repository
///
/// Behaves like [`save_generated`] except `last_used_at` starts at `None`
/// because the imported script has not yet been executed; its `created_at`
/// still places it at the top of the recency sort until other scripts are used.
pub fn import_local(preferred_name: &str, content: &str) -> Result<ScriptEntry, String> {
    let dir =
        scripts_dir().ok_or_else(|| String::from("aucun dossier de configuration disponible"))?;
    create_local_in_dir(&dir, preferred_name, content, now_unix_secs(), false)
}

/// Updates `last_used_at` for an existing local or built-in script
///
/// Never creates a new entry. Best effort: failures are reported on stderr and
/// otherwise ignored.
pub fn record_used(id: &ScriptId) {
    if let Err(e) = try_record_used(id) {
        eprintln!("Impossible de mettre à jour la date d'utilisation du script : {e}");
    }
}

/// Renames a local script, rejecting empty or duplicate names
///
/// Keeping the script's current name is accepted without error. Returns the
/// trimmed display name stored in the index.
pub fn rename_local(id: &str, new_name: &str) -> Result<String, String> {
    let dir =
        scripts_dir().ok_or_else(|| String::from("aucun dossier de configuration disponible"))?;
    rename_local_in_dir(&dir, id, new_name)
}

/// Removes a local script from the index and deletes its `<id>.py` file
///
/// Missing `.py` files are ignored.
pub fn delete_local(id: &str) -> Result<(), String> {
    let dir =
        scripts_dir().ok_or_else(|| String::from("aucun dossier de configuration disponible"))?;
    delete_local_in_dir(&dir, id)
}

fn scripts_dir() -> Option<PathBuf> {
    Some(config_dir()?.join(SCRIPTS_SUBDIR))
}

fn script_path_in_dir(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.py"))
}

fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn read_index_in_dir(dir: &Path) -> Index {
    let path = dir.join(INDEX_FILE_NAME);
    let Ok(contents) = std::fs::read_to_string(path) else {
        return Index::default();
    };
    parse_index(&contents)
}

fn parse_index(contents: &str) -> Index {
    serde_json::from_str(contents).unwrap_or_default()
}

fn write_index_atomic(dir: &Path, index: &Index) -> Result<(), String> {
    let json = serde_json::to_string_pretty(index).map_err(|e| e.to_string())?;
    let temp = dir.join(INDEX_TMP_NAME);
    let target = dir.join(INDEX_FILE_NAME);
    std::fs::write(&temp, json).map_err(|e| e.to_string())?;
    std::fs::rename(&temp, &target).map_err(|e| e.to_string())?;
    Ok(())
}

fn write_script_atomic(dir: &Path, id: &str, content: &str) -> Result<(), String> {
    let temp = dir.join(format!("{id}.py.tmp"));
    let target = script_path_in_dir(dir, id);
    std::fs::write(&temp, content).map_err(|e| e.to_string())?;
    std::fs::rename(&temp, &target).map_err(|e| e.to_string())?;
    Ok(())
}

fn lock_index(dir: &Path) -> Result<std::fs::File, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;

    let lock = std::fs::File::create(dir.join(INDEX_LOCK_NAME))
        .map_err(|e| format!("impossible d'ouvrir le verrou du recueil de scripts : {e}"))?;
    fs4::fs_std::FileExt::lock_exclusive(&lock)
        .map_err(|e| format!("impossible de verrouiller le recueil de scripts : {e}"))?;

    Ok(lock)
}

fn entries_from_index(index: Index, builtins: &[BuiltinScript]) -> Vec<ScriptEntry> {
    let mut entries = Vec::with_capacity(index.local.len() + builtins.len());

    for meta in index.local {
        entries.push(ScriptEntry {
            id: ScriptId::Local(meta.id),
            name: meta.name,
            created_at: Some(meta.created_at),
            last_used_at: meta.last_used_at,
        });
    }

    for builtin in builtins {
        entries.push(ScriptEntry {
            id: ScriptId::Builtin(builtin.id.to_string()),
            name: builtin.name.to_string(),
            created_at: None,
            last_used_at: index.builtin_last_used.get(builtin.id).copied(),
        });
    }

    entries.sort_by(ScriptEntry::cmp_by_recency);
    entries
}

fn list_in_dir(dir: &Path, builtins: &[BuiltinScript]) -> Vec<ScriptEntry> {
    let index = read_index_in_dir(dir);
    entries_from_index(index, builtins)
}

fn read_builtin_content(builtin_id: &str, builtins: &[BuiltinScript]) -> Result<String, String> {
    builtins
        .iter()
        .find(|b| b.id == builtin_id)
        .map(|b| b.content.to_owned())
        .ok_or_else(|| format!("Script intégré introuvable : {builtin_id}"))
}

fn read_local_content_in_dir(dir: &Path, local_id: &str) -> Result<String, String> {
    if !is_safe_id(local_id) {
        return Err(String::from("Identifiant de script invalide."));
    }
    let path = script_path_in_dir(dir, local_id);
    std::fs::read_to_string(&path).map_err(|e| format!("Impossible de lire le script : {e}"))
}

fn disambiguate_name(existing: &[LocalScriptMeta], preferred_name: &str) -> String {
    let trimmed = preferred_name.trim();
    let base = if trimmed.is_empty() {
        DEFAULT_SCRIPT_NAME
    } else {
        trimmed
    };

    if !existing.iter().any(|m| m.name == base) {
        return base.to_string();
    }

    let mut suffix: u64 = 2;
    loop {
        let candidate = format!("{base} ({suffix})");
        if !existing.iter().any(|m| m.name == candidate) {
            return candidate;
        }
        suffix = suffix.saturating_add(1);
    }
}

fn allocate_id(dir: &Path, index: &Index) -> String {
    let mut n: u64 = index
        .local
        .iter()
        .filter_map(|m| m.id.strip_prefix("script_")?.parse::<u64>().ok())
        .max()
        .unwrap_or(0)
        .saturating_add(1);

    loop {
        let candidate = format!("script_{n}");
        let in_index = index.local.iter().any(|m| m.id == candidate);
        let on_disk = script_path_in_dir(dir, &candidate).exists();
        if !in_index && !on_disk {
            return candidate;
        }
        n = n.saturating_add(1);
    }
}

fn create_local_in_dir(
    dir: &Path,
    preferred_name: &str,
    content: &str,
    now: u64,
    mark_used: bool,
) -> Result<ScriptEntry, String> {
    let _lock = lock_index(dir)?;

    let mut index = read_index_in_dir(dir);
    let name = disambiguate_name(&index.local, preferred_name);
    let id = allocate_id(dir, &index);
    let last_used_at = mark_used.then_some(now);

    write_script_atomic(dir, &id, content)?;

    index.local.push(LocalScriptMeta {
        id: id.clone(),
        name: name.clone(),
        created_at: now,
        last_used_at,
    });

    if let Err(e) = write_index_atomic(dir, &index) {
        let _ = std::fs::remove_file(script_path_in_dir(dir, &id));
        return Err(e);
    }

    Ok(ScriptEntry {
        id: ScriptId::Local(id),
        name,
        created_at: Some(now),
        last_used_at,
    })
}

fn try_record_used(id: &ScriptId) -> Result<(), String> {
    let dir =
        scripts_dir().ok_or_else(|| String::from("aucun dossier de configuration disponible"))?;
    record_used_in_dir(&dir, id, now_unix_secs(), builtin_scripts())
}

fn record_used_in_dir(
    dir: &Path,
    id: &ScriptId,
    now: u64,
    builtins: &[BuiltinScript],
) -> Result<(), String> {
    let _lock = lock_index(dir)?;

    let mut index = read_index_in_dir(dir);
    let changed = match id {
        ScriptId::Local(local_id) => {
            if let Some(meta) = index.local.iter_mut().find(|m| m.id == *local_id) {
                meta.last_used_at = Some(now);
                true
            } else {
                false
            }
        }
        ScriptId::Builtin(builtin_id) => {
            if builtins.iter().any(|b| b.id == builtin_id) {
                index.builtin_last_used.insert(builtin_id.clone(), now);
                true
            } else {
                false
            }
        }
    };

    if changed {
        write_index_atomic(dir, &index)?;
    }

    Ok(())
}

fn rename_local_in_dir(dir: &Path, id: &str, new_name: &str) -> Result<String, String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err(String::from("Le nom du script ne peut pas être vide."));
    }

    let _lock = lock_index(dir)?;
    let mut index = read_index_in_dir(dir);

    let Some(pos) = index.local.iter().position(|m| m.id == id) else {
        return Err(String::from("Script introuvable."));
    };

    if index
        .local
        .iter()
        .enumerate()
        .any(|(i, m)| i != pos && m.name == trimmed)
    {
        return Err(format!("Un script nommé « {trimmed} » existe déjà."));
    }

    if index.local[pos].name == trimmed {
        return Ok(trimmed.to_string());
    }

    index.local[pos].name = trimmed.to_string();
    write_index_atomic(dir, &index)?;
    Ok(trimmed.to_string())
}

fn delete_local_in_dir(dir: &Path, id: &str) -> Result<(), String> {
    if !is_safe_id(id) {
        return Err(String::from("Identifiant de script invalide."));
    }

    let _lock = lock_index(dir)?;
    let mut index = read_index_in_dir(dir);

    let before = index.local.len();
    index.local.retain(|m| m.id != id);
    if index.local.len() != before {
        write_index_atomic(dir, &index)?;
    }

    match std::fs::remove_file(script_path_in_dir(dir, id)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    use super::*;

    static NEXT_TEST_DIR: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let id = NEXT_TEST_DIR.fetch_add(1, AtomicOrdering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "collomatique-import-scripts-{prefix}-{}-{id}",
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

    const SAMPLE_BUILTINS: &[BuiltinScript] = &[
        BuiltinScript {
            id: "pronote_web",
            name: "Pronote Web",
            content: "# name: Pronote Web\nprint('pronote')\n",
        },
        BuiltinScript {
            id: "alpha_csv",
            name: "Alpha CSV",
            content: "# name: Alpha CSV\nprint('alpha')\n",
        },
    ];

    fn local_id(entry: &ScriptEntry) -> &str {
        match &entry.id {
            ScriptId::Local(id) => id,
            ScriptId::Builtin(_) => panic!("expected local script id"),
        }
    }

    #[test]
    fn save_generated_sets_timestamps_numbers_collisions_and_never_deduplicates_content() {
        let tmp = TempDir::new("save-generated");
        let code = "import collomatique\nprint('hello')\n";

        let e1 = create_local_in_dir(&tmp.0, "  Import Pronote  ", code, 100, true).unwrap();
        let e2 = create_local_in_dir(&tmp.0, "Import Pronote", code, 200, true).unwrap();
        let e3 = create_local_in_dir(&tmp.0, "Import Pronote", code, 300, true).unwrap();
        let e4 = create_local_in_dir(&tmp.0, "   ", code, 400, true).unwrap();
        let e5 = create_local_in_dir(&tmp.0, "", code, 500, true).unwrap();

        assert_eq!(e1.name, "Import Pronote");
        assert_eq!(e1.created_at, Some(100));
        assert_eq!(e1.last_used_at, Some(100));

        assert_eq!(e2.name, "Import Pronote (2)");
        assert_eq!(e2.created_at, Some(200));
        assert_eq!(e2.last_used_at, Some(200));

        assert_eq!(e3.name, "Import Pronote (3)");
        assert_eq!(e4.name, "Import");
        assert_eq!(e5.name, "Import (2)");

        // Same content produced three distinct local entries with distinct IDs.
        assert_ne!(e1.id, e2.id);
        assert_ne!(e2.id, e3.id);

        for e in [&e1, &e2, &e3, &e4, &e5] {
            assert_eq!(
                read_local_content_in_dir(&tmp.0, local_id(e)).unwrap(),
                code
            );
        }
    }

    #[test]
    fn import_local_leaves_last_used_none_and_sorts_between_older_and_newer_used() {
        let tmp = TempDir::new("import-local-recency");

        let older_used = create_local_in_dir(&tmp.0, "Ancien", "# old", 100, true).unwrap();
        let imported = create_local_in_dir(&tmp.0, "Importé", "# imported", 200, false).unwrap();
        let newer_used = create_local_in_dir(&tmp.0, "Récent", "# new", 300, true).unwrap();

        assert_eq!(imported.created_at, Some(200));
        assert_eq!(imported.last_used_at, None);
        assert_eq!(imported.recency_key(), Some(200));

        let listed = list_in_dir(&tmp.0, SAMPLE_BUILTINS);
        let names: Vec<&str> = listed.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                newer_used.name.as_str(),
                imported.name.as_str(),
                older_used.name.as_str(),
                // Never-used built-ins come last, sorted alphabetically by name.
                "Alpha CSV",
                "Pronote Web",
            ]
        );
    }

    #[test]
    fn record_used_updates_local_and_builtin_without_duplicating() {
        let tmp = TempDir::new("record-used");

        let local = create_local_in_dir(&tmp.0, "Mon script", "# a", 100, false).unwrap();
        assert_eq!(local.last_used_at, None);

        record_used_in_dir(&tmp.0, &local.id, 250, SAMPLE_BUILTINS).unwrap();
        record_used_in_dir(
            &tmp.0,
            &ScriptId::Builtin(String::from("pronote_web")),
            400,
            SAMPLE_BUILTINS,
        )
        .unwrap();
        // Recording an unknown local or builtin ID must never create an entry.
        record_used_in_dir(
            &tmp.0,
            &ScriptId::Local(String::from("script_999")),
            500,
            SAMPLE_BUILTINS,
        )
        .unwrap();
        record_used_in_dir(
            &tmp.0,
            &ScriptId::Builtin(String::from("nonexistent")),
            500,
            SAMPLE_BUILTINS,
        )
        .unwrap();

        let listed = list_in_dir(&tmp.0, SAMPLE_BUILTINS);
        assert_eq!(listed.len(), 3);

        // Built-in used at 400 is now first, local used at 250 second, never-used built-in last.
        assert_eq!(listed[0].id, ScriptId::Builtin(String::from("pronote_web")));
        assert!(listed[0].is_builtin());
        assert_eq!(listed[0].created_at, None);
        assert_eq!(listed[0].last_used_at, Some(400));

        assert_eq!(listed[1].id, local.id);
        assert!(!listed[1].is_builtin());
        assert_eq!(listed[1].created_at, Some(100));
        assert_eq!(listed[1].last_used_at, Some(250));

        assert_eq!(listed[2].id, ScriptId::Builtin(String::from("alpha_csv")));
        assert_eq!(listed[2].last_used_at, None);
    }

    #[test]
    fn rename_local_validates_empty_duplicate_and_allows_self_rename() {
        let tmp = TempDir::new("rename-local");

        let a = create_local_in_dir(&tmp.0, "Script A", "# a", 100, true).unwrap();
        let b = create_local_in_dir(&tmp.0, "Script B", "# b", 200, true).unwrap();
        let a_id = local_id(&a);
        let b_id = local_id(&b);

        // Empty or whitespace-only name rejected.
        assert!(rename_local_in_dir(&tmp.0, a_id, "").is_err());
        assert!(rename_local_in_dir(&tmp.0, a_id, "   ").is_err());

        // Duplicate name rejected.
        assert!(rename_local_in_dir(&tmp.0, a_id, "Script B").is_err());
        assert!(rename_local_in_dir(&tmp.0, a_id, "  Script B  ").is_err());

        // Unknown script rejected.
        assert!(rename_local_in_dir(&tmp.0, "script_999", "Autre").is_err());

        // Self-rename (even with surrounding whitespace) allowed.
        assert_eq!(
            rename_local_in_dir(&tmp.0, a_id, "  Script A  ").unwrap(),
            "Script A"
        );

        // Valid rename updates the index and leaves the script file intact.
        assert_eq!(
            rename_local_in_dir(&tmp.0, a_id, "  Nouveau nom  ").unwrap(),
            "Nouveau nom"
        );
        let listed = list_in_dir(&tmp.0, &[]);
        assert!(
            listed
                .iter()
                .any(|e| e.id == a.id && e.name == "Nouveau nom")
        );
        assert!(listed.iter().any(|e| e.id == b.id && e.name == "Script B"));
        assert_eq!(read_local_content_in_dir(&tmp.0, a_id).unwrap(), "# a");
        assert_eq!(read_local_content_in_dir(&tmp.0, b_id).unwrap(), "# b");
    }

    #[test]
    fn delete_local_removes_index_entry_and_file() {
        let tmp = TempDir::new("delete-local");

        let a = create_local_in_dir(&tmp.0, "Script A", "# a", 100, true).unwrap();
        let b = create_local_in_dir(&tmp.0, "Script B", "# b", 200, true).unwrap();
        let a_id = local_id(&a);
        let a_path = script_path_in_dir(&tmp.0, a_id);
        assert!(a_path.exists());

        delete_local_in_dir(&tmp.0, a_id).unwrap();
        assert!(!a_path.exists());
        assert!(read_local_content_in_dir(&tmp.0, a_id).is_err());

        let listed = list_in_dir(&tmp.0, &[]);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, b.id);

        // Deleting an already-deleted entry/file succeeds cleanly.
        delete_local_in_dir(&tmp.0, a_id).unwrap();

        // Path traversal identifiers are rejected.
        assert!(delete_local_in_dir(&tmp.0, "../outside").is_err());
    }

    #[test]
    fn read_content_and_missing_or_corrupt_index_resilience() {
        let tmp = TempDir::new("corrupt-index");

        // Missing index still returns built-ins cleanly.
        let listed = list_in_dir(&tmp.0, SAMPLE_BUILTINS);
        assert_eq!(listed.len(), 2);

        // Corrupt index is treated as empty local list while still returning built-ins.
        std::fs::write(tmp.0.join(INDEX_FILE_NAME), "{broken json").unwrap();
        let listed = list_in_dir(&tmp.0, SAMPLE_BUILTINS);
        assert_eq!(listed.len(), 2);
        assert!(listed.iter().all(ScriptEntry::is_builtin));

        // Built-in content lookup works and rejects unknown IDs.
        assert_eq!(
            read_builtin_content("pronote_web", SAMPLE_BUILTINS).unwrap(),
            "# name: Pronote Web\nprint('pronote')\n"
        );
        assert!(read_builtin_content("missing", SAMPLE_BUILTINS).is_err());

        // Path traversal rejected on local content reads.
        assert!(read_local_content_in_dir(&tmp.0, "../index.json").is_err());
    }

    #[test]
    fn compiled_builtin_scripts_slice_is_valid() {
        let mut seen_ids = std::collections::BTreeSet::new();
        for script in builtin_scripts() {
            assert!(
                !script.id.is_empty(),
                "built-in script id must not be empty"
            );
            assert!(
                !script.name.is_empty(),
                "built-in script name must not be empty"
            );
            assert!(
                !script.content.is_empty(),
                "built-in script content must not be empty"
            );
            assert!(
                seen_ids.insert(script.id),
                "duplicate built-in script id: {}",
                script.id
            );
        }
    }
}
