//! Anchored popover for direct editing of a `(student, period)` cell in the
//! incompatibility exceptions table.
//!
//! Lists every applicable incompatibility grouped by subject, with wrapping
//! arrow steppers (`◀ … ▶`) that immediately emit `SetStudentLevel` without
//! closing the popover, plus a bottom action to clear all overrides on that
//! period. Live-syncs when the document changes underneath.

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

use collomatique_state_colloscopes::{IncompatId, IncompatLevel, PeriodId, StudentId};

use super::model::{
    StudentIncompatItem, StudentSubjectIncompats, format_override_stepper_label,
    incompat_display_name, step_override_next, step_override_prev,
};

#[derive(Debug, Clone)]
pub(crate) struct CellPopoverOpenData {
    pub student_id: StudentId,
    pub period_id: PeriodId,
    pub student_name: String,
    pub period_label: String,
    pub subjects: Vec<StudentSubjectIncompats>,
    pub override_count: usize,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub(crate) struct CellPopoverSyncData {
    pub student_name: String,
    pub period_label: String,
    pub subjects: Vec<StudentSubjectIncompats>,
    pub override_count: usize,
}

#[derive(Debug)]
pub(crate) enum CellPopoverInput {
    Open(CellPopoverOpenData),
    Sync(CellPopoverSyncData),
    Close,
    Closed,
    SetLevel(IncompatId, Option<IncompatLevel>),
    ClearClicked,
}

#[derive(Debug)]
pub(crate) enum CellPopoverOutput {
    SetLevel(PeriodId, StudentId, IncompatId, Option<IncompatLevel>),
    ClearStudentPeriod(PeriodId, StudentId),
    Closed,
}

pub(crate) struct Popover {
    open_cell: Option<(StudentId, PeriodId)>,
    student_name: String,
    period_label: String,
    subject_count: usize,
    incompat_count: usize,
    override_count: usize,
    subjects: FactoryVecDeque<SubjectGroupEntry>,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    reset_scroll: bool,
    suppress_closed: Rc<Cell<bool>>,
}

impl Popover {
    fn needs_vertical_scroll(&self) -> bool {
        self.incompat_count * 44 + self.subject_count * 26 > 340
    }
}

#[relm4::component(pub(crate))]
impl Component for Popover {
    type Init = ();
    type Input = CellPopoverInput;
    type Output = CellPopoverOutput;
    type CommandOutput = ();

