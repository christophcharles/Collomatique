use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentParts, ComponentSender, adw, gtk};

pub trait Identifier:
    Clone + std::fmt::Debug + PartialEq + Eq + PartialOrd + Ord + Send + Sync + 'static
{
}

impl<T: Clone + std::fmt::Debug + PartialEq + Eq + PartialOrd + Ord + Send + Sync + 'static>
    Identifier for T
{
}

#[derive(Debug, Clone)]
pub struct ContactInfo<Id: Identifier> {
    pub id: Id,
    pub contact: collomatique_state_colloscopes::PersonWithContact,
    pub extra: String,
}

impl<Id: Identifier> std::cmp::PartialOrd for ContactInfo<Id> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl<Id: Identifier> std::cmp::Ord for ContactInfo<Id> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let surname_cmp = self.contact.surname.cmp(&other.contact.surname);

        if surname_cmp != std::cmp::Ordering::Equal {
            return surname_cmp;
        }

        let firstname_cmp = self.contact.firstname.cmp(&other.contact.firstname);

        if firstname_cmp != std::cmp::Ordering::Equal {
            return firstname_cmp;
        }

        self.id.cmp(&other.id)
    }
}

impl<Id: Identifier> std::cmp::PartialEq for ContactInfo<Id> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == std::cmp::Ordering::Equal
    }
}

impl<Id: Identifier> std::cmp::Eq for ContactInfo<Id> {}

#[derive(Debug)]
pub enum WidgetInput<Id: Identifier> {
    UpdateList(Vec<ContactInfo<Id>>),
}

#[derive(Debug)]
pub enum WidgetOutput<Id: Identifier> {
    EditContact(Id),
    DeleteContact(Id),
}

pub struct Widget<Id: Identifier> {
    current_list: Vec<ContactInfo<Id>>,
    entries: FactoryVecDeque<Entry<Id>>,
}

#[relm4::component(pub)]
impl<Id: Identifier> Component for Widget<Id> {
    type Input = WidgetInput<Id>;
    type Output = WidgetOutput<Id>;
    type Init = ();
    type CommandOutput = ();

    view! {
        #[root]
        gtk::Box {
            #[watch]
            set_visible: !model.current_list.is_empty(),
            #[local_ref]
            entries_widget -> gtk::ListBox {
                set_hexpand: true,
                add_css_class: "boxed-list",
                set_selection_mode: gtk::SelectionMode::None,
            },
        }

    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let entries = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.output_sender(), |msg| match msg {
                EntryOutput::EditContact(id) => WidgetOutput::EditContact(id),
                EntryOutput::DeleteContact(id) => WidgetOutput::DeleteContact(id),
            });
        let model = Widget {
            current_list: vec![],
            entries,
        };

        let entries_widget = model.entries.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, _sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            WidgetInput::UpdateList(new_list) => {
                self.current_list = new_list;
                crate::tools::factories::update_vec_deque(
                    &mut self.entries,
                    self.current_list.iter().cloned(),
                    |data| EntryInput::UpdateData(data),
                );
            }
        }
    }
}

pub struct Entry<Id: Identifier> {
    data: ContactInfo<Id>,
}

#[derive(Debug)]
pub enum EntryInput<Id: Identifier> {
    UpdateData(ContactInfo<Id>),

    EditClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum EntryOutput<Id: Identifier> {
    EditContact(Id),
    DeleteContact(Id),
}

impl<Id: Identifier> Entry<Id> {
    fn generate_name_text(&self) -> String {
        format!(
            "{} {}",
            self.data.contact.firstname, self.data.contact.surname,
        )
    }

    fn generate_contact_subtitle(&self) -> String {
        match (&self.data.contact.tel, &self.data.contact.email) {
            (Some(tel), Some(email)) => format!("{} · {}", tel.as_str(), email.as_str()),
            (Some(tel), None) => tel.as_str().to_string(),
            (None, Some(email)) => email.as_str().to_string(),
            (None, None) => String::from("Aucune coordonnée"),
        }
    }

    fn generate_row_tooltip(&self) -> String {
        let mut lines = vec![self.generate_name_text()];
        if let Some(tel) = &self.data.contact.tel {
            lines.push(format!("Téléphone : {}", tel.as_str()));
        }
        if let Some(email) = &self.data.contact.email {
            lines.push(format!("E-mail : {}", email.as_str()));
        }
        if !self.data.extra.is_empty() {
            lines.push(self.data.extra.clone());
        }
        lines.join("\n")
    }
}

#[relm4::factory(pub)]
impl<Id: Identifier> FactoryComponent for Entry<Id> {
    type Init = ContactInfo<Id>;
    type Input = EntryInput<Id>;
    type Output = EntryOutput<Id>;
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
            set_title: &self.generate_name_text(),
            #[watch]
            set_subtitle: &self.generate_contact_subtitle(),
            #[watch]
            set_tooltip_text: Some(&self.generate_row_tooltip()),

            add_suffix = &gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 4,
                set_valign: gtk::Align::Center,

                gtk::Label {
                    add_css_class: "dimmed",
                    add_css_class: "caption",
                    set_use_markup: false,
                    set_halign: gtk::Align::End,
                    set_valign: gtk::Align::Center,
                    set_margin_end: 6,
                    set_ellipsize: pango::EllipsizeMode::End,
                    set_max_width_chars: 30,
                    #[watch]
                    set_visible: !self.data.extra.is_empty(),
                    #[watch]
                    set_label: &self.data.extra,
                    #[watch]
                    set_tooltip_text: Some(&self.data.extra),
                },

                gtk::Button {
                    set_icon_name: "document-edit-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    set_tooltip_text: Some("Modifier le contact"),
                    connect_clicked => EntryInput::EditClicked,
                },

                gtk::Button {
                    set_icon_name: "user-trash-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    set_tooltip_text: Some("Supprimer le contact"),
                    connect_clicked => EntryInput::DeleteClicked,
                },
            },
        },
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
                    .output(EntryOutput::EditContact(self.data.id.clone()))
                    .unwrap();
            }
            EntryInput::DeleteClicked => {
                sender
                    .output(EntryOutput::DeleteContact(self.data.id.clone()))
                    .unwrap();
            }
        }
    }
}
