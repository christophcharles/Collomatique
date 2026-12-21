use adw::prelude::{ActionRowExt, PreferencesRowExt};
use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::factory::{FactoryVecDeque, FactoryView};
use relm4::prelude::{DynamicIndex, FactoryComponent};
use relm4::{Component, ComponentParts, ComponentSender, FactorySender};
use relm4::{adw, gtk};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudentIncompatItem {
    pub incompat_id: collomatique_state_colloscopes::IncompatId,
    pub name: String,
    pub default_level: collomatique_state_colloscopes::IncompatLevel,
    pub override_level: Option<collomatique_state_colloscopes::IncompatLevel>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudentSubjectIncompats {
    pub subject_id: collomatique_state_colloscopes::SubjectId,
    pub subject_name: String,
    pub incompats: Vec<StudentIncompatItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudentPeriodRowData {
    pub student_id: collomatique_state_colloscopes::StudentId,
    pub surname: String,
    pub firstname: String,
    pub subjects: Vec<StudentSubjectIncompats>,
}

impl StudentPeriodRowData {
    pub fn full_name(&self) -> String {
        format!("{} {}", self.firstname, self.surname)
    }

    pub fn override_count(&self) -> usize {
        self.subjects
            .iter()
            .flat_map(|s| s.incompats.iter())
            .filter(|item| item.override_level.is_some())
            .count()
    }

    pub fn active_override_ids(&self) -> Vec<collomatique_state_colloscopes::IncompatId> {
        self.subjects
            .iter()
            .flat_map(|s| s.incompats.iter())
            .filter_map(|item| item.override_level.map(|_| item.incompat_id))
            .collect()
    }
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
    pub students: Vec<StudentPeriodRowData>,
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

pub(crate) fn format_student_overrides(student: &StudentPeriodRowData) -> String {
    let mut parts = Vec::new();
    for subject in &student.subjects {
        for item in &subject.incompats {
            let Some(level) = item.override_level else {
                continue;
            };
            let level_label = collomatique_ui_text::rendering::render_incompat_level(level);
            let incompat_name = incompat_column_title(&item.name);
            parts.push(format!(
                "{} ({}) : {}",
                subject.subject_name, incompat_name, level_label
            ));
        }
    }

    if parts.is_empty() {
        String::from("Aucune exception")
    } else {
        parts.join(" · ")
    }
}

pub struct PeriodDisplay {
    data: Option<PeriodEntryData>,
    copy_previous_tooltip: Option<String>,
    student_entries: FactoryVecDeque<StudentEntry>,
}

#[derive(Debug, Clone)]
pub enum PeriodDisplayInput {
    UpdateData {
        data: Option<PeriodEntryData>,
        copy_previous_tooltip: Option<String>,
    },
    EditStudent(collomatique_state_colloscopes::StudentId),
    ResetStudent(collomatique_state_colloscopes::StudentId),
    CopyPreviousPeriod,
}

#[derive(Debug, Clone)]
pub enum PeriodDisplayOutput {
    EditStudent(
        collomatique_state_colloscopes::PeriodId,
        usize,
        StudentPeriodRowData,
    ),
    ResetStudent(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::StudentId,
        Vec<collomatique_state_colloscopes::IncompatId>,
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
        self.data.as_ref().is_some_and(|d| d.period_index != 0)
    }

    fn copy_previous_tooltip(&self) -> String {
        self.copy_previous_tooltip
            .clone()
            .unwrap_or_else(|| String::from("Dupliquer les exceptions de la période précédente"))
    }

    fn generate_summary_text(&self) -> String {
        let Some(data) = &self.data else {
            return String::new();
        };

        if let Some(reason) = data.empty_reason {
            return match reason {
                PeriodEmptyReason::NoSubjectsWithIncompats => {
                    String::from("Aucune matière avec incompatibilités")
                }
                PeriodEmptyReason::NoEnrolledStudents => String::from("Aucun élève inscrit"),
            };
        }

        let student_count = data.students.len();
        let student_part = if student_count <= 1 {
            format!("{student_count} élève")
        } else {
            format!("{student_count} élèves")
        };

        let custom_students = data
            .students
            .iter()
            .filter(|s| s.override_count() > 0)
            .count();

        let override_count: usize = data
            .students
            .iter()
            .map(StudentPeriodRowData::override_count)
            .sum();

        if override_count == 0 {
            format!("{student_part} · aucune exception")
        } else {
            let exc_word = if override_count <= 1 {
                "exception"
            } else {
                "exceptions"
            };
            let stu_word = if custom_students <= 1 {
                "élève"
            } else {
                "élèves"
            };
            format!("{student_part} · {override_count} {exc_word} ({custom_students} {stu_word})")
        }
    }

    fn empty_state_text(&self) -> &'static str {
        match self.data.as_ref().and_then(|d| d.empty_reason) {
            Some(PeriodEmptyReason::NoSubjectsWithIncompats) => {
                "Aucune matière active sur cette période n'a d'incompatibilité horaire."
            }
            Some(PeriodEmptyReason::NoEnrolledStudents) => {
                "Aucun élève inscrit dans les matières concernées sur cette période."
            }
            None => "",
        }
    }

    fn update_student_entries(&mut self) {
        let students = self
            .data
            .as_ref()
            .map(|d| d.students.clone())
            .unwrap_or_default();
        crate::tools::factories::update_vec_deque(
            &mut self.student_entries,
            students.into_iter(),
            StudentEntryInput::UpdateData,
        );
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
            set_orientation: gtk::Orientation::Vertical,
            set_spacing: 8,
            #[watch]
            set_visible: model.data.is_some(),

            // Period header
            gtk::Box {
                set_hexpand: true,
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 8,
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
                    set_tooltip_text: Some(&model.copy_previous_tooltip()),
                    connect_clicked => PeriodDisplayInput::CopyPreviousPeriod,
                    adw::ButtonContent {
                        set_icon_name: "edit-copy-symbolic",
                        set_label: "Copier la période précédente",
                    },
                },
            },

            // Empty period card
            gtk::Box {
                add_css_class: "card",
                set_orientation: gtk::Orientation::Vertical,
                set_halign: gtk::Align::Fill,
                #[watch]
                set_visible: model.data.as_ref().is_some_and(|d| d.empty_reason.is_some()),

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

            // Student list for this period
            #[local_ref]
            students_widget -> gtk::ListBox {
                set_hexpand: true,
                add_css_class: "boxed-list",
                set_selection_mode: gtk::SelectionMode::None,
                #[watch]
                set_visible: model.data.as_ref().is_some_and(|d| d.empty_reason.is_none()),
            },
        },
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let student_entries = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.input_sender(), |msg| match msg {
                StudentEntryOutput::EditClicked(student_id) => {
                    PeriodDisplayInput::EditStudent(student_id)
                }
                StudentEntryOutput::ResetClicked(student_id) => {
                    PeriodDisplayInput::ResetStudent(student_id)
                }
            });

        let model = Self {
            data: None,
            copy_previous_tooltip: None,
            student_entries,
        };
        let students_widget = model.student_entries.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match msg {
            PeriodDisplayInput::UpdateData {
                data,
                copy_previous_tooltip,
            } => {
                if self.data == data && self.copy_previous_tooltip == copy_previous_tooltip {
                    return;
                }
                self.data = data;
                self.copy_previous_tooltip = copy_previous_tooltip;
                self.update_student_entries();
            }
            PeriodDisplayInput::EditStudent(student_id) => {
                let Some(data) = &self.data else {
                    return;
                };
                if let Some(student) = data
                    .students
                    .iter()
                    .find(|s| s.student_id == student_id)
                    .cloned()
                {
                    sender
                        .output(PeriodDisplayOutput::EditStudent(
                            data.period_id,
                            data.period_index + 1,
                            student,
                        ))
                        .unwrap();
                }
            }
            PeriodDisplayInput::ResetStudent(student_id) => {
                let Some(data) = &self.data else {
                    return;
                };
                if let Some(student) = data.students.iter().find(|s| s.student_id == student_id) {
                    let incompat_ids = student.active_override_ids();
                    if !incompat_ids.is_empty() {
                        sender
                            .output(PeriodDisplayOutput::ResetStudent(
                                data.period_id,
                                student_id,
                                incompat_ids,
                            ))
                            .unwrap();
                    }
                }
            }
            PeriodDisplayInput::CopyPreviousPeriod => {
                if let Some(data) = &self.data {
                    sender
                        .output(PeriodDisplayOutput::CopyPreviousPeriod(data.period_id))
                        .unwrap();
                }
            }
        }
    }
}

