//! Dedicated « Importer » sidebar panel managing local, built-in, and recent
//! external import scripts.

use std::collections::BTreeMap;
use std::path::PathBuf;

use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, FactorySender,
    adw, gtk,
};

use collomatique_settings::import_scripts::{self, ScriptEntry, ScriptId};
use collomatique_settings::recent_import_scripts::{self, Entry as RecentEntry};

use super::import_assistant::persistence::{self, EmbeddedPlanStatus, LoadedImportPlan};
use super::import_assistant::script_panel::suggested_export_filename;
use crate::tools;

mod delete_dialog;
mod rename_dialog;
mod view_code_dialog;

// ============================================================================
// Pure helpers
// ============================================================================

/// Filter applied to the unified script repository when built-in scripts exist.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ScriptFilter {
    #[default]
    All,
    LocalOnly,
    BuiltinOnly,
}

impl ScriptFilter {
    fn from_index(index: u32) -> Self {
        match index {
            1 => ScriptFilter::LocalOnly,
            2 => ScriptFilter::BuiltinOnly,
            _ => ScriptFilter::All,
        }
    }

    fn matches(self, entry: &ScriptEntry) -> bool {
        match self {
            ScriptFilter::All => true,
            ScriptFilter::LocalOnly => !entry.is_builtin(),
            ScriptFilter::BuiltinOnly => entry.is_builtin(),
        }
    }
}

/// Sort order for the unified script repository.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ScriptSort {
    #[default]
    Recency,
    Name,
}

impl ScriptSort {
    fn from_index(index: u32) -> Self {
        match index {
            1 => ScriptSort::Name,
            _ => ScriptSort::Recency,
        }
    }
}

/// Filters and sorts managed script entries according to the active view controls.
fn filter_and_sort_scripts(
    entries: &[ScriptEntry],
    filter: ScriptFilter,
    sort: ScriptSort,
) -> Vec<ScriptEntry> {
    let mut visible: Vec<ScriptEntry> = entries
        .iter()
        .filter(|entry| filter.matches(entry))
        .cloned()
        .collect();

    match sort {
        ScriptSort::Recency => visible.sort_by(ScriptEntry::cmp_by_recency),
        ScriptSort::Name => visible.sort_by(ScriptEntry::cmp_by_name),
    }

    visible
}

/// Formats `last_used_at` (Unix seconds) into a French subtitle in the given
/// timezone (`"Utilisé le DD/MM/YYYY à HH:MM"` or `"Jamais exécuté"`).
fn format_last_used_with_tz<Tz: chrono::TimeZone>(last_used_at: Option<u64>, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let Some(ts) = last_used_at else {
        return String::from("Jamais exécuté");
    };
    let Ok(ts_i64) = i64::try_from(ts) else {
        return String::from("Jamais exécuté");
    };
    let Some(utc) = chrono::DateTime::from_timestamp(ts_i64, 0) else {
        return String::from("Jamais exécuté");
    };
    let local = utc.with_timezone(tz);
    format!("Utilisé le {}", local.format("%d/%m/%Y à %H:%M"))
}

/// Formats `last_used_at` (Unix seconds) in the user's local timezone.
fn format_last_used(last_used_at: Option<u64>) -> String {
    format_last_used_with_tz(last_used_at, &chrono::Local)
}

/// Visual state of the « Repartir de ce modèle dans l'assistant » button on a
/// managed script row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ReopenButtonState {
    sensitive: bool,
    icon_name: &'static str,
    warning_class: bool,
    tooltip: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
enum ScriptPlanStatus {
    Embedded(EmbeddedPlanStatus),
    ReadError,
}

fn reopen_button_state(status: &ScriptPlanStatus) -> ReopenButtonState {
    match status {
        ScriptPlanStatus::Embedded(EmbeddedPlanStatus::Valid(_)) => ReopenButtonState {
            sensitive: true,
            icon_name: "edit-copy-symbolic",
            warning_class: false,
            tooltip: "Repartir de ce modèle dans l'assistant",
        },
        ScriptPlanStatus::Embedded(EmbeddedPlanStatus::None) => ReopenButtonState {
            sensitive: false,
            icon_name: "edit-copy-symbolic",
            warning_class: false,
            tooltip: "Ce script n'a pas été généré par l'assistant",
        },
        ScriptPlanStatus::Embedded(EmbeddedPlanStatus::Incompatible(_)) => ReopenButtonState {
            sensitive: false,
            icon_name: "dialog-warning-symbolic",
            warning_class: true,
            tooltip: "Le modèle embarqué n'est pas compatible avec cette version de Collomatique",
        },
        ScriptPlanStatus::ReadError => ReopenButtonState {
            sensitive: false,
            icon_name: "dialog-warning-symbolic",
            warning_class: true,
            tooltip: "Impossible de lire ce script",
        },
    }
}

fn inspect_embedded_plan(content_result: Result<String, String>) -> ScriptPlanStatus {
    match content_result {
        Ok(content) => ScriptPlanStatus::Embedded(persistence::extract_embedded_plan(&content)),
        Err(_) => ScriptPlanStatus::ReadError,
    }
}

// ============================================================================
// ImportPanel component
// ============================================================================

pub struct ImportPanel {
    has_builtins: bool,
    all_scripts: Vec<ScriptEntry>,
    plan_statuses: BTreeMap<ScriptId, ScriptPlanStatus>,
    filter: ScriptFilter,
    sort: ScriptSort,
    scripts: FactoryVecDeque<ScriptRow>,
    recent_scripts: FactoryVecDeque<RecentScriptRow>,
    view_code_dialog: Controller<view_code_dialog::Dialog>,
    rename_dialog: Controller<rename_dialog::Dialog>,
    delete_dialog: Controller<delete_dialog::Dialog>,
}

