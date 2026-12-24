use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt,
};
use relm4::factory::FactoryView;
use relm4::gtk;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentParts, ComponentSender, FactorySender};

use collomatique_state_colloscopes::{GroupListId, PeriodId, SubjectId};

use crate::editor::colloscope::SubjectPeriodItem;

use super::associations_model::AssociationGroupListOption;

#[derive(Debug, Clone)]
pub struct SubjectPopoverOpenData {
    pub subject_id: SubjectId,
    pub title: String,
    pub students_per_group: String,
    pub summary: String,
    pub periods: Vec<SubjectPeriodItem>,
    pub active_period_count: usize,
    pub associated_period_count: usize,
    pub group_lists: Vec<AssociationGroupListOption>,
    pub can_move_up: bool,
    pub can_move_down: bool,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct SubjectPopoverSyncData {
    pub title: String,
    pub students_per_group: String,
    pub summary: String,
    pub periods: Vec<SubjectPeriodItem>,
    pub active_period_count: usize,
    pub associated_period_count: usize,
    pub group_lists: Vec<AssociationGroupListOption>,
    pub can_move_up: bool,
    pub can_move_down: bool,
}

#[derive(Debug)]
pub enum SubjectPopoverInput {
    Open(SubjectPopoverOpenData),
    Sync(SubjectPopoverSyncData),
    Close,
    Closed,
    PeriodToggled(PeriodId, bool),
    ApplyList(GroupListId),
    ClearAllClicked,
    EditClicked,
    MoveUpClicked,
    MoveDownClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum SubjectPopoverOutput {
    SetPeriodStatus(SubjectId, PeriodId, bool),
    ApplyAllPeriods(SubjectId, Option<GroupListId>),
    Edit(SubjectId),
    MoveUp(SubjectId),
    MoveDown(SubjectId),
    Delete(SubjectId),
    Closed,
}

pub struct Popover {
    open_subject: Option<SubjectId>,
    title: String,
    students_per_group: String,
    summary: String,
    periods: FactoryVecDeque<PeriodRowEntry>,
    active_period_count: usize,
    associated_period_count: usize,
    group_lists: Vec<AssociationGroupListOption>,
    action_entries: FactoryVecDeque<GroupListActionEntry>,
    can_move_up: bool,
    can_move_down: bool,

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

    fn trigger_action(
        &mut self,
        root: &gtk::Popover,
        sender: &ComponentSender<Self>,
        build_output: impl FnOnce(SubjectId) -> SubjectPopoverOutput,
    ) {
        let Some(subject_id) = self.open_subject.take() else {
            return;
        };
        self.suppress_closed.set(true);
        root.popdown();
        self.suppress_closed.set(false);
        sender.output(SubjectPopoverOutput::Closed).unwrap();
        sender.output(build_output(subject_id)).unwrap();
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
                set_spacing: 8,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 10,
                set_margin_end: 10,

                // Header (subject name + edit button, then students per group + association summary)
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
                            set_max_width_chars: 24,
                            #[watch]
                            set_label: &model.title,
                            #[watch]
                            set_tooltip_text: Some(&model.title),
                        },

                        gtk::Button {
                            set_icon_name: "document-edit-symbolic",
                            add_css_class: "flat",
                            add_css_class: "circular",
                            set_valign: gtk::Align::Center,
                            set_tooltip_text: Some("Modifier les paramètres de la matière"),
                            connect_clicked => SubjectPopoverInput::EditClicked,
                        },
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
                    #[watch]
                    set_visible: !model.periods.is_empty(),
                },

                // Active periods section
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 4,
                    #[watch]
                    set_visible: !model.periods.is_empty(),

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_margin_start: 4,
                        set_label: "Périodes actives",
                    },

