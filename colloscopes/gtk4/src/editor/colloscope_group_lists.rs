use std::collections::{BTreeMap, BTreeSet};

use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, CastNone, GtkWindowExt, ObjectExt, OrientableExt,
    ToggleButtonExt, WidgetExt,
};
use relm4::FactorySender;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, SimpleComponent,
};
use relm4::{adw, gtk};

use collomatique_ops::{ColloscopeUpdateOp, GroupListsUpdateOp};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::display_config::DisplayConfig;
use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
use collomatique_state_colloscopes::{GroupListId, PeriodId, StudentId, SubjectId};

use crate::editor::canvas_zoom::{
    DEFAULT_ZOOM, ZoomControls, clamp_zoom, zoom_step_in, zoom_step_out,
};
use crate::editor::entity_dialogs::DirectEditRequest;
use crate::editor::verification::{VerificationButton, VerificationStatus, has_verifiable_content};

/// One generated list: the group list, its placements, and the `(period, subject)` pairs it must be
/// associated to — the payload `GroupListsUpdateOp::AddGeneratedGroupLists` takes.
type GeneratedList = (
    GroupList,
    BTreeMap<StudentId, u32>,
    BTreeSet<(PeriodId, SubjectId)>,
);

mod association_cell_popover;
mod association_period_popover;
mod association_subject_popover;
mod associations_canvas;
mod associations_display;
mod associations_layout;
mod associations_model;
mod duplicate_dialog;
pub mod edit_dialog;
mod generate_dialog;
mod group_list_header_popover;
mod group_members_popover;
mod naming_dialog;
mod overview_canvas;
mod overview_display;
mod overview_layout;
mod overview_model;
mod per_list_canvas;
mod per_list_display;
mod per_list_layout;
mod per_list_model;
mod student_group_popover;

