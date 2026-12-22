use std::collections::BTreeMap;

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

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::display_config::DisplayConfig;
use collomatique_state_colloscopes::{GroupListId, StudentId};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Overview,
    GroupList(GroupListId),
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
}

#[derive(Debug)]
pub enum DialogInput {
    Show,
    Close,
    Update(Parameters, Colloscope, DisplayConfig),
    ToggleFreezeHeaders(bool),
    SelectTab(ActiveTab),
    UpdateGroupList(GroupListId, BTreeMap<StudentId, u32>),
    EraseGroupListsClicked,
}

#[derive(Debug)]
pub enum DialogOutput {
    UpdateGroupList(GroupListId, BTreeMap<StudentId, u32>),
    EraseGroupLists,
    /// The dialog just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

impl Dialog {
    fn has_auto_group_lists(&self) -> bool {
        self.params
            .group_lists
            .group_list_map
            .iter()
            .any(|(_id, group_list)| !group_list.is_prefilled())
    }

    fn is_valid_auto_list(&self, id: GroupListId) -> bool {
        self.params
            .group_lists
            .group_list_map
            .get(&id)
            .is_some_and(|gl| !gl.is_prefilled())
    }

    fn has_students(&self) -> bool {
        !self.params.students.student_map.is_empty()
    }

    fn show_freeze_button(&self) -> bool {
        match self.active_tab {
            ActiveTab::Overview => self.has_auto_group_lists() && self.has_students(),
            ActiveTab::GroupList(id) => self
                .params
                .group_lists
                .group_list_map
                .get(&id)
                .is_some_and(|gl| !gl.params().group_names.is_empty()),
        }
    }

    fn erase_tooltip(&self) -> &'static str {
        if self.colloscope.are_group_lists_empty() {
            "Aucune répartition de groupes à effacer"
        } else {
            "Effacer toutes les répartitions automatiques"
        }
    }

    fn selected_list_id(&self) -> Option<GroupListId> {
        match self.active_tab {
            ActiveTab::Overview => None,
            ActiveTab::GroupList(id) => Some(id),
        }
    }

    fn rebuild_tab_buttons(&mut self) {
        let total_students = self.params.students.student_map.len();
        let mut lists: Vec<_> = self
            .params
            .group_lists
            .group_list_map
            .iter()
            .filter(|(_id, gl)| !gl.is_prefilled())
            .map(|(id, gl)| {
                let excluded = gl.filling().excluded_students().len();
                let assigned = self.colloscope.group_list(id).map_or(0, |m| m.len());
                let unassigned = total_students
                    .saturating_sub(excluded)
                    .saturating_sub(assigned);
                let status = match unassigned {
                    0 => "Complet".to_string(),
                    1 => "1 sans groupe".to_string(),
                    n => format!("{n} sans groupe"),
                };
                ListTabData {
                    group_list_id: id,
                    name: gl.params().name.clone(),
                    tooltip: format!("{} · {}", gl.params().name, status),
                    active: self.active_tab == ActiveTab::GroupList(id),
                }
            })
            .collect();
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
            set_title: Some("Groupes à répartir"),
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
                        set_title: "Groupes à répartir",
                    },
                    pack_start = &gtk::Button {
                        #[watch]
                        set_sensitive: !model.colloscope.are_group_lists_empty(),
                        set_icon_name: "edit-delete-symbolic",
                        add_css_class: "flat",
                        add_css_class: "circular",
                        set_valign: gtk::Align::Center,
                        #[watch]
                        set_tooltip_text: Some(model.erase_tooltip()),
                        connect_clicked => DialogInput::EraseGroupListsClicked,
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
                    #[watch]
                    set_visible: model.has_auto_group_lists(),

                    #[name(overview_tab_btn)]
                    gtk::ToggleButton {
                        add_css_class: "flat",
                        set_label: "Vue générale",
                        set_tooltip_text: Some("Tableau de toutes les listes de groupes automatiques"),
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
                    overview_display::DisplayOutput::UpdateGroupList(id, groups) => {
                        DialogInput::UpdateGroupList(id, groups)
                    }
                });

        let per_list_display =
            per_list_display::Display::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    per_list_display::DisplayOutput::UpdateGroupList(id, groups) => {
                        DialogInput::UpdateGroupList(id, groups)
                    }
                });

        let tab_buttons = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                ListTabOutput::Selected(id) => DialogInput::SelectTab(ActiveTab::GroupList(id)),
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
                if self.has_auto_group_lists() {
                    self.hidden = false;
                    self.move_front = true;
                }
            }
            DialogInput::Close => {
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

                if let ActiveTab::GroupList(id) = self.active_tab
                    && !self.is_valid_auto_list(id)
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

                if !self.has_auto_group_lists() && !self.hidden {
                    self.dismiss_all_popovers();
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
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
                if self.active_tab == new_tab {
                    return;
                }
                self.dismiss_all_popovers();
                self.active_tab = new_tab;
                self.rebuild_tab_buttons();
                self.push_per_list_update();
            }
            DialogInput::UpdateGroupList(group_list_id, groups_for_students) => {
                sender
                    .output(DialogOutput::UpdateGroupList(
                        group_list_id,
                        groups_for_students,
                    ))
                    .unwrap();
            }
            DialogInput::EraseGroupListsClicked => {
                self.dismiss_all_popovers();
                sender.output(DialogOutput::EraseGroupLists).unwrap();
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
            set_label: &self.data.name,
            #[watch]
            set_tooltip_text: Some(&self.data.tooltip),
            #[track(tab_btn.is_active() != self.data.active)]
            #[block_signal(toggled_handler)]
            set_active: self.data.active,
            connect_toggled[sender] => move |btn| {
                sender.input(ListTabInput::Toggled(btn.is_active()));
            } @ toggled_handler,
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
