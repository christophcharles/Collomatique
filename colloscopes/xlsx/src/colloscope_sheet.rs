use std::collections::{BTreeMap, HashMap, HashSet};

use rust_xlsxwriter::{Url, Worksheet};

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::display_config::TextOrientation as StateTextOrientation;
use collomatique_state_colloscopes::ids::{GroupListId, PeriodId};

use crate::Error;
use crate::format_slot_time;
use crate::formats;
use crate::get_group_name;

struct FixedColumns {
    subject_col: u16,
    teacher_col: u16,
    email_col: Option<u16>,
    tel_col: Option<u16>,
    slot_col: u16,
    extra_info_col: Option<u16>,
    count: u16,
}

impl FixedColumns {
    fn from_config(colloscope: &crate::ColloscopeConfig) -> Self {
        let subject_col = 0;
        let teacher_col = 1;
        let mut next = 2u16;

        let email_col = if colloscope.teacher_email.is_some() {
            let col = next;
            next += 1;
            Some(col)
        } else {
            None
        };

        let tel_col = if colloscope.teacher_tel.is_some() {
            let col = next;
            next += 1;
            Some(col)
        } else {
            None
        };

        let slot_col = next;
        next += 1;

        let extra_info_col = if colloscope.extra_info_column_name.is_some() {
            let col = next;
            next += 1;
            Some(col)
        } else {
            None
        };

        FixedColumns {
            subject_col,
            teacher_col,
            email_col,
            tel_col,
            slot_col,
            extra_info_col,
            count: next,
        }
    }
}

struct PeriodLayout {
    period_id: PeriodId,
    col_start: u16,
    num_weeks: usize,
    period_index: usize,
    first_week_num: usize,
}