#[derive(Debug)]
pub enum ImportPanelInput {
    Refresh,
    CreateNewScriptClicked,
    ImportLocalScriptClicked,
    ChooseExternalScriptClicked,
    FilterChanged(u32),
    SortChanged(u32),

    RunManagedScript {
        id: ScriptId,
        name: String,
    },
    ReopenInAssistant(Box<LoadedImportPlan>),
    ViewManagedCode {
        id: ScriptId,
        name: String,
    },
    ExportManagedScript {
        id: ScriptId,
        name: String,
    },
    RenameLocalScript {
        id: String,
        current_name: String,
    },
    LocalScriptRenamed {
        new_name: String,
    },
    DeleteLocalScript {
        id: String,
        name: String,
    },
    ConfirmDeleteLocalScript {
        id: String,
        name: String,
    },

    RunRecentScript(PathBuf),
    ViewRecentCode {
        access: PathBuf,
        display: PathBuf,
    },
    ClearRecentScripts,

    /// A sub-dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum ImportPanelOutput {
    CreateNewScript,
    ReopenInAssistant(Box<LoadedImportPlan>),
    RunManagedScript { id: ScriptId, name: String },
    RunExternalScript(PathBuf),
    ChooseExternalScript,
    ShowToast(String),
    ShowError(String),
    SaveError(PathBuf, String),
    PythonLoadingError(PathBuf, String),
    StartOpenSaveDialog,
    EndOpenSaveDialog,
    PresentParent,
}

#[derive(Debug)]
pub enum ImportPanelCommandOutput {
    ImportFileNotChosen,
    ImportFileChosen(PathBuf),
    ImportFileRead {
        path: PathBuf,
        result: Result<String, String>,
    },
    ExportFileNotChosen,
    ExportFileChosen {
        path: PathBuf,
        content: String,
    },
    ExportFinished {
        path: PathBuf,
        result: Result<(), String>,
    },
    RecentCodeRead {
        display: PathBuf,
        result: Result<String, String>,
    },
}

impl ImportPanel {
    fn reload_all(&mut self) {
        self.all_scripts = import_scripts::list();
        self.plan_statuses = self
            .all_scripts
            .iter()
            .map(|entry| {
                let status = inspect_embedded_plan(import_scripts::read_content(&entry.id));
                (entry.id.clone(), status)
            })
            .collect();
        self.rebuild_script_rows();

        let mut recents_guard = self.recent_scripts.guard();
        recents_guard.clear();
        for entry in recent_import_scripts::list() {
            recents_guard.push_back(entry);
        }
    }

    fn rebuild_script_rows(&mut self) {
        let effective_filter = if self.has_builtins {
            self.filter
        } else {
            ScriptFilter::All
        };
        let visible = filter_and_sort_scripts(&self.all_scripts, effective_filter, self.sort);

        let mut guard = self.scripts.guard();
        guard.clear();
        for entry in visible {
            let plan_status = self
                .plan_statuses
                .get(&entry.id)
                .cloned()
                .unwrap_or(ScriptPlanStatus::Embedded(EmbeddedPlanStatus::None));
            guard.push_back(ScriptRowInit { entry, plan_status });
        }
    }

    fn empty_state_title(&self) -> &'static str {
        if self.all_scripts.is_empty() {
            "Aucun script d'importation enregistré"
        } else {
            "Aucun script ne correspond au filtre sélectionné"
        }
    }

    fn empty_state_subtitle(&self) -> &'static str {
        if self.all_scripts.is_empty() {
            "Créez un script avec l'assistant d'importation ou importez un fichier .py existant dans votre recueil local."
        } else {
            "Changez le filtre ci-dessus pour afficher les autres scripts disponibles."
        }
    }
}

/// Registers the lightweight CSS classes used by `ImportPanel` once per display
/// using Libadwaita's semantic theme colors.
fn ensure_import_panel_css() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| {
        if let Some(display) = gtk::gdk::Display::default() {
            let provider = gtk::CssProvider::new();
            #[allow(deprecated)]
            provider.load_from_data(
                ".dev-warning-banner {\n\
                    background-color: alpha(@warning_bg_color, 0.22);\n\
                    border-bottom: 1px solid alpha(@warning_bg_color, 0.45);\n\
                    padding: 8px 16px;\n\
                }\n\
                .script-tag-builtin {\n\
                    background-color: alpha(@accent_bg_color, 0.15);\n\
                    color: @accent_color;\n\
                    border-radius: 999px;\n\
                    padding: 2px 9px;\n\
                    font-size: 0.8em;\n\
                    font-weight: 600;\n\
                }",
            );
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    });
}

#[relm4::component(pub)]
impl Component for ImportPanel {
    type Init = ();
    type Input = ImportPanelInput;
    type Output = ImportPanelOutput;
    type CommandOutput = ImportPanelCommandOutput;

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Vertical,
            set_hexpand: true,
            set_vexpand: true,

