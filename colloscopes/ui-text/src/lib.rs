//! The words the application speaks about its own data.
//!
//! The GUI and the scripting api describe the same entity with the same
//! sentence: a warning's text, a panel title and a `repr` all name a week the
//! way [`rendering::render_week`] does. This crate holds that shared
//! vocabulary — the entity renderers that moved out of `collomatique_ops`
//! (whose warning texts are their first caller) and the load-caveat sentences
//! of [`caveats::caveat_text`], which gtk4's caveat dialog and the python
//! module both render. [`solver::solver_warning_text`],
//! [`solver::exceeds_available_cpus_text`], [`solver::solve_verdict_text`] and
//! [`solver::fixed_pin_violation_text`] do the same for the sentences the
//! solver dialogs and Python API write about a solver's configuration, about
//! how a run ended, and about a pin of the solve configuration a colloscope
//! breaks. [`script`] holds the sentences the command line's script mode writes
//! on stderr about the document it hosts.

pub mod caveats;
pub mod rendering;
pub mod script;
pub mod solver;
