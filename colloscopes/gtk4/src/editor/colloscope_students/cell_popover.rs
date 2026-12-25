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

use collomatique_state_colloscopes::{PeriodId, StudentId, SubjectId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellPeriodItem {
    pub period_id: PeriodId,
    pub label: String,
    pub tooltip: String,
    pub available: bool,
    pub assigned: bool,
    /// Explanatory caption when `available == false`.
    pub unavailable_reason: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub student_id: StudentId,
    pub subject_id: SubjectId,
    pub student_name: String,
    pub subject_name: String,
    pub periods: Vec<CellPeriodItem>,
    pub common_active_count: usize,
    pub all_common_assigned: bool,
    pub none_common_assigned: bool,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub student_name: String,
    pub subject_name: String,
    pub periods: Vec<CellPeriodItem>,
    pub common_active_count: usize,
    pub all_common_assigned: bool,
    pub none_common_assigned: bool,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PopoverOpenData),
    Sync(PopoverSyncData),
    Close,
    Closed,
    PeriodToggled(PeriodId, bool),
    AssignAllClicked,
    UnassignAllClicked,
}

#[derive(Debug)]
pub enum PopoverOutput {
    SetAssigned(StudentId, SubjectId, PeriodId, bool),
    AssignAllPeriods(StudentId, SubjectId, bool),
    Closed,
}

pub struct Popover {
    open_cell: Option<(StudentId, SubjectId)>,
    student_name: String,
    subject_name: String,
    periods: FactoryVecDeque<CellPeriodRowEntry>,
    common_active_count: usize,
    all_common_assigned: bool,
    none_common_assigned: bool,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    reset_scroll: bool,
    suppress_closed: Rc<Cell<bool>>,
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
            set_width_request: 270,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 8,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 10,
                set_margin_end: 10,

                // Header: Prénom Nom + subject name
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
                        set_max_width_chars: 28,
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
                        set_max_width_chars: 32,
                        #[watch]
                        set_label: &model.subject_name,
                        #[watch]
                        set_tooltip_text: Some(&model.subject_name),
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Empty periods notice
                gtk::Label {
                    add_css_class: "dimmed",
                    add_css_class: "caption",
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    set_margin_start: 4,
                    set_margin_end: 4,
                    set_margin_top: 2,
                    set_margin_bottom: 2,
                    set_label: "Aucune période configurée",
                    #[watch]
                    set_visible: model.periods.is_empty(),
                },

                // Per-period switches
                #[name(periods_scrolled)]
                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_propagate_natural_height: true,
                    set_max_content_height: 200,
                    set_hscrollbar_policy: gtk::PolicyType::Never,
                    #[watch]
                    set_visible: !model.periods.is_empty(),
                    #[watch]
                    set_vscrollbar_policy: if model.periods.len() > 4 {
                        gtk::PolicyType::Automatic
                    } else {
                        gtk::PolicyType::Never
                    },

