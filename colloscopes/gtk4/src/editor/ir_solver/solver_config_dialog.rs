//! Transactional modal dialog for customizing [`IrSolveOptions`].
//!
//! Strictly adheres to Collomatique's modal interaction contract: every widget edit mutates
//! only the local [`SolverConfigDraft`] state, applied atomically on **Valider** or discarded
//! completely on **Annuler** / `Escape` / window close.

use adw::prelude::{ActionRowExt, PreferencesGroupExt, PreferencesRowExt};
use gtk::prelude::{AdjustmentExt, BoxExt, ButtonExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::factory::FactoryVecDeque;
use relm4::prelude::{DynamicIndex, FactoryComponent};
use relm4::{ComponentParts, ComponentSender, FactorySender, SimpleComponent, adw, gtk};

use collomatique_constraints_colloscopes::{EngineSlotPlan, available_cpus};

use super::config_extension::{
    DEFAULT_FIXED_SEED, DEFAULT_TIME_LIMIT_SECS, MAX_SEED, MAX_THREADS, MAX_TIME_LIMIT_SECS,
    MIN_SEED, MIN_TIME_LIMIT_SECS,
};
use super::{IrSolveOptions, IrSolveStopMode, SolverConfigWarning, ThreadAllocation};

/// Human-readable French description of the recommended automatic thread allocation for a
/// machine with `available_cpus` logical threads and the given `stop_mode`.
pub(crate) fn format_parallelism_description(
    stop_mode: IrSolveStopMode,
    available_cpus: usize,
) -> String {
    let cpus = available_cpus.max(1);
    let auto_options = IrSolveOptions {
        thread_allocation: ThreadAllocation::Auto,
        stop_mode,
        time_limit_secs: None,
        fixed_seed: None,
    };
    let slots = auto_options.resolve_slots(cpus);
    let cpu_noun = if cpus > 1 {
        "fils logiques"
    } else {
        "fil logique"
    };
    let heur_noun = if slots.heuristic_workers > 1 {
        "fils heuristiques"
    } else {
        "fil heuristique"
    };
    match stop_mode {
        IrSolveStopMode::FirstSolution => format!(
            "Répartition recommandée pour cet ordinateur : {} {heur_noun} ({} sur {cpus} {cpu_noun})",
            slots.heuristic_workers, slots.heuristic_workers,
        ),
        IrSolveStopMode::Continuous => {
            let highs_noun = if slots.exact_threads > 1 {
                "fils HiGHS"
            } else {
                "fil HiGHS"
            };
            let total = slots.heuristic_workers + slots.exact_threads;
            format!(
                "Répartition recommandée pour cet ordinateur : {} {heur_noun} + {} {highs_noun} ({total} sur {cpus} {cpu_noun})",
                slots.heuristic_workers, slots.exact_threads,
            )
        }
    }
}

/// Pure, headless-testable draft state backing [`Dialog`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SolverConfigDraft {
    available_cpus: usize,
    auto_allocation: bool,
    manual_heuristic_threads: usize,
    manual_highs_threads: usize,
    has_memorized_manual: bool,
    stop_mode: IrSolveStopMode,
    time_limit_enabled: bool,
    time_limit_secs: u64,
    seed_enabled: bool,
    fixed_seed: u64,
}

impl SolverConfigDraft {
    /// Build a new draft initialized to [`IrSolveOptions::complete_optimization`] on a
    /// machine with `available_cpus` logical threads (clamped defensively to `>= 1`).
    pub(crate) fn new(available_cpus: usize) -> Self {
        let mut draft = Self {
            available_cpus: available_cpus.max(1),
            auto_allocation: true,
            manual_heuristic_threads: 1,
            manual_highs_threads: 1,
            has_memorized_manual: false,
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_enabled: false,
            time_limit_secs: DEFAULT_TIME_LIMIT_SECS,
            seed_enabled: false,
            fixed_seed: DEFAULT_FIXED_SEED,
        };
        draft.load(IrSolveOptions::complete_optimization());
        draft
    }

    fn current_auto_slots(&self) -> EngineSlotPlan {
        IrSolveOptions {
            thread_allocation: ThreadAllocation::Auto,
            stop_mode: self.stop_mode,
            time_limit_secs: None,
            fixed_seed: None,
        }
        .resolve_slots(self.available_cpus)
    }

