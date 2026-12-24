use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt,
};
use relm4::factory::FactoryView;
use relm4::gtk;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentParts, ComponentSender, FactorySender};

use collomatique_state_colloscopes::{PeriodId, SubjectId};

use crate::editor::colloscope::{
    SubjectAssociationsSummary, SubjectPeriodAssociationItem, SubjectPeriodItem,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BulkEnrollmentScopeOption {
    pub period_id: Option<PeriodId>,
    pub label: String,
    pub enroll_availability: Result<(), &'static str>,
    pub unenroll_availability: Result<(), &'static str>,
}

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub subject_id: SubjectId,
    pub name: String,
    pub has_interrogations: bool,
    pub summary_line: String,
    pub periodicity_line: Option<String>,
    pub week_pattern_line: Option<String>,
    pub enrollment_line: String,
    pub periods: Vec<SubjectPeriodItem>,
    pub associations_summary: SubjectAssociationsSummary,
    pub bulk_scopes: Vec<BulkEnrollmentScopeOption>,
    pub can_move_left: bool,
    pub can_move_right: bool,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub name: String,
    pub has_interrogations: bool,
    pub summary_line: String,
    pub periodicity_line: Option<String>,
    pub week_pattern_line: Option<String>,
    pub enrollment_line: String,
    pub periods: Vec<SubjectPeriodItem>,
    pub associations_summary: SubjectAssociationsSummary,
    pub bulk_scopes: Vec<BulkEnrollmentScopeOption>,
    pub can_move_left: bool,
    pub can_move_right: bool,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PopoverOpenData),
    Sync(PopoverSyncData),
    Close,
    Closed,
    PeriodToggled(PeriodId, bool),
    EditAssociationsClicked,
    EditClicked,
    BulkScopeSelected(u32),
    EnrollAllClicked,
    UnenrollAllClicked,
    MoveLeftClicked,
    MoveRightClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum PopoverOutput {
    SetPeriodStatus(SubjectId, PeriodId, bool),
    EditAssociations(SubjectId),
    Edit(SubjectId),
    AssignAll {
        subject_id: SubjectId,
        period_id: Option<PeriodId>,
        assigned: bool,
    },
    MoveLeft(SubjectId),
    MoveRight(SubjectId),
    Delete(SubjectId),
    Closed,
}

pub struct Popover {
    open_subject: Option<SubjectId>,
    name: String,
    has_interrogations: bool,
    summary_line: String,
    periodicity_line: Option<String>,
    week_pattern_line: Option<String>,
    enrollment_line: String,
    periods: FactoryVecDeque<PeriodRowEntry>,
    associations_summary: SubjectAssociationsSummary,
    association_rows: FactoryVecDeque<AssociationRowEntry>,
    bulk_scopes: Vec<BulkEnrollmentScopeOption>,
    selected_bulk_scope: Option<PeriodId>,
    scope_labels_cache: Vec<String>,
    scope_model_dirty: bool,
    scope_selection_dirty: bool,
    suppress_scope_dropdown: Rc<Cell<bool>>,
    can_move_left: bool,
    can_move_right: bool,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    reset_scroll: bool,
    suppress_closed: Rc<Cell<bool>>,
}

impl Popover {
    fn selected_bulk_scope_index(&self) -> usize {
        self.bulk_scopes
            .iter()
            .position(|s| s.period_id == self.selected_bulk_scope)
            .unwrap_or(0)
    }

    fn current_bulk_scope(&self) -> Option<&BulkEnrollmentScopeOption> {
        self.bulk_scopes.get(self.selected_bulk_scope_index())
    }

