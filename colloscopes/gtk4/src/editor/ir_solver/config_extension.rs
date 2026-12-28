//! Transactional [`ConfigExtension`] for the epoch-based IR heuristic solver,
//! plugged into [`crate::editor::build_model::config_dialog::Dialog`].

use gtk::prelude::{BoxExt, ButtonExt, CheckButtonExt, OrientableExt, ToggleButtonExt, WidgetExt};
use relm4::gtk;
use relm4::{ComponentParts, ComponentSender, SimpleComponent};

use collomatique_ir_solver::{HeuristicConfig, resolve_portfolio_threads};

use crate::editor::build_model::{ConfigExtension, ExtensionOutput};

const TIME_LIMIT_LABELS: &[&str] = &["Sans limite", "10 s", "30 s", "60 s"];
const MIN_SEED: u64 = 1;
const MAX_SEED: u64 = 999_999;
const DEFAULT_FIXED_SEED: u64 = 42;
const MIN_EPOCH_BACKTRACK_BUDGET: u64 = 16;
const MAX_EPOCH_BACKTRACK_BUDGET: u64 = 4096;

/// Stopping policy for the epoch-based IR heuristic solver.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum IrSolveStopMode {
    /// Keep exploring and improving the incumbent until manually stopped (or time limit).
    #[default]
    Continuous,
    /// Stop immediately as soon as the first feasible solution is verified.
    FirstSolution,
}

/// User-facing configuration options for the IR heuristic solver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IrSolveOptions {
    pub stop_mode: IrSolveStopMode,
    /// Optional wall-clock time limit in seconds (only applied in [`IrSolveStopMode::Continuous`]).
    pub time_limit_secs: Option<u64>,
    /// Optional deterministic PRNG seed (`None` = fresh random seed per run).
    pub fixed_seed: Option<u64>,
    /// Base local backtrack budget per epoch before triggering an inter-epoch rollback.
    pub epoch_backtrack_budget: u64,
    /// Optional worker thread count for the cooperative portfolio (`None` = Auto `1..=4`).
    pub threads: Option<usize>,
}

impl Default for IrSolveOptions {
    fn default() -> Self {
        Self {
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: None,
            fixed_seed: None,
            epoch_backtrack_budget: HeuristicConfig::default().epoch_backtrack_budget,
            threads: None,
        }
    }
}

impl IrSolveOptions {
    /// Convert these UI options into a validated [`HeuristicConfig`].
    ///
    /// Always satisfies [`HeuristicConfig::validate`]: `epoch_backtrack_budget` is
    /// clamped into `[16, 4096]`, any explicit `threads` value is sanitized to `>= 1`,
    /// and in [`IrSolveStopMode::FirstSolution`] mode any disabled continuous time
    /// limit is cleared.
    pub fn to_heuristic_config(self, fallback_seed: u64) -> HeuristicConfig {
        let stop_on_first_solution = matches!(self.stop_mode, IrSolveStopMode::FirstSolution);
        let time_limit_ms = match self.stop_mode {
            IrSolveStopMode::Continuous => {
                self.time_limit_secs.map(|secs| secs.saturating_mul(1_000))
            }
            IrSolveStopMode::FirstSolution => None,
        };
        let seed = self.fixed_seed.unwrap_or(fallback_seed);
        let epoch_backtrack_budget = self
            .epoch_backtrack_budget
            .clamp(MIN_EPOCH_BACKTRACK_BUDGET, MAX_EPOCH_BACKTRACK_BUDGET);
        let threads = self.threads.map(|n| n.max(1));

        HeuristicConfig {
            seed,
            stop_on_first_solution,
            time_limit_ms,
            epoch_backtrack_budget,
            threads,
            ..HeuristicConfig::default()
        }
    }
}

fn time_limit_to_index(time_limit_secs: Option<u64>) -> u32 {
    match time_limit_secs {
        None => 0,
        Some(10) => 1,
        Some(30) => 2,
        Some(60) => 3,
        Some(_) => 0,
    }
}

