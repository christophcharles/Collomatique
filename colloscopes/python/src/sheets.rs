//! Reading tabular documents (CSV and Calc workbooks) as generic sheets
//!
//! Exposes `collomatique-sheets` to python through [open_sheet], returning a
//! frozen [Sheet] whose rows ([SheetRow]) and cells ([SheetCell]) expose the
//! same converting accessors regardless of whether the file was CSV, `.ods`,
//! `.xlsx`, or `.xls`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{Duration, NaiveDate, NaiveDateTime, NaiveTime};
use pyo3::exceptions::{PyIndexError, PyKeyError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyInt, PyString, PyTuple};

use collomatique_sheets::{
    CalcError, CalcOptions, CalcWorkbook, Cell as RawCell, CellConvError, ColId, CsvError,
    CsvOptions, HeaderLookupError, HeaderRowError, RowId, Sheet as RawSheet, guess_encoding,
    parse_row_selection, read_csv,
};

use crate::errors::LoadError;

/// Whether `path` should be opened as a spreadsheet workbook rather than a CSV
fn is_calc_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("ods")
                || ext.eq_ignore_ascii_case("xlsx")
                || ext.eq_ignore_ascii_case("xls")
        })
}

/// How the header row should be interpreted after reading a sheet
#[derive(Clone, Copy)]
enum HeaderRowSpec {
    None,
    FirstRow,
    Row(RowId),
}

/// Opaque wrapper for [open_sheet]'s `header_row` argument so omitted defaults
/// to line 1 while explicit `None` disables headers
#[derive(Clone, Copy)]
pub struct HeaderRowArg(HeaderRowSpec);

impl HeaderRowArg {
    const FIRST_ROW: Self = Self(HeaderRowSpec::FirstRow);
}

/// Which sheet of a Calc workbook to read, validated before opening the file
enum SheetSelector {
    Default,
    Index(usize),
    Name(String),
}

fn py_type_name(obj: &Bound<'_, PyAny>) -> String {
    obj.get_type()
        .name()
        .map(|name| name.to_string())
        .unwrap_or_else(|_| "unknown".to_owned())
}

fn parse_header_row(obj: &Bound<'_, PyAny>) -> PyResult<HeaderRowArg> {
    if obj.is_none() {
        return Ok(HeaderRowArg(HeaderRowSpec::None));
    }
    if obj.is_instance_of::<PyBool>() {
        return Err(PyTypeError::new_err(
            "header_row must be an int or None, not bool",
        ));
    }
    if !obj.is_instance_of::<PyInt>() {
        return Err(PyTypeError::new_err(format!(
            "header_row must be an int or None, not {}",
            py_type_name(obj)
        )));
    }
    let n = obj.extract::<i128>().map_err(|_| {
        PyValueError::new_err(format!(
            "header_row {} is out of range",
            crate::handles::shown(obj, "header_row")
        ))
    })?;
    if n < 1 {
        return Err(PyValueError::new_err(format!(
            "header_row must be >= 1, got {n}"
        )));
    }
    if n == 1 {
        return Ok(HeaderRowArg::FIRST_ROW);
    }
    let zero_based = u32::try_from(n - 1)
        .map_err(|_| PyValueError::new_err(format!("header_row {n} is out of range")))?;
    Ok(HeaderRowArg(HeaderRowSpec::Row(RowId::new(zero_based))))
}

fn parse_delimiter(delimiter: Option<&str>) -> PyResult<u8> {
    match delimiter {
        None => Ok(b';'),
        Some(s) => {
            let bytes = s.as_bytes();
            if bytes.len() == 1 {
                Ok(bytes[0])
            } else {
                Err(PyValueError::new_err(format!(
                    "delimiter must be a single ASCII byte, got {s:?}"
                )))
            }
        }
    }
}

fn parse_encoding(encoding: Option<&str>) -> PyResult<Option<&'static encoding_rs::Encoding>> {
    match encoding {
        None => Ok(None),
        Some(label) => encoding_rs::Encoding::for_label(label.trim().as_bytes())
            .map(Some)
            .ok_or_else(|| PyValueError::new_err(format!("unknown encoding {label:?}"))),
    }
}

