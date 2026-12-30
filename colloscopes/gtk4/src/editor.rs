use adw::prelude::BreakpointBinExt;
use collomatique_state::traits::Manager;
use gtk::gio::prelude::ListModelExt;
use gtk::glib::value::ToValue;
use gtk::prelude::{
    BoxExt, ButtonExt, GtkWindowExt, ListBoxRowExt, ObjectExt, OrientableExt, ToggleButtonExt,
    WidgetExt,
};
use libadwaita::prelude::Cast;
use relm4::RelmWidgetExt;
use relm4::prelude::ComponentController;
use relm4::{Component, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::path::PathBuf;

use collomatique_state::AppState;
use collomatique_state_colloscopes::Data;

use crate::editor::colloscope::ColloscopeOutput;
use crate::tools;
use crate::widgets::sheet_params::SheetReadParams;

pub const DEFAULT_FILE_STEM: &str = "FichierSansNom";

/// The save target associated with the currently open document.
///
/// This distinguishes three situations that must drive display and save
/// behavior differently:
/// - [FileName::OkFile]: a clean file we can overwrite silently.
/// - [FileName::CaveatFile]: a file that was loaded with caveats (most
///   likely produced by a different version of Collomatique). We keep its
///   full path but must not overwrite it silently — "Enregistrer" behaves
///   like "Enregistrer sous".
/// - [FileName::NewFile]: a brand-new document that was never saved.
#[derive(Debug)]
pub enum FileName {
    OkFile(PathBuf),
    CaveatFile(PathBuf, BTreeSet<collomatique_storage::Caveat>),
    NewFile,
}

impl FileName {
    /// The path backing this document, if any.
    ///
    /// Returns `Some` for both [FileName::OkFile] and [FileName::CaveatFile],
    /// and `None` for [FileName::NewFile].
    pub fn path(&self) -> Option<&PathBuf> {
        match self {
            FileName::OkFile(path) | FileName::CaveatFile(path, _) => Some(path),
            FileName::NewFile => None,
        }
    }
}

mod error_dialog;

mod advanced_tools;
mod balancing;
mod build_model;
pub(crate) mod canvas_zoom;
mod check_script;
mod colloscope;
mod colloscope_group_lists;
mod colloscope_students;
mod diagnostics;
mod duplicate_period_dialog;
mod entity_dialogs;
mod export;
mod export_panel;
mod general_planning;
mod import_assistant;
mod import_panel;
mod incompat_exceptions;
mod incompats;
mod ir_solver;
mod onboarding_guide;
mod pairings;
mod python_repl;
mod run_python_script;
mod settings;
mod slot_pairings;
mod slots;
mod subjects;
mod teachers;
mod verification;
mod week_patterns;

mod warning_compact_ids;
mod warning_op;
mod warning_repl_replace;
mod warning_save_ids;

/// Which flow an imported tabular file is headed into once loaded from disk.
#[derive(Debug)]
pub enum ImportTarget {
    Assistant {
        initial_plan: Option<Box<import_assistant::persistence::LoadedImportPlan>>,
    },
    ExistingScript,
}

/// Origin of an existing import script being executed, so its usage can be
/// recorded once the user confirms execution in `check_script_dialog`.
#[derive(Clone, Debug)]
enum PendingImportScriptSource {
    Managed(collomatique_settings::import_scripts::ScriptId),
    External(PathBuf),
}

/// Existing import script waiting for tabular file selection and read
/// parameters before `check_script_dialog` is presented.
#[derive(Clone, Debug)]
struct PendingImportScript {
    source: PendingImportScriptSource,
    path: PathBuf,
    text: String,
}

#[derive(Debug)]
pub enum EditorInput {
    SelectPanel(PanelNumbers),
    SetShowAdvancedPanels(bool),
    ToggleOnboardingGuide(bool),
    DismissOnboardingGuide,
    NavigateFromGuide(PanelNumbers),
    GenerateGroupListsFromGuide,
    ZoomInActivePanel,
    ZoomOutActivePanel,
    ZoomResetActivePanel,
    NewFile {
        file_name: FileName,
        data: collomatique_state_colloscopes::Data,
    },
    SaveCurrentFileAs(PathBuf),
    SaveCheckedFileAs(PathBuf, collomatique_state_colloscopes::InnerData),
    CompactAndSave,
    CancelSaveCompaction,
    CompactIdsClicked,
    CompactIds,
    SaveAsClicked,
    SaveClicked,
    UndoClicked,
    RedoClicked,
    UpdateOp(collomatique_ops::UpdateOp, PanelNumbers),
    DirectEdit(entity_dialogs::DirectEditRequest, PanelNumbers),
    OpenGroupListsAssociations,
    OpenImportPanel,
    OpenGeneralPlanning,
    OpenSubjects,
    OpenTeachers,
    OpenSlots,
    OpenIncompatibilities,
    OpenIncompatExceptions,
    OpenBalancing,
    OpenStudentSettings,
    VerificationStatusChanged(verification::VerificationStatus),
    ShowBlamedConstraints,
    /// Install the colloscope a solver window produced. Unlike `UpdateOp`, the outcome is
    /// reported back to that window (through the colloscope panel, which named it with the
    /// id — echoed back verbatim), so a rejected install keeps the window open with an
    /// explanation instead of landing in the generic error dialog.
    InstallSolverColloscope(
        colloscope::SolveId,
        collomatique_state_colloscopes::colloscopes::Colloscope,
    ),
    CommitUpdateOp(collomatique_state::AppState<collomatique_state_colloscopes::Data, EditorDesc>),
    ContinueOp,
    CancelOp,
    RunScriptClicked,
    RunScript {
        path: PathBuf,
        script: String,
        args: Vec<String>,
    },
    RunGeneratedImportScript {
        name: String,
        script: String,
        args: Vec<String>,
    },
    OpenPythonRepl,
    /// The console asks for the document, as it is now.
    ReplDataRequest {
        generation: u64,
    },
    /// The console hands a document back, with the token of the one it read.
    ReplReplaceRequest {
        generation: u64,
        data: collomatique_rpc_colloscopes::InternalDataStream,
        token: Option<u64>,
    },
    ReplReplaceConfirmed,
    ReplReplaceRefused,
    NewStateFromSecondInstance(AppState<Data, EditorDesc>),
    ExportColloscopeAs(PathBuf, collomatique_xlsx::Config),
    ExportMpsClicked,
    /// The MPS export is now writing its file: the advanced-tools panel drives the export, the
    /// editor owns the toasts.
    ExportMpsWriting(PathBuf),
    ExportMpsSuccessful(PathBuf),
    ExportMpsFailed(PathBuf, String),
    CreateNewImportScript,
    ReopenImportScriptInAssistant(Box<import_assistant::persistence::LoadedImportPlan>),
    RunManagedImportScript {
        id: collomatique_settings::import_scripts::ScriptId,
        name: String,
    },
    RunExternalImportScript(PathBuf),
    ChooseExternalImportScript,
    ImportSheetParamsAccepted {
        path: PathBuf,
        params: SheetReadParams,
    },
    CancelImportSheetParams,
    CancelCheckScript,
    ShowToast(String),
    ShowError(String),
    ForwardSaveError(PathBuf, String),
    ForwardPythonLoadingError(PathBuf, String),
    StartOpenSaveDialog,
    EndOpenSaveDialog,
    /// A dialog somewhere below this panel just closed. The panel hosts no
    /// window of its own, so it passes the request up to the application.
    PresentParent,
}

#[derive(Debug)]
pub enum EditorOutput {
    UpdateActions,
    SaveError(PathBuf, String),
    PythonLoadingError(PathBuf, String),
    ImportLoadingError(PathBuf, String),
    ExportError(PathBuf, String),
    StartOpenSaveDialog,
    EndOpenSaveDialog,
    /// A dialog below the editor just closed: the main window should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

#[derive(Debug)]
pub enum EditorCommandOutput {
    FileNotChosen,
    FileChosen(PathBuf),
    SaveSuccessful(PathBuf),
    SaveFailed(PathBuf, String),
    ScriptChosen {
        path: PathBuf,
        args: Vec<String>,
    },
    ScriptNotChosen,
    ScriptLoaded {
        path: PathBuf,
        text: String,
        args: Vec<String>,
    },
    ScriptLoadingFailed(PathBuf, String),
    ExternalImportScriptChosen {
        generation: u64,
        path: PathBuf,
    },
    ExternalImportScriptLoaded {
        generation: u64,
        path: PathBuf,
        text: String,
    },
    ExternalImportScriptLoadingFailed {
        generation: u64,
        path: PathBuf,
        error: String,
    },
    ImportFileChosen {
        generation: u64,
        path: PathBuf,
        target: ImportTarget,
    },
    ImportFileNotChosen {
        generation: u64,
    },
    ImportFileLoaded {
        generation: u64,
        path: PathBuf,
        payload: import_assistant::DocumentPayload,
        target: ImportTarget,
    },
    ImportLoadingFailed {
        generation: u64,
        path: PathBuf,
        error: String,
    },
    ExportXlsxSuccessful(PathBuf),
    ExportXlsxFailed(PathBuf, String),
}

const DEFAULT_TOAST_TIMEOUT: Option<NonZeroU32> = NonZeroU32::new(3);

enum ToastInfo {
    Toast {
        text: String,
        timeout: Option<NonZeroU32>,
    },
    Dismiss,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SidebarSection {
    Colloscope,
    Constraints,
    Tools,
}

impl SidebarSection {
    fn title(&self) -> &'static str {
        match self {
            SidebarSection::Colloscope => "Colloscope",
            SidebarSection::Constraints => "Contraintes",
            SidebarSection::Tools => "Outils",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PanelNumbers {
    Colloscope,
    ColloscopeStudents,
    ColloscopeGroupLists,
    GeneralPlanning,
    Subjects,
    Teachers,
    Slots,
    WeekPatterns,
    Incompats,
    IncompatExceptions,
    Balancing,
    ExtraSettings,
    SlotPairings,
    Pairings,
    Import,
    Export,
    AdvancedTools,
}

pub(crate) type EditorDesc = (Option<PanelNumbers>, String);

impl PanelNumbers {
    /// The panels in sidebar display order: the colloscope views first, then
    /// configuration panels grouped by section (respecting data dependencies
    /// within them), and finally tools.
    fn iter() -> impl Iterator<Item = PanelNumbers> {
        [
            PanelNumbers::Colloscope,
            PanelNumbers::ColloscopeStudents,
            PanelNumbers::ColloscopeGroupLists,
            PanelNumbers::GeneralPlanning,
            PanelNumbers::Subjects,
            PanelNumbers::Teachers,
            PanelNumbers::Slots,
            PanelNumbers::WeekPatterns,
            PanelNumbers::Incompats,
            PanelNumbers::IncompatExceptions,
            PanelNumbers::Balancing,
            PanelNumbers::ExtraSettings,
            PanelNumbers::SlotPairings,
            PanelNumbers::Pairings,
            PanelNumbers::Import,
            PanelNumbers::Export,
            PanelNumbers::AdvancedTools,
        ]
        .into_iter()
    }

    fn from_name(name: &str) -> Option<PanelNumbers> {
        Self::iter().find(|p| p.panel_name() == name)
    }

    fn section(&self) -> SidebarSection {
        match self {
            PanelNumbers::Colloscope
            | PanelNumbers::ColloscopeStudents
            | PanelNumbers::ColloscopeGroupLists
            | PanelNumbers::GeneralPlanning
            | PanelNumbers::Subjects
            | PanelNumbers::Teachers
            | PanelNumbers::Slots
            | PanelNumbers::WeekPatterns => SidebarSection::Colloscope,
            PanelNumbers::Incompats
            | PanelNumbers::IncompatExceptions
            | PanelNumbers::Balancing
            | PanelNumbers::ExtraSettings
            | PanelNumbers::SlotPairings
            | PanelNumbers::Pairings => SidebarSection::Constraints,
            PanelNumbers::Import | PanelNumbers::Export | PanelNumbers::AdvancedTools => {
                SidebarSection::Tools
            }
        }
    }

    fn panel_name(&self) -> &'static str {
        match self {
            PanelNumbers::GeneralPlanning => "general_planning",
            PanelNumbers::WeekPatterns => "week_patterns",
            PanelNumbers::Subjects => "subjects",
            PanelNumbers::Teachers => "teachers",
            PanelNumbers::Slots => "slots",
            PanelNumbers::SlotPairings => "slot_pairings",
            PanelNumbers::Incompats => "incompats",
            PanelNumbers::Pairings => "pairings",
            PanelNumbers::Balancing => "balancing",
            PanelNumbers::ExtraSettings => "extra_settings",
            PanelNumbers::IncompatExceptions => "incompat_exceptions",
            PanelNumbers::Colloscope => "colloscope",
            PanelNumbers::ColloscopeStudents => "colloscope_students",
            PanelNumbers::ColloscopeGroupLists => "colloscope_group_lists",
            PanelNumbers::Import => "import",
            PanelNumbers::Export => "export",
            PanelNumbers::AdvancedTools => "advanced_tools",
        }
    }

    fn panel_title(&self) -> &'static str {
        match self {
            PanelNumbers::GeneralPlanning => "Planning général",
            PanelNumbers::WeekPatterns => "Modèles de périodicité",
            PanelNumbers::Subjects => "Matières",
            PanelNumbers::Teachers => "Colleurs",
            PanelNumbers::Slots => "Créneaux de colle",
            PanelNumbers::SlotPairings => "Appariements de créneaux",
            PanelNumbers::Incompats => "Incompatibilités horaires",
            PanelNumbers::Pairings => "Appariements des matières",
            PanelNumbers::Balancing => "Équilibrage des colles",
            PanelNumbers::ExtraSettings => "Équilibrage par élève",
            PanelNumbers::IncompatExceptions => "Exceptions d'incompatibilités",
            PanelNumbers::Colloscope => "Colloscope",
            PanelNumbers::ColloscopeStudents => "Élèves",
            PanelNumbers::ColloscopeGroupLists => "Groupes de colle",
            PanelNumbers::Import => "Importer",
            PanelNumbers::Export => "Exporter",
            PanelNumbers::AdvancedTools => "Outils avancés",
        }
    }

    fn icon_name(&self) -> &'static str {
        match self {
            PanelNumbers::GeneralPlanning => "x-office-calendar-symbolic",
            PanelNumbers::WeekPatterns => "media-playlist-repeat-symbolic",
            PanelNumbers::Subjects => "accessories-dictionary-symbolic",
            PanelNumbers::Teachers => "avatar-default-symbolic",
            PanelNumbers::Slots => "preferences-system-time-symbolic",
            PanelNumbers::Incompats => "action-unavailable-symbolic",
            PanelNumbers::IncompatExceptions => "emblem-important-symbolic",
            PanelNumbers::Balancing => "media-playlist-shuffle-symbolic",
            PanelNumbers::ExtraSettings => "preferences-system-symbolic",
            PanelNumbers::SlotPairings => "insert-link-symbolic",
            PanelNumbers::Pairings => "view-dual-symbolic",
            PanelNumbers::Colloscope => "x-office-spreadsheet-symbolic",
            PanelNumbers::ColloscopeStudents => "system-users-symbolic",
            PanelNumbers::ColloscopeGroupLists => "view-grid-symbolic",
            PanelNumbers::Import => "document-open-symbolic",
            PanelNumbers::Export => "document-send-symbolic",
            PanelNumbers::AdvancedTools => "applications-engineering-symbolic",
        }
    }

    /// Whether this panel is hidden in simplified view unless it is active or holds non-default data.
    fn is_advanced(&self) -> bool {
        matches!(
            self,
            PanelNumbers::GeneralPlanning
                | PanelNumbers::Subjects
                | PanelNumbers::Teachers
                | PanelNumbers::Slots
                | PanelNumbers::WeekPatterns
                | PanelNumbers::IncompatExceptions
                | PanelNumbers::ExtraSettings
                | PanelNumbers::SlotPairings
                | PanelNumbers::Pairings
                | PanelNumbers::AdvancedTools
        )
    }

    /// Whether this panel currently contains non-default data in the document
    /// (causing it to be shown automatically even in simplified view).
    fn has_non_default_data(
        &self,
        params: &collomatique_state_colloscopes::colloscope_params::Parameters,
    ) -> bool {
        match self {
            PanelNumbers::IncompatExceptions => !params.incompats.overrides.is_empty(),
            PanelNumbers::ExtraSettings => !params.settings.students.is_empty(),
            PanelNumbers::SlotPairings => !params.slot_pairings.slot_pairing_rule_map.is_empty(),
            PanelNumbers::Pairings => !params.pairings.pairing_rule_map.is_empty(),
            _ => false,
        }
    }
}

pub struct EditorPanel {
    file_name: FileName,
    data: AppState<Data, EditorDesc>,
    dirty: bool,
    toast_info: Option<ToastInfo>,
    active_panel: PanelNumbers,
    show_advanced_panels: bool,
    sidebar_rows: BTreeMap<PanelNumbers, gtk::ListBoxRow>,
    sidebar_select_handler: Option<gtk::glib::SignalHandlerId>,
    /// True when `active_panel` was changed programmatically (not by clicking a
    /// sidebar row) and `sidebar_list`'s selection must be updated in `post_view`.
    sync_sidebar_selection: bool,
    state_to_commit:
        Option<collomatique_state::AppState<collomatique_state_colloscopes::Data, EditorDesc>>,
    /// The save the id-compaction dialog is asking about
    ///
    /// Same pattern as [Self::state_to_commit]: the payload of a save
    /// that cannot go through as-is waits here while the user answers.
    save_pending_compaction: Option<(PathBuf, collomatique_state_colloscopes::InnerData)>,
    /// The document the console offered, waiting on the confirmation dialog
    ///
    /// Same pattern again, with the session it belongs to: the console is
    /// blocked on the answer, and it must be told even if it is no longer the
    /// session that asked.
    repl_replace_pending: Option<(u64, collomatique_rpc_colloscopes::InternalDataStream)>,
    /// Monotonic token incremented whenever an import flow starts or resets,
    /// so stale background file reads / spreadsheet parses are discarded.
    import_flow_gen: u64,
    /// Existing import script waiting for tabular file selection + `sheet_params_dialog`.
    pending_import_script: Option<PendingImportScript>,
    /// Origin of the import script currently shown in `check_script_dialog`,
    /// recorded only when the user confirms execution.
    pending_script_usage: Option<PendingImportScriptSource>,

    error_dialog: Controller<error_dialog::Dialog>,
    entity_dialogs: Controller<entity_dialogs::EntityDialogs>,
    verification: Controller<verification::VerificationController>,
    onboarding_guide: Controller<onboarding_guide::OnboardingGuide>,
    onboarding_guide_visible: bool,
    onboarding_guide_relevant: bool,
    onboarding_guide_visible_flag: std::rc::Rc<std::cell::Cell<bool>>,
    suppress_guide_toggle: std::rc::Rc<std::cell::Cell<bool>>,

    general_planning: Controller<general_planning::GeneralPlanning>,
    subjects: Controller<subjects::Subjects>,
    teachers: Controller<teachers::Teachers>,
    week_patterns: Controller<week_patterns::WeekPatterns>,
    slots: Controller<slots::Slots>,
    slot_pairings: Controller<slot_pairings::SlotPairings>,
    incompats: Controller<incompats::Incompats>,
    incompat_exceptions: Controller<incompat_exceptions::IncompatExceptions>,
    pairings: Controller<pairings::Pairings>,
    settings: Controller<settings::Settings>,
    balancing: Controller<balancing::Balancing>,
    colloscope: Controller<colloscope::Colloscope>,
    colloscope_students: Controller<colloscope_students::ColloscopeStudents>,
    colloscope_group_lists: Controller<colloscope_group_lists::ColloscopeGroupLists>,
    import_panel: Controller<import_panel::ImportPanel>,
    export_panel: Controller<export_panel::ExportPanel>,
    advanced_tools: Controller<advanced_tools::AdvancedTools>,
    check_script_dialog: Controller<check_script::Dialog>,
    run_python_script_dialog: Controller<run_python_script::Dialog>,
    python_repl_window: Controller<python_repl::Window>,
    import_assistant_window: Controller<import_assistant::window::Window>,
    sheet_params_dialog: Controller<import_assistant::sheet_params_dialog::Dialog>,
    warning_op_dialog: Controller<warning_op::Dialog>,
    warning_repl_replace_dialog: Controller<warning_repl_replace::Dialog>,
    warning_save_ids_dialog: Controller<warning_save_ids::Dialog>,
    warning_compact_ids_dialog: Controller<warning_compact_ids::Dialog>,
}

impl EditorPanel {
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Whether a "save" is meaningful right now.
    ///
    /// True either because there are unsaved edits (`dirty`) or because there
    /// is no clean overwrite target yet (a new or caveat-loaded file). This
    /// drives the asterisk, the Save button sensitivity and the Save action —
    /// as opposed to [Self::is_dirty], which drives only the close guard.
    pub fn can_save(&self) -> bool {
        self.dirty || !matches!(self.file_name, FileName::OkFile(_))
    }

    pub fn can_undo(&self) -> bool {
        self.data.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.data.can_redo()
    }
}

impl EditorPanel {
    fn generate_subtitle(&self) -> String {
        let default_name = "Fichier sans nom".into();
        let name = match self.file_name.path() {
            Some(path) => match path.file_name() {
                Some(file_name) => file_name.to_string_lossy().to_string(),
                None => default_name,
            },
            None => default_name,
        };
        if self.can_save() {
            String::from("*") + &name
        } else {
            name
        }
    }

    fn generate_tooltip_text(&self) -> String {
        match self.file_name.path() {
            Some(x) => x.to_string_lossy().into(),
            None => "(Fichier non enregistré)".into(),
        }
    }

    /// Tooltip for the "Enregistrer" button.
    ///
    /// Only caveat-loaded files get an explanation: saving them will ask for a
    /// new location rather than overwriting the original in place.
    fn save_button_tooltip(&self) -> Option<String> {
        let FileName::CaveatFile(_, caveats) = &self.file_name else {
            return None;
        };
        let has_newer = caveats.iter().any(|c| {
            matches!(
                c,
                collomatique_storage::Caveat::CreatedWithNewerVersion { .. }
                    | collomatique_storage::Caveat::UnknownEntry { .. }
            )
        });
        let has_legacy = caveats
            .iter()
            .any(|c| matches!(c, collomatique_storage::Caveat::LegacyDataIgnored(_)));
        let msg = match (has_newer, has_legacy) {
            (true, true) => {
                "Ce fichier provient d'une version plus récente et contient d'anciennes données ignorées lors de la migration : « Enregistrer » demandera un nouvel emplacement."
            }
            (true, false) => {
                "Ce fichier utilise un format qui n'est pas entièrement pris en charge (il provient probablement d'une version plus récente) : « Enregistrer » demandera un nouvel emplacement."
            }
            (false, true) => {
                "Ce fichier provient d'un ancien format et certaines données obsolètes ont été ignorées ou fusionnées à l'ouverture : « Enregistrer » demandera un nouvel emplacement."
            }
            (false, false) => {
                "Ce fichier a été ouvert avec des avertissements : « Enregistrer » demandera un nouvel emplacement."
            }
        };
        Some(msg.into())
    }

    fn send_msg_for_interface_update(&self, sender: ComponentSender<Self>) {
        sender.output(EditorOutput::UpdateActions).unwrap();
        let week_pattern_ctx = week_patterns::WeekPatternContext::from_params(
            &self.data.get_data().get_inner_data().params,
        );
        self.general_planning
            .sender()
            .send(general_planning::GeneralPlanningInput::Update(
                self.data.get_data().get_inner_data().params.periods.clone(),
                self.data.get_data().get_inner_data().params.weeks.clone(),
            ))
            .unwrap();
        self.subjects
            .sender()
            .send(subjects::SubjectsInput::Update(
                week_pattern_ctx.clone(),
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .subjects
                    .clone(),
            ))
            .unwrap();
        self.teachers
            .sender()
            .send(teachers::TeachersInput::Update(
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .subjects
                    .clone(),
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .teachers
                    .clone(),
            ))
            .unwrap();
        self.week_patterns
            .sender()
            .send(week_patterns::WeekPatternsInput::Update(
                week_pattern_ctx.clone(),
            ))
            .unwrap();
        self.slots
            .sender()
            .send(slots::SlotsInput::Update(
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .subjects
                    .clone(),
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .teachers
                    .clone(),
                week_pattern_ctx.clone(),
                self.data.get_data().get_inner_data().params.slots.clone(),
            ))
            .unwrap();
        self.slot_pairings
            .sender()
            .send(slot_pairings::SlotPairingsInput::Update(
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .subjects
                    .clone(),
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .teachers
                    .clone(),
                self.data.get_data().get_inner_data().params.slots.clone(),
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .slot_pairings
                    .clone(),
                self.data.get_data().get_inner_data().params.periods.clone(),
            ))
            .unwrap();
        self.incompats
            .sender()
            .send(incompats::IncompatsInput::Update(
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .subjects
                    .clone(),
                week_pattern_ctx.clone(),
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .incompats
                    .clone(),
            ))
            .unwrap();
        self.incompat_exceptions
            .sender()
            .send(incompat_exceptions::IncompatExceptionsInput::Update(
                self.data.get_data().get_inner_data().params.clone(),
            ))
            .unwrap();
        self.pairings
            .sender()
            .send(pairings::PairingsInput::Update(
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .subjects
                    .clone(),
                self.data.get_data().get_inner_data().params.periods.clone(),
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .pairings
                    .clone(),
            ))
            .unwrap();
        self.settings
            .sender()
            .send(settings::SettingsInput::Update(
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .students
                    .clone(),
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .settings
                    .clone(),
            ))
            .unwrap();
        self.balancing
            .sender()
            .send(balancing::BalancingInput::Update(
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .subjects
                    .clone(),
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .balancing
                    .clone(),
                self.data
                    .get_data()
                    .get_inner_data()
                    .params
                    .settings
                    .clone(),
            ))
            .unwrap();
        self.colloscope
            .sender()
            .send(colloscope::ColloscopeInput::Update(
                self.data.get_data().get_inner_data().params.clone(),
                self.data.get_data().get_inner_data().colloscope.clone(),
                self.data.get_data().get_inner_data().display_config.clone(),
            ))
            .unwrap();
        self.colloscope_students
            .sender()
            .send(colloscope_students::ColloscopeStudentsInput::Update(
                self.data.get_data().get_inner_data().params.clone(),
            ))
            .unwrap();
        self.colloscope_group_lists
            .sender()
            .send(colloscope_group_lists::ColloscopeGroupListsInput::Update(
                self.data.get_data().get_inner_data().params.clone(),
                self.data.get_data().get_inner_data().colloscope.clone(),
                self.data.get_data().get_inner_data().display_config.clone(),
            ))
            .unwrap();
        self.export_panel
            .sender()
            .send(export_panel::ExportPanelInput::Update(
                self.data.get_data().get_inner_data().display_config.clone(),
                self.data.get_data().get_inner_data().export_config.clone(),
                self.file_name.path().cloned(),
            ))
            .unwrap();
        self.advanced_tools
            .sender()
            .send(advanced_tools::AdvancedToolsInput::Update(
                advanced_tools::Stats::from_inner_data(self.data.get_data().get_inner_data()),
            ))
            .unwrap();
        self.entity_dialogs
            .sender()
            .send(entity_dialogs::EntityDialogsInput::Update(
                self.data.get_data().get_inner_data().params.clone(),
                week_pattern_ctx,
            ))
            .unwrap();
        self.verification
            .sender()
            .send(verification::VerificationInput::Update(
                Box::new(self.data.get_data().get_inner_data().params.clone()),
                Box::new(self.data.get_data().get_inner_data().colloscope.clone()),
            ))
            .unwrap();
        self.onboarding_guide
            .sender()
            .send(onboarding_guide::OnboardingGuideInput::Update(
                self.data.get_data().get_inner_data().params.clone(),
            ))
            .unwrap();
    }

    fn generate_undo_tooltip(&self) -> String {
        match self.data.get_undo_name() {
            Some((_panel, desc)) => format!("Annuler \"{}\"", desc),
            None => "Rien à annuler".into(),
        }
    }

    fn generate_redo_tooltip(&self) -> String {
        match self.data.get_redo_name() {
            Some((_panel, desc)) => format!("Rétablir \"{}\"", desc),
            None => "Rien à rétablir".into(),
        }
    }

    fn should_show_panel(
        &self,
        panel: PanelNumbers,
        params: &collomatique_state_colloscopes::colloscope_params::Parameters,
    ) -> bool {
        self.show_advanced_panels
            || !panel.is_advanced()
            || panel.has_non_default_data(params)
            || panel == self.active_panel
    }

    fn set_onboarding_guide_visible(&mut self, visible: bool) {
        self.onboarding_guide_visible = visible;
        self.onboarding_guide_visible_flag.set(visible);
        self.onboarding_guide
            .emit(onboarding_guide::OnboardingGuideInput::SetVisible(visible));
    }

    fn sync_guide_toggle(&self, guide_toggle: &gtk::ToggleButton) {
        if guide_toggle.is_active() != self.onboarding_guide_visible {
            self.suppress_guide_toggle.set(true);
            guide_toggle.set_active(self.onboarding_guide_visible);
            self.suppress_guide_toggle.set(false);
        }
        let has_accent = guide_toggle.has_css_class("suggested-action");
        if self.onboarding_guide_relevant && !has_accent {
            guide_toggle.add_css_class("suggested-action");
        } else if !self.onboarding_guide_relevant && has_accent {
            guide_toggle.remove_css_class("suggested-action");
        }
    }

    fn set_active_panel(&mut self, panel: PanelNumbers, programmatic: bool) {
        self.set_onboarding_guide_visible(false);
        let changed = self.active_panel != panel;
        self.active_panel = panel;
        if programmatic {
            self.sync_sidebar_selection = true;
        }
        if changed && panel == PanelNumbers::Import {
            self.import_panel
                .emit(import_panel::ImportPanelInput::Refresh);
        }
    }

    fn sync_sidebar(&self, sidebar_list: &gtk::ListBox) {
        if let Some(handler) = &self.sidebar_select_handler {
            sidebar_list.block_signal(handler);
        }

        if self.sync_sidebar_selection
            && let Some(target_row) = self.sidebar_rows.get(&self.active_panel)
        {
            if !target_row.is_visible() {
                target_row.set_visible(true);
            }
            let already_selected = sidebar_list
                .selected_row()
                .is_some_and(|r| r == *target_row);
            if !already_selected {
                sidebar_list.select_row(Some(target_row));
            }
        }

        let params = &self.data.get_data().get_inner_data().params;
        for (&panel, row) in &self.sidebar_rows {
            let visible = self.should_show_panel(panel, params);
            if row.is_visible() != visible {
                row.set_visible(visible);
            }
            let tooltip = if !self.show_advanced_panels
                && panel.is_advanced()
                && panel.has_non_default_data(params)
            {
                Some("Panneau avancé affiché car des données sont configurées dans ce fichier")
            } else {
                None
            };
            row.set_tooltip_text(tooltip);
        }

        if let Some(handler) = &self.sidebar_select_handler {
            sidebar_list.unblock_signal(handler);
        }
    }
}

#[relm4::component(pub)]
impl Component for EditorPanel {
    type Input = EditorInput;
    type Output = EditorOutput;
    type Init = super::recent_menu::RecentMenu;
    type CommandOutput = EditorCommandOutput;

    view! {
        #[root]
        breakpoint_bin = adw::BreakpointBin {
            set_hexpand: true,
            set_vexpand: true,
            set_size_request: (360, 200),

            #[wrap(Some)]
            #[name(split_view)]
            set_child = &adw::OverlaySplitView {
                set_hexpand: true,
                set_vexpand: true,
                set_min_sidebar_width: 240.0,
                set_max_sidebar_width: 260.0,
                set_sidebar_width_fraction: 0.2,
                set_show_sidebar: true,
                set_enable_hide_gesture: true,
                set_enable_show_gesture: true,

                #[wrap(Some)]
                set_sidebar = &adw::ToolbarView {
                    #[name(sidebar_header)]
                    add_top_bar = &adw::HeaderBar {
                        set_show_end_title_buttons: false,
                        #[wrap(Some)]
                        set_title_widget = &adw::WindowTitle {
                            set_title: "Collomatique",
                        },
                    },
                    #[wrap(Some)]
                    set_content = &gtk::ScrolledWindow {
                        set_vexpand: true,
                        set_hexpand: true,
                        set_hscrollbar_policy: gtk::PolicyType::Never,
                        set_vscrollbar_policy: gtk::PolicyType::Automatic,
                        #[name(sidebar_list)]
                        gtk::ListBox {
                            add_css_class: "navigation-sidebar",
                            set_selection_mode: gtk::SelectionMode::Single,
                            set_margin_top: 4,
                            set_margin_bottom: 8,
                            connect_row_activated[split_view, sender] => move |_, _| {
                                sender.input(EditorInput::DismissOnboardingGuide);
                                if split_view.is_collapsed() {
                                    split_view.set_show_sidebar(false);
                                }
                            },
                        },
                    },
                    add_bottom_bar = &gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        gtk::Separator {
                            set_orientation: gtk::Orientation::Horizontal,
                        },
                        #[name(guide_toggle)]
                        gtk::ToggleButton {
                            set_hexpand: true,
                            set_margin_top: 8,
                            set_margin_bottom: 2,
                            set_margin_start: 12,
                            set_margin_end: 12,
                            set_tooltip_text: Some("Afficher ou masquer le guide de démarrage"),
                            adw::ButtonContent {
                                set_icon_name: "help-about-symbolic",
                                set_label: "Guide de démarrage",
                            },
                        },
                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,
                            set_margin_top: 6,
                            set_margin_bottom: 8,
                            set_margin_start: 14,
                            set_margin_end: 14,
                            set_valign: gtk::Align::Center,
                            set_tooltip_text: Some(
                                "Afficher tous les panneaux avancés dans la barre latérale",
                            ),
                            gtk::Label {
                                set_label: "Options avancées",
                                set_halign: gtk::Align::Start,
                                set_hexpand: true,
                                set_use_markup: false,
                            },
                            gtk::Switch {
                                set_valign: gtk::Align::Center,
                                set_active: false,
                                connect_state_set[sender] => move |_, state| {
                                    sender.input(EditorInput::SetShowAdvancedPanels(state));
                                    gtk::glib::Propagation::Proceed
                                },
                            },
                        },
                    },
                },

                #[wrap(Some)]
                set_content = &adw::ToolbarView {
                    #[name(content_header)]
                    add_top_bar = &adw::HeaderBar {
                        set_show_start_title_buttons: false,
                        #[wrap(Some)]
                        set_title_widget = &adw::WindowTitle {
                            #[watch]
                            set_title: model.active_panel.panel_title(),
                            #[watch]
                            set_subtitle: &model.generate_subtitle(),
                            #[watch]
                            set_tooltip_text: Some(&model.generate_tooltip_text()),
                        },
                        #[name(sidebar_toggle)]
                        pack_start = &gtk::ToggleButton {
                            set_icon_name: "sidebar-show-symbolic",
                            set_tooltip_text: Some("Afficher ou masquer la barre latérale (F9)"),
                            set_active: true,
                        },
                        pack_start = &gtk::Box {
                            add_css_class: "linked",
                            gtk::Button {
                                set_icon_name: "edit-undo-symbolic",
                                #[watch]
                                set_sensitive: model.can_undo(),
                                #[watch]
                                set_tooltip_text: Some(&model.generate_undo_tooltip()),
                                connect_clicked => EditorInput::UndoClicked,
                            },
                            gtk::Button {
                                set_icon_name: "edit-redo-symbolic",
                                #[watch]
                                set_sensitive: model.can_redo(),
                                #[watch]
                                set_tooltip_text: Some(&model.generate_redo_tooltip()),
                                connect_clicked => EditorInput::RedoClicked,
                            },
                        },
                        #[name(menu_button)]
                        pack_end = &gtk::MenuButton {
                            set_icon_name: "open-menu-symbolic",
                            set_tooltip_text: Some("Menu principal"),
                            set_menu_model: Some(&main_menu),
                        },
                        pack_end = &gtk::Box {
                            add_css_class: "linked",
                            gtk::Button::with_label("Enregistrer") {
                                #[watch]
                                set_sensitive: model.can_save(),
                                #[watch]
                                set_tooltip_text: model.save_button_tooltip().as_deref(),
                                connect_clicked => EditorInput::SaveClicked,
                            },
                            gtk::Button {
                                set_icon_name: "document-save-as-symbolic",
                                set_tooltip_text: Some("Enregistrer sous"),
                                connect_clicked => EditorInput::SaveAsClicked,
                            },
                        },
                        pack_end = &gtk::Image {
                            set_icon_name: Some("dialog-warning-symbolic"),
                            set_tooltip: &super::in_dev_tooltip(),
                            set_visible: super::in_dev_shown(),
                        },
                    },
                    #[wrap(Some)]
                    #[name(toast_overlay)]
                    set_content = &adw::ToastOverlay {
                        gtk::Overlay {
                            set_hexpand: true,
                            set_vexpand: true,

                            #[name(main_stack)]
                            gtk::Stack {
                                set_hexpand: true,
                                set_transition_type: gtk::StackTransitionType::SlideUpDown,
                            },

                            add_overlay = model.onboarding_guide.widget(),
                        },
                    },
                },
            },
        }
    }

    menu! {
        main_menu: {
            section! {
                "Annuler" => super::UndoAction,
                "Rétablir" => super::RedoAction,
            },
            section! {
                "Enregistrer" => super::SaveAction,
                "Enregistrer sous" => super::SaveAsAction,
            },
            section! {
                "Fermer" => super::CloseAction,
            },
            section! {
                "À propos" => super::AboutAction
            }
        }
    }

    fn init(
        recent_menu: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let general_planning = general_planning::GeneralPlanning::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                general_planning::GeneralPlanningOutput::UpdateOp(op) => EditorInput::UpdateOp(
                    collomatique_ops::UpdateOp::GeneralPlanning(op),
                    PanelNumbers::GeneralPlanning,
                ),
                general_planning::GeneralPlanningOutput::PresentParent => {
                    EditorInput::PresentParent
                }
            });

        let subjects = subjects::Subjects::builder().launch(()).forward(
            sender.input_sender(),
            |msg| match msg {
                subjects::SubjectsOutput::UpdateOp(op) => EditorInput::UpdateOp(
                    collomatique_ops::UpdateOp::Subjects(op),
                    PanelNumbers::Subjects,
                ),
                subjects::SubjectsOutput::WeekPatternOp(op) => EditorInput::UpdateOp(
                    collomatique_ops::UpdateOp::WeekPatterns(op),
                    PanelNumbers::WeekPatterns,
                ),
                subjects::SubjectsOutput::PresentParent => EditorInput::PresentParent,
            },
        );

        let teachers = teachers::Teachers::builder().launch(()).forward(
            sender.input_sender(),
            |msg| match msg {
                teachers::TeachersOutput::UpdateOp(op) => EditorInput::UpdateOp(
                    collomatique_ops::UpdateOp::Teachers(op),
                    PanelNumbers::Teachers,
                ),
                teachers::TeachersOutput::PresentParent => EditorInput::PresentParent,
            },
        );

        let week_patterns = week_patterns::WeekPatterns::builder().launch(()).forward(
            sender.input_sender(),
            |msg| match msg {
                week_patterns::WeekPatternsOutput::UpdateOp(op) => EditorInput::UpdateOp(
                    collomatique_ops::UpdateOp::WeekPatterns(op),
                    PanelNumbers::WeekPatterns,
                ),
                week_patterns::WeekPatternsOutput::PresentParent => EditorInput::PresentParent,
            },
        );

        let slots = slots::Slots::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                slots::SlotsOutput::UpdateOp(op) => EditorInput::UpdateOp(
                    collomatique_ops::UpdateOp::Slots(op),
                    PanelNumbers::Slots,
                ),
                slots::SlotsOutput::WeekPatternOp(op) => EditorInput::UpdateOp(
                    collomatique_ops::UpdateOp::WeekPatterns(op),
                    PanelNumbers::WeekPatterns,
                ),
                slots::SlotsOutput::PresentParent => EditorInput::PresentParent,
            });

        let slot_pairings = slot_pairings::SlotPairings::builder().launch(()).forward(
            sender.input_sender(),
            |msg| match msg {
                slot_pairings::SlotPairingsOutput::UpdateOp(op) => EditorInput::UpdateOp(
                    collomatique_ops::UpdateOp::SlotPairings(op),
                    PanelNumbers::SlotPairings,
                ),
                slot_pairings::SlotPairingsOutput::PresentParent => EditorInput::PresentParent,
            },
        );

        let incompats =
            incompats::Incompats::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    incompats::IncompatsOutput::UpdateOp(op) => EditorInput::UpdateOp(
                        collomatique_ops::UpdateOp::Incompatibilities(op),
                        PanelNumbers::Incompats,
                    ),
                    incompats::IncompatsOutput::WeekPatternOp(op) => EditorInput::UpdateOp(
                        collomatique_ops::UpdateOp::WeekPatterns(op),
                        PanelNumbers::WeekPatterns,
                    ),
                    incompats::IncompatsOutput::OpenExceptions => {
                        EditorInput::OpenIncompatExceptions
                    }
                    incompats::IncompatsOutput::PresentParent => EditorInput::PresentParent,
                });

        let incompat_exceptions = incompat_exceptions::IncompatExceptions::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                incompat_exceptions::IncompatExceptionsOutput::UpdateOp(op) => {
                    EditorInput::UpdateOp(op, PanelNumbers::IncompatExceptions)
                }
                incompat_exceptions::IncompatExceptionsOutput::DirectEdit(req) => {
                    EditorInput::DirectEdit(req, PanelNumbers::IncompatExceptions)
                }
                incompat_exceptions::IncompatExceptionsOutput::OpenImportPanel => {
                    EditorInput::OpenImportPanel
                }
                incompat_exceptions::IncompatExceptionsOutput::OpenGeneralPlanning => {
                    EditorInput::OpenGeneralPlanning
                }
                incompat_exceptions::IncompatExceptionsOutput::OpenIncompatibilities => {
                    EditorInput::OpenIncompatibilities
                }
                incompat_exceptions::IncompatExceptionsOutput::PresentParent => {
                    EditorInput::PresentParent
                }
            });

        let pairings = pairings::Pairings::builder().launch(()).forward(
            sender.input_sender(),
            |msg| match msg {
                pairings::PairingsOutput::UpdateOp(op) => EditorInput::UpdateOp(
                    collomatique_ops::UpdateOp::Pairings(op),
                    PanelNumbers::Pairings,
                ),
                pairings::PairingsOutput::PresentParent => EditorInput::PresentParent,
            },
        );

        let settings = settings::Settings::builder().launch(()).forward(
            sender.input_sender(),
            |msg| match msg {
                settings::SettingsOutput::UpdateOp(op) => EditorInput::UpdateOp(
                    collomatique_ops::UpdateOp::Settings(op),
                    PanelNumbers::ExtraSettings,
                ),
                settings::SettingsOutput::OpenBalancing => EditorInput::OpenBalancing,
                settings::SettingsOutput::PresentParent => EditorInput::PresentParent,
            },
        );

        let balancing =
            balancing::Balancing::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    balancing::BalancingOutput::UpdateOp(op) => EditorInput::UpdateOp(
                        collomatique_ops::UpdateOp::Balancing(op),
                        PanelNumbers::Balancing,
                    ),
                    balancing::BalancingOutput::UpdateSettingsOp(op) => EditorInput::UpdateOp(
                        collomatique_ops::UpdateOp::Settings(op),
                        PanelNumbers::Balancing,
                    ),
                    balancing::BalancingOutput::OpenStudentSettings => {
                        EditorInput::OpenStudentSettings
                    }
                    balancing::BalancingOutput::PresentParent => EditorInput::PresentParent,
                });

        let colloscope =
            colloscope::Colloscope::builder()
                .launch(())
                .forward(sender.input_sender(), |op| match op {
                    ColloscopeOutput::UpdateOp(op) => {
                        EditorInput::UpdateOp(op, PanelNumbers::Colloscope)
                    }
                    ColloscopeOutput::DirectEdit(req) => {
                        EditorInput::DirectEdit(req, PanelNumbers::Colloscope)
                    }
                    ColloscopeOutput::OpenGroupListsAssociations => {
                        EditorInput::OpenGroupListsAssociations
                    }
                    ColloscopeOutput::OpenGeneralPlanning => EditorInput::OpenGeneralPlanning,
                    ColloscopeOutput::OpenSubjects => EditorInput::OpenSubjects,
                    ColloscopeOutput::OpenTeachers => EditorInput::OpenTeachers,
                    ColloscopeOutput::OpenSlots => EditorInput::OpenSlots,
                    ColloscopeOutput::NewColloscope(id, colloscope) => {
                        EditorInput::InstallSolverColloscope(id, colloscope)
                    }
                    ColloscopeOutput::ShowBlamedConstraints => EditorInput::ShowBlamedConstraints,
                    ColloscopeOutput::PresentParent => EditorInput::PresentParent,
                });

        let colloscope_students = colloscope_students::ColloscopeStudents::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                colloscope_students::ColloscopeStudentsOutput::UpdateOp(op) => {
                    EditorInput::UpdateOp(op, PanelNumbers::ColloscopeStudents)
                }
                colloscope_students::ColloscopeStudentsOutput::DirectEdit(req) => {
                    EditorInput::DirectEdit(req, PanelNumbers::ColloscopeStudents)
                }
                colloscope_students::ColloscopeStudentsOutput::OpenImportPanel => {
                    EditorInput::OpenImportPanel
                }
                colloscope_students::ColloscopeStudentsOutput::OpenSubjects => {
                    EditorInput::OpenSubjects
                }
                colloscope_students::ColloscopeStudentsOutput::OpenGeneralPlanning => {
                    EditorInput::OpenGeneralPlanning
                }
                colloscope_students::ColloscopeStudentsOutput::PresentParent => {
                    EditorInput::PresentParent
                }
            });

        let colloscope_group_lists = colloscope_group_lists::ColloscopeGroupLists::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                colloscope_group_lists::ColloscopeGroupListsOutput::UpdateOp(op) => {
                    EditorInput::UpdateOp(op, PanelNumbers::ColloscopeGroupLists)
                }
                colloscope_group_lists::ColloscopeGroupListsOutput::DirectEdit(req) => {
                    EditorInput::DirectEdit(req, PanelNumbers::ColloscopeGroupLists)
                }
                colloscope_group_lists::ColloscopeGroupListsOutput::OpenImportPanel => {
                    EditorInput::OpenImportPanel
                }
                colloscope_group_lists::ColloscopeGroupListsOutput::OpenSubjects => {
                    EditorInput::OpenSubjects
                }
                colloscope_group_lists::ColloscopeGroupListsOutput::OpenGeneralPlanning => {
                    EditorInput::OpenGeneralPlanning
                }
                colloscope_group_lists::ColloscopeGroupListsOutput::ShowBlamedConstraints => {
                    EditorInput::ShowBlamedConstraints
                }
                colloscope_group_lists::ColloscopeGroupListsOutput::PresentParent => {
                    EditorInput::PresentParent
                }
            });

        let import_panel =
            import_panel::ImportPanel::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    import_panel::ImportPanelOutput::CreateNewScript => {
                        EditorInput::CreateNewImportScript
                    }
                    import_panel::ImportPanelOutput::ReopenInAssistant(plan) => {
                        EditorInput::ReopenImportScriptInAssistant(plan)
                    }
                    import_panel::ImportPanelOutput::RunManagedScript { id, name } => {
                        EditorInput::RunManagedImportScript { id, name }
                    }
                    import_panel::ImportPanelOutput::RunExternalScript(path) => {
                        EditorInput::RunExternalImportScript(path)
                    }
                    import_panel::ImportPanelOutput::ChooseExternalScript => {
                        EditorInput::ChooseExternalImportScript
                    }
                    import_panel::ImportPanelOutput::ShowToast(text) => {
                        EditorInput::ShowToast(text)
                    }
                    import_panel::ImportPanelOutput::ShowError(msg) => EditorInput::ShowError(msg),
                    import_panel::ImportPanelOutput::SaveError(path, err) => {
                        EditorInput::ForwardSaveError(path, err)
                    }
                    import_panel::ImportPanelOutput::PythonLoadingError(path, err) => {
                        EditorInput::ForwardPythonLoadingError(path, err)
                    }
                    import_panel::ImportPanelOutput::StartOpenSaveDialog => {
                        EditorInput::StartOpenSaveDialog
                    }
                    import_panel::ImportPanelOutput::EndOpenSaveDialog => {
                        EditorInput::EndOpenSaveDialog
                    }
                    import_panel::ImportPanelOutput::PresentParent => EditorInput::PresentParent,
                });

        let export_panel =
            export_panel::ExportPanel::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    export_panel::ExportPanelOutput::ExportColloscopeAs(path, config) => {
                        EditorInput::ExportColloscopeAs(path, config)
                    }
                    export_panel::ExportPanelOutput::UpdateExportConfig(update_op) => {
                        EditorInput::UpdateOp(
                            collomatique_ops::UpdateOp::ExportConfig(update_op),
                            PanelNumbers::Export,
                        )
                    }
                    export_panel::ExportPanelOutput::PresentParent => EditorInput::PresentParent,
                });

        let advanced_tools = advanced_tools::AdvancedTools::builder().launch(()).forward(
            sender.input_sender(),
            |msg| match msg {
                advanced_tools::AdvancedToolsOutput::RunPythonScriptClicked => {
                    EditorInput::RunScriptClicked
                }
                advanced_tools::AdvancedToolsOutput::OpenPythonConsoleClicked => {
                    EditorInput::OpenPythonRepl
                }
                advanced_tools::AdvancedToolsOutput::ExportMpsClicked => {
                    EditorInput::ExportMpsClicked
                }
                advanced_tools::AdvancedToolsOutput::MpsExportWriting(path) => {
                    EditorInput::ExportMpsWriting(path)
                }
                advanced_tools::AdvancedToolsOutput::MpsExportSuccessful(path) => {
                    EditorInput::ExportMpsSuccessful(path)
                }
                advanced_tools::AdvancedToolsOutput::MpsExportFailed(path, error) => {
                    EditorInput::ExportMpsFailed(path, error)
                }
                advanced_tools::AdvancedToolsOutput::CompactIdsClicked => {
                    EditorInput::CompactIdsClicked
                }
                // The seed is minted here, at click time: the op carries it so
                // that replaying it gives the same fake names back.
                advanced_tools::AdvancedToolsOutput::AnonymizeNamesClicked => {
                    EditorInput::UpdateOp(
                        collomatique_ops::UpdateOp::Anonymize(
                            collomatique_ops::AnonymizeUpdateOp::AnonymizeNames {
                                seed: rand::random(),
                            },
                        ),
                        PanelNumbers::AdvancedTools,
                    )
                }
                advanced_tools::AdvancedToolsOutput::PresentParent => EditorInput::PresentParent,
            },
        );

        let check_script_dialog = check_script::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                check_script::DialogOutput::Run { path, text, args } => EditorInput::RunScript {
                    path,
                    script: text,
                    args,
                },
                check_script::DialogOutput::Cancel => EditorInput::CancelCheckScript,
                check_script::DialogOutput::PresentParent => EditorInput::PresentParent,
            });

        let run_python_script_dialog = run_python_script::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                run_python_script::DialogOutput::NewData(new_data) => {
                    EditorInput::NewStateFromSecondInstance(new_data)
                }
                run_python_script::DialogOutput::PresentParent => EditorInput::PresentParent,
            });

        let python_repl_window = python_repl::Window::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                python_repl::WindowOutput::DataRequest { generation } => {
                    EditorInput::ReplDataRequest { generation }
                }
                python_repl::WindowOutput::ReplaceRequest {
                    generation,
                    data,
                    token,
                } => EditorInput::ReplReplaceRequest {
                    generation,
                    data,
                    token,
                },
                python_repl::WindowOutput::PresentParent => EditorInput::PresentParent,
            });

        let import_assistant_window = import_assistant::window::Window::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                import_assistant::window::WindowOutput::PresentParent => EditorInput::PresentParent,
                import_assistant::window::WindowOutput::RunGeneratedScript {
                    name,
                    script,
                    args,
                } => EditorInput::RunGeneratedImportScript { name, script, args },
            });

        let sheet_params_dialog = import_assistant::sheet_params_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                import_assistant::sheet_params_dialog::DialogOutput::Finished { path, params } => {
                    EditorInput::ImportSheetParamsAccepted { path, params }
                }
                import_assistant::sheet_params_dialog::DialogOutput::Cancel => {
                    EditorInput::CancelImportSheetParams
                }
                import_assistant::sheet_params_dialog::DialogOutput::PresentParent => {
                    EditorInput::PresentParent
                }
            });

        let error_dialog = error_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                error_dialog::DialogOutput::PresentParent => EditorInput::PresentParent,
            });

        let entity_dialogs = entity_dialogs::EntityDialogs::builder()
            .launch(root.clone().upcast::<gtk::Widget>())
            .forward(sender.input_sender(), |msg| match msg {
                entity_dialogs::EntityDialogsOutput::UpdateOp(op, panel) => {
                    EditorInput::UpdateOp(op, panel)
                }
                entity_dialogs::EntityDialogsOutput::OpenGroupListsAssociations => {
                    EditorInput::OpenGroupListsAssociations
                }
                entity_dialogs::EntityDialogsOutput::PresentParent => EditorInput::PresentParent,
            });

        let verification = verification::VerificationController::builder()
            .launch(root.clone().upcast::<gtk::Widget>())
            .forward(sender.input_sender(), |msg| match msg {
                verification::VerificationOutput::StatusChanged(status) => {
                    EditorInput::VerificationStatusChanged(status)
                }
                verification::VerificationOutput::PresentParent => EditorInput::PresentParent,
            });

        let warning_op_dialog = warning_op::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                warning_op::DialogOutput::Continue => EditorInput::ContinueOp,
                warning_op::DialogOutput::Cancel => EditorInput::CancelOp,
                warning_op::DialogOutput::PresentParent => EditorInput::PresentParent,
            });

        let warning_repl_replace_dialog = warning_repl_replace::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                warning_repl_replace::DialogOutput::Replace => EditorInput::ReplReplaceConfirmed,
                warning_repl_replace::DialogOutput::Cancel => EditorInput::ReplReplaceRefused,
                warning_repl_replace::DialogOutput::PresentParent => EditorInput::PresentParent,
            });

        let warning_save_ids_dialog = warning_save_ids::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                warning_save_ids::DialogOutput::Compact => EditorInput::CompactAndSave,
                warning_save_ids::DialogOutput::Cancel => EditorInput::CancelSaveCompaction,
                warning_save_ids::DialogOutput::PresentParent => EditorInput::PresentParent,
            });

        let warning_compact_ids_dialog = warning_compact_ids::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                warning_compact_ids::DialogOutput::Compact => EditorInput::CompactIds,
                warning_compact_ids::DialogOutput::PresentParent => EditorInput::PresentParent,
            });

        let onboarding_guide = onboarding_guide::OnboardingGuide::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                onboarding_guide::OnboardingGuideOutput::DirectEdit(req, panel) => {
                    EditorInput::DirectEdit(req, panel)
                }
                onboarding_guide::OnboardingGuideOutput::GenerateGroupLists => {
                    EditorInput::GenerateGroupListsFromGuide
                }
                onboarding_guide::OnboardingGuideOutput::NavigatePanel(panel) => {
                    EditorInput::NavigateFromGuide(panel)
                }
                onboarding_guide::OnboardingGuideOutput::OpenGroupListsAssociations => {
                    EditorInput::OpenGroupListsAssociations
                }
                onboarding_guide::OnboardingGuideOutput::Dismiss => {
                    EditorInput::DismissOnboardingGuide
                }
            });

        let onboarding_guide_visible_flag = std::rc::Rc::new(std::cell::Cell::new(false));
        let suppress_guide_toggle = std::rc::Rc::new(std::cell::Cell::new(false));

        let initial_data = AppState::new(Data::new());
        let onboarding_guide_relevant = !onboarding_guide::OnboardingStatus::from_params(
            &initial_data.get_data().get_inner_data().params,
        )
        .all_ready();

        let mut model = EditorPanel {
            file_name: FileName::NewFile,
            data: initial_data,
            dirty: false,
            toast_info: None,
            active_panel: PanelNumbers::Colloscope,
            show_advanced_panels: false,
            sidebar_rows: BTreeMap::new(),
            sidebar_select_handler: None,
            sync_sidebar_selection: true,
            state_to_commit: None,
            save_pending_compaction: None,
            repl_replace_pending: None,
            import_flow_gen: 0,
            pending_import_script: None,
            pending_script_usage: None,
            error_dialog,
            entity_dialogs,
            verification,
            onboarding_guide,
            onboarding_guide_visible: false,
            onboarding_guide_relevant,
            onboarding_guide_visible_flag: std::rc::Rc::clone(&onboarding_guide_visible_flag),
            suppress_guide_toggle: std::rc::Rc::clone(&suppress_guide_toggle),
            general_planning,
            subjects,
            teachers,
            week_patterns,
            slots,
            slot_pairings,
            incompats,
            incompat_exceptions,
            pairings,
            settings,
            balancing,
            colloscope,
            colloscope_students,
            colloscope_group_lists,
            import_panel,
            export_panel,
            advanced_tools,
            check_script_dialog,
            run_python_script_dialog,
            python_repl_window,
            import_assistant_window,
            sheet_params_dialog,
            warning_op_dialog,
            warning_repl_replace_dialog,
            warning_save_ids_dialog,
            warning_compact_ids_dialog,
        };
        let widgets = view_output!();
        recent_menu.attach_to_menu_button(&widgets.menu_button);

        {
            let toggle_sender = sender.clone();
            let suppress = std::rc::Rc::clone(&suppress_guide_toggle);
            let split_view = widgets.split_view.clone();
            widgets.guide_toggle.connect_toggled(move |btn| {
                if suppress.get() {
                    return;
                }
                let active = btn.is_active();
                toggle_sender.input(EditorInput::ToggleOnboardingGuide(active));
                if active && split_view.is_collapsed() {
                    split_view.set_show_sidebar(false);
                }
            });
        }

        // Automatically collapse the sidebar into an overlay drawer on narrow widths.
        let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            860.0,
            adw::LengthUnit::Sp,
        ));
        breakpoint.add_setter(&widgets.split_view, "collapsed", Some(&true.to_value()));
        root.add_breakpoint(breakpoint);

        widgets
            .split_view
            .bind_property("show-sidebar", &widgets.sidebar_toggle, "active")
            .bidirectional()
            .sync_create()
            .build();

        let sync_header_buttons = {
            let sidebar_header = widgets.sidebar_header.clone();
            let content_header = widgets.content_header.clone();
            move |sv: &adw::OverlaySplitView| {
                let collapsed = sv.is_collapsed();
                let docked_sidebar = sv.shows_sidebar() && !collapsed;
                sidebar_header.set_show_start_title_buttons(!collapsed);
                content_header.set_show_start_title_buttons(!docked_sidebar);
            }
        };
        sync_header_buttons(&widgets.split_view);
        {
            let sync = sync_header_buttons.clone();
            widgets
                .split_view
                .connect_show_sidebar_notify(move |sv| sync(sv));
        }
        widgets
            .split_view
            .connect_collapsed_notify(move |sv| sync_header_buttons(sv));

        // F9 toggles the sidebar visibility while the editor is active.
        let shortcut_controller = gtk::ShortcutController::new();
        shortcut_controller.set_scope(gtk::ShortcutScope::Local);
        let split_view_weak = widgets.split_view.downgrade();
        let toggle_sidebar_shortcut = gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("F9"),
            Some(gtk::CallbackAction::new(move |_, _| {
                if let Some(sv) = split_view_weak.upgrade() {
                    sv.set_show_sidebar(!sv.shows_sidebar());
                }
                gtk::glib::Propagation::Stop
            })),
        );
        shortcut_controller.add_shortcut(toggle_sidebar_shortcut);
        {
            let dismiss_sender = sender.clone();
            let visible_flag = std::rc::Rc::clone(&onboarding_guide_visible_flag);
            let dismiss_guide_shortcut = gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("Escape"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    if visible_flag.get() {
                        dismiss_sender.input(EditorInput::DismissOnboardingGuide);
                        gtk::glib::Propagation::Stop
                    } else {
                        gtk::glib::Propagation::Proceed
                    }
                })),
            );
            shortcut_controller.add_shortcut(dismiss_guide_shortcut);
        }
        {
            let sender_in = sender.clone();
            let sender_out = sender.clone();
            let sender_reset = sender.clone();
            canvas_zoom::add_zoom_shortcuts_to_controller(
                &shortcut_controller,
                move || sender_in.input(EditorInput::ZoomInActivePanel),
                move || sender_out.input(EditorInput::ZoomOutActivePanel),
                move || sender_reset.input(EditorInput::ZoomResetActivePanel),
            );
        }
        root.add_controller(shortcut_controller);

        let mut current_section: Option<SidebarSection> = None;
        for panel in PanelNumbers::iter() {
            let section = panel.section();
            if current_section != Some(section) {
                let is_first = current_section.is_none();
                current_section = Some(section);

                let header_label = gtk::Label::new(Some(section.title()));
                header_label.add_css_class("caption-heading");
                header_label.add_css_class("dimmed");
                header_label.set_halign(gtk::Align::Start);
                header_label.set_xalign(0.0);
                header_label.set_valign(gtk::Align::End);
                header_label.set_margin_top(if is_first { 4 } else { 10 });
                header_label.set_margin_bottom(4);

                let header_row = gtk::ListBoxRow::new();
                header_row.set_selectable(false);
                header_row.set_activatable(false);
                header_row.set_focusable(false);
                header_row.set_child(Some(&header_label));
                widgets.sidebar_list.append(&header_row);
            }

            let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            row_box.set_margin_top(2);
            row_box.set_margin_bottom(2);
            if panel.is_advanced() {
                row_box.add_css_class("warning");
            }

            let icon = gtk::Image::from_icon_name(panel.icon_name());
            icon.set_pixel_size(16);
            row_box.append(&icon);

            let label = gtk::Label::new(Some(panel.panel_title()));
            label.set_halign(gtk::Align::Start);
            label.set_xalign(0.0);
            label.set_hexpand(true);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            row_box.append(&label);

            let row = gtk::ListBoxRow::new();
            row.set_widget_name(panel.panel_name());
            row.set_child(Some(&row_box));
            widgets.sidebar_list.append(&row);
            model.sidebar_rows.insert(panel, row);

            let widget: gtk::Widget = match panel {
                PanelNumbers::GeneralPlanning => model.general_planning.widget().clone().upcast(),
                PanelNumbers::WeekPatterns => model.week_patterns.widget().clone().upcast(),
                PanelNumbers::Subjects => model.subjects.widget().clone().upcast(),
                PanelNumbers::Teachers => model.teachers.widget().clone().upcast(),
                PanelNumbers::Slots => model.slots.widget().clone().upcast(),
                PanelNumbers::SlotPairings => model.slot_pairings.widget().clone().upcast(),
                PanelNumbers::Incompats => model.incompats.widget().clone().upcast(),
                PanelNumbers::Pairings => model.pairings.widget().clone().upcast(),
                PanelNumbers::Balancing => model.balancing.widget().clone().upcast(),
                PanelNumbers::ExtraSettings => model.settings.widget().clone().upcast(),
                PanelNumbers::IncompatExceptions => {
                    model.incompat_exceptions.widget().clone().upcast()
                }
                PanelNumbers::Colloscope => model.colloscope.widget().clone().upcast(),
                PanelNumbers::ColloscopeStudents => {
                    model.colloscope_students.widget().clone().upcast()
                }
                PanelNumbers::ColloscopeGroupLists => {
                    model.colloscope_group_lists.widget().clone().upcast()
                }
                PanelNumbers::Import => model.import_panel.widget().clone().upcast(),
                PanelNumbers::Export => model.export_panel.widget().clone().upcast(),
                PanelNumbers::AdvancedTools => model.advanced_tools.widget().clone().upcast(),
            };
            widgets
                .main_stack
                .add_titled(&widget, Some(panel.panel_name()), panel.panel_title());
        }

        let select_sender = sender.clone();
        let sidebar_select_handler = widgets.sidebar_list.connect_row_selected(move |_, row| {
            if let Some(row) = row
                && let Some(panel) = PanelNumbers::from_name(row.widget_name().as_str())
            {
                select_sender.input(EditorInput::SelectPanel(panel));
            }
        });
        model.sidebar_select_handler = Some(sidebar_select_handler);

        widgets
            .main_stack
            .set_visible_child_name(model.active_panel.panel_name());
        model.sync_guide_toggle(&widgets.guide_toggle);
        model.sync_sidebar(&widgets.sidebar_list);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.sync_sidebar_selection = false;
        match message {
            EditorInput::SelectPanel(panel) => {
                self.set_active_panel(panel, false);
            }
            EditorInput::SetShowAdvancedPanels(show) => {
                self.show_advanced_panels = show;
            }
            EditorInput::ToggleOnboardingGuide(visible) => {
                self.set_onboarding_guide_visible(visible);
            }
            EditorInput::DismissOnboardingGuide => {
                if self.onboarding_guide_visible {
                    self.set_onboarding_guide_visible(false);
                }
            }
            EditorInput::NavigateFromGuide(panel) => {
                self.set_active_panel(panel, true);
            }
            EditorInput::GenerateGroupListsFromGuide => {
                self.colloscope_group_lists
                    .emit(colloscope_group_lists::ColloscopeGroupListsInput::GenerateClicked);
            }
            EditorInput::ZoomInActivePanel => match self.active_panel {
                PanelNumbers::Colloscope => {
                    self.colloscope.emit(colloscope::ColloscopeInput::ZoomIn);
                }
                PanelNumbers::ColloscopeStudents => {
                    self.colloscope_students
                        .emit(colloscope_students::ColloscopeStudentsInput::ZoomIn);
                }
                PanelNumbers::ColloscopeGroupLists => {
                    self.colloscope_group_lists
                        .emit(colloscope_group_lists::ColloscopeGroupListsInput::ZoomIn);
                }
                PanelNumbers::IncompatExceptions => {
                    self.incompat_exceptions
                        .emit(incompat_exceptions::IncompatExceptionsInput::ZoomIn);
                }
                _ => {}
            },
            EditorInput::ZoomOutActivePanel => match self.active_panel {
                PanelNumbers::Colloscope => {
                    self.colloscope.emit(colloscope::ColloscopeInput::ZoomOut);
                }
                PanelNumbers::ColloscopeStudents => {
                    self.colloscope_students
                        .emit(colloscope_students::ColloscopeStudentsInput::ZoomOut);
                }
                PanelNumbers::ColloscopeGroupLists => {
                    self.colloscope_group_lists
                        .emit(colloscope_group_lists::ColloscopeGroupListsInput::ZoomOut);
                }
                PanelNumbers::IncompatExceptions => {
                    self.incompat_exceptions
                        .emit(incompat_exceptions::IncompatExceptionsInput::ZoomOut);
                }
                _ => {}
            },
            EditorInput::ZoomResetActivePanel => match self.active_panel {
                PanelNumbers::Colloscope => {
                    self.colloscope.emit(colloscope::ColloscopeInput::ZoomReset);
                }
                PanelNumbers::ColloscopeStudents => {
                    self.colloscope_students
                        .emit(colloscope_students::ColloscopeStudentsInput::ZoomReset);
                }
                PanelNumbers::ColloscopeGroupLists => {
                    self.colloscope_group_lists
                        .emit(colloscope_group_lists::ColloscopeGroupListsInput::ZoomReset);
                }
                PanelNumbers::IncompatExceptions => {
                    self.incompat_exceptions
                        .emit(incompat_exceptions::IncompatExceptionsInput::ZoomReset);
                }
                _ => {}
            },
            EditorInput::NewFile { file_name, data } => {
                self.file_name = file_name;
                self.dirty = false;
                self.bump_import_flow();
                self.set_active_panel(PanelNumbers::Colloscope, true);
                self.update_data(DataUpdate::Replace(AppState::new(data)));
                self.set_onboarding_guide_visible(self.onboarding_guide_relevant);
                self.colloscope
                    .sender()
                    .send(colloscope::ColloscopeInput::ResetSolveConfig)
                    .unwrap();
                self.advanced_tools
                    .emit(advanced_tools::AdvancedToolsInput::ResetMpsExportConfig);
                self.import_panel
                    .emit(import_panel::ImportPanelInput::Refresh);
                self.send_msg_for_interface_update(sender);
            }
            EditorInput::SaveClicked => match &self.file_name {
                // Only a clean file overwrites in place; new and caveat files
                // go through the Save-As dialog so nothing is silently clobbered.
                FileName::OkFile(path) => {
                    sender.input(EditorInput::SaveCurrentFileAs(path.clone()));
                }
                FileName::CaveatFile(_, _) | FileName::NewFile => {
                    sender.input(EditorInput::SaveAsClicked);
                }
            },
            EditorInput::SaveAsClicked => {
                let default_path = self.file_name.path().cloned();
                sender.output(EditorOutput::StartOpenSaveDialog).unwrap();
                let parent = tools::open_save::ParentWindowHandle::from_widget(root);
                sender.oneshot_command(async move {
                    match tools::open_save::save_collomatique_dialog(
                        parent,
                        match default_path {
                            Some(path) => tools::open_save::DefaultSaveFile::ExistingFile(path),
                            None => tools::open_save::DefaultSaveFile::SuggestedName(format!(
                                "{DEFAULT_FILE_STEM}.collomatique"
                            )),
                        },
                    )
                    .await
                    {
                        Some(path) => EditorCommandOutput::FileChosen(path),
                        None => EditorCommandOutput::FileNotChosen,
                    }
                });
            }
            EditorInput::SaveCurrentFileAs(path) => {
                let inner_data = self.data.get_data().get_inner_data().clone();
                match collomatique_storage::check_encodable(&inner_data) {
                    Ok(()) => sender.input(EditorInput::SaveCheckedFileAs(path, inner_data)),
                    // The document's ids outgrew the file format. The
                    // dialog offers the one way out — compacting — and the
                    // payload waits here in the meantime, like
                    // state_to_commit does for destructive ops.
                    Err(collomatique_storage::EncodeError::IdAboveCeiling { .. }) => {
                        self.save_pending_compaction = Some((path, inner_data));
                        self.warning_save_ids_dialog
                            .sender()
                            .send(warning_save_ids::DialogInput::Show)
                            .unwrap();
                    }
                }
            }
            EditorInput::SaveCheckedFileAs(path, inner_data) => {
                self.dirty = false;
                // A successful save graduates any state to a clean file.
                self.file_name = FileName::OkFile(path.clone());
                self.send_msg_for_interface_update(sender.clone());

                self.toast_info = Some(ToastInfo::Toast {
                    text: format!("Enregistrement en cours de {}...", path.to_string_lossy(),),
                    timeout: None,
                });
                sender.oneshot_command(async move {
                    match collomatique_storage::save_data_to_file(&inner_data, &path).await {
                        Ok(()) => EditorCommandOutput::SaveSuccessful(path),
                        Err(collomatique_storage::SaveError::IO(e)) => {
                            EditorCommandOutput::SaveFailed(path, e.to_string())
                        }
                        // This arm only receives documents that passed
                        // check_encodable (directly, or after compaction),
                        // so an encode error here is a programming bug,
                        // not a user situation.
                        Err(e @ collomatique_storage::SaveError::Encode(_)) => {
                            panic!("Cannot write the document: {e}")
                        }
                    }
                });
                sender.output(EditorOutput::UpdateActions).unwrap();
            }
            EditorInput::CompactAndSave => {
                if let Some((path, inner_data)) = self.save_pending_compaction.take() {
                    // Compaction renumbers every id densely from 0, so the
                    // result always fits the format. The compacted document
                    // replaces the current one: what is saved and what is
                    // being edited stay the same thing. Rebuilding Data
                    // resets the id issuer to just above the new dense ids
                    // — which is why the undo/redo history cannot survive:
                    // its entries hold ids the reset issuer would hand out
                    // again. The dialog warned about exactly this.
                    let compacted = inner_data.compact_ids();
                    let data = Data::from_inner_data(compacted.clone())
                        .expect("compaction preserves validity");
                    self.update_data(DataUpdate::Replace(AppState::new(data)));
                    sender.input(EditorInput::SaveCheckedFileAs(path, compacted));
                }
            }
            EditorInput::CancelSaveCompaction => {
                self.save_pending_compaction = None;
            }
            EditorInput::CompactIdsClicked => {
                self.warning_compact_ids_dialog
                    .sender()
                    .send(warning_compact_ids::DialogInput::Show)
                    .unwrap();
            }
            EditorInput::CompactIds => {
                // The same replacement CompactAndSave does, without the save.
                // Rebuilding Data resets the id issuer to just above the new
                // dense ids, which is what condemns the history: its entries
                // hold ids the issuer would hand out again. The dialog warned.
                let compacted = self.data.get_data().get_inner_data().clone().compact_ids();
                let data = Data::from_inner_data(compacted).expect("compaction preserves validity");
                self.update_data(DataUpdate::Replace(AppState::new(data)));
                // Nothing was written, so the document and the file now differ.
                self.dirty = true;
                self.toast_info = Some(ToastInfo::Toast {
                    text: "Identifiants compactés.".into(),
                    timeout: DEFAULT_TOAST_TIMEOUT,
                });
                self.send_msg_for_interface_update(sender);
            }
            EditorInput::UndoClicked => {
                if self.data.can_undo() {
                    let target_panel = self.data.get_undo_name().expect("Should be able to undo").0;
                    self.update_data(DataUpdate::Undo);
                    if let Some(panel) = target_panel {
                        self.set_active_panel(panel, true);
                    }
                    self.dirty = true;
                    self.send_msg_for_interface_update(sender);
                }
            }
            EditorInput::RedoClicked => {
                if self.data.can_redo() {
                    let target_panel = self.data.get_redo_name().expect("Should be able to redo").0;
                    self.update_data(DataUpdate::Redo);
                    if let Some(panel) = target_panel {
                        self.set_active_panel(panel, true);
                    }
                    self.dirty = true;
                    self.send_msg_for_interface_update(sender);
                }
            }
            EditorInput::UpdateOp(op, panel) => {
                self.handle_update_op(op, panel, sender, root);
            }
            EditorInput::DirectEdit(req, panel) => {
                self.entity_dialogs
                    .sender()
                    .send(entity_dialogs::EntityDialogsInput::Open(req, panel))
                    .unwrap();
            }
            EditorInput::OpenGroupListsAssociations => {
                self.set_active_panel(PanelNumbers::ColloscopeGroupLists, true);
                self.colloscope_group_lists
                    .sender()
                    .send(
                        colloscope_group_lists::ColloscopeGroupListsInput::SelectTab(
                            colloscope_group_lists::ActiveTab::Associations,
                        ),
                    )
                    .unwrap();
            }
            EditorInput::OpenImportPanel => {
                self.set_active_panel(PanelNumbers::Import, true);
            }
            EditorInput::OpenGeneralPlanning => {
                self.set_active_panel(PanelNumbers::GeneralPlanning, true);
            }
            EditorInput::OpenSubjects => {
                self.set_active_panel(PanelNumbers::Subjects, true);
            }
            EditorInput::OpenTeachers => {
                self.set_active_panel(PanelNumbers::Teachers, true);
            }
            EditorInput::OpenSlots => {
                self.set_active_panel(PanelNumbers::Slots, true);
            }
            EditorInput::OpenIncompatibilities => {
                self.set_active_panel(PanelNumbers::Incompats, true);
            }
            EditorInput::OpenIncompatExceptions => {
                self.set_active_panel(PanelNumbers::IncompatExceptions, true);
            }
            EditorInput::OpenBalancing => {
                self.set_active_panel(PanelNumbers::Balancing, true);
            }
            EditorInput::OpenStudentSettings => {
                self.set_active_panel(PanelNumbers::ExtraSettings, true);
            }
            EditorInput::VerificationStatusChanged(status) => {
                self.colloscope
                    .sender()
                    .send(colloscope::ColloscopeInput::SetVerificationStatus(status))
                    .unwrap();
                self.colloscope_group_lists
                    .sender()
                    .send(
                        colloscope_group_lists::ColloscopeGroupListsInput::SetVerificationStatus(
                            status,
                        ),
                    )
                    .unwrap();
            }
            EditorInput::ShowBlamedConstraints => {
                self.verification
                    .sender()
                    .send(verification::VerificationInput::ShowBlamedConstraints)
                    .unwrap();
            }
            EditorInput::InstallSolverColloscope(id, colloscope) => {
                let op = collomatique_ops::UpdateOp::Colloscope(
                    collomatique_ops::ColloscopeUpdateOp::InstallColloscope(
                        collomatique_ops::ColloscopeContents::from(&colloscope),
                    ),
                );
                let outcome =
                    match op.dry_apply_with_tag(&self.data, Some(PanelNumbers::Colloscope)) {
                        Ok(result) => {
                            // Colloscope ops never emit warnings, so there is no warning flow to
                            // mirror from `UpdateOp` here.
                            assert!(
                                result.warnings.is_empty(),
                                "colloscope ops emit no warnings"
                            );
                            sender.input(EditorInput::CommitUpdateOp(result.new_state));
                            Ok(())
                        }
                        Err(e) => Err(e.to_string()),
                    };
                self.colloscope
                    .sender()
                    .send(colloscope::ColloscopeInput::SolverInstallOutcome(
                        id, outcome,
                    ))
                    .unwrap();
            }
            EditorInput::CommitUpdateOp(new_state) => {
                self.dirty = true;
                self.update_data(DataUpdate::Replace(new_state));
                self.send_msg_for_interface_update(sender);
            }
            EditorInput::ContinueOp => {
                if let Some(new_state) = self.state_to_commit.take() {
                    sender.input(EditorInput::CommitUpdateOp(new_state));
                }
            }
            EditorInput::CancelOp => {
                // Update interface
                // this is useful if we need to restore
                // some GUI element to the correct state
                // because of the cancelation
                self.send_msg_for_interface_update(sender);
            }
            EditorInput::RunScriptClicked => {
                self.bump_import_flow();
                self.start_script_file_picker(&sender, root, Vec::new());
            }
            EditorInput::CreateNewImportScript => {
                let generation = self.bump_import_flow();
                self.start_import_file_picker(
                    &sender,
                    root,
                    ImportTarget::Assistant { initial_plan: None },
                    generation,
                );
            }
            EditorInput::ReopenImportScriptInAssistant(plan) => {
                let generation = self.bump_import_flow();
                self.start_import_file_picker(
                    &sender,
                    root,
                    ImportTarget::Assistant {
                        initial_plan: Some(plan),
                    },
                    generation,
                );
            }
            EditorInput::RunManagedImportScript { id, name } => {
                let generation = self.bump_import_flow();
                match collomatique_settings::import_scripts::read_content(&id) {
                    Ok(text) => {
                        let path = match &id {
                            collomatique_settings::import_scripts::ScriptId::Local(local_id) => {
                                collomatique_settings::import_scripts::local_script_path(local_id)
                                    .unwrap_or_else(|| PathBuf::from(format!("{name}.py")))
                            }
                            collomatique_settings::import_scripts::ScriptId::Builtin(_) => {
                                PathBuf::from(format!("{name} (script intégré)"))
                            }
                        };
                        self.pending_import_script = Some(PendingImportScript {
                            source: PendingImportScriptSource::Managed(id),
                            path,
                            text,
                        });
                        self.start_import_file_picker(
                            &sender,
                            root,
                            ImportTarget::ExistingScript,
                            generation,
                        );
                    }
                    Err(err) => {
                        self.error_dialog
                            .sender()
                            .send(error_dialog::DialogInput::Show(err))
                            .unwrap();
                    }
                }
            }
            EditorInput::RunExternalImportScript(path) => {
                let generation = self.bump_import_flow();
                sender.oneshot_command(async move {
                    match tokio::fs::read_to_string(&path).await {
                        Ok(text) => EditorCommandOutput::ExternalImportScriptLoaded {
                            generation,
                            path,
                            text,
                        },
                        Err(e) => EditorCommandOutput::ExternalImportScriptLoadingFailed {
                            generation,
                            path,
                            error: e.to_string(),
                        },
                    }
                });
            }
            EditorInput::ChooseExternalImportScript => {
                let generation = self.bump_import_flow();
                sender.output(EditorOutput::StartOpenSaveDialog).unwrap();
                let parent = tools::open_save::ParentWindowHandle::from_widget(root);
                sender.oneshot_command(async move {
                    match tools::open_save::open_python_dialog(parent).await {
                        Some(path) => {
                            EditorCommandOutput::ExternalImportScriptChosen { generation, path }
                        }
                        None => EditorCommandOutput::ScriptNotChosen,
                    }
                });
            }
            EditorInput::ImportSheetParamsAccepted { path, params } => {
                let args = params.to_cli_args(&path, true);
                let Some(pending) = self.pending_import_script.take() else {
                    return;
                };
                self.pending_script_usage = Some(pending.source);
                self.check_script_dialog
                    .sender()
                    .send(check_script::DialogInput::Show {
                        path: pending.path,
                        text: pending.text,
                        args,
                    })
                    .unwrap();
            }
            EditorInput::CancelImportSheetParams => {
                self.pending_import_script = None;
            }
            EditorInput::CancelCheckScript => {
                self.pending_script_usage = None;
            }
            EditorInput::RunScript { path, script, args } => {
                if let Some(source) = self.pending_script_usage.take() {
                    match source {
                        PendingImportScriptSource::Managed(id) => {
                            collomatique_settings::import_scripts::record_used(&id);
                        }
                        PendingImportScriptSource::External(ext_path) => {
                            collomatique_settings::recent_import_scripts::record(&ext_path);
                        }
                    }
                    self.import_panel
                        .emit(import_panel::ImportPanelInput::Refresh);
                }
                self.run_python_script_dialog
                    .sender()
                    .send(run_python_script::DialogInput::Run {
                        path,
                        script,
                        args,
                        app_state: self.data.clone(),
                    })
                    .unwrap();
            }
            EditorInput::RunGeneratedImportScript { name, script, args } => {
                let path = match collomatique_settings::import_scripts::save_generated(
                    &name, &script,
                ) {
                    Ok(entry) => match &entry.id {
                        collomatique_settings::import_scripts::ScriptId::Local(local_id) => {
                            collomatique_settings::import_scripts::local_script_path(local_id)
                        }
                        collomatique_settings::import_scripts::ScriptId::Builtin(_) => None,
                    }
                    .unwrap_or_else(|| PathBuf::from(format!("{}.py", entry.name))),
                    Err(e) => {
                        eprintln!(
                            "Impossible d'enregistrer le script généré dans le recueil local : {e}"
                        );
                        PathBuf::from(format!("{name}.py"))
                    }
                };
                self.import_panel
                    .emit(import_panel::ImportPanelInput::Refresh);
                self.run_python_script_dialog
                    .sender()
                    .send(run_python_script::DialogInput::Run {
                        path,
                        script,
                        args,
                        app_state: self.data.clone(),
                    })
                    .unwrap();
            }
            EditorInput::OpenPythonRepl => {
                self.python_repl_window
                    .sender()
                    .send(python_repl::WindowInput::Show)
                    .unwrap();
            }
            EditorInput::ReplDataRequest { generation } => {
                self.python_repl_window
                    .sender()
                    .send(python_repl::WindowInput::DataAnswer {
                        generation,
                        data: self.data.get_data().clone(),
                    })
                    .unwrap();
            }
            EditorInput::ReplReplaceRequest {
                generation,
                data,
                token,
            } => {
                let current =
                    collomatique_rpc_colloscopes::InternalDataStream::from(self.data.get_data());
                if token == Some(current.token()) {
                    self.commit_repl_replace(generation, data, &sender);
                } else {
                    self.repl_replace_pending = Some((generation, data));
                    self.warning_repl_replace_dialog
                        .sender()
                        .send(warning_repl_replace::DialogInput::Show {
                            new_document: token.is_none(),
                        })
                        .unwrap();
                }
            }
            EditorInput::ReplReplaceConfirmed => {
                if let Some((generation, data)) = self.repl_replace_pending.take() {
                    // The console may have been restarted or closed while the
                    // dialog was open: the replacement was consented to, so it
                    // lands, and the generation check drops the answer nobody
                    // is waiting for any more.
                    self.commit_repl_replace(generation, data, &sender);
                }
            }
            EditorInput::ReplReplaceRefused => {
                if let Some((generation, _data)) = self.repl_replace_pending.take() {
                    self.python_repl_window
                        .sender()
                        .send(python_repl::WindowInput::ReplaceAnswer {
                            generation,
                            outcome: python_repl::ReplaceOutcome::Refused,
                        })
                        .unwrap();
                }
            }
            EditorInput::NewStateFromSecondInstance(new_data) => {
                self.update_data(DataUpdate::Replace(new_data));
                if let Some(panel) = self.data.get_undo_name().and_then(|(panel, _)| *panel) {
                    self.set_active_panel(panel, true);
                }
                self.dirty = true;
                self.send_msg_for_interface_update(sender);
            }
            EditorInput::ExportColloscopeAs(path, xlsx_config) => {
                self.toast_info = Some(ToastInfo::Toast {
                    text: format!("Export en cours de {}...", path.to_string_lossy()),
                    timeout: None,
                });
                let inner_data = self.data.get_data().get_inner_data();
                let params = inner_data.params.clone();
                let colloscope = inner_data.colloscope.clone();
                sender.spawn_oneshot_command(move || {
                    match export::export_to_xlsx(&params, &colloscope, &path, &xlsx_config) {
                        Ok(()) => EditorCommandOutput::ExportXlsxSuccessful(path),
                        Err(e) => EditorCommandOutput::ExportXlsxFailed(path, e.to_string()),
                    }
                });
            }
            // The export itself belongs to the advanced-tools panel, which owns the workflow
            // driving it. Only the document snapshot and the default file name come from here:
            // the editor is the one holding the document and the current file name.
            EditorInput::ExportMpsClicked => {
                let default_file = match self.file_name.path() {
                    Some(path) => {
                        let mut mps_path = path.clone();
                        mps_path.set_extension("mps");
                        tools::open_save::DefaultSaveFile::ExistingFile(mps_path)
                    }
                    None => tools::open_save::DefaultSaveFile::SuggestedName(format!(
                        "{DEFAULT_FILE_STEM}.mps"
                    )),
                };
                let inner_data = self.data.get_data().get_inner_data();
                self.advanced_tools
                    .emit(advanced_tools::AdvancedToolsInput::StartMpsExport {
                        params: inner_data.params.clone(),
                        colloscope: inner_data.colloscope.clone(),
                        default_file,
                    });
            }
            EditorInput::ExportMpsWriting(path) => {
                self.toast_info = Some(ToastInfo::Toast {
                    text: format!("Export MPS en cours de {}...", path.to_string_lossy()),
                    timeout: None,
                });
            }
            EditorInput::ExportMpsSuccessful(path) => {
                self.toast_info = Some(ToastInfo::Toast {
                    text: format!("{} exporté", path.to_string_lossy()),
                    timeout: DEFAULT_TOAST_TIMEOUT,
                });
            }
            EditorInput::ExportMpsFailed(path, error) => {
                self.toast_info = Some(ToastInfo::Dismiss);
                sender
                    .output(EditorOutput::ExportError(path, error))
                    .unwrap();
            }
            EditorInput::ShowToast(text) => {
                self.toast_info = Some(ToastInfo::Toast {
                    text,
                    timeout: DEFAULT_TOAST_TIMEOUT,
                });
            }
            EditorInput::ShowError(msg) => {
                self.error_dialog
                    .sender()
                    .send(error_dialog::DialogInput::Show(msg))
                    .unwrap();
            }
            EditorInput::ForwardSaveError(path, err) => {
                sender.output(EditorOutput::SaveError(path, err)).unwrap();
            }
            EditorInput::ForwardPythonLoadingError(path, err) => {
                sender
                    .output(EditorOutput::PythonLoadingError(path, err))
                    .unwrap();
            }
            EditorInput::StartOpenSaveDialog => {
                sender.output(EditorOutput::StartOpenSaveDialog).unwrap();
            }
            EditorInput::EndOpenSaveDialog => {
                sender.output(EditorOutput::EndOpenSaveDialog).unwrap();
            }
            EditorInput::PresentParent => {
                if let Some(nested) = self.active_nested_modal(root) {
                    nested.present();
                } else {
                    sender.output(EditorOutput::PresentParent).unwrap();
                }
            }
        }
    }

    fn update_cmd(
        &mut self,
        message: Self::CommandOutput,
        sender: ComponentSender<Self>,
        root: &Self::Root,
    ) {
        self.sync_sidebar_selection = false;
        match message {
            EditorCommandOutput::FileNotChosen => {
                sender.output(EditorOutput::EndOpenSaveDialog).unwrap();
            }
            EditorCommandOutput::FileChosen(path) => {
                sender.output(EditorOutput::EndOpenSaveDialog).unwrap();
                sender.input(EditorInput::SaveCurrentFileAs(path));
            }
            EditorCommandOutput::SaveSuccessful(path) => {
                // The other half of the recent files list, and it covers
                // "Enregistrer sous" as well as a plain save: a file just
                // written to is a file the user is working on, so it belongs
                // at the front either way.
                collomatique_settings::recent_files::record(&path);
                self.toast_info = Some(ToastInfo::Toast {
                    text: format!("{} enregistré", path.to_string_lossy()),
                    timeout: DEFAULT_TOAST_TIMEOUT,
                });
            }
            EditorCommandOutput::SaveFailed(path, error) => {
                if self.file_name.path() != Some(&path) {
                    return;
                }
                self.toast_info = Some(ToastInfo::Dismiss);
                self.dirty = true;
                sender.output(EditorOutput::UpdateActions).unwrap();
                sender.output(EditorOutput::SaveError(path, error)).unwrap();
            }
            EditorCommandOutput::ScriptChosen { path, args } => {
                sender.output(EditorOutput::EndOpenSaveDialog).unwrap();
                sender.oneshot_command(async move {
                    match tokio::fs::read_to_string(&path).await {
                        Ok(text) => EditorCommandOutput::ScriptLoaded { path, text, args },
                        Err(e) => EditorCommandOutput::ScriptLoadingFailed(path, e.to_string()),
                    }
                });
            }
            EditorCommandOutput::ScriptNotChosen => {
                sender.output(EditorOutput::EndOpenSaveDialog).unwrap();
            }
            EditorCommandOutput::ScriptLoaded { path, text, args } => {
                self.check_script_dialog
                    .sender()
                    .send(check_script::DialogInput::Show { path, text, args })
                    .unwrap();
            }
            EditorCommandOutput::ImportFileChosen {
                generation,
                path,
                target,
            } => {
                sender.output(EditorOutput::EndOpenSaveDialog).unwrap();
                if generation != self.import_flow_gen {
                    return;
                }
                let kind = import_assistant::detect_kind(&path);
                // Both readers work on a file, so they block: a spreadsheet is
                // unzipped and parsed whole on opening.
                sender.spawn_oneshot_command(move || {
                    let payload = match kind {
                        import_assistant::DocumentKind::Csv => std::fs::read(&path)
                            .map(|bytes| {
                                let guessed_encoding = collomatique_sheets::guess_encoding(&bytes);
                                import_assistant::DocumentPayload::Csv {
                                    bytes,
                                    guessed_encoding,
                                }
                            })
                            .map_err(|e| e.to_string()),
                        import_assistant::DocumentKind::Calc => {
                            collomatique_sheets::CalcWorkbook::open(&path)
                                .map(|workbook| {
                                    import_assistant::DocumentPayload::Calc(
                                        crate::widgets::sheet_params::CalcPayload { workbook },
                                    )
                                })
                                // The reason the document would not open is in
                                // the source error, not in the outer one.
                                .map_err(|e| format!("{:#}", anyhow::Error::from(e)))
                        }
                    };
                    match payload {
                        Ok(payload) => EditorCommandOutput::ImportFileLoaded {
                            generation,
                            path,
                            payload,
                            target,
                        },
                        Err(error) => EditorCommandOutput::ImportLoadingFailed {
                            generation,
                            path,
                            error,
                        },
                    }
                });
            }
            EditorCommandOutput::ImportFileNotChosen { generation } => {
                sender.output(EditorOutput::EndOpenSaveDialog).unwrap();
                if generation == self.import_flow_gen {
                    self.pending_import_script = None;
                }
            }
            EditorCommandOutput::ExternalImportScriptChosen { generation, path } => {
                sender.output(EditorOutput::EndOpenSaveDialog).unwrap();
                if generation != self.import_flow_gen {
                    return;
                }
                sender.oneshot_command(async move {
                    match tokio::fs::read_to_string(&path).await {
                        Ok(text) => EditorCommandOutput::ExternalImportScriptLoaded {
                            generation,
                            path,
                            text,
                        },
                        Err(e) => EditorCommandOutput::ExternalImportScriptLoadingFailed {
                            generation,
                            path,
                            error: e.to_string(),
                        },
                    }
                });
            }
            EditorCommandOutput::ExternalImportScriptLoaded {
                generation,
                path,
                text,
            } => {
                if generation != self.import_flow_gen {
                    return;
                }
                self.pending_import_script = Some(PendingImportScript {
                    source: PendingImportScriptSource::External(path.clone()),
                    path,
                    text,
                });
                self.start_import_file_picker(
                    &sender,
                    root,
                    ImportTarget::ExistingScript,
                    generation,
                );
            }
            EditorCommandOutput::ExternalImportScriptLoadingFailed {
                generation,
                path,
                error,
            } => {
                if generation != self.import_flow_gen {
                    return;
                }
                self.pending_import_script = None;
                self.import_panel
                    .emit(import_panel::ImportPanelInput::Refresh);
                sender
                    .output(EditorOutput::PythonLoadingError(path, error))
                    .unwrap();
            }
            EditorCommandOutput::ImportFileLoaded {
                generation,
                path,
                payload,
                target,
            } => {
                if generation != self.import_flow_gen {
                    return;
                }
                match target {
                    ImportTarget::Assistant { initial_plan } => {
                        self.import_assistant_window
                            .sender()
                            .send(import_assistant::window::WindowInput::Show {
                                path,
                                payload,
                                initial_plan,
                            })
                            .unwrap();
                    }
                    ImportTarget::ExistingScript => {
                        if self.pending_import_script.is_none() {
                            return;
                        }
                        self.sheet_params_dialog
                            .sender()
                            .send(import_assistant::sheet_params_dialog::DialogInput::Show {
                                path,
                                payload,
                            })
                            .unwrap();
                    }
                }
            }
            EditorCommandOutput::ImportLoadingFailed {
                generation,
                path,
                error,
            } => {
                if generation != self.import_flow_gen {
                    return;
                }
                self.pending_import_script = None;
                sender
                    .output(EditorOutput::ImportLoadingError(path, error))
                    .unwrap();
            }
            EditorCommandOutput::ScriptLoadingFailed(path, error) => {
                sender
                    .output(EditorOutput::PythonLoadingError(path, error))
                    .unwrap();
            }
            EditorCommandOutput::ExportXlsxSuccessful(path) => {
                self.toast_info = Some(ToastInfo::Toast {
                    text: format!("{} exporté", path.to_string_lossy()),
                    timeout: DEFAULT_TOAST_TIMEOUT,
                });
            }
            EditorCommandOutput::ExportXlsxFailed(path, error) => {
                self.toast_info = Some(ToastInfo::Dismiss);
                sender
                    .output(EditorOutput::ExportError(path, error))
                    .unwrap();
            }
        }
    }

    fn update_with_view(
        &mut self,
        widgets: &mut Self::Widgets,
        message: Self::Input,
        sender: ComponentSender<Self>,
        root: &Self::Root,
    ) {
        self.update(message, sender.clone(), root);
        self.update_toast(widgets);
        self.update_view(widgets, sender);
    }

    fn update_cmd_with_view(
        &mut self,
        widgets: &mut Self::Widgets,
        message: Self::CommandOutput,
        sender: ComponentSender<Self>,
        root: &Self::Root,
    ) {
        self.update_cmd(message, sender.clone(), root);
        self.update_toast(widgets);
        self.update_view(widgets, sender);
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        let target_name = self.active_panel.panel_name();
        if widgets.main_stack.visible_child_name().as_deref() != Some(target_name) {
            widgets.main_stack.set_visible_child_name(target_name);
        }
        self.sync_guide_toggle(&widgets.guide_toggle);
        self.sync_sidebar(&widgets.sidebar_list);
    }
}

