//! In-process HiGHS domain integration tests and comparative benchmarks for
//! `collomatique_constraints_colloscopes::solve_configured_ir_cooperative*`.
//!
//! Run default functional tests:
//! ```bash
//! cargo test -p collomatique-constraints-colloscopes --test ir_coop_real -- --nocapture
//! ```
//!
//! Run side-by-side comparative benchmarks (`HeuristicOnly` vs `ExactOnly` vs `HybridCooperative`):
//! ```bash
//! cargo test --release -p collomatique-constraints-colloscopes --test ir_coop_real bench_highs_cooperative -- --ignored --nocapture
//! ```

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::num::NonZeroU32;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use collomatique_constraints_colloscopes::{
    BuildMode, ColloscopeEvaluator, ColloscopeParetoAxis, CompiledEvaluator,
    ConfiguredColloscopeEvaluator, ConfiguredIrModel, CooperativeConfig, CooperativeEvent,
    DEFAULT_HEURISTIC_AFFINITY, DEFAULT_HIGHS_AFFINITY, EngineMode, EngineSlotPlan, ExactPhase,
    ExactTelemetry, GroupListRecompute, ParetoArchive, ParetoPlan, ParetoRole, SolveConfig,
    allocate_threads_by_affinity, available_cpus, build_colloscope_pareto_plan,
    build_ir_epoch_plan, decode_ir_solution, format_pareto_axis_highlights, label_pareto_archive,
    resolve_auto_total_slots, solve_configured_ir_cooperative,
    solve_configured_ir_cooperative_with_events, solve_configured_ir_cooperative_with_telemetry,
};
use collomatique_ir_solver::{
    CancelToken, IncumbentSource, IrSolverEvent, SolveOutcome, SolveStatus,
};
use collomatique_state::{AppState, traits::Manager};
use collomatique_state_colloscopes::balancing::BalancingOptions;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
use collomatique_state_colloscopes::ids::{GroupListId, StudentId};
use collomatique_state_colloscopes::incompats::Incompatibility;
use collomatique_state_colloscopes::settings::Limits;
use collomatique_state_colloscopes::slots::Slot;
use collomatique_state_colloscopes::soft_param::SoftParam;
use collomatique_state_colloscopes::students::Student;
use collomatique_state_colloscopes::teachers::Teacher;
use collomatique_state_colloscopes::week_patterns::WeekPattern;
use collomatique_state_colloscopes::weeks::WeekDesc;
use collomatique_state_colloscopes::{
    AssignmentOp, BalancingOp, Data, GroupListOp, IncompatLevel, IncompatOp, InnerData, NewId,
    NonEmptyRangeInclusive, Op, PeriodOp, SettingsOp, SlotOp, StudentOp, Subject,
    SubjectInterrogationParameters, SubjectOp, SubjectParameters, SubjectPeriodicity, TeacherOp,
    WeekOp, WeekPatternOp,
};
use collomatique_storage::deserialize_data;
use collomatique_time::{NonZeroMinutes, SlotStart, SlotWithDuration, Weekday, WholeMinuteTime};

// ---------------------------------------------------------------------------
// Document loaders & synthetic class builders
// ---------------------------------------------------------------------------

macro_rules! apply_new {
    ($app:expr, $op:expr, $variant:path, $msg:expr) => {{
        match $app.apply($op, $msg.into()).expect($msg) {
            Some($variant(id)) => id,
            other => panic!("{}: unexpected id {:?}", $msg, other),
        }
    }};
}

macro_rules! apply_ok {
    ($app:expr, $op:expr, $msg:expr) => {{
        $app.apply($op, $msg.into()).expect($msg);
    }};
}

fn nz(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).unwrap()
}

fn ner(range: RangeInclusive<NonZeroU32>) -> NonEmptyRangeInclusive<NonZeroU32> {
    NonEmptyRangeInclusive::try_from(range).unwrap()
}

fn hard<T>(value: T) -> SoftParam<T> {
    SoftParam { soft: false, value }
}

fn soft<T>(value: T) -> SoftParam<T> {
    SoftParam { soft: true, value }
}

fn build_infeasible_single_slot_fixture() -> InnerData {
    let base_inner = load_fixture("single_teacher_single_slot.collomatique");
    let mut app: AppState<Data, String> =
        AppState::new(Data::from_inner_data(base_inner).expect("fixture is valid Data"));
    let (subj_id, mut subj) = app
        .get_data()
        .get_inner_data()
        .params
        .subjects
        .ordered_subject_list
        .iter()
        .find(|(_, s)| s.parameters.interrogation_parameters.is_some())
        .map(|(id, s)| (id, s.clone()))
        .expect("fixture must have an interrogated subject");
    subj.parameters
        .interrogation_parameters
        .as_mut()
        .unwrap()
        .periodicity = SubjectPeriodicity::AmountInYear {
        interrogation_count_in_year: NonEmptyRangeInclusive::try_from(500..=500).unwrap(),
        minimum_week_separation: 0,
    };
    app.apply(
        Op::Subject(SubjectOp::Update(subj_id, subj)),
        "make infeasible".into(),
    )
    .expect("SubjectOp::Update succeeds");
    app.get_data().get_inner_data().clone()
}

fn load_hogwarts() -> InnerData {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/hogwarts.collomatique");
    let content = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let (inner, _caveats) = deserialize_data(&content).expect("hogwarts should deserialize");
    inner
}

fn load_fixture(name: &str) -> InnerData {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let content = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let (inner, _caveats) =
        deserialize_data(&content).unwrap_or_else(|e| panic!("cannot decode {name}: {e}"));
    inner
}

fn attach_default_group_list_if_empty(inner: InnerData) -> InnerData {
    if !inner.params.group_lists.group_list_map.is_empty() {
        return inner;
    }
    let mut app: AppState<Data, String> =
        AppState::new(Data::from_inner_data(inner).expect("fixture is valid Data"));
    let student_ids: Vec<StudentId> = app
        .get_data()
        .get_inner_data()
        .params
        .students
        .student_map
        .keys()
        .collect();
    let max_students = NonZeroU32::new(student_ids.len().max(1) as u32).unwrap();
    let gl = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(GroupList::from_params(
            GroupListParameters {
                name: "Groupe unique".into(),
                students_per_group: ner(nz(1)..=max_students),
                group_names: vec![None],
            },
        ))),
        NewId::GroupListId,
        "add default group list"
    );
    let periods: Vec<_> = app
        .get_data()
        .get_inner_data()
        .params
        .periods
        .period_ids()
        .collect();
    let subjects: Vec<_> = app
        .get_data()
        .get_inner_data()
        .params
        .subjects
        .ordered_subject_list
        .iter()
        .filter(|(_, s)| s.parameters.interrogation_parameters.is_some())
        .map(|(id, _)| id)
        .collect();
    for p in periods {
        for &s in &subjects {
            apply_ok!(
                app,
                Op::GroupList(GroupListOp::AssignToSubject(p, s, Some(gl))),
                "assign default group list"
            );
        }
    }
    let mut result = app.get_data().get_inner_data().clone();
    let placements: BTreeMap<_, _> = student_ids.into_iter().map(|s| (s, 0u32)).collect();
    result.colloscope.set_group_list(gl, placements);
    result
}

fn build_large_synthetic_class() -> InnerData {
    let mut app: AppState<Data, String> = AppState::new(Data::new());

    let mut periods = Vec::new();
    let mut all_weeks = Vec::new();
    let mut prev_p = None;
    for _ in 0..3 {
        let p = match prev_p {
            None => apply_new!(
                app,
                Op::Period(PeriodOp::AddFront),
                NewId::PeriodId,
                "period"
            ),
            Some(prev) => apply_new!(
                app,
                Op::Period(PeriodOp::AddAfter(prev)),
                NewId::PeriodId,
                "period"
            ),
        };
        periods.push(p);
        prev_p = Some(p);

        let mut prev_w = None;
        for _ in 0..10 {
            let w = match prev_w {
                None => apply_new!(
                    app,
                    Op::Week(WeekOp::AddFront(p, WeekDesc::new(true))),
                    NewId::WeekId,
                    "week"
                ),
                Some(prev) => apply_new!(
                    app,
                    Op::Week(WeekOp::AddAfter(prev, WeekDesc::new(true))),
                    NewId::WeekId,
                    "week"
                ),
            };
            all_weeks.push(w);
            prev_w = Some(w);
        }
    }

    let mut students = Vec::with_capacity(48);
    for _ in 0..48 {
        let s = apply_new!(
            app,
            Op::Student(StudentOp::Add(Student::default())),
            NewId::StudentId,
            "student"
        );
        students.push(s);
    }
    let all_students: BTreeSet<_> = students.iter().copied().collect();

    let gl = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(GroupList::from_params(
            GroupListParameters {
                name: "Classe".into(),
                students_per_group: ner(nz(3)..=nz(3)),
                group_names: vec![None; 16],
            },
        ))),
        NewId::GroupListId,
        "gl"
    );

    let weekdays = [
        chrono::Weekday::Mon,
        chrono::Weekday::Tue,
        chrono::Weekday::Wed,
        chrono::Weekday::Thu,
        chrono::Weekday::Fri,
    ];

    let mut slots_by_subject = Vec::with_capacity(5);
    let mut prev_subj = None;

    for s_idx in 0..5 {
        let subj = apply_new!(
            app,
            Op::Subject(SubjectOp::AddAfter(
                prev_subj,
                Subject {
                    parameters: SubjectParameters {
                        name: format!("Subject{s_idx}"),
                        interrogation_parameters: Some(SubjectInterrogationParameters {
                            students_per_group: ner(nz(3)..=nz(3)),
                            groups_per_interrogation: ner(nz(1)..=nz(1)),
                            duration: NonZeroMinutes::new(60).unwrap(),
                            take_duration_into_account: true,
                            periodicity: SubjectPeriodicity::ExactlyPeriodic {
                                periodicity_in_weeks: nz(2),
                            },
                        }),
                    },
                    excluded_periods: BTreeSet::new(),
                    week_pattern: None,
                },
            )),
            NewId::SubjectId,
            "subject"
        );
        prev_subj = Some(subj);

        apply_ok!(
            app,
            Op::Balancing(BalancingOp::SetSubject(
                subj,
                Some(BalancingOptions {
                    avoid_twice_in_a_row: Some(hard(())),
                    year_teacher_rotation: false,
                    period_teacher_rotation: false,
                    teacher_rotation: Some(hard(())),
                    slot_rotation: None,
                }),
            )),
            "balancing"
        );

        let mut teachers = Vec::with_capacity(4);
        for _ in 0..4 {
            let t = apply_new!(
                app,
                Op::Teacher(TeacherOp::Add(Teacher {
                    desc: Default::default(),
                    subjects: BTreeSet::from([subj]),
                })),
                NewId::TeacherId,
                "teacher"
            );
            teachers.push(t);
        }

        let mut subj_slots = Vec::with_capacity(8);
        let mut prev_slot = None;
        for sl_idx in 0..8 {
            let t = teachers[sl_idx % teachers.len()];
            let day = weekdays[(s_idx + sl_idx) % weekdays.len()];
            let hour = 8 + ((s_idx * 2 + sl_idx) % 10) as u32;
            let sl = apply_new!(
                app,
                Op::Slot(SlotOp::AddAfter(
                    prev_slot,
                    Slot {
                        subject_id: subj,
                        teacher_id: t,
                        start_time: SlotStart {
                            weekday: Weekday(day),
                            start_time: WholeMinuteTime::new(
                                chrono::NaiveTime::from_hms_opt(hour, 0, 0).unwrap(),
                            )
                            .unwrap(),
                        },
                        extra_info: String::new(),
                        week_pattern: None,
                        cost: 0,
                    },
                )),
                NewId::SlotId,
                "slot"
            );
            subj_slots.push(sl);
            prev_slot = Some(sl);
        }
        slots_by_subject.push(subj_slots);

        for &p in &periods {
            apply_ok!(
                app,
                Op::Assignment(AssignmentOp::SetRow(p, subj, all_students.clone())),
                "assign"
            );
            apply_ok!(
                app,
                Op::GroupList(GroupListOp::AssignToSubject(p, subj, Some(gl))),
                "assoc"
            );
        }
    }

    let params = app.get_data().get_inner_data().params.clone();
    let mut colloscope = Colloscope::default();
    let placements: BTreeMap<_, _> = students
        .iter()
        .enumerate()
        .map(|(i, &st)| (st, (i / 3) as u32))
        .collect();
    colloscope.set_group_list(gl, placements);

    for (s_idx, subj_slots) in slots_by_subject.iter().enumerate() {
        for (w_idx, &week_id) in all_weeks.iter().enumerate() {
            let parity = w_idx % 2;
            for (sl_idx, &slot_id) in subj_slots.iter().enumerate() {
                let g = ((sl_idx * 2 + parity + w_idx / 2 + s_idx) % 16) as u32;
                colloscope.set_interrogation(slot_id, week_id, BTreeSet::from([g]));
            }
        }
    }

    InnerData {
        params,
        colloscope,
        ..Default::default()
    }
}