struct StudentEntry {
    data: StudentPeriodRowData,
}

#[derive(Debug)]
enum StudentEntryInput {
    UpdateData(StudentPeriodRowData),
    EditClicked,
    ResetClicked,
}

#[derive(Debug)]
enum StudentEntryOutput {
    EditClicked(collomatique_state_colloscopes::StudentId),
    ResetClicked(collomatique_state_colloscopes::StudentId),
}

impl StudentEntry {
    fn has_overrides(&self) -> bool {
        self.data.override_count() > 0
    }

    fn generate_edit_tooltip(&self) -> String {
        format!("Modifier les exceptions de {}", self.data.full_name())
    }

    fn generate_reset_tooltip(&self) -> String {
        if self.has_overrides() {
            format!(
                "Supprimer toutes les exceptions de {} sur cette période",
                self.data.full_name(),
            )
        } else {
            String::from("Cet élève n'a aucune exception sur cette période")
        }
    }

    fn generate_row_tooltip(&self) -> String {
        format!(
            "{}\n{}",
            self.data.full_name(),
            format_student_overrides(&self.data),
        )
    }
}

#[relm4::factory]
impl FactoryComponent for StudentEntry {
    type Init = StudentPeriodRowData;
    type Input = StudentEntryInput;
    type Output = StudentEntryOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::ListBox;