fn index_to_time_limit(index: u32) -> Option<u64> {
    match index {
        1 => Some(10),
        2 => Some(30),
        3 => Some(60),
        _ => None,
    }
}

fn auto_threads_label(auto_threads: usize) -> String {
    format!("Auto ({auto_threads})")
}

fn threads_to_index(threads: Option<usize>) -> u32 {
    match threads {
        None => 0,
        Some(1) => 1,
        Some(2) => 2,
        Some(4) => 3,
        Some(_) => 0,
    }
}

fn index_to_threads(index: u32) -> Option<usize> {
    match index {
        1 => Some(1),
        2 => Some(2),
        3 => Some(4),
        _ => None,
    }
}

/// Model-configuration extension slot for the IR heuristic solver.
pub struct Extension {
    options: IrSolveOptions,
    /// Last seed value shown in the deterministic-seed SpinButton so unchecking and
    /// rechecking preserves the user's entry.
    last_seed: u64,
}

#[derive(Debug)]
pub enum ExtensionInput {
    /// Seed widgets from the parent configuration dialog without emitting `ValueChanged`.
    SetOptions(IrSolveOptions),
    SetStopMode(IrSolveStopMode),
    SetTimeLimitIndex(u32),
    ToggleFixedSeed(bool),
    SetFixedSeed(u64),
    SetEpochBacktrackBudget(u64),
    SetThreadsIndex(u32),
    ResetOptions,
    IgnoreOrRefresh,
}

impl Extension {
    fn is_continuous(&self) -> bool {
        self.options.stop_mode == IrSolveStopMode::Continuous
    }

    fn is_first_solution(&self) -> bool {
        self.options.stop_mode == IrSolveStopMode::FirstSolution
    }

    fn time_limit_index(&self) -> u32 {
        time_limit_to_index(self.options.time_limit_secs)
    }

    fn threads_index(&self) -> u32 {
        threads_to_index(self.options.threads)
    }

