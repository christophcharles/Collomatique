// Tests that incumbents reported during the solve (on `solution` events) are
// handed back in the *original* column space of the loaded problem — i.e. same
// columns, ordering and count as what we passed to `load_problem` — even when
// CBC's preprocessing reduces the model internally.
//
// Each problem below is crafted to *force* preprocessing to drop columns:
//   - a variable fixed by its bounds (presolve removes it), and
//   - an equality `x_i - x_j = 0` (a doubleton substitution removes a column).
// So the preprocessed column count is strictly smaller than the original one,
// and a naive forwarding of CBC's internal `bestSolution()` would have the
// wrong length/ordering.

use collo_cbc::{EventType, IncumbentEvent, Model, Status};

#[path = "common/builder.rs"]
mod builder;
use builder::Builder;

/// Run the model and collect the incumbents observed on `solution` events,
/// asserting each one is in original column space and feasible.
fn solve_collecting_incumbents(builder: &Builder) -> (Status, Vec<f64>, usize) {
    let desc = builder.build();
    let mut model = Model::new();
    model.load_problem(&desc);
    model.set_log_level(0);
    // Force branch-and-bound to produce the incumbents (rather than a heuristic
    // solving the whole thing up front), and force real branching.
    model.set_disable_heuristics(true);
    model.set_disable_cuts(true);

    let mut events = 0usize;
    let mut last_incumbent: Vec<f64> = Vec::new();
    let result = model.solve_with_callback(|p| {
        if let IncumbentEvent::Reconstructed { solution, .. } = &p.incumbent {
            builder.assert_feasible(solution);
            last_incumbent = solution.clone();
            events += 1;
        }
        true
    });

    (result.status, last_incumbent, events)
}

#[test]
fn incumbent_is_in_original_column_space() {
    // 6 binaries, maximize. Column reductions are forced by:
    //   - x5 fixed to 1 (presolve drops it),
    //   - x0 == x1 via equality (doubleton substitution drops a column).
    let mut b = Builder::new(6, -1, vec![5.0, 4.0, 3.0, 7.0, 8.0, 6.0]);
    b.fix(5, 1.0);
    b.add_row(vec![3.0, 3.0, 4.0, 5.0, 6.0, 4.0], f64::NEG_INFINITY, 11.0); // knapsack
    b.add_row(vec![1.0, -1.0, 0.0, 0.0, 0.0, 0.0], 0.0, 0.0); // x0 - x1 = 0

    let (status, last_incumbent, events) = solve_collecting_incumbents(&b);

    assert_eq!(status, Status::Optimal);
    assert!(
        events >= 1,
        "expected at least one solution event carrying an incumbent"
    );

    // Final solution is in original space and feasible, and matches the last
    // incumbent we observed during the solve.
    let desc = b.build();
    let mut model = Model::new();
    model.load_problem(&desc);
    model.set_log_level(0);
    model.set_disable_heuristics(true);
    model.set_disable_cuts(true);
    let final_result = model.solve();
    let final_sol = final_result.solution.expect("a final solution");
    b.assert_feasible(&final_sol);

    for (a, c) in last_incumbent.iter().zip(final_sol.iter()) {
        assert!(
            (a - c).abs() < 1e-6,
            "last incumbent {last_incumbent:?} should match final solution {final_sol:?}"
        );
    }
}

#[test]
fn warm_start_with_reduction() {
    // Same reducing problem as above (6 cols -> 2 preprocessed cols), but with a
    // MIP start given in *original* column space. This exercises the original->
    // preprocessed MIP-start translation (via originalColumns()), which only runs
    // when the preprocessed model still has columns for CbcMain1 to branch on.
    let mut b = Builder::new(6, -1, vec![5.0, 4.0, 3.0, 7.0, 8.0, 6.0]);
    b.fix(5, 1.0);
    b.add_row(vec![3.0, 3.0, 4.0, 5.0, 6.0, 4.0], f64::NEG_INFINITY, 11.0);
    b.add_row(vec![1.0, -1.0, 0.0, 0.0, 0.0, 0.0], 0.0, 0.0);

    let desc = b.build();
    let mut model = Model::new();
    model.load_problem(&desc);
    model.set_log_level(0);
    // Feasible original-space start: only the fixed x5 = 1 (weight 4 <= 11),
    // x0 == x1 == 0 satisfies the equality.
    model.set_mip_start(&[0.0, 0.0, 0.0, 0.0, 0.0, 1.0]);

    let result = model.solve();
    assert_eq!(result.status, Status::Optimal);
    let sol = result.solution.expect("a solution");
    b.assert_feasible(&sol);
}

