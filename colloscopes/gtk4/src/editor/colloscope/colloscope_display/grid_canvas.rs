use std::cell::{Cell, RefCell};

use gtk::gdk;
use gtk::glib;
use gtk::graphene;
use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, EventControllerExt, GestureDragExt, GestureExt, GestureSingleExt, SnapshotExt,
    WidgetExt,
};
use gtk::subclass::prelude::*;
use relm4::gtk;

use collomatique_state_colloscopes::{PeriodId, SlotId, SubjectId, TextOrientation, WeekId};

use super::grid_layout::{
    CELL_H_PADDING, ColumnWidthHints, ColumnWidthOverrides, CornerColKind, FixedColKind,
    GridLayout, HitTarget, PERIOD_SEP_WIDTH, ROW_HEIGHT, Rect, ResizeHandle, USER_MAX_FIXED_COL_W,
    USER_MAX_WEEK_COL_W, USER_MIN_FIXED_COL_W, USER_MIN_WEEK_COL_W, WEEK_CELL_H_PADDING,
    WEEK_CELL_V_PADDING,
};
use super::grid_model::{CellState, GridModel, GridRow, Rgb};

const WHEEL_SCROLL_STEP_PX: f64 = 48.0;
const FREEZE_SHADOW_SIZE: f64 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OpenPopoverTarget {
    Cell(SlotId, WeekId),
    WeekHeader(WeekId),
    PeriodHeader(PeriodId),
    TeacherCell(SlotId),
    SlotCell(SlotId),
    SubjectBlock(SubjectId),
    TeachersCorner,
    SubjectsCorner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenCoords {
    Cell { row: usize, col: usize },
    WeekHeader { col: usize },
    PeriodHeader { period_idx: usize },
    TeacherCell { row: usize },
    SlotCell { row: usize },
    SubjectBlock { block_idx: usize },
    TeachersCorner,
    SubjectsCorner,
}

type CellClickCallback = Box<dyn Fn(SlotId, WeekId, gdk::Rectangle)>;
type WeekHeaderClickCallback = Box<dyn Fn(WeekId, gdk::Rectangle)>;
type PeriodHeaderClickCallback = Box<dyn Fn(PeriodId, gdk::Rectangle)>;
type TeacherCellClickCallback = Box<dyn Fn(SlotId, gdk::Rectangle)>;
type SlotCellClickCallback = Box<dyn Fn(SlotId, gdk::Rectangle)>;
type SubjectBlockClickCallback = Box<dyn Fn(SubjectId, gdk::Rectangle)>;
type EmptySubjectRowClickCallback = Box<dyn Fn(SubjectId, gdk::Rectangle)>;
type TeachersCornerClickCallback = Box<dyn Fn(gdk::Rectangle)>;
type SubjectsCornerClickCallback = Box<dyn Fn(gdk::Rectangle)>;
type ScrolledCallback = Box<dyn Fn()>;

mod imp {
    use super::*;

    pub struct ColloscopeGridCanvas {
        pub(super) model: RefCell<GridModel>,
        pub(super) layout: RefCell<GridLayout>,
        pub(super) width_hints: RefCell<ColumnWidthHints>,
        pub(super) width_overrides: Cell<ColumnWidthOverrides>,
        pub(super) frozen: Cell<bool>,
        pub(super) scroll_x: Cell<f64>,
        pub(super) scroll_y: Cell<f64>,
        pub(super) viewport_w: Cell<f64>,
        pub(super) viewport_h: Cell<f64>,
        pub(super) hovered: Cell<HitTarget>,
        pub(super) hovered_resize: Cell<Option<ResizeHandle>>,
        pub(super) active_resize: Cell<Option<(ResizeHandle, f64, f64)>>,
        pub(super) suppress_click: Cell<bool>,
        pub(super) open_target: Cell<Option<OpenCoords>>,
        pub(super) hadj: gtk::Adjustment,
        pub(super) vadj: gtk::Adjustment,
        pub(super) syncing_adj: Cell<bool>,
        pub(super) on_cell_clicked: RefCell<Option<CellClickCallback>>,
        pub(super) on_week_header_clicked: RefCell<Option<WeekHeaderClickCallback>>,
        pub(super) on_period_header_clicked: RefCell<Option<PeriodHeaderClickCallback>>,
        pub(super) on_teacher_cell_clicked: RefCell<Option<TeacherCellClickCallback>>,
        pub(super) on_slot_cell_clicked: RefCell<Option<SlotCellClickCallback>>,
        pub(super) on_subject_block_clicked: RefCell<Option<SubjectBlockClickCallback>>,
        pub(super) on_empty_subject_row_clicked: RefCell<Option<EmptySubjectRowClickCallback>>,
        pub(super) on_teachers_corner_clicked: RefCell<Option<TeachersCornerClickCallback>>,
        pub(super) on_subjects_corner_clicked: RefCell<Option<SubjectsCornerClickCallback>>,
        pub(super) on_scrolled: RefCell<Option<ScrolledCallback>>,
    }

    impl Default for ColloscopeGridCanvas {
        fn default() -> Self {
            Self {
                model: RefCell::new(GridModel::default()),
                layout: RefCell::new(GridLayout::default()),
                width_hints: RefCell::new(ColumnWidthHints::default()),
                width_overrides: Cell::new(ColumnWidthOverrides::default()),
                frozen: Cell::new(true),
                scroll_x: Cell::new(0.0),
                scroll_y: Cell::new(0.0),
                viewport_w: Cell::new(0.0),
                viewport_h: Cell::new(0.0),
                hovered: Cell::new(HitTarget::None),
                hovered_resize: Cell::new(None),
                active_resize: Cell::new(None),
                suppress_click: Cell::new(false),
                open_target: Cell::new(None),
                hadj: gtk::Adjustment::new(0.0, 0.0, 0.0, 48.0, 200.0, 0.0),
                vadj: gtk::Adjustment::new(0.0, 0.0, 0.0, 32.0, 160.0, 0.0),
                syncing_adj: Cell::new(false),
                on_cell_clicked: RefCell::new(None),
                on_week_header_clicked: RefCell::new(None),
                on_period_header_clicked: RefCell::new(None),
                on_teacher_cell_clicked: RefCell::new(None),
                on_slot_cell_clicked: RefCell::new(None),
                on_subject_block_clicked: RefCell::new(None),
                on_empty_subject_row_clicked: RefCell::new(None),
                on_teachers_corner_clicked: RefCell::new(None),
                on_subjects_corner_clicked: RefCell::new(None),
                on_scrolled: RefCell::new(None),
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

            // Drag gesture: resize column dividers
            let drag = gtk::GestureDrag::new();
            drag.set_button(gdk::BUTTON_PRIMARY);
            {
                let obj_weak = obj.downgrade();
                drag.connect_drag_begin(move |_, start_x, start_y| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.handle_resize_drag_begin(start_x, start_y);
                    }
                });
            }
            {
                let obj_weak = obj.downgrade();
                drag.connect_drag_update(move |_, offset_x, _offset_y| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.handle_resize_drag_update(offset_x);
                    }
                });
            }
            {
                let obj_weak = obj.downgrade();
                drag.connect_drag_end(move |_, _offset_x, _offset_y| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.handle_resize_drag_end();
                    }
                });
            }
            {
                let obj_weak = obj.downgrade();
                drag.connect_cancel(move |_, _| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.handle_resize_drag_end();
                    }
                });
            }
            obj.add_controller(drag);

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

            // Scroll controller: 2D touchpad + wheel (+ Shift-wheel horizontal)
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

            // Dynamic tooltips
            obj.connect_query_tooltip(|widget, x, y, _keyboard_mode, tooltip| {
                widget.handle_query_tooltip(x as f64, y as f64, tooltip)
            });
        }
    }

    impl WidgetImpl for ColloscopeGridCanvas {
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            let vw = width.max(0) as f64;
            let vh = height.max(0) as f64;
            self.viewport_w.set(vw);
            self.viewport_h.set(vh);

            let (clamped_x, clamped_y) = {
                let layout = self.layout.borrow();
                layout.clamp_scroll(self.scroll_x.get(), self.scroll_y.get(), vw, vh)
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

    pub fn set_on_teacher_cell_clicked<F>(&self, f: F)
    where
        F: Fn(SlotId, gdk::Rectangle) + 'static,
    {
        *self.imp().on_teacher_cell_clicked.borrow_mut() = Some(Box::new(f));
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

    pub fn set_on_scrolled<F>(&self, f: F)
    where
        F: Fn() + 'static,
    {
        *self.imp().on_scrolled.borrow_mut() = Some(Box::new(f));
    }

    fn recompute_layout(&self) {
        let imp = self.imp();
        let layout = GridLayout::compute(
            &imp.model.borrow(),
            &imp.width_hints.borrow(),
            imp.width_overrides.get(),
        );
        *imp.layout.borrow_mut() = layout;

        let vw = imp.viewport_w.get();
        let vh = imp.viewport_h.get();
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
        *imp.width_hints.borrow_mut() = hints;
        *imp.model.borrow_mut() = model;

        if imp.active_resize.get().is_none() {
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
            if imp.active_resize.get().is_none() {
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
                OpenPopoverTarget::WeekHeader(week_id) => model
                    .find_week_col(week_id)
                    .map(|col| OpenCoords::WeekHeader { col }),
                OpenPopoverTarget::PeriodHeader(period_id) => model
                    .find_period_idx(period_id)
                    .map(|period_idx| OpenCoords::PeriodHeader { period_idx }),
                OpenPopoverTarget::TeacherCell(slot_id) => model
                    .find_slot_row(slot_id)
                    .map(|row| OpenCoords::TeacherCell { row }),
                OpenPopoverTarget::SlotCell(slot_id) => model
                    .find_slot_row(slot_id)
                    .map(|row| OpenCoords::SlotCell { row }),
                OpenPopoverTarget::SubjectBlock(subject_id) => model
                    .find_subject_block_idx(subject_id)
                    .map(|block_idx| OpenCoords::SubjectBlock { block_idx }),
                OpenPopoverTarget::TeachersCorner => {
                    (model.total_teacher_count > 0).then_some(OpenCoords::TeachersCorner)
                }
                OpenPopoverTarget::SubjectsCorner => {
                    (model.total_subject_count > 0).then_some(OpenCoords::SubjectsCorner)
                }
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

    fn sync_adjustments(&self) {
        let imp = self.imp();
        let layout = imp.layout.borrow();
        let vw = imp.viewport_w.get();
        let vh = imp.viewport_h.get();
        let sx = imp.scroll_x.get();
        let sy = imp.scroll_y.get();

        imp.syncing_adj.set(true);
        Self::configure_adjustment_if_changed(
            &imp.hadj,
            sx,
            layout.total_width.max(vw),
            layout.week_col_w.max(40.0),
            (vw * 0.85).max(80.0),
            vw,
        );
        Self::configure_adjustment_if_changed(
            &imp.vadj,
            sy,
            layout.total_height.max(vh),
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
        if imp.active_resize.get().is_some() {
            return;
        }

        let sx = imp.scroll_x.get();
        let sy = imp.scroll_y.get();
        let vw = imp.viewport_w.get();
        let vh = imp.viewport_h.get();
        let frozen = imp.frozen.get();

        if let Some(handle) = imp
            .layout
            .borrow()
            .hit_test_resize_handle(x, y, sx, sy, vw, vh, frozen)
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
        let target = imp.layout.borrow().hit_test(x, y, sx, sy, vw, vh, frozen);
        if cleared_resize || imp.hovered.get() != target {
            imp.hovered.set(target);
            let clickable = match target {
                HitTarget::Cell { row, col } => imp
                    .model
                    .borrow()
                    .rows
                    .get(row)
                    .and_then(|r| r.as_slot())
                    .and_then(|r| r.cells.get(col))
                    .is_some_and(|c| c.is_clickable()),
                HitTarget::WeekHeader { col } => col < imp.model.borrow().weeks.len(),
                HitTarget::PeriodHeader { period_idx } => {
                    period_idx < imp.model.borrow().periods.len()
                }
                HitTarget::RowHeader { row, .. } => imp
                    .model
                    .borrow()
                    .rows
                    .get(row)
                    .is_some_and(|r| !r.is_placeholder()),
                HitTarget::SubjectBlockHeader { block_idx } => {
                    block_idx < imp.model.borrow().subject_blocks.len()
                }
                HitTarget::EmptySubjectRow { row } => imp
                    .model
                    .borrow()
                    .rows
                    .get(row)
                    .is_some_and(|r| r.is_placeholder()),
                HitTarget::CornerHeader {
                    col: CornerColKind::Subject,
                } => imp.model.borrow().total_subject_count > 0,
                HitTarget::CornerHeader {
                    col: CornerColKind::Teacher,
                } => imp.model.borrow().total_teacher_count > 0,
                _ => false,
            };
            self.set_cursor_from_name(if clickable { Some("pointer") } else { None });
            self.queue_draw();
        }
    }

    fn handle_leave(&self) {
        let imp = self.imp();
        if imp.active_resize.get().is_some() {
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

    fn handle_resize_drag_begin(&self, start_x: f64, start_y: f64) {
        let imp = self.imp();
        let handle = imp.layout.borrow().hit_test_resize_handle(
            start_x,
            start_y,
            imp.scroll_x.get(),
            imp.scroll_y.get(),
            imp.viewport_w.get(),
            imp.viewport_h.get(),
            imp.frozen.get(),
        );
        let Some(handle) = handle else {
            return;
        };

        let start_width = {
            let layout = imp.layout.borrow();
            match handle {
                ResizeHandle::Subject => layout.subject_col_w,
                ResizeHandle::Teacher => layout.teacher_col_w,
                ResizeHandle::Time => layout.time_col_w,
                ResizeHandle::Week { .. } => layout.week_col_w,
            }
        };

        imp.active_resize
            .set(Some((handle, start_width, imp.scroll_x.get())));
        imp.hovered_resize.set(Some(handle));
        imp.hovered.set(HitTarget::None);
        imp.suppress_click.set(true);
        self.set_cursor_from_name(Some("col-resize"));
        self.notify_scrolled();
        self.queue_draw();
    }

    fn handle_resize_drag_update(&self, offset_x: f64) {
        let imp = self.imp();
        let Some((handle, start_w, start_scroll_x)) = imp.active_resize.get() else {
            return;
        };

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

    fn handle_resize_drag_end(&self) {
        let imp = self.imp();
        if imp.active_resize.take().is_some() {
            imp.hovered_resize.set(None);
            self.set_cursor_from_name(None);
            self.queue_draw();
        }
    }

    fn handle_click_pressed(&self, gesture: &gtk::GestureClick, n_press: i32, x: f64, y: f64) {
        let imp = self.imp();
        let handle = imp.layout.borrow().hit_test_resize_handle(
            x,
            y,
            imp.scroll_x.get(),
            imp.scroll_y.get(),
            imp.viewport_w.get(),
            imp.viewport_h.get(),
            imp.frozen.get(),
        );
        if let Some(handle) = handle {
            imp.suppress_click.set(true);
            if n_press == 2 {
                imp.active_resize.set(None);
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
        if imp.suppress_click.replace(false) || imp.active_resize.get().is_some() {
            return;
        }
        self.handle_click(x, y);
    }

    fn handle_click(&self, x: f64, y: f64) {
        let imp = self.imp();
        let vw = imp.viewport_w.get();
        let vh = imp.viewport_h.get();
        let sx = imp.scroll_x.get();
        let sy = imp.scroll_y.get();
        let frozen = imp.frozen.get();

        let target = imp.layout.borrow().hit_test(x, y, sx, sy, vw, vh, frozen);
        match target {
            HitTarget::Cell { row, col } => {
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
                    cb(slot_id, week_id, rect_to_gdk(rect));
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
                    cb(week_id, rect_to_gdk(rect));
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
                    cb(period_id, rect_to_gdk(rect));
                }
            }
            HitTarget::RowHeader { row, col } => {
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
                    .row_header_viewport_rect(row, col, sx, sy, vw, vh, frozen)
                else {
                    return;
                };
                match col {
                    FixedColKind::Teacher => {
                        if let Some(cb) = imp.on_teacher_cell_clicked.borrow().as_ref() {
                            cb(slot_id, rect_to_gdk(rect));
                        }
                    }
                    FixedColKind::Time => {
                        if let Some(cb) = imp.on_slot_cell_clicked.borrow().as_ref() {
                            cb(slot_id, rect_to_gdk(rect));
                        }
                    }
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
                    cb(subject_id, rect_to_gdk(rect));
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
                                x: x.clamp(0.0, (vw - 1.0).max(0.0)),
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
                    cb(subject_id, rect_to_gdk(rect));
                }
            }
            HitTarget::CornerHeader {
                col: CornerColKind::Subject,
            } => {
                if imp.model.borrow().total_subject_count == 0 {
                    return;
                }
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
                    cb(rect_to_gdk(rect));
                }
            }
            HitTarget::CornerHeader {
                col: CornerColKind::Teacher,
            } => {
                if imp.model.borrow().total_teacher_count == 0 {
                    return;
                }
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
                    cb(rect_to_gdk(rect));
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
        let vw = imp.viewport_w.get();
        let vh = imp.viewport_h.get();
        let old_x = imp.scroll_x.get();
        let old_y = imp.scroll_y.get();

        let scale = match ctrl.unit() {
            gdk::ScrollUnit::Surface => 1.0,
            _ => WHEEL_SCROLL_STEP_PX,
        };

        let shift_held = ctrl
            .current_event_state()
            .contains(gdk::ModifierType::SHIFT_MASK);

        let (eff_dx, eff_dy) = {
            let layout = imp.layout.borrow();
            let no_vertical_overflow = layout.max_scroll_y(vh) <= 0.5;
            if (shift_held || no_vertical_overflow) && dx.abs() < 1e-6 {
                (dy * scale, 0.0)
            } else {
                (dx * scale, dy * scale)
            }
        };

        let (new_x, new_y) =
            imp.layout
                .borrow()
                .clamp_scroll(old_x + eff_dx, old_y + eff_dy, vw, vh);

        if (new_x - old_x).abs() > 0.01 || (new_y - old_y).abs() > 0.01 {
            imp.scroll_x.set(new_x);
            imp.scroll_y.set(new_y);
            self.sync_adjustments();
            self.notify_scrolled();
            self.queue_draw();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    }

    fn handle_query_tooltip(&self, x: f64, y: f64, tooltip: &gtk::Tooltip) -> bool {
        let imp = self.imp();
        if imp.active_resize.get().is_some() {
            return false;
        }

        let sx = imp.scroll_x.get();
        let sy = imp.scroll_y.get();
        let vw = imp.viewport_w.get();
        let vh = imp.viewport_h.get();
        let frozen = imp.frozen.get();

        if imp
            .layout
            .borrow()
            .hit_test_resize_handle(x, y, sx, sy, vw, vh, frozen)
            .is_some()
        {
            tooltip.set_text(Some(
                "Glisser pour redimensionner · Double-cliquer pour réinitialiser",
            ));
            return true;
        }

        let target = imp.layout.borrow().hit_test(x, y, sx, sy, vw, vh, frozen);
        let model = imp.model.borrow();
        let text: Option<String> =
            match target {
                HitTarget::Cell { row, col } => model
                    .rows
                    .get(row)
                    .and_then(|r| r.as_slot())
                    .and_then(|r| r.cells.get(col))
                    .zip(model.weeks.get(col))
                    .map(|(cell, week)| cell.tooltip(week)),
                HitTarget::WeekHeader { col } => model.weeks.get(col).map(|w| w.header_tooltip()),
                HitTarget::PeriodHeader { period_idx } => {
                    model.periods.get(period_idx).map(|p| p.header_tooltip())
                }
                HitTarget::RowHeader { row, col } => model
                    .rows
                    .get(row)
                    .and_then(|r| r.as_slot())
                    .map(|r| match col {
                        FixedColKind::Teacher => r.teacher_tooltip(),
                        FixedColKind::Time => r.slot_tooltip(),
                    }),
                HitTarget::SubjectBlockHeader { block_idx } => model
                    .subject_blocks
                    .get(block_idx)
                    .map(|b| b.header_tooltip()),
                HitTarget::EmptySubjectRow { row } => model
                    .rows
                    .get(row)
                    .and_then(|r| r.as_placeholder())
                    .map(|p| p.tooltip()),
                HitTarget::CornerHeader {
                    col: CornerColKind::Subject,
                } => model.subject_corner_tooltip(),
                HitTarget::CornerHeader {
                    col: CornerColKind::Teacher,
                } => model.teacher_corner_tooltip(),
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
        let vw = imp.viewport_w.get();
        let vh = imp.viewport_h.get();
        if vw <= 0.0 || vh <= 0.0 {
            return;
        }

        let model = imp.model.borrow();
        let layout = imp.layout.borrow();
        if model.weeks.is_empty() || model.rows.is_empty() {
            return;
        }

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

        let hovered = imp.hovered.get();
        let open_target = imp.open_target.get();

        let open_cell = match open_target {
            Some(OpenCoords::Cell { row, col }) => Some((row, col)),
            _ => None,
        };
        let open_row = match open_target {
            Some(
                OpenCoords::Cell { row, .. }
                | OpenCoords::TeacherCell { row }
                | OpenCoords::SlotCell { row },
            ) => Some(row),
            _ => None,
        };
        let open_col = match open_target {
            Some(OpenCoords::Cell { col, .. } | OpenCoords::WeekHeader { col }) => Some(col),
            _ => None,
        };

        let hovered_row = match hovered {
            HitTarget::Cell { row, .. }
            | HitTarget::RowHeader { row, .. }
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
            &graphene::Rect::new(0.0, 0.0, vw as f32, vh as f32),
        );

        let fonts = Fonts::from_base(self.base_font());
        let vis_cols = layout.visible_col_range(scroll_x, vw, freeze_left);
        let vis_rows = layout.visible_row_range(scroll_y, vh, freeze_top);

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
            active_row,
            scroll_x,
            freeze_left,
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
                vh.min(layout.total_height),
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
        let active_handle = imp.active_resize.get().map(|(h, _, _)| h);
        if let Some(handle) = active_handle.or(imp.hovered_resize.get()) {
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
        active_row: Option<usize>,
        scroll_x: f64,
        freeze_left: bool,
    ) {
        if vis_rows.is_empty() || vis_cols.is_empty() {
            return;
        }
        let pal = &model.palette;
        let first_x = layout.week_col_x[vis_cols.start];
        let last_x = layout.week_col_x[vis_cols.end - 1] + layout.week_col_w;
        let top_y = layout.row_y[vis_rows.start];
        let bottom_y = layout.row_y[vis_rows.end - 1] + layout.row_height(vis_rows.end - 1);

        // Inter-subject gaps (tinted columns continue across gaps, like XLSX)
        for &(gap_y, gap_h) in &layout.subject_gap_spans {
            if gap_y + gap_h <= top_y || gap_y >= bottom_y {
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
            let ry = layout.row_y[row_idx];
            let ch = layout.row_height(row_idx);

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

                    let vis_left = if freeze_left {
                        (layout.frozen_left_w + scroll_x).max(layout.frozen_left_w)
                    } else {
                        layout.frozen_left_w
                    };
                    let text_x = vis_left + CELL_H_PADDING;
                    let text_w = (layout.total_width - text_x - CELL_H_PADDING).max(1.0);
                    self.draw_text(
                        snapshot,
                        placeholder.body_hint(),
                        &fonts.italic_small,
                        placeholder.row_bg.muted_text(),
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

                        // Cell text
                        let text = cell.text();
                        if !text.is_empty() {
                            let fg = match cell.state {
                                CellState::NoGroupList { .. } => bg.muted_text(),
                                _ => bg.contrasting_text(),
                            };
                            match row.orientation {
                                TextOrientation::Horizontal => {
                                    self.draw_text(
                                        snapshot,
                                        text,
                                        &fonts.regular,
                                        fg,
                                        cx + WEEK_CELL_H_PADDING,
                                        ry,
                                        (cw - WEEK_CELL_H_PADDING * 2.0).max(1.0),
                                        ch,
                                        pango::Alignment::Center,
                                    );
                                }
                                TextOrientation::Vertical => {
                                    self.draw_vertical_text(
                                        snapshot,
                                        text,
                                        &fonts.regular,
                                        fg,
                                        cx,
                                        ry,
                                        cw,
                                        ch,
                                    );
                                }
                            }
                        }

                        // Corner marker for incompatibility violations / future diagnostics
                        if let Some(hl) = &cell.highlight
                            && let Some(marker) = hl.corner_marker
                        {
                            draw_corner_triangle(snapshot, cx, ry, cw, marker);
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
            let ry = layout.row_y[row_idx];
            let rh = layout.row_height(row_idx);
            let line_start_x = if row.is_placeholder() {
                placeholder_left_x
            } else {
                first_x
            };

            if row.is_subject_first() {
                let (r, g, b) = pal.border_strong.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(line_start_x, ry + 0.5);
                cr.line_to(last_x, ry + 0.5);
                let _ = cr.stroke();
            }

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

        // Vertical week borders & double period separators (skip placeholder rows for inner dividers)
        let non_placeholder_spans =
            non_placeholder_y_spans(model, layout, vis_rows, top_y, bottom_y);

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
    ) {
        if vis_rows.is_empty() {
            return;
        }
        let pal = &model.palette;
        let top_y = layout.row_y[vis_rows.start];
        let bottom_y = layout.row_y[vis_rows.end - 1] + layout.row_height(vis_rows.end - 1);
        let sx = 0.0;
        let tx = layout.subject_col_w;
        let hx = tx + layout.teacher_col_w;

        // Inter-subject gaps in left columns
        for &(gap_y, gap_h) in &layout.subject_gap_spans {
            if gap_y + gap_h <= top_y || gap_y >= bottom_y {
                continue;
            }
            snapshot.append_color(
                &pal.subject_gap_bg.to_rgba(1.0),
                &graphene::Rect::new(0.0, gap_y as f32, layout.frozen_left_w as f32, gap_h as f32),
            );
        }

        // Subject blocks (vertically merged!)
        let active_subject_block = active_row.map(|r| model.rows[r].subject_block_index());
        let visible_body_top = scroll_y + eff_top;
        let visible_body_bottom = scroll_y + vh;

        for (b_idx, block) in model.subject_blocks.iter().enumerate() {
            let (by, bh) = layout.subject_block_spans[b_idx];
            if by + bh <= top_y || by >= bottom_y {
                continue;
            }
            let bg = pal.background;
            let block_rect =
                graphene::Rect::new(sx as f32, by as f32, layout.subject_col_w as f32, bh as f32);
            snapshot.append_color(&bg.to_rgba(1.0), &block_rect);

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

            // Center subject title inside the visible portion of the block so
            // tall subjects stay readable while scrolling vertically.
            let vis_top = by.max(visible_body_top);
            let vis_bot = (by + bh).min(visible_body_bottom);
            let (label_y, label_h) = if vis_bot - vis_top >= ROW_HEIGHT {
                (vis_top, vis_bot - vis_top)
            } else {
                (by, bh)
            };

            self.draw_text(
                snapshot,
                &block.subject_name,
                &fonts.bold,
                bg.contrasting_text(),
                sx + CELL_H_PADDING,
                label_y,
                (layout.subject_col_w - CELL_H_PADDING * 2.0).max(1.0),
                label_h,
                pango::Alignment::Left,
            );
        }

        // Teacher & Time cells per row (or merged placeholder cell)
        for row_idx in vis_rows.clone() {
            let ry = layout.row_y[row_idx];
            let ch = layout.row_height(row_idx);

            match &model.rows[row_idx] {
                GridRow::EmptySubjectPlaceholder(placeholder) => {
                    let merged_w = layout.teacher_col_w + layout.time_col_w;
                    let merged_rect =
                        graphene::Rect::new(tx as f32, ry as f32, merged_w as f32, ch as f32);
                    snapshot.append_color(&placeholder.row_bg.to_rgba(1.0), &merged_rect);

                    if hovered == (HitTarget::EmptySubjectRow { row: row_idx }) {
                        snapshot.append_color(&pal.accent.to_rgba(0.09), &merged_rect);
                    }

                    self.draw_text(
                        snapshot,
                        "Aucun créneau",
                        &fonts.italic_small,
                        placeholder.row_bg.muted_text(),
                        tx + CELL_H_PADDING,
                        ry,
                        (merged_w - CELL_H_PADDING * 2.0).max(1.0),
                        ch,
                        pango::Alignment::Left,
                    );
                }
                GridRow::Slot(row) => {
                    let bg = row.row_bg;

                    let teacher_rect = graphene::Rect::new(
                        tx as f32,
                        ry as f32,
                        layout.teacher_col_w as f32,
                        ch as f32,
                    );
                    let time_rect = graphene::Rect::new(
                        hx as f32,
                        ry as f32,
                        layout.time_col_w as f32,
                        ch as f32,
                    );
                    snapshot.append_color(&bg.to_rgba(1.0), &teacher_rect);
                    snapshot.append_color(&bg.to_rgba(1.0), &time_rect);

                    if active_row == Some(row_idx) {
                        snapshot.append_color(&pal.accent.to_rgba(0.11), &teacher_rect);
                        snapshot.append_color(&pal.accent.to_rgba(0.11), &time_rect);
                    }

                    let is_hovered_teacher = hovered
                        == HitTarget::RowHeader {
                            row: row_idx,
                            col: FixedColKind::Teacher,
                        };
                    let is_open_teacher =
                        open_target == Some(OpenCoords::TeacherCell { row: row_idx });
                    if is_hovered_teacher {
                        snapshot.append_color(&pal.accent.to_rgba(0.08), &teacher_rect);
                    } else if is_open_teacher {
                        snapshot.append_color(&pal.accent.to_rgba(0.06), &teacher_rect);
                    }

                    let is_hovered_time = hovered
                        == HitTarget::RowHeader {
                            row: row_idx,
                            col: FixedColKind::Time,
                        };
                    let is_open_time = open_target == Some(OpenCoords::SlotCell { row: row_idx });
                    if is_hovered_time {
                        snapshot.append_color(&pal.accent.to_rgba(0.08), &time_rect);
                    } else if is_open_time {
                        snapshot.append_color(&pal.accent.to_rgba(0.06), &time_rect);
                    }

                    let fg = bg.contrasting_text();
                    self.draw_text(
                        snapshot,
                        &row.teacher_name,
                        &fonts.regular,
                        fg,
                        tx + CELL_H_PADDING,
                        ry,
                        (layout.teacher_col_w - CELL_H_PADDING * 2.0).max(1.0),
                        ch,
                        pango::Alignment::Left,
                    );
                    self.draw_text(
                        snapshot,
                        &row.slot_time,
                        &fonts.regular,
                        bg.muted_text(),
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
            let ry = layout.row_y[row_idx];
            let rh = layout.row_height(row_idx);

            if row.is_subject_first() {
                let (r, g, b) = pal.border_strong.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(0.0, ry + 0.5);
                cr.line_to(layout.frozen_left_w, ry + 0.5);
                let _ = cr.stroke();
            }

            if row.is_subject_last() {
                let (r, g, b) = pal.border_strong.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(0.0, ry + rh - 0.5);
                cr.line_to(layout.frozen_left_w, ry + rh - 0.5);
                let _ = cr.stroke();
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
            non_placeholder_y_spans(model, layout, vis_rows, top_y, bottom_y);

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

        // Focused / hovered outlines on Subject blocks
        for b_idx in 0..model.subject_blocks.len() {
            let (by, bh) = layout.subject_block_spans[b_idx];
            if by + bh <= top_y || by >= bottom_y {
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

        // Focused / hovered outlines on Teacher and Time cells independently
        for row_idx in vis_rows.clone() {
            if model.rows[row_idx].is_placeholder() {
                continue;
            }
            let ry = layout.row_y[row_idx];
            let ch = layout.row_height(row_idx);

            let is_open_teacher = open_target == Some(OpenCoords::TeacherCell { row: row_idx });
            let is_hovered_teacher = hovered
                == HitTarget::RowHeader {
                    row: row_idx,
                    col: FixedColKind::Teacher,
                };
            if is_open_teacher || is_hovered_teacher {
                let width = if is_open_teacher { 2.0 } else { 1.5 };
                draw_cell_outline(
                    snapshot,
                    tx,
                    ry,
                    layout.teacher_col_w,
                    ch,
                    pal.accent,
                    width,
                );
            }

            let is_open_time = open_target == Some(OpenCoords::SlotCell { row: row_idx });
            let is_hovered_time = hovered
                == HitTarget::RowHeader {
                    row: row_idx,
                    col: FixedColKind::Time,
                };
            if is_open_time || is_hovered_time {
                let width = if is_open_time { 2.0 } else { 1.5 };
                draw_cell_outline(snapshot, hx, ry, layout.time_col_w, ch, pal.accent, width);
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

        let subject_clickable = model.total_subject_count > 0;
        let is_hovered_subject_corner = subject_clickable
            && hovered
                == HitTarget::CornerHeader {
                    col: CornerColKind::Subject,
                };
        let is_open_subject_corner =
            subject_clickable && open_target == Some(OpenCoords::SubjectsCorner);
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

        let teacher_clickable = model.total_teacher_count > 0;
        let is_hovered_teacher_corner = teacher_clickable
            && hovered
                == HitTarget::CornerHeader {
                    col: CornerColKind::Teacher,
                };
        let is_open_teacher_corner =
            teacher_clickable && open_target == Some(OpenCoords::TeachersCorner);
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
        snapshot.append_layout(&pango_layout, &color.to_rgba(1.0));
        snapshot.restore();
    }

    /// Draw text rotated 90 degrees counter-clockwise (reading bottom-to-top)
    /// centered inside the cell `(cx, ry, cw, ch)` and clipped to its bounds.
    #[allow(clippy::too_many_arguments)]
    fn draw_vertical_text(
        &self,
        snapshot: &gtk::Snapshot,
        text: &str,
        font: &pango::FontDescription,
        color: Rgb,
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
        snapshot.append_layout(&pango_layout, &color.to_rgba(1.0));
        snapshot.restore();
        snapshot.pop();
    }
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
    vis_rows: &std::ops::Range<usize>,
    top_y: f64,
    bottom_y: f64,
) -> Vec<(f64, f64)> {
    let mut spans = Vec::new();
    let mut cursor = top_y;
    for row_idx in vis_rows.clone() {
        if model.rows[row_idx].is_placeholder() {
            let ry = layout.row_y[row_idx];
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

fn rect_to_gdk(rect: Rect) -> gdk::Rectangle {
    gdk::Rectangle::new(
        rect.x.round() as i32,
        rect.y.round() as i32,
        rect.width.round().max(1.0) as i32,
        rect.height.round().max(1.0) as i32,
    )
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
