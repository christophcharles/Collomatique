use std::cell::{Cell, RefCell};

use gtk::gdk;
use gtk::glib;
use gtk::graphene;
use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, EventControllerExt, GestureDragExt, GestureExt, GestureSingleExt, SnapshotExt,
    SnapshotExtManual, WidgetExt, WidgetExtManual,
};
use gtk::subclass::prelude::*;
use relm4::gtk;

use collomatique_state_colloscopes::{PeriodId, SlotId, SubjectId, TextOrientation, WeekId};

use crate::editor::canvas_zoom::{
    DEFAULT_ZOOM, clamp_zoom, scale_rect_to_gdk, scroll_after_zoom_1d, zoom_from_wheel,
};

use super::grid_layout::{
    CELL_H_PADDING, ColumnWidthHints, ColumnWidthOverrides, CornerColKind, GridLayout, HitTarget,
    PERIOD_SEP_WIDTH, ROW_HEIGHT, Rect, ResizeHandle, USER_MAX_FIXED_COL_W, USER_MAX_WEEK_COL_W,
    USER_MIN_FIXED_COL_W, USER_MIN_WEEK_COL_W, WEEK_CELL_H_PADDING, WEEK_CELL_V_PADDING,
};
use super::grid_model::{CellState, GridModel, GridRow, Rgb};

const WHEEL_SCROLL_STEP_PX: f64 = 48.0;
const FREEZE_SHADOW_SIZE: f64 = 6.0;
const DRAG_THRESHOLD_PX: f64 = 6.0;
const AUTO_SCROLL_MARGIN_PX: f64 = 38.0;
const AUTO_SCROLL_MAX_SPEED_PX: f64 = 12.0;
const INSERT_GAP_PX: f64 = 22.0;
const GAP_ANIM_TAU_SECS: f64 = 0.055;
const GAP_SNAP_EPSILON: f64 = 0.002;
const GAP_DRAW_THRESHOLD: f64 = 0.03;

#[derive(Debug, Clone)]
enum DragMode {
    None,
    Resize {
        handle: ResizeHandle,
        start_val: f64,
        start_scroll_x: f64,
    },
    PendingSlot {
        slot_id: SlotId,
        row: usize,
        block_idx: usize,
        local_idx: usize,
        label: String,
        start_x: f64,
        start_y: f64,
    },
    ActiveSlot {
        slot_id: SlotId,
        row: usize,
        block_idx: usize,
        local_idx: usize,
        slot_count: usize,
        label: String,
        start_x: f64,
        start_y: f64,
        cur_x: f64,
        cur_y: f64,
        active_insert: Option<usize>,
    },
    PendingSubject {
        subject_id: SubjectId,
        block_idx: usize,
        label: String,
        start_x: f64,
        start_y: f64,
    },
    ActiveSubject {
        subject_id: SubjectId,
        block_idx: usize,
        label: String,
        start_x: f64,
        start_y: f64,
        cur_x: f64,
        cur_y: f64,
        active_insert: Option<usize>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GapKind {
    Slot {
        block_idx: usize,
        first_row: usize,
        slot_count: usize,
    },
    Subject {
        block_count: usize,
    },
}

#[derive(Debug, Clone)]
struct ReorderGapState {
    kind: GapKind,
    /// Opening fraction in `[0.0, 1.0]` for each boundary `0..=count`.
    gaps: Vec<f64>,
    /// Currently targeted insertion boundary, or `None` when closing / in no-op zone.
    target: Option<usize>,
}

impl ReorderGapState {
    fn new_slot(
        block_idx: usize,
        first_row: usize,
        slot_count: usize,
        target: Option<usize>,
    ) -> Self {
        Self {
            kind: GapKind::Slot {
                block_idx,
                first_row,
                slot_count,
            },
            gaps: vec![0.0; slot_count + 1],
            target,
        }
    }

    fn new_subject(block_count: usize, target: Option<usize>) -> Self {
        Self {
            kind: GapKind::Subject { block_count },
            gaps: vec![0.0; block_count + 1],
            target,
        }
    }

    /// Advances all boundary openings exponentially toward `self.target`.
    /// Returns `true` if any gap value changed.
    fn step(&mut self, dt_secs: f64) -> bool {
        let dt = dt_secs.clamp(0.0, 0.05);
        let factor = 1.0 - (-dt / GAP_ANIM_TAU_SECS).exp();
        let mut changed = false;
        for (i, g) in self.gaps.iter_mut().enumerate() {
            let goal = if self.target == Some(i) { 1.0 } else { 0.0 };
            let diff = goal - *g;
            if diff.abs() == 0.0 {
                continue;
            }
            if diff.abs() < GAP_SNAP_EPSILON {
                *g = goal;
            } else {
                *g += diff * factor;
            }
            changed = true;
        }
        changed
    }

    fn is_all_zero(&self) -> bool {
        self.gaps.iter().all(|&g| g <= 0.0)
    }

    fn total_extra_height(&self) -> f64 {
        self.gaps.iter().sum::<f64>() * INSERT_GAP_PX
    }

    fn row_y_offset(&self, row_idx: usize, row_block_idx: usize) -> f64 {
        match self.kind {
            GapKind::Slot {
                first_row,
                slot_count,
                ..
            } => {
                let r_end = first_row + slot_count;
                if row_idx < first_row {
                    0.0
                } else if row_idx < r_end {
                    let local = row_idx - first_row;
                    self.gaps[0..=local].iter().sum::<f64>() * INSERT_GAP_PX
                } else {
                    self.total_extra_height()
                }
            }
            GapKind::Subject { .. } => {
                let end = (row_block_idx + 1).min(self.gaps.len());
                self.gaps[0..end].iter().sum::<f64>() * INSERT_GAP_PX
            }
        }
    }

    fn subject_block_span_adjusted(&self, b_idx: usize, base_y: f64, base_h: f64) -> (f64, f64) {
        match self.kind {
            GapKind::Slot { block_idx, .. } => {
                if b_idx < block_idx {
                    (base_y, base_h)
                } else if b_idx == block_idx {
                    (base_y, base_h + self.total_extra_height())
                } else {
                    (base_y + self.total_extra_height(), base_h)
                }
            }
            GapKind::Subject { .. } => {
                let end = (b_idx + 1).min(self.gaps.len());
                let shift = self.gaps[0..end].iter().sum::<f64>() * INSERT_GAP_PX;
                (base_y + shift, base_h)
            }
        }
    }

    /// Vertical shift for inter-subject gap `gap_idx` (situated between subject
    /// block `gap_idx` and subject block `gap_idx + 1`).
    fn subject_gap_y_offset(&self, gap_idx: usize) -> f64 {
        match self.kind {
            GapKind::Slot { block_idx, .. } => {
                if gap_idx < block_idx {
                    0.0
                } else {
                    self.total_extra_height()
                }
            }
            GapKind::Subject { .. } => {
                let end = (gap_idx + 1).min(self.gaps.len());
                self.gaps[0..end].iter().sum::<f64>() * INSERT_GAP_PX
            }
        }
    }

    /// Returns `(band_y, band_h)` in content space for insertion boundary `i`.
    fn insertion_band_span(&self, layout: &GridLayout, boundary_idx: usize) -> Option<(f64, f64)> {
        let opening = *self.gaps.get(boundary_idx)?;
        if opening <= GAP_DRAW_THRESHOLD {
            return None;
        }
        let h = opening * INSERT_GAP_PX;
        let prior_shift = self.gaps[0..boundary_idx].iter().sum::<f64>() * INSERT_GAP_PX;
        let base_y = match self.kind {
            GapKind::Slot {
                block_idx,
                first_row,
                slot_count,
            } => {
                if boundary_idx < slot_count {
                    *layout.row_y.get(first_row + boundary_idx)?
                } else {
                    let &(by, bh) = layout.subject_block_spans.get(block_idx)?;
                    by + bh
                }
            }
            GapKind::Subject { block_count } => {
                if boundary_idx < block_count {
                    layout.subject_block_spans.get(boundary_idx)?.0
                } else {
                    let &(by, bh) = layout.subject_block_spans.last()?;
                    by + bh
                }
            }
        };
        Some((base_y + prior_shift, h))
    }

    /// Whether a slot-drag insertion gap is visibly open immediately above `row_idx`.
    fn has_open_slot_gap_above(&self, row_idx: usize) -> bool {
        match self.kind {
            GapKind::Slot {
                first_row,
                slot_count,
                ..
            } if row_idx >= first_row && row_idx < first_row + slot_count => {
                let local = row_idx - first_row;
                self.gaps
                    .get(local)
                    .is_some_and(|&g| g > GAP_DRAW_THRESHOLD)
            }
            _ => false,
        }
    }

    /// Whether a slot-drag insertion gap is visibly open immediately below the
    /// last row of its subject block.
    fn has_open_slot_gap_below_last(&self, row_idx: usize) -> bool {
        match self.kind {
            GapKind::Slot {
                first_row,
                slot_count,
                ..
            } if slot_count > 0 && row_idx + 1 == first_row + slot_count => self
                .gaps
                .get(slot_count)
                .is_some_and(|&g| g > GAP_DRAW_THRESHOLD),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OpenPopoverTarget {
    Cell(SlotId, WeekId),
    NoGroupListRegion(SubjectId, PeriodId),
    WeekHeader(WeekId),
    PeriodHeader(PeriodId),
    SlotCell(SlotId),
    SubjectBlock(SubjectId),
    TeachersCorner,
    SubjectsCorner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenCoords {
    Cell { row: usize, col: usize },
    NoGroupListRegion { region_idx: usize },
    WeekHeader { col: usize },
    PeriodHeader { period_idx: usize },
    SlotCell { row: usize },
    SubjectBlock { block_idx: usize },
    TeachersCorner,
    SubjectsCorner,
}

type CellClickCallback = Box<dyn Fn(SlotId, WeekId, gdk::Rectangle)>;
type NoGroupListRegionClickCallback = Box<dyn Fn(SubjectId, PeriodId, gdk::Rectangle)>;
type WeekHeaderClickCallback = Box<dyn Fn(WeekId, gdk::Rectangle)>;
type PeriodHeaderClickCallback = Box<dyn Fn(PeriodId, gdk::Rectangle)>;
type SlotCellClickCallback = Box<dyn Fn(SlotId, gdk::Rectangle)>;
type SubjectBlockClickCallback = Box<dyn Fn(SubjectId, gdk::Rectangle)>;
type EmptySubjectRowClickCallback = Box<dyn Fn(SubjectId, gdk::Rectangle)>;
type TeachersCornerClickCallback = Box<dyn Fn(gdk::Rectangle)>;
type SubjectsCornerClickCallback = Box<dyn Fn(gdk::Rectangle)>;
type SlotReorderedCallback = Box<dyn Fn(SlotId, usize)>;
type SubjectReorderedCallback = Box<dyn Fn(SubjectId, usize)>;
type ScrolledCallback = Box<dyn Fn()>;
type ZoomChangedCallback = Box<dyn Fn(f64)>;

mod imp {
    use super::*;

    pub struct ColloscopeGridCanvas {
        pub(super) model: RefCell<GridModel>,
        pub(super) layout: RefCell<GridLayout>,
        pub(super) width_hints: RefCell<ColumnWidthHints>,
        pub(super) width_overrides: Cell<ColumnWidthOverrides>,
        pub(super) frozen: Cell<bool>,
        pub(super) zoom: Cell<f64>,
        pub(super) pinch_start_zoom: Cell<f64>,
        pub(super) last_pointer: Cell<Option<(f64, f64)>>,
        pub(super) scroll_x: Cell<f64>,
        pub(super) scroll_y: Cell<f64>,
        pub(super) viewport_w: Cell<f64>,
        pub(super) viewport_h: Cell<f64>,
        pub(super) hovered: Cell<HitTarget>,
        pub(super) hovered_resize: Cell<Option<ResizeHandle>>,
        pub(super) drag_mode: RefCell<DragMode>,
        pub(super) gap_state: RefCell<Option<ReorderGapState>>,
        pub(super) tick_callback_id: RefCell<Option<gtk::TickCallbackId>>,
        pub(super) last_frame_time_us: Cell<Option<i64>>,
        pub(super) suppress_click: Cell<bool>,
        pub(super) open_target: Cell<Option<OpenCoords>>,
        pub(super) hadj: gtk::Adjustment,
        pub(super) vadj: gtk::Adjustment,
        pub(super) syncing_adj: Cell<bool>,
        pub(super) on_cell_clicked: RefCell<Option<CellClickCallback>>,
        pub(super) on_no_group_list_region_clicked: RefCell<Option<NoGroupListRegionClickCallback>>,
        pub(super) on_week_header_clicked: RefCell<Option<WeekHeaderClickCallback>>,
        pub(super) on_period_header_clicked: RefCell<Option<PeriodHeaderClickCallback>>,
        pub(super) on_slot_cell_clicked: RefCell<Option<SlotCellClickCallback>>,
        pub(super) on_subject_block_clicked: RefCell<Option<SubjectBlockClickCallback>>,
        pub(super) on_empty_subject_row_clicked: RefCell<Option<EmptySubjectRowClickCallback>>,
        pub(super) on_teachers_corner_clicked: RefCell<Option<TeachersCornerClickCallback>>,
        pub(super) on_subjects_corner_clicked: RefCell<Option<SubjectsCornerClickCallback>>,
        pub(super) on_slot_reordered: RefCell<Option<SlotReorderedCallback>>,
        pub(super) on_subject_reordered: RefCell<Option<SubjectReorderedCallback>>,
        pub(super) on_scrolled: RefCell<Option<ScrolledCallback>>,
        pub(super) on_zoom_changed: RefCell<Option<ZoomChangedCallback>>,
    }

    impl Default for ColloscopeGridCanvas {
        fn default() -> Self {
            Self {
                model: RefCell::new(GridModel::default()),
                layout: RefCell::new(GridLayout::default()),
                width_hints: RefCell::new(ColumnWidthHints::default()),
                width_overrides: Cell::new(ColumnWidthOverrides::default()),
                frozen: Cell::new(true),
                zoom: Cell::new(DEFAULT_ZOOM),
                pinch_start_zoom: Cell::new(DEFAULT_ZOOM),
                last_pointer: Cell::new(None),
                scroll_x: Cell::new(0.0),
                scroll_y: Cell::new(0.0),
                viewport_w: Cell::new(0.0),
                viewport_h: Cell::new(0.0),
                hovered: Cell::new(HitTarget::None),
                hovered_resize: Cell::new(None),
                drag_mode: RefCell::new(DragMode::None),
                gap_state: RefCell::new(None),
                tick_callback_id: RefCell::new(None),
                last_frame_time_us: Cell::new(None),
                suppress_click: Cell::new(false),
                open_target: Cell::new(None),
                hadj: gtk::Adjustment::new(0.0, 0.0, 0.0, 48.0, 200.0, 0.0),
                vadj: gtk::Adjustment::new(0.0, 0.0, 0.0, 32.0, 160.0, 0.0),
                syncing_adj: Cell::new(false),
                on_cell_clicked: RefCell::new(None),
                on_no_group_list_region_clicked: RefCell::new(None),
                on_week_header_clicked: RefCell::new(None),
                on_period_header_clicked: RefCell::new(None),
                on_slot_cell_clicked: RefCell::new(None),
                on_subject_block_clicked: RefCell::new(None),
                on_empty_subject_row_clicked: RefCell::new(None),
                on_teachers_corner_clicked: RefCell::new(None),
                on_subjects_corner_clicked: RefCell::new(None),
                on_slot_reordered: RefCell::new(None),
                on_subject_reordered: RefCell::new(None),
                on_scrolled: RefCell::new(None),
                on_zoom_changed: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ColloscopeGridCanvas {
        const NAME: &'static str = "CollomatiqueColloscopeGridCanvas";
        type Type = super::ColloscopeGridCanvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for ColloscopeGridCanvas {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_hexpand(true);
            obj.set_vexpand(true);
            obj.set_focusable(true);
            obj.set_overflow(gtk::Overflow::Hidden);
            obj.set_has_tooltip(true);

            // Sync scrollbars -> canvas
            {
                let obj_weak = obj.downgrade();
                self.hadj.connect_value_changed(move |adj| {
                    let Some(obj) = obj_weak.upgrade() else {
                        return;
                    };
                    let imp = obj.imp();
                    if imp.syncing_adj.get() {
                        return;
                    }
                    let new_x = adj.value();
                    if (new_x - imp.scroll_x.get()).abs() > 0.01 {
                        imp.scroll_x.set(new_x);
                        obj.notify_scrolled();
                        obj.queue_draw();
                    }
                });
            }
            {
                let obj_weak = obj.downgrade();
                self.vadj.connect_value_changed(move |adj| {
                    let Some(obj) = obj_weak.upgrade() else {
                        return;
                    };
                    let imp = obj.imp();
                    if imp.syncing_adj.get() {
                        return;
                    }
                    let new_y = adj.value();
                    if (new_y - imp.scroll_y.get()).abs() > 0.01 {
                        imp.scroll_y.set(new_y);
                        obj.notify_scrolled();
                        obj.queue_draw();
                    }
                });
            }

            // Motion controller: hover highlight & cursor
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

            // Drag gesture: column divider resize & slot/subject drag-and-drop reordering
            let drag = gtk::GestureDrag::new();
            drag.set_button(gdk::BUTTON_PRIMARY);
            {
                let obj_weak = obj.downgrade();
                drag.connect_drag_begin(move |_, start_x, start_y| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.handle_drag_begin(start_x, start_y);
                    }
                });
            }
            {
                let obj_weak = obj.downgrade();
                drag.connect_drag_update(move |_, offset_x, offset_y| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.handle_drag_update(offset_x, offset_y);
                    }
                });
            }
            {
                let obj_weak = obj.downgrade();
                drag.connect_drag_end(move |_, _offset_x, _offset_y| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.handle_drag_end(true);
                    }
                });
            }
            {
                let obj_weak = obj.downgrade();
                drag.connect_cancel(move |_, _| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.handle_drag_end(false);
                    }
                });
            }
            obj.add_controller(drag);

            // Key controller: Escape cancels an active reorder drag
            let key = gtk::EventControllerKey::new();
            {
                let obj_weak = obj.downgrade();
                key.connect_key_pressed(move |_, keyval, _keycode, _state| {
                    let Some(obj) = obj_weak.upgrade() else {
                        return glib::Propagation::Proceed;
                    };
                    if keyval == gdk::Key::Escape {
                        obj.handle_escape_key()
                    } else {
                        glib::Propagation::Proceed
                    }
                });
            }
            obj.add_controller(key);

            // Click gesture: double-click divider reset & open interrogation popover
            let click = gtk::GestureClick::new();
            click.set_button(gdk::BUTTON_PRIMARY);
            {
                let obj_weak = obj.downgrade();
                click.connect_pressed(move |gesture, n_press, x, y| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.handle_click_pressed(gesture, n_press, x, y);
                    }
                });
            }
            {
                let obj_weak = obj.downgrade();
                click.connect_released(move |_, _n_press, x, y| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.handle_click_released(x, y);
                    }
                });
            }
            obj.add_controller(click);

            // Scroll controller: 2D touchpad + wheel (+ Shift-wheel horizontal, Ctrl-wheel zoom)
            let scroll =
                gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
            {
                let obj_weak = obj.downgrade();
                scroll.connect_scroll(move |ctrl, dx, dy| {
                    let Some(obj) = obj_weak.upgrade() else {
                        return glib::Propagation::Proceed;
                    };
                    obj.handle_scroll(ctrl, dx, dy)
                });
            }
            obj.add_controller(scroll);

            // Pinch-to-zoom gesture (touchpad / touchscreen)
            let zoom_gesture = gtk::GestureZoom::new();
            {
                let obj_weak = obj.downgrade();
                zoom_gesture.connect_begin(move |_, _| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.imp().pinch_start_zoom.set(obj.imp().zoom.get());
                    }
                });
            }
            {
                let obj_weak = obj.downgrade();
                zoom_gesture.connect_scale_changed(move |gesture, scale| {
                    if let Some(obj) = obj_weak.upgrade() {
                        let start_zoom = obj.imp().pinch_start_zoom.get();
                        let (ax, ay) = gesture.bounding_box_center().unwrap_or_else(|| {
                            let imp = obj.imp();
                            (imp.viewport_w.get() * 0.5, imp.viewport_h.get() * 0.5)
                        });
                        obj.set_zoom_at(start_zoom * scale, ax, ay, true);
                    }
                });
            }
            obj.add_controller(zoom_gesture);

            // Dynamic tooltips
            obj.connect_query_tooltip(|widget, x, y, _keyboard_mode, tooltip| {
                widget.handle_query_tooltip(x as f64, y as f64, tooltip)
            });

            obj.connect_unmap(|widget| {
                widget.cancel_drag_immediate();
            });
        }

        fn dispose(&self) {
            self.obj().stop_tick_callback();
            *self.drag_mode.borrow_mut() = DragMode::None;
            *self.gap_state.borrow_mut() = None;
        }
    }

    impl WidgetImpl for ColloscopeGridCanvas {
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            let phys_vw = width.max(0) as f64;
            let phys_vh = height.max(0) as f64;
            self.viewport_w.set(phys_vw);
            self.viewport_h.set(phys_vh);

            let (vw, vh) = self.obj().logical_viewport();
            let (clamped_x, clamped_y) = {
                let extra_h = self.obj().current_extra_height();
                let layout = self.layout.borrow();
                let max_x = layout.max_scroll_x(vw);
                let max_y = (layout.total_height + extra_h - vh).max(0.0);
                (
                    self.scroll_x.get().clamp(0.0, max_x),
                    self.scroll_y.get().clamp(0.0, max_y),
                )
            };
            self.scroll_x.set(clamped_x);
            self.scroll_y.set(clamped_y);

            let obj = self.obj().clone();
            glib::idle_add_local_once(move || {
                obj.sync_adjustments();
            });
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw_snapshot(snapshot);
        }
    }
}

