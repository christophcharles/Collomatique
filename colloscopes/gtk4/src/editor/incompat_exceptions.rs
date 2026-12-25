use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use gtk::prelude::{
    BoxExt, ButtonExt, Cast, CastNone, EventControllerExt, GestureSingleExt, GridExt, GtkWindowExt,
    ObjectExt, OrientableExt, ToggleButtonExt, WidgetExt,
};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::{
    GeneralPlanningUpdateOp, IncompatibilitiesUpdateOp, StudentsUpdateOp, UpdateOp,
};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::{IncompatId, IncompatLevel, PeriodId, StudentId};

use crate::editor::canvas_zoom::{
    DEFAULT_ZOOM, ZoomControls, clamp_zoom, zoom_step_in, zoom_step_out,
};
use crate::editor::colloscope_students::{
    self, build_student_period_presence_op, students_header_popover,
};
use crate::editor::duplicate_period_dialog;
use crate::editor::entity_dialogs::DirectEditRequest;

mod all_periods_dialog;
mod canvas;
mod cell_popover;
mod layout;
mod model;
mod period_popover;
mod student_popover;

use canvas::IncompatExceptionsCanvas;
use layout::HitTarget;
use model::{IncompatExceptionsModel, format_student_override_summary};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverKind {
    StudentsHeader,
    Cell,
    Student,
    Period,
}

impl HitTarget {
    fn popover_kind(self) -> Option<PopoverKind> {
        match self {
            Self::None => None,
            Self::StudentsHeader => Some(PopoverKind::StudentsHeader),
            Self::Cell(_, _) => Some(PopoverKind::Cell),
            Self::StudentRow(_) => Some(PopoverKind::Student),
            Self::PeriodHeader(_) => Some(PopoverKind::Period),
        }
    }
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum IncompatExceptionsInput {
    Update(Parameters),
    ToggleFreezeHeaders(bool),
    ZoomIn,
    ZoomOut,
    ZoomReset,
    SetZoom(f64),
    TargetClicked(HitTarget, gtk::gdk::Rectangle),
    CanvasScrolled,
    WindowPressedOutsidePopover,
    DismissPopover,
    PopoverClosed(PopoverKind),
    AddStudentClicked,
    OpenImportClicked,
    SetStudentLevel(PeriodId, StudentId, IncompatId, Option<IncompatLevel>),
    ClearStudentPeriod(PeriodId, StudentId),
    StudentEdit(StudentId),
    StudentSetPeriodPresence(StudentId, PeriodId, bool),
    StudentDelete(StudentId),
    EditStudentAllPeriods(StudentId),
    AllPeriodsAccepted {
        student_id: StudentId,
        changes: BTreeMap<IncompatId, Option<IncompatLevel>>,
    },
    ClearStudentAll(StudentId),
    PeriodMergeWithPrevious(PeriodId),
    PeriodCut(PeriodId),
    PeriodEditDuration(PeriodId),
    DuplicatePeriod(PeriodId),
    DuplicatePeriodAccepted(PeriodId, BTreeSet<PeriodId>),
    ClearPeriod(PeriodId),
    PeriodConfigurePeriods,
    PeriodDelete(PeriodId),
    ClearAllOverrides,
    OpenIncompatibilities,
    /// A dialog of this panel just closed. The panel hosts no window of its
    /// own, so it passes the request up to the editor.
    PresentParent,
}

#[derive(Debug)]
pub enum IncompatExceptionsOutput {
    UpdateOp(UpdateOp),
    DirectEdit(DirectEditRequest),
    OpenImportPanel,
    OpenGeneralPlanning,
    OpenIncompatibilities,
    /// A dialog of this panel just closed: the window underneath should be
    /// brought back to the front, because Windows will not do it on its own.
    PresentParent,
}

pub struct IncompatExceptions {
    params: Parameters,

    grid_model: IncompatExceptionsModel,
    freeze_headers: bool,
    zoom: f64,
    zoom_controls: ZoomControls,
    canvas: IncompatExceptionsCanvas,

    students_header_popover: Controller<students_header_popover::Popover>,
    cell_popover: Controller<cell_popover::Popover>,
    student_popover: Controller<student_popover::Popover>,
    period_popover: Controller<period_popover::Popover>,
    all_periods_dialog: Controller<all_periods_dialog::Dialog>,
    duplicate_period_dialog: Controller<duplicate_period_dialog::Dialog>,

    open_popover: Option<HitTarget>,
    dismissed_target_on_press: Option<HitTarget>,
}

#[relm4::component(pub)]
impl Component for IncompatExceptions {
    type Input = IncompatExceptionsInput;
    type Output = IncompatExceptionsOutput;
    type Init = ();
    type CommandOutput = ();

