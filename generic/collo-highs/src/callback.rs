//! Safe FFI callback bridge, multi-thread mutex synchronization, panic-safety
//! across `extern "C"`, RAII teardown guard, and bounded log line buffering.

use std::any::Any;
use std::cell::Cell;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;

thread_local! {
    static IN_HIGHS_CALLBACK: Cell<bool> = const { Cell::new(false) };
}

/// Returns `true` if the calling thread is currently inside an active HiGHS
/// C callback frame.
#[inline]
pub(crate) fn is_in_highs_callback() -> bool {
    IN_HIGHS_CALLBACK.with(Cell::get)
}

/// RAII guard marking the calling thread as executing inside a HiGHS callback
/// frame and restoring the prior flag on drop (including across unwinds).
struct InCallbackGuard {
    prev: bool,
}

impl InCallbackGuard {
    #[inline]
    fn enter() -> Self {
        let prev = IN_HIGHS_CALLBACK.with(|flag| flag.replace(true));
        Self { prev }
    }
}

impl Drop for InCallbackGuard {
    #[inline]
    fn drop(&mut self) {
        IN_HIGHS_CALLBACK.with(|flag| flag.set(self.prev));
    }
}

use highs_sys::{
    HighsCallbackDataIn, HighsCallbackDataOut, HighsInt, kHighsCallbackCallbackMipUserSolution,
    kHighsCallbackLogging, kHighsCallbackMipImprovingSolution, kHighsCallbackMipInterrupt,
    kHighsStatusError,
};

use crate::error::HighsError;
use crate::types::{ControlResponse, HighsProgress, ProgressKind, sanitize_scalar};

/// Maximum number of bytes buffered for a single incomplete log line before
/// forcing a flush to prevent unbounded memory growth.
pub(crate) const MAX_LOG_BUFFER_BYTES: usize = 64 * 1024;

/// Line-oriented log accumulator that splits incoming chunks on `\n` and
/// `\r\n`, enforces a 64 KiB cap per incomplete line, and flushes any trailing
/// partial line when requested.
#[derive(Debug, Default)]
pub(crate) struct LogLineBuffer {
    buf: String,
}

impl LogLineBuffer {
    pub(crate) fn new() -> Self {
        Self { buf: String::new() }
    }

    pub(crate) fn push_chunk<F: FnMut(&str)>(&mut self, mut chunk: &str, on_line: &mut F) {
        while !chunk.is_empty() {
            if let Some(nl_pos) = chunk.find('\n') {
                let mut piece = &chunk[..nl_pos];
                if let Some(stripped) = piece.strip_suffix('\r') {
                    piece = stripped;
                } else if piece.is_empty() && self.buf.ends_with('\r') {
                    self.buf.pop();
                }
                self.push_capped(piece, on_line);
                on_line(&self.buf);
                self.buf.clear();
                chunk = &chunk[nl_pos + 1..];
            } else {
                self.push_capped(chunk, on_line);
                break;
            }
        }
    }

    fn push_capped<F: FnMut(&str)>(&mut self, mut text: &str, on_line: &mut F) {
        while !text.is_empty() {
            let remaining = MAX_LOG_BUFFER_BYTES.saturating_sub(self.buf.len());
            if remaining == 0 {
                on_line(&self.buf);
                self.buf.clear();
                continue;
            }
            if text.len() <= remaining {
                self.buf.push_str(text);
                break;
            }
            // Find the largest valid UTF-8 boundary <= `remaining`.
            let mut split_at = remaining;
            while split_at > 0 && !text.is_char_boundary(split_at) {
                split_at -= 1;
            }
            if split_at == 0 {
                // `buf` is nearly full and cannot fit the next multi-byte char.
                if !self.buf.is_empty() {
                    on_line(&self.buf);
                    self.buf.clear();
                    continue;
                }
                // `buf` is empty and a single char somehow exceeded cap (impossible for 64 KiB).
                split_at = text.chars().next().map_or(0, char::len_utf8);
            }
            self.buf.push_str(&text[..split_at]);
            on_line(&self.buf);
            self.buf.clear();
            text = &text[split_at..];
        }
    }

    pub(crate) fn flush<F: FnMut(&str)>(&mut self, on_line: &mut F) {
        if !self.buf.is_empty() {
            if self.buf.ends_with('\r') {
                self.buf.pop();
            }
            on_line(&self.buf);
            self.buf.clear();
        }
    }
}

