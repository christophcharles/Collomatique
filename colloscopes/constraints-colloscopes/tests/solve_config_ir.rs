//! Differential oracles for [`SolveConfig::build_ir`] and [`ConfiguredIrModel`].
//!
//! Verifies strict mathematical and structural equivalence across:
//! - direct ILP lowering (`lower_to_ilp_problem(&ir)` with full polarity analysis),
//! - the transitional legacy bridge (`SolveConfig::build_model`), and
//! - programmatic evaluation (`CompiledEvaluator::from_model(&ir)` and
//!   `ConfiguredColloscopeEvaluator::new`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::num::NonZeroU32;
use std::ops::RangeInclusive;
use std::path::PathBuf;

use collomatique_constraints_colloscopes::convert::build_complete_config;
use collomatique_constraints_colloscopes::ids::GlobalWeek;
use collomatique_constraints_colloscopes::{
    CompiledEvaluator, ConfiguredColloscopeEvaluator, ConfiguredConstraintDesc, ConfiguredExtra,
    ConfiguredIrModel, ConfiguredObjectiveTag, ConstraintDesc, GroupListRecompute,
    GroupListSolveData, InternalVar, MinimalBlame, ObjectiveTag, PeriodSolveData, SolveConfig, Var,
    check_group_lists, lower_to_ilp_problem,
};
use collomatique_ilp::solvers::collo_cbc::ColloCbcSolver;
use collomatique_ilp::solvers::{CallbackSolverModel, ProgressIncumbentInfo, Solver, SolverModel};
use collomatique_model_ir::IlpVar;
use collomatique_state::{AppState, traits::Manager};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
use collomatique_state_colloscopes::ids::{
    GroupListId, PeriodId, SlotId, StudentId, SubjectId, TeacherId, WeekId,
};
use collomatique_state_colloscopes::slots::Slot;
use collomatique_state_colloscopes::students::Student;
use collomatique_state_colloscopes::teachers::Teacher;
use collomatique_state_colloscopes::weeks::WeekDesc;
use collomatique_state_colloscopes::{
    AssignmentOp, Data, GroupListOp, InnerData, NewId, NonEmptyRangeInclusive, Op, PeriodOp,
    SlotOp, StudentOp, Subject, SubjectInterrogationParameters, SubjectOp, SubjectParameters,
    SubjectPeriodicity, TeacherOp, WeekOp,
};
use collomatique_storage::deserialize_data;
use collomatique_time::{NonZeroMinutes, SlotStart, Weekday, WholeMinuteTime};

fn nz(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).unwrap()
}

fn ner_nz(range: RangeInclusive<NonZeroU32>) -> NonEmptyRangeInclusive<NonZeroU32> {
    NonEmptyRangeInclusive::try_from(range).unwrap()
}

fn slot_start(weekday: chrono::Weekday, hour: u32, minute: u32) -> SlotStart {
    SlotStart {
        weekday: Weekday(weekday),
        start_time: WholeMinuteTime::new(chrono::NaiveTime::from_hms_opt(hour, minute, 0).unwrap())
            .unwrap(),
    }
}

fn make_slot(
    subject_id: SubjectId,
    teacher_id: TeacherId,
    weekday: chrono::Weekday,
    hour: u32,
    cost: i32,
) -> Slot {
    Slot {
        subject_id,
        teacher_id,
        start_time: slot_start(weekday, hour, 0),
        extra_info: String::new(),
        week_pattern: None,
        cost,
    }
}

fn make_subject(
    name: &str,
    students_per_group: RangeInclusive<u32>,
    groups_per_interrogation: RangeInclusive<u32>,
    periodicity: SubjectPeriodicity,
) -> Subject {
    Subject {
        parameters: SubjectParameters {
            name: name.into(),
            interrogation_parameters: Some(SubjectInterrogationParameters {
                students_per_group: ner_nz(
                    nz(*students_per_group.start())..=nz(*students_per_group.end()),
                ),
                groups_per_interrogation: ner_nz(
                    nz(*groups_per_interrogation.start())..=nz(*groups_per_interrogation.end()),
                ),
                duration: NonZeroMinutes::new(60).unwrap(),
                take_duration_into_account: true,
                periodicity,
            }),
        },
        excluded_periods: BTreeSet::new(),
        week_pattern: None,
    }
}