    view! {
        #[root]
        gtk::Box {
            set_hexpand: true,
            set_vexpand: true,
            set_orientation: gtk::Orientation::Vertical,
            set_margin_top: 16,
            set_margin_bottom: 12,
            set_margin_start: 18,
            set_margin_end: 18,
            set_spacing: 12,

            // Top header bar
            gtk::Box {
                set_hexpand: true,
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 2,

                gtk::Box {
                    set_hexpand: true,
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 8,
                    set_valign: gtk::Align::Center,

                    gtk::Label {
                        add_css_class: "title-3",
                        set_halign: gtk::Align::Start,
                        set_valign: gtk::Align::Center,
                        set_label: "Exceptions aux incompatibilités",
                    },

                    gtk::ToggleButton {
                    set_active: true,
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_visible: model.has_canvas(),
                    #[watch]
                    set_icon_name: if model.freeze_headers {
                        "changes-prevent-symbolic"
                    } else {
                        "changes-allow-symbolic"
                    },
                    #[watch]
                    set_tooltip_text: Some(if model.freeze_headers {
                        "Volets figés : cliquer pour déverrouiller les en-têtes"
                    } else {
                        "Volets libres : cliquer pour figer les en-têtes"
                    }),
                    connect_toggled[sender] => move |btn| {
                        sender.input(IncompatExceptionsInput::ToggleFreezeHeaders(
                            btn.is_active(),
                        ));
                    },
                },

                #[local_ref]
                zoom_controls_widget -> gtk::Box {
                    #[watch]
                    set_visible: model.has_canvas(),
                },

                #[name(options_menu_button)]
                gtk::MenuButton {
                    set_icon_name: "view-more-symbolic",
                    add_css_class: "flat",
                    add_css_class: "circular",
                    set_valign: gtk::Align::Center,
                    set_tooltip_text: Some("Options des exceptions aux incompatibilités"),
                    #[wrap(Some)]
                    set_popover = &gtk::Popover {
                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 2,
                            set_margin_top: 6,
                            set_margin_bottom: 6,
                            set_margin_start: 6,
                            set_margin_end: 6,
                            set_width_request: 280,

                            #[name(open_incompats_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                set_hexpand: true,
                                set_tooltip_text: Some(
                                    "Ouvrir le panneau Incompatibilités horaires",
                                ),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 8,

                                    gtk::Image {
                                        set_icon_name: Some("action-unavailable-symbolic"),
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_label: "Configurer les incompatibilités horaires",
                                    },
                                },
                            },

                            gtk::Separator {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_margin_top: 4,
                                set_margin_bottom: 4,
                            },

                            #[name(clear_all_btn)]
                            gtk::Button {
                                add_css_class: "flat",
                                add_css_class: "error",
                                set_hexpand: true,
                                #[watch]
                                set_sensitive: !model.params.incompats.overrides.is_empty(),
                                #[watch]
                                set_tooltip_text: Some(if !model.params.incompats.overrides.is_empty() {
                                    "Effacer toutes les exceptions définies sur toutes les périodes"
                                } else {
                                    "Aucune exception définie"
                                }),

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
                    },
                },
                },

                gtk::Label {
                    add_css_class: "dimmed",
                    set_use_markup: false,
                    set_halign: gtk::Align::Start,
                    set_xalign: 0.0,
                    set_wrap: true,
                    #[watch]
                    set_label: &model.section_subtitle(),
                },
            },

            // Main scrollable canvas table
            gtk::Box {
                add_css_class: "card",
                set_overflow: gtk::Overflow::Hidden,
                set_hexpand: true,
                set_vexpand: true,
                #[watch]
                set_visible: model.has_canvas(),

                gtk::Grid {
                    set_hexpand: true,
                    set_vexpand: true,

                    #[local_ref]
                    attach[0, 0, 1, 1] = canvas_widget -> IncompatExceptionsCanvas {
                        set_hexpand: true,
                        set_vexpand: true,
                    },

                    #[name(vscrollbar)]
                    attach[1, 0, 1, 1] = &gtk::Scrollbar {
                        set_orientation: gtk::Orientation::Vertical,
                        set_vexpand: true,
                    },

                    #[name(hscrollbar)]
                    attach[0, 1, 1, 1] = &gtk::Scrollbar {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_hexpand: true,
                    },
                },
            },

            // Empty state when periods, incompatibilities, or students are missing
            adw::Clamp {
                set_maximum_size: 480,
                set_tightening_threshold: 360,
                set_hexpand: true,
                set_vexpand: true,
                set_valign: gtk::Align::Center,
                #[watch]
                set_visible: !model.has_canvas(),

                gtk::Box {
                    add_css_class: "card",
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 6,
                    set_margin_top: 24,
                    set_margin_bottom: 24,
                    set_margin_start: 16,
                    set_margin_end: 16,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 8,
                        set_margin_top: 28,
                        set_margin_bottom: 28,
                        set_margin_start: 24,
                        set_margin_end: 24,

                        gtk::Label {
                            add_css_class: "title-4",
                            set_use_markup: false,
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            #[watch]
                            set_label: model.empty_state_title(),
                        },

                        gtk::Label {
                            add_css_class: "dimmed",
                            set_use_markup: false,
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            #[watch]
                            set_label: model.empty_state_body(),
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,
                            set_halign: gtk::Align::Center,
                            set_margin_top: 8,
                            #[watch]
                            set_visible: model.params.periods.is_empty(),

                            gtk::Button {
                                add_css_class: "suggested-action",
                                set_tooltip_text: Some("Ouvrir le panneau Planning général"),
                                connect_clicked => IncompatExceptionsInput::PeriodConfigurePeriods,

                                adw::ButtonContent {
                                    set_icon_name: "go-next-symbolic",
                                    set_label: "Configurer les périodes",
                                },
                            },
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,
                            set_halign: gtk::Align::Center,
                            set_margin_top: 8,
                            #[watch]
                            set_visible: !model.params.periods.is_empty()
                                && model.params.incompats.incompat_map.is_empty(),

                            gtk::Button {
                                add_css_class: "suggested-action",
                                set_tooltip_text: Some(
                                    "Ouvrir le panneau Incompatibilités horaires",
                                ),
                                connect_clicked => IncompatExceptionsInput::OpenIncompatibilities,

                                adw::ButtonContent {
                                    set_icon_name: "action-unavailable-symbolic",
                                    set_label: "Configurer les incompatibilités horaires",
                                },
                            },
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,
                            set_halign: gtk::Align::Center,
                            set_margin_top: 8,
                            #[watch]
                            set_visible: !model.params.periods.is_empty()
                                && !model.params.incompats.incompat_map.is_empty()
                                && model.params.students.student_map.is_empty(),

                            gtk::Button {
                                add_css_class: "suggested-action",
                                set_tooltip_text: Some("Ajouter un nouvel élève"),
                                connect_clicked => IncompatExceptionsInput::AddStudentClicked,

                                adw::ButtonContent {
                                    set_icon_name: "list-add-symbolic",
                                    set_label: "Ajouter un élève…",
                                },
                            },

                            gtk::Button {
                                add_css_class: "flat",
                                set_tooltip_text: Some("Ouvrir le panneau Importer"),
                                connect_clicked => IncompatExceptionsInput::OpenImportClicked,

                                adw::ButtonContent {
                                    set_icon_name: "document-open-symbolic",
                                    set_label: "Importer des élèves",
                                },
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
        let canvas = IncompatExceptionsCanvas::new();
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_target_clicked(move |target, rect| {
                input_sender.emit(IncompatExceptionsInput::TargetClicked(target, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_scrolled(move || {
                input_sender.emit(IncompatExceptionsInput::CanvasScrolled);
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_zoom_changed(move |z| {
                input_sender.emit(IncompatExceptionsInput::SetZoom(z));
            });
        }

        let zoom_controls = {
            let s_out = sender.input_sender().clone();
            let s_reset = sender.input_sender().clone();
            let s_in = sender.input_sender().clone();
            ZoomControls::new(
                move || s_out.emit(IncompatExceptionsInput::ZoomOut),
                move || s_reset.emit(IncompatExceptionsInput::ZoomReset),
                move || s_in.emit(IncompatExceptionsInput::ZoomIn),
            )
        };

        let students_header_popover = students_header_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                students_header_popover::PopoverOutput::AddStudent => {
                    IncompatExceptionsInput::AddStudentClicked
                }
                students_header_popover::PopoverOutput::OpenImportPanel => {
                    IncompatExceptionsInput::OpenImportClicked
                }
                students_header_popover::PopoverOutput::Closed => {
                    IncompatExceptionsInput::PopoverClosed(PopoverKind::StudentsHeader)
                }
            });

        let cell_popover =
            cell_popover::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    cell_popover::CellPopoverOutput::SetLevel(
                        period_id,
                        student_id,
                        incompat_id,
                        level,
                    ) => IncompatExceptionsInput::SetStudentLevel(
                        period_id,
                        student_id,
                        incompat_id,
                        level,
                    ),
                    cell_popover::CellPopoverOutput::ClearStudentPeriod(period_id, student_id) => {
                        IncompatExceptionsInput::ClearStudentPeriod(period_id, student_id)
                    }
                    cell_popover::CellPopoverOutput::Closed => {
                        IncompatExceptionsInput::PopoverClosed(PopoverKind::Cell)
                    }
                });

        let student_popover =
            student_popover::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    student_popover::StudentPopoverOutput::Edit(student_id) => {
                        IncompatExceptionsInput::StudentEdit(student_id)
                    }
                    student_popover::StudentPopoverOutput::EditAllPeriods(student_id) => {
                        IncompatExceptionsInput::EditStudentAllPeriods(student_id)
                    }
                    student_popover::StudentPopoverOutput::ClearAll(student_id) => {
                        IncompatExceptionsInput::ClearStudentAll(student_id)
                    }
                    student_popover::StudentPopoverOutput::SetPeriodPresence(
                        student_id,
                        period_id,
                        present,
                    ) => IncompatExceptionsInput::StudentSetPeriodPresence(
                        student_id, period_id, present,
                    ),
                    student_popover::StudentPopoverOutput::Delete(student_id) => {
                        IncompatExceptionsInput::StudentDelete(student_id)
                    }
                    student_popover::StudentPopoverOutput::Closed => {
                        IncompatExceptionsInput::PopoverClosed(PopoverKind::Student)
                    }
                });

        let period_popover =
            period_popover::Popover::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    period_popover::PeriodPopoverOutput::MergeWithPrevious(period_id) => {
                        IncompatExceptionsInput::PeriodMergeWithPrevious(period_id)
                    }
                    period_popover::PeriodPopoverOutput::Cut(period_id) => {
                        IncompatExceptionsInput::PeriodCut(period_id)
                    }
                    period_popover::PeriodPopoverOutput::EditDuration(period_id) => {
                        IncompatExceptionsInput::PeriodEditDuration(period_id)
                    }
                    period_popover::PeriodPopoverOutput::Duplicate(period_id) => {
                        IncompatExceptionsInput::DuplicatePeriod(period_id)
                    }
                    period_popover::PeriodPopoverOutput::ClearPeriod(period_id) => {
                        IncompatExceptionsInput::ClearPeriod(period_id)
                    }
                    period_popover::PeriodPopoverOutput::ConfigurePeriods => {
                        IncompatExceptionsInput::PeriodConfigurePeriods
                    }
                    period_popover::PeriodPopoverOutput::Delete(period_id) => {
                        IncompatExceptionsInput::PeriodDelete(period_id)
                    }
                    period_popover::PeriodPopoverOutput::Closed => {
                        IncompatExceptionsInput::PopoverClosed(PopoverKind::Period)
                    }
                });

        let all_periods_dialog = all_periods_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                all_periods_dialog::DialogOutput::Accepted {
                    student_id,
                    changes,
                } => IncompatExceptionsInput::AllPeriodsAccepted {
                    student_id,
                    changes,
                },
                all_periods_dialog::DialogOutput::PresentParent => {
                    IncompatExceptionsInput::PresentParent
                }
            });

