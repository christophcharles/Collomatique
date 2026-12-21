use gtk::prelude::{BoxExt, ButtonExt, OrientableExt, ToggleButtonExt, WidgetExt};
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, FactorySender,
};
use relm4::{adw, gtk};

use collomatique_ops::AssignmentsUpdateOp;

mod assignments_display;

/// Up to this many periods, the selector uses a horizontal linked row of
/// toggle buttons in the page header; beyond that, it falls back to a compact
/// dropdown so the header never crowds narrow windows.
const MAX_PERIOD_TOGGLE_BUTTONS: usize = 4;

#[derive(Debug)]
pub enum AssignmentsInput {
    Update(
        collomatique_state_colloscopes::periods::Periods,
        collomatique_state_colloscopes::weeks::Weeks,
        collomatique_state_colloscopes::subjects::Subjects,
        collomatique_state_colloscopes::students::Students,
        collomatique_state_colloscopes::assignments::Assignments,
    ),
    SelectPeriod(collomatique_state_colloscopes::PeriodId),
    PeriodDropdownChanged(Option<usize>),
    UpdateStatus(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::SubjectId,
        bool,
    ),
    UpdateStatusAll(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::SubjectId,
        bool,
    ),
    CopyPreviousPeriod(collomatique_state_colloscopes::PeriodId),
}

pub struct Assignments {
    periods: collomatique_state_colloscopes::periods::Periods,
    weeks: collomatique_state_colloscopes::weeks::Weeks,
    subjects: collomatique_state_colloscopes::subjects::Subjects,
    students: collomatique_state_colloscopes::students::Students,
    assignments: collomatique_state_colloscopes::assignments::Assignments,

    selected_period: Option<collomatique_state_colloscopes::PeriodId>,
    period_tabs: FactoryVecDeque<PeriodTabButton>,
    period_dropdown: Controller<crate::widgets::droplist::Widget>,
    period_display: Controller<assignments_display::PeriodDisplay>,
}

#[relm4::component(pub)]
impl Component for Assignments {
    type Input = AssignmentsInput;
    type Output = AssignmentsUpdateOp;
    type Init = ();
    type CommandOutput = ();

    view! {
        #[root]
        // Wider clamp than text/row panels (840) so multi-column
        // student x subject matrices fit comfortably on large screens
        // without premature horizontal scrolling, while staying centered.
        adw::Clamp {
            set_maximum_size: 1100,
            set_tightening_threshold: 700,
            set_hexpand: true,
            set_vexpand: true,

            #[wrap(Some)]
            set_child = &gtk::Box {
                set_hexpand: true,
                set_vexpand: true,
                set_orientation: gtk::Orientation::Vertical,
                set_margin_top: 24,
                set_margin_bottom: 24,
                set_margin_start: 18,
                set_margin_end: 18,
                set_spacing: 16,

                // Page header (title + subtitle on the left, period selector on the right)
                gtk::Box {
                    set_hexpand: true,
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 12,
                    set_valign: gtk::Align::Center,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 2,
                        set_hexpand: true,
                        set_valign: gtk::Align::Center,

                        gtk::Label {
                            add_css_class: "title-3",
                            set_halign: gtk::Align::Start,
                            set_label: "Inscriptions dans les matières",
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

                    // Period selector (only when there are 2+ periods)
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_valign: gtk::Align::Center,
                        #[watch]
                        set_visible: model.periods.period_count() > 1,

                        #[local_ref]
                        period_tabs_widget -> gtk::Box {
                            add_css_class: "linked",
                            set_orientation: gtk::Orientation::Horizontal,
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_visible: !model.use_period_dropdown(),
                        },

                        gtk::Box {
                            set_valign: gtk::Align::Center,
                            set_tooltip_text: Some("Choisir la période à afficher"),
                            #[watch]
                            set_visible: model.use_period_dropdown(),
                            append: model.period_dropdown.widget(),
                        },
                    },
                },

                // Active period display (fills remaining vertical space)
                gtk::Box {
                    set_hexpand: true,
                    set_vexpand: true,
                    #[watch]
                    set_visible: !model.periods.is_empty(),
                    append: model.period_display.widget(),
                },

                // Empty state (directly on background, no card, since items are period groups)
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 8,
                    set_halign: gtk::Align::Center,
                    set_valign: gtk::Align::Center,
                    set_vexpand: true,
                    set_margin_top: 32,
                    set_margin_bottom: 32,
                    set_margin_start: 24,
                    set_margin_end: 24,
                    #[watch]
                    set_visible: model.periods.is_empty(),

                    gtk::Label {
                        add_css_class: "title-4",
                        add_css_class: "dimmed",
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
                        set_label: "Ajoutez d'abord des périodes dans le panneau Planning général pour gérer les inscriptions.",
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
        let period_tabs = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                PeriodTabOutput::Selected(period_id) => AssignmentsInput::SelectPeriod(period_id),
            });

        let period_dropdown = crate::widgets::droplist::Widget::builder()
            .launch(crate::widgets::droplist::WidgetParams {
                initial_list: vec![],
                initial_selected: None,
                enable_search: false,
                width_request: 260,
            })
            .forward(sender.input_sender(), |msg| match msg {
                crate::widgets::droplist::WidgetOutput::SelectionChanged(num) => {
                    AssignmentsInput::PeriodDropdownChanged(num)
                }
            });

        let period_display = assignments_display::PeriodDisplay::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                assignments_display::PeriodDisplayOutput::UpdateStatus(
                    period_id,
                    student_id,
                    subject_id,
                    new_status,
                ) => AssignmentsInput::UpdateStatus(period_id, student_id, subject_id, new_status),
                assignments_display::PeriodDisplayOutput::UpdateStatusAll(
                    period_id,
                    subject_id,
                    new_status,
                ) => AssignmentsInput::UpdateStatusAll(period_id, subject_id, new_status),
                assignments_display::PeriodDisplayOutput::CopyPreviousPeriod(period_id) => {
                    AssignmentsInput::CopyPreviousPeriod(period_id)
                }
            });

