use std::collections::HashMap;
use std::ops::Range;

use collomatique_state_colloscopes::PeriodId;

use super::associations_model::AssociationsModel;

pub(crate) const HEADER_TOP_STRIPE_H: f64 = 3.0;
pub(crate) const HEADER_TITLE_HEIGHT: f64 = 22.0;
pub(crate) const HEADER_SUBTITLE_HEIGHT: f64 = 16.0;
pub(crate) const HEADER_HEIGHT: f64 =
    HEADER_TOP_STRIPE_H + HEADER_TITLE_HEIGHT + HEADER_SUBTITLE_HEIGHT + 6.0;
pub(crate) const ROW_TITLE_HEIGHT: f64 = 20.0;
pub(crate) const ROW_SUBTITLE_HEIGHT: f64 = 16.0;
pub(crate) const ROW_HEIGHT: f64 = 44.0;

pub(crate) const MIN_SUBJECT_COL_W: f64 = 140.0;
pub(crate) const MAX_SUBJECT_COL_W: f64 = 280.0;
pub(crate) const MIN_PERIOD_COL_W: f64 = 124.0;
pub(crate) const MAX_PERIOD_COL_W: f64 = 240.0;

pub(crate) const USER_MIN_COL_W: f64 = 72.0;
pub(crate) const USER_MAX_COL_W: f64 = 400.0;
pub(crate) const RESIZE_HANDLE_HALF_W: f64 = 5.0;

pub(crate) const CELL_H_PADDING: f64 = 10.0;

/// Measured text width hints provided by the widget (or tests).
#[derive(Debug, Clone)]
pub(crate) struct AssociationsWidthHints {
    pub max_subject_w: f64,
    /// Per period column: max pixel width across header title, subtitle, and cell labels.
    pub col_content_w: Vec<f64>,
}

impl Default for AssociationsWidthHints {
    fn default() -> Self {
        Self {
            max_subject_w: 140.0,
            col_content_w: Vec::new(),
        }
    }
}

/// Optional user-chosen column widths overriding the automatic measurements.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct AssociationsWidthOverrides {
    pub subject_col_w: Option<f64>,
    pub period_col_w: HashMap<PeriodId, f64>,
}

