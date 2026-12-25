//! Shared zoom constants, math helpers, keyboard shortcuts, and header controls
//! for all GTK4 canvas-based tables.

use gtk::gdk;
use gtk::glib;
use gtk::prelude::{AdjustmentExt, BoxExt, ButtonExt, IsA, SnapshotExt, WidgetExt};
use relm4::gtk;

pub const MIN_ZOOM: f64 = 0.50;
pub const MAX_ZOOM: f64 = 2.00;
pub const DEFAULT_ZOOM: f64 = 1.00;

/// Discrete zoom levels used by the +/- buttons, keyboard shortcuts, and
/// discrete mouse-wheel ticks.
pub const ZOOM_STEPS: &[f64] = &[
    0.50, 0.60, 0.70, 0.80, 0.90, 1.00, 1.10, 1.25, 1.50, 1.75, 2.00,
];

const ZOOM_EPSILON: f64 = 0.005;
const SCROLLBAR_SHOW_HYSTERESIS_PX: f64 = 16.0;

/// Draws `draw` at logical 1:1 scale and scales the resulting render node by
/// `zoom` into `snapshot`.
///
/// Rendering into an intermediate [`gtk::Snapshot`] and appending the finalized
/// `gsk::RenderNode` under a single outer `scale(zoom, zoom)` avoids an
/// upstream GTK4 bug in `gtk_snapshot_append_cairo` where a combined `scale` +
/// `translate` on the same snapshot applies the scale factor twice to the Cairo
/// translation (`x0 = -scroll * zoom * zoom`).
pub fn draw_scaled(snapshot: &gtk::Snapshot, zoom: f64, draw: impl FnOnce(&gtk::Snapshot)) {
    if (zoom - DEFAULT_ZOOM).abs() < 1e-6 {
        draw(snapshot);
        return;
    }
    let child = gtk::Snapshot::new();
    draw(&child);
    if let Some(node) = child.to_node() {
        snapshot.save();
        snapshot.scale(zoom as f32, zoom as f32);
        snapshot.append_node(&node);
        snapshot.restore();
    }
}

/// Hides a canvas scrollbar when content fits inside the viewport, using a
/// physical-pixel hysteresis band so borderline sizes never oscillate across
/// any zoom level.
pub fn bind_scrollbar_auto_visibility(
    adj: &gtk::Adjustment,
    scrollbar: &gtk::Scrollbar,
    get_zoom: impl Fn() -> f64 + 'static,
) {
    let update = {
        let sb = scrollbar.clone();
        move |a: &gtk::Adjustment| {
            let overflow_phys = (a.upper() - a.page_size()) * get_zoom();
            if sb.is_visible() {
                if overflow_phys <= 0.5 {
                    sb.set_visible(false);
                }
            } else if overflow_phys > SCROLLBAR_SHOW_HYSTERESIS_PX {
                sb.set_visible(true);
            }
        }
    };
    update(adj);
    adj.connect_changed(update);
}

/// Clamps `zoom` into `[MIN_ZOOM, MAX_ZOOM]`, falling back to `DEFAULT_ZOOM`
/// for non-finite inputs.
pub fn clamp_zoom(zoom: f64) -> f64 {
    if zoom.is_finite() {
        zoom.clamp(MIN_ZOOM, MAX_ZOOM)
    } else {
        DEFAULT_ZOOM
    }
}

/// Returns `true` when `zoom` is effectively 100 %.
pub fn is_default_zoom(zoom: f64) -> bool {
    (zoom - DEFAULT_ZOOM).abs() < ZOOM_EPSILON
}

/// Next discrete zoom step above `current`, clamped to `MAX_ZOOM`.
pub fn zoom_step_in(current: f64) -> f64 {
    let cur = clamp_zoom(current);
    for &step in ZOOM_STEPS {
        if step > cur + ZOOM_EPSILON {
            return step;
        }
    }
    MAX_ZOOM
}

/// Next discrete zoom step below `current`, clamped to `MIN_ZOOM`.
pub fn zoom_step_out(current: f64) -> f64 {
    let cur = clamp_zoom(current);
    for &step in ZOOM_STEPS.iter().rev() {
        if step < cur - ZOOM_EPSILON {
            return step;
        }
    }
    MIN_ZOOM
}

