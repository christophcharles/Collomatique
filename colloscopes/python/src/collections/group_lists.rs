//! The group lists of a document, and which subjects they serve
//!
//! Reached as `doc.group_lists`. A group list holds its structural definition —
//! name, students-per-group range, and group names — while student placements
//! for every list live in `doc.colloscope`. Which students a list concerns is
//! derived from the `(period, subject)` associations pointing at it.
//!
//! Which group list a subject uses on a period is a separate table, the
//! associations keyed by `(period, subject)` — the hop every script makes
//! between a colloscope cell and the names it should print.
//!
//! Written through `add`, `update`, `duplicate`, `remove` and `remove_all` for
//! the lists themselves, and through `set_association`,
//! `set_association_for_all_periods`, `set_subject_associations`,
//! `duplicate_period_associations` and `clear_associations` for the table beside
//! them.
//!
//! Both surfaces reach the colloscope, since the list is what bounds it. A
//! colle names a *group number*, and the number is an index into the list the
//! cell's subject uses on that week's period; a placement names the group one
//! student landed in. So a list with fewer groups than a colle or placement
//! names, or an association taken away — each of them leaves colloscope
//! material that no longer makes sense, and the cascade trims exactly that
//! much. Every repair comes back on the `OpResult`.
//!
//! The family keeps three refusals for the model, and each reaches a script as
//! `GroupListsError`: a subject that runs no interrogations needs no group list
//! and takes no association, a subject that does not run on a period holds none
//! there either, and a period cannot duplicate its associations onto itself. What
//! the model could otherwise object to is caught above the write, where the
//! message can say which argument was wrong: a dead group list, period or
//! subject is the argument convention's business ([crate::handles::argument]).
//!
//! The family's bulk landing op, `add_generated`, is the landing door of
//! group-list generation: `doc.generate_group_lists` builds the lists and writes
//! nothing, and this door lands what it built as one undo slot.

use std::collections::BTreeMap;

use pyo3::exceptions::{PyIndexError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyFrozenSet, PyTuple};

use collomatique_ops::{GroupListsUpdateOp, UpdateOp};
use collomatique_state_colloscopes::GroupListId as RawGroupListId;
use collomatique_state_colloscopes::PeriodId as RawPeriodId;
use collomatique_state_colloscopes::SubjectId as RawSubjectId;
use collomatique_state_colloscopes::{InnerData, NewId};

use crate::Document;
use crate::collections::periods::Period;
use crate::collections::students::Student;
use crate::collections::subjects::Subject;
use crate::data::{GroupListData, Value as _};
use crate::handles::{
    Handle, argument, argument_set, handle_iterator, named, no_such, quoted, shown,
};
use crate::ids::{GroupListId, IdClass, PeriodId};
use crate::results::{AddResult, OpResult};
use crate::values::nonzero_range;

/// The group lists of one document, in id order
///
/// Frozen and holding nothing but the document: it is a view, so two of them on
/// the same document are interchangeable and neither can go stale.
///
/// The model keeps no display order for the group lists — the application lists
/// them as the table hands them over — so the order here is the ids', which is
/// the one order the document itself has.
#[pyclass(module = "collomatique", frozen)]
pub struct GroupLists {
    doc: Py<Document>,
}

impl GroupLists {
    /// Builds the view — `doc.group_lists` is the only way to get one
    pub(crate) fn new(doc: Py<Document>) -> GroupLists {
        GroupLists { doc }
    }

    /// Reads the document behind the view
    fn with_data<R>(&self, py: Python<'_>, f: impl FnOnce(&InnerData) -> R) -> R {
        let doc = self.doc.borrow(py);
        f(doc.data().get_inner_data())
    }

    /// The group list an id or a handle names, when this document still holds it
    fn resolve(&self, py: Python<'_>, key: &Bound<'_, PyAny>) -> Option<RawGroupListId> {
        let id = named::<GroupList>(&self.doc, key)?;
        self.with_data(py, |data| GroupList::exists(data, id))
            .then_some(id)
    }
}

#[pymethods]
impl GroupLists {
    /// How many group lists the document holds
    fn __len__(&self, py: Python<'_>) -> usize {
        self.with_data(py, |data| data.params.group_lists.group_list_map.len())
    }

