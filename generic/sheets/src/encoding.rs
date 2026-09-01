//! Guessing the encoding of a CSV file.
//!
//! A CSV file does not say how it is encoded, and the two answers that matter
//! for a French export — UTF-8 and Windows-1252 — differ exactly on the
//! accented letters. So the assistant guesses, shows the guess in the encoding
//! dropdown, and lets the user overrule it: [`read_csv`] never calls this
//! itself, and honours whatever encoding it is given.
//!
//! [`read_csv`]: crate::read_csv

use encoding_rs::Encoding;

/// The most likely encoding of these bytes.
///
/// A byte order mark is a statement by the file about itself, and is believed.
/// Failing that the guess is statistical, and a short file gives it little to
/// go on — which is why the user can always say otherwise.
pub fn guess_encoding(bytes: &[u8]) -> &'static Encoding {
    if let Some((encoding, _bom_length)) = Encoding::for_bom(bytes) {
        return encoding;
    }

    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    // No top-level domain to hint with — the file comes from a disk, not from
    // the web — and UTF-8 is a permitted answer, since it is the likely one.
    detector.guess(None, true)
}

#[cfg(test)]
mod tests;
