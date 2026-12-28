//! Non-modal GTK4 window hosting the real-time epoch-based IR heuristic solver
//! and its GPU-rendered [`ColloscopeMinimap`].

use std::sync::Arc;
use std::time::{Duration, Instant};

use adw::prelude::{AdwDialogExt, AlertDialogExt, AlertDialogExtManual};
use gtk::glib;
use gtk::prelude::{BoxExt, ButtonExt, GtkWindowExt, OrientableExt, ToggleButtonExt, WidgetExt};
use relm4::{Component, ComponentParts, ComponentSender, RelmWidgetExt, adw, gtk};

use collomatique_constraints_colloscopes::{
    SolveConfig, decode_ir_solution, solve_configured_ir_portfolio_with_events,
};
use collomatique_ir_solver::{
    CancelToken, IncumbentSolution, IrSolverEvent, SolveOutcome, SolveStatus, SolverPhase,
    SolverStats, VisualSnapshot, resolve_portfolio_threads,
};
use collomatique_model_ir::IrStats;
use collomatique_state_colloscopes::InnerData;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;

use crate::editor::ir_solver::minimap::{
    ColloscopeMinimap, MinimapFrame, MinimapLayout, extract_root_fixed_mask,
};
use crate::editor::ir_solver::{IrSolveOptions, IrSolveStopMode};

/// Wall-clock refresh period for the elapsed timer while a solve is active.
const REFRESH_INTERVAL: Duration = Duration::from_millis(250);

/// Bounded worker-to-UI channel capacity: snapshots use `try_send` and drop
/// silently on backpressure while `Ready`, `Incumbent`, `Finished`, and `Failed`
/// use `blocking_send` and are never lost.
const WORKER_CHANNEL_CAPACITY: usize = 16;

/// Display mode of the [`ColloscopeMinimap`] inside [`Dialog`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    /// Live search exploration (active epoch column highlight + conflict borders).
    #[default]
    LiveExploration,
    /// Best verified incumbent solution (preserving root-fixed frozen periods).
    BestSolution,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DialogPhase {
    Idle,
    BuildingIr,
    Running,
    Finished(SolveStatus),
    Failed(String),
}

/// Messages streamed from the off-thread IR builder/solver worker to the UI.
#[derive(Debug)]
pub(crate) enum WorkerMsg {
    Ready {
        layout: Arc<MinimapLayout>,
        ir_stats: IrStats,
    },
    Snapshot(Box<VisualSnapshot>),
    Incumbent {
        solution: Box<IncumbentSolution>,
        colloscope: Box<Colloscope>,
    },
    Finished {
        outcome: Box<SolveOutcome>,
        final_snapshot: Option<Box<VisualSnapshot>>,
    },
    Failed(String),
}

/// Execute IR construction, minimap layout precomputation, and epoch-based heuristic
/// solving off the UI thread, streaming progress over `tx`.
///
/// Purely headless (no GTK main loop required) so it can be exercised end-to-end
/// in unit tests.
pub(crate) fn run_worker(
    config: SolveConfig,
    options: IrSolveOptions,
    params: Parameters,
    colloscope: Colloscope,
    fallback_seed: u64,
    cancel: CancelToken,
    tx: tokio::sync::mpsc::Sender<WorkerMsg>,
) {
    if cancel.is_cancelled() {
        return;
    }

    let fixed_group_lists = config.fixed_group_lists(&params, &colloscope);
    let inner_data = InnerData {
        params: params.clone(),
        colloscope,
        ..Default::default()
    };

    let ir = match config.build_ir(&inner_data, &mut |_| {}) {
        Ok(ir) => ir,
        Err(err) => {
            let _ = tx.blocking_send(WorkerMsg::Failed(format!(
                "Échec de la construction du modèle IR : {err}"
            )));
            return;
        }
    };

    // Abort promptly if the user closed the window while `build_ir` was running.
    if cancel.is_cancelled() {
        return;
    }

    let ir_stats = ir.stats();
    let layout = Arc::new(MinimapLayout::build(&params, &ir));
    if tx
        .blocking_send(WorkerMsg::Ready { layout, ir_stats })
        .is_err()
    {
        return;
    }

    let heuristic_cfg = options.to_heuristic_config(fallback_seed);
    let mut last_snapshot: Option<VisualSnapshot> = None;
    let mut decode_error: Option<String> = None;
    let mut sent_finished = false;

    let solve_res = solve_configured_ir_portfolio_with_events(
        &params,
        &ir,
        &heuristic_cfg,
        &cancel,
        |ev| match ev {
            IrSolverEvent::Snapshot(snap) => {
                last_snapshot = Some(snap.clone());
                // Drop silently on backpressure so the solver thread is never throttled by UI rendering.
                let _ = tx.try_send(WorkerMsg::Snapshot(Box::new(snap)));
            }
            IrSolverEvent::Incumbent(sol) => {
                match decode_ir_solution(&params, &ir, &fixed_group_lists, &sol.base_values) {
                    Some(decoded) => {
                        if tx
                            .blocking_send(WorkerMsg::Incumbent {
                                solution: Box::new(sol),
                                colloscope: Box::new(decoded),
                            })
                            .is_err()
                        {
                            cancel.cancel();
                        }
                    }
                    None => {
                        if decode_error.is_none() {
                            decode_error = Some(
                                "Le solveur heuristique a renvoyé une solution qui ne forme pas un colloscope valide."
                                    .to_string(),
                            );
                        }
                        cancel.cancel();
                    }
                }
            }
            IrSolverEvent::Finished(outcome) => {
                if decode_error.is_none() {
                    sent_finished = true;
                    let _ = tx.blocking_send(WorkerMsg::Finished {
                        outcome: Box::new(outcome),
                        final_snapshot: last_snapshot.take().map(Box::new),
                    });
                }
            }
        },
    );

    if let Some(err) = decode_error {
        let _ = tx.blocking_send(WorkerMsg::Failed(err));
    } else if let Err(err) = solve_res {
        let _ = tx.blocking_send(WorkerMsg::Failed(format!(
            "Erreur interne du solveur heuristique : {err}"
        )));
    } else if let Ok(outcome) = solve_res
        && !sent_finished
    {
        let _ = tx.blocking_send(WorkerMsg::Finished {
            outcome: Box::new(outcome),
            final_snapshot: last_snapshot.take().map(Box::new),
        });
    }
}

