//! Pure pixel geometry, hit-testing, and column resizing for the
//! `Élèves × Périodes` incompatibility exceptions canvas.

use std::collections::HashMap;
use std::ops::Range;

use collomatique_state_colloscopes::{PeriodId, StudentId};

use super::model::IncompatExceptionsModel;

pub(crate) const HEADER_TOP_STRIPE_H: f64 = 3.0;
pub(crate) const HEADER_NAME_HEIGHT: f64 = 22.0;
pub(crate) const HEADER_STATUS_HEIGHT: f64 = 16.0;
pub(crate) const HEADER_HEIGHT: f64 =
    HEADER_TOP_STRIPE_H + HEADER_NAME_HEIGHT + HEADER_STATUS_HEIGHT + 6.0;
pub(crate) const ROW_HEIGHT: f64 = 32.0;

pub(crate) const MIN_SURNAME_COL_W: f64 = 100.0;
pub(crate) const MAX_SURNAME_COL_W: f64 = 200.0;
pub(crate) const MIN_FIRSTNAME_COL_W: f64 = 90.0;
pub(crate) const MAX_FIRSTNAME_COL_W: f64 = 180.0;
pub(crate) const MIN_PERIOD_COL_W: f64 = 128.0;
pub(crate) const MAX_PERIOD_COL_W: f64 = 240.0;

pub(crate) const USER_MIN_COL_W: f64 = 56.0;
pub(crate) const USER_MAX_COL_W: f64 = 380.0;
pub(crate) const RESIZE_HANDLE_HALF_W: f64 = 5.0;

pub(crate) const CELL_H_PADDING: f64 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Measured text width hints provided by the widget (or tests).
#[derive(Debug, Clone)]
pub(crate) struct WidthHints {
    pub max_surname_w: f64,
    pub max_firstname_w: f64,
    /// Per period column: max pixel width across header title, subtitle, and cell summaries.
    pub period_content_w: Vec<f64>,
}

impl Default for WidthHints {
    fn default() -> Self {
        Self {
            max_surname_w: 110.0,
            max_firstname_w: 95.0,
            period_content_w: Vec::new(),
        }
    }
}

/// Optional user-chosen column widths overriding the automatic measurements.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct WidthOverrides {
    pub surname_col_w: Option<f64>,
    pub firstname_col_w: Option<f64>,
    pub period_col_w: HashMap<PeriodId, f64>,
}

/// Interactive column divider that can be dragged or double-clicked to reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResizeHandle {
    Surname,
    Firstname,
    Period { col: usize },
}

/// Logical hit targets in the incompatibility exceptions grid.
///
/// Both `Nom` and `Prénom` header cells resolve to [`HitTarget::StudentsHeader`],
/// and clicking either `Nom` or `Prénom` in a student row resolves to [`HitTarget::StudentRow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum HitTarget {
    #[default]
    None,
    StudentsHeader,
    StudentRow(StudentId),
    PeriodHeader(PeriodId),
    Cell(StudentId, PeriodId),
}

/// Precomputed pixel geometry for an [`IncompatExceptionsModel`].
#[derive(Debug, Clone, Default)]
pub(crate) struct ExceptionsLayout {
    pub surname_col_w: f64,
    pub firstname_col_w: f64,
    pub frozen_left_w: f64,
    pub frozen_top_h: f64,

    /// Content-space left X of each period column (starting at `frozen_left_w`).
    pub period_col_x: Vec<f64>,
    /// Pixel width of each period column.
    pub period_col_widths: Vec<f64>,

    pub student_ids: Vec<StudentId>,
    pub period_ids: Vec<PeriodId>,

    pub total_width: f64,
    pub total_height: f64,
}

impl ExceptionsLayout {
    pub fn compute(
        model: &IncompatExceptionsModel,
        hints: &WidthHints,
        overrides: &WidthOverrides,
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

        let mut period_col_x = Vec::with_capacity(model.periods.len());
        let mut period_col_widths = Vec::with_capacity(model.periods.len());
        let mut period_ids = Vec::with_capacity(model.periods.len());
        let mut x = frozen_left_w;

        for (idx, period) in model.periods.iter().enumerate() {
            let content_w = hints.period_content_w.get(idx).copied().unwrap_or(110.0);
            let auto_w =
                (content_w + CELL_H_PADDING * 2.0).clamp(MIN_PERIOD_COL_W, MAX_PERIOD_COL_W);
            let w = overrides
                .period_col_w
                .get(&period.period_id)
                .copied()
                .map(|ow| ow.clamp(USER_MIN_COL_W, USER_MAX_COL_W))
                .unwrap_or(auto_w)
                .round();
            period_col_x.push(x);
            period_col_widths.push(w);
            period_ids.push(period.period_id);
            x += w;
        }

        let student_ids: Vec<StudentId> = model.students.iter().map(|r| r.student_id).collect();
        let total_width = x;
        let total_height = frozen_top_h + student_ids.len() as f64 * ROW_HEIGHT;

        Self {
            surname_col_w,
            firstname_col_w,
            frozen_left_w,
            frozen_top_h,
            period_col_x,
            period_col_widths,
            student_ids,
            period_ids,
            total_width,
            total_height,
        }
    }

