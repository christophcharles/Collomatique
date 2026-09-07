use gtk::prelude::{BoxExt, ButtonExt, OrientableExt, WidgetExt};
use relm4::prelude::FactoryVecDeque;
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, RelmWidgetExt,
};
use relm4::{adw, gtk};

use collomatique_ops::ColloscopeUpdateOp;

use crate::editor::build_model::{config_dialog, loading_dialog};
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

mod blame_dialog;
mod colloscope_display;
mod group_list_dialog;
mod group_lists_display;
mod interrogation_dialog;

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
    ),

    EditGroupList(collomatique_state_colloscopes::GroupListId),
    GroupListAccepted(std::collections::BTreeMap<collomatique_state_colloscopes::StudentId, u32>),

    EditInterrogation(
        collomatique_state_colloscopes::SlotId,
        collomatique_state_colloscopes::WeekId,
    ),
    InterrogationAccepted(std::collections::BTreeSet<u32>),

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
    ),
    SolveResult(collomatique_ilp::ConfigData<ConfiguredInternalVar>),
    /// A new incumbent in the solver window, sent eagerly (not an import): decoded
    /// and cached so the import button's redundancy can be judged against the
    /// document.
    SolverIncumbent(collomatique_ilp::ConfigData<ConfiguredInternalVar>),
    /// The editor's answer to the install the solver window asked for:
    /// forwarded to the window so it can close (accept landed) or complain.
    SolverInstallOutcome(Result<(), String>),
    /// The solver window closed: the solve (if any) is over and no further
    /// `SolveResult` can come until the next launch.
    SolverClosed,
    EraseColloscopeClicked,
    EraseGroupListsClicked,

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

#[derive(Debug)]
pub enum ColloscopeCommandOutput {
    DebounceElapsed,
    IlpProblemComputed {
        env: collomatique_state_colloscopes::colloscope_params::Parameters,
        result: Result<collomatique_constraints_colloscopes::ColloscopeModel, String>,
    },
    /// `None` when the reconstruction was killed because its data went stale:
    /// there is nothing to store, and the choke point relaunches from the
    /// current data.
    IlpReprComputed(Option<IlpRepr>),
}

