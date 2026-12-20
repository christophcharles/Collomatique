use std::path::PathBuf;

use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::prelude::{BoxExt, ButtonExt, Cast, GridExt, ListBoxRowExt, WidgetExt};
use relm4::gtk::prelude::OrientableExt;
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_constraints_colloscopes::IlpInnerProblem;

use python_packages::python_is_bundled;

mod install_package;
pub mod mps;
mod python_packages;

/// Whether the document cannot be written to a file as it stands
///
/// An exhaustive match rather than `is_err`: a new
/// [collomatique_storage::EncodeError] variant must come back through here and
/// be given its own answer. Compaction only cures ids above the ceiling, so
/// folding every future error into "compact it" would be a wrong answer told
/// confidently.
fn needs_compaction(data: &collomatique_state_colloscopes::InnerData) -> bool {
    match collomatique_storage::check_encodable(data) {
        Ok(()) => false,
        Err(collomatique_storage::EncodeError::IdAboveCeiling { .. }) => true,
    }
}

/// Counts shown in the "Statistiques du document" section.
///
/// The counting happens here, on the editor side, rather than in the panel:
/// only the counters cross the channel, never a clone of the document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub periods: usize,
    pub weeks: usize,
    pub interrogation_weeks: usize,
    pub subjects: usize,
    pub subjects_with_interrogations: usize,
    pub teachers: usize,
    pub students: usize,
    pub week_patterns: usize,
    pub slots: usize,
    pub incompats: usize,
    pub group_lists: usize,
    pub pairing_rules: usize,
    pub slot_pairing_rules: usize,
    pub assignments: usize,
    pub placed_interrogations: usize,
    pub possible_interrogations: usize,
    pub entity_count: usize,
    pub max_id: Option<u64>,
    /// Whether the document cannot be written to a file as it stands
    ///
    /// The very check the save path runs: an id above the file format's
    /// ceiling makes the document unwritable, and compaction is the way out.
    /// Shown here so the wall is visible before one walks into it.
    pub needs_compaction: bool,
}

impl Stats {
    pub fn from_inner_data(data: &collomatique_state_colloscopes::InnerData) -> Self {
        let params = &data.params;

        let interrogation_weeks = params
            .walk_weeks()
            .filter(|(_, _, w)| w.interrogations)
            .count();

        let subjects_with_interrogations = params
            .subjects
            .ordered_subject_list
            .values()
            .filter(|subject| subject.parameters.interrogation_parameters.is_some())
            .count();

        let assignments = params
            .assignments
            .iter()
            .map(|(_period, _subject, students)| students.len())
            .sum();

        let placed_interrogations = data
            .colloscope
            .iter()
            .filter(|(_key, groups)| !groups.is_empty())
            .count();

        // The possibility oracle is per (slot, week) pair, so this is a full
        // cross-product walk. That is cheap next to what the surrounding
        // interface update already does (it clones every table of the document).
        let week_ids: Vec<_> = params.week_ids().collect();
        let mut possible_interrogations = 0;
        for (slot_id, _slot) in params.slots.all_slots() {
            for week_id in &week_ids {
                if params.is_interrogation_possible(*slot_id, *week_id) {
                    possible_interrogations += 1;
                }
            }
        }

        // `all_ids` only walks the parameter tables, not the colloscope. On a
        // valid document every colloscope id also names a live entity, so the
        // count and the maximum are the same either way.
        let mut entity_count = 0;
        let mut max_id: Option<u64> = None;
        for id in params.all_ids() {
            entity_count += 1;
            let raw = id.inner();
            max_id = Some(match max_id {
                Some(current) => current.max(raw),
                None => raw,
            });
        }

        Stats {
            periods: params.periods.period_count(),
            weeks: params.count_weeks(),
            interrogation_weeks,
            subjects: params.subjects.ordered_subject_list.len(),
            subjects_with_interrogations,
            teachers: params.teachers.teacher_map.len(),
            students: params.students.student_map.len(),
            week_patterns: params.week_patterns.week_pattern_map.len(),
            slots: params.slots.all_slots().count(),
            incompats: params.incompats.incompat_map.len(),
            group_lists: params.group_lists.group_list_map.len(),
            pairing_rules: params.pairings.pairing_rule_map.len(),
            slot_pairing_rules: params.slot_pairings.slot_pairing_rule_map.len(),
            assignments,
            placed_interrogations,
            possible_interrogations,
            entity_count,
            max_id,
            needs_compaction: needs_compaction(data),
        }
    }
}

