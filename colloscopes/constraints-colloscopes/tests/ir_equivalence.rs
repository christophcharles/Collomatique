//! Differential equivalence oracles for `docs/plans/solver_revamp.md`:
//!
//! 1. **Oracle 1**: `ColloscopeEvaluator::check` vs ILP checker
//!    (`build_model` + `checker_solution_from_data` + `check_group_lists`)
//!    on `examples/*`, all `tests/fixtures/*`, and synthetic fixtures covering every constraint family.
//! 2. **Oracle 2**: `ColloscopeEvaluator::check_group_list*` (multi-list IR subset evaluation)
//!    vs `group_list_checker::check_group_list*` (single-list / all-lists `build_group_lists_ir`)
//!    (including zero-group lists, out-of-range group indices, non-concerned placements, and
//!    unassociated group lists).
//! 3. **Oracle 3**: `ColloscopeEvaluator` vs `state-colloscopes::all_incompat_violations` on
//!    `IncompatLevel::Hard` (saturated, non-saturated, Soft/NotEnforced overrides, and `examples/*`).
//! 4. **Oracle 4**: `build_model` (`lower_to_modeler_model` path) vs direct
//!    `lower_to_ilp_problem` (pure `collomatique_ilp::Problem` path) with `ColloCbcSolver` on
//!    fixed, free, mixed, invalid-fixed, infeasible, and every soft objective family, verifying
//!    optimal objective equality AND `ColloscopeEvaluator::check` / `eval_objective` /
//!    `eval_objective_by_tag` parity!

mod common;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::num::NonZeroU32;
use std::ops::RangeInclusive;
use std::path::PathBuf;

use collomatique_constraints_colloscopes::convert::{build_colloscope, build_complete_config};
use collomatique_constraints_colloscopes::ids::GlobalWeek;
use collomatique_constraints_colloscopes::{
    BuildMode, ColloscopeEvaluator, ConstraintDesc, GroupListViolation, MinimalBlame, ObjectiveTag,
    PreferenceConstraint, ProgressiveConstraint, QualityConstraint, StructuralConstraint, Var,
    build_group_lists_ir, build_ir, check_group_list, check_group_lists, fixed_all_group_lists,
    fixed_group_lists_subset, lower_to_ilp_problem, specialize_for_fixed_group_lists,
};
use collomatique_ilp::ConfigData;
use collomatique_ilp::solvers::collo_cbc::ColloCbcSolver;
use collomatique_ilp::solvers::{CallbackSolverModel, ProgressIncumbentInfo, Solver, SolverModel};
use collomatique_model_ir::IlpVar;
use collomatique_state::{AppState, traits::Manager};
use collomatique_state_colloscopes::balancing::BalancingOptions;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
use collomatique_state_colloscopes::ids::{
    GroupListId, Id, IncompatId, PeriodId, StudentId, SubjectId, TeacherId, WeekId,
};
use collomatique_state_colloscopes::incompats::Incompatibility;
use collomatique_state_colloscopes::pairings::{PairingRule, RulePart};
use collomatique_state_colloscopes::settings::Limits;
use collomatique_state_colloscopes::slot_pairings::{SlotPairingRule, SlotRulePart};
use collomatique_state_colloscopes::slots::Slot;
use collomatique_state_colloscopes::soft_param::SoftParam;
use collomatique_state_colloscopes::students::Student;
use collomatique_state_colloscopes::subjects::WeekBlock;
use collomatique_state_colloscopes::teachers::Teacher;
use collomatique_state_colloscopes::weeks::WeekDesc;
use collomatique_state_colloscopes::{
    AssignmentOp, BalancingOp, Data, GroupListOp, IncompatLevel, IncompatOp, InnerData, NewId,
    NonEmptyRangeInclusive, Op, PairingOp, PeriodOp, SettingsOp, SlotOp, SlotPairingOp, StudentOp,
    Subject, SubjectInterrogationParameters, SubjectOp, SubjectParameters, SubjectPeriodicity,
    TeacherOp, WeekOp,
};
use collomatique_storage::deserialize_data;
use collomatique_time::{NonZeroMinutes, SlotStart, SlotWithDuration, Weekday, WholeMinuteTime};

fn nz(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).unwrap()
}

fn ner_nz(range: RangeInclusive<NonZeroU32>) -> NonEmptyRangeInclusive<NonZeroU32> {
    NonEmptyRangeInclusive::try_from(range).unwrap()
}

fn ner_u32(range: RangeInclusive<u32>) -> NonEmptyRangeInclusive<u32> {
    NonEmptyRangeInclusive::try_from(range).unwrap()
}

fn hard<T>(value: T) -> SoftParam<T> {
    SoftParam { soft: false, value }
}

fn soft<T>(value: T) -> SoftParam<T> {
    SoftParam { soft: true, value }
}

fn slot_start(weekday: chrono::Weekday, hour: u32, minute: u32) -> SlotStart {
    SlotStart {
        weekday: Weekday(weekday),
        start_time: WholeMinuteTime::new(chrono::NaiveTime::from_hms_opt(hour, minute, 0).unwrap())
            .unwrap(),
    }
}

fn swd(weekday: chrono::Weekday, hour: u32, minutes: u32) -> SlotWithDuration {
    SlotWithDuration::new(
        slot_start(weekday, hour, 0),
        NonZeroMinutes::new(minutes).unwrap(),
    )
    .unwrap()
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

fn load_collomatique_files(dir: PathBuf) -> Vec<(String, InnerData)> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|entry| entry.expect("dir entry").path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "collomatique"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let content = std::fs::read_to_string(&p)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", p.display()));
            let (inner, _caveats) = deserialize_data(&content)
                .unwrap_or_else(|e| panic!("failed to deserialize {name}: {e}"));
            (name, inner)
        })
        .collect()
}

fn ilp_check_blame_with_model(
    model: &collomatique_constraints_colloscopes::ColloscopeModel,
    params: &Parameters,
    colloscope: &Colloscope,
    fixed_ids: &BTreeSet<GroupListId>,
) -> HashSet<ConstraintDesc> {
    let config = build_complete_config(params, colloscope, fixed_ids)
        .expect("colloscope compatible with params");
    let solver = ColloCbcSolver::new();
    let sol = model
        .checker_solution_from_data_with(&config, |pb| {
            solver
                .build_model(pb)
                .solve_with_callback(|progress| progress.incumbent_info().is_none())
                .config
        })
        .expect("ILP checker reconstruction should succeed");
    let mut merged = MinimalBlame::new();
    for desc in sol.minimal_blame().iter() {
        merged.push((*desc).clone());
    }
    for violation in check_group_lists(params, colloscope) {
        merged.push(ConstraintDesc::from(violation));
    }
    merged.into_vec().into_iter().collect()
}

fn ilp_check_blame(params: &Parameters, colloscope: &Colloscope) -> HashSet<ConstraintDesc> {
    let fixed = fixed_all_group_lists(params, colloscope);
    let fixed_ids: BTreeSet<GroupListId> = fixed.keys().copied().collect();
    let model = common::build_legacy_model(params, &fixed);
    ilp_check_blame_with_model(&model, params, colloscope, &fixed_ids)
}

fn assert_oracle1_matches(label: &str, params: &Parameters, colloscope: &Colloscope) {
    let evaluator = ColloscopeEvaluator::new(params);
    let eval_blame: HashSet<ConstraintDesc> = evaluator.check(colloscope).iter().cloned().collect();
    let mut scratch = evaluator.new_scratch();
    let scratch_blame: HashSet<ConstraintDesc> = evaluator
        .check_with_scratch(colloscope, &mut scratch)
        .iter()
        .cloned()
        .collect();
    assert_eq!(
        eval_blame, scratch_blame,
        "[{label}] check() vs check_with_scratch() mismatch"
    );

    let ilp_blame = ilp_check_blame(params, colloscope);
    assert_eq!(
        eval_blame,
        ilp_blame,
        "[{label}] Oracle 1 mismatch!\n  only in evaluator: {:?}\n  only in ILP: {:?}",
        eval_blame.difference(&ilp_blame).collect::<Vec<_>>(),
        ilp_blame.difference(&eval_blame).collect::<Vec<_>>(),
    );
}

