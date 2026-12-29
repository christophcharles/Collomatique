//! Structured exact-solver lifecycle telemetry, cooperation metrics, and bounded console log streaming.

use std::collections::VecDeque;

use collomatique_ir_solver::IrSolverEvent;

use crate::config::ExactBackend;

/// Maximum number of normalized exact-solver log lines buffered in [`BoundedLogQueue`] before
/// oldest lines are dropped to keep memory bounded and never stall log producer threads.
pub const MAX_PENDING_LOG_LINES: usize = 2_048;

/// Maximum number of log lines emitted in a single [`CooperativeEvent::ExactLogLines`] batch
/// (including any synthetic omission summary line).
pub const LOG_BATCH_LIMIT: usize = 128;

/// Absolute magnitude cutoff above which exact-solver scalar values (e.g. `±1e50` sentinel bounds
/// or uninitialized objectives) are treated as invalid/absent.
pub const EXACT_SENTINEL_LIMIT: f64 = 1e30;

/// Return `true` iff `v` is finite and strictly within `(-EXACT_SENTINEL_LIMIT, EXACT_SENTINEL_LIMIT)`.
#[inline]
pub(crate) fn is_valid_exact_scalar(v: f64) -> bool {
    v.is_finite() && v.abs() < EXACT_SENTINEL_LIMIT
}

/// Explicit lifecycle phase of the exact ILP solver coordinator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ExactPhase {
    /// Waiting on `CooperativeHub::wait_for_first_incumbent` during the warm-start grace window.
    #[default]
    WaitingWarmStart,
    /// Lowering the `IrModel` into an ILP `ProblemDesc` + `IlpColumnMap`.
    LoweringIlp,
    /// Initializing the exact solver backend and transmitting the ILP + optional MIP start.
    Starting,
    /// Exact branch-and-cut solver is actively running.
    Running,
    /// Exact solver terminated cleanly (Optimal, Infeasible, Stopped, or time limit).
    Done,
    /// Exact solver was skipped (e.g. fast `FirstSolution`, root infeasibility, or time budget exhausted).
    Skipped,
    /// Exact solver failed or disconnected (fatal in `ExactOnly`, non-fatal fallback in `HybridCooperative`).
    Failed,
}

/// Snapshot of exact-solver lifecycle, ILP dimensions, and bidirectional cooperation metrics.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct ExactTelemetry {
    /// Exact ILP solver backend producing this telemetry snapshot.
    pub backend: ExactBackend,
    pub phase: ExactPhase,
    /// Number of ILP columns (`problem_desc.variables.len()`), once lowering finishes.
    pub ilp_cols: Option<usize>,
    /// Number of ILP constraints (`problem_desc.constraints.len()`), once lowering finishes.
    pub ilp_rows: Option<usize>,
    /// Whether an initial heuristic MIP start was sent to the exact solver at startup.
    pub warm_start_sent: bool,
    /// Exact objective of the initial MIP start sent to the exact solver, if any.
    pub warm_start_objective: Option<f64>,
    /// Number of strictly better hub incumbents injected live into the running exact solver.
    pub live_injections_sent: u64,
    /// Number of feasible incumbents received from the exact solver and validated by `CompiledEvaluator`.
    #[cfg_attr(feature = "serde", serde(alias = "cbc_incumbents_received"))]
    pub exact_incumbents_received: u64,
    /// Number of validated exact-solver incumbents that strictly improved the global hub incumbent.
    #[cfg_attr(feature = "serde", serde(alias = "cbc_incumbents_accepted"))]
    pub exact_incumbents_accepted: u64,
    /// Monotone best valid dual (lower) bound reported by the exact solver (`|b| < 1e30` and finite).
    pub dual_bound: Option<f64>,
    /// Best verified primal objective reported by the exact solver (or raw finite `best_obj`).
    #[cfg_attr(feature = "serde", serde(alias = "cbc_best_objective"))]
    pub exact_best_objective: Option<f64>,
    /// Number of branch-and-bound nodes explored by the exact solver.
    pub nodes: u64,
    /// Wall-clock elapsed time since the cooperative solve started (ms).
    pub elapsed_ms: u64,
    /// Optional human-readable detail (e.g. terminal proof, skip reason, or error message).
    pub status_detail: Option<String>,
}

