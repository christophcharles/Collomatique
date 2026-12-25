//! Transactional modal dialog for setting a student's incompatibility overrides
//! either on a single period (`SetStudentPeriodLevels`) or across all periods
//! where the student is enrolled in each subject (`SetStudentLevelsAllPeriods`).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use adw::prelude::{ComboRowExt, PreferencesGroupExt, PreferencesRowExt};
use gtk::prelude::{AdjustmentExt, BoxExt, ButtonExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::FactorySender;
use relm4::factory::FactoryView;
use relm4::prelude::{DynamicIndex, FactoryComponent, FactoryVecDeque};
use relm4::{ComponentParts, ComponentSender, SimpleComponent};
use relm4::{adw, gtk};

use collomatique_state_colloscopes::{IncompatId, IncompatLevel, PeriodId, StudentId};

use super::model::{
    AllPeriodsDialogData, AllPeriodsIncompatItem, AllPeriodsInitialState, SinglePeriodDialogData,
    dropdown_entries, dropdown_index_to_override, incompat_display_name, mixed_dropdown_entries,
    override_to_dropdown_index,
};

/// Current selection for one incompatibility row in the modal dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowSelection {
    /// Only available when initial state was [`AllPeriodsInitialState::Mixed`].
    KeepMixed,
    /// Concrete level to apply.
    Concrete(Option<IncompatLevel>),
}

