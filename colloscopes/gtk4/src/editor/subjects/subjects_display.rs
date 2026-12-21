use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{adw, gtk};

#[derive(Debug, Clone)]
pub struct PeriodData {
    /// The period as [collomatique_ui_text::rendering::render_period] names it.
    pub title: String,
    pub status: bool,
}

#[derive(Debug, Clone)]
pub struct EntryData {
    pub subject_params: collomatique_state_colloscopes::SubjectParameters,
    pub week_pattern_name: Option<String>,
    pub periods: Vec<PeriodData>,
    pub subject_id: collomatique_state_colloscopes::SubjectId,
    pub subject_count: usize,
}

#[derive(Debug)]
pub struct Entry {
    index: DynamicIndex,
    subject_params: collomatique_state_colloscopes::SubjectParameters,
    week_pattern_name: Option<String>,
    periods: FactoryVecDeque<Period>,
    subject_id: collomatique_state_colloscopes::SubjectId,
    subject_count: usize,
}

#[derive(Debug, Clone)]
pub enum EntryInput {
    UpdateData(EntryData),

    EditClicked,
    DeleteClicked,
    MoveUpClicked,
    MoveDownClicked,

    PeriodStatusUpdated(usize, bool),
}

#[derive(Debug)]
pub enum EntryOutput {
    EditClicked(collomatique_state_colloscopes::SubjectId),
    DeleteClicked(collomatique_state_colloscopes::SubjectId),
    MoveUpClicked(collomatique_state_colloscopes::SubjectId),
    MoveDownClicked(collomatique_state_colloscopes::SubjectId),
    PeriodStatusUpdated(collomatique_state_colloscopes::SubjectId, usize, bool),
}

impl Entry {
    fn range_to_text<T: Eq + ToString>(range: &std::ops::RangeInclusive<T>) -> String {
        let max = range.end();
        let min = range.start();

        if min == max {
            min.to_string()
        } else {
            format!("{} à {}", min.to_string(), max.to_string())
        }
    }

