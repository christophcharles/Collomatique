use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt};
use relm4::gtk;
use relm4::{Component, ComponentParts, ComponentSender};

use collomatique_state_colloscopes::GroupListId;

use super::overview_model::GroupListSummary;

#[derive(Debug, Clone)]
pub struct HeaderPopoverOpenData {
    pub group_list_id: GroupListId,
    pub summary: GroupListSummary,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct HeaderPopoverSyncData {
    pub summary: GroupListSummary,
}

#[derive(Debug)]
pub enum HeaderPopoverInput {
    Open(HeaderPopoverOpenData),
    Sync(HeaderPopoverSyncData),
    Close,
    Closed,
    EditClicked,
    DuplicateClicked,
    ClearClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum HeaderPopoverOutput {
    Edit(GroupListId),
    Duplicate(GroupListId),
    Clear(GroupListId),
    Delete(GroupListId),
    Closed,
}

pub struct Popover {
    open_list: Option<GroupListId>,
    summary: GroupListSummary,
    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    suppress_closed: Rc<Cell<bool>>,
}

#[relm4::component(pub)]
impl Component for Popover {
    type Init = ();
    type Input = HeaderPopoverInput;
    type Output = HeaderPopoverOutput;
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

                // Header (group list name + duplicate/edit icon buttons, then status)
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,
                    set_margin_start: 4,
                    set_margin_end: 4,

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
                            set_max_width_chars: 20,
                            #[watch]
                            set_label: &model.summary.name,
                            #[watch]
                            set_tooltip_text: Some(&model.summary.name),
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 2,
                            set_valign: gtk::Align::Center,

                            gtk::Button {
                                set_icon_name: "edit-copy-symbolic",
                                add_css_class: "flat",
                                add_css_class: "circular",
                                set_tooltip_text: Some("Dupliquer cette liste"),
                                connect_clicked => HeaderPopoverInput::DuplicateClicked,
                            },

                            gtk::Button {
                                set_icon_name: "document-edit-symbolic",
                                add_css_class: "flat",
                                add_css_class: "circular",
                                set_tooltip_text: Some("Modifier les paramètres de cette liste"),
                                connect_clicked => HeaderPopoverInput::EditClicked,
                            },
                        },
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
                        set_label: &model.summary.status,
                        #[watch]
                        set_tooltip_text: Some(&model.summary.status),
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Compact summary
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
                        #[watch]
                        set_label: &model.summary.compact_info,
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_wrap: true,
                        set_wrap_mode: pango::WrapMode::WordChar,
                        #[watch]
                        set_visible: model.summary.subjects_line.is_some(),
                        #[watch]
                        set_label: model.summary.subjects_line.as_deref().unwrap_or(""),
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Destructive actions
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.summary.has_assignments,
                        #[watch]
                        set_tooltip_text: Some(if model.summary.has_assignments {
                            "Effacer toutes les affectations de cette liste"
                        } else {
                            "Aucune affectation à effacer"
                        }),
                        connect_clicked => HeaderPopoverInput::ClearClicked,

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
                                set_label: "Effacer toutes les affectations",
                            },
                        },
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        add_css_class: "error",
                        set_hexpand: true,
                        set_tooltip_text: Some("Supprimer cette liste de groupes"),
                        connect_clicked => HeaderPopoverInput::DeleteClicked,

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
                                set_label: "Supprimer la liste",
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
                    input_sender.emit(HeaderPopoverInput::Closed);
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
            open_list: None,
            summary: GroupListSummary {
                name: String::new(),
                status: String::new(),
                compact_info: String::new(),
                subjects_line: None,
                has_assignments: false,
            },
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
            HeaderPopoverInput::Open(data) => {
                self.open_list = Some(data.group_list_id);
                self.summary = data.summary;
                self.pending_popup = Some(data.pointing_to);
            }
            HeaderPopoverInput::Sync(data) => {
                if self.open_list.is_none() {
                    return;
                }
                self.summary = data.summary;
            }
            HeaderPopoverInput::Close => {
                if self.open_list.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            HeaderPopoverInput::Closed => {
                if !root.is_visible() && self.open_list.take().is_some() {
                    sender.output(HeaderPopoverOutput::Closed).unwrap();
                }
            }
            HeaderPopoverInput::EditClicked => {
                let Some(group_list_id) = self.open_list.take() else {
                    return;
                };
                self.suppress_closed.set(true);
                root.popdown();
                self.suppress_closed.set(false);
                sender.output(HeaderPopoverOutput::Closed).unwrap();
                sender
                    .output(HeaderPopoverOutput::Edit(group_list_id))
                    .unwrap();
            }
            HeaderPopoverInput::DuplicateClicked => {
                let Some(group_list_id) = self.open_list.take() else {
                    return;
                };
                self.suppress_closed.set(true);
                root.popdown();
                self.suppress_closed.set(false);
                sender.output(HeaderPopoverOutput::Closed).unwrap();
                sender
                    .output(HeaderPopoverOutput::Duplicate(group_list_id))
                    .unwrap();
            }
            HeaderPopoverInput::ClearClicked => {
                let Some(group_list_id) = self.open_list.take() else {
                    return;
                };
                self.suppress_closed.set(true);
                root.popdown();
                self.suppress_closed.set(false);
                sender.output(HeaderPopoverOutput::Closed).unwrap();
                sender
                    .output(HeaderPopoverOutput::Clear(group_list_id))
                    .unwrap();
            }
            HeaderPopoverInput::DeleteClicked => {
                let Some(group_list_id) = self.open_list.take() else {
                    return;
                };
                self.suppress_closed.set(true);
                root.popdown();
                self.suppress_closed.set(false);
                sender.output(HeaderPopoverOutput::Closed).unwrap();
                sender
                    .output(HeaderPopoverOutput::Delete(group_list_id))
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
