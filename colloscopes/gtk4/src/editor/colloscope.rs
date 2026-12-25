use gtk::prelude::{
    BoxExt, ButtonExt, GtkWindowExt, ObjectExt, OrientableExt, ToggleButtonExt, WidgetExt,
};
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, RelmWidgetExt,
};
use relm4::{adw, gtk};

use collomatique_ops::{ColloscopeUpdateOp, DisplayConfigUpdateOp};

use crate::editor::build_model::{config_dialog, loading_dialog};
use crate::editor::canvas_zoom::{
    DEFAULT_ZOOM, ZoomControls, clamp_zoom, zoom_step_in, zoom_step_out,
};
use crate::editor::entity_dialogs::DirectEditRequest;
use crate::editor::run_solver;

/// The solver dialog instantiated for the configured colloscope ILP model. The solve path runs
/// on the configured model (with pins/anchors/objectified cross-period constraints), so it is
/// parameterized by [`ConfiguredExtra`]/[`ConfiguredConstraintDesc`] rather than the base model's
/// spaces.
///
/// [`ConfiguredExtra`]: collomatique_constraints_colloscopes::ConfiguredExtra
/// [`ConfiguredConstraintDesc`]: collomatique_constraints_colloscopes::ConfiguredConstraintDesc
type SolverDialog = run_solver::Dialog<
    collomatique_constraints_colloscopes::Var,
    collomatique_constraints_colloscopes::ConfiguredExtra,
    collomatique_constraints_colloscopes::ConfiguredConstraintDesc,
>;

/// Flattened variable of the configured colloscope model (the solve path's ILP variable).
type ConfiguredInternalVar = collomatique_constraints_colloscopes::InternalVar<
    collomatique_constraints_colloscopes::Var,
    collomatique_constraints_colloscopes::ConfiguredExtra,
>;

const DEBOUNCE_DURATION: std::time::Duration = std::time::Duration::from_millis(500);

/// The model-configuration dialog instantiated for the solve path: its extension slot holds the
/// conductor-strategy widgets, so the dialog hands back a strategy alongside the [`SolveConfig`].
///
/// [`SolveConfig`]: collomatique_constraints_colloscopes::SolveConfig
type ConfigDialog = config_dialog::Dialog<run_solver::strategy_extension::Extension>;

mod appearance_dialog;
mod blame_dialog;
mod colloscope_display;
mod popovers;

pub(crate) use colloscope_display::{
    Rgb, build_subjects_list_popover_sync_data, format_subject_interrogation_summary,
    visible_subject_move_targets,
};
pub(crate) use popovers::subject::{
    SubjectAssociationsSummary, SubjectPeriodAssociationItem, SubjectPeriodItem,
};
pub(crate) use popovers::subjects_list;

/// Build the incremental epoch payload from the freshly-built model: every `StudentInGroup` base
/// variable is solved first (epoch 0), then each `GroupInInterrogation` variable is solved in the
/// epoch matching its week (week + 1), so the schedule fills in week by week on top of the fixed
/// group assignment. Base variables absent from the map fall into the strategy's final epoch.
fn build_incremental_payload(
    model: &collomatique_constraints_colloscopes::ConfiguredColloscopeModel,
) -> collomatique_strategies::ConductorPayload<collomatique_constraints_colloscopes::Var> {
    let epochs = collomatique_constraints_colloscopes::build_incremental_epochs(model);
    collomatique_strategies::ConductorPayload {
        incremental: collomatique_strategies::IncrementalPayload { epochs },
    }
}

#[derive(Debug)]
pub enum ColloscopeInput {
    Update(
        collomatique_state_colloscopes::colloscope_params::Parameters,
        collomatique_state_colloscopes::colloscopes::Colloscope,
        collomatique_state_colloscopes::display_config::DisplayConfig,
    ),
    ToggleFreezeHeaders(bool),
    ZoomIn,
    ZoomOut,
    ZoomReset,
    SetZoom(f64),
    ShowAppearanceDialog,
    AppearanceDialogAccepted(collomatique_ops::DisplayConfigContents),
    UpdateOp(collomatique_ops::UpdateOp),
    DirectEdit(DirectEditRequest),
    OpenGroupListsAssociations,
    OpenGeneralPlanning,
    OpenSubjects,
    OpenTeachers,
    OpenSlots,

    SolveColloscopeClicked,
    ResetSolveConfig,
    ConductorConfigAccepted(
        collomatique_constraints_colloscopes::SolveConfig,
        collomatique_strategies::ConductorStrategy,
        collomatique_state_colloscopes::colloscope_params::Parameters,
    ),
    ConductorConfigCancelled,
    /// The model build was abandoned from the loading dialog.
    ModelBuildCancelled,
    ModelBuilt(
        collomatique_constraints_colloscopes::ConfiguredColloscopeModel,
        collomatique_state_colloscopes::colloscope_params::Parameters,
        loading_dialog::FixedGroupLists,
    ),
    SolveResult(SolveId, collomatique_ilp::ConfigData<ConfiguredInternalVar>),
    /// A new incumbent in one solver window, sent eagerly (not an import): decoded
    /// and cached so that window's import-button redundancy can be judged against
    /// the document.
    SolverIncumbent(SolveId, collomatique_ilp::ConfigData<ConfiguredInternalVar>),
    /// The editor's answer to the install a solver window asked for: forwarded to
    /// that window so it can close (accept landed) or complain. The window may
    /// have closed while the answer was in flight.
    SolverInstallOutcome(SolveId, Result<(), String>),
    /// A solver window closed: its solve is over and no further `SolveResult`
    /// can come from it.
    SolverClosed(SolveId),
    EraseColloscopeClicked,

    ShowBlamedConstraints,
    /// Text for the debug view. *Every* debug line goes through here — phase
    /// headers included — so that the single input queue is what orders them:
    /// sending a header straight to the dialog would let it overtake log lines
    /// still queued from the phase that just ended.
    DebugLog(String),
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

type FixedGroupListPlacements = std::collections::BTreeMap<
    collomatique_state_colloscopes::GroupListId,
    std::collections::BTreeMap<collomatique_state_colloscopes::StudentId, u32>,
>;

#[derive(Debug)]
pub enum ColloscopeCommandOutput {
    DebounceElapsed,
    IlpProblemComputed {
        env: collomatique_state_colloscopes::colloscope_params::Parameters,
        fixed_group_lists: FixedGroupListPlacements,
        result: Result<collomatique_constraints_colloscopes::ColloscopeModel, String>,
    },
    /// `None` when the reconstruction was killed because its data went stale:
    /// there is nothing to store, and the choke point relaunches from the
    /// current data.
    IlpReprComputed(Option<IlpRepr>),
}

#[derive(Debug)]
pub enum ColloscopeOutput {
    UpdateOp(collomatique_ops::UpdateOp),
    DirectEdit(DirectEditRequest),
    OpenGroupListsAssociations,
    OpenGeneralPlanning,
    OpenSubjects,
    OpenTeachers,
    OpenSlots,
    NewColloscope(
        SolveId,
        collomatique_state_colloscopes::colloscopes::Colloscope,
    ),
    UpdateIlpProblem(Option<std::sync::Arc<IlpProblem>>),
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

/// The ILP problem together with the parameters needed to rebuild a colloscope
/// from a solver solution. Built on a debounce and handed to the solver dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IlpProblem {
    env: collomatique_state_colloscopes::colloscope_params::Parameters,
    fixed_group_lists: FixedGroupListPlacements,
    problem: collomatique_constraints_colloscopes::ColloscopeModel,
}

impl IlpProblem {
    pub fn inner(&self) -> &collomatique_constraints_colloscopes::IlpInnerProblem {
        self.problem.problem()
    }
}

/// The verification result for a given colloscope under a given ILP problem:
/// the colloscope it was computed for, together with the warnings it raised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IlpRepr {
    colloscope: collomatique_state_colloscopes::colloscopes::Colloscope,
    /// `Err` when the reconstruction itself failed (the subprocess crashed or
    /// could not be spawned). Stored like a success, so the choke point does not
    /// retry it in a loop; it is retried when the colloscope changes.
    warnings: Result<Vec<(collomatique_constraints_colloscopes::SeverityLevel, String)>, String>,
}

