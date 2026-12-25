//! Reading a CSV file into a [`Sheet`].
//!
//! CSV carries no types: every field becomes [`Cell::Text`] or [`Cell::Empty`],
//! and the typing work is left to the converting accessors of [`Cell`].

use std::path::{Path, PathBuf};

use crate::{Cell, ColId, RowId, Sheet};

/// How to read a CSV file. All three are import parameters the user sets, and
/// the assistant merely pre-fills.
pub struct CsvOptions {
    /// The chosen encoding always wins: it is never overridden by a byte order
    /// mark or by any sniffing.
    pub encoding: &'static encoding_rs::Encoding,
    /// `b','`, `b';'` (the usual French export), `b'\t'`…
    pub delimiter: u8,
    pub first_row_is_header: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum CsvError {
    #[error("cannot read the file {path:?}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("the CSV data is malformed")]
    Malformed(#[from] ::csv::Error),
}

/// Reads CSV bytes with the given options.
///
/// Decoding never fails — bytes that mean nothing in the chosen encoding become
/// replacement characters, which is what makes a wrong encoding visible in the
/// preview instead of fatal.
pub fn read_csv(bytes: &[u8], options: &CsvOptions) -> Result<Sheet, CsvError> {
    // Only a byte order mark of the chosen encoding is dropped, so it never
    // pollutes the first header; a foreign one is left in as the mojibake it is.
    let (text, _had_errors) = options.encoding.decode_with_bom_removal(bytes);

    let mut reader = ::csv::ReaderBuilder::new()
        .delimiter(options.delimiter)
        // The header row is handled below, so that it takes part in the
        // ragged-width padding like any other row.
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());

    let mut records = Vec::new();
    for record in reader.records() {
        records.push(record?);
    }

    let width = records.iter().map(|record| record.len()).max().unwrap_or(0);

    let mut numbered = records.into_iter().enumerate();
    let header_row = if options.first_row_is_header {
        numbered.next().map(|(_, record)| record)
    } else {
        None
    };

    let columns = (0..width)
        .map(|position| {
            let header = header_row
                .as_ref()
                .and_then(|record| record.get(position))
                .filter(|field| !field.is_empty())
                .map(|field| field.to_owned());
            (ColId::new(position as u32), header)
        })
        .collect();

    let rows = numbered
        .map(|(position, record)| {
            let mut cells: Vec<_> = record.iter().map(Cell::text).collect();
            cells.resize(width, Cell::Empty);
            (RowId::new(position as u32), cells)
        })
        .collect();

    Ok(Sheet::new(columns, rows)
        .expect("ids are document positions and every row is padded to the sheet width"))
}

/// Reads a CSV file from disk with the given options.
pub fn read_csv_file(path: &Path, options: &CsvOptions) -> Result<Sheet, CsvError> {
    let bytes = std::fs::read(path).map_err(|source| CsvError::Io {
        path: path.to_owned(),
        source,
    })?;
    read_csv(&bytes, options)
}

#[cfg(test)]
mod tests;
