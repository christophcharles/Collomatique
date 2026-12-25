use std::cell::Cell;
use std::collections::BTreeMap;

use gtk::prelude::{
    BoxExt, ButtonExt, Cast, CastNone, EventControllerExt, GestureSingleExt, GridExt, GtkWindowExt,
    ObjectExt, OrientableExt, WidgetExt,
};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::{StudentsUpdateOp, UpdateOp};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::display_config::DisplayConfig;
use collomatique_state_colloscopes::{GroupListId, PeriodId, StudentId};

use crate::editor::colloscope_students::{self, student_popover, students_header_popover};
use crate::editor::entity_dialogs::DirectEditRequest;

use super::group_list_header_popover::{
    self, HeaderPopoverInput, HeaderPopoverOpenData, HeaderPopoverOutput, HeaderPopoverSyncData,
};
use super::overview_canvas::{GroupsOverviewCanvas, OverviewPopoverTarget};
use super::overview_model::{
    GroupListEdit, OverviewModel, build_group_list_edit, build_group_list_summary,
    format_group_full_label, group_list_placements,
};
use super::student_group_popover::{
    self, PopoverGroupOption, PopoverInput, PopoverOpenData, PopoverSyncData,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverKind {
    Cell,
    ColHeader,
    RowHeader,
    CornerHeader,
}

impl OverviewPopoverTarget {
    fn kind(self) -> PopoverKind {
        match self {
            Self::Cell(_, _) => PopoverKind::Cell,
            Self::ColHeader(_) => PopoverKind::ColHeader,
            Self::RowHeader(_) => PopoverKind::RowHeader,
            Self::CornerHeader => PopoverKind::CornerHeader,
        }
    }
}

#[derive(Debug)]
pub enum DisplayInput {
    Update(Parameters, Colloscope, DisplayConfig),
    SetFrozen(bool),
    SetZoom(f64),
    CellClicked(StudentId, GroupListId, gtk::gdk::Rectangle),
    HeaderClicked(GroupListId, gtk::gdk::Rectangle),
    CornerHeaderClicked(gtk::gdk::Rectangle),
    RowHeaderClicked(StudentId, gtk::gdk::Rectangle),
    CanvasScrolled,
    CanvasZoomChanged(f64),
    WindowPressedOutsidePopover,
    DismissPopover,
    PopoverSelectGroup(StudentId, GroupListId, Option<u32>),
    HeaderPopoverOpenAssociations,
    HeaderPopoverOpenTab(GroupListId),
    HeaderPopoverEdit(GroupListId),
    HeaderPopoverDuplicate(GroupListId),
    HeaderPopoverClear(GroupListId),
    HeaderPopoverDelete(GroupListId),
    StudentsHeaderAddStudent,
    StudentsHeaderOpenImport,
    StudentRowSetPeriodPresence(StudentId, PeriodId, bool),
    StudentRowEdit(StudentId),
    StudentRowDelete(StudentId),
    AddGroupListClicked,
    PopoverClosed(PopoverKind),
}

#[derive(Debug)]
pub enum DisplayOutput {
    UpdateOp(UpdateOp),
    DirectEdit(DirectEditRequest),
    OpenImportPanel,
    UpdateGroupList(GroupListEdit),
    ClearGroupList(GroupListId),
    EditGroupList(GroupListId),
    DuplicateGroupList(GroupListId),
    DeleteGroupList(GroupListId),
    AddGroupList,
    OpenAssociations,
    OpenGroupList(GroupListId),
    ZoomChanged(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EmptyReason {
    NoStudents,
    NoGroupLists,
}

pub struct Display {
    params: Parameters,
    colloscope: Colloscope,
    display_config: DisplayConfig,
    empty_reason: Option<EmptyReason>,
    overview_model: OverviewModel,
    canvas: GroupsOverviewCanvas,
    popover: Controller<student_group_popover::Popover>,
    header_popover: Controller<group_list_header_popover::Popover>,
    students_header_popover: Controller<students_header_popover::Popover>,
    student_row_popover: Controller<student_popover::Popover>,
    open_popover: Option<OverviewPopoverTarget>,
    dismissed_target_on_press: Option<OverviewPopoverTarget>,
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

            gtk::Box {
                add_css_class: "card",
                set_overflow: gtk::Overflow::Hidden,
                set_hexpand: true,
                set_vexpand: true,
                #[watch]
                set_visible: model.empty_reason.is_none(),

                gtk::Grid {
                    set_hexpand: true,
                    set_vexpand: true,

                    #[local_ref]
                    attach[0, 0, 1, 1] = canvas_widget -> GroupsOverviewCanvas {
                        set_hexpand: true,
                        set_vexpand: true,
                    },

                    #[name(vscrollbar)]
                    attach[1, 0, 1, 1] = &gtk::Scrollbar {
                        set_orientation: gtk::Orientation::Vertical,
                        set_vexpand: true,
                    },

                    #[name(hscrollbar)]
                    attach[0, 1, 1, 1] = &gtk::Scrollbar {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_hexpand: true,
                    },
                },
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

                        gtk::Button {
                            add_css_class: "suggested-action",
                            set_halign: gtk::Align::Center,
                            set_margin_top: 10,
                            #[watch]
                            set_visible: model.empty_reason == Some(EmptyReason::NoGroupLists),
                            connect_clicked => DisplayInput::AddGroupListClicked,
                            adw::ButtonContent {
                                set_icon_name: "list-add-symbolic",
                                set_label: "Ajouter une liste de groupes",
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
        let canvas = GroupsOverviewCanvas::new();
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_cell_clicked(move |student_id, group_list_id, rect| {
                input_sender.emit(DisplayInput::CellClicked(student_id, group_list_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_header_clicked(move |group_list_id, rect| {
                input_sender.emit(DisplayInput::HeaderClicked(group_list_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_corner_header_clicked(move |rect| {
                input_sender.emit(DisplayInput::CornerHeaderClicked(rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_row_header_clicked(move |student_id, rect| {
                input_sender.emit(DisplayInput::RowHeaderClicked(student_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_scrolled(move || {
                input_sender.emit(DisplayInput::CanvasScrolled);
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_zoom_changed(move |zoom| {
                input_sender.emit(DisplayInput::CanvasZoomChanged(zoom));
            });
        }

        let popover = student_group_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                student_group_popover::PopoverOutput::SelectGroup(
                    student_id,
                    group_list_id,
                    chosen,
                ) => DisplayInput::PopoverSelectGroup(student_id, group_list_id, chosen),
                student_group_popover::PopoverOutput::Closed => {
                    DisplayInput::PopoverClosed(PopoverKind::Cell)
                }
            });

        let header_popover = group_list_header_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                HeaderPopoverOutput::OpenAssociations => {
                    DisplayInput::HeaderPopoverOpenAssociations
                }
                HeaderPopoverOutput::OpenTab(id) => DisplayInput::HeaderPopoverOpenTab(id),
                HeaderPopoverOutput::Edit(id) => DisplayInput::HeaderPopoverEdit(id),
                HeaderPopoverOutput::Duplicate(id) => DisplayInput::HeaderPopoverDuplicate(id),
                HeaderPopoverOutput::Clear(id) => DisplayInput::HeaderPopoverClear(id),
                HeaderPopoverOutput::Delete(id) => DisplayInput::HeaderPopoverDelete(id),
                HeaderPopoverOutput::Closed => DisplayInput::PopoverClosed(PopoverKind::ColHeader),
            });

        let students_header_popover = students_header_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                students_header_popover::PopoverOutput::AddStudent => {
                    DisplayInput::StudentsHeaderAddStudent
                }
                students_header_popover::PopoverOutput::OpenImportPanel => {
                    DisplayInput::StudentsHeaderOpenImport
                }
                students_header_popover::PopoverOutput::Closed => {
                    DisplayInput::PopoverClosed(PopoverKind::CornerHeader)
                }
            });

        let student_row_popover =
            student_popover::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    student_popover::PopoverOutput::SetPeriodPresence(st, period, present) => {
                        DisplayInput::StudentRowSetPeriodPresence(st, period, present)
                    }
                    student_popover::PopoverOutput::Edit(st) => DisplayInput::StudentRowEdit(st),
                    student_popover::PopoverOutput::Delete(st) => {
                        DisplayInput::StudentRowDelete(st)
                    }
                    student_popover::PopoverOutput::Closed => {
                        DisplayInput::PopoverClosed(PopoverKind::RowHeader)
                    }
                });

        let model = Display {
            params: Parameters::default(),
            colloscope: Colloscope::default(),
            display_config: DisplayConfig::default(),
            empty_reason: Some(EmptyReason::NoGroupLists),
            overview_model: OverviewModel::default(),
            canvas,
            popover,
            header_popover,
            students_header_popover,
            student_row_popover,
            open_popover: None,
            dismissed_target_on_press: None,
        };

        let canvas_widget = &model.canvas;
        let widgets = view_output!();

        let hadj = model.canvas.hadjustment();
        let vadj = model.canvas.vadjustment();
        widgets.hscrollbar.set_adjustment(Some(&hadj));
        widgets.vscrollbar.set_adjustment(Some(&vadj));

        {
            let canvas_weak = model.canvas.downgrade();
            crate::editor::canvas_zoom::bind_scrollbar_auto_visibility(
                &hadj,
                &widgets.hscrollbar,
                move || {
                    canvas_weak
                        .upgrade()
                        .map_or(crate::editor::canvas_zoom::DEFAULT_ZOOM, |c| c.zoom())
                },
            );
        }
        {
            let canvas_weak = model.canvas.downgrade();
            crate::editor::canvas_zoom::bind_scrollbar_auto_visibility(
                &vadj,
                &widgets.vscrollbar,
                move || {
                    canvas_weak
                        .upgrade()
                        .map_or(crate::editor::canvas_zoom::DEFAULT_ZOOM, |c| c.zoom())
                },
            );
        }

        let popover_widget = model.popover.widget().clone();
        let header_popover_widget = model.header_popover.widget().clone();
        let students_header_widget = model.students_header_popover.widget().clone();
        let student_row_widget = model.student_row_popover.widget().clone();
        popover_widget.set_parent(&model.canvas);
        header_popover_widget.set_parent(&model.canvas);
        students_header_widget.set_parent(&model.canvas);
        student_row_widget.set_parent(&model.canvas);

        let popover_weaks = vec![
            popover_widget.upcast_ref::<gtk::Widget>().downgrade(),
            header_popover_widget
                .upcast_ref::<gtk::Widget>()
                .downgrade(),
            students_header_widget
                .upcast_ref::<gtk::Widget>()
                .downgrade(),
            student_row_widget.upcast_ref::<gtk::Widget>().downgrade(),
        ];

        model.canvas.connect_destroy(move |_| {
            popover_widget.unparent();
            header_popover_widget.unparent();
            students_header_widget.unparent();
            student_row_widget.unparent();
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
            DisplayInput::Update(params, colloscope, display_config) => {
                self.params = params;
                self.colloscope = colloscope;
                self.display_config = display_config;

                self.overview_model = OverviewModel::from_document(
                    &self.params,
                    &self.colloscope,
                    &self.display_config,
                );
                self.empty_reason = if self.overview_model.columns.is_empty() {
                    Some(EmptyReason::NoGroupLists)
                } else if self.overview_model.rows.is_empty() {
                    Some(EmptyReason::NoStudents)
                } else {
                    None
                };

                self.canvas.set_model(self.overview_model.clone());
                if self.empty_reason.is_some() {
                    self.close_open_popover();
                } else {
                    self.sync_open_popover();
                }
                self.canvas.set_open_target(self.open_popover);
            }
            DisplayInput::SetFrozen(frozen) => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                self.canvas.set_frozen(frozen);
            }
            DisplayInput::SetZoom(zoom) => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                self.canvas.set_zoom(zoom);
            }
            DisplayInput::CellClicked(student_id, group_list_id, pointing_to) => {
                let target = OverviewPopoverTarget::Cell(student_id, group_list_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_cell(student_id, group_list_id, pointing_to);
            }
            DisplayInput::HeaderClicked(group_list_id, pointing_to) => {
                let target = OverviewPopoverTarget::ColHeader(group_list_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_header(group_list_id, pointing_to);
            }
            DisplayInput::CornerHeaderClicked(pointing_to) => {
                let target = OverviewPopoverTarget::CornerHeader;
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_corner_header(pointing_to);
            }
            DisplayInput::RowHeaderClicked(student_id, pointing_to) => {
                let target = OverviewPopoverTarget::RowHeader(student_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_row_header(student_id, pointing_to);
            }
            DisplayInput::CanvasScrolled => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
            }
            DisplayInput::CanvasZoomChanged(zoom) => {
                sender.output(DisplayOutput::ZoomChanged(zoom)).unwrap();
            }
            DisplayInput::WindowPressedOutsidePopover => {
                self.dismissed_target_on_press = self.close_open_popover();
            }
            DisplayInput::DismissPopover => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
            }
            DisplayInput::PopoverSelectGroup(student_id, group_list_id, chosen) => {
                let mut groups_for_students =
                    group_list_placements(&self.params, &self.colloscope, group_list_id);
                if groups_for_students.get(&student_id).copied() == chosen {
                    return;
                }
                match chosen {
                    Some(group) => {
                        groups_for_students.insert(student_id, group);
                    }
                    None => {
                        groups_for_students.remove(&student_id);
                    }
                }
                if let Some(edit) =
                    build_group_list_edit(&self.params, group_list_id, groups_for_students)
                {
                    sender.output(DisplayOutput::UpdateGroupList(edit)).unwrap();
                }
            }
            DisplayInput::HeaderPopoverOpenAssociations => {
                sender.output(DisplayOutput::OpenAssociations).unwrap();
            }
            DisplayInput::HeaderPopoverOpenTab(group_list_id) => {
                sender
                    .output(DisplayOutput::OpenGroupList(group_list_id))
                    .unwrap();
            }
            DisplayInput::HeaderPopoverEdit(group_list_id) => {
                sender
                    .output(DisplayOutput::EditGroupList(group_list_id))
                    .unwrap();
            }
            DisplayInput::HeaderPopoverDuplicate(group_list_id) => {
                sender
                    .output(DisplayOutput::DuplicateGroupList(group_list_id))
                    .unwrap();
            }
            DisplayInput::HeaderPopoverClear(group_list_id) => {
                sender
                    .output(DisplayOutput::ClearGroupList(group_list_id))
                    .unwrap();
            }
            DisplayInput::HeaderPopoverDelete(group_list_id) => {
                sender
                    .output(DisplayOutput::DeleteGroupList(group_list_id))
                    .unwrap();
            }
            DisplayInput::StudentsHeaderAddStudent => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::AddStudent))
                    .unwrap();
            }
            DisplayInput::StudentsHeaderOpenImport => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                sender.output(DisplayOutput::OpenImportPanel).unwrap();
            }
            DisplayInput::StudentRowSetPeriodPresence(student_id, period_id, present) => {
                if let Some(op) = colloscope_students::build_student_period_presence_op(
                    &self.params,
                    student_id,
                    period_id,
                    present,
                ) {
                    sender.output(DisplayOutput::UpdateOp(op)).unwrap();
                }
            }
            DisplayInput::StudentRowEdit(student_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::EditStudent(
                        student_id,
                    )))
                    .unwrap();
            }
            DisplayInput::StudentRowDelete(student_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Students(
                        StudentsUpdateOp::DeleteStudent(student_id),
                    )))
                    .unwrap();
            }
            DisplayInput::AddGroupListClicked => {
                sender.output(DisplayOutput::AddGroupList).unwrap();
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
            Some(EmptyReason::NoStudents) => "Aucun élève enregistré",
            Some(EmptyReason::NoGroupLists) => "Aucune liste de groupes définie",
            None => "",
        }
    }

    fn empty_description(&self) -> &'static str {
        match self.empty_reason {
            Some(EmptyReason::NoStudents) => {
                "Ajoutez des élèves dans le panneau « Élèves » pour répartir les groupes."
            }
            Some(EmptyReason::NoGroupLists) => {
                "Créez une liste de groupes pour répartir les élèves."
            }
            None => "",
        }
    }

    fn build_popover_sync_data(
        &self,
        student_id: StudentId,
        group_list_id: GroupListId,
    ) -> Option<PopoverSyncData> {
        let student = self.params.students.student_map.get(&student_id)?;
        let group_list = self.params.group_lists.group_list_map.get(&group_list_id)?;
        let placements = group_list_placements(&self.params, &self.colloscope, group_list_id);
        let selected_group = placements.get(&student_id).copied();
        let is_associated = self
            .params
            .group_lists
            .subjects_associations
            .iter()
            .any(|(_, &gl_id)| gl_id == group_list_id);
        let is_concerned = self
            .params
            .concerned_students_for_group_list(group_list_id)
            .contains(&student_id);
        if !is_concerned && selected_group.is_none() {
            return None;
        }

        let mut members_by_group: BTreeMap<u32, Vec<(String, String, StudentId)>> = BTreeMap::new();
        for (&other_id, &group_idx) in &placements {
            if other_id == student_id {
                continue;
            }
            if let Some(other) = self.params.students.student_map.get(&other_id) {
                members_by_group.entry(group_idx).or_default().push((
                    other.desc.surname.clone(),
                    other.desc.firstname.clone(),
                    other_id,
                ));
            }
        }
        for members in members_by_group.values_mut() {
            members.sort();
        }

        let group_names = &group_list.params().group_names;
        let groups: Vec<PopoverGroupOption> = (0..group_names.len() as u32)
            .map(|group_index| {
                let other_students = members_by_group
                    .remove(&group_index)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(surname, firstname, _)| format!("{firstname} {surname}"))
                    .collect();
                PopoverGroupOption {
                    group_index,
                    title: format_group_full_label(group_names, group_index),
                    other_students,
                }
            })
            .collect();

        let subtitle = if is_concerned {
            group_list.params().name.clone()
        } else if !is_associated {
            format!("{} · Aucune matière associée", group_list.params().name)
        } else {
            format!(
                "{} · Élève non inscrit dans les matières associées",
                group_list.params().name
            )
        };

        Some(PopoverSyncData {
            title: format!("{} {}", student.desc.firstname, student.desc.surname),
            subtitle,
            groups,
            selected_group,
        })
    }

    fn open_popover_for_cell(
        &mut self,
        student_id: StudentId,
        group_list_id: GroupListId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync) = self.build_popover_sync_data(student_id, group_list_id) else {
            self.close_open_popover();
            return;
        };

        if self
            .open_popover
            .is_some_and(|t| t.kind() != PopoverKind::Cell)
        {
            self.close_open_popover();
        }
        self.open_popover = Some(OverviewPopoverTarget::Cell(student_id, group_list_id));
        self.canvas.set_open_target(self.open_popover);
        self.popover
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

    fn open_popover_for_header(
        &mut self,
        group_list_id: GroupListId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(summary) = build_group_list_summary(&self.params, &self.colloscope, group_list_id)
        else {
            self.close_open_popover();
            return;
        };
        if self
            .open_popover
            .is_some_and(|t| t.kind() != PopoverKind::ColHeader)
        {
            self.close_open_popover();
        }
        self.open_popover = Some(OverviewPopoverTarget::ColHeader(group_list_id));
        self.canvas.set_open_target(self.open_popover);
        self.header_popover
            .sender()
            .send(HeaderPopoverInput::Open(HeaderPopoverOpenData {
                group_list_id,
                summary,
                pointing_to,
            }))
            .unwrap();
    }

    fn open_popover_for_corner_header(&mut self, pointing_to: gtk::gdk::Rectangle) {
        if self
            .open_popover
            .is_some_and(|t| t.kind() != PopoverKind::CornerHeader)
        {
            self.close_open_popover();
        }
        self.open_popover = Some(OverviewPopoverTarget::CornerHeader);
        self.canvas.set_open_target(self.open_popover);
        self.students_header_popover
            .sender()
            .send(students_header_popover::PopoverInput::Open(
                students_header_popover::PopoverOpenData {
                    summary: colloscope_students::students_header_summary(&self.params),
                    pointing_to,
                },
            ))
            .unwrap();
    }

    fn open_popover_for_row_header(
        &mut self,
        student_id: StudentId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync) =
            colloscope_students::build_student_popover_sync_data(&self.params, student_id)
        else {
            self.close_open_popover();
            return;
        };
        if self
            .open_popover
            .is_some_and(|t| t.kind() != PopoverKind::RowHeader)
        {
            self.close_open_popover();
        }
        self.open_popover = Some(OverviewPopoverTarget::RowHeader(student_id));
        self.canvas.set_open_target(self.open_popover);
        self.student_row_popover
            .sender()
            .send(student_popover::PopoverInput::Open(
                student_popover::PopoverOpenData {
                    student_id,
                    full_name: sync.full_name,
                    email: sync.email,
                    tel: sync.tel,
                    periods: sync.periods,
                    pointing_to,
                },
            ))
            .unwrap();
    }

    fn sync_open_popover(&mut self) {
        let Some(target) = self.open_popover else {
            return;
        };
        match target {
            OverviewPopoverTarget::Cell(student_id, group_list_id) => {
                if let Some(sync) = self.build_popover_sync_data(student_id, group_list_id) {
                    self.popover
                        .sender()
                        .send(PopoverInput::Sync(sync))
                        .unwrap();
                } else {
                    self.close_open_popover();
                }
            }
            OverviewPopoverTarget::ColHeader(group_list_id) => {
                if let Some(summary) =
                    build_group_list_summary(&self.params, &self.colloscope, group_list_id)
                {
                    self.header_popover
                        .sender()
                        .send(HeaderPopoverInput::Sync(HeaderPopoverSyncData { summary }))
                        .unwrap();
                } else {
                    self.close_open_popover();
                }
            }
            OverviewPopoverTarget::CornerHeader => {
                self.students_header_popover
                    .sender()
                    .send(students_header_popover::PopoverInput::Sync(
                        students_header_popover::PopoverSyncData {
                            summary: colloscope_students::students_header_summary(&self.params),
                        },
                    ))
                    .unwrap();
            }
            OverviewPopoverTarget::RowHeader(student_id) => {
                if let Some(sync) =
                    colloscope_students::build_student_popover_sync_data(&self.params, student_id)
                {
                    self.student_row_popover
                        .sender()
                        .send(student_popover::PopoverInput::Sync(sync))
                        .unwrap();
                } else {
                    self.close_open_popover();
                }
            }
        }
    }

    fn close_open_popover(&mut self) -> Option<OverviewPopoverTarget> {
        let prev = self.open_popover.take()?;
        self.canvas.set_open_target(None);
        match prev {
            OverviewPopoverTarget::Cell(_, _) => {
                self.popover.sender().send(PopoverInput::Close).unwrap();
            }
            OverviewPopoverTarget::ColHeader(_) => {
                self.header_popover
                    .sender()
                    .send(HeaderPopoverInput::Close)
                    .unwrap();
            }
            OverviewPopoverTarget::CornerHeader => {
                self.students_header_popover
                    .sender()
                    .send(students_header_popover::PopoverInput::Close)
                    .unwrap();
            }
            OverviewPopoverTarget::RowHeader(_) => {
                self.student_row_popover
                    .sender()
                    .send(student_popover::PopoverInput::Close)
                    .unwrap();
            }
        }
        Some(prev)
    }
}