/// The size of the current ILP problem, when there is one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IlpProblemInfo {
    pub base_variables: usize,
    pub extra_variables: usize,
    pub helper_variables: usize,
    pub user_constraints: usize,
    pub defining_constraints: usize,
}

impl IlpProblemInfo {
    /// The counterpart of [Stats::from_inner_data]: the panel only ever
    /// receives counters, never the problem itself.
    pub fn from_problem(problem: &IlpInnerProblem) -> Self {
        use collomatique_constraints_colloscopes::{ConstraintSource, InternalVar};

        let mut info = IlpProblemInfo::default();

        for var in problem.get_variables().keys() {
            match var {
                InternalVar::Base(_) => info.base_variables += 1,
                InternalVar::Extra(_) => info.extra_variables += 1,
                InternalVar::Helper { .. } => info.helper_variables += 1,
            }
        }

        for (_constraint, source) in problem.get_constraints() {
            match source {
                ConstraintSource::User(_) => info.user_constraints += 1,
                ConstraintSource::DefiningExtra { .. } => info.defining_constraints += 1,
            }
        }

        info
    }

    fn total_variables(&self) -> usize {
        self.base_variables + self.extra_variables + self.helper_variables
    }

    fn total_constraints(&self) -> usize {
        self.user_constraints + self.defining_constraints
    }
}

/// What the "Interpréteur Python" section says.
///
/// Read once, in [Component::init]: neither answer can change while the
/// application runs.
struct PythonInfo {
    /// `3.12.13`, from the library this binary is linked against.
    version: String,
    bundled: bool,
}

impl PythonInfo {
    fn read() -> Self {
        PythonInfo {
            version: collomatique_python_runner::version(),
            bundled: python_is_bundled(),
        }
    }
}

pub struct AdvancedTools {
    stats: Stats,
    ilp_info: Option<IlpProblemInfo>,
    python: PythonInfo,
    /// Owned here rather than by the editor: installing a module concerns
    /// nothing outside this panel -- it does not touch the document, and there
    /// is no answer to bring back.
    install_package_dialog: Controller<install_package::Dialog>,
    /// The MPS export, from the configuration dialog to the written file. Owned here rather
    /// than by the editor: only this panel starts it, and the editor is left with the toasts.
    mps_workflow: Controller<mps::Workflow>,
}

#[derive(Debug)]
pub enum AdvancedToolsInput {
    Update(Stats),
    UpdateIlpProblemInfo(Option<IlpProblemInfo>),

