use std::cell::{Cell, RefCell};

use gtk::gdk;
use gtk::glib;
use gtk::graphene;
use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, Cast, EventControllerExt, GestureDragExt, GestureExt, GestureSingleExt,
    ObjectExt, PopoverExt, SnapshotExt, WidgetExt,
};
use gtk::subclass::prelude::*;
use relm4::{adw, gtk};

use super::info_layout::{
    InfoHitTarget, InfoLayout, InfoResizeHandle, InfoWidthHints, InfoWidthOverrides,
};
use super::info_model::StudentsInfoModel;
use super::students_canvas::{
    FREEZE_SHADOW_SIZE, Fonts, StudentsPalette, WHEEL_SCROLL_STEP_PX, draw_cell_outline,
    draw_checkmark, draw_horizontal_shadow, draw_vertical_shadow,
};
use super::students_layout::{
    CELL_H_PADDING, HEADER_NAME_HEIGHT, HEADER_STATUS_HEIGHT, HEADER_TOP_STRIPE_H, ROW_HEIGHT,
    USER_MAX_COL_W, USER_MIN_COL_W,
};
use crate::editor::canvas_zoom::{
    DEFAULT_ZOOM, clamp_zoom, scale_rect_to_gdk, scroll_after_zoom_1d, zoom_from_wheel,
};
use crate::editor::colloscope::Rgb;

type TargetClickCallback = Box<dyn Fn(InfoHitTarget, gdk::Rectangle)>;
type ScrolledCallback = Box<dyn Fn()>;
type ZoomChangedCallback = Box<dyn Fn(f64)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveCol {
    Email,
    Tel,
    Period(usize),
}

mod imp {
    use super::*;

    pub struct StudentsInfoCanvas {
        pub(super) model: RefCell<StudentsInfoModel>,
        pub(super) layout: RefCell<InfoLayout>,
        pub(super) width_hints: RefCell<InfoWidthHints>,
        pub(super) width_overrides: RefCell<InfoWidthOverrides>,
        pub(super) frozen: Cell<bool>,
        pub(super) scroll_x: Cell<f64>,
        pub(super) scroll_y: Cell<f64>,
        pub(super) viewport_w: Cell<f64>,
        pub(super) viewport_h: Cell<f64>,
        pub(super) zoom: Cell<f64>,
        pub(super) pinch_start_zoom: Cell<f64>,
        pub(super) last_pointer: Cell<Option<(f64, f64)>>,
        pub(super) hovered: Cell<InfoHitTarget>,
        pub(super) hovered_resize: Cell<Option<InfoResizeHandle>>,
        pub(super) active_resize: Cell<Option<(InfoResizeHandle, f64)>>,
        pub(super) suppress_click: Cell<bool>,
        pub(super) open_target: Cell<Option<InfoHitTarget>>,
        pub(super) hadj: gtk::Adjustment,
        pub(super) vadj: gtk::Adjustment,
        pub(super) syncing_adj: Cell<bool>,
        pub(super) on_target_clicked: RefCell<Option<TargetClickCallback>>,
        pub(super) on_scrolled: RefCell<Option<ScrolledCallback>>,
        pub(super) on_zoom_changed: RefCell<Option<ZoomChangedCallback>>,
        pub(super) style_handlers: RefCell<Vec<glib::SignalHandlerId>>,
    }

    impl Default for StudentsInfoCanvas {
        fn default() -> Self {
            Self {
                model: RefCell::new(StudentsInfoModel::default()),
                layout: RefCell::new(InfoLayout::default()),
                width_hints: RefCell::new(InfoWidthHints::default()),
                width_overrides: RefCell::new(InfoWidthOverrides::default()),
                frozen: Cell::new(true),
                scroll_x: Cell::new(0.0),
                scroll_y: Cell::new(0.0),
                viewport_w: Cell::new(0.0),
                viewport_h: Cell::new(0.0),
                zoom: Cell::new(DEFAULT_ZOOM),
                pinch_start_zoom: Cell::new(DEFAULT_ZOOM),
                last_pointer: Cell::new(None),
                hovered: Cell::new(InfoHitTarget::None),
                hovered_resize: Cell::new(None),
                active_resize: Cell::new(None),
                suppress_click: Cell::new(false),
                open_target: Cell::new(None),
                hadj: gtk::Adjustment::new(0.0, 0.0, 0.0, 48.0, 200.0, 0.0),
                vadj: gtk::Adjustment::new(0.0, 0.0, 0.0, ROW_HEIGHT, 160.0, 0.0),
                syncing_adj: Cell::new(false),
                on_target_clicked: RefCell::new(None),
                on_scrolled: RefCell::new(None),
                on_zoom_changed: RefCell::new(None),
                style_handlers: RefCell::new(Vec::new()),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for StudentsInfoCanvas {
        const NAME: &'static str = "CollomatiqueStudentsInfoCanvas";
        type Type = super::StudentsInfoCanvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for StudentsInfoCanvas {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_hexpand(true);
            obj.set_vexpand(true);
            obj.set_focusable(true);
            obj.set_overflow(gtk::Overflow::Hidden);
            obj.set_has_tooltip(true);

            // Redraw when Adwaita light/dark or accent color changes.
            let style_manager = adw::StyleManager::default();
            {
                let obj_weak = obj.downgrade();
                let h1 = style_manager.connect_dark_notify(move |_| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.queue_draw();
                    }
                });
                let obj_weak = obj.downgrade();
                let h2 = style_manager.connect_accent_color_notify(move |_| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.queue_draw();
                    }
                });
                let mut handlers = self.style_handlers.borrow_mut();
                handlers.push(h1);
                handlers.push(h2);
            }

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

