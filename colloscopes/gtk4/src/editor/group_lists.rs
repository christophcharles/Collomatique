use gtk::prelude::{BoxExt, ButtonExt, OrientableExt, WidgetExt};
use relm4::prelude::FactoryVecDeque;
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::GroupListsUpdateOp;

use crate::widgets::period_selector;

/// One generated list: the group list, its placements, and the `(period, subject)` pairs it must be
/// associated to — the payload `GroupListsUpdateOp::AddGeneratedGroupLists` takes.
type GeneratedList = (
    collomatique_state_colloscopes::group_lists::GroupList,
    std::collections::BTreeMap<collomatique_state_colloscopes::StudentId, u32>,
    std::collections::BTreeSet<(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::SubjectId,
    )>,
);

mod associations_display;
mod edit_dialog;
mod generate_dialog;
mod group_lists_display;
mod naming_dialog;

#[derive(Debug)]
pub enum GroupListsInput {
    Update(
        collomatique_state_colloscopes::colloscope_params::Parameters,
        collomatique_state_colloscopes::colloscopes::Colloscope,
    ),
    SelectPeriod(collomatique_state_colloscopes::PeriodId),

    EditGroupList(collomatique_state_colloscopes::GroupListId),
    DuplicateGroupList(collomatique_state_colloscopes::GroupListId),
    DeleteGroupList(collomatique_state_colloscopes::GroupListId),
    /// Removes every group list the document holds, in one operation.
    DeleteAllGroupLists,
    AddGroupList,
    GroupListSelected(
        collomatique_state_colloscopes::group_lists::GroupList,
        std::collections::BTreeMap<collomatique_state_colloscopes::StudentId, u32>,
    ),