    RunPythonScriptClicked,
    OpenPythonConsoleClicked,
    InstallPackageClicked,
    ExportMpsClicked,
    /// Snapshot of the document, taken by the editor when the export was asked for: hand it to
    /// the export workflow, which drives the rest on its own.
    StartMpsExport {
        params: collomatique_state_colloscopes::colloscope_params::Parameters,
        colloscope: collomatique_state_colloscopes::colloscopes::Colloscope,
        default_file: crate::tools::open_save::DefaultSaveFile,
    },
    MpsExportWriting(PathBuf),
    MpsExportSuccessful(PathBuf),
    MpsExportFailed(PathBuf, String),
    /// Another document was loaded: the export workflow forgets what the previous one was
    /// configured with.
    ResetMpsExportConfig,
    CompactIdsClicked,
    AnonymizeNamesClicked,
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum AdvancedToolsOutput {
    RunPythonScriptClicked,
    /// The console needs the open document, so the click goes up to the editor.
    OpenPythonConsoleClicked,
    ExportMpsClicked,
    /// The model is built and the MPS file is being written.
    MpsExportWriting(PathBuf),
    MpsExportSuccessful(PathBuf),
    MpsExportFailed(PathBuf, String),
    CompactIdsClicked,
    AnonymizeNamesClicked,
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

impl AdvancedTools {
    fn weeks_stat(&self) -> String {
        format!(
            "{} (dont {} avec colles)",
            self.stats.weeks, self.stats.interrogation_weeks
        )
    }

    fn subjects_stat(&self) -> String {
        format!(
            "{} (dont {} avec colles)",
            self.stats.subjects, self.stats.subjects_with_interrogations
        )
    }

    fn placed_interrogations_stat(&self) -> String {
        format!(
            "{} (sur {} possibles)",
            self.stats.placed_interrogations, self.stats.possible_interrogations
        )
    }

    fn ids_stat(&self) -> String {
        format!(
            "{} entités, plus grand identifiant : {}",
            self.stats.entity_count,
            match self.stats.max_id {
                Some(id) => id.to_string(),
                None => "aucun".to_string(),
            }
        )
    }

    fn ilp_variables_stat(&self) -> String {
        match &self.ilp_info {
            Some(info) => format!(
                "{} ({} de base, {} intermédiaires, {} auxiliaires)",
                info.total_variables(),
                info.base_variables,
                info.extra_variables,
                info.helper_variables,
            ),
            None => String::from("Non calculées"),
        }
    }

    fn ilp_constraints_stat(&self) -> String {
        match &self.ilp_info {
            Some(info) => format!(
                "{} ({} du modèle, {} de définition)",
                info.total_constraints(),
                info.user_constraints,
                info.defining_constraints,
            ),
            None => String::from("Non calculées"),
        }
    }

    /// Subtitle under "Interpréteur Python": version, origin, and where extra
    /// modules come from.
    ///
    /// Two situations needing two different answers. With a Python of our own
    /// there is a directory of ours to install into, and a button to do it.
    /// With the machine's Python there is neither: what goes into a shared
    /// interpreter is the distribution's business, and most of them now refuse
    /// pip outright (PEP 668). The sentence names the way out rather than the
    /// packaging we are missing -- someone running a distribution package does
    /// not need to hear the word "flatpak".
    fn generate_python_subtitle(&self) -> String {
        let origin = if self.python.bundled {
            "fourni avec Collomatique"
        } else {
            "installé sur le système"
        };
        let packages = if self.python.bundled {
            "Les modules supplémentaires s'installent dans votre espace personnel, à côté des réglages de Collomatique."
        } else {
            "Les modules supplémentaires s'installent avec le gestionnaire de paquets de votre distribution."
        };

        format!("Python {} ({}). {}", self.python.version, origin, packages)
    }

    fn export_mps_tooltip(&self) -> &'static str {
        if self.ilp_info.is_some() {
            "Exporter le problème d'optimisation au format MPS"
        } else {
            "Aucun problème ILP calculé pour le moment"
        }
    }
}

#[relm4::component(pub)]
impl Component for AdvancedTools {
    type Input = AdvancedToolsInput;
    type Output = AdvancedToolsOutput;
    type Init = ();
    type CommandOutput = ();

