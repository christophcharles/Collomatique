use std::collections::BTreeMap;

use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, ObjectExt, OrientableExt, WidgetExt};
use libadwaita::glib::SignalHandlerId;
use relm4::FactorySender;
use relm4::factory::{FactoryVecDeque, FactoryView};
use relm4::prelude::{DynamicIndex, FactoryComponent};
use relm4::{adw, gtk};

use crate::tools::dynamic_column_view::{DynamicColumnView, LabelColumn, RelmColumn};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncompatColumnMeta {
    pub incompat_id: collomatique_state_colloscopes::IncompatId,
    pub name: String,
    pub default_level: collomatique_state_colloscopes::IncompatLevel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudentRowData {
    pub student_id: collomatique_state_colloscopes::StudentId,
    pub surname: String,
    pub firstname: String,
    pub overrides: BTreeMap<
        collomatique_state_colloscopes::IncompatId,
        collomatique_state_colloscopes::IncompatLevel,
    >,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectSectionData {
    pub period_id: collomatique_state_colloscopes::PeriodId,
    pub subject_id: collomatique_state_colloscopes::SubjectId,
    pub subject_name: String,
    pub incompats: Vec<IncompatColumnMeta>,
    pub students: Vec<StudentRowData>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeriodEmptyReason {
    NoSubjectsWithIncompats,
    NoEnrolledStudents,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodEntryData {
    pub period_id: collomatique_state_colloscopes::PeriodId,
    /// Zero-based position of this period in the document.
    pub period_index: usize,
    /// The period as [collomatique_ui_text::rendering::render_period] names it.
    pub title: String,
    pub subjects: Vec<SubjectSectionData>,
    pub empty_reason: Option<PeriodEmptyReason>,
}

pub(crate) fn override_to_dropdown_index(
    override_level: Option<collomatique_state_colloscopes::IncompatLevel>,
) -> u32 {
    match override_level {
        None => 0,
        Some(collomatique_state_colloscopes::IncompatLevel::Hard) => 1,
        Some(collomatique_state_colloscopes::IncompatLevel::Soft) => 2,
        Some(collomatique_state_colloscopes::IncompatLevel::NotEnforced) => 3,
    }
}

pub(crate) fn dropdown_index_to_override(
    selected: u32,
) -> Option<Option<collomatique_state_colloscopes::IncompatLevel>> {
    match selected {
        0 => Some(None),
        1 => Some(Some(collomatique_state_colloscopes::IncompatLevel::Hard)),
        2 => Some(Some(collomatique_state_colloscopes::IncompatLevel::Soft)),
        3 => Some(Some(
            collomatique_state_colloscopes::IncompatLevel::NotEnforced,
        )),
        _ => None,
    }
}

pub(crate) fn dropdown_entries(
    default_level: collomatique_state_colloscopes::IncompatLevel,
) -> [String; 4] {
    let effective = collomatique_ui_text::rendering::render_incompat_level(default_level);
    [
        format!("Par défaut ({effective})"),
        "Stricte".into(),
        "Souple".into(),
        "Non appliquée".into(),
    ]
}

pub(crate) fn incompat_column_title(name: &str) -> String {
    if name.is_empty() {
        "(Sans nom)".into()
    } else {
        name.to_string()
    }
}

pub struct PeriodEntry {
    data: PeriodEntryData,
    subject_factory: FactoryVecDeque<SubjectSection>,
    shown: bool,
}

#[derive(Debug, Clone)]
pub enum PeriodEntryInput {
    UpdateData(PeriodEntryData),
    SetStudentLevel(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::IncompatId,
        Option<collomatique_state_colloscopes::IncompatLevel>,
    ),
    CopyPreviousPeriod,
    ToggleShown,
}

#[derive(Debug, Clone)]
pub enum PeriodEntryOutput {
    SetStudentLevel(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::IncompatId,
        Option<collomatique_state_colloscopes::IncompatLevel>,
    ),
    CopyPreviousPeriod(collomatique_state_colloscopes::PeriodId),
}

impl PeriodEntry {
    fn generate_title_text(&self) -> String {
        format!("Période {}", self.data.title)
    }

    fn generate_summary_text(&self) -> String {
        if self.data.subjects.is_empty() {
            return match self.data.empty_reason {
                Some(PeriodEmptyReason::NoEnrolledStudents) => {
                    String::from("Aucun élève inscrit dans les matières concernées")
                }
                Some(PeriodEmptyReason::NoSubjectsWithIncompats) | None => {
                    String::from("Aucune matière concernée")
                }
            };
        }

        let subject_count = self.data.subjects.len();
        let subject_part = if subject_count == 1 {
            String::from("1 matière concernée")
        } else {
            format!("{subject_count} matières concernées")
        };

        let override_count: usize = self
            .data
            .subjects
            .iter()
            .flat_map(|subject| subject.students.iter())
            .map(|student| student.overrides.len())
            .sum();
        let override_part = if override_count == 0 {
            String::from("aucune exception personnalisée")
        } else if override_count == 1 {
            String::from("1 exception personnalisée")
        } else {
            format!("{override_count} exceptions personnalisées")
        };

        format!("{subject_part} · {override_part}")
    }

    fn empty_state_text(&self) -> &'static str {
        match self.data.empty_reason {
            Some(PeriodEmptyReason::NoEnrolledStudents) => {
                "Aucun élève inscrit dans les matières concernées sur cette période."
            }
            Some(PeriodEmptyReason::NoSubjectsWithIncompats) | None => {
                "Aucune matière avec incompatibilité horaire sur cette période."
            }
        }
    }
}

#[relm4::factory(pub)]
impl FactoryComponent for PeriodEntry {
    type Init = PeriodEntryData;
    type Input = PeriodEntryInput;
    type Output = PeriodEntryOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_hexpand: true,
            set_orientation: gtk::Orientation::Vertical,
            set_spacing: 8,

            // Period header
            gtk::Box {
                set_hexpand: true,
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 8,
                set_valign: gtk::Align::Center,

                gtk::Button {
                    #[watch]
                    set_icon_name: if self.shown {
                        "go-up-symbolic"
                    } else {
                        "go-down-symbolic"
                    },
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_tooltip_text: Some(if self.shown {
                        "Masquer la période"
                    } else {
                        "Afficher la période"
                    }),
                    connect_clicked => PeriodEntryInput::ToggleShown,
                },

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
                        set_label: &self.generate_title_text(),
                        #[watch]
                        set_tooltip_text: Some(&self.generate_title_text()),
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        #[watch]
                        set_label: &self.generate_summary_text(),
                    },
                },

                gtk::Button {
                    add_css_class: "flat",
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_visible: self.data.period_index != 0,
                    set_tooltip_text: Some("Dupliquer les exceptions de la période précédente"),
                    connect_clicked => PeriodEntryInput::CopyPreviousPeriod,
                    adw::ButtonContent {
                        set_icon_name: "edit-copy-symbolic",
                        set_label: "Copier la précédente",
                    },
                },
            },

            // Empty period card (no subjects with incompats or no enrolled students)
            gtk::Box {
                add_css_class: "card",
                set_orientation: gtk::Orientation::Vertical,
                set_halign: gtk::Align::Fill,
                #[watch]
                set_visible: self.shown && self.data.subjects.is_empty(),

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
                    set_label: self.empty_state_text(),
                },
            },

            #[local_ref]
            subjects_widget -> gtk::Box {
                set_hexpand: true,
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 16,
                #[watch]
                set_visible: self.shown && !self.data.subjects.is_empty(),
            },
        },
    }

    fn init_model(data: Self::Init, index: &DynamicIndex, sender: FactorySender<Self>) -> Self {
        let subject_factory = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                SubjectSectionOutput::SetStudentLevel(
                    period_id,
                    student_id,
                    incompat_id,
                    new_level,
                ) => {
                    PeriodEntryInput::SetStudentLevel(period_id, student_id, incompat_id, new_level)
                }
            });

        let mut model = Self {
            data,
            subject_factory,
            shown: index.current_index() == 0,
        };

        crate::tools::factories::update_vec_deque(
            &mut model.subject_factory,
            model.data.subjects.iter().cloned(),
            SubjectSectionInput::UpdateData,
        );

        model
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let subjects_widget = self.subject_factory.widget();
        let widgets = view_output!();

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            PeriodEntryInput::UpdateData(new_data) => {
                self.data = new_data;
                crate::tools::factories::update_vec_deque(
                    &mut self.subject_factory,
                    self.data.subjects.iter().cloned(),
                    SubjectSectionInput::UpdateData,
                );
            }
            PeriodEntryInput::SetStudentLevel(period_id, student_id, incompat_id, new_level) => {
                sender
                    .output(PeriodEntryOutput::SetStudentLevel(
                        period_id,
                        student_id,
                        incompat_id,
                        new_level,
                    ))
                    .unwrap();
            }
            PeriodEntryInput::CopyPreviousPeriod => {
                sender
                    .output(PeriodEntryOutput::CopyPreviousPeriod(self.data.period_id))
                    .unwrap();
            }
            PeriodEntryInput::ToggleShown => {
                self.shown = !self.shown;
            }
        }
    }
}

