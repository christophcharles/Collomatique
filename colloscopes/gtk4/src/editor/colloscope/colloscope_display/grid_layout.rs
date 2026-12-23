use std::ops::Range;

use collomatique_state_colloscopes::TextOrientation;

use super::grid_model::GridModel;

pub(crate) const PERIOD_HEADER_HEIGHT: f64 = 26.0;
pub(crate) const DATE_HEADER_HEIGHT: f64 = 21.0;
pub(crate) const WEEK_NUM_HEADER_HEIGHT: f64 = 25.0;
pub(crate) const ANNOTATION_HEADER_HEIGHT: f64 = 22.0;
pub(crate) const ROW_HEIGHT: f64 = 32.0;
pub(crate) const MAX_VERTICAL_ROW_HEIGHT: f64 = 112.0;
pub(crate) const SUBJECT_GAP: f64 = 6.0;
/// Width of the double-line period separator gap between adjacent periods.
pub(crate) const PERIOD_SEP_WIDTH: f64 = 3.0;

pub(crate) const MIN_SUBJECT_COL_W: f64 = 88.0;
pub(crate) const MAX_SUBJECT_COL_W: f64 = 170.0;
pub(crate) const MIN_TEACHER_COL_W: f64 = 110.0;
pub(crate) const MAX_TEACHER_COL_W: f64 = 200.0;
pub(crate) const MIN_TIME_COL_W: f64 = 96.0;
pub(crate) const MAX_TIME_COL_W: f64 = 155.0;
pub(crate) const MIN_WEEK_COL_W: f64 = 46.0;
pub(crate) const MAX_WEEK_COL_W: f64 = 128.0;

pub(crate) const USER_MIN_FIXED_COL_W: f64 = 48.0;
pub(crate) const USER_MAX_FIXED_COL_W: f64 = 380.0;
pub(crate) const USER_MIN_WEEK_COL_W: f64 = 36.0;
pub(crate) const USER_MAX_WEEK_COL_W: f64 = 200.0;
pub(crate) const RESIZE_HANDLE_HALF_W: f64 = 5.0;

pub(crate) const CELL_H_PADDING: f64 = 10.0;
pub(crate) const WEEK_CELL_H_PADDING: f64 = 8.0;
pub(crate) const WEEK_CELL_V_PADDING: f64 = 6.0;

/// Measured text width hints provided by the widget (or tests).
#[derive(Debug, Clone)]
pub(crate) struct ColumnWidthHints {
    pub max_subject_text_w: f64,
    pub max_teacher_text_w: f64,
    pub max_time_text_w: f64,
    pub max_week_cell_text_w: f64,
    /// For each row index: for `Vertical` rows, the max unrotated horizontal
    /// pixel width of cell texts in that row; for `Horizontal` rows, `0.0`.
    pub row_vertical_text_w: Vec<f64>,
}

impl Default for ColumnWidthHints {
    fn default() -> Self {
        Self {
            max_subject_text_w: 80.0,
            max_teacher_text_w: 110.0,
            max_time_text_w: 95.0,
            max_week_cell_text_w: 36.0,
            row_vertical_text_w: Vec::new(),
        }
    }
}

/// Optional user-chosen column widths overriding the automatic measurements.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct ColumnWidthOverrides {
    pub subject_col_w: Option<f64>,
    pub teacher_col_w: Option<f64>,
    pub time_col_w: Option<f64>,
    pub week_col_w: Option<f64>,
}

