use std::fmt;

use chrono::{Duration, NaiveDate, NaiveDateTime, NaiveTime};
use non_empty_string::NonEmptyString;

/// One cell of a document, as faithful to the source as the format allows.
///
/// A CSV only ever produces [`Cell::Empty`] and [`Cell::Text`]; a calc sheet
/// produces the whole range. Reading code should not care: the `to_*`
/// accessors convert, so they answer the same on both.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Empty,
    Text(NonEmptyString),
    Int(i64),
    Float(f64),
    Bool(bool),
    Date(NaiveDate),
    Time(NaiveTime),
    DateTime(NaiveDateTime),
    Duration(Duration),
    /// A document error, holding the text the spreadsheet displays (`#DIV/0!`…).
    Error(String),
}

/// What a conversion was aiming for, for error reporting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellType {
    Int,
    Float,
    Bool,
    Date,
    Time,
    DateTime,
    Duration,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CellConvError {
    #[error("cell content {content:?} cannot be read as {target}")]
    Unconvertible { content: String, target: CellType },
    #[error("cell holds the document error {0:?}")]
    ErrorCell(String),
}

impl fmt::Display for CellType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            CellType::Int => "an integer",
            CellType::Float => "a number",
            CellType::Bool => "a boolean",
            CellType::Date => "a date",
            CellType::Time => "a time",
            CellType::DateTime => "a date and time",
            CellType::Duration => "a duration",
        };
        f.write_str(name)
    }
}

impl fmt::Display for Cell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Cell::Empty => Ok(()),
            Cell::Text(t) => f.write_str(t.as_str()),
            Cell::Int(i) => write!(f, "{i}"),
            Cell::Float(x) => write!(f, "{x}"),
            Cell::Bool(b) => write!(f, "{b}"),
            Cell::Date(d) => write!(f, "{}", d.format("%Y-%m-%d")),
            Cell::Time(t) => write!(f, "{}", t.format("%H:%M:%S")),
            Cell::DateTime(dt) => write!(f, "{}", dt.format("%Y-%m-%d %H:%M:%S")),
            Cell::Duration(d) => {
                let total = d.num_seconds();
                let sign = if total < 0 { "-" } else { "" };
                let total = total.abs();
                write!(
                    f,
                    "{sign}{}:{:02}:{:02}",
                    total / 3600,
                    (total % 3600) / 60,
                    total % 60
                )
            }
            Cell::Error(e) => f.write_str(e),
        }
    }
}

impl Cell {
    /// Builds a text cell, or [`Cell::Empty`] if `text` is empty.
    pub fn text<S: Into<String>>(text: S) -> Cell {
        match NonEmptyString::try_from(text.into()) {
            Ok(t) => Cell::Text(t),
            Err(_) => Cell::Empty,
        }
    }

    /// The cell content once trimmed, or `None` when the cell counts as empty.
    ///
    /// A text cell holding only whitespace counts as empty: exports are full of
    /// stray spaces, and a row is ignored on emptiness, not on invisible
    /// characters.
    fn content(&self) -> Option<&str> {
        match self {
            Cell::Empty => None,
            Cell::Text(t) => {
                let trimmed = t.as_str().trim();
                (!trimmed.is_empty()).then_some(trimmed)
            }
            // Another typed variant: neither empty nor parseable, so the caller
            // ends up with an unconvertible error, which is the right answer.
            _ => Some(""),
        }
    }

    fn unconvertible<T>(&self, target: CellType) -> Result<Option<T>, CellConvError> {
        match self {
            Cell::Error(e) => Err(CellConvError::ErrorCell(e.clone())),
            _ => Err(CellConvError::Unconvertible {
                content: self.to_string(),
                target,
            }),
        }
    }

    /// `Ok(None)` on an empty or whitespace-only cell, `Err` on a document error
    /// cell, and otherwise the trimmed text (or display form for typed cells).
    pub fn to_text(&self) -> Result<Option<String>, CellConvError> {
        match self {
            Cell::Empty => Ok(None),
            Cell::Text(t) => {
                let trimmed = t.as_str().trim();
                Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
            }
            Cell::Error(e) => Err(CellConvError::ErrorCell(e.clone())),
            Cell::Int(_)
            | Cell::Float(_)
            | Cell::Bool(_)
            | Cell::Date(_)
            | Cell::Time(_)
            | Cell::DateTime(_)
            | Cell::Duration(_) => Ok(Some(self.to_string())),
        }
    }

