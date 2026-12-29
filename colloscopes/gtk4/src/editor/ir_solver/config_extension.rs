//! Transactional [`ConfigExtension`] for the cooperative IR + HiGHS solver, plugged into
//! [`crate::editor::build_model::config_dialog::Dialog`].

use gtk::prelude::{BoxExt, ButtonExt, OrientableExt, ToggleButtonExt, WidgetExt};
use relm4::gtk;
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, SimpleComponent,
};

use collomatique_constraints_colloscopes::{
    CooperativeConfig, EngineMode, EngineSlotPlan, ExactBackend, resolve_engine_slots,
};
use collomatique_ir_solver::HeuristicConfig;

use crate::editor::build_model::{ConfigExtension, ExtensionOutput};
use crate::editor::ir_solver::solver_config_dialog;

pub(crate) const MAX_THREADS: usize = 64;
pub(crate) const MIN_TIME_LIMIT_SECS: u64 = 1;
pub(crate) const MAX_TIME_LIMIT_SECS: u64 = 86_400;
pub(crate) const DEFAULT_TIME_LIMIT_SECS: u64 = 60;
pub(crate) const MIN_SEED: u64 = 1;
pub(crate) const MAX_SEED: u64 = 999_999;
pub(crate) const DEFAULT_FIXED_SEED: u64 = 42;

/// Thread allocation policy across the IR heuristic portfolio and the in-process HiGHS
/// exact solver.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ThreadAllocation {
    /// Automatic weighted-affinity allocation sized to the host's logical CPU count.
    #[default]
    Auto,
    /// Explicit per-task thread counts (`heuristic_threads + highs_threads >= 1`).
    Manual {
        heuristic_threads: usize,
        highs_threads: usize,
    },
}

/// Stopping policy for the epoch-based IR heuristic solver.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum IrSolveStopMode {
    /// Keep exploring and improving the incumbent until manually stopped (or time limit).
    #[default]
    Continuous,
    /// Stop immediately as soon as the first feasible solution is verified.
    FirstSolution,
}

/// User-facing configuration options for the cooperative IR + HiGHS solver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IrSolveOptions {
    pub thread_allocation: ThreadAllocation,
    pub stop_mode: IrSolveStopMode,
    /// Optional wall-clock time limit in seconds (`None` = unlimited).
    pub time_limit_secs: Option<u64>,
    /// Optional deterministic PRNG seed (`None` = fresh random seed per run).
    pub fixed_seed: Option<u64>,
}

impl Default for IrSolveOptions {
    fn default() -> Self {
        Self::complete_optimization()
    }
}

/// Configuration warning computed purely from [`IrSolveOptions`] and the host CPU count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolverConfigWarning {
    /// Both heuristic and HiGHS thread counts are `0` (blocks validation).
    NoActiveThreads,
    /// `FirstSolution` was enabled while only HiGHS is active (HiGHS seeks optimality).
    FirstSolutionWithExactOnly,
    /// A deterministic seed is configured while no heuristic thread is active.
    SeedIgnoredWithoutHeuristic,
    /// The requested manual thread total exceeds the host's logical CPU count.
    ExceedsAvailableCpus { requested: usize, available: usize },
}

impl SolverConfigWarning {
    /// Whether this warning prevents accepting the configuration in the modal dialog.
    pub const fn is_blocking(self) -> bool {
        matches!(self, Self::NoActiveThreads)
    }

    /// Human-readable French diagnostic message shown in the configuration modal.
    pub fn message(self) -> String {
        match self {
            Self::NoActiveThreads => {
                "Aucun fil de calcul actif : augmentez le nombre de fils heuristiques ou HiGHS pour pouvoir lancer la résolution."
                    .to_string()
            }
            Self::FirstSolutionWithExactOnly => {
                "L'option « S'arrêter à la première solution » ne s'applique pas au solveur exact seul : HiGHS recherche une solution optimale."
                    .to_string()
            }
            Self::SeedIgnoredWithoutHeuristic => {
                "La graine déterministe n'a pas d'effet lorsqu'aucun fil heuristique n'est actif."
                    .to_string()
            }
            Self::ExceedsAvailableCpus {
                requested,
                available,
            } => {
                let cpu_noun = if available > 1 {
                    "fils logiques"
                } else {
                    "fil logique"
                };
                format!(
                    "Le nombre total de fils demandé ({requested}) dépasse les {available} {cpu_noun} disponibles sur cet ordinateur, ce qui peut ralentir la résolution."
                )
            }
        }
    }
}

