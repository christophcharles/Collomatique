use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{AdjustmentExt, BoxExt, ButtonExt, OrientableExt, PopoverExt, WidgetExt};
use relm4::gtk;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentParts, ComponentSender, FactorySender};

use collomatique_state_colloscopes::{GroupListId, StudentId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopoverGroupOption {
    pub group_index: u32,
    pub title: String,
    /// Other students who would be in this group alongside the clicked student.
    pub other_students: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub student_id: StudentId,
    pub group_list_id: GroupListId,
    pub title: String,
    pub subtitle: String,
    pub groups: Vec<PopoverGroupOption>,
    pub selected_group: Option<u32>,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub title: String,
    pub subtitle: String,
    pub groups: Vec<PopoverGroupOption>,
    pub selected_group: Option<u32>,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PopoverOpenData),
    Sync(PopoverSyncData),
    Close,
    Closed,
    ChooseGroup(Option<u32>),
}

#[derive(Debug)]
pub enum PopoverOutput {
    SelectGroup(StudentId, GroupListId, Option<u32>),
    Closed,
}

pub struct Popover {
    open_cell: Option<(StudentId, GroupListId)>,
    title: String,
    subtitle: String,
    groups: Vec<PopoverGroupOption>,
    selected_group: Option<u32>,
    group_entries: FactoryVecDeque<GroupChoiceEntry>,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    reset_scroll: bool,
    suppress_closed: Rc<Cell<bool>>,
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
            set_width_request: 320,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 6,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 10,
                set_margin_end: 10,

