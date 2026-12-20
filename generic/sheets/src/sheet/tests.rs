use super::*;

fn date(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).unwrap()
}

fn time(hour: u32, minute: u32, second: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(hour, minute, second).unwrap()
}

#[test]
fn display_of_every_variant() {
    assert_eq!(Cell::Empty.to_string(), "");
    assert_eq!(Cell::text("Élève").to_string(), "Élève");
    assert_eq!(Cell::Int(12).to_string(), "12");
    assert_eq!(Cell::Float(12.5).to_string(), "12.5");
    assert_eq!(Cell::Bool(true).to_string(), "true");
    assert_eq!(Cell::Bool(false).to_string(), "false");
    assert_eq!(Cell::Date(date(2026, 8, 30)).to_string(), "2026-08-30");
    assert_eq!(Cell::Time(time(8, 30, 0)).to_string(), "08:30:00");
    assert_eq!(
        Cell::DateTime(date(2026, 8, 30).and_time(time(8, 30, 0))).to_string(),
        "2026-08-30 08:30:00"
    );
    assert_eq!(
        Cell::Duration(Duration::seconds(3 * 3600 + 5 * 60 + 7)).to_string(),
        "3:05:07"
    );
    assert_eq!(
        Cell::Duration(-Duration::seconds(90)).to_string(),
        "-0:01:30"
    );
    assert_eq!(Cell::Error("#DIV/0!".to_string()).to_string(), "#DIV/0!");
}

#[test]
fn a_whole_float_displays_like_an_integer() {
    assert_eq!(Cell::Float(12.0).to_string(), Cell::Int(12).to_string());
}

#[test]
fn empty_text_is_not_representable() {
    assert_eq!(Cell::text(""), Cell::Empty);
}

#[test]
fn empty_and_blank_cells_convert_to_nothing() {
    for cell in [Cell::Empty, Cell::text("   "), Cell::text("\t")] {
        assert_eq!(cell.to_text(), Ok(None), "{cell:?}");
        assert_eq!(cell.to_float(), Ok(None), "{cell:?}");
        assert_eq!(cell.to_int(), Ok(None), "{cell:?}");
        assert_eq!(cell.to_bool(), Ok(None), "{cell:?}");
        assert_eq!(cell.to_date(), Ok(None), "{cell:?}");
        assert_eq!(cell.to_time(), Ok(None), "{cell:?}");
        assert_eq!(cell.to_datetime(), Ok(None), "{cell:?}");
        assert_eq!(cell.to_duration(), Ok(None), "{cell:?}");
    }
}

#[test]
fn error_cells_never_convert_but_still_display() {
    let cell = Cell::Error("#DIV/0!".to_string());
    let expected = CellConvError::ErrorCell("#DIV/0!".to_string());
    assert_eq!(cell.to_text().unwrap_err(), expected);
    assert_eq!(cell.to_float().unwrap_err(), expected);
    assert_eq!(cell.to_int().unwrap_err(), expected);
    assert_eq!(cell.to_bool().unwrap_err(), expected);
    assert_eq!(cell.to_date().unwrap_err(), expected);
    assert_eq!(cell.to_time().unwrap_err(), expected);
    assert_eq!(cell.to_datetime().unwrap_err(), expected);
    assert_eq!(cell.to_duration().unwrap_err(), expected);
    assert_eq!(cell.to_string(), "#DIV/0!");
}

