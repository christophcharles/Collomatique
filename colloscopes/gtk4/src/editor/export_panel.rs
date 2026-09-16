mod colloscope_config_dialog;
mod global_config_dialog;
mod per_group_list_config_dialog;
mod per_student_groups_config_dialog;

use gtk::prelude::{BoxExt, ButtonExt, WidgetExt};
use relm4::gtk::prelude::OrientableExt;
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, RelmWidgetExt,
};
use relm4::{adw, gtk};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use collomatique_state_colloscopes::export_config;

use crate::tools;

pub struct ExportPanel {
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
            gtk::Box {
                set_margin_top: 30,
                set_orientation: gtk::Orientation::Vertical,
                set_hexpand: true,
                set_spacing: 15,
                // Section: Configuration globale
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_margin_all: 5,
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 5,
                        gtk::Label {
                            set_label: "Configuration globale",
                            set_attributes: Some(&gtk::pango::AttrList::from_string("weight bold, scale 1.2").unwrap()),
                            set_margin_all: 5,
                        },
                        gtk::Label {
                            set_label: "<i>Configuration s'appliquant à toutes les feuilles</i>",
                            set_use_markup: true,
                            set_attributes: Some(&gtk::pango::AttrList::from_string("scale 0.85").unwrap()),
                            set_valign: gtk::Align::Center,
                        },
                        gtk::Box {
                            set_hexpand: true,
                        },
                        gtk::Label {
                            add_css_class: "dimmed",
                            set_label: "<i>(modifié)</i>",
                            set_margin_end: 10,
                            set_use_markup: true,
                            set_attributes: Some(&gtk::pango::AttrList::from_string("scale 0.85").unwrap()),
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_visible: model.export_config.global != collomatique_state_colloscopes::export_config::GlobalConfig::default(),
                        },
                        gtk::Button {
                            set_icon_name: "document-edit-symbolic",
                            add_css_class: "flat",
                            set_tooltip_text: Some("Configurer les paramètres généraux"),
                            connect_clicked => ExportPanelInput::EditGlobalConfigClicked,
                        },
                        gtk::Button {
                            set_icon_name: "edit-delete-symbolic",
                            add_css_class: "flat",
                            set_tooltip_text: Some("Restaurer les valeurs par défaut"),
                            #[watch]
                            set_sensitive: model.export_config.global != collomatique_state_colloscopes::export_config::GlobalConfig::default(),
                            connect_clicked => ExportPanelInput::RestoreDefaultGeneralConfigClicked,
                        },
                    },
                },
                gtk::Box {
                    set_hexpand: true,
                    set_spacing: 5,
                    set_orientation: gtk::Orientation::Horizontal,
                    gtk::Label {
                        set_label: "<b><i><big>Feuilles à inclure</big></i></b>",
                        set_use_markup: true,
                        set_margin_all: 5,
                        set_hexpand: true,
                    },
                },
                // Section: Colloscope
                #[name(colloscope_box)]
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_margin_all: 5,
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 5,
                        #[name(colloscope_switch)]
                        gtk::Switch {
                            set_margin_start: 10,
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_tooltip: if model.export_config.colloscope_enabled {
                                "Exclure la section de l'export"
                            } else {
                                "Inclure la section dans l'export"
                            },
                            #[track(model.export_config.colloscope_enabled != colloscope_switch.is_active())]
                            set_active: model.export_config.colloscope_enabled,
                            connect_state_set[sender] => move |_widget,state| {
                                sender.input(ExportPanelInput::UpdateColloscopeEnabled(state));
                                gtk::glib::Propagation::Proceed
                            },
                        },
                        gtk::Label {
                            set_halign: gtk::Align::Start,
                            set_label: "Colloscope",
                            set_attributes: Some(&gtk::pango::AttrList::from_string("weight bold, scale 1.2").unwrap()),
                            set_margin_all: 5,
                        },
                        gtk::Label {
                            set_label: "<i>affectation des groupes dans les créneaux de colles</i>",
                            set_use_markup: true,
                            set_attributes: Some(&gtk::pango::AttrList::from_string("scale 0.85").unwrap()),
                            set_valign: gtk::Align::Center,
                        },
                        gtk::Box {
                            set_hexpand: true,
                        },
                        gtk::Label {
                            add_css_class: "dimmed",
                            set_label: "<i>(modifié)</i>",
                            set_margin_end: 10,
                            set_use_markup: true,
                            set_attributes: Some(&gtk::pango::AttrList::from_string("scale 0.85").unwrap()),
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_visible: model.export_config.colloscope_enabled && (model.export_config.colloscope_config != collomatique_state_colloscopes::export_config::ColloscopeConfig::default() || !model.export_orientations.slots.is_empty()),
                        },
                        gtk::Button {
                            set_icon_name: "document-edit-symbolic",
                            add_css_class: "flat",
                            set_tooltip_text: Some("Configurer la feuille"),
                            #[watch]
                            set_sensitive: model.export_config.colloscope_enabled,
                            connect_clicked => ExportPanelInput::EditColloscopeConfigClicked,
                        },
                        gtk::Button {
                            set_icon_name: "edit-delete-symbolic",
                            add_css_class: "flat",
                            set_tooltip_text: Some("Restaurer les valeurs par défaut"),
                            #[watch]
                            set_sensitive: model.export_config.colloscope_enabled && (model.export_config.colloscope_config != collomatique_state_colloscopes::export_config::ColloscopeConfig::default() || !model.export_orientations.slots.is_empty()),
                            connect_clicked => ExportPanelInput::RestoreDefaultColloscopeConfigClicked,
                        },
                    },
                },
                // Section: Tous les groupes
                #[name(all_groups_box)]
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_margin_all: 5,
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 5,
                        #[name(all_groups_switch)]
                        gtk::Switch {
                            set_margin_start: 10,
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_tooltip: if model.export_config.all_groups_enabled {
                                "Exclure la section de l'export"
                            } else {
                                "Inclure la section dans l'export"
                            },
                            #[track(model.export_config.all_groups_enabled != all_groups_switch.is_active())]
                            set_active: model.export_config.all_groups_enabled,
                            connect_state_set[sender] => move |_widget,state| {
                                sender.input(ExportPanelInput::UpdateAllGroupsEnabled(state));
                                gtk::glib::Propagation::Proceed
                            },
                        },
                        gtk::Label {
                            set_halign: gtk::Align::Start,
                            set_label: "Tous les groupes",
                            set_attributes: Some(&gtk::pango::AttrList::from_string("weight bold, scale 1.2").unwrap()),
                            set_margin_all: 5,
                        },
                        gtk::Label {
                            set_label: "<i>groupes de colles (une ligne par élève)</i>",
                            set_use_markup: true,
                            set_attributes: Some(&gtk::pango::AttrList::from_string("scale 0.85").unwrap()),
                            set_valign: gtk::Align::Center,
                        },
                        gtk::Box {
                            set_hexpand: true,
                        },
                        gtk::Label {
                            add_css_class: "dimmed",
                            set_label: "<i>(modifié)</i>",
                            set_margin_end: 10,
                            set_use_markup: true,
                            set_attributes: Some(&gtk::pango::AttrList::from_string("scale 0.85").unwrap()),
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_visible: model.export_config.all_groups_enabled && model.export_config.all_groups_config != collomatique_state_colloscopes::export_config::PerStudentGroupsConfig::default_all_groups(),
                        },
                        gtk::Button {
                            set_icon_name: "document-edit-symbolic",
                            add_css_class: "flat",
                            set_tooltip_text: Some("Configurer la feuille"),
                            #[watch]
                            set_sensitive: model.export_config.all_groups_enabled,
                            connect_clicked => ExportPanelInput::EditAllGroupsConfigClicked,
                        },
                        gtk::Button {
                            set_icon_name: "edit-delete-symbolic",
                            add_css_class: "flat",
                            set_tooltip_text: Some("Restaurer les valeurs par défaut"),
                            #[watch]
                            set_sensitive: model.export_config.all_groups_enabled && model.export_config.all_groups_config != collomatique_state_colloscopes::export_config::PerStudentGroupsConfig::default_all_groups(),
                            connect_clicked => ExportPanelInput::RestoreDefaultAllGroupsConfigClicked,
                        },
                    },
                },
                // Section: Groupes préremplis
                #[name(prefilled_box)]
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_margin_all: 5,
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 5,
                        #[name(prefilled_switch)]
                        gtk::Switch {
                            set_margin_start: 10,
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_tooltip: if model.export_config.prefilled_groups_enabled {
                                "Exclure la section de l'export"
                            } else {
                                "Inclure la section dans l'export"
                            },
                            #[track(model.export_config.prefilled_groups_enabled != prefilled_switch.is_active())]
                            set_active: model.export_config.prefilled_groups_enabled,
                            connect_state_set[sender] => move |_widget,state| {
                                sender.input(ExportPanelInput::UpdatePrefilledEnabled(state));
                                gtk::glib::Propagation::Proceed
                            },
                        },
                        gtk::Label {
                            set_halign: gtk::Align::Start,
                            set_label: "Groupes préremplis",
                            set_attributes: Some(&gtk::pango::AttrList::from_string("weight bold, scale 1.2").unwrap()),
                            set_margin_all: 5,
                        },
                        gtk::Label {
                            set_label: "<i>groupes de colles (une ligne par élève - groupes préremplis uniquement)</i>",
                            set_use_markup: true,
                            set_attributes: Some(&gtk::pango::AttrList::from_string("scale 0.85").unwrap()),
                            set_valign: gtk::Align::Center,
                        },
                        gtk::Box {
                            set_hexpand: true,
                        },
                        gtk::Label {
                            add_css_class: "dimmed",
                            set_label: "<i>(modifié)</i>",
                            set_margin_end: 10,
                            set_use_markup: true,
                            set_attributes: Some(&gtk::pango::AttrList::from_string("scale 0.85").unwrap()),
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_visible: model.export_config.prefilled_groups_enabled && model.export_config.prefilled_groups_config != collomatique_state_colloscopes::export_config::PerStudentGroupsConfig::default_prefilled_groups(),
                        },
                        gtk::Button {
                            set_icon_name: "document-edit-symbolic",
                            add_css_class: "flat",
                            set_tooltip_text: Some("Configurer la feuille"),
                            #[watch]
                            set_sensitive: model.export_config.prefilled_groups_enabled,
                            connect_clicked => ExportPanelInput::EditPrefilledConfigClicked,
                        },
                        gtk::Button {
                            set_icon_name: "edit-delete-symbolic",
                            add_css_class: "flat",
                            set_tooltip_text: Some("Restaurer les valeurs par défaut"),
                            #[watch]
                            set_sensitive: model.export_config.prefilled_groups_enabled && model.export_config.prefilled_groups_config != collomatique_state_colloscopes::export_config::PerStudentGroupsConfig::default_prefilled_groups(),
                            connect_clicked => ExportPanelInput::RestoreDefaultPrefilledConfigClicked,
                        },
                    },
                },
                // Section: Groupes automatiques
                #[name(automatic_box)]
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_margin_all: 5,
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 5,
                        #[name(automatic_switch)]
                        gtk::Switch {
                            set_margin_start: 10,
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_tooltip: if model.export_config.automatic_groups_enabled {
                                "Exclure la section de l'export"
                            } else {
                                "Inclure la section dans l'export"
                            },
                            #[track(model.export_config.automatic_groups_enabled != automatic_switch.is_active())]
                            set_active: model.export_config.automatic_groups_enabled,
                            connect_state_set[sender] => move |_widget,state| {
                                sender.input(ExportPanelInput::UpdateAutomaticEnabled(state));
                                gtk::glib::Propagation::Proceed
                            },
                        },
                        gtk::Label {
                            set_halign: gtk::Align::Start,
                            set_label: "Groupes automatiques",
                            set_attributes: Some(&gtk::pango::AttrList::from_string("weight bold, scale 1.2").unwrap()),
                            set_margin_all: 5,
                        },
                        gtk::Label {
                            set_label: "<i>groupes de colles (une ligne par élève - groupes automatiques uniquement)</i>",
                            set_use_markup: true,
                            set_attributes: Some(&gtk::pango::AttrList::from_string("scale 0.85").unwrap()),
                            set_valign: gtk::Align::Center,
                        },
                        gtk::Box {
                            set_hexpand: true,
                        },
                        gtk::Label {
                            add_css_class: "dimmed",
                            set_label: "<i>(modifié)</i>",
                            set_margin_end: 10,
                            set_use_markup: true,
                            set_attributes: Some(&gtk::pango::AttrList::from_string("scale 0.85").unwrap()),
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_visible: model.export_config.automatic_groups_enabled && model.export_config.automatic_groups_config != collomatique_state_colloscopes::export_config::PerStudentGroupsConfig::default_automatic_groups(),
                        },
                        gtk::Button {
                            set_icon_name: "document-edit-symbolic",
                            add_css_class: "flat",
                            set_tooltip_text: Some("Configurer la feuille"),
                            #[watch]
                            set_sensitive: model.export_config.automatic_groups_enabled,
                            connect_clicked => ExportPanelInput::EditAutomaticConfigClicked,
                        },
                        gtk::Button {
                            set_icon_name: "edit-delete-symbolic",
                            add_css_class: "flat",
                            set_tooltip_text: Some("Restaurer les valeurs par défaut"),
                            #[watch]
                            set_sensitive: model.export_config.automatic_groups_enabled && model.export_config.automatic_groups_config != collomatique_state_colloscopes::export_config::PerStudentGroupsConfig::default_automatic_groups(),
                            connect_clicked => ExportPanelInput::RestoreDefaultAutomaticConfigClicked,
                        },
                    },
                },
                // Section: Par liste de groupes
                #[name(per_group_list_box)]
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_margin_all: 5,
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 5,
                        #[name(per_group_list_switch)]
                        gtk::Switch {
                            set_margin_start: 10,
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_tooltip: if model.export_config.per_group_list_enabled {
                                "Exclure la section de l'export"
                            } else {
                                "Inclure la section dans l'export"
                            },
                            #[track(model.export_config.per_group_list_enabled != per_group_list_switch.is_active())]
                            set_active: model.export_config.per_group_list_enabled,
                            connect_state_set[sender] => move |_widget,state| {
                                sender.input(ExportPanelInput::UpdatePerGroupListEnabled(state));
                                gtk::glib::Propagation::Proceed
                            },
                        },
                        gtk::Label {
                            set_halign: gtk::Align::Start,
                            set_label: "Par liste de groupes",
                            set_attributes: Some(&gtk::pango::AttrList::from_string("weight bold, scale 1.2").unwrap()),
                            set_margin_all: 5,
                        },
                        gtk::Label {
                            set_label: "<i>groupes de colles (une feuille par liste de groupes)</i>",
                            set_use_markup: true,
                            set_attributes: Some(&gtk::pango::AttrList::from_string("scale 0.85").unwrap()),
                            set_valign: gtk::Align::Center,
                        },
                        gtk::Box {
                            set_hexpand: true,
                        },
                        gtk::Label {
                            add_css_class: "dimmed",
                            set_label: "<i>(modifié)</i>",
                            set_margin_end: 10,
                            set_use_markup: true,
                            set_attributes: Some(&gtk::pango::AttrList::from_string("scale 0.85").unwrap()),
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_visible: model.export_config.per_group_list_enabled && model.export_config.per_group_list_config != collomatique_state_colloscopes::export_config::PerGroupListConfig::default(),
                        },
                        gtk::Button {
                            set_icon_name: "document-edit-symbolic",
                            add_css_class: "flat",
                            set_tooltip_text: Some("Configurer la feuille"),
                            #[watch]
                            set_sensitive: model.export_config.per_group_list_enabled,
                            connect_clicked => ExportPanelInput::EditPerGroupListConfigClicked,
                        },
                        gtk::Button {
                            set_icon_name: "edit-delete-symbolic",
                            add_css_class: "flat",
                            set_tooltip_text: Some("Restaurer les valeurs par défaut"),
                            #[watch]
                            set_sensitive: model.export_config.per_group_list_enabled && model.export_config.per_group_list_config != collomatique_state_colloscopes::export_config::PerGroupListConfig::default(),
                            connect_clicked => ExportPanelInput::RestoreDefaultPerGroupListConfigClicked,
                        },
                    },
                },
                gtk::Box {
                    set_hexpand: true,
                    set_spacing: 10,
                    set_margin_top: 15,
                    set_orientation: gtk::Orientation::Vertical,
                    gtk::Button {
                        add_css_class: "frame",
                        add_css_class: "accent",
                        set_hexpand: true,
                        set_margin_start: 10,
                        set_margin_end: 10,
                        adw::ButtonContent {
                            set_icon_name: "document-send-symbolic",
                            set_label: "Exporter le colloscope (xlsx)",
                        },
                        connect_clicked => ExportPanelInput::ExportClicked,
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
            .launch("tous les groupes".to_string())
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
            .launch("groupes préremplis".to_string())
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
            .launch("groupes automatiques".to_string())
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

        if !model.export_config.colloscope_enabled {
            widgets.colloscope_box.add_css_class("dimmed");
        }
        if !model.export_config.all_groups_enabled {
            widgets.all_groups_box.add_css_class("dimmed");
        }
        if !model.export_config.prefilled_groups_enabled {
            widgets.prefilled_box.add_css_class("dimmed");
        }
        if !model.export_config.automatic_groups_enabled {
            widgets.automatic_box.add_css_class("dimmed");
        }
        if !model.export_config.per_group_list_enabled {
            widgets.per_group_list_box.add_css_class("dimmed");
        }

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        match message {
            ExportPanelInput::Update(
                config,
                file_name,
                annotations,
                subjects,
                teachers,
                slots,
                export_orientations,
            ) => {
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
                    None => tools::open_save::DefaultSaveFile::SuggestedName(
                        format!("{}.xlsx", super::DEFAULT_FILE_STEM).into(),
                    ),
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
                let xlsx_config = collomatique_xlsx::Config::from(&self.export_config);
                sender
                    .output(ExportPanelOutput::ExportColloscopeAs(path, xlsx_config))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.export_config.colloscope_enabled {
            widgets.colloscope_box.remove_css_class("dimmed");
        } else {
            widgets.colloscope_box.add_css_class("dimmed");
        }
        if self.export_config.all_groups_enabled {
            widgets.all_groups_box.remove_css_class("dimmed");
        } else {
            widgets.all_groups_box.add_css_class("dimmed");
        }
        if self.export_config.prefilled_groups_enabled {
            widgets.prefilled_box.remove_css_class("dimmed");
        } else {
            widgets.prefilled_box.add_css_class("dimmed");
        }
        if self.export_config.automatic_groups_enabled {
            widgets.automatic_box.remove_css_class("dimmed");
        } else {
            widgets.automatic_box.add_css_class("dimmed");
        }
        if self.export_config.per_group_list_enabled {
            widgets.per_group_list_box.remove_css_class("dimmed");
        } else {
            widgets.per_group_list_box.add_css_class("dimmed");
        }
    }
}
