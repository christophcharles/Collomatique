use std::cell::Cell;
use std::collections::BTreeSet;

use gtk::prelude::{
    BoxExt, ButtonExt, Cast, CastNone, EventControllerExt, GestureSingleExt, GridExt, GtkWindowExt,
    ObjectExt, OrientableExt, WidgetExt,
};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::{GeneralPlanningUpdateOp, StudentsUpdateOp, UpdateOp};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::{PeriodId, StudentId};

use crate::editor::duplicate_period_dialog;
use crate::editor::entity_dialogs::DirectEditRequest;

use super::contact_popover::{self, ContactField};
use super::info_canvas::StudentsInfoCanvas;
use super::info_layout::InfoHitTarget;
use super::info_model::StudentsInfoModel;
use super::period_popover;
use super::presence_popover;
use super::student_popover::{
    self, build_student_period_presence_op, build_student_popover_sync_data,
};
use super::students_header_popover;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverKind {
    Student,
    StudentsHeader,
    Contact,
    Period,
    Presence,
}

impl InfoHitTarget {
    fn popover_kind(self) -> Option<PopoverKind> {
        match self {
            Self::None => None,
            Self::StudentRow(_) => Some(PopoverKind::Student),
            Self::StudentsHeader => Some(PopoverKind::StudentsHeader),
            Self::EmailCell(_) | Self::TelCell(_) => Some(PopoverKind::Contact),
            Self::PeriodHeader(_) => Some(PopoverKind::Period),
            Self::PeriodCell(_, _) => Some(PopoverKind::Presence),
        }
    }
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum DisplayInput {
    Update(Parameters),
    SetFrozen(bool),
    SetZoom(f64),
    TargetClicked(InfoHitTarget, gtk::gdk::Rectangle),
    CanvasScrolled,
    WindowPressedOutsidePopover,
    DismissPopover,
    AddStudentClicked,
    OpenImportClicked,
    StudentSetPeriodPresence(StudentId, PeriodId, bool),
    StudentEdit(StudentId),
    StudentDelete(StudentId),
    ContactSave(StudentId, ContactField, Option<String>),
    PeriodMergeWithPrevious(PeriodId),
    PeriodCut(PeriodId),
    PeriodEditDuration(PeriodId),
    PeriodDuplicate(PeriodId),
    PeriodConfigurePeriods,
    PeriodDelete(PeriodId),
    DuplicatePeriodAccepted(PeriodId, BTreeSet<PeriodId>),
    PresentParent,
    PopoverClosed(PopoverKind),
}

#[derive(Debug)]
pub enum DisplayOutput {
    UpdateOp(UpdateOp),
    DirectEdit(DirectEditRequest),
    OpenImportPanel,
    OpenGeneralPlanning,
    PresentParent,
    ZoomChanged(f64),
}

pub struct Display {
    params: Parameters,
    info_model: StudentsInfoModel,
    canvas: StudentsInfoCanvas,
    student_popover: Controller<student_popover::Popover>,
    students_header_popover: Controller<students_header_popover::Popover>,
    contact_popover: Controller<contact_popover::Popover>,
    period_popover: Controller<period_popover::Popover>,
    presence_popover: Controller<presence_popover::Popover>,
    duplicate_period_dialog: Controller<duplicate_period_dialog::Dialog>,
    open_popover: Option<InfoHitTarget>,
    dismissed_target_on_press: Option<InfoHitTarget>,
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
                set_visible: !model.info_model.students.is_empty(),

                gtk::Grid {
                    set_hexpand: true,
                    set_vexpand: true,

                    #[local_ref]
                    attach[0, 0, 1, 1] = canvas_widget -> StudentsInfoCanvas {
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
                set_visible: model.info_model.students.is_empty(),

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
                            set_label: "Ajoutez un premier élève ou importez une liste pour gérer les coordonnées et les présences par période.",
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
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let canvas = StudentsInfoCanvas::new();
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
        {
            let output_sender = sender.output_sender().clone();
            canvas.set_on_zoom_changed(move |zoom| {
                output_sender.emit(DisplayOutput::ZoomChanged(zoom));
            });
        }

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

        let contact_popover =
            contact_popover::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    contact_popover::PopoverOutput::Save(student_id, field, new_value) => {
                        DisplayInput::ContactSave(student_id, field, new_value)
                    }
                    contact_popover::PopoverOutput::Closed => {
                        DisplayInput::PopoverClosed(PopoverKind::Contact)
                    }
                });

