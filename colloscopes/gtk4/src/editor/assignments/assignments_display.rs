use std::collections::{BTreeMap, BTreeSet};

use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, CheckButtonExt, ObjectExt, OrientableExt, WidgetExt};
use libadwaita::glib::SignalHandlerId;
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use crate::tools::dynamic_column_view::{DynamicColumnView, LabelColumn, RelmColumn};

#[derive(Debug, Clone)]
pub struct PeriodDisplayData {
    pub period_id: collomatique_state_colloscopes::PeriodId,
    /// The period as [collomatique_ui_text::rendering::render_period] names it.
    pub title: String,
    pub has_previous_period: bool,
    pub copy_previous_tooltip: Option<String>,
    pub filtered_subjects: Vec<(
        collomatique_state_colloscopes::SubjectId,
        collomatique_state_colloscopes::subjects::Subject,
    )>,
    pub filtered_students: Vec<(
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::students::Student,
    )>,
    pub period_assignments: std::collections::BTreeMap<
        collomatique_state_colloscopes::SubjectId,
        std::collections::BTreeSet<collomatique_state_colloscopes::StudentId>,
    >,
}

pub struct PeriodDisplay {
    data: Option<PeriodDisplayData>,
    subjects_dropdown: Controller<crate::widgets::droplist::Widget>,
    current_subject: Option<collomatique_state_colloscopes::SubjectId>,
    column_view: DynamicColumnView<StudentItem, gtk::SingleSelection>,
    current_items: Vec<StudentItemData>,
}

#[derive(Debug, Clone)]
pub enum PeriodDisplayInput {
    UpdateData(Option<PeriodDisplayData>),
    UpdateStatus(
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::SubjectId,
        bool,
    ),
    SubjectDropdownChanged(Option<usize>),
    AssignAll,
    UnassignAll,
    CopyPreviousPeriod,
}

#[derive(Debug, Clone)]
pub enum PeriodDisplayOutput {
    UpdateStatus(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::SubjectId,
        bool,
    ),
    UpdateStatusAll(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::SubjectId,
        bool,
    ),
    CopyPreviousPeriod(collomatique_state_colloscopes::PeriodId),
}

impl PeriodDisplay {
    fn generate_title_text(&self) -> String {
        match &self.data {
            Some(data) => format!("Période {}", data.title),
            None => String::new(),
        }
    }

    fn has_previous_period(&self) -> bool {
        self.data.as_ref().is_some_and(|d| d.has_previous_period)
    }

    fn copy_previous_tooltip(&self) -> Option<&str> {
        self.data
            .as_ref()
            .and_then(|d| d.copy_previous_tooltip.as_deref())
    }

    fn has_matrix_data(&self) -> bool {
        self.data
            .as_ref()
            .is_some_and(|d| !d.filtered_students.is_empty() && !d.filtered_subjects.is_empty())
    }

    fn generate_summary_text(&self) -> String {
        let Some(data) = &self.data else {
            return String::new();
        };
        let student_count = data.filtered_students.len();
        let subject_count = data.filtered_subjects.len();
        let student_part = if student_count == 0 {
            String::from("Aucun élève")
        } else if student_count == 1 {
            String::from("1 élève")
        } else {
            format!("{student_count} élèves")
        };
        let subject_part = if subject_count == 0 {
            String::from("aucune matière")
        } else if subject_count == 1 {
            String::from("1 matière")
        } else {
            format!("{subject_count} matières")
        };
        if student_count == 0 || subject_count == 0 {
            return format!("{student_part} · {subject_part}");
        }
        let assignment_count: usize = data.period_assignments.values().map(BTreeSet::len).sum();
        let assignment_part = if assignment_count == 0 {
            String::from("aucune inscription")
        } else if assignment_count == 1 {
            String::from("1 inscription")
        } else {
            format!("{assignment_count} inscriptions")
        };
        format!("{student_part} · {subject_part} · {assignment_part}")
    }

    fn empty_state_text(&self) -> &'static str {
        let Some(data) = &self.data else {
            return "";
        };
        match (
            data.filtered_students.is_empty(),
            data.filtered_subjects.is_empty(),
        ) {
            (true, true) => "Aucun élève ni aucune matière sur cette période.",
            (true, false) => "Aucun élève présent sur cette période.",
            (false, true) => "Aucune matière active sur cette période.",
            (false, false) => "",
        }
    }

    fn assign_all_tooltip(&self) -> &'static str {
        if self.current_subject.is_some() {
            "Inscrire tous les élèves de la période dans la matière sélectionnée"
        } else {
            "Sélectionnez d'abord une matière dans la liste déroulante"
        }
    }

    fn unassign_all_tooltip(&self) -> &'static str {
        if self.current_subject.is_some() {
            "Désinscrire tous les élèves de la période de la matière sélectionnée"
        } else {
            "Sélectionnez d'abord une matière dans la liste déroulante"
        }
    }
}