glib::wrapper! {
    pub struct ColloscopeGridCanvas(ObjectSubclass<imp::ColloscopeGridCanvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for ColloscopeGridCanvas {
    fn default() -> Self {
        Self::new()
    }
}

impl ColloscopeGridCanvas {
    pub fn new() -> Self {
        glib::Object::new()
    }

    pub fn hadjustment(&self) -> gtk::Adjustment {
        self.imp().hadj.clone()
    }

    pub fn vadjustment(&self) -> gtk::Adjustment {
        self.imp().vadj.clone()
    }

    pub fn set_on_cell_clicked<F>(&self, f: F)
    where
        F: Fn(SlotId, WeekId, gdk::Rectangle) + 'static,
    {
        *self.imp().on_cell_clicked.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_week_header_clicked<F>(&self, f: F)
    where
        F: Fn(WeekId, gdk::Rectangle) + 'static,
    {
        *self.imp().on_week_header_clicked.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_period_header_clicked<F>(&self, f: F)
    where
        F: Fn(PeriodId, gdk::Rectangle) + 'static,
    {
        *self.imp().on_period_header_clicked.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_slot_cell_clicked<F>(&self, f: F)
    where
        F: Fn(SlotId, gdk::Rectangle) + 'static,
    {
        *self.imp().on_slot_cell_clicked.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_subject_block_clicked<F>(&self, f: F)
    where
        F: Fn(SubjectId, gdk::Rectangle) + 'static,
    {
        *self.imp().on_subject_block_clicked.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_empty_subject_row_clicked<F>(&self, f: F)
    where
        F: Fn(SubjectId, gdk::Rectangle) + 'static,
    {
        *self.imp().on_empty_subject_row_clicked.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_no_group_list_region_clicked<F>(&self, f: F)
    where
        F: Fn(SubjectId, PeriodId, gdk::Rectangle) + 'static,
    {
        *self.imp().on_no_group_list_region_clicked.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_teachers_corner_clicked<F>(&self, f: F)
    where
        F: Fn(gdk::Rectangle) + 'static,
    {
        *self.imp().on_teachers_corner_clicked.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_subjects_corner_clicked<F>(&self, f: F)
    where
        F: Fn(gdk::Rectangle) + 'static,
    {
        *self.imp().on_subjects_corner_clicked.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_slot_reordered<F>(&self, f: F)
    where
        F: Fn(SlotId, usize) + 'static,
    {
        *self.imp().on_slot_reordered.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_subject_reordered<F>(&self, f: F)
    where
        F: Fn(SubjectId, usize) + 'static,
    {
        *self.imp().on_subject_reordered.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_scrolled<F>(&self, f: F)
    where
        F: Fn() + 'static,
    {
        *self.imp().on_scrolled.borrow_mut() = Some(Box::new(f));
    }

    pub fn zoom(&self) -> f64 {
        self.imp().zoom.get()
    }

    pub fn set_zoom(&self, zoom: f64) {
        let imp = self.imp();
        let anchor_x = imp.viewport_w.get() * 0.5;
        let anchor_y = imp.viewport_h.get() * 0.5;
        self.set_zoom_at(zoom, anchor_x, anchor_y, false);
    }

    pub fn set_on_zoom_changed<F>(&self, f: F)
    where
        F: Fn(f64) + 'static,
    {
        *self.imp().on_zoom_changed.borrow_mut() = Some(Box::new(f));
    }

    fn logical_viewport(&self) -> (f64, f64) {
        let imp = self.imp();
        let z = imp.zoom.get();
        (imp.viewport_w.get() / z, imp.viewport_h.get() / z)
    }

    fn set_zoom_at(&self, new_zoom: f64, anchor_x: f64, anchor_y: f64, notify_cb: bool) {
        let imp = self.imp();
        let old_zoom = imp.zoom.get();
        let clamped = clamp_zoom(new_zoom);
        if (clamped - old_zoom).abs() < 1e-6 {
            return;
        }

        let phys_vw = imp.viewport_w.get();
        let phys_vh = imp.viewport_h.get();
        let old_vw = phys_vw / old_zoom;
        let old_vh = phys_vh / old_zoom;
        let new_vw = phys_vw / clamped;
        let new_vh = phys_vh / clamped;
        let frozen = imp.frozen.get();
        let extra_h = self.current_extra_height();

        let (new_sx, new_sy) = {
            let layout = imp.layout.borrow();
            let frozen_left = if layout.effective_freeze_left(old_vw, frozen) {
                layout.frozen_left_w
            } else {
                0.0
            };
            let frozen_top = if layout.effective_freeze_top(old_vh, frozen) {
                layout.frozen_top_h
            } else {
                0.0
            };
            let sx =
                scroll_after_zoom_1d(imp.scroll_x.get(), old_zoom, clamped, anchor_x, frozen_left);
            let sy =
                scroll_after_zoom_1d(imp.scroll_y.get(), old_zoom, clamped, anchor_y, frozen_top);
            let max_x = layout.max_scroll_x(new_vw);
            let max_y = (layout.total_height + extra_h - new_vh).max(0.0);
            (sx.clamp(0.0, max_x), sy.clamp(0.0, max_y))
        };

        imp.zoom.set(clamped);
        imp.scroll_x.set(new_sx);
        imp.scroll_y.set(new_sy);

        self.sync_adjustments();
        self.notify_scrolled();
        self.queue_draw();

        if notify_cb && let Some(cb) = imp.on_zoom_changed.borrow().as_ref() {
            cb(clamped);
        }
    }

    fn recompute_layout(&self) {
        let imp = self.imp();
        let layout = GridLayout::compute(
            &imp.model.borrow(),
            &imp.width_hints.borrow(),
            imp.width_overrides.get(),
        );
        *imp.layout.borrow_mut() = layout;

        let (vw, vh) = self.logical_viewport();
        let (sx, sy) =
            imp.layout
                .borrow()
                .clamp_scroll(imp.scroll_x.get(), imp.scroll_y.get(), vw, vh);
        imp.scroll_x.set(sx);
        imp.scroll_y.set(sy);

        self.sync_adjustments();
        self.queue_draw();
    }

    pub(super) fn set_model(&self, model: GridModel) {
        let hints = self.measure_width_hints(&model);

        let imp = self.imp();
        let is_resizing = matches!(*imp.drag_mode.borrow(), DragMode::Resize { .. });
        if !is_resizing {
            self.cancel_drag_immediate();
        } else {
            self.reset_gap_animation();
        }

        *imp.width_hints.borrow_mut() = hints;
        *imp.model.borrow_mut() = model;

        if matches!(*imp.drag_mode.borrow(), DragMode::None) {
            imp.hovered.set(HitTarget::None);
            imp.hovered_resize.set(None);
            self.set_cursor_from_name(None);
        }

        self.recompute_layout();
    }

    pub fn set_frozen(&self, frozen: bool) {
        let imp = self.imp();
        if imp.frozen.get() != frozen {
            imp.frozen.set(frozen);
            imp.hovered.set(HitTarget::None);
            if matches!(*imp.drag_mode.borrow(), DragMode::None) {
                imp.hovered_resize.set(None);
                self.set_cursor_from_name(None);
            }
            self.queue_draw();
        }
    }

    pub(super) fn set_open_target(&self, target: Option<OpenPopoverTarget>) {
        let imp = self.imp();
        let coords = target.and_then(|t| {
            let model = imp.model.borrow();
            match t {
                OpenPopoverTarget::Cell(slot_id, week_id) => model
                    .find_cell_coords(slot_id, week_id)
                    .map(|(row, col)| OpenCoords::Cell { row, col }),
                OpenPopoverTarget::NoGroupListRegion(subject_id, period_id) => model
                    .find_no_group_list_region_idx(subject_id, period_id)
                    .map(|region_idx| OpenCoords::NoGroupListRegion { region_idx }),
                OpenPopoverTarget::WeekHeader(week_id) => model
                    .find_week_col(week_id)
                    .map(|col| OpenCoords::WeekHeader { col }),
                OpenPopoverTarget::PeriodHeader(period_id) => model
                    .find_period_idx(period_id)
                    .map(|period_idx| OpenCoords::PeriodHeader { period_idx }),
                OpenPopoverTarget::SlotCell(slot_id) => model
                    .find_slot_row(slot_id)
                    .map(|row| OpenCoords::SlotCell { row }),
                OpenPopoverTarget::SubjectBlock(subject_id) => model
                    .find_subject_block_idx(subject_id)
                    .map(|block_idx| OpenCoords::SubjectBlock { block_idx }),
                OpenPopoverTarget::TeachersCorner => Some(OpenCoords::TeachersCorner),
                OpenPopoverTarget::SubjectsCorner => Some(OpenCoords::SubjectsCorner),
            }
        });
        if imp.open_target.get() != coords {
            imp.open_target.set(coords);
            self.queue_draw();
        }
    }

    fn notify_scrolled(&self) {
        if let Some(cb) = self.imp().on_scrolled.borrow().as_ref() {
            cb();
        }
    }

    fn current_extra_height(&self) -> f64 {
        self.imp()
            .gap_state
            .borrow()
            .as_ref()
            .map_or(0.0, ReorderGapState::total_extra_height)
    }

    fn drag_content_y(&self, cur_y: f64) -> f64 {
        let imp = self.imp();
        let (_, vh) = self.logical_viewport();
        let frozen = imp.frozen.get();
        let eff_top = {
            let layout = imp.layout.borrow();
            if layout.effective_freeze_top(vh, frozen) {
                layout.frozen_top_h
            } else {
                0.0
            }
        };
        let clamped_y = if vh > eff_top {
            cur_y.clamp(eff_top, vh)
        } else {
            cur_y
        };
        clamped_y + imp.scroll_y.get()
    }

    fn sync_adjustments(&self) {
        let imp = self.imp();
        let (total_width, total_height, week_col_w) = {
            let layout = imp.layout.borrow();
            (layout.total_width, layout.total_height, layout.week_col_w)
        };
        let extra_h = self.current_extra_height();
        let (vw, vh) = self.logical_viewport();
        let sx = imp.scroll_x.get();
        let sy = imp.scroll_y.get();

        imp.syncing_adj.set(true);
        Self::configure_adjustment_if_changed(
            &imp.hadj,
            sx,
            total_width.max(vw),
            week_col_w.max(40.0),
            (vw * 0.85).max(80.0),
            vw,
        );
        let v_upper = (total_height + extra_h).max(sy + vh).max(vh);
        Self::configure_adjustment_if_changed(
            &imp.vadj,
            sy,
            v_upper,
            ROW_HEIGHT,
            (vh * 0.85).max(80.0),
            vh,
        );
        imp.syncing_adj.set(false);
    }

    fn configure_adjustment_if_changed(
        adj: &gtk::Adjustment,
        value: f64,
        upper: f64,
        step: f64,
        page_inc: f64,
        page_size: f64,
    ) {
        if (adj.value() - value).abs() > 0.01
            || (adj.upper() - upper).abs() > 0.01
            || (adj.page_size() - page_size).abs() > 0.01
            || (adj.step_increment() - step).abs() > 0.01
            || (adj.page_increment() - page_inc).abs() > 0.01
        {
            adj.configure(value, 0.0, upper, step, page_inc, page_size);
        }
    }

    fn measure_width_hints(&self, model: &GridModel) -> ColumnWidthHints {
        let base_font = self.base_font();
        let mut bold_font = base_font.clone();
        bold_font.set_weight(pango::Weight::Bold);
        let mut small_font = base_font.clone();
        small_font.set_size(((base_font.size() as f64) * 0.86).round() as i32);

        let measure = |text: &str, font: &pango::FontDescription| -> f64 {
            if text.is_empty() {
                return 0.0;
            }
            let layout = self.create_pango_layout(Some(text));
            layout.set_font_description(Some(font));
            layout.pixel_size().0 as f64
        };

        let mut max_subject = measure("Matière", &bold_font);
        if let Some(sub) = model.no_interrogation_subjects_label() {
            max_subject = max_subject.max(measure(&sub, &small_font));
        }
        for block in &model.subject_blocks {
            max_subject = max_subject.max(measure(&block.subject_name, &bold_font));
        }

        let mut max_teacher = measure("Colleur", &bold_font);
        if let Some(sub) = model.unassigned_teachers_label() {
            max_teacher = max_teacher.max(measure(&sub, &small_font));
        }
        let mut max_time = measure("Horaire", &bold_font);
        let mut max_week_cell = measure("00/00", &base_font);

        for week in &model.weeks {
            max_week_cell = max_week_cell.max(measure(&week.number_label, &bold_font));
        }

        let mut row_vertical_text_w = Vec::with_capacity(model.rows.len());

        for row in &model.rows {
            match row {
                GridRow::Slot(slot_row) => {
                    max_teacher = max_teacher.max(measure(&slot_row.teacher_name, &base_font));
                    max_time = max_time.max(measure(&slot_row.slot_time, &base_font));

                    let mut max_row_vert = 0.0_f64;
                    for cell in &slot_row.cells {
                        let text = cell.text();
                        if !text.is_empty() {
                            let w = measure(text, &base_font);
                            match slot_row.orientation {
                                TextOrientation::Horizontal => {
                                    max_week_cell = max_week_cell.max(w);
                                }
                                TextOrientation::Vertical => {
                                    max_row_vert = max_row_vert.max(w);
                                }
                            }
                        }
                    }
                    row_vertical_text_w.push(max_row_vert);
                }
                GridRow::EmptySubjectPlaceholder(_) => {
                    row_vertical_text_w.push(0.0);
                }
            }
        }

        ColumnWidthHints {
            max_subject_text_w: max_subject,
            max_teacher_text_w: max_teacher,
            max_time_text_w: max_time,
            max_week_cell_text_w: max_week_cell,
            row_vertical_text_w,
        }
    }

    fn base_font(&self) -> pango::FontDescription {
        let mut desc = self
            .pango_context()
            .font_description()
            .unwrap_or_else(|| pango::FontDescription::from_string("Sans 10"));
        if desc.size() <= 0 {
            desc.set_size(10 * pango::SCALE);
        }
        desc
    }

    fn handle_motion(&self, x: f64, y: f64) {
        let imp = self.imp();
        imp.last_pointer.set(Some((x, y)));
        if !matches!(*imp.drag_mode.borrow(), DragMode::None) || imp.gap_state.borrow().is_some() {
            return;
        }

        let z = imp.zoom.get();
        let lx = x / z;
        let ly = y / z;
        let sx = imp.scroll_x.get();
        let sy = imp.scroll_y.get();
        let (vw, vh) = self.logical_viewport();
        let frozen = imp.frozen.get();

        if let Some(handle) = imp
            .layout
            .borrow()
            .hit_test_resize_handle(lx, ly, sx, sy, vw, vh, frozen)
        {
            if imp.hovered_resize.get() != Some(handle) || imp.hovered.get() != HitTarget::None {
                imp.hovered_resize.set(Some(handle));
                imp.hovered.set(HitTarget::None);
                self.set_cursor_from_name(Some("col-resize"));
                self.queue_draw();
            }
            return;
        }

        let cleared_resize = imp.hovered_resize.take().is_some();
        let target = imp.layout.borrow().hit_test(lx, ly, sx, sy, vw, vh, frozen);
        if cleared_resize || imp.hovered.get() != target {
            imp.hovered.set(target);
            let cursor = {
                let model = imp.model.borrow();
                match target {
                    HitTarget::Cell { row, col } => (model
                        .rows
                        .get(row)
                        .and_then(|r| r.as_slot())
                        .and_then(|r| r.cells.get(col))
                        .is_some_and(|c| c.is_clickable())
                        || model.find_no_group_list_region_at(row, col).is_some())
                    .then_some("pointer"),
                    HitTarget::WeekHeader { col } => (col < model.weeks.len()).then_some("pointer"),
                    HitTarget::PeriodHeader { period_idx } => {
                        (period_idx < model.periods.len()).then_some("pointer")
                    }
                    HitTarget::RowHeader { row } => {
                        model.rows.get(row).and_then(|r| r.as_slot()).map(|r| {
                            let draggable = model
                                .subject_blocks
                                .get(r.subject_block_index)
                                .is_some_and(|b| b.row_count >= 2);
                            if draggable { "grab" } else { "pointer" }
                        })
                    }
                    HitTarget::SubjectBlockHeader { block_idx } => (block_idx
                        < model.subject_blocks.len())
                    .then_some(if model.subject_blocks.len() >= 2 {
                        "grab"
                    } else {
                        "pointer"
                    }),
                    HitTarget::EmptySubjectRow { row } => model
                        .rows
                        .get(row)
                        .is_some_and(|r| r.is_placeholder())
                        .then_some("pointer"),
                    HitTarget::CornerHeader {
                        col: CornerColKind::Subject | CornerColKind::Teacher,
                    } => Some("pointer"),
                    _ => None,
                }
            };
            self.set_cursor_from_name(cursor);
            self.queue_draw();
        }
    }

    fn handle_leave(&self) {
        let imp = self.imp();
        imp.last_pointer.set(None);
        if matches!(
            *imp.drag_mode.borrow(),
            DragMode::Resize { .. } | DragMode::ActiveSlot { .. } | DragMode::ActiveSubject { .. }
        ) {
            return;
        }
        let had_hover = imp.hovered.get() != HitTarget::None;
        let had_resize = imp.hovered_resize.take().is_some();
        if had_hover || had_resize {
            imp.hovered.set(HitTarget::None);
            self.set_cursor_from_name(None);
            self.queue_draw();
        }
    }

    fn handle_drag_begin(&self, start_x: f64, start_y: f64) {
        let imp = self.imp();
        let z = imp.zoom.get();
        let lx = start_x / z;
        let ly = start_y / z;
        let sx = imp.scroll_x.get();
        let sy = imp.scroll_y.get();
        let (vw, vh) = self.logical_viewport();
        let frozen = imp.frozen.get();

        // Priority 1: Column resize handles always win.
        if let Some(handle) = imp
            .layout
            .borrow()
            .hit_test_resize_handle(lx, ly, sx, sy, vw, vh, frozen)
        {
            let start_val = {
                let layout = imp.layout.borrow();
                match handle {
                    ResizeHandle::Subject => layout.subject_col_w,
                    ResizeHandle::Teacher => layout.teacher_col_w,
                    ResizeHandle::Time => layout.time_col_w,
                    ResizeHandle::Week { .. } => layout.week_col_w,
                }
            };

            *imp.drag_mode.borrow_mut() = DragMode::Resize {
                handle,
                start_val,
                start_scroll_x: sx,
            };
            imp.hovered_resize.set(Some(handle));
            imp.hovered.set(HitTarget::None);
            imp.suppress_click.set(true);
            self.set_cursor_from_name(Some("col-resize"));
            self.notify_scrolled();
            self.queue_draw();
            return;
        }

        // Priority 2: Potential slot or subject drag (commits once moved past DRAG_THRESHOLD_PX).
        let target = imp.layout.borrow().hit_test(lx, ly, sx, sy, vw, vh, frozen);
        let pending = {
            let model = imp.model.borrow();
            match target {
                HitTarget::RowHeader { row } => {
                    model.rows.get(row).and_then(|r| r.as_slot()).and_then(|s| {
                        let block = model.subject_blocks.get(s.subject_block_index)?;
                        if block.row_count < 2 {
                            return None;
                        }
                        let local_idx = row.checked_sub(block.first_row)?;
                        Some(DragMode::PendingSlot {
                            slot_id: s.slot_id,
                            row,
                            block_idx: s.subject_block_index,
                            local_idx,
                            label: format!("{} · {}", s.teacher_name, s.slot_time),
                            start_x: lx,
                            start_y: ly,
                        })
                    })
                }
                HitTarget::SubjectBlockHeader { block_idx } => {
                    if model.subject_blocks.len() < 2 {
                        None
                    } else {
                        model
                            .subject_blocks
                            .get(block_idx)
                            .map(|b| DragMode::PendingSubject {
                                subject_id: b.subject_id,
                                block_idx,
                                label: b.subject_name.clone(),
                                start_x: lx,
                                start_y: ly,
                            })
                    }
                }
                _ => None,
            }
        };
        if let Some(mode) = pending {
            *imp.drag_mode.borrow_mut() = mode;
        }
    }

    fn handle_drag_update(&self, offset_x: f64, offset_y: f64) {
        let imp = self.imp();
        let z = imp.zoom.get();
        let lox = offset_x / z;
        let loy = offset_y / z;
        let mode_snapshot = imp.drag_mode.borrow().clone();
        match mode_snapshot {
            DragMode::None => {}
            DragMode::Resize {
                handle,
                start_val,
                start_scroll_x,
            } => {
                self.update_resize_drag(handle, start_val, start_scroll_x, lox);
            }
            DragMode::PendingSlot {
                slot_id,
                row,
                block_idx,
                local_idx,
                label,
                start_x,
                start_y,
            } => {
                if offset_x.hypot(offset_y) < DRAG_THRESHOLD_PX {
                    return;
                }
                let Some((first_row, slot_count)) = imp
                    .model
                    .borrow()
                    .subject_blocks
                    .get(block_idx)
                    .map(|b| (b.first_row, b.row_count))
                else {
                    *imp.drag_mode.borrow_mut() = DragMode::None;
                    return;
                };
                if slot_count < 2 {
                    *imp.drag_mode.borrow_mut() = DragMode::None;
                    return;
                }
                let cur_x = start_x + lox;
                let cur_y = start_y + loy;
                let content_y = self.drag_content_y(cur_y);
                let active_insert = {
                    let layout = imp.layout.borrow();
                    compute_slot_insert_index(
                        &layout.row_y,
                        &layout.row_heights,
                        first_row,
                        slot_count,
                        local_idx,
                        content_y,
                    )
                };
                *imp.drag_mode.borrow_mut() = DragMode::ActiveSlot {
                    slot_id,
                    row,
                    block_idx,
                    local_idx,
                    slot_count,
                    label,
                    start_x,
                    start_y,
                    cur_x,
                    cur_y,
                    active_insert,
                };
                *imp.gap_state.borrow_mut() = Some(ReorderGapState::new_slot(
                    block_idx,
                    first_row,
                    slot_count,
                    active_insert,
                ));
                imp.suppress_click.set(true);
                imp.hovered.set(HitTarget::None);
                imp.hovered_resize.set(None);
                self.set_cursor_from_name(Some("grabbing"));
                self.grab_focus();
                self.notify_scrolled();
                self.ensure_tick_callback();
                self.queue_draw();
            }
            DragMode::ActiveSlot {
                block_idx,
                local_idx,
                slot_count,
                start_x,
                start_y,
                ..
            } => {
                let cur_x = start_x + lox;
                let cur_y = start_y + loy;
                let content_y = self.drag_content_y(cur_y);
                let first_row = imp
                    .model
                    .borrow()
                    .subject_blocks
                    .get(block_idx)
                    .map(|b| b.first_row);
                let active_insert = first_row.and_then(|fr| {
                    let layout = imp.layout.borrow();
                    compute_slot_insert_index(
                        &layout.row_y,
                        &layout.row_heights,
                        fr,
                        slot_count,
                        local_idx,
                        content_y,
                    )
                });
                if let DragMode::ActiveSlot {
                    cur_x: ref mut x,
                    cur_y: ref mut y,
                    active_insert: ref mut ins,
                    ..
                } = *imp.drag_mode.borrow_mut()
                {
                    *x = cur_x;
                    *y = cur_y;
                    *ins = active_insert;
                }
                if let Some(gs) = imp.gap_state.borrow_mut().as_mut() {
                    gs.target = active_insert;
                }
                self.ensure_tick_callback();
                self.queue_draw();
            }
            DragMode::PendingSubject {
                subject_id,
                block_idx,
                label,
                start_x,
                start_y,
            } => {
                if offset_x.hypot(offset_y) < DRAG_THRESHOLD_PX {
                    return;
                }
                let block_count = imp.model.borrow().subject_blocks.len();
                if block_count < 2 || block_idx >= block_count {
                    *imp.drag_mode.borrow_mut() = DragMode::None;
                    return;
                }
                let cur_x = start_x + lox;
                let cur_y = start_y + loy;
                let content_y = self.drag_content_y(cur_y);
                let active_insert = {
                    let layout = imp.layout.borrow();
                    compute_subject_insert_index(&layout.subject_block_spans, block_idx, content_y)
                };
                *imp.drag_mode.borrow_mut() = DragMode::ActiveSubject {
                    subject_id,
                    block_idx,
                    label,
                    start_x,
                    start_y,
                    cur_x,
                    cur_y,
                    active_insert,
                };
                *imp.gap_state.borrow_mut() =
                    Some(ReorderGapState::new_subject(block_count, active_insert));
                imp.suppress_click.set(true);
                imp.hovered.set(HitTarget::None);
                imp.hovered_resize.set(None);
                self.set_cursor_from_name(Some("grabbing"));
                self.grab_focus();
                self.notify_scrolled();
                self.ensure_tick_callback();
                self.queue_draw();
            }
            DragMode::ActiveSubject {
                block_idx,
                start_x,
                start_y,
                ..
            } => {
                let cur_x = start_x + lox;
                let cur_y = start_y + loy;
                let content_y = self.drag_content_y(cur_y);
                let active_insert = {
                    let layout = imp.layout.borrow();
                    compute_subject_insert_index(&layout.subject_block_spans, block_idx, content_y)
                };
                if let DragMode::ActiveSubject {
                    cur_x: ref mut x,
                    cur_y: ref mut y,
                    active_insert: ref mut ins,
                    ..
                } = *imp.drag_mode.borrow_mut()
                {
                    *x = cur_x;
                    *y = cur_y;
                    *ins = active_insert;
                }
                if let Some(gs) = imp.gap_state.borrow_mut().as_mut() {
                    gs.target = active_insert;
                }
                self.ensure_tick_callback();
                self.queue_draw();
            }
        }
    }

    fn update_resize_drag(
        &self,
        handle: ResizeHandle,
        start_w: f64,
        start_scroll_x: f64,
        offset_x: f64,
    ) {
        let imp = self.imp();
        let mut overrides = imp.width_overrides.get();
        let mut target_scroll_x: Option<f64> = None;
        match handle {
            ResizeHandle::Subject => {
                overrides.subject_col_w = Some(
                    (start_w + offset_x)
                        .clamp(USER_MIN_FIXED_COL_W, USER_MAX_FIXED_COL_W)
                        .round(),
                );
            }
            ResizeHandle::Teacher => {
                overrides.teacher_col_w = Some(
                    (start_w + offset_x)
                        .clamp(USER_MIN_FIXED_COL_W, USER_MAX_FIXED_COL_W)
                        .round(),
                );
            }
            ResizeHandle::Time => {
                overrides.time_col_w = Some(
                    (start_w + offset_x)
                        .clamp(USER_MIN_FIXED_COL_W, USER_MAX_FIXED_COL_W)
                        .round(),
                );
            }
            ResizeHandle::Week { col } => {
                // Keep the dragged week divider tracking the pointer 1:1 even
                // though all week columns share one uniform width.
                let col_f = col as f64;
                let raw_delta = if start_scroll_x <= 0.5 {
                    offset_x / (col_f + 1.0)
                } else if start_scroll_x + col_f * offset_x >= 0.0 {
                    offset_x
                } else {
                    (offset_x - start_scroll_x) / (col_f + 1.0)
                };
                let new_w = (start_w + raw_delta)
                    .clamp(USER_MIN_WEEK_COL_W, USER_MAX_WEEK_COL_W)
                    .round();
                overrides.week_col_w = Some(new_w);
                if start_scroll_x > 0.5 {
                    let applied_delta = new_w - start_w;
                    target_scroll_x = Some((start_scroll_x + col_f * applied_delta).max(0.0));
                }
            }
        }

        if imp.width_overrides.get() != overrides {
            imp.width_overrides.set(overrides);
            if let Some(sx) = target_scroll_x {
                imp.scroll_x.set(sx);
            }
            self.recompute_layout();
        }
    }

    fn handle_drag_end(&self, commit_drop: bool) {
        let imp = self.imp();
        let prev = std::mem::replace(&mut *imp.drag_mode.borrow_mut(), DragMode::None);
        match prev {
            DragMode::None => {}
            DragMode::Resize { .. } => {
                imp.hovered_resize.set(None);
                self.set_cursor_from_name(None);
                self.queue_draw();
            }
            DragMode::PendingSlot { .. } | DragMode::PendingSubject { .. } => {
                // Did not cross drag threshold; click_released will open the popover.
            }
            DragMode::ActiveSlot {
                slot_id,
                local_idx,
                active_insert,
                ..
            } => {
                self.set_cursor_from_name(None);
                if commit_drop
                    && let Some(insert_idx) = active_insert
                    && let Some(new_pos) = insert_index_to_new_position(local_idx, insert_idx)
                {
                    self.reset_gap_animation();
                    self.clamp_scroll_to_resting();
                    self.queue_draw();
                    if let Some(cb) = imp.on_slot_reordered.borrow().as_ref() {
                        cb(slot_id, new_pos);
                    }
                } else {
                    self.start_closing_gap_animation();
                }
            }
            DragMode::ActiveSubject {
                subject_id,
                block_idx,
                active_insert,
                ..
            } => {
                self.set_cursor_from_name(None);
                if commit_drop
                    && let Some(insert_idx) = active_insert
                    && insert_idx != block_idx
                    && insert_idx != block_idx + 1
                {
                    self.reset_gap_animation();
                    self.clamp_scroll_to_resting();
                    self.queue_draw();
                    if let Some(cb) = imp.on_subject_reordered.borrow().as_ref() {
                        cb(subject_id, insert_idx);
                    }
                } else {
                    self.start_closing_gap_animation();
                }
            }
        }
    }

    fn handle_escape_key(&self) -> glib::Propagation {
        let imp = self.imp();
        let mode = imp.drag_mode.borrow().clone();
        match mode {
            DragMode::ActiveSlot { .. } | DragMode::ActiveSubject { .. } => {
                self.cancel_active_drag_animated();
                glib::Propagation::Stop
            }
            DragMode::PendingSlot { .. } | DragMode::PendingSubject { .. } => {
                *imp.drag_mode.borrow_mut() = DragMode::None;
                imp.suppress_click.set(true);
                self.notify_scrolled();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    }

    fn cancel_active_drag_animated(&self) {
        let imp = self.imp();
        *imp.drag_mode.borrow_mut() = DragMode::None;
        imp.suppress_click.set(true);
        self.set_cursor_from_name(None);
        self.start_closing_gap_animation();
    }

    fn cancel_drag_immediate(&self) {
        let imp = self.imp();
        *imp.drag_mode.borrow_mut() = DragMode::None;
        self.reset_gap_animation();
        self.set_cursor_from_name(None);
        self.clamp_scroll_to_resting();
    }

    fn start_closing_gap_animation(&self) {
        let imp = self.imp();
        let has_open_gaps = {
            let mut gs_opt = imp.gap_state.borrow_mut();
            if let Some(gs) = gs_opt.as_mut() {
                gs.target = None;
                if gs.is_all_zero() {
                    *gs_opt = None;
                    false
                } else {
                    true
                }
            } else {
                false
            }
        };
        if has_open_gaps {
            self.ensure_tick_callback();
        } else {
            self.stop_tick_callback();
            self.clamp_scroll_to_resting();
        }
        self.queue_draw();
    }

    fn reset_gap_animation(&self) {
        self.stop_tick_callback();
        *self.imp().gap_state.borrow_mut() = None;
    }

    fn clamp_scroll_to_resting(&self) {
        let imp = self.imp();
        let (vw, vh) = self.logical_viewport();
        let (clamped_x, clamped_y) =
            imp.layout
                .borrow()
                .clamp_scroll(imp.scroll_x.get(), imp.scroll_y.get(), vw, vh);
        if (clamped_x - imp.scroll_x.get()).abs() > 0.01
            || (clamped_y - imp.scroll_y.get()).abs() > 0.01
        {
            imp.scroll_x.set(clamped_x);
            imp.scroll_y.set(clamped_y);
            self.sync_adjustments();
        }
    }

    fn ensure_tick_callback(&self) {
        let imp = self.imp();
        if imp.tick_callback_id.borrow().is_some() {
            return;
        }
        imp.last_frame_time_us.set(None);
        let id = self.add_tick_callback(|widget, frame_clock| widget.on_frame_tick(frame_clock));
        *imp.tick_callback_id.borrow_mut() = Some(id);
    }

    fn stop_tick_callback(&self) {
        let imp = self.imp();
        if let Some(id) = imp.tick_callback_id.borrow_mut().take() {
            id.remove();
        }
        imp.last_frame_time_us.set(None);
    }

    fn recompute_active_drag_target(&self) {
        let imp = self.imp();
        let drag_snapshot = imp.drag_mode.borrow().clone();
        let new_target = match drag_snapshot {
            DragMode::ActiveSlot {
                block_idx,
                local_idx,
                slot_count,
                cur_y,
                ..
            } => {
                let content_y = self.drag_content_y(cur_y);
                let first_row = imp
                    .model
                    .borrow()
                    .subject_blocks
                    .get(block_idx)
                    .map(|b| b.first_row);
                let ins = first_row.and_then(|fr| {
                    let layout = imp.layout.borrow();
                    compute_slot_insert_index(
                        &layout.row_y,
                        &layout.row_heights,
                        fr,
                        slot_count,
                        local_idx,
                        content_y,
                    )
                });
                if let DragMode::ActiveSlot {
                    active_insert: ref mut slot_ins,
                    ..
                } = *imp.drag_mode.borrow_mut()
                {
                    *slot_ins = ins;
                }
                Some(ins)
            }
            DragMode::ActiveSubject {
                block_idx, cur_y, ..
            } => {
                let content_y = self.drag_content_y(cur_y);
                let ins = {
                    let layout = imp.layout.borrow();
                    compute_subject_insert_index(&layout.subject_block_spans, block_idx, content_y)
                };
                if let DragMode::ActiveSubject {
                    active_insert: ref mut subj_ins,
                    ..
                } = *imp.drag_mode.borrow_mut()
                {
                    *subj_ins = ins;
                }
                Some(ins)
            }
            _ => None,
        };
        if let Some(target) = new_target
            && let Some(gs) = imp.gap_state.borrow_mut().as_mut()
        {
            gs.target = target;
        }
    }

    fn on_frame_tick(&self, frame_clock: &gdk::FrameClock) -> glib::ControlFlow {
        let imp = self.imp();
        let now_us = frame_clock.frame_time();
        let dt = match imp.last_frame_time_us.replace(Some(now_us)) {
            Some(prev_us) if now_us > prev_us => {
                ((now_us - prev_us) as f64 / 1_000_000.0).clamp(0.0, 0.05)
            }
            _ => 1.0 / 60.0,
        };

        let mut needs_redraw = false;

        // 1. Vertical auto-scroll near top/bottom body edges during active drag
        let active_drag_info = match *imp.drag_mode.borrow() {
            DragMode::ActiveSlot {
                block_idx, cur_y, ..
            } => Some((cur_y, Some(block_idx))),
            DragMode::ActiveSubject { cur_y, .. } => Some((cur_y, None)),
            _ => None,
        };
        let is_active_drag = active_drag_info.is_some();

        if let Some((cur_y, slot_block_idx)) = active_drag_info {
            let (_, vh) = self.logical_viewport();
            let frozen = imp.frozen.get();
            let extra_h = self.current_extra_height();
            let (eff_top, global_max_sy, block_span) = {
                let layout = imp.layout.borrow();
                let eff_top = if layout.effective_freeze_top(vh, frozen) {
                    layout.frozen_top_h
                } else {
                    0.0
                };
                let global_max_sy = (layout.total_height + extra_h - vh).max(0.0);
                let block_span =
                    slot_block_idx.and_then(|b| layout.subject_block_spans.get(b).copied());
                (eff_top, global_max_sy, block_span)
            };
            let base_delta = edge_scroll_delta(cur_y, eff_top, vh);
            let delta = base_delta * (dt * 60.0);
            if delta.abs() > 0.001 {
                let old_sy = imp.scroll_y.get();
                let mut new_sy = old_sy + delta;
                if let Some((by, bh)) = block_span {
                    // Keep slot auto-scroll bounded to the slot's own subject block.
                    let block_min_sy = (by - eff_top).clamp(0.0, global_max_sy);
                    let block_max_sy = (by + bh + extra_h - vh).clamp(0.0, global_max_sy);
                    if delta < 0.0 {
                        new_sy = new_sy.max(block_min_sy.min(old_sy));
                    } else {
                        new_sy = new_sy.min(block_max_sy.max(old_sy));
                    }
                }
                new_sy = new_sy.clamp(0.0, global_max_sy);
                if (new_sy - old_sy).abs() > 0.01 {
                    imp.scroll_y.set(new_sy);
                    self.sync_adjustments();
                    self.recompute_active_drag_target();
                    needs_redraw = true;
                }
            }
        }

        // 2. Smooth exponential gap parting animation
        let mut finished_closing = false;
        if let Some(gs) = imp.gap_state.borrow_mut().as_mut() {
            if gs.step(dt) {
                needs_redraw = true;
            }
            if !is_active_drag && gs.is_all_zero() {
                finished_closing = true;
            }
        }
        if finished_closing {
            *imp.gap_state.borrow_mut() = None;
            self.clamp_scroll_to_resting();
            needs_redraw = true;
        } else if needs_redraw {
            // Keep scroll_y smoothly clamped as gaps shrink (e.g. closing animation or
            // returning to the no-op zone) so the table bottom stays glued with no jump.
            let (_, vh) = self.logical_viewport();
            let extra_h = self.current_extra_height();
            let max_sy = (imp.layout.borrow().total_height + extra_h - vh).max(0.0);
            let old_sy = imp.scroll_y.get();
            if old_sy > max_sy + 0.01 {
                imp.scroll_y.set(max_sy);
                if is_active_drag {
                    self.recompute_active_drag_target();
                }
            }
            self.sync_adjustments();
        }

        if needs_redraw {
            self.queue_draw();
        }

        let keep_running = is_active_drag || imp.gap_state.borrow().is_some();
        if keep_running {
            glib::ControlFlow::Continue
        } else {
            // Returning Break removes the callback automatically; only clear the stored id.
            let _ = imp.tick_callback_id.borrow_mut().take();
            imp.last_frame_time_us.set(None);
            glib::ControlFlow::Break
        }
    }

    fn handle_click_pressed(&self, gesture: &gtk::GestureClick, n_press: i32, x: f64, y: f64) {
        let imp = self.imp();
        let z = imp.zoom.get();
        let lx = x / z;
        let ly = y / z;
        let (vw, vh) = self.logical_viewport();
        let handle = imp.layout.borrow().hit_test_resize_handle(
            lx,
            ly,
            imp.scroll_x.get(),
            imp.scroll_y.get(),
            vw,
            vh,
            imp.frozen.get(),
        );
        if let Some(handle) = handle {
            imp.suppress_click.set(true);
            if n_press == 2 {
                *imp.drag_mode.borrow_mut() = DragMode::None;
                imp.hovered_resize.set(None);
                self.set_cursor_from_name(None);
                let mut overrides = imp.width_overrides.get();
                match handle {
                    ResizeHandle::Subject => overrides.subject_col_w = None,
                    ResizeHandle::Teacher => overrides.teacher_col_w = None,
                    ResizeHandle::Time => overrides.time_col_w = None,
                    ResizeHandle::Week { .. } => overrides.week_col_w = None,
                }
                imp.width_overrides.set(overrides);
                self.notify_scrolled();
                self.recompute_layout();
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        } else {
            imp.suppress_click.set(false);
        }
    }

    fn handle_click_released(&self, x: f64, y: f64) {
        let imp = self.imp();
        if imp.suppress_click.replace(false) {
            return;
        }
        if matches!(
            *imp.drag_mode.borrow(),
            DragMode::Resize { .. } | DragMode::ActiveSlot { .. } | DragMode::ActiveSubject { .. }
        ) {
            return;
        }
        self.handle_click(x, y);
    }

    fn handle_click(&self, x: f64, y: f64) {
        let imp = self.imp();
        let z = imp.zoom.get();
        let lx = x / z;
        let ly = y / z;
        let (vw, vh) = self.logical_viewport();
        let sx = imp.scroll_x.get();
        let sy = imp.scroll_y.get();
        let frozen = imp.frozen.get();

        let target = imp.layout.borrow().hit_test(lx, ly, sx, sy, vw, vh, frozen);
        match target {
            HitTarget::Cell { row, col } => {
                let no_group_list = {
                    let model = imp.model.borrow();
                    model.find_no_group_list_region_at(row, col).map(|idx| {
                        let r = &model.no_group_list_regions[idx];
                        (
                            r.subject_id,
                            r.period_id,
                            r.first_row,
                            r.row_count,
                            r.first_col,
                            r.col_count,
                        )
                    })
                };
                if let Some((subject_id, period_id, first_row, row_count, first_col, col_count)) =
                    no_group_list
                {
                    let rect = {
                        let layout = imp.layout.borrow();
                        let eff_left = if layout.effective_freeze_left(vw, frozen) {
                            layout.frozen_left_w
                        } else {
                            0.0
                        };
                        let eff_top = if layout.effective_freeze_top(vh, frozen) {
                            layout.frozen_top_h
                        } else {
                            0.0
                        };
                        let rx = layout.week_col_x[first_col];
                        let rw = col_count as f64 * layout.week_col_w;
                        let ry = layout.row_y[first_row];
                        let last_row = first_row + row_count - 1;
                        let rh = layout.row_y[last_row] + layout.row_height(last_row) - ry;

                        let vis_l = (rx - sx).max(eff_left);
                        let vis_r = (rx + rw - sx).min(vw);
                        let vis_t = (ry - sy).max(eff_top);
                        let vis_b = (ry + rh - sy).min(vh);
                        if vis_r > vis_l && vis_b > vis_t {
                            let pill_h = 24.0_f64.min((vis_b - vis_t).max(4.0));
                            let pill_w = 220.0_f64.min((vis_r - vis_l).max(4.0));
                            Some(Rect {
                                x: (vis_l + vis_r - pill_w) * 0.5,
                                y: (vis_t + vis_b - pill_h) * 0.5,
                                width: pill_w,
                                height: pill_h,
                            })
                        } else {
                            layout.cell_viewport_rect(row, col, sx, sy, vw, vh, frozen)
                        }
                    };
                    let Some(rect) = rect else {
                        return;
                    };
                    if let Some(cb) = imp.on_no_group_list_region_clicked.borrow().as_ref() {
                        cb(subject_id, period_id, rect_to_gdk(rect, z));
                    }
                    return;
                }

                let clicked = {
                    let model = imp.model.borrow();
                    model
                        .rows
                        .get(row)
                        .and_then(|r| r.as_slot())
                        .and_then(|r| r.cells.get(col))
                        .and_then(|c| c.is_clickable().then_some((c.slot_id, c.week_id)))
                };
                let Some((slot_id, week_id)) = clicked else {
                    return;
                };
                let Some(rect) = imp
                    .layout
                    .borrow()
                    .cell_viewport_rect(row, col, sx, sy, vw, vh, frozen)
                else {
                    return;
                };
                if let Some(cb) = imp.on_cell_clicked.borrow().as_ref() {
                    cb(slot_id, week_id, rect_to_gdk(rect, z));
                }
            }
            HitTarget::WeekHeader { col } => {
                let Some(week_id) = imp.model.borrow().weeks.get(col).map(|w| w.week_id) else {
                    return;
                };
                let Some(rect) = imp
                    .layout
                    .borrow()
                    .week_header_viewport_rect(col, sx, sy, vw, vh, frozen)
                else {
                    return;
                };
                if let Some(cb) = imp.on_week_header_clicked.borrow().as_ref() {
                    cb(week_id, rect_to_gdk(rect, z));
                }
            }
            HitTarget::PeriodHeader { period_idx } => {
                let Some(period_id) = imp
                    .model
                    .borrow()
                    .periods
                    .get(period_idx)
                    .map(|p| p.period_id)
                else {
                    return;
                };
                let Some(rect) = imp
                    .layout
                    .borrow()
                    .period_header_viewport_rect(period_idx, sx, sy, vw, vh, frozen)
                else {
                    return;
                };
                if let Some(cb) = imp.on_period_header_clicked.borrow().as_ref() {
                    cb(period_id, rect_to_gdk(rect, z));
                }
            }
            HitTarget::RowHeader { row } => {
                let Some(slot_id) = imp
                    .model
                    .borrow()
                    .rows
                    .get(row)
                    .and_then(|r| r.as_slot())
                    .map(|r| r.slot_id)
                else {
                    return;
                };
                let Some(rect) = imp
                    .layout
                    .borrow()
                    .row_header_viewport_rect(row, sx, sy, vw, vh, frozen)
                else {
                    return;
                };
                if let Some(cb) = imp.on_slot_cell_clicked.borrow().as_ref() {
                    cb(slot_id, rect_to_gdk(rect, z));
                }
            }
            HitTarget::SubjectBlockHeader { block_idx } => {
                let Some(subject_id) = imp
                    .model
                    .borrow()
                    .subject_blocks
                    .get(block_idx)
                    .map(|b| b.subject_id)
                else {
                    return;
                };
                let Some(rect) = imp
                    .layout
                    .borrow()
                    .subject_block_viewport_rect(block_idx, sx, sy, vw, vh, frozen)
                else {
                    return;
                };
                if let Some(cb) = imp.on_subject_block_clicked.borrow().as_ref() {
                    cb(subject_id, rect_to_gdk(rect, z));
                }
            }
            HitTarget::EmptySubjectRow { row } => {
                let Some((subject_id, block_idx)) = imp
                    .model
                    .borrow()
                    .rows
                    .get(row)
                    .and_then(|r| r.as_placeholder())
                    .map(|p| (p.subject_id, p.subject_block_index))
                else {
                    return;
                };
                let rect = {
                    let layout = imp.layout.borrow();
                    layout
                        .subject_block_viewport_rect(block_idx, sx, sy, vw, vh, frozen)
                        .or_else(|| {
                            let ry = *layout.row_y.get(row)?;
                            let rh = layout.row_height(row);
                            let min_y = if layout.effective_freeze_top(vh, frozen) {
                                layout.frozen_top_h
                            } else {
                                0.0
                            };
                            let top = (ry - sy).max(min_y);
                            let bottom = (ry + rh - sy).min(vh);
                            (bottom > top).then_some(Rect {
                                x: lx.clamp(0.0, (vw - 1.0).max(0.0)),
                                y: top,
                                width: 1.0,
                                height: bottom - top,
                            })
                        })
                };
                let Some(rect) = rect else {
                    return;
                };
                if let Some(cb) = imp.on_empty_subject_row_clicked.borrow().as_ref() {
                    cb(subject_id, rect_to_gdk(rect, z));
                }
            }
            HitTarget::CornerHeader {
                col: CornerColKind::Subject,
            } => {
                let Some(rect) = imp.layout.borrow().corner_header_viewport_rect(
                    CornerColKind::Subject,
                    sx,
                    sy,
                    vw,
                    vh,
                    frozen,
                ) else {
                    return;
                };
                if let Some(cb) = imp.on_subjects_corner_clicked.borrow().as_ref() {
                    cb(rect_to_gdk(rect, z));
                }
            }
            HitTarget::CornerHeader {
                col: CornerColKind::Teacher,
            } => {
                let Some(rect) = imp.layout.borrow().corner_header_viewport_rect(
                    CornerColKind::Teacher,
                    sx,
                    sy,
                    vw,
                    vh,
                    frozen,
                ) else {
                    return;
                };
                if let Some(cb) = imp.on_teachers_corner_clicked.borrow().as_ref() {
                    cb(rect_to_gdk(rect, z));
                }
            }
            HitTarget::CornerHeader { .. } | HitTarget::None => {}
        }
    }

    fn handle_scroll(
        &self,
        ctrl: &gtk::EventControllerScroll,
        dx: f64,
        dy: f64,
    ) -> glib::Propagation {
        let imp = self.imp();
        let state = ctrl.current_event_state();

        if state.contains(gdk::ModifierType::CONTROL_MASK) {
            let new_zoom = zoom_from_wheel(imp.zoom.get(), ctrl, dy);
            let (ax, ay) = imp
                .last_pointer
                .get()
                .unwrap_or_else(|| (imp.viewport_w.get() * 0.5, imp.viewport_h.get() * 0.5));
            self.set_zoom_at(new_zoom, ax, ay, true);
            return glib::Propagation::Stop;
        }

        let z = imp.zoom.get();
        let (vw, vh) = self.logical_viewport();
        let old_x = imp.scroll_x.get();
        let old_y = imp.scroll_y.get();

        let scale = match ctrl.unit() {
            gdk::ScrollUnit::Surface => 1.0 / z,
            _ => WHEEL_SCROLL_STEP_PX,
        };

        let shift_held = state.contains(gdk::ModifierType::SHIFT_MASK);

        let extra_h = self.current_extra_height();
        let is_active_reorder_drag = matches!(
            *imp.drag_mode.borrow(),
            DragMode::ActiveSlot { .. } | DragMode::ActiveSubject { .. }
        );

        let (new_x, new_y) = {
            let layout = imp.layout.borrow();
            let max_x = layout.max_scroll_x(vw);
            let max_y = (layout.total_height + extra_h - vh).max(0.0);
            let no_vertical_overflow = max_y <= 0.5;
            let (eff_dx, eff_dy) = if (shift_held || no_vertical_overflow) && dx.abs() < 1e-6 {
                (dy * scale, 0.0)
            } else {
                (dx * scale, dy * scale)
            };
            (
                (old_x + eff_dx).clamp(0.0, max_x),
                (old_y + eff_dy).clamp(0.0, max_y),
            )
        };

        if (new_x - old_x).abs() > 0.01 || (new_y - old_y).abs() > 0.01 {
            imp.scroll_x.set(new_x);
            imp.scroll_y.set(new_y);
            self.sync_adjustments();
            if is_active_reorder_drag {
                self.recompute_active_drag_target();
            } else {
                self.notify_scrolled();
            }
            self.queue_draw();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    }

    fn handle_query_tooltip(&self, x: f64, y: f64, tooltip: &gtk::Tooltip) -> bool {
        let imp = self.imp();
        if !matches!(*imp.drag_mode.borrow(), DragMode::None) {
            return false;
        }

        let z = imp.zoom.get();
        let lx = x / z;
        let ly = y / z;
        let sx = imp.scroll_x.get();
        let sy = imp.scroll_y.get();
        let (vw, vh) = self.logical_viewport();
        let frozen = imp.frozen.get();

        if imp
            .layout
            .borrow()
            .hit_test_resize_handle(lx, ly, sx, sy, vw, vh, frozen)
            .is_some()
        {
            tooltip.set_text(Some(
                "Glisser pour redimensionner · Double-cliquer pour réinitialiser",
            ));
            return true;
        }

        let target = imp.layout.borrow().hit_test(lx, ly, sx, sy, vw, vh, frozen);
        let model = imp.model.borrow();
        let text: Option<String> = match target {
            HitTarget::Cell { row, col } => {
                if let Some(region_idx) = model.find_no_group_list_region_at(row, col) {
                    Some(model.no_group_list_regions[region_idx].tooltip())
                } else {
                    model
                        .rows
                        .get(row)
                        .and_then(|r| r.as_slot())
                        .and_then(|r| r.cells.get(col))
                        .zip(model.weeks.get(col))
                        .map(|(cell, week)| cell.tooltip(week))
                }
            }
            HitTarget::WeekHeader { col } => model.weeks.get(col).map(|w| w.header_tooltip()),
            HitTarget::PeriodHeader { period_idx } => {
                model.periods.get(period_idx).map(|p| p.header_tooltip())
            }
            HitTarget::RowHeader { row } => {
                model.rows.get(row).and_then(|r| r.as_slot()).map(|r| {
                    let mut tip = r.row_header_tooltip();
                    let can_reorder = model
                        .subject_blocks
                        .get(r.subject_block_index)
                        .is_some_and(|b| b.row_count >= 2);
                    if can_reorder {
                        tip.push_str(" · Glisser pour réordonner");
                    }
                    tip
                })
            }
            HitTarget::SubjectBlockHeader { block_idx } => {
                model.subject_blocks.get(block_idx).map(|b| {
                    let mut tip = b.header_tooltip();
                    if model.subject_blocks.len() >= 2 {
                        tip.push_str(" · Glisser pour réordonner");
                    }
                    tip
                })
            }
            HitTarget::EmptySubjectRow { row } => model
                .rows
                .get(row)
                .and_then(|r| r.as_placeholder())
                .map(|p| p.tooltip()),
            HitTarget::CornerHeader {
                col: CornerColKind::Subject,
            } => Some(model.subject_corner_tooltip()),
            HitTarget::CornerHeader {
                col: CornerColKind::Teacher,
            } => Some(model.teacher_corner_tooltip()),
            HitTarget::CornerHeader { .. } | HitTarget::None => None,
        };

        if let Some(t) = text {
            tooltip.set_text(Some(&t));
            true
        } else {
            false
        }
    }

    // === Snapshot Rendering ===

    fn draw_snapshot(&self, snapshot: &gtk::Snapshot) {
        let imp = self.imp();
        let phys_vw = imp.viewport_w.get();
        let phys_vh = imp.viewport_h.get();
        if phys_vw <= 0.0 || phys_vh <= 0.0 {
            return;
        }
        let z = imp.zoom.get();
        let vw = phys_vw / z;
        let vh = phys_vh / z;

        let model = imp.model.borrow();
        let layout = imp.layout.borrow();

        let scroll_x = imp.scroll_x.get();
        let scroll_y = imp.scroll_y.get();
        let frozen = imp.frozen.get();
        let freeze_left = layout.effective_freeze_left(vw, frozen);
        let freeze_top = layout.effective_freeze_top(vh, frozen);

        let eff_left = if freeze_left {
            layout.frozen_left_w
        } else {
            0.0
        };
        let eff_top = if freeze_top { layout.frozen_top_h } else { 0.0 };

        let drag_mode = imp.drag_mode.borrow().clone();
        let gap_state_opt = imp.gap_state.borrow().clone();
        let gap_state = gap_state_opt.as_ref();

        let (dimmed_slot_row, dimmed_subject_block, active_pill) = match &drag_mode {
            DragMode::ActiveSlot {
                row,
                label,
                cur_x,
                cur_y,
                ..
            } => (Some(*row), None, Some((label.as_str(), *cur_x, *cur_y))),
            DragMode::ActiveSubject {
                block_idx,
                label,
                cur_x,
                cur_y,
                ..
            } => (
                None,
                Some(*block_idx),
                Some((label.as_str(), *cur_x, *cur_y)),
            ),
            _ => (None, None, None),
        };
        let is_active_reorder = active_pill.is_some();

        let hovered = if is_active_reorder {
            HitTarget::None
        } else {
            imp.hovered.get()
        };
        let open_target = if is_active_reorder {
            None
        } else {
            imp.open_target.get()
        };

        let open_cell = match open_target {
            Some(OpenCoords::Cell { row, col }) => Some((row, col)),
            _ => None,
        };
        let open_no_group_list_region = match open_target {
            Some(OpenCoords::NoGroupListRegion { region_idx }) => Some(region_idx),
            _ => None,
        };
        let hovered_no_group_list_region = match hovered {
            HitTarget::Cell { row, col } => model.find_no_group_list_region_at(row, col),
            _ => None,
        };
        let open_row = match open_target {
            Some(OpenCoords::Cell { row, .. } | OpenCoords::SlotCell { row }) => Some(row),
            _ => None,
        };
        let open_col = match open_target {
            Some(OpenCoords::Cell { col, .. } | OpenCoords::WeekHeader { col }) => Some(col),
            _ => None,
        };

        let hovered_row = match hovered {
            HitTarget::Cell { row, .. }
            | HitTarget::RowHeader { row }
            | HitTarget::EmptySubjectRow { row } => Some(row),
            _ => None,
        };
        let hovered_col = match hovered {
            HitTarget::Cell { col, .. } | HitTarget::WeekHeader { col } => Some(col),
            _ => None,
        };
        let active_row = hovered_row.or(open_row);
        let active_col = hovered_col.or(open_col);

        // Base canvas background
        let pal = &model.palette;
        snapshot.append_color(
            &pal.background.to_rgba(1.0),
            &graphene::Rect::new(0.0, 0.0, phys_vw as f32, phys_vh as f32),
        );

        crate::editor::canvas_zoom::draw_scaled(snapshot, z, |snapshot| {
            let fonts = Fonts::from_base(self.base_font());
            let vis_cols = layout.visible_col_range(scroll_x, vw, freeze_left);
            let extra_h = gap_state.map_or(0.0, ReorderGapState::total_extra_height);
            let vis_rows = if extra_h > 0.0 {
                layout.visible_row_range((scroll_y - extra_h).max(0.0), vh + extra_h, freeze_top)
            } else {
                layout.visible_row_range(scroll_y, vh, freeze_top)
            };

            // 1. Body pane (cells)
            let body_clip = graphene::Rect::new(
                eff_left as f32,
                eff_top as f32,
                (vw - eff_left).max(0.0) as f32,
                (vh - eff_top).max(0.0) as f32,
            );
            snapshot.push_clip(&body_clip);
            snapshot.save();
            snapshot.translate(&graphene::Point::new(-scroll_x as f32, -scroll_y as f32));
            self.draw_body(
                snapshot,
                &model,
                &layout,
                &fonts,
                &vis_rows,
                &vis_cols,
                hovered,
                open_cell,
                hovered_no_group_list_region,
                open_no_group_list_region,
                active_row,
                scroll_x,
                scroll_y,
                eff_left,
                eff_top,
                vw,
                vh,
                freeze_left,
                gap_state,
                dimmed_slot_row,
                dimmed_subject_block,
            );
            // When not frozen, left columns and top headers scroll with the body
            if !freeze_left {
                self.draw_left_columns(
                    snapshot,
                    &model,
                    &layout,
                    &fonts,
                    &vis_rows,
                    hovered,
                    open_target,
                    active_row,
                    scroll_y,
                    eff_top,
                    vh,
                    gap_state,
                    dimmed_slot_row,
                    dimmed_subject_block,
                );
            }
            if !freeze_top {
                self.draw_top_headers(
                    snapshot,
                    &model,
                    &layout,
                    &fonts,
                    &vis_cols,
                    hovered,
                    open_target,
                    active_col,
                );
            }
            if !freeze_left && !freeze_top {
                self.draw_corner_header(snapshot, &model, &layout, &fonts, hovered, open_target);
            }
            snapshot.restore();
            snapshot.pop();

            // 2. Frozen left columns (Matière / Colleur / Horaire)
            if freeze_left {
                let left_clip = graphene::Rect::new(
                    0.0,
                    eff_top as f32,
                    eff_left as f32,
                    (vh - eff_top).max(0.0) as f32,
                );
                snapshot.push_clip(&left_clip);
                snapshot.save();
                snapshot.translate(&graphene::Point::new(0.0, -scroll_y as f32));
                self.draw_left_columns(
                    snapshot,
                    &model,
                    &layout,
                    &fonts,
                    &vis_rows,
                    hovered,
                    open_target,
                    active_row,
                    scroll_y,
                    eff_top,
                    vh,
                    gap_state,
                    dimmed_slot_row,
                    dimmed_subject_block,
                );
                snapshot.restore();
                snapshot.pop();
            }

            // 3. Frozen top headers (Periods / Dates / S# / Annotations)
            if freeze_top {
                let top_clip = graphene::Rect::new(
                    eff_left as f32,
                    0.0,
                    (vw - eff_left).max(0.0) as f32,
                    eff_top as f32,
                );
                snapshot.push_clip(&top_clip);
                snapshot.save();
                snapshot.translate(&graphene::Point::new(-scroll_x as f32, 0.0));
                self.draw_top_headers(
                    snapshot,
                    &model,
                    &layout,
                    &fonts,
                    &vis_cols,
                    hovered,
                    open_target,
                    active_col,
                );
                snapshot.restore();
                snapshot.pop();
            }

            // 4. Corner header (when at least one axis is frozen)
            if freeze_left || freeze_top {
                let corner_x = if freeze_left { 0.0 } else { -scroll_x };
                let corner_y = if freeze_top { 0.0 } else { -scroll_y };
                let corner_clip = graphene::Rect::new(
                    0.0,
                    0.0,
                    if freeze_left { eff_left } else { vw } as f32,
                    if freeze_top { eff_top } else { vh } as f32,
                );
                snapshot.push_clip(&corner_clip);
                snapshot.save();
                snapshot.translate(&graphene::Point::new(corner_x as f32, corner_y as f32));
                self.draw_corner_header(snapshot, &model, &layout, &fonts, hovered, open_target);
                snapshot.restore();
                snapshot.pop();
            }

            // 5. Subtle drop shadows along active freeze lines when scrolled
            if freeze_left && scroll_x > 0.5 {
                draw_vertical_shadow(
                    snapshot,
                    eff_left,
                    0.0,
                    FREEZE_SHADOW_SIZE,
                    vh.min(layout.total_height + extra_h),
                );
            }
            if freeze_top && scroll_y > 0.5 {
                draw_horizontal_shadow(
                    snapshot,
                    0.0,
                    eff_top,
                    vw.min(layout.total_width),
                    FREEZE_SHADOW_SIZE,
                );
            }

            // 6. Visual indicator for hovered / active column resize handle
            let active_handle = match &drag_mode {
                DragMode::Resize { handle, .. } => Some(*handle),
                _ => None,
            };
            if !is_active_reorder && let Some(handle) = active_handle.or(imp.hovered_resize.get()) {
                self.draw_resize_indicator(
                    snapshot,
                    &layout,
                    pal.accent,
                    handle,
                    active_handle.is_some(),
                    scroll_x,
                    scroll_y,
                    vw,
                    vh,
                    freeze_left,
                    freeze_top,
                    eff_left,
                );
            }

            // 7. Floating drag pill on top of everything
            if let Some((label, cur_x, cur_y)) = active_pill {
                self.draw_drag_pill(snapshot, &fonts, &pal.accent, label, cur_x, cur_y);
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_resize_indicator(
        &self,
        snapshot: &gtk::Snapshot,
        layout: &GridLayout,
        accent: Rgb,
        handle: ResizeHandle,
        is_active: bool,
        scroll_x: f64,
        scroll_y: f64,
        vw: f64,
        vh: f64,
        freeze_left: bool,
        freeze_top: bool,
        eff_left: f64,
    ) {
        let color = accent.to_rgba(if is_active { 0.9 } else { 0.55 });
        let visible_table_bot = if freeze_top {
            (layout.total_height - scroll_y).clamp(layout.frozen_top_h.min(vh), vh)
        } else {
            (layout.total_height - scroll_y).clamp(0.0, vh)
        };

        match handle {
            ResizeHandle::Subject | ResizeHandle::Teacher | ResizeHandle::Time => {
                let div_x = match handle {
                    ResizeHandle::Subject => layout.subject_col_w,
                    ResizeHandle::Teacher => layout.subject_col_w + layout.teacher_col_w,
                    ResizeHandle::Time => layout.frozen_left_w,
                    ResizeHandle::Week { .. } => unreachable!(),
                };
                let wx = if freeze_left { div_x } else { div_x - scroll_x };
                if wx < 0.0 || wx > vw {
                    return;
                }
                let y_top = if freeze_top {
                    0.0
                } else {
                    (-scroll_y).max(0.0)
                };
                if visible_table_bot > y_top {
                    snapshot.append_color(
                        &color,
                        &graphene::Rect::new(
                            (wx - 1.0) as f32,
                            y_top as f32,
                            2.0,
                            (visible_table_bot - y_top) as f32,
                        ),
                    );
                }
            }
            ResizeHandle::Week { col } => {
                let Some(&cx) = layout.week_col_x.get(col) else {
                    return;
                };
                let wx = cx + layout.week_col_w - scroll_x;
                if wx < eff_left || wx > vw {
                    return;
                }
                let week_header_top = layout.period_row_y + layout.period_row_h;
                let y_top = if freeze_top {
                    week_header_top
                } else {
                    (week_header_top - scroll_y).clamp(0.0, vh)
                };
                let y_bot = if is_active {
                    visible_table_bot
                } else if freeze_top {
                    layout.frozen_top_h.min(vh)
                } else {
                    (layout.frozen_top_h - scroll_y).clamp(0.0, vh)
                };
                if y_bot > y_top {
                    snapshot.append_color(
                        &color,
                        &graphene::Rect::new(
                            (wx - 1.0) as f32,
                            y_top as f32,
                            2.0,
                            (y_bot - y_top) as f32,
                        ),
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_body(
        &self,
        snapshot: &gtk::Snapshot,
        model: &GridModel,
        layout: &GridLayout,
        fonts: &Fonts,
        vis_rows: &std::ops::Range<usize>,
        vis_cols: &std::ops::Range<usize>,
        hovered: HitTarget,
        open_cell: Option<(usize, usize)>,
        hovered_no_group_list_region: Option<usize>,
        open_no_group_list_region: Option<usize>,
        active_row: Option<usize>,
        scroll_x: f64,
        scroll_y: f64,
        eff_left: f64,
        eff_top: f64,
        vw: f64,
        vh: f64,
        freeze_left: bool,
        gap_state: Option<&ReorderGapState>,
        dimmed_slot_row: Option<usize>,
        dimmed_subject_block: Option<usize>,
    ) {
        if vis_rows.is_empty() || vis_cols.is_empty() {
            return;
        }
        let pal = &model.palette;
        let first_x = layout.week_col_x[vis_cols.start];
        let last_x = layout.week_col_x[vis_cols.end - 1] + layout.week_col_w;
        let (top_y, bottom_y) = visible_shifted_y_bounds(model, layout, gap_state, vis_rows);
        let visible_body_top = scroll_y + eff_top;
        let visible_body_bottom = scroll_y + vh;

        // Inter-subject gaps (tinted columns continue across gaps, like XLSX)
        for (gap_idx, &(base_gap_y, gap_h)) in layout.subject_gap_spans.iter().enumerate() {
            let gap_y = base_gap_y + gap_state.map_or(0.0, |gs| gs.subject_gap_y_offset(gap_idx));
            if gap_y + gap_h <= visible_body_top || gap_y >= visible_body_bottom {
                continue;
            }
            snapshot.append_color(
                &pal.subject_gap_bg.to_rgba(1.0),
                &graphene::Rect::new(
                    first_x as f32,
                    gap_y as f32,
                    (last_x - first_x) as f32,
                    gap_h as f32,
                ),
            );
            for col in vis_cols.clone() {
                if let Some(tint) = model.weeks[col].column_tint {
                    let cx = layout.week_col_x[col];
                    snapshot.append_color(
                        &tint.to_rgba(1.0),
                        &graphene::Rect::new(
                            cx as f32,
                            gap_y as f32,
                            layout.week_col_w as f32,
                            gap_h as f32,
                        ),
                    );
                }
            }
        }

        // Cells & empty-subject placeholder rows
        for row_idx in vis_rows.clone() {
            let ry = shifted_row_y(model, layout, gap_state, row_idx);
            let ch = layout.row_height(row_idx);
            let is_dimmed = is_row_dimmed(model, row_idx, dimmed_slot_row, dimmed_subject_block);
            let text_alpha = if is_dimmed { 0.42 } else { 1.0 };

            match &model.rows[row_idx] {
                GridRow::EmptySubjectPlaceholder(placeholder) => {
                    let body_left = layout.frozen_left_w;
                    let body_w = (layout.total_width - body_left).max(0.0);
                    let row_rect =
                        graphene::Rect::new(body_left as f32, ry as f32, body_w as f32, ch as f32);
                    snapshot.append_color(&placeholder.row_bg.to_rgba(1.0), &row_rect);

                    if hovered == (HitTarget::EmptySubjectRow { row: row_idx }) {
                        snapshot.append_color(&pal.accent.to_rgba(0.09), &row_rect);
                    }
                    if is_dimmed {
                        snapshot.append_color(&pal.subject_gap_bg.to_rgba(0.45), &row_rect);
                    }

                    let vis_left = if freeze_left {
                        (layout.frozen_left_w + scroll_x).max(layout.frozen_left_w)
                    } else {
                        layout.frozen_left_w
                    };
                    let text_x = vis_left + CELL_H_PADDING;
                    let text_w = (layout.total_width - text_x - CELL_H_PADDING).max(1.0);
                    self.draw_text_alpha(
                        snapshot,
                        placeholder.body_hint(),
                        &fonts.italic_small,
                        placeholder.row_bg.muted_text(),
                        text_alpha,
                        text_x,
                        ry,
                        text_w,
                        ch,
                        pango::Alignment::Left,
                    );
                }
                GridRow::Slot(row) => {
                    let is_active_row = active_row == Some(row_idx);

                    for col_idx in vis_cols.clone() {
                        let cell = &row.cells[col_idx];
                        let cx = layout.week_col_x[col_idx];
                        let cw = layout.week_col_w;
                        let rect = graphene::Rect::new(cx as f32, ry as f32, cw as f32, ch as f32);

                        let bg = cell.effective_bg();
                        snapshot.append_color(&bg.to_rgba(1.0), &rect);

                        // Pattern-unavailable diagonal hatching
                        if matches!(cell.state, CellState::PatternUnavailable) {
                            draw_diagonal_hatching(snapshot, cx, ry, cw, ch, bg);
                        }

                        // Subtle whole-row highlight on hover / open popover
                        if is_active_row && !matches!(cell.state, CellState::NoInterrogationWeek) {
                            snapshot.append_color(&pal.accent.to_rgba(0.09), &rect);
                        }

                        let is_hovered_cell = hovered
                            == HitTarget::Cell {
                                row: row_idx,
                                col: col_idx,
                            };
                        let is_open_cell = open_cell == Some((row_idx, col_idx));

                        if is_hovered_cell && cell.is_clickable() {
                            snapshot.append_color(&pal.accent.to_rgba(0.14), &rect);
                        } else if is_open_cell {
                            snapshot.append_color(&pal.accent.to_rgba(0.12), &rect);
                        }

                        // Corner marker for incompatibility violations / future diagnostics
                        if let Some(hl) = &cell.highlight
                            && let Some(marker) = hl.corner_marker
                        {
                            draw_corner_triangle(snapshot, cx, ry, cw, marker);
                        }

                        // Dimming overlay on background when this slot/subject is lifted
                        if is_dimmed {
                            snapshot.append_color(&pal.subject_gap_bg.to_rgba(0.45), &rect);
                        }

                        // Cell text
                        let text = cell.text();
                        if !text.is_empty() {
                            let fg = match cell.state {
                                CellState::NoGroupList { .. } => bg.muted_text(),
                                _ => bg.contrasting_text(),
                            };
                            match row.orientation {
                                TextOrientation::Horizontal => {
                                    self.draw_text_alpha(
                                        snapshot,
                                        text,
                                        &fonts.regular,
                                        fg,
                                        text_alpha,
                                        cx + WEEK_CELL_H_PADDING,
                                        ry,
                                        (cw - WEEK_CELL_H_PADDING * 2.0).max(1.0),
                                        ch,
                                        pango::Alignment::Center,
                                    );
                                }
                                TextOrientation::Vertical => {
                                    self.draw_vertical_text_alpha(
                                        snapshot,
                                        text,
                                        &fonts.regular,
                                        fg,
                                        text_alpha,
                                        cx,
                                        ry,
                                        cw,
                                        ch,
                                    );
                                }
                            }
                        }

                        // Focused / hovered cell ring
                        if is_open_cell {
                            draw_cell_outline(snapshot, cx, ry, cw, ch, pal.accent, 2.0);
                        } else if is_hovered_cell && cell.is_clickable() {
                            draw_cell_outline(snapshot, cx, ry, cw, ch, pal.accent, 1.5);
                        }
                    }
                }
            }
        }

        // Grid lines for the visible body area via a single Cairo pass
        let cr = snapshot.append_cairo(&graphene::Rect::new(
            (first_x - PERIOD_SEP_WIDTH) as f32,
            (top_y - 1.0) as f32,
            (last_x - first_x + PERIOD_SEP_WIDTH + 2.0) as f32,
            (bottom_y - top_y + 2.0) as f32,
        ));
        cr.set_line_width(1.0);

        let placeholder_left_x =
            if vis_cols.start > 0 && model.weeks[vis_cols.start].is_period_start {
                (first_x - PERIOD_SEP_WIDTH).max(layout.frozen_left_w)
            } else {
                first_x
            };

        // Horizontal row borders
        for row_idx in vis_rows.clone() {
            let row = &model.rows[row_idx];
            let ry = shifted_row_y(model, layout, gap_state, row_idx);
            let rh = layout.row_height(row_idx);
            let line_start_x = if row.is_placeholder() {
                placeholder_left_x
            } else {
                first_x
            };
            let gap_above = gap_state.is_some_and(|gs| gs.has_open_slot_gap_above(row_idx));
            let gap_below_last =
                gap_state.is_some_and(|gs| gs.has_open_slot_gap_below_last(row_idx));

            if row.is_subject_first() {
                if gap_above {
                    let b_idx = row.subject_block_index();
                    let (base_by, base_bh) = layout.subject_block_spans[b_idx];
                    let (by, _) = gap_state
                        .map(|gs| gs.subject_block_span_adjusted(b_idx, base_by, base_bh))
                        .unwrap_or((base_by, base_bh));
                    let (r, g, b) = pal.border_strong.to_cairo();
                    cr.set_source_rgb(r, g, b);
                    cr.move_to(line_start_x, by + 0.5);
                    cr.line_to(last_x, by + 0.5);
                    let _ = cr.stroke();

                    let (r, g, b) = pal.border_light.to_cairo();
                    cr.set_source_rgb(r, g, b);
                    cr.move_to(line_start_x, ry + 0.5);
                    cr.line_to(last_x, ry + 0.5);
                    let _ = cr.stroke();
                } else {
                    let (r, g, b) = pal.border_strong.to_cairo();
                    cr.set_source_rgb(r, g, b);
                    cr.move_to(line_start_x, ry + 0.5);
                    cr.line_to(last_x, ry + 0.5);
                    let _ = cr.stroke();
                }
            } else if gap_above {
                let (r, g, b) = pal.border_light.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(line_start_x, ry + 0.5);
                cr.line_to(last_x, ry + 0.5);
                let _ = cr.stroke();
            }

            if row.is_subject_last() && gap_below_last {
                let (r, g, b) = pal.border_light.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(line_start_x, ry + rh - 0.5);
                cr.line_to(last_x, ry + rh - 0.5);
                let _ = cr.stroke();

                let b_idx = row.subject_block_index();
                let (base_by, base_bh) = layout.subject_block_spans[b_idx];
                let (by, bh) = gap_state
                    .map(|gs| gs.subject_block_span_adjusted(b_idx, base_by, base_bh))
                    .unwrap_or((base_by, base_bh));
                let (r, g, b) = pal.border_strong.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(line_start_x, by + bh - 0.5);
                cr.line_to(last_x, by + bh - 0.5);
                let _ = cr.stroke();
            } else {
                let bot_color = if row.is_subject_last() {
                    pal.border_strong
                } else {
                    pal.border_light
                };
                let (r, g, b) = bot_color.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(line_start_x, ry + rh - 0.5);
                cr.line_to(last_x, ry + rh - 0.5);
                let _ = cr.stroke();
            }
        }

        // Vertical week borders & double period separators (skip placeholder rows for inner dividers)
        let non_placeholder_spans =
            non_placeholder_y_spans(model, layout, gap_state, vis_rows, top_y, bottom_y);

        for col_idx in vis_cols.clone() {
            let week = &model.weeks[col_idx];
            let cx = layout.week_col_x[col_idx];

            if week.is_period_start {
                if col_idx > 0 {
                    // Double vertical separator between periods (skipped on placeholder rows)
                    let sep_left = cx - PERIOD_SEP_WIDTH;
                    for &(seg_top, seg_bot) in &non_placeholder_spans {
                        let (bg_r, bg_g, bg_b) = pal.background.to_cairo();
                        cr.set_source_rgb(bg_r, bg_g, bg_b);
                        cr.rectangle(sep_left, seg_top, PERIOD_SEP_WIDTH, seg_bot - seg_top);
                        let _ = cr.fill();

                        let (r, g, b) = pal.border_period.to_cairo();
                        cr.set_source_rgb(r, g, b);
                        cr.move_to(sep_left + 0.5, seg_top);
                        cr.line_to(sep_left + 0.5, seg_bot);
                        cr.move_to(cx - 0.5, seg_top);
                        cr.line_to(cx - 0.5, seg_bot);
                        let _ = cr.stroke();
                    }
                } else {
                    // Outer left border stays full height
                    let (r, g, b) = pal.border_strong.to_cairo();
                    cr.set_source_rgb(r, g, b);
                    cr.move_to(cx + 0.5, top_y);
                    cr.line_to(cx + 0.5, bottom_y);
                    let _ = cr.stroke();
                }
            } else {
                let (r, g, b) = pal.border_light.to_cairo();
                cr.set_source_rgb(r, g, b);
                for &(seg_top, seg_bot) in &non_placeholder_spans {
                    cr.move_to(cx + 0.5, seg_top);
                    cr.line_to(cx + 0.5, seg_bot);
                }
                let _ = cr.stroke();
            }

            if col_idx + 1 == model.weeks.len() {
                // Outer right border stays full height
                let (r, g, b) = pal.border_strong.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(cx + layout.week_col_w - 0.5, top_y);
                cr.line_to(cx + layout.week_col_w - 0.5, bottom_y);
                let _ = cr.stroke();
            }
        }

        // Clickable hint pills for (subject, period) blocks missing a group list
        let visible_body_left = scroll_x + eff_left;
        let visible_body_right = scroll_x + vw;
        for (region_idx, region) in model.no_group_list_regions.iter().enumerate() {
            let region_row_end = region.first_row + region.row_count;
            let region_col_end = region.first_col + region.col_count;
            if region_row_end <= vis_rows.start
                || region.first_row >= vis_rows.end
                || region_col_end <= vis_cols.start
                || region.first_col >= vis_cols.end
            {
                continue;
            }
            if dimmed_subject_block == Some(region.subject_block_index) {
                continue;
            }

            let rx = layout.week_col_x[region.first_col];
            let rw = region.col_count as f64 * layout.week_col_w;
            let ry = shifted_row_y(model, layout, gap_state, region.first_row);
            let last_row = region_row_end - 1;
            let rh = shifted_row_y(model, layout, gap_state, last_row)
                + layout.row_height(last_row)
                - ry;

            let is_hovered = hovered_no_group_list_region == Some(region_idx);
            let is_open = open_no_group_list_region == Some(region_idx);
            if is_hovered || is_open {
                let alpha = if is_open { 0.11 } else { 0.08 };
                snapshot.append_color(
                    &pal.accent.to_rgba(alpha),
                    &graphene::Rect::new(rx as f32, ry as f32, rw as f32, rh as f32),
                );
            }

            let vis_l = rx.max(visible_body_left);
            let vis_r = (rx + rw).min(visible_body_right);
            let vis_t = ry.max(visible_body_top);
            let vis_b = (ry + rh).min(visible_body_bottom);
            let avail_w = vis_r - vis_l;
            let avail_h = vis_b - vis_t;
            if avail_w < 28.0 || avail_h < 18.0 {
                continue;
            }

            let max_pill_w = (avail_w - 12.0).max(20.0);
            let pill_h_pad = 10.0;
            let full_layout = self.create_pango_layout(Some(region.hint_text()));
            full_layout.set_font_description(Some(&fonts.italic_small));
            let (full_tw, full_th) = full_layout.pixel_size();
            let (chosen_text, text_w, text_h) = if (full_tw as f64 + pill_h_pad * 2.0) <= max_pill_w
            {
                (region.hint_text(), full_tw as f64, full_th as f64)
            } else {
                let short_layout = self.create_pango_layout(Some(region.short_hint_text()));
                short_layout.set_font_description(Some(&fonts.italic_small));
                let (short_tw, short_th) = short_layout.pixel_size();
                (region.short_hint_text(), short_tw as f64, short_th as f64)
            };

            let pill_w = (text_w + pill_h_pad * 2.0).min(max_pill_w);
            let pill_h = (text_h + 6.0).min((avail_h - 4.0).max(16.0));
            let pill_x = vis_l + (avail_w - pill_w) * 0.5;
            let pill_y = vis_t + (avail_h - pill_h) * 0.5;

            let pill_rect =
                graphene::Rect::new(pill_x as f32, pill_y as f32, pill_w as f32, pill_h as f32);
            let rounded = gtk::gsk::RoundedRect::from_rect(pill_rect, 6.0);

            snapshot.push_rounded_clip(&rounded);
            snapshot.append_color(&pal.header_bg.to_rgba(0.94), &pill_rect);
            if is_hovered || is_open {
                snapshot.append_color(&pal.accent.to_rgba(0.10), &pill_rect);
            }
            snapshot.pop();

            let (border_color, border_w) = if is_open {
                (pal.accent.to_rgba(0.95), 1.5_f32)
            } else if is_hovered {
                (pal.accent.to_rgba(0.85), 1.25_f32)
            } else {
                (pal.border_strong.to_rgba(0.9), 1.0_f32)
            };
            snapshot.append_border(&rounded, &[border_w; 4], &[border_color; 4]);

            let fg = if is_hovered || is_open {
                pal.header_bg.contrasting_text()
            } else {
                pal.header_bg.muted_text()
            };
            self.draw_text_alpha(
                snapshot,
                chosen_text,
                &fonts.italic_small,
                fg,
                1.0,
                pill_x + 4.0,
                pill_y,
                (pill_w - 8.0).max(1.0),
                pill_h,
                pango::Alignment::Center,
            );
        }

        // Animated insertion bands across week columns
        if let Some(gs) = gap_state {
            let (band_x, band_w) = match gs.kind {
                GapKind::Slot { .. } => (
                    layout.frozen_left_w,
                    (layout.total_width - layout.frozen_left_w - 1.0).max(0.0),
                ),
                GapKind::Subject { .. } => (
                    layout.frozen_left_w,
                    (layout.total_width - layout.frozen_left_w).max(0.0),
                ),
            };
            draw_visible_insertion_bands(
                snapshot,
                layout,
                gs,
                pal.background,
                pal.accent,
                band_x,
                band_w,
                visible_body_top,
                visible_body_bottom,
                false,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_left_columns(
        &self,
        snapshot: &gtk::Snapshot,
        model: &GridModel,
        layout: &GridLayout,
        fonts: &Fonts,
        vis_rows: &std::ops::Range<usize>,
        hovered: HitTarget,
        open_target: Option<OpenCoords>,
        active_row: Option<usize>,
        scroll_y: f64,
        eff_top: f64,
        vh: f64,
        gap_state: Option<&ReorderGapState>,
        dimmed_slot_row: Option<usize>,
        dimmed_subject_block: Option<usize>,
    ) {
        if vis_rows.is_empty() {
            return;
        }
        let pal = &model.palette;
        let (top_y, bottom_y) = visible_shifted_y_bounds(model, layout, gap_state, vis_rows);
        let sx = 0.0;
        let tx = layout.subject_col_w;
        let hx = tx + layout.teacher_col_w;
        let visible_body_top = scroll_y + eff_top;
        let visible_body_bottom = scroll_y + vh;

        // Inter-subject gaps in left columns
        for (gap_idx, &(base_gap_y, gap_h)) in layout.subject_gap_spans.iter().enumerate() {
            let gap_y = base_gap_y + gap_state.map_or(0.0, |gs| gs.subject_gap_y_offset(gap_idx));
            if gap_y + gap_h <= visible_body_top || gap_y >= visible_body_bottom {
                continue;
            }
            snapshot.append_color(
                &pal.subject_gap_bg.to_rgba(1.0),
                &graphene::Rect::new(0.0, gap_y as f32, layout.frozen_left_w as f32, gap_h as f32),
            );
        }

        // Subject blocks (vertically merged!)
        let active_subject_block = active_row.map(|r| model.rows[r].subject_block_index());

        for (b_idx, block) in model.subject_blocks.iter().enumerate() {
            let (base_by, base_bh) = layout.subject_block_spans[b_idx];
            let (by, bh) = gap_state
                .map(|gs| gs.subject_block_span_adjusted(b_idx, base_by, base_bh))
                .unwrap_or((base_by, base_bh));
            if by + bh <= visible_body_top || by >= visible_body_bottom {
                continue;
            }
            let bg = pal.background;
            let block_rect =
                graphene::Rect::new(sx as f32, by as f32, layout.subject_col_w as f32, bh as f32);
            snapshot.append_color(&bg.to_rgba(1.0), &block_rect);

            let is_dimmed_block = dimmed_subject_block == Some(b_idx);
            let is_hovered_block = hovered == HitTarget::SubjectBlockHeader { block_idx: b_idx };
            let is_open_block = open_target == Some(OpenCoords::SubjectBlock { block_idx: b_idx });
            if is_hovered_block {
                snapshot.append_color(&pal.accent.to_rgba(0.10), &block_rect);
            } else if is_open_block {
                snapshot.append_color(&pal.accent.to_rgba(0.08), &block_rect);
            } else if active_subject_block == Some(b_idx) {
                snapshot.append_color(&pal.accent.to_rgba(0.07), &block_rect);
                snapshot.append_color(
                    &pal.accent.to_rgba(0.85),
                    &graphene::Rect::new(sx as f32, by as f32, 3.0, bh as f32),
                );
            }
            if is_dimmed_block {
                snapshot.append_color(&pal.subject_gap_bg.to_rgba(0.45), &block_rect);
            }

            // Center subject title inside the visible portion of the block so
            // tall subjects stay readable while scrolling vertically.
            let vis_top = by.max(visible_body_top);
            let vis_bot = (by + bh).min(visible_body_bottom);
            let (label_y, label_h) = if vis_bot - vis_top >= ROW_HEIGHT {
                (vis_top, vis_bot - vis_top)
            } else {
                (by, bh)
            };

            self.draw_text_alpha(
                snapshot,
                &block.subject_name,
                &fonts.bold,
                bg.contrasting_text(),
                if is_dimmed_block { 0.42 } else { 1.0 },
                sx + CELL_H_PADDING,
                label_y,
                (layout.subject_col_w - CELL_H_PADDING * 2.0).max(1.0),
                label_h,
                pango::Alignment::Left,
            );
        }

        // Teacher & Time cells per row (or merged placeholder cell)
        for row_idx in vis_rows.clone() {
            let ry = shifted_row_y(model, layout, gap_state, row_idx);
            let ch = layout.row_height(row_idx);
            let is_dimmed = is_row_dimmed(model, row_idx, dimmed_slot_row, dimmed_subject_block);
            let text_alpha = if is_dimmed { 0.42 } else { 1.0 };

            match &model.rows[row_idx] {
                GridRow::EmptySubjectPlaceholder(placeholder) => {
                    let merged_w = layout.teacher_col_w + layout.time_col_w;
                    let merged_rect =
                        graphene::Rect::new(tx as f32, ry as f32, merged_w as f32, ch as f32);
                    snapshot.append_color(&placeholder.row_bg.to_rgba(1.0), &merged_rect);

                    if hovered == (HitTarget::EmptySubjectRow { row: row_idx }) {
                        snapshot.append_color(&pal.accent.to_rgba(0.09), &merged_rect);
                    }
                    if is_dimmed {
                        snapshot.append_color(&pal.subject_gap_bg.to_rgba(0.45), &merged_rect);
                    }

                    self.draw_text_alpha(
                        snapshot,
                        "Aucun créneau",
                        &fonts.italic_small,
                        placeholder.row_bg.muted_text(),
                        text_alpha,
                        tx + CELL_H_PADDING,
                        ry,
                        (merged_w - CELL_H_PADDING * 2.0).max(1.0),
                        ch,
                        pango::Alignment::Left,
                    );
                }
                GridRow::Slot(row) => {
                    let bg = row.row_bg;
                    let combined_w = layout.teacher_col_w + layout.time_col_w;
                    let combined_rect =
                        graphene::Rect::new(tx as f32, ry as f32, combined_w as f32, ch as f32);
                    snapshot.append_color(&bg.to_rgba(1.0), &combined_rect);

                    if active_row == Some(row_idx) {
                        snapshot.append_color(&pal.accent.to_rgba(0.11), &combined_rect);
                    }

                    let is_hovered_row_header = hovered == HitTarget::RowHeader { row: row_idx };
                    let is_open_row_header =
                        open_target == Some(OpenCoords::SlotCell { row: row_idx });
                    if is_hovered_row_header {
                        snapshot.append_color(&pal.accent.to_rgba(0.08), &combined_rect);
                    } else if is_open_row_header {
                        snapshot.append_color(&pal.accent.to_rgba(0.06), &combined_rect);
                    }
                    if is_dimmed {
                        snapshot.append_color(&pal.subject_gap_bg.to_rgba(0.45), &combined_rect);
                    }

                    let fg = bg.contrasting_text();
                    self.draw_text_alpha(
                        snapshot,
                        &row.teacher_name,
                        &fonts.regular,
                        fg,
                        text_alpha,
                        tx + CELL_H_PADDING,
                        ry,
                        (layout.teacher_col_w - CELL_H_PADDING * 2.0).max(1.0),
                        ch,
                        pango::Alignment::Left,
                    );
                    self.draw_text_alpha(
                        snapshot,
                        &row.slot_time,
                        &fonts.regular,
                        bg.muted_text(),
                        text_alpha,
                        hx + CELL_H_PADDING,
                        ry,
                        (layout.time_col_w - CELL_H_PADDING * 2.0).max(1.0),
                        ch,
                        pango::Alignment::Left,
                    );
                }
            }
        }

        // Borders in left columns
        let cr = snapshot.append_cairo(&graphene::Rect::new(
            0.0,
            (top_y - 1.0) as f32,
            (layout.frozen_left_w + 1.0) as f32,
            (bottom_y - top_y + 2.0) as f32,
        ));
        cr.set_line_width(1.0);

        for row_idx in vis_rows.clone() {
            let row = &model.rows[row_idx];
            let ry = shifted_row_y(model, layout, gap_state, row_idx);
            let rh = layout.row_height(row_idx);
            let gap_above = gap_state.is_some_and(|gs| gs.has_open_slot_gap_above(row_idx));
            let gap_below_last =
                gap_state.is_some_and(|gs| gs.has_open_slot_gap_below_last(row_idx));

            if row.is_subject_first() {
                if gap_above {
                    let b_idx = row.subject_block_index();
                    let (base_by, base_bh) = layout.subject_block_spans[b_idx];
                    let (by, _) = gap_state
                        .map(|gs| gs.subject_block_span_adjusted(b_idx, base_by, base_bh))
                        .unwrap_or((base_by, base_bh));
                    let (r, g, b) = pal.border_strong.to_cairo();
                    cr.set_source_rgb(r, g, b);
                    cr.move_to(0.0, by + 0.5);
                    cr.line_to(layout.frozen_left_w, by + 0.5);
                    let _ = cr.stroke();

                    let (r, g, b) = pal.border_light.to_cairo();
                    cr.set_source_rgb(r, g, b);
                    cr.move_to(tx, ry + 0.5);
                    cr.line_to(layout.frozen_left_w, ry + 0.5);
                    let _ = cr.stroke();
                } else {
                    let (r, g, b) = pal.border_strong.to_cairo();
                    cr.set_source_rgb(r, g, b);
                    cr.move_to(0.0, ry + 0.5);
                    cr.line_to(layout.frozen_left_w, ry + 0.5);
                    let _ = cr.stroke();
                }
            } else if gap_above {
                let (r, g, b) = pal.border_light.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(tx, ry + 0.5);
                cr.line_to(layout.frozen_left_w, ry + 0.5);
                let _ = cr.stroke();
            }

            if row.is_subject_last() {
                if gap_below_last {
                    let (r, g, b) = pal.border_light.to_cairo();
                    cr.set_source_rgb(r, g, b);
                    cr.move_to(tx, ry + rh - 0.5);
                    cr.line_to(layout.frozen_left_w, ry + rh - 0.5);
                    let _ = cr.stroke();

                    let b_idx = row.subject_block_index();
                    let (base_by, base_bh) = layout.subject_block_spans[b_idx];
                    let (by, bh) = gap_state
                        .map(|gs| gs.subject_block_span_adjusted(b_idx, base_by, base_bh))
                        .unwrap_or((base_by, base_bh));
                    let (r, g, b) = pal.border_strong.to_cairo();
                    cr.set_source_rgb(r, g, b);
                    cr.move_to(0.0, by + bh - 0.5);
                    cr.line_to(layout.frozen_left_w, by + bh - 0.5);
                    let _ = cr.stroke();
                } else {
                    let (r, g, b) = pal.border_strong.to_cairo();
                    cr.set_source_rgb(r, g, b);
                    cr.move_to(0.0, ry + rh - 0.5);
                    cr.line_to(layout.frozen_left_w, ry + rh - 0.5);
                    let _ = cr.stroke();
                }
            } else {
                // Only draw inner horizontal separator across Teacher + Time (Subject is merged)
                let (r, g, b) = pal.border_light.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(tx, ry + rh - 0.5);
                cr.line_to(layout.frozen_left_w, ry + rh - 0.5);
                let _ = cr.stroke();
            }
        }

        // Vertical dividers between Subject / Teacher / Time / Body
        // The Teacher|Time divider is skipped through placeholder rows.
        let non_placeholder_spans =
            non_placeholder_y_spans(model, layout, gap_state, vis_rows, top_y, bottom_y);

        let (r, g, b) = pal.border_light.to_cairo();
        cr.set_source_rgb(r, g, b);
        cr.move_to(tx + 0.5, top_y);
        cr.line_to(tx + 0.5, bottom_y);
        for &(seg_top, seg_bot) in &non_placeholder_spans {
            cr.move_to(hx + 0.5, seg_top);
            cr.line_to(hx + 0.5, seg_bot);
        }
        let _ = cr.stroke();

        let (r, g, b) = pal.border_strong.to_cairo();
        cr.set_source_rgb(r, g, b);
        cr.move_to(layout.frozen_left_w - 0.5, top_y);
        cr.line_to(layout.frozen_left_w - 0.5, bottom_y);
        let _ = cr.stroke();

        // Animated insertion bands across left columns
        if let Some(gs) = gap_state {
            let (band_x, band_w) = match gs.kind {
                GapKind::Slot { .. } => (tx + 1.0, (layout.frozen_left_w - (tx + 1.0)).max(0.0)),
                GapKind::Subject { .. } => (0.0, layout.frozen_left_w),
            };
            draw_visible_insertion_bands(
                snapshot,
                layout,
                gs,
                pal.background,
                pal.accent,
                band_x,
                band_w,
                visible_body_top,
                visible_body_bottom,
                true,
            );
        }

        // Focused / hovered outlines on Subject blocks
        for b_idx in 0..model.subject_blocks.len() {
            let (base_by, base_bh) = layout.subject_block_spans[b_idx];
            let (by, bh) = gap_state
                .map(|gs| gs.subject_block_span_adjusted(b_idx, base_by, base_bh))
                .unwrap_or((base_by, base_bh));
            if by + bh <= visible_body_top || by >= visible_body_bottom {
                continue;
            }
            let is_open_block = open_target == Some(OpenCoords::SubjectBlock { block_idx: b_idx });
            let is_hovered_block = hovered == HitTarget::SubjectBlockHeader { block_idx: b_idx };
            if is_open_block || is_hovered_block {
                let width = if is_open_block { 2.0 } else { 1.5 };
                draw_cell_outline(
                    snapshot,
                    sx,
                    by,
                    layout.subject_col_w,
                    bh,
                    pal.accent,
                    width,
                );
            }
        }

        // Focused / hovered outline spanning Teacher + Time as one unified row header
        let combined_w = layout.teacher_col_w + layout.time_col_w;
        for row_idx in vis_rows.clone() {
            if model.rows[row_idx].is_placeholder() {
                continue;
            }
            let ry = shifted_row_y(model, layout, gap_state, row_idx);
            let ch = layout.row_height(row_idx);

            let is_open_row_header = open_target == Some(OpenCoords::SlotCell { row: row_idx });
            let is_hovered_row_header = hovered == HitTarget::RowHeader { row: row_idx };
            if is_open_row_header || is_hovered_row_header {
                let width = if is_open_row_header { 2.0 } else { 1.5 };
                draw_cell_outline(snapshot, tx, ry, combined_w, ch, pal.accent, width);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_top_headers(
        &self,
        snapshot: &gtk::Snapshot,
        model: &GridModel,
        layout: &GridLayout,
        fonts: &Fonts,
        vis_cols: &std::ops::Range<usize>,
        hovered: HitTarget,
        open_target: Option<OpenCoords>,
        active_col: Option<usize>,
    ) {
        if vis_cols.is_empty() {
            return;
        }
        let pal = &model.palette;
        let first_x = layout.week_col_x[vis_cols.start];
        let last_x = layout.week_col_x[vis_cols.end - 1] + layout.week_col_w;

        // 1. Period merged headers
        for (p_idx, period) in model.periods.iter().enumerate() {
            let (px, pw) = layout.period_spans[p_idx];
            if px + pw <= first_x || px >= last_x {
                continue;
            }
            let rect = graphene::Rect::new(
                px as f32,
                layout.period_row_y as f32,
                pw as f32,
                layout.period_row_h as f32,
            );
            snapshot.append_color(&pal.period_header_bg.to_rgba(1.0), &rect);
            let is_hovered_period = hovered == HitTarget::PeriodHeader { period_idx: p_idx };
            let is_open_period =
                open_target == Some(OpenCoords::PeriodHeader { period_idx: p_idx });
            if is_hovered_period {
                snapshot.append_color(&pal.accent.to_rgba(0.10), &rect);
            } else if is_open_period {
                snapshot.append_color(&pal.accent.to_rgba(0.08), &rect);
            }
            let avail_w = (pw - 12.0).max(1.0);
            let chosen = self.pick_fitting_label(
                &[
                    period.full_title.as_str(),
                    period.medium_title.as_str(),
                    period.short_title.as_str(),
                    period.compact_title.as_str(),
                ],
                &fonts.bold_small,
                avail_w,
            );
            self.draw_text(
                snapshot,
                chosen,
                &fonts.bold_small,
                pal.period_header_bg.contrasting_text(),
                px + 6.0,
                layout.period_row_y,
                avail_w,
                layout.period_row_h,
                pango::Alignment::Center,
            );
        }

        // 2. Per-week header cells (Dates, Week numbers, Annotations)
        let wh_top = layout.period_row_y + layout.period_row_h;
        let wh_h = layout.frozen_top_h - wh_top;
        for col_idx in vis_cols.clone() {
            let week = &model.weeks[col_idx];
            let cx = layout.week_col_x[col_idx];
            let cw = layout.week_col_w;
            let bg = week.header_bg;
            let is_active_col = active_col == Some(col_idx);
            let is_hovered_week = hovered == HitTarget::WeekHeader { col: col_idx };
            let is_open_week = open_target == Some(OpenCoords::WeekHeader { col: col_idx });
            let week_veil_alpha = if is_hovered_week {
                Some(0.08)
            } else if is_open_week {
                Some(0.06)
            } else {
                None
            };

            // Date row
            if let Some(date_y) = layout.date_row_y {
                let rect = graphene::Rect::new(
                    cx as f32,
                    date_y as f32,
                    cw as f32,
                    layout.date_row_h as f32,
                );
                snapshot.append_color(&bg.to_rgba(1.0), &rect);
                if is_active_col {
                    snapshot.append_color(&pal.accent.to_rgba(0.10), &rect);
                }
                if let Some(alpha) = week_veil_alpha {
                    snapshot.append_color(&pal.accent.to_rgba(alpha), &rect);
                }
                if let Some(date_label) = &week.date_label {
                    let fg = if week.column_tint.is_some() {
                        bg.contrasting_text()
                    } else {
                        bg.muted_text()
                    };
                    self.draw_text(
                        snapshot,
                        date_label,
                        &fonts.small,
                        fg,
                        cx + 3.0,
                        date_y,
                        (cw - 6.0).max(1.0),
                        layout.date_row_h,
                        pango::Alignment::Center,
                    );
                }
            }

            // Week number row (S1, S2, ...)
            let num_rect = graphene::Rect::new(
                cx as f32,
                layout.week_num_row_y as f32,
                cw as f32,
                layout.week_num_row_h as f32,
            );
            snapshot.append_color(&bg.to_rgba(1.0), &num_rect);
            if is_active_col {
                snapshot.append_color(&pal.accent.to_rgba(0.14), &num_rect);
            }
            if let Some(alpha) = week_veil_alpha {
                snapshot.append_color(&pal.accent.to_rgba(alpha), &num_rect);
            }
            self.draw_text(
                snapshot,
                &week.number_label,
                &fonts.bold,
                bg.contrasting_text(),
                cx + 3.0,
                layout.week_num_row_y,
                (cw - 6.0).max(1.0),
                layout.week_num_row_h,
                pango::Alignment::Center,
            );

            // Annotation row
            if let Some(ann_y) = layout.annotation_row_y {
                let rect = graphene::Rect::new(
                    cx as f32,
                    ann_y as f32,
                    cw as f32,
                    layout.annotation_row_h as f32,
                );
                snapshot.append_color(&bg.to_rgba(1.0), &rect);
                if is_active_col {
                    snapshot.append_color(&pal.accent.to_rgba(0.10), &rect);
                }
                if let Some(alpha) = week_veil_alpha {
                    snapshot.append_color(&pal.accent.to_rgba(alpha), &rect);
                }
                if let Some(ann) = &week.annotation {
                    self.draw_text(
                        snapshot,
                        ann,
                        &fonts.italic_small,
                        bg.contrasting_text(),
                        cx + 4.0,
                        ann_y,
                        (cw - 8.0).max(1.0),
                        layout.annotation_row_h,
                        pango::Alignment::Center,
                    );
                }
            }

            // Active column bottom accent bar
            if is_active_col {
                snapshot.append_color(
                    &pal.accent.to_rgba(0.9),
                    &graphene::Rect::new(
                        cx as f32,
                        (layout.frozen_top_h - 2.0) as f32,
                        cw as f32,
                        2.0,
                    ),
                );
            }
        }

        // Header borders & double period separators
        let cr = snapshot.append_cairo(&graphene::Rect::new(
            (first_x - PERIOD_SEP_WIDTH) as f32,
            0.0,
            (last_x - first_x + PERIOD_SEP_WIDTH + 2.0) as f32,
            (layout.frozen_top_h + 1.0) as f32,
        ));
        cr.set_line_width(1.0);

        // Horizontal lines between header rows
        let (r, g, b) = pal.border_light.to_cairo();
        cr.set_source_rgb(r, g, b);
        let period_bot = layout.period_row_y + layout.period_row_h;
        cr.move_to(first_x, period_bot - 0.5);
        cr.line_to(last_x, period_bot - 0.5);
        if let Some(date_y) = layout.date_row_y {
            let y = date_y + layout.date_row_h - 0.5;
            cr.move_to(first_x, y);
            cr.line_to(last_x, y);
        }
        if let Some(ann_y) = layout.annotation_row_y {
            cr.move_to(first_x, ann_y - 0.5);
            cr.line_to(last_x, ann_y - 0.5);
        }
        let _ = cr.stroke();

        // Strong bottom line of top header
        let (r, g, b) = pal.border_strong.to_cairo();
        cr.set_source_rgb(r, g, b);
        cr.move_to(first_x, layout.frozen_top_h - 0.5);
        cr.line_to(last_x, layout.frozen_top_h - 0.5);
        let _ = cr.stroke();

        // Vertical lines in top header
        for col_idx in vis_cols.clone() {
            let week = &model.weeks[col_idx];
            let cx = layout.week_col_x[col_idx];

            if week.is_period_start {
                if col_idx > 0 {
                    // Double vertical period separator spanning all header rows
                    let sep_left = cx - PERIOD_SEP_WIDTH;
                    let (bg_r, bg_g, bg_b) = pal.background.to_cairo();
                    cr.set_source_rgb(bg_r, bg_g, bg_b);
                    cr.rectangle(sep_left, 0.0, PERIOD_SEP_WIDTH, layout.frozen_top_h);
                    let _ = cr.fill();

                    let (r, g, b) = pal.border_period.to_cairo();
                    cr.set_source_rgb(r, g, b);
                    cr.move_to(sep_left + 0.5, 0.0);
                    cr.line_to(sep_left + 0.5, layout.frozen_top_h);
                    cr.move_to(cx - 0.5, 0.0);
                    cr.line_to(cx - 0.5, layout.frozen_top_h);
                    let _ = cr.stroke();
                } else {
                    let (r, g, b) = pal.border_strong.to_cairo();
                    cr.set_source_rgb(r, g, b);
                    cr.move_to(cx + 0.5, 0.0);
                    cr.line_to(cx + 0.5, layout.frozen_top_h);
                    let _ = cr.stroke();
                }
            } else {
                // Inner week divider starts below the merged period banner
                let (r, g, b) = pal.border_light.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(cx + 0.5, period_bot);
                cr.line_to(cx + 0.5, layout.frozen_top_h);
                let _ = cr.stroke();
            }

            if col_idx + 1 == model.weeks.len() {
                let (r, g, b) = pal.border_strong.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(cx + layout.week_col_w - 0.5, 0.0);
                cr.line_to(cx + layout.week_col_w - 0.5, layout.frozen_top_h);
                let _ = cr.stroke();
            }
        }

        // Focused / hovered period header outline
        if layout.period_row_h > 0.0 {
            for (p_idx, &(px, pw)) in layout.period_spans.iter().enumerate() {
                if px + pw <= first_x || px >= last_x {
                    continue;
                }
                let is_open_period =
                    open_target == Some(OpenCoords::PeriodHeader { period_idx: p_idx });
                let is_hovered_period = hovered == HitTarget::PeriodHeader { period_idx: p_idx };
                if is_open_period || is_hovered_period {
                    let width = if is_open_period { 2.0 } else { 1.5 };
                    draw_cell_outline(
                        snapshot,
                        px,
                        layout.period_row_y,
                        pw,
                        layout.period_row_h,
                        pal.accent,
                        width,
                    );
                }
            }
        }

        // Focused / hovered week header outline across date + number + annotation rows
        if wh_h > 0.0 {
            for col_idx in vis_cols.clone() {
                let is_open_week = open_target == Some(OpenCoords::WeekHeader { col: col_idx });
                let is_hovered_week = hovered == HitTarget::WeekHeader { col: col_idx };
                if is_open_week || is_hovered_week {
                    let cx = layout.week_col_x[col_idx];
                    let cw = layout.week_col_w;
                    let width = if is_open_week { 2.0 } else { 1.5 };
                    draw_cell_outline(snapshot, cx, wh_top, cw, wh_h, pal.accent, width);
                }
            }
        }
    }

    fn draw_corner_header(
        &self,
        snapshot: &gtk::Snapshot,
        model: &GridModel,
        layout: &GridLayout,
        fonts: &Fonts,
        hovered: HitTarget,
        open_target: Option<OpenCoords>,
    ) {
        let pal = &model.palette;
        let bg = pal.header_bg;

        snapshot.append_color(
            &bg.to_rgba(1.0),
            &graphene::Rect::new(
                0.0,
                0.0,
                layout.frozen_left_w as f32,
                layout.frozen_top_h as f32,
            ),
        );

        let tx = layout.subject_col_w;
        let hx = tx + layout.teacher_col_w;

        let is_hovered_subject_corner = hovered
            == HitTarget::CornerHeader {
                col: CornerColKind::Subject,
            };
        let is_open_subject_corner = open_target == Some(OpenCoords::SubjectsCorner);
        if is_hovered_subject_corner {
            snapshot.append_color(
                &pal.accent.to_rgba(0.10),
                &graphene::Rect::new(
                    0.0,
                    0.0,
                    layout.subject_col_w as f32,
                    layout.frozen_top_h as f32,
                ),
            );
        } else if is_open_subject_corner {
            snapshot.append_color(
                &pal.accent.to_rgba(0.08),
                &graphene::Rect::new(
                    0.0,
                    0.0,
                    layout.subject_col_w as f32,
                    layout.frozen_top_h as f32,
                ),
            );
        }

        let is_hovered_teacher_corner = hovered
            == HitTarget::CornerHeader {
                col: CornerColKind::Teacher,
            };
        let is_open_teacher_corner = open_target == Some(OpenCoords::TeachersCorner);
        if is_hovered_teacher_corner {
            snapshot.append_color(
                &pal.accent.to_rgba(0.10),
                &graphene::Rect::new(
                    tx as f32,
                    0.0,
                    layout.teacher_col_w as f32,
                    layout.frozen_top_h as f32,
                ),
            );
        } else if is_open_teacher_corner {
            snapshot.append_color(
                &pal.accent.to_rgba(0.08),
                &graphene::Rect::new(
                    tx as f32,
                    0.0,
                    layout.teacher_col_w as f32,
                    layout.frozen_top_h as f32,
                ),
            );
        }

        let no_interrogation_label = model.no_interrogation_subjects_label();
        let unassigned_label = model.unassigned_teachers_label();
        self.draw_corner_col_label(
            snapshot,
            layout,
            fonts,
            bg,
            0.0,
            layout.subject_col_w,
            "Matière",
            no_interrogation_label.as_deref(),
        );
        self.draw_corner_col_label(
            snapshot,
            layout,
            fonts,
            bg,
            tx,
            layout.teacher_col_w,
            "Colleur",
            unassigned_label.as_deref(),
        );
        self.draw_corner_col_label(
            snapshot,
            layout,
            fonts,
            bg,
            hx,
            layout.time_col_w,
            "Horaire",
            None,
        );

        let cr = snapshot.append_cairo(&graphene::Rect::new(
            0.0,
            0.0,
            (layout.frozen_left_w + 1.0) as f32,
            (layout.frozen_top_h + 1.0) as f32,
        ));
        cr.set_line_width(1.0);

        let (r, g, b) = pal.border_light.to_cairo();
        cr.set_source_rgb(r, g, b);
        cr.move_to(tx + 0.5, 0.0);
        cr.line_to(tx + 0.5, layout.frozen_top_h);
        cr.move_to(hx + 0.5, 0.0);
        cr.line_to(hx + 0.5, layout.frozen_top_h);
        let _ = cr.stroke();

        let (r, g, b) = pal.border_strong.to_cairo();
        cr.set_source_rgb(r, g, b);
        cr.move_to(0.0, layout.frozen_top_h - 0.5);
        cr.line_to(layout.frozen_left_w, layout.frozen_top_h - 0.5);
        cr.move_to(layout.frozen_left_w - 0.5, 0.0);
        cr.line_to(layout.frozen_left_w - 0.5, layout.frozen_top_h);
        let _ = cr.stroke();

        if is_open_subject_corner || is_hovered_subject_corner {
            let width = if is_open_subject_corner { 2.0 } else { 1.5 };
            draw_cell_outline(
                snapshot,
                0.0,
                0.0,
                layout.subject_col_w,
                layout.frozen_top_h,
                pal.accent,
                width,
            );
        }

        if is_open_teacher_corner || is_hovered_teacher_corner {
            let width = if is_open_teacher_corner { 2.0 } else { 1.5 };
            draw_cell_outline(
                snapshot,
                tx,
                0.0,
                layout.teacher_col_w,
                layout.frozen_top_h,
                pal.accent,
                width,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_corner_col_label(
        &self,
        snapshot: &gtk::Snapshot,
        layout: &GridLayout,
        fonts: &Fonts,
        bg: Rgb,
        x: f64,
        width: f64,
        title: &str,
        subtitle: Option<&str>,
    ) {
        let text_x = x + CELL_H_PADDING;
        let text_w = (width - CELL_H_PADDING * 2.0).max(1.0);
        let fg = bg.contrasting_text();

        let Some(sub) = subtitle else {
            self.draw_text(
                snapshot,
                title,
                &fonts.bold,
                fg,
                text_x,
                layout.week_num_row_y,
                text_w,
                layout.week_num_row_h,
                pango::Alignment::Left,
            );
            return;
        };

        let title_h = {
            let l = self.create_pango_layout(Some(title));
            l.set_font_description(Some(&fonts.bold));
            l.pixel_size().1 as f64
        };
        let sub_h = {
            let l = self.create_pango_layout(Some(sub));
            l.set_font_description(Some(&fonts.small));
            l.pixel_size().1 as f64
        };

        if let Some(ann_y) = layout.annotation_row_y
            && layout.week_num_row_h >= title_h
            && layout.annotation_row_h >= sub_h
        {
            self.draw_text(
                snapshot,
                title,
                &fonts.bold,
                fg,
                text_x,
                layout.week_num_row_y,
                text_w,
                layout.week_num_row_h,
                pango::Alignment::Left,
            );
            self.draw_text(
                snapshot,
                sub,
                &fonts.small,
                bg.muted_text(),
                text_x,
                ann_y,
                text_w,
                layout.annotation_row_h,
                pango::Alignment::Left,
            );
            return;
        }

        let gap = 2.0;
        let block_h = title_h + gap + sub_h;
        let bottom_pad = 6.0;
        let min_top = ((layout.frozen_top_h - block_h) / 2.0).max(2.0);
        let ideal_top = (layout.frozen_top_h - bottom_pad - block_h).max(min_top);
        let title_y = ideal_top.min((layout.frozen_top_h - block_h).max(0.0));
        let sub_y = title_y + title_h + gap;

        self.draw_text(
            snapshot,
            title,
            &fonts.bold,
            fg,
            text_x,
            title_y,
            text_w,
            title_h,
            pango::Alignment::Left,
        );
        self.draw_text(
            snapshot,
            sub,
            &fonts.small,
            bg.muted_text(),
            text_x,
            sub_y,
            text_w,
            sub_h,
            pango::Alignment::Left,
        );
    }

    fn pick_fitting_label<'a>(
        &self,
        candidates: &[&'a str],
        font: &pango::FontDescription,
        max_w: f64,
    ) -> &'a str {
        for &candidate in candidates {
            let layout = self.create_pango_layout(Some(candidate));
            layout.set_font_description(Some(font));
            if (layout.pixel_size().0 as f64) <= max_w {
                return candidate;
            }
        }
        candidates.last().copied().unwrap_or("")
    }

    fn measure_text_width(&self, text: &str, font: &pango::FontDescription) -> f64 {
        if text.is_empty() {
            return 0.0;
        }
        let layout = self.create_pango_layout(Some(text));
        layout.set_font_description(Some(font));
        layout.pixel_size().0 as f64
    }

    fn draw_drag_pill(
        &self,
        snapshot: &gtk::Snapshot,
        fonts: &Fonts,
        accent: &Rgb,
        label: &str,
        cur_x: f64,
        cur_y: f64,
    ) {
        let text_w = self.measure_text_width(label, &fonts.bold);
        let pill_w = (text_w + 24.0).clamp(80.0, 280.0);
        let pill_h = 30.0;
        let (vw, vh) = self.logical_viewport();
        let px = (cur_x - pill_w / 2.0).clamp(4.0, (vw - pill_w - 4.0).max(4.0));
        let py = (cur_y - pill_h / 2.0).clamp(4.0, (vh - pill_h - 4.0).max(4.0));
        let pill = Rect {
            x: px,
            y: py,
            width: pill_w,
            height: pill_h,
        };

        // Soft drop shadow
        let shadow = Rect {
            x: px + 2.0,
            y: py + 3.0,
            width: pill_w,
            height: pill_h,
        };
        let shadow_rr = gsk_rounded_rect(shadow, 6.0);
        snapshot.push_rounded_clip(&shadow_rr);
        snapshot.append_color(&gdk::RGBA::new(0.0, 0.0, 0.0, 0.22), &to_graphene(shadow));
        snapshot.pop();

        // Pill fill
        let rr = gsk_rounded_rect(pill, 6.0);
        snapshot.push_rounded_clip(&rr);
        snapshot.append_color(&accent.to_rgba(0.95), &to_graphene(pill));
        snapshot.pop();

        self.draw_text(
            snapshot,
            label,
            &fonts.bold,
            accent.contrasting_text(),
            px + 10.0,
            py,
            pill_w - 20.0,
            pill_h,
            pango::Alignment::Center,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        &self,
        snapshot: &gtk::Snapshot,
        text: &str,
        font: &pango::FontDescription,
        color: Rgb,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        alignment: pango::Alignment,
    ) {
        self.draw_text_alpha(
            snapshot, text, font, color, 1.0, x, y, width, height, alignment,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text_alpha(
        &self,
        snapshot: &gtk::Snapshot,
        text: &str,
        font: &pango::FontDescription,
        color: Rgb,
        alpha: f32,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        alignment: pango::Alignment,
    ) {
        let pango_layout = self.create_pango_layout(Some(text));
        pango_layout.set_font_description(Some(font));
        pango_layout.set_single_paragraph_mode(true);
        pango_layout.set_ellipsize(pango::EllipsizeMode::End);
        pango_layout.set_alignment(alignment);
        pango_layout.set_width((width * pango::SCALE as f64).round() as i32);

        let (_tw, th) = pango_layout.pixel_size();
        let text_y = y + (height - th as f64) / 2.0;

        snapshot.save();
        snapshot.translate(&graphene::Point::new(x as f32, text_y as f32));
        snapshot.append_layout(&pango_layout, &color.to_rgba(alpha));
        snapshot.restore();
    }

    /// Draw text rotated 90 degrees counter-clockwise (reading bottom-to-top)
    /// centered inside the cell `(cx, ry, cw, ch)` and clipped to its bounds.
    #[allow(clippy::too_many_arguments)]
    fn draw_vertical_text_alpha(
        &self,
        snapshot: &gtk::Snapshot,
        text: &str,
        font: &pango::FontDescription,
        color: Rgb,
        alpha: f32,
        cx: f64,
        ry: f64,
        cw: f64,
        ch: f64,
    ) {
        let avail_len = (ch - WEEK_CELL_V_PADDING * 2.0).max(1.0);
        let pango_layout = self.create_pango_layout(Some(text));
        pango_layout.set_font_description(Some(font));
        pango_layout.set_single_paragraph_mode(true);
        pango_layout.set_ellipsize(pango::EllipsizeMode::End);
        pango_layout.set_alignment(pango::Alignment::Center);
        pango_layout.set_width((avail_len * pango::SCALE as f64).round() as i32);

        let (_tw, th) = pango_layout.pixel_size();
        let cell_rect = graphene::Rect::new(cx as f32, ry as f32, cw as f32, ch as f32);
        let tx = cx + (cw - th as f64) / 2.0;
        let ty = ry + ch - WEEK_CELL_V_PADDING;

        snapshot.push_clip(&cell_rect);
        snapshot.save();
        snapshot.translate(&graphene::Point::new(tx as f32, ty as f32));
        snapshot.rotate(-90.0);
        snapshot.append_layout(&pango_layout, &color.to_rgba(alpha));
        snapshot.restore();
        snapshot.pop();
    }
}

/// Computes the insertion boundary `0..=slot_count` for a slot drag inside a
/// subject block using the unshifted resting layout, returning `None` when the
/// drop would be a no-op (`src_local` or `src_local + 1`).
fn compute_slot_insert_index(
    row_y: &[f64],
    row_heights: &[f64],
    first_row: usize,
    slot_count: usize,
    src_local: usize,
    content_y: f64,
) -> Option<usize> {
    if slot_count < 2
        || first_row + slot_count > row_y.len()
        || first_row + slot_count > row_heights.len()
    {
        return None;
    }
    let raw = (0..slot_count)
        .filter(|&k| {
            let r = first_row + k;
            let mid = row_y[r] + row_heights[r] * 0.5;
            content_y >= mid
        })
        .count();
    if raw == src_local || raw == src_local + 1 {
        None
    } else {
        Some(raw)
    }
}

/// Computes the insertion boundary `0..=subject_block_spans.len()` for a
/// subject drag using the unshifted resting layout, returning `None` when the
/// drop would be a no-op (`src_block` or `src_block + 1`).
fn compute_subject_insert_index(
    subject_block_spans: &[(f64, f64)],
    src_block: usize,
    content_y: f64,
) -> Option<usize> {
    if subject_block_spans.len() < 2 || src_block >= subject_block_spans.len() {
        return None;
    }
    let raw = subject_block_spans
        .iter()
        .filter(|&&(top, h)| content_y >= top + h * 0.5)
        .count();
    if raw == src_block || raw == src_block + 1 {
        None
    } else {
        Some(raw)
    }
}

/// Converts a boundary insertion index `0..=len` for item at `src_idx` into the
/// final 0-based index after moving, or `None` if it is a no-op.
fn insert_index_to_new_position(src_idx: usize, insert_idx: usize) -> Option<usize> {
    if insert_idx == src_idx || insert_idx == src_idx + 1 {
        None
    } else if insert_idx < src_idx {
        Some(insert_idx)
    } else {
        Some(insert_idx - 1)
    }
}

fn edge_scroll_delta(cur_y: f64, top: f64, bottom: f64) -> f64 {
    let margin = AUTO_SCROLL_MARGIN_PX.min(((bottom - top) * 0.25).max(0.0));
    if margin <= 0.0 {
        return 0.0;
    }
    if cur_y < top + margin {
        let factor = ((top + margin - cur_y) / margin).clamp(0.0, 1.0);
        -AUTO_SCROLL_MAX_SPEED_PX * factor
    } else if cur_y > bottom - margin {
        let factor = ((cur_y - (bottom - margin)) / margin).clamp(0.0, 1.0);
        AUTO_SCROLL_MAX_SPEED_PX * factor
    } else {
        0.0
    }
}

fn shifted_row_y(
    model: &GridModel,
    layout: &GridLayout,
    gap_state: Option<&ReorderGapState>,
    row_idx: usize,
) -> f64 {
    let base = layout.row_y[row_idx];
    match gap_state {
        Some(gs) => base + gs.row_y_offset(row_idx, model.rows[row_idx].subject_block_index()),
        None => base,
    }
}

fn is_row_dimmed(
    model: &GridModel,
    row_idx: usize,
    dimmed_slot_row: Option<usize>,
    dimmed_subject_block: Option<usize>,
) -> bool {
    dimmed_slot_row == Some(row_idx)
        || dimmed_subject_block == Some(model.rows[row_idx].subject_block_index())
}

fn visible_shifted_y_bounds(
    model: &GridModel,
    layout: &GridLayout,
    gap_state: Option<&ReorderGapState>,
    vis_rows: &std::ops::Range<usize>,
) -> (f64, f64) {
    let first_r = vis_rows.start;
    let last_r = vis_rows.end - 1;
    let top_y = {
        let b_idx = model.rows[first_r].subject_block_index();
        let block = &model.subject_blocks[b_idx];
        if first_r == block.first_row {
            let (base_by, base_bh) = layout.subject_block_spans[b_idx];
            gap_state
                .map(|gs| gs.subject_block_span_adjusted(b_idx, base_by, base_bh).0)
                .unwrap_or(base_by)
        } else {
            shifted_row_y(model, layout, gap_state, first_r)
        }
    };
    let bottom_y = {
        let b_idx = model.rows[last_r].subject_block_index();
        let block = &model.subject_blocks[b_idx];
        if last_r + 1 == block.first_row + block.row_count {
            let (base_by, base_bh) = layout.subject_block_spans[b_idx];
            let (by, bh) = gap_state
                .map(|gs| gs.subject_block_span_adjusted(b_idx, base_by, base_bh))
                .unwrap_or((base_by, base_bh));
            by + bh
        } else {
            shifted_row_y(model, layout, gap_state, last_r) + layout.row_height(last_r)
        }
    };
    (top_y, bottom_y)
}

#[allow(clippy::too_many_arguments)]
fn draw_visible_insertion_bands(
    snapshot: &gtk::Snapshot,
    layout: &GridLayout,
    gap_state: &ReorderGapState,
    bg: Rgb,
    accent: Rgb,
    x: f64,
    w: f64,
    vis_top: f64,
    vis_bot: f64,
    draw_left_dot: bool,
) {
    if w <= 0.5 {
        return;
    }
    let last_idx = gap_state.gaps.len().saturating_sub(1);
    let is_slot = matches!(gap_state.kind, GapKind::Slot { .. });

    for i in 0..gap_state.gaps.len() {
        let Some((raw_y, raw_h)) = gap_state.insertion_band_span(layout, i) else {
            continue;
        };
        if raw_y + raw_h <= vis_top || raw_y >= vis_bot {
            continue;
        }
        // Keep the enclosing subject block's strong top/bottom border crisp on slot drags.
        let top_inset = if is_slot && i == 0 { 1.0 } else { 0.0 };
        let bot_inset = if is_slot && i == last_idx { 1.0 } else { 0.0 };
        let y = raw_y + top_inset;
        let h = (raw_h - top_inset - bot_inset).max(0.0);
        if h <= 0.5 {
            continue;
        }
        draw_insertion_band_segment(
            snapshot,
            bg,
            accent,
            x,
            y,
            w,
            h,
            gap_state.gaps[i],
            draw_left_dot,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_insertion_band_segment(
    snapshot: &gtk::Snapshot,
    bg: Rgb,
    accent: Rgb,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    opening: f64,
    draw_left_dot: bool,
) {
    if w <= 0.5 || h <= 0.5 || opening <= GAP_DRAW_THRESHOLD {
        return;
    }
    let op_f32 = opening as f32;
    let band_rect = graphene::Rect::new(x as f32, y as f32, w as f32, h as f32);
    snapshot.append_color(&bg.to_rgba(1.0), &band_rect);
    snapshot.append_color(&accent.to_rgba(0.10 * op_f32), &band_rect);

    let mid_y = y + h * 0.5;
    let dot_r = 3.5 * opening.clamp(0.35, 1.0);
    let bar_left = if draw_left_dot {
        (x + dot_r + 3.0).min(x + w)
    } else {
        x
    };
    let bar_w = (x + w - bar_left).max(0.0);
    if bar_w > 0.0 {
        snapshot.append_color(
            &accent.to_rgba(0.85 * op_f32),
            &graphene::Rect::new(bar_left as f32, (mid_y - 1.0) as f32, bar_w as f32, 2.0),
        );
    }
    if draw_left_dot && w >= dot_r * 2.0 + 2.0 {
        let cx = x + dot_r + 2.0;
        let cr = snapshot.append_cairo(&graphene::Rect::new(
            (cx - dot_r - 1.0) as f32,
            (mid_y - dot_r - 1.0) as f32,
            (dot_r * 2.0 + 2.0) as f32,
            (dot_r * 2.0 + 2.0) as f32,
        ));
        let (r, g, b) = accent.to_cairo();
        cr.set_source_rgba(r, g, b, 0.90 * opening);
        cr.arc(cx, mid_y, dot_r, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    }
}

fn to_graphene(rect: Rect) -> graphene::Rect {
    graphene::Rect::new(
        rect.x as f32,
        rect.y as f32,
        rect.width.max(0.0) as f32,
        rect.height.max(0.0) as f32,
    )
}

fn gsk_rounded_rect(rect: Rect, radius: f32) -> gtk::gsk::RoundedRect {
    gtk::gsk::RoundedRect::from_rect(to_graphene(rect), radius)
}

struct Fonts {
    regular: pango::FontDescription,
    bold: pango::FontDescription,
    small: pango::FontDescription,
    bold_small: pango::FontDescription,
    italic_small: pango::FontDescription,
}

impl Fonts {
    fn from_base(base: pango::FontDescription) -> Self {
        let base_size = base.size();
        let small_size = ((base_size as f64) * 0.86).round() as i32;

        let mut bold = base.clone();
        bold.set_weight(pango::Weight::Semibold);

        let mut small = base.clone();
        small.set_size(small_size);

        let mut bold_small = small.clone();
        bold_small.set_weight(pango::Weight::Semibold);

        let mut italic_small = small.clone();
        italic_small.set_style(pango::Style::Italic);

        Self {
            regular: base,
            bold,
            small,
            bold_small,
            italic_small,
        }
    }
}

fn non_placeholder_y_spans(
    model: &GridModel,
    layout: &GridLayout,
    gap_state: Option<&ReorderGapState>,
    vis_rows: &std::ops::Range<usize>,
    top_y: f64,
    bottom_y: f64,
) -> Vec<(f64, f64)> {
    let mut spans = Vec::new();
    let mut cursor = top_y;
    for row_idx in vis_rows.clone() {
        if model.rows[row_idx].is_placeholder() {
            let ry = shifted_row_y(model, layout, gap_state, row_idx);
            let rh = layout.row_height(row_idx);
            if ry > cursor {
                spans.push((cursor, ry));
            }
            cursor = (ry + rh).max(cursor);
        }
    }
    if bottom_y > cursor {
        spans.push((cursor, bottom_y));
    }
    spans
}

fn rect_to_gdk(rect: Rect, zoom: f64) -> gdk::Rectangle {
    scale_rect_to_gdk(rect.x, rect.y, rect.width, rect.height, zoom)
}

fn draw_diagonal_hatching(snapshot: &gtk::Snapshot, x: f64, y: f64, w: f64, h: f64, bg: Rgb) {
    let cr = snapshot.append_cairo(&graphene::Rect::new(x as f32, y as f32, w as f32, h as f32));
    cr.rectangle(x, y, w, h);
    cr.clip();

    let (r, g, b) = if bg.is_dark() {
        (1.0, 1.0, 1.0)
    } else {
        (0.15, 0.17, 0.22)
    };
    cr.set_source_rgba(r, g, b, 0.18);
    cr.set_line_width(1.0);

    let spacing = 7.0;
    let mut offset = -h;
    while offset < w + h {
        cr.move_to(x + offset, y + h);
        cr.line_to(x + offset + h, y);
        offset += spacing;
    }
    let _ = cr.stroke();
}

fn draw_corner_triangle(snapshot: &gtk::Snapshot, x: f64, y: f64, w: f64, color: Rgb) {
    let size = 7.0;
    let cr = snapshot.append_cairo(&graphene::Rect::new(
        (x + w - size - 1.0) as f32,
        y as f32,
        (size + 1.0) as f32,
        (size + 1.0) as f32,
    ));
    let (r, g, b) = color.to_cairo();
    cr.set_source_rgb(r, g, b);
    cr.move_to(x + w - size, y + 1.0);
    cr.line_to(x + w - 1.0, y + 1.0);
    cr.line_to(x + w - 1.0, y + 1.0 + size);
    cr.close_path();
    let _ = cr.fill();
}

fn draw_cell_outline(
    snapshot: &gtk::Snapshot,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    color: Rgb,
    line_width: f64,
) {
    let cr = snapshot.append_cairo(&graphene::Rect::new(x as f32, y as f32, w as f32, h as f32));
    let (r, g, b) = color.to_cairo();
    cr.set_source_rgb(r, g, b);
    cr.set_line_width(line_width);
    let inset = line_width / 2.0 + 0.5;
    cr.rectangle(
        x + inset,
        y + inset,
        (w - inset * 2.0).max(0.0),
        (h - inset * 2.0).max(0.0),
    );
    let _ = cr.stroke();
}

fn draw_vertical_shadow(snapshot: &gtk::Snapshot, x: f64, y: f64, w: f64, h: f64) {
    let cr = snapshot.append_cairo(&graphene::Rect::new(x as f32, y as f32, w as f32, h as f32));
    let grad = gtk::cairo::LinearGradient::new(x, y, x + w, y);
    grad.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.12);
    grad.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
    let _ = cr.set_source(&grad);
    cr.rectangle(x, y, w, h);
    let _ = cr.fill();
}

fn draw_horizontal_shadow(snapshot: &gtk::Snapshot, x: f64, y: f64, w: f64, h: f64) {
    let cr = snapshot.append_cairo(&graphene::Rect::new(x as f32, y as f32, w as f32, h as f32));
    let grad = gtk::cairo::LinearGradient::new(x, y, x, y + h);
    grad.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.12);
    grad.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
    let _ = cr.set_source(&grad);
    cr.rectangle(x, y, w, h);
    let _ = cr.fill();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_approx(a: f64, b: f64) {
        assert!(
            (a - b).abs() < 1e-6,
            "expected {a} to be approximately {b} (diff = {})",
            (a - b).abs()
        );
    }

    #[test]
    fn slot_insert_index_handles_heterogeneous_heights_and_noop_zone() {
        // Block 0: 1 row (y=100, h=32)
        // Block 1: 4 rows starting at row 1 (y=138): heights [32, 96, 32, 64]
        // Row y ranges:
        //   local 0 (row 1): [138, 170], mid = 154
        //   local 1 (row 2): [170, 266], mid = 218
        //   local 2 (row 3): [266, 298], mid = 282
        //   local 3 (row 4): [298, 362], mid = 330
        let row_y = vec![100.0, 138.0, 170.0, 266.0, 298.0];
        let row_heights = vec![32.0, 32.0, 96.0, 32.0, 64.0];

        // Dragging local 1 (row 2): no-op zone is raw insert 1 and 2 (content_y in [154, 282))
        assert_eq!(
            compute_slot_insert_index(&row_y, &row_heights, 1, 4, 1, 0.0),
            Some(0)
        );
        assert_eq!(
            compute_slot_insert_index(&row_y, &row_heights, 1, 4, 1, 153.9),
            Some(0)
        );
        assert_eq!(
            compute_slot_insert_index(&row_y, &row_heights, 1, 4, 1, 154.0),
            None
        );
        assert_eq!(
            compute_slot_insert_index(&row_y, &row_heights, 1, 4, 1, 218.0),
            None
        );
        assert_eq!(
            compute_slot_insert_index(&row_y, &row_heights, 1, 4, 1, 281.9),
            None
        );
        assert_eq!(
            compute_slot_insert_index(&row_y, &row_heights, 1, 4, 1, 282.0),
            Some(3)
        );
        assert_eq!(
            compute_slot_insert_index(&row_y, &row_heights, 1, 4, 1, 329.9),
            Some(3)
        );
        assert_eq!(
            compute_slot_insert_index(&row_y, &row_heights, 1, 4, 1, 330.0),
            Some(4)
        );
        assert_eq!(
            compute_slot_insert_index(&row_y, &row_heights, 1, 4, 1, 999.0),
            Some(4)
        );

        // Single-slot block is never reorderable
        assert_eq!(
            compute_slot_insert_index(&row_y, &row_heights, 0, 1, 0, 50.0),
            None
        );
    }

    #[test]
    fn subject_insert_index_handles_heterogeneous_blocks_and_noop_zone() {
        // 3 subject blocks separated by 6px gaps:
        //   block 0: [80, 112],  h=32,  mid=96
        //   block 1: [118, 246], h=128, mid=182
        //   block 2: [252, 316], h=64,  mid=284
        let spans = vec![(80.0, 32.0), (118.0, 128.0), (252.0, 64.0)];

        // Dragging block 0: no-op for raw 0 and 1 (y < 182)
        assert_eq!(compute_subject_insert_index(&spans, 0, 10.0), None);
        assert_eq!(compute_subject_insert_index(&spans, 0, 96.0), None);
        assert_eq!(compute_subject_insert_index(&spans, 0, 181.9), None);
        assert_eq!(compute_subject_insert_index(&spans, 0, 182.0), Some(2));
        assert_eq!(compute_subject_insert_index(&spans, 0, 284.0), Some(3));

        // Dragging block 1: no-op for raw 1 and 2 (96 <= y < 284)
        assert_eq!(compute_subject_insert_index(&spans, 1, 95.9), Some(0));
        assert_eq!(compute_subject_insert_index(&spans, 1, 96.0), None);
        assert_eq!(compute_subject_insert_index(&spans, 1, 283.9), None);
        assert_eq!(compute_subject_insert_index(&spans, 1, 284.0), Some(3));

        // Dragging block 2: no-op for raw 2 and 3 (y >= 182)
        assert_eq!(compute_subject_insert_index(&spans, 2, 95.9), Some(0));
        assert_eq!(compute_subject_insert_index(&spans, 2, 96.0), Some(1));
        assert_eq!(compute_subject_insert_index(&spans, 2, 181.9), Some(1));
        assert_eq!(compute_subject_insert_index(&spans, 2, 182.0), None);
        assert_eq!(compute_subject_insert_index(&spans, 2, 400.0), None);

        // Single block returns None
        assert_eq!(compute_subject_insert_index(&[(80.0, 32.0)], 0, 50.0), None);
    }

    #[test]
    fn insert_index_to_new_position_maps_boundaries_correctly() {
        // Items [0, 1, 2, 3], moving item 1:
        assert_eq!(insert_index_to_new_position(1, 0), Some(0));
        assert_eq!(insert_index_to_new_position(1, 1), None);
        assert_eq!(insert_index_to_new_position(1, 2), None);
        assert_eq!(insert_index_to_new_position(1, 3), Some(2));
        assert_eq!(insert_index_to_new_position(1, 4), Some(3));

        // Moving first item (0) to end (4):
        assert_eq!(insert_index_to_new_position(0, 4), Some(3));
        // Moving last item (3) to start (0):
        assert_eq!(insert_index_to_new_position(3, 0), Some(0));
    }

    #[test]
    fn slot_gap_offsets_and_block_expansion_are_exact() {
        // 3 blocks:
        //   block 0: row 0 [100..132]
        //   block 1: rows 1, 2, 3 [138..170, 170..202, 202..234]
        //   block 2: row 4 [240..272]
        let mut layout = GridLayout::default();
        layout.row_y = vec![100.0, 138.0, 170.0, 202.0, 240.0];
        layout.row_heights = vec![32.0; 5];
        layout.subject_block_spans = vec![(100.0, 32.0), (138.0, 96.0), (240.0, 32.0)];
        layout.subject_gap_spans = vec![(132.0, 6.0), (234.0, 6.0)];

        let mut gs = ReorderGapState::new_slot(1, 1, 3, Some(2));
        gs.gaps = vec![0.25, 0.0, 0.75, 0.0]; // total = 1.0 * INSERT_GAP_PX

        // Row before block 1: untouched
        assert_approx(gs.row_y_offset(0, 0), 0.0);
        // Rows inside block 1:
        assert_approx(gs.row_y_offset(1, 1), 0.25 * INSERT_GAP_PX);
        assert_approx(gs.row_y_offset(2, 1), 0.25 * INSERT_GAP_PX);
        assert_approx(gs.row_y_offset(3, 1), 1.0 * INSERT_GAP_PX);
        // Row after block 1: shifted by total
        assert_approx(gs.row_y_offset(4, 2), 1.0 * INSERT_GAP_PX);

        // Subject block spans:
        let (b0_y, b0_h) = gs.subject_block_span_adjusted(0, 100.0, 32.0);
        assert_approx(b0_y, 100.0);
        assert_approx(b0_h, 32.0);

        let (b1_y, b1_h) = gs.subject_block_span_adjusted(1, 138.0, 96.0);
        assert_approx(b1_y, 138.0);
        assert_approx(b1_h, 96.0 + INSERT_GAP_PX);

        let (b2_y, b2_h) = gs.subject_block_span_adjusted(2, 240.0, 32.0);
        assert_approx(b2_y, 240.0 + INSERT_GAP_PX);
        assert_approx(b2_h, 32.0);

        // Inter-subject gaps: gap 0 (before block 1) stays at 0, gap 1 (after block 1) shifts
        assert_approx(gs.subject_gap_y_offset(0), 0.0);
        assert_approx(gs.subject_gap_y_offset(1), INSERT_GAP_PX);

        // Insertion bands fit exact gaps between adjacent shifted rows:
        let (band0_y, band0_h) = gs.insertion_band_span(&layout, 0).unwrap();
        assert_approx(band0_y, 138.0);
        assert_approx(band0_h, 0.25 * INSERT_GAP_PX);
        assert_approx(band0_y + band0_h, layout.row_y[1] + gs.row_y_offset(1, 1));

        let (band2_y, band2_h) = gs.insertion_band_span(&layout, 2).unwrap();
        assert_approx(
            band2_y,
            layout.row_y[2] + gs.row_y_offset(2, 1) + layout.row_heights[2],
        );
        assert_approx(band2_h, 0.75 * INSERT_GAP_PX);
        assert_approx(band2_y + band2_h, layout.row_y[3] + gs.row_y_offset(3, 1));

        // Boundary at bottom of block (i = m = 3):
        gs.gaps = vec![0.0, 0.0, 0.0, 1.0];
        let (band3_y, band3_h) = gs.insertion_band_span(&layout, 3).unwrap();
        assert_approx(band3_y, 234.0);
        assert_approx(band3_h, INSERT_GAP_PX);
        assert_approx(band3_y + band3_h, 138.0 + 96.0 + INSERT_GAP_PX);
    }

    #[test]
    fn subject_gap_offsets_and_bands_are_exact() {
        let mut layout = GridLayout::default();
        layout.subject_block_spans = vec![(80.0, 32.0), (118.0, 64.0), (188.0, 32.0)];
        layout.subject_gap_spans = vec![(112.0, 6.0), (182.0, 6.0)];

        let mut gs = ReorderGapState::new_subject(3, Some(2));
        gs.gaps = vec![0.0, 0.4, 0.6, 0.0];

        // Block 0: sum(gaps[0..=0]) = 0.0
        assert_approx(gs.subject_block_span_adjusted(0, 80.0, 32.0).0, 80.0);
        // Inter-subject gap 0 (after block 0, before block 1): sum(gaps[0..=0]) = 0.0
        assert_approx(gs.subject_gap_y_offset(0), 0.0);
        // Band 1 sits right after inter-subject gap 0 (112+6=118), height 0.4*G
        let (b1_band_y, b1_band_h) = gs.insertion_band_span(&layout, 1).unwrap();
        assert_approx(b1_band_y, 118.0);
        assert_approx(b1_band_h, 0.4 * INSERT_GAP_PX);
        // Block 1 starts right after band 1
        let (blk1_y, blk1_h) = gs.subject_block_span_adjusted(1, 118.0, 64.0);
        assert_approx(blk1_y, b1_band_y + b1_band_h);
        assert_approx(blk1_h, 64.0);

        // Inter-subject gap 1 (after block 1, before block 2): sum(gaps[0..=1]) = 0.4
        assert_approx(gs.subject_gap_y_offset(1), 0.4 * INSERT_GAP_PX);
        // Band 2 starts right after shifted inter-subject gap 1
        let (b2_band_y, b2_band_h) = gs.insertion_band_span(&layout, 2).unwrap();
        assert_approx(b2_band_y, 188.0 + 0.4 * INSERT_GAP_PX);
        assert_approx(b2_band_h, 0.6 * INSERT_GAP_PX);
        // Block 2 starts right after band 2
        let (blk2_y, _) = gs.subject_block_span_adjusted(2, 188.0, 32.0);
        assert_approx(blk2_y, b2_band_y + b2_band_h);

        // Rows in block j shift identically to block j
        assert_approx(gs.row_y_offset(0, 0), 0.0);
        assert_approx(gs.row_y_offset(1, 1), 0.4 * INSERT_GAP_PX);
        assert_approx(gs.row_y_offset(3, 2), 1.0 * INSERT_GAP_PX);

        // Band at very end (i = k = 3)
        gs.gaps = vec![0.0, 0.0, 0.0, 1.0];
        let (end_y, end_h) = gs.insertion_band_span(&layout, 3).unwrap();
        assert_approx(end_y, 188.0 + 32.0);
        assert_approx(end_h, INSERT_GAP_PX);
    }

    #[test]
    fn gap_animation_conserves_total_height_when_switching_targets() {
        let mut gs = ReorderGapState::new_slot(0, 0, 4, Some(1));
        gs.gaps[1] = 1.0;

        // Switch target from boundary 1 to boundary 3: sum must stay 1.0 throughout!
        gs.target = Some(3);
        for _ in 0..10 {
            gs.step(1.0 / 60.0);
            assert_approx(gs.gaps[1] + gs.gaps[3], 1.0);
            assert_approx(gs.total_extra_height(), INSERT_GAP_PX);
        }

        // Run until settled (~0.5s)
        for _ in 0..40 {
            gs.step(1.0 / 60.0);
        }
        assert_approx(gs.gaps[1], 0.0);
        assert_approx(gs.gaps[3], 1.0);
        assert!(!gs.step(1.0 / 60.0));

        // Now close all gaps (cancel / no-op)
        gs.target = None;
        for _ in 0..50 {
            gs.step(1.0 / 60.0);
        }
        assert!(gs.is_all_zero());
    }
}
