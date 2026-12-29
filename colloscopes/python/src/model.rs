//! The built ILP model of a colloscope
//!
//! What `doc.build_colloscope_model(config)` hands back: the problem the
//! solver would attack, built once and then used — written out as an MPS file,
//! or solved.
//!
//! It is **opaque**. A script can hold it, pass it back to a method and print
//! it, and that is all: no variables, no constraints, no accessors. Publishing
//! the problem would make the internal variable and constraint naming of
//! `constraints-colloscopes` public API, and a rename there would then break
//! scripts. The only thing that crosses is the file the export writes.
//!
//! It is **detached**, like the value dataclasses: a snapshot of the document
//! as it stood when the build ran. Editing the document afterwards neither
//! changes the model nor invalidates it, so there is no staleness question to
//! ask of it — it is not a handle.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use collomatique_constraints_colloscopes::{
    ConfiguredColloscopeEvaluator, ConfiguredConstraintDesc, ConfiguredIrModel,
};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::ids::{GroupListId, StudentId};

use crate::blame::{ConstraintViolation, SeverityLevel};
use crate::errors::ExportError;

/// What a colloscope the model's own parameters cannot read is refused with
///
/// Raised whenever `ConfiguredColloscopeEvaluator::validate_compatible`
/// rejects the colloscope — unknown entities, an out-of-range group number,
/// an impossible cell, or a disagreement with a pinned group list — because
/// all of them are the same mistake: this colloscope and this model do not
/// fit together.
const INCOMPATIBLE: &str = "this colloscope is not compatible with the model: it names \
                            something the model's parameters do not hold, or places a \
                            student the model does not place";

/// Immutable snapshot shared in $O(1)$ between a [`ColloscopeModel`] and each
/// in-process [`crate::solve::SolveRun`] launched from it.
pub(crate) struct ModelSnapshot {
    /// Configured IR model built by `SolveConfig::build_ir`.
    pub(crate) ir: ConfiguredIrModel,
    /// The parameters the model was built against.
    ///
    /// Kept because a solution is a vector of base variable values and nothing
    /// more: decoding it back into a colloscope needs the exact snapshot of
    /// periods, weeks, slots, and students the model was built against.
    pub(crate) params: Parameters,
    /// Fixed group-list placements pinned when the model was built.
    pub(crate) fixed_group_lists: BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
}

/// A colloscope problem, built and ready to be written out or solved
///
/// ```python
/// model = doc.build_colloscope_model(collomatique.ColloscopeSolveConfig())
/// print(model)   # <ColloscopeModel: 12345 variables, 6789 constraints>
/// ```
///
/// `doc.build_colloscope_model` is the only way to get one — the class is here
/// so that `isinstance` and `repr` say something useful, not so that a script
/// can build one.
///
/// The model is a snapshot: it holds no document and it is never stale. What
/// it holds cannot be looked at, only used.
#[pyclass(module = "collomatique", frozen)]
pub struct ColloscopeModel {
    snapshot: Arc<ModelSnapshot>,
    /// Lazily compiled in-process IR evaluator for `blame()`: zero overhead
    /// for scripts that only call `export_mps()` or `solve()`, and reused
    /// across repeated `blame()` calls on the same model.
    evaluator: OnceLock<ConfiguredColloscopeEvaluator>,
}

impl ColloscopeModel {
    /// The python object for one built model
    pub(crate) fn new(
        ir: ConfiguredIrModel,
        params: Parameters,
        fixed_group_lists: BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    ) -> Self {
        ColloscopeModel {
            snapshot: Arc::new(ModelSnapshot {
                ir,
                params,
                fixed_group_lists,
            }),
            evaluator: OnceLock::new(),
        }
    }

    /// What a solution of this model is read against
    ///
    /// Crate-private on purpose: the parameters are the document's own
    /// structures, and publishing them would publish a second way of reading a
    /// document alongside the collections.
    pub(crate) fn params(&self) -> &Parameters {
        &self.snapshot.params
    }
}

