//! Pure formatting/state helpers and dynamic GTK4 card & detail-tab widgets for
//! heuristic workers (`Heuristique 1..N`) and the exact ILP solver (CoinCBC / HiGHS, Plans 6–6b).

use std::sync::Arc;

use collomatique_constraints_colloscopes::{ExactBackend, ExactPhase, ExactTelemetry};
use collomatique_ir_solver::{SolveStatus, SolverPhase, VisualSnapshot};
use collomatique_model_ir::IrStats;
use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, GridExt, ToggleButtonExt, WidgetExt};
use relm4::gtk;

use super::cbc_console::{CbcConsoleView, ConsoleRingBuffer};
use super::convergence_chart::ConvergenceChart;
use super::minimap::{ColloscopeMinimap, MinimapFrame, MinimapLayout};

/// Tab name for the main dashboard page in `adw::ViewStack`.
pub(crate) const DASHBOARD_TAB: &str = "dashboard";

/// Tab name for the exact-solver detail page in `adw::ViewStack`.
pub(crate) const EXACT_TAB: &str = "exact";

/// Maximum characters displayed per line in the compact 4-line exact-solver card preview.
const CBC_PREVIEW_MAX_CHARS: usize = 58;

/// Fixed horizontal width (px) for compact heuristic worker dashboard cards
/// and the single-preview dashboard tab card (first-solution mode).
const HEURISTIC_CARD_WIDTH: i32 = 210;

/// Fixed horizontal width (px) for the combined dashboard tab card
/// (best-solution minimap + convergence sparkline side by side).
const DASHBOARD_CARD_WIDE_WIDTH: i32 = 300;

/// Fixed horizontal width (px) for the compact exact-solver dashboard card.
const EXACT_CARD_WIDTH: i32 = 320;

/// Fixed width (px) for the right-hand stats / ILP-metrics sidebar on detail tabs.
const DETAIL_SIDEBAR_WIDTH: i32 = 300;

/// Maximum character width requested by compact exact-solver console preview labels
/// so live log lines never widen the fixed-size card.
const EXACT_PREVIEW_MAX_WIDTH_CHARS: i32 = 38;

/// Registers the lightweight CSS classes used by the permanent bottom visual tab bar
/// once per display, built from Libadwaita's semantic theme colors.
pub(crate) fn ensure_solver_tabs_css() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| {
        if let Some(display) = gtk::gdk::Display::default() {
            let provider = gtk::CssProvider::new();
            #[allow(deprecated)]
            provider.load_from_data(
                ".solver-tab-bar {\n\
                    background-color: alpha(@window_fg_color, 0.03);\n\
                }\n\
                button.solver-tab-card {\n\
                    padding: 0;\n\
                    transition: box-shadow 120ms ease, background-color 120ms ease;\n\
                }\n\
                button.solver-tab-card:checked {\n\
                    box-shadow: inset 0 0 0 2px @accent_bg_color;\n\
                    background-color: alpha(@accent_bg_color, 0.10);\n\
                }\n\
                button.solver-tab-card:checked:hover {\n\
                    background-color: alpha(@accent_bg_color, 0.14);\n\
                }\n\
                checkbutton.solver-header-check {\n\
                    min-height: 0;\n\
                    padding-top: 0;\n\
                    padding-bottom: 0;\n\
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

/// Format the compact one-line subtitle on the permanent `Tableau de bord` thumbnail tab.
pub(crate) fn format_dashboard_card_subtitle(
    best_objective: Option<f64>,
    dual_bound: Option<f64>,
    finished_status: Option<SolveStatus>,
) -> String {
    if let Some(obj) = best_objective.filter(|v| v.is_finite()) {
        let obj_str = format_objective(Some(obj));
        if finished_status == Some(SolveStatus::Optimal) {
            return format!("Optimal · {obj_str}");
        }
        if let Some(gap_str) = format_gap(Some(obj), dual_bound) {
            return format!("{obj_str} · {gap_str}");
        }
        return obj_str;
    }

    match finished_status {
        Some(SolveStatus::Infeasible) => "Infaisable".to_string(),
        Some(_) => "Aucune solution".to_string(),
        None => "Recherche…".to_string(),
    }
}

/// All CSS accent/status classes dynamically toggled on exact-solver phase badges.
const CBC_PHASE_CSS_CLASSES: [&str; 5] = ["dimmed", "accent", "success", "warning", "error"];

/// Backend-specific French UI labels for the exact-solver dashboard card and detail tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExactUiLabels {
    #[allow(dead_code)]
    pub tab_title: &'static str,
    pub card_title: &'static str,
    pub card_tooltip: &'static str,
    pub detail_header_title: &'static str,
    pub solutions_caption: &'static str,
    pub best_primal_caption: &'static str,
    #[allow(dead_code)]
    pub console_caption: &'static str,
}

impl ExactUiLabels {
    /// Return the localized French labels for `backend` (`CoinCBC` or `HiGHS`).
    pub(crate) const fn for_backend(backend: ExactBackend) -> Self {
        match backend {
            ExactBackend::CoinCbc => Self {
                tab_title: "CoinCBC",
                card_title: "CoinCBC",
                card_tooltip: "Ouvrir l'onglet CoinCBC et sa console complète",
                detail_header_title: "Solveur exact CoinCBC (sous-processus)",
                solutions_caption: "Solutions CoinCBC",
                best_primal_caption: "Meilleur primal CoinCBC",
                console_caption: "Sortie console CoinCBC",
            },
            ExactBackend::Highs => Self {
                tab_title: "HiGHS",
                card_title: "HiGHS",
                card_tooltip: "Ouvrir l'onglet HiGHS et sa console complète",
                detail_header_title: "Solveur exact HiGHS (intégré)",
                solutions_caption: "Solutions HiGHS",
                best_primal_caption: "Meilleur primal HiGHS",
                console_caption: "Sortie console HiGHS",
            },
        }
    }

    /// Format the detail-tab header title, appending the thread count when `exact_threads > 1`.
    pub(crate) fn format_detail_header(backend: ExactBackend, exact_threads: usize) -> String {
        if exact_threads > 1 {
            match backend {
                ExactBackend::Highs => {
                    format!("Solveur exact HiGHS (intégré · {exact_threads} fils)")
                }
                ExactBackend::CoinCbc => {
                    format!("Solveur exact CoinCBC (sous-processus · {exact_threads} fils)")
                }
            }
        } else {
            Self::for_backend(backend).detail_header_title.to_string()
        }
    }

    /// Format the compact dashboard card title, appending the thread count when `exact_threads > 1`.
    pub(crate) fn format_card_title(backend: ExactBackend, exact_threads: usize) -> String {
        let base = Self::for_backend(backend).card_title;
        if exact_threads > 1 {
            format!("{base} ({exact_threads} fils)")
        } else {
            base.to_string()
        }
    }
}

// ---------------------------------------------------------------------------
// Pure French formatting helpers (100 % headless-testable)
// ---------------------------------------------------------------------------

/// Format an unsigned counter with narrow non-breaking space grouping (e.g. `18\u{202f}420`).
pub(crate) fn format_count(n: u64) -> String {
    let digits = n.to_string();
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3 * 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(ch);
    }
    out
}

/// Format a search node throughput (`nodes` over `elapsed_ms`) with French decimal comma.
pub(crate) fn format_rate(nodes: u64, elapsed_ms: u64) -> String {
    if elapsed_ms == 0 || nodes == 0 {
        return "-".to_string();
    }
    let per_sec = (nodes as f64) * 1000.0 / (elapsed_ms as f64);
    if per_sec >= 1_000_000.0 {
        format!(
            "{} M/s",
            format!("{:.1}", per_sec / 1_000_000.0).replace('.', ",")
        )
    } else if per_sec >= 1_000.0 {
        format!(
            "{} k/s",
            format!("{:.1}", per_sec / 1_000.0).replace('.', ",")
        )
    } else {
        format!("{:.0} /s", per_sec)
    }
}

/// Format an optional objective score with grouped integer digits and French decimal comma
/// (e.g. `"14\u{202f}200,0"`, `"-12,3"`).
pub(crate) fn format_objective(value: Option<f64>) -> String {
    let Some(v) = value else {
        return "-".to_string();
    };
    if !v.is_finite() {
        return "-".to_string();
    }
    let v = if v == 0.0 { 0.0 } else { v };
    if v.abs() >= 1e15 {
        return format!("{v:.2e}").replace('.', ",");
    }
    let tenths = (v.abs() * 10.0).round() as u64;
    let sign = if v < 0.0 && tenths > 0 { "-" } else { "" };
    let whole = tenths / 10;
    let frac = tenths % 10;
    format!("{sign}{},{frac}", format_count(whole))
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

/// Filter out non-finite and exact-solver sentinel scalar bounds (`|b| >= 1e30`).
pub(crate) fn valid_dual_bound(bound: Option<f64>) -> Option<f64> {
    bound.filter(|b| b.is_finite() && b.abs() < 1e30)
}

/// Format the optimality gap between `best_objective` and `dual_bound`.
///
/// Returns `None` if either value is missing/non-finite/sentinel. Uses relative
/// percentage (`"4,5 %"`) when `|best| >= 1e-9`, `"0,0 %"` when `gap < 1e-9`,
/// and absolute gap otherwise (zero-score guard).
pub(crate) fn format_gap(best_objective: Option<f64>, dual_bound: Option<f64>) -> Option<String> {
    let best = best_objective.filter(|v| v.is_finite())?;
    let bound = valid_dual_bound(dual_bound)?;
    let gap = (best - bound).max(0.0);
    if gap < 1e-9 {
        return Some("0,0 %".to_string());
    }
    if best.abs() < 1e-9 {
        return Some(format_objective(Some(gap)));
    }
    let pct = (gap / best.abs()) * 100.0;
    if !pct.is_finite() {
        return None;
    }
    if pct >= 10_000.0 {
        return Some("> 9\u{202f}999 %".to_string());
    }
    let tenths = (pct * 10.0).round() as u64;
    let whole = tenths / 10;
    let frac = tenths % 10;
    Some(format!("{},{frac} %", format_count(whole)))
}

/// Full French label for a heuristic [`SolverPhase`].
pub(crate) fn format_solver_phase(phase: SolverPhase) -> &'static str {
    match phase {
        SolverPhase::Constructive => "Construction",
        SolverPhase::Lns => "Amélioration locale (LNS)",
    }
}

/// Compact French label for a heuristic [`SolverPhase`] on dashboard worker cards.
pub(crate) fn format_solver_phase_short(phase: SolverPhase) -> &'static str {
    match phase {
        SolverPhase::Constructive => "Constr.",
        SolverPhase::Lns => "LNS",
    }
}