                    #[name(periods_scrolled)]
                    gtk::ScrolledWindow {
                        set_hexpand: true,
                        set_propagate_natural_height: true,
                        set_max_content_height: 160,
                        set_hscrollbar_policy: gtk::PolicyType::Never,
                        #[watch]
                        set_vscrollbar_policy: if model.periods.len() > 4 {
                            gtk::PolicyType::Automatic
                        } else {
                            gtk::PolicyType::Never
                        },

                        #[local_ref]
                        periods_widget -> gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,
                        },
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Bulk association actions section
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 4,

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_margin_start: 4,
                        set_margin_end: 4,
                        #[watch]
                        set_visible: model.active_period_count > 0,
                        #[watch]
                        set_label: &model.section_caption(),
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_margin_start: 4,
                        set_margin_end: 4,
                        set_label: "Aucune période active",
                        #[watch]
                        set_visible: model.active_period_count == 0,
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        set_use_markup: false,
                        set_halign: gtk::Align::Center,
                        set_wrap: true,
                        set_margin_top: 6,
                        set_margin_bottom: 6,
                        set_label: "Aucune liste de groupes définie.",
                        #[watch]
                        set_visible: model.active_period_count > 0 && model.group_lists.is_empty(),
                    },

                    #[name(scrolled_window)]
                    gtk::ScrolledWindow {
                        set_hexpand: true,
                        set_propagate_natural_height: true,
                        set_max_content_height: 220,
                        set_hscrollbar_policy: gtk::PolicyType::Never,
                        #[watch]
                        set_vscrollbar_policy: if model.group_lists.len() > 4 {
                            gtk::PolicyType::Automatic
                        } else {
                            gtk::PolicyType::Never
                        },
                        #[watch]
                        set_visible: model.active_period_count > 0 && !model.group_lists.is_empty(),

                        #[local_ref]
                        action_entries_widget -> gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,
                        },
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.associated_period_count > 0,
                        #[watch]
                        set_tooltip_text: Some(if model.associated_period_count > 0 {
                            "Effacer les associations de cette matière sur toutes les périodes"
                        } else if model.active_period_count == 0 {
                            "Matière inactive sur toutes les périodes"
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

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Order & destructive actions
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.can_move_up,
                        #[watch]
                        set_tooltip_text: Some(if model.can_move_up {
                            "Monter la matière"
                        } else {
                            "Première matière avec colles"
                        }),
                        connect_clicked => SubjectPopoverInput::MoveUpClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("go-up-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Monter",
                            },
                        },
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.can_move_down,
                        #[watch]
                        set_tooltip_text: Some(if model.can_move_down {
                            "Descendre la matière"
                        } else {
                            "Dernière matière avec colles"
                        }),
                        connect_clicked => SubjectPopoverInput::MoveDownClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("go-down-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Descendre",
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
                        set_tooltip_text: Some("Supprimer cette matière"),
                        connect_clicked => SubjectPopoverInput::DeleteClicked,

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
                                set_label: "Supprimer la matière",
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
        let periods = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                PeriodRowOutput::Toggled(period_id, active) => {
                    SubjectPopoverInput::PeriodToggled(period_id, active)
                }
            });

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
            periods,
            active_period_count: 0,
            associated_period_count: 0,
            group_lists: Vec::new(),
            action_entries,
            can_move_up: false,
            can_move_down: false,
            pending_popup: None,
            pending_popdown: false,
            reset_scroll: false,
            suppress_closed,
        };

        let periods_widget = model.periods.widget();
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
                crate::tools::factories::update_vec_deque(
                    &mut self.periods,
                    data.periods.into_iter(),
                    PeriodRowInput::UpdateData,
                );
                self.active_period_count = data.active_period_count;
                self.associated_period_count = data.associated_period_count;
                self.group_lists = data.group_lists;
                self.can_move_up = data.can_move_up;
                self.can_move_down = data.can_move_down;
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
                crate::tools::factories::update_vec_deque(
                    &mut self.periods,
                    data.periods.into_iter(),
                    PeriodRowInput::UpdateData,
                );
                self.active_period_count = data.active_period_count;
                self.associated_period_count = data.associated_period_count;
                self.group_lists = data.group_lists;
                self.can_move_up = data.can_move_up;
                self.can_move_down = data.can_move_down;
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
            SubjectPopoverInput::PeriodToggled(period_id, active) => {
                let Some(subject_id) = self.open_subject else {
                    return;
                };
                sender
                    .output(SubjectPopoverOutput::SetPeriodStatus(
                        subject_id, period_id, active,
                    ))
                    .unwrap();
            }
            SubjectPopoverInput::ApplyList(group_list_id) => {
                if self.active_period_count == 0 {
                    return;
                }
                self.trigger_action(root, &sender, |subject_id| {
                    SubjectPopoverOutput::ApplyAllPeriods(subject_id, Some(group_list_id))
                });
            }
            SubjectPopoverInput::ClearAllClicked => {
                if self.associated_period_count == 0 {
                    return;
                }
                self.trigger_action(root, &sender, |subject_id| {
                    SubjectPopoverOutput::ApplyAllPeriods(subject_id, None)
                });
            }
            SubjectPopoverInput::EditClicked => {
                self.trigger_action(root, &sender, SubjectPopoverOutput::Edit);
            }
            SubjectPopoverInput::MoveUpClicked => {
                if !self.can_move_up {
                    return;
                }
                self.trigger_action(root, &sender, SubjectPopoverOutput::MoveUp);
            }
            SubjectPopoverInput::MoveDownClicked => {
                if !self.can_move_down {
                    return;
                }
                self.trigger_action(root, &sender, SubjectPopoverOutput::MoveDown);
            }
            SubjectPopoverInput::DeleteClicked => {
                self.trigger_action(root, &sender, SubjectPopoverOutput::Delete);
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.reset_scroll {
            widgets.periods_scrolled.vadjustment().set_value(0.0);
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
struct PeriodRowEntry {
    data: SubjectPeriodItem,
    switch_dirty: bool,
    suppress_switch: Rc<Cell<bool>>,
}

#[derive(Debug, Clone)]
enum PeriodRowInput {
    UpdateData(SubjectPeriodItem),
    Toggled(bool),
}

#[derive(Debug)]
enum PeriodRowOutput {
    Toggled(PeriodId, bool),
}

#[relm4::factory]
impl FactoryComponent for PeriodRowEntry {
    type Init = SubjectPeriodItem;
    type Input = PeriodRowInput;
    type Output = PeriodRowOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Horizontal,
            set_spacing: 8,
            set_margin_start: 4,
            set_margin_end: 4,
            set_margin_top: 2,
            set_margin_bottom: 2,
            set_valign: gtk::Align::Center,

            #[name(label)]
            gtk::Label {
                set_use_markup: false,
                set_hexpand: true,
                set_halign: gtk::Align::Fill,
                set_xalign: 0.0,
                set_valign: gtk::Align::Center,
                set_ellipsize: pango::EllipsizeMode::End,
                #[watch]
                set_label: &self.data.label,
                #[watch]
                set_tooltip_text: Some(&self.data.tooltip),
            },

            #[name(switch)]
            gtk::Switch {
                set_valign: gtk::Align::Center,
                #[watch]
                set_tooltip_text: Some(if self.data.active {
                    "Désactiver la matière pour cette période"
                } else {
                    "Réactiver la matière pour cette période"
                }),
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self {
            data,
            switch_dirty: true,
            suppress_switch: Rc::new(Cell::new(false)),
        }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let widgets = view_output!();

        self.suppress_switch.set(true);
        widgets.switch.set_active(self.data.active);
        self.suppress_switch.set(false);

        if !self.data.active {
            widgets.label.add_css_class("dimmed");
        }

        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&self.suppress_switch);
            widgets.switch.connect_state_set(move |_sw, state| {
                if !suppress.get() {
                    input_sender.emit(PeriodRowInput::Toggled(state));
                }
                gtk::glib::Propagation::Proceed
            });
        }

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        self.switch_dirty = false;
        match msg {
            PeriodRowInput::UpdateData(new_data) => {
                if self.data.active != new_data.active {
                    self.switch_dirty = true;
                }
                self.data = new_data;
            }
            PeriodRowInput::Toggled(active) => {
                if self.data.active == active {
                    return;
                }
                self.data.active = active;
                sender
                    .output(PeriodRowOutput::Toggled(self.data.period_id, active))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.switch_dirty || widgets.switch.is_active() != self.data.active {
            self.suppress_switch.set(true);
            widgets.switch.set_active(self.data.active);
            self.suppress_switch.set(false);
        }
        if self.data.active {
            widgets.label.remove_css_class("dimmed");
        } else {
            widgets.label.add_css_class("dimmed");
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
