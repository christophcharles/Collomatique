use gtk::prelude::{
    BoxExt, ButtonExt, Cast, CastNone, EventControllerExt, GestureSingleExt, GridExt, GtkWindowExt,
    ObjectExt, OrientableExt, WidgetExt,
};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use collomatique_ops::{
    ColloscopeUpdateOp, DisplayConfigUpdateOp, GeneralPlanningUpdateOp, SlotsUpdateOp,
    SubjectsUpdateOp, TeachersUpdateOp, UpdateOp,
};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::display_config::{Color, DisplayConfig};
use collomatique_state_colloscopes::subjects::{
    SubjectInterrogationParameters, SubjectPeriodicity, Subjects,
};
use collomatique_state_colloscopes::{
    GroupListId, PeriodId, SlotId, SubjectId, TeacherId, TextOrientation, WeekId,
};

use crate::editor::entity_dialogs::DirectEditRequest;

use super::popovers::interrogation::{
    self, PopoverGroupInfo, PopoverInput, PopoverOpenData, PopoverSyncData,
};
use super::popovers::{period, slot, subject, subjects_list, teachers_list, week};

mod grid_canvas;
mod grid_layout;
mod grid_model;

use grid_canvas::{ColloscopeGridCanvas, OpenPopoverTarget};
pub(crate) use grid_model::Rgb;
use grid_model::{
    GridModel, format_period_duration, format_slot_details, format_subjects_summary,
    format_teachers_summary,
};

