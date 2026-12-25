//! Floating global onboarding guide card displayed over the editor panels.
//!
//! Shows the 6 core setup steps in a fixed global order
//! (Périodes → Matières → Colleurs → Créneaux de colle → Élèves → Listes de groupes).
//! Action buttons remain visible even once a step is satisfied; only the
//! `suggested-action` highlight advances to the next incomplete step (and then
//! to the bottom "Fermer le guide" button once all steps are ready).

use std::cell::RefCell;

use gtk::prelude::{BoxExt, ButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt};
use relm4::{ComponentParts, ComponentSender, SimpleComponent, gtk};

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::{PeriodId, SubjectId};

use crate::editor::PanelNumbers;
use crate::editor::entity_dialogs::DirectEditRequest;

/// Registers the lightweight CSS class used by the floating onboarding guide
/// card once per display, built from Libadwaita's semantic theme colors.
fn ensure_onboarding_card_css() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| {
        if let Some(display) = gtk::gdk::Display::default() {
            let provider = gtk::CssProvider::new();
            #[allow(deprecated)]
            provider.load_from_data(
                ".onboarding-guide-card {\n\
                    background-color: @card_bg_color;\n\
                    border: 1px solid @borders;\n\
                    border-radius: 12px;\n\
                    box-shadow: 0 2px 12px rgba(0, 0, 0, 0.14), 0 0 1px rgba(0, 0, 0, 0.08);\n\
                }",
            );
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeriodsOnboardingState {
    NoPeriods,
    NoWeeks,
    Ready {
        period_count: usize,
        week_count: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardingHighlight {
    Periods,
    Subjects,
    Teachers,
    Slots,
    Students,
    GroupLists,
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardingStatus {
    pub periods: PeriodsOnboardingState,
    pub first_period_id: Option<PeriodId>,
    pub subject_count: usize,
    pub interrogation_subject_count: usize,
    pub teacher_count: usize,
    pub slot_count: usize,
    pub eligible_slot_subjects: Vec<(SubjectId, String)>,
    pub student_count: usize,
    pub group_list_count: usize,
}

impl Default for OnboardingStatus {
    fn default() -> Self {
        Self {
            periods: PeriodsOnboardingState::NoPeriods,
            first_period_id: None,
            subject_count: 0,
            interrogation_subject_count: 0,
            teacher_count: 0,
            slot_count: 0,
            eligible_slot_subjects: Vec::new(),
            student_count: 0,
            group_list_count: 0,
        }
    }
}

impl OnboardingStatus {
    pub fn from_params(params: &Parameters) -> Self {
        let first_period_id = params.periods.period_ids().next();
        let period_count = params.periods.period_ids().count();
        let week_count = params.count_weeks();
        let periods = if period_count == 0 {
            PeriodsOnboardingState::NoPeriods
        } else if week_count == 0 {
            PeriodsOnboardingState::NoWeeks
        } else {
            PeriodsOnboardingState::Ready {
                period_count,
                week_count,
            }
        };

        let subject_count = params.subjects.ordered_subject_list.len();
        let mut interrogation_subject_count = 0usize;
        let mut eligible_slot_subjects = Vec::new();
        for (subject_id, subject) in params.subjects.ordered_subject_list.iter() {
            if subject.parameters.interrogation_parameters.is_some() {
                interrogation_subject_count += 1;
                let has_teacher = params
                    .teachers
                    .teacher_map
                    .values()
                    .any(|t| t.subjects.contains(&subject_id));
                if has_teacher {
                    eligible_slot_subjects.push((subject_id, subject.parameters.name.clone()));
                }
            }
        }

        let teacher_count = params.teachers.teacher_map.len();
        let slot_count = params.slots.all_slots().count();
        let student_count = params.students.student_map.len();
        let group_list_count = params.group_lists.group_list_map.len();

        Self {
            periods,
            first_period_id,
            subject_count,
            interrogation_subject_count,
            teacher_count,
            slot_count,
            eligible_slot_subjects,
            student_count,
            group_list_count,
        }
    }

    pub fn periods_ready(&self) -> bool {
        matches!(self.periods, PeriodsOnboardingState::Ready { .. })
    }

    pub fn subjects_ready(&self) -> bool {
        self.subject_count > 0
    }

    pub fn teachers_ready(&self) -> bool {
        self.teacher_count > 0
    }

    pub fn slots_ready(&self) -> bool {
        self.slot_count > 0
    }

    pub fn students_ready(&self) -> bool {
        self.student_count > 0
    }

    pub fn group_lists_ready(&self) -> bool {
        self.group_list_count > 0
    }

    pub fn all_ready(&self) -> bool {
        self.periods_ready()
            && self.subjects_ready()
            && self.teachers_ready()
            && self.slots_ready()
            && self.students_ready()
            && self.group_lists_ready()
    }

    pub fn primary_step(&self) -> OnboardingHighlight {
        if !self.periods_ready() {
            OnboardingHighlight::Periods
        } else if !self.subjects_ready() {
            OnboardingHighlight::Subjects
        } else if !self.teachers_ready() {
            OnboardingHighlight::Teachers
        } else if !self.slots_ready() {
            OnboardingHighlight::Slots
        } else if !self.students_ready() {
            OnboardingHighlight::Students
        } else if !self.group_lists_ready() {
            OnboardingHighlight::GroupLists
        } else {
            OnboardingHighlight::Close
        }
    }

    fn header_subtitle(&self) -> &'static str {
        if self.all_ready() {
            "Toutes les étapes de base sont configurées. Vous pouvez fermer ce guide ou continuer à ajouter des éléments."
        } else {
            "Suivez ces étapes pour configurer votre colloscope."
        }
    }

    fn periods_icon(&self) -> &'static str {
        if self.periods_ready() {
            "emblem-ok-symbolic"
        } else {
            "x-office-calendar-symbolic"
        }
    }

    fn periods_summary(&self) -> String {
        match self.periods {
            PeriodsOnboardingState::NoPeriods => "Aucune période configurée".to_string(),
            PeriodsOnboardingState::NoWeeks => "Aucune semaine configurée".to_string(),
            PeriodsOnboardingState::Ready {
                period_count,
                week_count,
            } => {
                let p_word = if period_count == 1 {
                    "période"
                } else {
                    "périodes"
                };
                let w_word = if week_count == 1 {
                    "semaine"
                } else {
                    "semaines"
                };
                format!("{period_count} {p_word} · {week_count} {w_word}")
            }
        }
    }

    fn periods_action_label(&self) -> &'static str {
        match self.periods {
            PeriodsOnboardingState::NoWeeks => "Modifier…",
            _ => "Ajouter…",
        }
    }

    fn periods_action_tooltip(&self) -> &'static str {
        match self.periods {
            PeriodsOnboardingState::NoWeeks => "Modifier la durée de la période 1",
            _ => "Ajouter une nouvelle période",
        }
    }

    fn subjects_icon(&self) -> &'static str {
        if self.subjects_ready() {
            "emblem-ok-symbolic"
        } else {
            "accessories-dictionary-symbolic"
        }
    }

    fn subjects_summary(&self) -> String {
        match self.subject_count {
            0 => "Aucune matière configurée".to_string(),
            1 => "1 matière".to_string(),
            n => format!("{n} matières"),
        }
    }

    fn teachers_icon(&self) -> &'static str {
        if self.teachers_ready() {
            "emblem-ok-symbolic"
        } else {
            "avatar-default-symbolic"
        }
    }

    fn teachers_summary(&self) -> String {
        match self.teacher_count {
            0 => "Aucun colleur configuré".to_string(),
            1 => "1 colleur".to_string(),
            n => format!("{n} colleurs"),
        }
    }

    fn slots_icon(&self) -> &'static str {
        if self.slots_ready() {
            "emblem-ok-symbolic"
        } else {
            "preferences-system-time-symbolic"
        }
    }

    fn slots_summary(&self) -> String {
        match self.slot_count {
            0 => "Aucun créneau configuré".to_string(),
            1 => "1 créneau".to_string(),
            n => format!("{n} créneaux"),
        }
    }

    fn slots_can_add(&self) -> bool {
        !self.eligible_slot_subjects.is_empty()
    }

    fn slots_use_subject_picker(&self) -> bool {
        self.eligible_slot_subjects.len() > 1
    }

    fn slots_action_tooltip(&self) -> &'static str {
        if self.eligible_slot_subjects.is_empty() {
            if self.interrogation_subject_count == 0 {
                "Ajoutez d'abord une matière avec colles"
            } else if self.teacher_count == 0 {
                "Ajoutez d'abord un colleur"
            } else {
                "Associez d'abord un colleur à une matière avec colles"
            }
        } else if self.eligible_slot_subjects.len() == 1 {
            "Ajouter un créneau de colle"
        } else {
            "Choisir une matière pour ajouter un créneau de colle"
        }
    }

    fn students_icon(&self) -> &'static str {
        if self.students_ready() {
            "emblem-ok-symbolic"
        } else {
            "system-users-symbolic"
        }
    }

    fn students_summary(&self) -> String {
        match self.student_count {
            0 => "Aucun élève enregistré".to_string(),
            1 => "1 élève".to_string(),
            n => format!("{n} élèves"),
        }
    }

    pub fn group_lists_can_generate(&self) -> bool {
        self.periods_ready() && self.interrogation_subject_count > 0 && self.student_count > 0
    }

    fn group_lists_action_tooltip(&self) -> &'static str {
        if !self.periods_ready() {
            match self.periods {
                PeriodsOnboardingState::NoPeriods => "Ajoutez d'abord une période",
                PeriodsOnboardingState::NoWeeks => "Ajoutez d'abord des semaines à votre période",
                PeriodsOnboardingState::Ready { .. } => unreachable!(),
            }
        } else if self.interrogation_subject_count == 0 {
            "Ajoutez d'abord une matière avec colles"
        } else if self.student_count == 0 {
            "Ajoutez ou importez d'abord des élèves"
        } else {
            "Générer automatiquement les listes de groupes et les associer aux matières"
        }
    }

    fn group_lists_icon(&self) -> &'static str {
        if self.group_lists_ready() {
            "emblem-ok-symbolic"
        } else {
            "view-grid-symbolic"
        }
    }

    fn group_lists_summary(&self) -> String {
        match self.group_list_count {
            0 => "Aucune liste de groupes".to_string(),
            1 => "1 liste de groupes".to_string(),
            n => format!("{n} listes de groupes"),
        }
    }
}

