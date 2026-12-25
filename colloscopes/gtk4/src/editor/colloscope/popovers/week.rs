use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::gio::prelude::CancellableExt;
use gtk::pango;
use gtk::prelude::{
    BoxExt, ButtonExt, CastNone, DrawingAreaExt, DrawingAreaExtManual, EditableExt, EntryExt,
    ObjectExt, OrientableExt, PopoverExt, WidgetExt,
};
use non_empty_string::NonEmptyString;
use relm4::gtk;
use relm4::{Component, ComponentParts, ComponentSender};

use collomatique_state_colloscopes::WeekId;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::display_config::{Color, DisplayConfig, DisplayPalette};

use super::super::appearance_dialog;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomSwatch {
    pub color: Color,
    /// Full tooltip listing annotations (or week numbers) and the hex color.
    pub tooltip: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DefaultSwatchKind {
    Background,
    NoInterrogation,
    Annotation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultSwatch {
    pub color: Color,
    pub short_label: &'static str,
    pub tooltip: String,
    /// True for the leftmost swatch representing this column's automatic default.
    /// Clicking it resets the week to `None`.
    pub is_column_default: bool,
}

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub week_id: WeekId,
    pub title: String,
    pub subtitle: Option<String>,
    pub has_interrogations: bool,
    pub annotation: String,
    pub forced_color: Option<Color>,
    pub effective_color: Color,
    pub custom_swatches: Vec<CustomSwatch>,
    pub default_swatches: Vec<DefaultSwatch>,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub title: String,
    pub subtitle: Option<String>,
    pub has_interrogations: bool,
    pub annotation: String,
    pub forced_color: Option<Color>,
    pub effective_color: Color,
    pub custom_swatches: Vec<CustomSwatch>,
    pub default_swatches: Vec<DefaultSwatch>,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PopoverOpenData),
    Sync(PopoverSyncData),
    Close,
    Closed,
    WeekStatusToggled(bool),
    AnnotationChanged(String),
    CommitAnnotation,
    OpenColorDialog,
    DialogColorSelected(WeekId, Color),
    SelectColor(Color),
    ResetToDefault,
}

#[derive(Debug)]
pub enum PopoverOutput {
    SetWeekStatus(WeekId, bool),
    SetWeekAnnotation(WeekId, Option<NonEmptyString>),
    SetWeekColor(WeekId, Option<Color>),
    Closed,
}

pub struct Popover {
    open_week: Option<WeekId>,
    title: String,
    subtitle: Option<String>,
    has_interrogations: bool,
    saved_annotation: String,
    draft_annotation: String,
    forced_color: Option<Color>,
    effective_color: Color,
    custom_swatches: Vec<CustomSwatch>,
    default_swatches: Vec<DefaultSwatch>,

    preview_color: Rc<Cell<Color>>,
    swatches_dirty: bool,
    switch_dirty: bool,
    annotation_entry_dirty: bool,
    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    suppress_closed: Rc<Cell<bool>>,
    suppress_switch_changed: Rc<Cell<bool>>,
    suppress_entry_changed: Rc<Cell<bool>>,
    color_dialog_cancellable: Rc<RefCell<Option<gtk::gio::Cancellable>>>,
}

impl Popover {
    fn cancel_color_dialog(&self) {
        if let Some(cancellable) = self.color_dialog_cancellable.borrow_mut().take() {
            cancellable.cancel();
        }
    }

    fn is_annotation_dirty(&self) -> bool {
        self.draft_annotation.trim() != self.saved_annotation.trim()
    }
}

#[relm4::component(pub)]
impl Component for Popover {
    type Init = ();
    type Input = PopoverInput;
    type Output = PopoverOutput;
    type CommandOutput = ();