    /// Replace the entire draft state from `options` (called when opening the modal or
    /// resetting to defaults).
    pub(crate) fn load(&mut self, options: IrSolveOptions) {
        self.stop_mode = options.stop_mode;
        match options.thread_allocation {
            ThreadAllocation::Auto => {
                self.auto_allocation = true;
                let slots = self.current_auto_slots();
                self.manual_heuristic_threads = slots.heuristic_workers.min(MAX_THREADS);
                self.manual_highs_threads = slots.exact_threads.min(MAX_THREADS);
                self.has_memorized_manual = false;
            }
            ThreadAllocation::Manual {
                heuristic_threads,
                highs_threads,
            } => {
                self.auto_allocation = false;
                self.manual_heuristic_threads = heuristic_threads.min(MAX_THREADS);
                self.manual_highs_threads = highs_threads.min(MAX_THREADS);
                self.has_memorized_manual = true;
            }
        }
        match options.time_limit_secs {
            Some(secs) => {
                self.time_limit_enabled = true;
                self.time_limit_secs = secs.clamp(MIN_TIME_LIMIT_SECS, MAX_TIME_LIMIT_SECS);
            }
            None => {
                self.time_limit_enabled = false;
                self.time_limit_secs = DEFAULT_TIME_LIMIT_SECS;
            }
        }
        match options.fixed_seed {
            Some(seed) => {
                self.seed_enabled = true;
                self.fixed_seed = seed.clamp(MIN_SEED, MAX_SEED);
            }
            None => {
                self.seed_enabled = false;
                self.fixed_seed = DEFAULT_FIXED_SEED;
            }
        }
    }

    /// Reconstruct the [`IrSolveOptions`] corresponding to the current draft state.
    pub(crate) fn options(&self) -> IrSolveOptions {
        let thread_allocation = if self.auto_allocation {
            ThreadAllocation::Auto
        } else {
            ThreadAllocation::Manual {
                heuristic_threads: self.manual_heuristic_threads,
                highs_threads: self.manual_highs_threads,
            }
        };
        IrSolveOptions {
            thread_allocation,
            stop_mode: self.stop_mode,
            time_limit_secs: self.time_limit_enabled.then_some(self.time_limit_secs),
            fixed_seed: self.seed_enabled.then_some(self.fixed_seed),
        }
    }

    pub(crate) fn auto_allocation(&self) -> bool {
        self.auto_allocation
    }

    pub(crate) fn stop_on_first_solution(&self) -> bool {
        matches!(self.stop_mode, IrSolveStopMode::FirstSolution)
    }

    pub(crate) fn time_limit_enabled(&self) -> bool {
        self.time_limit_enabled
    }

    pub(crate) fn time_limit_secs(&self) -> u64 {
        self.time_limit_secs
    }

    pub(crate) fn seed_enabled(&self) -> bool {
        self.seed_enabled
    }

    pub(crate) fn fixed_seed(&self) -> u64 {
        self.fixed_seed
    }

    /// Number of heuristic threads shown in the spin row (live auto slot count while
    /// automatic allocation is enabled, manual setting otherwise).
    pub(crate) fn displayed_heuristic_threads(&self) -> usize {
        if self.auto_allocation {
            self.current_auto_slots().heuristic_workers
        } else {
            self.manual_heuristic_threads
        }
    }

    /// Number of HiGHS threads shown in the spin row (live auto slot count while
    /// automatic allocation is enabled, manual setting otherwise).
    pub(crate) fn displayed_highs_threads(&self) -> usize {
        if self.auto_allocation {
            self.current_auto_slots().exact_threads
        } else {
            self.manual_highs_threads
        }
    }

    /// Toggle automatic vs manual thread allocation.
    ///
    /// On the first transition `true -> false`, pre-fills the manual counters from the
    /// currently resolved auto slots. Subsequent `false -> true -> false` cycles preserve
    /// and restore the memorized manual counts.
    pub(crate) fn set_auto_allocation(&mut self, auto: bool) -> bool {
        if self.auto_allocation == auto {
            return false;
        }
        if !auto && !self.has_memorized_manual {
            let slots = self.current_auto_slots();
            self.manual_heuristic_threads = slots.heuristic_workers.min(MAX_THREADS);
            self.manual_highs_threads = slots.exact_threads.min(MAX_THREADS);
            self.has_memorized_manual = true;
        }
        self.auto_allocation = auto;
        true
    }

    /// Update the manual heuristic thread count (clamped to `0..=MAX_THREADS`).
    ///
    /// Returns `false` without mutating memorized manual counts while `auto_allocation` is
    /// enabled.
    pub(crate) fn set_manual_heuristic_threads(&mut self, threads: usize) -> bool {
        if self.auto_allocation {
            return false;
        }
        let clamped = threads.min(MAX_THREADS);
        self.has_memorized_manual = true;
        if self.manual_heuristic_threads == clamped {
            return false;
        }
        self.manual_heuristic_threads = clamped;
        true
    }

