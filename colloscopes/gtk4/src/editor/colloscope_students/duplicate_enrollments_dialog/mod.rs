//! Transactional modal dialog for duplicating student enrollments from one period onto
//! one or more target periods with a live 3D diff preview.

mod canvas;
mod model;

use std::collections::BTreeSet;

use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, CheckButtonExt, GridExt, GtkWindowExt, ObjectExt,
    OrientableExt, WidgetExt,
};
use relm4::FactorySender;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{ComponentParts, ComponentSender, SimpleComponent, adw, gtk};

use collomatique_state_colloscopes::PeriodId;

use crate::editor::canvas_zoom::{
    DEFAULT_ZOOM, ZoomControls, attach_zoom_shortcuts, clamp_zoom, zoom_step_in, zoom_step_out,
};

use canvas::DuplicateEnrollmentsCanvas;
pub(crate) use model::DuplicateEnrollmentsDialogData;

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    data: Option<DuplicateEnrollmentsDialogData>,
    selected_targets: BTreeSet<PeriodId>,
    target_checks: FactoryVecDeque<TargetPeriodCheck>,
    zoom: f64,
    zoom_controls: ZoomControls,
    canvas: DuplicateEnrollmentsCanvas,
}

impl Dialog {
    fn apply_zoom(&mut self, target: f64) {
        let z = clamp_zoom(target);
        if (self.zoom - z).abs() <= 1e-6 && (self.canvas.zoom() - z).abs() <= 1e-6 {
            return;
        }
        self.zoom = z;
        self.zoom_controls.set_zoom(z);
        self.canvas.set_zoom(z);
    }
    fn window_title(&self) -> &str {
        self.data
            .as_ref()
            .map(|d| d.title.as_str())
            .unwrap_or("Dupliquer la période")
    }

    fn subtitle(&self) -> &str {
        self.data
            .as_ref()
            .map(|d| d.subtitle.as_str())
            .unwrap_or("")
    }

    fn selection_summary(&self) -> String {
        self.data
            .as_ref()
            .map(|d| d.selection_summary(&self.selected_targets))
            .unwrap_or_default()
    }

    fn target_count(&self) -> usize {
        self.data
            .as_ref()
            .map(DuplicateEnrollmentsDialogData::target_count)
            .unwrap_or(0)
    }

    fn all_targets_selected(&self) -> bool {
        self.data
            .as_ref()
            .is_some_and(|d| d.all_targets_selected(&self.selected_targets))
    }

    fn has_preview_grid(&self) -> bool {
        self.data
            .as_ref()
            .is_some_and(|d| !d.rows.is_empty() && !d.subjects.is_empty())
    }

    fn empty_state_message(&self) -> &'static str {
        let Some(data) = self.data.as_ref() else {
            return "";
        };
        match (data.rows.is_empty(), data.subjects.is_empty()) {
            (true, true) => "Aucun élève ni aucune matière enregistrés",
            (true, false) => "Aucun élève enregistré",
            (false, true) => "Aucune matière enregistrée",
            (false, false) => "",
        }
    }

    fn sync_target_checks(&mut self) {
        let items: Vec<TargetPeriodCheckData> = self
            .data
            .as_ref()
            .map(|data| {
                data.target_periods
                    .iter()
                    .map(|target| TargetPeriodCheckData {
                        period_id: target.period_id,
                        label: target.title.clone(),
                        full_label: target.full_label.clone(),
                        active: self.selected_targets.contains(&target.period_id),
                    })
                    .collect()
            })
            .unwrap_or_default();

        crate::tools::factories::update_vec_deque(
            &mut self.target_checks,
            items.into_iter(),
            TargetPeriodCheckInput::UpdateData,
        );
    }
}

#[derive(Debug)]
pub enum DialogInput {
    Open(DuplicateEnrollmentsDialogData),
    SetTargetActive(PeriodId, bool),
    SelectAll,
    DeselectAll,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    SetZoom(f64),
    Cancel,
    Accept,
}

#[derive(Debug)]
pub enum DialogOutput {
    Accepted(PeriodId, BTreeSet<PeriodId>),
    /// The dialog just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

#[relm4::component(pub)]
impl SimpleComponent for Dialog {
    type Init = ();
    type Input = DialogInput;
    type Output = DialogOutput;

    view! {
        #[root]
        root_window = adw::Window {
            set_modal: true,
            set_resizable: true,
            set_hide_on_close: true,
            set_default_width: 920,
            set_default_height: 580,
            set_size_request: (-1, -1),
            #[watch]
            set_visible: !model.hidden,
            #[watch]
            set_title: Some(model.window_title()),
            connect_close_request[sender] => move |_| {
                sender.input(DialogInput::Cancel);
                gtk::glib::Propagation::Stop
            },
            add_controller = gtk::EventControllerKey {
                connect_key_pressed[sender] => move |_, key, _, _| {
                    if key == gtk::gdk::Key::Escape {
                        sender.input(DialogInput::Cancel);
                        gtk::glib::Propagation::Stop
                    } else {
                        gtk::glib::Propagation::Proceed
                    }
                }
            },

            adw::ToolbarView {
                #[name(header_bar)]
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        #[watch]
                        set_title: model.window_title(),
                    },
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => DialogInput::Cancel,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Valider",
                        add_css_class: "suggested-action",
                        #[watch]
                        set_sensitive: !model.selected_targets.is_empty(),
                        #[watch]
                        set_tooltip_text: if model.selected_targets.is_empty() {
                            Some("Sélectionnez au moins une période cible")
                        } else {
                            None
                        },
                        connect_clicked => DialogInput::Accept,
                    },
                },

                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_hexpand: true,
                    set_vexpand: true,
                    set_margin_top: 14,
                    set_margin_bottom: 16,
                    set_margin_start: 16,
                    set_margin_end: 16,
                    set_spacing: 12,

