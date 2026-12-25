//! Typed constant editor and source/value input picker row for Import Assistant v2.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{Datelike, NaiveDate, NaiveTime, Timelike};
use collomatique_sheets::Sheet;
use collomatique_time::Weekday;
use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, CheckButtonExt, EditableExt, OrientableExt, WidgetExt,
};
use relm4::factory::FactoryView;
use relm4::prelude::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, DynamicIndex,
    FactoryComponent,
};
use relm4::{FactorySender, gtk};

use super::catalog;
use super::model::{
    BaseType, ConstantValue, LiveColumn, PlanColId, ScalarType, Section, ValueInput, VarId, VarInfo,
};

// ============================================================================
// Pure helpers (unit-tested without a GTK display server)
// ============================================================================

/// French weekday labels in Monday..=Sunday order, matching [`weekday_to_index`].
const WEEKDAY_LABELS: [&str; 7] = [
    "Lundi", "Mardi", "Mercredi", "Jeudi", "Vendredi", "Samedi", "Dimanche",
];

/// Returns the number of days in `(year, month)` (`month` in `1..=12`), handling
/// leap years accurately.
pub(crate) fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    match (
        NaiveDate::from_ymd_opt(year, month, 1),
        NaiveDate::from_ymd_opt(next_year, next_month, 1),
    ) {
        (Some(start), Some(end)) => (end - start).num_days() as u32,
        _ => 31,
    }
}

/// Maps a [`Weekday`] to its 0-based dropdown index (`0` = Lundi .. `6` = Dimanche).
pub(crate) fn weekday_to_index(day: Weekday) -> u32 {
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

/// Maps a 0-based dropdown index (`0..=6`) back to a [`Weekday`].
pub(crate) fn index_to_weekday(index: u32) -> Weekday {
    Weekday(match index {
        0 => chrono::Weekday::Mon,
        1 => chrono::Weekday::Tue,
        2 => chrono::Weekday::Wed,
        3 => chrono::Weekday::Thu,
        4 => chrono::Weekday::Fri,
        5 => chrono::Weekday::Sat,
        6 => chrono::Weekday::Sun,
        _ => chrono::Weekday::Mon,
    })
}

/// Which kind of source feeds an [`InputPickerRow`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Column,
    Variable,
    Constant,
}

impl SourceKind {
    /// Returns the default [`SourceKind`] to display when no value is set yet
    /// for a parameter expecting `base_type` in `section`.
    pub fn default_for(base_type: BaseType, section: Section, has_columns: bool) -> Self {
        match (base_type, section) {
            (BaseType::Entity(_), _) => SourceKind::Variable,
            (BaseType::Scalar(_), Section::PerRow) if has_columns => SourceKind::Column,
            (BaseType::Scalar(_), _) => SourceKind::Constant,
        }
    }

    pub fn from_input(input: &ValueInput) -> Option<Self> {
        match input {
            ValueInput::Unset => None,
            ValueInput::Column { .. } => Some(SourceKind::Column),
            ValueInput::Variable(_) => Some(SourceKind::Variable),
            ValueInput::Constant(_) => Some(SourceKind::Constant),
        }
    }

    pub fn french_label(self) -> &'static str {
        match self {
            SourceKind::Column => "Colonne",
            SourceKind::Variable => "Variable",
            SourceKind::Constant => "Constante",
        }
    }
}

/// Returns the valid [`SourceKind`] choices for a parameter expecting
/// `base_type` in `section`.
///
/// - Entities can only be bound to an in-scope variable.
/// - Scalars in [`Section::BeforeLoop`] have no access to sheet columns.
/// - Scalars in [`Section::PerRow`] allow columns, variables, and constants.
pub fn allowed_source_kinds(base_type: BaseType, section: Section) -> Vec<SourceKind> {
    match (base_type, section) {
        (BaseType::Scalar(_), Section::PerRow) => {
            vec![
                SourceKind::Column,
                SourceKind::Variable,
                SourceKind::Constant,
            ]
        }
        (BaseType::Scalar(_), Section::BeforeLoop) => {
            vec![SourceKind::Variable, SourceKind::Constant]
        }
        (BaseType::Entity(_), _) => vec![SourceKind::Variable],
    }
}

fn effective_source_kinds(
    base_type: BaseType,
    section: Section,
    current: SourceKind,
) -> Vec<SourceKind> {
    let mut kinds = allowed_source_kinds(base_type, section);
    if !kinds.contains(&current) {
        kinds.push(current);
    }
    kinds
}

// ============================================================================
// ConstantEditor (all 8 ScalarTypes)
// ============================================================================

#[derive(Debug)]
pub struct ConstantEditor {
    value: ConstantValue,
}

#[derive(Debug)]
pub enum ConstantEditorInput {
    /// Programmatic update from the parent; does not emit [`ConstantEditorOutput::Changed`].
    SetValue(ConstantValue),

    TextChanged(String),
    IntChanged(i64),
    FloatChanged(f64),
    BoolChanged(bool),
    DateDayChanged(u32),
    DateMonthChanged(u32),
    DateYearChanged(i32),
    TimeHourChanged(u32),
    TimeMinuteChanged(u32),
    DurationChanged(u32),
    WeekdayChanged(u32),
}

#[derive(Debug)]
pub enum ConstantEditorOutput {
    Changed(ConstantValue),
}

impl ConstantEditor {
    fn scalar_type(&self) -> ScalarType {
        self.value.scalar_type()
    }

    fn text_value(&self) -> &str {
        match &self.value {
            ConstantValue::Text(s) => s.as_str(),
            _ => "",
        }
    }

    fn int_value(&self) -> i64 {
        match self.value {
            ConstantValue::Int(i) => i,
            _ => 0,
        }
    }

    fn float_value(&self) -> f64 {
        match self.value {
            ConstantValue::Float(x) => x,
            _ => 0.0,
        }
    }

    fn bool_value(&self) -> bool {
        match self.value {
            ConstantValue::Bool(b) => b,
            _ => false,
        }
    }

    fn date_parts(&self) -> (u32, u32, i32) {
        match self.value {
            ConstantValue::Date(d) => (d.day(), d.month(), d.year()),
            _ => (1, 9, 2026),
        }
    }

    fn time_parts(&self) -> (u32, u32) {
        match self.value {
            ConstantValue::Time(t) => (t.hour(), t.minute()),
            _ => (8, 0),
        }
    }