/// Verify parity between `ColloscopeEvaluator` (multi-list IR with subset evaluation)
/// and `group_list_checker` (single-list / all-lists `build_group_lists_ir`).
fn assert_oracle2_matches(label: &str, params: &Parameters, colloscope: &Colloscope) {
    let evaluator = ColloscopeEvaluator::new(params);
    let mut scratch = evaluator.new_scratch();

    let eval_all: HashSet<GroupListViolation> = evaluator
        .check_group_lists_violations_with_scratch(colloscope, &mut scratch)
        .into_iter()
        .collect();
    let checker_all: HashSet<GroupListViolation> =
        check_group_lists(params, colloscope).into_iter().collect();
    assert_eq!(
        eval_all, checker_all,
        "[{label}] Oracle 2 check_group_lists_violations mismatch"
    );

    let eval_all_blame: HashSet<ConstraintDesc> = evaluator
        .check_group_lists_with_scratch(colloscope, &mut scratch)
        .iter()
        .cloned()
        .collect();
    let mut checker_all_blame_mb = MinimalBlame::new();
    for v in &checker_all {
        checker_all_blame_mb.push(ConstraintDesc::from(v.clone()));
    }
    let checker_all_blame: HashSet<ConstraintDesc> = checker_all_blame_mb.iter().cloned().collect();
    assert_eq!(
        eval_all_blame, checker_all_blame,
        "[{label}] Oracle 2 check_group_lists MinimalBlame mismatch"
    );

    for gl_id in params.group_lists.group_list_map.keys() {
        let eval_one: HashSet<GroupListViolation> = evaluator
            .check_group_list_violations_with_scratch(colloscope, gl_id, &mut scratch)
            .into_iter()
            .collect();
        let checker_one: HashSet<GroupListViolation> = check_group_list(params, colloscope, gl_id)
            .into_iter()
            .collect();
        assert_eq!(
            eval_one, checker_one,
            "[{label}] Oracle 2 check_group_list_violations mismatch for {gl_id:?}"
        );

        let eval_one_blame: HashSet<ConstraintDesc> = evaluator
            .check_group_list_with_scratch(colloscope, gl_id, &mut scratch)
            .iter()
            .cloned()
            .collect();
        let mut checker_one_mb = MinimalBlame::new();
        for v in &checker_one {
            checker_one_mb.push(ConstraintDesc::from(v.clone()));
        }
        let checker_one_blame: HashSet<ConstraintDesc> = checker_one_mb.iter().cloned().collect();
        assert_eq!(
            eval_one_blame, checker_one_blame,
            "[{label}] Oracle 2 check_group_list MinimalBlame mismatch for {gl_id:?}"
        );
    }

    // Unknown group list returns empty for both.
    let bogus = unsafe { GroupListId::new(999_999) };
    assert!(evaluator.check_group_list(colloscope, bogus).is_empty());
    assert!(
        evaluator
            .check_group_list_violations(colloscope, bogus)
            .is_empty()
    );
    assert!(check_group_list(params, colloscope, bogus).is_empty());
}

fn assert_oracle3_incompats_matches(label: &str, params: &Parameters, colloscope: &Colloscope) {
    let evaluator = ColloscopeEvaluator::new(params);
    let eval_incompats: BTreeSet<(StudentId, IncompatId, GlobalWeek)> = evaluator
        .check(colloscope)
        .iter()
        .filter_map(|desc| match desc {
            ConstraintDesc::Level1(
                StructuralConstraint::IncompatSaturated {
                    student,
                    incompat,
                    week,
                    ..
                }
                | StructuralConstraint::IncompatNonSaturated {
                    student,
                    incompat,
                    week,
                    ..
                },
            ) => Some((*student, *incompat, *week)),
            _ => None,
        })
        .collect();

    let state_incompats: BTreeSet<(StudentId, IncompatId, GlobalWeek)> = colloscope
        .all_incompat_violations(params)
        .into_iter()
        .flat_map(|((_slot_id, week_id), violations)| {
            let gw = GlobalWeek(
                params
                    .weeks
                    .global_week_position(&params.periods, week_id)
                    .expect("week_id valid"),
            );
            violations.into_iter().filter_map(move |v| {
                (v.level == IncompatLevel::Hard).then_some((v.student, v.incompat, gw))
            })
        })
        .collect();

    assert_eq!(
        eval_incompats, state_incompats,
        "[{label}] Oracle 3 Hard incompat violations mismatch"
    );
}

fn assert_oracle4_solve_matches(
    label: &str,
    params: &Parameters,
    fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    expect_valid_fixed_groups: bool,
) -> Option<(f64, Colloscope, HashMap<ObjectiveTag, f64>)> {
    let solver = ColloCbcSolver::new();

    // Path A: `build_model` (canonical IR -> specialize -> `lower_to_modeler_model`).
    let modeler_model = common::build_legacy_model(params, fixed_group_lists);
    let modeler_sol = modeler_model.solve(&solver);

    // Path B: direct `lower_to_ilp_problem` (canonical IR -> specialize -> pure `collomatique_ilp::Problem`).
    let ir = build_ir(params, BuildMode::Full);
    let spec = specialize_for_fixed_group_lists(&ir, params, fixed_group_lists);
    let ilp_problem = lower_to_ilp_problem(&spec).expect("direct ILP lowering should succeed");
    let ilp_sol = solver.build_model(&ilp_problem).solve();

    assert_eq!(
        modeler_sol.is_some(),
        ilp_sol.is_some(),
        "[{label}] Oracle 4 feasibility mismatch (modeler={}, direct_ilp={})",
        modeler_sol.is_some(),
        ilp_sol.is_some(),
    );

    let (modeler_fs, ilp_cfg) = match (modeler_sol, ilp_sol) {
        (Some(m), Some(i)) => (m, i),
        (None, None) => return None,
        _ => unreachable!(),
    };

    let modeler_data = modeler_fs.get_data();
    let modeler_obj = modeler_fs.into_solution().eval();
    let ilp_obj = ilp_cfg.eval();

    assert!(
        (modeler_obj - ilp_obj).abs() < 1e-4,
        "[{label}] Oracle 4 optimal objective mismatch: modeler={modeler_obj}, direct_ilp={ilp_obj}"
    );

    if !expect_valid_fixed_groups {
        return Some((modeler_obj, Colloscope::default(), HashMap::new()));
    }

    let colloscope = build_colloscope(params, &modeler_data, fixed_group_lists)
        .expect("reconstructing Colloscope from modeler optimal solution should succeed");

    let eval_full = ColloscopeEvaluator::new_with_mode(params, BuildMode::Full);
    let blame = eval_full.check(&colloscope);
    assert!(
        blame.is_empty(),
        "[{label}] modeler optimal solution must have zero constraint violations, got: {:?}",
        blame.iter().collect::<Vec<_>>()
    );

    let eval_obj = eval_full.eval_objective(&colloscope);
    assert!(
        (eval_obj - modeler_obj).abs() < 1e-4,
        "[{label}] ColloscopeEvaluator::eval_objective ({eval_obj}) != CBC optimal ({modeler_obj})"
    );

    let by_tag = eval_full.eval_objective_by_tag(&colloscope);
    let tag_sum: f64 = by_tag.values().sum();
    assert!(
        (tag_sum - eval_obj).abs() < 1e-6,
        "[{label}] sum of eval_objective_by_tag ({tag_sum}) != eval_objective ({eval_obj})"
    );

    // Also decode the direct `lower_to_ilp_problem` solution and verify 0 violations + matching objective.
    let mut ilp_base_data = ConfigData::new();
    for (var, _) in spec.base_vars() {
        let val = ilp_cfg
            .get(IlpVar::Base(var.clone()))
            .expect("base var present in direct ILP solution");
        ilp_base_data = ilp_base_data.set(var.clone(), val);
    }
    let ilp_colloscope = build_colloscope(params, &ilp_base_data, fixed_group_lists)
        .expect("reconstructing Colloscope from direct ILP optimal solution should succeed");
    let ilp_blame = eval_full.check(&ilp_colloscope);
    assert!(
        ilp_blame.is_empty(),
        "[{label}] direct ILP optimal solution must have zero constraint violations, got: {:?}",
        ilp_blame.iter().collect::<Vec<_>>()
    );
    let ilp_eval_obj = eval_full.eval_objective(&ilp_colloscope);
    assert!(
        (ilp_eval_obj - ilp_obj).abs() < 1e-4,
        "[{label}] ColloscopeEvaluator::eval_objective ({ilp_eval_obj}) != direct ILP optimal ({ilp_obj})"
    );

    Some((modeler_obj, colloscope, by_tag))
}

