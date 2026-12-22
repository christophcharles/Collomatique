use std::collections::BTreeMap;

use gtk::prelude::{ButtonExt, GtkWindowExt, OrientableExt, ToggleButtonExt, WidgetExt};
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, SimpleComponent,
};
use relm4::{adw, gtk};

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::display_config::DisplayConfig;
use collomatique_state_colloscopes::{GroupListId, StudentId};

mod overview_canvas;
mod overview_display;
mod overview_layout;
mod overview_model;
mod student_group_popover;

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    freeze_headers: bool,
    params: Parameters,
    colloscope: Colloscope,
    display_config: DisplayConfig,
    overview_display: Controller<overview_display::Display>,
}

#[derive(Debug)]
pub enum DialogInput {
    Show,
    Close,
    Update(Parameters, Colloscope, DisplayConfig),
    ToggleFreezeHeaders(bool),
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

    fn has_students(&self) -> bool {
        !self.params.students.student_map.is_empty()
    }

    fn erase_tooltip(&self) -> &'static str {
        if self.colloscope.are_group_lists_empty() {
            "Aucune répartition de groupes à effacer"
        } else {
            "Effacer les listes de groupes"
        }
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
            set_default_size: (740, 560),
            set_size_request: (420, 320),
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
                        set_visible: model.has_auto_group_lists() && model.has_students(),
                        #[watch]
                        set_icon_name: if model.freeze_headers {
                            "changes-prevent-symbolic"
                        } else {
                            "changes-allow-symbolic"
                        },
                        #[watch]
                        set_tooltip_text: Some(if model.freeze_headers {
                            "Volets figés : cliquer pour déverrouiller les en-têtes et les colonnes de gauche"
                        } else {
                            "Volets libres : cliquer pour figer les en-têtes et les colonnes de gauche"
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

        let model = Dialog {
            hidden: true,
            move_front: false,
            freeze_headers: true,
            params: Parameters::default(),
            colloscope: Colloscope::default(),
            display_config: DisplayConfig::default(),
            overview_display,
        };

        let overview_display_box = model.overview_display.widget();
        let widgets = view_output!();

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
                    self.overview_display
                        .sender()
                        .send(overview_display::DisplayInput::DismissPopover)
                        .unwrap();
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
            DialogInput::Update(params, colloscope, display_config) => {
                self.params = params;
                self.colloscope = colloscope;
                self.display_config = display_config;
                self.overview_display
                    .sender()
                    .send(overview_display::DisplayInput::Update(
                        self.params.clone(),
                        self.colloscope.clone(),
                        self.display_config.clone(),
                    ))
                    .unwrap();
                if !self.has_auto_group_lists() && !self.hidden {
                    self.overview_display
                        .sender()
                        .send(overview_display::DisplayInput::DismissPopover)
                        .unwrap();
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
                self.overview_display
                    .sender()
                    .send(overview_display::DisplayInput::DismissPopover)
                    .unwrap();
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
