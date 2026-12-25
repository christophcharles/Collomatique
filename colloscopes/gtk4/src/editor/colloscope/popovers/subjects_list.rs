use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt,
};
use relm4::gtk;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentParts, ComponentSender, FactorySender};

use collomatique_state_colloscopes::SubjectId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectListItem {
    pub subject_id: SubjectId,
    pub name: String,
    pub tooltip: String,
    pub has_interrogations: bool,
    pub can_move_up: bool,
    pub can_move_down: bool,
}

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub subtitle: String,
    pub items: Vec<SubjectListItem>,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub subtitle: String,
    pub items: Vec<SubjectListItem>,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PopoverOpenData),
    Sync(PopoverSyncData),
    Close,
    Closed,
    EditSubject(SubjectId),
    MoveSubjectUp(SubjectId),
    MoveSubjectDown(SubjectId),
    DeleteSubject(SubjectId),
    AddSubjectClicked,
    ConfigureSubjectsClicked,
}

#[derive(Debug)]
pub enum PopoverOutput {
    EditSubject(SubjectId),
    MoveSubjectUp(SubjectId),
    MoveSubjectDown(SubjectId),
    DeleteSubject(SubjectId),
    AddSubject,
    ConfigureSubjects,
    Closed,
}

pub struct Popover {
    is_open: bool,
    subtitle: String,
    entries: FactoryVecDeque<SubjectRowEntry>,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    reset_scroll: bool,
    suppress_closed: Rc<Cell<bool>>,
}

