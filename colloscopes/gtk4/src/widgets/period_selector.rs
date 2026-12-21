use gtk::prelude::{BoxExt, ButtonExt, OrientableExt, ToggleButtonExt, WidgetExt};
use relm4::gtk;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, FactorySender,
};

/// Up to this many periods, the selector uses a horizontal linked row of
/// toggle buttons; beyond that, it falls back to a compact dropdown so section
/// headers never crowd narrow windows.
const MAX_PERIOD_TOGGLE_BUTTONS: usize = 4;

/// Ensure `selected_period` still points to an existing period, falling back to
/// the first period (or `None` when the document has no periods).
pub fn reconcile_selected_period(
    periods: &collomatique_state_colloscopes::periods::Periods,
    selected_period: &mut Option<collomatique_state_colloscopes::PeriodId>,
) {
    let still_exists = selected_period.is_some_and(|sel| periods.period_ids().any(|id| id == sel));
    if !still_exists {
        *selected_period = periods.period_ids().next();
    }
}

/// Render the title of the period immediately preceding `selected_period`, or
/// `None` if it is the first period (or unknown).
pub fn previous_period_title(
    periods: &collomatique_state_colloscopes::periods::Periods,
    weeks: &collomatique_state_colloscopes::weeks::Weeks,
    selected_period: collomatique_state_colloscopes::PeriodId,
) -> Option<String> {
    let idx = periods.period_ids().position(|id| id == selected_period)?;
    if idx == 0 {
        return None;
    }
    let prev_id = periods.period_ids().nth(idx - 1)?;
    collomatique_ui_text::rendering::render_period(periods, weeks, prev_id).ok()
}

#[derive(Debug)]
pub enum WidgetInput {
    Update {
        periods: collomatique_state_colloscopes::periods::Periods,
        weeks: collomatique_state_colloscopes::weeks::Weeks,
        selected_period: Option<collomatique_state_colloscopes::PeriodId>,
    },
    TabSelected(collomatique_state_colloscopes::PeriodId),
    DropdownChanged(Option<usize>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetOutput {
    Selected(collomatique_state_colloscopes::PeriodId),
}

pub struct Widget {
    periods: collomatique_state_colloscopes::periods::Periods,
    weeks: collomatique_state_colloscopes::weeks::Weeks,
    selected_period: Option<collomatique_state_colloscopes::PeriodId>,
    period_tabs: FactoryVecDeque<PeriodTabButton>,
    period_dropdown: Controller<crate::widgets::droplist::Widget>,
}

#[relm4::component(pub)]
impl Component for Widget {
    type Input = WidgetInput;
    type Output = WidgetOutput;
    type Init = ();
    type CommandOutput = ();

    view! {
        #[root]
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
                set_visible: !model.use_dropdown(),
            },

            gtk::Box {
                set_valign: gtk::Align::Center,
                set_tooltip_text: Some("Choisir la période à afficher"),
                #[watch]
                set_visible: model.use_dropdown(),
                append: model.period_dropdown.widget(),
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
                PeriodTabOutput::Selected(period_id) => WidgetInput::TabSelected(period_id),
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
                    WidgetInput::DropdownChanged(num)
                }
            });

        let model = Widget {
            periods: collomatique_state_colloscopes::periods::Periods::default(),
            weeks: collomatique_state_colloscopes::weeks::Weeks::default(),
            selected_period: None,
            period_tabs,
            period_dropdown,
        };

        let period_tabs_widget = model.period_tabs.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            WidgetInput::Update {
                periods,
                weeks,
                selected_period,
            } => {
                self.periods = periods;
                self.weeks = weeks;
                self.selected_period = selected_period;
                self.refresh_controls();
            }
            WidgetInput::TabSelected(period_id) => {
                if self.selected_period == Some(period_id) {
                    return;
                }
                if !self.periods.period_ids().any(|id| id == period_id) {
                    return;
                }
                self.selected_period = Some(period_id);
                self.refresh_controls();
                sender.output(WidgetOutput::Selected(period_id)).unwrap();
            }
            WidgetInput::DropdownChanged(num) => {
                if !self.use_dropdown() {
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
                sender.output(WidgetOutput::Selected(period_id)).unwrap();
            }
        }
    }
}

impl Widget {
    fn use_dropdown(&self) -> bool {
        self.periods.period_count() > MAX_PERIOD_TOGGLE_BUTTONS
    }

    fn selected_period_index(&self) -> Option<usize> {
        let selected = self.selected_period?;
        self.periods.period_ids().position(|id| id == selected)
    }

    fn refresh_controls(&mut self) {
        if self.periods.period_count() <= 1 {
            crate::tools::factories::update_vec_deque(
                &mut self.period_tabs,
                std::iter::empty(),
                PeriodTabInput::UpdateData,
            );
            return;
        }

        if self.use_dropdown() {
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