    /// Update the manual HiGHS thread count (clamped to `0..=MAX_THREADS`).
    ///
    /// Returns `false` without mutating memorized manual counts while `auto_allocation` is
    /// enabled.
    pub(crate) fn set_manual_highs_threads(&mut self, threads: usize) -> bool {
        if self.auto_allocation {
            return false;
        }
        let clamped = threads.min(MAX_THREADS);
        self.has_memorized_manual = true;
        if self.manual_highs_threads == clamped {
            return false;
        }
        self.manual_highs_threads = clamped;
        true
    }

    pub(crate) fn set_stop_on_first_solution(&mut self, enabled: bool) -> bool {
        let new_mode = if enabled {
            IrSolveStopMode::FirstSolution
        } else {
            IrSolveStopMode::Continuous
        };
        if self.stop_mode == new_mode {
            return false;
        }
        self.stop_mode = new_mode;
        true
    }

    pub(crate) fn set_time_limit_enabled(&mut self, enabled: bool) -> bool {
        if self.time_limit_enabled == enabled {
            return false;
        }
        self.time_limit_enabled = enabled;
        true
    }

    pub(crate) fn set_time_limit_secs(&mut self, secs: u64) -> bool {
        let clamped = secs.clamp(MIN_TIME_LIMIT_SECS, MAX_TIME_LIMIT_SECS);
        if self.time_limit_secs == clamped {
            return false;
        }
        self.time_limit_secs = clamped;
        true
    }

    pub(crate) fn set_seed_enabled(&mut self, enabled: bool) -> bool {
        if self.seed_enabled == enabled {
            return false;
        }
        self.seed_enabled = enabled;
        true
    }

    pub(crate) fn set_fixed_seed(&mut self, seed: u64) -> bool {
        let clamped = seed.clamp(MIN_SEED, MAX_SEED);
        if self.fixed_seed == clamped {
            return false;
        }
        self.fixed_seed = clamped;
        true
    }

    /// Reset the local draft back to [`IrSolveOptions::complete_optimization`].
    pub(crate) fn reset_defaults(&mut self) {
        self.load(IrSolveOptions::complete_optimization());
    }

    /// Compute live configuration warnings for the current draft state.
    pub(crate) fn warnings(&self) -> Vec<SolverConfigWarning> {
        self.options().warnings(self.available_cpus)
    }

    /// Dynamic description displayed under the **Parallélisme** group header.
    pub(crate) fn parallelism_description(&self) -> String {
        format_parallelism_description(self.stop_mode, self.available_cpus)
    }
}

/// Transactional modal dialog editing a draft [`IrSolveOptions`].
pub struct Dialog {
    hidden: bool,
    move_front: bool,
    reset_scroll: bool,
    draft: SolverConfigDraft,
    warnings: FactoryVecDeque<WarningItem>,
}

#[derive(Debug)]
pub enum DialogInput {
    /// Open the modal seeded with `options`.
    Show(IrSolveOptions),
    Cancel,
    Accept,
    ResetDefaults,
    SetAutoAllocation(bool),
    SetManualHeuristicThreads(usize),
    SetManualHighsThreads(usize),
    SetStopOnFirstSolution(bool),
    SetTimeLimitEnabled(bool),
    SetTimeLimitSecs(u64),
    SetSeedEnabled(bool),
    SetFixedSeed(u64),
}

#[derive(Debug)]
pub enum DialogOutput {
    Accepted(IrSolveOptions),
    Cancelled,
    /// The dialog just closed: bring the parent configuration window back to the front.
    PresentParent,
}

impl Dialog {
    fn sync_warnings(&mut self) {
        let mut guard = self.warnings.guard();
        guard.clear();
        for warning in self.draft.warnings() {
            guard.push_back(warning);
        }
    }

    fn has_warnings(&self) -> bool {
        !self.warnings.is_empty()
    }
}

#[relm4::component(pub)]
impl SimpleComponent for Dialog {
    type Init = ();

    type Input = DialogInput;
    type Output = DialogOutput;