                    #[local_ref]
                    periods_widget -> gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 4,
                    },
                },

                // Quick bulk actions when >= 2 common active periods
                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                    #[watch]
                    set_visible: model.common_active_count >= 2,
                },

                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 6,
                    set_homogeneous: true,
                    #[watch]
                    set_visible: model.common_active_count >= 2,

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        set_label: "Tout inscrire",
                        #[watch]
                        set_sensitive: !model.all_common_assigned,
                        #[watch]
                        set_tooltip_text: Some(if model.all_common_assigned {
                            "Déjà inscrit sur toutes les périodes disponibles"
                        } else {
                            "Inscrire l'élève sur toutes les périodes disponibles"
                        }),
                        connect_clicked => PopoverInput::AssignAllClicked,
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        set_label: "Tout désinscrire",
                        #[watch]
                        set_sensitive: !model.none_common_assigned,
                        #[watch]
                        set_tooltip_text: Some(if model.none_common_assigned {
                            "Déjà désinscrit de toutes les périodes"
                        } else {
                            "Désinscrire l'élève de toutes les périodes"
                        }),
                        connect_clicked => PopoverInput::UnassignAllClicked,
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
                CellPeriodRowOutput::Toggled(period_id, assigned) => {
                    PopoverInput::PeriodToggled(period_id, assigned)
                }
            });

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
            open_cell: None,
            student_name: String::new(),
            subject_name: String::new(),
            periods,
            common_active_count: 0,
            all_common_assigned: false,
            none_common_assigned: true,
            pending_popup: None,
            pending_popdown: false,
            reset_scroll: false,
            suppress_closed,
        };

        let periods_widget = model.periods.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.pending_popup = None;
        self.pending_popdown = false;
        self.reset_scroll = false;

        match msg {
            PopoverInput::Open(data) => {
                self.open_cell = Some((data.student_id, data.subject_id));
                self.student_name = data.student_name;
                self.subject_name = data.subject_name;
                self.common_active_count = data.common_active_count;
                self.all_common_assigned = data.all_common_assigned;
                self.none_common_assigned = data.none_common_assigned;
                crate::tools::factories::update_vec_deque(
                    &mut self.periods,
                    data.periods.into_iter(),
                    CellPeriodRowInput::UpdateData,
                );
                self.reset_scroll = true;
                self.pending_popup = Some(data.pointing_to);
            }
            PopoverInput::Sync(data) => {
                if self.open_cell.is_none() {
                    return;
                }
                self.student_name = data.student_name;
                self.subject_name = data.subject_name;
                self.common_active_count = data.common_active_count;
                self.all_common_assigned = data.all_common_assigned;
                self.none_common_assigned = data.none_common_assigned;
                crate::tools::factories::update_vec_deque(
                    &mut self.periods,
                    data.periods.into_iter(),
                    CellPeriodRowInput::UpdateData,
                );
            }
            PopoverInput::Close => {
                if self.open_cell.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            PopoverInput::Closed => {
                if !root.is_visible() && self.open_cell.take().is_some() {
                    sender.output(PopoverOutput::Closed).unwrap();
                }
            }
            PopoverInput::PeriodToggled(period_id, assigned) => {
                let Some((student_id, subject_id)) = self.open_cell else {
                    return;
                };
                sender
                    .output(PopoverOutput::SetAssigned(
                        student_id, subject_id, period_id, assigned,
                    ))
                    .unwrap();
            }
            PopoverInput::AssignAllClicked => {
                let Some((student_id, subject_id)) = self.open_cell else {
                    return;
                };
                if self.all_common_assigned {
                    return;
                }
                sender
                    .output(PopoverOutput::AssignAllPeriods(
                        student_id, subject_id, true,
                    ))
                    .unwrap();
            }
            PopoverInput::UnassignAllClicked => {
                let Some((student_id, subject_id)) = self.open_cell else {
                    return;
                };
                if self.none_common_assigned {
                    return;
                }
                sender
                    .output(PopoverOutput::AssignAllPeriods(
                        student_id, subject_id, false,
                    ))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.reset_scroll {
            widgets.periods_scrolled.vadjustment().set_value(0.0);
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
struct CellPeriodRowEntry {
    data: CellPeriodItem,
    switch_dirty: bool,
    suppress_switch: Rc<Cell<bool>>,
}

#[derive(Debug, Clone)]
enum CellPeriodRowInput {
    UpdateData(CellPeriodItem),
    Toggled(bool),
}

#[derive(Debug)]
enum CellPeriodRowOutput {
    Toggled(PeriodId, bool),
}

#[relm4::factory]
impl FactoryComponent for CellPeriodRowEntry {
    type Init = CellPeriodItem;
    type Input = CellPeriodRowInput;
    type Output = CellPeriodRowOutput;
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

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 1,
                set_hexpand: true,
                set_valign: gtk::Align::Center,

                #[name(label)]
                gtk::Label {
                    set_use_markup: false,
                    set_halign: gtk::Align::Fill,
                    set_xalign: 0.0,
                    set_ellipsize: pango::EllipsizeMode::End,
                    #[watch]
                    set_label: &self.data.label,
                    #[watch]
                    set_tooltip_text: Some(&self.data.tooltip),
                },

                gtk::Label {
                    add_css_class: "dimmed",
                    add_css_class: "caption",
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    set_wrap: true,
                    set_wrap_mode: pango::WrapMode::WordChar,
                    set_max_width_chars: 26,
                    #[watch]
                    set_visible: self.data.unavailable_reason.is_some(),
                    #[watch]
                    set_label: self.data.unavailable_reason.unwrap_or(""),
                },
            },

            #[name(switch)]
            gtk::Switch {
                set_valign: gtk::Align::Center,
                #[watch]
                set_sensitive: self.data.available,
                #[watch]
                set_tooltip_text: Some(if !self.data.available {
                    self.data
                        .unavailable_reason
                        .unwrap_or("Indisponible sur cette période")
                } else if self.data.assigned {
                    "Désinscrire l'élève pour cette période"
                } else {
                    "Inscrire l'élève pour cette période"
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
        widgets
            .switch
            .set_active(self.data.available && self.data.assigned);
        self.suppress_switch.set(false);

        if !self.data.available {
            widgets.label.add_css_class("dimmed");
        }

        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&self.suppress_switch);
            widgets.switch.connect_state_set(move |_sw, state| {
                if !suppress.get() {
                    input_sender.emit(CellPeriodRowInput::Toggled(state));
                }
                gtk::glib::Propagation::Proceed
            });
        }

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        self.switch_dirty = false;
        match msg {
            CellPeriodRowInput::UpdateData(new_data) => {
                if self.data.assigned != new_data.assigned
                    || self.data.available != new_data.available
                {
                    self.switch_dirty = true;
                }
                self.data = new_data;
            }
            CellPeriodRowInput::Toggled(assigned) => {
                if !self.data.available || self.data.assigned == assigned {
                    return;
                }
                self.data.assigned = assigned;
                sender
                    .output(CellPeriodRowOutput::Toggled(self.data.period_id, assigned))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        let target_active = self.data.available && self.data.assigned;
        if self.switch_dirty || widgets.switch.is_active() != target_active {
            self.suppress_switch.set(true);
            widgets.switch.set_active(target_active);
            self.suppress_switch.set(false);
        }
        if self.data.available {
            widgets.label.remove_css_class("dimmed");
        } else {
            widgets.label.add_css_class("dimmed");
        }
    }
}
