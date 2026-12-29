//! Configuration and concurrency-slot policy for cooperative IR + CoinCBC solving.

use collomatique_ir_solver::{
    DEFAULT_ELITE_POOL_CAPACITY, HeuristicConfig, MAX_ELITE_POOL_CAPACITY,
};

use crate::error::CooperativeSolveError;

/// Upper cap for automatic total concurrency slots when `CooperativeConfig::total_threads` is `None`.
///
/// Centralized together with [`DEFAULT_AUTO_CPU_DIVISOR`] so the machine-sizing policy
/// can be tuned in one place.
pub const DEFAULT_AUTO_MAX_SLOTS: usize = 4;

/// Divisor applied to logical CPU count for automatic concurrency selection (~half of the machine).
pub const DEFAULT_AUTO_CPU_DIVISOR: usize = 2;

/// Default warm-start grace window (in milliseconds) during which CoinCBC waits for the
/// heuristic portfolio to publish a first incumbent before spawning in `HybridCooperative` mode.
pub const DEFAULT_CBC_WARM_START_WAIT_MS: u64 = 1_500;

/// High-level execution mode for the cooperative solver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum EngineMode {
    /// Cooperative hybrid mode: `ir-solver` heuristic threads + CoinCBC subprocess sharing
    /// incumbents, dual bounds, and exact termination proofs via `CooperativeHub`.
    #[default]
    HybridCooperative,
    /// Pure heuristic mode: `ir-solver` only (no ILP lowering, no subprocess).
    HeuristicOnly,
    /// Exact CoinCBC subprocess only (0 heuristic workers).
    CbcOnly,
}

/// Resolved allocation of worker slots across engines.
///
/// Designed as a dedicated struct so future backends (e.g. a CP/SAT worker count) can be
/// added cleanly without breaking callers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EngineSlotPlan {
    /// Number of parallel `ir-solver` heuristic threads to run (`0` in [`EngineMode::CbcOnly`]).
    pub heuristic_workers: usize,
    /// Whether to run the CoinCBC exact solver subprocess.
    pub run_cbc: bool,
}

#[cfg(feature = "serde")]
fn default_elite_pool_capacity() -> usize {
    DEFAULT_ELITE_POOL_CAPACITY
}

#[cfg(feature = "serde")]
fn default_cbc_warm_start_wait_ms() -> u64 {
    DEFAULT_CBC_WARM_START_WAIT_MS
}

#[cfg(feature = "serde")]
fn default_true() -> bool {
    true
}

