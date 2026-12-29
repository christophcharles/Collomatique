//! Lightweight vector convergence chart widget (`ConvergenceChart`) for the IR
//! solver dashboard (Plan 6).
//!
//! Architecture:
//! - Pure, 100 % headless-testable model, scaling, tick, formatting, and color layer:
//!   - [`ScaleMode`], [`TimePoint`], [`ChartSample`], [`ConvergenceSeries`]: strictly
//!     bounded monotone primal & dual time series (preserving exact `t_1st` and the
//!     recent tail under decimation), sentinel/NaN/Inf filtering, and $O(\log N)$
//!     step-function evaluation.
//!   - [`ChartViewport`], [`compute_viewport`]: [`ScaleMode::Global`] shows the full
//!     history `[0, t_now]` (keeping `[0, t_1st]` visible), while [`ScaleMode::Local`]
//!     shows a sliding window of the last [`LOCAL_WINDOW_MS`] (5 minutes) with Y
//!     auto-scaled strictly to values visible inside that window.
//!   - [`compute_nice_ticks`], [`compute_time_ticks`], [`format_time_label`],
//!     [`format_score_fr`], [`format_axis_score`], [`format_chart_tooltip`].
//!   - [`ChartColorScheme`]: Adwaita light/dark palette derived from
//!     [`adw::StyleManager`].
//! - Lightweight [`ConvergenceChart`] GTK4 widget subclassing `gtk::Widget`, using
//!   `gtk::Snapshot::append_cairo` for crisp vector geometry and
//!   `WidgetExt::create_pango_layout` + `gtk::Snapshot::append_layout` for HiDPI text
//!   (zero `pangocairo`, zero extra Cargo dependencies).

use std::cell::{Cell, RefCell};

use gtk::cairo;
use gtk::gdk;
use gtk::glib;
use gtk::graphene;
use gtk::pango;
use gtk::prelude::{ObjectExt, SnapshotExt, WidgetExt};
use gtk::subclass::prelude::*;
use relm4::{adw, gtk};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Maximum number of retained points per series (primal or dual).
pub const MAX_POINTS_PER_SERIES: usize = 2_048;

/// Number of most recent points preserved verbatim during pairwise compaction.
pub const RECENT_TAIL_PRESERVE: usize = 256;

/// Absolute magnitude threshold above which exact-solver bounds (CoinCBC / HiGHS) are treated as sentinels (`±1e50`).
pub const DUAL_BOUND_SENTINEL_LIMIT: f64 = 1e30;

/// Minimum strict objective/bound improvement required to record a new step point.
pub const IMPROVEMENT_EPS: f64 = 1e-9;

/// Minimum horizontal axis span in milliseconds so `t = 0` is never degenerate.
pub const MIN_X_SPAN_MS: u64 = 1_000;

/// Sliding time-window duration in milliseconds for [`ScaleMode::Local`] (5 minutes).
pub const LOCAL_WINDOW_MS: u64 = 5 * 60 * 1_000;

/// Plot area margins (in logical pixels).
pub const MARGIN_LEFT: f64 = 62.0;
pub const MARGIN_RIGHT: f64 = 14.0;
pub const MARGIN_TOP: f64 = 26.0;
pub const MARGIN_BOTTOM: f64 = 24.0;

/// Vertical clamping margin around the plot rectangle to stay safely within
/// Cairo's 24.8 signed fixed-point coordinate space when clipping local spikes.
const CAIRO_COORD_CLAMP_PAD: f64 = 2_000.0;

/// Clean human-readable time tick steps from `500 ms` up to `1 h`.
const TIME_LADDER_MS: &[u64] = &[
    500, 1_000, 2_000, 5_000, 10_000, 15_000, 30_000, 60_000, 120_000, 300_000, 600_000, 1_800_000,
    3_600_000,
];

/// Normalize `-0.0` to `+0.0`.
#[inline]
fn sanitize_zero(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
}

// ---------------------------------------------------------------------------
// Pure model & bounded monotone time series (100 % headless-testable)
// ---------------------------------------------------------------------------

/// Axis auto-scaling and time-window strategy for [`ConvergenceChart`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScaleMode {
    /// Full timeline `[0, t_now]` with Y auto-scaled across all points since `t = 0`.
    #[default]
    Global,
    /// Sliding time window of the last [`LOCAL_WINDOW_MS`] (5 minutes) with Y auto-scaled
    /// strictly to values visible inside that window.
    Local,
}

/// One step-function point `(t_ms, value)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimePoint {
    pub t_ms: u64,
    pub value: f64,
}

/// Step-function evaluation of a [`ConvergenceSeries`] at a specific timestamp `t_ms`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChartSample {
    pub t_ms: u64,
    pub primal: Option<f64>,
    pub dual: Option<f64>,
    pub abs_gap: Option<f64>,
    pub gap_pct: Option<f64>,
}

/// Strictly bounded primal & dual convergence series for one solve run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConvergenceSeries {
    /// Monotone non-increasing best primal objective step points.
    pub primal: Vec<TimePoint>,
    /// Monotone non-decreasing exact-solver (CoinCBC / HiGHS) dual lower bound step points.
    pub dual: Vec<TimePoint>,
    /// Elapsed solve wall-clock time in milliseconds (`>= max(t_ms)` of all points).
    pub elapsed_ms: u64,
    /// Wall-clock timestamp (ms) of the first feasible primal solution, if any.
    pub first_solution_ms: Option<u64>,
    /// Whether exact optimality has been proven.
    pub proven_optimal: bool,
    /// Whether the solve run has finished (used to select the empty-state message).
    pub finished: bool,
}

impl ConvergenceSeries {
    /// Create an empty [`ConvergenceSeries`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Reset all series data and flags for a new solve run.
    pub fn clear(&mut self) {
        self.primal.clear();
        self.dual.clear();
        self.elapsed_ms = 0;
        self.first_solution_ms = None;
        self.proven_optimal = false;
        self.finished = false;
    }

    /// Returns `true` when neither primal nor dual points have been recorded yet.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.primal.is_empty() && self.dual.is_empty()
    }

    /// Advance the solve elapsed clock monotonically.
    pub fn set_elapsed_ms(&mut self, t_ms: u64) {
        self.elapsed_ms = self.elapsed_ms.max(t_ms);
    }

    /// Mark whether the solve run has finished.
    pub fn set_finished(&mut self, finished: bool) {
        self.finished = finished;
    }

    /// Record a new feasible primal objective at `t_ms`.
    ///
    /// Rejects non-finite scores, sanitizes `-0.0`, clamps out-of-order timestamps,
    /// coalesces same-timestamp updates by taking `min`, ignores non-improving scores
    /// within [`IMPROVEMENT_EPS`], and bounds length to [`MAX_POINTS_PER_SERIES`].
    pub fn push_primal(&mut self, t_ms: u64, score: f64) {
        if !score.is_finite() {
            return;
        }
        let score = sanitize_zero(score);
        self.elapsed_ms = self.elapsed_ms.max(t_ms);

        if let Some(last) = self.primal.last_mut() {
            let t = t_ms.max(last.t_ms);
            self.elapsed_ms = self.elapsed_ms.max(t);
            if t == last.t_ms {
                if score < last.value {
                    last.value = score;
                }
                return;
            }
            if score >= last.value - IMPROVEMENT_EPS {
                return;
            }
            self.primal.push(TimePoint {
                t_ms: t,
                value: score,
            });
        } else {
            self.first_solution_ms.get_or_insert(t_ms);
            self.primal.push(TimePoint { t_ms, value: score });
        }

        if self.primal.len() > MAX_POINTS_PER_SERIES {
            compact_series(&mut self.primal, true);
        }
    }

    /// Record a new exact-solver (CoinCBC / HiGHS) dual lower bound at `t_ms`.
    ///
    /// Rejects non-finite values and sentinel bounds (`|bound| >= DUAL_BOUND_SENTINEL_LIMIT`),
    /// sanitizes `-0.0`, clamps out-of-order timestamps, coalesces same-timestamp updates
    /// by taking `max`, ignores non-improving bounds within [`IMPROVEMENT_EPS`], and
    /// bounds length to [`MAX_POINTS_PER_SERIES`].
    pub fn push_dual(&mut self, t_ms: u64, bound: f64) {
        if !bound.is_finite() || bound.abs() >= DUAL_BOUND_SENTINEL_LIMIT {
            return;
        }
        let bound = sanitize_zero(bound);
        self.elapsed_ms = self.elapsed_ms.max(t_ms);

        if let Some(last) = self.dual.last_mut() {
            let t = t_ms.max(last.t_ms);
            self.elapsed_ms = self.elapsed_ms.max(t);
            if t == last.t_ms {
                if bound > last.value {
                    last.value = bound;
                }
                return;
            }
            if bound <= last.value + IMPROVEMENT_EPS {
                return;
            }
            self.dual.push(TimePoint {
                t_ms: t,
                value: bound,
            });
        } else {
            self.dual.push(TimePoint { t_ms, value: bound });
        }

        if self.dual.len() > MAX_POINTS_PER_SERIES {
            compact_series(&mut self.dual, false);
        }
    }

    /// Mark exact optimality proven at `t_ms`, aligning the dual bound with the best
    /// known primal score when present.
    pub fn mark_optimal(&mut self, t_ms: u64) {
        self.proven_optimal = true;
        self.elapsed_ms = self.elapsed_ms.max(t_ms);
        if let Some(last_primal) = self.primal.last().copied() {
            let align_t = t_ms.max(last_primal.t_ms);
            self.push_dual(align_t, last_primal.value);
        }
    }

    /// Evaluate a monotone timestamp-sorted step series at `t_ms` in $O(\log N)$.
    pub fn value_at(points: &[TimePoint], t_ms: u64) -> Option<f64> {
        let idx = points.partition_point(|p| p.t_ms <= t_ms);
        if idx == 0 {
            None
        } else {
            Some(points[idx - 1].value)
        }
    }

    /// Sample primal, dual, absolute gap, and relative percentage gap at `t_ms`.
    pub fn sample_at_time_ms(&self, t_ms: u64) -> ChartSample {
        let primal = Self::value_at(&self.primal, t_ms);
        let dual = Self::value_at(&self.dual, t_ms);
        let (abs_gap, gap_pct) = match (primal, dual) {
            (Some(p), Some(d)) => {
                let raw_gap = (p - d).max(0.0);
                let gap = if raw_gap <= IMPROVEMENT_EPS {
                    0.0
                } else {
                    sanitize_zero(raw_gap)
                };
                let pct = if gap == 0.0 {
                    Some(0.0)
                } else if p.abs() > IMPROVEMENT_EPS {
                    Some(sanitize_zero((gap / p.abs()) * 100.0))
                } else {
                    None
                };
                (Some(gap), pct)
            }
            _ => (None, None),
        };
        ChartSample {
            t_ms,
            primal,
            dual,
            abs_gap,
            gap_pct,
        }
    }
}

/// Pairwise-compact the middle slice `points[1..len - RECENT_TAIL_PRESERVE]`, preserving
/// `points[0]` verbatim (exact `t_1st` & initial score) and the last [`RECENT_TAIL_PRESERVE`]
/// points verbatim.
fn compact_series(points: &mut Vec<TimePoint>, keep_min: bool) {
    if points.len() <= MAX_POINTS_PER_SERIES {
        return;
    }
    let tail_start = points.len().saturating_sub(RECENT_TAIL_PRESERVE);
    if tail_start <= 2 {
        return;
    }

    let middle = &points[1..tail_start];
    let compacted_mid_len = middle.len().div_ceil(2);
    let mut compacted = Vec::with_capacity(1 + compacted_mid_len + (points.len() - tail_start));
    compacted.push(points[0]);

    for chunk in middle.chunks(2) {
        if chunk.len() == 2 {
            let a = chunk[0];
            let b = chunk[1];
            let chosen = if keep_min {
                if b.value <= a.value { b } else { a }
            } else if b.value >= a.value {
                b
            } else {
                a
            };
            compacted.push(chosen);
        } else {
            compacted.push(chunk[0]);
        }
    }

    compacted.extend_from_slice(&points[tail_start..]);
    *points = compacted;
}

