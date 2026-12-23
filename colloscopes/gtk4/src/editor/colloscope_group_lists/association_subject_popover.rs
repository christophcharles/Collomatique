use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt,
};
use relm4::gtk;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentParts, ComponentSender, FactorySender};

use collomatique_state_colloscopes::{GroupListId, SubjectId};

use super::associations_model::AssociationGroupListOption;

#[derive(Debug, Clone)]
pub struct SubjectPopoverOpenData {
    pub subject_id: SubjectId,
    pub title: String,
    pub students_per_group: String,
    pub summary: String,
    pub active_period_count: usize,
    pub associated_period_count: usize,
    pub group_lists: Vec<AssociationGroupListOption>,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct SubjectPopoverSyncData {
    pub title: String,
    pub students_per_group: String,
    pub summary: String,
    pub active_period_count: usize,
    pub associated_period_count: usize,
    pub group_lists: Vec<AssociationGroupListOption>,
}

#[derive(Debug)]
pub enum SubjectPopoverInput {
    Open(SubjectPopoverOpenData),
    Sync(SubjectPopoverSyncData),
    Close,
    Closed,
    ApplyList(GroupListId),
    ClearAllClicked,
}

#[derive(Debug)]
pub enum SubjectPopoverOutput {
    ApplyAllPeriods(SubjectId, Option<GroupListId>),
    Closed,
}

pub struct Popover {
    open_subject: Option<SubjectId>,
    title: String,
    students_per_group: String,
    summary: String,
    active_period_count: usize,
    associated_period_count: usize,
    group_lists: Vec<AssociationGroupListOption>,
    action_entries: FactoryVecDeque<GroupListActionEntry>,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    reset_scroll: bool,
    suppress_closed: Rc<Cell<bool>>,
}

impl Popover {
    fn section_caption(&self) -> String {
        if self.active_period_count <= 1 {
            String::from("Appliquer sur la période active")
        } else {
            format!(
                "Appliquer sur les {} périodes actives",
                self.active_period_count
            )
        }
    }

    fn rebuild_factory(&mut self) {
        let items = self.group_lists.iter().map(|opt| GroupListActionData {
            group_list_id: opt.group_list_id,
            action_label: format!("Associer à {}", opt.name),
            tooltip: format!(
                "Associer {} à {} sur toutes les périodes actives",
                self.title, opt.name
            ),
            compact_info: opt.compact_info.clone(),
        });

        crate::tools::factories::update_vec_deque(
            &mut self.action_entries,
            items,
            GroupListActionInput::UpdateData,
        );
    }
}

#[relm4::component(pub)]
impl Component for Popover {
    type Init = ();
    type Input = SubjectPopoverInput;
    type Output = SubjectPopoverOutput;
    type CommandOutput = ();

    view! {
        #[root]
        root_popover = gtk::Popover {
            set_autohide: false,
            set_has_arrow: true,
            set_width_request: 300,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 6,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 10,
                set_margin_end: 10,

                // Header (subject name + students per group + association summary)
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
                        set_label: &model.students_per_group,
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_wrap: true,
                        set_wrap_mode: pango::WrapMode::WordChar,
                        set_max_width_chars: 36,
                        #[watch]
                        set_label: &model.summary,
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                gtk::Label {
                    add_css_class: "dimmed",
                    add_css_class: "caption",
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    set_margin_start: 4,
                    set_margin_end: 4,
                    #[watch]
                    set_label: &model.section_caption(),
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
                    set_max_content_height: 300,
                    set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),
                    #[watch]
                    set_visible: !model.group_lists.is_empty(),

                    #[local_ref]
                    action_entries_widget -> gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 2,
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                gtk::Button {
                    add_css_class: "flat",
                    set_hexpand: true,
                    #[watch]
                    set_sensitive: model.associated_period_count > 0,
                    #[watch]
                    set_tooltip_text: Some(if model.associated_period_count > 0 {
                        "Effacer les associations de cette matière sur toutes les périodes"
                    } else {
                        "Aucune association à effacer pour cette matière"
                    }),
                    connect_clicked => SubjectPopoverInput::ClearAllClicked,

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
        }
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let action_entries = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                GroupListActionOutput::Apply(group_list_id) => {
                    SubjectPopoverInput::ApplyList(group_list_id)
                }
            });

