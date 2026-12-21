use adw::prelude::{ActionRowExt, PreferencesGroupExt, PreferencesRowExt};
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, GtkWindowExt, ListBoxRowExt, OrientableExt, WidgetExt,
};
use relm4::{ComponentParts, ComponentSender, SimpleComponent};
use relm4::{adw, gtk};

use collomatique_ops::DisplayConfigContents;
use collomatique_state_colloscopes::display_config::{Color, DisplayConfig, DisplayPalette};

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    should_redraw: bool,
    contents: DisplayConfigContents,
    initial_week_colors_count: usize,
    initial_slot_orientations_count: usize,
}

#[derive(Debug)]
pub enum DialogInput {
    Show(DisplayConfig),
    Cancel,
    Accept,

    UpdateBackgroundColor(Color),
    UpdateStripesEnabled(bool),
    UpdateStripesColor(Color),
    UpdateNoInterrogationColor(Color),
    UpdateAnnotationColorEnabled(bool),
    UpdateAnnotationColor(Color),
    UpdateIncompatViolationColorEnabled(bool),
    UpdateIncompatViolationColor(Color),

    ResetWeekColors,
    ResetSlotOrientations,
    ResetPaletteToDefault,
}

#[derive(Debug)]
pub enum DialogOutput {
    Accepted(DisplayConfigContents),
    /// The dialog just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

pub(super) fn color_to_rgba(color: Color) -> gtk::gdk::RGBA {
    gtk::gdk::RGBA::new(
        color.red as f32 / 255.0,
        color.green as f32 / 255.0,
        color.blue as f32 / 255.0,
        1.0,
    )
}

pub(super) fn rgba_to_color(rgba: &gtk::gdk::RGBA) -> Color {
    Color {
        red: (rgba.red().clamp(0.0, 1.0) * 255.0).round() as u8,
        green: (rgba.green().clamp(0.0, 1.0) * 255.0).round() as u8,
        blue: (rgba.blue().clamp(0.0, 1.0) * 255.0).round() as u8,
    }
}

fn week_colors_subtitle(count: usize) -> String {
    match count {
        0 => "Réinitialisées (seront effacées à la validation)".into(),
        1 => "1 semaine avec couleur personnalisée".into(),
        n => format!("{n} semaines avec couleur personnalisée"),
    }
}

fn slot_orientations_subtitle(count: usize) -> String {
    match count {
        0 => "Réinitialisées (seront effacées à la validation)".into(),
        1 => "1 créneau avec orientation personnalisée".into(),
        n => format!("{n} créneaux avec orientation personnalisée"),
    }
}

impl Dialog {
    fn has_initial_overrides(&self) -> bool {
        self.initial_week_colors_count > 0 || self.initial_slot_orientations_count > 0
    }

    fn can_reset_palette(&self) -> bool {
        self.contents.palette != DisplayPalette::default()
    }

    fn reset_palette_tooltip(&self) -> &'static str {
        if self.can_reset_palette() {
            "Rétablir les couleurs et options par défaut de la palette"
        } else {
            "La palette utilise déjà les valeurs par défaut"
        }
    }
}

#[relm4::component(pub)]
impl SimpleComponent for Dialog {
    type Init = ();

    type Input = DialogInput;
    type Output = DialogOutput;