// ---------------------------------------------------------------------------
// Viewport, coordinate transforms & gap-polygon decomposition
// ---------------------------------------------------------------------------

/// Computed plot rectangle and axis ranges for a given widget size and [`ScaleMode`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChartViewport {
    pub width: f64,
    pub height: f64,
    pub plot_x: f64,
    pub plot_y: f64,
    pub plot_w: f64,
    pub plot_h: f64,
    pub x_min_ms: u64,
    pub x_max_ms: u64,
    pub y_lo: f64,
    pub y_hi: f64,
}

impl ChartViewport {
    /// Returns `true` if logical pixel `(x, y)` lies inside the plot area.
    #[inline]
    pub fn contains_point(&self, x: f64, y: f64) -> bool {
        x >= self.plot_x
            && x <= self.plot_x + self.plot_w
            && y >= self.plot_y
            && y <= self.plot_y + self.plot_h
    }

    /// Map a timestamp `t_ms` in `[x_min_ms, x_max_ms]` to an X pixel coordinate inside the plot.
    #[inline]
    pub fn time_to_x(&self, t_ms: u64) -> f64 {
        let span = self.x_max_ms.saturating_sub(self.x_min_ms).max(1) as f64;
        let rel = t_ms.saturating_sub(self.x_min_ms) as f64;
        let frac = (rel / span).clamp(0.0, 1.0);
        self.plot_x + frac * self.plot_w
    }

    /// Map an X pixel coordinate to a timestamp in `[x_min_ms, x_max_ms]`.
    #[inline]
    pub fn x_to_time_ms(&self, x: f64) -> u64 {
        let span = self.x_max_ms.saturating_sub(self.x_min_ms) as f64;
        let frac = ((x - self.plot_x) / self.plot_w.max(1e-9)).clamp(0.0, 1.0);
        self.x_min_ms.saturating_add((frac * span).round() as u64)
    }

    /// Map an objective/bound value to an unclamped Y pixel coordinate (higher values at top).
    #[inline]
    pub fn value_to_y(&self, value: f64) -> f64 {
        let span = self.y_hi - self.y_lo;
        let frac = if span.is_finite() {
            (value - self.y_lo) / span.max(1e-12)
        } else {
            // Overflow-safe half-scaled ratio for extreme finite ranges (e.g. -1e308..1e308).
            let half_span = (self.y_hi * 0.5) - (self.y_lo * 0.5);
            ((value * 0.5) - (self.y_lo * 0.5)) / half_span.max(1e-12)
        };
        self.plot_y + (1.0 - frac) * self.plot_h
    }

    /// Map an objective/bound value to a Y pixel coordinate clamped to
    /// `[plot_y - 2000.0, plot_y + plot_h + 2000.0]` to prevent Cairo 24.8 fixed-point
    /// overflow on large local-scale initial spikes.
    #[inline]
    pub fn value_to_y_clamped(&self, value: f64) -> f64 {
        let min_y = self.plot_y - CAIRO_COORD_CLAMP_PAD;
        let max_y = self.plot_y + self.plot_h + CAIRO_COORD_CLAMP_PAD;
        self.value_to_y(value).clamp(min_y, max_y)
    }
}

/// Margins around the plot rectangle in standard full-size mode.
struct PlotMargins {
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
}

const STANDARD_MARGINS: PlotMargins = PlotMargins {
    left: MARGIN_LEFT,
    right: MARGIN_RIGHT,
    top: MARGIN_TOP,
    bottom: MARGIN_BOTTOM,
};

const COMPACT_MARGINS: PlotMargins = PlotMargins {
    left: 4.0,
    right: 4.0,
    top: 4.0,
    bottom: 4.0,
};

/// Compute the plot [`ChartViewport`] for the given widget dimensions, series, and [`ScaleMode`].
///
/// Returns `None` if the widget dimensions are too small to form a valid plot area.
pub fn compute_viewport(
    width: f64,
    height: f64,
    series: &ConvergenceSeries,
    scale_mode: ScaleMode,
) -> Option<ChartViewport> {
    compute_viewport_with_margins(width, height, series, scale_mode, STANDARD_MARGINS)
}

/// Compute a tight, margin-minimal [`ChartViewport`] suitable for compact sparkline thumbnails.
pub fn compute_compact_viewport(
    width: f64,
    height: f64,
    series: &ConvergenceSeries,
    scale_mode: ScaleMode,
) -> Option<ChartViewport> {
    compute_viewport_with_margins(width, height, series, scale_mode, COMPACT_MARGINS)
}

fn compute_viewport_with_margins(
    width: f64,
    height: f64,
    series: &ConvergenceSeries,
    scale_mode: ScaleMode,
    margins: PlotMargins,
) -> Option<ChartViewport> {
    if !width.is_finite() || !height.is_finite() {
        return None;
    }
    let plot_x = margins.left;
    let plot_y = margins.top;
    let plot_w = width - margins.left - margins.right;
    let plot_h = height - margins.top - margins.bottom;
    if plot_w < 16.0 || plot_h < 16.0 {
        return None;
    }

    let max_point_t = series
        .primal
        .last()
        .map(|p| p.t_ms)
        .unwrap_or(0)
        .max(series.dual.last().map(|p| p.t_ms).unwrap_or(0));
    let effective_elapsed = series.elapsed_ms.max(max_point_t);
    let x_max_ms = effective_elapsed.max(MIN_X_SPAN_MS);
    let x_min_ms = match scale_mode {
        ScaleMode::Global => 0,
        ScaleMode::Local => x_max_ms.saturating_sub(LOCAL_WINDOW_MS),
    };

    if series.is_empty() {
        return Some(ChartViewport {
            width,
            height,
            plot_x,
            plot_y,
            plot_w,
            plot_h,
            x_min_ms,
            x_max_ms,
            y_lo: 0.0,
            y_hi: 100.0,
        });
    }

    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    let mut include_val = |v: f64| {
        if v.is_finite() {
            if v < y_min {
                y_min = v;
            }
            if v > y_max {
                y_max = v;
            }
        }
    };

    match scale_mode {
        ScaleMode::Global => {
            for p in &series.primal {
                include_val(p.value);
            }
            for d in &series.dual {
                include_val(d.value);
            }
        }
        ScaleMode::Local => {
            if let Some(v) = ConvergenceSeries::value_at(&series.primal, x_min_ms) {
                include_val(v);
            }
            if let Some(v) = ConvergenceSeries::value_at(&series.dual, x_min_ms) {
                include_val(v);
            }
            for p in &series.primal {
                if p.t_ms >= x_min_ms && p.t_ms <= x_max_ms {
                    include_val(p.value);
                }
            }
            for d in &series.dual {
                if d.t_ms >= x_min_ms && d.t_ms <= x_max_ms {
                    include_val(d.value);
                }
            }
        }
    }

    if !y_min.is_finite() || !y_max.is_finite() {
        return Some(ChartViewport {
            width,
            height,
            plot_x,
            plot_y,
            plot_w,
            plot_h,
            x_min_ms,
            x_max_ms,
            y_lo: 0.0,
            y_hi: 100.0,
        });
    }

    let span = y_max - y_min;
    let (mut y_lo, mut y_hi) = if !span.is_finite() {
        // Extreme finite range whose difference overflows f64 (e.g. -1e308..1e308):
        // preserve finite endpoints without adding overflowing padding.
        (y_min, y_max)
    } else if span < 1e-6 {
        let pad = (y_min.abs() * 0.08).max(1.0);
        let lo = y_min - pad;
        let hi = y_max + pad;
        if lo.is_finite() && hi.is_finite() {
            (lo, hi)
        } else {
            let step = (y_min.abs() * 0.08).min(f64::MAX * 0.25);
            if y_min >= 0.0 {
                (y_min - step, y_max)
            } else {
                (y_min, y_max + step)
            }
        }
    } else {
        let pad = span * 0.08;
        let mut lo = y_min - pad;
        if y_min >= 0.0 && lo < 0.0 {
            lo = 0.0;
        }
        let hi = y_max + pad;
        (
            if lo.is_finite() { lo } else { y_min },
            if hi.is_finite() { hi } else { y_max },
        )
    };
    if !y_lo.is_finite() || !y_hi.is_finite() || y_lo >= y_hi {
        y_lo = 0.0;
        y_hi = 100.0;
    }
    let y_lo = sanitize_zero(y_lo);
    let y_hi = sanitize_zero(y_hi);

    Some(ChartViewport {
        width,
        height,
        plot_x,
        plot_y,
        plot_w,
        plot_h,
        x_min_ms,
        x_max_ms,
        y_lo,
        y_hi,
    })
}

/// One constant-envelope segment `[t0, t1]` between primal (`upper`) and dual (`lower`).
/// Guarantees `upper >= lower` so the resulting closed polygon is never self-intersecting.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GapSegment {
    t0: u64,
    t1: u64,
    upper: f64,
    lower: f64,
}

/// Two-pointer $O(|P| + |D|)$ decomposition of the region between primal and dual step curves
/// over their shared visible time domain `[max(primal[0].t, dual[0].t, t_min), t_end]`.
fn compute_gap_segments(series: &ConvergenceSeries, t_min: u64, t_end: u64) -> Vec<GapSegment> {
    let (Some(first_p), Some(first_d)) = (series.primal.first(), series.dual.first()) else {
        return Vec::new();
    };
    let t_start = first_p.t_ms.max(first_d.t_ms).max(t_min);
    if t_end <= t_start {
        return Vec::new();
    }

    let mut pi = series.primal.partition_point(|p| p.t_ms <= t_start);
    let mut di = series.dual.partition_point(|d| d.t_ms <= t_start);
    if pi == 0 || di == 0 {
        return Vec::new();
    }

    let mut cur_p = series.primal[pi - 1].value;
    let mut cur_d = series.dual[di - 1].value;
    let mut cur_t = t_start;
    let mut segments = Vec::with_capacity(series.primal.len() + series.dual.len());

    while cur_t < t_end {
        let next_p_t = series.primal.get(pi).map(|p| p.t_ms).unwrap_or(u64::MAX);
        let next_d_t = series.dual.get(di).map(|d| d.t_ms).unwrap_or(u64::MAX);
        let next_t = next_p_t.min(next_d_t).min(t_end);
        if next_t > cur_t {
            segments.push(GapSegment {
                t0: cur_t,
                t1: next_t,
                upper: cur_p.max(cur_d),
                lower: cur_d,
            });
        }
        if next_t <= cur_t {
            break;
        }
        cur_t = next_t;
        while pi < series.primal.len() && series.primal[pi].t_ms <= cur_t {
            cur_p = series.primal[pi].value;
            pi += 1;
        }
        while di < series.dual.len() && series.dual[di].t_ms <= cur_t {
            cur_d = series.dual[di].value;
            di += 1;
        }
    }

    segments
}

// ---------------------------------------------------------------------------
// Nice axis ticks & French formatters (100 % headless-testable)
// ---------------------------------------------------------------------------