/// Shared control block for the in-flight reconstruction subprocess, held by the
/// component (main thread) and by the worker closure that drives the solve.
struct ReprControl {
    /// Raised by the component to abort. Checked by the worker closure around
    /// spawning, and by both log callbacks so that the output of a child being
    /// torn down does not land in the middle of the next run.
    ///
    /// Kept out of the mutex on purpose: the log callback runs on the worker's
    /// reader thread and must never block on a lock the killing thread holds
    /// while dropping the handle.
    killed: std::sync::atomic::AtomicBool,
    /// The handle, once spawned. Held only for its `Drop`: clearing this kills
    /// the child, which is how the kill is carried out.
    subprocess: std::sync::Mutex<Option<collomatique_subprocesses::SolverSubprocess>>,
}

impl ReprControl {
    fn new() -> Self {
        ReprControl {
            killed: std::sync::atomic::AtomicBool::new(false),
            subprocess: std::sync::Mutex::new(None),
        }
    }

    fn is_killed(&self) -> bool {
        self.killed.load(std::sync::atomic::Ordering::Acquire)
    }
}

/// The computation data we currently have (as opposed to the data in flight).
///
/// Building the ILP model either failed (`BuildFailed`, e.g. a database error)
/// or succeeded (`Built`); in the latter case we may additionally have verified
/// the current colloscope into an [`IlpRepr`]. Every variant retains the `env`
/// it was computed from so its staleness can be checked against the latest
/// `Update`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComputationArtifact {
    BuildFailed {
        env: collomatique_state_colloscopes::colloscope_params::Parameters,
        fixed_group_lists: FixedGroupListPlacements,
        message: String,
    },
    Built {
        /// Shared, never mutated once built: cloning the handle is what lets the
        /// verification worker and the children notifications borrow the model
        /// without deep-copying it on the main thread.
        ilp_problem: std::sync::Arc<IlpProblem>,
        ilp_repr: Option<IlpRepr>,
    },
}

impl ComputationArtifact {
    /// The parameters this artifact was computed from.
    fn env(&self) -> &collomatique_state_colloscopes::colloscope_params::Parameters {
        match self {
            ComputationArtifact::BuildFailed { env, .. } => env,
            ComputationArtifact::Built { ilp_problem, .. } => &ilp_problem.env,
        }
    }

    /// The fixed group-list placements this artifact was computed from.
    fn fixed_group_lists(&self) -> &FixedGroupListPlacements {
        match self {
            ComputationArtifact::BuildFailed {
                fixed_group_lists, ..
            } => fixed_group_lists,
            ComputationArtifact::Built { ilp_problem, .. } => &ilp_problem.fixed_group_lists,
        }
    }
}

/// Which computation, if any, is currently in flight. Collomatique never runs
/// two computations at once. `IlpProblem` runs in-process and is not cancelable
/// (a stale result is dropped at the boundary); `IlpRepr` solves in a
/// subprocess, which is killed as soon as its data goes stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InflightComputation {
    None,
    IlpProblem,
    IlpRepr,
}

/// What is currently in flight: a debounce timer, a computation, or both.
#[derive(Debug, Clone, Copy)]
pub struct InflightCommand {
    debouncing: bool,
    computation: InflightComputation,
}

/// Names one launched solve — and its window — for the round trip through the
/// editor: `NewColloscope` carries it out, `SolverInstallOutcome` echoes it back.
/// Minted from a monotonic counter, never reused; the number also tells the
/// windows' default titles apart (the first launch keeps the plain name).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SolveId(u64);

/// One open solver window and the per-solve state that rides with it. Lives from
/// `ModelBuilt` to `SolverClosed`; dropping it kills the solve subprocess (the
/// dialog's runtime owns the handle), but the root window must be destroyed
/// explicitly first — GTK keeps undestroyed toplevels alive forever.
struct SolveInstance {
    dialog: Controller<SolverDialog>,
    /// The `Parameters` snapshot this solve's model was built from. Every config
    /// coming back from this window decodes against it — the document (and the
    /// computation artifact with it) may have changed while the window was open.
    env: collomatique_state_colloscopes::colloscope_params::Parameters,
    /// Fixed group-list placements pinned when this solve's model was built.
    fixed_group_lists: loading_dialog::FixedGroupLists,
    /// The colloscope this solve's incumbent decodes to, refreshed on every
    /// `SolverIncumbent`: what an import from this window would install right now.
    /// `None` while there is no incumbent or when it does not decode. Compared
    /// against the document on every `Update` to gray the window's import button
    /// when importing would change nothing.
    incumbent: Option<collomatique_state_colloscopes::colloscopes::Colloscope>,
}

pub struct Colloscope {
    params: collomatique_state_colloscopes::colloscope_params::Parameters,
    colloscope: collomatique_state_colloscopes::colloscopes::Colloscope,
    display_config: collomatique_state_colloscopes::display_config::DisplayConfig,
    freeze_headers: bool,
    zoom: f64,
    zoom_controls: ZoomControls,

    appearance_dialog: Controller<appearance_dialog::Dialog>,
    colloscope_display: Controller<colloscope_display::Display>,
    blame_dialog: Controller<blame_dialog::Dialog>,
    config_dialog: Controller<ConfigDialog>,
    loading_dialog: Controller<loading_dialog::Dialog>,
    /// The last-validated solve configuration, kept so the config dialog reopens pre-primed
    /// instead of resetting every time.
    solve_config: collomatique_constraints_colloscopes::SolveConfig,
    /// The last-validated conductor strategy, bolted onto the solve request by this UI (the
    /// modelization-only [`collomatique_constraints_colloscopes::SolveConfig`] does not carry
    /// it). Defaults to the parallel strategy.
    strategy: collomatique_strategies::ConductorStrategy,

    // The instant of the last `Update` signal, used to debounce recomputation.
    last_update: Option<std::time::Instant>,
    // The latest finished computation data: the best data available apart from
    // any in-flight computation. It may lag behind `params`/`colloscope`, but it
    // is never surfaced while stale — `inflight_cmd.debouncing` stays `true`
    // whenever it could be, and `check_state_and_launch_computation` reconciles
    // it against the latest `Update` (rebuilding as needed).
    computation_artifact: Option<ComputationArtifact>,
    // What is currently in flight (debounce timer and/or a computation).
    inflight_cmd: InflightCommand,
    // Control block for the in-flight reconstruction subprocess, if any.
    repr_ctl: Option<std::sync::Arc<ReprControl>>,
    /// The open solver windows, one per launched solve. An entry lives from
    /// `ModelBuilt` to `SolverClosed`.
    solves: std::collections::BTreeMap<SolveId, SolveInstance>,
    /// Feeds `SolveId`s and the numbered default window titles. Starts at 1,
    /// increments on every launch, never resets — two open windows must never
    /// share a number, even across documents.
    next_solve_id: u64,
}

impl Colloscope {
    /// Whether nothing is in flight: results (if any) may now be displayed.
    fn is_settled(&self) -> bool {
        self.last_update.is_some()
            && !self.inflight_cmd.debouncing
            && self.inflight_cmd.computation == InflightComputation::None
    }

    /// The warnings to display, available only once the computation is settled
    /// on a successfully-built problem with a verified colloscope.
    fn settled_warnings(
        &self,
    ) -> Option<&Vec<(collomatique_constraints_colloscopes::SeverityLevel, String)>> {
        if !self.is_settled() {
            return None;
        }
        match &self.computation_artifact {
            Some(ComputationArtifact::Built {
                ilp_repr: Some(ilp_repr),
                ..
            }) => ilp_repr.warnings.as_ref().ok(),
            _ => None,
        }
    }

    /// The ILP problem, available for solving/exporting. Relies on the invariant
    /// upheld by `check_state_and_launch_computation`: `debouncing` stays `true`
    /// whenever the artifact could be stale (including while a leftover
    /// computation blocks the slot), so `!debouncing && computation != IlpProblem`
    /// implies the built problem is consistent with the latest `Update`.
    fn get_ilp_problem(&self) -> Option<&std::sync::Arc<IlpProblem>> {
        if self.inflight_cmd.debouncing
            || self.inflight_cmd.computation == InflightComputation::IlpProblem
        {
            return None;
        }
        match &self.computation_artifact {
            Some(ComputationArtifact::Built { ilp_problem, .. }) => Some(ilp_problem),
            _ => None,
        }
    }

