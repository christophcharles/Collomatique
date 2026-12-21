mod colloscope_config_dialog;
mod global_config_dialog;
mod per_group_list_config_dialog;
mod per_student_groups_config_dialog;

use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use collomatique_state_colloscopes::{display_config, export_config};

use crate::tools;

pub struct ExportPanel {
    display_config: display_config::DisplayConfig,
    export_config: export_config::ExportConfig,
    file_name: Option<PathBuf>,
    annotations: BTreeSet<String>,
    subjects: collomatique_state_colloscopes::subjects::Subjects,
    teachers: collomatique_state_colloscopes::teachers::Teachers,
    slots: collomatique_state_colloscopes::slots::Slots,
    export_orientations: collomatique_state_colloscopes::export_orientations::ExportOrientations,
    colloscope_config_dialog: Controller<colloscope_config_dialog::Dialog>,
    global_config_dialog: Controller<global_config_dialog::Dialog>,
    all_groups_config_dialog: Controller<per_student_groups_config_dialog::Dialog>,
    prefilled_config_dialog: Controller<per_student_groups_config_dialog::Dialog>,
    automatic_config_dialog: Controller<per_student_groups_config_dialog::Dialog>,
    per_group_list_config_dialog: Controller<per_group_list_config_dialog::Dialog>,
}

#[derive(Debug)]
pub enum ExportPanelInput {
    Update(
        display_config::DisplayConfig,
        export_config::ExportConfig,
        Option<PathBuf>,
        BTreeSet<String>,
        collomatique_state_colloscopes::subjects::Subjects,
        collomatique_state_colloscopes::teachers::Teachers,
        collomatique_state_colloscopes::slots::Slots,
        collomatique_state_colloscopes::export_orientations::ExportOrientations,
    ),
    ExportClicked,

    UpdateColloscopeEnabled(bool),
    UpdateAllGroupsEnabled(bool),
    UpdatePrefilledEnabled(bool),
    UpdateAutomaticEnabled(bool),
    UpdatePerGroupListEnabled(bool),

    RestoreDefaultGeneralConfigClicked,
    RestoreDefaultColloscopeConfigClicked,
    RestoreDefaultAllGroupsConfigClicked,
    RestoreDefaultPrefilledConfigClicked,
    RestoreDefaultAutomaticConfigClicked,
    RestoreDefaultPerGroupListConfigClicked,

    EditGlobalConfigClicked,
    GlobalConfigAccepted(export_config::GlobalConfig),

    EditColloscopeConfigClicked,
    ColloscopeConfigAccepted(
        export_config::ColloscopeConfig,
        BTreeMap<
            collomatique_state_colloscopes::SlotId,
            collomatique_state_colloscopes::export_orientations::TextOrientation,
        >,
    ),
    EditAllGroupsConfigClicked,
    AllGroupsConfigAccepted(export_config::PerStudentGroupsConfig),
    EditPrefilledConfigClicked,
    PrefilledConfigAccepted(export_config::PerStudentGroupsConfig),
    EditAutomaticConfigClicked,
    AutomaticConfigAccepted(export_config::PerStudentGroupsConfig),
    EditPerGroupListConfigClicked,
    PerGroupListConfigAccepted(export_config::PerGroupListConfig),
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum ExportPanelOutput {
    UpdateExportConfig(collomatique_ops::ExportConfigUpdateOp),
    ExportColloscopeAs(PathBuf, collomatique_xlsx::Config),
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

#[derive(Debug)]
pub enum ExportPanelCommandOutput {
    FileChosen(PathBuf),
    FileNotChosen,
}

#[relm4::component(pub)]
impl Component for ExportPanel {
    type Input = ExportPanelInput;
    type Output = ExportPanelOutput;
    type Init = ();
    type CommandOutput = ExportPanelCommandOutput;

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
                    set_spacing: 28,

                    // Main page header + primary export action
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
                                set_label: "Export du colloscope",
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_wrap: true,
                                #[watch]
                                set_label: &model.export_summary_subtitle(),
                            },
                        },