            // Work-in-progress warning banner (full-width bar, centered content)
            gtk::Box {
                add_css_class: "dev-warning-banner",
                set_orientation: gtk::Orientation::Horizontal,
                set_hexpand: true,
                set_halign: gtk::Align::Fill,

                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 10,
                    set_hexpand: true,
                    set_halign: gtk::Align::Center,

                    gtk::Image {
                        set_icon_name: Some("dialog-warning-symbolic"),
                        add_css_class: "warning",
                        set_valign: gtk::Align::Center,
                    },

                    gtk::Label {
                        set_halign: gtk::Align::Start,
                        set_wrap: true,
                        set_use_markup: true,
                        set_label: "<b>Fonctionnalité en cours de développement :</b> l'assistant d'importation et le recueil de scripts sont encore susceptibles d'évoluer.",
                    },
                },
            },

            gtk::ScrolledWindow {
                set_hexpand: true,
                set_vexpand: true,
                set_policy: (gtk::PolicyType::Automatic, gtk::PolicyType::Automatic),

                adw::Clamp {
                    set_maximum_size: 840,
                    set_tightening_threshold: 600,

                    #[wrap(Some)]
                    set_child = &gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_hexpand: true,
                        set_margin_top: 24,
                        set_margin_bottom: 32,
                        set_margin_start: 18,
                        set_margin_end: 18,
                        set_spacing: 30,

                        // Unified script collection section
                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 12,

                            // Section header + primary/secondary solid buttons
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 12,
                                set_valign: gtk::Align::Center,

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_hexpand: true,
                                    set_spacing: 2,
                                    set_valign: gtk::Align::Center,

                                    gtk::Label {
                                        add_css_class: "title-4",
                                        set_halign: gtk::Align::Start,
                                        set_label: "Scripts d'importation",
                                    },

                                    gtk::Label {
                                        add_css_class: "dimmed",
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_wrap: true,
                                        set_label: "Scripts personnels et modèles fournis avec Collomatique.",
                                    },
                                },

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,
                                    set_valign: gtk::Align::Center,

                                    gtk::Button {
                                        set_valign: gtk::Align::Center,
                                        set_tooltip_text: Some("Copier un fichier .py dans le recueil local"),
                                        adw::ButtonContent {
                                            set_icon_name: "document-open-symbolic",
                                            set_label: "Importer…",
                                        },
                                        connect_clicked => ImportPanelInput::ImportLocalScriptClicked,
                                    },

                                    gtk::Button {
                                        add_css_class: "suggested-action",
                                        set_valign: gtk::Align::Center,
                                        set_tooltip_text: Some("Ouvrir l'assistant d'importation sur un fichier tableur"),
                                        adw::ButtonContent {
                                            set_icon_name: "list-add-symbolic",
                                            set_label: "Nouveau script",
                                        },
                                        connect_clicked => ImportPanelInput::CreateNewScriptClicked,
                                    },
                                },
                            },

                            // Filter segmented control + sort dropdown
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 12,
                                set_margin_top: 2,
                                #[watch]
                                set_visible: !model.all_scripts.is_empty(),

                                #[local_ref]
                                filter_toggle_group -> adw::ToggleGroup {
                                    set_halign: gtk::Align::Start,
                                    set_valign: gtk::Align::Center,
                                    set_visible: model.has_builtins,
                                    set_tooltip_text: Some("Filtrer les scripts affichés"),
                                },

                                gtk::Box {
                                    set_hexpand: true,
                                },

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,
                                    set_valign: gtk::Align::Center,

                                    gtk::Label {
                                        add_css_class: "dimmed",
                                        set_valign: gtk::Align::Center,
                                        set_label: "Trier par",
                                    },

                                    gtk::DropDown::from_strings(&["Récents", "Nom (A → Z)"]) {
                                        set_valign: gtk::Align::Center,
                                        set_tooltip_text: Some("Ordre de tri des scripts"),
                                        connect_selected_notify[sender] => move |dropdown| {
                                            sender.input(ImportPanelInput::SortChanged(dropdown.selected()));
                                        },
                                    },
                                },
                            },

                            #[local_ref]
                            scripts_widget -> gtk::ListBox {
                                add_css_class: "boxed-list",
                                set_selection_mode: gtk::SelectionMode::None,
                                #[watch]
                                set_visible: !model.scripts.is_empty(),
                            },

                            // Empty state card
                            gtk::Box {
                                add_css_class: "card",
                                set_orientation: gtk::Orientation::Vertical,
                                set_halign: gtk::Align::Fill,
                                #[watch]
                                set_visible: model.scripts.is_empty(),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_spacing: 8,
                                    set_margin_top: 28,
                                    set_margin_bottom: 28,
                                    set_margin_start: 24,
                                    set_margin_end: 24,

                                    gtk::Image {
                                        set_icon_name: Some("system-run-symbolic"),
                                        set_pixel_size: 40,
                                        add_css_class: "dimmed",
                                        set_margin_bottom: 4,
                                    },

                                    gtk::Label {
                                        add_css_class: "title-4",
                                        set_halign: gtk::Align::Center,
                                        set_justify: gtk::Justification::Center,
                                        set_wrap: true,
                                        #[watch]
                                        set_label: model.empty_state_title(),
                                    },

                                    gtk::Label {
                                        add_css_class: "dimmed",
                                        set_halign: gtk::Align::Center,
                                        set_justify: gtk::Justification::Center,
                                        set_wrap: true,
                                        #[watch]
                                        set_label: model.empty_state_subtitle(),
                                    },
                                },
                            },
                        },

                        // External scripts section (always visible)
                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 12,

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 12,
                                set_valign: gtk::Align::Center,

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_hexpand: true,
                                    set_spacing: 2,
                                    set_valign: gtk::Align::Center,

                                    gtk::Label {
                                        add_css_class: "title-4",
                                        set_halign: gtk::Align::Start,
                                        set_label: "Scripts extérieurs",
                                    },

                                    gtk::Label {
                                        add_css_class: "dimmed",
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_wrap: true,
                                        set_label: "Exécutez ponctuellement un fichier .py depuis le disque sans l'ajouter au recueil.",
                                    },
                                },

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,
                                    set_valign: gtk::Align::Center,

                                    gtk::Button {
                                        set_icon_name: "edit-delete-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        set_tooltip_text: Some("Effacer la liste des scripts récents"),
                                        #[watch]
                                        set_visible: !model.recent_scripts.is_empty(),
                                        connect_clicked => ImportPanelInput::ClearRecentScripts,
                                    },

                                    gtk::Button {
                                        set_valign: gtk::Align::Center,
                                        set_tooltip_text: Some("Exécuter un fichier .py depuis le disque sans l'ajouter au recueil"),
                                        adw::ButtonContent {
                                            set_icon_name: "media-playback-start-symbolic",
                                            set_label: "Exécuter un fichier…",
                                        },
                                        connect_clicked => ImportPanelInput::ChooseExternalScriptClicked,
                                    },
                                },
                            },

                            #[local_ref]
                            recent_scripts_widget -> gtk::ListBox {
                                add_css_class: "boxed-list",
                                set_selection_mode: gtk::SelectionMode::None,
                                #[watch]
                                set_visible: !model.recent_scripts.is_empty(),
                            },

                            // Symmetrical empty state for recent external scripts
                            gtk::Box {
                                add_css_class: "card",
                                set_orientation: gtk::Orientation::Vertical,
                                set_halign: gtk::Align::Fill,
                                #[watch]
                                set_visible: model.recent_scripts.is_empty(),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_spacing: 6,
                                    set_margin_top: 24,
                                    set_margin_bottom: 24,
                                    set_margin_start: 24,
                                    set_margin_end: 24,

                                    gtk::Label {
                                        add_css_class: "heading",
                                        set_halign: gtk::Align::Center,
                                        set_justify: gtk::Justification::Center,
                                        set_wrap: true,
                                        set_label: "Aucun script extérieur exécuté récemment",
                                    },

                                    gtk::Label {
                                        add_css_class: "dimmed",
                                        set_halign: gtk::Align::Center,
                                        set_justify: gtk::Justification::Center,
                                        set_wrap: true,
                                        set_label: "Les fichiers .py lancés ponctuellement apparaîtront ici pour y accéder rapidement.",
                                    },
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
        ensure_import_panel_css();

        let filter_toggle_group = adw::ToggleGroup::new();
        filter_toggle_group.add(adw::Toggle::builder().label("Tous").build());
        filter_toggle_group.add(adw::Toggle::builder().label("Personnels").build());
        filter_toggle_group.add(adw::Toggle::builder().label("Intégrés").build());
        filter_toggle_group.set_active(0);
        {
            let sender = sender.clone();
            filter_toggle_group.connect_active_notify(move |group| {
                sender.input(ImportPanelInput::FilterChanged(group.active()));
            });
        }

        let scripts = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.input_sender(), |msg| match msg {
                ScriptRowOutput::Run { id, name } => {
                    ImportPanelInput::RunManagedScript { id, name }
                }
                ScriptRowOutput::ReopenInAssistant(plan) => {
                    ImportPanelInput::ReopenInAssistant(plan)
                }
                ScriptRowOutput::ViewCode { id, name } => {
                    ImportPanelInput::ViewManagedCode { id, name }
                }
                ScriptRowOutput::Export { id, name } => {
                    ImportPanelInput::ExportManagedScript { id, name }
                }
                ScriptRowOutput::Rename { id, current_name } => {
                    ImportPanelInput::RenameLocalScript { id, current_name }
                }
                ScriptRowOutput::Delete { id, name } => {
                    ImportPanelInput::DeleteLocalScript { id, name }
                }
            });

        let recent_scripts = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.input_sender(), |msg| match msg {
                RecentScriptRowOutput::Run(path) => ImportPanelInput::RunRecentScript(path),
                RecentScriptRowOutput::ViewCode { access, display } => {
                    ImportPanelInput::ViewRecentCode { access, display }
                }
            });

        let view_code_dialog = view_code_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                view_code_dialog::DialogOutput::PresentParent => ImportPanelInput::PresentParent,
            });

        let rename_dialog = rename_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                rename_dialog::DialogOutput::Renamed { new_name } => {
                    ImportPanelInput::LocalScriptRenamed { new_name }
                }
                rename_dialog::DialogOutput::PresentParent => ImportPanelInput::PresentParent,
            });

        let delete_dialog = delete_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                delete_dialog::DialogOutput::Confirmed { id, name } => {
                    ImportPanelInput::ConfirmDeleteLocalScript { id, name }
                }
                delete_dialog::DialogOutput::PresentParent => ImportPanelInput::PresentParent,
            });

        let model = ImportPanel {
            has_builtins: !import_scripts::builtin_scripts().is_empty(),
            all_scripts: Vec::new(),
            plan_statuses: BTreeMap::new(),
            filter: ScriptFilter::All,
            sort: ScriptSort::Recency,
            scripts,
            recent_scripts,
            view_code_dialog,
            rename_dialog,
            delete_dialog,
        };

        let scripts_widget = model.scripts.widget();
        let recent_scripts_widget = model.recent_scripts.widget();
        let widgets = view_output!();

        sender.input(ImportPanelInput::Refresh);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        match message {
            ImportPanelInput::Refresh => {
                self.reload_all();
            }
            ImportPanelInput::CreateNewScriptClicked => {
                sender.output(ImportPanelOutput::CreateNewScript).unwrap();
            }
            ImportPanelInput::ImportLocalScriptClicked => {
                sender
                    .output(ImportPanelOutput::StartOpenSaveDialog)
                    .unwrap();
                let parent = tools::open_save::ParentWindowHandle::from_widget(root);
                sender.oneshot_command(async move {
                    match tools::open_save::open_python_dialog(parent).await {
                        Some(path) => ImportPanelCommandOutput::ImportFileChosen(path),
                        None => ImportPanelCommandOutput::ImportFileNotChosen,
                    }
                });
            }
            ImportPanelInput::ChooseExternalScriptClicked => {
                sender
                    .output(ImportPanelOutput::ChooseExternalScript)
                    .unwrap();
            }
            ImportPanelInput::FilterChanged(index) => {
                let next = ScriptFilter::from_index(index);
                if next != self.filter {
                    self.filter = next;
                    self.rebuild_script_rows();
                }
            }
            ImportPanelInput::SortChanged(index) => {
                let next = ScriptSort::from_index(index);
                if next != self.sort {
                    self.sort = next;
                    self.rebuild_script_rows();
                }
            }
            ImportPanelInput::RunManagedScript { id, name } => {
                sender
                    .output(ImportPanelOutput::RunManagedScript { id, name })
                    .unwrap();
            }
            ImportPanelInput::ReopenInAssistant(plan) => {
                sender
                    .output(ImportPanelOutput::ReopenInAssistant(plan))
                    .unwrap();
            }
            ImportPanelInput::ViewManagedCode { id, name } => {
                match import_scripts::read_content(&id) {
                    Ok(code) => {
                        let subtitle = match id {
                            ScriptId::Builtin(_) => String::from("Script intégré"),
                            ScriptId::Local(_) => String::from("Script personnel"),
                        };
                        self.view_code_dialog
                            .emit(view_code_dialog::DialogInput::Show {
                                title: name,
                                subtitle,
                                code,
                            });
                    }
                    Err(err) => {
                        sender.output(ImportPanelOutput::ShowError(err)).unwrap();
                    }
                }
            }
            ImportPanelInput::ExportManagedScript { id, name } => {
                match import_scripts::read_content(&id) {
                    Ok(content) => {
                        let suggested = suggested_export_filename(&name);
                        sender
                            .output(ImportPanelOutput::StartOpenSaveDialog)
                            .unwrap();
                        let parent = tools::open_save::ParentWindowHandle::from_widget(root);
                        sender.oneshot_command(async move {
                            match tools::open_save::save_python_dialog(
                                parent,
                                tools::open_save::DefaultSaveFile::SuggestedName(suggested),
                            )
                            .await
                            {
                                Some(path) => {
                                    ImportPanelCommandOutput::ExportFileChosen { path, content }
                                }
                                None => ImportPanelCommandOutput::ExportFileNotChosen,
                            }
                        });
                    }
                    Err(err) => {
                        sender.output(ImportPanelOutput::ShowError(err)).unwrap();
                    }
                }
            }
            ImportPanelInput::RenameLocalScript { id, current_name } => {
                self.rename_dialog
                    .emit(rename_dialog::DialogInput::Show { id, current_name });
            }
            ImportPanelInput::LocalScriptRenamed { new_name } => {
                self.reload_all();
                sender
                    .output(ImportPanelOutput::ShowToast(format!(
                        "Script renommé en « {new_name} »."
                    )))
                    .unwrap();
            }
            ImportPanelInput::DeleteLocalScript { id, name } => {
                self.delete_dialog
                    .emit(delete_dialog::DialogInput::Show { id, name });
            }
            ImportPanelInput::ConfirmDeleteLocalScript { id, name } => {
                match import_scripts::delete_local(&id) {
                    Ok(()) => {
                        self.reload_all();
                        sender
                            .output(ImportPanelOutput::ShowToast(format!(
                                "Script « {name} » supprimé."
                            )))
                            .unwrap();
                    }
                    Err(err) => {
                        sender
                            .output(ImportPanelOutput::ShowError(format!(
                                "Impossible de supprimer le script : {err}"
                            )))
                            .unwrap();
                    }
                }
            }
            ImportPanelInput::RunRecentScript(path) => {
                sender
                    .output(ImportPanelOutput::RunExternalScript(path))
                    .unwrap();
            }
            ImportPanelInput::ViewRecentCode { access, display } => {
                sender.oneshot_command(async move {
                    let result = tokio::fs::read_to_string(&access)
                        .await
                        .map_err(|e| e.to_string());
                    ImportPanelCommandOutput::RecentCodeRead { display, result }
                });
            }
            ImportPanelInput::ClearRecentScripts => {
                recent_import_scripts::clear();
                self.reload_all();
            }
            ImportPanelInput::PresentParent => {
                sender.output(ImportPanelOutput::PresentParent).unwrap();
            }
        }
    }

    fn update_cmd(
        &mut self,
        message: Self::CommandOutput,
        sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        match message {
            ImportPanelCommandOutput::ImportFileNotChosen => {
                sender.output(ImportPanelOutput::EndOpenSaveDialog).unwrap();
            }
            ImportPanelCommandOutput::ImportFileChosen(path) => {
                sender.output(ImportPanelOutput::EndOpenSaveDialog).unwrap();
                sender.oneshot_command(async move {
                    let result = tokio::fs::read_to_string(&path)
                        .await
                        .map_err(|e| e.to_string());
                    ImportPanelCommandOutput::ImportFileRead { path, result }
                });
            }
            ImportPanelCommandOutput::ImportFileRead { path, result } => match result {
                Ok(content) => {
                    let stem = path
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default();
                    match import_scripts::import_local(&stem, &content) {
                        Ok(entry) => {
                            self.reload_all();
                            sender
                                .output(ImportPanelOutput::ShowToast(format!(
                                    "Script « {} » importé dans le recueil.",
                                    entry.name
                                )))
                                .unwrap();
                        }
                        Err(err) => {
                            sender
                                .output(ImportPanelOutput::ShowError(format!(
                                    "Impossible d'importer le script : {err}"
                                )))
                                .unwrap();
                        }
                    }
                }
                Err(err) => {
                    sender
                        .output(ImportPanelOutput::PythonLoadingError(path, err))
                        .unwrap();
                }
            },
            ImportPanelCommandOutput::ExportFileNotChosen => {
                sender.output(ImportPanelOutput::EndOpenSaveDialog).unwrap();
            }
            ImportPanelCommandOutput::ExportFileChosen { path, content } => {
                sender.output(ImportPanelOutput::EndOpenSaveDialog).unwrap();
                sender.oneshot_command(async move {
                    let result = tokio::fs::write(&path, content)
                        .await
                        .map_err(|e| e.to_string());
                    ImportPanelCommandOutput::ExportFinished { path, result }
                });
            }
            ImportPanelCommandOutput::ExportFinished { path, result } => match result {
                Ok(()) => {
                    sender
                        .output(ImportPanelOutput::ShowToast(format!(
                            "Script exporté vers {}",
                            path.to_string_lossy()
                        )))
                        .unwrap();
                }
                Err(err) => {
                    sender
                        .output(ImportPanelOutput::SaveError(path, err))
                        .unwrap();
                }
            },
            ImportPanelCommandOutput::RecentCodeRead { display, result } => match result {
                Ok(code) => {
                    let title = display
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| display.to_string_lossy().to_string());
                    let subtitle = display
                        .parent()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_default();
                    self.view_code_dialog
                        .emit(view_code_dialog::DialogInput::Show {
                            title,
                            subtitle,
                            code,
                        });
                }
                Err(err) => {
                    self.reload_all();
                    sender
                        .output(ImportPanelOutput::PythonLoadingError(display, err))
                        .unwrap();
                }
            },
        }
    }
}