        let duplicate_period_dialog = duplicate_period_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                duplicate_period_dialog::DialogOutput::Accepted(source_id, targets) => {
                    IncompatExceptionsInput::DuplicatePeriodAccepted(source_id, targets)
                }
                duplicate_period_dialog::DialogOutput::PresentParent => {
                    IncompatExceptionsInput::PresentParent
                }
            });

        let model = IncompatExceptions {
            params: Parameters::default(),
            grid_model: IncompatExceptionsModel::default(),
            freeze_headers: true,
            zoom: DEFAULT_ZOOM,
            zoom_controls,
            canvas,
            students_header_popover,
            cell_popover,
            student_popover,
            period_popover,
            all_periods_dialog,
            duplicate_period_dialog,
            open_popover: None,
            dismissed_target_on_press: None,
        };

        let canvas_widget = &model.canvas;
        let zoom_controls_widget = model.zoom_controls.widget();
        let widgets = view_output!();

        let hadj = model.canvas.hadjustment();
        let vadj = model.canvas.vadjustment();
        widgets.hscrollbar.set_adjustment(Some(&hadj));
        widgets.vscrollbar.set_adjustment(Some(&vadj));

        {
            let canvas_weak = model.canvas.downgrade();
            crate::editor::canvas_zoom::bind_scrollbar_auto_visibility(
                &hadj,
                &widgets.hscrollbar,
                move || canvas_weak.upgrade().map_or(DEFAULT_ZOOM, |c| c.zoom()),
            );
        }
        {
            let canvas_weak = model.canvas.downgrade();
            crate::editor::canvas_zoom::bind_scrollbar_auto_visibility(
                &vadj,
                &widgets.vscrollbar,
                move || canvas_weak.upgrade().map_or(DEFAULT_ZOOM, |c| c.zoom()),
            );
        }

        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.open_incompats_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(IncompatExceptionsInput::OpenIncompatibilities);
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.clear_all_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(IncompatExceptionsInput::ClearAllOverrides);
            });
        }

        let students_header_widget = model.students_header_popover.widget().clone();
        let cell_widget = model.cell_popover.widget().clone();
        let student_widget = model.student_popover.widget().clone();
        let period_widget = model.period_popover.widget().clone();
        students_header_widget.set_parent(&model.canvas);
        cell_widget.set_parent(&model.canvas);
        student_widget.set_parent(&model.canvas);
        period_widget.set_parent(&model.canvas);

        let popover_weaks = vec![
            students_header_widget
                .upcast_ref::<gtk::Widget>()
                .downgrade(),
            cell_widget.upcast_ref::<gtk::Widget>().downgrade(),
            student_widget.upcast_ref::<gtk::Widget>().downgrade(),
            period_widget.upcast_ref::<gtk::Widget>().downgrade(),
        ];

        {
            let input_sender = sender.input_sender().clone();
            model.canvas.connect_unmap(move |_| {
                input_sender.emit(IncompatExceptionsInput::DismissPopover);
            });
        }

        let window_hooks_installed = Cell::new(false);
        {
            let input_sender = sender.input_sender().clone();
            model.canvas.connect_map(move |canvas| {
                if window_hooks_installed.get() {
                    return;
                }
                let Some(window) = canvas.root().and_downcast::<gtk::Window>() else {
                    return;
                };
                window_hooks_installed.set(true);

                {
                    let input_sender = input_sender.clone();
                    window.connect_is_active_notify(move |win| {
                        if !win.is_active() {
                            input_sender.emit(IncompatExceptionsInput::DismissPopover);
                        }
                    });
                }

                let window_click = gtk::GestureClick::new();
                window_click.set_button(0);
                window_click.set_propagation_phase(gtk::PropagationPhase::Capture);
                {
                    let input_sender = input_sender.clone();
                    let popover_weaks = popover_weaks.clone();
                    let window_weak = window.downgrade();
                    window_click.connect_pressed(move |_, _n_press, x, y| {
                        let Some(win) = window_weak.upgrade() else {
                            return;
                        };
                        if let Some(picked) = win.pick(x, y, gtk::PickFlags::DEFAULT)
                            && popover_weaks.iter().any(|weak| {
                                weak.upgrade()
                                    .is_some_and(|pop| picked == pop || picked.is_ancestor(&pop))
                            })
                        {
                            return;
                        }
                        input_sender.emit(IncompatExceptionsInput::WindowPressedOutsidePopover);
                    });
                }
                window.add_controller(window_click);
            });
        }

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            IncompatExceptionsInput::Update(new_params) => {
                self.params = new_params;

                self.grid_model = IncompatExceptionsModel::build(
                    &self.params.periods,
                    &self.params.weeks,
                    &self.params.subjects,
                    &self.params.students,
                    &self.params.assignments,
                    &self.params.incompats,
                );
                self.canvas.set_model(self.grid_model.clone());
                if !self.has_canvas() {
                    self.close_open_popover();
                } else {
                    self.sync_open_popover();
                }
                self.canvas.set_open_target(self.open_popover);
            }
            IncompatExceptionsInput::ToggleFreezeHeaders(frozen) => {
                self.freeze_headers = frozen;
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                self.canvas.set_frozen(frozen);
            }
            IncompatExceptionsInput::ZoomIn => {
                if self.has_canvas() {
                    self.apply_zoom(zoom_step_in(self.zoom));
                }
            }
            IncompatExceptionsInput::ZoomOut => {
                if self.has_canvas() {
                    self.apply_zoom(zoom_step_out(self.zoom));
                }
            }
            IncompatExceptionsInput::ZoomReset => {
                if self.has_canvas() {
                    self.apply_zoom(DEFAULT_ZOOM);
                }
            }
            IncompatExceptionsInput::SetZoom(_z) => {
                let z = self.canvas.zoom();
                if (self.zoom - z).abs() > 1e-6 {
                    self.zoom = z;
                    self.zoom_controls.set_zoom(z);
                }
            }
            IncompatExceptionsInput::TargetClicked(target, pointing_to) => {
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                match target {
                    HitTarget::None => {}
                    HitTarget::StudentsHeader => {
                        self.open_popover_for_students_header(pointing_to);
                    }
                    HitTarget::Cell(student_id, period_id) => {
                        self.open_popover_for_cell(student_id, period_id, pointing_to);
                    }
                    HitTarget::StudentRow(student_id) => {
                        self.open_popover_for_student(student_id, pointing_to);
                    }
                    HitTarget::PeriodHeader(period_id) => {
                        self.open_popover_for_period(period_id, pointing_to);
                    }
                }
            }
            IncompatExceptionsInput::CanvasScrolled => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
            }
            IncompatExceptionsInput::WindowPressedOutsidePopover => {
                self.dismissed_target_on_press = self.close_open_popover();
            }
            IncompatExceptionsInput::DismissPopover => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
            }
            IncompatExceptionsInput::PopoverClosed(kind) => {
                if self.open_popover.and_then(HitTarget::popover_kind) == Some(kind) {
                    self.open_popover = None;
                    self.dismissed_target_on_press = None;
                    self.canvas.set_open_target(None);
                }
            }
            IncompatExceptionsInput::AddStudentClicked => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                sender
                    .output(IncompatExceptionsOutput::DirectEdit(
                        DirectEditRequest::AddStudent,
                    ))
                    .unwrap();
            }
            IncompatExceptionsInput::OpenImportClicked => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                sender
                    .output(IncompatExceptionsOutput::OpenImportPanel)
                    .unwrap();
            }
            IncompatExceptionsInput::SetStudentLevel(period_id, student_id, incompat_id, level) => {
                sender
                    .output(IncompatExceptionsOutput::UpdateOp(
                        UpdateOp::Incompatibilities(IncompatibilitiesUpdateOp::SetStudentLevel(
                            period_id,
                            student_id,
                            incompat_id,
                            level,
                        )),
                    ))
                    .unwrap();
            }
            IncompatExceptionsInput::ClearStudentPeriod(period_id, student_id) => {
                sender
                    .output(IncompatExceptionsOutput::UpdateOp(
                        UpdateOp::Incompatibilities(
                            IncompatibilitiesUpdateOp::ClearStudentPeriodOverrides(
                                period_id, student_id,
                            ),
                        ),
                    ))
                    .unwrap();
            }
            IncompatExceptionsInput::StudentEdit(student_id) => {
                sender
                    .output(IncompatExceptionsOutput::DirectEdit(
                        DirectEditRequest::EditStudent(student_id),
                    ))
                    .unwrap();
            }
            IncompatExceptionsInput::StudentSetPeriodPresence(student_id, period_id, present) => {
                if let Some(op) =
                    build_student_period_presence_op(&self.params, student_id, period_id, present)
                {
                    sender
                        .output(IncompatExceptionsOutput::UpdateOp(op))
                        .unwrap();
                }
            }
            IncompatExceptionsInput::StudentDelete(student_id) => {
                sender
                    .output(IncompatExceptionsOutput::UpdateOp(UpdateOp::Students(
                        StudentsUpdateOp::DeleteStudent(student_id),
                    )))
                    .unwrap();
            }
            IncompatExceptionsInput::EditStudentAllPeriods(student_id) => {
                if let Some(data) = self.grid_model.build_all_periods_dialog_data(student_id) {
                    self.all_periods_dialog
                        .sender()
                        .send(all_periods_dialog::DialogInput::Open(data))
                        .unwrap();
                }
            }
            IncompatExceptionsInput::AllPeriodsAccepted {
                student_id,
                changes,
            } => {
                if !changes.is_empty() {
                    sender
                        .output(IncompatExceptionsOutput::UpdateOp(
                            UpdateOp::Incompatibilities(
                                IncompatibilitiesUpdateOp::SetStudentLevelsAllPeriods(
                                    student_id, changes,
                                ),
                            ),
                        ))
                        .unwrap();
                }
            }
            IncompatExceptionsInput::ClearStudentAll(student_id) => {
                sender
                    .output(IncompatExceptionsOutput::UpdateOp(
                        UpdateOp::Incompatibilities(
                            IncompatibilitiesUpdateOp::ClearStudentAllOverrides(student_id),
                        ),
                    ))
                    .unwrap();
            }
            IncompatExceptionsInput::PeriodMergeWithPrevious(period_id) => {
                sender
                    .output(IncompatExceptionsOutput::UpdateOp(
                        UpdateOp::GeneralPlanning(
                            GeneralPlanningUpdateOp::MergeWithPreviousPeriod(period_id),
                        ),
                    ))
                    .unwrap();
            }
            IncompatExceptionsInput::PeriodCut(period_id) => {
                sender
                    .output(IncompatExceptionsOutput::DirectEdit(
                        DirectEditRequest::CutPeriod(period_id),
                    ))
                    .unwrap();
            }
            IncompatExceptionsInput::PeriodEditDuration(period_id) => {
                sender
                    .output(IncompatExceptionsOutput::DirectEdit(
                        DirectEditRequest::EditPeriodDuration(period_id),
                    ))
                    .unwrap();
            }
            IncompatExceptionsInput::DuplicatePeriod(source_period_id) => {
                if let Some(data) = self
                    .grid_model
                    .build_duplicate_period_dialog_data(source_period_id)
                {
                    self.duplicate_period_dialog
                        .sender()
                        .send(duplicate_period_dialog::DialogInput::Open(data))
                        .unwrap();
                }
            }
            IncompatExceptionsInput::DuplicatePeriodAccepted(source_id, targets) => {
                sender
                    .output(IncompatExceptionsOutput::UpdateOp(
                        UpdateOp::Incompatibilities(
                            IncompatibilitiesUpdateOp::DuplicatePeriodOverrides(source_id, targets),
                        ),
                    ))
                    .unwrap();
            }
            IncompatExceptionsInput::ClearPeriod(period_id) => {
                sender
                    .output(IncompatExceptionsOutput::UpdateOp(
                        UpdateOp::Incompatibilities(
                            IncompatibilitiesUpdateOp::ClearPeriodOverrides(period_id),
                        ),
                    ))
                    .unwrap();
            }
            IncompatExceptionsInput::PeriodConfigurePeriods => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                sender
                    .output(IncompatExceptionsOutput::OpenGeneralPlanning)
                    .unwrap();
            }
            IncompatExceptionsInput::PeriodDelete(period_id) => {
                sender
                    .output(IncompatExceptionsOutput::UpdateOp(
                        UpdateOp::GeneralPlanning(GeneralPlanningUpdateOp::DeletePeriodAndWeeks(
                            period_id,
                        )),
                    ))
                    .unwrap();
            }
            IncompatExceptionsInput::ClearAllOverrides => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                if !self.params.incompats.overrides.is_empty() {
                    sender
                        .output(IncompatExceptionsOutput::UpdateOp(
                            UpdateOp::Incompatibilities(
                                IncompatibilitiesUpdateOp::ClearAllOverrides,
                            ),
                        ))
                        .unwrap();
                }
            }
            IncompatExceptionsInput::OpenIncompatibilities => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                sender
                    .output(IncompatExceptionsOutput::OpenIncompatibilities)
                    .unwrap();
            }
            IncompatExceptionsInput::PresentParent => {
                sender
                    .output(IncompatExceptionsOutput::PresentParent)
                    .unwrap();
            }
        }
    }
}

