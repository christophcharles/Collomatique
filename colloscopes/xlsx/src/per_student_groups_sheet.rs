use std::collections::HashMap;

use rust_xlsxwriter::{Url, Worksheet};

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::group_lists::GroupListFilling;
use collomatique_state_colloscopes::ids::{GroupListId, StudentId};

use crate::Error;
use crate::formats;
use crate::get_group_name;

type GroupListsAndMembers = (
    Vec<(GroupListId, String)>,
    HashMap<(GroupListId, StudentId), i64>,
);

/// Membership of the solver-assigned ("automatic") groups, from the colloscope.
fn automatic_student_groups(
    colloscope: &Colloscope,
    student_groups: &mut HashMap<(GroupListId, StudentId), i64>,
) {
    for (gl_id, placements) in colloscope.group_lists_iter() {
        for (student_id, group_number) in placements {
            student_groups.insert((gl_id, *student_id), *group_number as i64);
        }
    }
}

/// Membership of the prefilled groups, from the parameters (group index = position in the list).
fn prefilled_student_groups(
    params: &Parameters,
    student_groups: &mut HashMap<(GroupListId, StudentId), i64>,
) {
    for (gl_id, group_list) in params.group_lists.group_list_map.iter() {
        if let GroupListFilling::Prefilled { groups } = group_list.filling() {
            for (group_index, group) in groups.iter().enumerate() {
                for student_id in &group.students {
                    student_groups.insert((gl_id, *student_id), group_index as i64);
                }
            }
        }
    }
}

fn query_all(params: &Parameters, colloscope: &Colloscope) -> GroupListsAndMembers {
    let group_lists = crate::non_empty_group_lists_by_name(params, colloscope);

    let mut student_groups = HashMap::new();
    automatic_student_groups(colloscope, &mut student_groups);
    prefilled_student_groups(params, &mut student_groups);

    (group_lists, student_groups)
}

fn query_automatic(params: &Parameters, colloscope: &Colloscope) -> GroupListsAndMembers {
    let mut group_lists: Vec<(GroupListId, String)> = colloscope
        .group_lists_iter()
        .map(|(gl_id, _placements)| {
            let name = params
                .group_lists
                .group_list_map
                .get(&gl_id)
                .map(|gl| gl.params().name.clone())
                .unwrap_or_default();
            (gl_id, name)
        })
        .collect();
    group_lists.sort_by(|a, b| a.1.cmp(&b.1));

    let mut student_groups = HashMap::new();
    automatic_student_groups(colloscope, &mut student_groups);

    (group_lists, student_groups)
}

fn query_prefilled(params: &Parameters) -> GroupListsAndMembers {
    let mut group_lists: Vec<(GroupListId, String)> = params
        .group_lists
        .group_list_map
        .iter()
        .filter(|(_gl_id, gl)| gl.filling().iter_students().next().is_some())
        .map(|(gl_id, gl)| (gl_id, gl.params().name.clone()))
        .collect();
    group_lists.sort_by(|a, b| a.1.cmp(&b.1));

    let mut student_groups = HashMap::new();
    prefilled_student_groups(params, &mut student_groups);

    (group_lists, student_groups)
}

