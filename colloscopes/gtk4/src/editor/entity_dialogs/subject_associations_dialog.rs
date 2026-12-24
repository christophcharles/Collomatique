use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use adw::prelude::{ActionRowExt, ComboRowExt, PreferencesGroupExt, PreferencesRowExt};
use gtk::prelude::{AdjustmentExt, BoxExt, ButtonExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{ComponentParts, ComponentSender, FactorySender, SimpleComponent};
use relm4::{adw, gtk};

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::{GroupListId, PeriodId, SubjectId};

use crate::editor::colloscope_group_lists::{
    format_group_list_compact_info, format_period_subtitle, format_students_per_group,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupListOption {
    pub group_list_id: GroupListId,
    pub name: String,
    pub compact_info: String,
}

impl GroupListOption {
    pub fn dropdown_label(&self) -> String {
        format!("{} ({})", self.name, self.compact_info)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectPeriodRowData {
    pub period_id: PeriodId,
    pub title: String,
    pub subtitle_range: String,
    pub active: bool,
    pub initial_group_list: Option<GroupListId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectAssociationsDialogData {
    pub subject_id: SubjectId,
    pub subject_name: String,
    pub students_per_group_label: String,
    pub group_lists: Vec<GroupListOption>,
    pub periods: Vec<SubjectPeriodRowData>,
}

impl SubjectAssociationsDialogData {
    pub fn from_document(params: &Parameters, subject_id: SubjectId) -> Option<Self> {
        let subject = params.subjects.find_subject(subject_id)?;
        let interrog = subject.parameters.interrogation_parameters.as_ref()?;

        let students_per_group_label = format_students_per_group(
            interrog.students_per_group.start().get(),
            interrog.students_per_group.end().get(),
        );

        let mut group_lists: Vec<GroupListOption> = params
            .group_lists
            .group_list_map
            .iter()
            .map(|(gl_id, gl)| {
                let gl_params = gl.params();
                GroupListOption {
                    group_list_id: gl_id,
                    name: gl_params.name.clone(),
                    compact_info: format_group_list_compact_info(gl_params),
                }
            })
            .collect();
        group_lists.sort_by(|a, b| (&a.name, a.group_list_id).cmp(&(&b.name, b.group_list_id)));

        let periods: Vec<SubjectPeriodRowData> = params
            .periods
            .ordered_period_list
            .keys()
            .enumerate()
            .map(|(idx, period_id)| {
                let active = !subject.excluded_periods.contains(&period_id);
                let initial_group_list = if active {
                    params
                        .group_lists
                        .subjects_associations
                        .get(&(period_id, subject_id))
                        .copied()
                        .filter(|gl_id| params.group_lists.group_list_map.contains(gl_id))
                } else {
                    None
                };

                SubjectPeriodRowData {
                    period_id,
                    title: format!("Période {}", idx + 1),
                    subtitle_range: format_period_subtitle(params, period_id),
                    active,
                    initial_group_list,
                }
            })
            .collect();

        Some(Self {
            subject_id,
            subject_name: subject.parameters.name.clone(),
            students_per_group_label,
            group_lists,
            periods,
        })
    }

    pub fn header_subtitle(&self) -> String {
        format!("{} · {}", self.subject_name, self.students_per_group_label)
    }

    pub fn has_active_periods(&self) -> bool {
        self.periods.iter().any(|p| p.active)
    }

    pub fn compute_changes(
        &self,
        current_selections: &BTreeMap<PeriodId, Option<GroupListId>>,
    ) -> BTreeMap<PeriodId, Option<GroupListId>> {
        let mut changes = BTreeMap::new();
        for period in &self.periods {
            if !period.active {
                continue;
            }
            let selected = current_selections
                .get(&period.period_id)
                .copied()
                .unwrap_or(period.initial_group_list);
            if selected != period.initial_group_list {
                changes.insert(period.period_id, selected);
            }
        }
        changes
    }
}

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    reset_scroll: bool,
    data: Option<SubjectAssociationsDialogData>,
    current_selections: BTreeMap<PeriodId, Option<GroupListId>>,
    period_rows: FactoryVecDeque<PeriodAssociationRow>,
}

#[derive(Debug)]
pub enum DialogInput {
    Show(SubjectAssociationsDialogData),
    PeriodSelectionChanged(PeriodId, Option<GroupListId>),
    Accept,
    Cancel,
    OpenAllAssociations,
}

#[derive(Debug)]
pub enum DialogOutput {
    Accepted(SubjectId, BTreeMap<PeriodId, Option<GroupListId>>),
    OpenAllAssociations,
    /// The dialog just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

impl Dialog {
    fn header_subtitle(&self) -> String {
        self.data
            .as_ref()
            .map(SubjectAssociationsDialogData::header_subtitle)
            .unwrap_or_default()
    }

    fn has_active_periods(&self) -> bool {
        self.data
            .as_ref()
            .is_some_and(SubjectAssociationsDialogData::has_active_periods)
    }

    fn show_empty_group_lists_notice(&self) -> bool {
        self.data.as_ref().is_some_and(|d| d.group_lists.is_empty())
    }

    fn has_periods(&self) -> bool {
        self.data.as_ref().is_some_and(|d| !d.periods.is_empty())
    }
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
            #[watch]
            set_visible: !model.hidden,
            set_title: Some("Listes de groupes"),
            set_default_size: (500, 440),
            set_size_request: (380, 320),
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
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => DialogInput::Cancel,
                    },
                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        set_title: "Listes de groupes",
                        #[watch]
                        set_subtitle: &model.header_subtitle(),
                    },
                    pack_end = &gtk::Button {
                        set_label: "Valider",
                        add_css_class: "suggested-action",
                        #[watch]
                        set_sensitive: model.has_active_periods(),
                        #[watch]
                        set_tooltip_text: if model.has_active_periods() {
                            None
                        } else {
                            Some("Cette matière n'est active sur aucune période")
                        },
                        connect_clicked => DialogInput::Accept,
                    },
                },

                #[name(scrolled_window)]
                #[wrap(Some)]
                set_content = &gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_vexpand: true,
                    set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),

                    adw::Clamp {
                        set_maximum_size: 560,
                        set_tightening_threshold: 440,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_hexpand: true,
                            set_margin_top: 16,
                            set_margin_bottom: 16,
                            set_margin_start: 16,
                            set_margin_end: 16,
                            set_spacing: 16,

                            gtk::Box {
                                add_css_class: "card",
                                set_orientation: gtk::Orientation::Horizontal,
                                #[watch]
                                set_visible: model.show_empty_group_lists_notice(),

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_spacing: 10,
                                    set_margin_top: 12,
                                    set_margin_bottom: 12,
                                    set_margin_start: 14,
                                    set_margin_end: 14,

                                    gtk::Image {
                                        set_icon_name: Some("dialog-information-symbolic"),
                                        set_valign: gtk::Align::Start,
                                        set_margin_top: 2,
                                    },

                                    gtk::Label {
                                        set_use_markup: false,
                                        set_wrap: true,
                                        set_halign: gtk::Align::Start,
                                        set_xalign: 0.0,
                                        set_hexpand: true,
                                        set_label: "Aucune liste de groupes n'est encore définie. Vous pouvez en créer depuis le panneau Groupes de colle.",
                                    },
                                },
                            },

                            #[local_ref]
                            periods_group -> adw::PreferencesGroup {
                                set_hexpand: true,
                                set_title: "Associations par période",
                                #[watch]
                                set_visible: model.has_periods(),
                            },
                        },
                    },
                },

                add_bottom_bar = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_hexpand: true,

                    gtk::Separator {
                        set_orientation: gtk::Orientation::Horizontal,
                    },

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_margin_top: 8,
                        set_margin_bottom: 10,
                        set_margin_start: 16,
                        set_margin_end: 16,
                        set_halign: gtk::Align::Center,

                        gtk::Button {
                            set_tooltip_text: Some(
                                "Fermer et ouvrir le tableau des associations dans Groupes de colle",
                            ),
                            connect_clicked => DialogInput::OpenAllAssociations,

                            adw::ButtonContent {
                                set_icon_name: "view-grid-symbolic",
                                set_label: "Voir toutes les associations",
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
        let period_rows = FactoryVecDeque::builder()
            .launch(adw::PreferencesGroup::default())
            .forward(sender.input_sender(), |msg| match msg {
                PeriodRowOutput::SelectionChanged(period_id, selected) => {
                    DialogInput::PeriodSelectionChanged(period_id, selected)
                }
            });

        let model = Self {
            hidden: true,
            move_front: false,
            reset_scroll: false,
            data: None,
            current_selections: BTreeMap::new(),
            period_rows,
        };

        let periods_group = model.period_rows.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        self.reset_scroll = false;

        match msg {
            DialogInput::Show(data) => {
                self.current_selections.clear();
                let mut row_inits = Vec::with_capacity(data.periods.len());
                for period in &data.periods {
                    if period.active {
                        self.current_selections
                            .insert(period.period_id, period.initial_group_list);
                    }
                    row_inits.push(PeriodRowInit {
                        period_id: period.period_id,
                        title: period.title.clone(),
                        subtitle_range: period.subtitle_range.clone(),
                        active: period.active,
                        group_lists: data.group_lists.clone(),
                        selected_group_list: period.initial_group_list,
                    });
                }
                crate::tools::factories::refill_vec_deque(&mut self.period_rows, row_inits);
                self.data = Some(data);
                self.hidden = false;
                self.move_front = true;
                self.reset_scroll = true;
            }
            DialogInput::PeriodSelectionChanged(period_id, selected) => {
                self.current_selections.insert(period_id, selected);
            }
            DialogInput::Accept => {
                if self.hidden || !self.has_active_periods() {
                    return;
                }
                self.hidden = true;
                sender.output(DialogOutput::PresentParent).unwrap();
                if let Some(data) = &self.data {
                    let changes = data.compute_changes(&self.current_selections);
                    if !changes.is_empty() {
                        sender
                            .output(DialogOutput::Accepted(data.subject_id, changes))
                            .unwrap();
                    }
                }
            }
            DialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
            DialogInput::OpenAllAssociations => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    sender.output(DialogOutput::OpenAllAssociations).unwrap();
                }
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
        if self.reset_scroll {
            widgets.scrolled_window.vadjustment().set_value(0.0);
        }
    }
}

