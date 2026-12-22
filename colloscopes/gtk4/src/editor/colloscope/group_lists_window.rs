use std::collections::BTreeSet;

use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, GtkWindowExt, ObjectExt, OrientableExt, ToggleButtonExt,
    WidgetExt,
};
use relm4::FactorySender;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, SimpleComponent,
};
use relm4::{adw, gtk};

use collomatique_ops::GroupListsUpdateOp;
use collomatique_state_colloscopes::GroupListId;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::display_config::DisplayConfig;
use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};

use crate::editor::group_lists::edit_dialog;

mod group_list_header_popover;
mod group_members_popover;
mod overview_canvas;
mod overview_display;
mod overview_layout;
mod overview_model;
mod per_list_canvas;
mod per_list_display;
mod per_list_layout;
mod per_list_model;
mod student_group_popover;

pub use overview_model::GroupListEdit;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Overview,
    GroupList(GroupListId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditDialogMode {
    New,
    Edit(GroupListId),
}

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    freeze_headers: bool,
    active_tab: ActiveTab,
    params: Parameters,
    colloscope: Colloscope,
    display_config: DisplayConfig,
    overview_display: Controller<overview_display::Display>,
    per_list_display: Controller<per_list_display::Display>,
    tab_buttons: FactoryVecDeque<ListTabButton>,
    edit_dialog: Controller<edit_dialog::Dialog>,
    edit_dialog_mode: EditDialogMode,
    pending_new_list_prev_ids: Option<BTreeSet<GroupListId>>,
}

#[derive(Debug)]
pub enum DialogInput {
    Show,
    Close,
    Update(Parameters, Colloscope, DisplayConfig),
    ToggleFreezeHeaders(bool),
    SelectTab(ActiveTab),
    UpdateGroupList(GroupListEdit),
    ClearGroupList(GroupListId),
    AddGroupList,
    EditGroupList(GroupListId),
    EditDialogAccepted(GroupList),
    DeleteGroupList(GroupListId),
    UpdateGroupListsOp(GroupListsUpdateOp),
    PresentSelf,
}

#[derive(Debug)]
pub enum DialogOutput {
    UpdateGroupList(GroupListEdit),
    ClearGroupList(GroupListId),
    UpdateGroupListsOp(GroupListsUpdateOp),
    /// The dialog just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

impl Dialog {
    fn has_group_lists(&self) -> bool {
        !self.params.group_lists.group_list_map.is_empty()
    }

    fn is_valid_group_list(&self, id: GroupListId) -> bool {
        self.params.group_lists.group_list_map.contains(&id)
    }

    fn has_students(&self) -> bool {
        !self.params.students.student_map.is_empty()
    }

    fn show_freeze_button(&self) -> bool {
        match self.active_tab {
            ActiveTab::Overview => self.has_group_lists() && self.has_students(),
            ActiveTab::GroupList(id) => self
                .params
                .group_lists
                .group_list_map
                .get(&id)
                .is_some_and(|gl| !gl.params().group_names.is_empty()),
        }
    }

    fn window_subtitle(&self) -> String {
        match self.active_tab {
            ActiveTab::Overview => String::new(),
            ActiveTab::GroupList(id) => match self.params.group_lists.group_list_map.get(&id) {
                Some(gl) => {
                    let is_associated = self
                        .params
                        .group_lists
                        .subjects_associations
                        .iter()
                        .any(|(_, &gl_id)| gl_id == id);
                    if is_associated {
                        gl.params().name.clone()
                    } else {
                        format!("{} · Aucune matière associée", gl.params().name)
                    }
                }
                None => String::new(),
            },
        }
    }

    fn selected_list_id(&self) -> Option<GroupListId> {
        match self.active_tab {
            ActiveTab::Overview => None,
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
        self.per_list_display
            .sender()
            .send(per_list_display::DisplayInput::DismissPopover)
            .unwrap();
    }
}

#[relm4::component(pub)]
impl SimpleComponent for Dialog {
    type Init = ();
    type Input = DialogInput;
    type Output = DialogOutput;

    view! {
        #[root]
        root_window = adw::Window {
            set_resizable: true,
            #[watch]
            set_visible: !model.hidden,
            set_title: Some("Groupes de colle"),
            set_default_size: (760, 580),
            set_size_request: (440, 340),
            connect_close_request[sender] => move |_| {
                sender.input(DialogInput::Close);
                gtk::glib::Propagation::Stop
            },

            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        set_title: "Groupes de colle",
                        #[watch]
                        set_subtitle: &model.window_subtitle(),
                    },
                    pack_start = &gtk::ToggleButton {
                        set_active: true,
                        add_css_class: "flat",
                        add_css_class: "circular",
                        set_valign: gtk::Align::Center,
                        #[watch]
                        set_visible: model.show_freeze_button(),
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
                            sender.input(DialogInput::ToggleFreezeHeaders(btn.is_active()));
                        },
                    },
                    pack_end = &gtk::Button {
                        set_label: "Fermer",
                        add_css_class: "suggested-action",
                        connect_clicked => DialogInput::Close,
                    },
                },
                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_hexpand: true,
                    set_vexpand: true,
                    set_margin_top: 12,
                    set_margin_bottom: 12,
                    set_margin_start: 12,
                    set_margin_end: 12,

                    #[local_ref]
                    overview_display_box -> gtk::Box {
                        set_hexpand: true,
                        set_vexpand: true,
                        #[watch]
                        set_visible: model.active_tab == ActiveTab::Overview,
                    },

