use std::collections::HashMap;
use std::ops::Range;

use collomatique_state_colloscopes::GroupListId;

use super::overview_model::OverviewModel;

pub(crate) const HEADER_TOP_STRIPE_H: f64 = 3.0;
pub(crate) const HEADER_NAME_HEIGHT: f64 = 22.0;
pub(crate) const HEADER_KIND_HEIGHT: f64 = 15.0;
pub(crate) const HEADER_STATUS_HEIGHT: f64 = 16.0;
pub(crate) const HEADER_HEIGHT: f64 =
    HEADER_TOP_STRIPE_H + HEADER_NAME_HEIGHT + HEADER_KIND_HEIGHT + HEADER_STATUS_HEIGHT + 6.0;
pub(crate) const ROW_HEIGHT: f64 = 32.0;

pub(crate) const MIN_SURNAME_COL_W: f64 = 100.0;
pub(crate) const MAX_SURNAME_COL_W: f64 = 200.0;
pub(crate) const MIN_FIRSTNAME_COL_W: f64 = 90.0;
pub(crate) const MAX_FIRSTNAME_COL_W: f64 = 180.0;
pub(crate) const MIN_GROUP_LIST_COL_W: f64 = 96.0;
pub(crate) const MAX_GROUP_LIST_COL_W: f64 = 220.0;

pub(crate) const USER_MIN_COL_W: f64 = 56.0;
pub(crate) const USER_MAX_COL_W: f64 = 380.0;
pub(crate) const RESIZE_HANDLE_HALF_W: f64 = 5.0;

pub(crate) const CELL_H_PADDING: f64 = 10.0;
pub(crate) const CLEAR_BTN_SIZE: f64 = 20.0;
pub(crate) const CLEAR_BTN_RIGHT_INSET: f64 = 6.0;
pub(crate) const CLEAR_BTN_GAP: f64 = 4.0;

/// Measured text width hints provided by the widget (or tests).
#[derive(Debug, Clone)]
pub(crate) struct OverviewWidthHints {
    pub max_surname_w: f64,
    pub max_firstname_w: f64,
    /// Per column: max pixel width across header title, status label, and group short labels.
    pub col_content_w: Vec<f64>,
}

impl Default for OverviewWidthHints {
    fn default() -> Self {
        Self {
            max_surname_w: 110.0,
            max_firstname_w: 95.0,
            col_content_w: Vec::new(),
        }
    }
}

/// Optional user-chosen column widths overriding the automatic measurements.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct OverviewWidthOverrides {
    pub surname_col_w: Option<f64>,
    pub firstname_col_w: Option<f64>,
    pub group_list_col_w: HashMap<GroupListId, f64>,
}

