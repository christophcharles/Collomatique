use gtk::prelude::{
    AdjustmentExt, BoxExt, Cast, CastNone, EventControllerExt, GestureSingleExt, GridExt,
    GtkWindowExt, ObjectExt, OrientableExt, WidgetExt,
};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use collomatique_ops::{
    ColloscopeUpdateOp, DisplayConfigUpdateOp, GeneralPlanningUpdateOp, SlotsUpdateOp,
    TeachersUpdateOp, UpdateOp,
};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::display_config::{Color, DisplayConfig};
use collomatique_state_colloscopes::{
    GroupListId, PeriodId, SlotId, SubjectId, TeacherId, TextOrientation, WeekId,
};

use crate::editor::entity_dialogs::DirectEditRequest;

use super::popovers::interrogation::{
    self, PopoverGroupInfo, PopoverInput, PopoverOpenData, PopoverSyncData,
};
use super::popovers::{period, slot, teacher, teachers_list, week};

mod grid_canvas;
mod grid_layout;
mod grid_model;

use grid_canvas::{ColloscopeGridCanvas, OpenPopoverTarget};
pub(super) use grid_model::Rgb;
use grid_model::{GridModel, format_period_duration, format_teachers_summary};

const SCROLLBAR_SHOW_HYSTERESIS_PX: f64 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverKind {
    Interrogation,
    WeekColor,
    Period,
    Teacher,
    Slot,
    TeachersList,
}

impl OpenPopoverTarget {
    fn kind(self) -> PopoverKind {
        match self {
            Self::Cell(_, _) => PopoverKind::Interrogation,
            Self::WeekHeader(_) => PopoverKind::WeekColor,
            Self::PeriodHeader(_) => PopoverKind::Period,
            Self::TeacherCell(_) => PopoverKind::Teacher,
            Self::SlotCell(_) => PopoverKind::Slot,
            Self::TeachersCorner => PopoverKind::TeachersList,
        }
    }
}

#[derive(Debug)]
pub enum DisplayInput {
    Update(Parameters, Colloscope, DisplayConfig),
    SetFrozen(bool),
    CellClicked(SlotId, WeekId, gtk::gdk::Rectangle),
    WeekHeaderClicked(WeekId, gtk::gdk::Rectangle),
    PeriodHeaderClicked(PeriodId, gtk::gdk::Rectangle),
    TeacherCellClicked(SlotId, gtk::gdk::Rectangle),
    SlotCellClicked(SlotId, gtk::gdk::Rectangle),
    TeachersCornerClicked(gtk::gdk::Rectangle),
    CanvasScrolled,
    WindowPressedOutsidePopover,
    DismissPopover,
    PopoverUpdateGroups(SlotId, WeekId, BTreeSet<u32>),
    PopoverSetWeekStatus(WeekId, bool),
    PopoverSetWeekAnnotation(WeekId, Option<non_empty_string::NonEmptyString>),
    PopoverSetWeekColor(WeekId, Option<Color>),
    PopoverEditPeriodDuration(PeriodId),
    PopoverCutPeriod(PeriodId),
    PopoverMergePeriodWithPrevious(PeriodId),
    PopoverDeletePeriod(PeriodId),
    PopoverEditTeacher(TeacherId),
    PopoverDeleteTeacher(TeacherId),
    PopoverAddTeacher,
    PopoverSetSlotOrientation(SlotId, Option<TextOrientation>),
    PopoverEditSlot(SlotId),
    PopoverMoveSlotUp(SlotId),
    PopoverMoveSlotDown(SlotId),
    PopoverDeleteSlot(SlotId),
    PopoverClosed(PopoverKind),
}

#[derive(Debug)]
pub enum DisplayOutput {
    UpdateOp(UpdateOp),
    DirectEdit(DirectEditRequest),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DisplayIssue {
    NoPeriods,
    NoWeeks,
    NoSubjects,
    NoSlots,
}

pub struct Display {
    params: Parameters,
    colloscope: Colloscope,
    display_config: DisplayConfig,

    issue: Option<DisplayIssue>,
    grid_model: GridModel,
    canvas: ColloscopeGridCanvas,
    interrogation_popover: Controller<interrogation::Popover>,
    week_color_popover: Controller<week::Popover>,
    period_popover: Controller<period::Popover>,
    teacher_popover: Controller<teacher::Popover>,
    slot_popover: Controller<slot::Popover>,
    teachers_list_popover: Controller<teachers_list::Popover>,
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