                    // Top bar: subtitle + live diff summary
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_hexpand: true,
                        set_spacing: 2,

                        gtk::Label {
                            set_use_markup: false,
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_wrap: true,
                            #[watch]
                            set_label: model.subtitle(),
                        },

                        gtk::Label {
                            add_css_class: "dimmed",
                            add_css_class: "caption",
                            set_use_markup: false,
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_wrap: true,
                            #[watch]
                            set_label: &model.selection_summary(),
                        },
                    },

                    // Target period selector bar
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_hexpand: true,
                        set_spacing: 10,
                        set_valign: gtk::Align::Center,

                        gtk::Label {
                            add_css_class: "heading",
                            set_use_markup: false,
                            set_valign: gtk::Align::Center,
                            set_label: "Périodes cibles :",
                        },

                        #[name(targets_scroller)]
                        gtk::ScrolledWindow {
                            set_hexpand: true,
                            set_propagate_natural_height: true,
                            set_policy: (gtk::PolicyType::Automatic, gtk::PolicyType::Never),
                            set_valign: gtk::Align::Center,

                            #[local_ref]
                            target_checks_box -> gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 8,
                                set_valign: gtk::Align::Center,
                            },
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 6,
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_visible: model.target_count() >= 2,

                            gtk::Button {
                                add_css_class: "flat",
                                set_label: "Tout sélectionner",
                                #[watch]
                                set_sensitive: !model.all_targets_selected(),
                                #[watch]
                                set_tooltip_text: Some(if model.all_targets_selected() {
                                    "Toutes les périodes cibles sont déjà sélectionnées"
                                } else {
                                    "Sélectionner toutes les périodes cibles"
                                }),
                                connect_clicked => DialogInput::SelectAll,
                            },