                        gtk::Button {
                            add_css_class: "suggested-action",
                            set_valign: gtk::Align::Center,
                            set_tooltip_text: Some("Exporter le colloscope au format Excel (.xlsx)"),
                            adw::ButtonContent {
                                set_icon_name: "document-send-symbolic",
                                set_label: "Exporter (.xlsx)",
                            },
                            connect_clicked => ExportPanelInput::ExportClicked,
                        },
                    },

                    // Section 1: Configuration globale
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 12,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,

                            gtk::Label {
                                add_css_class: "title-4",
                                set_halign: gtk::Align::Start,
                                set_label: "Configuration globale",
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_wrap: true,
                                set_label: "Paramètres communs appliqués à toutes les feuilles exportées.",
                            },
                        },

                        gtk::ListBox {
                            set_hexpand: true,
                            add_css_class: "boxed-list",
                            set_selection_mode: gtk::SelectionMode::None,

                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Mise en forme générale",
                                set_subtitle: "Configuration s'appliquant à toutes les feuilles",

                                add_suffix = &gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 4,
                                    set_valign: gtk::Align::Center,

                                    gtk::Label {
                                        add_css_class: "accent",
                                        add_css_class: "caption-heading",
                                        set_use_markup: false,
                                        set_valign: gtk::Align::Center,
                                        set_margin_end: 6,
                                        set_label: "Personnalisé",
                                        #[watch]
                                        set_visible: model.is_global_modified(),
                                    },

                                    gtk::Button {
                                        set_icon_name: "document-edit-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        set_tooltip_text: Some("Configurer les paramètres généraux"),
                                        connect_clicked => ExportPanelInput::EditGlobalConfigClicked,
                                    },

                                    gtk::Button {
                                        set_icon_name: "edit-delete-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        #[watch]
                                        set_sensitive: model.is_global_modified(),
                                        #[watch]
                                        set_tooltip_text: Some(if model.is_global_modified() {
                                            "Restaurer les valeurs par défaut"
                                        } else {
                                            "Les paramètres généraux utilisent déjà les valeurs par défaut"
                                        }),
                                        connect_clicked => ExportPanelInput::RestoreDefaultGeneralConfigClicked,
                                    },
                                },
                            },
                        },
                    },

                    // Section 2: Feuilles à inclure
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 12,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,

                            gtk::Label {
                                add_css_class: "title-4",
                                set_halign: gtk::Align::Start,
                                set_label: "Feuilles à inclure",
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_wrap: true,
                                #[watch]
                                set_label: &model.sheets_section_subtitle(),
                            },
                        },

                        gtk::ListBox {
                            set_hexpand: true,
                            add_css_class: "boxed-list",
                            set_selection_mode: gtk::SelectionMode::None,

                            // 1. Colloscope
                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Colloscope",
                                set_subtitle: "Affectation des groupes dans les créneaux de colles",

                                #[name(colloscope_switch)]
                                add_prefix = &gtk::Switch {
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    set_tooltip_text: Some(if model.export_config.colloscope_enabled {
                                        "Exclure la section de l'export"
                                    } else {
                                        "Inclure la section dans l'export"
                                    }),
                                    #[track(model.export_config.colloscope_enabled != colloscope_switch.is_active())]
                                    set_active: model.export_config.colloscope_enabled,
                                    connect_state_set[sender] => move |_widget, state| {
                                        sender.input(ExportPanelInput::UpdateColloscopeEnabled(state));
                                        gtk::glib::Propagation::Proceed
                                    },
                                },

                                add_suffix = &gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 4,
                                    set_valign: gtk::Align::Center,

                                    gtk::Label {
                                        add_css_class: "accent",
                                        add_css_class: "caption-heading",
                                        set_use_markup: false,
                                        set_valign: gtk::Align::Center,
                                        set_margin_end: 6,
                                        set_label: "Personnalisé",
                                        #[watch]
                                        set_visible: model.export_config.colloscope_enabled && model.is_colloscope_modified(),
                                    },

                                    gtk::Button {
                                        set_icon_name: "document-edit-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        #[watch]
                                        set_sensitive: model.export_config.colloscope_enabled,
                                        #[watch]
                                        set_tooltip_text: Some(Self::sheet_edit_tooltip(model.export_config.colloscope_enabled)),
                                        connect_clicked => ExportPanelInput::EditColloscopeConfigClicked,
                                    },

                                    gtk::Button {
                                        set_icon_name: "edit-delete-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        #[watch]
                                        set_sensitive: model.export_config.colloscope_enabled && model.is_colloscope_modified(),
                                        #[watch]
                                        set_tooltip_text: Some(Self::sheet_reset_tooltip(
                                            model.export_config.colloscope_enabled,
                                            model.is_colloscope_modified(),
                                        )),
                                        connect_clicked => ExportPanelInput::RestoreDefaultColloscopeConfigClicked,
                                    },
                                },
                            },

                            // 2. Tous les groupes
                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Tous les groupes",
                                set_subtitle: "Groupes de colles (une ligne par élève)",

                                #[name(all_groups_switch)]
                                add_prefix = &gtk::Switch {
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    set_tooltip_text: Some(if model.export_config.all_groups_enabled {
                                        "Exclure la section de l'export"
                                    } else {
                                        "Inclure la section dans l'export"
                                    }),
                                    #[track(model.export_config.all_groups_enabled != all_groups_switch.is_active())]
                                    set_active: model.export_config.all_groups_enabled,
                                    connect_state_set[sender] => move |_widget, state| {
                                        sender.input(ExportPanelInput::UpdateAllGroupsEnabled(state));
                                        gtk::glib::Propagation::Proceed
                                    },
                                },

                                add_suffix = &gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 4,
                                    set_valign: gtk::Align::Center,

                                    gtk::Label {
                                        add_css_class: "accent",
                                        add_css_class: "caption-heading",
                                        set_use_markup: false,
                                        set_valign: gtk::Align::Center,
                                        set_margin_end: 6,
                                        set_label: "Personnalisé",
                                        #[watch]
                                        set_visible: model.export_config.all_groups_enabled && model.is_all_groups_modified(),
                                    },

                                    gtk::Button {
                                        set_icon_name: "document-edit-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        #[watch]
                                        set_sensitive: model.export_config.all_groups_enabled,
                                        #[watch]
                                        set_tooltip_text: Some(Self::sheet_edit_tooltip(model.export_config.all_groups_enabled)),
                                        connect_clicked => ExportPanelInput::EditAllGroupsConfigClicked,
                                    },

                                    gtk::Button {
                                        set_icon_name: "edit-delete-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        #[watch]
                                        set_sensitive: model.export_config.all_groups_enabled && model.is_all_groups_modified(),
                                        #[watch]
                                        set_tooltip_text: Some(Self::sheet_reset_tooltip(
                                            model.export_config.all_groups_enabled,
                                            model.is_all_groups_modified(),
                                        )),
                                        connect_clicked => ExportPanelInput::RestoreDefaultAllGroupsConfigClicked,
                                    },
                                },
                            },

                            // 3. Groupes préremplis
                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Groupes préremplis",
                                set_subtitle: "Groupes de colles préremplis uniquement (une ligne par élève)",

                                #[name(prefilled_switch)]
                                add_prefix = &gtk::Switch {
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    set_tooltip_text: Some(if model.export_config.prefilled_groups_enabled {
                                        "Exclure la section de l'export"
                                    } else {
                                        "Inclure la section dans l'export"
                                    }),
                                    #[track(model.export_config.prefilled_groups_enabled != prefilled_switch.is_active())]
                                    set_active: model.export_config.prefilled_groups_enabled,
                                    connect_state_set[sender] => move |_widget, state| {
                                        sender.input(ExportPanelInput::UpdatePrefilledEnabled(state));
                                        gtk::glib::Propagation::Proceed
                                    },
                                },

                                add_suffix = &gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 4,
                                    set_valign: gtk::Align::Center,

                                    gtk::Label {
                                        add_css_class: "accent",
                                        add_css_class: "caption-heading",
                                        set_use_markup: false,
                                        set_valign: gtk::Align::Center,
                                        set_margin_end: 6,
                                        set_label: "Personnalisé",
                                        #[watch]
                                        set_visible: model.export_config.prefilled_groups_enabled && model.is_prefilled_modified(),
                                    },

                                    gtk::Button {
                                        set_icon_name: "document-edit-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        #[watch]
                                        set_sensitive: model.export_config.prefilled_groups_enabled,
                                        #[watch]
                                        set_tooltip_text: Some(Self::sheet_edit_tooltip(model.export_config.prefilled_groups_enabled)),
                                        connect_clicked => ExportPanelInput::EditPrefilledConfigClicked,
                                    },

                                    gtk::Button {
                                        set_icon_name: "edit-delete-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        #[watch]
                                        set_sensitive: model.export_config.prefilled_groups_enabled && model.is_prefilled_modified(),
                                        #[watch]
                                        set_tooltip_text: Some(Self::sheet_reset_tooltip(
                                            model.export_config.prefilled_groups_enabled,
                                            model.is_prefilled_modified(),
                                        )),
                                        connect_clicked => ExportPanelInput::RestoreDefaultPrefilledConfigClicked,
                                    },
                                },
                            },

                            // 4. Groupes automatiques
                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Groupes automatiques",
                                set_subtitle: "Groupes de colles automatiques uniquement (une ligne par élève)",

                                #[name(automatic_switch)]
                                add_prefix = &gtk::Switch {
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    set_tooltip_text: Some(if model.export_config.automatic_groups_enabled {
                                        "Exclure la section de l'export"
                                    } else {
                                        "Inclure la section dans l'export"
                                    }),
                                    #[track(model.export_config.automatic_groups_enabled != automatic_switch.is_active())]
                                    set_active: model.export_config.automatic_groups_enabled,
                                    connect_state_set[sender] => move |_widget, state| {
                                        sender.input(ExportPanelInput::UpdateAutomaticEnabled(state));
                                        gtk::glib::Propagation::Proceed
                                    },
                                },

                                add_suffix = &gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 4,
                                    set_valign: gtk::Align::Center,

                                    gtk::Label {
                                        add_css_class: "accent",
                                        add_css_class: "caption-heading",
                                        set_use_markup: false,
                                        set_valign: gtk::Align::Center,
                                        set_margin_end: 6,
                                        set_label: "Personnalisé",
                                        #[watch]
                                        set_visible: model.export_config.automatic_groups_enabled && model.is_automatic_modified(),
                                    },

                                    gtk::Button {
                                        set_icon_name: "document-edit-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        #[watch]
                                        set_sensitive: model.export_config.automatic_groups_enabled,
                                        #[watch]
                                        set_tooltip_text: Some(Self::sheet_edit_tooltip(model.export_config.automatic_groups_enabled)),
                                        connect_clicked => ExportPanelInput::EditAutomaticConfigClicked,
                                    },

                                    gtk::Button {
                                        set_icon_name: "edit-delete-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        #[watch]
                                        set_sensitive: model.export_config.automatic_groups_enabled && model.is_automatic_modified(),
                                        #[watch]
                                        set_tooltip_text: Some(Self::sheet_reset_tooltip(
                                            model.export_config.automatic_groups_enabled,
                                            model.is_automatic_modified(),
                                        )),
                                        connect_clicked => ExportPanelInput::RestoreDefaultAutomaticConfigClicked,
                                    },
                                },
                            },

                            // 5. Par liste de groupes
                            adw::ActionRow {
                                set_use_markup: false,
                                set_activatable: false,
                                set_title: "Par liste de groupes",
                                set_subtitle: "Une feuille par liste de groupes",

                                #[name(per_group_list_switch)]
                                add_prefix = &gtk::Switch {
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    set_tooltip_text: Some(if model.export_config.per_group_list_enabled {
                                        "Exclure la section de l'export"
                                    } else {
                                        "Inclure la section dans l'export"
                                    }),
                                    #[track(model.export_config.per_group_list_enabled != per_group_list_switch.is_active())]
                                    set_active: model.export_config.per_group_list_enabled,
                                    connect_state_set[sender] => move |_widget, state| {
                                        sender.input(ExportPanelInput::UpdatePerGroupListEnabled(state));
                                        gtk::glib::Propagation::Proceed
                                    },
                                },

                                add_suffix = &gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 4,
                                    set_valign: gtk::Align::Center,

                                    gtk::Label {
                                        add_css_class: "accent",
                                        add_css_class: "caption-heading",
                                        set_use_markup: false,
                                        set_valign: gtk::Align::Center,
                                        set_margin_end: 6,
                                        set_label: "Personnalisé",
                                        #[watch]
                                        set_visible: model.export_config.per_group_list_enabled && model.is_per_group_list_modified(),
                                    },

                                    gtk::Button {
                                        set_icon_name: "document-edit-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        #[watch]
                                        set_sensitive: model.export_config.per_group_list_enabled,
                                        #[watch]
                                        set_tooltip_text: Some(Self::sheet_edit_tooltip(model.export_config.per_group_list_enabled)),
                                        connect_clicked => ExportPanelInput::EditPerGroupListConfigClicked,
                                    },

                                    gtk::Button {
                                        set_icon_name: "edit-delete-symbolic",
                                        add_css_class: "flat",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        #[watch]
                                        set_sensitive: model.export_config.per_group_list_enabled && model.is_per_group_list_modified(),
                                        #[watch]
                                        set_tooltip_text: Some(Self::sheet_reset_tooltip(
                                            model.export_config.per_group_list_enabled,
                                            model.is_per_group_list_modified(),
                                        )),
                                        connect_clicked => ExportPanelInput::RestoreDefaultPerGroupListConfigClicked,
                                    },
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
        let colloscope_config_dialog = colloscope_config_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                colloscope_config_dialog::DialogOutput::Accepted(config, forced) => {
                    ExportPanelInput::ColloscopeConfigAccepted(config, forced)
                }
                colloscope_config_dialog::DialogOutput::PresentParent => {
                    ExportPanelInput::PresentParent
                }
            });

        let all_groups_config_dialog = per_student_groups_config_dialog::Dialog::builder()
            .transient_for(&root)
            .launch("Tous les groupes".to_string())
            .forward(sender.input_sender(), |msg| match msg {
                per_student_groups_config_dialog::DialogOutput::Accepted(config) => {
                    ExportPanelInput::AllGroupsConfigAccepted(config)
                }
                per_student_groups_config_dialog::DialogOutput::PresentParent => {
                    ExportPanelInput::PresentParent
                }
            });

        let prefilled_config_dialog = per_student_groups_config_dialog::Dialog::builder()
            .transient_for(&root)
            .launch("Groupes préremplis".to_string())
            .forward(sender.input_sender(), |msg| match msg {
                per_student_groups_config_dialog::DialogOutput::Accepted(config) => {
                    ExportPanelInput::PrefilledConfigAccepted(config)
                }
                per_student_groups_config_dialog::DialogOutput::PresentParent => {
                    ExportPanelInput::PresentParent
                }
            });

        let automatic_config_dialog = per_student_groups_config_dialog::Dialog::builder()
            .transient_for(&root)
            .launch("Groupes automatiques".to_string())
            .forward(sender.input_sender(), |msg| match msg {
                per_student_groups_config_dialog::DialogOutput::Accepted(config) => {
                    ExportPanelInput::AutomaticConfigAccepted(config)
                }
                per_student_groups_config_dialog::DialogOutput::PresentParent => {
                    ExportPanelInput::PresentParent
                }
            });

        let per_group_list_config_dialog = per_group_list_config_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                per_group_list_config_dialog::DialogOutput::Accepted(config) => {
                    ExportPanelInput::PerGroupListConfigAccepted(config)
                }
                per_group_list_config_dialog::DialogOutput::PresentParent => {
                    ExportPanelInput::PresentParent
                }
            });

        let global_config_dialog = global_config_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                global_config_dialog::DialogOutput::Accepted(config) => {
                    ExportPanelInput::GlobalConfigAccepted(config)
                }
                global_config_dialog::DialogOutput::PresentParent => {
                    ExportPanelInput::PresentParent
                }
            });

        let model = ExportPanel {
            display_config: display_config::DisplayConfig::default(),
            export_config: export_config::ExportConfig::default(),
            file_name: None,
            annotations: BTreeSet::new(),
            subjects: Default::default(),
            teachers: Default::default(),
            slots: Default::default(),
            export_orientations: Default::default(),
            colloscope_config_dialog,
            global_config_dialog,
            all_groups_config_dialog,
            prefilled_config_dialog,
            automatic_config_dialog,
            per_group_list_config_dialog,
        };
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        match message {
            ExportPanelInput::Update(
                display_config,
                config,
                file_name,
                annotations,
                subjects,
                teachers,
                slots,
                export_orientations,
            ) => {
                self.display_config = display_config;
                self.export_config = config;
                self.file_name = file_name;
                self.annotations = annotations;
                self.subjects = subjects;
                self.teachers = teachers;
                self.slots = slots;
                self.export_orientations = export_orientations;
            }
            ExportPanelInput::ExportClicked => {
                let default = match &self.file_name {
                    Some(path) => {
                        let mut xlsx_path = path.clone();
                        xlsx_path.set_extension("xlsx");
                        tools::open_save::DefaultSaveFile::ExistingFile(xlsx_path)
                    }
                    None => tools::open_save::DefaultSaveFile::SuggestedName(format!(
                        "{}.xlsx",
                        super::DEFAULT_FILE_STEM
                    )),
                };
                let parent = tools::open_save::ParentWindowHandle::from_widget(root);
                sender.oneshot_command(async move {
                    match tools::open_save::save_xlsx_dialog(parent, default).await {
                        Some(path) => ExportPanelCommandOutput::FileChosen(path),
                        None => ExportPanelCommandOutput::FileNotChosen,
                    }
                });
            }
            ExportPanelInput::UpdateColloscopeEnabled(enabled) => {
                if self.export_config.colloscope_enabled == enabled {
                    return;
                }
                sender
                    .output(ExportPanelOutput::UpdateExportConfig(
                        collomatique_ops::ExportConfigUpdateOp::UpdateColloscopeEnabled(enabled),
                    ))
                    .unwrap();
            }
            ExportPanelInput::UpdateAllGroupsEnabled(enabled) => {
                if self.export_config.all_groups_enabled == enabled {
                    return;
                }
                sender
                    .output(ExportPanelOutput::UpdateExportConfig(
                        collomatique_ops::ExportConfigUpdateOp::UpdateAllGroupsEnabled(enabled),
                    ))
                    .unwrap();
            }
            ExportPanelInput::UpdatePrefilledEnabled(enabled) => {
                if self.export_config.prefilled_groups_enabled == enabled {
                    return;
                }
                sender
                    .output(ExportPanelOutput::UpdateExportConfig(
                        collomatique_ops::ExportConfigUpdateOp::UpdatePrefilledGroupsEnabled(
                            enabled,
                        ),
                    ))
                    .unwrap();
            }
            ExportPanelInput::UpdateAutomaticEnabled(enabled) => {
                if self.export_config.automatic_groups_enabled == enabled {
                    return;
                }
                sender
                    .output(ExportPanelOutput::UpdateExportConfig(
                        collomatique_ops::ExportConfigUpdateOp::UpdateAutomaticGroupsEnabled(
                            enabled,
                        ),
                    ))
                    .unwrap();
            }
            ExportPanelInput::UpdatePerGroupListEnabled(enabled) => {
                if self.export_config.per_group_list_enabled == enabled {
                    return;
                }
                sender
                    .output(ExportPanelOutput::UpdateExportConfig(
                        collomatique_ops::ExportConfigUpdateOp::UpdatePerGroupListEnabled(enabled),
                    ))
                    .unwrap();
            }
            ExportPanelInput::RestoreDefaultGeneralConfigClicked => {
                sender
                    .output(ExportPanelOutput::UpdateExportConfig(
                        collomatique_ops::ExportConfigUpdateOp::UpdateGlobalConfig(
                            collomatique_state_colloscopes::export_config::GlobalConfig::default(),
                        ),
                    ))
                    .unwrap();
            }
            ExportPanelInput::RestoreDefaultColloscopeConfigClicked => {
                sender.output(ExportPanelOutput::UpdateExportConfig(
                    collomatique_ops::ExportConfigUpdateOp::UpdateColloscopeConfig(collomatique_state_colloscopes::export_config::ColloscopeConfig::default(), BTreeMap::new())
                )).unwrap();
            }
            ExportPanelInput::RestoreDefaultAllGroupsConfigClicked => {
                sender.output(ExportPanelOutput::UpdateExportConfig(
                    collomatique_ops::ExportConfigUpdateOp::UpdateAllGroupsConfig(collomatique_state_colloscopes::export_config::PerStudentGroupsConfig::default_all_groups())
                )).unwrap();
            }
            ExportPanelInput::RestoreDefaultPrefilledConfigClicked => {
                sender.output(ExportPanelOutput::UpdateExportConfig(
                    collomatique_ops::ExportConfigUpdateOp::UpdatePrefilledGroupsConfig(collomatique_state_colloscopes::export_config::PerStudentGroupsConfig::default_prefilled_groups())
                )).unwrap();
            }
            ExportPanelInput::RestoreDefaultAutomaticConfigClicked => {
                sender.output(ExportPanelOutput::UpdateExportConfig(
                    collomatique_ops::ExportConfigUpdateOp::UpdateAutomaticGroupsConfig(collomatique_state_colloscopes::export_config::PerStudentGroupsConfig::default_automatic_groups())
                )).unwrap();
            }
            ExportPanelInput::RestoreDefaultPerGroupListConfigClicked => {
                sender.output(ExportPanelOutput::UpdateExportConfig(
                    collomatique_ops::ExportConfigUpdateOp::UpdatePerGroupListConfig(collomatique_state_colloscopes::export_config::PerGroupListConfig::default())
                )).unwrap();
            }
            ExportPanelInput::EditGlobalConfigClicked => {
                self.global_config_dialog
                    .sender()
                    .send(global_config_dialog::DialogInput::Show(
                        self.export_config.global.clone(),
                    ))
                    .unwrap();
            }
            ExportPanelInput::GlobalConfigAccepted(config) => {
                if self.export_config.global == config {
                    return;
                }
                sender
                    .output(ExportPanelOutput::UpdateExportConfig(
                        collomatique_ops::ExportConfigUpdateOp::UpdateGlobalConfig(config),
                    ))
                    .unwrap();
            }
            ExportPanelInput::EditColloscopeConfigClicked => {
                self.colloscope_config_dialog
                    .sender()
                    .send(colloscope_config_dialog::DialogInput::Show(
                        self.export_config.colloscope_config.clone(),
                        self.annotations.clone(),
                        self.subjects.clone(),
                        self.teachers.clone(),
                        self.slots.clone(),
                        self.export_orientations.clone(),
                    ))
                    .unwrap();
            }
            ExportPanelInput::ColloscopeConfigAccepted(config, forced) => {
                let current: BTreeMap<_, _> = self
                    .export_orientations
                    .slots
                    .iter()
                    .map(|(id, o)| (id, *o))
                    .collect();
                if self.export_config.colloscope_config == config && current == forced {
                    return;
                }
                sender
                    .output(ExportPanelOutput::UpdateExportConfig(
                        collomatique_ops::ExportConfigUpdateOp::UpdateColloscopeConfig(
                            config, forced,
                        ),
                    ))
                    .unwrap();
            }
            ExportPanelInput::EditAllGroupsConfigClicked => {
                self.all_groups_config_dialog
                    .sender()
                    .send(per_student_groups_config_dialog::DialogInput::Show(
                        self.export_config.all_groups_config.clone(),
                    ))
                    .unwrap();
            }
            ExportPanelInput::AllGroupsConfigAccepted(config) => {
                if self.export_config.all_groups_config == config {
                    return;
                }
                sender
                    .output(ExportPanelOutput::UpdateExportConfig(
                        collomatique_ops::ExportConfigUpdateOp::UpdateAllGroupsConfig(config),
                    ))
                    .unwrap();
            }
            ExportPanelInput::EditPrefilledConfigClicked => {
                self.prefilled_config_dialog
                    .sender()
                    .send(per_student_groups_config_dialog::DialogInput::Show(
                        self.export_config.prefilled_groups_config.clone(),
                    ))
                    .unwrap();
            }
            ExportPanelInput::PrefilledConfigAccepted(config) => {
                if self.export_config.prefilled_groups_config == config {
                    return;
                }
                sender
                    .output(ExportPanelOutput::UpdateExportConfig(
                        collomatique_ops::ExportConfigUpdateOp::UpdatePrefilledGroupsConfig(config),
                    ))
                    .unwrap();
            }
            ExportPanelInput::EditAutomaticConfigClicked => {
                self.automatic_config_dialog
                    .sender()
                    .send(per_student_groups_config_dialog::DialogInput::Show(
                        self.export_config.automatic_groups_config.clone(),
                    ))
                    .unwrap();
            }
            ExportPanelInput::AutomaticConfigAccepted(config) => {
                if self.export_config.automatic_groups_config == config {
                    return;
                }
                sender
                    .output(ExportPanelOutput::UpdateExportConfig(
                        collomatique_ops::ExportConfigUpdateOp::UpdateAutomaticGroupsConfig(config),
                    ))
                    .unwrap();
            }
            ExportPanelInput::EditPerGroupListConfigClicked => {
                self.per_group_list_config_dialog
                    .sender()
                    .send(per_group_list_config_dialog::DialogInput::Show(
                        self.export_config.per_group_list_config.clone(),
                    ))
                    .unwrap();
            }
            ExportPanelInput::PerGroupListConfigAccepted(config) => {
                if self.export_config.per_group_list_config == config {
                    return;
                }
                sender
                    .output(ExportPanelOutput::UpdateExportConfig(
                        collomatique_ops::ExportConfigUpdateOp::UpdatePerGroupListConfig(config),
                    ))
                    .unwrap();
            }
            ExportPanelInput::PresentParent => {
                sender.output(ExportPanelOutput::PresentParent).unwrap();
            }
        }
    }

    fn update_cmd(
        &mut self,
        message: Self::CommandOutput,
        sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        match message {
            ExportPanelCommandOutput::FileNotChosen => {}
            ExportPanelCommandOutput::FileChosen(path) => {
                let xlsx_config =
                    collomatique_xlsx::Config::from((&self.display_config, &self.export_config));
                sender
                    .output(ExportPanelOutput::ExportColloscopeAs(path, xlsx_config))
                    .unwrap();
            }
        }
    }
}