fn build_tight_coupled_synthetic_class() -> InnerData {
    let mut app: AppState<Data, String> = AppState::new(Data::new());

    let mut periods = Vec::with_capacity(2);
    let mut all_weeks = Vec::with_capacity(20);
    let mut prev_p = None;
    for _ in 0..2 {
        let p = match prev_p {
            None => apply_new!(
                app,
                Op::Period(PeriodOp::AddFront),
                NewId::PeriodId,
                "period"
            ),
            Some(prev) => apply_new!(
                app,
                Op::Period(PeriodOp::AddAfter(prev)),
                NewId::PeriodId,
                "period"
            ),
        };
        periods.push(p);
        prev_p = Some(p);

        let mut prev_w = None;
        for _ in 0..10 {
            let w = match prev_w {
                None => apply_new!(
                    app,
                    Op::Week(WeekOp::AddFront(p, WeekDesc::new(true))),
                    NewId::WeekId,
                    "week"
                ),
                Some(prev) => apply_new!(
                    app,
                    Op::Week(WeekOp::AddAfter(prev, WeekDesc::new(true))),
                    NewId::WeekId,
                    "week"
                ),
            };
            all_weeks.push(w);
            prev_w = Some(w);
        }
    }

    let pause_pattern = apply_new!(
        app,
        Op::WeekPattern(WeekPatternOp::Add(WeekPattern {
            name: "Pause mi-annee".into(),
            excluded_weeks: BTreeSet::from([all_weeks[9]]),
        })),
        NewId::WeekPatternId,
        "pause week pattern"
    );

    let mut students = Vec::with_capacity(33);
    for _ in 0..33 {
        let s = apply_new!(
            app,
            Op::Student(StudentOp::Add(Student::default())),
            NewId::StudentId,
            "student"
        );
        students.push(s);
    }
    let all_students: BTreeSet<_> = students.iter().copied().collect();

    let gl = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(GroupList::from_params(
            GroupListParameters {
                name: "Classe".into(),
                students_per_group: ner(nz(3)..=nz(3)),
                group_names: vec![None; 11],
            },
        ))),
        NewId::GroupListId,
        "group list"
    );

    let four_days = [
        chrono::Weekday::Mon,
        chrono::Weekday::Tue,
        chrono::Weekday::Wed,
        chrono::Weekday::Thu,
    ];
    let slot_schedule: [(usize, usize, u32); 6] = [
        (0, 0, 17),
        (0, 2, 17),
        (1, 1, 17),
        (1, 3, 17),
        (2, 0, 18),
        (2, 1, 18),
    ];

    let mut prev_subj = None;
    for s_idx in 0..4 {
        let subj = apply_new!(
            app,
            Op::Subject(SubjectOp::AddAfter(
                prev_subj,
                Subject {
                    parameters: SubjectParameters {
                        name: format!("Subject{s_idx}"),
                        interrogation_parameters: Some(SubjectInterrogationParameters {
                            students_per_group: ner(nz(3)..=nz(3)),
                            groups_per_interrogation: ner(nz(1)..=nz(1)),
                            duration: NonZeroMinutes::new(60).unwrap(),
                            take_duration_into_account: true,
                            periodicity: SubjectPeriodicity::ExactlyPeriodic {
                                periodicity_in_weeks: nz(2),
                            },
                        }),
                    },
                    excluded_periods: BTreeSet::new(),
                    week_pattern: if s_idx == 1 {
                        Some(pause_pattern)
                    } else {
                        None
                    },
                },
            )),
            NewId::SubjectId,
            "subject"
        );
        prev_subj = Some(subj);

        apply_ok!(
            app,
            Op::Balancing(BalancingOp::SetSubject(
                subj,
                Some(BalancingOptions {
                    avoid_twice_in_a_row: Some(hard(())),
                    year_teacher_rotation: true,
                    period_teacher_rotation: false,
                    teacher_rotation: Some(hard(())),
                    slot_rotation: None,
                }),
            )),
            "balancing"
        );

        let mut teachers = Vec::with_capacity(3);
        for _ in 0..3 {
            let t = apply_new!(
                app,
                Op::Teacher(TeacherOp::Add(Teacher {
                    desc: Default::default(),
                    subjects: BTreeSet::from([subj]),
                })),
                NewId::TeacherId,
                "teacher"
            );
            teachers.push(t);
        }

        let mut prev_slot = None;
        for &(t_idx, day_offset, hour) in &slot_schedule {
            let day = four_days[(day_offset + s_idx) % four_days.len()];
            let sl = apply_new!(
                app,
                Op::Slot(SlotOp::AddAfter(
                    prev_slot,
                    Slot {
                        subject_id: subj,
                        teacher_id: teachers[t_idx],
                        start_time: SlotStart {
                            weekday: Weekday(day),
                            start_time: WholeMinuteTime::new(
                                chrono::NaiveTime::from_hms_opt(hour, 0, 0).unwrap(),
                            )
                            .unwrap(),
                        },
                        extra_info: String::new(),
                        week_pattern: None,
                        cost: 0,
                    },
                )),
                NewId::SlotId,
                "slot"
            );
            prev_slot = Some(sl);
        }

        for &p in &periods {
            apply_ok!(
                app,
                Op::Assignment(AssignmentOp::SetRow(p, subj, all_students.clone())),
                "assign subject"
            );
            apply_ok!(
                app,
                Op::GroupList(GroupListOp::AssignToSubject(p, subj, Some(gl))),
                "assoc group list"
            );
        }
    }

    apply_ok!(
        app,
        Op::Settings(SettingsOp::SetGlobal(Limits {
            interrogations_per_week_min: None,
            interrogations_per_week_max: None,
            max_interrogations_per_day: Some(hard(nz(1))),
        })),
        "global daily limit"
    );

    let option_specs: [(&str, usize, chrono::Weekday, u32); 3] = [
        ("OptionA", 0, chrono::Weekday::Mon, 17),
        ("OptionB", 1, chrono::Weekday::Tue, 17),
        ("OptionC", 2, chrono::Weekday::Mon, 18),
    ];
    for (opt_name, group_idx, day, hour) in option_specs {
        let opt_subj = apply_new!(
            app,
            Op::Subject(SubjectOp::AddAfter(
                prev_subj,
                Subject {
                    parameters: SubjectParameters {
                        name: opt_name.into(),
                        interrogation_parameters: None,
                    },
                    excluded_periods: BTreeSet::new(),
                    week_pattern: None,
                },
            )),
            NewId::SubjectId,
            "option subject"
        );
        prev_subj = Some(opt_subj);

        let group_students: BTreeSet<_> = students[(group_idx * 3)..((group_idx + 1) * 3)]
            .iter()
            .copied()
            .collect();
        for &p in &periods {
            apply_ok!(
                app,
                Op::Assignment(AssignmentOp::SetRow(p, opt_subj, group_students.clone())),
                "assign option subject"
            );
        }

        let incompat_window = SlotWithDuration::new(
            SlotStart {
                weekday: Weekday(day),
                start_time: WholeMinuteTime::new(
                    chrono::NaiveTime::from_hms_opt(hour, 0, 0).unwrap(),
                )
                .unwrap(),
            },
            NonZeroMinutes::new(60).unwrap(),
        )
        .unwrap();
        apply_ok!(
            app,
            Op::Incompat(IncompatOp::Add(Incompatibility {
                subject_id: opt_subj,
                name: format!("Incompat {opt_name}"),
                slots: vec![incompat_window],
                minimum_free_slots: nz(1),
                week_pattern_id: None,
                level: IncompatLevel::Hard,
            })),
            "add hard incompat"
        );
    }

    let params = app.get_data().get_inner_data().params.clone();
    let mut colloscope = Colloscope::default();
    let placements: BTreeMap<_, _> = students
        .iter()
        .enumerate()
        .map(|(i, &st)| (st, (i / 3) as u32))
        .collect();
    colloscope.set_group_list(gl, placements);

    InnerData {
        params,
        colloscope,
        ..Default::default()
    }
}