fn parse_sheet_selector(sheet: Option<&Bound<'_, PyAny>>) -> PyResult<SheetSelector> {
    let Some(obj) = sheet else {
        return Ok(SheetSelector::Default);
    };
    if obj.is_instance_of::<PyBool>() {
        return Err(PyTypeError::new_err(
            "sheet must be an int or str, not bool",
        ));
    }
    if let Ok(name) = obj.cast::<PyString>() {
        return Ok(SheetSelector::Name(name.to_str()?.to_owned()));
    }
    if obj.is_instance_of::<PyInt>() {
        let index = obj.extract::<isize>().map_err(|_| {
            PyValueError::new_err(format!(
                "sheet index {} is out of range",
                crate::handles::shown(obj, "index")
            ))
        })?;
        if index < 0 {
            return Err(PyValueError::new_err(format!(
                "sheet index must be >= 0, got {index}"
            )));
        }
        return Ok(SheetSelector::Index(index as usize));
    }
    Err(PyTypeError::new_err(format!(
        "sheet must be an int or str, not {}",
        py_type_name(obj)
    )))
}

fn csv_error_to_py(path: &Path, err: CsvError) -> PyErr {
    match err {
        CsvError::Io { path, source } => {
            LoadError::new_err(format!("{}: {source}", path.display()))
        }
        CsvError::Malformed(source) => {
            LoadError::new_err(format!("{}: malformed CSV data: {source}", path.display()))
        }
    }
}

fn calc_error_to_py(path: &Path, err: CalcError) -> PyErr {
    match err {
        CalcError::Open { path, source } => {
            LoadError::new_err(format!("{}: {source}", path.display()))
        }
        CalcError::NoSuchSheet { index, count } => PyValueError::new_err(format!(
            "{}: sheet index {index} out of range (workbook has {count} sheet(s))",
            path.display()
        )),
        CalcError::UnreadableSheet { name, source } => LoadError::new_err(format!(
            "{}: cannot read sheet {name:?}: {source}",
            path.display()
        )),
    }
}

fn conv_error_to_py(err: CellConvError) -> PyErr {
    PyValueError::new_err(err.to_string())
}

fn resolve_index_opt(index: isize, len: usize) -> Option<usize> {
    if index < 0 {
        len.checked_sub(index.unsigned_abs())
    } else {
        usize::try_from(index).ok().filter(|&i| i < len)
    }
}

fn resolve_index(index: isize, len: usize, kind: &str) -> PyResult<usize> {
    resolve_index_opt(index, len).ok_or_else(|| {
        PyIndexError::new_err(format!("{kind} index {index} out of range (length {len})"))
    })
}