    /// Decode a config handed over by a solver window against the env pinned for
    /// that solve. `None` when the config does not form a colloscope (the
    /// engine's bug, reported — or not — as the caller sees fit).
    fn decode_solver_config(
        env: &collomatique_state_colloscopes::colloscope_params::Parameters,
        fixed_group_lists: &loading_dialog::FixedGroupLists,
        config_data: collomatique_ilp::ConfigData<ConfiguredInternalVar>,
    ) -> Option<collomatique_state_colloscopes::colloscopes::Colloscope> {
        // Drop the non-base variables straight from the config the solver returned,
        // rather than rebuilding and re-checking a full Solution (~100ms on the UI
        // thread) only to throw it away and keep the base values. The solved config
        // is over the *configured* model's variables, so strip to base variables
        // directly (the base export model's extra space no longer matches).
        let base_config = config_data.filter_transmute(|var| match var {
            collomatique_constraints_colloscopes::InternalVar::Base(b) => Some(b.clone()),
            _ => None,
        });
        collomatique_constraints_colloscopes::convert::build_colloscope(
            env,
            &base_config,
            fixed_group_lists,
        )
    }

    /// Tell one solver window whether importing would change anything: redundant
    /// exactly when its decoded incumbent equals the document's colloscope.
    /// `InstallColloscope` replaces the colloscope wholesale and both sides are in
    /// canonical sparse form, so plain equality is the precise criterion.
    fn push_import_redundancy(
        instance: &SolveInstance,
        colloscope: &collomatique_state_colloscopes::colloscopes::Colloscope,
    ) {
        let redundant = instance
            .incumbent
            .as_ref()
            .is_some_and(|incumbent| incumbent == colloscope);
        instance
            .dialog
            .sender()
            .send(run_solver::DialogInput::SetImportRedundant(redundant))
            .unwrap();
    }

    fn is_debouncing(&self) -> bool {
        // Before the first `Update` there is no data yet: keep the startup
        // spinner up until the first parameters arrive.
        self.inflight_cmd.debouncing || self.last_update.is_none()
    }

    fn is_constructing_constraints(&self) -> bool {
        !self.inflight_cmd.debouncing
            && self.inflight_cmd.computation == InflightComputation::IlpProblem
    }

    fn is_rebuilding_warnings(&self) -> bool {
        !self.inflight_cmd.debouncing
            && self.inflight_cmd.computation == InflightComputation::IlpRepr
    }

    fn has_warnings(&self) -> bool {
        match self.settled_warnings() {
            Some(warnings) => !warnings.is_empty(),
            None => false,
        }
    }

    fn has_evaluation_error(&self) -> bool {
        self.is_settled()
            && match &self.computation_artifact {
                Some(ComputationArtifact::BuildFailed { .. }) => true,
                Some(ComputationArtifact::Built {
                    ilp_repr: Some(ilp_repr),
                    ..
                }) => ilp_repr.warnings.is_err(),
                _ => false,
            }
    }

    /// Which of the two failures the error label reports: building the model
    /// (`BuildFailed`) or verifying the colloscope against it.
    fn evaluation_error_text(&self) -> &'static str {
        match &self.computation_artifact {
            Some(ComputationArtifact::Built {
                ilp_repr: Some(ilp_repr),
                ..
            }) if ilp_repr.warnings.is_err() => "Erreur de vérification",
            _ => "Erreur de base de données",
        }
    }

    fn has_success(&self) -> bool {
        match self.settled_warnings() {
            Some(warnings) => warnings.is_empty(),
            None => false,
        }
    }

    fn generate_warning_text(&self) -> String {
        match self.settled_warnings() {
            Some(warnings) => match warnings.len() {
                1 => "1 problème".into(),
                n => format!("{n} problèmes"),
            },
            None => String::new(),
        }
    }

    fn first_week_menu_tooltip(&self) -> String {
        match &self.params.periods.first_week {
            Some(date) => format!(
                "Début actuel : lundi {} · Cliquer pour modifier ou effacer",
                date.monday().format("%d/%m/%Y")
            ),
            None => "Définir la date de début de la première semaine du planning".into(),
        }
    }

    fn erase_colloscope_tooltip(&self) -> &'static str {
        if self.colloscope.are_interrogations_empty() {
            "Le colloscope est déjà vide"
        } else {
            "Effacer toutes les affectations du colloscope"
        }
    }

    fn worst_severity_level(&self) -> Option<collomatique_constraints_colloscopes::SeverityLevel> {
        match self.settled_warnings() {
            Some(warnings) => warnings.first().map(|(s, _)| *s),
            None => None,
        }
    }

    fn warning_icon_name(&self) -> &'static str {
        use collomatique_constraints_colloscopes::SeverityLevel;
        match self.worst_severity_level() {
            Some(SeverityLevel::Infeasibility) => "computer-fail-symbolic",
            Some(SeverityLevel::Structural | SeverityLevel::Quality) => "dialog-error-symbolic",
            Some(SeverityLevel::Progressive) => "dialog-warning-symbolic",
            Some(SeverityLevel::Preference) => "dialog-information-symbolic",
            None => "dialog-warning-symbolic",
        }
    }

    /// Whether the document has at least one week and one subject with
    /// interrogations (used to gate the solver/verification controls on an
    /// otherwise empty document).
    fn has_colloscope_grid(&self) -> bool {
        !self.params.periods.is_empty()
            && self.params.count_weeks() > 0
            && self
                .params
                .subjects
                .ordered_subject_list
                .iter()
                .any(|(_, s)| s.parameters.interrogation_parameters.is_some())
    }

    fn has_group_lists(&self) -> bool {
        !self.params.group_lists.group_list_map.is_empty()
    }

    fn warning_css_class(&self) -> &'static str {
        use collomatique_constraints_colloscopes::SeverityLevel;
        match self.worst_severity_level() {
            Some(
                SeverityLevel::Infeasibility | SeverityLevel::Structural | SeverityLevel::Quality,
            ) => "error",
            _ => "warning",
        }
    }
}

#[relm4::component(pub)]
impl Component for Colloscope {
    type Input = ColloscopeInput;
    type Output = ColloscopeOutput;
    type Init = ();
    type CommandOutput = ColloscopeCommandOutput;

