use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::prelude::{ButtonExt, ListBoxRowExt, WidgetExt};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent};
use relm4::{adw, gtk};

#[derive(Debug)]
pub struct EntryData {
    pub id: collomatique_state_colloscopes::GroupListId,
    pub group_list: collomatique_state_colloscopes::group_lists::GroupList,
    pub groups_for_students:
        std::collections::BTreeMap<collomatique_state_colloscopes::StudentId, u32>,
    pub total_student_count: usize,
}

pub struct Entry {
    data: EntryData,
    remaining_student_count: usize,
}

#[derive(Debug)]
pub enum EntryInput {
    UpdateData(EntryData),

    EditClicked,
}

#[derive(Debug)]
pub enum EntryOutput {
    EditGroupList(collomatique_state_colloscopes::GroupListId),
}

impl Entry {
    fn generate_list_name(&self) -> String {
        self.data.group_list.params().name.clone()
    }

    fn generate_remaining_student_text(&self) -> String {
        match self.remaining_student_count {
            0 => "Liste complète".into(),
            1 => "1 élève sans groupe".into(),
            _ => format!("{} élèves sans groupe", self.remaining_student_count),
        }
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
            set_activatable: false,
            set_use_markup: false,
            set_title_lines: 1,
            #[watch]
            set_title: &self.generate_list_name(),
            #[watch]
            set_tooltip_text: Some(&self.generate_list_name()),
            #[watch]
            set_subtitle: &self.generate_remaining_student_text(),

            add_suffix = &gtk::Button {
                set_icon_name: "document-edit-symbolic",
                add_css_class: "flat",
                add_css_class: "circular",
                set_valign: gtk::Align::Center,
                set_tooltip_text: Some("Modifier la répartition des groupes"),
                connect_clicked => EntryInput::EditClicked,
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        let mut model = Self {
            data,
            remaining_student_count: 0,
        };

        model.update_remaining_student_count();

        model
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
                self.update_remaining_student_count();
            }
            EntryInput::EditClicked => {
                sender
                    .output(EntryOutput::EditGroupList(self.data.id))
                    .unwrap();
            }
        }
    }
}

impl Entry {
    fn update_remaining_student_count(&mut self) {
        self.remaining_student_count = self.data.total_student_count
            - self.data.group_list.filling().excluded_students().len()
            - self.data.groups_for_students.len();
    }
}
