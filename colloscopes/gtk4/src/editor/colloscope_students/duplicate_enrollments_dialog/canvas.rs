//! Scrollable frozen-header table canvas for the 3D student enrollments period-duplication modal.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::f64::consts::FRAC_PI_2;
use std::ops::Range;

use gtk::gdk;
use gtk::glib;
use gtk::graphene;
use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, EventControllerExt, GestureExt, ObjectExt, SnapshotExt, WidgetExt,
};
use gtk::subclass::prelude::*;
use relm4::{adw, gtk};

use collomatique_state_colloscopes::PeriodId;

use crate::editor::canvas_zoom::{DEFAULT_ZOOM, clamp_zoom, scroll_after_zoom_1d, zoom_from_wheel};
use crate::editor::colloscope::Rgb;

use super::model::{DuplicateEnrollmentsDialogData, SourceCellState};

const WHEEL_SCROLL_STEP_PX: f64 = 48.0;
const FREEZE_SHADOW_SIZE: f64 = 6.0;
const CELL_H_PADDING: f64 = 10.0;

const HEADER_TOP_STRIPE_H: f64 = 3.0;
const HEADER_NAME_H: f64 = 22.0;
const HEADER_SUBLABEL_H: f64 = 16.0;
const HEADER_HEIGHT: f64 = 48.0;

const ROW_HEIGHT: f64 = 42.0;
const DIFF_LINE1_H: f64 = 18.0;
const DIFF_LINE2_H: f64 = 15.0;
const DIFF_LINES_GAP: f64 = 1.0;

const MIN_SURNAME_COL_W: f64 = 100.0;
const MAX_SURNAME_COL_W: f64 = 200.0;
const MIN_FIRSTNAME_COL_W: f64 = 100.0;
const MAX_FIRSTNAME_COL_W: f64 = 200.0;
const MIN_SUBJECT_COL_W: f64 = 92.0;
const MAX_SUBJECT_COL_W: f64 = 184.0;

const ABSENT_PILL_LABEL: &str = "Absent";
const ABSENT_PILL_H_PADDING: f64 = 5.0;
const ABSENT_PILL_GAP: f64 = 6.0;
const ABSENT_PILL_HEIGHT: f64 = 18.0;
const ABSENT_PILL_RADIUS: f64 = 5.0;
const ABSENT_PILL_MIN_FIRSTNAME_W: f64 = 24.0;

type ZoomChangedCallback = Box<dyn Fn(f64)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum HitTarget {
    #[default]
    None,
    SubjectHeader {
        col: usize,
    },
    RowHeader {
        row: usize,
    },
    Cell {
        row: usize,
        col: usize,
    },
}

#[derive(Debug, Clone, Default)]
struct WidthHints {
    max_surname_w: f64,
    max_firstname_w: f64,
    subject_col_content_w: Vec<f64>,
}

#[derive(Debug, Clone, Default)]
struct DuplicateEnrollmentsLayout {
    surname_col_w: f64,
    firstname_col_w: f64,
    frozen_left_w: f64,
    frozen_top_h: f64,
    col_x: Vec<f64>,
    col_widths: Vec<f64>,
    row_count: usize,
    total_width: f64,
    total_height: f64,
}

impl DuplicateEnrollmentsLayout {
    fn compute(data: &DuplicateEnrollmentsDialogData, hints: &WidthHints) -> Self {
        let surname_col_w = (hints.max_surname_w + CELL_H_PADDING * 2.0)
            .clamp(MIN_SURNAME_COL_W, MAX_SURNAME_COL_W)
            .round();
        let firstname_col_w = (hints.max_firstname_w + CELL_H_PADDING * 2.0)
            .clamp(MIN_FIRSTNAME_COL_W, MAX_FIRSTNAME_COL_W)
            .round();
        let frozen_left_w = surname_col_w + firstname_col_w;
        let frozen_top_h = HEADER_HEIGHT;

        let mut col_x = Vec::with_capacity(data.subjects.len());
        let mut col_widths = Vec::with_capacity(data.subjects.len());
        let mut x = frozen_left_w;
        for idx in 0..data.subjects.len() {
            let content_w = hints
                .subject_col_content_w
                .get(idx)
                .copied()
                .unwrap_or(80.0);
            let w = (content_w + CELL_H_PADDING * 2.0)
                .clamp(MIN_SUBJECT_COL_W, MAX_SUBJECT_COL_W)
                .round();
            col_x.push(x);
            col_widths.push(w);
            x += w;
        }

        let row_count = data.rows.len();
        let total_width = x;
        let total_height = frozen_top_h + row_count as f64 * ROW_HEIGHT;

        Self {
            surname_col_w,
            firstname_col_w,
            frozen_left_w,
            frozen_top_h,
            col_x,
            col_widths,
            row_count,
            total_width,
            total_height,
        }
    }