/// Pure frame-selection policy driving [`ColloscopeMinimap`] for both live and
/// best-solution views, preserving `FixedEmpty`/`FixedAssigned` via `root_fixed_mask`
/// and falling back gracefully when a fast solve produces an incumbent before any
/// intermediate snapshot reaches the UI.
pub(crate) fn select_minimap_frame(
    layout: &MinimapLayout,
    view_mode: ViewMode,
    latest_snapshot: Option<&VisualSnapshot>,
    best_solution: Option<&IncumbentSolution>,
    root_fixed_mask: Option<&[bool]>,
) -> MinimapFrame {
    match view_mode {
        ViewMode::BestSolution => {
            if let Some(sol) = best_solution {
                MinimapFrame::from_base_values(layout, &sol.base_values, root_fixed_mask)
            } else if let Some(snap) = latest_snapshot {
                MinimapFrame::from_snapshot(layout, snap)
            } else {
                MinimapFrame::empty(layout)
            }
        }
        ViewMode::LiveExploration => {
            if let Some(snap) = latest_snapshot {
                MinimapFrame::from_snapshot(layout, snap)
            } else if let Some(sol) = best_solution {
                MinimapFrame::from_base_values(layout, &sol.base_values, root_fixed_mask)
            } else {
                MinimapFrame::empty(layout)
            }
        }
    }
}

/// Format a wall-clock duration as `HH:MM:SS`.
pub(crate) fn format_elapsed(duration: Duration) -> String {
    let secs = duration.as_secs();
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

/// Format an unsigned counter with narrow non-breaking space grouping (e.g. `18\u{202f}420`).
pub(crate) fn format_count(n: u64) -> String {
    let digits = n.to_string();
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(ch);
    }
    out
}

/// Format a search node throughput (`nodes` over `elapsed_ms`).
pub(crate) fn format_rate(nodes: u64, elapsed_ms: u64) -> String {
    if elapsed_ms == 0 || nodes == 0 {
        return "-".to_string();
    }
    let per_sec = (nodes as f64) * 1000.0 / (elapsed_ms as f64);
    if per_sec >= 1_000_000.0 {
        format!("{:.1} M/s", per_sec / 1_000_000.0)
    } else if per_sec >= 1_000.0 {
        format!("{:.1} k/s", per_sec / 1_000.0)
    } else {
        format!("{:.0} /s", per_sec)
    }
}

/// Format an optional objective score with grouped integer digits and 1 decimal place.
pub(crate) fn format_objective(value: Option<f64>) -> String {
    let Some(v) = value else {
        return "-".to_string();
    };
    if !v.is_finite() {
        return "-".to_string();
    }
    let sign = if v < 0.0 { "-" } else { "" };
    let tenths = (v.abs() * 10.0).round() as u64;
    let whole = tenths / 10;
    let frac = tenths % 10;
    format!("{sign}{}.{frac}", format_count(whole))
}

/// Format the presolve constraint reduction ratio (`presolved / original (pct %)`).
pub(crate) fn format_presolve_ratio(presolved: usize, original: usize) -> String {
    if original == 0 {
        return "-".to_string();
    }
    let pct = ((presolved as f64 / original as f64) * 100.0).round() as u64;
    format!(
        "{} / {} ({pct} %)",
        format_count(presolved as u64),
        format_count(original as u64)
    )
}

fn format_header_subtitle(
    phase: &DialogPhase,
    stop_mode: IrSolveStopMode,
    solver_phase: Option<SolverPhase>,
    elapsed: Duration,
) -> String {
    let elapsed = format_elapsed(elapsed);
    let status = match phase {
        DialogPhase::Idle => "Prêt",
        DialogPhase::BuildingIr => "Construction du modèle IR…",
        DialogPhase::Running => {
            if solver_phase == Some(SolverPhase::Lns) {
                "Amélioration locale (LNS)"
            } else {
                match stop_mode {
                    IrSolveStopMode::Continuous => "Optimisation en cours",
                    IrSolveStopMode::FirstSolution => "Recherche d'une solution…",
                }
            }
        }
        DialogPhase::Finished(SolveStatus::Optimal) => "Solution optimale prouvée",
        DialogPhase::Finished(SolveStatus::FirstSolutionFound) => "Première solution trouvée",
        DialogPhase::Finished(SolveStatus::Stopped) => "Arrêté",
        DialogPhase::Finished(SolveStatus::Exhausted) => "Exploration exhaustive",
        DialogPhase::Finished(SolveStatus::Infeasible) => "Modèle infaisable",
        DialogPhase::Failed(_) => "Erreur",
    };
    format!("{status} · {elapsed}")
}

fn format_debug_line_primary(
    latest_snapshot: Option<&VisualSnapshot>,
    latest_stats: &SolverStats,
    best_objective: Option<f64>,
    elapsed: Duration,
) -> String {
    let epoch_str = match latest_snapshot {
        Some(snap) if snap.num_epochs > 0 => {
            let phase_prefix = match snap.phase {
                SolverPhase::Constructive => "",
                SolverPhase::Lns => "LNS · ",
            };
            format!(
                "{phase_prefix}{} ({}/{})",
                snap.current_epoch_label,
                (snap.current_epoch + 1).min(snap.num_epochs),
                snap.num_epochs
            )
        }
        _ => "-".to_string(),
    };
    let elapsed = format_elapsed(elapsed);
    let cur_obj = format_objective(latest_stats.current_objective);
    let best_obj = format_objective(best_objective.or(latest_stats.best_objective));
    format!(
        "Époque : {epoch_str}  ·  Temps : {elapsed}  ·  Objectif : {cur_obj}  ·  Meilleur : {best_obj}"
    )
}

fn format_debug_line_secondary(
    stats: &SolverStats,
    ir_stats: Option<IrStats>,
    elapsed: Duration,
    active_threads: usize,
) -> String {
    let elapsed_ms = if stats.elapsed_ms > 0 {
        stats.elapsed_ms
    } else {
        elapsed.as_millis() as u64
    };
    let nodes = format_count(stats.nodes);
    let rate = format_rate(stats.nodes, elapsed_ms);
    let backtracks = format_count(stats.backtracks);
    let rollbacks = format_count(stats.inter_epoch_rollbacks);
    let restarts = format_count(stats.restarts);
    let solutions = format_count(stats.solutions_found);
    let constraints = if stats.original_constraints > 0 {
        format_presolve_ratio(stats.presolved_constraints, stats.original_constraints)
    } else if let Some(ir) = ir_stats {
        format!("{} (IR)", format_count(ir.num_constraints as u64))
    } else {
        "-".to_string()
    };
    let mut line = format!(
        "Nœuds : {nodes} ({rate})  ·  Backtracks : {backtracks}  ·  Rollbacks : {rollbacks}  ·  Restarts : {restarts}  ·  Solutions : {solutions}  ·  Contraintes : {constraints}"
    );
    if stats.lns_iterations > 0 {
        line.push_str(&format!(
            "  ·  LNS : {} / {}",
            format_count(stats.lns_improvements),
            format_count(stats.lns_iterations)
        ));
    }
    if active_threads > 1 {
        line.push_str(&format!("  ·  {active_threads} threads"));
    }
    line
}