// ===========================================================================
// Oracle 1, 2, 3 on examples/* and tests/fixtures/*
// ===========================================================================

#[test]
fn oracle1_oracle2_oracle3_on_examples_and_all_fixtures() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut files = load_collomatique_files(manifest.join("../../examples"));
    files.extend(load_collomatique_files(manifest.join("tests/fixtures")));
    assert!(!files.is_empty());

    for (name, inner) in files {
        let params = &inner.params;
        // All 3 variants below share the exact same Parameters and group-list placements,
        // so build the ILP model and ColloscopeEvaluator ONCE per document and reuse
        // both (also verifying zero-rebuild ColloscopeEvalScratch reuse across edits!).
        let fixed = fixed_all_group_lists(params, &inner.colloscope);
        let fixed_ids: BTreeSet<GroupListId> = fixed.keys().copied().collect();
        let ilp_model = common::build_legacy_model(params, &fixed);
        let evaluator = ColloscopeEvaluator::new(params);
        let mut scratch = evaluator.new_scratch();

        // Build empty-interrogations variant (keeps group lists).
        let mut empty_interrogs = Colloscope::default();
        for (gl_id, placements) in inner.colloscope.group_lists_iter() {
            empty_interrogs.set_group_list(gl_id, placements.clone());
        }

        // Build perturbed-interrogations variant (add group 0 and 1 to first few possible cells).
        let mut perturbed = inner.colloscope.clone();
        let mut touched = 0usize;
        'outer: for (slot_id, _) in params.slots.all_slots() {
            for (_pid, week_id, _wdesc) in params.walk_weeks() {
                if params.is_interrogation_possible(*slot_id, week_id) {
                    let mut groups = perturbed
                        .interrogation(*slot_id, week_id)
                        .cloned()
                        .unwrap_or_default();
                    let gl_count = params
                        .weeks
                        .find_week(week_id)
                        .and_then(|w| {
                            collomatique_constraints_colloscopes::tools::group_list_for_slot(
                                params,
                                w.period_id,
                                *slot_id,
                            )
                        })
                        .and_then(|gl_id| params.group_lists.group_list_map.get(&gl_id))
                        .map_or(0, |gl| gl.params().group_names.len());
                    if gl_count > 0 {
                        groups.insert(0);
                        if gl_count > 1 {
                            groups.insert(1);
                        }
                        perturbed.set_interrogation(*slot_id, week_id, groups);
                        touched += 1;
                        if touched >= 8 {
                            break 'outer;
                        }
                    }
                }
            }
        }

        assert_oracle2_matches(&format!("{name} (as-is)"), params, &inner.colloscope);

        for (variant_label, collo) in [
            ("as-is", &inner.colloscope),
            ("empty interrogs", &empty_interrogs),
            ("perturbed", &perturbed),
        ] {
            let label = format!("{name} ({variant_label})");
            let eval_blame: HashSet<ConstraintDesc> = evaluator
                .check_with_scratch(collo, &mut scratch)
                .iter()
                .cloned()
                .collect();
            let ilp_blame = ilp_check_blame_with_model(&ilp_model, params, collo, &fixed_ids);
            assert_eq!(
                eval_blame,
                ilp_blame,
                "[{label}] Oracle 1 mismatch!\n  only in evaluator: {:?}\n  only in ILP: {:?}",
                eval_blame.difference(&ilp_blame).collect::<Vec<_>>(),
                ilp_blame.difference(&eval_blame).collect::<Vec<_>>(),
            );
            assert_oracle3_incompats_matches(&label, params, collo);
        }
    }
}

// ===========================================================================
// Oracle 1 & 2 on synthetic edge-case fixtures covering EVERY family
// ===========================================================================

