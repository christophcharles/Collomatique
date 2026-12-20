//! Reading a calc sheet — ods, xlsx and the other formats calamine knows — as
//! a [`Sheet`].
//!
//! A workbook holds several sheets, and the assistant lets the user pick one:
//! [`CalcWorkbook::open`] lists the names, [`CalcWorkbook::read_sheet`] reads
//! the chosen one with its own options. Encoding is not a parameter here — a
//! calc file is zipped XML and says its own encoding.

use std::path::{Path, PathBuf};

use calamine::{Data, DataType, Range, Reader};

use crate::{Cell, ColId, RowId, Sheet};

pub struct CalcOptions {
    pub first_row_is_header: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum CalcError {
    #[error("cannot open the document {path:?}")]
    Open {
        path: PathBuf,
        source: calamine::Error,
    },
    #[error("the document has no sheet number {index}, only {count}")]
    NoSuchSheet { index: usize, count: usize },
    #[error("cannot read the sheet {name:?}")]
    UnreadableSheet {
        name: String,
        source: calamine::Error,
    },
}

pub struct CalcWorkbook {
    book: calamine::Sheets<std::io::BufReader<std::fs::File>>,
    names: Vec<String>,
}

impl CalcWorkbook {
    pub fn open(path: &Path) -> Result<CalcWorkbook, CalcError> {
        let book = calamine::open_workbook_auto(path).map_err(|source| CalcError::Open {
            path: path.to_owned(),
            source,
        })?;
        let names = book.sheet_names().to_vec();
        Ok(CalcWorkbook { book, names })
    }

    /// The sheet names, in document order — what the user picks from.
    pub fn sheet_names(&self) -> &[String] {
        &self.names
    }

    /// Reads one sheet, by its position in [`CalcWorkbook::sheet_names`].
    pub fn read_sheet(&mut self, index: usize, options: &CalcOptions) -> Result<Sheet, CalcError> {
        let name = self
            .names
            .get(index)
            .ok_or(CalcError::NoSuchSheet {
                index,
                count: self.names.len(),
            })?
            .clone();
        let range = self
            .book
            .worksheet_range(&name)
            .map_err(|source| CalcError::UnreadableSheet { name, source })?;
        Ok(sheet_from_range(&range, options))
    }
}

fn sheet_from_range(range: &Range<Data>, options: &CalcOptions) -> Sheet {
    // A sheet whose data starts at C5 is read from there, and the ids stay the
    // numbers the user sees in the spreadsheet.
    let (first_row, first_column) = range.start().unwrap_or((0, 0));

    let cells: Vec<Vec<Cell>> = range
        .rows()
        .map(|row| row.iter().map(cell_from_data).collect())
        .collect();

    // A spreadsheet remembers cells that were once used, so the range usually
    // trails empty rows and columns. Interior empty cells are data and stay.
    let width = cells.iter().map(|row| filled_width(row)).max().unwrap_or(0);
    let height = cells
        .iter()
        .rposition(|row| filled_width(row) != 0)
        .map_or(0, |position| position + 1);

    let mut numbered = cells
        .into_iter()
        .take(height)
        .map(|mut row| {
            row.resize(width, Cell::Empty);
            row
        })
        .enumerate();

    let header_row = if options.first_row_is_header {
        numbered.next().map(|(_, row)| row)
    } else {
        None
    };

    let columns = (0..width)
        .map(|position| {
            let header = header_row
                .as_ref()
                .and_then(|row| row.get(position))
                .map(Cell::to_string)
                .filter(|header| !header.is_empty());
            (ColId::new(first_column + position as u32), header)
        })
        .collect();

    let rows = numbered
        .map(|(position, row)| (RowId::new(first_row + position as u32), row))
        .collect();

    Sheet::new(columns, rows)
        .expect("ids are document positions and every row is padded to the sheet width")
}

/// How wide the row is once its trailing empty cells are dropped.
fn filled_width(row: &[Cell]) -> usize {
    row.iter()
        .rposition(|cell| *cell != Cell::Empty)
        .map_or(0, |position| position + 1)
}

fn cell_from_data(data: &Data) -> Cell {
    match data {
        Data::Empty => Cell::Empty,
        Data::String(text) => Cell::text(text.as_str()),
        Data::Int(number) => Cell::Int(*number),
        Data::Float(number) => Cell::Float(*number),
        Data::Bool(boolean) => Cell::Bool(*boolean),
        Data::Error(error) => Cell::Error(error.to_string()),
        // The serial number of a spreadsheet says nothing about which of the
        // three the cell means, so the shape of the number decides: a whole one
        // is a date, one below a day is a time of day, anything else is both.
        Data::DateTime(datetime) => {
            let serial = datetime.as_f64();
            if datetime.is_duration() {
                datetime
                    .as_duration()
                    .map_or(Cell::Float(serial), Cell::Duration)
            } else {
                match datetime.as_datetime() {
                    // Out of the range chrono can hold: the serial is all we
                    // have, and it is the truth.
                    None => Cell::Float(serial),
                    Some(datetime) if serial < 1.0 => Cell::Time(datetime.time()),
                    Some(datetime) if serial.fract() == 0.0 => Cell::Date(datetime.date()),
                    Some(datetime) => Cell::DateTime(datetime),
                }
            }
        }
        // The ods path: the document wrote the value in ISO form, and there the
        // date and the time are told apart by the text itself.
        Data::DateTimeIso(text) => {
            let parsed = if text.contains('T') {
                data.as_datetime().map(Cell::DateTime)
            } else {
                data.as_date().map(Cell::Date)
            };
            parsed.unwrap_or_else(|| Cell::text(text.as_str()))
        }
        Data::DurationIso(text) => data
            .as_duration()
            .map(Cell::Duration)
            .unwrap_or_else(|| Cell::text(text.as_str())),
    }
}

#[cfg(test)]
mod tests;
