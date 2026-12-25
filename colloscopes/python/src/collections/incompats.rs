//! The incompatibilities of a document, the busy windows they describe, and
//! their per-student enforcement overrides
//!
//! Reached as `doc.incompats`. An incompatibility says when the students of a
//! subject may be unavailable: the busy windows of its list, at least
//! `minimum_free_slots` of which must stay free, on the weeks its pattern — when
//! it carries one — leaves on, at a default enforcement `level` (`HARD`, `SOFT`
//! or `NOT_ENFORCED`).
//!
//! The subject is deliberately not required to run colles of its own: a student
//! can be declared in a subject purely so that an incompatibility can block
//! slots for them, without the subject having interrogations.
//!
//! Each `(period, student, incompat)` triple may carry an explicit enforcement
//! override (`set_student_level`), stored verbatim even when equal to the
//! incompatibility's default level. Bulk override operations are also provided
//! in one write and one undo slot: `set_student_period_levels` applies a
//! mapping of incompatibilities to levels (or `None` to clear) for a student on
//! a single period atomically; `set_student_levels_all_periods` applies a
//! mapping of incompatibilities to levels (or `None` to clear) across every
//! period where the student is assigned to each incompatibility's subject;
//! `duplicate_period_overrides` copies a source period's overrides into one or
//! more target periods, keeping only entries whose student is assigned to the
//! incompatibility's subject on each target period and clearing unmatched
//! target overrides; and `clear_student_period_overrides`,
//! `clear_student_all_overrides`, `clear_period_overrides` and
//! `clear_all_overrides` clear overrides at their respective scopes. Removing
//! an incompatibility clears every override naming it, and updating its
//! subject clears overrides for students not assigned to the new subject —
//! both reported on the returned `OpResult`.
//!
//! Dead or foreign arguments are caught on this side of the ops by
//! [crate::handles::argument], [crate::handles::argument_set] and
//! [crate::data::IncompatData], raising `StaleHandleError`. The family keeps
//! two refusals for the model, both raising `IncompatibilitiesError`:
//! `set_student_level` and `set_student_period_levels` reject a student not
//! assigned to an incompatibility's subject on the requested period, and
//! `duplicate_period_overrides` refuses to name the source period among its
//! own targets.

use std::collections::BTreeMap;

use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyTuple};

use collomatique_ops::{IncompatibilitiesUpdateOp, UpdateOp};
use collomatique_state_colloscopes::IncompatId as RawIncompatId;
use collomatique_state_colloscopes::IncompatLevel as RawIncompatLevel;
use collomatique_state_colloscopes::StudentId as RawStudentId;
use collomatique_state_colloscopes::{InnerData, NewId};

use crate::Document;
use crate::collections::periods::Period;
use crate::collections::students::Student;
use crate::collections::subjects::Subject;
use crate::collections::week_patterns::WeekPattern;
use crate::data::{IncompatData, Value as _};
use crate::handles::{
    Handle, argument, argument_set, handle_iterator, named, no_such, quoted, shown,
};
use crate::ids::{IdClass, IncompatId};
use crate::results::{AddResult, OpResult};
use crate::values::{IncompatLevel, TimeSlot};

/// The incompatibilities of one document, in id order
///
/// Frozen and holding nothing but the document: it is a view, so two of them on
/// the same document are interchangeable and neither can go stale.
///
/// The model keeps no display order for the incompatibilities — the application
/// lists them as the table hands them over — so the order here is the ids',
/// which is the one order the document itself has.
#[pyclass(module = "collomatique", frozen)]
pub struct Incompats {
    doc: Py<Document>,
}

impl Incompats {
    /// Builds the view — `doc.incompats` is the only way to get one
    pub(crate) fn new(doc: Py<Document>) -> Incompats {
        Incompats { doc }
    }

    /// Reads the document behind the view
    fn with_data<R>(&self, py: Python<'_>, f: impl FnOnce(&InnerData) -> R) -> R {
        let doc = self.doc.borrow(py);
        f(doc.data().get_inner_data())
    }