#[test]
fn to_text_trims_text_and_formats_every_typed_variant() {
    assert_eq!(
        Cell::text("  Éloïse  ").to_text(),
        Ok(Some("Éloïse".to_string()))
    );
    assert_eq!(Cell::text("\tNom\n").to_text(), Ok(Some("Nom".to_string())));
    assert_eq!(Cell::Int(12).to_text(), Ok(Some("12".to_string())));
    assert_eq!(Cell::Float(12.5).to_text(), Ok(Some("12.5".to_string())));
    assert_eq!(Cell::Float(12.0).to_text(), Ok(Some("12".to_string())));
    assert_eq!(Cell::Bool(true).to_text(), Ok(Some("true".to_string())));
    assert_eq!(Cell::Bool(false).to_text(), Ok(Some("false".to_string())));
    assert_eq!(
        Cell::Date(date(2026, 8, 30)).to_text(),
        Ok(Some("2026-08-30".to_string()))
    );
    assert_eq!(
        Cell::Time(time(8, 30, 0)).to_text(),
        Ok(Some("08:30:00".to_string()))
    );
    assert_eq!(
        Cell::DateTime(date(2026, 8, 30).and_time(time(8, 30, 0))).to_text(),
        Ok(Some("2026-08-30 08:30:00".to_string()))
    );
    assert_eq!(
        Cell::Duration(Duration::seconds(3 * 3600 + 5 * 60 + 7)).to_text(),
        Ok(Some("3:05:07".to_string()))
    );
    assert_eq!(
        Cell::Duration(-Duration::seconds(90)).to_text(),
        Ok(Some("-0:01:30".to_string()))
    );
}

#[test]
fn numbers_convert_whatever_the_document_stored() {
    assert_eq!(Cell::Int(12).to_int(), Ok(Some(12)));
    assert_eq!(Cell::Int(12).to_float(), Ok(Some(12.0)));
    assert_eq!(Cell::Float(12.5).to_float(), Ok(Some(12.5)));
    // xlsx stores every number as a float; an integer column still reads as one
    assert_eq!(Cell::Float(12.0).to_int(), Ok(Some(12)));
    assert_eq!(Cell::text("12").to_int(), Ok(Some(12)));
    assert_eq!(Cell::text(" 12 ").to_int(), Ok(Some(12)));
    assert_eq!(Cell::text("12,5").to_float(), Ok(Some(12.5)));
    assert_eq!(Cell::text("12.5").to_float(), Ok(Some(12.5)));
    assert_eq!(Cell::text("-3,25").to_float(), Ok(Some(-3.25)));
}

#[test]
fn a_fractional_number_is_not_an_integer() {
    assert_eq!(
        Cell::Float(12.5).to_int(),
        Err(CellConvError::Unconvertible {
            content: "12.5".to_string(),
            target: CellType::Int,
        })
    );
    assert!(Cell::text("12,5").to_int().is_err());
}

#[test]
fn text_that_is_not_a_number_is_an_error() {
    assert_eq!(
        Cell::text("douze").to_float(),
        Err(CellConvError::Unconvertible {
            content: "douze".to_string(),
            target: CellType::Float,
        })
    );
}

#[test]
fn booleans_read_in_french_too() {
    assert_eq!(Cell::Bool(true).to_bool(), Ok(Some(true)));
    for text in ["true", "TRUE", "vrai", "VRAI", "Vrai", "1"] {
        assert_eq!(Cell::text(text).to_bool(), Ok(Some(true)), "{text}");
    }
    for text in ["false", "FALSE", "faux", "FAUX", "0"] {
        assert_eq!(Cell::text(text).to_bool(), Ok(Some(false)), "{text}");
    }
    assert_eq!(Cell::Int(1).to_bool(), Ok(Some(true)));
    assert_eq!(Cell::Float(0.0).to_bool(), Ok(Some(false)));
    assert!(Cell::Int(2).to_bool().is_err());
    assert!(Cell::text("peut-être").to_bool().is_err());
}

#[test]
fn dates_read_in_iso_and_french_forms() {
    let expected = Ok(Some(date(2026, 8, 30)));
    assert_eq!(Cell::Date(date(2026, 8, 30)).to_date(), expected);
    assert_eq!(Cell::text("2026-08-30").to_date(), expected);
    assert_eq!(Cell::text("30/08/2026").to_date(), expected);
    assert_eq!(Cell::text(" 30/08/2026 ").to_date(), expected);
    assert_eq!(Cell::text("3/8/2026").to_date(), Ok(Some(date(2026, 8, 3))));
    assert_eq!(
        Cell::DateTime(date(2026, 8, 30).and_time(time(8, 30, 0))).to_date(),
        expected
    );
    assert!(Cell::text("le 30 août").to_date().is_err());
}