fn build_internal(
    worksheet: &mut Worksheet,
    params: &Parameters,
    global: &crate::GlobalConfig,
    show_emails: bool,
    show_tel: bool,
    group_lists: &[(GroupListId, String)],
    student_groups: &HashMap<(GroupListId, StudentId), i64>,
) -> Result<usize, Error> {
    let bg = global.background_color.to_xlsx();
    let stripe = global
        .stripes_color
        .as_ref()
        .map(|c| c.to_xlsx())
        .unwrap_or(bg);

    let gl_count = group_lists.len();

    // -- Row 0: Headers --
    let mut c = match global.student_name_format {
        crate::StudentNameFormat::SurnameAndFirstname => {
            let nom_hdr = formats::header_cell(2, 1, bg);
            let prenom_hdr = formats::header_cell(1, 2, bg);
            worksheet.write_with_format(0, 0, "Nom", &nom_hdr)?;
            worksheet.write_with_format(0, 1, "Prénom", &prenom_hdr)?;
            2u16
        }
        crate::StudentNameFormat::SurnameOnly => {
            let hdr = formats::header(bg);
            worksheet.write_with_format(0, 0, "Nom", &hdr)?;
            1u16
        }
        crate::StudentNameFormat::FirstnameOnly => {
            let hdr = formats::header(bg);
            worksheet.write_with_format(0, 0, "Prénom", &hdr)?;
            1u16
        }
    };
    if show_emails {
        let hdr = formats::header(bg);
        worksheet.write_with_format(0, c, "Courriel", &hdr)?;
        c += 1;
    }
    if show_tel {
        let hdr = formats::header(bg);
        worksheet.write_with_format(0, c, "Téléphone", &hdr)?;
        c += 1;
    }
    let gl_start_col = c;

    let gl_ids: Vec<GroupListId> = group_lists.iter().map(|(id, _)| *id).collect();

    for (i, (_, gl_name)) in group_lists.iter().enumerate() {
        let (left_b, right_b) = gl_border(i, gl_count);
        let gl_hdr = formats::header_cell(left_b, right_b, bg);
        worksheet.write_with_format(0, gl_start_col + i as u16, gl_name, &gl_hdr)?;
    }

    // Students sorted by name
    let mut students: Vec<_> = params
        .students
        .student_map
        .iter()
        .map(|(student_id, student)| (student_id, &student.desc))
        .collect();
    students.sort_by(|a, b| {
        crate::cmp_student_names(
            &a.1.surname,
            &a.1.firstname,
            &b.1.surname,
            &b.1.firstname,
            global.student_name_format,
        )
    });

    // Group names: group_list_id -> Vec<String>
    let group_names_map: HashMap<GroupListId, Vec<String>> = params
        .group_lists
        .group_list_map
        .iter()
        .map(|(gl_id, gl)| (gl_id, crate::group_names_vec(gl)))
        .collect();

    let student_count = students.len();
    for (row_idx, (student_id, desc)) in students.iter().enumerate() {
        let surname = &desc.surname;
        let firstname = &desc.firstname;
        let email = desc
            .email
            .as_ref()
            .map(|e| e.to_string())
            .unwrap_or_default();
        let tel = desc.tel.as_ref().map(|t| t.to_string()).unwrap_or_default();

        let row = (row_idx + 1) as u32;
        let (top_b, bot_b) = vertical_borders(row_idx, student_count);
        let row_bg = if row_idx % 2 == 0 { stripe } else { bg };

        let mut c = match global.student_name_format {
            crate::StudentNameFormat::SurnameAndFirstname => {
                let nom_fmt = formats::data_cell(top_b, bot_b, 2, 1, row_bg);
                let prenom_fmt = formats::data_cell(top_b, bot_b, 1, 2, row_bg);
                worksheet.write_with_format(row, 0, surname, &nom_fmt)?;
                worksheet.write_with_format(row, 1, firstname, &prenom_fmt)?;
                2u16
            }
            crate::StudentNameFormat::SurnameOnly => {
                let nom_fmt = formats::data_cell(top_b, bot_b, 2, 2, row_bg);
                worksheet.write_with_format(row, 0, surname, &nom_fmt)?;
                1u16
            }
            crate::StudentNameFormat::FirstnameOnly => {
                let prenom_fmt = formats::data_cell(top_b, bot_b, 2, 2, row_bg);
                worksheet.write_with_format(row, 0, firstname, &prenom_fmt)?;
                1u16
            }
        };
        if show_emails {
            let data_fmt = formats::data_cell(top_b, bot_b, 2, 2, row_bg);
            if email.is_empty() {
                worksheet.write_with_format(row, c, "", &data_fmt)?;
            } else {
                let url = Url::new(format!("mailto:{email}")).set_text(&email);
                worksheet.write_url_with_format(row, c, url, &data_fmt)?;
            }
            c += 1;
        }
        if show_tel {
            let data_fmt = formats::data_cell(top_b, bot_b, 2, 2, row_bg);
            worksheet.write_with_format(row, c, &tel, &data_fmt)?;
            c += 1;
        }
        let _ = c;

        for (i, gl_id) in gl_ids.iter().enumerate() {
            let col = gl_start_col + i as u16;
            let (left_b, right_b) = gl_border(i, gl_count);
            let cell_fmt = formats::data_cell(top_b, bot_b, left_b, right_b, row_bg);

            let cell_text = student_groups
                .get(&(*gl_id, *student_id))
                .map(|&group_idx| {
                    group_names_map
                        .get(gl_id)
                        .map(|names| get_group_name(names, group_idx))
                        .unwrap_or_else(|| (group_idx + 1).to_string())
                })
                .unwrap_or_default();

            worksheet.write_with_format(row, col, &cell_text, &cell_fmt)?;
        }
    }

    // Column widths
    let mut c = match global.student_name_format {
        crate::StudentNameFormat::SurnameAndFirstname => {
            worksheet.set_column_width(0, 16)?;
            worksheet.set_column_width(1, 14)?;
            2u16
        }
        crate::StudentNameFormat::SurnameOnly => {
            worksheet.set_column_width(0, 16)?;
            1u16
        }
        crate::StudentNameFormat::FirstnameOnly => {
            worksheet.set_column_width(0, 14)?;
            1u16
        }
    };
    if show_emails {
        worksheet.set_column_width(c, 24)?;
        c += 1;
    }
    if show_tel {
        worksheet.set_column_width(c, 14)?;
        c += 1;
    }
    if gl_count > 0 {
        worksheet.set_column_range_width(c, c + gl_count as u16 - 1, 12)?;
    }

    Ok(gl_count)
}