impl IrSolveOptions {
    /// Canonical preset: automatic hybrid IR + multi-core HiGHS optimization without time limit.
    pub const fn complete_optimization() -> Self {
        Self {
            thread_allocation: ThreadAllocation::Auto,
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: None,
            fixed_seed: None,
        }
    }

    /// Canonical preset: single-thread IR heuristic stopping as soon as the first valid
    /// colloscope is found, with HiGHS disabled and no time limit.
    pub const fn simple_search() -> Self {
        Self {
            thread_allocation: ThreadAllocation::Manual {
                heuristic_threads: 1,
                highs_threads: 0,
            },
            stop_mode: IrSolveStopMode::FirstSolution,
            time_limit_secs: None,
            fixed_seed: None,
        }
    }

    pub fn is_complete_optimization(&self) -> bool {
        *self == Self::complete_optimization()
    }

    pub fn is_simple_search(&self) -> bool {
        *self == Self::simple_search()
    }

    pub fn is_custom(&self) -> bool {
        !self.is_complete_optimization() && !self.is_simple_search()
    }

    /// Whether these options define at least one active compute thread.
    pub const fn is_valid(&self) -> bool {
        match self.thread_allocation {
            ThreadAllocation::Auto => true,
            ThreadAllocation::Manual {
                heuristic_threads,
                highs_threads,
            } => heuristic_threads > 0 || highs_threads > 0,
        }
    }

    /// Whether at least one IR heuristic worker thread will run.
    pub const fn uses_heuristic(&self) -> bool {
        match self.thread_allocation {
            ThreadAllocation::Auto => true,
            ThreadAllocation::Manual {
                heuristic_threads, ..
            } => heuristic_threads > 0,
        }
    }

    /// Effective [`EngineMode`] inferred from the thread allocation and stopping policy.
    pub const fn resolved_engine_mode(&self) -> EngineMode {
        match (self.thread_allocation, self.stop_mode) {
            (ThreadAllocation::Auto, IrSolveStopMode::Continuous) => EngineMode::HybridCooperative,
            (ThreadAllocation::Auto, IrSolveStopMode::FirstSolution) => EngineMode::HeuristicOnly,
            (
                ThreadAllocation::Manual {
                    heuristic_threads,
                    highs_threads,
                },
                _,
            ) => {
                if heuristic_threads > 0 && highs_threads > 0 {
                    EngineMode::HybridCooperative
                } else if heuristic_threads > 0 {
                    EngineMode::HeuristicOnly
                } else if highs_threads > 0 {
                    EngineMode::ExactOnly
                } else {
                    // Defensive fallback if an invalid 0+0 config is ever constructed outside the UI.
                    EngineMode::HeuristicOnly
                }
            }
        }
    }

    const fn thread_overrides(&self) -> (Option<usize>, Option<usize>) {
        match (self.thread_allocation, self.stop_mode) {
            (ThreadAllocation::Auto, IrSolveStopMode::Continuous) => (None, None),
            (ThreadAllocation::Auto, IrSolveStopMode::FirstSolution) => (Some(1), None),
            (
                ThreadAllocation::Manual {
                    heuristic_threads,
                    highs_threads,
                },
                _,
            ) => {
                if heuristic_threads > 0 && highs_threads > 0 {
                    (Some(heuristic_threads), Some(highs_threads))
                } else if heuristic_threads > 0 {
                    (Some(heuristic_threads), None)
                } else if highs_threads > 0 {
                    (None, Some(highs_threads))
                } else {
                    // Defensive fallback if an invalid 0+0 config is ever constructed outside the UI.
                    (Some(1), None)
                }
            }
        }
    }

