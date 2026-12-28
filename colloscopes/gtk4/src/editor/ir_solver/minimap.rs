//! Lightweight GPU-rendered colloscope minimap (`ColloscopeMinimap`) for the
//! real-time epoch-based IR heuristic solver.
//!
//! Architecture:
//! - Pure, headless-testable data/projection/geometry/color layer:
//!   - [`MinimapLayout`]: precomputed once per solve from `(Parameters, ConfiguredIrModel)`
//!     with a flat CSR mapping from `(row, col)` to `BaseVarId`s and an $O(1)$ reverse
//!     index `var_to_cell`.
//!   - [`MinimapFrame`]: projected visual states per cell (live [`VisualSnapshot`] or
//!     incumbent `base_values` with `root_fixed_mask` preservation) + conflict flags +
//!     active epoch column highlight.
//!   - [`MinimapGeometry`], [`hit_test`], [`format_tooltip`]: adaptive coordinate layout,
//!     $O(\log N)$ hover hit-testing, and French tooltip formatting.
//!   - [`MinimapColorScheme`]: light & dark 10-color categorical subject palette derived
//!     from Adwaita's [`adw::StyleManager`].
//! - Lightweight [`ColloscopeMinimap`] GTK4 widget subclassing `gtk::Widget`, rendering
//!   strictly with `gtk::Snapshot::append_color` + `graphene::Rect` (zero Cairo, zero
//!   Pango) for sub-millisecond frames at ~15 Hz.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use collomatique_constraints_colloscopes::{ConfiguredIrModel, Var};
use collomatique_ir_solver::{BaseVarVisualState, VisualSnapshot};
use collomatique_model_ir::BaseVarId;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::ids::{PeriodId, SlotId};
use gtk::gdk;
use gtk::glib;
use gtk::graphene;
use gtk::prelude::{ObjectExt, SnapshotExt, WidgetExt};
use gtk::subclass::prelude::*;
use relm4::{adw, gtk};

// ---------------------------------------------------------------------------
// Pure data model & layout projection (100 % headless-testable)
// ---------------------------------------------------------------------------

/// Structural role of a cell `(row, col)` in the minimap grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MinimapCellKind {
    /// Whole week has `interrogations == false` (e.g. vacation / exam week).
    NoInterrogationWeek,
    /// Subject excluded on this period, week pattern inactive, or no group list.
    Unavailable,
    /// Active interrogation cell backed by one or more `GroupInInterrogation` IR vars.
    Active {
        var_offset: u32,
        var_len: u16,
        max_groups: u16,
    },
}

/// Visual band representing one subject's contiguous block of slot rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinimapSubjectBand {
    pub subject_name: String,
    pub first_row: usize,
    pub row_count: usize,
    pub color_index: usize,
}

/// Metadata for one minimap row (a single interrogation slot).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinimapRowInfo {
    pub subject_band: usize,
    /// Human-readable slot label for tooltips: `"{firstname} {surname} — {start_time}"`.
    pub slot_label: String,
}

/// Metadata for one minimap column (a global week across all periods).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinimapColInfo {
    pub global_week: usize,
    pub period_index: usize,
    pub has_interrogations: bool,
    /// Compact week label (1-based, e.g. `"S7"`).
    pub week_label: String,
    /// Optional week annotation (e.g. `"Rentrée"`, `"Vacances"`).
    pub annotation: Option<String>,
}

/// Precomputed projection between `(Parameters, ConfiguredIrModel)` and the
/// 2D minimap grid `(row = slot grouped by subject, col = global week)`.
///
/// Built once per solve (< 1 ms on real documents) and shared immutably via `Arc`.
#[derive(Debug, Clone)]
pub struct MinimapLayout {
    pub num_rows: usize,
    pub num_cols: usize,
    pub subjects: Vec<MinimapSubjectBand>,
    pub rows: Vec<MinimapRowInfo>,
    pub cols: Vec<MinimapColInfo>,
    /// Column indices (> 0) where a new period begins (for vertical separators).
    pub period_breaks: Vec<usize>,
    /// Dense `row * num_cols + col` structural cell classification.
    pub cells: Vec<MinimapCellKind>,
    /// Flat CSR storage of `BaseVarId`s referenced by `MinimapCellKind::Active` cells.
    pub cell_vars: Vec<BaseVarId>,
    /// $O(1)$ reverse index from `BaseVarId::index()` to `Some((row, col))`
    /// (`len == ir.num_base_vars()`).
    pub var_to_cell: Vec<Option<(usize, usize)>>,
}

impl MinimapLayout {
    /// Build a [`MinimapLayout`] from `params` and `ir` in a single pass over
    /// `ir.iter_base_vars()`. Safe on empty models (0 rows or 0 cols).
    pub fn build(params: &Parameters, ir: &ConfiguredIrModel) -> Self {
        let mut subjects = Vec::new();
        let mut rows = Vec::new();
        let mut row_max_groups: Vec<u16> = Vec::new();
        let mut slot_to_row: HashMap<SlotId, usize> = HashMap::new();

        for (subject_id, subject) in params.subjects.ordered_subject_list.iter() {
            let Some(interp) = &subject.parameters.interrogation_parameters else {
                continue;
            };
            let Some(slots_iter) = params.slots.slots_for_subject(subject_id) else {
                continue;
            };
            let slots: Vec<(SlotId, &collomatique_state_colloscopes::slots::Slot)> =
                slots_iter.map(|(&id, s)| (id, s)).collect();
            if slots.is_empty() {
                continue;
            }

            let subject_band = subjects.len();
            let first_row = rows.len();
            let max_groups = (*interp.groups_per_interrogation.end())
                .get()
                .clamp(1, u16::MAX as u32) as u16;

            for (slot_id, slot) in &slots {
                let start_time = slot.start_time.capitalize();
                let slot_label = match params.teachers.teacher_map.get(&slot.teacher_id) {
                    Some(teacher) => format!(
                        "{} {} — {}",
                        teacher.desc.firstname, teacher.desc.surname, start_time
                    ),
                    None => start_time,
                };
                let row_idx = rows.len();
                slot_to_row.insert(*slot_id, row_idx);
                rows.push(MinimapRowInfo {
                    subject_band,
                    slot_label,
                });
                row_max_groups.push(max_groups);
            }

            subjects.push(MinimapSubjectBand {
                subject_name: subject.parameters.name.clone(),
                first_row,
                row_count: slots.len(),
                color_index: subject_band,
            });
        }

        let mut cols = Vec::new();
        let mut period_breaks = Vec::new();
        let mut prev_period: Option<PeriodId> = None;
        let mut period_index = 0usize;

        for (global_week, (period_id, _week_id, week)) in params.walk_weeks().enumerate() {
            if let Some(prev) = prev_period
                && prev != period_id
            {
                period_index += 1;
                period_breaks.push(global_week);
            }
            prev_period = Some(period_id);
            cols.push(MinimapColInfo {
                global_week,
                period_index,
                has_interrogations: week.interrogations,
                week_label: format!("S{}", global_week + 1),
                annotation: week.annotation.as_ref().map(|a| a.to_string()),
            });
        }

        let num_rows = rows.len();
        let num_cols = cols.len();
        let total_cells = num_rows * num_cols;

        let mut per_cell_vars: Vec<Vec<BaseVarId>> = vec![Vec::new(); total_cells];
        let mut var_to_cell: Vec<Option<(usize, usize)>> = vec![None; ir.num_base_vars()];

        if total_cells > 0 {
            for (var_id, var, _kind) in ir.iter_base_vars() {
                if let Var::GroupInInterrogation { slot, week, .. } = var
                    && let Some(&row) = slot_to_row.get(slot)
                    && week.0 < num_cols
                {
                    let col = week.0;
                    per_cell_vars[row * num_cols + col].push(var_id);
                    var_to_cell[var_id.index()] = Some((row, col));
                }
            }
        }

        let mut cells = Vec::with_capacity(total_cells);
        let mut cell_vars = Vec::new();

        for row in 0..num_rows {
            let max_groups = row_max_groups[row];
            for col in 0..num_cols {
                let vars = &per_cell_vars[row * num_cols + col];
                if !vars.is_empty() {
                    let var_offset = u32::try_from(cell_vars.len())
                        .expect("minimap CSR offset should fit in u32");
                    let var_len = u16::try_from(vars.len())
                        .expect("groups per interrogation cell should fit in u16");
                    cell_vars.extend_from_slice(vars);
                    cells.push(MinimapCellKind::Active {
                        var_offset,
                        var_len,
                        max_groups,
                    });
                } else if !cols[col].has_interrogations {
                    cells.push(MinimapCellKind::NoInterrogationWeek);
                } else {
                    cells.push(MinimapCellKind::Unavailable);
                }
            }
        }

        Self {
            num_rows,
            num_cols,
            subjects,
            rows,
            cols,
            period_breaks,
            cells,
            cell_vars,
            var_to_cell,
        }
    }

