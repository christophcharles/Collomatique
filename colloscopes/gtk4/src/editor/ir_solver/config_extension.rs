//! Transactional [`ConfigExtension`] for the cooperative IR + exact ILP solver
//! (CoinCBC / HiGHS), plugged into [`crate::editor::build_model::config_dialog::Dialog`].

use gtk::prelude::{BoxExt, ButtonExt, CheckButtonExt, OrientableExt, ToggleButtonExt, WidgetExt};
use relm4::gtk;
use relm4::{ComponentParts, ComponentSender, SimpleComponent};

use collomatique_constraints_colloscopes::{
    CooperativeConfig, EngineMode, EngineSlotPlan, ExactBackend, available_cpus,
    resolve_auto_total_slots, resolve_engine_slots,
};
use collomatique_ir_solver::HeuristicConfig;

use crate::editor::build_model::{ConfigExtension, ExtensionOutput};

const TIME_LIMIT_LABELS: &[&str] = &["Sans limite", "10 s", "30 s", "60 s"];
const ENGINE_MODE_LABELS: &[&str] = &[
    "Hybride (Heuristique + Exact)",
    "Heuristique seule (IR)",
    "Solveur exact seul",
];
const EXACT_BACKEND_LABELS: &[&str] = &[
    ExactBackend::CoinCbc.display_name(),
    ExactBackend::Highs.display_name(),
];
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

/// User-facing configuration options for the cooperative IR + exact ILP solver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IrSolveOptions {
    pub engine_mode: EngineMode,
    /// Exact ILP backend used in [`EngineMode::HybridCooperative`] and [`EngineMode::ExactOnly`].
    pub exact_backend: ExactBackend,
    pub stop_mode: IrSolveStopMode,
    /// Optional wall-clock time limit in seconds (only applied in [`IrSolveStopMode::Continuous`]).
    pub time_limit_secs: Option<u64>,
    /// Optional deterministic PRNG seed (`None` = fresh random seed per run).
    pub fixed_seed: Option<u64>,
    /// Base local backtrack budget per epoch before triggering an inter-epoch rollback.
    pub epoch_backtrack_budget: u64,
    /// Optional total concurrency slot budget (`None` = Auto `1..=4`, ~half of logical CPUs).
    pub threads: Option<usize>,
}