impl IncompatExceptions {
    fn apply_zoom(&mut self, target: f64) {
        let z = clamp_zoom(target);
        if (self.zoom - z).abs() <= 1e-6 && (self.canvas.zoom() - z).abs() <= 1e-6 {
            return;
        }
        self.zoom = z;
        self.zoom_controls.set_zoom(z);
        self.canvas.set_zoom(z);
    }

    fn has_canvas(&self) -> bool {
        !self.params.periods.is_empty()
            && !self.params.incompats.incompat_map.is_empty()
            && !self.params.students.student_map.is_empty()
    }

    fn section_subtitle(&self) -> String {
        let period_count = self.params.periods.period_count();
        let incompat_count = self.params.incompats.incompat_map.len();
        if period_count == 0 || incompat_count == 0 || self.params.students.student_map.is_empty() {
            return String::from(
                "Définissez des exceptions individuelles aux incompatibilités horaires par période et par élève.",
            );
        }
        let override_count = self.params.incompats.overrides.len();
        let period_word = if period_count <= 1 {
            "période"
        } else {
            "périodes"
        };
        let incompat_word = if incompat_count <= 1 {
            "incompatibilité"
        } else {
            "incompatibilités"
        };
        let override_part = if override_count == 0 {
            String::from("aucune exception")
        } else if override_count == 1 {
            String::from("1 exception")
        } else {
            format!("{override_count} exceptions")
        };
        format!(
            "{period_count} {period_word} · {incompat_count} {incompat_word} · {override_part}."
        )
    }