impl ExactTelemetry {
    /// Create a fresh telemetry snapshot for the given exact backend.
    pub fn new(backend: ExactBackend) -> Self {
        Self {
            backend,
            ..Self::default()
        }
    }
}

/// Unified cooperative telemetry stream combining `ir-solver` events and exact-solver events.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[allow(clippy::large_enum_variant)]
pub enum CooperativeEvent {
    /// Standard IR solver event (`Snapshot`, `Incumbent`, `Finished`).
    Solver(IrSolverEvent),
    /// Updated exact-solver lifecycle state and cooperation metrics.
    #[cfg_attr(feature = "serde", serde(alias = "CbcStatus"))]
    ExactStatus(ExactTelemetry),
    /// Batched, normalized console log lines from the exact solver
    /// (emitted only when `CooperativeConfig::exact_disable_logging == false`).
    #[cfg_attr(feature = "serde", serde(alias = "CbcLogLines"))]
    ExactLogLines(Vec<String>),
}

/// Normalize a raw console line emitted by an exact solver:
///
/// 1. Trim trailing `\r` / `\n`.
/// 2. Strip ANSI CSI escape sequences (`\x1b[` + parameter bytes `0x30..=0x3F`* +
///    intermediate bytes `0x20..=0x2F`* + final byte `0x40..=0x7E`), safely consuming
///    truncated CSI sequences to EOF while preserving all multi-byte UTF-8 sequences.
/// 3. If any internal `\r` remains (progress overwrite), split on `\r` and return
///    the last non-empty segment (or `""`).
pub(crate) fn normalize_exact_log_line(raw: &str) -> String {
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    let bytes = trimmed.as_bytes();

    // Fast path when neither ESC nor CR appears in the trimmed line.
    if !bytes.contains(&0x1B) && !bytes.contains(&b'\r') {
        return trimmed.to_string();
    }

    let mut cleaned = String::with_capacity(trimmed.len());
    let mut chunk_start = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == 0x1B && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            cleaned.push_str(&trimmed[chunk_start..i]);
            let mut j = i + 2;
            while j < bytes.len() && (0x30..=0x3F).contains(&bytes[j]) {
                j += 1;
            }
            while j < bytes.len() && (0x20..=0x2F).contains(&bytes[j]) {
                j += 1;
            }
            if j < bytes.len() && (0x40..=0x7E).contains(&bytes[j]) {
                j += 1;
            }
            // All bytes skipped in [i..j] are strictly ASCII (< 0x80), so `j` is always
            // a valid UTF-8 character boundary.
            i = j;
            chunk_start = j;
        } else {
            i += 1;
        }
    }
    cleaned.push_str(&trimmed[chunk_start..]);

    if cleaned.contains('\r') {
        cleaned
            .split('\r')
            .rfind(|seg| !seg.is_empty())
            .unwrap_or("")
            .to_string()
    } else {
        cleaned
    }
}

/// Bounded drop-oldest FIFO queue buffering normalized exact-solver console lines between
/// log producer callbacks/threads and the coordinator event loop.
#[derive(Debug, Default)]
pub(crate) struct BoundedLogQueue {
    lines: VecDeque<String>,
    dropped_count: u64,
}

impl BoundedLogQueue {
    pub(crate) fn new() -> Self {
        Self {
            lines: VecDeque::new(),
            dropped_count: 0,
        }
    }