/// Opens a CSV or Calc (`.ods`, `.xlsx`, `.xls`) file as a [Sheet]
///
/// The format is chosen from the filename extension (`.ods`, `.xlsx`, `.xls`
/// case-insensitively open as Calc; anything else opens as CSV).
#[pyfunction]
#[pyo3(signature = (path, *, encoding = None, delimiter = None, sheet = None, header_row = HeaderRowArg::FIRST_ROW, rows = None))]
pub fn open_sheet(
    path: PathBuf,
    encoding: Option<&str>,
    delimiter: Option<&str>,
    sheet: Option<&Bound<'_, PyAny>>,
    #[pyo3(from_py_with = parse_header_row)] header_row: HeaderRowArg,
    rows: Option<&str>,
) -> PyResult<Sheet> {
    // Validate every argument before touching the disk.
    let is_calc = is_calc_path(&path);
    if is_calc {
        if encoding.is_some() {
            return Err(PyValueError::new_err(
                "encoding is only supported for CSV files, not spreadsheet workbooks",
            ));
        }
        if delimiter.is_some() {
            return Err(PyValueError::new_err(
                "delimiter is only supported for CSV files, not spreadsheet workbooks",
            ));
        }
    } else if sheet.is_some() {
        return Err(PyValueError::new_err(
            "sheet is only supported for spreadsheet workbooks, not CSV files",
        ));
    }

    let header_spec = header_row.0;
    let row_selection = match rows {
        None => None,
        Some(spec) => Some(parse_row_selection(spec).map_err(|err| {
            PyValueError::new_err(format!("invalid rows specification {spec:?}: {err}"))
        })?),
    };

    let first_row_is_header = matches!(header_spec, HeaderRowSpec::FirstRow);

    let mut raw = if is_calc {
        let selector = parse_sheet_selector(sheet)?;
        let mut workbook = CalcWorkbook::open(&path).map_err(|err| calc_error_to_py(&path, err))?;
        let names = workbook.sheet_names();
        let sheet_index = match selector {
            SheetSelector::Default => {
                if names.is_empty() {
                    return Err(LoadError::new_err(format!(
                        "{}: workbook contains no sheets",
                        path.display()
                    )));
                }
                0
            }
            SheetSelector::Index(index) => {
                if index >= names.len() {
                    return Err(PyValueError::new_err(format!(
                        "sheet index {index} out of range (workbook has {} sheet(s): {:?})",
                        names.len(),
                        names,
                    )));
                }
                index
            }
            SheetSelector::Name(name) => {
                names.iter().position(|n| n == &name).ok_or_else(|| {
                    PyValueError::new_err(format!(
                        "no sheet named {name:?} in workbook (available sheets: {:?})",
                        names,
                    ))
                })?
            }
        };
        workbook
            .read_sheet(
                sheet_index,
                &CalcOptions {
                    first_row_is_header,
                },
            )
            .map_err(|err| calc_error_to_py(&path, err))?
    } else {
        let delimiter = parse_delimiter(delimiter)?;
        let encoding = parse_encoding(encoding)?;

        let bytes = std::fs::read(&path)
            .map_err(|source| LoadError::new_err(format!("{}: {source}", path.display())))?;
        let encoding = encoding.unwrap_or_else(|| guess_encoding(&bytes));
        read_csv(
            &bytes,
            &CsvOptions {
                encoding,
                delimiter,
                first_row_is_header,
            },
        )
        .map_err(|err| csv_error_to_py(&path, err))?
    };

    if let HeaderRowSpec::Row(row_id) = header_spec {
        raw = raw.promote_header_row(row_id).map_err(|err| match err {
            HeaderRowError::UnknownRow(id) => PyValueError::new_err(format!(
                "header_row {} does not exist in sheet",
                u64::from(id.get()) + 1
            )),
        })?;
    }

    if let Some(selection) = row_selection {
        let kept_rows: Vec<RowId> = raw
            .row_ids()
            .filter(|row_id| selection.contains_row(*row_id))
            .collect();
        let all_cols: Vec<ColId> = raw.column_ids().collect();
        raw = raw
            .subtable(&kept_rows, &all_cols)
            .expect("kept_rows and all_cols came from this sheet");
    }

    Ok(Sheet {
        inner: Arc::new(raw),
    })
}

/// A tabular document read by [open_sheet]
///
/// Immutable and indexable by row position; iterating over a sheet yields
/// [SheetRow] values. There is no constructor: [open_sheet] is the only way to
/// obtain one.
#[pyclass(module = "collomatique", frozen)]
pub struct Sheet {
    inner: Arc<RawSheet>,
}