    /// The incompatibility an id or a handle names, when this document still
    /// holds it
    fn resolve(&self, py: Python<'_>, key: &Bound<'_, PyAny>) -> Option<RawIncompatId> {
        let id = named::<Incompat>(&self.doc, key)?;
        self.with_data(py, |data| Incompat::exists(data, id))
            .then_some(id)
    }
}

#[pymethods]
impl Incompats {
    /// How many incompatibilities the document holds
    fn __len__(&self, py: Python<'_>) -> usize {
        self.with_data(py, |data| data.params.incompats.incompat_map.len())
    }

    /// The incompatibilities, as handles, in id order
    fn __iter__(&self, py: Python<'_>) -> IncompatIter {
        let ids = self.with_data(py, |data| {
            data.params.incompats.incompat_map.keys().collect()
        });
        IncompatIter::new(self.doc.clone_ref(py), ids)
    }

    /// The incompatibility an id or a handle names
    ///
    /// Raises `KeyError` when it names nothing in this document — including for
    /// a handle bound to another document, whatever its id says.
    fn __getitem__(&self, py: Python<'_>, key: &Bound<'_, PyAny>) -> PyResult<Incompat> {
        let id = self
            .resolve(py, key)
            .ok_or_else(|| no_such("incompatibility", key))?;
        Ok(Incompat::mint(self.doc.clone_ref(py), id))
    }

    /// The incompatibility an id or a handle names, or `None`
    fn get(&self, py: Python<'_>, key: &Bound<'_, PyAny>) -> Option<Incompat> {
        let id = self.resolve(py, key)?;
        Some(Incompat::mint(self.doc.clone_ref(py), id))
    }

    fn __contains__(&self, py: Python<'_>, key: &Bound<'_, PyAny>) -> bool {
        self.resolve(py, key).is_some()
    }

    /// Adds an incompatibility, and hands back the handle of the new one
    ///
    /// Takes an `IncompatData` — the whole of what an incompatibility is, since
    /// the entity and the op payload are the same type here — and answers an
    /// `AddResult`, whose `created` is the `Incompat` the document just minted.
    ///
    /// ```python
    /// doc.incompats.add(collomatique.IncompatData(
    ///     "Lundi Midi", maths,
    ///     slots=[clm.TimeSlot(clm.Weekday.MONDAY, datetime.time(12, 0), 60)]))
    /// ```
    ///
    /// The subject is deliberately not required to hold interrogations of its
    /// own: a student can be declared in a subject purely so that an
    /// incompatibility can block slots for them.
    fn add(&self, py: Python<'_>, data: &Bound<'_, PyAny>) -> PyResult<Py<AddResult>> {
        // Extracted before the mutable borrow, never inside it: a value naming
        // an entity is resolved against this document, which borrows it to ask.
        let incompat = IncompatData::from_py(&self.doc, data)?;

        crate::results::created::<Incompat>(
            py,
            &self.doc,
            UpdateOp::Incompatibilities(IncompatibilitiesUpdateOp::AddNewIncompat(incompat)),
            |new_id| match new_id {
                NewId::IncompatId(id) => Some(id),
                _ => None,
            },
        )
    }

    /// Rewrites an incompatibility whole
    ///
    /// The op carries the whole value, so this replaces every field at once:
    /// what the `IncompatData` says is what the incompatibility becomes. The id
    /// stays, and so does every handle naming it.
    ///
    /// The incompatibility is resolved before the value is read, so a call that
    /// is wrong about both says which incompatibility it could not find rather
    /// than what was wrong with a value meant for nothing.
    fn update(
        &self,
        py: Python<'_>,
        key: &Bound<'_, PyAny>,
        data: &Bound<'_, PyAny>,
    ) -> PyResult<OpResult> {
        let id = argument::<Incompat>(&self.doc, key)?;
        let incompat = IncompatData::from_py(&self.doc, data)?;

        self.write(
            py,
            UpdateOp::Incompatibilities(IncompatibilitiesUpdateOp::UpdateIncompat(id, incompat)),
        )
    }