    view! {
        #[root]
        root_window = adw::Window {
            set_modal: true,
            set_resizable: true,
            #[watch]
            set_visible: !model.hidden,
            set_title: Some("Configuration du solveur"),
            set_default_size: (520, 560),
            connect_close_request[sender] => move |_| {
                sender.input(DialogInput::Cancel);
                gtk::glib::Propagation::Stop
            },
            add_controller = gtk::EventControllerKey {
                connect_key_pressed[sender] => move |_, key, _, _| {
                    if key == gtk::gdk::Key::Escape {
                        sender.input(DialogInput::Cancel);
                        gtk::glib::Propagation::Stop
                    } else {
                        gtk::glib::Propagation::Proceed
                    }
                }
            },
            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        set_title: "Configuration du solveur",
                    },
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => DialogInput::Cancel,
                    },
                    pack_start = &gtk::Button {
                        set_icon_name: "view-refresh-symbolic",
                        add_css_class: "flat",
                        set_tooltip_text: Some("Réinitialiser par défaut"),
                        #[watch]
                        set_sensitive: !model.draft.options().is_complete_optimization(),
                        connect_clicked => DialogInput::ResetDefaults,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Valider",
                        add_css_class: "suggested-action",
                        #[watch]
                        set_sensitive: model.draft.options().is_valid(),
                        connect_clicked => DialogInput::Accept,
                    },
                },
                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_hexpand: true,
                    set_vexpand: true,
                    set_spacing: 0,
                    set_orientation: gtk::Orientation::Vertical,
                    #[name(scrolled_window)]
                    gtk::ScrolledWindow {
                        set_hexpand: true,
                        set_vexpand: true,
                        set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),
                        gtk::Box {
                            set_hexpand: true,
                            set_margin_top: 16,
                            set_margin_bottom: 20,
                            set_margin_start: 16,
                            set_margin_end: 16,
                            set_spacing: 18,
                            set_orientation: gtk::Orientation::Vertical,

                            adw::PreferencesGroup {
                                set_title: "Parallélisme",
                                #[watch]
                                set_description: Some(&model.draft.parallelism_description()),
                                set_hexpand: true,

                                #[name(auto_switch)]
                                adw::SwitchRow {
                                    set_hexpand: true,
                                    set_use_markup: false,
                                    set_title: "Répartition automatique",
                                    #[track(auto_switch.is_active() != model.draft.auto_allocation())]
                                    #[block_signal(auto_switch_changed)]
                                    set_active: model.draft.auto_allocation(),
                                    connect_active_notify[sender] => move |row| {
                                        sender.input(DialogInput::SetAutoAllocation(row.is_active()));
                                    } @auto_switch_changed,
                                },

                                #[name(heuristic_spin)]
                                adw::SpinRow {
                                    set_hexpand: true,
                                    set_use_markup: false,
                                    set_title: "Fils heuristiques (IR)",
                                    #[watch]
                                    set_sensitive: !model.draft.auto_allocation(),
                                    #[wrap(Some)]
                                    set_adjustment = &gtk::Adjustment {
                                        set_lower: 0.0,
                                        set_upper: MAX_THREADS as f64,
                                        set_step_increment: 1.0,
                                        set_page_increment: 4.0,
                                    },
                                    set_digits: 0,
                                    set_wrap: false,
                                    set_snap_to_ticks: true,
                                    set_numeric: true,
                                    #[track(
                                        heuristic_spin.value().round().max(0.0) as usize
                                            != model.draft.displayed_heuristic_threads()
                                    )]
                                    #[block_signal(heuristic_spin_changed)]
                                    set_value: model.draft.displayed_heuristic_threads() as f64,
                                    connect_value_notify[sender] => move |row| {
                                        sender.input(DialogInput::SetManualHeuristicThreads(
                                            row.value().round().max(0.0) as usize,
                                        ));
                                    } @heuristic_spin_changed,
                                },

                                #[name(highs_spin)]
                                adw::SpinRow {
                                    set_hexpand: true,
                                    set_use_markup: false,
                                    set_title: "Fils solveur exact (HiGHS)",
                                    set_subtitle: "0 désactive le solveur exact (pas de borne duale ni preuve d'optimalité)",
                                    #[watch]
                                    set_sensitive: !model.draft.auto_allocation(),
                                    #[wrap(Some)]
                                    set_adjustment = &gtk::Adjustment {
                                        set_lower: 0.0,
                                        set_upper: MAX_THREADS as f64,
                                        set_step_increment: 1.0,
                                        set_page_increment: 4.0,
                                    },
                                    set_digits: 0,
                                    set_wrap: false,
                                    set_snap_to_ticks: true,
                                    set_numeric: true,
                                    #[track(
                                        highs_spin.value().round().max(0.0) as usize
                                            != model.draft.displayed_highs_threads()
                                    )]
                                    #[block_signal(highs_spin_changed)]
                                    set_value: model.draft.displayed_highs_threads() as f64,
                                    connect_value_notify[sender] => move |row| {
                                        sender.input(DialogInput::SetManualHighsThreads(
                                            row.value().round().max(0.0) as usize,
                                        ));
                                    } @highs_spin_changed,
                                },
                            },

                            adw::PreferencesGroup {
                                set_title: "Critères d'arrêt",
                                set_hexpand: true,

                                #[name(first_solution_switch)]
                                adw::SwitchRow {
                                    set_hexpand: true,
                                    set_use_markup: false,
                                    set_title: "S'arrêter à la première solution",
                                    set_subtitle: "S'arrête dès qu'un premier colloscope valide est trouvé",
                                    #[track(
                                        first_solution_switch.is_active()
                                            != model.draft.stop_on_first_solution()
                                    )]
                                    #[block_signal(first_solution_changed)]
                                    set_active: model.draft.stop_on_first_solution(),
                                    connect_active_notify[sender] => move |row| {
                                        sender.input(DialogInput::SetStopOnFirstSolution(
                                            row.is_active(),
                                        ));
                                    } @first_solution_changed,
                                },

                                #[name(time_limit_switch)]
                                adw::SwitchRow {
                                    set_hexpand: true,
                                    set_use_markup: false,
                                    set_title: "Limite de temps",
                                    #[track(
                                        time_limit_switch.is_active()
                                            != model.draft.time_limit_enabled()
                                    )]
                                    #[block_signal(time_limit_switch_changed)]
                                    set_active: model.draft.time_limit_enabled(),
                                    connect_active_notify[sender] => move |row| {
                                        sender.input(DialogInput::SetTimeLimitEnabled(
                                            row.is_active(),
                                        ));
                                    } @time_limit_switch_changed,
                                },

                                #[name(time_limit_spin)]
                                adw::SpinRow {
                                    set_hexpand: true,
                                    set_use_markup: false,
                                    set_title: "Durée maximale (secondes)",
                                    #[watch]
                                    set_sensitive: model.draft.time_limit_enabled(),
                                    #[wrap(Some)]
                                    set_adjustment = &gtk::Adjustment {
                                        set_lower: MIN_TIME_LIMIT_SECS as f64,
                                        set_upper: MAX_TIME_LIMIT_SECS as f64,
                                        set_step_increment: 10.0,
                                        set_page_increment: 60.0,
                                    },
                                    set_digits: 0,
                                    set_wrap: false,
                                    set_snap_to_ticks: false,
                                    set_numeric: true,
                                    #[track(
                                        time_limit_spin
                                            .value()
                                            .round()
                                            .max(MIN_TIME_LIMIT_SECS as f64) as u64
                                            != model.draft.time_limit_secs()
                                    )]
                                    #[block_signal(time_limit_spin_changed)]
                                    set_value: model.draft.time_limit_secs() as f64,
                                    connect_value_notify[sender] => move |row| {
                                        sender.input(DialogInput::SetTimeLimitSecs(
                                            row.value()
                                                .round()
                                                .max(MIN_TIME_LIMIT_SECS as f64)
                                                as u64,
                                        ));
                                    } @time_limit_spin_changed,
                                },
                            },

                            adw::PreferencesGroup {
                                set_title: "Paramètres avancés",
                                set_hexpand: true,

                                #[name(seed_switch)]
                                adw::SwitchRow {
                                    set_hexpand: true,
                                    set_use_markup: false,
                                    set_title: "Graine déterministe",
                                    set_subtitle: "Permet de reproduire exactement la même recherche heuristique",
                                    #[watch]
                                    set_sensitive: model.draft.options().uses_heuristic()
                                        || model.draft.seed_enabled(),
                                    #[track(seed_switch.is_active() != model.draft.seed_enabled())]
                                    #[block_signal(seed_switch_changed)]
                                    set_active: model.draft.seed_enabled(),
                                    connect_active_notify[sender] => move |row| {
                                        sender.input(DialogInput::SetSeedEnabled(row.is_active()));
                                    } @seed_switch_changed,
                                },

                                #[name(seed_spin)]
                                adw::SpinRow {
                                    set_hexpand: true,
                                    set_use_markup: false,
                                    set_title: "Graine",
                                    #[watch]
                                    set_sensitive: model.draft.options().uses_heuristic()
                                        && model.draft.seed_enabled(),
                                    #[wrap(Some)]
                                    set_adjustment = &gtk::Adjustment {
                                        set_lower: MIN_SEED as f64,
                                        set_upper: MAX_SEED as f64,
                                        set_step_increment: 1.0,
                                        set_page_increment: 100.0,
                                    },
                                    set_digits: 0,
                                    set_wrap: false,
                                    set_snap_to_ticks: true,
                                    set_numeric: true,
                                    #[track(
                                        seed_spin.value().round().max(MIN_SEED as f64) as u64
                                            != model.draft.fixed_seed()
                                    )]
                                    #[block_signal(seed_spin_changed)]
                                    set_value: model.draft.fixed_seed() as f64,
                                    connect_value_notify[sender] => move |row| {
                                        sender.input(DialogInput::SetFixedSeed(
                                            row.value().round().max(MIN_SEED as f64) as u64,
                                        ));
                                    } @seed_spin_changed,
                                },
                            },
                        },
                    },

                    gtk::Separator {
                        set_orientation: gtk::Orientation::Horizontal,
                        #[watch]
                        set_visible: model.has_warnings(),
                    },
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_hexpand: true,
                        set_spacing: 8,
                        set_margin_top: 12,
                        set_margin_bottom: 12,
                        set_margin_start: 16,
                        set_margin_end: 16,
                        #[watch]
                        set_visible: model.has_warnings(),
                        gtk::Label {
                            set_halign: gtk::Align::Start,
                            set_label: "Avertissements",
                            add_css_class: "heading",
                        },
                        gtk::ScrolledWindow {
                            set_propagate_natural_height: true,
                            set_max_content_height: 150,
                            set_vexpand: false,
                            set_hscrollbar_policy: gtk::PolicyType::Never,
                            set_vscrollbar_policy: gtk::PolicyType::Automatic,
                            #[local_ref]
                            warnings_listbox -> gtk::ListBox {
                                set_hexpand: true,
                                add_css_class: "boxed-list",
                                set_selection_mode: gtk::SelectionMode::None,
                            },
                        },
                    },
                },
            },
        }
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let model = Dialog {
            hidden: true,
            move_front: false,
            reset_scroll: false,
            draft: SolverConfigDraft::new(available_cpus()),
            warnings: FactoryVecDeque::builder()
                .launch(gtk::ListBox::default())
                .detach(),
        };

        let warnings_listbox = model.warnings.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        self.reset_scroll = false;

        match msg {
            DialogInput::Show(options) => {
                self.hidden = false;
                self.move_front = true;
                self.reset_scroll = true;
                self.draft.load(options);
                self.sync_warnings();
            }
            DialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    sender.output(DialogOutput::Cancelled).unwrap();
                }
            }
            DialogInput::Accept => {
                if !self.hidden && self.draft.options().is_valid() {
                    self.hidden = true;
                    let options = self.draft.options();
                    sender.output(DialogOutput::PresentParent).unwrap();
                    sender.output(DialogOutput::Accepted(options)).unwrap();
                }
            }
            DialogInput::ResetDefaults => {
                self.draft.reset_defaults();
                self.sync_warnings();
            }
            DialogInput::SetAutoAllocation(auto) => {
                if self.draft.set_auto_allocation(auto) {
                    self.sync_warnings();
                }
            }
            DialogInput::SetManualHeuristicThreads(threads) => {
                if self.draft.set_manual_heuristic_threads(threads) {
                    self.sync_warnings();
                }
            }
            DialogInput::SetManualHighsThreads(threads) => {
                if self.draft.set_manual_highs_threads(threads) {
                    self.sync_warnings();
                }
            }
            DialogInput::SetStopOnFirstSolution(enabled) => {
                if self.draft.set_stop_on_first_solution(enabled) {
                    self.sync_warnings();
                }
            }
            DialogInput::SetTimeLimitEnabled(enabled) => {
                if self.draft.set_time_limit_enabled(enabled) {
                    self.sync_warnings();
                }
            }
            DialogInput::SetTimeLimitSecs(secs) => {
                if self.draft.set_time_limit_secs(secs) {
                    self.sync_warnings();
                }
            }
            DialogInput::SetSeedEnabled(enabled) => {
                if self.draft.set_seed_enabled(enabled) {
                    self.sync_warnings();
                }
            }
            DialogInput::SetFixedSeed(seed) => {
                if self.draft.set_fixed_seed(seed) {
                    self.sync_warnings();
                }
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
        if self.reset_scroll {
            let adj = widgets.scrolled_window.vadjustment();
            adj.set_value(0.0);
        }
    }
}