enum DataUpdate {
    Undo,
    Redo,
    Replace(AppState<Data, EditorDesc>),
}

impl EditorPanel {
    fn active_nested_modal(&self, root: &adw::BreakpointBin) -> Option<gtk::Window> {
        let main_win = root.root().and_then(|r| r.downcast::<gtk::Window>().ok());
        let warning_win: gtk::Window = self.warning_op_dialog.widget().clone();
        let toplevels = gtk::Window::toplevels();
        for idx in 0..toplevels.n_items() {
            if let Some(obj) = toplevels.item(idx)
                && let Ok(win) = obj.downcast::<gtk::Window>()
                && win.is_visible()
                && win.is_modal()
                && Some(&win) != main_win.as_ref()
                && win != warning_win
            {
                return Some(win);
            }
        }
        None
    }

    fn bump_import_flow(&mut self) -> u64 {
        self.import_flow_gen = self.import_flow_gen.wrapping_add(1);
        self.pending_import_script = None;
        self.pending_script_usage = None;
        self.import_flow_gen
    }

    fn start_import_file_picker(
        &self,
        sender: &ComponentSender<Self>,
        root: &adw::BreakpointBin,
        target: ImportTarget,
        generation: u64,
    ) {
        sender.output(EditorOutput::StartOpenSaveDialog).unwrap();
        let parent = tools::open_save::ParentWindowHandle::from_widget(root);
        sender.oneshot_command(async move {
            match tools::open_save::open_import_dialog(parent).await {
                Some(path) => EditorCommandOutput::ImportFileChosen {
                    generation,
                    path,
                    target,
                },
                None => EditorCommandOutput::ImportFileNotChosen { generation },
            }
        });
    }