    fn row_y(&self, row: usize) -> f64 {
        self.frozen_top_h + row as f64 * ROW_HEIGHT
    }

    fn effective_freeze_left(&self, viewport_w: f64) -> bool {
        self.frozen_left_w > 0.0 && viewport_w > self.frozen_left_w + 90.0
    }

    fn effective_freeze_top(&self, viewport_h: f64) -> bool {
        viewport_h > self.frozen_top_h + ROW_HEIGHT * 2.0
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
        if self.row_count == 0 {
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
                .map(|col| HitTarget::SubjectHeader { col })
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
        if content_y < self.frozen_top_h {
            return None;
        }
        let idx = ((content_y - self.frozen_top_h) / ROW_HEIGHT).floor() as usize;
        (idx < self.row_count).then_some(idx)
    }
}

#[derive(Debug, Clone, Copy)]
struct CanvasPalette {
    is_dark: bool,
    background: Rgb,
    stripe: Rgb,
    header_bg: Rgb,
    unavailable_bg: Rgb,
    border_light: Rgb,
    border_strong: Rgb,
    text: Rgb,
    muted_text: Rgb,
    accent: Rgb,
    check_tint: Rgb,
    check_fg: Rgb,
    diff_tint: Rgb,
    diff_border: Rgb,
    diff_text: Rgb,
    diff_subtext: Rgb,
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
                unavailable_bg: Rgb::new(32, 32, 36),
                border_light: background.blend(contrast_target, 0.12),
                border_strong: background.blend(contrast_target, 0.28),
                text: Rgb::new(246, 246, 248),
                muted_text: Rgb::new(146, 146, 160),
                accent,
                check_tint: Rgb::new(87, 227, 137),
                check_fg: Rgb::new(87, 227, 137),
                diff_tint: Rgb::new(245, 166, 35),
                diff_border: Rgb::new(248, 196, 86),
                diff_text: Rgb::new(255, 214, 138),
                diff_subtext: Rgb::new(236, 188, 108),
            }
        } else {
            let background = Rgb::new(255, 255, 255);
            let contrast_target = Rgb::new(20, 24, 36);
            Self {
                is_dark: false,
                background,
                stripe: Rgb::new(247, 248, 250),
                header_bg: Rgb::new(242, 244, 247),
                unavailable_bg: Rgb::new(234, 236, 241),
                border_light: background.blend(contrast_target, 0.14),
                border_strong: background.blend(contrast_target, 0.34),
                text: Rgb::new(28, 28, 32),
                muted_text: Rgb::new(132, 136, 148),
                accent,
                check_tint: Rgb::new(46, 160, 82),
                check_fg: Rgb::new(38, 138, 72),
                diff_tint: Rgb::new(245, 166, 35),
                diff_border: Rgb::new(217, 119, 6),
                diff_text: Rgb::new(146, 68, 0),
                diff_subtext: Rgb::new(166, 88, 16),
            }
        }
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
        let small_size = ((base_size as f64) * 0.84).round() as i32;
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

mod imp {
    use super::*;

    pub struct DuplicateEnrollmentsCanvas {
        pub(super) data: RefCell<Option<DuplicateEnrollmentsDialogData>>,
        pub(super) selected_targets: RefCell<BTreeSet<PeriodId>>,
        pub(super) layout: RefCell<DuplicateEnrollmentsLayout>,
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
        pub(super) on_zoom_changed: RefCell<Option<ZoomChangedCallback>>,
        pub(super) style_handlers: RefCell<Vec<glib::SignalHandlerId>>,
    }

