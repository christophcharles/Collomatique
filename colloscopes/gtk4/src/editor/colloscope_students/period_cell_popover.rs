use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{BoxExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt};
use relm4::gtk;
use relm4::{Component, ComponentParts, ComponentSender};

use collomatique_state_colloscopes::{PeriodId, StudentId, SubjectId};

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub period_id: PeriodId,
    pub student_id: StudentId,
    pub subject_id: SubjectId,
    pub student_name: String,
    pub subtitle: String,
    pub period_short_label: String,
    pub assigned: bool,
    pub unavailable_reason: Option<String>,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub student_name: String,
    pub subtitle: String,
    pub period_short_label: String,
    pub assigned: bool,
    pub unavailable_reason: Option<String>,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PopoverOpenData),
    Sync(PopoverSyncData),
    Close,
    Closed,
    Toggled(bool),
}

#[derive(Debug)]
pub enum PopoverOutput {
    SetAssigned(PeriodId, StudentId, SubjectId, bool),
    Closed,
}

pub struct Popover {
    open_cell: Option<(PeriodId, StudentId, SubjectId)>,
    student_name: String,
    subtitle: String,
    period_short_label: String,
    assigned: bool,
    unavailable_reason: Option<String>,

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

                // Header: Prénom Nom + Matière · Période k (...)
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
                        set_label: &model.subtitle,
                        #[watch]
                        set_tooltip_text: Some(&model.subtitle),
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Available state: enrollment toggle row
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 12,
                    set_margin_top: 2,
                    set_margin_bottom: 2,
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_visible: model.unavailable_reason.is_none(),

                    gtk::Label {
                        set_use_markup: false,
                        set_hexpand: true,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_valign: gtk::Align::Center,
                        #[watch]
                        set_label: &format!("Inscrit en {}", model.period_short_label),
                    },

                    #[name(switch)]
                    gtk::Switch {
                        set_valign: gtk::Align::Center,
                        #[watch]
                        set_tooltip_text: Some(if model.assigned {
                            "Désinscrire l'élève pour cette période"
                        } else {
                            "Inscrire l'élève pour cette période"
                        }),
                    },
                },

                // Unavailable state: explanatory notice (no switch)
                gtk::Label {
                    add_css_class: "dimmed",
                    add_css_class: "caption",
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    set_wrap: true,
                    set_wrap_mode: pango::WrapMode::WordChar,
                    set_max_width_chars: 32,
                    set_margin_top: 2,
                    set_margin_bottom: 2,
                    #[watch]
                    set_visible: model.unavailable_reason.is_some(),
                    #[watch]
                    set_label: model.unavailable_reason.as_deref().unwrap_or(""),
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
            subtitle: String::new(),
            period_short_label: String::new(),
            assigned: false,
            unavailable_reason: None,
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
                self.open_cell = Some((data.period_id, data.student_id, data.subject_id));
                self.student_name = data.student_name;
                self.subtitle = data.subtitle;
                self.period_short_label = data.period_short_label;
                self.assigned = data.assigned;
                self.unavailable_reason = data.unavailable_reason;
                self.switch_dirty = true;
                self.pending_popup = Some(data.pointing_to);
            }
            PopoverInput::Sync(data) => {
                if self.open_cell.is_none() {
                    return;
                }
                self.student_name = data.student_name;
                self.subtitle = data.subtitle;
                self.period_short_label = data.period_short_label;
                let prev_active = self.unavailable_reason.is_none() && self.assigned;
                self.assigned = data.assigned;
                self.unavailable_reason = data.unavailable_reason;
                let next_active = self.unavailable_reason.is_none() && self.assigned;
                if prev_active != next_active {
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
            PopoverInput::Toggled(assigned) => {
                let Some((period_id, student_id, subject_id)) = self.open_cell else {
                    return;
                };
                if self.unavailable_reason.is_some() || self.assigned == assigned {
                    return;
                }
                self.assigned = assigned;
                sender
                    .output(PopoverOutput::SetAssigned(
                        period_id, student_id, subject_id, assigned,
                    ))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        let target_active = self.unavailable_reason.is_none() && self.assigned;
        if self.switch_dirty || widgets.switch.is_active() != target_active {
            self.suppress_switch.set(true);
            widgets.switch.set_active(target_active);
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
