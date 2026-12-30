//! Non-modal GTK4 window hosting the real-time cooperative IR + exact ILP solver
//! (HiGHS) dashboard, vector [`ConvergenceChart`], GPU-rendered
//! [`ColloscopeMinimap`], per-worker detail tabs, and permanently integrated exact-solver
//! console (Plans 6–6b).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use adw::prelude::{AdwDialogExt, AlertDialogExt, AlertDialogExtManual};
use gtk::glib;
use gtk::pango;
use gtk::prelude::{
    BoxExt, ButtonExt, Cast, CheckButtonExt, GridExt, GtkWindowExt, OrientableExt, ToggleButtonExt,
    WidgetExt,
};
use relm4::{Component, ComponentParts, ComponentSender, RelmWidgetExt, adw, gtk};

use collomatique_constraints_colloscopes::{
    CompiledEvaluator, ConfiguredConstraintDesc, ConfiguredIrModel, ConfiguredObjectiveTag,
    CooperativeEvent, EngineMode, EngineSlotPlan, EvalScratch, ExactPhase, ExactTelemetry,
    ParetoArchive, ParetoRole, SolveConfig, Var, decode_ir_solution, label_pareto_archive,
    solve_configured_ir_cooperative_with_telemetry,
};
use collomatique_ir_solver::{
    CancelToken, IncumbentSolution, IrSolverEvent, SolveOutcome, SolveStatus, SolverStats,
    VisualSnapshot,
};
use collomatique_model_ir::IrStats;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::{GroupListId, InnerData, StudentId};

use crate::editor::ir_solver::candidates::{
    CandidateOrigin, CandidateSolution, CandidateStore, PreparedCandidate,
};
use crate::editor::ir_solver::convergence_chart::{
    ConvergenceChart, ConvergenceSeries, ScaleMode, format_time_label,
};
use crate::editor::ir_solver::exact_console::ConsoleRingBuffer;
use crate::editor::ir_solver::minimap::{
    ColloscopeMinimap, MinimapFrame, MinimapLayout, extract_root_fixed_mask,
};
use crate::editor::ir_solver::pareto_list::{ParetoCandidatesCard, format_signed_objective_delta};
use crate::editor::ir_solver::score_breakdown::{
    DeltaDirection, ScoreBreakdown, compute_score_breakdown, format_score_delta,
};
use crate::editor::ir_solver::worker_views::{
    DASHBOARD_TAB, DashboardCardWidgets, EXACT_TAB, ExactWorkerUi, HeuristicWorkerState,
    HeuristicWorkerUi, ensure_solver_tabs_css, format_count, format_dashboard_card_subtitle,
    format_exact_card_preview, format_exact_metrics, format_gap, format_objective,
    valid_dual_bound,
};
use crate::editor::ir_solver::{IrSolveOptions, IrSolveStopMode};

/// Wall-clock refresh period for the elapsed timer and live convergence X-axis.
const REFRESH_INTERVAL: Duration = Duration::from_millis(250);

/// Bounded worker-to-UI channel capacity: snapshots and console log batches use
/// `try_send` and drop silently on backpressure while `Ready`, `Incumbent`,
/// phase-transition `ExactStatus`, `Finished`, and `Failed` use `blocking_send`
/// and are never lost.
const WORKER_CHANNEL_CAPACITY: usize = 64;

/// Number of live console lines shown on the dashboard exact-solver summary card.
const EXACT_CARD_PREVIEW_LINES: usize = 4;

/// Fixed width (px) of the right-hand score-breakdown column when the convergence
/// chart is hidden (first-solution search mode).
const BREAKDOWN_SIDEBAR_WIDTH: i32 = 320;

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
        breakdown: Box<ScoreBreakdown>,
        origin: CandidateOrigin,
        found_at_ms: u64,
    },
    ParetoArchive {
        candidates: Vec<PreparedCandidate>,
        front_size: usize,
        active_axes: Vec<bool>,
    },
    ExactStatus(Box<ExactTelemetry>),
    ExactLogBatch(Vec<String>),
    Finished {
        outcome: Box<SolveOutcome>,
        final_snapshots: Vec<VisualSnapshot>,
        final_pareto: Option<(Vec<PreparedCandidate>, usize, Vec<bool>)>,
    },
    Failed(String),
}

/// Decode and label a [`ParetoArchive`] off the UI thread, reusing cached `(Colloscope,
/// ScoreBreakdown)` pairs by [`collomatique_ir_solver::ParetoSolution::id`] and pruning
/// stale cache entries to the current archive's IDs (`<= 8`).
fn prepare_pareto_archive(
    archive: &ParetoArchive,
    params: &Parameters,
    ir: &ConfiguredIrModel,
    fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    breakdown_evaluator: &CompiledEvaluator<Var, ConfiguredConstraintDesc, ConfiguredObjectiveTag>,
    breakdown_scratch: &mut EvalScratch,
    decode_cache: &mut HashMap<u64, Arc<(Colloscope, ScoreBreakdown)>>,
) -> Option<(Vec<PreparedCandidate>, usize, Vec<bool>)> {
    if archive.solutions.is_empty() {
        decode_cache.clear();
        return None;
    }

    let labels = label_pareto_archive(archive);
    let mut prepared = Vec::with_capacity(archive.solutions.len());

    for (sol, label) in archive.solutions.iter().zip(labels) {
        let decoded_entry = if let Some(cached) = decode_cache.get(&sol.id) {
            Arc::clone(cached)
        } else {
            let Some(decoded) = decode_ir_solution(params, ir, fixed_group_lists, &sol.base_values)
            else {
                continue;
            };
            let breakdown = compute_score_breakdown(
                breakdown_evaluator,
                &sol.base_values,
                sol.objective,
                breakdown_scratch,
            );
            let entry = Arc::new((decoded, breakdown));
            decode_cache.insert(sol.id, Arc::clone(&entry));
            entry
        };

        let inc_solution = IncumbentSolution {
            base_values: sol.base_values.clone(),
            objective: sol.objective,
            stats: SolverStats {
                best_objective: Some(sol.objective),
                elapsed_ms: sol.found_at_ms,
                ..SolverStats::default()
            },
            source: sol.source,
        };

        prepared.push(PreparedCandidate {
            pareto_id: sol.id,
            role: sol.role.clone(),
            label,
            solution: inc_solution,
            colloscope: decoded_entry.0.clone(),
            breakdown: decoded_entry.1.clone(),
            axis_scores: sol.axis_scores.clone(),
            found_at_ms: sol.found_at_ms,
            origin: CandidateOrigin::from_incumbent_source(sol.source),
        });
    }

    decode_cache.retain(|id, _| archive.solutions.iter().any(|sol| sol.id == *id));

    if prepared.is_empty() {
        None
    } else {
        Some((prepared, archive.front_size, archive.active_axes.clone()))
    }
}

/// Execute IR construction, minimap layout precomputation, per-incumbent score
/// breakdown evaluation, and cooperative IR + exact ILP (HiGHS) solving
/// off the UI thread, streaming structured telemetry over `tx`.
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

    let breakdown_evaluator = CompiledEvaluator::from_model(&ir);
    let mut breakdown_scratch = breakdown_evaluator.new_scratch();
    let mut pareto_decode_cache: HashMap<u64, Arc<(Colloscope, ScoreBreakdown)>> = HashMap::new();

    let coop_cfg = options.to_cooperative_config(fallback_seed);
    let mut last_worker_snapshots: BTreeMap<Option<usize>, VisualSnapshot> = BTreeMap::new();
    let mut last_exact_phase: Option<ExactPhase> = None;
    let mut decode_error: Option<String> = None;
    let mut sent_finished = false;

    let solve_res = solve_configured_ir_cooperative_with_telemetry(
        &params,
        &ir,
        &coop_cfg,
        &cancel,
        |ev| match ev {
            CooperativeEvent::Solver(IrSolverEvent::Snapshot(snap)) => {
                last_worker_snapshots.insert(snap.worker_id, snap.clone());
                // Drop silently on backpressure so solver threads are never throttled by UI rendering.
                let _ = tx.try_send(WorkerMsg::Snapshot(Box::new(snap)));
            }
            CooperativeEvent::Solver(IrSolverEvent::Incumbent(sol)) => {
                match decode_ir_solution(&params, &ir, &fixed_group_lists, &sol.base_values) {
                    Some(decoded) => {
                        let breakdown = compute_score_breakdown(
                            &breakdown_evaluator,
                            &sol.base_values,
                            sol.objective,
                            &mut breakdown_scratch,
                        );
                        let origin = CandidateOrigin::from_incumbent_source(sol.source);
                        let found_at_ms = sol.stats.elapsed_ms;
                        if tx
                            .blocking_send(WorkerMsg::Incumbent {
                                solution: Box::new(sol),
                                colloscope: Box::new(decoded),
                                breakdown: Box::new(breakdown),
                                origin,
                                found_at_ms,
                            })
                            .is_err()
                        {
                            cancel.cancel();
                        }
                    }
                    None => {
                        if decode_error.is_none() {
                            decode_error = Some(
                                "Le solveur a renvoyé une solution qui ne forme pas un colloscope valide."
                                    .to_string(),
                            );
                        }
                        cancel.cancel();
                    }
                }
            }
            CooperativeEvent::Solver(IrSolverEvent::ParetoArchive(archive)) => {
                if let Some((candidates, front_size, active_axes)) = prepare_pareto_archive(
                    &archive,
                    &params,
                    &ir,
                    &fixed_group_lists,
                    &breakdown_evaluator,
                    &mut breakdown_scratch,
                    &mut pareto_decode_cache,
                ) {
                    // Drop silently on backpressure; final archive is guaranteed via `Finished`.
                    let _ = tx.try_send(WorkerMsg::ParetoArchive {
                        candidates,
                        front_size,
                        active_axes,
                    });
                }
            }
            CooperativeEvent::Solver(IrSolverEvent::Finished(outcome)) => {
                if decode_error.is_none() {
                    sent_finished = true;
                    let final_snapshots: Vec<VisualSnapshot> =
                        std::mem::take(&mut last_worker_snapshots)
                            .into_values()
                            .collect();
                    let final_pareto = prepare_pareto_archive(
                        &outcome.pareto_archive,
                        &params,
                        &ir,
                        &fixed_group_lists,
                        &breakdown_evaluator,
                        &mut breakdown_scratch,
                        &mut pareto_decode_cache,
                    );
                    let _ = tx.blocking_send(WorkerMsg::Finished {
                        outcome: Box::new(outcome),
                        final_snapshots,
                        final_pareto,
                    });
                }
            }
            CooperativeEvent::ExactStatus(telemetry) => {
                let phase_changed = last_exact_phase != Some(telemetry.phase);
                last_exact_phase = Some(telemetry.phase);
                if phase_changed {
                    if tx
                        .blocking_send(WorkerMsg::ExactStatus(Box::new(telemetry)))
                        .is_err()
                    {
                        cancel.cancel();
                    }
                } else {
                    let _ = tx.try_send(WorkerMsg::ExactStatus(Box::new(telemetry)));
                }
            }
            CooperativeEvent::ExactLogLines(lines) => {
                if !lines.is_empty() {
                    let _ = tx.try_send(WorkerMsg::ExactLogBatch(lines));
                }
            }
        },
    );

    if let Some(err) = decode_error {
        let _ = tx.blocking_send(WorkerMsg::Failed(err));
    } else if let Err(err) = solve_res {
        let _ = tx.blocking_send(WorkerMsg::Failed(format!(
            "Erreur interne du solveur : {err}"
        )));
    } else if let Ok(outcome) = solve_res
        && !sent_finished
    {
        let final_snapshots: Vec<VisualSnapshot> = last_worker_snapshots.into_values().collect();
        let final_pareto = prepare_pareto_archive(
            &outcome.pareto_archive,
            &params,
            &ir,
            &fixed_group_lists,
            &breakdown_evaluator,
            &mut breakdown_scratch,
            &mut pareto_decode_cache,
        );
        let _ = tx.blocking_send(WorkerMsg::Finished {
            outcome: Box::new(outcome),
            final_snapshots,
            final_pareto,
        });
    }
}

/// Pure frame-selection policy driving the main dashboard [`ColloscopeMinimap`].
///
/// Displays the selected [`CandidateSolution`] when available (preserving frozen
/// periods via `root_fixed_mask`), falling back to the leader/synthesized live
/// snapshot while searching for the first feasible solution, or an empty grid.
pub(crate) fn select_dashboard_minimap_frame(
    layout: &MinimapLayout,
    selected_candidate: Option<&CandidateSolution>,
    fallback_snapshot: Option<&VisualSnapshot>,
    root_fixed_mask: Option<&[bool]>,
) -> MinimapFrame {
    if let Some(cand) = selected_candidate {
        MinimapFrame::from_base_values(layout, cand.base_values(), root_fixed_mask)
    } else if let Some(snap) = fallback_snapshot {
        MinimapFrame::from_snapshot(layout, snap)
    } else {
        MinimapFrame::empty(layout)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusIcon {
    None,
    Spinner,
    Success,
    Error,
    Warning,
}

fn status_icon(phase: &DialogPhase, has_solution: bool) -> StatusIcon {
    match phase {
        DialogPhase::Idle => StatusIcon::None,
        DialogPhase::BuildingIr | DialogPhase::Running => StatusIcon::Spinner,
        DialogPhase::Failed(_) => StatusIcon::Error,
        DialogPhase::Finished(_) if has_solution => StatusIcon::Success,
        DialogPhase::Finished(SolveStatus::Infeasible) => StatusIcon::Error,
        DialogPhase::Finished(
            SolveStatus::Optimal
            | SolveStatus::Stopped
            | SolveStatus::Exhausted
            | SolveStatus::FirstSolutionFound,
        ) => StatusIcon::Warning,
    }
}

fn format_status_kpi(phase: &DialogPhase, has_solution: bool) -> &'static str {
    match phase {
        DialogPhase::Idle => "Prêt",
        DialogPhase::BuildingIr => "Construction…",
        DialogPhase::Running => "En cours",
        DialogPhase::Finished(SolveStatus::Optimal) => "Optimal prouvé",
        DialogPhase::Finished(SolveStatus::FirstSolutionFound) => "1re solution",
        DialogPhase::Finished(SolveStatus::Stopped) => {
            if has_solution {
                "Arrêté"
            } else {
                "Arrêté (sans sol.)"
            }
        }
        DialogPhase::Finished(SolveStatus::Exhausted) => "Exhaustif",
        DialogPhase::Finished(SolveStatus::Infeasible) => "Infaisable",
        DialogPhase::Failed(_) => "Erreur",
    }
}

fn format_bound_and_gap_kpi(
    phase: &DialogPhase,
    best_objective: Option<f64>,
    best_bound: Option<f64>,
) -> String {
    if matches!(phase, DialogPhase::Finished(SolveStatus::Optimal)) && best_objective.is_some() {
        return format!("{} (0,0 %)", format_objective(best_objective));
    }
    let Some(bound) = valid_dual_bound(best_bound) else {
        return "-".to_string();
    };
    let bound_str = format_objective(Some(bound));
    match format_gap(best_objective, Some(bound)) {
        Some(gap_str) => format!("{bound_str} ({gap_str})"),
        None => bound_str,
    }
}

fn format_first_solution_kpi(first_solution_ms: Option<u64>) -> String {
    match first_solution_ms {
        Some(ms) => format_time_label(ms),
        None => "-".to_string(),
    }
}

fn format_solutions_kpi(solutions_found: u64, incumbent_count: u64) -> String {
    if incumbent_count > 0 {
        let total = solutions_found.max(incumbent_count);
        format!(
            "{} ({} amél.)",
            format_count(total),
            format_count(incumbent_count)
        )
    } else {
        format_count(solutions_found)
    }
}

fn format_candidate_header(
    selected: Option<&CandidateSolution>,
    global_best: Option<&CandidateSolution>,
    phase: &DialogPhase,
) -> String {
    if let Some(cand) = selected {
        let score_str = format_objective(Some(cand.objective()));
        let origin_str = cand.origin.short_label();
        if !matches!(cand.role, ParetoRole::GlobalBest)
            && let Some(best) = global_best
            && let Some(delta_str) =
                format_signed_objective_delta(cand.objective() - best.objective())
        {
            return format!("{} · {score_str} ({delta_str}) · {origin_str}", cand.label);
        }
        format!("{} · {score_str} · {origin_str}", cand.label)
    } else {
        match phase {
            DialogPhase::BuildingIr => "Construction du modèle IR…".to_string(),
            DialogPhase::Finished(SolveStatus::Infeasible) => {
                "Aucune solution possible (modèle infaisable)".to_string()
            }
            DialogPhase::Finished(_) => "Aucune solution trouvée".to_string(),
            DialogPhase::Failed(_) => "Échec de la résolution".to_string(),
            DialogPhase::Idle => "Prêt".to_string(),
            DialogPhase::Running => "Recherche de la première solution…".to_string(),
        }
    }
}

fn format_import_button_label(is_running: bool, inspecting_alternative: bool) -> &'static str {
    match (is_running, inspecting_alternative) {
        (true, false) => "Importer la solution",
        (false, false) => "Accepter la solution",
        (true, true) => "Importer l'alternative",
        (false, true) => "Accepter l'alternative",
    }
}

fn format_import_button_tooltip(
    selected: Option<&CandidateSolution>,
    is_running: bool,
    import_redundant: bool,
) -> String {
    if import_redundant && selected.is_some() {
        return "Le document contient déjà cette solution".to_string();
    }
    if let Some(cand) = selected {
        let score_str = format_objective(Some(cand.objective()));
        if is_running {
            format!(
                "Importer « {} » ({score_str}) dans le document ; la résolution continue",
                cand.label
            )
        } else {
            format!(
                "Importer « {} » ({score_str}) et fermer la fenêtre",
                cand.label
            )
        }
    } else if is_running {
        "Importer la solution sélectionnée dans le document ; la résolution continue".to_string()
    } else {
        "Importer la solution sélectionnée et fermer la fenêtre".to_string()
    }
}

/// Global best scalar objective anchored strictly on Slot `0` (`global_best()`), never on
/// an inspected alternative, so global KPIs and dual gap stay exact.
fn compute_best_objective(candidates: &CandidateStore, latest_stats: &SolverStats) -> Option<f64> {
    candidates
        .global_best()
        .map(CandidateSolution::objective)
        .or(latest_stats.best_objective)
}

