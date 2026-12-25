//! Anchored popover for per-period actions on incompatibility exceptions.

use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt};
use relm4::gtk;
use relm4::{Component, ComponentParts, ComponentSender};

use collomatique_state_colloscopes::PeriodId;

#[derive(Debug, Clone)]
pub(crate) struct PeriodPopoverOpenData {
    pub period_id: PeriodId,
    pub title: String,
    pub subtitle: String,
    pub summary: String,
    pub can_duplicate: bool,
    pub duplicate_tooltip: String,
    pub has_overrides: bool,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub(crate) struct PeriodPopoverSyncData {
    pub title: String,
    pub subtitle: String,
    pub summary: String,
    pub can_duplicate: bool,
    pub duplicate_tooltip: String,
    pub has_overrides: bool,
}

#[derive(Debug)]
pub(crate) enum PeriodPopoverInput {
    Open(PeriodPopoverOpenData),
    Sync(PeriodPopoverSyncData),
    Close,
    Closed,
    DuplicateClicked,
    ClearPeriodClicked,
}

#[derive(Debug)]
pub(crate) enum PeriodPopoverOutput {
    Duplicate(PeriodId),
    ClearPeriod(PeriodId),
    Closed,
}

pub(crate) struct Popover {
    open_period: Option<PeriodId>,
    title: String,
    subtitle: String,
    summary: String,
    can_duplicate: bool,
    duplicate_tooltip: String,
    has_overrides: bool,
    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    suppress_closed: Rc<Cell<bool>>,
}

impl Popover {
    fn trigger_action(
        &mut self,
        root: &gtk::Popover,
        sender: &ComponentSender<Self>,
        build_output: impl FnOnce(PeriodId) -> PeriodPopoverOutput,
    ) {
        let Some(period_id) = self.open_period.take() else {
            return;
        };
        self.suppress_closed.set(true);
        root.popdown();
        self.suppress_closed.set(false);
        sender.output(PeriodPopoverOutput::Closed).unwrap();
        sender.output(build_output(period_id)).unwrap();
    }
}

#[relm4::component(pub(crate))]
impl Component for Popover {
    type Init = ();
    type Input = PeriodPopoverInput;
    type Output = PeriodPopoverOutput;
    type CommandOutput = ();

    view! {
        #[root]
        root_popover = gtk::Popover {
            set_autohide: false,
            set_has_arrow: true,
            set_width_request: 290,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 8,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 10,
                set_margin_end: 10,

                // Header: Période N + week range + summary
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,
                    set_margin_start: 4,
                    set_margin_end: 4,

                    gtk::Label {
                        add_css_class: "heading",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        set_max_width_chars: 28,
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
                        set_max_width_chars: 34,
                        #[watch]
                        set_visible: !model.subtitle.is_empty(),
                        #[watch]
                        set_label: &model.subtitle,
                        #[watch]
                        set_tooltip_text: Some(&model.subtitle),
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_wrap: true,
                        set_wrap_mode: pango::WrapMode::WordChar,
                        set_max_width_chars: 34,
                        #[watch]
                        set_label: &model.summary,
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                gtk::Button {
                    add_css_class: "flat",
                    set_hexpand: true,
                    #[watch]
                    set_sensitive: model.can_duplicate,
                    #[watch]
                    set_tooltip_text: Some(&model.duplicate_tooltip),
                    connect_clicked => PeriodPopoverInput::DuplicateClicked,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 8,

                        gtk::Image {
                            set_icon_name: Some("edit-copy-symbolic"),
                        },

                        gtk::Label {
                            set_use_markup: false,
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_label: "Dupliquer cette période…",
                        },
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                gtk::Button {
                    add_css_class: "flat",
                    set_hexpand: true,
                    #[watch]
                    set_sensitive: model.has_overrides,
                    #[watch]
                    set_tooltip_text: Some(if model.has_overrides {
                        "Effacer toutes les exceptions définies sur cette période"
                    } else {
                        "Aucune exception sur cette période"
                    }),
                    connect_clicked => PeriodPopoverInput::ClearPeriodClicked,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 8,

                        gtk::Image {
                            set_icon_name: Some("edit-clear-symbolic"),
                        },

                        gtk::Label {
                            set_use_markup: false,
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_label: "Effacer les exceptions de cette période",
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
        let suppress_closed = Rc::new(Cell::new(false));
        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&suppress_closed);
            root.connect_closed(move |_| {
                if !suppress.get() {
                    input_sender.emit(PeriodPopoverInput::Closed);
                }
            });
        }

        let key_ctrl = gtk::EventControllerKey::new();
        {
            let popover_weak = root.downgrade();
            key_ctrl.connect_key_pressed(move |_, key, _keycode, _mods| {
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
        root.add_controller(key_ctrl);

        let model = Popover {
            open_period: None,
            title: String::new(),
            subtitle: String::new(),
            summary: String::new(),
            can_duplicate: false,
            duplicate_tooltip: String::new(),
            has_overrides: false,
            pending_popup: None,
            pending_popdown: false,
            suppress_closed,
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.pending_popup = None;
        self.pending_popdown = false;

        match msg {
            PeriodPopoverInput::Open(data) => {
                self.open_period = Some(data.period_id);
                self.title = data.title;
                self.subtitle = data.subtitle;
                self.summary = data.summary;
                self.can_duplicate = data.can_duplicate;
                self.duplicate_tooltip = data.duplicate_tooltip;
                self.has_overrides = data.has_overrides;
                self.pending_popup = Some(data.pointing_to);
            }
            PeriodPopoverInput::Sync(data) => {
                if self.open_period.is_none() {
                    return;
                }
                self.title = data.title;
                self.subtitle = data.subtitle;
                self.summary = data.summary;
                self.can_duplicate = data.can_duplicate;
                self.duplicate_tooltip = data.duplicate_tooltip;
                self.has_overrides = data.has_overrides;
            }
            PeriodPopoverInput::Close => {
                if self.open_period.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            PeriodPopoverInput::Closed => {
                if !root.is_visible() && self.open_period.take().is_some() {
                    sender.output(PeriodPopoverOutput::Closed).unwrap();
                }
            }
            PeriodPopoverInput::DuplicateClicked => {
                if !self.can_duplicate {
                    return;
                }
                self.trigger_action(root, &sender, PeriodPopoverOutput::Duplicate);
            }
            PeriodPopoverInput::ClearPeriodClicked => {
                if !self.has_overrides {
                    return;
                }
                self.trigger_action(root, &sender, PeriodPopoverOutput::ClearPeriod);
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
