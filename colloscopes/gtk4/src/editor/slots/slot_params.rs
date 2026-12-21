use std::collections::BTreeMap;

use adw::prelude::{ComboRowExt, EditableExt, PreferencesGroupExt, PreferencesRowExt};
use gtk::prelude::{AdjustmentExt, BoxExt, ButtonExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, SimpleComponent,
};
use relm4::{adw, gtk};

use collomatique_ops::WeekPatternsUpdateOp;

use crate::editor::week_patterns::{WeekPatternContext, WeekPatternOwner, picker};

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    should_redraw: bool,
    /// Subject of the slot being edited/created, echoed back on Accept
    /// (a slot cannot change subject).
    subject_id: Option<collomatique_state_colloscopes::SubjectId>,
    subject_name: String,
    teachers: BTreeMap<
        collomatique_state_colloscopes::TeacherId,
        collomatique_state_colloscopes::teachers::Teacher,
    >,
    ordered_teachers: Vec<(collomatique_state_colloscopes::TeacherId, String, String)>,

    teacher_selected: u32,
    day_selected: u32,
    hour_selected: u32,
    minute_selected: u32,
    week_pattern: Option<collomatique_state_colloscopes::WeekPatternId>,
    week_pattern_picker: Controller<picker::Picker>,
    cost_selected: i32,
    extra_info: String,
}

#[derive(Debug)]
pub enum DialogInput {
    Show(
        String,
        BTreeMap<
            collomatique_state_colloscopes::TeacherId,
            collomatique_state_colloscopes::teachers::Teacher,
        >,
        WeekPatternContext,
        Option<collomatique_state_colloscopes::SlotId>,
        collomatique_state_colloscopes::slots::Slot,
    ),
    RefreshWeekPatterns(WeekPatternContext),
    Cancel,
    Accept,
    PresentSelf,

    UpdateSelectedTeacher(u32),
    UpdateSelectedDay(u32),
    UpdateSelectedHour(u32),
    UpdateSelectedMinute(u32),
    UpdateSelectedWeekPattern(Option<collomatique_state_colloscopes::WeekPatternId>),
    WeekPatternOp(WeekPatternsUpdateOp),
    UpdateSelectedCost(i32),
    UpdateExtraInfo(String),
}

#[derive(Debug)]
pub enum DialogOutput {
    Accepted(collomatique_state_colloscopes::slots::Slot),
    WeekPatternOp(WeekPatternsUpdateOp),
    /// The dialog just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

impl Dialog {
    fn generate_teachers_model(&self) -> gtk::StringList {
        let teacher_names: Vec<_> = self
            .ordered_teachers
            .iter()
            .map(|(_id, firstname, surname)| format!("{} {}", firstname, surname))
            .collect();
        let teacher_names_list: Vec<_> = teacher_names.iter().map(|name| name.as_str()).collect();
        gtk::StringList::new(&teacher_names_list[..])
    }

    fn teacher_id_to_selected(&self, teacher_id: collomatique_state_colloscopes::TeacherId) -> u32 {
        for (i, (id, _, _)) in self.ordered_teachers.iter().enumerate() {
            if *id == teacher_id {
                return i as u32;
            }
        }
        panic!("Teacher ID should be in list");
    }

    fn teacher_selected_to_id(&self, selected: u32) -> collomatique_state_colloscopes::TeacherId {
        self.ordered_teachers[selected as usize].0
    }

    fn generate_days_model() -> gtk::StringList {
        gtk::StringList::new(&[
            "Lundi", "Mardi", "Mercredi", "Jeudi", "Vendredi", "Samedi", "Dimanche",
        ])
    }

    fn day_selected_to_enum(selected: u32) -> collomatique_time::Weekday {
        collomatique_time::Weekday(match selected {
            0 => chrono::Weekday::Mon,
            1 => chrono::Weekday::Tue,
            2 => chrono::Weekday::Wed,
            3 => chrono::Weekday::Thu,
            4 => chrono::Weekday::Fri,
            5 => chrono::Weekday::Sat,
            6 => chrono::Weekday::Sun,
            _ => panic!("Invalid selection for slot day"),
        })
    }