    fn start_script_file_picker(
        &self,
        sender: &ComponentSender<Self>,
        root: &adw::BreakpointBin,
        args: Vec<String>,
    ) {
        sender.output(EditorOutput::StartOpenSaveDialog).unwrap();
        let parent = tools::open_save::ParentWindowHandle::from_widget(root);
        sender.oneshot_command(async move {
            match tools::open_save::open_python_dialog(parent).await {
                Some(path) => EditorCommandOutput::ScriptChosen { path, args },
                None => EditorCommandOutput::ScriptNotChosen,
            }
        });
    }
}

impl EditorPanel {
    fn handle_update_op(
        &mut self,
        op: collomatique_ops::UpdateOp,
        panel: PanelNumbers,
        sender: ComponentSender<Self>,
        root: &<Self as Component>::Root,
    ) {
        match op.dry_apply_with_tag(&self.data, Some(panel)) {
            Ok(result) => {
                if result.warnings.is_empty() {
                    sender.input(EditorInput::CommitUpdateOp(result.new_state));
                } else {
                    // self.data still holds the pre-state the interface is
                    // showing, which is exactly the state a warning must be
                    // rendered against.
                    let texts: Vec<String> = result
                        .warnings
                        .iter()
                        .map(|w| {
                            w.text(self.data.get_data())
                                .expect("warning must render against the pre-state")
                        })
                        .collect();

                    // Rebuild the repair tree from the parent links. The
                    // warnings come in application order (a repair lands
                    // before the one that needed it), so filling the lists
                    // by ascending index leaves every sibling group in
                    // application order too.
                    let mut roots = Vec::new();
                    let mut children = vec![Vec::new(); result.warnings.len()];
                    for (i, warning) in result.warnings.iter().enumerate() {
                        match warning.parent() {
                            Some(parent) => children[parent].push(i),
                            None => roots.push(i),
                        }
                    }
                    let lines = warning_lines(&roots, &children, &texts, 0);

                    self.state_to_commit = Some(result.new_state);
                    let transient = self
                        .active_nested_modal(root)
                        .or_else(|| root.root().and_then(|r| r.downcast::<gtk::Window>().ok()));
                    self.warning_op_dialog
                        .widget()
                        .set_transient_for(transient.as_ref());
                    self.warning_op_dialog
                        .sender()
                        .send(warning_op::DialogInput::Show(lines))
                        .unwrap();
                }
            }
            Err(e) => {
                self.error_dialog
                    .sender()
                    .send(error_dialog::DialogInput::Show(e.to_string()))
                    .unwrap();
                // Update interface anyway, this is useful if we need to restore
                // some GUI element to the correct state in case of error
                self.send_msg_for_interface_update(sender);
            }
        }
    }