    view! {
        #[root]
        root_popover = gtk::Popover {
            set_autohide: false,
            set_has_arrow: true,
            set_width_request: 260,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 10,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 12,
                set_margin_end: 12,

                // Header: week number + date range
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,
                    set_hexpand: true,

                    gtk::Label {
                        add_css_class: "heading",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        set_max_width_chars: 32,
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
                        set_max_width_chars: 32,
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

                // Middle section: "Semaine avec colles" switch + annotation editor
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 6,
                    set_hexpand: true,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 8,
                        set_hexpand: true,

                        gtk::Label {
                            set_label: "Semaine avec colles",
                            set_use_markup: false,
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_valign: gtk::Align::Center,
                            set_hexpand: true,
                        },

                        #[name(interrogations_switch)]
                        gtk::Switch {
                            set_valign: gtk::Align::Center,
                            set_active: true,
                            #[watch]
                            set_tooltip_text: Some(if model.has_interrogations {
                                "Désactiver les colles pour la semaine"
                            } else {
                                "Réactiver les colles pour la semaine"
                            }),
                        },
                    },

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        add_css_class: "linked",
                        set_hexpand: true,

                        #[name(annotation_entry)]
                        gtk::Entry {
                            set_hexpand: true,
                            set_width_chars: 14,
                            set_placeholder_text: Some("Annotation…"),
                            connect_activate => PopoverInput::CommitAnnotation,
                        },

                        #[name(annotation_commit_btn)]
                        gtk::Button {
                            set_icon_name: "object-select-symbolic",
                            set_tooltip_text: Some("Enregistrer l'annotation"),
                            #[watch]
                            set_sensitive: model.is_annotation_dirty(),
                            connect_clicked => PopoverInput::CommitAnnotation,
                        },
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Row 1: modal color picker button + active palette defaults
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 8,
                    set_valign: gtk::Align::Start,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 2,
                        set_halign: gtk::Align::Center,
                        set_valign: gtk::Align::Start,

                        gtk::Button {
                            set_halign: gtk::Align::Center,
                            set_valign: gtk::Align::Center,
                            set_tooltip_text: Some("Choisir une couleur personnalisée"),
                            connect_clicked => PopoverInput::OpenColorDialog,

                            #[name(preview_area)]
                            gtk::DrawingArea {
                                set_content_width: 30,
                                set_content_height: 20,
                                set_valign: gtk::Align::Center,
                            },
                        },

                        gtk::Label {
                            add_css_class: "dimmed",
                            add_css_class: "caption",
                            set_use_markup: false,
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_label: "Autre…",
                        },
                    },

                    gtk::Separator {
                        set_orientation: gtk::Orientation::Vertical,
                        set_margin_top: 2,
                        set_margin_bottom: 2,
                    },

                    #[name(default_swatches_box)]
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 4,
                        set_halign: gtk::Align::Start,
                        set_valign: gtk::Align::Start,
                        set_hexpand: true,
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                    #[watch]
                    set_visible: !model.custom_swatches.is_empty(),
                },