#[relm4::component(pub)]
impl Component for PeriodDisplay {
    type Init = ();
    type Input = PeriodDisplayInput;
    type Output = PeriodDisplayOutput;
    type CommandOutput = ();

    view! {
        #[root]
        gtk::Box {
            set_hexpand: true,
            set_vexpand: true,
            set_orientation: gtk::Orientation::Vertical,
            set_spacing: 8,

            // Period header (title + summary on the left, Copy previous on the right)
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
                        add_css_class: "heading",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        #[watch]
                        set_label: &model.generate_title_text(),
                        #[watch]
                        set_tooltip_text: Some(&model.generate_title_text()),
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        #[watch]
                        set_label: &model.generate_summary_text(),
                    },
                },

                gtk::Button {
                    add_css_class: "flat",
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_visible: model.has_previous_period(),
                    #[watch]
                    set_tooltip_text: model.copy_previous_tooltip(),
                    connect_clicked => PeriodDisplayInput::CopyPreviousPeriod,
                    adw::ButtonContent {
                        set_icon_name: "edit-copy-symbolic",
                        set_label: "Copier la période précédente",
                    },
                },
            },

            // Empty period card (no students or no subjects)
            gtk::Box {
                add_css_class: "card",
                set_orientation: gtk::Orientation::Vertical,
                set_halign: gtk::Align::Fill,
                set_valign: gtk::Align::Start,
                #[watch]
                set_visible: !model.has_matrix_data(),

                gtk::Label {
                    add_css_class: "dimmed",
                    set_use_markup: false,
                    set_halign: gtk::Align::Center,
                    set_justify: gtk::Justification::Center,
                    set_wrap: true,
                    set_margin_top: 16,
                    set_margin_bottom: 16,
                    set_margin_start: 16,
                    set_margin_end: 16,
                    #[watch]
                    set_label: model.empty_state_text(),
                },
            },

            // Assignments matrix card (bulk actions toolbar + full-height column view)
            gtk::Box {
                add_css_class: "card",
                set_overflow: gtk::Overflow::Hidden,
                set_hexpand: true,
                set_vexpand: true,
                set_orientation: gtk::Orientation::Vertical,
                #[watch]
                set_visible: model.has_matrix_data(),

                gtk::Box {
                    set_hexpand: true,
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 8,
                    set_margin_top: 10,
                    set_margin_bottom: 10,
                    set_margin_start: 12,
                    set_margin_end: 12,
                    set_valign: gtk::Align::Center,

                    gtk::Label {
                        add_css_class: "dimmed",
                        set_use_markup: false,
                        set_valign: gtk::Align::Center,
                        set_label: "Inscription groupée :",
                    },

                    gtk::Box {
                        set_valign: gtk::Align::Center,
                        set_tooltip_text: Some("Choisir la matière concernée par l'action groupée"),
                        append: model.subjects_dropdown.widget(),
                    },

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 6,
                        set_valign: gtk::Align::Center,

                        gtk::Button {
                            set_valign: gtk::Align::Center,
                            set_label: "Tout inscrire",
                            #[watch]
                            set_sensitive: model.current_subject.is_some(),
                            #[watch]
                            set_tooltip_text: Some(model.assign_all_tooltip()),
                            connect_clicked => PeriodDisplayInput::AssignAll,
                        },

                        gtk::Button {
                            set_valign: gtk::Align::Center,
                            set_label: "Tout désinscrire",
                            #[watch]
                            set_sensitive: model.current_subject.is_some(),
                            #[watch]
                            set_tooltip_text: Some(model.unassign_all_tooltip()),
                            connect_clicked => PeriodDisplayInput::UnassignAll,
                        },
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_vexpand: true,
                    set_policy: (gtk::PolicyType::Automatic, gtk::PolicyType::Automatic),
                    #[local_ref]
                    column_view_widget -> gtk::ColumnView {
                        add_css_class: "data-table",
                        set_show_column_separators: true,
                        set_show_row_separators: true,
                    },
                },
            },
        },
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let subjects_dropdown = crate::widgets::droplist::Widget::builder()
            .launch(crate::widgets::droplist::WidgetParams {
                initial_list: vec![],
                initial_selected: None,
                enable_search: false,
                width_request: 160,
            })
            .forward(sender.input_sender(), |msg| match msg {
                crate::widgets::droplist::WidgetOutput::SelectionChanged(num) => {
                    PeriodDisplayInput::SubjectDropdownChanged(num)
                }
            });

        let column_view = DynamicColumnView::new();

        let model = Self {
            data: None,
            column_view,
            current_items: vec![],
            subjects_dropdown,
            current_subject: None,
        };

        let column_view_widget = &model.column_view.view;
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match msg {
            PeriodDisplayInput::UpdateData(new_data) => {
                let old_subjects = self.data.as_ref().map(|d| d.filtered_subjects.as_slice());
                let new_subjects = new_data.as_ref().map(|d| d.filtered_subjects.as_slice());
                let should_rebuild_columns = old_subjects != new_subjects;

                self.data = new_data;
                if should_rebuild_columns {
                    self.rebuild_columns();
                    self.update_subjects_dropdown();
                }
                self.update_view_wrapper(sender);
            }
            PeriodDisplayInput::UpdateStatus(student_id, subject_id, new_status) => {
                let Some(data) = &self.data else {
                    return;
                };
                // A subject with nobody assigned has no row in the (sparse)
                // per-period map; an absent row simply means "not assigned".
                let current_status = data
                    .period_assignments
                    .get(&subject_id)
                    .is_some_and(|students| students.contains(&student_id));

                if current_status == new_status {
                    return;
                }

                if let Some(idx) = self
                    .current_items
                    .iter()
                    .position(|x| x.student_id == student_id)
                {
                    if new_status {
                        self.current_items[idx].assigned_subjects.insert(subject_id);
                    } else {
                        self.current_items[idx]
                            .assigned_subjects
                            .remove(&subject_id);
                    }
                    if let Some(item) = self.column_view.get(idx as u32) {
                        let mut item = item.borrow_mut();
                        if new_status {
                            item.data.assigned_subjects.insert(subject_id);
                        } else {
                            item.data.assigned_subjects.remove(&subject_id);
                        }
                    }
                }

                sender
                    .output(PeriodDisplayOutput::UpdateStatus(
                        data.period_id,
                        student_id,
                        subject_id,
                        new_status,
                    ))
                    .unwrap();
            }
            PeriodDisplayInput::SubjectDropdownChanged(num) => {
                self.current_subject = self
                    .data
                    .as_ref()
                    .and_then(|d| num.and_then(|x| d.filtered_subjects.get(x).map(|(id, _)| *id)));
            }
            PeriodDisplayInput::AssignAll => {
                let Some(data) = &self.data else {
                    return;
                };
                let Some(subject_id) = self.current_subject else {
                    return;
                };

                sender
                    .output(PeriodDisplayOutput::UpdateStatusAll(
                        data.period_id,
                        subject_id,
                        true,
                    ))
                    .unwrap();
            }
            PeriodDisplayInput::UnassignAll => {
                let Some(data) = &self.data else {
                    return;
                };
                let Some(subject_id) = self.current_subject else {
                    return;
                };

                sender
                    .output(PeriodDisplayOutput::UpdateStatusAll(
                        data.period_id,
                        subject_id,
                        false,
                    ))
                    .unwrap();
            }
            PeriodDisplayInput::CopyPreviousPeriod => {
                let Some(data) = &self.data else {
                    return;
                };
                if !data.has_previous_period {
                    return;
                }
                sender
                    .output(PeriodDisplayOutput::CopyPreviousPeriod(data.period_id))
                    .unwrap();
            }
        }
    }
}