    /// Returns `true` if either dimension of the minimap grid is zero.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.num_rows == 0 || self.num_cols == 0
    }

    /// Returns the structural [`MinimapCellKind`] at `(row, col)`, if in bounds.
    #[inline]
    pub fn cell_kind(&self, row: usize, col: usize) -> Option<MinimapCellKind> {
        if row >= self.num_rows || col >= self.num_cols {
            return None;
        }
        Some(self.cells[row * self.num_cols + col])
    }

    /// Returns the slice of `BaseVarId`s mapped to cell `(row, col)` (empty for
    /// inactive or out-of-bounds cells).
    #[inline]
    pub fn cell_vars(&self, row: usize, col: usize) -> &[BaseVarId] {
        match self.cell_kind(row, col) {
            Some(MinimapCellKind::Active {
                var_offset,
                var_len,
                ..
            }) => {
                let start = var_offset as usize;
                let end = start + var_len as usize;
                &self.cell_vars[start..end]
            }
            _ => &[],
        }
    }
}

/// Visual state of a single cell in a [`MinimapFrame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MinimapCellState {
    /// Non-interrogation week or unavailable slot.
    Inactive,
    /// Active cell with 0 assigned groups and at least one undecided variable.
    Unassigned,
    /// Active cell decided empty (0 assigned groups, at least one non-root-fixed).
    Empty,
    /// Active cell fixed empty at the root (e.g. frozen period with no group assigned).
    FixedEmpty,
    /// Active cell with `count > 0` assigned groups (at least one decided during search).
    Assigned { count: u16, max_count: u16 },
    /// Active cell with `count > 0` assigned groups all fixed at the root (frozen period).
    FixedAssigned { count: u16, max_count: u16 },
}

/// Extract a per-base-variable root-fixed mask from an initial [`VisualSnapshot`].
///
/// Pass the resulting slice to [`MinimapFrame::from_base_values`] when rendering
/// incumbent solutions so frozen periods preserve [`MinimapCellState::FixedEmpty`]
/// and [`MinimapCellState::FixedAssigned`].
pub fn extract_root_fixed_mask(snapshot: &VisualSnapshot) -> Vec<bool> {
    snapshot
        .base_states
        .iter()
        .map(|state| {
            matches!(
                state,
                BaseVarVisualState::FixedRootZero | BaseVarVisualState::FixedRootPositive
            )
        })
        .collect()
}

fn aggregate_active_cell(
    var_states: impl Iterator<Item = BaseVarVisualState>,
    max_groups: u16,
) -> MinimapCellState {
    let mut assigned_count: u16 = 0;
    let mut has_search_positive = false;
    let mut any_unassigned = false;
    let mut all_root_zero = true;

    for st in var_states {
        match st {
            BaseVarVisualState::Unassigned => {
                any_unassigned = true;
                all_root_zero = false;
            }
            BaseVarVisualState::Zero => {
                all_root_zero = false;
            }
            BaseVarVisualState::Positive => {
                assigned_count = assigned_count.saturating_add(1);
                has_search_positive = true;
                all_root_zero = false;
            }
            BaseVarVisualState::FixedRootZero => {}
            BaseVarVisualState::FixedRootPositive => {
                assigned_count = assigned_count.saturating_add(1);
                all_root_zero = false;
            }
        }
    }

    if assigned_count > 0 {
        if has_search_positive {
            MinimapCellState::Assigned {
                count: assigned_count,
                max_count: max_groups,
            }
        } else {
            MinimapCellState::FixedAssigned {
                count: assigned_count,
                max_count: max_groups,
            }
        }
    } else if any_unassigned {
        MinimapCellState::Unassigned
    } else if all_root_zero {
        MinimapCellState::FixedEmpty
    } else {
        MinimapCellState::Empty
    }
}

/// Projected per-cell frame ready for immediate GPU rendering by [`ColloscopeMinimap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinimapFrame {
    /// Dense `row * num_cols + col` visual state.
    pub cell_states: Vec<MinimapCellState>,
    /// Dense `row * num_cols + col` recent-conflict highlight flags.
    pub conflict_cells: Vec<bool>,
    /// Highlighted global week column (if any and within `0..layout.num_cols`).
    pub highlighted_week: Option<usize>,
}

impl MinimapFrame {
    /// Initial frame where all active cells are [`MinimapCellState::Unassigned`]
    /// and inactive cells are [`MinimapCellState::Inactive`].
    pub fn empty(layout: &MinimapLayout) -> Self {
        let cell_states = layout
            .cells
            .iter()
            .map(|kind| match kind {
                MinimapCellKind::Active { .. } => MinimapCellState::Unassigned,
                MinimapCellKind::NoInterrogationWeek | MinimapCellKind::Unavailable => {
                    MinimapCellState::Inactive
                }
            })
            .collect();
        Self {
            cell_states,
            conflict_cells: vec![false; layout.cells.len()],
            highlighted_week: None,
        }
    }

    /// Project a live [`VisualSnapshot`] onto `layout`.
    ///
    /// Maps `snapshot.conflict_vars` in $O(|\text{conflict\_vars}|)$ via
    /// `layout.var_to_cell` and clamps `highlighted_week` to valid column bounds.
    pub fn from_snapshot(layout: &MinimapLayout, snapshot: &VisualSnapshot) -> Self {
        let mut cell_states = Vec::with_capacity(layout.cells.len());
        for kind in &layout.cells {
            match *kind {
                MinimapCellKind::NoInterrogationWeek | MinimapCellKind::Unavailable => {
                    cell_states.push(MinimapCellState::Inactive);
                }
                MinimapCellKind::Active {
                    var_offset,
                    var_len,
                    max_groups,
                } => {
                    let start = var_offset as usize;
                    let end = start + var_len as usize;
                    let vars = &layout.cell_vars[start..end];
                    let state = aggregate_active_cell(
                        vars.iter().map(|v| {
                            snapshot
                                .base_states
                                .get(v.index())
                                .copied()
                                .unwrap_or(BaseVarVisualState::Unassigned)
                        }),
                        max_groups,
                    );
                    cell_states.push(state);
                }
            }
        }

        let mut conflict_cells = vec![false; layout.cells.len()];
        if !layout.is_empty() {
            for var_id in &snapshot.conflict_vars {
                if let Some(Some((row, col))) = layout.var_to_cell.get(var_id.index()) {
                    conflict_cells[row * layout.num_cols + col] = true;
                }
            }
        }

        let highlighted_week = if layout.num_cols == 0 {
            None
        } else {
            snapshot
                .current_visual_week
                .map(|w| w.min(layout.num_cols - 1))
        };

        Self {
            cell_states,
            conflict_cells,
            highlighted_week,
        }
    }

    /// Project a complete incumbent `base_values` vector onto `layout`.
    ///
    /// When `root_fixed_mask` is provided (from [`extract_root_fixed_mask`]),
    /// variables fixed at root preserve [`MinimapCellState::FixedEmpty`] and
    /// [`MinimapCellState::FixedAssigned`].
    pub fn from_base_values(
        layout: &MinimapLayout,
        base_values: &[i64],
        root_fixed_mask: Option<&[bool]>,
    ) -> Self {
        let mut cell_states = Vec::with_capacity(layout.cells.len());
        for kind in &layout.cells {
            match *kind {
                MinimapCellKind::NoInterrogationWeek | MinimapCellKind::Unavailable => {
                    cell_states.push(MinimapCellState::Inactive);
                }
                MinimapCellKind::Active {
                    var_offset,
                    var_len,
                    max_groups,
                } => {
                    let start = var_offset as usize;
                    let end = start + var_len as usize;
                    let vars = &layout.cell_vars[start..end];
                    let state = aggregate_active_cell(
                        vars.iter().map(|v| {
                            let idx = v.index();
                            match base_values.get(idx).copied() {
                                None => BaseVarVisualState::Unassigned,
                                Some(val) => {
                                    let is_fixed = root_fixed_mask
                                        .and_then(|mask| mask.get(idx).copied())
                                        .unwrap_or(false);
                                    match (val > 0, is_fixed) {
                                        (true, true) => BaseVarVisualState::FixedRootPositive,
                                        (true, false) => BaseVarVisualState::Positive,
                                        (false, true) => BaseVarVisualState::FixedRootZero,
                                        (false, false) => BaseVarVisualState::Zero,
                                    }
                                }
                            }
                        }),
                        max_groups,
                    );
                    cell_states.push(state);
                }
            }
        }

        Self {
            cell_states,
            conflict_cells: vec![false; layout.cells.len()],
            highlighted_week: None,
        }
    }