fn make_group_list(
    name: &str,
    min_students: u32,
    max_students: u32,
    group_count: usize,
) -> GroupList {
    GroupList::from_params(GroupListParameters {
        name: name.into(),
        students_per_group: ner_nz(nz(min_students)..=nz(max_students)),
        group_names: vec![None; group_count],
    })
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

fn add_period(app: &mut AppState<Data, String>, prev: Option<PeriodId>) -> PeriodId {
    match prev {
        None => apply_new!(
            app,
            Op::Period(PeriodOp::AddFront),
            NewId::PeriodId,
            "period"
        ),
        Some(p) => apply_new!(
            app,
            Op::Period(PeriodOp::AddAfter(p)),
            NewId::PeriodId,
            "period"
        ),
    }
}

fn add_week(
    app: &mut AppState<Data, String>,
    period: PeriodId,
    prev: Option<WeekId>,
    interrogations: bool,
) -> WeekId {
    match prev {
        None => apply_new!(
            app,
            Op::Week(WeekOp::AddFront(period, WeekDesc::new(interrogations))),
            NewId::WeekId,
            "week"
        ),
        Some(w) => apply_new!(
            app,
            Op::Week(WeekOp::AddAfter(w, WeekDesc::new(interrogations))),
            NewId::WeekId,
            "week"
        ),
    }
}

/// Result of running the CoinCBC + `CompiledEvaluator` optimization oracle on a [`SolveConfig`].
struct OracleSolveResult {
    ir: ConfiguredIrModel,
    opt_value: f64,
    base_vals: Vec<i64>,
    by_tag: HashMap<ConfiguredObjectiveTag, f64>,
}

/// Assert strict equivalence between:
/// 1. `lower_to_ilp_problem(&config.build_ir(&data))` solved by CoinCBC,
/// 2. `config.build_model(&data).problem()` solved by CoinCBC, and
/// 3. `CompiledEvaluator::from_model(&ir)` (`is_feasible`, `eval_objective`,
///    `eval_objective_by_tag`).
///
/// Returns `None` if both ILP formulations are infeasible, or `Some(OracleSolveResult)`
/// when both are feasible with matching optimal objective values.
fn run_optimization_oracle(
    label: &str,
    config: &SolveConfig,
    data: &InnerData,
) -> Option<OracleSolveResult> {
    let mut ir_logs = Vec::new();
    let ir = config
        .build_ir(data, &mut |line| ir_logs.push(line.to_owned()))
        .unwrap_or_else(|e| panic!("[{label}] build_ir failed: {e}"));

    let ir_markers: Vec<&String> = ir_logs.iter().filter(|l| l.starts_with("---")).collect();
    assert_eq!(
        ir_markers.len(),
        3,
        "[{label}] build_ir must emit exactly 3 '---' phase markers, got {ir_markers:?}"
    );
    assert!(ir_markers[0].contains("(1/3)"));
    assert!(ir_markers[1].contains("(2/3)"));
    assert!(ir_markers[2].contains("(3/3)"));

    let mut model_logs = Vec::new();
    let model = config
        .build_model(data, &mut |line| model_logs.push(line.to_owned()))
        .unwrap_or_else(|e| panic!("[{label}] build_model failed: {e}"));

    let model_markers: Vec<&String> = model_logs.iter().filter(|l| l.starts_with("---")).collect();
    assert_eq!(
        model_markers.len(),
        3,
        "[{label}] build_model must emit exactly 3 '---' phase markers, got {model_markers:?}"
    );
    assert!(model_markers[0].contains("(1/3)"));
    assert!(model_markers[1].contains("(2/3)"));
    assert!(model_markers[2].contains("(3/3)"));

    let direct_pb = lower_to_ilp_problem(&ir)
        .unwrap_or_else(|e| panic!("[{label}] lower_to_ilp_problem failed: {e}"));
    let legacy_pb = model.problem();

    let solver = ColloCbcSolver::new();
    let direct_sol = solver.build_model(&direct_pb).solve();
    let legacy_sol = solver.build_model(legacy_pb).solve();

    match (direct_sol, legacy_sol) {
        (None, None) => None,
        (Some(_), None) => {
            panic!("[{label}] direct ILP feasible but legacy build_model infeasible")
        }
        (None, Some(_)) => {
            panic!("[{label}] direct ILP infeasible but legacy build_model feasible")
        }
        (Some(d_sol), Some(l_sol)) => {
            let d_obj = d_sol.eval();
            let l_obj = l_sol.eval();

            assert!(
                (d_obj - l_obj).abs() < 1e-6,
                "[{label}] optimal objective mismatch: direct={d_obj} vs legacy={l_obj}"
            );

            let eval = CompiledEvaluator::from_model(&ir);
            let mut scratch = eval.new_scratch();

            // Check direct ILP solution against CompiledEvaluator.
            let direct_base_vals: Vec<i64> = ir
                .base_vars()
                .iter()
                .map(|(var, _)| {
                    let v = d_sol.get(IlpVar::Base(var.clone())).unwrap_or_else(|| {
                        panic!("[{label}] missing base var {var:?} in direct ILP solution")
                    });
                    v.round() as i64
                })
                .collect();
            assert!(
                eval.is_feasible(&direct_base_vals, &mut scratch)
                    .expect("direct base vals valid"),
                "[{label}] direct ILP optimal solution must be feasible in CompiledEvaluator"
            );
            let direct_eval_obj = eval
                .eval_objective(&direct_base_vals, &mut scratch)
                .expect("direct eval_objective valid");
            assert!(
                (direct_eval_obj - d_obj).abs() < 1e-6,
                "[{label}] CompiledEvaluator::eval_objective ({direct_eval_obj}) != direct CBC optimal ({d_obj})"
            );

            let by_tag = eval
                .eval_objective_by_tag(&direct_base_vals, &mut scratch)
                .expect("eval_objective_by_tag valid");
            let tag_sum: f64 = by_tag.values().sum();
            assert!(
                (tag_sum - direct_eval_obj).abs() < 1e-6,
                "[{label}] sum of eval_objective_by_tag ({tag_sum}) != eval_objective ({direct_eval_obj})"
            );

            // Also check legacy ILP solution against CompiledEvaluator.
            let legacy_base_vals: Vec<i64> = ir
                .base_vars()
                .iter()
                .map(|(var, _)| {
                    let v = l_sol
                        .get(InternalVar::Base(var.clone()))
                        .unwrap_or_else(|| {
                            panic!("[{label}] missing base var {var:?} in legacy ILP solution")
                        });
                    v.round() as i64
                })
                .collect();
            assert!(
                eval.is_feasible(&legacy_base_vals, &mut scratch)
                    .expect("legacy base vals valid"),
                "[{label}] legacy ILP optimal solution must be feasible in CompiledEvaluator"
            );
            let legacy_eval_obj = eval
                .eval_objective(&legacy_base_vals, &mut scratch)
                .expect("legacy eval_objective valid");
            assert!(
                (legacy_eval_obj - l_obj).abs() < 1e-6,
                "[{label}] CompiledEvaluator::eval_objective ({legacy_eval_obj}) != legacy CBC optimal ({l_obj})"
            );

            Some(OracleSolveResult {
                ir,
                opt_value: d_obj,
                base_vals: direct_base_vals,
                by_tag,
            })
        }
    }
}

/// Compact 2-period fixture:
/// - `p0`: weeks `w0` (GlobalWeek 0), `w1` (GlobalWeek 1)
/// - `p1`: weeks `w2` (GlobalWeek 2), `w3` (GlobalWeek 3)
/// - `ExactlyPeriodic(2)` -> sliding windows `[0,1]` (pure p0), `[1,2]` (cross), `[2,3]` (pure p1).
/// - 2 concerned students (`s0`, `s1`), 1 group list `gl` with 2 groups (`students_per_group: 1..=1`).
/// - 1 slot `slot0` (`groups_per_interrogation: 1..=1`, configurable `cost`).
struct TwoPeriodFixture {
    params: Parameters,
    p0: PeriodId,
    p1: PeriodId,
    w0: WeekId,
    w1: WeekId,
    w2: WeekId,
    w3: WeekId,
    gl: GroupListId,
    s0: StudentId,
    s1: StudentId,
    slot0: SlotId,
    solved: Colloscope,
}

fn make_two_period_fixture(slot_cost: i32) -> TwoPeriodFixture {
    let mut app = AppState::new(Data::new());

    let p0 = add_period(&mut app, None);
    let p1 = add_period(&mut app, Some(p0));

    let w0 = add_week(&mut app, p0, None, true);
    let w1 = add_week(&mut app, p0, Some(w0), true);
    let w2 = add_week(&mut app, p1, None, true);
    let w3 = add_week(&mut app, p1, Some(w2), true);

    let s0 = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s0"
    );
    let s1 = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s1"
    );

    let subj = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            None,
            make_subject(
                "Maths",
                1..=1,
                1..=1,
                SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(2),
                },
            ),
        )),
        NewId::SubjectId,
        "subj"
    );

    let t0 = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: BTreeSet::from([subj]),
        })),
        NewId::TeacherId,
        "t0"
    );

    let slot0 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj, t0, chrono::Weekday::Mon, 10, slot_cost),
        )),
        NewId::SlotId,
        "slot0"
    );

    let gl = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("GL", 1, 1, 2))),
        NewId::GroupListId,
        "gl"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(p0, subj, Some(gl))),
        "assign gl p0"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(p1, subj, Some(gl))),
        "assign gl p1"
    );

    let enrolled = BTreeSet::from([s0, s1]);
    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(p0, subj, enrolled.clone())),
        "enroll p0"
    );
    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(p1, subj, enrolled)),
        "enroll p1"
    );

    let params = app.get_data().get_inner_data().params.clone();

    let mut solved = Colloscope::default();
    solved.set_group_list(gl, BTreeMap::from([(s0, 0), (s1, 1)]));
    solved.set_interrogation(slot0, w0, BTreeSet::from([0]));
    solved.set_interrogation(slot0, w1, BTreeSet::from([1]));
    solved.set_interrogation(slot0, w2, BTreeSet::from([0]));
    solved.set_interrogation(slot0, w3, BTreeSet::from([1]));

    TwoPeriodFixture {
        params,
        p0,
        p1,
        w0,
        w1,
        w2,
        w3,
        gl,
        s0,
        s1,
        slot0,
        solved,
    }
}