/// Non-modal real-time IR heuristic solver window.
pub struct Dialog {
    hidden: bool,
    move_front: bool,
    title: String,
    phase: DialogPhase,
    stop_mode: IrSolveStopMode,
    active_threads: usize,
    pending_close: bool,
    close_confirm_open: bool,
    import_redundant: bool,
    view_mode: ViewMode,
    show_debug: bool,

    cancel: Option<CancelToken>,
    minimap: ColloscopeMinimap,
    layout: Option<Arc<MinimapLayout>>,
    ir_stats: Option<IrStats>,
    root_fixed_mask: Option<Vec<bool>>,
    latest_snapshot: Option<VisualSnapshot>,
    latest_stats: SolverStats,
    best_solution: Option<IncumbentSolution>,
    best_colloscope: Option<Colloscope>,

    run_gen: u64,
    run_start: Option<Instant>,
    run_end: Option<Instant>,
}

impl Drop for Dialog {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
    }
}

#[derive(Debug)]
pub enum DialogInput {
    Start {
        config: Box<SolveConfig>,
        options: IrSolveOptions,
        params: Box<Parameters>,
        colloscope: Box<Colloscope>,
    },
    StopSolve,
    CloseRequest,
    ConfirmClose,
    CancelCloseConfirm,
    ImportRequest,
    ImportOutcome(Result<(), String>),
    SetImportRedundant(bool),
    SetViewMode(ViewMode),
    ToggleDebug(bool),
    IgnoreOrRefresh,
    Close,
}

#[derive(Debug)]
pub enum DialogOutput {
    /// Eagerly emitted whenever a new verified incumbent is decoded, so the parent can
    /// compute `import_redundant` against the current document. Never emitted after `Closed`.
    NewIncumbent(Colloscope),
    /// Emitted when the user clicks "Importer la solution" / "Accepter la solution".
    NewColloscope(Colloscope),
    /// This window closed: bring the main window back to front (important on Windows).
    PresentParent,
    /// This window closed permanently: the parent can drop its per-solve entry and destroy
    /// the widget. Always emitted after any final `NewColloscope`.
    Closed,
}

#[derive(Debug)]
pub enum DialogCommandOutput {
    Worker(u64, WorkerMsg),
    WorkerClosed(u64),
    Tick(u64),
}

impl Dialog {
    fn is_running(&self) -> bool {
        matches!(self.phase, DialogPhase::BuildingIr | DialogPhase::Running)
    }

    fn elapsed_duration(&self) -> Duration {
        match (self.run_start, self.run_end) {
            (Some(s), Some(e)) => e.saturating_duration_since(s),
            (Some(s), None) => s.elapsed(),
            _ => Duration::ZERO,
        }
    }

    fn header_subtitle(&self) -> String {
        format_header_subtitle(
            &self.phase,
            self.stop_mode,
            self.latest_snapshot.as_ref().map(|s| s.phase),
            self.elapsed_duration(),
        )
    }

    fn score_summary(&self) -> String {
        if let Some(sol) = &self.best_solution {
            format!("Meilleur score : {}", format_objective(Some(sol.objective)))
        } else {
            match &self.phase {
                DialogPhase::BuildingIr => "Construction du modèle IR…".to_string(),
                DialogPhase::Running => "Aucune solution pour l'instant".to_string(),
                DialogPhase::Finished(SolveStatus::Infeasible) => {
                    "Aucune solution possible (modèle infaisable)".to_string()
                }
                DialogPhase::Finished(_) => "Aucune solution trouvée".to_string(),
                DialogPhase::Failed(_) => "Échec de la résolution".to_string(),
                DialogPhase::Idle => "Prêt".to_string(),
            }
        }
    }

    fn failure_message(&self) -> &str {
        match &self.phase {
            DialogPhase::Failed(msg) => msg.as_str(),
            _ => "",
        }
    }

    fn debug_line_primary(&self) -> String {
        format_debug_line_primary(
            self.latest_snapshot.as_ref(),
            &self.latest_stats,
            self.best_solution.as_ref().map(|s| s.objective),
            self.elapsed_duration(),
        )
    }

    fn debug_line_secondary(&self) -> String {
        format_debug_line_secondary(
            &self.latest_stats,
            self.ir_stats,
            self.elapsed_duration(),
            self.active_threads,
        )
    }

    fn refresh_minimap(&self) {
        let Some(layout) = self.layout.as_deref() else {
            return;
        };
        let frame = select_minimap_frame(
            layout,
            self.view_mode,
            self.latest_snapshot.as_ref(),
            self.best_solution.as_ref(),
            self.root_fixed_mask.as_deref(),
        );
        self.minimap.set_frame(frame);
    }

    fn cancel_active_worker(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
    }
}

#[relm4::component(pub)]
impl Component for Dialog {
    type Init = String;

    type Input = DialogInput;
    type Output = DialogOutput;
    type CommandOutput = DialogCommandOutput;

    view! {
        #[root]
        root_window = adw::Window {
            set_modal: false,
            set_default_size: (780, 540),
            set_resizable: true,
            #[watch]
            set_visible: !model.hidden,
            #[watch]
            set_title: Some(model.title.as_str()),
            connect_close_request[sender] => move |_| {
                sender.input(DialogInput::CloseRequest);
                glib::Propagation::Stop
            },

            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,

                    pack_start = &gtk::Button {
                        set_label: "Fermer",
                        #[watch]
                        set_tooltip: if model.is_running() {
                            "Interrompre la résolution et fermer la fenêtre"
                        } else {
                            "Fermer la fenêtre"
                        },
                        connect_clicked => DialogInput::CloseRequest,
                    },

                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        #[watch]
                        set_title: &model.title,
                        #[watch]
                        set_subtitle: &model.header_subtitle(),
                    },

                    pack_end = &gtk::Button {
                        add_css_class: "suggested-action",
                        #[watch]
                        set_label: if model.is_running() {
                            "Importer la solution"
                        } else {
                            "Accepter la solution"
                        },
                        #[watch]
                        set_sensitive: model.best_colloscope.is_some() && !model.import_redundant,
                        #[watch]
                        set_tooltip: if model.import_redundant && model.best_colloscope.is_some() {
                            "Le document contient déjà cette solution"
                        } else if model.is_running() {
                            "Importer la meilleure solution trouvée dans le document ; la résolution continue"
                        } else {
                            "Importer la solution et fermer la fenêtre"
                        },
                        connect_clicked => DialogInput::ImportRequest,
                    },

                    pack_end = &gtk::Button {
                        set_label: "Arrêter",
                        set_tooltip_text: Some(
                            "Arrêter la recherche en conservant la meilleure solution trouvée",
                        ),
                        #[watch]
                        set_visible: model.is_running(),
                        connect_clicked => DialogInput::StopSolve,
                    },
                },

                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_hexpand: true,
                    set_vexpand: true,