    fn current_enroll_availability(&self) -> Result<(), &'static str> {
        self.current_bulk_scope()
            .map_or(Err("Aucun élève enregistré"), |s| s.enroll_availability)
    }

    fn current_unenroll_availability(&self) -> Result<(), &'static str> {
        self.current_bulk_scope()
            .map_or(Err("Aucun élève inscrit dans cette matière"), |s| {
                s.unenroll_availability
            })
    }

    fn enroll_button_tooltip(&self) -> String {
        match self.current_enroll_availability() {
            Ok(()) => match self.current_bulk_scope() {
                Some(scope) if scope.period_id.is_some() => {
                    if self.bulk_scopes.len() == 1 {
                        format!("Inscrire tous les élèves présents en {}", scope.label)
                    } else {
                        "Inscrire tous les élèves présents sur cette période".to_string()
                    }
                }
                _ => {
                    "Inscrire tous les élèves présents sur toutes les périodes actives".to_string()
                }
            },
            Err(reason) => reason.to_string(),
        }
    }

    fn unenroll_button_tooltip(&self) -> String {
        match self.current_unenroll_availability() {
            Ok(()) => match self.current_bulk_scope() {
                Some(scope) if scope.period_id.is_some() => {
                    if self.bulk_scopes.len() == 1 {
                        format!("Désinscrire tous les élèves en {}", scope.label)
                    } else {
                        "Désinscrire tous les élèves sur cette période".to_string()
                    }
                }
                _ => "Désinscrire tous les élèves sur toutes les périodes".to_string(),
            },
            Err(reason) => reason.to_string(),
        }
    }

    fn sync_association_rows(&mut self) {
        match &self.associations_summary {
            SubjectAssociationsSummary::PerPeriod(items) => {
                crate::tools::factories::update_vec_deque(
                    &mut self.association_rows,
                    items.iter().cloned(),
                    AssociationRowInput::UpdateData,
                );
            }
            _ => {
                crate::tools::factories::update_vec_deque(
                    &mut self.association_rows,
                    std::iter::empty(),
                    AssociationRowInput::UpdateData,
                );
            }
        }
    }

    fn trigger_action(
        &mut self,
        root: &gtk::Popover,
        sender: &ComponentSender<Self>,
        build_output: impl FnOnce(SubjectId) -> PopoverOutput,
    ) {
        let Some(subject_id) = self.open_subject.take() else {
            return;
        };
        self.suppress_closed.set(true);
        root.popdown();
        self.suppress_closed.set(false);
        sender.output(PopoverOutput::Closed).unwrap();
        sender.output(build_output(subject_id)).unwrap();
    }
}

#[relm4::component(pub)]
impl Component for Popover {
    type Init = ();
    type Input = PopoverInput;
    type Output = PopoverOutput;
    type CommandOutput = ();

    view! {
        #[root]
        root_popover = gtk::Popover {
            set_autohide: false,
            set_has_arrow: true,
            set_width_request: 280,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 8,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 10,
                set_margin_end: 10,

                // Header (subject name + edit icon button, then params + enrollment summary)
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,
                    set_margin_start: 4,
                    set_margin_end: 4,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 6,

                        gtk::Label {
                            add_css_class: "heading",
                            set_use_markup: false,
                            set_hexpand: true,
                            set_halign: gtk::Align::Start,
                            set_valign: gtk::Align::Center,
                            set_xalign: 0.0,
                            set_ellipsize: pango::EllipsizeMode::End,
                            set_max_width_chars: 22,
                            #[watch]
                            set_label: &model.name,
                            #[watch]
                            set_tooltip_text: Some(&model.name),
                        },

                        gtk::Button {
                            set_icon_name: "document-edit-symbolic",
                            add_css_class: "flat",
                            add_css_class: "circular",
                            set_valign: gtk::Align::Center,
                            set_tooltip_text: Some("Modifier les paramètres de la matière"),
                            connect_clicked => PopoverInput::EditClicked,
                        },
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_wrap: true,
                        set_wrap_mode: pango::WrapMode::WordChar,
                        set_max_width_chars: 36,
                        #[watch]
                        set_label: &model.summary_line,
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_wrap: true,
                        set_wrap_mode: pango::WrapMode::WordChar,
                        set_max_width_chars: 36,
                        #[watch]
                        set_visible: model.periodicity_line.is_some(),
                        #[watch]
                        set_label: model.periodicity_line.as_deref().unwrap_or(""),
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        set_max_width_chars: 36,
                        #[watch]
                        set_visible: model.week_pattern_line.is_some(),
                        #[watch]
                        set_label: model.week_pattern_line.as_deref().unwrap_or(""),
                        #[watch]
                        set_tooltip_text: model.week_pattern_line.as_deref(),
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_wrap: true,
                        set_wrap_mode: pango::WrapMode::WordChar,
                        set_max_width_chars: 36,
                        set_margin_top: 2,
                        #[watch]
                        set_label: &model.enrollment_line,
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                    #[watch]
                    set_visible: !model.periods.is_empty(),
                },

                // Active periods section
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 4,
                    #[watch]
                    set_visible: !model.periods.is_empty(),

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_margin_start: 4,
                        set_label: "Périodes actives",
                    },

