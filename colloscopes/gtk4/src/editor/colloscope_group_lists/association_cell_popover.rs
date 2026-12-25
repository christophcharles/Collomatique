use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt,
};
use relm4::gtk;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentParts, ComponentSender, FactorySender};

use collomatique_state_colloscopes::{GroupListId, PeriodId, SubjectId};

use super::associations_model::AssociationGroupListOption;

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub subject_id: SubjectId,
    pub period_id: PeriodId,
    pub title: String,
    pub subtitle: String,
    pub students_per_group: String,
    pub group_lists: Vec<AssociationGroupListOption>,
    pub selected: Option<GroupListId>,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub title: String,
    pub subtitle: String,
    pub students_per_group: String,
    pub group_lists: Vec<AssociationGroupListOption>,
    pub selected: Option<GroupListId>,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PopoverOpenData),
    Sync(PopoverSyncData),
    Close,
    Closed,
    Choose(Option<GroupListId>),
}

#[derive(Debug)]
pub enum PopoverOutput {
    Select(SubjectId, PeriodId, Option<GroupListId>),
    Closed,
}

pub struct Popover {
    open_cell: Option<(SubjectId, PeriodId)>,
    title: String,
    subtitle: String,
    students_per_group: String,
    group_lists: Vec<AssociationGroupListOption>,
    selected: Option<GroupListId>,
    list_entries: FactoryVecDeque<GroupListChoiceEntry>,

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
            set_width_request: 290,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 6,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 10,
                set_margin_end: 10,

                // Header (subject name + period subtitle + students per group)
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
                        set_max_width_chars: 36,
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
                        set_ellipsize: pango::EllipsizeMode::End,
                        set_max_width_chars: 36,
                        #[watch]
                        set_label: &model.students_per_group,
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
                    set_label: "Aucune liste de groupes définie.",
                    #[watch]
                    set_visible: model.group_lists.is_empty(),
                },

                #[name(scrolled_window)]
                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_propagate_natural_height: true,
                    set_max_content_height: 320,
                    set_hscrollbar_policy: gtk::PolicyType::Never,
                    #[watch]
                    set_vscrollbar_policy: if model.group_lists.len() > 4 {
                        gtk::PolicyType::Automatic
                    } else {
                        gtk::PolicyType::Never
                    },
                    #[watch]
                    set_visible: !model.group_lists.is_empty(),

                    #[local_ref]
                    list_entries_widget -> gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 2,
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // "Aucune liste" always at the bottom
                gtk::Button {
                    add_css_class: "flat",
                    set_hexpand: true,
                    connect_clicked => PopoverInput::Choose(None),

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 8,
                        set_hexpand: true,

                        gtk::Label {
                            set_use_markup: false,
                            set_hexpand: true,
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_label: "Aucune liste",
                        },

                        gtk::Image {
                            set_icon_name: Some("object-select-symbolic"),
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_opacity: if model.selected.is_none() { 1.0 } else { 0.0 },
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
        let list_entries = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                GroupListChoiceOutput::Chosen(group_list_id) => {
                    PopoverInput::Choose(Some(group_list_id))
                }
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
            open_cell: None,
            title: String::new(),
            subtitle: String::new(),
            students_per_group: String::new(),
            group_lists: Vec::new(),
            selected: None,
            list_entries,
            pending_popup: None,
            pending_popdown: false,
            reset_scroll: false,
            suppress_closed,
        };

        let list_entries_widget = model.list_entries.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.pending_popup = None;
        self.pending_popdown = false;
        self.reset_scroll = false;

        match msg {
            PopoverInput::Open(data) => {
                self.open_cell = Some((data.subject_id, data.period_id));
                self.title = data.title;
                self.subtitle = data.subtitle;
                self.students_per_group = data.students_per_group;
                self.group_lists = data.group_lists;
                self.selected = data.selected;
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
                self.students_per_group = data.students_per_group;
                self.group_lists = data.group_lists;
                self.selected = data.selected;
                self.rebuild_factory();
            }
            PopoverInput::Close => {
                if self.open_cell.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            PopoverInput::Closed => {
                if !root.is_visible() && self.open_cell.take().is_some() {
                    sender.output(PopoverOutput::Closed).unwrap();
                }
            }
            PopoverInput::Choose(chosen) => {
                let Some((subject_id, period_id)) = self.open_cell.take() else {
                    return;
                };
                self.selected = chosen;
                self.pending_popdown = true;
                sender
                    .output(PopoverOutput::Select(subject_id, period_id, chosen))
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
        let items = self.group_lists.iter().map(|opt| GroupListChoiceData {
            group_list_id: opt.group_list_id,
            name: opt.name.clone(),
            compact_info: opt.compact_info.clone(),
            selected: self.selected == Some(opt.group_list_id),
        });

        crate::tools::factories::update_vec_deque(
            &mut self.list_entries,
            items,
            GroupListChoiceInput::UpdateData,
        );
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GroupListChoiceData {
    group_list_id: GroupListId,
    name: String,
    compact_info: String,
    selected: bool,
}

#[derive(Debug)]
struct GroupListChoiceEntry {
    data: GroupListChoiceData,
}

#[derive(Debug, Clone)]
enum GroupListChoiceInput {
    UpdateData(GroupListChoiceData),
    Clicked,
}

#[derive(Debug)]
enum GroupListChoiceOutput {
    Chosen(GroupListId),
}

#[relm4::factory]
impl FactoryComponent for GroupListChoiceEntry {
    type Init = GroupListChoiceData;
    type Input = GroupListChoiceInput;
    type Output = GroupListChoiceOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Button {
            add_css_class: "flat",
            set_hexpand: true,
            connect_clicked => GroupListChoiceInput::Clicked,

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
                        set_max_width_chars: 28,
                        #[watch]
                        set_label: &self.data.name,
                        #[watch]
                        set_tooltip_text: Some(&self.data.name),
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
                        set_label: &self.data.compact_info,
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
            GroupListChoiceInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            GroupListChoiceInput::Clicked => {
                sender
                    .output(GroupListChoiceOutput::Chosen(self.data.group_list_id))
                    .unwrap();
            }
        }
    }
}
