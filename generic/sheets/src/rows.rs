//! Parsing and formatting 1-based row selections like `"2-10, 15, 20-25"`.
//!
//! Users see spreadsheet line numbers starting at 1, whereas [`RowId`] stores
//! the 0-based row index in the original document. [`RowSelection`] bridges the
//! two: it keeps canonical 1-based ranges and offers [`RowSelection::contains_row`]
//! for direct membership checks against a [`RowId`].

use std::fmt::{self, Write};
use std::str::FromStr;

use crate::RowId;

/// A non-empty set of 1-based line numbers, stored as sorted, disjoint,
/// non-adjacent inclusive `(start, end)` ranges.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RowSelection {
    ranges: Vec<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RowSelectionError {
    #[error("row selection is empty")]
    Empty,
    #[error("empty entry in row selection")]
    EmptyToken,
    #[error("row numbers are 1-based; line 0 is invalid")]
    ZeroLineNumber,
    #[error("inverted row range {start}-{end}")]
    InvertedRange { start: u32, end: u32 },
    #[error("invalid row range {0:?}")]
    InvalidRange(String),
    #[error("invalid row number {0:?}")]
    InvalidNumber(String),
    #[error("row number {0:?} is out of range")]
    Overflow(String),
}

impl RowSelection {
    /// The canonical sorted, disjoint, non-adjacent 1-based inclusive ranges.
    pub fn ranges(&self) -> &[(u32, u32)] {
        &self.ranges
    }

    /// Whether the given 1-based line number is included in the selection.
    ///
    /// Returns `false` for `0`.
    pub fn contains(&self, line_number: u32) -> bool {
        if line_number == 0 {
            return false;
        }
        let idx = self.ranges.partition_point(|&(_, end)| end < line_number);
        self.ranges
            .get(idx)
            .is_some_and(|&(start, _)| start <= line_number)
    }

    /// Whether the given 0-based [`RowId`] is included in the selection.
    pub fn contains_row(&self, row: RowId) -> bool {
        row.get()
            .checked_add(1)
            .is_some_and(|line_number| self.contains(line_number))
    }
}

impl fmt::Display for RowSelection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, &(start, end)) in self.ranges.iter().enumerate() {
            if i > 0 {
                f.write_str(",")?;
            }
            if start == end {
                write!(f, "{start}")?;
            } else {
                write!(f, "{start}-{end}")?;
            }
        }
        Ok(())
    }
}

impl FromStr for RowSelection {
    type Err = RowSelectionError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        parse_row_selection(s)
    }
}

/// Parses a 1-based row selection specification such as `"1, 3-5, 10"`.
///
/// Ranges are normalized into sorted, disjoint, non-adjacent inclusive ranges.
pub fn parse_row_selection(spec: &str) -> Result<RowSelection, RowSelectionError> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(RowSelectionError::Empty);
    }

    let mut ranges = Vec::new();
    for raw_token in trimmed.split(',') {
        let token = raw_token.trim();
        if token.is_empty() {
            return Err(RowSelectionError::EmptyToken);
        }

        if let Some((left, right)) = token.split_once('-') {
            if right.contains('-') {
                return Err(RowSelectionError::InvalidRange(token.to_string()));
            }
            let left = left.trim();
            let right = right.trim();
            if left.is_empty() || right.is_empty() {
                return Err(RowSelectionError::InvalidRange(token.to_string()));
            }
            let start = parse_line_number(left)?;
            let end = parse_line_number(right)?;
            if start > end {
                return Err(RowSelectionError::InvertedRange { start, end });
            }
            ranges.push((start, end));
        } else {
            let line = parse_line_number(token)?;
            ranges.push((line, line));
        }
    }

    ranges.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        if let Some(last) = merged.last_mut()
            && start <= last.1.saturating_add(1)
        {
            if end > last.1 {
                last.1 = end;
            }
        } else {
            merged.push((start, end));
        }
    }

    Ok(RowSelection { ranges: merged })
}

