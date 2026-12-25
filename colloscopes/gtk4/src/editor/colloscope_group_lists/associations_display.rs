use std::cell::Cell;
use std::collections::BTreeSet;

use gtk::prelude::{
    BoxExt, ButtonExt, Cast, CastNone, EventControllerExt, GestureSingleExt, GridExt, GtkWindowExt,
    ObjectExt, OrientableExt, WidgetExt,
};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::{GeneralPlanningUpdateOp, GroupListsUpdateOp, SubjectsUpdateOp, UpdateOp};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::display_config::DisplayConfig;
use collomatique_state_colloscopes::{GroupListId, PeriodId, SubjectId};

use crate::editor::colloscope::{
    SubjectPeriodItem, build_subjects_list_popover_sync_data, subjects_list,
    visible_subject_move_targets,
};
use crate::editor::duplicate_period_dialog;
use crate::editor::entity_dialogs::DirectEditRequest;

use super::association_cell_popover::{
    self, PopoverInput, PopoverOpenData, PopoverOutput, PopoverSyncData,
};
use super::association_period_popover::{
    self, PeriodPopoverInput, PeriodPopoverOpenData, PeriodPopoverOutput, PeriodPopoverSyncData,
};
use super::association_subject_popover::{
    self, SubjectPopoverInput, SubjectPopoverOpenData, SubjectPopoverOutput, SubjectPopoverSyncData,
};
use super::associations_canvas::{AssociationsCanvas, AssociationsPopoverTarget};
use super::associations_model::{AssociationCellState, AssociationsModel};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverKind {
    Cell,
    Subject,
    Period,
    SubjectsList,
}

impl AssociationsPopoverTarget {
    fn kind(self) -> PopoverKind {
        match self {
            Self::Cell(_, _) => PopoverKind::Cell,
            Self::RowHeader(_) => PopoverKind::Subject,
            Self::ColHeader(_) => PopoverKind::Period,
            Self::CornerHeader => PopoverKind::SubjectsList,
        }
    }
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum DisplayInput {
    Update(Parameters, DisplayConfig),
    SetFrozen(bool),
    SetZoom(f64),
    CellClicked(SubjectId, PeriodId, gtk::gdk::Rectangle),
    RowHeaderClicked(SubjectId, gtk::gdk::Rectangle),
    ColHeaderClicked(PeriodId, gtk::gdk::Rectangle),
    CornerHeaderClicked(gtk::gdk::Rectangle),
    CanvasScrolled,
    CanvasZoomChanged(f64),
    WindowPressedOutsidePopover,
    DismissPopover,
    PopoverSelectCell(SubjectId, PeriodId, Option<GroupListId>),
    SubjectPopoverSetPeriodStatus(SubjectId, PeriodId, bool),
    SubjectPopoverApplyAll(SubjectId, Option<GroupListId>),
    SubjectPopoverEdit(SubjectId),
    SubjectPopoverMoveUp(SubjectId),
    SubjectPopoverMoveDown(SubjectId),
    SubjectPopoverDelete(SubjectId),
    PeriodPopoverMergeWithPrevious(PeriodId),
    PeriodPopoverCut(PeriodId),
    PeriodPopoverEditDuration(PeriodId),
    PeriodPopoverDuplicate(PeriodId),
    PeriodPopoverClear(PeriodId),
    PeriodPopoverConfigurePeriods,
    PeriodPopoverDelete(PeriodId),
    DuplicatePeriodAccepted(PeriodId, BTreeSet<PeriodId>),
    PresentParent,
    SubjectsListEditSubject(SubjectId),
    SubjectsListMoveSubjectUp(SubjectId),
    SubjectsListMoveSubjectDown(SubjectId),
    SubjectsListDeleteSubject(SubjectId),
    SubjectsListAddSubject,
    SubjectsListConfigureSubjects,
    AddGroupListClicked,
    PopoverClosed(PopoverKind),
}

#[derive(Debug)]
pub enum DisplayOutput {
    UpdateGroupListsOp(GroupListsUpdateOp),
    UpdateOp(UpdateOp),
    DirectEdit(DirectEditRequest),
    AddGroupList,
    OpenSubjects,
    OpenGeneralPlanning,
    PresentParent,
    ZoomChanged(f64),
}

#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EmptyReason {
    NoPeriods,
    NoSubjects,
    NoGroupLists,
}