    /// Removes an incompatibility
    ///
    /// Any per-student overrides referencing this incompatibility are cleared
    /// by the cascade and reported on the returned `OpResult`. Handles naming
    /// it go stale, like every other removal's.
    fn remove(&self, py: Python<'_>, key: &Bound<'_, PyAny>) -> PyResult<OpResult> {
        let id = argument::<Incompat>(&self.doc, key)?;

        self.write(
            py,
            UpdateOp::Incompatibilities(IncompatibilitiesUpdateOp::DeleteIncompat(id)),
        )
    }

    /// Effective enforcement level of `incompat` for `student` on `period`
    ///
    /// Returns the explicit override for `(period, student, incompat)` when
    /// one is set, falling back to `incompat.level` otherwise.
    fn level_for(
        &self,
        py: Python<'_>,
        period: &Bound<'_, PyAny>,
        student: &Bound<'_, PyAny>,
        incompat: &Bound<'_, PyAny>,
    ) -> PyResult<IncompatLevel> {
        let period_id = argument::<Period>(&self.doc, period)?;
        let student_id = argument::<Student>(&self.doc, student)?;
        let incompat_id = argument::<Incompat>(&self.doc, incompat)?;

        let level = self.with_data(py, |data| {
            data.params
                .incompats
                .level_for(period_id, student_id, incompat_id)
                .expect("incompat_id was just verified alive against this document")
        });
        Ok(IncompatLevel::from_model(level))
    }

    /// Raw per-student override for `(period, student, incompat)`, or `None`
    ///
    /// Returns `None` when no explicit override is stored and the student
    /// inherits the incompatibility's default level. An override equal to the
    /// default is stored verbatim and returned here.
    fn override_for(
        &self,
        py: Python<'_>,
        period: &Bound<'_, PyAny>,
        student: &Bound<'_, PyAny>,
        incompat: &Bound<'_, PyAny>,
    ) -> PyResult<Option<IncompatLevel>> {
        let period_id = argument::<Period>(&self.doc, period)?;
        let student_id = argument::<Student>(&self.doc, student)?;
        let incompat_id = argument::<Incompat>(&self.doc, incompat)?;

        let level = self.with_data(py, |data| {
            data.params
                .incompats
                .overrides
                .get(&(period_id, student_id, incompat_id))
                .copied()
        });
        Ok(level.map(IncompatLevel::from_model))
    }

    /// Stored overrides, as a tuple of `(Period, Student, Incompat, IncompatLevel)`
    ///
    /// When `period` is given, only overrides for that period are returned.
    /// Entries are ordered by `(period_id, student_id, incompat_id)`.
    #[pyo3(signature = (period=None))]
    fn overrides<'py>(
        &self,
        py: Python<'py>,
        period: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Bound<'py, PyTuple>> {
        let filter_period = period
            .map(|period| argument::<Period>(&self.doc, period))
            .transpose()?;

        let rows: Vec<_> = self.with_data(py, |data| {
            data.params
                .incompats
                .overrides
                .iter()
                .filter(|((p, _, _), _)| filter_period.is_none_or(|fp| *p == fp))
                .map(|((p, s, i), level)| (p, s, i, *level))
                .collect()
        });