/// Fixture where `groups_per_interrogation = 2..=2` so `GroupCountPerInterrogationMin`
/// (`ConstraintExpr::Implies`) is active on every `(slot, week)` cell, and `ExactlyPeriodic(2)`
/// creates cross-period `[1, 2]` constraints between `p0` and `p1`.
struct ImpliesFixture {
    params: Parameters,
    p0: PeriodId,
    p1: PeriodId,
    w2: WeekId,
    w3: WeekId,
    gl: GroupListId,
    slot0: SlotId,
    valid_colloscope: Colloscope,
    broken_p0_colloscope: Colloscope,
}

fn make_implies_fixture() -> ImpliesFixture {
    let mut app = AppState::new(Data::new());

    let p0 = add_period(&mut app, None);
    let p1 = add_period(&mut app, Some(p0));

    let w0 = add_week(&mut app, p0, None, true);
    let w1 = add_week(&mut app, p0, Some(w0), true);
    let w2 = add_week(&mut app, p1, None, true);
    let w3 = add_week(&mut app, p1, Some(w2), true);

    let s0 = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s0"
    );
    let s1 = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s1"
    );
    let s2 = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s2"
    );
    let s3 = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s3"
    );

    // 4 students, 4 groups of 1 student, 2 groups per interrogation, periodicity 2 weeks.
    let subj = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            None,
            make_subject(
                "Phys",
                1..=1,
                2..=2,
                SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(2),
                },
            ),
        )),
        NewId::SubjectId,
        "subj"
    );

    let t0 = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: BTreeSet::from([subj]),
        })),
        NewId::TeacherId,
        "t0"
    );

    let slot0 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj, t0, chrono::Weekday::Tue, 14, 0),
        )),
        NewId::SlotId,
        "slot0"
    );

    let gl = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("GL4", 1, 1, 4))),
        NewId::GroupListId,
        "gl"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(p0, subj, Some(gl))),
        "assign gl p0"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(p1, subj, Some(gl))),
        "assign gl p1"
    );

    let enrolled = BTreeSet::from([s0, s1, s2, s3]);
    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(p0, subj, enrolled.clone())),
        "enroll p0"
    );
    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(p1, subj, enrolled)),
        "enroll p1"
    );

    let params = app.get_data().get_inner_data().params.clone();

    let mut valid_colloscope = Colloscope::default();
    valid_colloscope.set_group_list(gl, BTreeMap::from([(s0, 0), (s1, 1), (s2, 2), (s3, 3)]));
    valid_colloscope.set_interrogation(slot0, w0, BTreeSet::from([0, 1]));
    valid_colloscope.set_interrogation(slot0, w1, BTreeSet::from([2, 3]));
    valid_colloscope.set_interrogation(slot0, w2, BTreeSet::from([0, 1]));
    valid_colloscope.set_interrogation(slot0, w3, BTreeSet::from([2, 3]));

    // Broken p0:
    // - w0 has only group 0 (violates GroupCountPerInterrogationMin >= 2, an Implies constraint!)
    // - w1 has groups {0, 1, 2} (violates GroupCountPerInterrogationMax <= 2 AND forces a
    //   cross-period [1,2] conflict because w2 can only host 2 groups, leaving at least one of
    //   {0,1,2} or {3} unable to satisfy periodicity over [1,2] and [2,3] simultaneously!).
    let mut broken_p0_colloscope = valid_colloscope.clone();
    broken_p0_colloscope.set_interrogation(slot0, w0, BTreeSet::from([0]));
    broken_p0_colloscope.set_interrogation(slot0, w1, BTreeSet::from([0, 1, 2]));
    broken_p0_colloscope.set_interrogation(slot0, w2, BTreeSet::new());
    broken_p0_colloscope.set_interrogation(slot0, w3, BTreeSet::new());

    ImpliesFixture {
        params,
        p0,
        p1,
        w2,
        w3,
        gl,
        slot0,
        valid_colloscope,
        broken_p0_colloscope,
    }
}