/// Computes the next zoom level from a `Ctrl + scroll` event.
///
/// Discrete wheel notches snap through [`ZOOM_STEPS`]; smooth touchpad /
/// hi-res scrolls scale continuously.
pub fn zoom_from_wheel(current: f64, ctrl: &gtk::EventControllerScroll, dy: f64) -> f64 {
    if dy.abs() < 1e-9 {
        return clamp_zoom(current);
    }
    match ctrl.unit() {
        gdk::ScrollUnit::Surface => clamp_zoom(current * (-dy * 0.004).exp()),
        _ => {
            if dy.abs() >= 0.75 {
                if dy < 0.0 {
                    zoom_step_in(current)
                } else {
                    zoom_step_out(current)
                }
            } else {
                clamp_zoom(current * 1.10_f64.powf(-dy))
            }
        }
    }
}

/// Formats a zoom factor as a French percentage string (e.g. `"100 %"`).
pub fn format_zoom_percent(zoom: f64) -> String {
    format!("{} %", (clamp_zoom(zoom) * 100.0).round() as i32)
}

/// Computes the new logical scroll offset along one axis so that the content
/// point under `anchor_px` (physical widget pixels) stays visually fixed when
/// zooming from `old_zoom` to `new_zoom`.
///
/// When the anchor lies inside a frozen header (`anchor_px <= frozen_logical * old_zoom`),
/// the scroll offset is kept unchanged so the first scrollable column/row stays
/// aligned against the frozen boundary.
pub fn scroll_after_zoom_1d(
    old_scroll: f64,
    old_zoom: f64,
    new_zoom: f64,
    anchor_px: f64,
    frozen_logical: f64,
) -> f64 {
    if anchor_px > frozen_logical * old_zoom {
        old_scroll + anchor_px / old_zoom - anchor_px / new_zoom
    } else {
        old_scroll
    }
}

/// Scales a logical viewport rectangle into physical widget coordinates for
/// popover anchoring (`gtk::Popover::set_pointing_to`).
pub fn scale_rect_to_gdk(x: f64, y: f64, width: f64, height: f64, zoom: f64) -> gdk::Rectangle {
    gdk::Rectangle::new(
        (x * zoom).round() as i32,
        (y * zoom).round() as i32,
        (width * zoom).round().max(1.0) as i32,
        (height * zoom).round().max(1.0) as i32,
    )
}

/// Registers `Ctrl++` / `Ctrl+=` / `Ctrl+KP_Add`, `Ctrl+-` / `Ctrl+KP_Subtract`,
/// and `Ctrl+0` / `Ctrl+KP_0` / `Ctrl+à` (AZERTY unshifted `0`) shortcuts on
/// `widget`.
pub fn attach_zoom_shortcuts(
    widget: &impl IsA<gtk::Widget>,
    on_zoom_in: impl Fn() + 'static,
    on_zoom_out: impl Fn() + 'static,
    on_zoom_reset: impl Fn() + 'static,
) {
    let controller = gtk::ShortcutController::new();
    controller.set_scope(gtk::ShortcutScope::Local);
    add_zoom_shortcuts_to_controller(&controller, on_zoom_in, on_zoom_out, on_zoom_reset);
    widget.add_controller(controller);
}

