use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt,
};
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentParts, ComponentSender, FactorySender};
use relm4::{adw, gtk};

use collomatique_state_colloscopes::GroupListId;

use super::overview_model::{AssociatedSubjectInfo, GroupListSummary};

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
    OpenAssociationsClicked,
    OpenTabClicked,
    EditClicked,
    DuplicateClicked,
    ClearClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum HeaderPopoverOutput {
    OpenAssociations,
    OpenTab(GroupListId),
    Edit(GroupListId),
    Duplicate(GroupListId),
    Clear(GroupListId),
    Delete(GroupListId),
    Closed,
}

pub struct Popover {
    open_list: Option<GroupListId>,
    summary: GroupListSummary,
    associated_subject_rows: FactoryVecDeque<AssociatedSubjectRow>,
    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    reset_scroll: bool,
    suppress_closed: Rc<Cell<bool>>,
}

impl Popover {
    fn sync_associated_subject_rows(&mut self) {
        crate::tools::factories::update_vec_deque(
            &mut self.associated_subject_rows,
            self.summary.associated_subjects.iter().cloned(),
            AssociatedSubjectRowInput::UpdateData,
        );
    }

    fn trigger_action(
        &mut self,
        root: &gtk::Popover,
        sender: &ComponentSender<Self>,
        build_output: impl FnOnce(GroupListId) -> HeaderPopoverOutput,
    ) {
        let Some(group_list_id) = self.open_list.take() else {
            return;
        };
        self.suppress_closed.set(true);
        root.popdown();
        self.suppress_closed.set(false);
        sender.output(HeaderPopoverOutput::Closed).unwrap();
        sender.output(build_output(group_list_id)).unwrap();
    }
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
                gtk::Label {
                    add_css_class: "caption",
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    set_margin_start: 4,
                    set_margin_end: 4,
                    set_wrap: true,
                    set_wrap_mode: pango::WrapMode::WordChar,
                    #[watch]
                    set_label: &model.summary.compact_info,
                },

                // Associated subjects card (when at least one subject is associated)
                gtk::Box {
                    add_css_class: "card",
                    set_orientation: gtk::Orientation::Vertical,
                    #[watch]
                    set_visible: !model.summary.associated_subjects.is_empty(),

                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 4,
                        set_hexpand: true,
                        set_margin_top: 8,
                        set_margin_bottom: 8,
                        set_margin_start: 10,
                        set_margin_end: 8,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 6,

                            gtk::Label {
                                add_css_class: "caption-heading",
                                set_use_markup: false,
                                set_hexpand: true,
                                set_halign: gtk::Align::Start,
                                set_valign: gtk::Align::Center,
                                set_xalign: 0.0,
                                set_ellipsize: pango::EllipsizeMode::End,
                                set_label: "Matières associées",
                            },

                            gtk::Button {
                                set_icon_name: "document-edit-symbolic",
                                add_css_class: "flat",
                                add_css_class: "circular",
                                set_valign: gtk::Align::Center,
                                set_tooltip_text: Some("Modifier les associations de matières"),
                                connect_clicked => HeaderPopoverInput::OpenAssociationsClicked,
                            },
                        },

