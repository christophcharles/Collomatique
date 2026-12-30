//! Pure formatting helpers and GTK4 `"Solutions retenues (N)"` card widget for
//! inspecting the multi-criteria Pareto archive in the IR solver dashboard (Plan 8).

use std::cell::Cell;
use std::rc::Rc;

use collomatique_constraints_colloscopes::{
    ColloscopeParetoAxis, ParetoRole, ParetoSolution, format_pareto_axis_highlights,
};
use gtk::pango;
use gtk::prelude::{BoxExt, ListBoxRowExt, WidgetExt};
use relm4::gtk;

use super::candidates::{CandidateSolution, CandidateStore};
use super::worker_views::format_objective;

/// Numerical tolerance below which signed objective differences are omitted.
const DELTA_EPS: f64 = 1e-9;

/// Format the compact card header title (e.g. `"Solutions retenues (5)"`).
pub fn format_pareto_card_title(curated_len: usize) -> String {
    format!("Solutions retenues ({curated_len})")
}

/// Format the optional right-aligned front-size caption when intermediate compromises are
/// displayed and the solver's internal non-dominated front holds more solutions than the curated list.
pub fn format_pareto_front_caption(
    curated_len: usize,
    front_size: usize,
    has_compromises: bool,
) -> Option<String> {
    if has_compromises && front_size > curated_len {
        Some(format!("{front_size} non-dominées"))
    } else {
        None
    }
}

/// Format a signed objective difference `diff` with strict sign guards:
/// - `None` if `!diff.is_finite()` or `|diff| <= 1e-9`;
/// - `Some("−{abs}")` (Unicode minus U+2212) if `diff < -1e-9`;
/// - `Some("+{abs}")` if `diff > 1e-9`.
///
/// Always formats `diff.abs()` so degenerate outputs like `"+-0,0"` are impossible.
pub fn format_signed_objective_delta(diff: f64) -> Option<String> {
    if !diff.is_finite() || diff.abs() <= DELTA_EPS {
        return None;
    }
    let abs_str = format_objective(Some(diff.abs()));
    if diff < -DELTA_EPS {
        Some(format!("\u{2212}{abs_str}"))
    } else {
        Some(format!("+{abs_str}"))
    }
}

/// Compact capitalized French macro-axis label used in candidate row subtitles.
const fn axis_highlight_name(axis: ColloscopeParetoAxis) -> &'static str {
    match axis {
        ColloscopeParetoAxis::ProximityContinuity => "Proximité",
        ColloscopeParetoAxis::Rotations => "Rotations",
        ColloscopeParetoAxis::ComfortCosts => "Confort",
        ColloscopeParetoAxis::Pairings => "Appariements",
    }
}

/// Display-ready 2-line summary for one candidate row in [`ParetoCandidatesCard`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateRowSummary {
    pub title: String,
    pub score_text: String,
    pub delta_text: Option<String>,
    pub subtitle: String,
}

/// Build a lightweight [`ParetoSolution`] view carrying only the metadata needed by
/// [`format_pareto_axis_highlights`] (`axis_scores` + `objective`).
fn as_pareto_highlight_view(cand: &CandidateSolution) -> ParetoSolution {
    ParetoSolution {
        id: cand.pareto_id.unwrap_or(cand.id),
        role: cand.role.clone(),
        base_values: Vec::new(),
        objective: cand.objective(),
        axis_scores: cand.axis_scores.clone(),
        found_at_ms: cand.found_at_ms,
        source: cand.solution.source,
    }
}

/// Format one [`CandidateSolution`] row relative to `global_best`.
///
/// - For [`ParetoRole::GlobalBest`]: omits `delta_text` and displays
///   `"Optimale prouvée · {origin}"` (when `is_optimal`) or `"Référence globale · {origin}"`.
/// - For alternatives: formats the signed scalar delta via [`format_signed_objective_delta`]
///   and summarizes up to 2 most notable macro-axis deltas from
///   [`format_pareto_axis_highlights`] followed by the candidate origin.
pub fn format_candidate_row_summary(
    cand: &CandidateSolution,
    global_best: &CandidateSolution,
    active_axes: &[bool],
    is_optimal: bool,
) -> CandidateRowSummary {
    let title = cand.label.clone();
    let score_text = format_objective(Some(cand.objective()));

    if matches!(cand.role, ParetoRole::GlobalBest) {
        let prefix = if is_optimal {
            "Optimale prouvée"
        } else {
            "Référence globale"
        };
        return CandidateRowSummary {
            title,
            score_text,
            delta_text: None,
            subtitle: format!("{prefix} · {}", cand.origin.short_label()),
        };
    }

    let diff = cand.objective() - global_best.objective();
    let delta_text = format_signed_objective_delta(diff);

    let sol_view = as_pareto_highlight_view(cand);
    let best_view = as_pareto_highlight_view(global_best);
    let highlights = format_pareto_axis_highlights(&sol_view, &best_view, active_axes, 2);

    let mut subtitle_parts: Vec<String> = Vec::with_capacity(highlights.len() + 1);
    for (axis, axis_delta) in highlights {
        if let Some(delta_str) = format_signed_objective_delta(axis_delta) {
            subtitle_parts.push(format!("{} {delta_str}", axis_highlight_name(axis)));
        }
    }
    subtitle_parts.push(cand.origin.short_label());

    CandidateRowSummary {
        title,
        score_text,
        delta_text,
        subtitle: subtitle_parts.join(" · "),
    }
}

