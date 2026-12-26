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
use crate::editor::ir_solver;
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

/// The model-configuration dialog instantiated for the solve path: its extension slot holds the
/// conductor-strategy widgets, so the dialog hands back a strategy alongside the [`SolveConfig`].
///
/// [`SolveConfig`]: collomatique_constraints_colloscopes::SolveConfig
type ConfigDialog = config_dialog::Dialog<run_solver::strategy_extension::Extension>;

/// The model-configuration dialog instantiated for the new epoch-based IR heuristic solver.
type IrConfigDialog = config_dialog::Dialog<ir_solver::config_extension::Extension>;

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
    /// Open the configuration dialog for the experimental epoch-based IR heuristic solver.
    IrSolveColloscopeClicked,
    IrConfigAccepted(
        collomatique_constraints_colloscopes::SolveConfig,
        ir_solver::IrSolveOptions,
        collomatique_state_colloscopes::colloscope_params::Parameters,
    ),
    IrConfigCancelled,
    IrSolverIncumbent(
        SolveId,
        collomatique_state_colloscopes::colloscopes::Colloscope,
    ),
    IrSolveResult(
        SolveId,
        collomatique_state_colloscopes::colloscopes::Colloscope,
    ),
    IrSolverClosed(SolveId),
    EraseColloscopeClicked,

    ShowBlamedConstraints,
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum ColloscopeCommandOutput {
    EvaluatorBuilt {
        generation: u64,
        params: collomatique_state_colloscopes::colloscope_params::Parameters,
        evaluator: std::sync::Arc<collomatique_constraints_colloscopes::ColloscopeEvaluator>,
    },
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
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

/// Compiled programmatic evaluator and reusable scratch buffers for a snapshot
/// of [`Parameters`](collomatique_state_colloscopes::colloscope_params::Parameters).
struct EvaluatorCache {
    params: collomatique_state_colloscopes::colloscope_params::Parameters,
    evaluator: std::sync::Arc<collomatique_constraints_colloscopes::ColloscopeEvaluator>,
    scratch: collomatique_constraints_colloscopes::ColloscopeEvalScratch,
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
    /// coming back from this window decodes against it — the document may have
    /// changed while the window was open.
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

/// One open IR heuristic solver window and its cached decoded incumbent.
struct IrSolveInstance {
    dialog: Controller<ir_solver::Dialog>,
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
    ir_config_dialog: Controller<IrConfigDialog>,
    loading_dialog: Controller<loading_dialog::Dialog>,
    /// The last-validated solve configuration, kept so the config dialog reopens pre-primed
    /// instead of resetting every time.
    solve_config: collomatique_constraints_colloscopes::SolveConfig,
    /// The last-validated conductor strategy, bolted onto the solve request by this UI (the
    /// modelization-only [`collomatique_constraints_colloscopes::SolveConfig`] does not carry
    /// it). Defaults to the parallel strategy.
    strategy: collomatique_strategies::ConductorStrategy,
    /// Last-validated options for the IR heuristic solver.
    ir_solve_options: ir_solver::IrSolveOptions,

    initialized: bool,
    evaluator_cache: Option<EvaluatorCache>,
    evaluator_generation: u64,
    evaluator_build_in_flight: bool,
    warnings: Option<Vec<(collomatique_constraints_colloscopes::SeverityLevel, String)>>,
    /// The open solver windows, one per launched solve. An entry lives from
    /// `ModelBuilt` to `SolverClosed`.
    solves: std::collections::BTreeMap<SolveId, SolveInstance>,
    /// Open IR heuristic solver windows, sharing disjoint [`SolveId`]s minted from `next_solve_id`.
    ir_solves: std::collections::BTreeMap<SolveId, IrSolveInstance>,
    /// Feeds `SolveId`s and the numbered default window titles. Starts at 1,
    /// increments on every launch, never resets — two open windows must never
    /// share a number, even across documents.
    next_solve_id: u64,
}

impl Colloscope {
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

    fn push_ir_import_redundancy(
        instance: &IrSolveInstance,
        colloscope: &collomatique_state_colloscopes::colloscopes::Colloscope,
    ) {
        let redundant = instance
            .incumbent
            .as_ref()
            .is_some_and(|incumbent| incumbent == colloscope);
        instance
            .dialog
            .sender()
            .send(ir_solver::DialogInput::SetImportRedundant(redundant))
            .unwrap();
    }

    fn is_computing(&self) -> bool {
        self.warnings.is_none()
    }

    fn has_success(&self) -> bool {
        matches!(&self.warnings, Some(w) if w.is_empty())
    }

    fn has_warnings(&self) -> bool {
        matches!(&self.warnings, Some(w) if !w.is_empty())
    }

    fn generate_warning_text(&self) -> String {
        match &self.warnings {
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
        self.warnings
            .as_ref()
            .and_then(|warnings| warnings.first().map(|(s, _)| *s))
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
                                set_visible: model.is_computing(),
                                adw::Spinner {
                                    set_valign: gtk::Align::Center,
                                },
                                gtk::Label {
                                    add_css_class: "caption",
                                    add_css_class: "dimmed",
                                    set_label: "Vérification en cours…",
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
                    gtk::Button {
                        set_icon_name: "applications-engineering-symbolic",
                        set_valign: gtk::Align::Center,
                        set_tooltip_text: Some("Nouveau solveur heuristique IR (expérimental)"),
                        connect_clicked => ColloscopeInput::IrSolveColloscopeClicked,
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

        let ir_config_dialog = IrConfigDialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                config_dialog::DialogOutput::Accepted(config, options, params) => {
                    ColloscopeInput::IrConfigAccepted(config, options, params)
                }
                config_dialog::DialogOutput::Cancelled => ColloscopeInput::IrConfigCancelled,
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
            ir_config_dialog,
            loading_dialog,
            solve_config: collomatique_constraints_colloscopes::SolveConfig::default(),
            strategy: collomatique_strategies::ConductorStrategy::with_parallelism_defaults(),
            ir_solve_options: ir_solver::IrSolveOptions::default(),
            initialized: false,
            evaluator_cache: None,
            evaluator_generation: 0,
            evaluator_build_in_flight: false,
            warnings: None,
            solves: std::collections::BTreeMap::new(),
            ir_solves: std::collections::BTreeMap::new(),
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
                let params_changed = !self.initialized || params != self.params;
                let colloscope_changed = !self.initialized || colloscope != self.colloscope;
                let display_changed =
                    params_changed || colloscope_changed || display_config != self.display_config;

                self.initialized = true;
                self.params = params;
                self.colloscope = colloscope;
                self.display_config = display_config;

                if params_changed || colloscope_changed {
                    // The redundancy of an import depends on the document: re-judge it on every
                    // change, for each window holding a cached incumbent. (With no incumbent the
                    // flag is already `false` — `Run` reset it, or the last push said so.)
                    for instance in self.solves.values() {
                        if instance.incumbent.is_some() {
                            Self::push_import_redundancy(instance, &self.colloscope);
                        }
                    }
                    for instance in self.ir_solves.values() {
                        if instance.incumbent.is_some() {
                            Self::push_ir_import_redundancy(instance, &self.colloscope);
                        }
                    }

                    if params_changed {
                        self.evaluator_generation += 1;
                        if self
                            .evaluator_cache
                            .as_ref()
                            .is_some_and(|cache| cache.params == self.params)
                        {
                            self.evaluate_current_colloscope();
                        } else {
                            self.warnings = None;
                            if !self.evaluator_build_in_flight {
                                self.launch_evaluator_build(sender.clone());
                            }
                        }
                        self.notify_blame_dialog();
                    } else if colloscope_changed
                        && self
                            .evaluator_cache
                            .as_ref()
                            .is_some_and(|cache| cache.params == self.params)
                    {
                        self.evaluate_current_colloscope();
                        self.notify_blame_dialog();
                    }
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
                // The model is (re)built at solve time from the current parameters. The
                // configuration chain (this dialog and the model build) is modal, so the built
                // model matches what is on screen when the solve starts; the solve windows
                // themselves are not, which is why the decode env rides with the built model
                // into the instance.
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
                self.ir_solve_options = ir_solver::IrSolveOptions::default();
            }
            ColloscopeInput::SolveResult(id, config_data) => {
                // Decode against the env pinned when this solve was launched: the document may
                // have changed while the non-modal solver window was open. Whether the decoded
                // colloscope still fits the *current* document is the state layer's question,
                // answered by the editor when the install op is applied.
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
                let outcome = outcome.map_err(|e| {
                    format!(
                        "L'importation de la solution a échoué. Les paramètres du colloscope \
                         ont probablement été modifiés depuis le lancement de la résolution.\n\n\
                         Détail : {e}"
                    )
                });
                if let Some(instance) = self.solves.get(&id) {
                    instance
                        .dialog
                        .sender()
                        .send(run_solver::DialogInput::ImportOutcome(outcome))
                        .unwrap();
                } else if let Some(instance) = self.ir_solves.get(&id) {
                    instance
                        .dialog
                        .sender()
                        .send(ir_solver::DialogInput::ImportOutcome(outcome))
                        .unwrap();
                }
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
            ColloscopeInput::IrSolveColloscopeClicked => {
                self.ir_config_dialog
                    .sender()
                    .send(config_dialog::DialogInput::Show(
                        self.solve_config.clone(),
                        self.ir_solve_options,
                        self.params.clone(),
                        self.colloscope.clone(),
                    ))
                    .unwrap();
            }
            ColloscopeInput::IrConfigAccepted(config, options, params) => {
                self.solve_config = config.clone();
                self.ir_solve_options = options;
                let id = SolveId(self.next_solve_id);
                self.next_solve_id += 1;
                let title = if id.0 == 1 {
                    "Solveur heuristique".to_string()
                } else {
                    format!("Solveur heuristique {}", id.0)
                };
                // No transient parent: the solver window is non-modal and may sit behind the
                // main window while exploring in real time.
                let dialog = ir_solver::Dialog::builder().launch(title).forward(
                    sender.input_sender(),
                    move |msg| match msg {
                        ir_solver::DialogOutput::NewColloscope(colloscope) => {
                            ColloscopeInput::IrSolveResult(id, colloscope)
                        }
                        ir_solver::DialogOutput::NewIncumbent(colloscope) => {
                            ColloscopeInput::IrSolverIncumbent(id, colloscope)
                        }
                        ir_solver::DialogOutput::Closed => ColloscopeInput::IrSolverClosed(id),
                        ir_solver::DialogOutput::PresentParent => ColloscopeInput::PresentParent,
                    },
                );
                dialog
                    .sender()
                    .send(ir_solver::DialogInput::Start {
                        config: Box::new(config),
                        options,
                        params: Box::new(params),
                        colloscope: Box::new(self.colloscope.clone()),
                    })
                    .unwrap();
                self.ir_solves.insert(
                    id,
                    IrSolveInstance {
                        dialog,
                        incumbent: None,
                    },
                );
            }
            ColloscopeInput::IrConfigCancelled => {
                // Abandoned before launch; nothing to undo.
            }
            ColloscopeInput::IrSolverIncumbent(id, colloscope) => {
                let instance = self.ir_solves.get_mut(&id).expect(
                    "an IR solver window emits NewColloscope and NewIncumbent before Closed, never after",
                );
                instance.incumbent = Some(colloscope);
                Self::push_ir_import_redundancy(instance, &self.colloscope);
            }
            ColloscopeInput::IrSolveResult(id, colloscope) => {
                debug_assert!(self.ir_solves.contains_key(&id));
                sender
                    .output(ColloscopeOutput::NewColloscope(id, colloscope))
                    .unwrap();
            }
            ColloscopeInput::IrSolverClosed(id) => {
                let instance = self
                    .ir_solves
                    .remove(&id)
                    .expect("an IR solver window emits Closed exactly once");
                instance.dialog.widget().destroy();
            }
            ColloscopeInput::ShowBlamedConstraints => {
                self.blame_dialog
                    .sender()
                    .send(blame_dialog::DialogInput::Show)
                    .unwrap();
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
            ColloscopeCommandOutput::EvaluatorBuilt {
                generation,
                params,
                evaluator,
            } => {
                self.evaluator_build_in_flight = false;
                if generation == self.evaluator_generation || params == self.params {
                    let scratch = evaluator.new_scratch();
                    self.evaluator_cache = Some(EvaluatorCache {
                        params,
                        evaluator,
                        scratch,
                    });
                    self.evaluate_current_colloscope();
                    self.notify_blame_dialog();
                } else if self.warnings.is_none() && self.initialized {
                    self.launch_evaluator_build(sender);
                }
            }
        }
    }
}

impl Colloscope {
    /// Compile the programmatic IR evaluator off the UI thread for the current
    /// parameters. At most one build runs at a time.
    fn launch_evaluator_build(&mut self, sender: ComponentSender<Self>) {
        assert!(!self.evaluator_build_in_flight);
        self.evaluator_build_in_flight = true;

        let generation = self.evaluator_generation;
        let params = self.params.clone();

        sender.spawn_oneshot_command(move || {
            let evaluator = std::sync::Arc::new(
                collomatique_constraints_colloscopes::ColloscopeEvaluator::new(&params),
            );
            ColloscopeCommandOutput::EvaluatorBuilt {
                generation,
                params,
                evaluator,
            }
        });
    }

    /// Evaluate the current colloscope synchronously against the cached IR
    /// evaluator and store the sorted warnings.
    fn evaluate_current_colloscope(&mut self) {
        let Some(cache) = &mut self.evaluator_cache else {
            return;
        };
        let blame = cache
            .evaluator
            .check_with_scratch(&self.colloscope, &mut cache.scratch);
        let mut warnings: Vec<_> = blame
            .iter()
            .map(|desc| (desc.severity_level(), desc.user_readable(&self.params)))
            .collect();
        warnings.sort();
        self.warnings = Some(warnings);
    }

    /// Push the current verification state to the blame dialog.
    fn notify_blame_dialog(&self) {
        let state = match &self.warnings {
            Some(warnings) => blame_dialog::ComputationState::Ready(warnings.clone()),
            None => blame_dialog::ComputationState::Computing,
        };
        self.blame_dialog
            .sender()
            .send(blame_dialog::DialogInput::Update(state))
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