impl PeriodDisplay {
    fn rebuild_columns(&mut self) {
        self.column_view.clear_columns();
        let Some(data) = &self.data else {
            return;
        };
        self.column_view.append_column(SurnameColumn {});
        self.column_view.append_column(FirstnameColumn {});
        for (subject_id, subject) in &data.filtered_subjects {
            self.column_view.append_column(SubjectColumn {
                subject_id: *subject_id,
                subject_name: subject.parameters.name.clone(),
            });
        }
    }

    fn find_subject_pos(&self, id: collomatique_state_colloscopes::SubjectId) -> Option<usize> {
        let data = self.data.as_ref()?;
        data.filtered_subjects
            .iter()
            .position(|(subject_id, _)| *subject_id == id)
    }

    fn update_subjects_dropdown(&mut self) {
        let list: Vec<String> = self
            .data
            .as_ref()
            .map(|d| {
                d.filtered_subjects
                    .iter()
                    .map(|(_id, subject)| subject.parameters.name.clone())
                    .collect()
            })
            .unwrap_or_default();

        let num = self
            .current_subject
            .and_then(|id| self.find_subject_pos(id));
        if num.is_none() {
            self.current_subject = None;
        }

        self.subjects_dropdown
            .sender()
            .send(crate::widgets::droplist::WidgetInput::UpdateList(list, num))
            .unwrap();
    }

