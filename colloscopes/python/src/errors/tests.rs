use super::*;

use pyo3::types::PyDict;

/// The interpreter these tests build their objects in
///
/// `Python::initialize` is idempotent and the tests of a file share a process,
/// so calling it here is enough — no module registration, since `get_type` and
/// the exception classes do not need one.
fn attach<T>(body: impl for<'py> FnOnce(Python<'py>) -> T) -> T {
    Python::initialize();
    Python::attach(body)
}

/// `{name: (payload,)}` — one wrapper variant, the way `payload` writes it
fn wrapping<'py>(py: Python<'py>, name: &str, inner: Bound<'py, PyAny>) -> Bound<'py, PyAny> {
    let dict = PyDict::new(py);
    dict.set_item(
        name,
        PyTuple::new(py, [inner]).expect("a one-element tuple"),
    )
    .expect("a dict takes a string key");
    dict.into_any()
}

/// A family `colloscopes/ops/` grows later still reaches the script, on the base class
///
/// The one case no script can produce, because producing it needs a family the
/// model does not have. It is also the whole of the structural promise: the
/// three levels are read off the shape, so only the *class* falls back — the
/// op, the case and the details come through unchanged.
#[test]
fn a_family_python_does_not_know_falls_back_to_the_base_class() {
    attach(|py| {
        let case = wrapping(py, "NoSuchRoom", 7u64.into_pyobject(py).unwrap().into_any());
        let op = wrapping(py, "AddRoom", case);
        let data = wrapping(py, "Rooms", op);

        let error = from_data(py, "Room ID 7 is invalid".to_string(), &data);
        let value = error.value(py);

        assert!(value.is_instance_of::<UpdateError>());
        assert_eq!(value.str().unwrap().to_string(), "Room ID 7 is invalid");
        assert_eq!(
            value
                .getattr("op")
                .unwrap()
                .extract::<Option<String>>()
                .unwrap(),
            Some("AddRoom".to_string())
        );
        assert_eq!(
            value
                .getattr("case")
                .unwrap()
                .extract::<Option<String>>()
                .unwrap(),
            Some("NoSuchRoom".to_string())
        );
        assert_eq!(
            value
                .getattr("details")
                .unwrap()
                .extract::<(u64,)>()
                .unwrap(),
            (7,)
        );
    });
}

/// A shape the walk cannot follow still carries the model's sentence
///
/// The walk stops where it stops and keeps what it reached: the deeper
/// attributes are `None` rather than a guess, and nothing panics.
#[test]
fn a_shape_the_walk_does_not_know_keeps_the_sentence() {
    attach(|py| {
        let data = 5u64.into_pyobject(py).unwrap().into_any();

        let error = from_data(py, "something went wrong".to_string(), &data);
        let value = error.value(py);

        assert!(value.is_instance_of::<UpdateError>());
        assert_eq!(value.str().unwrap().to_string(), "something went wrong");
        assert!(value.getattr("op").unwrap().is_none());
        assert!(value.getattr("case").unwrap().is_none());
        assert_eq!(
            value.getattr("details").unwrap().extract::<u64>().unwrap(),
            5
        );
    });
}