                    // Control & status strip above the minimap.
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 10,
                        set_margin_top: 10,
                        set_margin_bottom: 8,
                        set_margin_start: 12,
                        set_margin_end: 12,
                        set_valign: gtk::Align::Center,

                        adw::Spinner {
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_visible: model.is_running(),
                        },
                        gtk::Image::from_icon_name("object-select-symbolic") {
                            set_pixel_size: 16,
                            add_css_class: "success",
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_visible: !model.is_running() && model.best_colloscope.is_some(),
                        },
                        gtk::Image::from_icon_name("dialog-error-symbolic") {
                            set_pixel_size: 16,
                            add_css_class: "error",
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_visible: matches!(
                                model.phase,
                                DialogPhase::Failed(_) | DialogPhase::Finished(SolveStatus::Infeasible)
                            ) && model.best_colloscope.is_none(),
                        },
                        gtk::Image::from_icon_name("dialog-warning-symbolic") {
                            set_pixel_size: 16,
                            add_css_class: "warning",
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_visible: matches!(
                                model.phase,
                                DialogPhase::Finished(
                                    SolveStatus::Stopped
                                        | SolveStatus::Exhausted
                                        | SolveStatus::FirstSolutionFound
                                )
                            ) && model.best_colloscope.is_none(),
                        },

                        gtk::Label {
                            add_css_class: "heading",
                            add_css_class: "numeric",
                            set_valign: gtk::Align::Center,
                            set_use_markup: false,
                            #[watch]
                            set_label: &model.score_summary(),
                        },

                        gtk::Box {
                            set_hexpand: true,
                        },

