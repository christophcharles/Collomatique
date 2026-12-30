//! Solver model integration tests for incompatibility enforcement levels
//! (`Hard`, `Soft`, and `NotEnforced`) and per-period overrides.
//!
//! All tests are feasibility-only (or exact `solution_from_data` evaluations on
//! tiny synthetic documents) so the suite stays fast and deterministic.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use collomatique_constraints_colloscopes::convert::build_complete_config;
use collomatique_constraints_colloscopes::ids::{GlobalWeek, GroupNum};
use collomatique_constraints_colloscopes::{
    ColloscopeIrModel, ConfiguredExtra, ConstraintDesc, ExtraVarName, GroupListSolveData,
    IlpConstraintSource, IlpVar, MinimalBlame, PeriodSolveData, SolveConfig, StructuralConstraint,
    Var, lower_to_ilp_problem,
};
use collomatique_ilp::solvers::collo_highs::ColloHighsSolver;
use collomatique_ilp::solvers::{CallbackSolverModel, ProgressIncumbentInfo, Solver, SolverModel};
use collomatique_ilp::{ConfigData, LinExpr, ProblemBuilder, Variable};
use collomatique_state::{AppState, traits::Manager};
use collomatique_state_colloscopes::balancing::BalancingOptions;
use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
use collomatique_state_colloscopes::ids::{
    GroupListId, IncompatId, PeriodId, SlotId, StudentId, SubjectId, TeacherId, WeekPatternId,
};
use collomatique_state_colloscopes::incompats::Incompatibility;
use collomatique_state_colloscopes::slots::Slot;
use collomatique_state_colloscopes::students::Student;
use collomatique_state_colloscopes::teachers::Teacher;
use collomatique_state_colloscopes::week_patterns::WeekPattern;
use collomatique_state_colloscopes::weeks::WeekDesc;
use collomatique_state_colloscopes::{
    AssignmentOp, BalancingOp, ColloscopeOp, Data, GroupListOp, IncompatLevel, IncompatOp,
    InnerData, NewId, NonEmptyRangeInclusive, Op, PeriodOp, SlotOp, StudentOp, Subject,
    SubjectInterrogationParameters, SubjectOp, SubjectParameters, SubjectPeriodicity, TeacherOp,
    WeekOp, WeekPatternOp,
};

const EXPECTED_WEIGHT: f64 = 100.0;

fn nz(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).expect("value should be non-zero")
}

fn ner(range: std::ops::RangeInclusive<NonZeroU32>) -> NonEmptyRangeInclusive<NonZeroU32> {
    NonEmptyRangeInclusive::new(range).expect("range should be non-empty")
}

fn slot_start(weekday: chrono::Weekday, hour: u32, minute: u32) -> collomatique_time::SlotStart {
    collomatique_time::SlotStart {
        weekday: collomatique_time::Weekday(weekday),
        start_time: collomatique_time::WholeMinuteTime::new(
            chrono::NaiveTime::from_hms_opt(hour, minute, 0).expect("valid time"),
        )
        .expect("whole minute"),
    }
}

fn window(
    weekday: chrono::Weekday,
    hour: u32,
    minute: u32,
    duration_minutes: u32,
) -> collomatique_time::SlotWithDuration {
    collomatique_time::SlotWithDuration::new(
        slot_start(weekday, hour, minute),
        collomatique_time::NonZeroMinutes::new(duration_minutes).expect("non-zero minutes"),
    )
    .expect("window should not cross midnight")
}

fn subject(name: &str, periodicity: SubjectPeriodicity, pattern: Option<WeekPatternId>) -> Subject {
    Subject {
        parameters: SubjectParameters {
            name: name.into(),
            interrogation_parameters: Some(SubjectInterrogationParameters {
                students_per_group: ner(nz(1)..=nz(3)),
                groups_per_interrogation: ner(nz(1)..=nz(1)),
                duration: collomatique_time::NonZeroMinutes::new(60).unwrap(),
                take_duration_into_account: false,
                periodicity,
            }),
        },
        excluded_periods: BTreeSet::new(),
        week_pattern: pattern,
    }
}

fn make_slot(
    subject_id: SubjectId,
    teacher_id: TeacherId,
    weekday: chrono::Weekday,
    week_pattern: Option<WeekPatternId>,
) -> Slot {
    Slot {
        subject_id,
        teacher_id,
        start_time: slot_start(weekday, 8, 0),
        extra_info: String::new(),
        week_pattern,
        cost: 0,
    }
}

fn silent_balancing() -> BalancingOptions {
    BalancingOptions {
        teacher_rotation: None,
        slot_rotation: None,
        avoid_twice_in_a_row: None,
        year_teacher_rotation: false,
        period_teacher_rotation: false,
    }
}

fn new_app() -> AppState<Data, String> {
    let mut app = AppState::<_, String>::new(Data::new());
    app.apply(
        Op::Balancing(BalancingOp::SetGlobal(silent_balancing())),
        "disable balancing objectives".into(),
    )
    .expect("set global balancing");
    app
}

macro_rules! apply_new {
    ($app:expr, $op:expr, $variant:path, $msg:expr) => {{
        let Ok(Some($variant(id))) = $app.apply($op, $msg.into()) else {
            panic!(concat!("unexpected result: ", $msg));
        };
        id
    }};
}

macro_rules! apply_ok {
    ($app:expr, $op:expr, $msg:expr) => {{
        $app.apply($op, $msg.into()).expect($msg);
    }};
}

type BaseIlpProblem = common::IrIlpProblem<ExtraVarName, ConstraintDesc>;

fn lower_full(ir: &ColloscopeIrModel) -> BaseIlpProblem {
    lower_to_ilp_problem(ir).expect("full ILP lowering should succeed")
}

fn lower_checker(ir: &ColloscopeIrModel) -> BaseIlpProblem {
    lower_to_ilp_problem(&ir.without_objectives()).expect("checker ILP lowering should succeed")
}

/// Solve `pb` stopping as soon as any feasible incumbent is found.
fn solve_first_feasible(pb: &BaseIlpProblem) -> Option<ConfigData<IlpVar<Var, ExtraVarName>>> {
    let solver = ColloHighsSolver::new();
    solver
        .build_model(pb)
        .solve_with_callback(|progress| progress.incumbent_info().is_none())
        .config
        .map(|cfg| ConfigData::from(cfg.get_values()))
}

struct ReconstructedSolution {
    values: ConfigData<IlpVar<Var, ExtraVarName>>,
    eval: f64,
    minimal_blame: MinimalBlame<ConstraintDesc>,
}