    view! {
        #[root]
        gtk::ScrolledWindow {
            set_hexpand: true,
            set_vexpand: true,
            set_policy: (gtk::PolicyType::Automatic, gtk::PolicyType::Automatic),

            adw::Clamp {
                set_maximum_size: 840,
                set_tightening_threshold: 600,

                #[wrap(Some)]
                set_child = &gtk::Box {
                    set_hexpand: true,
                    set_orientation: gtk::Orientation::Vertical,
                    set_margin_top: 24,
                    set_margin_bottom: 32,
                    set_margin_start: 18,
                    set_margin_end: 18,
                    set_spacing: 28,

                    // Warning banner when ID compaction is required before saving
                    gtk::Box {
                        add_css_class: "card",
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 12,
                        #[watch]
                        set_visible: model.stats.needs_compaction,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 12,
                            set_hexpand: true,
                            set_margin_top: 14,
                            set_margin_bottom: 14,
                            set_margin_start: 16,
                            set_margin_end: 16,

                            gtk::Image {
                                set_icon_name: Some("dialog-warning-symbolic"),
                                set_pixel_size: 24,
                                set_valign: gtk::Align::Center,
                                add_css_class: "warning",
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_hexpand: true,
                                set_spacing: 2,
                                set_valign: gtk::Align::Center,

                                gtk::Label {
                                    add_css_class: "heading",
                                    add_css_class: "warning",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_wrap: true,
                                    set_label: "Compaction des identifiants requise",
                                },

                                gtk::Label {
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_wrap: true,
                                    set_label: "Ce document ne peut pas être enregistré tel quel : certains identifiants dépassent la capacité du format de fichier. Compactez-les pour rendre l'enregistrement possible.",
                                },
                            },

                            gtk::Button {
                                set_valign: gtk::Align::Center,
                                set_label: "Compacter",
                                connect_clicked => AdvancedToolsInput::CompactIdsClicked,
                            },
                        },
                    },

                    // Section 1: Outils
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 12,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,

                            gtk::Label {
                                add_css_class: "title-4",
                                set_halign: gtk::Align::Start,
                                set_label: "Outils",
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_wrap: true,
                                set_label: "Actions avancées sur le document et le modèle d'optimisation.",
                            },
                        },

                        gtk::ListBox {
                            set_hexpand: true,
                            add_css_class: "boxed-list",
                            set_selection_mode: gtk::SelectionMode::None,

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Exporter le problème ILP (MPS)",
                                set_subtitle: "Exporte le modèle d'optimisation au format MPS pour un solveur externe",

                                add_prefix = &gtk::Image {
                                    set_icon_name: Some("document-send-symbolic"),
                                    set_valign: gtk::Align::Center,
                                },

                                add_suffix = &gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    set_label: "Exporter",
                                    #[watch]
                                    set_sensitive: model.ilp_info.is_some(),
                                    #[watch]
                                    set_tooltip_text: Some(model.export_mps_tooltip()),
                                    connect_clicked => AdvancedToolsInput::ExportMpsClicked,
                                },
                            },

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Compacter les identifiants",
                                set_subtitle: "Renumérote les entités du document pour réduire le plus grand identifiant",

                                add_prefix = &gtk::Image {
                                    set_icon_name: Some("view-sort-ascending-symbolic"),
                                    set_valign: gtk::Align::Center,
                                },

                                add_suffix = &gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    set_label: "Compacter",
                                    set_tooltip_text: Some("Renuméroter les identifiants du document"),
                                    connect_clicked => AdvancedToolsInput::CompactIdsClicked,
                                },
                            },

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Anonymiser les noms",
                                set_subtitle: "Remplace les noms des élèves et des colleurs par des noms anonymes",

                                add_prefix = &gtk::Image {
                                    set_icon_name: Some("view-conceal-symbolic"),
                                    set_valign: gtk::Align::Center,
                                },