/// French label for an [`ExactPhase`].
pub(crate) fn format_cbc_phase(phase: ExactPhase) -> &'static str {
    match phase {
        ExactPhase::WaitingWarmStart => "Attente warm-start",
        ExactPhase::LoweringIlp => "Traduction ILP",
        ExactPhase::Starting => "Démarrage",
        ExactPhase::Running => "En cours",
        ExactPhase::Done => "Terminé",
        ExactPhase::Skipped => "Ignoré",
        ExactPhase::Failed => "Erreur",
    }
}

/// Adwaita CSS semantic class for an [`ExactPhase`] badge.
pub(crate) fn cbc_phase_css_class(phase: ExactPhase) -> &'static str {
    match phase {
        ExactPhase::WaitingWarmStart | ExactPhase::LoweringIlp | ExactPhase::Starting => "dimmed",
        ExactPhase::Running => "accent",
        ExactPhase::Done => "success",
        ExactPhase::Skipped => "warning",
        ExactPhase::Failed => "error",
    }
}

/// Truncate a single line to at most `max_chars` Unicode scalar values, appending `"…"`.
fn truncate_preview_line(line: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut chars = line.chars();
    let mut out = String::new();
    for _ in 0..max_chars {
        match chars.next() {
            Some(c) => out.push(c),
            None => return out,
        }
    }
    if chars.next().is_some() {
        out.pop();
        out.push('…');
    }
    out
}