// ============================================================================
// ScriptRow (FactoryComponent for unified managed script list)
// ============================================================================

struct ScriptRowInit {
    entry: ScriptEntry,
    plan_status: ScriptPlanStatus,
}

struct ScriptRow {
    entry: ScriptEntry,
    plan_status: ScriptPlanStatus,
}

impl ScriptRow {
    fn loaded_plan(&self) -> Option<LoadedImportPlan> {
        match &self.plan_status {
            ScriptPlanStatus::Embedded(EmbeddedPlanStatus::Valid(plan)) => Some(plan.clone()),
            ScriptPlanStatus::Embedded(
                EmbeddedPlanStatus::None | EmbeddedPlanStatus::Incompatible(_),
            )
            | ScriptPlanStatus::ReadError => None,
        }
    }
}

#[derive(Debug)]
enum ScriptRowOutput {
    Run { id: ScriptId, name: String },
    ReopenInAssistant(Box<LoadedImportPlan>),
    ViewCode { id: ScriptId, name: String },
    Export { id: ScriptId, name: String },
    Rename { id: String, current_name: String },
    Delete { id: String, name: String },
}

#[relm4::factory]
impl FactoryComponent for ScriptRow {
    type Init = ScriptRowInit;
    type Input = ();
    type Output = ScriptRowOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::ListBox;

