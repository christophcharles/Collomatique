use super::*;

fn options(delimiter: u8, first_row_is_header: bool) -> CsvOptions {
    CsvOptions {
        encoding: encoding_rs::UTF_8,
        delimiter,
        first_row_is_header,
    }
}

#[test]
fn every_field_is_text_or_empty() {
    let sheet = read_csv(b"Dupont;;12,5\n", &options(b';', false)).unwrap();

    assert_eq!(sheet.column_count(), 3);
    assert_eq!(sheet.row_count(), 1);
    assert_eq!(sheet.at(0, 0), Some(&Cell::text("Dupont")));
    assert_eq!(sheet.at(0, 1), Some(&Cell::Empty));
    assert_eq!(sheet.at(0, 2), Some(&Cell::text("12,5")));
    // Typing is the accessors' job, not the importer's.
    assert_eq!(sheet.at(0, 2).unwrap().to_float(), Ok(Some(12.5)));
}

#[test]
fn a_header_row_still_counts_as_a_row_of_the_document() {
    let bytes = b"Nom;Groupe\nDupont;A\nMartin;B\n";

    let sheet = read_csv(bytes, &options(b';', true)).unwrap();
    assert_eq!(sheet.row_count(), 2);
    assert_eq!(
        sheet.headers().collect::<Vec<_>>(),
        vec![Some("Nom"), Some("Groupe")]
    );
    // The header is row 0 of the file, so the first data row is row 1 and
    // turning the header off later does not renumber anything.
    assert_eq!(sheet.row_id_at(0), Some(RowId::new(1)));
    assert_eq!(sheet.column_with_header("Groupe"), Ok(ColId::new(1)));
    assert_eq!(
        sheet.get(RowId::new(2), ColId::new(0)),
        Some(&Cell::text("Martin"))
    );

    let sheet = read_csv(bytes, &options(b';', false)).unwrap();
    assert_eq!(sheet.row_count(), 3);
    assert_eq!(sheet.headers().collect::<Vec<_>>(), vec![None, None]);
    assert_eq!(
        sheet.get(RowId::new(0), ColId::new(0)),
        Some(&Cell::text("Nom"))
    );
}

#[test]
fn the_delimiter_is_the_callers_choice() {
    let sheet = read_csv(b"Nom\tGroupe\n", &options(b'\t', false)).unwrap();
    assert_eq!(sheet.at(0, 0), Some(&Cell::text("Nom")));
    assert_eq!(sheet.at(0, 1), Some(&Cell::text("Groupe")));

    let sheet = read_csv(b"\"Dupont, Jean\";A\n", &options(b';', false)).unwrap();
    assert_eq!(sheet.at(0, 0), Some(&Cell::text("Dupont, Jean")));
    assert_eq!(sheet.at(0, 1), Some(&Cell::text("A")));
}

#[test]
fn accented_exports_read_in_their_own_encoding() {
    let bytes = b"Pr\xe9nom;\xc9l\xe8ve\n";

    let sheet = read_csv(
        bytes,
        &CsvOptions {
            encoding: encoding_rs::WINDOWS_1252,
            delimiter: b';',
            first_row_is_header: true,
        },
    )
    .unwrap();
    assert_eq!(
        sheet.headers().collect::<Vec<_>>(),
        vec![Some("Prénom"), Some("Élève")]
    );

    // Read with the wrong encoding the file is mojibake, never a failure: the
    // preview shows it and the user picks another encoding.
    let sheet = read_csv(bytes, &options(b';', true)).unwrap();
    assert!(sheet.header(ColId::new(0)).unwrap().contains('\u{fffd}'));
}

#[test]
fn a_byte_order_mark_never_reaches_the_first_header() {
    let sheet = read_csv(b"\xef\xbb\xbfNom;Groupe\n", &options(b';', true)).unwrap();

    assert_eq!(sheet.header(ColId::new(0)), Some("Nom"));
}

#[test]
fn the_chosen_encoding_wins_over_the_byte_order_mark() {
    let sheet = read_csv(
        b"\xef\xbb\xbfNom;Groupe\n",
        &CsvOptions {
            encoding: encoding_rs::WINDOWS_1252,
            delimiter: b';',
            first_row_is_header: true,
        },
    )
    .unwrap();

    assert_eq!(sheet.header(ColId::new(0)), Some("ï»¿Nom"));
}

#[test]
fn ragged_rows_are_padded_never_refused() {
    let sheet = read_csv(
        b"Nom;Groupe\nDupont;A;interne\nMartin\n",
        &options(b';', true),
    )
    .unwrap();

    assert_eq!(sheet.column_count(), 3);
    assert_eq!(
        sheet.headers().collect::<Vec<_>>(),
        [Some("Nom"), Some("Groupe"), None]
    );
    assert_eq!(
        sheet.row(RowId::new(1)),
        Some([Cell::text("Dupont"), Cell::text("A"), Cell::text("interne")].as_slice())
    );
    assert_eq!(
        sheet.row(RowId::new(2)),
        Some([Cell::text("Martin"), Cell::Empty, Cell::Empty].as_slice())
    );
}

#[test]
fn an_empty_header_cell_leaves_its_column_headerless() {
    let sheet = read_csv(b"Nom;;Groupe\nDupont;x;A\n", &options(b';', true)).unwrap();

    assert_eq!(
        sheet.headers().collect::<Vec<_>>(),
        [Some("Nom"), None, Some("Groupe")]
    );
    assert_eq!(sheet.column_with_header("Groupe"), Ok(ColId::new(2)));
}

#[test]
fn an_empty_document_is_an_empty_sheet() {
    for first_row_is_header in [false, true] {
        let sheet = read_csv(b"", &options(b';', first_row_is_header)).unwrap();
        assert_eq!(sheet.column_count(), 0);
        assert_eq!(sheet.row_count(), 0);
    }
}