#[test]
fn a_bare_number_is_never_a_date() {
    for cell in [Cell::Int(45899), Cell::Float(45899.0), Cell::text("45899")] {
        assert!(cell.to_date().is_err(), "{cell:?}");
        assert!(cell.to_datetime().is_err(), "{cell:?}");
    }
}

#[test]
fn times_read_in_iso_and_french_forms() {
    let expected = Ok(Some(time(8, 30, 0)));
    assert_eq!(Cell::Time(time(8, 30, 0)).to_time(), expected);
    assert_eq!(Cell::text("08:30:00").to_time(), expected);
    assert_eq!(Cell::text("8:30").to_time(), expected);
    assert_eq!(Cell::text("8h30").to_time(), expected);
    assert_eq!(Cell::text("8H30").to_time(), expected);
    assert_eq!(Cell::text("8h").to_time(), Ok(Some(time(8, 0, 0))));
    assert_eq!(
        Cell::DateTime(date(2026, 8, 30).and_time(time(8, 30, 0))).to_time(),
        expected
    );
    assert!(Cell::text("midi").to_time().is_err());
}

#[test]
fn datetimes_combine_the_date_and_time_forms() {
    let expected = Ok(Some(date(2026, 8, 30).and_time(time(8, 30, 0))));
    assert_eq!(Cell::text("2026-08-30 08:30:00").to_datetime(), expected);
    assert_eq!(Cell::text("2026-08-30T08:30").to_datetime(), expected);
    assert_eq!(Cell::text("30/08/2026 8h30").to_datetime(), expected);
    assert_eq!(
        Cell::Date(date(2026, 8, 30)).to_datetime(),
        Ok(Some(date(2026, 8, 30).and_time(time(0, 0, 0))))
    );
    assert_eq!(
        Cell::text("30/08/2026").to_datetime(),
        Ok(Some(date(2026, 8, 30).and_time(time(0, 0, 0))))
    );
}

#[test]
fn durations_read_from_text() {
    assert_eq!(
        Cell::Duration(Duration::minutes(90)).to_duration(),
        Ok(Some(Duration::minutes(90)))
    );
    assert_eq!(
        Cell::text("1:30").to_duration(),
        Ok(Some(Duration::minutes(90)))
    );
    assert_eq!(
        Cell::text("1:30:15").to_duration(),
        Ok(Some(Duration::seconds(90 * 60 + 15)))
    );
    assert!(Cell::text("1:75").to_duration().is_err());
    assert!(Cell::text("une heure").to_duration().is_err());
}

#[test]
fn a_time_and_a_short_duration_read_as_each_other() {
    // The same 12:00 cell is a time in one file format and a duration in
    // another, and neither document says which was meant.
    assert_eq!(
        Cell::Duration(Duration::hours(12)).to_time(),
        Ok(Some(time(12, 0, 0)))
    );
    assert_eq!(
        Cell::Time(time(12, 0, 0)).to_duration(),
        Ok(Some(Duration::hours(12)))
    );
    assert_eq!(
        Cell::Duration(Duration::zero()).to_time(),
        Ok(Some(time(0, 0, 0)))
    );

    // A duration that does not fit in a day is no time of day.
    assert!(Cell::Duration(Duration::hours(25)).to_time().is_err());
    assert!(Cell::Duration(Duration::hours(24)).to_time().is_err());
    assert!(Cell::Duration(-Duration::minutes(1)).to_time().is_err());
}

fn sheet() -> Sheet {
    // Two columns of the original document, and a header row that is row 0 —
    // so the data rows start at 1.
    Sheet::new(
        vec![
            (ColId::new(0), Some("Nom".to_string())),
            (ColId::new(1), Some("Groupe".to_string())),
            (ColId::new(2), None),
        ],
        vec![
            (
                RowId::new(1),
                vec![Cell::text("Éloïse"), Cell::Int(1), Cell::Empty],
            ),
            (
                RowId::new(2),
                vec![Cell::text("Bruno"), Cell::Int(2), Cell::text("noté")],
            ),
            (
                RowId::new(3),
                vec![Cell::text("Camille"), Cell::Int(1), Cell::Empty],
            ),
        ],
    )
    .unwrap()
}