/// Adds the standard zoom shortcuts to an existing [`gtk::ShortcutController`].
pub fn add_zoom_shortcuts_to_controller(
    controller: &gtk::ShortcutController,
    on_zoom_in: impl Fn() + 'static,
    on_zoom_out: impl Fn() + 'static,
    on_zoom_reset: impl Fn() + 'static,
) {
    if let Some(trigger) =
        gtk::ShortcutTrigger::parse_string("<Primary>plus|<Primary>equal|<Primary>KP_Add")
    {
        controller.add_shortcut(gtk::Shortcut::new(
            Some(trigger),
            Some(gtk::CallbackAction::new(move |_, _| {
                on_zoom_in();
                glib::Propagation::Stop
            })),
        ));
    }
    if let Some(trigger) = gtk::ShortcutTrigger::parse_string("<Primary>minus|<Primary>KP_Subtract")
    {
        controller.add_shortcut(gtk::Shortcut::new(
            Some(trigger),
            Some(gtk::CallbackAction::new(move |_, _| {
                on_zoom_out();
                glib::Propagation::Stop
            })),
        ));
    }
    if let Some(trigger) =
        gtk::ShortcutTrigger::parse_string("<Primary>0|<Primary>KP_0|<Primary>agrave")
    {
        controller.add_shortcut(gtk::Shortcut::new(
            Some(trigger),
            Some(gtk::CallbackAction::new(move |_, _| {
                on_zoom_reset();
                glib::Propagation::Stop
            })),
        ));
    }
}

/// Compact, reusable `[−] 100 % [+]` zoom control widget for panel headers and
/// modal title bars.
#[derive(Debug, Clone)]
pub struct ZoomControls {
    root: gtk::Box,
    zoom_out_btn: gtk::Button,
    reset_btn: gtk::Button,
    reset_label: gtk::Label,
    zoom_in_btn: gtk::Button,
}

impl ZoomControls {
    pub fn new(
        on_zoom_out: impl Fn() + 'static,
        on_zoom_reset: impl Fn() + 'static,
        on_zoom_in: impl Fn() + 'static,
    ) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.set_valign(gtk::Align::Center);

        let zoom_out_btn = gtk::Button::from_icon_name("zoom-out-symbolic");
        zoom_out_btn.add_css_class("flat");
        zoom_out_btn.add_css_class("circular");
        zoom_out_btn.set_valign(gtk::Align::Center);
        zoom_out_btn.set_tooltip_text(Some("Dézoomer (Ctrl+-)"));
        zoom_out_btn.connect_clicked(move |_| on_zoom_out());

        let reset_label = gtk::Label::new(Some("100 %"));
        reset_label.set_use_markup(false);
        reset_label.add_css_class("numeric");
        reset_label.set_width_chars(5);
        reset_label.set_halign(gtk::Align::Center);

        let reset_btn = gtk::Button::new();
        reset_btn.add_css_class("flat");
        reset_btn.set_valign(gtk::Align::Center);
        reset_btn.set_child(Some(&reset_label));
        reset_btn.connect_clicked(move |_| on_zoom_reset());

        let zoom_in_btn = gtk::Button::from_icon_name("zoom-in-symbolic");
        zoom_in_btn.add_css_class("flat");
        zoom_in_btn.add_css_class("circular");
        zoom_in_btn.set_valign(gtk::Align::Center);
        zoom_in_btn.set_tooltip_text(Some("Zoomer (Ctrl++)"));
        zoom_in_btn.connect_clicked(move |_| on_zoom_in());

        root.append(&zoom_out_btn);
        root.append(&reset_btn);
        root.append(&zoom_in_btn);

        let controls = Self {
            root,
            zoom_out_btn,
            reset_btn,
            reset_label,
            zoom_in_btn,
        };
        controls.set_zoom(DEFAULT_ZOOM);
        controls
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn set_visible(&self, visible: bool) {
        self.root.set_visible(visible);
    }