/// Reconstruct all extra/helper variables (including `Polarity::PosOnly` objective extras
/// such as `IncompatExcess` defined via `ExtraDef::MaxZero`) from `base_config` by solving
/// the `DefiningExtra` + base-pin problem **to optimality** under `full_pb`'s objective,
/// evaluating `full_pb`'s objective, and computing hard-constraint blame via the
/// objective-free checker oracle.
fn reconstruct_full_solution(
    ir: &ColloscopeIrModel,
    base_config: &ConfigData<Var>,
) -> ReconstructedSolution {
    let full_pb = lower_full(ir);
    let mut builder = ProblemBuilder::<IlpVar<Var, ExtraVarName>, ()>::new()
        .set_variables(
            full_pb
                .get_variables()
                .iter()
                .map(|(v, d)| (v.clone(), d.clone())),
        )
        .set_objective(full_pb.get_objective().clone());
    for (constraint, source) in full_pb.get_constraints() {
        if matches!(source, IlpConstraintSource::DefiningExtra { .. }) {
            builder = builder.add_constraint(constraint.clone(), ());
        }
    }
    for var in full_pb.get_variables().keys() {
        if let IlpVar::Base(base_var) = var {
            let val = base_config
                .get(base_var.clone())
                .unwrap_or_else(|| panic!("missing base variable {base_var:?} in base ConfigData"));
            builder =
                builder.add_constraint(LinExpr::var(var.clone()).eq(&LinExpr::constant(val)), ());
        }
    }
    let recon_pb = builder
        .build()
        .expect("full reconstruction problem should build");
    let solver = ColloHighsSolver::new();
    let recon_sol = solver
        .build_model(&recon_pb)
        .solve()
        .expect("full reconstruction should be feasible");
    let values = ConfigData::from(recon_sol.get_values());
    let eval = full_pb
        .build_config(values.clone())
        .expect("reconstructed values should conform to full_pb")
        .eval();
    let minimal_blame = common::ilp_check_blame_from_ir(ir, base_config);
    ReconstructedSolution {
        values,
        eval,
        minimal_blame,
    }
}

fn count_incompat_saturated_rows(problem: &BaseIlpProblem) -> usize {
    problem
        .get_constraints()
        .iter()
        .filter(|(_c, src)| {
            matches!(
                src,
                IlpConstraintSource::User {
                    desc: ConstraintDesc::Level1(StructuralConstraint::IncompatSaturated { .. }),
                    ..
                }
            )
        })
        .count()
}

fn count_incompat_non_saturated_rows(problem: &BaseIlpProblem) -> usize {
    problem
        .get_constraints()
        .iter()
        .filter(|(_c, src)| {
            matches!(
                src,
                IlpConstraintSource::User {
                    desc: ConstraintDesc::Level1(StructuralConstraint::IncompatNonSaturated { .. }),
                    ..
                }
            )
        })
        .count()
}

fn incompat_saturated_weeks(ir: &ColloscopeIrModel) -> BTreeSet<usize> {
    ir.constraints()
        .iter()
        .filter_map(|(_expr, desc)| match desc {
            ConstraintDesc::Level1(StructuralConstraint::IncompatSaturated { week, .. }) => {
                Some(week.0)
            }
            _ => None,
        })
        .collect()
}

fn incompat_non_saturated_weeks(ir: &ColloscopeIrModel) -> BTreeSet<usize> {
    ir.constraints()
        .iter()
        .filter_map(|(_expr, desc)| match desc {
            ConstraintDesc::Level1(StructuralConstraint::IncompatNonSaturated { week, .. }) => {
                Some(week.0)
            }
            _ => None,
        })
        .collect()
}

fn obj_coef(pb: &BaseIlpProblem, extra: ExtraVarName) -> Option<f64> {
    pb.get_objective().get_function().get(IlpVar::Extra(extra))
}

fn assert_close(actual: f64, expected: f64, context: &str) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "{context}: expected {expected}, got {actual}"
    );
}

// ============================================================================
// 1. Saturated Hard vs Soft feasibility + objective
// ============================================================================

struct SaturatedDoc {
    inner: InnerData,
    student: StudentId,
    group_list: GroupListId,
    slot_mon: SlotId,
    slot_tue: Option<SlotId>,
}

fn build_saturated_doc(
    level: IncompatLevel,
    with_free_slot: bool,
    incompat_slots: Vec<collomatique_time::SlotWithDuration>,
    min_free: u32,
) -> SaturatedDoc {
    let mut app = new_app();

    let period = apply_new!(
        app,
        Op::Period(PeriodOp::AddFront),
        NewId::PeriodId,
        "add period"
    );
    let _week = apply_new!(
        app,
        Op::Week(WeekOp::AddFront(period, WeekDesc::new(true))),
        NewId::WeekId,
        "add week"
    );

    let maths = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            None,
            subject(
                "Maths",
                SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(1),
                },
                None,
            ),
        )),
        NewId::SubjectId,
        "add maths"
    );

    let teacher = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: BTreeSet::from([maths]),
        })),
        NewId::TeacherId,
        "add teacher"
    );

    let slot_mon = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(maths, teacher, chrono::Weekday::Mon, None),
        )),
        NewId::SlotId,
        "add Monday slot"
    );

    let slot_tue = with_free_slot.then(|| {
        apply_new!(
            app,
            Op::Slot(SlotOp::AddAfter(
                Some(slot_mon),
                make_slot(maths, teacher, chrono::Weekday::Tue, None),
            )),
            NewId::SlotId,
            "add Tuesday slot"
        )
    });

    let student = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "add student"
    );

    let group_list = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(GroupList::from_params(
            GroupListParameters {
                name: "G".into(),
                students_per_group: ner(nz(1)..=nz(3)),
                group_names: vec![None],
            },
        ))),
        NewId::GroupListId,
        "add group list"
    );

    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(
            period,
            maths,
            BTreeSet::from([student])
        )),
        "enroll student"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(
            period,
            maths,
            Some(group_list)
        )),
        "assign group list"
    );

    apply_ok!(
        app,
        Op::Incompat(IncompatOp::Add(Incompatibility {
            subject_id: maths,
            name: "Sport".into(),
            slots: incompat_slots,
            minimum_free_slots: nz(min_free),
            week_pattern_id: None,
            level,
        })),
        "add incompat"
    );

    SaturatedDoc {
        inner: app.get_data().get_inner_data().clone(),
        student,
        group_list,
        slot_mon,
        slot_tue,
    }
}