/// Build a synthetic colloscope with rich soft-constraint optimization trade-offs
/// (differentiated slot costs, soft balancing/rotations, soft daily/weekly limits,
/// and soft student incompatibilities) producing a positive optimal objective and
/// non-trivial LP-IP gap.
fn build_soft_synthetic_class(
    num_weeks: usize,
    num_subjects: usize,
    num_groups: usize,
    slots_per_subject: usize,
) -> InnerData {
    let mut app: AppState<Data, String> = AppState::new(Data::new());

    let p = apply_new!(
        app,
        Op::Period(PeriodOp::AddFront),
        NewId::PeriodId,
        "period"
    );
    let mut prev_w = None;
    for _ in 0..num_weeks {
        let w = match prev_w {
            None => apply_new!(
                app,
                Op::Week(WeekOp::AddFront(p, WeekDesc::new(true))),
                NewId::WeekId,
                "week"
            ),
            Some(prev) => apply_new!(
                app,
                Op::Week(WeekOp::AddAfter(prev, WeekDesc::new(true))),
                NewId::WeekId,
                "week"
            ),
        };
        prev_w = Some(w);
    }

    let num_students = num_groups * 3;
    let mut students = Vec::with_capacity(num_students);
    for _ in 0..num_students {
        let s = apply_new!(
            app,
            Op::Student(StudentOp::Add(Student::default())),
            NewId::StudentId,
            "student"
        );
        students.push(s);
    }
    let all_students: BTreeSet<_> = students.iter().copied().collect();

    let gl = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(GroupList::from_params(
            GroupListParameters {
                name: "Classe".into(),
                students_per_group: ner(nz(3)..=nz(3)),
                group_names: vec![None; num_groups],
            },
        ))),
        NewId::GroupListId,
        "group list"
    );

    let weekdays = [
        chrono::Weekday::Mon,
        chrono::Weekday::Tue,
        chrono::Weekday::Wed,
        chrono::Weekday::Thu,
        chrono::Weekday::Fri,
    ];
    let hours = [17u32, 18u32];

    let mut prev_subj = None;
    let num_teachers = (slots_per_subject / 2).max(2);
    for s_idx in 0..num_subjects {
        let subj = apply_new!(
            app,
            Op::Subject(SubjectOp::AddAfter(
                prev_subj,
                Subject {
                    parameters: SubjectParameters {
                        name: format!("SoftSubject{s_idx}"),
                        interrogation_parameters: Some(SubjectInterrogationParameters {
                            students_per_group: ner(nz(3)..=nz(3)),
                            groups_per_interrogation: ner(nz(1)..=nz(1)),
                            duration: NonZeroMinutes::new(60).unwrap(),
                            take_duration_into_account: true,
                            periodicity: SubjectPeriodicity::ExactlyPeriodic {
                                periodicity_in_weeks: nz(2),
                            },
                        }),
                    },
                    excluded_periods: BTreeSet::new(),
                    week_pattern: None,
                },
            )),
            NewId::SubjectId,
            "subject"
        );
        prev_subj = Some(subj);

        apply_ok!(
            app,
            Op::Balancing(BalancingOp::SetSubject(
                subj,
                Some(BalancingOptions {
                    avoid_twice_in_a_row: Some(soft(())),
                    year_teacher_rotation: true,
                    period_teacher_rotation: false,
                    teacher_rotation: Some(soft(())),
                    slot_rotation: Some(soft(())),
                }),
            )),
            "soft balancing"
        );

        let mut teachers = Vec::with_capacity(num_teachers);
        for _ in 0..num_teachers {
            let t = apply_new!(
                app,
                Op::Teacher(TeacherOp::Add(Teacher {
                    desc: Default::default(),
                    subjects: BTreeSet::from([subj]),
                })),
                NewId::TeacherId,
                "teacher"
            );
            teachers.push(t);
        }

        let mut prev_slot = None;
        for sl_idx in 0..slots_per_subject {
            let t = teachers[sl_idx % teachers.len()];
            // Deliberately concentrate slots on overlapping days/hours across subjects
            // so daily limits, soft incompatibilities, slot costs, and rotations compete.
            let day = weekdays[(sl_idx + s_idx) % 4];
            let hour = hours[(sl_idx / 2 + s_idx) % hours.len()];
            let cost = match sl_idx {
                0 => 1,
                1 => 2,
                2 => 4,
                _ => 7 + (sl_idx as i32) * 2,
            };
            let sl = apply_new!(
                app,
                Op::Slot(SlotOp::AddAfter(
                    prev_slot,
                    Slot {
                        subject_id: subj,
                        teacher_id: t,
                        start_time: SlotStart {
                            weekday: Weekday(day),
                            start_time: WholeMinuteTime::new(
                                chrono::NaiveTime::from_hms_opt(hour, 0, 0).unwrap(),
                            )
                            .unwrap(),
                        },
                        extra_info: String::new(),
                        week_pattern: None,
                        cost,
                    },
                )),
                NewId::SlotId,
                "slot"
            );
            prev_slot = Some(sl);
        }

        apply_ok!(
            app,
            Op::Assignment(AssignmentOp::SetRow(p, subj, all_students.clone())),
            "assign subject"
        );
        apply_ok!(
            app,
            Op::GroupList(GroupListOp::AssignToSubject(p, subj, Some(gl))),
            "assoc group list"
        );
    }

    // Soft global daily and weekly limits create cross-subject coupling and unavoidable
    // integer trade-offs.
    apply_ok!(
        app,
        Op::Settings(SettingsOp::SetGlobal(Limits {
            interrogations_per_week_min: None,
            interrogations_per_week_max: Some(soft(1)),
            max_interrogations_per_day: Some(soft(nz(1))),
        })),
        "soft global limits"
    );

    // Soft incompatibilities on the cheapest slots for overlapping student subsets.
    let soft_incompat_specs: [(&str, usize, usize, chrono::Weekday, u32); 3] = [
        ("SoftOptA", 0, num_groups / 2, chrono::Weekday::Mon, 17),
        (
            "SoftOptB",
            num_groups / 3,
            num_groups,
            chrono::Weekday::Tue,
            17,
        ),
        (
            "SoftOptC",
            1,
            (num_groups * 2 / 3).max(2),
            chrono::Weekday::Wed,
            18,
        ),
    ];
    for (opt_name, g_start, g_end, day, hour) in soft_incompat_specs {
        let opt_subj = apply_new!(
            app,
            Op::Subject(SubjectOp::AddAfter(
                prev_subj,
                Subject {
                    parameters: SubjectParameters {
                        name: opt_name.into(),
                        interrogation_parameters: None,
                    },
                    excluded_periods: BTreeSet::new(),
                    week_pattern: None,
                },
            )),
            NewId::SubjectId,
            "soft option subject"
        );
        prev_subj = Some(opt_subj);

        let group_students: BTreeSet<_> = students[(g_start * 3)..(g_end.min(num_groups) * 3)]
            .iter()
            .copied()
            .collect();
        apply_ok!(
            app,
            Op::Assignment(AssignmentOp::SetRow(p, opt_subj, group_students)),
            "assign soft option"
        );

        let incompat_window = SlotWithDuration::new(
            SlotStart {
                weekday: Weekday(day),
                start_time: WholeMinuteTime::new(
                    chrono::NaiveTime::from_hms_opt(hour, 0, 0).unwrap(),
                )
                .unwrap(),
            },
            NonZeroMinutes::new(60).unwrap(),
        )
        .unwrap();
        apply_ok!(
            app,
            Op::Incompat(IncompatOp::Add(Incompatibility {
                subject_id: opt_subj,
                name: format!("SoftIncompat {opt_name}"),
                slots: vec![incompat_window],
                minimum_free_slots: nz(1),
                week_pattern_id: None,
                level: IncompatLevel::Soft,
            })),
            "add soft incompat"
        );
    }

    let params = app.get_data().get_inner_data().params.clone();
    let mut colloscope = Colloscope::default();
    let placements: BTreeMap<_, _> = students
        .iter()
        .enumerate()
        .map(|(i, &st)| (st, (i / 3) as u32))
        .collect();
    colloscope.set_group_list(gl, placements);

    InnerData {
        params,
        colloscope,
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// Verification helpers
// ---------------------------------------------------------------------------

fn verify_colloscope_solution(
    label: &str,
    params: &Parameters,
    ir: &ConfiguredIrModel,
    fixed_groups: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    base_values: &[i64],
    reported_obj: f64,
    best_bound: Option<f64>,
) {
    // 1. Exact CompiledEvaluator verification on the IR assignment.
    let compiled = CompiledEvaluator::from_model(ir);
    let mut scratch = compiled.new_scratch();
    assert_eq!(
        compiled.is_feasible(base_values, &mut scratch),
        Ok(true),
        "{label}: CompiledEvaluator reported infeasible IR solution"
    );
    let exact_obj = compiled
        .eval_objective(base_values, &mut scratch)
        .unwrap_or_else(|e| panic!("{label}: eval_objective failed: {e:?}"));
    assert!(
        (exact_obj - reported_obj).abs() < 1e-6,
        "{label}: CompiledEvaluator score ({exact_obj}) != reported objective ({reported_obj})"
    );

    // 2. Dual bound coherence (`best_bound <= best_objective + 1e-6`).
    if let Some(bound) = best_bound {
        assert!(
            bound.is_finite(),
            "{label}: best_bound must be finite, got {bound}"
        );
        assert!(
            bound <= reported_obj + 1e-6,
            "{label}: incoherent dual bound ({bound}) > best_objective ({reported_obj})"
        );
    }

    // 3. Decode to domain Colloscope & check 0 violations via ConfiguredColloscopeEvaluator.
    let colloscope = decode_ir_solution(params, ir, fixed_groups, base_values)
        .unwrap_or_else(|| panic!("{label}: decode_ir_solution returned None"));

    let cfg_eval = ConfiguredColloscopeEvaluator::new(params, ir, fixed_groups);
    cfg_eval
        .validate_compatible(params, &colloscope, fixed_groups)
        .unwrap_or_else(|e| panic!("{label}: incompatible colloscope: {e:?}"));
    let cfg_blame = cfg_eval.check(&colloscope);
    assert!(
        cfg_blame.is_empty(),
        "{label}: ConfiguredColloscopeEvaluator found {} violations: {:?}",
        cfg_blame.len(),
        cfg_blame.iter().take(5).collect::<Vec<_>>()
    );

    // 4. Independent full-model verification via ColloscopeEvaluator(BuildMode::Full).
    let full_eval = ColloscopeEvaluator::new_with_mode(params, BuildMode::Full);
    let full_blame = full_eval.check(&colloscope);
    assert!(
        full_blame.is_empty(),
        "{label}: ColloscopeEvaluator(BuildMode::Full) found {} violations: {:?}",
        full_blame.len(),
        full_blame.iter().take(5).collect::<Vec<_>>()
    );
}

fn assert_event_stream_invariants(label: &str, events: &[IrSolverEvent], outcome: &SolveOutcome) {
    let mut inc_objs = Vec::new();
    let mut finished_count = 0usize;

    for ev in events {
        match ev {
            IrSolverEvent::Incumbent(inc) => inc_objs.push(inc.objective),
            IrSolverEvent::Finished(out) => {
                finished_count += 1;
                assert_eq!(out.status, outcome.status, "{label}: Finished status");
                assert_eq!(
                    out.best_solution.as_ref().map(|s| s.objective),
                    outcome.best_solution.as_ref().map(|s| s.objective),
                    "{label}: Finished best_solution objective"
                );
            }
            IrSolverEvent::Snapshot(_) | IrSolverEvent::ParetoArchive(_) => {}
        }
    }

    assert_eq!(
        finished_count, 1,
        "{label}: expected exactly one Finished event"
    );
    assert!(
        matches!(events.last(), Some(IrSolverEvent::Finished(_))),
        "{label}: Finished must be the last event"
    );
    for pair in inc_objs.windows(2) {
        assert!(
            pair[1] < pair[0] - 1e-9,
            "{label}: Incumbent stream must strictly decrease: {inc_objs:?}"
        );
    }
    if let Some(best) = outcome.best_solution.as_ref() {
        let last_inc = inc_objs
            .last()
            .copied()
            .unwrap_or_else(|| panic!("{label}: missing Incumbent event for best_solution"));
        assert!(
            (last_inc - best.objective).abs() < 1e-9,
            "{label}: last Incumbent ({last_inc}) != outcome best ({})",
            best.objective
        );
    }
}

fn dedup_phases(statuses: &[ExactTelemetry]) -> Vec<ExactPhase> {
    let mut seq = Vec::new();
    for st in statuses {
        if seq.last().copied() != Some(st.phase) {
            seq.push(st.phase);
        }
    }
    seq
}

fn assert_normalized_non_empty_exact_logs(label: &str, events: &[CooperativeEvent]) -> usize {
    let log_lines: Vec<&str> = events
        .iter()
        .filter_map(|ev| match ev {
            CooperativeEvent::ExactLogLines(lines) => Some(lines.iter().map(String::as_str)),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(
        !log_lines.is_empty(),
        "{label}: expected non-empty ExactLogLines when exact_disable_logging == false"
    );
    assert!(
        log_lines.iter().any(|l| !l.trim().is_empty()),
        "{label}: expected at least one non-blank exact-solver console line"
    );
    for line in &log_lines {
        assert!(
            !line.contains('\r') && !line.contains('\n'),
            "{label}: normalized log line must not contain CR/LF: {line:?}"
        );
        assert!(
            !line.contains("\x1b["),
            "{label}: normalized log line must not contain ANSI CSI: {line:?}"
        );
    }
    log_lines.len()
}

fn assert_eval_objective_by_tag_matches(
    label: &str,
    ir: &ConfiguredIrModel,
    base_values: &[i64],
    expected_obj: f64,
    require_non_empty: bool,
) {
    let compiled = CompiledEvaluator::from_model(ir);
    let mut scratch = compiled.new_scratch();
    let by_tag = compiled
        .eval_objective_by_tag(base_values, &mut scratch)
        .unwrap_or_else(|e| panic!("{label}: eval_objective_by_tag failed: {e:?}"));
    if require_non_empty {
        assert!(
            !by_tag.is_empty(),
            "{label}: eval_objective_by_tag must be non-empty"
        );
    }
    let tag_sum: f64 = by_tag.values().sum();
    assert!(
        (tag_sum - expected_obj).abs() < 1e-6,
        "{label}: eval_objective_by_tag sum ({tag_sum}) != objective ({expected_obj})"
    );
}

// ---------------------------------------------------------------------------
// Default functional integration tests (run by `cargo test --workspace`)
// ---------------------------------------------------------------------------

#[test]
fn highs_fixtures_optimal_and_infeasible_proofs() {
    let feasible_fixtures = [
        "single_teacher_single_slot.collomatique",
        "consecutive_teachers_recursive.collomatique",
        "override_disable.collomatique",
        "override_disable_balancing.collomatique",
    ];

    for fixture_name in feasible_fixtures {
        let inner = attach_default_group_list_if_empty(load_fixture(fixture_name));
        let params = &inner.params;
        let solve_cfg = SolveConfig::default().sanitize(params);
        let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .unwrap_or_else(|e| panic!("{fixture_name}: build_ir failed: {e}"));

        // 1. ExactOnly + HiGHS.
        let mut exact_cfg = CooperativeConfig {
            engine_mode: EngineMode::ExactOnly,
            exact_disable_logging: false,
            ..Default::default()
        };
        exact_cfg.heuristic.time_limit_ms = Some(15_000);

        let mut exact_events = Vec::new();
        let exact_out = solve_configured_ir_cooperative_with_telemetry(
            params,
            &ir,
            &exact_cfg,
            &CancelToken::new(),
            |ev| exact_events.push(ev),
        )
        .unwrap_or_else(|e| panic!("{fixture_name} HiGHS ExactOnly failed: {e}"));

        assert_eq!(
            exact_out.status,
            SolveStatus::Optimal,
            "{fixture_name}: HiGHS ExactOnly expected Optimal, got {:?}",
            exact_out.status
        );
        assert!(
            matches!(
                exact_events.last(),
                Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out)))
                    if out.status == SolveStatus::Optimal
            ),
            "{fixture_name}: HiGHS ExactOnly Finished(Optimal) must be last event"
        );
        let exact_solver_events: Vec<IrSolverEvent> = exact_events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::Solver(s) => Some(s.clone()),
                _ => None,
            })
            .collect();
        assert_event_stream_invariants(
            &format!("{fixture_name} HiGHS ExactOnly"),
            &exact_solver_events,
            &exact_out,
        );
        let exact_sol = exact_out
            .best_solution
            .as_ref()
            .unwrap_or_else(|| panic!("{fixture_name}: HiGHS ExactOnly must carry best_solution"));
        assert_eq!(exact_sol.source, IncumbentSource::ExternalExact);
        let exact_bound = exact_out
            .stats
            .best_bound
            .unwrap_or_else(|| panic!("{fixture_name}: HiGHS ExactOnly must carry best_bound"));
        assert!(
            (exact_bound - exact_sol.objective).abs() < 1e-4,
            "{fixture_name}: HiGHS ExactOnly tight bound mismatch ({exact_bound} vs {})",
            exact_sol.objective
        );

        let exact_statuses: Vec<ExactTelemetry> = exact_events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::ExactStatus(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            dedup_phases(&exact_statuses),
            vec![
                ExactPhase::LoweringIlp,
                ExactPhase::Starting,
                ExactPhase::Running,
                ExactPhase::Done,
            ],
            "{fixture_name}: unexpected HiGHS ExactOnly phase sequence"
        );
        let exact_final_tel = exact_statuses
            .last()
            .expect("HiGHS ExactOnly must emit terminal ExactStatus");
        assert!(exact_final_tel.ilp_cols.is_some_and(|c| c > 0));
        assert!(exact_final_tel.ilp_rows.is_some_and(|r| r > 0));
        let exact_logs = assert_normalized_non_empty_exact_logs(
            &format!("{fixture_name} HiGHS ExactOnly"),
            &exact_events,
        );

        verify_colloscope_solution(
            &format!("{fixture_name} HiGHS ExactOnly"),
            params,
            &ir,
            &fixed_groups,
            &exact_sol.base_values,
            exact_sol.objective,
            exact_out.stats.best_bound,
        );
        assert_eval_objective_by_tag_matches(
            &format!("{fixture_name} HiGHS ExactOnly"),
            &ir,
            &exact_sol.base_values,
            exact_sol.objective,
            false,
        );

        // 2. HybridCooperative + HiGHS.
        let mut hybrid_cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(2),
            exact_warm_start_wait_ms: 100,
            exact_disable_logging: false,
            ..Default::default()
        };
        hybrid_cfg.heuristic.time_limit_ms = Some(15_000);

        let mut hybrid_events = Vec::new();
        let hybrid_out = solve_configured_ir_cooperative_with_telemetry(
            params,
            &ir,
            &hybrid_cfg,
            &CancelToken::new(),
            |ev| hybrid_events.push(ev),
        )
        .unwrap_or_else(|e| panic!("{fixture_name} HiGHS HybridCooperative failed: {e}"));

        assert!(
            matches!(
                hybrid_out.status,
                SolveStatus::Optimal | SolveStatus::Exhausted
            ),
            "{fixture_name}: HiGHS Hybrid expected Optimal or Exhausted, got {:?}",
            hybrid_out.status
        );
        assert!(
            matches!(
                hybrid_events.last(),
                Some(CooperativeEvent::Solver(IrSolverEvent::Finished(_)))
            ),
            "{fixture_name}: HiGHS Hybrid Finished must be last event"
        );
        let hybrid_solver_events: Vec<IrSolverEvent> = hybrid_events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::Solver(s) => Some(s.clone()),
                _ => None,
            })
            .collect();
        assert_event_stream_invariants(
            &format!("{fixture_name} HiGHS Hybrid"),
            &hybrid_solver_events,
            &hybrid_out,
        );
        let hybrid_statuses: Vec<ExactTelemetry> = hybrid_events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::ExactStatus(t) => Some(t.clone()),
                _ => None,
            })
            .collect();

        let hybrid_sol = hybrid_out
            .best_solution
            .as_ref()
            .unwrap_or_else(|| panic!("{fixture_name}: HiGHS Hybrid must carry best_solution"));
        if hybrid_out.status == SolveStatus::Optimal {
            let hybrid_bound = hybrid_out.stats.best_bound.unwrap_or_else(|| {
                panic!("{fixture_name}: HiGHS Hybrid Optimal must carry best_bound")
            });
            assert!(
                (hybrid_bound - hybrid_sol.objective).abs() < 1e-4,
                "{fixture_name}: HiGHS Hybrid tight bound mismatch ({hybrid_bound} vs {})",
                hybrid_sol.objective
            );
            if hybrid_statuses
                .last()
                .is_some_and(|st| st.phase == ExactPhase::Done)
            {
                let _ = assert_normalized_non_empty_exact_logs(
                    &format!("{fixture_name} HiGHS Hybrid"),
                    &hybrid_events,
                );
            }
        }
        verify_colloscope_solution(
            &format!("{fixture_name} HiGHS Hybrid"),
            params,
            &ir,
            &fixed_groups,
            &hybrid_sol.base_values,
            hybrid_sol.objective,
            hybrid_out.stats.best_bound,
        );
        assert_eval_objective_by_tag_matches(
            &format!("{fixture_name} HiGHS Hybrid"),
            &ir,
            &hybrid_sol.base_values,
            hybrid_sol.objective,
            false,
        );
        assert!(
            (exact_sol.objective - hybrid_sol.objective).abs() < 1e-4,
            "{fixture_name}: HiGHS ExactOnly optimal ({}) != Hybrid optimal ({})",
            exact_sol.objective,
            hybrid_sol.objective
        );

        println!(
            "  [highs fixture {fixture_name}] ExactOnly={:?} obj={:.1} bound={exact_bound:.1} logs={exact_logs} | Hybrid={:?} obj={:.1} bound={:?}",
            exact_out.status,
            exact_sol.objective,
            hybrid_out.status,
            hybrid_sol.objective,
            hybrid_out.stats.best_bound,
        );
    }

    // Mutated infeasible fixture -> proved Infeasible by both ExactOnly and HybridCooperative with HiGHS.
    {
        let inner = build_infeasible_single_slot_fixture();
        let solve_cfg = SolveConfig::default().sanitize(&inner.params);
        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .expect("infeasible build_ir succeeds");

        for mode in [EngineMode::ExactOnly, EngineMode::HybridCooperative] {
            let mut cfg = CooperativeConfig {
                engine_mode: mode,
                total_threads: Some(2),
                exact_warm_start_wait_ms: 100,
                exact_disable_logging: false,
                ..Default::default()
            };
            cfg.heuristic.time_limit_ms = Some(10_000);

            let mut events = Vec::new();
            let outcome = solve_configured_ir_cooperative_with_telemetry(
                &inner.params,
                &ir,
                &cfg,
                &CancelToken::new(),
                |ev| events.push(ev),
            )
            .unwrap_or_else(|e| panic!("infeasible fixture HiGHS {mode:?} failed: {e}"));

            assert_eq!(
                outcome.status,
                SolveStatus::Infeasible,
                "infeasible fixture HiGHS {mode:?}: expected Infeasible, got {:?}",
                outcome.status
            );
            assert!(
                outcome.best_solution.is_none(),
                "infeasible fixture HiGHS {mode:?}: best_solution must be None"
            );
            assert!(
                matches!(
                    events.last(),
                    Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out)))
                        if out.status == SolveStatus::Infeasible
                ),
                "infeasible fixture HiGHS {mode:?}: Finished(Infeasible) must be last event"
            );
            let statuses: Vec<ExactTelemetry> = events
                .iter()
                .filter_map(|ev| match ev {
                    CooperativeEvent::ExactStatus(t) => Some(t.clone()),
                    _ => None,
                })
                .collect();
            if mode == EngineMode::ExactOnly {
                assert_eq!(
                    dedup_phases(&statuses),
                    vec![
                        ExactPhase::LoweringIlp,
                        ExactPhase::Starting,
                        ExactPhase::Running,
                        ExactPhase::Done,
                    ],
                    "infeasible fixture HiGHS ExactOnly: unexpected phase sequence"
                );
                let _ = assert_normalized_non_empty_exact_logs(
                    "infeasible fixture HiGHS ExactOnly",
                    &events,
                );
            }
        }
    }
}

