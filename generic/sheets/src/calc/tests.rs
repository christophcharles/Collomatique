use super::*;

use calamine::CellErrorType;
use chrono::{Duration, NaiveDate, NaiveTime};

/// The two fixtures hold the same table, saved by LibreOffice in both formats.
const FIXTURES: [&str; 2] = ["eleves.ods", "eleves.xlsx"];

fn open(name: &str) -> CalcWorkbook {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    CalcWorkbook::open(&path).unwrap()
}

fn with_header() -> CalcOptions {
    CalcOptions {
        first_row_is_header: true,
    }
}

fn date(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).unwrap()
}

#[test]
fn the_sheets_are_listed_in_document_order() {
    for name in FIXTURES {
        let book = open(name);
        assert_eq!(book.sheet_names(), ["Élèves", "Notes"], "{name}");
    }
}

#[test]
fn a_missing_sheet_is_an_error() {
    let mut book = open("eleves.ods");
    let error = book.read_sheet(2, &with_header()).unwrap_err();

    assert!(
        matches!(error, CalcError::NoSuchSheet { index: 2, count: 2 }),
        "{error:?}"
    );
}

#[test]
fn the_header_and_the_shape_are_the_same_in_both_formats() {
    for name in FIXTURES {
        let mut book = open(name);
        let sheet = book.read_sheet(0, &with_header()).unwrap();

        assert_eq!(sheet.column_count(), 6, "{name}");
        // Six pupils, and the header is not one of them.
        assert_eq!(sheet.row_count(), 6, "{name}");
        assert_eq!(
            sheet.headers().collect::<Vec<_>>(),
            [
                Some("Prénom"),
                Some("Nom"),
                Some("Nombre de frères et sœurs"),
                Some("Moyenne de Terminale"),
                Some("Date de naissance"),
                Some("Maths expertes"),
            ],
            "{name}"
        );
        // The header is row 0 of the document, so the pupils start at row 1.
        assert_eq!(sheet.row_id_at(0), Some(RowId::new(1)), "{name}");
        assert_eq!(
            sheet.get(RowId::new(1), ColId::new(0)),
            Some(&Cell::text("AUVERGNAT")),
            "{name}"
        );
    }
}

#[test]
fn numbers_are_floats_in_both_formats_and_integers_through_the_accessor() {
    for name in FIXTURES {
        let mut book = open(name);
        let sheet = book.read_sheet(0, &with_header()).unwrap();

        // Neither format stores an integer type: LibreOffice writes 2 as a
        // float in ods just as Excel does in xlsx.
        let count = sheet.get(RowId::new(1), ColId::new(2)).unwrap();
        assert_eq!(count, &Cell::Float(2.0), "{name}");
        assert_eq!(count.to_string(), "2", "{name}");
        assert_eq!(count.to_int(), Ok(Some(2)), "{name}");

        let average = sheet.get(RowId::new(1), ColId::new(3)).unwrap();
        assert_eq!(average, &Cell::Float(12.5), "{name}");
        assert_eq!(average.to_float(), Ok(Some(12.5)), "{name}");
    }
}

#[test]
fn dates_and_booleans_read_alike_in_both_formats() {
    for name in FIXTURES {
        let mut book = open(name);
        let sheet = book.read_sheet(0, &with_header()).unwrap();

        let birthday = sheet.get(RowId::new(1), ColId::new(4)).unwrap();
        assert_eq!(birthday, &Cell::Date(date(2007, 1, 1)), "{name}");
        assert_eq!(birthday.to_string(), "2007-01-01", "{name}");

        let option = sheet.get(RowId::new(1), ColId::new(5)).unwrap();
        assert_eq!(option, &Cell::Bool(true), "{name}");
        assert_eq!(option.to_bool(), Ok(Some(true)), "{name}");
        assert_eq!(
            sheet.get(RowId::new(2), ColId::new(5)),
            Some(&Cell::Bool(false)),
            "{name}"
        );
    }
}