fn inner_data(params: &Parameters, colloscope: &Colloscope) -> InnerData {
    InnerData {
        params: params.clone(),
        colloscope: colloscope.clone(),
        ..Default::default()
    }
}

// ===========================================================================
// 1. Default config
// ===========================================================================

#[test]
fn oracle_default_config() {
    let fx = make_two_period_fixture(0);
    let config = SolveConfig::default().sanitize(&fx.params);

    let data = inner_data(&fx.params, &fx.solved);
    let res = run_optimization_oracle("default_config", &config, &data)
        .expect("default config on 2-period fixture must be feasible");
    assert!(
        res.opt_value.abs() < 1e-6,
        "zero-cost default config should have optimal objective 0, got {}",
        res.opt_value
    );
    assert!(
        !res.ir
            .constraints()
            .iter()
            .any(|(_, desc)| matches!(desc, ConfiguredConstraintDesc::Fixed { .. })),
        "default config recomputes all periods (and specializes fixed group lists), so no Fixed pins"
    );
}

// ===========================================================================
// 2. Fixed period 0 with use_current_values = false (ignore current)
// ===========================================================================

#[test]
fn oracle_fixed_period_0_ignore_current() {
    let fx = make_two_period_fixture(0);

    // Put an intentionally broken schedule in p0 (both weeks have group 0 -> violates p0
    // periodicity!) and clear p1. Because p0 has recompute=false, use_current_values=false,
    // all p0 and cross-period constraints are dropped while p0 variables are pinned via Fixed.
    let mut base = fx.solved.clone();
    base.set_interrogation(fx.slot0, fx.w0, BTreeSet::from([0]));
    base.set_interrogation(fx.slot0, fx.w1, BTreeSet::from([0]));
    base.set_interrogation(fx.slot0, fx.w2, BTreeSet::new());
    base.set_interrogation(fx.slot0, fx.w3, BTreeSet::new());

    let mut config = SolveConfig::default().sanitize(&fx.params);
    config.periods.insert(
        fx.p0,
        PeriodSolveData {
            recompute: false,
            use_current_values: false,
        },
    );
    config.periods.insert(
        fx.p1,
        PeriodSolveData {
            recompute: true,
            use_current_values: false,
        },
    );

    let data = inner_data(&fx.params, &base);
    let res = run_optimization_oracle("fixed_p0_ignore_current", &config, &data)
        .expect("broken p0 with use_current_values=false must remain feasible");
    assert!(res.opt_value.abs() < 1e-6);

    // Verify p0 variables are pinned to their base values in the optimal solution.
    let mut p0_pin_count = 0usize;
    for (idx, (var, _)) in res.ir.base_vars().iter().enumerate() {
        if let Var::GroupInInterrogation { week, group, .. } = var
            && week.0 <= 1
        {
            p0_pin_count += 1;
            let expected = i64::from(group.index() == 0);
            assert_eq!(
                res.base_vals[idx], expected,
                "pinned p0 var {var:?} must keep its current value"
            );
        }
    }
    assert!(
        p0_pin_count > 0,
        "expected p0 GroupInInterrogation variables"
    );
}

// ===========================================================================
// 3. Fixed period 0 with use_current_values = true & objectify cross-period
//    (including Implies constraint GroupCountPerInterrogationMin!)
// ===========================================================================

#[test]
fn oracle_fixed_period_0_use_current_objectify_cross_period_with_implies() {
    let fx = make_implies_fixture();

    let mut config = SolveConfig::default().sanitize(&fx.params);
    config.periods.insert(
        fx.p0,
        PeriodSolveData {
            recompute: false,
            use_current_values: true,
        },
    );
    config.periods.insert(
        fx.p1,
        PeriodSolveData {
            recompute: true,
            use_current_values: false,
        },
    );
    config.objectify_cross_fixed_period = Some(1000.0);

    let data = inner_data(&fx.params, &fx.broken_p0_colloscope);
    let res = run_optimization_oracle("fixed_p0_objectify_with_implies", &config, &data)
        .expect("objectified cross/fixed-period constraints must make broken p0 feasible");

    // Must have CrossPeriod extras and positive CrossPeriod objective penalty (since w0 violates
    // Implies GroupCountPerInterrogationMin and w1 violates GroupCountPerInterrogationMax +
    // cross-period periodicity!).
    assert!(
        res.ir
            .extra_names()
            .iter()
            .any(|e| matches!(e, ConfiguredExtra::CrossPeriod(_))),
        "expected CrossPeriod penalty extras in configured IR"
    );
    let cross_obj = res
        .by_tag
        .get(&ConfiguredObjectiveTag::CrossPeriod)
        .copied()
        .unwrap_or(0.0);
    assert!(
        cross_obj > 0.0,
        "expected strictly positive CrossPeriod penalty on broken p0, got {cross_obj}"
    );
    assert!((res.opt_value - cross_obj).abs() < 1e-6);

    // Also verify on a clean p0: objectified constraints incur 0 penalty.
    let clean_data = inner_data(&fx.params, &fx.valid_colloscope);
    let clean_res = run_optimization_oracle("fixed_p0_objectify_clean", &config, &clean_data)
        .expect("clean p0 must be feasible");
    assert!(
        clean_res.opt_value.abs() < 1e-6,
        "clean p0 should have 0 penalty, got {}",
        clean_res.opt_value
    );
}