    /// "Générer des listes automatiquement" was clicked.
    GenerateClicked,
    GenerationConfigAccepted(
        collomatique_greedy_groups::GenerationRequest,
        collomatique_state_colloscopes::colloscope_params::Parameters,
        collomatique_state_colloscopes::colloscopes::Colloscope,
    ),
    GenerationConfigCancelled,
    /// The greedy answer was validated as it stands: it is the result.
    GenerationNamingAccepted(Vec<GeneratedList>),
    GenerationNamingCancelled,
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum GroupListsOutput {
    UpdateOp(GroupListsUpdateOp),
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

#[derive(Debug)]
enum GroupListSelectionReason {
    New,
    Edit(collomatique_state_colloscopes::GroupListId),
}

pub struct GroupLists {
    /// The whole colloscope parameters, as of the last `Update`. Held whole
    /// rather than field by field because the generation dialog echoes them
    /// back to the rest of the chain (see `generate_dialog`).
    params: collomatique_state_colloscopes::colloscope_params::Parameters,
    colloscope: collomatique_state_colloscopes::colloscopes::Colloscope,

    group_list_entries: FactoryVecDeque<group_lists_display::Entry>,
    selected_period: Option<collomatique_state_colloscopes::PeriodId>,
    period_selector: Controller<period_selector::Widget>,
    period_display: Controller<associations_display::PeriodDisplay>,
    edit_dialog: Controller<edit_dialog::Dialog>,
    generate_dialog: Controller<generate_dialog::Dialog>,
    naming_dialog: Controller<naming_dialog::Dialog>,

    selection_reason: GroupListSelectionReason,
}

#[relm4::component(pub)]
impl Component for GroupLists {
    type Input = GroupListsInput;
    type Output = GroupListsOutput;
    type Init = ();
    type CommandOutput = ();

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
                    set_spacing: 30,

                    // Section 1: Group lists (flat list)
                    gtk::Box {
                        set_hexpand: true,
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 12,

                        gtk::Box {
                            set_hexpand: true,
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 12,
                            set_valign: gtk::Align::Center,

                            gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_hexpand: true,
                                set_spacing: 2,
                                set_valign: gtk::Align::Center,

                                gtk::Label {
                                    add_css_class: "title-4",
                                    set_halign: gtk::Align::Start,
                                    set_label: "Listes de groupes",
                                },

                                gtk::Label {
                                    add_css_class: "dimmed",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_wrap: true,
                                    #[watch]
                                    set_label: &model.group_lists_subtitle(),
                                },
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 8,
                                set_valign: gtk::Align::Center,

                                gtk::Button {
                                    set_icon_name: "edit-delete-symbolic",
                                    add_css_class: "flat",
                                    add_css_class: "circular",
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    set_sensitive: !model.params.group_lists.group_list_map.is_empty(),
                                    // Not the colloscope panel's "Effacer les listes de groupes", which
                                    // empties the placements inside automatic lists: this one removes the
                                    // lists themselves.
                                    #[watch]
                                    set_tooltip_text: Some(if model.params.group_lists.group_list_map.is_empty() {
                                        "Aucune liste de groupes à supprimer"
                                    } else {
                                        "Supprimer toutes les listes de groupes"
                                    }),
                                    connect_clicked => GroupListsInput::DeleteAllGroupLists,
                                },

                                gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    set_tooltip_text: Some("Ajouter une nouvelle liste de groupes"),
                                    adw::ButtonContent {
                                        set_icon_name: "list-add-symbolic",
                                        set_label: "Ajouter",
                                    },
                                    connect_clicked => GroupListsInput::AddGroupList,
                                },

                                gtk::Button {
                                    add_css_class: "suggested-action",
                                    set_valign: gtk::Align::Center,
                                    set_tooltip_text: Some("Générer automatiquement des listes de groupes"),
                                    adw::ButtonContent {
                                        set_icon_name: "system-run-symbolic",
                                        set_label: "Générer automatiquement",
                                    },
                                    connect_clicked => GroupListsInput::GenerateClicked,
                                },
                            },
                        },

                        #[local_ref]
                        list_box -> gtk::ListBox {
                            set_hexpand: true,
                            add_css_class: "boxed-list",
                            set_selection_mode: gtk::SelectionMode::None,
                            #[watch]
                            set_visible: !model.params.group_lists.group_list_map.is_empty(),
                        },

                        // Empty state card
                        gtk::Box {
                            add_css_class: "card",
                            set_orientation: gtk::Orientation::Vertical,
                            set_halign: gtk::Align::Fill,
                            #[watch]
                            set_visible: model.params.group_lists.group_list_map.is_empty(),

                            gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 8,
                                set_margin_top: 28,
                                set_margin_bottom: 28,
                                set_margin_start: 24,
                                set_margin_end: 24,

                                gtk::Label {
                                    add_css_class: "title-4",
                                    set_halign: gtk::Align::Center,
                                    set_justify: gtk::Justification::Center,
                                    set_wrap: true,
                                    set_label: "Aucune liste de groupes",
                                },

                                gtk::Label {
                                    add_css_class: "dimmed",
                                    set_halign: gtk::Align::Center,
                                    set_justify: gtk::Justification::Center,
                                    set_wrap: true,
                                    set_label: "Ajoutez une liste manuellement ou utilisez la génération automatique pour répartir les élèves.",
                                },
                            },
                        },
                    },

                    // Section 2: Associations by period
                    gtk::Box {
                        set_hexpand: true,
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 16,

                        gtk::Box {
                            set_hexpand: true,
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 12,
                            set_valign: gtk::Align::Center,

                            gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 2,
                                set_hexpand: true,
                                set_valign: gtk::Align::Center,

                                gtk::Label {
                                    add_css_class: "title-3",
                                    set_halign: gtk::Align::Start,
                                    set_label: "Associations par période",
                                },

                                gtk::Label {
                                    add_css_class: "dimmed",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    set_wrap: true,
                                    #[watch]
                                    set_label: &model.associations_subtitle(),
                                },
                            },

                            append: model.period_selector.widget(),
                        },

                        gtk::Box {
                            set_hexpand: true,
                            set_orientation: gtk::Orientation::Vertical,
                            #[watch]
                            set_visible: model.has_periods(),
                            append: model.period_display.widget(),
                        },

                        // Empty state (directly on background, no card, since items are period groups)
                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 8,
                            set_halign: gtk::Align::Center,
                            set_margin_top: 24,
                            set_margin_bottom: 24,
                            set_margin_start: 24,
                            set_margin_end: 24,
                            #[watch]
                            set_visible: !model.has_periods(),

                            gtk::Label {
                                add_css_class: "title-4",
                                add_css_class: "dimmed",
                                set_halign: gtk::Align::Center,
                                set_justify: gtk::Justification::Center,
                                set_wrap: true,
                                set_label: "Aucune période définie",
                            },

                            gtk::Label {
                                add_css_class: "dimmed",
                                set_halign: gtk::Align::Center,
                                set_justify: gtk::Justification::Center,
                                set_wrap: true,
                                set_label: "Définissez d'abord des périodes dans le planning général pour associer vos listes de groupes.",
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
        let group_list_entries = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.input_sender(), |msg| match msg {
                group_lists_display::EntryOutput::EditGroupList(id) => {
                    GroupListsInput::EditGroupList(id)
                }
                group_lists_display::EntryOutput::DuplicateGroupList(id) => {
                    GroupListsInput::DuplicateGroupList(id)
                }
                group_lists_display::EntryOutput::DeleteGroupList(id) => {
                    GroupListsInput::DeleteGroupList(id)
                }
            });

        let period_selector =
            period_selector::Widget::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    period_selector::WidgetOutput::Selected(period_id) => {
                        GroupListsInput::SelectPeriod(period_id)
                    }
                });

        let period_display = associations_display::PeriodDisplay::builder()
            .launch(())
            .forward(sender.output_sender(), |msg| match msg {
                associations_display::PeriodDisplayOutput::UpdateGroupListForSubjectOnPeriod(
                    period_id,
                    subject_id,
                    group_list_id,
                ) => GroupListsOutput::UpdateOp(GroupListsUpdateOp::AssignGroupListToSubject(
                    period_id,
                    subject_id,
                    group_list_id,
                )),
                associations_display::PeriodDisplayOutput::CopyPreviousPeriod(period_id) => {
                    GroupListsOutput::UpdateOp(GroupListsUpdateOp::DuplicatePreviousPeriod(
                        period_id,
                    ))
                }
                associations_display::PeriodDisplayOutput::ClearAssociations(period_id) => {
                    GroupListsOutput::UpdateOp(GroupListsUpdateOp::ClearPeriodAssociations(
                        period_id,
                    ))
                }
            });

        let edit_dialog = edit_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                edit_dialog::DialogOutput::Accepted(group_list, placements) => {
                    GroupListsInput::GroupListSelected(group_list, placements)
                }
                edit_dialog::DialogOutput::PresentParent => GroupListsInput::PresentParent,
            });

        let generate_dialog = generate_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                generate_dialog::DialogOutput::Accepted(request, params, colloscope) => {
                    GroupListsInput::GenerationConfigAccepted(request, params, colloscope)
                }
                generate_dialog::DialogOutput::Cancelled => {
                    GroupListsInput::GenerationConfigCancelled
                }
                generate_dialog::DialogOutput::PresentParent => GroupListsInput::PresentParent,
            });

        let naming_dialog = naming_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                naming_dialog::DialogOutput::Accepted(entries) => {
                    GroupListsInput::GenerationNamingAccepted(entries)
                }
                naming_dialog::DialogOutput::Cancelled => {
                    GroupListsInput::GenerationNamingCancelled
                }
                naming_dialog::DialogOutput::PresentParent => GroupListsInput::PresentParent,
            });

        let model = GroupLists {
            params: collomatique_state_colloscopes::colloscope_params::Parameters::default(),
            colloscope: collomatique_state_colloscopes::colloscopes::Colloscope::default(),
            group_list_entries,
            selected_period: None,
            period_selector,
            period_display,
            edit_dialog,
            generate_dialog,
            naming_dialog,
            selection_reason: GroupListSelectionReason::New,
        };

        let list_box = model.group_list_entries.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            GroupListsInput::Update(params, colloscope) => {
                self.params = params;
                self.colloscope = colloscope;

                period_selector::reconcile_selected_period(
                    &self.params.periods,
                    &mut self.selected_period,
                );
                self.update_group_list_entries();
                self.update_period_selector();
                self.update_period_display();
            }
            GroupListsInput::SelectPeriod(period_id) => {
                if self.selected_period == Some(period_id) {
                    return;
                }
                if !self.params.periods.period_ids().any(|id| id == period_id) {
                    return;
                }
                self.selected_period = Some(period_id);
                self.update_period_selector();
                self.update_period_display();
            }
            GroupListsInput::GenerateClicked => {
                // The dialog is modal, so the parameters it is configured against stay valid until
                // it hands them back on `Accepted`.
                self.generate_dialog
                    .sender()
                    .send(generate_dialog::DialogInput::Show(
                        self.params.clone(),
                        self.colloscope.clone(),
                    ))
                    .unwrap();
            }
            GroupListsInput::GenerationConfigAccepted(request, params, colloscope) => {
                // Hand the request to the naming dialog against the parameters the config dialog
                // echoed back, so the plan and the greedy run from exactly what the user
                // configured against.
                self.naming_dialog
                    .sender()
                    .send(naming_dialog::DialogInput::Show(
                        request, params, colloscope,
                    ))
                    .unwrap();
            }
            GroupListsInput::GenerationConfigCancelled => {
                // The generation was abandoned before it started; nothing to undo.
            }
            GroupListsInput::GenerationNamingAccepted(entries) => {
                // The greedy answer is the result: no model, no solver, straight to the op.
                sender
                    .output(GroupListsOutput::UpdateOp(
                        GroupListsUpdateOp::AddGeneratedGroupLists(entries),
                    ))
                    .unwrap();
            }
            GroupListsInput::GenerationNamingCancelled => {
                // The generation was abandoned at the naming step; nothing to undo.
            }
            GroupListsInput::AddGroupList => {
                self.selection_reason = GroupListSelectionReason::New;

                let mut group_list_params =
                    collomatique_state_colloscopes::group_lists::GroupListParameters::default();
                let max_group_count = (self.params.students.student_map.len() as u32)
                    / (group_list_params.students_per_group.start().get());
                let group_count = max_group_count.max(1) as usize;
                group_list_params.group_names = vec![None; group_count];

                // A brand new list opens on the prefilled mode: the point of the
                // merged dialog is to fill the groups while setting them up.
                let group_list = collomatique_state_colloscopes::group_lists::GroupList {
                    params: group_list_params,
                    legacy_prefilled: true,
                    legacy_excluded_students: std::collections::BTreeSet::new(),
                };

                self.show_edit_dialog(group_list, std::collections::BTreeMap::new());
            }
            GroupListsInput::EditGroupList(group_list_id) => {
                let group_list = self
                    .params
                    .group_lists
                    .group_list_map
                    .get(&group_list_id)
                    .expect("Group list ID should be valid")
                    .clone();
                let placements = if group_list.is_prefilled() {
                    self.colloscope
                        .group_list(group_list_id)
                        .cloned()
                        .unwrap_or_default()
                } else {
                    std::collections::BTreeMap::new()
                };
                self.selection_reason = GroupListSelectionReason::Edit(group_list_id);

                self.show_edit_dialog(group_list, placements);
            }
            GroupListsInput::DuplicateGroupList(group_list_id) => {
                let mut group_list = self
                    .params
                    .group_lists
                    .group_list_map
                    .get(&group_list_id)
                    .expect("Group list ID should be valid")
                    .clone();

                // The copy is a brand new list: it inherits the parameters and the
                // prefilled placements (if prefilled), but neither the subject
                // associations nor any automatic colloscope placements.
                group_list.params.name = format!("{} (copie)", group_list.params.name);
                let placements = if group_list.is_prefilled() {
                    self.colloscope
                        .group_list(group_list_id)
                        .cloned()
                        .unwrap_or_default()
                } else {
                    std::collections::BTreeMap::new()
                };

                self.selection_reason = GroupListSelectionReason::New;

                self.show_edit_dialog(group_list, placements);
            }
            GroupListsInput::DeleteGroupList(id) => {
                sender
                    .output(GroupListsOutput::UpdateOp(
                        GroupListsUpdateOp::DeleteGroupList(id),
                    ))
                    .unwrap();
            }
            GroupListsInput::DeleteAllGroupLists => {
                sender
                    .output(GroupListsOutput::UpdateOp(
                        GroupListsUpdateOp::DeleteAllGroupLists,
                    ))
                    .unwrap();
            }
            GroupListsInput::GroupListSelected(group_list, placements) => {
                match self.selection_reason {
                    GroupListSelectionReason::New => {
                        sender
                            .output(GroupListsOutput::UpdateOp(
                                GroupListsUpdateOp::AddNewGroupList(group_list, placements),
                            ))
                            .unwrap();
                    }
                    GroupListSelectionReason::Edit(group_list_id) => {
                        let was_prefilled = self
                            .params
                            .group_lists
                            .group_list_map
                            .get(&group_list_id)
                            .is_some_and(|gl| gl.is_prefilled());
                        let placements_opt = if group_list.is_prefilled() {
                            Some(placements)
                        } else if was_prefilled {
                            Some(std::collections::BTreeMap::new())
                        } else {
                            None
                        };
                        sender
                            .output(GroupListsOutput::UpdateOp(
                                GroupListsUpdateOp::UpdateGroupList(
                                    group_list_id,
                                    group_list,
                                    placements_opt,
                                ),
                            ))
                            .unwrap();
                    }
                }
            }
            GroupListsInput::PresentParent => {
                sender.output(GroupListsOutput::PresentParent).unwrap();
            }
        }
    }
}

