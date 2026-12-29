//! Configuration and concurrency-slot policy for cooperative IR + exact ILP solving.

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

/// Default warm-start grace window (in milliseconds) during which the exact solver waits for the
/// heuristic portfolio to publish a first incumbent before starting in `HybridCooperative` mode.
pub const DEFAULT_EXACT_WARM_START_WAIT_MS: u64 = 1_500;

/// Exact ILP solver backend used alongside (or instead of) the IR heuristic portfolio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ExactBackend {
    /// CoinCBC isolated in a [`collomatique_subprocesses::SolverSubprocess`] (default).
    #[default]
    CoinCbc,
    /// HiGHS executed in-process on a dedicated coordinator thread.
    Highs,
}

impl ExactBackend {
    /// Human-readable display name for this exact solver backend.
    #[inline]
    pub const fn display_name(&self) -> &'static str {
        match self {
            ExactBackend::CoinCbc => "CoinCBC",
            ExactBackend::Highs => "HiGHS",
        }
    }
}

/// High-level execution mode for the cooperative solver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum EngineMode {
    /// Cooperative hybrid mode: `ir-solver` heuristic threads + exact ILP solver sharing
    /// incumbents, dual bounds, and exact termination proofs via `CooperativeHub`.
    #[default]
    HybridCooperative,
    /// Pure heuristic mode: `ir-solver` only (no ILP lowering, no exact solver).
    HeuristicOnly,
    /// Exact ILP solver only (0 heuristic workers).
    #[cfg_attr(feature = "serde", serde(alias = "CbcOnly"))]
    ExactOnly,
}

/// Resolved allocation of worker slots across engines.
///
/// Designed as a dedicated struct so future backends (e.g. a CP/SAT worker count) can be
/// added cleanly without breaking callers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EngineSlotPlan {
    /// Number of parallel `ir-solver` heuristic threads to run (`0` in [`EngineMode::ExactOnly`]).
    pub heuristic_workers: usize,
    /// Whether to run the exact ILP solver backend.
    pub run_exact: bool,
    /// Number of threads allocated to the exact ILP solver (`0` when `run_exact == false`).
    pub exact_threads: usize,
}

#[cfg(feature = "serde")]
fn default_elite_pool_capacity() -> usize {
    DEFAULT_ELITE_POOL_CAPACITY
}

#[cfg(feature = "serde")]
fn default_exact_warm_start_wait_ms() -> u64 {
    DEFAULT_EXACT_WARM_START_WAIT_MS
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
    /// Exact ILP solver backend (default: [`ExactBackend::CoinCbc`]).
    #[cfg_attr(feature = "serde", serde(default))]
    pub exact_backend: ExactBackend,
    /// Optional total concurrency budget across engines (`None` = auto targeting
    /// `(available_cpus / DEFAULT_AUTO_CPU_DIVISOR).clamp(1, DEFAULT_AUTO_MAX_SLOTS)`).
    #[cfg_attr(feature = "serde", serde(default))]
    pub total_threads: Option<usize>,
    /// Optional explicit override for the number of heuristic `ir-solver` worker threads.
    /// Ignored in [`EngineMode::ExactOnly`].
    #[cfg_attr(feature = "serde", serde(default))]
    pub heuristic_workers_override: Option<usize>,
    /// Capacity of the shared Hamming-diversified elite pool (`1..=MAX_ELITE_POOL_CAPACITY`,
    /// default: `8`).
    #[cfg_attr(feature = "serde", serde(default = "default_elite_pool_capacity"))]
    pub elite_pool_capacity: usize,
    /// Maximum wait (ms) for a first heuristic incumbent before starting the exact solver in
    /// [`EngineMode::HybridCooperative`] mode (default: `1_500`).
    #[cfg_attr(
        feature = "serde",
        serde(
            default = "default_exact_warm_start_wait_ms",
            alias = "cbc_warm_start_wait_ms"
        )
    )]
    pub exact_warm_start_wait_ms: u64,
    /// Whether to inject strictly better hub incumbents live into the running exact solver
    /// (default: `true`).
    #[cfg_attr(
        feature = "serde",
        serde(default = "default_true", alias = "cbc_live_injection")
    )]
    pub exact_live_injection: bool,
    /// Whether to silence the exact solver's native log output (default: `true`).
    #[cfg_attr(
        feature = "serde",
        serde(default = "default_true", alias = "cbc_disable_logging")
    )]
    pub exact_disable_logging: bool,
    /// Optional override for disabling the exact solver's built-in primal heuristics
    /// (e.g. `-heuristicsOnOff off` for CoinCBC or `mip_heuristic_effort = 0.0` for HiGHS,
    /// keeping presolve, cuts, branch-and-cut, and live incumbent injection active).
    ///
    /// - `None` (default / auto): disabled in [`EngineMode::HybridCooperative`] once
    ///   an initial heuristic warm-start is available, enabled otherwise (`ExactOnly` or
    ///   no warm-start yet).
    /// - `Some(true)`: always disable the exact solver's built-in primal heuristics.
    /// - `Some(false)`: always keep the exact solver's built-in primal heuristics enabled.
    #[cfg_attr(feature = "serde", serde(default, alias = "cbc_disable_heuristics"))]
    pub exact_disable_heuristics: Option<bool>,
    /// Underlying `ir-solver` heuristic configuration (time limit, seed, stop-on-first-solution,
    /// LNS knobs, snapshot cadence, etc.).
    #[cfg_attr(feature = "serde", serde(default))]
    pub heuristic: HeuristicConfig,
}

