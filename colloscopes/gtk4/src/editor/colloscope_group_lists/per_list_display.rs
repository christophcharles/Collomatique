use std::cell::Cell;

use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, Cast, CastNone, EventControllerExt, GestureSingleExt,
    GtkWindowExt, ObjectExt, OrientableExt, WidgetExt,
};
use non_empty_string::NonEmptyString;
use relm4::prelude::FactoryVecDeque;
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::GroupListsUpdateOp;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::display_config::DisplayConfig;
use collomatique_state_colloscopes::group_lists::GroupList;
use collomatique_state_colloscopes::{GroupListId, StudentId};

use super::group_list_header_popover::{AssociatedSubjectRow, AssociatedSubjectRowInput};

use super::group_members_popover::{
    self, GroupPopoverInput, GroupPopoverOpenData, GroupPopoverOutput, GroupPopoverSyncData,
    PopoverStudentInfo,
};
use super::overview_model::{
    GroupListEdit, GroupListSummary, build_group_list_edit, build_group_list_summary,
    format_group_full_label, group_list_placements,
};
use super::per_list_canvas::{OpenPopoverTarget, PerGroupListCanvas};
use super::per_list_model::{DropTarget, PerListModel};
use super::student_group_popover::{
    self, PopoverGroupOption, PopoverInput, PopoverOpenData, PopoverOutput, PopoverSyncData,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverKind {
    Student,
    Group,
}

impl OpenPopoverTarget {
    fn kind(self) -> PopoverKind {
        match self {
            Self::Student(_) => PopoverKind::Student,
            Self::Group(_) => PopoverKind::Group,
        }
    }
}

#[derive(Debug)]
pub enum DisplayInput {
    Update(Parameters, Colloscope, DisplayConfig, Option<GroupListId>),
    SetFrozen(bool),
    SetZoom(f64),
    StudentClicked(StudentId, gtk::gdk::Rectangle),
    GroupClicked(u32, gtk::gdk::Rectangle),
    StudentDropped(StudentId, DropTarget),
    OpenAssociationsClicked,
    EditClicked,
    DuplicateClicked,
    ClearClicked,
    DeleteClicked,
    CanvasScrolled,
    CanvasZoomChanged(f64),
    WindowPressedOutsidePopover,
    DismissPopover,
    PopoverSelectGroup(StudentId, GroupListId, Option<u32>),
    PopoverToggleMember(u32, StudentId, bool),
    PopoverRenameGroup(u32, Option<NonEmptyString>),
    PopoverClosed(PopoverKind),
}

#[derive(Debug)]
pub enum DisplayOutput {
    UpdateGroupList(GroupListEdit),
    ClearGroupList(GroupListId),
    EditGroupList(GroupListId),
    DuplicateGroupList(GroupListId),
    DeleteGroupList(GroupListId),
    UpdateGroupListsOp(GroupListsUpdateOp),
    OpenAssociations,
    ZoomChanged(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EmptyReason {
    NoListSelected,
    NoGroupsDefined,
}

pub struct Display {
    params: Parameters,
    colloscope: Colloscope,
    display_config: DisplayConfig,
    group_list_id: Option<GroupListId>,
    empty_reason: Option<EmptyReason>,
    model_data: PerListModel,
    summary: Option<GroupListSummary>,
    associated_subject_rows: FactoryVecDeque<AssociatedSubjectRow>,
    reset_associations_scroll: bool,
    queue_overlay_allocate: bool,
    canvas: PerGroupListCanvas,
    student_popover: Controller<student_group_popover::Popover>,
    group_popover: Controller<group_members_popover::Popover>,
    open_popover: Option<OpenPopoverTarget>,
    dismissed_target_on_press: Option<OpenPopoverTarget>,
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

            #[name(canvas_overlay)]
            gtk::Overlay {
                set_hexpand: true,
                set_vexpand: true,
                #[watch]
                set_visible: model.empty_reason.is_none(),

                #[local_ref]
                canvas_widget -> PerGroupListCanvas {
                    set_hexpand: true,
                    set_vexpand: true,
                },

                #[name(footer_container)]
                add_overlay = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 12,

                    // Top block: associated subjects card (when at least one subject is associated)
                    gtk::Box {
                        add_css_class: "card",
                        set_orientation: gtk::Orientation::Vertical,
                        #[watch]
                        set_visible: !model.associated_subject_rows.is_empty(),

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 6,
                            set_margin_top: 10,
                            set_margin_bottom: 10,
                            set_margin_start: 8,
                            set_margin_end: 8,

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 6,

                                gtk::Label {
                                    add_css_class: "caption-heading",
                                    set_use_markup: false,
                                    set_hexpand: true,
                                    set_halign: gtk::Align::Start,
                                    set_valign: gtk::Align::Center,
                                    set_xalign: 0.0,
                                    set_ellipsize: pango::EllipsizeMode::End,
                                    set_label: "Matières associées",
                                },

                                gtk::Button {
                                    set_icon_name: "document-edit-symbolic",
                                    add_css_class: "flat",
                                    add_css_class: "circular",
                                    set_valign: gtk::Align::Center,
                                    set_tooltip_text: Some(
                                        "Modifier les associations de matières",
                                    ),
                                    connect_clicked => DisplayInput::OpenAssociationsClicked,
                                },
                            },

                            #[name(associations_scrolled)]
                            gtk::ScrolledWindow {
                                set_hexpand: true,
                                set_propagate_natural_height: true,
                                set_max_content_height: 120,
                                set_hscrollbar_policy: gtk::PolicyType::Never,
                                #[watch]
                                set_vscrollbar_policy: if model.associated_subject_rows.len() > 4 {
                                    gtk::PolicyType::Automatic
                                } else {
                                    gtk::PolicyType::Never
                                },

                                #[local_ref]
                                associated_subjects_widget -> gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_spacing: 2,
                                },
                            },
                        },
                    },

                    // Top block alternative: full-width button when no subject is associated yet
                    gtk::Button {
                        add_css_class: "suggested-action",
                        set_hexpand: true,
                        set_tooltip_text: Some(
                            "Ouvrir l'onglet Associations pour associer des matières",
                        ),
                        #[watch]
                        set_visible: model.associated_subject_rows.is_empty(),
                        connect_clicked => DisplayInput::OpenAssociationsClicked,

                        adw::ButtonContent {
                            set_icon_name: "view-grid-symbolic",
                            set_label: "Associer des matières",
                        },
                    },

                    // Bottom block: parameters & actions card
                    gtk::Box {
                        add_css_class: "card",
                        set_orientation: gtk::Orientation::Vertical,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 8,
                            set_margin_top: 10,
                            set_margin_bottom: 10,
                            set_margin_start: 8,
                            set_margin_end: 8,

                            gtk::Label {
                                add_css_class: "caption",
                                add_css_class: "dimmed",
                                set_use_markup: false,
                                set_halign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_wrap: true,
                                set_wrap_mode: pango::WrapMode::WordChar,
                                #[watch]
                                set_label: model
                                    .summary
                                    .as_ref()
                                    .map(|s| s.compact_info.as_str())
                                    .unwrap_or(""),
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 6,
                                set_hexpand: true,

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 6,
                                    set_hexpand: true,
                                    set_halign: gtk::Align::Start,

                                    gtk::Button {
                                        set_icon_name: "document-edit-symbolic",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        set_tooltip_text: Some(
                                            "Modifier les paramètres de cette liste",
                                        ),
                                        connect_clicked => DisplayInput::EditClicked,
                                    },

                                    gtk::Button {
                                        set_icon_name: "edit-copy-symbolic",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        set_tooltip_text: Some(
                                            "Dupliquer cette liste de groupes",
                                        ),
                                        connect_clicked => DisplayInput::DuplicateClicked,
                                    },
                                },

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 6,
                                    set_halign: gtk::Align::End,

                                    gtk::Button {
                                        set_icon_name: "edit-delete-symbolic",
                                        add_css_class: "circular",
                                        set_valign: gtk::Align::Center,
                                        #[watch]
                                        set_sensitive: model.has_assignments(),
                                        #[watch]
                                        set_tooltip_text: Some(if model.has_assignments() {
                                            "Effacer toutes les affectations de cette liste"
                                        } else {
                                            "Aucune affectation à effacer"
                                        }),
                                        connect_clicked => DisplayInput::ClearClicked,
                                    },

                                    gtk::Button {
                                        set_icon_name: "user-trash-symbolic",
                                        add_css_class: "circular",
                                        add_css_class: "destructive-action",
                                        set_valign: gtk::Align::Center,
                                        set_tooltip_text: Some(
                                            "Supprimer cette liste de groupes",
                                        ),
                                        connect_clicked => DisplayInput::DeleteClicked,
                                    },
                                },
                            },
                        },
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

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,
                            set_halign: gtk::Align::Center,
                            set_margin_top: 10,
                            #[watch]
                            set_visible: model.empty_reason == Some(EmptyReason::NoGroupsDefined),

                            gtk::Button {
                                add_css_class: "suggested-action",
                                set_tooltip_text: Some("Modifier les paramètres de cette liste"),
                                connect_clicked => DisplayInput::EditClicked,
                                adw::ButtonContent {
                                    set_icon_name: "document-edit-symbolic",
                                    set_label: "Paramètres…",
                                },
                            },

                            gtk::Button {
                                add_css_class: "destructive-action",
                                set_tooltip_text: Some("Supprimer cette liste de groupes"),
                                connect_clicked => DisplayInput::DeleteClicked,
                                adw::ButtonContent {
                                    set_icon_name: "user-trash-symbolic",
                                    set_label: "Supprimer la liste",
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
        let canvas = PerGroupListCanvas::new();
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_student_clicked(move |student_id, rect| {
                input_sender.emit(DisplayInput::StudentClicked(student_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_group_clicked(move |group_index, rect| {
                input_sender.emit(DisplayInput::GroupClicked(group_index, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_student_dropped(move |student_id, target| {
                input_sender.emit(DisplayInput::StudentDropped(student_id, target));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_scrolled(move || {
                input_sender.emit(DisplayInput::CanvasScrolled);
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_zoom_changed(move |zoom| {
                input_sender.emit(DisplayInput::CanvasZoomChanged(zoom));
            });
        }

        let student_popover = student_group_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                PopoverOutput::SelectGroup(student_id, group_list_id, chosen) => {
                    DisplayInput::PopoverSelectGroup(student_id, group_list_id, chosen)
                }
                PopoverOutput::Closed => DisplayInput::PopoverClosed(PopoverKind::Student),
            });

        let group_popover = group_members_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                GroupPopoverOutput::ToggleMember(group_index, student_id, checked) => {
                    DisplayInput::PopoverToggleMember(group_index, student_id, checked)
                }
                GroupPopoverOutput::RenameGroup(group_index, new_name) => {
                    DisplayInput::PopoverRenameGroup(group_index, new_name)
                }
                GroupPopoverOutput::Closed => DisplayInput::PopoverClosed(PopoverKind::Group),
            });

        let associated_subject_rows = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .detach();

        let model = Display {
            params: Parameters::default(),
            colloscope: Colloscope::default(),
            display_config: DisplayConfig::default(),
            group_list_id: None,
            empty_reason: Some(EmptyReason::NoListSelected),
            model_data: PerListModel::default(),
            summary: None,
            associated_subject_rows,
            reset_associations_scroll: false,
            queue_overlay_allocate: false,
            canvas,
            student_popover,
            group_popover,
            open_popover: None,
            dismissed_target_on_press: None,
        };

        let canvas_widget = &model.canvas;
        let associated_subjects_widget = model.associated_subject_rows.widget();
        let widgets = view_output!();

        widgets
            .canvas_overlay
            .set_measure_overlay(&widgets.footer_container, false);
        widgets
            .canvas_overlay
            .set_clip_overlay(&widgets.footer_container, true);
        {
            let canvas = model.canvas.clone();
            widgets
                .canvas_overlay
                .connect_get_child_position(move |overlay, child| {
                    let ow = overlay.width();
                    let oh = overlay.height();
                    if ow <= 0 || oh <= 0 {
                        return None;
                    }
                    let (min_w, _, _, _) = child.measure(gtk::Orientation::Horizontal, -1);
                    canvas.set_footer_min_width(min_w as f64);
                    let target_w = canvas.vessel_width().round() as i32;
                    let alloc_w = target_w.min(ow).max(min_w).max(1);
                    let (min_h, nat_h, _, _) = child.measure(gtk::Orientation::Vertical, alloc_w);
                    let alloc_h = nat_h.min(oh).max(min_h).max(1);
                    canvas.set_footer_height(alloc_h as f64);
                    Some(gtk::gdk::Rectangle::new(
                        (ow - alloc_w).max(0),
                        (oh - alloc_h).max(0),
                        alloc_w,
                        alloc_h,
                    ))
                });
        }
        {
            let overlay_weak = widgets.canvas_overlay.downgrade();
            model.canvas.set_on_vessel_width_changed(move || {
                if let Some(overlay) = overlay_weak.upgrade() {
                    overlay.queue_allocate();
                }
            });
        }

        let student_pop_widget = model.student_popover.widget().clone();
        let group_pop_widget = model.group_popover.widget().clone();
        student_pop_widget.set_parent(&model.canvas);
        group_pop_widget.set_parent(&model.canvas);

        let popover_weaks = vec![
            student_pop_widget.upcast_ref::<gtk::Widget>().downgrade(),
            group_pop_widget.upcast_ref::<gtk::Widget>().downgrade(),
        ];

        model.canvas.connect_destroy(move |_| {
            student_pop_widget.unparent();
            group_pop_widget.unparent();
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
        self.reset_associations_scroll = false;
        self.queue_overlay_allocate = false;

        match message {
            DisplayInput::Update(params, colloscope, display_config, group_list_id) => {
                let list_changed = self.group_list_id != group_list_id;
                let prev_summary = self.summary.clone();
                self.params = params;
                self.colloscope = colloscope;
                self.display_config = display_config;
                self.group_list_id = group_list_id;

                if list_changed {
                    self.dismissed_target_on_press = None;
                    self.close_open_popover();
                    self.reset_associations_scroll = true;
                }

                if let Some(gl_id) = self.group_list_id
                    && let Some(built) = PerListModel::from_document(
                        &self.params,
                        &self.colloscope,
                        &self.display_config,
                        gl_id,
                    )
                {
                    self.empty_reason = if built.groups.is_empty() {
                        Some(EmptyReason::NoGroupsDefined)
                    } else {
                        None
                    };
                    self.model_data = built;
                    self.summary = build_group_list_summary(&self.params, &self.colloscope, gl_id);
                } else {
                    self.model_data = PerListModel::default();
                    self.summary = None;
                    self.empty_reason = Some(EmptyReason::NoListSelected);
                }

                let subjects = self
                    .summary
                    .as_ref()
                    .map(|s| s.associated_subjects.as_slice())
                    .unwrap_or(&[]);
                crate::tools::factories::update_vec_deque(
                    &mut self.associated_subject_rows,
                    subjects.iter().cloned(),
                    AssociatedSubjectRowInput::UpdateData,
                );
                if list_changed || prev_summary != self.summary {
                    self.queue_overlay_allocate = true;
                }

                self.canvas.set_model(self.model_data.clone());
                self.sync_open_popover();
                self.canvas.set_open_target(self.open_popover);
            }
            DisplayInput::SetFrozen(frozen) => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                self.canvas.set_frozen(frozen);
            }
            DisplayInput::SetZoom(zoom) => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                self.canvas.set_zoom(zoom);
            }
            DisplayInput::StudentClicked(student_id, pointing_to) => {
                let target = OpenPopoverTarget::Student(student_id);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_student_popover(student_id, pointing_to);
            }
            DisplayInput::GroupClicked(group_index, pointing_to) => {
                let target = OpenPopoverTarget::Group(group_index);
                if self.dismissed_target_on_press.take() == Some(target) {
                    return;
                }
                self.open_group_popover(group_index, pointing_to);
            }
            DisplayInput::StudentDropped(student_id, drop_target) => {
                let Some(group_list_id) = self.group_list_id else {
                    return;
                };
                let chosen = match drop_target {
                    DropTarget::Group(idx) => Some(idx),
                    DropTarget::Unassigned => None,
                };
                self.apply_student_assignment(group_list_id, student_id, chosen, &sender);
            }
            DisplayInput::OpenAssociationsClicked => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                sender.output(DisplayOutput::OpenAssociations).unwrap();
            }
            DisplayInput::EditClicked => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                if let Some(group_list_id) = self.group_list_id {
                    sender
                        .output(DisplayOutput::EditGroupList(group_list_id))
                        .unwrap();
                }
            }
            DisplayInput::DuplicateClicked => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                if let Some(group_list_id) = self.group_list_id {
                    sender
                        .output(DisplayOutput::DuplicateGroupList(group_list_id))
                        .unwrap();
                }
            }
            DisplayInput::ClearClicked => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                if let Some(group_list_id) = self.group_list_id {
                    sender
                        .output(DisplayOutput::ClearGroupList(group_list_id))
                        .unwrap();
                }
            }
            DisplayInput::DeleteClicked => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
                if let Some(group_list_id) = self.group_list_id {
                    sender
                        .output(DisplayOutput::DeleteGroupList(group_list_id))
                        .unwrap();
                }
            }
            DisplayInput::CanvasScrolled => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
            }
            DisplayInput::CanvasZoomChanged(zoom) => {
                sender.output(DisplayOutput::ZoomChanged(zoom)).unwrap();
            }
            DisplayInput::WindowPressedOutsidePopover => {
                self.dismissed_target_on_press = self.close_open_popover();
            }
            DisplayInput::DismissPopover => {
                self.dismissed_target_on_press = None;
                self.close_open_popover();
            }
            DisplayInput::PopoverSelectGroup(student_id, group_list_id, chosen) => {
                self.apply_student_assignment(group_list_id, student_id, chosen, &sender);
            }
            DisplayInput::PopoverToggleMember(group_index, student_id, checked) => {
                let Some(group_list_id) = self.group_list_id else {
                    return;
                };
                let mut map = group_list_placements(&self.params, &self.colloscope, group_list_id);
                let changed = if checked {
                    map.insert(student_id, group_index) != Some(group_index)
                } else if map.get(&student_id).copied() == Some(group_index) {
                    map.remove(&student_id);
                    true
                } else {
                    false
                };
                if changed
                    && let Some(edit) = build_group_list_edit(&self.params, group_list_id, map)
                {
                    sender.output(DisplayOutput::UpdateGroupList(edit)).unwrap();
                }
            }
            DisplayInput::PopoverRenameGroup(group_index, new_name) => {
                let Some(group_list_id) = self.group_list_id else {
                    return;
                };
                let Some(group_list) = self.params.group_lists.group_list_map.get(&group_list_id)
                else {
                    return;
                };
                let mut updated_params = group_list.params().clone();
                let idx = group_index as usize;
                if idx >= updated_params.group_names.len() {
                    return;
                }
                if updated_params.group_names[idx] == new_name {
                    return;
                }
                updated_params.group_names[idx] = new_name;
                let updated = GroupList::from_params(updated_params);
                sender
                    .output(DisplayOutput::UpdateGroupListsOp(
                        GroupListsUpdateOp::UpdateGroupList(group_list_id, updated),
                    ))
                    .unwrap();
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

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.reset_associations_scroll {
            widgets.associations_scrolled.vadjustment().set_value(0.0);
        }
        if self.queue_overlay_allocate {
            widgets.canvas_overlay.queue_allocate();
        }
    }
}

impl Display {
    fn has_assignments(&self) -> bool {
        self.summary.as_ref().is_some_and(|s| s.has_assignments)
    }

    fn empty_title(&self) -> &'static str {
        match self.empty_reason {
            Some(EmptyReason::NoListSelected) => "Aucune liste sélectionnée",
            Some(EmptyReason::NoGroupsDefined) => "Aucun groupe défini dans cette liste",
            None => "",
        }
    }

    fn empty_description(&self) -> &'static str {
        match self.empty_reason {
            Some(EmptyReason::NoListSelected) => {
                "Sélectionnez une liste de groupes dans la barre inférieure."
            }
            Some(EmptyReason::NoGroupsDefined) => {
                "Configurez cette liste pour ajouter des groupes."
            }
            None => "",
        }
    }

    fn apply_student_assignment(
        &self,
        group_list_id: GroupListId,
        student_id: StudentId,
        chosen: Option<u32>,
        sender: &ComponentSender<Self>,
    ) {
        let mut map = group_list_placements(&self.params, &self.colloscope, group_list_id);
        if map.get(&student_id).copied() == chosen {
            return;
        }
        match chosen {
            Some(group_idx) => {
                map.insert(student_id, group_idx);
            }
            None => {
                map.remove(&student_id);
            }
        }
        if let Some(edit) = build_group_list_edit(&self.params, group_list_id, map) {
            sender.output(DisplayOutput::UpdateGroupList(edit)).unwrap();
        }
    }

    fn build_student_popover_sync(&self, student_id: StudentId) -> Option<PopoverSyncData> {
        let group_list_id = self.group_list_id?;
        let student = self.model_data.find_student_entry(student_id)?;
        let group_list = self.params.group_lists.group_list_map.get(&group_list_id)?;
        let group_names = &group_list.params().group_names;
        let selected_group = self.model_data.student_group(student_id);

        let groups = self
            .model_data
            .groups
            .iter()
            .map(|g| {
                let other_students = g
                    .students
                    .iter()
                    .filter(|s| s.student_id != student_id)
                    .map(|s| s.full_name.clone())
                    .collect();
                PopoverGroupOption {
                    group_index: g.group_index,
                    title: format_group_full_label(group_names, g.group_index),
                    other_students,
                }
            })
            .collect();

        let subtitle = if student.is_concerned {
            self.model_data.list_name.clone()
        } else if self.model_data.is_associated {
            format!(
                "{} · Élève non inscrit dans les matières associées",
                self.model_data.list_name
            )
        } else {
            format!("{} · Aucune matière associée", self.model_data.list_name)
        };

        Some(PopoverSyncData {
            title: student.full_name.clone(),
            subtitle,
            groups,
            selected_group,
        })
    }

    fn build_group_popover_sync(&self, group_index: u32) -> Option<GroupPopoverSyncData> {
        let group_list_id = self.group_list_id?;
        let group_list = self.params.group_lists.group_list_map.get(&group_list_id)?;
        let group = self
            .model_data
            .groups
            .iter()
            .find(|g| g.group_index == group_index)?;
        let custom_name = group_list
            .params()
            .group_names
            .get(group_index as usize)
            .and_then(|n| n.as_ref())
            .map(|n| n.to_string())
            .unwrap_or_default();
        let default_name = format!("Groupe {}", group_index + 1);

        let range = if self.model_data.expected_min == self.model_data.expected_max {
            format!("{}", self.model_data.expected_min)
        } else {
            format!(
                "{} à {}",
                self.model_data.expected_min, self.model_data.expected_max
            )
        };
        let subtitle = if self.model_data.is_associated {
            format!(
                "{} · {} · attendu : {}",
                self.model_data.list_name, group.count_label, range
            )
        } else {
            format!(
                "{} · Aucune matière associée · {}",
                self.model_data.list_name, group.count_label
            )
        };

        let mut all_entries: Vec<(String, String, StudentId, Option<String>, bool, bool)> =
            Vec::new();
        for g in &self.model_data.groups {
            let in_this = g.group_index == group_index;
            for st in &g.students {
                if !in_this && !st.is_concerned {
                    continue;
                }
                all_entries.push((
                    st.surname.clone(),
                    st.firstname.clone(),
                    st.student_id,
                    Some(g.full_label.clone()),
                    in_this,
                    st.is_concerned,
                ));
            }
        }
        for st in &self.model_data.unassigned {
            all_entries.push((
                st.surname.clone(),
                st.firstname.clone(),
                st.student_id,
                None,
                false,
                st.is_concerned,
            ));
        }
        all_entries.sort_by(|a, b| (&a.0, &a.1, a.2).cmp(&(&b.0, &b.1, b.2)));

        let students = all_entries
            .into_iter()
            .map(
                |(
                    surname,
                    firstname,
                    student_id,
                    current_group_label,
                    in_this_group,
                    is_concerned,
                )| {
                    PopoverStudentInfo {
                        student_id,
                        display_name: format!("{firstname} {surname}"),
                        current_group_label,
                        in_this_group,
                        is_concerned,
                    }
                },
            )
            .collect();

        Some(GroupPopoverSyncData {
            title: group.full_label.clone(),
            subtitle,
            custom_name,
            default_name,
            students,
        })
    }

    fn open_student_popover(&mut self, student_id: StudentId, pointing_to: gtk::gdk::Rectangle) {
        let Some(group_list_id) = self.group_list_id else {
            return;
        };
        let Some(sync) = self.build_student_popover_sync(student_id) else {
            self.close_open_popover();
            return;
        };
        if self
            .open_popover
            .is_some_and(|t| t.kind() != PopoverKind::Student)
        {
            self.close_open_popover();
        }
        self.open_popover = Some(OpenPopoverTarget::Student(student_id));
        self.canvas.set_open_target(self.open_popover);
        self.student_popover
            .sender()
            .send(PopoverInput::Open(PopoverOpenData {
                student_id,
                group_list_id,
                title: sync.title,
                subtitle: sync.subtitle,
                groups: sync.groups,
                selected_group: sync.selected_group,
                pointing_to,
            }))
            .unwrap();
    }

    fn open_group_popover(&mut self, group_index: u32, pointing_to: gtk::gdk::Rectangle) {
        let Some(sync) = self.build_group_popover_sync(group_index) else {
            self.close_open_popover();
            return;
        };
        if self
            .open_popover
            .is_some_and(|t| t.kind() != PopoverKind::Group)
        {
            self.close_open_popover();
        }
        self.open_popover = Some(OpenPopoverTarget::Group(group_index));
        self.canvas.set_open_target(self.open_popover);
        self.group_popover
            .sender()
            .send(GroupPopoverInput::Open(GroupPopoverOpenData {
                group_index,
                title: sync.title,
                subtitle: sync.subtitle,
                custom_name: sync.custom_name,
                default_name: sync.default_name,
                students: sync.students,
                pointing_to,
            }))
            .unwrap();
    }

    fn sync_open_popover(&mut self) {
        let Some(target) = self.open_popover else {
            return;
        };
        match target {
            OpenPopoverTarget::Student(student_id) => {
                if let Some(sync) = self.build_student_popover_sync(student_id) {
                    self.student_popover
                        .sender()
                        .send(PopoverInput::Sync(sync))
                        .unwrap();
                } else {
                    self.close_open_popover();
                }
            }
            OpenPopoverTarget::Group(group_index) => {
                if let Some(sync) = self.build_group_popover_sync(group_index) {
                    self.group_popover
                        .sender()
                        .send(GroupPopoverInput::Sync(sync))
                        .unwrap();
                } else {
                    self.close_open_popover();
                }
            }
        }
    }

    fn close_open_popover(&mut self) -> Option<OpenPopoverTarget> {
        let prev = self.open_popover.take()?;
        self.canvas.set_open_target(None);
        match prev {
            OpenPopoverTarget::Student(_) => {
                self.student_popover
                    .sender()
                    .send(PopoverInput::Close)
                    .unwrap();
            }
            OpenPopoverTarget::Group(_) => {
                self.group_popover
                    .sender()
                    .send(GroupPopoverInput::Close)
                    .unwrap();
            }
        }
        Some(prev)
    }
}