    /// Resolve the exact [`EngineSlotPlan`] for a machine with `available_cpus` logical cores.
    pub fn resolve_slots(&self, available_cpus: usize) -> EngineSlotPlan {
        let engine_mode = self.resolved_engine_mode();
        let (heuristic_workers_override, exact_threads_override) = self.thread_overrides();
        resolve_engine_slots(
            engine_mode,
            ExactBackend::Highs,
            None,
            heuristic_workers_override,
            exact_threads_override,
            available_cpus,
        )
    }

    /// Convert these UI options into a validated [`CooperativeConfig`].
    ///
    /// Always selects [`ExactBackend::Highs`], enables live exact-solver console streaming
    /// (`exact_disable_logging: false`), keeps `heuristic.epoch_backtrack_budget` at its
    /// library default, and guarantees [`CooperativeConfig::validate`] succeeds.
    pub fn to_cooperative_config(self, fallback_seed: u64) -> CooperativeConfig {
        let engine_mode = self.resolved_engine_mode();
        let (heuristic_workers_override, exact_threads_override) = self.thread_overrides();
        let heuristic = HeuristicConfig {
            seed: self.fixed_seed.unwrap_or(fallback_seed),
            stop_on_first_solution: matches!(self.stop_mode, IrSolveStopMode::FirstSolution),
            time_limit_ms: self.time_limit_secs.map(|s| s.saturating_mul(1_000)),
            threads: None,
            ..HeuristicConfig::default()
        };
        CooperativeConfig {
            engine_mode,
            exact_backend: ExactBackend::Highs,
            total_threads: None,
            heuristic_workers_override,
            exact_threads_override,
            exact_disable_logging: false,
            heuristic,
            ..CooperativeConfig::default()
        }
    }

    /// Compute live configuration warnings for a machine with `available_cpus` logical cores.
    ///
    /// Automatic thread allocation never emits warnings.
    pub fn warnings(&self, available_cpus: usize) -> Vec<SolverConfigWarning> {
        let ThreadAllocation::Manual {
            heuristic_threads,
            highs_threads,
        } = self.thread_allocation
        else {
            return Vec::new();
        };

        let mut warnings = Vec::new();
        if heuristic_threads == 0 && highs_threads == 0 {
            warnings.push(SolverConfigWarning::NoActiveThreads);
        }
        if heuristic_threads == 0
            && highs_threads > 0
            && self.stop_mode == IrSolveStopMode::FirstSolution
        {
            warnings.push(SolverConfigWarning::FirstSolutionWithExactOnly);
        }
        if heuristic_threads == 0 && self.fixed_seed.is_some() {
            warnings.push(SolverConfigWarning::SeedIgnoredWithoutHeuristic);
        }
        let available = available_cpus.max(1);
        let requested = heuristic_threads.saturating_add(highs_threads);
        if requested > available {
            warnings.push(SolverConfigWarning::ExceedsAvailableCpus {
                requested,
                available,
            });
        }
        warnings
    }
}

/// Pure side-effect description returned by [`apply_extension_input`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExtensionAction {
    None,
    EmitValueChanged(IrSolveOptions),
    OpenCustomDialog(IrSolveOptions),
    EmitPresent,
}

/// Pure state transition helper backing [`Extension::update`].
pub(crate) fn apply_extension_input(
    options: &mut IrSolveOptions,
    msg: ExtensionInput,
) -> ExtensionAction {
    match msg {
        ExtensionInput::SetOptions(new_options) => {
            *options = new_options;
            ExtensionAction::None
        }
        ExtensionInput::UpdateOptions(new_options) => {
            if *options != new_options {
                *options = new_options;
                ExtensionAction::EmitValueChanged(new_options)
            } else {
                ExtensionAction::None
            }
        }
        ExtensionInput::OpenCustomDialog => ExtensionAction::OpenCustomDialog(*options),
        ExtensionInput::IgnoreOrRefresh => ExtensionAction::None,
        ExtensionInput::Present => ExtensionAction::EmitPresent,
    }
}