impl Popover {
    fn trigger_action(
        &mut self,
        root: &gtk::Popover,
        sender: &ComponentSender<Self>,
        output: PopoverOutput,
    ) {
        if !self.is_open {
            return;
        }
        self.is_open = false;
        self.suppress_closed.set(true);
        root.popdown();
        self.suppress_closed.set(false);
        sender.output(PopoverOutput::Closed).unwrap();
        sender.output(output).unwrap();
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
            set_width_request: 340,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 8,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 10,
                set_margin_end: 10,

                // Header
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
                        set_label: "Matières",
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        #[watch]
                        set_label: &model.subtitle,
                        #[watch]
                        set_tooltip_text: Some(&model.subtitle),
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                gtk::Label {
                    add_css_class: "dimmed",
                    set_use_markup: false,
                    set_halign: gtk::Align::Center,
                    set_margin_top: 6,
                    set_margin_bottom: 6,
                    set_label: "Aucune matière configurée",
                    #[watch]
                    set_visible: model.entries.is_empty(),
                },

                #[name(scrolled_window)]
                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_propagate_natural_height: true,
                    set_max_content_height: 360,
                    set_hscrollbar_policy: gtk::PolicyType::Never,
                    #[watch]
                    set_vscrollbar_policy: if model.entries.len() > 8 {
                        gtk::PolicyType::Automatic
                    } else {
                        gtk::PolicyType::Never
                    },
                    #[watch]
                    set_visible: !model.entries.is_empty(),

                    #[local_ref]
                    entries_widget -> gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 2,
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        set_tooltip_text: Some("Ajouter une nouvelle matière"),
                        connect_clicked => PopoverInput::AddSubjectClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("list-add-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Nouvelle matière…",
                            },
                        },
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        set_tooltip_text: Some("Ouvrir le panneau Matières"),
                        connect_clicked => PopoverInput::ConfigureSubjectsClicked,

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
                                set_label: "Configurer les matières",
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
        let entries = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                SubjectRowOutput::Edit(subject_id) => PopoverInput::EditSubject(subject_id),
                SubjectRowOutput::MoveUp(subject_id) => PopoverInput::MoveSubjectUp(subject_id),
                SubjectRowOutput::MoveDown(subject_id) => PopoverInput::MoveSubjectDown(subject_id),
                SubjectRowOutput::Delete(subject_id) => PopoverInput::DeleteSubject(subject_id),
            });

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
            is_open: false,
            subtitle: String::new(),
            entries,
            pending_popup: None,
            pending_popdown: false,
            reset_scroll: false,
            suppress_closed,
        };

        let entries_widget = model.entries.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.pending_popup = None;
        self.pending_popdown = false;
        self.reset_scroll = false;

        match msg {
            PopoverInput::Open(data) => {
                self.is_open = true;
                self.subtitle = data.subtitle;
                crate::tools::factories::update_vec_deque(
                    &mut self.entries,
                    data.items.into_iter(),
                    SubjectRowInput::UpdateData,
                );
                self.reset_scroll = true;
                self.pending_popup = Some(data.pointing_to);
            }
            PopoverInput::Sync(data) => {
                if !self.is_open {
                    return;
                }
                self.subtitle = data.subtitle;
                crate::tools::factories::update_vec_deque(
                    &mut self.entries,
                    data.items.into_iter(),
                    SubjectRowInput::UpdateData,
                );
            }
            PopoverInput::Close => {
                if self.is_open {
                    self.is_open = false;
                    self.pending_popdown = true;
                }
            }
            PopoverInput::Closed => {
                if !root.is_visible() && self.is_open {
                    self.is_open = false;
                    sender.output(PopoverOutput::Closed).unwrap();
                }
            }
            PopoverInput::EditSubject(subject_id) => {
                self.trigger_action(root, &sender, PopoverOutput::EditSubject(subject_id));
            }
            PopoverInput::MoveSubjectUp(subject_id) => {
                if self.is_open {
                    sender
                        .output(PopoverOutput::MoveSubjectUp(subject_id))
                        .unwrap();
                }
            }
            PopoverInput::MoveSubjectDown(subject_id) => {
                if self.is_open {
                    sender
                        .output(PopoverOutput::MoveSubjectDown(subject_id))
                        .unwrap();
                }
            }
            PopoverInput::DeleteSubject(subject_id) => {
                self.trigger_action(root, &sender, PopoverOutput::DeleteSubject(subject_id));
            }
            PopoverInput::AddSubjectClicked => {
                self.trigger_action(root, &sender, PopoverOutput::AddSubject);
            }
            PopoverInput::ConfigureSubjectsClicked => {
                self.trigger_action(root, &sender, PopoverOutput::ConfigureSubjects);
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.reset_scroll {
            widgets.scrolled_window.vadjustment().set_value(0.0);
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
struct SubjectRowEntry {
    data: SubjectListItem,
}

#[derive(Debug, Clone)]
enum SubjectRowInput {
    UpdateData(SubjectListItem),
    EditClicked,
    MoveUpClicked,
    MoveDownClicked,
    DeleteClicked,
}

#[derive(Debug)]
enum SubjectRowOutput {
    Edit(SubjectId),
    MoveUp(SubjectId),
    MoveDown(SubjectId),
    Delete(SubjectId),
}

#[relm4::factory]
impl FactoryComponent for SubjectRowEntry {
    type Init = SubjectListItem;
    type Input = SubjectRowInput;
    type Output = SubjectRowOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Horizontal,
            set_spacing: 6,
            set_margin_start: 4,
            set_margin_end: 2,
            set_margin_top: 1,
            set_margin_bottom: 1,
            set_valign: gtk::Align::Center,

            gtk::Label {
                set_use_markup: false,
                set_hexpand: true,
                set_halign: gtk::Align::Fill,
                set_xalign: 0.0,
                set_valign: gtk::Align::Center,
                set_ellipsize: pango::EllipsizeMode::End,
                #[watch]
                set_label: &self.data.name,
                #[watch]
                set_tooltip_text: Some(&self.data.tooltip),
            },

            gtk::Label {
                add_css_class: "dimmed",
                add_css_class: "caption",
                set_use_markup: false,
                set_valign: gtk::Align::Center,
                set_label: "sans colle",
                #[watch]
                set_visible: !self.data.has_interrogations,
            },

            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 2,
                set_valign: gtk::Align::Center,

                gtk::Button {
                    set_icon_name: "document-edit-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_tooltip_text: Some("Modifier cette matière"),
                    connect_clicked => SubjectRowInput::EditClicked,
                },

                gtk::Button {
                    set_icon_name: "go-up-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    #[watch]
                    set_sensitive: self.data.can_move_up,
                    #[watch]
                    set_tooltip_text: Some(if self.data.can_move_up {
                        "Monter dans la liste"
                    } else {
                        "Première matière de la liste"
                    }),
                    connect_clicked => SubjectRowInput::MoveUpClicked,
                },

                gtk::Button {
                    set_icon_name: "go-down-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    #[watch]
                    set_sensitive: self.data.can_move_down,
                    #[watch]
                    set_tooltip_text: Some(if self.data.can_move_down {
                        "Descendre dans la liste"
                    } else {
                        "Dernière matière de la liste"
                    }),
                    connect_clicked => SubjectRowInput::MoveDownClicked,
                },

                gtk::Button {
                    set_icon_name: "user-trash-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    add_css_class: "error",
                    set_tooltip_text: Some("Supprimer cette matière"),
                    connect_clicked => SubjectRowInput::DeleteClicked,
                },
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self { data }
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            SubjectRowInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            SubjectRowInput::EditClicked => {
                sender
                    .output(SubjectRowOutput::Edit(self.data.subject_id))
                    .unwrap();
            }
            SubjectRowInput::MoveUpClicked => {
                if !self.data.can_move_up {
                    return;
                }
                sender
                    .output(SubjectRowOutput::MoveUp(self.data.subject_id))
                    .unwrap();
            }
            SubjectRowInput::MoveDownClicked => {
                if !self.data.can_move_down {
                    return;
                }
                sender
                    .output(SubjectRowOutput::MoveDown(self.data.subject_id))
                    .unwrap();
            }
            SubjectRowInput::DeleteClicked => {
                sender
                    .output(SubjectRowOutput::Delete(self.data.subject_id))
                    .unwrap();
            }
        }
    }
}