#[derive(Debug)]
pub enum ColloscopeOutput {
    UpdateOp(ColloscopeUpdateOp),
    NewColloscope(collomatique_state_colloscopes::colloscopes::Colloscope),
    UpdateIlpProblem(Option<collomatique_constraints_colloscopes::IlpInnerProblem>),
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

/// The ILP problem together with the parameters needed to rebuild a colloscope
/// from a solver solution. Built on a debounce and handed to the solver dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IlpProblem {
    env: collomatique_state_colloscopes::colloscope_params::Parameters,
    problem: collomatique_constraints_colloscopes::ColloscopeModel,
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
        message: String,
    },
    Built {
        ilp_problem: IlpProblem,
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

pub struct Colloscope {
    params: collomatique_state_colloscopes::colloscope_params::Parameters,
    colloscope: collomatique_state_colloscopes::colloscopes::Colloscope,

    group_list_entries: FactoryVecDeque<group_lists_display::Entry>,
    group_list_dialog: Controller<group_list_dialog::Dialog>,
    colloscope_display: Controller<colloscope_display::Display>,
    interrogation_dialog: Controller<interrogation_dialog::Dialog>,
    blame_dialog: Controller<blame_dialog::Dialog>,
    run_solver_dialog: Controller<SolverDialog>,
    config_dialog: Controller<ConfigDialog>,
    loading_dialog: Controller<loading_dialog::Dialog>,
    /// The last-validated solve configuration, kept so the config dialog reopens pre-primed
    /// instead of resetting every time.
    solve_config: collomatique_constraints_colloscopes::SolveConfig,
    /// The last-validated conductor strategy, bolted onto the solve request by this UI (the
    /// modelization-only [`collomatique_constraints_colloscopes::SolveConfig`] does not carry
    /// it). Defaults to the parallel strategy.
    strategy: collomatique_strategies::ConductorStrategy,

    edited_group_list: Option<collomatique_state_colloscopes::GroupListId>,
    edited_interrogation: Option<(
        collomatique_state_colloscopes::SlotId,
        collomatique_state_colloscopes::WeekId,
    )>,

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
    /// The `Parameters` snapshot the running solve's model was built from,
    /// `Some` exactly while the solver window is open: set when the built model
    /// comes back (`ModelBuilt`), cleared on `SolverClosed`. Every `SolveResult`
    /// decodes against it — with the solver window non-modal, the current
    /// computation artifact can be stale or mid-rebuild meanwhile.
    solve_env: Option<collomatique_state_colloscopes::colloscope_params::Parameters>,
    /// The colloscope the running solve's incumbent decodes to, refreshed on every
    /// `SolverIncumbent`: what an import would install right now. `None` while there
    /// is no incumbent, when it does not decode, and outside a solve. Compared
    /// against the document on every `Update` to gray the window's import button
    /// when importing would change nothing.
    solve_incumbent: Option<collomatique_state_colloscopes::colloscopes::Colloscope>,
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
    fn get_ilp_problem(&self) -> Option<&IlpProblem> {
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

    /// Decode a config handed over by the solver window against the env pinned for
    /// the running solve. `None` when the config does not form a colloscope (the
    /// engine's bug, reported — or not — as the caller sees fit).
    fn decode_solver_config(
        &self,
        config_data: collomatique_ilp::ConfigData<ConfiguredInternalVar>,
    ) -> Option<collomatique_state_colloscopes::colloscopes::Colloscope> {
        let env = self.solve_env.as_ref().expect(
            "the solver window emits NewConfig and NewIncumbent before Closed, never after",
        );
        // Drop the non-base variables straight from the config the solver returned,
        // rather than rebuilding and re-checking a full Solution (~100ms on the UI
        // thread) only to throw it away and keep the base values. The solved config
        // is over the *configured* model's variables, so strip to base variables
        // directly (the base export model's extra space no longer matches).
        let base_config = config_data.filter_transmute(|var| match var {
            collomatique_constraints_colloscopes::InternalVar::Base(b) => Some(b.clone()),
            _ => None,
        });
        collomatique_constraints_colloscopes::convert::build_colloscope(env, &base_config)
    }

    /// Tell the solver window whether importing would change anything: redundant
    /// exactly when the decoded incumbent equals the document's colloscope.
    /// `InstallColloscope` replaces the colloscope wholesale and both sides are in
    /// canonical sparse form, so plain equality is the precise criterion.
    fn push_import_redundancy(&self) {
        let redundant = self.solve_incumbent.as_ref() == Some(&self.colloscope);
        self.run_solver_dialog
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
            }) if ilp_repr.warnings.is_err() => "<b>Erreur de vérification</b>",
            _ => "<b>Erreur de base de données</b>",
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
            Some(warnings) => format!("<small><i>{}</i></small>", warnings.len()),
            None => String::new(),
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
        gtk::Paned {
            set_hexpand: true,
            set_margin_all: 5,
            set_orientation: gtk::Orientation::Vertical,
            #[wrap(Some)]
            set_start_child = &gtk::Box {
                set_hexpand: true,
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 10,
                gtk::Box {
                    set_hexpand: true,
                    set_orientation: gtk::Orientation::Horizontal,
                    gtk::Label {
                        set_halign: gtk::Align::Start,
                        set_label: "Colloscope",
                        set_attributes: Some(&gtk::pango::AttrList::from_string("weight bold, scale 1.2").unwrap()),
                    },
                    gtk::Button {
                        #[watch]
                        set_sensitive: !model.colloscope.are_interrogations_empty(),
                        set_icon_name: "edit-delete-symbolic",
                        add_css_class: "flat",
                        set_tooltip_text: Some("Effacer le colloscope"),
                        connect_clicked => ColloscopeInput::EraseColloscopeClicked,
                    },
                    gtk::Box {
                        set_hexpand: true,
                        set_orientation: gtk::Orientation::Horizontal,
                    },
                    gtk::Button {
                        set_margin_start: 5,
                        add_css_class: "flat",
                        set_tooltip: "Afficher les erreurs du colloscope",
                        connect_clicked => ColloscopeInput::ShowBlamedConstraints,
                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 5,
                                #[watch]
                                set_visible: model.is_debouncing(),
                                adw::Spinner {
                                    set_halign: gtk::Align::Start,
                                },
                                gtk::Label {
                                    set_label: "<i><small>En attente des données...</small></i>",
                                    set_use_markup: true,
                                },
                            },
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 5,
                                #[watch]
                                set_visible: model.is_constructing_constraints(),
                                adw::Spinner {
                                    set_halign: gtk::Align::Start,
                                },
                                gtk::Label {
                                    set_label: "<i><small>Construction des contraintes...</small></i>",
                                    set_use_markup: true,
                                },
                            },
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 5,
                                #[watch]
                                set_visible: model.is_rebuilding_warnings(),
                                adw::Spinner {
                                    set_halign: gtk::Align::Start,
                                },
                                gtk::Label {
                                    set_label: "<i><small>Vérification du colloscope...</small></i>",
                                    set_use_markup: true,
                                },
                            },
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 5,
                                #[watch]
                                set_visible: model.has_success(),
                                gtk::Image {
                                    set_icon_name: Some("object-select-symbolic"),
                                },
                                gtk::Label {
                                    set_label: "<i><small>Colloscope valide</small></i>",
                                    set_use_markup: true,
                                },
                            },
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 5,
                                add_css_class: "error",
                                #[watch]
                                set_visible: model.has_evaluation_error(),
                                gtk::Image {
                                    set_icon_name: Some("dialog-error-symbolic"),
                                },
                                gtk::Label {
                                    #[watch]
                                    set_label: model.evaluation_error_text(),
                                    set_use_markup: true,
                                },
                            },
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 5,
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
                                    #[watch]
                                    set_label: &model.generate_warning_text(),
                                    set_use_markup: true,
                                },
                            },
                        },
                    },
                    gtk::Button {
                        add_css_class: "frame",
                        add_css_class: "accent",
                        set_margin_all: 5,
                        #[watch]
                        set_sensitive: model.solve_env.is_none(),
                        #[watch]
                        set_tooltip_text: if model.solve_env.is_some() {
                            Some("Une résolution est déjà en cours")
                        } else {
                            None
                        },
                        adw::ButtonContent {
                            set_icon_name: "system-run-symbolic",
                            set_label: "Générer le colloscope automatiquement",
                        },
                        connect_clicked => ColloscopeInput::SolveColloscopeClicked,
                    },
                },
                #[local_ref]
                colloscope_display_box -> gtk::Box {
                    set_hexpand: true,
                    set_vexpand: true,
                },
            },
            #[wrap(Some)]
            set_end_child = &gtk::Box {
                set_hexpand: true,
                set_orientation: gtk::Orientation::Vertical,
                set_margin_all: 5,
                #[watch]
                set_visible: model
                    .params
                    .group_lists
                    .group_list_map
                    .iter()
                    .any(|(_id, group_list)| !group_list.is_prefilled()),
                gtk::Box {
                    set_hexpand: true,
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 10,
                    gtk::Box {
                        set_margin_top: 10,
                        set_hexpand: true,
                        set_orientation: gtk::Orientation::Horizontal,
                        gtk::Label {
                            set_halign: gtk::Align::Start,
                            set_label: "Groupes à répartir",
                            set_attributes: Some(&gtk::pango::AttrList::from_string("weight bold, scale 1.2").unwrap()),
                        },
                        gtk::Button {
                            #[watch]
                            set_sensitive: !model.colloscope.are_group_lists_empty(),
                            set_icon_name: "edit-delete-symbolic",
                            add_css_class: "flat",
                            set_tooltip_text: Some("Effacer les listes de groupes"),
                            connect_clicked => ColloscopeInput::EraseGroupListsClicked,
                        },
                    },
                    gtk::ScrolledWindow {
                        set_hexpand: true,
                        set_vexpand: true,
                        set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),
                        gtk::Box {
                            set_hexpand: true,
                            set_orientation: gtk::Orientation::Vertical,
                            #[local_ref]
                            list_box -> gtk::ListBox {
                                set_hexpand: true,
                                add_css_class: "boxed-list",
                                set_selection_mode: gtk::SelectionMode::None,
                            },
                            gtk::Box {
                                set_hexpand: true,
                                set_vexpand: true,
                            },
                        },
                    },
                },
            },
        }
    }

    fn init(
        _: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let group_list_entries = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.input_sender(), |msg| match msg {
                group_lists_display::EntryOutput::EditGroupList(id) => {
                    ColloscopeInput::EditGroupList(id)
                }
            });

        let group_list_dialog = group_list_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                group_list_dialog::DialogOutput::Accepted(collo_group_list) => {
                    ColloscopeInput::GroupListAccepted(collo_group_list)
                }
                group_list_dialog::DialogOutput::PresentParent => ColloscopeInput::PresentParent,
            });

        let colloscope_display = colloscope_display::Display::builder().launch(()).forward(
            sender.input_sender(),
            |msg| match msg {
                colloscope_display::DisplayOutput::InterrogationClicked(slot_id, week_id) => {
                    ColloscopeInput::EditInterrogation(slot_id, week_id)
                }
            },
        );

        let interrogation_dialog = interrogation_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                interrogation_dialog::DialogOutput::Accepted(interrogation) => {
                    ColloscopeInput::InterrogationAccepted(interrogation)
                }
                interrogation_dialog::DialogOutput::PresentParent => ColloscopeInput::PresentParent,
            });

        let blame_dialog = blame_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                blame_dialog::DialogOutput::PresentParent => ColloscopeInput::PresentParent,
            });

        // No transient parent, unlike every other dialog here: this window is not modal and
        // must be stackable *behind* the main window, so the user can go back to the document
        // while the solve runs. It still comes to the front on its own when a solve starts.
        let run_solver_dialog = SolverDialog::builder()
            .launch(run_solver::DialogSettings {
                title: "Résolution du colloscope".to_string(),
                close_warning:
                    "La résolution en cours sera interrompue. Toute donnée non importée sera perdue."
                        .to_string(),
            })
            .forward(sender.input_sender(), |msg| match msg {
                run_solver::DialogOutput::NewConfig(config) => ColloscopeInput::SolveResult(config),
                run_solver::DialogOutput::NewIncumbent(config) => {
                    ColloscopeInput::SolverIncumbent(config)
                }
                run_solver::DialogOutput::Closed => ColloscopeInput::SolverClosed,
                run_solver::DialogOutput::PresentParent => ColloscopeInput::PresentParent,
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
                loading_dialog::DialogOutput::ModelReady(model, env) => {
                    ColloscopeInput::ModelBuilt(model, env)
                }
                loading_dialog::DialogOutput::Cancelled => ColloscopeInput::ModelBuildCancelled,
                loading_dialog::DialogOutput::PresentParent => ColloscopeInput::PresentParent,
            });

        let model = Colloscope {
            params: collomatique_state_colloscopes::colloscope_params::Parameters::default(),
            colloscope: collomatique_state_colloscopes::colloscopes::Colloscope::default(),
            group_list_entries,
            group_list_dialog,
            edited_group_list: None,
            colloscope_display,
            interrogation_dialog,
            edited_interrogation: None,
            blame_dialog,
            run_solver_dialog,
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
            solve_env: None,
            solve_incumbent: None,
        };

        let list_box = model.group_list_entries.widget();
        let colloscope_display_box = model.colloscope_display.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            ColloscopeInput::Update(params, colloscope) => {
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
                self.last_update = Some(std::time::Instant::now());

                // The redundancy of an import depends on the document: re-judge it on every
                // change while an incumbent is cached. (With no incumbent the flag is already
                // `false` — `Run` reset it, or the last push said so.)
                if self.solve_incumbent.is_some() {
                    self.push_import_redundancy();
                }

                // (Re)arm the debounce so the UI shows "En attente des données...".
                // The debounce timer, when it fires, drives the choke point; we do
                // not call it directly here.
                if !self.inflight_cmd.debouncing {
                    self.launch_debounce(sender.clone());
                }

                self.update_group_list_entries();
                self.update_colloscope_display();
                self.notify_children(&sender);
            }
            ColloscopeInput::EditGroupList(group_list_id) => {
                self.edited_group_list = Some(group_list_id);
                self.group_list_dialog
                    .sender()
                    .send(group_list_dialog::DialogInput::Show(
                        self.params.students.clone(),
                        self.params
                            .group_lists
                            .group_list_map
                            .get(&group_list_id)
                            .cloned()
                            .expect("Group list ID should be valid"),
                        self.colloscope
                            .group_list(group_list_id)
                            .cloned()
                            .unwrap_or_default(),
                    ))
                    .unwrap();
            }
            ColloscopeInput::GroupListAccepted(groups_for_students) => {
                let group_list_id = self
                    .edited_group_list
                    .take()
                    .expect("A group list id should have been stored for edition");
                sender
                    .output(ColloscopeOutput::UpdateOp(
                        ColloscopeUpdateOp::UpdateColloscopeGroupList(
                            group_list_id,
                            groups_for_students,
                        ),
                    ))
                    .unwrap();
            }
            ColloscopeInput::EditInterrogation(slot_id, week_id) => {
                // The edit is only meaningful on a possible interrogation cell.
                if !self.params.is_interrogation_possible(slot_id, week_id) {
                    return;
                }
                self.edited_interrogation = Some((slot_id, week_id));

                let (period_id, _pos) = self
                    .params
                    .weeks
                    .week_position(week_id)
                    .expect("week id should be valid");
                let (subject_id, _pos) = self
                    .params
                    .slots
                    .find_slot_subject_and_position(slot_id)
                    .expect("Slot ID should be valid");
                let group_list_id = self
                    .params
                    .group_lists
                    .subjects_associations
                    .get(&(period_id, subject_id))
                    .expect("A group list is needed to be able to edit a slot");
                let group_list = self
                    .params
                    .group_lists
                    .group_list_map
                    .get(group_list_id)
                    .expect("Group list ID should be valid");

                // « Groupe 3 » or « Groupe 3 : B2 » — the number always shows
                // here, because it is what the colloscope cell stores.
                let group_titles: Vec<_> = (0..group_list.params().group_names.len() as u32)
                    .map(|num| {
                        let name = collomatique_ui_text::rendering::render_group_name(
                            &self.params.group_lists,
                            *group_list_id,
                            num,
                        )
                        .expect("the group comes from the document being displayed");
                        match name {
                            Some(name) => format!("Groupe {} : {}", num + 1, name),
                            None => format!("Groupe {}", num + 1),
                        }
                    })
                    .collect();

                let assigned_groups = self
                    .colloscope
                    .interrogation(slot_id, week_id)
                    .cloned()
                    .unwrap_or_default();

                self.interrogation_dialog
                    .sender()
                    .send(interrogation_dialog::DialogInput::Show(
                        group_titles,
                        assigned_groups,
                    ))
                    .unwrap();
            }
            ColloscopeInput::InterrogationAccepted(assigned_groups) => {
                let (slot_id, week_id) = self
                    .edited_interrogation
                    .take()
                    .expect("Interrogation information should have been stored for edition");
                sender
                    .output(ColloscopeOutput::UpdateOp(
                        ColloscopeUpdateOp::UpdateColloscopeInterrogation(
                            slot_id,
                            week_id,
                            assigned_groups,
                        ),
                    ))
                    .unwrap();
            }
            ColloscopeInput::EraseColloscopeClicked => {
                sender
                    .output(ColloscopeOutput::UpdateOp(
                        ColloscopeUpdateOp::EraseColloscope,
                    ))
                    .unwrap();
            }
            ColloscopeInput::EraseGroupListsClicked => {
                sender
                    .output(ColloscopeOutput::UpdateOp(
                        ColloscopeUpdateOp::EraseGroupLists,
                    ))
                    .unwrap();
            }
            ColloscopeInput::SolveColloscopeClicked => {
                // One solve at a time until per-solve windows exist: the launch button is
                // insensitive while the solver window is open, but a click can already be
                // queued when the state flips.
                if self.solve_env.is_some() {
                    return;
                }
                // The model is (re)built at solve time from the current parameters, so this no
                // longer depends on the debounce artifact being ready. The configuration chain
                // (this dialog and the model build) is modal, so the built model matches what
                // is on screen when the solve starts; the solve window itself is not, which is
                // why the decode env rides with the built model into `solve_env`.
                self.config_dialog
                    .sender()
                    .send(config_dialog::DialogInput::Show(
                        self.solve_config.clone(),
                        self.strategy.clone(),
                        self.params.clone(),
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
            ColloscopeInput::ModelBuilt(model, env) => {
                // The model has been built: pin the decode env for every import from this
                // solve, then launch the solver with the stored strategy and the incremental
                // epoch payload.
                let payload = build_incremental_payload(&model);
                self.solve_env = Some(env);
                self.solve_incumbent = None;
                self.run_solver_dialog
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
            ColloscopeInput::SolveResult(config_data) => {
                // Decode against the env pinned when this solve was launched: the document —
                // and the computation artifact with it — may have changed while the non-modal
                // solver window was open. Whether the decoded colloscope still fits the
                // *current* document is the state layer's question, answered by the editor
                // when the install op is applied.
                match self.decode_solver_config(config_data) {
                    Some(colloscope) => {
                        sender
                            .output(ColloscopeOutput::NewColloscope(colloscope))
                            .unwrap();
                    }
                    // `build_colloscope` only answers `None` for a malformed configuration,
                    // which is the engine's bug and not the user's: said out loud rather than
                    // silently dropped.
                    None => {
                        self.run_solver_dialog
                            .sender()
                            .send(run_solver::DialogInput::ImportOutcome(Err(
                                "Le résolveur a renvoyé une solution qui ne forme pas un colloscope."
                                    .to_string(),
                            )))
                            .unwrap();
                    }
                }
            }
            ColloscopeInput::SolverIncumbent(config_data) => {
                // Decoded eagerly so every document update can be compared against what an
                // import would install. A config that fails to decode is cached as `None` —
                // never redundant — and the failure itself is only reported if the user
                // actually imports.
                self.solve_incumbent = self.decode_solver_config(config_data);
                self.push_import_redundancy();
            }
            ColloscopeInput::SolverInstallOutcome(outcome) => {
                // The generic dialog knows nothing about colloscopes; the likely story behind
                // a rejected install is told here.
                let outcome = outcome.map_err(|e| {
                    format!(
                        "L'importation de la solution a échoué. Les paramètres du colloscope \
                         ont probablement été modifiés depuis le lancement de la résolution.\n\n\
                         Détail : {e}"
                    )
                });
                self.run_solver_dialog
                    .sender()
                    .send(run_solver::DialogInput::ImportOutcome(outcome))
                    .unwrap();
            }
            ColloscopeInput::SolverClosed => {
                // The window emits any final `NewConfig` before `Closed`, so the pinned env is
                // never cleared under a still-queued `SolveResult`.
                self.solve_env = None;
                self.solve_incumbent = None;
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
            ColloscopeCommandOutput::IlpProblemComputed { env, result } => {
                self.inflight_cmd.computation = InflightComputation::None;
                // Keep the result only if it still matches the latest `Update`;
                // otherwise discard it (the choke point will rebuild as needed).
                if env == self.params {
                    self.computation_artifact = Some(match result {
                        Ok(problem) => ComputationArtifact::Built {
                            ilp_problem: IlpProblem { env, problem },
                            ilp_repr: None,
                        },
                        Err(message) => ComputationArtifact::BuildFailed { env, message },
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
                if let Some(ilp_repr) = repr {
                    if ilp_repr.colloscope == self.colloscope {
                        if let Some(ComputationArtifact::Built {
                            ilp_problem,
                            ilp_repr: slot,
                        }) = &mut self.computation_artifact
                        {
                            if ilp_problem.env == self.params {
                                *slot = Some(ilp_repr);
                            }
                        }
                    }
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
        let input_sender = sender.input_sender().clone();

        sender.spawn_oneshot_command(move || {
            // `build_model_with_log` already logs one line per bundle plus the
            // timings, so this phase needs no completion line of its own.
            let mut log = |line: &str| {
                input_sender.emit(ColloscopeInput::DebugLog(format!("{line}\n")));
            };
            let result: Result<collomatique_constraints_colloscopes::ColloscopeModel, String> = Ok(
                collomatique_constraints_colloscopes::build_model_with_log(&params, &mut log),
            );

            ColloscopeCommandOutput::IlpProblemComputed {
                env: params,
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
            let config_data = collomatique_constraints_colloscopes::convert::build_complete_config(
                &ilp_problem.env,
                &colloscope,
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
                    let mut warnings: Vec<_> = sol
                        .minimal_blame()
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

        let next = match &self.computation_artifact {
            None => Next::BuildProblem,
            Some(artifact) if *artifact.env() != self.params => Next::BuildProblem,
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

        // Just re-send the current inner problem on every notify rather than
        // caching whether it changed. Cloning is not free, but availability only
        // flips a handful of times per computation cycle (and `None` during
        // debounce is cheap), so it is not worth a cache whose correctness would
        // hinge on the fragile invariant that the problem only ever changes while
        // unavailable.
        let inner = self.get_ilp_problem().map(|p| p.problem.problem().clone());
        sender
            .output(ColloscopeOutput::UpdateIlpProblem(inner))
            .unwrap();
    }

    fn update_group_list_entries(&mut self) {
        let mut group_lists_vec: Vec<_> = self
            .params
            .group_lists
            .group_list_map
            .iter()
            .filter(|(_id, group_list)| !group_list.is_prefilled())
            .map(|(id, group_list)| group_lists_display::EntryData {
                id,
                group_list: group_list.clone(),
                groups_for_students: self.colloscope.group_list(id).cloned().unwrap_or_default(),
                total_student_count: self.params.students.student_map.len(),
            })
            .collect();

        group_lists_vec.sort_by_key(|data| (data.group_list.params().name.clone(), data.id));

        crate::tools::factories::update_vec_deque(
            &mut self.group_list_entries,
            group_lists_vec.into_iter(),
            group_lists_display::EntryInput::UpdateData,
        );
    }

    fn update_colloscope_display(&self) {
        self.colloscope_display
            .sender()
            .send(colloscope_display::DisplayInput::Update(
                self.params.clone(),
                self.colloscope.clone(),
            ))
            .unwrap();
    }
}
