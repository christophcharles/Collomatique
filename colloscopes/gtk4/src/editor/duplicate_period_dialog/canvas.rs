//! Scrollable frozen-header table canvas for the reusable period-duplication dialog.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::f64::consts::{FRAC_PI_2, TAU};
use std::ops::Range;

use gtk::gdk;
use gtk::glib;
use gtk::graphene;
use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, EventControllerExt, GestureExt, GestureSingleExt, ObjectExt, SnapshotExt,
    WidgetExt,
};
use gtk::subclass::prelude::*;
use relm4::{adw, gtk};

use collomatique_state_colloscopes::PeriodId;

use crate::editor::canvas_zoom::{DEFAULT_ZOOM, clamp_zoom, scroll_after_zoom_1d, zoom_from_wheel};
use crate::editor::colloscope::Rgb;

use super::model::{CellDiff, DuplicateCell, DuplicatePeriodDialogData};

const WHEEL_SCROLL_STEP_PX: f64 = 48.0;
const FREEZE_SHADOW_SIZE: f64 = 6.0;
const CELL_H_PADDING: f64 = 10.0;

const HEADER_TOP_STRIPE_H: f64 = 3.0;
const HEADER_CONTROL_H: f64 = 22.0;
const HEADER_TITLE_H: f64 = 20.0;
const HEADER_SUBTITLE_H: f64 = 16.0;
const HEADER_HEIGHT: f64 =
    HEADER_TOP_STRIPE_H + 4.0 + HEADER_CONTROL_H + HEADER_TITLE_H + HEADER_SUBTITLE_H + 5.0;

const COMPACT_ROW_HEIGHT: f64 = 34.0;
const TALL_ROW_HEIGHT: f64 = 44.0;
const ROW_TITLE_H: f64 = 20.0;
const ROW_SUBLABEL_H: f64 = 16.0;

const MIN_SINGLE_LEFT_COL_W: f64 = 136.0;
const MAX_SINGLE_LEFT_COL_W: f64 = 240.0;
const MIN_MULTI_LEFT_COL_W: f64 = 96.0;
const MAX_MULTI_LEFT_COL_W: f64 = 176.0;

const MIN_PRESENCE_COL_W: f64 = 96.0;
const MAX_PRESENCE_COL_W: f64 = 164.0;
const MIN_TEXT_COL_W: f64 = 132.0;
const MAX_TEXT_COL_W: f64 = 264.0;

const UNASSIGNED_DOT_RADIUS: f64 = 3.0;
const UNASSIGNED_DOT_GAP: f64 = 6.0;

type TogglePeriodCallback = Box<dyn Fn(PeriodId)>;
type ZoomChangedCallback = Box<dyn Fn(f64)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum HitTarget {
    #[default]
    None,
    ColHeader {
        col: usize,
    },
    Cell {
        row: usize,
        col: usize,
    },
    RowHeader {
        row: usize,
    },
}

#[derive(Debug, Clone, Default)]
struct WidthHints {
    left_col_content_w: Vec<f64>,
    period_col_content_w: Vec<f64>,
    has_text_cells: bool,
    has_projected_cells: bool,
    has_row_sublabels: bool,
}

#[derive(Debug, Clone, Default)]
struct DuplicateLayout {
    left_col_x: Vec<f64>,
    left_col_widths: Vec<f64>,
    frozen_left_w: f64,
    frozen_top_h: f64,
    row_height: f64,
    col_x: Vec<f64>,
    col_widths: Vec<f64>,
    row_count: usize,
    total_width: f64,
    total_height: f64,
}

impl DuplicateLayout {
    fn compute(
        data: &DuplicatePeriodDialogData,
        hints: &WidthHints,
        visible_row_count: usize,
    ) -> Self {
        let left_count = data.row_header_titles.len();
        let (min_left, max_left) = if left_count <= 1 {
            (MIN_SINGLE_LEFT_COL_W, MAX_SINGLE_LEFT_COL_W)
        } else {
            (MIN_MULTI_LEFT_COL_W, MAX_MULTI_LEFT_COL_W)
        };

        let mut left_col_x = Vec::with_capacity(left_count);
        let mut left_col_widths = Vec::with_capacity(left_count);
        let mut lx = 0.0;
        for idx in 0..left_count {
            let content_w = hints.left_col_content_w.get(idx).copied().unwrap_or(100.0);
            let w = (content_w + CELL_H_PADDING * 2.0)
                .clamp(min_left, max_left)
                .round();
            left_col_x.push(lx);
            left_col_widths.push(w);
            lx += w;
        }
        let frozen_left_w = lx;
        let frozen_top_h = HEADER_HEIGHT;
        let row_height = if hints.has_row_sublabels || hints.has_projected_cells {
            TALL_ROW_HEIGHT
        } else {
            COMPACT_ROW_HEIGHT
        };

        let (min_period_w, max_period_w) = if hints.has_text_cells || hints.has_projected_cells {
            (MIN_TEXT_COL_W, MAX_TEXT_COL_W)
        } else {
            (MIN_PRESENCE_COL_W, MAX_PRESENCE_COL_W)
        };

        let mut col_x = Vec::with_capacity(data.periods.len());
        let mut col_widths = Vec::with_capacity(data.periods.len());
        let mut x = frozen_left_w;
        for idx in 0..data.periods.len() {
            let content_w = hints.period_col_content_w.get(idx).copied().unwrap_or(80.0);
            let w = (content_w + CELL_H_PADDING * 2.0)
                .clamp(min_period_w, max_period_w)
                .round();
            col_x.push(x);
            col_widths.push(w);
            x += w;
        }

        let row_count = visible_row_count;
        let total_width = x;
        let total_height = frozen_top_h + row_count as f64 * row_height;

        Self {
            left_col_x,
            left_col_widths,
            frozen_left_w,
            frozen_top_h,
            row_height,
            col_x,
            col_widths,
            row_count,
            total_width,
            total_height,
        }
    }

    fn row_y(&self, row: usize) -> f64 {
        self.frozen_top_h + row as f64 * self.row_height
    }

    fn effective_freeze_left(&self, viewport_w: f64) -> bool {
        self.frozen_left_w > 0.0 && viewport_w > self.frozen_left_w + 90.0
    }

    fn effective_freeze_top(&self, viewport_h: f64) -> bool {
        viewport_h > self.frozen_top_h + self.row_height * 2.0
    }

    fn max_scroll_x(&self, viewport_w: f64) -> f64 {
        (self.total_width - viewport_w).max(0.0)
    }

    fn max_scroll_y(&self, viewport_h: f64) -> f64 {
        (self.total_height - viewport_h).max(0.0)
    }

    fn clamp_scroll(&self, sx: f64, sy: f64, viewport_w: f64, viewport_h: f64) -> (f64, f64) {
        (
            sx.clamp(0.0, self.max_scroll_x(viewport_w)),
            sy.clamp(0.0, self.max_scroll_y(viewport_h)),
        )
    }

    fn visible_col_range(&self, scroll_x: f64, viewport_w: f64, freeze_left: bool) -> Range<usize> {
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

    fn visible_row_range(&self, scroll_y: f64, viewport_h: f64, freeze_top: bool) -> Range<usize> {
        if self.row_count == 0 || self.row_height <= 0.0 {
            return 0..0;
        }
        let vis_top = if freeze_top {
            self.frozen_top_h + scroll_y
        } else {
            scroll_y
        };
        let vis_bot = scroll_y + viewport_h;

        let start = ((vis_top - self.frozen_top_h) / self.row_height)
            .floor()
            .max(0.0) as usize;
        let end = ((vis_bot - self.frozen_top_h) / self.row_height)
            .ceil()
            .max(0.0) as usize;
        start.min(self.row_count)..end.min(self.row_count)
    }

    fn hit_test(
        &self,
        wx: f64,
        wy: f64,
        scroll_x: f64,
        scroll_y: f64,
        viewport_w: f64,
        viewport_h: f64,
    ) -> HitTarget {
        if wx < 0.0 || wy < 0.0 || wx >= viewport_w || wy >= viewport_h {
            return HitTarget::None;
        }

        let freeze_left = self.effective_freeze_left(viewport_w);
        let freeze_top = self.effective_freeze_top(viewport_h);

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
            (true, true) => HitTarget::None,
            (false, true) => self
                .find_col_at(content_x)
                .map(|col| HitTarget::ColHeader { col })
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
        if content_y < self.frozen_top_h || self.row_height <= 0.0 {
            return None;
        }
        let idx = ((content_y - self.frozen_top_h) / self.row_height).floor() as usize;
        (idx < self.row_count).then_some(idx)
    }
}

#[derive(Debug, Clone, Copy)]
struct CanvasPalette {
    is_dark: bool,
    background: Rgb,
    stripe: Rgb,
    header_bg: Rgb,
    border_light: Rgb,
    border_strong: Rgb,
    accent: Rgb,
    check_fg: Rgb,
    absent_fg: Rgb,
    warning: Rgb,
    diff_tint: Rgb,
    diff_accent: Rgb,
    checkbox_bg: Rgb,
    checkbox_border: Rgb,
}

impl CanvasPalette {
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
                accent,
                check_fg: Rgb::new(87, 227, 137),
                absent_fg: Rgb::new(246, 97, 81),
                warning: Rgb::new(245, 166, 35),
                diff_tint: Rgb::new(245, 166, 35),
                diff_accent: Rgb::new(248, 196, 86),
                checkbox_bg: Rgb::new(34, 34, 38),
                checkbox_border: Rgb::new(146, 146, 158),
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
                accent,
                check_fg: Rgb::new(38, 138, 72),
                absent_fg: Rgb::new(192, 28, 40),
                warning: Rgb::new(217, 119, 6),
                diff_tint: Rgb::new(245, 166, 35),
                diff_accent: Rgb::new(217, 119, 6),
                checkbox_bg: Rgb::new(255, 255, 255),
                checkbox_border: Rgb::new(124, 128, 140),
            }
        }
    }
}