    fn update_data(&mut self, update: DataUpdate) {
        match update {
            DataUpdate::Undo => {
                self.data.undo().expect("Should be able to undo");
            }
            DataUpdate::Redo => {
                self.data.redo().expect("Should be able to redo");
            }
            DataUpdate::Replace(new_state) => {
                self.data = new_state;
            }
        }
        self.onboarding_guide_relevant = !onboarding_guide::OnboardingStatus::from_params(
            &self.data.get_data().get_inner_data().params,
        )
        .all_ready();
    }
}

impl EditorPanel {
    /// Puts the console's document in place of the open one, and says what the
    /// application now holds
    fn commit_repl_replace(
        &mut self,
        generation: u64,
        data: collomatique_rpc_colloscopes::InternalDataStream,
        sender: &ComponentSender<Self>,
    ) {
        let data: collomatique_state_colloscopes::Data = data.into();
        let op = collomatique_state_colloscopes::Op::GlobalUpdate(data.into_inner_data());
        let desc = (None, String::from("Console Python"));

        // One op applied on a clone: a whole session of the console is as many
        // undo steps as it sent documents, not one for the window.
        let mut new_state = self.data.clone();
        let outcome = match new_state.apply(op, desc) {
            Ok(_) => {
                let token =
                    collomatique_rpc_colloscopes::InternalDataStream::from(new_state.get_data())
                        .token();
                sender.input(EditorInput::CommitUpdateOp(new_state));
                python_repl::ReplaceOutcome::Done { token }
            }
            Err(e) => python_repl::ReplaceOutcome::Failed(e.to_string()),
        };

        self.python_repl_window
            .sender()
            .send(python_repl::WindowInput::ReplaceAnswer {
                generation,
                outcome,
            })
            .unwrap();
    }
}