        let rows = rows
            .into_iter()
            .map(|(p, s, i, level)| {
                (
                    Period::mint(self.doc.clone_ref(py), p),
                    Student::mint(self.doc.clone_ref(py), s),
                    Incompat::mint(self.doc.clone_ref(py), i),
                    IncompatLevel::from_model(level),
                )
            })
            .collect::<Vec<_>>();
        PyTuple::new(py, rows)
    }

    /// Sets or clears a per-student enforcement level override for `(period, student, incompat)`
    ///
    /// Pass an `IncompatLevel` to store an explicit override (stored verbatim
    /// even when equal to `incompat.level`), or `None` to clear any existing
    /// override so the student falls back to the incompatibility's default.
    ///
    /// Raises `IncompatibilitiesError` if the student is not assigned to the
    /// incompatibility's subject on `period`.
    #[pyo3(signature = (period, student, incompat, level))]
    fn set_student_level(
        &self,
        py: Python<'_>,
        period: &Bound<'_, PyAny>,
        student: &Bound<'_, PyAny>,
        incompat: &Bound<'_, PyAny>,
        level: Option<IncompatLevel>,
    ) -> PyResult<OpResult> {
        let period_id = argument::<Period>(&self.doc, period)?;
        let student_id = argument::<Student>(&self.doc, student)?;
        let incompat_id = argument::<Incompat>(&self.doc, incompat)?;

        self.write(
            py,
            UpdateOp::Incompatibilities(IncompatibilitiesUpdateOp::SetStudentLevel(
                period_id,
                student_id,
                incompat_id,
                level.map(IncompatLevel::to_model),
            )),
        )
    }

    /// Sets or clears incompatibility overrides for `student` on `period`
    ///
    /// Runs atomically in one operation and one undo slot over every
    /// `(incompat, level)` entry of `levels`. An `IncompatLevel` stores an
    /// explicit override verbatim and `None` clears any existing override;
    /// incompatibilities omitted from `levels` are left untouched, and an
    /// empty mapping is a valid no-op on a valid `(period, student)` pair.
    ///
    /// ```python
    /// doc.incompats.set_student_period_levels(
    ///     p1,
    ///     alice,
    ///     {inc1: collomatique.IncompatLevel.SOFT, inc2: None},
    /// )
    /// ```
    ///
    /// `period`, `student`, and the keys of `levels` accept handles or ids
    /// interchangeably. An incompatibility named twice — once by handle and
    /// once by id — raises `ValueError`, and a dead or foreign reference
    /// raises `StaleHandleError` before the write runs. Raises
    /// `IncompatibilitiesError` atomically (without mutating any entry) if
    /// `student` is not assigned to an incompatibility's subject on `period`.
    #[pyo3(signature = (period, student, levels))]
    fn set_student_period_levels(
        &self,
        py: Python<'_>,
        period: &Bound<'_, PyAny>,
        student: &Bound<'_, PyAny>,
        levels: &Bound<'_, PyAny>,
    ) -> PyResult<OpResult> {
        let period_id = argument::<Period>(&self.doc, period)?;
        let student_id = argument::<Student>(&self.doc, student)?;
        let levels = student_levels(&self.doc, levels)?;

        self.write(
            py,
            UpdateOp::Incompatibilities(IncompatibilitiesUpdateOp::SetStudentPeriodLevels(
                period_id, student_id, levels,
            )),
        )
    }

    /// Sets or clears incompatibility overrides for `student` across every
    /// period where the student is assigned to each incompatibility's subject
    ///
    /// Runs in one operation and one undo slot over every `(incompat, level)`
    /// entry of `levels`. On each period where `student` is assigned to
    /// `incompat.subject`, an `IncompatLevel` stores an explicit override
    /// verbatim and `None` clears any existing override; periods where
    /// `student` is not assigned to that subject are silently skipped.
    /// Incompatibilities omitted from `levels` are left untouched, and an
    /// empty mapping is a valid no-op on a valid student.
    ///
    /// ```python
    /// doc.incompats.set_student_levels_all_periods(
    ///     alice,
    ///     {inc1: collomatique.IncompatLevel.SOFT, inc2: None},
    /// )
    /// ```
    ///
    /// `student` and the keys of `levels` accept handles or ids
    /// interchangeably. An incompatibility named twice — once by handle and
    /// once by id — raises `ValueError`, and a dead or foreign reference
    /// raises `StaleHandleError` before the write runs.
    #[pyo3(signature = (student, levels))]
    fn set_student_levels_all_periods(
        &self,
        py: Python<'_>,
        student: &Bound<'_, PyAny>,
        levels: &Bound<'_, PyAny>,
    ) -> PyResult<OpResult> {
        let student_id = argument::<Student>(&self.doc, student)?;
        let levels = student_levels(&self.doc, levels)?;

        self.write(
            py,
            UpdateOp::Incompatibilities(IncompatibilitiesUpdateOp::SetStudentLevelsAllPeriods(
                student_id, levels,
            )),
        )
    }

    /// Copies a period's per-student overrides into one or more target periods
    ///
    /// For every period in `targets`, replaces every override on that target
    /// period with `source`'s overrides for students assigned to each
    /// incompatibility's subject on that target period, in one operation and
    /// one undo slot. Unassigned students and subjects excluded on a target
    /// period are skipped; existing overrides on a target period that do not
    /// carry over are cleared. An empty `targets` iterable is a valid no-op on
    /// a valid `source`.
    ///
    /// ```python
    /// doc.incompats.duplicate_period_overrides(p1, [p2, p3])
    /// ```
    ///
    /// `source` and every element of `targets` accept `Period` handles or
    /// `PeriodId`s interchangeably. Naming `source` inside `targets` is refused
    /// atomically with `IncompatibilitiesError`
    /// (`op="DuplicatePeriodOverrides"`, `case="SourceInTargets"`).
    #[pyo3(signature = (source, targets))]
    fn duplicate_period_overrides(
        &self,
        py: Python<'_>,
        source: &Bound<'_, PyAny>,
        targets: &Bound<'_, PyAny>,
    ) -> PyResult<OpResult> {
        let source_id = argument::<Period>(&self.doc, source)?;
        let target_ids = argument_set::<Period>(&self.doc, "targets", targets)?;

        self.write(
            py,
            UpdateOp::Incompatibilities(IncompatibilitiesUpdateOp::DuplicatePeriodOverrides(
                source_id, target_ids,
            )),
        )
    }

    /// Clears every incompatibility override for `student` on `period`
    ///
    /// Runs in one operation and one undo slot, leaving overrides for other
    /// students on `period` and for `student` on other periods untouched. A
    /// `(period, student)` pair holding no overrides is a valid no-op.
    #[pyo3(signature = (period, student))]
    fn clear_student_period_overrides(
        &self,
        py: Python<'_>,
        period: &Bound<'_, PyAny>,
        student: &Bound<'_, PyAny>,
    ) -> PyResult<OpResult> {
        let period_id = argument::<Period>(&self.doc, period)?;
        let student_id = argument::<Student>(&self.doc, student)?;

        self.write(
            py,
            UpdateOp::Incompatibilities(IncompatibilitiesUpdateOp::ClearStudentPeriodOverrides(
                period_id, student_id,
            )),
        )
    }

    /// Clears every incompatibility override for `student` across all periods
    ///
    /// Runs in one operation and one undo slot, leaving other students'
    /// overrides untouched. A student holding no overrides is a valid no-op.
    #[pyo3(signature = (student))]
    fn clear_student_all_overrides(
        &self,
        py: Python<'_>,
        student: &Bound<'_, PyAny>,
    ) -> PyResult<OpResult> {
        let student_id = argument::<Student>(&self.doc, student)?;

        self.write(
            py,
            UpdateOp::Incompatibilities(IncompatibilitiesUpdateOp::ClearStudentAllOverrides(
                student_id,
            )),
        )
    }

    /// Clears every incompatibility override on `period`
    ///
    /// Runs in one operation and one undo slot, leaving overrides on other
    /// periods untouched. A period holding no overrides is a valid no-op.
    #[pyo3(signature = (period))]
    fn clear_period_overrides(
        &self,
        py: Python<'_>,
        period: &Bound<'_, PyAny>,
    ) -> PyResult<OpResult> {
        let period_id = argument::<Period>(&self.doc, period)?;

        self.write(
            py,
            UpdateOp::Incompatibilities(IncompatibilitiesUpdateOp::ClearPeriodOverrides(period_id)),
        )
    }

    /// Clears every incompatibility override in the document
    ///
    /// Runs in one operation and one undo slot. A document holding no
    /// overrides is a valid no-op.
    fn clear_all_overrides(&self, py: Python<'_>) -> PyResult<OpResult> {
        self.write(
            py,
            UpdateOp::Incompatibilities(IncompatibilitiesUpdateOp::ClearAllOverrides),
        )
    }

    fn __repr__(&self, py: Python<'_>) -> String {
        format!("<collomatique.Incompats count={}>", self.__len__(py))
    }
}

