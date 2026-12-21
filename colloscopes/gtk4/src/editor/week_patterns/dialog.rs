use adw::prelude::{EditableExt, PreferencesGroupExt, PreferencesRowExt};
use chrono::Datelike;
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, GridExt, GtkWindowExt, OrientableExt, WidgetExt,
};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{ComponentParts, ComponentSender, SimpleComponent};
use relm4::{adw, gtk};

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    should_redraw: bool,
    periods: collomatique_state_colloscopes::periods::Periods,
    weeks_state: collomatique_state_colloscopes::weeks::Weeks,
    /// The pattern's name being edited.
    name: String,
    /// The pattern edited positionally: one bit per week in global walk order,
    /// `true` = active (not excluded). Converted to/from the sparse core
    /// `WeekPattern` (its `excluded_weeks` set) at the `Show`/`Accept` boundary.
    weeks: Vec<bool>,
    /// Optional reminder displayed when the edited pattern is shared with other
    /// slots, subjects, or incompatibilities.
    usage_warning: Option<String>,
    period_entries: FactoryVecDeque<PeriodEntry>,
}

#[derive(Debug)]
pub enum DialogInput {
    Show {
        periods: collomatique_state_colloscopes::periods::Periods,
        weeks: collomatique_state_colloscopes::weeks::Weeks,
        week_pattern: collomatique_state_colloscopes::week_patterns::WeekPattern,
        usage_warning: Option<String>,
    },
    Cancel,
    Accept,
    UpdateName(String),
    UpdateStatusInPattern(usize, bool),
    AllWeeksClicked,
    NoWeeksClicked,
    EvenCalendarWeeksClicked,
    OddCalendarWeeksClicked,
    EvenScheduleWeeksClicked,
    OddScheduleWeeksClicked,
}

#[derive(Debug)]
pub enum DialogOutput {
    Accepted(collomatique_state_colloscopes::week_patterns::WeekPattern),
    /// The dialog just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

#[relm4::component(pub)]
impl SimpleComponent for Dialog {
    type Init = ();

    type Input = DialogInput;
    type Output = DialogOutput;