    fn duration_value(&self) -> u32 {
        match self.value {
            ConstantValue::Duration(m) => m.clamp(1, 1439),
            _ => 60,
        }
    }

    fn duration_hint(&self) -> String {
        format!(
            "({})",
            catalog::format_constant(&ConstantValue::Duration(self.duration_value()))
        )
    }

    fn weekday_index(&self) -> u32 {
        match self.value {
            ConstantValue::Weekday(w) => weekday_to_index(w),
            _ => 0,
        }
    }
}

#[relm4::component(pub)]
impl Component for ConstantEditor {
    type Init = ConstantValue;
    type Input = ConstantEditorInput;
    type Output = ConstantEditorOutput;
    type CommandOutput = ();

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Horizontal,
            set_spacing: 6,
            set_hexpand: true,
            set_valign: gtk::Align::Center,

            // Text
            #[name(text_entry)]
            gtk::Entry {
                set_hexpand: true,
                #[watch]
                set_visible: model.scalar_type() == ScalarType::Text,
                #[track(model.text_value() != text_entry.text().as_str())]
                #[block_signal(text_changed)]
                set_text: model.text_value(),
                connect_changed[sender] => move |entry| {
                    sender.input(ConstantEditorInput::TextChanged(entry.text().into()));
                } @text_changed,
            },

            // Int
            #[name(int_spin)]
            gtk::SpinButton {
                set_hexpand: true,
                set_range: (i32::MIN as f64, i32::MAX as f64),
                set_increments: (1.0, 10.0),
                set_digits: 0,
                set_numeric: true,
                set_snap_to_ticks: true,
                #[watch]
                set_visible: model.scalar_type() == ScalarType::Int,
                #[track(model.int_value() != int_spin.value().round() as i64)]
                #[block_signal(int_changed)]
                set_value: model.int_value() as f64,
                connect_value_changed[sender] => move |spin| {
                    sender.input(ConstantEditorInput::IntChanged(spin.value().round() as i64));
                } @int_changed,
            },

            // Float (2 digits)
            #[name(float_spin)]
            gtk::SpinButton {
                set_hexpand: true,
                set_range: (-1_000_000_000.0, 1_000_000_000.0),
                set_increments: (0.1, 1.0),
                set_digits: 2,
                set_numeric: true,
                #[watch]
                set_visible: model.scalar_type() == ScalarType::Float,
                #[track((model.float_value() - float_spin.value()).abs() > 1e-9)]
                #[block_signal(float_changed)]
                set_value: model.float_value(),
                connect_value_changed[sender] => move |spin| {
                    sender.input(ConstantEditorInput::FloatChanged(spin.value()));
                } @float_changed,
            },

            // Bool
            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 8,
                set_valign: gtk::Align::Center,
                #[watch]
                set_visible: model.scalar_type() == ScalarType::Bool,