                // Row 2: custom colors already used on other columns (shown only if any exist)
                gtk::ScrolledWindow {
                    set_hscrollbar_policy: gtk::PolicyType::Automatic,
                    set_vscrollbar_policy: gtk::PolicyType::Never,
                    set_propagate_natural_width: false,
                    set_propagate_natural_height: true,
                    set_hexpand: true,
                    #[watch]
                    set_visible: !model.custom_swatches.is_empty(),

                    #[name(custom_swatches_box)]
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 4,
                        set_halign: gtk::Align::Start,
                        set_valign: gtk::Align::Center,
                    },
                },
            },
        }
    }

    fn init(
        _init: Self::Init,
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
            has_interrogations: true,
            saved_annotation: String::new(),
            draft_annotation: String::new(),
            forced_color: None,
            effective_color: default_color,
            custom_swatches: Vec::new(),
            default_swatches: Vec::new(),
            preview_color: Rc::clone(&preview_color),
            swatches_dirty: false,
            switch_dirty: false,
            annotation_entry_dirty: false,
            pending_popup: None,
            pending_popdown: false,
            suppress_closed: Rc::new(Cell::new(false)),
            suppress_switch_changed: Rc::new(Cell::new(false)),
            suppress_entry_changed: Rc::new(Cell::new(false)),
            color_dialog_cancellable: Rc::new(RefCell::new(None)),
        };

        let widgets = view_output!();

        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&model.suppress_switch_changed);
            widgets
                .interrogations_switch
                .connect_state_set(move |_switch, state| {
                    if !suppress.get() {
                        input_sender.emit(PopoverInput::WeekStatusToggled(state));
                    }
                    gtk::glib::Propagation::Proceed
                });
        }

        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&model.suppress_entry_changed);
            widgets.annotation_entry.connect_changed(move |entry| {
                if !suppress.get() {
                    input_sender.emit(PopoverInput::AnnotationChanged(entry.text().into()));
                }
            });
        }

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
                        5.0,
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
        self.switch_dirty = false;
        self.annotation_entry_dirty = false;

        match msg {
            PopoverInput::Open(data) => {
                self.cancel_color_dialog();
                self.open_week = Some(data.week_id);
                self.title = data.title;
                self.subtitle = data.subtitle;
                self.has_interrogations = data.has_interrogations;
                self.switch_dirty = true;
                self.saved_annotation = data.annotation.clone();
                self.draft_annotation = data.annotation;
                self.annotation_entry_dirty = true;
                self.forced_color = data.forced_color;
                self.effective_color = data.effective_color;
                self.custom_swatches = data.custom_swatches;
                self.default_swatches = data.default_swatches;
                self.preview_color.set(self.effective_color);
                self.swatches_dirty = true;
                self.pending_popup = Some(data.pointing_to);
            }
            PopoverInput::Sync(data) => {
                if self.open_week.is_none() {
                    return;
                }
                if self.custom_swatches != data.custom_swatches
                    || self.default_swatches != data.default_swatches
                    || self.forced_color != data.forced_color
                {
                    self.swatches_dirty = true;
                }
                self.title = data.title;
                self.subtitle = data.subtitle;
                if self.has_interrogations != data.has_interrogations {
                    self.has_interrogations = data.has_interrogations;
                    self.switch_dirty = true;
                }
                if self.saved_annotation != data.annotation {
                    self.saved_annotation = data.annotation.clone();
                    self.draft_annotation = data.annotation;
                    self.annotation_entry_dirty = true;
                }
                self.forced_color = data.forced_color;
                self.effective_color = data.effective_color;
                self.custom_swatches = data.custom_swatches;
                self.default_swatches = data.default_swatches;
                self.preview_color.set(self.effective_color);
            }
            PopoverInput::Close => {
                if self.open_week.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            PopoverInput::Closed => {
                if !root.is_visible() && self.open_week.take().is_some() {
                    sender.output(PopoverOutput::Closed).unwrap();
                }
            }
            PopoverInput::WeekStatusToggled(active) => {
                let Some(week_id) = self.open_week else {
                    return;
                };
                if self.has_interrogations == active {
                    return;
                }
                self.has_interrogations = active;
                sender
                    .output(PopoverOutput::SetWeekStatus(week_id, active))
                    .unwrap();
            }
            PopoverInput::AnnotationChanged(text) => {
                self.draft_annotation = text;
            }
            PopoverInput::CommitAnnotation => {
                let Some(week_id) = self.open_week else {
                    return;
                };
                if !self.is_annotation_dirty() {
                    return;
                }
                let trimmed = self.draft_annotation.trim().to_string();
                let annotation = NonEmptyString::new(trimmed.clone()).ok();
                self.saved_annotation = trimmed.clone();
                self.draft_annotation = trimmed;
                self.annotation_entry_dirty = true;
                sender
                    .output(PopoverOutput::SetWeekAnnotation(week_id, annotation))
                    .unwrap();
            }
            PopoverInput::OpenColorDialog => {
                let Some(week_id) = self.open_week.take() else {
                    return;
                };
                let parent = root.root().and_downcast::<gtk::Window>();
                let initial = appearance_dialog::color_to_rgba(self.effective_color);
                let prev_forced = self.forced_color;

                // Close the popover synchronously before presenting the modal
                // `GtkColorDialog` so the `xdg_popup` surface never stacks
                // above the color picker window on Wayland/compositors.
                self.suppress_closed.set(true);
                root.popdown();
                self.suppress_closed.set(false);
                sender.output(PopoverOutput::Closed).unwrap();

                self.cancel_color_dialog();
                let dialog = gtk::ColorDialog::builder()
                    .title("Choisir la couleur de la semaine")
                    .with_alpha(false)
                    .modal(true)
                    .build();
                let cancellable = gtk::gio::Cancellable::new();
                *self.color_dialog_cancellable.borrow_mut() = Some(cancellable.clone());

                let input_sender = sender.input_sender().clone();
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
                                true
                            } else {
                                false
                            }
                        };
                        if is_current && let Ok(rgba) = result {
                            let color = appearance_dialog::rgba_to_color(&rgba);
                            if prev_forced != Some(color) {
                                input_sender
                                    .emit(PopoverInput::DialogColorSelected(week_id, color));
                            }
                        }
                    },
                );
            }
            PopoverInput::DialogColorSelected(week_id, color) => {
                sender
                    .output(PopoverOutput::SetWeekColor(week_id, Some(color)))
                    .unwrap();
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

        if self.switch_dirty {
            self.suppress_switch_changed.set(true);
            widgets
                .interrogations_switch
                .set_active(self.has_interrogations);
            self.suppress_switch_changed.set(false);
        }

        if self.annotation_entry_dirty {
            self.suppress_entry_changed.set(true);
            widgets.annotation_entry.set_text(&self.draft_annotation);
            widgets.annotation_entry.set_position(-1);
            self.suppress_entry_changed.set(false);
        }

        if self.is_annotation_dirty() {
            widgets
                .annotation_commit_btn
                .add_css_class("suggested-action");
        } else {
            widgets
                .annotation_commit_btn
                .remove_css_class("suggested-action");
        }

        if self.swatches_dirty {
            while let Some(child) = widgets.custom_swatches_box.first_child() {
                widgets.custom_swatches_box.remove(&child);
            }
            while let Some(child) = widgets.default_swatches_box.first_child() {
                widgets.default_swatches_box.remove(&child);
            }

            let matched_in_custom = self
                .forced_color
                .is_some_and(|c| self.custom_swatches.iter().any(|s| s.color == c));

            for swatch in &self.custom_swatches {
                let is_selected = self.forced_color == Some(swatch.color);
                let item = build_swatch_item(swatch.color, is_selected, None, &swatch.tooltip, {
                    let sender = sender.input_sender().clone();
                    let color = swatch.color;
                    move || sender.emit(PopoverInput::SelectColor(color))
                });
                widgets.custom_swatches_box.append(&item);
            }

            for swatch in &self.default_swatches {
                let is_selected = if swatch.is_column_default {
                    self.forced_color.is_none()
                } else {
                    !matched_in_custom && self.forced_color == Some(swatch.color)
                };
                let item = build_swatch_item(
                    swatch.color,
                    is_selected,
                    Some(swatch.short_label),
                    &swatch.tooltip,
                    {
                        let sender = sender.input_sender().clone();
                        let is_col_default = swatch.is_column_default;
                        let color = swatch.color;
                        move || {
                            if is_col_default {
                                sender.emit(PopoverInput::ResetToDefault);
                            } else {
                                sender.emit(PopoverInput::SelectColor(color));
                            }
                        }
                    },
                );
                widgets.default_swatches_box.append(&item);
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

fn build_swatch_item<F: Fn() + 'static>(
    color: Color,
    is_selected: bool,
    caption: Option<&str>,
    tooltip: &str,
    on_click: F,
) -> gtk::Box {
    let container = gtk::Box::new(gtk::Orientation::Vertical, 2);
    container.set_halign(gtk::Align::Center);
    container.set_valign(gtk::Align::Start);
    if caption.is_some() {
        container.set_width_request(44);
    }
    container.set_tooltip_text(Some(tooltip));

    let btn = gtk::Button::new();
    btn.add_css_class("flat");
    btn.add_css_class("circular");
    btn.set_halign(gtk::Align::Center);
    btn.set_tooltip_text(Some(tooltip));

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
    btn.connect_clicked(move |_| on_click());
    container.append(&btn);

    if let Some(caption) = caption {
        let label = gtk::Label::new(Some(caption));
        label.add_css_class("dimmed");
        label.add_css_class("caption");
        label.set_use_markup(false);
        label.set_halign(gtk::Align::Center);
        label.set_justify(gtk::Justification::Center);
        container.append(&label);
    }

    container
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

fn format_hex(color: Color) -> String {
    format!("#{:02X}{:02X}{:02X}", color.red, color.green, color.blue)
}

/// Builds the swatches for all active palette defaults, deduplicating identical
/// RGB values and always placing this column's own automatic default leftmost.
pub(in super::super) fn build_default_swatches(
    palette: &DisplayPalette,
    has_interrogations: bool,
    has_annotation: bool,
) -> Vec<DefaultSwatch> {
    let column_kind = if !has_interrogations {
        DefaultSwatchKind::NoInterrogation
    } else if has_annotation && palette.annotation_color_enabled {
        DefaultSwatchKind::Annotation
    } else {
        DefaultSwatchKind::Background
    };

    let swatch_meta =
        |kind: DefaultSwatchKind| -> (Color, &'static str, &'static str, &'static str) {
            match kind {
                DefaultSwatchKind::Background => {
                    (palette.background_color, "Fond", "Couleur de fond", "fond")
                }
                DefaultSwatchKind::NoInterrogation => (
                    palette.no_interrogation_color,
                    "Sans colle",
                    "Couleur des semaines sans colle",
                    "sans colle",
                ),
                DefaultSwatchKind::Annotation => (
                    palette.annotation_color,
                    "Annotée",
                    "Couleur des semaines annotées",
                    "annotée",
                ),
            }
        };

    let (column_color, _col_short, _col_title, col_desc) = swatch_meta(column_kind);

    let mut candidates = vec![
        DefaultSwatchKind::Background,
        DefaultSwatchKind::NoInterrogation,
    ];
    if palette.annotation_color_enabled {
        candidates.push(DefaultSwatchKind::Annotation);
    }

    let mut swatches = vec![DefaultSwatch {
        color: column_color,
        short_label: "Défaut",
        tooltip: format!(
            "Couleur par défaut de cette semaine : {col_desc} ({})",
            format_hex(column_color)
        ),
        is_column_default: true,
    }];
    let mut seen_colors = vec![column_color];

    for kind in candidates {
        if kind == column_kind {
            continue;
        }
        let (color, short_label, title, _desc) = swatch_meta(kind);
        if seen_colors.contains(&color) {
            continue;
        }
        seen_colors.push(color);
        swatches.push(DefaultSwatch {
            color,
            short_label,
            tooltip: format!("{title} ({})", format_hex(color)),
            is_column_default: false,
        });
    }

    swatches
}

/// Builds the scrollable left-hand swatches for custom colors currently forced
/// on week columns in chronological week order, annotated with the annotations
/// (or week numbers) that use each color.
///
/// Colors that already appear in `default_swatches` are omitted unless they
/// carry at least one annotation, avoiding redundant unlabelled duplicates when
/// a palette default color is forced onto a plain week.
pub(in super::super) fn build_custom_swatches(
    params: &Parameters,
    display_config: &DisplayConfig,
    default_swatches: &[DefaultSwatch],
) -> Vec<CustomSwatch> {
    struct Entry {
        color: Color,
        annotations: Vec<String>,
        week_numbers: Vec<usize>,
    }

    let mut entries: Vec<Entry> = Vec::new();
    for (global_idx, (_period_id, week_id, week)) in params.walk_weeks().enumerate() {
        let Some(color) = display_config.forced_week_color(week_id) else {
            continue;
        };
        let entry = match entries.iter_mut().find(|e| e.color == color) {
            Some(existing) => existing,
            None => {
                entries.push(Entry {
                    color,
                    annotations: Vec::new(),
                    week_numbers: Vec::new(),
                });
                entries.last_mut().expect("just pushed")
            }
        };
        if let Some(annotation) = &week.annotation {
            let trimmed = annotation.as_str().trim();
            if !trimmed.is_empty() && !entry.annotations.iter().any(|a| a == trimmed) {
                entry.annotations.push(trimmed.to_string());
            }
        }
        entry.week_numbers.push(global_idx + 1);
    }

    entries
        .into_iter()
        .filter(|entry| {
            !entry.annotations.is_empty()
                || !default_swatches.iter().any(|d| d.color == entry.color)
        })
        .map(|entry| {
            let hex = format_hex(entry.color);
            let tooltip = if !entry.annotations.is_empty() {
                format!("{} ({hex})", entry.annotations.join(", "))
            } else {
                let weeks = entry
                    .week_numbers
                    .iter()
                    .map(|n| format!("S{n}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{weeks} ({hex})")
            };
            CustomSwatch {
                color: entry.color,
                tooltip,
            }
        })
        .collect()
}

/// Resolves the effective background color of a week column using the exact
/// priority shared with the grid and XLSX export:
/// forced week color > no-interrogation color > annotation color (if enabled) > background color.
pub(in super::super) fn resolve_effective_week_color(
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
    use collomatique_state::AppState;
    use collomatique_state::traits::Manager;
    use collomatique_state_colloscopes::ids::Id;
    use collomatique_state_colloscopes::weeks::WeekDesc;
    use collomatique_state_colloscopes::{Data, DisplayConfigOp, NewId, Op, PeriodOp, WeekOp};
    use non_empty_string::NonEmptyString;

    fn wid(n: u64) -> WeekId {
        unsafe { WeekId::new(n) }
    }

    #[test]
    fn build_default_swatches_places_column_default_leftmost() {
        let palette = DisplayPalette::default();

        // Plain week: [Défaut (Fond), Sans colle, Annotée]
        let plain = build_default_swatches(&palette, true, false);
        assert_eq!(plain.len(), 3);
        assert_eq!(plain[0].short_label, "Défaut");
        assert!(plain[0].is_column_default);
        assert_eq!(plain[0].color, palette.background_color);
        assert_eq!(plain[1].short_label, "Sans colle");
        assert!(!plain[1].is_column_default);
        assert_eq!(plain[2].short_label, "Annotée");
        assert!(!plain[2].is_column_default);

        // No-interrogation annotated week: [Défaut (Sans colle), Fond, Annotée]
        let no_interrog = build_default_swatches(&palette, false, true);
        assert_eq!(no_interrog.len(), 3);
        assert_eq!(no_interrog[0].short_label, "Défaut");
        assert!(no_interrog[0].is_column_default);
        assert_eq!(no_interrog[0].color, palette.no_interrogation_color);
        assert_eq!(no_interrog[1].short_label, "Fond");
        assert_eq!(no_interrog[2].short_label, "Annotée");

        // Annotated week: [Défaut (Annotée), Fond, Sans colle]
        let annotated = build_default_swatches(&palette, true, true);
        assert_eq!(annotated.len(), 3);
        assert_eq!(annotated[0].short_label, "Défaut");
        assert!(annotated[0].is_column_default);
        assert_eq!(annotated[0].color, palette.annotation_color);
        assert_eq!(annotated[1].short_label, "Fond");
        assert_eq!(annotated[2].short_label, "Sans colle");
    }

    #[test]
    fn build_default_swatches_omits_disabled_annotation_and_deduplicates() {
        let palette = DisplayPalette {
            annotation_color_enabled: false,
            ..Default::default()
        };
        let swatches = build_default_swatches(&palette, true, true);
        assert_eq!(swatches.len(), 2);
        assert_eq!(swatches[0].short_label, "Défaut");
        assert!(swatches[0].is_column_default);
        assert_eq!(swatches[0].color, palette.background_color);
        assert_eq!(swatches[1].short_label, "Sans colle");

        // Duplicate RGB between annotation and background is collapsed into column default.
        let default_bg = DisplayPalette::default().background_color;
        let dup_palette = DisplayPalette {
            annotation_color: default_bg,
            ..Default::default()
        };
        let dup_swatches = build_default_swatches(&dup_palette, true, false);
        assert_eq!(dup_swatches.len(), 2);
        assert_eq!(dup_swatches[0].short_label, "Défaut");
        assert!(dup_swatches[0].is_column_default);
        assert_eq!(dup_swatches[1].short_label, "Sans colle");
    }

    #[test]
    fn build_custom_swatches_groups_annotations_and_skips_unannotated_default_dupes() {
        let mut state = AppState::<Data, String>::new(Data::default());
        let Some(NewId::PeriodId(period_id)) = state
            .apply(Op::Period(PeriodOp::AddFront), String::new())
            .unwrap()
        else {
            panic!("expected period id");
        };

        let mut weeks = Vec::new();
        for _ in 0..4 {
            let op = match weeks.last().copied() {
                None => Op::Week(WeekOp::AddFront(period_id, WeekDesc::default())),
                Some(prev) => Op::Week(WeekOp::AddAfter(prev, WeekDesc::default())),
            };
            let Some(NewId::WeekId(w)) = state.apply(op, String::new()).unwrap() else {
                panic!("expected week id");
            };
            weeks.push(w);
        }

        // Annotate weeks 0 and 2, leave weeks 1 and 3 unannotated.
        state
            .apply(
                Op::Week(WeekOp::Update(
                    weeks[0],
                    WeekDesc {
                        interrogations: true,
                        annotation: Some(NonEmptyString::new("Vacances".into()).unwrap()),
                    },
                )),
                String::new(),
            )
            .unwrap();
        state
            .apply(
                Op::Week(WeekOp::Update(
                    weeks[2],
                    WeekDesc {
                        interrogations: true,
                        annotation: Some(NonEmptyString::new("DS".into()).unwrap()),
                    },
                )),
                String::new(),
            )
            .unwrap();

        let blue = Color {
            red: 120,
            green: 180,
            blue: 240,
        };
        let green = Color {
            red: 140,
            green: 220,
            blue: 150,
        };
        let default_ann = state
            .get_data()
            .get_inner_data()
            .display_config
            .palette
            .annotation_color;

        // Force `blue` on weeks 0 ("Vacances") and 2 ("DS"), `green` on week 1 (unannotated),
        // and the palette's annotation color on week 3 (unannotated).
        state
            .apply(
                Op::DisplayConfig(DisplayConfigOp::SetWeekColor(weeks[0], Some(blue))),
                String::new(),
            )
            .unwrap();
        state
            .apply(
                Op::DisplayConfig(DisplayConfigOp::SetWeekColor(weeks[1], Some(green))),
                String::new(),
            )
            .unwrap();
        state
            .apply(
                Op::DisplayConfig(DisplayConfigOp::SetWeekColor(weeks[2], Some(blue))),
                String::new(),
            )
            .unwrap();
        state
            .apply(
                Op::DisplayConfig(DisplayConfigOp::SetWeekColor(weeks[3], Some(default_ann))),
                String::new(),
            )
            .unwrap();

        let inner = state.get_data().get_inner_data();
        let defaults = build_default_swatches(&inner.display_config.palette, true, false);
        let custom = build_custom_swatches(&inner.params, &inner.display_config, &defaults);

        // `default_ann` is unannotated and already in `defaults` -> skipped.
        assert_eq!(custom.len(), 2);
        assert_eq!(custom[0].color, blue);
        assert_eq!(custom[0].tooltip, "Vacances, DS (#78B4F0)");

        assert_eq!(custom[1].color, green);
        assert_eq!(custom[1].tooltip, "S2 (#8CDC96)");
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