                        gtk::Box {
                            set_spacing: 0,
                            add_css_class: "linked",
                            set_valign: gtk::Align::Center,

                            #[name(live_toggle)]
                            gtk::ToggleButton {
                                set_label: "Exploration en direct",
                                #[track(
                                    live_toggle.is_active()
                                        != (model.view_mode == ViewMode::LiveExploration)
                                )]
                                #[block_signal(live_toggled)]
                                set_active: model.view_mode == ViewMode::LiveExploration,
                                connect_toggled[sender] => move |btn| {
                                    sender.input(if btn.is_active() {
                                        DialogInput::SetViewMode(ViewMode::LiveExploration)
                                    } else {
                                        DialogInput::IgnoreOrRefresh
                                    });
                                } @live_toggled,
                            },

                            #[name(best_toggle)]
                            gtk::ToggleButton {
                                set_label: "Meilleure solution",
                                #[watch]
                                set_sensitive: model.best_solution.is_some(),
                                #[track(
                                    best_toggle.is_active()
                                        != (model.view_mode == ViewMode::BestSolution)
                                )]
                                #[block_signal(best_toggled)]
                                set_active: model.view_mode == ViewMode::BestSolution,
                                connect_toggled[sender] => move |btn| {
                                    sender.input(if btn.is_active() {
                                        DialogInput::SetViewMode(ViewMode::BestSolution)
                                    } else {
                                        DialogInput::IgnoreOrRefresh
                                    });
                                } @best_toggled,
                            },
                        },

                        #[name(debug_toggle)]
                        gtk::ToggleButton {
                            set_icon_name: "utilities-terminal-symbolic",
                            set_valign: gtk::Align::Center,
                            set_tooltip_text: Some("Afficher/Masquer les statistiques détaillées"),
                            #[track(debug_toggle.is_active() != model.show_debug)]
                            #[block_signal(debug_toggled)]
                            set_active: model.show_debug,
                            connect_toggled[sender] => move |btn| {
                                sender.input(DialogInput::ToggleDebug(btn.is_active()));
                            } @debug_toggled,
                        },
                    },

                    // Main central area: BuildingIr / Failed / Minimap card.
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_hexpand: true,
                        set_vexpand: true,
                        set_margin_start: 12,
                        set_margin_end: 12,
                        set_margin_bottom: 10,

                        // Phase: BuildingIr
                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_hexpand: true,
                            set_vexpand: true,
                            set_halign: gtk::Align::Center,
                            set_valign: gtk::Align::Center,
                            set_spacing: 10,
                            #[watch]
                            set_visible: matches!(model.phase, DialogPhase::BuildingIr),

                            adw::Spinner {
                                set_size_request: (44, 44),
                            },
                            gtk::Label {
                                add_css_class: "title-4",
                                set_label: "Construction du modèle IR…",
                            },
                            gtk::Label {
                                add_css_class: "dimmed",
                                add_css_class: "caption",
                                set_label: "Préparation des contraintes et de la miniature",
                            },
                        },

                        // Phase: Failed
                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_hexpand: true,
                            set_vexpand: true,
                            set_halign: gtk::Align::Center,
                            set_valign: gtk::Align::Center,
                            set_spacing: 10,
                            #[watch]
                            set_visible: matches!(model.phase, DialogPhase::Failed(_)),

                            gtk::Image::from_icon_name("dialog-error-symbolic") {
                                set_pixel_size: 48,
                                add_css_class: "error",
                            },
                            gtk::Label {
                                add_css_class: "title-3",
                                add_css_class: "error",
                                set_label: "Erreur du solveur heuristique",
                            },
                            gtk::Label {
                                set_use_markup: false,
                                set_wrap: true,
                                set_max_width_chars: 70,
                                set_selectable: true,
                                set_justify: gtk::Justification::Center,
                                #[watch]
                                set_label: model.failure_message(),
                            },
                        },

                        // Phase: Running / Finished (GPU minimap card)
                        gtk::Box {
                            add_css_class: "card",
                            set_overflow: gtk::Overflow::Hidden,
                            set_hexpand: true,
                            set_vexpand: true,
                            #[watch]
                            set_visible: !matches!(
                                model.phase,
                                DialogPhase::BuildingIr | DialogPhase::Failed(_)
                            ),

                            #[local_ref]
                            minimap_widget -> ColloscopeMinimap {
                                set_size_request: (420, 220),
                            },
                        },
                    },

                    // Compact debug footer strip.
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_hexpand: true,
                        #[watch]
                        set_visible: model.show_debug,

                        gtk::Separator {
                            set_orientation: gtk::Orientation::Horizontal,
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,
                            set_margin_top: 6,
                            set_margin_bottom: 6,
                            set_margin_start: 12,
                            set_margin_end: 12,

                            gtk::Label {
                                add_css_class: "caption",
                                add_css_class: "numeric",
                                add_css_class: "dimmed",
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_ellipsize: gtk::pango::EllipsizeMode::End,
                                set_use_markup: false,
                                #[watch]
                                set_label: &model.debug_line_primary(),
                            },

                            gtk::Label {
                                add_css_class: "caption",
                                add_css_class: "numeric",
                                add_css_class: "dimmed",
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_ellipsize: gtk::pango::EllipsizeMode::End,
                                set_use_markup: false,
                                #[watch]
                                set_label: &model.debug_line_secondary(),
                            },
                        },
                    },
                },
            },
        }
    }

    fn init(
        title: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let minimap = ColloscopeMinimap::new();

        let model = Dialog {
            hidden: true,
            move_front: false,
            title,
            phase: DialogPhase::Idle,
            stop_mode: IrSolveStopMode::default(),
            active_threads: 1,
            pending_close: false,
            close_confirm_open: false,
            import_redundant: false,
            view_mode: ViewMode::LiveExploration,
            show_debug: true,
            cancel: None,
            minimap,
            layout: None,
            ir_stats: None,
            root_fixed_mask: None,
            latest_snapshot: None,
            latest_stats: SolverStats::default(),
            best_solution: None,
            best_colloscope: None,
            run_gen: 0,
            run_start: None,
            run_end: None,
        };

        let minimap_widget = &model.minimap;
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.move_front = false;
        match msg {
            DialogInput::Start {
                config,
                options,
                params,
                colloscope,
            } => {
                self.cancel_active_worker();

                self.hidden = false;
                self.move_front = true;
                self.phase = DialogPhase::BuildingIr;
                self.stop_mode = options.stop_mode;
                self.active_threads = resolve_portfolio_threads(options.threads);
                self.pending_close = false;
                self.close_confirm_open = false;
                self.import_redundant = false;
                self.view_mode = ViewMode::LiveExploration;
                self.layout = None;
                self.ir_stats = None;
                self.root_fixed_mask = None;
                self.latest_snapshot = None;
                self.latest_stats = SolverStats::default();
                self.best_solution = None;
                self.best_colloscope = None;
                self.minimap.clear();

                self.run_gen = self.run_gen.wrapping_add(1);
                let run_gen = self.run_gen;
                self.run_start = Some(Instant::now());
                self.run_end = None;
                sender.oneshot_command(async move {
                    tokio::time::sleep(REFRESH_INTERVAL).await;
                    DialogCommandOutput::Tick(run_gen)
                });

                let cancel = CancelToken::new();
                self.cancel = Some(cancel.clone());
                let (tx, mut rx) = tokio::sync::mpsc::channel::<WorkerMsg>(WORKER_CHANNEL_CAPACITY);
                let fallback_seed = rand::random::<u64>();

                let worker_cancel = cancel.clone();
                std::thread::spawn(move || {
                    run_worker(
                        *config,
                        options,
                        *params,
                        *colloscope,
                        fallback_seed,
                        worker_cancel,
                        tx,
                    );
                });

                let bridge_cancel = cancel;
                sender.command(move |out, shutdown| {
                    shutdown
                        .register(async move {
                            while let Some(worker_msg) = rx.recv().await {
                                if out
                                    .send(DialogCommandOutput::Worker(run_gen, worker_msg))
                                    .is_err()
                                {
                                    bridge_cancel.cancel();
                                    break;
                                }
                            }
                            let _ = out.send(DialogCommandOutput::WorkerClosed(run_gen));
                        })
                        .drop_on_shutdown()
                });
            }
            DialogInput::StopSolve => {
                if let Some(cancel) = &self.cancel {
                    cancel.cancel();
                }
            }
            DialogInput::CloseRequest => {
                if self.is_running() {
                    if self.close_confirm_open {
                        return;
                    }
                    self.close_confirm_open = true;
                    let alert = adw::AlertDialog::new(
                        Some("Interrompre la résolution en cours ?"),
                        Some(
                            "La résolution heuristique en cours sera interrompue. Toute solution non importée sera perdue.",
                        ),
                    );
                    alert.add_responses(&[
                        ("cancel", "Annuler"),
                        ("close", "Interrompre et fermer"),
                    ]);
                    alert.set_response_appearance("close", adw::ResponseAppearance::Destructive);
                    alert.set_default_response(Some("cancel"));
                    alert.set_close_response("cancel");
                    let input_sender = sender.input_sender().clone();
                    alert.connect_response(None, move |_, response| {
                        if response == "close" {
                            input_sender.emit(DialogInput::ConfirmClose);
                        } else {
                            input_sender.emit(DialogInput::CancelCloseConfirm);
                        }
                    });
                    alert.present(Some(root));
                } else {
                    sender.input(DialogInput::Close);
                }
            }
            DialogInput::ConfirmClose => {
                self.close_confirm_open = false;
                sender.input(DialogInput::Close);
            }
            DialogInput::CancelCloseConfirm => {
                self.close_confirm_open = false;
            }
            DialogInput::ImportRequest => {
                let Some(colloscope) = self.best_colloscope.clone() else {
                    return;
                };
                if !self.is_running() {
                    self.pending_close = true;
                }
                sender
                    .output(DialogOutput::NewColloscope(colloscope))
                    .unwrap();
            }
            DialogInput::ImportOutcome(outcome) => {
                if self.hidden {
                    return;
                }
                match outcome {
                    Ok(()) => {
                        if self.pending_close {
                            sender.input(DialogInput::Close);
                        }
                    }
                    Err(message) => {
                        self.pending_close = false;
                        let alert =
                            adw::AlertDialog::new(Some("Échec de l'importation"), Some(&message));
                        alert.add_response("ok", "OK");
                        alert.set_default_response(Some("ok"));
                        alert.set_close_response("ok");
                        alert.present(Some(root));
                    }
                }
            }
            DialogInput::SetImportRedundant(redundant) => {
                self.import_redundant = redundant;
            }
            DialogInput::SetViewMode(mode) => {
                if self.view_mode != mode {
                    self.view_mode = mode;
                    self.refresh_minimap();
                }
            }
            DialogInput::ToggleDebug(show) => {
                self.show_debug = show;
            }
            DialogInput::IgnoreOrRefresh => {}
            DialogInput::Close => {
                self.run_gen = self.run_gen.wrapping_add(1);
                self.cancel_active_worker();
                self.pending_close = false;
                self.close_confirm_open = false;
                if self.run_end.is_none() {
                    self.run_end = Some(Instant::now());
                }
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    sender.output(DialogOutput::Closed).unwrap();
                }
            }
        }
    }

    fn update_cmd(
        &mut self,
        msg: Self::CommandOutput,
        sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        self.move_front = false;
        match msg {
            DialogCommandOutput::Tick(run_gen) => {
                if run_gen != self.run_gen || !self.is_running() {
                    return;
                }
                sender.oneshot_command(async move {
                    tokio::time::sleep(REFRESH_INTERVAL).await;
                    DialogCommandOutput::Tick(run_gen)
                });
            }
            DialogCommandOutput::WorkerClosed(run_gen) => {
                if run_gen != self.run_gen || self.hidden || !self.is_running() {
                    return;
                }
                self.run_end = Some(Instant::now());
                self.phase = if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
                    DialogPhase::Finished(SolveStatus::Stopped)
                } else {
                    DialogPhase::Failed(
                        "Le thread du solveur heuristique s'est interrompu de façon inattendue."
                            .to_string(),
                    )
                };
                self.refresh_minimap();
            }
            DialogCommandOutput::Worker(run_gen, worker_msg) => {
                // Ignore stale-run or post-close worker events so we never
                // emit `NewIncumbent` after `Closed` or mix runs.
                if run_gen != self.run_gen || self.hidden {
                    return;
                }
                match worker_msg {
                    WorkerMsg::Ready { layout, ir_stats } => {
                        self.phase = DialogPhase::Running;
                        self.ir_stats = Some(ir_stats);
                        self.minimap.set_layout(Arc::clone(&layout));
                        self.layout = Some(layout);
                        self.refresh_minimap();
                    }
                    WorkerMsg::Snapshot(snap) => {
                        let snap = *snap;
                        let mask_initialized = if self.root_fixed_mask.is_none() {
                            self.root_fixed_mask = Some(extract_root_fixed_mask(&snap));
                            true
                        } else {
                            false
                        };
                        self.latest_stats = snap.stats.clone();
                        self.latest_snapshot = Some(snap);
                        if self.view_mode == ViewMode::LiveExploration || mask_initialized {
                            self.refresh_minimap();
                        }
                    }
                    WorkerMsg::Incumbent {
                        solution,
                        colloscope,
                    } => {
                        let solution = *solution;
                        let colloscope = *colloscope;
                        self.latest_stats = solution.stats.clone();
                        self.best_solution = Some(solution);
                        self.best_colloscope = Some(colloscope.clone());
                        sender
                            .output(DialogOutput::NewIncumbent(colloscope))
                            .unwrap();
                        if self.view_mode == ViewMode::BestSolution
                            || self.latest_snapshot.is_none()
                        {
                            self.refresh_minimap();
                        }
                    }
                    WorkerMsg::Finished {
                        outcome,
                        final_snapshot,
                    } => {
                        let outcome = *outcome;
                        self.phase = DialogPhase::Finished(outcome.status);
                        self.run_end = Some(Instant::now());
                        self.latest_stats = outcome.stats;
                        if let Some(snap) = final_snapshot {
                            let snap = *snap;
                            if self.root_fixed_mask.is_none() {
                                self.root_fixed_mask = Some(extract_root_fixed_mask(&snap));
                            }
                            self.latest_snapshot = Some(snap);
                        }
                        self.refresh_minimap();
                    }
                    WorkerMsg::Failed(err) => {
                        self.phase = DialogPhase::Failed(err);
                        self.run_end = Some(Instant::now());
                    }
                }
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
    }
}

