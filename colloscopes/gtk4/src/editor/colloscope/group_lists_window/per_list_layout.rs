use super::per_list_model::{DropTarget, PerListModel};

pub(crate) const HEADER_HEIGHT: f64 = 36.0;
pub(crate) const HEADER_TOP_STRIPE_H: f64 = 3.0;
pub(crate) const STUDENT_ROW_HEIGHT: f64 = 30.0;
pub(crate) const MIN_GROUP_BLOCK_HEIGHT: f64 = 40.0;
pub(crate) const VESSEL_ROW_HEIGHT: f64 = 30.0;
pub(crate) const VESSEL_FOOTER_HEIGHT: f64 = 24.0;
pub(crate) const PANE_GAP: f64 = 12.0;
pub(crate) const SCROLLBAR_WIDTH: f64 = 10.0;
pub(crate) const SCROLLBAR_MIN_THUMB: f64 = 28.0;
pub(crate) const CELL_H_PADDING: f64 = 10.0;

pub(crate) const MIN_GROUP_COL_W: f64 = 96.0;
pub(crate) const MAX_GROUP_COL_W: f64 = 200.0;
pub(crate) const MIN_NAME_COL_W: f64 = 80.0;
pub(crate) const USER_MIN_COL_W: f64 = 56.0;
pub(crate) const USER_MAX_COL_W: f64 = 320.0;
pub(crate) const RESIZE_HANDLE_HALF_W: f64 = 5.0;

pub(crate) const MIN_VESSEL_W: f64 = 160.0;
pub(crate) const MAX_VESSEL_W: f64 = 280.0;
pub(crate) const DEFAULT_VESSEL_RATIO: f64 = 0.34;
pub(crate) const GROUPS_CLEAR_BTN_SIZE: f64 = 20.0;
pub(crate) const GROUPS_CLEAR_BTN_RIGHT_INSET: f64 = 6.0;
pub(crate) const GROUPS_CLEAR_BTN_GAP: f64 = 4.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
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

#[derive(Debug, Clone)]
pub(crate) struct PerListWidthHints {
    pub max_group_label_w: f64,
    pub max_surname_w: f64,
    pub max_firstname_w: f64,
}

