//! Import Assistant v2 — Panel 3: read-only generated Python script preview,
//! optional save to disk, and execution handoff.

use std::path::{Path, PathBuf};

use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, OrientableExt, TextBufferExt, TextViewExt, WidgetExt,
};
use relm4::{Component, ComponentParts, ComponentSender, adw, gtk};

use crate::tools::open_save::{self, DefaultSaveFile, ParentWindowHandle};

// ============================================================================
// Pure helpers
// ============================================================================

/// Transliterates a file stem into lowercase ASCII `snake_case`, collapsing
/// non-alphanumeric runs to `_` and stripping leading/trailing `_`.
fn sanitize_filename_stem(raw: &str) -> String {
    let mut ascii = String::with_capacity(raw.len());
    let mut prev_sep = true;

    for ch in raw.chars() {
        let transliterated: Option<&str> = match ch {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => {
                Some("a")
            }
            'æ' | 'Æ' => Some("ae"),
            'ç' | 'Ç' => Some("c"),
            'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => Some("e"),
            'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => Some("i"),
            'ñ' | 'Ñ' => Some("n"),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => {
                Some("o")
            }
            'œ' | 'Œ' => Some("oe"),
            'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => Some("u"),
            'ý' | 'ÿ' | 'Ý' | 'Ÿ' => Some("y"),
            'ß' => Some("ss"),
            _ => None,
        };

        if let Some(s) = transliterated {
            ascii.push_str(s);
            prev_sep = false;
        } else if ch.is_ascii_alphabetic() {
            ascii.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if ch.is_ascii_digit() {
            ascii.push(ch);
            prev_sep = false;
        } else if !prev_sep {
            ascii.push('_');
            prev_sep = true;
        }
    }

    ascii.trim_matches('_').to_owned()
}

/// Suggests a default `.py` filename for saving the generated import script.
pub fn default_script_filename(source_path: Option<&Path>) -> String {
    let Some(stem) = source_path
        .and_then(|p| p.file_stem())
        .map(|s| s.to_string_lossy())
    else {
        return String::from("import.py");
    };

    let clean = sanitize_filename_stem(&stem);
    if clean.is_empty() || clean == "import" {
        String::from("import.py")
    } else if clean.starts_with("import_") {
        format!("{clean}.py")
    } else {
        format!("import_{clean}.py")
    }
}

// ============================================================================
// Component
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
enum SaveStatus {
    Saved(PathBuf),
    Error { path: PathBuf, message: String },
}

pub struct ScriptPanel {
    parent_window: adw::Window,
    script: String,
    args: Vec<String>,
    default_filename: String,
    saved_path: Option<PathBuf>,
    save_status: Option<SaveStatus>,
    saving: bool,
    generation: u64,
    script_dirty: bool,
    reset_scroll: bool,
}

#[derive(Debug)]
pub enum ScriptPanelInput {
    SetScript {
        script: String,
        args: Vec<String>,
        source_path: Option<PathBuf>,
    },
    Reset,
    SaveClicked,
    RequestExecute,
}

#[derive(Debug)]
pub enum ScriptPanelOutput {
    StartSaveDialog,
    EndSaveDialog,
    ExecuteScript {
        path: PathBuf,
        script: String,
        args: Vec<String>,
    },
}

#[derive(Debug)]
pub enum ScriptPanelCmdOutput {
    SavePathChosen {
        generation: u64,
        path: Option<PathBuf>,
    },
    WriteFinished {
        generation: u64,
        path: PathBuf,
        result: Result<(), String>,
    },
}

impl ScriptPanel {
    fn save_status_css_classes(&self) -> &'static [&'static str] {
        match &self.save_status {
            Some(SaveStatus::Saved(_)) => &["success"],
            Some(SaveStatus::Error { .. }) => &["error"],
            None => &[],
        }
    }

    fn save_status_text(&self) -> String {
        match &self.save_status {
            Some(SaveStatus::Saved(path)) => {
                format!("Script enregistré : {}", path.display())
            }
            Some(SaveStatus::Error { path, message }) => {
                format!(
                    "Erreur lors de l'enregistrement de {} : {message}",
                    path.display()
                )
            }
            None => String::new(),
        }
    }

    fn save_status_tooltip(&self) -> Option<String> {
        self.save_status.as_ref().map(|_| self.save_status_text())
    }
}