                    #[name(periods_scrolled)]
                    gtk::ScrolledWindow {
                        set_hexpand: true,
                        set_propagate_natural_height: true,
                        set_max_content_height: 160,
                        set_hscrollbar_policy: gtk::PolicyType::Never,
                        #[watch]
                        set_vscrollbar_policy: if model.periods.len() > 4 {
                            gtk::PolicyType::Automatic
                        } else {
                            gtk::PolicyType::Never
                        },

                        #[local_ref]
                        periods_widget -> gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,
                        },
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                    #[watch]
                    set_visible: !model.periods.is_empty() && model.has_interrogations,
                },

                // Group lists associations summary section (only for interrogation subjects)
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 4,
                    #[watch]
                    set_visible: !model.periods.is_empty() && model.has_interrogations,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 6,
                        set_margin_start: 4,

                        gtk::Label {
                            add_css_class: "dimmed",
                            add_css_class: "caption",
                            set_use_markup: false,
                            set_hexpand: true,
                            set_halign: gtk::Align::Start,
                            set_valign: gtk::Align::Center,
                            set_xalign: 0.0,
                            set_label: "Listes de groupes",
                        },

                        gtk::Button {
                            set_icon_name: "document-edit-symbolic",
                            add_css_class: "flat",
                            add_css_class: "circular",
                            set_valign: gtk::Align::Center,
                            set_tooltip_text: Some("Modifier les listes de groupes associées"),
                            connect_clicked => PopoverInput::EditAssociationsClicked,
                        },
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_margin_start: 4,
                        set_margin_end: 4,
                        set_label: "Aucune période active",
                        #[watch]
                        set_visible: matches!(
                            model.associations_summary,
                            SubjectAssociationsSummary::NoActivePeriods
                        ),
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_margin_start: 4,
                        set_margin_end: 4,
                        set_label: "Aucune liste associée",
                        #[watch]
                        set_visible: matches!(
                            model.associations_summary,
                            SubjectAssociationsSummary::UniformUnassigned
                        ),
                    },

                    gtk::Label {
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_margin_start: 4,
                        set_margin_end: 4,
                        set_ellipsize: pango::EllipsizeMode::End,
                        set_max_width_chars: 36,
                        #[watch]
                        set_visible: matches!(
                            model.associations_summary,
                            SubjectAssociationsSummary::UniformAssigned { .. }
                        ),
                        #[watch]
                        set_label: model
                            .associations_summary
                            .uniform_assigned_text()
                            .as_deref()
                            .unwrap_or(""),
                        #[watch]
                        set_tooltip_text: model
                            .associations_summary
                            .uniform_assigned_text()
                            .as_deref(),
                    },

                    #[name(associations_scrolled)]
                    gtk::ScrolledWindow {
                        set_hexpand: true,
                        set_propagate_natural_height: true,
                        set_max_content_height: 120,
                        set_hscrollbar_policy: gtk::PolicyType::Never,
                        #[watch]
                        set_visible: matches!(
                            model.associations_summary,
                            SubjectAssociationsSummary::PerPeriod(_)
                        ),
                        #[watch]
                        set_vscrollbar_policy: if model.association_rows.len() > 4 {
                            gtk::PolicyType::Automatic
                        } else {
                            gtk::PolicyType::Never
                        },

                        #[local_ref]
                        associations_widget -> gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,
                        },
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Bulk enrollment actions
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

                    #[name(bulk_scope_dropdown)]
                    gtk::DropDown {
                        set_hexpand: true,
                        set_margin_start: 4,
                        set_margin_end: 4,
                        set_margin_bottom: 4,
                        set_tooltip_text: Some("Portée des inscriptions groupées"),
                        #[watch]
                        set_visible: model.bulk_scopes.len() > 2,
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.current_enroll_availability().is_ok(),
                        #[watch]
                        set_tooltip_text: Some(&model.enroll_button_tooltip()),
                        connect_clicked => PopoverInput::EnrollAllClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("object-select-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Inscrire tous les élèves",
                            },
                        },
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.current_unenroll_availability().is_ok(),
                        #[watch]
                        set_tooltip_text: Some(&model.unenroll_button_tooltip()),
                        connect_clicked => PopoverInput::UnenrollAllClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("edit-clear-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Désinscrire tous les élèves",
                            },
                        },
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Order actions
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.can_move_left,
                        #[watch]
                        set_tooltip_text: Some(if model.can_move_left {
                            "Déplacer la matière vers la gauche"
                        } else {
                            "Première matière"
                        }),
                        connect_clicked => PopoverInput::MoveLeftClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("go-previous-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Déplacer à gauche",
                            },
                        },
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.can_move_right,
                        #[watch]
                        set_tooltip_text: Some(if model.can_move_right {
                            "Déplacer la matière vers la droite"
                        } else {
                            "Dernière matière"
                        }),
                        connect_clicked => PopoverInput::MoveRightClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("go-next-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Déplacer à droite",
                            },
                        },
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Destructive action
                gtk::Button {
                    add_css_class: "flat",
                    add_css_class: "error",
                    set_hexpand: true,
                    set_tooltip_text: Some("Supprimer cette matière"),
                    connect_clicked => PopoverInput::DeleteClicked,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 8,

                        gtk::Image {
                            set_icon_name: Some("user-trash-symbolic"),
                        },

                        gtk::Label {
                            set_use_markup: false,
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_label: "Supprimer la matière",
                        },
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
        let periods = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                PeriodRowOutput::Toggled(period_id, active) => {
                    PopoverInput::PeriodToggled(period_id, active)
                }
            });

        let association_rows = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .detach();

        let suppress_closed = Rc::new(Cell::new(false));
        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&suppress_closed);
            root.connect_closed(move |_| {
                if !suppress.get() {
                    input_sender.emit(PopoverInput::Closed);
                }
            });
        }

        let key_controller = gtk::EventControllerKey::new();
        {
            let popover_weak = root.downgrade();
            key_controller.connect_key_pressed(move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    if let Some(popover) = popover_weak.upgrade() {
                        popover.popdown();
                    }
                    gtk::glib::Propagation::Stop
                } else {
                    gtk::glib::Propagation::Proceed
                }
            });
        }
        root.add_controller(key_controller);

        let suppress_scope_dropdown = Rc::new(Cell::new(false));
        let model = Self {
            open_subject: None,
            name: String::new(),
            has_interrogations: false,
            summary_line: String::new(),
            periodicity_line: None,
            week_pattern_line: None,
            enrollment_line: String::new(),
            periods,
            associations_summary: SubjectAssociationsSummary::NoActivePeriods,
            association_rows,
            bulk_scopes: Vec::new(),
            selected_bulk_scope: None,
            scope_labels_cache: Vec::new(),
            scope_model_dirty: false,
            scope_selection_dirty: false,
            suppress_scope_dropdown: Rc::clone(&suppress_scope_dropdown),
            can_move_left: false,
            can_move_right: false,
            pending_popup: None,
            pending_popdown: false,
            reset_scroll: false,
            suppress_closed,
        };

        let periods_widget = model.periods.widget();
        let associations_widget = model.association_rows.widget();
        let widgets = view_output!();

        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&suppress_scope_dropdown);
            widgets
                .bulk_scope_dropdown
                .connect_selected_notify(move |dd| {
                    if !suppress.get() {
                        input_sender.emit(PopoverInput::BulkScopeSelected(dd.selected()));
                    }
                });
        }

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.pending_popup = None;
        self.pending_popdown = false;
        self.reset_scroll = false;
        self.scope_model_dirty = false;
        self.scope_selection_dirty = false;

        match msg {
            PopoverInput::Open(data) => {
                self.open_subject = Some(data.subject_id);
                self.name = data.name;
                self.has_interrogations = data.has_interrogations;
                self.summary_line = data.summary_line;
                self.periodicity_line = data.periodicity_line;
                self.week_pattern_line = data.week_pattern_line;
                self.enrollment_line = data.enrollment_line;
                crate::tools::factories::update_vec_deque(
                    &mut self.periods,
                    data.periods.into_iter(),
                    PeriodRowInput::UpdateData,
                );
                self.associations_summary = data.associations_summary;
                self.sync_association_rows();
                self.bulk_scopes = data.bulk_scopes;
                self.selected_bulk_scope = self.bulk_scopes.first().and_then(|s| s.period_id);
                let new_labels: Vec<String> =
                    self.bulk_scopes.iter().map(|s| s.label.clone()).collect();
                if new_labels != self.scope_labels_cache {
                    self.scope_labels_cache = new_labels;
                    self.scope_model_dirty = true;
                }
                self.scope_selection_dirty = true;
                self.can_move_left = data.can_move_left;
                self.can_move_right = data.can_move_right;
                self.reset_scroll = true;
                self.pending_popup = Some(data.pointing_to);
            }
            PopoverInput::Sync(data) => {
                if self.open_subject.is_none() {
                    return;
                }
                self.name = data.name;
                self.has_interrogations = data.has_interrogations;
                self.summary_line = data.summary_line;
                self.periodicity_line = data.periodicity_line;
                self.week_pattern_line = data.week_pattern_line;
                self.enrollment_line = data.enrollment_line;
                crate::tools::factories::update_vec_deque(
                    &mut self.periods,
                    data.periods.into_iter(),
                    PeriodRowInput::UpdateData,
                );
                self.associations_summary = data.associations_summary;
                self.sync_association_rows();
                self.bulk_scopes = data.bulk_scopes;
                if self.bulk_scopes.len() <= 2
                    || !self
                        .bulk_scopes
                        .iter()
                        .any(|s| s.period_id == self.selected_bulk_scope)
                {
                    self.selected_bulk_scope = self.bulk_scopes.first().and_then(|s| s.period_id);
                }
                // Always verify dropdown visual index against the current period order
                // (post_view only calls set_selected when the index actually changed).
                self.scope_selection_dirty = true;
                let new_labels: Vec<String> =
                    self.bulk_scopes.iter().map(|s| s.label.clone()).collect();
                if new_labels != self.scope_labels_cache {
                    self.scope_labels_cache = new_labels;
                    self.scope_model_dirty = true;
                }
                self.can_move_left = data.can_move_left;
                self.can_move_right = data.can_move_right;
            }
            PopoverInput::Close => {
                if self.open_subject.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            PopoverInput::Closed => {
                if !root.is_visible() && self.open_subject.take().is_some() {
                    sender.output(PopoverOutput::Closed).unwrap();
                }
            }
            PopoverInput::PeriodToggled(period_id, active) => {
                let Some(subject_id) = self.open_subject else {
                    return;
                };
                sender
                    .output(PopoverOutput::SetPeriodStatus(
                        subject_id, period_id, active,
                    ))
                    .unwrap();
            }
            PopoverInput::EditAssociationsClicked => {
                self.trigger_action(root, &sender, PopoverOutput::EditAssociations);
            }
            PopoverInput::EditClicked => {
                self.trigger_action(root, &sender, PopoverOutput::Edit);
            }
            PopoverInput::BulkScopeSelected(idx) => {
                if let Some(scope) = self.bulk_scopes.get(idx as usize) {
                    self.selected_bulk_scope = scope.period_id;
                }
            }
            PopoverInput::EnrollAllClicked => {
                let Some(subject_id) = self.open_subject else {
                    return;
                };
                if self.current_enroll_availability().is_err() {
                    return;
                }
                let period_id = self.current_bulk_scope().and_then(|s| s.period_id);
                sender
                    .output(PopoverOutput::AssignAll {
                        subject_id,
                        period_id,
                        assigned: true,
                    })
                    .unwrap();
            }
            PopoverInput::UnenrollAllClicked => {
                let Some(subject_id) = self.open_subject else {
                    return;
                };
                if self.current_unenroll_availability().is_err() {
                    return;
                }
                let period_id = self.current_bulk_scope().and_then(|s| s.period_id);
                sender
                    .output(PopoverOutput::AssignAll {
                        subject_id,
                        period_id,
                        assigned: false,
                    })
                    .unwrap();
            }
            PopoverInput::MoveLeftClicked => {
                if !self.can_move_left {
                    return;
                }
                self.trigger_action(root, &sender, PopoverOutput::MoveLeft);
            }
            PopoverInput::MoveRightClicked => {
                if !self.can_move_right {
                    return;
                }
                self.trigger_action(root, &sender, PopoverOutput::MoveRight);
            }
            PopoverInput::DeleteClicked => {
                self.trigger_action(root, &sender, PopoverOutput::Delete);
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.scope_model_dirty {
            self.suppress_scope_dropdown.set(true);
            let refs: Vec<&str> = self.scope_labels_cache.iter().map(String::as_str).collect();
            let list = gtk::StringList::new(&refs);
            widgets.bulk_scope_dropdown.set_model(Some(&list));
            let target_idx = self.selected_bulk_scope_index() as u32;
            if widgets.bulk_scope_dropdown.selected() != target_idx {
                widgets.bulk_scope_dropdown.set_selected(target_idx);
            }
            self.suppress_scope_dropdown.set(false);
        } else if self.scope_selection_dirty {
            let target_idx = self.selected_bulk_scope_index() as u32;
            if widgets.bulk_scope_dropdown.selected() != target_idx {
                self.suppress_scope_dropdown.set(true);
                widgets.bulk_scope_dropdown.set_selected(target_idx);
                self.suppress_scope_dropdown.set(false);
            }
        }
        if self.reset_scroll {
            widgets.periods_scrolled.vadjustment().set_value(0.0);
            widgets.associations_scrolled.vadjustment().set_value(0.0);
        }
        if let Some(rect) = self.pending_popup {
            widgets.root_popover.set_pointing_to(Some(&rect));
            widgets.root_popover.popup();
        } else if self.pending_popdown {
            self.suppress_closed.set(true);
            widgets.root_popover.popdown();
            self.suppress_closed.set(false);
        }
    }
}

#[derive(Debug)]
struct PeriodRowEntry {
    data: SubjectPeriodItem,
    switch_dirty: bool,
    suppress_switch: Rc<Cell<bool>>,
}

#[derive(Debug, Clone)]
enum PeriodRowInput {
    UpdateData(SubjectPeriodItem),
    Toggled(bool),
}

#[derive(Debug)]
enum PeriodRowOutput {
    Toggled(PeriodId, bool),
}

#[relm4::factory]
impl FactoryComponent for PeriodRowEntry {
    type Init = SubjectPeriodItem;
    type Input = PeriodRowInput;
    type Output = PeriodRowOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Horizontal,
            set_spacing: 8,
            set_margin_start: 4,
            set_margin_end: 4,
            set_margin_top: 2,
            set_margin_bottom: 2,
            set_valign: gtk::Align::Center,

            #[name(label)]
            gtk::Label {
                set_use_markup: false,
                set_hexpand: true,
                set_halign: gtk::Align::Fill,
                set_xalign: 0.0,
                set_valign: gtk::Align::Center,
                set_ellipsize: pango::EllipsizeMode::End,
                #[watch]
                set_label: &self.data.label,
                #[watch]
                set_tooltip_text: Some(&self.data.tooltip),
            },

            #[name(switch)]
            gtk::Switch {
                set_valign: gtk::Align::Center,
                #[watch]
                set_tooltip_text: Some(if self.data.active {
                    "Désactiver la matière pour cette période"
                } else {
                    "Réactiver la matière pour cette période"
                }),
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self {
            data,
            switch_dirty: true,
            suppress_switch: Rc::new(Cell::new(false)),
        }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let widgets = view_output!();

        self.suppress_switch.set(true);
        widgets.switch.set_active(self.data.active);
        self.suppress_switch.set(false);

        if !self.data.active {
            widgets.label.add_css_class("dimmed");
        }

        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&self.suppress_switch);
            widgets.switch.connect_state_set(move |_sw, state| {
                if !suppress.get() {
                    input_sender.emit(PeriodRowInput::Toggled(state));
                }
                gtk::glib::Propagation::Proceed
            });
        }

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        self.switch_dirty = false;
        match msg {
            PeriodRowInput::UpdateData(new_data) => {
                if self.data.active != new_data.active {
                    self.switch_dirty = true;
                }
                self.data = new_data;
            }
            PeriodRowInput::Toggled(active) => {
                if self.data.active == active {
                    return;
                }
                self.data.active = active;
                sender
                    .output(PeriodRowOutput::Toggled(self.data.period_id, active))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.switch_dirty || widgets.switch.is_active() != self.data.active {
            self.suppress_switch.set(true);
            widgets.switch.set_active(self.data.active);
            self.suppress_switch.set(false);
        }
        if self.data.active {
            widgets.label.remove_css_class("dimmed");
        } else {
            widgets.label.add_css_class("dimmed");
        }
    }
}

#[derive(Debug)]
struct AssociationRowEntry {
    data: SubjectPeriodAssociationItem,
}

#[derive(Debug, Clone)]
enum AssociationRowInput {
    UpdateData(SubjectPeriodAssociationItem),
}

#[relm4::factory]
impl FactoryComponent for AssociationRowEntry {
    type Init = SubjectPeriodAssociationItem;
    type Input = AssociationRowInput;
    type Output = ();
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Horizontal,
            set_spacing: 8,
            set_margin_start: 4,
            set_margin_end: 4,
            set_margin_top: 2,
            set_margin_bottom: 2,
            set_valign: gtk::Align::Center,

            gtk::Label {
                set_use_markup: false,
                set_halign: gtk::Align::Start,
                set_xalign: 0.0,
                set_valign: gtk::Align::Center,
                #[watch]
                set_label: &self.data.period_label,
                #[watch]
                set_tooltip_text: Some(&self.data.period_tooltip),
            },

            #[name(list_label)]
            gtk::Label {
                set_use_markup: false,
                set_hexpand: true,
                set_halign: gtk::Align::End,
                set_xalign: 1.0,
                set_valign: gtk::Align::Center,
                set_ellipsize: pango::EllipsizeMode::End,
                set_max_width_chars: 20,
                #[watch]
                set_label: self.data.group_list_name.as_deref().unwrap_or("Aucune"),
                #[watch]
                set_tooltip_text: Some(
                    self.data
                        .group_list_name
                        .as_deref()
                        .unwrap_or("Aucune liste associée"),
                ),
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
        _sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let widgets = view_output!();
        if self.data.group_list_name.is_none() {
            widgets.list_label.add_css_class("dimmed");
        }
        widgets
    }

    fn update(&mut self, msg: Self::Input, _sender: FactorySender<Self>) {
        match msg {
            AssociationRowInput::UpdateData(new_data) => {
                self.data = new_data;
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.data.group_list_name.is_some() {
            widgets.list_label.remove_css_class("dimmed");
        } else {
            widgets.list_label.add_css_class("dimmed");
        }
    }
}
