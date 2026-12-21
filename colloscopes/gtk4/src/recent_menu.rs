//! Shared "Fichiers récents" submenu for the primary application menu
//!
//! All three top-level screens (welcome, loading, editor) start their primary
//! menu with the same file section ("Nouveau", "Ouvrir", and, when non-empty,
//! the "Fichiers récents" submenu). Keeping one shared `gio::Menu` section and
//! refreshing it right before any menu button pops up ensures the list is
//! always current — across saves, loads, other running instances, and
//! newly plugged/unplugged drives — without duplicating menu logic per screen.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use collomatique_settings::recent_files::{self, Entry};
use gtk::glib::prelude::{Cast, ToVariant};
use gtk::prelude::{MenuModelExt, PopoverExt, WidgetExt};
use relm4::actions::ActionName;
use relm4::gtk;

/// Name of the parameterized `app.*` action that opens a recent file by its
/// index in the current menu snapshot.
pub const OPEN_RECENT_ACTION_NAME: &str = "open_recent";

/// Maximum displayed character count for a filename in the recent submenu.
const MAX_FILENAME_CHARS: usize = 36;

/// Maximum displayed character count for a disambiguating parent folder label.
const MAX_PARENT_CHARS: usize = 24;

/// Shared dynamic file section and recent-files snapshot backing the primary
/// hamburger menu on every screen.
#[derive(Clone)]
pub struct RecentMenu {
    file_section: gtk::gio::Menu,
    recent_submenu: gtk::gio::Menu,
    entries: Rc<RefCell<Vec<Entry>>>,
}

impl RecentMenu {
    pub fn new() -> Self {
        let file_section = gtk::gio::Menu::new();
        file_section.append(Some("Nouveau"), Some(&crate::NewAction::action_name()));
        file_section.append(Some("Ouvrir"), Some(&crate::OpenAction::action_name()));

        let recent_submenu = gtk::gio::Menu::new();

        let menu = Self {
            file_section,
            recent_submenu,
            entries: Rc::new(RefCell::new(Vec::new())),
        };
        menu.refresh();
        menu
    }

    /// Re-reads the recent files list from disk, re-checks each entry's
    /// availability on the filesystem, and updates the shared `gio::Menu`.
    pub fn refresh(&self) {
        let entries_with_availability: Vec<(Entry, bool)> = recent_files::list()
            .into_iter()
            .map(|entry| {
                let available = std::fs::metadata(&entry.access).is_ok();
                (entry, available)
            })
            .collect();
        self.apply_entries(entries_with_availability);
    }

    fn apply_entries(&self, entries_with_availability: Vec<(Entry, bool)>) {
        let labels = format_entry_labels(&entries_with_availability);

        let mut stored = self.entries.borrow_mut();
        stored.clear();
        stored.extend(entries_with_availability.iter().map(|(e, _)| e.clone()));
        drop(stored);

        self.recent_submenu.remove_all();

        if entries_with_availability.is_empty() {
            while self.file_section.n_items() > 2 {
                self.file_section.remove(2);
            }
            return;
        }

        let files_section = gtk::gio::Menu::new();
        let open_action = format!("app.{OPEN_RECENT_ACTION_NAME}");
        let unavailable_action = crate::RecentUnavailableAction::action_name();

        for (index, ((_, available), label)) in entries_with_availability
            .iter()
            .zip(labels.iter())
            .enumerate()
        {
            let item = if *available {
                let item = gtk::gio::MenuItem::new(Some(label), None);
                item.set_action_and_target_value(
                    Some(&open_action),
                    Some(&(index as u32).to_variant()),
                );
                item
            } else {
                gtk::gio::MenuItem::new(Some(label), Some(&unavailable_action))
            };
            files_section.append_item(&item);
        }

        let clear_section = gtk::gio::Menu::new();
        clear_section.append(
            Some("Effacer la liste"),
            Some(&crate::ClearRecentsAction::action_name()),
        );

        self.recent_submenu.append_section(None, &files_section);
        self.recent_submenu.append_section(None, &clear_section);

        if self.file_section.n_items() == 2 {
            self.file_section
                .append_submenu(Some("Fichiers récents"), &self.recent_submenu);
        }
    }