#[test]
fn highs_hogwarts_fixed_hybrid_telemetry_and_logs() {
    let inner = load_hogwarts();
    let params = &inner.params;
    let solve_cfg = SolveConfig::default().sanitize(params);
    let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
    let ir = solve_cfg
        .build_ir(&inner, &mut |_| {})
        .expect("Hogwarts fixed build_ir succeeds");

    // Subcase 1: HybridCooperative + HiGHS 5s anytime with live logs & full telemetry.
    {
        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(3),
            exact_warm_start_wait_ms: 1_500,
            exact_live_injection: true,
            exact_disable_logging: false,
            ..Default::default()
        };
        cfg.heuristic.stop_on_first_solution = false;
        cfg.heuristic.time_limit_ms = Some(5_000);

        let mut events = Vec::new();
        let outcome = solve_configured_ir_cooperative_with_telemetry(
            params,
            &ir,
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .expect("Hogwarts HybridCooperative+HiGHS 5s anytime must succeed");

        assert!(
            matches!(outcome.status, SolveStatus::Stopped | SolveStatus::Optimal),
            "Hogwarts HiGHS hybrid expected Stopped or Optimal, got {:?}",
            outcome.status
        );
        assert!(
            outcome.stats.first_solution_ms.is_some(),
            "Hogwarts HiGHS hybrid must record first_solution_ms"
        );
        assert!(
            matches!(
                events.last(),
                Some(CooperativeEvent::Solver(IrSolverEvent::Finished(_)))
            ),
            "Hogwarts HiGHS hybrid: Finished must be strictly the last event"
        );

        let solver_events: Vec<IrSolverEvent> = events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::Solver(s) => Some(s.clone()),
                _ => None,
            })
            .collect();
        assert_event_stream_invariants("highs_hogwarts hybrid 5s", &solver_events, &outcome);

        let mut snapshot_workers_with_stats = HashSet::new();
        for ev in &solver_events {
            if let IrSolverEvent::Snapshot(snap) = ev {
                let wid = snap
                    .worker_id
                    .expect("Hogwarts 2-worker HiGHS hybrid snapshot must carry worker_id");
                assert!(wid < 2, "unexpected heuristic worker_id {wid}");
                assert!(
                    snap.worker_stats.is_some(),
                    "Hogwarts 2-worker HiGHS hybrid snapshot must carry worker_stats"
                );
                assert!(snap.stats.nodes >= snap.local_stats().nodes);
                snapshot_workers_with_stats.insert(wid);
            }
        }
        assert!(
            snapshot_workers_with_stats.contains(&0) && snapshot_workers_with_stats.contains(&1),
            "expected snapshots with worker_stats from both workers 0 and 1, got {snapshot_workers_with_stats:?}"
        );

        let statuses: Vec<ExactTelemetry> = events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::ExactStatus(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        let phases = dedup_phases(&statuses);
        assert_eq!(
            phases,
            vec![
                ExactPhase::WaitingWarmStart,
                ExactPhase::LoweringIlp,
                ExactPhase::Starting,
                ExactPhase::Running,
                ExactPhase::Done,
            ],
            "Hogwarts HiGHS hybrid: unexpected phase sequence: {phases:?}"
        );

        let final_tel = statuses
            .last()
            .expect("Hogwarts HiGHS hybrid must emit terminal ExactStatus");
        assert!(final_tel.ilp_cols.is_some_and(|c| c > 0));
        assert!(final_tel.ilp_rows.is_some_and(|r| r > 0));
        assert!(
            final_tel.warm_start_sent,
            "Hogwarts HiGHS hybrid expected warm_start_sent == true, got {final_tel:?}"
        );

        let sol = outcome
            .best_solution
            .as_ref()
            .expect("Hogwarts HiGHS hybrid must carry best_solution");
        for st in &statuses {
            if let Some(b) = st.dual_bound {
                assert!(
                    b.is_finite() && b.abs() < 1e30,
                    "Hogwarts HiGHS hybrid dual_bound must be finite and non-sentinel, got {b}"
                );
                assert!(
                    b <= sol.objective + 1e-6,
                    "Hogwarts HiGHS hybrid dual_bound ({b}) > best objective ({})",
                    sol.objective
                );
            }
        }
        if outcome.status == SolveStatus::Optimal {
            let b = final_tel
                .dual_bound
                .expect("Hogwarts HiGHS hybrid Optimal must report a valid dual_bound");
            assert!(
                (b - sol.objective).abs() < 1e-4,
                "Hogwarts HiGHS hybrid Optimal dual_bound ({b}) != objective ({})",
                sol.objective
            );
        }

        let num_logs = assert_normalized_non_empty_exact_logs("highs_hogwarts hybrid 5s", &events);

        verify_colloscope_solution(
            "highs_hogwarts hybrid 5s",
            params,
            &ir,
            &fixed_groups,
            &sol.base_values,
            sol.objective,
            outcome.stats.best_bound,
        );
        assert_eval_objective_by_tag_matches(
            "highs_hogwarts hybrid 5s",
            &ir,
            &sol.base_values,
            sol.objective,
            true,
        );

        println!(
            "  [highs hogwarts hybrid 5s] status={:?} obj={:.1} dual={:?} t_1st={:?}ms warm_start={} ilp={}x{} logs={num_logs}",
            outcome.status,
            sol.objective,
            final_tel.dual_bound,
            outcome.stats.first_solution_ms,
            final_tel.warm_start_sent,
            final_tel.ilp_cols.unwrap(),
            final_tel.ilp_rows.unwrap(),
        );
    }

    // Subcase 2: HybridCooperative + HiGHS first-solution mode.
    {
        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(2),
            exact_warm_start_wait_ms: 1_500,
            exact_disable_logging: true,
            ..Default::default()
        };
        cfg.heuristic.stop_on_first_solution = true;
        cfg.heuristic.time_limit_ms = Some(15_000);

        let mut events = Vec::new();
        let outcome = solve_configured_ir_cooperative_with_telemetry(
            params,
            &ir,
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .expect("Hogwarts HybridCooperative+HiGHS first-solution must succeed");

        assert!(
            matches!(
                outcome.status,
                SolveStatus::FirstSolutionFound | SolveStatus::Optimal
            ),
            "unexpected status for Hogwarts HiGHS first-solution: {:?}",
            outcome.status
        );
        assert!(
            matches!(
                events.last(),
                Some(CooperativeEvent::Solver(IrSolverEvent::Finished(_)))
            ),
            "Hogwarts HiGHS first-solution: Finished must be strictly the last event"
        );
        let solver_events: Vec<IrSolverEvent> = events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::Solver(s) => Some(s.clone()),
                _ => None,
            })
            .collect();
        assert_event_stream_invariants("highs_hogwarts hybrid first", &solver_events, &outcome);
        let sol = outcome
            .best_solution
            .as_ref()
            .expect("Hogwarts HiGHS first-solution must produce a solution");
        verify_colloscope_solution(
            "highs_hogwarts hybrid first",
            params,
            &ir,
            &fixed_groups,
            &sol.base_values,
            sol.objective,
            outcome.stats.best_bound,
        );
        assert_eval_objective_by_tag_matches(
            "highs_hogwarts hybrid first",
            &ir,
            &sol.base_values,
            sol.objective,
            true,
        );
    }
}