    view! {
        #[root]
        root_window = adw::Window {
            set_modal: true,
            set_resizable: true,
            #[watch]
            set_visible: !model.hidden,
            set_title: Some("Apparence du colloscope"),
            set_default_size: (500, 620),
            set_size_request: (380, 360),
            connect_close_request[sender] => move |_| {
                sender.input(DialogInput::Cancel);
                gtk::glib::Propagation::Stop
            },
            add_controller = gtk::EventControllerKey {
                connect_key_pressed[sender] => move |_, key, _, _| {
                    if key == gtk::gdk::Key::Escape {
                        sender.input(DialogInput::Cancel);
                        gtk::glib::Propagation::Stop
                    } else {
                        gtk::glib::Propagation::Proceed
                    }
                }
            },

            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        set_title: "Apparence du colloscope",
                    },
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => DialogInput::Cancel,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Valider",
                        add_css_class: "suggested-action",
                        connect_clicked => DialogInput::Accept,
                    },
                },
                #[name(scrolled_window)]
                #[wrap(Some)]
                set_content = &gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_vexpand: true,
                    set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),
                    gtk::Box {
                        set_hexpand: true,
                        set_margin_top: 16,
                        set_margin_bottom: 20,
                        set_margin_start: 16,
                        set_margin_end: 16,
                        set_spacing: 18,
                        set_orientation: gtk::Orientation::Vertical,

                        adw::PreferencesGroup {
                            set_hexpand: true,
                            set_title: "Fond et zébrage",

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Couleur de fond",
                                #[name(background_color_btn)]
                                add_suffix = &gtk::ColorDialogButton {
                                    set_valign: gtk::Align::Center,
                                    #[track(rgba_to_color(&background_color_btn.rgba()) != model.contents.palette.background_color)]
                                    #[block_signal(background_color_changed)]
                                    set_rgba: &color_to_rgba(model.contents.palette.background_color),
                                    set_dialog = &gtk::ColorDialog {
                                        set_title: "Choisir la couleur de fond",
                                        set_with_alpha: false,
                                    },
                                    connect_rgba_notify[sender] => move |widget| {
                                        sender.input(DialogInput::UpdateBackgroundColor(
                                            rgba_to_color(&widget.rgba()),
                                        ));
                                    } @background_color_changed,
                                },
                            },

                            #[name(stripes_enabled_switch)]
                            adw::SwitchRow {
                                set_use_markup: false,
                                set_title: "Activer le zébrage",
                                #[track(model.contents.palette.stripes_color_enabled != stripes_enabled_switch.is_active())]
                                #[block_signal(stripes_enabled_changed)]
                                set_active: model.contents.palette.stripes_color_enabled,
                                connect_active_notify[sender] => move |widget| {
                                    sender.input(DialogInput::UpdateStripesEnabled(widget.is_active()));
                                } @stripes_enabled_changed,
                            },

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Couleur de zébrage",
                                #[watch]
                                set_sensitive: model.contents.palette.stripes_color_enabled,
                                #[name(stripes_color_btn)]
                                add_suffix = &gtk::ColorDialogButton {
                                    set_valign: gtk::Align::Center,
                                    #[track(rgba_to_color(&stripes_color_btn.rgba()) != model.contents.palette.stripes_color)]
                                    #[block_signal(stripes_color_changed)]
                                    set_rgba: &color_to_rgba(model.contents.palette.stripes_color),
                                    set_dialog = &gtk::ColorDialog {
                                        set_title: "Choisir la couleur de zébrage",
                                        set_with_alpha: false,
                                    },
                                    connect_rgba_notify[sender] => move |widget| {
                                        sender.input(DialogInput::UpdateStripesColor(
                                            rgba_to_color(&widget.rgba()),
                                        ));
                                    } @stripes_color_changed,
                                },
                            },
                        },

                        adw::PreferencesGroup {
                            set_hexpand: true,
                            set_title: "Couleurs spéciales",

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Semaines sans colle",
                                #[name(no_interrogation_color_btn)]
                                add_suffix = &gtk::ColorDialogButton {
                                    set_valign: gtk::Align::Center,
                                    #[track(rgba_to_color(&no_interrogation_color_btn.rgba()) != model.contents.palette.no_interrogation_color)]
                                    #[block_signal(no_interrogation_color_changed)]
                                    set_rgba: &color_to_rgba(model.contents.palette.no_interrogation_color),
                                    set_dialog = &gtk::ColorDialog {
                                        set_title: "Choisir la couleur des semaines sans colle",
                                        set_with_alpha: false,
                                    },
                                    connect_rgba_notify[sender] => move |widget| {
                                        sender.input(DialogInput::UpdateNoInterrogationColor(
                                            rgba_to_color(&widget.rgba()),
                                        ));
                                    } @no_interrogation_color_changed,
                                },
                            },

                            #[name(annotation_enabled_switch)]
                            adw::SwitchRow {
                                set_use_markup: false,
                                set_title: "Colorer les semaines annotées",
                                #[track(model.contents.palette.annotation_color_enabled != annotation_enabled_switch.is_active())]
                                #[block_signal(annotation_enabled_changed)]
                                set_active: model.contents.palette.annotation_color_enabled,
                                connect_active_notify[sender] => move |widget| {
                                    sender.input(DialogInput::UpdateAnnotationColorEnabled(widget.is_active()));
                                } @annotation_enabled_changed,
                            },

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Couleur des semaines annotées",
                                #[watch]
                                set_sensitive: model.contents.palette.annotation_color_enabled,
                                #[name(annotation_color_btn)]
                                add_suffix = &gtk::ColorDialogButton {
                                    set_valign: gtk::Align::Center,
                                    #[track(rgba_to_color(&annotation_color_btn.rgba()) != model.contents.palette.annotation_color)]
                                    #[block_signal(annotation_color_changed)]
                                    set_rgba: &color_to_rgba(model.contents.palette.annotation_color),
                                    set_dialog = &gtk::ColorDialog {
                                        set_title: "Choisir la couleur des semaines annotées",
                                        set_with_alpha: false,
                                    },
                                    connect_rgba_notify[sender] => move |widget| {
                                        sender.input(DialogInput::UpdateAnnotationColor(
                                            rgba_to_color(&widget.rgba()),
                                        ));
                                    } @annotation_color_changed,
                                },
                            },

                            #[name(incompat_violation_enabled_switch)]
                            adw::SwitchRow {
                                set_use_markup: false,
                                set_title: "Colorer les incompatibilités",
                                #[track(model.contents.palette.incompat_violation_color_enabled != incompat_violation_enabled_switch.is_active())]
                                #[block_signal(incompat_violation_enabled_changed)]
                                set_active: model.contents.palette.incompat_violation_color_enabled,
                                connect_active_notify[sender] => move |widget| {
                                    sender.input(DialogInput::UpdateIncompatViolationColorEnabled(widget.is_active()));
                                } @incompat_violation_enabled_changed,
                            },

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Couleur des incompatibilités",
                                #[watch]
                                set_sensitive: model.contents.palette.incompat_violation_color_enabled,
                                #[name(incompat_violation_color_btn)]
                                add_suffix = &gtk::ColorDialogButton {
                                    set_valign: gtk::Align::Center,
                                    #[track(rgba_to_color(&incompat_violation_color_btn.rgba()) != model.contents.palette.incompat_violation_color)]
                                    #[block_signal(incompat_violation_color_changed)]
                                    set_rgba: &color_to_rgba(model.contents.palette.incompat_violation_color),
                                    set_dialog = &gtk::ColorDialog {
                                        set_title: "Choisir la couleur des incompatibilités",
                                        set_with_alpha: false,
                                    },
                                    connect_rgba_notify[sender] => move |widget| {
                                        sender.input(DialogInput::UpdateIncompatViolationColor(
                                            rgba_to_color(&widget.rgba()),
                                        ));
                                    } @incompat_violation_color_changed,
                                },
                            },
                        },

                        adw::PreferencesGroup {
                            set_hexpand: true,
                            set_title: "Surcharges personnalisées",
                            #[watch]
                            set_visible: model.has_initial_overrides(),

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Couleurs par semaine",
                                #[watch]
                                set_visible: model.initial_week_colors_count > 0,
                                #[watch]
                                set_subtitle: &week_colors_subtitle(model.contents.week_colors.len()),
                                add_suffix = &gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    set_label: "Réinitialiser",
                                    #[watch]
                                    set_sensitive: !model.contents.week_colors.is_empty(),
                                    connect_clicked => DialogInput::ResetWeekColors,
                                },
                            },

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Orientations par créneau",
                                #[watch]
                                set_visible: model.initial_slot_orientations_count > 0,
                                #[watch]
                                set_subtitle: &slot_orientations_subtitle(model.contents.slot_orientations.len()),
                                add_suffix = &gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    set_label: "Réinitialiser",
                                    #[watch]
                                    set_sensitive: !model.contents.slot_orientations.is_empty(),
                                    connect_clicked => DialogInput::ResetSlotOrientations,
                                },
                            },
                        },

                        gtk::Box {
                            set_halign: gtk::Align::Center,
                            #[watch]
                            set_tooltip_text: Some(model.reset_palette_tooltip()),

                            gtk::Button {
                                set_label: "Restaurer la palette par défaut",
                                #[watch]
                                set_sensitive: model.can_reset_palette(),
                                connect_clicked => DialogInput::ResetPaletteToDefault,
                            },
                        },
                    },
                },
            },
        }
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let model = Dialog {
            hidden: true,
            move_front: false,
            should_redraw: false,
            contents: DisplayConfigContents::default(),
            initial_week_colors_count: 0,
            initial_slot_orientations_count: 0,
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.should_redraw = false;
        self.move_front = false;
        match msg {
            DialogInput::Show(config) => {
                let contents = DisplayConfigContents::from(&config);
                self.initial_week_colors_count = contents.week_colors.len();
                self.initial_slot_orientations_count = contents.slot_orientations.len();
                self.contents = contents;
                self.hidden = false;
                self.move_front = true;
                self.should_redraw = true;
            }
            DialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
            DialogInput::Accept => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    sender
                        .output(DialogOutput::Accepted(self.contents.clone()))
                        .unwrap();
                }
            }
            DialogInput::UpdateBackgroundColor(color) => {
                if self.contents.palette.background_color == color {
                    return;
                }
                self.contents.palette.background_color = color;
            }
            DialogInput::UpdateStripesEnabled(enabled) => {
                if self.contents.palette.stripes_color_enabled == enabled {
                    return;
                }
                self.contents.palette.stripes_color_enabled = enabled;
            }
            DialogInput::UpdateStripesColor(color) => {
                if self.contents.palette.stripes_color == color {
                    return;
                }
                self.contents.palette.stripes_color = color;
            }
            DialogInput::UpdateNoInterrogationColor(color) => {
                if self.contents.palette.no_interrogation_color == color {
                    return;
                }
                self.contents.palette.no_interrogation_color = color;
            }
            DialogInput::UpdateAnnotationColorEnabled(enabled) => {
                if self.contents.palette.annotation_color_enabled == enabled {
                    return;
                }
                self.contents.palette.annotation_color_enabled = enabled;
            }
            DialogInput::UpdateAnnotationColor(color) => {
                if self.contents.palette.annotation_color == color {
                    return;
                }
                self.contents.palette.annotation_color = color;
            }
            DialogInput::UpdateIncompatViolationColorEnabled(enabled) => {
                if self.contents.palette.incompat_violation_color_enabled == enabled {
                    return;
                }
                self.contents.palette.incompat_violation_color_enabled = enabled;
            }
            DialogInput::UpdateIncompatViolationColor(color) => {
                if self.contents.palette.incompat_violation_color == color {
                    return;
                }
                self.contents.palette.incompat_violation_color = color;
            }
            DialogInput::ResetWeekColors => {
                if self.contents.week_colors.is_empty() {
                    return;
                }
                self.contents.week_colors.clear();
            }
            DialogInput::ResetSlotOrientations => {
                if self.contents.slot_orientations.is_empty() {
                    return;
                }
                self.contents.slot_orientations.clear();
            }
            DialogInput::ResetPaletteToDefault => {
                let default_palette = DisplayPalette::default();
                if self.contents.palette == default_palette {
                    return;
                }
                self.contents.palette = default_palette;
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
        if self.should_redraw {
            let adj = widgets.scrolled_window.vadjustment();
            adj.set_value(0.);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_rgba_roundtrip_all_channels() {
        for v in 0u8..=255 {
            let color = Color {
                red: v,
                green: 255 - v,
                blue: v.wrapping_mul(37),
            };
            let rgba = color_to_rgba(color);
            assert_eq!(rgba_to_color(&rgba), color);
        }
    }

    #[test]
    fn rgba_to_color_clamps_out_of_range_values() {
        let clamped = rgba_to_color(&gtk::gdk::RGBA::new(-0.25, 1.5, 0.5, 1.0));
        assert_eq!(
            clamped,
            Color {
                red: 0,
                green: 255,
                blue: 128,
            }
        );
    }

    #[test]
    fn week_colors_subtitle_formatting() {
        assert_eq!(
            week_colors_subtitle(0),
            "Réinitialisées (seront effacées à la validation)"
        );
        assert_eq!(
            week_colors_subtitle(1),
            "1 semaine avec couleur personnalisée"
        );
        assert_eq!(
            week_colors_subtitle(4),
            "4 semaines avec couleur personnalisée"
        );
    }

    #[test]
    fn slot_orientations_subtitle_formatting() {
        assert_eq!(
            slot_orientations_subtitle(0),
            "Réinitialisées (seront effacées à la validation)"
        );
        assert_eq!(
            slot_orientations_subtitle(1),
            "1 créneau avec orientation personnalisée"
        );
        assert_eq!(
            slot_orientations_subtitle(3),
            "3 créneaux avec orientation personnalisée"
        );
    }
}
