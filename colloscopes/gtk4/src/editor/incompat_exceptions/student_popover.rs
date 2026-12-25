//! Anchored popover for per-student actions on incompatibility exceptions
//! (profile edit, bulk exception actions, period presence toggles, and deletion).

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

use collomatique_state_colloscopes::{PeriodId, StudentId};

use crate::editor::colloscope_students::student_popover::StudentPeriodItem;

#[derive(Debug, Clone)]
pub(crate) struct StudentPopoverOpenData {
    pub student_id: StudentId,
    pub full_name: String,
    pub email: Option<String>,
    pub tel: Option<String>,
    pub summary: String,
    pub has_applicable_incompats: bool,
    pub has_overrides: bool,
    pub periods: Vec<StudentPeriodItem>,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub(crate) struct StudentPopoverSyncData {
    pub full_name: String,
    pub email: Option<String>,
    pub tel: Option<String>,
    pub summary: String,
    pub has_applicable_incompats: bool,
    pub has_overrides: bool,
    pub periods: Vec<StudentPeriodItem>,
}

#[derive(Debug)]
pub(crate) enum StudentPopoverInput {
    Open(StudentPopoverOpenData),
    Sync(StudentPopoverSyncData),
    Close,
    Closed,
    EditClicked,
    EditAllPeriodsClicked,
    ClearAllClicked,
    PeriodToggled(PeriodId, bool),
    DeleteClicked,
}

#[derive(Debug)]
pub(crate) enum StudentPopoverOutput {
    Edit(StudentId),
    EditAllPeriods(StudentId),
    ClearAll(StudentId),
    SetPeriodPresence(StudentId, PeriodId, bool),
    Delete(StudentId),
    Closed,
}

pub(crate) struct Popover {
    open_student: Option<StudentId>,
    full_name: String,
    email: Option<String>,
    tel: Option<String>,
    summary: String,
    has_applicable_incompats: bool,
    has_overrides: bool,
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
        build_output: impl FnOnce(StudentId) -> StudentPopoverOutput,
    ) {
        let Some(student_id) = self.open_student.take() else {
            return;
        };
        self.suppress_closed.set(true);
        root.popdown();
        self.suppress_closed.set(false);
        sender.output(StudentPopoverOutput::Closed).unwrap();
        sender.output(build_output(student_id)).unwrap();
    }
}

#[relm4::component(pub(crate))]
impl Component for Popover {
    type Init = ();
    type Input = StudentPopoverInput;
    type Output = StudentPopoverOutput;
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

                // Header: Prénom Nom + edit icon button + optional contact info + exceptions summary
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
                            connect_clicked => StudentPopoverInput::EditClicked,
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

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_wrap: true,
                        set_wrap_mode: pango::WrapMode::WordChar,
                        set_max_width_chars: 34,
                        #[watch]
                        set_label: &model.summary,
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                // Exceptions section
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.has_applicable_incompats,
                        #[watch]
                        set_tooltip_text: Some(if model.has_applicable_incompats {
                            "Définir les niveaux d'incompatibilité sur toutes les périodes de cet élève"
                        } else {
                            "Cet élève n'est inscrit dans aucune matière avec incompatibilité"
                        }),
                        connect_clicked => StudentPopoverInput::EditAllPeriodsClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("document-edit-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Définir sur toutes les périodes…",
                            },
                        },
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.has_overrides,
                        #[watch]
                        set_tooltip_text: Some(if model.has_overrides {
                            "Supprimer toutes les exceptions de cet élève sur toutes les périodes"
                        } else {
                            "Cet élève n'a aucune exception"
                        }),
                        connect_clicked => StudentPopoverInput::ClearAllClicked,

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
                                set_label: "Effacer toutes les exceptions",
                            },
                        },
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
                    connect_clicked => StudentPopoverInput::DeleteClicked,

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
                    StudentPopoverInput::PeriodToggled(period_id, present)
                }
            });

        let suppress_closed = Rc::new(Cell::new(false));
        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&suppress_closed);
            root.connect_closed(move |_| {
                if !suppress.get() {
                    input_sender.emit(StudentPopoverInput::Closed);
                }
            });
        }

        let key_ctrl = gtk::EventControllerKey::new();
        {
            let popover_weak = root.downgrade();
            key_ctrl.connect_key_pressed(move |_, key, _keycode, _mods| {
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
        root.add_controller(key_ctrl);

        let model = Popover {
            open_student: None,
            full_name: String::new(),
            email: None,
            tel: None,
            summary: String::new(),
            has_applicable_incompats: false,
            has_overrides: false,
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
            StudentPopoverInput::Open(data) => {
                self.open_student = Some(data.student_id);
                self.full_name = data.full_name;
                self.email = data.email;
                self.tel = data.tel;
                self.summary = data.summary;
                self.has_applicable_incompats = data.has_applicable_incompats;
                self.has_overrides = data.has_overrides;
                crate::tools::factories::update_vec_deque(
                    &mut self.periods,
                    data.periods.into_iter(),
                    StudentPeriodRowInput::UpdateData,
                );
                self.reset_scroll = true;
                self.pending_popup = Some(data.pointing_to);
            }
            StudentPopoverInput::Sync(data) => {
                if self.open_student.is_none() {
                    return;
                }
                self.full_name = data.full_name;
                self.email = data.email;
                self.tel = data.tel;
                self.summary = data.summary;
                self.has_applicable_incompats = data.has_applicable_incompats;
                self.has_overrides = data.has_overrides;
                crate::tools::factories::update_vec_deque(
                    &mut self.periods,
                    data.periods.into_iter(),
                    StudentPeriodRowInput::UpdateData,
                );
            }
            StudentPopoverInput::Close => {
                if self.open_student.take().is_some() {
                    self.pending_popdown = true;
                }
            }
            StudentPopoverInput::Closed => {
                if !root.is_visible() && self.open_student.take().is_some() {
                    sender.output(StudentPopoverOutput::Closed).unwrap();
                }
            }
            StudentPopoverInput::EditClicked => {
                self.trigger_action(root, &sender, StudentPopoverOutput::Edit);
            }
            StudentPopoverInput::EditAllPeriodsClicked => {
                if !self.has_applicable_incompats {
                    return;
                }
                self.trigger_action(root, &sender, StudentPopoverOutput::EditAllPeriods);
            }
            StudentPopoverInput::ClearAllClicked => {
                if !self.has_overrides {
                    return;
                }
                self.trigger_action(root, &sender, StudentPopoverOutput::ClearAll);
            }
            StudentPopoverInput::PeriodToggled(period_id, present) => {
                let Some(student_id) = self.open_student else {
                    return;
                };
                sender
                    .output(StudentPopoverOutput::SetPeriodPresence(
                        student_id, period_id, present,
                    ))
                    .unwrap();
            }
            StudentPopoverInput::DeleteClicked => {
                self.trigger_action(root, &sender, StudentPopoverOutput::Delete);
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