    fn day_enum_to_selected(day: collomatique_time::Weekday) -> u32 {
        match day.inner() {
            chrono::Weekday::Mon => 0,
            chrono::Weekday::Tue => 1,
            chrono::Weekday::Wed => 2,
            chrono::Weekday::Thu => 3,
            chrono::Weekday::Fri => 4,
            chrono::Weekday::Sat => 5,
            chrono::Weekday::Sun => 6,
        }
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
            set_title: Some("Configuration du créneau de colle"),
            set_default_size: (500, 620),
            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        set_title: "Configuration du créneau de colle",
                        #[watch]
                        set_subtitle: &model.subject_name,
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
                #[name(scrolled_window)]
                #[wrap(Some)]
                set_content = &gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),
                    gtk::Box {
                        set_hexpand: true,
                        set_margin_top: 16,
                        set_margin_bottom: 20,
                        set_margin_start: 16,
                        set_margin_end: 16,
                        set_spacing: 18,
                        set_orientation: gtk::Orientation::Vertical,
                    adw::PreferencesGroup {
                        set_title: "Paramètres généraux",
                        set_hexpand: true,
                        adw::ComboRow {
                            set_title: "Colleur",
                            #[track(model.should_redraw)]
                            set_model: Some(&model.generate_teachers_model()),
                            #[track(model.should_redraw)]
                            set_selected: model.teacher_selected,
                            connect_selected_notify[sender] => move |widget| {
                                let selected = widget.selected();
                                sender.input(DialogInput::UpdateSelectedTeacher(selected));
                            },
                        },
                    },
                    adw::PreferencesGroup {
                        set_title: "Configuration de l'horaire",
                        set_hexpand: true,
                        adw::ComboRow {
                            set_title: "Jour de la colle",
                            #[track(model.should_redraw)]
                            set_model: Some(&Self::generate_days_model()),
                            #[track(model.should_redraw)]
                            set_selected: model.day_selected,
                            connect_selected_notify[sender] => move |widget| {
                                let selected = widget.selected();
                                sender.input(DialogInput::UpdateSelectedDay(selected));
                            },
                        },
                        adw::SpinRow {
                            set_hexpand: true,
                            set_title: "Horaire de début de la colle (heure)",
                            #[wrap(Some)]
                            set_adjustment = &gtk::Adjustment {
                                set_lower: 0.,
                                set_upper: 23_f64,
                                set_step_increment: 1.,
                                set_page_increment: 5.,
                            },
                            set_wrap: false,
                            set_snap_to_ticks: true,
                            set_numeric: true,
                            #[track(model.should_redraw)]
                            set_value: model.hour_selected as f64,
                            connect_value_notify[sender] => move |widget| {
                                let hour_u32 = widget.value() as u32;
                                sender.input(DialogInput::UpdateSelectedHour(hour_u32));
                            },
                        },
                        adw::SpinRow {
                            set_hexpand: true,
                            set_title: "Horaire de début de la colle (minute)",
                            #[wrap(Some)]
                            set_adjustment = &gtk::Adjustment {
                                set_lower: 0.,
                                set_upper: 59_f64,
                                set_step_increment: 1.,
                                set_page_increment: 5.,
                            },
                            set_wrap: false,
                            set_snap_to_ticks: true,
                            set_numeric: true,
                            #[track(model.should_redraw)]
                            set_value: model.minute_selected as f64,
                            connect_value_notify[sender] => move |widget| {
                                let minute_u32 = widget.value() as u32;
                                sender.input(DialogInput::UpdateSelectedMinute(minute_u32));
                            },
                        },
                    },
                    append: model.week_pattern_picker.widget(),
                    adw::PreferencesGroup {
                        set_title: "Paramètres supplémentaires",
                        set_hexpand: true,
                        adw::EntryRow {
                            set_hexpand: true,
                            set_title: "Information supplémentaire",
                            #[track(model.should_redraw)]
                            set_text: &model.extra_info,
                            connect_text_notify[sender] => move |widget| {
                                let text : String = widget.text().into();
                                sender.input(DialogInput::UpdateExtraInfo(text));
                            },
                        },
                        adw::SpinRow {
                            set_hexpand: true,
                            set_title: "Coût pour l'optimisation",
                            #[wrap(Some)]
                            set_adjustment = &gtk::Adjustment {
                                set_lower: i32::MIN as f64,
                                set_upper: i32::MAX as f64,
                                set_step_increment: 1.,
                                set_page_increment: 5.,
                            },
                            set_wrap: false,
                            set_snap_to_ticks: true,
                            set_numeric: true,
                            #[track(model.should_redraw)]
                            set_value: model.cost_selected as f64,
                            connect_value_notify[sender] => move |widget| {
                                let cost_selected_i32 = widget.value() as i32;
                                sender.input(DialogInput::UpdateSelectedCost(cost_selected_i32));
                            },
                        },
                    },
                },
                },
            }
        }
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let week_pattern_picker = picker::Picker::builder()
            .launch(picker::PickerInit {
                group_title: "Périodicité",
                group_description: None,
                parent_window: root.clone(),
            })
            .forward(sender.input_sender(), |msg| match msg {
                picker::PickerOutput::SelectionChanged(wp) => {
                    DialogInput::UpdateSelectedWeekPattern(wp)
                }
                picker::PickerOutput::WeekPatternOp(op) => DialogInput::WeekPatternOp(op),
                picker::PickerOutput::PresentParent => DialogInput::PresentSelf,
            });

        let model = Dialog {
            hidden: true,
            move_front: false,
            should_redraw: false,
            subject_id: None,
            subject_name: String::new(),
            teachers: BTreeMap::new(),
            ordered_teachers: Vec::new(),
            teacher_selected: gtk::INVALID_LIST_POSITION,
            day_selected: 0,
            hour_selected: 18,
            minute_selected: 0,
            week_pattern: None,
            week_pattern_picker,
            cost_selected: 0,
            extra_info: String::new(),
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.should_redraw = false;
        self.move_front = false;
        match msg {
            DialogInput::Show(subject_name, teachers, week_pattern_ctx, slot_id, params) => {
                self.hidden = false;
                self.move_front = true;
                self.should_redraw = true;
                self.subject_name = subject_name;
                self.teachers = teachers;
                self.build_ordered_teachers();
                self.update_data_from_params(&params);
                self.week_pattern_picker
                    .sender()
                    .send(picker::PickerInput::Reset {
                        ctx: week_pattern_ctx,
                        selected: params.week_pattern,
                        owner: slot_id.map(WeekPatternOwner::Slot),
                    })
                    .unwrap();
            }
            DialogInput::RefreshWeekPatterns(week_pattern_ctx) => {
                if !self.hidden {
                    self.week_pattern_picker
                        .sender()
                        .send(picker::PickerInput::RefreshContext(week_pattern_ctx))
                        .unwrap();
                }
            }
            DialogInput::PresentSelf => {
                if !self.hidden {
                    self.move_front = true;
                }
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
                    sender
                        .output(DialogOutput::Accepted(self.build_params_from_data()))
                        .unwrap();
                }
            }
            DialogInput::UpdateSelectedTeacher(teacher_selected) => {
                self.teacher_selected = teacher_selected;
            }
            DialogInput::UpdateSelectedDay(day_selected) => {
                self.day_selected = day_selected;
            }
            DialogInput::UpdateSelectedHour(hour_selected) => {
                self.hour_selected = hour_selected;
            }
            DialogInput::UpdateSelectedMinute(minute_selected) => {
                self.minute_selected = minute_selected;
            }
            DialogInput::UpdateSelectedWeekPattern(week_pattern) => {
                self.week_pattern = week_pattern;
            }
            DialogInput::WeekPatternOp(op) => {
                sender.output(DialogOutput::WeekPatternOp(op)).unwrap();
            }
            DialogInput::UpdateSelectedCost(cost_selected) => {
                self.cost_selected = cost_selected;
            }
            DialogInput::UpdateExtraInfo(extra_info) => {
                self.extra_info = extra_info;
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
        if self.should_redraw {
            let adj = widgets.scrolled_window.vadjustment();
            adj.set_value(0.);
        }
    }
}

