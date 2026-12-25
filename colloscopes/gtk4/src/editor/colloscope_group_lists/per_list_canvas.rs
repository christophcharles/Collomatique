use std::cell::{Cell, RefCell};

use gtk::gdk;
use gtk::glib;
use gtk::graphene;
use gtk::pango;
use gtk::prelude::{
    EventControllerExt, GestureDragExt, GestureExt, GestureSingleExt, ObjectExt, SnapshotExt,
    WidgetExt,
};
use gtk::subclass::prelude::*;
use relm4::gtk;

use collomatique_state_colloscopes::StudentId;

use super::per_list_layout::{
    CELL_H_PADDING, HEADER_TOP_STRIPE_H, HitTarget, MIN_VESSEL_W, PANE_GAP, PerListLayout,
    PerListWidthHints, PerListWidthOverrides, Rect, ResizeHandle, SCROLLBAR_WIDTH, ScrollbarPane,
    USER_MAX_COL_W, USER_MIN_COL_W, VESSEL_ROW_HEIGHT,
};
use super::per_list_model::{DropTarget, PerListModel};
use crate::editor::canvas_zoom::{
    DEFAULT_ZOOM, clamp_zoom, scale_rect_to_gdk, scroll_after_zoom_1d, zoom_from_wheel,
};
use crate::editor::colloscope::Rgb;

const WHEEL_SCROLL_STEP_PX: f64 = 48.0;
const FREEZE_SHADOW_SIZE: f64 = 6.0;
const DRAG_THRESHOLD_PX: f64 = 6.0;
const AUTO_SCROLL_MARGIN_PX: f64 = 38.0;
const AUTO_SCROLL_MAX_SPEED_PX: f64 = 12.0;
const CARD_RADIUS: f64 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OpenPopoverTarget {
    Student(StudentId),
    Group(u32),
}

#[derive(Debug, Clone)]
enum DragMode {
    None,
    Resize {
        handle: ResizeHandle,
        start_val: f64,
    },
    Scrollbar {
        pane: ScrollbarPane,
        start_scroll_y: f64,
        drag_scale: f64,
    },
    PendingStudent {
        student_id: StudentId,
        label: String,
        source: DropTarget,
        start_x: f64,
        start_y: f64,
    },
    ActiveStudent {
        student_id: StudentId,
        label: String,
        source: DropTarget,
        start_x: f64,
        start_y: f64,
        cur_x: f64,
        cur_y: f64,
        target: Option<DropTarget>,
    },
}

type StudentClickCallback = Box<dyn Fn(StudentId, gdk::Rectangle)>;
type GroupClickCallback = Box<dyn Fn(u32, gdk::Rectangle)>;
type StudentDropCallback = Box<dyn Fn(StudentId, DropTarget)>;
type ScrolledCallback = Box<dyn Fn()>;
type VesselWidthChangedCallback = Box<dyn Fn()>;
type ZoomChangedCallback = Box<dyn Fn(f64)>;

mod imp {
    use super::*;

    pub struct PerGroupListCanvas {
        pub(super) model: RefCell<PerListModel>,
        pub(super) layout: RefCell<PerListLayout>,
        pub(super) width_hints: RefCell<PerListWidthHints>,
        pub(super) width_overrides: Cell<PerListWidthOverrides>,
        pub(super) frozen: Cell<bool>,
        pub(super) groups_scroll_y: Cell<f64>,
        pub(super) vessel_scroll_y: Cell<f64>,
        pub(super) viewport_w: Cell<f64>,
        pub(super) viewport_h: Cell<f64>,
        pub(super) zoom: Cell<f64>,
        pub(super) pinch_start_zoom: Cell<f64>,
        pub(super) footer_min_w: Cell<f64>,
        pub(super) footer_h: Cell<f64>,
        pub(super) last_notified_vessel_w: Cell<f64>,
        pub(super) hovered: Cell<HitTarget>,
        pub(super) hovered_resize: Cell<Option<ResizeHandle>>,
        pub(super) hovered_scrollbar: Cell<Option<ScrollbarPane>>,
        pub(super) last_pointer: Cell<Option<(f64, f64)>>,
        pub(super) drag_mode: RefCell<DragMode>,
        pub(super) suppress_click: Cell<bool>,
        pub(super) open_target: Cell<Option<OpenPopoverTarget>>,
        pub(super) auto_scroll_source: RefCell<Option<glib::SourceId>>,
        pub(super) on_student_clicked: RefCell<Option<StudentClickCallback>>,
        pub(super) on_group_clicked: RefCell<Option<GroupClickCallback>>,
        pub(super) on_student_dropped: RefCell<Option<StudentDropCallback>>,
        pub(super) on_scrolled: RefCell<Option<ScrolledCallback>>,
        pub(super) on_vessel_width_changed: RefCell<Option<VesselWidthChangedCallback>>,
        pub(super) on_zoom_changed: RefCell<Option<ZoomChangedCallback>>,
    }