// ===========================================================================
// 4. Fixed period 0 with use_current_values = true & hard cross-period (None)
// ===========================================================================

#[test]
fn oracle_fixed_period_0_use_current_hard_cross_period() {
    let fx = make_implies_fixture();

    let mut config = SolveConfig::default().sanitize(&fx.params);
    config.periods.insert(
        fx.p0,
        PeriodSolveData {
            recompute: false,
            use_current_values: true,
        },
    );
    config.periods.insert(
        fx.p1,
        PeriodSolveData {
            recompute: true,
            use_current_values: false,
        },
    );
    config.objectify_cross_fixed_period = None;

    // With broken p0 and hard cross/fixed constraints, BOTH direct ILP and legacy build_model
    // must prove infeasibility.
    let broken_data = inner_data(&fx.params, &fx.broken_p0_colloscope);
    let broken_res = run_optimization_oracle("fixed_p0_hard_infeasible", &config, &broken_data);
    assert!(
        broken_res.is_none(),
        "broken p0 with hard constraints must be infeasible"
    );

    // With clean p0 (w0={0,1}, w1={2,3}) and empty p1, hard cross-period [1,2] constraints force
    // w2={0,1} and w3={2,3} uniquely.
    let mut clean_p0_empty_p1 = fx.valid_colloscope.clone();
    clean_p0_empty_p1.set_interrogation(fx.slot0, fx.w2, BTreeSet::new());
    clean_p0_empty_p1.set_interrogation(fx.slot0, fx.w3, BTreeSet::new());
    let clean_data = inner_data(&fx.params, &clean_p0_empty_p1);
    let clean_res = run_optimization_oracle("fixed_p0_hard_feasible", &config, &clean_data)
        .expect("clean p0 with hard cross-period constraints must be feasible");
    assert!(clean_res.opt_value.abs() < 1e-6);
    assert!(
        !clean_res
            .ir
            .extra_names()
            .iter()
            .any(|e| matches!(e, ConfiguredExtra::CrossPeriod(_))),
        "hard mode must not emit CrossPeriod extras"
    );
    for (idx, (var, _)) in clean_res.ir.base_vars().iter().enumerate() {
        if let Var::GroupInInterrogation { week, group, .. } = var {
            if *week == GlobalWeek(2) {
                let expected = i64::from(group.index() <= 1);
                assert_eq!(clean_res.base_vals[idx], expected);
            } else if *week == GlobalWeek(3) {
                let expected = i64::from(group.index() >= 2);
                assert_eq!(clean_res.base_vals[idx], expected);
            }
        }
    }
}

// ===========================================================================
// 5. Recomputed period with L1 anchors (integer & fractional weights)
// ===========================================================================

#[test]
fn oracle_recomputed_period_l1_anchors_integer_and_fractional() {
    let fx = make_two_period_fixture(0);

    // Base colloscope: p0 solved, p1 has w2={0} and w3={0} (violates periodicity in p1;
    // changing w3 from {0} to {1} flips 2 binary vars: g0: 1->0 and g1: 0->1 -> L1 distance = 2).
    // Alternatively changing w2 from {0} to {1} breaks cross-period [1,2], so unique minimum L1
    // repair is flipping w3 (L1 distance = 2).
    let mut base = fx.solved.clone();
    base.set_interrogation(fx.slot0, fx.w3, BTreeSet::from([0]));

    for weight in [1000.0_f64, 12.5_f64] {
        let mut config = SolveConfig::default().sanitize(&fx.params);
        config.periods.insert(
            fx.p0,
            PeriodSolveData {
                recompute: false,
                use_current_values: true,
            },
        );
        config.periods.insert(
            fx.p1,
            PeriodSolveData {
                recompute: true,
                use_current_values: true,
            },
        );
        config.objectify_cross_fixed_period = None;
        config.l1_anchor_weight = weight;

        let data = inner_data(&fx.params, &base);
        let label = format!("recomputed_p1_l1_anchor_w_{weight}");
        let res = run_optimization_oracle(&label, &config, &data)
            .expect("anchored recomputed p1 must be feasible");

        // Must have AnchorWeek extras for p1 weeks (2 and 3) and NOT for fixed p0 weeks (0 and 1).
        let anchor_weeks: BTreeSet<GlobalWeek> = res
            .ir
            .extra_names()
            .iter()
            .filter_map(|e| match e {
                ConfiguredExtra::AnchorWeek(w) => Some(*w),
                _ => None,
            })
            .collect();
        assert_eq!(
            anchor_weeks,
            BTreeSet::from([GlobalWeek(2), GlobalWeek(3)]),
            "[{label}] unexpected AnchorWeek extras"
        );

        let expected_opt = weight * 2.0;
        assert!(
            (res.opt_value - expected_opt).abs() < 1e-6,
            "[{label}] expected optimal L1 anchor penalty {expected_opt}, got {}",
            res.opt_value
        );
        let anchor_obj = res
            .by_tag
            .get(&ConfiguredObjectiveTag::L1Anchor)
            .copied()
            .unwrap_or(0.0);
        assert!((anchor_obj - expected_opt).abs() < 1e-6);
    }
}

// ===========================================================================
// 6. Recomputed group list: free vs anchored
// ===========================================================================