#[test]
fn duplicate_period_source_in_targets_maps_to_family_errors() {
    use crate::ids::IdClass as _;
    use collomatique_ops::{
        DuplicatePeriodAssociationsError, DuplicatePeriodPresenceError, GroupListsUpdateError,
        StudentsUpdateError, UpdateError as RawUpdateError,
    };
    use collomatique_state_colloscopes::ids::{Id as _, PeriodId as RawPeriodId};

    attach(|py| {
        let raw_period = unsafe { RawPeriodId::new(42) };
        let expected_period = crate::ids::PeriodId::wrap(raw_period);

        let group_lists_err =
            RawUpdateError::GroupLists(GroupListsUpdateError::DuplicatePeriodAssociations(
                DuplicatePeriodAssociationsError::SourceInTargets(raw_period),
            ));
        let py_err = refused(py, &group_lists_err);
        let value = py_err.value(py);
        assert!(value.is_instance_of::<GroupListsError>());
        assert!(value.is_instance_of::<UpdateError>());
        assert!(!value.str().unwrap().to_string().is_empty());
        assert_eq!(
            value
                .getattr("op")
                .unwrap()
                .extract::<Option<String>>()
                .unwrap(),
            Some("DuplicatePeriodAssociations".to_string())
        );
        assert_eq!(
            value
                .getattr("case")
                .unwrap()
                .extract::<Option<String>>()
                .unwrap(),
            Some("SourceInTargets".to_string())
        );
        let details = value.getattr("details").unwrap();
        let tuple = details.cast::<PyTuple>().unwrap();
        assert_eq!(tuple.len(), 1);
        assert_eq!(
            tuple
                .get_item(0)
                .unwrap()
                .cast::<crate::ids::PeriodId>()
                .unwrap()
                .get()
                .raw(),
            expected_period.raw()
        );

        let students_err = RawUpdateError::Students(StudentsUpdateError::DuplicatePeriodPresence(
            DuplicatePeriodPresenceError::SourceInTargets(raw_period),
        ));
        let py_err = refused(py, &students_err);
        let value = py_err.value(py);
        assert!(value.is_instance_of::<StudentsError>());
        assert!(value.is_instance_of::<UpdateError>());
        assert!(!value.str().unwrap().to_string().is_empty());
        assert_eq!(
            value
                .getattr("op")
                .unwrap()
                .extract::<Option<String>>()
                .unwrap(),
            Some("DuplicatePeriodPresence".to_string())
        );
        assert_eq!(
            value
                .getattr("case")
                .unwrap()
                .extract::<Option<String>>()
                .unwrap(),
            Some("SourceInTargets".to_string())
        );
        let details = value.getattr("details").unwrap();
        let tuple = details.cast::<PyTuple>().unwrap();
        assert_eq!(tuple.len(), 1);
        assert_eq!(
            tuple
                .get_item(0)
                .unwrap()
                .cast::<crate::ids::PeriodId>()
                .unwrap()
                .get()
                .raw(),
            expected_period.raw()
        );
    });
}

#[test]
fn assignments_duplicate_period_source_in_targets_maps_to_assignments_error() {
    use crate::ids::IdClass as _;
    use collomatique_ops::{
        AssignmentsUpdateError, DuplicatePeriodError, UpdateError as RawUpdateError,
    };
    use collomatique_state_colloscopes::ids::{Id as _, PeriodId as RawPeriodId};

    attach(|py| {
        let raw_period = unsafe { RawPeriodId::new(42) };
        let expected_period = crate::ids::PeriodId::wrap(raw_period);

        let assignments_err = RawUpdateError::Assignments(AssignmentsUpdateError::DuplicatePeriod(
            DuplicatePeriodError::SourceInTargets(raw_period),
        ));
        let py_err = refused(py, &assignments_err);
        let value = py_err.value(py);
        assert!(value.is_instance_of::<AssignmentsError>());
        assert!(value.is_instance_of::<UpdateError>());
        assert!(!value.str().unwrap().to_string().is_empty());
        assert_eq!(
            value
                .getattr("op")
                .unwrap()
                .extract::<Option<String>>()
                .unwrap(),
            Some("DuplicatePeriod".to_string())
        );
        assert_eq!(
            value
                .getattr("case")
                .unwrap()
                .extract::<Option<String>>()
                .unwrap(),
            Some("SourceInTargets".to_string())
        );
        let details = value.getattr("details").unwrap();
        let tuple = details.cast::<PyTuple>().unwrap();
        assert_eq!(tuple.len(), 1);
        assert_eq!(
            tuple
                .get_item(0)
                .unwrap()
                .cast::<crate::ids::PeriodId>()
                .unwrap()
                .get()
                .raw(),
            expected_period.raw()
        );
    });
}