/// Interactive column divider that can be dragged or double-clicked to reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResizeHandle {
    Subject,
    Teacher,
    Time,
    Week { col: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FixedColKind {
    Teacher,
    Time,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CornerColKind {
    Subject,
    Teacher,
    Time,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum HitTarget {
    #[default]
    None,
    Cell {
        row: usize,
        col: usize,
    },
    WeekHeader {
        col: usize,
    },
    PeriodHeader {
        period_idx: usize,
    },
    RowHeader {
        row: usize,
        col: FixedColKind,
    },
    SubjectBlockHeader {
        block_idx: usize,
    },
    EmptySubjectRow {
        row: usize,
    },
    CornerHeader {
        col: CornerColKind,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Precomputed pixel geometry for a [`GridModel`].
#[derive(Debug, Clone, Default)]
pub(crate) struct GridLayout {
    pub subject_col_w: f64,
    pub teacher_col_w: f64,
    pub time_col_w: f64,
    pub frozen_left_w: f64,

    pub period_row_y: f64,
    pub period_row_h: f64,
    pub date_row_y: Option<f64>,
    pub date_row_h: f64,
    pub week_num_row_y: f64,
    pub week_num_row_h: f64,
    pub annotation_row_y: Option<f64>,
    pub annotation_row_h: f64,
    pub frozen_top_h: f64,

    pub week_col_w: f64,
    /// Content-space left X of each week column (starting at `frozen_left_w`).
    pub week_col_x: Vec<f64>,
    /// Content-space `(start_x, width)` of each period header span.
    pub period_spans: Vec<(f64, f64)>,

    /// Content-space top Y of each slot row (starting at `frozen_top_h`).
    pub row_y: Vec<f64>,
    /// Height of each slot row (variable when some rows use vertical text).
    pub row_heights: Vec<f64>,
    /// Whether each row is an empty-subject placeholder row.
    pub row_is_placeholder: Vec<bool>,
    /// Content-space `(top_y, height)` of each subject block.
    pub subject_block_spans: Vec<(f64, f64)>,
    /// Content-space `(top_y, height)` of the inter-subject gaps.
    pub subject_gap_spans: Vec<(f64, f64)>,

    pub total_width: f64,
    pub total_height: f64,
}

impl GridLayout {
    pub fn compute(
        model: &GridModel,
        hints: &ColumnWidthHints,
        overrides: ColumnWidthOverrides,
    ) -> Self {
        let auto_subject_w = (hints.max_subject_text_w + CELL_H_PADDING * 2.0)
            .clamp(MIN_SUBJECT_COL_W, MAX_SUBJECT_COL_W)
            .round();
        let auto_teacher_w = (hints.max_teacher_text_w + CELL_H_PADDING * 2.0)
            .clamp(MIN_TEACHER_COL_W, MAX_TEACHER_COL_W)
            .round();
        let auto_time_w = (hints.max_time_text_w + CELL_H_PADDING * 2.0)
            .clamp(MIN_TIME_COL_W, MAX_TIME_COL_W)
            .round();
        let auto_week_w = (hints.max_week_cell_text_w + WEEK_CELL_H_PADDING * 2.0)
            .clamp(MIN_WEEK_COL_W, MAX_WEEK_COL_W)
            .round();

        let subject_col_w = overrides
            .subject_col_w
            .map(|w| w.clamp(USER_MIN_FIXED_COL_W, USER_MAX_FIXED_COL_W).round())
            .unwrap_or(auto_subject_w);
        let teacher_col_w = overrides
            .teacher_col_w
            .map(|w| w.clamp(USER_MIN_FIXED_COL_W, USER_MAX_FIXED_COL_W).round())
            .unwrap_or(auto_teacher_w);
        let time_col_w = overrides
            .time_col_w
            .map(|w| w.clamp(USER_MIN_FIXED_COL_W, USER_MAX_FIXED_COL_W).round())
            .unwrap_or(auto_time_w);
        let week_col_w = overrides
            .week_col_w
            .map(|w| w.clamp(USER_MIN_WEEK_COL_W, USER_MAX_WEEK_COL_W).round())
            .unwrap_or(auto_week_w);

        let frozen_left_w = (subject_col_w + teacher_col_w + time_col_w).round();

        let period_row_y = 0.0;
        let period_row_h = PERIOD_HEADER_HEIGHT;
        let mut cursor_y = period_row_h;

        let (date_row_y, date_row_h) = if model.has_week_dates {
            let y = cursor_y;
            cursor_y += DATE_HEADER_HEIGHT;
            (Some(y), DATE_HEADER_HEIGHT)
        } else {
            (None, 0.0)
        };

        let week_num_row_y = cursor_y;
        let week_num_row_h = WEEK_NUM_HEADER_HEIGHT;
        cursor_y += week_num_row_h;

        let (annotation_row_y, annotation_row_h) = if model.has_annotations {
            let y = cursor_y;
            cursor_y += ANNOTATION_HEADER_HEIGHT;
            (Some(y), ANNOTATION_HEADER_HEIGHT)
        } else {
            (None, 0.0)
        };

        let frozen_top_h = cursor_y;

        // Week columns & period spans
        let mut week_col_x = Vec::with_capacity(model.weeks.len());
        let mut period_spans = Vec::with_capacity(model.periods.len());
        let mut cursor_x = frozen_left_w;

        for (p_idx, period) in model.periods.iter().enumerate() {
            if p_idx > 0 {
                cursor_x += PERIOD_SEP_WIDTH;
            }
            let p_start = cursor_x;
            for _ in 0..period.week_count {
                week_col_x.push(cursor_x);
                cursor_x += week_col_w;
            }
            period_spans.push((p_start, cursor_x - p_start));
        }

        let total_width = cursor_x;

        // Rows, variable row heights, subject blocks & gaps
        let mut row_y = Vec::with_capacity(model.rows.len());
        let mut row_heights = Vec::with_capacity(model.rows.len());
        let mut row_is_placeholder = Vec::with_capacity(model.rows.len());
        let mut subject_block_spans = Vec::with_capacity(model.subject_blocks.len());
        let mut subject_gap_spans =
            Vec::with_capacity(model.subject_blocks.len().saturating_sub(1));
        let mut body_y = frozen_top_h;

        for (b_idx, block) in model.subject_blocks.iter().enumerate() {
            if b_idx > 0 {
                subject_gap_spans.push((body_y, SUBJECT_GAP));
                body_y += SUBJECT_GAP;
            }
            let block_top = body_y;
            for offset in 0..block.row_count {
                let row_idx = block.first_row + offset;
                let rh = match model.rows[row_idx].orientation() {
                    TextOrientation::Vertical => {
                        let text_w = hints
                            .row_vertical_text_w
                            .get(row_idx)
                            .copied()
                            .unwrap_or(0.0);
                        (text_w + WEEK_CELL_V_PADDING * 2.0)
                            .clamp(ROW_HEIGHT, MAX_VERTICAL_ROW_HEIGHT)
                            .round()
                    }
                    TextOrientation::Horizontal => ROW_HEIGHT,
                };
                row_y.push(body_y);
                row_heights.push(rh);
                row_is_placeholder.push(model.rows[row_idx].is_placeholder());
                body_y += rh;
            }
            subject_block_spans.push((block_top, body_y - block_top));
        }

        let total_height = body_y;

        Self {
            subject_col_w,
            teacher_col_w,
            time_col_w,
            frozen_left_w,
            period_row_y,
            period_row_h,
            date_row_y,
            date_row_h,
            week_num_row_y,
            week_num_row_h,
            annotation_row_y,
            annotation_row_h,
            frozen_top_h,
            week_col_w,
            week_col_x,
            period_spans,
            row_y,
            row_heights,
            row_is_placeholder,
            subject_block_spans,
            subject_gap_spans,
            total_width,
            total_height,
        }
    }

    pub fn row_height(&self, row: usize) -> f64 {
        self.row_heights.get(row).copied().unwrap_or(ROW_HEIGHT)
    }

    /// Whether freezing the left columns leaves enough room to view week cells.
    pub fn effective_freeze_left(&self, viewport_w: f64, frozen: bool) -> bool {
        frozen && viewport_w >= self.frozen_left_w + self.week_col_w * 1.5
    }

    /// Whether freezing the top header leaves enough room to view at least two rows.
    pub fn effective_freeze_top(&self, viewport_h: f64, frozen: bool) -> bool {
        frozen && viewport_h >= self.frozen_top_h + ROW_HEIGHT * 2.0
    }

    pub fn max_scroll_x(&self, viewport_w: f64) -> f64 {
        (self.total_width - viewport_w).max(0.0)
    }

    pub fn max_scroll_y(&self, viewport_h: f64) -> f64 {
        (self.total_height - viewport_h).max(0.0)
    }

    pub fn clamp_scroll(
        &self,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
    ) -> (f64, f64) {
        (
            scroll_x.clamp(0.0, self.max_scroll_x(viewport_w)),
            scroll_y.clamp(0.0, self.max_scroll_y(viewport_h)),
        )
    }

    /// Range of week column indices whose X span intersects the visible region.
    pub fn visible_col_range(
        &self,
        scroll_x: f64,
        viewport_w: f64,
        freeze_left: bool,
    ) -> Range<usize> {
        if self.week_col_x.is_empty() {
            return 0..0;
        }
        let min_x = if freeze_left {
            self.frozen_left_w + scroll_x
        } else {
            scroll_x
        };
        let max_x = scroll_x + viewport_w;

        let start = self
            .week_col_x
            .partition_point(|&cx| cx + self.week_col_w <= min_x);
        let end = self.week_col_x.partition_point(|&cx| cx < max_x);
        start.min(end)..end
    }

    /// Range of row indices whose Y span intersects the visible region.
    pub fn visible_row_range(
        &self,
        scroll_y: f64,
        viewport_h: f64,
        freeze_top: bool,
    ) -> Range<usize> {
        if self.row_y.is_empty() {
            return 0..0;
        }
        let min_y = if freeze_top {
            self.frozen_top_h + scroll_y
        } else {
            scroll_y
        };
        let max_y = scroll_y + viewport_h;

        let mut lo = 0usize;
        let mut hi = self.row_y.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.row_y[mid] + self.row_heights[mid] <= min_y {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let start = lo;
        let end = self.row_y.partition_point(|&ry| ry < max_y);
        start.min(end)..end
    }

    fn find_col_at_content_x(&self, content_x: f64) -> Option<usize> {
        if self.week_col_x.is_empty() || content_x < self.frozen_left_w {
            return None;
        }
        let idx = self.week_col_x.partition_point(|&cx| cx <= content_x);
        if idx == 0 {
            return None;
        }
        let col = idx - 1;
        let cx = self.week_col_x[col];
        if content_x >= cx && content_x < cx + self.week_col_w {
            Some(col)
        } else {
            None
        }
    }

    fn find_period_at_content_x(&self, content_x: f64) -> Option<usize> {
        for (idx, &(px, pw)) in self.period_spans.iter().enumerate() {
            if content_x >= px && content_x < px + pw {
                return Some(idx);
            }
        }
        None
    }

    fn find_row_at_content_y(&self, content_y: f64) -> Option<usize> {
        if self.row_y.is_empty() || content_y < self.frozen_top_h {
            return None;
        }
        let idx = self.row_y.partition_point(|&ry| ry <= content_y);
        if idx == 0 {
            return None;
        }
        let row = idx - 1;
        let ry = self.row_y[row];
        if content_y >= ry && content_y < ry + self.row_heights[row] {
            Some(row)
        } else {
            None
        }
    }

    fn find_subject_block_at_content_y(&self, content_y: f64) -> Option<usize> {
        for (idx, &(by, bh)) in self.subject_block_spans.iter().enumerate() {
            if content_y >= by && content_y < by + bh {
                return Some(idx);
            }
        }
        None
    }

    /// Map a widget-space `(x, y)` coordinate to the logical grid target.
    #[allow(clippy::too_many_arguments)]
    pub fn hit_test(
        &self,
        x: f64,
        y: f64,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> HitTarget {
        if x < 0.0 || y < 0.0 || x >= viewport_w || y >= viewport_h {
            return HitTarget::None;
        }

        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let in_frozen_left = freeze_left && x < self.frozen_left_w;
        let in_frozen_top = freeze_top && y < self.frozen_top_h;

        let content_x = if in_frozen_left { x } else { x + scroll_x };
        let content_y = if in_frozen_top { y } else { y + scroll_y };

        if content_x >= self.total_width || content_y >= self.total_height {
            return HitTarget::None;
        }

        let in_left_cols = content_x < self.frozen_left_w;
        let in_top_header = content_y < self.frozen_top_h;

        match (in_left_cols, in_top_header) {
            (true, true) => {
                let col = if content_x < self.subject_col_w {
                    CornerColKind::Subject
                } else if content_x < self.subject_col_w + self.teacher_col_w {
                    CornerColKind::Teacher
                } else {
                    CornerColKind::Time
                };
                HitTarget::CornerHeader { col }
            }
            (false, true) => {
                if content_y < self.period_row_y + self.period_row_h {
                    match self.find_period_at_content_x(content_x) {
                        Some(period_idx) => HitTarget::PeriodHeader { period_idx },
                        None => HitTarget::None,
                    }
                } else {
                    match self.find_col_at_content_x(content_x) {
                        Some(col) => HitTarget::WeekHeader { col },
                        None => HitTarget::None,
                    }
                }
            }
            (true, false) => {
                if content_x < self.subject_col_w {
                    match self.find_subject_block_at_content_y(content_y) {
                        Some(block_idx) => HitTarget::SubjectBlockHeader { block_idx },
                        None => HitTarget::None,
                    }
                } else if let Some(row) = self.find_row_at_content_y(content_y) {
                    if self.row_is_placeholder.get(row).copied().unwrap_or(false) {
                        HitTarget::EmptySubjectRow { row }
                    } else {
                        let col = if content_x < self.subject_col_w + self.teacher_col_w {
                            FixedColKind::Teacher
                        } else {
                            FixedColKind::Time
                        };
                        HitTarget::RowHeader { row, col }
                    }
                } else {
                    HitTarget::None
                }
            }
            (false, false) => {
                if let Some(row) = self.find_row_at_content_y(content_y) {
                    if self.row_is_placeholder.get(row).copied().unwrap_or(false) {
                        HitTarget::EmptySubjectRow { row }
                    } else {
                        match self.find_col_at_content_x(content_x) {
                            Some(col) => HitTarget::Cell { row, col },
                            None => HitTarget::None,
                        }
                    }
                } else {
                    HitTarget::None
                }
            }
        }
    }

    /// Map a widget-space `(x, y)` coordinate to an interactive column resize
    /// divider, if any.
    #[allow(clippy::too_many_arguments)]
    pub fn hit_test_resize_handle(
        &self,
        x: f64,
        y: f64,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<ResizeHandle> {
        if x < 0.0 || y < 0.0 || x >= viewport_w || y >= viewport_h {
            return None;
        }
        if self.total_width <= 0.0 || self.total_height <= 0.0 {
            return None;
        }

        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let in_frozen_top = freeze_top && y < self.frozen_top_h;
        let content_y = if in_frozen_top { y } else { y + scroll_y };
        if content_y >= self.total_height {
            return None;
        }

        // Fixed column dividers (Subject, Teacher, Time) are active across the
        // full table height and checked before Week so `Time` wins right on
        // `frozen_left_w`.
        let fixed_x = if freeze_left { x } else { x + scroll_x };
        let subject_div = self.subject_col_w;
        let teacher_div = self.subject_col_w + self.teacher_col_w;
        let time_div = self.frozen_left_w;

        if (fixed_x - subject_div).abs() <= RESIZE_HANDLE_HALF_W {
            return Some(ResizeHandle::Subject);
        }
        if (fixed_x - teacher_div).abs() <= RESIZE_HANDLE_HALF_W {
            return Some(ResizeHandle::Teacher);
        }
        if (fixed_x - time_div).abs() <= RESIZE_HANDLE_HALF_W {
            return Some(ResizeHandle::Time);
        }

        // Week column dividers are active only in the week header rows below
        // the period banner, and never behind the frozen left pane.
        let week_header_top = self.period_row_y + self.period_row_h;
        if content_y >= week_header_top
            && content_y < self.frozen_top_h
            && (!freeze_left || x >= self.frozen_left_w + RESIZE_HANDLE_HALF_W)
        {
            let content_x = x + scroll_x;
            for (col, &cx) in self.week_col_x.iter().enumerate() {
                let right_edge = cx + self.week_col_w;
                if (content_x - right_edge).abs() <= RESIZE_HANDLE_HALF_W {
                    return Some(ResizeHandle::Week { col });
                }
            }
        }

        None
    }

    /// Widget-space rectangle of a body cell, clipped to the visible body pane.
    /// Returns `None` if the cell is completely scrolled out of view.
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
        let cx = *self.week_col_x.get(col)?;
        let ry = *self.row_y.get(row)?;
        let rh = self.row_height(row);

        let vx = cx - scroll_x;
        let vy = ry - scroll_y;

        let min_x = if self.effective_freeze_left(viewport_w, frozen) {
            self.frozen_left_w
        } else {
            0.0
        };
        let min_y = if self.effective_freeze_top(viewport_h, frozen) {
            self.frozen_top_h
        } else {
            0.0
        };

        let left = vx.max(min_x);
        let top = vy.max(min_y);
        let right = (vx + self.week_col_w).min(viewport_w);
        let bottom = (vy + rh).min(viewport_h);

        if right <= left || bottom <= top {
            return None;
        }

        Some(Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }

    /// Widget-space rectangle of a period banner header, clipped to the visible
    /// top-header pane. Returns `None` if completely scrolled out of view.
    #[allow(clippy::too_many_arguments)]
    pub fn period_header_viewport_rect(
        &self,
        period_idx: usize,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        let &(px, pw) = self.period_spans.get(period_idx)?;
        if pw <= 0.0 || self.period_row_h <= 0.0 {
            return None;
        }
        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let vx = px - scroll_x;
        let vy = if freeze_top {
            self.period_row_y
        } else {
            self.period_row_y - scroll_y
        };

        let min_x = if freeze_left { self.frozen_left_w } else { 0.0 };
        let max_y = if freeze_top {
            self.frozen_top_h.min(viewport_h)
        } else {
            viewport_h
        };

        let left = vx.max(min_x);
        let top = vy.max(0.0);
        let right = (vx + pw).min(viewport_w);
        let bottom = (vy + self.period_row_h).min(max_y);

        if right <= left || bottom <= top {
            return None;
        }

        Some(Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }

    /// Widget-space rectangle of a week header (date, week number, annotation),
    /// clipped to the visible top-header pane. Returns `None` if completely
    /// scrolled out of view.
    #[allow(clippy::too_many_arguments)]
    pub fn week_header_viewport_rect(
        &self,
        col: usize,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        let cx = *self.week_col_x.get(col)?;
        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let header_top = self.period_row_y + self.period_row_h;
        let header_h = self.frozen_top_h - header_top;
        if header_h <= 0.0 {
            return None;
        }

        let vx = cx - scroll_x;
        let vy = if freeze_top {
            header_top
        } else {
            header_top - scroll_y
        };

        let min_x = if freeze_left { self.frozen_left_w } else { 0.0 };
        let max_y = if freeze_top {
            self.frozen_top_h.min(viewport_h)
        } else {
            viewport_h
        };

        let left = vx.max(min_x);
        let top = vy.max(0.0);
        let right = (vx + self.week_col_w).min(viewport_w);
        let bottom = (vy + header_h).min(max_y);

        if right <= left || bottom <= top {
            return None;
        }

        Some(Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }

    /// Widget-space rectangle of a row's Teacher or Time header cell, clipped
    /// to the visible left pane. Returns `None` if completely scrolled out of
    /// view.
    #[allow(clippy::too_many_arguments)]
    pub fn row_header_viewport_rect(
        &self,
        row: usize,
        col: FixedColKind,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        let ry = *self.row_y.get(row)?;
        let rh = self.row_height(row);
        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let (cx, cw) = match col {
            FixedColKind::Teacher => (self.subject_col_w, self.teacher_col_w),
            FixedColKind::Time => (self.subject_col_w + self.teacher_col_w, self.time_col_w),
        };

        let vx = if freeze_left { cx } else { cx - scroll_x };
        let vy = ry - scroll_y;

        let max_x = if freeze_left {
            self.frozen_left_w.min(viewport_w)
        } else {
            viewport_w
        };
        let min_y = if freeze_top { self.frozen_top_h } else { 0.0 };

        let left = vx.max(0.0);
        let top = vy.max(min_y);
        let right = (vx + cw).min(max_x);
        let bottom = (vy + rh).min(viewport_h);

        if right <= left || bottom <= top {
            return None;
        }

        Some(Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }

    /// Widget-space rectangle of a subject block header in the Subject column,
    /// clipped to the visible left pane. Returns `None` if completely scrolled
    /// out of view.
    #[allow(clippy::too_many_arguments)]
    pub fn subject_block_viewport_rect(
        &self,
        block_idx: usize,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        let &(by, bh) = self.subject_block_spans.get(block_idx)?;
        if self.subject_col_w <= 0.0 || bh <= 0.0 {
            return None;
        }
        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let vx = if freeze_left { 0.0 } else { -scroll_x };
        let vy = by - scroll_y;

        let max_x = if freeze_left {
            self.frozen_left_w.min(viewport_w)
        } else {
            viewport_w
        };
        let min_y = if freeze_top { self.frozen_top_h } else { 0.0 };

        let left = vx.max(0.0);
        let top = vy.max(min_y);
        let right = (vx + self.subject_col_w).min(max_x);
        let bottom = (vy + bh).min(viewport_h);

        if right <= left || bottom <= top {
            return None;
        }

        Some(Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }

    /// Widget-space rectangle of a fixed column's corner header cell (Subject,
    /// Teacher, or Time), clipped to the visible corner pane across all four
    /// `(freeze_left, freeze_top)` combinations. Returns `None` if completely
    /// scrolled out of view.
    #[allow(clippy::too_many_arguments)]
    pub fn corner_header_viewport_rect(
        &self,
        col: CornerColKind,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        let (cx, cw) = match col {
            CornerColKind::Subject => (0.0, self.subject_col_w),
            CornerColKind::Teacher => (self.subject_col_w, self.teacher_col_w),
            CornerColKind::Time => (self.subject_col_w + self.teacher_col_w, self.time_col_w),
        };
        let ch = self.frozen_top_h;
        if cw <= 0.0 || ch <= 0.0 {
            return None;
        }

        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let vx = if freeze_left { cx } else { cx - scroll_x };
        let vy = if freeze_top { 0.0 } else { -scroll_y };

        let max_x = if freeze_left {
            self.frozen_left_w.min(viewport_w)
        } else {
            viewport_w
        };
        let max_y = if freeze_top {
            self.frozen_top_h.min(viewport_h)
        } else {
            viewport_h
        };

        let left = vx.max(0.0);
        let top = vy.max(0.0);
        let right = (vx + cw).min(max_x);
        let bottom = (vy + ch).min(max_y);

        if right <= left || bottom <= top {
            return None;
        }

        Some(Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::colloscope::colloscope_display::grid_model::{
        CellState, EmptySubjectRowModel, GridCell, GridPalette, GridRow, PeriodHeaderModel, Rgb,
        SlotRowModel, SubjectBlockModel, WeekColumnModel,
    };
    use collomatique_state_colloscopes::display_config::DisplayConfig;
    use collomatique_state_colloscopes::ids::{Id, PeriodId, SlotId, SubjectId, WeekId};

    fn dummy_model(
        period_weeks: &[usize],
        subject_rows: &[usize],
        has_dates: bool,
        has_annotations: bool,
    ) -> GridModel {
        let palette = GridPalette::from_display_config(&DisplayConfig::default());
        let mut periods = Vec::new();
        let mut weeks = Vec::new();
        let mut global_w = 0usize;

        for (p_idx, &w_count) in period_weeks.iter().enumerate() {
            let pid = unsafe { PeriodId::new((p_idx + 1) as u64) };
            periods.push(PeriodHeaderModel {
                period_id: pid,
                period_index: p_idx,
                first_col: weeks.len(),
                week_count: w_count,
                active_week_count: w_count,
                date_range: None,
                full_title: format!("Période {}", p_idx + 1),
                medium_title: format!("Période {}", p_idx + 1),
                short_title: format!("Période {}", p_idx + 1),
                compact_title: format!("P{}", p_idx + 1),
            });
            for wip in 0..w_count {
                let wid = unsafe { WeekId::new((global_w + 1) as u64) };
                weeks.push(WeekColumnModel {
                    period_id: pid,
                    week_id: wid,
                    period_index: p_idx,
                    week_in_period: wip,
                    global_week_index: global_w,
                    is_period_start: wip == 0,
                    is_period_end: wip + 1 == w_count,
                    has_interrogations: true,
                    number_label: format!("S{}", global_w + 1),
                    date_label: has_dates.then(|| "01/09".to_string()),
                    date_tooltip: None,
                    annotation: (has_annotations && global_w == 0).then(|| "DS".to_string()),
                    column_tint: None,
                    header_bg: palette.header_bg,
                });
                global_w += 1;
            }
        }

        let mut subject_blocks = Vec::new();
        let mut rows = Vec::new();
        let mut slot_counter = 1u64;

        for (s_idx, &r_count) in subject_rows.iter().enumerate() {
            let sid = unsafe { SubjectId::new((s_idx + 1) as u64) };
            subject_blocks.push(SubjectBlockModel {
                subject_id: sid,
                subject_name: format!("Matière {}", s_idx + 1),
                first_row: rows.len(),
                row_count: r_count,
            });
            for r in 0..r_count {
                let slot_id = unsafe { SlotId::new(slot_counter) };
                slot_counter += 1;
                let cells = weeks
                    .iter()
                    .map(|w| GridCell {
                        slot_id,
                        week_id: w.week_id,
                        state: CellState::Editable {
                            text: "1".to_string(),
                            incompat_violations: None,
                        },
                        base_bg: Rgb::new(255, 255, 255),
                        highlight: None,
                    })
                    .collect();
                rows.push(GridRow::Slot(SlotRowModel {
                    slot_id,
                    subject_id: sid,
                    subject_name: format!("Matière {}", s_idx + 1),
                    subject_block_index: s_idx,
                    is_subject_first: r == 0,
                    is_subject_last: r + 1 == r_count,
                    teacher_name: "Alice Martin".to_string(),
                    slot_time: "Lundi 14h00".to_string(),
                    orientation: TextOrientation::Horizontal,
                    row_bg: Rgb::new(255, 255, 255),
                    cells,
                }));
            }
        }

        let total_subject_count = subject_blocks.len();
        GridModel {
            palette,
            periods,
            weeks,
            subject_blocks,
            rows,
            has_week_dates: has_dates,
            has_annotations,
            cell_violations: Default::default(),
            total_teacher_count: 1,
            unassigned_teacher_count: 0,
            total_subject_count,
            no_interrogation_subject_count: 0,
        }
    }

    #[test]
    fn layout_adds_period_separator_and_subject_gaps() {
        let model = dummy_model(&[2, 3], &[2, 2], true, true);
        let layout = GridLayout::compute(
            &model,
            &ColumnWidthHints::default(),
            ColumnWidthOverrides::default(),
        );

        assert_eq!(layout.week_col_x.len(), 5);
        // Adjacent weeks within a period touch cleanly
        assert_eq!(
            layout.week_col_x[1] - layout.week_col_x[0],
            layout.week_col_w
        );
        // Crossing into period 2 adds PERIOD_SEP_WIDTH
        assert_eq!(
            layout.week_col_x[2] - (layout.week_col_x[1] + layout.week_col_w),
            PERIOD_SEP_WIDTH
        );

        assert_eq!(layout.row_y.len(), 4);
        assert_eq!(layout.row_y[1] - layout.row_y[0], ROW_HEIGHT);
        assert_eq!(
            layout.row_y[2] - (layout.row_y[1] + ROW_HEIGHT),
            SUBJECT_GAP
        );
        assert!(layout.date_row_y.is_some());
        assert!(layout.annotation_row_y.is_some());
    }

    #[test]
    fn hit_test_respects_frozen_panes_when_scrolled() {
        let model = dummy_model(&[4, 4], &[5, 5], false, false);
        let layout = GridLayout::compute(
            &model,
            &ColumnWidthHints::default(),
            ColumnWidthOverrides::default(),
        );
        let vw = 900.0;
        let vh = 500.0;
        let scroll_x = layout.week_col_w * 2.0;
        let scroll_y = ROW_HEIGHT * 2.0;

        // Top-left corner stays CornerHeader split by column even when scrolled
        assert_eq!(
            layout.hit_test(10.0, 10.0, scroll_x, scroll_y, vw, vh, true),
            HitTarget::CornerHeader {
                col: CornerColKind::Subject
            }
        );
        assert_eq!(
            layout.hit_test(
                layout.subject_col_w + 10.0,
                10.0,
                scroll_x,
                scroll_y,
                vw,
                vh,
                true
            ),
            HitTarget::CornerHeader {
                col: CornerColKind::Teacher
            }
        );
        assert_eq!(
            layout.hit_test(
                layout.subject_col_w + layout.teacher_col_w + 10.0,
                10.0,
                scroll_x,
                scroll_y,
                vw,
                vh,
                true
            ),
            HitTarget::CornerHeader {
                col: CornerColKind::Time
            }
        );

        // Frozen top week header scrolls horizontally only
        let target = layout.hit_test(
            layout.frozen_left_w + 10.0,
            layout.week_num_row_y + 5.0,
            scroll_x,
            scroll_y,
            vw,
            vh,
            true,
        );
        assert_eq!(target, HitTarget::WeekHeader { col: 2 });

        // Frozen left column scrolls vertically only
        let target = layout.hit_test(
            layout.subject_col_w + 10.0,
            layout.frozen_top_h + 5.0,
            scroll_x,
            scroll_y,
            vw,
            vh,
            true,
        );
        assert_eq!(
            target,
            HitTarget::RowHeader {
                row: 2,
                col: FixedColKind::Teacher
            }
        );

        // Body cell scrolls both ways
        let target = layout.hit_test(
            layout.frozen_left_w + 10.0,
            layout.frozen_top_h + 5.0,
            scroll_x,
            scroll_y,
            vw,
            vh,
            true,
        );
        assert_eq!(target, HitTarget::Cell { row: 2, col: 2 });
    }

    #[test]
    fn hit_test_without_freeze_scrolls_headers_away() {
        let model = dummy_model(&[8], &[10], false, false);
        let layout = GridLayout::compute(
            &model,
            &ColumnWidthHints::default(),
            ColumnWidthOverrides::default(),
        );
        let vw = 900.0;
        let vh = 500.0;
        let scroll_x = layout.frozen_left_w + layout.week_col_w;
        let scroll_y = layout.frozen_top_h + ROW_HEIGHT;

        // At (10, 10) with freeze OFF, we are now in the body at col 1, row 1
        assert_eq!(
            layout.hit_test(10.0, 10.0, scroll_x, scroll_y, vw, vh, false),
            HitTarget::Cell { row: 1, col: 1 }
        );
    }

    #[test]
    fn cell_viewport_rect_returns_none_when_hidden_under_frozen_pane() {
        let model = dummy_model(&[8], &[4], false, false);
        let layout = GridLayout::compute(
            &model,
            &ColumnWidthHints::default(),
            ColumnWidthOverrides::default(),
        );
        let vw = 900.0;
        let vh = 500.0;

        // Scroll column 0 completely behind the frozen left pane
        assert!(
            layout
                .cell_viewport_rect(0, 0, layout.week_col_w * 2.0, 0.0, vw, vh, true)
                .is_none()
        );
        // Column 2 is right at the frozen edge and visible
        let rect = layout
            .cell_viewport_rect(0, 2, layout.week_col_w * 2.0, 0.0, vw, vh, true)
            .expect("column 2 should be visible");
        assert!((rect.x - layout.frozen_left_w).abs() < 1e-6);
        assert!((rect.width - layout.week_col_w).abs() < 1e-6);
    }

    #[test]
    fn variable_row_heights_handle_vertical_and_horizontal_rows() {
        let mut model = dummy_model(&[4], &[3], false, false);
        // Row 0: Horizontal (stays ROW_HEIGHT even if hint is non-zero)
        // Row 1: Vertical with medium text (60 + 12 = 72)
        // Row 2: Vertical with huge text (capped at MAX_VERTICAL_ROW_HEIGHT)
        if let GridRow::Slot(r) = &mut model.rows[0] {
            r.orientation = TextOrientation::Horizontal;
        }
        if let GridRow::Slot(r) = &mut model.rows[1] {
            r.orientation = TextOrientation::Vertical;
        }
        if let GridRow::Slot(r) = &mut model.rows[2] {
            r.orientation = TextOrientation::Vertical;
        }

        let hints = ColumnWidthHints {
            row_vertical_text_w: vec![90.0, 60.0, 240.0],
            ..ColumnWidthHints::default()
        };
        let layout = GridLayout::compute(&model, &hints, ColumnWidthOverrides::default());

        assert_eq!(
            layout.row_heights,
            vec![ROW_HEIGHT, 72.0, MAX_VERTICAL_ROW_HEIGHT]
        );
        assert_eq!(layout.row_y[0], layout.frozen_top_h);
        assert_eq!(layout.row_y[1], layout.frozen_top_h + ROW_HEIGHT);
        assert_eq!(layout.row_y[2], layout.frozen_top_h + ROW_HEIGHT + 72.0);
        assert_eq!(
            layout.subject_block_spans[0].1,
            ROW_HEIGHT + 72.0 + MAX_VERTICAL_ROW_HEIGHT
        );

        let vw = 900.0;
        let vh = 500.0;
        // Hit test near the bottom of tall row 1 still resolves to row 1
        let target = layout.hit_test(
            layout.frozen_left_w + 10.0,
            layout.row_y[1] + 68.0,
            0.0,
            0.0,
            vw,
            vh,
            true,
        );
        assert_eq!(target, HitTarget::Cell { row: 1, col: 0 });

        // cell_viewport_rect height matches row 1's custom height
        let rect = layout
            .cell_viewport_rect(1, 0, 0.0, 0.0, vw, vh, true)
            .expect("row 1 should be visible");
        assert!((rect.height - 72.0).abs() < 1e-6);

        // visible_row_range scrolled partially through row 1 includes row 1 and row 2, not row 0
        let scroll_y = ROW_HEIGHT + 50.0;
        assert_eq!(layout.visible_row_range(scroll_y, 200.0, true), 1..3);
    }

    #[test]
    fn column_width_overrides_clamp_and_preserve_custom_widths() {
        let model = dummy_model(&[4], &[2], false, false);
        let overrides = ColumnWidthOverrides {
            subject_col_w: Some(10.0),  // below min -> USER_MIN_FIXED_COL_W
            teacher_col_w: Some(500.0), // above max -> USER_MAX_FIXED_COL_W
            time_col_w: Some(135.4),    // within range -> rounded to 135.0
            week_col_w: Some(250.0),    // above max -> USER_MAX_WEEK_COL_W
        };
        let layout = GridLayout::compute(&model, &ColumnWidthHints::default(), overrides);

        assert_eq!(layout.subject_col_w, USER_MIN_FIXED_COL_W);
        assert_eq!(layout.teacher_col_w, USER_MAX_FIXED_COL_W);
        assert_eq!(layout.time_col_w, 135.0);
        assert_eq!(layout.week_col_w, USER_MAX_WEEK_COL_W);
        assert_eq!(
            layout.frozen_left_w,
            USER_MIN_FIXED_COL_W + USER_MAX_FIXED_COL_W + 135.0
        );
    }

    #[test]
    fn hit_test_resize_handle_covers_fixed_and_week_dividers() {
        let model = dummy_model(&[6], &[4], true, false);
        let layout = GridLayout::compute(
            &model,
            &ColumnWidthHints::default(),
            ColumnWidthOverrides::default(),
        );
        let vw = 900.0;
        let vh = 500.0;
        let header_y = layout.week_num_row_y + 5.0;
        let body_y = layout.frozen_top_h + 10.0;
        let period_y = layout.period_row_y + 5.0;

        // Fixed column dividers active in both header and body when frozen
        assert_eq!(
            layout.hit_test_resize_handle(layout.subject_col_w, body_y, 0.0, 0.0, vw, vh, true),
            Some(ResizeHandle::Subject)
        );
        assert_eq!(
            layout.hit_test_resize_handle(
                layout.subject_col_w + layout.teacher_col_w,
                header_y,
                0.0,
                0.0,
                vw,
                vh,
                true
            ),
            Some(ResizeHandle::Teacher)
        );
        assert_eq!(
            layout.hit_test_resize_handle(layout.frozen_left_w, body_y, 0.0, 0.0, vw, vh, true),
            Some(ResizeHandle::Time)
        );

        // Fixed column dividers track scroll_x when unfrozen
        let scroll_x = 40.0;
        assert_eq!(
            layout.hit_test_resize_handle(
                layout.subject_col_w - scroll_x,
                body_y,
                scroll_x,
                0.0,
                vw,
                vh,
                false
            ),
            Some(ResizeHandle::Subject)
        );

        // Week divider active in week header rows below period banner
        let week0_right = layout.week_col_x[0] + layout.week_col_w;
        assert_eq!(
            layout.hit_test_resize_handle(week0_right, header_y, 0.0, 0.0, vw, vh, true),
            Some(ResizeHandle::Week { col: 0 })
        );
        // Week divider NOT active in period banner or body cells
        assert_eq!(
            layout.hit_test_resize_handle(week0_right, period_y, 0.0, 0.0, vw, vh, true),
            None
        );
        assert_eq!(
            layout.hit_test_resize_handle(week0_right, body_y, 0.0, 0.0, vw, vh, true),
            None
        );

        // Scrolled week divider aligning with frozen_left_w yields Time, not Week
        assert_eq!(
            layout.hit_test_resize_handle(
                layout.frozen_left_w,
                header_y,
                layout.week_col_w,
                0.0,
                vw,
                vh,
                true
            ),
            Some(ResizeHandle::Time)
        );

        // Hidden scrolled week divider under the frozen left pane is NOT grabbable
        let hidden_scroll_x = layout.week_col_w + 20.0;
        let hidden_widget_x = week0_right - hidden_scroll_x;
        assert!(hidden_widget_x < layout.frozen_left_w - RESIZE_HANDLE_HALF_W);
        assert_eq!(
            layout.hit_test_resize_handle(
                hidden_widget_x,
                header_y,
                hidden_scroll_x,
                0.0,
                vw,
                vh,
                true
            ),
            None
        );
    }

    #[test]
    fn week_header_viewport_rect_respects_freeze_and_scroll() {
        let model = dummy_model(&[8], &[6], true, true);
        let layout = GridLayout::compute(
            &model,
            &ColumnWidthHints::default(),
            ColumnWidthOverrides::default(),
        );
        let vw = 900.0;
        let vh = 500.0;
        let expected_top = layout.period_row_y + layout.period_row_h;
        let expected_h = layout.frozen_top_h - expected_top;

        // Frozen: vertical scrolling does not move the week header
        let rect = layout
            .week_header_viewport_rect(0, 0.0, 120.0, vw, vh, true)
            .expect("week 0 header should remain visible when frozen");
        assert!((rect.x - layout.frozen_left_w).abs() < 1e-6);
        assert!((rect.y - expected_top).abs() < 1e-6);
        assert!((rect.width - layout.week_col_w).abs() < 1e-6);
        assert!((rect.height - expected_h).abs() < 1e-6);

        // Frozen: horizontal scrolling hides col 0 behind frozen_left_w and clips col 1
        assert!(
            layout
                .week_header_viewport_rect(0, layout.week_col_w, 0.0, vw, vh, true)
                .is_none()
        );
        let half_clipped = layout
            .week_header_viewport_rect(1, layout.week_col_w * 1.5, 0.0, vw, vh, true)
            .expect("partially visible week header should clip to frozen_left_w");
        assert!((half_clipped.x - layout.frozen_left_w).abs() < 1e-6);
        assert!((half_clipped.width - layout.week_col_w * 0.5).abs() < 1e-6);

        // Unfrozen: vertical scroll moves header upward and eventually hides it
        let partial_y = expected_top + 10.0;
        let unfrozen_clipped = layout
            .week_header_viewport_rect(0, 0.0, partial_y, vw, vh, false)
            .expect("partially scrolled unfrozen week header should clip at y=0");
        assert!((unfrozen_clipped.y - 0.0).abs() < 1e-6);
        assert!((unfrozen_clipped.height - (expected_h - 10.0)).abs() < 1e-6);
        assert!(
            layout
                .week_header_viewport_rect(0, 0.0, layout.frozen_top_h, vw, vh, false)
                .is_none()
        );

        // Out-of-bounds column returns None
        assert!(
            layout
                .week_header_viewport_rect(99, 0.0, 0.0, vw, vh, true)
                .is_none()
        );
    }

    #[test]
    fn row_header_viewport_rect_respects_freeze_scroll_and_col_kind() {
        let mut model = dummy_model(&[8], &[4], false, false);
        if let GridRow::Slot(r) = &mut model.rows[1] {
            r.orientation = TextOrientation::Vertical;
        }
        let hints = ColumnWidthHints {
            row_vertical_text_w: vec![0.0, 60.0, 0.0, 0.0],
            ..ColumnWidthHints::default()
        };
        let layout = GridLayout::compute(&model, &hints, ColumnWidthOverrides::default());
        let vw = 900.0;
        let vh = 500.0;

        // Frozen: horizontal scroll leaves Teacher and Time at their fixed positions
        // and respects variable row height on row 1 (60 + 12 = 72)
        let teacher_rect = layout
            .row_header_viewport_rect(1, FixedColKind::Teacher, 180.0, 0.0, vw, vh, true)
            .expect("teacher header should be visible");
        assert!((teacher_rect.x - layout.subject_col_w).abs() < 1e-6);
        assert!((teacher_rect.width - layout.teacher_col_w).abs() < 1e-6);
        assert!((teacher_rect.y - layout.row_y[1]).abs() < 1e-6);
        assert!((teacher_rect.height - 72.0).abs() < 1e-6);

        let time_rect = layout
            .row_header_viewport_rect(1, FixedColKind::Time, 180.0, 0.0, vw, vh, true)
            .expect("time header should be visible");
        assert!((time_rect.x - (layout.subject_col_w + layout.teacher_col_w)).abs() < 1e-6);
        assert!((time_rect.width - layout.time_col_w).abs() < 1e-6);
        assert!((time_rect.height - 72.0).abs() < 1e-6);

        // Frozen: vertical scroll hides row 0 behind frozen_top_h and clips row 1
        assert!(
            layout
                .row_header_viewport_rect(0, FixedColKind::Teacher, 0.0, ROW_HEIGHT, vw, vh, true)
                .is_none()
        );
        let clipped_row1 = layout
            .row_header_viewport_rect(1, FixedColKind::Time, 0.0, ROW_HEIGHT + 20.0, vw, vh, true)
            .expect("partially visible row 1 should clip to frozen_top_h");
        assert!((clipped_row1.y - layout.frozen_top_h).abs() < 1e-6);
        assert!((clipped_row1.height - 52.0).abs() < 1e-6);

        // Unfrozen: horizontal scroll can hide Teacher while Time stays visible
        let scroll_past_teacher = layout.subject_col_w + layout.teacher_col_w;
        assert!(
            layout
                .row_header_viewport_rect(
                    0,
                    FixedColKind::Teacher,
                    scroll_past_teacher,
                    0.0,
                    vw,
                    vh,
                    false
                )
                .is_none()
        );
        let unfrozen_time = layout
            .row_header_viewport_rect(
                0,
                FixedColKind::Time,
                scroll_past_teacher,
                0.0,
                vw,
                vh,
                false,
            )
            .expect("time header should sit at x=0 when scrolled past teacher");
        assert!((unfrozen_time.x - 0.0).abs() < 1e-6);
        assert!((unfrozen_time.width - layout.time_col_w).abs() < 1e-6);

        // Out-of-bounds row returns None
        assert!(
            layout
                .row_header_viewport_rect(99, FixedColKind::Teacher, 0.0, 0.0, vw, vh, true)
                .is_none()
        );
    }

    #[test]
    fn period_header_viewport_rect_respects_freeze_scroll_and_clipping() {
        let model = dummy_model(&[4, 6], &[6], true, true);
        let layout = GridLayout::compute(
            &model,
            &ColumnWidthHints::default(),
            ColumnWidthOverrides::default(),
        );
        let vw = 900.0;
        let vh = 500.0;
        let (p0_x, p0_w) = layout.period_spans[0];
        let (p1_x, p1_w) = layout.period_spans[1];

        // Frozen: vertical scroll leaves the period banner anchored at period_row_y
        let rect = layout
            .period_header_viewport_rect(0, 0.0, 120.0, vw, vh, true)
            .expect("period 0 header should remain visible when frozen");
        assert!((rect.x - p0_x).abs() < 1e-6);
        assert!((rect.y - layout.period_row_y).abs() < 1e-6);
        assert!((rect.width - p0_w).abs() < 1e-6);
        assert!((rect.height - layout.period_row_h).abs() < 1e-6);

        // Frozen: horizontal scroll clips period 0 to frozen_left_w, then hides it completely
        let partial_scroll_x = layout.week_col_w * 2.5;
        let clipped_left = layout
            .period_header_viewport_rect(0, partial_scroll_x, 0.0, vw, vh, true)
            .expect("partially visible period 0 should clip to frozen_left_w");
        assert!((clipped_left.x - layout.frozen_left_w).abs() < 1e-6);
        assert!((clipped_left.width - (p0_w - partial_scroll_x)).abs() < 1e-6);
        assert!(
            layout
                .period_header_viewport_rect(0, p0_w, 0.0, vw, vh, true)
                .is_none()
        );

        // Frozen: right edge clips against viewport_w
        let tight_vw = p1_x + layout.week_col_w * 2.0;
        assert!(tight_vw < p1_x + p1_w);
        let clipped_right = layout
            .period_header_viewport_rect(1, 0.0, 0.0, tight_vw, vh, true)
            .expect("period 1 extending past viewport_w should clip on the right");
        assert!((clipped_right.x - p1_x).abs() < 1e-6);
        assert!((clipped_right.width - (tight_vw - p1_x)).abs() < 1e-6);

        // Unfrozen: vertical scroll moves the banner up, clips at y=0, then hides it
        let partial_y = 10.0;
        let unfrozen_y = layout
            .period_header_viewport_rect(0, 0.0, partial_y, vw, vh, false)
            .expect("partially scrolled unfrozen period header should clip at y=0");
        assert!((unfrozen_y.y - 0.0).abs() < 1e-6);
        assert!((unfrozen_y.height - (layout.period_row_h - partial_y)).abs() < 1e-6);
        assert!(
            layout
                .period_header_viewport_rect(0, 0.0, layout.period_row_h, vw, vh, false)
                .is_none()
        );

        // Unfrozen: horizontal scroll clips at x=0 rather than frozen_left_w
        let unfrozen_scroll_x = p0_x + layout.week_col_w;
        let unfrozen_x = layout
            .period_header_viewport_rect(0, unfrozen_scroll_x, 0.0, vw, vh, false)
            .expect("unfrozen period header should clip at x=0");
        assert!((unfrozen_x.x - 0.0).abs() < 1e-6);
        assert!((unfrozen_x.width - (p0_w - layout.week_col_w)).abs() < 1e-6);

        // Out-of-bounds period index returns None
        assert!(
            layout
                .period_header_viewport_rect(99, 0.0, 0.0, vw, vh, true)
                .is_none()
        );
    }

    #[test]
    fn corner_header_viewport_rect_respects_freeze_and_scroll() {
        let model = dummy_model(&[8], &[6], true, true);
        let layout = GridLayout::compute(
            &model,
            &ColumnWidthHints::default(),
            ColumnWidthOverrides::default(),
        );
        let vw = 900.0;
        let vh = 500.0;

        // 1. Both axes frozen: scrolling does not move any corner header
        let subj = layout
            .corner_header_viewport_rect(CornerColKind::Subject, 200.0, 150.0, vw, vh, true)
            .expect("subject corner should stay visible when frozen");
        assert!((subj.x - 0.0).abs() < 1e-6);
        assert!((subj.y - 0.0).abs() < 1e-6);
        assert!((subj.width - layout.subject_col_w).abs() < 1e-6);
        assert!((subj.height - layout.frozen_top_h).abs() < 1e-6);

        let teacher = layout
            .corner_header_viewport_rect(CornerColKind::Teacher, 200.0, 150.0, vw, vh, true)
            .expect("teacher corner should stay visible when frozen");
        assert!((teacher.x - layout.subject_col_w).abs() < 1e-6);
        assert!((teacher.y - 0.0).abs() < 1e-6);
        assert!((teacher.width - layout.teacher_col_w).abs() < 1e-6);
        assert!((teacher.height - layout.frozen_top_h).abs() < 1e-6);

        let time = layout
            .corner_header_viewport_rect(CornerColKind::Time, 200.0, 150.0, vw, vh, true)
            .expect("time corner should stay visible when frozen");
        assert!((time.x - (layout.subject_col_w + layout.teacher_col_w)).abs() < 1e-6);
        assert!((time.y - 0.0).abs() < 1e-6);
        assert!((time.width - layout.time_col_w).abs() < 1e-6);
        assert!((time.height - layout.frozen_top_h).abs() < 1e-6);

        // 2. Neither axis frozen: scrolls both horizontally and vertically
        let scroll_past_subj = layout.subject_col_w;
        assert!(
            layout
                .corner_header_viewport_rect(
                    CornerColKind::Subject,
                    scroll_past_subj,
                    0.0,
                    vw,
                    vh,
                    false
                )
                .is_none()
        );
        let teacher_scrolled = layout
            .corner_header_viewport_rect(
                CornerColKind::Teacher,
                scroll_past_subj + 20.0,
                15.0,
                vw,
                vh,
                false,
            )
            .expect("partially scrolled unfrozen teacher corner should clip at (0, 0)");
        assert!((teacher_scrolled.x - 0.0).abs() < 1e-6);
        assert!((teacher_scrolled.y - 0.0).abs() < 1e-6);
        assert!((teacher_scrolled.width - (layout.teacher_col_w - 20.0)).abs() < 1e-6);
        assert!((teacher_scrolled.height - (layout.frozen_top_h - 15.0)).abs() < 1e-6);
        assert!(
            layout
                .corner_header_viewport_rect(
                    CornerColKind::Teacher,
                    0.0,
                    layout.frozen_top_h,
                    vw,
                    vh,
                    false
                )
                .is_none()
        );

        // 3. freeze_left = true, freeze_top = false (short viewport disables top freeze)
        let short_vh = layout.frozen_top_h + ROW_HEIGHT;
        assert!(layout.effective_freeze_left(vw, true));
        assert!(!layout.effective_freeze_top(short_vh, true));
        let teacher_left_only = layout
            .corner_header_viewport_rect(CornerColKind::Teacher, 200.0, 20.0, vw, short_vh, true)
            .expect("teacher corner should stay fixed horizontally and scroll vertically");
        assert!((teacher_left_only.x - layout.subject_col_w).abs() < 1e-6);
        assert!((teacher_left_only.y - 0.0).abs() < 1e-6);
        assert!((teacher_left_only.width - layout.teacher_col_w).abs() < 1e-6);
        assert!((teacher_left_only.height - (layout.frozen_top_h - 20.0)).abs() < 1e-6);
        assert!(
            layout
                .corner_header_viewport_rect(
                    CornerColKind::Teacher,
                    200.0,
                    layout.frozen_top_h,
                    vw,
                    short_vh,
                    true,
                )
                .is_none()
        );

        // 4. freeze_left = false, freeze_top = true (narrow viewport disables left freeze)
        let narrow_vw = layout.frozen_left_w;
        assert!(!layout.effective_freeze_left(narrow_vw, true));
        assert!(layout.effective_freeze_top(vh, true));
        let teacher_top_only = layout
            .corner_header_viewport_rect(
                CornerColKind::Teacher,
                layout.subject_col_w + 15.0,
                150.0,
                narrow_vw,
                vh,
                true,
            )
            .expect("teacher corner should scroll horizontally and stay fixed vertically");
        assert!((teacher_top_only.x - 0.0).abs() < 1e-6);
        assert!((teacher_top_only.y - 0.0).abs() < 1e-6);
        assert!((teacher_top_only.width - (layout.teacher_col_w - 15.0)).abs() < 1e-6);
        assert!((teacher_top_only.height - layout.frozen_top_h).abs() < 1e-6);
        assert!(
            layout
                .corner_header_viewport_rect(
                    CornerColKind::Teacher,
                    layout.subject_col_w + layout.teacher_col_w,
                    150.0,
                    narrow_vw,
                    vh,
                    true,
                )
                .is_none()
        );
    }

    #[test]
    fn hit_test_placeholder_row_and_subject_corner() {
        let mut model = dummy_model(&[2, 2], &[1], false, false);
        let placeholder_sid = unsafe { SubjectId::new(2) };
        let placeholder_block_idx = model.subject_blocks.len();
        let placeholder_row_idx = model.rows.len();
        model.subject_blocks.push(SubjectBlockModel {
            subject_id: placeholder_sid,
            subject_name: "Physique".to_string(),
            first_row: placeholder_row_idx,
            row_count: 1,
        });
        model
            .rows
            .push(GridRow::EmptySubjectPlaceholder(EmptySubjectRowModel {
                subject_id: placeholder_sid,
                subject_name: "Physique".to_string(),
                subject_block_index: placeholder_block_idx,
                has_eligible_teacher: true,
                row_bg: model.palette.header_bg,
            }));
        model.total_subject_count = 2;

        let layout = GridLayout::compute(
            &model,
            &ColumnWidthHints::default(),
            ColumnWidthOverrides::default(),
        );
        let vw = 900.0;
        let vh = 500.0;
        let py = layout.row_y[placeholder_row_idx] + 10.0;

        assert_eq!(layout.row_is_placeholder, vec![false, true]);

        // Subject corner header
        assert_eq!(
            layout.hit_test(10.0, 10.0, 0.0, 0.0, vw, vh, true),
            HitTarget::CornerHeader {
                col: CornerColKind::Subject
            }
        );

        // Subject column of placeholder row still resolves to SubjectBlockHeader
        assert_eq!(
            layout.hit_test(10.0, py, 0.0, 0.0, vw, vh, true),
            HitTarget::SubjectBlockHeader {
                block_idx: placeholder_block_idx
            }
        );

        // Teacher column, Time column, week cell, and 3px period separator all resolve to EmptySubjectRow
        assert_eq!(
            layout.hit_test(layout.subject_col_w + 10.0, py, 0.0, 0.0, vw, vh, true),
            HitTarget::EmptySubjectRow {
                row: placeholder_row_idx
            }
        );
        assert_eq!(
            layout.hit_test(
                layout.subject_col_w + layout.teacher_col_w + 10.0,
                py,
                0.0,
                0.0,
                vw,
                vh,
                true
            ),
            HitTarget::EmptySubjectRow {
                row: placeholder_row_idx
            }
        );
        assert_eq!(
            layout.hit_test(layout.week_col_x[0] + 10.0, py, 0.0, 0.0, vw, vh, true),
            HitTarget::EmptySubjectRow {
                row: placeholder_row_idx
            }
        );
        // Inside the 3px period separator between week 1 and week 2
        let sep_x = layout.week_col_x[2] - PERIOD_SEP_WIDTH * 0.5;
        assert_eq!(
            layout.hit_test(sep_x, py, 0.0, 0.0, vw, vh, true),
            HitTarget::EmptySubjectRow {
                row: placeholder_row_idx
            }
        );

        // Meanwhile on normal row 0, the 3px period separator returns HitTarget::None
        let row0_y = layout.row_y[0] + 10.0;
        assert_eq!(
            layout.hit_test(sep_x, row0_y, 0.0, 0.0, vw, vh, true),
            HitTarget::None
        );
    }

    #[test]
    fn subject_block_viewport_rect_respects_freeze_scroll_and_clipping() {
        let model = dummy_model(&[8], &[2, 3], false, false);
        let layout = GridLayout::compute(
            &model,
            &ColumnWidthHints::default(),
            ColumnWidthOverrides::default(),
        );
        let vw = 900.0;
        let vh = 500.0;
        let (b0_y, b0_h) = layout.subject_block_spans[0];
        let (b1_y, b1_h) = layout.subject_block_spans[1];

        // Frozen: horizontal scroll keeps block 0 anchored at x=0
        let rect = layout
            .subject_block_viewport_rect(0, 180.0, 0.0, vw, vh, true)
            .expect("block 0 should be visible when frozen");
        assert!((rect.x - 0.0).abs() < 1e-6);
        assert!((rect.y - b0_y).abs() < 1e-6);
        assert!((rect.width - layout.subject_col_w).abs() < 1e-6);
        assert!((rect.height - b0_h).abs() < 1e-6);

        // Frozen: vertical scroll clips block 0 to frozen_top_h, then hides it
        let partial = layout
            .subject_block_viewport_rect(0, 0.0, ROW_HEIGHT, vw, vh, true)
            .expect("partially scrolled block 0 should clip at frozen_top_h");
        assert!((partial.y - layout.frozen_top_h).abs() < 1e-6);
        assert!((partial.height - (b0_h - ROW_HEIGHT)).abs() < 1e-6);
        assert!(
            layout
                .subject_block_viewport_rect(0, 0.0, b0_h, vw, vh, true)
                .is_none()
        );

        // Unfrozen: horizontal scroll clips at x=0 and hides once past subject_col_w
        let unfrozen_x = layout
            .subject_block_viewport_rect(1, 20.0, 0.0, vw, vh, false)
            .expect("partially scrolled unfrozen subject block should clip at x=0");
        assert!((unfrozen_x.x - 0.0).abs() < 1e-6);
        assert!((unfrozen_x.width - (layout.subject_col_w - 20.0)).abs() < 1e-6);
        assert!((unfrozen_x.y - b1_y).abs() < 1e-6);
        assert!((unfrozen_x.height - b1_h).abs() < 1e-6);
        assert!(
            layout
                .subject_block_viewport_rect(1, layout.subject_col_w, 0.0, vw, vh, false)
                .is_none()
        );

        // Out-of-bounds block returns None
        assert!(
            layout
                .subject_block_viewport_rect(99, 0.0, 0.0, vw, vh, true)
                .is_none()
        );
    }
}