#[test]
fn saturated_hard_infeasible_soft_feasible_and_exact_objective() {
    // Single forced slot overlapping a saturated Hard incompat -> infeasible.
    let hard_doc = build_saturated_doc(
        IncompatLevel::Hard,
        false,
        vec![window(chrono::Weekday::Mon, 8, 0, 60)],
        1,
    );
    let hard_ir = common::build_specialized_ir(&hard_doc.inner.params, &BTreeMap::new());
    let hard_full = lower_full(&hard_ir);
    let hard_checker = lower_checker(&hard_ir);
    assert_eq!(
        count_incompat_saturated_rows(&hard_full),
        1,
        "Hard saturated incompat must emit an IncompatSaturated row"
    );
    assert!(
        solve_first_feasible(&hard_checker).is_none(),
        "Hard saturated incompat on a forced slot must be infeasible"
    );

    // Same setup under Soft -> feasible, 0 IncompatSaturated rows, objective coef 100.0.
    let soft_doc = build_saturated_doc(
        IncompatLevel::Soft,
        false,
        vec![window(chrono::Weekday::Mon, 8, 0, 60)],
        1,
    );
    let soft_ir = common::build_specialized_ir(&soft_doc.inner.params, &BTreeMap::new());
    let soft_full = lower_full(&soft_ir);
    let soft_checker = lower_checker(&soft_ir);
    assert_eq!(
        count_incompat_saturated_rows(&soft_full),
        0,
        "Soft saturated incompat must emit 0 IncompatSaturated rows in problem"
    );
    assert_eq!(
        count_incompat_saturated_rows(&soft_checker),
        0,
        "Soft saturated incompat must emit 0 IncompatSaturated rows in checker_problem"
    );
    assert_close(
        obj_coef(
            &soft_full,
            ExtraVarName::StudentAtInterrogation {
                student: soft_doc.student,
                slot: soft_doc.slot_mon,
                week: GlobalWeek(0),
            },
        )
        .expect("StudentAtInterrogation must appear in objective"),
        EXPECTED_WEIGHT,
        "saturated Soft objective coefficient",
    );
    assert!(
        solve_first_feasible(&soft_full).is_some(),
        "Soft saturated incompat on a forced slot must be feasible"
    );

    // Two slots (Mon overlapping, Tue non-overlapping) under Soft:
    // verify exact eval() == 100.0 on conflict and 0.0 on non-overlapping slot.
    let two_slot_doc = build_saturated_doc(
        IncompatLevel::Soft,
        true,
        vec![window(chrono::Weekday::Mon, 8, 0, 60)],
        1,
    );
    let two_slot_ir = common::build_specialized_ir(&two_slot_doc.inner.params, &BTreeMap::new());
    let slot_tue = two_slot_doc.slot_tue.expect("Tuesday slot present");
    let g0 = GroupNum::new(&two_slot_doc.inner.params, two_slot_doc.group_list, 0)
        .expect("valid group 0");

    let cfg_conflict = ConfigData::new()
        .set(
            Var::StudentInGroup {
                student: two_slot_doc.student,
                group_list: two_slot_doc.group_list,
                group: g0,
            },
            1.0,
        )
        .set(
            Var::GroupInInterrogation {
                slot: two_slot_doc.slot_mon,
                week: GlobalWeek(0),
                group: g0,
            },
            1.0,
        )
        .set(
            Var::GroupInInterrogation {
                slot: slot_tue,
                week: GlobalWeek(0),
                group: g0,
            },
            0.0,
        );
    let sol_conflict = reconstruct_full_solution(&two_slot_ir, &cfg_conflict);
    assert_close(sol_conflict.eval, EXPECTED_WEIGHT, "conflict eval");
    assert!(
        sol_conflict.minimal_blame.is_empty(),
        "violating a Soft saturated incompat must not produce blame"
    );

    let cfg_free = ConfigData::new()
        .set(
            Var::StudentInGroup {
                student: two_slot_doc.student,
                group_list: two_slot_doc.group_list,
                group: g0,
            },
            1.0,
        )
        .set(
            Var::GroupInInterrogation {
                slot: two_slot_doc.slot_mon,
                week: GlobalWeek(0),
                group: g0,
            },
            0.0,
        )
        .set(
            Var::GroupInInterrogation {
                slot: slot_tue,
                week: GlobalWeek(0),
                group: g0,
            },
            1.0,
        );
    let sol_free = reconstruct_full_solution(&two_slot_ir, &cfg_free);
    assert_close(sol_free.eval, 0.0, "non-overlapping eval");
    assert!(sol_free.minimal_blame.is_empty());
}

#[test]
fn saturated_soft_deduplicates_overlapping_windows_for_same_slot() {
    // Two overlapping windows inside one saturated Soft incompat (min_free == 2),
    // both overlapping the single Monday 08:00-09:00 slot.
    let doc = build_saturated_doc(
        IncompatLevel::Soft,
        false,
        vec![
            window(chrono::Weekday::Mon, 8, 0, 30),
            window(chrono::Weekday::Mon, 8, 15, 45),
        ],
        2,
    );
    let ir = common::build_specialized_ir(&doc.inner.params, &BTreeMap::new());
    let full_pb = lower_full(&ir);
    assert_close(
        obj_coef(
            &full_pb,
            ExtraVarName::StudentAtInterrogation {
                student: doc.student,
                slot: doc.slot_mon,
                week: GlobalWeek(0),
            },
        )
        .expect("StudentAtInterrogation must appear in objective"),
        EXPECTED_WEIGHT,
        "overlapping windows in one saturated Soft incompat must be deduplicated to 100.0 (not 200.0)",
    );

    let g0 = GroupNum::new(&doc.inner.params, doc.group_list, 0).expect("valid group 0");
    let cfg = ConfigData::new()
        .set(
            Var::StudentInGroup {
                student: doc.student,
                group_list: doc.group_list,
                group: g0,
            },
            1.0,
        )
        .set(
            Var::GroupInInterrogation {
                slot: doc.slot_mon,
                week: GlobalWeek(0),
                group: g0,
            },
            1.0,
        );
    let sol = reconstruct_full_solution(&ir, &cfg);
    assert_close(sol.eval, EXPECTED_WEIGHT, "deduplicated conflict eval");
}

// ============================================================================
// 2. Non-saturated Hard vs Soft feasibility + IncompatExcess semantics
// ============================================================================

struct NonSaturatedDoc {
    inner: InnerData,
    student: StudentId,
    group_list: GroupListId,
    incompat: IncompatId,
    slot_mon: SlotId,
    slot_tue: SlotId,
    slot_wed: SlotId,
    slot_thu: SlotId,
}

/// 1 period, 1 week, 1 student, 3 subjects:
/// - S1 forced on Mon (window 0)
/// - S2 forced on Tue (window 1)
/// - S3 forced on Wed (window 2) or Thu (non-overlapping)
///
/// Incompat on S1 with 3 windows [Mon, Tue, Wed] and `minimum_free_slots = 2`.
fn build_non_saturated_doc(level: IncompatLevel) -> NonSaturatedDoc {
    let mut app = new_app();

    let period = apply_new!(
        app,
        Op::Period(PeriodOp::AddFront),
        NewId::PeriodId,
        "add period"
    );
    let _week = apply_new!(
        app,
        Op::Week(WeekOp::AddFront(period, WeekDesc::new(true))),
        NewId::WeekId,
        "add week"
    );

    let s1 = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            None,
            subject(
                "S1",
                SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(1),
                },
                None,
            ),
        )),
        NewId::SubjectId,
        "add S1"
    );
    let s2 = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(s1),
            subject(
                "S2",
                SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(1),
                },
                None,
            ),
        )),
        NewId::SubjectId,
        "add S2"
    );
    let s3 = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(s2),
            subject(
                "S3",
                SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(1),
                },
                None,
            ),
        )),
        NewId::SubjectId,
        "add S3"
    );

    let teacher = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: BTreeSet::from([s1, s2, s3]),
        })),
        NewId::TeacherId,
        "add teacher"
    );

    let slot_mon = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(s1, teacher, chrono::Weekday::Mon, None),
        )),
        NewId::SlotId,
        "add S1 Mon slot"
    );
    let slot_tue = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(s2, teacher, chrono::Weekday::Tue, None),
        )),
        NewId::SlotId,
        "add S2 Tue slot"
    );
    let slot_wed = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(s3, teacher, chrono::Weekday::Wed, None),
        )),
        NewId::SlotId,
        "add S3 Wed slot"
    );
    let slot_thu = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            Some(slot_wed),
            make_slot(s3, teacher, chrono::Weekday::Thu, None),
        )),
        NewId::SlotId,
        "add S3 Thu slot"
    );

    let student = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "add student"
    );

    let group_list = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(GroupList::from_params(
            GroupListParameters {
                name: "G".into(),
                students_per_group: ner(nz(1)..=nz(3)),
                group_names: vec![None],
            },
        ))),
        NewId::GroupListId,
        "add group list"
    );

    for subj in [s1, s2, s3] {
        apply_ok!(
            app,
            Op::Assignment(AssignmentOp::SetRow(
                period,
                subj,
                BTreeSet::from([student])
            )),
            "enroll student"
        );
        apply_ok!(
            app,
            Op::GroupList(GroupListOp::AssignToSubject(period, subj, Some(group_list))),
            "assign group list"
        );
    }

    let incompat = apply_new!(
        app,
        Op::Incompat(IncompatOp::Add(Incompatibility {
            subject_id: s1,
            name: "ThreeWindows".into(),
            slots: vec![
                window(chrono::Weekday::Mon, 8, 0, 60),
                window(chrono::Weekday::Tue, 8, 0, 60),
                window(chrono::Weekday::Wed, 8, 0, 60),
            ],
            minimum_free_slots: nz(2),
            week_pattern_id: None,
            level,
        })),
        NewId::IncompatId,
        "add non-saturated incompat"
    );

    NonSaturatedDoc {
        inner: app.get_data().get_inner_data().clone(),
        student,
        group_list,
        incompat,
        slot_mon,
        slot_tue,
        slot_wed,
        slot_thu,
    }
}