/// Compact GTK4 card displaying the curated Pareto candidate list directly below
/// `ConvergenceChart` in continuous optimization mode.
pub struct ParetoCandidatesCard {
    pub root: gtk::Box,
    title_label: gtk::Label,
    front_caption_label: gtk::Label,
    list_box: gtk::ListBox,
    syncing: Rc<Cell<bool>>,
}

impl ParetoCandidatesCard {
    /// Construct an initially empty [`ParetoCandidatesCard`].
    ///
    /// `on_select` is invoked only on genuine user row selections (never during
    /// programmatic [`Self::sync`] or [`Self::clear`] calls).
    pub fn new(on_select: impl Fn(usize) + 'static) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        root.add_css_class("card");
        root.set_hexpand(true);
        root.set_vexpand(false);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.set_margin_top(8);
        header.set_margin_start(10);
        header.set_margin_end(10);

        let title_label = gtk::Label::new(Some(&format_pareto_card_title(0)));
        title_label.add_css_class("caption-heading");
        title_label.add_css_class("dimmed");
        title_label.set_halign(gtk::Align::Start);
        title_label.set_xalign(0.0);
        title_label.set_hexpand(true);
        title_label.set_ellipsize(pango::EllipsizeMode::End);
        title_label.set_use_markup(false);

        let front_caption_label = gtk::Label::new(None);
        front_caption_label.add_css_class("caption");
        front_caption_label.add_css_class("dimmed");
        front_caption_label.add_css_class("numeric");
        front_caption_label.set_halign(gtk::Align::End);
        front_caption_label.set_xalign(1.0);
        front_caption_label.set_use_markup(false);
        front_caption_label.set_visible(false);

        header.append(&title_label);
        header.append(&front_caption_label);

        let list_box = gtk::ListBox::new();
        list_box.set_selection_mode(gtk::SelectionMode::Single);
        list_box.set_activate_on_single_click(true);
        list_box.add_css_class("pareto-candidates-list");

        let syncing = Rc::new(Cell::new(false));
        let syncing_cb = Rc::clone(&syncing);
        list_box.connect_row_selected(move |_, row| {
            if syncing_cb.get() {
                return;
            }
            if let Some(row) = row {
                let idx = row.index();
                if idx >= 0 {
                    on_select(idx as usize);
                }
            }
        });

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_min_content_height(110);
        scroller.set_max_content_height(205);
        scroller.set_hexpand(true);
        scroller.set_vexpand(false);
        scroller.set_margin_bottom(6);
        scroller.set_margin_start(6);
        scroller.set_margin_end(6);
        scroller.set_child(Some(&list_box));

        root.append(&header);
        root.append(&scroller);

        Self {
            root,
            title_label,
            front_caption_label,
            list_box,
            syncing,
        }
    }

    /// Synchronize the card header, rows, and active selection with `store`.
    pub fn sync(&self, store: &CandidateStore, is_optimal: bool) {
        self.syncing.set(true);

        let len = store.len();
        let has_compromises = store
            .as_slice()
            .iter()
            .any(|cand| matches!(cand.role, ParetoRole::Compromise));
        self.title_label.set_label(&format_pareto_card_title(len));
        if let Some(caption) = format_pareto_front_caption(len, store.front_size(), has_compromises)
        {
            self.front_caption_label.set_label(&caption);
            self.front_caption_label.set_visible(true);
        } else {
            self.front_caption_label.set_label("");
            self.front_caption_label.set_visible(false);
        }

        while let Some(child) = self.list_box.first_child() {
            self.list_box.remove(&child);
        }

        if let Some(global_best) = store.global_best() {
            for cand in store.as_slice() {
                let summary = format_candidate_row_summary(
                    cand,
                    global_best,
                    store.active_axes(),
                    is_optimal,
                );
                let row = build_candidate_row(&summary);
                self.list_box.append(&row);
            }

            if let Some(selected_row) = self.list_box.row_at_index(store.selected_index() as i32) {
                self.list_box.select_row(Some(&selected_row));
            }
        }

        self.syncing.set(false);
    }