        let period_popover =
            period_popover::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    period_popover::PeriodPopoverOutput::MergeWithPrevious(period_id) => {
                        DisplayInput::PeriodMergeWithPrevious(period_id)
                    }
                    period_popover::PeriodPopoverOutput::Cut(period_id) => {
                        DisplayInput::PeriodCut(period_id)
                    }
                    period_popover::PeriodPopoverOutput::EditDuration(period_id) => {
                        DisplayInput::PeriodEditDuration(period_id)
                    }
                    period_popover::PeriodPopoverOutput::Duplicate(period_id) => {
                        DisplayInput::PeriodDuplicate(period_id)
                    }
                    period_popover::PeriodPopoverOutput::ConfigurePeriods => {
                        DisplayInput::PeriodConfigurePeriods
                    }
                    period_popover::PeriodPopoverOutput::Delete(period_id) => {
                        DisplayInput::PeriodDelete(period_id)
                    }
                    period_popover::PeriodPopoverOutput::Closed => {
                        DisplayInput::PopoverClosed(PopoverKind::Period)
                    }
                });

        let presence_popover =
            presence_popover::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    presence_popover::PopoverOutput::SetPresent(student_id, period_id, present) => {
                        DisplayInput::StudentSetPeriodPresence(student_id, period_id, present)
                    }
                    presence_popover::PopoverOutput::Closed => {
                        DisplayInput::PopoverClosed(PopoverKind::Presence)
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
            info_model: StudentsInfoModel::default(),
            canvas,
            student_popover,
            students_header_popover,
            contact_popover,
            period_popover,
            presence_popover,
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

        let student_widget = model.student_popover.widget().clone();
        let header_widget = model.students_header_popover.widget().clone();
        let contact_widget = model.contact_popover.widget().clone();
        let period_widget = model.period_popover.widget().clone();
        let presence_widget = model.presence_popover.widget().clone();
        student_widget.set_parent(&model.canvas);
        header_widget.set_parent(&model.canvas);
        contact_widget.set_parent(&model.canvas);
        period_widget.set_parent(&model.canvas);
        presence_widget.set_parent(&model.canvas);

        let popover_weaks = vec![
            student_widget.upcast_ref::<gtk::Widget>().downgrade(),
            header_widget.upcast_ref::<gtk::Widget>().downgrade(),
            contact_widget.upcast_ref::<gtk::Widget>().downgrade(),
            period_widget.upcast_ref::<gtk::Widget>().downgrade(),
            presence_widget.upcast_ref::<gtk::Widget>().downgrade(),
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
                self.info_model = StudentsInfoModel::from_document(&self.params);
                self.canvas.set_model(self.info_model.clone());
                if self.info_model.students.is_empty() {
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
            DisplayInput::TargetClicked(target, pointing_to) => {
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                match target {
                    InfoHitTarget::None => {}
                    InfoHitTarget::StudentsHeader => {
                        self.open_popover_for_students_header(pointing_to);
                    }
                    InfoHitTarget::StudentRow(student_id) => {
                        self.open_popover_for_student(student_id, pointing_to);
                    }
                    InfoHitTarget::EmailCell(student_id) => {
                        self.open_popover_for_contact(student_id, ContactField::Email, pointing_to);
                    }
                    InfoHitTarget::TelCell(student_id) => {
                        self.open_popover_for_contact(student_id, ContactField::Tel, pointing_to);
                    }
                    InfoHitTarget::PeriodHeader(period_id) => {
                        self.open_popover_for_period(period_id, pointing_to);
                    }
                    InfoHitTarget::PeriodCell(student_id, period_id) => {
                        self.open_popover_for_presence(student_id, period_id, pointing_to);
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
            DisplayInput::ContactSave(student_id, field, new_value) => {
                let Some(mut updated) = self.params.students.student_map.get(&student_id).cloned()
                else {
                    return;
                };
                let parsed = new_value.and_then(|s| non_empty_string::NonEmptyString::new(s).ok());
                match field {
                    ContactField::Email => {
                        if updated.desc.email == parsed {
                            return;
                        }
                        updated.desc.email = parsed;
                    }
                    ContactField::Tel => {
                        if updated.desc.tel == parsed {
                            return;
                        }
                        updated.desc.tel = parsed;
                    }
                }
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Students(
                        StudentsUpdateOp::UpdateStudent(student_id, updated),
                    )))
                    .unwrap();
            }
            DisplayInput::PeriodMergeWithPrevious(period_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::GeneralPlanning(
                        GeneralPlanningUpdateOp::MergeWithPreviousPeriod(period_id),
                    )))
                    .unwrap();
            }
            DisplayInput::PeriodCut(period_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::CutPeriod(
                        period_id,
                    )))
                    .unwrap();
            }
            DisplayInput::PeriodEditDuration(period_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(
                        DirectEditRequest::EditPeriodDuration(period_id),
                    ))
                    .unwrap();
            }
            DisplayInput::PeriodDuplicate(source_period_id) => {
                if let Some(data) = self
                    .info_model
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
                    .output(DisplayOutput::UpdateOp(UpdateOp::Students(
                        StudentsUpdateOp::DuplicatePeriodPresence(source_id, targets),
                    )))
                    .unwrap();
            }
            DisplayInput::PresentParent => {
                sender.output(DisplayOutput::PresentParent).unwrap();
            }
            DisplayInput::PeriodConfigurePeriods => {
                sender.output(DisplayOutput::OpenGeneralPlanning).unwrap();
            }
            DisplayInput::PeriodDelete(period_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::GeneralPlanning(
                        GeneralPlanningUpdateOp::DeletePeriodAndWeeks(period_id),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverClosed(kind) => {
                if self.open_popover.and_then(InfoHitTarget::popover_kind) == Some(kind) {
                    self.open_popover = None;
                    self.dismissed_target_on_press = None;
                    self.canvas.set_open_target(None);
                }
            }
        }
    }
}