    view! {
        #[root]
        adw::ActionRow {
            // Script names are plain text, not Pango markup (`&` or `<` must stay intact).
            set_use_markup: false,
            set_title: &self.entry.name,
            set_subtitle: &format_last_used(self.entry.last_used_at),
            set_title_lines: 1,
            set_subtitle_lines: 1,
            set_activatable: false,

            add_suffix = &gtk::Label {
                set_label: "Intégré",
                add_css_class: "script-tag-builtin",
                set_valign: gtk::Align::Center,
                set_margin_end: 8,
                set_tooltip_text: Some("Script fourni avec Collomatique"),
                set_visible: self.entry.is_builtin(),
            },

            add_suffix = &gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 4,
                set_valign: gtk::Align::Center,

                gtk::Button {
                    set_icon_name: "media-playback-start-symbolic",
                    add_css_class: "circular",
                    set_margin_end: 4,
                    set_tooltip_text: Some("Exécuter ce script"),
                    connect_clicked[sender, id = self.entry.id.clone(), name = self.entry.name.clone()] => move |_| {
                        sender
                            .output(ScriptRowOutput::Run {
                                id: id.clone(),
                                name: name.clone(),
                            })
                            .unwrap();
                    },
                },

                #[name(reopen_button)]
                gtk::Button {
                    set_icon_name: reopen_state.icon_name,
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_sensitive: reopen_state.sensitive,
                    set_tooltip_text: Some(reopen_state.tooltip),
                    connect_clicked[sender, plan = self.loaded_plan()] => move |_| {
                        if let Some(loaded) = plan.clone() {
                            sender
                                .output(ScriptRowOutput::ReopenInAssistant(Box::new(loaded)))
                                .unwrap();
                        }
                    },
                },

                gtk::Button {
                    set_icon_name: "view-reveal-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_tooltip_text: Some("Voir le code du script"),
                    connect_clicked[sender, id = self.entry.id.clone(), name = self.entry.name.clone()] => move |_| {
                        sender
                            .output(ScriptRowOutput::ViewCode {
                                id: id.clone(),
                                name: name.clone(),
                            })
                            .unwrap();
                    },
                },

                gtk::Button {
                    set_icon_name: "document-save-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_tooltip_text: Some("Exporter en fichier .py…"),
                    connect_clicked[sender, id = self.entry.id.clone(), name = self.entry.name.clone()] => move |_| {
                        sender
                            .output(ScriptRowOutput::Export {
                                id: id.clone(),
                                name: name.clone(),
                            })
                            .unwrap();
                    },
                },

                gtk::Button {
                    set_icon_name: "document-edit-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_sensitive: !self.entry.is_builtin(),
                    set_tooltip_text: Some(if self.entry.is_builtin() {
                        "Impossible de renommer un script intégré"
                    } else {
                        "Renommer ce script"
                    }),
                    connect_clicked[sender, id = self.entry.id.clone(), name = self.entry.name.clone()] => move |_| {
                        if let ScriptId::Local(local_id) = &id {
                            sender
                                .output(ScriptRowOutput::Rename {
                                    id: local_id.clone(),
                                    current_name: name.clone(),
                                })
                                .unwrap();
                        }
                    },
                },

                gtk::Button {
                    set_icon_name: "user-trash-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_sensitive: !self.entry.is_builtin(),
                    set_tooltip_text: Some(if self.entry.is_builtin() {
                        "Impossible de supprimer un script intégré"
                    } else {
                        "Supprimer ce script"
                    }),
                    connect_clicked[sender, id = self.entry.id.clone(), name = self.entry.name.clone()] => move |_| {
                        if let ScriptId::Local(local_id) = &id {
                            sender
                                .output(ScriptRowOutput::Delete {
                                    id: local_id.clone(),
                                    name: name.clone(),
                                })
                                .unwrap();
                        }
                    },
                },
            },
        }
    }

    fn init_model(init: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self {
            entry: init.entry,
            plan_status: init.plan_status,
        }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let reopen_state = reopen_button_state(&self.plan_status);
        let widgets = view_output!();
        if reopen_state.warning_class {
            widgets.reopen_button.add_css_class("warning");
        }
        widgets
    }

    fn update(&mut self, _msg: Self::Input, _sender: FactorySender<Self>) {}
}