            // Click gesture: double-click divider reset & target clicks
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

            // Zoom gesture: touchpad / touchscreen pinch-to-zoom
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
                        let next_zoom = imp.pinch_start_zoom.get() * scale;
                        let (ax, ay) = gesture
                            .bounding_box_center()
                            .unwrap_or((imp.viewport_w.get() * 0.5, imp.viewport_h.get() * 0.5));
                        obj.set_zoom_at(next_zoom, ax, ay, true);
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
            let style_manager = adw::StyleManager::default();
            for handler in self.style_handlers.borrow_mut().drain(..) {
                style_manager.disconnect(handler);
            }
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for StudentsInfoCanvas {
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

            let (lvw, lvh) = self.obj().logical_viewport();
            let (clamped_x, clamped_y) = {
                let layout = self.layout.borrow();
                layout.clamp_scroll(self.scroll_x.get(), self.scroll_y.get(), lvw, lvh)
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
    pub struct StudentsInfoCanvas(ObjectSubclass<imp::StudentsInfoCanvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for StudentsInfoCanvas {
    fn default() -> Self {
        Self::new()
    }
}

impl StudentsInfoCanvas {
    pub fn new() -> Self {
        glib::Object::new()
    }

    pub fn hadjustment(&self) -> gtk::Adjustment {
        self.imp().hadj.clone()
    }

    pub fn vadjustment(&self) -> gtk::Adjustment {
        self.imp().vadj.clone()
    }

    pub(super) fn set_on_target_clicked<F>(&self, f: F)
    where
        F: Fn(InfoHitTarget, gdk::Rectangle) + 'static,
    {
        *self.imp().on_target_clicked.borrow_mut() = Some(Box::new(f));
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
        let anchor_x = imp.viewport_w.get() * 0.5;
        let anchor_y = imp.viewport_h.get() * 0.5;
        self.set_zoom_at(zoom, anchor_x, anchor_y, false);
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
        if (new_zoom - old_zoom).abs() < 1e-6 {
            return;
        }

        let phys_vw = imp.viewport_w.get();
        let phys_vh = imp.viewport_h.get();
        let old_lvw = phys_vw / old_zoom;
        let old_lvh = phys_vh / old_zoom;
        let new_lvw = phys_vw / new_zoom;
        let new_lvh = phys_vh / new_zoom;

        let frozen = imp.frozen.get();
        let (clamped_x, clamped_y) = {
            let layout = imp.layout.borrow();
            let frozen_left = if layout.effective_freeze_left(old_lvw, frozen) {
                layout.frozen_left_w
            } else {
                0.0
            };
            let frozen_top = if layout.effective_freeze_top(old_lvh, frozen) {
                layout.frozen_top_h
            } else {
                0.0
            };
            let next_x = scroll_after_zoom_1d(
                imp.scroll_x.get(),
                old_zoom,
                new_zoom,
                anchor_x,
                frozen_left,
            );
            let next_y =
                scroll_after_zoom_1d(imp.scroll_y.get(), old_zoom, new_zoom, anchor_y, frozen_top);
            layout.clamp_scroll(next_x, next_y, new_lvw, new_lvh)
        };

        imp.zoom.set(new_zoom);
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
        let layout = InfoLayout::compute(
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

    pub(super) fn set_model(&self, model: StudentsInfoModel) {
        let hints = self.measure_width_hints(&model);

        let imp = self.imp();
        *imp.width_hints.borrow_mut() = hints;
        *imp.model.borrow_mut() = model;

        if imp.active_resize.get().is_none() {
            imp.hovered.set(InfoHitTarget::None);
            imp.hovered_resize.set(None);
            self.set_cursor_from_name(None);
        }

        self.recompute_layout();
    }

    pub fn set_frozen(&self, frozen: bool) {
        let imp = self.imp();
        if imp.frozen.get() != frozen {
            imp.frozen.set(frozen);
            imp.hovered.set(InfoHitTarget::None);
            if imp.active_resize.get().is_none() {
                imp.hovered_resize.set(None);
                self.set_cursor_from_name(None);
            }
            self.queue_draw();
        }
    }

    pub(super) fn set_open_target(&self, target: Option<InfoHitTarget>) {
        let imp = self.imp();
        if imp.open_target.get() != target {
            imp.open_target.set(target);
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

    fn measure_width_hints(&self, model: &StudentsInfoModel) -> InfoWidthHints {
        let fonts = Fonts::from_base(self.base_font());

        let mut max_surname_w = self.measure_text_width("Nom", &fonts.bold);
        let mut max_firstname_w = self.measure_text_width("Prénom", &fonts.bold);
        let mut max_email_w = self.measure_text_width("E-mail", &fonts.bold);
        let mut max_tel_w = self.measure_text_width("Téléphone", &fonts.bold);

        for row in &model.students {
            max_surname_w =
                max_surname_w.max(self.measure_text_width(&row.surname, &fonts.regular));
            max_firstname_w =
                max_firstname_w.max(self.measure_text_width(&row.firstname, &fonts.regular));
            if let Some(email) = &row.email {
                max_email_w = max_email_w.max(self.measure_text_width(email, &fonts.regular));
            }
            if let Some(tel) = &row.tel {
                max_tel_w = max_tel_w.max(self.measure_text_width(tel, &fonts.regular));
            }
        }

        let mut period_content_w = Vec::with_capacity(model.periods.len());
        for period in &model.periods {
            let title_w = self.measure_text_width(&period.full_title, &fonts.bold);
            let sub_w = self
                .measure_text_width(&period.subtitle, &fonts.small)
                .min(120.0);
            period_content_w.push(title_w.max(sub_w));
        }

        InfoWidthHints {
            max_surname_w,
            max_firstname_w,
            max_email_w,
            max_tel_w,
            period_content_w,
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
                imp.hovered_resize.get() != resize || imp.hovered.get() != InfoHitTarget::None;
            imp.hovered_resize.set(resize);
            imp.hovered.set(InfoHitTarget::None);
            self.set_cursor_from_name(Some("col-resize"));
            if changed {
                self.queue_draw();
            }
            return;
        }

        let had_resize = imp.hovered_resize.replace(None).is_some();
        let target = imp.layout.borrow().hit_test(lx, ly, sx, sy, vw, vh, frozen);
        let is_clickable = !matches!(target, InfoHitTarget::None);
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
        let changed = imp.hovered.replace(InfoHitTarget::None) != InfoHitTarget::None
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
                InfoResizeHandle::Surname => layout.surname_col_w,
                InfoResizeHandle::Firstname => layout.firstname_col_w,
                InfoResizeHandle::Email => layout.email_col_w,
                InfoResizeHandle::Tel => layout.tel_col_w,
                InfoResizeHandle::Period { col } => match layout.period_col_widths.get(col) {
                    Some(&w) => w,
                    None => return,
                },
            }
        };

        imp.active_resize.set(Some((handle, start_width)));
        imp.hovered_resize.set(Some(handle));
        imp.hovered.set(InfoHitTarget::None);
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
                InfoResizeHandle::Surname => {
                    if overrides.surname_col_w != Some(new_w) {
                        overrides.surname_col_w = Some(new_w);
                        changed = true;
                    }
                }
                InfoResizeHandle::Firstname => {
                    if overrides.firstname_col_w != Some(new_w) {
                        overrides.firstname_col_w = Some(new_w);
                        changed = true;
                    }
                }
                InfoResizeHandle::Email => {
                    if overrides.email_col_w != Some(new_w) {
                        overrides.email_col_w = Some(new_w);
                        changed = true;
                    }
                }
                InfoResizeHandle::Tel => {
                    if overrides.tel_col_w != Some(new_w) {
                        overrides.tel_col_w = Some(new_w);
                        changed = true;
                    }
                }
                InfoResizeHandle::Period { col } => {
                    if let Some(period_id) =
                        imp.model.borrow().periods.get(col).map(|p| p.period_id)
                        && overrides.period_col_w.get(&period_id).copied() != Some(new_w)
                    {
                        overrides.period_col_w.insert(period_id, new_w);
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
                        InfoResizeHandle::Surname => overrides.surname_col_w = None,
                        InfoResizeHandle::Firstname => overrides.firstname_col_w = None,
                        InfoResizeHandle::Email => overrides.email_col_w = None,
                        InfoResizeHandle::Tel => overrides.tel_col_w = None,
                        InfoResizeHandle::Period { col } => {
                            if let Some(period_id) =
                                imp.model.borrow().periods.get(col).map(|p| p.period_id)
                            {
                                overrides.period_col_w.remove(&period_id);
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
        if matches!(target, InfoHitTarget::None) {
            return;
        }
        let Some(rect) = imp
            .layout
            .borrow()
            .target_viewport_rect(target, sx, sy, vw, vh, frozen)
        else {
            return;
        };
        if let Some(cb) = imp.on_target_clicked.borrow().as_ref() {
            cb(
                target,
                scale_rect_to_gdk(rect.x, rect.y, rect.width, rect.height, z),
            );
        }
    }

    fn handle_scroll(
        &self,
        ctrl: &gtk::EventControllerScroll,
        dx: f64,
        dy: f64,
    ) -> glib::Propagation {
        let state = ctrl.current_event_state();
        if state.contains(gdk::ModifierType::CONTROL_MASK) {
            let imp = self.imp();
            let next_zoom = zoom_from_wheel(imp.zoom.get(), ctrl, dy);
            let (ax, ay) = imp
                .last_pointer
                .get()
                .unwrap_or((imp.viewport_w.get() * 0.5, imp.viewport_h.get() * 0.5));
            self.set_zoom_at(next_zoom, ax, ay, true);
            return glib::Propagation::Stop;
        }

        let imp = self.imp();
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
            InfoHitTarget::None => None,
            InfoHitTarget::StudentsHeader => Some(format!(
                "Élèves\n{}\nCliquer pour ajouter ou importer des élèves",
                model.students_header_summary()
            )),
            InfoHitTarget::StudentRow(student_id) => model
                .find_student(student_id)
                .map(|r| model.students[r].row_tooltip.clone()),
            InfoHitTarget::EmailCell(student_id) => model
                .find_student(student_id)
                .map(|r| model.email_cell_tooltip(r)),
            InfoHitTarget::TelCell(student_id) => model
                .find_student(student_id)
                .map(|r| model.tel_cell_tooltip(r)),
            InfoHitTarget::PeriodHeader(period_id) => model
                .find_period(period_id)
                .map(|p| model.periods[p].header_tooltip.clone()),
            InfoHitTarget::PeriodCell(student_id, period_id) => {
                match (model.find_student(student_id), model.find_period(period_id)) {
                    (Some(r), Some(p)) => Some(model.period_cell_tooltip(r, p)),
                    _ => None,
                }
            }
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
        if model.students.is_empty() {
            return;
        }

        let pal = StudentsPalette::from_style_manager();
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

        let row_from_target = |t: InfoHitTarget| match t {
            InfoHitTarget::StudentRow(st)
            | InfoHitTarget::EmailCell(st)
            | InfoHitTarget::TelCell(st)
            | InfoHitTarget::PeriodCell(st, _) => model.find_student(st),
            _ => None,
        };
        let col_from_target = |t: InfoHitTarget| match t {
            InfoHitTarget::EmailCell(_) => Some(ActiveCol::Email),
            InfoHitTarget::TelCell(_) => Some(ActiveCol::Tel),
            InfoHitTarget::PeriodHeader(pid) | InfoHitTarget::PeriodCell(_, pid) => {
                model.find_period(pid).map(ActiveCol::Period)
            }
            _ => None,
        };

        let active_row = row_from_target(hovered).or_else(|| open_target.and_then(row_from_target));
        let active_col = col_from_target(hovered).or_else(|| open_target.and_then(col_from_target));

        // Base canvas background
        snapshot.append_color(
            &pal.background.to_rgba(1.0),
            &graphene::Rect::new(0.0, 0.0, phys_vw as f32, phys_vh as f32),
        );

        crate::editor::canvas_zoom::draw_scaled(snapshot, z, |snapshot| {
            let fonts = Fonts::from_base(self.base_font());
            let vis_period_cols = layout.visible_period_col_range(scroll_x, vw, freeze_left);
            let vis_rows = layout.visible_rows(scroll_y, vh, freeze_top);

            // 1. Body pane (cells, plus unfrozen headers if applicable)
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
                &pal,
                &fonts,
                &vis_rows,
                &vis_period_cols,
                hovered,
                open_target,
                active_row,
                active_col,
            );
            if !freeze_left {
                self.draw_left_columns(
                    snapshot,
                    &model,
                    &layout,
                    &pal,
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
                    &pal,
                    &fonts,
                    &vis_period_cols,
                    active_col,
                    hovered,
                    open_target,
                );
            }
            if !freeze_left && !freeze_top {
                self.draw_corner_header(snapshot, &layout, &pal, &fonts, hovered, open_target);
            }
            snapshot.restore();
            snapshot.pop();

            // 2. Frozen left columns (Nom | Prénom)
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
                    &pal,
                    &fonts,
                    &vis_rows,
                    active_row,
                    hovered,
                    open_target,
                );
                snapshot.restore();
                snapshot.pop();
            }

            // 3. Frozen top headers (E-mail | Téléphone | Période 1 | Période 2 | ...)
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
                    &pal,
                    &fonts,
                    &vis_period_cols,
                    active_col,
                    hovered,
                    open_target,
                );
                snapshot.restore();
                snapshot.pop();
            }

            // 4. Corner header (Nom | Prénom header, unified StudentsHeader target)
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
                self.draw_corner_header(snapshot, &layout, &pal, &fonts, hovered, open_target);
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
        layout: &InfoLayout,
        accent: Rgb,
        handle: InfoResizeHandle,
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
            InfoResizeHandle::Surname => {
                if freeze_left {
                    layout.surname_col_w
                } else {
                    layout.surname_col_w - scroll_x
                }
            }
            InfoResizeHandle::Firstname => {
                if freeze_left {
                    layout.frozen_left_w
                } else {
                    layout.frozen_left_w - scroll_x
                }
            }
            InfoResizeHandle::Email => {
                let x = layout.email_col_x + layout.email_col_w - scroll_x;
                if x < eff_left || x > vw {
                    return;
                }
                x
            }
            InfoResizeHandle::Tel => {
                let x = layout.tel_col_x + layout.tel_col_w - scroll_x;
                if x < eff_left || x > vw {
                    return;
                }
                x
            }
            InfoResizeHandle::Period { col } => {
                let (Some(&cx), Some(&cw)) = (
                    layout.period_col_x.get(col),
                    layout.period_col_widths.get(col),
                ) else {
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
        model: &StudentsInfoModel,
        layout: &InfoLayout,
        pal: &StudentsPalette,
        fonts: &Fonts,
        vis_rows: &std::ops::Range<usize>,
        vis_period_cols: &std::ops::Range<usize>,
        hovered: InfoHitTarget,
        open_target: Option<InfoHitTarget>,
        active_row: Option<usize>,
        active_col: Option<ActiveCol>,
    ) {
        if vis_rows.is_empty() {
            return;
        }

        let first_x = layout.email_col_x;
        let last_x = layout.total_width;
        let top_y = layout.row_y(vis_rows.start);
        let bottom_y = layout.row_y(vis_rows.end - 1) + ROW_HEIGHT;

        for row_idx in vis_rows.clone() {
            let row = &model.students[row_idx];
            let ry = layout.row_y(row_idx);
            let row_bg = if row_idx % 2 == 0 {
                pal.stripe
            } else {
                pal.background
            };
            let is_active_row = active_row == Some(row_idx);

            // E-mail cell
            {
                let cx = layout.email_col_x;
                let cw = layout.email_col_w;
                let rect = graphene::Rect::new(cx as f32, ry as f32, cw as f32, ROW_HEIGHT as f32);
                snapshot.append_color(&row_bg.to_rgba(1.0), &rect);
                if is_active_row {
                    snapshot.append_color(&pal.accent.to_rgba(0.06), &rect);
                } else if active_col == Some(ActiveCol::Email) {
                    snapshot.append_color(&pal.accent.to_rgba(0.04), &rect);
                }
                let cell_target = InfoHitTarget::EmailCell(row.student_id);
                if hovered == cell_target {
                    snapshot.append_color(&pal.accent.to_rgba(0.11), &rect);
                } else if open_target == Some(cell_target) {
                    snapshot.append_color(&pal.accent.to_rgba(0.14), &rect);
                }
                if let Some(email) = &row.email {
                    self.draw_text(
                        snapshot,
                        email,
                        &fonts.regular,
                        pal.text,
                        cx + CELL_H_PADDING,
                        ry,
                        (cw - CELL_H_PADDING * 2.0).max(1.0),
                        ROW_HEIGHT,
                        pango::Alignment::Left,
                    );
                }
            }

            // Téléphone cell
            {
                let cx = layout.tel_col_x;
                let cw = layout.tel_col_w;
                let rect = graphene::Rect::new(cx as f32, ry as f32, cw as f32, ROW_HEIGHT as f32);
                snapshot.append_color(&row_bg.to_rgba(1.0), &rect);
                if is_active_row {
                    snapshot.append_color(&pal.accent.to_rgba(0.06), &rect);
                } else if active_col == Some(ActiveCol::Tel) {
                    snapshot.append_color(&pal.accent.to_rgba(0.04), &rect);
                }
                let cell_target = InfoHitTarget::TelCell(row.student_id);
                if hovered == cell_target {
                    snapshot.append_color(&pal.accent.to_rgba(0.11), &rect);
                } else if open_target == Some(cell_target) {
                    snapshot.append_color(&pal.accent.to_rgba(0.14), &rect);
                }
                if let Some(tel) = &row.tel {
                    self.draw_text(
                        snapshot,
                        tel,
                        &fonts.regular,
                        pal.text,
                        cx + CELL_H_PADDING,
                        ry,
                        (cw - CELL_H_PADDING * 2.0).max(1.0),
                        ROW_HEIGHT,
                        pango::Alignment::Left,
                    );
                }
            }

            // Period presence cells
            for col_idx in vis_period_cols.clone() {
                let period = &model.periods[col_idx];
                let present = row.period_present.get(col_idx).copied().unwrap_or(false);
                let cx = layout.period_col_x[col_idx];
                let cw = layout.period_col_widths[col_idx];
                let rect = graphene::Rect::new(cx as f32, ry as f32, cw as f32, ROW_HEIGHT as f32);

                snapshot.append_color(&row_bg.to_rgba(1.0), &rect);
                if present {
                    let tint_alpha = if pal.is_dark { 0.16 } else { 0.10 };
                    snapshot.append_color(&pal.accent.to_rgba(tint_alpha), &rect);
                }

                if is_active_row {
                    snapshot.append_color(&pal.accent.to_rgba(0.06), &rect);
                } else if active_col == Some(ActiveCol::Period(col_idx)) {
                    snapshot.append_color(&pal.accent.to_rgba(0.04), &rect);
                }

                let cell_target = InfoHitTarget::PeriodCell(row.student_id, period.period_id);
                if hovered == cell_target {
                    snapshot.append_color(&pal.accent.to_rgba(0.11), &rect);
                } else if open_target == Some(cell_target) {
                    snapshot.append_color(&pal.accent.to_rgba(0.14), &rect);
                }

                if present {
                    draw_checkmark(snapshot, cx, ry, cw, ROW_HEIGHT, pal.check_fg);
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

        for row_idx in vis_rows.clone() {
            let ry = layout.row_y(row_idx);
            let is_last = row_idx + 1 == model.students.len();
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

        // Divider between E-mail and Téléphone
        {
            let (r, g, b) = pal.border_light.to_cairo();
            cr.set_source_rgb(r, g, b);
            cr.move_to(layout.tel_col_x + 0.5, top_y);
            cr.line_to(layout.tel_col_x + 0.5, bottom_y);
            let _ = cr.stroke();
        }

        // Stronger divider after Téléphone (separates coordinates from periods, or ends table)
        {
            let tel_right = layout.tel_col_x + layout.tel_col_w;
            let (r, g, b) = pal.border_strong.to_cairo();
            cr.set_source_rgb(r, g, b);
            cr.move_to(tel_right - 0.5, top_y);
            cr.line_to(tel_right - 0.5, bottom_y);
            let _ = cr.stroke();
        }

        // Period column vertical borders
        for col_idx in vis_period_cols.clone() {
            let cx = layout.period_col_x[col_idx];
            let cw = layout.period_col_widths[col_idx];
            if col_idx > 0 {
                let (r, g, b) = pal.border_light.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(cx + 0.5, top_y);
                cr.line_to(cx + 0.5, bottom_y);
                let _ = cr.stroke();
            }
            if col_idx + 1 == model.periods.len() {
                let (r, g, b) = pal.border_strong.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(cx + cw - 0.5, top_y);
                cr.line_to(cx + cw - 0.5, bottom_y);
                let _ = cr.stroke();
            }
        }

        // Hovered / open cell outlines on top of grid lines
        for row_idx in vis_rows.clone() {
            let row = &model.students[row_idx];
            let ry = layout.row_y(row_idx);

            let email_target = InfoHitTarget::EmailCell(row.student_id);
            let email_open = open_target == Some(email_target);
            if email_open || hovered == email_target {
                let width = if email_open { 2.0 } else { 1.5 };
                draw_cell_outline(
                    snapshot,
                    layout.email_col_x,
                    ry,
                    layout.email_col_w,
                    ROW_HEIGHT,
                    pal.accent,
                    width,
                );
            }

            let tel_target = InfoHitTarget::TelCell(row.student_id);
            let tel_open = open_target == Some(tel_target);
            if tel_open || hovered == tel_target {
                let width = if tel_open { 2.0 } else { 1.5 };
                draw_cell_outline(
                    snapshot,
                    layout.tel_col_x,
                    ry,
                    layout.tel_col_w,
                    ROW_HEIGHT,
                    pal.accent,
                    width,
                );
            }

            for col_idx in vis_period_cols.clone() {
                let period = &model.periods[col_idx];
                let cell_target = InfoHitTarget::PeriodCell(row.student_id, period.period_id);
                let is_open = open_target == Some(cell_target);
                if is_open || hovered == cell_target {
                    let cx = layout.period_col_x[col_idx];
                    let cw = layout.period_col_widths[col_idx];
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
        model: &StudentsInfoModel,
        layout: &InfoLayout,
        pal: &StudentsPalette,
        fonts: &Fonts,
        vis_rows: &std::ops::Range<usize>,
        active_row: Option<usize>,
        hovered: InfoHitTarget,
        open_target: Option<InfoHitTarget>,
    ) {
        if vis_rows.is_empty() {
            return;
        }
        let top_y = layout.row_y(vis_rows.start);
        let bottom_y = layout.row_y(vis_rows.end - 1) + ROW_HEIGHT;
        let fx = layout.surname_col_w;

        for row_idx in vis_rows.clone() {
            let row = &model.students[row_idx];
            let ry = layout.row_y(row_idx);
            let row_bg = if row_idx % 2 == 0 {
                pal.stripe
            } else {
                pal.background
            };
            let row_target = InfoHitTarget::StudentRow(row.student_id);
            let is_hovered_row = hovered == row_target;
            let is_open_row = open_target == Some(row_target);
            let is_active = active_row == Some(row_idx);

            let rect = graphene::Rect::new(
                0.0,
                ry as f32,
                layout.frozen_left_w as f32,
                ROW_HEIGHT as f32,
            );
            snapshot.append_color(&row_bg.to_rgba(1.0), &rect);
            if is_active {
                snapshot.append_color(&pal.accent.to_rgba(0.10), &rect);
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
                pal.muted_text
            } else {
                pal.text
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
            self.draw_text(
                snapshot,
                &row.firstname,
                &fonts.regular,
                fg,
                fx + CELL_H_PADDING,
                ry,
                (layout.firstname_col_w - CELL_H_PADDING * 2.0).max(1.0),
                ROW_HEIGHT,
                pango::Alignment::Left,
            );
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
            let is_last = row_idx + 1 == model.students.len();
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
            let row = &model.students[row_idx];
            let row_target = InfoHitTarget::StudentRow(row.student_id);
            let is_open_row = open_target == Some(row_target);
            let is_hovered_row = hovered == row_target;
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
        model: &StudentsInfoModel,
        layout: &InfoLayout,
        pal: &StudentsPalette,
        fonts: &Fonts,
        vis_period_cols: &std::ops::Range<usize>,
        active_col: Option<ActiveCol>,
        hovered: InfoHitTarget,
        open_target: Option<InfoHitTarget>,
    ) {
        let first_x = layout.email_col_x;
        let last_x = layout.total_width;
        let bg = pal.header_bg;
        let name_y = HEADER_TOP_STRIPE_H + 3.0;
        let status_y = name_y + HEADER_NAME_HEIGHT;

        // Non-clickable contact headers: E-mail & Téléphone
        let contact_headers = [
            (
                layout.email_col_x,
                layout.email_col_w,
                "E-mail",
                model.email_header_summary(),
                ActiveCol::Email,
            ),
            (
                layout.tel_col_x,
                layout.tel_col_w,
                "Téléphone",
                model.tel_header_summary(),
                ActiveCol::Tel,
            ),
        ];

        for (cx, cw, title, summary, col_tag) in contact_headers {
            let is_active = active_col == Some(col_tag);
            let rect = graphene::Rect::new(cx as f32, 0.0, cw as f32, layout.frozen_top_h as f32);
            snapshot.append_color(&bg.to_rgba(1.0), &rect);
            if is_active {
                snapshot.append_color(&pal.accent.to_rgba(0.10), &rect);
            }

            snapshot.append_color(
                &pal.muted_text.to_rgba(0.30),
                &graphene::Rect::new(cx as f32, 0.0, cw as f32, HEADER_TOP_STRIPE_H as f32),
            );

            let avail_w = (cw - CELL_H_PADDING * 2.0).max(1.0);
            self.draw_text(
                snapshot,
                title,
                &fonts.bold,
                pal.text,
                cx + CELL_H_PADDING,
                name_y,
                avail_w,
                HEADER_NAME_HEIGHT,
                pango::Alignment::Left,
            );
            if !summary.is_empty() {
                self.draw_text(
                    snapshot,
                    &summary,
                    &fonts.small,
                    pal.muted_text,
                    cx + CELL_H_PADDING,
                    status_y,
                    avail_w,
                    HEADER_STATUS_HEIGHT,
                    pango::Alignment::Left,
                );
            }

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

        // Clickable period headers: Période 1, Période 2, ...
        for col_idx in vis_period_cols.clone() {
            let period = &model.periods[col_idx];
            let cx = layout.period_col_x[col_idx];
            let cw = layout.period_col_widths[col_idx];
            let header_target = InfoHitTarget::PeriodHeader(period.period_id);
            let is_active = active_col == Some(ActiveCol::Period(col_idx));
            let is_hovered_header = hovered == header_target;
            let is_open_header = open_target == Some(header_target);

            let rect = graphene::Rect::new(cx as f32, 0.0, cw as f32, layout.frozen_top_h as f32);
            snapshot.append_color(&bg.to_rgba(1.0), &rect);
            if is_active {
                snapshot.append_color(&pal.accent.to_rgba(0.10), &rect);
            }
            if is_hovered_header {
                snapshot.append_color(&pal.accent.to_rgba(0.08), &rect);
            } else if is_open_header {
                snapshot.append_color(&pal.accent.to_rgba(0.09), &rect);
            }

            snapshot.append_color(
                &pal.accent.to_rgba(0.85),
                &graphene::Rect::new(cx as f32, 0.0, cw as f32, HEADER_TOP_STRIPE_H as f32),
            );

            let avail_w = (cw - CELL_H_PADDING * 2.0).max(1.0);
            self.draw_text(
                snapshot,
                &period.full_title,
                &fonts.bold,
                pal.text,
                cx + CELL_H_PADDING,
                name_y,
                avail_w,
                HEADER_NAME_HEIGHT,
                pango::Alignment::Center,
            );
            if !period.subtitle.is_empty() {
                self.draw_text(
                    snapshot,
                    &period.subtitle,
                    &fonts.small,
                    pal.muted_text,
                    cx + CELL_H_PADDING,
                    status_y,
                    avail_w,
                    HEADER_STATUS_HEIGHT,
                    pango::Alignment::Center,
                );
            }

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

        // Divider between E-mail and Téléphone
        {
            let (r, g, b) = pal.border_light.to_cairo();
            cr.set_source_rgb(r, g, b);
            cr.move_to(layout.tel_col_x + 0.5, 0.0);
            cr.line_to(layout.tel_col_x + 0.5, layout.frozen_top_h);
            let _ = cr.stroke();
        }

        // Stronger divider after Téléphone
        {
            let tel_right = layout.tel_col_x + layout.tel_col_w;
            let (r, g, b) = pal.border_strong.to_cairo();
            cr.set_source_rgb(r, g, b);
            cr.move_to(tel_right - 0.5, 0.0);
            cr.line_to(tel_right - 0.5, layout.frozen_top_h);
            let _ = cr.stroke();
        }

        for col_idx in vis_period_cols.clone() {
            let cx = layout.period_col_x[col_idx];
            let cw = layout.period_col_widths[col_idx];
            if col_idx > 0 {
                let (r, g, b) = pal.border_light.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(cx + 0.5, 0.0);
                cr.line_to(cx + 0.5, layout.frozen_top_h);
                let _ = cr.stroke();
            }
            if col_idx + 1 == model.periods.len() {
                let (r, g, b) = pal.border_strong.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(cx + cw - 0.5, 0.0);
                cr.line_to(cx + cw - 0.5, layout.frozen_top_h);
                let _ = cr.stroke();
            }
        }

        // Focused / hovered period header outline on top of header borders
        for col_idx in vis_period_cols.clone() {
            let period = &model.periods[col_idx];
            let header_target = InfoHitTarget::PeriodHeader(period.period_id);
            let is_open_header = open_target == Some(header_target);
            let is_hovered_header = hovered == header_target;
            if is_open_header || is_hovered_header {
                let cx = layout.period_col_x[col_idx];
                let cw = layout.period_col_widths[col_idx];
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
        layout: &InfoLayout,
        pal: &StudentsPalette,
        fonts: &Fonts,
        hovered: InfoHitTarget,
        open_target: Option<InfoHitTarget>,
    ) {
        let bg = pal.header_bg;
        let is_hovered = hovered == InfoHitTarget::StudentsHeader;
        let is_open = open_target == Some(InfoHitTarget::StudentsHeader);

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

        let fg = pal.text;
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
}
