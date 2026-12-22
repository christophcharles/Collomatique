use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt};
use relm4::gtk;
use relm4::{Component, ComponentParts, ComponentSender};

use collomatique_state_colloscopes::PeriodId;

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub period_id: PeriodId,
    pub title: String,
    pub date_range: Option<String>,
    pub duration_summary: String,
    pub can_cut: bool,
    pub can_merge: bool,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub title: String,
    pub date_range: Option<String>,
    pub duration_summary: String,
    pub can_cut: bool,
    pub can_merge: bool,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PopoverOpenData),
    Sync(PopoverSyncData),
    Close,
    Closed,
    EditDurationClicked,
    CutClicked,
    MergeWithPreviousClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum PopoverOutput {
    EditDuration(PeriodId),
    Cut(PeriodId),
    MergeWithPrevious(PeriodId),
    Delete(PeriodId),
    Closed,
}

pub struct Popover {
    open_period: Option<PeriodId>,
    title: String,
    date_range: Option<String>,
    duration_summary: String,
    can_cut: bool,
    can_merge: bool,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    suppress_closed: Rc<Cell<bool>>,
}

impl Popover {
    fn trigger_action(
        &mut self,
        root: &gtk::Popover,
        sender: &ComponentSender<Self>,
        build_output: impl FnOnce(PeriodId) -> PopoverOutput,
    ) {
        let Some(period_id) = self.open_period.take() else {
            return;
        };
        self.suppress_closed.set(true);
        root.popdown();
        self.suppress_closed.set(false);
        sender.output(PopoverOutput::Closed).unwrap();
        sender.output(build_output(period_id)).unwrap();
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
                set_spacing: 8,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 10,
                set_margin_end: 10,

                // Header (period title + optional date range + duration summary)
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
                        set_visible: model.date_range.is_some(),
                        #[watch]
                        set_label: model.date_range.as_deref().unwrap_or(""),
                        #[watch]
                        set_tooltip_text: model.date_range.as_deref(),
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
                        set_label: &model.duration_summary,
                        #[watch]
                        set_tooltip_text: Some(&model.duration_summary),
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
                        set_tooltip_text: Some("Modifier le nombre de semaines de la période"),
                        connect_clicked => PopoverInput::EditDurationClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("document-edit-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Modifier la durée…",
                            },
                        },
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.can_cut,
                        #[watch]
                        set_tooltip_text: Some(if model.can_cut {
                            "Découper cette période en deux périodes"
                        } else {
                            "La période doit contenir au moins 2 semaines pour être découpée"
                        }),
                        connect_clicked => PopoverInput::CutClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("edit-cut-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Découper la période…",
                            },
                        },
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.can_merge,
                        #[watch]
                        set_tooltip_text: Some(if model.can_merge {
                            "Fusionner avec la période précédente"
                        } else {
                            "Première période : aucune période précédente"
                        }),
                        connect_clicked => PopoverInput::MergeWithPreviousClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("go-previous-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Fusionner avec la précédente",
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
                        set_tooltip_text: Some("Supprimer cette période et toutes ses semaines"),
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
                                set_label: "Supprimer la période",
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
            open_period: None,
            title: String::new(),
            date_range: None,
            duration_summary: String::new(),
            can_cut: false,
            can_merge: false,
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
            PopoverInput::Open(data) => {
                self.open_period = Some(data.period_id);
                self.title = data.title;
                self.date_range = data.date_range;
                self.duration_summary = data.duration_summary;
                self.can_cut = data.can_cut;
                self.can_merge = data.can_merge;
                self.pending_popup = Some(data.pointing_to);
            }
            PopoverInput::Sync(data) => {
                if self.open_period.is_none() {
                    return;
                }
                self.title = data.title;
                self.date_range = data.date_range;
                self.duration_summary = data.duration_summary;
                self.can_cut = data.can_cut;
                self.can_merge = data.can_merge;
            }
            PopoverInput::Close => {
                if self.open_period.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            PopoverInput::Closed => {
                if !root.is_visible() && self.open_period.take().is_some() {
                    sender.output(PopoverOutput::Closed).unwrap();
                }
            }
            PopoverInput::EditDurationClicked => {
                self.trigger_action(root, &sender, PopoverOutput::EditDuration);
            }
            PopoverInput::CutClicked => {
                if !self.can_cut {
                    return;
                }
                self.trigger_action(root, &sender, PopoverOutput::Cut);
            }
            PopoverInput::MergeWithPreviousClicked => {
                if !self.can_merge {
                    return;
                }
                self.trigger_action(root, &sender, PopoverOutput::MergeWithPrevious);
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
