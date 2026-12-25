//! Reusable modal dialog for duplicating a period's data (presences, group-list associations,
//! or incompatibility exceptions) onto one or more target periods with a live diff preview.

mod canvas;
mod model;

use std::collections::BTreeSet;

use gtk::prelude::{
    BoxExt, ButtonExt, CheckButtonExt, GridExt, GtkWindowExt, ObjectExt, OrientableExt, WidgetExt,
};
use relm4::{ComponentParts, ComponentSender, SimpleComponent, adw, gtk};

use collomatique_state_colloscopes::PeriodId;

use crate::editor::canvas_zoom::{
    DEFAULT_ZOOM, ZoomControls, attach_zoom_shortcuts, clamp_zoom, zoom_step_in, zoom_step_out,
};

use canvas::DuplicatePeriodCanvas;
pub(crate) use model::{
    DuplicateCell, DuplicatePeriodColumn, DuplicatePeriodDialogData, DuplicatePeriodRow,
};

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    data: Option<DuplicatePeriodDialogData>,
    selected_targets: BTreeSet<PeriodId>,
    filter_relevant: bool,
    zoom: f64,
    zoom_controls: ZoomControls,
    canvas: DuplicatePeriodCanvas,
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
            .map(DuplicatePeriodDialogData::target_count)
            .unwrap_or(0)
    }

    fn all_targets_selected(&self) -> bool {
        self.data
            .as_ref()
            .is_some_and(|d| d.all_targets_selected(&self.selected_targets))
    }

    fn filter_relevant_label(&self) -> Option<&str> {
        self.data
            .as_ref()
            .and_then(|d| d.filter_relevant_label.as_deref())
    }

    fn has_filter_relevant(&self) -> bool {
        self.filter_relevant_label().is_some()
    }

    fn filter_relevant_sensitive(&self) -> bool {
        let Some(data) = self.data.as_ref() else {
            return false;
        };
        let total = data.rows.len();
        let relevant = data.relevant_row_count();
        relevant > 0 && relevant < total
    }

    fn filter_relevant_tooltip(&self) -> Option<&'static str> {
        let data = self.data.as_ref()?;
        let total = data.rows.len();
        let relevant = data.relevant_row_count();
        if relevant == 0 {
            Some("Aucune exception définie")
        } else if relevant == total {
            Some("Tous les élèves sont déjà concernés")
        } else if self.filter_relevant {
            Some("Afficher tous les élèves")
        } else {
            Some("Masquer les élèves sans aucune exception")
        }
    }
}

#[derive(Debug)]
pub enum DialogInput {
    Open(DuplicatePeriodDialogData),
    ToggleTarget(PeriodId),
    SetFilterRelevant(bool),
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
            set_default_width: 880,
            set_default_height: 540,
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

                    // Top bar above table: subtitle + live summary on left, bulk selection actions on right
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_hexpand: true,
                        set_spacing: 12,
                        set_valign: gtk::Align::Center,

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
                                #[watch]
                                set_label: &model.selection_summary(),
                            },
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 10,
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_visible: model.has_filter_relevant() || model.target_count() >= 2,

                            gtk::CheckButton {
                                set_use_underline: false,
                                set_valign: gtk::Align::Center,
                                #[watch]
                                set_visible: model.has_filter_relevant(),
                                #[watch]
                                set_label: model.filter_relevant_label(),
                                #[watch]
                                set_active: model.filter_relevant,
                                #[watch]
                                set_sensitive: model.filter_relevant_sensitive(),
                                #[watch]
                                set_tooltip_text: model.filter_relevant_tooltip(),
                                connect_toggled[sender] => move |btn| {
                                    sender.input(DialogInput::SetFilterRelevant(btn.is_active()));
                                },
                            },

                            gtk::Separator {
                                set_orientation: gtk::Orientation::Vertical,
                                set_margin_top: 4,
                                set_margin_bottom: 4,
                                #[watch]
                                set_visible: model.has_filter_relevant() && model.target_count() >= 2,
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

                            #[local_ref]
                            attach[0, 0, 1, 1] = canvas_widget -> DuplicatePeriodCanvas {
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
                },
            },
        }
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let canvas = DuplicatePeriodCanvas::new();
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_toggle_period(move |period_id| {
                input_sender.emit(DialogInput::ToggleTarget(period_id));
            });
        }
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

        let model = Dialog {
            hidden: true,
            move_front: false,
            data: None,
            selected_targets: BTreeSet::new(),
            filter_relevant: false,
            zoom: DEFAULT_ZOOM,
            zoom_controls,
            canvas,
        };

        let canvas_widget = &model.canvas;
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

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        match msg {
            DialogInput::Open(data) => {
                // Intentionally start with no targets selected.
                self.selected_targets.clear();
                self.filter_relevant = false;
                self.zoom = DEFAULT_ZOOM;
                self.zoom_controls.set_zoom(DEFAULT_ZOOM);
                self.canvas.set_zoom(DEFAULT_ZOOM);
                self.canvas
                    .set_data(Some(data.clone()), &self.selected_targets);
                self.data = Some(data);
                self.hidden = false;
                self.move_front = true;
            }
            DialogInput::ToggleTarget(period_id) => {
                if let Some(data) = &self.data
                    && data.toggle_target(&mut self.selected_targets, period_id)
                {
                    self.canvas.set_selected_targets(&self.selected_targets);
                }
            }
            DialogInput::SetFilterRelevant(active) => {
                if self.filter_relevant == active {
                    return;
                }
                self.filter_relevant = active;
                self.canvas.set_filter_relevant(active);
            }
            DialogInput::SelectAll => {
                if let Some(data) = &self.data
                    && data.select_all_targets(&mut self.selected_targets)
                {
                    self.canvas.set_selected_targets(&self.selected_targets);
                }
            }
            DialogInput::DeselectAll => {
                if DuplicatePeriodDialogData::deselect_all_targets(&mut self.selected_targets) {
                    self.canvas.set_selected_targets(&self.selected_targets);
                }
            }
            DialogInput::ZoomIn => {
                self.apply_zoom(zoom_step_in(self.zoom));
            }
            DialogInput::ZoomOut => {
                self.apply_zoom(zoom_step_out(self.zoom));
            }
            DialogInput::ZoomReset => {
                self.apply_zoom(DEFAULT_ZOOM);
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
            widgets.root_window.present();
        }
    }
}