                #[name(bool_switch)]
                gtk::Switch {
                    set_valign: gtk::Align::Center,
                    #[track(model.bool_value() != bool_switch.is_active())]
                    #[block_signal(bool_changed)]
                    set_active: model.bool_value(),
                    connect_active_notify[sender] => move |sw| {
                        sender.input(ConstantEditorInput::BoolChanged(sw.is_active()));
                    } @bool_changed,
                },
                gtk::Label {
                    #[watch]
                    set_label: if model.bool_value() { "Vrai" } else { "Faux" },
                },
            },

            // Date (JJ / MM / AAAA)
            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 4,
                set_valign: gtk::Align::Center,
                #[watch]
                set_visible: model.scalar_type() == ScalarType::Date,

                #[name(date_day_spin)]
                gtk::SpinButton {
                    set_width_chars: 2,
                    set_tooltip_text: Some("Jour (JJ)"),
                    set_increments: (1.0, 5.0),
                    set_digits: 0,
                    set_numeric: true,
                    set_snap_to_ticks: true,
                    #[track(
                        (days_in_month(model.date_parts().2, model.date_parts().1) as f64
                            - date_day_spin.adjustment().upper())
                        .abs()
                            > 0.5
                    )]
                    #[block_signal(date_day_changed)]
                    set_range: (
                        1.0,
                        days_in_month(model.date_parts().2, model.date_parts().1) as f64,
                    ),
                    #[track(model.date_parts().0 != date_day_spin.value().round() as u32)]
                    #[block_signal(date_day_changed)]
                    set_value: model.date_parts().0 as f64,
                    connect_value_changed[sender] => move |spin| {
                        sender.input(ConstantEditorInput::DateDayChanged(
                            spin.value().round() as u32,
                        ));
                    } @date_day_changed,
                },
                gtk::Label { set_label: "/" },
                #[name(date_month_spin)]
                gtk::SpinButton {
                    set_width_chars: 2,
                    set_tooltip_text: Some("Mois (MM)"),
                    set_range: (1.0, 12.0),
                    set_increments: (1.0, 3.0),
                    set_digits: 0,
                    set_numeric: true,
                    set_snap_to_ticks: true,
                    #[track(model.date_parts().1 != date_month_spin.value().round() as u32)]
                    #[block_signal(date_month_changed)]
                    set_value: model.date_parts().1 as f64,
                    connect_value_changed[sender] => move |spin| {
                        sender.input(ConstantEditorInput::DateMonthChanged(
                            spin.value().round() as u32,
                        ));
                    } @date_month_changed,
                },
                gtk::Label { set_label: "/" },
                #[name(date_year_spin)]
                gtk::SpinButton {
                    set_width_chars: 4,
                    set_tooltip_text: Some("Année (AAAA)"),
                    set_range: (1900.0, 2100.0),
                    set_increments: (1.0, 10.0),
                    set_digits: 0,
                    set_numeric: true,
                    set_snap_to_ticks: true,
                    #[track(model.date_parts().2 != date_year_spin.value().round() as i32)]
                    #[block_signal(date_year_changed)]
                    set_value: model.date_parts().2 as f64,
                    connect_value_changed[sender] => move |spin| {
                        sender.input(ConstantEditorInput::DateYearChanged(
                            spin.value().round() as i32,
                        ));
                    } @date_year_changed,
                },
            },

            // Time (HH h MM)
            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 4,
                set_valign: gtk::Align::Center,
                #[watch]
                set_visible: model.scalar_type() == ScalarType::Time,

                #[name(time_hour_spin)]
                gtk::SpinButton {
                    set_width_chars: 2,
                    set_tooltip_text: Some("Heures (0–23)"),
                    set_range: (0.0, 23.0),
                    set_increments: (1.0, 3.0),
                    set_digits: 0,
                    set_numeric: true,
                    set_snap_to_ticks: true,
                    #[track(model.time_parts().0 != time_hour_spin.value().round() as u32)]
                    #[block_signal(time_hour_changed)]
                    set_value: model.time_parts().0 as f64,
                    connect_value_changed[sender] => move |spin| {
                        sender.input(ConstantEditorInput::TimeHourChanged(
                            spin.value().round() as u32,
                        ));
                    } @time_hour_changed,
                },
                gtk::Label { set_label: "h" },
                #[name(time_min_spin)]
                gtk::SpinButton {
                    set_width_chars: 2,
                    set_tooltip_text: Some("Minutes (0–59)"),
                    set_range: (0.0, 59.0),
                    set_increments: (5.0, 15.0),
                    set_digits: 0,
                    set_numeric: true,
                    set_snap_to_ticks: false,
                    #[track(model.time_parts().1 != time_min_spin.value().round() as u32)]
                    #[block_signal(time_min_changed)]
                    set_value: model.time_parts().1 as f64,
                    connect_value_changed[sender] => move |spin| {
                        sender.input(ConstantEditorInput::TimeMinuteChanged(
                            spin.value().round() as u32,
                        ));
                    } @time_min_changed,
                },
            },

            // Duration (1..=1439 min + dimmed formatted hint when >= 60)
            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 6,
                set_valign: gtk::Align::Center,
                #[watch]
                set_visible: model.scalar_type() == ScalarType::Duration,

                #[name(duration_spin)]
                gtk::SpinButton {
                    set_width_chars: 4,
                    set_range: (1.0, 1439.0),
                    set_increments: (5.0, 15.0),
                    set_digits: 0,
                    set_numeric: true,
                    set_snap_to_ticks: false,
                    #[track(model.duration_value() != duration_spin.value().round() as u32)]
                    #[block_signal(duration_changed)]
                    set_value: model.duration_value() as f64,
                    connect_value_changed[sender] => move |spin| {
                        sender.input(ConstantEditorInput::DurationChanged(
                            spin.value().round() as u32,
                        ));
                    } @duration_changed,
                },
                gtk::Label { set_label: "min" },
                gtk::Label {
                    add_css_class: "dimmed",
                    #[watch]
                    set_visible: model.duration_value() >= 60,
                    #[watch]
                    set_label: &model.duration_hint(),
                },
            },

            // Weekday
            #[name(weekday_dropdown)]
            gtk::DropDown {
                set_hexpand: true,
                set_model: Some(&gtk::StringList::new(&WEEKDAY_LABELS)),
                #[watch]
                set_visible: model.scalar_type() == ScalarType::Weekday,
                #[track(model.weekday_index() != weekday_dropdown.selected())]
                #[block_signal(weekday_changed)]
                set_selected: model.weekday_index(),
                connect_selected_notify[sender] => move |dd| {
                    let selected = dd.selected();
                    if selected != gtk::INVALID_LIST_POSITION {
                        sender.input(ConstantEditorInput::WeekdayChanged(selected));
                    }
                } @weekday_changed,
            },
        }
    }

    fn init(
        init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let model = ConstantEditor { value: init };
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match msg {
            ConstantEditorInput::SetValue(new_val) => {
                self.value = new_val;
            }
            ConstantEditorInput::TextChanged(text) => {
                if self.value != ConstantValue::Text(text.clone()) {
                    self.value = ConstantValue::Text(text);
                    sender
                        .output(ConstantEditorOutput::Changed(self.value.clone()))
                        .unwrap();
                }
            }
            ConstantEditorInput::IntChanged(n) => {
                if self.value != ConstantValue::Int(n) {
                    self.value = ConstantValue::Int(n);
                    sender
                        .output(ConstantEditorOutput::Changed(self.value.clone()))
                        .unwrap();
                }
            }
            ConstantEditorInput::FloatChanged(x) => {
                let changed = match self.value {
                    ConstantValue::Float(cur) => (cur - x).abs() > 1e-9,
                    _ => true,
                };
                if changed {
                    self.value = ConstantValue::Float(x);
                    sender
                        .output(ConstantEditorOutput::Changed(self.value.clone()))
                        .unwrap();
                }
            }
            ConstantEditorInput::BoolChanged(b) => {
                if self.value != ConstantValue::Bool(b) {
                    self.value = ConstantValue::Bool(b);
                    sender
                        .output(ConstantEditorOutput::Changed(self.value.clone()))
                        .unwrap();
                }
            }
            ConstantEditorInput::DateDayChanged(day) => {
                let (_, month, year) = self.date_parts();
                let clamped = day.clamp(1, days_in_month(year, month));
                if let Some(date) = NaiveDate::from_ymd_opt(year, month, clamped)
                    && self.value != ConstantValue::Date(date)
                {
                    self.value = ConstantValue::Date(date);
                    sender
                        .output(ConstantEditorOutput::Changed(self.value.clone()))
                        .unwrap();
                }
            }
            ConstantEditorInput::DateMonthChanged(month) => {
                let (day, _, year) = self.date_parts();
                let month = month.clamp(1, 12);
                let clamped = day.clamp(1, days_in_month(year, month));
                if let Some(date) = NaiveDate::from_ymd_opt(year, month, clamped)
                    && self.value != ConstantValue::Date(date)
                {
                    self.value = ConstantValue::Date(date);
                    sender
                        .output(ConstantEditorOutput::Changed(self.value.clone()))
                        .unwrap();
                }
            }
            ConstantEditorInput::DateYearChanged(year) => {
                let (day, month, _) = self.date_parts();
                let year = year.clamp(1900, 2100);
                let clamped = day.clamp(1, days_in_month(year, month));
                if let Some(date) = NaiveDate::from_ymd_opt(year, month, clamped)
                    && self.value != ConstantValue::Date(date)
                {
                    self.value = ConstantValue::Date(date);
                    sender
                        .output(ConstantEditorOutput::Changed(self.value.clone()))
                        .unwrap();
                }
            }
            ConstantEditorInput::TimeHourChanged(hour) => {
                let (_, minute) = self.time_parts();
                if let Some(time) = NaiveTime::from_hms_opt(hour.min(23), minute.min(59), 0)
                    && self.value != ConstantValue::Time(time)
                {
                    self.value = ConstantValue::Time(time);
                    sender
                        .output(ConstantEditorOutput::Changed(self.value.clone()))
                        .unwrap();
                }
            }
            ConstantEditorInput::TimeMinuteChanged(minute) => {
                let (hour, _) = self.time_parts();
                if let Some(time) = NaiveTime::from_hms_opt(hour.min(23), minute.min(59), 0)
                    && self.value != ConstantValue::Time(time)
                {
                    self.value = ConstantValue::Time(time);
                    sender
                        .output(ConstantEditorOutput::Changed(self.value.clone()))
                        .unwrap();
                }
            }
            ConstantEditorInput::DurationChanged(mins) => {
                let mins = mins.clamp(1, 1439);
                if self.value != ConstantValue::Duration(mins) {
                    self.value = ConstantValue::Duration(mins);
                    sender
                        .output(ConstantEditorOutput::Changed(self.value.clone()))
                        .unwrap();
                }
            }
            ConstantEditorInput::WeekdayChanged(idx) => {
                let new_val = ConstantValue::Weekday(index_to_weekday(idx));
                if self.value != new_val {
                    self.value = new_val;
                    sender
                        .output(ConstantEditorOutput::Changed(self.value.clone()))
                        .unwrap();
                }
            }
        }
    }
}

