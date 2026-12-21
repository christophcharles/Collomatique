mod advanced_dialog;
mod group_list_group;
mod period_group;

use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, Cast, GtkWindowExt, OrientableExt, WidgetExt,
};
use relm4::factory::FactoryVecDeque;
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, RelmWidgetExt,
    SimpleComponent,
};
use relm4::{adw, gtk};

use collomatique_constraints_colloscopes::{
    GroupListRecompute, GroupListSolveData, PeriodSolveData, SolveConfig,
};
use collomatique_state_colloscopes::colloscope_params::Parameters;

use crate::editor::build_model::{ConfigExtension, ExtensionOutput};

pub struct Dialog<E: ConfigExtension> {
    hidden: bool,
    move_front: bool,
    reset_scroll: bool,
    /// The parameters the assembled [`SolveConfig`] will build its model from, set on `Show`.
    params: Parameters,
    /// The consumer-specific part of the configuration, shown at the bottom of the window.
    extension: Controller<E>,
    /// The last value announced by `extension`, handed back on validation. `None` until the
    /// first `Show`, which seeds the extension.
    extension_value: Option<E::Value>,
    /// The advanced model-parameter dialog (cross-period softening and L1 anchor weight), opened
    /// via the "Paramètres avancés" button.
    advanced_dialog: Controller<advanced_dialog::Dialog>,
    /// One titled [`adw::PreferencesGroup`] per period, shown in the left panel.
    periods_list: FactoryVecDeque<period_group::PeriodGroup>,
    /// One titled [`adw::PreferencesGroup`] per automatic group list, shown in the right panel.
    group_lists_list: FactoryVecDeque<group_list_group::GroupListGroup>,
    /// Per-period switch state backing `periods_list`, indexed by period position.
    periods_data: Vec<period_group::Data>,
    /// Per-automatic-group-list switch state backing `group_lists_list`, indexed by position.
    group_lists_data: Vec<group_list_group::Data>,
    /// Softening of the cross-fixed-period constraints: `Some(weight)` objectifies them, `None`
    /// keeps them hard. Configured through the "Paramètres avancés" dialog.
    objectify_cross_fixed_period: Option<f64>,
    /// L1 anchor penalty weight, configured through the "Paramètres avancés" dialog.
    l1_anchor_weight: f64,
}

/// `V` is the extension's value type ([`ConfigExtension::Value`]).
#[derive(Debug)]
pub enum DialogInput<V> {
    Show(SolveConfig, V, Parameters),
    Cancel,
    Accept,
    OpenAdvancedParams,
    /// The extension announced a new value.
    ExtensionValueChanged(V),
    UpdateAdvancedParams(Option<f64>, f64),
    /// Reset every period and group list to "recompute from scratch"; the advanced model
    /// parameters are left alone.
    ResetModelConfig,
    IgnoreOrRefresh,
    SetPeriodRecompute(usize, bool),
    SetPeriodUseCurrent(usize, bool),
    SetGroupListRecompute(usize, bool),
    SetGroupListObjective(usize, bool),
    /// One of this window's own dialogs just closed: bring this window back to
    /// the front.
    Present,
}

/// `V` is the extension's value type ([`ConfigExtension::Value`]).
#[derive(Debug)]
pub enum DialogOutput<V> {
    Cancelled,
    Accepted(SolveConfig, V, Parameters),
    /// This window just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

impl<E: ConfigExtension> Dialog<E> {
    fn has_periods(&self) -> bool {
        !self.params.periods.is_empty()
    }

    fn has_automatic_groups(&self) -> bool {
        self.params
            .group_lists
            .group_list_map
            .iter()
            .any(|(_, group_list)| !group_list.is_prefilled())
    }

    /// One human-readable title per period, in order.
    fn period_titles(&self) -> Vec<String> {
        self.params
            .periods
            .period_ids()
            .map(|id| {
                let period = collomatique_ui_text::rendering::render_period(
                    &self.params.periods,
                    &self.params.weeks,
                    id,
                )
                .expect("the period comes from the document being displayed");
                format!("Période {}", period)
            })
            .collect()
    }

    /// The name of each automatic (non-prefilled) group list, in map order.
    fn group_list_names(&self) -> Vec<String> {
        self.params
            .group_lists
            .group_list_map
            .values()
            .filter(|group_list| !group_list.is_prefilled())
            .map(|group_list| group_list.params().name.clone())
            .collect()
    }