impl Default for IrSolveOptions {
    fn default() -> Self {
        Self {
            engine_mode: EngineMode::HybridCooperative,
            exact_backend: ExactBackend::CoinCbc,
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

    /// Convert these UI options into a validated [`CooperativeConfig`].
    ///
    /// Always satisfies [`CooperativeConfig::validate`]: `heuristic.threads` is left as
    /// `None` so concurrency allocation is driven exclusively by `total_threads`,
    /// `engine_mode`, and `exact_backend`, and `exact_disable_logging` is set to `false`
    /// so the GTK4 dashboard streams live exact-solver console output (CoinCBC / HiGHS),
    /// while [`CooperativeConfig::default`] stays silent for library callers and headless
    /// tests.
    pub fn to_cooperative_config(self, fallback_seed: u64) -> CooperativeConfig {
        let mut heuristic = self.to_heuristic_config(fallback_seed);
        heuristic.threads = None;
        CooperativeConfig {
            engine_mode: self.engine_mode,
            exact_backend: self.exact_backend,
            total_threads: self.threads.map(|n| n.max(1)),
            heuristic,
            exact_disable_logging: false,
            ..CooperativeConfig::default()
        }
    }

    /// Human-readable French summary of how concurrency slots will be distributed across
    /// the heuristic portfolio and the selected exact ILP backend on a machine with
    /// `available_cpus` logical cores.
    pub fn slot_allocation_summary(self, available_cpus: usize) -> String {
        let slots = resolve_engine_slots(
            self.engine_mode,
            self.exact_backend,
            self.threads.map(|n| n.max(1)),
            None,
            None,
            available_cpus,
        );
        format_slot_allocation_summary(self.engine_mode, self.exact_backend, slots)
    }
}

fn engine_mode_to_index(mode: EngineMode) -> u32 {
    match mode {
        EngineMode::HybridCooperative => 0,
        EngineMode::HeuristicOnly => 1,
        EngineMode::ExactOnly => 2,
    }
}

fn index_to_engine_mode(index: u32) -> EngineMode {
    match index {
        1 => EngineMode::HeuristicOnly,
        2 => EngineMode::ExactOnly,
        _ => EngineMode::HybridCooperative,
    }
}

fn exact_backend_to_index(backend: ExactBackend) -> u32 {
    match backend {
        ExactBackend::CoinCbc => 0,
        ExactBackend::Highs => 1,
    }
}

fn index_to_exact_backend(index: u32) -> ExactBackend {
    match index {
        1 => ExactBackend::Highs,
        _ => ExactBackend::CoinCbc,
    }
}

fn format_threads_count(n: usize) -> String {
    if n > 1 {
        format!("{n} fils")
    } else {
        format!("{n} fil")
    }
}

fn format_slot_allocation_summary(
    mode: EngineMode,
    backend: ExactBackend,
    slots: EngineSlotPlan,
) -> String {
    let backend_name = backend.display_name();
    let heur_noun = if slots.heuristic_workers > 1 {
        "fils heuristiques"
    } else {
        "fil heuristique"
    };
    match mode {
        EngineMode::HybridCooperative => format!(
            "{} {heur_noun} + {backend_name} ({})",
            slots.heuristic_workers,
            format_threads_count(slots.exact_threads),
        ),
        EngineMode::HeuristicOnly => format!("{} {heur_noun}", slots.heuristic_workers),
        EngineMode::ExactOnly => format!(
            "{backend_name} ({})",
            format_threads_count(slots.exact_threads),
        ),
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

/// Model-configuration extension slot for the cooperative IR + exact solver.
pub struct Extension {
    options: IrSolveOptions,
    /// Last seed value shown in the deterministic-seed SpinButton so unchecking and
    /// rechecking preserves the user's entry.
    last_seed: u64,
    /// Logical CPU count captured once in `init` for live slot-allocation previews.
    available_cpus: usize,
}

#[derive(Debug)]
pub enum ExtensionInput {
    /// Seed widgets from the parent configuration dialog without emitting `ValueChanged`.
    SetOptions(IrSolveOptions),
    SetEngineModeIndex(u32),
    SetExactBackendIndex(u32),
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
    fn engine_mode_index(&self) -> u32 {
        engine_mode_to_index(self.options.engine_mode)
    }

    fn exact_backend_index(&self) -> u32 {
        exact_backend_to_index(self.options.exact_backend)
    }

    fn uses_heuristic(&self) -> bool {
        self.options.engine_mode != EngineMode::ExactOnly
    }

    fn uses_exact(&self) -> bool {
        self.options.engine_mode != EngineMode::HeuristicOnly
    }

    fn uses_threads(&self) -> bool {
        self.options.engine_mode != EngineMode::ExactOnly
            || self.options.exact_backend == ExactBackend::Highs
    }

    fn slot_allocation_summary(&self) -> String {
        self.options.slot_allocation_summary(self.available_cpus)
    }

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

    /// Pure state transition helper backing [`SimpleComponent::update`].
    ///
    /// Returns `Some(updated_options)` iff a user-initiated edit changed `self.options`.
    /// [`ExtensionInput::SetOptions`] seeds local draft state from the parent dialog and
    /// always returns `None` so modal reloads/cancels never emit feedback notifications.
    fn apply_input(&mut self, msg: ExtensionInput) -> Option<IrSolveOptions> {
        match msg {
            ExtensionInput::SetOptions(options) => {
                if let Some(seed) = options.fixed_seed {
                    self.last_seed = seed.clamp(MIN_SEED, MAX_SEED);
                }
                self.options = options;
                None
            }
            ExtensionInput::SetEngineModeIndex(index) => {
                let new_mode = index_to_engine_mode(index);
                if self.options.engine_mode != new_mode {
                    self.options.engine_mode = new_mode;
                    Some(self.options)
                } else {
                    None
                }
            }
            ExtensionInput::SetExactBackendIndex(index) => {
                let new_backend = index_to_exact_backend(index);
                if self.options.exact_backend != new_backend {
                    self.options.exact_backend = new_backend;
                    Some(self.options)
                } else {
                    None
                }
            }
            ExtensionInput::SetStopMode(mode) => {
                if self.options.stop_mode != mode {
                    self.options.stop_mode = mode;
                    Some(self.options)
                } else {
                    None
                }
            }
            ExtensionInput::SetTimeLimitIndex(index) => {
                let new_limit = index_to_time_limit(index);
                if self.options.time_limit_secs != new_limit {
                    self.options.time_limit_secs = new_limit;
                    Some(self.options)
                } else {
                    None
                }
            }
            ExtensionInput::ToggleFixedSeed(enabled) => {
                let new_seed = enabled.then_some(self.last_seed);
                if self.options.fixed_seed != new_seed {
                    self.options.fixed_seed = new_seed;
                    Some(self.options)
                } else {
                    None
                }
            }
            ExtensionInput::SetFixedSeed(seed) => {
                let clamped = seed.clamp(MIN_SEED, MAX_SEED);
                self.last_seed = clamped;
                if self.options.fixed_seed.is_some() && self.options.fixed_seed != Some(clamped) {
                    self.options.fixed_seed = Some(clamped);
                    Some(self.options)
                } else {
                    None
                }
            }
            ExtensionInput::SetEpochBacktrackBudget(budget) => {
                let clamped = budget.clamp(MIN_EPOCH_BACKTRACK_BUDGET, MAX_EPOCH_BACKTRACK_BUDGET);
                if self.options.epoch_backtrack_budget != clamped {
                    self.options.epoch_backtrack_budget = clamped;
                    Some(self.options)
                } else {
                    None
                }
            }
            ExtensionInput::SetThreadsIndex(index) => {
                let new_threads = index_to_threads(index);
                if self.options.threads != new_threads {
                    self.options.threads = new_threads;
                    Some(self.options)
                } else {
                    None
                }
            }
            ExtensionInput::ResetOptions => {
                let defaults = IrSolveOptions::default();
                self.last_seed = DEFAULT_FIXED_SEED;
                if self.options != defaults {
                    self.options = defaults;
                    Some(self.options)
                } else {
                    None
                }
            }
            ExtensionInput::IgnoreOrRefresh => None,
        }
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
                set_tooltip_text: Some("Options avancées du solveur"),
                #[wrap(Some)]
                set_popover = &gtk::Popover {
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 10,
                        set_margin_top: 12,
                        set_margin_bottom: 12,
                        set_margin_start: 12,
                        set_margin_end: 12,
                        set_width_request: 340,

                        gtk::Label {
                            add_css_class: "heading",
                            set_halign: gtk::Align::Start,
                            set_label: "Options du solveur",
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,
                            set_valign: gtk::Align::Center,

                            gtk::Label {
                                set_label: "Moteur",
                                set_halign: gtk::Align::Start,
                                set_hexpand: true,
                            },

                            #[name(engine_mode_dropdown)]
                            gtk::DropDown::from_strings(ENGINE_MODE_LABELS) {
                                set_valign: gtk::Align::Center,
                                set_tooltip_text: Some(
                                    "Moteur de résolution (hybride coopératif, heuristique seule ou solveur exact seul)",
                                ),
                                #[track(engine_mode_dropdown.selected() != model.engine_mode_index())]
                                #[block_signal(engine_mode_changed)]
                                set_selected: model.engine_mode_index(),
                                connect_selected_notify[sender] => move |dropdown| {
                                    sender.input(ExtensionInput::SetEngineModeIndex(
                                        dropdown.selected(),
                                    ));
                                } @engine_mode_changed,
                            },
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_sensitive: model.uses_exact(),

                            gtk::Label {
                                set_label: "Moteur exact",
                                set_halign: gtk::Align::Start,
                                set_hexpand: true,
                            },

                            #[name(exact_backend_dropdown)]
                            gtk::DropDown::from_strings(EXACT_BACKEND_LABELS) {
                                set_valign: gtk::Align::Center,
                                set_tooltip_text: Some(
                                    "Solveur ILP exact utilisé en mode hybride ou exact seul (CoinCBC en sous-processus ou HiGHS intégré)",
                                ),
                                #[track(exact_backend_dropdown.selected() != model.exact_backend_index())]
                                #[block_signal(exact_backend_changed)]
                                set_selected: model.exact_backend_index(),
                                connect_selected_notify[sender] => move |dropdown| {
                                    sender.input(ExtensionInput::SetExactBackendIndex(
                                        dropdown.selected(),
                                    ));
                                } @exact_backend_changed,
                            },
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 8,
                            set_valign: gtk::Align::Center,
                            #[watch]
                            set_sensitive: model.uses_heuristic(),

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
                            #[watch]
                            set_sensitive: model.uses_heuristic(),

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
                            #[watch]
                            set_sensitive: model.uses_threads(),

                            gtk::Label {
                                set_label: "Threads",
                                set_halign: gtk::Align::Start,
                                set_hexpand: true,
                            },

                            #[name(threads_dropdown)]
                            gtk::DropDown::from_strings(&threads_labels) {
                                set_valign: gtk::Align::Center,
                                set_tooltip_text: Some(
                                    "Budget total de threads (heuristique et/ou solveur exact HiGHS)",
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

                        gtk::Label {
                            add_css_class: "caption",
                            add_css_class: "dimmed",
                            set_halign: gtk::Align::End,
                            set_xalign: 1.0,
                            #[watch]
                            set_label: &model.slot_allocation_summary(),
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
        let cpus = available_cpus();
        let model = Extension {
            options: IrSolveOptions::default(),
            last_seed: DEFAULT_FIXED_SEED,
            available_cpus: cpus,
        };
        let auto_label = auto_threads_label(resolve_auto_total_slots(cpus));
        let threads_labels = [auto_label.as_str(), "1", "2", "4"];

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        if let Some(updated) = self.apply_input(msg) {
            sender
                .output(ExtensionOutput::ValueChanged(updated))
                .unwrap();
        }
    }
}

impl ConfigExtension for Extension {
    type Value = IrSolveOptions;

    const WINDOW_TITLE: &'static str = "Configuration du solveur (IR)";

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
        assert_eq!(opts.engine_mode, EngineMode::HybridCooperative);
        assert_eq!(opts.exact_backend, ExactBackend::CoinCbc);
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
            engine_mode: EngineMode::HybridCooperative,
            exact_backend: ExactBackend::Highs,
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
            engine_mode: EngineMode::HeuristicOnly,
            exact_backend: ExactBackend::CoinCbc,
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
            engine_mode: EngineMode::HybridCooperative,
            exact_backend: ExactBackend::CoinCbc,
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
            engine_mode: EngineMode::ExactOnly,
            exact_backend: ExactBackend::Highs,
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
    fn engine_mode_index_roundtrips() {
        for (idx, expected) in [
            (0, EngineMode::HybridCooperative),
            (1, EngineMode::HeuristicOnly),
            (2, EngineMode::ExactOnly),
        ] {
            assert_eq!(index_to_engine_mode(idx), expected);
            assert_eq!(engine_mode_to_index(expected), idx);
        }
        assert_eq!(index_to_engine_mode(99), EngineMode::HybridCooperative);
    }

    #[test]
    fn exact_backend_index_roundtrips() {
        for (idx, expected) in [(0, ExactBackend::CoinCbc), (1, ExactBackend::Highs)] {
            assert_eq!(index_to_exact_backend(idx), expected);
            assert_eq!(exact_backend_to_index(expected), idx);
        }
        assert_eq!(index_to_exact_backend(99), ExactBackend::CoinCbc);
        assert_eq!(EXACT_BACKEND_LABELS, &["CoinCBC", "HiGHS"]);
    }

    #[test]
    fn to_cooperative_config_covers_all_modes_and_validates() {
        assert!(CooperativeConfig::default().exact_disable_logging);

        for mode in [
            EngineMode::HybridCooperative,
            EngineMode::HeuristicOnly,
            EngineMode::ExactOnly,
        ] {
            for backend in [ExactBackend::CoinCbc, ExactBackend::Highs] {
                for (threads_in, expected_total) in [
                    (None, None),
                    (Some(0), Some(1)),
                    (Some(1), Some(1)),
                    (Some(4), Some(4)),
                ] {
                    let cont = IrSolveOptions {
                        engine_mode: mode,
                        exact_backend: backend,
                        stop_mode: IrSolveStopMode::Continuous,
                        time_limit_secs: Some(30),
                        fixed_seed: Some(42),
                        epoch_backtrack_budget: 256,
                        threads: threads_in,
                    };
                    let cfg = cont.to_cooperative_config(999);
                    assert!(
                        cfg.validate().is_ok(),
                        "mode={mode:?} backend={backend:?} threads={threads_in:?}"
                    );
                    assert_eq!(cfg.engine_mode, mode);
                    assert_eq!(cfg.exact_backend, backend);
                    assert_eq!(cfg.total_threads, expected_total);
                    assert_eq!(cfg.heuristic.threads, None);
                    assert_eq!(cfg.heuristic.seed, 42);
                    assert!(!cfg.heuristic.stop_on_first_solution);
                    assert_eq!(cfg.heuristic.time_limit_ms, Some(30_000));
                    assert_eq!(cfg.heuristic.epoch_backtrack_budget, 256);
                    assert!(!cfg.exact_disable_logging);

                    let first = IrSolveOptions {
                        engine_mode: mode,
                        exact_backend: backend,
                        stop_mode: IrSolveStopMode::FirstSolution,
                        time_limit_secs: Some(60),
                        fixed_seed: None,
                        epoch_backtrack_budget: 0,
                        threads: threads_in,
                    };
                    let first_cfg = first.to_cooperative_config(777);
                    assert!(first_cfg.validate().is_ok());
                    assert_eq!(first_cfg.engine_mode, mode);
                    assert_eq!(first_cfg.exact_backend, backend);
                    assert_eq!(first_cfg.total_threads, expected_total);
                    assert_eq!(first_cfg.heuristic.threads, None);
                    assert_eq!(first_cfg.heuristic.seed, 777);
                    assert!(first_cfg.heuristic.stop_on_first_solution);
                    assert_eq!(first_cfg.heuristic.time_limit_ms, None);
                    assert_eq!(
                        first_cfg.heuristic.epoch_backtrack_budget,
                        MIN_EPOCH_BACKTRACK_BUDGET
                    );
                    assert!(!first_cfg.exact_disable_logging);
                }
            }
        }
    }

    #[test]
    fn sensitivity_predicates_cover_all_mode_and_backend_combinations() {
        let cases = [
            // (mode, backend, uses_heuristic, uses_exact, uses_threads)
            (
                EngineMode::HybridCooperative,
                ExactBackend::CoinCbc,
                true,
                true,
                true,
            ),
            (
                EngineMode::HybridCooperative,
                ExactBackend::Highs,
                true,
                true,
                true,
            ),
            (
                EngineMode::HeuristicOnly,
                ExactBackend::CoinCbc,
                true,
                false,
                true,
            ),
            (
                EngineMode::HeuristicOnly,
                ExactBackend::Highs,
                true,
                false,
                true,
            ),
            (
                EngineMode::ExactOnly,
                ExactBackend::CoinCbc,
                false,
                true,
                false,
            ),
            (
                EngineMode::ExactOnly,
                ExactBackend::Highs,
                false,
                true,
                true,
            ),
        ];

        for (mode, backend, exp_heur, exp_exact, exp_threads) in cases {
            let ext = Extension {
                options: IrSolveOptions {
                    engine_mode: mode,
                    exact_backend: backend,
                    ..IrSolveOptions::default()
                },
                last_seed: DEFAULT_FIXED_SEED,
                available_cpus: 8,
            };
            assert_eq!(
                ext.uses_heuristic(),
                exp_heur,
                "uses_heuristic for ({mode:?}, {backend:?})"
            );
            assert_eq!(
                ext.uses_exact(),
                exp_exact,
                "uses_exact for ({mode:?}, {backend:?})"
            );
            assert_eq!(
                ext.uses_threads(),
                exp_threads,
                "uses_threads for ({mode:?}, {backend:?})"
            );
        }
    }

    #[test]
    fn slot_allocation_summary_formats_singular_plural_and_backends() {
        // Hybrid: 1 worker (singular) vs 3 workers (plural), CoinCBC vs HiGHS.
        let hyb_cbc_1 = IrSolveOptions {
            engine_mode: EngineMode::HybridCooperative,
            exact_backend: ExactBackend::CoinCbc,
            threads: Some(2),
            ..IrSolveOptions::default()
        };
        assert_eq!(
            hyb_cbc_1.slot_allocation_summary(8),
            "1 fil heuristique + CoinCBC (1 fil)"
        );

        let hyb_highs_auto = IrSolveOptions {
            engine_mode: EngineMode::HybridCooperative,
            exact_backend: ExactBackend::Highs,
            threads: None, // Auto on 8 CPUs -> 4 total slots -> 2 heur + 2 HiGHS
            ..IrSolveOptions::default()
        };
        assert_eq!(
            hyb_highs_auto.slot_allocation_summary(8),
            "2 fils heuristiques + HiGHS (2 fils)"
        );

        // HeuristicOnly: singular vs plural.
        let heur_1 = IrSolveOptions {
            engine_mode: EngineMode::HeuristicOnly,
            threads: Some(1),
            ..IrSolveOptions::default()
        };
        assert_eq!(heur_1.slot_allocation_summary(8), "1 fil heuristique");

        let heur_4 = IrSolveOptions {
            engine_mode: EngineMode::HeuristicOnly,
            threads: Some(4),
            ..IrSolveOptions::default()
        };
        assert_eq!(heur_4.slot_allocation_summary(8), "4 fils heuristiques");

        // ExactOnly: CoinCBC always 1 fil; HiGHS scales with threads (1 fil vs 4 fils).
        let exact_cbc = IrSolveOptions {
            engine_mode: EngineMode::ExactOnly,
            exact_backend: ExactBackend::CoinCbc,
            threads: Some(4),
            ..IrSolveOptions::default()
        };
        assert_eq!(exact_cbc.slot_allocation_summary(8), "CoinCBC (1 fil)");

        let exact_highs_1 = IrSolveOptions {
            engine_mode: EngineMode::ExactOnly,
            exact_backend: ExactBackend::Highs,
            threads: Some(1),
            ..IrSolveOptions::default()
        };
        assert_eq!(exact_highs_1.slot_allocation_summary(8), "HiGHS (1 fil)");

        let exact_highs_4 = IrSolveOptions {
            engine_mode: EngineMode::ExactOnly,
            exact_backend: ExactBackend::Highs,
            threads: Some(4),
            ..IrSolveOptions::default()
        };
        assert_eq!(exact_highs_4.slot_allocation_summary(8), "HiGHS (4 fils)");
    }

    #[test]
    fn extension_modal_state_is_transactional_on_reload_and_reset() {
        let committed = IrSolveOptions {
            engine_mode: EngineMode::HybridCooperative,
            exact_backend: ExactBackend::CoinCbc,
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: Some(30),
            fixed_seed: Some(123),
            epoch_backtrack_budget: 256,
            threads: Some(2),
        };

        let mut ext = Extension {
            options: IrSolveOptions::default(),
            last_seed: DEFAULT_FIXED_SEED,
            available_cpus: 8,
        };

        // 1. Seeding from parent dialog updates draft without emitting ValueChanged.
        assert_eq!(ext.apply_input(ExtensionInput::SetOptions(committed)), None);
        assert_eq!(ext.options, committed);
        assert_eq!(ext.last_seed, 123);
        assert_eq!(ext.exact_backend_index(), 0);
        assert_eq!(
            ext.slot_allocation_summary(),
            "1 fil heuristique + CoinCBC (1 fil)"
        );

        // 2. User switches backend to HiGHS -> emits updated draft; same index is a no-op.
        let after_highs = ext
            .apply_input(ExtensionInput::SetExactBackendIndex(1))
            .expect("switching to HiGHS must emit updated options");
        assert_eq!(after_highs.exact_backend, ExactBackend::Highs);
        assert_eq!(
            ext.apply_input(ExtensionInput::SetExactBackendIndex(1)),
            None
        );
        assert_eq!(
            ext.slot_allocation_summary(),
            "1 fil heuristique + HiGHS (1 fil)"
        );

        // 3. User switches to ExactOnly + 4 threads -> draft updates locally.
        let after_mode = ext
            .apply_input(ExtensionInput::SetEngineModeIndex(2))
            .expect("switching to ExactOnly must emit");
        assert_eq!(after_mode.engine_mode, EngineMode::ExactOnly);
        let after_threads = ext
            .apply_input(ExtensionInput::SetThreadsIndex(3))
            .expect("switching to 4 threads must emit");
        assert_eq!(after_threads.threads, Some(4));
        assert_eq!(ext.slot_allocation_summary(), "HiGHS (4 fils)");

        // 4. Parent cancels modal and reloads committed state via SetOptions -> discards draft
        //    silently without emitting ValueChanged.
        assert_eq!(ext.apply_input(ExtensionInput::SetOptions(committed)), None);
        assert_eq!(ext.options, committed);
        assert_eq!(ext.options.exact_backend, ExactBackend::CoinCbc);
        assert_eq!(ext.last_seed, 123);

        // 5. ResetOptions restores defaults (including exact_backend = CoinCbc) and emits once.
        let after_reset = ext
            .apply_input(ExtensionInput::ResetOptions)
            .expect("reset from non-default options must emit defaults");
        assert_eq!(after_reset, IrSolveOptions::default());
        assert_eq!(ext.last_seed, DEFAULT_FIXED_SEED);
        assert_eq!(ext.apply_input(ExtensionInput::ResetOptions), None);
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