#[test]
fn non_saturated_hard_infeasible_soft_feasible_and_excess_semantics() {
    // Hard: 2 forced subjects on Mon and Tue leave at most 1 free window < 2 -> infeasible.
    let hard_doc = build_non_saturated_doc(IncompatLevel::Hard);
    let hard_ir = common::build_specialized_ir(&hard_doc.inner.params, &BTreeMap::new());
    let hard_full = lower_full(&hard_ir);
    let hard_checker = lower_checker(&hard_ir);
    assert_eq!(
        count_incompat_non_saturated_rows(&hard_full),
        1,
        "Hard non-saturated incompat must emit an IncompatNonSaturated row"
    );
    assert!(
        solve_first_feasible(&hard_checker).is_none(),
        "Hard non-saturated incompat with 2 forced windows and min_free=2 must be infeasible"
    );

    // Soft: feasible, 0 IncompatNonSaturated rows, IncompatExcess present in problem only.
    let soft_doc = build_non_saturated_doc(IncompatLevel::Soft);
    let soft_ir = common::build_specialized_ir(&soft_doc.inner.params, &BTreeMap::new());
    let soft_full = lower_full(&soft_ir);
    let soft_checker = lower_checker(&soft_ir);
    assert_eq!(
        count_incompat_non_saturated_rows(&soft_full),
        0,
        "Soft non-saturated incompat must emit 0 IncompatNonSaturated rows in problem"
    );
    assert_eq!(
        count_incompat_non_saturated_rows(&soft_checker),
        0,
        "Soft non-saturated incompat must emit 0 IncompatNonSaturated rows in checker_problem"
    );

    let excess_extra = ExtraVarName::IncompatExcess {
        student: soft_doc.student,
        incompat: soft_doc.incompat,
        week: GlobalWeek(0),
    };
    let excess_ilp = IlpVar::Extra(excess_extra.clone());
    // `IncompatExcess` is defined via `ExtraDef::MaxZero`, which lowers as a bounded
    // continuous variable in `[0, max]` (exact at integer vertices since the inner
    // expression is integer-valued and minimized).
    assert_eq!(
        soft_full.get_variables().get(&excess_ilp),
        Some(&Variable::continuous().min(0.0).max(2.0)),
        "IncompatExcess must be declared in problem with Variable::continuous().min(0.0).max(2.0)"
    );
    assert!(
        !soft_checker.get_variables().contains_key(&excess_ilp),
        "IncompatExcess must be absent from checker_problem"
    );
    assert_close(
        obj_coef(&soft_full, excess_extra.clone())
            .expect("IncompatExcess must appear in objective"),
        EXPECTED_WEIGHT,
        "IncompatExcess objective coefficient",
    );

    assert!(
        solve_first_feasible(&soft_full).is_some(),
        "Soft non-saturated incompat must be feasible"
    );

    // Exact reconstruction checks:
    let g0 = GroupNum::new(&soft_doc.inner.params, soft_doc.group_list, 0).expect("valid group 0");
    let make_cfg = |mon: f64, tue: f64, wed: f64, thu: f64| {
        ConfigData::new()
            .set(
                Var::StudentInGroup {
                    student: soft_doc.student,
                    group_list: soft_doc.group_list,
                    group: g0,
                },
                1.0,
            )
            .set(
                Var::GroupInInterrogation {
                    slot: soft_doc.slot_mon,
                    week: GlobalWeek(0),
                    group: g0,
                },
                mon,
            )
            .set(
                Var::GroupInInterrogation {
                    slot: soft_doc.slot_tue,
                    week: GlobalWeek(0),
                    group: g0,
                },
                tue,
            )
            .set(
                Var::GroupInInterrogation {
                    slot: soft_doc.slot_wed,
                    week: GlobalWeek(0),
                    group: g0,
                },
                wed,
            )
            .set(
                Var::GroupInInterrogation {
                    slot: soft_doc.slot_thu,
                    week: GlobalWeek(0),
                    group: g0,
                },
                thu,
            )
    };

    // 1 occupied window (Mon only, free = 2) -> excess == 0.0, eval == 0.0.
    let sol_1 = reconstruct_full_solution(&soft_ir, &make_cfg(1.0, 0.0, 0.0, 1.0));
    assert_close(
        sol_1
            .values
            .get(excess_ilp.clone())
            .expect("excess present"),
        0.0,
        "1 occupied window excess",
    );
    assert_close(sol_1.eval, 0.0, "1 occupied window eval");

    // 2 occupied windows (Mon + Tue, S3 on Thu -> free = 1) -> excess == 1.0, eval == 100.0, minimal_blame empty.
    let sol_2 = reconstruct_full_solution(&soft_ir, &make_cfg(1.0, 1.0, 0.0, 1.0));
    assert_close(
        sol_2
            .values
            .get(excess_ilp.clone())
            .expect("excess present"),
        1.0,
        "2 occupied windows excess",
    );
    assert_close(sol_2.eval, 100.0, "2 occupied windows eval");
    assert!(
        sol_2.minimal_blame.is_empty(),
        "violating a Soft non-saturated incompat must produce empty minimal_blame"
    );

    // 3 occupied windows (Mon + Tue + Wed -> free = 0) -> excess == 2.0, eval == 200.0.
    let sol_3 = reconstruct_full_solution(&soft_ir, &make_cfg(1.0, 1.0, 1.0, 0.0));
    assert_close(
        sol_3.values.get(excess_ilp).expect("excess present"),
        2.0,
        "3 occupied windows excess",
    );
    assert_close(sol_3.eval, 200.0, "3 occupied windows eval");
    assert!(sol_3.minimal_blame.is_empty());
}