impl Incompats {
    /// Writes through the document the view came from
    ///
    /// Every mutator that creates nothing ends here. The creating one ends in
    /// [crate::results::created], which takes the same borrow and keeps the id
    /// the op issued as well.
    fn write(&self, py: Python<'_>, op: UpdateOp) -> PyResult<OpResult> {
        let mut doc = self.doc.borrow_mut(py);
        doc.update(py, op)
    }
}

/// The per-incompatibility enforcement overrides one student is being given
///
/// A mapping of incompatibilities to [IncompatLevel] or `None`, read the way
/// `group_lists::subject_associations` reads a subject's associations: every
/// incompatibility is a handle or an id, resolved against this document, so a
/// foreign handle and a dead id are refused here rather than by the model. An
/// incompatibility named twice — once by handle and once by id, the only way a
/// mapping can hold them both — is a call that says two things at once, and it
/// is refused rather than settled by iteration order.
fn student_levels(
    doc: &Py<Document>,
    obj: &Bound<'_, PyAny>,
) -> PyResult<BTreeMap<RawIncompatId, Option<RawIncompatLevel>>> {
    let items = obj.call_method0("items").map_err(|_| {
        PyTypeError::new_err(format!(
            "the incompatibility levels of a student are a mapping of incompatibilities to \
             IncompatLevel or None, and {} is not one",
            shown(obj, "that value"),
        ))
    })?;

    let mut levels = BTreeMap::new();
    for entry in items.try_iter()? {
        let entry = entry?;
        let (incompat, level): (Bound<'_, PyAny>, Bound<'_, PyAny>) =
            entry.extract().map_err(|_| {
                PyTypeError::new_err(format!(
                    "the incompatibility levels of a student are pairs of an incompatibility and \
                     an IncompatLevel or None, and {} is not one",
                    shown(&entry, "that pair"),
                ))
            })?;
        let incompat_id = argument::<Incompat>(doc, &incompat)?;
        if levels.contains_key(&incompat_id) {
            return Err(PyValueError::new_err(format!(
                "the incompatibility levels of a student name {} twice",
                IncompatId::text(incompat_id),
            )));
        }
        let level = if level.is_none() {
            None
        } else {
            let level = level.extract::<IncompatLevel>().map_err(|_| {
                PyTypeError::new_err(format!(
                    "an incompatibility level override must be an IncompatLevel or None, and {} \
                     is neither",
                    shown(&level, "that object"),
                ))
            })?;
            Some(level.to_model())
        };
        levels.insert(incompat_id, level);
    }

    Ok(levels)
}

