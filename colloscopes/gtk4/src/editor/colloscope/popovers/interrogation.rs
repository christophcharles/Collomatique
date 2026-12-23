use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, BoxExt, CheckButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt,
};
use relm4::gtk;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentParts, ComponentSender, FactorySender};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopoverGroupInfo {
    pub title: String,
    pub students: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub slot_id: collomatique_state_colloscopes::SlotId,
    pub week_id: collomatique_state_colloscopes::WeekId,
    pub title: String,
    pub subtitle: String,
    pub groups: Vec<PopoverGroupInfo>,
    pub assigned_groups: BTreeSet<u32>,
    pub incompat_violations: Option<String>,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub title: String,
    pub subtitle: String,
    pub groups: Vec<PopoverGroupInfo>,
    pub assigned_groups: BTreeSet<u32>,
    pub incompat_violations: Option<String>,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PopoverOpenData),
    Sync(PopoverSyncData),
    Close,
    Closed,
    ToggleGroup(u32, bool),
}

#[derive(Debug)]
pub enum PopoverOutput {
    UpdateGroups(
        collomatique_state_colloscopes::SlotId,
        collomatique_state_colloscopes::WeekId,
        BTreeSet<u32>,
    ),
    Closed,
}

pub struct Popover {
    open_cell: Option<(
        collomatique_state_colloscopes::SlotId,
        collomatique_state_colloscopes::WeekId,
    )>,
    title: String,
    subtitle: String,
    incompat_violations: Option<String>,
    groups: Vec<PopoverGroupInfo>,
    assigned_groups: BTreeSet<u32>,
    /// Group indices that were selected when the popover opened, kept pinned at
    /// the top until the popover closes so rows never jump under the cursor.
    pinned_order: Vec<u32>,
    /// Remaining non-empty group indices (having at least one enrolled student
    /// for the subject) in ascending order.
    other_non_empty_order: Vec<u32>,
    /// Remaining empty group indices (no enrolled student for the subject) in
    /// ascending order, shown at the bottom of the list.
    other_empty_order: Vec<u32>,

    pinned_entries: FactoryVecDeque<GroupCheckEntry>,
    other_non_empty_entries: FactoryVecDeque<GroupCheckEntry>,
    other_empty_entries: FactoryVecDeque<GroupCheckEntry>,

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
                set_spacing: 8,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 12,
                set_margin_end: 12,

                // Header (subject + week, teacher + time)
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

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

                // Live incompatibility violation warning (if any)
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 6,
                    #[watch]
                    set_visible: model.incompat_violations.is_some(),

                    gtk::Image {
                        set_icon_name: Some("dialog-warning-symbolic"),
                        add_css_class: "error",
                        set_valign: gtk::Align::Start,
                        set_margin_top: 2,
                    },

                    gtk::Label {
                        add_css_class: "error",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_wrap: true,
                        set_max_width_chars: 40,
                        #[watch]
                        set_label: model.incompat_violations.as_deref().unwrap_or(""),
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
                    set_label: "Aucun groupe disponible pour cette colle.",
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
                    set_vscrollbar_policy: if model.groups.len() > 6 {
                        gtk::PolicyType::Automatic
                    } else {
                        gtk::PolicyType::Never
                    },
                    #[watch]
                    set_visible: !model.groups.is_empty(),

                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 4,

                        #[local_ref]
                        pinned_entries_widget -> gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 4,
                            #[watch]
                            set_visible: !model.pinned_order.is_empty(),
                        },

                        gtk::Separator {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_margin_top: 4,
                            set_margin_bottom: 4,
                            #[watch]
                            set_visible: !model.pinned_order.is_empty()
                                && (!model.other_non_empty_order.is_empty()
                                    || !model.other_empty_order.is_empty()),
                        },