    /// `Ok(None)` on an empty cell, `Err` when the content cannot be read as a number.
    pub fn to_float(&self) -> Result<Option<f64>, CellConvError> {
        match self {
            Cell::Float(x) => Ok(Some(*x)),
            Cell::Int(i) => Ok(Some(*i as f64)),
            _ => match self.content() {
                None => Ok(None),
                Some(text) => match parse_number(text) {
                    Some(x) => Ok(Some(x)),
                    None => self.unconvertible(CellType::Float),
                },
            },
        }
    }

    /// `Ok(None)` on an empty cell, `Err` when the content cannot be read as an integer.
    ///
    /// A number with a fractional part is an error, never a truncation. A whole
    /// number is fine even when the document stores it as a float, which xlsx
    /// always does.
    pub fn to_int(&self) -> Result<Option<i64>, CellConvError> {
        match self {
            Cell::Int(i) => Ok(Some(*i)),
            Cell::Float(x) => match whole_number(*x) {
                Some(i) => Ok(Some(i)),
                None => self.unconvertible(CellType::Int),
            },
            _ => match self.content() {
                None => Ok(None),
                Some(text) => match text.parse::<i64>().ok().or_else(|| {
                    let x = parse_number(text)?;
                    whole_number(x)
                }) {
                    Some(i) => Ok(Some(i)),
                    None => self.unconvertible(CellType::Int),
                },
            },
        }
    }

    /// `Ok(None)` on an empty cell, `Err` when the content cannot be read as a boolean.
    pub fn to_bool(&self) -> Result<Option<bool>, CellConvError> {
        match self {
            Cell::Bool(b) => Ok(Some(*b)),
            // A boolean column written as 0/1 reads the same whether the
            // document typed it or not.
            Cell::Int(_) | Cell::Float(_) => match self.to_int().ok().flatten() {
                Some(0) => Ok(Some(false)),
                Some(1) => Ok(Some(true)),
                _ => self.unconvertible(CellType::Bool),
            },
            _ => match self.content() {
                None => Ok(None),
                Some(text) => match text.to_lowercase().as_str() {
                    "true" | "vrai" | "1" => Ok(Some(true)),
                    "false" | "faux" | "0" => Ok(Some(false)),
                    _ => self.unconvertible(CellType::Bool),
                },
            },
        }
    }

    /// `Ok(None)` on an empty cell, `Err` when the content cannot be read as a date.
    ///
    /// A bare number is never a date: guessing that it is a spreadsheet serial
    /// turns an innocent column of counts into 1900-era dates.
    pub fn to_date(&self) -> Result<Option<NaiveDate>, CellConvError> {
        match self {
            Cell::Date(d) => Ok(Some(*d)),
            Cell::DateTime(dt) => Ok(Some(dt.date())),
            _ => match self.content() {
                None => Ok(None),
                Some(text) => match parse_date(text) {
                    Some(d) => Ok(Some(d)),
                    None => self.unconvertible(CellType::Date),
                },
            },
        }
    }

    /// `Ok(None)` on an empty cell, `Err` when the content cannot be read as a time.
    ///
    /// A duration of less than a day reads as the time that far after midnight.
    /// The same 8:30 cell reaches us as a time from one file format and as a
    /// duration from another, and a caller asking for a time deserves one.
    pub fn to_time(&self) -> Result<Option<NaiveTime>, CellConvError> {
        match self {
            Cell::Time(t) => Ok(Some(*t)),
            Cell::DateTime(dt) => Ok(Some(dt.time())),
            Cell::Duration(d) => match time_after_midnight(*d) {
                Some(t) => Ok(Some(t)),
                None => self.unconvertible(CellType::Time),
            },
            _ => match self.content() {
                None => Ok(None),
                Some(text) => match parse_time(text) {
                    Some(t) => Ok(Some(t)),
                    None => self.unconvertible(CellType::Time),
                },
            },
        }
    }