pub fn build_all(
    worksheet: &mut Worksheet,
    params: &Parameters,
    colloscope: &Colloscope,
    global: &crate::GlobalConfig,
    show_emails: bool,
    show_tel: bool,
) -> Result<usize, Error> {
    let (group_lists, student_groups) = query_all(params, colloscope);
    build_internal(
        worksheet,
        params,
        global,
        show_emails,
        show_tel,
        &group_lists,
        &student_groups,
    )
}

pub fn build_automatic(
    worksheet: &mut Worksheet,
    params: &Parameters,
    colloscope: &Colloscope,
    global: &crate::GlobalConfig,
    show_emails: bool,
    show_tel: bool,
) -> Result<usize, Error> {
    let (group_lists, student_groups) = query_automatic(params, colloscope);
    build_internal(
        worksheet,
        params,
        global,
        show_emails,
        show_tel,
        &group_lists,
        &student_groups,
    )
}

pub fn build_prefilled(
    worksheet: &mut Worksheet,
    params: &Parameters,
    global: &crate::GlobalConfig,
    show_emails: bool,
    show_tel: bool,
) -> Result<usize, Error> {
    let (group_lists, student_groups) = query_prefilled(params);
    build_internal(
        worksheet,
        params,
        global,
        show_emails,
        show_tel,
        &group_lists,
        &student_groups,
    )
}

fn vertical_borders(row_idx: usize, count: usize) -> (u8, u8) {
    let is_first = row_idx == 0;
    let is_last = row_idx == count - 1;
    match (is_first, is_last) {
        (true, true) => (2, 2),
        (true, false) => (2, 1),
        (false, true) => (1, 2),
        (false, false) => (1, 1),
    }
}