/// Compute the concrete override diff from initial states and user selections.
fn compute_override_changes(
    initial: &BTreeMap<IncompatId, AllPeriodsInitialState>,
    current: &BTreeMap<IncompatId, RowSelection>,
) -> BTreeMap<IncompatId, Option<IncompatLevel>> {
    let mut changes = BTreeMap::new();
    for (&incompat_id, &selection) in current {
        let RowSelection::Concrete(new_level) = selection else {
            continue;
        };
        let changed = match initial.get(&incompat_id).copied() {
            Some(AllPeriodsInitialState::Mixed) => true,
            Some(AllPeriodsInitialState::Uniform(old_level)) => old_level != new_level,
            None => false,
        };
        if changed {
            changes.insert(incompat_id, new_level);
        }
    }
    changes
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DialogMode {
    AllPeriods {
        student_id: StudentId,
    },
    SinglePeriod {
        period_id: PeriodId,
        student_id: StudentId,
    },
}

#[derive(Debug)]
struct SubjectGroupData {
    subject_name: String,
    periods_description: Option<String>,
    incompats: Vec<AllPeriodsIncompatItem>,
}

#[derive(Debug)]
pub(crate) enum DialogInput {
    OpenAllPeriods(AllPeriodsDialogData),
    OpenSinglePeriod(SinglePeriodDialogData),
    Cancel,
    Accept,
    UpdateSelection(IncompatId, RowSelection),
}

#[derive(Debug)]
pub(crate) enum DialogOutput {
    AcceptedAllPeriods {
        student_id: StudentId,
        changes: BTreeMap<IncompatId, Option<IncompatLevel>>,
    },
    AcceptedSinglePeriod {
        period_id: PeriodId,
        student_id: StudentId,
        changes: BTreeMap<IncompatId, Option<IncompatLevel>>,
    },
    /// The dialog just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

pub(crate) struct Dialog {
    hidden: bool,
    move_front: bool,
    reset_scroll: bool,
    mode: Option<DialogMode>,
    window_title: String,
    window_subtitle: String,
    intro_caption: String,
    initial_states: BTreeMap<IncompatId, AllPeriodsInitialState>,
    current_selections: BTreeMap<IncompatId, RowSelection>,
    subject_groups: FactoryVecDeque<SubjectGroup>,
}

impl Dialog {
    fn populate_groups(&mut self, groups: Vec<SubjectGroupData>) {
        self.initial_states.clear();
        self.current_selections.clear();
        for subject in &groups {
            for item in &subject.incompats {
                self.initial_states
                    .insert(item.incompat_id, item.initial_state);
                let initial_sel = match item.initial_state {
                    AllPeriodsInitialState::Mixed => RowSelection::KeepMixed,
                    AllPeriodsInitialState::Uniform(level) => RowSelection::Concrete(level),
                };
                self.current_selections
                    .insert(item.incompat_id, initial_sel);
            }
        }

        let mut guard = self.subject_groups.guard();
        guard.clear();
        for subject in groups {
            guard.push_back(subject);
        }
    }
}

#[relm4::component(pub(crate))]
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
            #[watch]
            set_visible: !model.hidden,
            #[watch]
            set_title: Some(&model.window_title),
            set_default_size: (540, 480),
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

                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        #[watch]
                        set_title: &model.window_title,
                        #[watch]
                        set_subtitle: &model.window_subtitle,
                    },

                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => DialogInput::Cancel,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Valider",
                        add_css_class: "suggested-action",
                        connect_clicked => DialogInput::Accept,
                    },
                },

                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_hexpand: true,
                    set_vexpand: true,

                    gtk::Label {
                        add_css_class: "dimmed",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_wrap: true,
                        set_margin_top: 14,
                        set_margin_bottom: 4,
                        set_margin_start: 16,
                        set_margin_end: 16,
                        #[watch]
                        set_label: &model.intro_caption,
                    },

                    #[name(scrolled_window)]
                    gtk::ScrolledWindow {
                        set_hexpand: true,
                        set_vexpand: true,
                        set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),

                        #[local_ref]
                        subject_groups_widget -> gtk::Box {
                            set_hexpand: true,
                            set_orientation: gtk::Orientation::Vertical,
                            set_margin_top: 12,
                            set_margin_bottom: 20,
                            set_margin_start: 16,
                            set_margin_end: 16,
                            set_spacing: 18,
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
        let subject_groups = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                IncompatRowOutput::SelectionChanged(incompat_id, selection) => {
                    DialogInput::UpdateSelection(incompat_id, selection)
                }
            });

        let model = Dialog {
            hidden: true,
            move_front: false,
            reset_scroll: false,
            mode: None,
            window_title: String::from("Exceptions aux incompatibilités"),
            window_subtitle: String::new(),
            intro_caption: String::new(),
            initial_states: BTreeMap::new(),
            current_selections: BTreeMap::new(),
            subject_groups,
        };

        let subject_groups_widget = model.subject_groups.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.reset_scroll = false;
        self.move_front = false;

        match msg {
            DialogInput::OpenAllPeriods(data) => {
                self.hidden = false;
                self.move_front = true;
                self.reset_scroll = true;
                self.mode = Some(DialogMode::AllPeriods {
                    student_id: data.student_id,
                });
                self.window_title = String::from("Exceptions sur toutes les périodes");
                self.window_subtitle = data.student_name;
                self.intro_caption = String::from(
                    "Les niveaux choisis seront appliqués sur toutes les périodes où l'élève est inscrit à chaque matière.",
                );

                let groups = data
                    .subjects
                    .into_iter()
                    .map(|subject| SubjectGroupData {
                        subject_name: subject.subject_name,
                        periods_description: Some(subject.periods_description),
                        incompats: subject.incompats,
                    })
                    .collect();
                self.populate_groups(groups);
            }
            DialogInput::OpenSinglePeriod(data) => {
                self.hidden = false;
                self.move_front = true;
                self.reset_scroll = true;
                self.mode = Some(DialogMode::SinglePeriod {
                    period_id: data.period_id,
                    student_id: data.student_id,
                });
                self.window_title = String::from("Exceptions aux incompatibilités");
                self.window_subtitle =
                    format!("{} · {}", data.student_name, data.period_short_title);
                self.intro_caption = String::from(
                    "Choisissez le niveau d'application de chaque incompatibilité pour cette période.",
                );

                let groups = data
                    .subjects
                    .into_iter()
                    .map(|subject| SubjectGroupData {
                        subject_name: subject.subject_name,
                        periods_description: None,
                        incompats: subject
                            .incompats
                            .into_iter()
                            .map(|item| AllPeriodsIncompatItem {
                                incompat_id: item.incompat_id,
                                name: item.name,
                                default_level: item.default_level,
                                initial_state: AllPeriodsInitialState::Uniform(item.override_level),
                            })
                            .collect(),
                    })
                    .collect();
                self.populate_groups(groups);
            }
            DialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
            DialogInput::Accept => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    if let Some(mode) = self.mode {
                        let changes = compute_override_changes(
                            &self.initial_states,
                            &self.current_selections,
                        );
                        if !changes.is_empty() {
                            let output = match mode {
                                DialogMode::AllPeriods { student_id } => {
                                    DialogOutput::AcceptedAllPeriods {
                                        student_id,
                                        changes,
                                    }
                                }
                                DialogMode::SinglePeriod {
                                    period_id,
                                    student_id,
                                } => DialogOutput::AcceptedSinglePeriod {
                                    period_id,
                                    student_id,
                                    changes,
                                },
                            };
                            sender.output(output).unwrap();
                        }
                    }
                }
            }
            DialogInput::UpdateSelection(incompat_id, selection) => {
                self.current_selections.insert(incompat_id, selection);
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

struct IncompatRow {
    data: AllPeriodsIncompatItem,
    current_selection: RowSelection,
    suppress_dropdown: Rc<Cell<bool>>,
}

#[derive(Debug)]
enum IncompatRowInput {
    SelectedChanged(u32),
}

#[derive(Debug)]
enum IncompatRowOutput {
    SelectionChanged(IncompatId, RowSelection),
}

impl IncompatRow {
    fn is_mixed(&self) -> bool {
        matches!(self.data.initial_state, AllPeriodsInitialState::Mixed)
    }

    fn build_model(&self) -> gtk::StringList {
        if self.is_mixed() {
            let entries = mixed_dropdown_entries(self.data.default_level);
            let refs: [&str; 5] = [
                entries[0].as_str(),
                entries[1].as_str(),
                entries[2].as_str(),
                entries[3].as_str(),
                entries[4].as_str(),
            ];
            gtk::StringList::new(&refs)
        } else {
            let entries = dropdown_entries(self.data.default_level);
            let refs: [&str; 4] = [
                entries[0].as_str(),
                entries[1].as_str(),
                entries[2].as_str(),
                entries[3].as_str(),
            ];
            gtk::StringList::new(&refs)
        }
    }

    fn initial_selected_index(&self) -> u32 {
        match self.data.initial_state {
            AllPeriodsInitialState::Mixed => 0,
            AllPeriodsInitialState::Uniform(level) => override_to_dropdown_index(level),
        }
    }

    fn index_to_selection(&self, selected: u32) -> Option<RowSelection> {
        if self.is_mixed() {
            if selected == 0 {
                Some(RowSelection::KeepMixed)
            } else {
                dropdown_index_to_override(selected - 1).map(RowSelection::Concrete)
            }
        } else {
            dropdown_index_to_override(selected).map(RowSelection::Concrete)
        }
    }
}

#[relm4::factory]
impl FactoryComponent for IncompatRow {
    type Init = AllPeriodsIncompatItem;
    type Input = IncompatRowInput;
    type Output = IncompatRowOutput;
    type CommandOutput = ();
    type ParentWidget = adw::PreferencesGroup;

    view! {
        #[root]
        combo_row = adw::ComboRow {
            set_use_markup: false,
            set_title: &incompat_display_name(&self.data.name),
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        let current_selection = match data.initial_state {
            AllPeriodsInitialState::Mixed => RowSelection::KeepMixed,
            AllPeriodsInitialState::Uniform(level) => RowSelection::Concrete(level),
        };
        Self {
            data,
            current_selection,
            suppress_dropdown: Rc::new(Cell::new(false)),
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

        let string_list = self.build_model();
        self.suppress_dropdown.set(true);
        widgets.combo_row.set_model(Some(&string_list));
        widgets
            .combo_row
            .set_selected(self.initial_selected_index());
        self.suppress_dropdown.set(false);

        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&self.suppress_dropdown);
            widgets.combo_row.connect_selected_notify(move |row| {
                if !suppress.get() {
                    input_sender.emit(IncompatRowInput::SelectedChanged(row.selected()));
                }
            });
        }

        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            IncompatRowInput::SelectedChanged(selected) => {
                let Some(new_sel) = self.index_to_selection(selected) else {
                    return;
                };
                if self.current_selection == new_sel {
                    return;
                }
                self.current_selection = new_sel;
                sender
                    .output(IncompatRowOutput::SelectionChanged(
                        self.data.incompat_id,
                        new_sel,
                    ))
                    .unwrap();
            }
        }
    }
}

