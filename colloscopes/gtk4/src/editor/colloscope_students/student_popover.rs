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

use collomatique_ops::{StudentsUpdateOp, UpdateOp};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::{PeriodId, StudentId};

/// Build [`PopoverSyncData`] for a student from the current document [`Parameters`],
/// returning `None` if the student no longer exists.
pub(crate) fn build_student_popover_sync_data(
    params: &Parameters,
    student_id: StudentId,
) -> Option<PopoverSyncData> {
    let student = params.students.student_map.get(&student_id)?;
    let periods: Vec<StudentPeriodItem> = params
        .periods
        .period_ids()
        .enumerate()
        .map(|(idx, period_id)| {
            let rendered = collomatique_ui_text::rendering::render_period(
                &params.periods,
                &params.weeks,
                period_id,
            )
            .unwrap_or_else(|_| (idx + 1).to_string());
            StudentPeriodItem {
                period_id,
                label: format!("Période {}", idx + 1),
                tooltip: format!("Période {rendered}"),
                present: !student.excluded_periods.contains(&period_id),
            }
        })
        .collect();

    Some(PopoverSyncData {
        full_name: format!("{} {}", student.desc.firstname, student.desc.surname),
        email: student.desc.email.as_ref().map(|e| e.to_string()),
        tel: student.desc.tel.as_ref().map(|t| t.to_string()),
        periods,
    })
}