fn gl_border(index: usize, count: usize) -> (u8, u8) {
    if count == 1 {
        (2, 2)
    } else if index == 0 {
        (2, 1)
    } else if index == count - 1 {
        (1, 2)
    } else {
        (1, 1)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use collomatique_state_colloscopes::group_lists::{
        GroupList, GroupListFilling, GroupListParameters, PrefilledGroup,
    };
    use collomatique_state_colloscopes::ids::{NewId, StudentId};
    use collomatique_state_colloscopes::{Data, GroupListOp, Op, StudentOp};
    use non_empty_string::NonEmptyString;

    use crate::test_util::{apply, build_and_parse, make_student};

    fn unwrap_student(id: Option<NewId>) -> StudentId {
        match id {
            Some(NewId::StudentId(id)) => id,
            other => panic!("expected StudentId, got {other:?}"),
        }
    }

    fn sample_data() -> Data {
        let mut data = Data::new();
        // Deliberately choose names where surname order != firstname order and
        // two students share a firstname ("Alice") to verify tie-breaking.
        let st_zola = unwrap_student(apply(
            &mut data,
            Op::Student(StudentOp::Add(make_student(
                "Zola",
                "Alice",
                Some("zola@example.com"),
                Some("0101"),
            ))),
        ));
        let st_alpha = unwrap_student(apply(
            &mut data,
            Op::Student(StudentOp::Add(make_student(
                "Alpha",
                "Zoé",
                Some("alpha@example.com"),
                Some("0202"),
            ))),
        ));
        let st_beta = unwrap_student(apply(
            &mut data,
            Op::Student(StudentOp::Add(make_student(
                "Beta",
                "Alice",
                Some("beta@example.com"),
                Some("0303"),
            ))),
        ));

        let gl = GroupList::new(
            GroupListParameters {
                name: "Maths".into(),
                group_names: vec![
                    Some(NonEmptyString::new("G-A".into()).unwrap()),
                    Some(NonEmptyString::new("G-B".into()).unwrap()),
                ],
                ..Default::default()
            },
            GroupListFilling::Prefilled {
                groups: vec![
                    PrefilledGroup {
                        students: BTreeSet::from([st_zola, st_alpha]),
                    },
                    PrefilledGroup {
                        students: BTreeSet::from([st_beta]),
                    },
                ],
            },
        )
        .unwrap();
        apply(&mut data, Op::GroupList(GroupListOp::Add(gl)));
        data
    }

    fn all_groups_config(data: &Data, format: crate::StudentNameFormat) -> crate::Config {
        let inner = data.get_inner_data();
        let mut ec = inner.export_config.clone();
        ec.colloscope_enabled = false;
        ec.all_groups_enabled = true;
        ec.all_groups_config.show_emails = true;
        ec.all_groups_config.show_tel = true;
        ec.automatic_groups_enabled = false;
        ec.prefilled_groups_enabled = false;
        ec.per_group_list_enabled = false;
        let mut cfg = crate::Config::from((&inner.display_config, &ec));
        cfg.global.student_name_format = format;
        cfg
    }

    #[test]
    fn surname_and_firstname_layout_sorting_borders_and_widths() {
        let data = sample_data();
        let cfg = all_groups_config(&data, crate::StudentNameFormat::SurnameAndFirstname);
        let wb = build_and_parse(data.get_inner_data(), &cfg);
        let ws = wb.sheet("Tous les groupes");

        // Headers
        assert_eq!(ws.value("A1"), Some("Nom"));
        assert_eq!(ws.value("B1"), Some("Prénom"));
        assert_eq!(ws.value("C1"), Some("Courriel"));
        assert_eq!(ws.value("D1"), Some("Téléphone"));
        assert_eq!(ws.value("E1"), Some("Maths"));

        // Header borders: Nom=(medium, thin), Prénom=(thin, medium), Courriel=(medium, medium)
        assert_eq!(ws.border("A1").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("A1").right.as_deref(), Some("thin"));
        assert_eq!(ws.border("B1").left.as_deref(), Some("thin"));
        assert_eq!(ws.border("B1").right.as_deref(), Some("medium"));
        assert_eq!(ws.border("C1").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("C1").right.as_deref(), Some("medium"));

        // Sorted by (surname, firstname): Alpha Zoé, Beta Alice, Zola Alice
        assert_eq!(ws.value("A2"), Some("Alpha"));
        assert_eq!(ws.value("B2"), Some("Zoé"));
        assert_eq!(ws.value("C2"), Some("alpha@example.com"));
        assert_eq!(ws.value("D2"), Some("0202"));
        assert_eq!(ws.value("E2"), Some("G-A"));

        assert_eq!(ws.value("A3"), Some("Beta"));
        assert_eq!(ws.value("B3"), Some("Alice"));
        assert_eq!(ws.value("E3"), Some("G-B"));

        assert_eq!(ws.value("A4"), Some("Zola"));
        assert_eq!(ws.value("B4"), Some("Alice"));
        assert_eq!(ws.value("E4"), Some("G-A"));

        // Data borders
        assert_eq!(ws.border("A2").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("A2").right.as_deref(), Some("thin"));
        assert_eq!(ws.border("B2").left.as_deref(), Some("thin"));
        assert_eq!(ws.border("B2").right.as_deref(), Some("medium"));

        // Column widths: 16, 14, 24, 14, 12 (rust_xlsxwriter adds font padding to widths)
        assert!((ws.col_width(0).unwrap() - 16.0).abs() < 1.0);
        assert!((ws.col_width(1).unwrap() - 14.0).abs() < 1.0);
        assert!((ws.col_width(2).unwrap() - 24.0).abs() < 1.0);
        assert!((ws.col_width(3).unwrap() - 14.0).abs() < 1.0);
        assert!((ws.col_width(4).unwrap() - 12.0).abs() < 1.0);
    }

    #[test]
    fn surname_only_layout_sorting_borders_and_widths() {
        let data = sample_data();
        let cfg = all_groups_config(&data, crate::StudentNameFormat::SurnameOnly);
        let wb = build_and_parse(data.get_inner_data(), &cfg);
        let ws = wb.sheet("Tous les groupes");

        // Headers shifted left by 1
        assert_eq!(ws.value("A1"), Some("Nom"));
        assert_eq!(ws.value("B1"), Some("Courriel"));
        assert_eq!(ws.value("C1"), Some("Téléphone"));
        assert_eq!(ws.value("D1"), Some("Maths"));
        assert_eq!(ws.value("E1"), None);

        // Single name column gets full medium left & right borders
        assert_eq!(ws.border("A1").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("A1").right.as_deref(), Some("medium"));
        assert_eq!(ws.border("B1").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("B1").right.as_deref(), Some("medium"));

        // Sorted by (surname, firstname): Alpha, Beta, Zola
        assert_eq!(ws.value("A2"), Some("Alpha"));
        assert_eq!(ws.value("B2"), Some("alpha@example.com"));
        assert_eq!(ws.value("C2"), Some("0202"));
        assert_eq!(ws.value("D2"), Some("G-A"));
        assert_eq!(ws.value("A3"), Some("Beta"));
        assert_eq!(ws.value("D3"), Some("G-B"));
        assert_eq!(ws.value("A4"), Some("Zola"));
        assert_eq!(ws.value("D4"), Some("G-A"));

        // Data row borders: full medium on single name column
        assert_eq!(ws.border("A2").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("A2").right.as_deref(), Some("medium"));

        // Column widths: 16, 24, 14, 12
        assert!((ws.col_width(0).unwrap() - 16.0).abs() < 1.0);
        assert!((ws.col_width(1).unwrap() - 24.0).abs() < 1.0);
        assert!((ws.col_width(2).unwrap() - 14.0).abs() < 1.0);
        assert!((ws.col_width(3).unwrap() - 12.0).abs() < 1.0);
    }

    #[test]
    fn firstname_only_layout_sorting_borders_and_widths() {
        let data = sample_data();
        let cfg = all_groups_config(&data, crate::StudentNameFormat::FirstnameOnly);
        let wb = build_and_parse(data.get_inner_data(), &cfg);
        let ws = wb.sheet("Tous les groupes");

        assert_eq!(ws.value("A1"), Some("Prénom"));
        assert_eq!(ws.value("B1"), Some("Courriel"));
        assert_eq!(ws.value("C1"), Some("Téléphone"));
        assert_eq!(ws.value("D1"), Some("Maths"));
        assert_eq!(ws.value("E1"), None);

        assert_eq!(ws.border("A1").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("A1").right.as_deref(), Some("medium"));

        // Sorted by (firstname, surname):
        // ("Alice", "Beta") -> ("Alice", "Zola") -> ("Zoé", "Alpha")
        assert_eq!(ws.value("A2"), Some("Alice"));
        assert_eq!(ws.value("B2"), Some("beta@example.com"));
        assert_eq!(ws.value("D2"), Some("G-B"));

        assert_eq!(ws.value("A3"), Some("Alice"));
        assert_eq!(ws.value("B3"), Some("zola@example.com"));
        assert_eq!(ws.value("D3"), Some("G-A"));

        assert_eq!(ws.value("A4"), Some("Zoé"));
        assert_eq!(ws.value("B4"), Some("alpha@example.com"));
        assert_eq!(ws.value("D4"), Some("G-A"));

        assert_eq!(ws.border("A2").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("A2").right.as_deref(), Some("medium"));

        // Column widths: 14, 24, 14, 12
        assert!((ws.col_width(0).unwrap() - 14.0).abs() < 1.0);
        assert!((ws.col_width(1).unwrap() - 24.0).abs() < 1.0);
        assert!((ws.col_width(2).unwrap() - 14.0).abs() < 1.0);
        assert!((ws.col_width(3).unwrap() - 12.0).abs() < 1.0);
    }
}
