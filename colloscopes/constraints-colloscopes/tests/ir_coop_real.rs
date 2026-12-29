//! Real-subprocess (CoinCBC) and in-process (HiGHS) domain integration tests and
//! comparative benchmarks for `collomatique_constraints_colloscopes::solve_configured_ir_cooperative*`
//! (`harness = false`, using `&EngineExe::Current` for CoinCBC and a bogus nonexistent
//! `EngineExe` for HiGHS).
//!
//! When invoked with `--rpc-engine`, this binary acts as the CoinCBC RPC engine child
//! process via `collomatique_rpc_engine::run_engine`.
//!
//! Run default functional tests:
//! ```bash
//! cargo test -p collomatique-constraints-colloscopes --test ir_coop_real -- --nocapture
//! ```
//!
//! Run reproducible A/B benchmarks (CoinCBC vs HiGHS):
//! ```bash
//! cargo test --release -p collomatique-constraints-colloscopes --test ir_coop_real bench_highs_vs_cbc -- --ignored --nocapture
//! ```
//!
//! Run side-by-side comparative benchmarks (`HeuristicOnly` vs `ExactOnly` vs `HybridCooperative`):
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
    ConfiguredIrModel, CooperativeConfig, CooperativeEvent, DEFAULT_HEURISTIC_AFFINITY,
    DEFAULT_HIGHS_AFFINITY, EngineExe, EngineMode, EngineSlotPlan, ExactBackend, ExactPhase,
    ExactTelemetry, GroupListRecompute, SolveConfig, allocate_threads_by_affinity, available_cpus,
    build_ir_epoch_plan, decode_ir_solution, resolve_auto_total_slots,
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
    ignored: bool,
    run: TestFn,
}

