//! XLSX workbook generator for Collomatique.
//!
//! By design, [`write_xlsx`] takes only `&Parameters`, `&Colloscope`, and a
//! self-contained [`Config`] — never `&InnerData`. Every presentation and
//! export setting (palette, per-week colors, per-slot orientations, sheet
//! options) must flow through [`Config`], so there is a single source of truth
//! and callers can customize a one-off export without mutating the document.

mod colloscope_sheet;
mod config_conversion;
mod formats;
mod per_group_list_sheet;
mod per_student_groups_sheet;
#[cfg(test)]
mod test_util;

use std::collections::BTreeMap;
use std::path::Path;

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::group_lists::GroupList;
use collomatique_state_colloscopes::ids::{SlotId, WeekId};
use rust_xlsxwriter::{Workbook, XlsxError};

/// rust_xlsxwriter paper-size index for A4 (210 × 297 mm)
const PAPER_SIZE_A4: u8 = 9;

/// Group sheets with at least this many group lists switch to landscape
const AUTO_LANDSCAPE_GROUP_LIST_THRESHOLD: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageOrientation {
    Portrait,
    Landscape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextOrientation {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    red: u8,
    green: u8,
    blue: u8,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TeacherNameFormat {
    #[default]
    SurnameOnly,
    FirstnameOnly,
    SurnameFirstname,
    FirstnameSurname,
    InitialSurname,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StudentNameFormat {
    #[default]
    SurnameAndFirstname,
    SurnameOnly,
    FirstnameOnly,
}

impl Color {
    pub fn new(red: u8, green: u8, blue: u8) -> Self {
        Self { red, green, blue }
    }

    pub(crate) fn to_xlsx(&self) -> rust_xlsxwriter::Color {
        rust_xlsxwriter::Color::RGB(
            ((self.red as u32) << 16) | ((self.green as u32) << 8) | (self.blue as u32),
        )
    }
}

#[derive(Debug)]
pub enum Error {
    Xlsx(XlsxError),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Xlsx(e) => write!(f, "XLSX error: {e}"),
        }
    }
}

impl From<XlsxError> for Error {
    fn from(e: XlsxError) -> Self {
        Error::Xlsx(e)
    }
}

#[derive(Debug)]
pub struct GlobalConfig {
    pub background_color: Color,
    pub stripes_color: Option<Color>,
    pub teacher_name_format: TeacherNameFormat,
    pub student_name_format: StudentNameFormat,
}

#[derive(Debug)]
pub struct ColloscopeConfig {
    pub sheet_name: String,
    pub extra_info_column_name: Option<String>,
    pub teacher_email: Option<String>,
    pub teacher_tel: Option<String>,
    pub orientation: PageOrientation,
    pub display_periods: bool,
    pub display_week_dates: bool,
    pub display_annotations: bool,
    pub no_interrogation_color: Color,
    pub annotation_color: Option<Color>,
    pub incompat_violation_color: Option<Color>,
    pub week_colors: BTreeMap<WeekId, Color>,
    pub slot_orientations: BTreeMap<SlotId, TextOrientation>,
}

#[derive(Debug)]
pub struct PerStudentGroupsConfig {
    pub sheet_name: String,
    pub orientation: Option<PageOrientation>,
    pub show_emails: bool,
    pub show_tel: bool,
}

#[derive(Debug)]
pub struct PerGroupListConfig {
    pub orientation: PageOrientation,
    pub show_emails: bool,
    pub show_tel: bool,
    pub center_vertically: bool,
}

#[derive(Debug)]
pub struct Config {
    pub global: GlobalConfig,
    pub colloscope: Option<ColloscopeConfig>,
    pub all_groups: Option<PerStudentGroupsConfig>,
    pub per_group_list: Option<PerGroupListConfig>,
}

pub(crate) fn sanitize_sheet_name(name: &str) -> Option<String> {
    let sanitized: String = name
        .chars()
        .map(|c| match c {
            '[' | ']' | ':' | '*' | '?' | '/' | '\\' => '-',
            _ => c,
        })
        .collect();
    let trimmed = sanitized.trim().trim_matches('\'');
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(31).collect())
}

fn apply_orientation(ws: &mut rust_xlsxwriter::Worksheet, orientation: &PageOrientation) {
    match orientation {
        PageOrientation::Portrait => ws.set_portrait(),
        PageOrientation::Landscape => ws.set_landscape(),
    };
}

pub(crate) fn cmp_student_names(
    a_surname: &str,
    a_firstname: &str,
    b_surname: &str,
    b_firstname: &str,
    format: StudentNameFormat,
) -> std::cmp::Ordering {
    match format {
        StudentNameFormat::SurnameAndFirstname | StudentNameFormat::SurnameOnly => {
            (a_surname, a_firstname).cmp(&(b_surname, b_firstname))
        }
        StudentNameFormat::FirstnameOnly => (a_firstname, a_surname).cmp(&(b_firstname, b_surname)),
    }
}