// ============================================================================
// RecentScriptRow (FactoryComponent for recent external scripts)
// ============================================================================

struct RecentScriptRow {
    entry: RecentEntry,
    available: bool,
}

#[derive(Debug)]
enum RecentScriptRowOutput {
    Run(PathBuf),
    ViewCode { access: PathBuf, display: PathBuf },
}

#[relm4::factory]
impl FactoryComponent for RecentScriptRow {
    type Init = RecentEntry;
    type Input = ();
    type Output = RecentScriptRowOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::ListBox;

    view! {
        #[root]
        adw::ActionRow {
            // File paths are plain text, not Pango markup.
            set_use_markup: false,
            set_title: &self.title(),
            set_subtitle: &self.subtitle(),
            set_title_lines: 1,
            set_subtitle_lines: 1,
            set_tooltip_text: Some(&self.entry.display.to_string_lossy()),
            set_activatable: false,
            set_sensitive: self.available,

            add_suffix = &gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 4,
                set_valign: gtk::Align::Center,
                set_visible: self.available,

                gtk::Button {
                    set_icon_name: "media-playback-start-symbolic",
                    add_css_class: "circular",
                    set_margin_end: 4,
                    set_tooltip_text: Some("Exécuter ce script"),
                    connect_clicked[sender, path = self.entry.access.clone()] => move |_| {
                        sender.output(RecentScriptRowOutput::Run(path.clone())).unwrap();
                    },
                },

                gtk::Button {
                    set_icon_name: "view-reveal-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_tooltip_text: Some("Voir le code du script"),
                    connect_clicked[sender, access = self.entry.access.clone(), display = self.entry.display.clone()] => move |_| {
                        sender
                            .output(RecentScriptRowOutput::ViewCode {
                                access: access.clone(),
                                display: display.clone(),
                            })
                            .unwrap();
                    },
                },
            },
        }
    }

    fn init_model(entry: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        let available = std::fs::metadata(&entry.access).is_ok();
        Self { entry, available }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let widgets = view_output!();
        widgets
    }

    fn update(&mut self, _msg: Self::Input, _sender: FactorySender<Self>) {}
}

