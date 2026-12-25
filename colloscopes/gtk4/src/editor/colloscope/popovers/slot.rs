use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{
    BoxExt, ButtonExt, CheckButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt,
};
use relm4::gtk;
use relm4::{Component, ComponentParts, ComponentSender};

use collomatique_state_colloscopes::{SlotId, TeacherId, TextOrientation};

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub slot_id: SlotId,
    pub title: String,
    pub time_subtitle: String,
    pub details: Option<String>,
    pub teacher_id: TeacherId,
    pub teacher_name: String,
    pub teacher_slots_summary: String,
    pub teacher_subjects_summary: String,
    pub default_orientation: TextOrientation,
    pub forced_orientation: Option<TextOrientation>,
    pub can_move_up: bool,
    pub can_move_down: bool,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub title: String,
    pub time_subtitle: String,
    pub details: Option<String>,
    pub teacher_id: TeacherId,
    pub teacher_name: String,
    pub teacher_slots_summary: String,
    pub teacher_subjects_summary: String,
    pub default_orientation: TextOrientation,
    pub forced_orientation: Option<TextOrientation>,
    pub can_move_up: bool,
    pub can_move_down: bool,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PopoverOpenData),
    Sync(PopoverSyncData),
    Close,
    Closed,
    SelectOrientation(Option<TextOrientation>),
    EditClicked,
    EditTeacherClicked,
    MoveUpClicked,
    MoveDownClicked,
    ConfigureSlotsClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum PopoverOutput {
    SetSlotOrientation(SlotId, Option<TextOrientation>),
    Edit(SlotId),
    EditTeacher(TeacherId),
    MoveUp(SlotId),
    MoveDown(SlotId),
    ConfigureSlots,
    Delete(SlotId),
    Closed,
}

pub struct Popover {
    open_slot: Option<SlotId>,
    teacher_id: Option<TeacherId>,
    title: String,
    time_subtitle: String,
    details: Option<String>,
    teacher_name: String,
    teacher_slots_summary: String,
    teacher_subjects_summary: String,
    default_orientation: TextOrientation,
    forced_orientation: Option<TextOrientation>,
    can_move_up: bool,
    can_move_down: bool,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    suppress_closed: Rc<Cell<bool>>,
}

impl Popover {
    fn trigger_action(
        &mut self,
        root: &gtk::Popover,
        sender: &ComponentSender<Self>,
        build_output: impl FnOnce(SlotId) -> PopoverOutput,
    ) {
        let Some(slot_id) = self.open_slot.take() else {
            return;
        };
        self.teacher_id = None;
        self.suppress_closed.set(true);
        root.popdown();
        self.suppress_closed.set(false);
        sender.output(PopoverOutput::Closed).unwrap();
        sender.output(build_output(slot_id)).unwrap();
    }

    fn trigger_teacher_action(
        &mut self,
        root: &gtk::Popover,
        sender: &ComponentSender<Self>,
        build_output: impl FnOnce(TeacherId) -> PopoverOutput,
    ) {
        let (Some(_), Some(teacher_id)) = (self.open_slot, self.teacher_id) else {
            return;
        };
        self.open_slot = None;
        self.teacher_id = None;
        self.suppress_closed.set(true);
        root.popdown();
        self.suppress_closed.set(false);
        sender.output(PopoverOutput::Closed).unwrap();
        sender.output(build_output(teacher_id)).unwrap();
    }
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

                // Header (subject title + edit icon button, then time subtitle & optional details)
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 6,

                        gtk::Label {
                            add_css_class: "heading",
                            set_use_markup: false,
                            set_hexpand: true,
                            set_halign: gtk::Align::Start,
                            set_valign: gtk::Align::Center,
                            set_xalign: 0.0,
                            set_ellipsize: pango::EllipsizeMode::End,
                            set_max_width_chars: 24,
                            #[watch]
                            set_label: &model.title,
                            #[watch]
                            set_tooltip_text: Some(&model.title),
                        },

