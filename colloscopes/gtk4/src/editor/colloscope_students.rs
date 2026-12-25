use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, ObjectExt, OrientableExt, ToggleButtonExt, WidgetExt,
};
use relm4::FactorySender;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, SimpleComponent,
};
use relm4::{adw, gtk};

use collomatique_state_colloscopes::PeriodId;
use collomatique_state_colloscopes::colloscope_params::Parameters;

use crate::editor::canvas_zoom::{
    DEFAULT_ZOOM, ZoomControls, clamp_zoom, zoom_step_in, zoom_step_out,
};
use crate::editor::entity_dialogs::DirectEditRequest;

mod cell_popover;
mod contact_popover;
mod duplicate_enrollments_dialog;
mod info_canvas;
mod info_display;
mod info_layout;
mod info_model;
mod period_cell_popover;
mod period_popover;
mod presence_popover;
pub(crate) mod student_popover;
mod students_canvas;
mod students_display;
pub(crate) mod students_header_popover;
mod students_layout;
pub(crate) mod students_model;
mod subject_popover;

pub(crate) use student_popover::{
    build_student_period_presence_op, build_student_popover_sync_data,
};
pub(crate) use students_model::{format_student_row_tooltip, students_header_summary};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Enrollments,
    Info,
    Period(PeriodId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoomSource {
    Enrollments,
    Info,
    Period,
}

#[derive(Debug)]
pub enum ColloscopeStudentsInput {
    Update(Parameters),
    ToggleFreezeHeaders(bool),
    ZoomIn,
    ZoomOut,
    ZoomReset,
    CanvasZoomChanged(ZoomSource, f64),
    SelectTab(ActiveTab),
    DuplicateActivePeriod,
    UpdateOp(collomatique_ops::UpdateOp),
    DirectEdit(DirectEditRequest),
    OpenImportPanel,
    OpenSubjects,
    OpenGeneralPlanning,
    PresentParent,
}

#[derive(Debug)]
pub enum ColloscopeStudentsOutput {
    UpdateOp(collomatique_ops::UpdateOp),
    DirectEdit(DirectEditRequest),
    OpenImportPanel,
    OpenSubjects,
    OpenGeneralPlanning,
    PresentParent,
}

pub struct ColloscopeStudents {
    params: Parameters,
    freeze_headers: bool,
    zoom: f64,
    zoom_controls: ZoomControls,
    active_tab: ActiveTab,
    students_display: Controller<students_display::Display>,
    info_display: Controller<info_display::Display>,
    period_display: Controller<students_display::Display>,
    duplicate_enrollments_dialog: Controller<duplicate_enrollments_dialog::Dialog>,
    period_tab_buttons: FactoryVecDeque<PeriodTabButton>,
}

impl ColloscopeStudents {
    fn selected_period_id(&self) -> Option<PeriodId> {
        match self.active_tab {
            ActiveTab::Enrollments | ActiveTab::Info => None,
            ActiveTab::Period(period_id) => Some(period_id),
        }
    }

    fn selected_period_index(&self) -> Option<usize> {
        let period_id = self.selected_period_id()?;
        self.params.periods.find_period_position(period_id)
    }

    fn duplicate_period_tooltip(&self) -> String {
        if self.params.periods.period_count() < 2 {
            "Ajoutez au moins une autre période pour dupliquer".to_string()
        } else if let Some(idx) = self.selected_period_index() {
            format!(
                "Dupliquer les inscriptions de la période {} vers d'autres périodes",
                idx + 1
            )
        } else {
            "Dupliquer les inscriptions vers d'autres périodes".to_string()
        }
    }

    fn rebuild_period_tab_buttons(&mut self) {
        let tabs: Vec<PeriodTabData> = self
            .params
            .periods
            .period_ids()
            .enumerate()
            .map(|(idx, period_id)| {
                let rendered = collomatique_ui_text::rendering::render_period(
                    &self.params.periods,
                    &self.params.weeks,
                    period_id,
                )
                .unwrap_or_else(|_| (idx + 1).to_string());
                PeriodTabData {
                    period_id,
                    label: format!("Période {}", idx + 1),
                    tooltip: format!("Période {rendered}"),
                    active: self.active_tab == ActiveTab::Period(period_id),
                }
            })
            .collect();

        crate::tools::factories::update_vec_deque(
            &mut self.period_tab_buttons,
            tabs.into_iter(),
            PeriodTabInput::UpdateData,
        );
    }

    fn push_period_display_update(&self) {
        self.period_display
            .sender()
            .send(students_display::DisplayInput::UpdateForPeriod(
                self.params.clone(),
                self.selected_period_id(),
            ))
            .unwrap();
    }

    fn dismiss_all_popovers(&self) {
        self.students_display
            .sender()
            .send(students_display::DisplayInput::DismissPopover)
            .unwrap();
        self.info_display
            .sender()
            .send(info_display::DisplayInput::DismissPopover)
            .unwrap();
        self.period_display
            .sender()
            .send(students_display::DisplayInput::DismissPopover)
            .unwrap();
    }

    fn apply_zoom(&mut self, zoom: f64, skip_source: Option<ZoomSource>) {
        let z = clamp_zoom(zoom);
        if (self.zoom - z).abs() < 1e-6 {
            return;
        }
        self.zoom = z;
        self.zoom_controls.set_zoom(z);
        if skip_source != Some(ZoomSource::Enrollments) {
            self.students_display
                .sender()
                .send(students_display::DisplayInput::SetZoom(z))
                .unwrap();
        }
        if skip_source != Some(ZoomSource::Info) {
            self.info_display
                .sender()
                .send(info_display::DisplayInput::SetZoom(z))
                .unwrap();
        }
        if skip_source != Some(ZoomSource::Period) {
            self.period_display
                .sender()
                .send(students_display::DisplayInput::SetZoom(z))
                .unwrap();
        }
    }
}

#[relm4::component(pub)]
impl SimpleComponent for ColloscopeStudents {
    type Init = ();
    type Input = ColloscopeStudentsInput;
    type Output = ColloscopeStudentsOutput;

    view! {
        #[root]
        gtk::Box {
            set_hexpand: true,
            set_vexpand: true,
            set_orientation: gtk::Orientation::Vertical,

            gtk::Box {
                set_hexpand: true,
                set_vexpand: true,
                set_orientation: gtk::Orientation::Vertical,
                set_margin_top: 16,
                set_margin_bottom: 12,
                set_margin_start: 18,
                set_margin_end: 18,
                set_spacing: 12,

                gtk::Box {
                    set_hexpand: true,
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 8,
                    set_valign: gtk::Align::Center,

                    gtk::Label {
                        add_css_class: "title-3",
                        set_halign: gtk::Align::Start,
                        set_valign: gtk::Align::Center,
                        set_label: "Élèves",
                    },

                    #[name(add_menu_button)]
                    gtk::MenuButton {
                        set_icon_name: "list-add-symbolic",
                        add_css_class: "flat",
                        add_css_class: "circular",
                        set_valign: gtk::Align::Center,
                        set_tooltip_text: Some("Ajouter…"),
                        #[wrap(Some)]
                        set_popover = &gtk::Popover {
                            gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 2,
                                set_margin_top: 6,
                                set_margin_bottom: 6,
                                set_margin_start: 6,
                                set_margin_end: 6,

                                #[name(add_student_btn)]
                                gtk::Button {
                                    add_css_class: "flat",
                                    set_hexpand: true,
                                    set_tooltip_text: Some("Ajouter un nouvel élève"),

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 8,

                                        gtk::Image {
                                            set_icon_name: Some("avatar-default-symbolic"),
                                        },

                                        gtk::Label {
                                            set_use_markup: false,
                                            set_halign: gtk::Align::Start,
                                            set_xalign: 0.0,
                                            set_label: "Nouvel élève…",
                                        },
                                    },
                                },

                                #[name(add_subject_btn)]
                                gtk::Button {
                                    add_css_class: "flat",
                                    set_hexpand: true,
                                    set_tooltip_text: Some("Ajouter une nouvelle matière"),

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 8,

                                        gtk::Image {
                                            set_icon_name: Some("accessories-dictionary-symbolic"),
                                        },

                                        gtk::Label {
                                            set_use_markup: false,
                                            set_halign: gtk::Align::Start,
                                            set_xalign: 0.0,
                                            set_label: "Nouvelle matière…",
                                        },
                                    },
                                },

                                #[name(add_period_btn)]
                                gtk::Button {
                                    add_css_class: "flat",
                                    set_hexpand: true,
                                    set_tooltip_text: Some(
                                        "Ajouter une nouvelle période à la fin du planning",
                                    ),

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 8,

                                        gtk::Image {
                                            set_icon_name: Some("x-office-calendar-symbolic"),
                                        },

                                        gtk::Label {
                                            set_use_markup: false,
                                            set_halign: gtk::Align::Start,
                                            set_xalign: 0.0,
                                            set_label: "Nouvelle période…",
                                        },
                                    },
                                },
                            },
                        },
                    },

                    gtk::ToggleButton {
                        set_active: true,
                        add_css_class: "flat",
                        add_css_class: "circular",
                        set_valign: gtk::Align::Center,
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
                            sender.input(ColloscopeStudentsInput::ToggleFreezeHeaders(
                                btn.is_active(),
                            ));
                        },
                    },

                    #[local_ref]
                    zoom_controls_box -> gtk::Box {},

                    #[name(options_menu_button)]
                    gtk::MenuButton {
                        set_icon_name: "view-more-symbolic",
                        add_css_class: "flat",
                        add_css_class: "circular",
                        set_valign: gtk::Align::Center,
                        set_tooltip_text: Some("Options des élèves"),
                        #[wrap(Some)]
                        set_popover = &gtk::Popover {
                            gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 2,
                                set_margin_top: 6,
                                set_margin_bottom: 6,
                                set_margin_start: 6,
                                set_margin_end: 6,
                                set_width_request: 260,

                                #[name(import_students_btn)]
                                gtk::Button {
                                    add_css_class: "flat",
                                    set_hexpand: true,
                                    set_tooltip_text: Some("Ouvrir le panneau Importer"),

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 8,

                                        gtk::Image {
                                            set_icon_name: Some("document-open-symbolic"),
                                        },

                                        gtk::Label {
                                            set_use_markup: false,
                                            set_halign: gtk::Align::Start,
                                            set_xalign: 0.0,
                                            set_label: "Importer des élèves",
                                        },
                                    },
                                },

                                #[name(configure_subjects_btn)]
                                gtk::Button {
                                    add_css_class: "flat",
                                    set_hexpand: true,
                                    set_tooltip_text: Some("Ouvrir le panneau Matières"),

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 8,

                                        gtk::Image {
                                            set_icon_name: Some("accessories-dictionary-symbolic"),
                                        },

                                        gtk::Label {
                                            set_use_markup: false,
                                            set_halign: gtk::Align::Start,
                                            set_xalign: 0.0,
                                            set_label: "Configurer les matières",
                                        },
                                    },
                                },

                                #[name(configure_periods_btn)]
                                gtk::Button {
                                    add_css_class: "flat",
                                    set_hexpand: true,
                                    set_tooltip_text: Some("Ouvrir le panneau Planning général"),

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 8,

                                        gtk::Image {
                                            set_icon_name: Some("x-office-calendar-symbolic"),
                                        },

                                        gtk::Label {
                                            set_use_markup: false,
                                            set_halign: gtk::Align::Start,
                                            set_xalign: 0.0,
                                            set_label: "Configurer les périodes",
                                        },
                                    },
                                },
                            },
                        },
                    },

                    gtk::Box {
                        set_hexpand: true,
                        set_orientation: gtk::Orientation::Horizontal,
                    },

                    gtk::Button {
                        set_valign: gtk::Align::Center,
                        #[watch]
                        set_visible: matches!(model.active_tab, ActiveTab::Period(_)),
                        #[watch]
                        set_sensitive: model.params.periods.period_count() >= 2,
                        #[watch]
                        set_tooltip_text: Some(&model.duplicate_period_tooltip()),
                        connect_clicked => ColloscopeStudentsInput::DuplicateActivePeriod,

                        adw::ButtonContent {
                            set_icon_name: "edit-copy-symbolic",
                            set_label: "Dupliquer la période…",
                        },
                    },
                },

                #[local_ref]
                students_display_box -> gtk::Box {
                    set_hexpand: true,
                    set_vexpand: true,
                    #[watch]
                    set_visible: model.active_tab == ActiveTab::Enrollments,
                },

                #[local_ref]
                info_display_box -> gtk::Box {
                    set_hexpand: true,
                    set_vexpand: true,
                    #[watch]
                    set_visible: model.active_tab == ActiveTab::Info,
                },

                #[local_ref]
                period_display_box -> gtk::Box {
                    set_hexpand: true,
                    set_vexpand: true,
                    #[watch]
                    set_visible: matches!(model.active_tab, ActiveTab::Period(_)),
                },
            },

            gtk::Separator {
                set_orientation: gtk::Orientation::Horizontal,
            },

            gtk::Box {
                add_css_class: "toolbar",
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 6,

                #[name(enrollments_tab_btn)]
                gtk::ToggleButton {
                    add_css_class: "flat",
                    set_label: "Inscriptions",
                    set_tooltip_text: Some("Inscriptions des élèves dans les matières"),
                    #[track(enrollments_tab_btn.is_active() != (model.active_tab == ActiveTab::Enrollments))]
                    #[block_signal(enrollments_toggled)]
                    set_active: model.active_tab == ActiveTab::Enrollments,
                    connect_toggled[sender] => move |btn| {
                        if btn.is_active() {
                            sender.input(ColloscopeStudentsInput::SelectTab(
                                ActiveTab::Enrollments,
                            ));
                        } else {
                            // Keep the current tab active instead of untoggling to nothing.
                            btn.set_active(true);
                        }
                    } @ enrollments_toggled,
                },

                #[name(info_tab_btn)]
                gtk::ToggleButton {
                    add_css_class: "flat",
                    set_label: "Infos et présences",
                    set_tooltip_text: Some("Coordonnées des élèves et présences par période"),
                    #[track(info_tab_btn.is_active() != (model.active_tab == ActiveTab::Info))]
                    #[block_signal(info_toggled)]
                    set_active: model.active_tab == ActiveTab::Info,
                    connect_toggled[sender] => move |btn| {
                        if btn.is_active() {
                            sender.input(ColloscopeStudentsInput::SelectTab(ActiveTab::Info));
                        } else {
                            // Keep the current tab active instead of untoggling to nothing.
                            btn.set_active(true);
                        }
                    } @ info_toggled,
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Vertical,
                    #[watch]
                    set_visible: !model.params.periods.is_empty(),
                },

                #[name(tabs_scroller)]
                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_propagate_natural_height: true,
                    set_policy: (gtk::PolicyType::Automatic, gtk::PolicyType::Never),
                    #[watch]
                    set_visible: !model.params.periods.is_empty(),

                    #[local_ref]
                    period_tab_buttons_box -> gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 4,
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
        let students_display = students_display::Display::builder()
            .launch(students_display::DisplayMode::AllPeriods)
            .forward(sender.input_sender(), |msg| match msg {
                students_display::DisplayOutput::UpdateOp(op) => {
                    ColloscopeStudentsInput::UpdateOp(op)
                }
                students_display::DisplayOutput::DirectEdit(req) => {
                    ColloscopeStudentsInput::DirectEdit(req)
                }
                students_display::DisplayOutput::OpenImportPanel => {
                    ColloscopeStudentsInput::OpenImportPanel
                }
                students_display::DisplayOutput::ZoomChanged(z) => {
                    ColloscopeStudentsInput::CanvasZoomChanged(ZoomSource::Enrollments, z)
                }
            });

        let info_display =
            info_display::Display::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    info_display::DisplayOutput::UpdateOp(op) => {
                        ColloscopeStudentsInput::UpdateOp(op)
                    }
                    info_display::DisplayOutput::DirectEdit(req) => {
                        ColloscopeStudentsInput::DirectEdit(req)
                    }
                    info_display::DisplayOutput::OpenImportPanel => {
                        ColloscopeStudentsInput::OpenImportPanel
                    }
                    info_display::DisplayOutput::OpenGeneralPlanning => {
                        ColloscopeStudentsInput::OpenGeneralPlanning
                    }
                    info_display::DisplayOutput::PresentParent => {
                        ColloscopeStudentsInput::PresentParent
                    }
                    info_display::DisplayOutput::ZoomChanged(z) => {
                        ColloscopeStudentsInput::CanvasZoomChanged(ZoomSource::Info, z)
                    }
                });

        let period_display = students_display::Display::builder()
            .launch(students_display::DisplayMode::SinglePeriod)
            .forward(sender.input_sender(), |msg| match msg {
                students_display::DisplayOutput::UpdateOp(op) => {
                    ColloscopeStudentsInput::UpdateOp(op)
                }
                students_display::DisplayOutput::DirectEdit(req) => {
                    ColloscopeStudentsInput::DirectEdit(req)
                }
                students_display::DisplayOutput::OpenImportPanel => {
                    ColloscopeStudentsInput::OpenImportPanel
                }
                students_display::DisplayOutput::ZoomChanged(z) => {
                    ColloscopeStudentsInput::CanvasZoomChanged(ZoomSource::Period, z)
                }
            });

        let duplicate_enrollments_dialog = duplicate_enrollments_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                duplicate_enrollments_dialog::DialogOutput::Accepted(source_id, targets) => {
                    ColloscopeStudentsInput::UpdateOp(collomatique_ops::UpdateOp::Assignments(
                        collomatique_ops::AssignmentsUpdateOp::DuplicatePeriod(source_id, targets),
                    ))
                }
                duplicate_enrollments_dialog::DialogOutput::PresentParent => {
                    ColloscopeStudentsInput::PresentParent
                }
            });

        let period_tab_buttons = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                PeriodTabOutput::Selected(period_id) => {
                    ColloscopeStudentsInput::SelectTab(ActiveTab::Period(period_id))
                }
            });

        let zoom_controls = {
            let out_sender = sender.input_sender().clone();
            let reset_sender = sender.input_sender().clone();
            let in_sender = sender.input_sender().clone();
            ZoomControls::new(
                move || out_sender.emit(ColloscopeStudentsInput::ZoomOut),
                move || reset_sender.emit(ColloscopeStudentsInput::ZoomReset),
                move || in_sender.emit(ColloscopeStudentsInput::ZoomIn),
            )
        };

        let model = ColloscopeStudents {
            params: Parameters::default(),
            freeze_headers: true,
            zoom: DEFAULT_ZOOM,
            zoom_controls,
            active_tab: ActiveTab::Enrollments,
            students_display,
            info_display,
            period_display,
            duplicate_enrollments_dialog,
            period_tab_buttons,
        };

        let zoom_controls_box = model.zoom_controls.widget();
        let students_display_box = model.students_display.widget();
        let info_display_box = model.info_display.widget();
        let period_display_box = model.period_display.widget();
        let period_tab_buttons_box = model.period_tab_buttons.widget();
        let widgets = view_output!();

        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.add_menu_button.downgrade();
            widgets.add_student_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeStudentsInput::DirectEdit(
                    DirectEditRequest::AddStudent,
                ));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.add_menu_button.downgrade();
            widgets.add_subject_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeStudentsInput::DirectEdit(
                    DirectEditRequest::AddSubject,
                ));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.add_menu_button.downgrade();
            widgets.add_period_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeStudentsInput::DirectEdit(
                    DirectEditRequest::AddPeriod,
                ));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.import_students_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeStudentsInput::OpenImportPanel);
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.configure_subjects_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeStudentsInput::OpenSubjects);
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            let menu_weak = widgets.options_menu_button.downgrade();
            widgets.configure_periods_btn.connect_clicked(move |_| {
                if let Some(btn) = menu_weak.upgrade() {
                    btn.popdown();
                }
                input_sender.emit(ColloscopeStudentsInput::OpenGeneralPlanning);
            });
        }

        // Allow plain vertical wheel scrolling over the bottom tab strip to scroll horizontally.
        let tab_scroll_ctrl =
            gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        {
            let scroller_weak = widgets.tabs_scroller.downgrade();
            tab_scroll_ctrl.connect_scroll(move |_ctrl, _dx, dy| {
                let Some(scroller) = scroller_weak.upgrade() else {
                    return gtk::glib::Propagation::Proceed;
                };
                let hadj = scroller.hadjustment();
                let max_val = (hadj.upper() - hadj.page_size()).max(0.0);
                if max_val <= 0.5 {
                    return gtk::glib::Propagation::Proceed;
                }
                let next = (hadj.value() + dy * 48.0).clamp(0.0, max_val);
                hadj.set_value(next);
                gtk::glib::Propagation::Stop
            });
        }
        widgets.tabs_scroller.add_controller(tab_scroll_ctrl);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        match msg {
            ColloscopeStudentsInput::Update(params) => {
                self.params = params;
                if let ActiveTab::Period(pid) = self.active_tab
                    && self.params.periods.find_period_position(pid).is_none()
                {
                    self.dismiss_all_popovers();
                    self.active_tab = ActiveTab::Enrollments;
                }
                self.rebuild_period_tab_buttons();
                self.students_display
                    .sender()
                    .send(students_display::DisplayInput::Update(self.params.clone()))
                    .unwrap();
                self.info_display
                    .sender()
                    .send(info_display::DisplayInput::Update(self.params.clone()))
                    .unwrap();
                self.push_period_display_update();
            }
            ColloscopeStudentsInput::ToggleFreezeHeaders(frozen) => {
                if self.freeze_headers == frozen {
                    return;
                }
                self.freeze_headers = frozen;
                self.students_display
                    .sender()
                    .send(students_display::DisplayInput::SetFrozen(frozen))
                    .unwrap();
                self.info_display
                    .sender()
                    .send(info_display::DisplayInput::SetFrozen(frozen))
                    .unwrap();
                self.period_display
                    .sender()
                    .send(students_display::DisplayInput::SetFrozen(frozen))
                    .unwrap();
            }
            ColloscopeStudentsInput::ZoomIn => {
                self.apply_zoom(zoom_step_in(self.zoom), None);
            }
            ColloscopeStudentsInput::ZoomOut => {
                self.apply_zoom(zoom_step_out(self.zoom), None);
            }
            ColloscopeStudentsInput::ZoomReset => {
                self.apply_zoom(DEFAULT_ZOOM, None);
            }
            ColloscopeStudentsInput::CanvasZoomChanged(source, zoom) => {
                self.apply_zoom(zoom, Some(source));
            }
            ColloscopeStudentsInput::SelectTab(new_tab) => {
                if let ActiveTab::Period(pid) = new_tab
                    && self.params.periods.find_period_position(pid).is_none()
                {
                    return;
                }
                if self.active_tab == new_tab {
                    return;
                }
                self.dismiss_all_popovers();
                self.active_tab = new_tab;
                self.rebuild_period_tab_buttons();
                self.push_period_display_update();
            }
            ColloscopeStudentsInput::DuplicateActivePeriod => {
                self.dismiss_all_popovers();
                if let ActiveTab::Period(pid) = self.active_tab
                    && self.params.periods.period_count() >= 2
                    && let Some(data) =
                        duplicate_enrollments_dialog::DuplicateEnrollmentsDialogData::from_parameters(
                            &self.params,
                            pid,
                        )
                {
                    self.duplicate_enrollments_dialog
                        .sender()
                        .send(duplicate_enrollments_dialog::DialogInput::Open(data))
                        .unwrap();
                }
            }
            ColloscopeStudentsInput::UpdateOp(op) => {
                sender
                    .output(ColloscopeStudentsOutput::UpdateOp(op))
                    .unwrap();
            }
            ColloscopeStudentsInput::DirectEdit(req) => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeStudentsOutput::DirectEdit(req))
                    .unwrap();
            }
            ColloscopeStudentsInput::OpenImportPanel => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeStudentsOutput::OpenImportPanel)
                    .unwrap();
            }
            ColloscopeStudentsInput::OpenSubjects => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeStudentsOutput::OpenSubjects)
                    .unwrap();
            }
            ColloscopeStudentsInput::OpenGeneralPlanning => {
                self.dismiss_all_popovers();
                sender
                    .output(ColloscopeStudentsOutput::OpenGeneralPlanning)
                    .unwrap();
            }
            ColloscopeStudentsInput::PresentParent => {
                sender
                    .output(ColloscopeStudentsOutput::PresentParent)
                    .unwrap();
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PeriodTabData {
    period_id: PeriodId,
    label: String,
    tooltip: String,
    active: bool,
}

#[derive(Debug)]
struct PeriodTabButton {
    data: PeriodTabData,
}

#[derive(Debug, Clone)]
enum PeriodTabInput {
    UpdateData(PeriodTabData),
    Toggled(bool),
}

#[derive(Debug)]
enum PeriodTabOutput {
    Selected(PeriodId),
}

#[relm4::factory]
impl FactoryComponent for PeriodTabButton {
    type Init = PeriodTabData;
    type Input = PeriodTabInput;
    type Output = PeriodTabOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        tab_btn = gtk::ToggleButton {
            add_css_class: "flat",
            #[watch]
            set_tooltip_text: Some(&self.data.tooltip),
            #[track(tab_btn.is_active() != self.data.active)]
            #[block_signal(toggled_handler)]
            set_active: self.data.active,
            connect_toggled[sender] => move |btn| {
                sender.input(PeriodTabInput::Toggled(btn.is_active()));
            } @ toggled_handler,

            gtk::Label {
                set_use_markup: false,
                #[watch]
                set_label: &self.data.label,
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self { data }
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            PeriodTabInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            PeriodTabInput::Toggled(active) => {
                if active {
                    if !self.data.active {
                        self.data.active = true;
                        sender
                            .output(PeriodTabOutput::Selected(self.data.period_id))
                            .unwrap();
                    }
                } else if self.data.active {
                    // Clicking the already-active tab must not untoggle it;
                    // the #[track] binding restores it back to active.
                    self.data.active = true;
                }
            }
        }
    }
}