impl GroupLists {
    fn group_lists_subtitle(&self) -> String {
        let count = self.params.group_lists.group_list_map.len();
        if count == 0 {
            return String::from(
                "Créez des listes de groupes manuellement ou générez-les automatiquement.",
            );
        }
        let word = if count <= 1 {
            "liste configurée"
        } else {
            "listes configurées"
        };
        format!("{count} {word}.")
    }

    fn has_periods(&self) -> bool {
        self.params.periods.period_ids().next().is_some()
    }

    fn associations_subtitle(&self) -> String {
        let period_count = self.params.periods.period_ids().count();
        if period_count == 0 {
            return String::from(
                "Associez une liste de groupes à chaque matière pour chaque période.",
            );
        }
        let word = if period_count <= 1 {
            "période"
        } else {
            "périodes"
        };
        format!("Associez une liste de groupes à chaque matière ({period_count} {word}).")
    }

    fn show_edit_dialog(
        &self,
        group_list: collomatique_state_colloscopes::group_lists::GroupList,
        placements: std::collections::BTreeMap<collomatique_state_colloscopes::StudentId, u32>,
    ) {
        // Pass all students - exclusion is handled inside the dialog
        let filtered_students = self
            .params
            .students
            .student_map
            .iter()
            .map(|(id, student)| (id, student.clone()))
            .collect();

        self.edit_dialog
            .sender()
            .send(edit_dialog::DialogInput::Show(
                group_list,
                placements,
                filtered_students,
            ))
            .unwrap();
    }

