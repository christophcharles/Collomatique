use std::collections::BTreeMap;

use rust_xlsxwriter::{Url, Worksheet};

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::group_lists::GroupListFilling;
use collomatique_state_colloscopes::ids::{GroupListId, StudentId};

use crate::Error;
use crate::formats;
use crate::get_group_name;

pub fn build(
    worksheet: &mut Worksheet,
    params: &Parameters,
    colloscope: &Colloscope,
    global: &crate::GlobalConfig,
    gl_id: GroupListId,
    gl_name: &str,
    show_emails: bool,
    show_tel: bool,
) -> Result<(), Error> {
    let bg = global.background_color.to_xlsx();
    let stripe = global
        .stripes_color
        .as_ref()
        .map(|c| c.to_xlsx())
        .unwrap_or(bg);

    let group_list = params.group_lists.group_list_map.get(&gl_id);

    // 1. Group names for this group list
    let group_names: Vec<String> = group_list.map(crate::group_names_vec).unwrap_or_default();

    // 2. Students per group (both automatic and prefilled sources)
    let mut members: Vec<(i64, StudentId)> = Vec::new();
    if let Some(placements) = colloscope.group_list(gl_id) {
        for (student_id, group_number) in placements {
            members.push((*group_number as i64, *student_id));
        }
    }
    if let Some(GroupListFilling::Prefilled { groups }) = group_list.map(|gl| gl.filling()) {
        for (group_index, group) in groups.iter().enumerate() {
            for student_id in &group.students {
                members.push((group_index as i64, *student_id));
            }
        }
    }

    // 3. Build data structure: group_index -> list of (surname, firstname, email, tel),
    //    sorted by name within each group
    let mut groups: BTreeMap<i64, Vec<(String, String, String, String)>> = BTreeMap::new();
    for (group_idx, student_id) in members {
        let Some(student) = params.students.student_map.get(&student_id) else {
            continue;
        };
        let desc = &student.desc;
        groups.entry(group_idx).or_default().push((
            desc.surname.clone(),
            desc.firstname.clone(),
            desc.email
                .as_ref()
                .map(|e| e.to_string())
                .unwrap_or_default(),
            desc.tel.as_ref().map(|t| t.to_string()).unwrap_or_default(),
        ));
    }
    for students in groups.values_mut() {
        students.sort_by(|a, b| {
            crate::cmp_student_names(&a.0, &a.1, &b.0, &b.1, global.student_name_format)
        });
    }

    // 4. Title row
    let header_fmt = formats::header(bg);
    let mut col_headers: Vec<&str> = match global.student_name_format {
        crate::StudentNameFormat::SurnameAndFirstname => vec!["Groupe", "Nom", "Prénom"],
        crate::StudentNameFormat::SurnameOnly => vec!["Groupe", "Nom"],
        crate::StudentNameFormat::FirstnameOnly => vec!["Groupe", "Prénom"],
    };
    if show_emails {
        col_headers.push("Courriel");
    }
    if show_tel {
        col_headers.push("Téléphone");
    }
    let last_col = col_headers.len() as u16 - 1;
    worksheet.merge_range(0, 0, 0, last_col, gl_name, &header_fmt)?;

    // 5. Header row
    for (col, name) in col_headers.iter().enumerate() {
        let fmt = match (global.student_name_format, col) {
            (crate::StudentNameFormat::SurnameAndFirstname, 1) => formats::header_cell(2, 1, bg),
            (crate::StudentNameFormat::SurnameAndFirstname, 2) => formats::header_cell(1, 2, bg),
            _ => formats::header(bg),
        };
        worksheet.write_with_format(1, col as u16, *name, &fmt)?;
    }

    // 6. Write rows
    let mut current_row: u32 = 2;
    let group_count = groups.len();

    for (display_idx, (group_idx, students)) in groups.iter().enumerate() {
        let name = get_group_name(&group_names, *group_idx);
        let student_count = students.len();
        let row_bg = if display_idx % 2 == 0 { stripe } else { bg };

        let is_last_group = display_idx == group_count - 1;

        for (student_idx, (surname, firstname, email, tel)) in students.iter().enumerate() {
            let is_first_in_group = student_idx == 0;
            let is_last_in_group = student_idx == student_count - 1;

            // Horizontal borders: medium between groups, thin within
            let top_b: u8 = if is_first_in_group { 2 } else { 1 };
            let bottom_b: u8 = if is_last_in_group && is_last_group {
                2
            } else if is_last_in_group {
                // Will be overridden by next group's top, but set medium for last row of group
                2
            } else {
                1
            };

            // Col 0: group name (merged or single), with mailto link if emails exist
            if is_first_in_group {
                let emails: Vec<&str> = students
                    .iter()
                    .map(|(_, _, email, _)| email.as_str())
                    .filter(|e| !e.is_empty())
                    .collect();

                let group_fmt = formats::data_cell(top_b, bottom_b, 2, 2, row_bg);
                if student_count > 1 {
                    let merge_bottom_b: u8 = if is_last_group { 2 } else { 2 };
                    let merge_fmt = formats::data_cell(top_b, merge_bottom_b, 2, 2, row_bg);
                    worksheet.merge_range(
                        current_row,
                        0,
                        current_row + student_count as u32 - 1,
                        0,
                        &name,
                        &merge_fmt,
                    )?;
                    if !emails.is_empty() && show_emails {
                        let mailto = format!("mailto:{}", emails.join(","));
                        let url = Url::new(mailto).set_text(&name);
                        worksheet.write_url_with_format(current_row, 0, url, &merge_fmt)?;
                    }
                } else if !emails.is_empty() && show_emails {
                    let mailto = format!("mailto:{}", emails.join(","));
                    let url = Url::new(mailto).set_text(&name);
                    worksheet.write_url_with_format(current_row, 0, url, &group_fmt)?;
                } else {
                    worksheet.write_with_format(current_row, 0, &name, &group_fmt)?;
                }
            }

            // Cols 1+: student name column(s), (email), (telephone)
            let mut c = match global.student_name_format {
                crate::StudentNameFormat::SurnameAndFirstname => {
                    let nom_fmt = formats::data_cell(top_b, bottom_b, 2, 1, row_bg);
                    let prenom_fmt = formats::data_cell(top_b, bottom_b, 1, 2, row_bg);
                    worksheet.write_with_format(current_row, 1, surname, &nom_fmt)?;
                    worksheet.write_with_format(current_row, 2, firstname, &prenom_fmt)?;
                    3u16
                }
                crate::StudentNameFormat::SurnameOnly => {
                    let nom_fmt = formats::data_cell(top_b, bottom_b, 2, 2, row_bg);
                    worksheet.write_with_format(current_row, 1, surname, &nom_fmt)?;
                    2u16
                }
                crate::StudentNameFormat::FirstnameOnly => {
                    let prenom_fmt = formats::data_cell(top_b, bottom_b, 2, 2, row_bg);
                    worksheet.write_with_format(current_row, 1, firstname, &prenom_fmt)?;
                    2u16
                }
            };
            if show_emails {
                let data_fmt = formats::data_cell(top_b, bottom_b, 2, 2, row_bg);
                if email.is_empty() {
                    worksheet.write_with_format(current_row, c, "", &data_fmt)?;
                } else {
                    let url = Url::new(format!("mailto:{email}")).set_text(email);
                    worksheet.write_url_with_format(current_row, c, url, &data_fmt)?;
                }
                c += 1;
            }
            if show_tel {
                let data_fmt = formats::data_cell(top_b, bottom_b, 2, 2, row_bg);
                worksheet.write_with_format(current_row, c, tel, &data_fmt)?;
                c += 1;
            }
            let _ = c;

            current_row += 1;
        }
    }

    // Column widths
    worksheet.set_column_width(0, 14)?;
    let mut c = match global.student_name_format {
        crate::StudentNameFormat::SurnameAndFirstname => {
            worksheet.set_column_width(1, 16)?;
            worksheet.set_column_width(2, 14)?;
            3u16
        }
        crate::StudentNameFormat::SurnameOnly => {
            worksheet.set_column_width(1, 16)?;
            2u16
        }
        crate::StudentNameFormat::FirstnameOnly => {
            worksheet.set_column_width(1, 14)?;
            2u16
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
    let _ = c;

    Ok(())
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
        // Put 3 students in group 0 to test sorting + tie-breaking inside a group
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
                group_names: vec![Some(NonEmptyString::new("Groupe 1".into()).unwrap())],
                ..Default::default()
            },
            GroupListFilling::Prefilled {
                groups: vec![PrefilledGroup {
                    students: BTreeSet::from([st_zola, st_alpha, st_beta]),
                }],
            },
        )
        .unwrap();
        apply(&mut data, Op::GroupList(GroupListOp::Add(gl)));
        data
    }

    fn per_group_list_config(
        data: &Data,
        format: crate::StudentNameFormat,
        show_emails: bool,
        show_tel: bool,
    ) -> crate::Config {
        let inner = data.get_inner_data();
        let mut ec = inner.export_config.clone();
        ec.colloscope_enabled = false;
        ec.all_groups_enabled = false;
        ec.automatic_groups_enabled = false;
        ec.prefilled_groups_enabled = false;
        ec.per_group_list_enabled = true;
        ec.per_group_list_config.show_emails = show_emails;
        ec.per_group_list_config.show_tel = show_tel;
        let mut cfg = crate::Config::from((&inner.display_config, &ec));
        cfg.global.student_name_format = format;
        cfg
    }

    #[test]
    fn surname_and_firstname_with_and_without_email() {
        let data = sample_data();

        // With emails & tel
        let cfg = per_group_list_config(
            &data,
            crate::StudentNameFormat::SurnameAndFirstname,
            true,
            true,
        );
        let wb = build_and_parse(data.get_inner_data(), &cfg);
        let ws = wb.sheet("Maths");

        assert!(ws.has_merge("A1:E1"));
        assert_eq!(ws.value("A1"), Some("Maths"));
        assert_eq!(ws.value("A2"), Some("Groupe"));
        assert_eq!(ws.value("B2"), Some("Nom"));
        assert_eq!(ws.value("C2"), Some("Prénom"));
        assert_eq!(ws.value("D2"), Some("Courriel"));
        assert_eq!(ws.value("E2"), Some("Téléphone"));

        // Borders on header row
        assert_eq!(ws.border("A2").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("A2").right.as_deref(), Some("medium"));
        assert_eq!(ws.border("B2").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("B2").right.as_deref(), Some("thin"));
        assert_eq!(ws.border("C2").left.as_deref(), Some("thin"));
        assert_eq!(ws.border("C2").right.as_deref(), Some("medium"));
        assert_eq!(ws.border("D2").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("D2").right.as_deref(), Some("medium"));

        // Data sorted by (surname, firstname)
        assert!(ws.has_merge("A3:A5"));
        assert_eq!(ws.value("A3"), Some("Groupe 1"));
        assert_eq!(ws.value("B3"), Some("Alpha"));
        assert_eq!(ws.value("C3"), Some("Zoé"));
        assert_eq!(ws.value("D3"), Some("alpha@example.com"));
        assert_eq!(ws.value("E3"), Some("0202"));
        assert_eq!(ws.value("B4"), Some("Beta"));
        assert_eq!(ws.value("C4"), Some("Alice"));
        assert_eq!(ws.value("B5"), Some("Zola"));
        assert_eq!(ws.value("C5"), Some("Alice"));

        assert_eq!(ws.border("B3").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("B3").right.as_deref(), Some("thin"));
        assert_eq!(ws.border("C3").left.as_deref(), Some("thin"));
        assert_eq!(ws.border("C3").right.as_deref(), Some("medium"));

        // Widths: 14, 16, 14, 24, 14
        assert!((ws.col_width(0).unwrap() - 14.0).abs() < 1.0);
        assert!((ws.col_width(1).unwrap() - 16.0).abs() < 1.0);
        assert!((ws.col_width(2).unwrap() - 14.0).abs() < 1.0);
        assert!((ws.col_width(3).unwrap() - 24.0).abs() < 1.0);
        assert!((ws.col_width(4).unwrap() - 14.0).abs() < 1.0);

        // Without emails & tel -> merge shrinks to A1:C1
        let cfg_no_email = per_group_list_config(
            &data,
            crate::StudentNameFormat::SurnameAndFirstname,
            false,
            false,
        );
        let wb2 = build_and_parse(data.get_inner_data(), &cfg_no_email);
        let ws2 = wb2.sheet("Maths");
        assert!(ws2.has_merge("A1:C1"));
        assert_eq!(ws2.value("D2"), None);
    }

    #[test]
    fn surname_only_with_and_without_email() {
        let data = sample_data();

        // With emails
        let cfg = per_group_list_config(&data, crate::StudentNameFormat::SurnameOnly, true, false);
        let wb = build_and_parse(data.get_inner_data(), &cfg);
        let ws = wb.sheet("Maths");

        assert!(ws.has_merge("A1:C1"));
        assert_eq!(ws.value("A2"), Some("Groupe"));
        assert_eq!(ws.value("B2"), Some("Nom"));
        assert_eq!(ws.value("C2"), Some("Courriel"));
        assert_eq!(ws.value("D2"), None);

        // No residual thin border on col 1 (Nom) or col 2 (Courriel)
        assert_eq!(ws.border("B2").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("B2").right.as_deref(), Some("medium"));
        assert_eq!(ws.border("C2").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("C2").right.as_deref(), Some("medium"));

        // Data sorted by (surname, firstname)
        assert_eq!(ws.value("B3"), Some("Alpha"));
        assert_eq!(ws.value("C3"), Some("alpha@example.com"));
        assert_eq!(ws.value("B4"), Some("Beta"));
        assert_eq!(ws.value("C4"), Some("beta@example.com"));
        assert_eq!(ws.value("B5"), Some("Zola"));
        assert_eq!(ws.value("C5"), Some("zola@example.com"));

        assert_eq!(ws.border("B3").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("B3").right.as_deref(), Some("medium"));
        assert_eq!(ws.border("C3").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("C3").right.as_deref(), Some("medium"));

        // Widths: 14, 16, 24
        assert!((ws.col_width(0).unwrap() - 14.0).abs() < 1.0);
        assert!((ws.col_width(1).unwrap() - 16.0).abs() < 1.0);
        assert!((ws.col_width(2).unwrap() - 24.0).abs() < 1.0);

        // Without emails -> merge shrinks to A1:B1
        let cfg_no_email =
            per_group_list_config(&data, crate::StudentNameFormat::SurnameOnly, false, false);
        let wb2 = build_and_parse(data.get_inner_data(), &cfg_no_email);
        let ws2 = wb2.sheet("Maths");
        assert!(ws2.has_merge("A1:B1"));
        assert_eq!(ws2.value("C2"), None);
    }

    #[test]
    fn firstname_only_with_and_without_email() {
        let data = sample_data();

        // With emails
        let cfg =
            per_group_list_config(&data, crate::StudentNameFormat::FirstnameOnly, true, false);
        let wb = build_and_parse(data.get_inner_data(), &cfg);
        let ws = wb.sheet("Maths");

        assert!(ws.has_merge("A1:C1"));
        assert_eq!(ws.value("A2"), Some("Groupe"));
        assert_eq!(ws.value("B2"), Some("Prénom"));
        assert_eq!(ws.value("C2"), Some("Courriel"));
        assert_eq!(ws.value("D2"), None);

        // No residual thin border on col 1 or col 2
        assert_eq!(ws.border("B2").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("B2").right.as_deref(), Some("medium"));
        assert_eq!(ws.border("C2").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("C2").right.as_deref(), Some("medium"));

        // Data sorted by (firstname, surname): ("Alice", "Beta"), ("Alice", "Zola"), ("Zoé", "Alpha")
        assert_eq!(ws.value("B3"), Some("Alice"));
        assert_eq!(ws.value("C3"), Some("beta@example.com"));
        assert_eq!(ws.value("B4"), Some("Alice"));
        assert_eq!(ws.value("C4"), Some("zola@example.com"));
        assert_eq!(ws.value("B5"), Some("Zoé"));
        assert_eq!(ws.value("C5"), Some("alpha@example.com"));

        assert_eq!(ws.border("B3").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("B3").right.as_deref(), Some("medium"));
        assert_eq!(ws.border("C3").left.as_deref(), Some("medium"));
        assert_eq!(ws.border("C3").right.as_deref(), Some("medium"));

        // Widths: 14, 14, 24
        assert!((ws.col_width(0).unwrap() - 14.0).abs() < 1.0);
        assert!((ws.col_width(1).unwrap() - 14.0).abs() < 1.0);
        assert!((ws.col_width(2).unwrap() - 24.0).abs() < 1.0);

        // Without emails -> merge shrinks to A1:B1
        let cfg_no_email =
            per_group_list_config(&data, crate::StudentNameFormat::FirstnameOnly, false, false);
        let wb2 = build_and_parse(data.get_inner_data(), &cfg_no_email);
        let ws2 = wb2.sheet("Maths");
        assert!(ws2.has_merge("A1:B1"));
        assert_eq!(ws2.value("C2"), None);
    }
}
