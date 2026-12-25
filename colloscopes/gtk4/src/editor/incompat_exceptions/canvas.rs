//! Scrollable frozen-header canvas widget for the `Élèves × Périodes`
//! incompatibility exceptions table.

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

use crate::editor::canvas_zoom::{
    DEFAULT_ZOOM, clamp_zoom, scale_rect_to_gdk, scroll_after_zoom_1d, zoom_from_wheel,
};
use crate::editor::colloscope::Rgb;

use super::layout::{
    CELL_H_PADDING, ExceptionsLayout, HEADER_NAME_HEIGHT, HEADER_STATUS_HEIGHT,
    HEADER_TOP_STRIPE_H, HitTarget, ROW_HEIGHT, ResizeHandle, USER_MAX_COL_W, USER_MIN_COL_W,
    WidthHints, WidthOverrides,
};
use super::model::{ExceptionCell, IncompatExceptionsModel};

const WHEEL_SCROLL_STEP_PX: f64 = 48.0;
const FREEZE_SHADOW_SIZE: f64 = 6.0;

type TargetClickCallback = Box<dyn Fn(HitTarget, gdk::Rectangle)>;
type ScrolledCallback = Box<dyn Fn()>;
type ZoomChangedCallback = Box<dyn Fn(f64)>;

/// Theme-aware palette derived from Adwaita's [`adw::StyleManager`].
#[derive(Debug, Clone, Copy)]
struct Palette {
    is_dark: bool,
    background: Rgb,
    stripe: Rgb,
    header_bg: Rgb,
    border_light: Rgb,
    border_strong: Rgb,
    text: Rgb,
    muted_text: Rgb,
    accent: Rgb,
    accent_text: Rgb,
}

impl Palette {
    fn from_style_manager() -> Self {
        let style_manager = adw::StyleManager::default();
        let is_dark = style_manager.is_dark();
        let accent_rgba = style_manager.accent_color_rgba();
        let accent = if accent_rgba.alpha() > 0.01 {
            Rgb::new(
                (accent_rgba.red().clamp(0.0, 1.0) * 255.0).round() as u8,
                (accent_rgba.green().clamp(0.0, 1.0) * 255.0).round() as u8,
                (accent_rgba.blue().clamp(0.0, 1.0) * 255.0).round() as u8,
            )
        } else if is_dark {
            Rgb::new(120, 174, 237)
        } else {
            Rgb::new(53, 132, 228)
        };

        if is_dark {
            let background = Rgb::new(40, 40, 44);
            let contrast_target = Rgb::new(255, 255, 255);
            Self {
                is_dark: true,
                background,
                stripe: Rgb::new(46, 46, 51),
                header_bg: Rgb::new(52, 52, 58),
                border_light: background.blend(contrast_target, 0.12),
                border_strong: background.blend(contrast_target, 0.28),
                text: Rgb::new(246, 246, 248),
                muted_text: Rgb::new(158, 158, 170),
                accent,
                accent_text: accent.blend(Rgb::new(255, 255, 255), 0.35),
            }
        } else {
            let background = Rgb::new(255, 255, 255);
            let contrast_target = Rgb::new(20, 24, 36);
            Self {
                is_dark: false,
                background,
                stripe: Rgb::new(247, 248, 250),
                header_bg: Rgb::new(242, 244, 247),
                border_light: background.blend(contrast_target, 0.14),
                border_strong: background.blend(contrast_target, 0.34),
                text: Rgb::new(28, 28, 32),
                muted_text: Rgb::new(112, 112, 126),
                accent,
                accent_text: accent.blend(Rgb::new(16, 42, 82), 0.28),
            }
        }
    }
}

struct Fonts {
    regular: pango::FontDescription,
    bold: pango::FontDescription,
    small: pango::FontDescription,
}

impl Fonts {
    fn from_base(base: pango::FontDescription) -> Self {
        let base_size = base.size();
        let small_size = ((base_size as f64) * 0.84).round() as i32;

        let mut bold = base.clone();
        bold.set_weight(pango::Weight::Semibold);

        let mut small = base.clone();
        small.set_size(small_size);

        Self {
            regular: base,
            bold,
            small,
        }
    }
}

mod imp {
    use super::*;