struct SubjectSection {
    data: SubjectSectionData,
    column_view: DynamicColumnView<StudentItem, gtk::SingleSelection>,
    current_items: Vec<StudentRowData>,
}

#[derive(Debug, Clone)]
enum SubjectSectionInput {
    UpdateData(SubjectSectionData),
    SetStudentLevel(
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::IncompatId,
        Option<collomatique_state_colloscopes::IncompatLevel>,
    ),
}

#[derive(Debug, Clone)]
enum SubjectSectionOutput {
    SetStudentLevel(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::StudentId,
        collomatique_state_colloscopes::IncompatId,
        Option<collomatique_state_colloscopes::IncompatLevel>,
    ),
}

#[relm4::factory]
impl FactoryComponent for SubjectSection {
    type Init = SubjectSectionData;
    type Input = SubjectSectionInput;
    type Output = SubjectSectionOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_hexpand: true,
            set_orientation: gtk::Orientation::Vertical,
            set_spacing: 6,

            // Subject sub-header
            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 2,
                set_margin_start: 4,

                gtk::Label {
                    add_css_class: "heading",
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    set_ellipsize: pango::EllipsizeMode::End,
                    #[watch]
                    set_label: &self.data.subject_name,
                    #[watch]
                    set_tooltip_text: Some(&self.data.subject_name),
                },