// ============================================================================
// InputPickerRow (FactoryComponent)
// ============================================================================

#[derive(Clone, Debug)]
pub struct InputPickerData {
    pub label: String,
    pub base_type: BaseType,
    pub section: Section,
    pub value: ValueInput,
    pub available_vars: Vec<VarInfo>,
    pub sheet: Arc<Sheet>,
    pub columns: Arc<BTreeMap<PlanColId, LiveColumn>>,
    pub removable: bool,
    pub can_remove: bool,
    /// Whether `ValueType::List(_)` variables are offered in the variable
    /// dropdown. Set to `false` for 1-column `FullName` macro inputs.
    pub allow_list_vars: bool,
}

#[derive(Debug)]
pub struct InputPickerRow {
    index: DynamicIndex,
    data: InputPickerData,
    selected_kind: SourceKind,

    source_kinds: Vec<SourceKind>,
    source_model_dirty: bool,

    column_entries: Vec<(PlanColId, String)>,
    column_selected: u32,
    column_required: bool,
    column_model_dirty: bool,

    var_entries: Vec<(VarId, String)>,
    var_selected: u32,
    var_model_dirty: bool,

    constant_editor: Controller<ConstantEditor>,
}

#[derive(Debug)]
pub enum InputPickerInput {
    Update(InputPickerData),
    SourceKindSelected(u32),
    ColumnSelected(u32),
    ColumnRequiredToggled(bool),
    VariableSelected(u32),
    ConstantChanged(ConstantValue),
    RemoveClicked,
}

#[derive(Debug)]
pub enum InputPickerOutput {
    Changed(usize, ValueInput),
    Remove(usize),
}

impl InputPickerRow {
    fn source_model(&self) -> gtk::StringList {
        let labels: Vec<&str> = self.source_kinds.iter().map(|k| k.french_label()).collect();
        gtk::StringList::new(&labels)
    }

    fn selected_source_index(&self) -> u32 {
        self.source_kinds
            .iter()
            .position(|k| *k == self.selected_kind)
            .map(|i| i as u32)
            .unwrap_or(0)
    }

    fn column_model(&self) -> gtk::StringList {
        let labels: Vec<&str> = self
            .column_entries
            .iter()
            .map(|(_, label)| label.as_str())
            .collect();
        gtk::StringList::new(&labels)
    }

    fn var_model(&self) -> gtk::StringList {
        let labels: Vec<&str> = self
            .var_entries
            .iter()
            .map(|(_, label)| label.as_str())
            .collect();
        gtk::StringList::new(&labels)
    }

    fn empty_vars_hint(&self) -> String {
        if self.data.allow_list_vars {
            format!(
                "Aucune variable « {} » disponible",
                self.data.base_type.french_name()
            )
        } else {
            format!(
                "Aucune variable « ?{} » disponible",
                self.data.base_type.french_name()
            )
        }
    }

    fn build_column_entries(
        sheet: &Sheet,
        columns: &BTreeMap<PlanColId, LiveColumn>,
        value: &ValueInput,
    ) -> (Vec<(PlanColId, String)>, u32) {
        let mut entries: Vec<(PlanColId, String)> = sheet
            .column_ids()
            .filter_map(|col_id| {
                // Prefer the currently selected PlanColId when it is bound to
                // `col_id`, so we never duplicate a valid column entry.
                let plan_col_id = match value {
                    ValueInput::Column {
                        id: selected_id, ..
                    } if columns.get(selected_id) == Some(&LiveColumn::Bound(col_id)) => {
                        Some(*selected_id)
                    }
                    _ => columns.iter().find_map(|(pid, live)| match live {
                        LiveColumn::Bound(bound) if *bound == col_id => Some(*pid),
                        _ => None,
                    }),
                }?;
                Some((
                    plan_col_id,
                    catalog::format_plan_column_label(sheet, columns, plan_col_id),
                ))
            })
            .collect();

        if let ValueInput::Column {
            id: plan_col_id, ..
        } = value
            && !entries.iter().any(|(id, _)| id == plan_col_id)
        {
            entries.push((
                *plan_col_id,
                catalog::format_plan_column_label(sheet, columns, *plan_col_id),
            ));
        }

        let selected = match value {
            ValueInput::Column {
                id: plan_col_id, ..
            } => entries
                .iter()
                .position(|(id, _)| id == plan_col_id)
                .map(|i| i as u32)
                .unwrap_or(gtk::INVALID_LIST_POSITION),
            _ => {
                if entries.is_empty() {
                    gtk::INVALID_LIST_POSITION
                } else {
                    0
                }
            }
        };

        (entries, selected)
    }

