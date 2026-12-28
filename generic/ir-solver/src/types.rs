//! Public contract types for the IR solver and real-time visualization stream.

use std::hash::Hash;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use collomatique_model_ir::{BaseVarId, EvalError, IrModel};

/// One ordered phase of the epoch-based constructive search.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Epoch {
    pub label: String,
    pub vars: Vec<BaseVarId>,
    /// Optional domain-side visual column hint (e.g. global week index for a minimap).
    pub visual_week: Option<usize>,
}

/// Generic ordered partition of base variables into solving epochs.
///
/// Any `BaseVarId` omitted from all epochs is automatically appended in a final
/// catch-all epoch during compilation; duplicate mentions keep their earliest epoch.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EpochPlan {
    pub epochs: Vec<Epoch>,
}

impl EpochPlan {
    /// Single-epoch fallback covering all base variables of `model` in declaration order.
    ///
    /// Uses `model.iter_base_vars()` directly because `BaseVarId::new` is `pub(crate)`
    /// inside `collomatique-model-ir`.
    pub fn single<B: Hash + Eq, E: Hash + Eq, C, O>(model: &IrModel<B, E, C, O>) -> Self {
        Self {
            epochs: vec![Epoch {
                label: "Variables".to_string(),
                vars: model.iter_base_vars().map(|(id, _, _)| id).collect(),
                visual_week: None,
            }],
        }
    }
}

/// Error returned when compiling or executing the IR heuristic solver.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SolveError {
    #[error(
        "epoch {epoch} references out-of-range base variable {var:?} (model has {num_base_vars} base variables)"
    )]
    InvalidEpochVar {
        epoch: usize,
        var: BaseVarId,
        num_base_vars: usize,
    },
    #[error("invalid heuristic config: {0}")]
    InvalidConfig(&'static str),
    #[error("compiled evaluator rejected candidate assignment: {0}")]
    EvaluatorError(#[from] EvalError),
}

/// Cooperative cancellation handle shared between caller/UI and the solver thread.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// Create a fresh non-cancelled token.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Signal cancellation to the solver.
    #[inline]
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Check whether cancellation has been requested.
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Compact 1-byte visual state per base variable for real-time minimap rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[repr(u8)]
pub enum BaseVarVisualState {
    Unassigned = 0,
    Zero = 1,
    Positive = 2,
    FixedRootZero = 3,
    FixedRootPositive = 4,
}

/// High-level search phase reported in [`VisualSnapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SolverPhase {
    /// Constructive epoch-by-epoch search (finding initial solution or diversified escape).
    #[default]
    Constructive,
    /// Post-incumbent Large Neighborhood Search (Ruin & Recreate) polishing the incumbent.
    Lns,
}

/// Live search and presolve telemetry emitted in snapshots, incumbents, and outcomes.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SolverStats {
    pub nodes: u64,
    pub backtracks: u64,
    pub propagations: u64,
    pub restarts: u64,
    pub inter_epoch_rollbacks: u64,
    pub solutions_found: u64,
    pub elapsed_ms: u64,
    pub current_objective: Option<f64>,
    pub best_objective: Option<f64>,
    /// Reserved for exact backends (Plan 5: CoinCBC dual bound). Always `None` here.
    pub best_bound: Option<f64>,
    pub max_epoch_reached: usize,
    pub presolved_constraints: usize,
    pub original_constraints: usize,
    #[cfg_attr(feature = "serde", serde(default))]
    pub lns_iterations: u64,
    #[cfg_attr(feature = "serde", serde(default))]
    pub lns_improvements: u64,
}

/// Throttled real-time search snapshot for minimap rendering and debug display.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct VisualSnapshot {
    pub base_states: Vec<BaseVarVisualState>,
    pub current_epoch: usize,
    pub num_epochs: usize,
    pub current_visual_week: Option<usize>,
    pub current_epoch_label: String,
    /// Base variables touched by the most recent conflict (capped at 32).
    pub conflict_vars: Vec<BaseVarId>,
    #[cfg_attr(feature = "serde", serde(default))]
    pub phase: SolverPhase,
    pub stats: SolverStats,
}