    /// `Ok(None)` on an empty cell, `Err` when the content cannot be read as a date and time.
    ///
    /// A date alone gives midnight.
    pub fn to_datetime(&self) -> Result<Option<NaiveDateTime>, CellConvError> {
        match self {
            Cell::DateTime(dt) => Ok(Some(*dt)),
            Cell::Date(d) => Ok(Some((*d).into())),
            _ => match self.content() {
                None => Ok(None),
                Some(text) => match parse_datetime(text) {
                    Some(dt) => Ok(Some(dt)),
                    None => self.unconvertible(CellType::DateTime),
                },
            },
        }
    }

    /// `Ok(None)` on an empty cell, `Err` when the content cannot be read as a duration.
    ///
    /// A time reads as the duration since midnight — the mirror of [`Cell::to_time`]
    /// on a duration.
    pub fn to_duration(&self) -> Result<Option<Duration>, CellConvError> {
        match self {
            Cell::Duration(d) => Ok(Some(*d)),
            Cell::Time(t) => Ok(Some(t.signed_duration_since(NaiveTime::MIN))),
            _ => match self.content() {
                None => Ok(None),
                Some(text) => match parse_duration(text) {
                    Some(d) => Ok(Some(d)),
                    None => self.unconvertible(CellType::Duration),
                },
            },
        }
    }
}

/// Accepts both decimal separators: French exports write `12,5`.
fn parse_number(text: &str) -> Option<f64> {
    text.replace(',', ".").parse::<f64>().ok()
}

fn whole_number(x: f64) -> Option<i64> {
    (x.fract() == 0.0 && x >= i64::MIN as f64 && x <= i64::MAX as f64).then_some(x as i64)
}

fn parse_date(text: &str) -> Option<NaiveDate> {
    ["%Y-%m-%d", "%d/%m/%Y"]
        .into_iter()
        .find_map(|format| NaiveDate::parse_from_str(text, format).ok())
}

fn parse_time(text: &str) -> Option<NaiveTime> {
    let text = text.to_lowercase();
    if let Some(hours) = text.strip_suffix('h')
        && let Ok(hours) = hours.trim().parse::<u32>()
    {
        return NaiveTime::from_hms_opt(hours, 0, 0);
    }
    ["%H:%M:%S", "%H:%M", "%Hh%M"]
        .into_iter()
        .find_map(|format| NaiveTime::parse_from_str(&text, format).ok())
}

fn parse_datetime(text: &str) -> Option<NaiveDateTime> {
    match text.split_once(|c: char| c.is_whitespace() || c == 'T' || c == 't') {
        None => parse_date(text).map(NaiveDateTime::from),
        Some((date, time)) => {
            let date = parse_date(date.trim())?;
            let time = time.trim();
            if time.is_empty() {
                Some(date.into())
            } else {
                Some(date.and_time(parse_time(time)?))
            }
        }
    }
}

/// The time `duration` after midnight, or `None` if that is not the same day.
fn time_after_midnight(duration: Duration) -> Option<NaiveTime> {
    (duration >= Duration::zero() && duration < Duration::days(1))
        .then(|| NaiveTime::MIN + duration)
}

fn parse_duration(text: &str) -> Option<Duration> {
    let mut parts = text.split(':');
    let hours = parts.next()?.trim().parse::<i64>().ok()?;
    let minutes = parts.next()?.trim().parse::<i64>().ok()?;
    let seconds = match parts.next() {
        None => 0,
        Some(seconds) => seconds.trim().parse::<i64>().ok()?,
    };
    if parts.next().is_some() || !(0..60).contains(&minutes) || !(0..60).contains(&seconds) {
        return None;
    }
    let magnitude = Duration::seconds(hours.abs() * 3600 + minutes * 60 + seconds);
    Some(if text.trim_start().starts_with('-') {
        -magnitude
    } else {
        magnitude
    })
}

/// A column of the original document, by its 0-based number there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ColId(u32);

/// A row of the original document, by its 0-based number there.
///
/// The header row counts: when the first line is a header it is row 0, and the
/// first data row is row 1. Turning the header option off therefore only adds
/// row 0 to the data — it never renumbers the rows already referenced
/// elsewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RowId(u32);