#[pymethods]
impl Sheet {
    /// Column headers in order, with `None` where a column has no header
    #[getter]
    fn headers<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        let headers: Vec<Option<&str>> = self.inner.headers().collect();
        PyTuple::new(py, headers)
    }

    /// Number of columns in the sheet
    #[getter]
    fn column_count(&self) -> usize {
        self.inner.column_count()
    }

    /// Number of data rows in the sheet
    #[getter]
    fn row_count(&self) -> usize {
        self.inner.row_count()
    }

    /// Number of data rows in the sheet
    fn __len__(&self) -> usize {
        self.inner.row_count()
    }

    /// Iterates over the sheet's rows as [SheetRow] objects
    fn __iter__(&self) -> SheetRowIter {
        SheetRowIter {
            sheet: Arc::clone(&self.inner),
            next_pos: 0,
        }
    }

    /// Returns the row at `index` (supports negative indexing)
    fn __getitem__(&self, index: &Bound<'_, PyAny>) -> PyResult<SheetRow> {
        if index.is_instance_of::<PyBool>() {
            return Err(PyTypeError::new_err("row index must be an int, not bool"));
        }
        if !index.is_instance_of::<PyInt>() {
            return Err(PyTypeError::new_err(format!(
                "row index must be an int, not {}",
                py_type_name(index)
            )));
        }
        let Ok(idx) = index.extract::<isize>() else {
            return Err(PyIndexError::new_err(format!(
                "row index {} out of range (length {})",
                crate::handles::shown(index, "index"),
                self.inner.row_count()
            )));
        };
        let row_pos = resolve_index(idx, self.inner.row_count(), "row")?;
        Ok(SheetRow {
            sheet: Arc::clone(&self.inner),
            row_pos,
        })
    }

    /// Returns the 0-based position of the unique column with header `header`
    ///
    /// Raises `KeyError` if no column has that header, or `ValueError` if
    /// several columns share it.
    fn column_index(&self, header: &str) -> PyResult<usize> {
        let col_id = self
            .inner
            .column_with_header(header)
            .map_err(|err| match err {
                HeaderLookupError::NotFound(_) => PyKeyError::new_err(err.to_string()),
                HeaderLookupError::Ambiguous { .. } => PyValueError::new_err(err.to_string()),
            })?;
        Ok(self
            .inner
            .column_position(col_id)
            .expect("column returned by column_with_header exists in the sheet"))
    }

    fn __repr__(&self) -> String {
        format!(
            "<Sheet rows={} columns={}>",
            self.inner.row_count(),
            self.inner.column_count()
        )
    }
}

/// Iterator over the rows of a [Sheet]
#[pyclass]
struct SheetRowIter {
    sheet: Arc<RawSheet>,
    next_pos: usize,
}

#[pymethods]
impl SheetRowIter {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __next__(&mut self) -> Option<SheetRow> {
        if self.next_pos >= self.sheet.row_count() {
            return None;
        }
        let row_pos = self.next_pos;
        self.next_pos += 1;
        Some(SheetRow {
            sheet: Arc::clone(&self.sheet),
            row_pos,
        })
    }
}

enum RowKey {
    Index(isize),
    IndexOutOfRange,
    Header(String),
}

fn parse_row_key(key: &Bound<'_, PyAny>) -> PyResult<RowKey> {
    if key.is_instance_of::<PyBool>() {
        return Err(PyTypeError::new_err(
            "row key must be an int or str, not bool",
        ));
    }
    if key.is_instance_of::<PyInt>() {
        return Ok(match key.extract::<isize>() {
            Ok(index) => RowKey::Index(index),
            Err(_) => RowKey::IndexOutOfRange,
        });
    }
    if let Ok(header) = key.cast::<PyString>() {
        return Ok(RowKey::Header(header.to_str()?.to_owned()));
    }
    Err(PyTypeError::new_err(format!(
        "row key must be an int or str, not {}",
        py_type_name(key)
    )))
}

/// One data row of a [Sheet]
///
/// Cells can be accessed by 0-based column index (including negative indices)
/// or by column header name.
#[pyclass(module = "collomatique", frozen)]
pub struct SheetRow {
    sheet: Arc<RawSheet>,
    row_pos: usize,
}

impl SheetRow {
    fn cell_at(&self, col_pos: usize) -> SheetCell {
        let cell = self
            .sheet
            .at(self.row_pos, col_pos)
            .expect("row_pos and col_pos are in bounds")
            .clone();
        SheetCell { cell }
    }
}

#[pymethods]
impl SheetRow {
    /// 1-based line number of this row in the original document
    #[getter]
    fn line_number(&self) -> u64 {
        let row_id = self
            .sheet
            .row_id_at(self.row_pos)
            .expect("row_pos is in bounds");
        u64::from(row_id.get()) + 1
    }

    /// Number of cells in this row
    fn __len__(&self) -> usize {
        self.sheet.column_count()
    }

    /// Iterates over the cells of this row as [SheetCell] objects
    fn __iter__(&self) -> SheetCellIter {
        SheetCellIter {
            sheet: Arc::clone(&self.sheet),
            row_pos: self.row_pos,
            next_col: 0,
        }
    }