    /// Returns the projected [`MinimapCellState`] at `(row, col)`, if in bounds.
    #[inline]
    pub fn cell_state(
        &self,
        layout: &MinimapLayout,
        row: usize,
        col: usize,
    ) -> Option<MinimapCellState> {
        if row >= layout.num_rows || col >= layout.num_cols {
            return None;
        }
        self.cell_states.get(row * layout.num_cols + col).copied()
    }

    /// Returns `true` if cell `(row, col)` is flagged with a recent conflict.
    #[inline]
    pub fn is_conflict(&self, layout: &MinimapLayout, row: usize, col: usize) -> bool {
        if row >= layout.num_rows || col >= layout.num_cols {
            return false;
        }
        self.conflict_cells
            .get(row * layout.num_cols + col)
            .copied()
            .unwrap_or(false)
    }
}

// ---------------------------------------------------------------------------
// Adaptive geometry, hit-testing & French tooltip formatting
// ---------------------------------------------------------------------------

/// Visual density preset for [`ColloscopeMinimap`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MinimapDensity {
    /// Full-size minimap with interactive cell tooltips (dashboard & worker detail tabs).
    #[default]
    Standard,
    /// Compact thumbnail minimap for the live engine-activity card strip (no tooltips).
    #[allow(dead_code)] // Used by dashboard worker cards in Step 6.5.
    Compact,
}

#[derive(Debug, Clone, Copy)]
struct MinimapMetrics {
    padding: f32,
    top_accent_h: f32,
    top_accent_gap: f32,
    band_w: f32,
    band_gap: f32,
    subject_gap: f32,
    period_gap: f32,
    min_width: i32,
    nat_width: i32,
    min_height: i32,
    nat_height: i32,
}

impl MinimapDensity {
    const fn metrics(self) -> MinimapMetrics {
        match self {
            Self::Standard => MinimapMetrics {
                padding: 6.0,
                top_accent_h: 3.0,
                top_accent_gap: 2.0,
                band_w: 6.0,
                band_gap: 4.0,
                subject_gap: 3.0,
                period_gap: 4.0,
                min_width: 260,
                nat_width: 520,
                min_height: 160,
                nat_height: 260,
            },
            Self::Compact => MinimapMetrics {
                padding: 2.0,
                top_accent_h: 2.0,
                top_accent_gap: 1.0,
                band_w: 3.0,
                band_gap: 2.0,
                subject_gap: 1.5,
                period_gap: 2.0,
                min_width: 110,
                nat_width: 170,
                min_height: 52,
                nat_height: 72,
            },
        }
    }
}

/// Precomputed pixel coordinates of the minimap inside a `(width, height)` allocation.
#[derive(Debug, Clone)]
pub struct MinimapGeometry {
    pub padding: f32,
    pub band_w: f32,
    pub top_accent_h: f32,
    pub grid_x: f32,
    pub grid_y: f32,
    pub grid_w: f32,
    pub grid_h: f32,
    pub col_step: f32,
    pub row_step: f32,
    pub cell_w: f32,
    pub cell_h: f32,
    pub cell_gap_x: f32,
    pub col_x: Vec<f32>,
    pub row_y: Vec<f32>,
    pub period_sep_x: Vec<f32>,
}

impl MinimapGeometry {
    /// Compute pixel geometry for `layout` inside `(width, height)` using
    /// [`MinimapDensity::Standard`].
    ///
    /// Returns `None` if `layout` is empty or the allocation is too small to draw cells.
    #[allow(dead_code)] // Standard-density convenience alias kept for callers & tests.
    pub fn compute(width: f32, height: f32, layout: &MinimapLayout) -> Option<Self> {
        Self::compute_with_density(width, height, layout, MinimapDensity::Standard)
    }

    /// Compute pixel geometry for `layout` inside `(width, height)` using the given
    /// [`MinimapDensity`].
    ///
    /// Returns `None` if `layout` is empty or the allocation is too small to draw cells.
    pub fn compute_with_density(
        width: f32,
        height: f32,
        layout: &MinimapLayout,
        density: MinimapDensity,
    ) -> Option<Self> {
        if !width.is_finite() || !height.is_finite() || layout.is_empty() {
            return None;
        }

        let m = density.metrics();
        let grid_x = m.padding + m.band_w + m.band_gap;
        let grid_y = m.padding + m.top_accent_h + m.top_accent_gap;
        let avail_w = width - grid_x - m.padding;
        let avail_h = height - grid_y - m.padding;
        if avail_w <= 0.0 || avail_h <= 0.0 {
            return None;
        }

        let num_period_gaps = layout.period_breaks.len();
        let num_subject_gaps = layout.subjects.len().saturating_sub(1);

        let period_gap = if num_period_gaps == 0 {
            0.0
        } else {
            m.period_gap.min((avail_w * 0.25) / num_period_gaps as f32)
        };
        let subject_gap = if num_subject_gaps == 0 {
            0.0
        } else {
            m.subject_gap
                .min((avail_h * 0.25) / num_subject_gaps as f32)
        };

        let cells_total_w = avail_w - period_gap * num_period_gaps as f32;
        let cells_total_h = avail_h - subject_gap * num_subject_gaps as f32;
        if cells_total_w <= 0.0 || cells_total_h <= 0.0 {
            return None;
        }

        let col_step = cells_total_w / layout.num_cols as f32;
        let row_step = cells_total_h / layout.num_rows as f32;
        let cell_gap_x = if col_step >= 5.0 { 1.0 } else { 0.0 };
        let cell_gap_y = if row_step >= 5.0 { 1.0 } else { 0.0 };
        let cell_w = col_step - cell_gap_x;
        let cell_h = row_step - cell_gap_y;

        let mut col_x = Vec::with_capacity(layout.num_cols);
        let mut period_sep_x = Vec::with_capacity(num_period_gaps);
        let mut cur_x = grid_x;
        let mut break_ptr = 0usize;

        for col in 0..layout.num_cols {
            if break_ptr < layout.period_breaks.len() && layout.period_breaks[break_ptr] == col {
                period_sep_x.push(cur_x + (period_gap - 1.0).max(0.0) * 0.5);
                cur_x += period_gap;
                break_ptr += 1;
            }
            col_x.push(cur_x);
            cur_x += col_step;
        }

        let mut row_y = Vec::with_capacity(layout.num_rows);
        let mut cur_y = grid_y;
        for row in 0..layout.num_rows {
            if row > 0 && layout.rows[row].subject_band != layout.rows[row - 1].subject_band {
                cur_y += subject_gap;
            }
            row_y.push(cur_y);
            cur_y += row_step;
        }

        let grid_w = avail_w;
        let grid_h = (row_y[layout.num_rows - 1] + cell_h - grid_y).max(0.0);

        Some(Self {
            padding: m.padding,
            band_w: m.band_w,
            top_accent_h: m.top_accent_h,
            grid_x,
            grid_y,
            grid_w,
            grid_h,
            col_step,
            row_step,
            cell_w,
            cell_h,
            cell_gap_x,
            col_x,
            row_y,
            period_sep_x,
        })
    }

    /// Hit-test pixel coordinate `(x, y)` against this precomputed geometry.
    pub fn hit_test_point(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        let grid_right = self.grid_x + self.grid_w;
        let grid_bottom = self.grid_y + self.grid_h;
        if x < self.grid_x || x >= grid_right || y < self.grid_y || y >= grid_bottom {
            return None;
        }

        let col = self.col_x.partition_point(|&cx| cx <= x).checked_sub(1)?;
        if x >= (self.col_x[col] + self.col_step).min(grid_right) {
            return None;
        }

        let row = self.row_y.partition_point(|&ry| ry <= y).checked_sub(1)?;
        if y >= (self.row_y[row] + self.row_step).min(grid_bottom) {
            return None;
        }

        Some((row, col))
    }
}

