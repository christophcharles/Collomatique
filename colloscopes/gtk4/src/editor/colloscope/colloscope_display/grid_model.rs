use std::collections::{BTreeMap, BTreeSet};

use relm4::gtk;

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::display_config::{self, DisplayConfig};
use collomatique_state_colloscopes::{
    IncompatViolation, PeriodId, SlotId, SubjectId, TeacherId, TextOrientation, WeekId,
};

/// sRGB color in 0..=255.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn from_color(color: display_config::Color) -> Self {
        Self {
            r: color.red,
            g: color.green,
            b: color.blue,
        }
    }

    pub fn to_rgba(self, alpha: f32) -> gtk::gdk::RGBA {
        gtk::gdk::RGBA::new(
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
            alpha,
        )
    }

    pub fn to_cairo(self) -> (f64, f64, f64) {
        (
            self.r as f64 / 255.0,
            self.g as f64 / 255.0,
            self.b as f64 / 255.0,
        )
    }

    /// WCAG 2.1 relative luminance in `[0.0, 1.0]`.
    pub fn relative_luminance(self) -> f64 {
        fn linearize(c: u8) -> f64 {
            let v = c as f64 / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linearize(self.r) + 0.7152 * linearize(self.g) + 0.0722 * linearize(self.b)
    }

    pub fn is_dark(self) -> bool {
        self.relative_luminance() < 0.28
    }

    /// Primary text color with guaranteed readability on `self`.
    pub fn contrasting_text(self) -> Rgb {
        if self.is_dark() {
            Rgb::new(248, 248, 250)
        } else {
            Rgb::new(28, 28, 32)
        }
    }

    /// Secondary/subdued text color with good readability on `self`.
    pub fn muted_text(self) -> Rgb {
        if self.is_dark() {
            Rgb::new(205, 205, 214)
        } else {
            Rgb::new(92, 92, 104)
        }
    }

    /// Linear blend between `self` (`alpha = 0`) and `other` (`alpha = 1`).
    pub fn blend(self, other: Rgb, alpha: f64) -> Rgb {
        let a = alpha.clamp(0.0, 1.0);
        let inv = 1.0 - a;
        Rgb {
            r: (self.r as f64 * inv + other.r as f64 * a).round() as u8,
            g: (self.g as f64 * inv + other.g as f64 * a).round() as u8,
            b: (self.b as f64 * inv + other.b as f64 * a).round() as u8,
        }
    }
}

/// Resolved color palette for the colloscope canvas.
///
/// Mirrors `DisplayConfig` directly so the GTK4 grid and the XLSX export stay
/// visually consistent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GridPalette {
    pub background: Rgb,
    pub stripe: Rgb,
    pub header_bg: Rgb,
    pub period_header_bg: Rgb,
    pub subject_gap_bg: Rgb,
    pub no_interrogation: Rgb,
    pub annotation: Option<Rgb>,
    pub week_colors: BTreeMap<WeekId, Rgb>,
    pub incompat_violation: Option<Rgb>,
    pub violation_marker: Rgb,
    pub border_light: Rgb,
    pub border_strong: Rgb,
    pub border_period: Rgb,
    pub accent: Rgb,
}

impl GridPalette {
    pub fn from_display_config(config: &DisplayConfig) -> Self {
        let palette = &config.palette;
        let background = Rgb::from_color(palette.background_color);
        let stripe = if palette.stripes_color_enabled {
            Rgb::from_color(palette.stripes_color)
        } else {
            background
        };

        let contrast_target = if background.is_dark() {
            Rgb::new(255, 255, 255)
        } else {
            Rgb::new(20, 24, 36)
        };

        let header_bg = background.blend(contrast_target, 0.045);
        let period_header_bg = background.blend(contrast_target, 0.085);
        let subject_gap_bg = background.blend(contrast_target, 0.06);
        let border_light = background.blend(contrast_target, 0.16);
        let border_strong = background.blend(contrast_target, 0.36);
        let border_period = background.blend(contrast_target, 0.55);

        let no_interrogation = Rgb::from_color(palette.no_interrogation_color);
        let annotation = palette
            .annotation_color_enabled
            .then(|| Rgb::from_color(palette.annotation_color));
        let week_colors = config
            .week_colors
            .iter()
            .map(|(week_id, &color)| (week_id, Rgb::from_color(color)))
            .collect();
        let incompat_violation = palette
            .incompat_violation_color_enabled
            .then(|| Rgb::from_color(palette.incompat_violation_color));

        Self {
            background,
            stripe,
            header_bg,
            period_header_bg,
            subject_gap_bg,
            no_interrogation,
            annotation,
            week_colors,
            incompat_violation,
            violation_marker: Rgb::new(204, 34, 34),
            border_light,
            border_strong,
            border_period,
            accent: Rgb::new(53, 132, 228),
        }
    }

    /// Resolve a week column's optional override color using the exact XLSX
    /// export priority: `week_colors[week_id]` > `!has_interrogations` > `has_annotation`.
    pub fn resolve_week_tint(
        &self,
        week_id: WeekId,
        has_interrogations: bool,
        has_annotation: bool,
    ) -> Option<Rgb> {
        if let Some(&color) = self.week_colors.get(&week_id) {
            return Some(color);
        }
        if !has_interrogations {
            return Some(self.no_interrogation);
        }
        if has_annotation && let Some(color) = self.annotation {
            return Some(color);
        }
        None
    }
}