    view! {
        #[root]
        gtk::Box {
            set_hexpand: true,
            set_vexpand: true,
            set_orientation: gtk::Orientation::Vertical,
            set_margin_top: 16,
            set_margin_bottom: 16,
            set_margin_start: 18,
            set_margin_end: 18,
            set_spacing: 12,
            gtk::Box {
                set_hexpand: true,
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 8,
                set_valign: gtk::Align::Center,
                gtk::Label {
                    add_css_class: "title-3",
                    set_halign: gtk::Align::Start,
                    set_valign: gtk::Align::Center,
                    set_label: "Colloscope",
                },
                #[name(add_menu_button)]
                gtk::MenuButton {
                    set_icon_name: "list-add-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    set_tooltip_text: Some("Ajouter…"),
                    #[wrap(Some)]
                    set_popover = &gtk::Popover {
                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,
                            set_margin_top: 6,
                            set_margin_bottom: 6,
                            set_margin_start: 6,
                            set_margin_end: 6,

                            #[name(add_period_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                set_hexpand: true,
                                set_tooltip_text: Some(
                                    "Ajouter une nouvelle période à la fin du planning",
                                ),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,

                                    gtk::Image {
                                        set_icon_name: Some("x-office-calendar-symbolic"),
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Nouvelle période…",
                                    },
                                },
                            },

                            #[name(add_subject_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                set_hexpand: true,
                                set_tooltip_text: Some("Ajouter une nouvelle matière"),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,

                                    gtk::Image {
                                        set_icon_name: Some("accessories-dictionary-symbolic"),
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Nouvelle matière…",
                                    },
                                },
                            },

                            #[name(add_teacher_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                set_hexpand: true,
                                set_tooltip_text: Some("Ajouter un nouveau colleur"),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,

                                    gtk::Image {
                                        set_icon_name: Some("avatar-default-symbolic"),
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Nouveau colleur…",
                                    },
                                },
                            },
                        },
                    },
                },
                gtk::ToggleButton {
                    set_active: true,
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_icon_name: if model.freeze_headers {
                        "changes-prevent-symbolic"
                    } else {
                        "changes-allow-symbolic"
                    },
                    #[watch]
                    set_tooltip_text: Some(if model.freeze_headers {
                        "Volets figés : cliquer pour déverrouiller les en-têtes et les colonnes de gauche"
                    } else {
                        "Volets libres : cliquer pour figer les en-têtes et les colonnes de gauche"
                    }),
                    connect_toggled[sender] => move |btn| {
                        sender.input(ColloscopeInput::ToggleFreezeHeaders(btn.is_active()));
                    },
                },
                #[local_ref]
                zoom_controls_box -> gtk::Box {},
                #[name(options_menu_button)]
                gtk::MenuButton {
                    set_icon_name: "view-more-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    set_tooltip_text: Some("Options du colloscope"),
                    #[wrap(Some)]
                    set_popover = &gtk::Popover {
                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,
                            set_margin_top: 6,
                            set_margin_bottom: 6,
                            set_margin_start: 6,
                            set_margin_end: 6,
                            set_width_request: 260,

                            #[name(first_week_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                set_hexpand: true,
                                #[watch]
                                set_tooltip_text: Some(&model.first_week_menu_tooltip()),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,

                                    gtk::Image {
                                        set_icon_name: Some("x-office-calendar-symbolic"),
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Première semaine du planning…",
                                    },
                                },
                            },

                            #[name(appearance_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                set_hexpand: true,
                                set_tooltip_text: Some(
                                    "Configurer les couleurs et l'apparence du colloscope",
                                ),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,

                                    gtk::Image {
                                        set_icon_name: Some("applications-graphics-symbolic"),
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Apparence du colloscope…",
                                    },
                                },
                            },

                            gtk::Separator {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_margin_top: 4,
                                set_margin_bottom: 4,
                            },

                            #[name(configure_periods_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                set_hexpand: true,
                                set_tooltip_text: Some("Ouvrir le panneau Planning général"),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,

                                    gtk::Image {
                                        set_icon_name: Some("x-office-calendar-symbolic"),
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Configurer les périodes",
                                    },
                                },
                            },

                            #[name(configure_subjects_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                set_hexpand: true,
                                set_tooltip_text: Some("Ouvrir le panneau Matières"),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,

                                    gtk::Image {
                                        set_icon_name: Some("accessories-dictionary-symbolic"),
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Configurer les matières",
                                    },
                                },
                            },

                            #[name(configure_teachers_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                set_hexpand: true,
                                set_tooltip_text: Some("Ouvrir le panneau Colleurs"),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,

                                    gtk::Image {
                                        set_icon_name: Some("avatar-default-symbolic"),
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Configurer les colleurs",
                                    },
                                },
                            },

                            #[name(configure_slots_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                set_hexpand: true,
                                set_tooltip_text: Some("Ouvrir le panneau Créneaux de colle"),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,

                                    gtk::Image {
                                        set_icon_name: Some("preferences-system-time-symbolic"),
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Configurer les créneaux",
                                    },
                                },
                            },

                            gtk::Separator {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_margin_top: 4,
                                set_margin_bottom: 4,
                            },

                            #[name(erase_colloscope_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                add_css_class: "error",
                                set_hexpand: true,
                                #[watch]
                                set_sensitive: !model.colloscope.are_interrogations_empty(),
                                #[watch]
                                set_tooltip_text: Some(model.erase_colloscope_tooltip()),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,

                                    gtk::Image {
                                        set_icon_name: Some("edit-delete-symbolic"),
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Effacer le colloscope",
                                    },
                                },
                            },
                        },
                    },
                },
                gtk::Box {
                    set_hexpand: true,
                    set_orientation: gtk::Orientation::Horizontal,
                },
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 8,
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_visible: model.has_colloscope_grid() || model.has_group_lists(),
                    gtk::Button {
                        add_css_class: "flat",
                        set_valign: gtk::Align::Center,
                        set_tooltip: "Afficher le détail de la vérification du colloscope",
                        connect_clicked => ColloscopeInput::ShowBlamedConstraints,
                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_valign: gtk::Align::Center,
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 6,
                                set_valign: gtk::Align::Center,
                                #[watch]
                                set_visible: model.is_debouncing(),
                                adw::Spinner {
                                    set_valign: gtk::Align::Center,
                                },
                                gtk::Label {
                                    add_css_class: "caption",
                                    add_css_class: "dimmed",
                                    set_label: "En attente des données…",
                                },
                            },
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 6,
                                set_valign: gtk::Align::Center,
                                #[watch]
                                set_visible: model.is_constructing_constraints(),
                                adw::Spinner {
                                    set_valign: gtk::Align::Center,
                                },
                                gtk::Label {
                                    add_css_class: "caption",
                                    add_css_class: "dimmed",
                                    set_label: "Construction des contraintes…",
                                },
                            },
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 6,
                                set_valign: gtk::Align::Center,
                                #[watch]
                                set_visible: model.is_rebuilding_warnings(),
                                adw::Spinner {
                                    set_valign: gtk::Align::Center,
                                },
                                gtk::Label {
                                    add_css_class: "caption",
                                    add_css_class: "dimmed",
                                    set_label: "Vérification du colloscope…",
                                },
                            },
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 6,
                                set_valign: gtk::Align::Center,
                                add_css_class: "success",
                                #[watch]
                                set_visible: model.has_success(),
                                gtk::Image {
                                    set_icon_name: Some("object-select-symbolic"),
                                },
                                gtk::Label {
                                    add_css_class: "caption",
                                    add_css_class: "heading",
                                    set_label: "Colloscope valide",
                                },
                            },
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 6,
                                set_valign: gtk::Align::Center,
                                add_css_class: "error",
                                #[watch]
                                set_visible: model.has_evaluation_error(),
                                gtk::Image {
                                    set_icon_name: Some("dialog-error-symbolic"),
                                },
                                gtk::Label {
                                    add_css_class: "caption",
                                    add_css_class: "heading",
                                    set_use_markup: false,
                                    #[watch]
                                    set_label: model.evaluation_error_text(),
                                },
                            },
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 6,
                                set_valign: gtk::Align::Center,
                                #[watch]
                                remove_css_class: "error",
                                #[watch]
                                remove_css_class: "warning",
                                #[watch]
                                add_css_class: model.warning_css_class(),
                                #[watch]
                                set_visible: model.has_warnings(),
                                gtk::Image {
                                    #[watch]
                                    set_icon_name: Some(model.warning_icon_name()),
                                },
                                gtk::Label {
                                    add_css_class: "caption",
                                    add_css_class: "heading",
                                    add_css_class: "numeric",
                                    set_use_markup: false,
                                    #[watch]
                                    set_label: &model.generate_warning_text(),
                                },
                            },
                        },
                    },
                    gtk::Button {
                        add_css_class: "suggested-action",
                        set_valign: gtk::Align::Center,
                        set_tooltip_text: Some(
                            "Lancer le solveur pour générer automatiquement le colloscope",
                        ),
                        adw::ButtonContent {
                            set_icon_name: "system-run-symbolic",
                            set_label: "Générer automatiquement",
                        },
                        connect_clicked => ColloscopeInput::SolveColloscopeClicked,
                    },
                },
            },
            #[local_ref]
            colloscope_display_box -> gtk::Box {
                set_hexpand: true,
                set_vexpand: true,
            },
        }
    }

    fn init(
        _: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let appearance_dialog = appearance_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                appearance_dialog::DialogOutput::Accepted(contents) => {
                    ColloscopeInput::AppearanceDialogAccepted(contents)
                }
                appearance_dialog::DialogOutput::PresentParent => ColloscopeInput::PresentParent,
            });

        let colloscope_display = colloscope_display::Display::builder().launch(()).forward(
            sender.input_sender(),
            |msg| match msg {
                colloscope_display::DisplayOutput::UpdateOp(op) => ColloscopeInput::UpdateOp(op),
                colloscope_display::DisplayOutput::DirectEdit(req) => {
                    ColloscopeInput::DirectEdit(req)
                }
                colloscope_display::DisplayOutput::ZoomChanged(z) => ColloscopeInput::SetZoom(z),
                colloscope_display::DisplayOutput::OpenGroupListsAssociations => {
                    ColloscopeInput::OpenGroupListsAssociations
                }
                colloscope_display::DisplayOutput::OpenGeneralPlanning => {
                    ColloscopeInput::OpenGeneralPlanning
                }
                colloscope_display::DisplayOutput::OpenSubjects => ColloscopeInput::OpenSubjects,
                colloscope_display::DisplayOutput::OpenTeachers => ColloscopeInput::OpenTeachers,
                colloscope_display::DisplayOutput::OpenSlots => ColloscopeInput::OpenSlots,
            },
        );

        let blame_dialog = blame_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                blame_dialog::DialogOutput::PresentParent => ColloscopeInput::PresentParent,
            });

        let config_dialog = ConfigDialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                config_dialog::DialogOutput::Accepted(config, strategy, params) => {
                    ColloscopeInput::ConductorConfigAccepted(config, strategy, params)
                }
                config_dialog::DialogOutput::Cancelled => ColloscopeInput::ConductorConfigCancelled,
                config_dialog::DialogOutput::PresentParent => ColloscopeInput::PresentParent,
            });

        let loading_dialog = loading_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                loading_dialog::DialogOutput::ModelReady(model, env, fixed_group_lists) => {
                    ColloscopeInput::ModelBuilt(model, env, fixed_group_lists)
                }
                loading_dialog::DialogOutput::Cancelled => ColloscopeInput::ModelBuildCancelled,
                loading_dialog::DialogOutput::PresentParent => ColloscopeInput::PresentParent,
            });

        let zoom_controls = ZoomControls::new(
            {
                let input_sender = sender.input_sender().clone();
                move || input_sender.emit(ColloscopeInput::ZoomOut)
            },
            {
                let input_sender = sender.input_sender().clone();
                move || input_sender.emit(ColloscopeInput::ZoomReset)
            },
            {
                let input_sender = sender.input_sender().clone();
                move || input_sender.emit(ColloscopeInput::ZoomIn)
            },
        );

        let model = Colloscope {
            params: collomatique_state_colloscopes::colloscope_params::Parameters::default(),
            colloscope: collomatique_state_colloscopes::colloscopes::Colloscope::default(),
            display_config: collomatique_state_colloscopes::display_config::DisplayConfig::default(
            ),
            freeze_headers: true,
            zoom: DEFAULT_ZOOM,
            zoom_controls,
            appearance_dialog,
            colloscope_display,
            blame_dialog,
            config_dialog,
            loading_dialog,
            solve_config: collomatique_constraints_colloscopes::SolveConfig::default(),
            strategy: collomatique_strategies::ConductorStrategy::with_parallelism_defaults(),
            last_update: None,
            computation_artifact: None,
            inflight_cmd: InflightCommand {
                debouncing: false,
                computation: InflightComputation::None,
            },
            repr_ctl: None,
            solves: std::collections::BTreeMap::new(),
            next_solve_id: 1,
        };

        let zoom_controls_box = model.zoom_controls.widget();
        let colloscope_display_box = model.colloscope_display.widget();
        let widgets = view_output!();

        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.add_menu_button.downgrade();
            widgets.add_period_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeInput::DirectEdit(DirectEditRequest::AddPeriod));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.add_menu_button.downgrade();
            widgets.add_subject_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeInput::DirectEdit(DirectEditRequest::AddSubject));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.add_menu_button.downgrade();
            widgets.add_teacher_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeInput::DirectEdit(DirectEditRequest::AddTeacher));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.configure_periods_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeInput::OpenGeneralPlanning);
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.configure_subjects_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeInput::OpenSubjects);
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.configure_teachers_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeInput::OpenTeachers);
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.configure_slots_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeInput::OpenSlots);
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.first_week_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeInput::DirectEdit(
                    DirectEditRequest::EditFirstWeek,
                ));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.appearance_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeInput::ShowAppearanceDialog);
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.erase_colloscope_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeInput::EraseColloscopeClicked);
            });
        }

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            ColloscopeInput::Update(params, colloscope, display_config) => {
                let model_data_changed = params != self.params
                    || colloscope != self.colloscope
                    || self.last_update.is_none();
                let display_changed = model_data_changed || display_config != self.display_config;

                // An unkilled in-flight reconstruction was launched from the
                // current `params`/`colloscope`, so comparing before overwriting
                // tells us whether it just went stale. If it did, kill it now
                // instead of letting CBC run to completion in the subprocess.
                if self.inflight_cmd.computation == InflightComputation::IlpRepr
                    && (params != self.params || colloscope != self.colloscope)
                {
                    self.kill_inflight_repr(&sender);
                }

                self.params = params;
                self.colloscope = colloscope;
                self.display_config = display_config;

                if model_data_changed {
                    self.last_update = Some(std::time::Instant::now());

                    // The redundancy of an import depends on the document: re-judge it on every
                    // change, for each window holding a cached incumbent. (With no incumbent the
                    // flag is already `false` — `Run` reset it, or the last push said so.)
                    for instance in self.solves.values() {
                        if instance.incumbent.is_some() {
                            Self::push_import_redundancy(instance, &self.colloscope);
                        }
                    }

                    // (Re)arm the debounce so the UI shows "En attente des données...".
                    // The debounce timer, when it fires, drives the choke point; we do
                    // not call it directly here.
                    if !self.inflight_cmd.debouncing {
                        self.launch_debounce(sender.clone());
                    }

                    self.notify_children(&sender);
                }

                if display_changed {
                    self.update_colloscope_display();
                }
            }
            ColloscopeInput::ShowAppearanceDialog => {
                self.appearance_dialog
                    .sender()
                    .send(appearance_dialog::DialogInput::Show(
                        self.display_config.clone(),
                    ))
                    .unwrap();
            }
            ColloscopeInput::AppearanceDialogAccepted(contents) => {
                if collomatique_ops::DisplayConfigContents::from(&self.display_config) == contents {
                    return;
                }
                sender
                    .output(ColloscopeOutput::UpdateOp(
                        collomatique_ops::UpdateOp::DisplayConfig(
                            DisplayConfigUpdateOp::UpdateDisplayConfig(contents),
                        ),
                    ))
                    .unwrap();
            }
            ColloscopeInput::UpdateOp(op) => {
                sender.output(ColloscopeOutput::UpdateOp(op)).unwrap();
            }
            ColloscopeInput::DirectEdit(req) => {
                sender.output(ColloscopeOutput::DirectEdit(req)).unwrap();
            }
            ColloscopeInput::OpenGroupListsAssociations => {
                sender
                    .output(ColloscopeOutput::OpenGroupListsAssociations)
                    .unwrap();
            }
            ColloscopeInput::OpenGeneralPlanning => {
                sender
                    .output(ColloscopeOutput::OpenGeneralPlanning)
                    .unwrap();
            }
            ColloscopeInput::OpenSubjects => {
                sender.output(ColloscopeOutput::OpenSubjects).unwrap();
            }
            ColloscopeInput::OpenTeachers => {
                sender.output(ColloscopeOutput::OpenTeachers).unwrap();
            }
            ColloscopeInput::OpenSlots => {
                sender.output(ColloscopeOutput::OpenSlots).unwrap();
            }
            ColloscopeInput::ToggleFreezeHeaders(frozen) => {
                if self.freeze_headers == frozen {
                    return;
                }
                self.freeze_headers = frozen;
                self.colloscope_display
                    .sender()
                    .send(colloscope_display::DisplayInput::SetFrozen(frozen))
                    .unwrap();
            }
            ColloscopeInput::ZoomIn => {
                let z = zoom_step_in(self.zoom);
                if (z - self.zoom).abs() < 1e-6 {
                    return;
                }
                self.zoom = z;
                self.zoom_controls.set_zoom(z);
                self.colloscope_display
                    .sender()
                    .send(colloscope_display::DisplayInput::SetZoom(z))
                    .unwrap();
            }
            ColloscopeInput::ZoomOut => {
                let z = zoom_step_out(self.zoom);
                if (z - self.zoom).abs() < 1e-6 {
                    return;
                }
                self.zoom = z;
                self.zoom_controls.set_zoom(z);
                self.colloscope_display
                    .sender()
                    .send(colloscope_display::DisplayInput::SetZoom(z))
                    .unwrap();
            }
            ColloscopeInput::ZoomReset => {
                let z = DEFAULT_ZOOM;
                if (z - self.zoom).abs() < 1e-6 {
                    return;
                }
                self.zoom = z;
                self.zoom_controls.set_zoom(z);
                self.colloscope_display
                    .sender()
                    .send(colloscope_display::DisplayInput::SetZoom(z))
                    .unwrap();
            }
            ColloscopeInput::SetZoom(zoom) => {
                let z = clamp_zoom(zoom);
                self.zoom = z;
                self.zoom_controls.set_zoom(z);
            }
            ColloscopeInput::EraseColloscopeClicked => {
                sender
                    .output(ColloscopeOutput::UpdateOp(
                        collomatique_ops::UpdateOp::Colloscope(ColloscopeUpdateOp::EraseColloscope),
                    ))
                    .unwrap();
            }
            ColloscopeInput::SolveColloscopeClicked => {
                // The model is (re)built at solve time from the current parameters, so this no
                // longer depends on the debounce artifact being ready. The configuration chain
                // (this dialog and the model build) is modal, so the built model matches what
                // is on screen when the solve starts; the solve windows themselves are not,
                // which is why the decode env rides with the built model into the instance.
                self.config_dialog
                    .sender()
                    .send(config_dialog::DialogInput::Show(
                        self.solve_config.clone(),
                        self.strategy.clone(),
                        self.params.clone(),
                        self.colloscope.clone(),
                    ))
                    .unwrap();
            }
            ColloscopeInput::ConductorConfigAccepted(config, strategy, params) => {
                // Configuration confirmed: persist the config and strategy so the next solve
                // reopens pre-primed, then build the (possibly refined) model for this solve in
                // the loading dialog, which streams the build log and hands back the model.
                self.solve_config = config.clone();
                self.strategy = strategy;
                self.loading_dialog
                    .sender()
                    .send(loading_dialog::DialogInput::Show(
                        config,
                        params,
                        self.colloscope.clone(),
                    ))
                    .unwrap();
            }
            ColloscopeInput::ModelBuilt(model, env, fixed_group_lists) => {
                // The model has been built: spawn this solve's window, pin the decode env for
                // every import from it, then launch the solver with the stored strategy and
                // the incremental epoch payload.
                let payload = build_incremental_payload(&model);
                let id = SolveId(self.next_solve_id);
                self.next_solve_id += 1;
                // The launch counter numbers the windows apart; the very first one keeps
                // the plain name.
                let title = if id.0 == 1 {
                    "Résolution du colloscope".to_string()
                } else {
                    format!("Résolution du colloscope {}", id.0)
                };
                // No transient parent, unlike every other dialog here: this window is not
                // modal and must be stackable *behind* the main window, so the user can go
                // back to the document while the solve runs. It still comes to the front on
                // its own when the solve starts.
                let dialog = SolverDialog::builder()
                    .launch(run_solver::DialogSettings {
                        title,
                        close_warning:
                            "La résolution en cours sera interrompue. Toute donnée non importée sera perdue."
                                .to_string(),
                    })
                    .forward(sender.input_sender(), move |msg| match msg {
                        run_solver::DialogOutput::NewConfig(config) => {
                            ColloscopeInput::SolveResult(id, config)
                        }
                        run_solver::DialogOutput::NewIncumbent(config) => {
                            ColloscopeInput::SolverIncumbent(id, config)
                        }
                        run_solver::DialogOutput::Closed => ColloscopeInput::SolverClosed(id),
                        run_solver::DialogOutput::PresentParent => ColloscopeInput::PresentParent,
                    });
                dialog
                    .sender()
                    .send(run_solver::DialogInput::Run(
                        self.strategy.clone(),
                        model,
                        payload,
                        // No warm start here: the colloscope solve starts from
                        // whatever the strategies find on their own.
                        None,
                    ))
                    .unwrap();
                self.solves.insert(
                    id,
                    SolveInstance {
                        dialog,
                        env,
                        fixed_group_lists,
                        incumbent: None,
                    },
                );
            }
            ColloscopeInput::ConductorConfigCancelled | ColloscopeInput::ModelBuildCancelled => {
                // The solve was abandoned before it started; nothing to undo.
            }
            ColloscopeInput::ResetSolveConfig => {
                // A new document was loaded; drop the previous file's stored config and strategy
                // back to the defaults so the config dialog reopens on the parallel default.
                self.solve_config = collomatique_constraints_colloscopes::SolveConfig::default();
                self.strategy =
                    collomatique_strategies::ConductorStrategy::with_parallelism_defaults();
            }
            ColloscopeInput::SolveResult(id, config_data) => {
                // Decode against the env pinned when this solve was launched: the document —
                // and the computation artifact with it — may have changed while the non-modal
                // solver window was open. Whether the decoded colloscope still fits the
                // *current* document is the state layer's question, answered by the editor
                // when the install op is applied.
                let instance = self.solves.get(&id).expect(
                    "a solver window emits NewConfig and NewIncumbent before Closed, never after",
                );
                match Self::decode_solver_config(
                    &instance.env,
                    &instance.fixed_group_lists,
                    config_data,
                ) {
                    Some(colloscope) => {
                        sender
                            .output(ColloscopeOutput::NewColloscope(id, colloscope))
                            .unwrap();
                    }
                    // `build_colloscope` only answers `None` for a malformed configuration,
                    // which is the engine's bug and not the user's: said out loud rather than
                    // silently dropped.
                    None => {
                        instance
                            .dialog
                            .sender()
                            .send(run_solver::DialogInput::ImportOutcome(Err(
                                "Le résolveur a renvoyé une solution qui ne forme pas un colloscope."
                                    .to_string(),
                            )))
                            .unwrap();
                    }
                }
            }
            ColloscopeInput::SolverIncumbent(id, config_data) => {
                // Decoded eagerly so every document update can be compared against what an
                // import would install. A config that fails to decode is cached as `None` —
                // never redundant — and the failure itself is only reported if the user
                // actually imports.
                let instance = self.solves.get_mut(&id).expect(
                    "a solver window emits NewConfig and NewIncumbent before Closed, never after",
                );
                instance.incumbent = Self::decode_solver_config(
                    &instance.env,
                    &instance.fixed_group_lists,
                    config_data,
                );
                Self::push_import_redundancy(instance, &self.colloscope);
            }
            ColloscopeInput::SolverInstallOutcome(id, outcome) => {
                // The window may have closed while the editor's answer was in flight (an
                // import, then « Fermer » before the answer lands): the outcome then has
                // nowhere to go, and nothing needs it — the op either landed as a normal
                // undo slot or was rejected without touching the document.
                let Some(instance) = self.solves.get(&id) else {
                    return;
                };
                // The generic dialog knows nothing about colloscopes; the likely story behind
                // a rejected install is told here.
                let outcome = outcome.map_err(|e| {
                    format!(
                        "L'importation de la solution a échoué. Les paramètres du colloscope \
                         ont probablement été modifiés depuis le lancement de la résolution.\n\n\
                         Détail : {e}"
                    )
                });
                instance
                    .dialog
                    .sender()
                    .send(run_solver::DialogInput::ImportOutcome(outcome))
                    .unwrap();
            }
            ColloscopeInput::SolverClosed(id) => {
                // The window emits any final `NewConfig` before `Closed`, so the entry is
                // never removed under a still-queued `SolveResult`. Dropping the controller
                // shuts its runtime down and kills the solve subprocess with it, but GTK
                // keeps an undestroyed toplevel alive forever: destroy the window explicitly.
                // Its transient children (error dialog, close warning, rename window) are
                // destroyed with it.
                let instance = self
                    .solves
                    .remove(&id)
                    .expect("a solver window emits Closed exactly once");
                instance.dialog.widget().destroy();
            }
            ColloscopeInput::ShowBlamedConstraints => {
                self.blame_dialog
                    .sender()
                    .send(blame_dialog::DialogInput::Show)
                    .unwrap();
            }
            ColloscopeInput::DebugLog(line) => {
                self.debug_log(&line);
            }
            ColloscopeInput::PresentParent => {
                sender.output(ColloscopeOutput::PresentParent).unwrap();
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
            ColloscopeCommandOutput::DebounceElapsed => {
                self.inflight_cmd.debouncing = false;
            }
            ColloscopeCommandOutput::IlpProblemComputed {
                env,
                fixed_group_lists,
                result,
            } => {
                self.inflight_cmd.computation = InflightComputation::None;
                // Keep the result only if it still matches the latest `Update`;
                // otherwise discard it (the choke point will rebuild as needed).
                if env == self.params
                    && fixed_group_lists
                        == collomatique_constraints_colloscopes::fixed_all_group_lists(
                            &self.params,
                            &self.colloscope,
                        )
                {
                    self.computation_artifact = Some(match result {
                        Ok(problem) => ComputationArtifact::Built {
                            ilp_problem: std::sync::Arc::new(IlpProblem {
                                env,
                                fixed_group_lists,
                                problem,
                            }),
                            ilp_repr: None,
                        },
                        Err(message) => ComputationArtifact::BuildFailed {
                            env,
                            fixed_group_lists,
                            message,
                        },
                    });
                }
            }
            ColloscopeCommandOutput::IlpReprComputed(repr) => {
                self.inflight_cmd.computation = InflightComputation::None;
                self.repr_ctl = None;
                // `None`: the subprocess was killed as stale — nothing to store,
                // the choke point below relaunches from the current data.
                // Otherwise attach the verification only if the problem is still
                // the one it was computed against and the colloscope still matches.
                if let Some(ilp_repr) = repr
                    && ilp_repr.colloscope == self.colloscope
                    && let Some(ComputationArtifact::Built {
                        ilp_problem,
                        ilp_repr: slot,
                    }) = &mut self.computation_artifact
                    && ilp_problem.env == self.params
                    && ilp_problem.fixed_group_lists
                        == collomatique_constraints_colloscopes::fixed_all_group_lists(
                            &self.params,
                            &self.colloscope,
                        )
                {
                    *slot = Some(ilp_repr);
                }
            }
        }

        self.check_state_and_launch_computation(sender.clone());
        self.notify_children(&sender);
    }
}

