use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{BoxExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt};
use relm4::gtk;
use relm4::{Component, ComponentParts, ComponentSender};

use collomatique_state_colloscopes::{PeriodId, StudentId};

#[derive(Debug, Clone)]
pub struct PresencePopoverOpenData {
    pub student_id: StudentId,
    pub period_id: PeriodId,
    pub student_name: String,
    pub period_label: String,
    pub present: bool,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PresencePopoverSyncData {
    pub student_name: String,
    pub period_label: String,
    pub present: bool,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PresencePopoverOpenData),
    Sync(PresencePopoverSyncData),
    Close,
    Closed,
    Toggled(bool),
}

#[derive(Debug)]
pub enum PopoverOutput {
    SetPresent(StudentId, PeriodId, bool),
    Closed,
}

pub struct Popover {
    open_cell: Option<(StudentId, PeriodId)>,
    student_name: String,
    period_label: String,
    present: bool,

    switch_dirty: bool,
    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    suppress_closed: Rc<Cell<bool>>,
    suppress_switch: Rc<Cell<bool>>,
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
                set_spacing: 8,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 12,
                set_margin_end: 12,

                // Header: Prénom Nom + Période k · dates/semaines
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

                    gtk::Label {
                        add_css_class: "heading",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        set_max_width_chars: 28,
                        #[watch]
                        set_label: &model.student_name,
                        #[watch]
                        set_tooltip_text: Some(&model.student_name),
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
                        set_label: &model.period_label,
                        #[watch]
                        set_tooltip_text: Some(&model.period_label),
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Presence toggle row
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 12,
                    set_margin_top: 2,
                    set_margin_bottom: 2,
                    set_valign: gtk::Align::Center,

                    gtk::Label {
                        set_use_markup: false,
                        set_hexpand: true,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_valign: gtk::Align::Center,
                        set_label: "Présent sur cette période",
                    },

                    #[name(switch)]
                    gtk::Switch {
                        set_valign: gtk::Align::Center,
                        #[watch]
                        set_tooltip_text: Some(if model.present {
                            "Exclure l'élève de cette période"
                        } else {
                            "Marquer l'élève présent sur cette période"
                        }),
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
        let suppress_closed = Rc::new(Cell::new(false));
        let suppress_switch = Rc::new(Cell::new(false));

        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&suppress_closed);
            root.connect_closed(move |_| {
                if !suppress.get() {
                    input_sender.emit(PopoverInput::Closed);
                }
            });
        }

        let key_controller = gtk::EventControllerKey::new();
        {
            let popover_weak = root.downgrade();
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
        root.add_controller(key_controller);

        let model = Self {
            open_cell: None,
            student_name: String::new(),
            period_label: String::new(),
            present: false,
            switch_dirty: false,
            pending_popup: None,
            pending_popdown: false,
            suppress_closed,
            suppress_switch: Rc::clone(&suppress_switch),
        };

        let widgets = view_output!();

        {
            let input_sender = sender.input_sender().clone();
            widgets.switch.connect_state_set(move |_sw, state| {
                if !suppress_switch.get() {
                    input_sender.emit(PopoverInput::Toggled(state));
                }
                gtk::glib::Propagation::Proceed
            });
        }

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.switch_dirty = false;
        self.pending_popup = None;
        self.pending_popdown = false;

        match msg {
            PopoverInput::Open(data) => {
                self.open_cell = Some((data.student_id, data.period_id));
                self.student_name = data.student_name;
                self.period_label = data.period_label;
                self.present = data.present;
                self.switch_dirty = true;
                self.pending_popup = Some(data.pointing_to);
            }
            PopoverInput::Sync(data) => {
                if self.open_cell.is_none() {
                    return;
                }
                self.student_name = data.student_name;
                self.period_label = data.period_label;
                if self.present != data.present {
                    self.present = data.present;
                    self.switch_dirty = true;
                }
            }
            PopoverInput::Close => {
                if self.open_cell.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            PopoverInput::Closed => {
                if !root.is_visible() && self.open_cell.take().is_some() {
                    sender.output(PopoverOutput::Closed).unwrap();
                }
            }
            PopoverInput::Toggled(present) => {
                let Some((student_id, period_id)) = self.open_cell else {
                    return;
                };
                if self.present == present {
                    return;
                }
                self.present = present;
                sender
                    .output(PopoverOutput::SetPresent(student_id, period_id, present))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.switch_dirty || widgets.switch.is_active() != self.present {
            self.suppress_switch.set(true);
            widgets.switch.set_active(self.present);
            self.suppress_switch.set(false);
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
