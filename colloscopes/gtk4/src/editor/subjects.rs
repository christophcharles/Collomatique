use gtk::prelude::{BoxExt, ButtonExt, OrientableExt, WidgetExt};
use relm4::factory::FactoryVecDeque;
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::{SubjectsUpdateOp, WeekPatternsUpdateOp};

use crate::editor::week_patterns::WeekPatternContext;

pub(crate) mod subject_params;
mod subjects_display;

#[derive(Debug)]
pub enum SubjectsInput {
    Update(
        WeekPatternContext,
        collomatique_state_colloscopes::subjects::Subjects,
    ),
    AddSubjectClicked,

    EditSubjectClicked(collomatique_state_colloscopes::SubjectId),
    DeleteSubjectClicked(collomatique_state_colloscopes::SubjectId),
    MoveUpSubjectClicked(collomatique_state_colloscopes::SubjectId),
    MoveDownSubjectClicked(collomatique_state_colloscopes::SubjectId),
    PeriodStatusUpdated(collomatique_state_colloscopes::SubjectId, usize, bool),

    SubjectParamsSelected(
        collomatique_state_colloscopes::SubjectParameters,
        Option<collomatique_state_colloscopes::WeekPatternId>,
    ),
    WeekPatternOp(WeekPatternsUpdateOp),
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum SubjectsOutput {
    UpdateOp(SubjectsUpdateOp),
    WeekPatternOp(WeekPatternsUpdateOp),
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

#[derive(Debug)]
enum SubjectParamsSelectionReason {
    New,
    Edit(collomatique_state_colloscopes::SubjectId),
}

pub struct Subjects {
    week_pattern_ctx: WeekPatternContext,
    subjects: collomatique_state_colloscopes::subjects::Subjects,
    subjects_list: FactoryVecDeque<subjects_display::Entry>,

    subject_params_selection_reason: SubjectParamsSelectionReason,

    subject_params_dialog: Controller<subject_params::Dialog>,
}

impl Subjects {
    fn section_subtitle(&self) -> String {
        let total = self.subjects.ordered_subject_list.len();
        if total == 0 {
            return String::from(
                "Configurez les matières, leurs paramètres de colles et leurs périodes actives.",
            );
        }
        let with_interrogations = self
            .subjects
            .ordered_subject_list
            .iter()
            .filter(|(_, desc)| desc.parameters.interrogation_parameters.is_some())
            .count();
        let subject_word = if total <= 1 { "matière" } else { "matières" };
        let configured_word = if total <= 1 {
            "configurée"
        } else {
            "configurées"
        };
        if with_interrogations == total {
            format!("{total} {subject_word} {configured_word}.")
        } else if total == 1 {
            String::from("1 matière configurée (sans colles).")
        } else {
            format!(
                "{total} {subject_word} {configured_word} (dont {with_interrogations} avec colles)."
            )
        }
    }
}

#[relm4::component(pub)]
impl Component for Subjects {
    type Input = SubjectsInput;
    type Output = SubjectsOutput;
    type Init = ();
    type CommandOutput = ();

    view! {
        #[root]
        gtk::ScrolledWindow {
            set_hexpand: true,
            set_vexpand: true,
            set_policy: (gtk::PolicyType::Automatic, gtk::PolicyType::Automatic),

            adw::Clamp {
                set_maximum_size: 840,
                set_tightening_threshold: 600,

                #[wrap(Some)]
                set_child = &gtk::Box {
                    set_hexpand: true,
                    set_orientation: gtk::Orientation::Vertical,
                    set_margin_top: 24,
                    set_margin_bottom: 32,
                    set_margin_start: 18,
                    set_margin_end: 18,
                    set_spacing: 20,

                    // Section header
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 12,
                        set_valign: gtk::Align::Center,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_hexpand: true,
                            set_spacing: 2,
                            set_valign: gtk::Align::Center,

                            gtk::Label {
                                add_css_class: "title-3",
                                set_halign: gtk::Align::Start,
                                set_label: "Matières",
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_wrap: true,
                                #[watch]
                                set_label: &model.section_subtitle(),
                            },
                        },

                        gtk::Button {
                            add_css_class: "suggested-action",
                            set_valign: gtk::Align::Center,
                            set_tooltip_text: Some("Ajouter une nouvelle matière"),
                            connect_clicked => SubjectsInput::AddSubjectClicked,
                            adw::ButtonContent {
                                set_icon_name: "list-add-symbolic",
                                set_label: "Ajouter une matière",
                            },
                        },
                    },

                    #[local_ref]
                    subjects_box -> gtk::Box {
                        set_hexpand: true,
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 24,
                        #[watch]
                        set_visible: !model.subjects.ordered_subject_list.is_empty(),
                    },

                    // Empty state (directly on background, no card, since items are subject groups)
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 8,
                        set_halign: gtk::Align::Center,
                        set_margin_top: 32,
                        set_margin_bottom: 32,
                        set_margin_start: 24,
                        set_margin_end: 24,
                        #[watch]
                        set_visible: model.subjects.ordered_subject_list.is_empty(),

                        gtk::Label {
                            add_css_class: "title-4",
                            add_css_class: "dimmed",
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            set_label: "Aucune matière configurée",
                        },

                        gtk::Label {
                            add_css_class: "dimmed",
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            set_label: "Ajoutez une première matière pour définir ses groupes, sa périodicité et ses périodes actives.",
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
        let subject_params_dialog = subject_params::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                subject_params::DialogOutput::Accepted(params, week_pattern) => {
                    SubjectsInput::SubjectParamsSelected(params, week_pattern)
                }
                subject_params::DialogOutput::WeekPatternOp(op) => SubjectsInput::WeekPatternOp(op),
                subject_params::DialogOutput::PresentParent => SubjectsInput::PresentParent,
            });

        let subjects_list = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                subjects_display::EntryOutput::EditClicked(id) => {
                    SubjectsInput::EditSubjectClicked(id)
                }
                subjects_display::EntryOutput::DeleteClicked(id) => {
                    SubjectsInput::DeleteSubjectClicked(id)
                }
                subjects_display::EntryOutput::MoveUpClicked(id) => {
                    SubjectsInput::MoveUpSubjectClicked(id)
                }
                subjects_display::EntryOutput::MoveDownClicked(id) => {
                    SubjectsInput::MoveDownSubjectClicked(id)
                }
                subjects_display::EntryOutput::PeriodStatusUpdated(id, period_num, status) => {
                    SubjectsInput::PeriodStatusUpdated(id, period_num, status)
                }
            });

        let model = Subjects {
            week_pattern_ctx: WeekPatternContext::default(),
            subjects: collomatique_state_colloscopes::subjects::Subjects::default(),
            subjects_list,
            subject_params_selection_reason: SubjectParamsSelectionReason::New,
            subject_params_dialog,
        };
        let subjects_box = model.subjects_list.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            SubjectsInput::Update(new_week_pattern_ctx, new_subjects) => {
                self.week_pattern_ctx = new_week_pattern_ctx;
                self.subjects = new_subjects;

                self.subject_params_dialog
                    .sender()
                    .send(subject_params::DialogInput::RefreshWeekPatterns(
                        self.week_pattern_ctx.clone(),
                    ))
                    .unwrap();

                crate::tools::factories::update_vec_deque(
                    &mut self.subjects_list,
                    self.subjects
                        .ordered_subject_list
                        .iter()
                        .map(|(id, desc)| subjects_display::EntryData {
                            subject_params: desc.parameters.clone(),
                            week_pattern_name: desc.week_pattern.and_then(|wp_id| {
                                self.week_pattern_ctx
                                    .week_patterns
                                    .week_pattern_map
                                    .get(&wp_id)
                                    .map(|wp| wp.name.clone())
                            }),
                            periods: self
                                .week_pattern_ctx
                                .periods
                                .period_ids()
                                .map(|id| subjects_display::PeriodData {
                                    title: collomatique_ui_text::rendering::render_period(
                                        &self.week_pattern_ctx.periods,
                                        &self.week_pattern_ctx.weeks,
                                        id,
                                    )
                                    .expect("the period comes from the document being displayed"),
                                    status: !desc.excluded_periods.contains(&id),
                                })
                                .collect(),
                            subject_id: id,
                            subject_count: self.subjects.ordered_subject_list.len(),
                        })
                        .collect::<Vec<_>>()
                        .into_iter(),
                    subjects_display::EntryInput::UpdateData,
                );
            }
            SubjectsInput::AddSubjectClicked => {
                self.subject_params_selection_reason = SubjectParamsSelectionReason::New;
                self.subject_params_dialog
                    .sender()
                    .send(subject_params::DialogInput::Show(
                        self.week_pattern_ctx.periods.first_week.clone(),
                        self.week_pattern_ctx.clone(),
                        None,
                        collomatique_state_colloscopes::SubjectParameters::default(),
                        None,
                    ))
                    .unwrap();
            }
            SubjectsInput::EditSubjectClicked(id) => {
                self.subject_params_selection_reason = SubjectParamsSelectionReason::Edit(id);
                let current_subject = self.subjects.find_subject(id).expect("valid position");
                self.subject_params_dialog
                    .sender()
                    .send(subject_params::DialogInput::Show(
                        self.week_pattern_ctx.periods.first_week.clone(),
                        self.week_pattern_ctx.clone(),
                        Some(id),
                        current_subject.parameters.clone(),
                        current_subject.week_pattern,
                    ))
                    .unwrap();
            }
            SubjectsInput::DeleteSubjectClicked(id) => {
                sender
                    .output(SubjectsOutput::UpdateOp(SubjectsUpdateOp::DeleteSubject(
                        id,
                    )))
                    .unwrap();
            }
            SubjectsInput::MoveUpSubjectClicked(id) => {
                sender
                    .output(SubjectsOutput::UpdateOp(SubjectsUpdateOp::MoveSubjectUp(
                        id,
                    )))
                    .unwrap();
            }
            SubjectsInput::MoveDownSubjectClicked(id) => {
                sender
                    .output(SubjectsOutput::UpdateOp(SubjectsUpdateOp::MoveSubjectDown(
                        id,
                    )))
                    .unwrap();
            }
            SubjectsInput::PeriodStatusUpdated(id, period_num, status) => {
                sender
                    .output(SubjectsOutput::UpdateOp(
                        SubjectsUpdateOp::UpdatePeriodStatus(
                            id,
                            self.week_pattern_ctx
                                .periods
                                .period_id_at(period_num)
                                .expect("valid period index"),
                            status,
                        ),
                    ))
                    .unwrap();
            }
            SubjectsInput::SubjectParamsSelected(params, week_pattern) => {
                sender
                    .output(SubjectsOutput::UpdateOp(
                        match self.subject_params_selection_reason {
                            SubjectParamsSelectionReason::New => {
                                SubjectsUpdateOp::AddNewSubject(params, week_pattern)
                            }
                            SubjectParamsSelectionReason::Edit(id) => {
                                SubjectsUpdateOp::UpdateSubject(id, params, week_pattern)
                            }
                        },
                    ))
                    .unwrap();
            }
            SubjectsInput::WeekPatternOp(op) => {
                sender.output(SubjectsOutput::WeekPatternOp(op)).unwrap();
            }
            SubjectsInput::PresentParent => {
                sender.output(SubjectsOutput::PresentParent).unwrap();
            }
        }
    }
}