impl Dialog {
    fn update_data_from_params(&mut self, params: &collomatique_state_colloscopes::slots::Slot) {
        use chrono::Timelike;
        self.subject_id = Some(params.subject_id);
        self.teacher_selected = self.teacher_id_to_selected(params.teacher_id);
        self.day_selected = Self::day_enum_to_selected(params.start_time.weekday);
        self.hour_selected = params.start_time.start_time.hour();
        self.minute_selected = params.start_time.start_time.minute();
        self.week_pattern = params.week_pattern;
        self.cost_selected = params.cost;
        self.extra_info = params.extra_info.clone();
    }

    fn build_ordered_teachers(&mut self) {
        let mut teachers: Vec<_> = self
            .teachers
            .iter()
            .map(|(teacher_id, teacher)| {
                (
                    *teacher_id,
                    teacher.desc.firstname.clone(),
                    teacher.desc.surname.clone(),
                )
            })
            .collect();
        teachers.sort_by_key(|(id, first_name, last_name)| {
            (last_name.clone(), first_name.clone(), *id)
        });
        self.ordered_teachers = teachers;
    }

    fn build_params_from_data(&self) -> collomatique_state_colloscopes::slots::Slot {
        let teacher_id = self.teacher_selected_to_id(self.teacher_selected);
        collomatique_state_colloscopes::slots::Slot {
            subject_id: self
                .subject_id
                .expect("A slot dialog is always shown for a subject before Accept"),
            teacher_id,
            start_time: collomatique_time::SlotStart {
                weekday: Self::day_selected_to_enum(self.day_selected),
                start_time: collomatique_time::WholeMinuteTime::new(
                    chrono::NaiveTime::from_hms_opt(self.hour_selected, self.minute_selected, 0)
                        .unwrap(),
                )
                .unwrap(),
            },
            extra_info: self.extra_info.clone(),
            week_pattern: self.week_pattern,
            cost: self.cost_selected,
        }
    }
}