impl EditorPanel {
    fn update_toast(&mut self, widgets: &mut <Self as Component>::Widgets) {
        if let Some(toast_info) = self.toast_info.take() {
            widgets.toast_overlay.dismiss_all();
            match toast_info {
                ToastInfo::Toast { text, timeout } => {
                    let new_toast = adw::Toast::new(&text);
                    new_toast.set_use_markup(false);
                    new_toast.set_timeout(match timeout {
                        Some(t) => t.get(),
                        None => 0,
                    });
                    widgets.toast_overlay.add_toast(new_toast);
                }
                ToastInfo::Dismiss => {} // Nothing else to do
            }
        }
    }
}

/// Flattens the repair tree for the warning dialog: each repair first, then the
/// repairs it needed one level deeper, siblings in application order.
///
/// Cause before consequence is the order a reader can follow — « le créneau
/// sera supprimé », then the interrogations that went with it — where the
/// engine's own order is the reverse, deepest first.
///
/// A sibling whose *whole rendered subtree* repeats an earlier sibling's is
/// dropped. The duplicates this removes come from a composite whose successive
/// ops trigger byte-identical repairs, and those land as root siblings with
/// identical subtrees. Deduplicating by line instead would break the tree: a
/// dropped parent leaves its children indented under nothing, and a child
/// dropped because the same sentence appeared under another parent hides a real
/// consequence of this one.
fn warning_lines(
    siblings: &[usize],
    children: &[Vec<usize>],
    texts: &[String],
    depth: usize,
) -> Vec<warning_op::WarningLine> {
    let mut seen = BTreeSet::new();
    let mut lines = Vec::new();

    for &idx in siblings {
        let mut subtree = vec![warning_op::WarningLine {
            text: texts[idx].clone(),
            depth,
        }];
        subtree.extend(warning_lines(&children[idx], children, texts, depth + 1));

        let key: Vec<(usize, String)> = subtree
            .iter()
            .map(|line| (line.depth, line.text.clone()))
            .collect();
        if seen.insert(key) {
            lines.extend(subtree);
        }
    }

    lines
}

