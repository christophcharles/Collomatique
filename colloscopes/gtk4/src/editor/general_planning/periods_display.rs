use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{adw, gtk};

#[derive(Debug, Clone)]
pub struct EntryData {
    /// The period as [collomatique_ui_text::rendering::render_period] names it,
    /// rendered by the panel that holds the document.
    pub title: String,
    /// One `(week title, week state)` pair per week of the period, in order.
    pub weeks: Vec<(String, collomatique_state_colloscopes::weeks::WeekDesc)>,
    pub period_id: collomatique_state_colloscopes::PeriodId,
}

#[derive(Debug)]
pub struct Entry {
    index: DynamicIndex,
    title: String,
    period_id: collomatique_state_colloscopes::PeriodId,
    total_weeks: usize,
    active_weeks: usize,
    weeks: FactoryVecDeque<Week>,
}

#[derive(Debug, Clone)]
pub enum EntryInput {
    UpdateData(EntryData),

    EditClicked,
    DeleteClicked,
    CutClicked,
    MergeClicked,

    WeekStatusUpdated(usize, bool),
    EditAnnotationClicked(usize),
}

#[derive(Debug)]
pub enum EntryOutput {
    EditClicked(collomatique_state_colloscopes::PeriodId),
    DeleteClicked(collomatique_state_colloscopes::PeriodId),
    CutClicked(collomatique_state_colloscopes::PeriodId),
    MergeClicked(collomatique_state_colloscopes::PeriodId),
    WeekStatusUpdated(collomatique_state_colloscopes::PeriodId, usize, bool),
    EditAnnotationClicked(collomatique_state_colloscopes::PeriodId, usize),
}

impl Entry {
    fn generate_title_text(&self) -> String {
        format!("Période {}", self.title)
    }

    fn generate_summary_text(&self) -> String {
        let week_word = if self.total_weeks <= 1 {
            "semaine"
        } else {
            "semaines"
        };
        if self.total_weeks == 0 || self.active_weeks == self.total_weeks {
            format!("{} {week_word}", self.total_weeks)
        } else {
            format!(
                "{} {week_word} · {} avec colles",
                self.total_weeks, self.active_weeks
            )
        }
    }

    fn can_merge(&self) -> bool {
        self.index.current_index() != 0
    }