impl Display {
    fn close_popover_kind(&self, kind: PopoverKind) {
        match kind {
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
            PopoverKind::Contact => {
                self.contact_popover
                    .sender()
                    .send(contact_popover::PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::Period => {
                self.period_popover
                    .sender()
                    .send(period_popover::PeriodPopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::Presence => {
                self.presence_popover
                    .sender()
                    .send(presence_popover::PopoverInput::Close)
                    .unwrap();
            }
        }
    }

    fn close_open_popover(&mut self) -> Option<InfoHitTarget> {
        let prev = self.open_popover.take()?;
        self.canvas.set_open_target(None);
        if let Some(kind) = prev.popover_kind() {
            self.close_popover_kind(kind);
        }
        Some(prev)
    }

    fn build_contact_popover_sync_data(
        &self,
        student_id: StudentId,
        field: ContactField,
    ) -> Option<contact_popover::ContactPopoverSyncData> {
        let student = self.params.students.student_map.get(&student_id)?;
        let current_value = match field {
            ContactField::Email => student.desc.email.as_ref().map(|e| e.to_string()),
            ContactField::Tel => student.desc.tel.as_ref().map(|t| t.to_string()),
        };
        Some(contact_popover::ContactPopoverSyncData {
            student_name: format!("{} {}", student.desc.firstname, student.desc.surname),
            current_value,
        })
    }

    fn build_period_popover_sync_data(
        &self,
        period_id: PeriodId,
    ) -> Option<period_popover::PeriodPopoverSyncData> {
        let col_idx = self.info_model.find_period(period_id)?;
        let period = self.info_model.periods.get(col_idx)?;
        let week_count = self
            .params
            .weeks
            .week_count_for_period(period_id)
            .unwrap_or(0);
        Some(period_popover::PeriodPopoverSyncData {
            title: period.full_title.clone(),
            subtitle: period.subtitle.clone(),
            summary: self.info_model.period_presence_summary(col_idx),
            can_merge: period.index > 0,
            can_cut: week_count >= 2,
            can_duplicate: period.can_duplicate,
            duplicate_tooltip: period.duplicate_tooltip.clone(),
        })
    }

    fn build_presence_popover_sync_data(
        &self,
        student_id: StudentId,
        period_id: PeriodId,
    ) -> Option<presence_popover::PresencePopoverSyncData> {
        let student = self.params.students.student_map.get(&student_id)?;
        let col_idx = self.info_model.find_period(period_id)?;
        let period = self.info_model.periods.get(col_idx)?;
        let period_label = if period.subtitle.is_empty() {
            period.full_title.clone()
        } else {
            format!("{} · {}", period.full_title, period.subtitle)
        };
        Some(presence_popover::PresencePopoverSyncData {
            student_name: format!("{} {}", student.desc.firstname, student.desc.surname),
            period_label,
            present: !student.excluded_periods.contains(&period_id),
        })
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
        if let Some(prev_kind) = self.open_popover.and_then(InfoHitTarget::popover_kind)
            && prev_kind != PopoverKind::Student
        {
            self.close_popover_kind(prev_kind);
        }
        let target = InfoHitTarget::StudentRow(student_id);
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
        if let Some(prev_kind) = self.open_popover.and_then(InfoHitTarget::popover_kind)
            && prev_kind != PopoverKind::StudentsHeader
        {
            self.close_popover_kind(prev_kind);
        }
        let target = InfoHitTarget::StudentsHeader;
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.students_header_popover
            .sender()
            .send(students_header_popover::PopoverInput::Open(
                students_header_popover::PopoverOpenData {
                    summary: self.info_model.students_header_summary(),
                    pointing_to,
                },
            ))
            .unwrap();
    }

    fn open_popover_for_contact(
        &mut self,
        student_id: StudentId,
        field: ContactField,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync) = self.build_contact_popover_sync_data(student_id, field) else {
            self.close_open_popover();
            return;
        };
        if let Some(prev_kind) = self.open_popover.and_then(InfoHitTarget::popover_kind)
            && prev_kind != PopoverKind::Contact
        {
            self.close_popover_kind(prev_kind);
        }
        let target = match field {
            ContactField::Email => InfoHitTarget::EmailCell(student_id),
            ContactField::Tel => InfoHitTarget::TelCell(student_id),
        };
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.contact_popover
            .sender()
            .send(contact_popover::PopoverInput::Open(
                contact_popover::ContactPopoverOpenData {
                    student_id,
                    field,
                    student_name: sync.student_name,
                    current_value: sync.current_value,
                    pointing_to,
                },
            ))
            .unwrap();
    }

    fn open_popover_for_period(&mut self, period_id: PeriodId, pointing_to: gtk::gdk::Rectangle) {
        let Some(sync) = self.build_period_popover_sync_data(period_id) else {
            self.close_open_popover();
            return;
        };
        if let Some(prev_kind) = self.open_popover.and_then(InfoHitTarget::popover_kind)
            && prev_kind != PopoverKind::Period
        {
            self.close_popover_kind(prev_kind);
        }
        let target = InfoHitTarget::PeriodHeader(period_id);
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.period_popover
            .sender()
            .send(period_popover::PeriodPopoverInput::Open(
                period_popover::PeriodPopoverOpenData {
                    period_id,
                    title: sync.title,
                    subtitle: sync.subtitle,
                    summary: sync.summary,
                    can_merge: sync.can_merge,
                    can_cut: sync.can_cut,
                    can_duplicate: sync.can_duplicate,
                    duplicate_tooltip: sync.duplicate_tooltip,
                    pointing_to,
                },
            ))
            .unwrap();
    }

    fn open_popover_for_presence(
        &mut self,
        student_id: StudentId,
        period_id: PeriodId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync) = self.build_presence_popover_sync_data(student_id, period_id) else {
            self.close_open_popover();
            return;
        };
        if let Some(prev_kind) = self.open_popover.and_then(InfoHitTarget::popover_kind)
            && prev_kind != PopoverKind::Presence
        {
            self.close_popover_kind(prev_kind);
        }
        let target = InfoHitTarget::PeriodCell(student_id, period_id);
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.presence_popover
            .sender()
            .send(presence_popover::PopoverInput::Open(
                presence_popover::PresencePopoverOpenData {
                    student_id,
                    period_id,
                    student_name: sync.student_name,
                    period_label: sync.period_label,
                    present: sync.present,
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
            InfoHitTarget::None => {}
            InfoHitTarget::PeriodCell(student_id, period_id) => {
                match self.build_presence_popover_sync_data(student_id, period_id) {
                    Some(sync) => {
                        self.presence_popover
                            .sender()
                            .send(presence_popover::PopoverInput::Sync(sync))
                            .unwrap();
                    }
                    None => {
                        self.close_open_popover();
                    }
                }
            }
            InfoHitTarget::StudentRow(student_id) => {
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
            InfoHitTarget::StudentsHeader => {
                self.students_header_popover
                    .sender()
                    .send(students_header_popover::PopoverInput::Sync(
                        students_header_popover::PopoverSyncData {
                            summary: self.info_model.students_header_summary(),
                        },
                    ))
                    .unwrap();
            }
            InfoHitTarget::EmailCell(student_id) => {
                match self.build_contact_popover_sync_data(student_id, ContactField::Email) {
                    Some(sync) => {
                        self.contact_popover
                            .sender()
                            .send(contact_popover::PopoverInput::Sync(sync))
                            .unwrap();
                    }
                    None => {
                        self.close_open_popover();
                    }
                }
            }
            InfoHitTarget::TelCell(student_id) => {
                match self.build_contact_popover_sync_data(student_id, ContactField::Tel) {
                    Some(sync) => {
                        self.contact_popover
                            .sender()
                            .send(contact_popover::PopoverInput::Sync(sync))
                            .unwrap();
                    }
                    None => {
                        self.close_open_popover();
                    }
                }
            }
            InfoHitTarget::PeriodHeader(period_id) => {
                match self.build_period_popover_sync_data(period_id) {
                    Some(sync) => {
                        self.period_popover
                            .sender()
                            .send(period_popover::PeriodPopoverInput::Sync(sync))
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