                            gtk::Button {
                                add_css_class: "flat",
                                set_label: "Tout désélectionner",
                                #[watch]
                                set_sensitive: !model.selected_targets.is_empty(),
                                #[watch]
                                set_tooltip_text: Some(if model.selected_targets.is_empty() {
                                    "Aucune période cible sélectionnée"
                                } else {
                                    "Désélectionner toutes les périodes cibles"
                                }),
                                connect_clicked => DialogInput::DeselectAll,
                            },
                        },
                    },

                    // Preview table card
                    gtk::Box {
                        add_css_class: "card",
                        set_overflow: gtk::Overflow::Hidden,
                        set_hexpand: true,
                        set_vexpand: true,

                        gtk::Grid {
                            set_hexpand: true,
                            set_vexpand: true,
                            #[watch]
                            set_visible: model.has_preview_grid(),

                            #[local_ref]
                            attach[0, 0, 1, 1] = canvas_widget -> DuplicateEnrollmentsCanvas {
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

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_hexpand: true,
                            set_vexpand: true,
                            set_halign: gtk::Align::Center,
                            set_valign: gtk::Align::Center,
                            set_margin_top: 24,
                            set_margin_bottom: 24,
                            set_margin_start: 24,
                            set_margin_end: 24,
                            #[watch]
                            set_visible: !model.has_preview_grid(),

                            gtk::Label {
                                add_css_class: "dimmed",
                                set_use_markup: false,
                                set_wrap: true,
                                #[watch]
                                set_label: model.empty_state_message(),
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
        let canvas = DuplicateEnrollmentsCanvas::new();
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_zoom_changed(move |z| {
                input_sender.emit(DialogInput::SetZoom(z));
            });
        }
        let zoom_controls = {
            let s_out = sender.input_sender().clone();
            let s_reset = sender.input_sender().clone();
            let s_in = sender.input_sender().clone();
            ZoomControls::new(
                move || s_out.emit(DialogInput::ZoomOut),
                move || s_reset.emit(DialogInput::ZoomReset),
                move || s_in.emit(DialogInput::ZoomIn),
            )
        };
        let target_checks = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                TargetPeriodCheckOutput::Toggled(period_id, active) => {
                    DialogInput::SetTargetActive(period_id, active)
                }
            });

        let model = Dialog {
            hidden: true,
            move_front: false,
            data: None,
            selected_targets: BTreeSet::new(),
            target_checks,
            zoom: DEFAULT_ZOOM,
            zoom_controls,
            canvas,
        };

        let canvas_widget = &model.canvas;
        let target_checks_box = model.target_checks.widget();
        let widgets = view_output!();

        widgets.header_bar.pack_start(model.zoom_controls.widget());
        {
            let s_in = sender.input_sender().clone();
            let s_out = sender.input_sender().clone();
            let s_reset = sender.input_sender().clone();
            attach_zoom_shortcuts(
                &widgets.root_window,
                move || s_in.emit(DialogInput::ZoomIn),
                move || s_out.emit(DialogInput::ZoomOut),
                move || s_reset.emit(DialogInput::ZoomReset),
            );
        }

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

        // Allow vertical wheel scrolling over the target period strip to scroll horizontally.
        let targets_scroll_ctrl =
            gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        {
            let scroller_weak = widgets.targets_scroller.downgrade();
            targets_scroll_ctrl.connect_scroll(move |_ctrl, _dx, dy| {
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
        widgets.targets_scroller.add_controller(targets_scroll_ctrl);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        match msg {
            DialogInput::Open(data) => {
                // Intentionally start with no targets selected.
                self.selected_targets.clear();
                self.zoom = DEFAULT_ZOOM;
                self.zoom_controls.set_zoom(DEFAULT_ZOOM);
                self.canvas.set_zoom(DEFAULT_ZOOM);
                self.canvas
                    .set_data(Some(data.clone()), &self.selected_targets);
                self.data = Some(data);
                self.zoom_controls.set_visible(self.has_preview_grid());
                self.sync_target_checks();
                self.hidden = false;
                self.move_front = true;
            }
            DialogInput::SetTargetActive(period_id, active) => {
                if let Some(data) = &self.data
                    && data.set_target_selected(&mut self.selected_targets, period_id, active)
                {
                    self.sync_target_checks();
                    self.canvas.set_selected_targets(&self.selected_targets);
                }
            }
            DialogInput::SelectAll => {
                if let Some(data) = &self.data
                    && data.select_all_targets(&mut self.selected_targets)
                {
                    self.sync_target_checks();
                    self.canvas.set_selected_targets(&self.selected_targets);
                }
            }
            DialogInput::DeselectAll => {
                if DuplicateEnrollmentsDialogData::deselect_all_targets(&mut self.selected_targets)
                {
                    self.sync_target_checks();
                    self.canvas.set_selected_targets(&self.selected_targets);
                }
            }
            DialogInput::ZoomIn => {
                if self.has_preview_grid() {
                    self.apply_zoom(zoom_step_in(self.zoom));
                }
            }
            DialogInput::ZoomOut => {
                if self.has_preview_grid() {
                    self.apply_zoom(zoom_step_out(self.zoom));
                }
            }
            DialogInput::ZoomReset => {
                if self.has_preview_grid() {
                    self.apply_zoom(DEFAULT_ZOOM);
                }
            }
            DialogInput::SetZoom(_z) => {
                let z = self.canvas.zoom();
                if (self.zoom - z).abs() > 1e-6 {
                    self.zoom = z;
                    self.zoom_controls.set_zoom(z);
                }
            }
            DialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
            DialogInput::Accept => {
                if !self.hidden && !self.selected_targets.is_empty() {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    if let Some(source_id) = self.data.as_ref().map(|d| d.source_period_id) {
                        let targets = self.selected_targets.clone();
                        sender
                            .output(DialogOutput::Accepted(source_id, targets))
                            .unwrap();
                    }
                }
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.targets_scroller.hadjustment().set_value(0.0);
            widgets.root_window.present();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TargetPeriodCheckData {
    period_id: PeriodId,
    label: String,
    full_label: String,
    active: bool,
}

#[derive(Debug)]
struct TargetPeriodCheck {
    data: TargetPeriodCheckData,
}

#[derive(Debug, Clone)]
enum TargetPeriodCheckInput {
    UpdateData(TargetPeriodCheckData),
    Toggled(bool),
}

#[derive(Debug)]
enum TargetPeriodCheckOutput {
    Toggled(PeriodId, bool),
}

#[relm4::factory]
impl FactoryComponent for TargetPeriodCheck {
    type Init = TargetPeriodCheckData;
    type Input = TargetPeriodCheckInput;
    type Output = TargetPeriodCheckOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        check_btn = gtk::CheckButton {
            #[watch]
            set_tooltip_text: Some(&self.data.full_label),
            #[track(check_btn.is_active() != self.data.active)]
            #[block_signal(toggled_handler)]
            set_active: self.data.active,
            connect_toggled[sender] => move |btn| {
                sender.input(TargetPeriodCheckInput::Toggled(btn.is_active()));
            } @ toggled_handler,

            #[wrap(Some)]
            set_child = &gtk::Label {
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
            TargetPeriodCheckInput::UpdateData(new_data) => {
                self.data = new_data;
            }
            TargetPeriodCheckInput::Toggled(active) => {
                if self.data.active != active {
                    self.data.active = active;
                    sender
                        .output(TargetPeriodCheckOutput::Toggled(
                            self.data.period_id,
                            active,
                        ))
                        .unwrap();
                }
            }
        }
    }
}