impl RecentScriptRow {
    fn title(&self) -> String {
        match self.entry.display.file_name() {
            Some(name) => name.to_string_lossy().to_string(),
            None => self.entry.display.to_string_lossy().to_string(),
        }
    }

    fn subtitle(&self) -> String {
        if !self.available {
            return String::from("Fichier déplacé ou supprimé");
        }
        match self.entry.display.parent() {
            Some(dir) => dir.to_string_lossy().to_string(),
            None => String::new(),
        }
    }
}

// ============================================================================
// Unit tests
// ============================================================================

#[cfg(test)]
mod tests {
    use chrono::FixedOffset;

    use super::*;

    fn local_entry(
        id: &str,
        name: &str,
        created_at: u64,
        last_used_at: Option<u64>,
    ) -> ScriptEntry {
        ScriptEntry {
            id: ScriptId::Local(id.to_string()),
            name: name.to_string(),
            created_at: Some(created_at),
            last_used_at,
        }
    }

    fn builtin_entry(id: &str, name: &str, last_used_at: Option<u64>) -> ScriptEntry {
        ScriptEntry {
            id: ScriptId::Builtin(id.to_string()),
            name: name.to_string(),
            created_at: None,
            last_used_at,
        }
    }

    #[test]
    fn format_last_used_handles_none_and_fixed_offset_timestamps() {
        let utc = FixedOffset::east_opt(0).unwrap();
        let cest = FixedOffset::east_opt(2 * 3600).unwrap();

        assert_eq!(format_last_used_with_tz(None, &utc), "Jamais exécuté");
        assert_eq!(format_last_used_with_tz(None, &cest), "Jamais exécuté");

        // 2026-09-01 07:05:00 UTC == 01/09/2026 à 09:05 in UTC+2
        let ts = 1_788_246_300u64;
        assert_eq!(
            format_last_used_with_tz(Some(ts), &utc),
            "Utilisé le 01/09/2026 à 07:05"
        );
        assert_eq!(
            format_last_used_with_tz(Some(ts), &cest),
            "Utilisé le 01/09/2026 à 09:05"
        );

        // Out-of-range u64 falls back gracefully without panicking.
        assert_eq!(
            format_last_used_with_tz(Some(u64::MAX), &utc),
            "Jamais exécuté"
        );
    }