    fn update_view_wrapper(&mut self, sender: ComponentSender<Self>) {
        let new_items: Vec<_> = match &self.data {
            Some(data) => data
                .filtered_students
                .iter()
                .map(|(student_id, student)| StudentItemData {
                    student_id: *student_id,
                    surname: student.desc.surname.clone(),
                    firstname: student.desc.firstname.clone(),
                    assigned_subjects: data
                        .period_assignments
                        .iter()
                        .filter_map(|(subject_id, assigned_students)| {
                            if assigned_students.contains(student_id) {
                                Some(*subject_id)
                            } else {
                                None
                            }
                        })
                        .collect(),
                })
                .collect(),
            None => Vec::new(),
        };

        let Some((first_modified, to_remove_count, to_add_count)) =
            crate::tools::dynamic_column_view::compute_update_data(&self.current_items, &new_items)
        else {
            return;
        };

        self.column_view.splice(
            first_modified as u32,
            to_remove_count as u32,
            new_items
                .clone()
                .into_iter()
                .skip(first_modified)
                .take(to_add_count)
                .map(|data| StudentItem {
                    data,
                    sender: sender.clone(),
                    handler_ids: BTreeMap::new(),
                }),
        );
        self.current_items = new_items;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StudentItemData {
    student_id: collomatique_state_colloscopes::StudentId,
    surname: String,
    firstname: String,
    assigned_subjects: BTreeSet<collomatique_state_colloscopes::SubjectId>,
}

struct StudentItem {
    data: StudentItemData,
    sender: ComponentSender<PeriodDisplay>,
    handler_ids: BTreeMap<collomatique_state_colloscopes::SubjectId, SignalHandlerId>,
}

#[derive(Debug, Clone)]
struct FirstnameColumn {}

impl LabelColumn for FirstnameColumn {
    type Item = StudentItem;
    type Value = String;

    fn column_name(&self) -> String {
        "Prénom".into()
    }
    fn sort_enabled(&self) -> bool {
        true
    }
    fn resize_enabled(&self) -> bool {
        true
    }

    fn get_cell_value(&self, item: &Self::Item) -> Self::Value {
        item.data.firstname.clone()
    }
}

#[derive(Debug, Clone)]
struct SurnameColumn {}

impl LabelColumn for SurnameColumn {
    type Item = StudentItem;
    type Value = String;

    fn column_name(&self) -> String {
        "Nom".into()
    }
    fn sort_enabled(&self) -> bool {
        true
    }
    fn resize_enabled(&self) -> bool {
        true
    }

    fn get_cell_value(&self, item: &Self::Item) -> Self::Value {
        item.data.surname.clone()
    }
}

#[derive(Debug, Clone)]
struct SubjectColumn {
    subject_id: collomatique_state_colloscopes::SubjectId,
    subject_name: String,
}

impl RelmColumn for SubjectColumn {
    type Root = gtk::CheckButton;
    type Widgets = ();
    type Item = StudentItem;

    fn column_name(&self) -> String {
        self.subject_name.clone()
    }

    fn resize_enabled(&self) -> bool {
        true
    }

    fn setup(&self, _item: &gtk::ListItem) -> (Self::Root, Self::Widgets) {
        let root = gtk::CheckButton::new();
        root.set_halign(gtk::Align::Center);
        root.set_valign(gtk::Align::Center);

        (root, ())
    }

    fn bind(&self, item: &mut Self::Item, _: &mut Self::Widgets, root: &mut Self::Root) {
        if let Some(old_id) = item.handler_ids.remove(&self.subject_id) {
            root.disconnect(old_id);
        }

        root.set_active(item.data.assigned_subjects.contains(&self.subject_id));
        root.set_tooltip_text(Some(&format!(
            "{} {} · {}",
            item.data.firstname, item.data.surname, self.subject_name
        )));

        let sender = item.sender.clone();
        let student_id = item.data.student_id;
        let subject_id = self.subject_id;
        item.handler_ids.insert(
            subject_id,
            root.connect_active_notify(move |widget| {
                let status = widget.is_active();
                sender.input(PeriodDisplayInput::UpdateStatus(
                    student_id, subject_id, status,
                ));
            }),
        );
    }

    fn unbind(&self, item: &mut Self::Item, _widgets: &mut Self::Widgets, root: &mut Self::Root) {
        if let Some(id) = item.handler_ids.remove(&self.subject_id) {
            root.disconnect(id);
        }
    }
}