pub fn build(
    worksheet: &mut Worksheet,
    params: &Parameters,
    colloscope: &Colloscope,
    global: &crate::GlobalConfig,
    colloscope_config: &crate::ColloscopeConfig,
) -> Result<(), Error> {
    let cols = FixedColumns::from_config(colloscope_config);

    let bg = global.background_color.to_xlsx();
    let stripe = global
        .stripes_color
        .as_ref()
        .map(|c| c.to_xlsx())
        .unwrap_or(bg);

    // 1. Period layout — periods in order, with week count (periods without weeks are skipped)
    let mut period_layout = Vec::new();
    let mut col_offset: u16 = cols.count;
    let mut accumulated_weeks: usize = 0;
    for (period_index, period_id) in params
        .periods
        .period_ids()
        .filter(|&id| params.weeks.week_count_for_period(id).unwrap_or(0) != 0)
        .enumerate()
    {
        let nw = params.weeks.week_count_for_period(period_id).unwrap_or(0);
        period_layout.push(PeriodLayout {
            period_id,
            col_start: col_offset,
            num_weeks: nw,
            period_index,
            first_week_num: accumulated_weeks,
        });
        col_offset += nw as u16;
        accumulated_weeks += nw;
    }

    let total_week_cols = col_offset - cols.count;

    // 2. First monday of the colloscope for period title date ranges
    let first_week: Option<chrono::NaiveDate> =
        params.periods.first_week.as_ref().map(|w| *w.monday());

    let show_week_dates = colloscope_config.display_week_dates && first_week.is_some();

    // Weeks with no interrogations, annotations, and explicit per-week colors
    let mut no_interrog_weeks: HashSet<(PeriodId, usize)> = HashSet::new();
    let mut annotations: HashMap<(PeriodId, usize), String> = HashMap::new();
    let mut week_forced_colors: HashMap<(PeriodId, usize), rust_xlsxwriter::Color> = HashMap::new();
    for period_id in params.periods.period_ids() {
        for (week_index, (week_id, week)) in params
            .weeks
            .weeks_for_period(period_id)
            .into_iter()
            .flatten()
            .enumerate()
        {
            if !week.interrogations {
                no_interrog_weeks.insert((period_id, week_index));
            }
            if let Some(annotation) = &week.annotation {
                annotations.insert((period_id, week_index), annotation.to_string());
            }
            if let Some(color) = colloscope_config.week_colors.get(week_id) {
                week_forced_colors.insert((period_id, week_index), color.to_xlsx());
            }
        }
    }

    let no_interrog_bg = colloscope_config.no_interrogation_color.to_xlsx();
    let annotation_bg = colloscope_config
        .annotation_color
        .as_ref()
        .map(|c| c.to_xlsx());

    let week_bg = |period_id: PeriodId,
                   week_index: usize,
                   default_bg: rust_xlsxwriter::Color|
     -> rust_xlsxwriter::Color {
        resolve_week_bg(
            week_forced_colors.get(&(period_id, week_index)).copied(),
            no_interrog_weeks.contains(&(period_id, week_index)),
            annotations.contains_key(&(period_id, week_index)),
            no_interrog_bg,
            annotation_bg,
            default_bg,
        )
    };

    let mut next_row: u32 = 0;

    // -- Optional period labels row --
    if colloscope_config.display_periods {
        for pl in &period_layout {
            let label = crate::generate_period_title(
                &first_week,
                pl.period_index,
                pl.first_week_num,
                pl.num_weeks,
            );

            let fmt = formats::period_header(bg);
            if pl.num_weeks == 1 {
                worksheet.write_with_format(next_row, pl.col_start, &label, &fmt)?;
            } else {
                worksheet.merge_range(
                    next_row,
                    pl.col_start,
                    next_row,
                    pl.col_start + pl.num_weeks as u16 - 1,
                    &label,
                    &fmt,
                )?;
            }
        }
        next_row += 1;
    }

    // -- Optional week date ranges row --
    if let Some(first_week) = &first_week
        && show_week_dates
    {
        for pl in &period_layout {
            for w in 0..pl.num_weeks {
                let col = pl.col_start + w as u16;
                let (left, right) = period_border(w, pl.num_weeks);
                let fmt = formats::week_dates(left, right, week_bg(pl.period_id, w, bg));
                let label = crate::generate_week_dates_title(first_week, pl.first_week_num + w)
                    .unwrap_or_default();
                worksheet.write_with_format(next_row, col, &label, &fmt)?;
            }
        }
        next_row += 1;
    }

    // -- Fixed headers + week numbers --
    let header_row = next_row;
    next_row += 1;
    let header_fmt = formats::header(bg);
    worksheet.write_with_format(header_row, cols.subject_col, "Matière", &header_fmt)?;
    worksheet.write_with_format(header_row, cols.teacher_col, "Colleur", &header_fmt)?;
    if let Some(email_col) = cols.email_col {
        let name = colloscope_config
            .teacher_email
            .as_deref()
            .unwrap_or("Email");
        worksheet.write_with_format(header_row, email_col, name, &header_fmt)?;
    }
    if let Some(tel_col) = cols.tel_col {
        let name = colloscope_config.teacher_tel.as_deref().unwrap_or("Tél");
        worksheet.write_with_format(header_row, tel_col, name, &header_fmt)?;
    }
    worksheet.write_with_format(header_row, cols.slot_col, "Créneau", &header_fmt)?;
    if let Some(extra_info_col) = cols.extra_info_col {
        let name = colloscope_config
            .extra_info_column_name
            .as_deref()
            .unwrap_or("Info");
        worksheet.write_with_format(header_row, extra_info_col, name, &header_fmt)?;
    }

    let mut week_counter: u32 = 1;
    for pl in &period_layout {
        for w in 0..pl.num_weeks {
            let col = pl.col_start + w as u16;
            let (left, right) = period_border(w, pl.num_weeks);
            let fmt = formats::week_header(left, right, week_bg(pl.period_id, w, bg));
            worksheet.write_with_format(header_row, col, format!("S{week_counter}"), &fmt)?;
            week_counter += 1;
        }
    }

    // 3. Group names: group_list_id -> Vec<String>
    let group_names_map: HashMap<GroupListId, Vec<String>> = params
        .group_lists
        .group_list_map
        .iter()
        .map(|(gl_id, gl)| (gl_id, crate::group_names_vec(gl)))
        .collect();

    // Precompute incompatibility violations once if violation highlighting is enabled
    let violations = if colloscope_config.incompat_violation_color.is_some() {
        colloscope.all_incompat_violations(params)
    } else {
        BTreeMap::new()
    };
    let violation_bg = colloscope_config
        .incompat_violation_color
        .as_ref()
        .map(|c| c.to_xlsx());

    // -- Data rows --
    let mut row: u32 = next_row;
    let mut first_subject = true;
    let mut stripe_index: usize = 0;

    for (subject_id, subject) in params.subjects.ordered_subject_list.iter() {
        let subject_id = &subject_id;
        let subject_name = &subject.parameters.name;

        // Slots for this subject, in order
        let slots = match params.slots.slots_vec_for_subject(*subject_id) {
            Some(subject_slots) => subject_slots,
            None => continue,
        };

        if slots.is_empty() {
            continue;
        }

        // Separator row between subjects
        if !first_subject {
            for c in 0..cols.count {
                worksheet.write_with_format(row, c, "", &formats::empty_row(2, 2, bg))?;
            }
            for pl in &period_layout {
                for w in 0..pl.num_weeks {
                    let (left, right) = period_border(w, pl.num_weeks);
                    let fmt = formats::empty_row(left, right, week_bg(pl.period_id, w, bg));
                    worksheet.write_with_format(row, pl.col_start + w as u16, "", &fmt)?;
                }
            }
            row += 1;
        }
        first_subject = false;

        let subject_start_row = row;
        let slot_count = slots.len();

        for (slot_idx, (slot_id, slot)) in slots.iter().enumerate() {
            let teacher = params.teachers.teacher_map.get(&slot.teacher_id);
            let teacher_name = teacher
                .map(|t| {
                    format_teacher_name(
                        &t.desc.surname,
                        &t.desc.firstname,
                        global.teacher_name_format,
                    )
                })
                .unwrap_or_default();
            let email = teacher
                .and_then(|t| t.desc.email.as_ref())
                .map(|e| e.to_string())
                .unwrap_or_default();
            let tel = teacher
                .and_then(|t| t.desc.tel.as_ref())
                .map(|t| t.to_string())
                .unwrap_or_default();
            let day = slot.start_time.weekday.num_days_from_monday() as i64;
            let start_time = slot.start_time.start_time.minutes_from_midnight() as i64;
            let extra_info = &slot.extra_info;

            let (top_b, bot_b) = vertical_borders(slot_idx, slot_count);
            let row_bg = if stripe_index % 2 == 0 { stripe } else { bg };
            let resolved_orientation = colloscope_config
                .slot_orientations
                .get(slot_id)
                .copied()
                .unwrap_or_else(|| StateTextOrientation::default_for_subject(subject).into());
            let vertical = resolved_orientation == crate::TextOrientation::Vertical;

            let slot_time = format_slot_time(day, start_time);

            let data_fmt = formats::data_cell(top_b, bot_b, 2, 2, row_bg);
            worksheet.write_with_format(row, cols.teacher_col, &teacher_name, &data_fmt)?;
            if let Some(email_col) = cols.email_col {
                if email.is_empty() {
                    worksheet.write_with_format(row, email_col, "", &data_fmt)?;
                } else {
                    let url = Url::new(format!("mailto:{email}")).set_text(&email);
                    worksheet.write_url_with_format(row, email_col, url, &data_fmt)?;
                }
            }
            if let Some(tel_col) = cols.tel_col {
                worksheet.write_with_format(row, tel_col, &tel, &data_fmt)?;
            }
            worksheet.write_with_format(row, cols.slot_col, &slot_time, &data_fmt)?;
            if let Some(extra_info_col) = cols.extra_info_col {
                worksheet.write_with_format(row, extra_info_col, extra_info, &data_fmt)?;
            }

            // Week columns
            for pl in &period_layout {
                let group_names = params
                    .group_lists
                    .subjects_associations
                    .get(&(pl.period_id, *subject_id))
                    .and_then(|gl_id| group_names_map.get(gl_id));

                for w in 0..pl.num_weeks {
                    let col = pl.col_start + w as u16;
                    let (left_b, right_b) = period_border(w, pl.num_weeks);
                    let week_id = params.weeks.week_id_at(pl.period_id, w);
                    let has_violation =
                        week_id.is_some_and(|wid| violations.contains_key(&(*slot_id, wid)));
                    let cell_bg = cell_background(
                        has_violation,
                        violation_bg,
                        week_bg(pl.period_id, w, row_bg),
                    );
                    let fmt = formats::week_cell(top_b, bot_b, left_b, right_b, cell_bg, vertical);

                    // Sparse colloscope surface: translate the positional week
                    // to its id and read the (slot, week) row (absent = empty).
                    let cell_text = week_id
                        .and_then(|wid| colloscope.interrogation(*slot_id, wid))
                        .map(|assigned_groups| {
                            assigned_groups
                                .iter()
                                .map(|&g| {
                                    let g = g as i64;
                                    if let Some(names) = group_names {
                                        get_group_name(names, g)
                                    } else {
                                        (g + 1).to_string()
                                    }
                                })
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .unwrap_or_default();

                    worksheet.write_with_format(row, col, &cell_text, &fmt)?;
                }
            }

            stripe_index += 1;
            row += 1;
        }

        // Merge subject name vertically
        let subject_end_row = row - 1;
        let subject_fmt = formats::subject_cell(2, 2, bg);
        if subject_start_row == subject_end_row {
            worksheet.write_with_format(
                subject_start_row,
                cols.subject_col,
                subject_name,
                &subject_fmt,
            )?;
        } else {
            worksheet.merge_range(
                subject_start_row,
                cols.subject_col,
                subject_end_row,
                cols.subject_col,
                subject_name,
                &subject_fmt,
            )?;
        }
    }

    // Annotation row
    if colloscope_config.display_annotations && !annotations.is_empty() {
        for pl in &period_layout {
            for w in 0..pl.num_weeks {
                if let Some(text) = annotations.get(&(pl.period_id, w)) {
                    let col = pl.col_start + w as u16;
                    let fmt = formats::annotation(bg);
                    worksheet.write_with_format(row, col, format!("{text} "), &fmt)?;
                }
            }
        }
    }

    // Column widths
    worksheet.set_column_width(cols.subject_col, 14)?;
    worksheet.set_column_width(cols.teacher_col, 14)?;
    if let Some(email_col) = cols.email_col {
        worksheet.set_column_width(email_col, 22)?;
    }
    if let Some(tel_col) = cols.tel_col {
        worksheet.set_column_width(tel_col, 14)?;
    }
    worksheet.set_column_width(cols.slot_col, 14)?;
    if let Some(extra_info_col) = cols.extra_info_col {
        worksheet.set_column_width(extra_info_col, 10)?;
    }
    if total_week_cols > 0 {
        worksheet.set_column_range_width(cols.count, cols.count + total_week_cols - 1, 5)?;
    }

    Ok(())
}

/// Formats a teacher's name according to the configured export format.
fn format_teacher_name(surname: &str, firstname: &str, format: crate::TeacherNameFormat) -> String {
    let surname = surname.trim();
    let firstname = firstname.trim();
    match format {
        crate::TeacherNameFormat::SurnameOnly => surname.to_string(),
        crate::TeacherNameFormat::FirstnameOnly => firstname.to_string(),
        crate::TeacherNameFormat::SurnameFirstname => {
            match (surname.is_empty(), firstname.is_empty()) {
                (false, false) => format!("{surname} {firstname}"),
                (false, true) => surname.to_string(),
                (true, false) => firstname.to_string(),
                (true, true) => String::new(),
            }
        }
        crate::TeacherNameFormat::FirstnameSurname => {
            match (firstname.is_empty(), surname.is_empty()) {
                (false, false) => format!("{firstname} {surname}"),
                (false, true) => firstname.to_string(),
                (true, false) => surname.to_string(),
                (true, true) => String::new(),
            }
        }
        crate::TeacherNameFormat::InitialSurname => {
            match (firstname.chars().next(), surname.is_empty()) {
                (Some(initial), false) => {
                    let upper: String = initial.to_uppercase().collect();
                    format!("{upper}. {surname}")
                }
                (Some(initial), true) => {
                    let upper: String = initial.to_uppercase().collect();
                    format!("{upper}.")
                }
                (None, false) => surname.to_string(),
                (None, true) => String::new(),
            }
        }
    }
}

/// Resolves the background color of a week column with strict priority:
/// 1. Explicit per-week color (`ColloscopeConfig::week_colors`)
/// 2. Week with no interrogations
/// 3. Annotated week (when annotation color is enabled)
/// 4. Default background (base or stripe)
fn resolve_week_bg(
    forced_color: Option<rust_xlsxwriter::Color>,
    no_interrogations: bool,
    has_annotation: bool,
    no_interrog_bg: rust_xlsxwriter::Color,
    annotation_bg: Option<rust_xlsxwriter::Color>,
    default_bg: rust_xlsxwriter::Color,
) -> rust_xlsxwriter::Color {
    if let Some(color) = forced_color {
        return color;
    }
    if no_interrogations {
        return no_interrog_bg;
    }
    if has_annotation && let Some(abg) = annotation_bg {
        return abg;
    }
    default_bg
}

/// Returns (top_border, bottom_border) levels for a slot row within a subject block
fn vertical_borders(slot_idx: usize, slot_count: usize) -> (u8, u8) {
    let is_first = slot_idx == 0;
    let is_last = slot_idx == slot_count - 1;
    match (is_first, is_last) {
        (true, true) => (2, 2),
        (true, false) => (2, 1),
        (false, true) => (1, 2),
        (false, false) => (1, 1),
    }
}

/// Chooses the background color of a colloscope data cell.
///
/// Violation highlighting takes precedence over the week's default background
/// (stripes, annotation color, forced week color) when both a violation exists
/// and a violation highlight color is configured.
fn cell_background(
    has_violation: bool,
    violation_bg: Option<rust_xlsxwriter::Color>,
    default_week_bg: rust_xlsxwriter::Color,
) -> rust_xlsxwriter::Color {
    if has_violation && let Some(vbg) = violation_bg {
        return vbg;
    }
    default_week_bg
}

/// Returns (left_border, right_border) levels for a week column within a period
fn period_border(week_in_period: usize, num_weeks: usize) -> (u8, u8) {
    if num_weeks == 1 {
        (2, 2)
    } else if week_in_period == 0 {
        (2, 1)
    } else if week_in_period == num_weeks - 1 {
        (1, 2)
    } else {
        (1, 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{
        apply, build_and_parse, make_slot, make_student, make_subject, make_teacher, slot_window,
    };
    use chrono::{NaiveDate, Weekday as ChronoWeekday};
    use collomatique_state_colloscopes::display_config::{
        Color as StateColor, TextOrientation as StateTextOrientation,
    };
    use collomatique_state_colloscopes::group_lists::{
        GroupList, GroupListFilling, GroupListParameters, PrefilledGroup,
    };
    use collomatique_state_colloscopes::ids::{
        NewId, PeriodId, SlotId, StudentId, SubjectId, WeekId,
    };
    use collomatique_state_colloscopes::incompats::{IncompatLevel, Incompatibility};
    use collomatique_state_colloscopes::weeks::WeekDesc;
    use collomatique_state_colloscopes::{
        AssignmentOp, ColloscopeOp, Data, DisplayConfigOp, GroupListOp, IncompatOp, Op, PeriodOp,
        SlotOp, StudentOp, SubjectOp, TeacherOp, WeekOp,
    };
    use collomatique_time::WeekStart;
    use non_empty_string::NonEmptyString;
    use std::collections::BTreeSet;

    fn unwrap_period(id: Option<NewId>) -> PeriodId {
        match id {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        }
    }

    fn unwrap_week(id: Option<NewId>) -> WeekId {
        match id {
            Some(NewId::WeekId(id)) => id,
            other => panic!("expected WeekId, got {other:?}"),
        }
    }

    fn unwrap_subject(id: Option<NewId>) -> SubjectId {
        match id {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        }
    }

    fn unwrap_teacher(id: Option<NewId>) -> collomatique_state_colloscopes::ids::TeacherId {
        match id {
            Some(NewId::TeacherId(id)) => id,
            other => panic!("expected TeacherId, got {other:?}"),
        }
    }

    fn unwrap_student(id: Option<NewId>) -> StudentId {
        match id {
            Some(NewId::StudentId(id)) => id,
            other => panic!("expected StudentId, got {other:?}"),
        }
    }

    fn unwrap_slot(id: Option<NewId>) -> SlotId {
        match id {
            Some(NewId::SlotId(id)) => id,
            other => panic!("expected SlotId, got {other:?}"),
        }
    }

    fn unwrap_group_list(id: Option<NewId>) -> GroupListId {
        match id {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        }
    }

    fn only_colloscope_config(data: &Data) -> crate::Config {
        let inner = data.get_inner_data();
        let mut ec = inner.export_config.clone();
        ec.colloscope_enabled = true;
        ec.all_groups_enabled = false;
        ec.automatic_groups_enabled = false;
        ec.prefilled_groups_enabled = false;
        ec.per_group_list_enabled = false;
        crate::Config::from((&inner.display_config, &ec))
    }

    #[test]
    fn cell_background_prefers_violation_color_when_enabled() {
        let violation = rust_xlsxwriter::Color::RGB(0xFF8C69);
        let week_default = rust_xlsxwriter::Color::RGB(0xFFFF00);

        assert_eq!(
            cell_background(true, Some(violation), week_default),
            violation
        );
        assert_eq!(
            cell_background(false, Some(violation), week_default),
            week_default
        );
        assert_eq!(cell_background(true, None, week_default), week_default);
        assert_eq!(cell_background(false, None, week_default), week_default);
    }

    #[test]
    fn format_teacher_name_all_variants_and_edge_cases() {
        use crate::TeacherNameFormat::*;

        assert_eq!(
            format_teacher_name("Dupont", "Alice", SurnameOnly),
            "Dupont"
        );
        assert_eq!(
            format_teacher_name("Dupont", "Alice", FirstnameOnly),
            "Alice"
        );
        assert_eq!(
            format_teacher_name("Dupont", "Alice", SurnameFirstname),
            "Dupont Alice"
        );
        assert_eq!(
            format_teacher_name("Dupont", "Alice", FirstnameSurname),
            "Alice Dupont"
        );
        assert_eq!(
            format_teacher_name("Dupont", "Alice", InitialSurname),
            "A. Dupont"
        );

        // Whitespace trimming
        assert_eq!(
            format_teacher_name("  Dupont ", "  Alice  ", SurnameFirstname),
            "Dupont Alice"
        );
        assert_eq!(
            format_teacher_name("  Dupont ", "  alice  ", InitialSurname),
            "A. Dupont"
        );

        // Unicode initial
        assert_eq!(
            format_teacher_name("Martin", "élodie", InitialSurname),
            "É. Martin"
        );

        // Empty firstname
        assert_eq!(format_teacher_name("Dupont", "", SurnameOnly), "Dupont");
        assert_eq!(format_teacher_name("Dupont", "", FirstnameOnly), "");
        assert_eq!(
            format_teacher_name("Dupont", "", SurnameFirstname),
            "Dupont"
        );
        assert_eq!(
            format_teacher_name("Dupont", "", FirstnameSurname),
            "Dupont"
        );
        assert_eq!(format_teacher_name("Dupont", "", InitialSurname), "Dupont");
        assert_eq!(
            format_teacher_name("Dupont", "   ", InitialSurname),
            "Dupont"
        );

        // Empty surname
        assert_eq!(format_teacher_name("", "Alice", SurnameOnly), "");
        assert_eq!(format_teacher_name("", "Alice", FirstnameOnly), "Alice");
        assert_eq!(format_teacher_name("", "Alice", SurnameFirstname), "Alice");
        assert_eq!(format_teacher_name("", "Alice", FirstnameSurname), "Alice");
        assert_eq!(format_teacher_name("", "Alice", InitialSurname), "A.");

        // Both empty
        for fmt in [
            SurnameOnly,
            FirstnameOnly,
            SurnameFirstname,
            FirstnameSurname,
            InitialSurname,
        ] {
            assert_eq!(format_teacher_name("", "", fmt), "");
            assert_eq!(format_teacher_name("  ", " ", fmt), "");
        }
    }

    #[test]
    fn resolve_week_bg_strict_priority() {
        let forced = rust_xlsxwriter::Color::RGB(0x112233);
        let no_interrog = rust_xlsxwriter::Color::RGB(0x8C8C8C);
        let annot = rust_xlsxwriter::Color::RGB(0xFFFF00);
        let default = rust_xlsxwriter::Color::RGB(0xFFFFFF);

        // 1. Forced wins over everything
        assert_eq!(
            resolve_week_bg(Some(forced), true, true, no_interrog, Some(annot), default),
            forced
        );
        assert_eq!(
            resolve_week_bg(Some(forced), false, false, no_interrog, None, default),
            forced
        );
        // 2. No interrogations beats annotation
        assert_eq!(
            resolve_week_bg(None, true, true, no_interrog, Some(annot), default),
            no_interrog
        );
        // 3. Annotation beats default when enabled
        assert_eq!(
            resolve_week_bg(None, false, true, no_interrog, Some(annot), default),
            annot
        );
        // Annotation disabled -> default
        assert_eq!(
            resolve_week_bg(None, false, true, no_interrog, None, default),
            default
        );
        // 4. Default
        assert_eq!(
            resolve_week_bg(None, false, false, no_interrog, Some(annot), default),
            default
        );
    }

    #[test]
    fn teacher_name_format_in_exported_colloscope_sheet() {
        let mut data = Data::new();
        let p1 = unwrap_period(apply(&mut data, Op::Period(PeriodOp::AddFront)));
        apply(
            &mut data,
            Op::Week(WeekOp::AddFront(p1, WeekDesc::default())),
        );
        let s1 = unwrap_subject(apply(
            &mut data,
            Op::Subject(SubjectOp::AddAfter(None, make_subject("Maths", 1))),
        ));
        let t1 = unwrap_teacher(apply(
            &mut data,
            Op::Teacher(TeacherOp::Add(make_teacher(
                "Dupont",
                "élodie",
                None,
                None,
                [s1],
            ))),
        ));
        apply(
            &mut data,
            Op::Slot(SlotOp::AddAfter(
                None,
                make_slot(s1, t1, ChronoWeekday::Mon, 8, 0, ""),
            )),
        );

        let cases = [
            (crate::TeacherNameFormat::SurnameOnly, "Dupont"),
            (crate::TeacherNameFormat::FirstnameOnly, "élodie"),
            (crate::TeacherNameFormat::SurnameFirstname, "Dupont élodie"),
            (crate::TeacherNameFormat::FirstnameSurname, "élodie Dupont"),
            (crate::TeacherNameFormat::InitialSurname, "É. Dupont"),
        ];

        for (fmt, expected) in cases {
            let mut cfg = only_colloscope_config(&data);
            cfg.global.teacher_name_format = fmt;
            let wb = build_and_parse(data.get_inner_data(), &cfg);
            let ws = wb.sheet("Colloscope");
            // No first_week -> row 1 = Period, row 2 = Header, row 3 = first slot; col B = Colleur
            assert_eq!(ws.value("B3"), Some(expected), "format {fmt:?}");
        }
    }

    #[test]
    fn week_color_priority_in_exported_colloscope_sheet() {
        let mut data = Data::new();
        let p1 = unwrap_period(apply(&mut data, Op::Period(PeriodOp::AddFront)));
        // 4 weeks:
        // w1: normal
        // w2: annotated only
        // w3: no interrogations + annotated
        // w4: no interrogations + annotated + forced color
        let w1 = unwrap_week(apply(
            &mut data,
            Op::Week(WeekOp::AddFront(p1, WeekDesc::default())),
        ));
        let w2 = unwrap_week(apply(
            &mut data,
            Op::Week(WeekOp::AddAfter(
                w1,
                WeekDesc {
                    interrogations: true,
                    annotation: Some(NonEmptyString::new("DS".into()).unwrap()),
                },
            )),
        ));
        let w3 = unwrap_week(apply(
            &mut data,
            Op::Week(WeekOp::AddAfter(
                w2,
                WeekDesc {
                    interrogations: false,
                    annotation: Some(NonEmptyString::new("Vacances".into()).unwrap()),
                },
            )),
        ));
        let w4 = unwrap_week(apply(
            &mut data,
            Op::Week(WeekOp::AddAfter(
                w3,
                WeekDesc {
                    interrogations: false,
                    annotation: Some(NonEmptyString::new("Spécial".into()).unwrap()),
                },
            )),
        ));
        apply(
            &mut data,
            Op::DisplayConfig(DisplayConfigOp::SetWeekColor(
                w4,
                Some(StateColor {
                    red: 0x33,
                    green: 0x66,
                    blue: 0x99,
                }),
            )),
        );

        let s1 = unwrap_subject(apply(
            &mut data,
            Op::Subject(SubjectOp::AddAfter(None, make_subject("Maths", 1))),
        ));
        let t1 = unwrap_teacher(apply(
            &mut data,
            Op::Teacher(TeacherOp::Add(make_teacher(
                "Dupont",
                "Alice",
                None,
                None,
                [s1],
            ))),
        ));
        apply(
            &mut data,
            Op::Slot(SlotOp::AddAfter(
                None,
                make_slot(s1, t1, ChronoWeekday::Mon, 8, 0, ""),
            )),
        );

        // Fixed cols: A=Matière, B=Colleur, C=Contact, D=Créneau, E=Info
        // Weeks: F=S1(w1), G=S2(w2), H=S3(w3), I=S4(w4)
        // Rows: 1=Period, 2=Headers, 3=slot 1 (stripe row)
        let cfg = only_colloscope_config(&data);
        let wb = build_and_parse(data.get_inner_data(), &cfg);
        let ws = wb.sheet("Colloscope");

        // Header row colors (default bg = FFFFFF)
        assert_eq!(ws.fill_rgb("F2"), Some("FFFFFFFF"));
        assert_eq!(ws.fill_rgb("G2"), Some("FFFFFF00"));
        assert_eq!(ws.fill_rgb("H2"), Some("FF8C8C8C"));
        assert_eq!(ws.fill_rgb("I2"), Some("FF336699"));

        // Data row 3 colors (stripe = DCDCE6)
        assert_eq!(ws.fill_rgb("F3"), Some("FFDCDCE6"));
        assert_eq!(ws.fill_rgb("G3"), Some("FFFFFF00"));
        assert_eq!(ws.fill_rgb("H3"), Some("FF8C8C8C"));
        assert_eq!(ws.fill_rgb("I3"), Some("FF336699"));

        // Disable annotation color -> w2 falls back to default/stripe, w3 and w4 unchanged
        let mut cfg_no_annot = only_colloscope_config(&data);
        cfg_no_annot.colloscope.as_mut().unwrap().annotation_color = None;
        let wb2 = build_and_parse(data.get_inner_data(), &cfg_no_annot);
        let ws2 = wb2.sheet("Colloscope");
        assert_eq!(ws2.fill_rgb("G2"), Some("FFFFFFFF"));
        assert_eq!(ws2.fill_rgb("G3"), Some("FFDCDCE6"));
        assert_eq!(ws2.fill_rgb("H3"), Some("FF8C8C8C"));
        assert_eq!(ws2.fill_rgb("I3"), Some("FF336699"));

        // Overriding config.colloscope.week_colors ignores the document's DisplayConfig
        let mut cfg_custom = only_colloscope_config(&data);
        let cc = cfg_custom.colloscope.as_mut().unwrap();
        cc.week_colors.clear();
        cc.week_colors
            .insert(w1, crate::Color::new(0x12, 0x34, 0x56));
        let wb3 = build_and_parse(data.get_inner_data(), &cfg_custom);
        let ws3 = wb3.sheet("Colloscope");
        assert_eq!(ws3.fill_rgb("F2"), Some("FF123456"));
        assert_eq!(ws3.fill_rgb("F3"), Some("FF123456"));
        // w4 no longer has a forced color -> falls back to no_interrogation_color (8C8C8C)
        assert_eq!(ws3.fill_rgb("I2"), Some("FF8C8C8C"));
        assert_eq!(ws3.fill_rgb("I3"), Some("FF8C8C8C"));
    }

    #[test]
    fn incompat_violation_color_overrides_week_color_when_enabled() {
        let mut data = Data::new();
        let p1 = unwrap_period(apply(&mut data, Op::Period(PeriodOp::AddFront)));
        let w1 = unwrap_week(apply(
            &mut data,
            Op::Week(WeekOp::AddFront(
                p1,
                WeekDesc {
                    interrogations: true,
                    annotation: Some(NonEmptyString::new("DS".into()).unwrap()),
                },
            )),
        ));
        // Force a custom color on w1 so we test violation color beating forced week color.
        apply(
            &mut data,
            Op::DisplayConfig(DisplayConfigOp::SetWeekColor(
                w1,
                Some(StateColor {
                    red: 0xAA,
                    green: 0xBB,
                    blue: 0xCC,
                }),
            )),
        );

        let s1 = unwrap_subject(apply(
            &mut data,
            Op::Subject(SubjectOp::AddAfter(None, make_subject("Maths", 1))),
        ));
        let t1 = unwrap_teacher(apply(
            &mut data,
            Op::Teacher(TeacherOp::Add(make_teacher(
                "Dupont",
                "Alice",
                None,
                None,
                [s1],
            ))),
        ));
        let sl_conflict = unwrap_slot(apply(
            &mut data,
            Op::Slot(SlotOp::AddAfter(
                None,
                make_slot(s1, t1, ChronoWeekday::Mon, 8, 0, ""),
            )),
        ));
        let sl_clean = unwrap_slot(apply(
            &mut data,
            Op::Slot(SlotOp::AddAfter(
                Some(sl_conflict),
                make_slot(s1, t1, ChronoWeekday::Tue, 8, 0, ""),
            )),
        ));

        let st1 = unwrap_student(apply(
            &mut data,
            Op::Student(StudentOp::Add(make_student("Martin", "Bob", None, None))),
        ));
        apply(
            &mut data,
            Op::Assignment(AssignmentOp::SetRow(p1, s1, BTreeSet::from([st1]))),
        );
        let gl1 = unwrap_group_list(apply(
            &mut data,
            Op::GroupList(GroupListOp::Add(
                GroupList::new(
                    GroupListParameters {
                        name: "G1".into(),
                        group_names: vec![None],
                        ..Default::default()
                    },
                    GroupListFilling::Prefilled {
                        groups: vec![PrefilledGroup {
                            students: BTreeSet::from([st1]),
                        }],
                    },
                )
                .unwrap(),
            )),
        ));
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(p1, s1, Some(gl1))),
        );
        apply(
            &mut data,
            Op::Incompat(IncompatOp::Add(Incompatibility {
                subject_id: s1,
                name: "Sport".into(),
                slots: vec![slot_window(ChronoWeekday::Mon, 8, 0, 60)],
                minimum_free_slots: std::num::NonZeroU32::new(1).unwrap(),
                week_pattern_id: None,
                level: IncompatLevel::Hard,
            })),
        );
        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetInterrogation(
                sl_conflict,
                w1,
                BTreeSet::from([0]),
            )),
        );
        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetInterrogation(
                sl_clean,
                w1,
                BTreeSet::from([0]),
            )),
        );

        // Enabled: violated cell F3 gets default violation color FF8C69; clean cell F4 keeps forced AABBCC
        let cfg = only_colloscope_config(&data);
        let wb = build_and_parse(data.get_inner_data(), &cfg);
        let ws = wb.sheet("Colloscope");
        assert_eq!(ws.fill_rgb("F3"), Some("FFFF8C69"));
        assert_eq!(ws.fill_rgb("F4"), Some("FFAABBCC"));

        // Disabled: violated cell F3 falls back to forced week color AABBCC
        let mut cfg_off = only_colloscope_config(&data);
        cfg_off
            .colloscope
            .as_mut()
            .unwrap()
            .incompat_violation_color = None;
        let wb_off = build_and_parse(data.get_inner_data(), &cfg_off);
        let ws_off = wb_off.sheet("Colloscope");
        assert_eq!(ws_off.fill_rgb("F3"), Some("FFAABBCC"));
        assert_eq!(ws_off.fill_rgb("F4"), Some("FFAABBCC"));
    }

    #[test]
    fn slot_orientations_read_from_display_config() {
        let mut data = Data::new();
        let p1 = unwrap_period(apply(&mut data, Op::Period(PeriodOp::AddFront)));
        apply(
            &mut data,
            Op::Week(WeekOp::AddFront(p1, WeekDesc::default())),
        );

        // Subject 1: max 1 group -> default Horizontal
        let s_single = unwrap_subject(apply(
            &mut data,
            Op::Subject(SubjectOp::AddAfter(None, make_subject("Maths", 1))),
        ));
        // Subject 2: max 2 groups -> default Vertical
        let s_multi = unwrap_subject(apply(
            &mut data,
            Op::Subject(SubjectOp::AddAfter(
                Some(s_single),
                make_subject("Physique", 2),
            )),
        ));
        let t1 = unwrap_teacher(apply(
            &mut data,
            Op::Teacher(TeacherOp::Add(make_teacher(
                "Dupont",
                "Alice",
                None,
                None,
                [s_single, s_multi],
            ))),
        ));

        let sl_single_default = unwrap_slot(apply(
            &mut data,
            Op::Slot(SlotOp::AddAfter(
                None,
                make_slot(s_single, t1, ChronoWeekday::Mon, 8, 0, ""),
            )),
        ));
        let sl_single_forced_v = unwrap_slot(apply(
            &mut data,
            Op::Slot(SlotOp::AddAfter(
                Some(sl_single_default),
                make_slot(s_single, t1, ChronoWeekday::Tue, 8, 0, ""),
            )),
        ));
        let sl_multi_default = unwrap_slot(apply(
            &mut data,
            Op::Slot(SlotOp::AddAfter(
                None,
                make_slot(s_multi, t1, ChronoWeekday::Wed, 8, 0, ""),
            )),
        ));
        let sl_multi_forced_h = unwrap_slot(apply(
            &mut data,
            Op::Slot(SlotOp::AddAfter(
                Some(sl_multi_default),
                make_slot(s_multi, t1, ChronoWeekday::Thu, 8, 0, ""),
            )),
        ));

        // Force orientations on DisplayConfig
        apply(
            &mut data,
            Op::DisplayConfig(DisplayConfigOp::SetSlotOrientation(
                sl_single_forced_v,
                Some(StateTextOrientation::Vertical),
            )),
        );
        apply(
            &mut data,
            Op::DisplayConfig(DisplayConfigOp::SetSlotOrientation(
                sl_multi_forced_h,
                Some(StateTextOrientation::Horizontal),
            )),
        );

        let cfg = only_colloscope_config(&data);
        let wb = build_and_parse(data.get_inner_data(), &cfg);
        let ws = wb.sheet("Colloscope");

        // Rows: 1=Period, 2=Header, 3=sl_single_default, 4=sl_single_forced_v, 5=separator,
        // 6=sl_multi_default, 7=sl_multi_forced_h. Week col = F.
        assert_eq!(ws.text_rotation("F3"), None);
        assert_eq!(ws.text_rotation("F4"), Some(90));
        assert_eq!(ws.text_rotation("F6"), Some(90));
        assert_eq!(ws.text_rotation("F7"), None);

        // Overriding config.colloscope.slot_orientations ignores the document's DisplayConfig
        let mut custom_cfg = only_colloscope_config(&data);
        let cc = custom_cfg.colloscope.as_mut().unwrap();
        cc.slot_orientations.clear();
        cc.slot_orientations
            .insert(sl_single_default, crate::TextOrientation::Vertical);
        let wb_custom = build_and_parse(data.get_inner_data(), &custom_cfg);
        let ws_custom = wb_custom.sheet("Colloscope");
        assert_eq!(ws_custom.text_rotation("F3"), Some(90));
        assert_eq!(ws_custom.text_rotation("F4"), None);
        assert_eq!(ws_custom.text_rotation("F6"), Some(90));
        assert_eq!(ws_custom.text_rotation("F7"), Some(90));
    }

    #[test]
    fn display_periods_and_week_dates_all_four_combinations() {
        let mut data = Data::new();
        let monday = WeekStart::round_from(NaiveDate::from_ymd_opt(2025, 9, 1).unwrap());
        apply(
            &mut data,
            Op::Period(PeriodOp::ChangeStartDate(Some(monday))),
        );

        let p1 = unwrap_period(apply(&mut data, Op::Period(PeriodOp::AddFront)));
        let p2 = unwrap_period(apply(&mut data, Op::Period(PeriodOp::AddAfter(p1))));

        // Period 1: 2 weeks (week 1 annotated)
        let w1 = unwrap_week(apply(
            &mut data,
            Op::Week(WeekOp::AddFront(
                p1,
                WeekDesc {
                    interrogations: true,
                    annotation: Some(NonEmptyString::new("Rentrée".into()).unwrap()),
                },
            )),
        ));
        apply(
            &mut data,
            Op::Week(WeekOp::AddAfter(w1, WeekDesc::default())),
        );
        // Period 2: 1 week
        apply(
            &mut data,
            Op::Week(WeekOp::AddFront(p2, WeekDesc::default())),
        );

        let s1 = unwrap_subject(apply(
            &mut data,
            Op::Subject(SubjectOp::AddAfter(None, make_subject("Maths", 1))),
        ));
        let s2 = unwrap_subject(apply(
            &mut data,
            Op::Subject(SubjectOp::AddAfter(Some(s1), make_subject("Physique", 1))),
        ));
        let t1 = unwrap_teacher(apply(
            &mut data,
            Op::Teacher(TeacherOp::Add(make_teacher(
                "Dupont",
                "Alice",
                None,
                None,
                [s1, s2],
            ))),
        ));
        let sl1 = unwrap_slot(apply(
            &mut data,
            Op::Slot(SlotOp::AddAfter(
                None,
                make_slot(s1, t1, ChronoWeekday::Mon, 8, 0, ""),
            )),
        ));
        apply(
            &mut data,
            Op::Slot(SlotOp::AddAfter(
                Some(sl1),
                make_slot(s1, t1, ChronoWeekday::Tue, 9, 0, ""),
            )),
        );
        apply(
            &mut data,
            Op::Slot(SlotOp::AddAfter(
                None,
                make_slot(s2, t1, ChronoWeekday::Wed, 10, 0, ""),
            )),
        );

        // Fixed cols: A=Matière, B=Colleur, C=Contact, D=Créneau, E=Info
        // Weeks: F=S1 (P1w1), G=S2 (P1w2), H=S3 (P2w1)
        let cases = [
            // (display_periods, display_week_dates, expected_period_row, expected_dates_row, header_row)
            (true, true, Some(1u32), Some(2u32), 3u32),
            (true, false, Some(1u32), None, 2u32),
            (false, true, None, Some(1u32), 2u32),
            (false, false, None, None, 1u32),
        ];

        for (display_periods, display_week_dates, period_row, dates_row, header_row) in cases {
            let mut cfg = only_colloscope_config(&data);
            let cc = cfg.colloscope.as_mut().unwrap();
            cc.display_periods = display_periods;
            cc.display_week_dates = display_week_dates;
            cc.display_annotations = true;

            let wb = build_and_parse(data.get_inner_data(), &cfg);
            let ws = wb.sheet("Colloscope");

            // Period row checks
            if let Some(pr) = period_row {
                assert!(
                    ws.has_merge(&format!("F{pr}:G{pr}")),
                    "expected P1 merge for ({display_periods}, {display_week_dates}), merges={:?}",
                    ws.merges
                );
                assert!(
                    ws.value(&format!("F{pr}"))
                        .unwrap()
                        .starts_with("Période 1 du ")
                );
                assert!(
                    ws.value(&format!("H{pr}"))
                        .unwrap()
                        .starts_with("Période 2 du ")
                );
            } else {
                assert!(
                    !ws.cells.values().any(|c| c.value.starts_with("Période ")),
                    "period title must not appear when display_periods=false"
                );
            }

            // Dates row checks
            if let Some(dr) = dates_row {
                assert!(
                    ws.value(&format!("F{dr}"))
                        .unwrap()
                        .contains("Du 01/09/2025")
                );
                assert!(
                    ws.value(&format!("G{dr}"))
                        .unwrap()
                        .contains("Du 08/09/2025")
                );
                assert!(
                    ws.value(&format!("H{dr}"))
                        .unwrap()
                        .contains("Du 15/09/2025")
                );
            } else {
                assert!(
                    !ws.cells.values().any(|c| c.value.contains("Du 01/09/2025")),
                    "week dates must not appear when display_week_dates=false"
                );
            }

            // Header row
            assert_eq!(ws.value(&format!("A{header_row}")), Some("Matière"));
            assert_eq!(ws.value(&format!("B{header_row}")), Some("Colleur"));
            assert_eq!(ws.value(&format!("F{header_row}")), Some("S1"));
            assert_eq!(ws.value(&format!("G{header_row}")), Some("S2"));
            assert_eq!(ws.value(&format!("H{header_row}")), Some("S3"));

            // Data rows
            let r_s1_slot1 = header_row + 1;
            let r_s1_slot2 = header_row + 2;
            let r_sep = header_row + 3;
            let r_s2_slot1 = header_row + 4;
            let r_annot = header_row + 5;

            // Subject 1 vertical merge
            assert!(
                ws.has_merge(&format!("A{r_s1_slot1}:A{r_s1_slot2}")),
                "expected vertical merge for Maths on ({display_periods}, {display_week_dates})"
            );
            assert_eq!(ws.value(&format!("A{r_s1_slot1}")), Some("Maths"));

            // Separator row
            assert_eq!(ws.value(&format!("A{r_sep}")), Some(""));
            assert_eq!(ws.fill_rgb(&format!("A{r_sep}")), Some("FFFFFFFF"));

            // Subject 2 single row
            assert_eq!(ws.value(&format!("A{r_s2_slot1}")), Some("Physique"));

            // Stripe parity: slot 0 -> stripe (DCDCE6), slot 1 -> bg (FFFFFF), slot 2 -> stripe (DCDCE6)
            assert_eq!(ws.fill_rgb(&format!("B{r_s1_slot1}")), Some("FFDCDCE6"));
            assert_eq!(ws.fill_rgb(&format!("B{r_s1_slot2}")), Some("FFFFFFFF"));
            assert_eq!(ws.fill_rgb(&format!("B{r_s2_slot1}")), Some("FFDCDCE6"));

            // Annotation row
            assert_eq!(ws.value(&format!("F{r_annot}")), Some("Rentrée "));
            assert_eq!(ws.value(&format!("G{r_annot}")), None);
        }
    }
}