    /// Rebuild the per-period and per-group-list switch state from `config`, reconciled against the
    /// current parameters. Periods and group lists absent from the incoming [`SolveConfig`] (e.g. on
    /// a fresh document) fall back to their defaults via [`SolveConfig::sanitize`].
    fn set_data_from_config(&mut self, config: SolveConfig) {
        let sanitized_config = config.sanitize(&self.params);
        // Look up each period/list by id rather than zipping against `.values()`: the titles are
        // produced in period display order, whereas the config maps iterate in
        // `PeriodId`/`GroupListId` order, which need not match. `sanitize` guarantees an entry for
        // every current period and non-prefilled group list, so the indexing is total.
        self.periods_data = self
            .params
            .periods
            .period_ids()
            .zip(self.period_titles())
            .map(|(id, title)| {
                let data = &sanitized_config.periods[&id];
                period_group::Data {
                    title,
                    recompute: data.recompute,
                    use_current_values: data.use_current_values,
                }
            })
            .collect();
        self.group_lists_data = self
            .params
            .group_lists
            .group_list_map
            .iter()
            .filter(|(_id, group_list)| !group_list.is_prefilled())
            .zip(self.group_list_names())
            .map(|((id, _), title)| {
                let data = &sanitized_config.group_lists[&id];
                group_list_group::Data {
                    title,
                    recompute: data.recompute.is_some(),
                    previous_values_as_objective: data
                        .recompute
                        .as_ref()
                        .is_some_and(|r| r.previous_values_as_objective),
                }
            })
            .collect();
        self.objectify_cross_fixed_period = sanitized_config.objectify_cross_fixed_period;
        self.l1_anchor_weight = sanitized_config.l1_anchor_weight;
    }

    fn config_from_data(&self) -> SolveConfig {
        SolveConfig {
            periods: self
                .params
                .periods
                .period_ids()
                .zip(self.periods_data.iter())
                .map(|(id, data)| {
                    (
                        id,
                        PeriodSolveData {
                            recompute: data.recompute,
                            use_current_values: data.use_current_values,
                        },
                    )
                })
                .collect(),
            group_lists: self
                .params
                .group_lists
                .group_list_map
                .iter()
                .filter(|(_id, group_list)| !group_list.is_prefilled())
                .zip(self.group_lists_data.iter())
                .map(|((id, _), data)| {
                    (
                        id.clone(),
                        GroupListSolveData {
                            recompute: data.recompute.then(|| GroupListRecompute {
                                previous_values_as_objective: data.previous_values_as_objective,
                            }),
                        },
                    )
                })
                .collect(),
            objectify_cross_fixed_period: self.objectify_cross_fixed_period,
            l1_anchor_weight: self.l1_anchor_weight,
        }
    }

    /// Push the current `periods_data` into the left-hand factory list.
    fn refresh_periods_list(&mut self) {
        crate::tools::factories::update_vec_deque(
            &mut self.periods_list,
            self.periods_data.iter().cloned(),
            period_group::PeriodGroupInput::UpdateData,
        );
    }