pub struct Display {
    params: Parameters,
    display_config: DisplayConfig,
    empty_reason: Option<EmptyReason>,
    associations_model: AssociationsModel,
    canvas: AssociationsCanvas,
    cell_popover: Controller<association_cell_popover::Popover>,
    subject_popover: Controller<association_subject_popover::Popover>,
    period_popover: Controller<association_period_popover::Popover>,
    subjects_list_popover: Controller<subjects_list::Popover>,
    duplicate_period_dialog: Controller<duplicate_period_dialog::Dialog>,
    open_popover: Option<AssociationsPopoverTarget>,
    dismissed_target_on_press: Option<AssociationsPopoverTarget>,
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
                    attach[0, 0, 1, 1] = canvas_widget -> AssociationsCanvas {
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
        let canvas = AssociationsCanvas::new();
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_cell_clicked(move |subject_id, period_id, rect| {
                input_sender.emit(DisplayInput::CellClicked(subject_id, period_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_row_header_clicked(move |subject_id, rect| {
                input_sender.emit(DisplayInput::RowHeaderClicked(subject_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_col_header_clicked(move |period_id, rect| {
                input_sender.emit(DisplayInput::ColHeaderClicked(period_id, rect));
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

        let cell_popover = association_cell_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                PopoverOutput::Select(subject_id, period_id, chosen) => {
                    DisplayInput::PopoverSelectCell(subject_id, period_id, chosen)
                }
                PopoverOutput::Closed => DisplayInput::PopoverClosed(PopoverKind::Cell),
            });

        let subject_popover = association_subject_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                SubjectPopoverOutput::SetPeriodStatus(subject_id, period_id, active) => {
                    DisplayInput::SubjectPopoverSetPeriodStatus(subject_id, period_id, active)
                }
                SubjectPopoverOutput::ApplyAllPeriods(subject_id, chosen) => {
                    DisplayInput::SubjectPopoverApplyAll(subject_id, chosen)
                }
                SubjectPopoverOutput::Edit(subject_id) => {
                    DisplayInput::SubjectPopoverEdit(subject_id)
                }
                SubjectPopoverOutput::MoveUp(subject_id) => {
                    DisplayInput::SubjectPopoverMoveUp(subject_id)
                }
                SubjectPopoverOutput::MoveDown(subject_id) => {
                    DisplayInput::SubjectPopoverMoveDown(subject_id)
                }
                SubjectPopoverOutput::Delete(subject_id) => {
                    DisplayInput::SubjectPopoverDelete(subject_id)
                }
                SubjectPopoverOutput::Closed => DisplayInput::PopoverClosed(PopoverKind::Subject),
            });

        let period_popover = association_period_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                PeriodPopoverOutput::MergeWithPrevious(period_id) => {
                    DisplayInput::PeriodPopoverMergeWithPrevious(period_id)
                }
                PeriodPopoverOutput::Cut(period_id) => DisplayInput::PeriodPopoverCut(period_id),
                PeriodPopoverOutput::EditDuration(period_id) => {
                    DisplayInput::PeriodPopoverEditDuration(period_id)
                }
                PeriodPopoverOutput::Duplicate(period_id) => {
                    DisplayInput::PeriodPopoverDuplicate(period_id)
                }
                PeriodPopoverOutput::Clear(period_id) => {
                    DisplayInput::PeriodPopoverClear(period_id)
                }
                PeriodPopoverOutput::ConfigurePeriods => {
                    DisplayInput::PeriodPopoverConfigurePeriods
                }
                PeriodPopoverOutput::Delete(period_id) => {
                    DisplayInput::PeriodPopoverDelete(period_id)
                }
                PeriodPopoverOutput::Closed => DisplayInput::PopoverClosed(PopoverKind::Period),
            });

        let subjects_list_popover =
            subjects_list::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    subjects_list::PopoverOutput::EditSubject(subject_id) => {
                        DisplayInput::SubjectsListEditSubject(subject_id)
                    }
                    subjects_list::PopoverOutput::MoveSubjectUp(subject_id) => {
                        DisplayInput::SubjectsListMoveSubjectUp(subject_id)
                    }
                    subjects_list::PopoverOutput::MoveSubjectDown(subject_id) => {
                        DisplayInput::SubjectsListMoveSubjectDown(subject_id)
                    }
                    subjects_list::PopoverOutput::DeleteSubject(subject_id) => {
                        DisplayInput::SubjectsListDeleteSubject(subject_id)
                    }
                    subjects_list::PopoverOutput::AddSubject => {
                        DisplayInput::SubjectsListAddSubject
                    }
                    subjects_list::PopoverOutput::ConfigureSubjects => {
                        DisplayInput::SubjectsListConfigureSubjects
                    }
                    subjects_list::PopoverOutput::Closed => {
                        DisplayInput::PopoverClosed(PopoverKind::SubjectsList)
                    }
                });

        let duplicate_period_dialog = duplicate_period_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                duplicate_period_dialog::DialogOutput::Accepted(source_id, targets) => {
                    DisplayInput::DuplicatePeriodAccepted(source_id, targets)
                }
                duplicate_period_dialog::DialogOutput::PresentParent => DisplayInput::PresentParent,
            });

        let model = Display {
            params: Parameters::default(),
            display_config: DisplayConfig::default(),
            empty_reason: Some(EmptyReason::NoPeriods),
            associations_model: AssociationsModel::default(),
            canvas,
            cell_popover,
            subject_popover,
            period_popover,
            subjects_list_popover,
            duplicate_period_dialog,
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

        let cell_popover_widget = model.cell_popover.widget().clone();
        let subject_popover_widget = model.subject_popover.widget().clone();
        let period_popover_widget = model.period_popover.widget().clone();
        let subjects_list_popover_widget = model.subjects_list_popover.widget().clone();
        cell_popover_widget.set_parent(&model.canvas);
        subject_popover_widget.set_parent(&model.canvas);
        period_popover_widget.set_parent(&model.canvas);
        subjects_list_popover_widget.set_parent(&model.canvas);

        let popover_weaks = vec![
            cell_popover_widget.upcast_ref::<gtk::Widget>().downgrade(),
            subject_popover_widget
                .upcast_ref::<gtk::Widget>()
                .downgrade(),
            period_popover_widget
                .upcast_ref::<gtk::Widget>()
                .downgrade(),
            subjects_list_popover_widget
                .upcast_ref::<gtk::Widget>()
                .downgrade(),
        ];

        model.canvas.connect_destroy(move |_| {
            cell_popover_widget.unparent();
            subject_popover_widget.unparent();
            period_popover_widget.unparent();
            subjects_list_popover_widget.unparent();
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
            DisplayInput::Update(params, display_config) => {
                self.params = params;
                self.display_config = display_config;

                self.associations_model =
                    AssociationsModel::from_document(&self.params, &self.display_config);
                self.empty_reason = if self.associations_model.periods.is_empty() {
                    Some(EmptyReason::NoPeriods)
                } else if self.associations_model.rows.is_empty() {
                    Some(EmptyReason::NoSubjects)
                } else if self.associations_model.group_lists.is_empty() {
                    Some(EmptyReason::NoGroupLists)
                } else {
                    None
                };

                self.canvas.set_model(self.associations_model.clone());
                self.sync_open_popover();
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
            DisplayInput::CellClicked(subject_id, period_id, pointing_to) => {
                let target = AssociationsPopoverTarget::Cell(subject_id, period_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_cell(subject_id, period_id, pointing_to);
            }
            DisplayInput::RowHeaderClicked(subject_id, pointing_to) => {
                let target = AssociationsPopoverTarget::RowHeader(subject_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_row_header(subject_id, pointing_to);
            }
            DisplayInput::ColHeaderClicked(period_id, pointing_to) => {
                let target = AssociationsPopoverTarget::ColHeader(period_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_col_header(period_id, pointing_to);
            }
            DisplayInput::CornerHeaderClicked(pointing_to) => {
                let target = AssociationsPopoverTarget::CornerHeader;
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_corner_header(pointing_to);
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
            DisplayInput::PopoverSelectCell(subject_id, period_id, chosen) => {
                let current = self
                    .params
                    .group_lists
                    .subjects_associations
                    .get(&(period_id, subject_id))
                    .copied();
                if current == chosen {
                    return;
                }
                sender
                    .output(DisplayOutput::UpdateGroupListsOp(
                        GroupListsUpdateOp::AssignGroupListToSubject(period_id, subject_id, chosen),
                    ))
                    .unwrap();
            }
            DisplayInput::SubjectPopoverSetPeriodStatus(subject_id, period_id, active) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                        SubjectsUpdateOp::UpdatePeriodStatus(subject_id, period_id, active),
                    )))
                    .unwrap();
            }
            DisplayInput::SubjectPopoverApplyAll(subject_id, chosen) => {
                if self
                    .associations_model
                    .find_row(subject_id)
                    .and_then(|r| self.associations_model.rows.get(r))
                    .is_some_and(|row| row.all_active_periods_match(chosen))
                {
                    return;
                }
                sender
                    .output(DisplayOutput::UpdateGroupListsOp(
                        GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(subject_id, chosen),
                    ))
                    .unwrap();
            }
            DisplayInput::SubjectPopoverEdit(subject_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::EditSubject(
                        subject_id,
                    )))
                    .unwrap();
            }
            DisplayInput::SubjectPopoverMoveUp(subject_id) => {
                if let Some(target_pos) =
                    visible_subject_move_targets(&self.params.subjects, subject_id).0
                {
                    sender
                        .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                            SubjectsUpdateOp::ChangeSubjectPosition(subject_id, target_pos),
                        )))
                        .unwrap();
                }
            }
            DisplayInput::SubjectPopoverMoveDown(subject_id) => {
                if let Some(target_pos) =
                    visible_subject_move_targets(&self.params.subjects, subject_id).1
                {
                    sender
                        .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                            SubjectsUpdateOp::ChangeSubjectPosition(subject_id, target_pos),
                        )))
                        .unwrap();
                }
            }
            DisplayInput::SubjectPopoverDelete(subject_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                        SubjectsUpdateOp::DeleteSubject(subject_id),
                    )))
                    .unwrap();
            }
            DisplayInput::PeriodPopoverMergeWithPrevious(period_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::GeneralPlanning(
                        GeneralPlanningUpdateOp::MergeWithPreviousPeriod(period_id),
                    )))
                    .unwrap();
            }
            DisplayInput::PeriodPopoverCut(period_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::CutPeriod(
                        period_id,
                    )))
                    .unwrap();
            }
            DisplayInput::PeriodPopoverEditDuration(period_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(
                        DirectEditRequest::EditPeriodDuration(period_id),
                    ))
                    .unwrap();
            }
            DisplayInput::PeriodPopoverDuplicate(source_period_id) => {
                if let Some(data) = self
                    .associations_model
                    .build_duplicate_period_dialog_data(source_period_id)
                {
                    self.duplicate_period_dialog
                        .sender()
                        .send(duplicate_period_dialog::DialogInput::Open(data))
                        .unwrap();
                }
            }
            DisplayInput::DuplicatePeriodAccepted(source_id, targets) => {
                sender
                    .output(DisplayOutput::UpdateGroupListsOp(
                        GroupListsUpdateOp::DuplicatePeriodAssociations(source_id, targets),
                    ))
                    .unwrap();
            }
            DisplayInput::PresentParent => {
                sender.output(DisplayOutput::PresentParent).unwrap();
            }
            DisplayInput::PeriodPopoverClear(period_id) => {
                sender
                    .output(DisplayOutput::UpdateGroupListsOp(
                        GroupListsUpdateOp::ClearPeriodAssociations(period_id),
                    ))
                    .unwrap();
            }
            DisplayInput::PeriodPopoverConfigurePeriods => {
                sender.output(DisplayOutput::OpenGeneralPlanning).unwrap();
            }
            DisplayInput::PeriodPopoverDelete(period_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::GeneralPlanning(
                        GeneralPlanningUpdateOp::DeletePeriodAndWeeks(period_id),
                    )))
                    .unwrap();
            }
            DisplayInput::SubjectsListEditSubject(subject_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::EditSubject(
                        subject_id,
                    )))
                    .unwrap();
            }
            DisplayInput::SubjectsListMoveSubjectUp(subject_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                        SubjectsUpdateOp::MoveSubjectUp(subject_id),
                    )))
                    .unwrap();
            }
            DisplayInput::SubjectsListMoveSubjectDown(subject_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                        SubjectsUpdateOp::MoveSubjectDown(subject_id),
                    )))
                    .unwrap();
            }
            DisplayInput::SubjectsListDeleteSubject(subject_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                        SubjectsUpdateOp::DeleteSubject(subject_id),
                    )))
                    .unwrap();
            }
            DisplayInput::SubjectsListAddSubject => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::AddSubject))
                    .unwrap();
            }
            DisplayInput::SubjectsListConfigureSubjects => {
                sender.output(DisplayOutput::OpenSubjects).unwrap();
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
            Some(EmptyReason::NoPeriods) => "Aucune période définie",
            Some(EmptyReason::NoSubjects) => "Aucune matière avec colles",
            Some(EmptyReason::NoGroupLists) => "Aucune liste de groupes",
            None => "",
        }
    }

    fn empty_description(&self) -> &'static str {
        match self.empty_reason {
            Some(EmptyReason::NoPeriods) => {
                "Définissez d'abord des périodes dans le colloscope pour associer vos listes de groupes."
            }
            Some(EmptyReason::NoSubjects) => {
                "Ajoutez d'abord une matière avec colles pour associer vos listes de groupes."
            }
            Some(EmptyReason::NoGroupLists) => {
                "Ajoutez une liste de groupes ou utilisez la génération automatique."
            }
            None => "",
        }
    }

    fn build_cell_popover_sync_data(
        &self,
        subject_id: SubjectId,
        period_id: PeriodId,
    ) -> Option<PopoverSyncData> {
        let (row_idx, col_idx) = self.associations_model.find_cell(subject_id, period_id)?;
        let row = self.associations_model.rows.get(row_idx)?;
        let period = self.associations_model.periods.get(col_idx)?;
        let cell = row.cells.get(col_idx)?;
        if matches!(cell, AssociationCellState::Inactive) {
            return None;
        }

        let subtitle = if period.subtitle.is_empty() {
            period.title.clone()
        } else {
            format!("{} · {}", period.title, period.subtitle)
        };

        Some(PopoverSyncData {
            title: row.name.clone(),
            subtitle,
            students_per_group: row.students_per_group_label.clone(),
            group_lists: self.associations_model.group_lists.clone(),
            selected: cell.assigned_group_list(),
        })
    }

    fn build_row_header_popover_sync_data(
        &self,
        subject_id: SubjectId,
    ) -> Option<SubjectPopoverSyncData> {
        let row_idx = self.associations_model.find_row(subject_id)?;
        let row = self.associations_model.rows.get(row_idx)?;
        let subj = self.params.subjects.find_subject(subject_id)?;

        let periods: Vec<SubjectPeriodItem> = self
            .params
            .periods
            .period_ids()
            .enumerate()
            .map(|(idx, period_id)| {
                let rendered = collomatique_ui_text::rendering::render_period(
                    &self.params.periods,
                    &self.params.weeks,
                    period_id,
                )
                .unwrap_or_else(|_| (idx + 1).to_string());
                SubjectPeriodItem {
                    period_id,
                    label: format!("Période {}", idx + 1),
                    tooltip: format!("Période {rendered}"),
                    active: !subj.excluded_periods.contains(&period_id),
                }
            })
            .collect();

        let (up_target, down_target) =
            visible_subject_move_targets(&self.params.subjects, subject_id);

        Some(SubjectPopoverSyncData {
            title: row.name.clone(),
            students_per_group: row.students_per_group_label.clone(),
            summary: row.summary(),
            periods,
            active_period_count: row.active_period_count,
            associated_period_count: row.associated_period_count,
            group_lists: self.associations_model.group_lists.clone(),
            can_move_up: up_target.is_some(),
            can_move_down: down_target.is_some(),
        })
    }

    fn build_period_popover_sync_data(&self, period_id: PeriodId) -> Option<PeriodPopoverSyncData> {
        let col_idx = self.associations_model.find_col(period_id)?;
        let period = self.associations_model.periods.get(col_idx)?;
        let week_count = self
            .params
            .weeks
            .week_count_for_period(period_id)
            .unwrap_or(0);
        Some(PeriodPopoverSyncData {
            title: period.title.clone(),
            subtitle: period.subtitle.clone(),
            summary: period.summary(),
            can_merge: period.index > 0,
            can_cut: week_count >= 2,
            can_duplicate: period.can_duplicate,
            duplicate_tooltip: period.duplicate_tooltip.clone(),
            associated_subject_count: period.associated_subject_count,
        })
    }

    fn open_popover_for_cell(
        &mut self,
        subject_id: SubjectId,
        period_id: PeriodId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync) = self.build_cell_popover_sync_data(subject_id, period_id) else {
            self.close_open_popover();
            return;
        };

        if self
            .open_popover
            .is_some_and(|t| t.kind() != PopoverKind::Cell)
        {
            self.close_open_popover();
        }
        self.open_popover = Some(AssociationsPopoverTarget::Cell(subject_id, period_id));
        self.canvas.set_open_target(self.open_popover);
        self.cell_popover
            .sender()
            .send(PopoverInput::Open(PopoverOpenData {
                subject_id,
                period_id,
                title: sync.title,
                subtitle: sync.subtitle,
                students_per_group: sync.students_per_group,
                group_lists: sync.group_lists,
                selected: sync.selected,
                pointing_to,
            }))
            .unwrap();
    }

    fn open_popover_for_row_header(
        &mut self,
        subject_id: SubjectId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync) = self.build_row_header_popover_sync_data(subject_id) else {
            self.close_open_popover();
            return;
        };

        if self
            .open_popover
            .is_some_and(|t| t.kind() != PopoverKind::Subject)
        {
            self.close_open_popover();
        }
        self.open_popover = Some(AssociationsPopoverTarget::RowHeader(subject_id));
        self.canvas.set_open_target(self.open_popover);
        self.subject_popover
            .sender()
            .send(SubjectPopoverInput::Open(SubjectPopoverOpenData {
                subject_id,
                title: sync.title,
                students_per_group: sync.students_per_group,
                summary: sync.summary,
                periods: sync.periods,
                active_period_count: sync.active_period_count,
                associated_period_count: sync.associated_period_count,
                group_lists: sync.group_lists,
                can_move_up: sync.can_move_up,
                can_move_down: sync.can_move_down,
                pointing_to,
            }))
            .unwrap();
    }

    fn open_popover_for_col_header(
        &mut self,
        period_id: PeriodId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync) = self.build_period_popover_sync_data(period_id) else {
            self.close_open_popover();
            return;
        };

        if self
            .open_popover
            .is_some_and(|t| t.kind() != PopoverKind::Period)
        {
            self.close_open_popover();
        }
        self.open_popover = Some(AssociationsPopoverTarget::ColHeader(period_id));
        self.canvas.set_open_target(self.open_popover);
        self.period_popover
            .sender()
            .send(PeriodPopoverInput::Open(PeriodPopoverOpenData {
                period_id,
                title: sync.title,
                subtitle: sync.subtitle,
                summary: sync.summary,
                can_merge: sync.can_merge,
                can_cut: sync.can_cut,
                can_duplicate: sync.can_duplicate,
                duplicate_tooltip: sync.duplicate_tooltip,
                associated_subject_count: sync.associated_subject_count,
                pointing_to,
            }))
            .unwrap();
    }

    fn open_popover_for_corner_header(&mut self, pointing_to: gtk::gdk::Rectangle) {
        let sync = build_subjects_list_popover_sync_data(&self.params);

        if self
            .open_popover
            .is_some_and(|t| t.kind() != PopoverKind::SubjectsList)
        {
            self.close_open_popover();
        }
        self.open_popover = Some(AssociationsPopoverTarget::CornerHeader);
        self.canvas.set_open_target(self.open_popover);
        self.subjects_list_popover
            .sender()
            .send(subjects_list::PopoverInput::Open(
                subjects_list::PopoverOpenData {
                    subtitle: sync.subtitle,
                    items: sync.items,
                    pointing_to,
                },
            ))
            .unwrap();
    }

    fn sync_open_popover(&mut self) {
        let Some(target) = self.open_popover else {
            return;
        };
        if self.empty_reason.is_some() {
            self.close_open_popover();
            return;
        }
        match target {
            AssociationsPopoverTarget::Cell(subject_id, period_id) => {
                if let Some(sync) = self.build_cell_popover_sync_data(subject_id, period_id) {
                    self.cell_popover
                        .sender()
                        .send(PopoverInput::Sync(sync))
                        .unwrap();
                } else {
                    self.close_open_popover();
                }
            }
            AssociationsPopoverTarget::RowHeader(subject_id) => {
                if let Some(sync) = self.build_row_header_popover_sync_data(subject_id) {
                    self.subject_popover
                        .sender()
                        .send(SubjectPopoverInput::Sync(sync))
                        .unwrap();
                } else {
                    self.close_open_popover();
                }
            }
            AssociationsPopoverTarget::ColHeader(period_id) => {
                if let Some(sync) = self.build_period_popover_sync_data(period_id) {
                    self.period_popover
                        .sender()
                        .send(PeriodPopoverInput::Sync(sync))
                        .unwrap();
                } else {
                    self.close_open_popover();
                }
            }
            AssociationsPopoverTarget::CornerHeader => {
                let sync = build_subjects_list_popover_sync_data(&self.params);
                self.subjects_list_popover
                    .sender()
                    .send(subjects_list::PopoverInput::Sync(sync))
                    .unwrap();
            }
        }
    }

    fn close_open_popover(&mut self) -> Option<AssociationsPopoverTarget> {
        let prev = self.open_popover.take()?;
        self.canvas.set_open_target(None);
        match prev.kind() {
            PopoverKind::Cell => {
                self.cell_popover
                    .sender()
                    .send(PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::Subject => {
                self.subject_popover
                    .sender()
                    .send(SubjectPopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::Period => {
                self.period_popover
                    .sender()
                    .send(PeriodPopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::SubjectsList => {
                self.subjects_list_popover
                    .sender()
                    .send(subjects_list::PopoverInput::Close)
                    .unwrap();
            }
        }
        Some(prev)
    }
}