handle_iterator! {
    /// The incompatibilities of a collection, minted as the loop asks for them
    IncompatIter yielding Incompat
}

/// One incompatibility of the document
///
/// A live view: every attribute reads the document as it stands now. Reading one
/// whose incompatibility has been removed raises `StaleHandleError`; `.id`, `==`
/// and `hash` keep working, since they never touch the state.
#[pyclass(module = "collomatique", frozen)]
pub struct Incompat {
    doc: Py<Document>,
    id: RawIncompatId,
}

impl Handle for Incompat {
    type IdClass = IncompatId;

    const CLASS: &'static str = "Incompat";
    const NOUN: &'static str = "incompatibility";

    fn mint(doc: Py<Document>, id: RawIncompatId) -> Incompat {
        Incompat { doc, id }
    }

    fn document(&self) -> &Py<Document> {
        &self.doc
    }

    fn raw_id(&self) -> RawIncompatId {
        self.id
    }

    fn exists(data: &InnerData, id: RawIncompatId) -> bool {
        data.params.incompats.incompat_map.contains(&id)
    }
}

#[pymethods]
impl Incompat {
    /// The incompatibility's id
    ///
    /// The one attribute that works on a stale handle: it reads nothing.
    #[getter]
    fn id(&self) -> IncompatId {
        IncompatId::wrap(self.id)
    }