#[derive(Debug, Clone)]
struct PeriodRowInit {
    period_id: PeriodId,
    title: String,
    subtitle_range: String,
    active: bool,
    group_lists: Vec<GroupListOption>,
    selected_group_list: Option<GroupListId>,
}

#[derive(Debug)]
struct PeriodAssociationRow {
    period_id: PeriodId,
    title: String,
    subtitle: String,
    active: bool,
    group_lists: Vec<GroupListOption>,
    selected_group_list: Option<GroupListId>,
    suppress_selected: Rc<Cell<bool>>,
}

#[derive(Debug)]
enum PeriodRowInput {
    SelectedChanged(u32),
}

#[derive(Debug)]
enum PeriodRowOutput {
    SelectionChanged(PeriodId, Option<GroupListId>),
}

impl PeriodAssociationRow {
    fn build_string_list(&self) -> gtk::StringList {
        if !self.active {
            return gtk::StringList::new(&["Inactive"]);
        }
        let mut labels = Vec::with_capacity(self.group_lists.len() + 1);
        labels.push(String::from("Aucune"));
        for gl in &self.group_lists {
            labels.push(gl.dropdown_label());
        }
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        gtk::StringList::new(&refs)
    }

    fn selected_index(&self) -> u32 {
        if !self.active {
            return 0;
        }
        match self.selected_group_list {
            None => 0,
            Some(target_id) => self
                .group_lists
                .iter()
                .position(|gl| gl.group_list_id == target_id)
                .map_or(0, |idx| (idx + 1) as u32),
        }
    }