fn format_engine_mode_summary(mode: EngineMode, slot_plan: EngineSlotPlan) -> String {
    match mode {
        EngineMode::HybridCooperative => {
            if slot_plan.exact_threads > 1 {
                format!(
                    "Hybride ({} IR + {} HiGHS)",
                    slot_plan.heuristic_workers, slot_plan.exact_threads
                )
            } else {
                format!("Hybride ({} IR + HiGHS)", slot_plan.heuristic_workers)
            }
        }
        EngineMode::ExactOnly => {
            if slot_plan.exact_threads > 1 {
                format!("HiGHS ({} fils)", slot_plan.exact_threads)
            } else {
                "HiGHS".to_string()
            }
        }
        EngineMode::HeuristicOnly => {
            if slot_plan.heuristic_workers > 1 {
                format!("Heuristique ({} fils)", slot_plan.heuristic_workers)
            } else {
                "Heuristique".to_string()
            }
        }
    }
}

fn finalize_pending_exact_detail(status: SolveStatus) -> String {
    match status {
        SolveStatus::Infeasible => "Infaisabilité prouvée à la racine".to_string(),
        SolveStatus::FirstSolutionFound => "Première solution déjà trouvée".to_string(),
        SolveStatus::Stopped => "Résolution arrêtée avant le lancement de HiGHS".to_string(),
        _ => "Résolution terminée avant le lancement de HiGHS".to_string(),
    }
}

/// Whether the dashboard should display the time-series convergence chart.
///
/// Hidden when stopping on the first feasible solution with at least one heuristic
/// worker (a single point in time carries no meaningful curve). Kept visible for
/// continuous optimization and for exact-only solves (HiGHS always optimizes
/// continuously even if `FirstSolution` was selected).
pub(crate) const fn should_show_convergence_chart(
    stop_mode: IrSolveStopMode,
    slot_plan: EngineSlotPlan,
) -> bool {
    !(matches!(stop_mode, IrSolveStopMode::FirstSolution) && slot_plan.heuristic_workers > 0)
}

/// Non-modal real-time cooperative IR + exact ILP solver dashboard window.
pub struct Dialog {
    hidden: bool,
    move_front: bool,
    title: String,
    phase: DialogPhase,
    stop_mode: IrSolveStopMode,
    engine_mode: EngineMode,
    slot_plan: EngineSlotPlan,
    pending_close: bool,
    close_confirm_open: bool,
    import_redundant: bool,
    scale_mode: ScaleMode,
    active_tab: String,

    // Imperative GTK4 containers mounted via `#[local_ref]` in `view!`.
    view_stack: adw::ViewStack,
    pane_header_size_group: gtk::SizeGroup,
    cards_strip_box: gtk::Box,
    dashboard_card: DashboardCardWidgets,
    left_breakdown_slot: gtk::Box,
    right_breakdown_slot: gtk::Box,
    breakdown_card: gtk::Box,
    breakdown_inner_title: gtk::Label,
    breakdown_scroller: gtk::ScrolledWindow,
    breakdown_grid: gtk::Grid,
    minimap: ColloscopeMinimap,
    chart: ConvergenceChart,
    pareto_card: ParetoCandidatesCard,

    // Solver & telemetry state.
    cancel: Option<CancelToken>,
    layout: Option<Arc<MinimapLayout>>,
    ir_stats: Option<IrStats>,
    root_fixed_mask: Option<Vec<bool>>,
    fallback_snapshot: Option<VisualSnapshot>,
    latest_stats: SolverStats,
    candidates: CandidateStore,
    incumbent_count: u64,
    first_solution_ms: Option<u64>,
    leader_worker_id: usize,
    worker_states: Vec<HeuristicWorkerState>,
    worker_uis: Vec<HeuristicWorkerUi>,
    exact_telemetry: Option<ExactTelemetry>,
    exact_console_buf: ConsoleRingBuffer,
    exact_console_synced: u64,
    exact_ui: Option<ExactWorkerUi>,

    run_gen: u64,
    run_start: Option<Instant>,
    solve_start: Option<Instant>,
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
    SetScaleMode(ScaleMode),
    SelectCandidate(usize),
    SelectTab(String),
    ActiveTabChanged(String),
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

    fn is_optimal(&self) -> bool {
        matches!(self.phase, DialogPhase::Finished(SolveStatus::Optimal))
    }

    fn has_solution(&self) -> bool {
        self.candidates.selected().is_some()
    }

    fn best_objective(&self) -> Option<f64> {
        compute_best_objective(&self.candidates, &self.latest_stats)
    }

    fn effective_dual_bound(&self) -> Option<f64> {
        let stats_bound = valid_dual_bound(self.latest_stats.best_bound);
        let exact_bound = self
            .exact_telemetry
            .as_ref()
            .and_then(|t| valid_dual_bound(t.dual_bound));
        match (stats_bound, exact_bound) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }

    fn elapsed_duration(&self) -> Duration {
        match (self.run_start, self.run_end) {
            (Some(s), Some(e)) => e.saturating_duration_since(s),
            (Some(s), None) => s.elapsed(),
            _ => Duration::ZERO,
        }
    }

    fn solve_elapsed_ms(&self) -> u64 {
        match (self.solve_start, self.run_end) {
            (Some(s), Some(e)) => e.saturating_duration_since(s).as_millis() as u64,
            (Some(s), None) => s.elapsed().as_millis() as u64,
            _ => 0,
        }
    }

    fn status_icon(&self) -> StatusIcon {
        status_icon(&self.phase, self.has_solution())
    }