pub(crate) struct CallbackInner<'a> {
    pub(crate) num_cols: usize,
    pub(crate) on_log: &'a mut (dyn FnMut(&str) + Send),
    pub(crate) on_progress: &'a mut (dyn FnMut(&HighsProgress) -> ControlResponse + Send),
    pub(crate) log_buf: LogLineBuffer,
    pub(crate) pending_injection: Option<Vec<f64>>,
    pub(crate) injected_incumbents: u64,
    pub(crate) stop_requested: bool,
    pub(crate) panic_payload: Option<Box<dyn Any + Send>>,
}

impl<'a> CallbackInner<'a> {
    pub(crate) fn flush_logs(&mut self) {
        let on_log = &mut self.on_log;
        self.log_buf.flush(&mut |line| on_log(line));
    }

    fn apply_response(&mut self, response: ControlResponse) {
        if response.stop {
            self.stop_requested = true;
        }
        if let Some(incumbent) = response.inject_incumbent {
            self.pending_injection = Some(incumbent);
        }
    }
}

/// Thread-safe callback state passed as `user_callback_data` to HiGHS.
///
/// Wrapped in a [`Mutex`] because HiGHS may invoke callbacks from internal
/// worker threads when `threads > 1`.
pub(crate) struct CallbackContext<'a> {
    inner: Mutex<CallbackInner<'a>>,
}

impl<'a> CallbackContext<'a> {
    pub(crate) fn new(
        num_cols: usize,
        on_log: &'a mut (dyn FnMut(&str) + Send),
        on_progress: &'a mut (dyn FnMut(&HighsProgress) -> ControlResponse + Send),
    ) -> Self {
        Self {
            inner: Mutex::new(CallbackInner {
                num_cols,
                on_log,
                on_progress,
                log_buf: LogLineBuffer::new(),
                pending_injection: None,
                injected_incumbents: 0,
                stop_requested: false,
                panic_payload: None,
            }),
        }
    }

    pub(crate) fn into_inner(self) -> CallbackInner<'a> {
        self.inner
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// RAII guard that registers and starts HiGHS callbacks on construction and
/// unconditionally stops and clears them on [`Drop`].
pub(crate) struct CallbackGuard {
    highs_ptr: *mut c_void,
    started: [HighsInt; 4],
    started_len: usize,
}

impl CallbackGuard {
    /// Registers the FFI callback trampoline and activates MIP callbacks.
    ///
    /// # Safety
    /// - `highs_ptr` must be a valid, exclusively-owned HiGHS instance pointer.
    /// - `ctx_ptr` must point to a valid, pinned/heap-allocated
    ///   [`CallbackContext`] that strictly outlives the returned
    ///   [`CallbackGuard`].
    pub(crate) unsafe fn install<'a>(
        highs_ptr: *mut c_void,
        ctx_ptr: *mut CallbackContext<'a>,
        enable_logging: bool,
    ) -> Result<Self, HighsError> {
        let status = unsafe {
            highs_sys::Highs_setCallback(
                highs_ptr,
                Some(highs_callback_trampoline),
                ctx_ptr.cast::<c_void>(),
            )
        };
        if status == kHighsStatusError {
            return Err(HighsError::ApiError {
                call: "Highs_setCallback",
                status,
            });
        }

        let mut guard = Self {
            highs_ptr,
            started: [0; 4],
            started_len: 0,
        };

        guard.start_one(kHighsCallbackMipImprovingSolution)?;
        guard.start_one(kHighsCallbackMipInterrupt)?;
        guard.start_one(kHighsCallbackCallbackMipUserSolution)?;
        if enable_logging {
            guard.start_one(kHighsCallbackLogging)?;
        }

        Ok(guard)
    }

    fn start_one(&mut self, cb_type: HighsInt) -> Result<(), HighsError> {
        let status = unsafe { highs_sys::Highs_startCallback(self.highs_ptr, cb_type) };
        if status == kHighsStatusError {
            return Err(HighsError::ApiError {
                call: "Highs_startCallback",
                status,
            });
        }
        self.started[self.started_len] = cb_type;
        self.started_len += 1;
        Ok(())
    }
}