    fn selection_for_index(&self, selected: u32) -> Option<Option<GroupListId>> {
        if !self.active {
            return None;
        }
        if selected == 0 {
            Some(None)
        } else {
            self.group_lists
                .get((selected - 1) as usize)
                .map(|gl| Some(gl.group_list_id))
        }
    }
}

#[relm4::factory]
impl FactoryComponent for PeriodAssociationRow {
    type Init = PeriodRowInit;
    type Input = PeriodRowInput;
    type Output = PeriodRowOutput;
    type CommandOutput = ();
    type ParentWidget = adw::PreferencesGroup;

    view! {
        #[root]
        adw::ComboRow {
            set_use_markup: false,
            set_title: &self.title,
            set_subtitle: &self.subtitle,
            set_sensitive: self.active,
        }
    }

    fn init_model(init: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        let subtitle = if init.active {
            init.subtitle_range
        } else {
            format!(
                "{} · Matière inactive sur cette période",
                init.subtitle_range
            )
        };
        Self {
            period_id: init.period_id,
            title: init.title,
            subtitle,
            active: init.active,
            group_lists: init.group_lists,
            selected_group_list: init.selected_group_list,
            suppress_selected: Rc::new(Cell::new(false)),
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

        self.suppress_selected.set(true);
        let list_model = self.build_string_list();
        root.set_model(Some(&list_model));
        root.set_selected(self.selected_index());
        self.suppress_selected.set(false);

        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&self.suppress_selected);
            root.connect_selected_notify(move |combo| {
                if !suppress.get() {
                    input_sender.emit(PeriodRowInput::SelectedChanged(combo.selected()));
                }
            });
        }

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            PeriodRowInput::SelectedChanged(selected) => {
                let Some(new_selection) = self.selection_for_index(selected) else {
                    return;
                };
                if new_selection == self.selected_group_list {
                    return;
                }
                self.selected_group_list = new_selection;
                sender
                    .output(PeriodRowOutput::SelectionChanged(
                        self.period_id,
                        new_selection,
                    ))
                    .unwrap();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::num::NonZeroU32;

    use collomatique_state::InMemoryData;
    use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
    use collomatique_state_colloscopes::ids::{GroupListId, NewId, PeriodId, SubjectId};
    use collomatique_state_colloscopes::subjects::{
        Subject, SubjectInterrogationParameters, SubjectParameters,
    };
    use collomatique_state_colloscopes::weeks::WeekDesc;
    use collomatique_state_colloscopes::{
        Data, GroupListOp, NonEmptyRangeInclusive, Op, PeriodOp, SubjectOp, WeekOp,
    };

    use super::*;

    fn apply(data: &mut Data, op: Op) -> Option<NewId> {
        let (annotated, new_id) = data.annotate(op);
        data.apply(&annotated)
            .unwrap_or_else(|e| panic!("test setup op failed: {e}"));
        new_id
    }

    fn add_period_after(data: &mut Data, after: Option<PeriodId>) -> PeriodId {
        let op = match after {
            None => PeriodOp::AddFront,
            Some(prev) => PeriodOp::AddAfter(prev),
        };
        match apply(data, Op::Period(op)) {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        }
    }

    fn add_weeks(data: &mut Data, period_id: PeriodId, count: usize) {
        let mut last = None;
        for _ in 0..count {
            let op = match last {
                None => WeekOp::AddFront(period_id, WeekDesc::default()),
                Some(prev) => WeekOp::AddAfter(prev, WeekDesc::default()),
            };
            match apply(data, Op::Week(op)) {
                Some(NewId::WeekId(id)) => last = Some(id),
                other => panic!("expected WeekId, got {other:?}"),
            }
        }
    }

    fn add_subject(
        data: &mut Data,
        name: &str,
        with_interrogations: bool,
        excluded_periods: BTreeSet<PeriodId>,
    ) -> SubjectId {
        match apply(
            data,
            Op::Subject(SubjectOp::AddAfter(
                None,
                Subject {
                    parameters: SubjectParameters {
                        name: name.into(),
                        interrogation_parameters: with_interrogations
                            .then(SubjectInterrogationParameters::default),
                    },
                    excluded_periods,
                    week_pattern: None,
                },
            )),
        ) {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        }
    }

    fn add_group_list(
        data: &mut Data,
        name: &str,
        group_count: usize,
        min_students: u32,
        max_students: u32,
    ) -> GroupListId {
        match apply(
            data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: name.into(),
                    group_names: vec![None; group_count],
                    students_per_group: NonEmptyRangeInclusive::new(
                        NonZeroU32::new(min_students).unwrap()
                            ..=NonZeroU32::new(max_students).unwrap(),
                    )
                    .unwrap(),
                },
            ))),
        ) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        }
    }

    #[test]
    fn from_document_returns_none_for_subject_without_interrogations() {
        let mut data = Data::new();
        let eps = add_subject(&mut data, "EPS", false, BTreeSet::new());
        assert!(
            SubjectAssociationsDialogData::from_document(&data.get_inner_data().params, eps)
                .is_none()
        );
    }

    #[test]
    fn from_document_sorts_group_lists_handles_active_inactive_and_computes_diff() {
        let mut data = Data::new();
        let p1 = add_period_after(&mut data, None);
        let p2 = add_period_after(&mut data, Some(p1));
        let p3 = add_period_after(&mut data, Some(p2));
        add_weeks(&mut data, p1, 4);
        add_weeks(&mut data, p2, 1);
        // p3 has 0 weeks ("Vide")

        let subj = add_subject(&mut data, "Maths", true, BTreeSet::from([p2]));
        let gl_z = add_group_list(&mut data, "Z Liste", 8, 2, 3);
        let gl_a = add_group_list(&mut data, "A Liste", 12, 3, 3);
        let gl_a2 = add_group_list(&mut data, "A Liste", 1, 1, 1);

        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(p1, subj, Some(gl_a))),
        );

        let dialog_data =
            SubjectAssociationsDialogData::from_document(&data.get_inner_data().params, subj)
                .expect("subject with interrogations produces dialog data");

        assert_eq!(dialog_data.subject_id, subj);
        assert_eq!(dialog_data.subject_name, "Maths");
        assert_eq!(
            dialog_data.students_per_group_label,
            "2 à 3 élèves / groupe"
        );
        assert_eq!(
            dialog_data.header_subtitle(),
            "Maths · 2 à 3 élèves / groupe"
        );
        assert!(dialog_data.has_active_periods());

        // Group lists sorted by (name, id)
        assert_eq!(dialog_data.group_lists.len(), 3);
        assert_eq!(dialog_data.group_lists[0].group_list_id, gl_a);
        assert_eq!(
            dialog_data.group_lists[0].dropdown_label(),
            "A Liste (12 groupes · 3 élèves / groupe)"
        );
        assert_eq!(dialog_data.group_lists[1].group_list_id, gl_a2);
        assert_eq!(
            dialog_data.group_lists[1].dropdown_label(),
            "A Liste (1 groupe · 1 élève / groupe)"
        );
        assert_eq!(dialog_data.group_lists[2].group_list_id, gl_z);
        assert_eq!(
            dialog_data.group_lists[2].dropdown_label(),
            "Z Liste (8 groupes · 2 à 3 élèves / groupe)"
        );

        // Periods preserve order with active/inactive state and initial selections
        assert_eq!(dialog_data.periods.len(), 3);
        assert_eq!(dialog_data.periods[0].period_id, p1);
        assert_eq!(dialog_data.periods[0].title, "Période 1");
        assert_eq!(dialog_data.periods[0].subtitle_range, "Semaines 1 à 4");
        assert!(dialog_data.periods[0].active);
        assert_eq!(dialog_data.periods[0].initial_group_list, Some(gl_a));

        assert_eq!(dialog_data.periods[1].period_id, p2);
        assert_eq!(dialog_data.periods[1].title, "Période 2");
        assert_eq!(dialog_data.periods[1].subtitle_range, "Semaine 5");
        assert!(!dialog_data.periods[1].active);
        assert_eq!(dialog_data.periods[1].initial_group_list, None);

        assert_eq!(dialog_data.periods[2].period_id, p3);
        assert_eq!(dialog_data.periods[2].title, "Période 3");
        assert_eq!(dialog_data.periods[2].subtitle_range, "Vide");
        assert!(dialog_data.periods[2].active);
        assert_eq!(dialog_data.periods[2].initial_group_list, None);

        // Diff computation: unchanged selections produce empty map
        let initial_map = BTreeMap::from([(p1, Some(gl_a)), (p3, None)]);
        assert!(dialog_data.compute_changes(&initial_map).is_empty());

        // Diff computation: ignores inactive p2 even if present in map, captures changes on p1 & p3
        let edited_map = BTreeMap::from([(p1, None), (p2, Some(gl_z)), (p3, Some(gl_z))]);
        assert_eq!(
            dialog_data.compute_changes(&edited_map),
            BTreeMap::from([(p1, None), (p3, Some(gl_z))])
        );
    }

    #[test]
    fn has_active_periods_is_false_when_all_periods_excluded() {
        let mut data = Data::new();
        let p1 = add_period_after(&mut data, None);
        let subj = add_subject(&mut data, "Anglais", true, BTreeSet::from([p1]));

        let dialog_data =
            SubjectAssociationsDialogData::from_document(&data.get_inner_data().params, subj)
                .expect("dialog data");

        assert!(!dialog_data.has_active_periods());
    }
}
