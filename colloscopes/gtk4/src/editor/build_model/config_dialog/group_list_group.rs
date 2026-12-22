use adw::prelude::{ActionRowExt, PreferencesGroupExt, PreferencesRowExt};
use gtk::prelude::{BoxExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent};
use relm4::{adw, gtk};

use collomatique_state_colloscopes::GroupListId;

/// State of one group-list entry in the right-hand list of the colloscope config
/// dialog: its id, title, recommended default, optional diagnostic note, plus whether
/// it should be recomputed and whether the current list is used as an objective.
#[derive(Debug, Clone)]
pub struct Data {
    pub group_list_id: GroupListId,
    pub title: String,
    pub recommended_recompute: bool,
    pub diagnostic: Option<String>,
    pub recompute: bool,
    pub previous_values_as_objective: bool,
}

/// Plain-French sentence naming the concrete outcome of the switches. Unlike periods, a fixed
/// group list has no "take current values into account" axis, so there are only three cases.
fn summary(data: &Data) -> &'static str {
    match (data.recompute, data.previous_values_as_objective) {
        (true, true) => "Recalculée en restant proche de la liste actuelle.",
        (true, false) => "Recalculée sans référence à la liste actuelle.",
        (false, _) => "Figée ; la liste actuelle est maintenue.",
    }
}

pub struct GroupListGroup {
    data: Data,
    index: DynamicIndex,
}

impl GroupListGroup {
    fn show_warning_diagnostic_row(&self) -> bool {
        self.data.recommended_recompute && self.data.diagnostic.is_some()
    }

    fn subtle_remark(&self) -> &str {
        if !self.data.recommended_recompute {
            self.data.diagnostic.as_deref().unwrap_or("")
        } else {
            ""
        }
    }
}

#[derive(Debug)]
pub enum GroupListGroupInput {
    UpdateData(Data),
    RecomputeToggled(bool),
    ObjectiveToggled(bool),
}

#[derive(Debug)]
pub enum GroupListGroupOutput {
    RecomputeToggled(usize, bool),
    ObjectiveToggled(usize, bool),
}

#[relm4::factory(pub)]
impl FactoryComponent for GroupListGroup {
    type Init = Data;
    type Input = GroupListGroupInput;
    type Output = GroupListGroupOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Vertical,
            adw::PreferencesGroup {
                #[watch]
                set_title: &self.data.title,
                adw::PreferencesRow {
                    set_activatable: false,
                    set_focusable: false,
                    add_css_class: "group-list-diagnostic-row",
                    #[watch]
                    set_visible: self.show_warning_diagnostic_row(),
                    #[wrap(Some)]
                    set_child = &gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 10,
                        set_margin_top: 10,
                        set_margin_bottom: 10,
                        set_margin_start: 12,
                        set_margin_end: 12,
                        gtk::Image {
                            set_icon_name: Some("dialog-warning-symbolic"),
                            set_pixel_size: 20,
                            set_valign: gtk::Align::Center,
                            add_css_class: "warning",
                        },
                        gtk::Label {
                            add_css_class: "warning",
                            add_css_class: "heading",
                            set_use_markup: false,
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_wrap: true,
                            set_hexpand: true,
                            #[watch]
                            set_label: self.data.diagnostic.as_deref().unwrap_or(""),
                        },
                    },
                },
                #[name(recompute_row)]
                adw::SwitchRow {
                    set_use_markup: false,
                    set_title: "Recalculer la liste",
                    #[watch]
                    set_subtitle: self.subtle_remark(),
                    set_subtitle_lines: 0,
                    #[track(recompute_row.is_active() != self.data.recompute)]
                    #[block_signal(recompute_handler)]
                    set_active: self.data.recompute,
                    connect_active_notify[sender] => move |widget| {
                        sender.input(GroupListGroupInput::RecomputeToggled(widget.is_active()));
                    } @recompute_handler,
                },
                #[name(objective_row)]
                adw::SwitchRow {
                    set_title: "Liste actuelle comme objectif",
                    #[watch]
                    set_visible: self.data.recompute,
                    #[track(objective_row.is_active() != self.data.previous_values_as_objective)]
                    #[block_signal(objective_handler)]
                    set_active: self.data.previous_values_as_objective,
                    connect_active_notify[sender] => move |widget| {
                        sender.input(GroupListGroupInput::ObjectiveToggled(widget.is_active()));
                    } @objective_handler,
                },
            },
            gtk::Label {
                #[watch]
                set_label: summary(&self.data),
                #[watch]
                remove_css_class: "dimmed",
                #[watch]
                remove_css_class: "warning",
                #[watch]
                add_css_class: if self.data.recompute { "warning" } else { "dimmed" },
                add_css_class: "caption",
                set_wrap: true,
                set_xalign: 0.0,
                set_margin_start: 12,
                set_margin_end: 12,
                set_margin_top: 6,
            },
        }
    }

    fn init_model(data: Self::Init, index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self {
            data,
            index: index.clone(),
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

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            GroupListGroupInput::UpdateData(data) => {
                self.data = data;
            }
            GroupListGroupInput::RecomputeToggled(value) => {
                sender
                    .output(GroupListGroupOutput::RecomputeToggled(
                        self.index.current_index(),
                        value,
                    ))
                    .unwrap();
            }
            GroupListGroupInput::ObjectiveToggled(value) => {
                sender
                    .output(GroupListGroupOutput::ObjectiveToggled(
                        self.index.current_index(),
                        value,
                    ))
                    .unwrap();
            }
        }
    }
}
