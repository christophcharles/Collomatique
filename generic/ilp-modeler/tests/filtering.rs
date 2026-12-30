use std::collections::{HashMap, HashSet};

use collomatique_ilp::linexpr::LinExpr;
use collomatique_ilp::solvers::{Solver, SolverModel, collo_highs::ColloHighsSolver};
use collomatique_ilp::{BuildError as IlpBuildError, Objective, ObjectiveSense, Variable};

use collomatique_ilp_modeler::{ConstraintSource, ExtraVar, InternalVar, Modeler, Var};

type B = String;
type E = String;
type C = String;

fn base(name: &str) -> Var<B, E> {
    Var::Base(name.to_string())
}
fn xtra(name: &str) -> Var<B, E> {
    Var::Extra(name.to_string())
}
fn ebase(name: &str) -> ExtraVar<B, E> {
    ExtraVar::Base(name.to_string())
}
fn eextra(name: &str) -> ExtraVar<B, E> {
    ExtraVar::Extra(name.to_string())
}

fn bset<const N: usize>(names: [&str; N]) -> HashSet<B> {
    names.iter().map(|s| s.to_string()).collect()
}

fn modeler_with_bases<'m>(names: &[&str]) -> Modeler<'m, B, E, C, (), String> {
    let mut vars = HashMap::new();
    for n in names {
        vars.insert(n.to_string(), Variable::binary());
    }
    Modeler::new(vars)
}

/// Declare an extra `name` defined by `name = sum(refs)`.
fn declare_sum(m: &mut Modeler<'_, B, E, C, (), String>, name: &str, refs: &[ExtraVar<B, E>]) {
    let refs: Vec<ExtraVar<B, E>> = refs.to_vec();
    m.declare_extra(name.to_string(), Variable::integer(), move |_f, _ctx, e| {
        let mut rhs = LinExpr::constant(0.0);
        for r in &refs {
            rhs = rhs + LinExpr::var(r.clone());
        }
        Ok(vec![LinExpr::var(ExtraVar::Extra(e)).eq(&rhs)])
    })
    .unwrap();
}

/// The dependency graph reflects the transitive *base* footprint of every
/// expanded extra: chains, pure extras and diamonds; and extras never
/// expanded are absent.
#[test]
fn dependency_graph_transitive_footprints() {
    let mut m = modeler_with_bases(&["b1", "b2", "b3", "b4"]);

    // e2 = b2 + b3 ; e1 = b1 + e2   (chain)
    declare_sum(&mut m, "e2", &[ebase("b2"), ebase("b3")]);
    declare_sum(&mut m, "e1", &[ebase("b1"), eextra("e2")]);
    // pe = b4   (pure extra)
    declare_sum(&mut m, "pe", &[ebase("b4")]);
    // da = b1 ; db1 = da ; db2 = da ; dtop = db1 + db2   (diamond over b1)
    declare_sum(&mut m, "da", &[ebase("b1")]);
    declare_sum(&mut m, "db1", &[eextra("da")]);
    declare_sum(&mut m, "db2", &[eextra("da")]);
    declare_sum(&mut m, "dtop", &[eextra("db1"), eextra("db2")]);
    // dead = b1   (declared but never referenced → not expanded)
    declare_sum(&mut m, "dead", &[ebase("b1")]);

    // One user constraint pulls in e1, pe and dtop.
    let expr = LinExpr::var(xtra("e1")) + LinExpr::var(xtra("pe")) + LinExpr::var(xtra("dtop"));
    m.add_constraint(expr.leq(&LinExpr::constant(10.0)), "use".into());

    let model = m.build(&()).unwrap();
    let g = model.dependency_graph();

    assert_eq!(*g.base_footprint(&"e2".to_string()), bset(["b2", "b3"]));
    assert_eq!(
        *g.base_footprint(&"e1".to_string()),
        bset(["b1", "b2", "b3"])
    );
    assert_eq!(*g.base_footprint(&"pe".to_string()), bset(["b4"]));
    // Diamond: b1 counted once through both db1 and db2.
    assert_eq!(*g.base_footprint(&"dtop".to_string()), bset(["b1"]));
    assert_eq!(*g.base_footprint(&"da".to_string()), bset(["b1"]));

    // `dead` was never expanded, so it has no footprint recorded.
    assert!(g.base_footprint(&"dead".to_string()).is_empty());

    // var_footprint works on the user-facing Var view.
    assert_eq!(g.var_footprint(&base("b1")), bset(["b1"]));
    assert_eq!(g.var_footprint(&xtra("e1")), bset(["b1", "b2", "b3"]));
    // ... and on the flattened InternalVar view.
    assert_eq!(
        g.var_footprint(&InternalVar::<B, E>::Extra("e2".to_string())),
        bset(["b2", "b3"])
    );
}