#[test]
fn incompatibilities_duplicate_period_overrides_source_in_targets_maps_to_incompatibilities_error()
{
    use crate::ids::IdClass as _;
    use collomatique_ops::{
        DuplicatePeriodOverridesError, IncompatibilitiesUpdateError, UpdateError as RawUpdateError,
    };
    use collomatique_state_colloscopes::ids::{Id as _, PeriodId as RawPeriodId};

    attach(|py| {
        let raw_period = unsafe { RawPeriodId::new(42) };
        let expected_period = crate::ids::PeriodId::wrap(raw_period);

        let incompats_err = RawUpdateError::Incompatibilities(
            IncompatibilitiesUpdateError::DuplicatePeriodOverrides(
                DuplicatePeriodOverridesError::SourceInTargets(raw_period),
            ),
        );
        let py_err = refused(py, &incompats_err);
        let value = py_err.value(py);
        assert!(value.is_instance_of::<IncompatibilitiesError>());
        assert!(value.is_instance_of::<UpdateError>());
        assert!(!value.str().unwrap().to_string().is_empty());
        assert_eq!(
            value
                .getattr("op")
                .unwrap()
                .extract::<Option<String>>()
                .unwrap(),
            Some("DuplicatePeriodOverrides".to_string())
        );
        assert_eq!(
            value
                .getattr("case")
                .unwrap()
                .extract::<Option<String>>()
                .unwrap(),
            Some("SourceInTargets".to_string())
        );
        let details = value.getattr("details").unwrap();
        let tuple = details.cast::<PyTuple>().unwrap();
        assert_eq!(tuple.len(), 1);
        assert_eq!(
            tuple
                .get_item(0)
                .unwrap()
                .cast::<crate::ids::PeriodId>()
                .unwrap()
                .get()
                .raw(),
            expected_period.raw()
        );
    });
}

#[test]
fn incompatibilities_set_student_period_levels_student_not_assigned_maps_to_incompatibilities_error()
 {
    use crate::ids::IdClass as _;
    use collomatique_ops::{
        IncompatibilitiesUpdateError, SetStudentPeriodLevelsError, UpdateError as RawUpdateError,
    };
    use collomatique_state_colloscopes::ids::{
        Id as _, PeriodId as RawPeriodId, StudentId as RawStudentId, SubjectId as RawSubjectId,
    };

    attach(|py| {
        let raw_period = unsafe { RawPeriodId::new(11) };
        let raw_student = unsafe { RawStudentId::new(22) };
        let raw_subject = unsafe { RawSubjectId::new(33) };

        let incompats_err = RawUpdateError::Incompatibilities(
            IncompatibilitiesUpdateError::SetStudentPeriodLevels(
                SetStudentPeriodLevelsError::StudentNotAssigned(
                    raw_period,
                    raw_student,
                    raw_subject,
                ),
            ),
        );
        let py_err = refused(py, &incompats_err);
        let value = py_err.value(py);
        assert!(value.is_instance_of::<IncompatibilitiesError>());
        assert!(value.is_instance_of::<UpdateError>());
        assert!(!value.str().unwrap().to_string().is_empty());
        assert_eq!(
            value
                .getattr("op")
                .unwrap()
                .extract::<Option<String>>()
                .unwrap(),
            Some("SetStudentPeriodLevels".to_string())
        );
        assert_eq!(
            value
                .getattr("case")
                .unwrap()
                .extract::<Option<String>>()
                .unwrap(),
            Some("StudentNotAssigned".to_string())
        );
        let details = value.getattr("details").unwrap();
        let tuple = details.cast::<PyTuple>().unwrap();
        assert_eq!(tuple.len(), 3);
        assert_eq!(
            tuple
                .get_item(0)
                .unwrap()
                .cast::<crate::ids::PeriodId>()
                .unwrap()
                .get()
                .raw(),
            crate::ids::PeriodId::wrap(raw_period).raw()
        );
        assert_eq!(
            tuple
                .get_item(1)
                .unwrap()
                .cast::<crate::ids::StudentId>()
                .unwrap()
                .get()
                .raw(),
            crate::ids::StudentId::wrap(raw_student).raw()
        );
        assert_eq!(
            tuple
                .get_item(2)
                .unwrap()
                .cast::<crate::ids::SubjectId>()
                .unwrap()
                .get()
                .raw(),
            crate::ids::SubjectId::wrap(raw_subject).raw()
        );
    });
}