const TESTS: &[TestCase] = &[
    TestCase {
        name: "hogwarts_fixed_hybrid_and_cbc_only",
        ignored: false,
        run: hogwarts_fixed_hybrid_and_cbc_only,
    },
    TestCase {
        name: "fixtures_optimal_and_infeasible_proofs",
        ignored: false,
        run: fixtures_optimal_and_infeasible_proofs,
    },
    TestCase {
        name: "synthetics_48s_and_tight_33s_hybrid_cooperation",
        ignored: false,
        run: synthetics_48s_and_tight_33s_hybrid_cooperation,
    },
    TestCase {
        name: "telemetry_and_cbc_logs_on_hogwarts_and_optimal_fixture",
        ignored: false,
        run: telemetry_and_cbc_logs_on_hogwarts_and_optimal_fixture,
    },
    TestCase {
        name: "highs_fixtures_optimal_and_infeasible_proofs",
        ignored: false,
        run: highs_fixtures_optimal_and_infeasible_proofs,
    },
    TestCase {
        name: "highs_hogwarts_fixed_hybrid_telemetry_and_logs",
        ignored: false,
        run: highs_hogwarts_fixed_hybrid_telemetry_and_logs,
    },
    TestCase {
        name: "highs_tight_coupled_33s_hybrid_proves_optimal",
        ignored: false,
        run: highs_tight_coupled_33s_hybrid_proves_optimal,
    },
    TestCase {
        name: "highs_default_auto_multicore_preset",
        ignored: false,
        run: highs_default_auto_multicore_preset,
    },
    TestCase {
        name: "bench_highs_vs_cbc",
        ignored: true,
        run: bench_highs_vs_cbc,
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

fn matches_name_filters(name: &str, opts: &CliOptions) -> bool {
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
        .filter(|tc| {
            if !matches_name_filters(tc.name, &opts) {
                return false;
            }
            if opts.ignored_only && !opts.include_ignored {
                tc.ignored
            } else {
                true
            }
        })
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
    let mut ignored_count = 0usize;
    let mut failed = Vec::new();
    for tc in &selected {
        if tc.ignored && !opts.ignored_only && !opts.include_ignored {
            ignored_count += 1;
            if !opts.quiet {
                println!("test {} ... ignored", tc.name);
            }
            continue;
        }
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
            "\ntest result: {status_word}. {passed} passed; {} failed; {ignored_count} ignored; 0 measured; {} filtered out",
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

fn bogus_highs_engine_exe() -> EngineExe {
    EngineExe::Explicit(PathBuf::from(
        "/nonexistent/collomatique-engine-must-never-be-spawned-for-highs",
    ))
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
            exact_backend: ExactBackend::CoinCbc,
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
            exact_backend: ExactBackend::CoinCbc,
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
            exact_backend: ExactBackend::CoinCbc,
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
            exact_backend: ExactBackend::CoinCbc,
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
            exact_backend: ExactBackend::CoinCbc,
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
        let inner = build_infeasible_single_slot_fixture();

        let solve_cfg = SolveConfig::default().sanitize(&inner.params);
        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .expect("infeasible build_ir succeeds");

        for mode in [EngineMode::ExactOnly, EngineMode::HybridCooperative] {
            let mut cfg = CooperativeConfig {
                engine_mode: mode,
                exact_backend: ExactBackend::CoinCbc,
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
            exact_backend: ExactBackend::CoinCbc,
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
            exact_backend: ExactBackend::CoinCbc,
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
            exact_backend: ExactBackend::CoinCbc,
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
            .expect("CbcOnly must emit terminal ExactStatus");
        assert_eq!(final_tel.backend, ExactBackend::CoinCbc);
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

        let num_logs = assert_normalized_non_empty_exact_logs(fixture_name, &events);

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
            exact_backend: ExactBackend::CoinCbc,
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
            .expect("Hogwarts hybrid must emit terminal ExactStatus");
        assert_eq!(final_tel.backend, ExactBackend::CoinCbc);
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

        let num_logs = assert_normalized_non_empty_exact_logs("hogwarts hybrid 5s", &events);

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

fn highs_fixtures_optimal_and_infeasible_proofs() {
    let bogus_exe = bogus_highs_engine_exe();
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

        // 1. ExactOnly + HiGHS (in-process, bogus EngineExe never touched).
        let mut exact_cfg = CooperativeConfig {
            engine_mode: EngineMode::ExactOnly,
            exact_backend: ExactBackend::Highs,
            exact_disable_logging: false,
            ..Default::default()
        };
        exact_cfg.heuristic.time_limit_ms = Some(15_000);

        let mut exact_events = Vec::new();
        let exact_out = solve_configured_ir_cooperative_with_telemetry(
            params,
            &ir,
            &bogus_exe,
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
        assert!(
            exact_statuses
                .iter()
                .all(|st| st.backend == ExactBackend::Highs),
            "{fixture_name}: all ExactOnly ExactStatus must report ExactBackend::Highs"
        );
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
        assert_eq!(exact_final_tel.backend, ExactBackend::Highs);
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
            exact_backend: ExactBackend::Highs,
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
            &bogus_exe,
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
        assert!(
            hybrid_statuses
                .iter()
                .all(|st| st.backend == ExactBackend::Highs),
            "{fixture_name}: all Hybrid ExactStatus must report ExactBackend::Highs"
        );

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
                exact_backend: ExactBackend::Highs,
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
                &bogus_exe,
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
            assert!(
                statuses.iter().all(|st| st.backend == ExactBackend::Highs),
                "infeasible fixture HiGHS {mode:?}: every ExactStatus must carry ExactBackend::Highs"
            );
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

fn highs_hogwarts_fixed_hybrid_telemetry_and_logs() {
    let bogus_exe = bogus_highs_engine_exe();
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
            exact_backend: ExactBackend::Highs,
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
            &bogus_exe,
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
        assert!(
            statuses.iter().all(|st| st.backend == ExactBackend::Highs),
            "Hogwarts HiGHS hybrid: every ExactStatus must carry ExactBackend::Highs"
        );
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
        assert_eq!(final_tel.backend, ExactBackend::Highs);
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
            exact_backend: ExactBackend::Highs,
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
            &bogus_exe,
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
        for ev in &events {
            if let CooperativeEvent::ExactStatus(st) = ev {
                assert_eq!(st.backend, ExactBackend::Highs);
            }
        }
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

fn highs_tight_coupled_33s_hybrid_proves_optimal() {
    let bogus_exe = bogus_highs_engine_exe();
    let inner = build_tight_coupled_synthetic_class();
    let params = &inner.params;
    let solve_cfg = SolveConfig::default().sanitize(params);
    let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
    let ir = solve_cfg
        .build_ir(&inner, &mut |_| {})
        .expect("tight_coupled_33s build_ir succeeds");

    let mut cfg = CooperativeConfig {
        engine_mode: EngineMode::HybridCooperative,
        exact_backend: ExactBackend::Highs,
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
        &bogus_exe,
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
    assert!(
        statuses.iter().all(|st| st.backend == ExactBackend::Highs),
        "tight_coupled_33s: every ExactStatus must carry ExactBackend::Highs"
    );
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

fn highs_default_auto_multicore_preset() {
    let bogus_exe = bogus_highs_engine_exe();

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
        assert_eq!(cfg.exact_backend, ExactBackend::Highs);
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
            &bogus_exe,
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
        assert!(
            statuses.iter().all(|st| st.backend == ExactBackend::Highs),
            "default auto HiGHS preset: every ExactStatus must carry ExactBackend::Highs"
        );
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
        assert_eq!(final_tel.backend, ExactBackend::Highs);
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
            &bogus_exe,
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
        assert!(
            statuses.iter().all(|st| st.backend == ExactBackend::Highs),
            "2h+4e HiGHS soft_4w_2s: every ExactStatus must carry ExactBackend::Highs"
        );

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

// ---------------------------------------------------------------------------
// Reproducible A/B benchmark (`bench_highs_vs_cbc`, ignored by default)
// ---------------------------------------------------------------------------

const AB_BENCH_SEED: u64 = 0xC011_07A7_1C0E_0001;

struct AbBenchConfigSpec {
    label: &'static str,
    mode: EngineMode,
    backend: ExactBackend,
    total_threads: Option<usize>,
    heuristic_workers_override: Option<usize>,
    exact_threads_override: Option<usize>,
    disable_heuristics: bool,
}

struct AbBenchRow {
    label: &'static str,
    slots: EngineSlotPlan,
    t_dual_ms: Option<u64>,
    dual_bound: Option<f64>,
    primal_obj: Option<f64>,
    nodes: u64,
    live_injections_sent: u64,
    exact_incumbents_accepted: u64,
    status: SolveStatus,
    elapsed: Duration,
    ilp_cols: Option<usize>,
    ilp_rows: Option<usize>,
}

fn fmt_slots(slots: EngineSlotPlan) -> String {
    format!("{}h+{}e", slots.heuristic_workers, slots.exact_threads)
}

fn fmt_ab_status(status: SolveStatus) -> &'static str {
    match status {
        SolveStatus::Optimal => "Optimal",
        SolveStatus::Stopped => "Stopped",
        SolveStatus::Infeasible => "Infeasible",
        SolveStatus::FirstSolutionFound => "FirstSol",
        SolveStatus::Exhausted => "Exhausted",
    }
}

fn run_ab_bench_config(
    fixture_name: &str,
    params: &Parameters,
    ir: &ConfiguredIrModel,
    fixed_groups: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    budget_ms: u64,
    spec: &AbBenchConfigSpec,
) -> AbBenchRow {
    let mut cfg = CooperativeConfig {
        engine_mode: spec.mode,
        exact_backend: spec.backend,
        total_threads: spec.total_threads,
        heuristic_workers_override: spec.heuristic_workers_override,
        exact_threads_override: spec.exact_threads_override,
        exact_warm_start_wait_ms: 1_500,
        exact_live_injection: true,
        exact_disable_logging: true,
        exact_disable_heuristics: Some(spec.disable_heuristics),
        ..Default::default()
    };
    cfg.heuristic.seed = AB_BENCH_SEED;
    cfg.heuristic.stop_on_first_solution = false;
    cfg.heuristic.time_limit_ms = Some(budget_ms);
    cfg.validate().unwrap();
    let slots = cfg.resolve_slots();

    let engine = match spec.backend {
        ExactBackend::CoinCbc => EngineExe::Current,
        ExactBackend::Highs => bogus_highs_engine_exe(),
    };

    let mut t_dual_ms: Option<u64> = None;
    let mut last_tel: Option<ExactTelemetry> = None;

    let started = Instant::now();
    let outcome = solve_configured_ir_cooperative_with_telemetry(
        params,
        ir,
        &engine,
        &cfg,
        &CancelToken::new(),
        |ev| {
            if let CooperativeEvent::ExactStatus(tel) = ev {
                assert_eq!(
                    tel.backend, spec.backend,
                    "{fixture_name} [{}]: telemetry backend mismatch",
                    spec.label
                );
                if t_dual_ms.is_none()
                    && let Some(b) = tel.dual_bound
                    && b.is_finite()
                    && b.abs() < 1e30
                {
                    t_dual_ms = Some(started.elapsed().as_millis() as u64);
                }
                last_tel = Some(tel);
            }
        },
    )
    .unwrap_or_else(|e| panic!("{fixture_name} [{}] A/B bench failed: {e}", spec.label));
    let elapsed = started.elapsed();

    if let Some(sol) = outcome.best_solution.as_ref() {
        verify_colloscope_solution(
            &format!("{fixture_name} [{}]", spec.label),
            params,
            ir,
            fixed_groups,
            &sol.base_values,
            sol.objective,
            outcome.stats.best_bound,
        );
    }

    let dual_bound = outcome
        .stats
        .best_bound
        .or_else(|| last_tel.as_ref().and_then(|t| t.dual_bound));
    if t_dual_ms.is_none()
        && let Some(b) = dual_bound
        && b.is_finite()
        && b.abs() < 1e30
    {
        t_dual_ms = Some(elapsed.as_millis() as u64);
    }

    let nodes = outcome
        .stats
        .exact_nodes
        .max(last_tel.as_ref().map_or(0, |t| t.nodes));

    AbBenchRow {
        label: spec.label,
        slots,
        t_dual_ms,
        dual_bound,
        primal_obj: outcome.best_solution.as_ref().map(|s| s.objective),
        nodes,
        live_injections_sent: last_tel.as_ref().map_or(0, |t| t.live_injections_sent),
        exact_incumbents_accepted: last_tel.as_ref().map_or(0, |t| t.exact_incumbents_accepted),
        status: outcome.status,
        elapsed,
        ilp_cols: last_tel.as_ref().and_then(|t| t.ilp_cols),
        ilp_rows: last_tel.as_ref().and_then(|t| t.ilp_rows),
    }
}

fn bench_highs_vs_cbc() {
    let configs: [AbBenchConfigSpec; 8] = [
        AbBenchConfigSpec {
            label: "Hybrid+CBC(clean)",
            mode: EngineMode::HybridCooperative,
            backend: ExactBackend::CoinCbc,
            total_threads: Some(4),
            heuristic_workers_override: Some(2),
            exact_threads_override: None,
            disable_heuristics: true,
        },
        AbBenchConfigSpec {
            label: "Hybrid+HiGHS(1e)",
            mode: EngineMode::HybridCooperative,
            backend: ExactBackend::Highs,
            total_threads: Some(3),
            heuristic_workers_override: Some(2),
            exact_threads_override: Some(1),
            disable_heuristics: true,
        },
        AbBenchConfigSpec {
            label: "Hybrid+HiGHS(2h+4e)",
            mode: EngineMode::HybridCooperative,
            backend: ExactBackend::Highs,
            total_threads: Some(6),
            heuristic_workers_override: Some(2),
            exact_threads_override: Some(4),
            disable_heuristics: true,
        },
        AbBenchConfigSpec {
            label: "Hybrid+HiGHS(auto)",
            mode: EngineMode::HybridCooperative,
            backend: ExactBackend::Highs,
            total_threads: None,
            heuristic_workers_override: None,
            exact_threads_override: None,
            disable_heuristics: true,
        },
        AbBenchConfigSpec {
            label: "Hybrid+HiGHS(def)",
            mode: EngineMode::HybridCooperative,
            backend: ExactBackend::Highs,
            total_threads: Some(3),
            heuristic_workers_override: Some(2),
            exact_threads_override: Some(1),
            disable_heuristics: false,
        },
        AbBenchConfigSpec {
            label: "ExactOnly+CBC(1t)",
            mode: EngineMode::ExactOnly,
            backend: ExactBackend::CoinCbc,
            total_threads: Some(1),
            heuristic_workers_override: None,
            exact_threads_override: None,
            disable_heuristics: false,
        },
        AbBenchConfigSpec {
            label: "ExactOnly+HiGHS(1t)",
            mode: EngineMode::ExactOnly,
            backend: ExactBackend::Highs,
            total_threads: Some(1),
            heuristic_workers_override: None,
            exact_threads_override: Some(1),
            disable_heuristics: false,
        },
        AbBenchConfigSpec {
            label: "ExactOnly+HiGHS(4t)",
            mode: EngineMode::ExactOnly,
            backend: ExactBackend::Highs,
            total_threads: Some(4),
            heuristic_workers_override: None,
            exact_threads_override: Some(4),
            disable_heuristics: false,
        },
    ];

    let fixtures: [(&str, InnerData, u64, bool); 4] = [
        (
            "soft_4w_2s",
            build_soft_synthetic_class(4, 2, 6, 4),
            5_000,
            true,
        ),
        (
            "soft_8w_3s",
            build_soft_synthetic_class(8, 3, 8, 5),
            10_000,
            true,
        ),
        (
            "tight_coupled_33s",
            build_tight_coupled_synthetic_class(),
            8_000,
            false,
        ),
        ("hogwarts_fixed", load_hogwarts(), 10_000, false),
    ];

    let host_cpus = available_cpus();
    let auto_budget = resolve_auto_total_slots(host_cpus);
    let auto_slots = CooperativeConfig::default().resolve_slots();

    println!(
        "\n################################################################################################################"
    );
    println!("A/B BENCHMARK: CoinCBC vs HiGHS (seed=0x{AB_BENCH_SEED:016X})");
    println!(
        "  Host: {} logical CPUs | auto budget={} -> default Hybrid+HiGHS slots={}",
        host_cpus,
        auto_budget,
        fmt_slots(auto_slots),
    );
    println!(
        "################################################################################################################"
    );

    for (name, inner, budget_ms, require_positive_soft) in fixtures {
        let params = &inner.params;
        let solve_cfg = SolveConfig::default().sanitize(params);
        let fixed_groups = solve_cfg.fixed_group_lists(params, &inner.colloscope);
        let t_ir = Instant::now();
        let ir = solve_cfg
            .build_ir(&inner, &mut |_| {})
            .unwrap_or_else(|e| panic!("{name}: build_ir failed: {e}"));
        let dt_ir = t_ir.elapsed();
        let ir_stats = ir.stats();
        let plan = build_ir_epoch_plan(params, &ir);

        if require_positive_soft {
            assert!(
                ir_stats.num_objectives > 0,
                "{name}: soft synthetic fixture must have num_objectives > 0"
            );
        }

        let rows: Vec<AbBenchRow> = configs
            .iter()
            .map(|spec| run_ab_bench_config(name, params, &ir, &fixed_groups, budget_ms, spec))
            .collect();

        if require_positive_soft {
            let best_primal = rows
                .iter()
                .filter_map(|r| r.primal_obj)
                .fold(f64::INFINITY, f64::min);
            assert!(
                best_primal.is_finite() && best_primal > 0.0,
                "{name}: soft synthetic fixture must have positive optimal/best objective, got {best_primal}"
            );
        }

        let ilp_dims = rows
            .iter()
            .find_map(|r| Some((r.ilp_cols?, r.ilp_rows?)))
            .map(|(c, r)| format!("{c} cols x {r} rows"))
            .unwrap_or_else(|| "n/a".to_string());

        println!(
            "\n================================================================================================================"
        );
        println!("FIXTURE: {name}  (budget={}s)", budget_ms / 1_000);
        println!(
            "  IR ({} ms): base={} extras={} constraints={} objectives={} epochs={} | ILP: {ilp_dims}",
            dt_ir.as_millis(),
            ir_stats.num_base_vars,
            ir_stats.num_extras,
            ir_stats.num_constraints,
            ir_stats.num_objectives,
            plan.epochs.len(),
        );
        println!(
            "================================================================================================================"
        );
        println!(
            "{:<21} | {:>6} | {:>7} | {:>9} | {:>9} | {:>10} | {:>8} | {:>4} | {:>9} | {:<10} | {:>7}",
            "Config",
            "Slots",
            "t_dual",
            "dual",
            "primal",
            "gap%",
            "nodes",
            "inj",
            "exact_acc",
            "status",
            "t_tot"
        );
        println!(
            "----------------------+--------+---------+-----------+-----------+------------+----------+------+-----------+------------+--------"
        );
        for row in &rows {
            println!(
                "{:<21} | {:>6} | {:>7} | {:>9} | {:>9} | {:>10} | {:>8} | {:>4} | {:>9} | {:<10} | {:>6.2}s",
                row.label,
                fmt_slots(row.slots),
                fmt_opt_ms(row.t_dual_ms),
                fmt_opt_f64(row.dual_bound),
                fmt_opt_f64(row.primal_obj),
                fmt_gap(row.primal_obj, row.dual_bound, row.status),
                row.nodes,
                row.live_injections_sent,
                row.exact_incumbents_accepted,
                fmt_ab_status(row.status),
                row.elapsed.as_secs_f64(),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Comparative `--bench` mode (HeuristicOnly vs ExactOnly vs HybridCooperative)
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
    exact_nodes: u64,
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

struct BenchModeSpec {
    label: &'static str,
    mode: EngineMode,
    backend: ExactBackend,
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
        exact_backend: spec.backend,
        total_threads: spec.total_threads,
        heuristic_workers_override: spec.heuristic_workers_override,
        exact_threads_override: spec.exact_threads_override,
        exact_warm_start_wait_ms: 1_500,
        exact_live_injection: true,
        exact_disable_logging: true,
        ..Default::default()
    };
    cfg.heuristic.stop_on_first_solution = false;
    cfg.heuristic.time_limit_ms = Some(budget_ms);
    cfg.validate().unwrap();

    let engine = match spec.backend {
        ExactBackend::CoinCbc => EngineExe::Current,
        ExactBackend::Highs => bogus_highs_engine_exe(),
    };

    let mut time_to_first_ms: Option<u64> = None;
    let mut obj_first: Option<f64> = None;
    let mut checkpoint_objs: Vec<Option<f64>> = vec![None; checkpoints_ms.len()];
    let mut prev_obj: Option<f64> = None;

    let started = Instant::now();
    let outcome = solve_configured_ir_cooperative_with_events(
        params,
        ir,
        &engine,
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

    println!("\n================================================================================");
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
    println!("================================================================================");

    let modes: [BenchModeSpec; 4] = [
        BenchModeSpec {
            label: "HeuristicOnly",
            mode: EngineMode::HeuristicOnly,
            backend: ExactBackend::Highs,
            total_threads: Some(4),
            heuristic_workers_override: None,
            exact_threads_override: None,
        },
        BenchModeSpec {
            label: "CbcOnly",
            mode: EngineMode::ExactOnly,
            backend: ExactBackend::CoinCbc,
            total_threads: Some(4),
            heuristic_workers_override: None,
            exact_threads_override: None,
        },
        BenchModeSpec {
            label: "HybridCoop",
            mode: EngineMode::HybridCooperative,
            backend: ExactBackend::CoinCbc,
            total_threads: Some(4),
            heuristic_workers_override: None,
            exact_threads_override: None,
        },
        BenchModeSpec {
            label: "HybridHiGHS",
            mode: EngineMode::HybridCooperative,
            backend: ExactBackend::Highs,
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
        "Bound", "Gap", "IR_nodes", "Exact_nds", "Wall"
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
            row.exact_nodes,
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
        if !matches_name_filters(name, opts) {
            continue;
        }
        bench_scenario(name, inner, cfg, budget_ms, checkpoints);
    }
}