#[derive(Debug)]
pub enum OnboardingGuideInput {
    Update(Parameters),
    SetVisible(bool),
    PeriodsActionClicked,
    AddSubjectClicked,
    AddTeacherClicked,
    AddSingleSlotClicked,
    AddSlotForSubject(SubjectId),
    AddStudentClicked,
    GenerateGroupListsClicked,
    AddGroupListClicked,
    NavigatePanel(PanelNumbers),
    OpenGroupListsAssociations,
    CloseClicked,
}

#[derive(Debug)]
pub enum OnboardingGuideOutput {
    DirectEdit(DirectEditRequest, PanelNumbers),
    GenerateGroupLists,
    NavigatePanel(PanelNumbers),
    OpenGroupListsAssociations,
    Dismiss,
}

pub struct OnboardingGuide {
    visible: bool,
    status: OnboardingStatus,
    slots_picker_subjects: RefCell<Vec<(SubjectId, String)>>,
}

fn set_css_class(widget: &impl WidgetExt, class: &str, active: bool) {
    if active {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

/// Builds a compact popover menu button row with an icon and label.
fn make_menu_button_row(icon_name: &str, label_text: &str, is_advanced: bool) -> gtk::Button {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let icon = gtk::Image::from_icon_name(icon_name);
    icon.set_pixel_size(16);
    let label = gtk::Label::new(Some(label_text));
    label.set_use_markup(false);
    label.set_halign(gtk::Align::Start);
    label.set_xalign(0.0);
    label.set_hexpand(true);
    content.append(&icon);
    content.append(&label);

    let btn = gtk::Button::new();
    btn.add_css_class("flat");
    if is_advanced {
        btn.add_css_class("warning");
    }
    btn.set_hexpand(true);
    btn.set_child(Some(&content));
    btn
}

/// Builds a menu popover containing primary panel/actions and an optional
/// visually separated "Avancé" section at the bottom.
fn build_step_menu_popover(
    primary_items: Vec<(&str, &str, Box<dyn Fn()>)>,
    advanced_items: Vec<(&str, &str, Box<dyn Fn()>)>,
) -> gtk::Popover {
    let popover = gtk::Popover::new();
    popover.set_has_arrow(true);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 2);
    root.set_margin_top(6);
    root.set_margin_bottom(6);
    root.set_margin_start(6);
    root.set_margin_end(6);

    for (icon_name, label, callback) in primary_items {
        let btn = make_menu_button_row(icon_name, label, false);
        let popover_weak = popover.downgrade();
        btn.connect_clicked(move |_| {
            if let Some(p) = popover_weak.upgrade() {
                p.popdown();
            }
            callback();
        });
        root.append(&btn);
    }

    if !advanced_items.is_empty() {
        let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
        sep.set_margin_top(4);
        sep.set_margin_bottom(4);
        root.append(&sep);

        let adv_heading = gtk::Label::new(Some("Avancé"));
        adv_heading.add_css_class("caption-heading");
        adv_heading.add_css_class("dimmed");
        adv_heading.set_use_markup(false);
        adv_heading.set_halign(gtk::Align::Start);
        adv_heading.set_xalign(0.0);
        adv_heading.set_margin_start(8);
        adv_heading.set_margin_end(8);
        adv_heading.set_margin_bottom(2);
        root.append(&adv_heading);

        for (icon_name, label, callback) in advanced_items {
            let btn = make_menu_button_row(icon_name, label, true);
            let popover_weak = popover.downgrade();
            btn.connect_clicked(move |_| {
                if let Some(p) = popover_weak.upgrade() {
                    p.popdown();
                }
                callback();
            });
            root.append(&btn);
        }
    }

    popover.set_child(Some(&root));
    popover
}

#[relm4::component(pub)]
impl SimpleComponent for OnboardingGuide {
    type Init = ();
    type Input = OnboardingGuideInput;
    type Output = OnboardingGuideOutput;

    view! {
        #[root]
        gtk::Box {
            add_css_class: "onboarding-guide-card",
            set_orientation: gtk::Orientation::Vertical,
            set_halign: gtk::Align::Center,
            set_valign: gtk::Align::Center,
            set_hexpand: false,
            set_vexpand: false,
            set_width_request: 480,
            set_margin_top: 16,
            set_margin_bottom: 16,
            set_margin_start: 16,
            set_margin_end: 16,
            #[watch]
            set_visible: model.visible,

            gtk::ScrolledWindow {
                set_hscrollbar_policy: gtk::PolicyType::Never,
                set_vscrollbar_policy: gtk::PolicyType::Automatic,
                set_propagate_natural_height: true,
                set_hexpand: true,

                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 12,
                    set_margin_top: 20,
                    set_margin_bottom: 16,
                    set_margin_start: 20,
                    set_margin_end: 20,

                    // Header
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 4,

                        gtk::Label {
                            add_css_class: "title-4",
                            set_use_markup: false,
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_label: "Guide de démarrage",
                        },

                        gtk::Label {
                            add_css_class: "dimmed",
                            set_use_markup: false,
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_wrap: true,
                            #[watch]
                            set_label: model.status.header_subtitle(),
                        },
                    },

                    // Checklist rows (Order B: Périodes -> Matières -> Colleurs -> Créneaux -> Élèves -> Listes de groupes)
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 10,

                        // Step 1: Periods
                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 12,
                            set_valign: gtk::Align::Center,

                            #[name(periods_status_icon)]
                            gtk::Image {
                                set_pixel_size: 18,
                                set_valign: gtk::Align::Center,
                                #[watch]
                                set_icon_name: Some(model.status.periods_icon()),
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
                                    set_label: "Périodes",
                                },

                                gtk::Label {
                                    add_css_class: "dimmed",
                                    add_css_class: "caption",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    #[watch]
                                    set_label: &model.status.periods_summary(),
                                },
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 4,
                                set_valign: gtk::Align::Center,

                                #[name(periods_action_btn)]
                                gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    set_label: model.status.periods_action_label(),
                                    #[watch]
                                    set_tooltip_text: Some(model.status.periods_action_tooltip()),
                                    connect_clicked => OnboardingGuideInput::PeriodsActionClicked,
                                },

                                #[name(periods_menu_btn)]
                                gtk::MenuButton {
                                    add_css_class: "flat",
                                    set_icon_name: "view-more-symbolic",
                                    set_valign: gtk::Align::Center,
                                    set_tooltip_text: Some("Autres options pour les périodes"),
                                },
                            },
                        },

                        // Step 2: Subjects
                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 12,
                            set_valign: gtk::Align::Center,

                            #[name(subjects_status_icon)]
                            gtk::Image {
                                set_pixel_size: 18,
                                set_valign: gtk::Align::Center,
                                #[watch]
                                set_icon_name: Some(model.status.subjects_icon()),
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
                                    set_label: "Matières",
                                },

                                gtk::Label {
                                    add_css_class: "dimmed",
                                    add_css_class: "caption",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    #[watch]
                                    set_label: &model.status.subjects_summary(),
                                },
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 4,
                                set_valign: gtk::Align::Center,

                                #[name(subjects_action_btn)]
                                gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    set_label: "Ajouter…",
                                    set_tooltip_text: Some("Ajouter une nouvelle matière"),
                                    connect_clicked => OnboardingGuideInput::AddSubjectClicked,
                                },

                                #[name(subjects_menu_btn)]
                                gtk::MenuButton {
                                    add_css_class: "flat",
                                    set_icon_name: "view-more-symbolic",
                                    set_valign: gtk::Align::Center,
                                    set_tooltip_text: Some("Autres options pour les matières"),
                                },
                            },
                        },

                        // Step 3: Teachers
                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 12,
                            set_valign: gtk::Align::Center,

                            #[name(teachers_status_icon)]
                            gtk::Image {
                                set_pixel_size: 18,
                                set_valign: gtk::Align::Center,
                                #[watch]
                                set_icon_name: Some(model.status.teachers_icon()),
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
                                    set_label: "Colleurs",
                                },

                                gtk::Label {
                                    add_css_class: "dimmed",
                                    add_css_class: "caption",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    #[watch]
                                    set_label: &model.status.teachers_summary(),
                                },
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 4,
                                set_valign: gtk::Align::Center,

                                #[name(teachers_action_btn)]
                                gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    set_label: "Ajouter…",
                                    set_tooltip_text: Some("Ajouter un nouveau colleur"),
                                    connect_clicked => OnboardingGuideInput::AddTeacherClicked,
                                },

                                #[name(teachers_menu_btn)]
                                gtk::MenuButton {
                                    add_css_class: "flat",
                                    set_icon_name: "view-more-symbolic",
                                    set_valign: gtk::Align::Center,
                                    set_tooltip_text: Some("Autres options pour les colleurs"),
                                },
                            },
                        },

                        // Step 4: Slots
                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 12,
                            set_valign: gtk::Align::Center,

                            #[name(slots_status_icon)]
                            gtk::Image {
                                set_pixel_size: 18,
                                set_valign: gtk::Align::Center,
                                #[watch]
                                set_icon_name: Some(model.status.slots_icon()),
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
                                    set_label: "Créneaux de colle",
                                },

                                gtk::Label {
                                    add_css_class: "dimmed",
                                    add_css_class: "caption",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    #[watch]
                                    set_label: &model.status.slots_summary(),
                                },
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 4,
                                set_valign: gtk::Align::Center,

                                #[name(slots_action_btn)]
                                gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    set_label: "Ajouter…",
                                    #[watch]
                                    set_visible: !model.status.slots_use_subject_picker(),
                                    #[watch]
                                    set_sensitive: model.status.slots_can_add(),
                                    #[watch]
                                    set_tooltip_text: Some(model.status.slots_action_tooltip()),
                                    connect_clicked => OnboardingGuideInput::AddSingleSlotClicked,
                                },

                                #[name(slots_action_menu_btn)]
                                gtk::MenuButton {
                                    set_valign: gtk::Align::Center,
                                    set_label: "Ajouter…",
                                    #[watch]
                                    set_visible: model.status.slots_use_subject_picker(),
                                    #[watch]
                                    set_tooltip_text: Some(model.status.slots_action_tooltip()),
                                    #[wrap(Some)]
                                    #[name(slots_picker_popover)]
                                    set_popover = &gtk::Popover {
                                        set_has_arrow: true,

                                        #[name(slots_picker_box)]
                                        gtk::Box {
                                            set_orientation: gtk::Orientation::Vertical,
                                            set_spacing: 2,
                                            set_margin_top: 6,
                                            set_margin_bottom: 6,
                                            set_margin_start: 6,
                                            set_margin_end: 6,
                                        },
                                    },
                                },

                                #[name(slots_menu_btn)]
                                gtk::MenuButton {
                                    add_css_class: "flat",
                                    set_icon_name: "view-more-symbolic",
                                    set_valign: gtk::Align::Center,
                                    set_tooltip_text: Some("Autres options pour les créneaux"),
                                },
                            },
                        },

                        // Step 5: Students
                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 12,
                            set_valign: gtk::Align::Center,

                            #[name(students_status_icon)]
                            gtk::Image {
                                set_pixel_size: 18,
                                set_valign: gtk::Align::Center,
                                #[watch]
                                set_icon_name: Some(model.status.students_icon()),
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
                                    set_label: "Élèves",
                                },

                                gtk::Label {
                                    add_css_class: "dimmed",
                                    add_css_class: "caption",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    #[watch]
                                    set_label: &model.status.students_summary(),
                                },
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 4,
                                set_valign: gtk::Align::Center,

                                #[name(students_action_btn)]
                                gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    set_label: "Importer",
                                    set_tooltip_text: Some(
                                        "Ouvrir le panneau Importer pour importer une liste d'élèves",
                                    ),
                                    connect_clicked => OnboardingGuideInput::NavigatePanel(
                                        PanelNumbers::Import,
                                    ),
                                },

                                #[name(students_menu_btn)]
                                gtk::MenuButton {
                                    add_css_class: "flat",
                                    set_icon_name: "view-more-symbolic",
                                    set_valign: gtk::Align::Center,
                                    set_tooltip_text: Some("Autres options pour les élèves"),
                                },
                            },
                        },

                        // Step 6: Group lists
                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 12,
                            set_valign: gtk::Align::Center,

                            #[name(group_lists_status_icon)]
                            gtk::Image {
                                set_pixel_size: 18,
                                set_valign: gtk::Align::Center,
                                #[watch]
                                set_icon_name: Some(model.status.group_lists_icon()),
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
                                    set_label: "Listes de groupes",
                                },

                                gtk::Label {
                                    add_css_class: "dimmed",
                                    add_css_class: "caption",
                                    set_use_markup: false,
                                    set_halign: gtk::Align::Start,
                                    set_xalign: 0.0,
                                    #[watch]
                                    set_label: &model.status.group_lists_summary(),
                                },
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 4,
                                set_valign: gtk::Align::Center,

                                #[name(group_lists_action_btn)]
                                gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    set_label: "Générer…",
                                    #[watch]
                                    set_sensitive: model.status.group_lists_can_generate(),
                                    #[watch]
                                    set_tooltip_text: Some(
                                        model.status.group_lists_action_tooltip(),
                                    ),
                                    connect_clicked => OnboardingGuideInput::GenerateGroupListsClicked,
                                },

                                #[name(group_lists_menu_btn)]
                                gtk::MenuButton {
                                    add_css_class: "flat",
                                    set_icon_name: "view-more-symbolic",
                                    set_valign: gtk::Align::Center,
                                    set_tooltip_text: Some(
                                        "Autres options pour les listes de groupes",
                                    ),
                                },
                            },
                        },
                    },

                    gtk::Separator {
                        set_orientation: gtk::Orientation::Horizontal,
                    },

                    #[name(close_btn)]
                    gtk::Button {
                        set_halign: gtk::Align::Center,
                        set_label: "Fermer le guide",
                        set_tooltip_text: Some(
                            "Fermer ce guide (vous pourrez le rouvrir depuis la barre supérieure)",
                        ),
                        connect_clicked => OnboardingGuideInput::CloseClicked,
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
        ensure_onboarding_card_css();

        let model = OnboardingGuide {
            visible: false,
            status: OnboardingStatus::default(),
            slots_picker_subjects: RefCell::new(Vec::new()),
        };
        let mut widgets = view_output!();

        // Populate per-step menu popovers.
        {
            let s1 = sender.clone();
            let s2 = sender.clone();
            widgets
                .periods_menu_btn
                .set_popover(Some(&build_step_menu_popover(
                    vec![(
                        "x-office-spreadsheet-symbolic",
                        "Éditer directement sur le colloscope",
                        Box::new(move || {
                            s1.input(OnboardingGuideInput::NavigatePanel(
                                PanelNumbers::Colloscope,
                            ));
                        }),
                    )],
                    vec![(
                        "x-office-calendar-symbolic",
                        "Configurer les périodes",
                        Box::new(move || {
                            s2.input(OnboardingGuideInput::NavigatePanel(
                                PanelNumbers::GeneralPlanning,
                            ));
                        }),
                    )],
                )));
        }
        {
            let s1 = sender.clone();
            let s2 = sender.clone();
            widgets
                .subjects_menu_btn
                .set_popover(Some(&build_step_menu_popover(
                    vec![(
                        "x-office-spreadsheet-symbolic",
                        "Éditer directement sur le colloscope",
                        Box::new(move || {
                            s1.input(OnboardingGuideInput::NavigatePanel(
                                PanelNumbers::Colloscope,
                            ));
                        }),
                    )],
                    vec![(
                        "accessories-dictionary-symbolic",
                        "Configurer les matières",
                        Box::new(move || {
                            s2.input(OnboardingGuideInput::NavigatePanel(PanelNumbers::Subjects));
                        }),
                    )],
                )));
        }
        {
            let s1 = sender.clone();
            let s2 = sender.clone();
            widgets
                .teachers_menu_btn
                .set_popover(Some(&build_step_menu_popover(
                    vec![(
                        "x-office-spreadsheet-symbolic",
                        "Éditer directement sur le colloscope",
                        Box::new(move || {
                            s1.input(OnboardingGuideInput::NavigatePanel(
                                PanelNumbers::Colloscope,
                            ));
                        }),
                    )],
                    vec![(
                        "avatar-default-symbolic",
                        "Configurer les colleurs",
                        Box::new(move || {
                            s2.input(OnboardingGuideInput::NavigatePanel(PanelNumbers::Teachers));
                        }),
                    )],
                )));
        }
        {
            let s1 = sender.clone();
            let s2 = sender.clone();
            widgets
                .slots_menu_btn
                .set_popover(Some(&build_step_menu_popover(
                    vec![(
                        "x-office-spreadsheet-symbolic",
                        "Éditer directement sur le colloscope",
                        Box::new(move || {
                            s1.input(OnboardingGuideInput::NavigatePanel(
                                PanelNumbers::Colloscope,
                            ));
                        }),
                    )],
                    vec![(
                        "preferences-system-time-symbolic",
                        "Configurer les créneaux",
                        Box::new(move || {
                            s2.input(OnboardingGuideInput::NavigatePanel(PanelNumbers::Slots));
                        }),
                    )],
                )));
        }
        {
            let s1 = sender.clone();
            let s2 = sender.clone();
            widgets
                .students_menu_btn
                .set_popover(Some(&build_step_menu_popover(
                    vec![
                        (
                            "list-add-symbolic",
                            "Ajouter un élève…",
                            Box::new(move || {
                                s1.input(OnboardingGuideInput::AddStudentClicked);
                            }),
                        ),
                        (
                            "system-users-symbolic",
                            "Ouvrir le panneau Élèves",
                            Box::new(move || {
                                s2.input(OnboardingGuideInput::NavigatePanel(
                                    PanelNumbers::ColloscopeStudents,
                                ));
                            }),
                        ),
                    ],
                    Vec::new(),
                )));
        }
        {
            let s1 = sender.clone();
            let s2 = sender.clone();
            let s3 = sender.clone();
            widgets
                .group_lists_menu_btn
                .set_popover(Some(&build_step_menu_popover(
                    vec![
                        (
                            "list-add-symbolic",
                            "Ajouter une liste…",
                            Box::new(move || {
                                s1.input(OnboardingGuideInput::AddGroupListClicked);
                            }),
                        ),
                        (
                            "view-grid-symbolic",
                            "Ouvrir le panneau Groupes de colle",
                            Box::new(move || {
                                s2.input(OnboardingGuideInput::NavigatePanel(
                                    PanelNumbers::ColloscopeGroupLists,
                                ));
                            }),
                        ),
                        (
                            "insert-link-symbolic",
                            "Associer aux matières",
                            Box::new(move || {
                                s3.input(OnboardingGuideInput::OpenGroupListsAssociations);
                            }),
                        ),
                    ],
                    Vec::new(),
                )));
        }

        model.sync_dynamic_widgets(&mut widgets, &sender);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        match msg {
            OnboardingGuideInput::Update(params) => {
                self.status = OnboardingStatus::from_params(&params);
            }
            OnboardingGuideInput::SetVisible(visible) => {
                self.visible = visible;
            }
            OnboardingGuideInput::PeriodsActionClicked => {
                let req = match self.status.periods {
                    PeriodsOnboardingState::NoWeeks => self
                        .status
                        .first_period_id
                        .map(DirectEditRequest::EditPeriodDuration),
                    _ => Some(DirectEditRequest::AddPeriod),
                };
                if let Some(req) = req {
                    sender
                        .output(OnboardingGuideOutput::DirectEdit(
                            req,
                            PanelNumbers::Colloscope,
                        ))
                        .unwrap();
                }
            }
            OnboardingGuideInput::AddSubjectClicked => {
                sender
                    .output(OnboardingGuideOutput::DirectEdit(
                        DirectEditRequest::AddSubject,
                        PanelNumbers::Colloscope,
                    ))
                    .unwrap();
            }
            OnboardingGuideInput::AddTeacherClicked => {
                sender
                    .output(OnboardingGuideOutput::DirectEdit(
                        DirectEditRequest::AddTeacher,
                        PanelNumbers::Colloscope,
                    ))
                    .unwrap();
            }
            OnboardingGuideInput::AddSingleSlotClicked => {
                if let Some(&(subject_id, _)) = self.status.eligible_slot_subjects.first() {
                    sender
                        .output(OnboardingGuideOutput::DirectEdit(
                            DirectEditRequest::AddSlot(subject_id),
                            PanelNumbers::Colloscope,
                        ))
                        .unwrap();
                }
            }
            OnboardingGuideInput::AddSlotForSubject(subject_id) => {
                sender
                    .output(OnboardingGuideOutput::DirectEdit(
                        DirectEditRequest::AddSlot(subject_id),
                        PanelNumbers::Colloscope,
                    ))
                    .unwrap();
            }
            OnboardingGuideInput::AddStudentClicked => {
                sender
                    .output(OnboardingGuideOutput::DirectEdit(
                        DirectEditRequest::AddStudent,
                        PanelNumbers::ColloscopeStudents,
                    ))
                    .unwrap();
            }
            OnboardingGuideInput::GenerateGroupListsClicked => {
                sender
                    .output(OnboardingGuideOutput::GenerateGroupLists)
                    .unwrap();
            }
            OnboardingGuideInput::AddGroupListClicked => {
                sender
                    .output(OnboardingGuideOutput::DirectEdit(
                        DirectEditRequest::AddGroupList,
                        PanelNumbers::ColloscopeGroupLists,
                    ))
                    .unwrap();
            }
            OnboardingGuideInput::NavigatePanel(panel) => {
                sender
                    .output(OnboardingGuideOutput::NavigatePanel(panel))
                    .unwrap();
            }
            OnboardingGuideInput::OpenGroupListsAssociations => {
                sender
                    .output(OnboardingGuideOutput::OpenGroupListsAssociations)
                    .unwrap();
            }
            OnboardingGuideInput::CloseClicked => {
                sender.output(OnboardingGuideOutput::Dismiss).unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, sender: ComponentSender<Self>) {
        // Synchronize highlight classes, icon state classes, and multi-subject
        // slot picker popover items.
        let primary = self.status.primary_step();
        set_css_class(
            &widgets.periods_action_btn,
            "suggested-action",
            primary == OnboardingHighlight::Periods,
        );
        set_css_class(
            &widgets.subjects_action_btn,
            "suggested-action",
            primary == OnboardingHighlight::Subjects,
        );
        set_css_class(
            &widgets.teachers_action_btn,
            "suggested-action",
            primary == OnboardingHighlight::Teachers,
        );
        set_css_class(
            &widgets.slots_action_btn,
            "suggested-action",
            primary == OnboardingHighlight::Slots,
        );
        set_css_class(
            &widgets.slots_action_menu_btn,
            "suggested-action",
            primary == OnboardingHighlight::Slots,
        );
        set_css_class(
            &widgets.students_action_btn,
            "suggested-action",
            primary == OnboardingHighlight::Students,
        );
        set_css_class(
            &widgets.group_lists_action_btn,
            "suggested-action",
            primary == OnboardingHighlight::GroupLists,
        );
        set_css_class(
            &widgets.close_btn,
            "suggested-action",
            primary == OnboardingHighlight::Close,
        );

        set_css_class(
            &widgets.periods_status_icon,
            "success",
            self.status.periods_ready(),
        );
        set_css_class(
            &widgets.periods_status_icon,
            "warning",
            self.status.periods == PeriodsOnboardingState::NoWeeks,
        );
        set_css_class(
            &widgets.periods_status_icon,
            "dimmed",
            self.status.periods == PeriodsOnboardingState::NoPeriods,
        );

        set_css_class(
            &widgets.subjects_status_icon,
            "success",
            self.status.subjects_ready(),
        );
        set_css_class(
            &widgets.subjects_status_icon,
            "dimmed",
            !self.status.subjects_ready(),
        );

        set_css_class(
            &widgets.teachers_status_icon,
            "success",
            self.status.teachers_ready(),
        );
        set_css_class(
            &widgets.teachers_status_icon,
            "dimmed",
            !self.status.teachers_ready(),
        );

        set_css_class(
            &widgets.slots_status_icon,
            "success",
            self.status.slots_ready(),
        );
        set_css_class(
            &widgets.slots_status_icon,
            "dimmed",
            !self.status.slots_ready(),
        );

        set_css_class(
            &widgets.students_status_icon,
            "success",
            self.status.students_ready(),
        );
        set_css_class(
            &widgets.students_status_icon,
            "dimmed",
            !self.status.students_ready(),
        );

        set_css_class(
            &widgets.group_lists_status_icon,
            "success",
            self.status.group_lists_ready(),
        );
        set_css_class(
            &widgets.group_lists_status_icon,
            "dimmed",
            !self.status.group_lists_ready(),
        );

        if *self.slots_picker_subjects.borrow() != self.status.eligible_slot_subjects {
            *self.slots_picker_subjects.borrow_mut() = self.status.eligible_slot_subjects.clone();
            self.rebuild_slots_picker(widgets, &sender);
        }
    }
}

impl OnboardingGuide {
    fn sync_dynamic_widgets(
        &self,
        widgets: &mut OnboardingGuideWidgets,
        sender: &ComponentSender<Self>,
    ) {
        self.rebuild_slots_picker(widgets, sender);
    }

    fn rebuild_slots_picker(
        &self,
        widgets: &mut OnboardingGuideWidgets,
        sender: &ComponentSender<Self>,
    ) {
        while let Some(child) = widgets.slots_picker_box.first_child() {
            widgets.slots_picker_box.remove(&child);
        }
        if self.status.eligible_slot_subjects.len() <= 1 {
            return;
        }
        let heading = gtk::Label::new(Some("Choisir une matière"));
        heading.add_css_class("caption-heading");
        heading.add_css_class("dimmed");
        heading.set_use_markup(false);
        heading.set_halign(gtk::Align::Start);
        heading.set_xalign(0.0);
        heading.set_margin_start(8);
        heading.set_margin_end(8);
        heading.set_margin_top(2);
        heading.set_margin_bottom(2);
        widgets.slots_picker_box.append(&heading);

        for (subject_id, name) in &self.status.eligible_slot_subjects {
            let btn = make_menu_button_row("accessories-dictionary-symbolic", name, false);
            let subject_id = *subject_id;
            let sender = sender.clone();
            let popover_weak = widgets.slots_picker_popover.downgrade();
            btn.connect_clicked(move |_| {
                if let Some(p) = popover_weak.upgrade() {
                    p.popdown();
                }
                sender.input(OnboardingGuideInput::AddSlotForSubject(subject_id));
            });
            widgets.slots_picker_box.append(&btn);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collomatique_state::AppState;
    use collomatique_state::traits::Manager;
    use collomatique_state_colloscopes::group_lists::GroupList;
    use collomatique_state_colloscopes::slots::Slot;
    use collomatique_state_colloscopes::students::Student;
    use collomatique_state_colloscopes::subjects::{
        Subject, SubjectInterrogationParameters, SubjectParameters,
    };
    use collomatique_state_colloscopes::teachers::Teacher;
    use collomatique_state_colloscopes::weeks::WeekDesc;
    use collomatique_state_colloscopes::{
        Data, GroupListOp, NewId, Op, PeriodOp, SlotOp, StudentOp, SubjectOp, TeacherOp, WeekOp,
    };
    use std::collections::BTreeSet;

    fn make_params(state: &AppState<Data, String>) -> Parameters {
        state.get_data().get_inner_data().params.clone()
    }

    fn desc() -> String {
        "test".to_string()
    }

    #[test]
    fn onboarding_status_advances_in_order_b_and_highlights_close_when_complete() {
        let mut status = OnboardingStatus::default();
        assert!(!status.all_ready());
        assert_eq!(status.primary_step(), OnboardingHighlight::Periods);
        assert_eq!(status.periods_action_label(), "Ajouter…");
        assert!(!status.slots_can_add());

        // Period with 0 weeks still highlights Periods with "Modifier…"
        status.periods = PeriodsOnboardingState::NoWeeks;
        assert_eq!(status.primary_step(), OnboardingHighlight::Periods);
        assert_eq!(status.periods_action_label(), "Modifier…");

        // Periods ready -> Subjects
        status.periods = PeriodsOnboardingState::Ready {
            period_count: 1,
            week_count: 10,
        };
        assert_eq!(status.primary_step(), OnboardingHighlight::Subjects);
        assert_eq!(status.periods_action_label(), "Ajouter…");
        assert_eq!(status.periods_summary(), "1 période · 10 semaines");

        // Subjects ready -> Teachers
        status.subject_count = 1;
        status.interrogation_subject_count = 1;
        assert_eq!(status.primary_step(), OnboardingHighlight::Teachers);
        assert_eq!(status.subjects_summary(), "1 matière");

        // Teachers ready -> Slots
        status.teacher_count = 2;
        assert_eq!(status.primary_step(), OnboardingHighlight::Slots);
        assert_eq!(status.teachers_summary(), "2 colleurs");

        // Slots ready -> Students
        status.slot_count = 1;
        assert_eq!(status.primary_step(), OnboardingHighlight::Students);
        assert_eq!(status.slots_summary(), "1 créneau");

        // Students ready -> GroupLists (can now generate automatically)
        status.student_count = 32;
        assert_eq!(status.primary_step(), OnboardingHighlight::GroupLists);
        assert_eq!(status.students_summary(), "32 élèves");
        assert!(status.group_lists_can_generate());

        // GroupLists ready -> Close
        status.group_list_count = 1;
        assert!(status.all_ready());
        assert_eq!(status.primary_step(), OnboardingHighlight::Close);
        assert_eq!(status.group_lists_summary(), "1 liste de groupes");
    }

    #[test]
    fn from_params_counts_entities_and_tracks_eligible_slot_subjects() {
        let mut state = AppState::<Data, String>::new(Data::default());
        let status = OnboardingStatus::from_params(&make_params(&state));
        assert_eq!(status.primary_step(), OnboardingHighlight::Periods);
        assert!(!status.slots_can_add());
        assert_eq!(
            status.slots_action_tooltip(),
            "Ajoutez d'abord une matière avec colles"
        );

        let p1 = match state.apply(Op::Period(PeriodOp::AddFront), desc()).unwrap() {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        };
        let status = OnboardingStatus::from_params(&make_params(&state));
        assert_eq!(status.periods, PeriodsOnboardingState::NoWeeks);
        assert_eq!(status.first_period_id, Some(p1));

        state
            .apply(Op::Week(WeekOp::AddFront(p1, WeekDesc::default())), desc())
            .unwrap();

        let s_maths = match state
            .apply(
                Op::Subject(SubjectOp::AddAfter(
                    None,
                    Subject {
                        parameters: SubjectParameters {
                            name: "Maths".into(),
                            interrogation_parameters: Some(
                                SubjectInterrogationParameters::default(),
                            ),
                        },
                        ..Default::default()
                    },
                )),
                desc(),
            )
            .unwrap()
        {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        };
        let s_phys = match state
            .apply(
                Op::Subject(SubjectOp::AddAfter(
                    Some(s_maths),
                    Subject {
                        parameters: SubjectParameters {
                            name: "Physique".into(),
                            interrogation_parameters: Some(
                                SubjectInterrogationParameters::default(),
                            ),
                        },
                        ..Default::default()
                    },
                )),
                desc(),
            )
            .unwrap()
        {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        };
        state
            .apply(
                Op::Subject(SubjectOp::AddAfter(
                    Some(s_phys),
                    Subject {
                        parameters: SubjectParameters {
                            name: "Info".into(),
                            interrogation_parameters: None,
                        },
                        ..Default::default()
                    },
                )),
                desc(),
            )
            .unwrap();

        let status = OnboardingStatus::from_params(&make_params(&state));
        assert_eq!(status.subject_count, 3);
        assert_eq!(status.interrogation_subject_count, 2);
        assert_eq!(status.primary_step(), OnboardingHighlight::Teachers);
        assert_eq!(status.slots_action_tooltip(), "Ajoutez d'abord un colleur");

        // Teacher without subject -> still not eligible to add a slot
        state
            .apply(Op::Teacher(TeacherOp::Add(Teacher::default())), desc())
            .unwrap();
        let status = OnboardingStatus::from_params(&make_params(&state));
        assert_eq!(status.primary_step(), OnboardingHighlight::Slots);
        assert!(!status.slots_can_add());
        assert_eq!(
            status.slots_action_tooltip(),
            "Associez d'abord un colleur à une matière avec colles"
        );

        // Teacher linked to Maths -> 1 eligible subject (direct button, no picker)
        let mut t1 = Teacher::default();
        t1.subjects = BTreeSet::from([s_maths]);
        let t1_id = match state
            .apply(Op::Teacher(TeacherOp::Add(t1)), desc())
            .unwrap()
        {
            Some(NewId::TeacherId(id)) => id,
            other => panic!("expected TeacherId, got {other:?}"),
        };
        let status = OnboardingStatus::from_params(&make_params(&state));
        assert!(status.slots_can_add());
        assert!(!status.slots_use_subject_picker());
        assert_eq!(
            status.eligible_slot_subjects,
            vec![(s_maths, "Maths".into())]
        );

        // Second teacher linked to Physique -> 2 eligible subjects (picker shown)
        let mut t2 = Teacher::default();
        t2.subjects = BTreeSet::from([s_phys]);
        state
            .apply(Op::Teacher(TeacherOp::Add(t2)), desc())
            .unwrap();
        let status = OnboardingStatus::from_params(&make_params(&state));
        assert!(status.slots_use_subject_picker());
        assert_eq!(
            status.eligible_slot_subjects,
            vec![(s_maths, "Maths".into()), (s_phys, "Physique".into())]
        );

        // Add slot, student, group list -> complete
        state
            .apply(
                Op::Slot(SlotOp::AddAfter(
                    None,
                    Slot {
                        subject_id: s_maths,
                        teacher_id: t1_id,
                        start_time: collomatique_time::SlotStart {
                            weekday: collomatique_time::Weekday(chrono::Weekday::Mon),
                            start_time: collomatique_time::WholeMinuteTime::new(
                                chrono::NaiveTime::from_hms_opt(18, 0, 0).unwrap(),
                            )
                            .unwrap(),
                        },
                        extra_info: String::new(),
                        week_pattern: None,
                        cost: 0,
                    },
                )),
                desc(),
            )
            .unwrap();
        state
            .apply(Op::Student(StudentOp::Add(Student::default())), desc())
            .unwrap();
        state
            .apply(
                Op::GroupList(GroupListOp::Add(GroupList::default())),
                desc(),
            )
            .unwrap();

        let status = OnboardingStatus::from_params(&make_params(&state));
        assert!(status.all_ready());
        assert_eq!(status.primary_step(), OnboardingHighlight::Close);
    }
}