    /// The group lists, as handles, in id order
    fn __iter__(&self, py: Python<'_>) -> GroupListIter {
        let ids = self.with_data(py, |data| {
            data.params.group_lists.group_list_map.keys().collect()
        });
        GroupListIter::new(self.doc.clone_ref(py), ids)
    }

    /// The group list an id or a handle names
    ///
    /// Raises `KeyError` when it names nothing in this document — including for
    /// a handle bound to another document, whatever its id says.
    fn __getitem__(&self, py: Python<'_>, key: &Bound<'_, PyAny>) -> PyResult<GroupList> {
        let id = self
            .resolve(py, key)
            .ok_or_else(|| no_such("group list", key))?;
        Ok(GroupList::mint(self.doc.clone_ref(py), id))
    }

    /// The group list an id or a handle names, or `None`
    fn get(&self, py: Python<'_>, key: &Bound<'_, PyAny>) -> Option<GroupList> {
        let id = self.resolve(py, key)?;
        Some(GroupList::mint(self.doc.clone_ref(py), id))
    }

    fn __contains__(&self, py: Python<'_>, key: &Bound<'_, PyAny>) -> bool {
        self.resolve(py, key).is_some()
    }

    /// The group list a subject uses on a period, or `None`
    ///
    /// The `(period, subject) → group list` hop: the one every script makes
    /// between a colloscope cell and the names it should print.
    ///
    /// The read is total over valid addresses, like the assignments': a period
    /// or a subject the document does not hold raises `StaleHandleError`, and
    /// a valid pair the model stores no association for answers `None` — the
    /// design's rule for a missing junction row. A `GroupList` handle never
    /// answers this question; the same list may serve many pairs.
    fn association_for(
        &self,
        py: Python<'_>,
        period: &Bound<'_, PyAny>,
        subject: &Bound<'_, PyAny>,
    ) -> PyResult<Option<GroupList>> {
        let period_id = argument::<Period>(&self.doc, period)?;
        let subject_id = argument::<Subject>(&self.doc, subject)?;

        let group_list_id = self.with_data(py, |data| {
            data.params
                .group_lists
                .subjects_associations
                .get(&(period_id, subject_id))
                .copied()
        });
        Ok(group_list_id
            .map(|group_list_id| GroupList::mint(self.doc.clone_ref(py), group_list_id)))
    }

    /// The stored associations, as `(Period, Subject, GroupList)` triples, in
    /// key order
    ///
    /// Yields only the rows the model stores — the pairs a group list was
    /// actually associated to. `association_for` is the total read; this is the
    /// content.
    fn associations(&self, py: Python<'_>) -> GroupListAssociationIter {
        let rows = self.with_data(py, |data| {
            data.params
                .group_lists
                .subjects_associations
                .iter()
                .map(|((period, subject), group_list)| (period, subject, *group_list))
                .collect()
        });
        GroupListAssociationIter::new(self.doc.clone_ref(py), rows)
    }

    /// Adds a group list, and hands back the handle of the new one
    ///
    /// Takes a `GroupListData` and answers an `AddResult`, whose `created` is
    /// the `GroupList` the document just minted.
    ///
    /// ```python
    /// doc.group_lists.add(collomatique.GroupListData(
    ///     "Maisons",
    ///     group_names=["Gryffondor", "Serpentard"]))
    /// ```
    ///
    /// A brand new list serves no subject and holds no colloscope placements,
    /// so there is nothing for the cascade to repair: the answer's `warnings`
    /// is empty.
    ///
    /// The list is not associated to anything by this call: which subject uses
    /// it on which period is [GroupLists::set_association]'s business, the way
    /// the model keeps the two apart.
    fn add(&self, py: Python<'_>, data: &Bound<'_, PyAny>) -> PyResult<Py<AddResult>> {
        let group_list = GroupListData::from_py(&self.doc, data)?;

        crate::results::created::<GroupList>(
            py,
            &self.doc,
            UpdateOp::GroupLists(GroupListsUpdateOp::AddNewGroupList(group_list)),
            |new_id| match new_id {
                NewId::GroupListId(id) => Some(id),
                _ => None,
            },
        )
    }