    fn update_group_list_entries(&mut self) {
        let mut group_lists_vec: Vec<_> = self
            .params
            .group_lists
            .group_list_map
            .iter()
            .map(|(id, group_list)| group_lists_display::EntryData {
                id,
                group_list: group_list.clone(),
            })
            .collect();

        group_lists_vec.sort_by_key(|data| (data.group_list.params().name.clone(), data.id));

        crate::tools::factories::update_vec_deque(
            &mut self.group_list_entries,
            group_lists_vec.into_iter(),
            group_lists_display::EntryInput::UpdateData,
        );
    }

    fn update_period_selector(&self) {
        self.period_selector
            .sender()
            .send(period_selector::WidgetInput::Update {
                periods: self.params.periods.clone(),
                weeks: self.params.weeks.clone(),
                selected_period: self.selected_period,
            })
            .unwrap();
    }

    fn update_period_display(&mut self) {
        let data = self.selected_period.map(|id| {
            let period = collomatique_ui_text::rendering::render_period(
                &self.params.periods,
                &self.params.weeks,
                id,
            )
            .expect("the period comes from the document being displayed");
            let period_index = self
                .params
                .periods
                .period_ids()
                .position(|pid| pid == id)
                .unwrap_or(0);
            let copy_previous_tooltip = period_selector::previous_period_title(
                &self.params.periods,
                &self.params.weeks,
                id,
            )
            .map(|prev_title| format!("Dupliquer les associations de la période {prev_title}"));

            associations_display::PeriodDisplayData {
                period_id: id,
                period_text: format!("Période {}", period),
                has_previous_period: period_index > 0,
                copy_previous_tooltip,
                subjects: self
                    .params
                    .subjects
                    .ordered_subject_list
                    .iter()
                    .filter_map(|(subject_id, subject)| {
                        if subject.excluded_periods.contains(&id) {
                            return None;
                        }
                        subject.parameters.interrogation_parameters.as_ref()?;

                        Some((subject_id, subject.clone()))
                    })
                    .collect(),
                group_list_associations: self
                    .params
                    .group_lists
                    .subjects_associations
                    .iter()
                    .filter_map(|((period, subject), group_list)| {
                        (period == id).then_some((subject, *group_list))
                    })
                    .collect(),
                group_lists: self
                    .params
                    .group_lists
                    .group_list_map
                    .iter()
                    .map(|(id, gl)| (id, gl.clone()))
                    .collect(),
            }
        });

        self.period_display
            .sender()
            .send(associations_display::PeriodDisplayInput::UpdateData(data))
            .unwrap();
    }
}