#[test]
fn multiple_distinct_incumbents_reconstruct_correctly() {
    // The decisive regression test: a problem that produces SEVERAL distinct
    // improving incumbents during branch-and-bound, with column reduction. The
    // earlier (own-preprocessing + repeated postProcess) approach corrupted state
    // across distinct incumbents and looped; this must reconstruct every one.
    //
    // A "hard" knapsack (values == weights, capacity ~ half the total) forces
    // real branching and a sequence of improving integer solutions. Plus a fixed
    // var and an equality so preprocessing reduces the column count.
    let weights = [
        15.0, 14.0, 13.0, 12.0, 11.0, 10.0, 9.0, 8.0, 7.0, 6.0, 17.0, 19.0, 23.0, 29.0, 31.0, 37.0,
        41.0, 43.0, 16.0, 18.0,
    ];
    let n = weights.len();
    let capacity: f64 = weights.iter().sum::<f64>() / 2.0 - 1.0;

    let mut b = Builder::new(n, -1, weights.to_vec()); // maximize value == weight
    b.fix(0, 1.0); // a fixed column (preprocessing drops it)
    b.add_row(weights.to_vec(), f64::NEG_INFINITY, capacity); // knapsack
    let mut eq = vec![0.0; n];
    eq[1] = 1.0;
    eq[2] = -1.0;
    b.add_row(eq, 0.0, 0.0); // x1 - x2 = 0 (doubleton -> drops a column)

    let desc = b.build();
    let mut model = Model::new();
    model.load_problem(&desc);
    model.set_log_level(0);
    model.set_disable_heuristics(true);
    model.set_disable_cuts(true);

    let mut objectives: Vec<f64> = Vec::new();
    let result = model.solve_with_callback(|p| {
        if let IncumbentEvent::Reconstructed {
            objective,
            solution,
        } = &p.incumbent
        {
            // Every reconstructed incumbent must be original-space + feasible.
            b.assert_feasible(solution);
            objectives.push(*objective);
        }
        true
    });

    assert_eq!(result.status, Status::Optimal);
    let final_sol = result.solution.expect("a final solution");
    b.assert_feasible(&final_sol);

    // We must have reconstructed at least one incumbent; if several distinct
    // ones occurred, all were handled without infeasibility (the old bug).
    assert!(!objectives.is_empty(), "expected at least one incumbent");
    let distinct = {
        let mut v = objectives.clone();
        v.sort_by(|a, c| a.partial_cmp(c).unwrap());
        v.dedup_by(|a, c| (*a - *c).abs() < 1e-6);
        v.len()
    };
    eprintln!(
        "[test] incumbents seen: {}, distinct objectives: {}",
        objectives.len(),
        distinct
    );
    // Regression guard: the old approach corrupted state across distinct
    // incumbents. This instance reliably yields several; require at least two so
    // the repeatable-reconstruction path is actually exercised.
    assert!(
        distinct >= 2,
        "expected multiple distinct incumbents to exercise repeatable reconstruction, got {distinct}"
    );
}

