import datetime
import pathlib

import collomatique as clm


def expect_error(exc_type, fn, *args, **kwargs):
    try:
        fn(*args, **kwargs)
    except exc_type as err:
        return err
    except Exception as err:
        raise AssertionError(
            f"expected {exc_type.__name__}, got {type(err).__name__}: {err}"
        ) from err
    raise AssertionError(f"expected {exc_type.__name__}, but call succeeded")


# ---------------------------------------------------------------------------
# 1. CSV: UTF-8 BOM, default ';' delimiter, all cell types & conversions
# ---------------------------------------------------------------------------
# Accepts both pathlib.Path and str.
sheet_bom = clm.open_sheet(pathlib.Path(csv_utf8_bom))
assert isinstance(sheet_bom, clm.Sheet)
assert sheet_bom.column_count == 10
assert sheet_bom.row_count == 3
assert len(sheet_bom) == 3
assert sheet_bom.headers == (
    "Prénom",
    "Nom",
    "Entier",
    "Flottant",
    "Bool",
    "Date",
    "Heure",
    "DateHeure",
    "Durée",
    None,
)
assert sheet_bom.column_index("Prénom") == 0
assert sheet_bom.column_index("Durée") == 8
expect_error(KeyError, sheet_bom.column_index, "Inconnue")

# Also works with a plain str path.
sheet_bom_str = clm.open_sheet(str(csv_utf8_bom))
assert sheet_bom_str.headers == sheet_bom.headers
assert len(sheet_bom_str) == len(sheet_bom)

# Repr & immutability / no direct constructors.
assert "Sheet" in repr(sheet_bom)
assert "rows=3" in repr(sheet_bom)
assert "columns=10" in repr(sheet_bom)
expect_error(TypeError, clm.Sheet)
expect_error(TypeError, clm.SheetRow)
expect_error(TypeError, clm.SheetCell)
expect_error(AttributeError, setattr, sheet_bom, "row_count", 99)

# Row iteration & indexing (positive, negative, OOB).
row_iter = iter(sheet_bom)
assert iter(row_iter) is row_iter
rows_list = list(row_iter)
assert len(rows_list) == 3
assert [r.line_number for r in rows_list] == [2, 3, 4]
assert sheet_bom[0].line_number == 2
assert sheet_bom[-1].line_number == 4
assert sheet_bom[-3].line_number == 2
expect_error(IndexError, lambda: sheet_bom[3])
expect_error(IndexError, lambda: sheet_bom[-4])
expect_error(IndexError, lambda: sheet_bom[10**100])
expect_error(IndexError, lambda: sheet_bom[-(10**100)])
expect_error(TypeError, lambda: sheet_bom[True])
expect_error(TypeError, lambda: sheet_bom[False])
expect_error(TypeError, lambda: sheet_bom["0"])
expect_error(TypeError, lambda: sheet_bom[1.5])

# Row 0: full set of typed values parsed from CSV text.
r0 = sheet_bom[0]
assert isinstance(r0, clm.SheetRow)
assert len(r0) == 10
assert r0.line_number == 2
assert "SheetRow" in repr(r0)
assert "line=2" in repr(r0)
expect_error(AttributeError, setattr, r0, "line_number", 1)

cell_iter = iter(r0)
assert iter(cell_iter) is cell_iter
cells_r0 = list(cell_iter)
assert len(cells_r0) == 10
assert all(isinstance(c, clm.SheetCell) for c in cells_r0)

assert r0["Prénom"].is_empty is False
assert str(r0["Prénom"]) == "  Éléonore  "
assert r0["Prénom"].to_text() == "Éléonore"
assert "SheetCell" in repr(r0["Prénom"])
expect_error(AttributeError, setattr, r0["Prénom"], "is_empty", True)

assert r0["Nom"].to_text() == "Dupont"
assert r0[1].to_text() == "Dupont"
assert r0[-9].to_text() == "Dupont"

assert r0["Entier"].to_int() == 42
assert r0["Entier"].to_float() == 42.0
assert r0["Flottant"].to_float() == 12.5
expect_error(ValueError, r0["Flottant"].to_int)
assert r0["Bool"].to_bool() is True
assert r0["Date"].to_date() == datetime.date(2007, 1, 1)
assert r0["Date"].to_datetime() == datetime.datetime(2007, 1, 1, 0, 0, 0)
assert r0["Heure"].to_time() == datetime.time(8, 30, 0)
assert r0["Heure"].to_duration() == datetime.timedelta(hours=8, minutes=30)
assert r0["DateHeure"].to_datetime() == datetime.datetime(2007, 1, 1, 8, 30, 15)
expect_error(ValueError, r0["DateHeure"].to_date)
expect_error(ValueError, r0["DateHeure"].to_time)
assert r0["Durée"].to_duration() == datetime.timedelta(hours=1, minutes=30, seconds=45)
assert r0[9].to_text() == "extra"