    view! {
        #[root]
        root_window = adw::Window {
            set_modal: true,
            set_resizable: true,
            #[watch]
            set_visible: !model.hidden,
            set_title: Some("Configuration du modèle"),
            set_default_size: (500, 700),
            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => DialogInput::Cancel,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Valider",
                        add_css_class: "suggested-action",
                        connect_clicked => DialogInput::Accept,
                    },
                },
                #[name(scrolled_window)]
                #[wrap(Some)]
                set_content = &gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),
                    gtk::Box {
                        set_hexpand: true,
                        set_margin_top: 16,
                        set_margin_bottom: 20,
                        set_margin_start: 16,
                        set_margin_end: 16,
                        set_spacing: 18,
                        set_orientation: gtk::Orientation::Vertical,
                        gtk::Box {
                            add_css_class: "card",
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 10,
                            #[watch]
                            set_visible: model.usage_warning.is_some(),
                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 10,
                                set_margin_top: 10,
                                set_margin_bottom: 10,
                                set_margin_start: 12,
                                set_margin_end: 12,
                                gtk::Image {
                                    set_icon_name: Some("dialog-warning-symbolic"),
                                    add_css_class: "warning",
                                    set_valign: gtk::Align::Center,
                                },
                                gtk::Label {
                                    add_css_class: "caption",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_wrap: true,
                                    set_hexpand: true,
                                    #[watch]
                                    set_label: model.usage_warning.as_deref().unwrap_or(""),
                                },
                            },
                        },
                        adw::PreferencesGroup {
                            set_hexpand: true,
                            #[name(name_entry)]
                            adw::EntryRow {
                                set_hexpand: true,
                                set_title: "Nom du modèle",
                                #[track(model.should_redraw)]
                                set_text: &model.name,
                                connect_text_notify[sender] => move |widget| {
                                    let text : String = widget.text().into();
                                    sender.input(DialogInput::UpdateName(text));
                                },
                            },
                        },
                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 8,
                            gtk::Label {
                                add_css_class: "heading",
                                set_label: "Options de préremplissage",
                                set_halign: gtk::Align::Start,
                            },
                            #[name(btn_grid)]
                            gtk::Grid {
                                set_hexpand: true,
                                set_column_homogeneous: true,
                                set_row_homogeneous: true,
                                set_column_spacing: 8,
                                set_row_spacing: 8,
                            },
                        },
                        #[local_ref]
                        period_entries_widget -> gtk::Box {
                            set_hexpand: true,
                            set_spacing: 16,
                            set_orientation: gtk::Orientation::Vertical,
                        },
                    },
                },
            }
        },
        all_weeks_btn = gtk::Button {
            set_label: "Toutes les semaines",
            set_hexpand: true,
            connect_clicked => DialogInput::AllWeeksClicked,
        },
        no_weeks_btn = gtk::Button {
            set_label: "Aucune semaine",
            set_hexpand: true,
            connect_clicked => DialogInput::NoWeeksClicked,
        },
        even_calendar_weeks_btn = gtk::Button {
            set_label: "Semaines paires (calendaires)",
            set_hexpand: true,
            #[watch]
            set_sensitive: model.periods.first_week.is_some(),
            connect_clicked => DialogInput::EvenCalendarWeeksClicked,
        },
        odd_calendar_weeks_btn = gtk::Button {
            set_label: "Semaines impaires (calendaires)",
            set_hexpand: true,
            #[watch]
            set_sensitive: model.periods.first_week.is_some(),
            connect_clicked => DialogInput::OddCalendarWeeksClicked,
        },
        even_schedule_weeks_btn = gtk::Button {
            set_label: "Semaines paires (colloscope)",
            set_hexpand: true,
            connect_clicked => DialogInput::EvenScheduleWeeksClicked,
        },
        odd_schedule_weeks_btn = gtk::Button {
            set_label: "Semaines impaires (colloscope)",
            set_hexpand: true,
            connect_clicked => DialogInput::OddScheduleWeeksClicked,
        },
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let periods = collomatique_state_colloscopes::periods::Periods::default();
        let weeks_state = collomatique_state_colloscopes::weeks::Weeks::default();

        let period_entries = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                PeriodOutput::UpdateStatusInPattern(week_num, new_status) => {
                    DialogInput::UpdateStatusInPattern(week_num, new_status)
                }
            });

        let model = Dialog {
            hidden: true,
            move_front: false,
            should_redraw: false,
            periods,
            weeks_state,
            name: "Placeholder".into(),
            weeks: vec![],
            usage_warning: None,
            period_entries,
        };

        let period_entries_widget = model.period_entries.widget();
        let widgets = view_output!();

        widgets.btn_grid.attach(&widgets.all_weeks_btn, 0, 0, 1, 1);
        widgets.btn_grid.attach(&widgets.no_weeks_btn, 1, 0, 1, 1);
        widgets
            .btn_grid
            .attach(&widgets.even_calendar_weeks_btn, 1, 1, 1, 1);
        widgets
            .btn_grid
            .attach(&widgets.odd_calendar_weeks_btn, 0, 1, 1, 1);
        widgets
            .btn_grid
            .attach(&widgets.even_schedule_weeks_btn, 1, 2, 1, 1);
        widgets
            .btn_grid
            .attach(&widgets.odd_schedule_weeks_btn, 0, 2, 1, 1);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.should_redraw = false;
        self.move_front = false;
        match msg {
            DialogInput::Show {
                periods,
                weeks: weeks_state,
                week_pattern,
                usage_warning,
            } => {
                self.hidden = false;
                self.move_front = true;
                self.should_redraw = true;
                // Project the sparse core pattern into positional bits, in the
                // global walk order the UI is indexed by.
                self.weeks = weeks_state
                    .walk(&periods)
                    .map(|(_period_id, week_id, _week)| {
                        !week_pattern.excluded_weeks.contains(&week_id)
                    })
                    .collect();
                self.name = week_pattern.name;
                self.periods = periods;
                self.weeks_state = weeks_state;
                self.usage_warning = usage_warning;

                self.update_factory();
            }
            DialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
            DialogInput::Accept => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    // Fold the positional bits back into the sparse exclusion set.
                    let excluded_weeks = self
                        .weeks_state
                        .walk(&self.periods)
                        .zip(self.weeks.iter())
                        .filter_map(|((_period_id, week_id, _week), active)| {
                            (!*active).then_some(week_id)
                        })
                        .collect();
                    let week_pattern = collomatique_state_colloscopes::week_patterns::WeekPattern {
                        name: self.name.clone(),
                        excluded_weeks,
                    };
                    sender.output(DialogOutput::Accepted(week_pattern)).unwrap();
                }
            }
            DialogInput::UpdateName(new_name) => {
                if self.name == new_name {
                    return;
                }
                self.name = new_name;
            }
            DialogInput::UpdateStatusInPattern(week_num, new_status) => {
                if self.weeks.get(week_num).cloned().unwrap_or(true) == new_status {
                    return;
                }
                self.weeks[week_num] = new_status;
            }
            DialogInput::AllWeeksClicked => {
                self.weeks.fill(true);
                self.update_factory();
            }
            DialogInput::NoWeeksClicked => {
                self.weeks.fill(false);
                self.update_factory();
            }
            DialogInput::EvenCalendarWeeksClicked => {
                let Some(global_first_week) = &self.periods.first_week else {
                    panic!("Even calendar weeks needs a first week data");
                };
                let first_week_number = global_first_week.monday().iso_week().week();

                let mut next_status = (first_week_number % 2) == 0;
                for status in &mut self.weeks {
                    *status = next_status;
                    next_status = !next_status;
                }

                self.update_factory();
            }
            DialogInput::OddCalendarWeeksClicked => {
                let Some(global_first_week) = &self.periods.first_week else {
                    panic!("Odd calendar weeks needs a first week data");
                };
                let first_week_number = global_first_week.monday().iso_week().week();

                let mut next_status = (first_week_number % 2) == 1;
                for status in &mut self.weeks {
                    *status = next_status;
                    next_status = !next_status;
                }

                self.update_factory();
            }
            DialogInput::EvenScheduleWeeksClicked => {
                let mut next_status = false;

                let status_in_periods = self.build_status_in_periods();
                for (status, week_desc) in self.weeks.iter_mut().zip(status_in_periods.iter()) {
                    if week_desc.interrogations {
                        *status = next_status;
                        next_status = !next_status;
                    } else {
                        *status = false;
                    }
                }

                self.update_factory();
            }
            DialogInput::OddScheduleWeeksClicked => {
                let mut next_status = true;

                let status_in_periods = self.build_status_in_periods();
                for (status, week_desc) in self.weeks.iter_mut().zip(status_in_periods.iter()) {
                    if week_desc.interrogations {
                        *status = next_status;
                        next_status = !next_status;
                    } else {
                        *status = false;
                    }
                }

                self.update_factory();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
        if self.should_redraw {
            let adj = widgets.scrolled_window.vadjustment();
            adj.set_value(0.);
            widgets.name_entry.grab_focus();
        }
    }
}