/// Names a run of consecutive weeks — a period, or a block inside a subject.
///
/// Periods are named by [collomatique_ui_text::rendering::render_period], the
/// shared vocabulary the warning texts use; this helper survives for the one
/// caller that has no period to name at all, `subject_params::Block`, whose
/// blocks are a week succession with no id behind them.
fn generate_week_succession_title(
    name: &str,
    global_first_week: &Option<collomatique_time::WeekStart>,
    index: usize,
    first_week_num: usize,
    week_count: usize,
) -> String {
    if week_count == 0 {
        return format!("{} {} (vide)", name, index + 1);
    }

    let start_week = first_week_num + 1;
    let end_week = first_week_num + week_count;

    match global_first_week {
        Some(global_start_date) => {
            let start_date = global_start_date
                .monday()
                .checked_add_days(chrono::Days::new(7 * (first_week_num as u64)))
                .expect("Valid start date");
            let end_date = start_date
                .checked_add_days(chrono::Days::new(7 * (week_count as u64) - 1))
                .expect("Valid end date");
            if start_week != end_week {
                format!(
                    "{} {} du {} au {} (semaines {} à {})",
                    name,
                    index + 1,
                    start_date.format("%d/%m/%Y"),
                    end_date.format("%d/%m/%Y"),
                    start_week,
                    end_week,
                )
            } else {
                format!(
                    "{} {} du {} au {} (semaine {})",
                    name,
                    index + 1,
                    start_date.format("%d/%m/%Y"),
                    end_date.format("%d/%m/%Y"),
                    start_week,
                )
            }
        }
        None => {
            if start_week != end_week {
                format!(
                    "{} {} (semaines {} à {})",
                    name,
                    index + 1,
                    start_week,
                    end_week,
                )
            } else {
                format!("{} {} (semaine {})", name, index + 1, start_week,)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PanelNumbers, SidebarSection};

    #[test]
    fn sidebar_sections_are_contiguous_and_ordered() {
        let mut seen_sections: Vec<SidebarSection> = Vec::new();
        for panel in PanelNumbers::iter() {
            let section = panel.section();
            if seen_sections.last() != Some(&section) {
                assert!(
                    !seen_sections.contains(&section),
                    "section {section:?} appears non-contiguously in PanelNumbers::iter()"
                );
                seen_sections.push(section);
            }
        }
        assert_eq!(
            seen_sections,
            vec![
                SidebarSection::Colloscope,
                SidebarSection::Constraints,
                SidebarSection::Tools,
            ]
        );
        let titles: Vec<&str> = seen_sections.iter().map(SidebarSection::title).collect();
        assert_eq!(titles, vec!["Colloscope", "Contraintes", "Outils"]);
    }

    #[test]
    fn colloscope_section_comes_first_with_expected_panels() {
        let panels: Vec<PanelNumbers> = PanelNumbers::iter().collect();
        let colloscope_panels: Vec<PanelNumbers> = PanelNumbers::iter()
            .filter(|p| p.section() == SidebarSection::Colloscope)
            .collect();
        assert_eq!(
            colloscope_panels,
            vec![
                PanelNumbers::Colloscope,
                PanelNumbers::ColloscopeStudents,
                PanelNumbers::ColloscopeGroupLists,
                PanelNumbers::GeneralPlanning,
                PanelNumbers::Subjects,
                PanelNumbers::Teachers,
                PanelNumbers::Slots,
                PanelNumbers::WeekPatterns,
            ]
        );
        assert_eq!(
            &panels[..colloscope_panels.len()],
            colloscope_panels.as_slice()
        );

        let tools_panels: Vec<PanelNumbers> = PanelNumbers::iter()
            .filter(|p| p.section() == SidebarSection::Tools)
            .collect();
        assert_eq!(
            tools_panels,
            vec![
                PanelNumbers::Import,
                PanelNumbers::Export,
                PanelNumbers::AdvancedTools,
            ]
        );
    }

    #[test]
    fn planning_subjects_teachers_and_slots_are_advanced_without_auto_reveal() {
        use collomatique_state::InMemoryData;
        use collomatique_state_colloscopes::slots::Slot;
        use collomatique_state_colloscopes::subjects::{
            Subject, SubjectInterrogationParameters, SubjectParameters,
        };
        use collomatique_state_colloscopes::teachers::Teacher;
        use collomatique_state_colloscopes::{
            Data, NewId, Op, PeriodOp, PersonWithContact, SlotOp, SubjectOp, TeacherOp,
        };
        use collomatique_time::{SlotStart, Weekday, WholeMinuteTime};
        use std::collections::BTreeSet;

        let mut data = Data::new();
        let apply = |data: &mut Data, op: Op| -> Option<NewId> {
            let (annotated, new_id) = data.annotate(op);
            data.apply(&annotated).expect("test setup op should apply");
            new_id
        };
        apply(&mut data, Op::Period(PeriodOp::AddFront));
        let Some(NewId::SubjectId(subject_id)) = apply(
            &mut data,
            Op::Subject(SubjectOp::AddAfter(
                None,
                Subject {
                    parameters: SubjectParameters {
                        name: "Maths".into(),
                        interrogation_parameters: Some(SubjectInterrogationParameters::default()),
                    },
                    excluded_periods: BTreeSet::new(),
                    week_pattern: None,
                },
            )),
        ) else {
            panic!("expected SubjectId");
        };
        let Some(NewId::TeacherId(teacher_id)) = apply(
            &mut data,
            Op::Teacher(TeacherOp::Add(Teacher {
                desc: PersonWithContact {
                    firstname: "Alice".into(),
                    surname: "Martin".into(),
                    tel: None,
                    email: None,
                },
                subjects: BTreeSet::from([subject_id]),
            })),
        ) else {
            panic!("expected TeacherId");
        };
        apply(
            &mut data,
            Op::Slot(SlotOp::AddAfter(
                None,
                Slot {
                    subject_id,
                    teacher_id,
                    start_time: SlotStart {
                        weekday: Weekday(chrono::Weekday::Mon),
                        start_time: WholeMinuteTime::new(
                            chrono::NaiveTime::from_hms_opt(14, 0, 0).unwrap(),
                        )
                        .unwrap(),
                    },
                    extra_info: String::new(),
                    week_pattern: None,
                    cost: 0,
                },
            )),
        );

        let params = &data.get_inner_data().params;
        assert!(!params.periods.is_empty());
        assert!(!params.subjects.ordered_subject_list.is_empty());
        assert!(!params.teachers.teacher_map.is_empty());
        assert!(!params.slots.is_empty());

        for panel in [
            PanelNumbers::GeneralPlanning,
            PanelNumbers::Subjects,
            PanelNumbers::Teachers,
            PanelNumbers::Slots,
        ] {
            assert!(panel.is_advanced(), "{panel:?} should be advanced");
            assert!(
                !panel.has_non_default_data(params),
                "{panel:?} must not auto-appear on non-empty document data"
            );
        }
    }

    #[test]
    fn extra_settings_auto_reveals_only_for_per_student_limits() {
        use collomatique_state::InMemoryData;
        use collomatique_state_colloscopes::settings::{Limits, SoftParam};
        use collomatique_state_colloscopes::students::Student;
        use collomatique_state_colloscopes::{
            Data, NewId, Op, PersonWithContact, SettingsOp, StudentOp,
        };
        use std::collections::BTreeSet;

        let mut data = Data::new();
        let apply = |data: &mut Data, op: Op| -> Option<NewId> {
            let (annotated, new_id) = data.annotate(op);
            data.apply(&annotated).expect("test setup op should apply");
            new_id
        };

        let custom_limits = Limits {
            interrogations_per_week_min: None,
            interrogations_per_week_max: Some(SoftParam {
                value: 2,
                soft: false,
            }),
            max_interrogations_per_day: None,
        };

        // Modifying global limits (now edited in Balancing) must NOT auto-reveal ExtraSettings.
        apply(
            &mut data,
            Op::Settings(SettingsOp::SetGlobal(custom_limits.clone())),
        );
        assert!(
            !PanelNumbers::ExtraSettings.has_non_default_data(&data.get_inner_data().params),
            "ExtraSettings should not auto-reveal when only global limits are customized"
        );

        // Adding a per-student limit MUST auto-reveal ExtraSettings.
        let Some(NewId::StudentId(student_id)) = apply(
            &mut data,
            Op::Student(StudentOp::Add(Student {
                desc: PersonWithContact {
                    firstname: "Jean".into(),
                    surname: "Dupont".into(),
                    tel: None,
                    email: None,
                },
                excluded_periods: BTreeSet::new(),
            })),
        ) else {
            panic!("expected StudentId");
        };
        apply(
            &mut data,
            Op::Settings(SettingsOp::SetStudent(student_id, Some(custom_limits))),
        );
        assert!(
            PanelNumbers::ExtraSettings.has_non_default_data(&data.get_inner_data().params),
            "ExtraSettings should auto-reveal when at least one student has custom limits"
        );
    }

    #[test]
    fn every_sidebar_section_has_at_least_one_non_advanced_panel() {
        for section in [
            SidebarSection::Colloscope,
            SidebarSection::Constraints,
            SidebarSection::Tools,
        ] {
            assert!(
                PanelNumbers::iter().any(|p| p.section() == section && !p.is_advanced()),
                "section {section:?} has no non-advanced panel and would be orphaned in default view"
            );
        }
    }
}