#[test]
fn a_time_reads_the_same_although_the_two_formats_store_it_differently() {
    let options = CalcOptions {
        first_row_is_header: false,
    };
    let noon = NaiveTime::from_hms_opt(12, 0, 0).unwrap();

    // ods keeps a time as a duration and forgets it was a time of day; xlsx
    // keeps the number format and so knows. Faithful to each, and the same
    // answer through the accessor either way.
    let mut ods = open("eleves.ods");
    let ods = ods.read_sheet(1, &options).unwrap();
    assert_eq!(
        ods.get(RowId::new(0), ColId::new(4)),
        Some(&Cell::Duration(Duration::hours(12)))
    );

    let mut xlsx = open("eleves.xlsx");
    let xlsx = xlsx.read_sheet(1, &options).unwrap();
    assert_eq!(
        xlsx.get(RowId::new(0), ColId::new(4)),
        Some(&Cell::Time(noon))
    );

    for sheet in [&ods, &xlsx] {
        let cell = sheet.get(RowId::new(0), ColId::new(4)).unwrap();
        assert_eq!(cell.to_time(), Ok(Some(noon)));
        assert_eq!(cell.to_duration(), Ok(Some(Duration::hours(12))));
        // And the text column beside it is read by the same accessor.
        let written = sheet.get(RowId::new(0), ColId::new(3)).unwrap();
        assert_eq!(written, &Cell::text("8h"));
        assert_eq!(
            written.to_time(),
            Ok(Some(NaiveTime::from_hms_opt(8, 0, 0).unwrap()))
        );
    }
}

#[test]
fn a_sheet_may_have_no_header_row() {
    for name in FIXTURES {
        let mut book = open(name);
        let sheet = book
            .read_sheet(
                1,
                &CalcOptions {
                    first_row_is_header: false,
                },
            )
            .unwrap();

        assert_eq!(sheet.row_count(), 4, "{name}");
        assert!(sheet.headers().all(|header| header.is_none()), "{name}");
        assert_eq!(
            sheet.get(RowId::new(0), ColId::new(0)),
            Some(&Cell::text("AUVERGNAT")),
            "{name}"
        );
    }
}

#[test]
fn an_empty_cell_stays_where_a_short_row_is_padded() {
    for name in FIXTURES {
        let mut book = open(name);
        let sheet = book.read_sheet(0, &with_header()).unwrap();

        // A hole in the middle of a row: the pupil has no birthday written.
        assert_eq!(
            sheet.get(RowId::new(5), ColId::new(4)),
            Some(&Cell::Empty),
            "{name}"
        );
        assert_eq!(
            sheet.get(RowId::new(5), ColId::new(5)),
            Some(&Cell::Bool(false)),
            "{name}"
        );
        // The last row stops early in the document and is padded to the width.
        assert_eq!(
            sheet.row(RowId::new(6)),
            Some(
                [
                    Cell::text("ZORGLUB"),
                    Cell::text("Bulgroz"),
                    Cell::Float(0.0),
                    Cell::Float(12.3),
                    Cell::Empty,
                    Cell::Empty,
                ]
                .as_slice()
            ),
            "{name}"
        );
    }
}

fn range(start: (u32, u32), end: (u32, u32), values: &[((u32, u32), Data)]) -> Range<Data> {
    let mut range = Range::new(start, end);
    for (position, value) in values {
        range.set_value(*position, value.clone());
    }
    range
}

#[test]
fn trailing_empty_rows_and_columns_are_trimmed_but_not_the_holes() {
    // What a spreadsheet leaves behind once the user deletes what they typed
    // outside the table.
    let range = range(
        (0, 0),
        (4, 4),
        &[
            ((0, 0), Data::String("Nom".to_string())),
            ((0, 1), Data::String("Groupe".to_string())),
            ((1, 0), Data::String("Dupont".to_string())),
            ((2, 1), Data::String("B".to_string())),
        ],
    );

    let sheet = sheet_from_range(&range, &with_header());

    assert_eq!(sheet.column_count(), 2);
    assert_eq!(sheet.row_count(), 2);
    // The hole left by the missing group of Dupont is data, and stays.
    assert_eq!(sheet.get(RowId::new(1), ColId::new(1)), Some(&Cell::Empty));
    assert_eq!(
        sheet.get(RowId::new(2), ColId::new(1)),
        Some(&Cell::text("B"))
    );
}