#[test]
fn oracle_recomputed_group_list_free_and_anchored() {
    let fx = make_two_period_fixture(0);

    // Base colloscope puts both s0 and s1 in group 0 (violates students_per_group: 1..=1).
    // Minimum repair moves one student from group 0 to group 1 -> 2 binary flips (L1 = 2).
    let mut base = fx.solved.clone();
    base.set_group_list(fx.gl, BTreeMap::from([(fx.s0, 0), (fx.s1, 0)]));
    let data = inner_data(&fx.params, &base);

    // 6a. Free recomputation: no AnchorGroupList extra, objective = 0.
    let mut free_cfg = SolveConfig::default().sanitize(&fx.params);
    free_cfg.group_lists.insert(
        fx.gl,
        GroupListSolveData {
            recompute: Some(GroupListRecompute {
                previous_values_as_objective: false,
            }),
        },
    );
    let free_res = run_optimization_oracle("recomputed_gl_free", &free_cfg, &data)
        .expect("free recomputed group list must be feasible");
    assert!(
        !free_res
            .ir
            .extra_names()
            .iter()
            .any(|e| matches!(e, ConfiguredExtra::AnchorGroupList(_))),
        "free recomputed group list must not emit AnchorGroupList extra"
    );
    assert!(free_res.opt_value.abs() < 1e-6);

    // 6b. Anchored recomputation: AnchorGroupList(gl) present, exact L1 penalty = weight * 2.
    let mut anchored_cfg = SolveConfig::default().sanitize(&fx.params);
    anchored_cfg.l1_anchor_weight = 37.5;
    anchored_cfg.group_lists.insert(
        fx.gl,
        GroupListSolveData {
            recompute: Some(GroupListRecompute {
                previous_values_as_objective: true,
            }),
        },
    );
    let anchored_res = run_optimization_oracle("recomputed_gl_anchored", &anchored_cfg, &data)
        .expect("anchored recomputed group list must be feasible");
    assert!(
        anchored_res
            .ir
            .extra_names()
            .iter()
            .any(|e| matches!(e, ConfiguredExtra::AnchorGroupList(g) if *g == fx.gl)),
        "anchored recomputed group list must emit AnchorGroupList(gl)"
    );
    let expected_opt = 37.5 * 2.0;
    assert!(
        (anchored_res.opt_value - expected_opt).abs() < 1e-6,
        "expected anchored group-list optimal {expected_opt}, got {}",
        anchored_res.opt_value
    );
    assert!(
        (anchored_res
            .by_tag
            .get(&ConfiguredObjectiveTag::L1Anchor)
            .copied()
            .unwrap_or(0.0)
            - expected_opt)
            .abs()
            < 1e-6
    );
}

// ===========================================================================
// 7. Zero weights (l1_anchor_weight = 0.0, objectify_cross_fixed_period = Some(0.0))
// ===========================================================================

#[test]
fn oracle_zero_weights() {
    let fx = make_implies_fixture();

    let mut config = SolveConfig::default().sanitize(&fx.params);
    config.periods.insert(
        fx.p0,
        PeriodSolveData {
            recompute: false,
            use_current_values: true,
        },
    );
    config.periods.insert(
        fx.p1,
        PeriodSolveData {
            recompute: true,
            use_current_values: true,
        },
    );
    config.group_lists.insert(
        fx.gl,
        GroupListSolveData {
            recompute: Some(GroupListRecompute {
                previous_values_as_objective: true,
            }),
        },
    );
    config.objectify_cross_fixed_period = Some(0.0);
    config.l1_anchor_weight = 0.0;

    let data = inner_data(&fx.params, &fx.broken_p0_colloscope);
    let res = run_optimization_oracle("zero_weights", &config, &data)
        .expect("zero weights on broken p0 must be feasible");

    assert!(res.opt_value.abs() < 1e-6);
    assert!(
        !res.ir.extra_names().iter().any(|e| matches!(
            e,
            ConfiguredExtra::CrossPeriod(_)
                | ConfiguredExtra::AnchorWeek(_)
                | ConfiguredExtra::AnchorGroupList(_)
        )),
        "zero weights must not emit any CrossPeriod, AnchorWeek, or AnchorGroupList extras"
    );
    assert!(
        !res.ir.objectives().iter().any(|o| matches!(
            o.tag,
            ConfiguredObjectiveTag::L1Anchor | ConfiguredObjectiveTag::CrossPeriod
        )),
        "zero weights must not emit L1Anchor or CrossPeriod objective terms"
    );
}

// ===========================================================================
// 8. Invalid weights rejected
// ===========================================================================

#[test]
fn oracle_invalid_weights_rejected() {
    let fx = make_two_period_fixture(0);
    let data = inner_data(&fx.params, &fx.solved);

    for bad in [
        -1.0,
        -0.0001,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        1e20,
    ] {
        let mut cfg = SolveConfig::default().sanitize(&fx.params);
        cfg.l1_anchor_weight = bad;
        assert!(
            cfg.build_ir(&data, &mut |_| {}).is_err(),
            "l1_anchor_weight={bad} must be rejected by build_ir"
        );

        let mut cfg2 = SolveConfig::default().sanitize(&fx.params);
        cfg2.objectify_cross_fixed_period = Some(bad);
        assert!(
            cfg2.build_ir(&data, &mut |_| {}).is_err(),
            "objectify_cross_fixed_period=Some({bad}) must be rejected by build_ir"
        );
    }
}

// ===========================================================================
// 9. InterrogationCost filters out fixed-period terms
// ===========================================================================