/// Verified feasible incumbent assignment and its exact objective score.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct IncumbentSolution {
    pub base_values: Vec<i64>,
    pub objective: f64,
    pub stats: SolverStats,
}

/// Terminal status of a solve run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SolveStatus {
    /// Root infeasibility detected OR full search tree exhausted with zero incomplete cuts/restarts and 0 solutions.
    Infeasible,
    /// Stopped upon finding the first valid solution (`stop_on_first_solution == true`).
    FirstSolutionFound,
    /// Stopped by time limit, restart/node limit, cooperative `CancelToken`, or after an incomplete search.
    Stopped,
    /// Full search tree exhausted with zero incomplete cuts/restarts and at least one valid solution found.
    Exhausted,
}

/// Final outcome returned by the solver upon termination.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SolveOutcome {
    pub status: SolveStatus,
    pub best_solution: Option<IncumbentSolution>,
    pub stats: SolverStats,
}

/// Event emitted on the streaming channel during solving.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum IrSolverEvent {
    Snapshot(VisualSnapshot),
    Incumbent(IncumbentSolution),
    Finished(SolveOutcome),
}

const DEFAULT_LNS_ENABLED: bool = true;
const DEFAULT_LNS_REPAIR_BACKTRACK_BUDGET: u64 = 256;

/// Upper cap for automatic portfolio worker thread selection when `HeuristicConfig::threads` is `None`.
pub const DEFAULT_AUTO_MAX_THREADS: usize = 4;

/// Resolve the effective worker thread count for portfolio solving.
///
/// - On `wasm32`, always returns `1` (ignoring `threads`).
/// - On native targets:
///   - `Some(n)` returns `n.max(1)`.
///   - `None` queries `std::thread::available_parallelism()` and clamps to `1..=DEFAULT_AUTO_MAX_THREADS`.
#[inline]
pub fn resolve_portfolio_threads(threads: Option<usize>) -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = threads;
        1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        match threads {
            Some(n) => n.max(1),
            None => std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .clamp(1, DEFAULT_AUTO_MAX_THREADS),
        }
    }
}

#[cfg(feature = "serde")]
fn default_lns_enabled() -> bool {
    DEFAULT_LNS_ENABLED
}

#[cfg(feature = "serde")]
fn default_lns_repair_backtrack_budget() -> u64 {
    DEFAULT_LNS_REPAIR_BACKTRACK_BUDGET
}

/// Configuration knobs for the epoch-based heuristic IR solver.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct HeuristicConfig {
    /// Deterministic PRNG seed.
    pub seed: u64,
    /// Stop immediately after emitting the first verified feasible solution.
    pub stop_on_first_solution: bool,
    /// Optional wall-clock time limit in milliseconds (native).
    pub time_limit_ms: Option<u64>,
    /// Optional maximum number of search nodes.
    pub max_nodes: Option<u64>,
    /// Optional maximum number of global restarts.
    pub max_restarts: Option<u64>,
    /// Base local backtrack budget per epoch before triggering an inter-epoch rollback.
    pub epoch_backtrack_budget: u64,
    /// Base Luby unit (in backtracks) for global restarts.
    pub luby_unit: u64,
    /// Minimum interval between emitted `VisualSnapshot`s (default: 66 ms ≈ 15 Hz).
    pub snapshot_interval_ms: u64,
    /// Initial random tie-break noise magnitude on value scoring (drives a bounded cyclic schedule on restarts).
    pub initial_noise: f64,
    /// Enable post-incumbent Large Neighborhood Search (Ruin & Recreate) in anytime mode.
    /// Ignored when `stop_on_first_solution == true`.
    #[cfg_attr(feature = "serde", serde(default = "default_lns_enabled"))]
    pub lns_enabled: bool,
    /// Base backtrack budget per LNS repair attempt (must be >= 1).
    #[cfg_attr(
        feature = "serde",
        serde(default = "default_lns_repair_backtrack_budget")
    )]
    pub lns_repair_backtrack_budget: u64,
    /// Optional worker thread count for portfolio solving (`None` = auto `1..=4`,
    /// `Some(1)` = single-threaded direct fast path). Ignored by `solve`/`solve_with_events`.
    #[cfg_attr(feature = "serde", serde(default))]
    pub threads: Option<usize>,
}

