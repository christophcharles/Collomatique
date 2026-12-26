//! Section 4 benchmark milestone for `docs/plans/solver_revamp.md`.
//!
//! Run with:
//! ```bash
//! cargo test --release -p collomatique-constraints-colloscopes --test ir_benchmark -- --ignored --nocapture
//! ```
//!
//! Measures the 3 §4 metrics on:
//! 1. `examples/hogwarts.collomatique`
//! 2. Synthetic large class: 48 students, 5 subjects, 16 groups, 30 weeks, hard
//!    all-windows `teacher_rotation` (`ExactlyPeriodic` $O(W^2)$ windows).

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use collomatique_constraints_colloscopes::{
    BuildMode, ColloscopeEvaluator, ConfiguredColloscopeEvaluator, SolveConfig, build_ir,
    fixed_all_group_lists, lower_to_ilp_problem, lower_to_modeler_model,
    specialize_for_fixed_group_lists,
};
use collomatique_state::{AppState, traits::Manager};
use collomatique_state_colloscopes::balancing::BalancingOptions;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
use collomatique_state_colloscopes::slots::Slot;
use collomatique_state_colloscopes::soft_param::SoftParam;
use collomatique_state_colloscopes::students::Student;
use collomatique_state_colloscopes::teachers::Teacher;
use collomatique_state_colloscopes::weeks::WeekDesc;
use collomatique_state_colloscopes::{
    AssignmentOp, BalancingOp, Data, GroupListOp, InnerData, NewId, NonEmptyRangeInclusive, Op,
    PeriodOp, SlotOp, StudentOp, Subject, SubjectInterrogationParameters, SubjectOp,
    SubjectParameters, SubjectPeriodicity, TeacherOp, WeekOp,
};
use collomatique_storage::deserialize_data;
use collomatique_time::{NonZeroMinutes, SlotStart, Weekday, WholeMinuteTime};

fn nz(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).unwrap()
}

fn ner(range: RangeInclusive<NonZeroU32>) -> NonEmptyRangeInclusive<NonZeroU32> {
    NonEmptyRangeInclusive::try_from(range).unwrap()
}

fn hard<T>(value: T) -> SoftParam<T> {
    SoftParam { soft: false, value }
}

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

fn build_large_synthetic_class() -> (Parameters, Colloscope) {
    let mut app: AppState<Data, String> = AppState::new(Data::new());

    // 3 periods × 10 weeks = 30 active weeks.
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

    // 48 students.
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

    // 16 groups of 3 students in one shared group list.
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

    // 5 subjects, 4 teachers per subject (8 slots per subject -> 16 groups / 2 weeks = 8 slots/week).
    let weekdays = [
        chrono::Weekday::Mon,
        chrono::Weekday::Tue,
        chrono::Weekday::Wed,
        chrono::Weekday::Thu,
        chrono::Weekday::Fri,
    ];

    let mut subjects = Vec::with_capacity(5);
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
        subjects.push(subj);
        prev_subj = Some(subj);

        // Hard AllWindows teacher rotation + hard avoid_twice_in_a_row.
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

    // Populate a realistic colloscope: 16 groups of 3, each group scheduled every 2 weeks per subject.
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

    (params, colloscope)
}

fn fmt_ms(d: Duration) -> String {
    format!("{:.3} ms", d.as_secs_f64() * 1000.0)
}