impl ExportPanel {
    fn enabled_sheet_count(&self) -> usize {
        [
            self.export_config.colloscope_enabled,
            self.export_config.all_groups_enabled,
            self.export_config.prefilled_groups_enabled,
            self.export_config.automatic_groups_enabled,
            self.export_config.per_group_list_enabled,
        ]
        .into_iter()
        .filter(|enabled| *enabled)
        .count()
    }

    fn export_summary_subtitle(&self) -> String {
        match self.enabled_sheet_count() {
            0 => String::from("Aucune feuille sélectionnée."),
            1 => String::from("1 feuille incluse dans l'export Excel (.xlsx)."),
            n => format!("{n} feuilles incluses dans l'export Excel (.xlsx)."),
        }
    }

    fn is_global_modified(&self) -> bool {
        self.export_config.global != export_config::GlobalConfig::default()
    }

    fn is_colloscope_modified(&self) -> bool {
        self.export_config.colloscope_config != export_config::ColloscopeConfig::default()
            || !self.export_orientations.slots.is_empty()
    }

    fn is_all_groups_modified(&self) -> bool {
        self.export_config.all_groups_config
            != export_config::PerStudentGroupsConfig::default_all_groups()
    }

    fn is_prefilled_modified(&self) -> bool {
        self.export_config.prefilled_groups_config
            != export_config::PerStudentGroupsConfig::default_prefilled_groups()
    }

