use std::collections::HashMap;
use std::ops::Range;

use collomatique_state_colloscopes::{StudentId, SubjectId};

use super::students_model::StudentsGridModel;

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
pub(crate) const MIN_SUBJECT_COL_W: f64 = 84.0;
pub(crate) const MAX_SUBJECT_COL_W: f64 = 180.0;

pub(crate) const USER_MIN_COL_W: f64 = 56.0;
pub(crate) const USER_MAX_COL_W: f64 = 380.0;
pub(crate) const RESIZE_HANDLE_HALF_W: f64 = 5.0;

pub(crate) const CELL_H_PADDING: f64 = 10.0;

/// Measured text width hints provided by the widget (or tests).
#[derive(Debug, Clone)]
pub(crate) struct StudentsWidthHints {
    pub max_surname_w: f64,
    pub max_firstname_w: f64,
    /// Per subject column: max pixel width across header title and compact partial cell labels.
    pub subject_content_w: Vec<f64>,
}

impl Default for StudentsWidthHints {
    fn default() -> Self {
        Self {
            max_surname_w: 110.0,
            max_firstname_w: 95.0,
            subject_content_w: Vec::new(),
        }
    }
}

/// Optional user-chosen column widths overriding the automatic measurements.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct StudentsWidthOverrides {
    pub surname_col_w: Option<f64>,
    pub firstname_col_w: Option<f64>,
    pub subject_col_w: HashMap<SubjectId, f64>,
}

/// Interactive column divider that can be dragged or double-clicked to reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResizeHandle {
    Surname,
    Firstname,
    Subject { col: usize },
}

/// Unified logical hit targets in the students/subjects grid.
///
/// Both `Nom` and `Prénom` header cells resolve to [`StudentsHitTarget::StudentsHeader`],
/// and both `Nom` and `Prénom` cells of a student's row resolve to [`StudentsHitTarget::StudentRow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum StudentsHitTarget {
    #[default]
    None,
    StudentsHeader,
    SubjectHeader(SubjectId),
    StudentRow(StudentId),
    Cell(StudentId, SubjectId),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Precomputed pixel geometry for a [`StudentsGridModel`].
#[derive(Debug, Clone, Default)]
pub(crate) struct StudentsLayout {
    pub surname_col_w: f64,
    pub firstname_col_w: f64,
    pub frozen_left_w: f64,
    pub frozen_top_h: f64,

    /// Content-space left X of each subject column (starting at `frozen_left_w`).
    pub col_x: Vec<f64>,
    /// Pixel width of each subject column.
    pub subject_col_widths: Vec<f64>,

    pub student_ids: Vec<StudentId>,
    pub subject_ids: Vec<SubjectId>,

    pub total_width: f64,
    pub total_height: f64,
}