# Row 1: French date, 'faux' bool, '8h' time, negative duration, whitespace-only text.
r1 = sheet_bom[1]
assert r1["Prénom"].is_empty is False  # whitespace-only text cell is not RawCell::Empty
assert r1["Prénom"].to_text() is None
assert r1["Prénom"].to_int() is None
assert r1["Nom"].to_text() == "Martin"
assert r1["Entier"].to_int() == -7
assert r1["Flottant"].to_float() == 3.25
assert r1["Bool"].to_bool() is False
assert r1["Date"].to_date() == datetime.date(2008, 12, 31)
assert r1["Heure"].to_time() == datetime.time(8, 0, 0)
assert r1["DateHeure"].to_datetime() == datetime.datetime(2008, 12, 31, 14, 15, 0)
assert r1["Durée"].to_duration() == datetime.timedelta(minutes=-15)
assert r1[-1].is_empty is True

# Row 2: empty cells & invalid conversions.
r2 = sheet_bom[2]
assert r2["Prénom"].is_empty is True
assert str(r2["Prénom"]) == ""
assert "empty" in repr(r2["Prénom"])
assert r2["Prénom"].to_text() is None
assert r2["Prénom"].to_int() is None
assert r2["Prénom"].to_float() is None
assert r2["Prénom"].to_bool() is None
assert r2["Prénom"].to_date() is None
assert r2["Prénom"].to_time() is None
assert r2["Prénom"].to_datetime() is None
assert r2["Prénom"].to_duration() is None

expect_error(ValueError, r2["Entier"].to_int)
expect_error(ValueError, r2["Flottant"].to_float)
expect_error(ValueError, r2["Bool"].to_bool)
expect_error(ValueError, r2["Date"].to_date)
expect_error(ValueError, r2["Heure"].to_time)
expect_error(ValueError, r2["DateHeure"].to_datetime)
expect_error(ValueError, r2["Durée"].to_duration)

# Row __contains__, __getitem__, get().
assert "Prénom" in r0
assert "Inconnue" not in r0
assert 0 not in r0
assert None not in r0
assert True not in r0

assert r0.get("Nom").to_text() == "Dupont"
assert r0.get("Inconnue") is None
assert r0.get("Inconnue", "défaut") == "défaut"
assert r0.get(1).to_text() == "Dupont"
assert r0.get(-1).to_text() == "extra"
assert r0.get(99) is None
assert r0.get(99, "oob") == "oob"
assert r0.get(-99, "oob") == "oob"
assert r0.get(10**100, "huge") == "huge"

expect_error(KeyError, lambda: r0["Inconnue"])
expect_error(IndexError, lambda: r0[10])
expect_error(IndexError, lambda: r0[-11])
expect_error(IndexError, lambda: r0[10**100])
expect_error(TypeError, lambda: r0[True])
expect_error(TypeError, lambda: r0[False])
expect_error(TypeError, lambda: r0[1.5])
expect_error(TypeError, lambda: r0[None])
expect_error(TypeError, r0.get, True)
expect_error(TypeError, r0.get, False)
expect_error(TypeError, r0.get, 1.5)
expect_error(TypeError, r0.get, None)

# ---------------------------------------------------------------------------
# 2. CSV: Windows-1252 (explicit & auto-detected) and custom delimiters
# ---------------------------------------------------------------------------
sheet_win_explicit = clm.open_sheet(csv_win1252, encoding=" cp1252 ", delimiter=",")
assert sheet_win_explicit.headers == ("Prénom", "Ville")
assert sheet_win_explicit[0]["Prénom"].to_text() == "Chloé"
assert sheet_win_explicit[0]["Ville"].to_text() == "Épinal"
assert sheet_win_explicit[1]["Prénom"].to_text() == "Jérôme"
assert sheet_win_explicit[1]["Ville"].to_text() == "Besançon"

# Auto-detected Windows-1252 on enough accented French text.
sheet_win_auto = clm.open_sheet(csv_win1252, delimiter=",")
assert sheet_win_auto.headers == ("Prénom", "Ville")
assert sheet_win_auto[0]["Prénom"].to_text() == "Chloé"

# Tab-delimited CSV.
sheet_tsv = clm.open_sheet(csv_tsv, delimiter="\t")
assert sheet_tsv.headers == ("Nom", "Groupe")
assert sheet_tsv[0]["Nom"].to_text() == "Dupont"
assert sheet_tsv[0]["Groupe"].to_text() == "G1"

