use std::collections::{BTreeMap, BTreeSet};

use relm4::gtk;

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::export_config::{self, ExportConfig};
use collomatique_state_colloscopes::{
    IncompatViolation, PeriodId, SlotId, SubjectId, TextOrientation, WeekId,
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

    pub fn from_export(color: &export_config::Color) -> Self {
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
/// Mirrors `ExportConfig` colors when available and provides editor fallbacks so
/// diagnostic cues (like incompatibility violations) stay visible even if
/// disabled for XLSX export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GridPalette {
    pub background: Rgb,
    pub stripe: Rgb,
    pub header_bg: Rgb,
    pub period_header_bg: Rgb,
    pub subject_gap_bg: Rgb,
    pub no_interrogation: Rgb,
    pub annotation: Option<Rgb>,
    pub extra_colors: BTreeMap<String, Rgb>,
    pub incompat_violation: Rgb,
    pub violation_marker: Rgb,
    pub border_light: Rgb,
    pub border_strong: Rgb,
    pub border_period: Rgb,
    pub accent: Rgb,
}

impl GridPalette {
    pub fn from_export_config(config: &ExportConfig) -> Self {
        let background = Rgb::from_export(&config.global.background_color);
        let stripe = if config.global.stripes_color_enabled {
            Rgb::from_export(&config.global.stripes_color)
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

        let default_cc = export_config::ColloscopeConfig::default();
        let cc = &config.colloscope_config;

        let no_interrogation = Rgb::from_export(&cc.no_interrogation_color);
        let annotation = cc
            .annotation_color_enabled
            .then(|| Rgb::from_export(&cc.annotation_color));
        let extra_colors = cc
            .extra_colors
            .iter()
            .map(|(k, v)| (k.clone(), Rgb::from_export(v)))
            .collect();

        // Always keep a visible violation fill in the editor, falling back to
        // the default export color when disabled in export settings.
        let incompat_violation = if cc.incompat_violation_color_enabled {
            Rgb::from_export(&cc.incompat_violation_color)
        } else {
            Rgb::from_export(&default_cc.incompat_violation_color)
        };

        Self {
            background,
            stripe,
            header_bg,
            period_header_bg,
            subject_gap_bg,
            no_interrogation,
            annotation,
            extra_colors,
            incompat_violation,
            violation_marker: Rgb::new(204, 34, 34),
            border_light,
            border_strong,
            border_period,
            accent: Rgb::new(53, 132, 228),
        }
    }

    /// Resolve a week column's optional override color using the exact XLSX
    /// export priority: `extra_colors` > `no_interrogation` > `annotation`.
    pub fn resolve_week_tint(
        &self,
        has_interrogations: bool,
        annotation: Option<&str>,
    ) -> Option<Rgb> {
        if let Some(ann) = annotation
            && let Some(&color) = self.extra_colors.get(ann)
        {
            return Some(color);
        }
        if !has_interrogations {
            return Some(self.no_interrogation);
        }
        if annotation.is_some()
            && let Some(color) = self.annotation
        {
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
    /// `no_interrogation` / extra color across the column).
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
    pub full_title: String,
    pub medium_title: String,
    pub short_title: String,
    pub compact_title: String,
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
    pub orientation: TextOrientation,
    pub row_bg: Rgb,
    pub cells: Vec<GridCell>,
}

/// Complete view model for the colloscope canvas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GridModel {
    pub palette: GridPalette,
    pub periods: Vec<PeriodHeaderModel>,
    pub weeks: Vec<WeekColumnModel>,
    pub subject_blocks: Vec<SubjectBlockModel>,
    pub rows: Vec<SlotRowModel>,
    pub has_week_dates: bool,
    pub has_annotations: bool,
    pub cell_violations: BTreeMap<(SlotId, WeekId), String>,
}

impl Default for GridModel {
    fn default() -> Self {
        Self {
            palette: GridPalette::from_export_config(&ExportConfig::default()),
            periods: Vec::new(),
            weeks: Vec::new(),
            subject_blocks: Vec::new(),
            rows: Vec::new(),
            has_week_dates: false,
            has_annotations: false,
            cell_violations: BTreeMap::new(),
        }
    }
}

impl GridModel {
    pub fn from_document(
        params: &Parameters,
        colloscope: &Colloscope,
        export_config: &ExportConfig,
    ) -> Self {
        let palette = GridPalette::from_export_config(export_config);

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
            .filter(|&id| params.weeks.week_count_for_period(id).unwrap_or(0) > 0)
            .enumerate()
        {
            let week_count = params.weeks.week_count_for_period(period_id).unwrap_or(0);
            let first_col = weeks.len();

            let (full_title, medium_title) = match first_monday {
                Some(monday) => {
                    let start = monday
                        .checked_add_days(chrono::Days::new(7 * global_week_index as u64))
                        .expect("valid start date");
                    let end = start
                        .checked_add_days(chrono::Days::new(7 * week_count as u64 - 1))
                        .expect("valid end date");
                    (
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
                    (title.clone(), title)
                }
            };

            periods.push(PeriodHeaderModel {
                period_id,
                period_index,
                first_col,
                week_count,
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
                    palette.resolve_week_tint(week.interrogations, annotation.as_deref());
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

        let mut subject_blocks = Vec::new();
        let mut rows = Vec::new();
        let mut stripe_index = 0usize;

        for (subject_id, subject) in params.subjects.ordered_subject_list.iter() {
            let Some(subject_slots) = params.slots.slots_vec_for_subject(subject_id) else {
                continue;
            };
            if subject_slots.is_empty() {
                continue;
            }

            let subject_block_index = subject_blocks.len();
            let first_row = rows.len();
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
                let orientation = params.export_orientations.resolved(*slot_id, subject);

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
                        let highlight = incompat_violations.as_ref().map(|_| CellHighlight {
                            fill: palette.incompat_violation,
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

                rows.push(SlotRowModel {
                    slot_id: *slot_id,
                    subject_id,
                    subject_name: subject.parameters.name.clone(),
                    subject_block_index,
                    is_subject_first: slot_idx == 0,
                    is_subject_last: slot_idx + 1 == row_count,
                    teacher_name,
                    slot_time,
                    orientation,
                    row_bg,
                    cells,
                });
            }
        }

        Self {
            palette,
            periods,
            weeks,
            subject_blocks,
            rows,
            has_week_dates,
            has_annotations,
            cell_violations,
        }
    }

    pub fn find_cell_coords(&self, slot_id: SlotId, week_id: WeekId) -> Option<(usize, usize)> {
        let row = self.rows.iter().position(|r| r.slot_id == slot_id)?;
        let col = self.weeks.iter().position(|w| w.week_id == week_id)?;
        Some((row, col))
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
        let mut config = ExportConfig::default();
        config.colloscope_config.extra_colors.insert(
            "Concours blanc".to_string(),
            export_config::Color {
                red: 10,
                green: 20,
                blue: 30,
            },
        );
        let palette = GridPalette::from_export_config(&config);

        // 1. extra_colors beats no_interrogation and generic annotation
        assert_eq!(
            palette.resolve_week_tint(false, Some("Concours blanc")),
            Some(Rgb::new(10, 20, 30))
        );
        // 2. no_interrogation beats generic annotation
        assert_eq!(
            palette.resolve_week_tint(false, Some("Vacances")),
            Some(palette.no_interrogation)
        );
        // 3. generic annotation applies when interrogations are active
        assert_eq!(
            palette.resolve_week_tint(true, Some("DS")),
            palette.annotation
        );
        // 4. normal week has no override tint
        assert_eq!(palette.resolve_week_tint(true, None), None);
    }

    #[test]
    fn palette_falls_back_to_default_violation_color_when_disabled_in_export() {
        let mut config = ExportConfig::default();
        config.colloscope_config.incompat_violation_color_enabled = false;
        config.colloscope_config.incompat_violation_color = export_config::Color {
            red: 0,
            green: 0,
            blue: 0,
        };
        let palette = GridPalette::from_export_config(&config);
        let expected =
            Rgb::from_export(&export_config::ColloscopeConfig::default().incompat_violation_color);
        assert_eq!(palette.incompat_violation, expected);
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
            ExportConfigOp, NonEmptyRangeInclusive, SlotOp, TeacherOp,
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
                Op::ExportConfig(ExportConfigOp::SetSlotOrientation(
                    single_overridden_slot,
                    Some(TextOrientation::Vertical),
                )),
                make_desc(),
            )
            .unwrap();
        state
            .apply(
                Op::ExportConfig(ExportConfigOp::SetSlotOrientation(
                    multi_overridden_slot,
                    Some(TextOrientation::Horizontal),
                )),
                make_desc(),
            )
            .unwrap();

        let inner = state.get_data().get_inner_data();
        let model =
            GridModel::from_document(&inner.params, &inner.colloscope, &ExportConfig::default());

        let orientation_of = |slot_id: SlotId| {
            model
                .rows
                .iter()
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
}