/// Hit-test pixel coordinate `(x, y)` inside an allocation `(width, height)`
/// using [`MinimapDensity::Standard`].
#[allow(dead_code)] // Standard-density convenience alias kept for callers & tests.
pub fn hit_test(
    width: f32,
    height: f32,
    x: f32,
    y: f32,
    layout: &MinimapLayout,
) -> Option<(usize, usize)> {
    hit_test_with_density(width, height, x, y, layout, MinimapDensity::Standard)
}

/// Hit-test pixel coordinate `(x, y)` inside an allocation `(width, height)`
/// using the given [`MinimapDensity`].
pub fn hit_test_with_density(
    width: f32,
    height: f32,
    x: f32,
    y: f32,
    layout: &MinimapLayout,
    density: MinimapDensity,
) -> Option<(usize, usize)> {
    let geom = MinimapGeometry::compute_with_density(width, height, layout, density)?;
    geom.hit_test_point(x, y)
}

/// Format a French hover tooltip for cell `(row, col)`.
pub fn format_tooltip(
    layout: &MinimapLayout,
    frame: Option<&MinimapFrame>,
    row: usize,
    col: usize,
) -> Option<String> {
    let kind = layout.cell_kind(row, col)?;
    let row_info = &layout.rows[row];
    let band = &layout.subjects[row_info.subject_band];
    let col_info = &layout.cols[col];

    let mut week_line = format!(
        "Semaine {} (Période {})",
        col_info.global_week + 1,
        col_info.period_index + 1
    );
    if let Some(annotation) = &col_info.annotation {
        week_line.push_str(" · ");
        week_line.push_str(annotation);
    }

    let state_line: String = match kind {
        MinimapCellKind::NoInterrogationWeek => "Semaine sans colles".to_string(),
        MinimapCellKind::Unavailable => "Créneau indisponible".to_string(),
        MinimapCellKind::Active { .. } => {
            match frame.and_then(|f| f.cell_state(layout, row, col)) {
                None | Some(MinimapCellState::Unassigned) => "Non affecté (en cours)".to_string(),
                Some(MinimapCellState::Inactive) => "Créneau indisponible".to_string(),
                Some(MinimapCellState::Empty) => "Aucun groupe affecté".to_string(),
                Some(MinimapCellState::FixedEmpty) => "Aucun groupe affecté (figé)".to_string(),
                Some(MinimapCellState::Assigned { count, max_count }) => {
                    if count == 1 && max_count <= 1 {
                        "1 groupe affecté".to_string()
                    } else if count == 1 {
                        format!("1 groupe affecté (max {max_count})")
                    } else {
                        format!("{count} groupes affectés (max {max_count})")
                    }
                }
                Some(MinimapCellState::FixedAssigned { count, max_count }) => {
                    if count == 1 && max_count <= 1 {
                        "1 groupe affecté (figé)".to_string()
                    } else if count == 1 {
                        format!("1 groupe affecté (max {max_count}, figé)")
                    } else {
                        format!("{count} groupes affectés (max {max_count}, figé)")
                    }
                }
            }
        }
    };

    let mut text = format!(
        "{} — {}\n{}\n{}",
        band.subject_name, row_info.slot_label, week_line, state_line
    );
    if frame.is_some_and(|f| f.is_conflict(layout, row, col)) {
        text.push_str("\nConflit récent");
    }

    Some(text)
}

// ---------------------------------------------------------------------------
// Theme-aware categorical color scheme
// ---------------------------------------------------------------------------

#[inline]
fn rgba_u8(r: u8, g: u8, b: u8, a: f32) -> gdk::RGBA {
    gdk::RGBA::new(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a)
}

/// Complete light/dark color palette for [`ColloscopeMinimap`].
#[derive(Debug, Clone, Copy)]
pub struct MinimapColorScheme {
    pub surface: gdk::RGBA,
    pub vacation: gdk::RGBA,
    pub unavailable: gdk::RGBA,
    pub unassigned: gdk::RGBA,
    pub empty: gdk::RGBA,
    pub fixed_empty: gdk::RGBA,
    pub separator: gdk::RGBA,
    pub highlight_column: gdk::RGBA,
    pub highlight_bar: gdk::RGBA,
    pub conflict: gdk::RGBA,
    pub subjects: [gdk::RGBA; 10],
}