        let suppress_closed = Rc::new(Cell::new(false));
        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&suppress_closed);
            root.connect_closed(move |_| {
                if !suppress.get() {
                    input_sender.emit(SubjectPopoverInput::Closed);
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
            open_subject: None,
            title: String::new(),
            students_per_group: String::new(),
            summary: String::new(),
            active_period_count: 0,
            associated_period_count: 0,
            group_lists: Vec::new(),
            action_entries,
            pending_popup: None,
            pending_popdown: false,
            reset_scroll: false,
            suppress_closed,
        };

        let action_entries_widget = model.action_entries.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.pending_popup = None;
        self.pending_popdown = false;
        self.reset_scroll = false;

        match msg {
            SubjectPopoverInput::Open(data) => {
                self.open_subject = Some(data.subject_id);
                self.title = data.title;
                self.students_per_group = data.students_per_group;
                self.summary = data.summary;
                self.active_period_count = data.active_period_count;
                self.associated_period_count = data.associated_period_count;
                self.group_lists = data.group_lists;
                self.rebuild_factory();
                self.pending_popup = Some(data.pointing_to);
                self.reset_scroll = true;
            }
            SubjectPopoverInput::Sync(data) => {
                if self.open_subject.is_none() {
                    return;
                }
                self.title = data.title;
                self.students_per_group = data.students_per_group;
                self.summary = data.summary;
                self.active_period_count = data.active_period_count;
                self.associated_period_count = data.associated_period_count;
                self.group_lists = data.group_lists;
                self.rebuild_factory();
            }
            SubjectPopoverInput::Close => {
                if self.open_subject.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            SubjectPopoverInput::Closed => {
                if !root.is_visible() && self.open_subject.take().is_some() {
                    sender.output(SubjectPopoverOutput::Closed).unwrap();
                }
            }
            SubjectPopoverInput::ApplyList(group_list_id) => {
                let Some(subject_id) = self.open_subject.take() else {
                    return;
                };
                self.pending_popdown = true;
                sender
                    .output(SubjectPopoverOutput::ApplyAllPeriods(
                        subject_id,
                        Some(group_list_id),
                    ))
                    .unwrap();
                sender.output(SubjectPopoverOutput::Closed).unwrap();
            }
            SubjectPopoverInput::ClearAllClicked => {
                let Some(subject_id) = self.open_subject.take() else {
                    return;
                };
                self.pending_popdown = true;
                sender
                    .output(SubjectPopoverOutput::ApplyAllPeriods(subject_id, None))
                    .unwrap();
                sender.output(SubjectPopoverOutput::Closed).unwrap();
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct GroupListActionData {
    group_list_id: GroupListId,
    action_label: String,
    tooltip: String,
    compact_info: String,
}

#[derive(Debug)]
struct GroupListActionEntry {
    data: GroupListActionData,
}

#[derive(Debug, Clone)]
enum GroupListActionInput {
    UpdateData(GroupListActionData),
    Clicked,
}

#[derive(Debug)]
enum GroupListActionOutput {
    Apply(GroupListId),
}

#[relm4::factory]
impl FactoryComponent for GroupListActionEntry {
    type Init = GroupListActionData;
    type Input = GroupListActionInput;
    type Output = GroupListActionOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Button {
            add_css_class: "flat",
            set_hexpand: true,
            #[watch]
            set_tooltip_text: Some(&self.data.tooltip),
            connect_clicked => GroupListActionInput::Clicked,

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
                    set_max_width_chars: 32,
                    #[watch]
                    set_label: &self.data.action_label,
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
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self { data }
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            GroupListActionInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            GroupListActionInput::Clicked => {
                sender
                    .output(GroupListActionOutput::Apply(self.data.group_list_id))
                    .unwrap();
            }
        }
    }
}
