//! Bounded exact-solver (HiGHS) console ring buffer and GTK4 scrollable log viewer (Plans 6–6b).
//!
//! Architecture:
//! - [`ConsoleRingBuffer`]: pure, headless-testable ring buffer capped at
//!   [`MAX_EXACT_CONSOLE_LINES`], tracking total received/dropped lines and providing
//!   the live tail slice for the dashboard exact-solver summary card.
//! - [`ExactConsoleView`]: read-only monospace GTK4 `TextView` inside a
//!   `ScrolledWindow` with single-batch insertion, bounded `TextBuffer` trimming,
//!   and smart auto-scroll that respects manual user scrolling.

use std::collections::VecDeque;

use gtk::glib;
use gtk::prelude::{AdjustmentExt, ObjectExt, TextBufferExt, TextViewExt, WidgetExt};
use relm4::gtk;

/// Maximum number of lines retained in both [`ConsoleRingBuffer`] and [`ExactConsoleView`].
pub const MAX_EXACT_CONSOLE_LINES: usize = 3_000;

/// Distance from the bottom of the scrolled console (in logical pixels) within which
/// incoming batches keep auto-scrolling to the newest line.
pub const AUTO_SCROLL_TOLERANCE_PX: f64 = 24.0;

// ---------------------------------------------------------------------------
// Pure headless-testable ring buffer
// ---------------------------------------------------------------------------

/// Bounded FIFO ring buffer of normalized exact-solver (HiGHS) console lines.
#[derive(Debug, Clone)]
pub struct ConsoleRingBuffer {
    lines: VecDeque<String>,
    max_lines: usize,
    total_received: u64,
    total_dropped: u64,
}

impl Default for ConsoleRingBuffer {
    fn default() -> Self {
        Self::new(MAX_EXACT_CONSOLE_LINES)
    }
}

impl ConsoleRingBuffer {
    /// Create an empty ring buffer keeping at most `max_lines.max(1)` lines.
    pub fn new(max_lines: usize) -> Self {
        let cap = max_lines.max(1);
        Self {
            lines: VecDeque::new(),
            max_lines: cap,
            total_received: 0,
            total_dropped: 0,
        }
    }

    /// Append a batch of lines, evicting the oldest entries whenever the buffer
    /// exceeds its capacity. Returns the number of lines ingested from `batch`.
    pub fn push_batch(&mut self, batch: impl IntoIterator<Item = String>) -> usize {
        let mut added = 0usize;
        for line in batch {
            if self.lines.len() >= self.max_lines {
                self.lines.pop_front();
                self.total_dropped = self.total_dropped.saturating_add(1);
            }
            self.lines.push_back(line);
            self.total_received = self.total_received.saturating_add(1);
            added += 1;
        }
        added
    }

    /// Clear all buffered lines and reset reception/eviction counters.
    pub fn clear(&mut self) {
        self.lines.clear();
        self.total_received = 0;
        self.total_dropped = 0;
    }

    /// Return up to the last `n` buffered lines in oldest-to-newest order.
    pub fn tail(&self, n: usize) -> Vec<&str> {
        if n == 0 || self.lines.is_empty() {
            return Vec::new();
        }
        let skip = self.lines.len().saturating_sub(n);
        self.lines.iter().skip(skip).map(String::as_str).collect()
    }

    /// Number of lines currently stored in the ring buffer.
    #[inline]
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Returns `true` if no lines are currently stored.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Total number of lines received since creation or the last [`Self::clear`].
    #[inline]
    pub fn total_received(&self) -> u64 {
        self.total_received
    }

    /// Total number of oldest lines evicted due to capacity bounds since creation
    /// or the last [`Self::clear`].
    #[inline]
    #[allow(dead_code)] // Exposed as part of ConsoleRingBuffer telemetry contract & tests.
    pub fn total_dropped(&self) -> u64 {
        self.total_dropped
    }

    /// Iterate over all currently retained lines in oldest-to-newest order.
    pub fn iter(&self) -> std::collections::vec_deque::Iter<'_, String> {
        self.lines.iter()
    }
}