/// Configuration for [`crate::solve_ir_cooperative_with_events`] and [`crate::solve_ir_cooperative`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CooperativeConfig {
    /// Active engine combination (default: [`EngineMode::HybridCooperative`]).
    #[cfg_attr(feature = "serde", serde(default))]
    pub engine_mode: EngineMode,
    /// Optional total concurrency budget across engines (`None` = auto targeting
    /// `(available_cpus / DEFAULT_AUTO_CPU_DIVISOR).clamp(1, DEFAULT_AUTO_MAX_SLOTS)`).
    #[cfg_attr(feature = "serde", serde(default))]
    pub total_threads: Option<usize>,
    /// Optional explicit override for the number of heuristic `ir-solver` worker threads.
    /// Ignored in [`EngineMode::CbcOnly`].
    #[cfg_attr(feature = "serde", serde(default))]
    pub heuristic_workers_override: Option<usize>,
    /// Capacity of the shared Hamming-diversified elite pool (`1..=MAX_ELITE_POOL_CAPACITY`,
    /// default: `8`).
    #[cfg_attr(feature = "serde", serde(default = "default_elite_pool_capacity"))]
    pub elite_pool_capacity: usize,
    /// Maximum wait (ms) for a first heuristic incumbent before spawning CoinCBC in
    /// [`EngineMode::HybridCooperative`] mode (default: `1_500`).
    #[cfg_attr(feature = "serde", serde(default = "default_cbc_warm_start_wait_ms"))]
    pub cbc_warm_start_wait_ms: u64,
    /// Whether to inject strictly better hub incumbents live into a running CoinCBC
    /// subprocess over the progress RPC round trip (default: `true`).
    #[cfg_attr(feature = "serde", serde(default = "default_true"))]
    pub cbc_live_injection: bool,
    /// Whether to silence CoinCBC's native stdout/stderr log output (default: `true`).
    #[cfg_attr(feature = "serde", serde(default = "default_true"))]
    pub cbc_disable_logging: bool,
    /// Optional override for disabling CoinCBC's built-in primal heuristics
    /// (`-heuristicsOnOff off`, keeping presolve, cuts, branch-and-cut, and live
    /// incumbent injection via `ColloMailboxHeuristic`).
    ///
    /// - `None` (default / auto): disabled in [`EngineMode::HybridCooperative`] once
    ///   an initial heuristic warm-start is available, enabled otherwise (`CbcOnly` or
    ///   no warm-start yet).
    /// - `Some(true)`: always disable CBC's built-in primal heuristics.
    /// - `Some(false)`: always keep CBC's built-in primal heuristics enabled.
    #[cfg_attr(feature = "serde", serde(default))]
    pub cbc_disable_heuristics: Option<bool>,
    /// Underlying `ir-solver` heuristic configuration (time limit, seed, stop-on-first-solution,
    /// LNS knobs, snapshot cadence, etc.).
    #[cfg_attr(feature = "serde", serde(default))]
    pub heuristic: HeuristicConfig,
}

impl Default for CooperativeConfig {
    fn default() -> Self {
        Self {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: None,
            heuristic_workers_override: None,
            elite_pool_capacity: DEFAULT_ELITE_POOL_CAPACITY,
            cbc_warm_start_wait_ms: DEFAULT_CBC_WARM_START_WAIT_MS,
            cbc_live_injection: true,
            cbc_disable_logging: true,
            cbc_disable_heuristics: None,
            heuristic: HeuristicConfig::default(),
        }
    }
}

/// Query the number of logical CPUs available to this process (fallback: `1`).
#[inline]
pub fn available_cpus() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

/// Compute the automatic total concurrency slot budget for a machine with `available_cpus`
/// logical cores (~half of the machine, clamped to `1..=DEFAULT_AUTO_MAX_SLOTS`).
#[inline]
pub fn resolve_auto_total_slots(available_cpus: usize) -> usize {
    (available_cpus / DEFAULT_AUTO_CPU_DIVISOR).clamp(1, DEFAULT_AUTO_MAX_SLOTS)
}

/// Resolve the exact engine slot allocation from the requested mode, optional budgets, and
/// logical CPU count.
///
/// - [`EngineMode::HeuristicOnly`]: `run_cbc = false`, `heuristic_workers = override_or_total.max(1)`.
/// - [`EngineMode::CbcOnly`]: `run_cbc = true`, `heuristic_workers = 0`.
/// - [`EngineMode::HybridCooperative`]: `run_cbc = true`,
///   `heuristic_workers = override.unwrap_or((effective_total - 1).max(1))`.
pub fn resolve_engine_slots(
    mode: EngineMode,
    total_threads: Option<usize>,
    heuristic_workers_override: Option<usize>,
    available_cpus: usize,
) -> EngineSlotPlan {
    let effective_total = total_threads
        .map(|n| n.max(1))
        .unwrap_or_else(|| resolve_auto_total_slots(available_cpus));

    match mode {
        EngineMode::HeuristicOnly => EngineSlotPlan {
            heuristic_workers: heuristic_workers_override
                .map(|n| n.max(1))
                .unwrap_or(effective_total)
                .max(1),
            run_cbc: false,
        },
        EngineMode::CbcOnly => EngineSlotPlan {
            heuristic_workers: 0,
            run_cbc: true,
        },
        EngineMode::HybridCooperative => {
            let heuristic_workers = heuristic_workers_override
                .map(|n| n.max(1))
                .unwrap_or_else(|| effective_total.saturating_sub(1).max(1));
            EngineSlotPlan {
                heuristic_workers,
                run_cbc: true,
            }
        }
    }
}