/// `build_full` keeps declared-but-unreferenced extras (and their
/// footprint); a normal `build` drops them.
#[test]
fn build_full_retains_unreferenced_extra() {
    let make = || {
        let mut m = modeler_with_bases(&["b1", "b2"]);
        declare_sum(&mut m, "lonely", &[ebase("b1")]);
        // A user constraint that does not reference `lonely`.
        m.add_constraint(
            LinExpr::var(base("b2")).leq(&LinExpr::constant(1.0)),
            "keep-alive".into(),
        );
        m
    };

    // Normal build: `lonely` never expanded.
    let normal = make().build(&()).unwrap();
    assert!(
        normal
            .dependency_graph()
            .base_footprint(&"lonely".to_string())
            .is_empty()
    );
    assert!(
        !normal
            .problem()
            .get_variables()
            .keys()
            .any(|v| matches!(v, InternalVar::Extra(e) if e == "lonely"))
    );

    // build_full: `lonely` expanded and present.
    let full = make().build_full(&()).unwrap();
    assert_eq!(
        *full
            .dependency_graph()
            .base_footprint(&"lonely".to_string()),
        bset(["b1"])
    );
    assert!(
        full.problem()
            .get_variables()
            .keys()
            .any(|v| matches!(v, InternalVar::Extra(e) if e == "lonely"))
    );
}

/// Intended usage: `Model::filter` filters user constraints/objective terms
/// by base footprint and drops a base variable that no surviving structure
/// references. Callbacks work at the `Var` level; every extra-defining
/// constraint is kept; the result is `Ok`.
#[test]
fn model_filter_slices_by_footprint() {
    // base b1, b2; extra s = b1 — nothing depends on b2.
    let mut m = modeler_with_bases(&["b1", "b2"]);
    declare_sum(&mut m, "s", &[ebase("b1")]);
    m.add_constraint(
        LinExpr::var(base("b1")).leq(&LinExpr::constant(1.0)),
        "u_local".into(),
    );
    m.add_constraint(
        (LinExpr::var(base("b1")) + LinExpr::var(base("b2"))).leq(&LinExpr::constant(1.0)),
        "u_cross".into(),
    );
    m.add_constraint(
        LinExpr::var(xtra("s")).leq(&LinExpr::constant(1.0)),
        "u_s".into(),
    );
    m.add_objective(
        1.0,
        Objective::new(
            LinExpr::var(base("b1")) + LinExpr::var(base("b2")) + LinExpr::var(xtra("s")),
            ObjectiveSense::Maximize,
        ),
    );
    let model = m.build(&()).unwrap();
    let graph = model.dependency_graph();
    let blessed = bset(["b1"]);

    let filtered = model
        .filter(
            // `c` is a Constraint<Var<B, E>> — proven by the Var-level footprint call.
            |c: &_, _desc| graph.constraint_footprint(c).is_subset(&blessed),
            |b: &B| blessed.contains(b),
            |_e: &E| true,
            |v: &Var<B, E>| graph.var_footprint(v).is_subset(&blessed),
        )
        .expect("intended usage is consistent");

    // Kept user constraints: u_local ({b1}), u_s (s -> {b1}). Dropped: u_cross.
    let kept_user: HashSet<&String> = filtered
        .get_constraints()
        .iter()
        .filter_map(|(_, src)| match src {
            ConstraintSource::User(desc) => Some(desc),
            _ => None,
        })
        .collect();
    assert_eq!(
        kept_user,
        HashSet::from([&"u_local".to_string(), &"u_s".to_string()])
    );

    // The extra-defining constraint of s is kept.
    let defining: HashSet<&String> = filtered
        .get_constraints()
        .iter()
        .filter_map(|(_, src)| match src {
            ConstraintSource::DefiningExtra { extra, .. } => Some(extra),
            _ => None,
        })
        .collect();
    assert_eq!(defining, HashSet::from([&"s".to_string()]));

    // b2 dropped as a variable; b1 and s kept.
    let vars: HashSet<&InternalVar<B, E>> = filtered.get_variables().keys().collect();
    assert!(!vars.contains(&InternalVar::Base("b2".to_string())));
    assert!(vars.contains(&InternalVar::Base("b1".to_string())));
    assert!(vars.contains(&InternalVar::Extra("s".to_string())));

    // Objective keeps b1 and s, drops b2.
    let obj_vars: HashSet<&InternalVar<B, E>> = filtered
        .get_objective()
        .get_function()
        .variable_refs()
        .collect();
    assert!(obj_vars.contains(&InternalVar::Base("b1".to_string())));
    assert!(obj_vars.contains(&InternalVar::Extra("s".to_string())));
    assert!(!obj_vars.contains(&InternalVar::Base("b2".to_string())));
}