    fn displayed_seed(&self) -> u64 {
        self.options.fixed_seed.unwrap_or(self.last_seed)
    }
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
                set_label: "Mode :",
            },

            gtk::Box {
                set_spacing: 0,
                add_css_class: "linked",

                #[name(continuous_btn)]
                gtk::ToggleButton {
                    set_label: "Optimisation continue",
                    #[track(continuous_btn.is_active() != model.is_continuous())]
                    #[block_signal(continuous_toggled)]
                    set_active: model.is_continuous(),
                    connect_toggled[sender] => move |btn| {
                        sender.input(if btn.is_active() {
                            ExtensionInput::SetStopMode(IrSolveStopMode::Continuous)
                        } else {
                            ExtensionInput::IgnoreOrRefresh
                        });
                    } @continuous_toggled,
                },

                #[name(first_solution_btn)]
                gtk::ToggleButton {
                    set_label: "Première solution",
                    #[track(first_solution_btn.is_active() != model.is_first_solution())]
                    #[block_signal(first_solution_toggled)]
                    set_active: model.is_first_solution(),
                    connect_toggled[sender] => move |btn| {
                        sender.input(if btn.is_active() {
                            ExtensionInput::SetStopMode(IrSolveStopMode::FirstSolution)
                        } else {
                            ExtensionInput::IgnoreOrRefresh
                        });
                    } @first_solution_toggled,
                },
            },

            #[name(time_limit_dropdown)]
            gtk::DropDown::from_strings(TIME_LIMIT_LABELS) {
                set_valign: gtk::Align::Center,
                set_tooltip_text: Some("Durée maximale de l'optimisation continue"),
                #[watch]
                set_sensitive: model.is_continuous(),
                #[track(time_limit_dropdown.selected() != model.time_limit_index())]
                #[block_signal(time_limit_changed)]
                set_selected: model.time_limit_index(),
                connect_selected_notify[sender] => move |dropdown| {
                    sender.input(ExtensionInput::SetTimeLimitIndex(dropdown.selected()));
                } @time_limit_changed,
            },

            gtk::Box {
                set_hexpand: true,
            },

            gtk::MenuButton {
                set_icon_name: "preferences-other-symbolic",
                set_valign: gtk::Align::Center,
                set_tooltip_text: Some("Options avancées du solveur heuristique"),
                #[wrap(Some)]
                set_popover = &gtk::Popover {
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 10,
                        set_margin_top: 12,
                        set_margin_bottom: 12,
                        set_margin_start: 12,
                        set_margin_end: 12,
                        set_width_request: 290,

                        gtk::Label {
                            add_css_class: "heading",
                            set_halign: gtk::Align::Start,
                            set_label: "Options du solveur heuristique",
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,
                            set_valign: gtk::Align::Center,

                            #[name(seed_check)]
                            gtk::CheckButton {
                                set_label: Some("Graine déterministe"),
                                set_hexpand: true,
                                #[track(seed_check.is_active() != model.options.fixed_seed.is_some())]
                                #[block_signal(seed_check_toggled)]
                                set_active: model.options.fixed_seed.is_some(),
                                connect_toggled[sender] => move |btn| {
                                    sender.input(ExtensionInput::ToggleFixedSeed(btn.is_active()));
                                } @seed_check_toggled,
                            },

                            #[name(seed_spin)]
                            gtk::SpinButton {
                                set_range: (MIN_SEED as f64, MAX_SEED as f64),
                                set_increments: (1.0, 100.0),
                                set_digits: 0,
                                set_numeric: true,
                                set_snap_to_ticks: true,
                                #[watch]
                                set_sensitive: model.options.fixed_seed.is_some(),
                                #[track(seed_spin.value().round() as u64 != model.displayed_seed())]
                                #[block_signal(seed_spin_changed)]
                                set_value: model.displayed_seed() as f64,
                                connect_value_changed[sender] => move |spin| {
                                    sender.input(ExtensionInput::SetFixedSeed(
                                        spin.value().round().max(MIN_SEED as f64) as u64,
                                    ));
                                } @seed_spin_changed,
                            },
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,
                            set_valign: gtk::Align::Center,

                            gtk::Label {
                                set_label: "Budget de retours / époque",
                                set_halign: gtk::Align::Start,
                                set_hexpand: true,
                            },

                            #[name(budget_spin)]
                            gtk::SpinButton {
                                set_range: (
                                    MIN_EPOCH_BACKTRACK_BUDGET as f64,
                                    MAX_EPOCH_BACKTRACK_BUDGET as f64,
                                ),
                                set_increments: (16.0, 128.0),
                                set_digits: 0,
                                set_numeric: true,
                                set_snap_to_ticks: true,
                                #[track(
                                    budget_spin.value().round() as u64
                                        != model.options.epoch_backtrack_budget
                                )]
                                #[block_signal(budget_spin_changed)]
                                set_value: model.options.epoch_backtrack_budget as f64,
                                connect_value_changed[sender] => move |spin| {
                                    sender.input(ExtensionInput::SetEpochBacktrackBudget(
                                        spin.value()
                                            .round()
                                            .max(MIN_EPOCH_BACKTRACK_BUDGET as f64)
                                            as u64,
                                    ));
                                } @budget_spin_changed,
                            },
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,
                            set_valign: gtk::Align::Center,

                            gtk::Label {
                                set_label: "Threads",
                                set_halign: gtk::Align::Start,
                                set_hexpand: true,
                            },

                            #[name(threads_dropdown)]
                            gtk::DropDown::from_strings(&threads_labels) {
                                set_valign: gtk::Align::Center,
                                set_tooltip_text: Some(
                                    "Nombre de threads du portefeuille coopératif",
                                ),
                                #[track(threads_dropdown.selected() != model.threads_index())]
                                #[block_signal(threads_changed)]
                                set_selected: model.threads_index(),
                                connect_selected_notify[sender] => move |dropdown| {
                                    sender.input(ExtensionInput::SetThreadsIndex(
                                        dropdown.selected(),
                                    ));
                                } @threads_changed,
                            },
                        },

                        gtk::Separator {
                            set_orientation: gtk::Orientation::Horizontal,
                        },

                        gtk::Button {
                            set_label: "Réinitialiser",
                            set_halign: gtk::Align::End,
                            #[watch]
                            set_sensitive: model.options != IrSolveOptions::default(),
                            connect_clicked => ExtensionInput::ResetOptions,
                        },
                    },
                },
            },
        }
    }

    fn init(
        _window: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let model = Extension {
            options: IrSolveOptions::default(),
            last_seed: DEFAULT_FIXED_SEED,
        };
        let auto_label = auto_threads_label(resolve_portfolio_threads(None));
        let threads_labels = [auto_label.as_str(), "1", "2", "4"];

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        match msg {
            ExtensionInput::SetOptions(options) => {
                if let Some(seed) = options.fixed_seed {
                    self.last_seed = seed.clamp(MIN_SEED, MAX_SEED);
                }
                self.options = options;
            }
            ExtensionInput::SetStopMode(mode) => {
                if self.options.stop_mode != mode {
                    self.options.stop_mode = mode;
                    sender
                        .output(ExtensionOutput::ValueChanged(self.options))
                        .unwrap();
                }
            }
            ExtensionInput::SetTimeLimitIndex(index) => {
                let new_limit = index_to_time_limit(index);
                if self.options.time_limit_secs != new_limit {
                    self.options.time_limit_secs = new_limit;
                    sender
                        .output(ExtensionOutput::ValueChanged(self.options))
                        .unwrap();
                }
            }
            ExtensionInput::ToggleFixedSeed(enabled) => {
                let new_seed = enabled.then_some(self.last_seed);
                if self.options.fixed_seed != new_seed {
                    self.options.fixed_seed = new_seed;
                    sender
                        .output(ExtensionOutput::ValueChanged(self.options))
                        .unwrap();
                }
            }
            ExtensionInput::SetFixedSeed(seed) => {
                let clamped = seed.clamp(MIN_SEED, MAX_SEED);
                self.last_seed = clamped;
                if self.options.fixed_seed.is_some() && self.options.fixed_seed != Some(clamped) {
                    self.options.fixed_seed = Some(clamped);
                    sender
                        .output(ExtensionOutput::ValueChanged(self.options))
                        .unwrap();
                }
            }
            ExtensionInput::SetEpochBacktrackBudget(budget) => {
                let clamped = budget.clamp(MIN_EPOCH_BACKTRACK_BUDGET, MAX_EPOCH_BACKTRACK_BUDGET);
                if self.options.epoch_backtrack_budget != clamped {
                    self.options.epoch_backtrack_budget = clamped;
                    sender
                        .output(ExtensionOutput::ValueChanged(self.options))
                        .unwrap();
                }
            }
            ExtensionInput::SetThreadsIndex(index) => {
                let new_threads = index_to_threads(index);
                if self.options.threads != new_threads {
                    self.options.threads = new_threads;
                    sender
                        .output(ExtensionOutput::ValueChanged(self.options))
                        .unwrap();
                }
            }
            ExtensionInput::ResetOptions => {
                let defaults = IrSolveOptions::default();
                self.last_seed = DEFAULT_FIXED_SEED;
                if self.options != defaults {
                    self.options = defaults;
                    sender
                        .output(ExtensionOutput::ValueChanged(self.options))
                        .unwrap();
                }
            }
            ExtensionInput::IgnoreOrRefresh => {}
        }
    }
}

