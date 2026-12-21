use gtk::prelude::{
    AdjustmentExt, BoxExt, Cast, CastNone, EventControllerExt, GestureSingleExt, GridExt,
    GtkWindowExt, ObjectExt, OrientableExt, WidgetExt,
};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use std::cell::Cell;
use std::collections::BTreeSet;

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::display_config::DisplayConfig;
use collomatique_state_colloscopes::group_lists::GroupListFilling;
use collomatique_state_colloscopes::{GroupListId, PeriodId, SlotId, SubjectId, WeekId};

use super::interrogation_popover::{
    self, PopoverGroupInfo, PopoverInput, PopoverOpenData, PopoverSyncData,
};

mod grid_canvas;
mod grid_layout;
mod grid_model;

use grid_canvas::ColloscopeGridCanvas;
use grid_model::GridModel;

const SCROLLBAR_SHOW_HYSTERESIS_PX: f64 = 16.0;

#[derive(Debug)]
pub enum DisplayInput {
    Update(Parameters, Colloscope, DisplayConfig),
    SetFrozen(bool),
    CellClicked(SlotId, WeekId, gtk::gdk::Rectangle),
    CanvasScrolled,
    WindowPressedOutsidePopover,
    DismissPopover,
    PopoverUpdateGroups(SlotId, WeekId, BTreeSet<u32>),
    PopoverClosed,
}

