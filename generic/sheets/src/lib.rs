//! Reading tabular documents — CSV files and calc sheets — as one generic table.
//!
//! Everything downstream of this crate works on a [`Sheet`], whatever the file
//! it came from. Two ideas make that possible:
//!
//! - a [`Cell`] is *typed* and faithful to the document (a calc sheet knows a
//!   date is a date, a CSV only ever has text), but the accessors *convert*:
//!   [`Cell::to_date`] returns the native date of a calc sheet and parses the
//!   text of a CSV, in ISO or French form. So the same reading code eats every
//!   format;
//! - rows and columns have both a stable identity — their position in the
//!   *original* document — and a current position in the sheet at hand.

mod calc;
mod csv;
mod encoding;
mod rows;
mod sheet;

pub use calc::{CalcError, CalcOptions, CalcWorkbook};
pub use csv::{CsvError, CsvOptions, read_csv, read_csv_file};
pub use encoding::guess_encoding;
pub use rows::{RowSelection, RowSelectionError, format_row_selection, parse_row_selection};
pub use sheet::{
    Cell, CellConvError, CellType, ColId, HeaderLookupError, HeaderRowError, RowId, Sheet,
    SheetBuildError, SubtableError,
};