            #[name(grid_card)]
            gtk::Box {
                add_css_class: "card",
                set_overflow: gtk::Overflow::Hidden,
                set_hexpand: true,
                set_vexpand: true,
                #[watch]
                set_visible: model.issue.is_none(),

                gtk::Grid {
                    set_hexpand: true,
                    set_vexpand: true,

                    #[local_ref]
                    attach[0, 0, 1, 1] = canvas_widget -> ColloscopeGridCanvas {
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
                set_maximum_size: 560,
                set_tightening_threshold: 420,
                set_hexpand: true,
                set_vexpand: true,
                set_valign: gtk::Align::Center,
                #[watch]
                set_visible: model.issue.is_some(),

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
                            set_label: model.empty_state_title(),
                        },

                        gtk::Label {
                            add_css_class: "dimmed",
                            set_use_markup: false,
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            #[watch]
                            set_label: model.empty_state_description(),
                        },
                    },
                },
            },
        },
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let canvas = ColloscopeGridCanvas::new();
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_cell_clicked(move |slot_id, week_id, rect| {
                input_sender.emit(DisplayInput::CellClicked(slot_id, week_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_week_header_clicked(move |week_id, rect| {
                input_sender.emit(DisplayInput::WeekHeaderClicked(week_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_period_header_clicked(move |period_id, rect| {
                input_sender.emit(DisplayInput::PeriodHeaderClicked(period_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_teacher_cell_clicked(move |slot_id, rect| {
                input_sender.emit(DisplayInput::TeacherCellClicked(slot_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_slot_cell_clicked(move |slot_id, rect| {
                input_sender.emit(DisplayInput::SlotCellClicked(slot_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_teachers_corner_clicked(move |rect| {
                input_sender.emit(DisplayInput::TeachersCornerClicked(rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_scrolled(move || {
                input_sender.emit(DisplayInput::CanvasScrolled);
            });
        }

        let interrogation_popover =
            interrogation::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    interrogation::PopoverOutput::UpdateGroups(slot_id, week_id, groups) => {
                        DisplayInput::PopoverUpdateGroups(slot_id, week_id, groups)
                    }
                    interrogation::PopoverOutput::Closed => {
                        DisplayInput::PopoverClosed(PopoverKind::Interrogation)
                    }
                });

        let week_color_popover =
            week::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    week::PopoverOutput::SetWeekStatus(week_id, active) => {
                        DisplayInput::PopoverSetWeekStatus(week_id, active)
                    }
                    week::PopoverOutput::SetWeekAnnotation(week_id, annotation) => {
                        DisplayInput::PopoverSetWeekAnnotation(week_id, annotation)
                    }
                    week::PopoverOutput::SetWeekColor(week_id, color) => {
                        DisplayInput::PopoverSetWeekColor(week_id, color)
                    }
                    week::PopoverOutput::Closed => {
                        DisplayInput::PopoverClosed(PopoverKind::WeekColor)
                    }
                });

        let period_popover =
            period::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    period::PopoverOutput::EditDuration(period_id) => {
                        DisplayInput::PopoverEditPeriodDuration(period_id)
                    }
                    period::PopoverOutput::Cut(period_id) => {
                        DisplayInput::PopoverCutPeriod(period_id)
                    }
                    period::PopoverOutput::MergeWithPrevious(period_id) => {
                        DisplayInput::PopoverMergePeriodWithPrevious(period_id)
                    }
                    period::PopoverOutput::Delete(period_id) => {
                        DisplayInput::PopoverDeletePeriod(period_id)
                    }
                    period::PopoverOutput::Closed => {
                        DisplayInput::PopoverClosed(PopoverKind::Period)
                    }
                });

        let teacher_popover = teacher::Popover::builder().launch(()).forward(
            sender.input_sender(),
            |msg| match msg {
                teacher::PopoverOutput::Edit(teacher_id) => {
                    DisplayInput::PopoverEditTeacher(teacher_id)
                }
                teacher::PopoverOutput::Delete(teacher_id) => {
                    DisplayInput::PopoverDeleteTeacher(teacher_id)
                }
                teacher::PopoverOutput::Closed => DisplayInput::PopoverClosed(PopoverKind::Teacher),
            },
        );

        let slot_popover =
            slot::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    slot::PopoverOutput::SetSlotOrientation(slot_id, orientation) => {
                        DisplayInput::PopoverSetSlotOrientation(slot_id, orientation)
                    }
                    slot::PopoverOutput::Edit(slot_id) => DisplayInput::PopoverEditSlot(slot_id),
                    slot::PopoverOutput::MoveUp(slot_id) => {
                        DisplayInput::PopoverMoveSlotUp(slot_id)
                    }
                    slot::PopoverOutput::MoveDown(slot_id) => {
                        DisplayInput::PopoverMoveSlotDown(slot_id)
                    }
                    slot::PopoverOutput::Delete(slot_id) => {
                        DisplayInput::PopoverDeleteSlot(slot_id)
                    }
                    slot::PopoverOutput::Closed => DisplayInput::PopoverClosed(PopoverKind::Slot),
                });

        let teachers_list_popover =
            teachers_list::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    teachers_list::PopoverOutput::EditTeacher(teacher_id) => {
                        DisplayInput::PopoverEditTeacher(teacher_id)
                    }
                    teachers_list::PopoverOutput::DeleteTeacher(teacher_id) => {
                        DisplayInput::PopoverDeleteTeacher(teacher_id)
                    }
                    teachers_list::PopoverOutput::AddTeacher => DisplayInput::PopoverAddTeacher,
                    teachers_list::PopoverOutput::Closed => {
                        DisplayInput::PopoverClosed(PopoverKind::TeachersList)
                    }
                });

        let model = Display {
            params: Parameters::default(),
            colloscope: Colloscope::default(),
            display_config: DisplayConfig::default(),
            issue: None,
            grid_model: GridModel::default(),
            canvas,
            interrogation_popover,
            week_color_popover,
            period_popover,
            teacher_popover,
            slot_popover,
            teachers_list_popover,
            open_popover: None,
            dismissed_target_on_press: None,
        };

        let canvas_widget = &model.canvas;
        let widgets = view_output!();

        let hadj = model.canvas.hadjustment();
        let vadj = model.canvas.vadjustment();
        widgets.hscrollbar.set_adjustment(Some(&hadj));
        widgets.vscrollbar.set_adjustment(Some(&vadj));

        // Hide scrollbars when the table fits inside the viewport, using a
        // small hysteresis band so borderline sizes never oscillate.
        bind_scrollbar_auto_visibility(&hadj, &widgets.hscrollbar);
        bind_scrollbar_auto_visibility(&vadj, &widgets.vscrollbar);

        let interrogation_widget = model.interrogation_popover.widget().clone();
        let week_color_widget = model.week_color_popover.widget().clone();
        let period_widget = model.period_popover.widget().clone();
        let teacher_widget = model.teacher_popover.widget().clone();
        let slot_widget = model.slot_popover.widget().clone();
        let teachers_list_widget = model.teachers_list_popover.widget().clone();
        interrogation_widget.set_parent(&model.canvas);
        week_color_widget.set_parent(&model.canvas);
        period_widget.set_parent(&model.canvas);
        teacher_widget.set_parent(&model.canvas);
        slot_widget.set_parent(&model.canvas);
        teachers_list_widget.set_parent(&model.canvas);

        let popover_weaks: Vec<gtk::glib::WeakRef<gtk::Widget>> = vec![
            interrogation_widget.upcast_ref::<gtk::Widget>().downgrade(),
            week_color_widget.upcast_ref::<gtk::Widget>().downgrade(),
            period_widget.upcast_ref::<gtk::Widget>().downgrade(),
            teacher_widget.upcast_ref::<gtk::Widget>().downgrade(),
            slot_widget.upcast_ref::<gtk::Widget>().downgrade(),
            teachers_list_widget.upcast_ref::<gtk::Widget>().downgrade(),
        ];

        model.canvas.connect_destroy(move |_| {
            interrogation_widget.unparent();
            week_color_widget.unparent();
            period_widget.unparent();
            teacher_widget.unparent();
            slot_widget.unparent();
            teachers_list_widget.unparent();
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

                self.update_display_issue();
                self.grid_model = if self.issue.is_none() {
                    GridModel::from_document(&self.params, &self.colloscope, &self.display_config)
                } else {
                    GridModel::default()
                };
                self.canvas.set_model(self.grid_model.clone());
                self.sync_open_popover();
                self.canvas.set_open_target(self.open_popover);
            }
            DisplayInput::SetFrozen(frozen) => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                self.canvas.set_frozen(frozen);
            }
            DisplayInput::CellClicked(slot_id, week_id, pointing_to) => {
                let target = OpenPopoverTarget::Cell(slot_id, week_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_cell(slot_id, week_id, pointing_to);
            }
            DisplayInput::WeekHeaderClicked(week_id, pointing_to) => {
                let target = OpenPopoverTarget::WeekHeader(week_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_week(week_id, pointing_to);
            }
            DisplayInput::PeriodHeaderClicked(period_id, pointing_to) => {
                let target = OpenPopoverTarget::PeriodHeader(period_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_period(period_id, pointing_to);
            }
            DisplayInput::TeacherCellClicked(slot_id, pointing_to) => {
                let target = OpenPopoverTarget::TeacherCell(slot_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_teacher(slot_id, pointing_to);
            }
            DisplayInput::SlotCellClicked(slot_id, pointing_to) => {
                let target = OpenPopoverTarget::SlotCell(slot_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_slot(slot_id, pointing_to);
            }
            DisplayInput::TeachersCornerClicked(pointing_to) => {
                let target = OpenPopoverTarget::TeachersCorner;
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_teachers_list(pointing_to);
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
            DisplayInput::PopoverUpdateGroups(slot_id, week_id, groups) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Colloscope(
                        ColloscopeUpdateOp::UpdateColloscopeInterrogation(slot_id, week_id, groups),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverSetWeekStatus(week_id, active) => {
                let Some((period_id, week_num)) = self.params.weeks.week_position(week_id) else {
                    return;
                };
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::GeneralPlanning(
                        GeneralPlanningUpdateOp::UpdateWeekStatus(period_id, week_num, active),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverSetWeekAnnotation(week_id, annotation) => {
                let Some((period_id, week_num)) = self.params.weeks.week_position(week_id) else {
                    return;
                };
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::GeneralPlanning(
                        GeneralPlanningUpdateOp::UpdateWeekAnnotation(
                            period_id, week_num, annotation,
                        ),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverSetWeekColor(week_id, color) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::DisplayConfig(
                        DisplayConfigUpdateOp::SetWeekColor(week_id, color),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverEditPeriodDuration(period_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(
                        DirectEditRequest::EditPeriodDuration(period_id),
                    ))
                    .unwrap();
            }
            DisplayInput::PopoverCutPeriod(period_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::CutPeriod(
                        period_id,
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverMergePeriodWithPrevious(period_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::GeneralPlanning(
                        GeneralPlanningUpdateOp::MergeWithPreviousPeriod(period_id),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverDeletePeriod(period_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::GeneralPlanning(
                        GeneralPlanningUpdateOp::DeletePeriodAndWeeks(period_id),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverEditTeacher(teacher_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::EditTeacher(
                        teacher_id,
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverDeleteTeacher(teacher_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Teachers(
                        TeachersUpdateOp::DeleteTeacher(teacher_id),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverAddTeacher => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::AddTeacher))
                    .unwrap();
            }
            DisplayInput::PopoverSetSlotOrientation(slot_id, orientation) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::DisplayConfig(
                        DisplayConfigUpdateOp::SetSlotOrientation(slot_id, orientation),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverEditSlot(slot_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::EditSlot(
                        slot_id,
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverMoveSlotUp(slot_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Slots(
                        SlotsUpdateOp::MoveSlotUp(slot_id),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverMoveSlotDown(slot_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Slots(
                        SlotsUpdateOp::MoveSlotDown(slot_id),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverDeleteSlot(slot_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Slots(
                        SlotsUpdateOp::DeleteSlot(slot_id),
                    )))
                    .unwrap();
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

fn bind_scrollbar_auto_visibility(adj: &gtk::Adjustment, scrollbar: &gtk::Scrollbar) {
    let update = {
        let sb = scrollbar.clone();
        move |a: &gtk::Adjustment| {
            let overflow = a.upper() - a.page_size();
            if sb.is_visible() {
                if overflow <= 0.5 {
                    sb.set_visible(false);
                }
            } else if overflow > SCROLLBAR_SHOW_HYSTERESIS_PX {
                sb.set_visible(true);
            }
        }
    };
    update(adj);
    adj.connect_changed(update);
}

impl Display {
    fn empty_state_title(&self) -> &'static str {
        match self.issue {
            Some(DisplayIssue::NoPeriods) => "Aucune période configurée",
            Some(DisplayIssue::NoWeeks) => "Aucune semaine de colle",
            Some(DisplayIssue::NoSubjects) => "Aucune matière configurée",
            Some(DisplayIssue::NoSlots) => "Aucun créneau de colle",
            None => "",
        }
    }

    fn empty_state_description(&self) -> &'static str {
        match self.issue {
            Some(DisplayIssue::NoPeriods) => {
                "Ajoutez au moins une période dans « Planning général » pour afficher le colloscope."
            }
            Some(DisplayIssue::NoWeeks) => {
                "Activez au moins une semaine avec colles dans « Planning général »."
            }
            Some(DisplayIssue::NoSubjects) => "Ajoutez au moins une matière dans « Matières ».",
            Some(DisplayIssue::NoSlots) => {
                "Définissez des créneaux dans « Créneaux de colles » pour construire le colloscope."
            }
            None => "",
        }
    }

    fn update_display_issue(&mut self) {
        self.issue = if self.params.periods.is_empty() {
            Some(DisplayIssue::NoPeriods)
        } else if self.params.count_weeks() == 0 {
            Some(DisplayIssue::NoWeeks)
        } else if self.params.subjects.ordered_subject_list.is_empty() {
            Some(DisplayIssue::NoSubjects)
        } else if self.params.slots.all_slots().next().is_none() {
            Some(DisplayIssue::NoSlots)
        } else {
            None
        };
    }

    fn build_popover_sync_data(&self, slot_id: SlotId, week_id: WeekId) -> Option<PopoverSyncData> {
        if !self.params.is_interrogation_possible(slot_id, week_id) {
            return None;
        }
        let (period_id, _week_pos) = self.params.weeks.week_position(week_id)?;
        let (subject_id, slot) = self.params.slots.find_slot_with_subject(slot_id)?;
        let group_list_id = self
            .params
            .group_lists
            .subjects_associations
            .get(&(period_id, subject_id))?;
        let groups = build_popover_groups(
            &self.params,
            &self.colloscope,
            period_id,
            subject_id,
            *group_list_id,
        )?;
        let subject = self.params.subjects.find_subject(subject_id)?;
        let teacher = self.params.teachers.teacher_map.get(&slot.teacher_id)?;
        let global_week_pos = self
            .params
            .weeks
            .global_week_position(&self.params.periods, week_id)?;

        let title = match &self.params.periods.first_week {
            Some(first_week) => {
                let monday = first_week
                    .monday()
                    .checked_add_days(chrono::Days::new(7 * (global_week_pos as u64)))
                    .expect("Valid week date");
                format!(
                    "{} · Semaine {} ({})",
                    subject.parameters.name,
                    global_week_pos + 1,
                    monday.format("%d/%m"),
                )
            }
            None => format!(
                "{} · Semaine {}",
                subject.parameters.name,
                global_week_pos + 1,
            ),
        };

        let base_subtitle = format!(
            "{} {} · {}",
            teacher.desc.firstname,
            teacher.desc.surname,
            slot.start_time.capitalize(),
        );
        let subtitle = match self
            .params
            .weeks
            .find_week(week_id)
            .and_then(|w| w.annotation.as_ref().map(|s| s.as_str()))
        {
            Some(annotation) => format!("{base_subtitle} · {annotation}"),
            None => base_subtitle,
        };

        let assigned_groups = self
            .colloscope
            .interrogation(slot_id, week_id)
            .cloned()
            .unwrap_or_default();

        let incompat_violations = self
            .grid_model
            .cell_violations
            .get(&(slot_id, week_id))
            .cloned();

        Some(PopoverSyncData {
            title,
            subtitle,
            groups,
            assigned_groups,
            incompat_violations,
        })
    }

    fn close_popover_kind(&self, kind: PopoverKind) {
        match kind {
            PopoverKind::Interrogation => {
                self.interrogation_popover
                    .sender()
                    .send(PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::WeekColor => {
                self.week_color_popover
                    .sender()
                    .send(week::PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::Period => {
                self.period_popover
                    .sender()
                    .send(period::PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::Teacher => {
                self.teacher_popover
                    .sender()
                    .send(teacher::PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::Slot => {
                self.slot_popover
                    .sender()
                    .send(slot::PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::TeachersList => {
                self.teachers_list_popover
                    .sender()
                    .send(teachers_list::PopoverInput::Close)
                    .unwrap();
            }
        }
    }

    fn close_open_popover(&mut self) -> Option<OpenPopoverTarget> {
        let prev = self.open_popover.take()?;
        self.canvas.set_open_target(None);
        self.close_popover_kind(prev.kind());
        Some(prev)
    }

    fn build_week_popover_sync_data(&self, week_id: WeekId) -> Option<week::PopoverSyncData> {
        let week = self.params.weeks.find_week(week_id)?;
        let global_week_pos = self
            .params
            .weeks
            .global_week_position(&self.params.periods, week_id)?;

        let title = format!("Semaine {}", global_week_pos + 1);
        let subtitle = self.params.periods.first_week.as_ref().map(|first_week| {
            let monday = first_week
                .monday()
                .checked_add_days(chrono::Days::new(7 * (global_week_pos as u64)))
                .expect("Valid week date");
            let sunday = monday
                .checked_add_days(chrono::Days::new(6))
                .expect("Valid week date");
            format!(
                "Du {} au {}",
                monday.format("%d/%m/%Y"),
                sunday.format("%d/%m/%Y"),
            )
        });
        let annotation = week
            .annotation
            .as_ref()
            .map(|a| a.to_string())
            .unwrap_or_default();

        let forced_color = self.display_config.forced_week_color(week_id);
        let effective_color = week::resolve_effective_week_color(
            &self.display_config,
            week_id,
            week.interrogations,
            week.annotation.is_some(),
        );
        let default_swatches = week::build_default_swatches(
            &self.display_config.palette,
            week.interrogations,
            week.annotation.is_some(),
        );
        let custom_swatches =
            week::build_custom_swatches(&self.params, &self.display_config, &default_swatches);

        Some(week::PopoverSyncData {
            title,
            subtitle,
            has_interrogations: week.interrogations,
            annotation,
            forced_color,
            effective_color,
            custom_swatches,
            default_swatches,
        })
    }

    fn build_period_popover_sync_data(
        &self,
        period_id: PeriodId,
    ) -> Option<period::PopoverSyncData> {
        let period_idx = self.grid_model.find_period_idx(period_id)?;
        let period = &self.grid_model.periods[period_idx];
        Some(period::PopoverSyncData {
            title: format!("Période {}", period.period_index + 1),
            date_range: period.date_range.clone(),
            duration_summary: format_period_duration(period.week_count, period.active_week_count),
            can_cut: period.week_count >= 2,
            can_merge: period.period_index > 0,
        })
    }

    fn build_teacher_popover_sync_data(&self, slot_id: SlotId) -> Option<teacher::PopoverSyncData> {
        let slot = self.params.slots.find_slot(slot_id)?;
        let teacher_id = slot.teacher_id;
        let teacher = self.params.teachers.teacher_map.get(&teacher_id)?;

        let name = format!("{} {}", teacher.desc.firstname, teacher.desc.surname);
        let slot_count = self
            .params
            .slots
            .all_slots()
            .filter(|(_, s)| s.teacher_id == teacher_id)
            .count();
        let slots_summary = format_teacher_slot_count(slot_count);
        let taught_subjects: Vec<&str> = self
            .params
            .subjects
            .ordered_subject_list
            .iter()
            .filter(|(sid, _)| teacher.subjects.contains(sid))
            .map(|(_, s)| s.parameters.name.as_str())
            .collect();
        let subjects_summary = format_teacher_subjects(&taught_subjects);
        let email = teacher
            .desc
            .email
            .as_ref()
            .map(|e| format!("E-mail : {}", e.as_str()));
        let tel = teacher
            .desc
            .tel
            .as_ref()
            .map(|t| format!("Téléphone : {}", t.as_str()));

        Some(teacher::PopoverSyncData {
            teacher_id,
            name,
            slots_summary,
            subjects_summary,
            email,
            tel,
        })
    }

    fn build_slot_popover_sync_data(&self, slot_id: SlotId) -> Option<slot::PopoverSyncData> {
        let (subject_id, slot) = self.params.slots.find_slot_with_subject(slot_id)?;
        let subject = self.params.subjects.find_subject(subject_id)?;
        let teacher = self.params.teachers.teacher_map.get(&slot.teacher_id)?;
        let subject_slots = self.params.slots.slots_vec_for_subject(subject_id)?;
        let slot_pos = subject_slots.iter().position(|(id, _)| *id == slot_id)?;

        let title = subject.parameters.name.clone();
        let subtitle = format!(
            "{} {} · {}",
            teacher.desc.firstname,
            teacher.desc.surname,
            slot.start_time.capitalize(),
        );

        let mut detail_parts = Vec::new();
        if let Some(wp_id) = slot.week_pattern
            && let Some(pattern) = self.params.week_patterns.week_pattern_map.get(&wp_id)
        {
            detail_parts.push(pattern.name.clone());
        }
        if !slot.extra_info.is_empty() {
            detail_parts.push(slot.extra_info.clone());
        }
        if slot.cost != 0 {
            detail_parts.push(format!("coût : {}", slot.cost));
        }
        let details = (!detail_parts.is_empty()).then(|| detail_parts.join(" · "));

        let default_orientation = TextOrientation::default_for_subject(subject);
        let forced_orientation = self.display_config.forced_slot_orientation(slot_id);
        let can_move_up = slot_pos > 0;
        let can_move_down = slot_pos + 1 < subject_slots.len();

        Some(slot::PopoverSyncData {
            title,
            subtitle,
            details,
            default_orientation,
            forced_orientation,
            can_move_up,
            can_move_down,
        })
    }

    fn build_teachers_list_popover_sync_data(&self) -> Option<teachers_list::PopoverSyncData> {
        if self.params.teachers.teacher_map.is_empty() {
            return None;
        }

        let mut slot_counts: BTreeMap<TeacherId, usize> = BTreeMap::new();
        for (_, slot) in self.params.slots.all_slots() {
            *slot_counts.entry(slot.teacher_id).or_default() += 1;
        }

        let mut teachers: Vec<_> = self.params.teachers.teacher_map.iter().collect();
        teachers.sort_by(|&(a_id, a), &(b_id, b)| {
            (&a.desc.surname, &a.desc.firstname, a_id).cmp(&(
                &b.desc.surname,
                &b.desc.firstname,
                b_id,
            ))
        });

        let mut unassigned_count = 0usize;
        let items: Vec<teachers_list::TeacherListItem> = teachers
            .into_iter()
            .map(|(teacher_id, teacher)| {
                let slot_count = slot_counts.get(&teacher_id).copied().unwrap_or(0);
                if slot_count == 0 {
                    unassigned_count += 1;
                }
                let display_name = format!("{} {}", teacher.desc.firstname, teacher.desc.surname);
                let taught_subjects: Vec<&str> = self
                    .params
                    .subjects
                    .ordered_subject_list
                    .iter()
                    .filter(|(sid, _)| teacher.subjects.contains(sid))
                    .map(|(_, s)| s.parameters.name.as_str())
                    .collect();

                let mut tooltip_lines =
                    vec![display_name.clone(), format_teacher_slot_count(slot_count)];
                if !taught_subjects.is_empty() {
                    tooltip_lines.push(format_teacher_subjects(&taught_subjects));
                }
                if let Some(email) = &teacher.desc.email {
                    tooltip_lines.push(format!("E-mail : {}", email.as_str()));
                }
                if let Some(tel) = &teacher.desc.tel {
                    tooltip_lines.push(format!("Téléphone : {}", tel.as_str()));
                }

                teachers_list::TeacherListItem {
                    teacher_id,
                    display_name,
                    tooltip: tooltip_lines.join("\n"),
                    slot_count,
                }
            })
            .collect();

        let subtitle = format_teachers_summary(items.len(), unassigned_count);
        Some(teachers_list::PopoverSyncData { subtitle, items })
    }

    fn open_popover_for_cell(
        &mut self,
        slot_id: SlotId,
        week_id: WeekId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync_data) = self.build_popover_sync_data(slot_id, week_id) else {
            return;
        };

        if let Some(prev) = self.open_popover
            && prev.kind() != PopoverKind::Interrogation
        {
            self.close_popover_kind(prev.kind());
        }

        let target = OpenPopoverTarget::Cell(slot_id, week_id);
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.interrogation_popover
            .sender()
            .send(PopoverInput::Open(PopoverOpenData {
                slot_id,
                week_id,
                title: sync_data.title,
                subtitle: sync_data.subtitle,
                groups: sync_data.groups,
                assigned_groups: sync_data.assigned_groups,
                incompat_violations: sync_data.incompat_violations,
                pointing_to,
            }))
            .unwrap();
    }

    fn open_popover_for_week(&mut self, week_id: WeekId, pointing_to: gtk::gdk::Rectangle) {
        let Some(sync_data) = self.build_week_popover_sync_data(week_id) else {
            return;
        };

        if let Some(prev) = self.open_popover
            && prev.kind() != PopoverKind::WeekColor
        {
            self.close_popover_kind(prev.kind());
        }

        let target = OpenPopoverTarget::WeekHeader(week_id);
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.week_color_popover
            .sender()
            .send(week::PopoverInput::Open(week::PopoverOpenData {
                week_id,
                title: sync_data.title,
                subtitle: sync_data.subtitle,
                has_interrogations: sync_data.has_interrogations,
                annotation: sync_data.annotation,
                forced_color: sync_data.forced_color,
                effective_color: sync_data.effective_color,
                custom_swatches: sync_data.custom_swatches,
                default_swatches: sync_data.default_swatches,
                pointing_to,
            }))
            .unwrap();
    }

    fn open_popover_for_period(&mut self, period_id: PeriodId, pointing_to: gtk::gdk::Rectangle) {
        let Some(sync_data) = self.build_period_popover_sync_data(period_id) else {
            return;
        };

        if let Some(prev) = self.open_popover
            && prev.kind() != PopoverKind::Period
        {
            self.close_popover_kind(prev.kind());
        }

        let target = OpenPopoverTarget::PeriodHeader(period_id);
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.period_popover
            .sender()
            .send(period::PopoverInput::Open(period::PopoverOpenData {
                period_id,
                title: sync_data.title,
                date_range: sync_data.date_range,
                duration_summary: sync_data.duration_summary,
                can_cut: sync_data.can_cut,
                can_merge: sync_data.can_merge,
                pointing_to,
            }))
            .unwrap();
    }

    fn open_popover_for_teacher(&mut self, slot_id: SlotId, pointing_to: gtk::gdk::Rectangle) {
        let Some(sync_data) = self.build_teacher_popover_sync_data(slot_id) else {
            return;
        };

        if let Some(prev) = self.open_popover
            && prev.kind() != PopoverKind::Teacher
        {
            self.close_popover_kind(prev.kind());
        }

        let target = OpenPopoverTarget::TeacherCell(slot_id);
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.teacher_popover
            .sender()
            .send(teacher::PopoverInput::Open(teacher::PopoverOpenData {
                teacher_id: sync_data.teacher_id,
                name: sync_data.name,
                slots_summary: sync_data.slots_summary,
                subjects_summary: sync_data.subjects_summary,
                email: sync_data.email,
                tel: sync_data.tel,
                pointing_to,
            }))
            .unwrap();
    }

    fn open_popover_for_slot(&mut self, slot_id: SlotId, pointing_to: gtk::gdk::Rectangle) {
        let Some(sync_data) = self.build_slot_popover_sync_data(slot_id) else {
            return;
        };

        if let Some(prev) = self.open_popover
            && prev.kind() != PopoverKind::Slot
        {
            self.close_popover_kind(prev.kind());
        }

        let target = OpenPopoverTarget::SlotCell(slot_id);
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.slot_popover
            .sender()
            .send(slot::PopoverInput::Open(slot::PopoverOpenData {
                slot_id,
                title: sync_data.title,
                subtitle: sync_data.subtitle,
                details: sync_data.details,
                default_orientation: sync_data.default_orientation,
                forced_orientation: sync_data.forced_orientation,
                can_move_up: sync_data.can_move_up,
                can_move_down: sync_data.can_move_down,
                pointing_to,
            }))
            .unwrap();
    }

    fn open_popover_for_teachers_list(&mut self, pointing_to: gtk::gdk::Rectangle) {
        let Some(sync_data) = self.build_teachers_list_popover_sync_data() else {
            return;
        };

        if let Some(prev) = self.open_popover
            && prev.kind() != PopoverKind::TeachersList
        {
            self.close_popover_kind(prev.kind());
        }

        let target = OpenPopoverTarget::TeachersCorner;
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.teachers_list_popover
            .sender()
            .send(teachers_list::PopoverInput::Open(
                teachers_list::PopoverOpenData {
                    subtitle: sync_data.subtitle,
                    items: sync_data.items,
                    pointing_to,
                },
            ))
            .unwrap();
    }

    fn sync_open_popover(&mut self) {
        let Some(target) = self.open_popover else {
            return;
        };
        if self.issue.is_some() {
            self.close_open_popover();
            return;
        }
        match target {
            OpenPopoverTarget::Cell(slot_id, week_id) => {
                match self.build_popover_sync_data(slot_id, week_id) {
                    Some(sync_data) => {
                        self.interrogation_popover
                            .sender()
                            .send(PopoverInput::Sync(sync_data))
                            .unwrap();
                    }
                    None => {
                        self.close_open_popover();
                    }
                }
            }
            OpenPopoverTarget::WeekHeader(week_id) => {
                match self.build_week_popover_sync_data(week_id) {
                    Some(sync_data) => {
                        self.week_color_popover
                            .sender()
                            .send(week::PopoverInput::Sync(sync_data))
                            .unwrap();
                    }
                    None => {
                        self.close_open_popover();
                    }
                }
            }
            OpenPopoverTarget::PeriodHeader(period_id) => {
                match self.build_period_popover_sync_data(period_id) {
                    Some(sync_data) => {
                        self.period_popover
                            .sender()
                            .send(period::PopoverInput::Sync(sync_data))
                            .unwrap();
                    }
                    None => {
                        self.close_open_popover();
                    }
                }
            }
            OpenPopoverTarget::TeacherCell(slot_id) => {
                match self.build_teacher_popover_sync_data(slot_id) {
                    Some(sync_data) => {
                        self.teacher_popover
                            .sender()
                            .send(teacher::PopoverInput::Sync(sync_data))
                            .unwrap();
                    }
                    None => {
                        self.close_open_popover();
                    }
                }
            }
            OpenPopoverTarget::SlotCell(slot_id) => {
                match self.build_slot_popover_sync_data(slot_id) {
                    Some(sync_data) => {
                        self.slot_popover
                            .sender()
                            .send(slot::PopoverInput::Sync(sync_data))
                            .unwrap();
                    }
                    None => {
                        self.close_open_popover();
                    }
                }
            }
            OpenPopoverTarget::TeachersCorner => {
                match self.build_teachers_list_popover_sync_data() {
                    Some(sync_data) => {
                        self.teachers_list_popover
                            .sender()
                            .send(teachers_list::PopoverInput::Sync(sync_data))
                            .unwrap();
                    }
                    None => {
                        self.close_open_popover();
                    }
                }
            }
        }
    }
}

fn format_teacher_slot_count(slot_count: usize) -> String {
    match slot_count {
        0 => "Aucun créneau".to_string(),
        1 => "1 créneau".to_string(),
        n => format!("{n} créneaux"),
    }
}

fn format_teacher_subjects(subjects: &[&str]) -> String {
    match subjects {
        [] => "Aucune matière".to_string(),
        [single] => format!("Matière : {single}"),
        many => format!("Matières : {}", many.join(", ")),
    }
}

/// Builds the list of groups and their enrolled student names for the popover
/// of a `(period_id, subject_id)` interrogation cell.
///
/// Filters students to those enrolled in `(period_id, subject_id)` and sorts each
/// group's members alphabetically by `(surname, firstname, student_id)`.
fn build_popover_groups(
    params: &Parameters,
    colloscope: &Colloscope,
    period_id: PeriodId,
    subject_id: SubjectId,
    group_list_id: GroupListId,
) -> Option<Vec<PopoverGroupInfo>> {
    let group_list = params.group_lists.group_list_map.get(&group_list_id)?;
    let group_count = group_list.params().group_names.len();
    let mut students_by_group: Vec<Vec<(&str, &str, collomatique_state_colloscopes::StudentId)>> =
        vec![Vec::new(); group_count];

    if let Some(enrolled) = params.assignments.students(period_id, subject_id)
        && let Some(placements) = colloscope.group_list(group_list_id)
    {
        for (&student_id, &group_num) in placements {
            if !enrolled.contains(&student_id) {
                continue;
            }
            let Some(bucket) = students_by_group.get_mut(group_num as usize) else {
                continue;
            };
            if let Some(student) = params.students.student_map.get(&student_id) {
                bucket.push((
                    student.desc.surname.as_str(),
                    student.desc.firstname.as_str(),
                    student_id,
                ));
            }
        }
    }

    let groups = (0..group_count as u32)
        .map(|num| {
            // « Groupe 3 » or « Groupe 3 : B2 » — the number always shows
            // here, because it is what the colloscope cell stores.
            let name = collomatique_ui_text::rendering::render_group_name(
                &params.group_lists,
                group_list_id,
                num,
            )
            .expect("the group comes from the document being displayed");
            let title = match name {
                Some(name) => format!("Groupe {} : {}", num + 1, name),
                None => format!("Groupe {}", num + 1),
            };

            let bucket = &mut students_by_group[num as usize];
            bucket.sort_unstable();
            let students = bucket
                .iter()
                .map(|(surname, firstname, _)| format!("{firstname} {surname}"))
                .collect();

            PopoverGroupInfo { title, students }
        })
        .collect();

    Some(groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
    use collomatique_state_colloscopes::ids::Id;
    use collomatique_state_colloscopes::students::Student;
    use collomatique_state_colloscopes::{PersonWithContact, StudentId};

    fn pid(n: u64) -> PeriodId {
        unsafe { PeriodId::new(n) }
    }
    fn sid(n: u64) -> SubjectId {
        unsafe { SubjectId::new(n) }
    }
    fn glid(n: u64) -> GroupListId {
        unsafe { GroupListId::new(n) }
    }
    fn stid(n: u64) -> StudentId {
        unsafe { StudentId::new(n) }
    }

    fn make_student(firstname: &str, surname: &str) -> Student {
        Student {
            desc: PersonWithContact {
                firstname: firstname.into(),
                surname: surname.into(),
                tel: None,
                email: None,
            },
            excluded_periods: BTreeSet::new(),
        }
    }

    #[test]
    fn build_popover_groups_filters_by_subject_enrollment() {
        let period = pid(1);
        let subject = sid(1);
        let list_id = glid(1);

        let alice = stid(1);
        let bob = stid(2);
        let charlie = stid(3);
        let diane = stid(4);
        let eve = stid(5);

        let mut params = Parameters::default();
        params
            .students
            .student_map
            .insert(alice, make_student("Alice", "Zola"));
        params
            .students
            .student_map
            .insert(bob, make_student("Bob", "Adam"));
        params
            .students
            .student_map
            .insert(charlie, make_student("Charlie", "Moreau"));
        params
            .students
            .student_map
            .insert(diane, make_student("Diane", "Bernard"));
        params
            .students
            .student_map
            .insert(eve, make_student("Eve", "Leroy"));

        // Alice, Bob and Diane are enrolled in `subject`; Charlie and Eve are NOT.
        params
            .assignments
            .map
            .insert((period, subject), BTreeSet::from([alice, bob, diane]));

        let gl_params = GroupListParameters {
            name: "Groupes".into(),
            group_names: vec![
                None,
                Some(non_empty_string::NonEmptyString::new("B2".into()).unwrap()),
                None,
            ],
            ..GroupListParameters::default()
        };

        params
            .group_lists
            .group_list_map
            .insert(list_id, GroupList::from_params(gl_params));

        let mut colloscope = Colloscope::default();
        colloscope.set_group_list(
            list_id,
            BTreeMap::from([(alice, 0), (bob, 0), (eve, 0), (charlie, 1), (diane, 1)]),
        );

        let groups = build_popover_groups(&params, &colloscope, period, subject, list_id).unwrap();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].title, "Groupe 1");
        assert_eq!(groups[0].students, vec!["Bob Adam", "Alice Zola"]);
        assert_eq!(groups[1].title, "Groupe 2 : B2");
        assert_eq!(groups[1].students, vec!["Diane Bernard"]);
        assert_eq!(groups[2].title, "Groupe 3");
        assert!(groups[2].students.is_empty());
    }
}
