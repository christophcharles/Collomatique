use std::cell::{Cell, RefCell};
use std::f64::consts::FRAC_PI_2;

use gtk::gdk;
use gtk::glib;
use gtk::graphene;
use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, Cast, EventControllerExt, GestureDragExt, GestureExt, GestureSingleExt,
    PopoverExt, SnapshotExt, WidgetExt,
};
use gtk::subclass::prelude::*;
use relm4::gtk;

use collomatique_state_colloscopes::{GroupListId, StudentId};

use super::overview_layout::{
    CELL_H_PADDING, HEADER_NAME_HEIGHT, HEADER_STATUS_HEIGHT, HEADER_TOP_STRIPE_H, HitTarget,
    OverviewLayout, OverviewWidthHints, OverviewWidthOverrides, ROW_HEIGHT, ResizeHandle,
    USER_MAX_COL_W, USER_MIN_COL_W,
};
use super::overview_model::{OverviewCellState, OverviewModel};
use crate::editor::canvas_zoom::{
    DEFAULT_ZOOM, clamp_zoom, scale_rect_to_gdk, scroll_after_zoom_1d, zoom_from_wheel,
};
use crate::editor::colloscope::Rgb;
use crate::editor::colloscope_students::students_model::StudentPresenceBadge;

const WHEEL_SCROLL_STEP_PX: f64 = 48.0;
const FREEZE_SHADOW_SIZE: f64 = 6.0;