impl Colloscope {
    /// (Re)arm the debounce timer. At most one timer exists at a time, so this
    /// must only be called when no timer is already running.
    fn launch_debounce(&mut self, sender: ComponentSender<Self>) {
        assert!(!self.inflight_cmd.debouncing);
        self.inflight_cmd.debouncing = true;

        sender.oneshot_command(async move {
            tokio::time::sleep(DEBOUNCE_DURATION).await;
            ColloscopeCommandOutput::DebounceElapsed
        });
    }

    /// The debug view's sink. Reached only from the [`ColloscopeInput::DebugLog`]
    /// handler, so that the input queue keeps every line in order; everywhere
    /// else, send a `DebugLog` instead of calling this.
    fn debug_log(&self, text: &str) {
        self.blame_dialog
            .sender()
            .send(blame_dialog::DialogInput::DebugAppend(text.to_string()))
            .unwrap();
    }

    /// Kill the in-flight reconstruction subprocess. The computation slot stays
    /// occupied until the worker closure reports back — it returns as soon as
    /// the child dies, because the result channel then disconnects — so the
    /// single-slot invariant is preserved.
    fn kill_inflight_repr(&mut self, sender: &ComponentSender<Self>) {
        if let Some(ctl) = &self.repr_ctl {
            // Raise the flag first: it is what stops the dying child's last
            // lines from reaching the debug view. Clearing the handle then kills
            // the child.
            ctl.killed.store(true, std::sync::atomic::Ordering::Release);
            *ctl.subprocess.lock().unwrap() = None;
            sender.input(ColloscopeInput::DebugLog(
                "— calcul interrompu : données modifiées —\n".to_string(),
            ));
        }
    }