#[derive(Debug)]
struct WarningItem {
    is_blocking: bool,
    message: String,
}

#[relm4::factory]
impl FactoryComponent for WarningItem {
    type Init = SolverConfigWarning;
    type Input = ();
    type Output = ();
    type CommandOutput = ();
    type ParentWidget = gtk::ListBox;

    view! {
        #[root]
        gtk::Box {
            set_margin_top: 8,
            set_margin_bottom: 8,
            set_margin_start: 12,
            set_margin_end: 12,
            set_spacing: 8,
            set_orientation: gtk::Orientation::Horizontal,
            add_css_class: if self.is_blocking { "error" } else { "warning" },
            gtk::Image {
                set_icon_name: Some(if self.is_blocking {
                    "dialog-error-symbolic"
                } else {
                    "dialog-warning-symbolic"
                }),
                set_valign: gtk::Align::Start,
                set_margin_top: 2,
            },
            gtk::Label {
                set_halign: gtk::Align::Start,
                set_xalign: 0.0,
                set_wrap: true,
                set_use_markup: false,
                set_label: &self.message,
            },
        },
    }

    fn init_model(
        warning: Self::Init,
        _index: &DynamicIndex,
        _sender: FactorySender<Self>,
    ) -> Self {
        Self {
            is_blocking: warning.is_blocking(),
            message: warning.message(),
        }
    }

