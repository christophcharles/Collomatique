use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{BoxExt, CheckButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt};
use relm4::gtk;
use relm4::{Component, ComponentParts, ComponentSender};

use collomatique_state_colloscopes::{SlotId, TextOrientation};

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub slot_id: SlotId,
    pub title: String,
    pub subtitle: String,
    pub default_orientation: TextOrientation,
    pub forced_orientation: Option<TextOrientation>,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub title: String,
    pub subtitle: String,
    pub default_orientation: TextOrientation,
    pub forced_orientation: Option<TextOrientation>,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PopoverOpenData),
    Sync(PopoverSyncData),
    Close,
    Closed,
    SelectOrientation(Option<TextOrientation>),
}

#[derive(Debug)]
pub enum PopoverOutput {
    SetSlotOrientation(SlotId, Option<TextOrientation>),
    Closed,
}

pub struct Popover {
    open_slot: Option<SlotId>,
    title: String,
    subtitle: String,
    default_orientation: TextOrientation,
    forced_orientation: Option<TextOrientation>,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    suppress_closed: Rc<Cell<bool>>,
}

fn default_orientation_label(default_orientation: TextOrientation) -> &'static str {
    match default_orientation {
        TextOrientation::Horizontal => "Par défaut (horizontal)",
        TextOrientation::Vertical => "Par défaut (vertical)",
    }
}

fn orientation_change(
    current: Option<TextOrientation>,
    selected: Option<TextOrientation>,
) -> Option<Option<TextOrientation>> {
    (current != selected).then_some(selected)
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
            set_width_request: 280,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 8,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 12,
                set_margin_end: 12,

                // Header (subject title + teacher · time subtitle)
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
                        set_label: &model.subtitle,
                        #[watch]
                        set_tooltip_text: Some(&model.subtitle),
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                gtk::Label {
                    add_css_class: "dimmed",
                    add_css_class: "caption",
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    set_label: "Orientation du texte",
                },

                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 4,

                    #[name(default_radio)]
                    gtk::CheckButton {
                        #[watch]
                        set_label: Some(default_orientation_label(model.default_orientation)),
                        #[track(default_radio.is_active() != model.forced_orientation.is_none())]
                        #[block_signal(default_toggled)]
                        set_active: model.forced_orientation.is_none(),
                        connect_toggled[sender] => move |btn| {
                            if btn.is_active() {
                                sender.input(PopoverInput::SelectOrientation(None));
                            }
                        } @default_toggled,
                    },

                    #[name(horizontal_radio)]
                    gtk::CheckButton {
                        set_group: Some(&default_radio),
                        set_label: Some("Horizontal"),
                        #[track(horizontal_radio.is_active() != (model.forced_orientation == Some(TextOrientation::Horizontal)))]
                        #[block_signal(horizontal_toggled)]
                        set_active: model.forced_orientation == Some(TextOrientation::Horizontal),
                        connect_toggled[sender] => move |btn| {
                            if btn.is_active() {
                                sender.input(PopoverInput::SelectOrientation(Some(
                                    TextOrientation::Horizontal,
                                )));
                            }
                        } @horizontal_toggled,
                    },

                    #[name(vertical_radio)]
                    gtk::CheckButton {
                        set_group: Some(&default_radio),
                        set_label: Some("Vertical"),
                        #[track(vertical_radio.is_active() != (model.forced_orientation == Some(TextOrientation::Vertical)))]
                        #[block_signal(vertical_toggled)]
                        set_active: model.forced_orientation == Some(TextOrientation::Vertical),
                        connect_toggled[sender] => move |btn| {
                            if btn.is_active() {
                                sender.input(PopoverInput::SelectOrientation(Some(
                                    TextOrientation::Vertical,
                                )));
                            }
                        } @vertical_toggled,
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
        let model = Self {
            open_slot: None,
            title: String::new(),
            subtitle: String::new(),
            default_orientation: TextOrientation::Horizontal,
            forced_orientation: None,
            pending_popup: None,
            pending_popdown: false,
            suppress_closed: Rc::new(Cell::new(false)),
        };

        let widgets = view_output!();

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

        match msg {
            PopoverInput::Open(data) => {
                self.open_slot = Some(data.slot_id);
                self.title = data.title;
                self.subtitle = data.subtitle;
                self.default_orientation = data.default_orientation;
                self.forced_orientation = data.forced_orientation;
                self.pending_popup = Some(data.pointing_to);
            }
            PopoverInput::Sync(data) => {
                if self.open_slot.is_none() {
                    return;
                }
                self.title = data.title;
                self.subtitle = data.subtitle;
                self.default_orientation = data.default_orientation;
                self.forced_orientation = data.forced_orientation;
            }
            PopoverInput::Close => {
                if self.open_slot.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            PopoverInput::Closed => {
                if !root.is_visible() && self.open_slot.take().is_some() {
                    sender.output(PopoverOutput::Closed).unwrap();
                }
            }
            PopoverInput::SelectOrientation(selected) => {
                let Some(slot_id) = self.open_slot else {
                    return;
                };
                let Some(new_orientation) = orientation_change(self.forced_orientation, selected)
                else {
                    return;
                };
                self.forced_orientation = new_orientation;
                sender
                    .output(PopoverOutput::SetSlotOrientation(slot_id, new_orientation))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_orientation_label_formats_both_variants() {
        assert_eq!(
            default_orientation_label(TextOrientation::Horizontal),
            "Par défaut (horizontal)"
        );
        assert_eq!(
            default_orientation_label(TextOrientation::Vertical),
            "Par défaut (vertical)"
        );
    }

    #[test]
    fn orientation_change_skips_noops_and_reports_updates() {
        assert_eq!(orientation_change(None, None), None);
        assert_eq!(
            orientation_change(
                Some(TextOrientation::Horizontal),
                Some(TextOrientation::Horizontal),
            ),
            None
        );
        assert_eq!(
            orientation_change(
                Some(TextOrientation::Vertical),
                Some(TextOrientation::Vertical),
            ),
            None
        );

        assert_eq!(
            orientation_change(None, Some(TextOrientation::Vertical)),
            Some(Some(TextOrientation::Vertical))
        );
        assert_eq!(
            orientation_change(
                Some(TextOrientation::Vertical),
                Some(TextOrientation::Horizontal),
            ),
            Some(Some(TextOrientation::Horizontal))
        );
        assert_eq!(
            orientation_change(Some(TextOrientation::Horizontal), None),
            Some(None)
        );
    }
}