#[pymethods]
impl ColloscopeModel {
    /// How big the problem is, and nothing else
    ///
    /// Reports the configured IR's variable count (base variables plus helper
    /// extras) and constraint count. No names: what a variable *is* is not part
    /// of the API.
    fn __repr__(&self) -> String {
        let stats = self.snapshot.ir.stats();
        let variables = stats.num_base_vars + stats.num_extras;
        let constraints = stats.num_constraints;

        format!("<ColloscopeModel: {variables} variables, {constraints} constraints>")
    }

    /// Writes the problem out as an MPS file
    ///
    /// ```python
    /// model = doc.build_colloscope_model(collomatique.ColloscopeSolveConfig())
    /// model.export_mps("problem.mps")
    /// model.export_mps("checker.mps", checker=True)
    /// ```
    ///
    /// MPS is the file format solvers read: every variable, every constraint
    /// and the objective, written down in full. It is a diagnostic file — it
    /// goes to a solver, or to somebody looking at why a colloscope will not
    /// come out. Nothing reads one back, and a solved MPS file is not a
    /// colloscope.
    ///
    /// The names it carries are this program's own names for its variables and
    /// its constraints, mangled into what MPS allows. They are a debugging aid
    /// and nothing more: they can change from one version to the next, so a
    /// script must not read them.
    ///
    /// With `checker=True` a second, smaller problem is written instead: the
    /// constraints alone, with no objective and without what only the objective
    /// needed (`without_objectives()`). It answers « is this colloscope allowed »,
    /// where the full file answers « what is the best colloscope ». Both are
    /// lowered directly from the same configured IR, so the choice is made here
    /// and not at `build_colloscope_model`.
    ///
    /// The model is not touched and the document is not touched either — an
    /// export writes a file, so it takes no undo slot. A path that cannot be
    /// written (or a model that cannot be lowered to ILP) raises `ExportError`,
    /// with I/O failures naming the path.
    #[pyo3(signature = (path, *, checker=false))]
    fn export_mps(&self, py: Python<'_>, path: PathBuf, checker: bool) -> PyResult<()> {
        // Released for the duration: lowering the IR and writing a whole
        // colloscope variable by variable is long enough to be worth not
        // blocking the interpreter over (`document.rs`'s own `export_xlsx`).
        py.detach(|| -> Result<(), String> {
            let stripped;
            let target = if checker {
                stripped = self.snapshot.ir.without_objectives();
                &stripped
            } else {
                &self.snapshot.ir
            };
            let problem = collomatique_constraints_colloscopes::lower_to_ilp_problem(target)
                .map_err(|e| format!("failed to lower model to ILP: {e}"))?;
            let names = collomatique_mps::generate_names(&problem);
            let contents = collomatique_mps::generate_mps(&problem, &names);
            std::fs::write(&path, contents).map_err(|e| format!("{}: {e}", path.display()))
        })
        .map_err(ExportError::new_err)
    }

    /// Launches the cooperative IR + HiGHS solver in-process on this model
    ///
    /// ```python
    /// run = model.solve(collomatique.SolverOptions.optimize(), on_log=print)
    /// outcome = run.wait()
    /// if outcome.colloscope is not None:
    ///     doc.colloscope.install(outcome.colloscope)
    /// ```
    ///
    /// This does not block: the cooperative solver runs on native worker
    /// threads in-process, and what comes back is a `SolveRun` — the handle
    /// that answers `progress()`, `stop()` and `wait()`. Dropping the run
    /// cancels the solve, so a script holds it for as long as the solve should
    /// live.
    ///
    /// `options` is a `SolverOptions` (defaulting to `SolverOptions.optimize()`
    /// when omitted). `SolverOptions.search()` and `.optimize()` are the
    /// application's two presets.
    ///
    /// `on_log` is called with one line of HiGHS's log at a time,
    /// `on_progress` with a `SolveProgress` whenever the best objective or
    /// proven dual bound changes. Both run on a worker thread, and neither may
    /// call `wait()`. A callback that raises stops the solve immediately, is
    /// not called again, and its exception comes out of `wait()` with no
    /// outcome.
    ///
    /// Nothing is written to the document, so a solve takes no undo slot: what
    /// it produces is a value, and `doc.colloscope.install(...)` is what lands
    /// it. Two solves on one model are fine and independent.
    #[pyo3(signature = (options=None, *, on_progress=None, on_log=None))]
    fn solve(
        &self,
        options: Option<&Bound<'_, PyAny>>,
        on_progress: Option<Py<PyAny>>,
        on_log: Option<Py<PyAny>>,
    ) -> PyResult<crate::solve::SolveRun> {
        let parsed = match options {
            Some(obj) => crate::data::SolverOptions::from_py(obj)?,
            None => crate::data::ParsedSolverOptions::optimize(),
        };

        crate::solve::SolveRun::start(Arc::clone(&self.snapshot), parsed, on_progress, on_log)
    }