    /// Rewrites a group list's structural parameters
    ///
    /// Replaces the name, the student range, and the group names. The id stays,
    /// and so does every handle naming it — and so do the associations and any
    /// colloscope placements that still fit the new group count.
    ///
    /// What the caller cannot see is the cascade's business, and it says so: a
    /// list with fewer groups than the colles at its coordinates or its
    /// placements name has them trimmed.
    ///
    /// The list is resolved before the value is read, so a call that is wrong
    /// about both says which list it could not find rather than what was wrong
    /// with a value meant for nothing.
    fn update(
        &self,
        py: Python<'_>,
        key: &Bound<'_, PyAny>,
        data: &Bound<'_, PyAny>,
    ) -> PyResult<OpResult> {
        let id = argument::<GroupList>(&self.doc, key)?;
        let group_list = GroupListData::from_py(&self.doc, data)?;

        self.write(
            py,
            UpdateOp::GroupLists(GroupListsUpdateOp::UpdateGroupList(id, group_list)),
        )
    }

    /// Duplicates a group list, and hands back the handle of the copy
    ///
    /// Copies the list's structural parameters (`students_per_group` and
    /// `group_names`) and any colloscope placements it holds into a newly
    /// minted list, answering an `AddResult` whose `created` is the copy's
    /// `GroupList` handle.
    ///
    /// ```python
    /// copy = doc.group_lists.duplicate(principale).created
    /// renamed = doc.group_lists.duplicate(principale, "Groupe B").created
    /// ```
    ///
    /// When `name` is omitted (or `None`), the copy is named by disambiguating
    /// the source's name against every existing group list (`"Name (2)"`,
    /// `"Name (3)"`, and so on). Passing a `name` uses it verbatim.
    ///
    /// Like [GroupLists::add], the copy is not associated to any `(period,
    /// subject)` pair — associations stay on the source list, and wiring the
    /// copy is [GroupLists::set_association]'s business. Because nothing points
    /// at the new list yet and the copied placements already fit its group
    /// count, the cascade repairs nothing and `warnings` is empty.
    #[pyo3(signature = (key, name = None))]
    fn duplicate(
        &self,
        py: Python<'_>,
        key: &Bound<'_, PyAny>,
        name: Option<String>,
    ) -> PyResult<Py<AddResult>> {
        let id = argument::<GroupList>(&self.doc, key)?;
        let new_name = match name {
            Some(name) => name,
            None => self.with_data(py, |data| {
                let source_name = data
                    .params
                    .group_lists
                    .group_list_map
                    .get(&id)
                    .expect("argument verified that the group list exists")
                    .params()
                    .name
                    .as_str();
                let existing_names = data
                    .params
                    .group_lists
                    .group_list_map
                    .values()
                    .map(|gl| gl.params().name.as_str());
                collomatique_ops::disambiguate_group_list_name(source_name, existing_names)
            }),
        };

        crate::results::created::<GroupList>(
            py,
            &self.doc,
            UpdateOp::GroupLists(GroupListsUpdateOp::DuplicateGroupList(id, new_name)),
            |new_id| match new_id {
                NewId::GroupListId(id) => Some(id),
                _ => None,
            },
        )
    }

    /// Removes a group list
    ///
    /// The list goes and everything that named it goes with it: every
    /// association that gave it to a subject on a period, since there is no
    /// list left to give, and its colloscope placement row, since nothing is
    /// left to be placed in. Dropping an association takes the group bound of
    /// that coordinate to zero, so the colles written there are out of range
    /// too and the cascade empties their cells — a repair the removal did not
    /// ask for directly, and whose `parent` says which unassignment needed it.
    ///
    /// Handles naming the list go stale; the subjects and the periods it served
    /// are untouched, and simply use no list there afterwards.
    fn remove(&self, py: Python<'_>, key: &Bound<'_, PyAny>) -> PyResult<OpResult> {
        let id = argument::<GroupList>(&self.doc, key)?;

        self.write(
            py,
            UpdateOp::GroupLists(GroupListsUpdateOp::DeleteGroupList(id)),
        )
    }

    /// Removes every group list at once
    ///
    /// [GroupLists::remove] run over the whole collection, and it drags along
    /// exactly what one removal does, once per list: every association that
    /// gave a list to a subject on a period, the colles those associations
    /// bounded, and the placement row of every list. What is left is
    /// a document whose periods and subjects simply use no list at all.
    ///
    /// One operation, and so one undo slot, however many lists it removed.
    /// Every handle naming a list goes stale.
    ///
    /// A document holding no list is not a refusal — there is nothing to
    /// remove, and the answer's `warnings` is empty.
    fn remove_all(&self, py: Python<'_>) -> PyResult<OpResult> {
        self.write(
            py,
            UpdateOp::GroupLists(GroupListsUpdateOp::DeleteAllGroupLists),
        )
    }

