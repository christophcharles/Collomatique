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

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::{GroupListId, PeriodId, SubjectId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectPeriodItem {
    pub period_id: PeriodId,
    pub label: String,
    pub tooltip: String,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectPeriodAssociationItem {
    pub period_id: PeriodId,
    pub period_label: String,
    pub period_tooltip: String,
    pub group_list_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SubjectAssociationsSummary {
    #[default]
    NoActivePeriods,
    UniformAssigned {
        name: String,
        scope_note: Option<&'static str>,
    },
    UniformUnassigned,
    PerPeriod(Vec<SubjectPeriodAssociationItem>),
}

impl SubjectAssociationsSummary {
    pub fn from_document(params: &Parameters, subject_id: SubjectId) -> Self {
        let Some(subject) = params.subjects.find_subject(subject_id) else {
            return Self::NoActivePeriods;
        };

        let mut total_periods = 0usize;
        let mut active_entries: Vec<(Option<GroupListId>, SubjectPeriodAssociationItem)> =
            Vec::new();

        for (idx, period_id) in params.periods.period_ids().enumerate() {
            total_periods += 1;
            if subject.excluded_periods.contains(&period_id) {
                continue;
            }

            let rendered = collomatique_ui_text::rendering::render_period(
                &params.periods,
                &params.weeks,
                period_id,
            )
            .unwrap_or_else(|_| (idx + 1).to_string());

            let assigned = params
                .group_lists
                .subjects_associations
                .get(&(period_id, subject_id))
                .copied()
                .and_then(|gl_id| {
                    params
                        .group_lists
                        .group_list_map
                        .get(&gl_id)
                        .map(|gl| (gl_id, gl.params().name.clone()))
                });

            let (group_list_id, group_list_name) = match assigned {
                Some((gl_id, name)) => (Some(gl_id), Some(name)),
                None => (None, None),
            };

            active_entries.push((
                group_list_id,
                SubjectPeriodAssociationItem {
                    period_id,
                    period_label: format!("Période {}", idx + 1),
                    period_tooltip: format!("Période {rendered}"),
                    group_list_name,
                },
            ));
        }

        if active_entries.is_empty() {
            return Self::NoActivePeriods;
        }

        let first_id = active_entries[0].0;
        let all_same = active_entries.iter().all(|(gl_id, _)| *gl_id == first_id);

        if all_same {
            match first_id {
                None => Self::UniformUnassigned,
                Some(_) => {
                    let name = active_entries[0]
                        .1
                        .group_list_name
                        .clone()
                        .unwrap_or_default();
                    let scope_note = if active_entries.len() == 1 {
                        None
                    } else if active_entries.len() == total_periods {
                        Some("toutes les périodes")
                    } else {
                        Some("toutes les périodes actives")
                    };
                    Self::UniformAssigned { name, scope_note }
                }
            }
        } else {
            Self::PerPeriod(active_entries.into_iter().map(|(_, item)| item).collect())
        }
    }

    pub fn uniform_assigned_text(&self) -> Option<String> {
        match self {
            Self::UniformAssigned {
                name,
                scope_note: Some(note),
            } => Some(format!("{name} ({note})")),
            Self::UniformAssigned {
                name,
                scope_note: None,
            } => Some(name.clone()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub subject_id: SubjectId,
    pub name: String,
    pub summary_line: String,
    pub periodicity_line: String,
    pub week_pattern_line: Option<String>,
    pub periods: Vec<SubjectPeriodItem>,
    pub associations_summary: SubjectAssociationsSummary,
    pub has_eligible_teacher: bool,
    pub can_move_up: bool,
    pub can_move_down: bool,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub name: String,
    pub summary_line: String,
    pub periodicity_line: String,
    pub week_pattern_line: Option<String>,
    pub periods: Vec<SubjectPeriodItem>,
    pub associations_summary: SubjectAssociationsSummary,
    pub has_eligible_teacher: bool,
    pub can_move_up: bool,
    pub can_move_down: bool,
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
    AddSlotClicked,
    MoveUpClicked,
    MoveDownClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum PopoverOutput {
    SetPeriodStatus(SubjectId, PeriodId, bool),
    EditAssociations(SubjectId),
    Edit(SubjectId),
    AddSlot(SubjectId),
    MoveUp(SubjectId),
    MoveDown(SubjectId),
    Delete(SubjectId),
    Closed,
}

pub struct Popover {
    open_subject: Option<SubjectId>,
    name: String,
    summary_line: String,
    periodicity_line: String,
    week_pattern_line: Option<String>,
    periods: FactoryVecDeque<PeriodRowEntry>,
    associations_summary: SubjectAssociationsSummary,
    association_rows: FactoryVecDeque<AssociationRowEntry>,
    has_eligible_teacher: bool,
    can_move_up: bool,
    can_move_down: bool,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    reset_scroll: bool,
    suppress_closed: Rc<Cell<bool>>,
}

impl Popover {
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

                // Header (subject name + add-slot/edit icon buttons, then summary + periodicity + optional week pattern)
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
                            set_max_width_chars: 20,
                            #[watch]
                            set_label: &model.name,
                            #[watch]
                            set_tooltip_text: Some(&model.name),
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 2,
                            set_valign: gtk::Align::Center,

                            gtk::Button {
                                set_icon_name: "list-add-symbolic",
                                add_css_class: "flat",
                                add_css_class: "circular",
                                #[watch]
                                set_sensitive: model.has_eligible_teacher,
                                #[watch]
                                set_tooltip_text: Some(if model.has_eligible_teacher {
                                    "Ajouter un créneau de colle pour cette matière"
                                } else {
                                    "Associez d'abord un colleur à cette matière"
                                }),
                                connect_clicked => PopoverInput::AddSlotClicked,
                            },

                            gtk::Button {
                                set_icon_name: "document-edit-symbolic",
                                add_css_class: "flat",
                                add_css_class: "circular",
                                set_tooltip_text: Some("Modifier les paramètres de la matière"),
                                connect_clicked => PopoverInput::EditClicked,
                            },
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
                        set_label: &model.periodicity_line,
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
                    set_visible: !model.periods.is_empty(),
                },

                // Group lists associations summary section
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 4,
                    #[watch]
                    set_visible: !model.periods.is_empty(),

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

                // Actions
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.can_move_up,
                        #[watch]
                        set_tooltip_text: Some(if model.can_move_up {
                            "Monter la matière"
                        } else {
                            "Première matière du colloscope"
                        }),
                        connect_clicked => PopoverInput::MoveUpClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("go-up-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Monter",
                            },
                        },
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.can_move_down,
                        #[watch]
                        set_tooltip_text: Some(if model.can_move_down {
                            "Descendre la matière"
                        } else {
                            "Dernière matière du colloscope"
                        }),
                        connect_clicked => PopoverInput::MoveDownClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("go-down-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Descendre",
                            },
                        },
                    },

                    gtk::Separator {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_margin_top: 4,
                        set_margin_bottom: 4,
                    },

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

        let model = Self {
            open_subject: None,
            name: String::new(),
            summary_line: String::new(),
            periodicity_line: String::new(),
            week_pattern_line: None,
            periods,
            associations_summary: SubjectAssociationsSummary::NoActivePeriods,
            association_rows,
            has_eligible_teacher: false,
            can_move_up: false,
            can_move_down: false,
            pending_popup: None,
            pending_popdown: false,
            reset_scroll: false,
            suppress_closed,
        };

        let periods_widget = model.periods.widget();
        let associations_widget = model.association_rows.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.pending_popup = None;
        self.pending_popdown = false;
        self.reset_scroll = false;

        match msg {
            PopoverInput::Open(data) => {
                self.open_subject = Some(data.subject_id);
                self.name = data.name;
                self.summary_line = data.summary_line;
                self.periodicity_line = data.periodicity_line;
                self.week_pattern_line = data.week_pattern_line;
                crate::tools::factories::update_vec_deque(
                    &mut self.periods,
                    data.periods.into_iter(),
                    PeriodRowInput::UpdateData,
                );
                self.associations_summary = data.associations_summary;
                self.sync_association_rows();
                self.has_eligible_teacher = data.has_eligible_teacher;
                self.can_move_up = data.can_move_up;
                self.can_move_down = data.can_move_down;
                self.reset_scroll = true;
                self.pending_popup = Some(data.pointing_to);
            }
            PopoverInput::Sync(data) => {
                if self.open_subject.is_none() {
                    return;
                }
                self.name = data.name;
                self.summary_line = data.summary_line;
                self.periodicity_line = data.periodicity_line;
                self.week_pattern_line = data.week_pattern_line;
                crate::tools::factories::update_vec_deque(
                    &mut self.periods,
                    data.periods.into_iter(),
                    PeriodRowInput::UpdateData,
                );
                self.associations_summary = data.associations_summary;
                self.sync_association_rows();
                self.has_eligible_teacher = data.has_eligible_teacher;
                self.can_move_up = data.can_move_up;
                self.can_move_down = data.can_move_down;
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
            PopoverInput::AddSlotClicked => {
                if !self.has_eligible_teacher {
                    return;
                }
                self.trigger_action(root, &sender, PopoverOutput::AddSlot);
            }
            PopoverInput::MoveUpClicked => {
                if !self.can_move_up {
                    return;
                }
                self.trigger_action(root, &sender, PopoverOutput::MoveUp);
            }
            PopoverInput::MoveDownClicked => {
                if !self.can_move_down {
                    return;
                }
                self.trigger_action(root, &sender, PopoverOutput::MoveDown);
            }
            PopoverInput::DeleteClicked => {
                self.trigger_action(root, &sender, PopoverOutput::Delete);
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use collomatique_state::InMemoryData;
    use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
    use collomatique_state_colloscopes::ids::{GroupListId, NewId, PeriodId, SubjectId};
    use collomatique_state_colloscopes::subjects::{
        Subject, SubjectInterrogationParameters, SubjectParameters,
    };
    use collomatique_state_colloscopes::{Data, GroupListOp, Op, PeriodOp, SubjectOp};

    use super::*;

    fn apply(data: &mut Data, op: Op) -> Option<NewId> {
        let (annotated, new_id) = data.annotate(op);
        data.apply(&annotated)
            .unwrap_or_else(|e| panic!("test setup op failed: {e}"));
        new_id
    }

    fn add_period_after(data: &mut Data, after: Option<PeriodId>) -> PeriodId {
        let op = match after {
            None => PeriodOp::AddFront,
            Some(prev) => PeriodOp::AddAfter(prev),
        };
        match apply(data, Op::Period(op)) {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        }
    }

    fn add_subject(data: &mut Data, name: &str, excluded_periods: BTreeSet<PeriodId>) -> SubjectId {
        match apply(
            data,
            Op::Subject(SubjectOp::AddAfter(
                None,
                Subject {
                    parameters: SubjectParameters {
                        name: name.into(),
                        interrogation_parameters: Some(SubjectInterrogationParameters::default()),
                    },
                    excluded_periods,
                    week_pattern: None,
                },
            )),
        ) {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        }
    }

    fn add_group_list(data: &mut Data, name: &str) -> GroupListId {
        match apply(
            data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: name.into(),
                    ..Default::default()
                },
            ))),
        ) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        }
    }

    #[test]
    fn summary_no_active_periods_when_all_excluded_or_no_periods() {
        let mut data = Data::new();
        let s_empty = add_subject(&mut data, "Maths", BTreeSet::new());
        assert_eq!(
            SubjectAssociationsSummary::from_document(&data.get_inner_data().params, s_empty),
            SubjectAssociationsSummary::NoActivePeriods
        );

        let p1 = add_period_after(&mut data, None);
        let p2 = add_period_after(&mut data, Some(p1));
        let s_inactive = add_subject(&mut data, "Physique", BTreeSet::from([p1, p2]));
        assert_eq!(
            SubjectAssociationsSummary::from_document(&data.get_inner_data().params, s_inactive),
            SubjectAssociationsSummary::NoActivePeriods
        );
    }

    #[test]
    fn summary_single_active_period_assigned_and_unassigned() {
        let mut data = Data::new();
        let p1 = add_period_after(&mut data, None);
        let p2 = add_period_after(&mut data, Some(p1));
        let subj = add_subject(&mut data, "Maths", BTreeSet::from([p2]));
        let gl = add_group_list(&mut data, "Trinômes A");

        assert_eq!(
            SubjectAssociationsSummary::from_document(&data.get_inner_data().params, subj),
            SubjectAssociationsSummary::UniformUnassigned
        );

        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(p1, subj, Some(gl))),
        );
        let summary =
            SubjectAssociationsSummary::from_document(&data.get_inner_data().params, subj);
        assert_eq!(
            summary,
            SubjectAssociationsSummary::UniformAssigned {
                name: "Trinômes A".into(),
                scope_note: None,
            }
        );
        assert_eq!(
            summary.uniform_assigned_text().as_deref(),
            Some("Trinômes A")
        );
    }

    #[test]
    fn summary_multiple_active_periods_uniform_all_active_vs_some_inactive() {
        let mut data = Data::new();
        let p1 = add_period_after(&mut data, None);
        let p2 = add_period_after(&mut data, Some(p1));
        let p3 = add_period_after(&mut data, Some(p2));
        let gl = add_group_list(&mut data, "Groupes Maths");

        // All 3 periods active and assigned to `gl`
        let s_all = add_subject(&mut data, "Maths", BTreeSet::new());
        for p in [p1, p2, p3] {
            apply(
                &mut data,
                Op::GroupList(GroupListOp::AssignToSubject(p, s_all, Some(gl))),
            );
        }
        let summary_all =
            SubjectAssociationsSummary::from_document(&data.get_inner_data().params, s_all);
        assert_eq!(
            summary_all,
            SubjectAssociationsSummary::UniformAssigned {
                name: "Groupes Maths".into(),
                scope_note: Some("toutes les périodes"),
            }
        );
        assert_eq!(
            summary_all.uniform_assigned_text().as_deref(),
            Some("Groupes Maths (toutes les périodes)")
        );

        // 2 of 3 periods active, both assigned to `gl`
        let s_partial = add_subject(&mut data, "Physique", BTreeSet::from([p2]));
        for p in [p1, p3] {
            apply(
                &mut data,
                Op::GroupList(GroupListOp::AssignToSubject(p, s_partial, Some(gl))),
            );
        }
        let summary_partial =
            SubjectAssociationsSummary::from_document(&data.get_inner_data().params, s_partial);
        assert_eq!(
            summary_partial,
            SubjectAssociationsSummary::UniformAssigned {
                name: "Groupes Maths".into(),
                scope_note: Some("toutes les périodes actives"),
            }
        );
        assert_eq!(
            summary_partial.uniform_assigned_text().as_deref(),
            Some("Groupes Maths (toutes les périodes actives)")
        );
    }

    #[test]
    fn summary_mixed_active_periods_produces_per_period_list_skipping_inactive() {
        let mut data = Data::new();
        let p1 = add_period_after(&mut data, None);
        let p2 = add_period_after(&mut data, Some(p1));
        let p3 = add_period_after(&mut data, Some(p2));
        let p4 = add_period_after(&mut data, Some(p3));
        let gl_a = add_group_list(&mut data, "Liste A");
        let gl_b = add_group_list(&mut data, "Liste B");

        // Active on p1 (gl_a), p3 (gl_b), p4 (unassigned); inactive on p2
        let subj = add_subject(&mut data, "Chimie", BTreeSet::from([p2]));
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(p1, subj, Some(gl_a))),
        );
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(p3, subj, Some(gl_b))),
        );

        let summary =
            SubjectAssociationsSummary::from_document(&data.get_inner_data().params, subj);
        match summary {
            SubjectAssociationsSummary::PerPeriod(items) => {
                assert_eq!(items.len(), 3);
                assert_eq!(items[0].period_id, p1);
                assert_eq!(items[0].period_label, "Période 1");
                assert_eq!(items[0].group_list_name.as_deref(), Some("Liste A"));

                assert_eq!(items[1].period_id, p3);
                assert_eq!(items[1].period_label, "Période 3");
                assert_eq!(items[1].group_list_name.as_deref(), Some("Liste B"));

                assert_eq!(items[2].period_id, p4);
                assert_eq!(items[2].period_label, "Période 4");
                assert_eq!(items[2].group_list_name, None);
            }
            other => panic!("expected PerPeriod, got {other:?}"),
        }
    }
}
