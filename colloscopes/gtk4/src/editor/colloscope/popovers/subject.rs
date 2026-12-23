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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectPeriodItem {
    pub period_id: PeriodId,
    pub label: String,
    pub tooltip: String,
    pub active: bool,
}

#[derive(Debug, Clone)]
pub struct PopoverOpenData {
    pub subject_id: SubjectId,
    pub name: String,
    pub summary_line: String,
    pub periodicity_line: String,
    pub week_pattern_line: Option<String>,
    pub periods: Vec<SubjectPeriodItem>,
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
    EditClicked,
    AddSlotClicked,
    MoveUpClicked,
    MoveDownClicked,
    DeleteClicked,
}

#[derive(Debug)]
pub enum PopoverOutput {
    SetPeriodStatus(SubjectId, PeriodId, bool),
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
    has_eligible_teacher: bool,
    can_move_up: bool,
    can_move_down: bool,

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

                // Header (subject name + summary + periodicity + optional week pattern)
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
                        set_max_width_chars: 34,
                        #[watch]
                        set_label: &model.name,
                        #[watch]
                        set_tooltip_text: Some(&model.name),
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
                        set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),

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

                // Actions
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        set_tooltip_text: Some("Modifier les paramètres de la matière"),
                        connect_clicked => PopoverInput::EditClicked,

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
                                set_label: "Modifier…",
                            },
                        },
                    },

                    gtk::Button {
                        add_css_class: "flat",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.has_eligible_teacher,
                        #[watch]
                        set_tooltip_text: Some(if model.has_eligible_teacher {
                            "Ajouter un créneau de colle pour cette matière"
                        } else {
                            "Associez d'abord un colleur à cette matière"
                        }),
                        connect_clicked => PopoverInput::AddSlotClicked,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,

                            gtk::Image {
                                set_icon_name: Some("list-add-symbolic"),
                            },

                            gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Ajouter un créneau…",
                            },
                        },
                    },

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
            has_eligible_teacher: false,
            can_move_up: false,
            can_move_down: false,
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