/// Nothing is auto-pruned: a blessed base variable whose only constraint was
/// dropped stays declared in the filtered problem.
#[test]
fn model_filter_keeps_blessed_unreferenced_base_var() {
    let mut m = modeler_with_bases(&["b1", "b2"]);
    m.add_constraint(
        (LinExpr::var(base("b1")) + LinExpr::var(base("b2"))).leq(&LinExpr::constant(1.0)),
        "u_cross".into(),
    );
    let model = m.build(&()).unwrap();
    let graph = model.dependency_graph();
    let blessed = bset(["b1"]);

    let filtered = model
        .filter(
            |c: &_, _desc| graph.constraint_footprint(c).is_subset(&blessed),
            |b: &B| blessed.contains(b),
            |_e: &E| true,
            |_v: &Var<B, E>| true,
        )
        .expect("consistent");

    // u_cross ({b1,b2}) dropped, so no user constraints remain.
    assert!(
        !filtered
            .get_constraints()
            .iter()
            .any(|(_, src)| matches!(src, ConstraintSource::User(_)))
    );
    // b1 is blessed and stays declared even though nothing references it now.
    let vars: HashSet<&InternalVar<B, E>> = filtered.get_variables().keys().collect();
    assert!(vars.contains(&InternalVar::Base("b1".to_string())));
    assert!(!vars.contains(&InternalVar::Base("b2".to_string())));
}

/// Improper usage: dropping a base variable that a kept extra-defining
/// constraint still references propagates the `Err` from `Problem::filter`.
#[test]
fn model_filter_inconsistent_base_var_errors() {
    // Extra t = b2; its defining constraint is force-kept, so dropping b2 is
    // inconsistent.
    let mut m = modeler_with_bases(&["b1", "b2"]);
    declare_sum(&mut m, "t", &[ebase("b2")]);
    m.add_constraint(
        LinExpr::var(xtra("t")).leq(&LinExpr::constant(1.0)),
        "u_t".into(),
    );
    let model = m.build(&()).unwrap();
    let blessed = bset(["b1"]);

    let err = model
        .filter(
            |_c: &_, _desc| true,        // keep all user constraints
            |b: &B| blessed.contains(b), // ... but drop b2
            |_e: &E| true,               // ... while keeping extra t (which needs b2)
            |_v: &Var<B, E>| true,
        )
        .unwrap_err();
    match err {
        IlpBuildError::UndeclaredVariableInConstraint(v, _, _) => {
            assert_eq!(v, InternalVar::Base("b2".to_string()));
        }
        other => panic!("expected UndeclaredVariableInConstraint, got {other:?}"),
    }
}

