use std::collections::HashMap;
use std::ops::Range;

use collomatique_state_colloscopes::{PeriodId, StudentId};

use super::info_model::StudentsInfoModel;
use super::students_layout::{
    CELL_H_PADDING, HEADER_HEIGHT, MAX_FIRSTNAME_COL_W, MAX_SURNAME_COL_W, MIN_FIRSTNAME_COL_W,
    MIN_SURNAME_COL_W, RESIZE_HANDLE_HALF_W, ROW_HEIGHT, Rect, USER_MAX_COL_W, USER_MIN_COL_W,
};

pub(crate) const MIN_EMAIL_COL_W: f64 = 150.0;
pub(crate) const MAX_EMAIL_COL_W: f64 = 280.0;
pub(crate) const MIN_TEL_COL_W: f64 = 110.0;
pub(crate) const MAX_TEL_COL_W: f64 = 170.0;
pub(crate) const MIN_PERIOD_COL_W: f64 = 64.0;
pub(crate) const MAX_PERIOD_COL_W: f64 = 120.0;

/// Measured text width hints provided by the widget (or tests).
#[derive(Debug, Clone)]
pub(crate) struct InfoWidthHints {
    pub max_surname_w: f64,
    pub max_firstname_w: f64,
    pub max_email_w: f64,
    pub max_tel_w: f64,
    /// Per period column: max pixel width across header title and subtitle.
    pub period_content_w: Vec<f64>,
}

impl Default for InfoWidthHints {
    fn default() -> Self {
        Self {
            max_surname_w: 110.0,
            max_firstname_w: 95.0,
            max_email_w: 160.0,
            max_tel_w: 100.0,
            period_content_w: Vec::new(),
        }
    }
}

/// Optional user-chosen column widths overriding the automatic measurements.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct InfoWidthOverrides {
    pub surname_col_w: Option<f64>,
    pub firstname_col_w: Option<f64>,
    pub email_col_w: Option<f64>,
    pub tel_col_w: Option<f64>,
    pub period_col_w: HashMap<PeriodId, f64>,
}

/// Interactive column divider that can be dragged or double-clicked to reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InfoResizeHandle {
    Surname,
    Firstname,
    Email,
    Tel,
    Period { col: usize },
}

/// Unified logical hit targets in the "Infos et présences" grid.
///
/// Both `Nom` and `Prénom` header cells resolve to [`InfoHitTarget::StudentsHeader`],
/// both `Nom` and `Prénom` cells of a student's row resolve to [`InfoHitTarget::StudentRow`],
/// and `E-mail` / `Téléphone` column headers are non-clickable (`InfoHitTarget::None`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum InfoHitTarget {
    #[default]
    None,
    StudentsHeader,
    StudentRow(StudentId),
    EmailCell(StudentId),
    TelCell(StudentId),
    PeriodHeader(PeriodId),
    PeriodCell(StudentId, PeriodId),
}

/// Precomputed pixel geometry for a [`StudentsInfoModel`].
#[derive(Debug, Clone, Default)]
pub(crate) struct InfoLayout {
    pub surname_col_w: f64,
    pub firstname_col_w: f64,
    pub frozen_left_w: f64,
    pub frozen_top_h: f64,

    pub email_col_x: f64,
    pub email_col_w: f64,
    pub tel_col_x: f64,
    pub tel_col_w: f64,

    /// Content-space left X of each period column (starting after `Téléphone`).
    pub period_col_x: Vec<f64>,
    /// Pixel width of each period column.
    pub period_col_widths: Vec<f64>,

    pub student_ids: Vec<StudentId>,
    pub period_ids: Vec<PeriodId>,

    pub total_width: f64,
    pub total_height: f64,
}