impl CooperativeConfig {
    /// Resolve the engine slot plan on the current host.
    #[inline]
    pub fn resolve_slots(&self) -> EngineSlotPlan {
        resolve_engine_slots(
            self.engine_mode,
            self.total_threads,
            self.heuristic_workers_override,
            available_cpus(),
        )
    }

    /// Validate all cooperative and heuristic configuration invariants before starting a solve.
    pub fn validate(&self) -> Result<(), CooperativeSolveError> {
        if self.total_threads == Some(0) {
            return Err(CooperativeSolveError::InvalidConfig(
                "total_threads must be >= 1",
            ));
        }
        if self.heuristic_workers_override == Some(0) {
            return Err(CooperativeSolveError::InvalidConfig(
                "heuristic_workers_override must be >= 1",
            ));
        }
        if self.elite_pool_capacity == 0 || self.elite_pool_capacity > MAX_ELITE_POOL_CAPACITY {
            return Err(CooperativeSolveError::InvalidConfig(
                "elite_pool_capacity must be in 1..=MAX_ELITE_POOL_CAPACITY",
            ));
        }
        self.heuristic.validate()?;
        Ok(())
    }

    /// Build the effective [`HeuristicConfig`] synchronized with `slots` and `elite_pool_capacity`.
    ///
    /// When `slots.heuristic_workers == 0` (i.e. [`EngineMode::CbcOnly`]), `threads` is left as
    /// `None` so [`HeuristicConfig::validate`] always succeeds.
    pub fn effective_heuristic_config(&self, slots: EngineSlotPlan) -> HeuristicConfig {
        let mut cfg = self.heuristic.clone();
        cfg.elite_pool_capacity = self.elite_pool_capacity;
        cfg.threads = if slots.heuristic_workers > 0 {
            Some(slots.heuristic_workers)
        } else {
            None
        };
        cfg
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collomatique_ir_solver::SolveError;

    #[test]
    fn default_config_is_valid() {
        let cfg = CooperativeConfig::default();
        assert_eq!(cfg.engine_mode, EngineMode::HybridCooperative);
        assert_eq!(cfg.total_threads, None);
        assert_eq!(cfg.heuristic_workers_override, None);
        assert_eq!(cfg.elite_pool_capacity, DEFAULT_ELITE_POOL_CAPACITY);
        assert_eq!(cfg.cbc_warm_start_wait_ms, DEFAULT_CBC_WARM_START_WAIT_MS);
        assert!(cfg.cbc_live_injection);
        assert!(cfg.cbc_disable_logging);
        assert!(cfg.validate().is_ok());
        assert!(available_cpus() >= 1);
    }

    #[test]
    fn resolve_auto_total_slots_covers_all_machine_sizes() {
        let expected = [
            (0, 1),
            (1, 1),
            (2, 1),
            (3, 1),
            (4, 2),
            (6, 3),
            (8, 4),
            (16, 4),
            (64, 4),
        ];
        for (cpus, want) in expected {
            assert_eq!(
                resolve_auto_total_slots(cpus),
                want,
                "auto total slots mismatch for {cpus} CPUs"
            );
        }
    }

    #[test]
    fn resolve_engine_slots_matrix_across_cpus_modes_and_overrides() {
        // (cpus, expected_hybrid_workers, expected_heuristic_only_workers)
        let auto_cases = [
            (1, 1, 1),
            (2, 1, 1),
            (3, 1, 1),
            (4, 1, 2),
            (6, 2, 3),
            (8, 3, 4),
            (16, 3, 4),
        ];

        for (cpus, want_hybrid, want_heur) in auto_cases {
            // Auto (no total_threads, no override)
            assert_eq!(
                resolve_engine_slots(EngineMode::HybridCooperative, None, None, cpus),
                EngineSlotPlan {
                    heuristic_workers: want_hybrid,
                    run_cbc: true,
                },
                "HybridCooperative auto for {cpus} CPUs"
            );
            assert_eq!(
                resolve_engine_slots(EngineMode::HeuristicOnly, None, None, cpus),
                EngineSlotPlan {
                    heuristic_workers: want_heur,
                    run_cbc: false,
                },
                "HeuristicOnly auto for {cpus} CPUs"
            );
            assert_eq!(
                resolve_engine_slots(EngineMode::CbcOnly, None, None, cpus),
                EngineSlotPlan {
                    heuristic_workers: 0,
                    run_cbc: true,
                },
                "CbcOnly auto for {cpus} CPUs"
            );

            // Explicit total_threads = Some(6)
            assert_eq!(
                resolve_engine_slots(EngineMode::HybridCooperative, Some(6), None, cpus),
                EngineSlotPlan {
                    heuristic_workers: 5,
                    run_cbc: true,
                },
                "HybridCooperative total=6 for {cpus} CPUs"
            );
            assert_eq!(
                resolve_engine_slots(EngineMode::HeuristicOnly, Some(6), None, cpus),
                EngineSlotPlan {
                    heuristic_workers: 6,
                    run_cbc: false,
                },
                "HeuristicOnly total=6 for {cpus} CPUs"
            );
            assert_eq!(
                resolve_engine_slots(EngineMode::CbcOnly, Some(6), None, cpus),
                EngineSlotPlan {
                    heuristic_workers: 0,
                    run_cbc: true,
                },
                "CbcOnly total=6 for {cpus} CPUs"
            );

            // Explicit total_threads = Some(1)
            assert_eq!(
                resolve_engine_slots(EngineMode::HybridCooperative, Some(1), None, cpus),
                EngineSlotPlan {
                    heuristic_workers: 1,
                    run_cbc: true,
                },
                "HybridCooperative total=1 keeps >=1 heuristic worker"
            );
            assert_eq!(
                resolve_engine_slots(EngineMode::HeuristicOnly, Some(1), None, cpus),
                EngineSlotPlan {
                    heuristic_workers: 1,
                    run_cbc: false,
                },
                "HeuristicOnly total=1 runs single worker"
            );

            // Explicit heuristic_workers_override = Some(5)
            assert_eq!(
                resolve_engine_slots(EngineMode::HybridCooperative, Some(2), Some(5), cpus),
                EngineSlotPlan {
                    heuristic_workers: 5,
                    run_cbc: true,
                },
                "HybridCooperative override wins over total_threads"
            );
            assert_eq!(
                resolve_engine_slots(EngineMode::HeuristicOnly, Some(2), Some(5), cpus),
                EngineSlotPlan {
                    heuristic_workers: 5,
                    run_cbc: false,
                },
                "HeuristicOnly override wins over total_threads"
            );
            assert_eq!(
                resolve_engine_slots(EngineMode::CbcOnly, Some(2), Some(5), cpus),
                EngineSlotPlan {
                    heuristic_workers: 0,
                    run_cbc: true,
                },
                "CbcOnly ignores heuristic_workers_override"
            );
        }

        // Defensive clamping if 0 is passed directly to the pure function
        assert_eq!(
            resolve_engine_slots(EngineMode::HeuristicOnly, Some(0), None, 8),
            EngineSlotPlan {
                heuristic_workers: 1,
                run_cbc: false,
            }
        );
        assert_eq!(
            resolve_engine_slots(EngineMode::HybridCooperative, Some(0), Some(0), 8),
            EngineSlotPlan {
                heuristic_workers: 1,
                run_cbc: true,
            }
        );
    }

    #[test]
    fn validate_rejects_invalid_configs() {
        let cfg = CooperativeConfig {
            total_threads: Some(0),
            ..Default::default()
        };
        assert!(matches!(
            cfg.validate(),
            Err(CooperativeSolveError::InvalidConfig(_))
        ));

        let cfg = CooperativeConfig {
            heuristic_workers_override: Some(0),
            ..Default::default()
        };
        assert!(matches!(
            cfg.validate(),
            Err(CooperativeSolveError::InvalidConfig(_))
        ));

        let cfg = CooperativeConfig {
            elite_pool_capacity: 0,
            ..Default::default()
        };
        assert!(matches!(
            cfg.validate(),
            Err(CooperativeSolveError::InvalidConfig(_))
        ));

        let cfg = CooperativeConfig {
            elite_pool_capacity: MAX_ELITE_POOL_CAPACITY + 1,
            ..Default::default()
        };
        assert!(matches!(
            cfg.validate(),
            Err(CooperativeSolveError::InvalidConfig(_))
        ));

        let mut cfg = CooperativeConfig::default();
        cfg.heuristic.epoch_backtrack_budget = 0;
        assert!(matches!(
            cfg.validate(),
            Err(CooperativeSolveError::Solve(SolveError::InvalidConfig(_)))
        ));
    }

    #[test]
    fn effective_heuristic_config_propagates_slots_and_elite_capacity() {
        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            elite_pool_capacity: 12,
            ..Default::default()
        };
        cfg.heuristic.threads = Some(9);
        cfg.heuristic.elite_pool_capacity = 4;

        let hybrid_slots = EngineSlotPlan {
            heuristic_workers: 3,
            run_cbc: true,
        };
        let eff_hybrid = cfg.effective_heuristic_config(hybrid_slots);
        assert_eq!(eff_hybrid.threads, Some(3));
        assert_eq!(eff_hybrid.elite_pool_capacity, 12);
        assert!(eff_hybrid.validate().is_ok());

        let cbc_slots = EngineSlotPlan {
            heuristic_workers: 0,
            run_cbc: true,
        };
        let eff_cbc = cfg.effective_heuristic_config(cbc_slots);
        assert_eq!(eff_cbc.threads, None);
        assert_eq!(eff_cbc.elite_pool_capacity, 12);
        assert!(eff_cbc.validate().is_ok());

        let single_heur_slots = EngineSlotPlan {
            heuristic_workers: 1,
            run_cbc: false,
        };
        let eff_single = cfg.effective_heuristic_config(single_heur_slots);
        assert_eq!(eff_single.threads, Some(1));
        assert_eq!(eff_single.elite_pool_capacity, 12);
        assert!(eff_single.validate().is_ok());
    }