                        gtk::Button {
                            set_icon_name: "document-edit-symbolic",
                            add_css_class: "flat",
                            add_css_class: "circular",
                            set_valign: gtk::Align::Center,
                            set_tooltip_text: Some("Modifier les paramètres du créneau"),
                            connect_clicked => PopoverInput::EditClicked,
                        },
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        #[watch]
                        set_label: &model.time_subtitle,
                        #[watch]
                        set_tooltip_text: Some(&model.time_subtitle),
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_wrap: true,
                        set_wrap_mode: pango::WrapMode::WordChar,
                        set_max_width_chars: 36,
                        #[watch]
                        set_visible: model.details.is_some(),
                        #[watch]
                        set_label: model.details.as_deref().unwrap_or(""),
                        #[watch]
                        set_tooltip_text: model.details.as_deref(),
                    },
                },

                // Teacher card
                gtk::Box {
                    add_css_class: "card",

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 8,
                        set_hexpand: true,
                        set_margin_top: 8,
                        set_margin_bottom: 8,
                        set_margin_start: 10,
                        set_margin_end: 8,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,
                            set_hexpand: true,

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 6,

                                gtk::Image {
                                    set_icon_name: Some("avatar-default-symbolic"),
                                    set_pixel_size: 16,
                                    add_css_class: "dimmed",
                                    set_valign: gtk::Align::Center,
                                },

                                gtk::Label {
                                    add_css_class: "caption-heading",
                                    set_use_markup: false,
                                    set_hexpand: true,
                                    set_halign: gtk::Align::Start,
                                    set_valign: gtk::Align::Center,
                                    set_xalign: 0.0,
                                    set_ellipsize: pango::EllipsizeMode::End,
                                    set_max_width_chars: 22,
                                    #[watch]
                                    set_label: &model.teacher_name,
                                    #[watch]
                                    set_tooltip_text: Some(&model.teacher_name),
                                },
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                add_css_class: "caption",
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_ellipsize: pango::EllipsizeMode::End,
                                set_max_width_chars: 30,
                                #[watch]
                                set_label: &model.teacher_slots_summary,
                                #[watch]
                                set_tooltip_text: Some(&model.teacher_slots_summary),
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                add_css_class: "caption",
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_wrap: true,
                                set_wrap_mode: pango::WrapMode::WordChar,
                                set_max_width_chars: 30,
                                #[watch]
                                set_label: &model.teacher_subjects_summary,
                            },
                        },

                        gtk::Button {
                            set_icon_name: "document-edit-symbolic",
                            add_css_class: "flat",
                            add_css_class: "circular",
                            set_valign: gtk::Align::Center,
                            set_tooltip_text: Some("Modifier les informations du colleur"),
                            connect_clicked => PopoverInput::EditTeacherClicked,
                        },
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

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Actions
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.can_move_up,
                        #[watch]
                        set_tooltip_text: Some(if model.can_move_up {
                            "Monter le créneau"
                        } else {
                            "Premier créneau de la matière"
                        }),
                        connect_clicked => PopoverInput::MoveUpClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("go-up-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Monter",
                            },
                        },
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.can_move_down,
                        #[watch]
                        set_tooltip_text: Some(if model.can_move_down {
                            "Descendre le créneau"
                        } else {
                            "Dernier créneau de la matière"
                        }),
                        connect_clicked => PopoverInput::MoveDownClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("go-down-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Descendre",
                            },
                        },
                    },

                    gtk::Separator {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_margin_top: 4,
                        set_margin_bottom: 4,
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        set_tooltip_text: Some("Ouvrir le panneau Créneaux de colle"),
                        connect_clicked => PopoverInput::ConfigureSlotsClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("go-next-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Configurer les créneaux",
                            },
                        },
                    },

                    gtk::Separator {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_margin_top: 4,
                        set_margin_bottom: 4,
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        add_css_class: "error",
                        set_hexpand: true,
                        set_tooltip_text: Some("Supprimer ce créneau de colle"),
                        connect_clicked => PopoverInput::DeleteClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("user-trash-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Supprimer le créneau",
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
        let model = Self {
            open_slot: None,
            teacher_id: None,
            title: String::new(),
            time_subtitle: String::new(),
            details: None,
            teacher_name: String::new(),
            teacher_slots_summary: String::new(),
            teacher_subjects_summary: String::new(),
            default_orientation: TextOrientation::Horizontal,
            forced_orientation: None,
            can_move_up: false,
            can_move_down: false,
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
                self.teacher_id = Some(data.teacher_id);
                self.title = data.title;
                self.time_subtitle = data.time_subtitle;
                self.details = data.details;
                self.teacher_name = data.teacher_name;
                self.teacher_slots_summary = data.teacher_slots_summary;
                self.teacher_subjects_summary = data.teacher_subjects_summary;
                self.default_orientation = data.default_orientation;
                self.forced_orientation = data.forced_orientation;
                self.can_move_up = data.can_move_up;
                self.can_move_down = data.can_move_down;
                self.pending_popup = Some(data.pointing_to);
            }
            PopoverInput::Sync(data) => {
                if self.open_slot.is_none() {
                    return;
                }
                self.teacher_id = Some(data.teacher_id);
                self.title = data.title;
                self.time_subtitle = data.time_subtitle;
                self.details = data.details;
                self.teacher_name = data.teacher_name;
                self.teacher_slots_summary = data.teacher_slots_summary;
                self.teacher_subjects_summary = data.teacher_subjects_summary;
                self.default_orientation = data.default_orientation;
                self.forced_orientation = data.forced_orientation;
                self.can_move_up = data.can_move_up;
                self.can_move_down = data.can_move_down;
            }
            PopoverInput::Close => {
                if self.open_slot.take().is_some() {
                    self.teacher_id = None;
                    self.pending_popdown = true;
                }
            }
            PopoverInput::Closed => {
                if !root.is_visible() && self.open_slot.take().is_some() {
                    self.teacher_id = None;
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
            PopoverInput::EditClicked => {
                self.trigger_action(root, &sender, PopoverOutput::Edit);
            }
            PopoverInput::EditTeacherClicked => {
                self.trigger_teacher_action(root, &sender, PopoverOutput::EditTeacher);
            }
            PopoverInput::MoveUpClicked => {
                if !self.can_move_up {
                    return;
                }
                self.trigger_action(root, &sender, PopoverOutput::MoveUp);
            }
            PopoverInput::MoveDownClicked => {
                if !self.can_move_down {
                    return;
                }
                self.trigger_action(root, &sender, PopoverOutput::MoveDown);
            }
            PopoverInput::ConfigureSlotsClicked => {
                self.trigger_action(root, &sender, |_| PopoverOutput::ConfigureSlots);
            }
            PopoverInput::DeleteClicked => {
                self.trigger_action(root, &sender, PopoverOutput::Delete);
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