impl Default for HeuristicConfig {
    fn default() -> Self {
        Self {
            seed: 0xC011_07A7_1C0E_0001,
            stop_on_first_solution: false,
            time_limit_ms: None,
            max_nodes: None,
            max_restarts: None,
            epoch_backtrack_budget: 128,
            luby_unit: 512,
            snapshot_interval_ms: 66,
            initial_noise: 0.05,
            lns_enabled: DEFAULT_LNS_ENABLED,
            lns_repair_backtrack_budget: DEFAULT_LNS_REPAIR_BACKTRACK_BUDGET,
            threads: None,
        }
    }
}

impl HeuristicConfig {
    /// Validate configuration invariants before starting a solve.
    pub fn validate(&self) -> Result<(), SolveError> {
        if self.epoch_backtrack_budget == 0 {
            return Err(SolveError::InvalidConfig(
                "epoch_backtrack_budget must be >= 1",
            ));
        }
        if self.luby_unit == 0 {
            return Err(SolveError::InvalidConfig("luby_unit must be >= 1"));
        }
        if !self.initial_noise.is_finite() || self.initial_noise < 0.0 {
            return Err(SolveError::InvalidConfig(
                "initial_noise must be finite and >= 0.0",
            ));
        }
        if self.lns_repair_backtrack_budget == 0 {
            return Err(SolveError::InvalidConfig(
                "lns_repair_backtrack_budget must be >= 1",
            ));
        }
        if self.threads == Some(0) {
            return Err(SolveError::InvalidConfig("threads must be >= 1"));
        }
        Ok(())
    }