    pub fn row_count(&self) -> usize {
        self.student_ids.len()
    }

    pub fn row_y(&self, row: usize) -> f64 {
        self.frozen_top_h + row as f64 * ROW_HEIGHT
    }

    /// Only freeze left columns when the viewport has room beyond `Nom | Prénom`.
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

    pub fn visible_rows(&self, scroll_y: f64, viewport_h: f64, freeze_top: bool) -> Range<usize> {
        let row_count = self.row_count();
        if row_count == 0 {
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
        start.min(row_count)..end.min(row_count)
    }

    pub fn visible_period_col_range(
        &self,
        scroll_x: f64,
        viewport_w: f64,
        freeze_left: bool,
    ) -> Range<usize> {
        let n = self.period_col_x.len();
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
            .period_col_x
            .iter()
            .zip(&self.period_col_widths)
            .position(|(&cx, &cw)| cx + cw > vis_left)
            .unwrap_or(n);
        let end = self
            .period_col_x
            .iter()
            .position(|&cx| cx >= vis_right)
            .unwrap_or(n);
        start.min(end)..end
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
            (true, true) => HitTarget::StudentsHeader,
            (false, true) => self
                .find_period_col_at(content_x)
                .and_then(|col| self.period_ids.get(col).copied())
                .map(HitTarget::PeriodHeader)
                .unwrap_or(HitTarget::None),
            (true, false) => self
                .find_row_at(content_y)
                .and_then(|row| self.student_ids.get(row).copied())
                .map(HitTarget::StudentRow)
                .unwrap_or(HitTarget::None),
            (false, false) => {
                let Some(row) = self.find_row_at(content_y) else {
                    return HitTarget::None;
                };
                let Some(&student_id) = self.student_ids.get(row) else {
                    return HitTarget::None;
                };
                let Some(col) = self.find_period_col_at(content_x) else {
                    return HitTarget::None;
                };
                let Some(&period_id) = self.period_ids.get(col) else {
                    return HitTarget::None;
                };
                HitTarget::Cell(student_id, period_id)
            }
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

        // Fixed left column dividers (Nom | Prénom | scrollable area)
        let surname_div = if freeze_left {
            self.surname_col_w
        } else {
            self.surname_col_w - scroll_x
        };
        if surname_div >= 0.0 && (wx - surname_div).abs() <= RESIZE_HANDLE_HALF_W {
            return Some(ResizeHandle::Surname);
        }

        let firstname_div = if freeze_left {
            self.frozen_left_w
        } else {
            self.frozen_left_w - scroll_x
        };
        if firstname_div >= 0.0 && (wx - firstname_div).abs() <= RESIZE_HANDLE_HALF_W {
            return Some(ResizeHandle::Firstname);
        }

        // Scrollable period column dividers
        let eff_left = if freeze_left { self.frozen_left_w } else { 0.0 };
        if wx > eff_left {
            let content_x = wx + scroll_x;
            for (col, (&cx, &cw)) in self
                .period_col_x
                .iter()
                .zip(&self.period_col_widths)
                .enumerate()
            {
                let div = cx + cw;
                if (content_x - div).abs() <= RESIZE_HANDLE_HALF_W {
                    return Some(ResizeHandle::Period { col });
                }
            }
        }

        None
    }

    /// Widget-space anchor rectangle for any logical [`HitTarget`],
    /// clipped to the visible viewport and freeze panes.
    #[allow(clippy::too_many_arguments)]
    pub fn target_viewport_rect(
        &self,
        target: HitTarget,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        match target {
            HitTarget::None => None,
            HitTarget::StudentsHeader => self
                .students_header_viewport_rect(scroll_x, scroll_y, viewport_w, viewport_h, frozen),
            HitTarget::StudentRow(student_id) => {
                let row = self.student_ids.iter().position(|&id| id == student_id)?;
                self.student_row_viewport_rect(
                    row, scroll_x, scroll_y, viewport_w, viewport_h, frozen,
                )
            }
            HitTarget::PeriodHeader(period_id) => {
                let col = self.period_ids.iter().position(|&id| id == period_id)?;
                self.period_header_viewport_rect(
                    col, scroll_x, scroll_y, viewport_w, viewport_h, frozen,
                )
            }
            HitTarget::Cell(student_id, period_id) => {
                let row = self.student_ids.iter().position(|&id| id == student_id)?;
                let col = self.period_ids.iter().position(|&id| id == period_id)?;
                let &cx = self.period_col_x.get(col)?;
                let &cw = self.period_col_widths.get(col)?;
                self.scrollable_cell_viewport_rect(
                    row, cx, cw, scroll_x, scroll_y, viewport_w, viewport_h, frozen,
                )
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn students_header_viewport_rect(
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

    #[allow(clippy::too_many_arguments)]
    pub fn student_row_viewport_rect(
        &self,
        row: usize,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        if row >= self.row_count() {
            return None;
        }
        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let x = if freeze_left { 0.0 } else { -scroll_x };
        let y = self.row_y(row) - scroll_y;

        let clip_top = if freeze_top { self.frozen_top_h } else { 0.0 };

        let vx0 = x.max(0.0);
        let vy0 = y.max(clip_top);
        let vx1 = (x + self.frozen_left_w).min(viewport_w);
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
    pub fn period_header_viewport_rect(
        &self,
        col: usize,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        let &cx = self.period_col_x.get(col)?;
        let &cw = self.period_col_widths.get(col)?;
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

    #[allow(clippy::too_many_arguments)]
    fn scrollable_cell_viewport_rect(
        &self,
        row: usize,
        col_x: f64,
        col_w: f64,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        if row >= self.row_count() {
            return None;
        }
        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let x = col_x - scroll_x;
        let y = self.row_y(row) - scroll_y;

        let clip_left = if freeze_left { self.frozen_left_w } else { 0.0 };
        let clip_top = if freeze_top { self.frozen_top_h } else { 0.0 };

        let vx0 = x.max(clip_left);
        let vy0 = y.max(clip_top);
        let vx1 = (x + col_w).min(viewport_w);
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

    fn find_period_col_at(&self, content_x: f64) -> Option<usize> {
        for (idx, (&cx, &cw)) in self
            .period_col_x
            .iter()
            .zip(&self.period_col_widths)
            .enumerate()
        {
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
        (idx < self.row_count()).then_some(idx)
    }
}

#[cfg(test)]
mod tests {
    use collomatique_state::Id;
    use collomatique_state_colloscopes::ids::{PeriodId, StudentId};

    use super::super::model::{ExceptionCell, PeriodColumn, StudentRow};
    use super::*;

    fn sample_model(num_students: usize, num_periods: usize) -> IncompatExceptionsModel {
        let periods: Vec<_> = (0..num_periods)
            .map(|c| PeriodColumn {
                period_id: unsafe { PeriodId::new((c + 1) as u64) },
                period_index: c,
                short_title: format!("Période {}", c + 1),
                subtitle: format!("Semaine {}", c + 1),
                full_label: format!("Période {}", c + 1),
                concerned_student_count: num_students,
                override_count: 0,
                header_tooltip: format!("Période {}", c + 1),
                can_duplicate: num_periods >= 2,
                duplicate_tooltip: String::new(),
            })
            .collect();
        let students: Vec<_> = (0..num_students)
            .map(|r| StudentRow {
                student_id: unsafe { StudentId::new((r + 1) as u64) },
                surname: format!("Nom{r}"),
                firstname: format!("Prenom{r}"),
                full_name: format!("Prenom{r} Nom{r}"),
                applicable_incompat_count: 1,
                total_override_count: 0,
                periods_with_overrides_count: 0,
                row_tooltip: format!("Prenom{r} Nom{r}"),
            })
            .collect();
        let cells = vec![vec![ExceptionCell::Inactive; num_periods]; num_students];
        let mut model = IncompatExceptionsModel::default();
        model.students = students;
        model.periods = periods;
        model.cells = cells;
        model
    }

    #[test]
    fn column_widths_clamp_and_respect_overrides() {
        let model = sample_model(5, 3);
        let hints = WidthHints {
            max_surname_w: 100.0,
            max_firstname_w: 80.0,
            period_content_w: vec![40.0, 300.0, 140.0],
        };
        let mut overrides = WidthOverrides::default();
        let layout = ExceptionsLayout::compute(&model, &hints, &overrides);

        assert_eq!(layout.surname_col_w, 120.0);
        assert_eq!(layout.firstname_col_w, 100.0);
        assert_eq!(layout.frozen_left_w, 220.0);
        assert_eq!(layout.period_col_x[0], 220.0);
        assert_eq!(layout.period_col_widths[0], MIN_PERIOD_COL_W);
        assert_eq!(layout.period_col_widths[1], MAX_PERIOD_COL_W);
        assert_eq!(layout.period_col_widths[2], 160.0);

        overrides.surname_col_w = Some(260.0);
        overrides
            .period_col_w
            .insert(model.periods[0].period_id, 300.0);
        let resized = ExceptionsLayout::compute(&model, &hints, &overrides);
        assert_eq!(resized.surname_col_w, 260.0);
        assert_eq!(resized.period_col_widths[0], 300.0);
        assert_eq!(resized.period_col_x[0], resized.frozen_left_w);
    }

    #[test]
    fn hit_test_handles_frozen_and_unfrozen_scroll_and_student_row_span() {
        let model = sample_model(10, 4);
        let layout =
            ExceptionsLayout::compute(&model, &WidthHints::default(), &WidthOverrides::default());
        let vw = 600.0;
        let vh = 240.0;
        let header_y = layout.frozen_top_h / 2.0;

        // Corner header (Nom | Prénom) hits StudentsHeader and returns combined frozen_left_w x frozen_top_h rect
        assert_eq!(
            layout.hit_test(20.0, header_y, 0.0, 0.0, vw, vh, true),
            HitTarget::StudentsHeader
        );
        assert_eq!(
            layout.hit_test(
                layout.surname_col_w + 20.0,
                header_y,
                0.0,
                0.0,
                vw,
                vh,
                true
            ),
            HitTarget::StudentsHeader
        );
        let corner_rect = layout
            .target_viewport_rect(HitTarget::StudentsHeader, 0.0, 0.0, vw, vh, true)
            .expect("visible");
        assert_eq!(corner_rect.x, 0.0);
        assert_eq!(corner_rect.y, 0.0);
        assert_eq!(corner_rect.width, layout.frozen_left_w);
        assert_eq!(corner_rect.height, layout.frozen_top_h);

        // Both Nom and Prénom hit StudentRow and return combined frozen_left_w rect
        let row2_y = layout.row_y(2) + 10.0;
        let st2 = model.students[2].student_id;
        assert_eq!(
            layout.hit_test(15.0, row2_y, 0.0, 0.0, vw, vh, true),
            HitTarget::StudentRow(st2)
        );
        assert_eq!(
            layout.hit_test(layout.surname_col_w + 15.0, row2_y, 0.0, 0.0, vw, vh, true),
            HitTarget::StudentRow(st2)
        );
        let row_rect = layout
            .target_viewport_rect(HitTarget::StudentRow(st2), 0.0, 0.0, vw, vh, true)
            .expect("visible");
        assert_eq!(row_rect.x, 0.0);
        assert_eq!(row_rect.width, layout.frozen_left_w);

        // Frozen left column stays pinned when scrolled horizontally
        assert_eq!(
            layout.hit_test(15.0, row2_y, 120.0, 0.0, vw, vh, true),
            HitTarget::StudentRow(st2)
        );
        // Unfrozen left column scrolls off when scrolled horizontally
        let scrolled_target = layout.hit_test(
            layout.frozen_left_w - 10.0,
            row2_y,
            120.0,
            0.0,
            vw,
            vh,
            false,
        );
        assert!(matches!(scrolled_target, HitTarget::Cell(id, _) if id == st2));

        // Period header & body cell hit tests
        let p1_x = layout.period_col_x[1] + 20.0;
        let p1_id = model.periods[1].period_id;
        assert_eq!(
            layout.hit_test(p1_x, header_y, 0.0, 0.0, vw, vh, true),
            HitTarget::PeriodHeader(p1_id)
        );
        assert_eq!(
            layout.hit_test(p1_x, row2_y, 0.0, 0.0, vw, vh, true),
            HitTarget::Cell(st2, p1_id)
        );
    }

    #[test]
    fn hit_test_resize_handles_all_column_dividers() {
        let model = sample_model(4, 2);
        let layout =
            ExceptionsLayout::compute(&model, &WidthHints::default(), &WidthOverrides::default());
        let vw = 800.0;
        let vh = 260.0;

        assert_eq!(
            layout.hit_test_resize_handle(layout.surname_col_w, 20.0, 0.0, 0.0, vw, vh, true),
            Some(ResizeHandle::Surname)
        );
        assert_eq!(
            layout.hit_test_resize_handle(layout.frozen_left_w, 20.0, 0.0, 0.0, vw, vh, true),
            Some(ResizeHandle::Firstname)
        );
        let p0_end = layout.period_col_x[0] + layout.period_col_widths[0];
        assert_eq!(
            layout.hit_test_resize_handle(p0_end, 20.0, 0.0, 0.0, vw, vh, true),
            Some(ResizeHandle::Period { col: 0 })
        );
        let p1_end = layout.period_col_x[1] + layout.period_col_widths[1];
        assert_eq!(
            layout.hit_test_resize_handle(p1_end, 60.0, 0.0, 0.0, vw, vh, true),
            Some(ResizeHandle::Period { col: 1 })
        );
    }
}
