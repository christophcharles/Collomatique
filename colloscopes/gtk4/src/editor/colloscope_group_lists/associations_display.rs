use std::cell::Cell;

use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, Cast, CastNone, EventControllerExt, GestureSingleExt,
    GridExt, GtkWindowExt, ObjectExt, OrientableExt, WidgetExt,
};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::GroupListsUpdateOp;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::display_config::DisplayConfig;
use collomatique_state_colloscopes::{GroupListId, PeriodId, SubjectId};

use super::association_cell_popover::{
    self, PopoverInput, PopoverOpenData, PopoverOutput, PopoverSyncData,
};
use super::association_period_popover::{
    self, PeriodPopoverInput, PeriodPopoverOpenData, PeriodPopoverOutput, PeriodPopoverSyncData,
};
use super::association_subject_popover::{
    self, SubjectPopoverInput, SubjectPopoverOpenData, SubjectPopoverOutput, SubjectPopoverSyncData,
};
use super::associations_canvas::{AssociationsCanvas, AssociationsPopoverTarget};
use super::associations_model::{AssociationCellState, AssociationsModel};

const SCROLLBAR_SHOW_HYSTERESIS_PX: f64 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverKind {
    Cell,
    Subject,
    Period,
}

impl AssociationsPopoverTarget {
    fn kind(self) -> PopoverKind {
        match self {
            Self::Cell(_, _) => PopoverKind::Cell,
            Self::RowHeader(_) => PopoverKind::Subject,
            Self::ColHeader(_) => PopoverKind::Period,
        }
    }
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum DisplayInput {
    Update(Parameters, DisplayConfig),
    SetFrozen(bool),
    CellClicked(SubjectId, PeriodId, gtk::gdk::Rectangle),
    RowHeaderClicked(SubjectId, gtk::gdk::Rectangle),
    ColHeaderClicked(PeriodId, gtk::gdk::Rectangle),
    CanvasScrolled,
    WindowPressedOutsidePopover,
    DismissPopover,
    PopoverSelectCell(SubjectId, PeriodId, Option<GroupListId>),
    SubjectPopoverApplyAll(SubjectId, Option<GroupListId>),
    PeriodPopoverCopyPrevious(PeriodId),
    PeriodPopoverClear(PeriodId),
    AddGroupListClicked,
    PopoverClosed(PopoverKind),
}

#[derive(Debug)]
pub enum DisplayOutput {
    UpdateGroupListsOp(GroupListsUpdateOp),
    AddGroupList,
}

#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EmptyReason {
    NoPeriods,
    NoSubjects,
    NoGroupLists,
}

pub struct Display {
    params: Parameters,
    display_config: DisplayConfig,
    empty_reason: Option<EmptyReason>,
    associations_model: AssociationsModel,
    canvas: AssociationsCanvas,
    cell_popover: Controller<association_cell_popover::Popover>,
    subject_popover: Controller<association_subject_popover::Popover>,
    period_popover: Controller<association_period_popover::Popover>,
    open_popover: Option<AssociationsPopoverTarget>,
    dismissed_target_on_press: Option<AssociationsPopoverTarget>,
}

#[relm4::component(pub)]
impl Component for Display {
    type Input = DisplayInput;
    type Output = DisplayOutput;
    type Init = ();
    type CommandOutput = ();

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Vertical,
            set_hexpand: true,
            set_vexpand: true,

