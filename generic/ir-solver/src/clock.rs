//! Monotonic clock abstraction safe on both native targets and `wasm32`.

#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;

/// Monotonic elapsed-time tracker.
///
/// On native targets this wraps [`std::time::Instant`]. On `wasm32`, where
/// `Instant::now()` is unsupported without host bindings, it tracks a monotonic
/// logical tick counter advanced via [`Self::tick`].
#[derive(Debug, Clone, Copy)]
pub struct MonotonicClock {
    #[cfg(not(target_arch = "wasm32"))]
    start: Instant,
    #[cfg(target_arch = "wasm32")]
    ticks: u64,
}

impl MonotonicClock {
    /// Start a new monotonic clock at the current instant (or tick 0 on `wasm32`).
    #[inline]
    pub fn start() -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            Self {
                start: Instant::now(),
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            Self { ticks: 0 }
        }
    }

    /// Advance the logical tick counter on `wasm32` (no-op on native targets).
    #[inline]
    pub fn tick(&mut self) {
        #[cfg(target_arch = "wasm32")]
        {
            self.ticks = self.ticks.saturating_add(1);
        }
    }

    /// Elapsed milliseconds since [`Self::start`] (or logical ticks on `wasm32`).
    #[inline]
    pub fn elapsed_ms(&self) -> u64 {
        #[cfg(not(target_arch = "wasm32"))]
        {
            u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.ticks
        }
    }

    /// Returns `true` if `limit_ms` is `Some(limit)` and `elapsed_ms() >= limit`.
    #[inline]
    pub fn is_expired(&self, limit_ms: Option<u64>) -> bool {
        limit_ms.is_some_and(|limit| self.elapsed_ms() >= limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_starts_non_expired_without_limit() {
        let mut clock = MonotonicClock::start();
        clock.tick();
        assert!(!clock.is_expired(None));
        assert!(clock.is_expired(Some(0)));
        // Sanity check that elapsed_ms doesn't panic and stays small.
        assert!(clock.elapsed_ms() < 60_000);
    }
}