    /// Gives a subject a group list on a period, or takes it away
    ///
    /// The write half of `association_for`: one row of the `(period, subject) →
    /// group list` table.
    ///
    /// ```python
    /// doc.group_lists.set_association(period, maths, principale)
    /// doc.group_lists.set_association(period, maths, None)
    /// ```
    ///
    /// `None` is the missing row, exactly as it is on the read: the pair keeps
    /// no list at all afterwards. The list is not removed — a list nobody uses
    /// is an ordinary document.
    ///
    /// The colles at that coordinate are measured against the list, so changing
    /// it changes what they may name: a group number the new list does not have
    /// is out of range and the cascade trims it, and taking the list away
    /// outright takes the bound to zero, which empties those cells. The
    /// `OpResult` says which.
    ///
    /// Two refusals live here, both `GroupListsError`: a subject that runs no
    /// interrogations needs no group list, and a subject that does not run on
    /// the period holds nothing there. Both hold for `None` as well — there is
    /// no row to clear where there could be none.
    #[pyo3(signature = (period, subject, group_list))]
    fn set_association(
        &self,
        py: Python<'_>,
        period: &Bound<'_, PyAny>,
        subject: &Bound<'_, PyAny>,
        group_list: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<OpResult> {
        let period_id = argument::<Period>(&self.doc, period)?;
        let subject_id = argument::<Subject>(&self.doc, subject)?;
        let group_list_id = group_list
            .map(|group_list| argument::<GroupList>(&self.doc, group_list))
            .transpose()?;

        self.write(
            py,
            UpdateOp::GroupLists(GroupListsUpdateOp::AssignGroupListToSubject(
                period_id,
                subject_id,
                group_list_id,
            )),
        )
    }

    /// Gives a subject a group list on every period it runs on, or takes it
    /// away everywhere
    ///
    /// [GroupLists::set_association] run over every active period of `subject`
    /// in one operation and one undo slot. Periods `subject` excludes are
    /// skipped rather than refused.
    ///
    /// ```python
    /// doc.group_lists.set_association_for_all_periods(maths, principale)
    /// doc.group_lists.set_association_for_all_periods(maths, None)
    /// ```
    ///
    /// `None` clears the association on every active period without removing
    /// the list itself — a list nobody uses is an ordinary document. On every
    /// updated period, the colles written at that coordinate are measured
    /// against the new list: out-of-range group numbers are trimmed by the
    /// cascade, and taking the list away empties those cells. Every repair
    /// comes back on the `OpResult`.
    ///
    /// One refusal lives here, as `GroupListsError`: a subject that runs no
    /// interrogations needs no group list and takes no association. This holds
    /// for `None` as well — there is no row to clear where there could be none.
    #[pyo3(signature = (subject, group_list))]
    fn set_association_for_all_periods(
        &self,
        py: Python<'_>,
        subject: &Bound<'_, PyAny>,
        group_list: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<OpResult> {
        let subject_id = argument::<Subject>(&self.doc, subject)?;
        let group_list_id = group_list
            .map(|group_list| argument::<GroupList>(&self.doc, group_list))
            .transpose()?;

        self.write(
            py,
            UpdateOp::GroupLists(GroupListsUpdateOp::AssignGroupListToSubjectAllPeriods(
                subject_id,
                group_list_id,
            )),
        )
    }

    /// Updates a subject's group list on a batch of periods in one operation
    ///
    /// [GroupLists::set_association] run over every `(period, group_list)`
    /// entry of `associations` in one operation and one undo slot. Periods left
    /// out of `associations` are untouched, and an empty mapping is a no-op on
    /// a valid subject.
    ///
    /// ```python
    /// doc.group_lists.set_subject_associations(
    ///     maths,
    ///     {p1: principale, p2: None},
    /// )
    /// ```
    ///
    /// `None` clears the association on that period without removing the list
    /// itself — a list nobody uses is an ordinary document. On every updated
    /// period, the colles written at that coordinate are measured against the
    /// new list: out-of-range group numbers are trimmed by the cascade, and
    /// taking the list away empties those cells. Every repair comes back on
    /// the `OpResult`.
    ///
    /// Periods and group lists accept handles or ids interchangeably. A period
    /// named twice — once by handle and once by id — raises `ValueError`, and
    /// a dead or foreign reference raises `StaleHandleError` before the write
    /// runs.
    ///
    /// Two refusals live here, both `GroupListsError`: a subject that runs no
    /// interrogations needs no group list and takes no association (even for an
    /// empty mapping), and a period the subject excludes cannot be updated
    /// (even with `None`). Validation is atomic: a refused call leaves every
    /// period untouched.
    #[pyo3(signature = (subject, associations))]
    fn set_subject_associations(
        &self,
        py: Python<'_>,
        subject: &Bound<'_, PyAny>,
        associations: &Bound<'_, PyAny>,
    ) -> PyResult<OpResult> {
        let subject_id = argument::<Subject>(&self.doc, subject)?;
        let associations = subject_associations(&self.doc, associations)?;

        self.write(
            py,
            UpdateOp::GroupLists(GroupListsUpdateOp::UpdateSubjectAssociations(
                subject_id,
                associations,
            )),
        )
    }

    /// Copies a period's associations into one or more target periods
    ///
    /// For every period in `targets`, every subject that runs on both `source`
    /// and that target period and holds interrogations is given the list
    /// `source` gives it — and no list at all where `source` has none, so this
    /// really is a copy and not a merge. Everything lands in one operation and
    /// one undo slot.
    ///
    /// ```python
    /// doc.group_lists.duplicate_period_associations(p1, [p2, p3])
    /// ```
    ///
    /// A subject excluded from `source` or from a target period is left
    /// untouched on that target, and so is one that runs no interrogations:
    /// neither could take an association there in the first place. An empty
    /// `targets` iterable is a valid no-op on a valid `source`.
    ///
    /// The colles of every target period are measured against the lists that
    /// land, so the cascade trims whatever they leave out of range, one
    /// coordinate at a time. Every repair comes back on the `OpResult`.
    ///
    /// `source` and every element of `targets` accept `Period` handles or
    /// `PeriodId`s interchangeably. Naming `source` inside `targets` is refused
    /// atomically with `GroupListsError` (`op="DuplicatePeriodAssociations"`,
    /// `case="SourceInTargets"`).
    #[pyo3(signature = (source, targets))]
    fn duplicate_period_associations(
        &self,
        py: Python<'_>,
        source: &Bound<'_, PyAny>,
        targets: &Bound<'_, PyAny>,
    ) -> PyResult<OpResult> {
        let source_id = argument::<Period>(&self.doc, source)?;
        let target_ids = argument_set::<Period>(&self.doc, "targets", targets)?;

        self.write(
            py,
            UpdateOp::GroupLists(GroupListsUpdateOp::DuplicatePeriodAssociations(
                source_id, target_ids,
            )),
        )
    }

    /// Drops every association a period holds
    ///
    /// [GroupLists::set_association] with `None` run over the whole period, and
    /// nothing beyond it: the lists themselves stay — a list nobody uses is an
    /// ordinary document — and the other periods keep their own rows.
    ///
    /// Taking an association away takes the group bound of its coordinate to
    /// zero, so the colles written there are out of range and the cascade
    /// empties their cells, one repair per cleared coordinate that held any.
    ///
    /// One operation, and so one undo slot, however many rows it cleared.
    /// Neither refusal `set_association` keeps arises here: a subject that runs
    /// no interrogations and a subject that does not run on the period both
    /// hold no association there to begin with, so neither is ever addressed.
    /// A period a script clears twice running is likewise no refusal — the
    /// second call has nothing to clear and repairs nothing.
    fn clear_associations(&self, py: Python<'_>, period: &Bound<'_, PyAny>) -> PyResult<OpResult> {
        let period_id = argument::<Period>(&self.doc, period)?;

        self.write(
            py,
            UpdateOp::GroupLists(GroupListsUpdateOp::ClearPeriodAssociations(period_id)),
        )
    }

    /// Lands generated group lists — one operation, one undo slot
    ///
    /// ```python
    /// result = doc.generate_group_lists(doc.default_generation_request())
    /// doc.group_lists.add_generated(result.entries)
    /// ```
    ///
    /// Takes `result.entries` from [crate::Document::generate_group_lists], or
    /// anything of that shape: triples of `(GroupListData, placements,
    /// coverage)` where `placements` maps students to group numbers and
    /// `coverage` is the `(period, subject)` coordinates the list must serve.
    /// So a script may land a subset of a generation, or entries it built
    /// itself with no generation behind them.
    ///
    /// Each entry adds its list, writes its placements in the colloscope, and
    /// writes its associations. An association overwrites whatever the
    /// coordinate held; the list that held it is kept, not deleted, and a list
    /// nobody uses is an ordinary document. The colles of an overwritten
    /// coordinate are measured against the list that lands, so the cascade
    /// trims what no longer fits, and every repair comes back on the result.
    ///
    /// The answer is a plain `OpResult`, not the `AddResult` [GroupLists::add]
    /// gives: this op mints a list per entry and reports no id back, so there
    /// is no one created thing to hand over. The lists are read off the
    /// collection afterwards.
    ///
    /// The two refusals the model keeps reach a script as `GroupListsError`: a
    /// coordinate whose subject runs no interrogations, and one whose subject
    /// does not run on the period. A reference the document does not hold is
    /// caught above the write — placed students and coordinates by the
    /// argument convention.
    fn add_generated(&self, py: Python<'_>, entries: &Bound<'_, PyAny>) -> PyResult<OpResult> {
        // Extracted before the mutable borrow below and never inside it, like
        // every other value this family writes.
        let entries = crate::generation::entries_from_py(&self.doc, entries)?;

        self.write(
            py,
            UpdateOp::GroupLists(GroupListsUpdateOp::AddGeneratedGroupLists(entries)),
        )
    }

    fn __repr__(&self, py: Python<'_>) -> String {
        format!("<collomatique.GroupLists count={}>", self.__len__(py))
    }
}

impl GroupLists {
    /// Writes through the document the view came from
    ///
    /// The nine mutators that report no created id end here — eight that
    /// create nothing, and [GroupLists::add_generated], whose op mints a list
    /// per entry and hands none of their ids back. The two that do —
    /// [GroupLists::add] and [GroupLists::duplicate] — end in
    /// [crate::results::created], which takes the same borrow and keeps the id
    /// the op issued as well.
    fn write(&self, py: Python<'_>, op: UpdateOp) -> PyResult<OpResult> {
        let mut doc = self.doc.borrow_mut(py);
        doc.update(py, op)
    }
}

handle_iterator! {
    /// The group lists of a collection, minted as the loop asks for them
    GroupListIter yielding GroupList
}

/// The associations of a collection, minted as the loop asks for them
///
/// A row is a triple: the `Period` and `Subject` handles of the key, and the
/// `GroupList` handle the pair is associated to. The ids were snapshotted when
/// the iteration started, so a removal in
/// the middle leaves the ids standing and the handles minted for a dead entity
/// raise `StaleHandleError` on the first read.
#[pyclass]
pub struct GroupListAssociationIter {
    doc: Py<Document>,
    rows: std::vec::IntoIter<(RawPeriodId, RawSubjectId, RawGroupListId)>,
}

impl GroupListAssociationIter {
    /// Builds the iterator over an already-taken snapshot of the rows
    pub(crate) fn new(
        doc: Py<Document>,
        rows: Vec<(RawPeriodId, RawSubjectId, RawGroupListId)>,
    ) -> GroupListAssociationIter {
        GroupListAssociationIter {
            doc,
            rows: rows.into_iter(),
        }
    }
}

#[pymethods]
impl GroupListAssociationIter {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __next__(&mut self, py: Python<'_>) -> Option<(Period, Subject, GroupList)> {
        let (period, subject, group_list) = self.rows.next()?;
        Some((
            Period::mint(self.doc.clone_ref(py), period),
            Subject::mint(self.doc.clone_ref(py), subject),
            GroupList::mint(self.doc.clone_ref(py), group_list),
        ))
    }
}

/// One group list of the document
///
/// A live view: every attribute reads the document as it stands now. Reading
/// one whose list has been removed raises `StaleHandleError`; `.id`, `==` and
/// `hash` keep working, since they never touch the state.
///
/// Placements live in `doc.colloscope.group_list(gl)`, and `.concerned_students`
/// derives the students concerned by the list from its `(period, subject)`
/// associations.
#[pyclass(module = "collomatique", frozen)]
pub struct GroupList {
    doc: Py<Document>,
    id: RawGroupListId,
}

impl Handle for GroupList {
    type IdClass = GroupListId;

    const CLASS: &'static str = "GroupList";
    const NOUN: &'static str = "group list";

    fn mint(doc: Py<Document>, id: RawGroupListId) -> GroupList {
        GroupList { doc, id }
    }

    fn document(&self) -> &Py<Document> {
        &self.doc
    }

    fn raw_id(&self) -> RawGroupListId {
        self.id
    }

    fn exists(data: &InnerData, id: RawGroupListId) -> bool {
        data.params.group_lists.group_list_map.contains(&id)
    }
}

#[pymethods]
impl GroupList {
    /// The group list's id
    ///
    /// The one attribute that works on a stale handle: it reads nothing.
    #[getter]
    fn id(&self) -> GroupListId {
        GroupListId::wrap(self.id)
    }

    /// The group list's name — « Liste principale » and the like
    ///
    /// A plain string, the empty one included: the model types this field as a
    /// `String` and python mirrors it rather than editorializing.
    #[getter]
    fn name(&self, py: Python<'_>) -> PyResult<String> {
        self.read(py, |data| {
            data.params
                .group_lists
                .group_list_map
                .get(&self.id)
                .map(|group_list| group_list.params().name.clone())
        })
    }

    /// How many students one group holds, as a `(min, max)` range
    #[getter]
    fn students_per_group(&self, py: Python<'_>) -> PyResult<(u32, u32)> {
        self.read(py, |data| {
            data.params
                .group_lists
                .group_list_map
                .get(&self.id)
                .map(|group_list| nonzero_range(&group_list.params().students_per_group))
        })
    }

    /// How many groups the list can hold
    ///
    /// The length of `.group_names`, and the bound every group number is
    /// measured against: the colloscope's cell values are indices into
    /// `range(group_count)`.
    #[getter]
    fn group_count(&self, py: Python<'_>) -> PyResult<usize> {
        self.read(py, |data| {
            data.params
                .group_lists
                .group_list_map
                .get(&self.id)
                .map(|group_list| group_list.params().group_names.len())
        })
    }

    /// The group names, as a tuple, `None` where a group is unnamed
    ///
    /// The raw names, `group_name`'s source: entry `i` names group `i`, and a
    /// `None` entry is a group that shows its number. The names are optional
    /// non-empty strings in the model, so they read as `str` or `None`, never
    /// `""`.
    #[getter]
    fn group_names<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        let names = self.read(py, |data| {
            data.params
                .group_lists
                .group_list_map
                .get(&self.id)
                .map(|group_list| {
                    group_list
                        .params()
                        .group_names
                        .iter()
                        .map(|name| name.as_ref().map(|name| name.to_string()))
                        .collect::<Vec<_>>()
                })
        })?;

        PyTuple::new(py, names)
    }

    /// The students concerned by this group list, as a `frozenset` of [Student]
    ///
    /// Derived from the `(period, subject)` associations pointing at this list:
    /// the union of the students assigned to each associated pair. Empty when
    /// no subject is associated to this list or no student is assigned there.
    #[getter]
    fn concerned_students<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyFrozenSet>> {
        let students = self.read(py, |data| {
            GroupList::exists(data, self.id)
                .then(|| data.params.concerned_students_for_group_list(self.id))
        })?;
        students_frozenset(py, &self.doc, students.into_iter())
    }

    /// The name of a group, the way the application writes it
    ///
    /// ```python
    /// gl.group_name(2)   # 'Serdaigle', or 'Groupe 3' when unnamed
    /// ```
    ///
    /// The stored name when the group has one; otherwise the 1-based fallback
    /// « Groupe N » that the gui shows for an unnamed group
    /// (`colloscopes/gtk4/src/editor/colloscope.rs` — the number always displays, with the
    /// name after a colon when there is one). An index past the list's
    /// `group_count` raises `IndexError`.
    fn group_name(&self, py: Python<'_>, index: usize) -> PyResult<String> {
        let (name, count) = self.read(py, |data| {
            data.params
                .group_lists
                .group_list_map
                .get(&self.id)
                .map(|group_list| {
                    let names = &group_list.params().group_names;
                    (names.get(index).cloned(), names.len())
                })
        })?;

        let Some(name) = name else {
            return Err(PyIndexError::new_err(format!(
                "group {index} is out of range: this group list has {count} groups"
            )));
        };
        Ok(name
            .map(|name| name.to_string())
            .unwrap_or_else(|| format!("Groupe {}", index + 1)))
    }

    /// What points at this group list — every site whose coordinates name it, as
    /// a tuple of `RefSite` values, in the registry's walk order. An empty tuple
    /// means nothing points here.
    ///
    /// A stale handle raises `StaleHandleError` like every other read.
    fn referenced_by(&self, py: Python<'_>) -> PyResult<Py<PyTuple>> {
        crate::refs::group_list_references(py, self)
    }

    /// This group list, detached — a `GroupListData` holding what the handle
    /// shows
    ///
    /// A fresh object every call. A stale handle raises `StaleHandleError` like
    /// every other read.
    fn to_data<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        use crate::data::Value as _;

        // Copied out of the borrow before anything python-facing happens:
        // building the value calls into python, and doing that under the
        // document's borrow is how a nested borrow becomes a `PanicException`.
        let group_list = self.read(py, |data| {
            data.params
                .group_lists
                .group_list_map
                .get(&self.id)
                .cloned()
        })?;

        crate::data::GroupListData::to_py(py, &group_list)
    }