    /// Remove all rows and reset labels to an empty state (called on new solve start).
    pub fn clear(&self) {
        self.syncing.set(true);
        while let Some(child) = self.list_box.first_child() {
            self.list_box.remove(&child);
        }
        self.title_label.set_label(&format_pareto_card_title(0));
        self.front_caption_label.set_label("");
        self.front_caption_label.set_visible(false);
        self.syncing.set(false);
    }
}

fn build_candidate_row(summary: &CandidateRowSummary) -> gtk::ListBoxRow {
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 2);
    vbox.set_margin_top(5);
    vbox.set_margin_bottom(5);
    vbox.set_margin_start(8);
    vbox.set_margin_end(8);
    vbox.set_hexpand(true);

    let top_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    top_row.set_hexpand(true);

    let title_label = gtk::Label::new(Some(&summary.title));
    title_label.add_css_class("caption-heading");
    title_label.set_halign(gtk::Align::Start);
    title_label.set_xalign(0.0);
    title_label.set_hexpand(true);
    title_label.set_ellipsize(pango::EllipsizeMode::End);
    title_label.set_use_markup(false);

    let score_label = gtk::Label::new(Some(&summary.score_text));
    score_label.add_css_class("caption");
    score_label.add_css_class("numeric");
    score_label.set_halign(gtk::Align::End);
    score_label.set_xalign(1.0);
    score_label.set_use_markup(false);

    top_row.append(&title_label);
    top_row.append(&score_label);

    if let Some(delta_text) = &summary.delta_text {
        let delta_label = gtk::Label::new(Some(delta_text));
        delta_label.add_css_class("caption");
        delta_label.add_css_class("numeric");
        if delta_text.starts_with('+') {
            delta_label.add_css_class("warning");
        } else if delta_text.starts_with('\u{2212}') {
            delta_label.add_css_class("success");
        } else {
            delta_label.add_css_class("dimmed");
        }
        delta_label.set_halign(gtk::Align::End);
        delta_label.set_xalign(1.0);
        delta_label.set_use_markup(false);
        top_row.append(&delta_label);
    }

    let subtitle_label = gtk::Label::new(Some(&summary.subtitle));
    subtitle_label.add_css_class("caption");
    subtitle_label.add_css_class("dimmed");
    subtitle_label.add_css_class("numeric");
    subtitle_label.set_halign(gtk::Align::Start);
    subtitle_label.set_xalign(0.0);
    subtitle_label.set_hexpand(true);
    subtitle_label.set_ellipsize(pango::EllipsizeMode::End);
    subtitle_label.set_use_markup(false);

    vbox.append(&top_row);
    vbox.append(&subtitle_label);

    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&vbox));
    row
}

#[cfg(test)]
mod tests {
    use collomatique_ir_solver::{IncumbentSolution, IncumbentSource, SolverStats};
    use collomatique_state_colloscopes::colloscopes::Colloscope;

    use super::*;
    use crate::editor::ir_solver::candidates::{CandidateOrigin, MULTI_GLOBAL_BEST_LABEL};
    use crate::editor::ir_solver::score_breakdown::ScoreBreakdown;