#[test]
fn oracle_interrogation_cost_filters_fixed_period_terms() {
    let slot_cost = 7;
    let fx = make_two_period_fixture(slot_cost);

    // Fix p0 (2 interrogations of cost 7 each -> 14), recompute p1 (2 interrogations -> 14).
    let mut config = SolveConfig::default().sanitize(&fx.params);
    config.periods.insert(
        fx.p0,
        PeriodSolveData {
            recompute: false,
            use_current_values: false,
        },
    );
    config.periods.insert(
        fx.p1,
        PeriodSolveData {
            recompute: true,
            use_current_values: false,
        },
    );

    let data = inner_data(&fx.params, &fx.solved);
    let res = run_optimization_oracle("interrogation_cost_filtered", &config, &data)
        .expect("interrogation cost fixture must be feasible");

    // Verify that InterrogationCost objective only depends on p1 base variables (weeks >= 2).
    let graph = res.ir.dependency_graph();
    let mut found_cost_obj = false;
    for obj in res.ir.objectives() {
        if obj.tag == ConfiguredObjectiveTag::Inner(ObjectiveTag::InterrogationCost) {
            found_cost_obj = true;
            for b in graph.lin_expr_footprint(&res.ir, obj.expr) {
                match res.ir.base_var_name(b) {
                    Var::GroupInInterrogation { week, .. } => {
                        assert!(
                            week.0 >= 2,
                            "InterrogationCost must not keep fixed p0 week {week:?}"
                        );
                    }
                    other => panic!("unexpected base var in InterrogationCost: {other:?}"),
                }
            }
        }
    }
    assert!(
        found_cost_obj,
        "expected InterrogationCost objective term for recomputed p1"
    );

    // Optimal cost = 2 active weeks in p1 * slot_cost (p0's 2 weeks are excluded!).
    let expected_cost = (2 * slot_cost) as f64;
    assert!(
        (res.opt_value - expected_cost).abs() < 1e-6,
        "expected filtered InterrogationCost {expected_cost} (p1 only), got {}",
        res.opt_value
    );
}

// ===========================================================================
// 10. without_objectives() checker mode
// ===========================================================================

#[test]
fn oracle_without_objectives_checker_mode() {
    let fx = make_two_period_fixture(5);

    let mut config = SolveConfig::default().sanitize(&fx.params);
    config.periods.insert(
        fx.p0,
        PeriodSolveData {
            recompute: false,
            use_current_values: true,
        },
    );
    config.periods.insert(
        fx.p1,
        PeriodSolveData {
            recompute: true,
            use_current_values: true,
        },
    );
    config.group_lists.insert(
        fx.gl,
        GroupListSolveData {
            recompute: Some(GroupListRecompute {
                previous_values_as_objective: true,
            }),
        },
    );
    config.objectify_cross_fixed_period = Some(1000.0);
    config.l1_anchor_weight = 500.0;

    let data = inner_data(&fx.params, &fx.solved);
    let ir = config
        .build_ir(&data, &mut |_| {})
        .expect("build_ir should succeed");
    assert!(ir.num_objectives() > 0);

    let checker_ir = ir.without_objectives();
    assert_eq!(checker_ir.num_objectives(), 0);
    assert_eq!(checker_ir.num_constraints(), ir.num_constraints());
    assert!(
        checker_ir.num_extras() < ir.num_extras(),
        "without_objectives should prune objective-only extras ({} vs {})",
        checker_ir.num_extras(),
        ir.num_extras()
    );

    let full_pb = lower_to_ilp_problem(&ir).expect("full lowering should succeed");
    let checker_pb = lower_to_ilp_problem(&checker_ir).expect("checker lowering should succeed");

    assert_eq!(
        checker_pb
            .get_objective()
            .get_function()
            .coefficients()
            .len(),
        0,
        "checker ILP problem must have zero objective"
    );
    assert_eq!(
        checker_pb.get_objective().get_function().get_constant(),
        0.0,
        "checker ILP problem must have zero objective constant"
    );
    assert!(
        checker_pb.get_variables().len() < full_pb.get_variables().len(),
        "checker ILP must have fewer variables than full ILP"
    );
    assert!(
        checker_pb.get_constraints().len() < full_pb.get_constraints().len(),
        "checker ILP must have fewer constraints than full ILP"
    );

    // Solve checker problem and verify the solution is feasible on the full IR evaluator.
    let solver = ColloCbcSolver::new();
    let sol = solver
        .build_model(&checker_pb)
        .solve()
        .expect("checker ILP must be feasible");
    let eval = CompiledEvaluator::from_model(&ir);
    let mut scratch = eval.new_scratch();
    let base_vals: Vec<i64> = ir
        .base_vars()
        .iter()
        .map(|(var, _)| {
            sol.get(IlpVar::Base(var.clone()))
                .expect("base var present")
                .round() as i64
        })
        .collect();
    assert!(
        eval.is_feasible(&base_vals, &mut scratch)
            .expect("base vals valid"),
        "solution of checker ILP must satisfy all hard constraints of full IR"
    );
}

// ===========================================================================
// 11. Determinism
// ===========================================================================

#[test]
fn oracle_determinism() {
    let fx = make_two_period_fixture(5);

    let mut config = SolveConfig::default().sanitize(&fx.params);
    config.periods.insert(
        fx.p0,
        PeriodSolveData {
            recompute: false,
            use_current_values: true,
        },
    );
    config.periods.insert(
        fx.p1,
        PeriodSolveData {
            recompute: true,
            use_current_values: true,
        },
    );
    config.group_lists.insert(
        fx.gl,
        GroupListSolveData {
            recompute: Some(GroupListRecompute {
                previous_values_as_objective: true,
            }),
        },
    );
    config.objectify_cross_fixed_period = Some(1000.0);
    config.l1_anchor_weight = 123.5;

    let data = inner_data(&fx.params, &fx.solved);
    let ir1 = config.build_ir(&data, &mut |_| {}).unwrap();
    let ir2 = config.build_ir(&data, &mut |_| {}).unwrap();
    let ir3 = config.build_ir(&data, &mut |_| {}).unwrap();

    assert_eq!(ir1, ir2, "build_ir must be strictly deterministic");
    assert_eq!(ir1, ir3, "build_ir must be strictly deterministic");
}

// ===========================================================================
// 12. Hogwarts build_ir, direct lowering, checker mode & evaluator parity
// ===========================================================================