#[test]
fn oracle1_and_oracle2_synthetic_all_families_and_edge_cases() {
    let mut app = AppState::new(Data::new());

    let p0 = add_period(&mut app, None);
    let p1 = add_period(&mut app, Some(p0));

    let mut weeks = Vec::new();
    for (p, interrogs) in [
        (p0, [true, false, true].as_slice()),
        (p1, [true, true, true, true].as_slice()),
    ] {
        let mut prev = None;
        for &has_int in interrogs {
            let w = add_week(&mut app, p, prev, has_int);
            weeks.push(w);
            prev = Some(w);
        }
    }

    let mut students = Vec::new();
    for _ in 0..5 {
        let s = apply_new!(
            app,
            Op::Student(StudentOp::Add(Student::default())),
            NewId::StudentId,
            "student"
        );
        students.push(s);
    }

    let subj_ep = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            None,
            make_subject(
                "EP",
                1..=2,
                1..=2,
                SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(2),
                },
            ),
        )),
        NewId::SubjectId,
        "subj_ep"
    );
    let subj_blk = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(subj_ep),
            make_subject(
                "BLK",
                1..=2,
                1..=1,
                SubjectPeriodicity::OnceForEveryBlockOfWeeks {
                    weeks_per_block: nz(2),
                    minimum_week_separation: nz(1),
                },
            ),
        )),
        NewId::SubjectId,
        "subj_blk"
    );
    let mut subj_aiy_def = make_subject(
        "AIY",
        1..=2,
        1..=1,
        SubjectPeriodicity::AmountInYear {
            interrogation_count_in_year: ner_u32(1..=2),
            minimum_week_separation: 1,
        },
    );
    subj_aiy_def.excluded_periods.insert(p0);
    let subj_aiy = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(Some(subj_blk), subj_aiy_def)),
        NewId::SubjectId,
        "subj_aiy"
    );
    let subj_arb = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(subj_aiy),
            make_subject(
                "ARB",
                1..=2,
                1..=1,
                SubjectPeriodicity::AmountForEveryArbitraryBlock {
                    blocks: vec![
                        WeekBlock {
                            delay_in_weeks: 1,
                            size_in_weeks: nz(2),
                            interrogation_count_in_block: ner_u32(1..=1),
                        },
                        WeekBlock {
                            delay_in_weeks: 1,
                            size_in_weeks: nz(2),
                            interrogation_count_in_block: ner_u32(0..=1),
                        },
                    ],
                    minimum_week_separation: 1,
                },
            ),
        )),
        NewId::SubjectId,
        "subj_arb"
    );

    let all_subjs = BTreeSet::from([subj_ep, subj_blk, subj_aiy, subj_arb]);
    let t0 = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: all_subjs.clone(),
        })),
        NewId::TeacherId,
        "t0"
    );
    let t1 = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: all_subjs,
        })),
        NewId::TeacherId,
        "t1"
    );

    // Slots: overlap Monday 10:00 between ep_s0 and blk_s0!
    let ep_s0 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj_ep, t0, chrono::Weekday::Mon, 10, 0),
        )),
        NewId::SlotId,
        "ep_s0"
    );
    let ep_s1 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            Some(ep_s0),
            make_slot(subj_ep, t1, chrono::Weekday::Tue, 10, 0),
        )),
        NewId::SlotId,
        "ep_s1"
    );
    let blk_s0 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj_blk, t0, chrono::Weekday::Mon, 10, 0),
        )),
        NewId::SlotId,
        "blk_s0"
    );
    let blk_s1 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            Some(blk_s0),
            make_slot(subj_blk, t1, chrono::Weekday::Wed, 14, 0),
        )),
        NewId::SlotId,
        "blk_s1"
    );
    let aiy_s0 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj_aiy, t0, chrono::Weekday::Thu, 10, 0),
        )),
        NewId::SlotId,
        "aiy_s0"
    );
    let _aiy_s1 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            Some(aiy_s0),
            make_slot(subj_aiy, t1, chrono::Weekday::Fri, 10, 0),
        )),
        NewId::SlotId,
        "aiy_s1"
    );
    let arb_s0 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj_arb, t0, chrono::Weekday::Wed, 10, 0),
        )),
        NewId::SlotId,
        "arb_s0"
    );

    let gl_main = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("Main", 2, 3, 3))),
        NewId::GroupListId,
        "gl_main"
    );
    let gl_unassoc = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("Unassoc", 1, 2, 2))),
        NewId::GroupListId,
        "gl_unassoc"
    );

    // Assign s0..s3 to subjects, leave s4 unenrolled so s4 is non-concerned!
    let enrolled_03: BTreeSet<StudentId> = students[0..4].iter().copied().collect();
    for &p in &[p0, p1] {
        for &subj in &[subj_ep, subj_blk, subj_arb] {
            apply_ok!(
                app,
                Op::Assignment(AssignmentOp::SetRow(p, subj, enrolled_03.clone())),
                "assign"
            );
            apply_ok!(
                app,
                Op::GroupList(GroupListOp::AssignToSubject(p, subj, Some(gl_main))),
                "assoc"
            );
        }
        if p == p1 {
            apply_ok!(
                app,
                Op::Assignment(AssignmentOp::SetRow(p, subj_aiy, enrolled_03.clone())),
                "assign aiy"
            );
            apply_ok!(
                app,
                Op::GroupList(GroupListOp::AssignToSubject(p, subj_aiy, Some(gl_main))),
                "assoc aiy"
            );
        }
    }

    // Hard balancing options on subj_ep and subj_aiy
    apply_ok!(
        app,
        Op::Balancing(BalancingOp::SetSubject(
            subj_ep,
            Some(BalancingOptions {
                avoid_twice_in_a_row: Some(hard(())),
                year_teacher_rotation: true,
                period_teacher_rotation: true,
                teacher_rotation: Some(hard(())),
                slot_rotation: Some(hard(())),
            }),
        )),
        "bal ep"
    );
    apply_ok!(
        app,
        Op::Balancing(BalancingOp::SetSubject(
            subj_aiy,
            Some(BalancingOptions {
                avoid_twice_in_a_row: Some(hard(())),
                year_teacher_rotation: false,
                period_teacher_rotation: true,
                teacher_rotation: None,
                slot_rotation: None,
            }),
        )),
        "bal aiy"
    );

    // Hard limits
    apply_ok!(
        app,
        Op::Settings(SettingsOp::SetGlobal(Limits {
            max_interrogations_per_day: Some(hard(nz(1))),
            interrogations_per_week_max: Some(hard(2)),
            interrogations_per_week_min: Some(hard(1)),
        })),
        "limits"
    );

    // Hard subject pairings: all 4 polarities
    for (a_have, c_have) in [(true, true), (true, false), (false, true), (false, false)] {
        apply_new!(
            app,
            Op::Pairing(PairingOp::Add(
                PairingRule::new(
                    RulePart {
                        subject_id: subj_ep,
                        should_have: a_have,
                    },
                    RulePart {
                        subject_id: subj_blk,
                        should_have: c_have,
                    },
                    BTreeSet::new(),
                    false,
                )
                .unwrap(),
            )),
            NewId::PairingRuleId,
            "subj pairing"
        );
    }

    // Hard slot pairings: max_groups == 2 (ep_s0 -> ep_s1) and max_groups == 1 (blk_s0 -> blk_s1)
    for (s_a, s_b) in [(ep_s0, ep_s1), (blk_s0, blk_s1)] {
        for (a_have, c_have) in [(true, true), (true, false), (false, true), (false, false)] {
            apply_new!(
                app,
                Op::SlotPairing(SlotPairingOp::Add(
                    SlotPairingRule::new(
                        SlotRulePart {
                            slot_id: s_a,
                            should_have: a_have,
                        },
                        SlotRulePart {
                            slot_id: s_b,
                            should_have: c_have,
                        },
                        BTreeSet::new(),
                        false,
                    )
                    .unwrap(),
                )),
                NewId::SlotPairingRuleId,
                "slot pairing"
            );
        }
    }

    // Hard saturated & non-saturated incompats
    apply_new!(
        app,
        Op::Incompat(IncompatOp::Add(Incompatibility {
            subject_id: subj_ep,
            name: "Sat".into(),
            slots: vec![swd(chrono::Weekday::Mon, 10, 60)],
            minimum_free_slots: nz(1),
            week_pattern_id: None,
            level: IncompatLevel::Hard,
        })),
        NewId::IncompatId,
        "sat incompat"
    );
    apply_new!(
        app,
        Op::Incompat(IncompatOp::Add(Incompatibility {
            subject_id: subj_ep,
            name: "NonSat".into(),
            slots: vec![
                swd(chrono::Weekday::Mon, 10, 60),
                swd(chrono::Weekday::Tue, 10, 60),
                swd(chrono::Weekday::Wed, 10, 60),
            ],
            minimum_free_slots: nz(2),
            week_pattern_id: None,
            level: IncompatLevel::Hard,
        })),
        NewId::IncompatId,
        "nonsat incompat"
    );

    let params = app.get_data().get_inner_data().params.clone();

    // Build a colloscope with intentional violations across ALL families!
    let mut colloscope = Colloscope::default();
    colloscope.set_group_list(
        gl_main,
        BTreeMap::from([
            (students[0], 0),
            (students[1], 0),
            (students[2], 0),
            (students[4], 2),
        ]),
    );
    colloscope.set_group_list(gl_unassoc, BTreeMap::from([(students[0], 0)]));

    for &w in &weeks {
        if params.is_interrogation_possible(ep_s0, w) {
            colloscope.set_interrogation(ep_s0, w, BTreeSet::from([0, 1]));
        }
        if params.is_interrogation_possible(ep_s1, w) {
            colloscope.set_interrogation(ep_s1, w, BTreeSet::from([0]));
        }
        if params.is_interrogation_possible(blk_s0, w) {
            colloscope.set_interrogation(blk_s0, w, BTreeSet::from([0, 1]));
        }
        if params.is_interrogation_possible(aiy_s0, w) {
            colloscope.set_interrogation(aiy_s0, w, BTreeSet::from([0]));
        }
        if params.is_interrogation_possible(arb_s0, w) {
            colloscope.set_interrogation(arb_s0, w, BTreeSet::from([0]));
        }
    }

    assert_oracle1_matches("rich_all_families", &params, &colloscope);
    assert_oracle2_matches("rich_all_families", &params, &colloscope);
    assert_oracle3_incompats_matches("rich_all_families", &params, &colloscope);

    // Out-of-range group index + 0-group list specifically for Oracle 2!
    let gl_zero = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("Zero", 1, 2, 0))),
        NewId::GroupListId,
        "gl_zero"
    );
    let subj_zero = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(subj_arb),
            make_subject(
                "ZeroSubj",
                1..=2,
                1..=1,
                SubjectPeriodicity::AmountInYear {
                    interrogation_count_in_year: ner_u32(0..=1),
                    minimum_week_separation: 0,
                },
            ),
        )),
        NewId::SubjectId,
        "subj_zero"
    );
    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(
            p0,
            subj_zero,
            BTreeSet::from([students[0]]),
        )),
        "assign zero"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(p0, subj_zero, Some(gl_zero))),
        "assoc zero"
    );

    let params_zero = app.get_data().get_inner_data().params.clone();
    let mut collo_oob = colloscope.clone();
    collo_oob.set_group_list(
        gl_main,
        BTreeMap::from([(students[0], 99), (students[1], 2), (students[4], 99)]),
    );
    collo_oob.set_group_list(
        gl_zero,
        BTreeMap::from([(students[0], 0), (students[4], 7)]),
    );
    assert_oracle2_matches("oob_and_zero_group_list", &params_zero, &collo_oob);

    let eval_zero = ColloscopeEvaluator::new(&params_zero);
    let zero_viols: HashSet<_> = eval_zero
        .check_group_list_violations(&collo_oob, gl_zero)
        .into_iter()
        .collect();
    assert!(zero_viols.contains(&GroupListViolation::StudentHasGroup {
        student: students[0],
        group_list: gl_zero,
    }));
    assert!(
        !zero_viols.contains(&GroupListViolation::StudentNotConcerned {
            student: students[0],
            group_list: gl_zero,
        })
    );
    assert!(
        zero_viols.contains(&GroupListViolation::StudentNotConcerned {
            student: students[4],
            group_list: gl_zero,
        })
    );
}