    fn update(&mut self, _msg: Self::Input, _sender: FactorySender<Self>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_loads_complete_optimization_and_prefills_auto_slots_on_first_manual_switch() {
        let mut draft = SolverConfigDraft::new(12);
        assert!(draft.auto_allocation());
        assert_eq!(draft.options(), IrSolveOptions::complete_optimization());
        assert_eq!(draft.displayed_heuristic_threads(), 2);
        assert_eq!(draft.displayed_highs_threads(), 4);
        assert!(draft.warnings().is_empty());

        // Switching off automatic allocation for the first time pre-fills from resolved auto slots.
        assert!(draft.set_auto_allocation(false));
        assert!(!draft.auto_allocation());
        assert_eq!(draft.displayed_heuristic_threads(), 2);
        assert_eq!(draft.displayed_highs_threads(), 4);
        assert_eq!(
            draft.options().thread_allocation,
            ThreadAllocation::Manual {
                heuristic_threads: 2,
                highs_threads: 4,
            }
        );

        // User edits manual values, toggles Auto back on, then off again: memorized values return.
        assert!(draft.set_manual_heuristic_threads(3));
        assert!(draft.set_manual_highs_threads(5));
        assert!(draft.set_auto_allocation(true));
        assert_eq!(draft.displayed_heuristic_threads(), 2);
        assert_eq!(draft.displayed_highs_threads(), 4);
        assert_eq!(draft.options().thread_allocation, ThreadAllocation::Auto);

        assert!(draft.set_auto_allocation(false));
        assert_eq!(draft.displayed_heuristic_threads(), 3);
        assert_eq!(draft.displayed_highs_threads(), 5);
        assert_eq!(
            draft.options().thread_allocation,
            ThreadAllocation::Manual {
                heuristic_threads: 3,
                highs_threads: 5,
            }
        );
    }

    #[test]
    fn draft_ignores_manual_spin_updates_while_auto_is_active() {
        let mut draft = SolverConfigDraft::new(12);
        assert!(draft.set_auto_allocation(false));
        assert!(draft.set_manual_heuristic_threads(3));
        assert!(draft.set_manual_highs_threads(2));

        assert!(draft.set_auto_allocation(true));
        assert!(!draft.set_manual_heuristic_threads(1));
        assert!(!draft.set_manual_highs_threads(0));

        // Returning to manual restores the memorized values untouched.
        assert!(draft.set_auto_allocation(false));
        assert_eq!(draft.displayed_heuristic_threads(), 3);
        assert_eq!(draft.displayed_highs_threads(), 2);
    }

    #[test]
    fn draft_auto_first_solution_displays_one_heuristic_and_zero_highs() {
        let mut draft = SolverConfigDraft::new(12);
        assert!(draft.set_stop_on_first_solution(true));
        assert!(draft.auto_allocation());
        assert_eq!(draft.displayed_heuristic_threads(), 1);
        assert_eq!(draft.displayed_highs_threads(), 0);
        assert!(draft.warnings().is_empty());

        // Switching off auto pre-fills 1 heuristic + 0 HiGHS (matching SimpleSearch).
        assert!(draft.set_auto_allocation(false));
        assert_eq!(draft.options(), IrSolveOptions::simple_search());
    }

    #[test]
    fn draft_preserves_time_limit_and_seed_across_in_session_toggles_and_clamps_bounds() {
        let mut draft = SolverConfigDraft::new(8);
        assert!(!draft.time_limit_enabled());
        assert_eq!(draft.time_limit_secs(), DEFAULT_TIME_LIMIT_SECS);
        assert!(!draft.seed_enabled());
        assert_eq!(draft.fixed_seed(), DEFAULT_FIXED_SEED);

        assert!(draft.set_time_limit_enabled(true));
        assert!(draft.set_time_limit_secs(120));
        assert_eq!(draft.options().time_limit_secs, Some(120));
        assert!(draft.set_time_limit_secs(0));
        assert_eq!(draft.time_limit_secs(), MIN_TIME_LIMIT_SECS);
        assert!(draft.set_time_limit_secs(MAX_TIME_LIMIT_SECS + 500));
        assert_eq!(draft.time_limit_secs(), MAX_TIME_LIMIT_SECS);
        assert!(draft.set_time_limit_enabled(false));
        assert_eq!(draft.options().time_limit_secs, None);
        assert!(draft.set_time_limit_enabled(true));
        assert_eq!(draft.options().time_limit_secs, Some(MAX_TIME_LIMIT_SECS));

        assert!(draft.set_seed_enabled(true));
        assert!(draft.set_fixed_seed(0));
        assert_eq!(draft.fixed_seed(), MIN_SEED);
        assert!(draft.set_fixed_seed(MAX_SEED + 10));
        assert_eq!(draft.fixed_seed(), MAX_SEED);
        assert!(draft.set_fixed_seed(1337));
        assert!(draft.set_seed_enabled(false));
        assert_eq!(draft.options().fixed_seed, None);
        assert!(draft.set_seed_enabled(true));
        assert_eq!(draft.options().fixed_seed, Some(1337));

        // Thread counts clamp to MAX_THREADS.
        assert!(draft.set_auto_allocation(false));
        assert!(draft.set_manual_heuristic_threads(MAX_THREADS + 20));
        assert!(draft.set_manual_highs_threads(MAX_THREADS + 5));
        assert_eq!(draft.displayed_heuristic_threads(), MAX_THREADS);
        assert_eq!(draft.displayed_highs_threads(), MAX_THREADS);
    }

    #[test]
    fn draft_transactional_reload_and_reset_defaults_discard_uncommitted_edits() {
        let committed = IrSolveOptions {
            thread_allocation: ThreadAllocation::Manual {
                heuristic_threads: 2,
                highs_threads: 3,
            },
            stop_mode: IrSolveStopMode::Continuous,
            time_limit_secs: Some(90),
            fixed_seed: Some(77),
        };
        let mut draft = SolverConfigDraft::new(8);
        draft.load(committed);
        assert_eq!(draft.options(), committed);

        // User makes local edits including an invalid 0+0 state...
        assert!(draft.set_manual_heuristic_threads(0));
        assert!(draft.set_manual_highs_threads(0));
        assert!(draft.set_stop_on_first_solution(true));
        assert!(!draft.options().is_valid());
        assert!(draft.warnings().iter().any(|w| w.is_blocking()));

        // ...then cancels and re-opens with `committed`: all edits are gone.
        draft.load(committed);
        assert_eq!(draft.options(), committed);
        assert!(draft.options().is_valid());
        assert!(draft.warnings().is_empty());

        // Reset defaults restores complete_optimization().
        draft.reset_defaults();
        assert_eq!(draft.options(), IrSolveOptions::complete_optimization());
        assert!(draft.auto_allocation());
        assert_eq!(draft.time_limit_secs(), DEFAULT_TIME_LIMIT_SECS);
        assert_eq!(draft.fixed_seed(), DEFAULT_FIXED_SEED);
    }

    #[test]
    fn draft_warnings_surface_exact_only_seed_and_cpu_oversubscription() {
        let mut draft = SolverConfigDraft::new(4);
        assert!(draft.set_auto_allocation(false));
        assert!(draft.set_manual_heuristic_threads(0));
        assert!(draft.set_manual_highs_threads(6));
        assert!(draft.set_stop_on_first_solution(true));
        assert!(draft.set_seed_enabled(true));

        let warnings = draft.warnings();
        assert!(warnings.contains(&SolverConfigWarning::FirstSolutionWithExactOnly));
        assert!(warnings.contains(&SolverConfigWarning::SeedIgnoredWithoutHeuristic));
        assert!(
            warnings.contains(&SolverConfigWarning::ExceedsAvailableCpus {
                requested: 6,
                available: 4,
            })
        );
        assert!(draft.options().is_valid());
        assert!(!warnings.iter().any(|w| w.is_blocking()));
    }

    #[test]
    fn parallelism_description_formats_continuous_and_first_solution() {
        let cont = format_parallelism_description(IrSolveStopMode::Continuous, 12);
        assert_eq!(
            cont,
            "Répartition recommandée pour cet ordinateur : 2 fils heuristiques + 4 fils HiGHS (6 sur 12 fils logiques)"
        );
        assert!(!cont.contains("CoinCBC"));

        let first = format_parallelism_description(IrSolveStopMode::FirstSolution, 12);
        assert_eq!(
            first,
            "Répartition recommandée pour cet ordinateur : 1 fil heuristique (1 sur 12 fils logiques)"
        );

        let single_cpu = format_parallelism_description(IrSolveStopMode::Continuous, 0);
        assert_eq!(
            single_cpu,
            "Répartition recommandée pour cet ordinateur : 1 fil heuristique + 1 fil HiGHS (2 sur 1 fil logique)"
        );
    }
}