    /// The incompatibility's name — « Lundi Midi » and the like
    ///
    /// A plain string, the empty one included: the model types this field as a
    /// `String` and python mirrors it rather than editorializing.
    #[getter]
    fn name(&self, py: Python<'_>) -> PyResult<String> {
        self.read(py, |data| {
            data.params
                .incompats
                .incompat_map
                .get(&self.id)
                .map(|incompat| incompat.name.clone())
        })
    }

    /// The subject whose students this incompatibility constrains
    ///
    /// Deliberately not required to hold interrogations of its own: a student
    /// can be declared in a subject purely so that an incompatibility can block
    /// slots for them, without the subject having colles.
    #[getter]
    fn subject(&self, py: Python<'_>) -> PyResult<Subject> {
        let subject_id = self.read(py, |data| {
            data.params
                .incompats
                .incompat_map
                .get(&self.id)
                .map(|incompat| incompat.subject_id)
        })?;
        Ok(Subject::mint(self.doc.clone_ref(py), subject_id))
    }

    /// The busy windows, as [TimeSlot] values, in the model's order
    ///
    /// The whole of what an incompatibility says: the students of the subject
    /// must have at least `minimum_free_slots` of these windows free. The
    /// windows are values, not handles — nothing points at one by position, so
    /// a script takes them apart and compares them as data.
    #[getter]
    fn slots<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        let slots = self.read(py, |data| {
            data.params
                .incompats
                .incompat_map
                .get(&self.id)
                .map(|incompat| incompat.slots.clone())
        })?;

        let slots: Vec<_> = slots.iter().map(TimeSlot::from_model).collect();
        PyTuple::new(py, slots)
    }

    /// How many of the busy windows must stay free
    ///
    /// At least one: an incompatibility that could spare every window would be
    /// no incompatibility at all.
    #[getter]
    fn minimum_free_slots(&self, py: Python<'_>) -> PyResult<u32> {
        self.read(py, |data| {
            data.params
                .incompats
                .incompat_map
                .get(&self.id)
                .map(|incompat| incompat.minimum_free_slots.get())
        })
    }

    /// The pattern saying which weeks this incompatibility applies on, or `None`
    ///
    /// `None` means every week — the incompatibility has no pattern of its own,
    /// so only the weeks' own flags switch it off.
    #[getter]
    fn week_pattern(&self, py: Python<'_>) -> PyResult<Option<WeekPattern>> {
        let pattern_id = self.read(py, |data| {
            data.params
                .incompats
                .incompat_map
                .get(&self.id)
                .map(|incompat| incompat.week_pattern_id)
        })?;

        Ok(pattern_id.map(|pattern_id| WeekPattern::mint(self.doc.clone_ref(py), pattern_id)))
    }

    /// The default enforcement level of this incompatibility
    #[getter]
    fn level(&self, py: Python<'_>) -> PyResult<IncompatLevel> {
        self.read(py, |data| {
            data.params
                .incompats
                .incompat_map
                .get(&self.id)
                .map(|incompat| IncompatLevel::from_model(incompat.level))
        })
    }

    /// What points at this incompatibility — every site whose coordinates name
    /// it, as a tuple of `RefSite` values, in the registry's walk order. An
    /// empty tuple means nothing points here.
    ///
    /// A stale handle raises `StaleHandleError` like every other read.
    fn referenced_by(&self, py: Python<'_>) -> PyResult<Py<PyTuple>> {
        crate::refs::incompat_references(py, self)
    }

    /// This incompatibility, detached — an `IncompatData` holding what the
    /// handle shows
    ///
    /// A fresh object every call. The subject and the pattern come out as ids
    /// rather than as handles, because a value holding handles would carry this
    /// document around with it and keep it alive. The busy windows come out as
    /// a *list* of [TimeSlot] — the mutable container a value is for — where
    /// the handle's read hands back the read surface's tuple.
    ///
    /// A stale handle raises `StaleHandleError` like every other read.
    fn to_data<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        use crate::data::Value as _;

        // Copied out of the borrow before anything python-facing happens:
        // building the value calls into python, and doing that under the
        // document's borrow is how a nested borrow becomes a `PanicException`.
        let incompat = self.read(py, |data| {
            data.params.incompats.incompat_map.get(&self.id).cloned()
        })?;

        crate::data::IncompatData::to_py(py, &incompat)
    }

    /// Whether two handles name the same incompatibility of the same document
    ///
    /// Never reads the state, so it keeps working once the incompatibility is
    /// gone — a dict holding handles must not blow up when an entity dies.
    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        match other.cast::<Incompat>() {
            Ok(other) => self.same_as(other.get()),
            Err(_) => false,
        }
    }

    fn __hash__(&self) -> u64 {
        self.hash_key()
    }

    fn __repr__(&self, py: Python<'_>) -> String {
        let name = self.peek(py, |data| {
            data.params
                .incompats
                .incompat_map
                .get(&self.id)
                .map(|incompat| incompat.name.clone())
        });
        self.repr_text(name.map(|name| quoted(py, &name)))
    }
}