    /// Looks up a cell by 0-based column index (`int`) or column header (`str`)
    fn __getitem__(&self, key: &Bound<'_, PyAny>) -> PyResult<SheetCell> {
        let col_pos = match parse_row_key(key)? {
            RowKey::Index(index) => resolve_index(index, self.sheet.column_count(), "column")?,
            RowKey::IndexOutOfRange => {
                return Err(PyIndexError::new_err(format!(
                    "column index {} out of range (length {})",
                    crate::handles::shown(key, "index"),
                    self.sheet.column_count()
                )));
            }
            RowKey::Header(header) => {
                let col_id = self
                    .sheet
                    .column_with_header(&header)
                    .map_err(|err| match err {
                        HeaderLookupError::NotFound(_) => PyKeyError::new_err(err.to_string()),
                        HeaderLookupError::Ambiguous { .. } => {
                            PyValueError::new_err(err.to_string())
                        }
                    })?;
                self.sheet
                    .column_position(col_id)
                    .expect("column returned by column_with_header exists in the sheet")
            }
        };
        Ok(self.cell_at(col_pos))
    }

    /// Looks up a cell by column index or header, returning `default` if absent
    ///
    /// Propagates `ValueError` on an ambiguous header and `TypeError` on an
    /// invalid key type (including `bool`).
    #[pyo3(signature = (key, default = None))]
    fn get(
        &self,
        py: Python<'_>,
        key: &Bound<'_, PyAny>,
        default: Option<Py<PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        let fallback = || default.unwrap_or_else(|| py.None());
        let col_pos = match parse_row_key(key)? {
            RowKey::Index(index) => match resolve_index_opt(index, self.sheet.column_count()) {
                Some(pos) => pos,
                None => return Ok(fallback()),
            },
            RowKey::IndexOutOfRange => return Ok(fallback()),
            RowKey::Header(header) => match self.sheet.column_with_header(&header) {
                Ok(col_id) => self
                    .sheet
                    .column_position(col_id)
                    .expect("column returned by column_with_header exists in the sheet"),
                Err(HeaderLookupError::NotFound(_)) => return Ok(fallback()),
                Err(err @ HeaderLookupError::Ambiguous { .. }) => {
                    return Err(PyValueError::new_err(err.to_string()));
                }
            },
        };
        Ok(Py::new(py, self.cell_at(col_pos))?.into_any())
    }

    /// True iff `key` is a `str` matching at least one column header
    fn __contains__(&self, key: &Bound<'_, PyAny>) -> bool {
        let Ok(header) = key.cast::<PyString>() else {
            return false;
        };
        let Ok(header) = header.to_str() else {
            return false;
        };
        self.sheet.columns_with_header(header).next().is_some()
    }

    fn __repr__(&self) -> String {
        format!(
            "<SheetRow line={} columns={}>",
            self.line_number(),
            self.sheet.column_count()
        )
    }
}

/// Iterator over the cells of a [SheetRow]
#[pyclass]
struct SheetCellIter {
    sheet: Arc<RawSheet>,
    row_pos: usize,
    next_col: usize,
}

#[pymethods]
impl SheetCellIter {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __next__(&mut self) -> Option<SheetCell> {
        let cell = self.sheet.at(self.row_pos, self.next_col)?.clone();
        self.next_col += 1;
        Some(SheetCell { cell })
    }
}

/// One cell of a [Sheet], with converting accessors
#[pyclass(module = "collomatique", frozen)]
pub struct SheetCell {
    cell: RawCell,
}

#[pymethods]
impl SheetCell {
    /// Whether the underlying cell is strictly empty
    #[getter]
    fn is_empty(&self) -> bool {
        matches!(self.cell, RawCell::Empty)
    }

    /// Display text of the cell (empty string for an empty cell)
    fn __str__(&self) -> String {
        self.cell.to_string()
    }