    /// The constraints one colloscope violates, worst first
    ///
    /// ```python
    /// for violation in model.blame(doc.colloscope.to_data()):
    ///     print(violation.severity, "-", violation)
    /// ```
    ///
    /// The question the application answers under « Vérification du
    /// colloscope »: not « what is the best colloscope » but « what is wrong
    /// with this one ». An empty list is a colloscope the model has nothing
    /// against.
    ///
    /// `colloscope` is a `ColloscopeData` — `doc.colloscope.to_data()`, or the
    /// `outcome.colloscope` of a solve. It is read against the model's own
    /// snapshot of the document and not against a live one, so its keys are
    /// ids: a handle names an entity of a document, and a detached model has
    /// none to check it against.
    ///
    /// What comes back is the *minimal* blame: a violation another reported one
    /// already implies is left out, so what remains is the shortest honest
    /// account. It is sorted worst severity first, the way the application
    /// lists it, and every constraint of the model is hard — `PREFERENCE` is
    /// the last thing a relaxation would give up, not something the colloscope
    /// is allowed to break.
    ///
    /// Verification runs in memory against the model's compiled constraint IR,
    /// with no external solver engine and no subprocess. The first call on a
    /// model compiles the evaluator and caches it for subsequent calls.
    ///
    /// A colloscope this model cannot read at all — a slot or a week that is
    /// not in it, an impossible cell, a group number past the list's last
    /// group, or a disagreement with a fixed group list — raises `ValueError`.
    /// Nothing is written to the document, which this model is not attached to
    /// anyway.
    #[pyo3(signature = (colloscope))]
    fn blame(
        &self,
        py: Python<'_>,
        colloscope: &Bound<'_, PyAny>,
    ) -> PyResult<Vec<ConstraintViolation>> {
        // Read the colloscope at the Python boundary first (ids only), then
        // validate and evaluate against the model's compiled IR evaluator.
        let contents = crate::data::detached_colloscope(colloscope)?;

        // Both setters are plain upserts — they validate nothing, and nothing
        // here wants them to: `ConfiguredColloscopeEvaluator::validate_compatible`
        // below is the one skeptic, and it reads the colloscope against the
        // parameters and pinned group lists that will judge it.
        let mut rebuilt = Colloscope::default();
        for ((slot, week), groups) in contents.interrogations {
            rebuilt.set_interrogation(slot, week, groups);
        }
        for (group_list, placements) in contents.group_lists {
            rebuilt.set_group_list(group_list, placements);
        }

        // Released while compiling (on the first call) and evaluating the IR so
        // other Python threads are not blocked.
        let blame = py
            .detach(|| {
                let evaluator = self.evaluator.get_or_init(|| {
                    ConfiguredColloscopeEvaluator::new(
                        &self.snapshot.params,
                        &self.snapshot.ir,
                        &self.snapshot.fixed_group_lists,
                    )
                });
                evaluator
                    .validate_compatible(
                        &self.snapshot.params,
                        &rebuilt,
                        &self.snapshot.fixed_group_lists,
                    )
                    .map(|()| evaluator.check(&rebuilt))
            })
            .map_err(|_| PyValueError::new_err(INCOMPATIBLE))?;

        let mut violations: Vec<ConstraintViolation> = blame
            .iter()
            .map(|desc| {
                let message = match desc {
                    ConfiguredConstraintDesc::Inner(inner) => inner.user_readable(self.params()),
                    ConfiguredConstraintDesc::Fixed { var, value } => {
                        collomatique_ui_text::solver::fixed_pin_violation_text(
                            var,
                            value.into_inner(),
                            self.params(),
                        )
                    }
                };
                ConstraintViolation::new(SeverityLevel::from_desc(desc), message)
            })
            .collect();

        // Worst first, the way the application lists a blame; and the sentence
        // as the tie-break, because a blame comes out of hash sets and two runs
        // over one colloscope must read the same.
        violations.sort_by(|a, b| {
            a.severity()
                .cmp(&b.severity())
                .then_with(|| a.message_text().cmp(b.message_text()))
        });

        Ok(violations)
    }
}