/// Compute clean `{1, 2, 5} × 10^k` tick positions inside `[lo, hi]`.
pub fn compute_nice_ticks(lo: f64, hi: f64, target_count: usize) -> Vec<f64> {
    if !lo.is_finite() || !hi.is_finite() || hi <= lo {
        return Vec::new();
    }
    let target = target_count.clamp(2, 12);
    let span = hi - lo;
    let rough_step = span / (target.saturating_sub(1).max(1) as f64);
    if !rough_step.is_finite() || rough_step <= 0.0 {
        return Vec::new();
    }

    let exp = rough_step.log10().floor();
    let magnitude = 10.0_f64.powf(exp);
    if !magnitude.is_finite() || magnitude <= 0.0 {
        return Vec::new();
    }
    let normalized = rough_step / magnitude;
    let nice_factor = if normalized <= 1.5 {
        1.0
    } else if normalized <= 3.0 {
        2.0
    } else if normalized <= 7.0 {
        5.0
    } else {
        10.0
    };
    let step = nice_factor * magnitude;
    if !step.is_finite() || step <= 0.0 {
        return Vec::new();
    }

    let eps = step * 1e-6;
    let first_k = ((lo - eps) / step).ceil();
    let last_k = ((hi + eps) / step).floor();
    if !first_k.is_finite() || !last_k.is_finite() || first_k > last_k {
        return vec![sanitize_zero((lo + hi) * 0.5)];
    }

    let max_iters = ((last_k - first_k).round() as usize + 1).min(32);
    let mut ticks = Vec::with_capacity(max_iters);
    for i in 0..max_iters {
        let val = (first_k + i as f64) * step;
        if val < lo - eps || val > hi + eps {
            continue;
        }
        let cleaned = if val.abs() < step * 1e-9 {
            0.0
        } else {
            sanitize_zero(val)
        };
        ticks.push(cleaned);
    }

    if ticks.is_empty() {
        ticks.push(sanitize_zero((lo + hi) * 0.5));
    }
    ticks
}

/// Compute clean time tick timestamps in `[min_ms, max_ms]` using a human-friendly ladder
/// from `500 ms` up to hourly multiples.
pub fn compute_time_ticks(min_ms: u64, max_ms: u64, target_count: usize) -> Vec<u64> {
    if max_ms <= min_ms {
        return vec![min_ms];
    }
    let span_ms = max_ms - min_ms;
    let target = target_count.clamp(2, 12);
    let desired = span_ms as f64 / (target.saturating_sub(1).max(1) as f64);

    let step = TIME_LADDER_MS
        .iter()
        .copied()
        .find(|&s| (s as f64) >= desired * 0.8)
        .unwrap_or_else(|| {
            let hours = (desired / 3_600_000.0).ceil().max(1.0) as u64;
            hours.saturating_mul(3_600_000)
        });

    let first_k = min_ms.div_ceil(step);
    let mut t = first_k.saturating_mul(step);
    let mut ticks = Vec::with_capacity(target + 2);
    for _ in 0..32 {
        if t > max_ms {
            break;
        }
        ticks.push(t);
        match t.checked_add(step) {
            Some(next) if next > t => t = next,
            _ => break,
        }
    }
    if ticks.is_empty() {
        ticks.push(min_ms);
    }
    ticks
}

/// Group an unsigned integer's base-10 digits in threes using French narrow no-break space `\u{202f}`.
fn format_u64_grouped_fr(n: u64) -> String {
    let raw = n.to_string();
    let len = raw.len();
    if len <= 3 {
        return raw;
    }
    let mut out = String::with_capacity(len + (len - 1) / 3 * 3);
    for (idx, ch) in raw.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(ch);
    }
    out
}

/// Format a millisecond timestamp as a concise French label (`0 s`, `0,5 s`, `5 s`, `1 min 30`, `1 h`).
pub fn format_time_label(ms: u64) -> String {
    if ms == 0 {
        return "0 s".to_string();
    }
    if ms < 1_000 {
        if ms.is_multiple_of(100) {
            return format!("0,{} s", ms / 100);
        }
        return format!("{ms} ms");
    }
    if ms < 60_000 {
        let tenths = (ms + 50) / 100;
        if tenths < 600 {
            let secs = tenths / 10;
            let frac = tenths % 10;
            return if frac == 0 {
                format!("{secs} s")
            } else {
                format!("{secs},{frac} s")
            };
        }
    }
    if ms < 3_600_000 {
        let total_secs = (ms + 500) / 1_000;
        if total_secs < 3_600 {
            let mins = total_secs / 60;
            let secs = total_secs % 60;
            return if secs == 0 {
                format!("{mins} min")
            } else {
                format!("{mins} min {secs:02}")
            };
        }
    }
    let total_mins = ms.saturating_add(30_000) / 60_000;
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    if mins == 0 {
        format!("{hours} h")
    } else {
        format!("{hours} h {mins:02}")
    }
}

/// Format a score in French notation with narrow no-break spaces and 1 decimal digit
/// (e.g. `"3\u{202f}850,0"`, `"-12,3"`).
pub fn format_score_fr(value: f64) -> String {
    if !value.is_finite() {
        return "-".to_string();
    }
    let v = sanitize_zero(value);
    if v.abs() >= 1e15 {
        return format!("{v:.2e}").replace('.', ",");
    }
    let rounded_tenths = (v.abs() * 10.0).round() as u64;
    let sign = if v < 0.0 && rounded_tenths > 0 {
        "-"
    } else {
        ""
    };
    let whole = rounded_tenths / 10;
    let frac = rounded_tenths % 10;
    format!("{sign}{},{frac}", format_u64_grouped_fr(whole))
}

/// Format a compact French label for Y-axis ticks (fits cleanly inside [`MARGIN_LEFT`]).
pub fn format_axis_score(value: f64) -> String {
    if !value.is_finite() {
        return "-".to_string();
    }
    let v = sanitize_zero(value);
    let abs = v.abs();
    let sign = if v < 0.0 { "-" } else { "" };

    if abs >= 1e12 {
        return format!("{v:.1e}").replace('.', ",");
    }

    if abs >= 1_000_000.0 {
        let scaled = abs / 1_000_000.0;
        let tenths = (scaled * 10.0).round() as u64;
        let whole = tenths / 10;
        let frac = tenths % 10;
        return if frac == 0 {
            format!("{sign}{} M", format_u64_grouped_fr(whole))
        } else {
            format!("{sign}{},{frac} M", format_u64_grouped_fr(whole))
        };
    }

    if abs >= 10_000.0 {
        let scaled = abs / 1_000.0;
        let tenths = (scaled * 10.0).round() as u64;
        let whole = tenths / 10;
        let frac = tenths % 10;
        return if frac == 0 {
            format!("{sign}{} k", format_u64_grouped_fr(whole))
        } else {
            format!("{sign}{},{frac} k", format_u64_grouped_fr(whole))
        };
    }

    if (v - v.round()).abs() < 1e-6 {
        let rounded = abs.round() as u64;
        let sign = if v < 0.0 && rounded > 0 { "-" } else { "" };
        return format!("{sign}{}", format_u64_grouped_fr(rounded));
    }

    if abs >= 10.0 {
        return format_score_fr(v);
    }

    let hundredths = (abs * 100.0).round() as u64;
    let sign = if v < 0.0 && hundredths > 0 { "-" } else { "" };
    let whole = hundredths / 100;
    let frac = hundredths % 100;
    if frac == 0 {
        format!("{sign}{whole}")
    } else if frac.is_multiple_of(10) {
        format!("{sign}{whole},{}", frac / 10)
    } else {
        format!("{sign}{whole},{frac:02}")
    }
}

/// Format a percentage with 1 decimal digit and French comma (e.g. `"6,0 %"`).
fn format_pct_fr(pct: f64) -> String {
    if !pct.is_finite() {
        return "-".to_string();
    }
    if pct >= 10_000.0 {
        return "> 9\u{202f}999 %".to_string();
    }
    let tenths = (pct.max(0.0) * 10.0).round() as u64;
    let whole = tenths / 10;
    let frac = tenths % 10;
    format!("{},{frac} %", format_u64_grouped_fr(whole))
}

/// Format the hover tooltip for pointer position `(x, y)` inside `viewport`.
///
/// Returns `None` if `(x, y)` lies outside the plot area.
pub fn format_chart_tooltip(
    viewport: &ChartViewport,
    series: &ConvergenceSeries,
    x: f64,
    y: f64,
) -> Option<String> {
    if !viewport.contains_point(x, y) {
        return None;
    }
    let t_ms = viewport.x_to_time_ms(x);
    let sample = series.sample_at_time_ms(t_ms);

    let mut text = format!("t = {}", format_time_label(t_ms));
    match (sample.primal, sample.dual) {
        (None, None) => {
            text.push_str("\nAucune solution");
        }
        (Some(primal), None) => {
            text.push_str(&format!("\nMeilleur score : {}", format_score_fr(primal)));
        }
        (None, Some(dual)) => {
            text.push_str(&format!(
                "\nAucune solution\nBorne duale : {}",
                format_score_fr(dual)
            ));
        }
        (Some(primal), Some(dual)) => {
            text.push_str(&format!("\nMeilleur score : {}", format_score_fr(primal)));
            if let Some(pct) = sample.gap_pct {
                text.push_str(&format!(
                    "\nBorne duale : {} (écart {})",
                    format_score_fr(dual),
                    format_pct_fr(pct)
                ));
            } else if let Some(gap) = sample.abs_gap {
                text.push_str(&format!(
                    "\nBorne duale : {} (écart {})",
                    format_score_fr(dual),
                    format_score_fr(gap)
                ));
            } else {
                text.push_str(&format!("\nBorne duale : {}", format_score_fr(dual)));
            }
            if series.proven_optimal && sample.abs_gap == Some(0.0) {
                text.push_str("\nOptimum prouvé");
            }
        }
    }

    Some(text)
}

// ---------------------------------------------------------------------------
// Theme-aware color scheme
// ---------------------------------------------------------------------------

#[inline]
fn rgba_u8(r: u8, g: u8, b: u8, a: f32) -> gdk::RGBA {
    gdk::RGBA::new(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a)
}

#[inline]
fn set_rgba(cr: &cairo::Context, c: gdk::RGBA) {
    cr.set_source_rgba(
        c.red() as f64,
        c.green() as f64,
        c.blue() as f64,
        c.alpha() as f64,
    );
}

/// Light/dark color palette for [`ConvergenceChart`].
#[derive(Debug, Clone, Copy)]
pub struct ChartColorScheme {
    pub surface: gdk::RGBA,
    pub plot_bg: gdk::RGBA,
    pub border: gdk::RGBA,
    pub grid: gdk::RGBA,
    pub text: gdk::RGBA,
    pub muted_text: gdk::RGBA,
    pub wait_zone_fill: gdk::RGBA,
    pub wait_zone_hatch: gdk::RGBA,
    pub first_sol_marker: gdk::RGBA,
    pub primal_stroke: gdk::RGBA,
    pub dual_stroke: gdk::RGBA,
    pub gap_fill: gdk::RGBA,
    pub optimal_stroke: gdk::RGBA,
    pub optimal_badge_bg: gdk::RGBA,
    pub optimal_badge_fg: gdk::RGBA,
    pub crosshair: gdk::RGBA,
}

impl ChartColorScheme {
    /// Build a theme-aware palette from `is_dark` and normalized `accent_rgb` in `[0.0, 1.0]`.
    pub fn for_theme(is_dark: bool, accent_rgb: (f32, f32, f32)) -> Self {
        let ar = accent_rgb.0.clamp(0.0, 1.0);
        let ag = accent_rgb.1.clamp(0.0, 1.0);
        let ab = accent_rgb.2.clamp(0.0, 1.0);

        if is_dark {
            Self {
                surface: rgba_u8(36, 36, 40, 1.0),
                plot_bg: rgba_u8(30, 31, 36, 1.0),
                border: rgba_u8(255, 255, 255, 0.16),
                grid: rgba_u8(255, 255, 255, 0.08),
                text: rgba_u8(236, 238, 244, 0.90),
                muted_text: rgba_u8(210, 214, 224, 0.62),
                wait_zone_fill: rgba_u8(255, 255, 255, 0.04),
                wait_zone_hatch: rgba_u8(255, 255, 255, 0.07),
                first_sol_marker: rgba_u8(255, 255, 255, 0.28),
                primal_stroke: gdk::RGBA::new(ar, ag, ab, 1.0),
                dual_stroke: rgba_u8(51, 209, 122, 0.95),
                gap_fill: gdk::RGBA::new(ar, ag, ab, 0.14),
                optimal_stroke: rgba_u8(51, 209, 122, 1.0),
                optimal_badge_bg: rgba_u8(38, 162, 105, 0.26),
                optimal_badge_fg: rgba_u8(143, 240, 164, 1.0),
                crosshair: rgba_u8(255, 255, 255, 0.32),
            }
        } else {
            Self {
                surface: rgba_u8(252, 252, 254, 1.0),
                plot_bg: rgba_u8(247, 248, 251, 1.0),
                border: rgba_u8(30, 34, 46, 0.18),
                grid: rgba_u8(30, 34, 46, 0.09),
                text: rgba_u8(34, 38, 48, 0.90),
                muted_text: rgba_u8(60, 66, 80, 0.68),
                wait_zone_fill: rgba_u8(30, 34, 46, 0.045),
                wait_zone_hatch: rgba_u8(30, 34, 46, 0.075),
                first_sol_marker: rgba_u8(30, 34, 46, 0.30),
                primal_stroke: gdk::RGBA::new(ar, ag, ab, 1.0),
                dual_stroke: rgba_u8(38, 162, 105, 0.95),
                gap_fill: gdk::RGBA::new(ar, ag, ab, 0.11),
                optimal_stroke: rgba_u8(38, 162, 105, 1.0),
                optimal_badge_bg: rgba_u8(38, 162, 105, 0.16),
                optimal_badge_fg: rgba_u8(22, 114, 72, 1.0),
                crosshair: rgba_u8(30, 34, 46, 0.32),
            }
        }
    }