impl Dialog {
    fn build_status_in_periods(&self) -> Vec<collomatique_state_colloscopes::weeks::WeekDesc> {
        let mut output = vec![];
        for (_id, _week_id, week) in self.weeks_state.walk(&self.periods) {
            output.push(week.desc());
        }
        output
    }

    fn update_factory(&mut self) {
        let new_data = self
            .periods
            .period_ids()
            .scan(0usize, |acc, id| {
                let desc = self
                    .weeks_state
                    .weeks_desc_vec_for_period(id)
                    .unwrap_or_default();
                let current_first_week = *acc;
                *acc += desc.len();
                Some(PeriodData {
                    title: collomatique_ui_text::rendering::render_period(
                        &self.periods,
                        &self.weeks_state,
                        id,
                    )
                    .expect("the period comes from the document being displayed"),
                    week_titles: self
                        .weeks_state
                        .weeks_for_period(id)
                        .into_iter()
                        .flatten()
                        .map(|(week_id, _week)| {
                            collomatique_ui_text::rendering::render_week(
                                &self.periods,
                                &self.weeks_state,
                                *week_id,
                            )
                            .expect("the week comes from the document being displayed")
                        })
                        .collect(),
                    first_week_num: current_first_week,
                    period_desc: desc.iter().map(|x| x.interrogations).collect(),
                    weeks_in_pattern: (current_first_week..(current_first_week + desc.len()))
                        .map(|index| {
                            *self
                                .weeks
                                .get(index)
                                .expect("Week pattern should be large enough at this point")
                        })
                        .collect(),
                })
            })
            .collect::<Vec<_>>();

        crate::tools::factories::update_vec_deque(
            &mut self.period_entries,
            new_data.into_iter(),
            PeriodInput::UpdateData,
        );
    }
}

#[derive(Debug, Clone)]
struct PeriodData {
    /// The period as [collomatique_ui_text::rendering::render_period] names it.
    title: String,
    /// One week title per week of the period, in order.
    week_titles: Vec<String>,
    first_week_num: usize,
    period_desc: Vec<bool>,
    weeks_in_pattern: Vec<bool>,
}

#[derive(Debug)]
struct PeriodEntry {
    data: PeriodData,
    should_redraw: bool,
    week_entries: FactoryVecDeque<WeekEntry>,
}

#[derive(Debug, Clone)]
enum PeriodInput {
    UpdateData(PeriodData),
    UpdateStatusInPattern(usize, bool),
}

#[derive(Debug, Clone)]
enum PeriodOutput {
    UpdateStatusInPattern(usize, bool),
}