                gtk::Label {
                    add_css_class: "dimmed",
                    add_css_class: "caption",
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    set_ellipsize: pango::EllipsizeMode::End,
                    #[watch]
                    set_label: &self.generate_summary_text(),
                },
            },

            // Exceptions matrix card
            gtk::Box {
                add_css_class: "card",
                set_overflow: gtk::Overflow::Hidden,
                set_hexpand: true,
                set_orientation: gtk::Orientation::Vertical,

                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_propagate_natural_height: true,
                    set_max_content_height: 540,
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

    fn init_model(data: Self::Init, _index: &DynamicIndex, sender: FactorySender<Self>) -> Self {
        let column_view = DynamicColumnView::new();

        let mut model = Self {
            data,
            column_view,
            current_items: Vec::new(),
        };

        model.rebuild_columns();
        model.update_view_wrapper(sender);

        model
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        _sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let column_view_widget = &self.column_view.view;
        let widgets = view_output!();

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            SubjectSectionInput::UpdateData(new_data) => {
                let should_rebuild_columns = self.data.subject_id != new_data.subject_id
                    || self.data.incompats != new_data.incompats;
                self.data = new_data;
                if should_rebuild_columns {
                    self.rebuild_columns();
                }
                self.update_view_wrapper(sender);
            }
            SubjectSectionInput::SetStudentLevel(student_id, incompat_id, new_level) => {
                let Some(idx) = self
                    .current_items
                    .iter()
                    .position(|row| row.student_id == student_id)
                else {
                    return;
                };

                let current_level = self.current_items[idx].overrides.get(&incompat_id).copied();
                if current_level == new_level {
                    return;
                }

                match new_level {
                    Some(level) => {
                        self.current_items[idx].overrides.insert(incompat_id, level);
                    }
                    None => {
                        self.current_items[idx].overrides.remove(&incompat_id);
                    }
                }

                if let Some(item) = self.column_view.get(idx as u32) {
                    let mut item = item.borrow_mut();
                    match new_level {
                        Some(level) => {
                            item.data.overrides.insert(incompat_id, level);
                        }
                        None => {
                            item.data.overrides.remove(&incompat_id);
                        }
                    }
                }

                sender
                    .output(SubjectSectionOutput::SetStudentLevel(
                        self.data.period_id,
                        student_id,
                        incompat_id,
                        new_level,
                    ))
                    .unwrap();
            }
        }
    }
}

impl SubjectSection {
    fn generate_summary_text(&self) -> String {
        let student_count = self.data.students.len();
        let student_part = if student_count == 1 {
            String::from("1 élève")
        } else {
            format!("{student_count} élèves")
        };

        let incompat_count = self.data.incompats.len();
        let incompat_part = if incompat_count == 1 {
            String::from("1 incompatibilité")
        } else {
            format!("{incompat_count} incompatibilités")
        };

        let override_count: usize = self
            .data
            .students
            .iter()
            .map(|student| student.overrides.len())
            .sum();
        let override_part = if override_count == 0 {
            String::from("aucune exception")
        } else if override_count == 1 {
            String::from("1 exception")
        } else {
            format!("{override_count} exceptions")
        };

        format!("{student_part} · {incompat_part} · {override_part}")
    }

    fn rebuild_columns(&mut self) {
        self.column_view.clear_columns();
        self.column_view.append_column(SurnameColumn {});
        self.column_view.append_column(FirstnameColumn {});
        for meta in &self.data.incompats {
            self.column_view.append_column(IncompatColumn {
                incompat_id: meta.incompat_id,
                column_title: incompat_column_title(&meta.name),
                entries: dropdown_entries(meta.default_level),
            });
        }
    }