                                add_suffix = &gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    set_label: "Anonymiser",
                                    set_tooltip_text: Some("Anonymiser les noms des élèves et des colleurs"),
                                    connect_clicked => AdvancedToolsInput::AnonymizeNamesClicked,
                                },
                            },
                        },
                    },

                    // Section 2: Interpréteur Python
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 12,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,

                            gtk::Label {
                                add_css_class: "title-4",
                                set_halign: gtk::Align::Start,
                                set_label: "Interpréteur Python",
                            },

                            // No #[watch]: version and packaging origin are read once at startup.
                            gtk::Label {
                                add_css_class: "dimmed",
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_wrap: true,
                                set_label: &model.generate_python_subtitle(),
                            },
                        },

                        gtk::ListBox {
                            set_hexpand: true,
                            add_css_class: "boxed-list",
                            set_selection_mode: gtk::SelectionMode::None,

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Exécuter un script Python",
                                set_subtitle: "Lance un script Python externe sur le document ouvert",

                                add_prefix = &gtk::Image {
                                    set_icon_name: Some("text-x-script"),
                                    set_valign: gtk::Align::Center,
                                },

                                add_suffix = &gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    set_label: "Exécuter",
                                    set_tooltip_text: Some("Choisir et exécuter un script Python"),
                                    connect_clicked => AdvancedToolsInput::RunPythonScriptClicked,
                                },
                            },

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Console Python",
                                set_subtitle: "Ouvre un interpréteur interactif connecté au document ouvert",

                                add_prefix = &gtk::Image {
                                    set_icon_name: Some("utilities-terminal-symbolic"),
                                    set_valign: gtk::Align::Center,
                                },

                                add_suffix = &gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    set_label: "Ouvrir",
                                    set_tooltip_text: Some("Ouvrir la console Python interactive"),
                                    connect_clicked => AdvancedToolsInput::OpenPythonConsoleClicked,
                                },
                            },

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Installer un paquet",
                                set_subtitle: "Installe un module Python supplémentaire via pip",
                                // Hidden rather than greyed out where Python belongs to
                                // the machine: there is no directory of ours to install
                                // into there, so this is not a button waiting to become
                                // available, it is a button that does not apply. The
                                // subtitle above says what to do instead.
                                set_visible: model.python.bundled,

                                add_prefix = &gtk::Image {
                                    set_icon_name: Some("system-software-install-symbolic"),
                                    set_valign: gtk::Align::Center,
                                },

                                add_suffix = &gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    set_label: "Installer",
                                    set_tooltip_text: Some("Installer un paquet Python avec pip"),
                                    connect_clicked => AdvancedToolsInput::InstallPackageClicked,
                                },
                            },
                        },
                    },

                    // Section 3: Statistiques du document
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 12,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,

                            gtk::Label {
                                add_css_class: "title-4",
                                set_halign: gtk::Align::Start,
                                set_label: "Statistiques du document",
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_wrap: true,
                                set_label: "Vue d'ensemble en lecture seule des éléments du document et du problème ILP.",
                            },
                        },

                        gtk::Box {
                            add_css_class: "card",
                            set_hexpand: true,
                            set_orientation: gtk::Orientation::Vertical,

                            gtk::Grid {
                                set_hexpand: true,
                                set_margin_top: 16,
                                set_margin_bottom: 16,
                                set_margin_start: 18,
                                set_margin_end: 18,
                                set_column_spacing: 24,
                                set_row_spacing: 8,

                                attach[0, 0, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Périodes",
                                },
                                attach[1, 0, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    #[watch]
                                    set_label: &model.stats.periods.to_string(),
                                },

                                attach[0, 1, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Semaines",
                                },
                                attach[1, 1, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    set_wrap: true,
                                    #[watch]
                                    set_label: &model.weeks_stat(),
                                },

                                attach[0, 2, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Matières",
                                },
                                attach[1, 2, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    set_wrap: true,
                                    #[watch]
                                    set_label: &model.subjects_stat(),
                                },

                                attach[0, 3, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Colleurs",
                                },
                                attach[1, 3, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    #[watch]
                                    set_label: &model.stats.teachers.to_string(),
                                },

                                attach[0, 4, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Élèves",
                                },
                                attach[1, 4, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    #[watch]
                                    set_label: &model.stats.students.to_string(),
                                },

                                attach[0, 5, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Modèles de périodicité",
                                },
                                attach[1, 5, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    #[watch]
                                    set_label: &model.stats.week_patterns.to_string(),
                                },

                                attach[0, 6, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Créneaux de colles",
                                },
                                attach[1, 6, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    #[watch]
                                    set_label: &model.stats.slots.to_string(),
                                },

                                attach[0, 7, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Incompatibilités horaires",
                                },
                                attach[1, 7, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    #[watch]
                                    set_label: &model.stats.incompats.to_string(),
                                },

                                attach[0, 8, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Listes de groupes",
                                },
                                attach[1, 8, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    #[watch]
                                    set_label: &model.stats.group_lists.to_string(),
                                },

                                attach[0, 9, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Appariements de matières",
                                },
                                attach[1, 9, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    #[watch]
                                    set_label: &model.stats.pairing_rules.to_string(),
                                },

                                attach[0, 10, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Appariements de créneaux",
                                },
                                attach[1, 10, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    #[watch]
                                    set_label: &model.stats.slot_pairing_rules.to_string(),
                                },

                                attach[0, 11, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Inscriptions dans les matières",
                                },
                                attach[1, 11, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    #[watch]
                                    set_label: &model.stats.assignments.to_string(),
                                },

                                attach[0, 12, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Colles placées",
                                },
                                attach[1, 12, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    set_wrap: true,
                                    #[watch]
                                    set_label: &model.placed_interrogations_stat(),
                                },

                                attach[0, 13, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Identifiants",
                                },
                                attach[1, 13, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    set_wrap: true,
                                    #[watch]
                                    set_label: &model.ids_stat(),
                                },

                                attach[0, 14, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Variables ILP",
                                },
                                attach[1, 14, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    set_wrap: true,
                                    #[watch]
                                    set_label: &model.ilp_variables_stat(),
                                },

                                attach[0, 15, 1, 1] = &gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_label: "Contraintes ILP",
                                },
                                attach[1, 15, 1, 1] = &gtk::Label {
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_hexpand: true,
                                    set_wrap: true,
                                    #[watch]
                                    set_label: &model.ilp_constraints_stat(),
                                },
                            },
                        },
                    },
                },
            },
        }
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        // `root` is this panel, not a window: relm4 resolves the toplevel late,
        // once the widget tree is built, which is how every other panel here
        // gives its dialogs a parent.
        let install_package_dialog = install_package::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                install_package::DialogOutput::PresentParent => AdvancedToolsInput::PresentParent,
            });

        let mps_workflow = mps::Workflow::builder()
            .launch(root.clone().upcast::<gtk::Widget>())
            .forward(sender.input_sender(), |msg| match msg {
                mps::WorkflowOutput::Writing(path) => AdvancedToolsInput::MpsExportWriting(path),
                mps::WorkflowOutput::Successful(path) => {
                    AdvancedToolsInput::MpsExportSuccessful(path)
                }
                mps::WorkflowOutput::Failed(path, error) => {
                    AdvancedToolsInput::MpsExportFailed(path, error)
                }
                mps::WorkflowOutput::PresentParent => AdvancedToolsInput::PresentParent,
            });

        let model = AdvancedTools {
            stats: Stats::default(),
            ilp_info: None,
            python: PythonInfo::read(),
            install_package_dialog,
            mps_workflow,
        };
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            AdvancedToolsInput::Update(stats) => {
                self.stats = stats;
            }
            AdvancedToolsInput::UpdateIlpProblemInfo(info) => {
                self.ilp_info = info;
            }
            AdvancedToolsInput::RunPythonScriptClicked => {
                sender
                    .output(AdvancedToolsOutput::RunPythonScriptClicked)
                    .unwrap();
            }
            AdvancedToolsInput::OpenPythonConsoleClicked => {
                sender
                    .output(AdvancedToolsOutput::OpenPythonConsoleClicked)
                    .unwrap();
            }
            AdvancedToolsInput::InstallPackageClicked => {
                self.install_package_dialog
                    .sender()
                    .send(install_package::DialogInput::Show)
                    .unwrap();
            }
            // The click goes up to the editor, which alone can snapshot the document, and comes
            // back down as `StartMpsExport`.
            AdvancedToolsInput::ExportMpsClicked => {
                sender
                    .output(AdvancedToolsOutput::ExportMpsClicked)
                    .unwrap();
            }
            AdvancedToolsInput::StartMpsExport {
                params,
                colloscope,
                default_file,
            } => {
                self.mps_workflow
                    .sender()
                    .send(mps::WorkflowInput::Start {
                        params,
                        colloscope,
                        default_file,
                    })
                    .unwrap();
            }
            AdvancedToolsInput::MpsExportWriting(path) => {
                sender
                    .output(AdvancedToolsOutput::MpsExportWriting(path))
                    .unwrap();
            }
            AdvancedToolsInput::MpsExportSuccessful(path) => {
                sender
                    .output(AdvancedToolsOutput::MpsExportSuccessful(path))
                    .unwrap();
            }
            AdvancedToolsInput::MpsExportFailed(path, error) => {
                sender
                    .output(AdvancedToolsOutput::MpsExportFailed(path, error))
                    .unwrap();
            }
            AdvancedToolsInput::ResetMpsExportConfig => {
                self.mps_workflow
                    .sender()
                    .send(mps::WorkflowInput::Reset)
                    .unwrap();
            }
            AdvancedToolsInput::CompactIdsClicked => {
                sender
                    .output(AdvancedToolsOutput::CompactIdsClicked)
                    .unwrap();
            }
            AdvancedToolsInput::AnonymizeNamesClicked => {
                sender
                    .output(AdvancedToolsOutput::AnonymizeNamesClicked)
                    .unwrap();
            }
            AdvancedToolsInput::PresentParent => {
                sender.output(AdvancedToolsOutput::PresentParent).unwrap();
            }
        }
    }
}