# ---------------------------------------------------------------------------
# 3. CSV: preamble with header_row=3, header_row=None, and rows=...
# ---------------------------------------------------------------------------
sheet_preamble = clm.open_sheet(csv_preamble, header_row=3)
assert sheet_preamble.headers == ("Nom", "Classe")
assert len(sheet_preamble) == 3
assert [r.line_number for r in sheet_preamble] == [4, 5, 6]
assert [r["Nom"].to_text() for r in sheet_preamble] == ["Alpha", "Beta", "Gamma"]

sheet_preamble_filtered = clm.open_sheet(csv_preamble, header_row=3, rows="4, 6")
assert sheet_preamble_filtered.headers == ("Nom", "Classe")
assert [r.line_number for r in sheet_preamble_filtered] == [4, 6]
assert [r["Nom"].to_text() for r in sheet_preamble_filtered] == ["Alpha", "Gamma"]

sheet_no_header = clm.open_sheet(csv_preamble, header_row=None)
assert sheet_no_header.headers == (None, None)
assert len(sheet_no_header) == 6
assert sheet_no_header[0].line_number == 1
assert sheet_no_header[0][0].to_text() == "Export Collomatique"

# ---------------------------------------------------------------------------
# 4. CSV: duplicate headers and empty file
# ---------------------------------------------------------------------------
sheet_dup = clm.open_sheet(csv_dup_headers)
assert sheet_dup.headers == ("Nom", "Note", "Note")
assert sheet_dup.column_index("Nom") == 0
expect_error(ValueError, sheet_dup.column_index, "Note")
dup_row = sheet_dup[0]
assert "Note" in dup_row
assert "Nom" in dup_row
expect_error(ValueError, lambda: dup_row["Note"])
expect_error(ValueError, dup_row.get, "Note")
expect_error(ValueError, dup_row.get, "Note", "fallback")
assert dup_row[1].to_int() == 14
assert dup_row[2].to_int() == 17

sheet_empty = clm.open_sheet(csv_empty)
assert sheet_empty.column_count == 0
assert sheet_empty.row_count == 0
assert len(sheet_empty) == 0
assert sheet_empty.headers == ()
assert list(sheet_empty) == []
expect_error(IndexError, lambda: sheet_empty[0])

# ---------------------------------------------------------------------------
# 5. Calc workbooks (.ods and .xlsx, including uppercase extension)
# ---------------------------------------------------------------------------
expected_headers = (
    "Prénom",
    "Nom",
    "Nombre de frères et sœurs",
    "Moyenne de Terminale",
    "Date de naissance",
    "Maths expertes",
)

for calc_path in (fixture_ods, fixture_xlsx, upper_xlsx):
    # Default sheet (index 0: "Élèves"), str and Path.
    s_default = clm.open_sheet(calc_path)
    assert s_default.column_count == 6
    assert s_default.row_count == 6
    assert len(s_default) == 6
    assert s_default.headers == expected_headers
    assert [r.line_number for r in s_default] == [2, 3, 4, 5, 6, 7]

    first = s_default[0]
    assert first["Prénom"].to_text() == "AUVERGNAT"
    assert first["Nombre de frères et sœurs"].to_int() == 2
    assert first["Moyenne de Terminale"].to_float() == 12.5
    assert first["Date de naissance"].to_date() == datetime.date(2007, 1, 1)
    assert first["Maths expertes"].to_bool() is True
    assert s_default[1]["Maths expertes"].to_bool() is False

    # Empty hole in row 5 (line_number 6).
    assert s_default[4]["Date de naissance"].is_empty is True
    assert s_default[4]["Date de naissance"].to_date() is None
    assert s_default[4]["Maths expertes"].to_bool() is False

    # Sheet by int index and by exact sheet name.
    s_by_int = clm.open_sheet(pathlib.Path(calc_path), sheet=0)
    s_by_name = clm.open_sheet(str(calc_path), sheet="Élèves")
    assert s_by_int.headers == expected_headers
    assert s_by_name.headers == expected_headers
    assert len(s_by_int) == 6
    assert len(s_by_name) == 6

    # Second sheet ("Notes") with header_row=None.
    notes_idx = clm.open_sheet(calc_path, sheet=1, header_row=None)
    notes_name = clm.open_sheet(calc_path, sheet="Notes", header_row=None)
    assert len(notes_idx) == 4
    assert len(notes_name) == 4
    assert all(h is None for h in notes_idx.headers)
    assert notes_idx[0].line_number == 1
    assert notes_idx[0][0].to_text() == "AUVERGNAT"
    assert notes_idx[0][3].to_time() == datetime.time(8, 0, 0)
    assert notes_idx[0][4].to_time() == datetime.time(12, 0, 0)
    assert notes_idx[0][4].to_duration() == datetime.timedelta(hours=12)

    # header_row=2 promotes line 2 (AUVERGNAT...) to headers.
    promoted = clm.open_sheet(calc_path, header_row=2)
    assert promoted.headers[0] == "AUVERGNAT"
    assert len(promoted) == 5
    assert [r.line_number for r in promoted] == [3, 4, 5, 6, 7]

    # Row filtering by 1-based line numbers.
    filtered = clm.open_sheet(calc_path, rows="2, 4-5, 7")
    assert filtered.headers == expected_headers
    assert [r.line_number for r in filtered] == [2, 4, 5, 7]
    assert filtered[0]["Prénom"].to_text() == "AUVERGNAT"
    assert filtered[-1]["Prénom"].to_text() == "ZORGLUB"

    # Row filter matching no data rows keeps headers and 0 rows.
    no_match = clm.open_sheet(calc_path, rows="99")
    assert no_match.headers == expected_headers
    assert len(no_match) == 0

