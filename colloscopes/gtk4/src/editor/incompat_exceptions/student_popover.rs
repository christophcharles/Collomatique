//! Anchored popover for per-student bulk actions on incompatibility exceptions.

use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt};
use relm4::gtk;
use relm4::{Component, ComponentParts, ComponentSender};

use collomatique_state_colloscopes::StudentId;

#[derive(Debug, Clone)]
pub(crate) struct StudentPopoverOpenData {
    pub student_id: StudentId,
    pub student_name: String,
    pub summary: String,
    pub has_applicable_incompats: bool,
    pub has_overrides: bool,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub(crate) struct StudentPopoverSyncData {
    pub student_name: String,
    pub summary: String,
    pub has_applicable_incompats: bool,
    pub has_overrides: bool,
}

#[derive(Debug)]
pub(crate) enum StudentPopoverInput {
    Open(StudentPopoverOpenData),
    Sync(StudentPopoverSyncData),
    Close,
    Closed,
    EditAllPeriodsClicked,
    ClearAllClicked,
}

#[derive(Debug)]
pub(crate) enum StudentPopoverOutput {
    EditAllPeriods(StudentId),
    ClearAll(StudentId),
    Closed,
}

pub(crate) struct Popover {
    open_student: Option<StudentId>,
    student_name: String,
    summary: String,
    has_applicable_incompats: bool,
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
        build_output: impl FnOnce(StudentId) -> StudentPopoverOutput,
    ) {
        let Some(student_id) = self.open_student.take() else {
            return;
        };
        self.suppress_closed.set(true);
        root.popdown();
        self.suppress_closed.set(false);
        sender.output(StudentPopoverOutput::Closed).unwrap();
        sender.output(build_output(student_id)).unwrap();
    }
}

#[relm4::component(pub(crate))]
impl Component for Popover {
    type Init = ();
    type Input = StudentPopoverInput;
    type Output = StudentPopoverOutput;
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
                set_margin_start: 10,
                set_margin_end: 10,

                // Header: Prénom Nom + summary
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
                        set_max_width_chars: 30,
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
                    set_sensitive: model.has_applicable_incompats,
                    #[watch]
                    set_tooltip_text: Some(if model.has_applicable_incompats {
                        "Définir les niveaux d'incompatibilité sur toutes les périodes de cet élève"
                    } else {
                        "Cet élève n'est inscrit dans aucune matière avec incompatibilité"
                    }),
                    connect_clicked => StudentPopoverInput::EditAllPeriodsClicked,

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
                            set_label: "Définir sur toutes les périodes…",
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
                        "Supprimer toutes les exceptions de cet élève sur toutes les périodes"
                    } else {
                        "Cet élève n'a aucune exception"
                    }),
                    connect_clicked => StudentPopoverInput::ClearAllClicked,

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
                            set_label: "Effacer toutes les exceptions",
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
                    input_sender.emit(StudentPopoverInput::Closed);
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
            open_student: None,
            student_name: String::new(),
            summary: String::new(),
            has_applicable_incompats: false,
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
            StudentPopoverInput::Open(data) => {
                self.open_student = Some(data.student_id);
                self.student_name = data.student_name;
                self.summary = data.summary;
                self.has_applicable_incompats = data.has_applicable_incompats;
                self.has_overrides = data.has_overrides;
                self.pending_popup = Some(data.pointing_to);
            }
            StudentPopoverInput::Sync(data) => {
                if self.open_student.is_none() {
                    return;
                }
                self.student_name = data.student_name;
                self.summary = data.summary;
                self.has_applicable_incompats = data.has_applicable_incompats;
                self.has_overrides = data.has_overrides;
            }
            StudentPopoverInput::Close => {
                if self.open_student.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            StudentPopoverInput::Closed => {
                if !root.is_visible() && self.open_student.take().is_some() {
                    sender.output(StudentPopoverOutput::Closed).unwrap();
                }
            }
            StudentPopoverInput::EditAllPeriodsClicked => {
                if !self.has_applicable_incompats {
                    return;
                }
                self.trigger_action(root, &sender, StudentPopoverOutput::EditAllPeriods);
            }
            StudentPopoverInput::ClearAllClicked => {
                if !self.has_overrides {
                    return;
                }
                self.trigger_action(root, &sender, StudentPopoverOutput::ClearAll);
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
