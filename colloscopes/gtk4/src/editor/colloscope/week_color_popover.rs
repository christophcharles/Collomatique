use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::gio::prelude::CancellableExt;
use gtk::pango;
use gtk::prelude::{
    BoxExt, ButtonExt, CastNone, DrawingAreaExt, DrawingAreaExtManual, ObjectExt, OrientableExt,
    PopoverExt, WidgetExt,
};
use relm4::gtk;
use relm4::{Component, ComponentParts, ComponentSender};

use collomatique_state_colloscopes::WeekId;
use collomatique_state_colloscopes::display_config::{Color, DisplayConfig};

use super::appearance_dialog;

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub week_id: WeekId,
    pub title: String,
    pub subtitle: Option<String>,
    pub forced_color: Option<Color>,
    pub effective_color: Color,
    pub used_colors: Vec<Color>,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub title: String,
    pub subtitle: Option<String>,
    pub forced_color: Option<Color>,
    pub effective_color: Color,
    pub used_colors: Vec<Color>,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PopoverOpenData),
    Sync(PopoverSyncData),
    Close,
    Closed,
    OpenColorDialog,
    SelectColor(Color),
    ResetToDefault,
}

#[derive(Debug)]
pub enum PopoverOutput {
    SetWeekColor(WeekId, Option<Color>),
    Closed,
}

pub struct Popover {
    open_week: Option<WeekId>,
    title: String,
    subtitle: Option<String>,
    forced_color: Option<Color>,
    effective_color: Color,
    used_colors: Vec<Color>,

    preview_color: Rc<Cell<Color>>,
    swatches_dirty: bool,
    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    suppress_closed: Rc<Cell<bool>>,
    color_dialog_open: Rc<Cell<bool>>,
    color_dialog_cancellable: Rc<RefCell<Option<gtk::gio::Cancellable>>>,
}

impl Popover {
    fn reset_tooltip(&self) -> &'static str {
        if self.forced_color.is_some() {
            "Rétablir la couleur automatique de cette semaine"
        } else {
            "Cette semaine utilise déjà sa couleur automatique"
        }
    }

    fn cancel_color_dialog(&self) {
        if let Some(cancellable) = self.color_dialog_cancellable.borrow_mut().take() {
            cancellable.cancel();
        }
        self.color_dialog_open.set(false);
    }
}

#[relm4::component(pub)]
impl Component for Popover {
    type Init = Rc<Cell<bool>>;
    type Input = PopoverInput;
    type Output = PopoverOutput;
    type CommandOutput = ();

    view! {
        #[root]
        root_popover = gtk::Popover {
            set_autohide: false,
            set_has_arrow: true,
            set_width_request: 280,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 8,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 12,
                set_margin_end: 12,

                // Header (week title + optional dates / no-interrogation / annotation)
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

                    gtk::Label {
                        add_css_class: "heading",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        #[watch]
                        set_label: &model.title,
                        #[watch]
                        set_tooltip_text: Some(&model.title),
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        #[watch]
                        set_visible: model.subtitle.is_some(),
                        #[watch]
                        set_label: model.subtitle.as_deref().unwrap_or(""),
                        #[watch]
                        set_tooltip_text: model.subtitle.as_deref(),
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Color picker row
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 8,
                    set_valign: gtk::Align::Center,

                    gtk::Label {
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_hexpand: true,
                        set_label: "Couleur",
                    },

                    gtk::Button {
                        set_valign: gtk::Align::Center,
                        connect_clicked => PopoverInput::OpenColorDialog,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,
                            set_valign: gtk::Align::Center,

                            #[name(preview_area)]
                            gtk::DrawingArea {
                                set_content_width: 28,
                                set_content_height: 16,
                                set_valign: gtk::Align::Center,
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_label: "Choisir…",
                            },
                        },
                    },
                },

                // Quick swatches of colors already used on other weeks
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 6,
                    #[watch]
                    set_visible: !model.used_colors.is_empty(),

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_label: "Couleurs utilisées",
                    },

