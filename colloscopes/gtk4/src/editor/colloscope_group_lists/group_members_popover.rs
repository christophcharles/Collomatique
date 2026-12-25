use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, CheckButtonExt, EditableExt, EntryExt, ObjectExt,
    OrientableExt, PopoverExt, WidgetExt,
};
use non_empty_string::NonEmptyString;
use relm4::gtk;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentParts, ComponentSender, FactorySender};

use collomatique_state_colloscopes::StudentId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopoverStudentInfo {
    pub student_id: StudentId,
    pub display_name: String,
    /// `None` if unassigned, or the label of the group the student is currently in.
    pub current_group_label: Option<String>,
    pub in_this_group: bool,
    pub is_concerned: bool,
}

#[derive(Debug, Clone)]
pub struct GroupPopoverOpenData {
    pub group_index: u32,
    pub title: String,
    pub subtitle: String,
    pub custom_name: String,
    pub default_name: String,
    pub students: Vec<PopoverStudentInfo>,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct GroupPopoverSyncData {
    pub title: String,
    pub subtitle: String,
    pub custom_name: String,
    pub default_name: String,
    pub students: Vec<PopoverStudentInfo>,
}

#[derive(Debug)]
pub enum GroupPopoverInput {
    Open(GroupPopoverOpenData),
    Sync(GroupPopoverSyncData),
    Close,
    Closed,
    NameChanged(String),
    CommitName,
    ToggleStudent(StudentId, bool),
}

#[derive(Debug)]
pub enum GroupPopoverOutput {
    ToggleMember(u32, StudentId, bool),
    RenameGroup(u32, Option<NonEmptyString>),
    Closed,
}

pub struct Popover {
    open_group: Option<u32>,
    title: String,
    subtitle: String,
    saved_name: String,
    draft_name: String,
    default_name: String,
    name_entry_dirty: bool,
    suppress_entry_changed: Rc<Cell<bool>>,
    students_by_id: BTreeMap<StudentId, PopoverStudentInfo>,
    /// Students already in this group when the popover opened (pinned on top).
    pinned_order: Vec<StudentId>,
    /// Unassigned students when the popover opened.
    unassigned_order: Vec<StudentId>,
    /// Students currently in another group when the popover opened.
    other_group_order: Vec<StudentId>,

    pinned_entries: FactoryVecDeque<MemberCheckEntry>,
    unassigned_entries: FactoryVecDeque<MemberCheckEntry>,
    other_group_entries: FactoryVecDeque<MemberCheckEntry>,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    reset_scroll: bool,
    suppress_closed: Rc<Cell<bool>>,
}

#[relm4::component(pub)]
impl Component for Popover {
    type Init = ();
    type Input = GroupPopoverInput;
    type Output = GroupPopoverOutput;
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

                // Header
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

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Inline group rename
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    add_css_class: "linked",
                    set_hexpand: true,

                    #[name(name_entry)]
                    gtk::Entry {
                        set_hexpand: true,
                        #[watch]
                        set_placeholder_text: Some(&model.default_name),
                        connect_activate => GroupPopoverInput::CommitName,
                    },

                    #[name(name_commit_btn)]
                    gtk::Button {
                        set_icon_name: "object-select-symbolic",
                        #[watch]
                        set_sensitive: model.is_name_dirty(),
                        #[watch]
                        set_tooltip_text: Some(if model.is_name_dirty() {
                            "Enregistrer le nom du groupe"
                        } else {
                            "Modifiez le nom pour l'enregistrer"
                        }),
                        connect_clicked => GroupPopoverInput::CommitName,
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
                    set_label: "Aucun élève concerné par cette liste.",
                    #[watch]
                    set_visible: model.students_by_id.is_empty(),
                },

                #[name(scrolled_window)]
                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_propagate_natural_height: true,
                    set_max_content_height: 360,
                    set_hscrollbar_policy: gtk::PolicyType::Never,
                    #[watch]
                    set_vscrollbar_policy: if model.students_by_id.len() > 6 {
                        gtk::PolicyType::Automatic
                    } else {
                        gtk::PolicyType::Never
                    },
                    #[watch]
                    set_visible: !model.students_by_id.is_empty(),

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
                                && (!model.unassigned_order.is_empty()
                                    || !model.other_group_order.is_empty()),
                        },