impl ConfigExtension for Extension {
    type Value = IrSolveOptions;

    const WINDOW_TITLE: &'static str = "Configuration du solveur heuristique (IR)";

    fn set_value_msg(value: IrSolveOptions) -> ExtensionInput {
        ExtensionInput::SetOptions(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_options_produce_valid_continuous_config() {
        let opts = IrSolveOptions::default();
        assert_eq!(opts.stop_mode, IrSolveStopMode::Continuous);
        assert_eq!(opts.time_limit_secs, None);
        assert_eq!(opts.fixed_seed, None);
        assert_eq!(
            opts.epoch_backtrack_budget,
            HeuristicConfig::default().epoch_backtrack_budget
        );
        assert_eq!(opts.threads, None);

        let cfg = opts.to_heuristic_config(123_456);
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.seed, 123_456);
        assert!(!cfg.stop_on_first_solution);
        assert_eq!(cfg.time_limit_ms, None);
        assert_eq!(
            cfg.epoch_backtrack_budget,
            HeuristicConfig::default().epoch_backtrack_budget
        );
        assert_eq!(cfg.threads, None);
    }

    #[test]
    fn continuous_mode_applies_time_limit_and_fixed_seed() {
        let opts = IrSolveOptions {
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: Some(30),
            fixed_seed: Some(42),
            epoch_backtrack_budget: 256,
            threads: Some(2),
        };
        let cfg = opts.to_heuristic_config(999_999);
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.seed, 42);
        assert!(!cfg.stop_on_first_solution);
        assert_eq!(cfg.time_limit_ms, Some(30_000));
        assert_eq!(cfg.epoch_backtrack_budget, 256);
        assert_eq!(cfg.threads, Some(2));
    }