    impl Default for PerGroupListCanvas {
        fn default() -> Self {
            Self {
                model: RefCell::new(PerListModel::default()),
                layout: RefCell::new(PerListLayout::default()),
                width_hints: RefCell::new(PerListWidthHints::default()),
                width_overrides: Cell::new(PerListWidthOverrides::default()),
                frozen: Cell::new(true),
                groups_scroll_y: Cell::new(0.0),
                vessel_scroll_y: Cell::new(0.0),
                viewport_w: Cell::new(0.0),
                viewport_h: Cell::new(0.0),
                zoom: Cell::new(DEFAULT_ZOOM),
                pinch_start_zoom: Cell::new(DEFAULT_ZOOM),
                footer_min_w: Cell::new(0.0),
                footer_h: Cell::new(0.0),
                last_notified_vessel_w: Cell::new(0.0),
                hovered: Cell::new(HitTarget::None),
                hovered_resize: Cell::new(None),
                hovered_scrollbar: Cell::new(None),
                last_pointer: Cell::new(None),
                drag_mode: RefCell::new(DragMode::None),
                suppress_click: Cell::new(false),
                open_target: Cell::new(None),
                auto_scroll_source: RefCell::new(None),
                on_student_clicked: RefCell::new(None),
                on_group_clicked: RefCell::new(None),
                on_student_dropped: RefCell::new(None),
                on_scrolled: RefCell::new(None),
                on_vessel_width_changed: RefCell::new(None),
                on_zoom_changed: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PerGroupListCanvas {
        const NAME: &'static str = "CollomatiquePerGroupListCanvas";
        type Type = super::PerGroupListCanvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for PerGroupListCanvas {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_hexpand(true);
            obj.set_vexpand(true);
            obj.set_focusable(true);
            obj.set_overflow(gtk::Overflow::Hidden);
            obj.set_has_tooltip(true);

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

            // Drag gesture: resize dividers, scrollbars, and student drag & drop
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

            // Click gesture: double-click divider reset, scrollbar track jump, & cell popovers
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

            // Scroll controller: independent vertical scroll on left table vs right vessel (+ Ctrl-wheel zoom)
            let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
            {
                let obj_weak = obj.downgrade();
                scroll.connect_scroll(move |ctrl, _dx, dy| {
                    let Some(obj) = obj_weak.upgrade() else {
                        return glib::Propagation::Proceed;
                    };
                    obj.handle_scroll(ctrl, dy)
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

            obj.connect_unmap(|widget| {
                widget.stop_auto_scroll();
            });
        }

        fn dispose(&self) {
            self.obj().stop_auto_scroll();
        }
    }

    impl WidgetImpl for PerGroupListCanvas {
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            let vw = width.max(0) as f64;
            let vh = height.max(0) as f64;
            if (self.viewport_w.get() - vw).abs() > 0.5 || (self.viewport_h.get() - vh).abs() > 0.5
            {
                self.viewport_w.set(vw);
                self.viewport_h.set(vh);
                self.obj().recompute_layout(false);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw_snapshot(snapshot);
        }
    }
}

glib::wrapper! {
    pub struct PerGroupListCanvas(ObjectSubclass<imp::PerGroupListCanvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for PerGroupListCanvas {
    fn default() -> Self {
        Self::new()
    }
}

impl PerGroupListCanvas {
    pub fn new() -> Self {
        glib::Object::new()
    }

    pub fn set_on_student_clicked<F>(&self, f: F)
    where
        F: Fn(StudentId, gdk::Rectangle) + 'static,
    {
        *self.imp().on_student_clicked.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_group_clicked<F>(&self, f: F)
    where
        F: Fn(u32, gdk::Rectangle) + 'static,
    {
        *self.imp().on_group_clicked.borrow_mut() = Some(Box::new(f));
    }

    pub(super) fn set_on_student_dropped<F>(&self, f: F)
    where
        F: Fn(StudentId, DropTarget) + 'static,
    {
        *self.imp().on_student_dropped.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_scrolled<F>(&self, f: F)
    where
        F: Fn() + 'static,
    {
        *self.imp().on_scrolled.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_vessel_width_changed<F>(&self, f: F)
    where
        F: Fn() + 'static,
    {
        *self.imp().on_vessel_width_changed.borrow_mut() = Some(Box::new(f));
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

    fn set_zoom_at(&self, new_zoom: f64, _anchor_x: f64, anchor_y: f64, notify_cb: bool) {
        let imp = self.imp();
        let old_zoom = imp.zoom.get();
        let new_zoom = clamp_zoom(new_zoom);
        if (new_zoom - old_zoom).abs() < 1e-4 {
            return;
        }

        let frozen = imp.frozen.get();
        let (groups_frozen_top, vessel_frozen_top) = {
            let layout = imp.layout.borrow();
            let g_top = if layout.effective_freeze_top(frozen) {
                layout.groups_header_h
            } else {
                0.0
            };
            (g_top, layout.vessel_header_h)
        };

        let new_groups_sy = scroll_after_zoom_1d(
            imp.groups_scroll_y.get(),
            old_zoom,
            new_zoom,
            anchor_y,
            groups_frozen_top,
        );
        let new_vessel_sy = scroll_after_zoom_1d(
            imp.vessel_scroll_y.get(),
            old_zoom,
            new_zoom,
            anchor_y,
            vessel_frozen_top,
        );

        imp.zoom.set(new_zoom);
        imp.groups_scroll_y.set(new_groups_sy);
        imp.vessel_scroll_y.set(new_vessel_sy);

        self.recompute_layout(true);
        self.notify_scrolled();

        if notify_cb && let Some(cb) = imp.on_zoom_changed.borrow().as_ref() {
            cb(new_zoom);
        }
    }

    pub fn vessel_width(&self) -> f64 {
        let imp = self.imp();
        imp.layout.borrow().vessel_card.width * imp.zoom.get()
    }

    pub fn set_footer_min_width(&self, min_w: f64) {
        let mw = min_w.max(0.0);
        let imp = self.imp();
        if (imp.footer_min_w.get() - mw).abs() > 0.5 {
            imp.footer_min_w.set(mw);
            self.recompute_layout(false);
        }
    }

    pub fn set_footer_height(&self, height: f64) {
        let h = height.max(0.0);
        let imp = self.imp();
        if (imp.footer_h.get() - h).abs() > 0.5 {
            imp.footer_h.set(h);
            self.recompute_layout(false);
        }
    }

    pub(super) fn set_model(&self, model: PerListModel) {
        let hints = self.measure_width_hints(&model);
        let imp = self.imp();
        let list_changed = imp.model.borrow().group_list_id != model.group_list_id;

        *imp.width_hints.borrow_mut() = hints;
        *imp.model.borrow_mut() = model;

        if list_changed {
            imp.groups_scroll_y.set(0.0);
            imp.vessel_scroll_y.set(0.0);
            self.cancel_drag();
        }

        if matches!(*imp.drag_mode.borrow(), DragMode::None) {
            imp.hovered.set(HitTarget::None);
            imp.hovered_resize.set(None);
            imp.hovered_scrollbar.set(None);
            self.set_cursor_from_name(None);
        }

        self.recompute_layout(true);
    }

    pub fn set_frozen(&self, frozen: bool) {
        let imp = self.imp();
        if imp.frozen.get() != frozen {
            imp.frozen.set(frozen);
            imp.hovered.set(HitTarget::None);
            self.queue_draw();
        }
    }

    pub(super) fn set_open_target(&self, target: Option<OpenPopoverTarget>) {
        let imp = self.imp();
        if imp.open_target.get() != target {
            imp.open_target.set(target);
            self.queue_draw();
        }
    }

    fn cancel_drag(&self) {
        self.stop_auto_scroll();
        let imp = self.imp();
        *imp.drag_mode.borrow_mut() = DragMode::None;
        self.set_cursor_from_name(None);
    }

    fn recompute_layout(&self, notify_overlay: bool) {
        let imp = self.imp();
        let z = imp.zoom.get();
        let vw = imp.viewport_w.get() / z;
        let vh = imp.viewport_h.get() / z;
        let footer_min_w = imp.footer_min_w.get() / z;
        let footer_h = imp.footer_h.get() / z;
        let layout = PerListLayout::compute(
            &imp.model.borrow(),
            &imp.width_hints.borrow(),
            &imp.width_overrides.get(),
            vw,
            vh,
            footer_min_w,
            footer_h,
        );
        let new_vessel_w = layout.vessel_card.width * z;
        let clamped_groups = layout.clamp_groups_scroll(imp.groups_scroll_y.get());
        let clamped_vessel = layout.clamp_vessel_scroll(imp.vessel_scroll_y.get());
        imp.groups_scroll_y.set(clamped_groups);
        imp.vessel_scroll_y.set(clamped_vessel);
        *imp.layout.borrow_mut() = layout;

        let prev_w = imp.last_notified_vessel_w.get();
        if (new_vessel_w - prev_w).abs() > 0.5 {
            imp.last_notified_vessel_w.set(new_vessel_w);
            if notify_overlay && let Some(cb) = imp.on_vessel_width_changed.borrow().as_ref() {
                cb();
            }
        }
        self.queue_draw();
    }

    fn notify_scrolled(&self) {
        if let Some(cb) = self.imp().on_scrolled.borrow().as_ref() {
            cb();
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

    fn measure_width_hints(&self, model: &PerListModel) -> PerListWidthHints {
        let fonts = Fonts::from_base(self.base_font());

        let mut max_group_label_w = self.measure_text_width("Groupe", &fonts.bold);
        let mut max_surname_w = self.measure_text_width("Nom", &fonts.bold);
        let mut max_firstname_w = self.measure_text_width("Prénom", &fonts.bold);

        for group in &model.groups {
            max_group_label_w =
                max_group_label_w.max(self.measure_text_width(&group.label, &fonts.bold));
            max_group_label_w =
                max_group_label_w.max(self.measure_text_width(&group.count_label, &fonts.small));
            for student in &group.students {
                max_surname_w =
                    max_surname_w.max(self.measure_text_width(&student.surname, &fonts.regular));
                max_firstname_w = max_firstname_w
                    .max(self.measure_text_width(&student.firstname, &fonts.regular));
            }
        }
        for student in &model.unassigned {
            max_surname_w =
                max_surname_w.max(self.measure_text_width(&student.surname, &fonts.regular));
            max_firstname_w =
                max_firstname_w.max(self.measure_text_width(&student.firstname, &fonts.regular));
        }

        PerListWidthHints {
            max_group_label_w,
            max_surname_w,
            max_firstname_w,
        }
    }

    // === Input Handling ===

    fn handle_motion(&self, x: f64, y: f64) {
        let imp = self.imp();
        imp.last_pointer.set(Some((x, y)));
        if !matches!(*imp.drag_mode.borrow(), DragMode::None) {
            return;
        }

        let z = imp.zoom.get();
        let lx = x / z;
        let ly = y / z;
        let groups_sy = imp.groups_scroll_y.get();
        let vessel_sy = imp.vessel_scroll_y.get();
        let frozen = imp.frozen.get();

        // 1. Scrollbar hover
        let sb = imp.layout.borrow().hit_test_scrollbar(lx, ly, frozen);
        if sb.is_some() {
            let changed = imp.hovered_scrollbar.replace(sb) != sb
                || imp.hovered_resize.replace(None).is_some()
                || imp.hovered.replace(HitTarget::None) != HitTarget::None;
            self.set_cursor_from_name(None);
            if changed {
                self.queue_draw();
            }
            return;
        }
        let had_sb = imp.hovered_scrollbar.replace(None).is_some();

        // 2. Resize handle hover
        let resize = imp
            .layout
            .borrow()
            .hit_test_resize_handle(lx, ly, groups_sy, frozen);
        if resize.is_some() {
            let changed = imp.hovered_resize.replace(resize) != resize
                || imp.hovered.replace(HitTarget::None) != HitTarget::None
                || had_sb;
            self.set_cursor_from_name(Some("col-resize"));
            if changed {
                self.queue_draw();
            }
            return;
        }
        let had_resize = imp.hovered_resize.replace(None).is_some();

        // 3. Content hover
        let target =
            imp.layout
                .borrow()
                .hit_test(lx, ly, groups_sy, vessel_sy, frozen, &imp.model.borrow());
        let cursor = match target {
            HitTarget::GroupStudent { .. } | HitTarget::VesselStudent { .. } => Some("grab"),
            HitTarget::GroupCell { .. } | HitTarget::EmptyGroupBody { .. } => Some("pointer"),
            _ => None,
        };
        self.set_cursor_from_name(cursor);

        if imp.hovered.replace(target) != target || had_resize || had_sb {
            self.queue_draw();
        }
    }

    fn handle_leave(&self) {
        let imp = self.imp();
        imp.last_pointer.set(None);
        if !matches!(*imp.drag_mode.borrow(), DragMode::None) {
            return;
        }
        let changed = imp.hovered.replace(HitTarget::None) != HitTarget::None
            || imp.hovered_resize.take().is_some()
            || imp.hovered_scrollbar.take().is_some();
        self.set_cursor_from_name(None);
        if changed {
            self.queue_draw();
        }
    }

    fn handle_drag_begin(&self, start_x: f64, start_y: f64) {
        let imp = self.imp();
        let z = imp.zoom.get();
        let lx = start_x / z;
        let ly = start_y / z;
        let groups_sy = imp.groups_scroll_y.get();
        let vessel_sy = imp.vessel_scroll_y.get();
        let frozen = imp.frozen.get();

        // 1. Scrollbar drag
        if let Some(pane) = imp.layout.borrow().hit_test_scrollbar(lx, ly, frozen) {
            let layout = imp.layout.borrow();
            let (track, thumb, start_scroll, max_scroll) = match pane {
                ScrollbarPane::Groups => (
                    layout.groups_scrollbar_track(frozen),
                    layout.groups_scrollbar_thumb(groups_sy, frozen),
                    groups_sy,
                    layout.max_groups_scroll_y(),
                ),
                ScrollbarPane::Vessel => (
                    layout.vessel_scrollbar_track(),
                    layout.vessel_scrollbar_thumb(vessel_sy),
                    vessel_sy,
                    layout.max_vessel_scroll_y(),
                ),
            };
            if let (Some(track), Some(thumb)) = (track, thumb)
                && max_scroll > 0.5
            {
                let travel = (track.height - (thumb.height + 4.0)).max(1.0);
                let drag_scale = max_scroll / travel;
                // If user clicked outside the thumb, jump the scroll to center the thumb there first.
                let effective_start_scroll = if !thumb.contains(lx, ly) {
                    let ratio = ((ly - track.y - thumb.height / 2.0) / travel).clamp(0.0, 1.0);
                    let jumped = ratio * max_scroll;
                    match pane {
                        ScrollbarPane::Groups => imp.groups_scroll_y.set(jumped),
                        ScrollbarPane::Vessel => imp.vessel_scroll_y.set(jumped),
                    }
                    self.notify_scrolled();
                    self.queue_draw();
                    jumped
                } else {
                    start_scroll
                };
                *imp.drag_mode.borrow_mut() = DragMode::Scrollbar {
                    pane,
                    start_scroll_y: effective_start_scroll,
                    drag_scale,
                };
                imp.suppress_click.set(true);
                return;
            }
        }

        // 2. Column / pane divider resize
        if let Some(handle) = imp
            .layout
            .borrow()
            .hit_test_resize_handle(lx, ly, groups_sy, frozen)
        {
            let start_val = {
                let layout = imp.layout.borrow();
                match handle {
                    ResizeHandle::GroupCol => layout.group_col_w,
                    ResizeHandle::SurnameCol => layout.surname_col_w,
                    ResizeHandle::PaneSplit => layout.vessel_card.width,
                }
            };
            *imp.drag_mode.borrow_mut() = DragMode::Resize { handle, start_val };
            imp.hovered_resize.set(Some(handle));
            imp.hovered.set(HitTarget::None);
            imp.suppress_click.set(true);
            self.set_cursor_from_name(Some("col-resize"));
            self.notify_scrolled();
            self.queue_draw();
            return;
        }

        // 3. Potential student drag (commits to ActiveStudent once pointer moves past DRAG_THRESHOLD_PX)
        let target =
            imp.layout
                .borrow()
                .hit_test(lx, ly, groups_sy, vessel_sy, frozen, &imp.model.borrow());
        let student_info = {
            let model = imp.model.borrow();
            match target {
                HitTarget::GroupStudent {
                    group_idx,
                    student_idx,
                } => model.groups.get(group_idx).and_then(|g| {
                    g.students.get(student_idx).map(|s| {
                        (
                            s.student_id,
                            s.full_name.clone(),
                            DropTarget::Group(g.group_index),
                        )
                    })
                }),
                HitTarget::VesselStudent { idx } => model
                    .unassigned
                    .get(idx)
                    .map(|s| (s.student_id, s.full_name.clone(), DropTarget::Unassigned)),
                _ => None,
            }
        };
        if let Some((student_id, label, source)) = student_info {
            *imp.drag_mode.borrow_mut() = DragMode::PendingStudent {
                student_id,
                label,
                source,
                start_x: lx,
                start_y: ly,
            };
        }
    }

    fn handle_drag_update(&self, offset_x: f64, offset_y: f64) {
        let imp = self.imp();
        let z = imp.zoom.get();
        let mode_snapshot = imp.drag_mode.borrow().clone();
        match mode_snapshot {
            DragMode::None => {}
            DragMode::Scrollbar {
                pane,
                start_scroll_y,
                drag_scale,
            } => {
                let layout = imp.layout.borrow();
                let new_sy = start_scroll_y + (offset_y / z) * drag_scale;
                let changed = match pane {
                    ScrollbarPane::Groups => {
                        let clamped = layout.clamp_groups_scroll(new_sy);
                        if (clamped - imp.groups_scroll_y.get()).abs() > 0.01 {
                            imp.groups_scroll_y.set(clamped);
                            true
                        } else {
                            false
                        }
                    }
                    ScrollbarPane::Vessel => {
                        let clamped = layout.clamp_vessel_scroll(new_sy);
                        if (clamped - imp.vessel_scroll_y.get()).abs() > 0.01 {
                            imp.vessel_scroll_y.set(clamped);
                            true
                        } else {
                            false
                        }
                    }
                };
                if changed {
                    self.notify_scrolled();
                    self.queue_draw();
                }
            }
            DragMode::Resize { handle, start_val } => {
                let dx = offset_x / z;
                let mut overrides = imp.width_overrides.get();
                match handle {
                    ResizeHandle::GroupCol => {
                        overrides.group_col_w = Some(
                            (start_val + dx)
                                .clamp(USER_MIN_COL_W, USER_MAX_COL_W)
                                .round(),
                        );
                    }
                    ResizeHandle::SurnameCol => {
                        overrides.surname_col_w = Some(
                            (start_val + dx)
                                .clamp(USER_MIN_COL_W, USER_MAX_COL_W)
                                .round(),
                        );
                    }
                    ResizeHandle::PaneSplit => {
                        let (log_vw, _) = self.logical_viewport();
                        let min_vessel = MIN_VESSEL_W.max(imp.footer_min_w.get() / z);
                        let max_vessel = (log_vw - PANE_GAP - 200.0).max(min_vessel);
                        overrides.vessel_w =
                            Some((start_val - dx).clamp(min_vessel, max_vessel).round());
                    }
                }
                if imp.width_overrides.get() != overrides {
                    imp.width_overrides.set(overrides);
                    self.recompute_layout(true);
                }
            }
            DragMode::PendingStudent {
                student_id,
                label,
                source,
                start_x,
                start_y,
            } => {
                if offset_x.hypot(offset_y) < DRAG_THRESHOLD_PX {
                    return;
                }
                let cur_x = start_x + offset_x / z;
                let cur_y = start_y + offset_y / z;
                let target = imp.layout.borrow().hit_test_drop_target(
                    cur_x,
                    cur_y,
                    imp.groups_scroll_y.get(),
                    imp.frozen.get(),
                    &imp.model.borrow(),
                );
                *imp.drag_mode.borrow_mut() = DragMode::ActiveStudent {
                    student_id,
                    label,
                    source,
                    start_x,
                    start_y,
                    cur_x,
                    cur_y,
                    target,
                };
                imp.suppress_click.set(true);
                imp.hovered.set(HitTarget::None);
                self.set_cursor_from_name(Some("grabbing"));
                self.notify_scrolled();
                self.ensure_auto_scroll();
                self.queue_draw();
            }
            DragMode::ActiveStudent {
                start_x, start_y, ..
            } => {
                self.update_active_student_drag(start_x, start_y, offset_x, offset_y);
            }
        }
    }

    fn update_active_student_drag(&self, start_x: f64, start_y: f64, offset_x: f64, offset_y: f64) {
        let imp = self.imp();
        let z = imp.zoom.get();
        let cur_x = start_x + offset_x / z;
        let cur_y = start_y + offset_y / z;
        let target = imp.layout.borrow().hit_test_drop_target(
            cur_x,
            cur_y,
            imp.groups_scroll_y.get(),
            imp.frozen.get(),
            &imp.model.borrow(),
        );
        if let DragMode::ActiveStudent {
            cur_x: ref mut x,
            cur_y: ref mut y,
            target: ref mut t,
            ..
        } = *imp.drag_mode.borrow_mut()
        {
            *x = cur_x;
            *y = cur_y;
            *t = target;
        }
        self.queue_draw();
    }

    fn handle_drag_end(&self, commit_drop: bool) {
        self.stop_auto_scroll();
        let imp = self.imp();
        let prev = std::mem::replace(&mut *imp.drag_mode.borrow_mut(), DragMode::None);
        match prev {
            DragMode::None => {}
            DragMode::Scrollbar { .. } => {
                self.queue_draw();
            }
            DragMode::Resize { .. } => {
                imp.hovered_resize.set(None);
                self.set_cursor_from_name(None);
                self.queue_draw();
            }
            DragMode::PendingStudent { .. } => {
                // Did not move past threshold — click_released will handle opening popover.
            }
            DragMode::ActiveStudent {
                student_id,
                source,
                target,
                ..
            } => {
                self.set_cursor_from_name(None);
                self.queue_draw();
                if commit_drop
                    && let Some(drop_target) = target
                    && drop_target != source
                    && let Some(cb) = imp.on_student_dropped.borrow().as_ref()
                {
                    cb(student_id, drop_target);
                }
            }
        }
    }

    fn ensure_auto_scroll(&self) {
        let imp = self.imp();
        if imp.auto_scroll_source.borrow().is_some() {
            return;
        }
        let obj_weak = self.downgrade();
        let source_id = glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
            let Some(obj) = obj_weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if obj.tick_auto_scroll() {
                glib::ControlFlow::Continue
            } else {
                obj.imp().auto_scroll_source.borrow_mut().take();
                glib::ControlFlow::Break
            }
        });
        *imp.auto_scroll_source.borrow_mut() = Some(source_id);
    }

    fn stop_auto_scroll(&self) {
        if let Some(source_id) = self.imp().auto_scroll_source.borrow_mut().take() {
            source_id.remove();
        }
    }

    fn tick_auto_scroll(&self) -> bool {
        let imp = self.imp();
        let (cur_x, cur_y) = match *imp.drag_mode.borrow() {
            DragMode::ActiveStudent { cur_x, cur_y, .. } => (cur_x, cur_y),
            _ => return false,
        };

        let frozen = imp.frozen.get();
        let mut scrolled = false;
        {
            let layout = imp.layout.borrow();
            if layout.groups_card.contains(cur_x, cur_y) {
                let top_edge = if layout.effective_freeze_top(frozen) {
                    layout.groups_header_h
                } else {
                    0.0
                };
                let bot_edge = layout.viewport_h;
                let delta = edge_scroll_delta(cur_y, top_edge, bot_edge);
                if delta.abs() > 0.01 {
                    let old_sy = imp.groups_scroll_y.get();
                    let new_sy = layout.clamp_groups_scroll(old_sy + delta);
                    if (new_sy - old_sy).abs() > 0.01 {
                        imp.groups_scroll_y.set(new_sy);
                        scrolled = true;
                    }
                }
            } else if layout.vessel_body_rect.contains(cur_x, cur_y) {
                let top_edge = layout.vessel_body_rect.y;
                let bot_edge = layout.vessel_body_rect.y + layout.vessel_body_rect.height;
                let delta = edge_scroll_delta(cur_y, top_edge, bot_edge);
                if delta.abs() > 0.01 {
                    let old_sy = imp.vessel_scroll_y.get();
                    let new_sy = layout.clamp_vessel_scroll(old_sy + delta);
                    if (new_sy - old_sy).abs() > 0.01 {
                        imp.vessel_scroll_y.set(new_sy);
                        scrolled = true;
                    }
                }
            }
        }

        if scrolled {
            let target = imp.layout.borrow().hit_test_drop_target(
                cur_x,
                cur_y,
                imp.groups_scroll_y.get(),
                frozen,
                &imp.model.borrow(),
            );
            if let DragMode::ActiveStudent {
                target: ref mut t, ..
            } = *imp.drag_mode.borrow_mut()
            {
                *t = target;
            }
            self.queue_draw();
        }
        true
    }

    fn handle_click_pressed(&self, gesture: &gtk::GestureClick, n_press: i32, x: f64, y: f64) {
        let imp = self.imp();
        let z = imp.zoom.get();
        let lx = x / z;
        let ly = y / z;
        let groups_sy = imp.groups_scroll_y.get();
        let frozen = imp.frozen.get();

        if imp
            .layout
            .borrow()
            .hit_test_scrollbar(lx, ly, frozen)
            .is_some()
        {
            imp.suppress_click.set(true);
            return;
        }

        if let Some(handle) = imp
            .layout
            .borrow()
            .hit_test_resize_handle(lx, ly, groups_sy, frozen)
        {
            imp.suppress_click.set(true);
            if n_press == 2 {
                *imp.drag_mode.borrow_mut() = DragMode::None;
                imp.hovered_resize.set(None);
                self.set_cursor_from_name(None);
                let mut overrides = imp.width_overrides.get();
                match handle {
                    ResizeHandle::GroupCol => overrides.group_col_w = None,
                    ResizeHandle::SurnameCol => overrides.surname_col_w = None,
                    ResizeHandle::PaneSplit => overrides.vessel_w = None,
                }
                imp.width_overrides.set(overrides);
                self.notify_scrolled();
                self.recompute_layout(true);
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
            DragMode::Resize { .. } | DragMode::Scrollbar { .. } | DragMode::ActiveStudent { .. }
        ) {
            return;
        }

        let z = imp.zoom.get();
        let lx = x / z;
        let ly = y / z;
        let groups_sy = imp.groups_scroll_y.get();
        let vessel_sy = imp.vessel_scroll_y.get();
        let frozen = imp.frozen.get();
        let target =
            imp.layout
                .borrow()
                .hit_test(lx, ly, groups_sy, vessel_sy, frozen, &imp.model.borrow());

        match target {
            HitTarget::GroupCell { group_idx } | HitTarget::EmptyGroupBody { group_idx } => {
                let Some(group_index) = imp
                    .model
                    .borrow()
                    .groups
                    .get(group_idx)
                    .map(|g| g.group_index)
                else {
                    return;
                };
                let Some(rect) = imp
                    .layout
                    .borrow()
                    .group_cell_viewport_rect(group_idx, groups_sy, frozen)
                else {
                    return;
                };
                if let Some(cb) = imp.on_group_clicked.borrow().as_ref() {
                    cb(
                        group_index,
                        scale_rect_to_gdk(rect.x, rect.y, rect.width, rect.height, z),
                    );
                }
            }
            HitTarget::GroupStudent {
                group_idx,
                student_idx,
            } => {
                let Some(student_id) = imp
                    .model
                    .borrow()
                    .groups
                    .get(group_idx)
                    .and_then(|g| g.students.get(student_idx))
                    .map(|s| s.student_id)
                else {
                    return;
                };
                let Some(rect) = imp.layout.borrow().group_student_viewport_rect(
                    group_idx,
                    student_idx,
                    groups_sy,
                    frozen,
                ) else {
                    return;
                };
                if let Some(cb) = imp.on_student_clicked.borrow().as_ref() {
                    cb(
                        student_id,
                        scale_rect_to_gdk(rect.x, rect.y, rect.width, rect.height, z),
                    );
                }
            }
            HitTarget::VesselStudent { idx } => {
                let Some(student_id) = imp.model.borrow().unassigned.get(idx).map(|s| s.student_id)
                else {
                    return;
                };
                let Some(rect) = imp
                    .layout
                    .borrow()
                    .vessel_student_viewport_rect(idx, vessel_sy)
                else {
                    return;
                };
                if let Some(cb) = imp.on_student_clicked.borrow().as_ref() {
                    cb(
                        student_id,
                        scale_rect_to_gdk(rect.x, rect.y, rect.width, rect.height, z),
                    );
                }
            }
            HitTarget::VesselBody | HitTarget::Header | HitTarget::None => {}
        }
    }

    fn handle_scroll(&self, ctrl: &gtk::EventControllerScroll, dy: f64) -> glib::Propagation {
        let imp = self.imp();
        if ctrl
            .current_event_state()
            .contains(gdk::ModifierType::CONTROL_MASK)
        {
            let new_zoom = zoom_from_wheel(imp.zoom.get(), ctrl, dy);
            let (ax, ay) = imp
                .last_pointer
                .get()
                .unwrap_or((imp.viewport_w.get() / 2.0, imp.viewport_h.get() / 2.0));
            self.set_zoom_at(new_zoom, ax, ay, true);
            return glib::Propagation::Stop;
        }

        let z = imp.zoom.get();
        let scale = match ctrl.unit() {
            gdk::ScrollUnit::Surface => 1.0 / z,
            _ => WHEEL_SCROLL_STEP_PX,
        };
        let delta = dy * scale;

        // Route scroll to whichever pane the cursor is over.
        let layout = imp.layout.borrow();
        let hovered_in_vessel =
            imp.last_pointer.get().map_or(0.0, |(px, _)| px / z) >= layout.vessel_card.x;
        let changed = if hovered_in_vessel {
            let old_sy = imp.vessel_scroll_y.get();
            let new_sy = layout.clamp_vessel_scroll(old_sy + delta);
            if (new_sy - old_sy).abs() > 0.01 {
                imp.vessel_scroll_y.set(new_sy);
                true
            } else {
                false
            }
        } else {
            let old_sy = imp.groups_scroll_y.get();
            let new_sy = layout.clamp_groups_scroll(old_sy + delta);
            if (new_sy - old_sy).abs() > 0.01 {
                imp.groups_scroll_y.set(new_sy);
                true
            } else {
                false
            }
        };

        if changed {
            self.notify_scrolled();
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
        let groups_sy = imp.groups_scroll_y.get();
        let vessel_sy = imp.vessel_scroll_y.get();
        let frozen = imp.frozen.get();

        if imp
            .layout
            .borrow()
            .hit_test_resize_handle(lx, ly, groups_sy, frozen)
            .is_some()
        {
            tooltip.set_text(Some(
                "Glisser pour redimensionner · Double-cliquer pour réinitialiser",
            ));
            return true;
        }

        let model = imp.model.borrow();
        let target = imp
            .layout
            .borrow()
            .hit_test(lx, ly, groups_sy, vessel_sy, frozen, &model);

        let text: Option<String> = match target {
            HitTarget::GroupCell { group_idx } | HitTarget::EmptyGroupBody { group_idx } => model
                .groups
                .get(group_idx)
                .map(|g| g.header_tooltip(model.expected_min, model.expected_max)),
            HitTarget::GroupStudent {
                group_idx,
                student_idx,
            } => model.groups.get(group_idx).and_then(|g| {
                g.students.get(student_idx).map(|s| {
                    if s.is_concerned {
                        format!(
                            "{} · {}\nGlisser vers un autre groupe ou vers « Sans groupe »\nCliquer pour choisir un groupe",
                            s.full_name, g.full_label
                        )
                    } else {
                        let notice = if model.is_associated {
                            "Élève non inscrit dans les matières associées"
                        } else {
                            "Aucune matière associée à cette liste"
                        };
                        format!(
                            "{} · {}\n{}\nGlisser vers « Sans groupe » ou cliquer pour le retirer",
                            s.full_name, g.full_label, notice
                        )
                    }
                })
            }),
            HitTarget::VesselStudent { idx } => model.unassigned.get(idx).map(|s| {
                format!(
                    "{}\nGlisser vers un groupe ou cliquer pour affecter",
                    s.full_name
                )
            }),
            _ => None,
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
        let model = imp.model.borrow();
        let layout = imp.layout.borrow();
        let fonts = Fonts::from_base(self.base_font());

        let groups_sy = imp.groups_scroll_y.get();
        let vessel_sy = imp.vessel_scroll_y.get();
        let frozen = imp.frozen.get();
        let hovered = imp.hovered.get();
        let open_target = imp.open_target.get();
        let drag_mode = imp.drag_mode.borrow().clone();

        let (dragging_student, drag_source, drag_drop_target) = match &drag_mode {
            DragMode::ActiveStudent {
                student_id,
                source,
                target,
                ..
            } => (Some(*student_id), Some(*source), *target),
            _ => (None, None, None),
        };

        crate::editor::canvas_zoom::draw_scaled(snapshot, z, |snapshot| {
            // 1. Left card: Groups table
            self.draw_groups_card(
                snapshot,
                &model,
                &layout,
                &fonts,
                groups_sy,
                frozen,
                hovered,
                open_target,
                dragging_student,
                drag_source,
                drag_drop_target,
            );

            // 2. Right card: Floating "Sans groupe" vessel
            self.draw_vessel_card(
                snapshot,
                &model,
                &layout,
                &fonts,
                vessel_sy,
                hovered,
                open_target,
                dragging_student,
                drag_source,
                drag_drop_target,
            );

            // 3. Resize handle indicator
            let active_resize = match &drag_mode {
                DragMode::Resize { handle, .. } => Some(*handle),
                _ => None,
            };
            if let Some(handle) = active_resize.or(imp.hovered_resize.get()) {
                self.draw_resize_indicator(
                    snapshot,
                    &layout,
                    model.palette.accent,
                    handle,
                    active_resize.is_some(),
                );
            }

            // 4. Floating drag pill on top of both cards
            if let DragMode::ActiveStudent {
                label,
                cur_x,
                cur_y,
                ..
            } = &drag_mode
            {
                self.draw_drag_pill(
                    snapshot,
                    &fonts,
                    &model.palette.accent,
                    label,
                    *cur_x,
                    *cur_y,
                );
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_groups_card(
        &self,
        snapshot: &gtk::Snapshot,
        model: &PerListModel,
        layout: &PerListLayout,
        fonts: &Fonts,
        scroll_y: f64,
        frozen: bool,
        hovered: HitTarget,
        open_target: Option<OpenPopoverTarget>,
        dragging_student: Option<StudentId>,
        drag_source: Option<DropTarget>,
        drag_drop_target: Option<DropTarget>,
    ) {
        let card = layout.groups_card;
        if card.width <= 1.0 || card.height <= 1.0 {
            return;
        }
        let pal = &model.palette;
        let freeze_top = layout.effective_freeze_top(frozen);
        let eff_top = if freeze_top {
            layout.groups_header_h
        } else {
            0.0
        };
        let table_w = layout.groups_table_width();

        let rounded = gsk_rounded_rect(card, CARD_RADIUS as f32);
        snapshot.push_rounded_clip(&rounded);

        // Base background
        snapshot.append_color(&pal.background.to_rgba(1.0), &to_graphene(card));

        // Body clip
        let body_clip = graphene::Rect::new(
            card.x as f32,
            eff_top as f32,
            table_w as f32,
            (card.height - eff_top).max(0.0) as f32,
        );
        snapshot.push_clip(&body_clip);
        snapshot.save();
        snapshot.translate(&graphene::Point::new(0.0, -scroll_y as f32));

        if !freeze_top {
            self.draw_groups_header(snapshot, model, layout, fonts);
        }

        let vis_top = eff_top + scroll_y;
        let vis_bot = card.height + scroll_y;
        let sx = layout.group_col_w;
        let fx = layout.group_col_w + layout.surname_col_w;

        for (group_idx, group) in model.groups.iter().enumerate() {
            let span = layout.group_spans[group_idx];
            if span.y + span.height <= vis_top || span.y >= vis_bot {
                continue;
            }

            let bg = group.row_bg;
            let block_rect =
                graphene::Rect::new(0.0, span.y as f32, table_w as f32, span.height as f32);
            snapshot.append_color(&bg.to_rgba(1.0), &block_rect);

            let is_drop_target = drag_drop_target == Some(DropTarget::Group(group.group_index))
                && drag_source != Some(DropTarget::Group(group.group_index));
            if is_drop_target {
                snapshot.append_color(&pal.accent.to_rgba(0.16), &block_rect);
            }

            let is_group_hovered = matches!(
                hovered,
                HitTarget::GroupCell { group_idx: gi } | HitTarget::EmptyGroupBody { group_idx: gi }
                if gi == group_idx
            );
            let is_group_open = open_target == Some(OpenPopoverTarget::Group(group.group_index));

            // Merged Groupe cell highlight
            let group_cell_rect = graphene::Rect::new(
                0.0,
                span.y as f32,
                layout.group_col_w as f32,
                span.height as f32,
            );
            if is_group_hovered && dragging_student.is_none() {
                snapshot.append_color(&pal.accent.to_rgba(0.10), &group_cell_rect);
            } else if is_group_open {
                snapshot.append_color(&pal.accent.to_rgba(0.14), &group_cell_rect);
            }

            // Groupe cell text (name + count stacked cleanly centered vertically)
            let avail_gw = (layout.group_col_w - CELL_H_PADDING * 2.0).max(1.0);
            let text_block_h = 34.0_f64.min(span.height);
            let text_top = span.y + (span.height - text_block_h) / 2.0;
            self.draw_text(
                snapshot,
                &group.label,
                &fonts.bold,
                bg.contrasting_text(),
                CELL_H_PADDING,
                text_top,
                avail_gw,
                19.0,
                pango::Alignment::Center,
            );
            self.draw_text(
                snapshot,
                &group.count_label,
                &fonts.small,
                bg.muted_text(),
                CELL_H_PADDING,
                text_top + 18.0,
                avail_gw,
                16.0,
                pango::Alignment::Center,
            );

            // Student rows or empty placeholder
            if group.students.is_empty() {
                let empty_rect = graphene::Rect::new(
                    sx as f32,
                    span.y as f32,
                    (table_w - sx).max(0.0) as f32,
                    span.height as f32,
                );
                if is_group_hovered && dragging_student.is_none() {
                    snapshot.append_color(&pal.accent.to_rgba(0.05), &empty_rect);
                }
                self.draw_text(
                    snapshot,
                    "Aucun élève",
                    &fonts.italic_small,
                    bg.muted_text(),
                    sx + CELL_H_PADDING,
                    span.y,
                    (table_w - sx - CELL_H_PADDING * 2.0).max(1.0),
                    span.height,
                    pango::Alignment::Left,
                );
            } else {
                for (st_idx, student) in group.students.iter().enumerate() {
                    let ry = span.y + st_idx as f64 * span.row_height;
                    let st_rect = graphene::Rect::new(
                        sx as f32,
                        ry as f32,
                        (table_w - sx).max(0.0) as f32,
                        span.row_height as f32,
                    );

                    let is_being_dragged = dragging_student == Some(student.student_id);
                    let is_hovered_st = hovered
                        == HitTarget::GroupStudent {
                            group_idx,
                            student_idx: st_idx,
                        }
                        && dragging_student.is_none();
                    let is_open_st =
                        open_target == Some(OpenPopoverTarget::Student(student.student_id));

                    if !student.is_concerned {
                        snapshot.append_color(&pal.warning.to_rgba(0.15), &st_rect);
                        snapshot.append_color(
                            &pal.warning.to_rgba(0.85),
                            &graphene::Rect::new(sx as f32, ry as f32, 3.0, span.row_height as f32),
                        );
                    }

                    if is_hovered_st {
                        snapshot.append_color(&pal.accent.to_rgba(0.11), &st_rect);
                    } else if is_open_st {
                        snapshot.append_color(&pal.accent.to_rgba(0.14), &st_rect);
                    }

                    let fg = if is_being_dragged {
                        bg.muted_text()
                    } else {
                        bg.contrasting_text()
                    };
                    let alpha = if is_being_dragged { 0.45 } else { 1.0 };

                    self.draw_text_alpha(
                        snapshot,
                        &student.surname,
                        &fonts.regular,
                        fg,
                        alpha,
                        sx + CELL_H_PADDING,
                        ry,
                        (layout.surname_col_w - CELL_H_PADDING * 2.0).max(1.0),
                        span.row_height,
                        pango::Alignment::Left,
                    );
                    self.draw_text_alpha(
                        snapshot,
                        &student.firstname,
                        &fonts.regular,
                        fg,
                        alpha,
                        fx + CELL_H_PADDING,
                        ry,
                        (layout.firstname_col_w - CELL_H_PADDING * 2.0).max(1.0),
                        span.row_height,
                        pango::Alignment::Left,
                    );

                    if is_hovered_st || is_open_st {
                        let width = if is_open_st { 2.0 } else { 1.5 };
                        draw_cell_outline(
                            snapshot,
                            sx,
                            ry,
                            table_w - sx,
                            span.row_height,
                            pal.accent,
                            width,
                        );
                    }
                }
            }

            // Group block borders
            let cr = snapshot.append_cairo(&graphene::Rect::new(
                0.0,
                (span.y - 1.0) as f32,
                (table_w + 1.0) as f32,
                (span.height + 2.0) as f32,
            ));
            cr.set_line_width(1.0);

            // Inner horizontal borders between students in this group
            if group.students.len() > 1 {
                let (r, g, b) = pal.border_light.to_cairo();
                cr.set_source_rgb(r, g, b);
                for st_idx in 1..group.students.len() {
                    let y = span.y + st_idx as f64 * span.row_height - 0.5;
                    cr.move_to(sx, y);
                    cr.line_to(table_w, y);
                }
                let _ = cr.stroke();
            }

            // Vertical dividers: strong after Groupe, light between Nom & Prénom
            let (r, g, b) = pal.border_strong.to_cairo();
            cr.set_source_rgb(r, g, b);
            cr.move_to(sx - 0.5, span.y);
            cr.line_to(sx - 0.5, span.y + span.height);
            let _ = cr.stroke();

            if !group.students.is_empty() {
                let (r, g, b) = pal.border_light.to_cairo();
                cr.set_source_rgb(r, g, b);
                cr.move_to(fx + 0.5, span.y);
                cr.line_to(fx + 0.5, span.y + span.height);
                let _ = cr.stroke();
            }

            // Strong bottom border separating groups
            let (r, g, b) = pal.border_strong.to_cairo();
            cr.set_source_rgb(r, g, b);
            cr.move_to(0.0, span.y + span.height - 0.5);
            cr.line_to(table_w, span.y + span.height - 0.5);
            let _ = cr.stroke();

            // Hover / open / drop outline on top
            if is_drop_target {
                draw_cell_outline(snapshot, 0.0, span.y, table_w, span.height, pal.accent, 2.5);
            } else if is_group_open || (is_group_hovered && dragging_student.is_none()) {
                let width = if is_group_open { 2.0 } else { 1.5 };
                draw_cell_outline(
                    snapshot,
                    0.0,
                    span.y,
                    layout.group_col_w,
                    span.height,
                    pal.accent,
                    width,
                );
            }
        }

        snapshot.restore();
        snapshot.pop();

        // Frozen header
        if freeze_top {
            let hdr_clip = graphene::Rect::new(
                card.x as f32,
                0.0,
                card.width as f32,
                layout.groups_header_h as f32,
            );
            snapshot.push_clip(&hdr_clip);
            self.draw_groups_header(snapshot, model, layout, fonts);
            snapshot.pop();

            if scroll_y > 0.5 {
                draw_horizontal_shadow(
                    snapshot,
                    0.0,
                    layout.groups_header_h,
                    table_w,
                    FREEZE_SHADOW_SIZE,
                );
            }
        }

        // Slim vertical scrollbar on right edge of groups card
        if let Some(track) = layout.groups_scrollbar_track(frozen) {
            let is_sb_active = self.imp().hovered_scrollbar.get() == Some(ScrollbarPane::Groups)
                || matches!(
                    *self.imp().drag_mode.borrow(),
                    DragMode::Scrollbar {
                        pane: ScrollbarPane::Groups,
                        ..
                    }
                );
            self.draw_scrollbar(
                snapshot,
                track,
                layout.groups_scrollbar_thumb(scroll_y, frozen),
                pal,
                is_sb_active,
            );
        }

        snapshot.pop();

        // Outer card border
        draw_rounded_card_border(snapshot, card, CARD_RADIUS, pal.border_light);
    }

    fn draw_groups_header(
        &self,
        snapshot: &gtk::Snapshot,
        model: &PerListModel,
        layout: &PerListLayout,
        fonts: &Fonts,
    ) {
        let pal = &model.palette;
        let bg = pal.header_bg;
        let fg = bg.contrasting_text();
        let sx = layout.group_col_w;
        let fx = layout.group_col_w + layout.surname_col_w;
        let h = layout.groups_header_h;

        snapshot.append_color(
            &bg.to_rgba(1.0),
            &graphene::Rect::new(0.0, 0.0, layout.groups_card.width as f32, h as f32),
        );

        snapshot.append_color(
            &pal.accent.to_rgba(0.85),
            &graphene::Rect::new(
                0.0,
                0.0,
                layout.groups_card.width as f32,
                HEADER_TOP_STRIPE_H as f32,
            ),
        );

        self.draw_text(
            snapshot,
            "Groupe",
            &fonts.bold,
            fg,
            CELL_H_PADDING,
            HEADER_TOP_STRIPE_H,
            (layout.group_col_w - CELL_H_PADDING * 2.0).max(1.0),
            h - HEADER_TOP_STRIPE_H,
            pango::Alignment::Center,
        );
        self.draw_text(
            snapshot,
            "Nom",
            &fonts.bold,
            fg,
            sx + CELL_H_PADDING,
            0.0,
            (layout.surname_col_w - CELL_H_PADDING * 2.0).max(1.0),
            h,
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
            h,
            pango::Alignment::Left,
        );

        let cr = snapshot.append_cairo(&graphene::Rect::new(
            0.0,
            0.0,
            (layout.groups_card.width + 1.0) as f32,
            (h + 1.0) as f32,
        ));
        cr.set_line_width(1.0);

        let (r, g, b) = pal.border_strong.to_cairo();
        cr.set_source_rgb(r, g, b);
        cr.move_to(0.0, h - 0.5);
        cr.line_to(layout.groups_card.width, h - 0.5);
        cr.move_to(sx - 0.5, 0.0);
        cr.line_to(sx - 0.5, h);
        let _ = cr.stroke();

        let (r, g, b) = pal.border_light.to_cairo();
        cr.set_source_rgb(r, g, b);
        cr.move_to(fx + 0.5, 0.0);
        cr.line_to(fx + 0.5, h);
        let _ = cr.stroke();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_vessel_card(
        &self,
        snapshot: &gtk::Snapshot,
        model: &PerListModel,
        layout: &PerListLayout,
        fonts: &Fonts,
        scroll_y: f64,
        hovered: HitTarget,
        open_target: Option<OpenPopoverTarget>,
        dragging_student: Option<StudentId>,
        drag_source: Option<DropTarget>,
        drag_drop_target: Option<DropTarget>,
    ) {
        let card = layout.vessel_card;
        if card.width <= 1.0 || card.height <= 1.0 {
            return;
        }
        let pal = &model.palette;
        let is_drop_target = drag_drop_target == Some(DropTarget::Unassigned)
            && drag_source != Some(DropTarget::Unassigned);
        let is_dragging_from_group =
            dragging_student.is_some() && drag_source != Some(DropTarget::Unassigned);

        let rounded = gsk_rounded_rect(card, CARD_RADIUS as f32);
        snapshot.push_rounded_clip(&rounded);

        // Background
        snapshot.append_color(&pal.background.to_rgba(1.0), &to_graphene(card));

        // Vessel header
        let header_rect = Rect {
            x: card.x,
            y: card.y,
            width: card.width,
            height: layout.vessel_header_h,
        };
        snapshot.append_color(&pal.header_bg.to_rgba(1.0), &to_graphene(header_rect));
        if is_drop_target {
            snapshot.append_color(&pal.accent.to_rgba(0.14), &to_graphene(header_rect));
        }

        let header_label = model.unassigned_header_label();
        self.draw_text(
            snapshot,
            &header_label,
            &fonts.bold,
            pal.header_bg.contrasting_text(),
            card.x + CELL_H_PADDING,
            card.y,
            (card.width - CELL_H_PADDING * 2.0).max(1.0),
            layout.vessel_header_h,
            pango::Alignment::Center,
        );

        // Header bottom border
        {
            let cr = snapshot.append_cairo(&graphene::Rect::new(
                card.x as f32,
                (layout.vessel_header_h - 1.0) as f32,
                card.width as f32,
                2.0,
            ));
            let (r, g, b) = pal.border_strong.to_cairo();
            cr.set_source_rgb(r, g, b);
            cr.set_line_width(1.0);
            cr.move_to(card.x, layout.vessel_header_h - 0.5);
            cr.line_to(card.x + card.width, layout.vessel_header_h - 0.5);
            let _ = cr.stroke();
        }

        // Body clip
        let body = layout.vessel_body_rect;
        let inner_w = (body.width
            - if layout.vessel_has_vscroll {
                SCROLLBAR_WIDTH
            } else {
                0.0
            })
        .max(0.0);

        snapshot.push_clip(&to_graphene(body));

        if is_drop_target {
            snapshot.append_color(&pal.accent.to_rgba(0.12), &to_graphene(body));
        } else if is_dragging_from_group {
            snapshot.append_color(&pal.accent.to_rgba(0.04), &to_graphene(body));
        }

        if model.unassigned.is_empty() {
            let msg = if is_drop_target {
                "Relâcher pour retirer du groupe"
            } else if is_dragging_from_group {
                "Déposer ici pour retirer du groupe"
            } else if !model.is_associated {
                "Aucune matière associée"
            } else if model.concerned_count == 0 {
                "Aucun élève inscrit"
            } else {
                "Tous les élèves sont affectés"
            };
            let fg = if is_drop_target {
                pal.accent
            } else {
                pal.background.muted_text()
            };
            let font = if is_drop_target {
                &fonts.bold_small
            } else {
                &fonts.italic_small
            };
            self.draw_wrapped_centered_text(
                snapshot,
                msg,
                font,
                fg,
                body.x + 12.0,
                body.y,
                (inner_w - 24.0).max(1.0),
                body.height,
            );
        } else {
            snapshot.save();
            snapshot.translate(&graphene::Point::new(0.0, -scroll_y as f32));

            let vis_top = scroll_y;
            let vis_bot = scroll_y + body.height;

            for (idx, student) in model.unassigned.iter().enumerate() {
                let rel_y = idx as f64 * VESSEL_ROW_HEIGHT;
                if rel_y + VESSEL_ROW_HEIGHT <= vis_top || rel_y >= vis_bot {
                    continue;
                }
                let ry = body.y + rel_y;
                let row_bg = if idx % 2 == 0 {
                    pal.stripe
                } else {
                    pal.background
                };
                let row_rect = graphene::Rect::new(
                    body.x as f32,
                    ry as f32,
                    inner_w as f32,
                    VESSEL_ROW_HEIGHT as f32,
                );
                snapshot.append_color(&row_bg.to_rgba(1.0), &row_rect);

                if is_drop_target {
                    snapshot.append_color(&pal.accent.to_rgba(0.10), &row_rect);
                }

                let is_being_dragged = dragging_student == Some(student.student_id);
                let is_hovered =
                    hovered == HitTarget::VesselStudent { idx } && dragging_student.is_none();
                let is_open = open_target == Some(OpenPopoverTarget::Student(student.student_id));

                if is_hovered {
                    snapshot.append_color(&pal.accent.to_rgba(0.11), &row_rect);
                } else if is_open {
                    snapshot.append_color(&pal.accent.to_rgba(0.14), &row_rect);
                }

                let fg = if is_being_dragged {
                    row_bg.muted_text()
                } else {
                    row_bg.contrasting_text()
                };
                let alpha = if is_being_dragged { 0.45 } else { 1.0 };
                let label = format!("{} {}", student.surname, student.firstname);
                self.draw_text_alpha(
                    snapshot,
                    &label,
                    &fonts.regular,
                    fg,
                    alpha,
                    body.x + CELL_H_PADDING,
                    ry,
                    (inner_w - CELL_H_PADDING * 2.0).max(1.0),
                    VESSEL_ROW_HEIGHT,
                    pango::Alignment::Left,
                );

                // Row separator
                {
                    let cr = snapshot.append_cairo(&graphene::Rect::new(
                        body.x as f32,
                        (ry + VESSEL_ROW_HEIGHT - 1.0) as f32,
                        inner_w as f32,
                        1.0,
                    ));
                    let (r, g, b) = pal.border_light.to_cairo();
                    cr.set_source_rgb(r, g, b);
                    cr.set_line_width(1.0);
                    cr.move_to(body.x, ry + VESSEL_ROW_HEIGHT - 0.5);
                    cr.line_to(body.x + inner_w, ry + VESSEL_ROW_HEIGHT - 0.5);
                    let _ = cr.stroke();
                }

                if is_hovered || is_open {
                    let width = if is_open { 2.0 } else { 1.5 };
                    draw_cell_outline(
                        snapshot,
                        body.x,
                        ry,
                        inner_w,
                        VESSEL_ROW_HEIGHT,
                        pal.accent,
                        width,
                    );
                }
            }

            snapshot.restore();

            if scroll_y > 0.5 {
                draw_horizontal_shadow(snapshot, body.x, body.y, inner_w, FREEZE_SHADOW_SIZE);
            }
        }

        // Vessel scrollbar
        if let Some(track) = layout.vessel_scrollbar_track() {
            let is_sb_active = self.imp().hovered_scrollbar.get() == Some(ScrollbarPane::Vessel)
                || matches!(
                    *self.imp().drag_mode.borrow(),
                    DragMode::Scrollbar {
                        pane: ScrollbarPane::Vessel,
                        ..
                    }
                );
            self.draw_scrollbar(
                snapshot,
                track,
                layout.vessel_scrollbar_thumb(scroll_y),
                pal,
                is_sb_active,
            );
        }

        snapshot.pop();

        snapshot.pop();

        // Outer border (accented when active drop target)
        if is_drop_target {
            draw_rounded_card_border_thick(snapshot, card, CARD_RADIUS, pal.accent, 2.5);
        } else if is_dragging_from_group {
            draw_rounded_card_border_thick(
                snapshot,
                card,
                CARD_RADIUS,
                pal.border_light.blend(pal.accent, 0.55),
                1.5,
            );
        } else {
            draw_rounded_card_border(snapshot, card, CARD_RADIUS, pal.border_light);
        }
    }

    fn draw_scrollbar(
        &self,
        snapshot: &gtk::Snapshot,
        track: Rect,
        thumb: Option<Rect>,
        pal: &super::overview_model::OverviewPalette,
        is_active: bool,
    ) {
        snapshot.append_color(&pal.header_bg.to_rgba(0.6), &to_graphene(track));
        let cr = snapshot.append_cairo(&graphene::Rect::new(
            track.x as f32,
            track.y as f32,
            1.0,
            track.height as f32,
        ));
        let (r, g, b) = pal.border_light.to_cairo();
        cr.set_source_rgb(r, g, b);
        cr.set_line_width(1.0);
        cr.move_to(track.x + 0.5, track.y);
        cr.line_to(track.x + 0.5, track.y + track.height);
        let _ = cr.stroke();

        if let Some(thumb) = thumb {
            let color = if is_active {
                pal.accent.to_rgba(0.75)
            } else {
                pal.border_strong.to_rgba(0.75)
            };
            let rr = gsk_rounded_rect(thumb, (thumb.width / 2.0) as f32);
            snapshot.push_rounded_clip(&rr);
            snapshot.append_color(&color, &to_graphene(thumb));
            snapshot.pop();
        }
    }

    fn draw_resize_indicator(
        &self,
        snapshot: &gtk::Snapshot,
        layout: &PerListLayout,
        accent: Rgb,
        handle: ResizeHandle,
        is_active: bool,
    ) {
        let color = accent.to_rgba(if is_active { 0.9 } else { 0.55 });
        let x = match handle {
            ResizeHandle::GroupCol => layout.group_col_w,
            ResizeHandle::SurnameCol => layout.group_col_w + layout.surname_col_w,
            ResizeHandle::PaneSplit => layout.groups_card.width + PANE_GAP / 2.0,
        };
        snapshot.append_color(
            &color,
            &graphene::Rect::new((x - 1.0) as f32, 0.0, 2.0, layout.viewport_h as f32),
        );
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
        let pill_w = (text_w + 24.0).clamp(80.0, 240.0);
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

    #[allow(clippy::too_many_arguments)]
    fn draw_wrapped_centered_text(
        &self,
        snapshot: &gtk::Snapshot,
        text: &str,
        font: &pango::FontDescription,
        color: Rgb,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) {
        let pango_layout = self.create_pango_layout(Some(text));
        pango_layout.set_font_description(Some(font));
        pango_layout.set_wrap(pango::WrapMode::WordChar);
        pango_layout.set_alignment(pango::Alignment::Center);
        pango_layout.set_width((width * pango::SCALE as f64).round() as i32);

        let (_tw, th) = pango_layout.pixel_size();
        let text_y = y + (height - th as f64) / 2.0;

        snapshot.save();
        snapshot.translate(&graphene::Point::new(x as f32, text_y as f32));
        snapshot.append_layout(&pango_layout, &color.to_rgba(1.0));
        snapshot.restore();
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

fn draw_rounded_card_border(snapshot: &gtk::Snapshot, rect: Rect, radius: f64, color: Rgb) {
    draw_rounded_card_border_thick(snapshot, rect, radius, color, 1.0);
}

fn draw_rounded_card_border_thick(
    snapshot: &gtk::Snapshot,
    rect: Rect,
    radius: f64,
    color: Rgb,
    line_width: f64,
) {
    let cr = snapshot.append_cairo(&to_graphene(rect));
    let (r, g, b) = color.to_cairo();
    cr.set_source_rgb(r, g, b);
    cr.set_line_width(line_width);
    let inset = line_width / 2.0;
    let x = rect.x + inset;
    let y = rect.y + inset;
    let w = (rect.width - line_width).max(0.0);
    let h = (rect.height - line_width).max(0.0);
    let rad = radius.min(w / 2.0).min(h / 2.0);
    let pi = std::f64::consts::PI;

    cr.new_sub_path();
    cr.arc(x + w - rad, y + rad, rad, -pi / 2.0, 0.0);
    cr.arc(x + w - rad, y + h - rad, rad, 0.0, pi / 2.0);
    cr.arc(x + rad, y + h - rad, rad, pi / 2.0, pi);
    cr.arc(x + rad, y + rad, rad, pi, 3.0 * pi / 2.0);
    cr.close_path();
    let _ = cr.stroke();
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