            gtk::Box {
                add_css_class: "card",
                set_overflow: gtk::Overflow::Hidden,
                set_hexpand: true,
                set_vexpand: true,
                #[watch]
                set_visible: model.empty_reason.is_none(),

                gtk::Grid {
                    set_hexpand: true,
                    set_vexpand: true,

                    #[local_ref]
                    attach[0, 0, 1, 1] = canvas_widget -> AssociationsCanvas {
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

            adw::Clamp {
                set_maximum_size: 480,
                set_tightening_threshold: 360,
                set_hexpand: true,
                set_vexpand: true,
                set_valign: gtk::Align::Center,
                #[watch]
                set_visible: model.empty_reason.is_some(),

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
                        set_spacing: 6,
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
                            set_label: model.empty_title(),
                        },

                        gtk::Label {
                            add_css_class: "dimmed",
                            set_use_markup: false,
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            #[watch]
                            set_label: model.empty_description(),
                        },

                        gtk::Button {
                            add_css_class: "suggested-action",
                            set_halign: gtk::Align::Center,
                            set_margin_top: 10,
                            #[watch]
                            set_visible: model.empty_reason == Some(EmptyReason::NoGroupLists),
                            connect_clicked => DisplayInput::AddGroupListClicked,
                            adw::ButtonContent {
                                set_icon_name: "list-add-symbolic",
                                set_label: "Ajouter une liste de groupes",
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
        let canvas = AssociationsCanvas::new();
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_cell_clicked(move |subject_id, period_id, rect| {
                input_sender.emit(DisplayInput::CellClicked(subject_id, period_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_row_header_clicked(move |subject_id, rect| {
                input_sender.emit(DisplayInput::RowHeaderClicked(subject_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_col_header_clicked(move |period_id, rect| {
                input_sender.emit(DisplayInput::ColHeaderClicked(period_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_scrolled(move || {
                input_sender.emit(DisplayInput::CanvasScrolled);
            });
        }

        let cell_popover = association_cell_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                PopoverOutput::Select(subject_id, period_id, chosen) => {
                    DisplayInput::PopoverSelectCell(subject_id, period_id, chosen)
                }
                PopoverOutput::Closed => DisplayInput::PopoverClosed(PopoverKind::Cell),
            });

        let subject_popover = association_subject_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                SubjectPopoverOutput::ApplyAllPeriods(subject_id, chosen) => {
                    DisplayInput::SubjectPopoverApplyAll(subject_id, chosen)
                }
                SubjectPopoverOutput::Closed => DisplayInput::PopoverClosed(PopoverKind::Subject),
            });

        let period_popover = association_period_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                PeriodPopoverOutput::CopyPrevious(period_id) => {
                    DisplayInput::PeriodPopoverCopyPrevious(period_id)
                }
                PeriodPopoverOutput::Clear(period_id) => {
                    DisplayInput::PeriodPopoverClear(period_id)
                }
                PeriodPopoverOutput::Closed => DisplayInput::PopoverClosed(PopoverKind::Period),
            });

        let model = Display {
            params: Parameters::default(),
            display_config: DisplayConfig::default(),
            empty_reason: Some(EmptyReason::NoPeriods),
            associations_model: AssociationsModel::default(),
            canvas,
            cell_popover,
            subject_popover,
            period_popover,
            open_popover: None,
            dismissed_target_on_press: None,
        };

        let canvas_widget = &model.canvas;
        let widgets = view_output!();

        let hadj = model.canvas.hadjustment();
        let vadj = model.canvas.vadjustment();
        widgets.hscrollbar.set_adjustment(Some(&hadj));
        widgets.vscrollbar.set_adjustment(Some(&vadj));

        bind_scrollbar_auto_visibility(&hadj, &widgets.hscrollbar);
        bind_scrollbar_auto_visibility(&vadj, &widgets.vscrollbar);

        let cell_popover_widget = model.cell_popover.widget().clone();
        let subject_popover_widget = model.subject_popover.widget().clone();
        let period_popover_widget = model.period_popover.widget().clone();
        cell_popover_widget.set_parent(&model.canvas);
        subject_popover_widget.set_parent(&model.canvas);
        period_popover_widget.set_parent(&model.canvas);

        let popover_weaks = vec![
            cell_popover_widget.upcast_ref::<gtk::Widget>().downgrade(),
            subject_popover_widget
                .upcast_ref::<gtk::Widget>()
                .downgrade(),
            period_popover_widget
                .upcast_ref::<gtk::Widget>()
                .downgrade(),
        ];

        model.canvas.connect_destroy(move |_| {
            cell_popover_widget.unparent();
            subject_popover_widget.unparent();
            period_popover_widget.unparent();
        });

        {
            let input_sender = sender.input_sender().clone();
            model.canvas.connect_unmap(move |_| {
                input_sender.emit(DisplayInput::DismissPopover);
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
                            input_sender.emit(DisplayInput::DismissPopover);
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
                        input_sender.emit(DisplayInput::WindowPressedOutsidePopover);
                    });
                }
                window.add_controller(window_click);
            });
        }

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            DisplayInput::Update(params, display_config) => {
                self.params = params;
                self.display_config = display_config;

                self.associations_model =
                    AssociationsModel::from_document(&self.params, &self.display_config);
                self.empty_reason = if self.associations_model.periods.is_empty() {
                    Some(EmptyReason::NoPeriods)
                } else if self.associations_model.rows.is_empty() {
                    Some(EmptyReason::NoSubjects)
                } else if self.associations_model.group_lists.is_empty() {
                    Some(EmptyReason::NoGroupLists)
                } else {
                    None
                };

                self.canvas.set_model(self.associations_model.clone());
                self.sync_open_popover();
                self.canvas.set_open_target(self.open_popover);
            }
            DisplayInput::SetFrozen(frozen) => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                self.canvas.set_frozen(frozen);
            }
            DisplayInput::CellClicked(subject_id, period_id, pointing_to) => {
                let target = AssociationsPopoverTarget::Cell(subject_id, period_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_cell(subject_id, period_id, pointing_to);
            }
            DisplayInput::RowHeaderClicked(subject_id, pointing_to) => {
                let target = AssociationsPopoverTarget::RowHeader(subject_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_row_header(subject_id, pointing_to);
            }
            DisplayInput::ColHeaderClicked(period_id, pointing_to) => {
                let target = AssociationsPopoverTarget::ColHeader(period_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_popover_for_col_header(period_id, pointing_to);
            }
            DisplayInput::CanvasScrolled => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
            }
            DisplayInput::WindowPressedOutsidePopover => {
                self.dismissed_target_on_press = self.close_open_popover();
            }
            DisplayInput::DismissPopover => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
            }
            DisplayInput::PopoverSelectCell(subject_id, period_id, chosen) => {
                let current = self
                    .params
                    .group_lists
                    .subjects_associations
                    .get(&(period_id, subject_id))
                    .copied();
                if current == chosen {
                    return;
                }
                sender
                    .output(DisplayOutput::UpdateGroupListsOp(
                        GroupListsUpdateOp::AssignGroupListToSubject(period_id, subject_id, chosen),
                    ))
                    .unwrap();
            }
            DisplayInput::SubjectPopoverApplyAll(subject_id, chosen) => {
                if self
                    .associations_model
                    .find_row(subject_id)
                    .and_then(|r| self.associations_model.rows.get(r))
                    .is_some_and(|row| row.all_active_periods_match(chosen))
                {
                    return;
                }
                sender
                    .output(DisplayOutput::UpdateGroupListsOp(
                        GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(subject_id, chosen),
                    ))
                    .unwrap();
            }
            DisplayInput::PeriodPopoverCopyPrevious(period_id) => {
                sender
                    .output(DisplayOutput::UpdateGroupListsOp(
                        GroupListsUpdateOp::DuplicatePreviousPeriod(period_id),
                    ))
                    .unwrap();
            }
            DisplayInput::PeriodPopoverClear(period_id) => {
                sender
                    .output(DisplayOutput::UpdateGroupListsOp(
                        GroupListsUpdateOp::ClearPeriodAssociations(period_id),
                    ))
                    .unwrap();
            }
            DisplayInput::AddGroupListClicked => {
                sender.output(DisplayOutput::AddGroupList).unwrap();
            }
            DisplayInput::PopoverClosed(kind) => {
                if self.open_popover.is_some_and(|t| t.kind() == kind) {
                    self.open_popover = None;
                    self.dismissed_target_on_press = None;
                    self.canvas.set_open_target(None);
                }
            }
        }
    }
}

fn bind_scrollbar_auto_visibility(adj: &gtk::Adjustment, scrollbar: &gtk::Scrollbar) {
    let update = {
        let sb = scrollbar.clone();
        move |a: &gtk::Adjustment| {
            let overflow = a.upper() - a.page_size();
            if sb.is_visible() {
                if overflow <= 0.5 {
                    sb.set_visible(false);
                }
            } else if overflow > SCROLLBAR_SHOW_HYSTERESIS_PX {
                sb.set_visible(true);
            }
        }
    };
    update(adj);
    adj.connect_changed(update);
}

impl Display {
    fn empty_title(&self) -> &'static str {
        match self.empty_reason {
            Some(EmptyReason::NoPeriods) => "Aucune période définie",
            Some(EmptyReason::NoSubjects) => "Aucune matière avec colles",
            Some(EmptyReason::NoGroupLists) => "Aucune liste de groupes",
            None => "",
        }
    }

    fn empty_description(&self) -> &'static str {
        match self.empty_reason {
            Some(EmptyReason::NoPeriods) => {
                "Définissez d'abord des périodes dans le colloscope pour associer vos listes de groupes."
            }
            Some(EmptyReason::NoSubjects) => {
                "Ajoutez d'abord une matière avec colles pour associer vos listes de groupes."
            }
            Some(EmptyReason::NoGroupLists) => {
                "Ajoutez une liste de groupes ou utilisez la génération automatique."
            }
            None => "",
        }
    }

    fn build_cell_popover_sync_data(
        &self,
        subject_id: SubjectId,
        period_id: PeriodId,
    ) -> Option<PopoverSyncData> {
        let (row_idx, col_idx) = self.associations_model.find_cell(subject_id, period_id)?;
        let row = self.associations_model.rows.get(row_idx)?;
        let period = self.associations_model.periods.get(col_idx)?;
        let cell = row.cells.get(col_idx)?;
        if matches!(cell, AssociationCellState::Inactive) {
            return None;
        }

        let subtitle = if period.subtitle.is_empty() {
            period.title.clone()
        } else {
            format!("{} · {}", period.title, period.subtitle)
        };

        Some(PopoverSyncData {
            title: row.name.clone(),
            subtitle,
            students_per_group: row.students_per_group_label.clone(),
            group_lists: self.associations_model.group_lists.clone(),
            selected: cell.assigned_group_list(),
        })
    }

    fn build_row_header_popover_sync_data(
        &self,
        subject_id: SubjectId,
    ) -> Option<SubjectPopoverSyncData> {
        let row_idx = self.associations_model.find_row(subject_id)?;
        let row = self.associations_model.rows.get(row_idx)?;
        if row.active_period_count == 0 {
            return None;
        }

        Some(SubjectPopoverSyncData {
            title: row.name.clone(),
            students_per_group: row.students_per_group_label.clone(),
            summary: row.summary(),
            active_period_count: row.active_period_count,
            associated_period_count: row.associated_period_count,
            group_lists: self.associations_model.group_lists.clone(),
        })
    }

    fn build_period_popover_sync_data(&self, period_id: PeriodId) -> Option<PeriodPopoverSyncData> {
        let col_idx = self.associations_model.find_col(period_id)?;
        let period = self.associations_model.periods.get(col_idx)?;
        Some(PeriodPopoverSyncData {
            title: period.title.clone(),
            subtitle: period.subtitle.clone(),
            summary: period.summary(),
            has_previous_period: period.has_previous_period,
            copy_previous_tooltip: period.copy_previous_tooltip.clone(),
            associated_subject_count: period.associated_subject_count,
        })
    }

    fn open_popover_for_cell(
        &mut self,
        subject_id: SubjectId,
        period_id: PeriodId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync) = self.build_cell_popover_sync_data(subject_id, period_id) else {
            self.close_open_popover();
            return;
        };

        if self
            .open_popover
            .is_some_and(|t| t.kind() != PopoverKind::Cell)
        {
            self.close_open_popover();
        }
        self.open_popover = Some(AssociationsPopoverTarget::Cell(subject_id, period_id));
        self.canvas.set_open_target(self.open_popover);
        self.cell_popover
            .sender()
            .send(PopoverInput::Open(PopoverOpenData {
                subject_id,
                period_id,
                title: sync.title,
                subtitle: sync.subtitle,
                students_per_group: sync.students_per_group,
                group_lists: sync.group_lists,
                selected: sync.selected,
                pointing_to,
            }))
            .unwrap();
    }

    fn open_popover_for_row_header(
        &mut self,
        subject_id: SubjectId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync) = self.build_row_header_popover_sync_data(subject_id) else {
            self.close_open_popover();
            return;
        };

        if self
            .open_popover
            .is_some_and(|t| t.kind() != PopoverKind::Subject)
        {
            self.close_open_popover();
        }
        self.open_popover = Some(AssociationsPopoverTarget::RowHeader(subject_id));
        self.canvas.set_open_target(self.open_popover);
        self.subject_popover
            .sender()
            .send(SubjectPopoverInput::Open(SubjectPopoverOpenData {
                subject_id,
                title: sync.title,
                students_per_group: sync.students_per_group,
                summary: sync.summary,
                active_period_count: sync.active_period_count,
                associated_period_count: sync.associated_period_count,
                group_lists: sync.group_lists,
                pointing_to,
            }))
            .unwrap();
    }

    fn open_popover_for_col_header(
        &mut self,
        period_id: PeriodId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync) = self.build_period_popover_sync_data(period_id) else {
            self.close_open_popover();
            return;
        };

        if self
            .open_popover
            .is_some_and(|t| t.kind() != PopoverKind::Period)
        {
            self.close_open_popover();
        }
        self.open_popover = Some(AssociationsPopoverTarget::ColHeader(period_id));
        self.canvas.set_open_target(self.open_popover);
        self.period_popover
            .sender()
            .send(PeriodPopoverInput::Open(PeriodPopoverOpenData {
                period_id,
                title: sync.title,
                subtitle: sync.subtitle,
                summary: sync.summary,
                has_previous_period: sync.has_previous_period,
                copy_previous_tooltip: sync.copy_previous_tooltip,
                associated_subject_count: sync.associated_subject_count,
                pointing_to,
            }))
            .unwrap();
    }