    /// Returns the access path corresponding to `index` in the last refreshed
    /// snapshot, if any.
    pub fn path_at(&self, index: u32) -> Option<PathBuf> {
        self.entries
            .borrow()
            .get(index as usize)
            .map(|entry| entry.access.clone())
    }

    /// Prepends the shared file section ("Nouveau", "Ouvrir", and dynamic
    /// "Fichiers récents" submenu) to `button`'s existing `gio::Menu`, and
    /// wires a pre-popup callback so the list refreshes every time the menu is
    /// opened.
    pub fn attach_to_menu_button(&self, button: &gtk::MenuButton) {
        let menu = button
            .menu_model()
            .expect("menu button must have a gio::Menu model")
            .downcast::<gtk::gio::Menu>()
            .expect("menu model must be a gio::Menu");
        menu.prepend_section(None, &self.file_section);

        let recent_menu = self.clone();
        disable_popover_hhomogeneous(button);
        button.set_create_popup_func(move |btn| {
            recent_menu.refresh();
            if btn.menu_model().is_none() {
                btn.set_menu_model(Some(&menu));
            }
            disable_popover_hhomogeneous(btn);
        });
    }
}

/// Stops `GtkPopoverMenu`'s internal `GtkStack` from forcing the main menu page
/// to match the width of the "Fichiers récents" submenu.
fn disable_popover_hhomogeneous(button: &gtk::MenuButton) {
    if let Some(popover) = button.popover()
        && let Some(child) = popover.child()
        && let Some(stack) = find_stack(&child)
    {
        stack.set_hhomogeneous(false);
    }
}

fn find_stack(widget: &gtk::Widget) -> Option<gtk::Stack> {
    if let Ok(stack) = widget.clone().downcast::<gtk::Stack>() {
        return Some(stack);
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(stack) = find_stack(&current) {
            return Some(stack);
        }
        child = current.next_sibling();
    }
    None
}

fn base_name(display: &Path) -> String {
    match display.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => display.to_string_lossy().into_owned(),
    }
}

fn parent_name(display: &Path) -> Option<String> {
    display
        .parent()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
}

/// Escapes underscores so GTK's `gio::Menu` does not turn them into mnemonic
/// underlines.
fn escape_mnemonic(label: &str) -> String {
    label.replace('_', "__")
}

