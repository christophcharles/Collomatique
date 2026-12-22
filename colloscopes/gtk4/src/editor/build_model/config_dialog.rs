mod advanced_dialog;
mod group_list_group;
mod period_group;

use std::collections::BTreeSet;

use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, Cast, GtkWindowExt, OrientableExt, WidgetExt,
};
use relm4::factory::FactoryVecDeque;
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, RelmWidgetExt,
    SimpleComponent,
};
use relm4::{adw, gtk};

use collomatique_constraints_colloscopes::ids::GroupNum;
use collomatique_constraints_colloscopes::{
    GroupListRecompute, GroupListSolveData, GroupListViolation, PeriodSolveData, SolveConfig,
    check_group_list,
};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;

use crate::editor::build_model::{ConfigExtension, ExtensionOutput};

/// Summarizes the programmatic violations of a group list into:
/// - `recommended_recompute`: `true` iff at least one Level 1/2/3 violation is present,
/// - `diagnostic`: an optional plain-French explanation displayed under the recompute switch.
fn summarize_group_list_violations(violations: &[GroupListViolation]) -> (bool, Option<String>) {
    let mut unassigned_students: usize = 0;
    let mut overfull_groups: BTreeSet<GroupNum> = BTreeSet::new();
    let mut underfull_groups: BTreeSet<GroupNum> = BTreeSet::new();
    let mut ascending_order_gaps: usize = 0;
    let mut not_concerned_students: usize = 0;

    for violation in violations {
        match violation {
            GroupListViolation::StudentHasGroup { .. } => {
                unassigned_students += 1;
            }
            GroupListViolation::StudentsPerGroupMax { group, .. }
            | GroupListViolation::StudentsPerGroupForSubjectMax { group, .. } => {
                overfull_groups.insert(*group);
            }
            GroupListViolation::StudentsPerGroupMin { group, .. }
            | GroupListViolation::StudentsPerGroupForSubjectMin { group, .. } => {
                underfull_groups.insert(*group);
            }
            GroupListViolation::GroupFilledByAscendingOrder { .. } => {
                ascending_order_gaps += 1;
            }
            GroupListViolation::StudentNotConcerned { .. } => {
                not_concerned_students += 1;
            }
        }
    }

    let recommended_recompute = violations.iter().any(|v| v.recommends_recompute());

    if recommended_recompute {
        let mut parts = Vec::new();
        if unassigned_students == 1 {
            parts.push("1 élève sans groupe".to_string());
        } else if unassigned_students > 1 {
            parts.push(format!("{unassigned_students} élèves sans groupe"));
        }
        let overfull = overfull_groups.len();
        if overfull == 1 {
            parts.push("1 groupe en sureffectif".to_string());
        } else if overfull > 1 {
            parts.push(format!("{overfull} groupes en sureffectif"));
        }
        let underfull = underfull_groups.len();
        if underfull == 1 {
            parts.push("1 groupe en sous-effectif".to_string());
        } else if underfull > 1 {
            parts.push(format!("{underfull} groupes en sous-effectif"));
        }
        (true, Some(parts.join(", ")))
    } else {
        let mut notes = Vec::new();
        if not_concerned_students == 1 {
            notes.push("1 élève placé non inscrit dans les matières associées".to_string());
        } else if not_concerned_students > 1 {
            notes.push(format!(
                "{not_concerned_students} élèves placés non inscrits dans les matières associées"
            ));
        }
        if ascending_order_gaps == 1 {
            notes.push("1 trou dans la numérotation des groupes".to_string());
        } else if ascending_order_gaps > 1 {
            notes.push(format!(
                "{ascending_order_gaps} trous dans la numérotation des groupes"
            ));
        }
        if notes.is_empty() {
            (false, None)
        } else {
            (false, Some(format!("Remarque : {}", notes.join(", "))))
        }
    }
}

