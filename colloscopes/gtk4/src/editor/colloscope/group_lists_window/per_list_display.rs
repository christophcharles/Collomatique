use std::cell::Cell;

use gtk::prelude::{
    BoxExt, Cast, CastNone, EventControllerExt, GestureSingleExt, GtkWindowExt, ObjectExt,
    OrientableExt, WidgetExt,
};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::display_config::DisplayConfig;
use collomatique_state_colloscopes::{GroupListId, StudentId};

use super::group_members_popover::{
    self, GroupPopoverInput, GroupPopoverOpenData, GroupPopoverOutput, GroupPopoverSyncData,
    PopoverStudentInfo,
};
use super::overview_model::{
    GroupListEdit, build_group_list_edit, format_group_full_label, group_list_placements,
};
use super::per_list_canvas::{OpenPopoverTarget, PerGroupListCanvas};
use super::per_list_model::{DropTarget, PerListModel};
use super::student_group_popover::{
    self, PopoverGroupOption, PopoverInput, PopoverOpenData, PopoverOutput, PopoverSyncData,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverKind {
    Student,
    Group,
}

impl OpenPopoverTarget {
    fn kind(self) -> PopoverKind {
        match self {
            Self::Student(_) => PopoverKind::Student,
            Self::Group(_) => PopoverKind::Group,
        }
    }
}

#[derive(Debug)]
pub enum DisplayInput {
    Update(Parameters, Colloscope, DisplayConfig, Option<GroupListId>),
    SetFrozen(bool),
    StudentClicked(StudentId, gtk::gdk::Rectangle),
    GroupClicked(u32, gtk::gdk::Rectangle),
    StudentDropped(StudentId, DropTarget),
    ClearClicked,
    CanvasScrolled,
    WindowPressedOutsidePopover,
    DismissPopover,
    PopoverSelectGroup(StudentId, GroupListId, Option<u32>),
    PopoverToggleMember(u32, StudentId, bool),
    PopoverClosed(PopoverKind),
}

#[derive(Debug)]
pub enum DisplayOutput {
    UpdateGroupList(GroupListEdit),
    ClearGroupList(GroupListId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EmptyReason {
    NoListSelected,
    NoGroupsDefined,
}

pub struct Display {
    params: Parameters,
    colloscope: Colloscope,
    display_config: DisplayConfig,
    group_list_id: Option<GroupListId>,
    empty_reason: Option<EmptyReason>,
    model_data: PerListModel,
    canvas: PerGroupListCanvas,
    student_popover: Controller<student_group_popover::Popover>,
    group_popover: Controller<group_members_popover::Popover>,
    open_popover: Option<OpenPopoverTarget>,
    dismissed_target_on_press: Option<OpenPopoverTarget>,
}

#[relm4::component(pub)]
impl Component for Display {
    type Input = DisplayInput;
    type Output = DisplayOutput;
    type Init = ();
    type CommandOutput = ();

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Vertical,
            set_hexpand: true,
            set_vexpand: true,

            #[local_ref]
            canvas_widget -> PerGroupListCanvas {
                set_hexpand: true,
                set_vexpand: true,
                #[watch]
                set_visible: model.empty_reason.is_none(),
            },

            adw::Clamp {
                set_maximum_size: 480,
                set_tightening_threshold: 360,
                set_hexpand: true,
                set_vexpand: true,
                set_valign: gtk::Align::Center,
                #[watch]
                set_visible: model.empty_reason.is_some(),

                gtk::Box {
                    add_css_class: "card",
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 6,
                    set_margin_top: 24,
                    set_margin_bottom: 24,
                    set_margin_start: 16,
                    set_margin_end: 16,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 6,
                        set_margin_top: 28,
                        set_margin_bottom: 28,
                        set_margin_start: 24,
                        set_margin_end: 24,

                        gtk::Label {
                            add_css_class: "title-4",
                            set_use_markup: false,
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            #[watch]
                            set_label: model.empty_title(),
                        },

                        gtk::Label {
                            add_css_class: "dimmed",
                            set_use_markup: false,
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            #[watch]
                            set_label: model.empty_description(),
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
        let canvas = PerGroupListCanvas::new();
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_student_clicked(move |student_id, rect| {
                input_sender.emit(DisplayInput::StudentClicked(student_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_group_clicked(move |group_index, rect| {
                input_sender.emit(DisplayInput::GroupClicked(group_index, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_student_dropped(move |student_id, target| {
                input_sender.emit(DisplayInput::StudentDropped(student_id, target));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_clear_clicked(move || {
                input_sender.emit(DisplayInput::ClearClicked);
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_scrolled(move || {
                input_sender.emit(DisplayInput::CanvasScrolled);
            });
        }

        let student_popover = student_group_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                PopoverOutput::SelectGroup(student_id, group_list_id, chosen) => {
                    DisplayInput::PopoverSelectGroup(student_id, group_list_id, chosen)
                }
                PopoverOutput::Closed => DisplayInput::PopoverClosed(PopoverKind::Student),
            });

        let group_popover = group_members_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                GroupPopoverOutput::ToggleMember(group_index, student_id, checked) => {
                    DisplayInput::PopoverToggleMember(group_index, student_id, checked)
                }
                GroupPopoverOutput::Closed => DisplayInput::PopoverClosed(PopoverKind::Group),
            });

        let model = Display {
            params: Parameters::default(),
            colloscope: Colloscope::default(),
            display_config: DisplayConfig::default(),
            group_list_id: None,
            empty_reason: Some(EmptyReason::NoListSelected),
            model_data: PerListModel::default(),
            canvas,
            student_popover,
            group_popover,
            open_popover: None,
            dismissed_target_on_press: None,
        };

        let canvas_widget = &model.canvas;
        let widgets = view_output!();

        let student_pop_widget = model.student_popover.widget().clone();
        let group_pop_widget = model.group_popover.widget().clone();
        student_pop_widget.set_parent(&model.canvas);
        group_pop_widget.set_parent(&model.canvas);

        let popover_weaks = vec![
            student_pop_widget.upcast_ref::<gtk::Widget>().downgrade(),
            group_pop_widget.upcast_ref::<gtk::Widget>().downgrade(),
        ];

        model.canvas.connect_destroy(move |_| {
            student_pop_widget.unparent();
            group_pop_widget.unparent();
        });

        {
            let input_sender = sender.input_sender().clone();
            model.canvas.connect_unmap(move |_| {
                input_sender.emit(DisplayInput::DismissPopover);
            });
        }

        let window_hooks_installed = Cell::new(false);
        {
            let input_sender = sender.input_sender().clone();
            model.canvas.connect_map(move |canvas| {
                if window_hooks_installed.get() {
                    return;
                }
                let Some(window) = canvas.root().and_downcast::<gtk::Window>() else {
                    return;
                };
                window_hooks_installed.set(true);

                {
                    let input_sender = input_sender.clone();
                    window.connect_is_active_notify(move |win| {
                        if !win.is_active() {
                            input_sender.emit(DisplayInput::DismissPopover);
                        }
                    });
                }

                let window_click = gtk::GestureClick::new();
                window_click.set_button(0);
                window_click.set_propagation_phase(gtk::PropagationPhase::Capture);
                {
                    let input_sender = input_sender.clone();
                    let popover_weaks = popover_weaks.clone();
                    let window_weak = window.downgrade();
                    window_click.connect_pressed(move |_, _n_press, x, y| {
                        let Some(win) = window_weak.upgrade() else {
                            return;
                        };
                        if let Some(picked) = win.pick(x, y, gtk::PickFlags::DEFAULT)
                            && popover_weaks.iter().any(|weak| {
                                weak.upgrade()
                                    .is_some_and(|pop| picked == pop || picked.is_ancestor(&pop))
                            })
                        {
                            return;
                        }
                        input_sender.emit(DisplayInput::WindowPressedOutsidePopover);
                    });
                }
                window.add_controller(window_click);
            });
        }

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            DisplayInput::Update(params, colloscope, display_config, group_list_id) => {
                let list_changed = self.group_list_id != group_list_id;
                self.params = params;
                self.colloscope = colloscope;
                self.display_config = display_config;
                self.group_list_id = group_list_id;

                if list_changed {
                    self.dismissed_target_on_press = None;
                    self.close_open_popover();
                }

                if let Some(gl_id) = self.group_list_id
                    && let Some(built) = PerListModel::from_document(
                        &self.params,
                        &self.colloscope,
                        &self.display_config,
                        gl_id,
                    )
                {
                    self.empty_reason = if built.groups.is_empty() {
                        Some(EmptyReason::NoGroupsDefined)
                    } else {
                        None
                    };
                    self.model_data = built;
                } else {
                    self.model_data = PerListModel::default();
                    self.empty_reason = Some(EmptyReason::NoListSelected);
                }

                self.canvas.set_model(self.model_data.clone());
                self.sync_open_popover();
                self.canvas.set_open_target(self.open_popover);
            }
            DisplayInput::SetFrozen(frozen) => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                self.canvas.set_frozen(frozen);
            }
            DisplayInput::StudentClicked(student_id, pointing_to) => {
                let target = OpenPopoverTarget::Student(student_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_student_popover(student_id, pointing_to);
            }
            DisplayInput::GroupClicked(group_index, pointing_to) => {
                let target = OpenPopoverTarget::Group(group_index);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_group_popover(group_index, pointing_to);
            }
            DisplayInput::StudentDropped(student_id, drop_target) => {
                let Some(group_list_id) = self.group_list_id else {
                    return;
                };
                let chosen = match drop_target {
                    DropTarget::Group(idx) => Some(idx),
                    DropTarget::Unassigned => None,
                };
                self.apply_student_assignment(group_list_id, student_id, chosen, &sender);
            }
            DisplayInput::ClearClicked => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                if let Some(group_list_id) = self.group_list_id {
                    sender
                        .output(DisplayOutput::ClearGroupList(group_list_id))
                        .unwrap();
                }
            }
            DisplayInput::CanvasScrolled => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
            }
            DisplayInput::WindowPressedOutsidePopover => {
                self.dismissed_target_on_press = self.close_open_popover();
            }
            DisplayInput::DismissPopover => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
            }
            DisplayInput::PopoverSelectGroup(student_id, group_list_id, chosen) => {
                self.apply_student_assignment(group_list_id, student_id, chosen, &sender);
            }
            DisplayInput::PopoverToggleMember(group_index, student_id, checked) => {
                let Some(group_list_id) = self.group_list_id else {
                    return;
                };
                let mut map = group_list_placements(&self.params, &self.colloscope, group_list_id);
                let changed = if checked {
                    map.insert(student_id, group_index) != Some(group_index)
                } else if map.get(&student_id).copied() == Some(group_index) {
                    map.remove(&student_id);
                    true
                } else {
                    false
                };
                if changed
                    && let Some(edit) = build_group_list_edit(&self.params, group_list_id, map)
                {
                    sender.output(DisplayOutput::UpdateGroupList(edit)).unwrap();
                }
            }
            DisplayInput::PopoverClosed(kind) => {
                if self.open_popover.is_some_and(|t| t.kind() == kind) {
                    self.open_popover = None;
                    self.dismissed_target_on_press = None;
                    self.canvas.set_open_target(None);
                }
            }
        }
    }
}

impl Display {
    fn empty_title(&self) -> &'static str {
        match self.empty_reason {
            Some(EmptyReason::NoListSelected) => "Aucune liste sélectionnée",
            Some(EmptyReason::NoGroupsDefined) => "Aucun groupe défini dans cette liste",
            None => "",
        }
    }

    fn empty_description(&self) -> &'static str {
        match self.empty_reason {
            Some(EmptyReason::NoListSelected) => {
                "Sélectionnez une liste de groupes dans la barre inférieure."
            }
            Some(EmptyReason::NoGroupsDefined) => {
                "Augmentez le nombre de groupes dans le panneau « Listes de groupes »."
            }
            None => "",
        }
    }

    fn apply_student_assignment(
        &self,
        group_list_id: GroupListId,
        student_id: StudentId,
        chosen: Option<u32>,
        sender: &ComponentSender<Self>,
    ) {
        let mut map = group_list_placements(&self.params, &self.colloscope, group_list_id);
        if map.get(&student_id).copied() == chosen {
            return;
        }
        match chosen {
            Some(group_idx) => {
                map.insert(student_id, group_idx);
            }
            None => {
                map.remove(&student_id);
            }
        }
        if let Some(edit) = build_group_list_edit(&self.params, group_list_id, map) {
            sender.output(DisplayOutput::UpdateGroupList(edit)).unwrap();
        }
    }

    fn build_student_popover_sync(&self, student_id: StudentId) -> Option<PopoverSyncData> {
        let group_list_id = self.group_list_id?;
        let student = self.model_data.find_student_entry(student_id)?;
        let group_list = self.params.group_lists.group_list_map.get(&group_list_id)?;
        let group_names = &group_list.params().group_names;
        let selected_group = self.model_data.student_group(student_id);

        let groups = self
            .model_data
            .groups
            .iter()
            .map(|g| {
                let other_students = g
                    .students
                    .iter()
                    .filter(|s| s.student_id != student_id)
                    .map(|s| s.full_name.clone())
                    .collect();
                PopoverGroupOption {
                    group_index: g.group_index,
                    title: format_group_full_label(group_names, g.group_index),
                    other_students,
                }
            })
            .collect();

        let subtitle = if student.is_concerned {
            self.model_data.list_name.clone()
        } else if self.model_data.is_associated {
            format!(
                "{} · Élève non inscrit dans les matières associées",
                self.model_data.list_name
            )
        } else {
            format!("{} · Aucune matière associée", self.model_data.list_name)
        };

        Some(PopoverSyncData {
            title: student.full_name.clone(),
            subtitle,
            groups,
            selected_group,
        })
    }

    fn build_group_popover_sync(&self, group_index: u32) -> Option<GroupPopoverSyncData> {
        let group = self
            .model_data
            .groups
            .iter()
            .find(|g| g.group_index == group_index)?;

        let range = if self.model_data.expected_min == self.model_data.expected_max {
            format!("{}", self.model_data.expected_min)
        } else {
            format!(
                "{} à {}",
                self.model_data.expected_min, self.model_data.expected_max
            )
        };
        let subtitle = if self.model_data.is_associated {
            format!(
                "{} · {} · attendu : {}",
                self.model_data.list_name, group.count_label, range
            )
        } else {
            format!(
                "{} · Aucune matière associée · {}",
                self.model_data.list_name, group.count_label
            )
        };

        let mut all_entries: Vec<(String, String, StudentId, Option<String>, bool, bool)> =
            Vec::new();
        for g in &self.model_data.groups {
            let in_this = g.group_index == group_index;
            for st in &g.students {
                if !in_this && !st.is_concerned {
                    continue;
                }
                all_entries.push((
                    st.surname.clone(),
                    st.firstname.clone(),
                    st.student_id,
                    Some(g.full_label.clone()),
                    in_this,
                    st.is_concerned,
                ));
            }
        }
        for st in &self.model_data.unassigned {
            all_entries.push((
                st.surname.clone(),
                st.firstname.clone(),
                st.student_id,
                None,
                false,
                st.is_concerned,
            ));
        }
        all_entries.sort_by(|a, b| (&a.0, &a.1, a.2).cmp(&(&b.0, &b.1, b.2)));

        let students = all_entries
            .into_iter()
            .map(
                |(
                    surname,
                    firstname,
                    student_id,
                    current_group_label,
                    in_this_group,
                    is_concerned,
                )| {
                    PopoverStudentInfo {
                        student_id,
                        display_name: format!("{firstname} {surname}"),
                        current_group_label,
                        in_this_group,
                        is_concerned,
                    }
                },
            )
            .collect();

        Some(GroupPopoverSyncData {
            title: group.full_label.clone(),
            subtitle,
            students,
        })
    }

    fn open_student_popover(&mut self, student_id: StudentId, pointing_to: gtk::gdk::Rectangle) {
        let Some(group_list_id) = self.group_list_id else {
            return;
        };
        let Some(sync) = self.build_student_popover_sync(student_id) else {
            self.close_open_popover();
            return;
        };
        if self
            .open_popover
            .is_some_and(|t| t.kind() != PopoverKind::Student)
        {
            self.close_open_popover();
        }
        self.open_popover = Some(OpenPopoverTarget::Student(student_id));
        self.canvas.set_open_target(self.open_popover);
        self.student_popover
            .sender()
            .send(PopoverInput::Open(PopoverOpenData {
                student_id,
                group_list_id,
                title: sync.title,
                subtitle: sync.subtitle,
                groups: sync.groups,
                selected_group: sync.selected_group,
                pointing_to,
            }))
            .unwrap();
    }

    fn open_group_popover(&mut self, group_index: u32, pointing_to: gtk::gdk::Rectangle) {
        let Some(sync) = self.build_group_popover_sync(group_index) else {
            self.close_open_popover();
            return;
        };
        if self
            .open_popover
            .is_some_and(|t| t.kind() != PopoverKind::Group)
        {
            self.close_open_popover();
        }
        self.open_popover = Some(OpenPopoverTarget::Group(group_index));
        self.canvas.set_open_target(self.open_popover);
        self.group_popover
            .sender()
            .send(GroupPopoverInput::Open(GroupPopoverOpenData {
                group_index,
                title: sync.title,
                subtitle: sync.subtitle,
                students: sync.students,
                pointing_to,
            }))
            .unwrap();
    }

    fn sync_open_popover(&mut self) {
        let Some(target) = self.open_popover else {
            return;
        };
        match target {
            OpenPopoverTarget::Student(student_id) => {
                if let Some(sync) = self.build_student_popover_sync(student_id) {
                    self.student_popover
                        .sender()
                        .send(PopoverInput::Sync(sync))
                        .unwrap();
                } else {
                    self.close_open_popover();
                }
            }
            OpenPopoverTarget::Group(group_index) => {
                if let Some(sync) = self.build_group_popover_sync(group_index) {
                    self.group_popover
                        .sender()
                        .send(GroupPopoverInput::Sync(sync))
                        .unwrap();
                } else {
                    self.close_open_popover();
                }
            }
        }
    }

    fn close_open_popover(&mut self) -> Option<OpenPopoverTarget> {
        let prev = self.open_popover.take()?;
        self.canvas.set_open_target(None);
        match prev {
            OpenPopoverTarget::Student(_) => {
                self.student_popover
                    .sender()
                    .send(PopoverInput::Close)
                    .unwrap();
            }
            OpenPopoverTarget::Group(_) => {
                self.group_popover
                    .sender()
                    .send(GroupPopoverInput::Close)
                    .unwrap();
            }
        }
        Some(prev)
    }
}