    view! {
        #[root]
        adw::ActionRow {
            set_use_markup: false,
            set_activatable: false,
            set_title_lines: 1,
            set_subtitle_lines: 0,
            #[watch]
            set_title: &self.data.full_name(),
            #[watch]
            set_subtitle: &format_student_overrides(&self.data),
            #[watch]
            set_tooltip_text: Some(&self.generate_row_tooltip()),

            add_suffix = &gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 4,
                set_valign: gtk::Align::Center,

                gtk::Label {
                    add_css_class: "accent",
                    add_css_class: "caption-heading",
                    set_use_markup: false,
                    set_valign: gtk::Align::Center,
                    set_margin_end: 6,
                    set_label: "Personnalisé",
                    #[watch]
                    set_visible: self.has_overrides(),
                },

                gtk::Button {
                    set_icon_name: "document-edit-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    connect_clicked => StudentEntryInput::EditClicked,
                    #[watch]
                    set_tooltip_text: Some(&self.generate_edit_tooltip()),
                },

                gtk::Button {
                    set_icon_name: "edit-delete-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    connect_clicked => StudentEntryInput::ResetClicked,
                    #[watch]
                    set_sensitive: self.has_overrides(),
                    #[watch]
                    set_tooltip_text: Some(&self.generate_reset_tooltip()),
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
            StudentEntryInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            StudentEntryInput::EditClicked => {
                sender
                    .output(StudentEntryOutput::EditClicked(self.data.student_id))
                    .unwrap();
            }
            StudentEntryInput::ResetClicked => {
                sender
                    .output(StudentEntryOutput::ResetClicked(self.data.student_id))
                    .unwrap();
            }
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