    fn empty_state_title(&self) -> &'static str {
        if self.params.periods.is_empty() {
            "Aucune période configurée"
        } else if self.params.incompats.incompat_map.is_empty() {
            "Aucune incompatibilité horaire définie"
        } else {
            "Aucun élève enregistré"
        }
    }

    fn empty_state_body(&self) -> &'static str {
        if self.params.periods.is_empty() {
            "Ajoutez d'abord des périodes dans le panneau Planning général pour gérer les exceptions."
        } else if self.params.incompats.incompat_map.is_empty() {
            "Définissez d'abord des incompatibilités dans le panneau Incompatibilités horaires pour y ajouter des exceptions."
        } else {
            "Ajoutez un premier élève ou importez une liste pour définir des exceptions aux incompatibilités."
        }
    }

    fn close_popover_kind(&self, kind: PopoverKind) {
        match kind {
            PopoverKind::StudentsHeader => {
                self.students_header_popover
                    .sender()
                    .send(students_header_popover::PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::Cell => {
                self.cell_popover
                    .sender()
                    .send(cell_popover::CellPopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::Student => {
                self.student_popover
                    .sender()
                    .send(student_popover::StudentPopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::Period => {
                self.period_popover
                    .sender()
                    .send(period_popover::PeriodPopoverInput::Close)
                    .unwrap();
            }
        }
    }

    fn close_open_popover(&mut self) -> Option<HitTarget> {
        let prev = self.open_popover.take()?;
        self.canvas.set_open_target(None);
        if let Some(kind) = prev.popover_kind() {
            self.close_popover_kind(kind);
        }
        Some(prev)
    }

    fn build_cell_popover_sync_data(
        &self,
        student_id: StudentId,
        period_id: PeriodId,
    ) -> Option<cell_popover::CellPopoverSyncData> {
        let s_idx = self.grid_model.find_student(student_id)?;
        let p_idx = self.grid_model.find_period(period_id)?;
        let student = &self.grid_model.students[s_idx];
        let period = &self.grid_model.periods[p_idx];
        let active = self.grid_model.cells[s_idx][p_idx].as_active()?;
        Some(cell_popover::CellPopoverSyncData {
            student_name: student.full_name.clone(),
            period_label: period.full_label.clone(),
            subjects: active.subjects.clone(),
            override_count: active.override_count,
        })
    }

    fn build_student_popover_sync_data(
        &self,
        student_id: StudentId,
    ) -> Option<student_popover::StudentPopoverSyncData> {
        let base = colloscope_students::build_student_popover_sync_data(&self.params, student_id)?;
        let (applicable_count, total_overrides, periods_with_overrides) =
            self.grid_model.student_summary(student_id);
        Some(student_popover::StudentPopoverSyncData {
            full_name: base.full_name,
            email: base.email,
            tel: base.tel,
            summary: format_student_override_summary(total_overrides, periods_with_overrides),
            has_applicable_incompats: applicable_count > 0,
            has_overrides: total_overrides > 0,
            periods: base.periods,
        })
    }

    fn build_period_popover_sync_data(
        &self,
        period_id: PeriodId,
    ) -> Option<period_popover::PeriodPopoverSyncData> {
        let p_idx = self.grid_model.find_period(period_id)?;
        let period = &self.grid_model.periods[p_idx];
        let week_count = self
            .params
            .weeks
            .week_count_for_period(period_id)
            .unwrap_or(0);
        Some(period_popover::PeriodPopoverSyncData {
            title: period.short_title.clone(),
            subtitle: period.subtitle.clone(),
            summary: period.summary(),
            can_merge: period.period_index > 0,
            can_cut: week_count >= 2,
            can_duplicate: period.can_duplicate,
            duplicate_tooltip: period.duplicate_tooltip.clone(),
            has_overrides: period.override_count > 0,
        })
    }

    fn open_popover_for_students_header(&mut self, pointing_to: gtk::gdk::Rectangle) {
        if let Some(prev_kind) = self.open_popover.and_then(HitTarget::popover_kind)
            && prev_kind != PopoverKind::StudentsHeader
        {
            self.close_popover_kind(prev_kind);
        }
        let target = HitTarget::StudentsHeader;
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.students_header_popover
            .sender()
            .send(students_header_popover::PopoverInput::Open(
                students_header_popover::PopoverOpenData {
                    summary: colloscope_students::students_header_summary(&self.params),
                    pointing_to,
                },
            ))
            .unwrap();
    }

    fn open_popover_for_cell(
        &mut self,
        student_id: StudentId,
        period_id: PeriodId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync) = self.build_cell_popover_sync_data(student_id, period_id) else {
            self.close_open_popover();
            return;
        };
        if let Some(prev_kind) = self.open_popover.and_then(HitTarget::popover_kind)
            && prev_kind != PopoverKind::Cell
        {
            self.close_popover_kind(prev_kind);
        }
        let target = HitTarget::Cell(student_id, period_id);
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.cell_popover
            .sender()
            .send(cell_popover::CellPopoverInput::Open(
                cell_popover::CellPopoverOpenData {
                    student_id,
                    period_id,
                    student_name: sync.student_name,
                    period_label: sync.period_label,
                    subjects: sync.subjects,
                    override_count: sync.override_count,
                    pointing_to,
                },
            ))
            .unwrap();
    }

    fn open_popover_for_student(
        &mut self,
        student_id: StudentId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync) = self.build_student_popover_sync_data(student_id) else {
            self.close_open_popover();
            return;
        };
        if let Some(prev_kind) = self.open_popover.and_then(HitTarget::popover_kind)
            && prev_kind != PopoverKind::Student
        {
            self.close_popover_kind(prev_kind);
        }
        let target = HitTarget::StudentRow(student_id);
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.student_popover
            .sender()
            .send(student_popover::StudentPopoverInput::Open(
                student_popover::StudentPopoverOpenData {
                    student_id,
                    full_name: sync.full_name,
                    email: sync.email,
                    tel: sync.tel,
                    summary: sync.summary,
                    has_applicable_incompats: sync.has_applicable_incompats,
                    has_overrides: sync.has_overrides,
                    periods: sync.periods,
                    pointing_to,
                },
            ))
            .unwrap();
    }

    fn open_popover_for_period(&mut self, period_id: PeriodId, pointing_to: gtk::gdk::Rectangle) {
        let Some(sync) = self.build_period_popover_sync_data(period_id) else {
            self.close_open_popover();
            return;
        };
        if let Some(prev_kind) = self.open_popover.and_then(HitTarget::popover_kind)
            && prev_kind != PopoverKind::Period
        {
            self.close_popover_kind(prev_kind);
        }
        let target = HitTarget::PeriodHeader(period_id);
        self.open_popover = Some(target);
        self.canvas.set_open_target(Some(target));
        self.period_popover
            .sender()
            .send(period_popover::PeriodPopoverInput::Open(
                period_popover::PeriodPopoverOpenData {
                    period_id,
                    title: sync.title,
                    subtitle: sync.subtitle,
                    summary: sync.summary,
                    can_merge: sync.can_merge,
                    can_cut: sync.can_cut,
                    can_duplicate: sync.can_duplicate,
                    duplicate_tooltip: sync.duplicate_tooltip,
                    has_overrides: sync.has_overrides,
                    pointing_to,
                },
            ))
            .unwrap();
    }

    fn sync_open_popover(&mut self) {
        let Some(target) = self.open_popover else {
            return;
        };
        match target {
            HitTarget::None => {}
            HitTarget::StudentsHeader => {
                self.students_header_popover
                    .sender()
                    .send(students_header_popover::PopoverInput::Sync(
                        students_header_popover::PopoverSyncData {
                            summary: colloscope_students::students_header_summary(&self.params),
                        },
                    ))
                    .unwrap();
            }
            HitTarget::Cell(student_id, period_id) => {
                match self.build_cell_popover_sync_data(student_id, period_id) {
                    Some(sync) => {
                        self.cell_popover
                            .sender()
                            .send(cell_popover::CellPopoverInput::Sync(sync))
                            .unwrap();
                    }
                    None => {
                        self.close_open_popover();
                    }
                }
            }
            HitTarget::StudentRow(student_id) => {
                match self.build_student_popover_sync_data(student_id) {
                    Some(sync) => {
                        self.student_popover
                            .sender()
                            .send(student_popover::StudentPopoverInput::Sync(sync))
                            .unwrap();
                    }
                    None => {
                        self.close_open_popover();
                    }
                }
            }
            HitTarget::PeriodHeader(period_id) => {
                match self.build_period_popover_sync_data(period_id) {
                    Some(sync) => {
                        self.period_popover
                            .sender()
                            .send(period_popover::PeriodPopoverInput::Sync(sync))
                            .unwrap();
                    }
                    None => {
                        self.close_open_popover();
                    }
                }
            }
        }
    }
}