    /// Whether two handles name the same group list of the same document
    ///
    /// Never reads the state, so it keeps working once the group list is gone —
    /// a dict holding handles must not blow up when an entity dies.
    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        match other.cast::<GroupList>() {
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
                .group_lists
                .group_list_map
                .get(&self.id)
                .map(|group_list| group_list.params().name.clone())
        });
        self.repr_text(name.map(|name| quoted(py, &name)))
    }
}

/// A set of students, as a `frozenset` of live [Student] handles
///
/// A `frozenset` is a snapshot of the membership at call time, and the handles
/// in it stay live.
fn students_frozenset<'py>(
    py: Python<'py>,
    doc: &Py<Document>,
    ids: impl IntoIterator<Item = collomatique_state_colloscopes::StudentId>,
) -> PyResult<Bound<'py, PyFrozenSet>> {
    let students: Vec<Bound<'py, PyAny>> = ids
        .into_iter()
        .map(|id| {
            Py::new(py, Student::mint(doc.clone_ref(py), id))
                .map(|student| student.into_bound(py).into_any())
        })
        .collect::<PyResult<_>>()?;
    PyFrozenSet::new(py, &students)
}

/// The per-period associations one subject is being given
///
/// A mapping of periods to group lists or `None`, read the way
/// [crate::collections::colloscope::placement_row] reads a placement row: every
/// period and group list is a handle or an id, resolved against this document,
/// so a foreign handle and a dead id are refused here rather than by the model.
/// A period named twice — once by handle and once by id, the only way a mapping
/// can hold them both — is a call that says two things at once, and it is
/// refused rather than settled by iteration order.
fn subject_associations(
    doc: &Py<Document>,
    obj: &Bound<'_, PyAny>,
) -> PyResult<BTreeMap<RawPeriodId, Option<RawGroupListId>>> {
    let items = obj.call_method0("items").map_err(|_| {
        PyTypeError::new_err(format!(
            "the associations of a subject are a mapping of periods to group lists or None, and \
             {} is not one",
            shown(obj, "that value"),
        ))
    })?;

    let mut associations = BTreeMap::new();
    for entry in items.try_iter()? {
        let entry = entry?;
        let (period, group_list): (Bound<'_, PyAny>, Bound<'_, PyAny>) =
            entry.extract().map_err(|_| {
                PyTypeError::new_err(format!(
                    "the associations of a subject are pairs of a period and a group list or \
                     None, and {} is not one",
                    shown(&entry, "that pair"),
                ))
            })?;
        let period_id = argument::<Period>(doc, &period)?;
        if associations.contains_key(&period_id) {
            return Err(PyValueError::new_err(format!(
                "the associations of a subject name {} twice",
                PeriodId::text(period_id),
            )));
        }
        let group_list_id = if group_list.is_none() {
            None
        } else {
            Some(argument::<GroupList>(doc, &group_list)?)
        };
        associations.insert(period_id, group_list_id);
    }

    Ok(associations)
}