/// Build an [`UpdateOp`] toggling a student's presence on `period_id`,
/// returning `None` if the student is missing or the state is already `present`.
pub(crate) fn build_student_period_presence_op(
    params: &Parameters,
    student_id: StudentId,
    period_id: PeriodId,
    present: bool,
) -> Option<UpdateOp> {
    let mut updated = params.students.student_map.get(&student_id)?.clone();
    let changed = if present {
        updated.excluded_periods.remove(&period_id)
    } else {
        updated.excluded_periods.insert(period_id)
    };
    if !changed {
        return None;
    }
    Some(UpdateOp::Students(StudentsUpdateOp::UpdateStudent(
        student_id, updated,
    )))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudentPeriodItem {
    pub period_id: PeriodId,
    pub label: String,
    pub tooltip: String,
    pub present: bool,
}

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub student_id: StudentId,
    pub full_name: String,
    pub email: Option<String>,
    pub tel: Option<String>,
    pub periods: Vec<StudentPeriodItem>,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct PopoverSyncData {
    pub full_name: String,
    pub email: Option<String>,
    pub tel: Option<String>,
    pub periods: Vec<StudentPeriodItem>,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(PopoverOpenData),
    Sync(PopoverSyncData),
    Close,
    Closed,
    PeriodToggled(PeriodId, bool),
    EditClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum PopoverOutput {
    SetPeriodPresence(StudentId, PeriodId, bool),
    Edit(StudentId),
    Delete(StudentId),
    Closed,
}

pub struct Popover {
    open_student: Option<StudentId>,
    full_name: String,
    email: Option<String>,
    tel: Option<String>,
    periods: FactoryVecDeque<StudentPeriodRowEntry>,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    reset_scroll: bool,
    suppress_closed: Rc<Cell<bool>>,
}

impl Popover {
    fn trigger_action(
        &mut self,
        root: &gtk::Popover,
        sender: &ComponentSender<Self>,
        build_output: impl FnOnce(StudentId) -> PopoverOutput,
    ) {
        let Some(student_id) = self.open_student.take() else {
            return;
        };
        self.suppress_closed.set(true);
        root.popdown();
        self.suppress_closed.set(false);
        sender.output(PopoverOutput::Closed).unwrap();
        sender.output(build_output(student_id)).unwrap();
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
            set_width_request: 260,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 8,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 10,
                set_margin_end: 10,

                // Header: Prénom Nom + edit icon button + optional contact info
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
                            set_label: &model.full_name,
                            #[watch]
                            set_tooltip_text: Some(&model.full_name),
                        },

                        gtk::Button {
                            set_icon_name: "document-edit-symbolic",
                            add_css_class: "flat",
                            add_css_class: "circular",
                            set_valign: gtk::Align::Center,
                            set_tooltip_text: Some("Modifier les paramètres de l'élève"),
                            connect_clicked => PopoverInput::EditClicked,
                        },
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
                        set_visible: model.email.is_some(),
                        #[watch]
                        set_label: model.email.as_deref().unwrap_or(""),
                        #[watch]
                        set_tooltip_text: model.email.as_deref(),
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
                        set_visible: model.tel.is_some(),
                        #[watch]
                        set_label: model.tel.as_deref().unwrap_or(""),
                        #[watch]
                        set_tooltip_text: model.tel.as_deref(),
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                    #[watch]
                    set_visible: !model.periods.is_empty(),
                },

                // Presence periods section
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
                        set_label: "Périodes de présence",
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
                },

                // Destructive delete button
                gtk::Button {
                    add_css_class: "flat",
                    add_css_class: "error",
                    set_hexpand: true,
                    set_tooltip_text: Some("Supprimer cet élève"),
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
                            set_label: "Supprimer l'élève",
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
                StudentPeriodRowOutput::Toggled(period_id, present) => {
                    PopoverInput::PeriodToggled(period_id, present)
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
            open_student: None,
            full_name: String::new(),
            email: None,
            tel: None,
            periods,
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
                self.open_student = Some(data.student_id);
                self.full_name = data.full_name;
                self.email = data.email;
                self.tel = data.tel;
                crate::tools::factories::update_vec_deque(
                    &mut self.periods,
                    data.periods.into_iter(),
                    StudentPeriodRowInput::UpdateData,
                );
                self.reset_scroll = true;
                self.pending_popup = Some(data.pointing_to);
            }
            PopoverInput::Sync(data) => {
                if self.open_student.is_none() {
                    return;
                }
                self.full_name = data.full_name;
                self.email = data.email;
                self.tel = data.tel;
                crate::tools::factories::update_vec_deque(
                    &mut self.periods,
                    data.periods.into_iter(),
                    StudentPeriodRowInput::UpdateData,
                );
            }
            PopoverInput::Close => {
                if self.open_student.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            PopoverInput::Closed => {
                if !root.is_visible() && self.open_student.take().is_some() {
                    sender.output(PopoverOutput::Closed).unwrap();
                }
            }
            PopoverInput::PeriodToggled(period_id, present) => {
                let Some(student_id) = self.open_student else {
                    return;
                };
                sender
                    .output(PopoverOutput::SetPeriodPresence(
                        student_id, period_id, present,
                    ))
                    .unwrap();
            }
            PopoverInput::EditClicked => {
                self.trigger_action(root, &sender, PopoverOutput::Edit);
            }
            PopoverInput::DeleteClicked => {
                self.trigger_action(root, &sender, PopoverOutput::Delete);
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
struct StudentPeriodRowEntry {
    data: StudentPeriodItem,
    switch_dirty: bool,
    suppress_switch: Rc<Cell<bool>>,
}

#[derive(Debug, Clone)]
enum StudentPeriodRowInput {
    UpdateData(StudentPeriodItem),
    Toggled(bool),
}

#[derive(Debug)]
enum StudentPeriodRowOutput {
    Toggled(PeriodId, bool),
}

#[relm4::factory]
impl FactoryComponent for StudentPeriodRowEntry {
    type Init = StudentPeriodItem;
    type Input = StudentPeriodRowInput;
    type Output = StudentPeriodRowOutput;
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
                set_tooltip_text: Some(if self.data.present {
                    "Marquer l'élève absent sur cette période"
                } else {
                    "Marquer l'élève présent sur cette période"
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
        widgets.switch.set_active(self.data.present);
        self.suppress_switch.set(false);

        if !self.data.present {
            widgets.label.add_css_class("dimmed");
        }

        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&self.suppress_switch);
            widgets.switch.connect_state_set(move |_sw, state| {
                if !suppress.get() {
                    input_sender.emit(StudentPeriodRowInput::Toggled(state));
                }
                gtk::glib::Propagation::Proceed
            });
        }

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        self.switch_dirty = false;
        match msg {
            StudentPeriodRowInput::UpdateData(new_data) => {
                if self.data.present != new_data.present {
                    self.switch_dirty = true;
                }
                self.data = new_data;
            }
            StudentPeriodRowInput::Toggled(present) => {
                if self.data.present == present {
                    return;
                }
                self.data.present = present;
                sender
                    .output(StudentPeriodRowOutput::Toggled(
                        self.data.period_id,
                        present,
                    ))
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.switch_dirty || widgets.switch.is_active() != self.data.present {
            self.suppress_switch.set(true);
            widgets.switch.set_active(self.data.present);
            self.suppress_switch.set(false);
        }
        if self.data.present {
            widgets.label.remove_css_class("dimmed");
        } else {
            widgets.label.add_css_class("dimmed");
        }
    }
}