# ---------------------------------------------------------------------------
# 6. Validation errors BEFORE disk I/O (using nonexistent paths!)
# ---------------------------------------------------------------------------
expect_error(ValueError, clm.open_sheet, missing_xlsx, encoding="utf-8")
expect_error(ValueError, clm.open_sheet, missing_ods, delimiter=",")
expect_error(ValueError, clm.open_sheet, missing_csv, sheet=0)
expect_error(ValueError, clm.open_sheet, missing_csv, sheet="Élèves")
expect_error(ValueError, clm.open_sheet, missing_csv, encoding="utf-8", sheet=0)
expect_error(ValueError, clm.open_sheet, missing_xlsx, encoding="utf-8", sheet=0)

expect_error(ValueError, clm.open_sheet, missing_csv, header_row=0)
expect_error(ValueError, clm.open_sheet, missing_csv, header_row=-3)
expect_error(ValueError, clm.open_sheet, missing_xlsx, header_row=0)
expect_error(ValueError, clm.open_sheet, missing_csv, header_row=10**100)
expect_error(ValueError, clm.open_sheet, missing_csv, header_row=-(10**100))
expect_error(ValueError, clm.open_sheet, missing_csv, header_row=2**32 + 1)
expect_error(TypeError, clm.open_sheet, missing_csv, header_row=True)
expect_error(TypeError, clm.open_sheet, missing_csv, header_row=False)
expect_error(TypeError, clm.open_sheet, missing_csv, header_row="1")
expect_error(TypeError, clm.open_sheet, missing_csv, header_row=1.5)

for bad_rows in ("", "   ", "0", "5-2", "1,,2", "abc", "1-2-3"):
    expect_error(ValueError, clm.open_sheet, missing_csv, rows=bad_rows)

for bad_delim in ("", ";;", "é"):
    expect_error(ValueError, clm.open_sheet, missing_csv, delimiter=bad_delim)

expect_error(ValueError, clm.open_sheet, missing_csv, encoding="not-a-valid-encoding")

expect_error(TypeError, clm.open_sheet, missing_xlsx, sheet=True)
expect_error(TypeError, clm.open_sheet, missing_xlsx, sheet=False)
expect_error(TypeError, clm.open_sheet, missing_xlsx, sheet=1.5)
expect_error(TypeError, clm.open_sheet, missing_xlsx, sheet=[])
expect_error(ValueError, clm.open_sheet, missing_xlsx, sheet=-1)
expect_error(ValueError, clm.open_sheet, missing_xlsx, sheet=10**100)

# Post-open validation errors on real files.
expect_error(ValueError, clm.open_sheet, fixture_ods, sheet=2)
expect_error(ValueError, clm.open_sheet, fixture_xlsx, sheet="Inconnue")
expect_error(ValueError, clm.open_sheet, csv_preamble, header_row=99)
expect_error(ValueError, clm.open_sheet, fixture_ods, header_row=99)
err_u32_max_csv = expect_error(ValueError, clm.open_sheet, csv_preamble, header_row=2**32)
assert "4294967296" in str(err_u32_max_csv)
err_u32_max_ods = expect_error(ValueError, clm.open_sheet, fixture_ods, header_row=2**32)
assert "4294967296" in str(err_u32_max_ods)

# ---------------------------------------------------------------------------
# 7. LoadError paths (missing files and corrupt workbooks)
# ---------------------------------------------------------------------------
assert issubclass(clm.LoadError, clm.Error)

err_missing_csv = expect_error(clm.LoadError, clm.open_sheet, missing_csv)
assert "missing.csv" in str(err_missing_csv)

err_missing_xlsx = expect_error(clm.LoadError, clm.open_sheet, missing_xlsx)
assert "missing.xlsx" in str(err_missing_xlsx)

err_corrupt_xlsx = expect_error(clm.LoadError, clm.open_sheet, corrupt_xlsx)
assert "corrupt.xlsx" in str(err_corrupt_xlsx)

err_corrupt_ods = expect_error(clm.LoadError, clm.open_sheet, corrupt_ods)
assert "corrupt.ods" in str(err_corrupt_ods)