/// Diagnostic / error highlight attached to a cell.
///
/// Currently populated for incompatibility violations and structured so future
/// constraint-blame highlighting can plug in directly without changing the
/// renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CellHighlight {
    pub fill: Rgb,
    pub corner_marker: Option<Rgb>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CellState {
    /// Whole week has `interrogations == false` (rendered with solid
    /// `no_interrogation` / forced week color across the column).
    NoInterrogationWeek,
    /// Week has interrogations, but a subject or slot week pattern disables
    /// this cell (rendered with diagonal hatching so the cause is distinct
    /// from a no-interrogation week).
    PatternUnavailable,
    /// Interrogation is possible, but no group list is associated to the
    /// `(period, subject)` pair yet.
    NoGroupList {
        text: String,
        incompat_violations: Option<String>,
    },
    /// Normal interactive cell.
    Editable {
        text: String,
        incompat_violations: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GridCell {
    pub slot_id: SlotId,
    pub week_id: WeekId,
    pub state: CellState,
    pub base_bg: Rgb,
    pub highlight: Option<CellHighlight>,
}

impl GridCell {
    pub fn is_clickable(&self) -> bool {
        matches!(self.state, CellState::Editable { .. })
    }

    pub fn text(&self) -> &str {
        match &self.state {
            CellState::Editable { text, .. } | CellState::NoGroupList { text, .. } => text,
            CellState::NoInterrogationWeek | CellState::PatternUnavailable => "",
        }
    }

    pub fn effective_bg(&self) -> Rgb {
        match &self.highlight {
            Some(hl) => hl.fill,
            None => self.base_bg,
        }
    }

    pub fn tooltip(&self, week: &WeekColumnModel) -> String {
        let mut parts: Vec<String> = Vec::new();

        if let Some(ann) = &week.annotation {
            parts.push(format!("Annotation : {ann}"));
        }

        match &self.state {
            CellState::NoInterrogationWeek => {
                parts.push("Semaine sans colle".to_string());
            }
            CellState::PatternUnavailable => {
                parts
                    .push("Créneau indisponible cette semaine (modèle de périodicité)".to_string());
            }
            CellState::NoGroupList {
                incompat_violations,
                ..
            } => {
                if let Some(v) = incompat_violations {
                    parts.push(v.clone());
                }
                parts.push("Aucune liste de groupes définie pour cette colle".to_string());
            }
            CellState::Editable {
                incompat_violations,
                ..
            } => {
                if let Some(v) = incompat_violations {
                    parts.push(v.clone());
                }
                parts.push("Modifier la colle".to_string());
            }
        }

        parts.join("\n\n")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PeriodHeaderModel {
    pub period_id: PeriodId,
    pub period_index: usize,
    pub first_col: usize,
    pub week_count: usize,
    pub active_week_count: usize,
    pub date_range: Option<String>,
    pub full_title: String,
    pub medium_title: String,
    pub short_title: String,
    pub compact_title: String,
}

pub(crate) fn format_period_duration(week_count: usize, active_week_count: usize) -> String {
    let week_word = if week_count <= 1 {
        "semaine"
    } else {
        "semaines"
    };
    if week_count == 0 || active_week_count == week_count {
        format!("{week_count} {week_word}")
    } else {
        format!("{week_count} {week_word} · {active_week_count} avec colles")
    }
}

impl PeriodHeaderModel {
    pub fn header_tooltip(&self) -> String {
        let mut lines = Vec::new();
        let title = match &self.date_range {
            Some(range) => format!("Période {} : {range}", self.period_index + 1),
            None => format!("Période {}", self.period_index + 1),
        };
        lines.push(title);
        lines.push(format_period_duration(
            self.week_count,
            self.active_week_count,
        ));
        lines.push("Cliquer pour gérer la période".to_string());
        lines.join("\n")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WeekColumnModel {
    pub period_id: PeriodId,
    pub week_id: WeekId,
    pub period_index: usize,
    pub week_in_period: usize,
    pub global_week_index: usize,
    pub is_period_start: bool,
    pub is_period_end: bool,
    pub has_interrogations: bool,
    pub number_label: String,
    pub date_label: Option<String>,
    pub date_tooltip: Option<String>,
    pub annotation: Option<String>,
    pub column_tint: Option<Rgb>,
    pub header_bg: Rgb,
}

impl WeekColumnModel {
    pub fn header_tooltip(&self) -> String {
        let mut lines = Vec::new();
        let title = match &self.date_tooltip {
            Some(range) => format!("Semaine {} : {range}", self.global_week_index + 1),
            None => format!("Semaine {}", self.global_week_index + 1),
        };
        lines.push(title);
        if !self.has_interrogations {
            lines.push("Semaine sans colle".to_string());
        }
        if let Some(ann) = &self.annotation {
            lines.push(format!("Annotation : {ann}"));
        }
        lines.push("Cliquer pour configurer la semaine".to_string());
        lines.join("\n")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SubjectBlockModel {
    pub subject_id: SubjectId,
    pub subject_name: String,
    pub first_row: usize,
    pub row_count: usize,
}

impl SubjectBlockModel {
    pub fn header_tooltip(&self) -> String {
        format!("{}\nCliquer pour gérer la matière", self.subject_name,)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EmptySubjectRowModel {
    pub subject_id: SubjectId,
    pub subject_name: String,
    pub subject_block_index: usize,
    pub has_eligible_teacher: bool,
    pub row_bg: Rgb,
}

impl EmptySubjectRowModel {
    pub fn body_hint(&self) -> &'static str {
        if self.has_eligible_teacher {
            "Cliquer pour ajouter un créneau"
        } else {
            "Associez d'abord un colleur à cette matière"
        }
    }

    pub fn tooltip(&self) -> String {
        format!(
            "Aucun créneau pour {}\n{}",
            self.subject_name,
            self.body_hint(),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SlotRowModel {
    pub slot_id: SlotId,
    pub subject_id: SubjectId,
    pub subject_name: String,
    pub subject_block_index: usize,
    pub is_subject_first: bool,
    pub is_subject_last: bool,
    pub teacher_name: String,
    pub slot_time: String,
    pub slot_details: Option<String>,
    pub orientation: TextOrientation,
    pub row_bg: Rgb,
    pub cells: Vec<GridCell>,
}

impl SlotRowModel {
    pub fn row_header_tooltip(&self) -> String {
        let mut lines = vec![format!(
            "{} : {} · {}",
            self.subject_name, self.teacher_name, self.slot_time,
        )];
        if let Some(details) = &self.slot_details {
            lines.push(details.clone());
        }
        lines.push("Cliquer pour configurer le créneau ou le colleur".to_string());
        lines.join("\n")
    }
}

pub(crate) fn format_slot_details(
    params: &Parameters,
    slot: &collomatique_state_colloscopes::slots::Slot,
) -> Option<String> {
    let mut detail_parts = Vec::new();
    if let Some(wp_id) = slot.week_pattern
        && let Some(pattern) = params.week_patterns.week_pattern_map.get(&wp_id)
    {
        detail_parts.push(pattern.name.clone());
    }
    if !slot.extra_info.is_empty() {
        detail_parts.push(slot.extra_info.clone());
    }
    if slot.cost != 0 {
        detail_parts.push(format!("coût : {}", slot.cost));
    }
    (!detail_parts.is_empty()).then(|| detail_parts.join(" · "))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GridRow {
    Slot(SlotRowModel),
    EmptySubjectPlaceholder(EmptySubjectRowModel),
}

impl GridRow {
    pub fn subject_block_index(&self) -> usize {
        match self {
            Self::Slot(row) => row.subject_block_index,
            Self::EmptySubjectPlaceholder(row) => row.subject_block_index,
        }
    }

    pub fn is_subject_first(&self) -> bool {
        match self {
            Self::Slot(row) => row.is_subject_first,
            Self::EmptySubjectPlaceholder(_) => true,
        }
    }

    pub fn is_subject_last(&self) -> bool {
        match self {
            Self::Slot(row) => row.is_subject_last,
            Self::EmptySubjectPlaceholder(_) => true,
        }
    }

    pub fn orientation(&self) -> TextOrientation {
        match self {
            Self::Slot(row) => row.orientation,
            Self::EmptySubjectPlaceholder(_) => TextOrientation::Horizontal,
        }
    }

    pub fn as_slot(&self) -> Option<&SlotRowModel> {
        match self {
            Self::Slot(row) => Some(row),
            Self::EmptySubjectPlaceholder(_) => None,
        }
    }

    pub fn as_placeholder(&self) -> Option<&EmptySubjectRowModel> {
        match self {
            Self::Slot(_) => None,
            Self::EmptySubjectPlaceholder(row) => Some(row),
        }
    }

    pub fn is_placeholder(&self) -> bool {
        matches!(self, Self::EmptySubjectPlaceholder(_))
    }
}

pub(crate) fn format_teachers_summary(total: usize, unassigned: usize) -> String {
    if total == 0 {
        return "Aucun colleur".to_string();
    }
    let word = if total == 1 { "colleur" } else { "colleurs" };
    if unassigned == 0 {
        format!("{total} {word}")
    } else {
        format!("{total} {word} · {unassigned} sans créneau")
    }
}

pub(crate) fn format_subjects_summary(total: usize, no_interrogation: usize) -> String {
    if total == 0 {
        return "Aucune matière".to_string();
    }
    let word = if total == 1 { "matière" } else { "matières" };
    if no_interrogation == 0 {
        format!("{total} {word}")
    } else {
        format!("{total} {word} · {no_interrogation} sans colle")
    }
}

/// A `(subject_block, period)` area whose slot cells have no associated group
/// list, displayed as a clickable hint in the colloscope grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NoGroupListRegion {
    pub subject_id: SubjectId,
    pub subject_name: String,
    pub subject_block_index: usize,
    pub period_id: PeriodId,
    pub period_index: usize,
    pub period_label: String,
    pub first_row: usize,
    pub row_count: usize,
    pub first_col: usize,
    pub col_count: usize,
    pub has_any_group_list: bool,
}

impl NoGroupListRegion {
    pub fn hint_text(&self) -> &'static str {
        if self.has_any_group_list {
            "Aucune liste associée · Cliquer pour associer"
        } else {
            "Aucune liste de groupes · Cliquer pour configurer"
        }
    }

    pub fn short_hint_text(&self) -> &'static str {
        if self.has_any_group_list {
            "Associer une liste"
        } else {
            "Aucune liste"
        }
    }

    pub fn tooltip(&self) -> String {
        format!(
            "{} · {}\n{}",
            self.subject_name,
            self.period_label,
            self.hint_text()
        )
    }

    pub fn contains_cell(&self, row: usize, col: usize) -> bool {
        row >= self.first_row
            && row < self.first_row + self.row_count
            && col >= self.first_col
            && col < self.first_col + self.col_count
    }
}

/// Complete view model for the colloscope canvas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GridModel {
    pub palette: GridPalette,
    pub periods: Vec<PeriodHeaderModel>,
    pub weeks: Vec<WeekColumnModel>,
    pub subject_blocks: Vec<SubjectBlockModel>,
    pub rows: Vec<GridRow>,
    pub no_group_list_regions: Vec<NoGroupListRegion>,
    pub has_week_dates: bool,
    pub has_annotations: bool,
    pub cell_violations: BTreeMap<(SlotId, WeekId), String>,
    pub total_teacher_count: usize,
    pub unassigned_teacher_count: usize,
    pub total_subject_count: usize,
    pub no_interrogation_subject_count: usize,
}

impl Default for GridModel {
    fn default() -> Self {
        Self {
            palette: GridPalette::from_display_config(&DisplayConfig::default()),
            periods: Vec::new(),
            weeks: Vec::new(),
            subject_blocks: Vec::new(),
            rows: Vec::new(),
            no_group_list_regions: Vec::new(),
            has_week_dates: false,
            has_annotations: false,
            cell_violations: BTreeMap::new(),
            total_teacher_count: 0,
            unassigned_teacher_count: 0,
            total_subject_count: 0,
            no_interrogation_subject_count: 0,
        }
    }
}

impl GridModel {
    pub fn from_document(
        params: &Parameters,
        colloscope: &Colloscope,
        display_config: &DisplayConfig,
    ) -> Self {
        let palette = GridPalette::from_display_config(display_config);

        let all_violations = colloscope.all_incompat_violations(params);
        let cell_violations: BTreeMap<(SlotId, WeekId), String> = all_violations
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(&key, v)| (key, format_incompat_violations(params, v)))
            .collect();

        let first_monday = params.periods.first_week.as_ref().map(|w| *w.monday());
        let has_week_dates = first_monday.is_some();

        let mut periods = Vec::new();
        let mut weeks = Vec::new();
        let mut global_week_index = 0usize;

        for (period_index, period_id) in params
            .periods
            .period_ids()
            .enumerate()
            .filter(|&(_, id)| params.weeks.week_count_for_period(id).unwrap_or(0) > 0)
        {
            let week_count = params.weeks.week_count_for_period(period_id).unwrap_or(0);
            let active_week_count = params
                .weeks
                .weeks_for_period(period_id)
                .map(|weeks| weeks.filter(|(_, w)| w.interrogations).count())
                .unwrap_or(0);
            let first_col = weeks.len();

            let (date_range, full_title, medium_title) = match first_monday {
                Some(monday) => {
                    let start = monday
                        .checked_add_days(chrono::Days::new(7 * global_week_index as u64))
                        .expect("valid start date");
                    let end = start
                        .checked_add_days(chrono::Days::new(7 * week_count as u64 - 1))
                        .expect("valid end date");
                    (
                        Some(format!(
                            "Du {} au {}",
                            start.format("%d/%m/%Y"),
                            end.format("%d/%m/%Y"),
                        )),
                        format!(
                            "Période {} du {} au {}",
                            period_index + 1,
                            start.format("%d/%m/%Y"),
                            end.format("%d/%m/%Y"),
                        ),
                        format!(
                            "Période {} ({} - {})",
                            period_index + 1,
                            start.format("%d/%m"),
                            end.format("%d/%m"),
                        ),
                    )
                }
                None => {
                    let title = format!("Période {}", period_index + 1);
                    (None, title.clone(), title)
                }
            };

            periods.push(PeriodHeaderModel {
                period_id,
                period_index,
                first_col,
                week_count,
                active_week_count,
                date_range,
                full_title,
                medium_title,
                short_title: format!("Période {}", period_index + 1),
                compact_title: format!("P{}", period_index + 1),
            });

            for week_in_period in 0..week_count {
                let week_id = params
                    .weeks
                    .week_id_at(period_id, week_in_period)
                    .expect("position within period is valid");
                let week = params
                    .weeks
                    .find_week(week_id)
                    .expect("week id from period exists");
                let annotation = week.annotation.as_ref().map(|a| a.to_string());
                let column_tint =
                    palette.resolve_week_tint(week_id, week.interrogations, annotation.is_some());
                let header_bg = column_tint.unwrap_or(palette.header_bg);

                let (date_label, date_tooltip) = match first_monday {
                    Some(monday) => {
                        let start = monday
                            .checked_add_days(chrono::Days::new(7 * global_week_index as u64))
                            .expect("valid week start");
                        let end = start
                            .checked_add_days(chrono::Days::new(6))
                            .expect("valid week end");
                        (
                            Some(start.format("%d/%m").to_string()),
                            Some(format!(
                                "Du {} au {}",
                                start.format("%d/%m/%Y"),
                                end.format("%d/%m/%Y"),
                            )),
                        )
                    }
                    None => (None, None),
                };

                weeks.push(WeekColumnModel {
                    period_id,
                    week_id,
                    period_index,
                    week_in_period,
                    global_week_index,
                    is_period_start: week_in_period == 0,
                    is_period_end: week_in_period + 1 == week_count,
                    has_interrogations: week.interrogations,
                    number_label: format!("S{}", global_week_index + 1),
                    date_label,
                    date_tooltip,
                    annotation,
                    column_tint,
                    header_bg,
                });

                global_week_index += 1;
            }
        }

        let has_annotations = weeks.iter().any(|w| w.annotation.is_some());

        let total_subject_count = params.subjects.ordered_subject_list.len();
        let no_interrogation_subject_count = params
            .subjects
            .ordered_subject_list
            .iter()
            .filter(|(_, subject)| subject.parameters.interrogation_parameters.is_none())
            .count();
        let subjects_with_teachers: BTreeSet<SubjectId> = params
            .teachers
            .teacher_map
            .values()
            .flat_map(|teacher| teacher.subjects.iter().copied())
            .collect();

        let mut subject_blocks = Vec::new();
        let mut rows = Vec::new();
        let mut stripe_index = 0usize;

        for (subject_id, subject) in params.subjects.ordered_subject_list.iter() {
            if subject.parameters.interrogation_parameters.is_none() {
                continue;
            }

            let subject_slots = params
                .slots
                .slots_vec_for_subject(subject_id)
                .unwrap_or_default();

            let subject_block_index = subject_blocks.len();
            let first_row = rows.len();

            if subject_slots.is_empty() {
                subject_blocks.push(SubjectBlockModel {
                    subject_id,
                    subject_name: subject.parameters.name.clone(),
                    first_row,
                    row_count: 1,
                });
                rows.push(GridRow::EmptySubjectPlaceholder(EmptySubjectRowModel {
                    subject_id,
                    subject_name: subject.parameters.name.clone(),
                    subject_block_index,
                    has_eligible_teacher: subjects_with_teachers.contains(&subject_id),
                    row_bg: palette.header_bg,
                }));
                continue;
            }

            let row_count = subject_slots.len();
            subject_blocks.push(SubjectBlockModel {
                subject_id,
                subject_name: subject.parameters.name.clone(),
                first_row,
                row_count,
            });

            for (slot_idx, (slot_id, slot)) in subject_slots.iter().enumerate() {
                let row_bg = if stripe_index.is_multiple_of(2) {
                    palette.stripe
                } else {
                    palette.background
                };
                stripe_index += 1;

                let teacher_desc = &params
                    .teachers
                    .teacher_map
                    .get(&slot.teacher_id)
                    .expect("Teacher ID should be valid")
                    .desc;
                let teacher_name = format!("{} {}", teacher_desc.firstname, teacher_desc.surname);
                let slot_time = slot.start_time.capitalize();
                let slot_details = format_slot_details(params, slot);
                let orientation = display_config.resolved_slot_orientation(*slot_id, subject);

                let mut cells = Vec::with_capacity(weeks.len());
                for week in &weeks {
                    let base_bg = week.column_tint.unwrap_or(row_bg);

                    let (state, highlight) = if !week.has_interrogations {
                        (CellState::NoInterrogationWeek, None)
                    } else if !params.is_interrogation_possible(*slot_id, week.week_id) {
                        (CellState::PatternUnavailable, None)
                    } else {
                        let group_list_id = params
                            .group_lists
                            .subjects_associations
                            .get(&(week.period_id, subject_id));
                        let has_group_list = group_list_id
                            .and_then(|id| params.group_lists.group_list_map.get(id))
                            .is_some();

                        let assigned = colloscope
                            .interrogation(*slot_id, week.week_id)
                            .cloned()
                            .unwrap_or_default();
                        let groups: Vec<String> = assigned
                            .iter()
                            .map(|num| match group_list_id {
                                Some(list_id) => collomatique_ui_text::rendering::render_group(
                                    &params.group_lists,
                                    *list_id,
                                    *num,
                                )
                                .expect(
                                    "a cell's groups are bounded by the list associated \
                                     at its coordinate",
                                ),
                                None => (*num + 1).to_string(),
                            })
                            .collect();
                        let text = groups.join(", ");
                        let incompat_violations =
                            cell_violations.get(&(*slot_id, week.week_id)).cloned();
                        let highlight = incompat_violations
                            .as_ref()
                            .and(palette.incompat_violation)
                            .map(|fill| CellHighlight {
                                fill,
                                corner_marker: Some(palette.violation_marker),
                            });

                        let state = if has_group_list {
                            CellState::Editable {
                                text,
                                incompat_violations,
                            }
                        } else {
                            CellState::NoGroupList {
                                text,
                                incompat_violations,
                            }
                        };
                        (state, highlight)
                    };

                    cells.push(GridCell {
                        slot_id: *slot_id,
                        week_id: week.week_id,
                        state,
                        base_bg,
                        highlight,
                    });
                }

                rows.push(GridRow::Slot(SlotRowModel {
                    slot_id: *slot_id,
                    subject_id,
                    subject_name: subject.parameters.name.clone(),
                    subject_block_index,
                    is_subject_first: slot_idx == 0,
                    is_subject_last: slot_idx + 1 == row_count,
                    teacher_name,
                    slot_time,
                    slot_details,
                    orientation,
                    row_bg,
                    cells,
                }));
            }
        }

        let assigned_teachers: BTreeSet<TeacherId> = params
            .slots
            .all_slots()
            .map(|(_, slot)| slot.teacher_id)
            .collect();
        let total_teacher_count = params.teachers.teacher_map.len();
        let unassigned_teacher_count = params
            .teachers
            .teacher_map
            .keys()
            .filter(|id| !assigned_teachers.contains(id))
            .count();

        let has_any_group_list = !params.group_lists.group_list_map.is_empty();
        let mut no_group_list_regions = Vec::new();
        for (block_idx, block) in subject_blocks.iter().enumerate() {
            if !rows
                .get(block.first_row)
                .is_some_and(|row| matches!(row, GridRow::Slot(_)))
            {
                continue;
            }
            for period in &periods {
                let has_no_group_list_cell = (block.first_row..block.first_row + block.row_count)
                    .any(|row_idx| {
                        rows.get(row_idx)
                            .and_then(GridRow::as_slot)
                            .is_some_and(|slot_row| {
                                (period.first_col..period.first_col + period.week_count).any(
                                    |col_idx| {
                                        slot_row.cells.get(col_idx).is_some_and(|c| {
                                            matches!(c.state, CellState::NoGroupList { .. })
                                        })
                                    },
                                )
                            })
                    });
                if has_no_group_list_cell {
                    no_group_list_regions.push(NoGroupListRegion {
                        subject_id: block.subject_id,
                        subject_name: block.subject_name.clone(),
                        subject_block_index: block_idx,
                        period_id: period.period_id,
                        period_index: period.period_index,
                        period_label: format!("Période {}", period.period_index + 1),
                        first_row: block.first_row,
                        row_count: block.row_count,
                        first_col: period.first_col,
                        col_count: period.week_count,
                        has_any_group_list,
                    });
                }
            }
        }

        Self {
            palette,
            periods,
            weeks,
            subject_blocks,
            rows,
            no_group_list_regions,
            has_week_dates,
            has_annotations,
            cell_violations,
            total_teacher_count,
            unassigned_teacher_count,
            total_subject_count,
            no_interrogation_subject_count,
        }
    }

    pub fn unassigned_teachers_label(&self) -> Option<String> {
        (self.unassigned_teacher_count > 0)
            .then(|| format!("{} sans créneau", self.unassigned_teacher_count))
    }

    pub fn teacher_corner_tooltip(&self) -> String {
        if self.total_teacher_count == 0 {
            return "Colleurs\nAucun colleur configuré\nCliquer pour ajouter un colleur"
                .to_string();
        }
        let summary =
            format_teachers_summary(self.total_teacher_count, self.unassigned_teacher_count);
        format!("Colleurs\n{summary}\nCliquer pour voir tous les colleurs")
    }

    pub fn no_interrogation_subjects_label(&self) -> Option<String> {
        (self.no_interrogation_subject_count > 0)
            .then(|| format!("{} sans colle", self.no_interrogation_subject_count))
    }

    pub fn subject_corner_tooltip(&self) -> String {
        if self.total_subject_count == 0 {
            return "Matières\nAucune matière configurée\nCliquer pour ajouter une matière"
                .to_string();
        }
        let summary = format_subjects_summary(
            self.total_subject_count,
            self.no_interrogation_subject_count,
        );
        format!("Matières\n{summary}\nCliquer pour voir toutes les matières")
    }

    pub fn find_period_idx(&self, period_id: PeriodId) -> Option<usize> {
        self.periods.iter().position(|p| p.period_id == period_id)
    }

    pub fn find_week_col(&self, week_id: WeekId) -> Option<usize> {
        self.weeks.iter().position(|w| w.week_id == week_id)
    }

    pub fn find_subject_block_idx(&self, subject_id: SubjectId) -> Option<usize> {
        self.subject_blocks
            .iter()
            .position(|b| b.subject_id == subject_id)
    }

    pub fn find_slot_row(&self, slot_id: SlotId) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| r.as_slot().is_some_and(|s| s.slot_id == slot_id))
    }

    pub fn find_cell_coords(&self, slot_id: SlotId, week_id: WeekId) -> Option<(usize, usize)> {
        let row = self.find_slot_row(slot_id)?;
        let col = self.find_week_col(week_id)?;
        Some((row, col))
    }

    pub fn find_no_group_list_region_at(&self, row: usize, col: usize) -> Option<usize> {
        self.no_group_list_regions
            .iter()
            .position(|r| r.contains_cell(row, col))
    }

    pub fn find_no_group_list_region_idx(
        &self,
        subject_id: SubjectId,
        period_id: PeriodId,
    ) -> Option<usize> {
        self.no_group_list_regions
            .iter()
            .position(|r| r.subject_id == subject_id && r.period_id == period_id)
    }
}

pub(crate) fn format_incompat_violations(
    params: &Parameters,
    violations: &[IncompatViolation],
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

#[cfg(test)]
mod tests {
    use super::*;
    use collomatique_state::AppState;
    use collomatique_state::traits::Manager;
    use collomatique_state_colloscopes::incompats::Incompatibility;
    use collomatique_state_colloscopes::students::Student;
    use collomatique_state_colloscopes::subjects::{Subject, SubjectParameters};
    use collomatique_state_colloscopes::{
        Data, IncompatId, IncompatLevel, IncompatOp, NewId, Op, PersonWithContact, StudentId,
        StudentOp, SubjectId, SubjectOp,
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
    fn palette_week_tint_priority_matches_xlsx() {
        use collomatique_state_colloscopes::ids::Id;

        let forced_week = unsafe { WeekId::new(1) };
        let other_week = unsafe { WeekId::new(2) };

        let mut config = DisplayConfig::default();
        config.week_colors.insert(
            forced_week,
            display_config::Color {
                red: 10,
                green: 20,
                blue: 30,
            },
        );
        let palette = GridPalette::from_display_config(&config);

        // 1. Explicit week color beats no_interrogation and generic annotation
        assert_eq!(
            palette.resolve_week_tint(forced_week, false, true),
            Some(Rgb::new(10, 20, 30))
        );
        assert_eq!(
            palette.resolve_week_tint(forced_week, true, false),
            Some(Rgb::new(10, 20, 30))
        );
        // 2. no_interrogation beats generic annotation
        assert_eq!(
            palette.resolve_week_tint(other_week, false, true),
            Some(palette.no_interrogation)
        );
        // 3. generic annotation applies when interrogations are active and enabled
        assert_eq!(
            palette.resolve_week_tint(other_week, true, true),
            palette.annotation
        );
        // 4. normal week has no override tint
        assert_eq!(palette.resolve_week_tint(other_week, true, false), None);

        // When annotation coloring is disabled, annotated weeks fall back to None
        config.palette.annotation_color_enabled = false;
        let palette_no_ann = GridPalette::from_display_config(&config);
        assert_eq!(palette_no_ann.annotation, None);
        assert_eq!(
            palette_no_ann.resolve_week_tint(other_week, true, true),
            None
        );
        // Explicit week color still wins even when annotation coloring is disabled
        assert_eq!(
            palette_no_ann.resolve_week_tint(forced_week, true, true),
            Some(Rgb::new(10, 20, 30))
        );
    }

    #[test]
    fn palette_disables_incompat_violation_color_when_disabled() {
        let mut config = DisplayConfig::default();
        config.palette.incompat_violation_color = display_config::Color {
            red: 200,
            green: 80,
            blue: 60,
        };
        config.palette.incompat_violation_color_enabled = true;
        let enabled_palette = GridPalette::from_display_config(&config);
        assert_eq!(
            enabled_palette.incompat_violation,
            Some(Rgb::new(200, 80, 60))
        );

        config.palette.incompat_violation_color_enabled = false;
        let disabled_palette = GridPalette::from_display_config(&config);
        assert_eq!(disabled_palette.incompat_violation, None);
    }

    #[test]
    fn grid_model_respects_incompat_violation_toggle_while_keeping_tooltip() {
        use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
        use collomatique_state_colloscopes::slots::Slot;
        use collomatique_state_colloscopes::subjects::{
            SubjectInterrogationParameters, SubjectPeriodicity,
        };
        use collomatique_state_colloscopes::teachers::Teacher;
        use collomatique_state_colloscopes::weeks::WeekDesc;
        use collomatique_state_colloscopes::{
            AssignmentOp, ColloscopeOp, DisplayConfigOp, GroupListOp, NonEmptyRangeInclusive,
            PeriodOp, SlotOp, TeacherOp, WeekOp,
        };
        use collomatique_time::{
            NonZeroMinutes, SlotStart, SlotWithDuration, Weekday, WholeMinuteTime,
        };

        let mut state = AppState::<Data, String>::new(Data::default());

        let period_id = match state
            .apply(Op::Period(PeriodOp::AddFront), make_desc())
            .unwrap()
        {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        };
        let week_id = match state
            .apply(
                Op::Week(WeekOp::AddFront(period_id, WeekDesc::default())),
                make_desc(),
            )
            .unwrap()
        {
            Some(NewId::WeekId(id)) => id,
            other => panic!("expected WeekId, got {other:?}"),
        };

        let subject = Subject {
            parameters: SubjectParameters {
                name: "Maths".into(),
                interrogation_parameters: Some(SubjectInterrogationParameters {
                    students_per_group: NonEmptyRangeInclusive::new(
                        NonZeroU32::new(1).unwrap()..=NonZeroU32::new(3).unwrap(),
                    )
                    .unwrap(),
                    groups_per_interrogation: NonEmptyRangeInclusive::new(
                        NonZeroU32::new(1).unwrap()..=NonZeroU32::new(1).unwrap(),
                    )
                    .unwrap(),
                    duration: NonZeroMinutes::new(60).unwrap(),
                    take_duration_into_account: true,
                    periodicity: SubjectPeriodicity::OnceForEveryBlockOfWeeks {
                        weeks_per_block: NonZeroU32::new(1).unwrap(),
                        minimum_week_separation: NonZeroU32::new(1).unwrap(),
                    },
                }),
            },
            ..Default::default()
        };
        let subject_id = match state
            .apply(Op::Subject(SubjectOp::AddAfter(None, subject)), make_desc())
            .unwrap()
        {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        };

        let teacher = Teacher {
            desc: PersonWithContact {
                firstname: "Alice".into(),
                surname: "Martin".into(),
                ..Default::default()
            },
            subjects: BTreeSet::from([subject_id]),
        };
        let teacher_id = match state
            .apply(Op::Teacher(TeacherOp::Add(teacher)), make_desc())
            .unwrap()
        {
            Some(NewId::TeacherId(id)) => id,
            other => panic!("expected TeacherId, got {other:?}"),
        };

        let slot_start = SlotStart {
            weekday: Weekday(chrono::Weekday::Mon),
            start_time: WholeMinuteTime::new(chrono::NaiveTime::from_hms_opt(14, 0, 0).unwrap())
                .unwrap(),
        };
        let slot_id = match state
            .apply(
                Op::Slot(SlotOp::AddAfter(
                    None,
                    Slot {
                        subject_id,
                        teacher_id,
                        start_time: slot_start.clone(),
                        extra_info: String::new(),
                        week_pattern: None,
                        cost: 0,
                    },
                )),
                make_desc(),
            )
            .unwrap()
        {
            Some(NewId::SlotId(id)) => id,
            other => panic!("expected SlotId, got {other:?}"),
        };

        let student_id = match state
            .apply(
                Op::Student(StudentOp::Add(Student {
                    desc: PersonWithContact {
                        firstname: "Bob".into(),
                        surname: "Dupont".into(),
                        ..Default::default()
                    },
                    excluded_periods: BTreeSet::new(),
                })),
                make_desc(),
            )
            .unwrap()
        {
            Some(NewId::StudentId(id)) => id,
            other => panic!("expected StudentId, got {other:?}"),
        };

        state
            .apply(
                Op::Assignment(AssignmentOp::SetRow(
                    period_id,
                    subject_id,
                    BTreeSet::from([student_id]),
                )),
                make_desc(),
            )
            .unwrap();

        let group_list = GroupList::from_params(GroupListParameters {
            name: "Groupes".into(),
            group_names: vec![None],
            ..GroupListParameters::default()
        });
        let group_list_id = match state
            .apply(Op::GroupList(GroupListOp::Add(group_list)), make_desc())
            .unwrap()
        {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };
        state
            .apply(
                Op::Colloscope(ColloscopeOp::SetGroupList(
                    group_list_id,
                    std::collections::BTreeMap::from([(student_id, 0)]),
                )),
                make_desc(),
            )
            .unwrap();
        state
            .apply(
                Op::GroupList(GroupListOp::AssignToSubject(
                    period_id,
                    subject_id,
                    Some(group_list_id),
                )),
                make_desc(),
            )
            .unwrap();

        state
            .apply(
                Op::Incompat(IncompatOp::Add(Incompatibility {
                    subject_id,
                    name: "Sport".into(),
                    slots: vec![
                        SlotWithDuration::new(slot_start, NonZeroMinutes::new(60).unwrap())
                            .unwrap(),
                    ],
                    minimum_free_slots: NonZeroU32::new(1).unwrap(),
                    week_pattern_id: None,
                    level: IncompatLevel::Hard,
                })),
                make_desc(),
            )
            .unwrap();

        state
            .apply(
                Op::Colloscope(ColloscopeOp::SetInterrogation(
                    slot_id,
                    week_id,
                    BTreeSet::from([0]),
                )),
                make_desc(),
            )
            .unwrap();

        // Enabled by default: cell has highlight, cell_violations, and tooltip text.
        let inner = state.get_data().get_inner_data();
        let model_enabled =
            GridModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);
        let cell_enabled = &model_enabled.rows[0]
            .as_slot()
            .expect("row 0 should be a slot")
            .cells[0];
        assert_eq!(
            cell_enabled.highlight,
            Some(CellHighlight {
                fill: Rgb::from_color(inner.display_config.palette.incompat_violation_color),
                corner_marker: Some(model_enabled.palette.violation_marker),
            })
        );
        assert!(
            model_enabled
                .cell_violations
                .contains_key(&(slot_id, week_id))
        );
        assert!(
            cell_enabled
                .tooltip(&model_enabled.weeks[0])
                .contains("Incompatibilité violée")
        );

        // Disabled: highlight disappears, while cell_violations and tooltip stay intact.
        let mut disabled_palette = inner.display_config.palette.clone();
        disabled_palette.incompat_violation_color_enabled = false;
        state
            .apply(
                Op::DisplayConfig(DisplayConfigOp::UpdatePalette(disabled_palette)),
                make_desc(),
            )
            .unwrap();
        let inner = state.get_data().get_inner_data();
        let model_disabled =
            GridModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);
        let cell_disabled = &model_disabled.rows[0]
            .as_slot()
            .expect("row 0 should be a slot")
            .cells[0];
        assert_eq!(cell_disabled.highlight, None);
        assert_eq!(cell_disabled.effective_bg(), cell_disabled.base_bg);
        assert!(
            model_disabled
                .cell_violations
                .contains_key(&(slot_id, week_id))
        );
        assert!(
            cell_disabled
                .tooltip(&model_disabled.weeks[0])
                .contains("Incompatibilité violée")
        );
    }

    #[test]
    fn rgb_contrast_picks_light_text_on_dark_and_dark_text_on_light() {
        assert!(!Rgb::new(255, 255, 255).is_dark());
        assert!(!Rgb::new(255, 255, 0).is_dark());
        assert!(Rgb::new(20, 20, 30).is_dark());
        assert!(Rgb::new(40, 60, 120).is_dark());
        assert_ne!(
            Rgb::new(255, 255, 255).contrasting_text(),
            Rgb::new(20, 20, 30).contrasting_text()
        );
    }

    #[test]
    fn slot_orientation_uses_subject_default_and_respects_overrides() {
        use collomatique_state_colloscopes::slots::Slot;
        use collomatique_state_colloscopes::subjects::{
            SubjectInterrogationParameters, SubjectPeriodicity,
        };
        use collomatique_state_colloscopes::teachers::Teacher;
        use collomatique_state_colloscopes::{
            DisplayConfigOp, NonEmptyRangeInclusive, SlotOp, TeacherOp,
        };
        use collomatique_time::{NonZeroMinutes, SlotStart, Weekday, WholeMinuteTime};

        let mut state = AppState::<Data, String>::new(Data::default());

        let single_subject = Subject {
            parameters: SubjectParameters {
                name: "Maths".into(),
                interrogation_parameters: Some(SubjectInterrogationParameters {
                    students_per_group: NonEmptyRangeInclusive::new(
                        NonZeroU32::new(2).unwrap()..=NonZeroU32::new(3).unwrap(),
                    )
                    .unwrap(),
                    groups_per_interrogation: NonEmptyRangeInclusive::new(
                        NonZeroU32::new(1).unwrap()..=NonZeroU32::new(1).unwrap(),
                    )
                    .unwrap(),
                    duration: NonZeroMinutes::new(60).unwrap(),
                    take_duration_into_account: true,
                    periodicity: SubjectPeriodicity::OnceForEveryBlockOfWeeks {
                        weeks_per_block: NonZeroU32::new(1).unwrap(),
                        minimum_week_separation: NonZeroU32::new(1).unwrap(),
                    },
                }),
            },
            ..Default::default()
        };
        let single_subject_id = match state
            .apply(
                Op::Subject(SubjectOp::AddAfter(None, single_subject)),
                make_desc(),
            )
            .unwrap()
        {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        };

        let multi_subject = Subject {
            parameters: SubjectParameters {
                name: "Physique".into(),
                interrogation_parameters: Some(SubjectInterrogationParameters {
                    students_per_group: NonEmptyRangeInclusive::new(
                        NonZeroU32::new(2).unwrap()..=NonZeroU32::new(3).unwrap(),
                    )
                    .unwrap(),
                    groups_per_interrogation: NonEmptyRangeInclusive::new(
                        NonZeroU32::new(1).unwrap()..=NonZeroU32::new(3).unwrap(),
                    )
                    .unwrap(),
                    duration: NonZeroMinutes::new(60).unwrap(),
                    take_duration_into_account: true,
                    periodicity: SubjectPeriodicity::OnceForEveryBlockOfWeeks {
                        weeks_per_block: NonZeroU32::new(1).unwrap(),
                        minimum_week_separation: NonZeroU32::new(1).unwrap(),
                    },
                }),
            },
            ..Default::default()
        };
        let multi_subject_id = match state
            .apply(
                Op::Subject(SubjectOp::AddAfter(Some(single_subject_id), multi_subject)),
                make_desc(),
            )
            .unwrap()
        {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        };

        let teacher = Teacher {
            desc: PersonWithContact {
                firstname: "Alice".into(),
                surname: "Martin".into(),
                ..Default::default()
            },
            subjects: BTreeSet::from([single_subject_id, multi_subject_id]),
        };
        let teacher_id = match state
            .apply(Op::Teacher(TeacherOp::Add(teacher)), make_desc())
            .unwrap()
        {
            Some(NewId::TeacherId(id)) => id,
            other => panic!("expected TeacherId, got {other:?}"),
        };

        let make_start = |hour: u32| SlotStart {
            weekday: Weekday(chrono::Weekday::Mon),
            start_time: WholeMinuteTime::new(chrono::NaiveTime::from_hms_opt(hour, 0, 0).unwrap())
                .unwrap(),
        };

        let single_default_slot = match state
            .apply(
                Op::Slot(SlotOp::AddAfter(
                    None,
                    Slot {
                        subject_id: single_subject_id,
                        teacher_id,
                        start_time: make_start(14),
                        extra_info: String::new(),
                        week_pattern: None,
                        cost: 0,
                    },
                )),
                make_desc(),
            )
            .unwrap()
        {
            Some(NewId::SlotId(id)) => id,
            other => panic!("expected SlotId, got {other:?}"),
        };

        let single_overridden_slot = match state
            .apply(
                Op::Slot(SlotOp::AddAfter(
                    Some(single_default_slot),
                    Slot {
                        subject_id: single_subject_id,
                        teacher_id,
                        start_time: make_start(15),
                        extra_info: String::new(),
                        week_pattern: None,
                        cost: 0,
                    },
                )),
                make_desc(),
            )
            .unwrap()
        {
            Some(NewId::SlotId(id)) => id,
            other => panic!("expected SlotId, got {other:?}"),
        };

        let multi_default_slot = match state
            .apply(
                Op::Slot(SlotOp::AddAfter(
                    None,
                    Slot {
                        subject_id: multi_subject_id,
                        teacher_id,
                        start_time: make_start(16),
                        extra_info: String::new(),
                        week_pattern: None,
                        cost: 0,
                    },
                )),
                make_desc(),
            )
            .unwrap()
        {
            Some(NewId::SlotId(id)) => id,
            other => panic!("expected SlotId, got {other:?}"),
        };

        let multi_overridden_slot = match state
            .apply(
                Op::Slot(SlotOp::AddAfter(
                    Some(multi_default_slot),
                    Slot {
                        subject_id: multi_subject_id,
                        teacher_id,
                        start_time: make_start(17),
                        extra_info: String::new(),
                        week_pattern: None,
                        cost: 0,
                    },
                )),
                make_desc(),
            )
            .unwrap()
        {
            Some(NewId::SlotId(id)) => id,
            other => panic!("expected SlotId, got {other:?}"),
        };

        state
            .apply(
                Op::DisplayConfig(DisplayConfigOp::SetSlotOrientation(
                    single_overridden_slot,
                    Some(TextOrientation::Vertical),
                )),
                make_desc(),
            )
            .unwrap();
        state
            .apply(
                Op::DisplayConfig(DisplayConfigOp::SetSlotOrientation(
                    multi_overridden_slot,
                    Some(TextOrientation::Horizontal),
                )),
                make_desc(),
            )
            .unwrap();

        let inner = state.get_data().get_inner_data();
        let model =
            GridModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);

        let orientation_of = |slot_id: SlotId| {
            model
                .rows
                .iter()
                .filter_map(|r| r.as_slot())
                .find(|r| r.slot_id == slot_id)
                .expect("slot row should exist")
                .orientation
        };

        // Defaults: Horizontal for max=1, Vertical for max>1
        assert_eq!(
            orientation_of(single_default_slot),
            TextOrientation::Horizontal
        );
        assert_eq!(
            orientation_of(multi_default_slot),
            TextOrientation::Vertical
        );

        // Explicit overrides win over defaults
        assert_eq!(
            orientation_of(single_overridden_slot),
            TextOrientation::Vertical
        );
        assert_eq!(
            orientation_of(multi_overridden_slot),
            TextOrientation::Horizontal
        );
    }

    #[test]
    fn week_header_tooltip_covers_dates_status_and_annotation() {
        use collomatique_state_colloscopes::ids::Id;

        let make_week = |global_week_index: usize,
                         has_interrogations: bool,
                         date_tooltip: Option<&str>,
                         annotation: Option<&str>| WeekColumnModel {
            period_id: unsafe { PeriodId::new(1) },
            week_id: unsafe { WeekId::new(global_week_index as u64 + 1) },
            period_index: 0,
            week_in_period: global_week_index,
            global_week_index,
            is_period_start: global_week_index == 0,
            is_period_end: false,
            has_interrogations,
            number_label: format!("S{}", global_week_index + 1),
            date_label: date_tooltip.map(|_| "01/09".to_string()),
            date_tooltip: date_tooltip.map(str::to_string),
            annotation: annotation.map(str::to_string),
            column_tint: None,
            header_bg: Rgb::new(255, 255, 255),
        };

        let normal_no_date = make_week(0, true, None, None);
        assert_eq!(
            normal_no_date.header_tooltip(),
            "Semaine 1\nCliquer pour configurer la semaine"
        );

        let normal_with_date = make_week(1, true, Some("Du 08/09/2025 au 14/09/2025"), None);
        assert_eq!(
            normal_with_date.header_tooltip(),
            "Semaine 2 : Du 08/09/2025 au 14/09/2025\nCliquer pour configurer la semaine"
        );

        let inactive_week = make_week(2, false, None, None);
        assert_eq!(
            inactive_week.header_tooltip(),
            "Semaine 3\nSemaine sans colle\nCliquer pour configurer la semaine"
        );

        let annotated_week = make_week(3, true, None, Some("DS de maths"));
        assert_eq!(
            annotated_week.header_tooltip(),
            "Semaine 4\nAnnotation : DS de maths\nCliquer pour configurer la semaine"
        );

        let inactive_annotated_with_date = make_week(
            4,
            false,
            Some("Du 29/09/2025 au 05/10/2025"),
            Some("Vacances"),
        );
        assert_eq!(
            inactive_annotated_with_date.header_tooltip(),
            "Semaine 5 : Du 29/09/2025 au 05/10/2025\nSemaine sans colle\nAnnotation : Vacances\nCliquer pour configurer la semaine"
        );
    }

    #[test]
    fn period_header_tooltip_and_duration_summary_format_all_cases() {
        use collomatique_state_colloscopes::ids::Id;

        assert_eq!(format_period_duration(0, 0), "0 semaine");
        assert_eq!(format_period_duration(1, 1), "1 semaine");
        assert_eq!(format_period_duration(1, 0), "1 semaine · 0 avec colles");
        assert_eq!(format_period_duration(4, 4), "4 semaines");
        assert_eq!(format_period_duration(4, 3), "4 semaines · 3 avec colles");
        assert_eq!(format_period_duration(4, 0), "4 semaines · 0 avec colles");

        let make_period = |period_index: usize,
                           week_count: usize,
                           active_week_count: usize,
                           date_range: Option<&str>| PeriodHeaderModel {
            period_id: unsafe { PeriodId::new(period_index as u64 + 1) },
            period_index,
            first_col: 0,
            week_count,
            active_week_count,
            date_range: date_range.map(str::to_string),
            full_title: format!("Période {}", period_index + 1),
            medium_title: format!("Période {}", period_index + 1),
            short_title: format!("Période {}", period_index + 1),
            compact_title: format!("P{}", period_index + 1),
        };

        let single_no_date = make_period(0, 1, 1, None);
        assert_eq!(
            single_no_date.header_tooltip(),
            "Période 1\n1 semaine\nCliquer pour gérer la période"
        );

        let multi_partial_with_date = make_period(1, 5, 3, Some("Du 08/09/2025 au 12/10/2025"));
        assert_eq!(
            multi_partial_with_date.header_tooltip(),
            "Période 2 : Du 08/09/2025 au 12/10/2025\n5 semaines · 3 avec colles\nCliquer pour gérer la période"
        );

        let all_inactive_no_date = make_period(2, 2, 0, None);
        assert_eq!(
            all_inactive_no_date.header_tooltip(),
            "Période 3\n2 semaines · 0 avec colles\nCliquer pour gérer la période"
        );
    }

    #[test]
    fn from_document_populates_period_active_weeks_date_range_and_true_index() {
        use collomatique_state_colloscopes::weeks::WeekDesc;
        use collomatique_state_colloscopes::{PeriodOp, WeekOp};
        use collomatique_time::WeekStart;

        let mut state = AppState::<Data, String>::new(Data::default());

        let first_week = WeekStart::new(chrono::NaiveDate::from_ymd_opt(2025, 9, 1).unwrap())
            .expect("2025-09-01 is a Monday");
        state
            .apply(
                Op::Period(PeriodOp::ChangeStartDate(Some(first_week))),
                make_desc(),
            )
            .unwrap();

        // Period 0: empty (0 weeks) — omitted from visible periods, but shifts true period_index.
        let p0 = match state
            .apply(Op::Period(PeriodOp::AddFront), make_desc())
            .unwrap()
        {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        };
        // Period 1: 3 weeks (2 active, 1 inactive).
        let p1 = match state
            .apply(Op::Period(PeriodOp::AddAfter(p0)), make_desc())
            .unwrap()
        {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        };
        let p1_w1 = match state
            .apply(
                Op::Week(WeekOp::AddFront(
                    p1,
                    WeekDesc {
                        interrogations: true,
                        annotation: None,
                    },
                )),
                make_desc(),
            )
            .unwrap()
        {
            Some(NewId::WeekId(id)) => id,
            other => panic!("expected WeekId, got {other:?}"),
        };
        let p1_w2 = match state
            .apply(
                Op::Week(WeekOp::AddAfter(
                    p1_w1,
                    WeekDesc {
                        interrogations: false,
                        annotation: None,
                    },
                )),
                make_desc(),
            )
            .unwrap()
        {
            Some(NewId::WeekId(id)) => id,
            other => panic!("expected WeekId, got {other:?}"),
        };
        state
            .apply(
                Op::Week(WeekOp::AddAfter(
                    p1_w2,
                    WeekDesc {
                        interrogations: true,
                        annotation: None,
                    },
                )),
                make_desc(),
            )
            .unwrap();

        // Period 2: 2 weeks (both active).
        let p2 = match state
            .apply(Op::Period(PeriodOp::AddAfter(p1)), make_desc())
            .unwrap()
        {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        };
        let p2_w1 = match state
            .apply(
                Op::Week(WeekOp::AddFront(
                    p2,
                    WeekDesc {
                        interrogations: true,
                        annotation: None,
                    },
                )),
                make_desc(),
            )
            .unwrap()
        {
            Some(NewId::WeekId(id)) => id,
            other => panic!("expected WeekId, got {other:?}"),
        };
        state
            .apply(
                Op::Week(WeekOp::AddAfter(
                    p2_w1,
                    WeekDesc {
                        interrogations: true,
                        annotation: None,
                    },
                )),
                make_desc(),
            )
            .unwrap();

        let inner = state.get_data().get_inner_data();
        let model =
            GridModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);

        assert_eq!(model.periods.len(), 2);
        assert_eq!(model.find_period_idx(p0), None);
        assert_eq!(model.find_period_idx(p1), Some(0));
        assert_eq!(model.find_period_idx(p2), Some(1));

        let m1 = &model.periods[0];
        assert_eq!(m1.period_id, p1);
        assert_eq!(m1.period_index, 1);
        assert_eq!(m1.week_count, 3);
        assert_eq!(m1.active_week_count, 2);
        assert_eq!(m1.short_title, "Période 2");
        assert_eq!(m1.compact_title, "P2");
        assert_eq!(
            m1.date_range.as_deref(),
            Some("Du 01/09/2025 au 21/09/2025")
        );

        let m2 = &model.periods[1];
        assert_eq!(m2.period_id, p2);
        assert_eq!(m2.period_index, 2);
        assert_eq!(m2.week_count, 2);
        assert_eq!(m2.active_week_count, 2);
        assert_eq!(m2.short_title, "Période 3");
        assert_eq!(m2.compact_title, "P3");
        assert_eq!(
            m2.date_range.as_deref(),
            Some("Du 22/09/2025 au 05/10/2025")
        );

        // Clearing first_week clears date_range while keeping period_index and active_week_count.
        state
            .apply(Op::Period(PeriodOp::ChangeStartDate(None)), make_desc())
            .unwrap();
        let inner = state.get_data().get_inner_data();
        let model_no_dates =
            GridModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);
        assert_eq!(model_no_dates.periods[0].date_range, None);
        assert_eq!(model_no_dates.periods[0].period_index, 1);
        assert_eq!(model_no_dates.periods[0].active_week_count, 2);
        assert_eq!(model_no_dates.periods[1].date_range, None);
        assert_eq!(model_no_dates.periods[1].period_index, 2);
    }

    #[test]
    fn unassigned_teacher_count_and_corner_tooltip() {
        use collomatique_state_colloscopes::slots::Slot;
        use collomatique_state_colloscopes::subjects::{
            SubjectInterrogationParameters, SubjectPeriodicity,
        };
        use collomatique_state_colloscopes::teachers::Teacher;
        use collomatique_state_colloscopes::{NonEmptyRangeInclusive, SlotOp, TeacherOp};
        use collomatique_time::{NonZeroMinutes, SlotStart, Weekday, WholeMinuteTime};

        assert_eq!(format_teachers_summary(0, 0), "Aucun colleur");
        assert_eq!(format_teachers_summary(1, 0), "1 colleur");
        assert_eq!(format_teachers_summary(1, 1), "1 colleur · 1 sans créneau");
        assert_eq!(format_teachers_summary(3, 0), "3 colleurs");
        assert_eq!(format_teachers_summary(3, 2), "3 colleurs · 2 sans créneau");

        let mut state = AppState::<Data, String>::new(Data::default());

        // Empty document: 0 teachers, no subtitle, clickable corner tooltip
        let inner = state.get_data().get_inner_data();
        let empty_model =
            GridModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);
        assert_eq!(empty_model.total_teacher_count, 0);
        assert_eq!(empty_model.unassigned_teacher_count, 0);
        assert_eq!(empty_model.unassigned_teachers_label(), None);
        assert_eq!(
            empty_model.teacher_corner_tooltip(),
            "Colleurs\nAucun colleur configuré\nCliquer pour ajouter un colleur"
        );

        let subject = Subject {
            parameters: SubjectParameters {
                name: "Maths".into(),
                interrogation_parameters: Some(SubjectInterrogationParameters {
                    students_per_group: NonEmptyRangeInclusive::new(
                        NonZeroU32::new(2).unwrap()..=NonZeroU32::new(3).unwrap(),
                    )
                    .unwrap(),
                    groups_per_interrogation: NonEmptyRangeInclusive::new(
                        NonZeroU32::new(1).unwrap()..=NonZeroU32::new(1).unwrap(),
                    )
                    .unwrap(),
                    duration: NonZeroMinutes::new(60).unwrap(),
                    take_duration_into_account: true,
                    periodicity: SubjectPeriodicity::OnceForEveryBlockOfWeeks {
                        weeks_per_block: NonZeroU32::new(1).unwrap(),
                        minimum_week_separation: NonZeroU32::new(1).unwrap(),
                    },
                }),
            },
            ..Default::default()
        };
        let subject_id = match state
            .apply(Op::Subject(SubjectOp::AddAfter(None, subject)), make_desc())
            .unwrap()
        {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        };

        let add_teacher = |state: &mut AppState<Data, String>, firstname: &str, surname: &str| {
            let teacher = Teacher {
                desc: PersonWithContact {
                    firstname: firstname.into(),
                    surname: surname.into(),
                    ..Default::default()
                },
                subjects: BTreeSet::from([subject_id]),
            };
            match state
                .apply(Op::Teacher(TeacherOp::Add(teacher)), make_desc())
                .unwrap()
            {
                Some(NewId::TeacherId(id)) => id,
                other => panic!("expected TeacherId, got {other:?}"),
            }
        };

        let t1 = add_teacher(&mut state, "Alice", "Martin");
        state
            .apply(
                Op::Slot(SlotOp::AddAfter(
                    None,
                    Slot {
                        subject_id,
                        teacher_id: t1,
                        start_time: SlotStart {
                            weekday: Weekday(chrono::Weekday::Mon),
                            start_time: WholeMinuteTime::new(
                                chrono::NaiveTime::from_hms_opt(14, 0, 0).unwrap(),
                            )
                            .unwrap(),
                        },
                        extra_info: String::new(),
                        week_pattern: None,
                        cost: 0,
                    },
                )),
                make_desc(),
            )
            .unwrap();

        // 1 teacher, all assigned
        let inner = state.get_data().get_inner_data();
        let one_assigned =
            GridModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);
        assert_eq!(one_assigned.total_teacher_count, 1);
        assert_eq!(one_assigned.unassigned_teacher_count, 0);
        assert_eq!(one_assigned.unassigned_teachers_label(), None);
        assert_eq!(
            one_assigned.teacher_corner_tooltip(),
            "Colleurs\n1 colleur\nCliquer pour voir tous les colleurs"
        );

        // Add 2 teachers without slots
        add_teacher(&mut state, "Bob", "Dupont");
        add_teacher(&mut state, "Claire", "Bernard");

        let inner = state.get_data().get_inner_data();
        let with_unassigned =
            GridModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);
        assert_eq!(with_unassigned.total_teacher_count, 3);
        assert_eq!(with_unassigned.unassigned_teacher_count, 2);
        assert_eq!(
            with_unassigned.unassigned_teachers_label().as_deref(),
            Some("2 sans créneau")
        );
        assert_eq!(
            with_unassigned.teacher_corner_tooltip(),
            "Colleurs\n3 colleurs · 2 sans créneau\nCliquer pour voir tous les colleurs"
        );
    }

    #[test]
    fn slot_row_header_tooltip_combines_slot_and_teacher_info() {
        use collomatique_state_colloscopes::ids::Id;

        let mut row = SlotRowModel {
            slot_id: unsafe { SlotId::new(1) },
            subject_id: unsafe { SubjectId::new(1) },
            subject_name: "Maths".to_string(),
            subject_block_index: 0,
            is_subject_first: true,
            is_subject_last: true,
            teacher_name: "Alice Martin".to_string(),
            slot_time: "Lundi 14h00".to_string(),
            slot_details: None,
            orientation: TextOrientation::Horizontal,
            row_bg: Rgb::new(255, 255, 255),
            cells: Vec::new(),
        };

        assert_eq!(
            row.row_header_tooltip(),
            "Maths : Alice Martin · Lundi 14h00\nCliquer pour configurer le créneau ou le colleur"
        );

        row.slot_details = Some("Semaines paires · Salle 102".to_string());
        assert_eq!(
            row.row_header_tooltip(),
            "Maths : Alice Martin · Lundi 14h00\nSemaines paires · Salle 102\nCliquer pour configurer le créneau ou le colleur"
        );
    }

    #[test]
    fn from_document_includes_placeholder_for_interrogation_subject_without_slots() {
        use collomatique_state_colloscopes::slots::Slot;
        use collomatique_state_colloscopes::subjects::{
            SubjectInterrogationParameters, SubjectPeriodicity,
        };
        use collomatique_state_colloscopes::teachers::Teacher;
        use collomatique_state_colloscopes::{NonEmptyRangeInclusive, SlotOp, TeacherOp};
        use collomatique_time::{NonZeroMinutes, SlotStart, Weekday, WholeMinuteTime};

        assert_eq!(format_subjects_summary(0, 0), "Aucune matière");
        assert_eq!(format_subjects_summary(1, 0), "1 matière");
        assert_eq!(format_subjects_summary(1, 1), "1 matière · 1 sans colle");
        assert_eq!(format_subjects_summary(4, 0), "4 matières");
        assert_eq!(format_subjects_summary(4, 2), "4 matières · 2 sans colle");

        let mut state = AppState::<Data, String>::new(Data::default());

        // Empty document: 0 subjects, no subtitle, clickable corner tooltip
        let inner = state.get_data().get_inner_data();
        let empty =
            GridModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);
        assert_eq!(empty.total_subject_count, 0);
        assert_eq!(empty.no_interrogation_subject_count, 0);
        assert_eq!(empty.no_interrogation_subjects_label(), None);
        assert_eq!(
            empty.subject_corner_tooltip(),
            "Matières\nAucune matière configurée\nCliquer pour ajouter une matière"
        );

        let make_interrog_params = || SubjectInterrogationParameters {
            students_per_group: NonEmptyRangeInclusive::new(
                NonZeroU32::new(2).unwrap()..=NonZeroU32::new(3).unwrap(),
            )
            .unwrap(),
            groups_per_interrogation: NonEmptyRangeInclusive::new(
                NonZeroU32::new(1).unwrap()..=NonZeroU32::new(1).unwrap(),
            )
            .unwrap(),
            duration: NonZeroMinutes::new(60).unwrap(),
            take_duration_into_account: true,
            periodicity: SubjectPeriodicity::OnceForEveryBlockOfWeeks {
                weeks_per_block: NonZeroU32::new(1).unwrap(),
                minimum_week_separation: NonZeroU32::new(1).unwrap(),
            },
        };

        let add_subject = |state: &mut AppState<Data, String>,
                           after: Option<SubjectId>,
                           name: &str,
                           with_interrog: bool| {
            let subject = Subject {
                parameters: SubjectParameters {
                    name: name.into(),
                    interrogation_parameters: with_interrog.then(make_interrog_params),
                },
                ..Default::default()
            };
            match state
                .apply(
                    Op::Subject(SubjectOp::AddAfter(after, subject)),
                    make_desc(),
                )
                .unwrap()
            {
                Some(NewId::SubjectId(id)) => id,
                other => panic!("expected SubjectId, got {other:?}"),
            }
        };

        // 1. Maths: interrogations + slot
        let maths_id = add_subject(&mut state, None, "Maths", true);
        // 2. EPS: no interrogations (omitted from grid, counted in summary)
        let eps_id = add_subject(&mut state, Some(maths_id), "EPS", false);
        // 3. Physique: interrogations, no slots, has eligible teacher
        let physique_id = add_subject(&mut state, Some(eps_id), "Physique", true);
        // 4. Anglais: interrogations, no slots, no eligible teacher
        let anglais_id = add_subject(&mut state, Some(physique_id), "Anglais", true);

        let teacher = Teacher {
            desc: PersonWithContact {
                firstname: "Alice".into(),
                surname: "Martin".into(),
                ..Default::default()
            },
            subjects: BTreeSet::from([maths_id, physique_id]),
        };
        let teacher_id = match state
            .apply(Op::Teacher(TeacherOp::Add(teacher)), make_desc())
            .unwrap()
        {
            Some(NewId::TeacherId(id)) => id,
            other => panic!("expected TeacherId, got {other:?}"),
        };

        let slot_id = match state
            .apply(
                Op::Slot(SlotOp::AddAfter(
                    None,
                    Slot {
                        subject_id: maths_id,
                        teacher_id,
                        start_time: SlotStart {
                            weekday: Weekday(chrono::Weekday::Mon),
                            start_time: WholeMinuteTime::new(
                                chrono::NaiveTime::from_hms_opt(14, 0, 0).unwrap(),
                            )
                            .unwrap(),
                        },
                        extra_info: String::new(),
                        week_pattern: None,
                        cost: 0,
                    },
                )),
                make_desc(),
            )
            .unwrap()
        {
            Some(NewId::SlotId(id)) => id,
            other => panic!("expected SlotId, got {other:?}"),
        };

        let inner = state.get_data().get_inner_data();
        let model =
            GridModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);

        assert_eq!(model.total_subject_count, 4);
        assert_eq!(model.no_interrogation_subject_count, 1);
        assert_eq!(
            model.no_interrogation_subjects_label().as_deref(),
            Some("1 sans colle")
        );
        assert_eq!(
            model.subject_corner_tooltip(),
            "Matières\n4 matières · 1 sans colle\nCliquer pour voir toutes les matières"
        );

        assert_eq!(model.subject_blocks.len(), 3);
        assert_eq!(model.find_subject_block_idx(maths_id), Some(0));
        assert_eq!(model.find_subject_block_idx(eps_id), None);
        assert_eq!(model.find_subject_block_idx(physique_id), Some(1));
        assert_eq!(model.find_subject_block_idx(anglais_id), Some(2));
        assert_eq!(
            model.subject_blocks[0].header_tooltip(),
            "Maths\nCliquer pour gérer la matière"
        );

        assert_eq!(model.rows.len(), 3);
        assert_eq!(model.find_slot_row(slot_id), Some(0));
        assert!(!model.rows[0].is_placeholder());

        let phys_row = model.rows[1]
            .as_placeholder()
            .expect("Physique should be a placeholder row");
        assert_eq!(phys_row.subject_id, physique_id);
        assert_eq!(phys_row.subject_block_index, 1);
        assert!(phys_row.has_eligible_teacher);
        assert_eq!(phys_row.row_bg, model.palette.header_bg);
        assert_eq!(phys_row.body_hint(), "Cliquer pour ajouter un créneau");
        assert_eq!(
            phys_row.tooltip(),
            "Aucun créneau pour Physique\nCliquer pour ajouter un créneau"
        );
        assert!(model.rows[1].is_subject_first());
        assert!(model.rows[1].is_subject_last());
        assert_eq!(model.rows[1].orientation(), TextOrientation::Horizontal);

        let ang_row = model.rows[2]
            .as_placeholder()
            .expect("Anglais should be a placeholder row");
        assert_eq!(ang_row.subject_id, anglais_id);
        assert_eq!(ang_row.subject_block_index, 2);
        assert!(!ang_row.has_eligible_teacher);
        assert_eq!(
            ang_row.body_hint(),
            "Associez d'abord un colleur à cette matière"
        );
        assert_eq!(
            ang_row.tooltip(),
            "Aucun créneau pour Anglais\nAssociez d'abord un colleur à cette matière"
        );
    }

    #[test]
    fn no_group_list_regions_track_unassociated_subject_periods() {
        use collomatique_state_colloscopes::group_lists::GroupList;
        use collomatique_state_colloscopes::slots::Slot;
        use collomatique_state_colloscopes::subjects::SubjectInterrogationParameters;
        use collomatique_state_colloscopes::teachers::Teacher;
        use collomatique_state_colloscopes::weeks::WeekDesc;
        use collomatique_state_colloscopes::{GroupListOp, PeriodOp, SlotOp, TeacherOp, WeekOp};

        let mut state = AppState::<Data, String>::new(Data::default());

        let p1 = match state
            .apply(Op::Period(PeriodOp::AddFront), make_desc())
            .unwrap()
        {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        };
        let p2 = match state
            .apply(Op::Period(PeriodOp::AddAfter(p1)), make_desc())
            .unwrap()
        {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        };
        state
            .apply(
                Op::Week(WeekOp::AddFront(
                    p1,
                    WeekDesc {
                        interrogations: true,
                        annotation: None,
                    },
                )),
                make_desc(),
            )
            .unwrap();
        state
            .apply(
                Op::Week(WeekOp::AddFront(
                    p2,
                    WeekDesc {
                        interrogations: false,
                        annotation: None,
                    },
                )),
                make_desc(),
            )
            .unwrap();

        let s_maths = match state
            .apply(
                Op::Subject(SubjectOp::AddAfter(
                    None,
                    Subject {
                        parameters: SubjectParameters {
                            name: "Maths".into(),
                            interrogation_parameters: Some(
                                SubjectInterrogationParameters::default(),
                            ),
                        },
                        ..Default::default()
                    },
                )),
                make_desc(),
            )
            .unwrap()
        {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        };

        // Subject without slots -> no NoGroupListRegion
        let inner = state.get_data().get_inner_data();
        let model =
            GridModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);
        assert!(model.no_group_list_regions.is_empty());

        let mut teacher = Teacher::default();
        teacher.subjects = BTreeSet::from([s_maths]);
        let t_id = match state
            .apply(Op::Teacher(TeacherOp::Add(teacher)), make_desc())
            .unwrap()
        {
            Some(NewId::TeacherId(id)) => id,
            other => panic!("expected TeacherId, got {other:?}"),
        };
        state
            .apply(
                Op::Slot(SlotOp::AddAfter(
                    None,
                    Slot {
                        subject_id: s_maths,
                        teacher_id: t_id,
                        start_time: collomatique_time::SlotStart {
                            weekday: collomatique_time::Weekday(chrono::Weekday::Mon),
                            start_time: collomatique_time::WholeMinuteTime::new(
                                chrono::NaiveTime::from_hms_opt(18, 0, 0).unwrap(),
                            )
                            .unwrap(),
                        },
                        extra_info: String::new(),
                        week_pattern: None,
                        cost: 0,
                    },
                )),
                make_desc(),
            )
            .unwrap();

        // Now P1 has active interrogation cell without group list; P2 only has non-interrogation week
        let inner = state.get_data().get_inner_data();
        let model =
            GridModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);
        assert_eq!(model.no_group_list_regions.len(), 1);
        let region = &model.no_group_list_regions[0];
        assert_eq!(region.subject_id, s_maths);
        assert_eq!(region.period_id, p1);
        assert_eq!(region.period_label, "Période 1");
        assert!(!region.has_any_group_list);
        assert_eq!(
            region.hint_text(),
            "Aucune liste de groupes · Cliquer pour configurer"
        );
        assert_eq!(model.find_no_group_list_region_at(0, 0), Some(0));
        assert_eq!(model.find_no_group_list_region_at(0, 1), None);

        // Add a group list (unassociated) -> hint switches to "associer"
        let gl_id = match state
            .apply(
                Op::GroupList(GroupListOp::Add(GroupList::default())),
                make_desc(),
            )
            .unwrap()
        {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        };
        let inner = state.get_data().get_inner_data();
        let model =
            GridModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);
        assert_eq!(model.no_group_list_regions.len(), 1);
        assert!(model.no_group_list_regions[0].has_any_group_list);
        assert_eq!(
            model.no_group_list_regions[0].hint_text(),
            "Aucune liste associée · Cliquer pour associer"
        );

        // Associate group list to (p1, s_maths) -> region disappears
        state
            .apply(
                Op::GroupList(GroupListOp::AssignToSubject(p1, s_maths, Some(gl_id))),
                make_desc(),
            )
            .unwrap();
        let inner = state.get_data().get_inner_data();
        let model =
            GridModel::from_document(&inner.params, &inner.colloscope, &inner.display_config);
        assert!(model.no_group_list_regions.is_empty());
    }
}