impl Default for CooperativeConfig {
    fn default() -> Self {
        Self {
            engine_mode: EngineMode::HybridCooperative,
            exact_backend: ExactBackend::CoinCbc,
            total_threads: None,
            heuristic_workers_override: None,
            elite_pool_capacity: DEFAULT_ELITE_POOL_CAPACITY,
            exact_warm_start_wait_ms: DEFAULT_EXACT_WARM_START_WAIT_MS,
            exact_live_injection: true,
            exact_disable_logging: true,
            exact_disable_heuristics: None,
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

/// Resolve the exact engine slot allocation from the requested mode, exact backend,
/// optional budgets, and logical CPU count.
///
/// - [`EngineMode::HeuristicOnly`]: `run_exact = false`, `exact_threads = 0`,
///   `heuristic_workers = override_or_total.max(1)`.
/// - [`EngineMode::HybridCooperative`]: `run_exact = true`, `exact_threads = 1`,
///   `heuristic_workers = override.unwrap_or((effective_total - 1).max(1))`.
/// - [`EngineMode::ExactOnly`]: `run_exact = true`, `heuristic_workers = 0`,
///   `exact_threads = 1` for [`ExactBackend::CoinCbc`] and `effective_total` for
///   [`ExactBackend::Highs`].
pub fn resolve_engine_slots(
    mode: EngineMode,
    backend: ExactBackend,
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
            run_exact: false,
            exact_threads: 0,
        },
        EngineMode::ExactOnly => EngineSlotPlan {
            heuristic_workers: 0,
            run_exact: true,
            exact_threads: match backend {
                ExactBackend::CoinCbc => 1,
                ExactBackend::Highs => effective_total,
            },
        },
        EngineMode::HybridCooperative => {
            let heuristic_workers = heuristic_workers_override
                .map(|n| n.max(1))
                .unwrap_or_else(|| effective_total.saturating_sub(1).max(1));
            EngineSlotPlan {
                heuristic_workers,
                run_exact: true,
                exact_threads: 1,
            }
        }
    }
}

/// Decide whether the exact solver's built-in primal heuristics should be disabled for this run.
///
/// When `config.exact_disable_heuristics` is `None` (default / auto), disables built-in
/// primal heuristics in [`EngineMode::HybridCooperative`] once an initial heuristic
/// warm-start is available, so the exact backend dedicates its CPU to presolve, cutting
/// planes, dual-bound progression, and Branch & Cut (while still accepting live heuristic
/// incumbents).
#[inline]
pub fn resolve_exact_disable_heuristics(config: &CooperativeConfig, has_warm_start: bool) -> bool {
    config
        .exact_disable_heuristics
        .unwrap_or(config.engine_mode == EngineMode::HybridCooperative && has_warm_start)
}

impl CooperativeConfig {
    /// Resolve the engine slot plan on the current host.
    #[inline]
    pub fn resolve_slots(&self) -> EngineSlotPlan {
        resolve_engine_slots(
            self.engine_mode,
            self.exact_backend,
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
    /// When `slots.heuristic_workers == 0` (i.e. [`EngineMode::ExactOnly`]), `threads` is left as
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
    fn exact_backend_default_and_display_name() {
        assert_eq!(ExactBackend::default(), ExactBackend::CoinCbc);
        assert_eq!(ExactBackend::CoinCbc.display_name(), "CoinCBC");
        assert_eq!(ExactBackend::Highs.display_name(), "HiGHS");
    }

    #[test]
    fn default_config_is_valid() {
        let cfg = CooperativeConfig::default();
        assert_eq!(cfg.engine_mode, EngineMode::HybridCooperative);
        assert_eq!(cfg.exact_backend, ExactBackend::CoinCbc);
        assert_eq!(cfg.total_threads, None);
        assert_eq!(cfg.heuristic_workers_override, None);
        assert_eq!(cfg.elite_pool_capacity, DEFAULT_ELITE_POOL_CAPACITY);
        assert_eq!(
            cfg.exact_warm_start_wait_ms,
            DEFAULT_EXACT_WARM_START_WAIT_MS
        );
        assert!(cfg.exact_live_injection);
        assert!(cfg.exact_disable_logging);
        assert_eq!(cfg.exact_disable_heuristics, None);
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
    fn resolve_engine_slots_matrix_across_cpus_modes_backends_and_overrides() {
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

        for backend in [ExactBackend::CoinCbc, ExactBackend::Highs] {
            for (cpus, want_hybrid, want_heur) in auto_cases {
                let want_exact_only_auto = match backend {
                    ExactBackend::CoinCbc => 1,
                    ExactBackend::Highs => want_heur,
                };

                // Auto (no total_threads, no override)
                assert_eq!(
                    resolve_engine_slots(EngineMode::HybridCooperative, backend, None, None, cpus),
                    EngineSlotPlan {
                        heuristic_workers: want_hybrid,
                        run_exact: true,
                        exact_threads: 1,
                    },
                    "HybridCooperative auto for {backend:?}, {cpus} CPUs"
                );
                assert_eq!(
                    resolve_engine_slots(EngineMode::HeuristicOnly, backend, None, None, cpus),
                    EngineSlotPlan {
                        heuristic_workers: want_heur,
                        run_exact: false,
                        exact_threads: 0,
                    },
                    "HeuristicOnly auto for {backend:?}, {cpus} CPUs"
                );
                assert_eq!(
                    resolve_engine_slots(EngineMode::ExactOnly, backend, None, None, cpus),
                    EngineSlotPlan {
                        heuristic_workers: 0,
                        run_exact: true,
                        exact_threads: want_exact_only_auto,
                    },
                    "ExactOnly auto for {backend:?}, {cpus} CPUs"
                );

                // Explicit total_threads = Some(6)
                assert_eq!(
                    resolve_engine_slots(
                        EngineMode::HybridCooperative,
                        backend,
                        Some(6),
                        None,
                        cpus
                    ),
                    EngineSlotPlan {
                        heuristic_workers: 5,
                        run_exact: true,
                        exact_threads: 1,
                    },
                    "HybridCooperative total=6 for {backend:?}, {cpus} CPUs"
                );
                assert_eq!(
                    resolve_engine_slots(EngineMode::HeuristicOnly, backend, Some(6), None, cpus),
                    EngineSlotPlan {
                        heuristic_workers: 6,
                        run_exact: false,
                        exact_threads: 0,
                    },
                    "HeuristicOnly total=6 for {backend:?}, {cpus} CPUs"
                );
                assert_eq!(
                    resolve_engine_slots(EngineMode::ExactOnly, backend, Some(6), None, cpus),
                    EngineSlotPlan {
                        heuristic_workers: 0,
                        run_exact: true,
                        exact_threads: match backend {
                            ExactBackend::CoinCbc => 1,
                            ExactBackend::Highs => 6,
                        },
                    },
                    "ExactOnly total=6 for {backend:?}, {cpus} CPUs"
                );

                // Explicit total_threads = Some(1)
                assert_eq!(
                    resolve_engine_slots(
                        EngineMode::HybridCooperative,
                        backend,
                        Some(1),
                        None,
                        cpus
                    ),
                    EngineSlotPlan {
                        heuristic_workers: 1,
                        run_exact: true,
                        exact_threads: 1,
                    },
                    "HybridCooperative total=1 keeps >=1 heuristic worker"
                );
                assert_eq!(
                    resolve_engine_slots(EngineMode::HeuristicOnly, backend, Some(1), None, cpus),
                    EngineSlotPlan {
                        heuristic_workers: 1,
                        run_exact: false,
                        exact_threads: 0,
                    },
                    "HeuristicOnly total=1 runs single worker"
                );
                assert_eq!(
                    resolve_engine_slots(EngineMode::ExactOnly, backend, Some(1), None, cpus),
                    EngineSlotPlan {
                        heuristic_workers: 0,
                        run_exact: true,
                        exact_threads: 1,
                    },
                    "ExactOnly total=1 runs 1 exact thread"
                );

                // Explicit heuristic_workers_override = Some(5)
                assert_eq!(
                    resolve_engine_slots(
                        EngineMode::HybridCooperative,
                        backend,
                        Some(2),
                        Some(5),
                        cpus
                    ),
                    EngineSlotPlan {
                        heuristic_workers: 5,
                        run_exact: true,
                        exact_threads: 1,
                    },
                    "HybridCooperative override wins over total_threads"
                );
                assert_eq!(
                    resolve_engine_slots(
                        EngineMode::HeuristicOnly,
                        backend,
                        Some(2),
                        Some(5),
                        cpus
                    ),
                    EngineSlotPlan {
                        heuristic_workers: 5,
                        run_exact: false,
                        exact_threads: 0,
                    },
                    "HeuristicOnly override wins over total_threads"
                );
                assert_eq!(
                    resolve_engine_slots(EngineMode::ExactOnly, backend, Some(2), Some(5), cpus),
                    EngineSlotPlan {
                        heuristic_workers: 0,
                        run_exact: true,
                        exact_threads: match backend {
                            ExactBackend::CoinCbc => 1,
                            ExactBackend::Highs => 2,
                        },
                    },
                    "ExactOnly ignores heuristic_workers_override"
                );
            }

            // Defensive clamping if 0 is passed directly to the pure function
            assert_eq!(
                resolve_engine_slots(EngineMode::HeuristicOnly, backend, Some(0), None, 8),
                EngineSlotPlan {
                    heuristic_workers: 1,
                    run_exact: false,
                    exact_threads: 0,
                }
            );
            assert_eq!(
                resolve_engine_slots(EngineMode::HybridCooperative, backend, Some(0), Some(0), 8),
                EngineSlotPlan {
                    heuristic_workers: 1,
                    run_exact: true,
                    exact_threads: 1,
                }
            );
            assert_eq!(
                resolve_engine_slots(EngineMode::ExactOnly, backend, Some(0), None, 8),
                EngineSlotPlan {
                    heuristic_workers: 0,
                    run_exact: true,
                    exact_threads: 1,
                }
            );
        }
    }

    #[test]
    fn resolve_exact_disable_heuristics_policy() {
        // Auto mode (None): disabled only in HybridCooperative with a warm-start.
        let hybrid_auto = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            exact_disable_heuristics: None,
            ..Default::default()
        };
        assert!(resolve_exact_disable_heuristics(&hybrid_auto, true));
        assert!(!resolve_exact_disable_heuristics(&hybrid_auto, false));

        let exact_only_auto = CooperativeConfig {
            engine_mode: EngineMode::ExactOnly,
            exact_disable_heuristics: None,
            ..Default::default()
        };
        assert!(!resolve_exact_disable_heuristics(&exact_only_auto, true));
        assert!(!resolve_exact_disable_heuristics(&exact_only_auto, false));

        let heur_only_auto = CooperativeConfig {
            engine_mode: EngineMode::HeuristicOnly,
            exact_disable_heuristics: None,
            ..Default::default()
        };
        assert!(!resolve_exact_disable_heuristics(&heur_only_auto, true));

        // Explicit overrides always win regardless of mode or warm-start.
        let hybrid_force_enabled = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            exact_disable_heuristics: Some(false),
            ..Default::default()
        };
        assert!(!resolve_exact_disable_heuristics(
            &hybrid_force_enabled,
            true
        ));

        let exact_only_force_disabled = CooperativeConfig {
            engine_mode: EngineMode::ExactOnly,
            exact_disable_heuristics: Some(true),
            ..Default::default()
        };
        assert!(resolve_exact_disable_heuristics(
            &exact_only_force_disabled,
            false
        ));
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
            run_exact: true,
            exact_threads: 1,
        };
        let eff_hybrid = cfg.effective_heuristic_config(hybrid_slots);
        assert_eq!(eff_hybrid.threads, Some(3));
        assert_eq!(eff_hybrid.elite_pool_capacity, 12);
        assert!(eff_hybrid.validate().is_ok());

        let exact_slots = EngineSlotPlan {
            heuristic_workers: 0,
            run_exact: true,
            exact_threads: 4,
        };
        let eff_exact = cfg.effective_heuristic_config(exact_slots);
        assert_eq!(eff_exact.threads, None);
        assert_eq!(eff_exact.elite_pool_capacity, 12);
        assert!(eff_exact.validate().is_ok());

        let single_heur_slots = EngineSlotPlan {
            heuristic_workers: 1,
            run_exact: false,
            exact_threads: 0,
        };
        let eff_single = cfg.effective_heuristic_config(single_heur_slots);
        assert_eq!(eff_single.threads, Some(1));
        assert_eq!(eff_single.elite_pool_capacity, 12);
        assert!(eff_single.validate().is_ok());
    }

