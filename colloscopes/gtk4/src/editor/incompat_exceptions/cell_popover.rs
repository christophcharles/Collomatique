//! Anchored popover for editing a student's incompatibility exceptions on one period.
//!
//! Changes made in the dropdowns apply immediately as single `SetStudentLevel` operations,
//! and the popover live-syncs when the document changes underneath.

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
    StudentIncompatItem, StudentSubjectIncompats, dropdown_entries, dropdown_index_to_override,
    incompat_display_name, override_to_dropdown_index,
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
    LevelChanged(IncompatId, Option<IncompatLevel>),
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
    override_count: usize,
    subjects: FactoryVecDeque<SubjectGroupEntry>,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    reset_scroll: bool,
    suppress_closed: Rc<Cell<bool>>,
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
            set_width_request: 340,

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
                        set_max_width_chars: 32,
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
                        set_max_width_chars: 38,
                        #[watch]
                        set_label: &model.period_label,
                        #[watch]
                        set_tooltip_text: Some(&model.period_label),
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Scrollable subject groups with per-incompat dropdowns
                #[name(scrolled_window)]
                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_propagate_natural_height: true,
                    set_max_content_height: 360,
                    set_hscrollbar_policy: gtk::PolicyType::Never,
                    set_vscrollbar_policy: gtk::PolicyType::Automatic,

                    #[local_ref]
                    subjects_widget -> gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 10,
                        set_margin_start: 2,
                        set_margin_end: 2,
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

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
                IncompatRowOutput::LevelChanged(incompat_id, level) => {
                    CellPopoverInput::LevelChanged(incompat_id, level)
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
            CellPopoverInput::LevelChanged(incompat_id, level) => {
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
    incompat_rows: FactoryVecDeque<IncompatRowEntry>,
}

#[derive(Debug)]
enum SubjectGroupInput {
    UpdateData(StudentSubjectIncompats),
    RowOutput(IncompatRowOutput),
}

#[relm4::factory]
impl FactoryComponent for SubjectGroupEntry {
    type Init = StudentSubjectIncompats;
    type Input = SubjectGroupInput;
    type Output = IncompatRowOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Vertical,
            set_spacing: 4,
            set_hexpand: true,

            gtk::Label {
                add_css_class: "caption-heading",
                add_css_class: "dimmed",
                set_use_markup: false,
                set_halign: gtk::Align::Start,
                set_xalign: 0.0,
                set_margin_start: 2,
                set_ellipsize: pango::EllipsizeMode::End,
                set_max_width_chars: 36,
                #[watch]
                set_label: &self.subject_name,
                #[watch]
                set_tooltip_text: Some(&self.subject_name),
            },

            #[local_ref]
            rows_widget -> gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 4,
                set_hexpand: true,
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, sender: FactorySender<Self>) -> Self {
        let mut incompat_rows = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), SubjectGroupInput::RowOutput);

        crate::tools::factories::update_vec_deque(
            &mut incompat_rows,
            data.incompats.into_iter(),
            IncompatRowInput::UpdateData,
        );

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
        let rows_widget = self.incompat_rows.widget();
        let widgets = view_output!();
        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            SubjectGroupInput::UpdateData(data) => {
                self.subject_name = data.subject_name;
                crate::tools::factories::update_vec_deque(
                    &mut self.incompat_rows,
                    data.incompats.into_iter(),
                    IncompatRowInput::UpdateData,
                );
            }
            SubjectGroupInput::RowOutput(out) => {
                sender.output(out).unwrap();
            }
        }
    }
}

struct IncompatRowEntry {
    data: StudentIncompatItem,
    display_name: String,
    model_dirty: bool,
    selection_dirty: bool,
    suppress_dropdown: Rc<Cell<bool>>,
}

#[derive(Debug)]
enum IncompatRowInput {
    UpdateData(StudentIncompatItem),
    SelectedChanged(u32),
}

#[derive(Debug)]
enum IncompatRowOutput {
    LevelChanged(IncompatId, Option<IncompatLevel>),
}

impl IncompatRowEntry {
    fn build_string_list(&self) -> gtk::StringList {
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
            set_spacing: 8,
            set_margin_start: 2,
            set_margin_end: 2,
            set_valign: gtk::Align::Center,

            gtk::Label {
                set_use_markup: false,
                set_hexpand: true,
                set_halign: gtk::Align::Fill,
                set_xalign: 0.0,
                set_ellipsize: pango::EllipsizeMode::End,
                set_max_width_chars: 20,
                #[watch]
                set_label: &self.display_name,
                #[watch]
                set_tooltip_text: Some(&self.display_name),
            },

            #[name(dropdown)]
            gtk::DropDown {
                set_valign: gtk::Align::Center,
                set_width_request: 230,
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        let display_name = incompat_display_name(&data.name);
        Self {
            data,
            display_name,
            model_dirty: false,
            selection_dirty: false,
            suppress_dropdown: Rc::new(Cell::new(false)),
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

        let string_list = self.build_string_list();
        self.suppress_dropdown.set(true);
        widgets.dropdown.set_model(Some(&string_list));
        widgets
            .dropdown
            .set_selected(override_to_dropdown_index(self.data.override_level));
        self.suppress_dropdown.set(false);

        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&self.suppress_dropdown);
            widgets.dropdown.connect_selected_notify(move |dd| {
                if !suppress.get() {
                    input_sender.emit(IncompatRowInput::SelectedChanged(dd.selected()));
                }
            });
        }

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        self.model_dirty = false;
        self.selection_dirty = false;

        match msg {
            IncompatRowInput::UpdateData(new_data) => {
                if self.data.default_level != new_data.default_level {
                    self.model_dirty = true;
                    self.selection_dirty = true;
                }
                if self.data.override_level != new_data.override_level
                    || self.data.incompat_id != new_data.incompat_id
                {
                    self.selection_dirty = true;
                }
                self.display_name = incompat_display_name(&new_data.name);
                self.data = new_data;
            }
            IncompatRowInput::SelectedChanged(selected) => {
                let Some(new_level) = dropdown_index_to_override(selected) else {
                    return;
                };
                if self.data.override_level == new_level {
                    return;
                }
                self.data.override_level = new_level;
                sender
                    .output(IncompatRowOutput::LevelChanged(
                        self.data.incompat_id,
                        new_level,
                    ))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        let target_idx = override_to_dropdown_index(self.data.override_level);
        if self.model_dirty || self.selection_dirty || widgets.dropdown.selected() != target_idx {
            self.suppress_dropdown.set(true);
            if self.model_dirty {
                let string_list = self.build_string_list();
                widgets.dropdown.set_model(Some(&string_list));
            }
            widgets.dropdown.set_selected(target_idx);
            self.suppress_dropdown.set(false);
        }
    }
}
