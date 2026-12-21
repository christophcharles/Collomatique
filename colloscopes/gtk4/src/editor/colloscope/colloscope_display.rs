use crate::tools::dynamic_column_view::{DynamicColumnView, LabelColumn, RelmColumn};
use gtk::prelude::{BoxExt, ButtonExt, ObjectExt, OrientableExt, WidgetExt};
use libadwaita::glib::SignalHandlerId;
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use std::collections::{BTreeMap, BTreeSet};

use super::interrogation_popover::{self, PopoverInput, PopoverOpenData, PopoverSyncData};

const VIOLATION_CSS_CLASS: &str = "error";

#[derive(Debug)]
pub enum DisplayInput {
    Update(
        collomatique_state_colloscopes::colloscope_params::Parameters,
        collomatique_state_colloscopes::colloscopes::Colloscope,
    ),

    InterrogationClicked(
        collomatique_state_colloscopes::SlotId,
        collomatique_state_colloscopes::WeekId,
        gtk::Button,
    ),
    PopoverUpdateGroups(
        collomatique_state_colloscopes::SlotId,
        collomatique_state_colloscopes::WeekId,
        BTreeSet<u32>,
    ),
    PopoverClosed,
}

#[derive(Debug)]
pub enum DisplayOutput {
    UpdateInterrogation(
        collomatique_state_colloscopes::SlotId,
        collomatique_state_colloscopes::WeekId,
        BTreeSet<u32>,
    ),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DisplayIssue {
    NoPeriods,
    NoWeeks,
    NoSubjects,
    NoSlots,
}

pub struct Display {
    params: collomatique_state_colloscopes::colloscope_params::Parameters,
    colloscope: collomatique_state_colloscopes::colloscopes::Colloscope,

    issue: Option<DisplayIssue>,
    column_view: DynamicColumnView<SlotItem, gtk::SingleSelection>,
    current_week_columns: Vec<(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::WeekId,
    )>,
    current_items: Vec<SlotItemData>,
    cell_violations: BTreeMap<
        (
            collomatique_state_colloscopes::SlotId,
            collomatique_state_colloscopes::WeekId,
        ),
        String,
    >,
    interrogation_popover: Controller<interrogation_popover::Popover>,
    anchor_widget: Option<gtk::Box>,
    open_popover_cell: Option<(
        collomatique_state_colloscopes::SlotId,
        collomatique_state_colloscopes::WeekId,
    )>,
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
                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_vexpand: true,
                    set_policy: (gtk::PolicyType::Automatic, gtk::PolicyType::Automatic),
                    #[local_ref]
                    column_view_widget -> gtk::ColumnView {
                        add_css_class: "data-table",
                        set_show_column_separators: true,
                        set_show_row_separators: true,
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
        let column_view = DynamicColumnView::new();

        let interrogation_popover = interrogation_popover::Popover::builder()
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                interrogation_popover::PopoverOutput::UpdateGroups(slot_id, week_id, groups) => {
                    DisplayInput::PopoverUpdateGroups(slot_id, week_id, groups)
                }
                interrogation_popover::PopoverOutput::Closed => DisplayInput::PopoverClosed,
            });

        let mut model = Display {
            params: collomatique_state_colloscopes::colloscope_params::Parameters::default(),
            colloscope: collomatique_state_colloscopes::colloscopes::Colloscope::default(),
            issue: None,
            column_view,
            current_week_columns: vec![],
            current_items: vec![],
            cell_violations: BTreeMap::new(),
            interrogation_popover,
            anchor_widget: None,
            open_popover_cell: None,
        };

        let column_view_widget = &model.column_view.view;
        let widgets = view_output!();