/// Model-configuration extension slot for the cooperative IR + HiGHS solver: two linked
/// preset toggles (**Optimisation complète** / **Recherche simple**) plus a **Personnalisée**
/// button opening the transactional [`solver_config_dialog::Dialog`].
pub struct Extension {
    options: IrSolveOptions,
    /// Transactional modal dialog opened via the "Personnalisée" button.
    solver_config_dialog: Controller<solver_config_dialog::Dialog>,
}

#[derive(Debug)]
pub enum ExtensionInput {
    /// Seed widgets from the parent configuration dialog without emitting `ValueChanged`.
    SetOptions(IrSolveOptions),
    /// The user selected a preset or validated custom options in the modal dialog.
    UpdateOptions(IrSolveOptions),
    OpenCustomDialog,
    IgnoreOrRefresh,
    /// The custom dialog just closed: the configuration window must come back to the front.
    Present,
}

#[relm4::component(pub)]
impl SimpleComponent for Extension {
    type Init = gtk::Window;

    type Input = ExtensionInput;
    type Output = ExtensionOutput<IrSolveOptions>;

    view! {
        #[root]
        gtk::Box {
            set_hexpand: true,
            set_orientation: gtk::Orientation::Horizontal,
            set_valign: gtk::Align::Center,
            set_spacing: 10,

            gtk::Label {
                add_css_class: "heading",
                set_label: "Configuration du résolveur :",
            },

            gtk::Box {
                set_spacing: 0,
                add_css_class: "linked",

                #[name(opt_toggle_btn)]
                gtk::ToggleButton {
                    set_label: "Optimisation complète",
                    #[track(opt_toggle_btn.is_active() != model.options.is_complete_optimization())]
                    #[block_signal(opt_toggled)]
                    set_active: model.options.is_complete_optimization(),
                    connect_toggled[sender] => move |btn| {
                        sender.input(if btn.is_active() {
                            ExtensionInput::UpdateOptions(IrSolveOptions::complete_optimization())
                        } else {
                            ExtensionInput::IgnoreOrRefresh
                        });
                    } @opt_toggled,
                },

                #[name(search_toggle_btn)]
                gtk::ToggleButton {
                    set_label: "Recherche simple",
                    #[track(search_toggle_btn.is_active() != model.options.is_simple_search())]
                    #[block_signal(search_toggled)]
                    set_active: model.options.is_simple_search(),
                    connect_toggled[sender] => move |btn| {
                        sender.input(if btn.is_active() {
                            ExtensionInput::UpdateOptions(IrSolveOptions::simple_search())
                        } else {
                            ExtensionInput::IgnoreOrRefresh
                        });
                    } @search_toggled,
                },
            },

            gtk::Label {
                add_css_class: "dimmed",
                add_css_class: "caption",
                set_label: "Personnalisée",
                #[watch]
                set_visible: model.options.is_custom(),
            },

            gtk::Box {
                set_hexpand: true,
            },

            gtk::Button {
                set_label: "Personnalisée",
                connect_clicked => ExtensionInput::OpenCustomDialog,
            },
        }
    }

    fn init(
        window: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let solver_config_dialog = solver_config_dialog::Dialog::builder()
            .transient_for(&window)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                solver_config_dialog::DialogOutput::Accepted(options) => {
                    ExtensionInput::UpdateOptions(options)
                }
                solver_config_dialog::DialogOutput::Cancelled => ExtensionInput::IgnoreOrRefresh,
                solver_config_dialog::DialogOutput::PresentParent => ExtensionInput::Present,
            });

        let model = Extension {
            options: IrSolveOptions::complete_optimization(),
            solver_config_dialog,
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        match apply_extension_input(&mut self.options, msg) {
            ExtensionAction::None => {}
            ExtensionAction::EmitValueChanged(updated) => {
                sender
                    .output(ExtensionOutput::ValueChanged(updated))
                    .unwrap();
            }
            ExtensionAction::OpenCustomDialog(options) => {
                self.solver_config_dialog
                    .sender()
                    .send(solver_config_dialog::DialogInput::Show(options))
                    .unwrap();
            }
            ExtensionAction::EmitPresent => {
                sender.output(ExtensionOutput::Present).unwrap();
            }
        }
    }
}

