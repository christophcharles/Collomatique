use encoding_rs::Encoding;
use std::path::Path;

use crate::widgets::sheet_params::CalcPayload;

// Pure-Rust data model and French catalog for the Import Assistant v2;
// `allow(dead_code)` will be removed once codegen and Panel 2/3 UI wire them in.
#[allow(dead_code)]
pub mod catalog;
#[allow(dead_code)]
pub mod codegen;
#[allow(dead_code)]
pub mod model;
pub mod sheet_params_dialog;
pub mod window;

/// Which reader a document goes through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentKind {
    Csv,
    Calc,
}

/// The reader a path calls for.
///
/// Only the three spreadsheet extensions go to the calc reader. Everything
/// else -- including a file with no extension at all -- is tried as CSV, which
/// is the reader that can complain in a way the user can act on.
pub fn detect_kind(path: &Path) -> DocumentKind {
    let extension = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default();

    match extension.as_str() {
        "ods" | "xlsx" | "xls" => DocumentKind::Calc,
        _ => DocumentKind::Csv,
    }
}

/// A document read from disk, on its way to the assistant window.
#[derive(Debug)]
pub enum DocumentPayload {
    Csv {
        bytes: Vec<u8>,
        guessed_encoding: &'static Encoding,
    },
    Calc(CalcPayload),
}