#[test]
fn cells_reachable_by_identity_and_by_position() {
    let sheet = sheet();
    assert_eq!(sheet.row_count(), 3);
    assert_eq!(sheet.column_count(), 3);
    assert_eq!(
        sheet.get(RowId::new(1), ColId::new(0)),
        Some(&Cell::text("Éloïse"))
    );
    assert_eq!(sheet.at(0, 0), Some(&Cell::text("Éloïse")));
    assert_eq!(sheet.get(RowId::new(3), ColId::new(1)), Some(&Cell::Int(1)));
    assert_eq!(sheet.at(2, 1), Some(&Cell::Int(1)));
    assert_eq!(sheet.get(RowId::new(0), ColId::new(0)), None);
    assert_eq!(sheet.at(3, 0), None);
    assert_eq!(sheet.row_id_at(0), Some(RowId::new(1)));
    assert_eq!(sheet.row_position(RowId::new(3)), Some(2));
    assert_eq!(sheet.row_position(RowId::new(7)), None);
    assert_eq!(sheet.column_id_at(2), Some(ColId::new(2)));
    assert_eq!(sheet.column_position(ColId::new(1)), Some(1));
}

#[test]
fn headers_may_be_missing_or_repeated() {
    let sheet = sheet();
    assert_eq!(
        sheet.headers().collect::<Vec<_>>(),
        vec![Some("Nom"), Some("Groupe"), None]
    );
    assert_eq!(sheet.header(ColId::new(0)), Some("Nom"));
    assert_eq!(sheet.header(ColId::new(2)), None);
    assert_eq!(sheet.column_with_header("Nom"), Ok(ColId::new(0)));
    assert_eq!(
        sheet.column_with_header("Prénom"),
        Err(HeaderLookupError::NotFound("Prénom".to_string()))
    );

    let repeated = Sheet::new(
        vec![
            (ColId::new(0), Some("Note".to_string())),
            (ColId::new(1), Some("Note".to_string())),
        ],
        vec![(RowId::new(1), vec![Cell::Int(12), Cell::Int(15)])],
    )
    .unwrap();
    assert_eq!(
        repeated.columns_with_header("Note").collect::<Vec<_>>(),
        vec![ColId::new(0), ColId::new(1)]
    );
    assert_eq!(
        repeated.column_with_header("Note"),
        Err(HeaderLookupError::Ambiguous {
            header: "Note".to_string(),
            count: 2,
        })
    );
}

#[test]
fn searching_sees_the_displayed_content() {
    let sheet = sheet();
    assert_eq!(
        sheet.rows_where(ColId::new(1), |v| v == "1"),
        vec![RowId::new(1), RowId::new(3)]
    );
    assert_eq!(sheet.rows_where(ColId::new(9), |_| true), vec![]);
    assert_eq!(
        sheet.cells_where(|v| v.starts_with('B')),
        vec![(RowId::new(2), ColId::new(0))]
    );
    assert_eq!(
        sheet.cells_where(|v| v.is_empty()),
        vec![
            (RowId::new(1), ColId::new(2)),
            (RowId::new(3), ColId::new(2))
        ]
    );
}

#[test]
fn a_subtable_keeps_the_identities_and_the_sheet_order() {
    let sheet = sheet();
    let extract = sheet
        .subtable(
            &[RowId::new(3), RowId::new(1)],
            &[ColId::new(2), ColId::new(0)],
        )
        .unwrap();

    assert_eq!(
        extract.row_ids().collect::<Vec<_>>(),
        vec![RowId::new(1), RowId::new(3)]
    );
    assert_eq!(
        extract.column_ids().collect::<Vec<_>>(),
        vec![ColId::new(0), ColId::new(2)]
    );
    assert_eq!(
        extract.headers().collect::<Vec<_>>(),
        vec![Some("Nom"), None]
    );
    // the same identity reaches the same cell in the extract as in the sheet
    assert_eq!(
        extract.get(RowId::new(3), ColId::new(0)),
        sheet.get(RowId::new(3), ColId::new(0))
    );
    assert_eq!(extract.at(1, 0), Some(&Cell::text("Camille")));
}