struct Fonts {
    regular: pango::FontDescription,
    bold: pango::FontDescription,
    small: pango::FontDescription,
    small_bold: pango::FontDescription,
    badge_bold: pango::FontDescription,
}

impl Fonts {
    fn from_base(base: pango::FontDescription) -> Self {
        let base_size = base.size();
        let small_size = ((base_size as f64) * 0.85).round() as i32;
        let badge_size = ((base_size as f64) * 0.78).round() as i32;

        let mut bold = base.clone();
        bold.set_weight(pango::Weight::Semibold);

        let mut small = base.clone();
        small.set_size(small_size);

        let mut small_bold = small.clone();
        small_bold.set_weight(pango::Weight::Semibold);

        let mut badge_bold = base.clone();
        badge_bold.set_size(badge_size);
        badge_bold.set_weight(pango::Weight::Semibold);

        Self {
            regular: base,
            bold,
            small,
            small_bold,
            badge_bold,
        }
    }
}

mod imp {
    use super::*;

    pub struct DuplicatePeriodCanvas {
        pub(super) data: RefCell<Option<DuplicatePeriodDialogData>>,
        pub(super) selected_targets: RefCell<BTreeSet<PeriodId>>,
        pub(super) filter_relevant: Cell<bool>,
        pub(super) visible_rows: RefCell<Vec<usize>>,
        pub(super) width_hints: RefCell<WidthHints>,
        pub(super) layout: RefCell<DuplicateLayout>,
        pub(super) scroll_x: Cell<f64>,
        pub(super) scroll_y: Cell<f64>,
        pub(super) viewport_w: Cell<f64>,
        pub(super) viewport_h: Cell<f64>,
        pub(super) zoom: Cell<f64>,
        pub(super) pinch_start_zoom: Cell<f64>,
        pub(super) last_pointer: Cell<Option<(f64, f64)>>,
        pub(super) hovered: Cell<HitTarget>,
        pub(super) hadj: gtk::Adjustment,
        pub(super) vadj: gtk::Adjustment,
        pub(super) syncing_adj: Cell<bool>,
        pub(super) on_toggle_period: RefCell<Option<TogglePeriodCallback>>,
        pub(super) on_zoom_changed: RefCell<Option<ZoomChangedCallback>>,
        pub(super) style_handlers: RefCell<Vec<glib::SignalHandlerId>>,
    }

    impl Default for DuplicatePeriodCanvas {
        fn default() -> Self {
            Self {
                data: RefCell::new(None),
                selected_targets: RefCell::new(BTreeSet::new()),
                filter_relevant: Cell::new(false),
                visible_rows: RefCell::new(Vec::new()),
                width_hints: RefCell::new(WidthHints::default()),
                layout: RefCell::new(DuplicateLayout::default()),
                scroll_x: Cell::new(0.0),
                scroll_y: Cell::new(0.0),
                viewport_w: Cell::new(0.0),
                viewport_h: Cell::new(0.0),
                zoom: Cell::new(DEFAULT_ZOOM),
                pinch_start_zoom: Cell::new(DEFAULT_ZOOM),
                last_pointer: Cell::new(None),
                hovered: Cell::new(HitTarget::None),
                hadj: gtk::Adjustment::new(0.0, 0.0, 0.0, 48.0, 200.0, 0.0),
                vadj: gtk::Adjustment::new(0.0, 0.0, 0.0, COMPACT_ROW_HEIGHT, 160.0, 0.0),
                syncing_adj: Cell::new(false),
                on_toggle_period: RefCell::new(None),
                on_zoom_changed: RefCell::new(None),
                style_handlers: RefCell::new(Vec::new()),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DuplicatePeriodCanvas {
        const NAME: &'static str = "CollomatiqueDuplicatePeriodCanvas";
        type Type = super::DuplicatePeriodCanvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for DuplicatePeriodCanvas {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_hexpand(true);
            obj.set_vexpand(true);
            obj.set_focusable(true);
            obj.set_overflow(gtk::Overflow::Hidden);
            obj.set_has_tooltip(true);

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
                        obj.queue_draw();
                    }
                });
            }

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

            let click = gtk::GestureClick::new();
            click.set_button(gdk::BUTTON_PRIMARY);
            {
                let obj_weak = obj.downgrade();
                click.connect_released(move |_, _n_press, x, y| {
                    if let Some(obj) = obj_weak.upgrade() {
                        obj.handle_click(x, y);
                    }
                });
            }
            obj.add_controller(click);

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