impl Drop for CallbackGuard {
    fn drop(&mut self) {
        // Stop in reverse order so logging stops first before any teardown
        // routine inside HiGHS could emit a log message.
        for &cb_type in self.started[..self.started_len].iter().rev() {
            unsafe {
                let _ = highs_sys::Highs_stopCallback(self.highs_ptr, cb_type);
            }
        }
        unsafe {
            let _ = highs_sys::Highs_setCallback(self.highs_ptr, None, std::ptr::null_mut());
            let _ = highs_sys::Highs_setBoolOptionValue(self.highs_ptr, c"output_flag".as_ptr(), 0);
        }
    }
}

fn build_progress(
    kind: ProgressKind,
    data_out: &HighsCallbackDataOut,
    num_cols: usize,
) -> HighsProgress {
    let dual_bound = sanitize_scalar(data_out.mip_dual_bound);
    let primal_bound = sanitize_scalar(data_out.mip_primal_bound);
    let node_count = u64::try_from(data_out.mip_node_count).unwrap_or(0);
    let running_time_secs = if data_out.running_time.is_finite() && data_out.running_time >= 0.0 {
        data_out.running_time
    } else {
        0.0
    };

    let (incumbent_is_fresh, solution) = if kind == ProgressKind::ImprovingSolution {
        let sol_size = usize::try_from(data_out.mip_solution_size).unwrap_or(0);
        if !data_out.mip_solution.is_null() && sol_size == num_cols && num_cols > 0 {
            let slice = unsafe { std::slice::from_raw_parts(data_out.mip_solution, num_cols) };
            (true, Some(slice.to_vec()))
        } else if num_cols == 0 {
            (true, Some(Vec::new()))
        } else {
            (false, None)
        }
    } else {
        (false, None)
    };

    HighsProgress {
        kind,
        dual_bound,
        primal_bound,
        node_count,
        running_time_secs,
        incumbent_is_fresh,
        solution,
    }
}