struct SubjectGroup {
    escaped_title: String,
    escaped_description: Option<String>,
    incompat_rows: FactoryVecDeque<IncompatRow>,
}

#[relm4::factory]
impl FactoryComponent for SubjectGroup {
    type Init = SubjectGroupData;
    type Input = IncompatRowOutput;
    type Output = IncompatRowOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_hexpand: true,
            set_orientation: gtk::Orientation::Vertical,

            #[local_ref]
            group_widget -> adw::PreferencesGroup {
                set_title: &self.escaped_title,
                set_description: self.escaped_description.as_deref(),
                set_hexpand: true,
            },
        }
    }

    fn init_model(data: Self::Init, _index: &DynamicIndex, sender: FactorySender<Self>) -> Self {
        let mut incompat_rows = FactoryVecDeque::builder()
            .launch(adw::PreferencesGroup::default())
            .forward(sender.input_sender(), |msg| msg);

        {
            let mut guard = incompat_rows.guard();
            for item in data.incompats {
                guard.push_back(item);
            }
        }

        Self {
            escaped_title: gtk::glib::markup_escape_text(&data.subject_name).to_string(),
            escaped_description: data
                .periods_description
                .map(|desc| gtk::glib::markup_escape_text(&desc).to_string()),
            incompat_rows,
        }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        _sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let group_widget = self.incompat_rows.widget();
        let widgets = view_output!();
        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        sender.output(msg).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use collomatique_state::Id;

    use super::*;

    fn iid(n: u64) -> IncompatId {
        unsafe { IncompatId::new(n) }
    }

    #[test]
    fn compute_changes_respects_uniform_and_mixed_initial_states() {
        let i1 = iid(1); // Uniform(None) -> unchanged (None) => omitted
        let i2 = iid(2); // Uniform(None) -> Soft => emitted
        let i3 = iid(3); // Uniform(Some(Hard)) -> None => emitted
        let i4 = iid(4); // Mixed -> KeepMixed => omitted
        let i5 = iid(5); // Mixed -> None => emitted
        let i6 = iid(6); // Mixed -> NotEnforced => emitted

        let initial = BTreeMap::from([
            (i1, AllPeriodsInitialState::Uniform(None)),
            (i2, AllPeriodsInitialState::Uniform(None)),
            (
                i3,
                AllPeriodsInitialState::Uniform(Some(IncompatLevel::Hard)),
            ),
            (i4, AllPeriodsInitialState::Mixed),
            (i5, AllPeriodsInitialState::Mixed),
            (i6, AllPeriodsInitialState::Mixed),
        ]);
        let current = BTreeMap::from([
            (i1, RowSelection::Concrete(None)),
            (i2, RowSelection::Concrete(Some(IncompatLevel::Soft))),
            (i3, RowSelection::Concrete(None)),
            (i4, RowSelection::KeepMixed),
            (i5, RowSelection::Concrete(None)),
            (i6, RowSelection::Concrete(Some(IncompatLevel::NotEnforced))),
        ]);

        let changes = compute_override_changes(&initial, &current);
        assert_eq!(
            changes,
            BTreeMap::from([
                (i2, Some(IncompatLevel::Soft)),
                (i3, None),
                (i5, None),
                (i6, Some(IncompatLevel::NotEnforced)),
            ])
        );
    }
}