#[test]
fn oracle1_level0_infeasible_variants() {
    let mut app = AppState::new(Data::new());
    let p0 = add_period(&mut app, None);
    let w0 = add_week(&mut app, p0, None, true);
    let w1 = add_week(&mut app, p0, Some(w0), true);
    let _w2 = add_week(&mut app, p0, Some(w1), true);

    let s0 = apply_new!(
        app,
        Op::Student(StudentOp::Add(Student::default())),
        NewId::StudentId,
        "s0"
    );
    let gl = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("GL", 1, 2, 1))),
        NewId::GroupListId,
        "gl"
    );

    // 1. ExactlyPeriodic(4) with only 3 weeks
    let subj1 = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            None,
            make_subject(
                "EP4",
                1..=2,
                1..=1,
                SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(4),
                },
            ),
        )),
        NewId::SubjectId,
        "subj1"
    );
    // 2. OnceForEveryBlockOfWeeks(2) with 3 weeks (3 % 2 != 0)
    let subj2 = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(subj1),
            make_subject(
                "BLK2",
                1..=2,
                1..=1,
                SubjectPeriodicity::OnceForEveryBlockOfWeeks {
                    weeks_per_block: nz(2),
                    minimum_week_separation: nz(1),
                },
            ),
        )),
        NewId::SubjectId,
        "subj2"
    );
    // 3. AmountInYear(1..=1, sep=0) with NO slots + hard avoid_twice
    let subj3 = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(subj2),
            make_subject(
                "AIY_NOSLOT",
                1..=2,
                1..=1,
                SubjectPeriodicity::AmountInYear {
                    interrogation_count_in_year: ner_u32(1..=1),
                    minimum_week_separation: 0,
                },
            ),
        )),
        NewId::SubjectId,
        "subj3"
    );
    // 4. Single-teacher hard avoid_twice on ExactlyPeriodic(1)
    let subj4 = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(subj3),
            make_subject(
                "SINGLE_T_HARD",
                1..=2,
                1..=1,
                SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(1),
                },
            ),
        )),
        NewId::SubjectId,
        "subj4"
    );
    let t0 = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: BTreeSet::from([subj4]),
        })),
        NewId::TeacherId,
        "t0"
    );
    apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj4, t0, chrono::Weekday::Mon, 10, 0),
        )),
        NewId::SlotId,
        "slot4"
    );

    for &subj in &[subj1, subj2, subj3, subj4] {
        apply_ok!(
            app,
            Op::Assignment(AssignmentOp::SetRow(p0, subj, BTreeSet::from([s0]))),
            "assign"
        );
        apply_ok!(
            app,
            Op::GroupList(GroupListOp::AssignToSubject(p0, subj, Some(gl))),
            "assoc"
        );
    }
    apply_ok!(
        app,
        Op::Balancing(BalancingOp::SetSubject(
            subj3,
            Some(BalancingOptions {
                avoid_twice_in_a_row: Some(hard(())),
                year_teacher_rotation: false,
                period_teacher_rotation: false,
                teacher_rotation: None,
                slot_rotation: None,
            }),
        )),
        "bal3"
    );
    apply_ok!(
        app,
        Op::Balancing(BalancingOp::SetSubject(
            subj4,
            Some(BalancingOptions {
                avoid_twice_in_a_row: Some(hard(())),
                year_teacher_rotation: false,
                period_teacher_rotation: false,
                teacher_rotation: None,
                slot_rotation: None,
            }),
        )),
        "bal4"
    );

    let params = app.get_data().get_inner_data().params.clone();
    let mut colloscope = Colloscope::default();
    colloscope.set_group_list(gl, BTreeMap::from([(s0, 0)]));

    assert_oracle1_matches("level0_infeasible_variants", &params, &colloscope);
    let fixed = fixed_all_group_lists(&params, &colloscope);
    let res = assert_oracle4_solve_matches("level0_infeasible_variants", &params, &fixed, true);
    assert!(res.is_none());
}

// ===========================================================================
// Oracle 3: Dedicated Hard vs Soft vs NotEnforced Incompatibilities with Overrides
// ===========================================================================

#[test]
fn oracle3_incompats_hard_soft_not_enforced_and_overrides() {
    let mut app = AppState::new(Data::new());
    let p0 = add_period(&mut app, None);
    let p1 = add_period(&mut app, Some(p0));
    let w0 = add_week(&mut app, p0, None, true);
    let w1 = add_week(&mut app, p1, None, true);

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
                1..=2,
                1..=2,
                SubjectPeriodicity::AmountInYear {
                    interrogation_count_in_year: ner_u32(0..=4),
                    minimum_week_separation: 0,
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
    let sl0 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj, t0, chrono::Weekday::Mon, 10, 0),
        )),
        NewId::SlotId,
        "sl0"
    );
    let sl1 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            Some(sl0),
            make_slot(subj, t0, chrono::Weekday::Tue, 10, 0),
        )),
        NewId::SlotId,
        "sl1"
    );
    let _sl2 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            Some(sl1),
            make_slot(subj, t0, chrono::Weekday::Wed, 10, 0),
        )),
        NewId::SlotId,
        "sl2"
    );
    let gl = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("GL", 1, 2, 2))),
        NewId::GroupListId,
        "gl"
    );
    for &p in &[p0, p1] {
        apply_ok!(
            app,
            Op::Assignment(AssignmentOp::SetRow(p, subj, BTreeSet::from([s0, s1]))),
            "assign"
        );
        apply_ok!(
            app,
            Op::GroupList(GroupListOp::AssignToSubject(p, subj, Some(gl))),
            "assoc"
        );
    }

    let inc_sat = apply_new!(
        app,
        Op::Incompat(IncompatOp::Add(Incompatibility {
            subject_id: subj,
            name: "Sat".into(),
            slots: vec![swd(chrono::Weekday::Mon, 10, 60)],
            minimum_free_slots: nz(1),
            week_pattern_id: None,
            level: IncompatLevel::Hard,
        })),
        NewId::IncompatId,
        "inc_sat"
    );
    apply_ok!(
        app,
        Op::Incompat(IncompatOp::SetOverride(
            p1,
            s0,
            inc_sat,
            Some(IncompatLevel::Soft),
        )),
        "ov1"
    );
    apply_ok!(
        app,
        Op::Incompat(IncompatOp::SetOverride(
            p0,
            s1,
            inc_sat,
            Some(IncompatLevel::NotEnforced),
        )),
        "ov2"
    );

    let inc_nonsat = apply_new!(
        app,
        Op::Incompat(IncompatOp::Add(Incompatibility {
            subject_id: subj,
            name: "NonSat".into(),
            slots: vec![
                swd(chrono::Weekday::Mon, 10, 60),
                swd(chrono::Weekday::Tue, 10, 60),
                swd(chrono::Weekday::Wed, 10, 60),
            ],
            minimum_free_slots: nz(2),
            week_pattern_id: None,
            level: IncompatLevel::Soft,
        })),
        NewId::IncompatId,
        "inc_nonsat"
    );
    apply_ok!(
        app,
        Op::Incompat(IncompatOp::SetOverride(
            p0,
            s0,
            inc_nonsat,
            Some(IncompatLevel::Hard),
        )),
        "ov3"
    );

    let params = app.get_data().get_inner_data().params.clone();
    let mut colloscope = Colloscope::default();
    colloscope.set_group_list(gl, BTreeMap::from([(s0, 0), (s1, 1)]));
    for &w in &[w0, w1] {
        colloscope.set_interrogation(sl0, w, BTreeSet::from([0, 1]));
        colloscope.set_interrogation(sl1, w, BTreeSet::from([0, 1]));
    }

    assert_oracle1_matches("incompats_overrides", &params, &colloscope);
    assert_oracle3_incompats_matches("incompats_overrides", &params, &colloscope);
}