#[test]
fn an_empty_sheet_reads_as_an_empty_table() {
    let sheet = sheet_from_range(&Range::new((0, 0), (9, 9)), &with_header());

    assert_eq!(sheet.column_count(), 0);
    assert_eq!(sheet.row_count(), 0);
}

#[test]
fn a_table_that_starts_away_from_the_corner_keeps_the_numbers_of_the_document() {
    let range = range(
        (4, 2),
        (5, 3),
        &[
            ((4, 2), Data::String("Nom".to_string())),
            ((4, 3), Data::String("Groupe".to_string())),
            ((5, 2), Data::String("Dupont".to_string())),
            ((5, 3), Data::String("A".to_string())),
        ],
    );

    let sheet = sheet_from_range(&range, &with_header());

    // The header sits on row 5 of the spreadsheet, in columns C and D.
    assert_eq!(
        sheet.column_ids().collect::<Vec<_>>(),
        [ColId::new(2), ColId::new(3)]
    );
    assert_eq!(sheet.row_ids().collect::<Vec<_>>(), [RowId::new(5)]);
    assert_eq!(sheet.header(ColId::new(2)), Some("Nom"));
    assert_eq!(
        sheet.get(RowId::new(5), ColId::new(3)),
        Some(&Cell::text("A"))
    );
}

#[test]
fn every_kind_of_value_calamine_reads_becomes_a_cell() {
    let iso_date = "2026-08-30";
    let iso_datetime = "2026-08-30T08:30:00";

    let cases = [
        (Data::Empty, Cell::Empty),
        (Data::String("Élève".to_string()), Cell::text("Élève")),
        (Data::String(String::new()), Cell::Empty),
        (Data::Int(12), Cell::Int(12)),
        (Data::Float(12.5), Cell::Float(12.5)),
        (Data::Bool(true), Cell::Bool(true)),
        (
            Data::DateTimeIso(iso_date.to_string()),
            Cell::Date(date(2026, 8, 30)),
        ),
        (
            Data::DateTimeIso(iso_datetime.to_string()),
            Cell::DateTime(date(2026, 8, 30).and_hms_opt(8, 30, 0).unwrap()),
        ),
        (
            Data::DurationIso("PT1H30M00S".to_string()),
            Cell::Duration(Duration::minutes(90)),
        ),
        (
            Data::Error(CellErrorType::Div0),
            Cell::Error("#DIV/0!".to_string()),
        ),
    ];

    for (data, expected) in cases {
        assert_eq!(cell_from_data(&data), expected, "{data:?}");
    }
}

#[test]
fn a_spreadsheet_serial_becomes_a_date_a_time_or_both() {
    use calamine::{ExcelDateTime, ExcelDateTimeType};

    let serial =
        |value, kind| cell_from_data(&Data::DateTime(ExcelDateTime::new(value, kind, false)));

    assert_eq!(
        serial(39083.0, ExcelDateTimeType::DateTime),
        Cell::Date(date(2007, 1, 1))
    );
    assert_eq!(
        serial(0.5, ExcelDateTimeType::DateTime),
        Cell::Time(NaiveTime::from_hms_opt(12, 0, 0).unwrap())
    );
    assert_eq!(
        serial(39083.5, ExcelDateTimeType::DateTime),
        Cell::DateTime(date(2007, 1, 1).and_hms_opt(12, 0, 0).unwrap())
    );
    // A cell the document itself formats as a duration stays one, however long.
    assert_eq!(
        serial(1.5, ExcelDateTimeType::TimeDelta),
        Cell::Duration(Duration::hours(36))
    );
}
