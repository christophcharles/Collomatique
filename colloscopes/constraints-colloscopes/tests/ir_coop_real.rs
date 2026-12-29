//! Real-subprocess domain integration tests and comparative benchmarks for
//! `collomatique_constraints_colloscopes::solve_configured_ir_cooperative*`
//! (`harness = false`, using `&EngineExe::Current`).
//!
//! When invoked with `--rpc-engine`, this binary acts as the CoinCBC RPC engine child
//! process via `collomatique_rpc_engine::run_engine`.
//!
//! Run default functional tests:
//! ```bash
//! cargo test -p collomatique-constraints-colloscopes --test ir_coop_real -- --nocapture
//! ```
//!
//! Run side-by-side comparative benchmarks (`HeuristicOnly` vs `CbcOnly` vs `HybridCooperative`):
//! ```bash
//! cargo test --release -p collomatique-constraints-colloscopes --test ir_coop_real -- --bench
//! ```

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::num::NonZeroU32;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use collomatique_constraints_colloscopes::{
    BuildMode, ColloscopeEvaluator, CompiledEvaluator, ConfiguredColloscopeEvaluator,
    ConfiguredIrModel, CooperativeConfig, CooperativeEvent, EngineExe, EngineMode, ExactPhase,
    ExactTelemetry, GroupListRecompute, SolveConfig, build_ir_epoch_plan, decode_ir_solution,
    solve_configured_ir_cooperative, solve_configured_ir_cooperative_with_events,
    solve_configured_ir_cooperative_with_telemetry,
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

type TestFn = fn();

struct TestCase {
    name: &'static str,
    run: TestFn,
}

const TESTS: &[TestCase] = &[
    TestCase {
        name: "hogwarts_fixed_hybrid_and_cbc_only",
        run: hogwarts_fixed_hybrid_and_cbc_only,
    },
    TestCase {
        name: "fixtures_optimal_and_infeasible_proofs",
        run: fixtures_optimal_and_infeasible_proofs,
    },
    TestCase {
        name: "synthetics_48s_and_tight_33s_hybrid_cooperation",
        run: synthetics_48s_and_tight_33s_hybrid_cooperation,
    },
    TestCase {
        name: "telemetry_and_cbc_logs_on_hogwarts_and_optimal_fixture",
        run: telemetry_and_cbc_logs_on_hogwarts_and_optimal_fixture,
    },
];

#[derive(Default)]
struct CliOptions {
    bench: bool,
    list: bool,
    ignored_only: bool,
    include_ignored: bool,
    exact: bool,
    quiet: bool,
    filters: Vec<String>,
    skips: Vec<String>,
}

fn parse_cli_args(args: &[String]) -> Result<CliOptions, String> {
    let mut opts = CliOptions::default();
    let mut i = 0;
    let mut after_double_dash = false;

    while i < args.len() {
        let arg = &args[i];
        if after_double_dash {
            opts.filters.push(arg.clone());
            i += 1;
            continue;
        }
        match arg.as_str() {
            "--" => {
                after_double_dash = true;
                i += 1;
            }
            "--bench" => {
                opts.bench = true;
                i += 1;
            }
            "--list" => {
                opts.list = true;
                i += 1;
            }
            "--ignored" => {
                opts.ignored_only = true;
                i += 1;
            }
            "--include-ignored" => {
                opts.include_ignored = true;
                i += 1;
            }
            "--exact" => {
                opts.exact = true;
                i += 1;
            }
            "-q" | "--quiet" => {
                opts.quiet = true;
                i += 1;
            }
            "--nocapture" | "--show-output" => {
                i += 1;
            }
            "--test-threads" | "--format" | "--color" | "--logfile" => {
                if i + 1 >= args.len() {
                    return Err(format!("missing value for option {arg}"));
                }
                i += 2;
            }
            "--skip" => {
                if i + 1 >= args.len() {
                    return Err("missing value for option --skip".to_string());
                }
                opts.skips.push(args[i + 1].clone());
                i += 2;
            }
            s if s.starts_with("--test-threads=")
                || s.starts_with("--format=")
                || s.starts_with("--color=")
                || s.starts_with("--logfile=") =>
            {
                i += 1;
            }
            s if let Some(pat) = s.strip_prefix("--skip=") => {
                opts.skips.push(pat.to_string());
                i += 1;
            }
            s if s.starts_with('-') => {
                // Ignore any other benign libtest flags cleanly so Cargo invocations never fail.
                i += 1;
            }
            positional => {
                opts.filters.push(positional.to_string());
                i += 1;
            }
        }
    }

    Ok(opts)
}

fn matches_filters(name: &str, opts: &CliOptions) -> bool {
    // None of the tests in this harness are marked ignored.
    if opts.ignored_only && !opts.include_ignored {
        return false;
    }
    if opts.skips.iter().any(|s| {
        if opts.exact {
            name == s
        } else {
            name.contains(s.as_str())
        }
    }) {
        return false;
    }
    if opts.filters.is_empty() {
        return true;
    }
    opts.filters.iter().any(|f| {
        if opts.exact {
            name == f
        } else {
            name.contains(f.as_str())
        }
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "--rpc-engine") {
        return match collomatique_rpc_engine::run_engine::<collomatique_rpc::NoApp, _>(
            |m| match m {},
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("rpc-engine error: {err:#}");
                ExitCode::FAILURE
            }
        };
    }

    let opts = match parse_cli_args(&args) {
        Ok(o) => o,
        Err(msg) => {
            eprintln!("ir_coop_real argument error: {msg}");
            return ExitCode::FAILURE;
        }
    };

    if opts.bench && !opts.list && !opts.ignored_only {
        return match std::panic::catch_unwind(|| run_comparative_benchmarks(&opts)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }

    let selected: Vec<&TestCase> = TESTS
        .iter()
        .filter(|tc| matches_filters(tc.name, &opts))
        .collect();

    if opts.list {
        for tc in &selected {
            println!("{}: test", tc.name);
        }
        return ExitCode::SUCCESS;
    }

    if !opts.quiet {
        println!("\nrunning {} tests", selected.len());
    }

    let mut passed = 0usize;
    let mut failed = Vec::new();
    for tc in &selected {
        let res = std::panic::catch_unwind(tc.run);
        match res {
            Ok(()) => {
                passed += 1;
                if !opts.quiet {
                    println!("test {} ... ok", tc.name);
                }
            }
            Err(_) => {
                failed.push(tc.name);
                println!("test {} ... FAILED", tc.name);
            }
        }
    }

    let status_word = if failed.is_empty() { "ok" } else { "FAILED" };
    if !opts.quiet || !failed.is_empty() {
        println!(
            "\ntest result: {status_word}. {passed} passed; {} failed; 0 ignored; 0 measured; {} filtered out",
            failed.len(),
            TESTS.len().saturating_sub(selected.len()),
        );
    }

    if failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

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
            IrSolverEvent::Snapshot(_) => {}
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

// ---------------------------------------------------------------------------
// Default functional integration tests (run by `cargo test --workspace`)
// ---------------------------------------------------------------------------

fn hogwarts_fixed_hybrid_and_cbc_only() {
    let inner = load_hogwarts();
    let params = &inner.params;
    let solve_cfg = SolveConfig::default().sanitize(params);
    let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
    let ir = solve_cfg
        .build_ir(&inner, &mut |_| {})
        .expect("Hogwarts fixed build_ir succeeds");

    // 1. HybridCooperative first-solution.
    {
        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(2),
            exact_warm_start_wait_ms: 1_500,
            ..Default::default()
        };
        cfg.heuristic.stop_on_first_solution = true;
        cfg.heuristic.time_limit_ms = Some(15_000);

        let outcome = solve_configured_ir_cooperative(
            params,
            &ir,
            &EngineExe::Current,
            &cfg,
            &CancelToken::new(),
        )
        .expect("Hogwarts HybridCooperative first-solution must succeed");

        assert!(
            matches!(
                outcome.status,
                SolveStatus::FirstSolutionFound | SolveStatus::Optimal
            ),
            "unexpected status for Hogwarts hybrid first-solution: {:?}",
            outcome.status
        );
        let sol = outcome
            .best_solution
            .as_ref()
            .expect("Hogwarts hybrid first-solution must produce a solution");
        verify_colloscope_solution(
            "hogwarts_fixed hybrid first",
            params,
            &ir,
            &fixed_groups,
            &sol.base_values,
            sol.objective,
            outcome.stats.best_bound,
        );
    }

    // 2. HybridCooperative 3s anytime with live event stream.
    {
        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(3),
            exact_warm_start_wait_ms: 500,
            exact_live_injection: true,
            ..Default::default()
        };
        cfg.heuristic.stop_on_first_solution = false;
        cfg.heuristic.time_limit_ms = Some(3_000);

        let mut events = Vec::new();
        let outcome = solve_configured_ir_cooperative_with_events(
            params,
            &ir,
            &EngineExe::Current,
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .expect("Hogwarts HybridCooperative 3s anytime must succeed");

        assert_event_stream_invariants("hogwarts_fixed hybrid 3s", &events, &outcome);
        let sol = outcome
            .best_solution
            .as_ref()
            .expect("Hogwarts hybrid 3s anytime must find a verified solution");
        verify_colloscope_solution(
            "hogwarts_fixed hybrid 3s",
            params,
            &ir,
            &fixed_groups,
            &sol.base_values,
            sol.objective,
            outcome.stats.best_bound,
        );
        println!(
            "  [hogwarts_fixed hybrid 3s] status={:?} obj={:.1} bound={:?} ir_nodes={} cbc_nodes={}",
            outcome.status,
            sol.objective,
            outcome.stats.best_bound,
            outcome.stats.nodes,
            outcome.stats.exact_nodes,
        );
    }

    // 3. CbcOnly 3s short run.
    {
        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::ExactOnly,
            ..Default::default()
        };
        cfg.heuristic.stop_on_first_solution = false;
        cfg.heuristic.time_limit_ms = Some(3_000);

        let mut events = Vec::new();
        let outcome = solve_configured_ir_cooperative_with_events(
            params,
            &ir,
            &EngineExe::Current,
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .expect("Hogwarts CbcOnly 3s run must complete cleanly");

        assert_event_stream_invariants("hogwarts_fixed cbc_only 3s", &events, &outcome);
        assert_eq!(
            outcome.stats.nodes, 0,
            "CbcOnly must execute 0 heuristic IR nodes"
        );
        if let Some(sol) = outcome.best_solution.as_ref() {
            verify_colloscope_solution(
                "hogwarts_fixed cbc_only 3s",
                params,
                &ir,
                &fixed_groups,
                &sol.base_values,
                sol.objective,
                outcome.stats.best_bound,
            );
        } else if let Some(bound) = outcome.stats.best_bound {
            assert!(
                bound.is_finite(),
                "CbcOnly reported non-finite dual bound: {bound}"
            );
        }
        println!(
            "  [hogwarts_fixed cbc_only 3s] status={:?} obj={:?} bound={:?} cbc_nodes={}",
            outcome.status,
            outcome.best_solution.as_ref().map(|s| s.objective),
            outcome.stats.best_bound,
            outcome.stats.exact_nodes,
        );
    }
}

fn fixtures_optimal_and_infeasible_proofs() {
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

        // CbcOnly exact solve.
        let mut cbc_cfg = CooperativeConfig {
            engine_mode: EngineMode::ExactOnly,
            ..Default::default()
        };
        cbc_cfg.heuristic.time_limit_ms = Some(15_000);
        let cbc_out = solve_configured_ir_cooperative(
            params,
            &ir,
            &EngineExe::Current,
            &cbc_cfg,
            &CancelToken::new(),
        )
        .unwrap_or_else(|e| panic!("{fixture_name} CbcOnly failed: {e}"));
        assert_eq!(
            cbc_out.status,
            SolveStatus::Optimal,
            "{fixture_name}: CbcOnly expected Optimal, got {:?}",
            cbc_out.status
        );
        let cbc_sol = cbc_out
            .best_solution
            .as_ref()
            .unwrap_or_else(|| panic!("{fixture_name}: CbcOnly Optimal must carry best_solution"));
        let cbc_bound = cbc_out
            .stats
            .best_bound
            .unwrap_or_else(|| panic!("{fixture_name}: CbcOnly Optimal must carry best_bound"));
        assert!(
            (cbc_bound - cbc_sol.objective).abs() < 1e-4,
            "{fixture_name}: CbcOnly tight bound mismatch ({cbc_bound} vs {})",
            cbc_sol.objective
        );
        verify_colloscope_solution(
            &format!("{fixture_name} CbcOnly"),
            params,
            &ir,
            &fixed_groups,
            &cbc_sol.base_values,
            cbc_sol.objective,
            cbc_out.stats.best_bound,
        );

        // HybridCooperative exact solve: proves Optimal via CBC, or Exhausted when a tiny
        // fixture's search tree is exhaustively closed by the heuristic before CBC spawns.
        let mut hybrid_cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(2),
            exact_warm_start_wait_ms: 100,
            ..Default::default()
        };
        hybrid_cfg.heuristic.time_limit_ms = Some(15_000);
        let hybrid_out = solve_configured_ir_cooperative(
            params,
            &ir,
            &EngineExe::Current,
            &hybrid_cfg,
            &CancelToken::new(),
        )
        .unwrap_or_else(|e| panic!("{fixture_name} HybridCooperative failed: {e}"));
        assert!(
            matches!(
                hybrid_out.status,
                SolveStatus::Optimal | SolveStatus::Exhausted
            ),
            "{fixture_name}: HybridCooperative expected Optimal or Exhausted, got {:?}",
            hybrid_out.status
        );
        let hybrid_sol = hybrid_out
            .best_solution
            .as_ref()
            .unwrap_or_else(|| panic!("{fixture_name}: Hybrid must carry best_solution"));
        if hybrid_out.status == SolveStatus::Optimal {
            let hybrid_bound = hybrid_out
                .stats
                .best_bound
                .unwrap_or_else(|| panic!("{fixture_name}: Hybrid Optimal must carry best_bound"));
            assert!(
                (hybrid_bound - hybrid_sol.objective).abs() < 1e-4,
                "{fixture_name}: Hybrid tight bound mismatch ({hybrid_bound} vs {})",
                hybrid_sol.objective
            );
        }
        verify_colloscope_solution(
            &format!("{fixture_name} Hybrid"),
            params,
            &ir,
            &fixed_groups,
            &hybrid_sol.base_values,
            hybrid_sol.objective,
            hybrid_out.stats.best_bound,
        );

        assert!(
            (cbc_sol.objective - hybrid_sol.objective).abs() < 1e-4,
            "{fixture_name}: CbcOnly optimal ({}) != Hybrid optimal ({})",
            cbc_sol.objective,
            hybrid_sol.objective
        );
        println!(
            "  [fixture {fixture_name}] CbcOnly={:?} obj={:.1} bound={cbc_bound:.1} | Hybrid={:?} obj={:.1} bound={:?}",
            cbc_out.status,
            cbc_sol.objective,
            hybrid_out.status,
            hybrid_sol.objective,
            hybrid_out.stats.best_bound,
        );
    }

    // Mutated infeasible `single_teacher_single_slot` -> proved Infeasible by both CbcOnly and HybridCooperative.
    {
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
        let inner = app.get_data().get_inner_data().clone();

        let solve_cfg = SolveConfig::default().sanitize(&inner.params);
        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .expect("infeasible build_ir succeeds");

        for mode in [EngineMode::ExactOnly, EngineMode::HybridCooperative] {
            let mut cfg = CooperativeConfig {
                engine_mode: mode,
                total_threads: Some(2),
                exact_warm_start_wait_ms: 100,
                ..Default::default()
            };
            cfg.heuristic.time_limit_ms = Some(10_000);
            let outcome = solve_configured_ir_cooperative(
                &inner.params,
                &ir,
                &EngineExe::Current,
                &cfg,
                &CancelToken::new(),
            )
            .unwrap_or_else(|e| panic!("infeasible fixture {mode:?} failed: {e}"));
            assert_eq!(
                outcome.status,
                SolveStatus::Infeasible,
                "infeasible fixture {mode:?}: expected Infeasible, got {:?}",
                outcome.status
            );
            assert!(
                outcome.best_solution.is_none(),
                "infeasible fixture {mode:?}: best_solution must be None"
            );
        }
    }
}