    /// Derive the active palette from Adwaita's [`adw::StyleManager::default`].
    pub fn from_style_manager() -> Self {
        let style_manager = adw::StyleManager::default();
        let is_dark = style_manager.is_dark();
        let accent_rgba = style_manager.accent_color_rgba();
        let accent_rgb = if accent_rgba.alpha() > 0.01 {
            (
                accent_rgba.red().clamp(0.0, 1.0),
                accent_rgba.green().clamp(0.0, 1.0),
                accent_rgba.blue().clamp(0.0, 1.0),
            )
        } else if is_dark {
            (120.0 / 255.0, 174.0 / 255.0, 237.0 / 255.0)
        } else {
            (53.0 / 255.0, 132.0 / 255.0, 228.0 / 255.0)
        };
        Self::for_theme(is_dark, accent_rgb)
    }
}

// ---------------------------------------------------------------------------
// Cairo vector helpers
// ---------------------------------------------------------------------------

/// Stroke a step-function curve over `[vp.x_min_ms, t_end]`, extended horizontally to `t_end`.
fn stroke_step_curve(cr: &cairo::Context, vp: &ChartViewport, points: &[TimePoint], t_end: u64) {
    if points.is_empty() || t_end < vp.x_min_ms {
        return;
    }
    let idx = points.partition_point(|p| p.t_ms <= vp.x_min_ms);
    let (mut prev_y, mut last_t, rest) = if idx > 0 {
        let y = vp.value_to_y_clamped(points[idx - 1].value);
        cr.move_to(vp.time_to_x(vp.x_min_ms), y);
        (y, vp.x_min_ms, &points[idx..])
    } else {
        let first = points[0];
        if first.t_ms > t_end {
            return;
        }
        let y = vp.value_to_y_clamped(first.value);
        cr.move_to(vp.time_to_x(first.t_ms), y);
        (y, first.t_ms, &points[1..])
    };
    for pt in rest {
        if pt.t_ms > t_end {
            break;
        }
        let x = vp.time_to_x(pt.t_ms);
        let y = vp.value_to_y_clamped(pt.value);
        cr.line_to(x, prev_y);
        cr.line_to(x, y);
        prev_y = y;
        last_t = pt.t_ms;
    }
    if t_end > last_t {
        cr.line_to(vp.time_to_x(t_end), prev_y);
    }
    let _ = cr.stroke();
}

/// Draw a rounded pill rectangle path in Cairo.
fn rounded_rect_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
    let deg = std::f64::consts::FRAC_PI_2;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -deg, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, deg);
    cr.arc(x + r, y + h - r, r, deg, std::f64::consts::PI);
    cr.arc(x + r, y + r, r, std::f64::consts::PI, 3.0 * deg);
    cr.close_path();
}

/// Draw a filled dot at `(cx, cy)` with radius `r`.
fn fill_dot(cr: &cairo::Context, cx: f64, cy: f64, r: f64, color: gdk::RGBA) {
    set_rgba(cr, color);
    cr.new_sub_path();
    cr.arc(cx, cy, r, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
}

// ---------------------------------------------------------------------------
// GTK4 Widget (`ConvergenceChart`)
// ---------------------------------------------------------------------------

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct ConvergenceChart {
        pub(super) series: RefCell<ConvergenceSeries>,
        pub(super) scale_mode: Cell<ScaleMode>,
        pub(super) compact: Cell<bool>,
        pub(super) hover_pos: Cell<Option<(f64, f64)>>,
        pub(super) style_handlers: RefCell<Vec<glib::SignalHandlerId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ConvergenceChart {
        const NAME: &'static str = "CollomatiqueConvergenceChart";
        type Type = super::ConvergenceChart;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for ConvergenceChart {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_hexpand(true);
            obj.set_vexpand(true);
            obj.set_overflow(gtk::Overflow::Hidden);
            obj.set_has_tooltip(true);

            let style_manager = adw::StyleManager::default();
            {
                let obj_weak = obj.downgrade();
                let h_dark = style_manager.connect_dark_notify(move |_| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.queue_draw();
                    }
                });
                let obj_weak = obj.downgrade();
                let h_accent = style_manager.connect_accent_color_notify(move |_| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.queue_draw();
                    }
                });
                let mut handlers = self.style_handlers.borrow_mut();
                handlers.push(h_dark);
                handlers.push(h_accent);
            }

            let motion = gtk::EventControllerMotion::new();
            {
                let obj_weak = obj.downgrade();
                motion.connect_motion(move |_, x, y| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.handle_motion(x, y);
                    }
                });
            }
            {
                let obj_weak = obj.downgrade();
                motion.connect_leave(move |_| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.handle_leave();
                    }
                });
            }
            obj.add_controller(motion);

            obj.connect_query_tooltip(|widget, x, y, _keyboard_mode, tooltip| {
                widget.handle_query_tooltip(x as f64, y as f64, tooltip)
            });
        }

        fn dispose(&self) {
            let style_manager = adw::StyleManager::default();
            for handler in self.style_handlers.borrow_mut().drain(..) {
                style_manager.disconnect(handler);
            }
        }
    }

    impl WidgetImpl for ConvergenceChart {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            if self.compact.get() {
                match orientation {
                    gtk::Orientation::Horizontal => (84, 132, -1, -1),
                    gtk::Orientation::Vertical => (52, 62, -1, -1),
                    _ => (0, 0, -1, -1),
                }
            } else {
                match orientation {
                    gtk::Orientation::Horizontal => (280, 420, -1, -1),
                    gtk::Orientation::Vertical => (170, 230, -1, -1),
                    _ => (0, 0, -1, -1),
                }
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw_snapshot(snapshot);
        }
    }
}