impl InfoLayout {
    pub fn compute(
        model: &StudentsInfoModel,
        hints: &InfoWidthHints,
        overrides: &InfoWidthOverrides,
    ) -> Self {
        let auto_surname = (hints.max_surname_w + CELL_H_PADDING * 2.0)
            .clamp(MIN_SURNAME_COL_W, MAX_SURNAME_COL_W);
        let auto_firstname = (hints.max_firstname_w + CELL_H_PADDING * 2.0)
            .clamp(MIN_FIRSTNAME_COL_W, MAX_FIRSTNAME_COL_W);
        let auto_email =
            (hints.max_email_w + CELL_H_PADDING * 2.0).clamp(MIN_EMAIL_COL_W, MAX_EMAIL_COL_W);
        let auto_tel = (hints.max_tel_w + CELL_H_PADDING * 2.0).clamp(MIN_TEL_COL_W, MAX_TEL_COL_W);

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

        let email_col_x = frozen_left_w;
        let email_col_w = overrides
            .email_col_w
            .map(|w| w.clamp(USER_MIN_COL_W, USER_MAX_COL_W))
            .unwrap_or(auto_email)
            .round();

        let tel_col_x = email_col_x + email_col_w;
        let tel_col_w = overrides
            .tel_col_w
            .map(|w| w.clamp(USER_MIN_COL_W, USER_MAX_COL_W))
            .unwrap_or(auto_tel)
            .round();

        let mut period_col_x = Vec::with_capacity(model.periods.len());
        let mut period_col_widths = Vec::with_capacity(model.periods.len());
        let mut period_ids = Vec::with_capacity(model.periods.len());
        let mut x = tel_col_x + tel_col_w;

        for (idx, period) in model.periods.iter().enumerate() {
            let content_w = hints.period_content_w.get(idx).copied().unwrap_or(56.0);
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
            email_col_x,
            email_col_w,
            tel_col_x,
            tel_col_w,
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
    ) -> InfoHitTarget {
        if wx < 0.0 || wy < 0.0 || wx >= viewport_w || wy >= viewport_h {
            return InfoHitTarget::None;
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
            return InfoHitTarget::None;
        }

        match (in_left, in_top) {
            (true, true) => InfoHitTarget::StudentsHeader,
            (false, true) => {
                // E-mail and Téléphone column headers are non-clickable.
                self.find_period_col_at(content_x)
                    .and_then(|col| self.period_ids.get(col).copied())
                    .map(InfoHitTarget::PeriodHeader)
                    .unwrap_or(InfoHitTarget::None)
            }
            (true, false) => self
                .find_row_at(content_y)
                .and_then(|row| self.student_ids.get(row).copied())
                .map(InfoHitTarget::StudentRow)
                .unwrap_or(InfoHitTarget::None),
            (false, false) => {
                let Some(row) = self.find_row_at(content_y) else {
                    return InfoHitTarget::None;
                };
                let Some(&student_id) = self.student_ids.get(row) else {
                    return InfoHitTarget::None;
                };
                if content_x >= self.email_col_x && content_x < self.email_col_x + self.email_col_w
                {
                    InfoHitTarget::EmailCell(student_id)
                } else if content_x >= self.tel_col_x && content_x < self.tel_col_x + self.tel_col_w
                {
                    InfoHitTarget::TelCell(student_id)
                } else if let Some(col) = self.find_period_col_at(content_x)
                    && let Some(&period_id) = self.period_ids.get(col)
                {
                    InfoHitTarget::PeriodCell(student_id, period_id)
                } else {
                    InfoHitTarget::None
                }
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
    ) -> Option<InfoResizeHandle> {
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
            return Some(InfoResizeHandle::Surname);
        }

        let firstname_div = if freeze_left {
            self.frozen_left_w
        } else {
            self.frozen_left_w - scroll_x
        };
        if firstname_div >= 0.0 && (wx - firstname_div).abs() <= RESIZE_HANDLE_HALF_W {
            return Some(InfoResizeHandle::Firstname);
        }

        // Scrollable column dividers (E-mail | Téléphone | P1 | P2 | ...)
        let eff_left = if freeze_left { self.frozen_left_w } else { 0.0 };
        if wx > eff_left {
            let content_x = wx + scroll_x;
            let email_div = self.email_col_x + self.email_col_w;
            if (content_x - email_div).abs() <= RESIZE_HANDLE_HALF_W {
                return Some(InfoResizeHandle::Email);
            }
            let tel_div = self.tel_col_x + self.tel_col_w;
            if (content_x - tel_div).abs() <= RESIZE_HANDLE_HALF_W {
                return Some(InfoResizeHandle::Tel);
            }
            for (col, (&cx, &cw)) in self
                .period_col_x
                .iter()
                .zip(&self.period_col_widths)
                .enumerate()
            {
                let div = cx + cw;
                if (content_x - div).abs() <= RESIZE_HANDLE_HALF_W {
                    return Some(InfoResizeHandle::Period { col });
                }
            }
        }

        None
    }

    /// Widget-space anchor rectangle for any logical [`InfoHitTarget`],
    /// clipped to the visible viewport and freeze panes.
    #[allow(clippy::too_many_arguments)]
    pub fn target_viewport_rect(
        &self,
        target: InfoHitTarget,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        match target {
            InfoHitTarget::None => None,
            InfoHitTarget::StudentsHeader => self
                .students_header_viewport_rect(scroll_x, scroll_y, viewport_w, viewport_h, frozen),
            InfoHitTarget::StudentRow(student_id) => {
                let row = self.student_ids.iter().position(|&id| id == student_id)?;
                self.student_row_viewport_rect(
                    row, scroll_x, scroll_y, viewport_w, viewport_h, frozen,
                )
            }
            InfoHitTarget::EmailCell(student_id) => {
                let row = self.student_ids.iter().position(|&id| id == student_id)?;
                self.scrollable_cell_viewport_rect(
                    row,
                    self.email_col_x,
                    self.email_col_w,
                    scroll_x,
                    scroll_y,
                    viewport_w,
                    viewport_h,
                    frozen,
                )
            }
            InfoHitTarget::TelCell(student_id) => {
                let row = self.student_ids.iter().position(|&id| id == student_id)?;
                self.scrollable_cell_viewport_rect(
                    row,
                    self.tel_col_x,
                    self.tel_col_w,
                    scroll_x,
                    scroll_y,
                    viewport_w,
                    viewport_h,
                    frozen,
                )
            }
            InfoHitTarget::PeriodHeader(period_id) => {
                let col = self.period_ids.iter().position(|&id| id == period_id)?;
                self.period_header_viewport_rect(
                    col, scroll_x, scroll_y, viewport_w, viewport_h, frozen,
                )
            }
            InfoHitTarget::PeriodCell(student_id, period_id) => {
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

    use super::super::info_model::{InfoPeriodColumn, InfoStudentRow};
    use super::*;

    fn sample_model(num_students: usize, num_periods: usize) -> StudentsInfoModel {
        let periods: Vec<_> = (0..num_periods)
            .map(|c| InfoPeriodColumn {
                period_id: unsafe { PeriodId::new((c + 1) as u64) },
                index: c,
                short_title: format!("P{}", c + 1),
                full_title: format!("Période {}", c + 1),
                subtitle: format!("Semaine {}", c + 1),
                full_label: format!("Période {}", c + 1),
                present_count: num_students,
                header_tooltip: format!("Période {}", c + 1),
                can_duplicate: num_periods >= 2,
                duplicate_tooltip: String::new(),
            })
            .collect();
        let students: Vec<_> = (0..num_students)
            .map(|r| {
                let st_id = unsafe { StudentId::new((r + 1) as u64) };
                InfoStudentRow {
                    student_id: st_id,
                    surname: format!("Nom{r}"),
                    firstname: format!("Prenom{r}"),
                    full_name: format!("Prenom{r} Nom{r}"),
                    email: Some(format!("eleve{r}@example.fr")),
                    tel: Some(format!("06000000{r:02}")),
                    all_periods_excluded: false,
                    row_tooltip: format!("Prenom{r} Nom{r}"),
                    period_present: vec![true; num_periods],
                }
            })
            .collect();
        StudentsInfoModel {
            periods,
            email_filled_count: num_students,
            tel_filled_count: num_students,
            students,
        }
    }

    #[test]
    fn column_ordering_and_auto_width_clamping() {
        let model = sample_model(5, 3);
        let hints = InfoWidthHints {
            max_surname_w: 100.0,
            max_firstname_w: 80.0,
            max_email_w: 500.0, // clamped to MAX_EMAIL_COL_W
            max_tel_w: 30.0,    // clamped to MIN_TEL_COL_W
            period_content_w: vec![20.0, 200.0, 70.0],
        };
        let layout = InfoLayout::compute(&model, &hints, &InfoWidthOverrides::default());

        assert_eq!(layout.surname_col_w, 120.0);
        assert_eq!(layout.firstname_col_w, 100.0);
        assert_eq!(layout.frozen_left_w, 220.0);
        assert_eq!(layout.email_col_x, 220.0);
        assert_eq!(layout.email_col_w, MAX_EMAIL_COL_W);
        assert_eq!(layout.tel_col_x, 220.0 + MAX_EMAIL_COL_W);
        assert_eq!(layout.tel_col_w, MIN_TEL_COL_W);
        assert_eq!(layout.period_col_x[0], layout.tel_col_x + layout.tel_col_w);
        assert_eq!(layout.period_col_widths[0], MIN_PERIOD_COL_W);
        assert_eq!(layout.period_col_widths[1], MAX_PERIOD_COL_W);
        assert_eq!(layout.period_col_widths[2], 90.0);
        assert_eq!(
            layout.total_width,
            layout.period_col_x[2] + layout.period_col_widths[2]
        );
    }

    #[test]
    fn hit_test_headers_contact_cells_and_periods() {
        let model = sample_model(8, 3);
        let layout = InfoLayout::compute(
            &model,
            &InfoWidthHints::default(),
            &InfoWidthOverrides::default(),
        );
        let vw = 900.0;
        let vh = 320.0;
        let header_y = layout.frozen_top_h / 2.0;

        // Both Nom and Prénom headers hit StudentsHeader
        assert_eq!(
            layout.hit_test(layout.surname_col_w / 2.0, header_y, 0.0, 0.0, vw, vh, true),
            InfoHitTarget::StudentsHeader
        );
        assert_eq!(
            layout.hit_test(
                layout.surname_col_w + layout.firstname_col_w / 2.0,
                header_y,
                0.0,
                0.0,
                vw,
                vh,
                true
            ),
            InfoHitTarget::StudentsHeader
        );

        // E-mail and Téléphone headers are NOT clickable
        assert_eq!(
            layout.hit_test(layout.email_col_x + 20.0, header_y, 0.0, 0.0, vw, vh, true),
            InfoHitTarget::None
        );
        assert_eq!(
            layout.hit_test(layout.tel_col_x + 20.0, header_y, 0.0, 0.0, vw, vh, true),
            InfoHitTarget::None
        );

        // Period header IS clickable
        assert_eq!(
            layout.hit_test(
                layout.period_col_x[1] + 10.0,
                header_y,
                0.0,
                0.0,
                vw,
                vh,
                true
            ),
            InfoHitTarget::PeriodHeader(model.periods[1].period_id)
        );

        // Row 2 targets
        let row2_y = layout.row_y(2) + 10.0;
        let st2 = model.students[2].student_id;
        assert_eq!(
            layout.hit_test(15.0, row2_y, 0.0, 0.0, vw, vh, true),
            InfoHitTarget::StudentRow(st2)
        );
        assert_eq!(
            layout.hit_test(layout.surname_col_w + 15.0, row2_y, 0.0, 0.0, vw, vh, true),
            InfoHitTarget::StudentRow(st2)
        );
        assert_eq!(
            layout.hit_test(layout.email_col_x + 15.0, row2_y, 0.0, 0.0, vw, vh, true),
            InfoHitTarget::EmailCell(st2)
        );
        assert_eq!(
            layout.hit_test(layout.tel_col_x + 15.0, row2_y, 0.0, 0.0, vw, vh, true),
            InfoHitTarget::TelCell(st2)
        );
        assert_eq!(
            layout.hit_test(
                layout.period_col_x[2] + 15.0,
                row2_y,
                0.0,
                0.0,
                vw,
                vh,
                true
            ),
            InfoHitTarget::PeriodCell(st2, model.periods[2].period_id)
        );
    }

    #[test]
    fn hit_test_and_viewport_rects_with_scroll_frozen_vs_unfrozen() {
        let model = sample_model(12, 4);
        let layout = InfoLayout::compute(
            &model,
            &InfoWidthHints::default(),
            &InfoWidthOverrides::default(),
        );

        let vw = 500.0;
        let vh = 240.0;
        let scroll_x = layout.email_col_w; // scrolls Email completely under frozen pane
        let scroll_y = ROW_HEIGHT * 3.0;

        // Frozen: left columns stay pinned, first visible scrollable col at frozen_left_w is Tel.
        let st3 = model.students[3].student_id;
        assert_eq!(
            layout.hit_test(
                20.0,
                layout.frozen_top_h + 10.0,
                scroll_x,
                scroll_y,
                vw,
                vh,
                true
            ),
            InfoHitTarget::StudentRow(st3)
        );
        assert_eq!(
            layout.hit_test(
                layout.frozen_left_w + 15.0,
                layout.frozen_top_h + 10.0,
                scroll_x,
                scroll_y,
                vw,
                vh,
                true
            ),
            InfoHitTarget::TelCell(st3)
        );
        // Email cell is completely hidden behind frozen pane -> viewport rect is None
        assert_eq!(
            layout.target_viewport_rect(
                InfoHitTarget::EmailCell(st3),
                scroll_x,
                scroll_y,
                vw,
                vh,
                true
            ),
            None
        );
        // Tel cell is visible right at frozen_left_w
        let tel_rect = layout
            .target_viewport_rect(
                InfoHitTarget::TelCell(st3),
                scroll_x,
                scroll_y,
                vw,
                vh,
                true,
            )
            .expect("tel cell should be visible");
        assert_eq!(tel_rect.x, layout.frozen_left_w);
        assert_eq!(tel_rect.y, layout.frozen_top_h);
        assert_eq!(tel_rect.width, layout.tel_col_w);
        assert_eq!(tel_rect.height, ROW_HEIGHT);

        // Unfrozen: left columns scroll out of view too!
        let unfrozen_sx = layout.frozen_left_w;
        assert_eq!(
            layout.hit_test(15.0, 15.0, unfrozen_sx, scroll_y, vw, vh, false),
            InfoHitTarget::EmailCell(model.students[2].student_id)
        );
        assert_eq!(
            layout.target_viewport_rect(
                InfoHitTarget::StudentsHeader,
                unfrozen_sx,
                scroll_y,
                vw,
                vh,
                false
            ),
            None
        );
    }

    #[test]
    fn resize_handles_and_overrides_cover_all_columns() {
        let model = sample_model(4, 2);
        let p0 = model.periods[0].period_id;
        let mut overrides = InfoWidthOverrides {
            surname_col_w: Some(140.0),
            firstname_col_w: Some(120.0),
            email_col_w: Some(210.0),
            tel_col_w: Some(135.0),
            ..Default::default()
        };
        overrides.period_col_w.insert(p0, 95.0);

        let layout = InfoLayout::compute(&model, &InfoWidthHints::default(), &overrides);
        assert_eq!(layout.surname_col_w, 140.0);
        assert_eq!(layout.firstname_col_w, 120.0);
        assert_eq!(layout.email_col_w, 210.0);
        assert_eq!(layout.tel_col_w, 135.0);
        assert_eq!(layout.period_col_widths[0], 95.0);

        let vw = 900.0;
        let vh = 300.0;

        assert_eq!(
            layout.hit_test_resize_handle(140.0, 20.0, 0.0, 0.0, vw, vh, true),
            Some(InfoResizeHandle::Surname)
        );
        assert_eq!(
            layout.hit_test_resize_handle(260.0, 20.0, 0.0, 0.0, vw, vh, true),
            Some(InfoResizeHandle::Firstname)
        );
        assert_eq!(
            layout.hit_test_resize_handle(
                layout.email_col_x + layout.email_col_w,
                40.0,
                0.0,
                0.0,
                vw,
                vh,
                true
            ),
            Some(InfoResizeHandle::Email)
        );
        assert_eq!(
            layout.hit_test_resize_handle(
                layout.tel_col_x + layout.tel_col_w,
                40.0,
                0.0,
                0.0,
                vw,
                vh,
                true
            ),
            Some(InfoResizeHandle::Tel)
        );
        assert_eq!(
            layout.hit_test_resize_handle(
                layout.period_col_x[0] + layout.period_col_widths[0],
                40.0,
                0.0,
                0.0,
                vw,
                vh,
                true
            ),
            Some(InfoResizeHandle::Period { col: 0 })
        );
        // Below table bottom -> None
        assert_eq!(
            layout.hit_test_resize_handle(
                140.0,
                layout.total_height + 20.0,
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
    fn visible_rows_and_clamp_scroll() {
        let model = sample_model(20, 2);
        let layout = InfoLayout::compute(
            &model,
            &InfoWidthHints::default(),
            &InfoWidthOverrides::default(),
        );
        let vw = 400.0;
        let vh = layout.frozen_top_h + ROW_HEIGHT * 4.0;
        let (sx, sy) = layout.clamp_scroll(-50.0, 9999.0, vw, vh);
        assert_eq!(sx, 0.0);
        assert_eq!(sy, layout.max_scroll_y(vh));

        let rows = layout.visible_rows(ROW_HEIGHT * 5.0, vh, true);
        assert_eq!(rows, 5..9);
    }
}