    fn status_kpi(&self) -> &'static str {
        format_status_kpi(&self.phase, self.has_solution())
    }

    fn elapsed_kpi(&self) -> String {
        format_elapsed(self.elapsed_duration())
    }

    fn best_score_kpi(&self) -> String {
        format_objective(self.best_objective())
    }

    fn show_bound_kpi(&self) -> bool {
        self.slot_plan.run_exact || self.effective_dual_bound().is_some()
    }

    fn show_convergence_chart(&self) -> bool {
        should_show_convergence_chart(self.stop_mode, self.slot_plan)
    }

    fn show_pareto_list(&self) -> bool {
        self.show_convergence_chart() && self.candidates.len() > 1
    }

    fn sync_breakdown_placement(&self) {
        let show_chart = self.show_convergence_chart();
        let target_slot = if show_chart {
            &self.left_breakdown_slot
        } else {
            &self.right_breakdown_slot
        };
        if self.breakdown_card.parent().as_ref() != Some(target_slot.upcast_ref()) {
            if let Some(prev_parent) = self.breakdown_card.parent()
                && let Ok(prev_box) = prev_parent.downcast::<gtk::Box>()
            {
                prev_box.remove(&self.breakdown_card);
            }
            target_slot.append(&self.breakdown_card);
        }
        self.breakdown_inner_title.set_visible(show_chart);
        self.breakdown_card.set_vexpand(!show_chart);
        self.breakdown_scroller.set_vexpand(!show_chart);
        if show_chart {
            self.breakdown_scroller.set_max_content_height(140);
            self.breakdown_scroller.set_margin_top(0);
            self.breakdown_scroller.set_margin_bottom(8);
            self.breakdown_scroller.set_margin_start(10);
            self.breakdown_scroller.set_margin_end(10);
            self.breakdown_grid.set_row_spacing(4);
        } else {
            self.breakdown_scroller.set_max_content_height(-1);
            self.breakdown_scroller.set_margin_top(10);
            self.breakdown_scroller.set_margin_bottom(10);
            self.breakdown_scroller.set_margin_start(12);
            self.breakdown_scroller.set_margin_end(12);
            self.breakdown_grid.set_row_spacing(8);
        }
    }

    fn bound_and_gap_kpi(&self) -> String {
        format_bound_and_gap_kpi(
            &self.phase,
            self.best_objective(),
            self.effective_dual_bound(),
        )
    }

    fn first_solution_kpi(&self) -> String {
        format_first_solution_kpi(self.first_solution_ms)
    }

    fn solutions_kpi(&self) -> String {
        format_solutions_kpi(self.latest_stats.solutions_found, self.incumbent_count)
    }

    fn engines_kpi(&self) -> String {
        format_engine_mode_summary(self.engine_mode, self.slot_plan)
    }

    fn candidate_header(&self) -> String {
        format_candidate_header(
            self.candidates.selected(),
            self.candidates.global_best(),
            &self.phase,
        )
    }

    fn import_button_label(&self) -> &'static str {
        format_import_button_label(
            self.is_running(),
            self.candidates.is_inspecting_alternative(),
        )
    }

    fn import_button_tooltip(&self) -> String {
        format_import_button_tooltip(
            self.candidates.selected(),
            self.is_running(),
            self.import_redundant,
        )
    }

    fn failure_message(&self) -> &str {
        match &self.phase {
            DialogPhase::Failed(msg) => msg.as_str(),
            _ => "",
        }
    }

    fn leader_or_fallback_snapshot(&self) -> Option<&VisualSnapshot> {
        self.worker_states
            .get(self.leader_worker_id)
            .and_then(|w| w.latest_snapshot.as_ref())
            .or(self.fallback_snapshot.as_ref())
    }

    fn refresh_dashboard_minimap(&self) {
        let Some(layout) = self.layout.as_deref() else {
            return;
        };
        let frame = select_dashboard_minimap_frame(
            layout,
            self.candidates.selected(),
            self.leader_or_fallback_snapshot(),
            self.root_fixed_mask.as_deref(),
        );
        self.dashboard_card.minimap.set_frame(frame.clone());
        self.minimap.set_frame(frame);
    }

    fn refresh_dashboard_card_subtitle(&self) {
        let finished_status = match self.phase {
            DialogPhase::Finished(status) => Some(status),
            _ => None,
        };
        let subtitle = format_dashboard_card_subtitle(
            self.best_objective(),
            self.effective_dual_bound(),
            finished_status,
        );
        self.dashboard_card.set_subtitle(&subtitle);
    }

    fn update_charts(&self, update: impl Fn(&mut ConvergenceSeries)) {
        self.chart.update_series(&update);
        if self.show_convergence_chart() {
            self.dashboard_card.chart.update_series(&update);
        }
    }

    fn refresh_breakdown_grid(&self) {
        while let Some(child) = self.breakdown_grid.first_child() {
            self.breakdown_grid.remove(&child);
        }

        let comparison_ref = if self.candidates.is_inspecting_alternative() {
            self.candidates.global_best()
        } else {
            None
        };
        if comparison_ref.is_some() {
            self.breakdown_inner_title
                .set_label("Décomposition du score · écart vs Meilleure globale");
        } else {
            self.breakdown_inner_title
                .set_label("Décomposition du score par famille");
        }
        let col_span = if comparison_ref.is_some() { 3 } else { 2 };

        let Some(cand) = self.candidates.selected() else {
            let msg = if self.is_running() {
                "En attente de la première solution…"
            } else {
                "Aucune décomposition disponible"
            };
            let placeholder = gtk::Label::new(Some(msg));
            placeholder.add_css_class("caption");
            placeholder.add_css_class("dimmed");
            placeholder.set_halign(gtk::Align::Start);
            self.breakdown_grid.attach(&placeholder, 0, 0, col_span, 1);
            return;
        };

        if cand.breakdown.is_empty() {
            let placeholder = gtk::Label::new(Some("Aucune famille d'objectif active"));
            placeholder.add_css_class("caption");
            placeholder.add_css_class("dimmed");
            placeholder.set_halign(gtk::Align::Start);
            self.breakdown_grid.attach(&placeholder, 0, 0, col_span, 1);
            return;
        }

        for (row, item) in cand.breakdown.items.iter().enumerate() {
            let is_zero = item.score.abs() <= 1e-9;

            let name_label = gtk::Label::new(Some(item.label));
            name_label.add_css_class("caption");
            if is_zero {
                name_label.add_css_class("dimmed");
            }
            name_label.set_halign(gtk::Align::Start);
            name_label.set_xalign(0.0);
            name_label.set_hexpand(true);
            name_label.set_ellipsize(pango::EllipsizeMode::End);
            name_label.set_max_width_chars(30);

            let score_text = format_objective(Some(item.score));
            let score_label = gtk::Label::new(Some(&score_text));
            score_label.add_css_class("caption");
            score_label.add_css_class("numeric");
            if is_zero {
                score_label.add_css_class("dimmed");
            }
            score_label.set_halign(gtk::Align::End);
            score_label.set_xalign(1.0);

            self.breakdown_grid.attach(&name_label, 0, row as i32, 1, 1);
            self.breakdown_grid
                .attach(&score_label, 1, row as i32, 1, 1);

            if let Some(best) = comparison_ref {
                let item_delta = cand.breakdown.delta_for_tag(item.tag, &best.breakdown);
                if let Some(delta_text) = format_score_delta(item_delta) {
                    let delta_label = gtk::Label::new(Some(&delta_text));
                    delta_label.add_css_class("caption");
                    delta_label.add_css_class("numeric");
                    match item_delta.direction {
                        DeltaDirection::Better => delta_label.add_css_class("success"),
                        DeltaDirection::Worse => delta_label.add_css_class("warning"),
                        DeltaDirection::Equal => {}
                    }
                    delta_label.set_halign(gtk::Align::End);
                    delta_label.set_xalign(1.0);
                    delta_label.set_use_markup(false);
                    self.breakdown_grid
                        .attach(&delta_label, 2, row as i32, 1, 1);
                }
            }
        }
    }

    fn set_leader_worker(&mut self, new_leader: usize) {
        if new_leader >= self.worker_states.len() || self.leader_worker_id == new_leader {
            return;
        }
        let old_leader = self.leader_worker_id;
        self.leader_worker_id = new_leader;
        if let Some(old_state) = self.worker_states.get_mut(old_leader) {
            old_state.is_leader = false;
        }
        if let Some(new_state) = self.worker_states.get_mut(new_leader) {
            new_state.is_leader = true;
        }
        let layout = self.layout.as_deref();
        for wid in [old_leader, new_leader] {
            if let (Some(st), Some(ui)) = (self.worker_states.get(wid), self.worker_uis.get(wid)) {
                ui.update_card(st, layout);
                if self.active_tab == ui.page_name {
                    ui.update_tab(st, layout, self.ir_stats);
                }
            }
        }
    }

    fn sync_exact_console_to_tab(&mut self) {
        let Some(exact_ui) = &self.exact_ui else {
            return;
        };
        let total = self.exact_console_buf.total_received();
        let missed = total.saturating_sub(self.exact_console_synced);
        if missed == 0 {
            return;
        }
        if missed <= self.exact_console_buf.len() as u64 {
            let delta = self.exact_console_buf.tail(missed as usize);
            exact_ui.tab.console.append_lines(&delta);
        } else {
            exact_ui
                .tab
                .console
                .replace_from_ring(&self.exact_console_buf);
        }
        self.exact_console_synced = total;
    }

    fn refresh_exact_card(&self) {
        let Some(exact_ui) = &self.exact_ui else {
            return;
        };
        let metrics = format_exact_metrics(self.exact_telemetry.as_ref(), self.best_objective());
        let preview = format_exact_card_preview(
            &self.exact_console_buf,
            self.exact_telemetry.as_ref(),
            EXACT_CARD_PREVIEW_LINES,
        );
        exact_ui.card.update(&metrics, &preview);
    }

    fn refresh_exact_tab(&mut self) {
        let metrics = format_exact_metrics(self.exact_telemetry.as_ref(), self.best_objective());
        if let Some(exact_ui) = &self.exact_ui {
            exact_ui.tab.update_metrics(&metrics);
        }
        self.sync_exact_console_to_tab();
    }

    fn refresh_active_tab(&mut self) {
        let layout = self.layout.as_deref();
        // The bottom visual tab strip is permanently visible across all tabs.
        self.refresh_dashboard_minimap();
        self.refresh_dashboard_card_subtitle();
        for (state, ui) in self.worker_states.iter().zip(self.worker_uis.iter()) {
            ui.update_card(state, layout);
        }
        self.refresh_exact_card();

        if self.active_tab == EXACT_TAB {
            self.refresh_exact_tab();
        } else if self.active_tab != DASHBOARD_TAB {
            for (state, ui) in self.worker_states.iter().zip(self.worker_uis.iter()) {
                if self.active_tab == ui.page_name {
                    ui.update_tab(state, layout, self.ir_stats);
                    break;
                }
            }
        }
    }

    fn finalize_pending_exact_telemetry(&mut self, status: SolveStatus) {
        if self.slot_plan.run_exact
            && let Some(tel) = &mut self.exact_telemetry
            && !matches!(
                tel.phase,
                ExactPhase::Done | ExactPhase::Skipped | ExactPhase::Failed
            )
        {
            tel.phase = ExactPhase::Skipped;
            if tel.status_detail.is_none() {
                tel.status_detail = Some(finalize_pending_exact_detail(status));
            }
        }
    }

    fn rebuild_engine_views(&mut self, sender: &ComponentSender<Self>) {
        // Switch back to the permanent dashboard page BEFORE removing dynamic pages
        // so GTK never emits spurious `visible-child-name` switches to sibling pages.
        self.active_tab = DASHBOARD_TAB.to_string();
        self.view_stack.set_visible_child_name(DASHBOARD_TAB);
        self.dashboard_card.card_button.set_active(true);

        for ui in self.worker_uis.drain(..) {
            self.pane_header_size_group
                .remove_widget(&ui.tab.left_header);
            self.pane_header_size_group
                .remove_widget(&ui.tab.right_header);
            ui.card.card_button.set_group(gtk::ToggleButton::NONE);
            self.view_stack.remove(&ui.tab.page_root);
            self.cards_strip_box.remove(&ui.card.card_button);
        }
        if let Some(exact_ui) = self.exact_ui.take() {
            self.pane_header_size_group
                .remove_widget(&exact_ui.tab.left_header);
            self.pane_header_size_group
                .remove_widget(&exact_ui.tab.right_header);
            exact_ui.card.card_button.set_group(gtk::ToggleButton::NONE);
            self.view_stack.remove(&exact_ui.tab.page_root);
            self.cards_strip_box.remove(&exact_ui.card.card_button);
        }

        self.worker_states.clear();
        self.leader_worker_id = 0;

        for wid in 0..self.slot_plan.heuristic_workers {
            let is_leader = wid == self.leader_worker_id;
            let state = HeuristicWorkerState::new(wid, is_leader);
            let input_sender = sender.input_sender().clone();
            let ui = HeuristicWorkerUi::new(
                wid,
                is_leader,
                &self.dashboard_card.card_button,
                move |tab_name| {
                    input_sender.emit(DialogInput::SelectTab(tab_name));
                },
            );

            self.pane_header_size_group.add_widget(&ui.tab.left_header);
            self.pane_header_size_group.add_widget(&ui.tab.right_header);
            self.view_stack
                .add_named(&ui.tab.page_root, Some(&state.page_name()));
            self.cards_strip_box.append(&ui.card.card_button);

            self.worker_states.push(state);
            self.worker_uis.push(ui);
        }

        self.exact_console_buf.clear();
        self.exact_console_synced = 0;

        if self.slot_plan.run_exact {
            let initial_phase = if self.slot_plan.heuristic_workers == 0 {
                ExactPhase::LoweringIlp
            } else {
                ExactPhase::WaitingWarmStart
            };
            let initial_tel = ExactTelemetry {
                phase: initial_phase,
                ..Default::default()
            };
            let input_sender = sender.input_sender().clone();
            let exact_ui = ExactWorkerUi::new(
                self.slot_plan.exact_threads,
                &self.dashboard_card.card_button,
                move |tab_name| {
                    input_sender.emit(DialogInput::SelectTab(tab_name));
                },
            );

            self.pane_header_size_group
                .add_widget(&exact_ui.tab.left_header);
            self.pane_header_size_group
                .add_widget(&exact_ui.tab.right_header);
            self.view_stack
                .add_named(&exact_ui.tab.page_root, Some(EXACT_TAB));
            self.cards_strip_box.append(&exact_ui.card.card_button);

            self.exact_telemetry = Some(initial_tel);
            self.exact_ui = Some(exact_ui);
            self.refresh_exact_card();
        } else {
            self.exact_telemetry = None;
            self.exact_ui = None;
        }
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
            set_default_size: (1020, 700),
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
                    },

                    pack_end = &gtk::Button {
                        add_css_class: "suggested-action",
                        #[watch]
                        set_label: model.import_button_label(),
                        #[watch]
                        set_sensitive: model.has_solution() && !model.import_redundant,
                        #[watch]
                        set_tooltip: &model.import_button_tooltip(),
                        connect_clicked => DialogInput::ImportRequest,
                    },
                },

                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_hexpand: true,
                    set_vexpand: true,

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
                            set_label: "Erreur du solveur",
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

                    // Phase: Running / Finished / Idle:
                    //   1. Permanent global KPI strip + Stop button (top)
                    //   2. Central active view (`adw::ViewStack`)
                    //   3. Permanent visual thumbnail tab bar (bottom)
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_hexpand: true,
                        set_vexpand: true,
                        #[watch]
                        set_visible: !matches!(
                            model.phase,
                            DialogPhase::BuildingIr | DialogPhase::Failed(_)
                        ),

                        // 1. Curated permanent KPI strip (visible across all views).
                        gtk::Box {
                            add_css_class: "card",
                            set_orientation: gtk::Orientation::Horizontal,
                            set_hexpand: true,
                            set_margin_top: 10,
                            set_margin_start: 12,
                            set_margin_end: 12,

                            adw::WrapBox {
                                set_child_spacing: 18,
                                set_line_spacing: 8,
                                set_hexpand: true,
                                set_margin_top: 8,
                                set_margin_bottom: 8,
                                set_margin_start: 14,
                                set_margin_end: 14,

                                // Status + icon
                                append = &gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_spacing: 2,

                                    gtk::Label {
                                        add_css_class: "caption",
                                        add_css_class: "dimmed",
                                        set_halign: gtk::Align::Start,
                                        set_label: "Statut",
                                    },
                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 6,
                                        set_valign: gtk::Align::Center,

                                        adw::Spinner {
                                            set_valign: gtk::Align::Center,
                                            #[watch]
                                            set_visible: model.status_icon() == StatusIcon::Spinner,
                                        },
                                        gtk::Image::from_icon_name("object-select-symbolic") {
                                            set_pixel_size: 16,
                                            add_css_class: "success",
                                            set_valign: gtk::Align::Center,
                                            #[watch]
                                            set_visible: model.status_icon() == StatusIcon::Success,
                                        },
                                        gtk::Image::from_icon_name("dialog-error-symbolic") {
                                            set_pixel_size: 16,
                                            add_css_class: "error",
                                            set_valign: gtk::Align::Center,
                                            #[watch]
                                            set_visible: model.status_icon() == StatusIcon::Error,
                                        },
                                        gtk::Image::from_icon_name("dialog-warning-symbolic") {
                                            set_pixel_size: 16,
                                            add_css_class: "warning",
                                            set_valign: gtk::Align::Center,
                                            #[watch]
                                            set_visible: model.status_icon() == StatusIcon::Warning,
                                        },
                                        gtk::Label {
                                            add_css_class: "heading",
                                            set_halign: gtk::Align::Start,
                                            set_use_markup: false,
                                            #[watch]
                                            set_label: model.status_kpi(),
                                        },
                                    },
                                },

                                // Temps écoulé
                                append = &gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_spacing: 2,

                                    gtk::Label {
                                        add_css_class: "caption",
                                        add_css_class: "dimmed",
                                        set_halign: gtk::Align::Start,
                                        set_label: "Temps",
                                    },
                                    gtk::Label {
                                        add_css_class: "heading",
                                        add_css_class: "numeric",
                                        set_halign: gtk::Align::Start,
                                        set_use_markup: false,
                                        #[watch]
                                        set_label: &model.elapsed_kpi(),
                                    },
                                },

                                // Meilleur score
                                append = &gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_spacing: 2,

                                    gtk::Label {
                                        add_css_class: "caption",
                                        add_css_class: "dimmed",
                                        set_halign: gtk::Align::Start,
                                        set_label: "Meilleur score",
                                    },
                                    gtk::Label {
                                        add_css_class: "heading",
                                        add_css_class: "numeric",
                                        set_halign: gtk::Align::Start,
                                        set_use_markup: false,
                                        #[watch]
                                        set_label: &model.best_score_kpi(),
                                    },
                                },

                                // Borne duale & Écart (when the exact solver is active or dual bound is known)
                                append = &gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_spacing: 2,
                                    #[watch]
                                    set_visible: model.show_bound_kpi(),

                                    gtk::Label {
                                        add_css_class: "caption",
                                        add_css_class: "dimmed",
                                        set_halign: gtk::Align::Start,
                                        set_label: "Borne & Écart",
                                    },
                                    gtk::Label {
                                        add_css_class: "heading",
                                        add_css_class: "numeric",
                                        set_halign: gtk::Align::Start,
                                        set_use_markup: false,
                                        #[watch]
                                        set_label: &model.bound_and_gap_kpi(),
                                    },
                                },

                                // 1re solution
                                append = &gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_spacing: 2,

                                    gtk::Label {
                                        add_css_class: "caption",
                                        add_css_class: "dimmed",
                                        set_halign: gtk::Align::Start,
                                        set_label: "1re solution",
                                    },
                                    gtk::Label {
                                        add_css_class: "heading",
                                        add_css_class: "numeric",
                                        set_halign: gtk::Align::Start,
                                        set_use_markup: false,
                                        #[watch]
                                        set_label: &model.first_solution_kpi(),
                                    },
                                },

                                // Solutions / Améliorations
                                append = &gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_spacing: 2,

                                    gtk::Label {
                                        add_css_class: "caption",
                                        add_css_class: "dimmed",
                                        set_halign: gtk::Align::Start,
                                        set_label: "Solutions",
                                    },
                                    gtk::Label {
                                        add_css_class: "heading",
                                        add_css_class: "numeric",
                                        set_halign: gtk::Align::Start,
                                        set_use_markup: false,
                                        #[watch]
                                        set_label: &model.solutions_kpi(),
                                    },
                                },

                                // Moteurs
                                append = &gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_spacing: 2,

                                    gtk::Label {
                                        add_css_class: "caption",
                                        add_css_class: "dimmed",
                                        set_halign: gtk::Align::Start,
                                        set_label: "Moteurs",
                                    },
                                    gtk::Label {
                                        add_css_class: "heading",
                                        set_halign: gtk::Align::Start,
                                        set_use_markup: false,
                                        #[watch]
                                        set_label: &model.engines_kpi(),
                                    },
                                },
                            },

                            gtk::Button {
                                set_tooltip_text: Some("Arrêter la recherche"),
                                set_valign: gtk::Align::Center,
                                set_margin_end: 10,
                                #[watch]
                                set_visible: model.is_running(),
                                connect_clicked => DialogInput::StopSolve,

                                #[wrap(Some)]
                                set_child = &adw::ButtonContent {
                                    set_icon_name: "media-playback-stop-symbolic",
                                    set_label: "Arrêter",
                                },
                            },
                        },

                        // 2. Central active display area (switches between Dashboard, Heuristic k, HiGHS).
                        #[local_ref]
                        view_stack_widget -> adw::ViewStack {
                            set_hexpand: true,
                            set_vexpand: true,
                        },

                        // 3. Permanent visual thumbnail tab bar at the bottom.
                        gtk::Separator {
                            set_orientation: gtk::Orientation::Horizontal,
                        },

                        gtk::Box {
                            add_css_class: "solver-tab-bar",
                            set_orientation: gtk::Orientation::Vertical,
                            set_hexpand: true,

                            gtk::ScrolledWindow {
                                set_policy: (gtk::PolicyType::Automatic, gtk::PolicyType::Never),
                                set_propagate_natural_height: true,
                                set_hexpand: true,
                                set_margin_top: 8,
                                set_margin_bottom: 8,
                                set_margin_start: 12,
                                set_margin_end: 12,

                                #[local_ref]
                                cards_strip_widget -> gtk::Box {},
                            },
                        },
                    },
                },
            },
        },

        // Detached main dashboard page registered once into `view_stack` in `init()`.
        // Adaptive two-column central area:
        //   - Continuous optimization (50/50): Left (Minimap + compact score breakdown),
        //     Right (ConvergenceChart).
        //   - First-solution search (asymmetrical): Left (expanded full-height Minimap),
        //     Right (fixed-width full-height score breakdown).
        dashboard_page = gtk::Box {
            set_orientation: gtk::Orientation::Horizontal,
            set_spacing: 10,
            set_hexpand: true,
            set_vexpand: true,
            set_margin_top: 10,
            set_margin_bottom: 10,
            set_margin_start: 12,
            set_margin_end: 12,
            #[watch]
            set_homogeneous: model.show_convergence_chart(),

            // Left column: Selected candidate minimap (+ compact breakdown when chart is shown).
            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 8,
                set_hexpand: true,
                set_vexpand: true,

                #[name(left_pane_header)]
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 8,
                    set_valign: gtk::Align::Center,

                    gtk::Label {
                        add_css_class: "heading",
                        add_css_class: "numeric",
                        set_halign: gtk::Align::Start,
                        set_valign: gtk::Align::Center,
                        set_xalign: 0.0,
                        set_hexpand: true,
                        set_ellipsize: pango::EllipsizeMode::End,
                        set_use_markup: false,
                        #[watch]
                        set_label: &model.candidate_header(),
                    },

                    gtk::Label {
                        add_css_class: "caption",
                        add_css_class: "accent",
                        set_halign: gtk::Align::End,
                        set_valign: gtk::Align::Center,
                        set_label: "Alternative",
                        #[watch]
                        set_visible: model.candidates.is_inspecting_alternative(),
                    },
                },

                gtk::Box {
                    add_css_class: "card",
                    set_overflow: gtk::Overflow::Hidden,
                    set_hexpand: true,
                    set_vexpand: true,

                    #[local_ref]
                    minimap_widget -> ColloscopeMinimap {},
                },

                #[local_ref]
                left_breakdown_slot_widget -> gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_hexpand: true,
                    #[watch]
                    set_visible: model.show_convergence_chart(),
                },
            },

            // Right column (continuous mode): Convergence chart + Global / Local scale toggle.
            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 8,
                set_hexpand: true,
                set_vexpand: true,
                #[watch]
                set_visible: model.show_convergence_chart(),

                #[name(right_pane_header)]
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 8,
                    set_valign: gtk::Align::Center,

                    gtk::Label {
                        add_css_class: "heading",
                        set_halign: gtk::Align::Start,
                        set_valign: gtk::Align::Center,
                        set_hexpand: true,
                        set_label: "Convergence",
                    },

                    #[name(local_scale_check)]
                    gtk::CheckButton {
                        add_css_class: "solver-header-check",
                        set_label: Some("Afficher les 5 dernières minutes"),
                        set_tooltip_text: Some(
                            "Afficher une fenêtre glissante sur les 5 dernières minutes",
                        ),
                        set_valign: gtk::Align::Center,
                        #[track(
                            local_scale_check.is_active()
                                != (model.scale_mode == ScaleMode::Local)
                        )]
                        #[block_signal(local_scale_toggled)]
                        set_active: model.scale_mode == ScaleMode::Local,
                        connect_toggled[sender] => move |btn| {
                            sender.input(DialogInput::SetScaleMode(if btn.is_active() {
                                ScaleMode::Local
                            } else {
                                ScaleMode::Global
                            }));
                        } @local_scale_toggled,
                    },
                },

                gtk::Box {
                    add_css_class: "card",
                    set_overflow: gtk::Overflow::Hidden,
                    set_hexpand: true,
                    set_vexpand: true,

                    #[local_ref]
                    chart_widget -> ConvergenceChart {},
                },

                #[local_ref]
                pareto_card_widget -> gtk::Box {
                    #[watch]
                    set_visible: model.show_pareto_list(),
                },
            },

            // Right column (first-solution mode): Compact fixed-width score breakdown sidebar.
            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 8,
                set_hexpand: false,
                set_vexpand: true,
                set_size_request: (BREAKDOWN_SIDEBAR_WIDTH, -1),
                #[watch]
                set_visible: !model.show_convergence_chart(),

                #[name(right_breakdown_header)]
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 8,
                    set_valign: gtk::Align::Center,

                    gtk::Label {
                        add_css_class: "heading",
                        set_halign: gtk::Align::Start,
                        set_valign: gtk::Align::Center,
                        set_hexpand: true,
                        set_label: "Décomposition du score",
                    },
                },

                #[local_ref]
                right_breakdown_slot_widget -> gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_hexpand: true,
                    set_vexpand: true,
                },
            },
        }
    }

    fn init(
        title: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        ensure_solver_tabs_css();

        let view_stack = adw::ViewStack::new();
        let pane_header_size_group = gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical);
        let cards_strip_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        cards_strip_box.set_hexpand(true);

        let dash_sender = sender.input_sender().clone();
        let dashboard_card = DashboardCardWidgets::new(move |tab_name| {
            dash_sender.emit(DialogInput::SelectTab(tab_name));
        });
        cards_strip_box.append(&dashboard_card.card_button);

        let left_breakdown_slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let right_breakdown_slot = gtk::Box::new(gtk::Orientation::Vertical, 0);

        let breakdown_grid = gtk::Grid::new();
        breakdown_grid.set_column_spacing(12);
        breakdown_grid.set_row_spacing(4);
        breakdown_grid.set_hexpand(true);
        breakdown_grid.set_valign(gtk::Align::Start);

        let breakdown_inner_title = gtk::Label::new(Some("Décomposition du score par famille"));
        breakdown_inner_title.add_css_class("caption-heading");
        breakdown_inner_title.add_css_class("dimmed");
        breakdown_inner_title.set_halign(gtk::Align::Start);
        breakdown_inner_title.set_margin_top(8);
        breakdown_inner_title.set_margin_start(10);
        breakdown_inner_title.set_margin_end(10);

        let breakdown_scroller = gtk::ScrolledWindow::new();
        breakdown_scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        breakdown_scroller.set_propagate_natural_height(true);
        breakdown_scroller.set_max_content_height(140);
        breakdown_scroller.set_margin_bottom(8);
        breakdown_scroller.set_margin_start(10);
        breakdown_scroller.set_margin_end(10);
        breakdown_scroller.set_child(Some(&breakdown_grid));

        let breakdown_card = gtk::Box::new(gtk::Orientation::Vertical, 6);
        breakdown_card.add_css_class("card");
        breakdown_card.set_hexpand(true);
        breakdown_card.append(&breakdown_inner_title);
        breakdown_card.append(&breakdown_scroller);

        let minimap = ColloscopeMinimap::new();
        let chart = ConvergenceChart::new();
        let pareto_sender = sender.input_sender().clone();
        let pareto_card = ParetoCandidatesCard::new(move |idx| {
            pareto_sender.emit(DialogInput::SelectCandidate(idx));
        });
        let default_opts = IrSolveOptions::default();
        let default_coop = default_opts.to_cooperative_config(0);
        let default_mode = default_coop.engine_mode;
        let default_plan = default_coop.resolve_slots();

        let model = Dialog {
            hidden: true,
            move_front: false,
            title,
            phase: DialogPhase::Idle,
            stop_mode: default_opts.stop_mode,
            engine_mode: default_mode,
            slot_plan: default_plan,
            pending_close: false,
            close_confirm_open: false,
            import_redundant: false,
            scale_mode: ScaleMode::Global,
            active_tab: DASHBOARD_TAB.to_string(),
            view_stack,
            pane_header_size_group,
            cards_strip_box,
            dashboard_card,
            left_breakdown_slot,
            right_breakdown_slot,
            breakdown_card,
            breakdown_inner_title,
            breakdown_scroller,
            breakdown_grid,
            minimap,
            chart,
            pareto_card,
            cancel: None,
            layout: None,
            ir_stats: None,
            root_fixed_mask: None,
            fallback_snapshot: None,
            latest_stats: SolverStats::default(),
            candidates: CandidateStore::new(),
            incumbent_count: 0,
            first_solution_ms: None,
            leader_worker_id: 0,
            worker_states: Vec::new(),
            worker_uis: Vec::new(),
            exact_telemetry: None,
            exact_console_buf: ConsoleRingBuffer::default(),
            exact_console_synced: 0,
            exact_ui: None,
            run_gen: 0,
            run_start: None,
            solve_start: None,
            run_end: None,
        };

        let view_stack_widget = &model.view_stack;
        let minimap_widget = &model.minimap;
        let left_breakdown_slot_widget = &model.left_breakdown_slot;
        let right_breakdown_slot_widget = &model.right_breakdown_slot;
        let chart_widget = &model.chart;
        let pareto_card_widget = &model.pareto_card.root;
        let cards_strip_widget = &model.cards_strip_box;
        let widgets = view_output!();

        // Keep section headers strictly aligned vertically across the dashboard
        // AND every worker/exact detail tab so the top card edge never jumps on tab switch.
        model
            .pane_header_size_group
            .add_widget(&widgets.left_pane_header);
        model
            .pane_header_size_group
            .add_widget(&widgets.right_pane_header);
        model
            .pane_header_size_group
            .add_widget(&widgets.right_breakdown_header);

        model.sync_breakdown_placement();
        model
            .dashboard_card
            .set_show_chart(model.show_convergence_chart());

        model
            .view_stack
            .add_named(&widgets.dashboard_page, Some(DASHBOARD_TAB));
        model.view_stack.set_visible_child_name(DASHBOARD_TAB);

        let input_sender = sender.input_sender().clone();
        model
            .view_stack
            .connect_visible_child_name_notify(move |stack| {
                if let Some(name) = stack.visible_child_name() {
                    input_sender.emit(DialogInput::ActiveTabChanged(name.to_string()));
                }
            });

        model.refresh_breakdown_grid();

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
                let coop_cfg = options.to_cooperative_config(0);
                self.stop_mode = options.stop_mode;
                self.engine_mode = coop_cfg.engine_mode;
                self.slot_plan = coop_cfg.resolve_slots();
                self.sync_breakdown_placement();
                self.dashboard_card
                    .set_show_chart(self.show_convergence_chart());
                self.pending_close = false;
                self.close_confirm_open = false;
                self.import_redundant = false;
                self.scale_mode = ScaleMode::Global;
                self.chart.set_scale_mode(ScaleMode::Global);
                self.chart.clear();
                self.dashboard_card.chart.set_scale_mode(ScaleMode::Global);
                self.dashboard_card.chart.clear();
                self.layout = None;
                self.ir_stats = None;
                self.root_fixed_mask = None;
                self.fallback_snapshot = None;
                self.latest_stats = SolverStats::default();
                self.candidates.clear();
                self.pareto_card.clear();
                self.incumbent_count = 0;
                self.first_solution_ms = None;
                self.minimap.clear();
                self.dashboard_card.minimap.clear();
                self.refresh_dashboard_card_subtitle();
                self.refresh_breakdown_grid();
                self.rebuild_engine_views(&sender);

                self.run_gen = self.run_gen.wrapping_add(1);
                let run_gen = self.run_gen;
                self.run_start = Some(Instant::now());
                self.solve_start = None;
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
                            "La résolution en cours sera interrompue. Toute solution non importée sera perdue.",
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
                let Some(colloscope) = self.candidates.selected().map(|c| c.colloscope.clone())
                else {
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
            DialogInput::SetScaleMode(mode) => {
                if self.scale_mode != mode {
                    self.scale_mode = mode;
                    self.chart.set_scale_mode(mode);
                    self.dashboard_card.chart.set_scale_mode(mode);
                }
            }
            DialogInput::SelectCandidate(idx) => {
                // Mandatory guard: never emit `NewIncumbent` after `Closed`.
                if self.hidden {
                    return;
                }
                if idx == self.candidates.selected_index() {
                    return;
                }
                if self.candidates.select(idx) {
                    self.refresh_dashboard_minimap();
                    self.refresh_breakdown_grid();
                    if let Some(selected) = self.candidates.selected() {
                        sender
                            .output(DialogOutput::NewIncumbent(selected.colloscope.clone()))
                            .unwrap();
                    }
                }
            }
            DialogInput::SelectTab(name) => {
                if self.active_tab != name {
                    self.view_stack.set_visible_child_name(&name);
                }
            }
            DialogInput::ActiveTabChanged(name) => {
                if self.view_stack.visible_child_name().as_deref() != Some(name.as_str()) {
                    return;
                }
                if self.active_tab == name {
                    return;
                }
                self.active_tab = name;
                self.refresh_active_tab();
            }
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
                if self.solve_start.is_some() && self.show_convergence_chart() {
                    let elapsed = self.solve_elapsed_ms();
                    self.chart.set_elapsed_ms(elapsed);
                    self.dashboard_card.chart.set_elapsed_ms(elapsed);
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
                if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
                    self.phase = DialogPhase::Finished(SolveStatus::Stopped);
                    self.finalize_pending_exact_telemetry(SolveStatus::Stopped);
                } else {
                    self.phase = DialogPhase::Failed(
                        "Le thread du solveur s'est interrompu de façon inattendue.".to_string(),
                    );
                }
                let elapsed = self.solve_elapsed_ms();
                self.update_charts(|s| {
                    s.set_elapsed_ms(elapsed);
                    s.set_finished(true);
                });
                self.refresh_breakdown_grid();
                self.refresh_active_tab();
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
                        self.solve_start = Some(Instant::now());
                        self.ir_stats = Some(ir_stats);
                        self.minimap.set_layout(Arc::clone(&layout));
                        self.dashboard_card.minimap.set_layout(Arc::clone(&layout));
                        for ui in &self.worker_uis {
                            ui.set_layout(Arc::clone(&layout));
                        }
                        self.layout = Some(layout);
                        self.refresh_active_tab();
                    }
                    WorkerMsg::Snapshot(snap) => {
                        let snap = *snap;
                        let mask_initialized = if self.root_fixed_mask.is_none() {
                            self.root_fixed_mask = Some(extract_root_fixed_mask(&snap));
                            true
                        } else {
                            false
                        };

                        if let Some(t1) = snap.stats.first_solution_ms {
                            self.first_solution_ms.get_or_insert(t1);
                        }
                        if let Some(bound) = valid_dual_bound(snap.stats.best_bound) {
                            let elapsed_ms = snap.stats.elapsed_ms;
                            self.update_charts(|s| s.push_dual(elapsed_ms, bound));
                        }
                        self.latest_stats = snap.stats.clone();

                        let wid_opt = snap.worker_id;
                        if let Some(wid) = wid_opt
                            && wid < self.worker_states.len()
                        {
                            let is_leader = wid == self.leader_worker_id;
                            if is_leader || self.fallback_snapshot.is_none() {
                                self.fallback_snapshot = Some(snap.clone());
                            }
                            self.worker_states[wid].latest_snapshot = Some(snap);

                            // Bottom visual tab bar is always visible across all tabs.
                            self.worker_uis[wid]
                                .update_card(&self.worker_states[wid], self.layout.as_deref());
                            if (self.candidates.is_empty() && is_leader) || mask_initialized {
                                self.refresh_dashboard_minimap();
                            }
                            if self.active_tab == self.worker_uis[wid].page_name {
                                self.worker_uis[wid].update_tab(
                                    &self.worker_states[wid],
                                    self.layout.as_deref(),
                                    self.ir_stats,
                                );
                            }
                        } else {
                            self.fallback_snapshot = Some(snap);
                            if self.candidates.is_empty() || mask_initialized {
                                self.refresh_dashboard_minimap();
                            }
                        }
                    }
                    WorkerMsg::Incumbent {
                        solution,
                        colloscope,
                        breakdown,
                        origin,
                        found_at_ms,
                    } => {
                        let solution = *solution;
                        let colloscope = *colloscope;
                        let breakdown = *breakdown;

                        if let Some(t1) = solution.stats.first_solution_ms {
                            self.first_solution_ms.get_or_insert(t1);
                        }
                        self.first_solution_ms.get_or_insert(found_at_ms);

                        self.latest_stats = solution.stats.clone();
                        self.incumbent_count = self.incumbent_count.saturating_add(1);

                        if let CandidateOrigin::HeuristicWorker(wid) = origin {
                            self.set_leader_worker(wid);
                        }

                        let objective = solution.objective;
                        let dual_bound = valid_dual_bound(solution.stats.best_bound);

                        self.candidates.upsert_global_best(
                            solution,
                            colloscope.clone(),
                            breakdown,
                            found_at_ms,
                            origin,
                        );
                        self.pareto_card.sync(&self.candidates, self.is_optimal());

                        self.update_charts(|series| {
                            series.push_primal(found_at_ms, objective);
                            if let Some(b) = dual_bound {
                                series.push_dual(found_at_ms, b);
                            }
                        });

                        self.refresh_breakdown_grid();
                        self.refresh_dashboard_minimap();
                        self.refresh_dashboard_card_subtitle();
                        self.refresh_exact_card();
                        if self.active_tab == EXACT_TAB {
                            self.refresh_exact_tab();
                        }

                        if !self.candidates.is_inspecting_alternative() {
                            sender
                                .output(DialogOutput::NewIncumbent(colloscope))
                                .unwrap();
                        }
                    }
                    WorkerMsg::ParetoArchive {
                        candidates,
                        front_size,
                        active_axes,
                    } => {
                        let selection_changed = self.candidates.replace_from_pareto(
                            candidates,
                            front_size,
                            active_axes,
                        );
                        self.pareto_card.sync(&self.candidates, self.is_optimal());
                        self.refresh_dashboard_minimap();
                        self.refresh_breakdown_grid();
                        self.refresh_dashboard_card_subtitle();
                        if selection_changed
                            && !self.hidden
                            && let Some(selected) = self.candidates.selected()
                        {
                            sender
                                .output(DialogOutput::NewIncumbent(selected.colloscope.clone()))
                                .unwrap();
                        }
                    }
                    WorkerMsg::ExactStatus(telemetry) => {
                        let telemetry = *telemetry;
                        if let Some(bound) = valid_dual_bound(telemetry.dual_bound) {
                            let prev = valid_dual_bound(self.latest_stats.best_bound);
                            self.latest_stats.best_bound =
                                Some(prev.map_or(bound, |p| p.max(bound)));
                            let t_ms = telemetry.elapsed_ms;
                            self.update_charts(|s| s.push_dual(t_ms, bound));
                        }
                        self.exact_telemetry = Some(telemetry);

                        self.refresh_dashboard_card_subtitle();
                        self.refresh_exact_card();
                        if self.active_tab == EXACT_TAB {
                            self.refresh_exact_tab();
                        }
                    }
                    WorkerMsg::ExactLogBatch(lines) => {
                        if lines.is_empty() {
                            return;
                        }
                        self.exact_console_buf.push_batch(lines.clone());
                        if let Some(exact_ui) = &self.exact_ui {
                            let preview = format_exact_card_preview(
                                &self.exact_console_buf,
                                self.exact_telemetry.as_ref(),
                                EXACT_CARD_PREVIEW_LINES,
                            );
                            exact_ui.card.update_preview(&preview);
                            if self.active_tab == EXACT_TAB {
                                exact_ui.tab.console.append_owned_lines(&lines);
                                self.exact_console_synced = self.exact_console_buf.total_received();
                            }
                        }
                    }
                    WorkerMsg::Finished {
                        outcome,
                        final_snapshots,
                        final_pareto,
                    } => {
                        let outcome = *outcome;
                        let status = outcome.status;
                        self.phase = DialogPhase::Finished(status);
                        self.run_end = Some(Instant::now());
                        if let Some(t1) = outcome.stats.first_solution_ms {
                            self.first_solution_ms.get_or_insert(t1);
                        }
                        self.latest_stats = outcome.stats;

                        let selection_changed = if let Some((candidates, front_size, active_axes)) =
                            final_pareto
                        {
                            self.candidates
                                .replace_from_pareto(candidates, front_size, active_axes)
                        } else {
                            false
                        };
                        self.pareto_card.sync(&self.candidates, self.is_optimal());

                        for snap in final_snapshots {
                            if self.root_fixed_mask.is_none() {
                                self.root_fixed_mask = Some(extract_root_fixed_mask(&snap));
                            }
                            if let Some(wid) = snap.worker_id
                                && wid < self.worker_states.len()
                            {
                                if wid == self.leader_worker_id || self.fallback_snapshot.is_none()
                                {
                                    self.fallback_snapshot = Some(snap.clone());
                                }
                                self.worker_states[wid].latest_snapshot = Some(snap);
                            } else {
                                self.fallback_snapshot = Some(snap);
                            }
                        }

                        self.finalize_pending_exact_telemetry(status);

                        let end_ms = self.latest_stats.elapsed_ms.max(self.solve_elapsed_ms());
                        let final_bound = self.effective_dual_bound();
                        self.update_charts(|series| {
                            series.set_elapsed_ms(end_ms);
                            if let Some(b) = final_bound {
                                series.push_dual(end_ms, b);
                            }
                            if status == SolveStatus::Optimal {
                                series.mark_optimal(end_ms);
                            }
                            series.set_finished(true);
                        });

                        self.refresh_breakdown_grid();
                        self.refresh_active_tab();

                        if selection_changed
                            && !self.hidden
                            && let Some(selected) = self.candidates.selected()
                        {
                            sender
                                .output(DialogOutput::NewIncumbent(selected.colloscope.clone()))
                                .unwrap();
                        }
                    }
                    WorkerMsg::Failed(err) => {
                        self.phase = DialogPhase::Failed(err);
                        self.run_end = Some(Instant::now());
                        self.update_charts(|s| s.set_finished(true));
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
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;

    use collomatique_constraints_colloscopes::{
        ColloscopeParetoAxis, ConfiguredObjectiveTag, ObjectiveTag, available_cpus,
    };
    use collomatique_ir_solver::{BaseVarVisualState, IncumbentSource, SolverPhase};
    use collomatique_storage::deserialize_data;

    use crate::editor::ir_solver::candidates::axis_scores_from_breakdown;
    use crate::editor::ir_solver::convergence_chart::{
        ConvergenceSeries, compute_viewport, format_chart_tooltip,
    };
    use crate::editor::ir_solver::minimap::{MinimapCellKind, MinimapCellState};
    use crate::editor::ir_solver::pareto_list::format_candidate_row_summary;
    use crate::editor::ir_solver::score_breakdown::TAG_DISPLAY_ORDER;
    use crate::editor::ir_solver::worker_views::ExactUiLabels;
    use crate::editor::ir_solver::{IrSolveStopMode, ThreadAllocation};

    fn load_hogwarts() -> InnerData {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/hogwarts.collomatique");
        let content = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let (inner, _caveats) = deserialize_data(&content).expect("hogwarts should deserialize");
        inner
    }

    #[test]
    fn elapsed_and_dashboard_kpi_formatters_cover_all_states_and_guards() {
        assert_eq!(format_elapsed(Duration::from_secs(0)), "00:00:00");
        assert_eq!(format_elapsed(Duration::from_secs(65)), "00:01:05");
        assert_eq!(format_elapsed(Duration::from_secs(3661)), "01:01:01");

        // Status KPI & icons across all phases.
        assert_eq!(format_status_kpi(&DialogPhase::Idle, false), "Prêt");
        assert_eq!(
            format_status_kpi(&DialogPhase::BuildingIr, false),
            "Construction…"
        );
        assert_eq!(format_status_kpi(&DialogPhase::Running, true), "En cours");
        assert_eq!(
            format_status_kpi(&DialogPhase::Finished(SolveStatus::Optimal), true),
            "Optimal prouvé"
        );
        assert_eq!(
            format_status_kpi(
                &DialogPhase::Finished(SolveStatus::FirstSolutionFound),
                true
            ),
            "1re solution"
        );
        assert_eq!(
            format_status_kpi(&DialogPhase::Finished(SolveStatus::Stopped), true),
            "Arrêté"
        );
        assert_eq!(
            format_status_kpi(&DialogPhase::Finished(SolveStatus::Stopped), false),
            "Arrêté (sans sol.)"
        );
        assert_eq!(
            format_status_kpi(&DialogPhase::Finished(SolveStatus::Infeasible), false),
            "Infaisable"
        );
        assert_eq!(
            format_status_kpi(&DialogPhase::Failed("boom".into()), false),
            "Erreur"
        );

        assert_eq!(status_icon(&DialogPhase::Idle, false), StatusIcon::None);
        assert_eq!(
            status_icon(&DialogPhase::BuildingIr, false),
            StatusIcon::Spinner
        );
        assert_eq!(
            status_icon(&DialogPhase::Running, true),
            StatusIcon::Spinner
        );
        assert_eq!(
            status_icon(&DialogPhase::Finished(SolveStatus::Optimal), true),
            StatusIcon::Success
        );
        assert_eq!(
            status_icon(&DialogPhase::Finished(SolveStatus::Stopped), false),
            StatusIcon::Warning
        );
        assert_eq!(
            status_icon(&DialogPhase::Finished(SolveStatus::Infeasible), false),
            StatusIcon::Error
        );
        assert_eq!(
            status_icon(&DialogPhase::Failed("boom".into()), false),
            StatusIcon::Error
        );

        // Bound & Gap KPI (normal, optimal, sentinel, zero-score guard).
        assert_eq!(
            format_bound_and_gap_kpi(&DialogPhase::Running, Some(100.0), Some(85.0)),
            "85,0 (15,0 %)"
        );
        assert_eq!(
            format_bound_and_gap_kpi(
                &DialogPhase::Finished(SolveStatus::Optimal),
                Some(42.0),
                None
            ),
            "42,0 (0,0 %)"
        );
        assert_eq!(
            format_bound_and_gap_kpi(&DialogPhase::Running, None, Some(12.5)),
            "12,5"
        );
        assert_eq!(
            format_bound_and_gap_kpi(&DialogPhase::Running, Some(0.0), Some(0.0)),
            "0,0 (0,0 %)"
        );
        assert_eq!(
            format_bound_and_gap_kpi(&DialogPhase::Running, Some(0.0), Some(-4.5)),
            "-4,5 (4,5)"
        );
        for sentinel in [Some(1e50), Some(-1e50), Some(f64::NAN), Some(f64::INFINITY)] {
            assert_eq!(
                format_bound_and_gap_kpi(&DialogPhase::Running, Some(75.0), sentinel),
                "-"
            );
        }

        // First solution & Solutions KPIs.
        assert_eq!(format_first_solution_kpi(None), "-");
        assert_eq!(format_first_solution_kpi(Some(200)), "0,2 s");
        assert_eq!(format_first_solution_kpi(Some(1_500)), "1,5 s");

        assert_eq!(format_solutions_kpi(0, 0), "0");
        assert_eq!(format_solutions_kpi(142, 18), "142 (18 amél.)");
        assert_eq!(format_solutions_kpi(3, 5), "5 (5 amél.)");

        // Engine mode summary.
        assert_eq!(
            format_engine_mode_summary(
                EngineMode::HybridCooperative,
                EngineSlotPlan {
                    heuristic_workers: 3,
                    run_exact: true,
                    exact_threads: 1,
                }
            ),
            "Hybride (3 IR + HiGHS)"
        );
        for (exact_threads, expected) in [
            (2, "Hybride (2 IR + 2 HiGHS)"),
            (4, "Hybride (2 IR + 4 HiGHS)"),
            (6, "Hybride (2 IR + 6 HiGHS)"),
        ] {
            assert_eq!(
                format_engine_mode_summary(
                    EngineMode::HybridCooperative,
                    EngineSlotPlan {
                        heuristic_workers: 2,
                        run_exact: true,
                        exact_threads,
                    }
                ),
                expected
            );
        }
        assert_eq!(
            format_engine_mode_summary(
                EngineMode::ExactOnly,
                EngineSlotPlan {
                    heuristic_workers: 0,
                    run_exact: true,
                    exact_threads: 1,
                }
            ),
            "HiGHS"
        );
        assert_eq!(
            format_engine_mode_summary(
                EngineMode::ExactOnly,
                EngineSlotPlan {
                    heuristic_workers: 0,
                    run_exact: true,
                    exact_threads: 4,
                }
            ),
            "HiGHS (4 fils)"
        );
        assert_eq!(
            format_engine_mode_summary(
                EngineMode::HeuristicOnly,
                EngineSlotPlan {
                    heuristic_workers: 1,
                    run_exact: false,
                    exact_threads: 0,
                }
            ),
            "Heuristique"
        );
        assert_eq!(
            format_engine_mode_summary(
                EngineMode::HeuristicOnly,
                EngineSlotPlan {
                    heuristic_workers: 4,
                    run_exact: false,
                    exact_threads: 0,
                }
            ),
            "Heuristique (4 fils)"
        );

        // Finalize pending exact detail.
        assert_eq!(
            finalize_pending_exact_detail(SolveStatus::Stopped),
            "Résolution arrêtée avant le lancement de HiGHS"
        );
        assert_eq!(
            finalize_pending_exact_detail(SolveStatus::Exhausted),
            "Résolution terminée avant le lancement de HiGHS"
        );
        assert_eq!(
            finalize_pending_exact_detail(SolveStatus::FirstSolutionFound),
            "Première solution déjà trouvée"
        );
        assert_eq!(
            finalize_pending_exact_detail(SolveStatus::Infeasible),
            "Infaisabilité prouvée à la racine"
        );
    }

    #[test]
    fn options_cooperative_config_is_single_source_of_truth_for_ui_summary() {
        let host_cpus = available_cpus();

        // 1. Default preset (complete optimization: auto Hybrid + HiGHS).
        let default_opts = IrSolveOptions::default();
        let default_coop = default_opts.to_cooperative_config(0);
        let default_plan = default_coop.resolve_slots();
        assert_eq!(default_coop.engine_mode, EngineMode::HybridCooperative);
        assert_eq!(default_plan, default_opts.resolve_slots(host_cpus));
        let default_summary = format_engine_mode_summary(default_coop.engine_mode, default_plan);
        if default_plan.exact_threads > 1 {
            assert_eq!(
                default_summary,
                format!(
                    "Hybride ({} IR + {} HiGHS)",
                    default_plan.heuristic_workers, default_plan.exact_threads
                )
            );
        } else {
            assert_eq!(
                default_summary,
                format!("Hybride ({} IR + HiGHS)", default_plan.heuristic_workers)
            );
        }

        // 2. Simple search preset (1 heuristic thread, HiGHS disabled).
        let simple_opts = IrSolveOptions::simple_search();
        let simple_coop = simple_opts.to_cooperative_config(0);
        let simple_plan = simple_coop.resolve_slots();
        assert_eq!(simple_coop.engine_mode, EngineMode::HeuristicOnly);
        assert_eq!(simple_plan, simple_opts.resolve_slots(host_cpus));
        assert_eq!(
            simple_plan,
            EngineSlotPlan {
                heuristic_workers: 1,
                run_exact: false,
                exact_threads: 0,
            }
        );
        assert_eq!(
            format_engine_mode_summary(simple_coop.engine_mode, simple_plan),
            "Heuristique"
        );

        // 3. Explicit manual multicore hybrid (2 heuristic + 4 HiGHS).
        let manual_opts = IrSolveOptions {
            thread_allocation: ThreadAllocation::Manual {
                heuristic_threads: 2,
                highs_threads: 4,
            },
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: None,
            fixed_seed: None,
        };
        let manual_coop = manual_opts.to_cooperative_config(0);
        let manual_plan = manual_coop.resolve_slots();
        assert_eq!(manual_coop.engine_mode, EngineMode::HybridCooperative);
        assert_eq!(manual_plan, manual_opts.resolve_slots(host_cpus));
        assert_eq!(
            manual_plan,
            EngineSlotPlan {
                heuristic_workers: 2,
                run_exact: true,
                exact_threads: 4,
            }
        );
        assert_eq!(
            format_engine_mode_summary(manual_coop.engine_mode, manual_plan),
            "Hybride (2 IR + 4 HiGHS)"
        );
        assert_eq!(
            ExactUiLabels::format_detail_header(manual_plan.exact_threads),
            "Solveur exact HiGHS (intégré · 4 fils)"
        );
        assert_eq!(
            ExactUiLabels::format_card_title(manual_plan.exact_threads),
            "HiGHS (4 fils)"
        );
    }

    #[test]
    fn select_dashboard_minimap_frame_prefers_selected_candidate_and_preserves_root_fixed() {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let ir = config
            .build_ir(&inner, &mut |_| {})
            .expect("hogwarts IR should build");
        let layout = MinimapLayout::build(&inner.params, &ir);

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
            worker_id: Some(0),
            worker_stats: None,
        };
        let mask = extract_root_fixed_mask(&snapshot);

        let mut base_values = vec![0i64; ir.num_base_vars()];
        base_values[vars0[0].index()] = 1;
        base_values[vars2[0].index()] = 1;
        let incumbent = IncumbentSolution {
            base_values,
            objective: 123.0,
            stats: SolverStats::default(),
            source: IncumbentSource::ExternalExact,
        };

        let mut store = CandidateStore::new();
        store.upsert_global_best(
            incumbent,
            Colloscope::default(),
            ScoreBreakdown::default(),
            450,
            CandidateOrigin::Exact,
        );
        let selected = store.selected().unwrap();
        assert_eq!(
            format_candidate_header(Some(selected), store.global_best(), &DialogPhase::Running),
            "Meilleure solution · 123,0 · HiGHS"
        );
        assert_eq!(
            format_candidate_header(None, None, &DialogPhase::Finished(SolveStatus::Infeasible)),
            "Aucune solution possible (modèle infaisable)"
        );

        // 1. With selected candidate: renders candidate base values & preserves FixedAssigned/FixedEmpty.
        let cand_frame =
            select_dashboard_minimap_frame(&layout, Some(selected), Some(&snapshot), Some(&mask));
        assert_eq!(cand_frame.highlighted_week, None);
        assert!(!cand_frame.is_conflict(&layout, r2, c2));
        assert!(matches!(
            cand_frame.cell_state(&layout, r0, c0),
            Some(MinimapCellState::FixedAssigned { count: 1, .. })
        ));
        assert_eq!(
            cand_frame.cell_state(&layout, r1, c1),
            Some(MinimapCellState::FixedEmpty)
        );
        assert!(matches!(
            cand_frame.cell_state(&layout, r2, c2),
            Some(MinimapCellState::Assigned { count: 1, .. })
        ));

        // 2. Before any candidate: falls back to live snapshot with highlight & conflict.
        let live_frame =
            select_dashboard_minimap_frame(&layout, None, Some(&snapshot), Some(&mask));
        assert_eq!(live_frame.highlighted_week, Some(c2));
        assert!(live_frame.is_conflict(&layout, r2, c2));

        // 3. Before any candidate or snapshot: empty unassigned grid.
        let empty_frame = select_dashboard_minimap_frame(&layout, None, None, None);
        assert_eq!(
            empty_frame.cell_state(&layout, r2, c2),
            Some(MinimapCellState::Unassigned)
        );
    }

    #[test]
    fn run_worker_end_to_end_on_hogwarts_first_solution_single_thread() {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let options = IrSolveOptions {
            fixed_seed: Some(42),
            ..IrSolveOptions::simple_search()
        };
        let cancel = CancelToken::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<WorkerMsg>(WORKER_CHANNEL_CAPACITY);

        let params = inner.params.clone();
        let colloscope = inner.colloscope.clone();
        let handle = std::thread::spawn(move || {
            run_worker(config, options, params, colloscope, 1, cancel, tx);
        });

        let mut layout_opt: Option<Arc<MinimapLayout>> = None;
        let mut ir_stats_opt: Option<IrStats> = None;
        let mut root_fixed_mask: Option<Vec<bool>> = None;
        let mut store = CandidateStore::new();
        let mut series = ConvergenceSeries::new();
        let mut worker_state = HeuristicWorkerState::new(0, true);
        let mut decoded_incumbents: Vec<(f64, ScoreBreakdown, CandidateOrigin)> = Vec::new();
        let mut exact_events = 0usize;
        let mut finished: Option<(SolveOutcome, Vec<VisualSnapshot>)> = None;

        while let Some(msg) = rx.blocking_recv() {
            assert!(
                finished.is_none(),
                "zero messages may follow WorkerMsg::Finished, got {msg:?}"
            );
            match msg {
                WorkerMsg::Ready { layout, ir_stats } => {
                    assert!(layout_opt.is_none(), "Ready must be emitted once");
                    assert!(!layout.is_empty());
                    assert!(ir_stats.num_base_vars > 0);
                    layout_opt = Some(layout);
                    ir_stats_opt = Some(ir_stats);
                }
                WorkerMsg::Snapshot(snap) => {
                    assert!(layout_opt.is_some(), "Snapshots must follow Ready");
                    assert_eq!(snap.worker_id, Some(0));
                    assert!(
                        snap.worker_stats.is_none(),
                        "single-thread snapshots must leave worker_stats = None"
                    );
                    assert_eq!(snap.local_stats(), &snap.stats);
                    if root_fixed_mask.is_none() {
                        root_fixed_mask = Some(extract_root_fixed_mask(&snap));
                    }
                    series.set_elapsed_ms(snap.stats.elapsed_ms);
                    worker_state.latest_snapshot = Some(*snap);
                }
                WorkerMsg::Incumbent {
                    solution,
                    colloscope,
                    breakdown,
                    origin,
                    found_at_ms,
                } => {
                    assert!(layout_opt.is_some(), "Incumbent must follow Ready");
                    assert!(solution.objective.is_finite());
                    assert!(solution.stats.first_solution_ms.is_some());
                    assert!(!breakdown.is_empty(), "ScoreBreakdown must be populated");
                    assert!(
                        (breakdown.items_sum() - solution.objective).abs() < 1e-6,
                        "breakdown sum {} != objective {}",
                        breakdown.items_sum(),
                        solution.objective
                    );
                    assert_eq!(origin, CandidateOrigin::HeuristicWorker(0));
                    let obj = solution.objective;
                    series.push_primal(found_at_ms, obj);
                    decoded_incumbents.push((obj, (*breakdown).clone(), origin));
                    store.upsert_global_best(
                        *solution,
                        *colloscope,
                        *breakdown,
                        found_at_ms,
                        origin,
                    );
                }
                WorkerMsg::ParetoArchive { .. } => {
                    panic!("FirstSolution must emit zero WorkerMsg::ParetoArchive");
                }
                WorkerMsg::ExactStatus(_) | WorkerMsg::ExactLogBatch(_) => {
                    exact_events += 1;
                }
                WorkerMsg::Finished {
                    outcome,
                    final_snapshots,
                    final_pareto,
                } => {
                    assert!(layout_opt.is_some(), "Finished must follow Ready");
                    assert!(
                        final_pareto.is_none(),
                        "FirstSolution Finished must leave final_pareto = None"
                    );
                    for snap in &final_snapshots {
                        assert_eq!(snap.worker_id, Some(0));
                        assert!(
                            snap.worker_stats.is_none(),
                            "single-thread final_snapshots must leave worker_stats = None"
                        );
                        assert_eq!(snap.local_stats(), &snap.stats);
                        if root_fixed_mask.is_none() {
                            root_fixed_mask = Some(extract_root_fixed_mask(snap));
                        }
                        worker_state.latest_snapshot = Some(snap.clone());
                    }
                    series.set_elapsed_ms(outcome.stats.elapsed_ms);
                    series.set_finished(true);
                    finished = Some((*outcome, final_snapshots));
                }
                WorkerMsg::Failed(err) => {
                    panic!("unexpected worker failure on hogwarts: {err}");
                }
            }
        }

        handle.join().expect("worker thread should not panic");

        let layout = layout_opt.expect("expected Ready message");
        assert_eq!(exact_events, 0, "HeuristicOnly must emit 0 exact events");
        assert!(
            !decoded_incumbents.is_empty(),
            "expected at least one decoded incumbent colloscope"
        );
        let (outcome, final_snapshots) = finished.expect("expected Finished message");
        assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
        assert!(
            outcome.stats.first_solution_ms.is_some(),
            "outcome.stats.first_solution_ms must be recorded"
        );
        let best = outcome
            .best_solution
            .as_ref()
            .expect("FirstSolutionFound must carry best_solution");
        assert!(
            !final_snapshots.is_empty(),
            "Finished must carry final snapshots for visual consistency"
        );

        let selected = store
            .selected()
            .expect("CandidateStore must hold global best candidate");
        assert!((selected.objective() - best.objective).abs() < 1e-9);
        assert!(
            (selected.breakdown.items_sum() - best.objective).abs() < 1e-6,
            "stored breakdown sum {} != best objective {}",
            selected.breakdown.items_sum(),
            best.objective
        );
        assert!(
            series.first_solution_ms.is_some(),
            "ConvergenceSeries must record first_solution_ms"
        );
        assert!(
            !series.primal.is_empty(),
            "ConvergenceSeries must record at least one primal point"
        );
        assert!(
            series.dual.is_empty(),
            "HeuristicOnly must leave dual series empty"
        );
        assert!(worker_state.latest_snapshot.is_some());
        let metrics = worker_state.detail_metrics(ir_stats_opt);
        assert_ne!(metrics.solutions_found, "0");

        let frame = select_dashboard_minimap_frame(
            &layout,
            store.selected(),
            worker_state.latest_snapshot.as_ref(),
            root_fixed_mask.as_deref(),
        );
        assert_eq!(frame.highlighted_week, None);
    }

    #[test]
    fn run_worker_two_threads_continuous_drives_full_dashboard_pipeline() {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let options = IrSolveOptions {
            thread_allocation: crate::editor::ir_solver::ThreadAllocation::Manual {
                heuristic_threads: 2,
                highs_threads: 0,
            },
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: Some(1),
            fixed_seed: Some(42),
        };
        let cancel = CancelToken::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<WorkerMsg>(WORKER_CHANNEL_CAPACITY);

        let params = inner.params.clone();
        let colloscope = inner.colloscope.clone();
        let handle = std::thread::spawn(move || {
            run_worker(config, options, params, colloscope, 1, cancel, tx);
        });

        let mut msg_count = 0usize;
        let mut layout_opt: Option<Arc<MinimapLayout>> = None;
        let mut ir_stats_opt: Option<IrStats> = None;
        let mut root_fixed_mask: Option<Vec<bool>> = None;
        let mut store = CandidateStore::new();
        let mut series = ConvergenceSeries::new();
        let mut worker_states = [
            HeuristicWorkerState::new(0, true),
            HeuristicWorkerState::new(1, false),
        ];
        let mut leader_worker_id = 0usize;
        let mut console_buf = ConsoleRingBuffer::default();
        let mut live_snapshot_workers: HashSet<usize> = HashSet::new();
        let mut incumbent_objs: Vec<f64> = Vec::new();
        let mut exact_status_events = 0usize;
        let mut exact_log_batches = 0usize;
        let mut finished: Option<(SolveOutcome, Vec<VisualSnapshot>)> = None;

        while let Some(msg) = rx.blocking_recv() {
            assert!(
                finished.is_none(),
                "zero messages may follow WorkerMsg::Finished, got {msg:?}"
            );
            let idx = msg_count;
            msg_count += 1;

            match msg {
                WorkerMsg::Ready { layout, ir_stats } => {
                    assert_eq!(idx, 0, "WorkerMsg::Ready must be the very first message");
                    assert!(!layout.is_empty());
                    assert!(ir_stats.num_base_vars > 0);
                    layout_opt = Some(layout);
                    ir_stats_opt = Some(ir_stats);
                }
                WorkerMsg::Snapshot(snap) => {
                    assert!(layout_opt.is_some(), "Snapshots must follow Ready");
                    let wid = snap
                        .worker_id
                        .expect("2T portfolio snapshot must identify worker_id");
                    assert!(wid < 2, "unexpected worker_id {wid}");
                    assert!(
                        snap.worker_stats.is_some(),
                        "2T portfolio live snapshot must carry worker_stats"
                    );
                    assert!(
                        snap.stats.nodes >= snap.local_stats().nodes,
                        "aggregated nodes ({}) < local nodes ({})",
                        snap.stats.nodes,
                        snap.local_stats().nodes
                    );
                    live_snapshot_workers.insert(wid);
                    if root_fixed_mask.is_none() {
                        root_fixed_mask = Some(extract_root_fixed_mask(&snap));
                    }
                    series.set_elapsed_ms(snap.stats.elapsed_ms);
                    worker_states[wid].latest_snapshot = Some(*snap);
                }
                WorkerMsg::Incumbent {
                    solution,
                    colloscope,
                    breakdown,
                    origin,
                    found_at_ms,
                } => {
                    assert!(layout_opt.is_some(), "Incumbent must follow Ready");
                    assert!(solution.objective.is_finite());
                    assert!(!breakdown.is_empty(), "ScoreBreakdown must be populated");
                    assert!(
                        (breakdown.items_sum() - solution.objective).abs() < 1e-6,
                        "breakdown sum {} != objective {}",
                        breakdown.items_sum(),
                        solution.objective
                    );
                    if let Some(&prev) = incumbent_objs.last() {
                        assert!(
                            solution.objective < prev - 1e-9,
                            "incumbents must strictly decrease: {} >= {prev}",
                            solution.objective
                        );
                    }
                    incumbent_objs.push(solution.objective);

                    match origin {
                        CandidateOrigin::HeuristicWorker(wid) if wid < 2 => {
                            if wid != leader_worker_id {
                                worker_states[leader_worker_id].is_leader = false;
                                leader_worker_id = wid;
                                worker_states[wid].is_leader = true;
                            }
                        }
                        other => panic!("unexpected incumbent origin in HeuristicOnly: {other:?}"),
                    }

                    series.push_primal(found_at_ms, solution.objective);
                    store.upsert_global_best(
                        *solution,
                        *colloscope,
                        *breakdown,
                        found_at_ms,
                        origin,
                    );
                }
                WorkerMsg::ParetoArchive {
                    candidates,
                    front_size,
                    active_axes,
                } => {
                    assert!(layout_opt.is_some(), "ParetoArchive must follow Ready");
                    assert!(!candidates.is_empty());
                    store.replace_from_pareto(candidates, front_size, active_axes);
                }
                WorkerMsg::ExactStatus(_) => {
                    exact_status_events += 1;
                }
                WorkerMsg::ExactLogBatch(lines) => {
                    exact_log_batches += 1;
                    console_buf.push_batch(lines);
                }
                WorkerMsg::Finished {
                    outcome,
                    final_snapshots,
                    final_pareto,
                } => {
                    assert!(layout_opt.is_some(), "Finished must follow Ready");
                    if let Some((candidates, front_size, active_axes)) = final_pareto {
                        store.replace_from_pareto(candidates, front_size, active_axes);
                    }
                    for snap in &final_snapshots {
                        let wid = snap
                            .worker_id
                            .expect("2T portfolio final snapshot must identify worker_id");
                        assert!(wid < 2, "unexpected final worker_id {wid}");
                        assert!(
                            snap.worker_stats.is_some(),
                            "2T portfolio final snapshot must carry worker_stats"
                        );
                        worker_states[wid].latest_snapshot = Some(snap.clone());
                    }
                    series.set_elapsed_ms(outcome.stats.elapsed_ms);
                    series.set_finished(true);
                    finished = Some((*outcome, final_snapshots));
                }
                WorkerMsg::Failed(err) => {
                    panic!("unexpected 2T continuous worker failure on hogwarts: {err}");
                }
            }
        }

        handle.join().expect("worker thread should not panic");

        let layout = layout_opt.expect("expected Ready message");
        assert_eq!(
            exact_status_events, 0,
            "HeuristicOnly must emit 0 ExactStatus"
        );
        assert_eq!(
            exact_log_batches, 0,
            "HeuristicOnly must emit 0 ExactLogBatch"
        );
        assert!(console_buf.is_empty());

        assert!(
            live_snapshot_workers.contains(&0) && live_snapshot_workers.contains(&1),
            "expected live snapshots from both workers 0 and 1, got {live_snapshot_workers:?}"
        );
        assert!(
            !incumbent_objs.is_empty(),
            "expected at least one incumbent during 1s continuous run on hogwarts"
        );

        let (outcome, final_snapshots) = finished.expect("expected Finished message");
        assert_eq!(outcome.status, SolveStatus::Stopped);
        assert!(outcome.stats.first_solution_ms.is_some());

        let final_worker_ids: HashSet<Option<usize>> =
            final_snapshots.iter().map(|s| s.worker_id).collect();
        assert!(
            final_worker_ids.contains(&Some(0)) && final_worker_ids.contains(&Some(1)),
            "expected both workers 0 and 1 in final_snapshots, got {final_worker_ids:?}"
        );

        let best = outcome
            .best_solution
            .as_ref()
            .expect("1s continuous hogwarts solve must carry best_solution");
        let last_inc = *incumbent_objs.last().unwrap();
        assert!((last_inc - best.objective).abs() < 1e-9);

        let global_best = store
            .global_best()
            .expect("CandidateStore must hold global best");
        let selected = store
            .selected()
            .expect("CandidateStore must hold selected candidate");
        assert!(!store.is_empty());
        assert!((global_best.objective() - best.objective).abs() < 1e-9);
        assert!((global_best.breakdown.items_sum() - best.objective).abs() < 1e-6);
        assert!((selected.objective() - best.objective).abs() < 1e-9);
        assert!((selected.breakdown.items_sum() - best.objective).abs() < 1e-6);

        assert!(series.first_solution_ms.is_some());
        assert!(!series.primal.is_empty());
        assert!(series.dual.is_empty());
        assert!((series.primal.last().unwrap().value - best.objective).abs() < 1e-9);

        for ws in &worker_states {
            assert!(ws.latest_snapshot.is_some());
            assert_ne!(ws.card_status_line(), "Initialisation…");
            let metrics = ws.detail_metrics(ir_stats_opt);
            assert_ne!(metrics.nodes_and_rate, "0");
        }

        let frame = select_dashboard_minimap_frame(
            &layout,
            store.selected(),
            worker_states[leader_worker_id].latest_snapshot.as_ref(),
            root_fixed_mask.as_deref(),
        );
        assert_eq!(frame.highlighted_week, None);
        let assigned_cells = (0..layout.num_rows)
            .flat_map(|r| (0..layout.num_cols).map(move |c| (r, c)))
            .filter(|&(r, c)| {
                matches!(
                    frame.cell_state(&layout, r, c),
                    Some(
                        MinimapCellState::Assigned { .. } | MinimapCellState::FixedAssigned { .. }
                    )
                )
            })
            .count();
        assert!(
            assigned_cells > 0,
            "dashboard minimap frame for best candidate must render assigned cells"
        );
    }

    #[test]
    fn dashboard_headless_pipeline_simulates_full_hybrid_optimal_lifecycle() {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let ir = config
            .build_ir(&inner, &mut |_| {})
            .expect("hogwarts IR should build");
        let ir_stats = ir.stats();
        let layout = Arc::new(MinimapLayout::build(&inner.params, &ir));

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

        // Dashboard headless state matching `Dialog`.
        let mut phase = DialogPhase::Running;
        let mut store = CandidateStore::new();
        let mut series = ConvergenceSeries::new();
        let mut worker_states = [
            HeuristicWorkerState::new(0, true),
            HeuristicWorkerState::new(1, false),
        ];
        let mut leader_worker_id = 0usize;
        let mut console_buf = ConsoleRingBuffer::default();
        let mut first_solution_ms: Option<u64> = None;
        let mut incumbent_count = 0u64;

        let make_snapshot = |worker_id: usize,
                             solver_phase: SolverPhase,
                             epoch: usize,
                             local_stats: SolverStats,
                             agg_stats: SolverStats| {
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
            VisualSnapshot {
                base_states,
                current_epoch: epoch,
                num_epochs: 30,
                current_visual_week: Some(c2),
                current_epoch_label: format!("Semaine {}", epoch + 1),
                conflict_vars: if solver_phase == SolverPhase::Constructive {
                    vec![vars2[0]]
                } else {
                    Vec::new()
                },
                phase: solver_phase,
                stats: agg_stats,
                worker_id: Some(worker_id),
                worker_stats: Some(local_stats),
            }
        };

        let make_breakdown = |teacher: f64, slot: f64, cost: f64| -> ScoreBreakdown {
            let mut map = HashMap::new();
            map.insert(
                ConfiguredObjectiveTag::Inner(ObjectiveTag::TeacherRotation),
                teacher,
            );
            map.insert(
                ConfiguredObjectiveTag::Inner(ObjectiveTag::SlotRotation),
                slot,
            );
            map.insert(
                ConfiguredObjectiveTag::Inner(ObjectiveTag::InterrogationCost),
                cost,
            );
            map.insert(ConfiguredObjectiveTag::Inner(ObjectiveTag::Incompat), 0.0);
            ScoreBreakdown::from_tag_map(&map, teacher + slot + cost)
        };

        let make_base_values = || {
            let mut bv = vec![0i64; ir.num_base_vars()];
            bv[vars0[0].index()] = 1;
            bv[vars2[0].index()] = 1;
            bv
        };

        // --- Phase 1: Pre-solution WaitingWarmStart + Constructive snapshots ---
        let mut exact_telemetry = Some(ExactTelemetry {
            phase: ExactPhase::WaitingWarmStart,
            elapsed_ms: 40,
            ..ExactTelemetry::default()
        });
        let pre_exact_metrics = format_exact_metrics(exact_telemetry.as_ref(), None);
        assert_eq!(pre_exact_metrics.phase_label, "Attente warm-start");
        assert_eq!(pre_exact_metrics.ilp_dimensions, "-");
        assert_eq!(pre_exact_metrics.dual_bound, "-");
        assert!(
            format_exact_card_preview(
                &console_buf,
                exact_telemetry.as_ref(),
                EXACT_CARD_PREVIEW_LINES
            )
            .contains("première solution")
        );

        let w0_constr = make_snapshot(
            0,
            SolverPhase::Constructive,
            7,
            SolverStats {
                nodes: 420,
                backtracks: 12,
                elapsed_ms: 80,
                max_epoch_reached: 7,
                original_constraints: 1_000,
                presolved_constraints: 650,
                ..SolverStats::default()
            },
            SolverStats {
                nodes: 420,
                elapsed_ms: 80,
                ..SolverStats::default()
            },
        );
        let root_fixed_mask = Some(extract_root_fixed_mask(&w0_constr));
        worker_states[0].latest_snapshot = Some(w0_constr);
        series.set_elapsed_ms(80);

        let w1_constr = make_snapshot(
            1,
            SolverPhase::Constructive,
            11,
            SolverStats {
                nodes: 610,
                backtracks: 9,
                elapsed_ms: 120,
                max_epoch_reached: 11,
                original_constraints: 1_000,
                presolved_constraints: 650,
                ..SolverStats::default()
            },
            SolverStats {
                nodes: 1_030,
                elapsed_ms: 120,
                ..SolverStats::default()
            },
        );
        worker_states[1].latest_snapshot = Some(w1_constr);
        series.set_elapsed_ms(120);

        assert_eq!(worker_states[0].card_status_line(), "Constr. · S8/30");
        assert_eq!(worker_states[1].card_status_line(), "Constr. · S12/30");
        assert!(series.is_empty());
        assert_eq!(format_first_solution_kpi(first_solution_ms), "-");
        assert_eq!(
            format_candidate_header(store.selected(), store.global_best(), &phase),
            "Recherche de la première solution…"
        );

        let pre_frame = select_dashboard_minimap_frame(
            &layout,
            store.selected(),
            worker_states[leader_worker_id].latest_snapshot.as_ref(),
            root_fixed_mask.as_deref(),
        );
        assert_eq!(pre_frame.highlighted_week, Some(c2));
        assert!(pre_frame.is_conflict(&layout, r2, c2));

        // --- Phase 2: High-spike 1st incumbent from worker 1 (t = 200 ms, obj = 35 000.0) ---
        let bd_1 = make_breakdown(20_000.0, 12_000.0, 3_000.0);
        assert!((bd_1.items_sum() - 35_000.0).abs() < 1e-9);
        assert_eq!(bd_1.non_zero_count(), 3);
        let inc_1 = IncumbentSolution {
            base_values: make_base_values(),
            objective: 35_000.0,
            stats: SolverStats {
                elapsed_ms: 200,
                first_solution_ms: Some(200),
                solutions_found: 1,
                best_objective: Some(35_000.0),
                ..SolverStats::default()
            },
            source: IncumbentSource::HeuristicWorker(1),
        };
        let origin_1 = CandidateOrigin::from_incumbent_source(inc_1.source);
        assert_eq!(origin_1, CandidateOrigin::HeuristicWorker(1));
        store.upsert_global_best(inc_1, Colloscope::default(), bd_1, 200, origin_1);
        first_solution_ms.get_or_insert(200);
        incumbent_count += 1;
        worker_states[leader_worker_id].is_leader = false;
        leader_worker_id = 1;
        worker_states[1].is_leader = true;
        series.push_primal(200, 35_000.0);

        assert_eq!(series.first_solution_ms, Some(200));
        assert_eq!(format_first_solution_kpi(first_solution_ms), "0,2 s");
        assert_eq!(
            format_candidate_header(store.selected(), store.global_best(), &phase),
            "Meilleure solution · 35\u{202f}000,0 · Heuristique 2"
        );
        let post_inc1_frame = select_dashboard_minimap_frame(
            &layout,
            store.selected(),
            worker_states[leader_worker_id].latest_snapshot.as_ref(),
            root_fixed_mask.as_deref(),
        );
        assert_eq!(post_inc1_frame.highlighted_week, None);
        assert!(!post_inc1_frame.is_conflict(&layout, r2, c2));
        assert!(matches!(
            post_inc1_frame.cell_state(&layout, r0, c0),
            Some(MinimapCellState::FixedAssigned { count: 1, .. })
        ));
        assert_eq!(
            post_inc1_frame.cell_state(&layout, r1, c1),
            Some(MinimapCellState::FixedEmpty)
        );

        // --- Phase 3: HiGHS LoweringIlp -> Starting -> Running (-1e50 sentinel + valid dual + logs) ---
        exact_telemetry = Some(ExactTelemetry {
            phase: ExactPhase::LoweringIlp,
            elapsed_ms: 320,
            ..ExactTelemetry::default()
        });
        assert_eq!(
            format_exact_metrics(exact_telemetry.as_ref(), Some(35_000.0)).phase_label,
            "Traduction ILP"
        );

        exact_telemetry = Some(ExactTelemetry {
            phase: ExactPhase::Starting,
            ilp_cols: Some(4_200),
            ilp_rows: Some(2_800),
            warm_start_sent: true,
            warm_start_objective: Some(35_000.0),
            elapsed_ms: 500,
            ..ExactTelemetry::default()
        });
        let starting_metrics = format_exact_metrics(exact_telemetry.as_ref(), Some(35_000.0));
        assert_eq!(starting_metrics.phase_label, "Démarrage");
        assert_eq!(
            starting_metrics.ilp_dimensions,
            "4\u{202f}200 var. / 2\u{202f}800 contr."
        );
        assert_eq!(starting_metrics.warm_start, "Oui (35\u{202f}000,0)");

        // Running with -1e50 sentinel bound: must be rejected everywhere.
        exact_telemetry = Some(ExactTelemetry {
            phase: ExactPhase::Running,
            ilp_cols: Some(4_200),
            ilp_rows: Some(2_800),
            warm_start_sent: true,
            warm_start_objective: Some(35_000.0),
            dual_bound: Some(-1e50),
            exact_best_objective: Some(1e50),
            elapsed_ms: 800,
            ..ExactTelemetry::default()
        });
        series.push_dual(800, -1e50);
        assert!(
            series.dual.is_empty(),
            "-1e50 sentinel must be rejected by ConvergenceSeries::push_dual"
        );
        assert_eq!(valid_dual_bound(Some(-1e50)), None);
        assert_eq!(
            format_bound_and_gap_kpi(&phase, Some(35_000.0), Some(-1e50)),
            "-"
        );
        let sentinel_metrics = format_exact_metrics(exact_telemetry.as_ref(), Some(35_000.0));
        assert_eq!(sentinel_metrics.dual_bound, "-");
        assert_eq!(sentinel_metrics.exact_best_objective, "-");

        // Console log batches streamed into ConsoleRingBuffer.
        console_buf.push_batch([
            "Running HiGHS 1.12.0".to_string(),
            "Presolve 1200 (-1600) rows, 2100 (-2100) columns".to_string(),
        ]);
        console_buf.push_batch([
            "HiGHS: After 0 nodes, 1 on tree, 35000 best solution, best possible 3400".to_string(),
            "HiGHS: After 200 nodes, 45 on tree, 4000 best solution, best possible 3520"
                .to_string(),
            "HiGHS: After 400 nodes, 30 on tree, 3850 best solution, best possible 3620"
                .to_string(),
        ]);
        assert_eq!(console_buf.len(), 5);
        assert_eq!(console_buf.total_received(), 5);
        let preview = format_exact_card_preview(
            &console_buf,
            exact_telemetry.as_ref(),
            EXACT_CARD_PREVIEW_LINES,
        );
        assert_eq!(preview.lines().count(), EXACT_CARD_PREVIEW_LINES);
        assert!(preview.starts_with("Presolve 1200"));
        assert!(preview.contains("After 400 nodes"));

        // Valid HiGHS dual bounds arrive monotonically.
        series.push_dual(1_200, 3_400.0);
        series.push_dual(3_000, 3_520.0);
        series.push_dual(5_000, 3_620.0);
        assert_eq!(series.dual.len(), 3);

        // --- Phase 4: LNS improvements + worker 0 taking lead ---
        worker_states[0].latest_snapshot = Some(make_snapshot(
            0,
            SolverPhase::Lns,
            13,
            SolverStats {
                nodes: 18_500,
                backtracks: 1_240,
                propagations: 210_000,
                solutions_found: 7,
                lns_iterations: 48,
                lns_improvements: 5,
                elapsed_ms: 4_000,
                max_epoch_reached: 29,
                current_objective: Some(3_850.0),
                best_objective: Some(3_850.0),
                original_constraints: 1_000,
                presolved_constraints: 650,
                ..SolverStats::default()
            },
            SolverStats {
                nodes: 34_000,
                solutions_found: 11,
                elapsed_ms: 4_000,
                first_solution_ms: Some(200),
                best_objective: Some(3_850.0),
                ..SolverStats::default()
            },
        ));
        assert_eq!(worker_states[0].card_status_line(), "LNS · S14/30");
        let w0_metrics = worker_states[0].detail_metrics(Some(ir_stats));
        assert_eq!(w0_metrics.phase, "Amélioration locale (LNS)");
        assert_eq!(w0_metrics.lns_summary, "5 / 48");

        for (t_ms, obj, teacher, slot, cost) in [
            (2_000u64, 4_000.0, 2_100.0, 1_400.0, 500.0),
            (4_000u64, 3_850.0, 2_000.0, 1_350.0, 500.0),
        ] {
            let bd = make_breakdown(teacher, slot, cost);
            let inc = IncumbentSolution {
                base_values: make_base_values(),
                objective: obj,
                stats: SolverStats {
                    elapsed_ms: t_ms,
                    first_solution_ms: Some(200),
                    best_objective: Some(obj),
                    ..SolverStats::default()
                },
                source: IncumbentSource::HeuristicWorker(0),
            };
            let origin = CandidateOrigin::from_incumbent_source(inc.source);
            store.upsert_global_best(inc, Colloscope::default(), bd, t_ms, origin);
            incumbent_count += 1;
            if leader_worker_id != 0 {
                worker_states[leader_worker_id].is_leader = false;
                leader_worker_id = 0;
                worker_states[0].is_leader = true;
            }
            series.push_primal(t_ms, obj);
        }
        assert!(worker_states[0].is_leader && !worker_states[1].is_leader);
        assert_eq!(
            store.selected().unwrap().origin,
            CandidateOrigin::HeuristicWorker(0)
        );

        // --- Phase 5: HiGHS incumbent + Global vs Local scale clipping & tooltips ---
        let bd_exact = make_breakdown(1_900.0, 1_300.0, 500.0);
        let inc_exact = IncumbentSolution {
            base_values: make_base_values(),
            objective: 3_700.0,
            stats: SolverStats {
                elapsed_ms: 6_000,
                first_solution_ms: Some(200),
                best_objective: Some(3_700.0),
                best_bound: Some(3_650.0),
                ..SolverStats::default()
            },
            source: IncumbentSource::ExternalExact,
        };
        store.upsert_global_best(
            inc_exact,
            Colloscope::default(),
            bd_exact,
            6_000,
            CandidateOrigin::from_incumbent_source(IncumbentSource::ExternalExact),
        );
        incumbent_count += 1;
        series.push_primal(6_000, 3_700.0);
        series.push_dual(6_000, 3_650.0);
        series.set_elapsed_ms(7_000);

        exact_telemetry = Some(ExactTelemetry {
            phase: ExactPhase::Running,
            ilp_cols: Some(4_200),
            ilp_rows: Some(2_800),
            warm_start_sent: true,
            warm_start_objective: Some(35_000.0),
            live_injections_sent: 2,
            exact_incumbents_received: 1,
            exact_incumbents_accepted: 1,
            dual_bound: Some(3_650.0),
            exact_best_objective: Some(3_700.0),
            nodes: 640,
            elapsed_ms: 6_000,
            status_detail: None,
        });
        let running_exact = format_exact_metrics(exact_telemetry.as_ref(), Some(3_700.0));
        assert_eq!(running_exact.live_injections, "2");
        assert_eq!(running_exact.exact_solutions, "1 reçue / 1 retenue");
        assert_eq!(running_exact.dual_bound, "3\u{202f}650,0");
        assert_eq!(
            format_candidate_header(store.selected(), store.global_best(), &phase),
            "Meilleure solution · 3\u{202f}700,0 · HiGHS"
        );

        let global_vp = compute_viewport(420.0, 220.0, &series, ScaleMode::Global)
            .expect("global viewport must compute");
        assert_eq!(global_vp.x_min_ms, 0);
        assert_eq!(global_vp.x_max_ms, 7_000);
        assert!(global_vp.y_hi >= 35_000.0);
        assert!(global_vp.y_lo <= 3_400.0);

        // Before the 5-minute sliding window elapses, Local covers [0, 7_000].
        let local_vp_short = compute_viewport(420.0, 220.0, &series, ScaleMode::Local)
            .expect("local viewport must compute");
        assert_eq!(local_vp_short.x_min_ms, 0);
        assert_eq!(local_vp_short.x_max_ms, 7_000);
        assert!(local_vp_short.y_hi >= 35_000.0);

        // Once elapsed time exceeds LOCAL_WINDOW_MS (5 min), Local slides X and auto-scales Y
        // strictly to the last 5 minutes without clipping anything inside the plot.
        let mut long_series = series.clone();
        long_series.set_elapsed_ms(400_000);
        let local_vp_long = compute_viewport(420.0, 220.0, &long_series, ScaleMode::Local)
            .expect("sliding local viewport must compute");
        assert_eq!(local_vp_long.x_min_ms, 100_000);
        assert_eq!(local_vp_long.x_max_ms, 400_000);
        assert!(
            local_vp_long.y_hi < 4_000.0,
            "Sliding local scale y_hi ({}) should frame [3_650, 3_700], not include the early 35 000 spike",
            local_vp_long.y_hi
        );
        assert!(local_vp_long.y_lo <= 3_650.0 && local_vp_long.y_lo >= 3_600.0);

        let mid_y = local_vp_short.plot_y + local_vp_short.plot_h * 0.5;
        let tip_before = format_chart_tooltip(
            &local_vp_short,
            &series,
            local_vp_short.time_to_x(100),
            mid_y,
        )
        .expect("hover inside plot must return tooltip");
        assert!(
            tip_before.contains("Aucune solution"),
            "pre-solution tooltip should state Aucune solution, got: {tip_before}"
        );
        let tip_running = format_chart_tooltip(
            &local_vp_short,
            &series,
            local_vp_short.time_to_x(6_500),
            mid_y,
        )
        .expect("hover inside plot must return tooltip");
        assert!(tip_running.contains("Meilleur score : 3\u{202f}700,0"));
        assert!(tip_running.contains("Borne duale : 3\u{202f}650,0"));
        assert!(tip_running.contains("écart"));

        // --- Phase 6: Terminal Done + Optimal with 0,0 % gap ---
        exact_telemetry = Some(ExactTelemetry {
            phase: ExactPhase::Done,
            ilp_cols: Some(4_200),
            ilp_rows: Some(2_800),
            warm_start_sent: true,
            warm_start_objective: Some(35_000.0),
            live_injections_sent: 2,
            exact_incumbents_received: 1,
            exact_incumbents_accepted: 1,
            dual_bound: Some(3_700.0),
            exact_best_objective: Some(3_700.0),
            nodes: 810,
            elapsed_ms: 8_000,
            status_detail: Some("Solution optimale prouvée".to_string()),
        });
        phase = DialogPhase::Finished(SolveStatus::Optimal);
        series.mark_optimal(8_000);
        series.set_finished(true);

        let done_exact = format_exact_metrics(exact_telemetry.as_ref(), Some(3_700.0));
        assert_eq!(done_exact.phase_label, "Terminé");
        assert_eq!(done_exact.gap, "0,0 %");
        assert_eq!(format_status_kpi(&phase, true), "Optimal prouvé");
        assert_eq!(status_icon(&phase, true), StatusIcon::Success);
        assert_eq!(
            format_bound_and_gap_kpi(&phase, Some(3_700.0), Some(3_700.0)),
            "3\u{202f}700,0 (0,0 %)"
        );
        assert_eq!(format_solutions_kpi(12, incumbent_count), "12 (4 amél.)");

        let opt_sample = series.sample_at_time_ms(8_000);
        assert_eq!(opt_sample.primal, Some(3_700.0));
        assert_eq!(opt_sample.dual, Some(3_700.0));
        assert_eq!(opt_sample.abs_gap, Some(0.0));
        assert_eq!(opt_sample.gap_pct, Some(0.0));

        let final_vp = compute_viewport(420.0, 220.0, &series, ScaleMode::Local)
            .expect("final viewport must compute");
        let tip_opt = format_chart_tooltip(
            &final_vp,
            &series,
            final_vp.time_to_x(8_000),
            final_vp.plot_y + final_vp.plot_h * 0.5,
        )
        .expect("optimal hover tooltip must exist");
        assert!(tip_opt.contains("0,0 %"), "expected 0,0 % in {tip_opt}");
        assert!(
            tip_opt.contains("Optimum prouvé"),
            "expected Optimum prouvé in {tip_opt}"
        );
    }

    #[test]
    fn run_worker_portfolio_on_hogwarts_emits_multi_worker_final_snapshots_and_zero_exact() {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let options = IrSolveOptions {
            thread_allocation: crate::editor::ir_solver::ThreadAllocation::Manual {
                heuristic_threads: 2,
                highs_threads: 0,
            },
            stop_mode: IrSolveStopMode::FirstSolution,
            time_limit_secs: None,
            fixed_seed: Some(42),
        };
        let cancel = CancelToken::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<WorkerMsg>(WORKER_CHANNEL_CAPACITY);

        let params = inner.params.clone();
        let colloscope = inner.colloscope.clone();
        let handle = std::thread::spawn(move || {
            run_worker(config, options, params, colloscope, 1, cancel, tx);
        });

        let mut saw_ready = false;
        let mut decoded_incumbents = 0usize;
        let mut exact_events = 0usize;
        let mut finished: Option<(SolveOutcome, Vec<VisualSnapshot>)> = None;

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
                    breakdown,
                    origin,
                    ..
                } => {
                    assert!(saw_ready, "Incumbent must follow Ready");
                    assert!(solution.objective.is_finite());
                    assert!((breakdown.items_sum() - solution.objective).abs() < 1e-6);
                    assert!(matches!(origin, CandidateOrigin::HeuristicWorker(0 | 1)));
                    decoded_incumbents += 1;
                }
                WorkerMsg::ParetoArchive { .. } => {
                    panic!("FirstSolution portfolio must emit zero WorkerMsg::ParetoArchive");
                }
                WorkerMsg::ExactStatus(_) | WorkerMsg::ExactLogBatch(_) => {
                    exact_events += 1;
                }
                WorkerMsg::Finished {
                    outcome,
                    final_snapshots,
                    final_pareto,
                } => {
                    assert!(saw_ready, "Finished must follow Ready");
                    assert!(
                        final_pareto.is_none(),
                        "FirstSolution portfolio Finished must leave final_pareto = None"
                    );
                    finished = Some((*outcome, final_snapshots));
                }
                WorkerMsg::Failed(err) => {
                    panic!("unexpected portfolio worker failure on hogwarts: {err}");
                }
            }
        }

        handle.join().expect("worker thread should not panic");

        assert!(saw_ready, "expected Ready message");
        assert_eq!(exact_events, 0, "HeuristicOnly must emit 0 exact events");
        assert!(decoded_incumbents >= 1);
        let (outcome, final_snapshots) = finished.expect("expected Finished message");
        assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
        assert!(outcome.best_solution.is_some());

        let worker_ids: HashSet<Option<usize>> =
            final_snapshots.iter().map(|s| s.worker_id).collect();
        assert!(
            worker_ids.contains(&Some(0)) && worker_ids.contains(&Some(1)),
            "expected final snapshots for both workers 0 and 1, got {worker_ids:?}"
        );
    }

    #[test]
    fn run_worker_respects_pre_cancelled_token() {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let options = IrSolveOptions::simple_search();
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
            thread_allocation: crate::editor::ir_solver::ThreadAllocation::Manual {
                heuristic_threads: 2,
                highs_threads: 0,
            },
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: None,
            fixed_seed: Some(7),
        };
        let cancel = CancelToken::new();
        let worker_cancel = cancel.clone();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<WorkerMsg>(WORKER_CHANNEL_CAPACITY);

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
                WorkerMsg::ParetoArchive { .. }
                | WorkerMsg::ExactStatus(_)
                | WorkerMsg::ExactLogBatch(_) => {}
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

    #[test]
    fn run_worker_hybrid_highs_streams_telemetry_logs_and_finishes_cleanly() {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let options = IrSolveOptions {
            thread_allocation: crate::editor::ir_solver::ThreadAllocation::Manual {
                heuristic_threads: 1,
                highs_threads: 1,
            },
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: Some(15),
            fixed_seed: Some(42),
        };

        let cancel = CancelToken::new();
        let worker_cancel = cancel.clone();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<WorkerMsg>(WORKER_CHANNEL_CAPACITY);

        let params = inner.params.clone();
        let colloscope = inner.colloscope.clone();
        let handle = std::thread::spawn(move || {
            run_worker(config, options, params, colloscope, 1, worker_cancel, tx);
        });

        let mut saw_ready = false;
        let mut saw_incumbent = false;
        let mut exact_phases: Vec<ExactPhase> = Vec::new();
        let mut latest_exact_telemetry: Option<ExactTelemetry> = None;
        let mut console_buf = ConsoleRingBuffer::default();
        let mut store = CandidateStore::new();
        let mut finished_outcome: Option<SolveOutcome> = None;
        let mut cancelled_early = false;

        while let Some(msg) = rx.blocking_recv() {
            assert!(
                finished_outcome.is_none(),
                "WorkerMsg::Finished must be strictly the final message, got {msg:?}"
            );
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
                    breakdown,
                    origin,
                    found_at_ms,
                } => {
                    assert!(saw_ready, "Incumbent must follow Ready");
                    saw_incumbent = true;
                    store.upsert_global_best(
                        *solution,
                        *colloscope,
                        *breakdown,
                        found_at_ms,
                        origin,
                    );
                }
                WorkerMsg::ParetoArchive { .. } => {
                    assert!(saw_ready, "ParetoArchive must follow Ready");
                }
                WorkerMsg::ExactStatus(telemetry) => {
                    exact_phases.push(telemetry.phase);
                    latest_exact_telemetry = Some(*telemetry);
                }
                WorkerMsg::ExactLogBatch(lines) => {
                    console_buf.push_batch(lines);
                }
                WorkerMsg::Finished { outcome, .. } => {
                    assert!(saw_ready, "Finished must follow Ready");
                    finished_outcome = Some(*outcome);
                }
                WorkerMsg::Failed(err) => {
                    panic!("unexpected hybrid HiGHS worker failure on hogwarts: {err}");
                }
            }

            // Cancel promptly once we have verified live HiGHS telemetry + logs + incumbent.
            let highs_active = exact_phases
                .iter()
                .any(|p| matches!(p, ExactPhase::Running | ExactPhase::Done));
            if !cancelled_early && saw_incumbent && highs_active && !console_buf.is_empty() {
                cancel.cancel();
                cancelled_early = true;
            }
        }

        handle.join().expect("worker thread should exit cleanly");

        assert!(saw_ready, "expected Ready message");
        assert!(saw_incumbent, "expected at least one incumbent on hogwarts");
        assert!(
            exact_phases
                .iter()
                .any(|p| matches!(p, ExactPhase::Running | ExactPhase::Done)),
            "expected HiGHS to reach Running/Done, observed phases: {exact_phases:?}"
        );
        assert!(
            !console_buf.is_empty(),
            "expected HiGHS log lines in ConsoleRingBuffer (exact_disable_logging = false)"
        );

        let outcome = finished_outcome.expect("expected terminal Finished message");
        assert!(
            matches!(outcome.status, SolveStatus::Stopped | SolveStatus::Optimal),
            "expected Stopped or Optimal, got {:?}",
            outcome.status
        );
        assert!(outcome.best_solution.is_some());

        // UI labels and summaries for HiGHS.
        let coop_cfg = options.to_cooperative_config(0);
        let slot_plan = coop_cfg.resolve_slots();
        assert_eq!(slot_plan, options.resolve_slots(8));
        let mode_summary = format_engine_mode_summary(coop_cfg.engine_mode, slot_plan);
        assert_eq!(mode_summary, "Hybride (1 IR + HiGHS)");

        let labels = ExactUiLabels::HIGHS;
        assert_eq!(labels.tab_title, "HiGHS");
        assert_eq!(labels.card_title, "HiGHS");

        assert_eq!(
            ExactUiLabels::format_detail_header(slot_plan.exact_threads),
            "Solveur exact HiGHS (intégré)"
        );
        assert_eq!(
            ExactUiLabels::format_card_title(slot_plan.exact_threads),
            "HiGHS"
        );
        assert_eq!(
            ExactUiLabels::format_detail_header(4),
            "Solveur exact HiGHS (intégré · 4 fils)"
        );
        assert_eq!(ExactUiLabels::format_card_title(4), "HiGHS (4 fils)");

        let highs_origin = CandidateOrigin::from_incumbent_source(IncumbentSource::ExternalExact);
        assert_eq!(highs_origin.short_label(), "HiGHS");

        let tel = latest_exact_telemetry.expect("expected ExactTelemetry from HiGHS");
        let preview = format_exact_card_preview(&console_buf, Some(&tel), EXACT_CARD_PREVIEW_LINES);
        assert!(!preview.is_empty());
        assert!(store.selected().is_some());
    }

    #[test]
    fn convergence_chart_visibility_matches_stop_mode_and_active_engines() {
        let heur_only = EngineSlotPlan {
            heuristic_workers: 1,
            run_exact: false,
            exact_threads: 0,
        };
        let hybrid = EngineSlotPlan {
            heuristic_workers: 2,
            run_exact: true,
            exact_threads: 4,
        };
        let exact_only = EngineSlotPlan {
            heuristic_workers: 0,
            run_exact: true,
            exact_threads: 4,
        };

        // Continuous optimization always displays the convergence chart.
        assert!(should_show_convergence_chart(
            IrSolveStopMode::Continuous,
            heur_only
        ));
        assert!(should_show_convergence_chart(
            IrSolveStopMode::Continuous,
            hybrid
        ));
        assert!(should_show_convergence_chart(
            IrSolveStopMode::Continuous,
            exact_only
        ));

        // First-solution search hides the chart whenever heuristic workers drive termination.
        assert!(!should_show_convergence_chart(
            IrSolveStopMode::FirstSolution,
            heur_only
        ));
        assert!(!should_show_convergence_chart(
            IrSolveStopMode::FirstSolution,
            hybrid
        ));

        // Exact-only still optimizes continuously even if FirstSolution was selected.
        assert!(should_show_convergence_chart(
            IrSolveStopMode::FirstSolution,
            exact_only
        ));

        // Canonical presets behave as expected.
        let complete = IrSolveOptions::complete_optimization();
        assert!(should_show_convergence_chart(
            complete.stop_mode,
            complete.resolve_slots(8)
        ));
        let simple = IrSolveOptions::simple_search();
        assert!(!should_show_convergence_chart(
            simple.stop_mode,
            simple.resolve_slots(8)
        ));
    }

    #[test]
    fn pareto_header_import_button_and_best_objective_anchor_on_global_best() {
        let mut store = CandidateStore::new();
        let active = vec![true, true, false, false];
        let stats_stale = SolverStats {
            best_objective: Some(40_000.0),
            ..SolverStats::default()
        };

        // Before any candidate: falls back to latest_stats.best_objective.
        assert_eq!(compute_best_objective(&store, &stats_stale), Some(40_000.0));
        assert_eq!(
            format_import_button_label(true, false),
            "Importer la solution"
        );
        assert_eq!(
            format_import_button_label(false, false),
            "Accepter la solution"
        );
        assert_eq!(
            format_import_button_label(true, true),
            "Importer l'alternative"
        );
        assert_eq!(
            format_import_button_label(false, true),
            "Accepter l'alternative"
        );
        assert_eq!(
            format_import_button_tooltip(None, true, false),
            "Importer la solution sélectionnée dans le document ; la résolution continue"
        );
        assert_eq!(
            format_import_button_tooltip(None, false, false),
            "Importer la solution sélectionnée et fermer la fenêtre"
        );

        let make_prep = |pareto_id: u64,
                         role: ParetoRole,
                         label: &str,
                         objective: f64,
                         source: IncumbentSource| PreparedCandidate {
            pareto_id,
            role,
            label: label.to_string(),
            solution: IncumbentSolution {
                base_values: vec![pareto_id as i64],
                objective,
                stats: SolverStats {
                    best_objective: Some(objective),
                    ..SolverStats::default()
                },
                source,
            },
            colloscope: Colloscope::default(),
            breakdown: ScoreBreakdown {
                total: objective,
                items: Vec::new(),
            },
            axis_scores: vec![objective * 0.5, objective * 0.5, 0.0, 0.0],
            found_at_ms: pareto_id * 100,
            origin: CandidateOrigin::from_incumbent_source(source),
        };

        store.replace_from_pareto(
            vec![
                make_prep(
                    1,
                    ParetoRole::GlobalBest,
                    "Meilleure globale",
                    32_920.0,
                    IncumbentSource::ExternalExact,
                ),
                make_prep(
                    2,
                    ParetoRole::AxisChampion { axes: vec![1] },
                    "Meilleures rotations",
                    34_120.0,
                    IncumbentSource::HeuristicWorker(1),
                ),
                make_prep(
                    3,
                    ParetoRole::Compromise,
                    "Équilibrée",
                    32_920.0 + 5e-10,
                    IncumbentSource::HeuristicWorker(0),
                ),
                make_prep(
                    4,
                    ParetoRole::Compromise,
                    "Compromis",
                    32_800.0,
                    IncumbentSource::HeuristicWorker(0),
                ),
            ],
            9,
            active,
        );

        // Slot 0 selected -> no delta in header, global best objective = 32 920,0.
        assert_eq!(
            format_candidate_header(store.selected(), store.global_best(), &DialogPhase::Running),
            "Meilleure globale · 32\u{202f}920,0 · HiGHS"
        );
        assert_eq!(compute_best_objective(&store, &stats_stale), Some(32_920.0));
        assert_eq!(
            format_import_button_tooltip(store.selected(), true, false),
            "Importer « Meilleure globale » (32\u{202f}920,0) dans le document ; la résolution continue"
        );

        // Inspect alternative index 1 (+1 200,0): best_objective MUST stay anchored on Slot 0 (32 920,0)!
        assert!(store.select(1));
        assert!(store.is_inspecting_alternative());
        assert_eq!(compute_best_objective(&store, &stats_stale), Some(32_920.0));
        assert_eq!(
            format_candidate_header(store.selected(), store.global_best(), &DialogPhase::Running),
            "Meilleures rotations · 34\u{202f}120,0 (+1\u{202f}200,0) · Heuristique 2"
        );
        assert_eq!(
            format_import_button_tooltip(store.selected(), true, false),
            "Importer « Meilleures rotations » (34\u{202f}120,0) dans le document ; la résolution continue"
        );
        assert_eq!(
            format_import_button_tooltip(store.selected(), false, false),
            "Importer « Meilleures rotations » (34\u{202f}120,0) et fermer la fenêtre"
        );
        assert_eq!(
            format_import_button_tooltip(store.selected(), true, true),
            "Le document contient déjà cette solution"
        );

        // Inspect tied alternative index 2 (|diff| <= 1e-9): delta omitted.
        assert!(store.select(2));
        assert_eq!(
            format_candidate_header(store.selected(), store.global_best(), &DialogPhase::Running),
            "Équilibrée · 32\u{202f}920,0 · Heuristique 1"
        );

        // Inspect lower alternative index 3: Unicode minus, never "+-0,0".
        assert!(store.select(3));
        let lower_hdr =
            format_candidate_header(store.selected(), store.global_best(), &DialogPhase::Running);
        assert_eq!(
            lower_hdr,
            "Compromis · 32\u{202f}800,0 (\u{2212}120,0) · Heuristique 1"
        );
        assert!(!lower_hdr.contains("+-"));
    }

    fn assert_valid_prepared_pareto_archive(
        candidates: &[PreparedCandidate],
        front_size: usize,
        active_axes: &[bool],
    ) {
        assert!(
            !candidates.is_empty(),
            "prepared Pareto archive must be non-empty"
        );
        assert!(
            candidates.len() <= front_size,
            "curated candidates len ({}) must be <= front_size ({front_size})",
            candidates.len()
        );
        assert_eq!(
            active_axes.len(),
            ColloscopeParetoAxis::COUNT,
            "active_axes length must equal ColloscopeParetoAxis::COUNT"
        );
        let active_count = active_axes.iter().filter(|&&a| a).count();
        assert!(
            active_count >= 2,
            "expected at least 2 active Pareto axes, got {active_axes:?}"
        );
        assert_eq!(
            candidates[0].role,
            ParetoRole::GlobalBest,
            "slot 0 must have role ParetoRole::GlobalBest"
        );

        let global_obj = candidates[0].solution.objective;
        for (idx, cand) in candidates.iter().enumerate() {
            assert!(
                global_obj <= cand.solution.objective + 1e-6,
                "slot 0 objective ({global_obj}) must be <= candidate {idx} objective ({})",
                cand.solution.objective
            );
            assert!(
                !cand.label.is_empty(),
                "candidate {idx} must have a non-empty label"
            );
            assert!(
                cand.solution.objective.is_finite(),
                "candidate {idx} objective must be finite, got {}",
                cand.solution.objective
            );
            assert!(
                (cand.breakdown.total - cand.solution.objective).abs() < 1e-6,
                "candidate {idx} breakdown.total ({}) != objective ({})",
                cand.breakdown.total,
                cand.solution.objective
            );
            assert!(
                (cand.breakdown.items_sum() - cand.breakdown.total).abs() < 1e-6,
                "candidate {idx} breakdown.items_sum() ({}) != breakdown.total ({})",
                cand.breakdown.items_sum(),
                cand.breakdown.total
            );
            assert_eq!(
                cand.axis_scores.len(),
                ColloscopeParetoAxis::COUNT,
                "candidate {idx} must have {} axis_scores",
                ColloscopeParetoAxis::COUNT
            );
            assert!(
                cand.axis_scores.iter().all(|v| v.is_finite()),
                "candidate {idx} axis_scores must all be finite: {:?}",
                cand.axis_scores
            );
            let expected_axes = axis_scores_from_breakdown(&cand.breakdown);
            for (axis_idx, (&got, &expected)) in cand
                .axis_scores
                .iter()
                .zip(expected_axes.iter())
                .enumerate()
            {
                assert!(
                    (got - expected).abs() < 1e-5,
                    "candidate {idx} axis {axis_idx} score ({got}) != breakdown sum ({expected})"
                );
            }
        }

        const EPS: f64 = 1e-6;
        for i in 0..candidates.len() {
            for j in 0..candidates.len() {
                if i == j {
                    continue;
                }
                let mut all_le = true;
                let mut any_lt = false;
                for (a, &is_active) in active_axes.iter().enumerate() {
                    if !is_active {
                        continue;
                    }
                    let ci = candidates[i].axis_scores[a];
                    let cj = candidates[j].axis_scores[a];
                    if ci > cj + EPS {
                        all_le = false;
                        break;
                    }
                    if ci < cj - EPS {
                        any_lt = true;
                    }
                }
                assert!(
                    !(all_le && any_lt),
                    "candidate {i} ({:?}) strictly dominates candidate {j} ({:?}) on active axes {active_axes:?}",
                    candidates[i].axis_scores,
                    candidates[j].axis_scores
                );
            }
        }
    }

    #[test]
    fn run_worker_continuous_streams_pareto_archive_and_preserves_selection() {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let options = IrSolveOptions {
            thread_allocation: ThreadAllocation::Manual {
                heuristic_threads: 2,
                highs_threads: 1,
            },
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: Some(2),
            fixed_seed: Some(42),
        };
        let cancel = CancelToken::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<WorkerMsg>(WORKER_CHANNEL_CAPACITY);

        let params = inner.params.clone();
        let colloscope = inner.colloscope.clone();
        let handle = std::thread::spawn(move || {
            run_worker(config, options, params, colloscope, 1, cancel, tx);
        });

        let mut saw_ready = false;
        let mut saw_incumbent = false;
        let mut pareto_msg_count = 0usize;
        let mut saw_final_pareto = false;
        let mut store = CandidateStore::new();
        let mut latest_stats = SolverStats::default();
        let mut final_prepared: Option<(Vec<PreparedCandidate>, usize, Vec<bool>)> = None;
        let mut finished_outcome: Option<SolveOutcome> = None;

        while let Some(msg) = rx.blocking_recv() {
            assert!(
                finished_outcome.is_none(),
                "WorkerMsg::Finished must be strictly the last message, got {msg:?}"
            );
            match msg {
                WorkerMsg::Ready { layout, ir_stats } => {
                    assert!(!saw_ready, "Ready must be emitted once");
                    assert!(!layout.is_empty());
                    assert!(ir_stats.num_base_vars > 0);
                    saw_ready = true;
                }
                WorkerMsg::Snapshot(snap) => {
                    assert!(saw_ready, "Snapshot must follow Ready");
                    latest_stats = snap.stats;
                }
                WorkerMsg::Incumbent {
                    solution,
                    colloscope,
                    breakdown,
                    origin,
                    found_at_ms,
                } => {
                    assert!(saw_ready, "Incumbent must follow Ready");
                    saw_incumbent = true;
                    latest_stats = solution.stats.clone();
                    let prev_alt_id = if store.is_inspecting_alternative() {
                        store.selected().and_then(|c| c.pareto_id)
                    } else {
                        None
                    };
                    store.upsert_global_best(
                        *solution,
                        *colloscope,
                        *breakdown,
                        found_at_ms,
                        origin,
                    );
                    if let Some(alt_id) = prev_alt_id {
                        assert!(
                            store.is_inspecting_alternative(),
                            "Incumbent must not yank selection away from inspected alternative"
                        );
                        assert_eq!(store.selected().and_then(|c| c.pareto_id), Some(alt_id));
                    }
                    assert_eq!(
                        compute_best_objective(&store, &latest_stats),
                        store.global_best().map(CandidateSolution::objective)
                    );
                }
                WorkerMsg::ParetoArchive {
                    candidates,
                    front_size,
                    active_axes,
                } => {
                    assert!(saw_ready, "ParetoArchive must follow Ready");
                    assert_valid_prepared_pareto_archive(&candidates, front_size, &active_axes);
                    pareto_msg_count += 1;

                    let prev_alt_id = if store.is_inspecting_alternative() {
                        store.selected().and_then(|c| c.pareto_id)
                    } else {
                        None
                    };
                    let still_present = prev_alt_id
                        .is_some_and(|pid| candidates.iter().any(|c| c.pareto_id == pid));

                    store.replace_from_pareto(candidates, front_size, active_axes);

                    if still_present {
                        assert_eq!(
                            store.selected().and_then(|c| c.pareto_id),
                            prev_alt_id,
                            "live ParetoArchive update must preserve selected pareto_id"
                        );
                    } else if !store.is_inspecting_alternative() && store.len() > 1 {
                        assert!(store.select(1));
                        assert!(store.is_inspecting_alternative());
                    }
                    assert_eq!(
                        compute_best_objective(&store, &latest_stats),
                        store.global_best().map(CandidateSolution::objective)
                    );
                }
                WorkerMsg::ExactStatus(_) | WorkerMsg::ExactLogBatch(_) => {}
                WorkerMsg::Finished {
                    outcome,
                    final_pareto,
                    ..
                } => {
                    assert!(saw_ready, "Finished must follow Ready");
                    latest_stats = outcome.stats.clone();
                    if let Some((candidates, front_size, active_axes)) = final_pareto {
                        assert_valid_prepared_pareto_archive(&candidates, front_size, &active_axes);
                        saw_final_pareto = true;
                        final_prepared =
                            Some((candidates.clone(), front_size, active_axes.clone()));

                        let prev_alt_id = if store.is_inspecting_alternative() {
                            store.selected().and_then(|c| c.pareto_id)
                        } else {
                            None
                        };
                        let still_present = prev_alt_id
                            .is_some_and(|pid| candidates.iter().any(|c| c.pareto_id == pid));

                        store.replace_from_pareto(candidates, front_size, active_axes);

                        if still_present {
                            assert_eq!(
                                store.selected().and_then(|c| c.pareto_id),
                                prev_alt_id,
                                "Finished final_pareto update must preserve selected pareto_id"
                            );
                        }
                    }
                    finished_outcome = Some(*outcome);
                }
                WorkerMsg::Failed(err) => {
                    panic!("unexpected continuous hybrid worker failure on hogwarts: {err}");
                }
            }
        }

        handle.join().expect("worker thread should exit cleanly");

        assert!(saw_ready, "expected Ready message");
        assert!(saw_incumbent, "expected at least one Incumbent on hogwarts");
        assert!(
            pareto_msg_count > 0 || saw_final_pareto,
            "expected at least one streamed ParetoArchive or Finished.final_pareto"
        );

        let outcome = finished_outcome.expect("expected Finished message");
        let best_sol = outcome
            .best_solution
            .as_ref()
            .expect("expected best_solution in outcome");
        let store_global = store
            .global_best()
            .expect("CandidateStore must contain global_best");
        assert!(
            (store_global.objective() - best_sol.objective).abs() < 1e-6,
            "store.global_best() objective ({}) != outcome.best_solution ({})",
            store_global.objective(),
            best_sol.objective
        );
        assert_eq!(store_global.base_values(), best_sol.base_values.as_slice());
        assert_eq!(store_global.role, ParetoRole::GlobalBest);
        assert_eq!(
            compute_best_objective(&store, &outcome.stats),
            Some(store_global.objective()),
            "best_objective KPI must stay anchored on Slot 0"
        );

        // Deterministic verification of reordered-alternative selection preservation,
        // Slot 0 KPI anchoring, and per-tag ScoreBreakdownDelta + format_score_delta coherence.
        let (final_candidates, final_front_size, final_active_axes) = final_prepared
            .expect("continuous hybrid run on hogwarts must deliver Finished.final_pareto");
        let sim_candidates = if final_candidates.len() > 1 {
            final_candidates.clone()
        } else {
            // Defensive fallback if an overloaded CI host found only 1 non-dominated solution
            // within the 2 s budget: synthesize a distinct alternative from Slot 0 so the
            // selection-preservation and ScoreBreakdownDelta assertions always execute.
            let mut alt = final_candidates[0].clone();
            alt.pareto_id = alt.pareto_id.saturating_add(500);
            alt.role = ParetoRole::Compromise;
            alt.label = "Compromis synthétique".to_string();
            if let Some(first_item) = alt.breakdown.items.first_mut() {
                first_item.score += 120.0;
                alt.breakdown.total += 120.0;
                alt.solution.objective += 120.0;
                alt.axis_scores = axis_scores_from_breakdown(&alt.breakdown);
            }
            vec![final_candidates[0].clone(), alt]
        };

        let mut sim_store = CandidateStore::new();
        sim_store.replace_from_pareto(
            sim_candidates.clone(),
            final_front_size.max(sim_candidates.len()),
            final_active_axes.clone(),
        );

        assert!(sim_store.len() > 1);
        assert!(sim_store.select(1));
        assert!(sim_store.is_inspecting_alternative());
        let selected_pid = sim_store
            .selected()
            .and_then(|c| c.pareto_id)
            .expect("selected alternative must have pareto_id");
        let slot0_obj = sim_store.global_best().unwrap().objective();
        assert_eq!(
            compute_best_objective(&sim_store, &outcome.stats),
            Some(slot0_obj),
            "KPI must remain anchored on Slot 0 while inspecting alternative"
        );

        // Reorder alternatives (1..) so the inspected candidate shifts index while
        // keeping its pareto_id.
        let mut reordered = sim_candidates.clone();
        if reordered.len() > 2 {
            reordered[1..].reverse();
        } else {
            let mut extra = reordered[1].clone();
            extra.pareto_id = reordered.iter().map(|c| c.pareto_id).max().unwrap_or(0) + 1_000;
            reordered.insert(1, extra);
        }
        let new_expected_pos = reordered
            .iter()
            .position(|c| c.pareto_id == selected_pid)
            .expect("selected pareto_id must still exist in reordered list");
        assert!(new_expected_pos > 1);

        let changed = sim_store.replace_from_pareto(
            reordered.clone(),
            final_front_size.max(reordered.len()),
            final_active_axes.clone(),
        );
        assert!(
            !changed,
            "preserving exact pareto_id across reordered alternatives must report unchanged selection"
        );
        assert_eq!(sim_store.selected_index(), new_expected_pos);
        assert_eq!(
            sim_store.selected().and_then(|c| c.pareto_id),
            Some(selected_pid)
        );
        assert!(sim_store.is_inspecting_alternative());
        assert_eq!(
            compute_best_objective(&sim_store, &outcome.stats),
            Some(slot0_obj),
            "KPI must remain anchored on Slot 0 after reordered Pareto update"
        );

        // Verify ScoreBreakdownDelta + format_score_delta + header/row formatters across
        // every alternative against Slot 0.
        let global = sim_store.global_best().unwrap();
        for alt in &sim_store.as_slice()[1..] {
            let mut delta_sum = 0.0_f64;
            for tag in TAG_DISPLAY_ORDER {
                let delta = alt.breakdown.delta_for_tag(tag, &global.breakdown);
                delta_sum += delta.delta;
                match (delta.direction, format_score_delta(delta)) {
                    (DeltaDirection::Equal, None) => {}
                    (DeltaDirection::Better, Some(text)) => {
                        assert!(
                            text.starts_with('\u{2212}'),
                            "Better delta must start with Unicode minus: {text}"
                        );
                        assert!(
                            !text.contains("+-"),
                            "formatted delta must never contain '+-': {text}"
                        );
                    }
                    (DeltaDirection::Worse, Some(text)) => {
                        assert!(
                            text.starts_with('+'),
                            "Worse delta must start with '+': {text}"
                        );
                        assert!(
                            !text.contains("+-"),
                            "formatted delta must never contain '+-': {text}"
                        );
                    }
                    (dir, formatted) => {
                        panic!(
                            "inconsistent ScoreBreakdownDelta ({dir:?}, {formatted:?}) for {tag:?}"
                        );
                    }
                }
            }
            let expected_total_delta = alt.breakdown.total - global.breakdown.total;
            assert!(
                (delta_sum - expected_total_delta).abs() < 1e-5,
                "per-tag delta sum ({delta_sum}) != total delta ({expected_total_delta})"
            );

            let header = format_candidate_header(Some(alt), Some(global), &DialogPhase::Running);
            assert!(
                !header.contains("+-"),
                "candidate header must never contain '+-': {header}"
            );
            let row = format_candidate_row_summary(alt, global, sim_store.active_axes(), false);
            if let Some(ref d) = row.delta_text {
                assert!(
                    !d.contains("+-"),
                    "row delta_text must never contain '+-': {d}"
                );
            }
            assert!(
                !row.subtitle.contains("+-"),
                "row subtitle must never contain '+-': {}",
                row.subtitle
            );
        }
    }

    #[test]
    fn run_worker_first_solution_emits_zero_pareto_archive() {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let options = IrSolveOptions::simple_search();
        let cancel = CancelToken::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<WorkerMsg>(WORKER_CHANNEL_CAPACITY);

        let params = inner.params.clone();
        let colloscope = inner.colloscope.clone();
        let handle = std::thread::spawn(move || {
            run_worker(config, options, params, colloscope, 1, cancel, tx);
        });

        let mut saw_ready = false;
        let mut pareto_msg_count = 0usize;
        let mut finished_outcome: Option<SolveOutcome> = None;

        while let Some(msg) = rx.blocking_recv() {
            assert!(
                finished_outcome.is_none(),
                "WorkerMsg::Finished must be strictly the last message, got {msg:?}"
            );
            match msg {
                WorkerMsg::Ready { layout, ir_stats } => {
                    assert!(!saw_ready, "Ready must be emitted once");
                    assert!(!layout.is_empty());
                    assert!(ir_stats.num_base_vars > 0);
                    saw_ready = true;
                }
                WorkerMsg::Snapshot(_)
                | WorkerMsg::Incumbent { .. }
                | WorkerMsg::ExactStatus(_)
                | WorkerMsg::ExactLogBatch(_) => {}
                WorkerMsg::ParetoArchive { .. } => {
                    pareto_msg_count += 1;
                }
                WorkerMsg::Finished {
                    outcome,
                    final_pareto,
                    ..
                } => {
                    assert!(saw_ready, "Finished must follow Ready");
                    assert!(
                        final_pareto.is_none(),
                        "FirstSolution Finished must leave final_pareto = None"
                    );
                    finished_outcome = Some(*outcome);
                }
                WorkerMsg::Failed(err) => {
                    panic!("unexpected simple_search worker failure on hogwarts: {err}");
                }
            }
        }

        handle.join().expect("worker thread should exit cleanly");

        assert!(saw_ready, "expected Ready message");
        assert_eq!(
            pareto_msg_count, 0,
            "FirstSolution must emit 0 WorkerMsg::ParetoArchive messages"
        );
        let outcome = finished_outcome.expect("expected Finished message");
        assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
        assert!(outcome.best_solution.is_some());
        assert!(
            outcome.pareto_archive.is_empty(),
            "FirstSolution outcome.pareto_archive must be empty"
        );
    }
}