// ---------------------------------------------------------------------------
// Headless unit tests (zero GTK display / main-loop requirement)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use collomatique_ir_solver::BaseVarVisualState;
    use collomatique_storage::deserialize_data;

    use crate::editor::ir_solver::minimap::{MinimapCellKind, MinimapCellState};

    fn load_hogwarts() -> InnerData {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/hogwarts.collomatique");
        let content = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let (inner, _caveats) = deserialize_data(&content).expect("hogwarts should deserialize");
        inner
    }

    #[test]
    fn formatting_helpers_handle_normal_and_edge_cases() {
        assert_eq!(format_elapsed(Duration::from_secs(0)), "00:00:00");
        assert_eq!(format_elapsed(Duration::from_secs(65)), "00:01:05");
        assert_eq!(format_elapsed(Duration::from_secs(3661)), "01:01:01");

        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1\u{202f}000");
        assert_eq!(format_count(18_420), "18\u{202f}420");
        assert_eq!(format_count(1_234_567), "1\u{202f}234\u{202f}567");

        assert_eq!(format_rate(0, 1_000), "-");
        assert_eq!(format_rate(100, 0), "-");
        assert_eq!(format_rate(500, 1_000), "500 /s");
        assert_eq!(format_rate(46_200, 1_000), "46.2 k/s");
        assert_eq!(format_rate(2_500_000, 1_000), "2.5 M/s");

        assert_eq!(format_objective(None), "-");
        assert_eq!(format_objective(Some(f64::NAN)), "-");
        assert_eq!(format_objective(Some(f64::INFINITY)), "-");
        assert_eq!(format_objective(Some(0.0)), "0.0");
        assert_eq!(format_objective(Some(14_200.0)), "14\u{202f}200.0");
        assert_eq!(format_objective(Some(-12.34)), "-12.3");

        assert_eq!(format_presolve_ratio(0, 0), "-");
        assert_eq!(
            format_presolve_ratio(6_840, 27_274),
            "6\u{202f}840 / 27\u{202f}274 (25 %)"
        );
    }

    #[test]
    fn lns_telemetry_formatting_shows_phase_and_counters() {
        let elapsed = Duration::from_secs(5);

        // Header subtitle reflects LNS only while running in SolverPhase::Lns.
        assert_eq!(
            format_header_subtitle(
                &DialogPhase::Running,
                IrSolveStopMode::Continuous,
                Some(SolverPhase::Constructive),
                elapsed,
            ),
            "Optimisation en cours · 00:00:05"
        );
        assert_eq!(
            format_header_subtitle(
                &DialogPhase::Running,
                IrSolveStopMode::FirstSolution,
                Some(SolverPhase::Constructive),
                elapsed,
            ),
            "Recherche d'une solution… · 00:00:05"
        );
        assert_eq!(
            format_header_subtitle(
                &DialogPhase::Running,
                IrSolveStopMode::Continuous,
                Some(SolverPhase::Lns),
                elapsed,
            ),
            "Amélioration locale (LNS) · 00:00:05"
        );
        assert_eq!(
            format_header_subtitle(
                &DialogPhase::Finished(SolveStatus::Stopped),
                IrSolveStopMode::Continuous,
                Some(SolverPhase::Lns),
                elapsed,
            ),
            "Arrêté · 00:00:05"
        );

        let stats_no_lns = SolverStats {
            nodes: 500,
            elapsed_ms: 1_000,
            current_objective: Some(120.0),
            best_objective: Some(100.0),
            ..Default::default()
        };
        let snap_constructive = VisualSnapshot {
            base_states: Vec::new(),
            current_epoch: 3,
            num_epochs: 30,
            current_visual_week: Some(3),
            current_epoch_label: "Semaine 4".to_string(),
            conflict_vars: Vec::new(),
            phase: SolverPhase::Constructive,
            stats: stats_no_lns.clone(),
        };
        let primary_constructive = format_debug_line_primary(
            Some(&snap_constructive),
            &stats_no_lns,
            Some(100.0),
            elapsed,
        );
        assert!(primary_constructive.starts_with("Époque : Semaine 4 (4/30)  ·  "));
        assert!(!primary_constructive.contains("LNS · "));

        let mut snap_lns = snap_constructive;
        snap_lns.phase = SolverPhase::Lns;
        let primary_lns =
            format_debug_line_primary(Some(&snap_lns), &stats_no_lns, Some(100.0), elapsed);
        assert!(primary_lns.starts_with("Époque : LNS · Semaine 4 (4/30)  ·  "));

        let secondary_no_lns = format_debug_line_secondary(&stats_no_lns, None, elapsed, 1);
        assert!(!secondary_no_lns.contains("LNS :"));
        assert!(!secondary_no_lns.contains("threads"));

        let stats_with_lns = SolverStats {
            lns_iterations: 1_250,
            lns_improvements: 14,
            ..stats_no_lns
        };
        let secondary_with_lns = format_debug_line_secondary(&stats_with_lns, None, elapsed, 1);
        assert!(
            secondary_with_lns.ends_with("  ·  LNS : 14 / 1\u{202f}250"),
            "unexpected secondary line: {secondary_with_lns}"
        );
    }

    #[test]
    fn debug_line_secondary_displays_threads_only_when_parallel() {
        let elapsed = Duration::from_secs(5);
        let stats = SolverStats {
            nodes: 500,
            elapsed_ms: 1_000,
            ..Default::default()
        };

        let zero_threads = format_debug_line_secondary(&stats, None, elapsed, 0);
        let single_thread = format_debug_line_secondary(&stats, None, elapsed, 1);
        assert_eq!(zero_threads, single_thread);
        assert!(!single_thread.contains("threads"));

        let two_threads = format_debug_line_secondary(&stats, None, elapsed, 2);
        assert_eq!(two_threads, format!("{single_thread}  ·  2 threads"));

        let stats_with_lns = SolverStats {
            lns_iterations: 40,
            lns_improvements: 3,
            ..stats
        };
        let single_lns = format_debug_line_secondary(&stats_with_lns, None, elapsed, 1);
        let four_threads_lns = format_debug_line_secondary(&stats_with_lns, None, elapsed, 4);
        assert_eq!(four_threads_lns, format!("{single_lns}  ·  4 threads"));
    }

    #[test]
    fn select_minimap_frame_handles_live_best_root_fixed_and_fast_finish() {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let ir = config
            .build_ir(&inner, &mut |_| {})
            .expect("hogwarts IR should build");
        let layout = MinimapLayout::build(&inner.params, &ir);

        // Pick two distinct Active cells in the layout.
        let active_cells: Vec<(usize, usize, Vec<collomatique_model_ir::BaseVarId>)> = (0..layout
            .num_rows)
            .flat_map(|r| (0..layout.num_cols).map(move |c| (r, c)))
            .filter_map(|(r, c)| match layout.cell_kind(r, c)? {
                MinimapCellKind::Active { .. } => Some((r, c, layout.cell_vars(r, c).to_vec())),
                _ => None,
            })
            .take(3)
            .collect();
        assert!(active_cells.len() >= 3);

        let (r0, c0, ref vars0) = active_cells[0];
        let (r1, c1, ref vars1) = active_cells[1];
        let (r2, c2, ref vars2) = active_cells[2];

        // Build an initial snapshot where cell 0 is root-fixed positive, cell 1 is root-fixed empty,
        // and cell 2 is decided positive during search with a conflict.
        let mut base_states = vec![BaseVarVisualState::Unassigned; ir.num_base_vars()];
        for &v in vars0 {
            base_states[v.index()] = BaseVarVisualState::FixedRootZero;
        }
        base_states[vars0[0].index()] = BaseVarVisualState::FixedRootPositive;
        for &v in vars1 {
            base_states[v.index()] = BaseVarVisualState::FixedRootZero;
        }
        for &v in vars2 {
            base_states[v.index()] = BaseVarVisualState::Zero;
        }
        base_states[vars2[0].index()] = BaseVarVisualState::Positive;

        let snapshot = VisualSnapshot {
            base_states,
            current_epoch: 0,
            num_epochs: 10,
            current_visual_week: Some(c2),
            current_epoch_label: "Semaine test".to_string(),
            conflict_vars: vec![vars2[0]],
            phase: SolverPhase::Constructive,
            stats: SolverStats::default(),
        };
        let mask = extract_root_fixed_mask(&snapshot);

        // Build an incumbent assignment matching those values.
        let mut base_values = vec![0i64; ir.num_base_vars()];
        base_values[vars0[0].index()] = 1;
        base_values[vars2[0].index()] = 1;
        let incumbent = IncumbentSolution {
            base_values,
            objective: 123.0,
            stats: SolverStats::default(),
        };

        // 1. Live mode preserves highlight + conflicts.
        let live = select_minimap_frame(
            &layout,
            ViewMode::LiveExploration,
            Some(&snapshot),
            Some(&incumbent),
            Some(&mask),
        );
        assert_eq!(live.highlighted_week, Some(c2));
        assert!(live.is_conflict(&layout, r2, c2));
        assert!(matches!(
            live.cell_state(&layout, r0, c0),
            Some(MinimapCellState::FixedAssigned { count: 1, .. })
        ));

        // 2. Best mode clears highlight/conflicts and preserves FixedAssigned / FixedEmpty via mask.
        let best = select_minimap_frame(
            &layout,
            ViewMode::BestSolution,
            Some(&snapshot),
            Some(&incumbent),
            Some(&mask),
        );
        assert_eq!(best.highlighted_week, None);
        assert!(!best.is_conflict(&layout, r2, c2));
        assert!(matches!(
            best.cell_state(&layout, r0, c0),
            Some(MinimapCellState::FixedAssigned { count: 1, .. })
        ));
        assert_eq!(
            best.cell_state(&layout, r1, c1),
            Some(MinimapCellState::FixedEmpty)
        );
        assert!(matches!(
            best.cell_state(&layout, r2, c2),
            Some(MinimapCellState::Assigned { count: 1, .. })
        ));

        // 3. Fast-finish fallback: Live mode with no snapshot yet still shows incumbent.
        let fast_live = select_minimap_frame(
            &layout,
            ViewMode::LiveExploration,
            None,
            Some(&incumbent),
            Some(&mask),
        );
        assert!(matches!(
            fast_live.cell_state(&layout, r2, c2),
            Some(MinimapCellState::Assigned { count: 1, .. })
        ));

        // 4. Empty fallback when neither snapshot nor incumbent exists.
        let empty = select_minimap_frame(&layout, ViewMode::LiveExploration, None, None, None);
        assert_eq!(
            empty.cell_state(&layout, r2, c2),
            Some(MinimapCellState::Unassigned)
        );
    }

    #[test]
    fn run_worker_end_to_end_on_hogwarts_first_solution() {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let options = IrSolveOptions {
            stop_mode: IrSolveStopMode::FirstSolution,
            time_limit_secs: None,
            fixed_seed: Some(42),
            epoch_backtrack_budget: 128,
            threads: Some(1),
        };
        let cancel = CancelToken::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<WorkerMsg>(64);

        let params = inner.params.clone();
        let colloscope = inner.colloscope.clone();
        let handle = std::thread::spawn(move || {
            run_worker(config, options, params, colloscope, 1, cancel, tx);
        });

        let mut saw_ready = false;
        let mut decoded_incumbents: Vec<Colloscope> = Vec::new();
        let mut finished: Option<(SolveOutcome, Option<VisualSnapshot>)> = None;

        while let Some(msg) = rx.blocking_recv() {
            match msg {
                WorkerMsg::Ready { layout, ir_stats } => {
                    assert!(!saw_ready, "Ready must be emitted once");
                    assert!(!layout.is_empty());
                    assert!(ir_stats.num_base_vars > 0);
                    saw_ready = true;
                }
                WorkerMsg::Snapshot(_) => {
                    assert!(saw_ready, "Snapshots must follow Ready");
                }
                WorkerMsg::Incumbent {
                    solution,
                    colloscope,
                } => {
                    assert!(saw_ready, "Incumbent must follow Ready");
                    assert!(solution.objective.is_finite());
                    decoded_incumbents.push(*colloscope);
                }
                WorkerMsg::Finished {
                    outcome,
                    final_snapshot,
                } => {
                    assert!(saw_ready, "Finished must follow Ready");
                    finished = Some((*outcome, final_snapshot.map(|s| *s)));
                }
                WorkerMsg::Failed(err) => {
                    panic!("unexpected worker failure on hogwarts: {err}");
                }
            }
        }

        handle.join().expect("worker thread should not panic");

        assert!(saw_ready, "expected Ready message");
        assert!(
            !decoded_incumbents.is_empty(),
            "expected at least one decoded incumbent colloscope"
        );
        let (outcome, final_snapshot) = finished.expect("expected Finished message");
        assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
        assert!(outcome.best_solution.is_some());
        assert!(
            final_snapshot.is_some(),
            "Finished must carry the final snapshot for visual consistency"
        );
    }

    #[test]
    fn run_worker_portfolio_on_hogwarts_first_solution() {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let options = IrSolveOptions {
            stop_mode: IrSolveStopMode::FirstSolution,
            time_limit_secs: None,
            fixed_seed: Some(42),
            epoch_backtrack_budget: 128,
            threads: Some(2),
        };
        let cancel = CancelToken::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<WorkerMsg>(64);

        let params = inner.params.clone();
        let colloscope = inner.colloscope.clone();
        let handle = std::thread::spawn(move || {
            run_worker(config, options, params, colloscope, 1, cancel, tx);
        });

        let mut saw_ready = false;
        let mut decoded_incumbents: Vec<Colloscope> = Vec::new();
        let mut finished: Option<(SolveOutcome, Option<VisualSnapshot>)> = None;

        while let Some(msg) = rx.blocking_recv() {
            match msg {
                WorkerMsg::Ready { layout, ir_stats } => {
                    assert!(!saw_ready, "Ready must be emitted once");
                    assert!(!layout.is_empty());
                    assert!(ir_stats.num_base_vars > 0);
                    saw_ready = true;
                }
                WorkerMsg::Snapshot(_) => {
                    assert!(saw_ready, "Snapshots must follow Ready");
                }
                WorkerMsg::Incumbent {
                    solution,
                    colloscope,
                } => {
                    assert!(saw_ready, "Incumbent must follow Ready");
                    assert!(solution.objective.is_finite());
                    decoded_incumbents.push(*colloscope);
                }
                WorkerMsg::Finished {
                    outcome,
                    final_snapshot,
                } => {
                    assert!(saw_ready, "Finished must follow Ready");
                    finished = Some((*outcome, final_snapshot.map(|s| *s)));
                }
                WorkerMsg::Failed(err) => {
                    panic!("unexpected portfolio worker failure on hogwarts: {err}");
                }
            }
        }

        handle.join().expect("worker thread should not panic");

        assert!(saw_ready, "expected Ready message");
        assert!(
            !decoded_incumbents.is_empty(),
            "expected at least one decoded incumbent colloscope"
        );
        let (outcome, final_snapshot) = finished.expect("expected Finished message");
        assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
        assert!(outcome.best_solution.is_some());
        assert!(
            final_snapshot.is_some(),
            "Finished must carry the final snapshot for visual consistency"
        );
    }

    #[test]
    fn run_worker_respects_pre_cancelled_token() {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let options = IrSolveOptions::default();
        let cancel = CancelToken::new();
        cancel.cancel();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<WorkerMsg>(16);

        run_worker(
            config,
            options,
            inner.params,
            inner.colloscope,
            1,
            cancel,
            tx,
        );

        assert!(
            rx.try_recv().is_err(),
            "pre-cancelled worker should exit immediately without sending any messages"
        );
    }

    #[test]
    fn run_worker_stops_promptly_when_cancelled_mid_solve() {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let options = IrSolveOptions {
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: None,
            fixed_seed: Some(7),
            epoch_backtrack_budget: 128,
            threads: Some(2),
        };
        let cancel = CancelToken::new();
        let worker_cancel = cancel.clone();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<WorkerMsg>(32);

        let params = inner.params.clone();
        let colloscope = inner.colloscope.clone();
        let handle = std::thread::spawn(move || {
            run_worker(config, options, params, colloscope, 1, worker_cancel, tx);
        });

        let mut cancelled = false;
        let mut saw_finished = false;
        while let Some(msg) = rx.blocking_recv() {
            match msg {
                WorkerMsg::Ready { .. } | WorkerMsg::Snapshot(_) | WorkerMsg::Incumbent { .. } => {
                    if !cancelled {
                        cancel.cancel();
                        cancelled = true;
                    }
                }
                WorkerMsg::Finished { outcome, .. } => {
                    saw_finished = true;
                    assert_eq!(outcome.status, SolveStatus::Stopped);
                }
                WorkerMsg::Failed(err) => {
                    panic!("unexpected worker failure on cancel test: {err}");
                }
            }
        }

        handle.join().expect("worker thread should exit cleanly");
        assert!(cancelled, "expected at least Ready before cancellation");
        assert!(saw_finished, "expected clean Finished(Stopped) on cancel");
    }
}
