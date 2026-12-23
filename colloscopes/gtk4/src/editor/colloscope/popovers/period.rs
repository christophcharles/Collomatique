use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, GridExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt};
use relm4::gtk;
use relm4::{Component, ComponentParts, ComponentSender};

use collomatique_state_colloscopes::PeriodId;

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub period_id: PeriodId,
    pub title: String,
    pub date_range: Option<String>,
    pub duration_summary: String,
    pub first_week_text: Option<String>,
    pub can_cut: bool,
    pub can_merge: bool,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub title: String,
    pub date_range: Option<String>,
    pub duration_summary: String,
    pub first_week_text: Option<String>,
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
    EditFirstWeekClicked,
    DeleteFirstWeekClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum PopoverOutput {
    EditDuration(PeriodId),
    Cut(PeriodId),
    MergeWithPrevious(PeriodId),
    EditFirstWeek,
    DeleteFirstWeek,
    Delete(PeriodId),
    Closed,
}

pub struct Popover {
    open_period: Option<PeriodId>,
    title: String,
    date_range: Option<String>,
    duration_summary: String,
    first_week_text: Option<String>,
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
            set_width_request: 270,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 8,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 10,
                set_margin_end: 10,

                // Header (period info on the left + 3-icon triangle on the right:
                // [cut] [edit] on top row, [merge] underneath [edit])
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 6,
                    set_margin_start: 4,
                    set_margin_end: 4,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 2,
                        set_hexpand: true,
                        set_valign: gtk::Align::Start,

                        gtk::Label {
                            add_css_class: "heading",
                            set_use_markup: false,
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_ellipsize: pango::EllipsizeMode::End,
                            set_max_width_chars: 20,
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
                            set_max_width_chars: 24,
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
                            set_max_width_chars: 24,
                            #[watch]
                            set_label: &model.duration_summary,
                            #[watch]
                            set_tooltip_text: Some(&model.duration_summary),
                        },
                    },

                    gtk::Grid {
                        set_row_spacing: 2,
                        set_column_spacing: 2,
                        set_valign: gtk::Align::Start,

                        attach[0, 0, 1, 1] = &gtk::Button {
                            set_icon_name: "edit-cut-symbolic",
                            add_css_class: "flat",
                            add_css_class: "circular",
                            #[watch]
                            set_sensitive: model.can_cut,
                            #[watch]
                            set_tooltip_text: Some(if model.can_cut {
                                "Découper cette période en deux périodes"
                            } else {
                                "La période doit contenir au moins 2 semaines pour être découpée"
                            }),
                            connect_clicked => PopoverInput::CutClicked,
                        },

                        attach[1, 0, 1, 1] = &gtk::Button {
                            set_icon_name: "document-edit-symbolic",
                            add_css_class: "flat",
                            add_css_class: "circular",
                            set_tooltip_text: Some("Modifier le nombre de semaines de la période"),
                            connect_clicked => PopoverInput::EditDurationClicked,
                        },

                        attach[1, 1, 1, 1] = &gtk::Button {
                            set_icon_name: "go-previous-symbolic",
                            add_css_class: "flat",
                            add_css_class: "circular",
                            #[watch]
                            set_sensitive: model.can_merge,
                            #[watch]
                            set_tooltip_text: Some(if model.can_merge {
                                "Fusionner avec la période précédente"
                            } else {
                                "Première période : aucune période précédente"
                            }),
                            connect_clicked => PopoverInput::MergeWithPreviousClicked,
                        },
                    },
                },

                // Global planning start date card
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
                            set_valign: gtk::Align::Center,

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 6,

                                gtk::Image {
                                    set_icon_name: Some("x-office-calendar-symbolic"),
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
                                    set_label: "Début du planning",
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
                                set_label: model.first_week_text.as_deref().unwrap_or("Non défini"),
                                #[watch]
                                set_tooltip_text: Some(
                                    model.first_week_text.as_deref().unwrap_or("Non défini"),
                                ),
                            },
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 2,
                            set_valign: gtk::Align::Center,

                            gtk::Button {
                                set_icon_name: "document-edit-symbolic",
                                add_css_class: "flat",
                                add_css_class: "circular",
                                set_tooltip_text: Some("Modifier la première semaine du planning"),
                                connect_clicked => PopoverInput::EditFirstWeekClicked,
                            },

                            gtk::Button {
                                set_icon_name: "edit-delete-symbolic",
                                add_css_class: "flat",
                                add_css_class: "circular",
                                #[watch]
                                set_sensitive: model.first_week_text.is_some(),
                                #[watch]
                                set_tooltip_text: Some(if model.first_week_text.is_some() {
                                    "Effacer la date de début du planning"
                                } else {
                                    "Aucune date de début n'est définie"
                                }),
                                connect_clicked => PopoverInput::DeleteFirstWeekClicked,
                            },
                        },
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Destructive action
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
            first_week_text: None,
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
                self.first_week_text = data.first_week_text;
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
                self.first_week_text = data.first_week_text;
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
            PopoverInput::EditFirstWeekClicked => {
                self.trigger_action(root, &sender, |_| PopoverOutput::EditFirstWeek);
            }
            PopoverInput::DeleteFirstWeekClicked => {
                if self.open_period.is_none() || self.first_week_text.is_none() {
                    return;
                }
                sender.output(PopoverOutput::DeleteFirstWeek).unwrap();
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