pub(crate) use associations_model::format_period_subtitle;
use overview_model::GroupListEdit;
pub(crate) use overview_model::{format_group_list_compact_info, format_students_per_group};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Overview,
    Associations,
    GroupList(GroupListId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditDialogMode {
    New,
    Edit(GroupListId),
}

pub struct ColloscopeGroupLists {
    root_widget: gtk::Box,
    freeze_headers: bool,
    zoom: f64,
    zoom_controls: ZoomControls,
    verification_button: VerificationButton,
    active_tab: ActiveTab,
    params: Parameters,
    colloscope: Colloscope,
    display_config: DisplayConfig,
    overview_display: Controller<overview_display::Display>,
    associations_display: Controller<associations_display::Display>,
    per_list_display: Controller<per_list_display::Display>,
    tab_buttons: FactoryVecDeque<ListTabButton>,
    edit_dialog: Controller<edit_dialog::Dialog>,
    edit_dialog_mode: EditDialogMode,
    duplicate_dialog: Controller<duplicate_dialog::Dialog>,
    generate_dialog: Controller<generate_dialog::Dialog>,
    naming_dialog: Controller<naming_dialog::Dialog>,
    pending_new_list_prev_ids: Option<BTreeSet<GroupListId>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoomSource {
    Overview,
    Associations,
    PerList,
}

#[derive(Debug)]
pub enum ColloscopeGroupListsInput {
    Update(Parameters, Colloscope, DisplayConfig),
    ToggleFreezeHeaders(bool),
    ZoomIn,
    ZoomOut,
    ZoomReset,
    CanvasZoomChanged(ZoomSource, f64),
    SelectTab(ActiveTab),
    UpdateGroupList(GroupListEdit),
    ClearGroupList(GroupListId),
    AddGroupList,
    EditGroupList(GroupListId),
    DuplicateGroupList(GroupListId),
    DuplicateDialogAccepted(GroupListId, String),
    EditDialogAccepted(GroupList),
    DeleteGroupList(GroupListId),
    DeleteAllGroupLists,
    GenerateClicked,
    GenerationConfigAccepted(
        collomatique_greedy_groups::GenerationRequest,
        Parameters,
        Colloscope,
    ),
    GenerationConfigCancelled,
    GenerationNamingAccepted(Vec<GeneratedList>),
    GenerationNamingCancelled,
    UpdateGroupListsOp(GroupListsUpdateOp),
    UpdateOp(collomatique_ops::UpdateOp),
    DirectEdit(DirectEditRequest),
    OpenImportPanel,
    OpenSubjects,
    OpenGeneralPlanning,
    SetVerificationStatus(VerificationStatus),
    ShowBlamedConstraints,
    PresentParent,
}

#[derive(Debug)]
pub enum ColloscopeGroupListsOutput {
    UpdateOp(collomatique_ops::UpdateOp),
    DirectEdit(DirectEditRequest),
    OpenImportPanel,
    OpenSubjects,
    OpenGeneralPlanning,
    ShowBlamedConstraints,
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

impl ColloscopeGroupLists {
    fn has_group_lists(&self) -> bool {
        !self.params.group_lists.group_list_map.is_empty()
    }

    fn is_valid_group_list(&self, id: GroupListId) -> bool {
        self.params.group_lists.group_list_map.contains(&id)
    }

    fn selected_list_id(&self) -> Option<GroupListId> {
        match self.active_tab {
            ActiveTab::Overview | ActiveTab::Associations => None,
            ActiveTab::GroupList(id) => Some(id),
        }
    }

    fn rebuild_tab_buttons(&mut self) {
        let mut lists = Vec::new();

        for (id, _) in self.params.group_lists.group_list_map.iter() {
            let Some(summary) =
                overview_model::build_group_list_summary(&self.params, &self.colloscope, id)
            else {
                continue;
            };

            lists.push(ListTabData {
                group_list_id: id,
                tooltip: format!("{} · {}", summary.name, summary.status),
                name: summary.name,
                active: self.active_tab == ActiveTab::GroupList(id),
            });
        }

        lists.sort_by(|a, b| (&a.name, a.group_list_id).cmp(&(&b.name, b.group_list_id)));

        crate::tools::factories::update_vec_deque(
            &mut self.tab_buttons,
            lists.into_iter(),
            ListTabInput::UpdateData,
        );
    }

    fn push_per_list_update(&self) {
        self.per_list_display
            .sender()
            .send(per_list_display::DisplayInput::Update(
                self.params.clone(),
                self.colloscope.clone(),
                self.display_config.clone(),
                self.selected_list_id(),
            ))
            .unwrap();
    }

    fn dismiss_all_popovers(&self) {
        self.overview_display
            .sender()
            .send(overview_display::DisplayInput::DismissPopover)
            .unwrap();
        self.associations_display
            .sender()
            .send(associations_display::DisplayInput::DismissPopover)
            .unwrap();
        self.per_list_display
            .sender()
            .send(per_list_display::DisplayInput::DismissPopover)
            .unwrap();
    }

    fn apply_zoom(&mut self, zoom: f64, skip_source: Option<ZoomSource>) {
        let z = clamp_zoom(zoom);
        if (z - self.zoom).abs() < 1e-6 {
            return;
        }
        self.zoom = z;
        self.zoom_controls.set_zoom(z);
        if skip_source != Some(ZoomSource::Overview) {
            self.overview_display
                .sender()
                .send(overview_display::DisplayInput::SetZoom(z))
                .unwrap();
        }
        if skip_source != Some(ZoomSource::Associations) {
            self.associations_display
                .sender()
                .send(associations_display::DisplayInput::SetZoom(z))
                .unwrap();
        }
        if skip_source != Some(ZoomSource::PerList) {
            self.per_list_display
                .sender()
                .send(per_list_display::DisplayInput::SetZoom(z))
                .unwrap();
        }
    }
}

#[relm4::component(pub)]
impl SimpleComponent for ColloscopeGroupLists {
    type Init = ();
    type Input = ColloscopeGroupListsInput;
    type Output = ColloscopeGroupListsOutput;

    view! {
        #[root]
        gtk::Box {
            set_hexpand: true,
            set_vexpand: true,
            set_orientation: gtk::Orientation::Vertical,

            gtk::Box {
                set_hexpand: true,
                set_vexpand: true,
                set_orientation: gtk::Orientation::Vertical,
                set_margin_top: 16,
                set_margin_bottom: 12,
                set_margin_start: 18,
                set_margin_end: 18,
                set_spacing: 12,

                gtk::Box {
                    set_hexpand: true,
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 8,
                    set_valign: gtk::Align::Center,

                    gtk::Label {
                        add_css_class: "title-3",
                        set_halign: gtk::Align::Start,
                        set_valign: gtk::Align::Center,
                        set_label: "Groupes de colle",
                    },

                    #[name(add_menu_button)]
                    gtk::MenuButton {
                        set_icon_name: "list-add-symbolic",
                        add_css_class: "flat",
                        add_css_class: "circular",
                        set_valign: gtk::Align::Center,
                        set_tooltip_text: Some("Ajouter…"),
                        #[wrap(Some)]
                        set_popover = &gtk::Popover {
                            gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 2,
                                set_margin_top: 6,
                                set_margin_bottom: 6,
                                set_margin_start: 6,
                                set_margin_end: 6,

                                #[name(add_group_list_btn)]
                                gtk::Button {
                                    add_css_class: "flat",
                                    set_hexpand: true,
                                    set_tooltip_text: Some(
                                        "Ajouter une nouvelle liste de groupes",
                                    ),

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 8,

                                        gtk::Image {
                                            set_icon_name: Some("view-list-symbolic"),
                                        },

                                        gtk::Label {
                                            set_use_markup: false,
                                            set_halign: gtk::Align::Start,
                                            set_xalign: 0.0,
                                            set_label: "Nouvelle liste de groupes…",
                                        },
                                    },
                                },

                                #[name(add_student_btn)]
                                gtk::Button {
                                    add_css_class: "flat",
                                    set_hexpand: true,
                                    set_tooltip_text: Some("Ajouter un nouvel élève"),

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 8,

                                        gtk::Image {
                                            set_icon_name: Some("avatar-default-symbolic"),
                                        },

                                        gtk::Label {
                                            set_use_markup: false,
                                            set_halign: gtk::Align::Start,
                                            set_xalign: 0.0,
                                            set_label: "Nouvel élève…",
                                        },
                                    },
                                },

                                #[name(add_subject_btn)]
                                gtk::Button {
                                    add_css_class: "flat",
                                    set_hexpand: true,
                                    set_tooltip_text: Some("Ajouter une nouvelle matière"),

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 8,

                                        gtk::Image {
                                            set_icon_name: Some("accessories-dictionary-symbolic"),
                                        },

                                        gtk::Label {
                                            set_use_markup: false,
                                            set_halign: gtk::Align::Start,
                                            set_xalign: 0.0,
                                            set_label: "Nouvelle matière…",
                                        },
                                    },
                                },

                                #[name(add_period_btn)]
                                gtk::Button {
                                    add_css_class: "flat",
                                    set_hexpand: true,
                                    set_tooltip_text: Some(
                                        "Ajouter une nouvelle période à la fin du planning",
                                    ),

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 8,

                                        gtk::Image {
                                            set_icon_name: Some("x-office-calendar-symbolic"),
                                        },

                                        gtk::Label {
                                            set_use_markup: false,
                                            set_halign: gtk::Align::Start,
                                            set_xalign: 0.0,
                                            set_label: "Nouvelle période…",
                                        },
                                    },
                                },
                            },
                        },
                    },

                    gtk::ToggleButton {
                        set_active: true,
                        add_css_class: "flat",
                        add_css_class: "circular",
                        set_valign: gtk::Align::Center,
                        #[watch]
                        set_icon_name: if model.freeze_headers {
                            "changes-prevent-symbolic"
                        } else {
                            "changes-allow-symbolic"
                        },
                        #[watch]
                        set_tooltip_text: Some(if model.freeze_headers {
                            "Volets figés : cliquer pour déverrouiller les en-têtes"
                        } else {
                            "Volets libres : cliquer pour figer les en-têtes"
                        }),
                        connect_toggled[sender] => move |btn| {
                            sender.input(ColloscopeGroupListsInput::ToggleFreezeHeaders(
                                btn.is_active(),
                            ));
                        },
                    },

                    #[local_ref]
                    zoom_controls_widget -> gtk::Box {},

                    #[name(options_menu_button)]
                    gtk::MenuButton {
                        set_icon_name: "view-more-symbolic",
                        add_css_class: "flat",
                        add_css_class: "circular",
                        set_valign: gtk::Align::Center,
                        set_tooltip_text: Some("Options des listes de groupes"),
                        #[wrap(Some)]
                        set_popover = &gtk::Popover {
                            gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 2,
                                set_margin_top: 6,
                                set_margin_bottom: 6,
                                set_margin_start: 6,
                                set_margin_end: 6,
                                set_width_request: 260,

                                #[name(delete_all_lists_btn)]
                                gtk::Button {
                                    add_css_class: "flat",
                                    add_css_class: "error",
                                    set_hexpand: true,
                                    #[watch]
                                    set_sensitive: model.has_group_lists(),
                                    #[watch]
                                    set_tooltip_text: Some(if model.has_group_lists() {
                                        "Supprimer toutes les listes de groupes"
                                    } else {
                                        "Aucune liste de groupes à supprimer"
                                    }),

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 8,

                                        gtk::Image {
                                            set_icon_name: Some("user-trash-symbolic"),
                                        },

                                        gtk::Label {
                                            set_use_markup: false,
                                            set_halign: gtk::Align::Start,
                                            set_xalign: 0.0,
                                            set_label: "Supprimer toutes les listes",
                                        },
                                    },
                                },
                            },
                        },
                    },

                    gtk::Box {
                        set_hexpand: true,
                        set_orientation: gtk::Orientation::Horizontal,
                    },

                    #[local_ref]
                    verification_button -> gtk::Button {
                        #[watch]
                        set_visible: has_verifiable_content(&model.params),
                    },

                    gtk::Button {
                        add_css_class: "suggested-action",
                        set_valign: gtk::Align::Center,
                        set_tooltip_text: Some("Générer automatiquement des listes de groupes"),
                        adw::ButtonContent {
                            set_icon_name: "system-run-symbolic",
                            set_label: "Générer automatiquement",
                        },
                        connect_clicked => ColloscopeGroupListsInput::GenerateClicked,
                    },
                },

                #[local_ref]
                overview_display_box -> gtk::Box {
                    set_hexpand: true,
                    set_vexpand: true,
                    #[watch]
                    set_visible: model.active_tab == ActiveTab::Overview,
                },

                #[local_ref]
                associations_display_box -> gtk::Box {
                    set_hexpand: true,
                    set_vexpand: true,
                    #[watch]
                    set_visible: model.active_tab == ActiveTab::Associations,
                },

                #[local_ref]
                per_list_display_box -> gtk::Box {
                    set_hexpand: true,
                    set_vexpand: true,
                    #[watch]
                    set_visible: matches!(model.active_tab, ActiveTab::GroupList(_)),
                },
            },

            gtk::Separator {
                set_orientation: gtk::Orientation::Horizontal,
            },

            gtk::Box {
                add_css_class: "toolbar",
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 6,

                #[name(overview_tab_btn)]
                gtk::ToggleButton {
                    add_css_class: "flat",
                    set_label: "Vue générale",
                    set_tooltip_text: Some("Tableau de toutes les listes de groupes"),
                    #[track(overview_tab_btn.is_active() != (model.active_tab == ActiveTab::Overview))]
                    #[block_signal(overview_toggled)]
                    set_active: model.active_tab == ActiveTab::Overview,
                    connect_toggled[sender] => move |btn| {
                        if btn.is_active() {
                            sender.input(ColloscopeGroupListsInput::SelectTab(
                                ActiveTab::Overview,
                            ));
                        } else {
                            // Keep the current tab active instead of untoggling to nothing.
                            btn.set_active(true);
                        }
                    } @ overview_toggled,
                },

                #[name(associations_tab_btn)]
                gtk::ToggleButton {
                    add_css_class: "flat",
                    set_label: "Associations",
                    set_tooltip_text: Some(
                        "Associations entre matières et listes de groupes par période",
                    ),
                    #[track(associations_tab_btn.is_active() != (model.active_tab == ActiveTab::Associations))]
                    #[block_signal(associations_toggled)]
                    set_active: model.active_tab == ActiveTab::Associations,
                    connect_toggled[sender] => move |btn| {
                        if btn.is_active() {
                            sender.input(ColloscopeGroupListsInput::SelectTab(
                                ActiveTab::Associations,
                            ));
                        } else {
                            // Keep the current tab active instead of untoggling to nothing.
                            btn.set_active(true);
                        }
                    } @ associations_toggled,
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Vertical,
                    #[watch]
                    set_visible: model.has_group_lists(),
                },

                #[name(tabs_scroller)]
                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_propagate_natural_height: true,
                    set_policy: (gtk::PolicyType::Automatic, gtk::PolicyType::Never),

                    #[local_ref]
                    tab_buttons_box -> gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 4,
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
        let overview_display =
            overview_display::Display::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    overview_display::DisplayOutput::UpdateOp(op) => {
                        ColloscopeGroupListsInput::UpdateOp(op)
                    }
                    overview_display::DisplayOutput::DirectEdit(req) => {
                        ColloscopeGroupListsInput::DirectEdit(req)
                    }
                    overview_display::DisplayOutput::OpenImportPanel => {
                        ColloscopeGroupListsInput::OpenImportPanel
                    }
                    overview_display::DisplayOutput::UpdateGroupList(edit) => {
                        ColloscopeGroupListsInput::UpdateGroupList(edit)
                    }
                    overview_display::DisplayOutput::ClearGroupList(id) => {
                        ColloscopeGroupListsInput::ClearGroupList(id)
                    }
                    overview_display::DisplayOutput::EditGroupList(id) => {
                        ColloscopeGroupListsInput::EditGroupList(id)
                    }
                    overview_display::DisplayOutput::DuplicateGroupList(id) => {
                        ColloscopeGroupListsInput::DuplicateGroupList(id)
                    }
                    overview_display::DisplayOutput::DeleteGroupList(id) => {
                        ColloscopeGroupListsInput::DeleteGroupList(id)
                    }
                    overview_display::DisplayOutput::AddGroupList => {
                        ColloscopeGroupListsInput::AddGroupList
                    }
                    overview_display::DisplayOutput::OpenAssociations => {
                        ColloscopeGroupListsInput::SelectTab(ActiveTab::Associations)
                    }
                    overview_display::DisplayOutput::OpenGroupList(id) => {
                        ColloscopeGroupListsInput::SelectTab(ActiveTab::GroupList(id))
                    }
                    overview_display::DisplayOutput::ZoomChanged(z) => {
                        ColloscopeGroupListsInput::CanvasZoomChanged(ZoomSource::Overview, z)
                    }
                });

        let associations_display = associations_display::Display::builder().launch(()).forward(
            sender.input_sender(),
            |msg| match msg {
                associations_display::DisplayOutput::UpdateGroupListsOp(op) => {
                    ColloscopeGroupListsInput::UpdateGroupListsOp(op)
                }
                associations_display::DisplayOutput::UpdateOp(op) => {
                    ColloscopeGroupListsInput::UpdateOp(op)
                }
                associations_display::DisplayOutput::DirectEdit(req) => {
                    ColloscopeGroupListsInput::DirectEdit(req)
                }
                associations_display::DisplayOutput::AddGroupList => {
                    ColloscopeGroupListsInput::AddGroupList
                }
                associations_display::DisplayOutput::OpenSubjects => {
                    ColloscopeGroupListsInput::OpenSubjects
                }
                associations_display::DisplayOutput::OpenGeneralPlanning => {
                    ColloscopeGroupListsInput::OpenGeneralPlanning
                }
                associations_display::DisplayOutput::PresentParent => {
                    ColloscopeGroupListsInput::PresentParent
                }
                associations_display::DisplayOutput::ZoomChanged(z) => {
                    ColloscopeGroupListsInput::CanvasZoomChanged(ZoomSource::Associations, z)
                }
            },
        );

        let per_list_display =
            per_list_display::Display::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    per_list_display::DisplayOutput::UpdateGroupList(edit) => {
                        ColloscopeGroupListsInput::UpdateGroupList(edit)
                    }
                    per_list_display::DisplayOutput::ClearGroupList(id) => {
                        ColloscopeGroupListsInput::ClearGroupList(id)
                    }
                    per_list_display::DisplayOutput::EditGroupList(id) => {
                        ColloscopeGroupListsInput::EditGroupList(id)
                    }
                    per_list_display::DisplayOutput::DuplicateGroupList(id) => {
                        ColloscopeGroupListsInput::DuplicateGroupList(id)
                    }
                    per_list_display::DisplayOutput::DeleteGroupList(id) => {
                        ColloscopeGroupListsInput::DeleteGroupList(id)
                    }
                    per_list_display::DisplayOutput::UpdateGroupListsOp(op) => {
                        ColloscopeGroupListsInput::UpdateGroupListsOp(op)
                    }
                    per_list_display::DisplayOutput::OpenAssociations => {
                        ColloscopeGroupListsInput::SelectTab(ActiveTab::Associations)
                    }
                    per_list_display::DisplayOutput::ZoomChanged(z) => {
                        ColloscopeGroupListsInput::CanvasZoomChanged(ZoomSource::PerList, z)
                    }
                });

        let tab_buttons = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                ListTabOutput::Selected(id) => {
                    ColloscopeGroupListsInput::SelectTab(ActiveTab::GroupList(id))
                }
            });

        let edit_dialog = edit_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                edit_dialog::DialogOutput::Accepted(group_list) => {
                    ColloscopeGroupListsInput::EditDialogAccepted(group_list)
                }
                edit_dialog::DialogOutput::PresentParent => {
                    ColloscopeGroupListsInput::PresentParent
                }
            });

        let duplicate_dialog = duplicate_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                duplicate_dialog::DialogOutput::Accepted(source_id, new_name) => {
                    ColloscopeGroupListsInput::DuplicateDialogAccepted(source_id, new_name)
                }
                duplicate_dialog::DialogOutput::PresentParent => {
                    ColloscopeGroupListsInput::PresentParent
                }
            });

        let generate_dialog = generate_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                generate_dialog::DialogOutput::Accepted(request, params, colloscope) => {
                    ColloscopeGroupListsInput::GenerationConfigAccepted(request, params, colloscope)
                }
                generate_dialog::DialogOutput::Cancelled => {
                    ColloscopeGroupListsInput::GenerationConfigCancelled
                }
                generate_dialog::DialogOutput::PresentParent => {
                    ColloscopeGroupListsInput::PresentParent
                }
            });

        let naming_dialog = naming_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                naming_dialog::DialogOutput::Accepted(entries) => {
                    ColloscopeGroupListsInput::GenerationNamingAccepted(entries)
                }
                naming_dialog::DialogOutput::Cancelled => {
                    ColloscopeGroupListsInput::GenerationNamingCancelled
                }
                naming_dialog::DialogOutput::PresentParent => {
                    ColloscopeGroupListsInput::PresentParent
                }
            });

        let zoom_controls = {
            let out_sender = sender.input_sender().clone();
            let reset_sender = sender.input_sender().clone();
            let in_sender = sender.input_sender().clone();
            ZoomControls::new(
                move || out_sender.emit(ColloscopeGroupListsInput::ZoomOut),
                move || reset_sender.emit(ColloscopeGroupListsInput::ZoomReset),
                move || in_sender.emit(ColloscopeGroupListsInput::ZoomIn),
            )
        };

        let verification_button = {
            let input_sender = sender.input_sender().clone();
            VerificationButton::new(move || {
                input_sender.emit(ColloscopeGroupListsInput::ShowBlamedConstraints);
            })
        };

        let model = ColloscopeGroupLists {
            root_widget: root.clone(),
            freeze_headers: true,
            zoom: DEFAULT_ZOOM,
            zoom_controls,
            verification_button,
            active_tab: ActiveTab::Overview,
            params: Parameters::default(),
            colloscope: Colloscope::default(),
            display_config: DisplayConfig::default(),
            overview_display,
            associations_display,
            per_list_display,
            tab_buttons,
            edit_dialog,
            edit_dialog_mode: EditDialogMode::New,
            duplicate_dialog,
            generate_dialog,
            naming_dialog,
            pending_new_list_prev_ids: None,
        };

        let zoom_controls_widget = model.zoom_controls.widget();
        let verification_button = model.verification_button.widget();
        let overview_display_box = model.overview_display.widget();
        let associations_display_box = model.associations_display.widget();
        let per_list_display_box = model.per_list_display.widget();
        let tab_buttons_box = model.tab_buttons.widget();
        let widgets = view_output!();

        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.add_menu_button.downgrade();
            widgets.add_group_list_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeGroupListsInput::AddGroupList);
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.add_menu_button.downgrade();
            widgets.add_student_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeGroupListsInput::DirectEdit(
                    DirectEditRequest::AddStudent,
                ));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.add_menu_button.downgrade();
            widgets.add_subject_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeGroupListsInput::DirectEdit(
                    DirectEditRequest::AddSubject,
                ));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.add_menu_button.downgrade();
            widgets.add_period_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeGroupListsInput::DirectEdit(
                    DirectEditRequest::AddPeriod,
                ));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.delete_all_lists_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeGroupListsInput::DeleteAllGroupLists);
            });
        }

        // Allow plain vertical wheel scrolling over the bottom tab strip to scroll horizontally.
        let tab_scroll_ctrl =
            gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        {
            let scroller_weak = widgets.tabs_scroller.downgrade();
            tab_scroll_ctrl.connect_scroll(move |_ctrl, _dx, dy| {
                let Some(scroller) = scroller_weak.upgrade() else {
                    return gtk::glib::Propagation::Proceed;
                };
                let hadj = scroller.hadjustment();
                let max_val = (hadj.upper() - hadj.page_size()).max(0.0);
                if max_val <= 0.5 {
                    return gtk::glib::Propagation::Proceed;
                }
                let next = (hadj.value() + dy * 48.0).clamp(0.0, max_val);
                hadj.set_value(next);
                gtk::glib::Propagation::Stop
            });
        }
        widgets.tabs_scroller.add_controller(tab_scroll_ctrl);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        match msg {
            ColloscopeGroupListsInput::Update(params, colloscope, display_config) => {
                self.params = params;
                self.colloscope = colloscope;
                self.display_config = display_config;

                if let Some(prev_ids) = self.pending_new_list_prev_ids.take()
                    && let Some((new_id, _)) = self
                        .params
                        .group_lists
                        .group_list_map
                        .iter()
                        .find(|(id, _)| !prev_ids.contains(id))
                {
                    self.dismiss_all_popovers();
                    self.active_tab = ActiveTab::GroupList(new_id);
                }

                if let ActiveTab::GroupList(id) = self.active_tab
                    && !self.is_valid_group_list(id)
                {
                    self.active_tab = ActiveTab::Overview;
                }

                self.rebuild_tab_buttons();
                self.overview_display
                    .sender()
                    .send(overview_display::DisplayInput::Update(
                        self.params.clone(),
                        self.colloscope.clone(),
                        self.display_config.clone(),
                    ))
                    .unwrap();
                self.associations_display
                    .sender()
                    .send(associations_display::DisplayInput::Update(
                        self.params.clone(),
                        self.display_config.clone(),
                    ))
                    .unwrap();
                self.push_per_list_update();
            }
            ColloscopeGroupListsInput::ToggleFreezeHeaders(frozen) => {
                if self.freeze_headers == frozen {
                    return;
                }
                self.freeze_headers = frozen;
                self.overview_display
                    .sender()
                    .send(overview_display::DisplayInput::SetFrozen(frozen))
                    .unwrap();
                self.associations_display
                    .sender()
                    .send(associations_display::DisplayInput::SetFrozen(frozen))
                    .unwrap();
                self.per_list_display
                    .sender()
                    .send(per_list_display::DisplayInput::SetFrozen(frozen))
                    .unwrap();
            }
            ColloscopeGroupListsInput::ZoomIn => {
                self.apply_zoom(zoom_step_in(self.zoom), None);
            }
            ColloscopeGroupListsInput::ZoomOut => {
                self.apply_zoom(zoom_step_out(self.zoom), None);
            }
            ColloscopeGroupListsInput::ZoomReset => {
                self.apply_zoom(DEFAULT_ZOOM, None);
            }
            ColloscopeGroupListsInput::CanvasZoomChanged(source, zoom) => {
                self.apply_zoom(zoom, Some(source));
            }
            ColloscopeGroupListsInput::SelectTab(new_tab) => {
                self.pending_new_list_prev_ids = None;
                if let ActiveTab::GroupList(id) = new_tab
                    && !self.is_valid_group_list(id)
                {
                    return;
                }
                if self.active_tab == new_tab {
                    return;
                }
                self.dismiss_all_popovers();
                self.active_tab = new_tab;
                self.rebuild_tab_buttons();
                self.push_per_list_update();
            }
            ColloscopeGroupListsInput::UpdateGroupList(GroupListEdit {
                group_list_id,
                placements,
            }) => {
                sender
                    .output(ColloscopeGroupListsOutput::UpdateOp(
                        collomatique_ops::UpdateOp::Colloscope(
                            ColloscopeUpdateOp::UpdateColloscopeGroupList(
                                group_list_id,
                                placements,
                            ),
                        ),
                    ))
                    .unwrap();
            }
            ColloscopeGroupListsInput::ClearGroupList(group_list_id) => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeGroupListsOutput::UpdateOp(
                        collomatique_ops::UpdateOp::Colloscope(ColloscopeUpdateOp::EraseGroupList(
                            group_list_id,
                        )),
                    ))
                    .unwrap();
            }
            ColloscopeGroupListsInput::AddGroupList => {
                self.dismiss_all_popovers();
                self.edit_dialog_mode = EditDialogMode::New;

                let mut group_list_params = GroupListParameters::default();
                let max_group_count = (self.params.students.student_map.len() as u32)
                    / (group_list_params.students_per_group.start().get());
                let group_count = max_group_count.max(1) as usize;
                group_list_params.group_names = vec![None; group_count];
                let group_list = GroupList::from_params(group_list_params);

                self.edit_dialog
                    .sender()
                    .send(edit_dialog::DialogInput::Show(group_list))
                    .unwrap();
            }
            ColloscopeGroupListsInput::EditGroupList(id) => {
                self.dismiss_all_popovers();
                let Some(group_list) = self.params.group_lists.group_list_map.get(&id).cloned()
                else {
                    return;
                };
                self.edit_dialog_mode = EditDialogMode::Edit(id);
                self.edit_dialog
                    .sender()
                    .send(edit_dialog::DialogInput::Show(group_list))
                    .unwrap();
            }
            ColloscopeGroupListsInput::DuplicateGroupList(id) => {
                self.dismiss_all_popovers();
                let Some(data) = duplicate_dialog::DuplicateDialogData::from_document(
                    id,
                    &self.params,
                    &self.colloscope,
                ) else {
                    return;
                };
                self.duplicate_dialog
                    .sender()
                    .send(duplicate_dialog::DialogInput::Show(data))
                    .unwrap();
            }
            ColloscopeGroupListsInput::DuplicateDialogAccepted(source_id, new_name) => {
                let prev_ids: BTreeSet<GroupListId> = self
                    .params
                    .group_lists
                    .group_list_map
                    .iter()
                    .map(|(id, _)| id)
                    .collect();
                self.pending_new_list_prev_ids = Some(prev_ids);
                sender
                    .output(ColloscopeGroupListsOutput::UpdateOp(
                        collomatique_ops::UpdateOp::GroupLists(
                            GroupListsUpdateOp::DuplicateGroupList(source_id, new_name),
                        ),
                    ))
                    .unwrap();
            }
            ColloscopeGroupListsInput::EditDialogAccepted(group_list) => {
                match self.edit_dialog_mode {
                    EditDialogMode::New => {
                        let prev_ids: BTreeSet<GroupListId> = self
                            .params
                            .group_lists
                            .group_list_map
                            .iter()
                            .map(|(id, _)| id)
                            .collect();
                        self.pending_new_list_prev_ids = Some(prev_ids);
                        sender
                            .output(ColloscopeGroupListsOutput::UpdateOp(
                                collomatique_ops::UpdateOp::GroupLists(
                                    GroupListsUpdateOp::AddNewGroupList(group_list),
                                ),
                            ))
                            .unwrap();
                    }
                    EditDialogMode::Edit(id) => {
                        sender
                            .output(ColloscopeGroupListsOutput::UpdateOp(
                                collomatique_ops::UpdateOp::GroupLists(
                                    GroupListsUpdateOp::UpdateGroupList(id, group_list),
                                ),
                            ))
                            .unwrap();
                    }
                }
            }
            ColloscopeGroupListsInput::DeleteGroupList(id) => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeGroupListsOutput::UpdateOp(
                        collomatique_ops::UpdateOp::GroupLists(
                            GroupListsUpdateOp::DeleteGroupList(id),
                        ),
                    ))
                    .unwrap();
            }
            ColloscopeGroupListsInput::DeleteAllGroupLists => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeGroupListsOutput::UpdateOp(
                        collomatique_ops::UpdateOp::GroupLists(
                            GroupListsUpdateOp::DeleteAllGroupLists,
                        ),
                    ))
                    .unwrap();
            }
            ColloscopeGroupListsInput::GenerateClicked => {
                self.dismiss_all_popovers();
                if let Some(win) = self.root_widget.root().and_downcast::<gtk::Window>() {
                    if self.generate_dialog.widget().transient_for().is_none() {
                        self.generate_dialog.widget().set_transient_for(Some(&win));
                    }
                    if self.naming_dialog.widget().transient_for().is_none() {
                        self.naming_dialog.widget().set_transient_for(Some(&win));
                    }
                }
                self.generate_dialog
                    .sender()
                    .send(generate_dialog::DialogInput::Show(
                        self.params.clone(),
                        self.colloscope.clone(),
                    ))
                    .unwrap();
            }
            ColloscopeGroupListsInput::GenerationConfigAccepted(request, params, colloscope) => {
                self.naming_dialog
                    .sender()
                    .send(naming_dialog::DialogInput::Show(
                        request, params, colloscope,
                    ))
                    .unwrap();
            }
            ColloscopeGroupListsInput::GenerationConfigCancelled => {}
            ColloscopeGroupListsInput::GenerationNamingAccepted(entries) => {
                self.pending_new_list_prev_ids = None;
                sender
                    .output(ColloscopeGroupListsOutput::UpdateOp(
                        collomatique_ops::UpdateOp::GroupLists(
                            GroupListsUpdateOp::AddGeneratedGroupLists(entries),
                        ),
                    ))
                    .unwrap();
            }
            ColloscopeGroupListsInput::GenerationNamingCancelled => {}
            ColloscopeGroupListsInput::UpdateGroupListsOp(op) => {
                sender
                    .output(ColloscopeGroupListsOutput::UpdateOp(
                        collomatique_ops::UpdateOp::GroupLists(op),
                    ))
                    .unwrap();
            }
            ColloscopeGroupListsInput::UpdateOp(op) => {
                sender
                    .output(ColloscopeGroupListsOutput::UpdateOp(op))
                    .unwrap();
            }
            ColloscopeGroupListsInput::DirectEdit(req) => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeGroupListsOutput::DirectEdit(req))
                    .unwrap();
            }
            ColloscopeGroupListsInput::OpenImportPanel => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeGroupListsOutput::OpenImportPanel)
                    .unwrap();
            }
            ColloscopeGroupListsInput::OpenSubjects => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeGroupListsOutput::OpenSubjects)
                    .unwrap();
            }
            ColloscopeGroupListsInput::OpenGeneralPlanning => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeGroupListsOutput::OpenGeneralPlanning)
                    .unwrap();
            }
            ColloscopeGroupListsInput::SetVerificationStatus(status) => {
                self.verification_button.set_status(status);
            }
            ColloscopeGroupListsInput::ShowBlamedConstraints => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeGroupListsOutput::ShowBlamedConstraints)
                    .unwrap();
            }
            ColloscopeGroupListsInput::PresentParent => {
                sender
                    .output(ColloscopeGroupListsOutput::PresentParent)
                    .unwrap();
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ListTabData {
    group_list_id: GroupListId,
    name: String,
    tooltip: String,
    active: bool,
}

#[derive(Debug)]
struct ListTabButton {
    data: ListTabData,
}

#[derive(Debug, Clone)]
enum ListTabInput {
    UpdateData(ListTabData),
    Toggled(bool),
}

#[derive(Debug)]
enum ListTabOutput {
    Selected(GroupListId),
}

#[relm4::factory]
impl FactoryComponent for ListTabButton {
    type Init = ListTabData;
    type Input = ListTabInput;
    type Output = ListTabOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        tab_btn = gtk::ToggleButton {
            add_css_class: "flat",
            #[watch]
            set_tooltip_text: Some(&self.data.tooltip),
            #[track(tab_btn.is_active() != self.data.active)]
            #[block_signal(toggled_handler)]
            set_active: self.data.active,
            connect_toggled[sender] => move |btn| {
                sender.input(ListTabInput::Toggled(btn.is_active()));
            } @ toggled_handler,

            gtk::Label {
                set_use_markup: false,
                #[watch]
                set_label: &self.data.name,
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self { data }
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            ListTabInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            ListTabInput::Toggled(active) => {
                if active {
                    if !self.data.active {
                        self.data.active = true;
                        sender
                            .output(ListTabOutput::Selected(self.data.group_list_id))
                            .unwrap();
                    }
                } else if self.data.active {
                    // Clicking the already-active tab must not untoggle it;
                    // the #[track] binding restores it back to active.
                    self.data.active = true;
                }
            }
        }
    }
}