    view! {
        #[root]
        root_popover = gtk::Popover {
            set_autohide: false,
            set_has_arrow: true,
            set_width_request: 360,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 8,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 10,
                set_margin_end: 10,

                // Header: Prénom Nom + Période N (...)
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,
                    set_margin_start: 4,
                    set_margin_end: 4,

                    gtk::Label {
                        add_css_class: "heading",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        set_max_width_chars: 36,
                        #[watch]
                        set_label: &model.student_name,
                        #[watch]
                        set_tooltip_text: Some(&model.student_name),
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        set_max_width_chars: 42,
                        #[watch]
                        set_label: &model.period_label,
                        #[watch]
                        set_tooltip_text: Some(&model.period_label),
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Applicable incompatibilities grouped by subject
                #[name(scrolled_window)]
                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_propagate_natural_height: true,
                    set_max_content_height: 360,
                    set_hscrollbar_policy: gtk::PolicyType::Never,
                    #[watch]
                    set_vscrollbar_policy: if model.needs_vertical_scroll() {
                        gtk::PolicyType::Automatic
                    } else {
                        gtk::PolicyType::Never
                    },

                    #[local_ref]
                    subjects_widget -> gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 10,
                        set_margin_start: 4,
                        set_margin_end: 4,
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Bottom action: clear all overrides on this period
                gtk::Button {
                    add_css_class: "flat",
                    set_hexpand: true,
                    #[watch]
                    set_sensitive: model.override_count > 0,
                    #[watch]
                    set_tooltip_text: Some(if model.override_count > 0 {
                        "Rétablir les niveaux par défaut pour cet élève sur cette période"
                    } else {
                        "Aucune exception sur cette période"
                    }),
                    connect_clicked => CellPopoverInput::ClearClicked,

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
                            set_label: "Effacer les exceptions sur cette période",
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
        let subjects = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                SubjectGroupOutput::SetLevel(incompat_id, level) => {
                    CellPopoverInput::SetLevel(incompat_id, level)
                }
            });

        let suppress_closed = Rc::new(Cell::new(false));
        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&suppress_closed);
            root.connect_closed(move |_| {
                if !suppress.get() {
                    input_sender.emit(CellPopoverInput::Closed);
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
            open_cell: None,
            student_name: String::new(),
            period_label: String::new(),
            subject_count: 0,
            incompat_count: 0,
            override_count: 0,
            subjects,
            pending_popup: None,
            pending_popdown: false,
            reset_scroll: false,
            suppress_closed,
        };

        let subjects_widget = model.subjects.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.pending_popup = None;
        self.pending_popdown = false;
        self.reset_scroll = false;

        match msg {
            CellPopoverInput::Open(data) => {
                self.open_cell = Some((data.student_id, data.period_id));
                self.student_name = data.student_name;
                self.period_label = data.period_label;
                self.subject_count = data.subjects.len();
                self.incompat_count = data.subjects.iter().map(|s| s.incompats.len()).sum();
                self.override_count = data.override_count;
                crate::tools::factories::update_vec_deque(
                    &mut self.subjects,
                    data.subjects.into_iter(),
                    SubjectGroupInput::UpdateData,
                );
                self.reset_scroll = true;
                self.pending_popup = Some(data.pointing_to);
            }
            CellPopoverInput::Sync(data) => {
                if self.open_cell.is_none() {
                    return;
                }
                self.student_name = data.student_name;
                self.period_label = data.period_label;
                self.subject_count = data.subjects.len();
                self.incompat_count = data.subjects.iter().map(|s| s.incompats.len()).sum();
                self.override_count = data.override_count;
                crate::tools::factories::update_vec_deque(
                    &mut self.subjects,
                    data.subjects.into_iter(),
                    SubjectGroupInput::UpdateData,
                );
            }
            CellPopoverInput::Close => {
                if self.open_cell.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            CellPopoverInput::Closed => {
                if !root.is_visible() && self.open_cell.take().is_some() {
                    sender.output(CellPopoverOutput::Closed).unwrap();
                }
            }
            CellPopoverInput::SetLevel(incompat_id, level) => {
                let Some((student_id, period_id)) = self.open_cell else {
                    return;
                };
                sender
                    .output(CellPopoverOutput::SetLevel(
                        period_id,
                        student_id,
                        incompat_id,
                        level,
                    ))
                    .unwrap();
            }
            CellPopoverInput::ClearClicked => {
                let Some((student_id, period_id)) = self.open_cell else {
                    return;
                };
                if self.override_count == 0 {
                    return;
                }
                sender
                    .output(CellPopoverOutput::ClearStudentPeriod(period_id, student_id))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.reset_scroll {
            widgets.scrolled_window.vadjustment().set_value(0.0);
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

struct SubjectGroupEntry {
    subject_name: String,
    incompats: FactoryVecDeque<IncompatRowEntry>,
}

#[derive(Debug)]
enum SubjectGroupInput {
    UpdateData(StudentSubjectIncompats),
    SetLevel(IncompatId, Option<IncompatLevel>),
}

#[derive(Debug)]
enum SubjectGroupOutput {
    SetLevel(IncompatId, Option<IncompatLevel>),
}

#[relm4::factory]
impl FactoryComponent for SubjectGroupEntry {
    type Init = StudentSubjectIncompats;
    type Input = SubjectGroupInput;
    type Output = SubjectGroupOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Vertical,
            set_spacing: 4,

            gtk::Label {
                add_css_class: "dimmed",
                add_css_class: "caption",
                set_use_markup: false,
                set_halign: gtk::Align::Start,
                set_xalign: 0.0,
                set_ellipsize: pango::EllipsizeMode::End,
                set_max_width_chars: 40,
                #[watch]
                set_label: &self.subject_name,
                #[watch]
                set_tooltip_text: Some(&self.subject_name),
            },

            #[local_ref]
            incompats_widget -> gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 6,
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, sender: FactorySender<Self>) -> Self {
        let mut incompats = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                IncompatRowOutput::SetLevel(incompat_id, level) => {
                    SubjectGroupInput::SetLevel(incompat_id, level)
                }
            });

        {
            let mut guard = incompats.guard();
            for item in data.incompats {
                guard.push_back(item);
            }
        }

        Self {
            subject_name: data.subject_name,
            incompats,
        }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        _sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let incompats_widget = self.incompats.widget();
        let widgets = view_output!();
        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            SubjectGroupInput::UpdateData(data) => {
                self.subject_name = data.subject_name;
                crate::tools::factories::update_vec_deque(
                    &mut self.incompats,
                    data.incompats.into_iter(),
                    IncompatRowInput::UpdateData,
                );
            }
            SubjectGroupInput::SetLevel(incompat_id, level) => {
                sender
                    .output(SubjectGroupOutput::SetLevel(incompat_id, level))
                    .unwrap();
            }
        }
    }
}

struct IncompatRowEntry {
    data: StudentIncompatItem,
    display_name: String,
    default_caption: String,
}

#[derive(Debug)]
enum IncompatRowInput {
    UpdateData(StudentIncompatItem),
    StepPrev,
    StepNext,
}

#[derive(Debug)]
enum IncompatRowOutput {
    SetLevel(IncompatId, Option<IncompatLevel>),
}

impl IncompatRowEntry {
    fn format_default_caption(default_level: IncompatLevel) -> String {
        format!(
            "Par défaut : {}",
            collomatique_ui_text::rendering::render_incompat_level(default_level)
        )
    }

    fn apply_level_label_style(&self, label: &gtk::Label) {
        if self.data.override_level.is_some() {
            label.remove_css_class("dimmed");
            label.add_css_class("accent");
        } else {
            label.remove_css_class("accent");
            label.add_css_class("dimmed");
        }
    }
}

#[relm4::factory]
impl FactoryComponent for IncompatRowEntry {
    type Init = StudentIncompatItem;
    type Input = IncompatRowInput;
    type Output = IncompatRowOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Horizontal,
            set_spacing: 10,
            set_valign: gtk::Align::Center,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 1,
                set_hexpand: true,
                set_halign: gtk::Align::Fill,
                set_valign: gtk::Align::Center,

                gtk::Label {
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    set_ellipsize: pango::EllipsizeMode::End,
                    set_max_width_chars: 22,
                    #[watch]
                    set_label: &self.display_name,
                    #[watch]
                    set_tooltip_text: Some(&self.display_name),
                },

                gtk::Label {
                    add_css_class: "dimmed",
                    add_css_class: "caption",
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    #[watch]
                    set_label: &self.default_caption,
                },
            },

            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 2,
                set_valign: gtk::Align::Center,
                set_halign: gtk::Align::End,

                gtk::Button {
                    set_icon_name: "go-previous-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    set_tooltip_text: Some("Niveau précédent"),
                    connect_clicked => IncompatRowInput::StepPrev,
                },

                #[name(level_label)]
                gtk::Label {
                    set_use_markup: false,
                    set_halign: gtk::Align::Center,
                    set_valign: gtk::Align::Center,
                    set_xalign: 0.5,
                    set_width_chars: 14,
                    set_max_width_chars: 14,
                    #[watch]
                    set_label: format_override_stepper_label(self.data.override_level),
                },

                gtk::Button {
                    set_icon_name: "go-next-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    set_tooltip_text: Some("Niveau suivant"),
                    connect_clicked => IncompatRowInput::StepNext,
                },
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        let display_name = incompat_display_name(&data.name);
        let default_caption = Self::format_default_caption(data.default_level);
        Self {
            data,
            display_name,
            default_caption,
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
        self.apply_level_label_style(&widgets.level_label);
        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            IncompatRowInput::UpdateData(data) => {
                self.display_name = incompat_display_name(&data.name);
                self.default_caption = Self::format_default_caption(data.default_level);
                self.data = data;
            }
            IncompatRowInput::StepPrev => {
                let new_level = step_override_prev(self.data.override_level);
                self.data.override_level = new_level;
                sender
                    .output(IncompatRowOutput::SetLevel(
                        self.data.incompat_id,
                        new_level,
                    ))
                    .unwrap();
            }
            IncompatRowInput::StepNext => {
                let new_level = step_override_next(self.data.override_level);
                self.data.override_level = new_level;
                sender
                    .output(IncompatRowOutput::SetLevel(
                        self.data.incompat_id,
                        new_level,
                    ))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        self.apply_level_label_style(&widgets.level_label);
    }
}