#[relm4::component(pub)]
impl Component for ScriptPanel {
    type Init = adw::Window;
    type Input = ScriptPanelInput;
    type Output = ScriptPanelOutput;
    type CommandOutput = ScriptPanelCmdOutput;

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Vertical,
            set_spacing: 10,
            set_margin_top: 12,
            set_margin_bottom: 12,
            set_margin_start: 15,
            set_margin_end: 15,
            set_hexpand: true,
            set_vexpand: true,

            gtk::Label {
                set_halign: gtk::Align::Start,
                set_xalign: 0.0,
                add_css_class: "dimmed",
                add_css_class: "monospace",
                set_wrap: true,
                set_wrap_mode: gtk::pango::WrapMode::Char,
                set_selectable: true,
                #[watch]
                set_visible: !model.args.is_empty(),
                #[watch]
                set_label: &super::super::run_python_script::format_args_label(&model.args),
            },

            gtk::Frame {
                set_hexpand: true,
                set_vexpand: true,

                #[name(script_scrolled_window)]
                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_vexpand: true,
                    set_policy: (gtk::PolicyType::Automatic, gtk::PolicyType::Automatic),

                    gtk::TextView {
                        set_editable: false,
                        set_monospace: true,
                        set_top_margin: 8,
                        set_bottom_margin: 8,
                        set_left_margin: 8,
                        set_right_margin: 8,
                        #[wrap(Some)]
                        set_buffer = &gtk::TextBuffer {
                            #[track(model.script_dirty)]
                            set_text: &model.script,
                        },
                    },
                },
            },

            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 12,
                set_valign: gtk::Align::Center,

                gtk::Button {
                    set_label: "Enregistrer le script",
                    #[watch]
                    set_sensitive: !model.saving,
                    connect_clicked => ScriptPanelInput::SaveClicked,
                },

                gtk::Label {
                    set_hexpand: true,
                    set_halign: gtk::Align::Start,
                    set_ellipsize: gtk::pango::EllipsizeMode::End,
                    #[watch]
                    set_visible: model.save_status.is_some(),
                    #[watch]
                    set_css_classes: model.save_status_css_classes(),
                    #[watch]
                    set_label: &model.save_status_text(),
                    #[watch]
                    set_tooltip_text: model.save_status_tooltip().as_deref(),
                },
            },
        }
    }

    fn init(
        parent_window: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let model = ScriptPanel {
            parent_window,
            script: String::new(),
            args: Vec::new(),
            default_filename: String::from("import.py"),
            saved_path: None,
            save_status: None,
            saving: false,
            generation: 0,
            script_dirty: false,
            reset_scroll: false,
        };
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        self.script_dirty = false;
        self.reset_scroll = false;

        match msg {
            ScriptPanelInput::SetScript {
                script,
                args,
                source_path,
            } => {
                let changed = self.script != script || self.args != args;
                self.generation = self.generation.wrapping_add(1);
                self.script = script;
                self.args = args;
                self.default_filename = default_script_filename(source_path.as_deref());
                if changed || matches!(self.save_status, Some(SaveStatus::Error { .. })) {
                    self.save_status = None;
                }
                self.saving = false;
                self.script_dirty = true;
                self.reset_scroll = true;
            }
            ScriptPanelInput::Reset => {
                self.generation = self.generation.wrapping_add(1);
                self.script.clear();
                self.args.clear();
                self.default_filename = String::from("import.py");
                self.saved_path = None;
                self.save_status = None;
                self.saving = false;
                self.script_dirty = true;
                self.reset_scroll = true;
            }
            ScriptPanelInput::SaveClicked => {
                if self.saving {
                    return;
                }
                self.saving = true;
                let generation = self.generation;
                let parent = ParentWindowHandle::from_widget(&self.parent_window);
                let default = match &self.saved_path {
                    Some(path) => DefaultSaveFile::ExistingFile(path.clone()),
                    None => DefaultSaveFile::SuggestedName(self.default_filename.clone()),
                };

                sender.output(ScriptPanelOutput::StartSaveDialog).unwrap();
                sender.oneshot_command(async move {
                    let path = open_save::save_python_dialog(parent, default).await;
                    ScriptPanelCmdOutput::SavePathChosen { generation, path }
                });
            }
            ScriptPanelInput::RequestExecute => {
                let path = self
                    .saved_path
                    .clone()
                    .unwrap_or_else(|| PathBuf::from(&self.default_filename));
                sender
                    .output(ScriptPanelOutput::ExecuteScript {
                        path,
                        script: self.script.clone(),
                        args: self.args.clone(),
                    })
                    .unwrap();
            }
        }
    }

    fn update_cmd(
        &mut self,
        msg: Self::CommandOutput,
        sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        self.script_dirty = false;
        self.reset_scroll = false;

        match msg {
            ScriptPanelCmdOutput::SavePathChosen { generation, path } => {
                sender.output(ScriptPanelOutput::EndSaveDialog).unwrap();
                if generation != self.generation {
                    return;
                }
                let Some(path) = path else {
                    self.saving = false;
                    return;
                };
                let script = self.script.clone();
                sender.oneshot_command(async move {
                    let result = tokio::fs::write(&path, script.as_bytes())
                        .await
                        .map_err(|e| e.to_string());
                    ScriptPanelCmdOutput::WriteFinished {
                        generation,
                        path,
                        result,
                    }
                });
            }
            ScriptPanelCmdOutput::WriteFinished {
                generation,
                path,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                self.saving = false;
                match result {
                    Ok(()) => {
                        self.saved_path = Some(path.clone());
                        self.save_status = Some(SaveStatus::Saved(path));
                    }
                    Err(message) => {
                        self.save_status = Some(SaveStatus::Error { path, message });
                    }
                }
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.reset_scroll {
            widgets.script_scrolled_window.vadjustment().set_value(0.0);
            widgets.script_scrolled_window.hadjustment().set_value(0.0);
        }
    }
}

// ============================================================================
// Unit tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::default_script_filename;
    use std::path::Path;

    #[test]
    fn none_source_path_defaults_to_import_py() {
        assert_eq!(default_script_filename(None), "import.py");
    }

    #[test]
    fn plain_ascii_stem_gets_import_prefix() {
        assert_eq!(
            default_script_filename(Some(Path::new("/tmp/eleves.csv"))),
            "import_eleves.py"
        );
        assert_eq!(
            default_script_filename(Some(Path::new("Colloscope2026.xlsx"))),
            "import_colloscope2026.py"
        );
    }

    #[test]
    fn accented_and_spaced_stem_is_transliterated_and_sanitized() {
        assert_eq!(
            default_script_filename(Some(Path::new("/home/user/Liste des élèves (MP2I).xlsx"))),
            "import_liste_des_eleves_mp2i.py"
        );
        assert_eq!(
            default_script_filename(Some(Path::new("Cœur & Ça — Été.ods"))),
            "import_coeur_ca_ete.py"
        );
    }

    #[test]
    fn stem_starting_with_import_or_equal_to_import_avoids_double_prefix() {
        assert_eq!(
            default_script_filename(Some(Path::new("/tmp/import.csv"))),
            "import.py"
        );
        assert_eq!(
            default_script_filename(Some(Path::new("/tmp/Import.xlsx"))),
            "import.py"
        );
        assert_eq!(
            default_script_filename(Some(Path::new("/tmp/import_eleves.csv"))),
            "import_eleves.py"
        );
        assert_eq!(
            default_script_filename(Some(Path::new("/tmp/Import Élèves.ods"))),
            "import_eleves.py"
        );
        assert_eq!(
            default_script_filename(Some(Path::new("/tmp/important.csv"))),
            "import_important.py"
        );
    }

    #[test]
    fn punctuation_only_or_empty_stem_falls_back_to_import_py() {
        assert_eq!(
            default_script_filename(Some(Path::new("/tmp/---.csv"))),
            "import.py"
        );
        assert_eq!(
            default_script_filename(Some(Path::new("/tmp/!!! ().xlsx"))),
            "import.py"
        );
        assert_eq!(default_script_filename(Some(Path::new("/"))), "import.py");
    }
}