// ===========================================================================
// Oracle 4: CBC Solve Equivalence (Fixed, Free, Mixed, Invalid-Fixed, All Soft Objectives)
// ===========================================================================

fn build_multi_objective_fixture(
    periodicity_a: SubjectPeriodicity,
    soft_incompat_saturated: bool,
    enable_soft_pairings: bool,
    enable_soft_limits: bool,
    enable_soft_balancing: bool,
) -> (Parameters, GroupListId, GroupListId, Vec<StudentId>) {
    let mut app = AppState::new(Data::new());
    let p0 = add_period(&mut app, None);
    let mut prev = None;
    for _ in 0..4 {
        let w = add_week(&mut app, p0, prev, true);
        prev = Some(w);
    }

    let mut students = Vec::new();
    for _ in 0..4 {
        let s = apply_new!(
            app,
            Op::Student(StudentOp::Add(Student::default())),
            NewId::StudentId,
            "student"
        );
        students.push(s);
    }

    let subj_a = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            None,
            make_subject("SubjA", 1..=2, 1..=2, periodicity_a),
        )),
        NewId::SubjectId,
        "subj_a"
    );
    let subj_b = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(subj_a),
            make_subject(
                "SubjB",
                1..=2,
                1..=1,
                SubjectPeriodicity::ExactlyPeriodic {
                    periodicity_in_weeks: nz(2),
                },
            ),
        )),
        NewId::SubjectId,
        "subj_b"
    );

    let both_subjs = BTreeSet::from([subj_a, subj_b]);
    let t0 = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: both_subjs.clone(),
        })),
        NewId::TeacherId,
        "t0"
    );
    let t1 = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: both_subjs,
        })),
        NewId::TeacherId,
        "t1"
    );

    let a_s0 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj_a, t0, chrono::Weekday::Mon, 10, 3),
        )),
        NewId::SlotId,
        "a_s0"
    );
    let a_s1 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            Some(a_s0),
            make_slot(subj_a, t1, chrono::Weekday::Mon, 14, 7),
        )),
        NewId::SlotId,
        "a_s1"
    );
    let b_s0 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj_b, t0, chrono::Weekday::Tue, 10, 5),
        )),
        NewId::SlotId,
        "b_s0"
    );
    let b_s1 = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            Some(b_s0),
            make_slot(subj_b, t1, chrono::Weekday::Wed, 10, 11),
        )),
        NewId::SlotId,
        "b_s1"
    );

    let gl_a = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("GL_A", 2, 2, 2))),
        NewId::GroupListId,
        "gl_a"
    );
    let gl_b = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("GL_B", 2, 2, 2))),
        NewId::GroupListId,
        "gl_b"
    );

    let all_students: BTreeSet<StudentId> = students.iter().copied().collect();
    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(p0, subj_a, all_students.clone())),
        "a"
    );
    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(p0, subj_b, all_students)),
        "b"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(p0, subj_a, Some(gl_a))),
        "assoc a"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(p0, subj_b, Some(gl_b))),
        "assoc b"
    );

    if soft_incompat_saturated {
        apply_new!(
            app,
            Op::Incompat(IncompatOp::Add(Incompatibility {
                subject_id: subj_a,
                name: "SoftSat".into(),
                slots: vec![
                    swd(chrono::Weekday::Mon, 10, 60),
                    swd(chrono::Weekday::Mon, 14, 60),
                ],
                minimum_free_slots: nz(2),
                week_pattern_id: None,
                level: IncompatLevel::Soft,
            })),
            NewId::IncompatId,
            "soft sat"
        );
    } else {
        apply_new!(
            app,
            Op::Incompat(IncompatOp::Add(Incompatibility {
                subject_id: subj_a,
                name: "SoftNonSat".into(),
                slots: vec![
                    swd(chrono::Weekday::Mon, 10, 60),
                    swd(chrono::Weekday::Mon, 14, 60),
                    swd(chrono::Weekday::Tue, 10, 60),
                ],
                minimum_free_slots: nz(2),
                week_pattern_id: None,
                level: IncompatLevel::Soft,
            })),
            NewId::IncompatId,
            "soft nonsat"
        );
    }

    if enable_soft_limits {
        apply_ok!(
            app,
            Op::Settings(SettingsOp::SetGlobal(Limits {
                max_interrogations_per_day: Some(soft(nz(1))),
                interrogations_per_week_max: Some(soft(1)),
                interrogations_per_week_min: Some(soft(2)),
            })),
            "soft limits"
        );
    }

    if enable_soft_pairings {
        for (a_have, c_have) in [(true, true), (true, false), (false, true), (false, false)] {
            apply_new!(
                app,
                Op::Pairing(PairingOp::Add(
                    PairingRule::new(
                        RulePart {
                            subject_id: subj_a,
                            should_have: a_have,
                        },
                        RulePart {
                            subject_id: subj_b,
                            should_have: c_have,
                        },
                        BTreeSet::new(),
                        true,
                    )
                    .unwrap(),
                )),
                NewId::PairingRuleId,
                "soft subj pairing"
            );
        }
        for (s_a, s_b) in [(a_s0, a_s1), (b_s0, b_s1)] {
            for (a_have, c_have) in [(true, true), (true, false), (false, true), (false, false)] {
                apply_new!(
                    app,
                    Op::SlotPairing(SlotPairingOp::Add(
                        SlotPairingRule::new(
                            SlotRulePart {
                                slot_id: s_a,
                                should_have: a_have,
                            },
                            SlotRulePart {
                                slot_id: s_b,
                                should_have: c_have,
                            },
                            BTreeSet::new(),
                            true,
                        )
                        .unwrap(),
                    )),
                    NewId::SlotPairingRuleId,
                    "soft slot pairing"
                );
            }
        }
    }

    if enable_soft_balancing {
        apply_ok!(
            app,
            Op::Balancing(BalancingOp::SetSubject(
                subj_a,
                Some(BalancingOptions {
                    avoid_twice_in_a_row: Some(soft(())),
                    year_teacher_rotation: false,
                    period_teacher_rotation: false,
                    teacher_rotation: Some(soft(())),
                    slot_rotation: Some(soft(())),
                }),
            )),
            "soft bal a"
        );
        apply_ok!(
            app,
            Op::Balancing(BalancingOp::SetSubject(
                subj_b,
                Some(BalancingOptions {
                    avoid_twice_in_a_row: Some(soft(())),
                    year_teacher_rotation: false,
                    period_teacher_rotation: false,
                    teacher_rotation: Some(soft(())),
                    slot_rotation: Some(soft(())),
                }),
            )),
            "soft bal b"
        );
    }

    let params = app.get_data().get_inner_data().params.clone();
    (params, gl_a, gl_b, students)
}