impl ColId {
    pub fn new(number: u32) -> ColId {
        ColId(number)
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl RowId {
    pub fn new(number: u32) -> RowId {
        RowId(number)
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Column {
    id: ColId,
    header: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct Row {
    id: RowId,
    cells: Vec<Cell>,
}

/// A document read as a table: a fixed number of columns, optional headers,
/// and rows of cells.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    columns: Vec<Column>,
    rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SheetBuildError {
    #[error("the column {0:?} appears twice")]
    DuplicateColumn(ColId),
    #[error("the row {0:?} appears twice")]
    DuplicateRow(RowId),
    #[error("the row {row:?} has {found} cells but the sheet has {expected} columns")]
    RowWidthMismatch {
        row: RowId,
        found: usize,
        expected: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HeaderLookupError {
    #[error("no column is headed {0:?}")]
    NotFound(String),
    #[error("{count} columns are headed {header:?}")]
    Ambiguous { header: String, count: usize },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SubtableError {
    #[error("the sheet has no column {0:?}")]
    UnknownColumn(ColId),
    #[error("the sheet has no row {0:?}")]
    UnknownRow(RowId),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HeaderRowError {
    #[error("the sheet has no row {0:?}")]
    UnknownRow(RowId),
}

impl Sheet {
    /// Builds a sheet from columns (id and optional header) and rows (id and cells).
    ///
    /// Ids are the caller's business — the importers stamp them with the
    /// position in the original document.
    pub fn new(
        columns: Vec<(ColId, Option<String>)>,
        rows: Vec<(RowId, Vec<Cell>)>,
    ) -> Result<Sheet, SheetBuildError> {
        let mut seen = std::collections::BTreeSet::new();
        for (id, _) in &columns {
            if !seen.insert(*id) {
                return Err(SheetBuildError::DuplicateColumn(*id));
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        for (id, cells) in &rows {
            if !seen.insert(*id) {
                return Err(SheetBuildError::DuplicateRow(*id));
            }
            if cells.len() != columns.len() {
                return Err(SheetBuildError::RowWidthMismatch {
                    row: *id,
                    found: cells.len(),
                    expected: columns.len(),
                });
            }
        }

        Ok(Sheet {
            columns: columns
                .into_iter()
                .map(|(id, header)| Column { id, header })
                .collect(),
            rows: rows
                .into_iter()
                .map(|(id, cells)| Row { id, cells })
                .collect(),
        })
    }

    pub fn column_count(&self) -> usize {
        self.columns.len()
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// The cell at that row and column of the original document.
    pub fn get(&self, row: RowId, column: ColId) -> Option<&Cell> {
        self.at(self.row_position(row)?, self.column_position(column)?)
    }

    /// The cell at that position in the sheet as it stands.
    pub fn at(&self, row: usize, column: usize) -> Option<&Cell> {
        self.rows.get(row)?.cells.get(column)
    }

    pub fn row_id_at(&self, position: usize) -> Option<RowId> {
        Some(self.rows.get(position)?.id)
    }

    pub fn row_position(&self, row: RowId) -> Option<usize> {
        self.rows.iter().position(|r| r.id == row)
    }

    pub fn column_id_at(&self, position: usize) -> Option<ColId> {
        Some(self.columns.get(position)?.id)
    }

    pub fn column_position(&self, column: ColId) -> Option<usize> {
        self.columns.iter().position(|c| c.id == column)
    }

    pub fn row_ids(&self) -> impl Iterator<Item = RowId> + '_ {
        self.rows.iter().map(|row| row.id)
    }

    pub fn column_ids(&self) -> impl Iterator<Item = ColId> + '_ {
        self.columns.iter().map(|column| column.id)
    }

    /// The rows in their current order, each with its identity.
    pub fn rows(&self) -> impl Iterator<Item = (RowId, &[Cell])> + '_ {
        self.rows.iter().map(|row| (row.id, row.cells.as_slice()))
    }

    /// The cells of one row of the original document.
    pub fn row(&self, row: RowId) -> Option<&[Cell]> {
        Some(self.rows.get(self.row_position(row)?)?.cells.as_slice())
    }

    /// The headers in column order, `None` where a column has no header.
    pub fn headers(&self) -> impl Iterator<Item = Option<&str>> + '_ {
        self.columns.iter().map(|c| c.header.as_deref())
    }

    /// The header of that column — `None` when it has none, or when there is no
    /// such column.
    pub fn header(&self, column: ColId) -> Option<&str> {
        self.columns
            .iter()
            .find(|c| c.id == column)?
            .header
            .as_deref()
    }

    /// Every column with that exact header. Headers need not be unique.
    pub fn columns_with_header<'a>(&'a self, header: &'a str) -> impl Iterator<Item = ColId> + 'a {
        self.columns
            .iter()
            .filter(move |c| c.header.as_deref() == Some(header))
            .map(|c| c.id)
    }

    /// The one column with that header, or an error when there is none or several.
    pub fn column_with_header(&self, header: &str) -> Result<ColId, HeaderLookupError> {
        let mut matches = self.columns_with_header(header);
        let found = matches
            .next()
            .ok_or_else(|| HeaderLookupError::NotFound(header.to_string()))?;
        let extra = matches.count();
        if extra > 0 {
            return Err(HeaderLookupError::Ambiguous {
                header: header.to_string(),
                count: extra + 1,
            });
        }
        Ok(found)
    }

    /// The rows whose cell in that column matches. An unknown column matches nothing.
    ///
    /// The predicate sees the displayed content, so callers match on strings —
    /// with a regular expression if they bring their own engine.
    pub fn rows_where(&self, column: ColId, matches: impl Fn(&str) -> bool) -> Vec<RowId> {
        let Some(position) = self.column_position(column) else {
            return Vec::new();
        };
        self.rows
            .iter()
            .filter(|row| matches(&row.cells[position].to_string()))
            .map(|row| row.id)
            .collect()
    }

    /// Every matching cell, for when the column to look at is unknown.
    pub fn cells_where(&self, matches: impl Fn(&str) -> bool) -> Vec<(RowId, ColId)> {
        let mut found = Vec::new();
        for row in &self.rows {
            for (column, cell) in self.columns.iter().zip(&row.cells) {
                if matches(&cell.to_string()) {
                    found.push((row.id, column.id));
                }
            }
        }
        found
    }

    /// An owned copy holding only those rows and columns, in the order they have
    /// here — not the order of the arguments. Ids are kept, so references built
    /// on the whole sheet still work on the extract.
    pub fn subtable(&self, rows: &[RowId], columns: &[ColId]) -> Result<Sheet, SubtableError> {
        for column in columns {
            if self.column_position(*column).is_none() {
                return Err(SubtableError::UnknownColumn(*column));
            }
        }
        for row in rows {
            if self.row_position(*row).is_none() {
                return Err(SubtableError::UnknownRow(*row));
            }
        }

        let kept: Vec<usize> = self
            .columns
            .iter()
            .enumerate()
            .filter(|(_, c)| columns.contains(&c.id))
            .map(|(position, _)| position)
            .collect();

        Ok(Sheet {
            columns: kept.iter().map(|p| self.columns[*p].clone()).collect(),
            rows: self
                .rows
                .iter()
                .filter(|row| rows.contains(&row.id))
                .map(|row| Row {
                    id: row.id,
                    cells: kept.iter().map(|p| row.cells[*p].clone()).collect(),
                })
                .collect(),
        })
    }

    /// Uses `row` as the new header row and drops it along with every row above it.
    ///
    /// Column and remaining row identities are preserved so references built on
    /// the original document remain valid.
    pub fn promote_header_row(&self, row: RowId) -> Result<Sheet, HeaderRowError> {
        let position = self
            .row_position(row)
            .ok_or(HeaderRowError::UnknownRow(row))?;

        let header_cells = &self.rows[position].cells;
        let columns = self
            .columns
            .iter()
            .zip(header_cells)
            .map(|(column, cell)| {
                let text = cell.to_string();
                let trimmed = text.trim();
                let header = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                Column {
                    id: column.id,
                    header,
                }
            })
            .collect();

        let rows = self.rows[position + 1..].to_vec();

        Ok(Sheet { columns, rows })
    }
}

#[cfg(test)]
mod tests;