                // Header (student name + group list name)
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
                    set_wrap: true,
                    set_margin_top: 8,
                    set_margin_bottom: 8,
                    set_label: "Aucun groupe défini dans cette liste.",
                    #[watch]
                    set_visible: model.groups.is_empty(),
                },

                #[name(scrolled_window)]
                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_propagate_natural_height: true,
                    set_max_content_height: 360,
                    set_hscrollbar_policy: gtk::PolicyType::Never,
                    #[watch]
                    set_vscrollbar_policy: if model.groups.len() > 4 {
                        gtk::PolicyType::Automatic
                    } else {
                        gtk::PolicyType::Never
                    },
                    #[watch]
                    set_visible: !model.groups.is_empty(),

                    #[local_ref]
                    group_entries_widget -> gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 2,
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // "Aucun groupe" always at the bottom
                gtk::Button {
                    add_css_class: "flat",
                    set_hexpand: true,
                    connect_clicked => PopoverInput::ChooseGroup(None),

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 8,
                        set_hexpand: true,

                        gtk::Label {
                            set_use_markup: false,
                            set_hexpand: true,
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_label: "Aucun groupe",
                        },

                        gtk::Image {
                            set_icon_name: Some("object-select-symbolic"),
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_opacity: if model.selected_group.is_none() { 1.0 } else { 0.0 },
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
        let group_entries = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                GroupChoiceOutput::Chosen(group_index) => {
                    PopoverInput::ChooseGroup(Some(group_index))
                }
            });

        let suppress_closed = Rc::new(Cell::new(false));
        {
            let input_sender = sender.input_sender().clone();
            let suppress = suppress_closed.clone();
            root.connect_closed(move |_| {
                if !suppress.get() {
                    input_sender.emit(PopoverInput::Closed);
                }
            });
        }

        // Escape dismisses the popover (since autohide is false)
        let key_ctrl = gtk::EventControllerKey::new();
        {
            let input_sender = sender.input_sender().clone();
            key_ctrl.connect_key_pressed(move |_, key, _keycode, _mods| {
                if key == gtk::gdk::Key::Escape {
                    input_sender.emit(PopoverInput::Close);
                    gtk::glib::Propagation::Stop
                } else {
                    gtk::glib::Propagation::Proceed
                }
            });
        }
        root.add_controller(key_ctrl);

        let model = Popover {
            open_cell: None,
            title: String::new(),
            subtitle: String::new(),
            groups: Vec::new(),
            selected_group: None,
            group_entries,
            pending_popup: None,
            pending_popdown: false,
            reset_scroll: false,
            suppress_closed,
        };

        let group_entries_widget = model.group_entries.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        self.pending_popup = None;
        self.pending_popdown = false;
        self.reset_scroll = false;

        match msg {
            PopoverInput::Open(data) => {
                self.open_cell = Some((data.student_id, data.group_list_id));
                self.title = data.title;
                self.subtitle = data.subtitle;
                self.groups = data.groups;
                self.selected_group = data.selected_group;
                self.rebuild_factory();
                self.pending_popup = Some(data.pointing_to);
                self.reset_scroll = true;
            }
            PopoverInput::Sync(data) => {
                if self.open_cell.is_none() {
                    return;
                }
                self.title = data.title;
                self.subtitle = data.subtitle;
                self.groups = data.groups;
                self.selected_group = data.selected_group;
                self.rebuild_factory();
            }
            PopoverInput::Close => {
                if self.open_cell.take().is_some() {
                    self.pending_popdown = true;
                    sender.output(PopoverOutput::Closed).unwrap();
                }
            }
            PopoverInput::Closed => {
                if self.open_cell.take().is_some() {
                    sender.output(PopoverOutput::Closed).unwrap();
                }
            }
            PopoverInput::ChooseGroup(chosen) => {
                let Some((student_id, group_list_id)) = self.open_cell.take() else {
                    return;
                };
                self.selected_group = chosen;
                self.pending_popdown = true;
                sender
                    .output(PopoverOutput::SelectGroup(
                        student_id,
                        group_list_id,
                        chosen,
                    ))
                    .unwrap();
                sender.output(PopoverOutput::Closed).unwrap();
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

impl Popover {
    fn rebuild_factory(&mut self) {
        let items = self.groups.iter().map(|group| {
            let students_subtitle = if group.other_students.is_empty() {
                "Aucun autre élève".to_string()
            } else {
                group.other_students.join(", ")
            };
            GroupChoiceData {
                group_index: group.group_index,
                title: group.title.clone(),
                students_subtitle,
                selected: self.selected_group == Some(group.group_index),
            }
        });

        crate::tools::factories::update_vec_deque(
            &mut self.group_entries,
            items,
            GroupChoiceInput::UpdateData,
        );
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GroupChoiceData {
    group_index: u32,
    title: String,
    students_subtitle: String,
    selected: bool,
}

#[derive(Debug)]
struct GroupChoiceEntry {
    data: GroupChoiceData,
}

#[derive(Debug, Clone)]
enum GroupChoiceInput {
    UpdateData(GroupChoiceData),
    Clicked,
}

#[derive(Debug)]
enum GroupChoiceOutput {
    Chosen(u32),
}

#[relm4::factory]
impl FactoryComponent for GroupChoiceEntry {
    type Init = GroupChoiceData;
    type Input = GroupChoiceInput;
    type Output = GroupChoiceOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Button {
            add_css_class: "flat",
            set_hexpand: true,
            connect_clicked => GroupChoiceInput::Clicked,

            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 8,
                set_hexpand: true,

                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,
                    set_hexpand: true,
                    set_margin_top: 1,
                    set_margin_bottom: 1,

                    gtk::Label {
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        #[watch]
                        set_label: &self.data.title,
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_wrap: true,
                        set_wrap_mode: pango::WrapMode::WordChar,
                        set_max_width_chars: 38,
                        #[watch]
                        set_label: &self.data.students_subtitle,
                    },
                },

                gtk::Image {
                    set_icon_name: Some("object-select-symbolic"),
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_opacity: if self.data.selected { 1.0 } else { 0.0 },
                },
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self { data }
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            GroupChoiceInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            GroupChoiceInput::Clicked => {
                sender
                    .output(GroupChoiceOutput::Chosen(self.data.group_index))
                    .unwrap();
            }
        }
    }
}
