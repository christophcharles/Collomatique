use std::collections::BTreeMap;

use adw::prelude::{ComboRowExt, PreferencesGroupExt, PreferencesRowExt};
use gtk::prelude::{AdjustmentExt, BoxExt, ButtonExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{ComponentParts, ComponentSender, SimpleComponent};
use relm4::{adw, gtk};

use super::exceptions_display::{
    StudentIncompatItem, StudentPeriodRowData, StudentSubjectIncompats, dropdown_entries,
    dropdown_index_to_override, incompat_column_title, override_to_dropdown_index,
};

#[derive(Debug, Clone)]
pub struct DialogShowData {
    pub period_id: collomatique_state_colloscopes::PeriodId,
    pub period_number: usize,
    pub student: StudentPeriodRowData,
}

#[derive(Debug)]
pub enum DialogInput {
    Show(DialogShowData),
    Cancel,
    Accept,
    UpdateOverride(
        collomatique_state_colloscopes::IncompatId,
        Option<collomatique_state_colloscopes::IncompatLevel>,
    ),
}

#[derive(Debug)]
pub enum DialogOutput {
    Accepted {
        period_id: collomatique_state_colloscopes::PeriodId,
        student_id: collomatique_state_colloscopes::StudentId,
        changes: Vec<(
            collomatique_state_colloscopes::IncompatId,
            Option<collomatique_state_colloscopes::IncompatLevel>,
        )>,
    },
    /// The dialog just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    should_redraw: bool,
    period_id: Option<collomatique_state_colloscopes::PeriodId>,
    student_id: Option<collomatique_state_colloscopes::StudentId>,
    subtitle: String,
    initial_overrides: BTreeMap<
        collomatique_state_colloscopes::IncompatId,
        Option<collomatique_state_colloscopes::IncompatLevel>,
    >,
    current_overrides: BTreeMap<
        collomatique_state_colloscopes::IncompatId,
        Option<collomatique_state_colloscopes::IncompatLevel>,
    >,
    subject_groups: FactoryVecDeque<SubjectGroup>,
}

#[relm4::component(pub)]
impl SimpleComponent for Dialog {
    type Init = ();
    type Input = DialogInput;
    type Output = DialogOutput;

    view! {
        #[root]
        root_window = adw::Window {
            set_modal: true,
            set_resizable: true,
            #[watch]
            set_visible: !model.hidden,
            set_title: Some("Exceptions aux incompatibilités"),
            set_default_size: (520, 460),

            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,

                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        set_title: "Exceptions aux incompatibilités",
                        #[watch]
                        set_subtitle: &model.subtitle,
                    },

                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => DialogInput::Cancel,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Valider",
                        add_css_class: "suggested-action",
                        connect_clicked => DialogInput::Accept,
                    },
                },

                #[name(scrolled_window)]
                #[wrap(Some)]
                set_content = &gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),

                    #[local_ref]
                    subject_groups_widget -> gtk::Box {
                        set_hexpand: true,
                        set_orientation: gtk::Orientation::Vertical,
                        set_margin_top: 16,
                        set_margin_bottom: 20,
                        set_margin_start: 16,
                        set_margin_end: 16,
                        set_spacing: 18,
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
        let subject_groups = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                IncompatRowOutput::UpdateOverride(incompat_id, level) => {
                    DialogInput::UpdateOverride(incompat_id, level)
                }
            });

        let model = Dialog {
            hidden: true,
            move_front: false,
            should_redraw: false,
            period_id: None,
            student_id: None,
            subtitle: String::new(),
            initial_overrides: BTreeMap::new(),
            current_overrides: BTreeMap::new(),
            subject_groups,
        };

        let subject_groups_widget = model.subject_groups.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.should_redraw = false;
        self.move_front = false;
        match msg {
            DialogInput::Show(data) => {
                self.hidden = false;
                self.move_front = true;
                self.should_redraw = true;
                self.period_id = Some(data.period_id);
                self.student_id = Some(data.student.student_id);
                self.subtitle = format!(
                    "{} · Période {}",
                    data.student.full_name(),
                    data.period_number
                );

                self.initial_overrides.clear();
                for subject in &data.student.subjects {
                    for item in &subject.incompats {
                        self.initial_overrides
                            .insert(item.incompat_id, item.override_level);
                    }
                }
                self.current_overrides = self.initial_overrides.clone();

                let mut guard = self.subject_groups.guard();
                guard.clear();
                for subject in data.student.subjects {
                    guard.push_back(subject);
                }
            }
            DialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
            DialogInput::Accept => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    if let (Some(period_id), Some(student_id)) = (self.period_id, self.student_id) {
                        let changes: Vec<_> = self
                            .current_overrides
                            .iter()
                            .filter_map(|(&incompat_id, &new_level)| {
                                let old_level =
                                    self.initial_overrides.get(&incompat_id).copied().flatten();
                                (old_level != new_level).then_some((incompat_id, new_level))
                            })
                            .collect();
                        if !changes.is_empty() {
                            sender
                                .output(DialogOutput::Accepted {
                                    period_id,
                                    student_id,
                                    changes,
                                })
                                .unwrap();
                        }
                    }
                }
            }
            DialogInput::UpdateOverride(incompat_id, new_level) => {
                self.current_overrides.insert(incompat_id, new_level);
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
        if self.should_redraw {
            widgets.scrolled_window.vadjustment().set_value(0.);
        }
    }
}