// ============================================================================
// 3. NotEnforced emits nothing (both saturated and non-saturated)
// ============================================================================

fn assert_no_incompat_artifacts(ir: &ColloscopeIrModel) {
    let full_pb = lower_full(ir);
    let checker_pb = lower_checker(ir);
    assert_eq!(count_incompat_saturated_rows(&full_pb), 0);
    assert_eq!(count_incompat_non_saturated_rows(&full_pb), 0);
    assert_eq!(count_incompat_saturated_rows(&checker_pb), 0);
    assert_eq!(count_incompat_non_saturated_rows(&checker_pb), 0);

    for problem in [&full_pb, &checker_pb] {
        for var in problem.get_variables().keys() {
            assert!(
                !matches!(
                    var,
                    IlpVar::Extra(ExtraVarName::IncompatExcess { .. })
                        | IlpVar::Extra(ExtraVarName::StudentNotAtIncompatSlot { .. })
                ),
                "NotEnforced must emit neither IncompatExcess nor StudentNotAtIncompatSlot, found {var:?}"
            );
        }
    }

    assert_eq!(
        full_pb.get_objective().get_function().coefficients().len(),
        0,
        "NotEnforced must emit no objective terms"
    );
}

#[test]
fn not_enforced_saturated_emits_nothing_and_is_feasible() {
    let doc = build_saturated_doc(
        IncompatLevel::NotEnforced,
        false,
        vec![window(chrono::Weekday::Mon, 8, 0, 60)],
        1,
    );
    let ir = common::build_specialized_ir(&doc.inner.params, &BTreeMap::new());
    assert_no_incompat_artifacts(&ir);
    assert!(
        solve_first_feasible(&lower_checker(&ir)).is_some(),
        "NotEnforced saturated incompat must be feasible"
    );
}

#[test]
fn not_enforced_non_saturated_emits_nothing_and_is_feasible() {
    let doc = build_non_saturated_doc(IncompatLevel::NotEnforced);
    let ir = common::build_specialized_ir(&doc.inner.params, &BTreeMap::new());
    assert_no_incompat_artifacts(&ir);
    assert!(
        solve_first_feasible(&lower_checker(&ir)).is_some(),
        "NotEnforced non-saturated incompat must be feasible"
    );
}

// ============================================================================
// 4. Per-period overrides differing between two periods (and tightening)
// ============================================================================

struct TwoPeriodSaturatedDoc {
    inner: InnerData,
    student: StudentId,
    slot_mon: SlotId,
    slot_tue_p1_only: Option<SlotId>,
}

/// Two periods P1 (week 0) and P2 (week 1), one subject forced every week,
/// `slot_mon` active on both weeks (overlaps the incompat), and optionally
/// `slot_tue` active only on P1 (so P1 can respect a Hard incompat while P2
/// must use `slot_mon`).
fn build_two_period_saturated_doc(
    default_level: IncompatLevel,
    p2_override: Option<IncompatLevel>,
    with_p1_free_slot: bool,
) -> TwoPeriodSaturatedDoc {
    let mut app = new_app();

    let p1 = apply_new!(
        app,
        Op::Period(PeriodOp::AddFront),
        NewId::PeriodId,
        "add P1"
    );
    let p2 = apply_new!(
        app,
        Op::Period(PeriodOp::AddAfter(p1)),
        NewId::PeriodId,
        "add P2"
    );
    let _w0 = apply_new!(
        app,
        Op::Week(WeekOp::AddFront(p1, WeekDesc::new(true))),
        NewId::WeekId,
        "add week 0"
    );
    let w1 = apply_new!(
        app,
        Op::Week(WeekOp::AddFront(p2, WeekDesc::new(true))),
        NewId::WeekId,
        "add week 1"
    );

    let p1_only_pattern = apply_new!(
        app,
        Op::WeekPattern(WeekPatternOp::Add(WeekPattern {
            name: "P1 only".into(),
            excluded_weeks: BTreeSet::from([w1]),
        })),
        NewId::WeekPatternId,
        "add P1-only pattern"
    );

    let maths = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            None,
            subject(
                "Maths",
                SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(1),
                },
                None,
            ),
        )),
        NewId::SubjectId,
        "add maths"
    );

    let teacher = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: BTreeSet::from([maths]),
        })),
        NewId::TeacherId,
        "add teacher"
    );

    let slot_mon = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(maths, teacher, chrono::Weekday::Mon, None),
        )),
        NewId::SlotId,
        "add Monday slot"
    );

    let slot_tue_p1_only = with_p1_free_slot.then(|| {
        apply_new!(
            app,
            Op::Slot(SlotOp::AddAfter(
                Some(slot_mon),
                make_slot(maths, teacher, chrono::Weekday::Tue, Some(p1_only_pattern)),
            )),
            NewId::SlotId,
            "add Tuesday P1-only slot"
        )
    });

    let student = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "add student"
    );

    let group_list = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(GroupList::from_params(
            GroupListParameters {
                name: "G".into(),
                students_per_group: ner(nz(1)..=nz(3)),
                group_names: vec![None],
            },
        ))),
        NewId::GroupListId,
        "add group list"
    );

    for p in [p1, p2] {
        apply_ok!(
            app,
            Op::Assignment(AssignmentOp::SetRow(p, maths, BTreeSet::from([student]))),
            "enroll student"
        );
        apply_ok!(
            app,
            Op::GroupList(GroupListOp::AssignToSubject(p, maths, Some(group_list))),
            "assign group list"
        );
    }

    let incompat = apply_new!(
        app,
        Op::Incompat(IncompatOp::Add(Incompatibility {
            subject_id: maths,
            name: "Sport".into(),
            slots: vec![window(chrono::Weekday::Mon, 8, 0, 60)],
            minimum_free_slots: nz(1),
            week_pattern_id: None,
            level: default_level,
        })),
        NewId::IncompatId,
        "add incompat"
    );

    if let Some(level) = p2_override {
        apply_ok!(
            app,
            Op::Incompat(IncompatOp::SetOverride(p2, student, incompat, Some(level))),
            "set P2 override"
        );
    }

    TwoPeriodSaturatedDoc {
        inner: app.get_data().get_inner_data().clone(),
        student,
        slot_mon,
        slot_tue_p1_only,
    }
}

