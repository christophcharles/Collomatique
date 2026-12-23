//! Shared entity-editing dialogs hosted once at the editor level.
//!
//! Nothing here is visible. The component owns no widget of its own — its root
//! is an unattached, invisible box — and hosts the six entity-editing dialog
//! controllers (`select_start_date`, `period_duration`, `period_cut`,
//! `subject_params`, `teachers::dialog`, `slot_params`) so that any panel
//! (such as the colloscope direct-editing UI) can request an entity edit
//! without duplicating dialog controllers or knowing how the dialogs map back
//! to [`UpdateOp`]s.

use std::collections::BTreeMap;

use gtk::prelude::WidgetExt;
use relm4::gtk;
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, SimpleComponent,
};

use collomatique_ops::{
    GeneralPlanningUpdateOp, SlotsUpdateOp, SubjectsUpdateOp, TeachersUpdateOp, UpdateOp,
    WeekPatternsUpdateOp,
};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::slots::Slot;
use collomatique_state_colloscopes::subjects::SubjectParameters;
use collomatique_state_colloscopes::teachers::Teacher;
use collomatique_state_colloscopes::{PeriodId, SlotId, SubjectId, TeacherId, WeekPatternId};

use crate::editor::PanelNumbers;
use crate::editor::general_planning::{period_cut, period_duration, select_start_date};
use crate::editor::slots::slot_params;
use crate::editor::subjects::subject_params;
use crate::editor::teachers::dialog as teacher_dialog;
use crate::editor::week_patterns::WeekPatternContext;

#[derive(Debug, Clone)]
pub enum DirectEditRequest {
    EditFirstWeek,
    AddPeriod,
    EditPeriodDuration(PeriodId),
    CutPeriod(PeriodId),
    AddSubject,
    EditSubject(SubjectId),
    AddTeacher,
    EditTeacher(TeacherId),
    AddSlot(SubjectId),
    EditSlot(SlotId),
}

#[derive(Debug)]
pub enum EntityDialogsInput {
    Update(Parameters, WeekPatternContext),
    Open(DirectEditRequest, PanelNumbers),
    FirstWeekAccepted(Option<collomatique_time::WeekStart>),
    PeriodDurationAccepted(usize),
    PeriodCutAccepted(usize),
    SubjectParamsAccepted(SubjectParameters, Option<WeekPatternId>),
    TeacherAccepted(Teacher),
    SlotParamsAccepted(Slot),
    WeekPatternOp(WeekPatternsUpdateOp),
    PresentParent,
}

#[derive(Debug)]
pub enum EntityDialogsOutput {
    UpdateOp(UpdateOp, PanelNumbers),
    PresentParent,
}

#[derive(Debug)]
enum ActiveEditKind {
    EditFirstWeek,
    AddPeriod,
    EditPeriodDuration(PeriodId),
    CutPeriod(PeriodId),
    AddSubject,
    EditSubject(SubjectId),
    AddTeacher,
    EditTeacher(TeacherId),
    AddSlot(SubjectId),
    EditSlot(SlotId),
}

#[derive(Debug)]
struct ActiveEdit {
    kind: ActiveEditKind,
    panel: PanelNumbers,
}

pub struct EntityDialogs {
    params: Parameters,
    week_pattern_ctx: WeekPatternContext,
    active_edit: Option<ActiveEdit>,

    select_start_date_dialog: Controller<select_start_date::Dialog>,
    period_duration_dialog: Controller<period_duration::Dialog>,
    period_cut_dialog: Controller<period_cut::Dialog>,
    subject_params_dialog: Controller<subject_params::Dialog>,
    teacher_dialog: Controller<teacher_dialog::Dialog>,
    slot_params_dialog: Controller<slot_params::Dialog>,
}

impl EntityDialogs {
    fn filter_teachers(&self, subject_id: SubjectId) -> BTreeMap<TeacherId, Teacher> {
        self.params
            .teachers
            .teacher_map
            .iter()
            .filter_map(|(teacher_id, teacher)| {
                if teacher.subjects.contains(&subject_id) {
                    Some((teacher_id, teacher.clone()))
                } else {
                    None
                }
            })
            .collect()
    }
}

#[relm4::component(pub)]
impl SimpleComponent for EntityDialogs {
    type Init = gtk::Widget;
    type Input = EntityDialogsInput;
    type Output = EntityDialogsOutput;

    view! {
        // Never attached to anything: this component exists for its dialogs alone.
        #[root]
        gtk::Box {
            set_visible: false,
        }
    }