glib::wrapper! {
    /// Lightweight vector convergence chart widget showing primal objective and
    /// Exact-solver (CoinCBC / HiGHS) dual lower bound over elapsed solve time.
    pub struct ConvergenceChart(ObjectSubclass<imp::ConvergenceChart>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for ConvergenceChart {
    fn default() -> Self {
        Self::new()
    }
}

impl ConvergenceChart {
    /// Create a new empty [`ConvergenceChart`].
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Create a compact sparkline [`ConvergenceChart`] tailored for the dashboard
    /// thumbnail tab (no axes, labels, legend, or hover tooltips).
    pub fn new_compact() -> Self {
        let widget = Self::new();
        widget.imp().compact.set(true);
        widget.set_has_tooltip(false);
        widget
    }

    /// Switch the vertical auto-scaling strategy and redraw immediately if changed.
    pub fn set_scale_mode(&self, mode: ScaleMode) {
        let imp = self.imp();
        if imp.scale_mode.get() != mode {
            imp.scale_mode.set(mode);
            self.queue_draw();
        }
    }

    /// Return the currently active [`ScaleMode`].
    pub fn scale_mode(&self) -> ScaleMode {
        self.imp().scale_mode.get()
    }

    /// Mutate the underlying [`ConvergenceSeries`] in place and schedule a redraw.
    pub fn update_series(&self, update: impl FnOnce(&mut ConvergenceSeries)) {
        {
            let mut series = self.imp().series.borrow_mut();
            update(&mut series);
        }
        self.queue_draw();
    }

    /// Replace the underlying [`ConvergenceSeries`] and schedule a redraw.
    pub fn set_series(&self, series: ConvergenceSeries) {
        *self.imp().series.borrow_mut() = series;
        self.queue_draw();
    }

    /// Advance the solve elapsed clock and redraw if it increased.
    pub fn set_elapsed_ms(&self, t_ms: u64) {
        let changed = {
            let mut series = self.imp().series.borrow_mut();
            let prev = series.elapsed_ms;
            series.set_elapsed_ms(t_ms);
            series.elapsed_ms != prev
        };
        if changed {
            self.queue_draw();
        }
    }

    /// Clear all recorded convergence data and hover state, and schedule a redraw.
    pub fn clear(&self) {
        let imp = self.imp();
        imp.series.borrow_mut().clear();
        imp.hover_pos.set(None);
        self.queue_draw();
    }

    fn handle_motion(&self, x: f64, y: f64) {
        if self.imp().compact.get() {
            return;
        }
        self.imp().hover_pos.set(Some((x, y)));
        self.queue_draw();
    }

    fn handle_leave(&self) {
        if self.imp().compact.get() {
            return;
        }
        if self.imp().hover_pos.replace(None).is_some() {
            self.queue_draw();
        }
    }

    fn handle_query_tooltip(&self, x: f64, y: f64, tooltip: &gtk::Tooltip) -> bool {
        let imp = self.imp();
        if imp.compact.get() {
            return false;
        }
        let series = imp.series.borrow();
        let scale_mode = imp.scale_mode.get();
        let Some(vp) = compute_viewport(
            self.width() as f64,
            self.height() as f64,
            &series,
            scale_mode,
        ) else {
            return false;
        };
        let Some(text) = format_chart_tooltip(&vp, &series, x, y) else {
            return false;
        };
        tooltip.set_text(Some(&text));
        true
    }

    fn make_fonts(
        &self,
    ) -> (
        pango::FontDescription,
        pango::FontDescription,
        pango::FontDescription,
    ) {
        let mut base = self.pango_context().font_description().unwrap_or_else(|| {
            let mut d = pango::FontDescription::new();
            d.set_family("Sans");
            d.set_size(10 * pango::SCALE);
            d
        });
        if base.size() <= 0 {
            base.set_size(10 * pango::SCALE);
        }
        let base_size = base.size() as f64;

        let mut small = base.clone();
        small.set_size((base_size * 0.80).round().max(7.0 * pango::SCALE as f64) as i32);

        let mut badge = small.clone();
        badge.set_weight(pango::Weight::Semibold);

        let mut empty_msg = base;
        empty_msg.set_size((base_size * 0.92).round().max(8.0 * pango::SCALE as f64) as i32);

        (small, badge, empty_msg)
    }

    fn make_text_layout(&self, text: &str, font: &pango::FontDescription) -> pango::Layout {
        let layout = self.create_pango_layout(Some(text));
        layout.set_font_description(Some(font));
        layout.set_single_paragraph_mode(true);
        layout
    }

    fn draw_compact_snapshot(
        &self,
        snapshot: &gtk::Snapshot,
        width: f64,
        height: f64,
        scheme: &ChartColorScheme,
    ) {
        let imp = self.imp();
        let series = imp.series.borrow();
        let scale_mode = imp.scale_mode.get();

        let Some(vp) = compute_compact_viewport(width, height, &series, scale_mode) else {
            return;
        };

        let primal_color = if series.proven_optimal {
            scheme.optimal_stroke
        } else {
            scheme.primal_stroke
        };

        let cr = snapshot.append_cairo(&graphene::Rect::new(0.0, 0.0, width as f32, height as f32));

        set_rgba(&cr, scheme.plot_bg);
        cr.rectangle(vp.plot_x, vp.plot_y, vp.plot_w, vp.plot_h);
        let _ = cr.fill();

        let _ = cr.save();
        cr.rectangle(vp.plot_x, vp.plot_y, vp.plot_w, vp.plot_h);
        cr.clip();

        if !series.is_empty() {
            let t_end_all = series
                .elapsed_ms
                .max(series.primal.last().map(|p| p.t_ms).unwrap_or(0))
                .max(series.dual.last().map(|d| d.t_ms).unwrap_or(0));

            // Subtle wait zone [0, t_1st] shading
            let wait_end_ms = series.first_solution_ms.unwrap_or(t_end_all);
            if wait_end_ms > vp.x_min_ms {
                let wait_w = (vp.time_to_x(wait_end_ms) - vp.plot_x).max(0.0);
                if wait_w > 0.5 {
                    set_rgba(&cr, scheme.wait_zone_fill);
                    cr.rectangle(vp.plot_x, vp.plot_y, wait_w, vp.plot_h);
                    let _ = cr.fill();
                }
            }

            // Primal-dual gap fill
            let gap_segments = compute_gap_segments(&series, vp.x_min_ms, t_end_all);
            if !gap_segments.is_empty() {
                set_rgba(&cr, scheme.gap_fill);
                let first_seg = gap_segments[0];
                cr.move_to(
                    vp.time_to_x(first_seg.t0),
                    vp.value_to_y_clamped(first_seg.upper),
                );
                for seg in &gap_segments {
                    let y_u = vp.value_to_y_clamped(seg.upper);
                    cr.line_to(vp.time_to_x(seg.t0), y_u);
                    cr.line_to(vp.time_to_x(seg.t1), y_u);
                }
                for seg in gap_segments.iter().rev() {
                    let y_l = vp.value_to_y_clamped(seg.lower);
                    cr.line_to(vp.time_to_x(seg.t1), y_l);
                    cr.line_to(vp.time_to_x(seg.t0), y_l);
                }
                cr.close_path();
                let _ = cr.fill();
            }

            // Dashed dual step curve
            if !series.dual.is_empty() {
                set_rgba(&cr, scheme.dual_stroke);
                cr.set_line_width(1.25);
                cr.set_dash(&[3.0, 2.5], 0.0);
                stroke_step_curve(&cr, &vp, &series.dual, t_end_all);
                cr.set_dash(&[], 0.0);
            }

            // Solid primal step curve + live endpoint dot
            if !series.primal.is_empty() {
                set_rgba(&cr, primal_color);
                cr.set_line_width(1.75);
                stroke_step_curve(&cr, &vp, &series.primal, t_end_all);

                if let Some(last) = series.primal.last() {
                    let dot_t = t_end_all.max(last.t_ms);
                    if dot_t >= vp.x_min_ms && dot_t <= vp.x_max_ms {
                        fill_dot(
                            &cr,
                            vp.time_to_x(dot_t),
                            vp.value_to_y_clamped(last.value),
                            2.2,
                            primal_color,
                        );
                    }
                }
            }
        }

        let _ = cr.restore();
    }

    fn draw_snapshot(&self, snapshot: &gtk::Snapshot) {
        let width = self.width() as f64;
        let height = self.height() as f64;
        if width <= 0.0 || height <= 0.0 {
            return;
        }

        let scheme = ChartColorScheme::from_style_manager();
        snapshot.append_color(
            &scheme.surface,
            &graphene::Rect::new(0.0, 0.0, width as f32, height as f32),
        );

        let imp = self.imp();
        if imp.compact.get() {
            self.draw_compact_snapshot(snapshot, width, height, &scheme);
            return;
        }
        let series = imp.series.borrow();
        let scale_mode = imp.scale_mode.get();
        let hover_pos = imp.hover_pos.get();

        let Some(vp) = compute_viewport(width, height, &series, scale_mode) else {
            return;
        };

        let (small_font, badge_font, empty_font) = self.make_fonts();

        let y_ticks = if series.is_empty() {
            Vec::new()
        } else {
            compute_nice_ticks(vp.y_lo, vp.y_hi, 5)
        };
        let x_ticks = compute_time_ticks(vp.x_min_ms, vp.x_max_ms, 5);

        let primal_color = if series.proven_optimal {
            scheme.optimal_stroke
        } else {
            scheme.primal_stroke
        };

        // Pre-measure legend and badge Pango layouts so Cairo swatches/pills align exactly.
        let show_dual_legend = !series.dual.is_empty();
        let primal_legend_layout = self.make_text_layout("Meilleur score", &small_font);
        let (primal_leg_w, primal_leg_h) = primal_legend_layout.pixel_size();
        let dual_legend_layout =
            show_dual_legend.then(|| self.make_text_layout("Borne duale", &small_font));
        let (dual_leg_w, dual_leg_h) = dual_legend_layout
            .as_ref()
            .map(|l| l.pixel_size())
            .unwrap_or((0, 0));

        let swatch_w = 14.0_f64;
        let swatch_gap = 5.0_f64;
        let legend_item_gap = 14.0_f64;
        let legend_right = vp.plot_x + vp.plot_w;
        let legend_center_y = MARGIN_TOP * 0.5;

        // Place dual legend rightmost (when visible), primal legend to its left.
        let (dual_swatch_x, dual_text_x, primal_swatch_x, primal_text_x) = if show_dual_legend {
            let d_text_x = legend_right - dual_leg_w as f64;
            let d_swatch_x = d_text_x - swatch_gap - swatch_w;
            let p_text_x = d_swatch_x - legend_item_gap - primal_leg_w as f64;
            let p_swatch_x = p_text_x - swatch_gap - swatch_w;
            (Some(d_swatch_x), Some(d_text_x), p_swatch_x, p_text_x)
        } else {
            let p_text_x = legend_right - primal_leg_w as f64;
            let p_swatch_x = p_text_x - swatch_gap - swatch_w;
            (None, None, p_swatch_x, p_text_x)
        };

        let optimal_badge = (!series.is_empty() && series.proven_optimal).then(|| {
            let layout = self.make_text_layout("Optimal", &badge_font);
            let (tw, th) = layout.pixel_size();
            let pad_x = 7.0;
            let pad_y = 2.5;
            let bw = tw as f64 + 2.0 * pad_x;
            let bh = th as f64 + 2.0 * pad_y;
            let bx = (vp.plot_x + vp.plot_w - bw - 6.0).max(vp.plot_x + 6.0);
            let by = vp.plot_y + 6.0;
            (layout, bx, by, bw, bh, pad_x, pad_y)
        });

        // -------------------------------------------------------------------
        // 1. Cairo vector pass
        // -------------------------------------------------------------------
        {
            let cr =
                snapshot.append_cairo(&graphene::Rect::new(0.0, 0.0, width as f32, height as f32));

            // Plot background
            set_rgba(&cr, scheme.plot_bg);
            cr.rectangle(vp.plot_x, vp.plot_y, vp.plot_w, vp.plot_h);
            let _ = cr.fill();

            // Gridlines
            set_rgba(&cr, scheme.grid);
            cr.set_line_width(1.0);
            for &val in &y_ticks {
                let y = vp.value_to_y(val).round() + 0.5;
                if y >= vp.plot_y && y <= vp.plot_y + vp.plot_h {
                    cr.move_to(vp.plot_x, y);
                    cr.line_to(vp.plot_x + vp.plot_w, y);
                    let _ = cr.stroke();
                }
            }
            for &t_ms in &x_ticks {
                if t_ms <= vp.x_min_ms {
                    continue;
                }
                let x = vp.time_to_x(t_ms).round() + 0.5;
                if x > vp.plot_x && x < vp.plot_x + vp.plot_w {
                    cr.move_to(x, vp.plot_y);
                    cr.line_to(x, vp.plot_y + vp.plot_h);
                    let _ = cr.stroke();
                }
            }

            // Clipped plot geometry
            let _ = cr.save();
            cr.rectangle(vp.plot_x, vp.plot_y, vp.plot_w, vp.plot_h);
            cr.clip();

            if !series.is_empty() {
                let t_end_all = series
                    .elapsed_ms
                    .max(series.primal.last().map(|p| p.t_ms).unwrap_or(0))
                    .max(series.dual.last().map(|d| d.t_ms).unwrap_or(0));

                // Wait zone [0, t_1st] shading + diagonal hatching + marker (when visible)
                let wait_end_ms = series.first_solution_ms.unwrap_or(t_end_all);
                if wait_end_ms > vp.x_min_ms {
                    let x_end = vp.time_to_x(wait_end_ms);
                    let wait_w = (x_end - vp.plot_x).max(0.0);
                    if wait_w > 0.5 {
                        set_rgba(&cr, scheme.wait_zone_fill);
                        cr.rectangle(vp.plot_x, vp.plot_y, wait_w, vp.plot_h);
                        let _ = cr.fill();

                        let _ = cr.save();
                        cr.rectangle(vp.plot_x, vp.plot_y, wait_w, vp.plot_h);
                        cr.clip();
                        set_rgba(&cr, scheme.wait_zone_hatch);
                        cr.set_line_width(1.0);
                        let spacing = 10.0;
                        let mut offset = -vp.plot_h;
                        while offset < wait_w + vp.plot_h {
                            cr.move_to(vp.plot_x + offset, vp.plot_y + vp.plot_h);
                            cr.line_to(vp.plot_x + offset + vp.plot_h, vp.plot_y);
                            offset += spacing;
                        }
                        let _ = cr.stroke();
                        let _ = cr.restore();
                    }

                    if series
                        .first_solution_ms
                        .is_some_and(|t| t >= vp.x_min_ms && t <= vp.x_max_ms)
                    {
                        let mx = x_end.round() + 0.5;
                        set_rgba(&cr, scheme.first_sol_marker);
                        cr.set_line_width(1.0);
                        cr.set_dash(&[3.0, 3.0], 0.0);
                        cr.move_to(mx, vp.plot_y);
                        cr.line_to(mx, vp.plot_y + vp.plot_h);
                        let _ = cr.stroke();
                        cr.set_dash(&[], 0.0);
                    }
                }

                // Non-self-intersecting primal–dual gap fill polygon
                let gap_segments = compute_gap_segments(&series, vp.x_min_ms, t_end_all);
                if !gap_segments.is_empty() {
                    set_rgba(&cr, scheme.gap_fill);
                    let first_seg = gap_segments[0];
                    cr.move_to(
                        vp.time_to_x(first_seg.t0),
                        vp.value_to_y_clamped(first_seg.upper),
                    );
                    for seg in &gap_segments {
                        let y_u = vp.value_to_y_clamped(seg.upper);
                        cr.line_to(vp.time_to_x(seg.t0), y_u);
                        cr.line_to(vp.time_to_x(seg.t1), y_u);
                    }
                    for seg in gap_segments.iter().rev() {
                        let y_l = vp.value_to_y_clamped(seg.lower);
                        cr.line_to(vp.time_to_x(seg.t1), y_l);
                        cr.line_to(vp.time_to_x(seg.t0), y_l);
                    }
                    cr.close_path();
                    let _ = cr.fill();
                }

                // Dashed dual step curve (+ dot when a single point has zero horizontal span yet)
                if !series.dual.is_empty() {
                    set_rgba(&cr, scheme.dual_stroke);
                    cr.set_line_width(1.75);
                    cr.set_dash(&[5.0, 4.0], 0.0);
                    stroke_step_curve(&cr, &vp, &series.dual, t_end_all);
                    cr.set_dash(&[], 0.0);

                    if series.dual.len() == 1
                        && let Some(only) = series.dual.last()
                        && t_end_all <= only.t_ms
                        && only.t_ms >= vp.x_min_ms
                    {
                        let dy = vp.value_to_y(only.value);
                        if dy >= vp.plot_y - 4.0 && dy <= vp.plot_y + vp.plot_h + 4.0 {
                            fill_dot(&cr, vp.time_to_x(only.t_ms), dy, 3.0, scheme.dual_stroke);
                        }
                    }
                }

                // Solid primal step curve + start/end dots
                if !series.primal.is_empty() {
                    set_rgba(&cr, primal_color);
                    cr.set_line_width(2.0);
                    cr.set_line_join(cairo::LineJoin::Miter);
                    stroke_step_curve(&cr, &vp, &series.primal, t_end_all);

                    if let Some(first) = series.primal.first()
                        && first.t_ms >= vp.x_min_ms
                    {
                        let fy = vp.value_to_y(first.value);
                        if fy >= vp.plot_y - 4.0 && fy <= vp.plot_y + vp.plot_h + 4.0 {
                            fill_dot(&cr, vp.time_to_x(first.t_ms), fy, 3.0, primal_color);
                        }
                    }
                    if let Some(last) = series.primal.last() {
                        let end_t = t_end_all.max(last.t_ms);
                        let ly = vp.value_to_y_clamped(last.value);
                        fill_dot(&cr, vp.time_to_x(end_t), ly, 3.5, primal_color);
                    }
                }

                // Hover crosshair + active sample dots
                if let Some((hx, hy)) = hover_pos
                    && vp.contains_point(hx, hy)
                {
                    let hover_t = vp.x_to_time_ms(hx);
                    let cx = vp.time_to_x(hover_t).round() + 0.5;
                    set_rgba(&cr, scheme.crosshair);
                    cr.set_line_width(1.0);
                    cr.set_dash(&[3.0, 3.0], 0.0);
                    cr.move_to(cx, vp.plot_y);
                    cr.line_to(cx, vp.plot_y + vp.plot_h);
                    let _ = cr.stroke();
                    cr.set_dash(&[], 0.0);

                    let sample = series.sample_at_time_ms(hover_t);
                    if let Some(d) = sample.dual {
                        let dy = vp.value_to_y(d);
                        if dy >= vp.plot_y - 4.0 && dy <= vp.plot_y + vp.plot_h + 4.0 {
                            fill_dot(&cr, cx, dy, 3.5, scheme.dual_stroke);
                        }
                    }
                    if let Some(p) = sample.primal {
                        let py = vp.value_to_y(p);
                        if py >= vp.plot_y - 4.0 && py <= vp.plot_y + vp.plot_h + 4.0 {
                            fill_dot(&cr, cx, py, 4.0, primal_color);
                        }
                    }
                }

                // Optimal badge pill background (drawn clipped inside plot area)
                if let Some((_, bx, by, bw, bh, _, _)) = &optimal_badge {
                    set_rgba(&cr, scheme.optimal_badge_bg);
                    rounded_rect_path(&cr, *bx, *by, *bw, *bh, 4.0);
                    let _ = cr.fill();
                }
            }

            let _ = cr.restore();

            // Plot axis border
            set_rgba(&cr, scheme.border);
            cr.set_line_width(1.0);
            cr.rectangle(
                vp.plot_x + 0.5,
                vp.plot_y + 0.5,
                (vp.plot_w - 1.0).max(0.0),
                (vp.plot_h - 1.0).max(0.0),
            );
            let _ = cr.stroke();

            // Top-right legend swatches
            if primal_swatch_x >= vp.plot_x {
                set_rgba(&cr, primal_color);
                cr.set_line_width(2.0);
                let sy = legend_center_y.round() + 0.5;
                cr.move_to(primal_swatch_x, sy);
                cr.line_to(primal_swatch_x + swatch_w, sy);
                let _ = cr.stroke();
            }
            if let Some(d_swatch_x) = dual_swatch_x
                && d_swatch_x >= vp.plot_x
            {
                set_rgba(&cr, scheme.dual_stroke);
                cr.set_line_width(1.75);
                cr.set_dash(&[4.0, 3.0], 0.0);
                let sy = legend_center_y.round() + 0.5;
                cr.move_to(d_swatch_x, sy);
                cr.line_to(d_swatch_x + swatch_w, sy);
                let _ = cr.stroke();
                cr.set_dash(&[], 0.0);
            }
        }

        // -------------------------------------------------------------------
        // 2. Pango text pass (ZERO pangocairo)
        // -------------------------------------------------------------------

        // Y-axis tick labels (right-aligned in [2.0, MARGIN_LEFT - 6.0], skipping overlaps).
        // `y_ticks` is sorted ascending in value (bottom to top on screen), so track `last_y_top`.
        let mut last_y_top = f64::INFINITY;
        for &val in &y_ticks {
            let label = format_axis_score(val);
            let layout = self.make_text_layout(&label, &small_font);
            let (tw, th) = layout.pixel_size();
            let raw_y = vp.value_to_y(val) - (th as f64) * 0.5;
            let min_ty = vp.plot_y - 4.0;
            let max_ty = (vp.plot_y + vp.plot_h - th as f64 + 4.0).max(min_ty);
            let ty = raw_y.clamp(min_ty, max_ty);
            if ty + th as f64 + 2.0 > last_y_top {
                continue;
            }
            let tx = (vp.plot_x - 6.0 - tw as f64).max(2.0);
            snapshot.save();
            snapshot.translate(&graphene::Point::new(tx as f32, ty as f32));
            snapshot.append_layout(&layout, &scheme.muted_text);
            snapshot.restore();
            last_y_top = ty;
        }

        // X-axis tick labels (clamped horizontally inside widget bounds, skipping overlaps)
        let mut last_x_right = f64::NEG_INFINITY;
        for &t_ms in &x_ticks {
            let label = format_time_label(t_ms);
            let layout = self.make_text_layout(&label, &small_font);
            let (tw, _th) = layout.pixel_size();
            let center_x = vp.time_to_x(t_ms);
            let max_tx = (width - 4.0 - tw as f64).max(4.0);
            let tx = (center_x - tw as f64 * 0.5).clamp(4.0, max_tx);
            if tx < last_x_right + 6.0 {
                continue;
            }
            let ty = vp.plot_y + vp.plot_h + 4.0;
            snapshot.save();
            snapshot.translate(&graphene::Point::new(tx as f32, ty as f32));
            snapshot.append_layout(&layout, &scheme.muted_text);
            snapshot.restore();
            last_x_right = tx + tw as f64;
        }

        // Top-right legend labels
        if primal_swatch_x >= vp.plot_x {
            let ty = (legend_center_y - primal_leg_h as f64 * 0.5).max(1.0);
            snapshot.save();
            snapshot.translate(&graphene::Point::new(primal_text_x as f32, ty as f32));
            snapshot.append_layout(&primal_legend_layout, &scheme.text);
            snapshot.restore();
        }
        if let (Some(layout), Some(d_text_x), Some(d_swatch_x)) =
            (dual_legend_layout, dual_text_x, dual_swatch_x)
            && d_swatch_x >= vp.plot_x
        {
            let ty = (legend_center_y - dual_leg_h as f64 * 0.5).max(1.0);
            snapshot.save();
            snapshot.translate(&graphene::Point::new(d_text_x as f32, ty as f32));
            snapshot.append_layout(&layout, &scheme.text);
            snapshot.restore();
        }

        // Optimal badge (clipped to plot rect like its pill background)
        if let Some((layout, bx, by, _, _, pad_x, pad_y)) = optimal_badge {
            snapshot.push_clip(&graphene::Rect::new(
                vp.plot_x as f32,
                vp.plot_y as f32,
                vp.plot_w as f32,
                vp.plot_h as f32,
            ));
            snapshot.save();
            snapshot.translate(&graphene::Point::new(
                (bx + pad_x) as f32,
                (by + pad_y) as f32,
            ));
            snapshot.append_layout(&layout, &scheme.optimal_badge_fg);
            snapshot.restore();
            snapshot.pop();
        }

        // Centered empty-state message
        if series.is_empty() {
            let msg = if series.finished {
                "Aucune solution trouvée"
            } else {
                "En attente de la première solution…"
            };
            let layout = self.make_text_layout(msg, &empty_font);
            layout.set_alignment(pango::Alignment::Center);
            let max_text_w = (vp.plot_w - 16.0).max(40.0);
            layout.set_width((max_text_w * pango::SCALE as f64).round() as i32);
            layout.set_ellipsize(pango::EllipsizeMode::End);
            let (_tw, th) = layout.pixel_size();
            let tx = vp.plot_x + (vp.plot_w - max_text_w) * 0.5;
            let ty = vp.plot_y + (vp.plot_h - th as f64) * 0.5;
            snapshot.save();
            snapshot.translate(&graphene::Point::new(tx as f32, ty as f32));
            snapshot.append_layout(&layout, &scheme.muted_text);
            snapshot.restore();
        }
    }
}

// ---------------------------------------------------------------------------
// Headless unit tests (zero GTK display server required)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_series_viewport_and_tooltip() {
        let mut s = ConvergenceSeries::new();
        assert!(s.is_empty());
        assert_eq!(s.first_solution_ms, None);
        assert_eq!(s.elapsed_ms, 0);

        // Too-small dimensions return None cleanly.
        assert!(compute_viewport(40.0, 40.0, &s, ScaleMode::Global).is_none());
        assert!(compute_viewport(f64::NAN, 200.0, &s, ScaleMode::Global).is_none());

        // Empty at t = 0 -> X axis spans [0, MIN_X_SPAN_MS].
        let vp0 =
            compute_viewport(420.0, 230.0, &s, ScaleMode::Global).expect("valid viewport at t=0");
        assert_eq!(vp0.x_min_ms, 0);
        assert_eq!(vp0.x_max_ms, MIN_X_SPAN_MS);
        assert!(vp0.y_hi > vp0.y_lo);

        // Empty at t = 5_000 ms (< LOCAL_WINDOW_MS) -> X axis spans [0, 5_000].
        s.set_elapsed_ms(5_000);
        let vp5 =
            compute_viewport(420.0, 230.0, &s, ScaleMode::Local).expect("valid viewport at t=5s");
        assert_eq!(vp5.x_min_ms, 0);
        assert_eq!(vp5.x_max_ms, 5_000);

        // Tooltip outside plot returns None.
        assert!(format_chart_tooltip(&vp5, &s, 2.0, 2.0).is_none());

        // Tooltip inside plot reports timestamp and "Aucune solution".
        let mid_x = vp5.time_to_x(2_500);
        let mid_y = vp5.plot_y + vp5.plot_h * 0.5;
        let tip = format_chart_tooltip(&vp5, &s, mid_x, mid_y)
            .expect("tooltip inside plot should be Some");
        assert!(tip.contains("t = 2,5 s"), "unexpected tooltip: {tip}");
        assert!(tip.contains("Aucune solution"), "unexpected tooltip: {tip}");
    }

    #[test]
    fn single_primal_point_and_step_lookup() {
        let mut s = ConvergenceSeries::new();
        s.push_primal(1_200, 4_250.0);
        s.set_elapsed_ms(9_000);

        assert!(!s.is_empty());
        assert_eq!(s.first_solution_ms, Some(1_200));
        assert_eq!(s.primal.len(), 1);
        assert_eq!(ConvergenceSeries::value_at(&s.primal, 0), None);
        assert_eq!(ConvergenceSeries::value_at(&s.primal, 500), None);
        assert_eq!(ConvergenceSeries::value_at(&s.primal, 1_199), None);
        assert_eq!(ConvergenceSeries::value_at(&s.primal, 1_200), Some(4_250.0));
        assert_eq!(ConvergenceSeries::value_at(&s.primal, 9_000), Some(4_250.0));

        let vp = compute_viewport(420.0, 230.0, &s, ScaleMode::Global).unwrap();
        assert_eq!(vp.x_min_ms, 0);
        assert_eq!(vp.x_max_ms, 9_000);
        // Zero-span guard ensures non-degenerate vertical span around 4_250.0.
        assert!(vp.y_lo < 4_250.0 && vp.y_hi > 4_250.0);
        assert!((vp.y_hi - vp.y_lo) >= 2.0);

        // Coordinate round-trip inside plot.
        let x1200 = vp.time_to_x(1_200);
        let t_back = vp.x_to_time_ms(x1200);
        assert!((t_back as i64 - 1_200).abs() <= 1);

        // Tooltip before t_1st vs after t_1st.
        let tip_before = format_chart_tooltip(&vp, &s, vp.time_to_x(500), vp.plot_y + 10.0)
            .expect("before t_1st tooltip");
        assert!(tip_before.contains("Aucune solution"));
        let tip_after = format_chart_tooltip(&vp, &s, vp.time_to_x(5_000), vp.plot_y + 10.0)
            .expect("after t_1st tooltip");
        assert!(tip_after.contains("Meilleur score : 4\u{202f}250,0"));
    }

    #[test]
    fn sentinel_nan_inf_filtering_and_monotonicity() {
        let mut s = ConvergenceSeries::new();

        // Non-finite primal values are ignored and do not set first_solution_ms.
        s.push_primal(100, f64::NAN);
        s.push_primal(150, f64::INFINITY);
        s.push_primal(200, f64::NEG_INFINITY);
        assert!(s.primal.is_empty());
        assert_eq!(s.first_solution_ms, None);

        // Sentinel & non-finite dual values are ignored.
        s.push_dual(100, -1e50);
        s.push_dual(150, 1e50);
        s.push_dual(200, DUAL_BOUND_SENTINEL_LIMIT);
        s.push_dual(250, -DUAL_BOUND_SENTINEL_LIMIT);
        s.push_dual(300, f64::NAN);
        s.push_dual(350, f64::NEG_INFINITY);
        assert!(s.dual.is_empty());

        // Primal monotonicity, -0.0 sanitization, same-timestamp & out-of-order coalescing.
        s.push_primal(500, 100.0);
        s.push_primal(500, 120.0); // worse at same timestamp -> ignored
        s.push_primal(500, 90.0); // better at same timestamp -> replaces
        s.push_primal(400, 80.0); // out-of-order t_ms clamped to 500 -> coalesced to min
        assert_eq!(
            s.primal,
            vec![TimePoint {
                t_ms: 500,
                value: 80.0
            }]
        );
        assert_eq!(s.first_solution_ms, Some(500));

        // Non-improving or negligible improvement ignored.
        s.push_primal(600, 80.0);
        s.push_primal(700, 85.0);
        s.push_primal(800, 80.0 - 1e-12);
        assert_eq!(s.primal.len(), 1);

        // Genuine improvement to -0.0 is sanitized to +0.0.
        s.push_primal(900, -0.0);
        assert_eq!(s.primal.len(), 2);
        assert_eq!(s.primal[1].value, 0.0);
        assert!(s.primal[1].value.is_sign_positive());

        // Dual monotonicity, same-timestamp & out-of-order coalescing, -0.0 sanitization.
        s.push_dual(600, -10.0);
        s.push_dual(600, -20.0); // worse at same timestamp -> ignored
        s.push_dual(600, -5.0); // better at same timestamp -> replaces
        s.push_dual(550, -2.0); // out-of-order clamped to 600 -> coalesced to max
        assert_eq!(
            s.dual,
            vec![TimePoint {
                t_ms: 600,
                value: -2.0
            }]
        );

        s.push_dual(700, -3.0); // regression ignored
        s.push_dual(750, -2.0 + 1e-12); // negligible ignored
        assert_eq!(s.dual.len(), 1);

        s.push_dual(850, -0.0);
        assert_eq!(s.dual.len(), 2);
        assert_eq!(s.dual[1].value, 0.0);
        assert!(s.dual[1].value.is_sign_positive());
    }

    #[test]
    fn decimation_stress_35k_points_preserves_first_and_tail() {
        let mut s = ConvergenceSeries::new();
        let total: usize = 35_000;
        let first_t = 350u64;
        let first_primal = 100_000.0;
        let first_dual = 1_000.0;

        for i in 0..total {
            let t = first_t + (i as u64) * 10;
            let p_val = first_primal - (i as f64) * 2.0;
            let d_val = first_dual + (i as f64) * 0.5;
            s.push_primal(t, p_val);
            s.push_dual(t, d_val);
        }

        assert!(s.primal.len() <= MAX_POINTS_PER_SERIES);
        assert!(s.dual.len() <= MAX_POINTS_PER_SERIES);
        assert!(s.primal.len() > RECENT_TAIL_PRESERVE);
        assert!(s.dual.len() > RECENT_TAIL_PRESERVE);

        // Point 0 preserved verbatim (exact t_1st and initial score).
        assert_eq!(s.first_solution_ms, Some(first_t));
        assert_eq!(
            s.primal[0],
            TimePoint {
                t_ms: first_t,
                value: first_primal
            }
        );
        assert_eq!(
            s.dual[0],
            TimePoint {
                t_ms: first_t,
                value: first_dual
            }
        );

        // Last RECENT_TAIL_PRESERVE (256) points preserved verbatim.
        let p_tail = &s.primal[s.primal.len() - RECENT_TAIL_PRESERVE..];
        let d_tail = &s.dual[s.dual.len() - RECENT_TAIL_PRESERVE..];
        for k in 0..RECENT_TAIL_PRESERVE {
            let orig_idx = total - RECENT_TAIL_PRESERVE + k;
            let expected_t = first_t + (orig_idx as u64) * 10;
            assert_eq!(
                p_tail[k],
                TimePoint {
                    t_ms: expected_t,
                    value: first_primal - (orig_idx as f64) * 2.0,
                }
            );
            assert_eq!(
                d_tail[k],
                TimePoint {
                    t_ms: expected_t,
                    value: first_dual + (orig_idx as f64) * 0.5,
                }
            );
        }

        // Strict timestamp ordering and value monotonicity preserved everywhere.
        for pair in s.primal.windows(2) {
            assert!(pair[0].t_ms < pair[1].t_ms);
            assert!(pair[0].value > pair[1].value);
        }
        for pair in s.dual.windows(2) {
            assert!(pair[0].t_ms < pair[1].t_ms);
            assert!(pair[0].value < pair[1].value);
        }
    }

    #[test]
    fn global_vs_local_sliding_window_with_initial_spike() {
        let mut s = ConvergenceSeries::new();
        // Early high-score spike well before the 5-minute sliding window.
        s.push_primal(200, 35_000.0);
        s.push_primal(10_000, 4_000.0);
        // Improvements inside the last 5 minutes ([300_000, 600_000]).
        s.push_primal(360_000, 3_850.0);
        s.push_primal(540_000, 3_790.0);
        s.push_dual(120_000, 3_500.0);
        s.push_dual(420_000, 3_620.0);
        s.set_elapsed_ms(600_000);

        let vp_global = compute_viewport(420.0, 230.0, &s, ScaleMode::Global).unwrap();
        let vp_local = compute_viewport(420.0, 230.0, &s, ScaleMode::Local).unwrap();

        // Global starts at t = 0 and encompasses the full 35_000 initial spike.
        assert_eq!(vp_global.x_min_ms, 0);
        assert_eq!(vp_global.x_max_ms, 600_000);
        assert!(vp_global.y_hi >= 35_000.0);
        assert!(vp_global.y_lo <= 3_500.0);

        // Local slides X to [300_000, 600_000] and auto-scales Y strictly to visible values
        // (primal active at 300_000 is 4_000, dual active at 300_000 is 3_500, plus 3_850/3_790/3_620).
        assert_eq!(vp_local.x_min_ms, 600_000 - LOCAL_WINDOW_MS);
        assert_eq!(vp_local.x_max_ms, 600_000);
        assert!(vp_local.y_lo <= 3_500.0 && vp_local.y_lo >= 3_300.0);
        assert!(vp_local.y_hi >= 4_000.0 && vp_local.y_hi <= 4_200.0);

        // Coordinate round-trip works over the sliding window.
        let x450 = vp_local.time_to_x(450_000);
        assert!((x450 - (vp_local.plot_x + vp_local.plot_w * 0.5)).abs() < 1e-6);
        assert!((vp_local.x_to_time_ms(x450) as i64 - 450_000).abs() <= 1);

        // Clamped Y coordinate stays safely inside Cairo's 24.8 fixed-point bounds.
        let extreme_y = vp_local.value_to_y_clamped(1e12);
        assert!(extreme_y.is_finite());
        assert!(extreme_y >= vp_local.plot_y - CAIRO_COORD_CLAMP_PAD - 1e-6);
        assert!(extreme_y <= vp_local.plot_y + vp_local.plot_h + CAIRO_COORD_CLAMP_PAD + 1e-6);

        // Gap segments clipped to the local window start at x_min_ms and satisfy upper >= lower.
        let segs_global = compute_gap_segments(&s, 0, 600_000);
        assert!(!segs_global.is_empty());
        assert_eq!(segs_global.first().unwrap().t0, 120_000);
        assert_eq!(segs_global.last().unwrap().t1, 600_000);

        let segs_local = compute_gap_segments(&s, vp_local.x_min_ms, 600_000);
        assert!(!segs_local.is_empty());
        assert_eq!(segs_local.first().unwrap().t0, vp_local.x_min_ms);
        assert_eq!(segs_local.last().unwrap().t1, 600_000);
        for seg in &segs_local {
            assert!(seg.t0 < seg.t1);
            assert!(seg.upper >= seg.lower);
        }
        for pair in segs_local.windows(2) {
            assert_eq!(pair[0].t1, pair[1].t0);
        }
    }

    #[test]
    fn cbc_only_dual_without_primal_and_non_positive_scores() {
        // Case 1: CbcOnly before first primal solution (only dual points present).
        let mut s_dual = ConvergenceSeries::new();
        s_dual.push_dual(400, 1_200.0);
        s_dual.push_dual(1_500, 1_450.0);
        s_dual.set_elapsed_ms(3_000);

        assert!(!s_dual.is_empty());
        assert_eq!(s_dual.first_solution_ms, None);
        let vp_dual = compute_viewport(420.0, 230.0, &s_dual, ScaleMode::Global).unwrap();
        assert!(vp_dual.y_lo <= 1_200.0 && vp_dual.y_hi >= 1_450.0);
        assert!(compute_gap_segments(&s_dual, 0, 3_000).is_empty());

        let tip = format_chart_tooltip(
            &vp_dual,
            &s_dual,
            vp_dual.time_to_x(2_000),
            vp_dual.plot_y + 10.0,
        )
        .expect("tooltip with dual only");
        assert!(tip.contains("Aucune solution"));
        assert!(tip.contains("Borne duale : 1\u{202f}450,0"));

        // Case 2: Zero score (single point at 0.0 -> non-degenerate vertical range).
        let mut s_zero = ConvergenceSeries::new();
        s_zero.push_primal(200, 0.0);
        s_zero.set_elapsed_ms(2_000);
        let vp_zero = compute_viewport(420.0, 230.0, &s_zero, ScaleMode::Global).unwrap();
        assert!(vp_zero.y_lo < 0.0 && vp_zero.y_hi > 0.0);

        // Case 3: Genuine negative scores must never be clamped to 0.0.
        let mut s_neg = ConvergenceSeries::new();
        s_neg.push_primal(300, -10.0);
        s_neg.push_primal(900, -50.0);
        s_neg.push_dual(600, -80.0);
        s_neg.set_elapsed_ms(2_000);
        let vp_neg = compute_viewport(420.0, 230.0, &s_neg, ScaleMode::Global).unwrap();
        assert!(
            vp_neg.y_lo < -80.0,
            "negative y_lo was cut off: {}",
            vp_neg.y_lo
        );
        assert!(vp_neg.y_hi > -10.0);

        let sample = s_neg.sample_at_time_ms(1_000);
        assert_eq!(sample.primal, Some(-50.0));
        assert_eq!(sample.dual, Some(-80.0));
        assert_eq!(sample.abs_gap, Some(30.0));
        assert!((sample.gap_pct.unwrap() - 60.0).abs() < 1e-9);
    }

    #[test]
    fn mark_optimal_aligns_dual_and_gap_zero() {
        let mut s = ConvergenceSeries::new();
        s.push_primal(500, 3_850.0);
        s.push_dual(800, 3_620.0);
        s.push_primal(1_200, 3_790.0);

        // Before optimality: positive gap.
        let pre = s.sample_at_time_ms(1_200);
        assert_eq!(pre.abs_gap, Some(170.0));
        assert!((pre.gap_pct.unwrap() - (170.0 / 3_790.0 * 100.0)).abs() < 1e-9);

        // Mark optimal aligns dual to 3_790.0 at t = 2_000.
        s.mark_optimal(2_000);
        assert!(s.proven_optimal);
        assert_eq!(s.elapsed_ms, 2_000);
        assert_eq!(s.dual.last().unwrap().t_ms, 2_000);
        assert_eq!(s.dual.last().unwrap().value, 3_790.0);

        let post = s.sample_at_time_ms(2_000);
        assert_eq!(post.primal, Some(3_790.0));
        assert_eq!(post.dual, Some(3_790.0));
        assert_eq!(post.abs_gap, Some(0.0));
        assert_eq!(post.gap_pct, Some(0.0));

        let vp = compute_viewport(420.0, 230.0, &s, ScaleMode::Global).unwrap();
        let tip = format_chart_tooltip(&vp, &s, vp.time_to_x(2_000), vp.plot_y + 10.0)
            .expect("optimal tooltip");
        assert!(tip.contains("écart 0,0 %"), "unexpected tooltip: {tip}");
        assert!(tip.contains("Optimum prouvé"), "unexpected tooltip: {tip}");

        // Also test optimal at primal == 0.0 with no prior dual points.
        let mut s0 = ConvergenceSeries::new();
        s0.push_primal(100, 0.0);
        s0.mark_optimal(500);
        let sample0 = s0.sample_at_time_ms(500);
        assert_eq!(sample0.primal, Some(0.0));
        assert_eq!(sample0.dual, Some(0.0));
        assert_eq!(sample0.abs_gap, Some(0.0));
        assert_eq!(sample0.gap_pct, Some(0.0));
    }

    #[test]
    fn nice_ticks_and_time_ticks_and_french_formatting() {
        // Nice Y ticks
        let ticks = compute_nice_ticks(3_460.0, 4_040.0, 5);
        assert!(ticks.len() >= 3 && ticks.len() <= 8, "ticks={ticks:?}");
        for pair in ticks.windows(2) {
            assert!(pair[0] < pair[1]);
        }
        assert!(ticks.iter().all(|&t| (3_459.0..=4_041.0).contains(&t)));

        // Nice Y ticks across zero sanitize -0.0.
        let sym = compute_nice_ticks(-1.0, 1.0, 5);
        assert!(sym.contains(&0.0));
        for &v in &sym {
            if v == 0.0 {
                assert!(v.is_sign_positive());
            }
        }
        assert!(compute_nice_ticks(10.0, 5.0, 5).is_empty());
        assert!(compute_nice_ticks(f64::NAN, 10.0, 5).is_empty());

        // Time ticks ladder from sub-second up to multi-hour runs, including sliding windows.
        assert_eq!(compute_time_ticks(0, 0, 5), vec![0]);
        assert_eq!(compute_time_ticks(0, 1_000, 5), vec![0, 500, 1_000]);
        let t60 = compute_time_ticks(0, 60_000, 5);
        assert_eq!(t60.first(), Some(&0));
        assert_eq!(t60.last(), Some(&60_000));
        let t_slide = compute_time_ticks(150_000, 450_000, 5);
        assert_eq!(t_slide, vec![180_000, 240_000, 300_000, 360_000, 420_000]);
        let t_hours = compute_time_ticks(0, 20 * 3_600_000, 5);
        assert_eq!(t_hours.first(), Some(&0));
        assert!(t_hours.len() >= 2 && t_hours.len() <= 10);
        assert!(t_hours.iter().all(|&t| t % 3_600_000 == 0));

        // French time labels.
        assert_eq!(format_time_label(0), "0 s");
        assert_eq!(format_time_label(100), "0,1 s");
        assert_eq!(format_time_label(500), "0,5 s");
        assert_eq!(format_time_label(250), "250 ms");
        assert_eq!(format_time_label(4_200), "4,2 s");
        assert_eq!(format_time_label(5_000), "5 s");
        assert_eq!(format_time_label(60_000), "1 min");
        assert_eq!(format_time_label(90_000), "1 min 30");
        assert_eq!(format_time_label(3_600_000), "1 h");
        assert_eq!(format_time_label(5_400_000), "1 h 30");
        // Saturating addition avoids overflow on u64::MAX.
        let max_time_label = format_time_label(u64::MAX);
        assert!(max_time_label.contains(" h"), "label={max_time_label}");

        // French score labels.
        assert_eq!(format_score_fr(0.0), "0,0");
        assert_eq!(format_score_fr(-0.0), "0,0");
        assert_eq!(format_score_fr(3_850.0), "3\u{202f}850,0");
        assert_eq!(format_score_fr(-12.34), "-12,3");
        assert_eq!(format_score_fr(1_234_567.89), "1\u{202f}234\u{202f}567,9");
        assert_eq!(format_score_fr(f64::NAN), "-");

        // Compact axis score labels (including >= 1e12 scientific guard).
        assert_eq!(format_axis_score(0.0), "0");
        assert_eq!(format_axis_score(-0.0), "0");
        assert_eq!(format_axis_score(3_800.0), "3\u{202f}800");
        assert_eq!(format_axis_score(35_000.0), "35 k");
        assert_eq!(format_axis_score(12_500.0), "12,5 k");
        assert_eq!(format_axis_score(1_500_000.0), "1,5 M");
        assert_eq!(format_axis_score(1e25), "1,0e25");
        assert_eq!(format_axis_score(-1e25), "-1,0e25");
        assert_eq!(format_axis_score(0.5), "0,5");
        assert_eq!(format_axis_score(-0.25), "-0,25");

        // Huge relative percentage gap is capped cleanly without u64 saturation.
        assert_eq!(format_pct_fr(6.0), "6,0 %");
        assert_eq!(format_pct_fr(1_250.5), "1\u{202f}250,5 %");
        assert_eq!(format_pct_fr(10_000.0), "> 9\u{202f}999 %");
        assert_eq!(format_pct_fr(1e30), "> 9\u{202f}999 %");

        // Full French tooltip formatting matching plan example.
        let mut s = ConvergenceSeries::new();
        s.push_primal(1_000, 3_850.0);
        s.push_dual(2_000, 3_620.0);
        s.set_elapsed_ms(10_000);
        let vp = compute_viewport(420.0, 230.0, &s, ScaleMode::Global).unwrap();
        let tip = format_chart_tooltip(&vp, &s, vp.time_to_x(4_200), vp.plot_y + 20.0).unwrap();
        assert_eq!(
            tip,
            "t = 4,2 s\nMeilleur score : 3\u{202f}850,0\nBorne duale : 3\u{202f}620,0 (écart 6,0 %)"
        );

        // Tooltip with huge gap percentage uses capped formatter.
        let mut s_huge_gap = ConvergenceSeries::new();
        s_huge_gap.push_primal(500, 1.0);
        s_huge_gap.push_dual(500, -500.0);
        s_huge_gap.set_elapsed_ms(2_000);
        let vp_huge = compute_viewport(420.0, 230.0, &s_huge_gap, ScaleMode::Global).unwrap();
        let tip_huge = format_chart_tooltip(
            &vp_huge,
            &s_huge_gap,
            vp_huge.time_to_x(1_000),
            vp_huge.plot_y + 10.0,
        )
        .unwrap();
        assert!(
            tip_huge.contains("> 9\u{202f}999 %"),
            "unexpected huge-gap tooltip: {tip_huge}"
        );

        // Extreme finite viewport spans (-1e308..1e308 and near f64::MAX) stay strictly finite.
        let mut s_extreme = ConvergenceSeries::new();
        s_extreme.push_primal(100, 1e308);
        s_extreme.push_primal(500, -1e308);
        s_extreme.set_elapsed_ms(1_000);
        let vp_ext = compute_viewport(420.0, 230.0, &s_extreme, ScaleMode::Global).unwrap();
        assert!(vp_ext.y_lo.is_finite() && vp_ext.y_hi.is_finite());
        assert!(vp_ext.y_lo < vp_ext.y_hi);
        assert!(vp_ext.value_to_y(0.0).is_finite());
        assert!(vp_ext.value_to_y_clamped(1e308).is_finite());
        assert!(vp_ext.value_to_y_clamped(-1e308).is_finite());

        let mut s_near_max = ConvergenceSeries::new();
        s_near_max.push_primal(100, 1.7e308);
        let vp_max = compute_viewport(420.0, 230.0, &s_near_max, ScaleMode::Global).unwrap();
        assert!(vp_max.y_lo.is_finite() && vp_max.y_hi.is_finite());
        assert!(vp_max.y_lo < vp_max.y_hi);
    }

    #[test]
    fn color_scheme_light_and_dark_valid_rgba() {
        let check_rgba = |c: gdk::RGBA| {
            for comp in [c.red(), c.green(), c.blue(), c.alpha()] {
                assert!(comp.is_finite(), "non-finite RGBA component: {comp}");
                assert!((0.0..=1.0).contains(&comp), "out-of-range RGBA: {comp}");
            }
        };

        for is_dark in [false, true] {
            // Also verify out-of-range accent inputs are safely clamped.
            let scheme = ChartColorScheme::for_theme(is_dark, (-0.5, 0.52, 1.8));
            for c in [
                scheme.surface,
                scheme.plot_bg,
                scheme.border,
                scheme.grid,
                scheme.text,
                scheme.muted_text,
                scheme.wait_zone_fill,
                scheme.wait_zone_hatch,
                scheme.first_sol_marker,
                scheme.primal_stroke,
                scheme.dual_stroke,
                scheme.gap_fill,
                scheme.optimal_stroke,
                scheme.optimal_badge_bg,
                scheme.optimal_badge_fg,
                scheme.crosshair,
            ] {
                check_rgba(c);
            }
            assert_eq!(scheme.primal_stroke.red(), 0.0);
            assert_eq!(scheme.primal_stroke.blue(), 1.0);
        }

        // Light and dark surfaces should have distinct luminance.
        let light = ChartColorScheme::for_theme(false, (0.2, 0.5, 0.9));
        let dark = ChartColorScheme::for_theme(true, (0.2, 0.5, 0.9));
        assert!(light.surface.red() > dark.surface.red() + 0.5);
        assert!(light.plot_bg.red() > dark.plot_bg.red() + 0.5);
        assert!(dark.text.red() > light.text.red() + 0.5);
    }

    #[test]
    fn compact_viewport_handles_thumbnail_dimensions() {
        let mut s = ConvergenceSeries::new();
        s.push_primal(200, 1_200.0);
        s.push_dual(500, 900.0);
        s.push_primal(1_200, 1_000.0);
        s.set_elapsed_ms(2_000);

        // Standard viewport rejects small 134x62 thumbnail (margins exceed height),
        // whereas compact viewport fits cleanly.
        assert!(compute_viewport(134.0, 62.0, &s, ScaleMode::Global).is_none());
        let vp = compute_compact_viewport(134.0, 62.0, &s, ScaleMode::Global)
            .expect("compact viewport should fit 134x62");
        assert!((vp.plot_w - 126.0).abs() < 1e-9);
        assert!((vp.plot_h - 54.0).abs() < 1e-9);
        assert!(vp.y_lo < 900.0 && vp.y_hi > 1_200.0);

        // Too-tiny dimensions still safely return None.
        assert!(compute_compact_viewport(12.0, 12.0, &s, ScaleMode::Global).is_none());
    }
}