#[test]
fn highs_tight_coupled_33s_hybrid_proves_optimal() {
    let inner = build_tight_coupled_synthetic_class();
    let params = &inner.params;
    let solve_cfg = SolveConfig::default().sanitize(params);
    let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
    let ir = solve_cfg
        .build_ir(&inner, &mut |_| {})
        .expect("tight_coupled_33s build_ir succeeds");

    let mut cfg = CooperativeConfig {
        engine_mode: EngineMode::HybridCooperative,
        total_threads: Some(3),
        exact_warm_start_wait_ms: 1_500,
        exact_live_injection: true,
        exact_disable_logging: true,
        ..Default::default()
    };
    cfg.heuristic.stop_on_first_solution = false;
    cfg.heuristic.time_limit_ms = Some(20_000);

    let mut events = Vec::new();
    let outcome = solve_configured_ir_cooperative_with_telemetry(
        params,
        &ir,
        &cfg,
        &CancelToken::new(),
        |ev| events.push(ev),
    )
    .expect("tight_coupled_33s HiGHS hybrid must succeed");

    assert_eq!(
        outcome.status,
        SolveStatus::Optimal,
        "tight_coupled_33s HiGHS hybrid expected Optimal, got {:?}",
        outcome.status
    );
    assert!(
        matches!(
            events.last(),
            Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out)))
                if out.status == SolveStatus::Optimal
        ),
        "tight_coupled_33s HiGHS hybrid: Finished(Optimal) must be last event"
    );

    let solver_events: Vec<IrSolverEvent> = events
        .iter()
        .filter_map(|ev| match ev {
            CooperativeEvent::Solver(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert_event_stream_invariants("highs_tight_coupled_33s", &solver_events, &outcome);

    let log_events_count = events
        .iter()
        .filter(|ev| matches!(ev, CooperativeEvent::ExactLogLines(_)))
        .count();
    assert_eq!(
        log_events_count, 0,
        "exact_disable_logging == true must emit 0 ExactLogLines events"
    );

    let statuses: Vec<ExactTelemetry> = events
        .iter()
        .filter_map(|ev| match ev {
            CooperativeEvent::ExactStatus(t) => Some(t.clone()),
            _ => None,
        })
        .collect();
    let final_tel = statuses
        .last()
        .expect("tight_coupled_33s must emit terminal ExactStatus");
    assert_eq!(final_tel.phase, ExactPhase::Done);

    let sol = outcome
        .best_solution
        .as_ref()
        .expect("tight_coupled_33s Optimal must carry best_solution");
    let bound = outcome
        .stats
        .best_bound
        .expect("tight_coupled_33s Optimal must carry best_bound");
    assert!(
        (bound - sol.objective).abs() < 1e-4,
        "tight_coupled_33s tight dual bound mismatch ({bound} vs {})",
        sol.objective
    );

    verify_colloscope_solution(
        "highs_tight_coupled_33s",
        params,
        &ir,
        &fixed_groups,
        &sol.base_values,
        sol.objective,
        outcome.stats.best_bound,
    );
    assert_eval_objective_by_tag_matches(
        "highs_tight_coupled_33s",
        &ir,
        &sol.base_values,
        sol.objective,
        false,
    );

    println!(
        "  [highs tight_coupled_33s] status={:?} obj={:.1} bound={bound:.1} ir_nodes={} highs_nodes={} elapsed={}ms",
        outcome.status,
        sol.objective,
        outcome.stats.nodes,
        outcome.stats.exact_nodes,
        outcome.stats.elapsed_ms,
    );
}

#[test]
fn highs_synthetic_48s_hybrid_cooperation() {
    let inner = build_large_synthetic_class();
    let params = &inner.params;
    let solve_cfg = SolveConfig::default().sanitize(params);
    let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
    let ir = solve_cfg
        .build_ir(&inner, &mut |_| {})
        .expect("synthetic_48s build_ir succeeds");

    // 1. First-solution HybridCooperative.
    let mut first_cfg = CooperativeConfig {
        engine_mode: EngineMode::HybridCooperative,
        total_threads: Some(2),
        exact_warm_start_wait_ms: 1_500,
        ..Default::default()
    };
    first_cfg.heuristic.stop_on_first_solution = true;
    first_cfg.heuristic.time_limit_ms = Some(15_000);

    let first_out = solve_configured_ir_cooperative(params, &ir, &first_cfg, &CancelToken::new())
        .expect("synthetic_48s first-solution failed");
    assert!(
        matches!(
            first_out.status,
            SolveStatus::FirstSolutionFound | SolveStatus::Optimal
        ),
        "synthetic_48s: expected FirstSolutionFound/Optimal, got {:?}",
        first_out.status
    );
    let first_sol = first_out
        .best_solution
        .as_ref()
        .expect("synthetic_48s: first-solution must return a solution");
    verify_colloscope_solution(
        "synthetic_48s hybrid first",
        params,
        &ir,
        &fixed_groups,
        &first_sol.base_values,
        first_sol.objective,
        first_out.stats.best_bound,
    );

    // 2. 2s anytime HybridCooperative with HiGHS.
    let mut any_cfg = CooperativeConfig {
        engine_mode: EngineMode::HybridCooperative,
        total_threads: Some(3),
        exact_warm_start_wait_ms: 500,
        exact_live_injection: true,
        ..Default::default()
    };
    any_cfg.heuristic.stop_on_first_solution = false;
    any_cfg.heuristic.time_limit_ms = Some(2_000);

    let mut events = Vec::new();
    let any_out = solve_configured_ir_cooperative_with_events(
        params,
        &ir,
        &any_cfg,
        &CancelToken::new(),
        |ev| events.push(ev),
    )
    .expect("synthetic_48s 2s anytime failed");
    assert_event_stream_invariants("synthetic_48s hybrid 2s", &events, &any_out);
    let any_sol = any_out
        .best_solution
        .as_ref()
        .expect("synthetic_48s: 2s anytime must return a solution");
    verify_colloscope_solution(
        "synthetic_48s hybrid 2s",
        params,
        &ir,
        &fixed_groups,
        &any_sol.base_values,
        any_sol.objective,
        any_out.stats.best_bound,
    );
    println!(
        "  [synthetic_48s hybrid 2s] status={:?} obj={:.1} bound={:?} ir_nodes={} highs_nodes={}",
        any_out.status,
        any_sol.objective,
        any_out.stats.best_bound,
        any_out.stats.nodes,
        any_out.stats.exact_nodes,
    );
}

#[test]
fn highs_default_auto_multicore_preset() {
    // Subcase 1: untouched CooperativeConfig::default() (auto affinity + HiGHS) on hogwarts_fixed.
    {
        let inner = load_hogwarts();
        let params = &inner.params;
        let solve_cfg = SolveConfig::default().sanitize(params);
        let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .expect("Hogwarts fixed build_ir succeeds");

        let mut cfg = CooperativeConfig::default();
        assert_eq!(cfg.engine_mode, EngineMode::HybridCooperative);
        assert_eq!(cfg.total_threads, None);
        assert_eq!(cfg.heuristic_workers_override, None);
        assert_eq!(cfg.exact_threads_override, None);
        assert_eq!(cfg.exact_disable_heuristics, None);
        assert!(cfg.exact_live_injection);
        assert!(cfg.exact_disable_logging);
        assert!(!cfg.heuristic.stop_on_first_solution);

        cfg.exact_disable_logging = false;
        cfg.heuristic.time_limit_ms = Some(5_000);
        assert!(
            cfg.validate().is_ok(),
            "default CooperativeConfig must validate cleanly"
        );

        let cpus = available_cpus();
        let expected_budget = resolve_auto_total_slots(cpus);
        let expected_alloc = allocate_threads_by_affinity(
            expected_budget,
            &[DEFAULT_HEURISTIC_AFFINITY, DEFAULT_HIGHS_AFFINITY],
        );
        let slots = cfg.resolve_slots();
        assert_eq!(
            slots,
            EngineSlotPlan {
                heuristic_workers: expected_alloc[0],
                run_exact: true,
                exact_threads: expected_alloc[1],
            },
            "default CooperativeConfig::resolve_slots() mismatch for {cpus} logical CPUs"
        );

        let mut events = Vec::new();
        let outcome = solve_configured_ir_cooperative_with_telemetry(
            params,
            &ir,
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .expect("default auto HiGHS preset on Hogwarts must succeed");

        assert!(
            matches!(outcome.status, SolveStatus::Stopped | SolveStatus::Optimal),
            "default auto HiGHS preset expected Stopped or Optimal, got {:?}",
            outcome.status
        );
        assert!(
            outcome.stats.first_solution_ms.is_some(),
            "default auto HiGHS preset must record first_solution_ms"
        );
        assert!(
            matches!(
                events.last(),
                Some(CooperativeEvent::Solver(IrSolverEvent::Finished(_)))
            ),
            "default auto HiGHS preset: Finished must be strictly the last event"
        );

        let solver_events: Vec<IrSolverEvent> = events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::Solver(s) => Some(s.clone()),
                _ => None,
            })
            .collect();
        assert_event_stream_invariants(
            "highs_default_auto_preset hogwarts",
            &solver_events,
            &outcome,
        );

        let mut snapshot_workers_with_stats = HashSet::new();
        for ev in &solver_events {
            if let IrSolverEvent::Snapshot(snap) = ev {
                let wid = snap
                    .worker_id
                    .expect("default auto HiGHS preset snapshot must carry worker_id");
                assert!(
                    wid < slots.heuristic_workers,
                    "unexpected heuristic worker_id {wid} (expected < {})",
                    slots.heuristic_workers
                );
                assert!(
                    snap.worker_stats.is_some(),
                    "default auto HiGHS preset snapshot must carry worker_stats"
                );
                assert!(snap.stats.nodes >= snap.local_stats().nodes);
                snapshot_workers_with_stats.insert(wid);
            }
        }
        for expected_wid in 0..slots.heuristic_workers {
            assert!(
                snapshot_workers_with_stats.contains(&expected_wid),
                "expected snapshots from worker {expected_wid}, got {snapshot_workers_with_stats:?}"
            );
        }

        let statuses: Vec<ExactTelemetry> = events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::ExactStatus(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        let phases = dedup_phases(&statuses);
        assert_eq!(
            phases,
            vec![
                ExactPhase::WaitingWarmStart,
                ExactPhase::LoweringIlp,
                ExactPhase::Starting,
                ExactPhase::Running,
                ExactPhase::Done,
            ],
            "default auto HiGHS preset: unexpected phase sequence: {phases:?}"
        );

        let final_tel = statuses
            .last()
            .expect("default auto HiGHS preset must emit terminal ExactStatus");
        assert!(final_tel.ilp_cols.is_some_and(|c| c > 0));
        assert!(final_tel.ilp_rows.is_some_and(|r| r > 0));
        assert!(
            final_tel.warm_start_sent,
            "default auto HiGHS preset expected warm_start_sent == true, got {final_tel:?}"
        );

        let sol = outcome
            .best_solution
            .as_ref()
            .expect("default auto HiGHS preset must carry best_solution");
        for st in &statuses {
            if let Some(b) = st.dual_bound {
                assert!(
                    b.is_finite() && b.abs() < 1e30,
                    "default auto HiGHS preset dual_bound must be finite and non-sentinel, got {b}"
                );
                assert!(
                    b <= sol.objective + 1e-6,
                    "default auto HiGHS preset dual_bound ({b}) > best objective ({})",
                    sol.objective
                );
            }
        }
        if let Some(b) = outcome.stats.best_bound {
            assert!(
                b.is_finite() && b.abs() < 1e30,
                "default auto HiGHS preset stats.best_bound must be finite and non-sentinel, got {b}"
            );
            assert!(
                b <= sol.objective + 1e-6,
                "default auto HiGHS preset stats.best_bound ({b}) > best objective ({})",
                sol.objective
            );
        }

        let num_logs =
            assert_normalized_non_empty_exact_logs("highs_default_auto_preset hogwarts", &events);

        verify_colloscope_solution(
            "highs_default_auto_preset hogwarts",
            params,
            &ir,
            &fixed_groups,
            &sol.base_values,
            sol.objective,
            outcome.stats.best_bound,
        );
        assert_eval_objective_by_tag_matches(
            "highs_default_auto_preset hogwarts",
            &ir,
            &sol.base_values,
            sol.objective,
            true,
        );

        println!(
            "  [highs default auto hogwarts] cpus={cpus} slots={} status={:?} obj={:.1} dual={:?} t_1st={:?}ms logs={num_logs}",
            fmt_slots(slots),
            outcome.status,
            sol.objective,
            final_tel.dual_bound,
            outcome.stats.first_solution_ms,
        );
    }

    // Subcase 2: guaranteed multi-core 2h+4e HiGHS hybrid on soft_4w_2s.
    {
        let inner = build_soft_synthetic_class(4, 2, 6, 4);
        let params = &inner.params;
        let solve_cfg = SolveConfig::default().sanitize(params);
        let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .expect("soft_4w_2s build_ir succeeds");

        let mut cfg = CooperativeConfig {
            heuristic_workers_override: Some(2),
            exact_threads_override: Some(4),
            exact_disable_logging: false,
            ..Default::default()
        };
        cfg.heuristic.time_limit_ms = Some(2_500);
        assert!(
            cfg.validate().is_ok(),
            "2h+4e multi-core CooperativeConfig must validate cleanly"
        );
        assert_eq!(
            cfg.resolve_slots(),
            EngineSlotPlan {
                heuristic_workers: 2,
                run_exact: true,
                exact_threads: 4,
            }
        );

        let mut events = Vec::new();
        let outcome = solve_configured_ir_cooperative_with_telemetry(
            params,
            &ir,
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .expect("2h+4e multi-core HiGHS hybrid on soft_4w_2s must succeed");

        assert!(
            matches!(outcome.status, SolveStatus::Stopped | SolveStatus::Optimal),
            "2h+4e HiGHS soft_4w_2s expected Stopped or Optimal, got {:?}",
            outcome.status
        );
        assert!(
            outcome.stats.first_solution_ms.is_some(),
            "2h+4e HiGHS soft_4w_2s must record first_solution_ms"
        );
        assert!(
            matches!(
                events.last(),
                Some(CooperativeEvent::Solver(IrSolverEvent::Finished(_)))
            ),
            "2h+4e HiGHS soft_4w_2s: Finished must be strictly the last event"
        );

        let solver_events: Vec<IrSolverEvent> = events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::Solver(s) => Some(s.clone()),
                _ => None,
            })
            .collect();
        assert_event_stream_invariants("highs_multicore_2h4e soft_4w_2s", &solver_events, &outcome);

        let mut snapshot_workers_with_stats = HashSet::new();
        for ev in &solver_events {
            if let IrSolverEvent::Snapshot(snap) = ev {
                let wid = snap
                    .worker_id
                    .expect("2h+4e HiGHS soft_4w_2s snapshot must carry worker_id");
                assert!(wid < 2, "unexpected heuristic worker_id {wid}");
                assert!(
                    snap.worker_stats.is_some(),
                    "2h+4e HiGHS soft_4w_2s snapshot must carry worker_stats"
                );
                assert!(snap.stats.nodes >= snap.local_stats().nodes);
                snapshot_workers_with_stats.insert(wid);
            }
        }
        assert!(
            snapshot_workers_with_stats.contains(&0) && snapshot_workers_with_stats.contains(&1),
            "expected snapshots from workers 0 and 1, got {snapshot_workers_with_stats:?}"
        );

        let statuses: Vec<ExactTelemetry> = events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::ExactStatus(t) => Some(t.clone()),
                _ => None,
            })
            .collect();

        let sol = outcome
            .best_solution
            .as_ref()
            .expect("2h+4e HiGHS soft_4w_2s must carry best_solution");
        let final_tel = statuses
            .last()
            .expect("2h+4e HiGHS soft_4w_2s must emit terminal ExactStatus");
        let dual_bound = outcome
            .stats
            .best_bound
            .or(final_tel.dual_bound)
            .expect("2h+4e HiGHS soft_4w_2s must publish a finite dual_bound within 2.5s");
        assert!(
            dual_bound.is_finite() && dual_bound.abs() < 1e30,
            "2h+4e HiGHS soft_4w_2s dual_bound must be finite and non-sentinel, got {dual_bound}"
        );
        assert!(
            dual_bound <= sol.objective + 1e-6,
            "2h+4e HiGHS soft_4w_2s dual_bound ({dual_bound}) > best objective ({})",
            sol.objective
        );
        for st in &statuses {
            if let Some(b) = st.dual_bound {
                assert!(
                    b.is_finite() && b.abs() < 1e30,
                    "2h+4e HiGHS soft_4w_2s telemetry dual_bound must be finite and non-sentinel, got {b}"
                );
                assert!(
                    b <= sol.objective + 1e-6,
                    "2h+4e HiGHS soft_4w_2s telemetry dual_bound ({b}) > best objective ({})",
                    sol.objective
                );
            }
        }

        let num_logs =
            assert_normalized_non_empty_exact_logs("highs_multicore_2h4e soft_4w_2s", &events);

        verify_colloscope_solution(
            "highs_multicore_2h4e soft_4w_2s",
            params,
            &ir,
            &fixed_groups,
            &sol.base_values,
            sol.objective,
            outcome.stats.best_bound,
        );
        assert_eval_objective_by_tag_matches(
            "highs_multicore_2h4e soft_4w_2s",
            &ir,
            &sol.base_values,
            sol.objective,
            true,
        );

        println!(
            "  [highs multicore 2h+4e soft_4w_2s] status={:?} obj={:.1} dual={dual_bound:.1} t_1st={:?}ms logs={num_logs}",
            outcome.status, sol.objective, outcome.stats.first_solution_ms,
        );
    }
}