/// Interactive column divider that can be dragged or double-clicked to reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResizeHandle {
    SubjectCol,
    PeriodCol(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum HitTarget {
    #[default]
    None,
    Cell {
        row: usize,
        col: usize,
    },
    RowHeader {
        row: usize,
    },
    ColHeader {
        col: usize,
    },
    CornerHeader,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Precomputed pixel geometry for an [`AssociationsModel`].
#[derive(Debug, Clone, Default)]
pub(crate) struct AssociationsLayout {
    pub subject_col_w: f64,
    pub frozen_left_w: f64,
    pub frozen_top_h: f64,

    /// Content-space left X of each period column (starting at `frozen_left_w`).
    pub col_x: Vec<f64>,
    /// Pixel width of each period column.
    pub col_widths: Vec<f64>,

    pub row_count: usize,
    pub total_width: f64,
    pub total_height: f64,
}

impl AssociationsLayout {
    pub fn compute(
        model: &AssociationsModel,
        hints: &AssociationsWidthHints,
        overrides: &AssociationsWidthOverrides,
    ) -> Self {
        let auto_subject = (hints.max_subject_w + CELL_H_PADDING * 2.0)
            .clamp(MIN_SUBJECT_COL_W, MAX_SUBJECT_COL_W);
        let subject_col_w = overrides
            .subject_col_w
            .map(|w| w.clamp(USER_MIN_COL_W, USER_MAX_COL_W))
            .unwrap_or(auto_subject)
            .round();
        let frozen_left_w = subject_col_w;
        let frozen_top_h = HEADER_HEIGHT;

        let mut col_x = Vec::with_capacity(model.periods.len());
        let mut col_widths = Vec::with_capacity(model.periods.len());
        let mut x = frozen_left_w;

        for (idx, period) in model.periods.iter().enumerate() {
            let content_w = hints.col_content_w.get(idx).copied().unwrap_or(108.0);
            let auto_w =
                (content_w + CELL_H_PADDING * 2.0).clamp(MIN_PERIOD_COL_W, MAX_PERIOD_COL_W);
            let w = overrides
                .period_col_w
                .get(&period.period_id)
                .copied()
                .map(|ow| ow.clamp(USER_MIN_COL_W, USER_MAX_COL_W))
                .unwrap_or(auto_w)
                .round();
            col_x.push(x);
            col_widths.push(w);
            x += w;
        }

        let row_count = model.rows.len();
        let total_width = x;
        let total_height = frozen_top_h + row_count as f64 * ROW_HEIGHT;

        Self {
            subject_col_w,
            frozen_left_w,
            frozen_top_h,
            col_x,
            col_widths,
            row_count,
            total_width,
            total_height,
        }
    }

    pub fn row_y(&self, row: usize) -> f64 {
        self.frozen_top_h + row as f64 * ROW_HEIGHT
    }

    /// Only freeze left column when the viewport still has room for data columns.
    pub fn effective_freeze_left(&self, viewport_w: f64, frozen: bool) -> bool {
        frozen && viewport_w > self.frozen_left_w + 80.0
    }

    /// Only freeze top header when the viewport still has room for at least ~2 rows.
    pub fn effective_freeze_top(&self, viewport_h: f64, frozen: bool) -> bool {
        frozen && viewport_h > self.frozen_top_h + ROW_HEIGHT * 2.0
    }

    pub fn max_scroll_x(&self, viewport_w: f64) -> f64 {
        (self.total_width - viewport_w).max(0.0)
    }

    pub fn max_scroll_y(&self, viewport_h: f64) -> f64 {
        (self.total_height - viewport_h).max(0.0)
    }

    pub fn clamp_scroll(&self, sx: f64, sy: f64, viewport_w: f64, viewport_h: f64) -> (f64, f64) {
        (
            sx.clamp(0.0, self.max_scroll_x(viewport_w)),
            sy.clamp(0.0, self.max_scroll_y(viewport_h)),
        )
    }

    pub fn visible_col_range(
        &self,
        scroll_x: f64,
        viewport_w: f64,
        freeze_left: bool,
    ) -> Range<usize> {
        let n = self.col_x.len();
        if n == 0 {
            return 0..0;
        }
        let vis_left = if freeze_left {
            self.frozen_left_w + scroll_x
        } else {
            scroll_x
        };
        let vis_right = scroll_x + viewport_w;

        let start = self
            .col_x
            .iter()
            .zip(&self.col_widths)
            .position(|(&cx, &cw)| cx + cw > vis_left)
            .unwrap_or(n);
        let end = self
            .col_x
            .iter()
            .position(|&cx| cx >= vis_right)
            .unwrap_or(n);
        start.min(end)..end
    }

    pub fn visible_row_range(
        &self,
        scroll_y: f64,
        viewport_h: f64,
        freeze_top: bool,
    ) -> Range<usize> {
        if self.row_count == 0 {
            return 0..0;
        }
        let vis_top = if freeze_top {
            self.frozen_top_h + scroll_y
        } else {
            scroll_y
        };
        let vis_bot = scroll_y + viewport_h;

        let start = ((vis_top - self.frozen_top_h) / ROW_HEIGHT)
            .floor()
            .max(0.0) as usize;
        let end = ((vis_bot - self.frozen_top_h) / ROW_HEIGHT).ceil().max(0.0) as usize;
        start.min(self.row_count)..end.min(self.row_count)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn hit_test(
        &self,
        wx: f64,
        wy: f64,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> HitTarget {
        if wx < 0.0 || wy < 0.0 || wx >= viewport_w || wy >= viewport_h {
            return HitTarget::None;
        }

        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let in_left = if freeze_left {
            wx < self.frozen_left_w
        } else {
            wx + scroll_x < self.frozen_left_w
        };
        let in_top = if freeze_top {
            wy < self.frozen_top_h
        } else {
            wy + scroll_y < self.frozen_top_h
        };

        let content_x = if freeze_left && in_left {
            wx
        } else {
            wx + scroll_x
        };
        let content_y = if freeze_top && in_top {
            wy
        } else {
            wy + scroll_y
        };

        if content_x >= self.total_width || content_y >= self.total_height {
            return HitTarget::None;
        }

        match (in_left, in_top) {
            (true, true) => HitTarget::CornerHeader,
            (false, true) => self
                .find_col_at(content_x)
                .map(|col| HitTarget::ColHeader { col })
                .unwrap_or(HitTarget::None),
            (true, false) => self
                .find_row_at(content_y)
                .map(|row| HitTarget::RowHeader { row })
                .unwrap_or(HitTarget::None),
            (false, false) => match (self.find_row_at(content_y), self.find_col_at(content_x)) {
                (Some(row), Some(col)) => HitTarget::Cell { row, col },
                _ => HitTarget::None,
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn hit_test_resize_handle(
        &self,
        wx: f64,
        wy: f64,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<ResizeHandle> {
        if wx < 0.0 || wy < 0.0 || wx >= viewport_w || wy >= viewport_h {
            return None;
        }

        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let content_y = if freeze_top && wy < self.frozen_top_h {
            wy
        } else {
            wy + scroll_y
        };
        if content_y >= self.total_height {
            return None;
        }

        // Fixed subject column divider
        let subject_div = if freeze_left {
            self.frozen_left_w
        } else {
            self.frozen_left_w - scroll_x
        };
        if (wx - subject_div).abs() <= RESIZE_HANDLE_HALF_W {
            return Some(ResizeHandle::SubjectCol);
        }

        // Period column right dividers (only in the scrollable area)
        let eff_left = if freeze_left { self.frozen_left_w } else { 0.0 };
        if wx > eff_left {
            let content_x = wx + scroll_x;
            for (col, (&cx, &cw)) in self.col_x.iter().zip(&self.col_widths).enumerate() {
                let div = cx + cw;
                if (content_x - div).abs() <= RESIZE_HANDLE_HALF_W {
                    return Some(ResizeHandle::PeriodCol(col));
                }
            }
        }

        None
    }

    #[allow(clippy::too_many_arguments)]
    pub fn cell_viewport_rect(
        &self,
        row: usize,
        col: usize,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        if row >= self.row_count || col >= self.col_x.len() {
            return None;
        }
        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let x = self.col_x[col] - scroll_x;
        let y = self.row_y(row) - scroll_y;
        let w = self.col_widths[col];
        let h = ROW_HEIGHT;

        let clip_left = if freeze_left { self.frozen_left_w } else { 0.0 };
        let clip_top = if freeze_top { self.frozen_top_h } else { 0.0 };

        let vx0 = x.max(clip_left);
        let vy0 = y.max(clip_top);
        let vx1 = (x + w).min(viewport_w);
        let vy1 = (y + h).min(viewport_h);

        if vx1 <= vx0 || vy1 <= vy0 {
            return None;
        }

        Some(Rect {
            x: vx0,
            y: vy0,
            width: vx1 - vx0,
            height: vy1 - vy0,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn row_header_viewport_rect(
        &self,
        row: usize,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        if row >= self.row_count {
            return None;
        }
        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let x = if freeze_left { 0.0 } else { -scroll_x };
        let y = self.row_y(row) - scroll_y;

        let clip_right = if freeze_left {
            self.frozen_left_w.min(viewport_w)
        } else {
            viewport_w
        };
        let clip_top = if freeze_top { self.frozen_top_h } else { 0.0 };

        let vx0 = x.max(0.0);
        let vy0 = y.max(clip_top);
        let vx1 = (x + self.frozen_left_w).min(clip_right);
        let vy1 = (y + ROW_HEIGHT).min(viewport_h);

        if vx1 <= vx0 || vy1 <= vy0 {
            return None;
        }

        Some(Rect {
            x: vx0,
            y: vy0,
            width: vx1 - vx0,
            height: vy1 - vy0,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn col_header_viewport_rect(
        &self,
        col: usize,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        let &cx = self.col_x.get(col)?;
        let &cw = self.col_widths.get(col)?;
        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let x = cx - scroll_x;
        let y = if freeze_top { 0.0 } else { -scroll_y };

        let clip_left = if freeze_left { self.frozen_left_w } else { 0.0 };
        let clip_bottom = if freeze_top {
            self.frozen_top_h.min(viewport_h)
        } else {
            viewport_h
        };

        let vx0 = x.max(clip_left);
        let vy0 = y.max(0.0);
        let vx1 = (x + cw).min(viewport_w);
        let vy1 = (y + self.frozen_top_h).min(clip_bottom);

        if vx1 <= vx0 || vy1 <= vy0 {
            return None;
        }

        Some(Rect {
            x: vx0,
            y: vy0,
            width: vx1 - vx0,
            height: vy1 - vy0,
        })
    }

    /// Widget-space rectangle of the top-left `Matière` corner header,
    /// clipped to the visible viewport. Returns `None` if scrolled out of view.
    #[allow(clippy::too_many_arguments)]
    pub fn corner_header_viewport_rect(
        &self,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let x = if freeze_left { 0.0 } else { -scroll_x };
        let y = if freeze_top { 0.0 } else { -scroll_y };

        let vx0 = x.max(0.0);
        let vy0 = y.max(0.0);
        let vx1 = (x + self.frozen_left_w).min(viewport_w);
        let vy1 = (y + self.frozen_top_h).min(viewport_h);

        if vx1 <= vx0 || vy1 <= vy0 {
            return None;
        }
        Some(Rect {
            x: vx0,
            y: vy0,
            width: vx1 - vx0,
            height: vy1 - vy0,
        })
    }

    fn find_col_at(&self, content_x: f64) -> Option<usize> {
        if content_x < self.frozen_left_w {
            return None;
        }
        for (idx, (&cx, &cw)) in self.col_x.iter().zip(&self.col_widths).enumerate() {
            if content_x >= cx && content_x < cx + cw {
                return Some(idx);
            }
        }
        None
    }

    fn find_row_at(&self, content_y: f64) -> Option<usize> {
        if content_y < self.frozen_top_h {
            return None;
        }
        let idx = ((content_y - self.frozen_top_h) / ROW_HEIGHT).floor() as usize;
        (idx < self.row_count).then_some(idx)
    }
}

#[cfg(test)]
mod tests {
    use collomatique_state::Id;
    use collomatique_state_colloscopes::ids::{PeriodId, SubjectId};

    use super::super::associations_model::{
        AssociationCellState, AssociationPeriodColumn, AssociationSubjectRow,
    };
    use super::super::overview_model::OverviewPalette;
    use super::*;

    fn sample_model(num_rows: usize, num_cols: usize) -> AssociationsModel {
        let palette = OverviewPalette::default();
        let periods: Vec<_> = (0..num_cols)
            .map(|c| AssociationPeriodColumn {
                period_id: unsafe { PeriodId::new((c + 1) as u64) },
                index: c,
                title: format!("Période {}", c + 1),
                subtitle: format!("Semaines {} à {}", c * 4 + 1, (c + 1) * 4),
                full_label: format!("Période {}", c + 1),
                active_subject_count: num_rows,
                associated_subject_count: 0,
                has_previous_period: c > 0,
                copy_previous_tooltip: String::new(),
            })
            .collect();
        let rows: Vec<_> = (0..num_rows)
            .map(|r| AssociationSubjectRow {
                subject_id: unsafe { SubjectId::new((r + 1) as u64) },
                name: format!("Matière {r}"),
                students_per_group_label: String::from("3 élèves / groupe"),
                row_bg: palette.background,
                active_period_count: num_cols,
                associated_period_count: 0,
                cells: vec![AssociationCellState::Unassigned; num_cols],
            })
            .collect();
        AssociationsModel {
            palette,
            periods,
            rows,
            group_lists: Vec::new(),
        }
    }

    #[test]
    fn hit_test_respects_frozen_and_unfrozen_scroll() {
        let model = sample_model(8, 4);
        let hints = AssociationsWidthHints {
            max_subject_w: 150.0,
            col_content_w: vec![120.0; 4],
        };
        let layout =
            AssociationsLayout::compute(&model, &hints, &AssociationsWidthOverrides::default());

        let vw = 600.0;
        let vh = 300.0;

        // Frozen: corner stays pinned even when scrolled.
        assert_eq!(
            layout.hit_test(10.0, 10.0, 90.0, 68.0, vw, vh, true),
            HitTarget::CornerHeader
        );

        // Frozen: row header stays at left and follows vertical scroll.
        assert_eq!(
            layout.hit_test(
                10.0,
                layout.frozen_top_h + 5.0,
                90.0,
                ROW_HEIGHT * 2.0,
                vw,
                vh,
                true
            ),
            HitTarget::RowHeader { row: 2 }
        );

        // Frozen: col header stays at top and follows horizontal scroll.
        assert_eq!(
            layout.hit_test(
                layout.frozen_left_w + 10.0,
                10.0,
                layout.col_widths[0],
                ROW_HEIGHT * 2.0,
                vw,
                vh,
                true
            ),
            HitTarget::ColHeader { col: 1 }
        );

        // Frozen: body cell follows both scrolls.
        assert_eq!(
            layout.hit_test(
                layout.frozen_left_w + 10.0,
                layout.frozen_top_h + 10.0,
                layout.col_widths[0],
                ROW_HEIGHT * 3.0,
                vw,
                vh,
                true
            ),
            HitTarget::Cell { row: 3, col: 1 }
        );

        // Unfrozen: scrolling past subject col & header exposes body cells at top-left.
        assert_eq!(
            layout.hit_test(
                10.0,
                10.0,
                layout.frozen_left_w + layout.col_widths[0],
                layout.frozen_top_h + ROW_HEIGHT,
                vw,
                vh,
                false
            ),
            HitTarget::Cell { row: 1, col: 1 }
        );
    }

    #[test]
    fn resize_handles_work_for_subject_and_period_columns() {
        let model = sample_model(5, 3);
        let hints = AssociationsWidthHints {
            max_subject_w: 150.0,
            col_content_w: vec![120.0; 3],
        };
        let layout =
            AssociationsLayout::compute(&model, &hints, &AssociationsWidthOverrides::default());

        let vw = 700.0;
        let vh = 300.0;

        // Frozen subject divider stays at frozen_left_w even when scrolled horizontally.
        assert_eq!(
            layout.hit_test_resize_handle(layout.frozen_left_w, 20.0, 80.0, 0.0, vw, vh, true),
            Some(ResizeHandle::SubjectCol)
        );

        // Unfrozen subject divider shifts with scroll_x.
        assert_eq!(
            layout.hit_test_resize_handle(
                layout.frozen_left_w - 40.0,
                20.0,
                40.0,
                0.0,
                vw,
                vh,
                false
            ),
            Some(ResizeHandle::SubjectCol)
        );

        // Period 0 right divider.
        let p0_right = layout.col_x[0] + layout.col_widths[0];
        assert_eq!(
            layout.hit_test_resize_handle(p0_right, 20.0, 0.0, 0.0, vw, vh, true),
            Some(ResizeHandle::PeriodCol(0))
        );

        // Below table height returns None.
        assert_eq!(
            layout.hit_test_resize_handle(
                p0_right,
                layout.total_height + 5.0,
                0.0,
                0.0,
                vw,
                vh,
                true
            ),
            None
        );
    }

    #[test]
    fn width_overrides_are_keyed_by_period_id_and_clamped() {
        let model = sample_model(3, 2);
        let p1 = model.periods[1].period_id;
        let mut overrides = AssociationsWidthOverrides {
            subject_col_w: Some(50.0), // clamped up to USER_MIN_COL_W
            ..Default::default()
        };
        overrides.period_col_w.insert(p1, 210.0);

        let layout =
            AssociationsLayout::compute(&model, &AssociationsWidthHints::default(), &overrides);
        assert_eq!(layout.subject_col_w, USER_MIN_COL_W);
        assert_eq!(layout.col_widths[1], 210.0);
        assert_eq!(layout.col_x[1], layout.col_x[0] + layout.col_widths[0]);
    }

    #[test]
    fn header_viewport_rects_clip_properly() {
        let model = sample_model(6, 3);
        let hints = AssociationsWidthHints {
            max_subject_w: 150.0,
            col_content_w: vec![120.0; 3],
        };
        let layout =
            AssociationsLayout::compute(&model, &hints, &AssociationsWidthOverrides::default());

        let vw = 420.0;
        let vh = 240.0;

        // Row header clipped against frozen top when scrolled partway.
        let rh = layout
            .row_header_viewport_rect(0, 60.0, 10.0, vw, vh, true)
            .expect("row 0 header partially visible");
        assert_eq!(rh.x, 0.0);
        assert_eq!(rh.width, layout.frozen_left_w);
        assert_eq!(rh.y, layout.frozen_top_h);
        assert!((rh.height - (ROW_HEIGHT - 10.0)).abs() < 1e-6);

        // Row header scrolled fully out of view behind frozen top -> None.
        assert_eq!(
            layout.row_header_viewport_rect(0, 0.0, ROW_HEIGHT, vw, vh, true),
            None
        );

        // Col header clipped against frozen left.
        let ch = layout
            .col_header_viewport_rect(0, 40.0, 50.0, vw, vh, true)
            .expect("col 0 header partially visible");
        assert_eq!(ch.x, layout.frozen_left_w);
        assert_eq!(ch.y, 0.0);
        assert!((ch.width - (layout.col_widths[0] - 40.0)).abs() < 1e-6);
    }

    #[test]
    fn corner_header_viewport_rect_handles_frozen_unfrozen_and_clipping() {
        let model = sample_model(6, 3);
        let hints = AssociationsWidthHints {
            max_subject_w: 150.0,
            col_content_w: vec![120.0; 3],
        };
        let layout =
            AssociationsLayout::compute(&model, &hints, &AssociationsWidthOverrides::default());

        let vw = 420.0;
        let vh = 240.0;

        // Frozen: corner header stays pinned at (0, 0) regardless of scroll.
        let frozen_rect = layout
            .corner_header_viewport_rect(80.0, 60.0, vw, vh, true)
            .expect("frozen corner header always visible");
        assert_eq!(
            frozen_rect,
            Rect {
                x: 0.0,
                y: 0.0,
                width: layout.frozen_left_w,
                height: layout.frozen_top_h,
            }
        );

        // Unfrozen & partially scrolled: clipped to the remaining visible corner.
        let partial = layout
            .corner_header_viewport_rect(30.0, 10.0, vw, vh, false)
            .expect("partially visible corner header");
        assert_eq!(partial.x, 0.0);
        assert_eq!(partial.y, 0.0);
        assert!((partial.width - (layout.frozen_left_w - 30.0)).abs() < 1e-6);
        assert!((partial.height - (layout.frozen_top_h - 10.0)).abs() < 1e-6);

        // Unfrozen & scrolled fully past horizontally or vertically -> None.
        assert_eq!(
            layout.corner_header_viewport_rect(layout.frozen_left_w, 0.0, vw, vh, false),
            None
        );
        assert_eq!(
            layout.corner_header_viewport_rect(0.0, layout.frozen_top_h, vw, vh, false),
            None
        );

        // Small viewport clips corner header to viewport bounds.
        let clipped = layout
            .corner_header_viewport_rect(0.0, 0.0, 80.0, 20.0, true)
            .expect("corner clipped to small viewport");
        assert_eq!(
            clipped,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 80.0,
                height: 20.0,
            }
        );
    }
}
