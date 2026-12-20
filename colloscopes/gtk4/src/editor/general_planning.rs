use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::factory::FactoryVecDeque;
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::GeneralPlanningUpdateOp;

mod annotation_dialog;
mod period_cut;
mod period_duration;
mod periods_display;
mod select_start_date;

#[derive(Debug)]
pub enum GeneralPlanningInput {
    Update(
        collomatique_state_colloscopes::periods::Periods,
        collomatique_state_colloscopes::weeks::Weeks,
    ),

    DeleteFirstWeekClicked,
    EditFirstWeekClicked,
    FirstWeekChanged(collomatique_time::WeekStart),

    AddPeriodClicked,
    WeekCountSelected(usize),

    EditPeriodClicked(collomatique_state_colloscopes::PeriodId),
    CutPeriodClicked(collomatique_state_colloscopes::PeriodId),
    DeletePeriodClicked(collomatique_state_colloscopes::PeriodId),
    MergePeriodClicked(collomatique_state_colloscopes::PeriodId),
    WeekStatusUpdated(collomatique_state_colloscopes::PeriodId, usize, bool),
    EditAnnotationClicked(collomatique_state_colloscopes::PeriodId, usize),
    AnnotationSelected(String),
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum GeneralPlanningOutput {
    UpdateOp(GeneralPlanningUpdateOp),
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

#[derive(Debug)]
enum WeekCountSelectionReason {
    New,
    Edit(collomatique_state_colloscopes::PeriodId),
    Cut(collomatique_state_colloscopes::PeriodId),
}

pub struct GeneralPlanning {
    periods: collomatique_state_colloscopes::periods::Periods,
    weeks: collomatique_state_colloscopes::weeks::Weeks,
    week_selection_reason: WeekCountSelectionReason,
    periods_list: FactoryVecDeque<periods_display::Entry>,

    select_start_date_dialog: Controller<select_start_date::Dialog>,
    period_duration_dialog: Controller<period_duration::Dialog>,
    period_cut_dialog: Controller<period_cut::Dialog>,
    annotation_dialog: Controller<annotation_dialog::Dialog>,

    week_being_annotated: Option<(collomatique_state_colloscopes::PeriodId, usize)>,
}

impl GeneralPlanning {
    fn first_week_value_text(&self) -> String {
        match &self.periods.first_week {
            Some(date) => format!("Lundi {}", date.monday().format("%d/%m/%Y")),
            None => "Non définie".to_string(),
        }
    }

    fn first_week_css_classes(&self) -> &'static [&'static str] {
        if self.periods.first_week.is_some() {
            &["heading", "numeric"]
        } else {
            &["dimmed"]
        }
    }

    fn count_total_weeks(&self) -> usize {
        self.weeks.walk(&self.periods).count()
    }

    fn count_interrogation_weeks(&self) -> usize {
        let mut count = 0usize;
        for (_id, _week_id, v) in self.weeks.walk(&self.periods) {
            if v.interrogations {
                count += 1;
            }
        }
        count
    }

    fn periods_section_subtitle(&self) -> String {
        let period_count = self.periods.ordered_period_list.len();
        if period_count == 0 {
            return String::from(
                "Découpez l'année en périodes et activez ou annotez chaque semaine.",
            );
        }
        let active_weeks = self.count_interrogation_weeks();
        let total_weeks = self.count_total_weeks();
        let active_word = if active_weeks <= 1 {
            "semaine de colles"
        } else {
            "semaines de colles"
        };
        let period_word = if period_count <= 1 {
            "période"
        } else {
            "périodes"
        };
        if active_weeks == total_weeks {
            format!("{active_weeks} {active_word} au total ({period_count} {period_word}).")
        } else {
            format!(
                "{active_weeks} {active_word} sur {total_weeks} au total ({period_count} {period_word})."
            )
        }
    }

    /// The period as the shared vocabulary names it, noun-less — the row
    /// factory owns the « Période » in front.
    fn render_period(&self, id: collomatique_state_colloscopes::PeriodId) -> String {
        collomatique_ui_text::rendering::render_period(&self.periods, &self.weeks, id)
            .expect("the period comes from the document being displayed")
    }

    /// One `(week title, week state)` pair per week of a period, in order.
    fn render_weeks(
        &self,
        id: collomatique_state_colloscopes::PeriodId,
    ) -> Vec<(String, collomatique_state_colloscopes::weeks::WeekDesc)> {
        let Some(weeks) = self.weeks.weeks_for_period(id) else {
            return Vec::new();
        };
        weeks
            .map(|(week_id, week)| {
                let title = collomatique_ui_text::rendering::render_week(
                    &self.periods,
                    &self.weeks,
                    *week_id,
                )
                .expect("the week comes from the document being displayed");
                (title, week.desc())
            })
            .collect()
    }
}

#[relm4::component(pub)]
impl Component for GeneralPlanning {
    type Input = GeneralPlanningInput;
    type Output = GeneralPlanningOutput;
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
                    set_spacing: 30,