                        #[local_ref]
                        unassigned_entries_widget -> gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 4,
                            #[watch]
                            set_visible: !model.unassigned_order.is_empty(),
                        },

                        gtk::Separator {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_margin_top: 4,
                            set_margin_bottom: 4,
                            #[watch]
                            set_visible: !model.unassigned_order.is_empty()
                                && !model.other_group_order.is_empty(),
                        },

                        #[local_ref]
                        other_group_entries_widget -> gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 4,
                            #[watch]
                            set_visible: !model.other_group_order.is_empty(),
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
                MemberCheckOutput::Toggled(student_id, checked) => {
                    GroupPopoverInput::ToggleStudent(student_id, checked)
                }
            });

        let unassigned_entries = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                MemberCheckOutput::Toggled(student_id, checked) => {
                    GroupPopoverInput::ToggleStudent(student_id, checked)
                }
            });

        let other_group_entries = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                MemberCheckOutput::Toggled(student_id, checked) => {
                    GroupPopoverInput::ToggleStudent(student_id, checked)
                }
            });

        let suppress_closed = Rc::new(Cell::new(false));
        {
            let input_sender = sender.input_sender().clone();
            let suppress = suppress_closed.clone();
            root.connect_closed(move |_| {
                if !suppress.get() {
                    input_sender.emit(GroupPopoverInput::Closed);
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
            open_group: None,
            title: String::new(),
            subtitle: String::new(),
            saved_name: String::new(),
            draft_name: String::new(),
            default_name: String::new(),
            name_entry_dirty: false,
            suppress_entry_changed: Rc::new(Cell::new(false)),
            students_by_id: BTreeMap::new(),
            pinned_order: Vec::new(),
            unassigned_order: Vec::new(),
            other_group_order: Vec::new(),
            pinned_entries,
            unassigned_entries,
            other_group_entries,
            pending_popup: None,
            pending_popdown: false,
            reset_scroll: false,
            suppress_closed,
        };

        let pinned_entries_widget = model.pinned_entries.widget();
        let unassigned_entries_widget = model.unassigned_entries.widget();
        let other_group_entries_widget = model.other_group_entries.widget();
        let widgets = view_output!();

        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&model.suppress_entry_changed);
            widgets.name_entry.connect_changed(move |entry| {
                if !suppress.get() {
                    input_sender.emit(GroupPopoverInput::NameChanged(entry.text().into()));
                }
            });
        }

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.pending_popup = None;
        self.pending_popdown = false;
        self.reset_scroll = false;
        self.name_entry_dirty = false;

        match msg {
            GroupPopoverInput::Open(data) => {
                self.open_group = Some(data.group_index);
                self.title = data.title;
                self.subtitle = data.subtitle;
                self.saved_name = data.custom_name.clone();
                self.draft_name = data.custom_name;
                self.default_name = data.default_name;
                self.name_entry_dirty = true;
                let (pinned, unassigned, other) = partition_students_for_open(&data.students);
                self.pinned_order = pinned;
                self.unassigned_order = unassigned;
                self.other_group_order = other;
                self.students_by_id = data
                    .students
                    .into_iter()
                    .map(|s| (s.student_id, s))
                    .collect();
                self.rebuild_factories();
                self.pending_popup = Some(data.pointing_to);
                self.reset_scroll = true;
            }
            GroupPopoverInput::Sync(data) => {
                if self.open_group.is_none() {
                    return;
                }
                self.title = data.title;
                self.subtitle = data.subtitle;
                self.default_name = data.default_name;
                if self.saved_name != data.custom_name {
                    self.saved_name = data.custom_name.clone();
                    self.draft_name = data.custom_name;
                    self.name_entry_dirty = true;
                }
                let new_ids: BTreeSet<StudentId> =
                    data.students.iter().map(|s| s.student_id).collect();
                self.pinned_order.retain(|id| new_ids.contains(id));
                self.unassigned_order.retain(|id| new_ids.contains(id));
                self.other_group_order.retain(|id| new_ids.contains(id));

                let known: BTreeSet<StudentId> = self
                    .pinned_order
                    .iter()
                    .chain(&self.unassigned_order)
                    .chain(&self.other_group_order)
                    .copied()
                    .collect();
                for st in &data.students {
                    if !known.contains(&st.student_id) {
                        if st.in_this_group {
                            self.pinned_order.push(st.student_id);
                        } else if st.current_group_label.is_none() {
                            self.unassigned_order.push(st.student_id);
                        } else {
                            self.other_group_order.push(st.student_id);
                        }
                    }
                }
                self.students_by_id = data
                    .students
                    .into_iter()
                    .map(|s| (s.student_id, s))
                    .collect();
                self.rebuild_factories();
            }
            GroupPopoverInput::Close => {
                if self.open_group.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            GroupPopoverInput::Closed => {
                if !root.is_visible() && self.open_group.take().is_some() {
                    sender.output(GroupPopoverOutput::Closed).unwrap();
                }
            }
            GroupPopoverInput::NameChanged(text) => {
                self.draft_name = text;
            }
            GroupPopoverInput::CommitName => {
                let Some(group_index) = self.open_group else {
                    return;
                };
                if !self.is_name_dirty() {
                    return;
                }
                let trimmed = self.draft_name.trim().to_string();
                let new_name = NonEmptyString::new(trimmed.clone()).ok();
                self.saved_name = trimmed.clone();
                self.draft_name = trimmed;
                self.name_entry_dirty = true;
                sender
                    .output(GroupPopoverOutput::RenameGroup(group_index, new_name))
                    .unwrap();
            }
            GroupPopoverInput::ToggleStudent(student_id, checked) => {
                let Some(group_index) = self.open_group else {
                    return;
                };
                if let Some(info) = self.students_by_id.get_mut(&student_id) {
                    if info.in_this_group == checked {
                        return;
                    }
                    info.in_this_group = checked;
                }
                sender
                    .output(GroupPopoverOutput::ToggleMember(
                        group_index,
                        student_id,
                        checked,
                    ))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.name_entry_dirty {
            self.suppress_entry_changed.set(true);
            widgets.name_entry.set_text(&self.draft_name);
            widgets.name_entry.set_position(-1);
            self.suppress_entry_changed.set(false);
        }
        if self.is_name_dirty() {
            widgets.name_commit_btn.add_css_class("suggested-action");
        } else {
            widgets.name_commit_btn.remove_css_class("suggested-action");
        }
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

fn partition_students_for_open(
    students: &[PopoverStudentInfo],
) -> (Vec<StudentId>, Vec<StudentId>, Vec<StudentId>) {
    let mut pinned = Vec::new();
    let mut unassigned = Vec::new();
    let mut other_group = Vec::new();
    for st in students {
        if st.in_this_group {
            pinned.push(st.student_id);
        } else if st.current_group_label.is_none() {
            unassigned.push(st.student_id);
        } else {
            other_group.push(st.student_id);
        }
    }
    (pinned, unassigned, other_group)
}

impl Popover {
    fn is_name_dirty(&self) -> bool {
        self.draft_name.trim() != self.saved_name.trim()
    }

    fn build_items(&self, order: &[StudentId]) -> Vec<MemberCheckData> {
        order
            .iter()
            .filter_map(|id| {
                self.students_by_id.get(id).map(|info| {
                    let subtitle = if info.in_this_group {
                        if info.is_concerned {
                            None
                        } else {
                            Some("Non inscrit dans les matières associées".to_string())
                        }
                    } else {
                        match &info.current_group_label {
                            Some(lbl) => Some(format!("Dans : {lbl}")),
                            None => Some("Sans groupe".to_string()),
                        }
                    };
                    MemberCheckData {
                        student_id: info.student_id,
                        display_name: info.display_name.clone(),
                        subtitle,
                        checked: info.in_this_group,
                    }
                })
            })
            .collect()
    }

    fn rebuild_factories(&mut self) {
        let pinned_items = self.build_items(&self.pinned_order);
        let unassigned_items = self.build_items(&self.unassigned_order);
        let other_items = self.build_items(&self.other_group_order);

        crate::tools::factories::update_vec_deque(
            &mut self.pinned_entries,
            pinned_items.into_iter(),
            MemberCheckInput::UpdateData,
        );
        crate::tools::factories::update_vec_deque(
            &mut self.unassigned_entries,
            unassigned_items.into_iter(),
            MemberCheckInput::UpdateData,
        );
        crate::tools::factories::update_vec_deque(
            &mut self.other_group_entries,
            other_items.into_iter(),
            MemberCheckInput::UpdateData,
        );
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MemberCheckData {
    student_id: StudentId,
    display_name: String,
    subtitle: Option<String>,
    checked: bool,
}

#[derive(Debug)]
struct MemberCheckEntry {
    data: MemberCheckData,
}

#[derive(Debug, Clone)]
enum MemberCheckInput {
    UpdateData(MemberCheckData),
    Toggled(bool),
}

#[derive(Debug)]
enum MemberCheckOutput {
    Toggled(StudentId, bool),
}

#[relm4::factory]
impl FactoryComponent for MemberCheckEntry {
    type Init = MemberCheckData;
    type Input = MemberCheckInput;
    type Output = MemberCheckOutput;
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
                sender.input(MemberCheckInput::Toggled(btn.is_active()));
            } @ toggled_handler,

            #[wrap(Some)]
            set_child = &gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 1,
                set_hexpand: true,
                set_margin_top: 1,
                set_margin_bottom: 1,

                gtk::Label {
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    set_ellipsize: pango::EllipsizeMode::End,
                    #[watch]
                    set_label: &self.data.display_name,
                },

                gtk::Label {
                    add_css_class: "dimmed",
                    add_css_class: "caption",
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    set_ellipsize: pango::EllipsizeMode::End,
                    #[watch]
                    set_visible: self.data.subtitle.is_some(),
                    #[watch]
                    set_label: self.data.subtitle.as_deref().unwrap_or(""),
                },
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self { data }
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            MemberCheckInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            MemberCheckInput::Toggled(checked) => {
                if self.data.checked != checked {
                    self.data.checked = checked;
                    sender
                        .output(MemberCheckOutput::Toggled(self.data.student_id, checked))
                        .unwrap();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use collomatique_state::Id;

    use super::*;

    #[test]
    fn partitions_pinned_then_unassigned_then_other_groups() {
        let s1 = unsafe { StudentId::new(1) };
        let s2 = unsafe { StudentId::new(2) };
        let s3 = unsafe { StudentId::new(3) };
        let s4 = unsafe { StudentId::new(4) };

        let students = vec![
            PopoverStudentInfo {
                student_id: s1,
                display_name: "Alpha A".into(),
                current_group_label: Some("Groupe 2".into()),
                in_this_group: false,
                is_concerned: true,
            },
            PopoverStudentInfo {
                student_id: s2,
                display_name: "Beta B".into(),
                current_group_label: Some("Groupe 1".into()),
                in_this_group: true,
                is_concerned: true,
            },
            PopoverStudentInfo {
                student_id: s3,
                display_name: "Gamma C".into(),
                current_group_label: None,
                in_this_group: false,
                is_concerned: true,
            },
            PopoverStudentInfo {
                student_id: s4,
                display_name: "Delta D".into(),
                current_group_label: Some("Groupe 1".into()),
                in_this_group: true,
                is_concerned: false,
            },
        ];

        let (pinned, unassigned, other) = partition_students_for_open(&students);
        assert_eq!(pinned, vec![s2, s4]);
        assert_eq!(unassigned, vec![s3]);
        assert_eq!(other, vec![s1]);
    }
}