/// Round-trip: `filter` (keeping the base vars the extras need, so `Ok`) →
/// `from_model_problem` → `build` sheds extras whose only user references were
/// filtered out, and the minimal sub-problem solves.
#[test]
fn filter_roundtrip_drops_dead_extras() {
    // base b1, b2; extras s = b1, t = b2.
    let mut m = modeler_with_bases(&["b1", "b2"]);
    declare_sum(&mut m, "s", &[ebase("b1")]);
    declare_sum(&mut m, "t", &[ebase("b2")]);
    m.add_constraint(
        LinExpr::var(base("b1")).leq(&LinExpr::constant(1.0)),
        "u1".into(),
    );
    m.add_constraint(
        LinExpr::var(xtra("s")).leq(&LinExpr::constant(1.0)),
        "u_s".into(),
    );
    m.add_constraint(
        LinExpr::var(xtra("t")).leq(&LinExpr::constant(1.0)),
        "u_t".into(),
    );
    m.add_objective(
        1.0,
        Objective::new(
            LinExpr::var(base("b1")) + LinExpr::var(xtra("s")),
            ObjectiveSense::Maximize,
        ),
    );
    let model = m.build(&()).unwrap();
    let graph = model.dependency_graph();
    let blessed = bset(["b1"]);

    let filtered = model
        .filter(
            |c: &_, _desc| graph.constraint_footprint(c).is_subset(&blessed), // drops u_t
            |_b: &B| true, // keep all base vars — b2 is needed by t's defining constraint
            |_e: &E| true, // keep all extras — t is shed later by the round-trip, not here
            |v: &Var<B, E>| graph.var_footprint(v).is_subset(&blessed),
        )
        .expect("consistent (all base vars kept)");

    // Re-model from the filtered problem and rebuild. `t` is no longer
    // referenced by any user constraint or the objective, so it is dropped.
    let remodeled: Modeler<'_, B, E, C, (), String> = Modeler::from_model_problem(&filtered);
    let rebuilt = remodeled.build(&()).unwrap();

    let extras: HashSet<&String> = rebuilt
        .problem()
        .get_variables()
        .keys()
        .filter_map(|v| match v {
            InternalVar::Extra(e) => Some(e),
            _ => None,
        })
        .collect();
    assert!(extras.contains(&"s".to_string()), "s should survive");
    assert!(!extras.contains(&"t".to_string()), "t should be dropped");

    // The minimal sub-problem still solves.
    let cfg = ColloHighsSolver::new()
        .build_model(rebuilt.problem())
        .solve()
        .expect("solvable");
    assert_eq!(
        cfg.get(InternalVar::<B, E>::Extra("s".to_string()))
            .unwrap(),
        1.0
    );
}

/// The `keep_extra_variable` predicate lets a single `filter` call drop a
/// "wide" extra (whose footprint reaches an out-of-scope base variable)
/// together with the base variable it depends on, in one consistent pass —
/// the core filter shape the incremental strategy relies on. Without it, the
/// extra's force-kept defining constraint would reference the dropped base
/// variable and `Problem::filter` would error (see
/// `model_filter_inconsistent_base_var_errors`).
#[test]
fn model_filter_drops_wide_extra_with_base_var() {
    // base b1, b2; extra w = b2 (wide: footprint reaches b2). A user
    // constraint references w, another references only b1.
    let mut m = modeler_with_bases(&["b1", "b2"]);
    declare_sum(&mut m, "w", &[ebase("b2")]);
    m.add_constraint(
        LinExpr::var(base("b1")).leq(&LinExpr::constant(1.0)),
        "u_local".into(),
    );
    m.add_constraint(
        LinExpr::var(xtra("w")).leq(&LinExpr::constant(1.0)),
        "u_w".into(),
    );
    let model = m.build(&()).unwrap();
    let graph = model.dependency_graph();
    let blessed = bset(["b1"]);

    // Footprint-based predicates for all four dimensions: everything is keyed
    // on `⊆ blessed`, so the extra `w` ({b2}), its defining constraint, its
    // helpers, the base `b2`, and the user constraint `u_w` all drop together.
    let filtered = model
        .filter(
            |c: &_, _desc| graph.constraint_footprint(c).is_subset(&blessed),
            |b: &B| blessed.contains(b),
            |e: &E| graph.base_footprint(e).is_subset(&blessed),
            |v: &Var<B, E>| graph.var_footprint(v).is_subset(&blessed),
        )
        .expect("all four footprint predicates are mutually consistent");

    // Only u_local survives among user constraints; u_w dropped with w.
    let kept_user: HashSet<&String> = filtered
        .get_constraints()
        .iter()
        .filter_map(|(_, src)| match src {
            ConstraintSource::User(desc) => Some(desc),
            _ => None,
        })
        .collect();
    assert_eq!(kept_user, HashSet::from([&"u_local".to_string()]));

    // No defining-extra constraints remain: w's definition dropped as a unit.
    assert!(
        !filtered
            .get_constraints()
            .iter()
            .any(|(_, src)| matches!(src, ConstraintSource::DefiningExtra { .. })),
        "w's defining constraint should be dropped along with the extra"
    );

    // Variables: b1 kept; b2 and w (and any helpers of w) gone.
    let vars: HashSet<&InternalVar<B, E>> = filtered.get_variables().keys().collect();
    assert!(vars.contains(&InternalVar::Base("b1".to_string())));
    assert!(!vars.contains(&InternalVar::Base("b2".to_string())));
    assert!(!vars.contains(&InternalVar::Extra("w".to_string())));
}