impl PeriodEntry {
    fn generate_period_title(&self) -> String {
        format!("Période {}", self.data.title)
    }
}

#[relm4::factory]
impl FactoryComponent for PeriodEntry {
    type Init = PeriodData;
    type Input = PeriodInput;
    type Output = PeriodOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_hexpand: true,
            #[local_ref]
            week_entries_widget -> adw::PreferencesGroup {
                #[watch]
                set_title: &self.generate_period_title(),
                set_hexpand: true,
            },
        },
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, sender: FactorySender<Self>) -> Self {
        let week_entries = FactoryVecDeque::builder()
            .launch(adw::PreferencesGroup::default())
            .forward(sender.input_sender(), |msg| match msg {
                WeekOutput::UpdateStatusInPattern(index, new_status) => {
                    PeriodInput::UpdateStatusInPattern(index, new_status)
                }
            });

        let mut model = Self {
            data,
            should_redraw: false,
            week_entries,
        };

        model.update_factory();

        model
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        _sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let week_entries_widget = self.week_entries.widget();
        let widgets = view_output!();

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        self.should_redraw = false;
        match msg {
            PeriodInput::UpdateData(new_data) => {
                self.data = new_data;
                self.should_redraw = true;

                self.update_factory();
            }
            PeriodInput::UpdateStatusInPattern(index, new_status) => {
                if self.data.weeks_in_pattern[index] == new_status {
                    return;
                }
                self.data.weeks_in_pattern[index] = new_status;
                let global_index = self.data.first_week_num + index;
                sender
                    .output(PeriodOutput::UpdateStatusInPattern(
                        global_index,
                        new_status,
                    ))
                    .unwrap();
            }
        }
    }
}

impl PeriodEntry {
    fn update_factory(&mut self) {
        assert_eq!(
            self.data.weeks_in_pattern.len(),
            self.data.period_desc.len()
        );
        crate::tools::factories::update_vec_deque(
            &mut self.week_entries,
            self.data
                .weeks_in_pattern
                .iter()
                .enumerate()
                .map(|(index, status_in_pattern)| WeekData {
                    title: self.data.week_titles[index].clone(),
                    status_in_period: self.data.period_desc[index],
                    status_in_pattern: *status_in_pattern,
                }),
            WeekInput::UpdateData,
        );
    }
}

#[derive(Debug, Clone)]
struct WeekData {
    /// The week as [collomatique_ui_text::rendering::render_week] names it.
    title: String,
    status_in_period: bool,
    status_in_pattern: bool,
}

#[derive(Debug)]
struct WeekEntry {
    data: WeekData,
    index: DynamicIndex,
    should_redraw: bool,
}

#[derive(Debug, Clone)]
enum WeekInput {
    UpdateData(WeekData),
    UpdateStatusInPattern(bool),
}

#[derive(Debug, Clone)]
enum WeekOutput {
    UpdateStatusInPattern(usize, bool),
}

impl WeekEntry {
    fn generate_week_title(&self) -> String {
        format!("Semaine {}", self.data.title)
    }
}

#[relm4::factory]
impl FactoryComponent for WeekEntry {
    type Init = WeekData;
    type Input = WeekInput;
    type Output = WeekOutput;
    type CommandOutput = ();
    type ParentWidget = adw::PreferencesGroup;

    view! {
        #[root]
        root_widget = adw::SwitchRow {
            set_hexpand: true,
            set_use_markup: false,
            #[watch]
            set_title: &self.generate_week_title(),
            #[track(self.should_redraw)]
            set_active: self.data.status_in_pattern,
            connect_active_notify[sender] => move |widget| {
                let status = widget.is_active();
                sender.input(
                    WeekInput::UpdateStatusInPattern(status)
                );
            },
        },
    }

    fn init_model(data: Self::Init, index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self {
            data,
            index: index.clone(),
            should_redraw: false,
        }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let widgets = view_output!();

        if !self.data.status_in_period {
            root.add_css_class("dimmed");
        }

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        self.should_redraw = false;
        match msg {
            WeekInput::UpdateData(new_data) => {
                self.data = new_data;
                self.should_redraw = true;
            }
            WeekInput::UpdateStatusInPattern(new_status) => {
                if self.data.status_in_pattern == new_status {
                    return;
                }
                self.data.status_in_pattern = new_status;
                sender
                    .output(WeekOutput::UpdateStatusInPattern(
                        self.index.current_index(),
                        new_status,
                    ))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.data.status_in_period {
            widgets.root_widget.remove_css_class("dimmed");
        } else {
            widgets.root_widget.add_css_class("dimmed");
        }
    }
}