    fn merge_tooltip(&self) -> &'static str {
        if self.can_merge() {
            "Fusionner avec la période précédente"
        } else {
            "Première période : aucune période précédente à fusionner"
        }
    }

    fn count_weeks(
        weeks: &[(String, collomatique_state_colloscopes::weeks::WeekDesc)],
    ) -> (usize, usize) {
        let total = weeks.len();
        let active = weeks.iter().filter(|(_, w)| w.interrogations).count();
        (total, active)
    }

    fn week_data(
        weeks: Vec<(String, collomatique_state_colloscopes::weeks::WeekDesc)>,
    ) -> impl ExactSizeIterator<Item = WeekData> {
        weeks
            .into_iter()
            .enumerate()
            .map(|(week_num_in_period, (title, state))| WeekData {
                title,
                week_num_in_period,
                state,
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
                        set_label: &self.generate_title_text(),
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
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
                        set_tooltip_text: Some("Modifier la durée de la période"),
                        connect_clicked => EntryInput::EditClicked,
                    },
                    gtk::Button {
                        set_icon_name: "edit-cut-symbolic",
                        add_css_class: "flat",
                        add_css_class: "circular",
                        set_tooltip_text: Some("Découper la période"),
                        connect_clicked => EntryInput::CutClicked,
                    },
                    gtk::Button {
                        set_icon_name: "go-up-symbolic",
                        add_css_class: "flat",
                        add_css_class: "circular",
                        #[watch]
                        set_sensitive: self.can_merge(),
                        #[watch]
                        set_tooltip_text: Some(self.merge_tooltip()),
                        connect_clicked => EntryInput::MergeClicked,
                    },
                    gtk::Button {
                        set_icon_name: "user-trash-symbolic",
                        add_css_class: "flat",
                        add_css_class: "circular",
                        set_tooltip_text: Some("Supprimer la période"),
                        connect_clicked => EntryInput::DeleteClicked,
                    },
                },
            },

            #[local_ref]
            weeks_list -> gtk::ListBox {
                set_hexpand: true,
                add_css_class: "boxed-list",
                set_selection_mode: gtk::SelectionMode::None,
                #[watch]
                set_visible: !self.weeks.is_empty(),
            },

            // Empty period card (0 weeks)
            gtk::Box {
                add_css_class: "card",
                set_orientation: gtk::Orientation::Vertical,
                set_halign: gtk::Align::Fill,
                #[watch]
                set_visible: self.weeks.is_empty(),

                gtk::Label {
                    add_css_class: "dimmed",
                    set_halign: gtk::Align::Center,
                    set_margin_top: 16,
                    set_margin_bottom: 16,
                    set_margin_start: 16,
                    set_margin_end: 16,
                    set_label: "Aucune semaine dans cette période",
                },
            },
        },
    }

    fn init_model(data: Self::Init, index: &DynamicIndex, sender: FactorySender<Self>) -> Self {
        let weeks = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.input_sender(), |msg| match msg {
                WeekOutput::StatusChanged(week_num, status) => {
                    EntryInput::WeekStatusUpdated(week_num, status)
                }
                WeekOutput::EditAnnotationClicked(week_num) => {
                    EntryInput::EditAnnotationClicked(week_num)
                }
            });

        let (total_weeks, active_weeks) = Self::count_weeks(&data.weeks);

        let mut model = Self {
            index: index.clone(),
            title: data.title,
            period_id: data.period_id,
            total_weeks,
            active_weeks,
            weeks,
        };

        crate::tools::factories::update_vec_deque(
            &mut model.weeks,
            Self::week_data(data.weeks),
            WeekInput::UpdateData,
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
        let weeks_list = self.weeks.widget();
        let widgets = view_output!();

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            EntryInput::UpdateData(new_data) => {
                self.title = new_data.title;
                self.period_id = new_data.period_id;
                let (total_weeks, active_weeks) = Self::count_weeks(&new_data.weeks);
                self.total_weeks = total_weeks;
                self.active_weeks = active_weeks;
                crate::tools::factories::update_vec_deque(
                    &mut self.weeks,
                    Self::week_data(new_data.weeks),
                    WeekInput::UpdateData,
                );
            }
            EntryInput::EditClicked => {
                sender
                    .output(EntryOutput::EditClicked(self.period_id))
                    .unwrap();
            }
            EntryInput::CutClicked => {
                sender
                    .output(EntryOutput::CutClicked(self.period_id))
                    .unwrap();
            }
            EntryInput::MergeClicked => {
                sender
                    .output(EntryOutput::MergeClicked(self.period_id))
                    .unwrap();
            }
            EntryInput::DeleteClicked => {
                sender
                    .output(EntryOutput::DeleteClicked(self.period_id))
                    .unwrap();
            }
            EntryInput::WeekStatusUpdated(num, state) => {
                sender
                    .output(EntryOutput::WeekStatusUpdated(self.period_id, num, state))
                    .unwrap();
            }
            EntryInput::EditAnnotationClicked(num) => {
                sender
                    .output(EntryOutput::EditAnnotationClicked(self.period_id, num))
                    .unwrap();
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct WeekData {
    /// The week as [collomatique_ui_text::rendering::render_week] names it.
    pub title: String,
    pub week_num_in_period: usize,
    pub state: collomatique_state_colloscopes::weeks::WeekDesc,
}

#[derive(Debug)]
pub struct Week {
    data: WeekData,
}

#[derive(Debug, Clone)]
pub enum WeekInput {
    UpdateData(WeekData),

    StatusChanged(bool),
    EditAnnotationClicked,
}

#[derive(Debug)]
pub enum WeekOutput {
    StatusChanged(usize, bool),
    EditAnnotationClicked(usize),
}

impl Week {
    fn generate_title_text(&self) -> String {
        format!("Semaine {}", self.data.title)
    }

    fn generate_annotation(&self) -> String {
        self.data
            .state
            .annotation
            .as_ref()
            .map(|x| x.clone().into_inner())
            .unwrap_or_default()
    }

    fn annotation_tooltip(&self) -> Option<&str> {
        self.data.state.annotation.as_ref().map(|x| x.as_str())
    }

    fn generate_switch_tooltip(&self) -> String {
        if self.data.state.interrogations {
            "Désactiver les colles pour la semaine".into()
        } else {
            "Réactiver les colles pour la semaine".into()
        }
    }
}

#[relm4::factory(pub)]
impl FactoryComponent for Week {
    type Init = WeekData;
    type Input = WeekInput;
    type Output = WeekOutput;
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

            add_suffix = &gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 6,
                set_valign: gtk::Align::Center,

                gtk::Label {
                    add_css_class: "dimmed",
                    add_css_class: "caption",
                    set_use_markup: false,
                    set_halign: gtk::Align::End,
                    set_valign: gtk::Align::Center,
                    set_ellipsize: pango::EllipsizeMode::End,
                    set_max_width_chars: 36,
                    #[watch]
                    set_visible: self.data.state.annotation.is_some(),
                    #[watch]
                    set_label: &self.generate_annotation(),
                    #[watch]
                    set_tooltip_text: self.annotation_tooltip(),
                },

                gtk::Button {
                    set_icon_name: "document-edit-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    set_tooltip_text: Some("Modifier l'annotation"),
                    connect_clicked => WeekInput::EditAnnotationClicked,
                },

                #[name(switch)]
                gtk::Switch {
                    set_valign: gtk::Align::Center,
                    set_margin_start: 4,
                    #[watch]
                    set_tooltip_text: Some(&self.generate_switch_tooltip()),
                    #[track(self.data.state.interrogations != switch.is_active())]
                    set_active: self.data.state.interrogations,
                    connect_state_set[sender] => move |_widget, state| {
                        sender.input(WeekInput::StatusChanged(state));
                        gtk::glib::Propagation::Proceed
                    }
                },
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

        if !self.data.state.interrogations {
            widgets.root_widget.add_css_class("dimmed");
        }

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            WeekInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            WeekInput::StatusChanged(status) => {
                if self.data.state.interrogations == status {
                    // Ignore status change that brought the component
                    // inline with internal data
                    return;
                }
                // Otherwise, bring internal data to the correct state right away
                // to avoid endless loops
                self.data.state.interrogations = status;
                sender
                    .output(WeekOutput::StatusChanged(
                        self.data.week_num_in_period,
                        status,
                    ))
                    .unwrap();
            }
            WeekInput::EditAnnotationClicked => {
                sender
                    .output(WeekOutput::EditAnnotationClicked(
                        self.data.week_num_in_period,
                    ))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.data.state.interrogations {
            widgets.root_widget.remove_css_class("dimmed");
        } else {
            widgets.root_widget.add_css_class("dimmed");
        }
    }
}