#[test]
fn oracle_hogwarts_build_ir_and_consistency() {
    let hogwarts_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/hogwarts.collomatique");
    let content = std::fs::read_to_string(&hogwarts_path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", hogwarts_path.display()));
    let (inner, _caveats) =
        deserialize_data(&content).expect("failed to deserialize hogwarts.collomatique");
    let params = &inner.params;

    // 12a. Default config.
    let default_cfg = SolveConfig::default().sanitize(params);
    let mut logs = Vec::new();
    let ir_default = default_cfg
        .build_ir(&inner, &mut |line| logs.push(line.to_owned()))
        .expect("hogwarts default build_ir should succeed");
    let markers: Vec<&String> = logs.iter().filter(|l| l.starts_with("---")).collect();
    assert_eq!(markers.len(), 3);
    assert!(markers[0].contains("(1/3)"));
    assert!(markers[1].contains("(2/3)"));
    assert!(markers[2].contains("(3/3)"));

    let full_pb = lower_to_ilp_problem(&ir_default).expect("hogwarts direct lowering succeeds");
    let checker_pb = lower_to_ilp_problem(&ir_default.without_objectives())
        .expect("hogwarts checker lowering succeeds");
    assert_eq!(
        checker_pb
            .get_objective()
            .get_function()
            .coefficients()
            .len(),
        0
    );
    assert_eq!(
        checker_pb.get_objective().get_function().get_constant(),
        0.0
    );
    assert!(checker_pb.get_variables().len() <= full_pb.get_variables().len());

    // 12b. Mixed config: first period fixed (use_current_values = true), second period anchored,
    // first group list recomputed with anchor.
    let periods: Vec<PeriodId> = params.periods.period_ids().collect();
    assert!(
        periods.len() >= 2,
        "hogwarts should have at least 2 periods"
    );
    let first_gl = params
        .group_lists
        .group_list_map
        .keys()
        .next()
        .expect("hogwarts should have at least 1 group list");

    let mut mixed_cfg = SolveConfig::default().sanitize(params);
    mixed_cfg.periods.insert(
        periods[0],
        PeriodSolveData {
            recompute: false,
            use_current_values: true,
        },
    );
    mixed_cfg.periods.insert(
        periods[1],
        PeriodSolveData {
            recompute: true,
            use_current_values: true,
        },
    );
    mixed_cfg.group_lists.insert(
        first_gl,
        GroupListSolveData {
            recompute: Some(GroupListRecompute {
                previous_values_as_objective: true,
            }),
        },
    );

    let ir_mixed = mixed_cfg
        .build_ir(&inner, &mut |_| {})
        .expect("hogwarts mixed build_ir should succeed");
    assert!(
        ir_mixed
            .extra_names()
            .iter()
            .any(|e| matches!(e, ConfiguredExtra::AnchorGroupList(g) if *g == first_gl)),
        "expected AnchorGroupList extra for first_gl"
    );
    assert!(
        ir_mixed
            .extra_names()
            .iter()
            .any(|e| matches!(e, ConfiguredExtra::AnchorWeek(_))),
        "expected AnchorWeek extras for anchored period 1"
    );
    assert!(
        ir_mixed
            .constraints()
            .iter()
            .any(|(_, desc)| matches!(desc, ConfiguredConstraintDesc::Fixed { .. })),
        "expected Fixed pins for non-recomputed period 0"
    );

    let mixed_full_pb =
        lower_to_ilp_problem(&ir_mixed).expect("hogwarts mixed direct lowering succeeds");
    let mixed_checker_pb = lower_to_ilp_problem(&ir_mixed.without_objectives())
        .expect("hogwarts mixed checker lowering succeeds");
    assert!(
        mixed_checker_pb.get_variables().len() < mixed_full_pb.get_variables().len(),
        "hogwarts mixed checker ILP must have strictly fewer variables than full ILP"
    );

    // Verify ConfiguredColloscopeEvaluator::new matches the CoinCBC ILP checker oracle on hogwarts mixed config.
    let fixed = mixed_cfg.fixed_group_lists(params, &inner.colloscope);
    let fixed_ids: BTreeSet<GroupListId> = fixed.keys().copied().collect();
    let eval = ConfiguredColloscopeEvaluator::new(params, &ir_mixed, &fixed);
    assert_eq!(
        eval.validate_compatible(params, &inner.colloscope, &fixed),
        Ok(())
    );
    assert_eq!(
        eval.compiled_evaluator().num_objectives(),
        0,
        "ConfiguredColloscopeEvaluator must compile without objectives"
    );
    assert!(
        eval.compiled_evaluator()
            .iter_constraints()
            .any(|(_, _, desc)| matches!(desc, ConfiguredConstraintDesc::Fixed { .. })),
        "hogwarts mixed compiled_evaluator() must retain Fixed pin constraints"
    );

    let model_mixed = mixed_cfg
        .build_model(&inner, &mut |_| {})
        .expect("hogwarts mixed build_model should succeed");
    let complete_cfg = build_complete_config(params, &inner.colloscope, &fixed_ids)
        .expect("hogwarts colloscope compatible with params");
    let solver = ColloCbcSolver::new();
    let sol = model_mixed
        .checker_solution_from_data_with(&complete_cfg, |pb| {
            solver
                .build_model(pb)
                .solve_with_callback(|progress| progress.incumbent_info().is_none())
                .config
        })
        .expect("hogwarts mixed ILP checker reconstruction should succeed");
    let mut ilp_merged: MinimalBlame<ConfiguredConstraintDesc> = MinimalBlame::new();
    for desc in sol.minimal_blame().iter() {
        ilp_merged.push((*desc).clone());
    }
    for v in check_group_lists(params, &inner.colloscope) {
        ilp_merged.push(ConfiguredConstraintDesc::Inner(ConstraintDesc::from(v)));
    }
    let ilp_blame: HashSet<_> = ilp_merged.iter().cloned().collect();

    let eval_blame: HashSet<_> = eval.check(&inner.colloscope).iter().cloned().collect();
    assert_eq!(
        eval_blame, ilp_blame,
        "hogwarts mixed evaluator must match CoinCBC ILP checker oracle"
    );
}