        let model = Assignments {
            periods: collomatique_state_colloscopes::periods::Periods::default(),
            weeks: collomatique_state_colloscopes::weeks::Weeks::default(),
            subjects: collomatique_state_colloscopes::subjects::Subjects::default(),
            students: collomatique_state_colloscopes::students::Students::default(),
            assignments: collomatique_state_colloscopes::assignments::Assignments::default(),
            selected_period: None,
            period_tabs,
            period_dropdown,
            period_display,
        };

        let period_tabs_widget = model.period_tabs.widget();

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            AssignmentsInput::Update(
                new_periods,
                new_weeks,
                new_subjects,
                new_students,
                new_assignments,
            ) => {
                self.periods = new_periods;
                self.weeks = new_weeks;
                self.subjects = new_subjects;
                self.students = new_students;
                self.assignments = new_assignments;

                self.reconcile_selected_period();
                self.update_period_selectors();
                self.update_period_display();
            }
            AssignmentsInput::SelectPeriod(period_id) => {
                if self.selected_period == Some(period_id) {
                    return;
                }
                if !self.periods.period_ids().any(|id| id == period_id) {
                    return;
                }
                self.selected_period = Some(period_id);
                self.update_period_selectors();
                self.update_period_display();
            }
            AssignmentsInput::PeriodDropdownChanged(num) => {
                if !self.use_period_dropdown() {
                    return;
                }
                let Some(idx) = num else {
                    return;
                };
                let Some(period_id) = self.periods.period_ids().nth(idx) else {
                    return;
                };
                if self.selected_period == Some(period_id) {
                    return;
                }
                self.selected_period = Some(period_id);
                self.update_period_display();
            }
            AssignmentsInput::UpdateStatus(period_id, student_id, subject_id, new_status) => {
                sender
                    .output(AssignmentsUpdateOp::Assign(
                        period_id, student_id, subject_id, new_status,
                    ))
                    .unwrap();
            }
            AssignmentsInput::CopyPreviousPeriod(period_id) => {
                sender
                    .output(AssignmentsUpdateOp::DuplicatePreviousPeriod(period_id))
                    .unwrap();
            }
            AssignmentsInput::UpdateStatusAll(period_id, subject_id, new_status) => {
                sender
                    .output(AssignmentsUpdateOp::AssignAll(
                        period_id, subject_id, new_status,
                    ))
                    .unwrap();
            }
        }
    }
}

impl Assignments {
    fn use_period_dropdown(&self) -> bool {
        self.periods.period_count() > MAX_PERIOD_TOGGLE_BUTTONS
    }

    fn selected_period_index(&self) -> Option<usize> {
        let selected = self.selected_period?;
        self.periods.period_ids().position(|id| id == selected)
    }

    fn reconcile_selected_period(&mut self) {
        let still_exists = self
            .selected_period
            .is_some_and(|sel| self.periods.period_ids().any(|id| id == sel));
        if !still_exists {
            self.selected_period = self.periods.period_ids().next();
        }
    }

    fn copy_previous_tooltip(&self) -> Option<String> {
        let idx = self.selected_period_index()?;
        if idx == 0 {
            return None;
        }
        let prev_id = self.periods.period_ids().nth(idx - 1)?;
        let prev_title =
            collomatique_ui_text::rendering::render_period(&self.periods, &self.weeks, prev_id)
                .ok()?;
        Some(format!(
            "Remplacer par les inscriptions de la période {prev_title}"
        ))
    }

    fn section_subtitle(&self) -> String {
        let period_count = self.periods.period_count();
        if period_count == 0 {
            return String::from(
                "Indiquez pour chaque période les matières suivies par chaque élève.",
            );
        }
        let student_count = self.students.student_map.len();
        let subject_count = self.subjects.ordered_subject_list.len();
        let period_word = if period_count <= 1 {
            "période"
        } else {
            "périodes"
        };
        let student_word = if student_count <= 1 {
            "élève"
        } else {
            "élèves"
        };
        let subject_word = if subject_count <= 1 {
            "matière"
        } else {
            "matières"
        };
        format!(
            "{period_count} {period_word} · {student_count} {student_word} · {subject_count} {subject_word}."
        )
    }