/// Registers the lightweight CSS classes used by the model-configuration dialog
/// once per display, built from Libadwaita's semantic theme colors.
fn ensure_config_dialog_css() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| {
        if let Some(display) = gtk::gdk::Display::default() {
            let provider = gtk::CssProvider::new();
            #[allow(deprecated)]
            provider.load_from_data(
                ".group-list-warning-banner {\n\
                    background-color: alpha(@warning_bg_color, 0.24);\n\
                    border: 1px solid alpha(@warning_bg_color, 0.60);\n\
                    border-radius: 12px;\n\
                    padding: 12px 14px;\n\
                }\n\
                .group-list-diagnostic-row {\n\
                    background-color: alpha(@warning_bg_color, 0.16);\n\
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

const GROUP_LISTS_WARNING_TITLE: &str = "Attention : recalcul des listes de groupes";
const GROUP_LISTS_WARNING_BODY: &str = "L'algorithme peut recalculer les listes de groupes en même temps que le colloscope (les listes incomplètes ou invalides sont cochées par défaut), mais cela consomme énormément de temps de calcul. Il est fortement conseillé de remplir les listes de groupes avant de lancer la résolution.";

/// Returns `true` when the fixed yellow warning banner should be shown above the group lists:
/// whenever at least one list is checked for recomputation or has Level 1/2/3 violations.
fn show_group_lists_banner(data: &[group_list_group::Data]) -> bool {
    data.iter().any(|d| d.recompute || d.recommended_recompute)
}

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
    /// One titled [`adw::PreferencesGroup`] per group list, shown in the right panel.
    group_lists_list: FactoryVecDeque<group_list_group::GroupListGroup>,
    /// Per-period switch state backing `periods_list`, indexed by period position.
    periods_data: Vec<period_group::Data>,
    /// Per-group-list switch state backing `group_lists_list`, sorted by `(name, id)`.
    group_lists_data: Vec<group_list_group::Data>,
    /// Whether the yellow warning banner above the group lists is currently visible.
    show_group_lists_warning: bool,
    /// Softening of the cross-fixed-period constraints: `Some(weight)` objectifies them, `None`
    /// keeps them hard. Configured through the "Paramètres avancés" dialog.
    objectify_cross_fixed_period: Option<f64>,
    /// L1 anchor penalty weight, configured through the "Paramètres avancés" dialog.
    l1_anchor_weight: f64,
}

/// `V` is the extension's value type ([`ConfigExtension::Value`]).
#[derive(Debug)]
pub enum DialogInput<V> {
    Show(SolveConfig, V, Parameters, Colloscope),
    Cancel,
    Accept,
    OpenAdvancedParams,
    /// The extension announced a new value.
    ExtensionValueChanged(V),
    UpdateAdvancedParams(Option<f64>, f64),
    /// Reset every period to "recompute from scratch" and every group list to its
    /// recommended state; the advanced model parameters are left alone.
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

    fn has_group_lists(&self) -> bool {
        !self.params.group_lists.group_list_map.is_empty()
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

    /// Rebuild the per-period and per-group-list switch state from `config` and the current
    /// `colloscope`. Periods reconcile against `config` via [`SolveConfig::sanitize`], while each
    /// group list is checked programmatically so lists with Level 1/2/3 violations start checked
    /// and healthy lists start fixed.
    fn set_data_from_config(&mut self, config: SolveConfig, colloscope: &Colloscope) {
        let sanitized_config = config.sanitize(&self.params);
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

        let mut ordered_lists: Vec<_> = self.params.group_lists.group_list_map.iter().collect();
        ordered_lists.sort_by(|(id_a, gl_a), (id_b, gl_b)| {
            (&gl_a.params().name, *id_a).cmp(&(&gl_b.params().name, *id_b))
        });

        self.group_lists_data = ordered_lists
            .into_iter()
            .map(|(id, gl)| {
                let violations = check_group_list(&self.params, colloscope, id);
                let (recommended_recompute, diagnostic) =
                    summarize_group_list_violations(&violations);
                group_list_group::Data {
                    group_list_id: id,
                    title: gl.params().name.clone(),
                    recommended_recompute,
                    diagnostic,
                    recompute: recommended_recompute,
                    previous_values_as_objective: false,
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
                .group_lists_data
                .iter()
                .map(|data| {
                    (
                        data.group_list_id,
                        GroupListSolveData {
                            recompute: data.recompute.then_some(GroupListRecompute {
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

    /// Push the current `group_lists_data` into the right-hand factory list and refresh the
    /// warning banner above it.
    fn refresh_group_lists_list(&mut self) {
        self.show_group_lists_warning = show_group_lists_banner(&self.group_lists_data);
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
                        set_tooltip: "Réinitialiser la configuration : rétablir les réglages par défaut des périodes et des listes de groupes",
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
                                set_label: "Listes de groupes",
                                #[watch]
                                set_visible: model.has_group_lists(),
                            },
                            gtk::Box {
                                add_css_class: "group-list-warning-banner",
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 12,
                                set_margin_top: 4,
                                set_margin_bottom: 8,
                                set_margin_start: 16,
                                set_margin_end: 16,
                                #[watch]
                                set_visible: model.has_group_lists() && model.show_group_lists_warning,
                                gtk::Image {
                                    set_icon_name: Some("dialog-warning-symbolic"),
                                    set_pixel_size: 28,
                                    set_valign: gtk::Align::Start,
                                    set_margin_top: 2,
                                    add_css_class: "warning",
                                },
                                gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_hexpand: true,
                                    set_spacing: 4,
                                    gtk::Label {
                                        add_css_class: "heading",
                                        add_css_class: "warning",
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_wrap: true,
                                        set_use_markup: false,
                                        set_label: GROUP_LISTS_WARNING_TITLE,
                                    },
                                    gtk::Label {
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_wrap: true,
                                        set_use_markup: false,
                                        set_label: GROUP_LISTS_WARNING_BODY,
                                    },
                                },
                            },
                            #[name(group_lists_scrolled)]
                            gtk::ScrolledWindow {
                                set_hexpand: true,
                                set_vexpand: true,
                                set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),
                                #[watch]
                                set_visible: model.has_group_lists(),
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
                                set_label: "Aucune liste de groupes",
                                #[watch]
                                set_visible: !model.has_group_lists(),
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
        ensure_config_dialog_css();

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
            show_group_lists_warning: false,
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
            DialogInput::Show(config, extension_value, params, colloscope) => {
                self.hidden = false;
                self.move_front = true;
                self.reset_scroll = true;
                self.params = params;
                self.extension_value = Some(extension_value.clone());
                self.extension.emit(E::set_value_msg(extension_value));
                self.set_data_from_config(config, &colloscope);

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
                for data in &mut self.group_lists_data {
                    data.recompute = data.recommended_recompute;
                    data.previous_values_as_objective = false;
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

#[cfg(test)]
mod tests {
    use collomatique_state::Id;
    use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
    use collomatique_state_colloscopes::ids::{GroupListId, PeriodId, StudentId, SubjectId};

    use super::*;

    fn gl(n: u64) -> GroupListId {
        unsafe { GroupListId::new(n) }
    }
    fn st(n: u64) -> StudentId {
        unsafe { StudentId::new(n) }
    }
    fn period(n: u64) -> PeriodId {
        unsafe { PeriodId::new(n) }
    }
    fn subject(n: u64) -> SubjectId {
        unsafe { SubjectId::new(n) }
    }
    fn params_with_groups(group_list: GroupListId, count: usize) -> Parameters {
        let mut params = Parameters::default();
        params.group_lists.group_list_map.insert(
            group_list,
            GroupList::from_params(GroupListParameters {
                name: "Test".into(),
                group_names: vec![None; count],
                ..Default::default()
            }),
        );
        params
    }

    #[test]
    fn summarize_no_violations() {
        assert_eq!(summarize_group_list_violations(&[]), (false, None));
    }

    #[test]
    fn summarize_level1_level2_level3_recommends_recompute() {
        let gl_id = gl(1);
        let params = params_with_groups(gl_id, 3);
        let g0 = GroupNum::new(&params, gl_id, 0).unwrap();
        let g1 = GroupNum::new(&params, gl_id, 1).unwrap();
        let g2 = GroupNum::new(&params, gl_id, 2).unwrap();

        let violations = vec![
            GroupListViolation::StudentHasGroup {
                student: st(1),
                group_list: gl_id,
            },
            GroupListViolation::StudentHasGroup {
                student: st(2),
                group_list: gl_id,
            },
            GroupListViolation::StudentsPerGroupMax {
                group_list: gl_id,
                group: g0,
                max_students: 3,
            },
            // Same group violating subject max is deduplicated in the count.
            GroupListViolation::StudentsPerGroupForSubjectMax {
                group_list: gl_id,
                group: g0,
                subject: subject(1),
                period: period(1),
                max_students: 2,
            },
            GroupListViolation::StudentsPerGroupMin {
                group_list: gl_id,
                group: g1,
                min_students: 2,
            },
            GroupListViolation::StudentsPerGroupForSubjectMin {
                group_list: gl_id,
                group: g2,
                subject: subject(1),
                period: period(1),
                min_students: 2,
            },
            // Level 4 alongside Level 1/2/3 does not suppress recompute recommendation.
            GroupListViolation::StudentNotConcerned {
                student: st(3),
                group_list: gl_id,
            },
        ];

        assert_eq!(
            summarize_group_list_violations(&violations),
            (
                true,
                Some(
                    "2 élèves sans groupe, 1 groupe en sureffectif, 2 groupes en sous-effectif"
                        .to_string()
                )
            )
        );
    }

    #[test]
    fn summarize_level4_only_does_not_recommend_recompute() {
        let gl_id = gl(1);
        let params = params_with_groups(gl_id, 3);
        let g0 = GroupNum::new(&params, gl_id, 0).unwrap();
        let g2 = GroupNum::new(&params, gl_id, 2).unwrap();

        let only_not_concerned = vec![GroupListViolation::StudentNotConcerned {
            student: st(1),
            group_list: gl_id,
        }];
        assert_eq!(
            summarize_group_list_violations(&only_not_concerned),
            (
                false,
                Some(
                    "Remarque : 1 élève placé non inscrit dans les matières associées".to_string()
                )
            )
        );

        let only_order_gap = vec![
            GroupListViolation::GroupFilledByAscendingOrder {
                group_list: gl_id,
                group: g0,
            },
            GroupListViolation::GroupFilledByAscendingOrder {
                group_list: gl_id,
                group: g2,
            },
        ];
        assert_eq!(
            summarize_group_list_violations(&only_order_gap),
            (
                false,
                Some("Remarque : 2 trous dans la numérotation des groupes".to_string())
            )
        );

        let both_level4 = vec![
            GroupListViolation::StudentNotConcerned {
                student: st(1),
                group_list: gl_id,
            },
            GroupListViolation::StudentNotConcerned {
                student: st(2),
                group_list: gl_id,
            },
            GroupListViolation::GroupFilledByAscendingOrder {
                group_list: gl_id,
                group: g0,
            },
        ];
        assert_eq!(
            summarize_group_list_violations(&both_level4),
            (
                false,
                Some(
                    "Remarque : 2 élèves placés non inscrits dans les matières associées, 1 trou dans la numérotation des groupes"
                        .to_string()
                )
            )
        );
    }

    fn gl_data(id: u64, recommended_recompute: bool, recompute: bool) -> group_list_group::Data {
        group_list_group::Data {
            group_list_id: gl(id),
            title: format!("Liste {id}"),
            recommended_recompute,
            diagnostic: None,
            recompute,
            previous_values_as_objective: false,
        }
    }

    #[test]
    fn banner_hidden_when_all_valid_and_fixed() {
        assert!(!show_group_lists_banner(&[]));
        assert!(!show_group_lists_banner(&[
            gl_data(1, false, false),
            gl_data(2, false, false),
        ]));
    }

    #[test]
    fn banner_shown_when_any_list_incomplete_or_recomputed() {
        assert!(show_group_lists_banner(&[
            gl_data(1, true, true),
            gl_data(2, false, false),
        ]));
        assert!(show_group_lists_banner(&[gl_data(1, false, true)]));
        assert!(show_group_lists_banner(&[gl_data(1, true, false)]));
    }
}