/// Truncates `text` in the middle with `…` if it exceeds `max_chars`.
fn ellipsize_middle(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_string();
    }
    if max_chars <= 1 {
        return "…".to_string();
    }
    let keep = max_chars - 1;
    let head = keep.div_ceil(2);
    let tail = keep - head;
    let mut out = String::with_capacity(text.len());
    out.extend(&chars[..head]);
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// Truncates `text` at the start with `…` if it exceeds `max_chars`, keeping
/// the most specific trailing path components visible.
fn ellipsize_start(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_string();
    }
    if max_chars <= 1 {
        return "…".to_string();
    }
    let tail = max_chars - 1;
    let mut out = String::with_capacity(text.len());
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// Formats menu item labels for `entries`, disambiguating colliding filenames
/// with their parent directory and annotating unavailable files.
fn format_entry_labels(entries: &[(Entry, bool)]) -> Vec<String> {
    let base_names: Vec<String> = entries
        .iter()
        .map(|(entry, _)| base_name(&entry.display))
        .collect();

    let mut base_counts: HashMap<&str, usize> = HashMap::new();
    for name in &base_names {
        *base_counts.entry(name.as_str()).or_insert(0) += 1;
    }

    let parent_names: Vec<Option<String>> = entries
        .iter()
        .map(|(entry, _)| parent_name(&entry.display))
        .collect();

    let mut base_parent_counts: HashMap<(&str, Option<&str>), usize> = HashMap::new();
    for (base, parent) in base_names.iter().zip(parent_names.iter()) {
        *base_parent_counts
            .entry((base.as_str(), parent.as_deref()))
            .or_insert(0) += 1;
    }

    entries
        .iter()
        .enumerate()
        .map(|(idx, (entry, available))| {
            let base = &base_names[idx];
            let shown_base = ellipsize_middle(base, MAX_FILENAME_CHARS);
            let mut label = if base_counts[base.as_str()] <= 1 {
                shown_base
            } else {
                let parent = parent_names[idx].as_deref();
                if let Some(p) = parent
                    && base_parent_counts[&(base.as_str(), Some(p))] == 1
                {
                    let shown_parent = ellipsize_middle(p, MAX_PARENT_CHARS);
                    format!("{shown_base} ({shown_parent})")
                } else if let Some(dir) = entry.display.parent()
                    && !dir.as_os_str().is_empty()
                {
                    let dir_str = dir.to_string_lossy();
                    let shown_dir = ellipsize_start(&dir_str, MAX_PARENT_CHARS);
                    format!("{shown_base} ({shown_dir})")
                } else {
                    shown_base
                }
            };

            if !available {
                label.push_str(" (introuvable)");
            }

            escape_mnemonic(&label)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(display: &str) -> Entry {
        Entry {
            access: PathBuf::from(display),
            display: PathBuf::from(display),
        }
    }

    #[test]
    fn unique_names_escape_underscores_and_mark_unavailable() {
        let entries = vec![
            (entry("/home/alice/colles_2026.clmq"), true),
            (entry("/mnt/usb/mp2i_save.clmq"), false),
        ];

        assert_eq!(
            format_entry_labels(&entries),
            vec![
                "colles__2026.clmq".to_string(),
                "mp2i__save.clmq (introuvable)".to_string(),
            ]
        );
    }

    #[test]
    fn duplicate_filenames_disambiguate_with_parent_folder_or_full_parent_path() {
        let entries = vec![
            (entry("/home/alice/2025/colloscope.clmq"), true),
            (entry("/home/alice/2026/colloscope.clmq"), true),
            (entry("/home/alice/a/shared/autre.clmq"), true),
            (entry("/home/alice/b/shared/autre.clmq"), false),
        ];

        assert_eq!(
            format_entry_labels(&entries),
            vec![
                "colloscope.clmq (2025)".to_string(),
                "colloscope.clmq (2026)".to_string(),
                "autre.clmq (/home/alice/a/shared)".to_string(),
                "autre.clmq (/home/alice/b/shared) (introuvable)".to_string(),
            ]
        );
    }

    #[test]
    fn long_filenames_and_parent_paths_are_ellipsized_before_escaping() {
        let entries = vec![
            (
                entry("/home/alice/mon_colloscope_tres_long_2025_2026_final.clmq"),
                true,
            ),
            (
                entry("/home/christoph/Documents/Prepa/2025-2026/MP2I/colloscope.clmq"),
                true,
            ),
            (
                entry("/home/christoph/Documents/Prepa/2024-2025/MP2I/colloscope.clmq"),
                true,
            ),
        ];

        let labels = format_entry_labels(&entries);
        // Unescaped filename is capped at MAX_FILENAME_CHARS, then `_` is doubled.
        let unescaped_first = labels[0].replace("__", "_");
        assert_eq!(unescaped_first.chars().count(), MAX_FILENAME_CHARS);
        assert!(unescaped_first.starts_with("mon_colloscope_"));
        assert!(unescaped_first.ends_with("_final.clmq"));
        assert!(labels[0].contains("__"));

        assert_eq!(labels[1], "colloscope.clmq (…ts/Prepa/2025-2026/MP2I)");
        assert_eq!(labels[2], "colloscope.clmq (…ts/Prepa/2024-2025/MP2I)");
    }
}