    fn build_var_entries(
        available_vars: &[VarInfo],
        base_type: BaseType,
        allow_list_vars: bool,
        value: &ValueInput,
    ) -> (Vec<(VarId, String)>, u32) {
        let mut entries: Vec<(VarId, String)> = available_vars
            .iter()
            .filter(|v| {
                v.value_type.base_type() == base_type
                    && (allow_list_vars || v.value_type.is_option())
            })
            .map(|v| {
                let name = if v.name.trim().is_empty() {
                    format!("var#{}", v.id.get())
                } else {
                    v.name.trim().to_owned()
                };
                let label = format!("{} {name}", catalog::format_type_badge(v.value_type));
                (v.id, label)
            })
            .collect();

        if let ValueInput::Variable(var_id) = value
            && !entries.iter().any(|(id, _)| id == var_id)
        {
            let fallback = match available_vars.iter().find(|v| v.id == *var_id) {
                Some(v) => {
                    let name = if v.name.trim().is_empty() {
                        format!("var#{}", v.id.get())
                    } else {
                        v.name.trim().to_owned()
                    };
                    let reason = if v.value_type.base_type() == base_type
                        && !allow_list_vars
                        && v.value_type.is_list()
                    {
                        "liste non autorisée"
                    } else {
                        "type incompatible"
                    };
                    format!(
                        "{} {name} ({reason})",
                        catalog::format_type_badge(v.value_type)
                    )
                }
                None => format!("var#{} (introuvable)", var_id.get()),
            };
            entries.push((*var_id, fallback));
        }

        let selected = match value {
            ValueInput::Variable(var_id) => entries
                .iter()
                .position(|(id, _)| id == var_id)
                .map(|i| i as u32)
                .unwrap_or(gtk::INVALID_LIST_POSITION),
            _ => {
                if entries.is_empty() {
                    gtk::INVALID_LIST_POSITION
                } else {
                    (entries.len() - 1) as u32
                }
            }
        };

        (entries, selected)
    }

    fn rebuild_value_models(&mut self) {
        let (new_cols, new_col_sel) =
            Self::build_column_entries(&self.data.sheet, &self.data.columns, &self.data.value);
        if new_cols != self.column_entries {
            self.column_entries = new_cols;
            self.column_model_dirty = true;
        }
        self.column_selected = new_col_sel;

        let (new_vars, new_var_sel) = Self::build_var_entries(
            &self.data.available_vars,
            self.data.base_type,
            self.data.allow_list_vars,
            &self.data.value,
        );
        if new_vars != self.var_entries {
            self.var_entries = new_vars;
            self.var_model_dirty = true;
        }
        self.var_selected = new_var_sel;

        if let ValueInput::Constant(c) = &self.data.value {
            self.constant_editor
                .emit(ConstantEditorInput::SetValue(c.clone()));
        } else if let Some(scalar) = self.data.base_type.as_scalar() {
            self.constant_editor
                .emit(ConstantEditorInput::SetValue(ConstantValue::default_for(
                    scalar,
                )));
        }
    }

    fn rebuild_source_kinds(&mut self) {
        let new_sources =
            effective_source_kinds(self.data.base_type, self.data.section, self.selected_kind);
        if new_sources != self.source_kinds {
            self.source_kinds = new_sources;
            self.source_model_dirty = true;
        }
    }

    fn rebuild_models(&mut self) {
        self.rebuild_value_models();
        self.rebuild_source_kinds();
    }
}

#[relm4::factory(pub)]
impl FactoryComponent for InputPickerRow {
    type Init = InputPickerData;
    type Input = InputPickerInput;
    type Output = InputPickerOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Horizontal,
            set_spacing: 8,
            set_hexpand: true,
            set_valign: gtk::Align::Center,

            gtk::Label {
                set_width_chars: 16,
                set_xalign: 0.0,
                set_ellipsize: pango::EllipsizeMode::End,
                #[watch]
                set_label: &self.data.label,
                #[watch]
                set_tooltip_text: Some(&self.data.label),
            },

            #[name(source_dropdown)]
            gtk::DropDown {
                set_width_request: 135,
                #[watch]
                set_visible: self.source_kinds.len() > 1,
                #[track(self.source_model_dirty)]
                #[block_signal(source_changed)]
                set_model: Some(&self.source_model()),
                #[track(self.selected_source_index() != source_dropdown.selected() || self.source_model_dirty)]
                #[block_signal(source_changed)]
                set_selected: self.selected_source_index(),
                connect_selected_notify[sender] => move |dd| {
                    let selected = dd.selected();
                    if selected != gtk::INVALID_LIST_POSITION {
                        sender.input(InputPickerInput::SourceKindSelected(selected));
                    }
                } @source_changed,
            },

            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 6,
                set_hexpand: true,
                set_valign: gtk::Align::Center,

                #[name(column_dropdown)]
                gtk::DropDown {
                    set_hexpand: true,
                    #[watch]
                    set_visible: self.selected_kind == SourceKind::Column && !self.column_entries.is_empty(),
                    #[track(self.column_model_dirty)]
                    #[block_signal(col_changed)]
                    set_model: Some(&self.column_model()),
                    #[track(self.column_selected != column_dropdown.selected() || self.column_model_dirty)]
                    #[block_signal(col_changed)]
                    set_selected: self.column_selected,
                    connect_selected_notify[sender] => move |dd| {
                        let selected = dd.selected();
                        if selected != gtk::INVALID_LIST_POSITION {
                            sender.input(InputPickerInput::ColumnSelected(selected));
                        }
                    } @col_changed,
                },

                #[name(column_required_check)]
                gtk::CheckButton {
                    set_label: Some("Obligatoire"),
                    set_valign: gtk::Align::Center,
                    set_tooltip_text: Some(
                        "Arrêter l'import avec une erreur si cette colonne manque dans le fichier ; sinon avertir et l'ignorer.",
                    ),
                    #[watch]
                    set_visible: self.selected_kind == SourceKind::Column && !self.column_entries.is_empty(),
                    #[track(self.column_required != column_required_check.is_active())]
                    #[block_signal(col_required_toggled)]
                    set_active: self.column_required,
                    connect_toggled[sender] => move |cb| {
                        sender.input(InputPickerInput::ColumnRequiredToggled(cb.is_active()));
                    } @col_required_toggled,
                },

                gtk::Label {
                    add_css_class: "dimmed",
                    set_xalign: 0.0,
                    set_hexpand: true,
                    set_label: "Aucune colonne disponible",
                    #[watch]
                    set_visible: self.selected_kind == SourceKind::Column && self.column_entries.is_empty(),
                },