#[test]
fn a_subtable_of_unknown_rows_or_columns_is_an_error() {
    let sheet = sheet();
    assert_eq!(
        sheet.subtable(&[RowId::new(9)], &[ColId::new(0)]),
        Err(SubtableError::UnknownRow(RowId::new(9)))
    );
    assert_eq!(
        sheet.subtable(&[RowId::new(1)], &[ColId::new(9)]),
        Err(SubtableError::UnknownColumn(ColId::new(9)))
    );
}

#[test]
fn ill_formed_sheets_are_refused() {
    assert_eq!(
        Sheet::new(vec![(ColId::new(0), None), (ColId::new(0), None)], vec![]),
        Err(SheetBuildError::DuplicateColumn(ColId::new(0)))
    );
    assert_eq!(
        Sheet::new(
            vec![(ColId::new(0), None)],
            vec![
                (RowId::new(1), vec![Cell::Empty]),
                (RowId::new(1), vec![Cell::Empty]),
            ]
        ),
        Err(SheetBuildError::DuplicateRow(RowId::new(1)))
    );
    assert_eq!(
        Sheet::new(
            vec![(ColId::new(0), None), (ColId::new(1), None)],
            vec![(RowId::new(1), vec![Cell::Empty])]
        ),
        Err(SheetBuildError::RowWidthMismatch {
            row: RowId::new(1),
            found: 1,
            expected: 2,
        })
    );
}

#[test]
fn promote_header_row_drops_banner_rows_and_preserves_identities() {
    let raw = Sheet::new(
        vec![
            (ColId::new(0), None),
            (ColId::new(1), None),
            (ColId::new(2), None),
        ],
        vec![
            (
                RowId::new(0),
                vec![Cell::text("Lycée Henri-IV"), Cell::Empty, Cell::Empty],
            ),
            (RowId::new(1), vec![Cell::Empty, Cell::Empty, Cell::Empty]),
            (
                RowId::new(2),
                vec![Cell::text("  Nom  "), Cell::Int(2026), Cell::text("   ")],
            ),
            (
                RowId::new(3),
                vec![Cell::text("Éloïse"), Cell::Int(1), Cell::Empty],
            ),
            (
                RowId::new(4),
                vec![Cell::text("Bruno"), Cell::Int(2), Cell::text("noté")],
            ),
        ],
    )
    .unwrap();

    let promoted = raw.promote_header_row(RowId::new(2)).unwrap();
    assert_eq!(
        promoted.column_ids().collect::<Vec<_>>(),
        vec![ColId::new(0), ColId::new(1), ColId::new(2)]
    );
    assert_eq!(
        promoted.headers().collect::<Vec<_>>(),
        vec![Some("Nom"), Some("2026"), None]
    );
    assert_eq!(
        promoted.row_ids().collect::<Vec<_>>(),
        vec![RowId::new(3), RowId::new(4)]
    );
    assert_eq!(
        promoted.get(RowId::new(3), ColId::new(0)),
        Some(&Cell::text("Éloïse"))
    );
    assert_eq!(
        promoted.get(RowId::new(4), ColId::new(2)),
        Some(&Cell::text("noté"))
    );
}