                        #[local_ref]
                        other_non_empty_entries_widget -> gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 4,
                            #[watch]
                            set_visible: !model.other_non_empty_order.is_empty(),
                        },

                        gtk::Separator {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_margin_top: 4,
                            set_margin_bottom: 4,
                            #[watch]
                            set_visible: !model.other_non_empty_order.is_empty()
                                && !model.other_empty_order.is_empty(),
                        },

                        #[local_ref]
                        other_empty_entries_widget -> gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 4,
                            #[watch]
                            set_visible: !model.other_empty_order.is_empty(),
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
        let pinned_entries = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                GroupCheckOutput::Toggled(num, checked) => PopoverInput::ToggleGroup(num, checked),
            });

        let other_non_empty_entries = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                GroupCheckOutput::Toggled(num, checked) => PopoverInput::ToggleGroup(num, checked),
            });

        let other_empty_entries = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                GroupCheckOutput::Toggled(num, checked) => PopoverInput::ToggleGroup(num, checked),
            });

        let model = Self {
            open_cell: None,
            title: String::new(),
            subtitle: String::new(),
            incompat_violations: None,
            groups: Vec::new(),
            assigned_groups: BTreeSet::new(),
            pinned_order: Vec::new(),
            other_non_empty_order: Vec::new(),
            other_empty_order: Vec::new(),
            pinned_entries,
            other_non_empty_entries,
            other_empty_entries,
            pending_popup: None,
            pending_popdown: false,
            reset_scroll: false,
            suppress_closed: Rc::new(Cell::new(false)),
        };

        let pinned_entries_widget = model.pinned_entries.widget();
        let other_non_empty_entries_widget = model.other_non_empty_entries.widget();
        let other_empty_entries_widget = model.other_empty_entries.widget();
        let widgets = view_output!();

        {
            let input_sender = sender.input_sender().clone();
            let suppress_closed = Rc::clone(&model.suppress_closed);
            widgets.root_popover.connect_closed(move |_| {
                if !suppress_closed.get() {
                    input_sender.emit(PopoverInput::Closed);
                }
            });
        }

        let key_controller = gtk::EventControllerKey::new();
        {
            let popover_weak = widgets.root_popover.downgrade();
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
        widgets.root_popover.add_controller(key_controller);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.pending_popup = None;
        self.pending_popdown = false;
        self.reset_scroll = false;

        match msg {
            PopoverInput::Open(data) => {
                self.open_cell = Some((data.slot_id, data.week_id));
                self.title = data.title;
                self.subtitle = data.subtitle;
                self.incompat_violations = data.incompat_violations;
                self.groups = data.groups;
                self.assigned_groups = data.assigned_groups;

                let (pinned, other_non_empty, other_empty) =
                    partition_groups_for_open(&self.groups, &self.assigned_groups);
                self.pinned_order = pinned;
                self.other_non_empty_order = other_non_empty;
                self.other_empty_order = other_empty;

                self.rebuild_factories();
                self.reset_scroll = true;
                self.pending_popup = Some(data.pointing_to);
            }
            PopoverInput::Sync(data) => {
                if self.open_cell.is_none() {
                    return;
                }
                self.title = data.title;
                self.subtitle = data.subtitle;
                self.incompat_violations = data.incompat_violations;
                self.groups = data.groups;
                self.assigned_groups = data.assigned_groups;

                let count = self.groups.len() as u32;
                // Preserve the order established at open time so checkboxes do
                // not jump under the user's pointer; only drop removed groups
                // or append newly added ones.
                self.pinned_order.retain(|&num| num < count);
                self.other_non_empty_order.retain(|&num| num < count);
                self.other_empty_order.retain(|&num| num < count);
                for num in 0..count {
                    if !self.pinned_order.contains(&num)
                        && !self.other_non_empty_order.contains(&num)
                        && !self.other_empty_order.contains(&num)
                    {
                        if self.groups[num as usize].students.is_empty() {
                            self.other_empty_order.push(num);
                        } else {
                            self.other_non_empty_order.push(num);
                        }
                    }
                }

                self.rebuild_factories();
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
            PopoverInput::ToggleGroup(group_num, checked) => {
                let Some((slot_id, week_id)) = self.open_cell else {
                    return;
                };
                let changed = if checked {
                    self.assigned_groups.insert(group_num)
                } else {
                    self.assigned_groups.remove(&group_num)
                };
                if !changed {
                    return;
                }
                sender
                    .output(PopoverOutput::UpdateGroups(
                        slot_id,
                        week_id,
                        self.assigned_groups.clone(),
                    ))
                    .unwrap();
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

fn partition_groups_for_open(
    groups: &[PopoverGroupInfo],
    assigned_groups: &BTreeSet<u32>,
) -> (Vec<u32>, Vec<u32>, Vec<u32>) {
    let mut pinned = Vec::new();
    let mut other_non_empty = Vec::new();
    let mut other_empty = Vec::new();

    for (idx, group) in groups.iter().enumerate() {
        let num = idx as u32;
        if assigned_groups.contains(&num) {
            pinned.push(num);
        } else if group.students.is_empty() {
            other_empty.push(num);
        } else {
            other_non_empty.push(num);
        }
    }

    (pinned, other_non_empty, other_empty)
}

impl Popover {
    fn build_check_items(&self, order: &[u32]) -> Vec<GroupCheckData> {
        order
            .iter()
            .filter_map(|&num| {
                self.groups.get(num as usize).map(|group| {
                    let students_subtitle = if group.students.is_empty() {
                        "Aucun élève".to_string()
                    } else {
                        group.students.join(", ")
                    };
                    GroupCheckData {
                        num,
                        title: group.title.clone(),
                        students_subtitle,
                        checked: self.assigned_groups.contains(&num),
                    }
                })
            })
            .collect()
    }

    fn rebuild_factories(&mut self) {
        let pinned_items = self.build_check_items(&self.pinned_order);
        let other_non_empty_items = self.build_check_items(&self.other_non_empty_order);
        let other_empty_items = self.build_check_items(&self.other_empty_order);

        crate::tools::factories::update_vec_deque(
            &mut self.pinned_entries,
            pinned_items.into_iter(),
            GroupCheckInput::UpdateData,
        );
        crate::tools::factories::update_vec_deque(
            &mut self.other_non_empty_entries,
            other_non_empty_items.into_iter(),
            GroupCheckInput::UpdateData,
        );
        crate::tools::factories::update_vec_deque(
            &mut self.other_empty_entries,
            other_empty_items.into_iter(),
            GroupCheckInput::UpdateData,
        );
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GroupCheckData {
    num: u32,
    title: String,
    students_subtitle: String,
    checked: bool,
}

#[derive(Debug)]
struct GroupCheckEntry {
    data: GroupCheckData,
}

#[derive(Debug, Clone)]
enum GroupCheckInput {
    UpdateData(GroupCheckData),
    Toggled(bool),
}

#[derive(Debug)]
enum GroupCheckOutput {
    Toggled(u32, bool),
}

#[relm4::factory]
impl FactoryComponent for GroupCheckEntry {
    type Init = GroupCheckData;
    type Input = GroupCheckInput;
    type Output = GroupCheckOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        check_btn = gtk::CheckButton {
            set_hexpand: true,
            set_margin_top: 2,
            set_margin_bottom: 2,
            #[track(check_btn.is_active() != self.data.checked)]
            #[block_signal(toggled_handler)]
            set_active: self.data.checked,
            connect_toggled[sender] => move |btn| {
                sender.input(GroupCheckInput::Toggled(btn.is_active()));
            } @ toggled_handler,

            #[wrap(Some)]
            set_child = &gtk::Box {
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
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self { data }
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            GroupCheckInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            GroupCheckInput::Toggled(checked) => {
                if self.data.checked != checked {
                    self.data.checked = checked;
                    sender
                        .output(GroupCheckOutput::Toggled(self.data.num, checked))
                        .unwrap();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partition_places_selected_first_and_empty_groups_last() {
        let groups = vec![
            PopoverGroupInfo {
                title: "Groupe 1".into(),
                students: vec![],
            },
            PopoverGroupInfo {
                title: "Groupe 2".into(),
                students: vec!["Alice Dupont".into()],
            },
            PopoverGroupInfo {
                title: "Groupe 3".into(),
                students: vec![],
            },
            PopoverGroupInfo {
                title: "Groupe 4".into(),
                students: vec!["Bob Martin".into()],
            },
            PopoverGroupInfo {
                title: "Groupe 5".into(),
                students: vec!["Claire Petit".into()],
            },
        ];

        // Group 0 is empty but selected; Group 3 is non-empty and selected.
        let assigned = BTreeSet::from([0, 3]);
        let (pinned, other_non_empty, other_empty) = partition_groups_for_open(&groups, &assigned);

        assert_eq!(pinned, vec![0, 3]);
        assert_eq!(other_non_empty, vec![1, 4]);
        assert_eq!(other_empty, vec![2]);
    }
}