    pub fn set_zoom(&self, zoom: f64) {
        let z = clamp_zoom(zoom);
        self.reset_label.set_label(&format_zoom_percent(z));

        let can_out = z > MIN_ZOOM + ZOOM_EPSILON;
        let can_in = z < MAX_ZOOM - ZOOM_EPSILON;
        let is_default = is_default_zoom(z);

        self.zoom_out_btn.set_sensitive(can_out);
        self.zoom_in_btn.set_sensitive(can_in);
        self.reset_btn.set_sensitive(!is_default);
        self.reset_btn.set_tooltip_text(Some(if is_default {
            "Zoom actuel : 100 %"
        } else {
            "Réinitialiser le zoom à 100 % (Ctrl+0)"
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_zoom_bounds_and_non_finite() {
        assert_eq!(clamp_zoom(0.1), MIN_ZOOM);
        assert_eq!(clamp_zoom(5.0), MAX_ZOOM);
        assert_eq!(clamp_zoom(1.25), 1.25);
        assert_eq!(clamp_zoom(f64::NAN), DEFAULT_ZOOM);
        assert_eq!(clamp_zoom(f64::INFINITY), DEFAULT_ZOOM);
    }

    #[test]
    fn step_in_and_out_walk_discrete_steps() {
        assert_eq!(zoom_step_in(1.0), 1.10);
        assert_eq!(zoom_step_in(1.10), 1.25);
        assert_eq!(zoom_step_in(MAX_ZOOM), MAX_ZOOM);
        assert_eq!(zoom_step_out(1.0), 0.90);
        assert_eq!(zoom_step_out(0.90), 0.80);
        assert_eq!(zoom_step_out(MIN_ZOOM), MIN_ZOOM);
        // Intermediate values snap cleanly to the next/previous discrete step.
        assert_eq!(zoom_step_in(0.83), 0.90);
        assert_eq!(zoom_step_out(0.83), 0.80);
    }

    #[test]
    fn scroll_after_zoom_preserves_content_point_under_anchor() {
        let old_scroll = 300.0;
        let old_zoom = 1.0;
        let new_zoom = 0.5;
        let anchor_px = 400.0;
        let frozen_logical = 200.0;

        let new_scroll =
            scroll_after_zoom_1d(old_scroll, old_zoom, new_zoom, anchor_px, frozen_logical);
        let old_content_x = old_scroll + anchor_px / old_zoom;
        let new_content_x = new_scroll + anchor_px / new_zoom;
        assert!((old_content_x - new_content_x).abs() < 1e-9);
    }

    #[test]
    fn scroll_after_zoom_keeps_offset_inside_frozen_header() {
        let new_scroll = scroll_after_zoom_1d(150.0, 1.0, 0.75, 100.0, 200.0);
        assert_eq!(new_scroll, 150.0);
    }

    #[test]
    fn format_zoom_percent_rounds_cleanly() {
        assert_eq!(format_zoom_percent(1.0), "100 %");
        assert_eq!(format_zoom_percent(0.75), "75 %");
        assert_eq!(format_zoom_percent(1.254), "125 %");
    }

    #[test]
    fn draw_scaled_keeps_cairo_aligned_with_color_under_scroll() {
        use gtk::graphene;
        use gtk::gsk;

        // Draw into a fresh 1:1 child snapshot (avoiding gtk::init() in headless unit tests)
        // and wrap in an outer scale(1.5, 1.5), mirroring `draw_scaled`.
        let child: gtk::Snapshot = gtk::glib::Object::new();
        child.push_clip(&graphene::Rect::new(0.0, 0.0, 400.0, 400.0));
        child.save();
        child.translate(&graphene::Point::new(-100.0, -200.0));
        child.append_color(
            &gdk::RGBA::RED,
            &graphene::Rect::new(100.0, 200.0, 50.0, 50.0),
        );
        let cr = child.append_cairo(&graphene::Rect::new(100.0, 200.0, 50.0, 50.0));
        let (dx, dy) = cr.user_to_device(100.0, 200.0);
        assert!(
            dx.abs() < 1e-6 && dy.abs() < 1e-6,
            "expected Cairo (100,200) to map to (0,0), got ({dx}, {dy})"
        );
        drop(cr);
        child.restore();
        child.pop();

        let outer: gtk::Snapshot = gtk::glib::Object::new();
        outer.save();
        outer.scale(1.5, 1.5);
        let child_node = child.to_node().expect("child snapshot produces a node");
        outer.append_node(&child_node);
        outer.restore();

        let root = outer.to_node().expect("outer snapshot produces a node");
        let transform_node = root
            .downcast::<gsk::TransformNode>()
            .expect("outer scale wraps child in a TransformNode");
        let bounds = transform_node.bounds();
        assert!((bounds.x() - 0.0).abs() < 1e-4);
        assert!((bounds.y() - 0.0).abs() < 1e-4);
        assert!((bounds.width() - 75.0).abs() < 1e-4);
        assert!((bounds.height() - 75.0).abs() < 1e-4);
    }
}