                    #[name(swatches_flow)]
                    gtk::FlowBox {
                        set_selection_mode: gtk::SelectionMode::None,
                        set_homogeneous: true,
                        set_max_children_per_line: 6,
                        set_min_children_per_line: 1,
                        set_row_spacing: 4,
                        set_column_spacing: 4,
                        set_halign: gtk::Align::Start,
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                gtk::Button {
                    set_label: "Couleur par défaut",
                    #[watch]
                    set_sensitive: model.forced_color.is_some(),
                    #[watch]
                    set_tooltip_text: Some(model.reset_tooltip()),
                    connect_clicked => PopoverInput::ResetToDefault,
                },
            },
        }
    }

    fn init(
        color_dialog_open: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let default_color = Color {
            red: 255,
            green: 255,
            blue: 255,
        };
        let preview_color = Rc::new(Cell::new(default_color));

        let model = Self {
            open_week: None,
            title: String::new(),
            subtitle: None,
            forced_color: None,
            effective_color: default_color,
            used_colors: Vec::new(),
            preview_color: Rc::clone(&preview_color),
            swatches_dirty: false,
            pending_popup: None,
            pending_popdown: false,
            suppress_closed: Rc::new(Cell::new(false)),
            color_dialog_open,
            color_dialog_cancellable: Rc::new(RefCell::new(None)),
        };

        let widgets = view_output!();

        {
            let preview_color = Rc::clone(&preview_color);
            widgets
                .preview_area
                .set_draw_func(move |_area, cr, width, height| {
                    let color = preview_color.get();
                    let w = width as f64;
                    let h = height as f64;
                    draw_rounded_rect_path(
                        cr,
                        0.5,
                        0.5,
                        (w - 1.0).max(0.0),
                        (h - 1.0).max(0.0),
                        3.0,
                    );
                    cr.set_source_rgb(
                        color.red as f64 / 255.0,
                        color.green as f64 / 255.0,
                        color.blue as f64 / 255.0,
                    );
                    let _ = cr.fill_preserve();
                    if is_dark_color(color) {
                        cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
                    } else {
                        cr.set_source_rgba(0.0, 0.0, 0.0, 0.25);
                    }
                    cr.set_line_width(1.0);
                    let _ = cr.stroke();
                });
        }

        {
            let input_sender = sender.input_sender().clone();
            let suppress_closed = Rc::clone(&model.suppress_closed);
            widgets.root_popover.connect_closed(move |_| {
                if !suppress_closed.get() {
                    input_sender.emit(PopoverInput::Closed);
                }
            });
        }

        let key_controller = gtk::EventControllerKey::new();
        {
            let popover_weak = widgets.root_popover.downgrade();
            key_controller.connect_key_pressed(move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    if let Some(popover) = popover_weak.upgrade() {
                        popover.popdown();
                    }
                    gtk::glib::Propagation::Stop
                } else {
                    gtk::glib::Propagation::Proceed
                }
            });
        }
        widgets.root_popover.add_controller(key_controller);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.pending_popup = None;
        self.pending_popdown = false;
        self.swatches_dirty = false;

        match msg {
            PopoverInput::Open(data) => {
                self.cancel_color_dialog();
                self.open_week = Some(data.week_id);
                self.title = data.title;
                self.subtitle = data.subtitle;
                self.forced_color = data.forced_color;
                self.effective_color = data.effective_color;
                self.used_colors = data.used_colors;
                self.preview_color.set(self.effective_color);
                self.swatches_dirty = true;
                self.pending_popup = Some(data.pointing_to);
            }
            PopoverInput::Sync(data) => {
                if self.open_week.is_none() {
                    return;
                }
                if self.used_colors != data.used_colors || self.forced_color != data.forced_color {
                    self.swatches_dirty = true;
                }
                self.title = data.title;
                self.subtitle = data.subtitle;
                self.forced_color = data.forced_color;
                self.effective_color = data.effective_color;
                self.used_colors = data.used_colors;
                self.preview_color.set(self.effective_color);
            }
            PopoverInput::Close => {
                self.cancel_color_dialog();
                if self.open_week.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            PopoverInput::Closed => {
                if !root.is_visible() {
                    self.cancel_color_dialog();
                    if self.open_week.take().is_some() {
                        sender.output(PopoverOutput::Closed).unwrap();
                    }
                }
            }
            PopoverInput::OpenColorDialog => {
                if self.open_week.is_none() || self.color_dialog_open.get() {
                    return;
                }
                let dialog = gtk::ColorDialog::builder()
                    .title("Choisir la couleur de la semaine")
                    .with_alpha(false)
                    .modal(true)
                    .build();
                let parent = root.root().and_downcast::<gtk::Window>();
                let initial = appearance_dialog::color_to_rgba(self.effective_color);
                let cancellable = gtk::gio::Cancellable::new();
                *self.color_dialog_cancellable.borrow_mut() = Some(cancellable.clone());
                self.color_dialog_open.set(true);

                let input_sender = sender.input_sender().clone();
                let color_dialog_open = Rc::clone(&self.color_dialog_open);
                let cancellable_slot = Rc::clone(&self.color_dialog_cancellable);
                let cancellable_check = cancellable.clone();
                dialog.choose_rgba(
                    parent.as_ref(),
                    Some(&initial),
                    Some(&cancellable),
                    move |result| {
                        let is_current = {
                            let mut slot = cancellable_slot.borrow_mut();
                            if slot.as_ref() == Some(&cancellable_check) {
                                *slot = None;
                                color_dialog_open.set(false);
                                true
                            } else {
                                false
                            }
                        };
                        if is_current && let Ok(rgba) = result {
                            input_sender.emit(PopoverInput::SelectColor(
                                appearance_dialog::rgba_to_color(&rgba),
                            ));
                        }
                    },
                );
            }
            PopoverInput::SelectColor(color) => {
                let Some(week_id) = self.open_week else {
                    return;
                };
                if self.forced_color == Some(color) {
                    return;
                }
                self.forced_color = Some(color);
                self.effective_color = color;
                self.preview_color.set(color);
                self.swatches_dirty = true;
                sender
                    .output(PopoverOutput::SetWeekColor(week_id, Some(color)))
                    .unwrap();
            }
            PopoverInput::ResetToDefault => {
                let Some(week_id) = self.open_week else {
                    return;
                };
                if self.forced_color.is_none() {
                    return;
                }
                self.forced_color = None;
                self.swatches_dirty = true;
                sender
                    .output(PopoverOutput::SetWeekColor(week_id, None))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, sender: ComponentSender<Self>) {
        widgets.preview_area.queue_draw();

        if self.swatches_dirty {
            while let Some(child) = widgets.swatches_flow.first_child() {
                widgets.swatches_flow.remove(&child);
            }
            for &color in &self.used_colors {
                let is_selected = self.forced_color == Some(color);
                let btn = build_swatch_button(color, is_selected, sender.input_sender().clone());
                widgets.swatches_flow.insert(&btn, -1);
                if let Some(flow_child) = btn.parent() {
                    flow_child.set_focusable(false);
                }
            }
        }

        if let Some(rect) = self.pending_popup {
            widgets.root_popover.set_pointing_to(Some(&rect));
            widgets.root_popover.popup();
        } else if self.pending_popdown {
            self.suppress_closed.set(true);
            widgets.root_popover.popdown();
            self.suppress_closed.set(false);
        }
    }
}

fn build_swatch_button(
    color: Color,
    is_selected: bool,
    input_sender: relm4::Sender<PopoverInput>,
) -> gtk::Button {
    let btn = gtk::Button::new();
    btn.add_css_class("flat");
    btn.add_css_class("circular");
    btn.set_tooltip_text(Some(&format!(
        "#{:02X}{:02X}{:02X}",
        color.red, color.green, color.blue
    )));

    let da = gtk::DrawingArea::new();
    da.set_content_width(26);
    da.set_content_height(26);
    da.set_draw_func(move |_area, cr, width, height| {
        let cx = width as f64 / 2.0;
        let cy = height as f64 / 2.0;
        let max_r = (width.min(height) as f64) / 2.0;

        let disc_r = if is_selected {
            cr.set_source_rgb(53.0 / 255.0, 132.0 / 255.0, 228.0 / 255.0);
            cr.set_line_width(2.0);
            cr.arc(cx, cy, (max_r - 1.5).max(1.0), 0.0, std::f64::consts::TAU);
            let _ = cr.stroke();
            (max_r - 4.0).max(1.0)
        } else {
            (max_r - 2.0).max(1.0)
        };

        cr.arc(cx, cy, disc_r, 0.0, std::f64::consts::TAU);
        cr.set_source_rgb(
            color.red as f64 / 255.0,
            color.green as f64 / 255.0,
            color.blue as f64 / 255.0,
        );
        let _ = cr.fill_preserve();

        if is_dark_color(color) {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
        } else {
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.25);
        }
        cr.set_line_width(1.0);
        let _ = cr.stroke();

        if is_selected {
            if is_dark_color(color) {
                cr.set_source_rgb(0.97, 0.97, 0.98);
            } else {
                cr.set_source_rgb(0.11, 0.11, 0.13);
            }
            cr.set_line_width(2.0);
            cr.set_line_cap(gtk::cairo::LineCap::Round);
            cr.set_line_join(gtk::cairo::LineJoin::Round);
            cr.move_to(cx - 4.0, cy + 0.3);
            cr.line_to(cx - 1.2, cy + 3.2);
            cr.line_to(cx + 4.2, cy - 2.8);
            let _ = cr.stroke();
        }
    });

    btn.set_child(Some(&da));
    btn.connect_clicked(move |_| {
        input_sender.emit(PopoverInput::SelectColor(color));
    });
    btn
}