#[test]
fn repeated_postsolve_is_stable() {
    // A larger knapsack with two reduction structures, to exercise the postsolve
    // path across (potentially) several incumbents. Note: even a single solution
    // event already triggers postsolve at least twice (once in the callback, once
    // for the final solution), so the postsolve chain's repeatability is covered
    // regardless of how many incumbents CBC happens to report.
    let mut b = Builder::new(
        10,
        -1,
        vec![8.0, 6.0, 5.0, 9.0, 7.0, 4.0, 10.0, 3.0, 6.0, 5.0],
    );
    b.fix(9, 1.0); // drop a column
    b.add_row(
        vec![4.0, 3.0, 3.0, 5.0, 4.0, 2.0, 6.0, 2.0, 3.0, 4.0],
        f64::NEG_INFINITY,
        18.0,
    ); // knapsack
    b.add_row(
        vec![1.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        0.0,
        0.0,
    ); // x0 - x1 = 0 (doubleton)
    b.add_row(
        vec![0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0],
        0.0,
        0.0,
    ); // x2 - x8 = 0 (doubleton)

    let (status, _last, events) = solve_collecting_incumbents(&b);
    assert_eq!(status, Status::Optimal);
    assert!(events >= 1, "expected at least one incumbent");
}

#[test]
fn best_bound_is_in_original_column_space() {
    // The bound (`getBestPossibleObjValue`) is a dual value with no vector to
    // reconstruct, so — unlike the incumbent objective — we cannot rebuild it in
    // original space; we transmit CBC's value directly and rely on its
    // objective-offset bookkeeping. This test pins that reliance: fix a variable
    // with a *large* objective coefficient so preprocessing introduces a big
    // objective offset. If the bound were reported in CBC's preprocessed space,
    // it would be offset *down* by that fixed contribution and fall below the
    // true optimum. Asserting the bound stays a valid upper bound on the
    // original-space objective at every event proves the offset bookkeeping is
    // live — the same mechanism that keeps the bound in original units.
    let mut b = Builder::new(6, -1, vec![100.0, 4.0, 3.0, 7.0, 8.0, 6.0]); // maximize
    b.fix(0, 1.0); // fixed var, objective coeff 100 -> offset of 100
    b.add_row(vec![3.0, 3.0, 4.0, 5.0, 6.0, 4.0], f64::NEG_INFINITY, 11.0); // knapsack
    b.add_row(vec![0.0, 1.0, -1.0, 0.0, 0.0, 0.0], 0.0, 0.0); // x1 - x2 = 0 (doubleton)

    let desc = b.build();

    // Final original-space optimum.
    let mut model = Model::new();
    model.load_problem(&desc);
    model.set_log_level(0);
    model.set_disable_heuristics(true);
    model.set_disable_cuts(true);
    let final_result = model.solve();
    assert_eq!(final_result.status, Status::Optimal);
    let final_obj = final_result.obj_value; // original space (post-processed)
    b.assert_feasible(&final_result.solution.expect("a final solution"));
    // The fixed var alone contributes 100; a preprocessed-space value would be
    // ~100 lower. Sanity-check the optimum is well above that offset.
    assert!(
        final_obj >= 100.0,
        "final objective {final_obj} should include the fixed variable's 100"
    );

    // Collect the bound at every event and check it never drops below the
    // original-space optimum (it is an upper bound for a maximization problem).
    let mut model = Model::new();
    model.load_problem(&desc);
    model.set_log_level(0);
    model.set_disable_heuristics(true);
    model.set_disable_cuts(true);
    let mut bounds: Vec<f64> = Vec::new();
    let result = model.solve_with_callback(|p| {
        bounds.push(p.best_bound);
        true
    });
    assert_eq!(result.status, Status::Optimal);
    assert!(
        !bounds.is_empty(),
        "expected progress events carrying a bound"
    );
    for bound in &bounds {
        assert!(
            *bound >= final_obj - 1e-6,
            "best_bound {bound} is below the original-space optimum {final_obj}; \
             it looks offset into preprocessed space"
        );
    }
    // Proven optimal: the final bound meets the original-space optimum.
    assert!(
        (result.best_bound - final_obj).abs() < 1e-6,
        "final best_bound {} should equal the original-space optimum {final_obj}",
        result.best_bound
    );
}

#[test]
fn best_bound_is_in_original_column_space_minimize() {
    // Minimization counterpart of best_bound_is_in_original_column_space. CBC
    // minimizes natively, so the preprocessed model keeps the user's sense and
    // the bound is NOT flipped — this guards that the sense-correction leaves the
    // minimize path untouched, and that the bound still reflects the original
    // objective offset introduced by a fixed variable.
    let mut b = Builder::new(6, 1, vec![100.0, 4.0, 3.0, 7.0, 8.0, 6.0]); // minimize
    b.fix(0, 1.0); // fixed var, objective coeff 100 -> offset of 100
    b.add_row(vec![3.0, 3.0, 4.0, 5.0, 6.0, 4.0], 10.0, f64::INFINITY); // covering
    b.add_row(vec![0.0, 1.0, -1.0, 0.0, 0.0, 0.0], 0.0, 0.0); // x1 - x2 = 0 (doubleton)

    let desc = b.build();

    // Final original-space optimum.
    let mut model = Model::new();
    model.load_problem(&desc);
    model.set_log_level(0);
    model.set_disable_heuristics(true);
    model.set_disable_cuts(true);
    let final_result = model.solve();
    assert_eq!(final_result.status, Status::Optimal);
    let final_obj = final_result.obj_value; // original space (post-processed)
    b.assert_feasible(&final_result.solution.expect("a final solution"));
    assert!(
        final_obj >= 100.0,
        "final objective {final_obj} should include the fixed variable's 100"
    );

    // Collect the bound at every event. For a minimization problem it is a *lower*
    // bound: it must never exceed the optimum, and it must include the fixed
    // variable's offset (a preprocessed-space bound would omit the 100 and sit
    // far below it).
    let mut model = Model::new();
    model.load_problem(&desc);
    model.set_log_level(0);
    model.set_disable_heuristics(true);
    model.set_disable_cuts(true);
    let mut bounds: Vec<f64> = Vec::new();
    let result = model.solve_with_callback(|p| {
        bounds.push(p.best_bound);
        true
    });
    assert_eq!(result.status, Status::Optimal);
    assert!(
        !bounds.is_empty(),
        "expected progress events carrying a bound"
    );
    for bound in &bounds {
        assert!(
            *bound <= final_obj + 1e-6,
            "best_bound {bound} exceeds the original-space optimum {final_obj}"
        );
        assert!(
            *bound >= 100.0 - 1e-6,
            "best_bound {bound} omits the fixed variable's offset; it looks like \
             preprocessed space"
        );
    }
    assert!(
        (result.best_bound - final_obj).abs() < 1e-6,
        "final best_bound {} should equal the original-space optimum {final_obj}",
        result.best_bound
    );
}

#[test]
fn heuristic_submip_does_not_corrupt_bound_or_silence_main_search() {
    // Multi-constraint covering/assignment MIP with CBC's built-in heuristics
    // enabled (Feasibility Pump mini-B&B, RINS, CombineSolutions, etc.).
    // Heuristic sub-MIPs fix a subset of integer variables and run their own
    // mini branch-and-bound; their local lower bound can exceed global feasible
    // objectives and they can even fire `treeStatus`. `ColloEventHandler` must
    // classify them as non-authoritative `Tick`s so they neither corrupt
    // `best_bound` nor hijack `search_model_` and silence subsequent main-tree
    // events.
    const TASKS: usize = 12;
    const SLOTS: usize = 5;
    let n = TASKS * SLOTS;
    let mut obj = Vec::with_capacity(n);
    for t in 0..TASKS {
        for s in 0..SLOTS {
            let cost = (((t * 11 + s * 17 + 5) % 19) + 1) as f64;
            obj.push(cost);
        }
    }
    let mut b = Builder::new(n, 1, obj);

    // Each task assigned to exactly one slot.
    for t in 0..TASKS {
        let mut row = vec![0.0; n];
        for s in 0..SLOTS {
            row[t * SLOTS + s] = 1.0;
        }
        b.add_row(row, 1.0, 1.0);
    }

    // Slot capacity <= 3.
    for s in 0..SLOTS {
        let mut row = vec![0.0; n];
        for t in 0..TASKS {
            row[t * SLOTS + s] = 1.0;
        }
        b.add_row(row, f64::NEG_INFINITY, 3.0);
    }

    // Pairwise conflict cliques across tasks so LP relaxation is fractional
    // and CBC invokes root/tree heuristics (including mini-B&B sub-MIPs).
    for &(t1, t2) in &[
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 4),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 8),
        (8, 9),
        (9, 10),
        (10, 11),
        (0, 6),
        (2, 8),
        (4, 10),
    ] {
        for s in 0..SLOTS {
            let mut row = vec![0.0; n];
            row[t1 * SLOTS + s] = 1.0;
            row[t2 * SLOTS + s] = 1.0;
            b.add_row(row, f64::NEG_INFINITY, 1.0);
        }
    }

    let desc = b.build();
    let mut model = Model::new();
    model.load_problem(&desc);
    model.set_log_level(0);
    model.set_parameter("timeMode", "elapsed");
    model.set_parameter("seconds", "15");

    let mut authoritative_bounds: Vec<f64> = Vec::new();
    let mut saw_tick = false;
    let mut authoritative_after_tick = 0usize;

    let result = model.solve_with_callback(|p| {
        if p.event_type == EventType::Tick {
            saw_tick = true;
            return true;
        }
        if saw_tick {
            authoritative_after_tick += 1;
        }
        if p.best_bound.is_finite() && p.best_bound.abs() < 1e30 {
            authoritative_bounds.push(p.best_bound);
        }
        true
    });

    assert!(
        matches!(result.status, Status::Optimal | Status::Stopped),
        "unexpected solve status: {:?}",
        result.status
    );
    let final_sol = result.solution.expect("expected feasible solution");
    b.assert_feasible(&final_sol);
    let final_obj: f64 = b.obj.iter().zip(&final_sol).map(|(c, x)| c * x).sum();

    assert!(
        !authoritative_bounds.is_empty(),
        "expected authoritative progress bounds"
    );
    for &bound in &authoritative_bounds {
        assert!(
            bound <= final_obj + 1e-5,
            "authoritative best_bound {bound} exceeded feasible solution objective {final_obj} \
             (possible heuristic sub-MIP bound leak)"
        );
    }
    if saw_tick {
        assert!(
            authoritative_after_tick > 0,
            "main search model was silenced after heuristic sub-MIP Tick events"
        );
    }
}