struct IncompatRow {
    data: StudentIncompatItem,
}

#[derive(Debug)]
enum IncompatRowInput {
    SelectedChanged(u32),
}

#[derive(Debug)]
enum IncompatRowOutput {
    UpdateOverride(
        collomatique_state_colloscopes::IncompatId,
        Option<collomatique_state_colloscopes::IncompatLevel>,
    ),
}

impl IncompatRow {
    fn generate_model(&self) -> gtk::StringList {
        let entries = dropdown_entries(self.data.default_level);
        let refs: [&str; 4] = [
            entries[0].as_str(),
            entries[1].as_str(),
            entries[2].as_str(),
            entries[3].as_str(),
        ];
        gtk::StringList::new(&refs)
    }
}

#[relm4::factory]
impl FactoryComponent for IncompatRow {
    type Init = StudentIncompatItem;
    type Input = IncompatRowInput;
    type Output = IncompatRowOutput;
    type CommandOutput = ();
    type ParentWidget = adw::PreferencesGroup;

    view! {
        #[root]
        adw::ComboRow {
            set_use_markup: false,
            set_title: &incompat_column_title(&self.data.name),
            set_model: Some(&self.generate_model()),
            set_selected: override_to_dropdown_index(self.data.override_level),
            connect_selected_notify[sender] => move |widget| {
                sender.input(IncompatRowInput::SelectedChanged(widget.selected()));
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
            IncompatRowInput::SelectedChanged(selected) => {
                let Some(new_level) = dropdown_index_to_override(selected) else {
                    return;
                };
                if self.data.override_level == new_level {
                    return;
                }
                self.data.override_level = new_level;
                sender
                    .output(IncompatRowOutput::UpdateOverride(
                        self.data.incompat_id,
                        new_level,
                    ))
                    .unwrap();
            }
        }
    }
}

struct SubjectGroup {
    subject_name: String,
    incompat_rows: FactoryVecDeque<IncompatRow>,
}

#[relm4::factory]
impl FactoryComponent for SubjectGroup {
    type Init = StudentSubjectIncompats;
    type Input = IncompatRowOutput;
    type Output = IncompatRowOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_hexpand: true,
            set_orientation: gtk::Orientation::Vertical,

            #[local_ref]
            group_widget -> adw::PreferencesGroup {
                set_title: &self.subject_name,
                set_hexpand: true,
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, sender: FactorySender<Self>) -> Self {
        let mut incompat_rows = FactoryVecDeque::builder()
            .launch(adw::PreferencesGroup::default())
            .forward(sender.input_sender(), |msg| msg);

        {
            let mut guard = incompat_rows.guard();
            for item in data.incompats {
                guard.push_back(item);
            }
        }

        Self {
            subject_name: data.subject_name,
            incompat_rows,
        }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        _sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let group_widget = self.incompat_rows.widget();
        let widgets = view_output!();
        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        sender.output(msg).unwrap();
    }
}