const PRESENCE_PILL_H_PADDING: f64 = 5.0;
const PRESENCE_PILL_GAP: f64 = 6.0;
const PRESENCE_PILL_HEIGHT: f64 = 18.0;
const PRESENCE_PILL_RADIUS: f64 = 5.0;
const PRESENCE_PILL_MIN_FIRSTNAME_W: f64 = 24.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OverviewPopoverTarget {
    Cell(StudentId, GroupListId),
    ColHeader(GroupListId),
    RowHeader(StudentId),
    CornerHeader,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenCoords {
    Cell(usize, usize),
    ColHeader(usize),
    RowHeader(usize),
    CornerHeader,
}

type CellClickCallback = Box<dyn Fn(StudentId, GroupListId, gdk::Rectangle)>;
type HeaderClickCallback = Box<dyn Fn(GroupListId, gdk::Rectangle)>;
type CornerHeaderClickCallback = Box<dyn Fn(gdk::Rectangle)>;
type RowHeaderClickCallback = Box<dyn Fn(StudentId, gdk::Rectangle)>;
type ScrolledCallback = Box<dyn Fn()>;
type ZoomChangedCallback = Box<dyn Fn(f64)>;

mod imp {
    use super::*;

    pub struct GroupsOverviewCanvas {
        pub(super) model: RefCell<OverviewModel>,
        pub(super) layout: RefCell<OverviewLayout>,
        pub(super) width_hints: RefCell<OverviewWidthHints>,
        pub(super) width_overrides: RefCell<OverviewWidthOverrides>,
        pub(super) frozen: Cell<bool>,
        pub(super) scroll_x: Cell<f64>,
        pub(super) scroll_y: Cell<f64>,
        pub(super) viewport_w: Cell<f64>,
        pub(super) viewport_h: Cell<f64>,
        pub(super) zoom: Cell<f64>,
        pub(super) pinch_start_zoom: Cell<f64>,
        pub(super) last_pointer: Cell<Option<(f64, f64)>>,
        pub(super) hovered: Cell<HitTarget>,
        pub(super) hovered_resize: Cell<Option<ResizeHandle>>,
        pub(super) active_resize: Cell<Option<(ResizeHandle, f64)>>,
        pub(super) suppress_click: Cell<bool>,
        pub(super) open_target: Cell<Option<OpenCoords>>,
        pub(super) hadj: gtk::Adjustment,
        pub(super) vadj: gtk::Adjustment,
        pub(super) syncing_adj: Cell<bool>,
        pub(super) on_cell_clicked: RefCell<Option<CellClickCallback>>,
        pub(super) on_header_clicked: RefCell<Option<HeaderClickCallback>>,
        pub(super) on_corner_header_clicked: RefCell<Option<CornerHeaderClickCallback>>,
        pub(super) on_row_header_clicked: RefCell<Option<RowHeaderClickCallback>>,
        pub(super) on_scrolled: RefCell<Option<ScrolledCallback>>,
        pub(super) on_zoom_changed: RefCell<Option<ZoomChangedCallback>>,
    }

    impl Default for GroupsOverviewCanvas {
        fn default() -> Self {
            Self {
                model: RefCell::new(OverviewModel::default()),
                layout: RefCell::new(OverviewLayout::default()),
                width_hints: RefCell::new(OverviewWidthHints::default()),
                width_overrides: RefCell::new(OverviewWidthOverrides::default()),
                frozen: Cell::new(true),
                scroll_x: Cell::new(0.0),
                scroll_y: Cell::new(0.0),
                viewport_w: Cell::new(0.0),
                viewport_h: Cell::new(0.0),
                zoom: Cell::new(DEFAULT_ZOOM),
                pinch_start_zoom: Cell::new(DEFAULT_ZOOM),
                last_pointer: Cell::new(None),
                hovered: Cell::new(HitTarget::None),
                hovered_resize: Cell::new(None),
                active_resize: Cell::new(None),
                suppress_click: Cell::new(false),
                open_target: Cell::new(None),
                hadj: gtk::Adjustment::new(0.0, 0.0, 0.0, 48.0, 200.0, 0.0),
                vadj: gtk::Adjustment::new(0.0, 0.0, 0.0, 32.0, 160.0, 0.0),
                syncing_adj: Cell::new(false),
                on_cell_clicked: RefCell::new(None),
                on_header_clicked: RefCell::new(None),
                on_corner_header_clicked: RefCell::new(None),
                on_row_header_clicked: RefCell::new(None),
                on_scrolled: RefCell::new(None),
                on_zoom_changed: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for GroupsOverviewCanvas {
        const NAME: &'static str = "CollomatiqueGroupsOverviewCanvas";
        type Type = super::GroupsOverviewCanvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for GroupsOverviewCanvas {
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

            // Click gesture: double-click divider reset & open cell popover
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

            // Zoom gesture: trackpad / touch pinch-to-zoom
            let zoom_gesture = gtk::GestureZoom::new();
            {
                let obj_weak = obj.downgrade();
                zoom_gesture.connect_begin(move |_, _| {
                    if let Some(obj) = obj_weak.upgrade() {
                        let imp = obj.imp();
                        imp.pinch_start_zoom.set(imp.zoom.get());
                    }
                });
            }
            {
                let obj_weak = obj.downgrade();
                zoom_gesture.connect_scale_changed(move |gesture, scale| {
                    if let Some(obj) = obj_weak.upgrade() {
                        let imp = obj.imp();
                        let new_zoom = imp.pinch_start_zoom.get() * scale;
                        let (ax, ay) = gesture
                            .bounding_box_center()
                            .or_else(|| imp.last_pointer.get())
                            .unwrap_or((imp.viewport_w.get() / 2.0, imp.viewport_h.get() / 2.0));
                        obj.set_zoom_at(new_zoom, ax, ay, true);
                    }
                });
            }
            obj.add_controller(zoom_gesture);

            // Dynamic tooltips
            obj.connect_query_tooltip(|widget, x, y, _keyboard_mode, tooltip| {
                widget.handle_query_tooltip(x as f64, y as f64, tooltip)
            });
        }

        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for GroupsOverviewCanvas {
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);

            let mut child = self.obj().first_child();
            while let Some(w) = child {
                if let Some(popover) = w.downcast_ref::<gtk::Popover>()
                    && popover.is_visible()
                {
                    popover.present();
                }
                child = w.next_sibling();
            }

            let vw = width.max(0) as f64;
            let vh = height.max(0) as f64;
            self.viewport_w.set(vw);
            self.viewport_h.set(vh);

            let (log_vw, log_vh) = self.obj().logical_viewport();
            let (clamped_x, clamped_y) = {
                let layout = self.layout.borrow();
                layout.clamp_scroll(self.scroll_x.get(), self.scroll_y.get(), log_vw, log_vh)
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
    pub struct GroupsOverviewCanvas(ObjectSubclass<imp::GroupsOverviewCanvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for GroupsOverviewCanvas {
    fn default() -> Self {
        Self::new()
    }
}

impl GroupsOverviewCanvas {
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
        F: Fn(StudentId, GroupListId, gdk::Rectangle) + 'static,
    {
        *self.imp().on_cell_clicked.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_header_clicked<F>(&self, f: F)
    where
        F: Fn(GroupListId, gdk::Rectangle) + 'static,
    {
        *self.imp().on_header_clicked.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_corner_header_clicked<F>(&self, f: F)
    where
        F: Fn(gdk::Rectangle) + 'static,
    {
        *self.imp().on_corner_header_clicked.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_row_header_clicked<F>(&self, f: F)
    where
        F: Fn(StudentId, gdk::Rectangle) + 'static,
    {
        *self.imp().on_row_header_clicked.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_scrolled<F>(&self, f: F)
    where
        F: Fn() + 'static,
    {
        *self.imp().on_scrolled.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_zoom_changed<F>(&self, f: F)
    where
        F: Fn(f64) + 'static,
    {
        *self.imp().on_zoom_changed.borrow_mut() = Some(Box::new(f));
    }

    pub fn zoom(&self) -> f64 {
        self.imp().zoom.get()
    }

    pub fn set_zoom(&self, zoom: f64) {
        let imp = self.imp();
        let ax = imp.viewport_w.get() / 2.0;
        let ay = imp.viewport_h.get() / 2.0;
        self.set_zoom_at(zoom, ax, ay, false);
    }

    fn logical_viewport(&self) -> (f64, f64) {
        let imp = self.imp();
        let z = imp.zoom.get();
        (imp.viewport_w.get() / z, imp.viewport_h.get() / z)
    }

    fn set_zoom_at(&self, new_zoom: f64, anchor_x: f64, anchor_y: f64, notify_cb: bool) {
        let imp = self.imp();
        let old_zoom = imp.zoom.get();
        let new_zoom = clamp_zoom(new_zoom);
        if (new_zoom - old_zoom).abs() < 1e-4 {
            return;
        }

        let phys_vw = imp.viewport_w.get();
        let phys_vh = imp.viewport_h.get();
        let old_log_vw = phys_vw / old_zoom;
        let old_log_vh = phys_vh / old_zoom;
        let frozen = imp.frozen.get();

        let (frozen_left, frozen_top) = {
            let layout = imp.layout.borrow();
            let fl = if layout.effective_freeze_left(old_log_vw, frozen) {
                layout.frozen_left_w
            } else {
                0.0
            };
            let ft = if layout.effective_freeze_top(old_log_vh, frozen) {
                layout.frozen_top_h
            } else {
                0.0
            };
            (fl, ft)
        };

        let raw_x = scroll_after_zoom_1d(
            imp.scroll_x.get(),
            old_zoom,
            new_zoom,
            anchor_x,
            frozen_left,
        );
        let raw_y =
            scroll_after_zoom_1d(imp.scroll_y.get(), old_zoom, new_zoom, anchor_y, frozen_top);

        imp.zoom.set(new_zoom);

        let new_log_vw = phys_vw / new_zoom;
        let new_log_vh = phys_vh / new_zoom;
        let (clamped_x, clamped_y) = imp
            .layout
            .borrow()
            .clamp_scroll(raw_x, raw_y, new_log_vw, new_log_vh);
        imp.scroll_x.set(clamped_x);
        imp.scroll_y.set(clamped_y);

        self.sync_adjustments();
        self.notify_scrolled();
        self.queue_draw();

        if notify_cb && let Some(cb) = imp.on_zoom_changed.borrow().as_ref() {
            cb(new_zoom);
        }
    }

    fn recompute_layout(&self) {
        let imp = self.imp();
        let layout = OverviewLayout::compute(
            &imp.model.borrow(),
            &imp.width_hints.borrow(),
            &imp.width_overrides.borrow(),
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

    pub(super) fn set_model(&self, model: OverviewModel) {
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

    pub(super) fn set_open_target(&self, target: Option<OverviewPopoverTarget>) {
        let imp = self.imp();
        let coords = target.and_then(|t| {
            let model = imp.model.borrow();
            match t {
                OverviewPopoverTarget::Cell(student_id, group_list_id) => model
                    .find_cell(student_id, group_list_id)
                    .map(|(r, c)| OpenCoords::Cell(r, c)),
                OverviewPopoverTarget::ColHeader(group_list_id) => {
                    model.find_col(group_list_id).map(OpenCoords::ColHeader)
                }
                OverviewPopoverTarget::RowHeader(student_id) => {
                    model.find_row(student_id).map(OpenCoords::RowHeader)
                }
                OverviewPopoverTarget::CornerHeader => Some(OpenCoords::CornerHeader),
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
        let (vw, vh) = self.logical_viewport();
        let sx = imp.scroll_x.get();
        let sy = imp.scroll_y.get();

        imp.syncing_adj.set(true);
        Self::configure_adjustment_if_changed(
            &imp.hadj,
            sx,
            layout.total_width.max(vw),
            64.0,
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

    fn base_font(&self) -> pango::FontDescription {
        let mut desc = self.pango_context().font_description().unwrap_or_else(|| {
            let mut d = pango::FontDescription::new();
            d.set_family("Sans");
            d.set_size(10 * pango::SCALE);
            d
        });
        if desc.size() <= 0 {
            desc.set_size(10 * pango::SCALE);
        }
        desc
    }

    fn measure_text_width(&self, text: &str, font: &pango::FontDescription) -> f64 {
        let layout = self.create_pango_layout(Some(text));
        layout.set_font_description(Some(font));
        layout.pixel_size().0 as f64
    }

    fn measure_width_hints(&self, model: &OverviewModel) -> OverviewWidthHints {
        let fonts = Fonts::from_base(self.base_font());

        let mut max_surname_w = self.measure_text_width("Nom", &fonts.bold);
        let mut max_firstname_w = self.measure_text_width("Prénom", &fonts.bold);
        for row in &model.rows {
            max_surname_w =
                max_surname_w.max(self.measure_text_width(&row.surname, &fonts.regular));
            let mut firstname_w = self.measure_text_width(&row.firstname, &fonts.regular);
            if let Some(badge) = &row.presence_badge {
                let pill_w = self.measure_text_width(badge.label(), &fonts.badge_bold)
                    + PRESENCE_PILL_H_PADDING * 2.0;
                firstname_w += PRESENCE_PILL_GAP + pill_w;
            }
            max_firstname_w = max_firstname_w.max(firstname_w);
        }

        let mut col_content_w = Vec::with_capacity(model.columns.len());
        for col in &model.columns {
            let mut max_w = self.measure_text_width(&col.name, &fonts.bold);
            max_w = max_w.max(self.measure_text_width(&col.status_label, &fonts.small));
            for label in &col.group_short_labels {
                max_w = max_w.max(self.measure_text_width(label, &fonts.bold));
            }
            col_content_w.push(max_w);
        }

        OverviewWidthHints {
            max_surname_w,
            max_firstname_w,
            col_content_w,
        }
    }

    // === Input Handling ===

    fn handle_motion(&self, x: f64, y: f64) {
        let imp = self.imp();
        imp.last_pointer.set(Some((x, y)));
        if imp.active_resize.get().is_some() {
            return;
        }

        let z = imp.zoom.get();
        let lx = x / z;
        let ly = y / z;
        let sx = imp.scroll_x.get();
        let sy = imp.scroll_y.get();
        let (vw, vh) = self.logical_viewport();
        let frozen = imp.frozen.get();

        let resize = imp
            .layout
            .borrow()
            .hit_test_resize_handle(lx, ly, sx, sy, vw, vh, frozen);
        if resize.is_some() {
            let changed =
                imp.hovered_resize.get() != resize || imp.hovered.get() != HitTarget::None;
            imp.hovered_resize.set(resize);
            imp.hovered.set(HitTarget::None);
            self.set_cursor_from_name(Some("col-resize"));
            if changed {
                self.queue_draw();
            }
            return;
        }

        let had_resize = imp.hovered_resize.replace(None).is_some();
        let target = imp.layout.borrow().hit_test(lx, ly, sx, sy, vw, vh, frozen);

        let is_clickable = match target {
            HitTarget::Cell { row, col } => imp
                .model
                .borrow()
                .rows
                .get(row)
                .and_then(|r| r.cells.get(col))
                .is_some_and(|c| c.is_clickable()),
            HitTarget::ColHeader { col } => col < imp.model.borrow().columns.len(),
            HitTarget::RowHeader { row } => row < imp.model.borrow().rows.len(),
            HitTarget::CornerHeader => true,
            HitTarget::None => false,
        };
        self.set_cursor_from_name(is_clickable.then_some("pointer"));

        if imp.hovered.get() != target || had_resize {
            imp.hovered.set(target);
            self.queue_draw();
        }
    }

    fn handle_leave(&self) {
        let imp = self.imp();
        imp.last_pointer.set(None);
        if imp.active_resize.get().is_some() {
            return;
        }
        let changed = imp.hovered.replace(HitTarget::None) != HitTarget::None
            || imp.hovered_resize.take().is_some();
        self.set_cursor_from_name(None);
        if changed {
            self.queue_draw();
        }
    }

    fn handle_resize_drag_begin(&self, start_x: f64, start_y: f64) {
        let imp = self.imp();
        let z = imp.zoom.get();
        let (vw, vh) = self.logical_viewport();
        let handle = imp.layout.borrow().hit_test_resize_handle(
            start_x / z,
            start_y / z,
            imp.scroll_x.get(),
            imp.scroll_y.get(),
            vw,
            vh,
            imp.frozen.get(),
        );
        let Some(handle) = handle else {
            return;
        };

        let start_width = {
            let layout = imp.layout.borrow();
            match handle {
                ResizeHandle::Surname => layout.surname_col_w,
                ResizeHandle::Firstname => layout.firstname_col_w,
                ResizeHandle::GroupList { col } => match layout.col_widths.get(col) {
                    Some(&w) => w,
                    None => return,
                },
            }
        };

        imp.active_resize.set(Some((handle, start_width)));
        imp.hovered_resize.set(Some(handle));
        imp.hovered.set(HitTarget::None);
        imp.suppress_click.set(true);
        self.set_cursor_from_name(Some("col-resize"));
        self.notify_scrolled();
        self.queue_draw();
    }

    fn handle_resize_drag_update(&self, offset_x: f64) {
        let imp = self.imp();
        let Some((handle, start_w)) = imp.active_resize.get() else {
            return;
        };

        let z = imp.zoom.get();
        let new_w = (start_w + offset_x / z)
            .clamp(USER_MIN_COL_W, USER_MAX_COL_W)
            .round();

        let mut changed = false;
        {
            let mut overrides = imp.width_overrides.borrow_mut();
            match handle {
                ResizeHandle::Surname => {
                    if overrides.surname_col_w != Some(new_w) {
                        overrides.surname_col_w = Some(new_w);
                        changed = true;
                    }
                }
                ResizeHandle::Firstname => {
                    if overrides.firstname_col_w != Some(new_w) {
                        overrides.firstname_col_w = Some(new_w);
                        changed = true;
                    }
                }
                ResizeHandle::GroupList { col } => {
                    if let Some(gl_id) =
                        imp.model.borrow().columns.get(col).map(|c| c.group_list_id)
                        && overrides.group_list_col_w.get(&gl_id).copied() != Some(new_w)
                    {
                        overrides.group_list_col_w.insert(gl_id, new_w);
                        changed = true;
                    }
                }
            }
        }

        if changed {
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
        let z = imp.zoom.get();
        let (vw, vh) = self.logical_viewport();
        let handle = imp.layout.borrow().hit_test_resize_handle(
            x / z,
            y / z,
            imp.scroll_x.get(),
            imp.scroll_y.get(),
            vw,
            vh,
            imp.frozen.get(),
        );
        if let Some(handle) = handle {
            imp.suppress_click.set(true);
            if n_press == 2 {
                imp.active_resize.set(None);
                imp.hovered_resize.set(None);
                self.set_cursor_from_name(None);
                {
                    let mut overrides = imp.width_overrides.borrow_mut();
                    match handle {
                        ResizeHandle::Surname => overrides.surname_col_w = None,
                        ResizeHandle::Firstname => overrides.firstname_col_w = None,
                        ResizeHandle::GroupList { col } => {
                            if let Some(gl_id) =
                                imp.model.borrow().columns.get(col).map(|c| c.group_list_id)
                            {
                                overrides.group_list_col_w.remove(&gl_id);
                            }
                        }
                    }
                }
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
                let clicked = {
                    let model = imp.model.borrow();
                    model
                        .rows
                        .get(row)
                        .and_then(|r| r.cells.get(col))
                        .and_then(|c| c.is_clickable().then_some((c.student_id, c.group_list_id)))
                };
                let Some((student_id, group_list_id)) = clicked else {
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
                    cb(
                        student_id,
                        group_list_id,
                        scale_rect_to_gdk(rect.x, rect.y, rect.width, rect.height, z),
                    );
                }
            }
            HitTarget::ColHeader { col } => {
                let group_list_id = imp.model.borrow().columns.get(col).map(|c| c.group_list_id);
                let Some(group_list_id) = group_list_id else {
                    return;
                };
                let Some(rect) = imp
                    .layout
                    .borrow()
                    .col_header_viewport_rect(col, sx, sy, vw, vh, frozen)
                else {
                    return;
                };
                if let Some(cb) = imp.on_header_clicked.borrow().as_ref() {
                    cb(
                        group_list_id,
                        scale_rect_to_gdk(rect.x, rect.y, rect.width, rect.height, z),
                    );
                }
            }
            HitTarget::CornerHeader => {
                let Some(rect) = imp
                    .layout
                    .borrow()
                    .corner_header_viewport_rect(sx, sy, vw, vh, frozen)
                else {
                    return;
                };
                if let Some(cb) = imp.on_corner_header_clicked.borrow().as_ref() {
                    cb(scale_rect_to_gdk(
                        rect.x,
                        rect.y,
                        rect.width,
                        rect.height,
                        z,
                    ));
                }
            }
            HitTarget::RowHeader { row } => {
                let student_id = imp.model.borrow().rows.get(row).map(|r| r.student_id);
                let Some(student_id) = student_id else {
                    return;
                };
                let Some(rect) = imp
                    .layout
                    .borrow()
                    .row_header_viewport_rect(row, sx, sy, vw, vh, frozen)
                else {
                    return;
                };
                if let Some(cb) = imp.on_row_header_clicked.borrow().as_ref() {
                    cb(
                        student_id,
                        scale_rect_to_gdk(rect.x, rect.y, rect.width, rect.height, z),
                    );
                }
            }
            HitTarget::None => {}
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
                .unwrap_or((imp.viewport_w.get() / 2.0, imp.viewport_h.get() / 2.0));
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
            HitTarget::Cell { row, col } => model.rows.get(row).and_then(|r| {
                r.cells
                    .get(col)
                    .zip(model.columns.get(col))
                    .map(|(cell, col_model)| {
                        cell.tooltip(&r.full_name, &col_model.name, col_model.is_associated)
                    })
            }),
            HitTarget::ColHeader { col } => model.columns.get(col).map(|c| c.header_tooltip()),
            HitTarget::RowHeader { row } => model.rows.get(row).map(|r| r.row_tooltip.clone()),
            HitTarget::CornerHeader => Some(format!(
                "Élèves\n{}\nCliquer pour ajouter ou importer des élèves",
                model.students_header_summary
            )),
            HitTarget::None => None,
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

        let model = imp.model.borrow();
        let layout = imp.layout.borrow();
        if model.columns.is_empty() || model.rows.is_empty() {
            return;
        }

        let z = imp.zoom.get();
        let vw = phys_vw / z;
        let vh = phys_vh / z;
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
            Some(OpenCoords::Cell(r, c)) => Some((r, c)),
            _ => None,
        };
        let open_row = match open_target {
            Some(OpenCoords::Cell(r, _)) | Some(OpenCoords::RowHeader(r)) => Some(r),
            _ => None,
        };
        let open_col = match open_target {
            Some(OpenCoords::Cell(_, c)) | Some(OpenCoords::ColHeader(c)) => Some(c),
            _ => None,
        };

        let hovered_row = match hovered {
            HitTarget::Cell { row, .. } | HitTarget::RowHeader { row } => Some(row),
            _ => None,
        };
        let hovered_col = match hovered {
            HitTarget::Cell { col, .. } | HitTarget::ColHeader { col } => Some(col),
            _ => None,
        };
        let active_row = hovered_row.or(open_row);
        let active_col = hovered_col.or(open_col);

        // Base canvas background (physical viewport)
        let pal = &model.palette;
        snapshot.append_color(
            &pal.background.to_rgba(1.0),
            &graphene::Rect::new(0.0, 0.0, phys_vw as f32, phys_vh as f32),
        );

        crate::editor::canvas_zoom::draw_scaled(snapshot, z, |snapshot| {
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
                snapshot, &model, &layout, &fonts, &vis_rows, &vis_cols, hovered, open_cell,
                active_row, active_col,
            );
            if !freeze_left {
                self.draw_left_columns(
                    snapshot,
                    &model,
                    &layout,
                    &fonts,
                    &vis_rows,
                    active_row,
                    hovered,
                    open_target,
                );
            }
            if !freeze_top {
                self.draw_top_headers(
                    snapshot,
                    &model,
                    &layout,
                    &fonts,
                    &vis_cols,
                    active_col,
                    hovered,
                    open_target,
                );
            }
            if !freeze_left && !freeze_top {
                self.draw_corner_header(snapshot, &model, &layout, &fonts, hovered, open_target);
            }
            snapshot.restore();
            snapshot.pop();

            // 2. Frozen left columns (Nom / Prénom)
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
                    active_row,
                    hovered,
                    open_target,
                );
                snapshot.restore();
                snapshot.pop();
            }

            // 3. Frozen top headers (Group lists)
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
                    active_col,
                    hovered,
                    open_target,
                );
                snapshot.restore();
                snapshot.pop();
            }

            // 4. Corner header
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
            let active_handle = imp.active_resize.get().map(|(h, _)| h);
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
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_resize_indicator(
        &self,
        snapshot: &gtk::Snapshot,
        layout: &OverviewLayout,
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
        let y_top = if freeze_top {
            0.0
        } else {
            (-scroll_y).max(0.0)
        };
        if visible_table_bot <= y_top {
            return;
        }

        let wx = match handle {
            ResizeHandle::Surname => {
                if freeze_left {
                    layout.surname_col_w
                } else {
                    layout.surname_col_w - scroll_x
                }
            }
            ResizeHandle::Firstname => {
                if freeze_left {
                    layout.frozen_left_w
                } else {
                    layout.frozen_left_w - scroll_x
                }
            }
            ResizeHandle::GroupList { col } => {
                let (Some(&cx), Some(&cw)) = (layout.col_x.get(col), layout.col_widths.get(col))
                else {
                    return;
                };
                let x = cx + cw - scroll_x;
                if x < eff_left || x > vw {
                    return;
                }
                x
            }
        };

        if wx < 0.0 || wx > vw {
            return;
        }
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

    #[allow(clippy::too_many_arguments)]
    fn draw_body(
        &self,
        snapshot: &gtk::Snapshot,
        model: &OverviewModel,
        layout: &OverviewLayout,
        fonts: &Fonts,
        vis_rows: &std::ops::Range<usize>,
        vis_cols: &std::ops::Range<usize>,
        hovered: HitTarget,
        open_cell: Option<(usize, usize)>,
        active_row: Option<usize>,
        active_col: Option<usize>,
    ) {
        if vis_rows.is_empty() || vis_cols.is_empty() {
            return;
        }

        let pal = &model.palette;
        let first_x = layout.col_x[vis_cols.start];
        let last_col = vis_cols.end - 1;
        let last_x = layout.col_x[last_col] + layout.col_widths[last_col];
        let top_y = layout.row_y(vis_rows.start);
        let bottom_y = layout.row_y(vis_rows.end - 1) + ROW_HEIGHT;

        // Cell fills, hatching, hover veil, and text
        for row_idx in vis_rows.clone() {
            let row = &model.rows[row_idx];
            let ry = layout.row_y(row_idx);
            let is_active_row = active_row == Some(row_idx);

            for col_idx in vis_cols.clone() {
                let cell = &row.cells[col_idx];
                let cx = layout.col_x[col_idx];
                let cw = layout.col_widths[col_idx];
                let rect = graphene::Rect::new(cx as f32, ry as f32, cw as f32, ROW_HEIGHT as f32);

                let bg = row.row_bg;
                snapshot.append_color(&bg.to_rgba(1.0), &rect);

                if matches!(cell.state, OverviewCellState::NotConcerned) {
                    draw_diagonal_hatching(snapshot, cx, ry, cw, ROW_HEIGHT, bg);
                } else if matches!(
                    cell.state,
                    OverviewCellState::Assigned {
                        is_concerned: false,
                        ..
                    }
                ) {
                    snapshot.append_color(&pal.warning.to_rgba(0.15), &rect);
                    snapshot.append_color(
                        &pal.warning.to_rgba(0.85),
                        &graphene::Rect::new(cx as f32, ry as f32, 3.0, ROW_HEIGHT as f32),
                    );
                }

                let is_active_col = active_col == Some(col_idx);
                if is_active_row {
                    snapshot.append_color(&pal.accent.to_rgba(0.08), &rect);
                }
                if is_active_col && !is_active_row {
                    snapshot.append_color(&pal.accent.to_rgba(0.045), &rect);
                }

                let is_open = open_cell == Some((row_idx, col_idx));
                let is_hovered_cell = hovered
                    == HitTarget::Cell {
                        row: row_idx,
                        col: col_idx,
                    }
                    && cell.is_clickable();
                if is_hovered_cell {
                    snapshot.append_color(&pal.accent.to_rgba(0.11), &rect);
                } else if is_open {
                    snapshot.append_color(&pal.accent.to_rgba(0.14), &rect);
                }

                let text = cell.text();
                if !text.is_empty() {
                    self.draw_text(
                        snapshot,
                        text,
                        &fonts.bold,
                        bg.contrasting_text(),
                        cx + CELL_H_PADDING,
                        ry,
                        (cw - CELL_H_PADDING * 2.0).max(1.0),
                        ROW_HEIGHT,
                        pango::Alignment::Center,
                    );
                }
            }
        }

        // Grid borders
        let cr = snapshot.append_cairo(&graphene::Rect::new(
            (first_x - 1.0) as f32,
            (top_y - 1.0) as f32,
            (last_x - first_x + 2.0) as f32,
            (bottom_y - top_y + 2.0) as f32,
        ));
        cr.set_line_width(1.0);

        // Horizontal borders
        for row_idx in vis_rows.clone() {
            let ry = layout.row_y(row_idx);
            let is_last = row_idx + 1 == model.rows.len();
            let color = if is_last {
                pal.border_strong
            } else {
                pal.border_light
            };
            let (r, g, b) = color.to_cairo();
            cr.set_source_rgb(r, g, b);
            cr.move_to(first_x, ry + ROW_HEIGHT - 0.5);
            cr.line_to(last_x, ry + ROW_HEIGHT - 0.5);
            let _ = cr.stroke();
        }

        // Vertical borders
        for col_idx in vis_cols.clone() {
            let cx = layout.col_x[col_idx];
            let cw = layout.col_widths[col_idx];
            if col_idx > 0 {
                let (r, g, b) = pal.border_light.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(cx + 0.5, top_y);
                cr.line_to(cx + 0.5, bottom_y);
                let _ = cr.stroke();
            }
            if col_idx + 1 == model.columns.len() {
                let (r, g, b) = pal.border_strong.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(cx + cw - 0.5, top_y);
                cr.line_to(cx + cw - 0.5, bottom_y);
                let _ = cr.stroke();
            }
        }

        // Hovered / open cell outline on top of grid lines
        for row_idx in vis_rows.clone() {
            let row = &model.rows[row_idx];
            let ry = layout.row_y(row_idx);
            for col_idx in vis_cols.clone() {
                let cell = &row.cells[col_idx];
                let is_open = open_cell == Some((row_idx, col_idx));
                let is_hovered_cell = hovered
                    == HitTarget::Cell {
                        row: row_idx,
                        col: col_idx,
                    }
                    && cell.is_clickable();
                if is_open || is_hovered_cell {
                    let cx = layout.col_x[col_idx];
                    let cw = layout.col_widths[col_idx];
                    let width = if is_open { 2.0 } else { 1.5 };
                    draw_cell_outline(snapshot, cx, ry, cw, ROW_HEIGHT, pal.accent, width);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_left_columns(
        &self,
        snapshot: &gtk::Snapshot,
        model: &OverviewModel,
        layout: &OverviewLayout,
        fonts: &Fonts,
        vis_rows: &std::ops::Range<usize>,
        active_row: Option<usize>,
        hovered: HitTarget,
        open_target: Option<OpenCoords>,
    ) {
        if vis_rows.is_empty() {
            return;
        }
        let pal = &model.palette;
        let top_y = layout.row_y(vis_rows.start);
        let bottom_y = layout.row_y(vis_rows.end - 1) + ROW_HEIGHT;
        let fx = layout.surname_col_w;

        for row_idx in vis_rows.clone() {
            let row = &model.rows[row_idx];
            let ry = layout.row_y(row_idx);
            let is_active = active_row == Some(row_idx);
            let is_hovered_row = hovered == HitTarget::RowHeader { row: row_idx };
            let is_open_row = open_target == Some(OpenCoords::RowHeader(row_idx));
            let bg = row.row_bg;

            let rect = graphene::Rect::new(
                0.0,
                ry as f32,
                layout.frozen_left_w as f32,
                ROW_HEIGHT as f32,
            );
            snapshot.append_color(&bg.to_rgba(1.0), &rect);
            if is_active {
                snapshot.append_color(&pal.accent.to_rgba(0.11), &rect);
                snapshot.append_color(
                    &pal.accent.to_rgba(0.9),
                    &graphene::Rect::new(0.0, ry as f32, 3.0, ROW_HEIGHT as f32),
                );
            }
            if is_hovered_row {
                snapshot.append_color(&pal.accent.to_rgba(0.07), &rect);
            } else if is_open_row {
                snapshot.append_color(&pal.accent.to_rgba(0.09), &rect);
            }

            let fg = if row.all_periods_excluded {
                bg.muted_text()
            } else {
                bg.contrasting_text()
            };
            self.draw_text(
                snapshot,
                &row.surname,
                &fonts.regular,
                fg,
                CELL_H_PADDING,
                ry,
                (layout.surname_col_w - CELL_H_PADDING * 2.0).max(1.0),
                ROW_HEIGHT,
                pango::Alignment::Left,
            );
            let full_firstname_w = (layout.firstname_col_w - CELL_H_PADDING * 2.0).max(1.0);
            if let Some(badge) = &row.presence_badge {
                let pill_text_w = self.measure_text_width(badge.label(), &fonts.badge_bold);
                let pill_w = pill_text_w + PRESENCE_PILL_H_PADDING * 2.0;
                let avail_firstname_w =
                    (layout.firstname_col_w - CELL_H_PADDING * 2.0 - pill_w - PRESENCE_PILL_GAP)
                        .max(0.0);
                if avail_firstname_w >= PRESENCE_PILL_MIN_FIRSTNAME_W {
                    self.draw_text(
                        snapshot,
                        &row.firstname,
                        &fonts.regular,
                        fg,
                        fx + CELL_H_PADDING,
                        ry,
                        avail_firstname_w,
                        ROW_HEIGHT,
                        pango::Alignment::Left,
                    );
                    let pill_x = fx + layout.firstname_col_w - CELL_H_PADDING - pill_w;
                    self.draw_presence_pill(
                        snapshot,
                        badge,
                        &fonts.badge_bold,
                        bg,
                        pill_x,
                        ry,
                        pill_w,
                        ROW_HEIGHT,
                    );
                } else {
                    self.draw_text(
                        snapshot,
                        &row.firstname,
                        &fonts.regular,
                        fg,
                        fx + CELL_H_PADDING,
                        ry,
                        full_firstname_w,
                        ROW_HEIGHT,
                        pango::Alignment::Left,
                    );
                }
            } else {
                self.draw_text(
                    snapshot,
                    &row.firstname,
                    &fonts.regular,
                    fg,
                    fx + CELL_H_PADDING,
                    ry,
                    full_firstname_w,
                    ROW_HEIGHT,
                    pango::Alignment::Left,
                );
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
            let ry = layout.row_y(row_idx);
            let is_last = row_idx + 1 == model.rows.len();
            let color = if is_last {
                pal.border_strong
            } else {
                pal.border_light
            };
            let (r, g, b) = color.to_cairo();
            cr.set_source_rgb(r, g, b);
            cr.move_to(0.0, ry + ROW_HEIGHT - 0.5);
            cr.line_to(layout.frozen_left_w, ry + ROW_HEIGHT - 0.5);
            let _ = cr.stroke();
        }

        let (r, g, b) = pal.border_light.to_cairo();
        cr.set_source_rgb(r, g, b);
        cr.move_to(fx + 0.5, top_y);
        cr.line_to(fx + 0.5, bottom_y);
        let _ = cr.stroke();

        let (r, g, b) = pal.border_strong.to_cairo();
        cr.set_source_rgb(r, g, b);
        cr.move_to(layout.frozen_left_w - 0.5, top_y);
        cr.line_to(layout.frozen_left_w - 0.5, bottom_y);
        let _ = cr.stroke();

        // Unified outline spanning BOTH Nom and Prénom on hover or open popover
        for row_idx in vis_rows.clone() {
            let is_open_row = open_target == Some(OpenCoords::RowHeader(row_idx));
            let is_hovered_row = hovered == HitTarget::RowHeader { row: row_idx };
            if is_open_row || is_hovered_row {
                let ry = layout.row_y(row_idx);
                let width = if is_open_row { 2.0 } else { 1.5 };
                draw_cell_outline(
                    snapshot,
                    0.0,
                    ry,
                    layout.frozen_left_w,
                    ROW_HEIGHT,
                    pal.accent,
                    width,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_top_headers(
        &self,
        snapshot: &gtk::Snapshot,
        model: &OverviewModel,
        layout: &OverviewLayout,
        fonts: &Fonts,
        vis_cols: &std::ops::Range<usize>,
        active_col: Option<usize>,
        hovered: HitTarget,
        open_target: Option<OpenCoords>,
    ) {
        if vis_cols.is_empty() {
            return;
        }
        let pal = &model.palette;
        let first_x = layout.col_x[vis_cols.start];
        let last_col = vis_cols.end - 1;
        let last_x = layout.col_x[last_col] + layout.col_widths[last_col];
        let bg = pal.header_bg;

        for col_idx in vis_cols.clone() {
            let col = &model.columns[col_idx];
            let cx = layout.col_x[col_idx];
            let cw = layout.col_widths[col_idx];
            let is_active = active_col == Some(col_idx);
            let is_hovered_header = hovered == HitTarget::ColHeader { col: col_idx };
            let is_open_header = open_target == Some(OpenCoords::ColHeader(col_idx));

            let rect = graphene::Rect::new(cx as f32, 0.0, cw as f32, layout.frozen_top_h as f32);
            snapshot.append_color(&bg.to_rgba(1.0), &rect);
            if is_active {
                snapshot.append_color(&pal.accent.to_rgba(0.12), &rect);
            }
            if is_hovered_header {
                snapshot.append_color(&pal.accent.to_rgba(0.08), &rect);
            } else if is_open_header {
                snapshot.append_color(&pal.accent.to_rgba(0.06), &rect);
            }

            // Subtle top accent bar.
            snapshot.append_color(
                &pal.accent.to_rgba(0.85),
                &graphene::Rect::new(cx as f32, 0.0, cw as f32, HEADER_TOP_STRIPE_H as f32),
            );

            let avail_w = (cw - CELL_H_PADDING * 2.0).max(1.0);
            let name_y = HEADER_TOP_STRIPE_H + 3.0;
            let status_y = name_y + HEADER_NAME_HEIGHT;
            self.draw_text(
                snapshot,
                &col.name,
                &fonts.bold,
                bg.contrasting_text(),
                cx + CELL_H_PADDING,
                name_y,
                avail_w,
                HEADER_NAME_HEIGHT,
                pango::Alignment::Center,
            );
            self.draw_text(
                snapshot,
                &col.status_label,
                &fonts.small,
                bg.muted_text(),
                cx + CELL_H_PADDING,
                status_y,
                avail_w,
                HEADER_STATUS_HEIGHT,
                pango::Alignment::Center,
            );

            if is_active {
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

        // Header borders
        let cr = snapshot.append_cairo(&graphene::Rect::new(
            (first_x - 1.0) as f32,
            0.0,
            (last_x - first_x + 2.0) as f32,
            (layout.frozen_top_h + 1.0) as f32,
        ));
        cr.set_line_width(1.0);

        let (r, g, b) = pal.border_strong.to_cairo();
        cr.set_source_rgb(r, g, b);
        cr.move_to(first_x, layout.frozen_top_h - 0.5);
        cr.line_to(last_x, layout.frozen_top_h - 0.5);
        let _ = cr.stroke();

        for col_idx in vis_cols.clone() {
            let cx = layout.col_x[col_idx];
            let cw = layout.col_widths[col_idx];
            if col_idx > 0 {
                let (r, g, b) = pal.border_light.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(cx + 0.5, 0.0);
                cr.line_to(cx + 0.5, layout.frozen_top_h);
                let _ = cr.stroke();
            }
            if col_idx + 1 == model.columns.len() {
                let (r, g, b) = pal.border_strong.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(cx + cw - 0.5, 0.0);
                cr.line_to(cx + cw - 0.5, layout.frozen_top_h);
                let _ = cr.stroke();
            }
        }

        // Focused / hovered column header outline on top of header borders
        for col_idx in vis_cols.clone() {
            let is_open_header = open_target == Some(OpenCoords::ColHeader(col_idx));
            let is_hovered_header = hovered == HitTarget::ColHeader { col: col_idx };
            if is_open_header || is_hovered_header {
                let cx = layout.col_x[col_idx];
                let cw = layout.col_widths[col_idx];
                let width = if is_open_header { 2.0 } else { 1.5 };
                draw_cell_outline(
                    snapshot,
                    cx,
                    0.0,
                    cw,
                    layout.frozen_top_h,
                    pal.accent,
                    width,
                );
            }
        }
    }

    fn draw_corner_header(
        &self,
        snapshot: &gtk::Snapshot,
        model: &OverviewModel,
        layout: &OverviewLayout,
        fonts: &Fonts,
        hovered: HitTarget,
        open_target: Option<OpenCoords>,
    ) {
        let pal = &model.palette;
        let bg = pal.header_bg;
        let is_hovered = hovered == HitTarget::CornerHeader;
        let is_open = open_target == Some(OpenCoords::CornerHeader);

        let rect = graphene::Rect::new(
            0.0,
            0.0,
            layout.frozen_left_w as f32,
            layout.frozen_top_h as f32,
        );
        snapshot.append_color(&bg.to_rgba(1.0), &rect);
        if is_hovered {
            snapshot.append_color(&pal.accent.to_rgba(0.11), &rect);
        } else if is_open {
            snapshot.append_color(&pal.accent.to_rgba(0.14), &rect);
        }

        let fg = bg.contrasting_text();
        let fx = layout.surname_col_w;

        self.draw_text(
            snapshot,
            "Nom",
            &fonts.bold,
            fg,
            CELL_H_PADDING,
            0.0,
            (layout.surname_col_w - CELL_H_PADDING * 2.0).max(1.0),
            layout.frozen_top_h,
            pango::Alignment::Left,
        );
        self.draw_text(
            snapshot,
            "Prénom",
            &fonts.bold,
            fg,
            fx + CELL_H_PADDING,
            0.0,
            (layout.firstname_col_w - CELL_H_PADDING * 2.0).max(1.0),
            layout.frozen_top_h,
            pango::Alignment::Left,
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
        cr.move_to(fx + 0.5, 0.0);
        cr.line_to(fx + 0.5, layout.frozen_top_h);
        let _ = cr.stroke();

        let (r, g, b) = pal.border_strong.to_cairo();
        cr.set_source_rgb(r, g, b);
        cr.move_to(0.0, layout.frozen_top_h - 0.5);
        cr.line_to(layout.frozen_left_w, layout.frozen_top_h - 0.5);
        cr.move_to(layout.frozen_left_w - 0.5, 0.0);
        cr.line_to(layout.frozen_left_w - 0.5, layout.frozen_top_h);
        let _ = cr.stroke();

        // Unified outline spanning BOTH Nom and Prénom header cells
        if is_open || is_hovered {
            let width = if is_open { 2.0 } else { 1.5 };
            draw_cell_outline(
                snapshot,
                0.0,
                0.0,
                layout.frozen_left_w,
                layout.frozen_top_h,
                pal.accent,
                width,
            );
        }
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

    #[allow(clippy::too_many_arguments)]
    fn draw_presence_pill(
        &self,
        snapshot: &gtk::Snapshot,
        badge: &StudentPresenceBadge,
        font: &pango::FontDescription,
        row_bg: Rgb,
        pill_x: f64,
        row_y: f64,
        pill_w: f64,
        row_h: f64,
    ) {
        let pango_layout = self.create_pango_layout(Some(badge.label()));
        pango_layout.set_font_description(Some(font));
        pango_layout.set_single_paragraph_mode(true);

        let (tw, th) = pango_layout.pixel_size();
        let pill_h = PRESENCE_PILL_HEIGHT.min(row_h - 6.0);
        let pill_y = row_y + (row_h - pill_h) / 2.0;

        let is_dark = row_bg.is_dark();
        let muted = row_bg.muted_text();
        let (tint, text_color, fill_alpha, border_alpha) = match badge {
            StudentPresenceBadge::Partial(_) => {
                if is_dark {
                    (Rgb::new(255, 163, 72), Rgb::new(255, 206, 148), 0.22, 0.36)
                } else {
                    (Rgb::new(230, 118, 0), Rgb::new(146, 68, 0), 0.16, 0.30)
                }
            }
            StudentPresenceBadge::None | StudentPresenceBadge::AbsentOnPeriod => {
                (muted, muted, 0.14, 0.22)
            }
        };

        draw_rounded_pill(
            snapshot,
            pill_x,
            pill_y,
            pill_w,
            pill_h,
            PRESENCE_PILL_RADIUS,
            tint,
            fill_alpha,
            border_alpha,
        );

        let tx = pill_x + (pill_w - tw as f64) / 2.0;
        let ty = pill_y + (pill_h - th as f64) / 2.0;
        snapshot.save();
        snapshot.translate(&graphene::Point::new(tx as f32, ty as f32));
        snapshot.append_layout(&pango_layout, &text_color.to_rgba(1.0));
        snapshot.restore();
    }
}

struct Fonts {
    regular: pango::FontDescription,
    bold: pango::FontDescription,
    small: pango::FontDescription,
    badge_bold: pango::FontDescription,
}

impl Fonts {
    fn from_base(base: pango::FontDescription) -> Self {
        let base_size = base.size();
        let small_size = ((base_size as f64) * 0.86).round() as i32;
        let badge_size = ((base_size as f64) * 0.78).round() as i32;

        let mut bold = base.clone();
        bold.set_weight(pango::Weight::Semibold);

        let mut small = base.clone();
        small.set_size(small_size);

        let mut badge_bold = base.clone();
        badge_bold.set_size(badge_size);
        badge_bold.set_weight(pango::Weight::Semibold);

        Self {
            regular: base,
            bold,
            small,
            badge_bold,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_rounded_pill(
    snapshot: &gtk::Snapshot,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    radius: f64,
    color: Rgb,
    fill_alpha: f64,
    border_alpha: f64,
) {
    let cr = snapshot.append_cairo(&graphene::Rect::new(
        (x - 1.0) as f32,
        (y - 1.0) as f32,
        (w + 2.0) as f32,
        (h + 2.0) as f32,
    ));
    let r = radius.min(w / 2.0).min(h / 2.0);
    let (cr_r, cr_g, cr_b) = color.to_cairo();

    let trace = |cr: &gtk::cairo::Context| {
        cr.new_sub_path();
        cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
        cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
        cr.arc(x + r, y + h - r, r, FRAC_PI_2, std::f64::consts::PI);
        cr.arc(x + r, y + r, r, std::f64::consts::PI, 3.0 * FRAC_PI_2);
        cr.close_path();
    };

    trace(&cr);
    cr.set_source_rgba(cr_r, cr_g, cr_b, fill_alpha);
    let _ = cr.fill();

    trace(&cr);
    cr.set_source_rgba(cr_r, cr_g, cr_b, border_alpha);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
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
