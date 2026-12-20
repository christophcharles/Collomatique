use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent};
use relm4::{adw, gtk};

#[derive(Debug)]
pub struct EntryData {
    pub id: collomatique_state_colloscopes::GroupListId,
    pub group_list: collomatique_state_colloscopes::group_lists::GroupList,
}

pub struct Entry {
    data: EntryData,
}

#[derive(Debug)]
pub enum EntryInput {
    UpdateData(EntryData),

    EditClicked,
    DuplicateClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum EntryOutput {
    EditGroupList(collomatique_state_colloscopes::GroupListId),
    DuplicateGroupList(collomatique_state_colloscopes::GroupListId),
    DeleteGroupList(collomatique_state_colloscopes::GroupListId),
}

impl Entry {
    fn generate_list_name(&self) -> &str {
        &self.data.group_list.params().name
    }

    fn generate_subtitle(&self) -> String {
        let group_count = self.data.group_list.params().group_names.len();
        let group_word = if group_count <= 1 {
            "groupe"
        } else {
            "groupes"
        };
        let group_part = format!("{group_count} {group_word}");

        let range = &self.data.group_list.params().students_per_group;
        let size_part = if range.start() == range.end() {
            let n = range.start().get();
            let student_word = if n <= 1 { "élève" } else { "élèves" };
            format!("{n} {student_word} par groupe")
        } else {
            format!("{} à {} élèves par groupe", range.start(), range.end())
        };

        let filling_part = if self.data.group_list.is_prefilled() {
            "préremplie"
        } else {
            "remplissage automatique"
        };

        format!("{group_part} · {size_part} · {filling_part}")
    }

    fn generate_tooltip(&self) -> String {
        format!(
            "{}\n{}",
            self.generate_list_name(),
            self.generate_subtitle()
        )
    }
}

#[relm4::factory(pub)]
impl FactoryComponent for Entry {
    type Init = EntryData;
    type Input = EntryInput;
    type Output = EntryOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::ListBox;

    view! {
        #[root]
        adw::ActionRow {
            set_use_markup: false,
            set_activatable: false,
            set_title_lines: 1,
            set_subtitle_lines: 1,
            #[watch]
            set_title: self.generate_list_name(),
            #[watch]
            set_subtitle: &self.generate_subtitle(),
            #[watch]
            set_tooltip_text: Some(&self.generate_tooltip()),

            add_suffix = &gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 2,
                set_valign: gtk::Align::Center,

                gtk::Button {
                    set_icon_name: "document-edit-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    connect_clicked => EntryInput::EditClicked,
                    set_tooltip_text: Some("Modifier la liste"),
                },
                gtk::Button {
                    set_icon_name: "edit-copy-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    connect_clicked => EntryInput::DuplicateClicked,
                    set_tooltip_text: Some("Dupliquer la liste"),
                },
                gtk::Button {
                    set_icon_name: "user-trash-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    connect_clicked => EntryInput::DeleteClicked,
                    set_tooltip_text: Some("Supprimer la liste"),
                },
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self { data }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let widgets = view_output!();

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            EntryInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            EntryInput::EditClicked => {
                sender
                    .output(EntryOutput::EditGroupList(self.data.id))
                    .unwrap();
            }
            EntryInput::DuplicateClicked => {
                sender
                    .output(EntryOutput::DuplicateGroupList(self.data.id))
                    .unwrap();
            }
            EntryInput::DeleteClicked => {
                sender
                    .output(EntryOutput::DeleteGroupList(self.data.id))
                    .unwrap();
            }
        }
    }
}
