use std::ops::Range;

use super::grid_model::GridModel;

pub(crate) const PERIOD_HEADER_HEIGHT: f64 = 26.0;
pub(crate) const DATE_HEADER_HEIGHT: f64 = 21.0;
pub(crate) const WEEK_NUM_HEADER_HEIGHT: f64 = 25.0;
pub(crate) const ANNOTATION_HEADER_HEIGHT: f64 = 22.0;
pub(crate) const ROW_HEIGHT: f64 = 32.0;
pub(crate) const SUBJECT_GAP: f64 = 6.0;
/// Width of the double-line period separator gap between adjacent periods.
pub(crate) const PERIOD_SEP_WIDTH: f64 = 3.0;

pub(crate) const MIN_SUBJECT_COL_W: f64 = 88.0;
pub(crate) const MAX_SUBJECT_COL_W: f64 = 170.0;
pub(crate) const MIN_TEACHER_COL_W: f64 = 110.0;
pub(crate) const MAX_TEACHER_COL_W: f64 = 200.0;
pub(crate) const MIN_TIME_COL_W: f64 = 96.0;
pub(crate) const MAX_TIME_COL_W: f64 = 155.0;
pub(crate) const MIN_WEEK_COL_W: f64 = 56.0;
pub(crate) const MAX_WEEK_COL_W: f64 = 128.0;

pub(crate) const CELL_H_PADDING: f64 = 10.0;
pub(crate) const WEEK_CELL_H_PADDING: f64 = 8.0;

/// Measured text width hints provided by the widget (or tests).
#[derive(Debug, Clone, Copy)]
pub(crate) struct ColumnWidthHints {
    pub max_subject_text_w: f64,
    pub max_teacher_text_w: f64,
    pub max_time_text_w: f64,
    pub max_week_cell_text_w: f64,
}

impl Default for ColumnWidthHints {
    fn default() -> Self {
        Self {
            max_subject_text_w: 80.0,
            max_teacher_text_w: 110.0,
            max_time_text_w: 95.0,
            max_week_cell_text_w: 36.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FixedColKind {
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
    CornerHeader,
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
    pub row_h: f64,
    /// Content-space `(top_y, height)` of each subject block.
    pub subject_block_spans: Vec<(f64, f64)>,
    /// Content-space `(top_y, height)` of the inter-subject gaps.
    pub subject_gap_spans: Vec<(f64, f64)>,

    pub total_width: f64,
    pub total_height: f64,
}

impl GridLayout {
    pub fn compute(model: &GridModel, hints: ColumnWidthHints) -> Self {
        let subject_col_w = (hints.max_subject_text_w + CELL_H_PADDING * 2.0)
            .clamp(MIN_SUBJECT_COL_W, MAX_SUBJECT_COL_W);
        let teacher_col_w = (hints.max_teacher_text_w + CELL_H_PADDING * 2.0)
            .clamp(MIN_TEACHER_COL_W, MAX_TEACHER_COL_W);
        let time_col_w =
            (hints.max_time_text_w + CELL_H_PADDING * 2.0).clamp(MIN_TIME_COL_W, MAX_TIME_COL_W);
        let frozen_left_w = (subject_col_w + teacher_col_w + time_col_w).round();

        let week_col_w = (hints.max_week_cell_text_w + WEEK_CELL_H_PADDING * 2.0)
            .clamp(MIN_WEEK_COL_W, MAX_WEEK_COL_W)
            .round();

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

        // Rows, subject blocks & gaps
        let mut row_y = Vec::with_capacity(model.rows.len());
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
            for _ in 0..block.row_count {
                row_y.push(body_y);
                body_y += ROW_HEIGHT;
            }
            subject_block_spans.push((block_top, body_y - block_top));
        }

        let total_height = body_y;

        Self {
            subject_col_w: subject_col_w.round(),
            teacher_col_w: teacher_col_w.round(),
            time_col_w: time_col_w.round(),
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
            row_h: ROW_HEIGHT,
            subject_block_spans,
            subject_gap_spans,
            total_width,
            total_height,
        }
    }

    /// Whether freezing the left columns leaves enough room to view week cells.
    pub fn effective_freeze_left(&self, viewport_w: f64, frozen: bool) -> bool {
        frozen && viewport_w >= self.frozen_left_w + self.week_col_w * 1.5
    }

    /// Whether freezing the top header leaves enough room to view at least two rows.
    pub fn effective_freeze_top(&self, viewport_h: f64, frozen: bool) -> bool {
        frozen && viewport_h >= self.frozen_top_h + self.row_h * 2.0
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

        let start = self.row_y.partition_point(|&ry| ry + self.row_h <= min_y);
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
        if content_y >= ry && content_y < ry + self.row_h {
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
            (true, true) => HitTarget::CornerHeader,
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
                    let col = if content_x < self.subject_col_w + self.teacher_col_w {
                        FixedColKind::Teacher
                    } else {
                        FixedColKind::Time
                    };
                    HitTarget::RowHeader { row, col }
                } else {
                    HitTarget::None
                }
            }
            (false, false) => match (
                self.find_row_at_content_y(content_y),
                self.find_col_at_content_x(content_x),
            ) {
                (Some(row), Some(col)) => HitTarget::Cell { row, col },
                _ => HitTarget::None,
            },
        }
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
        let bottom = (vy + self.row_h).min(viewport_h);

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
        CellState, GridCell, GridPalette, PeriodHeaderModel, Rgb, SlotRowModel, SubjectBlockModel,
        WeekColumnModel,
    };
    use collomatique_state_colloscopes::export_config::ExportConfig;
    use collomatique_state_colloscopes::ids::{Id, PeriodId, SlotId, SubjectId, WeekId};

    fn dummy_model(
        period_weeks: &[usize],
        subject_rows: &[usize],
        has_dates: bool,
        has_annotations: bool,
    ) -> GridModel {
        let palette = GridPalette::from_export_config(&ExportConfig::default());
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
                rows.push(SlotRowModel {
                    slot_id,
                    subject_id: sid,
                    subject_name: format!("Matière {}", s_idx + 1),
                    subject_block_index: s_idx,
                    is_subject_first: r == 0,
                    is_subject_last: r + 1 == r_count,
                    teacher_name: "Alice Martin".to_string(),
                    slot_time: "Lundi 14h00".to_string(),
                    row_bg: Rgb::new(255, 255, 255),
                    cells,
                });
            }
        }

        GridModel {
            palette,
            periods,
            weeks,
            subject_blocks,
            rows,
            has_week_dates: has_dates,
            has_annotations,
            cell_violations: Default::default(),
        }
    }

    #[test]
    fn layout_adds_period_separator_and_subject_gaps() {
        let model = dummy_model(&[2, 3], &[2, 2], true, true);
        let layout = GridLayout::compute(&model, ColumnWidthHints::default());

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
        let layout = GridLayout::compute(&model, ColumnWidthHints::default());
        let vw = 900.0;
        let vh = 500.0;
        let scroll_x = layout.week_col_w * 2.0;
        let scroll_y = ROW_HEIGHT * 2.0;

        // Top-left corner stays CornerHeader even when scrolled
        assert_eq!(
            layout.hit_test(10.0, 10.0, scroll_x, scroll_y, vw, vh, true),
            HitTarget::CornerHeader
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
        let layout = GridLayout::compute(&model, ColumnWidthHints::default());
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
        let layout = GridLayout::compute(&model, ColumnWidthHints::default());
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
}