#[test]
fn per_period_override_saturated_p1_hard_vs_p2_soft_and_not_enforced() {
    // P1 Hard, P2 Soft: IncompatSaturated only on week 0, objective term only on week 1.
    let soft_doc =
        build_two_period_saturated_doc(IncompatLevel::Hard, Some(IncompatLevel::Soft), true);
    let soft_ir = common::build_specialized_ir(&soft_doc.inner.params, &BTreeMap::new());
    let soft_full = lower_full(&soft_ir);
    assert_eq!(incompat_saturated_weeks(&soft_ir), BTreeSet::from([0]));
    assert!(
        obj_coef(
            &soft_full,
            ExtraVarName::StudentAtInterrogation {
                student: soft_doc.student,
                slot: soft_doc.slot_mon,
                week: GlobalWeek(0),
            },
        )
        .is_none(),
        "P1 (Hard) must not have a soft objective term"
    );
    assert_close(
        obj_coef(
            &soft_full,
            ExtraVarName::StudentAtInterrogation {
                student: soft_doc.student,
                slot: soft_doc.slot_mon,
                week: GlobalWeek(1),
            },
        )
        .expect("P2 (Soft) must have a soft objective term"),
        EXPECTED_WEIGHT,
        "P2 Soft objective coefficient",
    );

    let complete = solve_first_feasible(&soft_full)
        .expect("P1 Hard (free Tue slot) + P2 Soft (forced Mon slot) must be feasible");
    let slot_tue = soft_doc.slot_tue_p1_only.expect("Tue slot present");
    assert_close(
        complete
            .get(IlpVar::Extra(ExtraVarName::StudentAtInterrogation {
                student: soft_doc.student,
                slot: soft_doc.slot_mon,
                week: GlobalWeek(0),
            }))
            .unwrap_or(0.0),
        0.0,
        "P1 must respect the Hard incompat",
    );
    assert_close(
        complete
            .get(IlpVar::Extra(ExtraVarName::StudentAtInterrogation {
                student: soft_doc.student,
                slot: slot_tue,
                week: GlobalWeek(0),
            }))
            .unwrap_or(0.0),
        1.0,
        "P1 must use the non-overlapping Tue slot",
    );
    assert_close(
        complete
            .get(IlpVar::Extra(ExtraVarName::StudentAtInterrogation {
                student: soft_doc.student,
                slot: soft_doc.slot_mon,
                week: GlobalWeek(1),
            }))
            .unwrap_or(0.0),
        1.0,
        "P2 relaxes the Soft incompat onto Mon",
    );

    // P1 Hard, P2 NotEnforced: IncompatSaturated only on week 0, NO objective terms.
    let ne_doc =
        build_two_period_saturated_doc(IncompatLevel::Hard, Some(IncompatLevel::NotEnforced), true);
    let ne_ir = common::build_specialized_ir(&ne_doc.inner.params, &BTreeMap::new());
    let ne_full = lower_full(&ne_ir);
    let ne_checker = lower_checker(&ne_ir);
    assert_eq!(incompat_saturated_weeks(&ne_ir), BTreeSet::from([0]));
    assert_eq!(
        ne_full.get_objective().get_function().coefficients().len(),
        0,
        "P2 NotEnforced must emit no objective terms"
    );
    let ne_complete =
        solve_first_feasible(&ne_checker).expect("P1 Hard + P2 NotEnforced must be feasible");
    assert_close(
        ne_complete
            .get(IlpVar::Extra(ExtraVarName::StudentAtInterrogation {
                student: ne_doc.student,
                slot: ne_doc.slot_mon,
                week: GlobalWeek(0),
            }))
            .unwrap_or(0.0),
        0.0,
        "P1 must respect the Hard incompat",
    );
}

#[test]
fn per_period_tightening_override_soft_default_hard_on_p2_is_infeasible() {
    // Default Soft, override (P2, student, incompat) -> Hard, with forced Mon conflict on P2.
    let doc = build_two_period_saturated_doc(IncompatLevel::Soft, Some(IncompatLevel::Hard), false);
    let ir = common::build_specialized_ir(&doc.inner.params, &BTreeMap::new());
    let full_pb = lower_full(&ir);
    let checker_pb = lower_checker(&ir);
    assert_eq!(incompat_saturated_weeks(&ir), BTreeSet::from([1]));
    assert_close(
        obj_coef(
            &full_pb,
            ExtraVarName::StudentAtInterrogation {
                student: doc.student,
                slot: doc.slot_mon,
                week: GlobalWeek(0),
            },
        )
        .expect("P1 (default Soft) must have an objective term"),
        EXPECTED_WEIGHT,
        "P1 Soft objective coefficient",
    );
    assert!(
        obj_coef(
            &full_pb,
            ExtraVarName::StudentAtInterrogation {
                student: doc.student,
                slot: doc.slot_mon,
                week: GlobalWeek(1),
            },
        )
        .is_none(),
        "P2 (overridden Hard) must not have a soft objective term"
    );
    assert!(
        solve_first_feasible(&checker_pb).is_none(),
        "tightening override to Hard on P2 with forced conflict must be infeasible"
    );
}

struct TwoPeriodNonSaturatedDoc {
    inner: InnerData,
    p1: PeriodId,
    p2: PeriodId,
    student: StudentId,
    group_list: GroupListId,
    incompat: IncompatId,
}

fn build_two_period_non_saturated_doc(
    default_level: IncompatLevel,
    p2_override: Option<IncompatLevel>,
) -> TwoPeriodNonSaturatedDoc {
    let mut app = new_app();

    let p1 = apply_new!(
        app,
        Op::Period(PeriodOp::AddFront),
        NewId::PeriodId,
        "add P1"
    );
    let p2 = apply_new!(
        app,
        Op::Period(PeriodOp::AddAfter(p1)),
        NewId::PeriodId,
        "add P2"
    );
    let w0 = apply_new!(
        app,
        Op::Week(WeekOp::AddFront(p1, WeekDesc::new(true))),
        NewId::WeekId,
        "add week 0"
    );
    let _w1 = apply_new!(
        app,
        Op::Week(WeekOp::AddFront(p2, WeekDesc::new(true))),
        NewId::WeekId,
        "add week 1"
    );

    let s1 = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            None,
            subject(
                "S1",
                SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(1),
                },
                None,
            ),
        )),
        NewId::SubjectId,
        "add S1"
    );
    let s2 = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(s1),
            subject(
                "S2",
                SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(1),
                },
                None,
            ),
        )),
        NewId::SubjectId,
        "add S2"
    );

    let teacher = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: BTreeSet::from([s1, s2]),
        })),
        NewId::TeacherId,
        "add teacher"
    );

    let slot_mon = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(s1, teacher, chrono::Weekday::Mon, None),
        )),
        NewId::SlotId,
        "add S1 Mon slot"
    );
    let slot_tue = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(s2, teacher, chrono::Weekday::Tue, None),
        )),
        NewId::SlotId,
        "add S2 Tue slot"
    );

    let student = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "add student"
    );

    let group_list = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(GroupList::from_params(
            GroupListParameters {
                name: "G".into(),
                students_per_group: ner(nz(1)..=nz(3)),
                group_names: vec![None],
            },
        ))),
        NewId::GroupListId,
        "add group list"
    );

    for p in [p1, p2] {
        for subj in [s1, s2] {
            apply_ok!(
                app,
                Op::Assignment(AssignmentOp::SetRow(p, subj, BTreeSet::from([student]))),
                "enroll student"
            );
            apply_ok!(
                app,
                Op::GroupList(GroupListOp::AssignToSubject(p, subj, Some(group_list))),
                "assign group list"
            );
        }
    }

    let incompat = apply_new!(
        app,
        Op::Incompat(IncompatOp::Add(Incompatibility {
            subject_id: s1,
            name: "ThreeWindows".into(),
            slots: vec![
                window(chrono::Weekday::Mon, 8, 0, 60),
                window(chrono::Weekday::Tue, 8, 0, 60),
                window(chrono::Weekday::Wed, 8, 0, 60),
            ],
            minimum_free_slots: nz(2),
            week_pattern_id: None,
            level: default_level,
        })),
        NewId::IncompatId,
        "add non-saturated incompat"
    );

    if let Some(level) = p2_override {
        apply_ok!(
            app,
            Op::Incompat(IncompatOp::SetOverride(p2, student, incompat, Some(level))),
            "set P2 override"
        );
    }

    // Populate a valid current colloscope for P1 (useful for SolveConfig tests).
    apply_ok!(
        app,
        Op::Colloscope(ColloscopeOp::SetGroupList(
            group_list,
            BTreeMap::from([(student, 0)]),
        )),
        "set group list placement"
    );
    apply_ok!(
        app,
        Op::Colloscope(ColloscopeOp::SetInterrogation(
            slot_mon,
            w0,
            BTreeSet::from([0]),
        )),
        "set P1 Mon interrogation"
    );
    apply_ok!(
        app,
        Op::Colloscope(ColloscopeOp::SetInterrogation(
            slot_tue,
            w0,
            BTreeSet::from([0]),
        )),
        "set P1 Tue interrogation"
    );

    TwoPeriodNonSaturatedDoc {
        inner: app.get_data().get_inner_data().clone(),
        p1,
        p2,
        student,
        group_list,
        incompat,
    }
}