    fn sync_open_popover(&mut self) {
        let Some(target) = self.open_popover else {
            return;
        };
        if self.empty_reason.is_some() {
            self.close_open_popover();
            return;
        }
        match target {
            AssociationsPopoverTarget::Cell(subject_id, period_id) => {
                if let Some(sync) = self.build_cell_popover_sync_data(subject_id, period_id) {
                    self.cell_popover
                        .sender()
                        .send(PopoverInput::Sync(sync))
                        .unwrap();
                } else {
                    self.close_open_popover();
                }
            }
            AssociationsPopoverTarget::RowHeader(subject_id) => {
                if let Some(sync) = self.build_row_header_popover_sync_data(subject_id) {
                    self.subject_popover
                        .sender()
                        .send(SubjectPopoverInput::Sync(sync))
                        .unwrap();
                } else {
                    self.close_open_popover();
                }
            }
            AssociationsPopoverTarget::ColHeader(period_id) => {
                if let Some(sync) = self.build_period_popover_sync_data(period_id) {
                    self.period_popover
                        .sender()
                        .send(PeriodPopoverInput::Sync(sync))
                        .unwrap();
                } else {
                    self.close_open_popover();
                }
            }
        }
    }

    fn close_open_popover(&mut self) -> Option<AssociationsPopoverTarget> {
        let prev = self.open_popover.take()?;
        self.canvas.set_open_target(None);
        match prev.kind() {
            PopoverKind::Cell => {
                self.cell_popover
                    .sender()
                    .send(PopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::Subject => {
                self.subject_popover
                    .sender()
                    .send(SubjectPopoverInput::Close)
                    .unwrap();
            }
            PopoverKind::Period => {
                self.period_popover
                    .sender()
                    .send(PeriodPopoverInput::Close)
                    .unwrap();
            }
        }
        Some(prev)
    }
}