fn run_scenario(name: &str, params: &Parameters, colloscope: &Colloscope) {
    println!("\n================================================================");
    println!("BENCHMARK SCENARIO: {name}");
    println!("================================================================");

    // Metric 1: ColloscopeEvaluator::new(params) (build_ir(CheckerOnly) + compile)
    let t0 = Instant::now();
    let ir_checker = build_ir(params, BuildMode::CheckerOnly);
    let dt_build_checker = t0.elapsed();
    let checker_stats = ir_checker.stats();

    let t0 = Instant::now();
    let evaluator = ColloscopeEvaluator::new(params);
    let dt_eval_new = t0.elapsed();

    println!(
        "[Metric 1] build_ir(CheckerOnly):       {} (base={}, extras={}, constraints={})",
        fmt_ms(dt_build_checker),
        checker_stats.num_base_vars,
        checker_stats.num_extras,
        checker_stats.num_constraints,
    );
    println!(
        "[Metric 1] ColloscopeEvaluator::new():  {} (includes group_lists_eval)",
        fmt_ms(dt_eval_new),
    );

    // Metric 2: evaluator.check(&colloscope) & check_with_scratch (0 ms IR rebuild)
    let mut scratch = evaluator.new_scratch();
    let warmup_blame = evaluator.check_with_scratch(colloscope, &mut scratch);
    let n_iters = 20;
    let t0 = Instant::now();
    let mut blame_len = 0usize;
    for _ in 0..n_iters {
        blame_len = evaluator.check_with_scratch(colloscope, &mut scratch).len();
    }
    let dt_check_scratch = t0.elapsed() / n_iters;

    let t0 = Instant::now();
    let _ = evaluator.check(colloscope);
    let dt_check_fresh = t0.elapsed();

    println!(
        "[Metric 2] evaluator.check_with_scratch(): {} (avg over {n_iters} runs, {} violations)",
        fmt_ms(dt_check_scratch),
        blame_len,
    );
    println!(
        "[Metric 2] evaluator.check() (fresh):      {} (warmup violations={})",
        fmt_ms(dt_check_fresh),
        warmup_blame.len(),
    );

    // Metric 3: build_ir(Full) + specialize + lower_to_modeler_model / lower_to_ilp_problem / build_model
    let fixed = fixed_all_group_lists(params, colloscope);

    let t0 = Instant::now();
    let ir_full = build_ir(params, BuildMode::Full);
    let dt_ir_full = t0.elapsed();
    let full_stats = ir_full.stats();

    let t0 = Instant::now();
    let ir_spec = specialize_for_fixed_group_lists(&ir_full, params, &fixed);
    let dt_spec = t0.elapsed();
    let spec_stats = ir_spec.stats();

    let t0 = Instant::now();
    let modeler_model = lower_to_modeler_model(&ir_spec).expect("lower_to_modeler_model succeeds");
    let dt_lower_modeler = t0.elapsed();

    let t0 = Instant::now();
    let ilp_problem = lower_to_ilp_problem(&ir_spec).expect("lower_to_ilp_problem succeeds");
    let dt_lower_ilp = t0.elapsed();

    let t0 = Instant::now();
    let built_model = common::build_legacy_model(params, &fixed);
    let dt_build_model = t0.elapsed();

    let modeler_mstats = modeler_model.stats();
    let built_mstats = built_model.stats();

    println!(
        "[Metric 3] build_ir(Full):              {} (base={}, extras={}, constraints={}, objectives={})",
        fmt_ms(dt_ir_full),
        full_stats.num_base_vars,
        full_stats.num_extras,
        full_stats.num_constraints,
        full_stats.num_objectives,
    );
    println!(
        "[Metric 3] specialize(fixed):           {} (base={}, extras={}, constraints={}, objectives={})",
        fmt_ms(dt_spec),
        spec_stats.num_base_vars,
        spec_stats.num_extras,
        spec_stats.num_constraints,
        spec_stats.num_objectives,
    );
    println!(
        "[Metric 3] lower_to_modeler_model():    {} (problem vars={}, rows={}, base={}, user_rows={}, c_extras={}, o_extras={})",
        fmt_ms(dt_lower_modeler),
        modeler_model.problem().get_variables().len(),
        modeler_model.problem().get_constraints().len(),
        modeler_mstats.base_variable_count,
        modeler_mstats.user_constraint_count,
        modeler_mstats.constraint_extra_count,
        modeler_mstats.objective_extra_count,
    );
    println!(
        "[Metric 3] lower_to_ilp_problem():      {} (problem vars={}, rows={})",
        fmt_ms(dt_lower_ilp),
        ilp_problem.get_variables().len(),
        ilp_problem.get_constraints().len(),
    );
    println!(
        "[Metric 3] build_legacy_model() (e2e):  {} (problem vars={}, rows={}, base={}, user_rows={}, c_extras={}, o_extras={})",
        fmt_ms(dt_build_model),
        built_model.problem().get_variables().len(),
        built_model.problem().get_constraints().len(),
        built_mstats.base_variable_count,
        built_mstats.user_constraint_count,
        built_mstats.constraint_extra_count,
        built_mstats.objective_extra_count,
    );

    // Metric 4: SolveConfig::default().sanitize(params).build_ir + full & checker
    // lower_to_ilp_problem + ConfiguredColloscopeEvaluator::new + check
    let inner = InnerData {
        params: params.clone(),
        colloscope: colloscope.clone(),
        ..Default::default()
    };
    let config = SolveConfig::default().sanitize(params);
    let cfg_fixed = config.fixed_group_lists(params, colloscope);

    let t0 = Instant::now();
    let cfg_ir = config
        .build_ir(&inner, &mut |_| {})
        .expect("SolveConfig::build_ir succeeds");
    let dt_cfg_build_ir = t0.elapsed();
    let cfg_stats = cfg_ir.stats();

    let t0 = Instant::now();
    let cfg_full_pb =
        lower_to_ilp_problem(&cfg_ir).expect("configured full lower_to_ilp_problem succeeds");
    let dt_cfg_full_ilp = t0.elapsed();

    let t0 = Instant::now();
    let cfg_checker_ir = cfg_ir.without_objectives();
    let cfg_checker_pb = lower_to_ilp_problem(&cfg_checker_ir)
        .expect("configured checker lower_to_ilp_problem succeeds");
    let dt_cfg_checker_ilp = t0.elapsed();

    let t0 = Instant::now();
    let cfg_eval = ConfiguredColloscopeEvaluator::new(params, &cfg_ir, &cfg_fixed);
    let dt_cfg_eval_new = t0.elapsed();

    let t0 = Instant::now();
    let cfg_blame = cfg_eval.check(colloscope);
    let dt_cfg_eval_check = t0.elapsed();

    println!(
        "[Metric 4] SolveConfig::build_ir():     {} (base={}, extras={}, constraints={}, objectives={})",
        fmt_ms(dt_cfg_build_ir),
        cfg_stats.num_base_vars,
        cfg_stats.num_extras,
        cfg_stats.num_constraints,
        cfg_stats.num_objectives,
    );
    println!(
        "[Metric 4] cfg lower_to_ilp (full):     {} (problem vars={}, rows={})",
        fmt_ms(dt_cfg_full_ilp),
        cfg_full_pb.get_variables().len(),
        cfg_full_pb.get_constraints().len(),
    );
    println!(
        "[Metric 4] cfg lower_to_ilp (checker):  {} (problem vars={}, rows={})",
        fmt_ms(dt_cfg_checker_ilp),
        cfg_checker_pb.get_variables().len(),
        cfg_checker_pb.get_constraints().len(),
    );
    println!(
        "[Metric 4] ConfiguredEvaluator::new():  {}",
        fmt_ms(dt_cfg_eval_new),
    );
    println!(
        "[Metric 4] ConfiguredEvaluator::check():{} ({} violations)",
        fmt_ms(dt_cfg_eval_check),
        cfg_blame.len(),
    );
}

#[test]
#[ignore]
fn benchmark_section_4_metrics() {
    let hogwarts_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/hogwarts.collomatique");
    let content = std::fs::read_to_string(&hogwarts_path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", hogwarts_path.display()));
    let (hogwarts, _caveats) = deserialize_data(&content).expect("deserialize hogwarts");
    run_scenario(
        "examples/hogwarts.collomatique",
        &hogwarts.params,
        &hogwarts.colloscope,
    );

    let (large_params, large_collo) = build_large_synthetic_class();
    run_scenario(
        "synthetic_48s_5subj_16g_30w_hard_all_windows",
        &large_params,
        &large_collo,
    );
}