                #[name(var_dropdown)]
                gtk::DropDown {
                    set_hexpand: true,
                    #[watch]
                    set_visible: self.selected_kind == SourceKind::Variable && !self.var_entries.is_empty(),
                    #[track(self.var_model_dirty)]
                    #[block_signal(var_changed)]
                    set_model: Some(&self.var_model()),
                    #[track(self.var_selected != var_dropdown.selected() || self.var_model_dirty)]
                    #[block_signal(var_changed)]
                    set_selected: self.var_selected,
                    connect_selected_notify[sender] => move |dd| {
                        let selected = dd.selected();
                        if selected != gtk::INVALID_LIST_POSITION {
                            sender.input(InputPickerInput::VariableSelected(selected));
                        }
                    } @var_changed,
                },

                gtk::Label {
                    add_css_class: "dimmed",
                    set_xalign: 0.0,
                    set_hexpand: true,
                    set_ellipsize: pango::EllipsizeMode::End,
                    #[watch]
                    set_label: &self.empty_vars_hint(),
                    #[watch]
                    set_visible: self.selected_kind == SourceKind::Variable && self.var_entries.is_empty(),
                },

                #[local_ref]
                constant_widget -> gtk::Box {
                    set_hexpand: true,
                    #[watch]
                    set_visible: self.selected_kind == SourceKind::Constant,
                },
            },

            gtk::Button {
                add_css_class: "flat",
                set_icon_name: "edit-delete-symbolic",
                set_tooltip_text: Some("Supprimer cet élément"),
                #[watch]
                set_visible: self.data.removable,
                #[watch]
                set_sensitive: self.data.can_remove,
                connect_clicked[sender] => move |_| {
                    sender.input(InputPickerInput::RemoveClicked);
                },
            },
        }
    }

    fn init_model(data: Self::Init, index: &DynamicIndex, sender: FactorySender<Self>) -> Self {
        let initial_const = match &data.value {
            ValueInput::Constant(c) => c.clone(),
            _ => ConstantValue::default_for(data.base_type.as_scalar().unwrap_or(ScalarType::Text)),
        };

        let constant_editor =
            ConstantEditor::builder()
                .launch(initial_const)
                .forward(sender.input_sender(), |msg| match msg {
                    ConstantEditorOutput::Changed(val) => InputPickerInput::ConstantChanged(val),
                });

        let (column_entries, column_selected) =
            Self::build_column_entries(&data.sheet, &data.columns, &data.value);
        let (var_entries, var_selected) = Self::build_var_entries(
            &data.available_vars,
            data.base_type,
            data.allow_list_vars,
            &data.value,
        );
        let selected_kind = SourceKind::from_input(&data.value).unwrap_or_else(|| {
            SourceKind::default_for(data.base_type, data.section, !column_entries.is_empty())
        });
        let source_kinds = effective_source_kinds(data.base_type, data.section, selected_kind);
        let column_required = data.value.is_required_column();

        Self {
            index: index.clone(),
            data,
            selected_kind,
            source_kinds,
            source_model_dirty: true,
            column_entries,
            column_selected,
            column_required,
            column_model_dirty: true,
            var_entries,
            var_selected,
            var_model_dirty: true,
            constant_editor,
        }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let constant_widget = self.constant_editor.widget();
        let widgets = view_output!();
        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        self.source_model_dirty = false;
        self.column_model_dirty = false;
        self.var_model_dirty = false;

        match msg {
            InputPickerInput::Update(new_data) => {
                let keep_context = new_data.value == self.data.value
                    && new_data.base_type == self.data.base_type
                    && new_data.section == self.data.section
                    && new_data.allow_list_vars == self.data.allow_list_vars;
                self.data = new_data;
                self.column_required = self.data.value.is_required_column();
                self.rebuild_value_models();
                self.selected_kind = match SourceKind::from_input(&self.data.value) {
                    Some(kind) => kind,
                    None => {
                        let keep_empty_hint = keep_context
                            && ((self.selected_kind == SourceKind::Variable
                                && self.var_entries.is_empty())
                                || (self.selected_kind == SourceKind::Column
                                    && self.column_entries.is_empty()));
                        if keep_empty_hint {
                            self.selected_kind
                        } else {
                            SourceKind::default_for(
                                self.data.base_type,
                                self.data.section,
                                !self.column_entries.is_empty(),
                            )
                        }
                    }
                };
                self.rebuild_source_kinds();
            }
            InputPickerInput::SourceKindSelected(idx) => {
                let Some(&new_kind) = self.source_kinds.get(idx as usize) else {
                    return;
                };
                if new_kind == self.selected_kind {
                    return;
                }
                self.selected_kind = new_kind;
                self.column_required = false;
                let new_value = match new_kind {
                    SourceKind::Column => match self.column_entries.first() {
                        Some((col_id, _)) => {
                            self.column_selected = 0;
                            ValueInput::column(*col_id)
                        }
                        None => ValueInput::Unset,
                    },
                    SourceKind::Variable => match self.var_entries.last() {
                        Some((var_id, _)) => {
                            self.var_selected = (self.var_entries.len() - 1) as u32;
                            ValueInput::Variable(*var_id)
                        }
                        None => ValueInput::Unset,
                    },
                    SourceKind::Constant => {
                        let scalar = self.data.base_type.as_scalar().unwrap_or(ScalarType::Text);
                        ValueInput::Constant(ConstantValue::default_for(scalar))
                    }
                };
                let changed = new_value != self.data.value;
                self.data.value = new_value.clone();
                self.rebuild_models();
                if changed {
                    sender
                        .output_sender()
                        .send(InputPickerOutput::Changed(
                            self.index.current_index(),
                            new_value,
                        ))
                        .unwrap();
                }
            }
            InputPickerInput::ColumnSelected(idx) => {
                if self.selected_kind != SourceKind::Column {
                    return;
                }
                let Some((plan_col_id, _)) = self.column_entries.get(idx as usize) else {
                    return;
                };
                self.column_selected = idx;
                let new_value = ValueInput::Column {
                    id: *plan_col_id,
                    required: self.column_required,
                };
                if new_value != self.data.value {
                    self.data.value = new_value.clone();
                    let (new_cols, new_col_sel) = Self::build_column_entries(
                        &self.data.sheet,
                        &self.data.columns,
                        &self.data.value,
                    );
                    if new_cols != self.column_entries {
                        self.column_entries = new_cols;
                        self.column_model_dirty = true;
                    }
                    self.column_selected = new_col_sel;
                    sender
                        .output_sender()
                        .send(InputPickerOutput::Changed(
                            self.index.current_index(),
                            new_value,
                        ))
                        .unwrap();
                }
            }
            InputPickerInput::ColumnRequiredToggled(required) => {
                if self.selected_kind != SourceKind::Column {
                    return;
                }
                self.column_required = required;
                let Some((plan_col_id, _)) = self.column_entries.get(self.column_selected as usize)
                else {
                    return;
                };
                let new_value = ValueInput::Column {
                    id: *plan_col_id,
                    required,
                };
                if new_value != self.data.value {
                    self.data.value = new_value.clone();
                    sender
                        .output_sender()
                        .send(InputPickerOutput::Changed(
                            self.index.current_index(),
                            new_value,
                        ))
                        .unwrap();
                }
            }
            InputPickerInput::VariableSelected(idx) => {
                if self.selected_kind != SourceKind::Variable {
                    return;
                }
                let Some((var_id, _)) = self.var_entries.get(idx as usize) else {
                    return;
                };
                self.var_selected = idx;
                let new_value = ValueInput::Variable(*var_id);
                if new_value != self.data.value {
                    self.data.value = new_value.clone();
                    let (new_vars, new_var_sel) = Self::build_var_entries(
                        &self.data.available_vars,
                        self.data.base_type,
                        self.data.allow_list_vars,
                        &self.data.value,
                    );
                    if new_vars != self.var_entries {
                        self.var_entries = new_vars;
                        self.var_model_dirty = true;
                    }
                    self.var_selected = new_var_sel;
                    sender
                        .output_sender()
                        .send(InputPickerOutput::Changed(
                            self.index.current_index(),
                            new_value,
                        ))
                        .unwrap();
                }
            }
            InputPickerInput::ConstantChanged(constant) => {
                if self.selected_kind != SourceKind::Constant {
                    return;
                }
                let new_value = ValueInput::Constant(constant);
                if new_value != self.data.value {
                    self.data.value = new_value.clone();
                    sender
                        .output_sender()
                        .send(InputPickerOutput::Changed(
                            self.index.current_index(),
                            new_value,
                        ))
                        .unwrap();
                }
            }
            InputPickerInput::RemoveClicked => {
                sender
                    .output_sender()
                    .send(InputPickerOutput::Remove(self.index.current_index()))
                    .unwrap();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::import_assistant::model::EntityType;

    #[test]
    fn allowed_source_kinds_respects_base_type_and_section() {
        for scalar in ScalarType::ALL {
            assert_eq!(
                allowed_source_kinds(BaseType::Scalar(scalar), Section::PerRow),
                vec![
                    SourceKind::Column,
                    SourceKind::Variable,
                    SourceKind::Constant
                ]
            );
            assert_eq!(
                allowed_source_kinds(BaseType::Scalar(scalar), Section::BeforeLoop),
                vec![SourceKind::Variable, SourceKind::Constant]
            );
        }

        for entity in EntityType::ALL {
            assert_eq!(
                allowed_source_kinds(BaseType::Entity(entity), Section::PerRow),
                vec![SourceKind::Variable]
            );
            assert_eq!(
                allowed_source_kinds(BaseType::Entity(entity), Section::BeforeLoop),
                vec![SourceKind::Variable]
            );
        }

        // Legacy/unexpected Column in BeforeLoop is preserved in effective_source_kinds
        // so the user can switch away from it.
        assert_eq!(
            effective_source_kinds(
                BaseType::Scalar(ScalarType::Text),
                Section::BeforeLoop,
                SourceKind::Column,
            ),
            vec![
                SourceKind::Variable,
                SourceKind::Constant,
                SourceKind::Column
            ]
        );
    }

    #[test]
    fn source_kind_default_for_matches_type_section_and_columns() {
        for scalar in ScalarType::ALL {
            let bt = BaseType::Scalar(scalar);
            assert_eq!(
                SourceKind::default_for(bt, Section::PerRow, true),
                SourceKind::Column
            );
            assert_eq!(
                SourceKind::default_for(bt, Section::PerRow, false),
                SourceKind::Constant
            );
            assert_eq!(
                SourceKind::default_for(bt, Section::BeforeLoop, true),
                SourceKind::Constant
            );
            assert_eq!(
                SourceKind::default_for(bt, Section::BeforeLoop, false),
                SourceKind::Constant
            );
        }

        for entity in EntityType::ALL {
            let bt = BaseType::Entity(entity);
            for section in [Section::BeforeLoop, Section::PerRow] {
                for has_columns in [false, true] {
                    assert_eq!(
                        SourceKind::default_for(bt, section, has_columns),
                        SourceKind::Variable
                    );
                }
            }
        }
    }

    #[test]
    fn days_in_month_handles_regular_and_leap_years() {
        assert_eq!(days_in_month(2025, 1), 31);
        assert_eq!(days_in_month(2025, 2), 28);
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(days_in_month(1900, 2), 28);
        assert_eq!(days_in_month(2025, 4), 30);
        assert_eq!(days_in_month(2025, 12), 31);
    }

    #[test]
    fn weekday_index_round_trip() {
        let all = [
            chrono::Weekday::Mon,
            chrono::Weekday::Tue,
            chrono::Weekday::Wed,
            chrono::Weekday::Thu,
            chrono::Weekday::Fri,
            chrono::Weekday::Sat,
            chrono::Weekday::Sun,
        ];
        for (expected_idx, chrono_day) in all.into_iter().enumerate() {
            let day = Weekday(chrono_day);
            let idx = weekday_to_index(day);
            assert_eq!(idx, expected_idx as u32);
            assert_eq!(index_to_weekday(idx), day);
        }
    }

    #[test]
    fn build_column_entries_keeps_unresolved_and_absent_entries_selected() {
        use crate::editor::import_assistant::model::ColumnRef;
        use collomatique_sheets::ColId;

        let sheet = Sheet::new(
            vec![
                (ColId::new(0), Some("Élèves".into())),
                (ColId::new(1), Some("Option".into())),
                (ColId::new(2), Some("Option".into())),
            ],
            Vec::new(),
        )
        .unwrap();

        let columns = BTreeMap::from([
            (PlanColId::new(1), LiveColumn::Bound(ColId::new(0))),
            (PlanColId::new(2), LiveColumn::Bound(ColId::new(1))),
            (PlanColId::new(3), LiveColumn::Bound(ColId::new(2))),
            (PlanColId::new(4), LiveColumn::Bound(ColId::new(9))),
            (
                PlanColId::new(5),
                LiveColumn::Unresolved(ColumnRef::ByHeader(String::from("Classe"))),
            ),
            (
                PlanColId::new(6),
                LiveColumn::Unresolved(ColumnRef::ByHeader(String::from("Option"))),
            ),
            (
                PlanColId::new(7),
                LiveColumn::Unresolved(ColumnRef::ByIndex(5)),
            ),
        ]);

        // Valid bound column: only the 3 sheet columns appear, selected at index 0.
        let (entries, sel) = InputPickerRow::build_column_entries(
            &sheet,
            &columns,
            &ValueInput::column(PlanColId::new(1)),
        );
        assert_eq!(entries.len(), 3);
        assert_eq!(sel, 0);
        assert_eq!(
            entries[0],
            (PlanColId::new(1), String::from("Col. 1 — Élèves"))
        );

        // Required bound column resolves identically in the dropdown.
        assert_eq!(
            SourceKind::from_input(&ValueInput::required_column(PlanColId::new(1))),
            Some(SourceKind::Column)
        );
        let (entries, sel) = InputPickerRow::build_column_entries(
            &sheet,
            &columns,
            &ValueInput::required_column(PlanColId::new(1)),
        );
        assert_eq!(entries.len(), 3);
        assert_eq!(sel, 0);

        // Unresolved missing header: appended at end and kept selected (index 3, never 0).
        let (entries, sel) = InputPickerRow::build_column_entries(
            &sheet,
            &columns,
            &ValueInput::column(PlanColId::new(5)),
        );
        assert_eq!(entries.len(), 4);
        assert_eq!(sel, 3);
        assert_eq!(
            entries[3],
            (PlanColId::new(5), String::from("« Classe » (introuvable)"))
        );

        // Unresolved ambiguous header: appended with "(ambiguë)".
        let (entries, sel) = InputPickerRow::build_column_entries(
            &sheet,
            &columns,
            &ValueInput::column(PlanColId::new(6)),
        );
        assert_eq!(entries.len(), 4);
        assert_eq!(sel, 3);
        assert_eq!(
            entries[3],
            (PlanColId::new(6), String::from("« Option » (ambiguë)"))
        );

        // Unresolved ByIndex: appended with "Col. 6 (introuvable)".
        let (entries, sel) = InputPickerRow::build_column_entries(
            &sheet,
            &columns,
            &ValueInput::column(PlanColId::new(7)),
        );
        assert_eq!(entries.len(), 4);
        assert_eq!(sel, 3);
        assert_eq!(
            entries[3],
            (PlanColId::new(7), String::from("Col. 6 (introuvable)"))
        );

        // Absent bound column: appended with "Colonne absente (#10)".
        let (entries, sel) = InputPickerRow::build_column_entries(
            &sheet,
            &columns,
            &ValueInput::column(PlanColId::new(4)),
        );
        assert_eq!(entries.len(), 4);
        assert_eq!(sel, 3);
        assert_eq!(
            entries[3],
            (PlanColId::new(4), String::from("Colonne absente (#10)"))
        );

        // Unknown PlanColId: appended with "Colonne inconnue (#42)".
        let (entries, sel) = InputPickerRow::build_column_entries(
            &sheet,
            &columns,
            &ValueInput::column(PlanColId::new(42)),
        );
        assert_eq!(entries.len(), 4);
        assert_eq!(sel, 3);
        assert_eq!(
            entries[3],
            (PlanColId::new(42), String::from("Colonne inconnue (#42)"))
        );

        // Rebuilding after switching to a valid column drops the temporary error entry.
        let (entries, sel) = InputPickerRow::build_column_entries(
            &sheet,
            &columns,
            &ValueInput::column(PlanColId::new(2)),
        );
        assert_eq!(entries.len(), 3);
        assert_eq!(sel, 1);
    }

    #[test]
    fn build_var_entries_filters_list_vars_when_disallowed_and_keeps_loaded_list_selected() {
        use crate::editor::import_assistant::model::ValueType;

        let vars = vec![
            VarInfo {
                id: VarId::new(1),
                name: String::from("nom_complet"),
                value_type: ValueType::Option(BaseType::Scalar(ScalarType::Text)),
                section: Section::PerRow,
                step_index: 0,
            },
            VarInfo {
                id: VarId::new(2),
                name: String::from("noms_liste"),
                value_type: ValueType::List(BaseType::Scalar(ScalarType::Text)),
                section: Section::PerRow,
                step_index: 1,
            },
            VarInfo {
                id: VarId::new(3),
                name: String::from("eleve"),
                value_type: ValueType::Option(BaseType::Entity(EntityType::Student)),
                section: Section::PerRow,
                step_index: 2,
            },
        ];

        // allow_list_vars = true: both ?Texte and [Texte] appear.
        let (entries, sel) = InputPickerRow::build_var_entries(
            &vars,
            BaseType::Scalar(ScalarType::Text),
            true,
            &ValueInput::Unset,
        );
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, VarId::new(1));
        assert_eq!(entries[1].0, VarId::new(2));
        assert_eq!(sel, 1);

        // allow_list_vars = false with non-list value: only ?Texte appears.
        let (entries, sel) = InputPickerRow::build_var_entries(
            &vars,
            BaseType::Scalar(ScalarType::Text),
            false,
            &ValueInput::Unset,
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0],
            (VarId::new(1), String::from("?Texte nom_complet"))
        );
        assert_eq!(sel, 0);

        // allow_list_vars = false with loaded [Texte] variable: appended at the end and kept selected.
        let (entries, sel) = InputPickerRow::build_var_entries(
            &vars,
            BaseType::Scalar(ScalarType::Text),
            false,
            &ValueInput::Variable(VarId::new(2)),
        );
        assert_eq!(entries.len(), 2);
        assert_eq!(sel, 1);
        assert_eq!(
            entries[1],
            (
                VarId::new(2),
                String::from("[Texte] noms_liste (liste non autorisée)")
            )
        );

        // Switching to the valid ?Texte variable drops the temporary error entry.
        let (entries, sel) = InputPickerRow::build_var_entries(
            &vars,
            BaseType::Scalar(ScalarType::Text),
            false,
            &ValueInput::Variable(VarId::new(1)),
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(sel, 0);
    }
}