/// One incompatibility violated by a student sitting at a colloscope cell
///
/// Returned by `doc.incompat_violations(slot, week)`. Frozen value holding the
/// live [Student] and [Incompat] handles plus the effective [IncompatLevel]
/// resolved for that cell's period.
#[pyclass(module = "collomatique", frozen)]
pub struct IncompatViolation {
    doc: Py<Document>,
    student: RawStudentId,
    incompat: RawIncompatId,
    level: IncompatLevel,
}

impl IncompatViolation {
    pub(crate) fn from_model(
        doc: Py<Document>,
        violation: collomatique_state_colloscopes::IncompatViolation,
    ) -> IncompatViolation {
        IncompatViolation {
            doc,
            student: violation.student,
            incompat: violation.incompat,
            level: IncompatLevel::from_model(violation.level),
        }
    }
}

#[pymethods]
impl IncompatViolation {
    #[classattr]
    #[allow(non_upper_case_globals)]
    const __match_args__: (&'static str, &'static str, &'static str) =
        ("student", "incompat", "level");

    /// The student whose incompatibility is violated on this cell
    #[getter]
    fn student(&self, py: Python<'_>) -> Student {
        Student::mint(self.doc.clone_ref(py), self.student)
    }

    /// The incompatibility being violated
    #[getter]
    fn incompat(&self, py: Python<'_>) -> Incompat {
        Incompat::mint(self.doc.clone_ref(py), self.incompat)
    }

    /// Effective enforcement level resolved for `(period, student, incompat)`
    #[getter]
    fn level(&self) -> IncompatLevel {
        self.level
    }

    /// Whether two violations name the same `(student, incompat, level)` on the same document
    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        match other.cast::<IncompatViolation>() {
            Ok(other) => {
                let other = other.get();
                std::ptr::eq(self.doc.as_ptr(), other.doc.as_ptr())
                    && self.student == other.student
                    && self.incompat == other.incompat
                    && self.level == other.level
            }
            Err(_) => false,
        }
    }

    fn __hash__(&self) -> u64 {
        use std::hash::{Hash, Hasher};

        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (self.doc.as_ptr() as usize).hash(&mut hasher);
        self.student.hash(&mut hasher);
        self.incompat.hash(&mut hasher);
        self.level.hash(&mut hasher);
        hasher.finish()
    }

    fn __repr__(&self, py: Python<'_>) -> String {
        let student = Student::mint(self.doc.clone_ref(py), self.student);
        let student = Py::new(py, student)
            .and_then(|obj| obj.bind(py).repr())
            .map(|repr| repr.to_string())
            .unwrap_or_else(|_| "<périmé>".to_owned());
        let incompat = Incompat::mint(self.doc.clone_ref(py), self.incompat);
        let incompat = Py::new(py, incompat)
            .and_then(|obj| obj.bind(py).repr())
            .map(|repr| repr.to_string())
            .unwrap_or_else(|_| "<périmé>".to_owned());
        format!(
            "IncompatViolation(student={}, incompat={}, level={})",
            student,
            incompat,
            self.level.spelling(),
        )
    }
}