    /// Build the ILP model from the current parameters/colloscope. Requires that
    /// no computation is already in flight.
    fn launch_ilp_problem(&mut self, sender: ComponentSender<Self>) {
        assert!(self.inflight_cmd.computation == InflightComputation::None);
        self.inflight_cmd.computation = InflightComputation::IlpProblem;

        sender.input(ColloscopeInput::DebugLog(
            "\n════════ Construction du modèle ════════\n".to_string(),
        ));

        let params = self.params.clone();
        let colloscope = self.colloscope.clone();
        let fixed_group_lists =
            collomatique_constraints_colloscopes::fixed_all_group_lists(&params, &colloscope);
        let input_sender = sender.input_sender().clone();

        sender.spawn_oneshot_command(move || {
            // `build_model_with_log` already logs one line per bundle plus the
            // timings, so this phase needs no completion line of its own.
            let mut log = |line: &str| {
                input_sender.emit(ColloscopeInput::DebugLog(format!("{line}\n")));
            };
            let result: Result<collomatique_constraints_colloscopes::ColloscopeModel, String> =
                Ok(collomatique_constraints_colloscopes::build_model_with_log(
                    &params,
                    &fixed_group_lists,
                    &mut log,
                ));

            ColloscopeCommandOutput::IlpProblemComputed {
                env: params,
                fixed_group_lists,
                result,
            }
        });
    }

