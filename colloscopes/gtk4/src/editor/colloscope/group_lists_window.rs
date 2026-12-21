use std::collections::BTreeMap;

use gtk::prelude::{ButtonExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::prelude::FactoryVecDeque;
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, SimpleComponent,
};
use relm4::{adw, gtk};

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::{GroupListId, StudentId};

use super::{group_list_dialog, group_lists_display};

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    params: Parameters,
    colloscope: Colloscope,
    group_list_entries: FactoryVecDeque<group_lists_display::Entry>,
    group_list_dialog: Controller<group_list_dialog::Dialog>,
    edited_group_list: Option<GroupListId>,
}

#[derive(Debug)]
pub enum DialogInput {
    Show,
    Close,
    Update(Parameters, Colloscope),
    EditGroupList(GroupListId),
    GroupListAccepted(BTreeMap<StudentId, u32>),
    EraseGroupListsClicked,
    PresentSelf,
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

    fn erase_tooltip(&self) -> &'static str {
        if self.colloscope.are_group_lists_empty() {
            "Aucune répartition de groupes à effacer"
        } else {
            "Effacer les listes de groupes"
        }
    }

    fn update_group_list_entries(&mut self) {
        let mut group_lists_vec: Vec<_> = self
            .params
            .group_lists
            .group_list_map
            .iter()
            .filter(|(_id, group_list)| !group_list.is_prefilled())
            .map(|(id, group_list)| group_lists_display::EntryData {
                id,
                group_list: group_list.clone(),
                groups_for_students: self.colloscope.group_list(id).cloned().unwrap_or_default(),
                total_student_count: self.params.students.student_map.len(),
            })
            .collect();

        group_lists_vec.sort_by_key(|data| (data.group_list.params().name.clone(), data.id));

        crate::tools::factories::update_vec_deque(
            &mut self.group_list_entries,
            group_lists_vec.into_iter(),
            group_lists_display::EntryInput::UpdateData,
        );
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
            set_default_size: (460, 420),
            set_size_request: (360, 260),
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
                    pack_end = &gtk::Button {
                        set_label: "Fermer",
                        add_css_class: "suggested-action",
                        connect_clicked => DialogInput::Close,
                    },
                },
                #[wrap(Some)]
                set_content = &gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_vexpand: true,
                    set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),
                    gtk::Box {
                        set_hexpand: true,
                        set_orientation: gtk::Orientation::Vertical,
                        set_valign: gtk::Align::Start,
                        set_margin_top: 16,
                        set_margin_bottom: 20,
                        set_margin_start: 16,
                        set_margin_end: 16,
                        #[local_ref]
                        list_box -> gtk::ListBox {
                            set_hexpand: true,
                            add_css_class: "boxed-list",
                            set_selection_mode: gtk::SelectionMode::None,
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
        let group_list_entries = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.input_sender(), |msg| match msg {
                group_lists_display::EntryOutput::EditGroupList(id) => {
                    DialogInput::EditGroupList(id)
                }
            });

        let group_list_dialog = group_list_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                group_list_dialog::DialogOutput::Accepted(collo_group_list) => {
                    DialogInput::GroupListAccepted(collo_group_list)
                }
                group_list_dialog::DialogOutput::PresentParent => DialogInput::PresentSelf,
            });

        let model = Dialog {
            hidden: true,
            move_front: false,
            params: Parameters::default(),
            colloscope: Colloscope::default(),
            group_list_entries,
            group_list_dialog,
            edited_group_list: None,
        };

        let list_box = model.group_list_entries.widget();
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
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
            DialogInput::Update(params, colloscope) => {
                self.params = params;
                self.colloscope = colloscope;
                self.update_group_list_entries();
                if !self.has_auto_group_lists() && !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
            DialogInput::EditGroupList(group_list_id) => {
                let Some(group_list) = self
                    .params
                    .group_lists
                    .group_list_map
                    .get(&group_list_id)
                    .cloned()
                else {
                    return;
                };
                self.edited_group_list = Some(group_list_id);
                self.group_list_dialog
                    .sender()
                    .send(group_list_dialog::DialogInput::Show(
                        self.params.students.clone(),
                        group_list,
                        self.colloscope
                            .group_list(group_list_id)
                            .cloned()
                            .unwrap_or_default(),
                    ))
                    .unwrap();
            }
            DialogInput::GroupListAccepted(groups_for_students) => {
                let Some(group_list_id) = self.edited_group_list.take() else {
                    return;
                };
                sender
                    .output(DialogOutput::UpdateGroupList(
                        group_list_id,
                        groups_for_students,
                    ))
                    .unwrap();
            }
            DialogInput::EraseGroupListsClicked => {
                sender.output(DialogOutput::EraseGroupLists).unwrap();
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