    fn generate_summary_text(&self) -> String {
        let Some(params) = &self.subject_params.interrogation_parameters else {
            return String::from("Pas de colles (cours uniquement)");
        };

        let students_range = Self::range_to_text(&params.students_per_group);
        let students_word = if *params.students_per_group.end() == std::num::NonZeroU32::MIN {
            "élève/groupe"
        } else {
            "élèves/groupe"
        };
        let students = format!("{students_range} {students_word}");

        let groups_range = Self::range_to_text(&params.groups_per_interrogation);
        let groups_word = if *params.groups_per_interrogation.end() == std::num::NonZeroU32::MIN {
            "groupe/colle"
        } else {
            "groupes/colle"
        };
        let groups = format!("{groups_range} {groups_word}");

        use collomatique_state_colloscopes::SubjectPeriodicity;
        let periodicity = match &params.periodicity {
            SubjectPeriodicity::AmountInYear {
                interrogation_count_in_year,
                minimum_week_separation,
            } => {
                let count_txt = Self::range_to_text(interrogation_count_in_year);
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

        let duration = if params.take_duration_into_account {
            format!("{} min", params.duration.get())
        } else {
            format!("{} min (non comptées)", params.duration.get())
        };

        let mut parts = vec![students, groups, periodicity, duration];
        if let Some(wp) = &self.week_pattern_name {
            parts.push(format!("Modèle : {wp}"));
        }
        parts.join(" · ")
    }

    fn period_switch_data(
        periods: Vec<PeriodData>,
    ) -> impl ExactSizeIterator<Item = PeriodSwitchData> {
        periods
            .into_iter()
            .enumerate()
            .map(|(period_num, period_data)| PeriodSwitchData {
                title: period_data.title,
                period_num,
                state: period_data.status,
            })
    }
}

#[relm4::factory(pub)]
impl FactoryComponent for Entry {
    type Init = EntryData;
    type Input = EntryInput;
    type Output = EntryOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_hexpand: true,
            set_orientation: gtk::Orientation::Vertical,
            set_spacing: 8,

            gtk::Box {
                set_hexpand: true,
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 8,
                set_valign: gtk::Align::Center,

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
                        set_ellipsize: pango::EllipsizeMode::End,
                        #[watch]
                        set_label: &self.subject_params.name,
                        #[watch]
                        set_tooltip_text: Some(&self.subject_params.name),
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_wrap: true,
                        #[watch]
                        set_label: &self.generate_summary_text(),
                    },
                },

                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 2,
                    set_valign: gtk::Align::Center,

                    gtk::Button {
                        set_icon_name: "document-edit-symbolic",
                        add_css_class: "flat",
                        add_css_class: "circular",
                        set_tooltip_text: Some("Modifier la matière"),
                        connect_clicked => EntryInput::EditClicked,
                    },
                    gtk::Button {
                        set_icon_name: "go-up-symbolic",
                        add_css_class: "flat",
                        add_css_class: "circular",
                        #[watch]
                        set_sensitive: self.index.current_index() != 0,
                        set_tooltip_text: Some("Remonter dans la liste"),
                        connect_clicked => EntryInput::MoveUpClicked,
                    },
                    gtk::Button {
                        set_icon_name: "go-down-symbolic",
                        add_css_class: "flat",
                        add_css_class: "circular",
                        #[watch]
                        set_sensitive: self.index.current_index() + 1 < self.subject_count,
                        set_tooltip_text: Some("Descendre dans la liste"),
                        connect_clicked => EntryInput::MoveDownClicked,
                    },
                    gtk::Button {
                        set_icon_name: "user-trash-symbolic",
                        add_css_class: "flat",
                        add_css_class: "circular",
                        set_tooltip_text: Some("Supprimer la matière"),
                        connect_clicked => EntryInput::DeleteClicked,
                    },
                },
            },

            #[local_ref]
            periods_list -> gtk::ListBox {
                set_hexpand: true,
                add_css_class: "boxed-list",
                set_selection_mode: gtk::SelectionMode::None,
                #[watch]
                set_visible: !self.periods.is_empty(),
            },

            // Empty periods card (no periods configured in General Planning)
            gtk::Box {
                add_css_class: "card",
                set_orientation: gtk::Orientation::Vertical,
                set_halign: gtk::Align::Fill,
                #[watch]
                set_visible: self.periods.is_empty(),

                gtk::Label {
                    add_css_class: "dimmed",
                    set_halign: gtk::Align::Center,
                    set_margin_top: 16,
                    set_margin_bottom: 16,
                    set_margin_start: 16,
                    set_margin_end: 16,
                    set_label: "Aucune période définie dans le planning général",
                },
            },
        },
    }

    fn init_model(data: Self::Init, index: &DynamicIndex, sender: FactorySender<Self>) -> Self {
        let periods = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.input_sender(), |msg| match msg {
                PeriodOutput::StatusChanged(period_num, status) => {
                    EntryInput::PeriodStatusUpdated(period_num, status)
                }
            });

        let mut model = Self {
            index: index.clone(),
            subject_params: data.subject_params,
            week_pattern_name: data.week_pattern_name,
            subject_id: data.subject_id,
            subject_count: data.subject_count,
            periods,
        };

        crate::tools::factories::update_vec_deque(
            &mut model.periods,
            Self::period_switch_data(data.periods),
            PeriodInput::UpdateData,
        );

        model
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let periods_list = self.periods.widget();
        let widgets = view_output!();

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            EntryInput::UpdateData(new_data) => {
                self.subject_params = new_data.subject_params;
                self.week_pattern_name = new_data.week_pattern_name;
                self.subject_id = new_data.subject_id;
                self.subject_count = new_data.subject_count;

                crate::tools::factories::update_vec_deque(
                    &mut self.periods,
                    Self::period_switch_data(new_data.periods),
                    PeriodInput::UpdateData,
                );
            }
            EntryInput::EditClicked => {
                sender
                    .output(EntryOutput::EditClicked(self.subject_id))
                    .unwrap();
            }
            EntryInput::DeleteClicked => {
                sender
                    .output(EntryOutput::DeleteClicked(self.subject_id))
                    .unwrap();
            }
            EntryInput::MoveUpClicked => {
                sender
                    .output(EntryOutput::MoveUpClicked(self.subject_id))
                    .unwrap();
            }
            EntryInput::MoveDownClicked => {
                sender
                    .output(EntryOutput::MoveDownClicked(self.subject_id))
                    .unwrap();
            }
            EntryInput::PeriodStatusUpdated(num, state) => {
                sender
                    .output(EntryOutput::PeriodStatusUpdated(
                        self.subject_id,
                        num,
                        state,
                    ))
                    .unwrap();
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct PeriodSwitchData {
    /// The period as [collomatique_ui_text::rendering::render_period] names it.
    pub title: String,
    pub period_num: usize,
    pub state: bool,
}

#[derive(Debug)]
pub struct Period {
    data: PeriodSwitchData,
}

#[derive(Debug, Clone)]
pub enum PeriodInput {
    UpdateData(PeriodSwitchData),

    StatusChanged(bool),
}

#[derive(Debug)]
pub enum PeriodOutput {
    StatusChanged(usize, bool),
}

impl Period {
    fn generate_title_text(&self) -> String {
        format!("Période {}", self.data.title)
    }

    fn generate_switch_tooltip(&self) -> &'static str {
        if self.data.state {
            "Désactiver la matière pour cette période"
        } else {
            "Réactiver la matière pour cette période"
        }
    }
}

#[relm4::factory(pub)]
impl FactoryComponent for Period {
    type Init = PeriodSwitchData;
    type Input = PeriodInput;
    type Output = PeriodOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::ListBox;

    view! {
        #[root]
        root_widget = adw::ActionRow {
            set_use_markup: false,
            set_activatable: false,
            set_title_lines: 1,
            #[watch]
            set_title: &self.generate_title_text(),

            #[name(switch)]
            add_suffix = &gtk::Switch {
                set_valign: gtk::Align::Center,
                #[watch]
                set_tooltip_text: Some(self.generate_switch_tooltip()),
                #[track(self.data.state != switch.is_active())]
                set_active: self.data.state,
                connect_state_set[sender] => move |_widget, state| {
                    sender.input(PeriodInput::StatusChanged(state));
                    gtk::glib::Propagation::Proceed
                }
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self { data }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let widgets = view_output!();

        if !self.data.state {
            widgets.root_widget.add_css_class("dimmed");
        }

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            PeriodInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            PeriodInput::StatusChanged(status) => {
                if self.data.state == status {
                    // Ignore status change that brought the component
                    // inline with internal data
                    return;
                }
                // Otherwise, bring internal data to the correct state right away
                // to avoid endless loops
                self.data.state = status;
                sender
                    .output(PeriodOutput::StatusChanged(self.data.period_num, status))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.data.state {
            widgets.root_widget.remove_css_class("dimmed");
        } else {
            widgets.root_widget.add_css_class("dimmed");
        }
    }
}