    pub struct IncompatExceptionsCanvas {
        pub(super) model: RefCell<IncompatExceptionsModel>,
        pub(super) layout: RefCell<ExceptionsLayout>,
        pub(super) width_hints: RefCell<WidthHints>,
        pub(super) width_overrides: RefCell<WidthOverrides>,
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
        pub(super) open_target: Cell<Option<HitTarget>>,
        pub(super) hadj: gtk::Adjustment,
        pub(super) vadj: gtk::Adjustment,
        pub(super) syncing_adj: Cell<bool>,
        pub(super) on_target_clicked: RefCell<Option<TargetClickCallback>>,
        pub(super) on_scrolled: RefCell<Option<ScrolledCallback>>,
        pub(super) on_zoom_changed: RefCell<Option<ZoomChangedCallback>>,
        pub(super) style_handlers: RefCell<Vec<glib::SignalHandlerId>>,
    }

    impl Default for IncompatExceptionsCanvas {
        fn default() -> Self {
            Self {
                model: RefCell::new(IncompatExceptionsModel::default()),
                layout: RefCell::new(ExceptionsLayout::default()),
                width_hints: RefCell::new(WidthHints::default()),
                width_overrides: RefCell::new(WidthOverrides::default()),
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
    impl ObjectSubclass for IncompatExceptionsCanvas {
        const NAME: &'static str = "CollomatiqueIncompatExceptionsCanvas";
        type Type = super::IncompatExceptionsCanvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for IncompatExceptionsCanvas {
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

            // Pinch-to-zoom gesture (touchpad / touchscreen)
            let pinch = gtk::GestureZoom::new();
            {
                let obj_weak = obj.downgrade();
                pinch.connect_begin(move |_, _| {
                    if let Some(obj) = obj_weak.upgrade() {
                        let imp = obj.imp();
                        imp.pinch_start_zoom.set(imp.zoom.get());
                    }
                });
            }
            {
                let obj_weak = obj.downgrade();
                pinch.connect_scale_changed(move |gesture, scale| {
                    let Some(obj) = obj_weak.upgrade() else {
                        return;
                    };
                    let imp = obj.imp();
                    let target = imp.pinch_start_zoom.get() * scale;
                    let (ax, ay) = gesture
                        .bounding_box_center()
                        .unwrap_or((imp.viewport_w.get() / 2.0, imp.viewport_h.get() / 2.0));
                    obj.set_zoom_at(target, ax, ay, true);
                });
            }
            obj.add_controller(pinch);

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

    impl WidgetImpl for IncompatExceptionsCanvas {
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
    pub struct IncompatExceptionsCanvas(ObjectSubclass<imp::IncompatExceptionsCanvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for IncompatExceptionsCanvas {
    fn default() -> Self {
        Self::new()
    }
}

impl IncompatExceptionsCanvas {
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
        F: Fn(HitTarget, gdk::Rectangle) + 'static,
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

    fn logical_viewport(&self) -> (f64, f64) {
        let imp = self.imp();
        let z = imp.zoom.get();
        (imp.viewport_w.get() / z, imp.viewport_h.get() / z)
    }

    pub fn zoom(&self) -> f64 {
        self.imp().zoom.get()
    }

    pub fn set_zoom(&self, zoom: f64) {
        let imp = self.imp();
        self.set_zoom_at(
            zoom,
            imp.viewport_w.get() / 2.0,
            imp.viewport_h.get() / 2.0,
            false,
        );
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
            let next_sx = scroll_after_zoom_1d(
                imp.scroll_x.get(),
                old_zoom,
                new_zoom,
                anchor_x,
                frozen_left,
            );
            let next_sy =
                scroll_after_zoom_1d(imp.scroll_y.get(), old_zoom, new_zoom, anchor_y, frozen_top);
            layout.clamp_scroll(next_sx, next_sy, new_lvw, new_lvh)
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
        let layout = ExceptionsLayout::compute(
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

    pub(super) fn set_model(&self, model: IncompatExceptionsModel) {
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

    pub(super) fn set_open_target(&self, target: Option<HitTarget>) {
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

    fn measure_width_hints(&self, model: &IncompatExceptionsModel) -> WidthHints {
        let fonts = Fonts::from_base(self.base_font());

        let mut max_surname_w = self.measure_text_width("Nom", &fonts.bold);
        let mut max_firstname_w = self.measure_text_width("Prénom", &fonts.bold);

        for row in &model.students {
            max_surname_w =
                max_surname_w.max(self.measure_text_width(&row.surname, &fonts.regular));
            max_firstname_w =
                max_firstname_w.max(self.measure_text_width(&row.firstname, &fonts.regular));
        }

        let mut period_content_w = Vec::with_capacity(model.periods.len());
        for (col_idx, period) in model.periods.iter().enumerate() {
            let title_w = self.measure_text_width(&period.short_title, &fonts.bold);
            let sub_w = self
                .measure_text_width(&period.subtitle, &fonts.small)
                .min(140.0);
            let mut col_w = title_w.max(sub_w);

            for row_cells in &model.cells {
                if let Some(ExceptionCell::Active(active)) = row_cells.get(col_idx) {
                    let font = if active.override_count > 0 {
                        &fonts.bold
                    } else {
                        &fonts.regular
                    };
                    col_w = col_w.max(self.measure_text_width(&active.summary, font));
                }
            }
            period_content_w.push(col_w);
        }

        WidthHints {
            max_surname_w,
            max_firstname_w,
            period_content_w,
        }
    }

    fn is_target_clickable(&self, target: HitTarget) -> bool {
        match target {
            HitTarget::None => false,
            HitTarget::StudentsHeader | HitTarget::StudentRow(_) | HitTarget::PeriodHeader(_) => {
                true
            }
            HitTarget::Cell(student_id, period_id) => self
                .imp()
                .model
                .borrow()
                .is_cell_active(student_id, period_id),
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
        let raw_target = imp.layout.borrow().hit_test(lx, ly, sx, sy, vw, vh, frozen);
        let clickable = self.is_target_clickable(raw_target);
        let hovered_target = if clickable {
            raw_target
        } else {
            HitTarget::None
        };
        self.set_cursor_from_name(clickable.then_some("pointer"));

        if imp.hovered.get() != hovered_target || had_resize {
            imp.hovered.set(hovered_target);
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
                ResizeHandle::Period { col } => match layout.period_col_widths.get(col) {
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
                ResizeHandle::Period { col } => {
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
                        ResizeHandle::Surname => overrides.surname_col_w = None,
                        ResizeHandle::Firstname => overrides.firstname_col_w = None,
                        ResizeHandle::Period { col } => {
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
        let (vw, vh) = self.logical_viewport();
        let sx = imp.scroll_x.get();
        let sy = imp.scroll_y.get();
        let frozen = imp.frozen.get();

        let target = imp
            .layout
            .borrow()
            .hit_test(x / z, y / z, sx, sy, vw, vh, frozen);
        if !self.is_target_clickable(target) {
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
        let imp = self.imp();
        let state = ctrl.current_event_state();
        if state.contains(gdk::ModifierType::CONTROL_MASK) {
            let next_zoom = zoom_from_wheel(imp.zoom.get(), ctrl, dy);
            let (ax, ay) = imp
                .last_pointer
                .get()
                .unwrap_or((imp.viewport_w.get() / 2.0, imp.viewport_h.get() / 2.0));
            self.set_zoom_at(next_zoom, ax, ay, true);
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
            HitTarget::None => None,
            HitTarget::StudentsHeader => {
                let count = model.students.len();
                let count_label = if count == 0 {
                    String::from("Aucun élève")
                } else if count == 1 {
                    String::from("1 élève")
                } else {
                    format!("{count} élèves")
                };
                Some(format!(
                    "Élèves\n{count_label}\nCliquer pour ajouter ou importer des élèves"
                ))
            }
            HitTarget::StudentRow(student_id) => model
                .find_student(student_id)
                .map(|r| model.students[r].row_tooltip.clone()),
            HitTarget::PeriodHeader(period_id) => model
                .find_period(period_id)
                .map(|p| model.periods[p].header_tooltip.clone()),
            HitTarget::Cell(student_id, period_id) => {
                match (model.find_student(student_id), model.find_period(period_id)) {
                    (Some(r), Some(p)) => model.cell_tooltip(r, p),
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
        if model.students.is_empty() || model.periods.is_empty() {
            return;
        }

        let pal = Palette::from_style_manager();
        let z = imp.zoom.get();
        let (vw, vh) = self.logical_viewport();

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

        let row_from_target = |t: HitTarget| match t {
            HitTarget::StudentRow(st) | HitTarget::Cell(st, _) => model.find_student(st),
            _ => None,
        };
        let col_from_target = |t: HitTarget| match t {
            HitTarget::PeriodHeader(pid) | HitTarget::Cell(_, pid) => model.find_period(pid),
            _ => None,
        };

        let active_row = row_from_target(hovered).or_else(|| open_target.and_then(row_from_target));
        let active_col = col_from_target(hovered).or_else(|| open_target.and_then(col_from_target));

        // Base canvas background (in physical pixels)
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

            // 3. Frozen top headers (Période 1 | Période 2 | ...)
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

            // 4. Corner header (Nom | Prénom)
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
        layout: &ExceptionsLayout,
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
            ResizeHandle::Period { col } => {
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
        model: &IncompatExceptionsModel,
        layout: &ExceptionsLayout,
        pal: &Palette,
        fonts: &Fonts,
        vis_rows: &std::ops::Range<usize>,
        vis_period_cols: &std::ops::Range<usize>,
        hovered: HitTarget,
        open_target: Option<HitTarget>,
        active_row: Option<usize>,
        active_col: Option<usize>,
    ) {
        if vis_rows.is_empty() || vis_period_cols.is_empty() {
            return;
        }

        let first_x = layout.period_col_x[vis_period_cols.start];
        let last_col = vis_period_cols.end - 1;
        let last_x = layout.period_col_x[last_col] + layout.period_col_widths[last_col];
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

            for col_idx in vis_period_cols.clone() {
                let period = &model.periods[col_idx];
                let cell = &model.cells[row_idx][col_idx];
                let cx = layout.period_col_x[col_idx];
                let cw = layout.period_col_widths[col_idx];
                let rect = graphene::Rect::new(cx as f32, ry as f32, cw as f32, ROW_HEIGHT as f32);

                snapshot.append_color(&row_bg.to_rgba(1.0), &rect);

                match cell {
                    ExceptionCell::Inactive => {
                        draw_diagonal_hatching(snapshot, cx, ry, cw, ROW_HEIGHT, row_bg);
                    }
                    ExceptionCell::Active(active) => {
                        if active.override_count > 0 {
                            let tint_alpha = if pal.is_dark { 0.14 } else { 0.08 };
                            snapshot.append_color(&pal.accent.to_rgba(tint_alpha), &rect);
                        }

                        if is_active_row {
                            snapshot.append_color(&pal.accent.to_rgba(0.06), &rect);
                        } else if active_col == Some(col_idx) {
                            snapshot.append_color(&pal.accent.to_rgba(0.04), &rect);
                        }

                        let cell_target = HitTarget::Cell(row.student_id, period.period_id);
                        if hovered == cell_target {
                            snapshot.append_color(&pal.accent.to_rgba(0.11), &rect);
                        } else if open_target == Some(cell_target) {
                            snapshot.append_color(&pal.accent.to_rgba(0.14), &rect);
                        }

                        let (font, color) = if active.override_count > 0 {
                            (&fonts.bold, pal.accent_text)
                        } else {
                            (&fonts.regular, pal.muted_text)
                        };
                        self.draw_text(
                            snapshot,
                            &active.summary,
                            font,
                            color,
                            cx + CELL_H_PADDING,
                            ry,
                            (cw - CELL_H_PADDING * 2.0).max(1.0),
                            ROW_HEIGHT,
                            pango::Alignment::Center,
                        );
                    }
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
            for col_idx in vis_period_cols.clone() {
                if !model.cells[row_idx][col_idx].is_clickable() {
                    continue;
                }
                let period = &model.periods[col_idx];
                let cell_target = HitTarget::Cell(row.student_id, period.period_id);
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
        model: &IncompatExceptionsModel,
        layout: &ExceptionsLayout,
        pal: &Palette,
        fonts: &Fonts,
        vis_rows: &std::ops::Range<usize>,
        active_row: Option<usize>,
        hovered: HitTarget,
        open_target: Option<HitTarget>,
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
            let row_target = HitTarget::StudentRow(row.student_id);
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

            let fg = if row.applicable_incompat_count == 0 {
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
            let row_target = HitTarget::StudentRow(row.student_id);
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
        model: &IncompatExceptionsModel,
        layout: &ExceptionsLayout,
        pal: &Palette,
        fonts: &Fonts,
        vis_period_cols: &std::ops::Range<usize>,
        active_col: Option<usize>,
        hovered: HitTarget,
        open_target: Option<HitTarget>,
    ) {
        if vis_period_cols.is_empty() {
            return;
        }
        let first_x = layout.period_col_x[vis_period_cols.start];
        let last_col = vis_period_cols.end - 1;
        let last_x = layout.period_col_x[last_col] + layout.period_col_widths[last_col];
        let bg = pal.header_bg;
        let name_y = HEADER_TOP_STRIPE_H + 3.0;
        let status_y = name_y + HEADER_NAME_HEIGHT;

        for col_idx in vis_period_cols.clone() {
            let period = &model.periods[col_idx];
            let cx = layout.period_col_x[col_idx];
            let cw = layout.period_col_widths[col_idx];
            let header_target = HitTarget::PeriodHeader(period.period_id);
            let is_active = active_col == Some(col_idx);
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
                &period.short_title,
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
            let header_target = HitTarget::PeriodHeader(period.period_id);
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
        layout: &ExceptionsLayout,
        pal: &Palette,
        fonts: &Fonts,
        hovered: HitTarget,
        open_target: Option<HitTarget>,
    ) {
        let bg = pal.header_bg;
        let is_hovered = hovered == HitTarget::StudentsHeader;
        let is_open = open_target == Some(HitTarget::StudentsHeader);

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