/// Interactive column divider that can be dragged or double-clicked to reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResizeHandle {
    Surname,
    Firstname,
    GroupList { col: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum HitTarget {
    #[default]
    None,
    Cell {
        row: usize,
        col: usize,
    },
    ColHeader {
        col: usize,
    },
    ColClearButton {
        col: usize,
    },
    RowHeader {
        row: usize,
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

impl Rect {
    pub fn contains(self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

/// Precomputed pixel geometry for an [`OverviewModel`].
#[derive(Debug, Clone, Default)]
pub(crate) struct OverviewLayout {
    pub surname_col_w: f64,
    pub firstname_col_w: f64,
    pub frozen_left_w: f64,
    pub frozen_top_h: f64,

    /// Content-space left X of each group-list column (starting at `frozen_left_w`).
    pub col_x: Vec<f64>,
    /// Pixel width of each group-list column.
    pub col_widths: Vec<f64>,

    pub row_count: usize,
    pub total_width: f64,
    pub total_height: f64,
}

impl OverviewLayout {
    pub fn compute(
        model: &OverviewModel,
        hints: &OverviewWidthHints,
        overrides: &OverviewWidthOverrides,
    ) -> Self {
        let auto_surname = (hints.max_surname_w + CELL_H_PADDING * 2.0)
            .clamp(MIN_SURNAME_COL_W, MAX_SURNAME_COL_W);
        let auto_firstname = (hints.max_firstname_w + CELL_H_PADDING * 2.0)
            .clamp(MIN_FIRSTNAME_COL_W, MAX_FIRSTNAME_COL_W);

        let surname_col_w = overrides
            .surname_col_w
            .map(|w| w.clamp(USER_MIN_COL_W, USER_MAX_COL_W))
            .unwrap_or(auto_surname)
            .round();
        let firstname_col_w = overrides
            .firstname_col_w
            .map(|w| w.clamp(USER_MIN_COL_W, USER_MAX_COL_W))
            .unwrap_or(auto_firstname)
            .round();
        let frozen_left_w = surname_col_w + firstname_col_w;
        let frozen_top_h = HEADER_HEIGHT;

        let mut col_x = Vec::with_capacity(model.columns.len());
        let mut col_widths = Vec::with_capacity(model.columns.len());
        let mut x = frozen_left_w;

        for (idx, col) in model.columns.iter().enumerate() {
            let content_w = hints.col_content_w.get(idx).copied().unwrap_or(88.0);
            let auto_w = (content_w + CELL_H_PADDING * 2.0)
                .clamp(MIN_GROUP_LIST_COL_W, MAX_GROUP_LIST_COL_W);
            let w = overrides
                .group_list_col_w
                .get(&col.group_list_id)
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
            surname_col_w,
            firstname_col_w,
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

    /// Only freeze left columns when the viewport still has room for data columns.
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
                .map(|col| {
                    if self
                        .col_clear_button_rect(col)
                        .is_some_and(|r| r.contains(content_x, content_y))
                    {
                        HitTarget::ColClearButton { col }
                    } else {
                        HitTarget::ColHeader { col }
                    }
                })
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

        // Fixed column dividers (Nom | Prénom | data)
        let surname_div = if freeze_left {
            self.surname_col_w
        } else {
            self.surname_col_w - scroll_x
        };
        if (wx - surname_div).abs() <= RESIZE_HANDLE_HALF_W {
            return Some(ResizeHandle::Surname);
        }

        let firstname_div = if freeze_left {
            self.frozen_left_w
        } else {
            self.frozen_left_w - scroll_x
        };
        if (wx - firstname_div).abs() <= RESIZE_HANDLE_HALF_W {
            return Some(ResizeHandle::Firstname);
        }

        // Group-list column right dividers (only in the scrollable area)
        let eff_left = if freeze_left { self.frozen_left_w } else { 0.0 };
        if wx > eff_left {
            let content_x = wx + scroll_x;
            for (col, (&cx, &cw)) in self.col_x.iter().zip(&self.col_widths).enumerate() {
                let div = cx + cw;
                if (content_x - div).abs() <= RESIZE_HANDLE_HALF_W {
                    return Some(ResizeHandle::GroupList { col });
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

    /// Bounding rect (in content coordinates) of the per-column clear button, positioned
    /// at the top-right of the column header below the top accent stripe and clear of the
    /// column resize handles.
    pub fn col_clear_button_rect(&self, col: usize) -> Option<Rect> {
        let &cx = self.col_x.get(col)?;
        let &cw = self.col_widths.get(col)?;
        let x = cx + cw - CLEAR_BTN_RIGHT_INSET - CLEAR_BTN_SIZE;
        if x < cx + RESIZE_HANDLE_HALF_W {
            return None;
        }
        let name_y = HEADER_TOP_STRIPE_H + 3.0;
        let y = name_y + (HEADER_NAME_HEIGHT - CLEAR_BTN_SIZE) / 2.0;
        Some(Rect {
            x,
            y,
            width: CLEAR_BTN_SIZE,
            height: CLEAR_BTN_SIZE,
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
    use collomatique_state_colloscopes::ids::{GroupListId, StudentId};

    use super::*;
    use crate::editor::colloscope::group_lists_window::overview_model::{
        OverviewCell, OverviewCellState, OverviewColumn, OverviewPalette, OverviewRow,
    };

    fn sample_model(num_rows: usize, num_cols: usize) -> OverviewModel {
        let palette = OverviewPalette::default();
        let columns: Vec<_> = (0..num_cols)
            .map(|c| OverviewColumn {
                group_list_id: unsafe { GroupListId::new((c + 1) as u64) },
                name: format!("Liste {c}"),
                is_prefilled: false,
                kind_label: "Automatique",
                status_label: "Complet".into(),
                unassigned_count: 0,
                has_assignments: true,
                group_count: 3,
                group_short_labels: vec!["1".into(), "2".into(), "3".into()],
            })
            .collect();
        let rows: Vec<_> = (0..num_rows)
            .map(|r| {
                let st_id = unsafe { StudentId::new((r + 1) as u64) };
                OverviewRow {
                    student_id: st_id,
                    surname: format!("Nom{r}"),
                    firstname: format!("Prenom{r}"),
                    full_name: format!("Prenom{r} Nom{r}"),
                    row_bg: palette.background,
                    cells: columns
                        .iter()
                        .map(|c| OverviewCell {
                            student_id: st_id,
                            group_list_id: c.group_list_id,
                            state: OverviewCellState::Unassigned,
                        })
                        .collect(),
                }
            })
            .collect();
        OverviewModel {
            palette,
            columns,
            first_prefilled_col: None,
            rows,
        }
    }

    #[test]
    fn hit_test_respects_frozen_panes_and_scroll() {
        let model = sample_model(10, 4);
        let hints = OverviewWidthHints {
            max_surname_w: 100.0,
            max_firstname_w: 80.0,
            col_content_w: vec![100.0; 4],
        };
        let layout = OverviewLayout::compute(&model, &hints, &OverviewWidthOverrides::default());

        let vw = 600.0;
        let vh = 300.0;

        // Corner header stays at top-left even when scrolled.
        assert_eq!(
            layout.hit_test(10.0, 10.0, 80.0, 64.0, vw, vh, true),
            HitTarget::CornerHeader
        );

        // Row header under frozen left follows vertical scroll.
        assert_eq!(
            layout.hit_test(
                10.0,
                layout.frozen_top_h + 5.0,
                80.0,
                ROW_HEIGHT * 2.0,
                vw,
                vh,
                true
            ),
            HitTarget::RowHeader { row: 2 }
        );

        // Body cell follows both scrolls.
        let cell_x = layout.frozen_left_w + 10.0;
        let cell_y = layout.frozen_top_h + 10.0;
        let scroll_x = layout.col_widths[0];
        let scroll_y = ROW_HEIGHT * 3.0;
        assert_eq!(
            layout.hit_test(cell_x, cell_y, scroll_x, scroll_y, vw, vh, true),
            HitTarget::Cell { row: 3, col: 1 }
        );
    }

    #[test]
    fn width_overrides_are_keyed_by_group_list_id() {
        let model = sample_model(3, 2);
        let gl1 = model.columns[1].group_list_id;
        let mut overrides = OverviewWidthOverrides::default();
        overrides.group_list_col_w.insert(gl1, 180.0);

        let layout = OverviewLayout::compute(&model, &OverviewWidthHints::default(), &overrides);
        assert_eq!(layout.col_widths[1], 180.0);
        assert_eq!(layout.col_x[1], layout.col_x[0] + layout.col_widths[0]);
    }

    #[test]
    fn col_clear_button_hit_test_and_non_overlap_with_resize_handles() {
        let model = sample_model(5, 3);
        let hints = OverviewWidthHints {
            max_surname_w: 100.0,
            max_firstname_w: 80.0,
            col_content_w: vec![100.0; 3],
        };
        let mut overrides = OverviewWidthOverrides::default();
        // Force column 2 down to minimum user width to verify no overlap even when narrow.
        overrides
            .group_list_col_w
            .insert(model.columns[2].group_list_id, USER_MIN_COL_W);
        let layout = OverviewLayout::compute(&model, &hints, &overrides);

        let vw = 800.0;
        let vh = 300.0;

        for col in 0..3 {
            let btn = layout
                .col_clear_button_rect(col)
                .expect("clear button rect should exist for every column");
            let cx = layout.col_x[col];
            let cw = layout.col_widths[col];

            // Inside column header below top stripe, disjoint from both left and right resize handles.
            assert!(btn.y >= HEADER_TOP_STRIPE_H);
            assert!(btn.y + btn.height <= layout.frozen_top_h);
            assert!(btn.x >= cx + RESIZE_HANDLE_HALF_W);
            assert!(btn.x + btn.width <= cx + cw - RESIZE_HANDLE_HALF_W);

            // Hitting center of button returns ColClearButton and never a resize handle.
            let bx = btn.x + btn.width / 2.0;
            let by = btn.y + btn.height / 2.0;
            assert_eq!(
                layout.hit_test(bx, by, 0.0, 0.0, vw, vh, true),
                HitTarget::ColClearButton { col }
            );
            assert_eq!(
                layout.hit_test_resize_handle(bx, by, 0.0, 0.0, vw, vh, true),
                None
            );

            // Hitting outside button in same column header returns ColHeader.
            assert_eq!(
                layout.hit_test(cx + 8.0, layout.frozen_top_h - 6.0, 0.0, 0.0, vw, vh, true),
                HitTarget::ColHeader { col }
            );
        }

        // Scroll horizontally and verify hit_test tracks scrolled column header.
        let scroll_x = layout.col_widths[0];
        let btn1 = layout.col_clear_button_rect(1).unwrap();
        let wx = btn1.x + btn1.width / 2.0 - scroll_x;
        let wy = btn1.y + btn1.height / 2.0;
        assert_eq!(
            layout.hit_test(wx, wy, scroll_x, 0.0, vw, vh, true),
            HitTarget::ColClearButton { col: 1 }
        );
    }
}