    /// Push the current `group_lists_data` into the right-hand factory list.
    fn refresh_group_lists_list(&mut self) {
        crate::tools::factories::update_vec_deque(
            &mut self.group_lists_list,
            self.group_lists_data.iter().cloned(),
            group_list_group::GroupListGroupInput::UpdateData,
        );
    }
}

#[relm4::component(pub)]
impl<E> SimpleComponent for Dialog<E>
where
    E: ConfigExtension + 'static,
{
    type Init = ();

    type Input = DialogInput<E::Value>;
    type Output = DialogOutput<E::Value>;

    view! {
        #[root]
        root_window = adw::Window {
            set_modal: true,
            set_resizable: true,
            #[watch]
            set_visible: !model.hidden,
            set_title: Some(E::WINDOW_TITLE),
            set_default_size: (1024, 576),
            connect_close_request[sender] => move |_| {
                sender.input(DialogInput::Cancel);
                gtk::glib::Propagation::Stop
            },
            add_controller = gtk::EventControllerKey {
                connect_key_pressed[sender] => move |_, key, _, _| {
                    if key == gtk::gdk::Key::Escape {
                        sender.input(DialogInput::Cancel);
                        gtk::glib::Propagation::Stop
                    } else {
                        gtk::glib::Propagation::Proceed
                    }
                }
            },
            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        set_title: E::WINDOW_TITLE,
                    },
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => DialogInput::Cancel,
                    },
                    pack_start = &gtk::Button {
                        set_icon_name: "view-refresh-symbolic",
                        add_css_class: "flat",
                        set_tooltip: "Tout recalculer : réinitialiser toutes les périodes et toutes les listes automatiques pour reconstruire un modèle complet",
                        connect_clicked => DialogInput::ResetModelConfig,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Valider",
                        add_css_class: "suggested-action",
                        connect_clicked => DialogInput::Accept,
                    },
                },
                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_hexpand: true,
                    set_vexpand: true,
                    set_spacing: 0,
                    set_orientation: gtk::Orientation::Vertical,
                    gtk::Paned {
                        set_hexpand: true,
                        set_vexpand: true,
                        set_orientation: gtk::Orientation::Horizontal,
                        set_position: 510,
                        #[wrap(Some)]
                        set_start_child = &gtk::Box {
                            set_hexpand: true,
                            set_vexpand: true,
                            set_orientation: gtk::Orientation::Vertical,
                            gtk::Label {
                                set_halign: gtk::Align::Start,
                                set_margin_top: 16,
                                set_margin_bottom: 8,
                                set_margin_start: 16,
                                set_margin_end: 16,
                                add_css_class: "title-4",
                                set_label: "Périodes",
                                #[watch]
                                set_visible: model.has_periods(),
                            },
                            #[name(periods_scrolled)]
                            gtk::ScrolledWindow {
                                set_hexpand: true,
                                set_vexpand: true,
                                set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),
                                #[watch]
                                set_visible: model.has_periods(),
                                #[local_ref]
                                periods_box -> gtk::Box {
                                    set_hexpand: true,
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_margin_top: 8,
                                    set_margin_bottom: 20,
                                    set_margin_start: 16,
                                    set_margin_end: 16,
                                    set_spacing: 16,
                                },
                            },
                            gtk::Label {
                                set_valign: gtk::Align::Center,
                                set_vexpand: true,
                                set_hexpand: true,
                                set_justify: gtk::Justification::Center,
                                add_css_class: "title-4",
                                add_css_class: "dimmed",
                                set_label: "Aucune période",
                                #[watch]
                                set_visible: !model.has_periods(),
                            },
                        },
                        #[wrap(Some)]
                        set_end_child = &gtk::Box {
                            set_hexpand: true,
                            set_vexpand: true,
                            set_orientation: gtk::Orientation::Vertical,
                            gtk::Label {
                                set_halign: gtk::Align::Start,
                                set_margin_top: 16,
                                set_margin_bottom: 8,
                                set_margin_start: 16,
                                set_margin_end: 16,
                                add_css_class: "title-4",
                                set_label: "Listes automatiques",
                                #[watch]
                                set_visible: model.has_automatic_groups(),
                            },
                            #[name(group_lists_scrolled)]
                            gtk::ScrolledWindow {
                                set_hexpand: true,
                                set_vexpand: true,
                                set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),
                                #[watch]
                                set_visible: model.has_automatic_groups(),
                                #[local_ref]
                                group_lists_box -> gtk::Box {
                                    set_hexpand: true,
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_margin_top: 8,
                                    set_margin_bottom: 20,
                                    set_margin_start: 16,
                                    set_margin_end: 16,
                                    set_spacing: 16,
                                },
                            },
                            gtk::Label {
                                set_valign: gtk::Align::Center,
                                set_vexpand: true,
                                set_hexpand: true,
                                set_justify: gtk::Justification::Center,
                                add_css_class: "title-4",
                                add_css_class: "dimmed",
                                set_label: "Aucune liste automatique",
                                #[watch]
                                set_visible: !model.has_automatic_groups(),
                            },
                        },
                    },
                    gtk::Separator {
                        set_orientation: gtk::Orientation::Horizontal,
                    },
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_hexpand: true,
                        set_spacing: 12,
                        set_margin_top: 10,
                        set_margin_bottom: 10,
                        set_margin_start: 16,
                        set_margin_end: 16,
                        #[local_ref]
                        extension_widget -> gtk::Widget {},
                        gtk::Separator {
                            set_orientation: gtk::Orientation::Vertical,
                        },
                        gtk::Button {
                            add_css_class: "warning",
                            set_valign: gtk::Align::Center,
                            adw::ButtonContent {
                                set_icon_name: "emblem-system-symbolic",
                                set_label: "Paramètres avancés",
                            },
                            connect_clicked => DialogInput::OpenAdvancedParams,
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
        // The extension is handed this window so that its own dialogs can be transient for it.
        let extension = E::builder()
            .launch(root.clone().upcast::<gtk::Window>())
            .forward(sender.input_sender(), |msg| match msg {
                ExtensionOutput::ValueChanged(value) => DialogInput::ExtensionValueChanged(value),
                ExtensionOutput::Present => DialogInput::Present,
            });

        let advanced_dialog = advanced_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                advanced_dialog::DialogOutput::Accepted(objectify, l1_anchor_weight) => {
                    DialogInput::UpdateAdvancedParams(objectify, l1_anchor_weight)
                }
                advanced_dialog::DialogOutput::Cancelled => DialogInput::IgnoreOrRefresh,
                advanced_dialog::DialogOutput::PresentParent => DialogInput::Present,
            });

        let periods_list = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                period_group::PeriodGroupOutput::RecomputeToggled(index, value) => {
                    DialogInput::SetPeriodRecompute(index, value)
                }
                period_group::PeriodGroupOutput::UseCurrentToggled(index, value) => {
                    DialogInput::SetPeriodUseCurrent(index, value)
                }
            });
        let group_lists_list = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                group_list_group::GroupListGroupOutput::RecomputeToggled(index, value) => {
                    DialogInput::SetGroupListRecompute(index, value)
                }
                group_list_group::GroupListGroupOutput::ObjectiveToggled(index, value) => {
                    DialogInput::SetGroupListObjective(index, value)
                }
            });

        let model = Dialog {
            hidden: true,
            move_front: false,
            reset_scroll: false,
            params: Parameters::default(),
            extension,
            extension_value: None,
            advanced_dialog,
            periods_list,
            group_lists_list,
            periods_data: Vec::new(),
            group_lists_data: Vec::new(),
            objectify_cross_fixed_period: SolveConfig::default().objectify_cross_fixed_period,
            l1_anchor_weight: SolveConfig::default().l1_anchor_weight,
        };

        let periods_box = model.periods_list.widget();
        let group_lists_box = model.group_lists_list.widget();
        let extension_widget: &gtk::Widget = model.extension.widget().as_ref();

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        self.reset_scroll = false;
        match msg {
            DialogInput::Show(config, extension_value, params) => {
                self.hidden = false;
                self.move_front = true;
                self.reset_scroll = true;
                self.params = params;
                self.extension_value = Some(extension_value.clone());
                self.extension.emit(E::set_value_msg(extension_value));
                self.set_data_from_config(config);

                self.refresh_periods_list();
                self.refresh_group_lists_list();
            }
            DialogInput::ExtensionValueChanged(value) => {
                self.extension_value = Some(value);
            }
            DialogInput::ResetModelConfig => {
                let default_period = PeriodSolveData::default();
                for data in &mut self.periods_data {
                    data.recompute = default_period.recompute;
                    data.use_current_values = default_period.use_current_values;
                }
                let default_group_list = GroupListSolveData::default();
                for data in &mut self.group_lists_data {
                    data.recompute = default_group_list.recompute.is_some();
                    data.previous_values_as_objective = default_group_list
                        .recompute
                        .as_ref()
                        .is_some_and(|r| r.previous_values_as_objective);
                }
                self.refresh_periods_list();
                self.refresh_group_lists_list();
            }
            DialogInput::IgnoreOrRefresh => {}
            DialogInput::SetPeriodRecompute(index, value) => {
                if let Some(data) = self.periods_data.get_mut(index) {
                    data.recompute = value;
                }
                self.refresh_periods_list();
            }
            DialogInput::SetPeriodUseCurrent(index, value) => {
                if let Some(data) = self.periods_data.get_mut(index) {
                    data.use_current_values = value;
                }
                self.refresh_periods_list();
            }
            DialogInput::SetGroupListRecompute(index, value) => {
                if let Some(data) = self.group_lists_data.get_mut(index) {
                    data.recompute = value;
                }
                self.refresh_group_lists_list();
            }
            DialogInput::SetGroupListObjective(index, value) => {
                if let Some(data) = self.group_lists_data.get_mut(index) {
                    data.previous_values_as_objective = value;
                }
                self.refresh_group_lists_list();
            }
            DialogInput::OpenAdvancedParams => {
                self.advanced_dialog
                    .sender()
                    .send(advanced_dialog::DialogInput::Show(
                        self.objectify_cross_fixed_period,
                        self.l1_anchor_weight,
                    ))
                    .unwrap();
            }
            DialogInput::UpdateAdvancedParams(objectify, l1_anchor_weight) => {
                self.objectify_cross_fixed_period = objectify;
                self.l1_anchor_weight = l1_anchor_weight;
            }
            DialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    sender.output(DialogOutput::Cancelled).unwrap();
                }
            }
            DialogInput::Accept => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    let extension_value = self
                        .extension_value
                        .clone()
                        .expect("the dialog is only visible after a `Show` seeded the extension");
                    sender
                        .output(DialogOutput::Accepted(
                            self.config_from_data(),
                            extension_value,
                            self.params.clone(),
                        ))
                        .unwrap();
                }
            }
            DialogInput::Present => {
                self.move_front = true;
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.reset_scroll {
            widgets.periods_scrolled.vadjustment().set_value(0.0);
            widgets.group_lists_scrolled.vadjustment().set_value(0.0);
        }
        if self.move_front {
            widgets.root_window.present();
        }
    }
}
