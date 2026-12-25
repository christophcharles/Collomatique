//! Anchored summary popover for a `(student, period)` cell in the incompatibility
//! exceptions table.
//!
//! Displays the active exceptions on that period (or `"Aucune exception"` when none
//! are defined), with a **`Modifier…`** button opening the transactional single-period
//! modal dialog and a **`Effacer les exceptions sur cette période`** action.
//! Live-syncs when the document changes underneath.

use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, ObjectExt, OrientableExt, PopoverExt, WidgetExt,
};
use relm4::gtk;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{Component, ComponentParts, ComponentSender, FactorySender};

use collomatique_state_colloscopes::{PeriodId, StudentId};

use super::model::CellOverrideSummaryRow;

#[derive(Debug, Clone)]
pub(crate) struct CellPopoverOpenData {
    pub student_id: StudentId,
    pub period_id: PeriodId,
    pub student_name: String,
    pub period_label: String,
    pub applicable_incompat_count: usize,
    pub overrides: Vec<CellOverrideSummaryRow>,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub(crate) struct CellPopoverSyncData {
    pub student_name: String,
    pub period_label: String,
    pub applicable_incompat_count: usize,
    pub overrides: Vec<CellOverrideSummaryRow>,
}

#[derive(Debug)]
pub(crate) enum CellPopoverInput {
    Open(CellPopoverOpenData),
    Sync(CellPopoverSyncData),
    Close,
    Closed,
    EditClicked,
    ClearClicked,
}

#[derive(Debug)]
pub(crate) enum CellPopoverOutput {
    Edit(PeriodId, StudentId),
    ClearStudentPeriod(PeriodId, StudentId),
    Closed,
}

pub(crate) struct Popover {
    open_cell: Option<(StudentId, PeriodId)>,
    student_name: String,
    period_label: String,
    applicable_incompat_count: usize,
    override_count: usize,
    overrides: FactoryVecDeque<OverrideSummaryRowEntry>,

    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    reset_scroll: bool,
    suppress_closed: Rc<Cell<bool>>,
}

impl Popover {
    fn applicable_caption(&self) -> String {
        if self.applicable_incompat_count == 1 {
            String::from("1 incompatibilité applicable")
        } else {
            format!(
                "{} incompatibilités applicables",
                self.applicable_incompat_count
            )
        }
    }

    fn trigger_action(
        &mut self,
        root: &gtk::Popover,
        sender: &ComponentSender<Self>,
        build_output: impl FnOnce(PeriodId, StudentId) -> CellPopoverOutput,
    ) {
        let Some((student_id, period_id)) = self.open_cell.take() else {
            return;
        };
        self.suppress_closed.set(true);
        root.popdown();
        self.suppress_closed.set(false);
        sender.output(CellPopoverOutput::Closed).unwrap();
        sender.output(build_output(period_id, student_id)).unwrap();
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
            set_width_request: 300,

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

                // Summary when 0 overrides
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,
                    set_margin_start: 4,
                    set_margin_end: 4,
                    #[watch]
                    set_visible: model.override_count == 0,

                    gtk::Label {
                        add_css_class: "dimmed",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_label: "Aucune exception",
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        #[watch]
                        set_label: &model.applicable_caption(),
                    },
                },

                // Scrollable active exceptions list when >=1 overrides
                #[name(scrolled_window)]
                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_propagate_natural_height: true,
                    set_max_content_height: 220,
                    set_hscrollbar_policy: gtk::PolicyType::Never,
                    set_vscrollbar_policy: gtk::PolicyType::Automatic,
                    #[watch]
                    set_visible: model.override_count > 0,

                    #[local_ref]
                    overrides_widget -> gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 4,
                        set_margin_start: 4,
                        set_margin_end: 4,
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
                        set_tooltip_text: Some(
                            "Modifier les exceptions de cet élève sur cette période",
                        ),
                        connect_clicked => CellPopoverInput::EditClicked,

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
            },
        }
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let overrides = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .detach();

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
            applicable_incompat_count: 0,
            override_count: 0,
            overrides,
            pending_popup: None,
            pending_popdown: false,
            reset_scroll: false,
            suppress_closed,
        };

        let overrides_widget = model.overrides.widget();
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
                self.applicable_incompat_count = data.applicable_incompat_count;
                self.override_count = data.overrides.len();
                crate::tools::factories::update_vec_deque(
                    &mut self.overrides,
                    data.overrides.into_iter(),
                    OverrideSummaryRowInput::UpdateData,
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
                self.applicable_incompat_count = data.applicable_incompat_count;
                self.override_count = data.overrides.len();
                crate::tools::factories::update_vec_deque(
                    &mut self.overrides,
                    data.overrides.into_iter(),
                    OverrideSummaryRowInput::UpdateData,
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
            CellPopoverInput::EditClicked => {
                self.trigger_action(root, &sender, CellPopoverOutput::Edit);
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

struct OverrideSummaryRowEntry {
    data: CellOverrideSummaryRow,
}

#[derive(Debug)]
enum OverrideSummaryRowInput {
    UpdateData(CellOverrideSummaryRow),
}

#[relm4::factory]
impl FactoryComponent for OverrideSummaryRowEntry {
    type Init = CellOverrideSummaryRow;
    type Input = OverrideSummaryRowInput;
    type Output = ();
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Horizontal,
            set_spacing: 10,
            set_valign: gtk::Align::Center,

            gtk::Label {
                set_use_markup: false,
                set_hexpand: true,
                set_halign: gtk::Align::Fill,
                set_xalign: 0.0,
                set_ellipsize: pango::EllipsizeMode::End,
                set_max_width_chars: 26,
                #[watch]
                set_label: &self.data.label,
                #[watch]
                set_tooltip_text: Some(&self.data.label),
            },

            gtk::Label {
                add_css_class: "dimmed",
                add_css_class: "caption",
                set_use_markup: false,
                set_halign: gtk::Align::End,
                set_valign: gtk::Align::Center,
                #[watch]
                set_label: self.data.level_label,
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self { data }
    }

    fn update(&mut self, msg: Self::Input, _sender: FactorySender<Self>) {
        match msg {
            OverrideSummaryRowInput::UpdateData(data) => {
                self.data = data;
            }
        }
    }
}