impl Default for PerListWidthHints {
    fn default() -> Self {
        Self {
            max_group_label_w: 96.0,
            max_surname_w: 110.0,
            max_firstname_w: 95.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct PerListWidthOverrides {
    pub group_col_w: Option<f64>,
    pub surname_col_w: Option<f64>,
    pub vessel_w: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResizeHandle {
    GroupCol,
    SurnameCol,
    PaneSplit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScrollbarPane {
    Groups,
    Vessel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum HitTarget {
    #[default]
    None,
    /// Clicked / hovered on the merged `Groupe` cell of a group block.
    GroupCell { group_idx: usize },
    /// Clicked / hovered on a student row inside a group block.
    GroupStudent {
        group_idx: usize,
        student_idx: usize,
    },
    /// Clicked / hovered on the empty placeholder area of a group block.
    EmptyGroupBody { group_idx: usize },
    /// Clicked / hovered on a student row inside the floating "Sans groupe" vessel.
    VesselStudent { idx: usize },
    /// Hovered over the "Sans groupe" vessel body (empty space).
    VesselBody,
    /// Hovered over the excluded-students footer inside the vessel.
    VesselExcludedFooter,
    /// Clear button on the right side of the "Groupes" column header.
    GroupsClearButton,
    /// Header of the groups table or vessel.
    Header,
}

/// Geometry of one group block in content space (y=0 is top of groups card).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GroupBlockSpan {
    pub y: f64,
    pub height: f64,
    pub row_height: f64,
}

/// Precomputed pixel geometry for the two-pane per-group-list canvas.
#[derive(Debug, Clone, Default)]
pub(crate) struct PerListLayout {
    pub viewport_w: f64,
    pub viewport_h: f64,

    // Left pane: groups table card
    pub groups_card: Rect,
    pub groups_header_h: f64,
    pub group_col_w: f64,
    pub surname_col_w: f64,
    pub firstname_col_w: f64,
    pub group_spans: Vec<GroupBlockSpan>,
    pub groups_content_h: f64,
    pub groups_has_vscroll: bool,

    // Right pane: floating "Sans groupe" vessel card
    pub vessel_card: Rect,
    pub vessel_header_h: f64,
    pub vessel_footer_h: f64,
    pub vessel_body_rect: Rect,
    pub vessel_content_h: f64,
    pub vessel_has_vscroll: bool,
    pub unassigned_count: usize,
}

impl PerListLayout {
    pub fn compute(
        model: &PerListModel,
        hints: &PerListWidthHints,
        overrides: &PerListWidthOverrides,
        viewport_w: f64,
        viewport_h: f64,
    ) -> Self {
        let vw = viewport_w.max(0.0);
        let vh = viewport_h.max(0.0);

        // Split viewport into left groups card + PANE_GAP + right vessel card.
        let default_vessel_w = (vw * DEFAULT_VESSEL_RATIO).clamp(MIN_VESSEL_W, MAX_VESSEL_W);
        let max_allowed_vessel = (vw - PANE_GAP - 220.0).max(120.0);
        let vessel_w = overrides
            .vessel_w
            .unwrap_or(default_vessel_w)
            .clamp(MIN_VESSEL_W.min(max_allowed_vessel), max_allowed_vessel)
            .round();
        let groups_w = (vw - PANE_GAP - vessel_w).max(0.0);

        let groups_card = Rect {
            x: 0.0,
            y: 0.0,
            width: groups_w,
            height: vh,
        };
        let vessel_card = Rect {
            x: (groups_w + PANE_GAP).min(vw),
            y: 0.0,
            width: (vw - (groups_w + PANE_GAP)).max(0.0),
            height: vh,
        };

        // Compute group block vertical spans.
        let groups_header_h = HEADER_HEIGHT;
        let mut group_spans = Vec::with_capacity(model.groups.len());
        let mut y = groups_header_h;
        for group in &model.groups {
            let n = group.students.len();
            let (height, row_height) = if n == 0 {
                (MIN_GROUP_BLOCK_HEIGHT, MIN_GROUP_BLOCK_HEIGHT)
            } else if n == 1 {
                (MIN_GROUP_BLOCK_HEIGHT, MIN_GROUP_BLOCK_HEIGHT)
            } else {
                (n as f64 * STUDENT_ROW_HEIGHT, STUDENT_ROW_HEIGHT)
            };
            group_spans.push(GroupBlockSpan {
                y,
                height,
                row_height,
            });
            y += height;
        }
        let groups_content_h = y;
        let groups_has_vscroll = groups_content_h > vh + 0.5;

        // Compute left-pane column widths inside the available width (leaving room for slim scrollbar).
        let groups_inner_w = (groups_w
            - if groups_has_vscroll {
                SCROLLBAR_WIDTH
            } else {
                0.0
            })
        .max(0.0);
        let auto_group_w = (hints.max_group_label_w + CELL_H_PADDING * 2.0)
            .clamp(MIN_GROUP_COL_W, MAX_GROUP_COL_W);
        let group_col_w = overrides
            .group_col_w
            .unwrap_or(auto_group_w)
            .clamp(USER_MIN_COL_W, (groups_inner_w * 0.5).max(USER_MIN_COL_W))
            .min(USER_MAX_COL_W)
            .round();

        let remaining_for_names = (groups_inner_w - group_col_w).max(0.0);
        let total_name_hint = (hints.max_surname_w + hints.max_firstname_w).max(1.0);
        let auto_surname_w = (remaining_for_names * (hints.max_surname_w / total_name_hint)).clamp(
            MIN_NAME_COL_W.min(remaining_for_names * 0.5),
            (remaining_for_names - MIN_NAME_COL_W).max(remaining_for_names * 0.5),
        );
        let surname_col_w = overrides
            .surname_col_w
            .unwrap_or(auto_surname_w)
            .clamp(
                USER_MIN_COL_W.min(remaining_for_names * 0.5),
                (remaining_for_names - USER_MIN_COL_W).max(remaining_for_names * 0.5),
            )
            .min(USER_MAX_COL_W)
            .round();
        let firstname_col_w = (remaining_for_names - surname_col_w).max(0.0);

        // Compute vessel vertical geometry.
        let vessel_header_h = HEADER_HEIGHT;
        let vessel_footer_h = if model.excluded_names.is_empty() {
            0.0
        } else {
            VESSEL_FOOTER_HEIGHT
        };
        let vessel_body_h = (vh - vessel_header_h - vessel_footer_h).max(0.0);
        let vessel_body_rect = Rect {
            x: vessel_card.x,
            y: vessel_header_h,
            width: vessel_card.width,
            height: vessel_body_h,
        };
        let unassigned_count = model.unassigned.len();
        let vessel_content_h = unassigned_count as f64 * VESSEL_ROW_HEIGHT;
        let vessel_has_vscroll = vessel_content_h > vessel_body_h + 0.5;

        Self {
            viewport_w: vw,
            viewport_h: vh,
            groups_card,
            groups_header_h,
            group_col_w,
            surname_col_w,
            firstname_col_w,
            group_spans,
            groups_content_h,
            groups_has_vscroll,
            vessel_card,
            vessel_header_h,
            vessel_footer_h,
            vessel_body_rect,
            vessel_content_h,
            vessel_has_vscroll,
            unassigned_count,
        }
    }

    pub fn effective_freeze_top(&self, frozen: bool) -> bool {
        frozen && self.viewport_h > self.groups_header_h + MIN_GROUP_BLOCK_HEIGHT * 2.0
    }

    pub fn groups_table_width(&self) -> f64 {
        self.group_col_w + self.surname_col_w + self.firstname_col_w
    }

    pub fn max_groups_scroll_y(&self) -> f64 {
        (self.groups_content_h - self.viewport_h).max(0.0)
    }

    pub fn max_vessel_scroll_y(&self) -> f64 {
        (self.vessel_content_h - self.vessel_body_rect.height).max(0.0)
    }

    pub fn clamp_groups_scroll(&self, sy: f64) -> f64 {
        sy.clamp(0.0, self.max_groups_scroll_y())
    }

    pub fn clamp_vessel_scroll(&self, sy: f64) -> f64 {
        sy.clamp(0.0, self.max_vessel_scroll_y())
    }

    pub fn groups_scrollbar_track(&self, frozen: bool) -> Option<Rect> {
        if !self.groups_has_vscroll {
            return None;
        }
        let top = if self.effective_freeze_top(frozen) {
            self.groups_header_h
        } else {
            0.0
        };
        Some(Rect {
            x: self.groups_card.x + self.groups_card.width - SCROLLBAR_WIDTH,
            y: top,
            width: SCROLLBAR_WIDTH,
            height: (self.viewport_h - top).max(0.0),
        })
    }

    pub fn groups_scrollbar_thumb(&self, scroll_y: f64, frozen: bool) -> Option<Rect> {
        let track = self.groups_scrollbar_track(frozen)?;
        let max_scroll = self.max_groups_scroll_y();
        if max_scroll <= 0.5 || track.height <= 0.0 {
            return None;
        }
        let visible_ratio = (self.viewport_h / self.groups_content_h).clamp(0.05, 1.0);
        let thumb_h = (track.height * visible_ratio)
            .max(SCROLLBAR_MIN_THUMB)
            .min(track.height);
        let travel = (track.height - thumb_h).max(0.0);
        let thumb_y = track.y + (scroll_y / max_scroll).clamp(0.0, 1.0) * travel;
        Some(Rect {
            x: track.x + 2.0,
            y: thumb_y + 2.0,
            width: (track.width - 4.0).max(2.0),
            height: (thumb_h - 4.0).max(8.0),
        })
    }

    pub fn vessel_scrollbar_track(&self) -> Option<Rect> {
        if !self.vessel_has_vscroll {
            return None;
        }
        Some(Rect {
            x: self.vessel_card.x + self.vessel_card.width - SCROLLBAR_WIDTH,
            y: self.vessel_body_rect.y,
            width: SCROLLBAR_WIDTH,
            height: self.vessel_body_rect.height,
        })
    }

    pub fn vessel_scrollbar_thumb(&self, scroll_y: f64) -> Option<Rect> {
        let track = self.vessel_scrollbar_track()?;
        let max_scroll = self.max_vessel_scroll_y();
        if max_scroll <= 0.5 || track.height <= 0.0 {
            return None;
        }
        let visible_ratio = (self.vessel_body_rect.height / self.vessel_content_h).clamp(0.05, 1.0);
        let thumb_h = (track.height * visible_ratio)
            .max(SCROLLBAR_MIN_THUMB)
            .min(track.height);
        let travel = (track.height - thumb_h).max(0.0);
        let thumb_y = track.y + (scroll_y / max_scroll).clamp(0.0, 1.0) * travel;
        Some(Rect {
            x: track.x + 2.0,
            y: thumb_y + 2.0,
            width: (track.width - 4.0).max(2.0),
            height: (thumb_h - 4.0).max(8.0),
        })
    }

    pub fn hit_test_scrollbar(&self, x: f64, y: f64, frozen: bool) -> Option<ScrollbarPane> {
        if let Some(track) = self.groups_scrollbar_track(frozen)
            && track.contains(x, y)
        {
            return Some(ScrollbarPane::Groups);
        }
        if let Some(track) = self.vessel_scrollbar_track()
            && track.contains(x, y)
        {
            return Some(ScrollbarPane::Vessel);
        }
        None
    }

    pub fn hit_test_resize_handle(
        &self,
        wx: f64,
        wy: f64,
        groups_scroll_y: f64,
        frozen: bool,
    ) -> Option<ResizeHandle> {
        if wx < 0.0 || wy < 0.0 || wx >= self.viewport_w || wy >= self.viewport_h {
            return None;
        }

        // Split gap between left groups card and right vessel card.
        let split_center = self.groups_card.width + PANE_GAP / 2.0;
        if (wx - split_center).abs() <= PANE_GAP / 2.0 + 1.0 {
            return Some(ResizeHandle::PaneSplit);
        }

        // Column dividers inside left groups card.
        if wx < self.groups_table_width() {
            let freeze_top = self.effective_freeze_top(frozen);
            let content_y = if freeze_top && wy < self.groups_header_h {
                wy
            } else {
                wy + groups_scroll_y
            };
            if content_y < self.groups_content_h {
                if (wx - self.group_col_w).abs() <= RESIZE_HANDLE_HALF_W {
                    return Some(ResizeHandle::GroupCol);
                }
                if (wx - (self.group_col_w + self.surname_col_w)).abs() <= RESIZE_HANDLE_HALF_W {
                    return Some(ResizeHandle::SurnameCol);
                }
            }
        }

        None
    }

    pub fn hit_test(
        &self,
        wx: f64,
        wy: f64,
        groups_scroll_y: f64,
        vessel_scroll_y: f64,
        frozen: bool,
        model: &PerListModel,
    ) -> HitTarget {
        if wx < 0.0 || wy < 0.0 || wx >= self.viewport_w || wy >= self.viewport_h {
            return HitTarget::None;
        }

        // Left pane: groups table
        if wx < self.groups_table_width() {
            let freeze_top = self.effective_freeze_top(frozen);
            let in_top = if freeze_top {
                wy < self.groups_header_h
            } else {
                wy + groups_scroll_y < self.groups_header_h
            };
            if in_top {
                let header_y = if freeze_top { wy } else { wy + groups_scroll_y };
                if self
                    .groups_clear_button_rect()
                    .is_some_and(|r| r.contains(wx, header_y))
                {
                    return HitTarget::GroupsClearButton;
                }
                return HitTarget::Header;
            }
            let content_y = wy + groups_scroll_y;
            if content_y >= self.groups_content_h {
                return HitTarget::None;
            }
            let Some(group_idx) = self.find_group_at_y(content_y) else {
                return HitTarget::None;
            };
            if wx < self.group_col_w {
                return HitTarget::GroupCell { group_idx };
            }
            let span = self.group_spans[group_idx];
            let student_count = model.groups[group_idx].students.len();
            if student_count == 0 {
                return HitTarget::EmptyGroupBody { group_idx };
            }
            let student_idx = ((content_y - span.y) / span.row_height).floor().max(0.0) as usize;
            return HitTarget::GroupStudent {
                group_idx,
                student_idx: student_idx.min(student_count - 1),
            };
        }

        // Right pane: floating vessel
        if self.vessel_card.contains(wx, wy) {
            if wy < self.vessel_header_h {
                return HitTarget::Header;
            }
            if self.vessel_footer_h > 0.0 && wy >= self.viewport_h - self.vessel_footer_h {
                return HitTarget::VesselExcludedFooter;
            }
            if self.vessel_has_vscroll
                && wx >= self.vessel_card.x + self.vessel_card.width - SCROLLBAR_WIDTH
            {
                return HitTarget::None;
            }
            let local_y = wy - self.vessel_body_rect.y + vessel_scroll_y;
            if local_y >= 0.0 && local_y < self.vessel_content_h {
                let idx = (local_y / VESSEL_ROW_HEIGHT).floor() as usize;
                if idx < self.unassigned_count {
                    return HitTarget::VesselStudent { idx };
                }
            }
            return HitTarget::VesselBody;
        }

        HitTarget::None
    }

    /// Resolve which drop target (group or unassigned vessel) lies under pointer `(wx, wy)`.
    pub fn hit_test_drop_target(
        &self,
        wx: f64,
        wy: f64,
        groups_scroll_y: f64,
        frozen: bool,
        model: &PerListModel,
    ) -> Option<DropTarget> {
        if self.vessel_card.contains(wx, wy) {
            return Some(DropTarget::Unassigned);
        }
        if self.groups_card.contains(wx, wy) {
            let freeze_top = self.effective_freeze_top(frozen);
            if freeze_top && wy < self.groups_header_h {
                return None;
            }
            let content_y = wy + groups_scroll_y;
            if let Some(group_idx) = self.find_group_at_y(content_y) {
                return model
                    .groups
                    .get(group_idx)
                    .map(|g| DropTarget::Group(g.group_index));
            }
        }
        None
    }

    pub fn group_cell_viewport_rect(
        &self,
        group_idx: usize,
        groups_scroll_y: f64,
        frozen: bool,
    ) -> Option<Rect> {
        let span = *self.group_spans.get(group_idx)?;
        let top_clip = if self.effective_freeze_top(frozen) {
            self.groups_header_h
        } else {
            0.0
        };
        let vy0 = (span.y - groups_scroll_y).max(top_clip);
        let vy1 = (span.y + span.height - groups_scroll_y).min(self.viewport_h);
        if vy1 <= vy0 {
            return None;
        }
        Some(Rect {
            x: 0.0,
            y: vy0,
            width: self.group_col_w,
            height: vy1 - vy0,
        })
    }

    pub fn group_student_viewport_rect(
        &self,
        group_idx: usize,
        student_idx: usize,
        groups_scroll_y: f64,
        frozen: bool,
    ) -> Option<Rect> {
        let span = *self.group_spans.get(group_idx)?;
        let top_clip = if self.effective_freeze_top(frozen) {
            self.groups_header_h
        } else {
            0.0
        };
        let row_y = span.y + student_idx as f64 * span.row_height;
        let vy0 = (row_y - groups_scroll_y).max(top_clip);
        let vy1 = (row_y + span.row_height - groups_scroll_y).min(self.viewport_h);
        if vy1 <= vy0 {
            return None;
        }
        Some(Rect {
            x: self.group_col_w,
            y: vy0,
            width: self.surname_col_w + self.firstname_col_w,
            height: vy1 - vy0,
        })
    }

    pub fn vessel_student_viewport_rect(&self, idx: usize, vessel_scroll_y: f64) -> Option<Rect> {
        if idx >= self.unassigned_count {
            return None;
        }
        let y = self.vessel_body_rect.y + idx as f64 * VESSEL_ROW_HEIGHT - vessel_scroll_y;
        let vy0 = y.max(self.vessel_body_rect.y);
        let vy1 =
            (y + VESSEL_ROW_HEIGHT).min(self.vessel_body_rect.y + self.vessel_body_rect.height);
        if vy1 <= vy0 {
            return None;
        }
        let w = (self.vessel_card.width
            - if self.vessel_has_vscroll {
                SCROLLBAR_WIDTH
            } else {
                0.0
            })
        .max(1.0);
        Some(Rect {
            x: self.vessel_card.x,
            y: vy0,
            width: w,
            height: vy1 - vy0,
        })
    }

    /// Bounding rect of the clear button on the right side of the "Groupes" column header,
    /// in groups-card content coordinates (y = 0 at top of the header).
    ///
    /// Inset past `RESIZE_HANDLE_HALF_W` (`5.0`) so it never overlaps the `GroupCol` resize handle.
    pub fn groups_clear_button_rect(&self) -> Option<Rect> {
        let min_w = GROUPS_CLEAR_BTN_SIZE + GROUPS_CLEAR_BTN_RIGHT_INSET * 2.0;
        let avail_h = self.groups_header_h - HEADER_TOP_STRIPE_H;
        if self.group_col_w < min_w || avail_h < GROUPS_CLEAR_BTN_SIZE {
            return None;
        }
        let x = self.group_col_w - GROUPS_CLEAR_BTN_RIGHT_INSET - GROUPS_CLEAR_BTN_SIZE;
        let y = HEADER_TOP_STRIPE_H + (avail_h - GROUPS_CLEAR_BTN_SIZE) / 2.0;
        Some(Rect {
            x,
            y,
            width: GROUPS_CLEAR_BTN_SIZE,
            height: GROUPS_CLEAR_BTN_SIZE,
        })
    }

    pub fn find_group_at_y(&self, content_y: f64) -> Option<usize> {
        if content_y < self.groups_header_h || self.group_spans.is_empty() {
            return None;
        }
        let idx = self
            .group_spans
            .partition_point(|span| span.y + span.height <= content_y);
        (idx < self.group_spans.len() && content_y >= self.group_spans[idx].y).then_some(idx)
    }
}

#[cfg(test)]
mod tests {
    use collomatique_state::Id;
    use collomatique_state_colloscopes::ids::{GroupListId, StudentId};

    use super::*;
    use crate::editor::colloscope::group_lists_window::overview_model::OverviewPalette;
    use crate::editor::colloscope::group_lists_window::per_list_model::{GroupBlock, StudentEntry};

    fn make_student(id: u64, surname: &str, firstname: &str) -> StudentEntry {
        StudentEntry {
            student_id: unsafe { StudentId::new(id) },
            surname: surname.into(),
            firstname: firstname.into(),
            full_name: format!("{firstname} {surname}"),
        }
    }

    fn sample_model() -> PerListModel {
        let pal = OverviewPalette::default();
        PerListModel {
            palette: pal.clone(),
            group_list_id: Some(unsafe { GroupListId::new(1) }),
            list_name: "Allemand".into(),
            is_prefilled: false,
            has_assignments: true,
            expected_min: 2,
            expected_max: 3,
            groups: vec![
                GroupBlock {
                    group_index: 0,
                    label: "Groupe 1".into(),
                    full_label: "Groupe 1".into(),
                    count_label: "2 élèves".into(),
                    row_bg: pal.stripe,
                    students: vec![
                        make_student(1, "Alpha", "Alice"),
                        make_student(2, "Beta", "Bob"),
                    ],
                },
                GroupBlock {
                    group_index: 1,
                    label: "Groupe 2".into(),
                    full_label: "Groupe 2".into(),
                    count_label: "Vide".into(),
                    row_bg: pal.background,
                    students: vec![],
                },
            ],
            unassigned: vec![make_student(3, "Gamma", "Claire")],
            excluded_names: vec![],
        }
    }

    #[test]
    fn hit_tests_groups_students_and_floating_vessel() {
        let model = sample_model();
        let layout = PerListLayout::compute(
            &model,
            &PerListWidthHints::default(),
            &PerListWidthOverrides::default(),
            700.0,
            400.0,
        );

        // Group 0 header cell
        assert_eq!(
            layout.hit_test(10.0, HEADER_HEIGHT + 10.0, 0.0, 0.0, true, &model),
            HitTarget::GroupCell { group_idx: 0 }
        );
        // Group 0 second student
        assert_eq!(
            layout.hit_test(
                layout.group_col_w + 10.0,
                HEADER_HEIGHT + STUDENT_ROW_HEIGHT + 5.0,
                0.0,
                0.0,
                true,
                &model
            ),
            HitTarget::GroupStudent {
                group_idx: 0,
                student_idx: 1,
            }
        );
        // Group 1 empty body
        assert_eq!(
            layout.hit_test(
                layout.group_col_w + 10.0,
                layout.group_spans[1].y + 10.0,
                0.0,
                0.0,
                true,
                &model
            ),
            HitTarget::EmptyGroupBody { group_idx: 1 }
        );
        // Vessel student 0
        assert_eq!(
            layout.hit_test(
                layout.vessel_card.x + 10.0,
                layout.vessel_body_rect.y + 10.0,
                0.0,
                0.0,
                true,
                &model
            ),
            HitTarget::VesselStudent { idx: 0 }
        );
        // Drop target on vessel returns Unassigned; on group 1 returns Group(1)
        assert_eq!(
            layout.hit_test_drop_target(layout.vessel_card.x + 20.0, 100.0, 0.0, true, &model),
            Some(DropTarget::Unassigned)
        );
        assert_eq!(
            layout.hit_test_drop_target(50.0, layout.group_spans[1].y + 10.0, 0.0, true, &model),
            Some(DropTarget::Group(1))
        );
    }

    #[test]
    fn groups_clear_button_hit_test_and_non_overlap_with_resize_handle() {
        let model = sample_model();
        let layout = PerListLayout::compute(
            &model,
            &PerListWidthHints::default(),
            &PerListWidthOverrides::default(),
            700.0,
            400.0,
        );

        let btn = layout
            .groups_clear_button_rect()
            .expect("groups clear button rect should exist");

        // Positioned inside the Groupes header cell below the top stripe, clear of the GroupCol resize handle.
        assert!(btn.y >= HEADER_TOP_STRIPE_H);
        assert!(btn.y + btn.height <= layout.groups_header_h);
        assert!(btn.x >= 0.0);
        assert!(btn.x + btn.width <= layout.group_col_w - RESIZE_HANDLE_HALF_W);

        let bx = btn.x + btn.width / 2.0;
        let by = btn.y + btn.height / 2.0;
        assert_eq!(
            layout.hit_test(bx, by, 0.0, 0.0, true, &model),
            HitTarget::GroupsClearButton
        );
        assert_eq!(layout.hit_test_resize_handle(bx, by, 0.0, true), None);
        assert_eq!(layout.hit_test_scrollbar(bx, by, true), None);

        // Unfrozen and scrolled vertically: button shifts up with the header.
        let scroll_y = 6.0;
        assert_eq!(
            layout.hit_test(bx, by - scroll_y, scroll_y, 0.0, false, &model),
            HitTarget::GroupsClearButton
        );
        assert_eq!(
            layout.hit_test(bx, by, 40.0, 0.0, false, &model),
            HitTarget::GroupCell { group_idx: 0 }
        );

        // Left side of Groupes header and vessel header resolve to Header.
        assert_eq!(
            layout.hit_test(10.0, by, 0.0, 0.0, true, &model),
            HitTarget::Header
        );
        assert_eq!(
            layout.hit_test(
                layout.vessel_card.x + layout.vessel_card.width - 14.0,
                by,
                0.0,
                0.0,
                true,
                &model
            ),
            HitTarget::Header
        );

        // Even at minimum user-resized column width, button stays disjoint from the resize handle.
        let narrow = PerListLayout::compute(
            &model,
            &PerListWidthHints::default(),
            &PerListWidthOverrides {
                group_col_w: Some(USER_MIN_COL_W),
                ..Default::default()
            },
            700.0,
            400.0,
        );
        let narrow_btn = narrow
            .groups_clear_button_rect()
            .expect("narrow groups clear button should still exist");
        assert!(narrow_btn.x + narrow_btn.width <= narrow.group_col_w - RESIZE_HANDLE_HALF_W);
        assert_eq!(
            narrow.hit_test_resize_handle(
                narrow_btn.x + narrow_btn.width - 0.5,
                narrow_btn.y + narrow_btn.height / 2.0,
                0.0,
                true
            ),
            None
        );
    }
}