    fn __repr__(&self, py: Python<'_>) -> String {
        match &self.cell {
            RawCell::Empty => "<SheetCell empty>".to_owned(),
            RawCell::Error(err) => {
                format!("<SheetCell error={}>", crate::handles::quoted(py, err))
            }
            _ => format!(
                "<SheetCell {}>",
                crate::handles::quoted(py, &self.cell.to_string())
            ),
        }
    }

    /// Trimmed text, or `None` for an empty / whitespace-only cell
    fn to_text(&self) -> PyResult<Option<String>> {
        self.cell.to_text().map_err(conv_error_to_py)
    }

    /// Integer value, or `None` for an empty cell
    fn to_int(&self) -> PyResult<Option<i64>> {
        self.cell.to_int().map_err(conv_error_to_py)
    }

    /// Floating-point value, or `None` for an empty cell
    fn to_float(&self) -> PyResult<Option<f64>> {
        self.cell.to_float().map_err(conv_error_to_py)
    }

    /// Boolean value, or `None` for an empty cell
    fn to_bool(&self) -> PyResult<Option<bool>> {
        self.cell.to_bool().map_err(conv_error_to_py)
    }

    /// Date value (`datetime.date`), or `None` for an empty cell
    fn to_date(&self) -> PyResult<Option<NaiveDate>> {
        self.cell.to_date().map_err(conv_error_to_py)
    }

    /// Time value (`datetime.time`), or `None` for an empty cell
    fn to_time(&self) -> PyResult<Option<NaiveTime>> {
        self.cell.to_time().map_err(conv_error_to_py)
    }

    /// Date and time value (`datetime.datetime`), or `None` for an empty cell
    fn to_datetime(&self) -> PyResult<Option<NaiveDateTime>> {
        self.cell.to_datetime().map_err(conv_error_to_py)
    }

    /// Duration value (`datetime.timedelta`), or `None` for an empty cell
    fn to_duration(&self) -> PyResult<Option<Duration>> {
        self.cell.to_duration().map_err(conv_error_to_py)
    }
}

/// Adds the sheet classes and [open_sheet] to the module
pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Sheet>()?;
    m.add_class::<SheetRow>()?;
    m.add_class::<SheetCell>()?;
    m.add_function(wrap_pyfunction!(open_sheet, m)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_calc_and_csv_extensions_case_insensitively() {
        for path in [
            "eleves.ods",
            "eleves.ODS",
            "dir/eleves.Ods",
            "eleves.xlsx",
            "eleves.XLSX",
            "eleves.xls",
            "eleves.Xls",
        ] {
            assert!(is_calc_path(Path::new(path)), "{path} should be calc");
        }

        for path in [
            "eleves.csv",
            "eleves.CSV",
            "eleves.tsv",
            "eleves.txt",
            "eleves",
            "eleves.ods.bak",
            "eleves.xlsm",
        ] {
            assert!(!is_calc_path(Path::new(path)), "{path} should be csv");
        }
    }

    #[test]
    fn error_cell_reports_value_error_on_every_conversion() {
        Python::initialize();
        Python::attach(|py| {
            let cell = SheetCell {
                cell: RawCell::Error("#DIV/0!".to_owned()),
            };

            assert!(!cell.is_empty());
            assert_eq!(cell.__str__(), "#DIV/0!");
            assert_eq!(cell.__repr__(py), "<SheetCell error='#DIV/0!'>");

            let check_err = |err: PyErr, name: &str| {
                assert!(
                    err.is_instance_of::<PyValueError>(py),
                    "{name} should raise ValueError"
                );
                assert!(
                    err.value(py).to_string().contains("#DIV/0!"),
                    "{name} error should mention #DIV/0!: {}",
                    err.value(py)
                );
            };

            check_err(cell.to_text().unwrap_err(), "to_text");
            check_err(cell.to_int().unwrap_err(), "to_int");
            check_err(cell.to_float().unwrap_err(), "to_float");
            check_err(cell.to_bool().unwrap_err(), "to_bool");
            check_err(cell.to_date().unwrap_err(), "to_date");
            check_err(cell.to_time().unwrap_err(), "to_time");
            check_err(cell.to_datetime().unwrap_err(), "to_datetime");
            check_err(cell.to_duration().unwrap_err(), "to_duration");
        });
    }
}
