use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, CheckButtonExt, OrientableExt, PopoverExt, WidgetExt,
};
use relm4::gtk;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentParts, ComponentSender, FactorySender};

use collomatique_state_colloscopes::{GroupListId, PeriodId, SubjectId};

const SCROLL_THRESHOLD_ITEMS: usize = 6;

#[derive(Debug, Clone)]
pub struct PopoverGroupListOption {
    pub id: GroupListId,
    pub name: String,
    pub summary: String,
}

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub subject_id: SubjectId,
    pub period_id: PeriodId,
    pub title: String,
    pub students_per_group: String,
    pub group_lists: Vec<PopoverGroupListOption>,
    pub active_period_count: usize,
    pub all_periods_default: bool,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub title: String,
    pub students_per_group: String,
    pub group_lists: Vec<PopoverGroupListOption>,
    pub active_period_count: usize,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PopoverOpenData),
    Sync(PopoverSyncData),
    Close,
    Closed,
    SetApplyAllPeriods(bool),
    ChooseGroupList(GroupListId),
    CreateGroupListClicked,
    ManageAssociationsClicked,
}

#[derive(Debug)]
pub enum PopoverOutput {
    Associate(SubjectId, PeriodId, GroupListId, bool),
    CreateGroupList,
    ManageAssociations,
    Closed,
}

pub struct Popover {
    open_region: Option<(SubjectId, PeriodId)>,
    title: String,
    students_per_group: String,
    group_lists: Vec<PopoverGroupListOption>,
    active_period_count: usize,
    apply_all_periods: bool,
    list_entries: FactoryVecDeque<GroupListChoiceEntry>,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    reset_scroll: bool,
    suppress_closed: Rc<Cell<bool>>,
    suppress_check_toggle: Rc<Cell<bool>>,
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
                        set_ellipsize: pango::EllipsizeMode::End,
                        set_max_width_chars: 30,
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
                        set_label: "Aucune liste de groupes associée",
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
                        #[watch]
                        set_visible: !model.students_per_group.is_empty(),
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Empty message when no group list exists yet
                gtk::Label {
                    add_css_class: "dimmed",
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    set_wrap: true,
                    set_margin_start: 4,
                    set_margin_end: 4,
                    set_margin_top: 2,
                    set_margin_bottom: 4,
                    set_label: "Créez une liste de groupes pour pouvoir placer des colles dans cette matière.",
                    #[watch]
                    set_visible: model.group_lists.is_empty(),
                },

                // Scope toggle when group lists exist and the subject is active on multiple periods
                #[name(all_periods_check)]
                gtk::CheckButton {
                    set_label: Some("Appliquer à toutes les périodes"),
                    set_margin_start: 4,
                    set_margin_end: 4,
                    set_tooltip_text: Some(
                        "Associer la liste choisie à toutes les périodes où cette matière est active",
                    ),
                    #[watch]
                    set_visible: !model.group_lists.is_empty() && model.active_period_count > 1,
                },