    /// Resolve the effective worker thread count for portfolio solving.
    #[inline]
    pub fn effective_threads(&self) -> usize {
        resolve_portfolio_threads(self.threads)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collomatique_model_ir::{IrBuilder, VarKind};

    #[test]
    fn default_config_is_valid() {
        let cfg = HeuristicConfig::default();
        assert_eq!(cfg.seed, 0xC011_07A7_1C0E_0001);
        assert!(!cfg.stop_on_first_solution);
        assert_eq!(cfg.time_limit_ms, None);
        assert_eq!(cfg.max_nodes, None);
        assert_eq!(cfg.max_restarts, None);
        assert_eq!(cfg.epoch_backtrack_budget, 128);
        assert_eq!(cfg.luby_unit, 512);
        assert_eq!(cfg.snapshot_interval_ms, 66);
        assert!((cfg.initial_noise - 0.05).abs() < 1e-12);
        assert!(cfg.lns_enabled);
        assert_eq!(cfg.lns_repair_backtrack_budget, 256);
        assert_eq!(cfg.threads, None);
        assert!((1..=DEFAULT_AUTO_MAX_THREADS).contains(&cfg.effective_threads()));
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn resolve_portfolio_threads_handles_none_and_explicit_counts() {
        let auto = resolve_portfolio_threads(None);
        assert!((1..=DEFAULT_AUTO_MAX_THREADS).contains(&auto));

        #[cfg(not(target_arch = "wasm32"))]
        {
            assert_eq!(resolve_portfolio_threads(Some(0)), 1);
            assert_eq!(resolve_portfolio_threads(Some(1)), 1);
            assert_eq!(resolve_portfolio_threads(Some(2)), 2);
            assert_eq!(resolve_portfolio_threads(Some(4)), 4);
            assert_eq!(resolve_portfolio_threads(Some(8)), 8);
        }
        #[cfg(target_arch = "wasm32")]
        {
            assert_eq!(resolve_portfolio_threads(Some(0)), 1);
            assert_eq!(resolve_portfolio_threads(Some(4)), 1);
        }
    }

    #[test]
    fn config_validation_rejects_invalid_values() {
        let mut cfg = HeuristicConfig {
            epoch_backtrack_budget: 0,
            ..Default::default()
        };
        assert!(matches!(cfg.validate(), Err(SolveError::InvalidConfig(_))));

        cfg = HeuristicConfig {
            luby_unit: 0,
            ..Default::default()
        };
        assert!(matches!(cfg.validate(), Err(SolveError::InvalidConfig(_))));

        cfg = HeuristicConfig {
            lns_repair_backtrack_budget: 0,
            ..Default::default()
        };
        assert!(matches!(
            cfg.validate(),
            Err(SolveError::InvalidConfig(
                "lns_repair_backtrack_budget must be >= 1"
            ))
        ));

        cfg = HeuristicConfig {
            threads: Some(0),
            ..Default::default()
        };
        assert!(matches!(
            cfg.validate(),
            Err(SolveError::InvalidConfig("threads must be >= 1"))
        ));

        for bad_noise in [-0.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            cfg = HeuristicConfig {
                initial_noise: bad_noise,
                ..Default::default()
            };
            assert!(matches!(cfg.validate(), Err(SolveError::InvalidConfig(_))));
        }

        // Zero noise, zero snapshot_interval_ms, disabled LNS with budget >= 1, and explicit threads >= 1 are valid.
        cfg = HeuristicConfig {
            initial_noise: 0.0,
            snapshot_interval_ms: 0,
            lns_enabled: false,
            lns_repair_backtrack_budget: 1,
            threads: Some(4),
            ..Default::default()
        };
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn cancel_token_clones_share_state() {
        let tok = CancelToken::new();
        let cloned = tok.clone();
        assert!(!tok.is_cancelled());
        assert!(!cloned.is_cancelled());
        cloned.cancel();
        assert!(tok.is_cancelled());
        assert!(cloned.is_cancelled());
    }

    #[test]
    fn epoch_plan_single_covers_all_base_vars() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x0 = b.declare_base_var("x0", VarKind::Bool).unwrap();
        let x1 = b
            .declare_base_var("x1", VarKind::Int { min: -2, max: 3 })
            .unwrap();
        let model = b.build().unwrap();

        let plan = EpochPlan::single(&model);
        assert_eq!(plan.epochs.len(), 1);
        assert_eq!(plan.epochs[0].label, "Variables");
        assert_eq!(plan.epochs[0].vars, vec![x0, x1]);
        assert_eq!(plan.epochs[0].visual_week, None);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn serde_json_roundtrip_for_public_types() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x0 = b.declare_base_var("x0", VarKind::Bool).unwrap();
        let x1 = b.declare_base_var("x1", VarKind::Bool).unwrap();
        let model = b.build().unwrap();

        let plan = EpochPlan::single(&model);
        let plan_json = serde_json::to_string(&plan).unwrap();
        let plan_back: EpochPlan = serde_json::from_str(&plan_json).unwrap();
        assert_eq!(plan, plan_back);

        let cfg = HeuristicConfig {
            time_limit_ms: Some(5_000),
            max_nodes: Some(100_000),
            max_restarts: Some(10),
            lns_enabled: false,
            lns_repair_backtrack_budget: 128,
            threads: Some(4),
            ..Default::default()
        };
        let cfg_json = serde_json::to_string(&cfg).unwrap();
        let cfg_back: HeuristicConfig = serde_json::from_str(&cfg_json).unwrap();
        assert_eq!(cfg, cfg_back);

        let stats = SolverStats {
            nodes: 42,
            backtracks: 7,
            propagations: 120,
            restarts: 1,
            inter_epoch_rollbacks: 2,
            solutions_found: 1,
            elapsed_ms: 15,
            current_objective: Some(12.5),
            best_objective: Some(10.0),
            best_bound: None,
            max_epoch_reached: 3,
            presolved_constraints: 10,
            original_constraints: 25,
            lns_iterations: 18,
            lns_improvements: 4,
        };
        let snap = IrSolverEvent::Snapshot(VisualSnapshot {
            base_states: vec![
                BaseVarVisualState::FixedRootZero,
                BaseVarVisualState::Positive,
            ],
            current_epoch: 0,
            num_epochs: 1,
            current_visual_week: Some(2),
            current_epoch_label: "Semaine 2".to_string(),
            conflict_vars: vec![x0, x1],
            phase: SolverPhase::Lns,
            stats: stats.clone(),
        });
        let snap_json = serde_json::to_string(&snap).unwrap();
        let snap_back: IrSolverEvent = serde_json::from_str(&snap_json).unwrap();
        assert_eq!(snap, snap_back);

        let inc = IncumbentSolution {
            base_values: vec![0, 1],
            objective: 10.0,
            stats: stats.clone(),
        };
        let inc_ev = IrSolverEvent::Incumbent(inc.clone());
        let inc_back: IrSolverEvent =
            serde_json::from_str(&serde_json::to_string(&inc_ev).unwrap()).unwrap();
        assert_eq!(inc_ev, inc_back);

        let fin = IrSolverEvent::Finished(SolveOutcome {
            status: SolveStatus::Exhausted,
            best_solution: Some(inc),
            stats,
        });
        let fin_back: IrSolverEvent =
            serde_json::from_str(&serde_json::to_string(&fin).unwrap()).unwrap();
        assert_eq!(fin, fin_back);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn serde_backward_compat_deserializes_legacy_payload_without_lns_fields() {
        let legacy_cfg_json = r#"{
            "seed": 12345,
            "stop_on_first_solution": false,
            "time_limit_ms": 5000,
            "max_nodes": null,
            "max_restarts": 4,
            "epoch_backtrack_budget": 128,
            "luby_unit": 512,
            "snapshot_interval_ms": 66,
            "initial_noise": 0.05
        }"#;
        let cfg: HeuristicConfig = serde_json::from_str(legacy_cfg_json).unwrap();
        assert_eq!(cfg.seed, 12345);
        assert!(cfg.lns_enabled);
        assert_eq!(cfg.lns_repair_backtrack_budget, 256);
        assert_eq!(cfg.threads, None);
        assert!(cfg.validate().is_ok());

        let legacy_stats_json = r#"{
            "nodes": 100,
            "backtracks": 12,
            "propagations": 450,
            "restarts": 1,
            "inter_epoch_rollbacks": 3,
            "solutions_found": 2,
            "elapsed_ms": 250,
            "current_objective": 15.0,
            "best_objective": 10.0,
            "best_bound": null,
            "max_epoch_reached": 5,
            "presolved_constraints": 20,
            "original_constraints": 50
        }"#;
        let stats: SolverStats = serde_json::from_str(legacy_stats_json).unwrap();
        assert_eq!(stats.nodes, 100);
        assert_eq!(stats.lns_iterations, 0);
        assert_eq!(stats.lns_improvements, 0);

        let legacy_snap_json = format!(
            r#"{{
                "base_states": ["Unassigned", "Positive"],
                "current_epoch": 2,
                "num_epochs": 10,
                "current_visual_week": 2,
                "current_epoch_label": "Semaine 3",
                "conflict_vars": [],
                "stats": {legacy_stats_json}
            }}"#
        );
        let snap: VisualSnapshot = serde_json::from_str(&legacy_snap_json).unwrap();
        assert_eq!(snap.phase, SolverPhase::Constructive);
        assert_eq!(snap.stats.lns_iterations, 0);
        assert_eq!(snap.stats.lns_improvements, 0);
        assert_eq!(snap.current_epoch_label, "Semaine 3");
    }
}