fn synthetics_48s_and_tight_33s_hybrid_cooperation() {
    let scenarios: [(&str, InnerData); 2] = [
        ("synthetic_48s", build_large_synthetic_class()),
        (
            "tight_coupled_synthetic_33s",
            build_tight_coupled_synthetic_class(),
        ),
    ];

    for (name, inner) in scenarios {
        let params = &inner.params;
        let solve_cfg = SolveConfig::default().sanitize(params);
        let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .unwrap_or_else(|e| panic!("{name}: build_ir failed: {e}"));

        // 1. First-solution HybridCooperative.
        let mut first_cfg = CooperativeConfig {
            engine_mode: EngineMode::HybridCooperative,
            total_threads: Some(2),
            exact_warm_start_wait_ms: 1_500,
            ..Default::default()
        };
        first_cfg.heuristic.stop_on_first_solution = true;
        first_cfg.heuristic.time_limit_ms = Some(15_000);

        let first_out = solve_configured_ir_cooperative(
            params,
            &ir,
            &EngineExe::Current,
            &first_cfg,
            &CancelToken::new(),
        )
        .unwrap_or_else(|e| panic!("{name} first-solution failed: {e}"));
        assert!(
            matches!(
                first_out.status,
                SolveStatus::FirstSolutionFound | SolveStatus::Optimal
            ),
            "{name}: expected FirstSolutionFound/Optimal, got {:?}",
            first_out.status
        );
        let first_sol = first_out
            .best_solution
            .as_ref()
            .unwrap_or_else(|| panic!("{name}: first-solution must return a solution"));
        verify_colloscope_solution(
            &format!("{name} hybrid first"),
            params,
            &ir,
            &fixed_groups,
            &first_sol.base_values,
            first_sol.objective,
            first_out.stats.best_bound,
        );

        // 2. 2s anytime HybridCooperative.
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
            &EngineExe::Current,
            &any_cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .unwrap_or_else(|e| panic!("{name} 2s anytime failed: {e}"));
        assert_event_stream_invariants(&format!("{name} hybrid 2s"), &events, &any_out);
        let any_sol = any_out
            .best_solution
            .as_ref()
            .unwrap_or_else(|| panic!("{name}: 2s anytime must return a solution"));
        verify_colloscope_solution(
            &format!("{name} hybrid 2s"),
            params,
            &ir,
            &fixed_groups,
            &any_sol.base_values,
            any_sol.objective,
            any_out.stats.best_bound,
        );
        println!(
            "  [{name} hybrid 2s] status={:?} obj={:.1} bound={:?} ir_nodes={} cbc_nodes={}",
            any_out.status,
            any_sol.objective,
            any_out.stats.best_bound,
            any_out.stats.nodes,
            any_out.stats.exact_nodes,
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

fn assert_normalized_non_empty_cbc_logs(label: &str, events: &[CooperativeEvent]) -> usize {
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
        "{label}: expected non-empty CbcLogLines when cbc_disable_logging == false"
    );
    assert!(
        log_lines.iter().any(|l| !l.trim().is_empty()),
        "{label}: expected at least one non-blank CBC console line"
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

fn telemetry_and_cbc_logs_on_hogwarts_and_optimal_fixture() {
    // Subcase 1: Optimal fixture in CbcOnly with live CoinCBC logging enabled.
    {
        let fixture_name = "consecutive_teachers_recursive.collomatique";
        let inner = attach_default_group_list_if_empty(load_fixture(fixture_name));
        let params = &inner.params;
        let solve_cfg = SolveConfig::default().sanitize(params);
        let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .unwrap_or_else(|e| panic!("{fixture_name}: build_ir failed: {e}"));

        let mut cfg = CooperativeConfig {
            engine_mode: EngineMode::ExactOnly,
            exact_disable_logging: false,
            ..Default::default()
        };
        cfg.heuristic.time_limit_ms = Some(15_000);

        let mut events = Vec::new();
        let outcome = solve_configured_ir_cooperative_with_telemetry(
            params,
            &ir,
            &EngineExe::Current,
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .unwrap_or_else(|e| panic!("{fixture_name} CbcOnly telemetry solve failed: {e}"));

        assert_eq!(
            outcome.status,
            SolveStatus::Optimal,
            "{fixture_name}: expected Optimal, got {:?}",
            outcome.status
        );
        assert!(
            outcome.stats.first_solution_ms.is_some(),
            "{fixture_name}: expected first_solution_ms to be recorded"
        );
        assert!(
            matches!(
                events.last(),
                Some(CooperativeEvent::Solver(IrSolverEvent::Finished(out)))
                    if out.status == SolveStatus::Optimal
            ),
            "{fixture_name}: Finished(Optimal) must be strictly the last event"
        );

        let solver_events: Vec<IrSolverEvent> = events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::Solver(s) => Some(s.clone()),
                _ => None,
            })
            .collect();
        assert_event_stream_invariants(
            "telemetry_optimal_fixture CbcOnly",
            &solver_events,
            &outcome,
        );

        let sol = outcome
            .best_solution
            .as_ref()
            .expect("CbcOnly Optimal must carry best_solution");
        assert_eq!(
            sol.source,
            IncumbentSource::ExternalExact,
            "{fixture_name}: CbcOnly incumbent source must be ExternalExact"
        );
        for ev in &solver_events {
            if let IrSolverEvent::Incumbent(inc) = ev {
                assert_eq!(
                    inc.source,
                    IncumbentSource::ExternalExact,
                    "{fixture_name}: every CbcOnly incumbent event must carry ExternalExact"
                );
            }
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
                ExactPhase::LoweringIlp,
                ExactPhase::Starting,
                ExactPhase::Running,
                ExactPhase::Done,
            ],
            "{fixture_name}: unexpected CbcOnly phase sequence: {phases:?}"
        );

        let final_tel = statuses
            .last()
            .expect("CbcOnly must emit terminal CbcStatus");
        assert!(
            final_tel.ilp_cols.is_some_and(|c| c > 0),
            "{fixture_name}: expected positive ilp_cols, got {:?}",
            final_tel.ilp_cols
        );
        assert!(
            final_tel.ilp_rows.is_some_and(|r| r > 0),
            "{fixture_name}: expected positive ilp_rows, got {:?}",
            final_tel.ilp_rows
        );
        assert!(
            final_tel.exact_incumbents_received >= 1,
            "{fixture_name}: expected exact_incumbents_received >= 1, got {}",
            final_tel.exact_incumbents_received
        );
        assert!(
            final_tel.exact_incumbents_accepted >= 1,
            "{fixture_name}: expected exact_incumbents_accepted >= 1, got {}",
            final_tel.exact_incumbents_accepted
        );
        let dual_bound = final_tel
            .dual_bound
            .expect("CbcOnly Optimal must report dual_bound");
        assert!(dual_bound.is_finite() && dual_bound.abs() < 1e30);
        assert!(
            (dual_bound - sol.objective).abs() < 1e-4,
            "{fixture_name}: dual_bound ({dual_bound}) != optimal objective ({})",
            sol.objective
        );

        let num_logs = assert_normalized_non_empty_cbc_logs(fixture_name, &events);

        verify_colloscope_solution(
            "telemetry_optimal_fixture CbcOnly",
            params,
            &ir,
            &fixed_groups,
            &sol.base_values,
            sol.objective,
            outcome.stats.best_bound,
        );

        let compiled = CompiledEvaluator::from_model(&ir);
        let mut scratch = compiled.new_scratch();
        let by_tag = compiled
            .eval_objective_by_tag(&sol.base_values, &mut scratch)
            .expect("eval_objective_by_tag must succeed on optimal fixture");
        let tag_sum: f64 = by_tag.values().sum();
        assert!(
            (tag_sum - sol.objective).abs() < 1e-6,
            "{fixture_name}: eval_objective_by_tag sum ({tag_sum}) != objective ({})",
            sol.objective
        );

        println!(
            "  [telemetry fixture {fixture_name}] status={:?} obj={:.1} dual={dual_bound:.1} ilp={}x{} logs={num_logs}",
            outcome.status,
            sol.objective,
            final_tel.ilp_cols.unwrap(),
            final_tel.ilp_rows.unwrap(),
        );
    }

    // Subcase 2: Hogwarts in HybridCooperative (3 threads = 2 heuristic + 1 CBC) with live logs.
    {
        let inner = load_hogwarts();
        let params = &inner.params;
        let solve_cfg = SolveConfig::default().sanitize(params);
        let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .expect("Hogwarts build_ir succeeds");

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
            &EngineExe::Current,
            &cfg,
            &CancelToken::new(),
            |ev| events.push(ev),
        )
        .expect("Hogwarts HybridCooperative telemetry solve must succeed");

        assert!(
            matches!(outcome.status, SolveStatus::Stopped | SolveStatus::Optimal),
            "Hogwarts hybrid expected Stopped or Optimal, got {:?}",
            outcome.status
        );
        assert!(
            outcome.stats.first_solution_ms.is_some(),
            "Hogwarts hybrid must record first_solution_ms"
        );
        assert!(
            matches!(
                events.last(),
                Some(CooperativeEvent::Solver(IrSolverEvent::Finished(_)))
            ),
            "Hogwarts hybrid: Finished must be strictly the last event"
        );

        let solver_events: Vec<IrSolverEvent> = events
            .iter()
            .filter_map(|ev| match ev {
                CooperativeEvent::Solver(s) => Some(s.clone()),
                _ => None,
            })
            .collect();
        assert_event_stream_invariants("telemetry_hogwarts hybrid 5s", &solver_events, &outcome);

        let mut snapshot_workers_with_stats = HashSet::new();
        for ev in &solver_events {
            if let IrSolverEvent::Snapshot(snap) = ev {
                let wid = snap
                    .worker_id
                    .expect("Hogwarts 2-worker hybrid snapshot must carry worker_id");
                assert!(wid < 2, "unexpected heuristic worker_id {wid}");
                assert!(
                    snap.worker_stats.is_some(),
                    "Hogwarts 2-worker hybrid snapshot must carry worker_stats"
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
            "Hogwarts hybrid: unexpected CBC phase sequence: {phases:?}"
        );

        let final_tel = statuses
            .last()
            .expect("Hogwarts hybrid must emit terminal CbcStatus");
        assert!(final_tel.ilp_cols.is_some_and(|c| c > 0));
        assert!(final_tel.ilp_rows.is_some_and(|r| r > 0));
        assert!(
            final_tel.warm_start_sent,
            "Hogwarts hybrid expected warm_start_sent == true, got {final_tel:?}"
        );

        let sol = outcome
            .best_solution
            .as_ref()
            .expect("Hogwarts hybrid must carry best_solution");
        // Verify every reported CoinCBC dual bound is finite, non-sentinel, and a valid lower bound.
        // In unoptimized debug builds CoinCBC may still be in presolve/root LP at t = 5s (`None`),
        // whereas if Optimal is proven or a bound is published it must satisfy `dual_bound <= obj`.
        for st in &statuses {
            if let Some(b) = st.dual_bound {
                assert!(
                    b.is_finite() && b.abs() < 1e30,
                    "Hogwarts hybrid dual_bound must be finite and non-sentinel, got {b}"
                );
                assert!(
                    b <= sol.objective + 1e-6,
                    "Hogwarts hybrid dual_bound ({b}) > best objective ({})",
                    sol.objective
                );
            }
        }
        if outcome.status == SolveStatus::Optimal {
            let b = final_tel
                .dual_bound
                .expect("Hogwarts hybrid Optimal must report a valid CoinCBC dual_bound");
            assert!(
                (b - sol.objective).abs() < 1e-4,
                "Hogwarts hybrid Optimal dual_bound ({b}) != objective ({})",
                sol.objective
            );
        }

        let num_logs = assert_normalized_non_empty_cbc_logs("hogwarts hybrid 5s", &events);

        verify_colloscope_solution(
            "telemetry_hogwarts hybrid 5s",
            params,
            &ir,
            &fixed_groups,
            &sol.base_values,
            sol.objective,
            outcome.stats.best_bound,
        );

        let compiled = CompiledEvaluator::from_model(&ir);
        let mut scratch = compiled.new_scratch();
        let by_tag = compiled
            .eval_objective_by_tag(&sol.base_values, &mut scratch)
            .expect("eval_objective_by_tag must succeed on hogwarts");
        assert!(
            !by_tag.is_empty(),
            "Hogwarts eval_objective_by_tag must be non-empty"
        );
        let tag_sum: f64 = by_tag.values().sum();
        assert!(
            (tag_sum - sol.objective).abs() < 1e-6,
            "Hogwarts eval_objective_by_tag sum ({tag_sum}) != objective ({})",
            sol.objective
        );

        println!(
            "  [telemetry hogwarts hybrid 5s] status={:?} obj={:.1} dual={:?} t_1st={:?}ms warm_start={} ilp={}x{} logs={num_logs}",
            outcome.status,
            sol.objective,
            final_tel.dual_bound,
            outcome.stats.first_solution_ms,
            final_tel.warm_start_sent,
            final_tel.ilp_cols.unwrap(),
            final_tel.ilp_rows.unwrap(),
        );
    }
}

// ---------------------------------------------------------------------------
// Comparative `--bench` mode (HeuristicOnly vs CbcOnly vs HybridCooperative)
// ---------------------------------------------------------------------------

struct BenchRow {
    mode_label: &'static str,
    status: SolveStatus,
    time_to_first_ms: Option<u64>,
    obj_first: Option<f64>,
    checkpoint_objs: Vec<Option<f64>>,
    final_obj: Option<f64>,
    best_bound: Option<f64>,
    ir_nodes: u64,
    cbc_nodes: u64,
    elapsed: Duration,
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

struct BenchScenarioCtx<'a> {
    name: &'a str,
    params: &'a Parameters,
    ir: &'a ConfiguredIrModel,
    fixed_groups: &'a BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    budget_ms: u64,
    checkpoints_ms: &'a [u64],
}

fn run_bench_mode(
    ctx: &BenchScenarioCtx<'_>,
    mode: EngineMode,
    mode_label: &'static str,
) -> BenchRow {
    let scenario_name = ctx.name;
    let params = ctx.params;
    let ir = ctx.ir;
    let fixed_groups = ctx.fixed_groups;
    let budget_ms = ctx.budget_ms;
    let checkpoints_ms = ctx.checkpoints_ms;
    let mut cfg = CooperativeConfig {
        engine_mode: mode,
        total_threads: Some(4),
        exact_warm_start_wait_ms: 1_500,
        exact_live_injection: true,
        exact_disable_logging: true,
        ..Default::default()
    };
    cfg.heuristic.stop_on_first_solution = false;
    cfg.heuristic.time_limit_ms = Some(budget_ms);

    let mut time_to_first_ms: Option<u64> = None;
    let mut obj_first: Option<f64> = None;
    let mut checkpoint_objs: Vec<Option<f64>> = vec![None; checkpoints_ms.len()];
    let mut prev_obj: Option<f64> = None;

    let started = Instant::now();
    let outcome = solve_configured_ir_cooperative_with_events(
        params,
        ir,
        &EngineExe::Current,
        &cfg,
        &CancelToken::new(),
        |ev| {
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
        },
    )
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
        status: outcome.status,
        time_to_first_ms,
        obj_first,
        checkpoint_objs,
        final_obj,
        best_bound: outcome.stats.best_bound,
        ir_nodes: outcome.stats.nodes,
        cbc_nodes: outcome.stats.exact_nodes,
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

    println!("\n================================================================================");
    println!(
        "BENCHMARK: {name}  (budget={}s, total_threads=4)",
        budget_ms / 1_000
    );
    println!(
        "  IR build: {} ms | base={} extras={} constraints={} objectives={} epochs={}",
        dt_ir.as_millis(),
        ir_stats.num_base_vars,
        ir_stats.num_extras,
        ir_stats.num_constraints,
        ir_stats.num_objectives,
        plan.epochs.len(),
    );
    println!("================================================================================");

    let modes = [
        (EngineMode::HeuristicOnly, "HeuristicOnly"),
        (EngineMode::ExactOnly, "CbcOnly"),
        (EngineMode::HybridCooperative, "HybridCoop"),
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
        .map(|&(mode, label)| run_bench_mode(&ctx, mode, label))
        .collect();

    // Header
    print!(
        "{:<14} {:<10} {:>8} {:>9}",
        "Mode", "Status", "t_1st", "1st_obj"
    );
    for &cp_ms in checkpoints_ms {
        print!(" {:>9}", format!("@{}s", cp_ms / 1_000));
    }
    println!(
        " {:>9} {:>11} {:>10} {:>9} {:>7}",
        "Bound", "Gap", "IR_nodes", "CBC_nodes", "Wall"
    );
    println!("{}", "-".repeat(92 + checkpoints_ms.len() * 10));

    for row in &rows {
        print!(
            "{:<14} {:<10} {:>8} {:>9}",
            row.mode_label,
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
            row.cbc_nodes,
            row.elapsed.as_secs_f64(),
        );
    }
}

fn run_comparative_benchmarks(opts: &CliOptions) {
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

    let scenarios: [(&str, &InnerData, SolveConfig, u64, &[u64]); 4] = [
        (
            "hogwarts_fixed",
            &hogwarts,
            fixed_cfg,
            30_000,
            &[2_000, 10_000, 30_000],
        ),
        (
            "hogwarts_free",
            &hogwarts,
            free_anchored_cfg,
            30_000,
            &[2_000, 10_000, 30_000],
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
            10_000,
            &[2_000, 10_000],
        ),
    ];

    for (name, inner, cfg, budget_ms, checkpoints) in scenarios {
        if !matches_filters(name, opts) {
            continue;
        }
        bench_scenario(name, inner, cfg, budget_ms, checkpoints);
    }
}