    fn update_period_selectors(&mut self) {
        if self.periods.period_count() <= 1 {
            crate::tools::factories::update_vec_deque(
                &mut self.period_tabs,
                std::iter::empty(),
                PeriodTabInput::UpdateData,
            );
            return;
        }

        if self.use_period_dropdown() {
            let list: Vec<String> = self
                .periods
                .period_ids()
                .map(|id| {
                    let rendered = collomatique_ui_text::rendering::render_period(
                        &self.periods,
                        &self.weeks,
                        id,
                    )
                    .expect("the period comes from the document being displayed");
                    format!("Période {rendered}")
                })
                .collect();
            let selected_idx = self.selected_period_index();
            self.period_dropdown
                .sender()
                .send(crate::widgets::droplist::WidgetInput::UpdateList(
                    list,
                    selected_idx,
                ))
                .unwrap();
        } else {
            let tabs_data: Vec<PeriodTabData> = self
                .periods
                .period_ids()
                .enumerate()
                .map(|(period_index, id)| {
                    let rendered = collomatique_ui_text::rendering::render_period(
                        &self.periods,
                        &self.weeks,
                        id,
                    )
                    .expect("the period comes from the document being displayed");
                    PeriodTabData {
                        period_id: id,
                        label: format!("Période {}", period_index + 1),
                        tooltip: format!("Période {rendered}"),
                        selected: self.selected_period == Some(id),
                    }
                })
                .collect();
            crate::tools::factories::update_vec_deque(
                &mut self.period_tabs,
                tabs_data.into_iter(),
                PeriodTabInput::UpdateData,
            );
        }
    }

    fn update_period_display(&mut self) {
        let data = self.selected_period.map(|id| {
            let filtered_subjects = self
                .subjects
                .ordered_subject_list
                .iter()
                .filter(|(_subject_id, subject)| !subject.excluded_periods.contains(&id))
                .map(|(sid, s)| (sid, s.clone()))
                .collect();

            let mut filtered_students: Vec<_> = self
                .students
                .student_map
                .iter()
                .filter_map(|(student_id, student)| {
                    if !student.excluded_periods.contains(&id) {
                        Some((student_id, student.clone()))
                    } else {
                        None
                    }
                })
                .collect();

            filtered_students.sort_by(|a, b| {
                let surname_cmp = a.1.desc.surname.cmp(&b.1.desc.surname);
                if surname_cmp != std::cmp::Ordering::Equal {
                    return surname_cmp;
                }

                let firstname_cmp = a.1.desc.firstname.cmp(&b.1.desc.firstname);
                if firstname_cmp != std::cmp::Ordering::Equal {
                    return firstname_cmp;
                }

                a.0.cmp(&b.0)
            });

            let period_index = self.selected_period_index().unwrap_or(0);
            assignments_display::PeriodDisplayData {
                period_id: id,
                title: collomatique_ui_text::rendering::render_period(
                    &self.periods,
                    &self.weeks,
                    id,
                )
                .expect("the period comes from the document being displayed"),
                has_previous_period: period_index > 0,
                copy_previous_tooltip: self.copy_previous_tooltip(),
                filtered_subjects,
                filtered_students,
                period_assignments: self
                    .assignments
                    .subjects_for_period(id)
                    .map(|(subject_id, students)| (subject_id, students.clone()))
                    .collect(),
            }
        });

        self.period_display
            .sender()
            .send(assignments_display::PeriodDisplayInput::UpdateData(data))
            .unwrap();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PeriodTabData {
    period_id: collomatique_state_colloscopes::PeriodId,
    label: String,
    tooltip: String,
    selected: bool,
}

#[derive(Debug)]
struct PeriodTabButton {
    data: PeriodTabData,
}

#[derive(Debug, Clone)]
enum PeriodTabInput {
    UpdateData(PeriodTabData),
    Toggled(bool),
}

#[derive(Debug, Clone)]
enum PeriodTabOutput {
    Selected(collomatique_state_colloscopes::PeriodId),
}

#[relm4::factory]
impl FactoryComponent for PeriodTabButton {
    type Init = PeriodTabData;
    type Input = PeriodTabInput;
    type Output = PeriodTabOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        toggle_btn = gtk::ToggleButton {
            #[watch]
            set_label: &self.data.label,
            #[watch]
            set_tooltip_text: Some(&self.data.tooltip),
            #[track(toggle_btn.is_active() != self.data.selected)]
            #[block_signal(toggled_handler)]
            set_active: self.data.selected,
            connect_toggled[sender] => move |btn| {
                sender.input(PeriodTabInput::Toggled(btn.is_active()));
            } @ toggled_handler,
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self { data }
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            PeriodTabInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            PeriodTabInput::Toggled(active) => {
                if active && !self.data.selected {
                    sender
                        .output(PeriodTabOutput::Selected(self.data.period_id))
                        .unwrap();
                }
                // When clicking the already-active tab, `active` becomes false
                // while `self.data.selected` stays true; the `#[track]` guard
                // in `view!` immediately restores it to active with the signal
                // blocked.
            }
        }
    }
}