/// Registers the lightweight CSS class used by the floating onboarding card
/// once per display, built from Libadwaita's semantic theme colors so the card
/// stands out cleanly over any colloscope canvas background.
fn ensure_onboarding_card_css() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| {
        if let Some(display) = gtk::gdk::Display::default() {
            let provider = gtk::CssProvider::new();
            #[allow(deprecated)]
            provider.load_from_data(
                ".colloscope-onboarding-card {\n\
                    background-color: @card_bg_color;\n\
                    border: 1px solid @borders;\n\
                    border-radius: 12px;\n\
                    box-shadow: 0 2px 10px rgba(0, 0, 0, 0.10), 0 0 1px rgba(0, 0, 0, 0.08);\n\
                }",
            );
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverKind {
    Interrogation,
    WeekColor,
    Period,
    Slot,
    Subject,
    TeachersList,
    SubjectsList,
}

impl OpenPopoverTarget {
    fn kind(self) -> PopoverKind {
        match self {
            Self::Cell(_, _) => PopoverKind::Interrogation,
            Self::WeekHeader(_) => PopoverKind::WeekColor,
            Self::PeriodHeader(_) => PopoverKind::Period,
            Self::SlotCell(_) => PopoverKind::Slot,
            Self::SubjectBlock(_) => PopoverKind::Subject,
            Self::TeachersCorner => PopoverKind::TeachersList,
            Self::SubjectsCorner => PopoverKind::SubjectsList,
        }
    }
}

#[derive(Debug)]
pub enum DisplayInput {
    Update(Parameters, Colloscope, DisplayConfig),
    SetFrozen(bool),
    SetZoom(f64),
    CanvasZoomChanged(f64),
    OnboardingPeriodsActionClicked,
    OnboardingAddSubjectClicked,
    OnboardingAddTeacherClicked,
    OpenImportPanelClicked,
    CellClicked(SlotId, WeekId, gtk::gdk::Rectangle),
    WeekHeaderClicked(WeekId, gtk::gdk::Rectangle),
    PeriodHeaderClicked(PeriodId, gtk::gdk::Rectangle),
    SlotCellClicked(SlotId, gtk::gdk::Rectangle),
    SubjectBlockClicked(SubjectId, gtk::gdk::Rectangle),
    EmptySubjectRowClicked(SubjectId, gtk::gdk::Rectangle),
    TeachersCornerClicked(gtk::gdk::Rectangle),
    SubjectsCornerClicked(gtk::gdk::Rectangle),
    SlotReordered(SlotId, usize),
    SubjectReordered(SubjectId, usize),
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
    PopoverEditFirstWeek,
    PopoverConfigurePeriods,
    PopoverDeletePeriod(PeriodId),
    PopoverEditTeacher(TeacherId),
    PopoverDeleteTeacher(TeacherId),
    PopoverAddTeacher,
    PopoverConfigureTeachers,
    PopoverSetSlotOrientation(SlotId, Option<TextOrientation>),
    PopoverEditSlot(SlotId),
    PopoverMoveSlotUp(SlotId),
    PopoverMoveSlotDown(SlotId),
    PopoverConfigureSlots,
    PopoverDeleteSlot(SlotId),
    PopoverSetSubjectPeriodStatus(SubjectId, PeriodId, bool),
    PopoverEditSubjectAssociations(SubjectId),
    PopoverEditSubject(SubjectId),
    PopoverAddSlot(SubjectId),
    PopoverMoveVisibleSubjectUp(SubjectId),
    PopoverMoveVisibleSubjectDown(SubjectId),
    PopoverMoveSubjectUp(SubjectId),
    PopoverMoveSubjectDown(SubjectId),
    PopoverDeleteSubject(SubjectId),
    PopoverAddSubject,
    PopoverConfigureSubjects,
    PopoverClosed(PopoverKind),
}

#[derive(Debug)]
pub enum DisplayOutput {
    UpdateOp(UpdateOp),
    DirectEdit(DirectEditRequest),
    ZoomChanged(f64),
    OpenImportPanel,
    OpenGeneralPlanning,
    OpenSubjects,
    OpenTeachers,
    OpenSlots,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PeriodsOnboardingState {
    NoPeriods,
    NoWeeks,
    Ready {
        period_count: usize,
        week_count: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnboardingHighlight {
    Periods,
    Subjects,
    Teachers,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OnboardingStatus {
    periods: PeriodsOnboardingState,
    interrogation_subject_count: usize,
    no_interrogation_subject_count: usize,
    teacher_count: usize,
}

impl Default for OnboardingStatus {
    fn default() -> Self {
        Self {
            periods: PeriodsOnboardingState::NoPeriods,
            interrogation_subject_count: 0,
            no_interrogation_subject_count: 0,
            teacher_count: 0,
        }
    }
}

impl OnboardingStatus {
    fn from_params(params: &Parameters) -> Self {
        let period_count = params.periods.period_ids().count();
        let week_count = params.count_weeks();
        let periods = if period_count == 0 {
            PeriodsOnboardingState::NoPeriods
        } else if week_count == 0 {
            PeriodsOnboardingState::NoWeeks
        } else {
            PeriodsOnboardingState::Ready {
                period_count,
                week_count,
            }
        };

        let mut interrogation_subject_count = 0usize;
        let mut no_interrogation_subject_count = 0usize;
        for (_, subject) in params.subjects.ordered_subject_list.iter() {
            if subject.parameters.interrogation_parameters.is_some() {
                interrogation_subject_count += 1;
            } else {
                no_interrogation_subject_count += 1;
            }
        }

        let teacher_count = params.teachers.teacher_map.len();

        Self {
            periods,
            interrogation_subject_count,
            no_interrogation_subject_count,
            teacher_count,
        }
    }

    fn periods_ready(&self) -> bool {
        matches!(self.periods, PeriodsOnboardingState::Ready { .. })
    }

    fn subjects_ready(&self) -> bool {
        self.interrogation_subject_count > 0
    }

    fn teachers_ready(&self) -> bool {
        self.teacher_count > 0
    }

    fn should_show_card(&self) -> bool {
        !self.periods_ready() || !self.subjects_ready() || !self.teachers_ready()
    }

    fn primary_step(&self) -> OnboardingHighlight {
        if !self.periods_ready() {
            OnboardingHighlight::Periods
        } else if !self.subjects_ready() {
            OnboardingHighlight::Subjects
        } else if !self.teachers_ready() {
            OnboardingHighlight::Teachers
        } else {
            OnboardingHighlight::None
        }
    }

    fn periods_icon(&self) -> &'static str {
        if self.periods_ready() {
            "emblem-ok-symbolic"
        } else {
            "x-office-calendar-symbolic"
        }
    }

    fn periods_summary(&self) -> String {
        match self.periods {
            PeriodsOnboardingState::NoPeriods => "Aucune période configurée".to_string(),
            PeriodsOnboardingState::NoWeeks => "Aucune semaine configurée".to_string(),
            PeriodsOnboardingState::Ready {
                period_count,
                week_count,
            } => {
                let p_word = if period_count == 1 {
                    "période"
                } else {
                    "périodes"
                };
                let w_word = if week_count == 1 {
                    "semaine"
                } else {
                    "semaines"
                };
                format!("{period_count} {p_word} · {week_count} {w_word}")
            }
        }
    }

    fn periods_action_label(&self) -> &'static str {
        match self.periods {
            PeriodsOnboardingState::NoWeeks => "Modifier…",
            _ => "Ajouter…",
        }
    }

    fn periods_action_tooltip(&self) -> &'static str {
        match self.periods {
            PeriodsOnboardingState::NoWeeks => "Modifier la durée de la période 1",
            _ => "Ajouter une première période",
        }
    }

    fn subjects_icon(&self) -> &'static str {
        if self.subjects_ready() {
            "emblem-ok-symbolic"
        } else {
            "accessories-dictionary-symbolic"
        }
    }

    fn subjects_summary(&self) -> String {
        match self.interrogation_subject_count {
            0 => match self.no_interrogation_subject_count {
                0 => "Aucune matière avec colles".to_string(),
                n => format!("Aucune matière avec colles ({n} sans colle)"),
            },
            1 => "1 matière avec colles".to_string(),
            n => format!("{n} matières avec colles"),
        }
    }

    fn teachers_icon(&self) -> &'static str {
        if self.teachers_ready() {
            "emblem-ok-symbolic"
        } else {
            "avatar-default-symbolic"
        }
    }

    fn teachers_summary(&self) -> String {
        match self.teacher_count {
            0 => "Aucun colleur configuré".to_string(),
            1 => "1 colleur".to_string(),
            n => format!("{n} colleurs"),
        }
    }
}

pub struct Display {
    params: Parameters,
    colloscope: Colloscope,
    display_config: DisplayConfig,

    onboarding: OnboardingStatus,
    grid_model: GridModel,
    canvas: ColloscopeGridCanvas,
    interrogation_popover: Controller<interrogation::Popover>,
    week_color_popover: Controller<week::Popover>,
    period_popover: Controller<period::Popover>,
    slot_popover: Controller<slot::Popover>,
    subject_popover: Controller<subject::Popover>,
    teachers_list_popover: Controller<teachers_list::Popover>,
    subjects_list_popover: Controller<subjects_list::Popover>,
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

                gtk::Grid {
                    set_hexpand: true,
                    set_vexpand: true,

                    attach[0, 0, 1, 1] = &gtk::Overlay {
                        set_hexpand: true,
                        set_vexpand: true,

                        #[local_ref]
                        canvas_widget -> ColloscopeGridCanvas {
                            set_hexpand: true,
                            set_vexpand: true,
                        },

                        add_overlay = &gtk::Box {
                            add_css_class: "colloscope-onboarding-card",
                            set_orientation: gtk::Orientation::Vertical,
                            set_halign: gtk::Align::Center,
                            set_valign: gtk::Align::Center,
                            set_hexpand: false,
                            set_vexpand: false,
                            set_width_request: 430,
                            set_margin_top: 16,
                            set_margin_bottom: 16,
                            set_margin_start: 16,
                            set_margin_end: 16,
                            #[watch]
                            set_visible: model.onboarding.should_show_card(),

                            gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 12,
                                set_margin_top: 20,
                                set_margin_bottom: 16,
                                set_margin_start: 20,
                                set_margin_end: 20,

                                // Header
                                gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_spacing: 4,

                                    gtk::Label {
                                        add_css_class: "title-4",
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Configurer le colloscope",
                                    },

                                    gtk::Label {
                                        add_css_class: "dimmed",
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_wrap: true,
                                        set_label: "Complétez ces étapes pour commencer à placer des créneaux de colle.",
                                    },
                                },

                                // Checklist rows
                                gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_spacing: 10,

                                    // Step 1: Periods
                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 12,
                                        set_valign: gtk::Align::Center,

                                        #[name(periods_status_icon)]
                                        gtk::Image {
                                            set_pixel_size: 18,
                                            set_valign: gtk::Align::Center,
                                            #[watch]
                                            set_icon_name: Some(model.onboarding.periods_icon()),
                                        },

                                        gtk::Box {
                                            set_orientation: gtk::Orientation::Vertical,
                                            set_spacing: 2,
                                            set_hexpand: true,
                                            set_valign: gtk::Align::Center,

                                            gtk::Label {
                                                add_css_class: "heading",
                                                set_use_markup: false,
                                                set_halign: gtk::Align::Start,
                                                set_xalign: 0.0,
                                                set_label: "Périodes",
                                            },

                                            gtk::Label {
                                                add_css_class: "dimmed",
                                                add_css_class: "caption",
                                                set_use_markup: false,
                                                set_halign: gtk::Align::Start,
                                                set_xalign: 0.0,
                                                #[watch]
                                                set_label: &model.onboarding.periods_summary(),
                                            },
                                        },

                                        #[name(periods_action_btn)]
                                        gtk::Button {
                                            set_valign: gtk::Align::Center,
                                            #[watch]
                                            set_visible: !model.onboarding.periods_ready(),
                                            #[watch]
                                            set_label: model.onboarding.periods_action_label(),
                                            #[watch]
                                            set_tooltip_text: Some(
                                                model.onboarding.periods_action_tooltip(),
                                            ),
                                            connect_clicked => DisplayInput::OnboardingPeriodsActionClicked,
                                        },
                                    },

                                    // Step 2: Subjects with interrogations
                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 12,
                                        set_valign: gtk::Align::Center,

                                        #[name(subjects_status_icon)]
                                        gtk::Image {
                                            set_pixel_size: 18,
                                            set_valign: gtk::Align::Center,
                                            #[watch]
                                            set_icon_name: Some(model.onboarding.subjects_icon()),
                                        },

                                        gtk::Box {
                                            set_orientation: gtk::Orientation::Vertical,
                                            set_spacing: 2,
                                            set_hexpand: true,
                                            set_valign: gtk::Align::Center,

                                            gtk::Label {
                                                add_css_class: "heading",
                                                set_use_markup: false,
                                                set_halign: gtk::Align::Start,
                                                set_xalign: 0.0,
                                                set_label: "Matières avec colles",
                                            },

                                            gtk::Label {
                                                add_css_class: "dimmed",
                                                add_css_class: "caption",
                                                set_use_markup: false,
                                                set_halign: gtk::Align::Start,
                                                set_xalign: 0.0,
                                                #[watch]
                                                set_label: &model.onboarding.subjects_summary(),
                                            },
                                        },

                                        #[name(subjects_action_btn)]
                                        gtk::Button {
                                            set_valign: gtk::Align::Center,
                                            set_label: "Ajouter…",
                                            set_tooltip_text: Some("Ajouter une nouvelle matière"),
                                            #[watch]
                                            set_visible: !model.onboarding.subjects_ready(),
                                            connect_clicked => DisplayInput::OnboardingAddSubjectClicked,
                                        },
                                    },

                                    // Step 3: Teachers
                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 12,
                                        set_valign: gtk::Align::Center,

                                        #[name(teachers_status_icon)]
                                        gtk::Image {
                                            set_pixel_size: 18,
                                            set_valign: gtk::Align::Center,
                                            #[watch]
                                            set_icon_name: Some(model.onboarding.teachers_icon()),
                                        },

                                        gtk::Box {
                                            set_orientation: gtk::Orientation::Vertical,
                                            set_spacing: 2,
                                            set_hexpand: true,
                                            set_valign: gtk::Align::Center,

                                            gtk::Label {
                                                add_css_class: "heading",
                                                set_use_markup: false,
                                                set_halign: gtk::Align::Start,
                                                set_xalign: 0.0,
                                                set_label: "Colleurs",
                                            },

                                            gtk::Label {
                                                add_css_class: "dimmed",
                                                add_css_class: "caption",
                                                set_use_markup: false,
                                                set_halign: gtk::Align::Start,
                                                set_xalign: 0.0,
                                                #[watch]
                                                set_label: &model.onboarding.teachers_summary(),
                                            },
                                        },

                                        #[name(teachers_action_btn)]
                                        gtk::Button {
                                            set_valign: gtk::Align::Center,
                                            set_label: "Ajouter…",
                                            set_tooltip_text: Some("Ajouter un nouveau colleur"),
                                            #[watch]
                                            set_visible: !model.onboarding.teachers_ready(),
                                            connect_clicked => DisplayInput::OnboardingAddTeacherClicked,
                                        },
                                    },
                                },

                                gtk::Separator {
                                    set_orientation: gtk::Orientation::Horizontal,
                                },

                                gtk::Button {
                                    add_css_class: "flat",
                                    set_halign: gtk::Align::Center,
                                    set_tooltip_text: Some(
                                        "Ouvrir le panneau Importer pour importer un document existant",
                                    ),
                                    connect_clicked => DisplayInput::OpenImportPanelClicked,

                                    adw::ButtonContent {
                                        set_icon_name: "document-open-symbolic",
                                        set_label: "Ou utiliser l'assistant d'importation…",
                                    },
                                },
                            },
                        },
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
        },
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        ensure_onboarding_card_css();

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
            canvas.set_on_slot_cell_clicked(move |slot_id, rect| {
                input_sender.emit(DisplayInput::SlotCellClicked(slot_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_subject_block_clicked(move |subject_id, rect| {
                input_sender.emit(DisplayInput::SubjectBlockClicked(subject_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_empty_subject_row_clicked(move |subject_id, rect| {
                input_sender.emit(DisplayInput::EmptySubjectRowClicked(subject_id, rect));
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
            canvas.set_on_subjects_corner_clicked(move |rect| {
                input_sender.emit(DisplayInput::SubjectsCornerClicked(rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_slot_reordered(move |slot_id, new_position| {
                input_sender.emit(DisplayInput::SlotReordered(slot_id, new_position));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_subject_reordered(move |subject_id, insert_idx| {
                input_sender.emit(DisplayInput::SubjectReordered(subject_id, insert_idx));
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
                    period::PopoverOutput::EditFirstWeek => DisplayInput::PopoverEditFirstWeek,
                    period::PopoverOutput::ConfigurePeriods => {
                        DisplayInput::PopoverConfigurePeriods
                    }
                    period::PopoverOutput::Delete(period_id) => {
                        DisplayInput::PopoverDeletePeriod(period_id)
                    }
                    period::PopoverOutput::Closed => {
                        DisplayInput::PopoverClosed(PopoverKind::Period)
                    }
                });

        let slot_popover =
            slot::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    slot::PopoverOutput::SetSlotOrientation(slot_id, orientation) => {
                        DisplayInput::PopoverSetSlotOrientation(slot_id, orientation)
                    }
                    slot::PopoverOutput::Edit(slot_id) => DisplayInput::PopoverEditSlot(slot_id),
                    slot::PopoverOutput::EditTeacher(teacher_id) => {
                        DisplayInput::PopoverEditTeacher(teacher_id)
                    }
                    slot::PopoverOutput::MoveUp(slot_id) => {
                        DisplayInput::PopoverMoveSlotUp(slot_id)
                    }
                    slot::PopoverOutput::MoveDown(slot_id) => {
                        DisplayInput::PopoverMoveSlotDown(slot_id)
                    }
                    slot::PopoverOutput::ConfigureSlots => DisplayInput::PopoverConfigureSlots,
                    slot::PopoverOutput::Delete(slot_id) => {
                        DisplayInput::PopoverDeleteSlot(slot_id)
                    }
                    slot::PopoverOutput::Closed => DisplayInput::PopoverClosed(PopoverKind::Slot),
                });

        let subject_popover = subject::Popover::builder().launch(()).forward(
            sender.input_sender(),
            |msg| match msg {
                subject::PopoverOutput::SetPeriodStatus(subject_id, period_id, active) => {
                    DisplayInput::PopoverSetSubjectPeriodStatus(subject_id, period_id, active)
                }
                subject::PopoverOutput::EditAssociations(subject_id) => {
                    DisplayInput::PopoverEditSubjectAssociations(subject_id)
                }
                subject::PopoverOutput::Edit(subject_id) => {
                    DisplayInput::PopoverEditSubject(subject_id)
                }
                subject::PopoverOutput::AddSlot(subject_id) => {
                    DisplayInput::PopoverAddSlot(subject_id)
                }
                subject::PopoverOutput::MoveUp(subject_id) => {
                    DisplayInput::PopoverMoveVisibleSubjectUp(subject_id)
                }
                subject::PopoverOutput::MoveDown(subject_id) => {
                    DisplayInput::PopoverMoveVisibleSubjectDown(subject_id)
                }
                subject::PopoverOutput::Delete(subject_id) => {
                    DisplayInput::PopoverDeleteSubject(subject_id)
                }
                subject::PopoverOutput::Closed => DisplayInput::PopoverClosed(PopoverKind::Subject),
            },
        );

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
                    teachers_list::PopoverOutput::ConfigureTeachers => {
                        DisplayInput::PopoverConfigureTeachers
                    }
                    teachers_list::PopoverOutput::Closed => {
                        DisplayInput::PopoverClosed(PopoverKind::TeachersList)
                    }
                });

        let subjects_list_popover =
            subjects_list::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    subjects_list::PopoverOutput::EditSubject(subject_id) => {
                        DisplayInput::PopoverEditSubject(subject_id)
                    }
                    subjects_list::PopoverOutput::MoveSubjectUp(subject_id) => {
                        DisplayInput::PopoverMoveSubjectUp(subject_id)
                    }
                    subjects_list::PopoverOutput::MoveSubjectDown(subject_id) => {
                        DisplayInput::PopoverMoveSubjectDown(subject_id)
                    }
                    subjects_list::PopoverOutput::DeleteSubject(subject_id) => {
                        DisplayInput::PopoverDeleteSubject(subject_id)
                    }
                    subjects_list::PopoverOutput::AddSubject => DisplayInput::PopoverAddSubject,
                    subjects_list::PopoverOutput::ConfigureSubjects => {
                        DisplayInput::PopoverConfigureSubjects
                    }
                    subjects_list::PopoverOutput::Closed => {
                        DisplayInput::PopoverClosed(PopoverKind::SubjectsList)
                    }
                });

        let model = Display {
            params: Parameters::default(),
            colloscope: Colloscope::default(),
            display_config: DisplayConfig::default(),
            onboarding: OnboardingStatus::default(),
            grid_model: GridModel::default(),
            canvas,
            interrogation_popover,
            week_color_popover,
            period_popover,
            slot_popover,
            subject_popover,
            teachers_list_popover,
            subjects_list_popover,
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

        let interrogation_widget = model.interrogation_popover.widget().clone();
        let week_color_widget = model.week_color_popover.widget().clone();
        let period_widget = model.period_popover.widget().clone();
        let slot_widget = model.slot_popover.widget().clone();
        let subject_widget = model.subject_popover.widget().clone();
        let teachers_list_widget = model.teachers_list_popover.widget().clone();
        let subjects_list_widget = model.subjects_list_popover.widget().clone();
        interrogation_widget.set_parent(&model.canvas);
        week_color_widget.set_parent(&model.canvas);
        period_widget.set_parent(&model.canvas);
        slot_widget.set_parent(&model.canvas);
        subject_widget.set_parent(&model.canvas);
        teachers_list_widget.set_parent(&model.canvas);
        subjects_list_widget.set_parent(&model.canvas);

        let popover_weaks: Vec<gtk::glib::WeakRef<gtk::Widget>> = vec![
            interrogation_widget.upcast_ref::<gtk::Widget>().downgrade(),
            week_color_widget.upcast_ref::<gtk::Widget>().downgrade(),
            period_widget.upcast_ref::<gtk::Widget>().downgrade(),
            slot_widget.upcast_ref::<gtk::Widget>().downgrade(),
            subject_widget.upcast_ref::<gtk::Widget>().downgrade(),
            teachers_list_widget.upcast_ref::<gtk::Widget>().downgrade(),
            subjects_list_widget.upcast_ref::<gtk::Widget>().downgrade(),
        ];

        model.canvas.connect_destroy(move |_| {
            interrogation_widget.unparent();
            week_color_widget.unparent();
            period_widget.unparent();
            slot_widget.unparent();
            subject_widget.unparent();
            teachers_list_widget.unparent();
            subjects_list_widget.unparent();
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

                self.onboarding = OnboardingStatus::from_params(&self.params);
                self.grid_model =
                    GridModel::from_document(&self.params, &self.colloscope, &self.display_config);
                self.canvas.set_model(self.grid_model.clone());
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
            DisplayInput::CanvasZoomChanged(zoom) => {
                sender.output(DisplayOutput::ZoomChanged(zoom)).unwrap();
            }
            DisplayInput::OnboardingPeriodsActionClicked => {
                let req = match self.onboarding.periods {
                    PeriodsOnboardingState::NoPeriods => Some(DirectEditRequest::AddPeriod),
                    PeriodsOnboardingState::NoWeeks => self
                        .params
                        .periods
                        .period_ids()
                        .next()
                        .map(DirectEditRequest::EditPeriodDuration),
                    PeriodsOnboardingState::Ready { .. } => None,
                };
                if let Some(req) = req {
                    sender.output(DisplayOutput::DirectEdit(req)).unwrap();
                }
            }
            DisplayInput::OnboardingAddSubjectClicked => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::AddSubject))
                    .unwrap();
            }
            DisplayInput::OnboardingAddTeacherClicked => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::AddTeacher))
                    .unwrap();
            }
            DisplayInput::OpenImportPanelClicked => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                sender.output(DisplayOutput::OpenImportPanel).unwrap();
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
            DisplayInput::SlotCellClicked(slot_id, pointing_to) => {
                let target = OpenPopoverTarget::SlotCell(slot_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_slot(slot_id, pointing_to);
            }
            DisplayInput::SubjectBlockClicked(subject_id, pointing_to) => {
                let target = OpenPopoverTarget::SubjectBlock(subject_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_subject(subject_id, pointing_to);
            }
            DisplayInput::EmptySubjectRowClicked(subject_id, pointing_to) => {
                let has_eligible_teacher = self
                    .params
                    .teachers
                    .teacher_map
                    .values()
                    .any(|teacher| teacher.subjects.contains(&subject_id));
                if has_eligible_teacher {
                    self.dismissed_target_on_press = None;
                    self.close_open_popover();
                    sender
                        .output(DisplayOutput::DirectEdit(DirectEditRequest::AddSlot(
                            subject_id,
                        )))
                        .unwrap();
                } else {
                    let target = OpenPopoverTarget::SubjectBlock(subject_id);
                    if self.dismissed_target_on_press.take() == Some(target) {
                        return;
                    }
                    self.open_popover_for_subject(subject_id, pointing_to);
                }
            }
            DisplayInput::TeachersCornerClicked(pointing_to) => {
                let target = OpenPopoverTarget::TeachersCorner;
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_teachers_list(pointing_to);
            }
            DisplayInput::SubjectsCornerClicked(pointing_to) => {
                let target = OpenPopoverTarget::SubjectsCorner;
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_subjects_list(pointing_to);
            }
            DisplayInput::SlotReordered(slot_id, new_position) => {
                if let Some((subject_id, _)) = self.params.slots.find_slot_with_subject(slot_id)
                    && let Some(subject_slots) = self.params.slots.slots_vec_for_subject(subject_id)
                    && new_position < subject_slots.len()
                    && subject_slots.iter().position(|(id, _)| *id == slot_id) != Some(new_position)
                {
                    sender
                        .output(DisplayOutput::UpdateOp(UpdateOp::Slots(
                            SlotsUpdateOp::ChangeSlotPosition(slot_id, new_position),
                        )))
                        .unwrap();
                }
            }
            DisplayInput::SubjectReordered(subject_id, insert_idx) => {
                if let Some(target_pos) =
                    visible_subject_reorder_target(&self.params.subjects, subject_id, insert_idx)
                {
                    sender
                        .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                            SubjectsUpdateOp::ChangeSubjectPosition(subject_id, target_pos),
                        )))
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
            DisplayInput::PopoverEditFirstWeek => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::EditFirstWeek))
                    .unwrap();
            }
            DisplayInput::PopoverConfigurePeriods => {
                sender.output(DisplayOutput::OpenGeneralPlanning).unwrap();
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
            DisplayInput::PopoverConfigureTeachers => {
                sender.output(DisplayOutput::OpenTeachers).unwrap();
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
            DisplayInput::PopoverConfigureSlots => {
                sender.output(DisplayOutput::OpenSlots).unwrap();
            }
            DisplayInput::PopoverDeleteSlot(slot_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Slots(
                        SlotsUpdateOp::DeleteSlot(slot_id),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverSetSubjectPeriodStatus(subject_id, period_id, active) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                        SubjectsUpdateOp::UpdatePeriodStatus(subject_id, period_id, active),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverEditSubjectAssociations(subject_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(
                        DirectEditRequest::EditSubjectAssociations(subject_id),
                    ))
                    .unwrap();
            }
            DisplayInput::PopoverEditSubject(subject_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::EditSubject(
                        subject_id,
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverAddSlot(subject_id) => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::AddSlot(
                        subject_id,
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverMoveVisibleSubjectUp(subject_id) => {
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
            DisplayInput::PopoverMoveVisibleSubjectDown(subject_id) => {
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
            DisplayInput::PopoverMoveSubjectUp(subject_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                        SubjectsUpdateOp::MoveSubjectUp(subject_id),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverMoveSubjectDown(subject_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                        SubjectsUpdateOp::MoveSubjectDown(subject_id),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverDeleteSubject(subject_id) => {
                sender
                    .output(DisplayOutput::UpdateOp(UpdateOp::Subjects(
                        SubjectsUpdateOp::DeleteSubject(subject_id),
                    )))
                    .unwrap();
            }
            DisplayInput::PopoverAddSubject => {
                sender
                    .output(DisplayOutput::DirectEdit(DirectEditRequest::AddSubject))
                    .unwrap();
            }
            DisplayInput::PopoverConfigureSubjects => {
                sender.output(DisplayOutput::OpenSubjects).unwrap();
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

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        let primary = self.onboarding.primary_step();
        set_css_class(
            &widgets.periods_action_btn,
            "suggested-action",
            primary == OnboardingHighlight::Periods,
        );
        set_css_class(
            &widgets.subjects_action_btn,
            "suggested-action",
            primary == OnboardingHighlight::Subjects,
        );
        set_css_class(
            &widgets.teachers_action_btn,
            "suggested-action",
            primary == OnboardingHighlight::Teachers,
        );

        set_css_class(
            &widgets.periods_status_icon,
            "success",
            self.onboarding.periods_ready(),
        );
        set_css_class(
            &widgets.periods_status_icon,
            "warning",
            self.onboarding.periods == PeriodsOnboardingState::NoWeeks,
        );
        set_css_class(
            &widgets.periods_status_icon,
            "dimmed",
            self.onboarding.periods == PeriodsOnboardingState::NoPeriods,
        );

        set_css_class(
            &widgets.subjects_status_icon,
            "success",
            self.onboarding.subjects_ready(),
        );
        set_css_class(
            &widgets.subjects_status_icon,
            "dimmed",
            !self.onboarding.subjects_ready(),
        );

        set_css_class(
            &widgets.teachers_status_icon,
            "success",
            self.onboarding.teachers_ready(),
        );
        set_css_class(
            &widgets.teachers_status_icon,
            "dimmed",
            !self.onboarding.teachers_ready(),
        );
    }
}

fn set_css_class(widget: &impl WidgetExt, class: &str, active: bool) {
    if active {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

impl Display {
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
            PopoverKind::Slot => {
                self.slot_popover
                    .sender()
                    .send(slot::PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::Subject => {
                self.subject_popover
                    .sender()
                    .send(subject::PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::TeachersList => {
                self.teachers_list_popover
                    .sender()
                    .send(teachers_list::PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::SubjectsList => {
                self.subjects_list_popover
                    .sender()
                    .send(subjects_list::PopoverInput::Close)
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
        let first_week_text = self
            .params
            .periods
            .first_week
            .as_ref()
            .map(|date| format!("Lundi {}", date.monday().format("%d/%m/%Y")));
        Some(period::PopoverSyncData {
            title: format!("Période {}", period.period_index + 1),
            date_range: period.date_range.clone(),
            duration_summary: format_period_duration(period.week_count, period.active_week_count),
            first_week_text,
            can_cut: period.week_count >= 2,
            can_merge: period.period_index > 0,
        })
    }

    fn build_slot_popover_sync_data(&self, slot_id: SlotId) -> Option<slot::PopoverSyncData> {
        let (subject_id, slot) = self.params.slots.find_slot_with_subject(slot_id)?;
        let subject = self.params.subjects.find_subject(subject_id)?;
        let teacher_id = slot.teacher_id;
        let teacher = self.params.teachers.teacher_map.get(&teacher_id)?;
        let subject_slots = self.params.slots.slots_vec_for_subject(subject_id)?;
        let slot_pos = subject_slots.iter().position(|(id, _)| *id == slot_id)?;

        let title = subject.parameters.name.clone();
        let time_subtitle = slot.start_time.capitalize();
        let details = format_slot_details(&self.params, slot);

        let teacher_name = format!("{} {}", teacher.desc.firstname, teacher.desc.surname);
        let teacher_slot_count = self
            .params
            .slots
            .all_slots()
            .filter(|(_, s)| s.teacher_id == teacher_id)
            .count();
        let teacher_slots_summary = format_teacher_slot_count(teacher_slot_count);
        let taught_subjects: Vec<&str> = self
            .params
            .subjects
            .ordered_subject_list
            .iter()
            .filter(|(sid, _)| teacher.subjects.contains(sid))
            .map(|(_, s)| s.parameters.name.as_str())
            .collect();
        let teacher_subjects_summary = format_teacher_subjects(&taught_subjects);

        let default_orientation = TextOrientation::default_for_subject(subject);
        let forced_orientation = self.display_config.forced_slot_orientation(slot_id);
        let can_move_up = slot_pos > 0;
        let can_move_down = slot_pos + 1 < subject_slots.len();

        Some(slot::PopoverSyncData {
            title,
            time_subtitle,
            details,
            teacher_id,
            teacher_name,
            teacher_slots_summary,
            teacher_subjects_summary,
            default_orientation,
            forced_orientation,
            can_move_up,
            can_move_down,
        })
    }

    fn build_teachers_list_popover_sync_data(&self) -> teachers_list::PopoverSyncData {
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
        teachers_list::PopoverSyncData { subtitle, items }
    }

    fn build_subject_popover_sync_data(
        &self,
        subject_id: SubjectId,
    ) -> Option<subject::PopoverSyncData> {
        let subj = self.params.subjects.find_subject(subject_id)?;
        let interrog = subj.parameters.interrogation_parameters.as_ref()?;
        let (summary_line, periodicity_line) = format_subject_interrogation_summary(interrog);
        let week_pattern_line = subj
            .week_pattern
            .and_then(|wp_id| self.params.week_patterns.week_pattern_map.get(&wp_id))
            .map(|wp| format!("Modèle : {}", wp.name));

        let periods: Vec<subject::SubjectPeriodItem> = self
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
                .expect("the period comes from the document being displayed");
                subject::SubjectPeriodItem {
                    period_id,
                    label: format!("Période {}", idx + 1),
                    tooltip: format!("Période {rendered}"),
                    active: !subj.excluded_periods.contains(&period_id),
                }
            })
            .collect();

        let associations_summary =
            subject::SubjectAssociationsSummary::from_document(&self.params, subject_id);

        let has_eligible_teacher = self
            .params
            .teachers
            .teacher_map
            .values()
            .any(|teacher| teacher.subjects.contains(&subject_id));
        let (up_target, down_target) =
            visible_subject_move_targets(&self.params.subjects, subject_id);

        Some(subject::PopoverSyncData {
            name: subj.parameters.name.clone(),
            summary_line,
            periodicity_line,
            week_pattern_line,
            periods,
            associations_summary,
            has_eligible_teacher,
            can_move_up: up_target.is_some(),
            can_move_down: down_target.is_some(),
        })
    }

    fn build_subjects_list_popover_sync_data(&self) -> subjects_list::PopoverSyncData {
        build_subjects_list_popover_sync_data(&self.params)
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
                first_week_text: sync_data.first_week_text,
                can_cut: sync_data.can_cut,
                can_merge: sync_data.can_merge,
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
                time_subtitle: sync_data.time_subtitle,
                details: sync_data.details,
                teacher_id: sync_data.teacher_id,
                teacher_name: sync_data.teacher_name,
                teacher_slots_summary: sync_data.teacher_slots_summary,
                teacher_subjects_summary: sync_data.teacher_subjects_summary,
                default_orientation: sync_data.default_orientation,
                forced_orientation: sync_data.forced_orientation,
                can_move_up: sync_data.can_move_up,
                can_move_down: sync_data.can_move_down,
                pointing_to,
            }))
            .unwrap();
    }

    fn open_popover_for_subject(
        &mut self,
        subject_id: SubjectId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync_data) = self.build_subject_popover_sync_data(subject_id) else {
            return;
        };

        if let Some(prev) = self.open_popover
            && prev.kind() != PopoverKind::Subject
        {
            self.close_popover_kind(prev.kind());
        }

        let target = OpenPopoverTarget::SubjectBlock(subject_id);
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.subject_popover
            .sender()
            .send(subject::PopoverInput::Open(subject::PopoverOpenData {
                subject_id,
                name: sync_data.name,
                summary_line: sync_data.summary_line,
                periodicity_line: sync_data.periodicity_line,
                week_pattern_line: sync_data.week_pattern_line,
                periods: sync_data.periods,
                associations_summary: sync_data.associations_summary,
                has_eligible_teacher: sync_data.has_eligible_teacher,
                can_move_up: sync_data.can_move_up,
                can_move_down: sync_data.can_move_down,
                pointing_to,
            }))
            .unwrap();
    }

    fn open_popover_for_teachers_list(&mut self, pointing_to: gtk::gdk::Rectangle) {
        let sync_data = self.build_teachers_list_popover_sync_data();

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

    fn open_popover_for_subjects_list(&mut self, pointing_to: gtk::gdk::Rectangle) {
        let sync_data = self.build_subjects_list_popover_sync_data();

        if let Some(prev) = self.open_popover
            && prev.kind() != PopoverKind::SubjectsList
        {
            self.close_popover_kind(prev.kind());
        }

        let target = OpenPopoverTarget::SubjectsCorner;
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.subjects_list_popover
            .sender()
            .send(subjects_list::PopoverInput::Open(
                subjects_list::PopoverOpenData {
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
            OpenPopoverTarget::SubjectBlock(subject_id) => {
                match self.build_subject_popover_sync_data(subject_id) {
                    Some(sync_data) => {
                        self.subject_popover
                            .sender()
                            .send(subject::PopoverInput::Sync(sync_data))
                            .unwrap();
                    }
                    None => {
                        self.close_open_popover();
                    }
                }
            }
            OpenPopoverTarget::TeachersCorner => {
                let sync_data = self.build_teachers_list_popover_sync_data();
                self.teachers_list_popover
                    .sender()
                    .send(teachers_list::PopoverInput::Sync(sync_data))
                    .unwrap();
            }
            OpenPopoverTarget::SubjectsCorner => {
                let sync_data = self.build_subjects_list_popover_sync_data();
                self.subjects_list_popover
                    .sender()
                    .send(subjects_list::PopoverInput::Sync(sync_data))
                    .unwrap();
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

pub(crate) fn build_subjects_list_popover_sync_data(
    params: &Parameters,
) -> subjects_list::PopoverSyncData {
    let total = params.subjects.ordered_subject_list.len();

    let mut no_interrogation_count = 0usize;
    let items: Vec<subjects_list::SubjectListItem> = params
        .subjects
        .ordered_subject_list
        .iter()
        .enumerate()
        .map(|(idx, (subject_id, subj))| {
            let has_interrogations = subj.parameters.interrogation_parameters.is_some();
            if !has_interrogations {
                no_interrogation_count += 1;
            }

            let mut tooltip_lines = vec![subj.parameters.name.clone()];
            match &subj.parameters.interrogation_parameters {
                Some(interrog) => {
                    let (summary_line, periodicity_line) =
                        format_subject_interrogation_summary(interrog);
                    tooltip_lines.push(summary_line);
                    tooltip_lines.push(periodicity_line);
                    if let Some(wp_id) = subj.week_pattern
                        && let Some(wp) = params.week_patterns.week_pattern_map.get(&wp_id)
                    {
                        tooltip_lines.push(format!("Modèle : {}", wp.name));
                    }
                }
                None => {
                    tooltip_lines.push("Pas de colles (cours uniquement)".to_string());
                }
            }

            subjects_list::SubjectListItem {
                subject_id,
                name: subj.parameters.name.clone(),
                tooltip: tooltip_lines.join("\n"),
                has_interrogations,
                can_move_up: idx > 0,
                can_move_down: idx + 1 < total,
            }
        })
        .collect();

    let subtitle = format_subjects_summary(total, no_interrogation_count);
    subjects_list::PopoverSyncData { subtitle, items }
}

/// Computes the target positions in `subjects.ordered_subject_list` for moving
/// a visible (interrogation-bearing) subject one visible slot up or down,
/// skipping any interleaved non-interrogation subjects so a single
/// `ChangeSubjectPosition` visibly swaps it past the adjacent grid subject.
pub(crate) fn visible_subject_move_targets(
    subjects: &Subjects,
    subject_id: SubjectId,
) -> (Option<usize>, Option<usize>) {
    let Some(current_pos) = subjects.find_subject_position(subject_id) else {
        return (None, None);
    };
    let mut prev_visible = None;
    let mut next_visible = None;
    for (idx, (_, subj)) in subjects.ordered_subject_list.iter().enumerate() {
        if subj.parameters.interrogation_parameters.is_none() {
            continue;
        }
        if idx < current_pos {
            prev_visible = Some(idx);
        } else if idx > current_pos {
            next_visible = Some(idx);
            break;
        }
    }
    (prev_visible, next_visible)
}

/// Computes the target position in `subjects.ordered_subject_list` when
/// dragging visible (interrogation-bearing) subject `subject_id` to insertion
/// boundary `insert_idx` (`0..=visible_count`) among visible subjects,
/// accounting for any interleaved non-interrogation subjects.
///
/// Returns `None` if `subject_id` is not visible, `insert_idx` is out of range,
/// or the drop lands in the no-op zone adjacent to `subject_id`.
fn visible_subject_reorder_target(
    subjects: &Subjects,
    subject_id: SubjectId,
    insert_idx: usize,
) -> Option<usize> {
    let vis_positions: Vec<(usize, SubjectId)> = subjects
        .ordered_subject_list
        .iter()
        .enumerate()
        .filter(|(_, (_, subj))| subj.parameters.interrogation_parameters.is_some())
        .map(|(idx, (id, _))| (idx, id))
        .collect();
    let src_vis_idx = vis_positions.iter().position(|&(_, id)| id == subject_id)?;
    if insert_idx > vis_positions.len()
        || insert_idx == src_vis_idx
        || insert_idx == src_vis_idx + 1
    {
        return None;
    }
    let target_pos = if insert_idx < src_vis_idx {
        vis_positions[insert_idx].0
    } else {
        vis_positions[insert_idx - 1].0
    };
    Some(target_pos)
}

fn range_to_text<T: Eq + std::fmt::Display>(range: &std::ops::RangeInclusive<T>) -> String {
    let min = range.start();
    let max = range.end();
    if min == max {
        min.to_string()
    } else {
        format!("{min} à {max}")
    }
}

/// Formats a subject's interrogation parameters into two compact lines matching
/// `subjects_display.rs`: `(summary_line, periodicity_line)`.
pub(crate) fn format_subject_interrogation_summary(
    params: &SubjectInterrogationParameters,
) -> (String, String) {
    let students_range = range_to_text(&params.students_per_group);
    let students_word = if *params.students_per_group.end() == std::num::NonZeroU32::MIN {
        "élève/groupe"
    } else {
        "élèves/groupe"
    };
    let students = format!("{students_range} {students_word}");

    let groups_range = range_to_text(&params.groups_per_interrogation);
    let groups_word = if *params.groups_per_interrogation.end() == std::num::NonZeroU32::MIN {
        "groupe/colle"
    } else {
        "groupes/colle"
    };
    let groups = format!("{groups_range} {groups_word}");

    let duration = if params.take_duration_into_account {
        format!("{} min", params.duration.get())
    } else {
        format!("{} min (non comptées)", params.duration.get())
    };

    let summary_line = format!("{students} · {groups} · {duration}");

    let periodicity_line = match &params.periodicity {
        SubjectPeriodicity::AmountInYear {
            interrogation_count_in_year,
            minimum_week_separation,
        } => {
            let count_txt = range_to_text(interrogation_count_in_year);
            if *minimum_week_separation != 0 {
                format!("{count_txt} colles/an (écart min. {minimum_week_separation} sem.)")
            } else {
                format!("{count_txt} colles/an")
            }
        }
        SubjectPeriodicity::ExactlyPeriodic {
            periodicity_in_weeks,
        } => format!("Toutes les {periodicity_in_weeks} sem. (glissantes)"),
        SubjectPeriodicity::OnceForEveryBlockOfWeeks {
            weeks_per_block,
            minimum_week_separation,
        } => match minimum_week_separation.get() {
            1 => format!("Toutes les {weeks_per_block} sem. (par bloc)"),
            sep => {
                format!("Toutes les {weeks_per_block} sem. (par bloc, écart min. {sep} sem.)")
            }
        },
        SubjectPeriodicity::AmountForEveryArbitraryBlock {
            blocks: _,
            minimum_week_separation,
        } => match *minimum_week_separation {
            0 => String::from("Découpage en blocs"),
            1 => String::from("Découpage en blocs (écart min. 1 sem.)"),
            sep => format!("Découpage en blocs (écart min. {sep} sem.)"),
        },
    };

    (summary_line, periodicity_line)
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

    #[test]
    fn visible_subject_move_targets_skips_non_interrogation_subjects_and_matches_change_position() {
        use collomatique_state::AppState;
        use collomatique_state::traits::Manager;
        use collomatique_state_colloscopes::subjects::{Subject, SubjectParameters};
        use collomatique_state_colloscopes::{Data, NewId, NonEmptyRangeInclusive, Op, SubjectOp};
        use collomatique_time::NonZeroMinutes;
        use std::num::NonZeroU32;

        let make_interrog = || SubjectInterrogationParameters {
            students_per_group: NonEmptyRangeInclusive::new(
                NonZeroU32::new(2).unwrap()..=NonZeroU32::new(3).unwrap(),
            )
            .unwrap(),
            groups_per_interrogation: NonEmptyRangeInclusive::new(
                NonZeroU32::new(1).unwrap()..=NonZeroU32::new(1).unwrap(),
            )
            .unwrap(),
            duration: NonZeroMinutes::new(60).unwrap(),
            take_duration_into_account: true,
            periodicity: SubjectPeriodicity::OnceForEveryBlockOfWeeks {
                weeks_per_block: NonZeroU32::new(1).unwrap(),
                minimum_week_separation: NonZeroU32::new(1).unwrap(),
            },
        };

        let mut state = AppState::<Data, String>::new(Data::default());
        let mut add = |after: Option<SubjectId>, name: &str, with_interrog: bool| {
            let subj = Subject {
                parameters: SubjectParameters {
                    name: name.into(),
                    interrogation_parameters: with_interrog.then(make_interrog),
                },
                ..Default::default()
            };
            match state
                .apply(Op::Subject(SubjectOp::AddAfter(after, subj)), "test".into())
                .unwrap()
            {
                Some(NewId::SubjectId(id)) => id,
                other => panic!("expected SubjectId, got {other:?}"),
            }
        };

        // Order: [A(vis), X(hidden), B(vis), Y(hidden), C(vis)]
        let a = add(None, "A", true);
        let x = add(Some(a), "X", false);
        let b = add(Some(x), "B", true);
        let y = add(Some(b), "Y", false);
        let c = add(Some(y), "C", true);

        let subjects = &state.get_data().get_inner_data().params.subjects;
        assert_eq!(visible_subject_move_targets(subjects, a), (None, Some(2)));
        assert_eq!(
            visible_subject_move_targets(subjects, b),
            (Some(0), Some(4))
        );
        assert_eq!(visible_subject_move_targets(subjects, c), (Some(2), None));

        // Applying Move Down on A swaps A past X and B -> visible order [B, A, C]
        let down_target = visible_subject_move_targets(subjects, a).1.unwrap();
        let mut moved_down = state.clone();
        moved_down
            .apply(
                Op::Subject(SubjectOp::ChangePosition(a, down_target)),
                "down".into(),
            )
            .unwrap();
        let visible_after_down: Vec<SubjectId> = moved_down
            .get_data()
            .get_inner_data()
            .params
            .subjects
            .ordered_subject_list
            .iter()
            .filter(|(_, s)| s.parameters.interrogation_parameters.is_some())
            .map(|(id, _)| id)
            .collect();
        assert_eq!(visible_after_down, vec![b, a, c]);

        // Applying Move Up on C swaps C past Y and B -> visible order [A, C, B]
        let up_target =
            visible_subject_move_targets(&state.get_data().get_inner_data().params.subjects, c)
                .0
                .unwrap();
        let mut moved_up = state.clone();
        moved_up
            .apply(
                Op::Subject(SubjectOp::ChangePosition(c, up_target)),
                "up".into(),
            )
            .unwrap();
        let visible_after_up: Vec<SubjectId> = moved_up
            .get_data()
            .get_inner_data()
            .params
            .subjects
            .ordered_subject_list
            .iter()
            .filter(|(_, s)| s.parameters.interrogation_parameters.is_some())
            .map(|(id, _)| id)
            .collect();
        assert_eq!(visible_after_up, vec![a, c, b]);
    }

    #[test]
    fn visible_subject_reorder_target_handles_interleaved_hidden_subjects() {
        use collomatique_state::AppState;
        use collomatique_state::traits::Manager;
        use collomatique_state_colloscopes::subjects::{Subject, SubjectParameters};
        use collomatique_state_colloscopes::{Data, NewId, NonEmptyRangeInclusive, Op, SubjectOp};
        use collomatique_time::NonZeroMinutes;
        use std::num::NonZeroU32;

        let make_interrog = || SubjectInterrogationParameters {
            students_per_group: NonEmptyRangeInclusive::new(
                NonZeroU32::new(2).unwrap()..=NonZeroU32::new(3).unwrap(),
            )
            .unwrap(),
            groups_per_interrogation: NonEmptyRangeInclusive::new(
                NonZeroU32::new(1).unwrap()..=NonZeroU32::new(1).unwrap(),
            )
            .unwrap(),
            duration: NonZeroMinutes::new(60).unwrap(),
            take_duration_into_account: true,
            periodicity: SubjectPeriodicity::OnceForEveryBlockOfWeeks {
                weeks_per_block: NonZeroU32::new(1).unwrap(),
                minimum_week_separation: NonZeroU32::new(1).unwrap(),
            },
        };

        let mut state = AppState::<Data, String>::new(Data::default());
        let mut add = |after: Option<SubjectId>, name: &str, with_interrog: bool| {
            let subj = Subject {
                parameters: SubjectParameters {
                    name: name.into(),
                    interrogation_parameters: with_interrog.then(make_interrog),
                },
                ..Default::default()
            };
            match state
                .apply(Op::Subject(SubjectOp::AddAfter(after, subj)), "test".into())
                .unwrap()
            {
                Some(NewId::SubjectId(id)) => id,
                other => panic!("expected SubjectId, got {other:?}"),
            }
        };

        // Order: [H0(hid,0), A(vis,1), H1(hid,2), B(vis,3), H2(hid,4), H3(hid,5), C(vis,6), H4(hid,7)]
        let h0 = add(None, "H0", false);
        let a = add(Some(h0), "A", true);
        let h1 = add(Some(a), "H1", false);
        let b = add(Some(h1), "B", true);
        let h2 = add(Some(b), "H2", false);
        let h3 = add(Some(h2), "H3", false);
        let c = add(Some(h3), "C", true);
        let _h4 = add(Some(c), "H4", false);

        let subjects = &state.get_data().get_inner_data().params.subjects;

        // Hidden subject and out-of-bounds insert_idx return None
        assert_eq!(visible_subject_reorder_target(subjects, h1, 0), None);
        assert_eq!(visible_subject_reorder_target(subjects, a, 4), None);

        // No-op zones
        assert_eq!(visible_subject_reorder_target(subjects, a, 0), None);
        assert_eq!(visible_subject_reorder_target(subjects, a, 1), None);
        assert_eq!(visible_subject_reorder_target(subjects, b, 1), None);
        assert_eq!(visible_subject_reorder_target(subjects, b, 2), None);
        assert_eq!(visible_subject_reorder_target(subjects, c, 2), None);
        assert_eq!(visible_subject_reorder_target(subjects, c, 3), None);

        let apply_and_visible_order =
            |subject_id: SubjectId, insert_idx: usize| -> Vec<SubjectId> {
                let target = visible_subject_reorder_target(subjects, subject_id, insert_idx)
                    .expect("expected valid target position");
                let mut next = state.clone();
                next.apply(
                    Op::Subject(SubjectOp::ChangePosition(subject_id, target)),
                    "reorder".into(),
                )
                .unwrap();
                next.get_data()
                    .get_inner_data()
                    .params
                    .subjects
                    .ordered_subject_list
                    .iter()
                    .filter(|(_, s)| s.parameters.interrogation_parameters.is_some())
                    .map(|(id, _)| id)
                    .collect()
            };

        // Move down: A past B -> [B, A, C], A to end -> [B, C, A], B to end -> [A, C, B]
        assert_eq!(visible_subject_reorder_target(subjects, a, 2), Some(3));
        assert_eq!(apply_and_visible_order(a, 2), vec![b, a, c]);

        assert_eq!(visible_subject_reorder_target(subjects, a, 3), Some(6));
        assert_eq!(apply_and_visible_order(a, 3), vec![b, c, a]);

        assert_eq!(visible_subject_reorder_target(subjects, b, 3), Some(6));
        assert_eq!(apply_and_visible_order(b, 3), vec![a, c, b]);

        // Move up: B to start -> [B, A, C], C past B -> [A, C, B], C to start -> [C, A, B]
        assert_eq!(visible_subject_reorder_target(subjects, b, 0), Some(1));
        assert_eq!(apply_and_visible_order(b, 0), vec![b, a, c]);

        assert_eq!(visible_subject_reorder_target(subjects, c, 1), Some(3));
        assert_eq!(apply_and_visible_order(c, 1), vec![a, c, b]);

        assert_eq!(visible_subject_reorder_target(subjects, c, 0), Some(1));
        assert_eq!(apply_and_visible_order(c, 0), vec![c, a, b]);
    }

    #[test]
    fn format_subject_interrogation_summary_covers_all_periodicities() {
        use collomatique_state_colloscopes::NonEmptyRangeInclusive;
        use collomatique_time::NonZeroMinutes;
        use std::num::NonZeroU32;

        let base =
            |periodicity: SubjectPeriodicity,
             students: (u32, u32),
             groups: (u32, u32),
             duration: u32,
             take_duration_into_account: bool| SubjectInterrogationParameters {
                students_per_group: NonEmptyRangeInclusive::new(
                    NonZeroU32::new(students.0).unwrap()..=NonZeroU32::new(students.1).unwrap(),
                )
                .unwrap(),
                groups_per_interrogation: NonEmptyRangeInclusive::new(
                    NonZeroU32::new(groups.0).unwrap()..=NonZeroU32::new(groups.1).unwrap(),
                )
                .unwrap(),
                duration: NonZeroMinutes::new(duration).unwrap(),
                take_duration_into_account,
                periodicity,
            };

        let (s1, p1) = format_subject_interrogation_summary(&base(
            SubjectPeriodicity::AmountInYear {
                interrogation_count_in_year: NonEmptyRangeInclusive::new(4..=6).unwrap(),
                minimum_week_separation: 2,
            },
            (1, 1),
            (1, 1),
            60,
            true,
        ));
        assert_eq!(s1, "1 élève/groupe · 1 groupe/colle · 60 min");
        assert_eq!(p1, "4 à 6 colles/an (écart min. 2 sem.)");

        let (s2, p2) = format_subject_interrogation_summary(&base(
            SubjectPeriodicity::AmountInYear {
                interrogation_count_in_year: NonEmptyRangeInclusive::new(5..=5).unwrap(),
                minimum_week_separation: 0,
            },
            (2, 3),
            (1, 2),
            45,
            false,
        ));
        assert_eq!(
            s2,
            "2 à 3 élèves/groupe · 1 à 2 groupes/colle · 45 min (non comptées)"
        );
        assert_eq!(p2, "5 colles/an");

        let (_, p3) = format_subject_interrogation_summary(&base(
            SubjectPeriodicity::ExactlyPeriodic {
                periodicity_in_weeks: NonZeroU32::new(2).unwrap(),
            },
            (3, 3),
            (1, 1),
            60,
            true,
        ));
        assert_eq!(p3, "Toutes les 2 sem. (glissantes)");

        let (_, p4) = format_subject_interrogation_summary(&base(
            SubjectPeriodicity::OnceForEveryBlockOfWeeks {
                weeks_per_block: NonZeroU32::new(2).unwrap(),
                minimum_week_separation: NonZeroU32::new(1).unwrap(),
            },
            (3, 3),
            (1, 1),
            60,
            true,
        ));
        assert_eq!(p4, "Toutes les 2 sem. (par bloc)");

        let (_, p5) = format_subject_interrogation_summary(&base(
            SubjectPeriodicity::OnceForEveryBlockOfWeeks {
                weeks_per_block: NonZeroU32::new(3).unwrap(),
                minimum_week_separation: NonZeroU32::new(2).unwrap(),
            },
            (3, 3),
            (1, 1),
            60,
            true,
        ));
        assert_eq!(p5, "Toutes les 3 sem. (par bloc, écart min. 2 sem.)");

        let (_, p6) = format_subject_interrogation_summary(&base(
            SubjectPeriodicity::AmountForEveryArbitraryBlock {
                blocks: vec![],
                minimum_week_separation: 0,
            },
            (3, 3),
            (1, 1),
            60,
            true,
        ));
        assert_eq!(p6, "Découpage en blocs");

        let (_, p7) = format_subject_interrogation_summary(&base(
            SubjectPeriodicity::AmountForEveryArbitraryBlock {
                blocks: vec![],
                minimum_week_separation: 1,
            },
            (3, 3),
            (1, 1),
            60,
            true,
        ));
        assert_eq!(p7, "Découpage en blocs (écart min. 1 sem.)");

        let (_, p8) = format_subject_interrogation_summary(&base(
            SubjectPeriodicity::AmountForEveryArbitraryBlock {
                blocks: vec![],
                minimum_week_separation: 3,
            },
            (3, 3),
            (1, 1),
            60,
            true,
        ));
        assert_eq!(p8, "Découpage en blocs (écart min. 3 sem.)");

        for text in [&s1, &p1, &s2, &p2, &p3, &p4, &p5, &p6, &p7, &p8] {
            assert!(!text.contains('—') && !text.contains('―'));
        }
    }

    #[test]
    fn onboarding_status_tracks_periods_subjects_and_teachers() {
        let empty = OnboardingStatus::default();
        assert!(empty.should_show_card());
        assert_eq!(empty.primary_step(), OnboardingHighlight::Periods);
        assert_eq!(empty.periods_summary(), "Aucune période configurée");
        assert_eq!(empty.subjects_summary(), "Aucune matière avec colles");
        assert_eq!(empty.teachers_summary(), "Aucun colleur configuré");

        let no_weeks = OnboardingStatus {
            periods: PeriodsOnboardingState::NoWeeks,
            interrogation_subject_count: 0,
            no_interrogation_subject_count: 1,
            teacher_count: 0,
        };
        assert!(no_weeks.should_show_card());
        assert_eq!(no_weeks.primary_step(), OnboardingHighlight::Periods);
        assert_eq!(no_weeks.periods_summary(), "Aucune semaine configurée");
        assert_eq!(no_weeks.periods_action_label(), "Modifier…");
        assert_eq!(
            no_weeks.subjects_summary(),
            "Aucune matière avec colles (1 sans colle)"
        );

        let missing_subjects = OnboardingStatus {
            periods: PeriodsOnboardingState::Ready {
                period_count: 1,
                week_count: 10,
            },
            interrogation_subject_count: 0,
            no_interrogation_subject_count: 0,
            teacher_count: 0,
        };
        assert!(missing_subjects.should_show_card());
        assert_eq!(
            missing_subjects.primary_step(),
            OnboardingHighlight::Subjects
        );
        assert_eq!(
            missing_subjects.periods_summary(),
            "1 période · 10 semaines"
        );

        let missing_teachers = OnboardingStatus {
            periods: PeriodsOnboardingState::Ready {
                period_count: 2,
                week_count: 1,
            },
            interrogation_subject_count: 1,
            no_interrogation_subject_count: 0,
            teacher_count: 0,
        };
        assert!(missing_teachers.should_show_card());
        assert_eq!(
            missing_teachers.primary_step(),
            OnboardingHighlight::Teachers
        );
        assert_eq!(missing_teachers.periods_summary(), "2 périodes · 1 semaine");
        assert_eq!(missing_teachers.subjects_summary(), "1 matière avec colles");

        let complete = OnboardingStatus {
            periods: PeriodsOnboardingState::Ready {
                period_count: 2,
                week_count: 20,
            },
            interrogation_subject_count: 3,
            no_interrogation_subject_count: 1,
            teacher_count: 2,
        };
        assert!(!complete.should_show_card());
        assert_eq!(complete.primary_step(), OnboardingHighlight::None);
        assert_eq!(complete.subjects_summary(), "3 matières avec colles");
        assert_eq!(complete.teachers_summary(), "2 colleurs");
    }
}