/// Format up to `max_lines` latest lines from `ring` for the dashboard exact-solver card,
/// falling back to a clear backend-specific French status line when no console output has
/// arrived yet.
pub(crate) fn format_cbc_card_preview(
    ring: &ConsoleRingBuffer,
    telemetry: Option<&ExactTelemetry>,
    max_lines: usize,
) -> String {
    let tail = ring.tail(max_lines);
    if !tail.is_empty() {
        return tail
            .into_iter()
            .map(|line| truncate_preview_line(line, CBC_PREVIEW_MAX_CHARS))
            .collect::<Vec<_>>()
            .join("\n");
    }

    let detail = telemetry
        .and_then(|t| t.status_detail.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match telemetry.map(|t| (t.backend, t.phase)) {
        Some((_, ExactPhase::WaitingWarmStart)) => {
            "En attente d'une première solution heuristique…".to_string()
        }
        Some((_, ExactPhase::LoweringIlp)) => {
            "Construction du programme linéaire (ILP)…".to_string()
        }
        Some((ExactBackend::CoinCbc, ExactPhase::Starting)) => {
            "Lancement du sous-processus CoinCBC…".to_string()
        }
        Some((ExactBackend::Highs, ExactPhase::Starting)) => {
            "Initialisation du solveur HiGHS…".to_string()
        }
        Some((backend, ExactPhase::Running)) => {
            format!("Résolution {} en cours…", backend.display_name())
        }
        Some((backend, ExactPhase::Done)) => detail
            .map(|d| truncate_preview_line(d, CBC_PREVIEW_MAX_CHARS))
            .unwrap_or_else(|| format!("Résolution {} terminée.", backend.display_name())),
        Some((backend, ExactPhase::Skipped)) => detail
            .map(|d| truncate_preview_line(d, CBC_PREVIEW_MAX_CHARS))
            .unwrap_or_else(|| format!("{} ignoré pour cette résolution.", backend.display_name())),
        Some((ExactBackend::CoinCbc, ExactPhase::Failed)) => detail
            .map(|d| truncate_preview_line(d, CBC_PREVIEW_MAX_CHARS))
            .unwrap_or_else(|| "Échec du sous-processus CoinCBC.".to_string()),
        Some((ExactBackend::Highs, ExactPhase::Failed)) => detail
            .map(|d| truncate_preview_line(d, CBC_PREVIEW_MAX_CHARS))
            .unwrap_or_else(|| "Échec du solveur HiGHS.".to_string()),
        None => "En attente de démarrage…".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Pure state & metrics structs (100 % headless-testable)
// ---------------------------------------------------------------------------

/// Formatted per-worker technical metrics displayed in the `Heuristique k` tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkerDetailMetrics {
    pub phase: &'static str,
    pub epoch: String,
    pub current_objective: String,
    pub best_objective: String,
    pub nodes_and_rate: String,
    pub backtracks: String,
    pub propagations: String,
    pub rollbacks: String,
    pub restarts: String,
    pub solutions_found: String,
    pub lns_summary: String,
    pub max_epoch: String,
    pub constraints_ratio: String,
}

/// Pure per-worker state tracking the latest [`VisualSnapshot`] and leader flag.
#[derive(Debug, Clone)]
pub(crate) struct HeuristicWorkerState {
    pub worker_id: usize,
    pub latest_snapshot: Option<VisualSnapshot>,
    pub is_leader: bool,
}

impl HeuristicWorkerState {
    pub(crate) fn new(worker_id: usize, is_leader: bool) -> Self {
        Self {
            worker_id,
            latest_snapshot: None,
            is_leader,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn title(&self) -> String {
        format!("Heuristique {}", self.worker_id + 1)
    }

    pub(crate) fn page_name(&self) -> String {
        format!("worker-{}", self.worker_id)
    }

    /// Compact one-line status for the dashboard card (e.g. `"LNS · S14/30"`).
    pub(crate) fn card_status_line(&self) -> String {
        let Some(snap) = &self.latest_snapshot else {
            return "Initialisation…".to_string();
        };
        let phase = format_solver_phase_short(snap.phase);
        if snap.num_epochs > 0 {
            let cur = (snap.current_epoch + 1).min(snap.num_epochs);
            format!("{phase} · S{cur}/{}", snap.num_epochs)
        } else {
            phase.to_string()
        }
    }

    /// Formatted header summary combining phase, active epoch, and local objectives.
    #[allow(dead_code)] // Used by tests and available for compact worker summaries.
    pub(crate) fn detail_header_line(&self) -> String {
        let m = self.detail_metrics(None);
        format!(
            "{} · {} · Courant : {} · Meilleur local : {}",
            m.phase, m.epoch, m.current_objective, m.best_objective
        )
    }

    /// Compute all formatted technical metrics from `latest_snapshot.local_stats()`.
    pub(crate) fn detail_metrics(&self, ir_stats: Option<IrStats>) -> WorkerDetailMetrics {
        let Some(snap) = &self.latest_snapshot else {
            let constraints_ratio = match ir_stats {
                Some(ir) => format!("{} (IR)", format_count(ir.num_constraints as u64)),
                None => "-".to_string(),
            };
            return WorkerDetailMetrics {
                phase: "Initialisation…",
                epoch: "-".to_string(),
                current_objective: "-".to_string(),
                best_objective: "-".to_string(),
                nodes_and_rate: "-".to_string(),
                backtracks: "-".to_string(),
                propagations: "-".to_string(),
                rollbacks: "-".to_string(),
                restarts: "-".to_string(),
                solutions_found: "0".to_string(),
                lns_summary: "-".to_string(),
                max_epoch: "-".to_string(),
                constraints_ratio,
            };
        };

        let stats = snap.local_stats();
        let epoch = if snap.num_epochs > 0 {
            let cur = (snap.current_epoch + 1).min(snap.num_epochs);
            if snap.current_epoch_label.is_empty() {
                format!("{cur}/{}", snap.num_epochs)
            } else {
                format!("{} ({cur}/{})", snap.current_epoch_label, snap.num_epochs)
            }
        } else {
            "-".to_string()
        };

        let rate = format_rate(stats.nodes, stats.elapsed_ms);
        let nodes_and_rate = if rate == "-" {
            format_count(stats.nodes)
        } else {
            format!("{} ({rate})", format_count(stats.nodes))
        };

        let lns_summary = if stats.lns_iterations > 0 {
            format!(
                "{} / {}",
                format_count(stats.lns_improvements),
                format_count(stats.lns_iterations)
            )
        } else {
            "-".to_string()
        };

        let max_epoch = if snap.num_epochs > 0 {
            format!(
                "{} / {}",
                (stats.max_epoch_reached + 1).min(snap.num_epochs),
                snap.num_epochs
            )
        } else {
            "-".to_string()
        };

        let constraints_ratio = if stats.original_constraints > 0 {
            format_presolve_ratio(stats.presolved_constraints, stats.original_constraints)
        } else if let Some(ir) = ir_stats {
            format!("{} (IR)", format_count(ir.num_constraints as u64))
        } else {
            "-".to_string()
        };

        WorkerDetailMetrics {
            phase: format_solver_phase(snap.phase),
            epoch,
            current_objective: format_objective(stats.current_objective),
            best_objective: format_objective(stats.best_objective),
            nodes_and_rate,
            backtracks: format_count(stats.backtracks),
            propagations: format_count(stats.propagations),
            rollbacks: format_count(stats.inter_epoch_rollbacks),
            restarts: format_count(stats.restarts),
            solutions_found: format_count(stats.solutions_found),
            lns_summary,
            max_epoch,
            constraints_ratio,
        }
    }
}

/// Formatted exact-solver lifecycle, ILP, and bidirectional cooperation metrics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CbcDisplayMetrics {
    pub phase: ExactPhase,
    pub phase_label: &'static str,
    pub phase_css_class: &'static str,
    pub status_detail: String,
    pub card_bound_short: String,
    pub ilp_dimensions: String,
    pub warm_start: String,
    pub live_injections: String,
    pub cbc_solutions: String,
    pub dual_bound: String,
    pub gap: String,
    pub cbc_best_objective: String,
    pub nodes: String,
}

/// Format [`ExactTelemetry`] (and optional global best primal score for gap computation)
/// into display-ready French strings with strict sentinel filtering.
pub(crate) fn format_cbc_metrics(
    telemetry: Option<&ExactTelemetry>,
    global_best_primal: Option<f64>,
) -> CbcDisplayMetrics {
    let Some(t) = telemetry else {
        let phase = ExactPhase::WaitingWarmStart;
        return CbcDisplayMetrics {
            phase,
            phase_label: format_cbc_phase(phase),
            phase_css_class: cbc_phase_css_class(phase),
            status_detail: String::new(),
            card_bound_short: String::new(),
            ilp_dimensions: "-".to_string(),
            warm_start: "En attente".to_string(),
            live_injections: "0".to_string(),
            cbc_solutions: "0 reçue / 0 retenue".to_string(),
            dual_bound: "-".to_string(),
            gap: "-".to_string(),
            cbc_best_objective: "-".to_string(),
            nodes: "0".to_string(),
        };
    };

    let bound = valid_dual_bound(t.dual_bound);
    let cbc_best = valid_dual_bound(t.exact_best_objective);
    let effective_primal = global_best_primal.filter(|v| v.is_finite()).or(cbc_best);

    let card_bound_short = match bound {
        Some(b) => format!("Borne : {}", format_objective(Some(b))),
        None => String::new(),
    };

    let ilp_dimensions = match (t.ilp_cols, t.ilp_rows) {
        (Some(cols), Some(rows)) => format!(
            "{} var. / {} contr.",
            format_count(cols as u64),
            format_count(rows as u64)
        ),
        _ => "-".to_string(),
    };

    let warm_start = if t.warm_start_sent {
        match valid_dual_bound(t.warm_start_objective) {
            Some(obj) => format!("Oui ({})", format_objective(Some(obj))),
            None => "Oui".to_string(),
        }
    } else if matches!(
        t.phase,
        ExactPhase::WaitingWarmStart | ExactPhase::LoweringIlp
    ) {
        "En attente".to_string()
    } else {
        "Non".to_string()
    };

    let recv_word = if t.exact_incumbents_received > 1 {
        "reçues"
    } else {
        "reçue"
    };
    let acc_word = if t.exact_incumbents_accepted > 1 {
        "retenues"
    } else {
        "retenue"
    };
    let cbc_solutions = format!(
        "{} {recv_word} / {} {acc_word}",
        format_count(t.exact_incumbents_received),
        format_count(t.exact_incumbents_accepted)
    );

    let gap = format_gap(effective_primal, bound).unwrap_or_else(|| "-".to_string());

    CbcDisplayMetrics {
        phase: t.phase,
        phase_label: format_cbc_phase(t.phase),
        phase_css_class: cbc_phase_css_class(t.phase),
        status_detail: t.status_detail.clone().unwrap_or_default(),
        card_bound_short,
        ilp_dimensions,
        warm_start,
        live_injections: format_count(t.live_injections_sent),
        cbc_solutions,
        dual_bound: format_objective(bound),
        gap,
        cbc_best_objective: format_objective(cbc_best),
        nodes: format_count(t.nodes),
    }
}

// ---------------------------------------------------------------------------
// GTK4 dynamic widget helpers
// ---------------------------------------------------------------------------

fn make_sidebar_stat_row(grid: &gtk::Grid, row: i32, caption: &str) -> gtk::Label {
    let key = gtk::Label::new(Some(caption));
    key.add_css_class("caption");
    key.add_css_class("dimmed");
    key.set_halign(gtk::Align::Start);
    key.set_xalign(0.0);
    key.set_hexpand(true);
    key.set_ellipsize(pango::EllipsizeMode::End);

    let val = gtk::Label::new(Some("-"));
    val.add_css_class("caption");
    val.add_css_class("numeric");
    val.set_halign(gtk::Align::End);
    val.set_xalign(1.0);
    val.set_ellipsize(pango::EllipsizeMode::End);

    grid.attach(&key, 0, row, 1, 1);
    grid.attach(&val, 1, row, 1, 1);
    val
}

fn apply_cbc_phase_class(label: &gtk::Label, css_class: &str) {
    for cls in CBC_PHASE_CSS_CLASSES {
        label.remove_css_class(cls);
    }
    label.add_css_class(css_class);
}

/// Permanent first tab card in the bottom visual tab bar representing the main
/// dashboard (`Tableau de bord`), displaying the best-solution minimap alongside
/// an optional convergence sparkline in continuous optimization mode.
pub(crate) struct DashboardCardWidgets {
    pub card_button: gtk::ToggleButton,
    subtitle_label: gtk::Label,
    pub minimap: ColloscopeMinimap,
    chart_frame: gtk::Box,
    pub chart: ConvergenceChart,
}

impl DashboardCardWidgets {
    pub(crate) fn new(on_select: impl Fn(String) + 'static) -> Self {
        let card_button = gtk::ToggleButton::new();
        card_button.add_css_class("card");
        card_button.add_css_class("solver-tab-card");
        card_button.set_size_request(DASHBOARD_CARD_WIDE_WIDTH, -1);
        card_button.set_hexpand(false);
        card_button.set_halign(gtk::Align::Start);
        card_button.set_active(true);
        card_button.set_tooltip_text(Some("Afficher le tableau de bord global"));
        card_button.connect_toggled(move |btn| {
            if btn.is_active() {
                on_select(DASHBOARD_TAB.to_string());
            }
        });

        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        root.set_margin_top(6);
        root.set_margin_bottom(6);
        root.set_margin_start(8);
        root.set_margin_end(8);

        let title_label = gtk::Label::new(Some("Tableau de bord"));
        title_label.add_css_class("caption-heading");
        title_label.set_halign(gtk::Align::Start);

        let subtitle_label = gtk::Label::new(Some("Recherche…"));
        subtitle_label.add_css_class("caption");
        subtitle_label.add_css_class("numeric");
        subtitle_label.add_css_class("dimmed");
        subtitle_label.set_halign(gtk::Align::Start);
        subtitle_label.set_xalign(0.0);
        subtitle_label.set_ellipsize(pango::EllipsizeMode::End);
        subtitle_label.set_max_width_chars(34);

        let previews = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        previews.set_hexpand(true);

        let minimap = ColloscopeMinimap::new_compact();
        minimap.set_size_request(134, 62);

        let minimap_frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        minimap_frame.add_css_class("frame");
        minimap_frame.set_hexpand(true);
        minimap_frame.set_overflow(gtk::Overflow::Hidden);
        minimap_frame.append(&minimap);

        let chart = ConvergenceChart::new_compact();
        chart.set_size_request(134, 62);

        let chart_frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        chart_frame.add_css_class("frame");
        chart_frame.set_hexpand(true);
        chart_frame.set_overflow(gtk::Overflow::Hidden);
        chart_frame.append(&chart);

        previews.append(&minimap_frame);
        previews.append(&chart_frame);

        root.append(&title_label);
        root.append(&subtitle_label);
        root.append(&previews);
        card_button.set_child(Some(&root));

        Self {
            card_button,
            subtitle_label,
            minimap,
            chart_frame,
            chart,
        }
    }

    /// Adapt card width and preview layout depending on whether the convergence chart is active.
    pub(crate) fn set_show_chart(&self, show_chart: bool) {
        self.chart_frame.set_visible(show_chart);
        if show_chart {
            self.card_button
                .set_size_request(DASHBOARD_CARD_WIDE_WIDTH, -1);
            self.minimap.set_size_request(134, 62);
            self.subtitle_label.set_max_width_chars(34);
        } else {
            self.card_button.set_size_request(HEURISTIC_CARD_WIDTH, -1);
            self.minimap.set_size_request(184, 62);
            self.subtitle_label.set_max_width_chars(24);
        }
    }

    pub(crate) fn set_subtitle(&self, text: &str) {
        self.subtitle_label.set_label(text);
    }
}

/// Clickable tab card for one heuristic worker thread in the bottom visual tab bar.
pub(crate) struct HeuristicCardWidgets {
    pub card_button: gtk::ToggleButton,
    leader_label: gtk::Label,
    status_label: gtk::Label,
    pub minimap: ColloscopeMinimap,
}

impl HeuristicCardWidgets {
    pub(crate) fn new(
        worker_id: usize,
        is_leader: bool,
        tab_group: &gtk::ToggleButton,
        on_select: impl Fn(String) + 'static,
    ) -> Self {
        let page_name = format!("worker-{worker_id}");
        let card_button = gtk::ToggleButton::new();
        card_button.set_group(Some(tab_group));
        card_button.add_css_class("card");
        card_button.add_css_class("solver-tab-card");
        card_button.set_size_request(HEURISTIC_CARD_WIDTH, -1);
        card_button.set_hexpand(false);
        card_button.set_halign(gtk::Align::Start);
        card_button.set_tooltip_text(Some(&format!(
            "Ouvrir l'onglet détaillé Heuristique {}",
            worker_id + 1
        )));
        card_button.connect_toggled(move |btn| {
            if btn.is_active() {
                on_select(page_name.clone());
            }
        });

        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        root.set_margin_top(6);
        root.set_margin_bottom(6);
        root.set_margin_start(8);
        root.set_margin_end(8);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let title_label = gtk::Label::new(Some(&format!("Heuristique {}", worker_id + 1)));
        title_label.add_css_class("caption-heading");
        title_label.set_halign(gtk::Align::Start);
        title_label.set_hexpand(true);

        let leader_label = gtk::Label::new(Some("★"));
        leader_label.add_css_class("accent");
        leader_label.add_css_class("caption-heading");
        leader_label.set_tooltip_text(Some("Fil leader (dernier incumbent heuristique)"));
        leader_label.set_visible(is_leader);

        header.append(&title_label);
        header.append(&leader_label);

        let status_label = gtk::Label::new(Some("Initialisation…"));
        status_label.add_css_class("caption");
        status_label.add_css_class("numeric");
        status_label.add_css_class("dimmed");
        status_label.set_halign(gtk::Align::Start);
        status_label.set_xalign(0.0);
        status_label.set_ellipsize(pango::EllipsizeMode::End);
        status_label.set_max_width_chars(24);

        let minimap = ColloscopeMinimap::new_compact();
        minimap.set_size_request(184, 62);

        let minimap_frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        minimap_frame.add_css_class("frame");
        minimap_frame.set_hexpand(true);
        minimap_frame.set_overflow(gtk::Overflow::Hidden);
        minimap_frame.append(&minimap);

        root.append(&header);
        root.append(&status_label);
        root.append(&minimap_frame);
        card_button.set_child(Some(&root));

        Self {
            card_button,
            leader_label,
            status_label,
            minimap,
        }
    }

    pub(crate) fn set_layout(&self, layout: Arc<MinimapLayout>) {
        self.minimap.set_layout(layout);
    }

    pub(crate) fn update(&self, state: &HeuristicWorkerState, layout: Option<&MinimapLayout>) {
        self.leader_label.set_visible(state.is_leader);
        self.status_label.set_label(&state.card_status_line());
        if let (Some(layout), Some(snap)) = (layout, state.latest_snapshot.as_ref()) {
            self.minimap
                .set_frame(MinimapFrame::from_snapshot(layout, snap));
        }
    }
}

/// Dedicated detail tab (`adw::ViewStack` page) for one heuristic worker thread,
/// laid out as a two-column view: large live minimap on the left, technical stats
/// sidebar on the right.
pub(crate) struct HeuristicTabWidgets {
    pub page_root: gtk::Box,
    pub left_header: gtk::Box,
    pub right_header: gtk::Box,
    leader_badge: gtk::Label,
    phase_label: gtk::Label,
    epoch_label: gtk::Label,
    pub minimap: ColloscopeMinimap,
    current_obj_val: gtk::Label,
    best_obj_val: gtk::Label,
    nodes_val: gtk::Label,
    backtracks_val: gtk::Label,
    propagations_val: gtk::Label,
    rollbacks_val: gtk::Label,
    restarts_val: gtk::Label,
    solutions_val: gtk::Label,
    lns_val: gtk::Label,
    max_epoch_val: gtk::Label,
    constraints_val: gtk::Label,
}

impl HeuristicTabWidgets {
    pub(crate) fn new(worker_id: usize, is_leader: bool) -> Self {
        let page_root = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        page_root.set_hexpand(true);
        page_root.set_vexpand(true);
        page_root.set_margin_top(10);
        page_root.set_margin_bottom(10);
        page_root.set_margin_start(12);
        page_root.set_margin_end(12);

        // Left column: worker header + large live minimap.
        let left_col = gtk::Box::new(gtk::Orientation::Vertical, 8);
        left_col.set_hexpand(true);
        left_col.set_vexpand(true);

        let left_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        left_header.set_valign(gtk::Align::Center);

        let title = gtk::Label::new(Some(&format!("Heuristique {}", worker_id + 1)));
        title.add_css_class("heading");
        title.set_halign(gtk::Align::Start);

        let leader_badge = gtk::Label::new(Some("★ Leader"));
        leader_badge.add_css_class("accent");
        leader_badge.add_css_class("caption-heading");
        leader_badge.set_visible(is_leader);

        let phase_label = gtk::Label::new(Some("Initialisation…"));
        phase_label.add_css_class("caption-heading");
        phase_label.add_css_class("dimmed");

        let epoch_label = gtk::Label::new(Some("-"));
        epoch_label.add_css_class("caption");
        epoch_label.add_css_class("numeric");
        epoch_label.add_css_class("dimmed");
        epoch_label.set_halign(gtk::Align::End);
        epoch_label.set_hexpand(true);
        epoch_label.set_ellipsize(pango::EllipsizeMode::End);

        left_header.append(&title);
        left_header.append(&leader_badge);
        left_header.append(&phase_label);
        left_header.append(&epoch_label);

        let minimap = ColloscopeMinimap::new();
        let minimap_card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        minimap_card.add_css_class("card");
        minimap_card.set_overflow(gtk::Overflow::Hidden);
        minimap_card.set_hexpand(true);
        minimap_card.set_vexpand(true);
        minimap_card.append(&minimap);

        left_col.append(&left_header);
        left_col.append(&minimap_card);

        // Right column: fixed-width technical statistics sidebar.
        let right_col = gtk::Box::new(gtk::Orientation::Vertical, 8);
        right_col.set_hexpand(false);
        right_col.set_vexpand(true);
        right_col.set_size_request(DETAIL_SIDEBAR_WIDTH, -1);

        let right_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        right_header.set_valign(gtk::Align::Center);
        let stats_title = gtk::Label::new(Some("Statistiques"));
        stats_title.add_css_class("heading");
        stats_title.set_halign(gtk::Align::Start);
        stats_title.set_hexpand(true);
        right_header.append(&stats_title);

        let stats_card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        stats_card.add_css_class("card");
        stats_card.set_hexpand(true);
        stats_card.set_vexpand(true);

        let grid = gtk::Grid::new();
        grid.set_column_spacing(12);
        grid.set_row_spacing(8);
        grid.set_hexpand(true);
        grid.set_valign(gtk::Align::Start);

        let current_obj_val = make_sidebar_stat_row(&grid, 0, "Score courant");
        let best_obj_val = make_sidebar_stat_row(&grid, 1, "Meilleur local");
        let nodes_val = make_sidebar_stat_row(&grid, 2, "Nœuds");
        let backtracks_val = make_sidebar_stat_row(&grid, 3, "Backtracks");
        let propagations_val = make_sidebar_stat_row(&grid, 4, "Propagations");
        let rollbacks_val = make_sidebar_stat_row(&grid, 5, "Rollbacks inter-époques");
        let restarts_val = make_sidebar_stat_row(&grid, 6, "Redémarrages");
        let solutions_val = make_sidebar_stat_row(&grid, 7, "Solutions locales");
        let lns_val = make_sidebar_stat_row(&grid, 8, "LNS (amél. / itér.)");
        let max_epoch_val = make_sidebar_stat_row(&grid, 9, "Époque maximale");
        let constraints_val = make_sidebar_stat_row(&grid, 10, "Contraintes (présolve)");

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_hexpand(true);
        scroller.set_vexpand(true);
        scroller.set_margin_top(10);
        scroller.set_margin_bottom(10);
        scroller.set_margin_start(12);
        scroller.set_margin_end(12);
        scroller.set_child(Some(&grid));
        stats_card.append(&scroller);

        right_col.append(&right_header);
        right_col.append(&stats_card);

        page_root.append(&left_col);
        page_root.append(&right_col);

        Self {
            page_root,
            left_header,
            right_header,
            leader_badge,
            phase_label,
            epoch_label,
            minimap,
            current_obj_val,
            best_obj_val,
            nodes_val,
            backtracks_val,
            propagations_val,
            rollbacks_val,
            restarts_val,
            solutions_val,
            lns_val,
            max_epoch_val,
            constraints_val,
        }
    }

    pub(crate) fn set_layout(&self, layout: Arc<MinimapLayout>) {
        self.minimap.set_layout(layout);
    }

    pub(crate) fn update(
        &self,
        state: &HeuristicWorkerState,
        layout: Option<&MinimapLayout>,
        ir_stats: Option<IrStats>,
    ) {
        self.leader_badge.set_visible(state.is_leader);
        let m = state.detail_metrics(ir_stats);
        self.phase_label.set_label(m.phase);
        self.epoch_label.set_label(&m.epoch);
        self.current_obj_val.set_label(&m.current_objective);
        self.best_obj_val.set_label(&m.best_objective);
        self.nodes_val.set_label(&m.nodes_and_rate);
        self.backtracks_val.set_label(&m.backtracks);
        self.propagations_val.set_label(&m.propagations);
        self.rollbacks_val.set_label(&m.rollbacks);
        self.restarts_val.set_label(&m.restarts);
        self.solutions_val.set_label(&m.solutions_found);
        self.lns_val.set_label(&m.lns_summary);
        self.max_epoch_val.set_label(&m.max_epoch);
        self.constraints_val.set_label(&m.constraints_ratio);

        if let (Some(layout), Some(snap)) = (layout, state.latest_snapshot.as_ref()) {
            self.minimap
                .set_frame(MinimapFrame::from_snapshot(layout, snap));
        }
    }
}

/// Combined card + detail tab GTK4 widget bundle for one heuristic worker.
pub(crate) struct HeuristicWorkerUi {
    pub page_name: String,
    pub card: HeuristicCardWidgets,
    pub tab: HeuristicTabWidgets,
}

impl HeuristicWorkerUi {
    pub(crate) fn new(
        worker_id: usize,
        is_leader: bool,
        tab_group: &gtk::ToggleButton,
        on_select: impl Fn(String) + 'static,
    ) -> Self {
        Self {
            page_name: format!("worker-{worker_id}"),
            card: HeuristicCardWidgets::new(worker_id, is_leader, tab_group, on_select),
            tab: HeuristicTabWidgets::new(worker_id, is_leader),
        }
    }

    pub(crate) fn set_layout(&self, layout: Arc<MinimapLayout>) {
        self.card.set_layout(Arc::clone(&layout));
        self.tab.set_layout(layout);
    }

    pub(crate) fn update_card(&self, state: &HeuristicWorkerState, layout: Option<&MinimapLayout>) {
        self.card.update(state, layout);
    }

    pub(crate) fn update_tab(
        &self,
        state: &HeuristicWorkerState,
        layout: Option<&MinimapLayout>,
        ir_stats: Option<IrStats>,
    ) {
        self.tab.update(state, layout, ir_stats);
    }
}

/// Clickable tab card for the exact ILP solver (live phase, dual bound, 4-line console preview).
pub(crate) struct CbcCardWidgets {
    pub card_button: gtk::ToggleButton,
    phase_label: gtk::Label,
    bound_label: gtk::Label,
    preview_lines: [gtk::Label; 4],
}

impl CbcCardWidgets {
    pub(crate) fn new(
        backend: ExactBackend,
        exact_threads: usize,
        tab_group: &gtk::ToggleButton,
        on_select: impl Fn(String) + 'static,
    ) -> Self {
        let labels = ExactUiLabels::for_backend(backend);

        let card_button = gtk::ToggleButton::new();
        card_button.set_group(Some(tab_group));
        card_button.add_css_class("card");
        card_button.add_css_class("solver-tab-card");
        card_button.set_size_request(EXACT_CARD_WIDTH, -1);
        card_button.set_hexpand(false);
        card_button.set_halign(gtk::Align::Start);
        card_button.set_tooltip_text(Some(labels.card_tooltip));
        card_button.connect_toggled(move |btn| {
            if btn.is_active() {
                on_select(EXACT_TAB.to_string());
            }
        });

        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        root.set_margin_top(6);
        root.set_margin_bottom(6);
        root.set_margin_start(10);
        root.set_margin_end(10);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let card_title = ExactUiLabels::format_card_title(backend, exact_threads);
        let title_label = gtk::Label::new(Some(&card_title));
        title_label.add_css_class("caption-heading");
        title_label.set_halign(gtk::Align::Start);

        let phase_label = gtk::Label::new(Some(format_cbc_phase(ExactPhase::WaitingWarmStart)));
        phase_label.add_css_class("caption-heading");
        phase_label.add_css_class(cbc_phase_css_class(ExactPhase::WaitingWarmStart));
        phase_label.set_halign(gtk::Align::Start);

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        let bound_label = gtk::Label::new(Some(""));
        bound_label.add_css_class("caption");
        bound_label.add_css_class("numeric");
        bound_label.add_css_class("dimmed");
        bound_label.set_ellipsize(pango::EllipsizeMode::End);
        bound_label.set_halign(gtk::Align::End);

        header.append(&title_label);
        header.append(&phase_label);
        header.append(&spacer);
        header.append(&bound_label);

        let preview_box = gtk::Box::new(gtk::Orientation::Vertical, 1);
        preview_box.set_hexpand(true);
        preview_box.set_vexpand(true);

        let preview_lines: [gtk::Label; 4] = std::array::from_fn(|idx| {
            let initial = if idx == 0 {
                "En attente d'une première solution heuristique…"
            } else {
                ""
            };
            let label = gtk::Label::new(Some(initial));
            label.add_css_class("monospace");
            label.add_css_class("caption");
            label.add_css_class("dimmed");
            label.set_single_line_mode(true);
            label.set_ellipsize(pango::EllipsizeMode::End);
            label.set_max_width_chars(EXACT_PREVIEW_MAX_WIDTH_CHARS);
            label.set_halign(gtk::Align::Fill);
            label.set_hexpand(true);
            label.set_xalign(0.0);
            preview_box.append(&label);
            label
        });

        root.append(&header);
        root.append(&preview_box);
        card_button.set_child(Some(&root));

        Self {
            card_button,
            phase_label,
            bound_label,
            preview_lines,
        }
    }

    pub(crate) fn update(&self, metrics: &CbcDisplayMetrics, preview_text: &str) {
        self.phase_label.set_label(metrics.phase_label);
        apply_cbc_phase_class(&self.phase_label, metrics.phase_css_class);
        self.bound_label.set_label(&metrics.card_bound_short);
        self.bound_label
            .set_visible(!metrics.card_bound_short.is_empty());
        self.update_preview(preview_text);
    }

    pub(crate) fn update_preview(&self, preview_text: &str) {
        let mut lines = preview_text.lines();
        for label in &self.preview_lines {
            label.set_label(lines.next().unwrap_or(""));
        }
    }
}

/// Dedicated exact-solver detail tab laid out as a two-column view:
/// permanently visible live console on the left, ILP & cooperation metrics sidebar on the right.
pub(crate) struct CbcTabWidgets {
    pub page_root: gtk::Box,
    pub left_header: gtk::Box,
    pub right_header: gtk::Box,
    phase_label: gtk::Label,
    status_detail_label: gtk::Label,
    ilp_dims_val: gtk::Label,
    warm_start_val: gtk::Label,
    live_injections_val: gtk::Label,
    cbc_solutions_val: gtk::Label,
    dual_bound_val: gtk::Label,
    gap_val: gtk::Label,
    cbc_best_val: gtk::Label,
    nodes_val: gtk::Label,
    pub console: CbcConsoleView,
}

impl CbcTabWidgets {
    pub(crate) fn new(backend: ExactBackend, exact_threads: usize) -> Self {
        let labels = ExactUiLabels::for_backend(backend);

        let page_root = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        page_root.set_hexpand(true);
        page_root.set_vexpand(true);
        page_root.set_margin_top(10);
        page_root.set_margin_bottom(10);
        page_root.set_margin_start(12);
        page_root.set_margin_end(12);

        // Left column: solver title/phase header + full-height scrollable live console.
        let left_col = gtk::Box::new(gtk::Orientation::Vertical, 8);
        left_col.set_hexpand(true);
        left_col.set_vexpand(true);

        let left_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        left_header.set_valign(gtk::Align::Center);

        let detail_header = ExactUiLabels::format_detail_header(backend, exact_threads);
        let title = gtk::Label::new(Some(&detail_header));
        title.add_css_class("heading");
        title.set_halign(gtk::Align::Start);

        let phase_label = gtk::Label::new(Some(format_cbc_phase(ExactPhase::WaitingWarmStart)));
        phase_label.add_css_class("caption-heading");
        phase_label.add_css_class(cbc_phase_css_class(ExactPhase::WaitingWarmStart));

        let status_detail_label = gtk::Label::new(None);
        status_detail_label.add_css_class("caption");
        status_detail_label.add_css_class("dimmed");
        status_detail_label.set_halign(gtk::Align::Start);
        status_detail_label.set_xalign(0.0);
        status_detail_label.set_hexpand(true);
        status_detail_label.set_ellipsize(pango::EllipsizeMode::End);
        status_detail_label.set_visible(false);

        left_header.append(&title);
        left_header.append(&phase_label);
        left_header.append(&status_detail_label);

        let console = CbcConsoleView::new();

        left_col.append(&left_header);
        left_col.append(console.widget());

        // Right column: fixed-width ILP & cooperation metrics sidebar.
        let right_col = gtk::Box::new(gtk::Orientation::Vertical, 8);
        right_col.set_hexpand(false);
        right_col.set_vexpand(true);
        right_col.set_size_request(DETAIL_SIDEBAR_WIDTH, -1);

        let right_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        right_header.set_valign(gtk::Align::Center);
        let metrics_title = gtk::Label::new(Some("Métriques ILP"));
        metrics_title.add_css_class("heading");
        metrics_title.set_halign(gtk::Align::Start);
        metrics_title.set_hexpand(true);
        right_header.append(&metrics_title);

        let kpi_card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        kpi_card.add_css_class("card");
        kpi_card.set_hexpand(true);
        kpi_card.set_vexpand(true);

        let grid = gtk::Grid::new();
        grid.set_column_spacing(12);
        grid.set_row_spacing(8);
        grid.set_hexpand(true);
        grid.set_valign(gtk::Align::Start);

        let ilp_dims_val = make_sidebar_stat_row(&grid, 0, "Dimensions ILP");
        let warm_start_val = make_sidebar_stat_row(&grid, 1, "Warm-start initial");
        let live_injections_val = make_sidebar_stat_row(&grid, 2, "Injections à chaud");
        let cbc_solutions_val = make_sidebar_stat_row(&grid, 3, labels.solutions_caption);
        let dual_bound_val = make_sidebar_stat_row(&grid, 4, "Borne duale");
        let gap_val = make_sidebar_stat_row(&grid, 5, "Écart d'optimalité");
        let cbc_best_val = make_sidebar_stat_row(&grid, 6, labels.best_primal_caption);
        let nodes_val = make_sidebar_stat_row(&grid, 7, "Nœuds Branch & Bound");

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_hexpand(true);
        scroller.set_vexpand(true);
        scroller.set_margin_top(10);
        scroller.set_margin_bottom(10);
        scroller.set_margin_start(12);
        scroller.set_margin_end(12);
        scroller.set_child(Some(&grid));
        kpi_card.append(&scroller);

        right_col.append(&right_header);
        right_col.append(&kpi_card);

        page_root.append(&left_col);
        page_root.append(&right_col);

        Self {
            page_root,
            left_header,
            right_header,
            phase_label,
            status_detail_label,
            ilp_dims_val,
            warm_start_val,
            live_injections_val,
            cbc_solutions_val,
            dual_bound_val,
            gap_val,
            cbc_best_val,
            nodes_val,
            console,
        }
    }

    pub(crate) fn update_metrics(&self, metrics: &CbcDisplayMetrics) {
        self.phase_label.set_label(metrics.phase_label);
        apply_cbc_phase_class(&self.phase_label, metrics.phase_css_class);
        self.status_detail_label.set_label(&metrics.status_detail);
        self.status_detail_label
            .set_visible(!metrics.status_detail.is_empty());
        self.ilp_dims_val.set_label(&metrics.ilp_dimensions);
        self.warm_start_val.set_label(&metrics.warm_start);
        self.live_injections_val.set_label(&metrics.live_injections);
        self.cbc_solutions_val.set_label(&metrics.cbc_solutions);
        self.dual_bound_val.set_label(&metrics.dual_bound);
        self.gap_val.set_label(&metrics.gap);
        self.cbc_best_val.set_label(&metrics.cbc_best_objective);
        self.nodes_val.set_label(&metrics.nodes);
    }
}

/// Combined card + detail tab GTK4 widget bundle for the exact ILP solver.
pub(crate) struct CbcWorkerUi {
    pub card: CbcCardWidgets,
    pub tab: CbcTabWidgets,
}

impl CbcWorkerUi {
    pub(crate) fn new(
        backend: ExactBackend,
        exact_threads: usize,
        tab_group: &gtk::ToggleButton,
        on_select: impl Fn(String) + 'static,
    ) -> Self {
        Self {
            card: CbcCardWidgets::new(backend, exact_threads, tab_group, on_select),
            tab: CbcTabWidgets::new(backend, exact_threads),
        }
    }
}

// ---------------------------------------------------------------------------
// Headless unit tests (zero GTK display / main-loop requirement)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use collomatique_ir_solver::SolverStats;

    #[test]
    fn formatting_helpers_handle_french_grouping_rates_objectives_and_gaps() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1\u{202f}000");
        assert_eq!(format_count(18_420), "18\u{202f}420");
        assert_eq!(format_count(1_234_567), "1\u{202f}234\u{202f}567");

        assert_eq!(format_rate(0, 1_000), "-");
        assert_eq!(format_rate(100, 0), "-");
        assert_eq!(format_rate(500, 1_000), "500 /s");
        assert_eq!(format_rate(46_200, 1_000), "46,2 k/s");
        assert_eq!(format_rate(2_500_000, 1_000), "2,5 M/s");

        assert_eq!(format_objective(None), "-");
        assert_eq!(format_objective(Some(f64::NAN)), "-");
        assert_eq!(format_objective(Some(f64::INFINITY)), "-");
        assert_eq!(format_objective(Some(-0.0)), "0,0");
        assert_eq!(format_objective(Some(0.0)), "0,0");
        assert_eq!(format_objective(Some(14_200.0)), "14\u{202f}200,0");
        assert_eq!(format_objective(Some(-12.34)), "-12,3");

        assert_eq!(format_presolve_ratio(0, 0), "-");
        assert_eq!(
            format_presolve_ratio(6_840, 27_274),
            "6\u{202f}840 / 27\u{202f}274 (25 %)"
        );

        assert_eq!(
            format_gap(Some(100.0), Some(85.0)),
            Some("15,0 %".to_string())
        );
        assert_eq!(
            format_gap(Some(100.0), Some(100.0001)),
            Some("0,0 %".to_string())
        );
        assert_eq!(format_gap(Some(0.0), Some(0.0)), Some("0,0 %".to_string()));
        assert_eq!(format_gap(Some(0.0), Some(-4.5)), Some("4,5".to_string()));
        assert_eq!(format_gap(Some(100.0), Some(1e50)), None);
        assert_eq!(format_gap(None, Some(85.0)), None);
    }

    #[test]
    fn sentinel_filtering_rejects_extreme_and_non_finite_values() {
        assert_eq!(valid_dual_bound(Some(0.0)), Some(0.0));
        assert_eq!(valid_dual_bound(Some(-1234.5)), Some(-1234.5));
        assert_eq!(valid_dual_bound(Some(1e29)), Some(1e29));
        for bad in [
            None,
            Some(1e30),
            Some(-1e30),
            Some(1e50),
            Some(-1e50),
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(f64::NEG_INFINITY),
        ] {
            assert_eq!(valid_dual_bound(bad), None);
        }
    }

    #[test]
    fn heuristic_worker_state_formats_initial_constructive_and_lns_with_local_stats() {
        let mut state = HeuristicWorkerState::new(1, false);
        assert_eq!(state.title(), "Heuristique 2");
        assert_eq!(state.page_name(), "worker-1");
        assert_eq!(state.card_status_line(), "Initialisation…");

        let ir_stats = IrStats {
            num_base_vars: 100,
            num_extras: 20,
            num_constraints: 350,
            num_objectives: 40,
            arena_lin_terms: 400,
            arena_bool_lits: 100,
            arena_bool_pairs: 50,
            arena_lin_exprs: 80,
        };
        let initial_metrics = state.detail_metrics(Some(ir_stats));
        assert_eq!(initial_metrics.phase, "Initialisation…");
        assert_eq!(initial_metrics.constraints_ratio, "350 (IR)");

        // Constructive snapshot with distinct aggregated vs local worker stats.
        let agg = SolverStats {
            nodes: 90_000,
            backtracks: 12_000,
            elapsed_ms: 2_000,
            ..Default::default()
        };
        let local = SolverStats {
            nodes: 25_000,
            backtracks: 3_100,
            propagations: 140_500,
            restarts: 4,
            inter_epoch_rollbacks: 9,
            solutions_found: 2,
            elapsed_ms: 2_000,
            current_objective: Some(1_250.0),
            best_objective: Some(980.5),
            max_epoch_reached: 11,
            presolved_constraints: 1_200,
            original_constraints: 4_800,
            lns_iterations: 0,
            lns_improvements: 0,
            ..Default::default()
        };
        state.latest_snapshot = Some(VisualSnapshot {
            base_states: Vec::new(),
            current_epoch: 7,
            num_epochs: 30,
            current_visual_week: Some(7),
            current_epoch_label: "Semaine 8".to_string(),
            conflict_vars: Vec::new(),
            phase: SolverPhase::Constructive,
            stats: agg,
            worker_id: Some(1),
            worker_stats: Some(local),
        });
        assert_eq!(state.card_status_line(), "Constr. · S8/30");
        let m = state.detail_metrics(Some(ir_stats));
        assert_eq!(m.phase, "Construction");
        assert_eq!(m.epoch, "Semaine 8 (8/30)");
        assert_eq!(m.current_objective, "1\u{202f}250,0");
        assert_eq!(m.best_objective, "980,5");
        // Must use local stats (25 000 nodes), NOT aggregated stats (90 000 nodes).
        assert_eq!(m.nodes_and_rate, "25\u{202f}000 (12,5 k/s)");
        assert_eq!(m.backtracks, "3\u{202f}100");
        assert_eq!(m.propagations, "140\u{202f}500");
        assert_eq!(m.rollbacks, "9");
        assert_eq!(m.restarts, "4");
        assert_eq!(m.solutions_found, "2");
        assert_eq!(m.lns_summary, "-");
        assert_eq!(m.max_epoch, "12 / 30");
        assert_eq!(m.constraints_ratio, "1\u{202f}200 / 4\u{202f}800 (25 %)");

        // Transition to LNS phase with LNS counters.
        if let Some(snap) = state.latest_snapshot.as_mut() {
            snap.phase = SolverPhase::Lns;
            snap.current_epoch = 13;
            if let Some(ws) = snap.worker_stats.as_mut() {
                ws.lns_iterations = 1_450;
                ws.lns_improvements = 17;
            }
        }
        state.is_leader = true;
        assert_eq!(state.card_status_line(), "LNS · S14/30");
        let lns_m = state.detail_metrics(None);
        assert_eq!(lns_m.phase, "Amélioration locale (LNS)");
        assert_eq!(lns_m.lns_summary, "17 / 1\u{202f}450");
        assert!(
            state
                .detail_header_line()
                .contains("Amélioration locale (LNS)")
        );
    }

    #[test]
    fn cbc_phase_labels_css_classes_and_metrics_cover_all_seven_variants() {
        let all_phases = [
            (ExactPhase::WaitingWarmStart, "Attente warm-start", "dimmed"),
            (ExactPhase::LoweringIlp, "Traduction ILP", "dimmed"),
            (ExactPhase::Starting, "Démarrage", "dimmed"),
            (ExactPhase::Running, "En cours", "accent"),
            (ExactPhase::Done, "Terminé", "success"),
            (ExactPhase::Skipped, "Ignoré", "warning"),
            (ExactPhase::Failed, "Erreur", "error"),
        ];
        for (phase, expected_label, expected_css) in all_phases {
            assert_eq!(format_cbc_phase(phase), expected_label);
            assert_eq!(cbc_phase_css_class(phase), expected_css);
            let tel = ExactTelemetry {
                phase,
                ..Default::default()
            };
            let m = format_cbc_metrics(Some(&tel), None);
            assert_eq!(m.phase, phase);
            assert_eq!(m.phase_label, expected_label);
            assert_eq!(m.phase_css_class, expected_css);
        }

        // Full populated telemetry with valid bounds vs sentinels.
        let tel = ExactTelemetry {
            phase: ExactPhase::Running,
            ilp_cols: Some(2_450),
            ilp_rows: Some(6_120),
            warm_start_sent: true,
            warm_start_objective: Some(4_120.0),
            live_injections_sent: 4,
            exact_incumbents_received: 5,
            exact_incumbents_accepted: 2,
            dual_bound: Some(3_620.0),
            exact_best_objective: Some(3_810.0),
            nodes: 1_280,
            elapsed_ms: 8_400,
            status_detail: Some("Branch-and-cut".to_string()),
            ..Default::default()
        };
        let m = format_cbc_metrics(Some(&tel), Some(3_790.0));
        assert_eq!(m.ilp_dimensions, "2\u{202f}450 var. / 6\u{202f}120 contr.");
        assert_eq!(m.warm_start, "Oui (4\u{202f}120,0)");
        assert_eq!(m.live_injections, "4");
        assert_eq!(m.cbc_solutions, "5 reçues / 2 retenues");
        assert_eq!(m.dual_bound, "3\u{202f}620,0");
        assert_eq!(m.card_bound_short, "Borne : 3\u{202f}620,0");
        assert_eq!(m.gap, "4,5 %");
        assert_eq!(m.cbc_best_objective, "3\u{202f}810,0");
        assert_eq!(m.nodes, "1\u{202f}280");
        assert_eq!(m.status_detail, "Branch-and-cut");

        // Sentinel values must never leak into formatted strings.
        let sentinel_tel = ExactTelemetry {
            phase: ExactPhase::Running,
            warm_start_sent: false,
            warm_start_objective: Some(1e50),
            dual_bound: Some(-1e50),
            exact_best_objective: Some(1e50),
            ..Default::default()
        };
        let ms = format_cbc_metrics(Some(&sentinel_tel), Some(100.0));
        assert_eq!(ms.warm_start, "Non");
        assert_eq!(ms.dual_bound, "-");
        assert_eq!(ms.card_bound_short, "");
        assert_eq!(ms.gap, "-");
        assert_eq!(ms.cbc_best_objective, "-");
    }

    #[test]
    fn exact_ui_labels_reflect_coincbc_and_highs_without_leaks() {
        let cbc = ExactUiLabels::for_backend(ExactBackend::CoinCbc);
        assert_eq!(cbc.tab_title, "CoinCBC");
        assert_eq!(cbc.card_title, "CoinCBC");
        assert_eq!(
            cbc.detail_header_title,
            "Solveur exact CoinCBC (sous-processus)"
        );
        for field in [
            cbc.tab_title,
            cbc.card_title,
            cbc.card_tooltip,
            cbc.detail_header_title,
            cbc.solutions_caption,
            cbc.best_primal_caption,
            cbc.console_caption,
        ] {
            assert!(
                field.contains("CoinCBC"),
                "CoinCBC label must mention CoinCBC: {field}"
            );
            assert!(
                !field.contains("HiGHS"),
                "CoinCBC label must not leak HiGHS: {field}"
            );
            assert!(
                !field.contains("intégré"),
                "CoinCBC label must not claim in-process: {field}"
            );
        }

        let highs = ExactUiLabels::for_backend(ExactBackend::Highs);
        assert_eq!(highs.tab_title, "HiGHS");
        assert_eq!(highs.card_title, "HiGHS");
        assert_eq!(highs.detail_header_title, "Solveur exact HiGHS (intégré)");
        for field in [
            highs.tab_title,
            highs.card_title,
            highs.card_tooltip,
            highs.detail_header_title,
            highs.solutions_caption,
            highs.best_primal_caption,
            highs.console_caption,
        ] {
            assert!(
                field.contains("HiGHS"),
                "HiGHS label must mention HiGHS: {field}"
            );
            assert!(
                !field.contains("CoinCBC") && !field.contains("CBC"),
                "HiGHS label must not leak CoinCBC/CBC: {field}"
            );
            assert!(
                !field.contains("sous-processus"),
                "HiGHS label must not mention subprocess: {field}"
            );
        }
    }

    #[test]
    fn exact_ui_thread_aware_titles_format_single_and_multicore() {
        for threads in [0usize, 1] {
            let highs_header = ExactUiLabels::format_detail_header(ExactBackend::Highs, threads);
            assert_eq!(highs_header, "Solveur exact HiGHS (intégré)");
            assert!(!highs_header.contains("CoinCBC"));
            assert!(!highs_header.contains("sous-processus"));

            let highs_card = ExactUiLabels::format_card_title(ExactBackend::Highs, threads);
            assert_eq!(highs_card, "HiGHS");
            assert!(!highs_card.contains("CoinCBC"));

            let cbc_header = ExactUiLabels::format_detail_header(ExactBackend::CoinCbc, threads);
            assert_eq!(cbc_header, "Solveur exact CoinCBC (sous-processus)");
            assert!(!cbc_header.contains("HiGHS"));
            assert!(!cbc_header.contains("intégré"));

            let cbc_card = ExactUiLabels::format_card_title(ExactBackend::CoinCbc, threads);
            assert_eq!(cbc_card, "CoinCBC");
            assert!(!cbc_card.contains("HiGHS"));
        }

        for threads in [2usize, 4] {
            let highs_header = ExactUiLabels::format_detail_header(ExactBackend::Highs, threads);
            assert_eq!(
                highs_header,
                format!("Solveur exact HiGHS (intégré · {threads} fils)")
            );
            assert!(!highs_header.contains("CoinCBC"));
            assert!(!highs_header.contains("sous-processus"));

            let highs_card = ExactUiLabels::format_card_title(ExactBackend::Highs, threads);
            assert_eq!(highs_card, format!("HiGHS ({threads} fils)"));
            assert!(!highs_card.contains("CoinCBC"));

            let cbc_header = ExactUiLabels::format_detail_header(ExactBackend::CoinCbc, threads);
            assert_eq!(
                cbc_header,
                format!("Solveur exact CoinCBC (sous-processus · {threads} fils)")
            );
            assert!(!cbc_header.contains("HiGHS"));
            assert!(!cbc_header.contains("intégré"));

            let cbc_card = ExactUiLabels::format_card_title(ExactBackend::CoinCbc, threads);
            assert_eq!(cbc_card, format!("CoinCBC ({threads} fils)"));
            assert!(!cbc_card.contains("HiGHS"));
        }
    }

    #[test]
    fn cbc_card_preview_shows_fallback_then_last_four_truncated_lines() {
        let mut ring = ConsoleRingBuffer::default();
        assert_eq!(
            format_cbc_card_preview(&ring, None, 4),
            "En attente de démarrage…"
        );

        // Backend-specific fallbacks for every phase without status_detail.
        let cbc_cases = [
            (
                ExactPhase::WaitingWarmStart,
                "En attente d'une première solution heuristique…",
            ),
            (
                ExactPhase::LoweringIlp,
                "Construction du programme linéaire (ILP)…",
            ),
            (ExactPhase::Starting, "Lancement du sous-processus CoinCBC…"),
            (ExactPhase::Running, "Résolution CoinCBC en cours…"),
            (ExactPhase::Done, "Résolution CoinCBC terminée."),
            (ExactPhase::Skipped, "CoinCBC ignoré pour cette résolution."),
            (ExactPhase::Failed, "Échec du sous-processus CoinCBC."),
        ];
        for (phase, expected) in cbc_cases {
            let tel = ExactTelemetry {
                backend: ExactBackend::CoinCbc,
                phase,
                ..Default::default()
            };
            let text = format_cbc_card_preview(&ring, Some(&tel), 4);
            assert_eq!(text, expected, "CoinCbc fallback for {phase:?}");
            assert!(!text.contains("HiGHS"), "CoinCbc preview leaked HiGHS");
        }

        let highs_cases = [
            (
                ExactPhase::WaitingWarmStart,
                "En attente d'une première solution heuristique…",
            ),
            (
                ExactPhase::LoweringIlp,
                "Construction du programme linéaire (ILP)…",
            ),
            (ExactPhase::Starting, "Initialisation du solveur HiGHS…"),
            (ExactPhase::Running, "Résolution HiGHS en cours…"),
            (ExactPhase::Done, "Résolution HiGHS terminée."),
            (ExactPhase::Skipped, "HiGHS ignoré pour cette résolution."),
            (ExactPhase::Failed, "Échec du solveur HiGHS."),
        ];
        for (phase, expected) in highs_cases {
            let tel = ExactTelemetry {
                backend: ExactBackend::Highs,
                phase,
                ..Default::default()
            };
            let text = format_cbc_card_preview(&ring, Some(&tel), 4);
            assert_eq!(text, expected, "Highs fallback for {phase:?}");
            assert!(
                !text.contains("CoinCBC") && !text.contains("sous-processus"),
                "HiGHS preview leaked CoinCBC/subprocess: {text}"
            );
        }

        let skipped = ExactTelemetry {
            backend: ExactBackend::Highs,
            phase: ExactPhase::Skipped,
            status_detail: Some("Première solution déjà trouvée".to_string()),
            ..Default::default()
        };
        assert_eq!(
            format_cbc_card_preview(&ring, Some(&skipped), 4),
            "Première solution déjà trouvée"
        );

        let failed = ExactTelemetry {
            backend: ExactBackend::CoinCbc,
            phase: ExactPhase::Failed,
            status_detail: Some("Processus CoinCBC interrompu".to_string()),
            ..Default::default()
        };
        assert_eq!(
            format_cbc_card_preview(&ring, Some(&failed), 4),
            "Processus CoinCBC interrompu"
        );

        let long_line = "Cbc0010I After 1000 nodes, 420 on tree, 3790 best solution, best possible 3620 (4.50 seconds)";
        ring.push_batch([
            "line-1".to_string(),
            "line-2".to_string(),
            "line-3".to_string(),
            "line-4".to_string(),
            long_line.to_string(),
        ]);
        let preview = format_cbc_card_preview(&ring, Some(&skipped), 4);
        let preview_lines: Vec<&str> = preview.lines().collect();
        assert_eq!(preview_lines.len(), 4);
        assert_eq!(preview_lines[0], "line-2");
        assert_eq!(preview_lines[1], "line-3");
        assert_eq!(preview_lines[2], "line-4");
        assert!(preview_lines[3].ends_with('…'));
        assert_eq!(preview_lines[3].chars().count(), CBC_PREVIEW_MAX_CHARS);
    }

    #[test]
    fn dashboard_card_subtitle_formats_all_lifecycle_states() {
        assert_eq!(
            format_dashboard_card_subtitle(None, None, None),
            "Recherche…"
        );
        assert_eq!(
            format_dashboard_card_subtitle(None, None, Some(SolveStatus::Infeasible)),
            "Infaisable"
        );
        assert_eq!(
            format_dashboard_card_subtitle(None, None, Some(SolveStatus::Stopped)),
            "Aucune solution"
        );
        assert_eq!(
            format_dashboard_card_subtitle(Some(1_420.0), None, None),
            "1\u{202f}420,0"
        );
        assert_eq!(
            format_dashboard_card_subtitle(Some(100.0), Some(85.0), None),
            "100,0 · 15,0 %"
        );
        assert_eq!(
            format_dashboard_card_subtitle(Some(42.0), Some(42.0), Some(SolveStatus::Optimal)),
            "Optimal · 42,0"
        );
    }
}