#[test]
fn oracle4_fixed_free_mixed_and_invalid_fixed_group_lists() {
    let (params, gl_a, gl_b, students) = build_multi_objective_fixture(
        SubjectPeriodicity::ExactlyPeriodic {
            periodicity_in_weeks: nz(2),
        },
        true,
        true,
        true,
        true,
    );

    let mut base_collo = Colloscope::default();
    base_collo.set_group_list(
        gl_a,
        BTreeMap::from([
            (students[0], 0),
            (students[1], 0),
            (students[2], 1),
            (students[3], 1),
        ]),
    );
    base_collo.set_group_list(
        gl_b,
        BTreeMap::from([
            (students[0], 0),
            (students[1], 1),
            (students[2], 0),
            (students[3], 1),
        ]),
    );

    // 1. All fixed group lists
    let all_fixed = fixed_all_group_lists(&params, &base_collo);
    let (obj_fixed, _collo, by_tag) =
        assert_oracle4_solve_matches("all_fixed", &params, &all_fixed, true).unwrap();
    assert!(obj_fixed > 0.0, "expected non-trivial positive objective");
    for tag in [
        ObjectiveTag::InterrogationCost,
        ObjectiveTag::Incompat,
        ObjectiveTag::Limits,
        ObjectiveTag::SubjectPairing,
        ObjectiveTag::SlotPairing,
        ObjectiveTag::AvoidTwiceInARow,
        ObjectiveTag::TeacherRotation,
        ObjectiveTag::SlotRotation,
    ] {
        assert!(
            by_tag.contains_key(&tag),
            "expected ObjectiveTag::{tag:?} in eval_objective_by_tag"
        );
    }

    // 2. All free group lists
    let all_free = BTreeMap::new();
    let _ = assert_oracle4_solve_matches("all_free", &params, &all_free, true).unwrap();

    // 3. Mixed (gl_a fixed, gl_b free)
    let mixed = fixed_group_lists_subset(&params, &base_collo, &BTreeSet::from([gl_a]));
    let _ = assert_oracle4_solve_matches("mixed_gl_a_fixed", &params, &mixed, true).unwrap();

    // 4. Invalid fixed group lists (wrong group sizes: 3 in G0, 1 in G1, violates 2..=2!)
    // Must stay feasible because pure group-list constraints are filtered out on fixed lists!
    let mut invalid_but_schedulable = BTreeMap::new();
    invalid_but_schedulable.insert(
        gl_a,
        BTreeMap::from([
            (students[0], 0),
            (students[1], 0),
            (students[2], 0),
            (students[3], 1),
        ]),
    );
    invalid_but_schedulable.insert(
        gl_b,
        BTreeMap::from([
            (students[0], 0),
            (students[1], 1),
            (students[2], 0),
            (students[3], 1),
        ]),
    );
    let res = assert_oracle4_solve_matches(
        "invalid_fixed_sized_groups",
        &params,
        &invalid_but_schedulable,
        false,
    );
    assert!(
        res.is_some(),
        "invalid fixed group sizes must NOT make specialized schedule model infeasible"
    );

    // 5. Invalid fixed group list with out-of-range group index (treated as unplaced -> 0)
    let mut invalid_oob = invalid_but_schedulable.clone();
    invalid_oob.get_mut(&gl_a).unwrap().insert(students[3], 99);
    let res_oob = assert_oracle4_solve_matches("invalid_fixed_oob", &params, &invalid_oob, false);
    assert!(
        res_oob.is_none(),
        "out-of-range fixed group leaves enrolled student unplaced, making periodicity infeasible"
    );
}

#[test]
fn build_group_lists_ir_single_list_isolation_and_edge_cases() {
    let mut app = AppState::new(Data::new());
    let p0 = add_period(&mut app, None);
    let _w0 = add_week(&mut app, p0, None, true);

    let mut students = Vec::new();
    for _ in 0..4 {
        let s = apply_new!(
            app,
            Op::Student(StudentOp::Add(Student::default())),
            NewId::StudentId,
            "student"
        );
        students.push(s);
    }

    let make_ep_subject = |name: &str| {
        make_subject(
            name,
            1..=2,
            1..=1,
            SubjectPeriodicity::ExactlyPeriodic {
                periodicity_in_weeks: nz(1),
            },
        )
    };
    let subj_a = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(None, make_ep_subject("SubjA"))),
        NewId::SubjectId,
        "subj_a"
    );
    let subj_b = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(Some(subj_a), make_ep_subject("SubjB"))),
        NewId::SubjectId,
        "subj_b"
    );
    let subj_zero = apply_new!(
        app,
        Op::Subject(SubjectOp::AddAfter(
            Some(subj_b),
            make_ep_subject("SubjZero")
        )),
        NewId::SubjectId,
        "subj_zero"
    );

    let t0 = apply_new!(
        app,
        Op::Teacher(TeacherOp::Add(Teacher {
            desc: Default::default(),
            subjects: BTreeSet::from([subj_a, subj_b, subj_zero]),
        })),
        NewId::TeacherId,
        "t0"
    );
    let _sl_a = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj_a, t0, chrono::Weekday::Mon, 10, 0),
        )),
        NewId::SlotId,
        "sl_a"
    );
    let _sl_b = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj_b, t0, chrono::Weekday::Tue, 10, 0),
        )),
        NewId::SlotId,
        "sl_b"
    );
    let _sl_z = apply_new!(
        app,
        Op::Slot(SlotOp::AddAfter(
            None,
            make_slot(subj_zero, t0, chrono::Weekday::Wed, 10, 0),
        )),
        NewId::SlotId,
        "sl_z"
    );

    let gl_a = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("GL_A", 1, 2, 2))),
        NewId::GroupListId,
        "gl_a"
    );
    let gl_b = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("GL_B", 1, 2, 3))),
        NewId::GroupListId,
        "gl_b"
    );
    let gl_unused = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("GL_Unused", 1, 2, 2))),
        NewId::GroupListId,
        "gl_unused"
    );
    let gl_zero = apply_new!(
        app,
        Op::GroupList(GroupListOp::Add(make_group_list("GL_Zero", 1, 2, 0))),
        NewId::GroupListId,
        "gl_zero"
    );
    let unknown_gl = unsafe { GroupListId::new(999_999) };

    // s0, s1 -> subj_a (gl_a); s1, s2 -> subj_b (gl_b); s3 -> subj_zero (gl_zero); gl_unused unassociated.
    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(
            p0,
            subj_a,
            BTreeSet::from([students[0], students[1]]),
        )),
        "assign a"
    );
    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(
            p0,
            subj_b,
            BTreeSet::from([students[1], students[2]]),
        )),
        "assign b"
    );
    apply_ok!(
        app,
        Op::Assignment(AssignmentOp::SetRow(
            p0,
            subj_zero,
            BTreeSet::from([students[3]]),
        )),
        "assign zero"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(p0, subj_a, Some(gl_a))),
        "assoc a"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(p0, subj_b, Some(gl_b))),
        "assoc b"
    );
    apply_ok!(
        app,
        Op::GroupList(GroupListOp::AssignToSubject(p0, subj_zero, Some(gl_zero))),
        "assoc zero"
    );

    let params = app.get_data().get_inner_data().params.clone();

    // Confirm the full IR really emits ForbiddenGroup on this fixture so our
    // "no ForbiddenGroup" checks below are non-vacuous.
    let full_ir = build_ir(&params, BuildMode::CheckerOnly);
    assert!(
        full_ir.iter_constraints().any(|(_, _, desc)| matches!(
            desc,
            ConstraintDesc::Level1(StructuralConstraint::ForbiddenGroup { .. })
        )),
        "fixture must emit ForbiddenGroup in full IR"
    );

    let pure_gl_id = |desc: &ConstraintDesc| -> Option<GroupListId> {
        match desc {
            ConstraintDesc::Level1(
                StructuralConstraint::StudentHasGroup { group_list, .. }
                | StructuralConstraint::StudentInAtMostOneGroup { group_list, .. },
            )
            | ConstraintDesc::Level2(
                QualityConstraint::StudentsPerGroupMax { group_list, .. }
                | QualityConstraint::StudentsPerGroupForSubjectMax { group_list, .. },
            )
            | ConstraintDesc::Level3(
                ProgressiveConstraint::StudentsPerGroupMin { group_list, .. }
                | ProgressiveConstraint::StudentsPerGroupForSubjectMin { group_list, .. },
            )
            | ConstraintDesc::Level4(PreferenceConstraint::GroupFilledByAscendingOrder {
                group_list,
                ..
            }) => Some(*group_list),
            _ => None,
        }
    };

    // 1. gl_a: 2 concerned students * 2 groups = 4 base vars, only gl_a pure constraints, 0 objectives.
    let ir_a = build_group_lists_ir(&params, Some(gl_a));
    assert_eq!(ir_a.num_base_vars(), 4);
    assert_eq!(ir_a.num_objectives(), 0);
    for (var, _) in ir_a.base_vars() {
        match var {
            Var::StudentInGroup {
                group_list,
                student,
                ..
            } => {
                assert_eq!(*group_list, gl_a);
                assert!(*student == students[0] || *student == students[1]);
            }
            other => panic!("unexpected non-StudentInGroup var in gl_a IR: {other:?}"),
        }
    }
    assert!(ir_a.num_constraints() > 0);
    for (_, _, desc) in ir_a.iter_constraints() {
        assert_eq!(
            pure_gl_id(desc),
            Some(gl_a),
            "unexpected constraint in gl_a IR: {desc:?}"
        );
    }

    // 2. gl_b: 2 concerned students * 3 groups = 6 base vars, only gl_b pure constraints, 0 objectives.
    let ir_b = build_group_lists_ir(&params, Some(gl_b));
    assert_eq!(ir_b.num_base_vars(), 6);
    assert_eq!(ir_b.num_objectives(), 0);
    for (var, _) in ir_b.base_vars() {
        match var {
            Var::StudentInGroup {
                group_list,
                student,
                ..
            } => {
                assert_eq!(*group_list, gl_b);
                assert!(*student == students[1] || *student == students[2]);
            }
            other => panic!("unexpected non-StudentInGroup var in gl_b IR: {other:?}"),
        }
    }
    assert!(ir_b.num_constraints() > 0);
    for (_, _, desc) in ir_b.iter_constraints() {
        assert_eq!(
            pure_gl_id(desc),
            Some(gl_b),
            "unexpected constraint in gl_b IR: {desc:?}"
        );
    }

    // 3. gl_unused: 0 concerned students -> 0 base vars, 0 objectives, only gl_unused constraints;
    // placing a student produces StudentNotConcerned.
    let ir_unused = build_group_lists_ir(&params, Some(gl_unused));
    assert_eq!(ir_unused.num_base_vars(), 0);
    assert_eq!(ir_unused.num_objectives(), 0);
    for (_, _, desc) in ir_unused.iter_constraints() {
        assert_eq!(
            pure_gl_id(desc),
            Some(gl_unused),
            "unexpected constraint in gl_unused IR: {desc:?}"
        );
    }

    // 4. gl_zero: 0 groups -> 0 base vars, 0 objectives, exactly one StudentHasGroup for s3.
    let ir_zero = build_group_lists_ir(&params, Some(gl_zero));
    assert_eq!(ir_zero.num_base_vars(), 0);
    assert_eq!(ir_zero.num_objectives(), 0);
    assert_eq!(ir_zero.num_constraints(), 1);
    assert_eq!(
        ir_zero.constraints()[0].1,
        ConstraintDesc::Level1(StructuralConstraint::StudentHasGroup {
            student: students[3],
            group_list: gl_zero,
        })
    );

    // 5. unknown_gl: completely empty IR.
    let ir_unknown = build_group_lists_ir(&params, Some(unknown_gl));
    assert_eq!(ir_unknown.num_base_vars(), 0);
    assert_eq!(ir_unknown.num_extras(), 0);
    assert_eq!(ir_unknown.num_constraints(), 0);
    assert_eq!(ir_unknown.num_objectives(), 0);

    // 6. All-lists IR matches exact sum of isolated lists and has 0 objectives / no ForbiddenGroup.
    let ir_all = build_group_lists_ir(&params, None);
    assert_eq!(ir_all.num_base_vars(), 4 + 6);
    assert_eq!(
        ir_all.num_constraints(),
        ir_a.num_constraints()
            + ir_b.num_constraints()
            + ir_unused.num_constraints()
            + ir_zero.num_constraints()
    );
    assert_eq!(ir_all.num_objectives(), 0);
    for (_, _, desc) in ir_all.iter_constraints() {
        assert!(
            pure_gl_id(desc).is_some(),
            "unexpected non-pure constraint in all-lists IR: {desc:?}"
        );
    }

    // 7. End-to-end check on unassociated list, 0-group list, and unknown list.
    let mut colloscope = Colloscope::default();
    colloscope.set_group_list(gl_unused, BTreeMap::from([(students[0], 0)]));
    colloscope.set_group_list(
        gl_zero,
        BTreeMap::from([(students[3], 0), (students[0], 0)]),
    );
    colloscope.set_group_list(unknown_gl, BTreeMap::from([(students[0], 0)]));

    assert_eq!(
        check_group_list(&params, &colloscope, gl_unused),
        vec![GroupListViolation::StudentNotConcerned {
            student: students[0],
            group_list: gl_unused,
        }]
    );
    let zero_viols: HashSet<_> = check_group_list(&params, &colloscope, gl_zero)
        .into_iter()
        .collect();
    assert_eq!(
        zero_viols,
        HashSet::from([
            GroupListViolation::StudentHasGroup {
                student: students[3],
                group_list: gl_zero,
            },
            GroupListViolation::StudentNotConcerned {
                student: students[0],
                group_list: gl_zero,
            },
        ])
    );
    assert!(check_group_list(&params, &colloscope, unknown_gl).is_empty());
    assert_oracle2_matches("single_list_isolation_fixture", &params, &colloscope);
}