                    #[local_ref]
                    per_list_display_box -> gtk::Box {
                        set_hexpand: true,
                        set_vexpand: true,
                        #[watch]
                        set_visible: matches!(model.active_tab, ActiveTab::GroupList(_)),
                    },
                },
                add_bottom_bar = &gtk::Box {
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
                                sender.input(DialogInput::SelectTab(ActiveTab::Overview));
                            } else {
                                // Keep the current tab active instead of untoggling to nothing.
                                btn.set_active(true);
                            }
                        } @ overview_toggled,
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

                    gtk::Button {
                        add_css_class: "flat",
                        set_icon_name: "list-add-symbolic",
                        set_tooltip_text: Some("Ajouter une liste de groupes"),
                        connect_clicked => DialogInput::AddGroupList,
                    },
                },
            }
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
                    overview_display::DisplayOutput::UpdateGroupList(edit) => {
                        DialogInput::UpdateGroupList(edit)
                    }
                    overview_display::DisplayOutput::ClearGroupList(id) => {
                        DialogInput::ClearGroupList(id)
                    }
                    overview_display::DisplayOutput::EditGroupList(id) => {
                        DialogInput::EditGroupList(id)
                    }
                    overview_display::DisplayOutput::DeleteGroupList(id) => {
                        DialogInput::DeleteGroupList(id)
                    }
                    overview_display::DisplayOutput::AddGroupList => DialogInput::AddGroupList,
                });

        let per_list_display =
            per_list_display::Display::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    per_list_display::DisplayOutput::UpdateGroupList(edit) => {
                        DialogInput::UpdateGroupList(edit)
                    }
                    per_list_display::DisplayOutput::ClearGroupList(id) => {
                        DialogInput::ClearGroupList(id)
                    }
                    per_list_display::DisplayOutput::EditGroupList(id) => {
                        DialogInput::EditGroupList(id)
                    }
                    per_list_display::DisplayOutput::DeleteGroupList(id) => {
                        DialogInput::DeleteGroupList(id)
                    }
                    per_list_display::DisplayOutput::UpdateGroupListsOp(op) => {
                        DialogInput::UpdateGroupListsOp(op)
                    }
                });

        let tab_buttons = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                ListTabOutput::Selected(id) => DialogInput::SelectTab(ActiveTab::GroupList(id)),
            });

        let edit_dialog = edit_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                edit_dialog::DialogOutput::Accepted(group_list) => {
                    DialogInput::EditDialogAccepted(group_list)
                }
                edit_dialog::DialogOutput::PresentParent => DialogInput::PresentSelf,
            });

        let model = Dialog {
            hidden: true,
            move_front: false,
            freeze_headers: true,
            active_tab: ActiveTab::Overview,
            params: Parameters::default(),
            colloscope: Colloscope::default(),
            display_config: DisplayConfig::default(),
            overview_display,
            per_list_display,
            tab_buttons,
            edit_dialog,
            edit_dialog_mode: EditDialogMode::New,
            pending_new_list_prev_ids: None,
        };

        let overview_display_box = model.overview_display.widget();
        let per_list_display_box = model.per_list_display.widget();
        let tab_buttons_box = model.tab_buttons.widget();
        let widgets = view_output!();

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
        self.move_front = false;
        match msg {
            DialogInput::Show => {
                self.hidden = false;
                self.move_front = true;
            }
            DialogInput::Close => {
                self.pending_new_list_prev_ids = None;
                if !self.hidden {
                    self.dismiss_all_popovers();
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
            DialogInput::Update(params, colloscope, display_config) => {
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
                self.push_per_list_update();
            }
            DialogInput::ToggleFreezeHeaders(frozen) => {
                self.freeze_headers = frozen;
                self.overview_display
                    .sender()
                    .send(overview_display::DisplayInput::SetFrozen(frozen))
                    .unwrap();
                self.per_list_display
                    .sender()
                    .send(per_list_display::DisplayInput::SetFrozen(frozen))
                    .unwrap();
            }
            DialogInput::SelectTab(new_tab) => {
                self.pending_new_list_prev_ids = None;
                if self.active_tab == new_tab {
                    return;
                }
                self.dismiss_all_popovers();
                self.active_tab = new_tab;
                self.rebuild_tab_buttons();
                self.push_per_list_update();
            }
            DialogInput::UpdateGroupList(edit) => {
                sender.output(DialogOutput::UpdateGroupList(edit)).unwrap();
            }
            DialogInput::ClearGroupList(id) => {
                self.dismiss_all_popovers();
                sender.output(DialogOutput::ClearGroupList(id)).unwrap();
            }
            DialogInput::AddGroupList => {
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
            DialogInput::EditGroupList(id) => {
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
            DialogInput::EditDialogAccepted(group_list) => match self.edit_dialog_mode {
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
                        .output(DialogOutput::UpdateGroupListsOp(
                            GroupListsUpdateOp::AddNewGroupList(group_list),
                        ))
                        .unwrap();
                }
                EditDialogMode::Edit(id) => {
                    sender
                        .output(DialogOutput::UpdateGroupListsOp(
                            GroupListsUpdateOp::UpdateGroupList(id, group_list),
                        ))
                        .unwrap();
                }
            },
            DialogInput::DeleteGroupList(id) => {
                self.dismiss_all_popovers();
                sender
                    .output(DialogOutput::UpdateGroupListsOp(
                        GroupListsUpdateOp::DeleteGroupList(id),
                    ))
                    .unwrap();
            }
            DialogInput::UpdateGroupListsOp(op) => {
                sender.output(DialogOutput::UpdateGroupListsOp(op)).unwrap();
            }
            DialogInput::PresentSelf => {
                if !self.hidden {
                    self.move_front = true;
                }
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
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