impl StudentsLayout {
    pub fn compute(
        model: &StudentsGridModel,
        hints: &StudentsWidthHints,
        overrides: &StudentsWidthOverrides,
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

        let mut col_x = Vec::with_capacity(model.subjects.len());
        let mut subject_col_widths = Vec::with_capacity(model.subjects.len());
        let mut subject_ids = Vec::with_capacity(model.subjects.len());
        let mut x = frozen_left_w;

        for (idx, col) in model.subjects.iter().enumerate() {
            let content_w = hints.subject_content_w.get(idx).copied().unwrap_or(72.0);
            let auto_w =
                (content_w + CELL_H_PADDING * 2.0).clamp(MIN_SUBJECT_COL_W, MAX_SUBJECT_COL_W);
            let w = overrides
                .subject_col_w
                .get(&col.subject_id)
                .copied()
                .map(|ow| ow.clamp(USER_MIN_COL_W, USER_MAX_COL_W))
                .unwrap_or(auto_w)
                .round();
            col_x.push(x);
            subject_col_widths.push(w);
            subject_ids.push(col.subject_id);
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
            col_x,
            subject_col_widths,
            student_ids,
            subject_ids,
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

    /// Only freeze left columns when subject columns exist and the viewport has room.
    pub fn effective_freeze_left(&self, viewport_w: f64, frozen: bool) -> bool {
        frozen && !self.col_x.is_empty() && viewport_w > self.frozen_left_w + 80.0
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
            .zip(&self.subject_col_widths)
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
    ) -> StudentsHitTarget {
        if wx < 0.0 || wy < 0.0 || wx >= viewport_w || wy >= viewport_h {
            return StudentsHitTarget::None;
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
            return StudentsHitTarget::None;
        }

        match (in_left, in_top) {
            (true, true) => StudentsHitTarget::StudentsHeader,
            (false, true) => self
                .find_col_at(content_x)
                .and_then(|col| self.subject_ids.get(col).copied())
                .map(StudentsHitTarget::SubjectHeader)
                .unwrap_or(StudentsHitTarget::None),
            (true, false) => self
                .find_row_at(content_y)
                .and_then(|row| self.student_ids.get(row).copied())
                .map(StudentsHitTarget::StudentRow)
                .unwrap_or(StudentsHitTarget::None),
            (false, false) => match (self.find_row_at(content_y), self.find_col_at(content_x)) {
                (Some(row), Some(col)) => {
                    match (self.student_ids.get(row), self.subject_ids.get(col)) {
                        (Some(&st_id), Some(&subj_id)) => StudentsHitTarget::Cell(st_id, subj_id),
                        _ => StudentsHitTarget::None,
                    }
                }
                _ => StudentsHitTarget::None,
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

        // Fixed column dividers (Nom | Prénom | subjects)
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

        // Subject column right dividers (only in the scrollable area)
        let eff_left = if freeze_left { self.frozen_left_w } else { 0.0 };
        if wx > eff_left {
            let content_x = wx + scroll_x;
            for (col, (&cx, &cw)) in self.col_x.iter().zip(&self.subject_col_widths).enumerate() {
                let div = cx + cw;
                if (content_x - div).abs() <= RESIZE_HANDLE_HALF_W {
                    return Some(ResizeHandle::Subject { col });
                }
            }
        }

        None
    }

    /// Widget-space anchor rectangle for any logical [`StudentsHitTarget`],
    /// clipped to the visible viewport and freeze panes.
    ///
    /// For [`StudentsHitTarget::StudentsHeader`] and [`StudentsHitTarget::StudentRow`],
    /// this returns the unified rectangle spanning BOTH `Nom` and `Prénom`.
    #[allow(clippy::too_many_arguments)]
    pub fn target_viewport_rect(
        &self,
        target: StudentsHitTarget,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        match target {
            StudentsHitTarget::None => None,
            StudentsHitTarget::StudentsHeader => self
                .students_header_viewport_rect(scroll_x, scroll_y, viewport_w, viewport_h, frozen),
            StudentsHitTarget::StudentRow(student_id) => {
                let row = self.student_ids.iter().position(|&id| id == student_id)?;
                self.student_row_viewport_rect(
                    row, scroll_x, scroll_y, viewport_w, viewport_h, frozen,
                )
            }
            StudentsHitTarget::SubjectHeader(subject_id) => {
                let col = self.subject_ids.iter().position(|&id| id == subject_id)?;
                self.subject_header_viewport_rect(
                    col, scroll_x, scroll_y, viewport_w, viewport_h, frozen,
                )
            }
            StudentsHitTarget::Cell(student_id, subject_id) => {
                let row = self.student_ids.iter().position(|&id| id == student_id)?;
                let col = self.subject_ids.iter().position(|&id| id == subject_id)?;
                self.cell_viewport_rect(
                    row, col, scroll_x, scroll_y, viewport_w, viewport_h, frozen,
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
    pub fn subject_header_viewport_rect(
        &self,
        col: usize,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
        frozen: bool,
    ) -> Option<Rect> {
        let &cx = self.col_x.get(col)?;
        let &cw = self.subject_col_widths.get(col)?;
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
        if row >= self.row_count() || col >= self.col_x.len() {
            return None;
        }
        let freeze_left = self.effective_freeze_left(viewport_w, frozen);
        let freeze_top = self.effective_freeze_top(viewport_h, frozen);

        let x = self.col_x[col] - scroll_x;
        let y = self.row_y(row) - scroll_y;
        let w = self.subject_col_widths[col];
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

    fn find_col_at(&self, content_x: f64) -> Option<usize> {
        if content_x < self.frozen_left_w {
            return None;
        }
        for (idx, (&cx, &cw)) in self.col_x.iter().zip(&self.subject_col_widths).enumerate() {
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
    use collomatique_state_colloscopes::ids::{StudentId, SubjectId};

    use super::super::students_model::{CellState, StudentCell, StudentRow, SubjectColumn};
    use super::*;

    fn sample_model(num_students: usize, num_subjects: usize) -> StudentsGridModel {
        let subjects: Vec<_> = (0..num_subjects)
            .map(|c| SubjectColumn {
                subject_id: unsafe { SubjectId::new((c + 1) as u64) },
                name: format!("Matière {c}"),
                has_interrogations: true,
                active_period_count: 2,
                all_periods_inactive: false,
                has_partial_periods: false,
                periods_label: "P1, P2".into(),
                enrollment_summary: "0 / 0".into(),
                header_tooltip: format!("Matière {c}"),
            })
            .collect();
        let students: Vec<_> = (0..num_students)
            .map(|r| {
                let st_id = unsafe { StudentId::new((r + 1) as u64) };
                StudentRow {
                    student_id: st_id,
                    surname: format!("Nom{r}"),
                    firstname: format!("Prenom{r}"),
                    full_name: format!("Prenom{r} Nom{r}"),
                    email: None,
                    tel: None,
                    excluded_period_count: 0,
                    all_periods_excluded: false,
                    is_dimmed: false,
                    presence_badge: None,
                    row_tooltip: format!("Prenom{r} Nom{r}"),
                    cells: subjects
                        .iter()
                        .map(|s| StudentCell {
                            student_id: st_id,
                            subject_id: s.subject_id,
                            state: CellState::None,
                        })
                        .collect(),
                }
            })
            .collect();
        StudentsGridModel {
            period_count: 2,
            period_scope: None,
            subjects,
            students,
        }
    }

    #[test]
    fn nom_and_prenom_resolve_to_unified_students_header_and_student_row_targets() {
        let model = sample_model(6, 3);
        let hints = StudentsWidthHints {
            max_surname_w: 100.0,
            max_firstname_w: 80.0,
            subject_content_w: vec![90.0; 3],
        };
        let layout = StudentsLayout::compute(&model, &hints, &StudentsWidthOverrides::default());

        let vw = 640.0;
        let vh = 320.0;

        let nom_x = layout.surname_col_w / 2.0;
        let prenom_x = layout.surname_col_w + layout.firstname_col_w / 2.0;
        let header_y = layout.frozen_top_h / 2.0;

        // Both Nom and Prénom header cells hit the unified StudentsHeader target.
        assert_eq!(
            layout.hit_test(nom_x, header_y, 40.0, 32.0, vw, vh, true),
            StudentsHitTarget::StudentsHeader
        );
        assert_eq!(
            layout.hit_test(prenom_x, header_y, 40.0, 32.0, vw, vh, true),
            StudentsHitTarget::StudentsHeader
        );

        let header_rect = layout
            .target_viewport_rect(StudentsHitTarget::StudentsHeader, 40.0, 32.0, vw, vh, true)
            .expect("students header rect should be visible");
        assert_eq!(header_rect.x, 0.0);
        assert_eq!(header_rect.y, 0.0);
        assert_eq!(
            header_rect.width,
            layout.surname_col_w + layout.firstname_col_w
        );
        assert_eq!(header_rect.height, layout.frozen_top_h);

        // Both Nom and Prénom cells of row 2 (scrolled down by 1 row) hit the unified StudentRow target.
        let expected_st = model.students[2].student_id;
        let row_screen_y = layout.frozen_top_h + ROW_HEIGHT + 10.0;
        assert_eq!(
            layout.hit_test(nom_x, row_screen_y, 40.0, ROW_HEIGHT, vw, vh, true),
            StudentsHitTarget::StudentRow(expected_st)
        );
        assert_eq!(
            layout.hit_test(prenom_x, row_screen_y, 40.0, ROW_HEIGHT, vw, vh, true),
            StudentsHitTarget::StudentRow(expected_st)
        );

        let row_rect = layout
            .target_viewport_rect(
                StudentsHitTarget::StudentRow(expected_st),
                40.0,
                ROW_HEIGHT,
                vw,
                vh,
                true,
            )
            .expect("student row rect should be visible");
        assert_eq!(row_rect.x, 0.0);
        assert_eq!(row_rect.y, layout.frozen_top_h + ROW_HEIGHT);
        assert_eq!(
            row_rect.width,
            layout.surname_col_w + layout.firstname_col_w
        );
        assert_eq!(row_rect.height, ROW_HEIGHT);
    }

    #[test]
    fn hit_test_subject_header_and_body_cells_with_scroll() {
        let model = sample_model(10, 4);
        let hints = StudentsWidthHints {
            max_surname_w: 100.0,
            max_firstname_w: 80.0,
            subject_content_w: vec![100.0; 4],
        };
        let layout = StudentsLayout::compute(&model, &hints, &StudentsWidthOverrides::default());

        let vw = 600.0;
        let vh = 300.0;
        let scroll_x = layout.subject_col_widths[0];
        let scroll_y = ROW_HEIGHT * 3.0;

        // First visible data column after scrolling by col 0 width is subject 1.
        let data_x = layout.frozen_left_w + 15.0;
        assert_eq!(
            layout.hit_test(data_x, 12.0, scroll_x, scroll_y, vw, vh, true),
            StudentsHitTarget::SubjectHeader(model.subjects[1].subject_id)
        );

        let cell_y = layout.frozen_top_h + 10.0;
        assert_eq!(
            layout.hit_test(data_x, cell_y, scroll_x, scroll_y, vw, vh, true),
            StudentsHitTarget::Cell(model.students[3].student_id, model.subjects[1].subject_id)
        );
    }

    #[test]
    fn resize_handles_and_subject_width_overrides() {
        let model = sample_model(4, 3);
        let subj1 = model.subjects[1].subject_id;
        let mut overrides = StudentsWidthOverrides::default();
        overrides.surname_col_w = Some(150.0);
        overrides.firstname_col_w = Some(130.0);
        overrides.subject_col_w.insert(subj1, 175.0);

        let layout = StudentsLayout::compute(&model, &StudentsWidthHints::default(), &overrides);
        assert_eq!(layout.surname_col_w, 150.0);
        assert_eq!(layout.firstname_col_w, 130.0);
        assert_eq!(layout.frozen_left_w, 280.0);
        assert_eq!(layout.subject_col_widths[1], 175.0);
        assert_eq!(
            layout.col_x[1],
            layout.col_x[0] + layout.subject_col_widths[0]
        );

        let vw = 800.0;
        let vh = 300.0;

        assert_eq!(
            layout.hit_test_resize_handle(150.0, 20.0, 0.0, 0.0, vw, vh, true),
            Some(ResizeHandle::Surname)
        );
        assert_eq!(
            layout.hit_test_resize_handle(280.0, 20.0, 0.0, 0.0, vw, vh, true),
            Some(ResizeHandle::Firstname)
        );
        let subj1_right = layout.col_x[1] + layout.subject_col_widths[1];
        assert_eq!(
            layout.hit_test_resize_handle(subj1_right, 50.0, 0.0, 0.0, vw, vh, true),
            Some(ResizeHandle::Subject { col: 1 })
        );
        // Below table bottom -> no resize handle.
        assert_eq!(
            layout.hit_test_resize_handle(
                150.0,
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
    fn works_with_zero_subjects() {
        let model = sample_model(3, 0);
        let layout = StudentsLayout::compute(
            &model,
            &StudentsWidthHints::default(),
            &StudentsWidthOverrides::default(),
        );
        assert_eq!(layout.total_width, layout.frozen_left_w);
        assert!(!layout.effective_freeze_left(500.0, true));
        assert_eq!(
            layout.hit_test(20.0, 10.0, 0.0, 0.0, 500.0, 300.0, true),
            StudentsHitTarget::StudentsHeader
        );
        assert_eq!(
            layout.hit_test(
                20.0,
                layout.frozen_top_h + 10.0,
                0.0,
                0.0,
                500.0,
                300.0,
                true
            ),
            StudentsHitTarget::StudentRow(model.students[0].student_id)
        );
        assert_eq!(
            layout.hit_test(
                layout.frozen_left_w + 10.0,
                10.0,
                0.0,
                0.0,
                500.0,
                300.0,
                true
            ),
            StudentsHitTarget::None
        );
    }
}