#[test]
fn oracle4_soft_nonsat_incompat_and_all_avoid_twice_soft_modes() {
    // 1. Non-saturated soft incompat (IncompatExcess) + OnceForEveryBlockOfWeeks soft avoid_twice
    let (params_blk, gl_a, gl_b, students) = build_multi_objective_fixture(
        SubjectPeriodicity::OnceForEveryBlockOfWeeks {
            weeks_per_block: nz(2),
            minimum_week_separation: nz(1),
        },
        false,
        false,
        false,
        true,
    );
    let fixed_blk = BTreeMap::from([
        (
            gl_a,
            BTreeMap::from([
                (students[0], 0),
                (students[1], 0),
                (students[2], 1),
                (students[3], 1),
            ]),
        ),
        (
            gl_b,
            BTreeMap::from([
                (students[0], 0),
                (students[1], 0),
                (students[2], 1),
                (students[3], 1),
            ]),
        ),
    ]);
    let (obj_blk, _, by_tag_blk) =
        assert_oracle4_solve_matches("soft_nonsat_block", &params_blk, &fixed_blk, true).unwrap();
    assert!(obj_blk > 0.0);
    assert!(by_tag_blk.contains_key(&ObjectiveTag::Incompat));
    assert!(by_tag_blk.contains_key(&ObjectiveTag::AvoidTwiceInARow));

    // 2. Recursive soft avoid_twice (AmountInYear with min_sep = 1 -> IsLastTeacherSeen!)
    let (params_rec, gl_a2, gl_b2, students2) = build_multi_objective_fixture(
        SubjectPeriodicity::AmountInYear {
            interrogation_count_in_year: ner_u32(3..=3),
            minimum_week_separation: 1,
        },
        false,
        false,
        false,
        true,
    );
    let fixed_rec = BTreeMap::from([
        (
            gl_a2,
            BTreeMap::from([
                (students2[0], 0),
                (students2[1], 0),
                (students2[2], 1),
                (students2[3], 1),
            ]),
        ),
        (
            gl_b2,
            BTreeMap::from([
                (students2[0], 0),
                (students2[1], 0),
                (students2[2], 1),
                (students2[3], 1),
            ]),
        ),
    ]);
    let (obj_rec, _, by_tag_rec) =
        assert_oracle4_solve_matches("soft_recursive_avoid_twice", &params_rec, &fixed_rec, true)
            .unwrap();
    assert!(obj_rec > 0.0);
    assert!(by_tag_rec.contains_key(&ObjectiveTag::AvoidTwiceInARow));
    assert!(by_tag_rec.contains_key(&ObjectiveTag::TeacherRotation));
    assert!(by_tag_rec.contains_key(&ObjectiveTag::SlotRotation));

    // 3. Subject pairing (true, false) when antecedent is NOT at_most_once_per_week
    // (AmountInYear with min_sep == 0 -> uses StudentHasInterrogationIn extra!)
    let (params_multi, gl_a3, gl_b3, students3) = build_multi_objective_fixture(
        SubjectPeriodicity::AmountInYear {
            interrogation_count_in_year: ner_u32(2..=3),
            minimum_week_separation: 0,
        },
        true,
        true,
        false,
        false,
    );
    let fixed_multi = BTreeMap::from([
        (
            gl_a3,
            BTreeMap::from([
                (students3[0], 0),
                (students3[1], 0),
                (students3[2], 1),
                (students3[3], 1),
            ]),
        ),
        (
            gl_b3,
            BTreeMap::from([
                (students3[0], 0),
                (students3[1], 0),
                (students3[2], 1),
                (students3[3], 1),
            ]),
        ),
    ]);
    let _ = assert_oracle4_solve_matches(
        "soft_pairing_not_at_most_once",
        &params_multi,
        &fixed_multi,
        true,
    )
    .unwrap();
}
