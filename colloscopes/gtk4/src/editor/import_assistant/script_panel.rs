//! Import Assistant v2 — Panel 3: read-only generated Python script preview
//! and execution handoff.

use gtk::prelude::{AdjustmentExt, BoxExt, OrientableExt, TextBufferExt, TextViewExt, WidgetExt};
use relm4::{ComponentParts, ComponentSender, SimpleComponent, gtk};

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

/// Suggests a clean `.py` filename when exporting a script named `name`.
#[allow(dead_code)]
pub fn suggested_export_filename(name: &str) -> String {
    let trimmed = name.trim();
    let stem = if trimmed.len() >= 3
        && trimmed.as_bytes()[trimmed.len() - 3..].eq_ignore_ascii_case(b".py")
    {
        &trimmed[..trimmed.len() - 3]
    } else {
        trimmed
    };

    let clean = sanitize_filename_stem(stem);
    if clean.is_empty() {
        String::from("import.py")
    } else {
        format!("{clean}.py")
    }
}

// ============================================================================
// Component
// ============================================================================

pub struct ScriptPanel {
    script: String,
    args: Vec<String>,
    script_name: String,
    script_dirty: bool,
    reset_scroll: bool,
}

#[derive(Debug)]
pub enum ScriptPanelInput {
    SetScript {
        script: String,
        args: Vec<String>,
        script_name: String,
    },
    Reset,
    RequestExecute,
}

#[derive(Debug)]
pub enum ScriptPanelOutput {
    ExecuteScript {
        name: String,
        script: String,
        args: Vec<String>,
    },
}

#[relm4::component(pub)]
impl SimpleComponent for ScriptPanel {
    type Init = ();
    type Input = ScriptPanelInput;
    type Output = ScriptPanelOutput;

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

            gtk::Label {
                set_halign: gtk::Align::Start,
                set_xalign: 0.0,
                add_css_class: "dimmed",
                add_css_class: "caption",
                set_wrap: true,
                #[watch]
                set_visible: !model.script_name.is_empty(),
                #[watch]
                set_label: &format!(
                    "L'exécution enregistrera automatiquement ce script dans votre recueil local sous le nom « {} ».",
                    model.script_name
                ),
            },
        }
    }

    fn init(
        _init: Self::Init,
        root: Self::Root,
        _sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let model = ScriptPanel {
            script: String::new(),
            args: Vec::new(),
            script_name: String::new(),
            script_dirty: false,
            reset_scroll: false,
        };
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.script_dirty = false;
        self.reset_scroll = false;

        match msg {
            ScriptPanelInput::SetScript {
                script,
                args,
                script_name,
            } => {
                let trimmed = script_name.trim();
                self.script_name = if trimmed.is_empty() {
                    String::from("Import")
                } else {
                    trimmed.to_owned()
                };
                self.script = script;
                self.args = args;
                self.script_dirty = true;
                self.reset_scroll = true;
            }
            ScriptPanelInput::Reset => {
                self.script.clear();
                self.args.clear();
                self.script_name.clear();
                self.script_dirty = true;
                self.reset_scroll = true;
            }
            ScriptPanelInput::RequestExecute => {
                sender
                    .output(ScriptPanelOutput::ExecuteScript {
                        name: self.script_name.clone(),
                        script: self.script.clone(),
                        args: self.args.clone(),
                    })
                    .unwrap();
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
    use super::{sanitize_filename_stem, suggested_export_filename};

    #[test]
    fn sanitize_filename_stem_transliterates_and_normalizes() {
        assert_eq!(sanitize_filename_stem("Élèves MP2I"), "eleves_mp2i");
        assert_eq!(sanitize_filename_stem("Cœur & Ça — Été"), "coeur_ca_ete");
        assert_eq!(sanitize_filename_stem("Straße Æther"), "strasse_aether");
        assert_eq!(sanitize_filename_stem("  ___foo--bar___  "), "foo_bar");
        assert_eq!(sanitize_filename_stem("!!! ()"), "");
    }

    #[test]
    fn suggested_export_filename_handles_plain_and_accented_names() {
        assert_eq!(suggested_export_filename("Pronote Web"), "pronote_web.py");
        assert_eq!(
            suggested_export_filename("Colloscope2026"),
            "colloscope2026.py"
        );
        assert_eq!(
            suggested_export_filename("Liste des élèves (MP2I)"),
            "liste_des_eleves_mp2i.py"
        );
        assert_eq!(
            suggested_export_filename("Import Pronote (2)"),
            "import_pronote_2.py"
        );
        assert_eq!(
            suggested_export_filename("Cœur & Ça — Été"),
            "coeur_ca_ete.py"
        );
    }

    #[test]
    fn suggested_export_filename_strips_existing_py_extension() {
        assert_eq!(suggested_export_filename("mon_script.py"), "mon_script.py");
        assert_eq!(suggested_export_filename("MonScript.PY"), "monscript.py");
        assert_eq!(suggested_export_filename("  élèves.Py  "), "eleves.py");
        assert_eq!(suggested_export_filename(".py"), "import.py");
    }

    #[test]
    fn suggested_export_filename_falls_back_to_import_py_when_empty() {
        assert_eq!(suggested_export_filename(""), "import.py");
        assert_eq!(suggested_export_filename("   "), "import.py");
        assert_eq!(suggested_export_filename("---"), "import.py");
        assert_eq!(suggested_export_filename("!!! ()"), "import.py");
    }

    #[test]
    fn suggested_export_filename_handles_short_and_multibyte_tail_safely() {
        assert_eq!(suggested_export_filename("a"), "a.py");
        assert_eq!(suggested_export_filename("É"), "e.py");
        assert_eq!(suggested_export_filename("Été"), "ete.py");
        assert_eq!(suggested_export_filename("œ"), "oe.py");
        assert_eq!(suggested_export_filename("😀"), "import.py");
    }
}