    #[test]
    fn first_solution_mode_disables_continuous_time_limit() {
        let opts = IrSolveOptions {
            stop_mode: IrSolveStopMode::FirstSolution,
            time_limit_secs: Some(10),
            fixed_seed: None,
            epoch_backtrack_budget: 64,
            threads: Some(1),
        };
        let cfg = opts.to_heuristic_config(777);
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.seed, 777);
        assert!(cfg.stop_on_first_solution);
        assert_eq!(cfg.time_limit_ms, None);
        assert_eq!(cfg.epoch_backtrack_budget, 64);
        assert_eq!(cfg.threads, Some(1));
    }

    #[test]
    fn out_of_range_budget_and_overflow_time_limit_still_validate() {
        let low = IrSolveOptions {
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: Some(u64::MAX),
            fixed_seed: Some(1),
            epoch_backtrack_budget: 0,
            threads: Some(0),
        };
        let low_cfg = low.to_heuristic_config(5);
        assert!(low_cfg.validate().is_ok());
        assert_eq!(low_cfg.epoch_backtrack_budget, MIN_EPOCH_BACKTRACK_BUDGET);
        assert_eq!(low_cfg.time_limit_ms, Some(u64::MAX));
        assert_eq!(low_cfg.threads, Some(1));

        let high = IrSolveOptions {
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: None,
            fixed_seed: None,
            epoch_backtrack_budget: u64::MAX,
            threads: None,
        };
        let high_cfg = high.to_heuristic_config(5);
        assert!(high_cfg.validate().is_ok());
        assert_eq!(high_cfg.epoch_backtrack_budget, MAX_EPOCH_BACKTRACK_BUDGET);
        assert_eq!(high_cfg.threads, None);
    }

    #[test]
    fn time_limit_index_roundtrips() {
        for (idx, expected) in [(0, None), (1, Some(10)), (2, Some(30)), (3, Some(60))] {
            assert_eq!(index_to_time_limit(idx), expected);
            assert_eq!(time_limit_to_index(expected), idx);
        }
        assert_eq!(index_to_time_limit(99), None);
        assert_eq!(time_limit_to_index(Some(99)), 0);
    }

    #[test]
    fn threads_index_roundtrips() {
        for (idx, expected) in [(0, None), (1, Some(1)), (2, Some(2)), (3, Some(4))] {
            assert_eq!(index_to_threads(idx), expected);
            assert_eq!(threads_to_index(expected), idx);
        }
        assert_eq!(index_to_threads(99), None);
        assert_eq!(threads_to_index(Some(0)), 0);
        assert_eq!(threads_to_index(Some(3)), 0);
        assert_eq!(threads_to_index(Some(8)), 0);
        assert_eq!(auto_threads_label(1), "Auto (1)");
        assert_eq!(auto_threads_label(4), "Auto (4)");
    }
}