impl ConfigExtension for Extension {
    type Value = IrSolveOptions;

    const WINDOW_TITLE: &'static str = "Configuration de la résolution";

    fn set_value_msg(value: IrSolveOptions) -> ExtensionInput {
        ExtensionInput::SetOptions(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_presets_and_custom_detection() {
        let complete = IrSolveOptions::complete_optimization();
        assert_eq!(complete, IrSolveOptions::default());
        assert_eq!(complete.thread_allocation, ThreadAllocation::Auto);
        assert_eq!(complete.stop_mode, IrSolveStopMode::Continuous);
        assert_eq!(complete.time_limit_secs, None);
        assert_eq!(complete.fixed_seed, None);
        assert!(complete.is_complete_optimization());
        assert!(!complete.is_simple_search());
        assert!(!complete.is_custom());
        assert!(complete.is_valid());
        assert!(complete.uses_heuristic());

        let simple = IrSolveOptions::simple_search();
        assert_eq!(
            simple.thread_allocation,
            ThreadAllocation::Manual {
                heuristic_threads: 1,
                highs_threads: 0,
            }
        );
        assert_eq!(simple.stop_mode, IrSolveStopMode::FirstSolution);
        assert_eq!(simple.time_limit_secs, None);
        assert_eq!(simple.fixed_seed, None);
        assert!(!simple.is_complete_optimization());
        assert!(simple.is_simple_search());
        assert!(!simple.is_custom());
        assert!(simple.is_valid());
        assert!(simple.uses_heuristic());

        // Any tweak produces a custom configuration.
        let timed = IrSolveOptions {
            time_limit_secs: Some(60),
            ..complete
        };
        assert!(timed.is_custom());
        assert!(!timed.is_complete_optimization());
        assert!(!timed.is_simple_search());

        let seeded_simple = IrSolveOptions {
            fixed_seed: Some(42),
            ..simple
        };
        assert!(seeded_simple.is_custom());

        let auto_first = IrSolveOptions {
            stop_mode: IrSolveStopMode::FirstSolution,
            ..complete
        };
        assert!(auto_first.is_custom());
    }

    #[test]
    fn to_cooperative_config_always_uses_highs_live_logs_and_validates() {
        let cases = [
            IrSolveOptions::complete_optimization(),
            IrSolveOptions::simple_search(),
            IrSolveOptions {
                thread_allocation: ThreadAllocation::Auto,
                stop_mode: IrSolveStopMode::FirstSolution,
                time_limit_secs: Some(15),
                fixed_seed: Some(7),
            },
            IrSolveOptions {
                thread_allocation: ThreadAllocation::Manual {
                    heuristic_threads: 2,
                    highs_threads: 4,
                },
                stop_mode: IrSolveStopMode::Continuous,
                time_limit_secs: Some(120),
                fixed_seed: Some(42),
            },
            IrSolveOptions {
                thread_allocation: ThreadAllocation::Manual {
                    heuristic_threads: 3,
                    highs_threads: 0,
                },
                stop_mode: IrSolveStopMode::Continuous,
                time_limit_secs: None,
                fixed_seed: None,
            },
            IrSolveOptions {
                thread_allocation: ThreadAllocation::Manual {
                    heuristic_threads: 0,
                    highs_threads: 4,
                },
                stop_mode: IrSolveStopMode::Continuous,
                time_limit_secs: Some(30),
                fixed_seed: None,
            },
            // Defensive 0 + 0 fallback must still satisfy CooperativeConfig::validate().
            IrSolveOptions {
                thread_allocation: ThreadAllocation::Manual {
                    heuristic_threads: 0,
                    highs_threads: 0,
                },
                stop_mode: IrSolveStopMode::Continuous,
                time_limit_secs: None,
                fixed_seed: None,
            },
        ];

        let default_budget = HeuristicConfig::default().epoch_backtrack_budget;
        for opts in cases {
            let cfg = opts.to_cooperative_config(987_654);
            assert!(cfg.validate().is_ok(), "invalid config for {opts:?}");
            assert_eq!(cfg.exact_backend, ExactBackend::Highs);
            assert!(!cfg.exact_disable_logging);
            assert_eq!(cfg.total_threads, None);
            assert_eq!(cfg.heuristic.threads, None);
            assert_eq!(cfg.heuristic.epoch_backtrack_budget, default_budget);
            assert_eq!(cfg.engine_mode, opts.resolved_engine_mode());
            assert_eq!(cfg.heuristic.seed, opts.fixed_seed.unwrap_or(987_654));
            assert_eq!(
                cfg.heuristic.stop_on_first_solution,
                opts.stop_mode == IrSolveStopMode::FirstSolution
            );
            assert_eq!(
                cfg.heuristic.time_limit_ms,
                opts.time_limit_secs.map(|s| s.saturating_mul(1_000))
            );
        }
    }

    #[test]
    fn to_cooperative_config_applies_time_limit_even_in_first_solution_mode() {
        let opts = IrSolveOptions {
            time_limit_secs: Some(25),
            fixed_seed: Some(123),
            ..IrSolveOptions::simple_search()
        };
        let cfg = opts.to_cooperative_config(999);
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.engine_mode, EngineMode::HeuristicOnly);
        assert_eq!(cfg.heuristic_workers_override, Some(1));
        assert_eq!(cfg.exact_threads_override, None);
        assert!(cfg.heuristic.stop_on_first_solution);
        assert_eq!(cfg.heuristic.time_limit_ms, Some(25_000));
        assert_eq!(cfg.heuristic.seed, 123);
    }

    #[test]
    fn resolve_slots_and_engine_mode_matrix_matches_cooperative_config() {
        // (Auto, Continuous) -> HybridCooperative weighted affinity.
        let complete = IrSolveOptions::complete_optimization();
        assert_eq!(
            complete.resolved_engine_mode(),
            EngineMode::HybridCooperative
        );
        assert_eq!(
            complete.resolve_slots(4),
            EngineSlotPlan {
                heuristic_workers: 1,
                run_exact: true,
                exact_threads: 1,
            }
        );
        assert_eq!(
            complete.resolve_slots(6),
            EngineSlotPlan {
                heuristic_workers: 2,
                run_exact: true,
                exact_threads: 1,
            }
        );
        assert_eq!(
            complete.resolve_slots(12),
            EngineSlotPlan {
                heuristic_workers: 2,
                run_exact: true,
                exact_threads: 4,
            }
        );
        assert_eq!(
            complete.resolve_slots(16),
            EngineSlotPlan {
                heuristic_workers: 2,
                run_exact: true,
                exact_threads: 6,
            }
        );

        // (Auto, FirstSolution) -> HeuristicOnly with 1 worker, 0 HiGHS.
        let auto_first = IrSolveOptions {
            thread_allocation: ThreadAllocation::Auto,
            stop_mode: IrSolveStopMode::FirstSolution,
            time_limit_secs: None,
            fixed_seed: None,
        };
        assert_eq!(auto_first.resolved_engine_mode(), EngineMode::HeuristicOnly);
        assert_eq!(
            auto_first.resolve_slots(16),
            EngineSlotPlan {
                heuristic_workers: 1,
                run_exact: false,
                exact_threads: 0,
            }
        );
        let cfg = auto_first.to_cooperative_config(1);
        assert_eq!(cfg.engine_mode, EngineMode::HeuristicOnly);
        assert_eq!(cfg.heuristic_workers_override, Some(1));
        assert_eq!(cfg.exact_threads_override, None);

        // Manual hybrid (h > 0, e > 0).
        let manual_hybrid = IrSolveOptions {
            thread_allocation: ThreadAllocation::Manual {
                heuristic_threads: 3,
                highs_threads: 5,
            },
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: None,
            fixed_seed: None,
        };
        assert_eq!(
            manual_hybrid.resolved_engine_mode(),
            EngineMode::HybridCooperative
        );
        assert_eq!(
            manual_hybrid.resolve_slots(2),
            EngineSlotPlan {
                heuristic_workers: 3,
                run_exact: true,
                exact_threads: 5,
            }
        );
        let cfg = manual_hybrid.to_cooperative_config(1);
        assert_eq!(cfg.heuristic_workers_override, Some(3));
        assert_eq!(cfg.exact_threads_override, Some(5));

        // Manual heuristic-only (h > 0, e == 0).
        let manual_heur = IrSolveOptions {
            thread_allocation: ThreadAllocation::Manual {
                heuristic_threads: 4,
                highs_threads: 0,
            },
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: None,
            fixed_seed: None,
        };
        assert_eq!(
            manual_heur.resolved_engine_mode(),
            EngineMode::HeuristicOnly
        );
        assert_eq!(
            manual_heur.resolve_slots(12),
            EngineSlotPlan {
                heuristic_workers: 4,
                run_exact: false,
                exact_threads: 0,
            }
        );
        let cfg = manual_heur.to_cooperative_config(1);
        assert_eq!(cfg.heuristic_workers_override, Some(4));
        assert_eq!(cfg.exact_threads_override, None);

        // Manual exact-only (h == 0, e > 0).
        let manual_exact = IrSolveOptions {
            thread_allocation: ThreadAllocation::Manual {
                heuristic_threads: 0,
                highs_threads: 6,
            },
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: None,
            fixed_seed: None,
        };
        assert!(!manual_exact.uses_heuristic());
        assert!(manual_exact.is_valid());
        assert_eq!(manual_exact.resolved_engine_mode(), EngineMode::ExactOnly);
        assert_eq!(
            manual_exact.resolve_slots(12),
            EngineSlotPlan {
                heuristic_workers: 0,
                run_exact: true,
                exact_threads: 6,
            }
        );
        let cfg = manual_exact.to_cooperative_config(1);
        assert_eq!(cfg.heuristic_workers_override, None);
        assert_eq!(cfg.exact_threads_override, Some(6));

        // Manual 0 + 0 (invalid for UI, defensive fallback in engine conversion).
        let zero_zero = IrSolveOptions {
            thread_allocation: ThreadAllocation::Manual {
                heuristic_threads: 0,
                highs_threads: 0,
            },
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: None,
            fixed_seed: None,
        };
        assert!(!zero_zero.is_valid());
        assert!(!zero_zero.uses_heuristic());
        assert_eq!(zero_zero.resolved_engine_mode(), EngineMode::HeuristicOnly);
        assert_eq!(
            zero_zero.resolve_slots(12),
            EngineSlotPlan {
                heuristic_workers: 1,
                run_exact: false,
                exact_threads: 0,
            }
        );
    }

    #[test]
    fn warnings_cover_all_variants_and_auto_never_warns() {
        // Auto never warns (even with FirstSolution, seed, or tiny CPU count).
        let auto_opts = IrSolveOptions {
            thread_allocation: ThreadAllocation::Auto,
            stop_mode: IrSolveStopMode::FirstSolution,
            time_limit_secs: Some(30),
            fixed_seed: Some(42),
        };
        assert!(auto_opts.warnings(1).is_empty());
        assert!(
            IrSolveOptions::complete_optimization()
                .warnings(1)
                .is_empty()
        );
        assert!(IrSolveOptions::simple_search().warnings(1).is_empty());

        // 0 + 0 emits blocking NoActiveThreads.
        let zero_zero = IrSolveOptions {
            thread_allocation: ThreadAllocation::Manual {
                heuristic_threads: 0,
                highs_threads: 0,
            },
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: None,
            fixed_seed: None,
        };
        let w = zero_zero.warnings(8);
        assert_eq!(w, vec![SolverConfigWarning::NoActiveThreads]);
        assert!(w[0].is_blocking());
        assert!(!w[0].message().contains("CoinCBC"));

        // 0 + 0 with FirstSolution + fixed_seed emits NoActiveThreads and
        // SeedIgnoredWithoutHeuristic, but NOT FirstSolutionWithExactOnly.
        let zero_zero_seeded_first = IrSolveOptions {
            thread_allocation: ThreadAllocation::Manual {
                heuristic_threads: 0,
                highs_threads: 0,
            },
            stop_mode: IrSolveStopMode::FirstSolution,
            time_limit_secs: None,
            fixed_seed: Some(42),
        };
        let w = zero_zero_seeded_first.warnings(8);
        assert_eq!(
            w,
            vec![
                SolverConfigWarning::NoActiveThreads,
                SolverConfigWarning::SeedIgnoredWithoutHeuristic,
            ]
        );
        assert!(!w.contains(&SolverConfigWarning::FirstSolutionWithExactOnly));

        // available_cpus == 0 clamps defensively to 1 and uses singular "fil logique".
        let oversub_single = IrSolveOptions {
            thread_allocation: ThreadAllocation::Manual {
                heuristic_threads: 1,
                highs_threads: 1,
            },
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: None,
            fixed_seed: None,
        };
        let w = oversub_single.warnings(0);
        assert_eq!(
            w,
            vec![SolverConfigWarning::ExceedsAvailableCpus {
                requested: 2,
                available: 1,
            }]
        );
        let msg = w[0].message();
        assert!(msg.contains("1 fil logique"), "unexpected message: {msg}");
        assert!(!msg.contains("fils logiques"), "unexpected plural: {msg}");
        assert!(!msg.contains("CoinCBC"));

        // ExactOnly + FirstSolution + fixed_seed + CPU oversubscription emits all 3 non-blocking warnings.
        let exact_warn = IrSolveOptions {
            thread_allocation: ThreadAllocation::Manual {
                heuristic_threads: 0,
                highs_threads: 6,
            },
            stop_mode: IrSolveStopMode::FirstSolution,
            time_limit_secs: None,
            fixed_seed: Some(99),
        };
        let w = exact_warn.warnings(4);
        assert_eq!(
            w,
            vec![
                SolverConfigWarning::FirstSolutionWithExactOnly,
                SolverConfigWarning::SeedIgnoredWithoutHeuristic,
                SolverConfigWarning::ExceedsAvailableCpus {
                    requested: 6,
                    available: 4,
                },
            ]
        );
        for warning in w {
            assert!(!warning.is_blocking());
            let msg = warning.message();
            assert!(!msg.is_empty());
            assert!(!msg.contains("CoinCBC"));
        }
    }

    #[test]
    fn window_title_matches_promoted_resolution_dialog() {
        assert_eq!(Extension::WINDOW_TITLE, "Configuration de la résolution");
    }

    #[test]
    fn extension_input_transitions_are_transactional() {
        let mut options = IrSolveOptions::complete_optimization();

        // SetOptions seeds state without emitting ValueChanged.
        let seeded = IrSolveOptions::simple_search();
        assert_eq!(
            apply_extension_input(&mut options, ExtensionInput::SetOptions(seeded)),
            ExtensionAction::None
        );
        assert_eq!(options, seeded);

        // UpdateOptions with the same value is a no-op.
        assert_eq!(
            apply_extension_input(&mut options, ExtensionInput::UpdateOptions(seeded)),
            ExtensionAction::None
        );

        // UpdateOptions with a new value mutates options and emits ValueChanged.
        let custom = IrSolveOptions {
            thread_allocation: ThreadAllocation::Manual {
                heuristic_threads: 2,
                highs_threads: 4,
            },
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: Some(90),
            fixed_seed: Some(42),
        };
        assert_eq!(
            apply_extension_input(&mut options, ExtensionInput::UpdateOptions(custom)),
            ExtensionAction::EmitValueChanged(custom)
        );
        assert_eq!(options, custom);

        // OpenCustomDialog passes the current draft options without mutating them.
        assert_eq!(
            apply_extension_input(&mut options, ExtensionInput::OpenCustomDialog),
            ExtensionAction::OpenCustomDialog(custom)
        );
        assert_eq!(options, custom);

        // IgnoreOrRefresh leaves state untouched; Present emits Present.
        assert_eq!(
            apply_extension_input(&mut options, ExtensionInput::IgnoreOrRefresh),
            ExtensionAction::None
        );
        assert_eq!(
            apply_extension_input(&mut options, ExtensionInput::Present),
            ExtensionAction::EmitPresent
        );
        assert_eq!(options, custom);
    }
}
