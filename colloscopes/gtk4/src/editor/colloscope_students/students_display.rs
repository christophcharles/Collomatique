use std::cell::Cell;

use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, Cast, CastNone, EventControllerExt, GestureSingleExt,
    GridExt, GtkWindowExt, ObjectExt, OrientableExt, WidgetExt,
};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::{AssignmentsUpdateOp, StudentsUpdateOp, SubjectsUpdateOp, UpdateOp};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::{PeriodId, StudentId, SubjectId};

use crate::editor::colloscope::{
    SubjectAssociationsSummary, SubjectPeriodItem, format_subject_interrogation_summary,
};
use crate::editor::entity_dialogs::DirectEditRequest;

use super::cell_popover::{self, CellPeriodItem};
use super::period_cell_popover;
use super::student_popover::{
    self, build_student_period_presence_op, build_student_popover_sync_data,
};
use super::students_canvas::StudentsCanvas;
use super::students_header_popover;
use super::students_layout::StudentsHitTarget;
use super::students_model::{
    StudentsGridModel, format_subject_enrollment_summary, subject_bulk_enroll_availability,
    subject_bulk_enroll_availability_for_period, subject_bulk_unenroll_availability,
    subject_bulk_unenroll_availability_for_period,
};
use super::subject_popover;

const SCROLLBAR_SHOW_HYSTERESIS_PX: f64 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayMode {
    AllPeriods,
    SinglePeriod,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverKind {
    Cell,
    PeriodCell,
    Student,
    StudentsHeader,
    Subject,
}

#[derive(Debug)]
pub enum DisplayInput {
    Update(Parameters),
    UpdateForPeriod(Parameters, Option<PeriodId>),
    SetFrozen(bool),
    TargetClicked(StudentsHitTarget, gtk::gdk::Rectangle),
    CanvasScrolled,
    WindowPressedOutsidePopover,
    DismissPopover,
    AddStudentClicked,
    OpenImportClicked,
    CellSetAssigned(StudentId, SubjectId, PeriodId, bool),
    CellAssignAllPeriods(StudentId, SubjectId, bool),
    StudentSetPeriodPresence(StudentId, PeriodId, bool),
    StudentEdit(StudentId),
    StudentDelete(StudentId),
    SubjectSetPeriodStatus(SubjectId, PeriodId, bool),
    SubjectEditAssociations(SubjectId),
    SubjectEdit(SubjectId),
    SubjectAssignAll {
        subject_id: SubjectId,
        period_id: Option<PeriodId>,
        assigned: bool,
    },
    SubjectMoveLeft(SubjectId),
    SubjectMoveRight(SubjectId),
    SubjectDelete(SubjectId),
    PopoverClosed(PopoverKind),
}

#[derive(Debug)]
pub enum DisplayOutput {
    UpdateOp(UpdateOp),
    DirectEdit(DirectEditRequest),
    OpenImportPanel,
}

pub struct Display {
    mode: DisplayMode,
    selected_period: Option<PeriodId>,
    params: Parameters,
    grid_model: StudentsGridModel,
    canvas: StudentsCanvas,
    cell_popover: Controller<cell_popover::Popover>,
    period_cell_popover: Controller<period_cell_popover::Popover>,
    student_popover: Controller<student_popover::Popover>,
    students_header_popover: Controller<students_header_popover::Popover>,
    subject_popover: Controller<subject_popover::Popover>,
    open_popover: Option<StudentsHitTarget>,
    dismissed_target_on_press: Option<StudentsHitTarget>,
}

#[relm4::component(pub)]
impl Component for Display {
    type Input = DisplayInput;
    type Output = DisplayOutput;
    type Init = DisplayMode;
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
                set_visible: !model.grid_model.students.is_empty(),

                gtk::Grid {
                    set_hexpand: true,
                    set_vexpand: true,

                    #[local_ref]
                    attach[0, 0, 1, 1] = canvas_widget -> StudentsCanvas {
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

            // Empty state when 0 students exist
            adw::Clamp {
                set_maximum_size: 480,
                set_tightening_threshold: 360,
                set_hexpand: true,
                set_vexpand: true,
                set_valign: gtk::Align::Center,
                #[watch]
                set_visible: model.grid_model.students.is_empty(),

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
                        set_spacing: 8,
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
                            set_label: "Aucun élève enregistré",
                        },

                        gtk::Label {
                            add_css_class: "dimmed",
                            set_use_markup: false,
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            set_label: "Ajoutez un premier élève ou importez une liste pour gérer les inscriptions dans les matières.",
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,
                            set_halign: gtk::Align::Center,
                            set_margin_top: 8,

                            gtk::Button {
                                add_css_class: "suggested-action",
                                set_tooltip_text: Some("Ajouter un nouvel élève"),
                                connect_clicked => DisplayInput::AddStudentClicked,

                                adw::ButtonContent {
                                    set_icon_name: "list-add-symbolic",
                                    set_label: "Ajouter un élève…",
                                },
                            },

                            gtk::Button {
                                add_css_class: "flat",
                                set_tooltip_text: Some("Ouvrir le panneau Importer"),
                                connect_clicked => DisplayInput::OpenImportClicked,

                                adw::ButtonContent {
                                    set_icon_name: "document-open-symbolic",
                                    set_label: "Importer des élèves",
                                },
                            },
                        },
                    },
                },
            },
        }
    }

    fn init(
        mode: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let canvas = StudentsCanvas::new();
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_target_clicked(move |target, rect| {
                input_sender.emit(DisplayInput::TargetClicked(target, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_scrolled(move || {
                input_sender.emit(DisplayInput::CanvasScrolled);
            });
        }

        let cell_popover =
            cell_popover::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    cell_popover::PopoverOutput::SetAssigned(st, subj, period, assigned) => {
                        DisplayInput::CellSetAssigned(st, subj, period, assigned)
                    }
                    cell_popover::PopoverOutput::AssignAllPeriods(st, subj, assigned) => {
                        DisplayInput::CellAssignAllPeriods(st, subj, assigned)
                    }
                    cell_popover::PopoverOutput::Closed => {
                        DisplayInput::PopoverClosed(PopoverKind::Cell)
                    }
                });

        let period_cell_popover = period_cell_popover::Popover::builder().launch(()).forward(
            sender.input_sender(),
            |msg| match msg {
                period_cell_popover::PopoverOutput::SetAssigned(period, st, subj, assigned) => {
                    DisplayInput::CellSetAssigned(st, subj, period, assigned)
                }
                period_cell_popover::PopoverOutput::Closed => {
                    DisplayInput::PopoverClosed(PopoverKind::PeriodCell)
                }
            },
        );

        let student_popover =
            student_popover::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    student_popover::PopoverOutput::SetPeriodPresence(st, period, present) => {
                        DisplayInput::StudentSetPeriodPresence(st, period, present)
                    }
                    student_popover::PopoverOutput::Edit(st) => DisplayInput::StudentEdit(st),
                    student_popover::PopoverOutput::Delete(st) => DisplayInput::StudentDelete(st),
                    student_popover::PopoverOutput::Closed => {
                        DisplayInput::PopoverClosed(PopoverKind::Student)
                    }
                });

        let students_header_popover = students_header_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                students_header_popover::PopoverOutput::AddStudent => {
                    DisplayInput::AddStudentClicked
                }
                students_header_popover::PopoverOutput::OpenImportPanel => {
                    DisplayInput::OpenImportClicked
                }
                students_header_popover::PopoverOutput::Closed => {
                    DisplayInput::PopoverClosed(PopoverKind::StudentsHeader)
                }
            });

        let subject_popover =
            subject_popover::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    subject_popover::PopoverOutput::SetPeriodStatus(subj, period, active) => {
                        DisplayInput::SubjectSetPeriodStatus(subj, period, active)
                    }
                    subject_popover::PopoverOutput::EditAssociations(subj) => {
                        DisplayInput::SubjectEditAssociations(subj)
                    }
                    subject_popover::PopoverOutput::Edit(subj) => DisplayInput::SubjectEdit(subj),
                    subject_popover::PopoverOutput::AssignAll {
                        subject_id,
                        period_id,
                        assigned,
                    } => DisplayInput::SubjectAssignAll {
                        subject_id,
                        period_id,
                        assigned,
                    },
                    subject_popover::PopoverOutput::MoveLeft(subj) => {
                        DisplayInput::SubjectMoveLeft(subj)
                    }
                    subject_popover::PopoverOutput::MoveRight(subj) => {
                        DisplayInput::SubjectMoveRight(subj)
                    }
                    subject_popover::PopoverOutput::Delete(subj) => {
                        DisplayInput::SubjectDelete(subj)
                    }
                    subject_popover::PopoverOutput::Closed => {
                        DisplayInput::PopoverClosed(PopoverKind::Subject)
                    }
                });

        let model = Display {
            mode,
            selected_period: None,
            params: Parameters::default(),
            grid_model: StudentsGridModel::default(),
            canvas,
            cell_popover,
            period_cell_popover,
            student_popover,
            students_header_popover,
            subject_popover,
            open_popover: None,
            dismissed_target_on_press: None,
        };

        let canvas_widget = &model.canvas;
        let widgets = view_output!();

        let hadj = model.canvas.hadjustment();
        let vadj = model.canvas.vadjustment();
        widgets.hscrollbar.set_adjustment(Some(&hadj));
        widgets.vscrollbar.set_adjustment(Some(&vadj));

        bind_scrollbar_auto_visibility(&hadj, &widgets.hscrollbar);
        bind_scrollbar_auto_visibility(&vadj, &widgets.vscrollbar);

        let cell_widget = model.cell_popover.widget().clone();
        let period_cell_widget = model.period_cell_popover.widget().clone();
        let student_widget = model.student_popover.widget().clone();
        let header_widget = model.students_header_popover.widget().clone();
        let subject_widget = model.subject_popover.widget().clone();
        cell_widget.set_parent(&model.canvas);
        period_cell_widget.set_parent(&model.canvas);
        student_widget.set_parent(&model.canvas);
        header_widget.set_parent(&model.canvas);
        subject_widget.set_parent(&model.canvas);

        let popover_weaks = vec![
            cell_widget.upcast_ref::<gtk::Widget>().downgrade(),
            period_cell_widget.upcast_ref::<gtk::Widget>().downgrade(),
            student_widget.upcast_ref::<gtk::Widget>().downgrade(),
            header_widget.upcast_ref::<gtk::Widget>().downgrade(),
            subject_widget.upcast_ref::<gtk::Widget>().downgrade(),
        ];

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
            DisplayInput::Update(params) => {
                self.params = params;
                self.grid_model = match self.mode {
                    DisplayMode::AllPeriods => StudentsGridModel::from_document(&self.params),
                    DisplayMode::SinglePeriod => match self.selected_period {
                        Some(pid) => {
                            StudentsGridModel::from_parameters_for_period(&self.params, pid)
                        }
                        None => StudentsGridModel::default(),
                    },
                };
                self.canvas.set_model(self.grid_model.clone());
                if self.grid_model.students.is_empty() {
                    self.close_open_popover();
                } else {
                    self.sync_open_popover();
                }
                self.canvas.set_open_target(self.open_popover);
            }
            DisplayInput::UpdateForPeriod(params, period_id) => {
                let period_changed = self.selected_period != period_id;
                self.params = params;
                self.selected_period = period_id;
                if period_changed {
                    self.dismissed_target_on_press = None;
                    self.close_open_popover();
                }
                self.grid_model = match self.selected_period {
                    Some(pid) => StudentsGridModel::from_parameters_for_period(&self.params, pid),
                    None => StudentsGridModel::default(),
                };
                self.canvas.set_model(self.grid_model.clone());
                if self.grid_model.students.is_empty() {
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
            DisplayInput::TargetClicked(target, pointing_to) => {
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                match target {
                    StudentsHitTarget::None => {}
                    StudentsHitTarget::Cell(student_id, subject_id) => {
                        self.open_popover_for_cell(student_id, subject_id, pointing_to);
                    }
                    StudentsHitTarget::StudentRow(student_id) => {
                        self.open_popover_for_student(student_id, pointing_to);
                    }
                    StudentsHitTarget::StudentsHeader => {
                        self.open_popover_for_students_header(pointing_to);
                    }
                    StudentsHitTarget::SubjectHeader(subject_id) => {
                        self.open_popover_for_subject(subject_id, pointing_to);
                    }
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
            DisplayInput::AddStudentClicked => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::AddStudent))
                    .unwrap();
            }
            DisplayInput::OpenImportClicked => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                sender.output(DisplayOutput::OpenImportPanel).unwrap();
            }
            DisplayInput::CellSetAssigned(student_id, subject_id, period_id, assigned) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Assignments(
                        AssignmentsUpdateOp::Assign(period_id, student_id, subject_id, assigned),
                    )))
                    .unwrap();
            }
            DisplayInput::CellAssignAllPeriods(student_id, subject_id, assigned) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Assignments(
                        AssignmentsUpdateOp::AssignAllPeriods(student_id, subject_id, assigned),
                    )))
                    .unwrap();
            }
            DisplayInput::StudentSetPeriodPresence(student_id, period_id, present) => {
                if let Some(op) =
                    build_student_period_presence_op(&self.params, student_id, period_id, present)
                {
                    sender.output(DisplayOutput::UpdateOp(op)).unwrap();
                }
            }
            DisplayInput::StudentEdit(student_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::EditStudent(
                        student_id,
                    )))
                    .unwrap();
            }
            DisplayInput::StudentDelete(student_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Students(
                        StudentsUpdateOp::DeleteStudent(student_id),
                    )))
                    .unwrap();
            }
            DisplayInput::SubjectSetPeriodStatus(subject_id, period_id, active) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                        SubjectsUpdateOp::UpdatePeriodStatus(subject_id, period_id, active),
                    )))
                    .unwrap();
            }
            DisplayInput::SubjectEditAssociations(subject_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(
                        DirectEditRequest::EditSubjectAssociations(subject_id),
                    ))
                    .unwrap();
            }
            DisplayInput::SubjectEdit(subject_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::EditSubject(
                        subject_id,
                    )))
                    .unwrap();
            }
            DisplayInput::SubjectAssignAll {
                subject_id,
                period_id,
                assigned,
            } => {
                let op = match period_id {
                    Some(period_id) => {
                        AssignmentsUpdateOp::AssignAll(period_id, subject_id, assigned)
                    }
                    None => AssignmentsUpdateOp::AssignAllForAllPeriods(subject_id, assigned),
                };
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Assignments(op)))
                    .unwrap();
            }
            DisplayInput::SubjectMoveLeft(subject_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                        SubjectsUpdateOp::MoveSubjectUp(subject_id),
                    )))
                    .unwrap();
            }
            DisplayInput::SubjectMoveRight(subject_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                        SubjectsUpdateOp::MoveSubjectDown(subject_id),
                    )))
                    .unwrap();
            }
            DisplayInput::SubjectDelete(subject_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                        SubjectsUpdateOp::DeleteSubject(subject_id),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverClosed(kind) => {
                if self
                    .open_popover
                    .and_then(|target| self.popover_kind_for(target))
                    == Some(kind)
                {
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
    fn popover_kind_for(&self, target: StudentsHitTarget) -> Option<PopoverKind> {
        match target {
            StudentsHitTarget::None => None,
            StudentsHitTarget::Cell(_, _) => match self.mode {
                DisplayMode::AllPeriods => Some(PopoverKind::Cell),
                DisplayMode::SinglePeriod => Some(PopoverKind::PeriodCell),
            },
            StudentsHitTarget::StudentRow(_) => Some(PopoverKind::Student),
            StudentsHitTarget::StudentsHeader => Some(PopoverKind::StudentsHeader),
            StudentsHitTarget::SubjectHeader(_) => Some(PopoverKind::Subject),
        }
    }

    fn close_popover_kind(&self, kind: PopoverKind) {
        match kind {
            PopoverKind::Cell => {
                self.cell_popover
                    .sender()
                    .send(cell_popover::PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::PeriodCell => {
                self.period_cell_popover
                    .sender()
                    .send(period_cell_popover::PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::Student => {
                self.student_popover
                    .sender()
                    .send(student_popover::PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::StudentsHeader => {
                self.students_header_popover
                    .sender()
                    .send(students_header_popover::PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::Subject => {
                self.subject_popover
                    .sender()
                    .send(subject_popover::PopoverInput::Close)
                    .unwrap();
            }
        }
    }

    fn close_open_popover(&mut self) -> Option<StudentsHitTarget> {
        let prev = self.open_popover.take()?;
        self.canvas.set_open_target(None);
        if let Some(kind) = self.popover_kind_for(prev) {
            self.close_popover_kind(kind);
        }
        Some(prev)
    }

    fn build_period_cell_popover_sync_data(
        &self,
        student_id: StudentId,
        subject_id: SubjectId,
    ) -> Option<(PeriodId, period_cell_popover::PopoverSyncData)> {
        let scope = self.grid_model.period_scope.as_ref()?;
        let period_id = scope.period_id;
        let student = self.params.students.student_map.get(&student_id)?;
        let subject = self.params.subjects.find_subject(subject_id)?;

        let student_present = !student.excluded_periods.contains(&period_id);
        let subject_active = !subject.excluded_periods.contains(&period_id);
        let unavailable_reason = match (student_present, subject_active) {
            (true, true) => None,
            (false, true) => Some(format!("Élève absent en {}.", scope.short_label)),
            (true, false) => Some(format!("Matière inactive en {}.", scope.short_label)),
            (false, false) => Some(format!(
                "Élève absent et matière inactive en {}.",
                scope.short_label
            )),
        };
        let assigned = unavailable_reason.is_none()
            && self
                .params
                .assignments
                .students(period_id, subject_id)
                .is_some_and(|set| set.contains(&student_id));

        Some((
            period_id,
            period_cell_popover::PopoverSyncData {
                student_name: format!("{} {}", student.desc.firstname, student.desc.surname),
                subtitle: format!("{} · {}", subject.parameters.name, scope.full_label),
                period_short_label: scope.short_label.clone(),
                assigned,
                unavailable_reason,
            },
        ))
    }

    fn build_cell_popover_sync_data(
        &self,
        student_id: StudentId,
        subject_id: SubjectId,
    ) -> Option<cell_popover::PopoverSyncData> {
        let student = self.params.students.student_map.get(&student_id)?;
        let subject = self.params.subjects.find_subject(subject_id)?;

        let mut common_active_count = 0usize;
        let mut assigned_count = 0usize;
        let periods: Vec<CellPeriodItem> = self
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
                let student_present = !student.excluded_periods.contains(&period_id);
                let subject_active = !subject.excluded_periods.contains(&period_id);
                let available = student_present && subject_active;
                let assigned = available
                    && self
                        .params
                        .assignments
                        .students(period_id, subject_id)
                        .is_some_and(|set| set.contains(&student_id));
                if available {
                    common_active_count += 1;
                    if assigned {
                        assigned_count += 1;
                    }
                }
                let unavailable_reason = match (student_present, subject_active) {
                    (true, true) => None,
                    (true, false) => Some("Matière inactive sur cette période"),
                    (false, true) => Some("Élève absent sur cette période"),
                    (false, false) => Some("Élève absent · matière inactive"),
                };
                CellPeriodItem {
                    period_id,
                    label: format!("Période {}", idx + 1),
                    tooltip: format!("Période {rendered}"),
                    available,
                    assigned,
                    unavailable_reason,
                }
            })
            .collect();

        Some(cell_popover::PopoverSyncData {
            student_name: format!("{} {}", student.desc.firstname, student.desc.surname),
            subject_name: subject.parameters.name.clone(),
            periods,
            common_active_count,
            all_common_assigned: assigned_count == common_active_count,
            none_common_assigned: assigned_count == 0,
        })
    }

    fn build_subject_popover_sync_data(
        &self,
        subject_id: SubjectId,
    ) -> Option<subject_popover::PopoverSyncData> {
        let subj = self.params.subjects.find_subject(subject_id)?;
        let pos = self.params.subjects.find_subject_position(subject_id)?;
        let total_subjects = self.params.subjects.ordered_subject_list.len();

        let (has_interrogations, summary_line, periodicity_line, week_pattern_line) =
            match &subj.parameters.interrogation_parameters {
                Some(interrog) => {
                    let (summary, periodicity) = format_subject_interrogation_summary(interrog);
                    let wp_line = subj
                        .week_pattern
                        .and_then(|wp_id| self.params.week_patterns.week_pattern_map.get(&wp_id))
                        .map(|wp| format!("Modèle : {}", wp.name));
                    (true, summary, Some(periodicity), wp_line)
                }
                None => (false, "Matière sans colle".to_string(), None, None),
            };

        let enrollment_line = if self.mode == DisplayMode::SinglePeriod {
            self.grid_model
                .find_subject(subject_id)
                .map(|c| self.grid_model.subjects[c].enrollment_summary.clone())
                .unwrap_or_else(|| format_subject_enrollment_summary(&self.params, subject_id))
        } else {
            format_subject_enrollment_summary(&self.params, subject_id)
        };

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

        let associations_summary = if has_interrogations {
            SubjectAssociationsSummary::from_document(&self.params, subject_id)
        } else {
            SubjectAssociationsSummary::NoActivePeriods
        };

        let bulk_scopes = if self.mode == DisplayMode::SinglePeriod {
            if let Some(scope) = &self.grid_model.period_scope {
                let period_id = scope.period_id;
                vec![subject_popover::BulkEnrollmentScopeOption {
                    period_id: Some(period_id),
                    label: scope.short_label.clone(),
                    enroll_availability: subject_bulk_enroll_availability_for_period(
                        &self.params,
                        period_id,
                        subject_id,
                    ),
                    unenroll_availability: subject_bulk_unenroll_availability_for_period(
                        &self.params,
                        period_id,
                        subject_id,
                    ),
                }]
            } else {
                Vec::new()
            }
        } else {
            let mut scopes = Vec::with_capacity(self.params.periods.ordered_period_list.len() + 1);
            scopes.push(subject_popover::BulkEnrollmentScopeOption {
                period_id: None,
                label: "Toutes les périodes".to_string(),
                enroll_availability: subject_bulk_enroll_availability(&self.params, subject_id),
                unenroll_availability: subject_bulk_unenroll_availability(&self.params, subject_id),
            });
            for (idx, period_id) in self.params.periods.period_ids().enumerate() {
                let subtitle = crate::editor::colloscope_group_lists::format_period_subtitle(
                    &self.params,
                    period_id,
                );
                let mut label = if subtitle.is_empty() {
                    format!("P{}", idx + 1)
                } else {
                    format!("P{} ({subtitle})", idx + 1)
                };
                if subj.excluded_periods.contains(&period_id) {
                    label.push_str(" (inactive)");
                }
                scopes.push(subject_popover::BulkEnrollmentScopeOption {
                    period_id: Some(period_id),
                    label,
                    enroll_availability: subject_bulk_enroll_availability_for_period(
                        &self.params,
                        period_id,
                        subject_id,
                    ),
                    unenroll_availability: subject_bulk_unenroll_availability_for_period(
                        &self.params,
                        period_id,
                        subject_id,
                    ),
                });
            }
            scopes
        };

        Some(subject_popover::PopoverSyncData {
            name: subj.parameters.name.clone(),
            has_interrogations,
            summary_line,
            periodicity_line,
            week_pattern_line,
            enrollment_line,
            periods,
            associations_summary,
            bulk_scopes,
            can_move_left: pos > 0,
            can_move_right: pos + 1 < total_subjects,
        })
    }

    fn open_popover_for_cell(
        &mut self,
        student_id: StudentId,
        subject_id: SubjectId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        match self.mode {
            DisplayMode::AllPeriods => {
                let Some(sync) = self.build_cell_popover_sync_data(student_id, subject_id) else {
                    self.close_open_popover();
                    return;
                };
                if let Some(prev_kind) = self
                    .open_popover
                    .and_then(|target| self.popover_kind_for(target))
                    && prev_kind != PopoverKind::Cell
                {
                    self.close_popover_kind(prev_kind);
                }
                let target = StudentsHitTarget::Cell(student_id, subject_id);
                self.open_popover = Some(target);
                self.canvas.set_open_target(Some(target));
                self.cell_popover
                    .sender()
                    .send(cell_popover::PopoverInput::Open(
                        cell_popover::PopoverOpenData {
                            student_id,
                            subject_id,
                            student_name: sync.student_name,
                            subject_name: sync.subject_name,
                            periods: sync.periods,
                            common_active_count: sync.common_active_count,
                            all_common_assigned: sync.all_common_assigned,
                            none_common_assigned: sync.none_common_assigned,
                            pointing_to,
                        },
                    ))
                    .unwrap();
            }
            DisplayMode::SinglePeriod => {
                let Some((period_id, sync)) =
                    self.build_period_cell_popover_sync_data(student_id, subject_id)
                else {
                    self.close_open_popover();
                    return;
                };
                if let Some(prev_kind) = self
                    .open_popover
                    .and_then(|target| self.popover_kind_for(target))
                    && prev_kind != PopoverKind::PeriodCell
                {
                    self.close_popover_kind(prev_kind);
                }
                let target = StudentsHitTarget::Cell(student_id, subject_id);
                self.open_popover = Some(target);
                self.canvas.set_open_target(Some(target));
                self.period_cell_popover
                    .sender()
                    .send(period_cell_popover::PopoverInput::Open(
                        period_cell_popover::PopoverOpenData {
                            period_id,
                            student_id,
                            subject_id,
                            student_name: sync.student_name,
                            subtitle: sync.subtitle,
                            period_short_label: sync.period_short_label,
                            assigned: sync.assigned,
                            unavailable_reason: sync.unavailable_reason,
                            pointing_to,
                        },
                    ))
                    .unwrap();
            }
        }
    }

    fn open_popover_for_student(
        &mut self,
        student_id: StudentId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync) = build_student_popover_sync_data(&self.params, student_id) else {
            self.close_open_popover();
            return;
        };
        if let Some(prev_kind) = self
            .open_popover
            .and_then(|target| self.popover_kind_for(target))
            && prev_kind != PopoverKind::Student
        {
            self.close_popover_kind(prev_kind);
        }
        let target = StudentsHitTarget::StudentRow(student_id);
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.student_popover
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

    fn open_popover_for_students_header(&mut self, pointing_to: gtk::gdk::Rectangle) {
        if let Some(prev_kind) = self
            .open_popover
            .and_then(|target| self.popover_kind_for(target))
            && prev_kind != PopoverKind::StudentsHeader
        {
            self.close_popover_kind(prev_kind);
        }
        let target = StudentsHitTarget::StudentsHeader;
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.students_header_popover
            .sender()
            .send(students_header_popover::PopoverInput::Open(
                students_header_popover::PopoverOpenData {
                    summary: self.grid_model.students_header_summary(),
                    pointing_to,
                },
            ))
            .unwrap();
    }

    fn open_popover_for_subject(
        &mut self,
        subject_id: SubjectId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync) = self.build_subject_popover_sync_data(subject_id) else {
            self.close_open_popover();
            return;
        };
        if let Some(prev_kind) = self
            .open_popover
            .and_then(|target| self.popover_kind_for(target))
            && prev_kind != PopoverKind::Subject
        {
            self.close_popover_kind(prev_kind);
        }
        let target = StudentsHitTarget::SubjectHeader(subject_id);
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.subject_popover
            .sender()
            .send(subject_popover::PopoverInput::Open(
                subject_popover::PopoverOpenData {
                    subject_id,
                    name: sync.name,
                    has_interrogations: sync.has_interrogations,
                    summary_line: sync.summary_line,
                    periodicity_line: sync.periodicity_line,
                    week_pattern_line: sync.week_pattern_line,
                    enrollment_line: sync.enrollment_line,
                    periods: sync.periods,
                    associations_summary: sync.associations_summary,
                    bulk_scopes: sync.bulk_scopes,
                    can_move_left: sync.can_move_left,
                    can_move_right: sync.can_move_right,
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
            StudentsHitTarget::None => {}
            StudentsHitTarget::Cell(student_id, subject_id) => match self.mode {
                DisplayMode::AllPeriods => {
                    match self.build_cell_popover_sync_data(student_id, subject_id) {
                        Some(sync) => {
                            self.cell_popover
                                .sender()
                                .send(cell_popover::PopoverInput::Sync(sync))
                                .unwrap();
                        }
                        None => {
                            self.close_open_popover();
                        }
                    }
                }
                DisplayMode::SinglePeriod => {
                    match self.build_period_cell_popover_sync_data(student_id, subject_id) {
                        Some((_period_id, sync)) => {
                            self.period_cell_popover
                                .sender()
                                .send(period_cell_popover::PopoverInput::Sync(sync))
                                .unwrap();
                        }
                        None => {
                            self.close_open_popover();
                        }
                    }
                }
            },
            StudentsHitTarget::StudentRow(student_id) => {
                match build_student_popover_sync_data(&self.params, student_id) {
                    Some(sync) => {
                        self.student_popover
                            .sender()
                            .send(student_popover::PopoverInput::Sync(sync))
                            .unwrap();
                    }
                    None => {
                        self.close_open_popover();
                    }
                }
            }
            StudentsHitTarget::StudentsHeader => {
                self.students_header_popover
                    .sender()
                    .send(students_header_popover::PopoverInput::Sync(
                        students_header_popover::PopoverSyncData {
                            summary: self.grid_model.students_header_summary(),
                        },
                    ))
                    .unwrap();
            }
            StudentsHitTarget::SubjectHeader(subject_id) => {
                match self.build_subject_popover_sync_data(subject_id) {
                    Some(sync) => {
                        self.subject_popover
                            .sender()
                            .send(subject_popover::PopoverInput::Sync(sync))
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