    fn init(
        parent: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let select_start_date_dialog = select_start_date::Dialog::builder()
            .transient_for(&parent)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                select_start_date::DialogOutput::Accepted(date) => {
                    EntityDialogsInput::FirstWeekAccepted(date)
                }
                select_start_date::DialogOutput::PresentParent => EntityDialogsInput::PresentParent,
            });

        let period_duration_dialog = period_duration::Dialog::builder()
            .transient_for(&parent)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                period_duration::DialogOutput::Accepted(week_count) => {
                    EntityDialogsInput::PeriodDurationAccepted(week_count)
                }
                period_duration::DialogOutput::PresentParent => EntityDialogsInput::PresentParent,
            });

        let period_cut_dialog = period_cut::Dialog::builder()
            .transient_for(&parent)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                period_cut::DialogOutput::Accepted(week_count) => {
                    EntityDialogsInput::PeriodCutAccepted(week_count)
                }
                period_cut::DialogOutput::PresentParent => EntityDialogsInput::PresentParent,
            });

        let subject_params_dialog = subject_params::Dialog::builder()
            .transient_for(&parent)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                subject_params::DialogOutput::Accepted(params, week_pattern) => {
                    EntityDialogsInput::SubjectParamsAccepted(params, week_pattern)
                }
                subject_params::DialogOutput::WeekPatternOp(op) => {
                    EntityDialogsInput::WeekPatternOp(op)
                }
                subject_params::DialogOutput::PresentParent => EntityDialogsInput::PresentParent,
            });

        let teacher_dialog = teacher_dialog::Dialog::builder()
            .transient_for(&parent)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                teacher_dialog::DialogOutput::Accepted(teacher) => {
                    EntityDialogsInput::TeacherAccepted(teacher)
                }
                teacher_dialog::DialogOutput::PresentParent => EntityDialogsInput::PresentParent,
            });

        let slot_params_dialog = slot_params::Dialog::builder()
            .transient_for(&parent)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                slot_params::DialogOutput::Accepted(slot) => {
                    EntityDialogsInput::SlotParamsAccepted(slot)
                }
                slot_params::DialogOutput::WeekPatternOp(op) => {
                    EntityDialogsInput::WeekPatternOp(op)
                }
                slot_params::DialogOutput::PresentParent => EntityDialogsInput::PresentParent,
            });

        let model = EntityDialogs {
            params: Parameters::default(),
            week_pattern_ctx: WeekPatternContext::default(),
            active_edit: None,
            select_start_date_dialog,
            period_duration_dialog,
            period_cut_dialog,
            subject_params_dialog,
            teacher_dialog,
            slot_params_dialog,
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        match msg {
            EntityDialogsInput::Update(params, week_pattern_ctx) => {
                self.params = params;
                self.week_pattern_ctx = week_pattern_ctx;

                self.subject_params_dialog
                    .sender()
                    .send(subject_params::DialogInput::RefreshWeekPatterns(
                        self.week_pattern_ctx.clone(),
                    ))
                    .unwrap();
                self.slot_params_dialog
                    .sender()
                    .send(slot_params::DialogInput::RefreshWeekPatterns(
                        self.week_pattern_ctx.clone(),
                    ))
                    .unwrap();
            }
            EntityDialogsInput::Open(request, panel) => match request {
                DirectEditRequest::EditFirstWeek => {
                    self.active_edit = Some(ActiveEdit {
                        kind: ActiveEditKind::EditFirstWeek,
                        panel,
                    });
                    self.select_start_date_dialog
                        .sender()
                        .send(select_start_date::DialogInput::Show(
                            self.params.periods.first_week.clone(),
                        ))
                        .unwrap();
                }
                DirectEditRequest::AddPeriod => {
                    self.active_edit = Some(ActiveEdit {
                        kind: ActiveEditKind::AddPeriod,
                        panel,
                    });
                    self.period_duration_dialog
                        .sender()
                        .send(period_duration::DialogInput::Show(10))
                        .unwrap();
                }
                DirectEditRequest::EditPeriodDuration(period_id) => {
                    if self
                        .params
                        .periods
                        .find_period_position(period_id)
                        .is_none()
                    {
                        return;
                    }
                    let current_week_count = self
                        .params
                        .weeks
                        .week_count_for_period(period_id)
                        .unwrap_or(0);
                    self.active_edit = Some(ActiveEdit {
                        kind: ActiveEditKind::EditPeriodDuration(period_id),
                        panel,
                    });
                    self.period_duration_dialog
                        .sender()
                        .send(period_duration::DialogInput::Show(current_week_count))
                        .unwrap();
                }
                DirectEditRequest::CutPeriod(period_id) => {
                    if self
                        .params
                        .periods
                        .find_period_position(period_id)
                        .is_none()
                    {
                        return;
                    }
                    let current_week_count = self
                        .params
                        .weeks
                        .week_count_for_period(period_id)
                        .unwrap_or(0);
                    self.active_edit = Some(ActiveEdit {
                        kind: ActiveEditKind::CutPeriod(period_id),
                        panel,
                    });
                    self.period_cut_dialog
                        .sender()
                        .send(period_cut::DialogInput::Show(current_week_count))
                        .unwrap();
                }
                DirectEditRequest::AddSubject => {
                    self.active_edit = Some(ActiveEdit {
                        kind: ActiveEditKind::AddSubject,
                        panel,
                    });
                    self.subject_params_dialog
                        .sender()
                        .send(subject_params::DialogInput::Show(
                            self.week_pattern_ctx.periods.first_week.clone(),
                            self.week_pattern_ctx.clone(),
                            None,
                            SubjectParameters::default(),
                            None,
                        ))
                        .unwrap();
                }
                DirectEditRequest::EditSubject(subject_id) => {
                    let Some(current_subject) = self.params.subjects.find_subject(subject_id)
                    else {
                        return;
                    };
                    self.active_edit = Some(ActiveEdit {
                        kind: ActiveEditKind::EditSubject(subject_id),
                        panel,
                    });
                    self.subject_params_dialog
                        .sender()
                        .send(subject_params::DialogInput::Show(
                            self.week_pattern_ctx.periods.first_week.clone(),
                            self.week_pattern_ctx.clone(),
                            Some(subject_id),
                            current_subject.parameters.clone(),
                            current_subject.week_pattern,
                        ))
                        .unwrap();
                }
                DirectEditRequest::AddTeacher => {
                    self.active_edit = Some(ActiveEdit {
                        kind: ActiveEditKind::AddTeacher,
                        panel,
                    });
                    self.teacher_dialog
                        .sender()
                        .send(teacher_dialog::DialogInput::Show(
                            self.params.subjects.clone(),
                            Teacher::default(),
                        ))
                        .unwrap();
                }
                DirectEditRequest::EditTeacher(teacher_id) => {
                    let Some(teacher_data) = self.params.teachers.teacher_map.get(&teacher_id)
                    else {
                        return;
                    };
                    self.active_edit = Some(ActiveEdit {
                        kind: ActiveEditKind::EditTeacher(teacher_id),
                        panel,
                    });
                    self.teacher_dialog
                        .sender()
                        .send(teacher_dialog::DialogInput::Show(
                            self.params.subjects.clone(),
                            teacher_data.clone(),
                        ))
                        .unwrap();
                }
                DirectEditRequest::AddSlot(subject_id) => {
                    let Some(subject) = self.params.subjects.find_subject(subject_id) else {
                        return;
                    };
                    if subject.parameters.interrogation_parameters.is_none() {
                        return;
                    }
                    let teachers = self.filter_teachers(subject_id);
                    let Some((&teacher_id, _)) = teachers.iter().next() else {
                        return;
                    };
                    let default_slot = Slot {
                        subject_id,
                        teacher_id,
                        start_time: collomatique_time::SlotStart {
                            weekday: collomatique_time::Weekday(chrono::Weekday::Mon),
                            start_time: collomatique_time::WholeMinuteTime::new(
                                chrono::NaiveTime::from_hms_opt(18, 0, 0).unwrap(),
                            )
                            .unwrap(),
                        },
                        extra_info: String::new(),
                        week_pattern: None,
                        cost: 0,
                    };
                    self.active_edit = Some(ActiveEdit {
                        kind: ActiveEditKind::AddSlot(subject_id),
                        panel,
                    });
                    self.slot_params_dialog
                        .sender()
                        .send(slot_params::DialogInput::Show(
                            subject.parameters.name.clone(),
                            teachers,
                            self.week_pattern_ctx.clone(),
                            None,
                            default_slot,
                        ))
                        .unwrap();
                }
                DirectEditRequest::EditSlot(slot_id) => {
                    let Some(current_slot) = self.params.slots.find_slot(slot_id).cloned() else {
                        return;
                    };
                    let Some((subject_id, _pos)) =
                        self.params.slots.find_slot_subject_and_position(slot_id)
                    else {
                        return;
                    };
                    let Some(subject) = self.params.subjects.find_subject(subject_id) else {
                        return;
                    };
                    let teachers = self.filter_teachers(subject_id);
                    if teachers.is_empty() {
                        return;
                    }
                    self.active_edit = Some(ActiveEdit {
                        kind: ActiveEditKind::EditSlot(slot_id),
                        panel,
                    });
                    self.slot_params_dialog
                        .sender()
                        .send(slot_params::DialogInput::Show(
                            subject.parameters.name.clone(),
                            teachers,
                            self.week_pattern_ctx.clone(),
                            Some(slot_id),
                            current_slot,
                        ))
                        .unwrap();
                }
            },
            EntityDialogsInput::FirstWeekAccepted(date) => {
                let Some(ActiveEdit {
                    kind: ActiveEditKind::EditFirstWeek,
                    panel,
                }) = self.active_edit.take()
                else {
                    return;
                };
                if self.params.periods.first_week == date {
                    return;
                }
                let op = match date {
                    Some(date) => GeneralPlanningUpdateOp::UpdateFirstWeek(date),
                    None => GeneralPlanningUpdateOp::DeleteFirstWeek,
                };
                sender
                    .output(EntityDialogsOutput::UpdateOp(
                        UpdateOp::GeneralPlanning(op),
                        panel,
                    ))
                    .unwrap();
            }
            EntityDialogsInput::PeriodDurationAccepted(week_count) => {
                let Some(ActiveEdit { kind, panel }) = self.active_edit.take() else {
                    return;
                };
                let op = match kind {
                    ActiveEditKind::AddPeriod => GeneralPlanningUpdateOp::AddNewPeriod(week_count),
                    ActiveEditKind::EditPeriodDuration(period_id) => {
                        GeneralPlanningUpdateOp::UpdatePeriodWeekCount(period_id, week_count)
                    }
                    _ => return,
                };
                sender
                    .output(EntityDialogsOutput::UpdateOp(
                        UpdateOp::GeneralPlanning(op),
                        panel,
                    ))
                    .unwrap();
            }
            EntityDialogsInput::PeriodCutAccepted(week_count) => {
                let Some(ActiveEdit {
                    kind: ActiveEditKind::CutPeriod(period_id),
                    panel,
                }) = self.active_edit.take()
                else {
                    return;
                };
                sender
                    .output(EntityDialogsOutput::UpdateOp(
                        UpdateOp::GeneralPlanning(GeneralPlanningUpdateOp::CutPeriod(
                            period_id, week_count,
                        )),
                        panel,
                    ))
                    .unwrap();
            }
            EntityDialogsInput::SubjectParamsAccepted(params, week_pattern) => {
                let Some(ActiveEdit { kind, panel }) = self.active_edit.take() else {
                    return;
                };
                let op = match kind {
                    ActiveEditKind::AddSubject => {
                        SubjectsUpdateOp::AddNewSubject(params, week_pattern)
                    }
                    ActiveEditKind::EditSubject(subject_id) => {
                        SubjectsUpdateOp::UpdateSubject(subject_id, params, week_pattern)
                    }
                    _ => return,
                };
                sender
                    .output(EntityDialogsOutput::UpdateOp(UpdateOp::Subjects(op), panel))
                    .unwrap();
            }
            EntityDialogsInput::TeacherAccepted(teacher_data) => {
                let Some(ActiveEdit { kind, panel }) = self.active_edit.take() else {
                    return;
                };
                let op = match kind {
                    ActiveEditKind::AddTeacher => TeachersUpdateOp::AddNewTeacher(teacher_data),
                    ActiveEditKind::EditTeacher(teacher_id) => {
                        TeachersUpdateOp::UpdateTeacher(teacher_id, teacher_data)
                    }
                    _ => return,
                };
                sender
                    .output(EntityDialogsOutput::UpdateOp(UpdateOp::Teachers(op), panel))
                    .unwrap();
            }
            EntityDialogsInput::SlotParamsAccepted(slot) => {
                let Some(ActiveEdit { kind, panel }) = self.active_edit.take() else {
                    return;
                };
                let op = match kind {
                    ActiveEditKind::AddSlot(subject_id) => {
                        SlotsUpdateOp::AddNewSlot(subject_id, slot)
                    }
                    ActiveEditKind::EditSlot(slot_id) => SlotsUpdateOp::UpdateSlot(slot_id, slot),
                    _ => return,
                };
                sender
                    .output(EntityDialogsOutput::UpdateOp(UpdateOp::Slots(op), panel))
                    .unwrap();
            }
            EntityDialogsInput::WeekPatternOp(op) => {
                sender
                    .output(EntityDialogsOutput::UpdateOp(
                        UpdateOp::WeekPatterns(op),
                        PanelNumbers::WeekPatterns,
                    ))
                    .unwrap();
            }
            EntityDialogsInput::PresentParent => {
                // Dialogs emit PresentParent before Accepted, so active_edit
                // must not be cleared here.
                sender.output(EntityDialogsOutput::PresentParent).unwrap();
            }
        }
    }
}
