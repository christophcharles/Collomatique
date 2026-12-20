use super::*;

/// Enough French text for a statistical guess to have something to work on —
/// a two-line export of the kind the assistant is given.
const FRENCH: &str = "Prénom;Nom;Établissement\n\
                      Amélie;Doré;Lycée Saint-Exupéry\n\
                      Gaëtan;Lévêque;Collège des Trois-Chênes\n";

#[test]
fn a_byte_order_mark_is_believed() {
    let cases = [
        (b"\xEF\xBB\xBF".as_slice(), encoding_rs::UTF_8),
        (b"\xFF\xFE".as_slice(), encoding_rs::UTF_16LE),
        (b"\xFE\xFF".as_slice(), encoding_rs::UTF_16BE),
    ];

    for (bom, expected) in cases {
        let mut bytes = bom.to_vec();
        bytes.extend_from_slice(b"Nom;Groupe\n");
        assert_eq!(guess_encoding(&bytes), expected, "{bom:?}");
    }
}

#[test]
fn the_byte_order_mark_wins_over_what_the_rest_of_the_file_looks_like() {
    // The tail is Windows-1252, and would be guessed as such on its own; the
    // mark says UTF-8, and a file is trusted about itself.
    let (tail, _, _) = encoding_rs::WINDOWS_1252.encode(FRENCH);
    let mut bytes = b"\xEF\xBB\xBF".to_vec();
    bytes.extend_from_slice(&tail);

    assert_eq!(guess_encoding(&bytes), encoding_rs::UTF_8);
}

#[test]
fn french_text_without_a_mark_is_guessed_from_its_bytes() {
    assert_eq!(guess_encoding(FRENCH.as_bytes()), encoding_rs::UTF_8);

    let (windows, _, _) = encoding_rs::WINDOWS_1252.encode(FRENCH);
    assert_eq!(guess_encoding(&windows), encoding_rs::WINDOWS_1252);
}

#[test]
fn the_guess_is_only_a_guess_but_it_is_always_an_answer() {
    // Nothing to go on at all: still an encoding, so the dropdown always has a
    // pre-filled value and the user takes it from there.
    guess_encoding(b"");
    guess_encoding(b"Nom;Groupe\n");
}