    #[cfg(feature = "serde")]
    #[test]
    fn serde_round_trip_defaults_and_legacy_aliases() {
        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::ExactOnly,
            exact_backend: ExactBackend::Highs,
            total_threads: Some(4),
            heuristic_workers_override: Some(2),
            elite_pool_capacity: 16,
            exact_warm_start_wait_ms: 750,
            exact_live_injection: false,
            exact_disable_logging: false,
            exact_disable_heuristics: Some(true),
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

        // Legacy `CbcOnly` mode and `cbc_*` field names remain backward-compatible.
        let legacy_json = r#"{
            "engine_mode": "CbcOnly",
            "cbc_warm_start_wait_ms": 420,
            "cbc_live_injection": false,
            "cbc_disable_logging": false,
            "cbc_disable_heuristics": true
        }"#;
        let from_legacy: CooperativeConfig =
            serde_json::from_str(legacy_json).expect("deserialize legacy CooperativeConfig");
        assert_eq!(from_legacy.engine_mode, EngineMode::ExactOnly);
        assert_eq!(from_legacy.exact_backend, ExactBackend::CoinCbc);
        assert_eq!(from_legacy.exact_warm_start_wait_ms, 420);
        assert!(!from_legacy.exact_live_injection);
        assert!(!from_legacy.exact_disable_logging);
        assert_eq!(from_legacy.exact_disable_heuristics, Some(true));

        // EngineSlotPlan round-trip.
        let plan = EngineSlotPlan {
            heuristic_workers: 3,
            run_exact: true,
            exact_threads: 1,
        };
        let plan_json = serde_json::to_string(&plan).expect("serialize EngineSlotPlan");
        let plan_decoded: EngineSlotPlan =
            serde_json::from_str(&plan_json).expect("deserialize EngineSlotPlan");
        assert_eq!(plan_decoded, plan);
    }
}