    /// Verify the current colloscope against the built ILP problem, producing the
    /// warnings. Requires no computation in flight and a successfully built
    /// problem in the artifact.
    ///
    /// Reconstructing the missing variable values needs a solver, and CBC cannot
    /// be interrupted in-process, so that step runs in a subprocess through the
    /// usual RPC path: the reconstruction problem is built here, shipped as a
    /// [`collomatique_ilp::ProblemDesc`], and the returned raw solution is mapped
    /// back onto the variable order. The blame itself stays in this process, on
    /// the typed model.
    fn launch_ilp_repr(&mut self, sender: ComponentSender<Self>) {
        assert!(self.inflight_cmd.computation == InflightComputation::None);
        let ilp_problem = match &self.computation_artifact {
            Some(ComputationArtifact::Built { ilp_problem, .. }) => ilp_problem.clone(),
            _ => panic!("launch_ilp_repr requires a built ILP problem"),
        };
        self.inflight_cmd.computation = InflightComputation::IlpRepr;

        let ctl = std::sync::Arc::new(ReprControl::new());
        self.repr_ctl = Some(ctl.clone());

        sender.input(ColloscopeInput::DebugLog(
            "\n════════ Vérification du colloscope ════════\n".to_string(),
        ));

        let colloscope = self.colloscope.clone();
        let input_sender = sender.input_sender().clone();

        sender.spawn_oneshot_command(move || {
            use collomatique_subprocesses::{EngineExe, IlpSolverConfig, SolverSubprocess};

            // Once killed, this run has nothing left to say: its remaining lines
            // would only interleave with the next run's.
            let log = |line: String| {
                if ctl.is_killed() {
                    return;
                }
                input_sender.emit(ColloscopeInput::DebugLog(line));
            };

            // Every line below reports the duration of the step it closes, so
            // the phases add up to the total on the last line.
            let t_start = std::time::Instant::now();
            let fixed_ids: std::collections::BTreeSet<_> =
                ilp_problem.fixed_group_lists.keys().copied().collect();
            let config_data = collomatique_constraints_colloscopes::convert::build_complete_config(
                &ilp_problem.env,
                &colloscope,
                &fixed_ids,
            )
            .expect("colloscope from the document is compatible with its parameters");
            log(format!(
                "Configuration de base construite ({:.2?})\n",
                t_start.elapsed()
            ));

            // Set at the end of the closure, so the work ilp-modeler does *after*
            // it (merging the base and reconstructed values, then building and
            // checking the complete checker configuration) can be timed from out
            // here without a hook inside the crate.
            let closure_end = std::cell::Cell::new(None::<std::time::Instant>);

            let t_prepare = std::time::Instant::now();
            let outcome = ilp_problem
                .problem
                .checker_solution_from_data_with(&config_data, |pb| {
                    let (problem_desc, var_order) = pb.get_desc();
                    // Closes the reconstruction-problem build (inside ilp-modeler)
                    // and its conversion to a `ProblemDesc`.
                    log(format!(
                        "Problème de reconstruction préparé ({:.2?})\n",
                        t_prepare.elapsed()
                    ));
                    let (tx, rx) = std::sync::mpsc::channel();

                    // Never hold the handle's lock across `spawn`: it blocks
                    // until the child connects back, and the kill path (on the
                    // UI thread) must not wait on that. Check, spawn, re-check.
                    if ctl.is_killed() {
                        return None;
                    }
                    let t_spawn = std::time::Instant::now();
                    let log_cb = {
                        let input_sender = input_sender.clone();
                        let ctl = ctl.clone();
                        // The worker reads its child's output with `read_until`,
                        // so each line still carries its own terminator: appending
                        // one here would double-space the whole CBC log. The
                        // prefix is what separates the child's output — CBC's
                        // included — from this process's own lines.
                        move |line: &str| {
                            if ctl.is_killed() {
                                return;
                            }
                            input_sender
                                .emit(ColloscopeInput::DebugLog(format!("[subprocess] {line}")));
                        }
                    };
                    let subprocess = match SolverSubprocess::spawn(
                        &EngineExe::Current,
                        IlpSolverConfig {
                            problem_desc,
                            warm_start: None,
                            // The reconstruction is a feasibility problem with a
                            // trivial objective: CBC finishes quickly, and the
                            // kill path covers the pathological case.
                            time_limit: collomatique_time::TimeLimit::none(),
                            incumbent_time_limit: collomatique_time::TimeLimit::none(),
                            disable_logging: false,
                        },
                        move |result| {
                            let _ = tx.send(result);
                        },
                        // No progress display for this solve; `SolverSubprocess`
                        // answers the cooperative stop protocol on its own, and
                        // our cancellation is the harder kill.
                        |_| {},
                        log_cb,
                    ) {
                        Ok(subprocess) => subprocess,
                        Err(e) => {
                            log(format!("Échec du lancement du sous-processus : {e}\n"));
                            return None;
                        }
                    };
                    // Spawning covers writing the serialized problem out and
                    // waiting for the child to connect back on the RPC channel.
                    // The trailing blank line opens the child's own block.
                    log(format!(
                        "Sous-processus lancé ({:.2?})\n\n",
                        t_spawn.elapsed()
                    ));
                    let t_solve = std::time::Instant::now();
                    {
                        let mut guard = ctl.subprocess.lock().unwrap();
                        if ctl.is_killed() {
                            // Killed while spawning: dropping the fresh handle
                            // here kills the child we just started.
                            return None;
                        }
                        *guard = Some(subprocess);
                    }

                    // Blocks until the result arrives or the worker dies (killed
                    // or crashed): either way the sending half is dropped and
                    // `recv` returns.
                    let received = rx.recv();
                    // Reap the handle whatever happened; killing is idempotent.
                    // This is also why the child's last line is usually cut off:
                    // it dies mid-`println` the moment its result lands here.
                    *ctl.subprocess.lock().unwrap() = None;
                    // The whole round trip, from a launched child to its answer
                    // in hand: the subprocess's own log lines break it down. The
                    // leading blank line closes the child's block.
                    log(format!(
                        "\nRésultat reçu du sous-processus ({:.2?})\n",
                        t_solve.elapsed()
                    ));

                    let result = received.ok()?;
                    let solution = result.solution?;
                    let t_rebuild = std::time::Instant::now();
                    let data = collomatique_ilp::solution_to_config_data(&solution, &var_order);
                    let config = pb.build_config(data).ok()?.into_feasible();
                    log(format!(
                        "Configuration de reconstruction validée ({:.2?})\n",
                        t_rebuild.elapsed()
                    ));
                    closure_end.set(Some(std::time::Instant::now()));
                    config
                });

            if let Some(t_assemble) = closure_end.get() {
                log(format!(
                    "Solution complète assemblée ({:.2?})\n",
                    t_assemble.elapsed()
                ));
            }

            let repr = match outcome {
                Ok(sol) => {
                    let t_blame = std::time::Instant::now();
                    let merged = collomatique_constraints_colloscopes::merge_minimal_blame(
                        sol.minimal_blame(),
                        collomatique_constraints_colloscopes::check_group_lists(
                            &ilp_problem.env,
                            &colloscope,
                        ),
                    );
                    let mut warnings: Vec<_> = merged
                        .iter()
                        .map(|desc| (desc.severity_level(), desc.user_readable(&ilp_problem.env)))
                        .collect();
                    warnings.sort_by_key(|(s, _)| *s);
                    log(format!(
                        "Blâme calculé : {} contrainte(s) violée(s) ({:.2?})\n",
                        warnings.len(),
                        t_blame.elapsed()
                    ));
                    log(format!(
                        "Vérification terminée ({:.2?} au total)\n",
                        t_start.elapsed()
                    ));
                    Some(IlpRepr {
                        colloscope,
                        warnings: Ok(warnings),
                    })
                }
                Err(e) => {
                    if ctl.is_killed() {
                        // Killed as stale: nothing to report, nothing to store.
                        None
                    } else {
                        log(format!("Échec de la vérification : {e}\n"));
                        Some(IlpRepr {
                            colloscope,
                            warnings: Err("La vérification du colloscope a échoué".to_string()),
                        })
                    }
                }
            };

            ColloscopeCommandOutput::IlpReprComputed(repr)
        });
    }