    impl WidgetImpl for DuplicatePeriodCanvas {
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);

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
    pub struct DuplicatePeriodCanvas(ObjectSubclass<imp::DuplicatePeriodCanvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for DuplicatePeriodCanvas {
    fn default() -> Self {
        Self::new()
    }
}

impl DuplicatePeriodCanvas {
    pub fn new() -> Self {
        glib::Object::new()
    }

    pub fn hadjustment(&self) -> gtk::Adjustment {
        self.imp().hadj.clone()
    }

    pub fn vadjustment(&self) -> gtk::Adjustment {
        self.imp().vadj.clone()
    }

    pub fn set_on_toggle_period<F>(&self, f: F)
    where
        F: Fn(PeriodId) + 'static,
    {
        *self.imp().on_toggle_period.borrow_mut() = Some(Box::new(f));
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

        let (clamped_x, clamped_y) = {
            let layout = imp.layout.borrow();
            let frozen_left = if layout.effective_freeze_left(old_lvw) {
                layout.frozen_left_w
            } else {
                0.0
            };
            let frozen_top = if layout.effective_freeze_top(old_lvh) {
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
        self.queue_draw();
        self.trigger_tooltip_query();

        if notify_cb && let Some(cb) = imp.on_zoom_changed.borrow().as_ref() {
            cb(new_zoom);
        }
    }

    pub(crate) fn set_data(
        &self,
        data: Option<DuplicatePeriodDialogData>,
        selected_targets: &BTreeSet<PeriodId>,
    ) {
        let imp = self.imp();
        imp.filter_relevant.set(false);
        let (hints, visible_rows, layout) = match &data {
            Some(d) => {
                let hints = self.measure_width_hints(d);
                let visible_rows = d.visible_row_indices(false);
                let layout = DuplicateLayout::compute(d, &hints, visible_rows.len());
                (hints, visible_rows, layout)
            }
            None => (
                WidthHints::default(),
                Vec::new(),
                DuplicateLayout::default(),
            ),
        };

        *imp.data.borrow_mut() = data;
        *imp.selected_targets.borrow_mut() = selected_targets.clone();
        *imp.width_hints.borrow_mut() = hints;
        *imp.visible_rows.borrow_mut() = visible_rows;
        *imp.layout.borrow_mut() = layout;
        imp.scroll_x.set(0.0);
        imp.scroll_y.set(0.0);
        imp.hovered.set(HitTarget::None);
        self.set_cursor_from_name(None);

        self.sync_adjustments();
        self.queue_draw();
    }

    pub(crate) fn set_filter_relevant(&self, filter_relevant: bool) {
        let imp = self.imp();
        if imp.filter_relevant.get() == filter_relevant {
            return;
        }
        imp.filter_relevant.set(filter_relevant);

        let (visible_rows, layout) = {
            let data_ref = imp.data.borrow();
            let hints = imp.width_hints.borrow();
            match data_ref.as_ref() {
                Some(d) => {
                    let visible_rows = d.visible_row_indices(filter_relevant);
                    let layout = DuplicateLayout::compute(d, &hints, visible_rows.len());
                    (visible_rows, layout)
                }
                None => (Vec::new(), DuplicateLayout::default()),
            }
        };

        let (lvw, lvh) = self.logical_viewport();
        let (clamped_x, clamped_y) =
            layout.clamp_scroll(imp.scroll_x.get(), imp.scroll_y.get(), lvw, lvh);
        *imp.visible_rows.borrow_mut() = visible_rows;
        *imp.layout.borrow_mut() = layout;
        imp.scroll_x.set(clamped_x);
        imp.scroll_y.set(clamped_y);
        imp.hovered.set(HitTarget::None);
        self.set_cursor_from_name(None);

        self.sync_adjustments();
        self.queue_draw();
        self.trigger_tooltip_query();
    }

    pub(crate) fn set_selected_targets(&self, selected_targets: &BTreeSet<PeriodId>) {
        let imp = self.imp();
        *imp.selected_targets.borrow_mut() = selected_targets.clone();
        self.queue_draw();
        self.trigger_tooltip_query();
    }

    fn sync_adjustments(&self) {
        let imp = self.imp();
        let layout = imp.layout.borrow();
        let (vw, vh) = self.logical_viewport();
        let sx = imp.scroll_x.get();
        let sy = imp.scroll_y.get();
        let step_y = layout.row_height.max(COMPACT_ROW_HEIGHT);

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
            step_y,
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

    fn measure_width_hints(&self, data: &DuplicatePeriodDialogData) -> WidthHints {
        let fonts = Fonts::from_base(self.base_font());
        let left_count = data.row_header_titles.len();
        let has_row_sublabels = data.rows.iter().any(|r| r.sublabel.is_some());
        let has_text_cells = data.rows.iter().any(|r| {
            r.cells
                .iter()
                .any(|c| matches!(c, DuplicateCell::Text { .. }))
        });
        let has_projected_cells = data.rows.iter().any(|r| {
            r.cells
                .iter()
                .any(|c| matches!(c, DuplicateCell::Projected { .. }))
        });

        let mut left_col_content_w: Vec<f64> = data
            .row_header_titles
            .iter()
            .map(|t| self.measure_text_width(t, &fonts.bold))
            .collect();

        for row in &data.rows {
            for (idx, label) in row.labels.iter().take(left_count).enumerate() {
                let font = if has_row_sublabels && idx == 0 {
                    &fonts.bold
                } else {
                    &fonts.regular
                };
                left_col_content_w[idx] =
                    left_col_content_w[idx].max(self.measure_text_width(label, font));
            }
            if let Some(sub) = &row.sublabel
                && !left_col_content_w.is_empty()
            {
                left_col_content_w[0] =
                    left_col_content_w[0].max(self.measure_text_width(sub, &fonts.small));
            }
        }

        let source_pill_w = self.measure_text_width("Source", &fonts.badge_bold) + 18.0;
        let arrow_w = self.measure_text_width(" → ", &fonts.bold);
        let unassigned_w = self.measure_text_width("Aucune", &fonts.regular)
            + UNASSIGNED_DOT_RADIUS * 2.0
            + UNASSIGNED_DOT_GAP;

        let mut period_col_content_w = Vec::with_capacity(data.periods.len());
        for (col_idx, period) in data.periods.iter().enumerate() {
            let mut max_w = self.measure_text_width(&period.short_title, &fonts.bold);
            max_w = max_w.max(
                self.measure_text_width(&period.subtitle, &fonts.small)
                    .min(120.0),
            );
            if period.is_source {
                max_w = max_w.max(source_pill_w);
            }

            for (row_idx, row) in data.rows.iter().enumerate() {
                if let Some(cell) = row.cells.get(col_idx) {
                    match cell {
                        DuplicateCell::Inactive | DuplicateCell::Presence(_) => {}
                        DuplicateCell::Text {
                            label, is_empty, ..
                        } => {
                            if *is_empty {
                                max_w = max_w.max(unassigned_w);
                            } else {
                                max_w = max_w.max(self.measure_text_width(label, &fonts.regular));
                            }
                        }
                        DuplicateCell::Projected {
                            current_label,
                            current_is_empty,
                            after_label,
                            after_is_empty,
                            is_changed,
                            ..
                        } => {
                            let cur_font = if *current_is_empty {
                                &fonts.regular
                            } else {
                                &fonts.bold
                            };
                            max_w = max_w.max(self.measure_text_width(current_label, cur_font));
                            if *is_changed {
                                max_w =
                                    max_w.max(self.measure_text_width(current_label, &fonts.small));
                                let after_font = if *after_is_empty {
                                    &fonts.small
                                } else {
                                    &fonts.small_bold
                                };
                                max_w = max_w.max(self.measure_text_width(after_label, after_font));
                            }
                        }
                    }
                }
                if let Some(CellDiff::Text {
                    before_label,
                    after_label,
                    ..
                }) = data.potential_cell_diff(row_idx, col_idx)
                {
                    let diff_w = self.measure_text_width(before_label, &fonts.regular)
                        + arrow_w
                        + self.measure_text_width(after_label, &fonts.bold);
                    max_w = max_w.max(diff_w);
                }
            }
            period_col_content_w.push(max_w);
        }

        WidthHints {
            left_col_content_w,
            period_col_content_w,
            has_text_cells,
            has_projected_cells,
            has_row_sublabels,
        }
    }

    // === Input Handling ===

    fn handle_motion(&self, x: f64, y: f64) {
        let imp = self.imp();
        imp.last_pointer.set(Some((x, y)));
        let z = imp.zoom.get();
        let (vw, vh) = self.logical_viewport();
        let target = imp.layout.borrow().hit_test(
            x / z,
            y / z,
            imp.scroll_x.get(),
            imp.scroll_y.get(),
            vw,
            vh,
        );

        let is_clickable = match target {
            HitTarget::ColHeader { col } => imp
                .data
                .borrow()
                .as_ref()
                .and_then(|d| d.periods.get(col))
                .is_some_and(|p| !p.is_source),
            _ => false,
        };
        self.set_cursor_from_name(is_clickable.then_some("pointer"));

        if imp.hovered.get() != target {
            imp.hovered.set(target);
            self.queue_draw();
        }
    }

    fn handle_leave(&self) {
        let imp = self.imp();
        imp.last_pointer.set(None);
        let changed = imp.hovered.replace(HitTarget::None) != HitTarget::None;
        self.set_cursor_from_name(None);
        if changed {
            self.queue_draw();
        }
    }

    fn handle_click(&self, x: f64, y: f64) {
        let imp = self.imp();
        let z = imp.zoom.get();
        let (vw, vh) = self.logical_viewport();
        let target = imp.layout.borrow().hit_test(
            x / z,
            y / z,
            imp.scroll_x.get(),
            imp.scroll_y.get(),
            vw,
            vh,
        );

        if let HitTarget::ColHeader { col } = target {
            let period_id = imp
                .data
                .borrow()
                .as_ref()
                .and_then(|d| d.periods.get(col))
                .and_then(|p| (!p.is_source).then_some(p.period_id));
            if let Some(period_id) = period_id
                && let Some(cb) = imp.on_toggle_period.borrow().as_ref()
            {
                cb(period_id);
            }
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
            self.queue_draw();
            self.trigger_tooltip_query();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    }

    fn handle_query_tooltip(&self, x: f64, y: f64, tooltip: &gtk::Tooltip) -> bool {
        let imp = self.imp();
        let data_ref = imp.data.borrow();
        let Some(data) = data_ref.as_ref() else {
            return false;
        };
        let z = imp.zoom.get();
        let (vw, vh) = self.logical_viewport();
        let target = imp.layout.borrow().hit_test(
            x / z,
            y / z,
            imp.scroll_x.get(),
            imp.scroll_y.get(),
            vw,
            vh,
        );
        let selected = imp.selected_targets.borrow();
        let visible_rows = imp.visible_rows.borrow();

        let text = match target {
            HitTarget::ColHeader { col } => data.col_header_tooltip(col, &selected),
            HitTarget::Cell { row, col } => visible_rows
                .get(row)
                .and_then(|&actual_row| data.cell_tooltip(actual_row, col, &selected)),
            HitTarget::RowHeader { row } => visible_rows
                .get(row)
                .and_then(|&actual_row| data.rows.get(actual_row))
                .map(|r| match &r.sublabel {
                    Some(sub) => format!("{} · {sub}", r.row_title),
                    None => r.row_title.clone(),
                }),
            HitTarget::None => None,
        };

        if let Some(t) = text {
            tooltip.set_text(Some(&t));
            true
        } else {
            false
        }
    }

    // === Rendering ===

    fn draw_snapshot(&self, snapshot: &gtk::Snapshot) {
        let imp = self.imp();
        let phys_vw = imp.viewport_w.get();
        let phys_vh = imp.viewport_h.get();
        if phys_vw <= 0.0 || phys_vh <= 0.0 {
            return;
        }

        let data_ref = imp.data.borrow();
        let Some(data) = data_ref.as_ref() else {
            return;
        };
        if data.periods.is_empty() {
            return;
        }

        let layout = imp.layout.borrow();
        let selected = imp.selected_targets.borrow();
        let visible_rows = imp.visible_rows.borrow();
        let pal = CanvasPalette::from_style_manager();
        let fonts = Fonts::from_base(self.base_font());
        let z = imp.zoom.get();
        let (vw, vh) = self.logical_viewport();

        let scroll_x = imp.scroll_x.get();
        let scroll_y = imp.scroll_y.get();
        let freeze_left = layout.effective_freeze_left(vw);
        let freeze_top = layout.effective_freeze_top(vh);
        let eff_left = if freeze_left {
            layout.frozen_left_w
        } else {
            0.0
        };
        let eff_top = if freeze_top { layout.frozen_top_h } else { 0.0 };
        let hovered = imp.hovered.get();

        // Base background (in physical pixels)
        snapshot.append_color(
            &pal.background.to_rgba(1.0),
            &graphene::Rect::new(0.0, 0.0, phys_vw as f32, phys_vh as f32),
        );

        crate::editor::canvas_zoom::draw_scaled(snapshot, z, |snapshot| {
            let vis_cols = layout.visible_col_range(scroll_x, vw, freeze_left);
            let vis_rows = layout.visible_row_range(scroll_y, vh, freeze_top);

            // 1. Body pane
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
                data,
                &selected,
                &visible_rows,
                &layout,
                &pal,
                &fonts,
                &vis_rows,
                &vis_cols,
            );
            if !freeze_left {
                self.draw_left_columns(
                    snapshot,
                    data,
                    &visible_rows,
                    &layout,
                    &pal,
                    &fonts,
                    &vis_rows,
                );
            }
            if !freeze_top {
                self.draw_top_headers(
                    snapshot, data, &selected, &layout, &pal, &fonts, &vis_cols, hovered,
                );
            }
            if !freeze_left && !freeze_top {
                self.draw_corner_header(snapshot, data, &layout, &pal, &fonts);
            }
            snapshot.restore();
            snapshot.pop();

            // 2. Frozen left columns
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
                    data,
                    &visible_rows,
                    &layout,
                    &pal,
                    &fonts,
                    &vis_rows,
                );
                snapshot.restore();
                snapshot.pop();
            }

            // 3. Frozen top headers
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
                    snapshot, data, &selected, &layout, &pal, &fonts, &vis_cols, hovered,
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
                self.draw_corner_header(snapshot, data, &layout, &pal, &fonts);
                snapshot.restore();
                snapshot.pop();
            }

            // 5. Drop shadows along freeze lines when scrolled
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
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_body(
        &self,
        snapshot: &gtk::Snapshot,
        data: &DuplicatePeriodDialogData,
        selected: &BTreeSet<PeriodId>,
        visible_rows: &[usize],
        layout: &DuplicateLayout,
        pal: &CanvasPalette,
        fonts: &Fonts,
        vis_rows: &Range<usize>,
        vis_cols: &Range<usize>,
    ) {
        if vis_rows.is_empty() || vis_cols.is_empty() {
            return;
        }

        let first_x = layout.col_x[vis_cols.start];
        let last_col = vis_cols.end - 1;
        let last_x = layout.col_x[last_col] + layout.col_widths[last_col];
        let top_y = layout.row_y(vis_rows.start);
        let bottom_y = layout.row_y(vis_rows.end - 1) + layout.row_height;

        for disp_row in vis_rows.clone() {
            let actual_row = visible_rows[disp_row];
            let row = &data.rows[actual_row];
            let ry = layout.row_y(disp_row);
            let base_bg = row.row_bg.unwrap_or_else(|| {
                if disp_row % 2 == 0 {
                    pal.stripe
                } else {
                    pal.background
                }
            });

            for col_idx in vis_cols.clone() {
                let period = &data.periods[col_idx];
                let cell = &row.cells[col_idx];
                let cx = layout.col_x[col_idx];
                let cw = layout.col_widths[col_idx];
                let rh = layout.row_height;
                let rect = graphene::Rect::new(cx as f32, ry as f32, cw as f32, rh as f32);

                let is_source = period.is_source;
                let is_selected = !is_source && selected.contains(&period.period_id);
                let diff = if is_selected {
                    data.cell_diff(actual_row, col_idx, selected)
                } else {
                    None
                };

                if let Some(cell_diff) = diff {
                    // Distinct warm amber/gold diff background
                    let diff_bg =
                        base_bg.blend(pal.diff_tint, if base_bg.is_dark() { 0.28 } else { 0.22 });
                    snapshot.append_color(&diff_bg.to_rgba(1.0), &rect);
                    // Crisp left accent bar inside changed cells
                    snapshot.append_color(
                        &pal.diff_accent.to_rgba(0.92),
                        &graphene::Rect::new((cx + 0.5) as f32, ry as f32, 2.5, rh as f32),
                    );

                    let avail_w = (cw - CELL_H_PADDING * 2.0).max(1.0);
                    match cell_diff {
                        CellDiff::Presence { before, after } => {
                            draw_presence_diff(
                                snapshot,
                                cx,
                                ry,
                                cw,
                                rh,
                                before,
                                after,
                                pal.check_fg,
                                pal.absent_fg,
                                diff_bg.contrasting_text(),
                            );
                        }
                        CellDiff::Text {
                            before_label,
                            before_empty,
                            after_label,
                            after_empty,
                        } => {
                            self.draw_text_diff(
                                snapshot,
                                before_label,
                                before_empty,
                                after_label,
                                after_empty,
                                fonts,
                                diff_bg,
                                pal.warning,
                                cx + CELL_H_PADDING,
                                ry,
                                avail_w,
                                rh,
                            );
                        }
                        CellDiff::StackedText {
                            before_label,
                            before_empty,
                            after_label,
                            after_empty,
                        } => {
                            self.draw_stacked_text_diff(
                                snapshot,
                                before_label,
                                before_empty,
                                after_label,
                                after_empty,
                                fonts,
                                diff_bg,
                                cx + CELL_H_PADDING,
                                ry,
                                avail_w,
                                rh,
                            );
                        }
                    }
                    continue;
                }

                // Unchanged / source / unselected cell
                let cell_bg = if is_source {
                    base_bg.blend(pal.accent, if base_bg.is_dark() { 0.17 } else { 0.10 })
                } else if is_selected {
                    base_bg.blend(pal.accent, if base_bg.is_dark() { 0.07 } else { 0.045 })
                } else {
                    base_bg
                };
                snapshot.append_color(&cell_bg.to_rgba(1.0), &rect);

                let avail_w = (cw - CELL_H_PADDING * 2.0).max(1.0);
                match cell {
                    DuplicateCell::Inactive => {
                        draw_diagonal_hatching(snapshot, cx, ry, cw, rh, cell_bg);
                    }
                    DuplicateCell::Presence(present) => {
                        if *present {
                            if !is_source {
                                let tint_alpha = if pal.is_dark { 0.14 } else { 0.08 };
                                snapshot.append_color(&pal.accent.to_rgba(tint_alpha), &rect);
                            }
                            draw_checkmark(
                                snapshot,
                                cx + cw / 2.0,
                                ry + rh / 2.0,
                                pal.check_fg,
                                1.0,
                            );
                        }
                    }
                    DuplicateCell::Text {
                        label, is_empty, ..
                    } => {
                        if *is_empty {
                            if !is_source {
                                snapshot.append_color(&pal.warning.to_rgba(0.08), &rect);
                            }
                            self.draw_unassigned_cell(
                                snapshot,
                                label,
                                &fonts.regular,
                                pal.warning,
                                cell_bg.contrasting_text().blend(pal.warning, 0.55),
                                cx + CELL_H_PADDING,
                                ry,
                                avail_w,
                                rh,
                            );
                        } else {
                            self.draw_text(
                                snapshot,
                                label,
                                &fonts.regular,
                                cell_bg.contrasting_text(),
                                cx + CELL_H_PADDING,
                                ry,
                                avail_w,
                                rh,
                                pango::Alignment::Center,
                            );
                        }
                    }
                    DuplicateCell::Projected {
                        current_label,
                        current_is_empty,
                        ..
                    } => {
                        let (font, color) = if *current_is_empty {
                            (&fonts.regular, cell_bg.muted_text().blend(cell_bg, 0.20))
                        } else {
                            (&fonts.bold, cell_bg.contrasting_text())
                        };
                        self.draw_text(
                            snapshot,
                            current_label,
                            font,
                            color,
                            cx + CELL_H_PADDING,
                            ry,
                            avail_w,
                            rh,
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

        for disp_row in vis_rows.clone() {
            let ry = layout.row_y(disp_row);
            let is_last = disp_row + 1 == visible_rows.len();
            let color = if is_last {
                pal.border_strong
            } else {
                pal.border_light
            };
            let (r, g, b) = color.to_cairo();
            cr.set_source_rgb(r, g, b);
            cr.move_to(first_x, ry + layout.row_height - 0.5);
            cr.line_to(last_x, ry + layout.row_height - 0.5);
            let _ = cr.stroke();
        }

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
            if col_idx + 1 == data.periods.len() {
                let (r, g, b) = pal.border_strong.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(cx + cw - 0.5, top_y);
                cr.line_to(cx + cw - 0.5, bottom_y);
                let _ = cr.stroke();
            }
        }

        // Subtle accent side borders framing the source column
        if let Some(src_col) = data.source_col_idx()
            && vis_cols.contains(&src_col)
        {
            let cx = layout.col_x[src_col];
            let cw = layout.col_widths[src_col];
            let border_color = pal.accent.to_rgba(0.65);
            snapshot.append_color(
                &border_color,
                &graphene::Rect::new(cx as f32, top_y as f32, 1.5, (bottom_y - top_y) as f32),
            );
            snapshot.append_color(
                &border_color,
                &graphene::Rect::new(
                    (cx + cw - 1.5) as f32,
                    top_y as f32,
                    1.5,
                    (bottom_y - top_y) as f32,
                ),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text_diff(
        &self,
        snapshot: &gtk::Snapshot,
        before_label: &str,
        before_empty: bool,
        after_label: &str,
        after_empty: bool,
        fonts: &Fonts,
        bg: Rgb,
        warning: Rgb,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) {
        let arrow = " → ";
        let arrow_layout = self.create_pango_layout(Some(arrow));
        arrow_layout.set_font_description(Some(&fonts.bold));
        arrow_layout.set_single_paragraph_mode(true);
        let (arrow_w_i, arrow_h_i) = arrow_layout.pixel_size();
        let arrow_w = arrow_w_i as f64;

        let before_natural = self.measure_text_width(before_label, &fonts.regular);
        let after_natural = self.measure_text_width(after_label, &fonts.bold);

        let avail_for_labels = (width - arrow_w).max(8.0);
        let (before_w, after_w) = if before_natural + after_natural <= avail_for_labels {
            (before_natural, after_natural)
        } else {
            // Allocate space so both sides remain readable with ellipsization.
            let min_side = (avail_for_labels * 0.35).min(avail_for_labels / 2.0);
            let max_side = avail_for_labels - min_side;
            let b_w = if before_natural <= min_side {
                before_natural
            } else if after_natural <= min_side {
                (avail_for_labels - after_natural).min(max_side)
            } else {
                (avail_for_labels * 0.48).clamp(min_side, max_side)
            };
            let a_w = (avail_for_labels - b_w).max(4.0);
            (b_w, a_w)
        };

        let before_layout = self.create_pango_layout(Some(before_label));
        before_layout.set_font_description(Some(&fonts.regular));
        before_layout.set_single_paragraph_mode(true);
        before_layout.set_ellipsize(pango::EllipsizeMode::End);
        before_layout.set_width(((before_w + 1.0) * pango::SCALE as f64).round() as i32);

        let after_layout = self.create_pango_layout(Some(after_label));
        after_layout.set_font_description(Some(&fonts.bold));
        after_layout.set_single_paragraph_mode(true);
        after_layout.set_ellipsize(pango::EllipsizeMode::End);
        after_layout.set_width(((after_w + 1.0) * pango::SCALE as f64).round() as i32);

        let (bw_actual, bh_actual) = before_layout.pixel_size();
        let (aw_actual, ah_actual) = after_layout.pixel_size();
        let total_w = (bw_actual as f64 + arrow_w + aw_actual as f64).min(width);
        let start_x = x + ((width - total_w) / 2.0).max(0.0);

        let before_color = if before_empty {
            bg.muted_text().blend(warning, 0.45)
        } else {
            bg.muted_text()
        };
        let arrow_color = bg.contrasting_text().blend(warning, 0.35);
        let after_color = if after_empty {
            bg.contrasting_text().blend(warning, 0.5)
        } else {
            bg.contrasting_text()
        };

        snapshot.push_clip(&graphene::Rect::new(
            x as f32,
            y as f32,
            width as f32,
            height as f32,
        ));

        snapshot.save();
        snapshot.translate(&graphene::Point::new(
            start_x as f32,
            (y + (height - bh_actual as f64) / 2.0) as f32,
        ));
        snapshot.append_layout(&before_layout, &before_color.to_rgba(1.0));
        snapshot.restore();

        let arrow_x = start_x + bw_actual as f64;
        snapshot.save();
        snapshot.translate(&graphene::Point::new(
            arrow_x as f32,
            (y + (height - arrow_h_i as f64) / 2.0) as f32,
        ));
        snapshot.append_layout(&arrow_layout, &arrow_color.to_rgba(1.0));
        snapshot.restore();

        let after_x = arrow_x + arrow_w;
        snapshot.save();
        snapshot.translate(&graphene::Point::new(
            after_x as f32,
            (y + (height - ah_actual as f64) / 2.0) as f32,
        ));
        snapshot.append_layout(&after_layout, &after_color.to_rgba(1.0));
        snapshot.restore();

        snapshot.pop();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_stacked_text_diff(
        &self,
        snapshot: &gtk::Snapshot,
        before_label: &str,
        before_empty: bool,
        after_label: &str,
        after_empty: bool,
        fonts: &Fonts,
        bg: Rgb,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) {
        let before_layout = self.create_pango_layout(Some(before_label));
        before_layout.set_font_description(Some(&fonts.small));
        before_layout.set_single_paragraph_mode(true);
        before_layout.set_ellipsize(pango::EllipsizeMode::End);
        before_layout.set_alignment(pango::Alignment::Center);
        before_layout.set_width((width * pango::SCALE as f64).round() as i32);
        let attrs = pango::AttrList::new();
        attrs.insert(pango::AttrInt::new_strikethrough(true));
        before_layout.set_attributes(Some(&attrs));

        let after_layout = self.create_pango_layout(Some(after_label));
        let after_font = if after_empty {
            &fonts.small
        } else {
            &fonts.small_bold
        };
        after_layout.set_font_description(Some(after_font));
        after_layout.set_single_paragraph_mode(true);
        after_layout.set_ellipsize(pango::EllipsizeMode::End);
        after_layout.set_alignment(pango::Alignment::Center);
        after_layout.set_width((width * pango::SCALE as f64).round() as i32);

        let (_bw, bh) = before_layout.pixel_size();
        let (_aw, ah) = after_layout.pixel_size();
        let h1 = bh as f64;
        let h2 = ah as f64;
        let gap = 2.0;
        let top_y = y + (height - (h1 + gap + h2)) / 2.0;
        let bot_y = top_y + h1 + gap;

        let before_alpha = if before_empty { 0.58 } else { 0.65 };
        let before_color = bg.contrasting_text().to_rgba(before_alpha);
        let after_color = if after_empty {
            bg.muted_text().to_rgba(0.95)
        } else {
            bg.contrasting_text().to_rgba(1.0)
        };

        snapshot.push_clip(&graphene::Rect::new(
            x as f32,
            y as f32,
            width as f32,
            height as f32,
        ));

        snapshot.save();
        snapshot.translate(&graphene::Point::new(x as f32, top_y as f32));
        snapshot.append_layout(&before_layout, &before_color);
        snapshot.restore();

        snapshot.save();
        snapshot.translate(&graphene::Point::new(x as f32, bot_y as f32));
        snapshot.append_layout(&after_layout, &after_color);
        snapshot.restore();

        snapshot.pop();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_unassigned_cell(
        &self,
        snapshot: &gtk::Snapshot,
        label: &str,
        font: &pango::FontDescription,
        dot_color: Rgb,
        text_color: Rgb,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) {
        let dot_d = UNASSIGNED_DOT_RADIUS * 2.0;
        let max_text_w = width - dot_d - UNASSIGNED_DOT_GAP;
        if max_text_w < 8.0 {
            draw_dot(
                snapshot,
                x + width / 2.0,
                y + height / 2.0,
                UNASSIGNED_DOT_RADIUS,
                dot_color,
            );
            return;
        }

        let pango_layout = self.create_pango_layout(Some(label));
        pango_layout.set_font_description(Some(font));
        pango_layout.set_single_paragraph_mode(true);
        pango_layout.set_ellipsize(pango::EllipsizeMode::End);
        pango_layout.set_width((max_text_w * pango::SCALE as f64).round() as i32);

        let (tw, th) = pango_layout.pixel_size();
        let total_w = (dot_d + UNASSIGNED_DOT_GAP + tw as f64).min(width);
        let start_x = x + ((width - total_w) / 2.0).max(0.0);

        draw_dot(
            snapshot,
            start_x + UNASSIGNED_DOT_RADIUS,
            y + height / 2.0,
            UNASSIGNED_DOT_RADIUS,
            dot_color,
        );

        let text_x = start_x + dot_d + UNASSIGNED_DOT_GAP;
        let text_y = y + (height - th as f64) / 2.0;
        snapshot.save();
        snapshot.translate(&graphene::Point::new(text_x as f32, text_y as f32));
        snapshot.append_layout(&pango_layout, &text_color.to_rgba(1.0));
        snapshot.restore();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_left_columns(
        &self,
        snapshot: &gtk::Snapshot,
        data: &DuplicatePeriodDialogData,
        visible_rows: &[usize],
        layout: &DuplicateLayout,
        pal: &CanvasPalette,
        fonts: &Fonts,
        vis_rows: &Range<usize>,
    ) {
        if vis_rows.is_empty() || layout.left_col_widths.is_empty() {
            return;
        }

        let top_y = layout.row_y(vis_rows.start);
        let bottom_y = layout.row_y(vis_rows.end - 1) + layout.row_height;
        let rh = layout.row_height;

        for disp_row in vis_rows.clone() {
            let actual_row = visible_rows[disp_row];
            let row = &data.rows[actual_row];
            let ry = layout.row_y(disp_row);
            let bg = row.row_bg.unwrap_or_else(|| {
                if disp_row % 2 == 0 {
                    pal.stripe
                } else {
                    pal.background
                }
            });

            snapshot.append_color(
                &bg.to_rgba(1.0),
                &graphene::Rect::new(0.0, ry as f32, layout.frozen_left_w as f32, rh as f32),
            );

            for (col_idx, (&lx, &lw)) in layout
                .left_col_x
                .iter()
                .zip(&layout.left_col_widths)
                .enumerate()
            {
                let Some(label) = row.labels.get(col_idx) else {
                    continue;
                };
                let avail_w = (lw - CELL_H_PADDING * 2.0).max(1.0);
                if col_idx == 0
                    && let Some(sublabel) = &row.sublabel
                {
                    let title_y = ry + (rh - (ROW_TITLE_H + ROW_SUBLABEL_H)) / 2.0;
                    let sub_y = title_y + ROW_TITLE_H;
                    self.draw_text(
                        snapshot,
                        label,
                        &fonts.bold,
                        bg.contrasting_text(),
                        lx + CELL_H_PADDING,
                        title_y,
                        avail_w,
                        ROW_TITLE_H,
                        pango::Alignment::Left,
                    );
                    self.draw_text(
                        snapshot,
                        sublabel,
                        &fonts.small,
                        bg.muted_text(),
                        lx + CELL_H_PADDING,
                        sub_y,
                        avail_w,
                        ROW_SUBLABEL_H,
                        pango::Alignment::Left,
                    );
                } else {
                    self.draw_text(
                        snapshot,
                        label,
                        &fonts.regular,
                        bg.contrasting_text(),
                        lx + CELL_H_PADDING,
                        ry,
                        avail_w,
                        rh,
                        pango::Alignment::Left,
                    );
                }
            }
        }

        let cr = snapshot.append_cairo(&graphene::Rect::new(
            0.0,
            (top_y - 1.0) as f32,
            (layout.frozen_left_w + 1.0) as f32,
            (bottom_y - top_y + 2.0) as f32,
        ));
        cr.set_line_width(1.0);

        for disp_row in vis_rows.clone() {
            let ry = layout.row_y(disp_row);
            let is_last = disp_row + 1 == visible_rows.len();
            let color = if is_last {
                pal.border_strong
            } else {
                pal.border_light
            };
            let (r, g, b) = color.to_cairo();
            cr.set_source_rgb(r, g, b);
            cr.move_to(0.0, ry + rh - 0.5);
            cr.line_to(layout.frozen_left_w, ry + rh - 0.5);
            let _ = cr.stroke();
        }

        // Internal vertical dividers between left columns
        for &lx in layout.left_col_x.iter().skip(1) {
            let (r, g, b) = pal.border_light.to_cairo();
            cr.set_source_rgb(r, g, b);
            cr.move_to(lx + 0.5, top_y);
            cr.line_to(lx + 0.5, bottom_y);
            let _ = cr.stroke();
        }

        // Strong right divider of frozen left pane
        let (r, g, b) = pal.border_strong.to_cairo();
        cr.set_source_rgb(r, g, b);
        cr.move_to(layout.frozen_left_w - 0.5, top_y);
        cr.line_to(layout.frozen_left_w - 0.5, bottom_y);
        let _ = cr.stroke();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_top_headers(
        &self,
        snapshot: &gtk::Snapshot,
        data: &DuplicatePeriodDialogData,
        selected: &BTreeSet<PeriodId>,
        layout: &DuplicateLayout,
        pal: &CanvasPalette,
        fonts: &Fonts,
        vis_cols: &Range<usize>,
        hovered: HitTarget,
    ) {
        if vis_cols.is_empty() {
            return;
        }
        let first_x = layout.col_x[vis_cols.start];
        let last_col = vis_cols.end - 1;
        let last_x = layout.col_x[last_col] + layout.col_widths[last_col];

        for col_idx in vis_cols.clone() {
            let period = &data.periods[col_idx];
            let cx = layout.col_x[col_idx];
            let cw = layout.col_widths[col_idx];
            let is_source = period.is_source;
            let is_selected = !is_source && selected.contains(&period.period_id);
            let is_hovered = !is_source && hovered == HitTarget::ColHeader { col: col_idx };

            let header_bg = if is_source {
                pal.header_bg
                    .blend(pal.accent, if pal.is_dark { 0.24 } else { 0.16 })
            } else if is_selected {
                pal.header_bg
                    .blend(pal.accent, if pal.is_dark { 0.14 } else { 0.09 })
            } else {
                pal.header_bg
            };

            let rect = graphene::Rect::new(cx as f32, 0.0, cw as f32, layout.frozen_top_h as f32);
            snapshot.append_color(&header_bg.to_rgba(1.0), &rect);
            if is_hovered {
                snapshot.append_color(&pal.accent.to_rgba(0.11), &rect);
            }

            // Top stripe for source or selected targets
            if is_source {
                snapshot.append_color(
                    &pal.accent.to_rgba(1.0),
                    &graphene::Rect::new(cx as f32, 0.0, cw as f32, HEADER_TOP_STRIPE_H as f32),
                );
            } else if is_selected {
                snapshot.append_color(
                    &pal.accent.to_rgba(0.75),
                    &graphene::Rect::new(cx as f32, 0.0, cw as f32, HEADER_TOP_STRIPE_H as f32),
                );
            }

            let control_y = HEADER_TOP_STRIPE_H + 4.0;
            let title_y = control_y + HEADER_CONTROL_H;
            let subtitle_y = title_y + HEADER_TITLE_H;
            let avail_w = (cw - CELL_H_PADDING * 2.0).max(1.0);

            if is_source {
                // Crisp "Source" pill
                let pill_label = "Source";
                let label_w = self.measure_text_width(pill_label, &fonts.badge_bold);
                let pill_w = (label_w + 14.0).min(avail_w);
                let pill_h = 18.0;
                let pill_x = cx + (cw - pill_w) / 2.0;
                let pill_y = control_y + (HEADER_CONTROL_H - pill_h) / 2.0;
                draw_rounded_rect(
                    snapshot,
                    pill_x,
                    pill_y,
                    pill_w,
                    pill_h,
                    9.0,
                    Some((pal.accent, 0.92)),
                    None,
                );
                self.draw_text(
                    snapshot,
                    pill_label,
                    &fonts.badge_bold,
                    pal.accent.contrasting_text(),
                    pill_x + 4.0,
                    pill_y,
                    (pill_w - 8.0).max(1.0),
                    pill_h,
                    pango::Alignment::Center,
                );
            } else {
                // Crisp target checkbox
                let box_size = 16.0;
                let box_x = cx + (cw - box_size) / 2.0;
                let box_y = control_y + (HEADER_CONTROL_H - box_size) / 2.0;
                draw_checkbox(
                    snapshot,
                    box_x,
                    box_y,
                    box_size,
                    is_selected,
                    is_hovered,
                    *pal,
                );
            }

            self.draw_text(
                snapshot,
                &period.short_title,
                &fonts.bold,
                header_bg.contrasting_text(),
                cx + CELL_H_PADDING,
                title_y,
                avail_w,
                HEADER_TITLE_H,
                pango::Alignment::Center,
            );

            self.draw_text(
                snapshot,
                &period.subtitle,
                &fonts.small,
                header_bg.muted_text(),
                cx + CELL_H_PADDING,
                subtitle_y,
                avail_w,
                HEADER_SUBTITLE_H,
                pango::Alignment::Center,
            );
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
            if col_idx + 1 == data.periods.len() {
                let (r, g, b) = pal.border_strong.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(cx + cw - 0.5, 0.0);
                cr.line_to(cx + cw - 0.5, layout.frozen_top_h);
                let _ = cr.stroke();
            }
        }

        // Source column header accent side borders
        if let Some(src_col) = data.source_col_idx()
            && vis_cols.contains(&src_col)
        {
            let cx = layout.col_x[src_col];
            let cw = layout.col_widths[src_col];
            let border_color = pal.accent.to_rgba(0.65);
            snapshot.append_color(
                &border_color,
                &graphene::Rect::new(cx as f32, 0.0, 1.5, layout.frozen_top_h as f32),
            );
            snapshot.append_color(
                &border_color,
                &graphene::Rect::new((cx + cw - 1.5) as f32, 0.0, 1.5, layout.frozen_top_h as f32),
            );
        }

        // Hovered target column header outline
        if let HitTarget::ColHeader { col } = hovered
            && vis_cols.contains(&col)
            && data.periods.get(col).is_some_and(|p| !p.is_source)
        {
            let cx = layout.col_x[col];
            let cw = layout.col_widths[col];
            draw_cell_outline(snapshot, cx, 0.0, cw, layout.frozen_top_h, pal.accent, 1.5);
        }
    }

    fn draw_corner_header(
        &self,
        snapshot: &gtk::Snapshot,
        data: &DuplicatePeriodDialogData,
        layout: &DuplicateLayout,
        pal: &CanvasPalette,
        fonts: &Fonts,
    ) {
        if layout.left_col_widths.is_empty() {
            return;
        }
        snapshot.append_color(
            &pal.header_bg.to_rgba(1.0),
            &graphene::Rect::new(
                0.0,
                0.0,
                layout.frozen_left_w as f32,
                layout.frozen_top_h as f32,
            ),
        );

        let fg = pal.header_bg.contrasting_text();
        for (idx, title) in data.row_header_titles.iter().enumerate() {
            let lx = layout.left_col_x[idx];
            let lw = layout.left_col_widths[idx];
            self.draw_text(
                snapshot,
                title,
                &fonts.bold,
                fg,
                lx + CELL_H_PADDING,
                0.0,
                (lw - CELL_H_PADDING * 2.0).max(1.0),
                layout.frozen_top_h,
                pango::Alignment::Left,
            );
        }

        let cr = snapshot.append_cairo(&graphene::Rect::new(
            0.0,
            0.0,
            (layout.frozen_left_w + 1.0) as f32,
            (layout.frozen_top_h + 1.0) as f32,
        ));
        cr.set_line_width(1.0);

        for &lx in layout.left_col_x.iter().skip(1) {
            let (r, g, b) = pal.border_light.to_cairo();
            cr.set_source_rgb(r, g, b);
            cr.move_to(lx + 0.5, 0.0);
            cr.line_to(lx + 0.5, layout.frozen_top_h);
            let _ = cr.stroke();
        }

        let (r, g, b) = pal.border_strong.to_cairo();
        cr.set_source_rgb(r, g, b);
        cr.move_to(0.0, layout.frozen_top_h - 0.5);
        cr.line_to(layout.frozen_left_w, layout.frozen_top_h - 0.5);
        cr.move_to(layout.frozen_left_w - 0.5, 0.0);
        cr.line_to(layout.frozen_left_w - 0.5, layout.frozen_top_h);
        let _ = cr.stroke();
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

// === Vector Drawing Helpers ===

fn draw_rounded_rect(
    snapshot: &gtk::Snapshot,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    radius: f64,
    fill: Option<(Rgb, f64)>,
    stroke: Option<(Rgb, f64, f64)>,
) {
    let cr = snapshot.append_cairo(&graphene::Rect::new(
        (x - 2.0) as f32,
        (y - 2.0) as f32,
        (w + 4.0) as f32,
        (h + 4.0) as f32,
    ));
    let r = radius.min(w / 2.0).min(h / 2.0);
    let trace = |cr: &gtk::cairo::Context| {
        cr.new_sub_path();
        cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
        cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
        cr.arc(x + r, y + h - r, r, FRAC_PI_2, std::f64::consts::PI);
        cr.arc(x + r, y + r, r, std::f64::consts::PI, 3.0 * FRAC_PI_2);
        cr.close_path();
    };

    if let Some((color, alpha)) = fill {
        let (cr_r, cr_g, cr_b) = color.to_cairo();
        trace(&cr);
        cr.set_source_rgba(cr_r, cr_g, cr_b, alpha);
        let _ = cr.fill();
    }
    if let Some((color, alpha, line_width)) = stroke {
        let (cr_r, cr_g, cr_b) = color.to_cairo();
        trace(&cr);
        cr.set_source_rgba(cr_r, cr_g, cr_b, alpha);
        cr.set_line_width(line_width);
        let _ = cr.stroke();
    }
}

fn draw_checkbox(
    snapshot: &gtk::Snapshot,
    x: f64,
    y: f64,
    size: f64,
    checked: bool,
    hovered: bool,
    pal: CanvasPalette,
) {
    if checked {
        draw_rounded_rect(
            snapshot,
            x,
            y,
            size,
            size,
            4.0,
            Some((pal.accent, 1.0)),
            None,
        );
        draw_checkmark(
            snapshot,
            x + size / 2.0,
            y + size / 2.0,
            pal.accent.contrasting_text(),
            0.78,
        );
    } else {
        let border_color = if hovered {
            pal.accent
        } else {
            pal.checkbox_border
        };
        draw_rounded_rect(
            snapshot,
            x + 0.5,
            y + 0.5,
            size - 1.0,
            size - 1.0,
            4.0,
            Some((pal.checkbox_bg, 1.0)),
            Some((border_color, 1.0, if hovered { 1.75 } else { 1.5 })),
        );
    }
}

fn draw_checkmark(snapshot: &gtk::Snapshot, mid_x: f64, mid_y: f64, color: Rgb, scale: f64) {
    let half = 10.0 * scale;
    let cr = snapshot.append_cairo(&graphene::Rect::new(
        (mid_x - half) as f32,
        (mid_y - half) as f32,
        (half * 2.0) as f32,
        (half * 2.0) as f32,
    ));
    let (r, g, b) = color.to_cairo();
    cr.set_source_rgb(r, g, b);
    cr.set_line_width(2.0 * scale.max(0.85));
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.set_line_join(gtk::cairo::LineJoin::Round);

    cr.move_to(mid_x - 5.2 * scale, mid_y + 0.4 * scale);
    cr.line_to(mid_x - 1.4 * scale, mid_y + 4.2 * scale);
    cr.line_to(mid_x + 5.6 * scale, mid_y - 3.8 * scale);
    let _ = cr.stroke();
}

fn draw_cross(snapshot: &gtk::Snapshot, mid_x: f64, mid_y: f64, color: Rgb, scale: f64) {
    let half = 10.0 * scale;
    let cr = snapshot.append_cairo(&graphene::Rect::new(
        (mid_x - half) as f32,
        (mid_y - half) as f32,
        (half * 2.0) as f32,
        (half * 2.0) as f32,
    ));
    let (r, g, b) = color.to_cairo();
    cr.set_source_rgb(r, g, b);
    cr.set_line_width(2.0 * scale.max(0.85));
    cr.set_line_cap(gtk::cairo::LineCap::Round);

    let arm = 4.2 * scale;
    cr.move_to(mid_x - arm, mid_y - arm);
    cr.line_to(mid_x + arm, mid_y + arm);
    cr.move_to(mid_x + arm, mid_y - arm);
    cr.line_to(mid_x - arm, mid_y + arm);
    let _ = cr.stroke();
}

fn draw_right_arrow(snapshot: &gtk::Snapshot, mid_x: f64, mid_y: f64, color: Rgb) {
    let cr = snapshot.append_cairo(&graphene::Rect::new(
        (mid_x - 10.0) as f32,
        (mid_y - 8.0) as f32,
        20.0,
        16.0,
    ));
    let (r, g, b) = color.to_cairo();
    cr.set_source_rgba(r, g, b, 0.85);
    cr.set_line_width(1.6);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.set_line_join(gtk::cairo::LineJoin::Round);

    cr.move_to(mid_x - 5.5, mid_y);
    cr.line_to(mid_x + 5.0, mid_y);
    cr.move_to(mid_x + 1.8, mid_y - 3.2);
    cr.line_to(mid_x + 5.2, mid_y);
    cr.line_to(mid_x + 1.8, mid_y + 3.2);
    let _ = cr.stroke();
}

#[allow(clippy::too_many_arguments)]
fn draw_presence_diff(
    snapshot: &gtk::Snapshot,
    cx: f64,
    ry: f64,
    cw: f64,
    rh: f64,
    before: bool,
    after: bool,
    check_fg: Rgb,
    absent_fg: Rgb,
    arrow_fg: Rgb,
) {
    let mid_x = cx + cw / 2.0;
    let mid_y = ry + rh / 2.0;
    let offset = 18.0;

    if before {
        draw_checkmark(snapshot, mid_x - offset, mid_y, check_fg, 0.9);
    } else {
        draw_cross(snapshot, mid_x - offset, mid_y, absent_fg, 0.9);
    }

    draw_right_arrow(snapshot, mid_x, mid_y, arrow_fg);

    if after {
        draw_checkmark(snapshot, mid_x + offset, mid_y, check_fg, 0.9);
    } else {
        draw_cross(snapshot, mid_x + offset, mid_y, absent_fg, 0.9);
    }
}

fn draw_dot(snapshot: &gtk::Snapshot, cx: f64, cy: f64, radius: f64, color: Rgb) {
    let pad = radius + 1.0;
    let cr = snapshot.append_cairo(&graphene::Rect::new(
        (cx - pad) as f32,
        (cy - pad) as f32,
        (pad * 2.0) as f32,
        (pad * 2.0) as f32,
    ));
    let (r, g, b) = color.to_cairo();
    cr.set_source_rgb(r, g, b);
    cr.arc(cx, cy, radius, 0.0, TAU);
    let _ = cr.fill();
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

#[cfg(test)]
mod tests {
    use collomatique_state::Id;

    use super::super::model::{DuplicatePeriodColumn, DuplicatePeriodRow};
    use super::*;

    fn pid(n: u64) -> PeriodId {
        unsafe { PeriodId::new(n) }
    }

    #[test]
    fn layout_hit_tests_frozen_headers_and_scrolled_cells() {
        let data = DuplicatePeriodDialogData {
            title: String::from("Dupliquer la période P1"),
            subtitle: String::from("Test"),
            source_period_id: pid(1),
            row_header_titles: vec![String::from("Nom"), String::from("Prénom")],
            periods: (1..=4)
                .map(|i| DuplicatePeriodColumn {
                    period_id: pid(i),
                    short_title: format!("P{i}"),
                    subtitle: format!("Semaine {i}"),
                    full_label: format!("Période {i}"),
                    is_source: i == 1,
                })
                .collect(),
            rows: (0..10)
                .map(|r| DuplicatePeriodRow {
                    labels: vec![format!("Nom{r}"), format!("Prenom{r}")],
                    sublabel: None,
                    row_title: format!("Prenom{r} Nom{r}"),
                    row_bg: None,
                    is_relevant: true,
                    cells: vec![DuplicateCell::Presence(true); 4],
                })
                .collect(),
            inactive_tooltip: None,
            filter_relevant_label: None,
        };

        let hints = WidthHints {
            left_col_content_w: vec![90.0, 90.0],
            period_col_content_w: vec![80.0; 4],
            has_text_cells: false,
            has_projected_cells: false,
            has_row_sublabels: false,
        };
        let layout = DuplicateLayout::compute(&data, &hints, data.rows.len());
        let vw = 500.0;
        let vh = 260.0;

        assert_eq!(layout.row_height, COMPACT_ROW_HEIGHT);
        assert_eq!(layout.left_col_widths.len(), 2);

        // Corner header is not an interactive hit target.
        assert_eq!(
            layout.hit_test(10.0, 10.0, 50.0, 50.0, vw, vh),
            HitTarget::None
        );

        // Frozen column header follows scroll_x.
        assert_eq!(
            layout.hit_test(
                layout.frozen_left_w + 10.0,
                15.0,
                layout.col_widths[0],
                COMPACT_ROW_HEIGHT * 2.0,
                vw,
                vh,
            ),
            HitTarget::ColHeader { col: 1 }
        );

        // Frozen row header follows scroll_y.
        assert_eq!(
            layout.hit_test(
                10.0,
                layout.frozen_top_h + 10.0,
                layout.col_widths[0],
                COMPACT_ROW_HEIGHT * 3.0,
                vw,
                vh,
            ),
            HitTarget::RowHeader { row: 3 }
        );

        // Body cell follows both scrolls.
        assert_eq!(
            layout.hit_test(
                layout.frozen_left_w + 10.0,
                layout.frozen_top_h + 10.0,
                layout.col_widths[0],
                COMPACT_ROW_HEIGHT * 3.0,
                vw,
                vh,
            ),
            HitTarget::Cell { row: 3, col: 1 }
        );
    }

    #[test]
    fn layout_uses_tall_rows_for_projected_cells_and_keeps_column_widths_when_filtered() {
        let data = DuplicatePeriodDialogData {
            title: String::from("Dupliquer la période 1"),
            subtitle: String::from("Test"),
            source_period_id: pid(1),
            row_header_titles: vec![String::from("Nom"), String::from("Prénom")],
            periods: vec![
                DuplicatePeriodColumn {
                    period_id: pid(1),
                    short_title: String::from("P1"),
                    subtitle: String::from("Semaine 1"),
                    full_label: String::from("Période 1"),
                    is_source: true,
                },
                DuplicatePeriodColumn {
                    period_id: pid(2),
                    short_title: String::from("P2"),
                    subtitle: String::from("Semaine 2"),
                    full_label: String::from("Période 2"),
                    is_source: false,
                },
            ],
            rows: (0..6)
                .map(|r| DuplicatePeriodRow {
                    labels: vec![format!("Nom{r}"), format!("Prenom{r}")],
                    sublabel: None,
                    row_title: format!("Prenom{r} Nom{r}"),
                    row_bg: None,
                    is_relevant: r % 2 == 0,
                    cells: vec![
                        DuplicateCell::Projected {
                            current_label: String::from("Aucune"),
                            current_is_empty: true,
                            after_label: String::from("Aucune"),
                            after_is_empty: true,
                            is_changed: false,
                            tooltip_current: String::from("Aucune"),
                            tooltip_diff: String::new(),
                        };
                        2
                    ],
                })
                .collect(),
            inactive_tooltip: Some(String::from("Élève non concerné sur cette période")),
            filter_relevant_label: Some(String::from("Uniquement les élèves concernés")),
        };

        let hints = WidthHints {
            left_col_content_w: vec![90.0, 90.0],
            period_col_content_w: vec![80.0, 150.0],
            has_text_cells: false,
            has_projected_cells: true,
            has_row_sublabels: false,
        };

        let full_layout = DuplicateLayout::compute(&data, &hints, data.rows.len());
        let filtered_rows = data.visible_row_indices(true);
        let filtered_layout = DuplicateLayout::compute(&data, &hints, filtered_rows.len());

        assert_eq!(full_layout.row_height, TALL_ROW_HEIGHT);
        assert_eq!(filtered_layout.row_height, TALL_ROW_HEIGHT);
        assert_eq!(full_layout.col_widths[0], MIN_TEXT_COL_W);
        assert_eq!(full_layout.col_widths, filtered_layout.col_widths);
        assert_eq!(full_layout.left_col_widths, filtered_layout.left_col_widths);
        assert_eq!(full_layout.row_count, 6);
        assert_eq!(filtered_layout.row_count, 3);
        assert_eq!(
            filtered_layout.total_height,
            HEADER_HEIGHT + 3.0 * TALL_ROW_HEIGHT
        );
    }
}