fn parse_line_number(token: &str) -> Result<u32, RowSelectionError> {
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_digit()) {
        return Err(RowSelectionError::InvalidNumber(token.to_string()));
    }
    let value = token
        .parse::<u32>()
        .map_err(|_| RowSelectionError::Overflow(token.to_string()))?;
    if value == 0 {
        return Err(RowSelectionError::ZeroLineNumber);
    }
    Ok(value)
}

/// Formats a list of 0-based [`RowId`]s as a canonical 1-based row selection
/// string (e.g. `"1,3-5,10"`), or `""` when `rows` is empty.
pub fn format_row_selection(rows: &[RowId]) -> String {
    if rows.is_empty() {
        return String::new();
    }

    let mut lines: Vec<u64> = rows.iter().map(|r| u64::from(r.get()) + 1).collect();
    lines.sort_unstable();
    lines.dedup();

    let mut out = String::new();
    let mut run_start = lines[0];
    let mut run_end = lines[0];

    for &line in &lines[1..] {
        if line == run_end + 1 {
            run_end = line;
        } else {
            append_range(&mut out, run_start, run_end);
            run_start = line;
            run_end = line;
        }
    }
    append_range(&mut out, run_start, run_end);
    out
}

fn append_range(out: &mut String, start: u64, end: u64) {
    if !out.is_empty() {
        out.push(',');
    }
    if start == end {
        let _ = write!(out, "{start}");
    } else {
        let _ = write!(out, "{start}-{end}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_lines_and_ranges() {
        let single = parse_row_selection("7").unwrap();
        assert_eq!(single.ranges(), &[(7, 7)]);
        assert_eq!(single.to_string(), "7");

        let range = parse_row_selection("2-5").unwrap();
        assert_eq!(range.ranges(), &[(2, 5)]);
        assert_eq!(range.to_string(), "2-5");

        let degenerate = parse_row_selection("4-4").unwrap();
        assert_eq!(degenerate.ranges(), &[(4, 4)]);
        assert_eq!(degenerate.to_string(), "4");
    }

    #[test]
    fn parses_lists_and_ignores_surrounding_whitespace() {
        let selection: RowSelection = "  1 , 3 - 5 ,  10\t".parse().unwrap();
        assert_eq!(selection.ranges(), &[(1, 1), (3, 5), (10, 10)]);
        assert_eq!(selection.to_string(), "1,3-5,10");
    }

    #[test]
    fn sorts_and_merges_overlapping_adjacent_and_duplicate_ranges() {
        let selection = parse_row_selection("10, 4-6, 1-3, 2, 5-8, 10, 12-12, 11").unwrap();
        assert_eq!(selection.ranges(), &[(1, 8), (10, 12)]);
        assert_eq!(selection.to_string(), "1-8,10-12");

        let contained = parse_row_selection("1-20, 5-10, 15").unwrap();
        assert_eq!(contained.ranges(), &[(1, 20)]);
        assert_eq!(contained.to_string(), "1-20");
    }

    #[test]
    fn contains_and_contains_row_membership() {
        let selection = parse_row_selection("1, 4-6, 10").unwrap();

        assert!(!selection.contains(0));
        assert!(selection.contains(1));
        assert!(!selection.contains(2));
        assert!(!selection.contains(3));
        assert!(selection.contains(4));
        assert!(selection.contains(5));
        assert!(selection.contains(6));
        assert!(!selection.contains(7));
        assert!(!selection.contains(9));
        assert!(selection.contains(10));
        assert!(!selection.contains(11));

        // 0-based RowId maps to 1-based line number (id + 1)
        assert!(selection.contains_row(RowId::new(0)));
        assert!(!selection.contains_row(RowId::new(1)));
        assert!(selection.contains_row(RowId::new(3)));
        assert!(selection.contains_row(RowId::new(4)));
        assert!(selection.contains_row(RowId::new(5)));
        assert!(!selection.contains_row(RowId::new(6)));
        assert!(selection.contains_row(RowId::new(9)));
        assert!(!selection.contains_row(RowId::new(10)));
    }

    #[test]
    fn handles_u32_max_without_overflow() {
        let max = u32::MAX;
        let prev = u32::MAX - 1;

        let spec = format!("{max}, {prev}");
        let selection = parse_row_selection(&spec).unwrap();
        assert_eq!(selection.ranges(), &[(prev, max)]);
        assert!(selection.contains(prev));
        assert!(selection.contains(max));
        assert!(!selection.contains(prev - 1));
        assert!(selection.contains_row(RowId::new(max - 1)));
        assert!(!selection.contains_row(RowId::new(max)));

        let dup_max = parse_row_selection(&format!("{max}, {max}-{max}")).unwrap();
        assert_eq!(dup_max.ranges(), &[(max, max)]);

        let full = parse_row_selection(&format!("1-{max}, 5-10")).unwrap();
        assert_eq!(full.ranges(), &[(1, max)]);
    }

    #[test]
    fn rejects_invalid_specifications() {
        assert_eq!(parse_row_selection(""), Err(RowSelectionError::Empty));
        assert_eq!(
            parse_row_selection("   \t\n "),
            Err(RowSelectionError::Empty)
        );

        for spec in [",", "1,", ",1", "1,,2", "1, ,2"] {
            assert_eq!(
                parse_row_selection(spec),
                Err(RowSelectionError::EmptyToken),
                "{spec:?}"
            );
        }

        for spec in ["0", "0-5", "1, 0", "000"] {
            assert_eq!(
                parse_row_selection(spec),
                Err(RowSelectionError::ZeroLineNumber),
                "{spec:?}"
            );
        }

        assert_eq!(
            parse_row_selection("5-2"),
            Err(RowSelectionError::InvertedRange { start: 5, end: 2 })
        );
        assert_eq!(
            parse_row_selection("1, 10 - 3"),
            Err(RowSelectionError::InvertedRange { start: 10, end: 3 })
        );

        for spec in ["1-2-3", "-5", "5-", "-", "1--2"] {
            assert_eq!(
                parse_row_selection(spec),
                Err(RowSelectionError::InvalidRange(spec.to_string())),
                "{spec:?}"
            );
        }

        for (spec, bad) in [
            ("abc", "abc"),
            ("1-abc", "abc"),
            ("abc-5", "abc"),
            ("+1", "+1"),
            ("1 2", "1 2"),
            ("1.5", "1.5"),
            ("1_0", "1_0"),
        ] {
            assert_eq!(
                parse_row_selection(spec),
                Err(RowSelectionError::InvalidNumber(bad.to_string())),
                "{spec:?}"
            );
        }

        let too_big = (u64::from(u32::MAX) + 1).to_string();
        assert_eq!(
            parse_row_selection(&too_big),
            Err(RowSelectionError::Overflow(too_big.clone()))
        );
        assert_eq!(
            parse_row_selection(&format!("1-{too_big}")),
            Err(RowSelectionError::Overflow(too_big))
        );
        assert_eq!(
            parse_row_selection("999999999999999999999999"),
            Err(RowSelectionError::Overflow(
                "999999999999999999999999".to_string()
            ))
        );
    }

    #[test]
    fn formats_row_selections() {
        assert_eq!(format_row_selection(&[]), "");
        assert_eq!(format_row_selection(&[RowId::new(0)]), "1");
        assert_eq!(format_row_selection(&[RowId::new(0), RowId::new(1)]), "1-2");
        assert_eq!(
            format_row_selection(&[
                RowId::new(9),
                RowId::new(2),
                RowId::new(4),
                RowId::new(3),
                RowId::new(2),
                RowId::new(0),
            ]),
            "1,3-5,10"
        );
        assert_eq!(
            format_row_selection(&[RowId::new(u32::MAX)]),
            (u64::from(u32::MAX) + 1).to_string()
        );
    }

    #[test]
    fn format_and_parse_round_trip() {
        let rows = [
            RowId::new(0),
            RowId::new(2),
            RowId::new(3),
            RowId::new(4),
            RowId::new(7),
            RowId::new(8),
            RowId::new(12),
        ];
        let formatted = format_row_selection(&rows);
        assert_eq!(formatted, "1,3-5,8-9,13");

        let parsed = parse_row_selection(&formatted).unwrap();
        assert_eq!(parsed.to_string(), formatted);
        for id in 0..20 {
            let row = RowId::new(id);
            assert_eq!(parsed.contains_row(row), rows.contains(&row), "row {id}");
        }
    }
}