                    // Calendar overview section
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 12,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,

                            gtk::Label {
                                add_css_class: "title-4",
                                set_halign: gtk::Align::Start,
                                set_label: "Calendrier",
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_wrap: true,
                                set_label: "Date de rentrée utilisée pour calculer les dates des semaines.",
                            },
                        },

                        gtk::ListBox {
                            add_css_class: "boxed-list",
                            set_selection_mode: gtk::SelectionMode::None,

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Début de la première semaine",
                                set_subtitle: "Lundi de la première semaine de colles",

                                add_suffix = &gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 4,
                                    set_valign: gtk::Align::Center,

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_valign: gtk::Align::Center,
                                        set_margin_end: 6,
                                        #[watch]
                                        set_label: &model.first_week_value_text(),
                                        #[watch]
                                        set_css_classes: model.first_week_css_classes(),
                                    },

                                    gtk::Button {
                                        set_icon_name: "document-edit-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        set_tooltip_text: Some("Modifier la date de début"),
                                        connect_clicked => GeneralPlanningInput::EditFirstWeekClicked,
                                    },

                                    gtk::Button {
                                        #[watch]
                                        set_sensitive: model.periods.first_week.is_some(),
                                        set_icon_name: "edit-delete-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        set_tooltip_text: Some("Effacer la date de début"),
                                        connect_clicked => GeneralPlanningInput::DeleteFirstWeekClicked,
                                    },
                                },
                            },
                        },
                    },

                    // Periods section
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 16,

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
                                    add_css_class: "title-4",
                                    set_halign: gtk::Align::Start,
                                    set_label: "Périodes",
                                },

                                gtk::Label {
                                    add_css_class: "dimmed",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_wrap: true,
                                    #[watch]
                                    set_label: &model.periods_section_subtitle(),
                                },
                            },

                            gtk::Button {
                                add_css_class: "suggested-action",
                                set_valign: gtk::Align::Center,
                                set_tooltip_text: Some("Ajouter une nouvelle période à la fin du planning"),
                                connect_clicked => GeneralPlanningInput::AddPeriodClicked,
                                adw::ButtonContent {
                                    set_icon_name: "list-add-symbolic",
                                    set_label: "Ajouter une période",
                                },
                            },
                        },

                        #[local_ref]
                        periods_box -> gtk::Box {
                            set_hexpand: true,
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 22,
                            #[watch]
                            set_visible: !model.periods.is_empty(),
                        },

                        // Empty state card
                        gtk::Box {
                            add_css_class: "card",
                            set_orientation: gtk::Orientation::Vertical,
                            set_halign: gtk::Align::Fill,
                            #[watch]
                            set_visible: model.periods.is_empty(),

                            gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 8,
                                set_margin_top: 28,
                                set_margin_bottom: 28,
                                set_margin_start: 24,
                                set_margin_end: 24,

                                gtk::Label {
                                    add_css_class: "title-4",
                                    set_halign: gtk::Align::Center,
                                    set_justify: gtk::Justification::Center,
                                    set_wrap: true,
                                    set_label: "Aucune période configurée",
                                },

                                gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Center,
                                    set_justify: gtk::Justification::Center,
                                    set_wrap: true,
                                    set_label: "Ajoutez une première période pour définir les semaines de colles de l'année.",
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
        let select_start_date_dialog = select_start_date::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                select_start_date::DialogOutput::Accepted(date) => {
                    GeneralPlanningInput::FirstWeekChanged(date)
                }
                select_start_date::DialogOutput::PresentParent => {
                    GeneralPlanningInput::PresentParent
                }
            });
        let period_duration_dialog = period_duration::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                period_duration::DialogOutput::Accepted(week_count) => {
                    GeneralPlanningInput::WeekCountSelected(week_count)
                }
                period_duration::DialogOutput::PresentParent => GeneralPlanningInput::PresentParent,
            });
        let period_cut_dialog = period_cut::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                period_cut::DialogOutput::Accepted(week_count) => {
                    GeneralPlanningInput::WeekCountSelected(week_count)
                }
                period_cut::DialogOutput::PresentParent => GeneralPlanningInput::PresentParent,
            });
        let annotation_dialog = annotation_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                annotation_dialog::DialogOutput::Accepted(new_annotation) => {
                    GeneralPlanningInput::AnnotationSelected(new_annotation)
                }
                annotation_dialog::DialogOutput::PresentParent => {
                    GeneralPlanningInput::PresentParent
                }
            });
        let periods_list = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                periods_display::EntryOutput::EditClicked(period_id) => {
                    GeneralPlanningInput::EditPeriodClicked(period_id)
                }
                periods_display::EntryOutput::CutClicked(period_id) => {
                    GeneralPlanningInput::CutPeriodClicked(period_id)
                }
                periods_display::EntryOutput::DeleteClicked(period_id) => {
                    GeneralPlanningInput::DeletePeriodClicked(period_id)
                }
                periods_display::EntryOutput::MergeClicked(period_id) => {
                    GeneralPlanningInput::MergePeriodClicked(period_id)
                }
                periods_display::EntryOutput::WeekStatusUpdated(period_id, num, state) => {
                    GeneralPlanningInput::WeekStatusUpdated(period_id, num, state)
                }
                periods_display::EntryOutput::EditAnnotationClicked(period_id, num) => {
                    GeneralPlanningInput::EditAnnotationClicked(period_id, num)
                }
            });
        let model = GeneralPlanning {
            periods: collomatique_state_colloscopes::periods::Periods::default(),
            weeks: collomatique_state_colloscopes::weeks::Weeks::default(),
            week_selection_reason: WeekCountSelectionReason::New,
            periods_list,
            select_start_date_dialog,
            period_duration_dialog,
            period_cut_dialog,
            annotation_dialog,
            week_being_annotated: None,
        };
        let periods_box = model.periods_list.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            GeneralPlanningInput::Update(new_periods, new_weeks) => {
                self.periods = new_periods;
                self.weeks = new_weeks;

                let new_data = self
                    .periods
                    .period_ids()
                    .map(|id| periods_display::EntryData {
                        title: self.render_period(id),
                        weeks: self.render_weeks(id),
                        period_id: id,
                    })
                    .collect::<Vec<_>>();

                crate::tools::factories::update_vec_deque(
                    &mut self.periods_list,
                    new_data.into_iter(),
                    periods_display::EntryInput::UpdateData,
                );
            }
            GeneralPlanningInput::DeleteFirstWeekClicked => {
                sender
                    .output(GeneralPlanningOutput::UpdateOp(
                        GeneralPlanningUpdateOp::DeleteFirstWeek,
                    ))
                    .unwrap();
            }
            GeneralPlanningInput::EditFirstWeekClicked => {
                self.select_start_date_dialog
                    .sender()
                    .send(select_start_date::DialogInput::Show(
                        match &self.periods.first_week {
                            Some(date) => date.clone(),
                            None => collomatique_time::WeekStart::from_today(),
                        },
                    ))
                    .unwrap();
            }
            GeneralPlanningInput::FirstWeekChanged(date) => {
                sender
                    .output(GeneralPlanningOutput::UpdateOp(
                        GeneralPlanningUpdateOp::UpdateFirstWeek(date),
                    ))
                    .unwrap();
            }
            GeneralPlanningInput::AddPeriodClicked => {
                self.week_selection_reason = WeekCountSelectionReason::New;
                self.period_duration_dialog
                    .sender()
                    .send(period_duration::DialogInput::Show(10))
                    .unwrap();
            }
            GeneralPlanningInput::WeekCountSelected(week_count) => sender
                .output(GeneralPlanningOutput::UpdateOp(
                    match self.week_selection_reason {
                        WeekCountSelectionReason::New => {
                            GeneralPlanningUpdateOp::AddNewPeriod(week_count)
                        }
                        WeekCountSelectionReason::Edit(id) => {
                            GeneralPlanningUpdateOp::UpdatePeriodWeekCount(id, week_count)
                        }
                        WeekCountSelectionReason::Cut(id) => {
                            GeneralPlanningUpdateOp::CutPeriod(id, week_count)
                        }
                    },
                ))
                .unwrap(),
            GeneralPlanningInput::EditPeriodClicked(period_id) => {
                self.week_selection_reason = WeekCountSelectionReason::Edit(period_id);
                let current_week_count = self.weeks.week_count_for_period(period_id).unwrap_or(0);
                self.period_duration_dialog
                    .sender()
                    .send(period_duration::DialogInput::Show(current_week_count))
                    .unwrap();
            }
            GeneralPlanningInput::CutPeriodClicked(period_id) => {
                self.week_selection_reason = WeekCountSelectionReason::Cut(period_id);
                let current_week_count = self.weeks.week_count_for_period(period_id).unwrap_or(0);
                self.period_cut_dialog
                    .sender()
                    .send(period_cut::DialogInput::Show(current_week_count))
                    .unwrap();
            }
            GeneralPlanningInput::DeletePeriodClicked(period_id) => sender
                .output(GeneralPlanningOutput::UpdateOp(
                    GeneralPlanningUpdateOp::DeletePeriodAndWeeks(period_id),
                ))
                .unwrap(),
            GeneralPlanningInput::MergePeriodClicked(period_id) => sender
                .output(GeneralPlanningOutput::UpdateOp(
                    GeneralPlanningUpdateOp::MergeWithPreviousPeriod(period_id),
                ))
                .unwrap(),
            GeneralPlanningInput::WeekStatusUpdated(period_id, week_num, state) => sender
                .output(GeneralPlanningOutput::UpdateOp(
                    GeneralPlanningUpdateOp::UpdateWeekStatus(period_id, week_num, state),
                ))
                .unwrap(),
            GeneralPlanningInput::EditAnnotationClicked(period_id, week_num) => {
                self.week_being_annotated = Some((period_id, week_num));
                let current_annotation = self
                    .weeks
                    .weeks_for_period(period_id)
                    .into_iter()
                    .flatten()
                    .map(|(_, w)| w)
                    .nth(week_num)
                    .expect("Week number should be valid")
                    .annotation
                    .clone()
                    .map(|x| x.into_inner())
                    .unwrap_or_default();
                self.annotation_dialog
                    .sender()
                    .send(annotation_dialog::DialogInput::Show(current_annotation))
                    .unwrap();
            }
            GeneralPlanningInput::AnnotationSelected(new_annotation) => {
                let (period_id, week_num) = self
                    .week_being_annotated
                    .take()
                    .expect("There should be a selected week for the annotation");

                sender
                    .output(GeneralPlanningOutput::UpdateOp(
                        GeneralPlanningUpdateOp::UpdateWeekAnnotation(
                            period_id,
                            week_num,
                            non_empty_string::NonEmptyString::new(new_annotation).ok(),
                        ),
                    ))
                    .unwrap();
            }
            GeneralPlanningInput::PresentParent => {
                sender.output(GeneralPlanningOutput::PresentParent).unwrap();
            }
        }
    }
}