/// FFI callback trampoline invoked by HiGHS C++.
///
/// Never allows a Rust panic to unwind across the C FFI boundary: any panic
/// raised by user closures is caught via [`catch_unwind`], stored in
/// [`CallbackInner::panic_payload`], and converted into a cooperative stop
/// (`user_interrupt = 1` on interrupt-capable callbacks).
unsafe extern "C" fn highs_callback_trampoline(
    callback_type: c_int,
    message: *const c_char,
    data_out: *const HighsCallbackDataOut,
    data_in: *mut HighsCallbackDataIn,
    user_callback_data: *mut c_void,
) {
    if user_callback_data.is_null() {
        return;
    }

    // Outer catch_unwind guarantees zero unwinding across extern "C" even if
    // anything unexpected happens before the inner user-closure guard.
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let _in_cb_guard = InCallbackGuard::enter();
        let ctx = unsafe { &*(user_callback_data.cast::<CallbackContext<'_>>()) };
        let mut inner = ctx
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        // If a previous callback panicked, stop immediately without calling user
        // closures again. Note: HiGHS only permits `user_interrupt = 1` on
        // interrupt callbacks (non-interrupt callbacks assert `!action`).
        if inner.panic_payload.is_some() {
            if callback_type == kHighsCallbackMipInterrupt && !data_in.is_null() {
                unsafe {
                    (*data_in).user_interrupt = 1;
                }
            }
            return;
        }

        match callback_type {
            x if x == kHighsCallbackLogging => {
                if !message.is_null() {
                    let msg = unsafe { CStr::from_ptr(message) }.to_string_lossy();
                    let res = catch_unwind(AssertUnwindSafe(|| {
                        let CallbackInner {
                            log_buf, on_log, ..
                        } = &mut *inner;
                        log_buf.push_chunk(&msg, &mut |line| on_log(line));
                    }));
                    if let Err(payload) = res {
                        inner.panic_payload = Some(payload);
                        inner.stop_requested = true;
                    }
                }
            }

            x if x == kHighsCallbackMipImprovingSolution => {
                if let Some(out) = unsafe { data_out.as_ref() } {
                    let progress =
                        build_progress(ProgressKind::ImprovingSolution, out, inner.num_cols);
                    let res = catch_unwind(AssertUnwindSafe(|| (inner.on_progress)(&progress)));
                    match res {
                        Ok(response) => inner.apply_response(response),
                        Err(payload) => {
                            inner.panic_payload = Some(payload);
                            inner.stop_requested = true;
                        }
                    }
                }
            }

            x if x == kHighsCallbackMipInterrupt => {
                if let Some(out) = unsafe { data_out.as_ref() } {
                    let progress = build_progress(ProgressKind::Interrupt, out, inner.num_cols);
                    let res = catch_unwind(AssertUnwindSafe(|| (inner.on_progress)(&progress)));
                    match res {
                        Ok(response) => inner.apply_response(response),
                        Err(payload) => {
                            inner.panic_payload = Some(payload);
                            inner.stop_requested = true;
                        }
                    }
                }
                if inner.stop_requested && !data_in.is_null() {
                    unsafe {
                        (*data_in).user_interrupt = 1;
                    }
                }
            }

            x if x == kHighsCallbackCallbackMipUserSolution => {
                if let Some(out) = unsafe { data_out.as_ref() } {
                    let progress =
                        build_progress(ProgressKind::UserSolutionQuery, out, inner.num_cols);
                    let res = catch_unwind(AssertUnwindSafe(|| (inner.on_progress)(&progress)));
                    match res {
                        Ok(response) => inner.apply_response(response),
                        Err(payload) => {
                            inner.panic_payload = Some(payload);
                            inner.stop_requested = true;
                        }
                    }
                }
                if inner.panic_payload.is_none()
                    && !inner.stop_requested
                    && !data_in.is_null()
                    && inner.num_cols > 0
                    && let Some(sol) = inner.pending_injection.take()
                    && sol.len() == inner.num_cols
                    && sol.iter().all(|v| v.is_finite())
                {
                    let status = unsafe {
                        highs_sys::Highs_setCallbackSolution(
                            data_in,
                            inner.num_cols as HighsInt,
                            sol.as_ptr(),
                        )
                    };
                    if status != kHighsStatusError && unsafe { (*data_in).user_has_solution != 0 } {
                        inner.injected_incumbents += 1;
                    }
                }
            }

            _ => {}
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_line_buffer_handles_lf_crlf_split_chunks_and_final_flush() {
        let mut buf = LogLineBuffer::new();
        let mut lines: Vec<String> = Vec::new();
        let mut emit = |s: &str| lines.push(s.to_owned());

        buf.push_chunk("alpha\nbeta\r\ngam", &mut emit);
        buf.push_chunk("ma\r", &mut emit);
        buf.push_chunk("\ndelta\n\neps", &mut emit);
        buf.flush(&mut emit);

        assert_eq!(lines, vec!["alpha", "beta", "gamma", "delta", "", "eps"]);
    }

    #[test]
    fn log_line_buffer_enforces_64kib_cap_with_utf8_boundaries() {
        let mut buf = LogLineBuffer::new();
        let mut lines: Vec<String> = Vec::new();
        let mut emit = |s: &str| lines.push(s.to_owned());

        // 2-byte UTF-8 character 'é' repeated enough times to exceed 64 KiB twice.
        let chunk = "é".repeat(40_000); // 80,000 bytes
        buf.push_chunk(&chunk, &mut emit);
        buf.flush(&mut emit);

        assert!(lines.len() >= 2);
        for line in &lines {
            assert!(line.len() <= MAX_LOG_BUFFER_BYTES);
            assert!(!line.is_empty());
        }
        let reconstructed: String = lines.concat();
        assert_eq!(reconstructed, chunk);
    }

    #[test]
    fn log_line_buffer_exact_cap_line_emits_once() {
        let mut buf = LogLineBuffer::new();
        let mut lines: Vec<String> = Vec::new();
        let mut emit = |s: &str| lines.push(s.to_owned());

        let exact = "x".repeat(MAX_LOG_BUFFER_BYTES);
        buf.push_chunk(&format!("{exact}\r\n"), &mut emit);
        buf.flush(&mut emit);

        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].len(), MAX_LOG_BUFFER_BYTES);
    }

    #[test]
    fn log_line_buffer_flush_on_empty_emits_nothing() {
        let mut buf = LogLineBuffer::new();
        let mut count = 0usize;
        buf.flush(&mut |_| count += 1);
        assert_eq!(count, 0);
    }
}