    fn make_cand(
        id: u64,
        role: ParetoRole,
        label: &str,
        objective: f64,
        axis_scores: [f64; 4],
        source: IncumbentSource,
    ) -> CandidateSolution {
        CandidateSolution {
            id,
            pareto_id: Some(id),
            role,
            label: label.to_string(),
            solution: IncumbentSolution {
                base_values: vec![id as i64],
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
            axis_scores: axis_scores.to_vec(),
            found_at_ms: id * 100,
            origin: CandidateOrigin::from_incumbent_source(source),
        }
    }

    #[test]
    fn title_caption_and_signed_delta_helpers() {
        assert_eq!(format_pareto_card_title(0), "Solutions retenues (0)");
        assert_eq!(format_pareto_card_title(5), "Solutions retenues (5)");

        assert_eq!(format_pareto_front_caption(4, 4, true), None);
        assert_eq!(format_pareto_front_caption(4, 3, true), None);
        assert_eq!(format_pareto_front_caption(4, 19, false), None);
        assert_eq!(
            format_pareto_front_caption(8, 19, true),
            Some("19 non-dominées".to_string())
        );

        // Strict sign guards on signed objective delta.
        assert_eq!(format_signed_objective_delta(0.0), None);
        assert_eq!(format_signed_objective_delta(-0.0), None);
        assert_eq!(format_signed_objective_delta(1e-10), None);
        assert_eq!(format_signed_objective_delta(-1e-10), None);
        assert_eq!(format_signed_objective_delta(f64::NAN), None);
        assert_eq!(format_signed_objective_delta(f64::INFINITY), None);
        assert_eq!(format_signed_objective_delta(f64::NEG_INFINITY), None);

        assert_eq!(
            format_signed_objective_delta(1_200.5),
            Some("+1\u{202f}200,5".to_string())
        );
        assert_eq!(
            format_signed_objective_delta(-2_800.0),
            Some("\u{2212}2\u{202f}800,0".to_string())
        );
        // Very small negative delta > 1e-9 must never produce "+-0,0".
        let tiny_neg = format_signed_objective_delta(-1e-5).expect("above DELTA_EPS");
        assert!(tiny_neg.starts_with('\u{2212}'));
        assert!(!tiny_neg.contains("+-"));
        assert!(!tiny_neg.contains("-+"));
    }

    #[test]
    fn row_summary_formats_global_best_optimal_and_alternatives_with_highlights() {
        let active = [true, true, true, false];
        let best = make_cand(
            1,
            ParetoRole::GlobalBest,
            MULTI_GLOBAL_BEST_LABEL,
            32_920.0,
            [10_000.0, 20_000.0, 2_920.0, 0.0],
            IncumbentSource::ExternalExact,
        );

        // 1. GlobalBest while running.
        let s_running = format_candidate_row_summary(&best, &best, &active, false);
        assert_eq!(s_running.title, MULTI_GLOBAL_BEST_LABEL);
        assert_eq!(s_running.score_text, "32\u{202f}920,0");
        assert_eq!(s_running.delta_text, None);
        assert_eq!(s_running.subtitle, "Référence globale · HiGHS");

        // 2. GlobalBest once optimality is proved.
        let s_opt = format_candidate_row_summary(&best, &best, &active, true);
        assert_eq!(s_opt.delta_text, None);
        assert_eq!(s_opt.subtitle, "Optimale prouvée · HiGHS");

        // 3. Alternative with clear trade-off (Rotations −2 800,0 · Proximité +4 000,0).
        let alt = make_cand(
            2,
            ParetoRole::AxisChampion { axes: vec![1] },
            "Meilleures rotations",
            34_120.0,
            [14_000.0, 17_200.0, 2_920.0, 0.0],
            IncumbentSource::HeuristicWorker(1),
        );
        let s_alt = format_candidate_row_summary(&alt, &best, &active, false);
        assert_eq!(s_alt.title, "Meilleures rotations");
        assert_eq!(s_alt.score_text, "34\u{202f}120,0");
        assert_eq!(s_alt.delta_text, Some("+1\u{202f}200,0".to_string()));
        assert_eq!(
            s_alt.subtitle,
            "Rotations \u{2212}2\u{202f}800,0 · Proximité +4\u{202f}000,0 · Heuristique 2"
        );

        // 4. Alternative with equal objective (within 1e-9) -> delta_text is None.
        let alt_tied = make_cand(
            3,
            ParetoRole::Compromise,
            "Équilibrée",
            32_920.0 + 5e-10,
            [10_000.0, 20_000.0, 2_920.0, 0.0],
            IncumbentSource::HeuristicWorker(0),
        );
        let s_tied = format_candidate_row_summary(&alt_tied, &best, &active, false);
        assert_eq!(s_tied.delta_text, None);
        assert_eq!(s_tied.subtitle, "Heuristique 1");

        // 5. Alternative with lower objective (e.g. transient stale comparison) -> Unicode minus, never "+-".
        let alt_lower = make_cand(
            4,
            ParetoRole::Compromise,
            "Compromis",
            32_800.0,
            [10_000.0, 19_880.0, 2_920.0, 0.0],
            IncumbentSource::HeuristicWorker(0),
        );
        let s_lower = format_candidate_row_summary(&alt_lower, &best, &active, false);
        assert_eq!(s_lower.delta_text, Some("\u{2212}120,0".to_string()));
        assert!(!s_lower.delta_text.as_ref().unwrap().contains("+-"));
    }
}