    fn update_view_wrapper(&mut self, sender: FactorySender<Self>) {
        let new_items = self.data.students.clone();

        let Some((first_modified, to_remove_count, to_add_count)) =
            crate::tools::dynamic_column_view::compute_update_data(&self.current_items, &new_items)
        else {
            return;
        };

        self.column_view.splice(
            first_modified as u32,
            to_remove_count as u32,
            new_items
                .iter()
                .skip(first_modified)
                .take(to_add_count)
                .cloned()
                .map(|data| StudentItem {
                    data,
                    sender: sender.clone(),
                    handler_ids: BTreeMap::new(),
                }),
        );
        self.current_items = new_items;
    }
}

struct StudentItem {
    data: StudentRowData,
    sender: FactorySender<SubjectSection>,
    handler_ids: BTreeMap<collomatique_state_colloscopes::IncompatId, SignalHandlerId>,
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
struct IncompatColumn {
    incompat_id: collomatique_state_colloscopes::IncompatId,
    column_title: String,
    entries: [String; 4],
}

impl RelmColumn for IncompatColumn {
    type Root = gtk::DropDown;
    type Widgets = ();
    type Item = StudentItem;

    fn column_name(&self) -> String {
        self.column_title.clone()
    }

    fn resize_enabled(&self) -> bool {
        true
    }

    fn setup(&self, _item: &gtk::ListItem) -> (Self::Root, Self::Widgets) {
        let refs: [&str; 4] = [
            self.entries[0].as_str(),
            self.entries[1].as_str(),
            self.entries[2].as_str(),
            self.entries[3].as_str(),
        ];
        let root = gtk::DropDown::from_strings(&refs);
        root.set_halign(gtk::Align::Start);
        root.set_valign(gtk::Align::Center);

        (root, ())
    }

    fn bind(&self, item: &mut Self::Item, _: &mut Self::Widgets, root: &mut Self::Root) {
        if let Some(old_id) = item.handler_ids.remove(&self.incompat_id) {
            root.disconnect(old_id);
        }

        let desired =
            override_to_dropdown_index(item.data.overrides.get(&self.incompat_id).copied());
        root.set_selected(desired);
        root.set_tooltip_text(Some(&format!(
            "{} {} · {}",
            item.data.firstname, item.data.surname, self.column_title
        )));

        let sender = item.sender.clone();
        let student_id = item.data.student_id;
        let incompat_id = self.incompat_id;
        let handler_id = root.connect_selected_notify(move |widget| {
            let Some(new_level) = dropdown_index_to_override(widget.selected()) else {
                return;
            };
            sender.input(SubjectSectionInput::SetStudentLevel(
                student_id,
                incompat_id,
                new_level,
            ));
        });
        item.handler_ids.insert(self.incompat_id, handler_id);
    }

    fn unbind(&self, item: &mut Self::Item, _widgets: &mut Self::Widgets, root: &mut Self::Root) {
        if let Some(id) = item.handler_ids.remove(&self.incompat_id) {
            root.disconnect(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collomatique_state_colloscopes::IncompatLevel;

    #[test]
    fn override_dropdown_index_round_trip() {
        for (override_level, expected_idx) in [
            (None, 0),
            (Some(IncompatLevel::Hard), 1),
            (Some(IncompatLevel::Soft), 2),
            (Some(IncompatLevel::NotEnforced), 3),
        ] {
            assert_eq!(override_to_dropdown_index(override_level), expected_idx);
            assert_eq!(
                dropdown_index_to_override(expected_idx),
                Some(override_level)
            );
        }
    }

    #[test]
    fn dropdown_index_to_override_rejects_invalid_and_out_of_range() {
        assert_eq!(dropdown_index_to_override(4), None);
        assert_eq!(dropdown_index_to_override(100), None);
        assert_eq!(dropdown_index_to_override(gtk::INVALID_LIST_POSITION), None);
    }

    #[test]
    fn dropdown_entries_show_effective_default_for_all_levels() {
        assert_eq!(
            dropdown_entries(IncompatLevel::Hard),
            ["Par défaut (stricte)", "Stricte", "Souple", "Non appliquée",]
        );
        assert_eq!(
            dropdown_entries(IncompatLevel::Soft),
            ["Par défaut (souple)", "Stricte", "Souple", "Non appliquée",]
        );
        assert_eq!(
            dropdown_entries(IncompatLevel::NotEnforced),
            [
                "Par défaut (non appliquée)",
                "Stricte",
                "Souple",
                "Non appliquée",
            ]
        );
    }

    #[test]
    fn incompat_column_title_uses_fallback_for_empty_name() {
        assert_eq!(incompat_column_title(""), "(Sans nom)");
        assert_eq!(incompat_column_title("Lundi Midi"), "Lundi Midi");
    }
}