pub(crate) fn build_workbook(
    params: &Parameters,
    colloscope: &Colloscope,
    config: &Config,
) -> Result<Workbook, Error> {
    let mut workbook = Workbook::new();

    if let Some(colloscope_config) = &config.colloscope {
        let colloscope_ws = workbook.add_worksheet();
        if let Some(safe_name) = sanitize_sheet_name(&colloscope_config.sheet_name) {
            colloscope_ws.set_name(&safe_name)?;
        }
        colloscope_sheet::build(
            colloscope_ws,
            params,
            colloscope,
            &config.global,
            colloscope_config,
        )?;
        colloscope_ws.set_paper_size(PAPER_SIZE_A4);
        colloscope_ws.set_print_center_horizontally(true);
        colloscope_ws.set_print_center_vertically(true);
        colloscope_ws.set_print_fit_to_pages(1, 1);
        apply_orientation(colloscope_ws, &colloscope_config.orientation);
    }

    if let Some(all_groups_config) = &config.all_groups {
        let all_groups_ws = workbook.add_worksheet();
        if let Some(safe_name) = sanitize_sheet_name(&all_groups_config.sheet_name) {
            all_groups_ws.set_name(&safe_name)?;
        }
        let gl_count = per_student_groups_sheet::build(
            all_groups_ws,
            params,
            colloscope,
            &config.global,
            all_groups_config.show_emails,
            all_groups_config.show_tel,
        )?;
        all_groups_ws.set_paper_size(PAPER_SIZE_A4);
        all_groups_ws.set_print_center_horizontally(true);
        all_groups_ws.set_print_center_vertically(true);
        all_groups_ws.set_print_fit_to_pages(1, 1);
        let orientation = all_groups_config.orientation.as_ref().unwrap_or(
            if gl_count >= AUTO_LANDSCAPE_GROUP_LIST_THRESHOLD {
                &PageOrientation::Landscape
            } else {
                &PageOrientation::Portrait
            },
        );
        apply_orientation(all_groups_ws, orientation);
    }

    if let Some(per_group_list_config) = &config.per_group_list {
        let group_lists = non_empty_group_lists_by_name(params, colloscope);

        for (gl_id, gl_name) in &group_lists {
            let ws = workbook.add_worksheet();
            if let Some(safe_name) = sanitize_sheet_name(gl_name) {
                ws.set_name(&safe_name)?;
            }
            per_group_list_sheet::build(
                ws,
                params,
                colloscope,
                &config.global,
                *gl_id,
                gl_name,
                per_group_list_config.show_emails,
                per_group_list_config.show_tel,
            )?;
            ws.set_paper_size(PAPER_SIZE_A4);
            ws.set_print_center_horizontally(true);
            ws.set_print_center_vertically(per_group_list_config.center_vertically);
            ws.set_print_fit_to_pages(1, 1);
            apply_orientation(ws, &per_group_list_config.orientation);
        }
    }

    Ok(workbook)
}

/// Writes the colloscope and group sheets to an `.xlsx` file.
///
/// Intentionally takes `params` and `colloscope` rather than `&InnerData` so
/// that all visual and export settings come exclusively from `config` (built
/// via `Config::from((&DisplayConfig, &ExportConfig))` or customized per
/// export).
pub fn write_xlsx(
    params: &Parameters,
    colloscope: &Colloscope,
    path: &Path,
    config: &Config,
) -> Result<(), Error> {
    let mut workbook = build_workbook(params, colloscope, config)?;
    workbook.save(path)?;
    Ok(())
}

/// Group lists that have at least one student in `colloscope.group_lists`, sorted by name.
pub(crate) fn non_empty_group_lists_by_name(
    params: &Parameters,
    colloscope: &Colloscope,
) -> Vec<(collomatique_state_colloscopes::ids::GroupListId, String)> {
    let mut group_lists: Vec<_> = params
        .group_lists
        .group_list_map
        .iter()
        .filter(|(gl_id, _gl)| {
            // Sparse surface: `group_list` yields `Some` only for a non-empty
            // placement row.
            colloscope.group_list(*gl_id).is_some()
        })
        .map(|(gl_id, gl)| (gl_id, gl.params().name.clone()))
        .collect();
    group_lists.sort_by(|a, b| a.1.cmp(&b.1));
    group_lists
}

/// Group names of a group list as plain strings, unnamed groups becoming `""`.
pub(crate) fn group_names_vec(group_list: &GroupList) -> Vec<String> {
    group_list
        .params()
        .group_names
        .iter()
        .map(|name| name.as_ref().map(|n| n.to_string()).unwrap_or_default())
        .collect()
}