    /// The single choke point deciding what to compute next. Called after every
    /// command message (debounce timer or a completed computation). It compares
    /// the artifact against the latest `Update` data and launches at most one
    /// computation (or re-arms the debounce).
    fn check_state_and_launch_computation(&mut self, sender: ComponentSender<Self>) {
        let Some(last_update) = self.last_update else {
            return; // No data received yet.
        };

        let quiet_elapsed = last_update.elapsed() >= DEBOUNCE_DURATION;
        let slot_free = self.inflight_cmd.computation == InflightComputation::None;

        // Not ready to act: either we are still within the debounce window, or a
        // (possibly now-stale) computation still occupies the single slot. In both
        // cases keep debouncing, so the latest data stays marked stale until we
        // can rebuild for it. The running command (or the timer) will call us
        // again once it completes.
        if !quiet_elapsed || !slot_free {
            if !self.inflight_cmd.debouncing {
                self.launch_debounce(sender);
            }
            return;
        }

        // The slot is free and enough time has passed, but a debounce timer is
        // still pending; wait for it to fire and re-resolve the state.
        if self.inflight_cmd.debouncing {
            return;
        }

        // Settled: reconcile the artifact with the current data and launch the
        // next step if needed.
        enum Next {
            BuildProblem,
            BuildRepr,
            Nothing,
        }

        let current_fixed = collomatique_constraints_colloscopes::fixed_all_group_lists(
            &self.params,
            &self.colloscope,
        );
        let next = match &self.computation_artifact {
            None => Next::BuildProblem,
            Some(artifact)
                if *artifact.env() != self.params
                    || *artifact.fixed_group_lists() != current_fixed =>
            {
                Next::BuildProblem
            }
            Some(ComputationArtifact::BuildFailed { .. }) => Next::Nothing,
            Some(ComputationArtifact::Built { ilp_repr: None, .. }) => Next::BuildRepr,
            Some(ComputationArtifact::Built {
                ilp_repr: Some(ilp_repr),
                ..
            }) => {
                if ilp_repr.colloscope != self.colloscope {
                    Next::BuildRepr
                } else {
                    Next::Nothing
                }
            }
        };

        match next {
            Next::BuildProblem => {
                // The current artifact (if any) is stale for the new parameters.
                self.computation_artifact = None;
                self.launch_ilp_problem(sender);
            }
            Next::BuildRepr => {
                // Invalidate any stale verification before recomputing it.
                if let Some(ComputationArtifact::Built { ilp_repr, .. }) =
                    &mut self.computation_artifact
                {
                    *ilp_repr = None;
                }
                self.launch_ilp_repr(sender);
            }
            Next::Nothing => {}
        }
    }

    /// Push the current computation phase to the child components (blame dialog
    /// and export panel).
    fn notify_children(&self, sender: &ComponentSender<Self>) {
        let blame_state = if self.inflight_cmd.debouncing || self.last_update.is_none() {
            blame_dialog::ComputationState::Debouncing
        } else {
            match self.inflight_cmd.computation {
                InflightComputation::IlpProblem => {
                    blame_dialog::ComputationState::ComputingConstraints
                }
                InflightComputation::IlpRepr => blame_dialog::ComputationState::RecomputingWarnings,
                InflightComputation::None => match &self.computation_artifact {
                    Some(ComputationArtifact::BuildFailed { message, .. }) => {
                        blame_dialog::ComputationState::ResultAvailable(Err(message.clone()))
                    }
                    Some(ComputationArtifact::Built {
                        ilp_repr: Some(ilp_repr),
                        ..
                    }) => {
                        blame_dialog::ComputationState::ResultAvailable(ilp_repr.warnings.clone())
                    }
                    // Transient state between deciding and launching a computation.
                    _ => blame_dialog::ComputationState::ComputingConstraints,
                },
            }
        };
        self.blame_dialog
            .sender()
            .send(blame_dialog::DialogInput::Update(blame_state))
            .unwrap();

        // Just re-send the current problem on every notify rather than caching
        // whether it changed: the payload is a shared handle, so re-sending is
        // free and no cache invariant is needed.
        let inner = self.get_ilp_problem().cloned();
        sender
            .output(ColloscopeOutput::UpdateIlpProblem(inner))
            .unwrap();
    }

    fn update_colloscope_display(&self) {
        self.colloscope_display
            .sender()
            .send(colloscope_display::DisplayInput::Update(
                self.params.clone(),
                self.colloscope.clone(),
                self.display_config.clone(),
            ))
            .unwrap();
    }
}