                        #[name(associations_scrolled)]
                        gtk::ScrolledWindow {
                            set_hexpand: true,
                            set_propagate_natural_height: true,
                            set_max_content_height: 120,
                            set_hscrollbar_policy: gtk::PolicyType::Never,
                            #[watch]
                            set_vscrollbar_policy: if model.associated_subject_rows.len() > 4 {
                                gtk::PolicyType::Automatic
                            } else {
                                gtk::PolicyType::Never
                            },

                            #[local_ref]
                            associated_subjects_widget -> gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 2,
                            },
                        },
                    },
                },

                // Call-to-action button when no subject is associated yet
                gtk::Button {
                    add_css_class: "suggested-action",
                    set_hexpand: true,
                    set_tooltip_text: Some(
                        "Ouvrir l'onglet Associations pour associer des matières",
                    ),
                    #[watch]
                    set_visible: model.summary.associated_subjects.is_empty(),
                    connect_clicked => HeaderPopoverInput::OpenAssociationsClicked,

                    adw::ButtonContent {
                        set_icon_name: "view-grid-symbolic",
                        set_label: "Associer des matières",
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Open dedicated list tab
                gtk::Button {
                    add_css_class: "flat",
                    set_hexpand: true,
                    set_tooltip_text: Some("Afficher l'onglet dédié à cette liste"),
                    connect_clicked => HeaderPopoverInput::OpenTabClicked,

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
                            set_label: "Ouvrir l'onglet de la liste",
                        },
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

        let associated_subject_rows = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .detach();

        let model = Popover {
            open_list: None,
            summary: GroupListSummary::default(),
            associated_subject_rows,
            pending_popup: None,
            pending_popdown: false,
            reset_scroll: false,
            suppress_closed,
        };

        let associated_subjects_widget = model.associated_subject_rows.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.pending_popup = None;
        self.pending_popdown = false;
        self.reset_scroll = false;

        match msg {
            HeaderPopoverInput::Open(data) => {
                self.open_list = Some(data.group_list_id);
                self.summary = data.summary;
                self.sync_associated_subject_rows();
                self.reset_scroll = true;
                self.pending_popup = Some(data.pointing_to);
            }
            HeaderPopoverInput::Sync(data) => {
                if self.open_list.is_none() {
                    return;
                }
                self.summary = data.summary;
                self.sync_associated_subject_rows();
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
            HeaderPopoverInput::OpenAssociationsClicked => {
                self.trigger_action(root, &sender, |_| HeaderPopoverOutput::OpenAssociations);
            }
            HeaderPopoverInput::OpenTabClicked => {
                self.trigger_action(root, &sender, HeaderPopoverOutput::OpenTab);
            }
            HeaderPopoverInput::EditClicked => {
                self.trigger_action(root, &sender, HeaderPopoverOutput::Edit);
            }
            HeaderPopoverInput::DuplicateClicked => {
                self.trigger_action(root, &sender, HeaderPopoverOutput::Duplicate);
            }
            HeaderPopoverInput::ClearClicked => {
                if !self.summary.has_assignments {
                    return;
                }
                self.trigger_action(root, &sender, HeaderPopoverOutput::Clear);
            }
            HeaderPopoverInput::DeleteClicked => {
                self.trigger_action(root, &sender, HeaderPopoverOutput::Delete);
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.reset_scroll {
            widgets.associations_scrolled.vadjustment().set_value(0.0);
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

#[derive(Debug)]
pub(super) struct AssociatedSubjectRow {
    data: AssociatedSubjectInfo,
}

#[derive(Debug, Clone)]
pub(super) enum AssociatedSubjectRowInput {
    UpdateData(AssociatedSubjectInfo),
}

#[relm4::factory(pub(super))]
impl FactoryComponent for AssociatedSubjectRow {
    type Init = AssociatedSubjectInfo;
    type Input = AssociatedSubjectRowInput;
    type Output = ();
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Horizontal,
            set_spacing: 8,
            set_margin_top: 1,
            set_margin_bottom: 1,
            set_margin_end: 4,
            set_valign: gtk::Align::Center,
            #[watch]
            set_tooltip_text: Some(&self.data.tooltip),

            gtk::Label {
                add_css_class: "caption",
                set_use_markup: false,
                set_hexpand: true,
                set_halign: gtk::Align::Fill,
                set_xalign: 0.0,
                set_valign: gtk::Align::Center,
                set_ellipsize: pango::EllipsizeMode::End,
                #[watch]
                set_label: &self.data.subject_name,
            },

            gtk::Label {
                add_css_class: "caption",
                add_css_class: "dimmed",
                set_use_markup: false,
                set_halign: gtk::Align::End,
                set_xalign: 1.0,
                set_valign: gtk::Align::Center,
                #[watch]
                set_visible: self.data.periods_label.is_some(),
                #[watch]
                set_label: self.data.periods_label.as_deref().unwrap_or(""),
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self { data }
    }

    fn update(&mut self, msg: Self::Input, _sender: FactorySender<Self>) {
        match msg {
            AssociatedSubjectRowInput::UpdateData(new_data) => {
                self.data = new_data;
            }
        }
    }
}