pub(crate) fn generate_week_dates_title(
    first_week: &chrono::NaiveDate,
    week_num: usize,
) -> Option<String> {
    let start = first_week.checked_add_days(chrono::Days::new(7 * week_num as u64))?;
    let end = start.checked_add_days(chrono::Days::new(6))?;
    Some(format!(
        "  Du {} au {}  ",
        start.format("%d/%m/%Y"),
        end.format("%d/%m/%Y"),
    ))
}

pub(crate) fn generate_period_title(
    first_week: &Option<chrono::NaiveDate>,
    period_index: usize,
    first_week_num: usize,
    week_count: usize,
) -> String {
    if week_count == 0 {
        return format!("Période {} (vide)", period_index + 1);
    }

    match first_week {
        Some(global_monday) => {
            let start = global_monday
                .checked_add_days(chrono::Days::new(7 * first_week_num as u64))
                .expect("Valid start date");
            let end = start
                .checked_add_days(chrono::Days::new(7 * week_count as u64 - 1))
                .expect("Valid end date");
            format!(
                "Période {} du {} au {}",
                period_index + 1,
                start.format("%d/%m/%Y"),
                end.format("%d/%m/%Y"),
            )
        }
        None => format!("Période {}", period_index + 1),
    }
}

pub(crate) fn get_group_name(group_names: &[String], group_num: i64) -> String {
    let idx = group_num as usize;
    if let Some(name) = group_names.get(idx) {
        if !name.is_empty() {
            return name.to_string();
        }
    }
    (group_num + 1).to_string()
}

pub(crate) fn format_slot_time(day: i64, start_time_minutes: i64) -> String {
    let day_name = match day {
        0 => "Lundi",
        1 => "Mardi",
        2 => "Mercredi",
        3 => "Jeudi",
        4 => "Vendredi",
        5 => "Samedi",
        6 => "Dimanche",
        _ => "?",
    };
    let hours = start_time_minutes / 60;
    let minutes = start_time_minutes % 60;
    format!("{day_name} {hours:02}h{minutes:02}")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
    use collomatique_state_colloscopes::ids::{GroupListId, NewId, PeriodId, StudentId, SubjectId};
    use collomatique_state_colloscopes::{
        ColloscopeOp, Data, GroupListOp, Op, PeriodOp, StudentOp, SubjectOp,
    };

    use crate::test_util::{apply, build_and_parse, make_student, make_subject};

    fn unwrap_period(id: Option<NewId>) -> PeriodId {
        match id {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        }
    }

    fn unwrap_subject(id: Option<NewId>) -> SubjectId {
        match id {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        }
    }

    fn unwrap_student(id: Option<NewId>) -> StudentId {
        match id {
            Some(NewId::StudentId(id)) => id,
            other => panic!("expected StudentId, got {other:?}"),
        }
    }

    fn unwrap_group_list(id: Option<NewId>) -> GroupListId {
        match id {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        }
    }

    #[test]
    fn workbook_emits_only_colloscope_all_groups_and_non_empty_per_group_list_sheets() {
        let mut data = Data::new();
        let p1 = unwrap_period(apply(&mut data, Op::Period(PeriodOp::AddFront)));
        let s1 = unwrap_subject(apply(
            &mut data,
            Op::Subject(SubjectOp::AddAfter(None, make_subject("Maths", 1))),
        ));
        let st1 = unwrap_student(apply(
            &mut data,
            Op::Student(StudentOp::Add(make_student("Dupont", "Alice", None, None))),
        ));

        // Non-empty group list associated with (p1, s1)
        let gl_maths = unwrap_group_list(apply(
            &mut data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Maths".into(),
                    group_names: vec![None],
                    ..Default::default()
                },
            ))),
        ));
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(p1, s1, Some(gl_maths))),
        );
        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetGroupList(
                gl_maths,
                BTreeMap::from([(st1, 0)]),
            )),
        );

        // Non-empty group list NOT associated with any subject/period
        let gl_anglais = unwrap_group_list(apply(
            &mut data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Anglais".into(),
                    group_names: vec![None],
                    ..Default::default()
                },
            ))),
        ));
        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetGroupList(
                gl_anglais,
                BTreeMap::from([(st1, 0)]),
            )),
        );

        // Empty group list (no placements in colloscope)
        let gl_empty = unwrap_group_list(apply(
            &mut data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Chimie".into(),
                    group_names: vec![None],
                    ..Default::default()
                },
            ))),
        ));
        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetGroupList(gl_empty, BTreeMap::new())),
        );

        let inner = data.get_inner_data();
        let mut ec = inner.export_config.clone();
        ec.colloscope_enabled = true;
        ec.all_groups_enabled = true;
        ec.per_group_list_enabled = true;
        let cfg = crate::Config::from((&inner.display_config, &ec));

        let wb = build_and_parse(inner, &cfg);
        let sheet_names: Vec<&str> = wb.sheets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            sheet_names,
            vec!["Colloscope", "Tous les groupes", "Anglais", "Maths"]
        );
    }
}