    #[test]
    fn filter_and_sort_scripts_filters_and_orders_correctly() {
        let entries = vec![
            local_entry("script_1", "Zebra", 100, Some(150)),
            local_entry("script_2", "alpha", 250, None),
            builtin_entry("pronote", "Pronote Web", None),
            builtin_entry("ecole", "École directe", Some(300)),
        ];

        // All + Recency: École directe (300) > alpha (created 250) > Zebra (150) > Pronote Web (never)
        let by_recency = filter_and_sort_scripts(&entries, ScriptFilter::All, ScriptSort::Recency);
        let names: Vec<&str> = by_recency.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["École directe", "alpha", "Zebra", "Pronote Web"]
        );

        // All + Name (case-insensitive)
        let by_name = filter_and_sort_scripts(&entries, ScriptFilter::All, ScriptSort::Name);
        let names: Vec<&str> = by_name.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["alpha", "Pronote Web", "Zebra", "École directe"]
        );

        // LocalOnly + Name
        let local_only =
            filter_and_sort_scripts(&entries, ScriptFilter::LocalOnly, ScriptSort::Name);
        let names: Vec<&str> = local_only.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["alpha", "Zebra"]);

        // BuiltinOnly + Recency
        let builtin_only =
            filter_and_sort_scripts(&entries, ScriptFilter::BuiltinOnly, ScriptSort::Recency);
        let names: Vec<&str> = builtin_only.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["École directe", "Pronote Web"]);
    }

    #[test]
    fn filter_and_sort_index_conversions() {
        assert_eq!(ScriptFilter::from_index(0), ScriptFilter::All);
        assert_eq!(ScriptFilter::from_index(1), ScriptFilter::LocalOnly);
        assert_eq!(ScriptFilter::from_index(2), ScriptFilter::BuiltinOnly);
        assert_eq!(ScriptFilter::from_index(99), ScriptFilter::All);

        assert_eq!(ScriptSort::from_index(0), ScriptSort::Recency);
        assert_eq!(ScriptSort::from_index(1), ScriptSort::Name);
        assert_eq!(ScriptSort::from_index(99), ScriptSort::Recency);
    }

    #[test]
    fn reopen_button_state_maps_all_three_embedded_plan_statuses() {
        use crate::editor::import_assistant::model::ImportPlan;
        use crate::editor::import_assistant::persistence::SerializedImportPlan;

        let make_valid = |python_diverged: bool| {
            ScriptPlanStatus::Embedded(EmbeddedPlanStatus::Valid(LoadedImportPlan {
                serialized: SerializedImportPlan {
                    plan: ImportPlan::new(),
                    columns: BTreeMap::new(),
                },
                python_diverged,
            }))
        };

        for diverged in [false, true] {
            let state = reopen_button_state(&make_valid(diverged));
            assert_eq!(
                state,
                ReopenButtonState {
                    sensitive: true,
                    icon_name: "edit-copy-symbolic",
                    warning_class: false,
                    tooltip: "Repartir de ce modèle dans l'assistant",
                }
            );
        }

        let none_state = reopen_button_state(&ScriptPlanStatus::Embedded(EmbeddedPlanStatus::None));
        assert_eq!(
            none_state,
            ReopenButtonState {
                sensitive: false,
                icon_name: "edit-copy-symbolic",
                warning_class: false,
                tooltip: "Ce script n'a pas été généré par l'assistant",
            }
        );

        let incompat_state = reopen_button_state(&ScriptPlanStatus::Embedded(
            EmbeddedPlanStatus::Incompatible(String::from("bad json")),
        ));
        assert_eq!(
            incompat_state,
            ReopenButtonState {
                sensitive: false,
                icon_name: "dialog-warning-symbolic",
                warning_class: true,
                tooltip: "Le modèle embarqué n'est pas compatible avec cette version de Collomatique",
            }
        );

        let read_err_state = reopen_button_state(&ScriptPlanStatus::ReadError);
        assert_eq!(
            read_err_state,
            ReopenButtonState {
                sensitive: false,
                icon_name: "dialog-warning-symbolic",
                warning_class: true,
                tooltip: "Impossible de lire ce script",
            }
        );
    }

    #[test]
    fn inspect_embedded_plan_handles_read_errors_and_script_variants() {
        use crate::editor::import_assistant::model::ImportPlan;

        assert_eq!(
            inspect_embedded_plan(Err(String::from("I/O error"))),
            ScriptPlanStatus::ReadError
        );

        assert_eq!(
            inspect_embedded_plan(Ok(String::from("print('hello')\n"))),
            ScriptPlanStatus::Embedded(EmbeddedPlanStatus::None)
        );

        let valid_script =
            persistence::append_embedded_plan("print('ok')\n", &ImportPlan::new(), BTreeMap::new())
                .unwrap();
        assert!(matches!(
            inspect_embedded_plan(Ok(valid_script)),
            ScriptPlanStatus::Embedded(EmbeddedPlanStatus::Valid(_))
        ));

        let malformed = format!("print('ok')\n{}\n# broken\n", persistence::PLAN_BLOCK_START);
        assert!(matches!(
            inspect_embedded_plan(Ok(malformed)),
            ScriptPlanStatus::Embedded(EmbeddedPlanStatus::Incompatible(_))
        ));
    }
}