fn strictly_dominates_active_axes(u: &[f64], v: &[f64], active_axes: &[bool]) -> bool {
    const EPS: f64 = 1e-6;
    let mut strictly_better = false;
    for (a, &is_active) in active_axes.iter().enumerate() {
        if !is_active {
            continue;
        }
        if u[a] > v[a] + EPS {
            return false;
        }
        if u[a] < v[a] - EPS {
            strictly_better = true;
        }
    }
    strictly_better
}

fn verify_pareto_archive_run(
    label: &str,
    params: &Parameters,
    ir: &ConfiguredIrModel,
    fixed_groups: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    expected_plan: &ParetoPlan,
    events: &[CooperativeEvent],
    outcome: &SolveOutcome,
) {
    assert!(
        matches!(
            events.last(),
            Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out)))
                if out.pareto_archive == outcome.pareto_archive
        ),
        "{label}: Finished must be strictly the last event and carry outcome.pareto_archive"
    );

    let solver_events: Vec<IrSolverEvent> = events
        .iter()
        .filter_map(|ev| match ev {
            CooperativeEvent::Solver(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert_event_stream_invariants(label, &solver_events, outcome);

    if solver_events.len() >= 2 {
        assert!(
            matches!(
                solver_events[solver_events.len() - 2],
                IrSolverEvent::Snapshot(_)
            ),
            "{label}: penultimate IrSolverEvent must remain Snapshot (ParetoArchive emitted before final Snapshot)"
        );
    }

    let mut prev_rev = 0u64;
    let mut pareto_event_count = 0usize;
    for ev in &solver_events {
        if let IrSolverEvent::ParetoArchive(ev_archive) = ev {
            pareto_event_count += 1;
            assert!(
                ev_archive.revision > prev_rev,
                "{label}: ParetoArchive event revisions must strictly increase ({} <= {prev_rev})",
                ev_archive.revision
            );
            prev_rev = ev_archive.revision;
            assert_eq!(
                ev_archive.active_axes,
                expected_plan.active_axes(),
                "{label}: ParetoArchive event active_axes mismatch"
            );
            assert!(
                !ev_archive.is_empty(),
                "{label}: emitted ParetoArchive event must be non-empty"
            );
        }
    }

    let archive: &ParetoArchive = &outcome.pareto_archive;
    assert!(
        !archive.is_empty(),
        "{label}: expected non-empty outcome.pareto_archive"
    );
    assert_eq!(
        archive.active_axes,
        expected_plan.active_axes(),
        "{label}: outcome.pareto_archive.active_axes mismatch"
    );
    assert!(
        archive.front_size >= archive.len(),
        "{label}: front_size ({}) must be >= curated len ({})",
        archive.front_size,
        archive.len()
    );
    if pareto_event_count > 0 {
        assert!(
            prev_rev <= archive.revision,
            "{label}: last streamed ParetoArchive revision ({prev_rev}) > final revision ({})",
            archive.revision
        );
    }

    let best = outcome
        .best_solution
        .as_ref()
        .unwrap_or_else(|| panic!("{label}: expected best_solution"));
    let slot0 = &archive.solutions[0];
    assert_eq!(
        slot0.role,
        ParetoRole::GlobalBest,
        "{label}: Slot 0 must be ParetoRole::GlobalBest"
    );
    assert_eq!(
        archive.global_best(),
        Some(slot0),
        "{label}: ParetoArchive::global_best() must return Slot 0"
    );
    assert_eq!(
        slot0.base_values, best.base_values,
        "{label}: Slot 0 base_values must match outcome.best_solution"
    );
    assert!(
        (slot0.objective - best.objective).abs() < 1e-6,
        "{label}: Slot 0 objective ({}) != best_solution objective ({})",
        slot0.objective,
        best.objective
    );
    assert_eq!(
        slot0.source, best.source,
        "{label}: Slot 0 source must match outcome.best_solution.source"
    );

    // Every ParetoSolution decodes to a valid 0-violation Colloscope and matches eval_objective_by_tag.
    let compiled = CompiledEvaluator::from_model(ir);
    let mut scratch = compiled.new_scratch();
    for (idx, sol) in archive.solutions.iter().enumerate() {
        let sol_label = format!("{label}[pareto #{idx} id={}]", sol.id);
        assert_eq!(
            sol.axis_scores.len(),
            ColloscopeParetoAxis::COUNT,
            "{sol_label}: expected {} axis scores",
            ColloscopeParetoAxis::COUNT
        );
        verify_colloscope_solution(
            &sol_label,
            params,
            ir,
            fixed_groups,
            &sol.base_values,
            sol.objective,
            outcome.stats.best_bound,
        );

        let by_tag = compiled
            .eval_objective_by_tag(&sol.base_values, &mut scratch)
            .unwrap_or_else(|e| panic!("{sol_label}: eval_objective_by_tag failed: {e:?}"));
        let mut expected_axes = [0.0f64; ColloscopeParetoAxis::COUNT];
        let mut expected_total = 0.0f64;
        for (&tag, &score) in &by_tag {
            expected_total += score;
            expected_axes[ColloscopeParetoAxis::from_tag(tag).index()] += score;
        }
        assert!(
            (expected_total - sol.objective).abs() < 1e-6,
            "{sol_label}: eval_objective_by_tag sum ({expected_total}) != sol.objective ({})",
            sol.objective
        );
        for (a, &expected_score) in expected_axes.iter().enumerate() {
            assert!(
                (expected_score - sol.axis_scores[a]).abs() < 1e-6,
                "{sol_label}: axis {a} mismatch (expected {expected_score}, got {})",
                sol.axis_scores[a]
            );
            if !archive.active_axes[a] {
                assert!(
                    sol.axis_scores[a].abs() < 1e-9,
                    "{sol_label}: inactive axis {a} must be 0.0, got {}",
                    sol.axis_scores[a]
                );
            }
        }

        if idx > 0 {
            let highlights = format_pareto_axis_highlights(sol, slot0, &archive.active_axes, 2);
            assert!(highlights.len() <= 2);
            for (axis, delta) in highlights {
                assert!(
                    archive.active_axes[axis.index()],
                    "{sol_label}: highlight axis {axis:?} must be active"
                );
                assert!(delta.is_finite() && delta.abs() > 1e-6);
            }
        }
    }

    // Pairwise non-dominance on active axes across all curated solutions.
    for i in 0..archive.solutions.len() {
        for j in 0..archive.solutions.len() {
            if i == j {
                continue;
            }
            assert!(
                !strictly_dominates_active_axes(
                    &archive.solutions[i].axis_scores,
                    &archive.solutions[j].axis_scores,
                    &archive.active_axes,
                ),
                "{label}: curated solution #{i} ({:?}) strictly dominates #{j} ({:?}) on active axes {:?}",
                archive.solutions[i].axis_scores,
                archive.solutions[j].axis_scores,
                archive.active_axes
            );
        }
    }

    // Auto-labeling returns unique, non-empty French labels aligned with archive.solutions.
    let labels = label_pareto_archive(archive);
    assert_eq!(
        labels.len(),
        archive.len(),
        "{label}: label count must equal archive.len()"
    );
    let expected_slot0_label = if archive.len() > 1 {
        "Meilleure globale"
    } else {
        "Meilleure solution"
    };
    assert_eq!(
        labels[0], expected_slot0_label,
        "{label}: unexpected Slot 0 label"
    );
    let mut unique_labels = HashSet::new();
    for l in &labels {
        assert!(!l.trim().is_empty(), "{label}: empty pareto label");
        assert!(
            unique_labels.insert(l.as_str()),
            "{label}: duplicate pareto label {l:?} in {labels:?}"
        );
    }

    println!(
        "  [pareto {label}] status={:?} front={} curated={} events={} labels={labels:?}",
        outcome.status,
        archive.front_size,
        archive.len(),
        pareto_event_count,
    );
}

#[test]
fn highs_pareto_archive_captures_valid_tradeoffs_and_respects_inactivity() {
    // 1. `soft_4w_2s` in HybridCooperative continuous mode -> valid curated Pareto archive.
    let soft_inner = build_soft_synthetic_class(4, 2, 6, 4);
    let soft_params = &soft_inner.params;
    let soft_solve_cfg = SolveConfig::default().sanitize(soft_params);
    let soft_fixed_groups = soft_solve_cfg.fixed_group_lists(soft_params, &soft_inner.colloscope);
    let soft_ir = soft_solve_cfg
        .build_ir(&soft_inner, &mut |_| {})
        .expect("soft_4w_2s build_ir succeeds");
    let soft_plan = build_colloscope_pareto_plan(&soft_ir);
    assert!(
        soft_plan.is_meaningful(),
        "soft_4w_2s must have >= 2 active macro-axes, got {:?}",
        soft_plan.active_axes()
    );

    {
        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(3),
            exact_warm_start_wait_ms: 200,
            exact_disable_logging: true,
            ..Default::default()
        };
        cfg.heuristic.stop_on_first_solution = false;
        cfg.heuristic.time_limit_ms = Some(2_500);
        cfg.heuristic.pareto.emit_interval_ms = 100;

        let mut events = Vec::new();
        let outcome = solve_configured_ir_cooperative_with_telemetry(
            soft_params,
            &soft_ir,
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .expect("soft_4w_2s hybrid pareto solve must succeed");

        verify_pareto_archive_run(
            "soft_4w_2s hybrid",
            soft_params,
            &soft_ir,
            &soft_fixed_groups,
            &soft_plan,
            &events,
            &outcome,
        );
    }

    // 2. `hogwarts_fixed` in HybridCooperative continuous mode (~2.5s budget).
    {
        let hogwarts = load_hogwarts();
        let params = &hogwarts.params;
        let solve_cfg = SolveConfig::default().sanitize(params);
        let fixed_groups = solve_cfg.fixed_group_lists(params, &hogwarts.colloscope);
        let ir = solve_cfg
            .build_ir(&hogwarts, &mut |_| {})
            .expect("hogwarts_fixed build_ir succeeds");
        let plan = build_colloscope_pareto_plan(&ir);
        assert!(
            plan.is_meaningful(),
            "hogwarts_fixed must have >= 2 active macro-axes, got {:?}",
            plan.active_axes()
        );

        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(3),
            exact_warm_start_wait_ms: 800,
            exact_disable_logging: true,
            ..Default::default()
        };
        cfg.heuristic.stop_on_first_solution = false;
        cfg.heuristic.time_limit_ms = Some(2_500);
        cfg.heuristic.pareto.emit_interval_ms = 100;

        let mut events = Vec::new();
        let outcome = solve_configured_ir_cooperative_with_telemetry(
            params,
            &ir,
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .expect("hogwarts_fixed hybrid pareto solve must succeed");

        verify_pareto_archive_run(
            "hogwarts_fixed hybrid",
            params,
            &ir,
            &fixed_groups,
            &plan,
            &events,
            &outcome,
        );
    }

    // 3. `tight_coupled_33s` (0 active axes) -> 0 ParetoArchive events & empty archive.
    {
        let tight = build_tight_coupled_synthetic_class();
        let params = &tight.params;
        let solve_cfg = SolveConfig::default().sanitize(params);
        let ir = solve_cfg
            .build_ir(&tight, &mut |_| {})
            .expect("tight_coupled_33s build_ir succeeds");
        let plan = build_colloscope_pareto_plan(&ir);
        assert_eq!(
            plan.num_active_axes(),
            0,
            "tight_coupled_33s expected 0 active axes, got {:?}",
            plan.active_axes()
        );
        assert!(!plan.is_meaningful());

        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(2),
            exact_warm_start_wait_ms: 200,
            exact_disable_logging: true,
            ..Default::default()
        };
        cfg.heuristic.stop_on_first_solution = false;
        cfg.heuristic.time_limit_ms = Some(2_000);
        cfg.heuristic.pareto.emit_interval_ms = 0;

        let mut events = Vec::new();
        let outcome = solve_configured_ir_cooperative_with_telemetry(
            params,
            &ir,
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .expect("tight_coupled_33s solve must succeed");

        let pareto_events = events
            .iter()
            .filter(|ev| {
                matches!(
                    ev,
                    CooperativeEvent::Solver(IrSolverEvent::ParetoArchive(_))
                )
            })
            .count();
        assert_eq!(
            pareto_events, 0,
            "tight_coupled_33s (0 active axes) must emit 0 ParetoArchive events"
        );
        assert!(
            outcome.pareto_archive.is_empty(),
            "tight_coupled_33s (0 active axes) must return an empty pareto_archive"
        );
    }

    // 4. `FirstSolution` (`stop_on_first_solution: true` on `soft_4w_2s`) -> 0 ParetoArchive events & empty archive.
    {
        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(2),
            exact_warm_start_wait_ms: 1_000,
            exact_disable_logging: true,
            ..Default::default()
        };
        cfg.heuristic.stop_on_first_solution = true;
        cfg.heuristic.time_limit_ms = Some(10_000);
        cfg.heuristic.pareto.emit_interval_ms = 0;

        let mut events = Vec::new();
        let outcome = solve_configured_ir_cooperative_with_telemetry(
            soft_params,
            &soft_ir,
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .expect("soft_4w_2s FirstSolution must succeed");

        assert_eq!(outcome.status, SolveStatus::FirstSolutionFound);
        assert!(outcome.best_solution.is_some());
        let pareto_events = events
            .iter()
            .filter(|ev| {
                matches!(
                    ev,
                    CooperativeEvent::Solver(IrSolverEvent::ParetoArchive(_))
                )
            })
            .count();
        assert_eq!(
            pareto_events, 0,
            "FirstSolution mode must emit 0 ParetoArchive events"
        );
        assert!(
            outcome.pareto_archive.is_empty(),
            "FirstSolution mode must return an empty pareto_archive"
        );
    }

    // 5. `pareto.enabled = false` (continuous on `soft_4w_2s`) -> 0 ParetoArchive events & empty archive.
    {
        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(2),
            exact_warm_start_wait_ms: 200,
            exact_disable_logging: true,
            ..Default::default()
        };
        cfg.heuristic.stop_on_first_solution = false;
        cfg.heuristic.time_limit_ms = Some(1_500);
        cfg.heuristic.pareto.enabled = false;
        cfg.heuristic.pareto.emit_interval_ms = 0;

        let mut events = Vec::new();
        let outcome = solve_configured_ir_cooperative_with_telemetry(
            soft_params,
            &soft_ir,
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .expect("soft_4w_2s pareto.enabled=false must succeed");

        assert!(outcome.best_solution.is_some());
        let pareto_events = events
            .iter()
            .filter(|ev| {
                matches!(
                    ev,
                    CooperativeEvent::Solver(IrSolverEvent::ParetoArchive(_))
                )
            })
            .count();
        assert_eq!(
            pareto_events, 0,
            "pareto.enabled=false must emit 0 ParetoArchive events"
        );
        assert!(
            outcome.pareto_archive.is_empty(),
            "pareto.enabled=false must return an empty pareto_archive"
        );
    }
}

// ---------------------------------------------------------------------------
// Comparative HiGHS benchmark (`bench_highs_cooperative`, ignored by default)
// ---------------------------------------------------------------------------

const BENCH_SEED: u64 = 0xC011_07A7_1C0E_0001;

fn fmt_slots(slots: EngineSlotPlan) -> String {
    format!("{}h+{}e", slots.heuristic_workers, slots.exact_threads)
}

fn fmt_opt_ms(ms: Option<u64>) -> String {
    match ms {
        Some(v) if v >= 1_000 => format!("{:.2}s", v as f64 / 1_000.0),
        Some(v) => format!("{v}ms"),
        None => "-".to_string(),
    }
}

fn fmt_opt_f64(val: Option<f64>) -> String {
    match val {
        Some(v) if v.is_finite() => format!("{v:.1}"),
        _ => "-".to_string(),
    }
}

fn fmt_gap(obj: Option<f64>, bound: Option<f64>, status: SolveStatus) -> String {
    if status == SolveStatus::Optimal {
        return "0.0% (OPT)".to_string();
    }
    match (obj, bound) {
        (Some(o), Some(b)) if o.is_finite() && b.is_finite() => {
            let gap = (o - b).max(0.0);
            if o.abs() < 1e-9 {
                if gap < 1e-9 {
                    "0.0%".to_string()
                } else {
                    format!("{gap:.1}")
                }
            } else {
                format!("{:.1}%", (gap / o.abs()) * 100.0)
            }
        }
        _ => "-".to_string(),
    }
}

struct BenchRow {
    mode_label: &'static str,
    slots: EngineSlotPlan,
    status: SolveStatus,
    time_to_first_ms: Option<u64>,
    obj_first: Option<f64>,
    checkpoint_objs: Vec<Option<f64>>,
    final_obj: Option<f64>,
    best_bound: Option<f64>,
    ir_nodes: u64,
    exact_nodes: u64,
    elapsed: Duration,
}

struct BenchScenarioCtx<'a> {
    name: &'a str,
    params: &'a Parameters,
    ir: &'a ConfiguredIrModel,
    fixed_groups: &'a BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    budget_ms: u64,
    checkpoints_ms: &'a [u64],
}

struct BenchModeSpec {
    label: &'static str,
    mode: EngineMode,
    total_threads: Option<usize>,
    heuristic_workers_override: Option<usize>,
    exact_threads_override: Option<usize>,
}

fn run_bench_mode(ctx: &BenchScenarioCtx<'_>, spec: &BenchModeSpec) -> BenchRow {
    let scenario_name = ctx.name;
    let params = ctx.params;
    let ir = ctx.ir;
    let fixed_groups = ctx.fixed_groups;
    let budget_ms = ctx.budget_ms;
    let checkpoints_ms = ctx.checkpoints_ms;
    let mode_label = spec.label;
    let mut cfg = CooperativeConfig {
        engine_mode: spec.mode,
        total_threads: spec.total_threads,
        heuristic_workers_override: spec.heuristic_workers_override,
        exact_threads_override: spec.exact_threads_override,
        exact_warm_start_wait_ms: 1_500,
        exact_live_injection: true,
        exact_disable_logging: true,
        ..Default::default()
    };
    cfg.heuristic.seed = BENCH_SEED;
    cfg.heuristic.stop_on_first_solution = false;
    cfg.heuristic.time_limit_ms = Some(budget_ms);
    cfg.validate().unwrap();
    let slots = cfg.resolve_slots();

    let mut time_to_first_ms: Option<u64> = None;
    let mut obj_first: Option<f64> = None;
    let mut checkpoint_objs: Vec<Option<f64>> = vec![None; checkpoints_ms.len()];
    let mut prev_obj: Option<f64> = None;

    let started = Instant::now();
    let outcome =
        solve_configured_ir_cooperative_with_events(params, ir, &cfg, &CancelToken::new(), |ev| {
            if let IrSolverEvent::Incumbent(inc) = ev {
                let wall_ms = started.elapsed().as_millis() as u64;
                if let Some(prev) = prev_obj {
                    assert!(
                        inc.objective < prev - 1e-9,
                        "{scenario_name} [{mode_label}]: incumbents must decrease ({} >= {})",
                        inc.objective,
                        prev
                    );
                }
                prev_obj = Some(inc.objective);
                if time_to_first_ms.is_none() {
                    time_to_first_ms = Some(wall_ms);
                    obj_first = Some(inc.objective);
                }
                for (slot, &cp_ms) in checkpoint_objs.iter_mut().zip(checkpoints_ms.iter()) {
                    if wall_ms <= cp_ms {
                        *slot = Some(inc.objective);
                    }
                }
            }
        })
        .unwrap_or_else(|e| panic!("{scenario_name} [{mode_label}] bench failed: {e}"));
    let elapsed = started.elapsed();

    let final_obj = outcome.best_solution.as_ref().map(|s| s.objective);
    // Propagate last known objective to any later checkpoint if the run finished early (e.g. Optimal)
    // or had no new incumbent after an earlier checkpoint.
    let mut running = obj_first;
    for (i, &cp_ms) in checkpoints_ms.iter().enumerate() {
        if let Some(v) = checkpoint_objs[i] {
            running = Some(v);
        } else if let Some(t1) = time_to_first_ms
            && t1 <= cp_ms
        {
            checkpoint_objs[i] = running;
        }
    }
    if let Some(last) = checkpoint_objs.last_mut()
        && last.is_none()
    {
        *last = final_obj;
    }

    if let Some(sol) = outcome.best_solution.as_ref() {
        verify_colloscope_solution(
            &format!("{scenario_name} [{mode_label}]"),
            params,
            ir,
            fixed_groups,
            &sol.base_values,
            sol.objective,
            outcome.stats.best_bound,
        );
    }

    BenchRow {
        mode_label,
        slots,
        status: outcome.status,
        time_to_first_ms,
        obj_first,
        checkpoint_objs,
        final_obj,
        best_bound: outcome.stats.best_bound,
        ir_nodes: outcome.stats.nodes,
        exact_nodes: outcome.stats.exact_nodes,
        elapsed,
    }
}

fn bench_scenario(
    name: &str,
    inner: &InnerData,
    solve_cfg: SolveConfig,
    budget_ms: u64,
    checkpoints_ms: &[u64],
) {
    let params = &inner.params;
    let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
    let t_ir = Instant::now();
    let ir = solve_cfg
        .build_ir(inner, &mut |_| {})
        .unwrap_or_else(|e| panic!("{name}: build_ir failed: {e}"));
    let dt_ir = t_ir.elapsed();
    let ir_stats = ir.stats();
    let plan = build_ir_epoch_plan(params, &ir);

    println!(
        "\n========================================================================================"
    );
    println!("BENCHMARK: {name}  (budget={}s)", budget_ms / 1_000);
    println!(
        "  IR build: {} ms | base={} extras={} constraints={} objectives={} epochs={}",
        dt_ir.as_millis(),
        ir_stats.num_base_vars,
        ir_stats.num_extras,
        ir_stats.num_constraints,
        ir_stats.num_objectives,
        plan.epochs.len(),
    );
    println!(
        "========================================================================================"
    );

    let modes: [BenchModeSpec; 4] = [
        BenchModeSpec {
            label: "HeuristicOnly",
            mode: EngineMode::HeuristicOnly,
            total_threads: Some(4),
            heuristic_workers_override: None,
            exact_threads_override: None,
        },
        BenchModeSpec {
            label: "ExactOnly(4t)",
            mode: EngineMode::ExactOnly,
            total_threads: Some(4),
            heuristic_workers_override: None,
            exact_threads_override: Some(4),
        },
        BenchModeSpec {
            label: "Hybrid(auto)",
            mode: EngineMode::HybridCooperative,
            total_threads: None,
            heuristic_workers_override: None,
            exact_threads_override: None,
        },
        BenchModeSpec {
            label: "Hybrid(2h+4e)",
            mode: EngineMode::HybridCooperative,
            total_threads: Some(6),
            heuristic_workers_override: Some(2),
            exact_threads_override: Some(4),
        },
    ];

    let ctx = BenchScenarioCtx {
        name,
        params,
        ir: &ir,
        fixed_groups: &fixed_groups,
        budget_ms,
        checkpoints_ms,
    };

    let rows: Vec<BenchRow> = modes
        .iter()
        .map(|spec| run_bench_mode(&ctx, spec))
        .collect();

    print!(
        "{:<15} {:>6} {:<10} {:>8} {:>9}",
        "Mode", "Slots", "Status", "t_1st", "1st_obj"
    );
    for &cp_ms in checkpoints_ms {
        print!(" {:>9}", format!("@{}s", cp_ms / 1_000));
    }
    println!(
        " {:>9} {:>11} {:>10} {:>9} {:>7}",
        "Bound", "Gap", "IR_nodes", "Exact_nds", "Wall"
    );
    println!("{}", "-".repeat(100 + checkpoints_ms.len() * 10));

    for row in &rows {
        print!(
            "{:<15} {:>6} {:<10} {:>8} {:>9}",
            row.mode_label,
            fmt_slots(row.slots),
            format!("{:?}", row.status),
            fmt_opt_ms(row.time_to_first_ms),
            fmt_opt_f64(row.obj_first),
        );
        for &cp_obj in &row.checkpoint_objs {
            print!(" {:>9}", fmt_opt_f64(cp_obj));
        }
        println!(
            " {:>9} {:>11} {:>10} {:>9} {:>6.2}s",
            fmt_opt_f64(row.best_bound),
            fmt_gap(row.final_obj, row.best_bound, row.status),
            row.ir_nodes,
            row.exact_nodes,
            row.elapsed.as_secs_f64(),
        );
    }
}

#[test]
#[ignore]
fn bench_highs_cooperative() {
    let host_cpus = available_cpus();
    let auto_budget = resolve_auto_total_slots(host_cpus);
    let auto_slots = CooperativeConfig::default().resolve_slots();

    println!(
        "\n########################################################################################"
    );
    println!(
        "COMPARATIVE BENCHMARK: HeuristicOnly vs ExactOnly vs HybridCooperative (HiGHS, seed=0x{BENCH_SEED:016X})"
    );
    println!(
        "  Host: {} logical CPUs | auto budget={} -> default Hybrid slots={}",
        host_cpus,
        auto_budget,
        fmt_slots(auto_slots),
    );
    println!(
        "########################################################################################"
    );

    let hogwarts = load_hogwarts();
    let fixed_cfg = SolveConfig::default().sanitize(&hogwarts.params);
    let mut free_anchored_cfg = SolveConfig::default().sanitize(&hogwarts.params);
    for gd in free_anchored_cfg.group_lists.values_mut() {
        gd.recompute = Some(GroupListRecompute {
            previous_values_as_objective: true,
        });
    }

    let synthetic_48s = build_large_synthetic_class();
    let synth_48s_cfg = SolveConfig::default().sanitize(&synthetic_48s.params);

    let tight_33s = build_tight_coupled_synthetic_class();
    let tight_33s_cfg = SolveConfig::default().sanitize(&tight_33s.params);

    let soft_4w_2s = build_soft_synthetic_class(4, 2, 6, 4);
    let soft_4w_2s_cfg = SolveConfig::default().sanitize(&soft_4w_2s.params);

    let scenarios: [(&str, &InnerData, SolveConfig, u64, &[u64]); 5] = [
        (
            "soft_4w_2s",
            &soft_4w_2s,
            soft_4w_2s_cfg,
            5_000,
            &[2_000, 5_000],
        ),
        (
            "hogwarts_fixed",
            &hogwarts,
            fixed_cfg,
            10_000,
            &[2_000, 10_000],
        ),
        (
            "hogwarts_free",
            &hogwarts,
            free_anchored_cfg,
            10_000,
            &[2_000, 10_000],
        ),
        (
            "synthetic_48s",
            &synthetic_48s,
            synth_48s_cfg,
            10_000,
            &[2_000, 10_000],
        ),
        (
            "tight_coupled_synthetic_33s",
            &tight_33s,
            tight_33s_cfg,
            8_000,
            &[2_000, 8_000],
        ),
    ];

    for (name, inner, cfg, budget_ms, checkpoints) in scenarios {
        bench_scenario(name, inner, cfg, budget_ms, checkpoints);
    }
}