/// Adds the model class to the module
pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<ColloscopeModel>()
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::BTreeSet;
    use std::num::NonZeroU32;

    use collomatique_constraints_colloscopes::{
        GroupListRecompute, GroupListSolveData, SolveConfig, lower_to_ilp_problem,
    };
    use collomatique_state_colloscopes::assignments::Assignments;
    use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters, GroupLists};
    use collomatique_state_colloscopes::ids::Id as _;
    use collomatique_state_colloscopes::periods::Periods;
    use collomatique_state_colloscopes::slots::{Slot, Slots};
    use collomatique_state_colloscopes::students::{Student, Students};
    use collomatique_state_colloscopes::subjects::Subjects;
    use collomatique_state_colloscopes::teachers::{Teacher, Teachers};
    use collomatique_state_colloscopes::weeks::{WeekDesc, Weeks};
    use collomatique_state_colloscopes::{
        Data, InnerData, NonEmptyRangeInclusive, PeriodId, PersonWithContact, SlotId, Subject,
        SubjectId, SubjectInterrogationParameters, SubjectParameters, SubjectPeriodicity,
        TeacherId, WeekId,
    };

    fn make_small_document() -> (Data, GroupListId) {
        let p0 = unsafe { PeriodId::new(1) };
        let w0 = unsafe { WeekId::new(10) };
        let w1 = unsafe { WeekId::new(11) };
        let subj0 = unsafe { SubjectId::new(20) };
        let teacher0 = unsafe { TeacherId::new(30) };
        let slot0 = unsafe { SlotId::new(40) };
        let s0 = unsafe { StudentId::new(50) };
        let s1 = unsafe { StudentId::new(51) };
        let gl0 = unsafe { GroupListId::new(60) };

        let nz = |n: u32| NonZeroU32::new(n).unwrap();
        let range = |lo: u32, hi: u32| NonEmptyRangeInclusive::try_from(nz(lo)..=nz(hi)).unwrap();
        let person = |firstname: &str, surname: &str| PersonWithContact {
            firstname: firstname.to_owned(),
            surname: surname.to_owned(),
            tel: None,
            email: None,
        };

        let mut inner = InnerData::default();
        inner.params.periods = Periods::from_ordered_ids(None, vec![p0]).unwrap();
        inner.params.weeks = Weeks::from_period_rows(vec![(
            p0,
            vec![(w0, WeekDesc::new(true)), (w1, WeekDesc::new(true))],
        )])
        .unwrap();
        inner.params.subjects = Subjects {
            ordered_subject_list: vec![(
                subj0,
                Subject {
                    parameters: SubjectParameters {
                        name: "Maths".to_owned(),
                        interrogation_parameters: Some(SubjectInterrogationParameters {
                            students_per_group: range(1, 2),
                            groups_per_interrogation: range(1, 1),
                            duration: collomatique_time::NonZeroMinutes::new(60).unwrap(),
                            take_duration_into_account: true,
                            periodicity: SubjectPeriodicity::ExactlyPeriodic {
                                periodicity_in_weeks: nz(2),
                            },
                        }),
                    },
                    excluded_periods: BTreeSet::new(),
                    week_pattern: None,
                },
            )]
            .try_into()
            .unwrap(),
        };
        inner.params.teachers = Teachers {
            teacher_map: [(
                teacher0,
                Teacher {
                    desc: person("Alice", "Euler"),
                    subjects: BTreeSet::from([subj0]),
                },
            )]
            .into_iter()
            .collect(),
        };
        let slot_start = collomatique_time::SlotStart {
            weekday: collomatique_time::Weekday(chrono::Weekday::Mon),
            start_time: collomatique_time::WholeMinuteTime::new(
                chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
            )
            .unwrap(),
        };
        inner.params.slots = Slots::from_subject_rows(vec![(
            subj0,
            vec![(
                slot0,
                Slot {
                    subject_id: subj0,
                    teacher_id: teacher0,
                    start_time: slot_start,
                    extra_info: String::new(),
                    week_pattern: None,
                    cost: 0,
                },
            )],
        )])
        .unwrap();
        inner.params.students = Students {
            student_map: [
                (
                    s0,
                    Student {
                        desc: person("Bob", "Alpha"),
                        excluded_periods: BTreeSet::new(),
                    },
                ),
                (
                    s1,
                    Student {
                        desc: person("Clara", "Beta"),
                        excluded_periods: BTreeSet::new(),
                    },
                ),
            ]
            .into_iter()
            .collect(),
        };
        inner.params.assignments = Assignments {
            map: [((p0, subj0), BTreeSet::from([s0, s1]))]
                .into_iter()
                .collect(),
        };
        inner.params.group_lists = GroupLists {
            group_list_map: [(
                gl0,
                GroupList::from_params(GroupListParameters {
                    name: "Groupes".to_owned(),
                    students_per_group: range(1, 2),
                    group_names: vec![None, None],
                }),
            )]
            .into_iter()
            .collect(),
            subjects_associations: [((p0, subj0), gl0)].into_iter().collect(),
        };
        inner
            .colloscope
            .set_interrogation(slot0, w0, BTreeSet::from([0]));
        inner
            .colloscope
            .set_interrogation(slot0, w1, BTreeSet::from([1]));
        inner
            .colloscope
            .set_group_list(gl0, [(s0, 0), (s1, 1)].into_iter().collect());

        (Data::from_inner_data(inner).expect("valid fixture"), gl0)
    }

    #[test]
    fn model_repr_blame_and_mps_work_directly_on_ir() {
        let (data, gl0) = make_small_document();
        let inner = data.get_inner_data();
        let config = SolveConfig {
            group_lists: BTreeMap::from([(
                gl0,
                GroupListSolveData {
                    recompute: Some(GroupListRecompute {
                        previous_values_as_objective: true,
                    }),
                },
            )]),
            ..SolveConfig::default()
        };
        let fixed = config.fixed_group_lists(&inner.params, &inner.colloscope);
        let ir = config
            .build_ir(inner, &mut |_| {})
            .expect("configured IR builds");

        let model = ColloscopeModel::new(ir, inner.params.clone(), fixed);

        let repr = model.__repr__();
        assert!(repr.starts_with("<ColloscopeModel: "));

        let evaluator = model.evaluator.get_or_init(|| {
            ConfiguredColloscopeEvaluator::new(
                &model.snapshot.params,
                &model.snapshot.ir,
                &model.snapshot.fixed_group_lists,
            )
        });
        evaluator
            .validate_compatible(
                &model.snapshot.params,
                &inner.colloscope,
                &model.snapshot.fixed_group_lists,
            )
            .expect("compatible colloscope");
        assert!(evaluator.check(&inner.colloscope).is_empty());

        let full_pb = lower_to_ilp_problem(&model.snapshot.ir).expect("full ILP lowers");
        let full_mps =
            collomatique_mps::generate_mps(&full_pb, &collomatique_mps::generate_names(&full_pb));
        assert!(full_mps.starts_with("NAME"));

        let checker_ir = model.snapshot.ir.without_objectives();
        let checker_pb = lower_to_ilp_problem(&checker_ir).expect("checker ILP lowers");
        let checker_mps = collomatique_mps::generate_mps(
            &checker_pb,
            &collomatique_mps::generate_names(&checker_pb),
        );
        assert!(checker_mps.starts_with("NAME"));
        assert!(checker_mps.len() < full_mps.len());
    }
}