#[test]
fn promote_header_row_replaces_existing_headers() {
    let existing = sheet();
    // Row 1 has ["Éloïse", 1, Empty]; column 2 already had None, column 0 and 1 had headers.
    // Let's also test replacing a previously non-empty header with None.
    let with_all_headers = Sheet::new(
        vec![
            (ColId::new(0), Some("Old0".to_string())),
            (ColId::new(1), Some("Old1".to_string())),
            (ColId::new(2), Some("Old2".to_string())),
        ],
        vec![
            (
                RowId::new(1),
                vec![Cell::text("Nom"), Cell::Empty, Cell::text("   ")],
            ),
            (
                RowId::new(2),
                vec![Cell::text("Bruno"), Cell::Int(2), Cell::text("noté")],
            ),
        ],
    )
    .unwrap();

    let promoted = with_all_headers.promote_header_row(RowId::new(1)).unwrap();
    assert_eq!(
        promoted.headers().collect::<Vec<_>>(),
        vec![Some("Nom"), None, None]
    );
    assert_eq!(promoted.row_ids().collect::<Vec<_>>(), vec![RowId::new(2)]);

    let promoted_existing = existing.promote_header_row(RowId::new(1)).unwrap();
    assert_eq!(
        promoted_existing.headers().collect::<Vec<_>>(),
        vec![Some("Éloïse"), Some("1"), None]
    );
    assert_eq!(
        promoted_existing.row_ids().collect::<Vec<_>>(),
        vec![RowId::new(2), RowId::new(3)]
    );
}

#[test]
fn promote_last_row_leaves_zero_data_rows() {
    let sheet = sheet();
    let promoted = sheet.promote_header_row(RowId::new(3)).unwrap();
    assert_eq!(
        promoted.headers().collect::<Vec<_>>(),
        vec![Some("Camille"), Some("1"), None]
    );
    assert_eq!(promoted.row_count(), 0);
    assert_eq!(promoted.row_ids().collect::<Vec<_>>(), vec![]);
}

#[test]
fn promote_header_row_rejects_unknown_row_and_empty_sheet() {
    let sheet = sheet();
    assert_eq!(
        sheet.promote_header_row(RowId::new(0)),
        Err(HeaderRowError::UnknownRow(RowId::new(0)))
    );
    assert_eq!(
        sheet.promote_header_row(RowId::new(99)),
        Err(HeaderRowError::UnknownRow(RowId::new(99)))
    );

    let empty = Sheet::new(vec![(ColId::new(0), None)], vec![]).unwrap();
    assert_eq!(
        empty.promote_header_row(RowId::new(0)),
        Err(HeaderRowError::UnknownRow(RowId::new(0)))
    );
}

#[test]
fn promote_header_row_preserves_sparse_ids_from_subtable() {
    let raw = Sheet::new(
        vec![
            (ColId::new(0), None),
            (ColId::new(1), None),
            (ColId::new(2), None),
            (ColId::new(3), None),
        ],
        vec![
            (
                RowId::new(0),
                vec![Cell::text("Banner"), Cell::Empty, Cell::Empty, Cell::Empty],
            ),
            (
                RowId::new(2),
                vec![
                    Cell::text("Skip"),
                    Cell::text("Prénom"),
                    Cell::text("Skip2"),
                    Cell::text("Note"),
                ],
            ),
            (
                RowId::new(5),
                vec![
                    Cell::text("x"),
                    Cell::text("Alice"),
                    Cell::text("y"),
                    Cell::Int(18),
                ],
            ),
            (
                RowId::new(9),
                vec![
                    Cell::text("x"),
                    Cell::text("Bob"),
                    Cell::text("y"),
                    Cell::Int(15),
                ],
            ),
        ],
    )
    .unwrap();

    let sub = raw
        .subtable(
            &[RowId::new(2), RowId::new(5), RowId::new(9)],
            &[ColId::new(1), ColId::new(3)],
        )
        .unwrap();

    let promoted = sub.promote_header_row(RowId::new(2)).unwrap();
    assert_eq!(
        promoted.column_ids().collect::<Vec<_>>(),
        vec![ColId::new(1), ColId::new(3)]
    );
    assert_eq!(
        promoted.headers().collect::<Vec<_>>(),
        vec![Some("Prénom"), Some("Note")]
    );
    assert_eq!(
        promoted.row_ids().collect::<Vec<_>>(),
        vec![RowId::new(5), RowId::new(9)]
    );
    assert_eq!(
        promoted.get(RowId::new(5), ColId::new(1)),
        Some(&Cell::text("Alice"))
    );
    assert_eq!(
        promoted.get(RowId::new(9), ColId::new(3)),
        Some(&Cell::Int(15))
    );
}