#[test]
fn per_period_override_non_saturated_p1_hard_vs_p2_soft() {
    let doc = build_two_period_non_saturated_doc(IncompatLevel::Hard, Some(IncompatLevel::Soft));
    let ir = common::build_specialized_ir(&doc.inner.params, &BTreeMap::new());
    let full_pb = lower_full(&ir);

    assert_eq!(incompat_non_saturated_weeks(&ir), BTreeSet::from([0]));

    let p1_excess = ExtraVarName::IncompatExcess {
        student: doc.student,
        incompat: doc.incompat,
        week: GlobalWeek(0),
    };
    let p2_excess = ExtraVarName::IncompatExcess {
        student: doc.student,
        incompat: doc.incompat,
        week: GlobalWeek(1),
    };
    assert!(
        !full_pb
            .get_variables()
            .contains_key(&IlpVar::Extra(p1_excess.clone())),
        "P1 (Hard) must not declare IncompatExcess"
    );
    assert!(
        full_pb
            .get_variables()
            .contains_key(&IlpVar::Extra(p2_excess.clone())),
        "P2 (Soft) must declare IncompatExcess"
    );
    assert!(obj_coef(&full_pb, p1_excess).is_none());
    assert_close(
        obj_coef(&full_pb, p2_excess).expect("P2 IncompatExcess in objective"),
        EXPECTED_WEIGHT,
        "P2 IncompatExcess objective coefficient",
    );
}

// ============================================================================
// 5. Extras declare/use & SolveConfig regression tests
// ============================================================================

fn assert_builds_base_and_configured(inner: &InnerData) {
    let base_ir = common::build_specialized_ir(&inner.params, &BTreeMap::new());
    let _base_full = lower_full(&base_ir);
    let _base_checker = lower_checker(&base_ir);
    let _complete = build_complete_config(&inner.params, &inner.colloscope, &BTreeSet::new())
        .expect("complete config builds");
    let config = SolveConfig::default().sanitize(&inner.params);
    let configured_ir = config
        .build_ir(inner, &mut |_| {})
        .expect("SolveConfig::default().build_ir should succeed");
    let _configured_pb =
        lower_to_ilp_problem(&configured_ir).expect("configured full ILP lowering should succeed");
}

#[test]
fn non_saturated_soft_and_not_enforced_build_via_base_and_solve_config() {
    let soft_doc = build_non_saturated_doc(IncompatLevel::Soft);
    assert_builds_base_and_configured(&soft_doc.inner);

    let ne_sat_doc = build_saturated_doc(
        IncompatLevel::NotEnforced,
        false,
        vec![window(chrono::Weekday::Mon, 8, 0, 60)],
        1,
    );
    assert_builds_base_and_configured(&ne_sat_doc.inner);

    let ne_nonsat_doc = build_non_saturated_doc(IncompatLevel::NotEnforced);
    assert_builds_base_and_configured(&ne_nonsat_doc.inner);
}

#[test]
fn solve_config_keeps_recomputed_period_incompat_excess_and_drops_fixed_period() {
    let doc = build_two_period_non_saturated_doc(IncompatLevel::Soft, None);

    let mut cfg = SolveConfig::default();
    cfg.periods.insert(
        doc.p1,
        PeriodSolveData {
            recompute: false,
            use_current_values: true,
        },
    );
    cfg.periods.insert(
        doc.p2,
        PeriodSolveData {
            recompute: true,
            use_current_values: false,
        },
    );
    cfg.group_lists
        .insert(doc.group_list, GroupListSolveData { recompute: None });
    let cfg = cfg.sanitize(&doc.inner.params);

    let configured_ir = cfg
        .build_ir(&doc.inner, &mut |_| {})
        .expect("SolveConfig::build_ir should succeed with P1 fixed and P2 recomputed");
    let configured_pb =
        lower_to_ilp_problem(&configured_ir).expect("configured ILP lowering should succeed");

    let p1_excess = IlpVar::Extra(ConfiguredExtra::Inner(ExtraVarName::IncompatExcess {
        student: doc.student,
        incompat: doc.incompat,
        week: GlobalWeek(0),
    }));
    let p2_excess = IlpVar::Extra(ConfiguredExtra::Inner(ExtraVarName::IncompatExcess {
        student: doc.student,
        incompat: doc.incompat,
        week: GlobalWeek(1),
    }));

    let obj = configured_pb.get_objective().get_function();
    assert!(
        obj.get(p1_excess).is_none(),
        "fixed period P1's IncompatExcess must be dropped from the configured objective"
    );
    assert_close(
        obj.get(p2_excess)
            .expect("recomputed period P2's IncompatExcess must stay in the configured objective"),
        EXPECTED_WEIGHT,
        "configured P2 IncompatExcess objective coefficient",
    );
}