fn draw_rounded_rect_path(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    let r = radius.min(w / 2.0).min(h / 2.0).max(0.0);
    let right = x + w;
    let bottom = y + h;
    cr.new_sub_path();
    cr.arc(right - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(right - r, bottom - r, r, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(
        x + r,
        bottom - r,
        r,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    cr.arc(
        x + r,
        y + r,
        r,
        std::f64::consts::PI,
        3.0 * std::f64::consts::FRAC_PI_2,
    );
    cr.close_path();
}

/// Collects distinct custom colors already used on other weeks of the document
/// (excluding `current_week_id`), preserving deterministic iteration order.
pub(super) fn collect_used_week_colors(
    display_config: &DisplayConfig,
    current_week_id: WeekId,
) -> Vec<Color> {
    let mut colors = Vec::new();
    for (week_id, &color) in display_config.week_colors.iter() {
        if week_id == current_week_id {
            continue;
        }
        if !colors.contains(&color) {
            colors.push(color);
        }
    }
    colors
}

/// Resolves the effective background color of a week column using the exact
/// priority shared with the grid and XLSX export:
/// forced week color > no-interrogation color > annotation color (if enabled) > background color.
pub(super) fn resolve_effective_week_color(
    display_config: &DisplayConfig,
    week_id: WeekId,
    has_interrogations: bool,
    has_annotation: bool,
) -> Color {
    if let Some(color) = display_config.forced_week_color(week_id) {
        return color;
    }
    if !has_interrogations {
        return display_config.palette.no_interrogation_color;
    }
    if has_annotation && display_config.palette.annotation_color_enabled {
        return display_config.palette.annotation_color;
    }
    display_config.palette.background_color
}

fn is_dark_color(color: Color) -> bool {
    fn linearize(c: u8) -> f64 {
        let v = c as f64 / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    let luminance = 0.2126 * linearize(color.red)
        + 0.7152 * linearize(color.green)
        + 0.0722 * linearize(color.blue);
    luminance < 0.28
}

#[cfg(test)]
mod tests {
    use super::*;
    use collomatique_state_colloscopes::ids::Id;

    fn wid(n: u64) -> WeekId {
        unsafe { WeekId::new(n) }
    }

    #[test]
    fn collect_used_week_colors_deduplicates_and_excludes_only_current_week() {
        let mut config = DisplayConfig::default();
        let red = Color {
            red: 220,
            green: 80,
            blue: 80,
        };
        let blue = Color {
            red: 80,
            green: 140,
            blue: 220,
        };
        let green = Color {
            red: 90,
            green: 190,
            blue: 110,
        };

        config.week_colors.insert(wid(1), red);
        config.week_colors.insert(wid(2), blue);
        config.week_colors.insert(wid(3), red);
        config.week_colors.insert(wid(4), green);

        // Current week shares `red` with week 3 -> `red` remains in the palette.
        assert_eq!(
            collect_used_week_colors(&config, wid(1)),
            vec![blue, red, green]
        );
        // Current week is the sole user of `green` -> `green` is omitted.
        assert_eq!(collect_used_week_colors(&config, wid(4)), vec![red, blue]);
        // Week without custom color sees all distinct colors from other weeks.
        assert_eq!(
            collect_used_week_colors(&config, wid(9)),
            vec![red, blue, green]
        );
    }

    #[test]
    fn collect_used_week_colors_is_empty_when_only_current_week_is_colored() {
        let mut config = DisplayConfig::default();
        config.week_colors.insert(
            wid(1),
            Color {
                red: 100,
                green: 150,
                blue: 200,
            },
        );
        assert!(collect_used_week_colors(&config, wid(1)).is_empty());
    }

    #[test]
    fn resolve_effective_week_color_follows_priority() {
        let mut config = DisplayConfig::default();
        let forced = Color {
            red: 12,
            green: 34,
            blue: 56,
        };
        config.week_colors.insert(wid(1), forced);

        // 1. Forced color always wins (even with no interrogations + annotation)
        assert_eq!(
            resolve_effective_week_color(&config, wid(1), false, true),
            forced
        );

        // 2. No-interrogation week beats annotation
        assert_eq!(
            resolve_effective_week_color(&config, wid(2), false, true),
            config.palette.no_interrogation_color
        );

        // 3. Annotated week uses annotation color when enabled
        assert_eq!(
            resolve_effective_week_color(&config, wid(2), true, true),
            config.palette.annotation_color
        );

        // 4. Plain week falls back to background color
        assert_eq!(
            resolve_effective_week_color(&config, wid(2), true, false),
            config.palette.background_color
        );

        // Annotation color disabled falls back to background color
        config.palette.annotation_color_enabled = false;
        assert_eq!(
            resolve_effective_week_color(&config, wid(2), true, true),
            config.palette.background_color
        );
    }

    #[test]
    fn is_dark_color_distinguishes_dark_and_light() {
        assert!(is_dark_color(Color {
            red: 0,
            green: 0,
            blue: 0,
        }));
        assert!(is_dark_color(Color {
            red: 30,
            green: 45,
            blue: 90,
        }));
        assert!(!is_dark_color(Color {
            red: 255,
            green: 255,
            blue: 255,
        }));
        assert!(!is_dark_color(Color {
            red: 255,
            green: 255,
            blue: 0,
        }));
    }
}
