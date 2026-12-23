use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt};
use relm4::gtk;
use relm4::{Component, ComponentParts, ComponentSender};

use collomatique_state_colloscopes::PeriodId;

#[derive(Debug, Clone)]
pub struct PeriodPopoverOpenData {
    pub period_id: PeriodId,
    pub title: String,
    pub subtitle: String,
    pub summary: String,
    pub has_previous_period: bool,
    pub copy_previous_tooltip: String,
    pub associated_subject_count: usize,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PeriodPopoverSyncData {
    pub title: String,
    pub subtitle: String,
    pub summary: String,
    pub has_previous_period: bool,
    pub copy_previous_tooltip: String,
    pub associated_subject_count: usize,
}

#[derive(Debug)]
pub enum PeriodPopoverInput {
    Open(PeriodPopoverOpenData),
    Sync(PeriodPopoverSyncData),
    Close,
    Closed,
    CopyPreviousClicked,
    ClearClicked,
}

#[derive(Debug)]
pub enum PeriodPopoverOutput {
    CopyPrevious(PeriodId),
    Clear(PeriodId),
    Closed,
}

pub struct Popover {
    open_period: Option<PeriodId>,
    title: String,
    subtitle: String,
    summary: String,
    has_previous_period: bool,
    copy_previous_tooltip: String,
    associated_subject_count: usize,
    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    suppress_closed: Rc<Cell<bool>>,
}

#[relm4::component(pub)]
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
            set_width_request: 270,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 8,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 10,
                set_margin_end: 10,

                // Header (period title, dates/weeks subtitle, association summary)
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
                        set_max_width_chars: 26,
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

                // Actions
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.has_previous_period,
                        #[watch]
                        set_tooltip_text: Some(&model.copy_previous_tooltip),
                        connect_clicked => PeriodPopoverInput::CopyPreviousClicked,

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
                                set_label: "Copier la période précédente",
                            },
                        },
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.associated_subject_count > 0,
                        #[watch]
                        set_tooltip_text: Some(if model.associated_subject_count > 0 {
                            "Effacer toutes les associations de cette période"
                        } else {
                            "Aucune association à effacer sur cette période"
                        }),
                        connect_clicked => PeriodPopoverInput::ClearClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("edit-delete-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Effacer les associations",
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

        // Escape dismisses the popover (since autohide is false)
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
            has_previous_period: false,
            copy_previous_tooltip: String::new(),
            associated_subject_count: 0,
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
                self.has_previous_period = data.has_previous_period;
                self.copy_previous_tooltip = data.copy_previous_tooltip;
                self.associated_subject_count = data.associated_subject_count;
                self.pending_popup = Some(data.pointing_to);
            }
            PeriodPopoverInput::Sync(data) => {
                if self.open_period.is_none() {
                    return;
                }
                self.title = data.title;
                self.subtitle = data.subtitle;
                self.summary = data.summary;
                self.has_previous_period = data.has_previous_period;
                self.copy_previous_tooltip = data.copy_previous_tooltip;
                self.associated_subject_count = data.associated_subject_count;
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
            PeriodPopoverInput::CopyPreviousClicked => {
                let Some(period_id) = self.open_period.take() else {
                    return;
                };
                self.pending_popdown = true;
                sender
                    .output(PeriodPopoverOutput::CopyPrevious(period_id))
                    .unwrap();
                sender.output(PeriodPopoverOutput::Closed).unwrap();
            }
            PeriodPopoverInput::ClearClicked => {
                let Some(period_id) = self.open_period.take() else {
                    return;
                };
                self.pending_popdown = true;
                sender
                    .output(PeriodPopoverOutput::Clear(period_id))
                    .unwrap();
                sender.output(PeriodPopoverOutput::Closed).unwrap();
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