// ---------------------------------------------------------------------------
// GTK4 scrollable console widget (`ExactConsoleView`)
// ---------------------------------------------------------------------------

/// Read-only monospace GTK4 console view with bounded buffer trimming and smart
/// auto-scroll. Always visible inside the exact-solver detail tab (no toggle button).
pub struct ExactConsoleView {
    scrolled: gtk::ScrolledWindow,
    #[allow(dead_code)] // Kept alive as child of `scrolled` and available for future inspection.
    text_view: gtk::TextView,
    buffer: gtk::TextBuffer,
    max_lines: usize,
}

impl ExactConsoleView {
    /// Create a new [`ExactConsoleView`] capped at [`MAX_EXACT_CONSOLE_LINES`].
    pub fn new() -> Self {
        Self::with_max_lines(MAX_EXACT_CONSOLE_LINES)
    }

    /// Create a new [`ExactConsoleView`] capped at `max_lines.max(1)`.
    pub fn with_max_lines(max_lines: usize) -> Self {
        let buffer = gtk::TextBuffer::new(None);
        let text_view = gtk::TextView::with_buffer(&buffer);
        text_view.set_editable(false);
        text_view.set_cursor_visible(false);
        text_view.set_monospace(true);
        text_view.set_wrap_mode(gtk::WrapMode::None);
        text_view.set_top_margin(8);
        text_view.set_bottom_margin(8);
        text_view.set_left_margin(10);
        text_view.set_right_margin(10);
        text_view.add_css_class("monospace");

        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_hexpand(true);
        scrolled.set_vexpand(true);
        scrolled.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
        scrolled.add_css_class("card");
        scrolled.set_child(Some(&text_view));

        Self {
            scrolled,
            text_view,
            buffer,
            max_lines: max_lines.max(1),
        }
    }

    /// Root GTK widget to mount in the exact-solver tab layout.
    #[inline]
    pub fn widget(&self) -> &gtk::ScrolledWindow {
        &self.scrolled
    }

    /// Clear all text from the underlying `gtk::TextBuffer`.
    #[allow(dead_code)] // Public console reset helper.
    pub fn clear(&self) {
        self.buffer.set_text("");
    }

    /// Append a batch of lines in a single `TextBuffer::insert`, trim oldest lines
    /// above `max_lines`, and schedule an idle scroll to bottom only when the view
    /// was already anchored at the bottom before insertion.
    pub fn append_lines(&self, lines: &[&str]) {
        if lines.is_empty() {
            return;
        }

        let vadj = self.scrolled.vadjustment();
        let at_bottom = Self::is_at_bottom(&vadj);

        let has_existing = self.buffer.char_count() > 0;
        let total_bytes: usize = lines.iter().map(|s| s.len() + 1).sum();
        let mut joined = String::with_capacity(total_bytes);
        if has_existing {
            joined.push('\n');
        }
        for (idx, line) in lines.iter().enumerate() {
            if idx > 0 {
                joined.push('\n');
            }
            joined.push_str(line);
        }

        let mut end_iter = self.buffer.end_iter();
        self.buffer.insert(&mut end_iter, &joined);

        let cap = i32::try_from(self.max_lines).unwrap_or(i32::MAX);
        let excess = self.buffer.line_count().saturating_sub(cap);
        if excess > 0 {
            let mut start = self.buffer.start_iter();
            if let Some(mut cut) = self.buffer.iter_at_line(excess) {
                self.buffer.delete(&mut start, &mut cut);
            }
        }

        if at_bottom {
            Self::schedule_scroll_to_bottom(&vadj);
        }
    }

    /// Convenience wrapper accepting owned `String` slices.
    pub fn append_owned_lines(&self, lines: &[String]) {
        if lines.is_empty() {
            return;
        }
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        self.append_lines(&refs);
    }

