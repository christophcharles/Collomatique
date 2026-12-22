use std::collections::HashMap;

use rust_xlsxwriter::{Url, Worksheet};

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::ids::{GroupListId, StudentId};

use crate::Error;
use crate::formats;
use crate::get_group_name;

type GroupListsAndMembers = (
    Vec<(GroupListId, String)>,
    HashMap<(GroupListId, StudentId), i64>,
);

fn collect_student_groups(params: &Parameters, colloscope: &Colloscope) -> GroupListsAndMembers {
    let mut group_lists: Vec<(GroupListId, String)> = Vec::new();
    let mut student_groups = HashMap::new();

    for (gl_id, placements) in colloscope.group_lists_iter() {
        let Some(gl) = params.group_lists.group_list_map.get(&gl_id) else {
            continue;
        };
        group_lists.push((gl_id, gl.params().name.clone()));
        for (student_id, group_number) in placements {
            student_groups.insert((gl_id, *student_id), *group_number as i64);
        }
    }
    group_lists.sort_by(|a, b| a.1.cmp(&b.1));

    (group_lists, student_groups)
}

pub fn build(
    worksheet: &mut Worksheet,
    params: &Parameters,
    colloscope: &Colloscope,
    global: &crate::GlobalConfig,
    show_emails: bool,
    show_tel: bool,
) -> Result<usize, Error> {
    let (group_lists, student_groups) = collect_student_groups(params, colloscope);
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
    use std::collections::BTreeMap;

    use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
    use collomatique_state_colloscopes::ids::{GroupListId, NewId, StudentId};
    use collomatique_state_colloscopes::{ColloscopeOp, Data, GroupListOp, Op, StudentOp};
    use non_empty_string::NonEmptyString;

    use crate::test_util::{apply, build_and_parse, make_student};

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

        let gl = GroupList::from_params(GroupListParameters {
            name: "Maths".into(),
            group_names: vec![
                Some(NonEmptyString::new("G-A".into()).unwrap()),
                Some(NonEmptyString::new("G-B".into()).unwrap()),
            ],
            ..Default::default()
        });
        let gl_id = unwrap_group_list(apply(&mut data, Op::GroupList(GroupListOp::Add(gl))));
        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetGroupList(
                gl_id,
                BTreeMap::from([(st_zola, 0), (st_alpha, 0), (st_beta, 1)]),
            )),
        );
        data
    }

    fn all_groups_config(data: &Data, format: crate::StudentNameFormat) -> crate::Config {
        let inner = data.get_inner_data();
        let mut ec = inner.export_config.clone();
        ec.colloscope_enabled = false;
        ec.all_groups_enabled = true;
        ec.all_groups_config.show_emails = true;
        ec.all_groups_config.show_tel = true;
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

    #[test]
    fn unassociated_list_and_student_outside_concerned_set_are_exported_and_empty_list_omitted() {
        use std::collections::BTreeSet;

        use collomatique_state_colloscopes::ids::{PeriodId, SubjectId};
        use collomatique_state_colloscopes::{AssignmentOp, PeriodOp, SubjectOp};

        use crate::test_util::make_subject;

        let mut data = Data::new();
        let p1: PeriodId = match apply(&mut data, Op::Period(PeriodOp::AddFront)) {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        };
        let s1: SubjectId = match apply(
            &mut data,
            Op::Subject(SubjectOp::AddAfter(None, make_subject("Maths", 1))),
        ) {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        };
        let st_in = unwrap_student(apply(
            &mut data,
            Op::Student(StudentOp::Add(make_student("Alpha", "Alice", None, None))),
        ));
        let st_out = unwrap_student(apply(
            &mut data,
            Op::Student(StudentOp::Add(make_student("Beta", "Bob", None, None))),
        ));
        // Only st_in is enrolled in (p1, s1); st_out is outside S(gl_assoc).
        apply(
            &mut data,
            Op::Assignment(AssignmentOp::SetRow(p1, s1, BTreeSet::from([st_in]))),
        );

        let gl_assoc = unwrap_group_list(apply(
            &mut data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Maths".into(),
                    group_names: vec![
                        Some(NonEmptyString::new("M1".into()).unwrap()),
                        Some(NonEmptyString::new("M2".into()).unwrap()),
                    ],
                    ..Default::default()
                },
            ))),
        ));
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(p1, s1, Some(gl_assoc))),
        );
        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetGroupList(
                gl_assoc,
                BTreeMap::from([(st_in, 0), (st_out, 1)]),
            )),
        );

        let gl_unassoc = unwrap_group_list(apply(
            &mut data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Option".into(),
                    group_names: vec![Some(NonEmptyString::new("O1".into()).unwrap())],
                    ..Default::default()
                },
            ))),
        ));
        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetGroupList(
                gl_unassoc,
                BTreeMap::from([(st_out, 0)]),
            )),
        );

        let gl_empty = unwrap_group_list(apply(
            &mut data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "Vide".into(),
                    group_names: vec![Some(NonEmptyString::new("V1".into()).unwrap())],
                    ..Default::default()
                },
            ))),
        ));
        apply(
            &mut data,
            Op::Colloscope(ColloscopeOp::SetGroupList(gl_empty, BTreeMap::new())),
        );

        let params = &data.get_inner_data().params;
        assert!(
            params
                .concerned_students_for_group_list(gl_assoc)
                .contains(&st_in)
        );
        assert!(
            !params
                .concerned_students_for_group_list(gl_assoc)
                .contains(&st_out)
        );
        assert!(
            params
                .concerned_students_for_group_list(gl_unassoc)
                .is_empty()
        );

        let cfg = all_groups_config(&data, crate::StudentNameFormat::SurnameAndFirstname);
        let wb = build_and_parse(data.get_inner_data(), &cfg);
        let ws = wb.sheet("Tous les groupes");

        // Columns: A=Nom, B=Prénom, C=Courriel, D=Téléphone, E=Maths, F=Option (Vide omitted)
        assert_eq!(ws.value("E1"), Some("Maths"));
        assert_eq!(ws.value("F1"), Some("Option"));
        assert_eq!(ws.value("G1"), None);

        // Alpha Alice (concerned by Maths, not in Option)
        assert_eq!(ws.value("A2"), Some("Alpha"));
        assert_eq!(ws.value("E2"), Some("M1"));
        assert_eq!(ws.value("F2"), Some(""));

        // Beta Bob (outside concerned set for Maths, placed in unassociated Option)
        assert_eq!(ws.value("A3"), Some("Beta"));
        assert_eq!(ws.value("E3"), Some("M2"));
        assert_eq!(ws.value("F3"), Some("O1"));
    }
}