                // Clickable list of existing group lists
                #[name(scrolled_window)]
                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_propagate_natural_height: true,
                    set_max_content_height: 260,
                    #[watch]
                    set_policy: (
                        gtk::PolicyType::Never,
                        if model.group_lists.len() > SCROLL_THRESHOLD_ITEMS {
                            gtk::PolicyType::Automatic
                        } else {
                            gtk::PolicyType::Never
                        },
                    ),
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
                    #[watch]
                    set_visible: !model.group_lists.is_empty(),
                },

                // Create a new group list
                #[name(create_list_btn)]
                gtk::Button {
                    set_hexpand: true,
                    set_tooltip_text: Some("Créer une nouvelle liste de groupes"),
                    connect_clicked => PopoverInput::CreateGroupListClicked,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 8,
                        set_halign: gtk::Align::Start,

                        gtk::Image {
                            set_icon_name: Some("list-add-symbolic"),
                            set_pixel_size: 16,
                        },

                        gtk::Label {
                            set_use_markup: false,
                            set_label: "Créer une liste de groupes…",
                        },
                    },
                },

                // Navigate to Group Lists -> Associations
                gtk::Button {
                    add_css_class: "flat",
                    set_hexpand: true,
                    set_tooltip_text: Some(
                        "Ouvrir l'onglet Associations dans le panneau Groupes de colle",
                    ),
                    connect_clicked => PopoverInput::ManageAssociationsClicked,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 8,
                        set_halign: gtk::Align::Start,

                        gtk::Image {
                            set_icon_name: Some("insert-link-symbolic"),
                            set_pixel_size: 16,
                        },

                        gtk::Label {
                            set_use_markup: false,
                            set_label: "Gérer les associations",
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
                    PopoverInput::ChooseGroupList(group_list_id)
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

        let suppress_check_toggle = Rc::new(Cell::new(false));

        let model = Popover {
            open_region: None,
            title: String::new(),
            students_per_group: String::new(),
            group_lists: Vec::new(),
            active_period_count: 0,
            apply_all_periods: false,
            list_entries,
            pending_popup: None,
            pending_popdown: false,
            reset_scroll: false,
            suppress_closed,
            suppress_check_toggle: Rc::clone(&suppress_check_toggle),
        };

        let list_entries_widget = model.list_entries.widget();
        let widgets = view_output!();

        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&suppress_check_toggle);
            widgets.all_periods_check.connect_toggled(move |check| {
                if suppress.get() {
                    return;
                }
                input_sender.emit(PopoverInput::SetApplyAllPeriods(check.is_active()));
            });
        }

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        self.pending_popup = None;
        self.pending_popdown = false;
        self.reset_scroll = false;

        match msg {
            PopoverInput::Open(data) => {
                self.open_region = Some((data.subject_id, data.period_id));
                self.title = data.title;
                self.students_per_group = data.students_per_group;
                self.group_lists = data.group_lists;
                self.active_period_count = data.active_period_count;
                self.apply_all_periods = data.all_periods_default;
                self.rebuild_list_entries();
                self.pending_popup = Some(data.pointing_to);
                self.reset_scroll = true;
            }
            PopoverInput::Sync(data) => {
                self.title = data.title;
                self.students_per_group = data.students_per_group;
                self.group_lists = data.group_lists;
                self.active_period_count = data.active_period_count;
                self.rebuild_list_entries();
            }
            PopoverInput::Close => {
                self.open_region = None;
                self.pending_popdown = true;
            }
            PopoverInput::Closed => {
                self.open_region = None;
                sender.output(PopoverOutput::Closed).unwrap();
            }
            PopoverInput::SetApplyAllPeriods(all) => {
                self.apply_all_periods = all;
            }
            PopoverInput::ChooseGroupList(group_list_id) => {
                if let Some((subject_id, period_id)) = self.open_region.take() {
                    let apply_all = self.apply_all_periods && self.active_period_count > 1;
                    self.pending_popdown = true;
                    sender
                        .output(PopoverOutput::Associate(
                            subject_id,
                            period_id,
                            group_list_id,
                            apply_all,
                        ))
                        .unwrap();
                }
            }
            PopoverInput::CreateGroupListClicked => {
                self.open_region = None;
                self.pending_popdown = true;
                sender.output(PopoverOutput::CreateGroupList).unwrap();
            }
            PopoverInput::ManageAssociationsClicked => {
                self.open_region = None;
                self.pending_popdown = true;
                sender.output(PopoverOutput::ManageAssociations).unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if widgets.all_periods_check.is_active() != self.apply_all_periods {
            self.suppress_check_toggle.set(true);
            widgets.all_periods_check.set_active(self.apply_all_periods);
            self.suppress_check_toggle.set(false);
        }

        if self.group_lists.is_empty() {
            widgets.create_list_btn.remove_css_class("flat");
            widgets.create_list_btn.add_css_class("suggested-action");
        } else {
            widgets.create_list_btn.remove_css_class("suggested-action");
            widgets.create_list_btn.add_css_class("flat");
        }

        if self.reset_scroll {
            widgets.scrolled_window.vadjustment().set_value(0.0);
        }

        if self.pending_popdown {
            if widgets.root_popover.is_visible() {
                self.suppress_closed.set(true);
                widgets.root_popover.popdown();
                self.suppress_closed.set(false);
            }
        } else if let Some(rect) = self.pending_popup {
            widgets.root_popover.set_pointing_to(Some(&rect));
            widgets.root_popover.popup();
        }
    }
}

impl Popover {
    fn rebuild_list_entries(&mut self) {
        let mut guard = self.list_entries.guard();
        guard.clear();
        for option in &self.group_lists {
            guard.push_back(option.clone());
        }
    }
}

#[derive(Debug)]
struct GroupListChoiceEntry {
    id: GroupListId,
    name: String,
    summary: String,
}

#[derive(Debug)]
enum GroupListChoiceInput {
    Clicked,
}

#[derive(Debug)]
enum GroupListChoiceOutput {
    Chosen(GroupListId),
}

#[relm4::factory]
impl FactoryComponent for GroupListChoiceEntry {
    type Init = PopoverGroupListOption;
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
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 1,
                set_hexpand: true,

                gtk::Label {
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    set_ellipsize: pango::EllipsizeMode::End,
                    set_max_width_chars: 28,
                    set_label: &self.name,
                    set_tooltip_text: Some(&self.name),
                },

                gtk::Label {
                    add_css_class: "dimmed",
                    add_css_class: "caption",
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    set_ellipsize: pango::EllipsizeMode::End,
                    set_max_width_chars: 32,
                    set_label: &self.summary,
                },
            },
        }
    }

    fn init_model(init: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self {
            id: init.id,
            name: init.name,
            summary: init.summary,
        }
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            GroupListChoiceInput::Clicked => {
                let _ = sender.output(GroupListChoiceOutput::Chosen(self.id));
            }
        }
    }
}