    impl Default for DuplicateEnrollmentsCanvas {
        fn default() -> Self {
            Self {
                data: RefCell::new(None),
                selected_targets: RefCell::new(BTreeSet::new()),
                layout: RefCell::new(DuplicateEnrollmentsLayout::default()),
                scroll_x: Cell::new(0.0),
                scroll_y: Cell::new(0.0),
                viewport_w: Cell::new(0.0),
                viewport_h: Cell::new(0.0),
                zoom: Cell::new(DEFAULT_ZOOM),
                pinch_start_zoom: Cell::new(DEFAULT_ZOOM),
                last_pointer: Cell::new(None),
                hovered: Cell::new(HitTarget::None),
                hadj: gtk::Adjustment::new(0.0, 0.0, 0.0, 48.0, 200.0, 0.0),
                vadj: gtk::Adjustment::new(0.0, 0.0, 0.0, ROW_HEIGHT, 160.0, 0.0),
                syncing_adj: Cell::new(false),
                on_zoom_changed: RefCell::new(None),
                style_handlers: RefCell::new(Vec::new()),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DuplicateEnrollmentsCanvas {
        const NAME: &'static str = "CollomatiqueDuplicateEnrollmentsCanvas";
        type Type = super::DuplicateEnrollmentsCanvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for DuplicateEnrollmentsCanvas {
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
                        obj.trigger_tooltip_query();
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
                        obj.trigger_tooltip_query();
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

    impl WidgetImpl for DuplicateEnrollmentsCanvas {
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

            let obj_weak = self.obj().downgrade();
            glib::idle_add_local_once(move || {
                if let Some(obj) = obj_weak.upgrade() {
                    obj.sync_adjustments();
                }
            });
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw_snapshot(snapshot);
        }
    }
}

glib::wrapper! {
    pub struct DuplicateEnrollmentsCanvas(ObjectSubclass<imp::DuplicateEnrollmentsCanvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for DuplicateEnrollmentsCanvas {
    fn default() -> Self {
        Self::new()
    }
}

impl DuplicateEnrollmentsCanvas {
    pub fn new() -> Self {
        glib::Object::new()
    }

    pub fn hadjustment(&self) -> gtk::Adjustment {
        self.imp().hadj.clone()
    }

    pub fn vadjustment(&self) -> gtk::Adjustment {
        self.imp().vadj.clone()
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
        data: Option<DuplicateEnrollmentsDialogData>,
        selected_targets: &BTreeSet<PeriodId>,
    ) {
        let layout = match &data {
            Some(d) => {
                let hints = self.measure_width_hints(d);
                DuplicateEnrollmentsLayout::compute(d, &hints)
            }
            None => DuplicateEnrollmentsLayout::default(),
        };

        let imp = self.imp();
        *imp.data.borrow_mut() = data;
        *imp.selected_targets.borrow_mut() = selected_targets.clone();
        *imp.layout.borrow_mut() = layout;
        imp.scroll_x.set(0.0);
        imp.scroll_y.set(0.0);
        imp.hovered.set(HitTarget::None);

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
        layout.set_single_paragraph_mode(true);
        layout.pixel_size().0 as f64
    }

    fn measure_width_hints(&self, data: &DuplicateEnrollmentsDialogData) -> WidthHints {
        let fonts = Fonts::from_base(self.base_font());

        let mut max_surname_w = self.measure_text_width("Nom", &fonts.bold);
        let mut max_firstname_w = self.measure_text_width("Prénom", &fonts.bold);
        let absent_pill_w = self.measure_text_width(ABSENT_PILL_LABEL, &fonts.badge_bold)
            + ABSENT_PILL_H_PADDING * 2.0;

        for row in &data.rows {
            max_surname_w =
                max_surname_w.max(self.measure_text_width(&row.surname, &fonts.regular));
            let mut firstname_w = self.measure_text_width(&row.firstname, &fonts.regular);
            if row.student_absent_on_source {
                firstname_w += ABSENT_PILL_GAP + absent_pill_w;
            }
            max_firstname_w = max_firstname_w.max(firstname_w);
        }

        // Measure diff arrow strings once using the exact bold font used when drawing.
        let enroll_arrow_w = self.measure_text_width("✗ → ✓", &fonts.bold);
        let unenroll_arrow_w = self.measure_text_width("✓ → ✗", &fonts.bold);

        let mut subject_col_content_w = Vec::with_capacity(data.subjects.len());
        for (col_idx, subj) in data.subjects.iter().enumerate() {
            let mut max_w = self.measure_text_width(&subj.name, &fonts.bold).max(
                self.measure_text_width(&subj.sublabel, &fonts.small)
                    .min(110.0),
            );
            for row_idx in 0..data.rows.len() {
                if let Some(potential) = data.potential_cell_diff(row_idx, col_idx) {
                    let arrow_w = if potential.after {
                        enroll_arrow_w
                    } else {
                        unenroll_arrow_w
                    };
                    let mut periods_w =
                        self.measure_text_width(&potential.periods_summary, &fonts.small);
                    if potential.changed_target_labels.len() > 3 {
                        // When > 3 targets can change, `periods_summary` compacts to `"N pér."`,
                        // which is narrower than a 3-target selection like `"P10, P11, P12"`.
                        // Measure the 3 widest labels joined together so selecting 3 targets
                        // never ellipsizes prematurely.
                        let mut by_width: Vec<(&str, f64)> = potential
                            .changed_target_labels
                            .iter()
                            .map(|lbl| (lbl.as_str(), self.measure_text_width(lbl, &fonts.small)))
                            .collect();
                        by_width.sort_by(|a, b| b.1.total_cmp(&a.1));
                        let widest_three = by_width
                            .into_iter()
                            .take(3)
                            .map(|(lbl, _)| lbl)
                            .collect::<Vec<_>>()
                            .join(", ");
                        periods_w =
                            periods_w.max(self.measure_text_width(&widest_three, &fonts.small));
                    }
                    max_w = max_w.max(arrow_w).max(periods_w);
                }
            }
            subject_col_content_w.push(max_w);
        }

        WidthHints {
            max_surname_w,
            max_firstname_w,
            subject_col_content_w,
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
        if imp.hovered.get() != target {
            imp.hovered.set(target);
            self.queue_draw();
        }
    }

    fn handle_leave(&self) {
        let imp = self.imp();
        imp.last_pointer.set(None);
        if imp.hovered.replace(HitTarget::None) != HitTarget::None {
            self.queue_draw();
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

        let text = match target {
            HitTarget::SubjectHeader { col } => data.subject_header_tooltip(col),
            HitTarget::RowHeader { row } => data.row_header_tooltip(row),
            HitTarget::Cell { row, col } => data.cell_tooltip(row, col, &selected),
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
        if data.rows.is_empty() || data.subjects.is_empty() {
            return;
        }

        let layout = imp.layout.borrow();
        let selected = imp.selected_targets.borrow();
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
                snapshot, data, &selected, &layout, &pal, &fonts, &vis_rows, &vis_cols, hovered,
            );
            if !freeze_left {
                self.draw_left_columns(snapshot, data, &layout, &pal, &fonts, &vis_rows, hovered);
            }
            if !freeze_top {
                self.draw_top_headers(snapshot, data, &layout, &pal, &fonts, &vis_cols, hovered);
            }
            if !freeze_left && !freeze_top {
                self.draw_corner_header(snapshot, &layout, &pal, &fonts);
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
                self.draw_left_columns(snapshot, data, &layout, &pal, &fonts, &vis_rows, hovered);
                snapshot.restore();
                snapshot.pop();
            }

            // 3. Frozen top subject headers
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
                self.draw_top_headers(snapshot, data, &layout, &pal, &fonts, &vis_cols, hovered);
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
                self.draw_corner_header(snapshot, &layout, &pal, &fonts);
                snapshot.restore();
                snapshot.pop();
            }

            // 5. Drop shadows along active freeze lines when scrolled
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
        data: &DuplicateEnrollmentsDialogData,
        selected: &BTreeSet<PeriodId>,
        layout: &DuplicateEnrollmentsLayout,
        pal: &CanvasPalette,
        fonts: &Fonts,
        vis_rows: &Range<usize>,
        vis_cols: &Range<usize>,
        hovered: HitTarget,
    ) {
        if vis_rows.is_empty() || vis_cols.is_empty() {
            return;
        }

        let first_x = layout.col_x[vis_cols.start];
        let last_col = vis_cols.end - 1;
        let last_x = layout.col_x[last_col] + layout.col_widths[last_col];
        let top_y = layout.row_y(vis_rows.start);
        let bottom_y = layout.row_y(vis_rows.end - 1) + ROW_HEIGHT;

        let hovered_row = match hovered {
            HitTarget::RowHeader { row } | HitTarget::Cell { row, .. } => Some(row),
            _ => None,
        };
        let hovered_col = match hovered {
            HitTarget::SubjectHeader { col } | HitTarget::Cell { col, .. } => Some(col),
            _ => None,
        };

        for row_idx in vis_rows.clone() {
            let row = &data.rows[row_idx];
            let ry = layout.row_y(row_idx);
            let base_bg = if row_idx % 2 == 0 {
                pal.stripe
            } else {
                pal.background
            };
            let is_hovered_row = hovered_row == Some(row_idx);

            for col_idx in vis_cols.clone() {
                let cell = &row.cells[col_idx];
                let cx = layout.col_x[col_idx];
                let cw = layout.col_widths[col_idx];
                let rect = graphene::Rect::new(cx as f32, ry as f32, cw as f32, ROW_HEIGHT as f32);
                let is_hovered_cell = hovered
                    == HitTarget::Cell {
                        row: row_idx,
                        col: col_idx,
                    };
                let is_hovered_col = hovered_col == Some(col_idx);

                match cell.source {
                    SourceCellState::Inactive { .. } => {
                        snapshot.append_color(&pal.unavailable_bg.to_rgba(1.0), &rect);
                        draw_diagonal_hatching(snapshot, cx, ry, cw, ROW_HEIGHT, pal.is_dark);
                    }
                    SourceCellState::Active { enrolled } => {
                        if let Some(diff) = data.cell_diff(row_idx, col_idx, selected) {
                            let diff_bg =
                                base_bg.blend(pal.diff_tint, if pal.is_dark { 0.28 } else { 0.22 });
                            snapshot.append_color(&diff_bg.to_rgba(1.0), &rect);
                            // Crisp left accent bar + subtle amber inset border
                            snapshot.append_color(
                                &pal.diff_border.to_rgba(0.92),
                                &graphene::Rect::new(
                                    (cx + 0.5) as f32,
                                    ry as f32,
                                    2.5,
                                    ROW_HEIGHT as f32,
                                ),
                            );
                            draw_cell_outline(
                                snapshot,
                                cx,
                                ry,
                                cw,
                                ROW_HEIGHT,
                                pal.diff_border,
                                1.0,
                                0.55,
                            );

                            let avail_w = (cw - CELL_H_PADDING * 2.0).max(1.0);
                            let cell_clip = graphene::Rect::new(
                                (cx + 3.0) as f32,
                                ry as f32,
                                (cw - 4.0).max(1.0) as f32,
                                ROW_HEIGHT as f32,
                            );
                            let total_text_h = DIFF_LINE1_H + DIFF_LINES_GAP + DIFF_LINE2_H;
                            let line1_y = ry + (ROW_HEIGHT - total_text_h) / 2.0;
                            let line2_y = line1_y + DIFF_LINE1_H + DIFF_LINES_GAP;

                            let arrow_label = if diff.after {
                                "✗ → ✓"
                            } else {
                                "✓ → ✗"
                            };

                            snapshot.push_clip(&cell_clip);
                            self.draw_text(
                                snapshot,
                                arrow_label,
                                &fonts.bold,
                                pal.diff_text,
                                cx + CELL_H_PADDING,
                                line1_y,
                                avail_w,
                                DIFF_LINE1_H,
                                pango::Alignment::Center,
                            );
                            self.draw_text(
                                snapshot,
                                &diff.periods_summary,
                                &fonts.small,
                                pal.diff_subtext,
                                cx + CELL_H_PADDING,
                                line2_y,
                                avail_w,
                                DIFF_LINE2_H,
                                pango::Alignment::Center,
                            );
                            snapshot.pop();
                        } else if enrolled {
                            let check_bg = base_bg
                                .blend(pal.check_tint, if pal.is_dark { 0.14 } else { 0.11 });
                            snapshot.append_color(&check_bg.to_rgba(1.0), &rect);
                            if is_hovered_row {
                                snapshot.append_color(&pal.accent.to_rgba(0.05), &rect);
                            } else if is_hovered_col {
                                snapshot.append_color(&pal.accent.to_rgba(0.035), &rect);
                            }
                            self.draw_text(
                                snapshot,
                                "✓",
                                &fonts.bold,
                                pal.check_fg,
                                cx + CELL_H_PADDING,
                                ry,
                                (cw - CELL_H_PADDING * 2.0).max(1.0),
                                ROW_HEIGHT,
                                pango::Alignment::Center,
                            );
                        } else {
                            snapshot.append_color(&base_bg.to_rgba(1.0), &rect);
                            if is_hovered_row {
                                snapshot.append_color(&pal.accent.to_rgba(0.05), &rect);
                            } else if is_hovered_col {
                                snapshot.append_color(&pal.accent.to_rgba(0.035), &rect);
                            }
                            self.draw_text(
                                snapshot,
                                "✗",
                                &fonts.regular,
                                pal.muted_text,
                                cx + CELL_H_PADDING,
                                ry,
                                (cw - CELL_H_PADDING * 2.0).max(1.0),
                                ROW_HEIGHT,
                                pango::Alignment::Center,
                            );
                        }
                    }
                }

                if is_hovered_cell {
                    snapshot.append_color(&pal.accent.to_rgba(0.07), &rect);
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
            let is_last = row_idx + 1 == data.rows.len();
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
            if col_idx + 1 == data.subjects.len() {
                let (r, g, b) = pal.border_strong.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(cx + cw - 0.5, top_y);
                cr.line_to(cx + cw - 0.5, bottom_y);
                let _ = cr.stroke();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_left_columns(
        &self,
        snapshot: &gtk::Snapshot,
        data: &DuplicateEnrollmentsDialogData,
        layout: &DuplicateEnrollmentsLayout,
        pal: &CanvasPalette,
        fonts: &Fonts,
        vis_rows: &Range<usize>,
        hovered: HitTarget,
    ) {
        if vis_rows.is_empty() {
            return;
        }

        let top_y = layout.row_y(vis_rows.start);
        let bottom_y = layout.row_y(vis_rows.end - 1) + ROW_HEIGHT;
        let fx = layout.surname_col_w;

        let hovered_row = match hovered {
            HitTarget::RowHeader { row } | HitTarget::Cell { row, .. } => Some(row),
            _ => None,
        };

        let absent_pill_w = self.measure_text_width(ABSENT_PILL_LABEL, &fonts.badge_bold)
            + ABSENT_PILL_H_PADDING * 2.0;

        for row_idx in vis_rows.clone() {
            let row = &data.rows[row_idx];
            let ry = layout.row_y(row_idx);
            let bg = if row_idx % 2 == 0 {
                pal.stripe
            } else {
                pal.background
            };
            let rect = graphene::Rect::new(
                0.0,
                ry as f32,
                layout.frozen_left_w as f32,
                ROW_HEIGHT as f32,
            );
            snapshot.append_color(&bg.to_rgba(1.0), &rect);

            if hovered_row == Some(row_idx) {
                snapshot.append_color(&pal.accent.to_rgba(0.08), &rect);
                snapshot.append_color(
                    &pal.accent.to_rgba(0.85),
                    &graphene::Rect::new(0.0, ry as f32, 3.0, ROW_HEIGHT as f32),
                );
            }

            let fg = if row.student_absent_on_source {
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

            let full_firstname_w = (layout.firstname_col_w - CELL_H_PADDING * 2.0).max(1.0);
            if row.student_absent_on_source {
                let avail_firstname_w = (layout.firstname_col_w
                    - CELL_H_PADDING * 2.0
                    - absent_pill_w
                    - ABSENT_PILL_GAP)
                    .max(0.0);
                if avail_firstname_w >= ABSENT_PILL_MIN_FIRSTNAME_W {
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
                    let pill_x = fx + layout.firstname_col_w - CELL_H_PADDING - absent_pill_w;
                    self.draw_absent_pill(
                        snapshot,
                        &fonts.badge_bold,
                        pal,
                        pill_x,
                        ry,
                        absent_pill_w,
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

        let cr = snapshot.append_cairo(&graphene::Rect::new(
            0.0,
            (top_y - 1.0) as f32,
            (layout.frozen_left_w + 1.0) as f32,
            (bottom_y - top_y + 2.0) as f32,
        ));
        cr.set_line_width(1.0);

        for row_idx in vis_rows.clone() {
            let ry = layout.row_y(row_idx);
            let is_last = row_idx + 1 == data.rows.len();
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
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_absent_pill(
        &self,
        snapshot: &gtk::Snapshot,
        font: &pango::FontDescription,
        pal: &CanvasPalette,
        pill_x: f64,
        row_y: f64,
        pill_w: f64,
        row_h: f64,
    ) {
        let pango_layout = self.create_pango_layout(Some(ABSENT_PILL_LABEL));
        pango_layout.set_font_description(Some(font));
        pango_layout.set_single_paragraph_mode(true);

        let (tw, th) = pango_layout.pixel_size();
        let pill_h = ABSENT_PILL_HEIGHT.min(row_h - 6.0);
        let pill_y = row_y + (row_h - pill_h) / 2.0;

        draw_rounded_pill(
            snapshot,
            pill_x,
            pill_y,
            pill_w,
            pill_h,
            ABSENT_PILL_RADIUS,
            pal.muted_text,
            0.14,
            0.22,
        );

        let tx = pill_x + (pill_w - tw as f64) / 2.0;
        let ty = pill_y + (pill_h - th as f64) / 2.0;
        snapshot.save();
        snapshot.translate(&graphene::Point::new(tx as f32, ty as f32));
        snapshot.append_layout(&pango_layout, &pal.muted_text.to_rgba(1.0));
        snapshot.restore();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_top_headers(
        &self,
        snapshot: &gtk::Snapshot,
        data: &DuplicateEnrollmentsDialogData,
        layout: &DuplicateEnrollmentsLayout,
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

        let hovered_col = match hovered {
            HitTarget::SubjectHeader { col } | HitTarget::Cell { col, .. } => Some(col),
            _ => None,
        };

        for col_idx in vis_cols.clone() {
            let subj = &data.subjects[col_idx];
            let cx = layout.col_x[col_idx];
            let cw = layout.col_widths[col_idx];
            let rect = graphene::Rect::new(cx as f32, 0.0, cw as f32, layout.frozen_top_h as f32);
            snapshot.append_color(&pal.header_bg.to_rgba(1.0), &rect);

            if hovered_col == Some(col_idx) {
                snapshot.append_color(&pal.accent.to_rgba(0.08), &rect);
            }

            let stripe_color = if subj.inactive_on_source {
                pal.muted_text.to_rgba(0.30)
            } else {
                pal.accent.to_rgba(0.80)
            };
            snapshot.append_color(
                &stripe_color,
                &graphene::Rect::new(cx as f32, 0.0, cw as f32, HEADER_TOP_STRIPE_H as f32),
            );

            let fg = if subj.inactive_on_source {
                pal.muted_text
            } else {
                pal.text
            };
            let avail_w = (cw - CELL_H_PADDING * 2.0).max(1.0);
            let name_y = HEADER_TOP_STRIPE_H + 3.0;
            let sub_y = name_y + HEADER_NAME_H;

            self.draw_text(
                snapshot,
                &subj.name,
                &fonts.bold,
                fg,
                cx + CELL_H_PADDING,
                name_y,
                avail_w,
                HEADER_NAME_H,
                pango::Alignment::Center,
            );
            self.draw_text(
                snapshot,
                &subj.sublabel,
                &fonts.small,
                pal.muted_text,
                cx + CELL_H_PADDING,
                sub_y,
                avail_w,
                HEADER_SUBLABEL_H,
                pango::Alignment::Center,
            );

            if hovered_col == Some(col_idx) {
                snapshot.append_color(
                    &pal.accent.to_rgba(0.85),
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
            if col_idx + 1 == data.subjects.len() {
                let (r, g, b) = pal.border_strong.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(cx + cw - 0.5, 0.0);
                cr.line_to(cx + cw - 0.5, layout.frozen_top_h);
                let _ = cr.stroke();
            }
        }
    }

    fn draw_corner_header(
        &self,
        snapshot: &gtk::Snapshot,
        layout: &DuplicateEnrollmentsLayout,
        pal: &CanvasPalette,
        fonts: &Fonts,
    ) {
        snapshot.append_color(
            &pal.header_bg.to_rgba(1.0),
            &graphene::Rect::new(
                0.0,
                0.0,
                layout.frozen_left_w as f32,
                layout.frozen_top_h as f32,
            ),
        );

        let fx = layout.surname_col_w;
        self.draw_text(
            snapshot,
            "Nom",
            &fonts.bold,
            pal.text,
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
            pal.text,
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

fn draw_diagonal_hatching(snapshot: &gtk::Snapshot, x: f64, y: f64, w: f64, h: f64, is_dark: bool) {
    let cr = snapshot.append_cairo(&graphene::Rect::new(x as f32, y as f32, w as f32, h as f32));
    cr.rectangle(x, y, w, h);
    cr.clip();

    let (r, g, b) = if is_dark {
        (1.0, 1.0, 1.0)
    } else {
        (0.15, 0.17, 0.22)
    };
    cr.set_source_rgba(r, g, b, 0.10);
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

#[allow(clippy::too_many_arguments)]
fn draw_cell_outline(
    snapshot: &gtk::Snapshot,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    color: Rgb,
    line_width: f64,
    alpha: f64,
) {
    let cr = snapshot.append_cairo(&graphene::Rect::new(x as f32, y as f32, w as f32, h as f32));
    let (r, g, b) = color.to_cairo();
    cr.set_source_rgba(r, g, b, alpha);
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

    use super::super::model::{
        EnrollmentPreviewCell, EnrollmentPreviewRow, EnrollmentPreviewSubject, TargetCellOutcome,
        TargetPeriodInfo,
    };
    use super::*;

    fn pid(n: u64) -> PeriodId {
        unsafe { PeriodId::new(n) }
    }

    #[test]
    fn layout_hit_tests_frozen_headers_and_scrolled_cells() {
        let data = DuplicateEnrollmentsDialogData {
            title: String::from("Dupliquer la période 1"),
            subtitle: String::from("Test"),
            source_period_id: pid(1),
            source_index: 0,
            source_title: String::from("Période 1"),
            source_full_label: String::from("Période 1"),
            target_periods: vec![TargetPeriodInfo {
                period_id: pid(2),
                period_index: 1,
                title: String::from("Période 2"),
                short_label: String::from("P2"),
                full_label: String::from("Période 2"),
            }],
            subjects: (0..4)
                .map(|i| EnrollmentPreviewSubject {
                    name: format!("Matière {i}"),
                    sublabel: String::from("5/10"),
                    inactive_on_source: false,
                })
                .collect(),
            rows: (0..10)
                .map(|r| EnrollmentPreviewRow {
                    surname: format!("Nom{r}"),
                    firstname: format!("Prenom{r}"),
                    full_name: format!("Prenom{r} Nom{r}"),
                    student_absent_on_source: false,
                    cells: (0..4)
                        .map(|_| EnrollmentPreviewCell {
                            source: SourceCellState::Active { enrolled: true },
                            per_target: vec![TargetCellOutcome::Unchanged { enrolled: true }],
                        })
                        .collect(),
                })
                .collect(),
        };

        let hints = WidthHints {
            max_surname_w: 90.0,
            max_firstname_w: 90.0,
            subject_col_content_w: vec![80.0; 4],
        };
        let layout = DuplicateEnrollmentsLayout::compute(&data, &hints);
        let vw = 560.0;
        let vh = 320.0;

        assert_eq!(layout.frozen_top_h, HEADER_HEIGHT);
        assert_eq!(layout.col_widths.len(), 4);

        // Corner header is not an interactive hit target.
        assert_eq!(
            layout.hit_test(10.0, 10.0, 50.0, 50.0, vw, vh),
            HitTarget::None
        );

        // Frozen top subject header follows scroll_x.
        assert_eq!(
            layout.hit_test(
                layout.frozen_left_w + 10.0,
                15.0,
                layout.col_widths[0],
                ROW_HEIGHT * 2.0,
                vw,
                vh,
            ),
            HitTarget::SubjectHeader { col: 1 }
        );

        // Frozen left student row header follows scroll_y.
        assert_eq!(
            layout.hit_test(
                10.0,
                layout.frozen_top_h + 10.0,
                layout.col_widths[0],
                ROW_HEIGHT * 3.0,
                vw,
                vh,
            ),
            HitTarget::RowHeader { row: 3 }
        );

        // Body cell follows both scroll axes.
        assert_eq!(
            layout.hit_test(
                layout.frozen_left_w + 10.0,
                layout.frozen_top_h + 10.0,
                layout.col_widths[0],
                ROW_HEIGHT * 3.0,
                vw,
                vh,
            ),
            HitTarget::Cell { row: 3, col: 1 }
        );
    }
}