    #[cfg(feature = "serde")]
    #[test]
    fn serde_round_trip_and_defaults() {
        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::CbcOnly,
            total_threads: Some(4),
            heuristic_workers_override: Some(2),
            elite_pool_capacity: 16,
            cbc_warm_start_wait_ms: 750,
            cbc_live_injection: false,
            cbc_disable_logging: false,
            cbc_disable_heuristics: Some(true),
            heuristic: HeuristicConfig::default(),
        };
        cfg.heuristic.time_limit_ms = Some(5_000);
        cfg.heuristic.stop_on_first_solution = true;

        let json = serde_json::to_string(&cfg).expect("serialize CooperativeConfig");
        let decoded: CooperativeConfig =
            serde_json::from_str(&json).expect("deserialize CooperativeConfig");
        assert_eq!(decoded, cfg);

        // Empty JSON object falls back cleanly to Default.
        let from_empty: CooperativeConfig =
            serde_json::from_str("{}").expect("deserialize default CooperativeConfig");
        assert_eq!(from_empty, CooperativeConfig::default());

        // EngineSlotPlan round-trip.
        let plan = EngineSlotPlan {
            heuristic_workers: 3,
            run_cbc: true,
        };
        let plan_json = serde_json::to_string(&plan).expect("serialize EngineSlotPlan");
        let plan_decoded: EngineSlotPlan =
            serde_json::from_str(&plan_json).expect("deserialize EngineSlotPlan");
        assert_eq!(plan_decoded, plan);
    }
}