#[derive(Debug)]
pub enum DisplayOutput {
    UpdateInterrogation(SlotId, WeekId, BTreeSet<u32>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DisplayIssue {
    NoPeriods,
    NoWeeks,
    NoSubjects,
    NoSlots,
}

pub struct Display {
    params: Parameters,
    colloscope: Colloscope,
    display_config: DisplayConfig,

    issue: Option<DisplayIssue>,
    grid_model: GridModel,
    canvas: ColloscopeGridCanvas,
    interrogation_popover: Controller<interrogation_popover::Popover>,
    open_popover_cell: Option<(SlotId, WeekId)>,
    dismissed_cell_on_press: Option<(SlotId, WeekId)>,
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

            #[name(grid_card)]
            gtk::Box {
                add_css_class: "card",
                set_overflow: gtk::Overflow::Hidden,
                set_hexpand: true,
                set_vexpand: true,
                #[watch]
                set_visible: model.issue.is_none(),

                gtk::Grid {
                    set_hexpand: true,
                    set_vexpand: true,

                    #[local_ref]
                    attach[0, 0, 1, 1] = canvas_widget -> ColloscopeGridCanvas {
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
                set_maximum_size: 560,
                set_tightening_threshold: 420,
                set_hexpand: true,
                set_vexpand: true,
                set_valign: gtk::Align::Center,
                #[watch]
                set_visible: model.issue.is_some(),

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
                            set_label: model.empty_state_title(),
                        },

                        gtk::Label {
                            add_css_class: "dimmed",
                            set_use_markup: false,
                            set_halign: gtk::Align::Center,
                            set_justify: gtk::Justification::Center,
                            set_wrap: true,
                            #[watch]
                            set_label: model.empty_state_description(),
                        },
                    },
                },
            },
        },
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let canvas = ColloscopeGridCanvas::new();
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_cell_clicked(move |slot_id, week_id, rect| {
                input_sender.emit(DisplayInput::CellClicked(slot_id, week_id, rect));
            });
        }
        {
            let input_sender = sender.input_sender().clone();
            canvas.set_on_scrolled(move || {
                input_sender.emit(DisplayInput::CanvasScrolled);
            });
        }

        let interrogation_popover = interrogation_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                interrogation_popover::PopoverOutput::UpdateGroups(slot_id, week_id, groups) => {
                    DisplayInput::PopoverUpdateGroups(slot_id, week_id, groups)
                }
                interrogation_popover::PopoverOutput::Closed => DisplayInput::PopoverClosed,
            });

        let model = Display {
            params: Parameters::default(),
            colloscope: Colloscope::default(),
            display_config: DisplayConfig::default(),
            issue: None,
            grid_model: GridModel::default(),
            canvas,
            interrogation_popover,
            open_popover_cell: None,
            dismissed_cell_on_press: None,
        };

        let canvas_widget = &model.canvas;
        let widgets = view_output!();

        let hadj = model.canvas.hadjustment();
        let vadj = model.canvas.vadjustment();
        widgets.hscrollbar.set_adjustment(Some(&hadj));
        widgets.vscrollbar.set_adjustment(Some(&vadj));

        // Hide scrollbars when the table fits inside the viewport, using a
        // small hysteresis band so borderline sizes never oscillate.
        bind_scrollbar_auto_visibility(&hadj, &widgets.hscrollbar);
        bind_scrollbar_auto_visibility(&vadj, &widgets.vscrollbar);

        let popover_widget = model.interrogation_popover.widget().clone();
        popover_widget.set_parent(&model.canvas);
        let popover_weak = popover_widget.upcast_ref::<gtk::Widget>().downgrade();
        model.canvas.connect_destroy(move |_| {
            popover_widget.unparent();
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
                    let popover_weak = popover_weak.clone();
                    let window_weak = window.downgrade();
                    window_click.connect_pressed(move |_, _n_press, x, y| {
                        let Some(win) = window_weak.upgrade() else {
                            return;
                        };
                        let Some(popover) = popover_weak.upgrade() else {
                            return;
                        };
                        if let Some(picked) = win.pick(x, y, gtk::PickFlags::DEFAULT)
                            && (picked == popover || picked.is_ancestor(&popover))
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
            DisplayInput::Update(params, colloscope, display_config) => {
                self.params = params;
                self.colloscope = colloscope;
                self.display_config = display_config;

                self.update_display_issue();
                self.grid_model = if self.issue.is_none() {
                    GridModel::from_document(&self.params, &self.colloscope, &self.display_config)
                } else {
                    GridModel::default()
                };
                self.canvas.set_model(self.grid_model.clone());
                self.sync_open_popover();
                self.canvas.set_open_cell(self.open_popover_cell);
            }
            DisplayInput::SetFrozen(frozen) => {
                self.canvas.set_frozen(frozen);
            }
            DisplayInput::CellClicked(slot_id, week_id, pointing_to) => {
                if self.dismissed_cell_on_press.take() == Some((slot_id, week_id)) {
                    return;
                }
                self.open_popover_for_cell(slot_id, week_id, pointing_to);
            }
            DisplayInput::CanvasScrolled => {
                self.dismissed_cell_on_press = None;
                if self.open_popover_cell.take().is_some() {
                    self.canvas.set_open_cell(None);
                    self.interrogation_popover
                        .sender()
                        .send(PopoverInput::Close)
                        .unwrap();
                }
            }
            DisplayInput::WindowPressedOutsidePopover => {
                if let Some(cell) = self.open_popover_cell.take() {
                    self.dismissed_cell_on_press = Some(cell);
                    self.canvas.set_open_cell(None);
                    self.interrogation_popover
                        .sender()
                        .send(PopoverInput::Close)
                        .unwrap();
                } else {
                    self.dismissed_cell_on_press = None;
                }
            }
            DisplayInput::DismissPopover => {
                self.dismissed_cell_on_press = None;
                if self.open_popover_cell.take().is_some() {
                    self.canvas.set_open_cell(None);
                    self.interrogation_popover
                        .sender()
                        .send(PopoverInput::Close)
                        .unwrap();
                }
            }
            DisplayInput::PopoverUpdateGroups(slot_id, week_id, groups) => {
                sender
                    .output(DisplayOutput::UpdateInterrogation(slot_id, week_id, groups))
                    .unwrap();
            }
            DisplayInput::PopoverClosed => {
                self.open_popover_cell = None;
                self.dismissed_cell_on_press = None;
                self.canvas.set_open_cell(None);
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
    fn empty_state_title(&self) -> &'static str {
        match self.issue {
            Some(DisplayIssue::NoPeriods) => "Aucune période configurée",
            Some(DisplayIssue::NoWeeks) => "Aucune semaine de colle",
            Some(DisplayIssue::NoSubjects) => "Aucune matière configurée",
            Some(DisplayIssue::NoSlots) => "Aucun créneau de colle",
            None => "",
        }
    }

    fn empty_state_description(&self) -> &'static str {
        match self.issue {
            Some(DisplayIssue::NoPeriods) => {
                "Ajoutez au moins une période dans « Planning général » pour afficher le colloscope."
            }
            Some(DisplayIssue::NoWeeks) => {
                "Activez au moins une semaine avec colles dans « Planning général »."
            }
            Some(DisplayIssue::NoSubjects) => "Ajoutez au moins une matière dans « Matières ».",
            Some(DisplayIssue::NoSlots) => {
                "Définissez des créneaux dans « Créneaux de colles » pour construire le colloscope."
            }
            None => "",
        }
    }

    fn update_display_issue(&mut self) {
        self.issue = if self.params.periods.is_empty() {
            Some(DisplayIssue::NoPeriods)
        } else if self.params.count_weeks() == 0 {
            Some(DisplayIssue::NoWeeks)
        } else if self.params.subjects.ordered_subject_list.is_empty() {
            Some(DisplayIssue::NoSubjects)
        } else if self.params.slots.all_slots().next().is_none() {
            Some(DisplayIssue::NoSlots)
        } else {
            None
        };
    }

    fn build_popover_sync_data(&self, slot_id: SlotId, week_id: WeekId) -> Option<PopoverSyncData> {
        if !self.params.is_interrogation_possible(slot_id, week_id) {
            return None;
        }
        let (period_id, _week_pos) = self.params.weeks.week_position(week_id)?;
        let (subject_id, slot) = self.params.slots.find_slot_with_subject(slot_id)?;
        let group_list_id = self
            .params
            .group_lists
            .subjects_associations
            .get(&(period_id, subject_id))?;
        let groups = build_popover_groups(
            &self.params,
            &self.colloscope,
            period_id,
            subject_id,
            *group_list_id,
        )?;
        let subject = self.params.subjects.find_subject(subject_id)?;
        let teacher = self.params.teachers.teacher_map.get(&slot.teacher_id)?;
        let global_week_pos = self
            .params
            .weeks
            .global_week_position(&self.params.periods, week_id)?;

        let title = match &self.params.periods.first_week {
            Some(first_week) => {
                let monday = first_week
                    .monday()
                    .checked_add_days(chrono::Days::new(7 * (global_week_pos as u64)))
                    .expect("Valid week date");
                format!(
                    "{} · Semaine {} ({})",
                    subject.parameters.name,
                    global_week_pos + 1,
                    monday.format("%d/%m"),
                )
            }
            None => format!(
                "{} · Semaine {}",
                subject.parameters.name,
                global_week_pos + 1,
            ),
        };

        let base_subtitle = format!(
            "{} {} · {}",
            teacher.desc.firstname,
            teacher.desc.surname,
            slot.start_time.capitalize(),
        );
        let subtitle = match self
            .params
            .weeks
            .find_week(week_id)
            .and_then(|w| w.annotation.as_ref().map(|s| s.as_str()))
        {
            Some(annotation) => format!("{base_subtitle} · {annotation}"),
            None => base_subtitle,
        };

        let assigned_groups = self
            .colloscope
            .interrogation(slot_id, week_id)
            .cloned()
            .unwrap_or_default();

        let incompat_violations = self
            .grid_model
            .cell_violations
            .get(&(slot_id, week_id))
            .cloned();

        Some(PopoverSyncData {
            title,
            subtitle,
            groups,
            assigned_groups,
            incompat_violations,
        })
    }

    fn open_popover_for_cell(
        &mut self,
        slot_id: SlotId,
        week_id: WeekId,
        pointing_to: gtk::gdk::Rectangle,
    ) {
        let Some(sync_data) = self.build_popover_sync_data(slot_id, week_id) else {
            return;
        };

        self.open_popover_cell = Some((slot_id, week_id));
        self.canvas.set_open_cell(self.open_popover_cell);
        self.interrogation_popover
            .sender()
            .send(PopoverInput::Open(PopoverOpenData {
                slot_id,
                week_id,
                title: sync_data.title,
                subtitle: sync_data.subtitle,
                groups: sync_data.groups,
                assigned_groups: sync_data.assigned_groups,
                incompat_violations: sync_data.incompat_violations,
                pointing_to,
            }))
            .unwrap();
    }

    fn sync_open_popover(&mut self) {
        let Some((slot_id, week_id)) = self.open_popover_cell else {
            return;
        };
        if self.issue.is_some() {
            self.open_popover_cell = None;
            self.interrogation_popover
                .sender()
                .send(PopoverInput::Close)
                .unwrap();
            return;
        }
        match self.build_popover_sync_data(slot_id, week_id) {
            Some(sync_data) => {
                self.interrogation_popover
                    .sender()
                    .send(PopoverInput::Sync(sync_data))
                    .unwrap();
            }
            None => {
                self.open_popover_cell = None;
                self.interrogation_popover
                    .sender()
                    .send(PopoverInput::Close)
                    .unwrap();
            }
        }
    }
}

/// Builds the list of groups and their enrolled student names for the popover
/// of a `(period_id, subject_id)` interrogation cell.
///
/// Works for both `Prefilled` and `Automatic` group lists, filtering students
/// to those enrolled in `(period_id, subject_id)` and sorting each group's
/// members alphabetically by `(surname, firstname, student_id)`.
fn build_popover_groups(
    params: &Parameters,
    colloscope: &Colloscope,
    period_id: PeriodId,
    subject_id: SubjectId,
    group_list_id: GroupListId,
) -> Option<Vec<PopoverGroupInfo>> {
    let group_list = params.group_lists.group_list_map.get(&group_list_id)?;
    let group_count = group_list.params().group_names.len();
    let mut students_by_group: Vec<Vec<(&str, &str, collomatique_state_colloscopes::StudentId)>> =
        vec![Vec::new(); group_count];

    if let Some(enrolled) = params.assignments.students(period_id, subject_id) {
        match group_list.filling() {
            GroupListFilling::Prefilled { groups } => {
                for (group_idx, group) in groups.iter().enumerate() {
                    let Some(bucket) = students_by_group.get_mut(group_idx) else {
                        continue;
                    };
                    for &student_id in &group.students {
                        if !enrolled.contains(&student_id) {
                            continue;
                        }
                        if let Some(student) = params.students.student_map.get(&student_id) {
                            bucket.push((
                                student.desc.surname.as_str(),
                                student.desc.firstname.as_str(),
                                student_id,
                            ));
                        }
                    }
                }
            }
            GroupListFilling::Automatic { excluded_students } => {
                if let Some(placements) = colloscope.group_list(group_list_id) {
                    for (&student_id, &group_num) in placements {
                        if excluded_students.contains(&student_id)
                            || !enrolled.contains(&student_id)
                        {
                            continue;
                        }
                        let Some(bucket) = students_by_group.get_mut(group_num as usize) else {
                            continue;
                        };
                        if let Some(student) = params.students.student_map.get(&student_id) {
                            bucket.push((
                                student.desc.surname.as_str(),
                                student.desc.firstname.as_str(),
                                student_id,
                            ));
                        }
                    }
                }
            }
        }
    }

    let groups = (0..group_count as u32)
        .map(|num| {
            // « Groupe 3 » or « Groupe 3 : B2 » — the number always shows
            // here, because it is what the colloscope cell stores.
            let name = collomatique_ui_text::rendering::render_group_name(
                &params.group_lists,
                group_list_id,
                num,
            )
            .expect("the group comes from the document being displayed");
            let title = match name {
                Some(name) => format!("Groupe {} : {}", num + 1, name),
                None => format!("Groupe {}", num + 1),
            };

            let bucket = &mut students_by_group[num as usize];
            bucket.sort_unstable();
            let students = bucket
                .iter()
                .map(|(surname, firstname, _)| format!("{firstname} {surname}"))
                .collect();

            PopoverGroupInfo { title, students }
        })
        .collect();

    Some(groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use collomatique_state_colloscopes::group_lists::{
        GroupList, GroupListParameters, PrefilledGroup,
    };
    use collomatique_state_colloscopes::ids::Id;
    use collomatique_state_colloscopes::students::Student;
    use collomatique_state_colloscopes::{PersonWithContact, StudentId};

    fn pid(n: u64) -> PeriodId {
        unsafe { PeriodId::new(n) }
    }
    fn sid(n: u64) -> SubjectId {
        unsafe { SubjectId::new(n) }
    }
    fn glid(n: u64) -> GroupListId {
        unsafe { GroupListId::new(n) }
    }
    fn stid(n: u64) -> StudentId {
        unsafe { StudentId::new(n) }
    }

    fn make_student(firstname: &str, surname: &str) -> Student {
        Student {
            desc: PersonWithContact {
                firstname: firstname.into(),
                surname: surname.into(),
                tel: None,
                email: None,
            },
            excluded_periods: BTreeSet::new(),
        }
    }

    #[test]
    fn build_popover_groups_filters_by_subject_enrollment_for_prefilled_and_automatic() {
        let period = pid(1);
        let subject = sid(1);
        let prefilled_id = glid(1);
        let auto_id = glid(2);

        let alice = stid(1);
        let bob = stid(2);
        let charlie = stid(3);
        let diane = stid(4);
        let eve = stid(5);

        let mut params = Parameters::default();
        params
            .students
            .student_map
            .insert(alice, make_student("Alice", "Zola"));
        params
            .students
            .student_map
            .insert(bob, make_student("Bob", "Adam"));
        params
            .students
            .student_map
            .insert(charlie, make_student("Charlie", "Moreau"));
        params
            .students
            .student_map
            .insert(diane, make_student("Diane", "Bernard"));
        params
            .students
            .student_map
            .insert(eve, make_student("Eve", "Leroy"));

        // Alice, Bob and Diane are enrolled in `subject`; Charlie and Eve are NOT.
        params
            .assignments
            .map
            .insert((period, subject), BTreeSet::from([alice, bob, diane]));

        let gl_params = GroupListParameters {
            name: "Groupes".into(),
            group_names: vec![
                None,
                Some(non_empty_string::NonEmptyString::new("B2".into()).unwrap()),
                None,
            ],
            ..GroupListParameters::default()
        };

        let prefilled = GroupList::new(
            gl_params.clone(),
            GroupListFilling::Prefilled {
                groups: vec![
                    PrefilledGroup {
                        students: BTreeSet::from([alice, bob, eve]),
                    },
                    PrefilledGroup {
                        students: BTreeSet::from([charlie]),
                    },
                    PrefilledGroup {
                        students: BTreeSet::new(),
                    },
                ],
            },
        )
        .unwrap();
        params
            .group_lists
            .group_list_map
            .insert(prefilled_id, prefilled);

        // Automatic list excludes Diane, even if present in colloscope placements.
        let automatic = GroupList::new(
            gl_params,
            GroupListFilling::Automatic {
                excluded_students: BTreeSet::from([diane]),
            },
        )
        .unwrap();
        params.group_lists.group_list_map.insert(auto_id, automatic);

        let mut colloscope = Colloscope::default();
        colloscope.set_group_list(
            auto_id,
            BTreeMap::from([(alice, 1), (bob, 1), (charlie, 0), (diane, 1)]),
        );

        let prefilled_groups =
            build_popover_groups(&params, &colloscope, period, subject, prefilled_id).unwrap();
        assert_eq!(prefilled_groups.len(), 3);
        assert_eq!(prefilled_groups[0].title, "Groupe 1");
        assert_eq!(prefilled_groups[0].students, vec!["Bob Adam", "Alice Zola"]);
        assert_eq!(prefilled_groups[1].title, "Groupe 2 : B2");
        assert!(prefilled_groups[1].students.is_empty());
        assert_eq!(prefilled_groups[2].title, "Groupe 3");
        assert!(prefilled_groups[2].students.is_empty());

        let auto_groups =
            build_popover_groups(&params, &colloscope, period, subject, auto_id).unwrap();
        assert_eq!(auto_groups.len(), 3);
        assert!(auto_groups[0].students.is_empty());
        assert_eq!(auto_groups[1].students, vec!["Bob Adam", "Alice Zola"]);
        assert!(auto_groups[2].students.is_empty());
    }
}
