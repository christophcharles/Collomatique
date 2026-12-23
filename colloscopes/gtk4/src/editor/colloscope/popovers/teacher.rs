use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt};
use relm4::gtk;
use relm4::{Component, ComponentParts, ComponentSender};

use collomatique_state_colloscopes::TeacherId;

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub teacher_id: TeacherId,
    pub name: String,
    pub slots_summary: String,
    pub subjects_summary: String,
    pub email: Option<String>,
    pub tel: Option<String>,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub teacher_id: TeacherId,
    pub name: String,
    pub slots_summary: String,
    pub subjects_summary: String,
    pub email: Option<String>,
    pub tel: Option<String>,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PopoverOpenData),
    Sync(PopoverSyncData),
    Close,
    Closed,
    EditClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum PopoverOutput {
    Edit(TeacherId),
    Delete(TeacherId),
    Closed,
}

pub struct Popover {
    open_teacher: Option<TeacherId>,
    name: String,
    slots_summary: String,
    subjects_summary: String,
    email: Option<String>,
    tel: Option<String>,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    suppress_closed: Rc<Cell<bool>>,
}

impl Popover {
    fn trigger_action(
        &mut self,
        root: &gtk::Popover,
        sender: &ComponentSender<Self>,
        build_output: impl FnOnce(TeacherId) -> PopoverOutput,
    ) {
        let Some(teacher_id) = self.open_teacher.take() else {
            return;
        };
        self.suppress_closed.set(true);
        root.popdown();
        self.suppress_closed.set(false);
        sender.output(PopoverOutput::Closed).unwrap();
        sender.output(build_output(teacher_id)).unwrap();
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

                // Header (teacher name + slots summary)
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
                        set_label: &model.name,
                        #[watch]
                        set_tooltip_text: Some(&model.name),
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
                        set_label: &model.slots_summary,
                        #[watch]
                        set_tooltip_text: Some(&model.slots_summary),
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Compact info (subjects, optional email, optional phone)
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,
                    set_margin_start: 4,
                    set_margin_end: 4,

                    gtk::Label {
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_wrap: true,
                        set_wrap_mode: pango::WrapMode::WordChar,
                        set_max_width_chars: 34,
                        #[watch]
                        set_label: &model.subjects_summary,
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
                        set_visible: model.email.is_some(),
                        #[watch]
                        set_label: model.email.as_deref().unwrap_or(""),
                        #[watch]
                        set_tooltip_text: model.email.as_deref(),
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
                        set_visible: model.tel.is_some(),
                        #[watch]
                        set_label: model.tel.as_deref().unwrap_or(""),
                        #[watch]
                        set_tooltip_text: model.tel.as_deref(),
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
                        set_tooltip_text: Some("Modifier les informations du colleur"),
                        connect_clicked => PopoverInput::EditClicked,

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
                                set_label: "Modifier…",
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
                        set_tooltip_text: Some("Supprimer ce colleur et ses créneaux"),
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
                                set_label: "Supprimer le colleur",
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
            open_teacher: None,
            name: String::new(),
            slots_summary: String::new(),
            subjects_summary: String::new(),
            email: None,
            tel: None,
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
                self.open_teacher = Some(data.teacher_id);
                self.name = data.name;
                self.slots_summary = data.slots_summary;
                self.subjects_summary = data.subjects_summary;
                self.email = data.email;
                self.tel = data.tel;
                self.pending_popup = Some(data.pointing_to);
            }
            PopoverInput::Sync(data) => {
                if self.open_teacher.is_none() {
                    return;
                }
                self.open_teacher = Some(data.teacher_id);
                self.name = data.name;
                self.slots_summary = data.slots_summary;
                self.subjects_summary = data.subjects_summary;
                self.email = data.email;
                self.tel = data.tel;
            }
            PopoverInput::Close => {
                if self.open_teacher.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            PopoverInput::Closed => {
                if !root.is_visible() && self.open_teacher.take().is_some() {
                    sender.output(PopoverOutput::Closed).unwrap();
                }
            }
            PopoverInput::EditClicked => {
                self.trigger_action(root, &sender, PopoverOutput::Edit);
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