#[test]
fn non_saturated_soft_with_excluded_student_no_group_list_and_paused_week() {
    // (a) Enrolled student excluded from an Automatic group list.
    {
        let mut app = new_app();
        let period = apply_new!(
            app,
            Op::Period(PeriodOp::AddFront),
            NewId::PeriodId,
            "add period"
        );
        let _w0 = apply_new!(
            app,
            Op::Week(WeekOp::AddFront(period, WeekDesc::new(true))),
            NewId::WeekId,
            "add week"
        );
        let s1 = apply_new!(
            app,
            Op::Subject(SubjectOp::AddAfter(
                None,
                subject(
                    "S1",
                    SubjectPeriodicity::ExactlyPeriodic {
                        periodicity_in_weeks: nz(1),
                    },
                    None,
                ),
            )),
            NewId::SubjectId,
            "add S1"
        );
        let teacher = apply_new!(
            app,
            Op::Teacher(TeacherOp::Add(Teacher {
                desc: Default::default(),
                subjects: BTreeSet::from([s1]),
            })),
            NewId::TeacherId,
            "add teacher"
        );
        let _slot = apply_new!(
            app,
            Op::Slot(SlotOp::AddAfter(
                None,
                make_slot(s1, teacher, chrono::Weekday::Mon, None),
            )),
            NewId::SlotId,
            "add slot"
        );
        let student = apply_new!(
            app,
            Op::Student(StudentOp::Add(Student::default())),
            NewId::StudentId,
            "add student"
        );
        let gl = apply_new!(
            app,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "G".into(),
                    students_per_group: ner(nz(1)..=nz(3)),
                    group_names: vec![None],
                }
            ))),
            NewId::GroupListId,
            "add group list"
        );
        apply_ok!(
            app,
            Op::Assignment(AssignmentOp::SetRow(period, s1, BTreeSet::from([student]))),
            "enroll excluded student"
        );
        apply_ok!(
            app,
            Op::GroupList(GroupListOp::AssignToSubject(period, s1, Some(gl))),
            "assign group list"
        );
        apply_ok!(
            app,
            Op::Incompat(IncompatOp::Add(Incompatibility {
                subject_id: s1,
                name: "SoftNonSat".into(),
                slots: vec![
                    window(chrono::Weekday::Mon, 8, 0, 60),
                    window(chrono::Weekday::Tue, 8, 0, 60),
                    window(chrono::Weekday::Wed, 8, 0, 60),
                ],
                minimum_free_slots: nz(2),
                week_pattern_id: None,
                level: IncompatLevel::Soft,
            })),
            "add non-saturated Soft incompat"
        );
        assert_builds_base_and_configured(app.get_data().get_inner_data());
    }

    // (b) Period with no group-list association.
    {
        let mut app = new_app();
        let period = apply_new!(
            app,
            Op::Period(PeriodOp::AddFront),
            NewId::PeriodId,
            "add period"
        );
        let _w0 = apply_new!(
            app,
            Op::Week(WeekOp::AddFront(period, WeekDesc::new(true))),
            NewId::WeekId,
            "add week"
        );
        let s1 = apply_new!(
            app,
            Op::Subject(SubjectOp::AddAfter(
                None,
                subject(
                    "S1",
                    SubjectPeriodicity::ExactlyPeriodic {
                        periodicity_in_weeks: nz(1),
                    },
                    None,
                ),
            )),
            NewId::SubjectId,
            "add S1"
        );
        let teacher = apply_new!(
            app,
            Op::Teacher(TeacherOp::Add(Teacher {
                desc: Default::default(),
                subjects: BTreeSet::from([s1]),
            })),
            NewId::TeacherId,
            "add teacher"
        );
        let _slot = apply_new!(
            app,
            Op::Slot(SlotOp::AddAfter(
                None,
                make_slot(s1, teacher, chrono::Weekday::Mon, None),
            )),
            NewId::SlotId,
            "add slot"
        );
        let student = apply_new!(
            app,
            Op::Student(StudentOp::Add(Student::default())),
            NewId::StudentId,
            "add student"
        );
        apply_ok!(
            app,
            Op::Assignment(AssignmentOp::SetRow(period, s1, BTreeSet::from([student]))),
            "enroll student"
        );
        apply_ok!(
            app,
            Op::Incompat(IncompatOp::Add(Incompatibility {
                subject_id: s1,
                name: "SoftNonSatNoGL".into(),
                slots: vec![
                    window(chrono::Weekday::Mon, 8, 0, 60),
                    window(chrono::Weekday::Tue, 8, 0, 60),
                    window(chrono::Weekday::Wed, 8, 0, 60),
                ],
                minimum_free_slots: nz(2),
                week_pattern_id: None,
                level: IncompatLevel::Soft,
            })),
            "add non-saturated Soft incompat"
        );
        assert_builds_base_and_configured(app.get_data().get_inner_data());
    }

    // (c) Paused week on the subject's week pattern.
    {
        let mut app = new_app();
        let period = apply_new!(
            app,
            Op::Period(PeriodOp::AddFront),
            NewId::PeriodId,
            "add period"
        );
        let w0 = apply_new!(
            app,
            Op::Week(WeekOp::AddFront(period, WeekDesc::new(true))),
            NewId::WeekId,
            "add week 0"
        );
        let w1 = apply_new!(
            app,
            Op::Week(WeekOp::AddAfter(w0, WeekDesc::new(true))),
            NewId::WeekId,
            "add week 1"
        );
        let pause = apply_new!(
            app,
            Op::WeekPattern(WeekPatternOp::Add(WeekPattern {
                name: "Pause W1".into(),
                excluded_weeks: BTreeSet::from([w1]),
            })),
            NewId::WeekPatternId,
            "add pause pattern"
        );
        let s1 = apply_new!(
            app,
            Op::Subject(SubjectOp::AddAfter(
                None,
                subject(
                    "S1",
                    SubjectPeriodicity::ExactlyPeriodic {
                        periodicity_in_weeks: nz(1),
                    },
                    Some(pause),
                ),
            )),
            NewId::SubjectId,
            "add S1 with pause"
        );
        let teacher = apply_new!(
            app,
            Op::Teacher(TeacherOp::Add(Teacher {
                desc: Default::default(),
                subjects: BTreeSet::from([s1]),
            })),
            NewId::TeacherId,
            "add teacher"
        );
        let _slot = apply_new!(
            app,
            Op::Slot(SlotOp::AddAfter(
                None,
                make_slot(s1, teacher, chrono::Weekday::Mon, None),
            )),
            NewId::SlotId,
            "add slot"
        );
        let student = apply_new!(
            app,
            Op::Student(StudentOp::Add(Student::default())),
            NewId::StudentId,
            "add student"
        );
        let gl = apply_new!(
            app,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: "G".into(),
                    students_per_group: ner(nz(1)..=nz(3)),
                    group_names: vec![None],
                },
            ))),
            NewId::GroupListId,
            "add group list"
        );
        apply_ok!(
            app,
            Op::Assignment(AssignmentOp::SetRow(period, s1, BTreeSet::from([student]))),
            "enroll student"
        );
        apply_ok!(
            app,
            Op::GroupList(GroupListOp::AssignToSubject(period, s1, Some(gl))),
            "assign group list"
        );
        apply_ok!(
            app,
            Op::Incompat(IncompatOp::Add(Incompatibility {
                subject_id: s1,
                name: "SoftNonSatPaused".into(),
                slots: vec![
                    window(chrono::Weekday::Mon, 8, 0, 60),
                    window(chrono::Weekday::Tue, 8, 0, 60),
                    window(chrono::Weekday::Wed, 8, 0, 60),
                ],
                minimum_free_slots: nz(2),
                week_pattern_id: None,
                level: IncompatLevel::Soft,
            })),
            "add non-saturated Soft incompat"
        );
        assert_builds_base_and_configured(app.get_data().get_inner_data());
    }
}

#[test]
fn empty_slots_incompat_builds_cleanly_for_soft_and_not_enforced() {
    for level in [IncompatLevel::Soft, IncompatLevel::NotEnforced] {
        let doc = build_saturated_doc(level, false, vec![], 1);
        assert_builds_base_and_configured(&doc.inner);
    }
}