    /// Number of buffered log lines currently waiting in the queue.
    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.lines.len()
    }

    /// Append a normalized log line in O(1) amortized time. If the queue is at
    /// [`MAX_PENDING_LOG_LINES`], drops the oldest pending line and increments `dropped_count`.
    pub(crate) fn push(&mut self, line: String) {
        if self.lines.len() >= MAX_PENDING_LOG_LINES {
            self.lines.pop_front();
            self.dropped_count = self.dropped_count.saturating_add(1);
        }
        self.lines.push_back(line);
    }

    /// Drain at most [`LOG_BATCH_LIMIT`] lines in FIFO order.
    ///
    /// Returns an empty `Vec` when no lines and no dropped count are pending.
    /// When `dropped_count > 0`, prepends `"[… {dropped} lignes omises]"` as the first
    /// element of the returned batch and drains at most `LOG_BATCH_LIMIT - 1` lines so
    /// the returned batch length is strictly `<= LOG_BATCH_LIMIT`.
    pub(crate) fn drain_batch(&mut self) -> Vec<String> {
        if self.lines.is_empty() && self.dropped_count == 0 {
            return Vec::new();
        }
        let has_dropped = self.dropped_count > 0;
        let capacity = self
            .lines
            .len()
            .saturating_add(usize::from(has_dropped))
            .min(LOG_BATCH_LIMIT);
        let mut batch = Vec::with_capacity(capacity);

        if has_dropped {
            let dropped = self.dropped_count;
            self.dropped_count = 0;
            batch.push(format!("[… {dropped} lignes omises]"));
        }

        let remaining = LOG_BATCH_LIMIT.saturating_sub(batch.len());
        for _ in 0..remaining {
            match self.lines.pop_front() {
                Some(line) => batch.push(line),
                None => break,
            }
        }
        batch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_exact_log_line_handles_crlf_cr_ansi_and_utf8() {
        // Plain CRLF / LF trimming.
        assert_eq!(
            normalize_exact_log_line("Cbc0012I Integer solution of 42 found\r\n"),
            "Cbc0012I Integer solution of 42 found"
        );
        assert_eq!(normalize_exact_log_line("line\n"), "line");
        assert_eq!(normalize_exact_log_line("\r\n"), "");

        // ANSI CSI sequences (SGR, cursor/erase, intermediate bytes) stripped cleanly.
        assert_eq!(
            normalize_exact_log_line(
                "\x1b[1;32mOptimal\x1b[0m — \x1b[38;5;208mécart 0,0 %\x1b[0m\r\n"
            ),
            "Optimal — écart 0,0 %"
        );
        assert_eq!(normalize_exact_log_line("abc\x1b[0 Kdef\x1b[2J"), "abcdef");

        // Truncated CSI at EOF is safely consumed without panicking.
        assert_eq!(normalize_exact_log_line("prefix\x1b[31"), "prefix");
        assert_eq!(normalize_exact_log_line("prefix\x1b["), "prefix");
        // Truncated CSI immediately before multi-byte UTF-8 preserves valid UTF-8.
        assert_eq!(normalize_exact_log_line("début\x1b[31éfin"), "débutéfin");

        // Internal carriage-return overwrites keep the last non-empty segment.
        assert_eq!(
            normalize_exact_log_line("progress 10%\rprogress 50%\rprogress 100%\r\n"),
            "progress 100%"
        );
        assert_eq!(
            normalize_exact_log_line("\x1b[33mstep 1\x1b[0m\r\x1b[32métape 2 — OK\x1b[0m\r\x1b[K"),
            "étape 2 — OK"
        );
        assert_eq!(normalize_exact_log_line("\r\r\x1b[0m"), "");

        // Sentinel scalar filter sanity.
        assert!(is_valid_exact_scalar(0.0));
        assert!(is_valid_exact_scalar(-1234.5));
        assert!(is_valid_exact_scalar(1e29));
        assert!(!is_valid_exact_scalar(EXACT_SENTINEL_LIMIT));
        assert!(!is_valid_exact_scalar(-1e50));
        assert!(!is_valid_exact_scalar(1e50));
        assert!(!is_valid_exact_scalar(f64::NAN));
        assert!(!is_valid_exact_scalar(f64::INFINITY));
        assert!(!is_valid_exact_scalar(f64::NEG_INFINITY));
    }

    #[test]
    fn bounded_log_queue_fifo_batching_and_drop_oldest() {
        let mut q = BoundedLogQueue::new();
        assert!(q.drain_batch().is_empty());

        // FIFO batching strictly respects LOG_BATCH_LIMIT.
        let total = LOG_BATCH_LIMIT + 35;
        for i in 0..total {
            q.push(format!("line-{i}"));
        }
        let b1 = q.drain_batch();
        assert_eq!(b1.len(), LOG_BATCH_LIMIT);
        assert_eq!(b1.first().map(String::as_str), Some("line-0"));
        assert_eq!(
            b1.last().map(String::as_str),
            Some(format!("line-{}", LOG_BATCH_LIMIT - 1).as_str())
        );

        let b2 = q.drain_batch();
        assert_eq!(b2.len(), 35);
        assert_eq!(
            b2.first().map(String::as_str),
            Some(format!("line-{LOG_BATCH_LIMIT}").as_str())
        );
        assert_eq!(
            b2.last().map(String::as_str),
            Some(format!("line-{}", total - 1).as_str())
        );
        assert!(q.drain_batch().is_empty());

        // Overflow drops oldest lines, tracks exact dropped count, and prepends summary
        // while keeping batch length strictly <= LOG_BATCH_LIMIT.
        let overflow = 47usize;
        for i in 0..(MAX_PENDING_LOG_LINES + overflow) {
            q.push(format!("msg-{i}"));
        }
        let first_batch = q.drain_batch();
        assert_eq!(first_batch.len(), LOG_BATCH_LIMIT);
        assert_eq!(first_batch[0], format!("[… {overflow} lignes omises]"));
        assert_eq!(first_batch[1], format!("msg-{overflow}"));
        assert_eq!(
            first_batch[LOG_BATCH_LIMIT - 1],
            format!("msg-{}", overflow + LOG_BATCH_LIMIT - 2)
        );

        // Subsequent batches have no duplicate omission header and drain every remaining line.
        let mut drained = first_batch.len() - 1; // exclude synthetic summary line
        let mut last_seen = first_batch.last().cloned().unwrap();
        loop {
            let batch = q.drain_batch();
            if batch.is_empty() {
                break;
            }
            assert!(batch.len() <= LOG_BATCH_LIMIT);
            assert!(
                !batch[0].starts_with("[… "),
                "omission notice must only appear once"
            );
            drained += batch.len();
            last_seen = batch.last().cloned().unwrap();
        }
        assert_eq!(drained, MAX_PENDING_LOG_LINES);
        assert_eq!(
            last_seen,
            format!("msg-{}", MAX_PENDING_LOG_LINES + overflow - 1)
        );
    }

    #[test]
    fn exact_telemetry_new_sets_backend() {
        let cbc = ExactTelemetry::new(ExactBackend::CoinCbc);
        assert_eq!(cbc.backend, ExactBackend::CoinCbc);
        assert_eq!(cbc.phase, ExactPhase::WaitingWarmStart);

        let highs = ExactTelemetry::new(ExactBackend::Highs);
        assert_eq!(highs.backend, ExactBackend::Highs);
        assert_eq!(highs.phase, ExactPhase::WaitingWarmStart);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn serde_round_trip_default_compat_and_legacy_aliases() {
        let tel = ExactTelemetry {
            backend: ExactBackend::Highs,
            phase: ExactPhase::Running,
            ilp_cols: Some(1_200),
            ilp_rows: Some(3_400),
            warm_start_sent: true,
            warm_start_objective: Some(42.5),
            live_injections_sent: 3,
            exact_incumbents_received: 5,
            exact_incumbents_accepted: 2,
            dual_bound: Some(38.0),
            exact_best_objective: Some(40.0),
            nodes: 128,
            elapsed_ms: 950,
            status_detail: Some("En cours".to_string()),
        };

        let tel_json = serde_json::to_string(&tel).expect("serialize ExactTelemetry");
        let tel_decoded: ExactTelemetry =
            serde_json::from_str(&tel_json).expect("deserialize ExactTelemetry");
        assert_eq!(tel_decoded, tel);

        // Backward compatibility: empty JSON object deserializes cleanly to Default.
        let from_empty: ExactTelemetry =
            serde_json::from_str("{}").expect("deserialize default ExactTelemetry");
        assert_eq!(from_empty, ExactTelemetry::default());
        assert_eq!(from_empty.backend, ExactBackend::Highs);
        assert_eq!(from_empty.phase, ExactPhase::WaitingWarmStart);

        // Partial JSON preserves defaults for omitted fields.
        let from_partial: ExactTelemetry = serde_json::from_str(r#"{"phase":"Done","nodes":12}"#)
            .expect("deserialize partial ExactTelemetry");
        assert_eq!(from_partial.backend, ExactBackend::Highs);
        assert_eq!(from_partial.phase, ExactPhase::Done);
        assert_eq!(from_partial.nodes, 12);
        assert_eq!(from_partial.ilp_cols, None);
        assert!(!from_partial.warm_start_sent);

        // Explicit `"backend": "CoinCbc"` deserializes cleanly.
        let explicit_cbc: ExactTelemetry =
            serde_json::from_str(r#"{"backend":"CoinCbc","phase":"Running","nodes":7}"#)
                .expect("deserialize explicit CoinCbc ExactTelemetry");
        assert_eq!(explicit_cbc.backend, ExactBackend::CoinCbc);
        assert_eq!(explicit_cbc.phase, ExactPhase::Running);
        assert_eq!(explicit_cbc.nodes, 7);

        // Legacy CBC JSON field names & event variants remain backward-compatible
        // (omitted `backend` defaults to `ExactBackend::Highs`).
        let legacy_status_json = r#"{
            "CbcStatus": {
                "phase": "Running",
                "cbc_incumbents_received": 7,
                "cbc_incumbents_accepted": 3,
                "cbc_best_objective": 12.5,
                "nodes": 44
            }
        }"#;
        let legacy_status: CooperativeEvent =
            serde_json::from_str(legacy_status_json).expect("deserialize legacy CbcStatus");
        match legacy_status {
            CooperativeEvent::ExactStatus(decoded) => {
                assert_eq!(decoded.backend, ExactBackend::Highs);
                assert_eq!(decoded.phase, ExactPhase::Running);
                assert_eq!(decoded.exact_incumbents_received, 7);
                assert_eq!(decoded.exact_incumbents_accepted, 3);
                assert_eq!(decoded.exact_best_objective, Some(12.5));
                assert_eq!(decoded.nodes, 44);
            }
            other => panic!("expected ExactStatus, got {other:?}"),
        }

        let legacy_logs_json = r#"{"CbcLogLines":["line A","line B"]}"#;
        let legacy_logs: CooperativeEvent =
            serde_json::from_str(legacy_logs_json).expect("deserialize legacy CbcLogLines");
        assert_eq!(
            legacy_logs,
            CooperativeEvent::ExactLogLines(vec!["line A".to_string(), "line B".to_string()])
        );

        // CooperativeEvent round-trip for ExactStatus and ExactLogLines.
        let ev_status = CooperativeEvent::ExactStatus(tel);
        let ev_status_json =
            serde_json::to_string(&ev_status).expect("serialize CooperativeEvent::ExactStatus");
        let ev_status_dec: CooperativeEvent = serde_json::from_str(&ev_status_json)
            .expect("deserialize CooperativeEvent::ExactStatus");
        assert_eq!(ev_status_dec, ev_status);

        let ev_logs = CooperativeEvent::ExactLogLines(vec![
            "Cbc0001I Search started".to_string(),
            "Optimal".to_string(),
        ]);
        let ev_logs_json =
            serde_json::to_string(&ev_logs).expect("serialize CooperativeEvent::ExactLogLines");
        let ev_logs_dec: CooperativeEvent = serde_json::from_str(&ev_logs_json)
            .expect("deserialize CooperativeEvent::ExactLogLines");
        assert_eq!(ev_logs_dec, ev_logs);
    }
}