impl MinimapColorScheme {
    /// Build a theme-aware palette from `is_dark` and normalized `accent_rgb` in `[0.0, 1.0]`.
    pub fn for_theme(is_dark: bool, accent_rgb: (f32, f32, f32)) -> Self {
        let ar = accent_rgb.0.clamp(0.0, 1.0);
        let ag = accent_rgb.1.clamp(0.0, 1.0);
        let ab = accent_rgb.2.clamp(0.0, 1.0);

        if is_dark {
            Self {
                surface: rgba_u8(36, 36, 40, 1.0),
                vacation: rgba_u8(52, 54, 62, 1.0),
                unavailable: rgba_u8(42, 43, 49, 1.0),
                unassigned: rgba_u8(62, 64, 74, 1.0),
                empty: rgba_u8(31, 32, 37, 1.0),
                fixed_empty: rgba_u8(48, 53, 66, 1.0),
                separator: rgba_u8(255, 255, 255, 0.22),
                highlight_column: gdk::RGBA::new(ar, ag, ab, 0.22),
                highlight_bar: gdk::RGBA::new(ar, ag, ab, 0.95),
                conflict: rgba_u8(246, 97, 81, 0.95),
                subjects: [
                    rgba_u8(98, 160, 234, 1.0),  // Blue
                    rgba_u8(79, 209, 165, 1.0),  // Emerald
                    rgba_u8(255, 163, 72, 1.0),  // Orange
                    rgba_u8(192, 125, 242, 1.0), // Purple
                    rgba_u8(242, 109, 145, 1.0), // Rose
                    rgba_u8(143, 209, 79, 1.0),  // Lime
                    rgba_u8(91, 196, 224, 1.0),  // Cyan
                    rgba_u8(245, 194, 66, 1.0),  // Gold
                    rgba_u8(142, 153, 243, 1.0), // Indigo
                    rgba_u8(217, 141, 104, 1.0), // Terracotta
                ],
            }
        } else {
            Self {
                surface: rgba_u8(252, 252, 254, 1.0),
                vacation: rgba_u8(216, 220, 228, 1.0),
                unavailable: rgba_u8(238, 239, 244, 1.0),
                unassigned: rgba_u8(226, 229, 238, 1.0),
                empty: rgba_u8(246, 247, 251, 1.0),
                fixed_empty: rgba_u8(206, 214, 226, 1.0),
                separator: rgba_u8(30, 34, 46, 0.24),
                highlight_column: gdk::RGBA::new(ar, ag, ab, 0.16),
                highlight_bar: gdk::RGBA::new(ar, ag, ab, 0.95),
                conflict: rgba_u8(224, 27, 36, 0.95),
                subjects: [
                    rgba_u8(42, 118, 210, 1.0), // Blue
                    rgba_u8(27, 138, 107, 1.0), // Emerald
                    rgba_u8(217, 107, 22, 1.0), // Orange
                    rgba_u8(132, 66, 184, 1.0), // Purple
                    rgba_u8(201, 54, 94, 1.0),  // Rose
                    rgba_u8(90, 143, 41, 1.0),  // Olive
                    rgba_u8(23, 127, 156, 1.0), // Cyan
                    rgba_u8(184, 134, 11, 1.0), // Ochre
                    rgba_u8(77, 89, 196, 1.0),  // Indigo
                    rgba_u8(156, 89, 58, 1.0),  // Sienna
                ],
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

    /// Solid left-band color for a subject.
    #[inline]
    pub fn subject_band_color(&self, color_index: usize) -> gdk::RGBA {
        self.subjects[color_index % self.subjects.len()]
    }

    /// Fill color for an assigned cell, modulating opacity by `count / max_count`
    /// (in `[0.62, 0.95]`) and subtly desaturating root-fixed (frozen-period) cells.
    pub fn subject_fill(
        &self,
        color_index: usize,
        count: u16,
        max_count: u16,
        fixed_root: bool,
    ) -> gdk::RGBA {
        let base = self.subjects[color_index % self.subjects.len()];
        let ratio = if max_count == 0 {
            1.0
        } else {
            (count as f32 / max_count as f32).clamp(0.0, 1.0)
        };
        let alpha = (0.62 + 0.33 * ratio).clamp(0.0, 1.0);

        if fixed_root {
            let lum = 0.2126 * base.red() + 0.7152 * base.green() + 0.0722 * base.blue();
            let mix = 0.42;
            let r = (base.red() * (1.0 - mix) + lum * mix).clamp(0.0, 1.0);
            let g = (base.green() * (1.0 - mix) + lum * mix).clamp(0.0, 1.0);
            let b = (base.blue() * (1.0 - mix) + lum * mix).clamp(0.0, 1.0);
            gdk::RGBA::new(r, g, b, (alpha * 0.84).clamp(0.0, 1.0))
        } else {
            gdk::RGBA::new(base.red(), base.green(), base.blue(), alpha)
        }
    }
}

// ---------------------------------------------------------------------------
// Lightweight GTK4 GPU widget (`ColloscopeMinimap`)
// ---------------------------------------------------------------------------

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct ColloscopeMinimap {
        pub(super) layout: RefCell<Option<Arc<MinimapLayout>>>,
        pub(super) frame: RefCell<Option<MinimapFrame>>,
        pub(super) density: Cell<MinimapDensity>,
        pub(super) style_handlers: RefCell<Vec<glib::SignalHandlerId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ColloscopeMinimap {
        const NAME: &'static str = "CollomatiqueColloscopeMinimap";
        type Type = super::ColloscopeMinimap;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for ColloscopeMinimap {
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

    impl WidgetImpl for ColloscopeMinimap {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let m = self.density.get().metrics();
            match orientation {
                gtk::Orientation::Horizontal => (m.min_width, m.nat_width, -1, -1),
                gtk::Orientation::Vertical => (m.min_height, m.nat_height, -1, -1),
                _ => (0, 0, -1, -1),
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw_snapshot(snapshot);
        }
    }
}

glib::wrapper! {
    /// Ultra-lightweight GPU-only minimap widget for live IR solver visualization.
    pub struct ColloscopeMinimap(ObjectSubclass<imp::ColloscopeMinimap>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for ColloscopeMinimap {
    fn default() -> Self {
        Self::new()
    }
}

impl ColloscopeMinimap {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Create a compact [`ColloscopeMinimap`] tailored for dashboard worker cards
    /// (tighter spacing, smaller minimum size, interactive tooltips disabled).
    #[allow(dead_code)] // Wired into dashboard worker cards in Step 6.5.
    pub fn new_compact() -> Self {
        let widget = Self::new();
        widget.set_density(MinimapDensity::Compact);
        widget
    }

    /// Switch the visual density preset, updating tooltip behavior, size request, and rendering.
    #[allow(dead_code)] // Wired into dashboard worker cards in Step 6.5.
    pub fn set_density(&self, density: MinimapDensity) {
        let imp = self.imp();
        if imp.density.get() != density {
            imp.density.set(density);
            self.set_has_tooltip(density == MinimapDensity::Standard);
            self.queue_resize();
            self.queue_draw();
        }
    }

    /// Return the active [`MinimapDensity`] preset.
    #[allow(dead_code)] // Wired into dashboard worker cards in Step 6.5.
    pub fn density(&self) -> MinimapDensity {
        self.imp().density.get()
    }

    /// Install a new precomputed [`MinimapLayout`] and reset the frame to empty.
    pub fn set_layout(&self, layout: Arc<MinimapLayout>) {
        let initial_frame = MinimapFrame::empty(&layout);
        let imp = self.imp();
        *imp.layout.borrow_mut() = Some(layout);
        *imp.frame.borrow_mut() = Some(initial_frame);
        self.queue_draw();
    }

    /// Update the displayed [`MinimapFrame`] and schedule a lightweight GPU redraw.
    pub fn set_frame(&self, frame: MinimapFrame) {
        *self.imp().frame.borrow_mut() = Some(frame);
        self.queue_draw();
    }

    /// Clear both layout and frame, rendering a blank themed surface.
    pub fn clear(&self) {
        let imp = self.imp();
        *imp.layout.borrow_mut() = None;
        *imp.frame.borrow_mut() = None;
        self.queue_draw();
    }

    fn handle_query_tooltip(&self, x: f64, y: f64, tooltip: &gtk::Tooltip) -> bool {
        let imp = self.imp();
        let density = imp.density.get();
        if density == MinimapDensity::Compact {
            return false;
        }
        let layout_borrow = imp.layout.borrow();
        let Some(layout) = layout_borrow.as_deref() else {
            return false;
        };
        let width = self.width() as f32;
        let height = self.height() as f32;
        let Some((row, col)) =
            hit_test_with_density(width, height, x as f32, y as f32, layout, density)
        else {
            return false;
        };
        let frame_borrow = imp.frame.borrow();
        let Some(text) = format_tooltip(layout, frame_borrow.as_ref(), row, col) else {
            return false;
        };
        tooltip.set_text(Some(&text));
        true
    }

    fn draw_snapshot(&self, snapshot: &gtk::Snapshot) {
        let width = self.width() as f32;
        let height = self.height() as f32;
        if width <= 0.0 || height <= 0.0 {
            return;
        }

        let scheme = MinimapColorScheme::from_style_manager();
        snapshot.append_color(
            &scheme.surface,
            &graphene::Rect::new(0.0, 0.0, width, height),
        );

        let imp = self.imp();
        let layout_borrow = imp.layout.borrow();
        let Some(layout) = layout_borrow.as_deref() else {
            return;
        };
        let density = imp.density.get();
        let Some(geom) = MinimapGeometry::compute_with_density(width, height, layout, density)
        else {
            return;
        };

        // 1. Left subject color bands.
        for band in &layout.subjects {
            if band.row_count == 0 || band.first_row + band.row_count > layout.num_rows {
                continue;
            }
            let y0 = geom.row_y[band.first_row];
            let y1 = geom.row_y[band.first_row + band.row_count - 1] + geom.cell_h;
            let band_h = (y1 - y0).max(1.0_f32.min(geom.grid_h));
            let color = scheme.subject_band_color(band.color_index);
            snapshot.append_color(
                &color,
                &graphene::Rect::new(geom.padding, y0, geom.band_w, band_h),
            );
        }

        let frame_borrow = imp.frame.borrow();
        let frame = frame_borrow.as_ref();

        // 2. Highlighted epoch column backdrop + top accent bar.
        if let Some(hl_col) = frame.and_then(|f| f.highlighted_week)
            && hl_col < layout.num_cols
        {
            let col_left = geom.col_x[hl_col];
            snapshot.append_color(
                &scheme.highlight_column,
                &graphene::Rect::new(
                    col_left - geom.cell_gap_x * 0.5,
                    geom.grid_y - 1.0,
                    geom.col_step,
                    geom.grid_h + 2.0,
                ),
            );
            snapshot.append_color(
                &scheme.highlight_bar,
                &graphene::Rect::new(col_left, geom.padding, geom.cell_w, geom.top_accent_h),
            );
        }

        // 3. Cells + conflict borders.
        let border_mode = geom.cell_w >= 4.0 && geom.cell_h >= 4.0;
        let border_t = 1.5_f32.min(geom.cell_w * 0.25).min(geom.cell_h * 0.25);

        for row in 0..layout.num_rows {
            let color_index = layout.subjects[layout.rows[row].subject_band].color_index;
            let y = geom.row_y[row];
            let row_offset = row * layout.num_cols;

            for col in 0..layout.num_cols {
                let x = geom.col_x[col];
                let cell_idx = row_offset + col;
                let cell_rect = graphene::Rect::new(x, y, geom.cell_w, geom.cell_h);

                let fill = match layout.cells[cell_idx] {
                    MinimapCellKind::NoInterrogationWeek => scheme.vacation,
                    MinimapCellKind::Unavailable => scheme.unavailable,
                    MinimapCellKind::Active { .. } => {
                        match frame.and_then(|f| f.cell_states.get(cell_idx).copied()) {
                            None | Some(MinimapCellState::Unassigned) => scheme.unassigned,
                            Some(MinimapCellState::Inactive) => scheme.unavailable,
                            Some(MinimapCellState::Empty) => scheme.empty,
                            Some(MinimapCellState::FixedEmpty) => scheme.fixed_empty,
                            Some(MinimapCellState::Assigned { count, max_count }) => {
                                scheme.subject_fill(color_index, count, max_count, false)
                            }
                            Some(MinimapCellState::FixedAssigned { count, max_count }) => {
                                scheme.subject_fill(color_index, count, max_count, true)
                            }
                        }
                    }
                };
                snapshot.append_color(&fill, &cell_rect);

                let is_conflict = frame
                    .and_then(|f| f.conflict_cells.get(cell_idx).copied())
                    .unwrap_or(false);
                if is_conflict {
                    if border_mode {
                        // 4-edge conflict border without obscuring the cell interior.
                        snapshot.append_color(
                            &scheme.conflict,
                            &graphene::Rect::new(x, y, geom.cell_w, border_t),
                        );
                        snapshot.append_color(
                            &scheme.conflict,
                            &graphene::Rect::new(
                                x,
                                y + geom.cell_h - border_t,
                                geom.cell_w,
                                border_t,
                            ),
                        );
                        let inner_h = (geom.cell_h - 2.0 * border_t).max(0.0);
                        snapshot.append_color(
                            &scheme.conflict,
                            &graphene::Rect::new(x, y + border_t, border_t, inner_h),
                        );
                        snapshot.append_color(
                            &scheme.conflict,
                            &graphene::Rect::new(
                                x + geom.cell_w - border_t,
                                y + border_t,
                                border_t,
                                inner_h,
                            ),
                        );
                    } else {
                        snapshot.append_color(&scheme.conflict, &cell_rect);
                    }
                }
            }
        }

        // 4. 1 px vertical period separator lines.
        for &sep_x in &geom.period_sep_x {
            snapshot.append_color(
                &scheme.separator,
                &graphene::Rect::new(sep_x, geom.grid_y, 1.0, geom.grid_h),
            );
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

    use collomatique_constraints_colloscopes::SolveConfig;
    use collomatique_ir_solver::{SolverPhase, SolverStats};
    use collomatique_state_colloscopes::InnerData;
    use collomatique_storage::deserialize_data;

    fn load_hogwarts() -> InnerData {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/hogwarts.collomatique");
        let content = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let (inner, _caveats) = deserialize_data(&content).expect("hogwarts should deserialize");
        inner
    }

    fn build_hogwarts_layout() -> (InnerData, ConfiguredIrModel, MinimapLayout) {
        let inner = load_hogwarts();
        let config = SolveConfig::default().sanitize(&inner.params);
        let ir = config
            .build_ir(&inner, &mut |_| {})
            .expect("hogwarts IR should build");
        let layout = MinimapLayout::build(&inner.params, &ir);
        (inner, ir, layout)
    }

    #[test]
    fn layout_empty_params_and_ir_is_safe() {
        let inner = InnerData::default();
        let config = SolveConfig::default().sanitize(&inner.params);
        let ir = config
            .build_ir(&inner, &mut |_| {})
            .expect("empty IR should build");
        let layout = MinimapLayout::build(&inner.params, &ir);

        assert!(layout.is_empty());
        assert_eq!(layout.num_rows, 0);
        assert_eq!(layout.num_cols, 0);
        assert!(layout.subjects.is_empty());
        assert!(layout.rows.is_empty());
        assert!(layout.cols.is_empty());
        assert!(layout.period_breaks.is_empty());
        assert!(layout.cells.is_empty());
        assert!(layout.cell_vars.is_empty());
        assert_eq!(layout.var_to_cell.len(), ir.num_base_vars());
        assert!(layout.cell_kind(0, 0).is_none());
        assert!(layout.cell_vars(0, 0).is_empty());

        let empty_frame = MinimapFrame::empty(&layout);
        assert!(empty_frame.cell_states.is_empty());
        assert!(empty_frame.conflict_cells.is_empty());
        assert_eq!(empty_frame.highlighted_week, None);

        let snap = VisualSnapshot {
            base_states: Vec::new(),
            current_epoch: 0,
            num_epochs: 0,
            current_visual_week: Some(3),
            current_epoch_label: String::new(),
            conflict_vars: Vec::new(),
            phase: SolverPhase::Constructive,
            stats: SolverStats::default(),
            worker_id: Some(0),
            worker_stats: None,
        };
        let snap_frame = MinimapFrame::from_snapshot(&layout, &snap);
        assert_eq!(snap_frame.highlighted_week, None);

        assert!(MinimapGeometry::compute(560.0, 280.0, &layout).is_none());
        assert!(hit_test(560.0, 280.0, 50.0, 50.0, &layout).is_none());
        assert!(format_tooltip(&layout, Some(&empty_frame), 0, 0).is_none());
    }

    #[test]
    fn layout_hogwarts_structure_and_csr_bijection() {
        let (inner, ir, layout) = build_hogwarts_layout();
        let params = &inner.params;

        assert!(!layout.is_empty());
        assert_eq!(layout.num_cols, params.weeks.count_weeks());
        assert_eq!(layout.cols.len(), layout.num_cols);
        assert_eq!(layout.rows.len(), layout.num_rows);
        assert_eq!(layout.cells.len(), layout.num_rows * layout.num_cols);
        assert_eq!(layout.var_to_cell.len(), ir.num_base_vars());

        // Expected row count matches slots of subjects with interrogation_parameters.
        let expected_rows: usize = params
            .subjects
            .ordered_subject_list
            .iter()
            .filter(|(_, s)| s.parameters.interrogation_parameters.is_some())
            .map(|(sid, _)| params.slots.slot_count_for_subject(sid).unwrap_or(0))
            .sum();
        assert_eq!(layout.num_rows, expected_rows);

        // Subject bands partition 0..num_rows contiguously without gaps.
        let mut cursor = 0usize;
        for (idx, band) in layout.subjects.iter().enumerate() {
            assert_eq!(band.first_row, cursor);
            assert!(band.row_count > 0);
            assert_eq!(band.color_index, idx);
            for r in band.first_row..band.first_row + band.row_count {
                assert_eq!(layout.rows[r].subject_band, idx);
                assert!(layout.rows[r].slot_label.contains(" — "));
            }
            cursor += band.row_count;
        }
        assert_eq!(cursor, layout.num_rows);

        // Period breaks strictly increasing within 1..num_cols and match period_index transitions.
        for window in layout.period_breaks.windows(2) {
            assert!(window[0] < window[1]);
        }
        for (col, col_info) in layout.cols.iter().enumerate() {
            assert_eq!(col_info.global_week, col);
            assert_eq!(col_info.week_label, format!("S{}", col + 1));
            if col > 0 {
                let changed = col_info.period_index != layout.cols[col - 1].period_index;
                assert_eq!(changed, layout.period_breaks.contains(&col));
            }
        }

        // Exact CSR <-> var_to_cell bijection over every GroupInInterrogation base var.
        let mut seen_from_csr = vec![false; ir.num_base_vars()];
        let mut csr_total = 0usize;
        for row in 0..layout.num_rows {
            for col in 0..layout.num_cols {
                let vars = layout.cell_vars(row, col);
                match layout.cell_kind(row, col).unwrap() {
                    MinimapCellKind::Active {
                        var_len,
                        max_groups,
                        ..
                    } => {
                        assert_eq!(vars.len(), var_len as usize);
                        assert!(var_len > 0);
                        assert!(max_groups >= 1);
                        for &var_id in vars {
                            assert!(
                                !seen_from_csr[var_id.index()],
                                "duplicate BaseVarId in CSR: {var_id:?}"
                            );
                            seen_from_csr[var_id.index()] = true;
                            assert_eq!(layout.var_to_cell[var_id.index()], Some((row, col)));
                        }
                        csr_total += vars.len();
                    }
                    MinimapCellKind::NoInterrogationWeek => {
                        assert!(!layout.cols[col].has_interrogations);
                        assert!(vars.is_empty());
                    }
                    MinimapCellKind::Unavailable => {
                        assert!(vars.is_empty());
                    }
                }
            }
        }
        assert_eq!(csr_total, layout.cell_vars.len());

        let mut expected_group_in_interrogation_vars = 0usize;
        for (var_id, var, _kind) in ir.iter_base_vars() {
            match var {
                Var::GroupInInterrogation { .. } => {
                    expected_group_in_interrogation_vars += 1;
                    assert!(
                        seen_from_csr[var_id.index()],
                        "GroupInInterrogation var {var_id:?} missing from CSR"
                    );
                    assert!(layout.var_to_cell[var_id.index()].is_some());
                }
                Var::StudentInGroup { .. } => {
                    assert!(!seen_from_csr[var_id.index()]);
                    assert!(layout.var_to_cell[var_id.index()].is_none());
                }
            }
        }
        assert_eq!(csr_total, expected_group_in_interrogation_vars);
    }

    #[test]
    fn frame_projection_snapshot_and_base_values() {
        let (_inner, ir, layout) = build_hogwarts_layout();

        // Pick 5 distinct Active cells and 1 Inactive cell to exercise all 6 MinimapCellState variants.
        let mut active_cells: Vec<(usize, usize, u16)> = Vec::new();
        let mut inactive_cell: Option<(usize, usize)> = None;
        for row in 0..layout.num_rows {
            for col in 0..layout.num_cols {
                match layout.cell_kind(row, col).unwrap() {
                    MinimapCellKind::Active { max_groups, .. } => {
                        if active_cells.len() < 5 {
                            active_cells.push((row, col, max_groups));
                        }
                    }
                    MinimapCellKind::NoInterrogationWeek | MinimapCellKind::Unavailable => {
                        if inactive_cell.is_none() {
                            inactive_cell = Some((row, col));
                        }
                    }
                }
            }
        }
        assert_eq!(
            active_cells.len(),
            5,
            "hogwarts must have >= 5 active cells"
        );
        let (inact_r, inact_c) = inactive_cell.expect("hogwarts must have an inactive cell");

        let mut base_states = vec![BaseVarVisualState::Unassigned; ir.num_base_vars()];

        // Cell 0: Unassigned (all Unassigned by default).
        let (r0, c0, _) = active_cells[0];

        // Cell 1: Empty (all Zero, non-root).
        let (r1, c1, _) = active_cells[1];
        for &v in layout.cell_vars(r1, c1) {
            base_states[v.index()] = BaseVarVisualState::Zero;
        }

        // Cell 2: FixedEmpty (all FixedRootZero).
        let (r2, c2, _) = active_cells[2];
        for &v in layout.cell_vars(r2, c2) {
            base_states[v.index()] = BaseVarVisualState::FixedRootZero;
        }

        // Cell 3: Assigned (1 Positive + rest Zero).
        let (r3, c3, max3) = active_cells[3];
        let vars3 = layout.cell_vars(r3, c3);
        for (i, &v) in vars3.iter().enumerate() {
            base_states[v.index()] = if i == 0 {
                BaseVarVisualState::Positive
            } else {
                BaseVarVisualState::Zero
            };
        }

        // Cell 4: FixedAssigned (1 FixedRootPositive + rest FixedRootZero).
        let (r4, c4, max4) = active_cells[4];
        let vars4 = layout.cell_vars(r4, c4);
        for (i, &v) in vars4.iter().enumerate() {
            base_states[v.index()] = if i == 0 {
                BaseVarVisualState::FixedRootPositive
            } else {
                BaseVarVisualState::FixedRootZero
            };
        }

        let conflict_var = vars3[0];
        let snap = VisualSnapshot {
            base_states: base_states.clone(),
            current_epoch: 2,
            num_epochs: 10,
            current_visual_week: Some(layout.num_cols + 42), // out of range -> clamped to last col
            current_epoch_label: "Semaine".to_string(),
            conflict_vars: vec![conflict_var],
            phase: SolverPhase::Constructive,
            stats: SolverStats::default(),
            worker_id: Some(0),
            worker_stats: None,
        };

        let frame = MinimapFrame::from_snapshot(&layout, &snap);
        assert_eq!(
            frame.cell_state(&layout, inact_r, inact_c),
            Some(MinimapCellState::Inactive)
        );
        assert_eq!(
            frame.cell_state(&layout, r0, c0),
            Some(MinimapCellState::Unassigned)
        );
        assert_eq!(
            frame.cell_state(&layout, r1, c1),
            Some(MinimapCellState::Empty)
        );
        assert_eq!(
            frame.cell_state(&layout, r2, c2),
            Some(MinimapCellState::FixedEmpty)
        );
        assert_eq!(
            frame.cell_state(&layout, r3, c3),
            Some(MinimapCellState::Assigned {
                count: 1,
                max_count: max3
            })
        );
        assert_eq!(
            frame.cell_state(&layout, r4, c4),
            Some(MinimapCellState::FixedAssigned {
                count: 1,
                max_count: max4
            })
        );
        assert!(frame.is_conflict(&layout, r3, c3));
        assert!(!frame.is_conflict(&layout, r0, c0));
        assert_eq!(frame.highlighted_week, Some(layout.num_cols - 1));

        // Valid highlighted week is preserved unchanged.
        let mut snap_valid_hl = snap.clone();
        snap_valid_hl.current_visual_week = Some(1);
        let frame_valid_hl = MinimapFrame::from_snapshot(&layout, &snap_valid_hl);
        assert_eq!(frame_valid_hl.highlighted_week, Some(1));

        // from_base_values preserves FixedEmpty and FixedAssigned via root_fixed_mask.
        let root_fixed_mask = extract_root_fixed_mask(&snap);
        let mut base_values = vec![0i64; ir.num_base_vars()];
        base_values[vars3[0].index()] = 1;
        base_values[vars4[0].index()] = 1;

        let incumbent_frame =
            MinimapFrame::from_base_values(&layout, &base_values, Some(&root_fixed_mask));
        assert_eq!(
            incumbent_frame.cell_state(&layout, inact_r, inact_c),
            Some(MinimapCellState::Inactive)
        );
        assert_eq!(
            incumbent_frame.cell_state(&layout, r1, c1),
            Some(MinimapCellState::Empty)
        );
        assert_eq!(
            incumbent_frame.cell_state(&layout, r2, c2),
            Some(MinimapCellState::FixedEmpty)
        );
        assert_eq!(
            incumbent_frame.cell_state(&layout, r3, c3),
            Some(MinimapCellState::Assigned {
                count: 1,
                max_count: max3
            })
        );
        assert_eq!(
            incumbent_frame.cell_state(&layout, r4, c4),
            Some(MinimapCellState::FixedAssigned {
                count: 1,
                max_count: max4
            })
        );
        assert!(!incumbent_frame.is_conflict(&layout, r3, c3));
        assert_eq!(incumbent_frame.highlighted_week, None);

        // Without root_fixed_mask, FixedEmpty/FixedAssigned degrade to Empty/Assigned.
        let unmasked = MinimapFrame::from_base_values(&layout, &base_values, None);
        assert_eq!(
            unmasked.cell_state(&layout, r2, c2),
            Some(MinimapCellState::Empty)
        );
        assert_eq!(
            unmasked.cell_state(&layout, r4, c4),
            Some(MinimapCellState::Assigned {
                count: 1,
                max_count: max4
            })
        );
    }

    #[test]
    fn hit_test_and_format_tooltip_boundaries() {
        let (_inner, ir, layout) = build_hogwarts_layout();
        let w = 560.0_f32;
        let h = 280.0_f32;
        let geom = MinimapGeometry::compute(w, h, &layout).expect("geometry should compute");

        // Corners: (0, 0) and (last_row, last_col).
        assert_eq!(
            hit_test(w, h, geom.col_x[0] + 0.5, geom.row_y[0] + 0.5, &layout),
            Some((0, 0))
        );
        let lr = layout.num_rows - 1;
        let lc = layout.num_cols - 1;
        assert_eq!(
            hit_test(
                w,
                h,
                geom.col_x[lc] + geom.cell_w * 0.5,
                geom.row_y[lr] + geom.cell_h * 0.5,
                &layout
            ),
            Some((lr, lc))
        );

        // Outside padding / left subject band / top accent bar / negative / NaN.
        assert_eq!(hit_test(w, h, 0.0, 0.0, &layout), None);
        assert_eq!(
            hit_test(w, h, geom.padding + 1.0, geom.row_y[0], &layout),
            None
        );
        assert_eq!(
            hit_test(w, h, geom.col_x[0], geom.padding + 1.0, &layout),
            None
        );
        assert_eq!(hit_test(w, h, w - 1.0, geom.row_y[0], &layout), None);
        assert_eq!(hit_test(w, h, geom.col_x[0], h - 1.0, &layout), None);
        assert_eq!(hit_test(w, h, -5.0, 20.0, &layout), None);
        assert_eq!(hit_test(w, h, f32::NAN, 20.0, &layout), None);

        // Tiny / zero / negative dimensions return None cleanly without panicking.
        assert!(MinimapGeometry::compute(0.0, 0.0, &layout).is_none());
        assert!(MinimapGeometry::compute(10.0, 10.0, &layout).is_none());
        assert!(MinimapGeometry::compute(-100.0, 200.0, &layout).is_none());
        assert_eq!(hit_test(10.0, 10.0, 5.0, 5.0, &layout), None);

        // Tooltip contents: active + conflict + week/period + subject/slot.
        let mut active_pos = None;
        let mut no_interrog_pos = None;
        for r in 0..layout.num_rows {
            for c in 0..layout.num_cols {
                match layout.cell_kind(r, c).unwrap() {
                    MinimapCellKind::Active { .. } if active_pos.is_none() => {
                        active_pos = Some((r, c));
                    }
                    MinimapCellKind::NoInterrogationWeek if no_interrog_pos.is_none() => {
                        no_interrog_pos = Some((r, c));
                    }
                    _ => {}
                }
            }
        }
        let (ar, ac) = active_pos.expect("hogwarts should have active cell");
        let var_id = layout.cell_vars(ar, ac)[0];
        let mut states = vec![BaseVarVisualState::Zero; ir.num_base_vars()];
        states[var_id.index()] = BaseVarVisualState::Positive;
        let snap = VisualSnapshot {
            base_states: states,
            current_epoch: 0,
            num_epochs: 1,
            current_visual_week: Some(ac),
            current_epoch_label: "Semaine 1".to_string(),
            conflict_vars: vec![var_id],
            phase: SolverPhase::Constructive,
            stats: SolverStats::default(),
            worker_id: Some(0),
            worker_stats: None,
        };
        let frame = MinimapFrame::from_snapshot(&layout, &snap);

        let tip = format_tooltip(&layout, Some(&frame), ar, ac).expect("tooltip should format");
        let band = &layout.subjects[layout.rows[ar].subject_band];
        assert!(tip.contains(&band.subject_name));
        assert!(tip.contains(&layout.rows[ar].slot_label));
        assert!(tip.contains(&format!("Semaine {}", ac + 1)));
        assert!(tip.contains(&format!("Période {}", layout.cols[ac].period_index + 1)));
        assert!(tip.contains("1 groupe affecté"));
        assert!(tip.contains("Conflit récent"));

        if let Some((vr, vc)) = no_interrog_pos {
            let vac_tip = format_tooltip(&layout, Some(&frame), vr, vc).unwrap();
            assert!(vac_tip.contains("Semaine sans colles"));
            assert!(!vac_tip.contains("Conflit récent"));
        }

        // Out-of-bounds cell returns None.
        assert!(format_tooltip(&layout, Some(&frame), layout.num_rows, 0).is_none());
        assert!(format_tooltip(&layout, Some(&frame), 0, layout.num_cols).is_none());
    }

    #[test]
    fn color_scheme_light_and_dark_valid() {
        let light = MinimapColorScheme::for_theme(false, (0.21, 0.52, 0.89));
        let dark = MinimapColorScheme::for_theme(true, (0.47, 0.68, 0.93));

        for scheme in [light, dark] {
            let semantic = [
                scheme.surface,
                scheme.vacation,
                scheme.unavailable,
                scheme.unassigned,
                scheme.empty,
                scheme.fixed_empty,
                scheme.separator,
                scheme.highlight_column,
                scheme.highlight_bar,
                scheme.conflict,
            ];
            for c in semantic.iter().chain(scheme.subjects.iter()) {
                for ch in [c.red(), c.green(), c.blue(), c.alpha()] {
                    assert!(ch.is_finite() && (0.0..=1.0).contains(&ch));
                }
            }
            // All semantic colors are pairwise distinct.
            for i in 0..semantic.len() {
                for j in (i + 1)..semantic.len() {
                    assert_ne!(
                        semantic[i], semantic[j],
                        "semantic colors {i} and {j} collided"
                    );
                }
            }
            // All 10 subject colors are pairwise distinct.
            for i in 0..scheme.subjects.len() {
                for j in (i + 1)..scheme.subjects.len() {
                    assert_ne!(
                        scheme.subjects[i], scheme.subjects[j],
                        "subject colors {i} and {j} collided"
                    );
                }
            }

            // Opacity modulation & root-fixed desaturation + index wrap-around.
            let low = scheme.subject_fill(0, 1, 3, false);
            let full = scheme.subject_fill(0, 3, 3, false);
            let fixed = scheme.subject_fill(0, 3, 3, true);
            let wrapped = scheme.subject_fill(10, 3, 3, false);
            assert!(full.alpha() > low.alpha());
            assert_ne!(full, fixed);
            assert_eq!(full, wrapped);
        }

        // Light and dark surfaces differ markedly.
        assert!(light.surface.red() > 0.8);
        assert!(dark.surface.red() < 0.25);
    }

    #[test]
    fn compact_density_geometry_and_hit_test_on_small_cards() {
        let (_inner, _ir, layout) = build_hogwarts_layout();

        for (w, h) in [(110.0_f32, 52.0_f32), (120.0, 56.0), (150.0, 68.0)] {
            let compact =
                MinimapGeometry::compute_with_density(w, h, &layout, MinimapDensity::Compact)
                    .unwrap_or_else(|| panic!("compact geometry should compute on {w}x{h}"));
            let standard =
                MinimapGeometry::compute_with_density(w, h, &layout, MinimapDensity::Standard)
                    .unwrap_or_else(|| panic!("standard geometry should compute on {w}x{h}"));

            assert_eq!(compact.padding, 2.0);
            assert_eq!(compact.band_w, 3.0);
            assert_eq!(compact.top_accent_h, 2.0);
            assert_eq!(standard.padding, 6.0);
            assert_eq!(standard.band_w, 6.0);
            assert_eq!(standard.top_accent_h, 3.0);

            assert!(compact.cell_w > 0.0, "cell_w must be > 0 on {w}x{h}");
            assert!(compact.cell_h > 0.0, "cell_h must be > 0 on {w}x{h}");
            assert!(compact.col_step > 0.0);
            assert!(compact.row_step > 0.0);

            // Compact density allocates noticeably more grid area than standard on small cards.
            assert!(compact.grid_w > standard.grid_w);
            assert!(compact.grid_h > standard.grid_h);
            assert!(compact.grid_x + compact.grid_w <= w + 1e-4);
            assert!(compact.grid_y + compact.grid_h <= h + 1e-4);
            assert!(compact.grid_w / w > 0.85);

            // Hit-testing corners succeeds and margin probes return None.
            let lr = layout.num_rows - 1;
            let lc = layout.num_cols - 1;
            assert_eq!(
                hit_test_with_density(
                    w,
                    h,
                    compact.col_x[0] + compact.cell_w * 0.5,
                    compact.row_y[0] + compact.cell_h * 0.5,
                    &layout,
                    MinimapDensity::Compact,
                ),
                Some((0, 0))
            );
            assert_eq!(
                hit_test_with_density(
                    w,
                    h,
                    compact.col_x[lc] + compact.cell_w * 0.5,
                    compact.row_y[lr] + compact.cell_h * 0.5,
                    &layout,
                    MinimapDensity::Compact,
                ),
                Some((lr, lc))
            );
            assert_eq!(
                hit_test_with_density(
                    w,
                    h,
                    compact.padding + 0.5,
                    compact.row_y[0],
                    &layout,
                    MinimapDensity::Compact,
                ),
                None
            );
            assert_eq!(
                hit_test_with_density(
                    w,
                    h,
                    compact.col_x[0],
                    compact.padding + 0.5,
                    &layout,
                    MinimapDensity::Compact,
                ),
                None
            );
        }

        // Degenerate tiny allocations still return None cleanly.
        assert!(
            MinimapGeometry::compute_with_density(8.0, 8.0, &layout, MinimapDensity::Compact)
                .is_none()
        );
    }
}