    /// Replace the entire buffer contents from `ring` (used when re-syncing after
    /// the exact-solver tab was hidden long enough for the ring buffer to wrap).
    pub fn replace_from_ring(&self, ring: &ConsoleRingBuffer) {
        let vadj = self.scrolled.vadjustment();
        let at_bottom = Self::is_at_bottom(&vadj);

        if ring.is_empty() {
            self.buffer.set_text("");
            return;
        }

        let total_bytes: usize = ring.iter().map(|s| s.len() + 1).sum();
        let mut joined = String::with_capacity(total_bytes);
        for (idx, line) in ring.iter().enumerate() {
            if idx > 0 {
                joined.push('\n');
            }
            joined.push_str(line);
        }
        self.buffer.set_text(&joined);

        if at_bottom {
            Self::schedule_scroll_to_bottom(&vadj);
        }
    }

    fn is_at_bottom(vadj: &gtk::Adjustment) -> bool {
        let upper = vadj.upper();
        let page_size = vadj.page_size();
        upper <= page_size + 1.0 || vadj.value() + page_size >= upper - AUTO_SCROLL_TOLERANCE_PX
    }

    fn schedule_scroll_to_bottom(vadj: &gtk::Adjustment) {
        let vadj_weak = vadj.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(vadj) = vadj_weak.upgrade() {
                let target = (vadj.upper() - vadj.page_size()).max(vadj.lower());
                vadj.set_value(target);
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Headless unit tests (zero GTK display / main-loop requirement)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_default_eviction_and_counters_at_3000() {
        let mut buf = ConsoleRingBuffer::default();
        assert!(buf.is_empty());
        assert_eq!(buf.len(), 0);
        assert_eq!(buf.total_received(), 0);
        assert_eq!(buf.total_dropped(), 0);
        assert!(buf.tail(4).is_empty());

        let total = 5_000usize;
        let added = buf.push_batch((0..total).map(|i| format!("HiGHS line {i}")));
        assert_eq!(added, total);
        assert!(!buf.is_empty());
        assert_eq!(buf.len(), MAX_EXACT_CONSOLE_LINES);
        assert_eq!(buf.total_received(), total as u64);
        assert_eq!(
            buf.total_dropped(),
            (total - MAX_EXACT_CONSOLE_LINES) as u64
        );

        let expected_first = format!("HiGHS line {}", total - MAX_EXACT_CONSOLE_LINES);
        assert_eq!(
            buf.iter().next().map(String::as_str),
            Some(expected_first.as_str())
        );
        assert_eq!(
            buf.tail(4),
            vec![
                "HiGHS line 4996",
                "HiGHS line 4997",
                "HiGHS line 4998",
                "HiGHS line 4999",
            ]
        );
    }

    #[test]
    fn ring_buffer_tail_handles_zero_two_ten_and_clear() {
        let mut buf = ConsoleRingBuffer::new(100);
        assert!(buf.tail(4).is_empty());
        assert!(buf.tail(0).is_empty());

        // 2 lines -> tail(4) returns all 2 in order.
        buf.push_batch(["line-0".to_string(), "line-1".to_string()]);
        assert_eq!(buf.len(), 2);
        assert_eq!(buf.tail(4), vec!["line-0", "line-1"]);
        assert!(buf.tail(0).is_empty());

        // 10 lines total -> tail(4) returns lines 6..=9.
        buf.push_batch((2..10).map(|i| format!("line-{i}")));
        assert_eq!(buf.len(), 10);
        assert_eq!(buf.total_received(), 10);
        assert_eq!(buf.total_dropped(), 0);
        assert_eq!(buf.tail(4), vec!["line-6", "line-7", "line-8", "line-9"]);

        // Clear resets lines and counters completely.
        buf.clear();
        assert!(buf.is_empty());
        assert_eq!(buf.len(), 0);
        assert_eq!(buf.total_received(), 0);
        assert_eq!(buf.total_dropped(), 0);
        assert!(buf.tail(4).is_empty());
    }

    #[test]
    fn ring_buffer_clamps_zero_capacity_to_one() {
        let mut buf = ConsoleRingBuffer::new(0);
        assert_eq!(
            buf.push_batch(["a".to_string(), "b".to_string(), "c".to_string()]),
            3
        );
        assert_eq!(buf.len(), 1);
        assert_eq!(buf.total_received(), 3);
        assert_eq!(buf.total_dropped(), 2);
        assert_eq!(buf.tail(4), vec!["c"]);
    }
}