        let anchor_widget = widgets.grid_card.clone();
        let popover_widget = model.interrogation_popover.widget().clone();
        popover_widget.set_parent(&anchor_widget);
        anchor_widget.connect_destroy(move |_| {
            popover_widget.unparent();
        });
        model.anchor_widget = Some(anchor_widget);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            DisplayInput::Update(params, colloscope) => {
                self.params = params;
                self.colloscope = colloscope;

                self.update_display_issue();
                let new_week_columns = self.collect_week_columns();
                let rebuild_columns = new_week_columns != self.current_week_columns
                    || self.current_week_columns.is_empty();
                if rebuild_columns {
                    self.clear_columns();
                }
                self.update_view_wrapper(sender);
                if rebuild_columns {
                    self.build_columns();
                    self.current_week_columns = new_week_columns;
                }
                self.sync_open_popover();
            }
            DisplayInput::InterrogationClicked(slot_id, week_id, button) => {
                self.open_popover_for_cell(slot_id, week_id, &button);
            }
            DisplayInput::PopoverUpdateGroups(slot_id, week_id, groups) => {
                sender
                    .output(DisplayOutput::UpdateInterrogation(slot_id, week_id, groups))
                    .unwrap();
            }
            DisplayInput::PopoverClosed => {
                self.open_popover_cell = None;
            }
        }
    }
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

    fn collect_week_columns(
        &self,
    ) -> Vec<(
        collomatique_state_colloscopes::PeriodId,
        collomatique_state_colloscopes::WeekId,
    )> {
        let mut cols = Vec::new();
        for period_id in self.params.periods.period_ids() {
            let period_len = self
                .params
                .weeks
                .week_count_for_period(period_id)
                .unwrap_or(0);
            for week_in_period in 0..period_len {
                let week_id = self
                    .params
                    .weeks
                    .week_id_at(period_id, week_in_period)
                    .expect("position within the period is valid");
                cols.push((period_id, week_id));
            }
        }
        cols
    }

    fn build_popover_sync_data(
        &self,
        slot_id: collomatique_state_colloscopes::SlotId,
        week_id: collomatique_state_colloscopes::WeekId,
    ) -> Option<PopoverSyncData> {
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
        let group_list = self.params.group_lists.group_list_map.get(group_list_id)?;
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

        // « Groupe 3 » or « Groupe 3 : B2 » — the number always shows
        // here, because it is what the colloscope cell stores.
        let group_titles: Vec<String> = (0..group_list.params().group_names.len() as u32)
            .map(|num| {
                let name = collomatique_ui_text::rendering::render_group_name(
                    &self.params.group_lists,
                    *group_list_id,
                    num,
                )
                .expect("the group comes from the document being displayed");
                match name {
                    Some(name) => format!("Groupe {} : {}", num + 1, name),
                    None => format!("Groupe {}", num + 1),
                }
            })
            .collect();

        let assigned_groups = self
            .colloscope
            .interrogation(slot_id, week_id)
            .cloned()
            .unwrap_or_default();

        let incompat_violations = self.cell_violations.get(&(slot_id, week_id)).cloned();

        Some(PopoverSyncData {
            title,
            subtitle,
            group_titles,
            assigned_groups,
            incompat_violations,
        })
    }

    fn open_popover_for_cell(
        &mut self,
        slot_id: collomatique_state_colloscopes::SlotId,
        week_id: collomatique_state_colloscopes::WeekId,
        button: &gtk::Button,
    ) {
        let Some(anchor) = &self.anchor_widget else {
            return;
        };
        let Some(sync_data) = self.build_popover_sync_data(slot_id, week_id) else {
            return;
        };
        let Some(bounds) = button.compute_bounds(anchor) else {
            return;
        };
        let pointing_to = gtk::gdk::Rectangle::new(
            bounds.x().round() as i32,
            bounds.y().round() as i32,
            bounds.width().round() as i32,
            bounds.height().round() as i32,
        );

        self.open_popover_cell = Some((slot_id, week_id));
        self.interrogation_popover
            .sender()
            .send(PopoverInput::Open(PopoverOpenData {
                slot_id,
                week_id,
                title: sync_data.title,
                subtitle: sync_data.subtitle,
                group_titles: sync_data.group_titles,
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

    fn clear_columns(&mut self) {
        self.column_view.clear_columns();
    }

    fn build_columns(&mut self) {
        self.column_view.append_column(SubjectColumn {});
        self.column_view.append_column(TeacherColumn {});
        self.column_view.append_column(DateTimeColumn {});

        let mut period_first_week = 0usize;
        let period_specs: Vec<_> = self
            .params
            .periods
            .period_ids()
            .map(|period_id| {
                (
                    period_id,
                    self.params
                        .weeks
                        .week_count_for_period(period_id)
                        .unwrap_or(0),
                )
            })
            .collect();
        for (period_id, period_len) in period_specs {
            for week_in_period in 0..period_len {
                let week_id = self
                    .params
                    .weeks
                    .week_id_at(period_id, week_in_period)
                    .expect("position within the period is valid");
                self.column_view.append_column(WeekColumn {
                    period_id,
                    week_id,
                    period_first_week,
                    week_in_period,
                });
            }
            period_first_week += period_len;
        }
    }

    fn update_view_wrapper(&mut self, sender: ComponentSender<Self>) {
        let all_violations = self.colloscope.all_incompat_violations(&self.params);
        self.cell_violations = all_violations
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(&key, v)| (key, format_incompat_violations(&self.params, v)))
            .collect();
        let mut new_items = vec![];

        for (subject_id, subject) in self.params.subjects.ordered_subject_list.iter() {
            let subject_id = &subject_id;
            let Some(subject_slots) = self.params.slots.slots_for_subject(*subject_id) else {
                continue;
            };

            for (slot_id, slot) in subject_slots {
                let mut period_map = BTreeMap::new();

                for period_id in self.params.periods.period_ids() {
                    let period_len = self
                        .params
                        .weeks
                        .week_count_for_period(period_id)
                        .unwrap_or(0);

                    let group_list_id = self
                        .params
                        .group_lists
                        .subjects_associations
                        .get(&(period_id, *subject_id));

                    let group_list = match group_list_id {
                        Some(id) => self.params.group_lists.group_list_map.get(id),
                        None => None,
                    };

                    let slots = (0..period_len)
                        .map(|week_in_period| {
                            let week_id = self
                                .params
                                .weeks
                                .week_id_at(period_id, week_in_period)
                                .expect("position within the period is valid");
                            // An impossible cell carries no button, matching the
                            // old dense `None`. The rule is the state layer's, so
                            // the grid cannot drift from the parent's click guard.
                            if !self.params.is_interrogation_possible(*slot_id, week_id) {
                                return None;
                            }
                            let assigned = self
                                .colloscope
                                .interrogation(*slot_id, week_id)
                                .cloned()
                                .unwrap_or_default();
                            let groups = assigned
                                .iter()
                                .map(|num| match group_list_id {
                                    Some(list_id) => collomatique_ui_text::rendering::render_group(
                                        &self.params.group_lists,
                                        *list_id,
                                        *num,
                                    )
                                    .expect(
                                        "a cell's groups are bounded by the list associated \
                                         at its coordinate",
                                    ),
                                    // No association means no bound, so no
                                    // name to read: the raw number is all
                                    // there is to show.
                                    None => (*num + 1).to_string(),
                                })
                                .collect();
                            let incompat_violations =
                                self.cell_violations.get(&(*slot_id, week_id)).cloned();
                            Some(CellData {
                                groups,
                                incompat_violations,
                            })
                        })
                        .collect();

                    period_map.insert(
                        period_id,
                        SlotPeriodData {
                            has_group_list: group_list.is_some(),
                            slots,
                        },
                    );
                }

                let teacher_desc = &self
                    .params
                    .teachers
                    .teacher_map
                    .get(&slot.teacher_id)
                    .expect("Teacher ID should be valid")
                    .desc;
                new_items.push(SlotItemData {
                    subject: subject.parameters.name.clone(),
                    slot_id: *slot_id,
                    teacher: format!("{} {}", teacher_desc.firstname, teacher_desc.surname),
                    date_time: slot.start_time.clone(),
                    period_map,
                })
            }
        }

        let Some((first_modified, to_remove_count, to_add_count)) =
            crate::tools::dynamic_column_view::compute_update_data(&self.current_items, &new_items)
        else {
            return;
        };

        self.column_view.splice(
            first_modified as u32,
            to_remove_count as u32,
            new_items
                .clone()
                .into_iter()
                .skip(first_modified)
                .take(to_add_count)
                .map(|data| SlotItem {
                    data,
                    sender: sender.clone(),
                    handler_ids: BTreeMap::new(),
                }),
        );
        self.current_items = new_items;
    }
}

fn format_incompat_violations(
    params: &collomatique_state_colloscopes::colloscope_params::Parameters,
    violations: &[collomatique_state_colloscopes::IncompatViolation],
) -> String {
    if violations.is_empty() {
        return String::new();
    }

    let mut grouped: BTreeMap<
        (
            collomatique_state_colloscopes::IncompatId,
            collomatique_state_colloscopes::IncompatLevel,
        ),
        BTreeSet<collomatique_state_colloscopes::StudentId>,
    > = BTreeMap::new();
    for v in violations {
        grouped
            .entry((v.incompat, v.level))
            .or_default()
            .insert(v.student);
    }

    let mut groups: Vec<_> = grouped
        .into_iter()
        .map(|((incompat_id, level), student_ids)| {
            let incompat_name =
                collomatique_ui_text::rendering::render_incompat(&params.incompats, incompat_id)
                    .expect("incompatibility id in violation should exist in parameters");
            (incompat_name, incompat_id, level, student_ids)
        })
        .collect();
    groups.sort_by(|a, b| (&a.0, a.1, a.2).cmp(&(&b.0, b.1, b.2)));

    let bullets: Vec<String> = groups
        .into_iter()
        .map(|(incompat_name, _incompat_id, level, student_ids)| {
            let mut sorted_students: Vec<_> = student_ids.into_iter().collect();
            sorted_students.sort_by(|&a, &b| {
                let sa = params
                    .students
                    .student_map
                    .get(&a)
                    .expect("student id in violation should exist in parameters");
                let sb = params
                    .students
                    .student_map
                    .get(&b)
                    .expect("student id in violation should exist in parameters");
                (&sa.desc.surname, &sa.desc.firstname, a).cmp(&(
                    &sb.desc.surname,
                    &sb.desc.firstname,
                    b,
                ))
            });

            let rendered_students: Vec<String> = sorted_students
                .into_iter()
                .map(|student_id| {
                    collomatique_ui_text::rendering::render_student(&params.students, student_id)
                        .expect("student id in violation should exist in parameters")
                })
                .collect();

            format!(
                "• « {} » ({}) : {}",
                incompat_name,
                collomatique_ui_text::rendering::render_incompat_level(level),
                collomatique_ui_text::rendering::join_french(&rendered_students),
            )
        })
        .collect();

    let header = if bullets.len() == 1 {
        "Incompatibilité violée :"
    } else {
        "Incompatibilités violées :"
    };

    let mut lines = Vec::with_capacity(bullets.len() + 1);
    lines.push(header.to_string());
    lines.extend(bullets);
    lines.join("\n")
}

fn build_cell_tooltip(has_group_list: bool, incompat_violations: Option<&str>) -> String {
    let base = if has_group_list {
        "Modifier la colle"
    } else {
        "Aucune liste de groupes définie pour cette colle"
    };
    match incompat_violations {
        Some(violations) => format!("{violations}\n\n{base}"),
        None => base.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CellData {
    groups: Vec<String>,
    incompat_violations: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SlotPeriodData {
    has_group_list: bool,
    /// One entry per week of the period: `None` for an impossible cell,
    /// otherwise the cell's rendered groups and any formatted incompatibility
    /// violations.
    slots: Vec<Option<CellData>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SlotItemData {
    subject: String,
    slot_id: collomatique_state_colloscopes::SlotId,
    teacher: String,
    date_time: collomatique_time::SlotStart,
    period_map: BTreeMap<collomatique_state_colloscopes::PeriodId, SlotPeriodData>,
}

struct SlotItem {
    data: SlotItemData,
    sender: ComponentSender<Display>,
    handler_ids: BTreeMap<(collomatique_state_colloscopes::PeriodId, usize), SignalHandlerId>,
}

#[derive(Debug, Clone)]
struct SubjectColumn {}

impl LabelColumn for SubjectColumn {
    type Item = SlotItem;
    type Value = String;

    fn column_name(&self) -> String {
        "Matière".into()
    }
    fn sort_enabled(&self) -> bool {
        false
    }
    fn resize_enabled(&self) -> bool {
        true
    }

    fn get_cell_value(&self, item: &Self::Item) -> Self::Value {
        item.data.subject.clone()
    }
}

#[derive(Debug, Clone)]
struct TeacherColumn {}

impl LabelColumn for TeacherColumn {
    type Item = SlotItem;
    type Value = String;

    fn column_name(&self) -> String {
        "Colleur".into()
    }
    fn sort_enabled(&self) -> bool {
        false
    }
    fn resize_enabled(&self) -> bool {
        true
    }

    fn get_cell_value(&self, item: &Self::Item) -> Self::Value {
        item.data.teacher.clone()
    }
}

#[derive(Debug, Clone)]
struct DateTimeColumn {}

impl LabelColumn for DateTimeColumn {
    type Item = SlotItem;
    type Value = String;

    fn column_name(&self) -> String {
        "Horaire".into()
    }
    fn sort_enabled(&self) -> bool {
        false
    }
    fn resize_enabled(&self) -> bool {
        true
    }

    fn get_cell_value(&self, item: &Self::Item) -> Self::Value {
        item.data.date_time.capitalize()
    }
}

#[derive(Debug, Clone)]
struct WeekColumn {
    period_id: collomatique_state_colloscopes::PeriodId,
    week_id: collomatique_state_colloscopes::WeekId,
    period_first_week: usize,
    week_in_period: usize,
}

impl RelmColumn for WeekColumn {
    type Root = gtk::Button;
    type Widgets = ();
    type Item = SlotItem;

    fn column_name(&self) -> String {
        format!("{}", self.period_first_week + self.week_in_period + 1)
    }

    fn setup(&self, _item: &gtk::ListItem) -> (Self::Root, Self::Widgets) {
        relm4::view! {
            root = gtk::Button {
                set_size_request: (50,30),
            },
        }

        (root, ())
    }

    fn bind(&self, item: &mut Self::Item, _widgets: &mut Self::Widgets, root: &mut Self::Root) {
        root.remove_css_class(VIOLATION_CSS_CLASS);

        let period_slots = item
            .data
            .period_map
            .get(&self.period_id)
            .expect("Period ID should be valid");
        let cell_opt = period_slots
            .slots
            .get(self.week_in_period)
            .expect("Index for week should be valid");

        match cell_opt {
            Some(cell) => {
                if cell.incompat_violations.is_some() {
                    root.add_css_class(VIOLATION_CSS_CLASS);
                }
                root.set_label(&cell.groups.join(","));
                root.set_visible(true);
                root.set_sensitive(period_slots.has_group_list);
                let tooltip = build_cell_tooltip(
                    period_slots.has_group_list,
                    cell.incompat_violations.as_deref(),
                );
                root.set_tooltip_text(Some(&tooltip));

                let sender = item.sender.clone();
                let slot_id = item.data.slot_id;
                let period_id = self.period_id;
                let week_id = self.week_id;
                let week_in_period = self.week_in_period;
                item.handler_ids.insert(
                    (period_id, week_in_period),
                    root.connect_clicked(move |widget| {
                        sender.input(DisplayInput::InterrogationClicked(
                            slot_id,
                            week_id,
                            widget.clone(),
                        ));
                    }),
                );
            }
            None => {
                root.set_label("");
                root.set_visible(false);
                root.set_tooltip_text(None);
            }
        }
    }

    fn unbind(&self, item: &mut Self::Item, _widgets: &mut Self::Widgets, root: &mut Self::Root) {
        if let Some(id) = item
            .handler_ids
            .remove(&(self.period_id, self.week_in_period))
        {
            root.disconnect(id);
        }
        root.remove_css_class(VIOLATION_CSS_CLASS);
        root.set_tooltip_text(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collomatique_state::AppState;
    use collomatique_state::traits::Manager;
    use collomatique_state_colloscopes::colloscope_params::Parameters;
    use collomatique_state_colloscopes::incompats::Incompatibility;
    use collomatique_state_colloscopes::students::Student;
    use collomatique_state_colloscopes::subjects::{Subject, SubjectParameters};
    use collomatique_state_colloscopes::{
        Data, IncompatId, IncompatLevel, IncompatOp, IncompatViolation, NewId, Op,
        PersonWithContact, StudentId, StudentOp, SubjectId, SubjectOp,
    };
    use std::num::NonZeroU32;

    fn make_desc() -> String {
        "test".to_string()
    }

    struct Fixture {
        state: AppState<Data, String>,
        subject_id: SubjectId,
    }

    impl Fixture {
        fn new() -> Self {
            let mut state = AppState::<Data, String>::new(Data::default());
            let subject = Subject {
                parameters: SubjectParameters {
                    name: "Physique".into(),
                    ..Default::default()
                },
                ..Default::default()
            };
            let subject_id =
                match state.apply(Op::Subject(SubjectOp::AddAfter(None, subject)), make_desc()) {
                    Ok(Some(NewId::SubjectId(id))) => id,
                    other => panic!("expected SubjectId, got {other:?}"),
                };
            Self { state, subject_id }
        }

        fn add_student(&mut self, firstname: &str, surname: &str) -> StudentId {
            let student = Student {
                desc: PersonWithContact {
                    firstname: firstname.into(),
                    surname: surname.into(),
                    ..Default::default()
                },
                excluded_periods: BTreeSet::new(),
            };
            match self
                .state
                .apply(Op::Student(StudentOp::Add(student)), make_desc())
            {
                Ok(Some(NewId::StudentId(id))) => id,
                other => panic!("expected StudentId, got {other:?}"),
            }
        }

        fn add_incompat(&mut self, name: &str, level: IncompatLevel) -> IncompatId {
            let incompat = Incompatibility {
                subject_id: self.subject_id,
                name: name.into(),
                slots: vec![],
                minimum_free_slots: NonZeroU32::new(1).unwrap(),
                week_pattern_id: None,
                level,
            };
            match self
                .state
                .apply(Op::Incompat(IncompatOp::Add(incompat)), make_desc())
            {
                Ok(Some(NewId::IncompatId(id))) => id,
                other => panic!("expected IncompatId, got {other:?}"),
            }
        }

        fn params(&self) -> &Parameters {
            &self.state.get_data().get_inner_data().params
        }
    }

    #[test]
    fn format_single_incompat_violation() {
        let mut fx = Fixture::new();
        let alice = fx.add_student("Alice", "Martin");
        let lv2 = fx.add_incompat("LV2 Espagnol", IncompatLevel::Soft);

        let violations = [IncompatViolation {
            student: alice,
            incompat: lv2,
            level: IncompatLevel::Soft,
        }];

        assert_eq!(
            format_incompat_violations(fx.params(), &violations),
            "Incompatibilité violée :\n• « LV2 Espagnol » (souple) : Alice Martin"
        );
    }

    #[test]
    fn format_groups_multiple_students_sharing_incompat_and_level() {
        let mut fx = Fixture::new();
        // Added intentionally out of surname/firstname order to verify sorting.
        let bob = fx.add_student("Bob", "Martin");
        let claire = fx.add_student("Claire", "Dupont");
        let alice = fx.add_student("Alice", "Dupont");
        let sport = fx.add_incompat("Sport", IncompatLevel::Hard);

        let violations = [
            IncompatViolation {
                student: bob,
                incompat: sport,
                level: IncompatLevel::Hard,
            },
            IncompatViolation {
                student: claire,
                incompat: sport,
                level: IncompatLevel::Hard,
            },
            IncompatViolation {
                student: alice,
                incompat: sport,
                level: IncompatLevel::Hard,
            },
        ];

        assert_eq!(
            format_incompat_violations(fx.params(), &violations),
            "Incompatibilité violée :\n• « Sport » (stricte) : Alice Dupont, Claire Dupont et Bob Martin"
        );
    }

    #[test]
    fn format_separates_mixed_levels_for_same_incompat_strictest_first() {
        let mut fx = Fixture::new();
        let alice = fx.add_student("Alice", "Alpha");
        let bob = fx.add_student("Bob", "Beta");
        let charlie = fx.add_student("Charlie", "Gamma");
        let lv2 = fx.add_incompat("LV2 Allemand", IncompatLevel::Hard);

        // Deliberately pass levels in reverse strictness order.
        let violations = [
            IncompatViolation {
                student: charlie,
                incompat: lv2,
                level: IncompatLevel::NotEnforced,
            },
            IncompatViolation {
                student: bob,
                incompat: lv2,
                level: IncompatLevel::Soft,
            },
            IncompatViolation {
                student: alice,
                incompat: lv2,
                level: IncompatLevel::Hard,
            },
        ];

        assert_eq!(
            format_incompat_violations(fx.params(), &violations),
            concat!(
                "Incompatibilités violées :\n",
                "• « LV2 Allemand » (stricte) : Alice Alpha\n",
                "• « LV2 Allemand » (souple) : Bob Beta\n",
                "• « LV2 Allemand » (non appliquée) : Charlie Gamma",
            )
        );
    }

    #[test]
    fn format_orders_multiple_incompats_by_name() {
        let mut fx = Fixture::new();
        let alice = fx.add_student("Alice", "Dupont");
        let bob = fx.add_student("Bob", "Martin");
        // Added in reverse alphabetical order so id order != name order.
        let zumba = fx.add_incompat("Zumba", IncompatLevel::Hard);
        let anglais = fx.add_incompat("Anglais", IncompatLevel::Soft);

        let violations = [
            IncompatViolation {
                student: bob,
                incompat: zumba,
                level: IncompatLevel::Hard,
            },
            IncompatViolation {
                student: alice,
                incompat: anglais,
                level: IncompatLevel::Soft,
            },
        ];

        assert_eq!(
            format_incompat_violations(fx.params(), &violations),
            concat!(
                "Incompatibilités violées :\n",
                "• « Anglais » (souple) : Alice Dupont\n",
                "• « Zumba » (stricte) : Bob Martin",
            )
        );
    }

    #[test]
    fn build_cell_tooltip_merges_without_clobbering_base_tooltip() {
        assert_eq!(build_cell_tooltip(true, None), "Modifier la colle");
        assert_eq!(
            build_cell_tooltip(false, None),
            "Aucune liste de groupes définie pour cette colle"
        );

        let violation_text = "Incompatibilité violée :\n• « Sport » (souple) : Alice Dupont";
        assert_eq!(
            build_cell_tooltip(true, Some(violation_text)),
            format!("{violation_text}\n\nModifier la colle")
        );
        assert_eq!(
            build_cell_tooltip(false, Some(violation_text)),
            format!("{violation_text}\n\nAucune liste de groupes définie pour cette colle")
        );
    }
}