    fn is_automatic_modified(&self) -> bool {
        self.export_config.automatic_groups_config
            != export_config::PerStudentGroupsConfig::default_automatic_groups()
    }

    fn is_per_group_list_modified(&self) -> bool {
        self.export_config.per_group_list_config != export_config::PerGroupListConfig::default()
    }

    fn sheets_section_subtitle(&self) -> String {
        let custom_count = [
            self.export_config.colloscope_enabled && self.is_colloscope_modified(),
            self.export_config.all_groups_enabled && self.is_all_groups_modified(),
            self.export_config.prefilled_groups_enabled && self.is_prefilled_modified(),
            self.export_config.automatic_groups_enabled && self.is_automatic_modified(),
            self.export_config.per_group_list_enabled && self.is_per_group_list_modified(),
        ]
        .into_iter()
        .filter(|modified| *modified)
        .count();

        match custom_count {
            0 => {
                String::from("Activez les feuilles à générer et personnalisez leur mise en forme.")
            }
            1 => String::from(
                "Activez les feuilles à générer et personnalisez leur mise en forme (1 feuille personnalisée).",
            ),
            n => format!(
                "Activez les feuilles à générer et personnalisez leur mise en forme ({n} feuilles personnalisées)."
            ),
        }
    }

    fn sheet_edit_tooltip(enabled: bool) -> &'static str {
        if enabled {
            "Configurer la feuille"
        } else {
            "Activez cette feuille pour la configurer"
        }
    }

    fn sheet_reset_tooltip(enabled: bool, modified: bool) -> &'static str {
        if !enabled {
            "Activez cette feuille pour restaurer ses valeurs par défaut"
        } else if modified {
            "Restaurer les valeurs par défaut"
        } else {
            "Cette feuille utilise déjà les valeurs par défaut"
        }
    }
}
