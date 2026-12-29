use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use collo_highs::{
    BOUND_SENTINEL, ControlResponse, CsrMip, HighsModel, HighsOptions, HighsStatus,
    LIVE_INJECTION_SUPPORTED, ObjSense, ProgressKind, RowBound, StopReason, VarType,
};

/// Owned CSR builder helper for integration tests.
struct OwnedMip {
    sense: ObjSense,
    obj_constant: f64,
    col_cost: Vec<f64>,
    col_lower: Vec<f64>,
    col_upper: Vec<f64>,
    var_types: Vec<VarType>,
    row_bounds: Vec<RowBound>,
    row_starts: Vec<usize>,
    col_indices: Vec<usize>,
    values: Vec<f64>,
}

impl OwnedMip {
    fn as_csr(&self) -> CsrMip<'_> {
        CsrMip {
            sense: self.sense,
            obj_constant: self.obj_constant,
            col_cost: &self.col_cost,
            col_lower: &self.col_lower,
            col_upper: &self.col_upper,
            var_types: &self.var_types,
            row_bounds: &self.row_bounds,
            row_starts: &self.row_starts,
            col_indices: &self.col_indices,
            values: &self.values,
        }
    }
}

/// Deterministic LCG for generating reproducible test MIPs.
struct Lcg(u64);

impl Lcg {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }

    fn range_i64(&mut self, lo: i64, hi: i64) -> i64 {
        let span = (hi - lo + 1) as u64;
        lo + ((self.next_u64() >> 16) % span) as i64
    }
}

/// Builds a deterministic, planted 0-gap market-split MIP:
///
/// Binary variables `x_0..x_{n-1} in {0, 1}` and continuous non-negative slack
/// pairs `p_i, q_i >= 0` for each row `i = 0..m-1`:
///   `sum_j A[i][j] * x_j - p_i + q_i == b_i`
/// where `b_i = sum_j A[i][j] * x*_j` for a planted binary vector `x*`.
/// Objective: minimize `sum_i (p_i + q_i)`.
///
/// The LP relaxation has optimal value `0.0` (matching the planted solution
/// `x = x*, p = 0, q = 0`), while finding an exact integer solution with
/// objective `0.0` via pure branch-and-bound without heuristics is genuinely
/// hard for `n ~ 40, m ~ 5`.
fn build_planted_market_split(n_bin: usize, m_rows: usize, seed: u64) -> (OwnedMip, Vec<f64>) {
    let mut rng = Lcg(seed);
    let num_cols = n_bin + 2 * m_rows;

    let mut planted = vec![0.0_f64; num_cols];
    for val in planted.iter_mut().take(n_bin) {
        *val = if (rng.next_u64() >> 32) & 1 == 1 {
            1.0
        } else {
            0.0
        };
    }

    let mut col_cost = vec![0.0_f64; num_cols];
    let mut col_lower = vec![0.0_f64; num_cols];
    let mut col_upper = vec![1.0_f64; num_cols];
    let mut var_types = vec![VarType::Integer; num_cols];

    for i in 0..m_rows {
        let p_col = n_bin + 2 * i;
        let q_col = n_bin + 2 * i + 1;
        col_cost[p_col] = 1.0;
        col_cost[q_col] = 1.0;
        col_lower[p_col] = 0.0;
        col_lower[q_col] = 0.0;
        col_upper[p_col] = f64::INFINITY;
        col_upper[q_col] = f64::INFINITY;
        var_types[p_col] = VarType::Continuous;
        var_types[q_col] = VarType::Continuous;
    }

    let mut row_bounds = Vec::with_capacity(m_rows);
    let mut row_starts = Vec::with_capacity(m_rows + 1);
    let mut col_indices = Vec::with_capacity(m_rows * (n_bin + 2));
    let mut values = Vec::with_capacity(m_rows * (n_bin + 2));
    row_starts.push(0);

    for i in 0..m_rows {
        let mut rhs = 0.0_f64;
        for (j, &x_star) in planted.iter().enumerate().take(n_bin) {
            let coeff = rng.range_i64(1, 99) as f64;
            col_indices.push(j);
            values.push(coeff);
            rhs += coeff * x_star;
        }
        // -p_i + q_i
        col_indices.push(n_bin + 2 * i);
        values.push(-1.0);
        col_indices.push(n_bin + 2 * i + 1);
        values.push(1.0);

        row_bounds.push(RowBound::Eq(rhs));
        row_starts.push(col_indices.len());
    }

    let mip = OwnedMip {
        sense: ObjSense::Minimize,
        obj_constant: 0.0,
        col_cost,
        col_lower,
        col_upper,
        var_types,
        row_bounds,
        row_starts,
        col_indices,
        values,
    };

    (mip, planted)
}

/// Builds a deterministic multidimensional binary knapsack MIP.
fn build_multi_knapsack(n_vars: usize, m_rows: usize, seed: u64) -> OwnedMip {
    let mut rng = Lcg(seed);
    let mut col_cost = Vec::with_capacity(n_vars);
    for _ in 0..n_vars {
        col_cost.push(-(rng.range_i64(10, 100) as f64));
    }

    let mut row_bounds = Vec::with_capacity(m_rows);
    let mut row_starts = Vec::with_capacity(m_rows + 1);
    let mut col_indices = Vec::with_capacity(m_rows * n_vars);
    let mut values = Vec::with_capacity(m_rows * n_vars);
    row_starts.push(0);

    for _ in 0..m_rows {
        let mut row_sum = 0.0;
        for j in 0..n_vars {
            let w = rng.range_i64(5, 60) as f64;
            col_indices.push(j);
            values.push(w);
            row_sum += w;
        }
        row_bounds.push(RowBound::Leq((row_sum * 0.45).floor()));
        row_starts.push(col_indices.len());
    }

    OwnedMip {
        sense: ObjSense::Minimize,
        obj_constant: 0.0,
        col_cost,
        col_lower: vec![0.0; n_vars],
        col_upper: vec![1.0; n_vars],
        var_types: vec![VarType::Integer; n_vars],
        row_bounds,
        row_starts,
        col_indices,
        values,
    }
}

/// Test #1: verifies `obj_value`, `best_bound`, `solution`, and callback bounds
/// with non-zero objective constant in both Minimize and Maximize (MIP & LP).
#[test]
fn optimal_min_and_max_with_objective_offset() {
    // Problem:
    //   x0 in [0, 5] integer, x1 in [0, 5] integer, x2 in [0, 4] continuous
    //   x0 + x1 >= 3
    //   2*x0 + x1 + x2 <= 8
    //   x0 + 2*x1 + x2 in [4, 10]
    //
    // Minimize 100.5 + 3*x0 + 2*x1 + 1.5*x2:
    //   Best is x0 = 0, x1 = 3, x2 = 0 => 3*0 + 2*3 + 0 = 6.0; check constraints:
    //     x0+x1 = 3 >= 3, 2*0+3+0 = 3 <= 8, 0+6+0 = 6 in [4, 10].
    //   Optimal objective = 100.5 + 6.0 = 106.5.
    let min_mip = CsrMip {
        sense: ObjSense::Minimize,
        obj_constant: 100.5,
        col_cost: &[3.0, 2.0, 1.5],
        col_lower: &[0.0, 0.0, 0.0],
        col_upper: &[5.0, 5.0, 4.0],
        var_types: &[VarType::Integer, VarType::Integer, VarType::Continuous],
        row_bounds: &[
            RowBound::Geq(3.0),
            RowBound::Leq(8.0),
            RowBound::Range {
                lower: 4.0,
                upper: 10.0,
            },
        ],
        row_starts: &[0, 2, 5, 8],
        col_indices: &[0, 1, 0, 1, 2, 0, 1, 2],
        values: &[1.0, 1.0, 2.0, 1.0, 1.0, 1.0, 2.0, 1.0],
    };

    let mut min_model = HighsModel::from_csr(&min_mip).expect("valid min model");
    let mut min_cb_primals = Vec::new();
    let mut min_cb_duals = Vec::new();
    let min_sol = min_model
        .solve_with_control(
            &HighsOptions {
                threads: Some(1),
                random_seed: Some(1),
                ..Default::default()
            },
            |_| {},
            |p| {
                if let Some(pb) = p.primal_bound {
                    min_cb_primals.push(pb);
                }
                if let Some(db) = p.dual_bound {
                    min_cb_duals.push(db);
                }
                ControlResponse::default()
            },
        )
        .expect("min solve");

    assert_eq!(min_sol.status, HighsStatus::Optimal);
    let x_min = min_sol.solution.as_ref().expect("feasible min solution");
    assert_eq!(x_min.len(), 3);
    assert!((x_min[0] - 0.0).abs() < 1e-6, "x_min = {x_min:?}");
    assert!((x_min[1] - 3.0).abs() < 1e-6, "x_min = {x_min:?}");
    assert!((x_min[2] - 0.0).abs() < 1e-6, "x_min = {x_min:?}");
    assert!(
        (min_sol.obj_value.unwrap() - 106.5).abs() < 1e-6,
        "min obj_value = {:?}",
        min_sol.obj_value
    );
    assert!(
        (min_sol.best_bound.unwrap() - 106.5).abs() < 1e-6,
        "min best_bound = {:?}",
        min_sol.best_bound
    );
    for &pb in &min_cb_primals {
        assert!(
            pb >= 106.5 - 1e-5,
            "min callback primal_bound {pb} missing offset?"
        );
    }
    for &db in &min_cb_duals {
        assert!(
            db <= 106.5 + 1e-5,
            "min callback dual_bound {db} > optimal?"
        );
    }

    // Maximize -25.25 + 3*x0 + 2*x1 + 1.5*x2 with same constraints:
    //   Try x0 = 2, x1 = 2, x2 = 2: 2*2+2+2=8, 2+4+2=8 in [4,10], obj_lin = 6+4+3=13
    //   Try x0 = 1, x1 = 2, x2 = 4: 2*1+2+4=8, 1+4+4=9 in [4,10], obj_lin = 3+4+6=13
    //   Try x0 = 3, x1 = 2, x2 = 0: 2*3+2+0=8, 3+4+0=7 in [4,10], obj_lin = 9+4+0=13
    //   Try x0 = 0, x1 = 4, x2 = 2: 0+4+2=6<=8, 0+8+2=10<=10, obj_lin = 0+8+3=11
    //   Try x0 = 2, x1 = 3, x2 = 1: 4+3+1=8, 2+6+1=9<=10, obj_lin = 6+6+1.5=13.5
    //   Try x0 = 1, x1 = 3, x2 = 3: 2+3+3=8, 1+6+3=10<=10, obj_lin = 3+6+4.5=13.5
    //   Try x0 = 0, x1 = 4, x2 = 2: obj_lin = 11
    //   Try x0 = 4, x1 = 0, x2 = 0: x0+x1=4, 2*4=8, x0=4>=4, obj_lin = 12
    //   Try x0 = 3, x1 = 1, x2 = 1: 6+1+1=8, 3+2+1=6, obj_lin = 9+2+1.5=12.5
    //   Upper bound from 2*x0 + x1 + x2 <= 8 and x0 + 2*x1 + x2 <= 10:
    //     1.5*(2*x0+x1+x2) = 3*x0 + 1.5*x1 + 1.5*x2 <= 12, + 0.5*x1 => for x1=3: 12 + 1.5 = 13.5!
    //   For x1 = 4: x0 + x2 <= 2 (from row 3: x0 + 8 + x2 <= 10), so 3*x0 + 8 + 1.5*x2 <= 8 + 6 = 14 if x0=2,x2=0 => check row 2: 4+4+0=8!
    //   Wait: x0 = 2, x1 = 4, x2 = 0 => row1: 6>=3, row2: 4+4+0=8<=8, row3: 2+8+0=10<=10! obj_lin = 6+8+0 = 14.0!
    //   Check x1=5: row3 => x0+10+x2 <= 10 => x0=0,x2=0 => obj_lin = 10.
    //   So optimal linear part is 14.0, total objective = -25.25 + 14.0 = -11.25!
    let max_mip = CsrMip {
        sense: ObjSense::Maximize,
        obj_constant: -25.25,
        ..min_mip
    };
    let mut max_model = HighsModel::from_csr(&max_mip).expect("valid max model");
    let max_sol = max_model
        .solve(&HighsOptions {
            threads: Some(1),
            random_seed: Some(1),
            ..Default::default()
        })
        .expect("max solve");

    assert_eq!(max_sol.status, HighsStatus::Optimal);
    let x_max = max_sol.solution.as_ref().expect("feasible max solution");
    let recomputed_max = -25.25 + 3.0 * x_max[0] + 2.0 * x_max[1] + 1.5 * x_max[2];
    assert!(
        (recomputed_max - (-11.25)).abs() < 1e-6,
        "x_max = {x_max:?}, recomputed = {recomputed_max}"
    );
    assert!(
        (max_sol.obj_value.unwrap() - (-11.25)).abs() < 1e-6,
        "max obj_value = {:?}",
        max_sol.obj_value
    );
    assert!(
        (max_sol.best_bound.unwrap() - (-11.25)).abs() < 1e-6,
        "max best_bound = {:?}",
        max_sol.best_bound
    );

    // Pure LP with non-zero offset (verifies LP best_bound == obj_value)
    let lp = CsrMip {
        sense: ObjSense::Maximize,
        obj_constant: 42.0,
        col_cost: &[2.0, 3.0],
        col_lower: &[0.0, 0.0],
        col_upper: &[10.0, 10.0],
        var_types: &[VarType::Continuous, VarType::Continuous],
        row_bounds: &[RowBound::Leq(5.0)],
        row_starts: &[0, 2],
        col_indices: &[0, 1],
        values: &[1.0, 1.0],
    };
    let mut lp_model = HighsModel::from_csr(&lp).expect("valid lp");
    let lp_sol = lp_model.solve(&HighsOptions::default()).expect("lp solve");
    assert_eq!(lp_sol.status, HighsStatus::Optimal);
    assert!((lp_sol.obj_value.unwrap() - 57.0).abs() < 1e-6);
    assert!((lp_sol.best_bound.unwrap() - 57.0).abs() < 1e-6);

    // Non-trivial Maximize MIP with negative offset to exercise callback bounds
    // in Maximize mode as well.
    let mut max_knap = build_multi_knapsack(20, 4, 0x3333_7777);
    max_knap.sense = ObjSense::Maximize;
    max_knap.obj_constant = -123.5;
    for c in &mut max_knap.col_cost {
        *c = -*c; // positive profits for maximization
    }
    let mut max_knap_model = HighsModel::from_csr(&max_knap.as_csr()).expect("valid max knap");
    let mut max_cb_primals = Vec::new();
    let mut max_cb_duals = Vec::new();
    let max_knap_sol = max_knap_model
        .solve_with_control(
            &HighsOptions {
                threads: Some(1),
                disable_logging: true,
                random_seed: Some(1),
                ..Default::default()
            },
            |_| {},
            |p| {
                if let Some(pb) = p.primal_bound {
                    max_cb_primals.push(pb);
                }
                if let Some(db) = p.dual_bound {
                    max_cb_duals.push(db);
                }
                ControlResponse::default()
            },
        )
        .expect("max knap solve");
    assert_eq!(max_knap_sol.status, HighsStatus::Optimal);
    let xk = max_knap_sol.solution.as_ref().expect("max knap sol");
    let expected_obj: f64 = max_knap.obj_constant
        + max_knap
            .col_cost
            .iter()
            .zip(xk.iter())
            .map(|(c, x)| c * x)
            .sum::<f64>();
    assert!(
        (max_knap_sol.obj_value.unwrap() - expected_obj).abs() < 1e-5,
        "max knap obj mismatch: {:?} vs {expected_obj}",
        max_knap_sol.obj_value
    );
    assert!(
        (max_knap_sol.best_bound.unwrap() - expected_obj).abs() < 1e-5,
        "max knap dual bound mismatch: {:?} vs {expected_obj}",
        max_knap_sol.best_bound
    );
    assert!(
        !max_cb_primals.is_empty() || !max_cb_duals.is_empty(),
        "expected at least one Maximize callback bound"
    );
    for &pb in &max_cb_primals {
        assert!(
            pb <= expected_obj + 1e-4,
            "max callback primal_bound {pb} > optimal {expected_obj}"
        );
    }
    for &db in &max_cb_duals {
        assert!(
            db >= expected_obj - 1e-4,
            "max callback dual_bound {db} < optimal {expected_obj}"
        );
    }
}

/// Test #2: infeasible MIP (both LP-infeasible and integer-only-infeasible).
#[test]
fn infeasible_model_reports_infeasible() {
    // 1. Integer-only infeasible: 2*x + 2*y == 1 with x, y in {0, 1}
    let mip = CsrMip {
        sense: ObjSense::Minimize,
        obj_constant: 10.0,
        col_cost: &[1.0, 1.0],
        col_lower: &[0.0, 0.0],
        col_upper: &[1.0, 1.0],
        var_types: &[VarType::Integer, VarType::Integer],
        row_bounds: &[RowBound::Eq(1.0)],
        row_starts: &[0, 2],
        col_indices: &[0, 1],
        values: &[2.0, 2.0],
    };
    let mut model = HighsModel::from_csr(&mip).expect("valid infeas model");
    let sol = model.solve(&HighsOptions::default()).expect("solve infeas");
    assert_eq!(sol.status, HighsStatus::Infeasible);
    assert!(sol.solution.is_none());
    assert!(sol.obj_value.is_none());
    assert!(sol.best_bound.is_none());

    // 2. LP-infeasible: x + y <= 1 and x + y >= 2 with x, y in [0, 1]
    let lp_infeas = CsrMip {
        sense: ObjSense::Minimize,
        obj_constant: 0.0,
        col_cost: &[1.0, 1.0],
        col_lower: &[0.0, 0.0],
        col_upper: &[1.0, 1.0],
        var_types: &[VarType::Continuous, VarType::Continuous],
        row_bounds: &[RowBound::Leq(1.0), RowBound::Geq(2.0)],
        row_starts: &[0, 2, 4],
        col_indices: &[0, 1, 0, 1],
        values: &[1.0, 1.0, 1.0, 1.0],
    };
    let mut lp_model = HighsModel::from_csr(&lp_infeas).expect("valid lp infeas model");
    let lp_sol = lp_model
        .solve(&HighsOptions::default())
        .expect("solve lp infeas");
    assert_eq!(lp_sol.status, HighsStatus::Infeasible);
    assert!(lp_sol.solution.is_none());
    assert!(lp_sol.obj_value.is_none());
    assert!(lp_sol.best_bound.is_none());
}

/// Test #3: warm-start via `set_initial_solution` is accepted on a MIP and
/// provides an immediate incumbent even when primal heuristics are disabled.
#[test]
fn warm_start_accepted_on_mip() {
    let (mip, planted) = build_planted_market_split(42, 5, 0xDEAD_BEEF_1234);
    let mut model = HighsModel::from_csr(&mip.as_csr()).expect("valid model");
    model
        .set_initial_solution(&planted)
        .expect("warm start accepted");

    let sol = model
        .solve(&HighsOptions {
            time_limit_secs: Some(5.0),
            threads: Some(1),
            disable_heuristics: true,
            disable_logging: true,
            random_seed: Some(42),
        })
        .expect("solve with warm start");

    // Because `planted` has objective 0.0 == LP dual bound 0.0, accepting the
    // warm start proves optimality immediately at 0 nodes even with heuristics off!
    assert_eq!(sol.status, HighsStatus::Optimal);
    assert!(
        sol.obj_value.unwrap().abs() < 1e-6,
        "expected obj 0.0 from warm start, got {:?}",
        sol.obj_value
    );
    assert!(sol.solution.is_some());
    assert!(
        sol.node_count <= 1,
        "warm start should prove optimality at root, explored {} nodes",
        sol.node_count
    );
}

/// Test #4: progress callback streams valid dual bounds and cleanly interrupts
/// search via `ControlResponse { stop: true, .. }`.
#[test]
fn callback_progress_streams_dual_bound_and_cancels_cleanly() {
    let (mip, _planted) = build_planted_market_split(42, 5, 0xCAFE_BABE_9999);
    let mut model = HighsModel::from_csr(&mip.as_csr()).expect("valid model");

    let mut interrupt_count = 0usize;
    let mut dual_bounds = Vec::new();
    let start = Instant::now();

    let sol = model
        .solve_with_control(
            &HighsOptions {
                time_limit_secs: Some(10.0),
                threads: Some(1),
                disable_heuristics: true,
                disable_logging: true,
                random_seed: Some(1),
            },
            |_| {},
            |progress| {
                if progress.kind == ProgressKind::Interrupt {
                    interrupt_count += 1;
                    if let Some(db) = progress.dual_bound {
                        assert!(db.is_finite() && db.abs() < BOUND_SENTINEL);
                        dual_bounds.push(db);
                    }
                    if interrupt_count >= 3 && !dual_bounds.is_empty() {
                        return ControlResponse {
                            stop: true,
                            inject_incumbent: None,
                        };
                    }
                }
                ControlResponse::default()
            },
        )
        .expect("solve with interrupt");

    let elapsed = start.elapsed();
    assert_eq!(
        sol.status,
        HighsStatus::Stopped(StopReason::UserInterrupt),
        "expected UserInterrupt, got {:?} after {:?} ({interrupt_count} interrupts, {} dual bounds)",
        sol.status,
        elapsed,
        dual_bounds.len()
    );
    assert!(interrupt_count >= 3);
    assert!(!dual_bounds.is_empty());
    assert!(
        elapsed.as_secs_f64() < 5.0,
        "cancel took too long: {elapsed:?}"
    );
}

/// Test #5: `time_limit_secs` stops with `StopReason::TimeLimit`, and repeated
/// solves on the same `HighsModel` reset clocks properly.
#[test]
fn time_limit_stops_with_time_limit_status() {
    let (mip, _planted) = build_planted_market_split(42, 5, 0x1234_5678_ABCD);
    let mut model = HighsModel::from_csr(&mip.as_csr()).expect("valid model");

    let opts = HighsOptions {
        time_limit_secs: Some(0.15),
        threads: Some(1),
        disable_heuristics: true,
        disable_logging: true,
        random_seed: Some(1),
    };

    let t0 = Instant::now();
    let sol1 = model.solve(&opts).expect("first timed solve");
    let d1 = t0.elapsed();
    assert_eq!(sol1.status, HighsStatus::Stopped(StopReason::TimeLimit));
    assert!(d1.as_secs_f64() < 3.0, "first solve took {d1:?}");

    // Second solve on the same model must zero clocks and still execute work.
    let t1 = Instant::now();
    let sol2 = model.solve(&opts).expect("second timed solve");
    let d2 = t1.elapsed();
    assert_eq!(sol2.status, HighsStatus::Stopped(StopReason::TimeLimit));
    assert!(
        d2.as_secs_f64() >= 0.08 && d2.as_secs_f64() < 3.0,
        "second solve elapsed {d2:?} (clocks not reset?)"
    );
}

/// Test #6: logging callback captures HiGHS log lines when enabled, captures
/// nothing when disabled, and HiGHS writes NOTHING to stdout or stderr.
#[test]
fn logging_callback_captures_logs_without_stdout() {
    const CHILD_ENV: &str = "COLLO_HIGHS_TEST_STDOUT_CHILD";

    if std::env::var_os(CHILD_ENV).is_some() {
        let mip = build_multi_knapsack(20, 4, 0x5555_AAAA);
        let mut model = HighsModel::from_csr(&mip.as_csr()).expect("valid model");

        let mut captured_logs = Vec::new();
        let sol = model
            .solve_with_control(
                &HighsOptions {
                    threads: Some(1),
                    disable_logging: false,
                    random_seed: Some(7),
                    ..Default::default()
                },
                |line| captured_logs.push(line.to_owned()),
                |_| ControlResponse::default(),
            )
            .expect("solve with logging");
        assert_eq!(sol.status, HighsStatus::Optimal);
        assert!(
            captured_logs.len() >= 3,
            "expected HiGHS log lines, got only {}",
            captured_logs.len()
        );
        assert!(
            captured_logs
                .iter()
                .any(|l| l.contains("HiGHS") || l.contains("Presolving") || l.contains("Optimal")),
            "unexpected log lines: {captured_logs:?}"
        );

        // Now solve with `disable_logging: true` -> zero callback lines.
        let mut silent_logs = Vec::new();
        let sol2 = model
            .solve_with_control(
                &HighsOptions {
                    threads: Some(1),
                    disable_logging: true,
                    random_seed: Some(7),
                    ..Default::default()
                },
                |line| silent_logs.push(line.to_owned()),
                |_| ControlResponse::default(),
            )
            .expect("solve silent");
        assert_eq!(sol2.status, HighsStatus::Optimal);
        assert!(
            silent_logs.is_empty(),
            "expected no log lines when disable_logging = true, got {silent_logs:?}"
        );
        return;
    }

    // Parent process: spawn this exact test with `--nocapture` so any stray
    // C/C++ stdout or stderr output from HiGHS is directly observable.
    let exe = std::env::current_exe().expect("current_exe");
    let output = Command::new(exe)
        .arg("--exact")
        .arg("logging_callback_captures_logs_without_stdout")
        .arg("--nocapture")
        .env(CHILD_ENV, "1")
        .output()
        .expect("spawn child test");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "child test failed!\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    for forbidden in ["Running HiGHS", "Copyright", "Presolving", "Model status"] {
        assert!(
            !stdout.contains(forbidden),
            "HiGHS leaked '{forbidden}' to stdout:\n{stdout}"
        );
        assert!(
            !stderr.contains(forbidden),
            "HiGHS leaked '{forbidden}' to stderr:\n{stderr}"
        );
    }
}

/// Test #7: empirical verification of live incumbent injection during MIP search
/// (regression check for HiGHS C-API issue #3381).
#[test]
fn live_inject_updates_incumbent_during_search() {
    const {
        assert!(
            LIVE_INJECTION_SUPPORTED,
            "expected LIVE_INJECTION_SUPPORTED = true on highs-sys 1.16.1"
        );
    }

    let (mip, planted) = build_planted_market_split(42, 5, 0xFACE_B00C_4242);

    // Baseline without injection: confirm HiGHS does NOT find obj 0.0 within 0.25s
    // when heuristics are disabled.
    let mut baseline_model = HighsModel::from_csr(&mip.as_csr()).expect("valid baseline");
    let baseline = baseline_model
        .solve(&HighsOptions {
            time_limit_secs: Some(0.25),
            threads: Some(1),
            disable_heuristics: true,
            disable_logging: true,
            random_seed: Some(7),
        })
        .expect("baseline solve");
    assert_eq!(
        baseline.status,
        HighsStatus::Stopped(StopReason::TimeLimit),
        "baseline unexpectedly finished early: {:?}",
        baseline.status
    );
    if let Some(base_obj) = baseline.obj_value {
        assert!(
            base_obj > 0.5,
            "baseline unexpectedly found optimal/near-optimal obj {base_obj} without injection"
        );
    }

    // Live injection run: wait until branch-and-bound is actively running
    // (at least 2 `Interrupt` callbacks), verify HiGHS does NOT yet hold
    // obj 0.0, then inject `planted` via `ControlResponse::inject_incumbent`.
    let mut model = HighsModel::from_csr(&mip.as_csr()).expect("valid inject model");
    let injected = AtomicBool::new(false);
    let interrupts_seen = AtomicUsize::new(0);
    let echoed_on_improving = AtomicBool::new(false);

    let sol = model
        .solve_with_control(
            &HighsOptions {
                time_limit_secs: Some(5.0),
                threads: Some(1),
                disable_heuristics: true,
                disable_logging: true,
                random_seed: Some(7),
            },
            |_| {},
            |progress| {
                if progress.kind == ProgressKind::ImprovingSolution
                    && progress.primal_bound.is_some_and(|b| b.abs() < 1e-5)
                {
                    echoed_on_improving.store(true, Ordering::SeqCst);
                }

                if !injected.load(Ordering::SeqCst) && progress.kind == ProgressKind::Interrupt {
                    let count = interrupts_seen.fetch_add(1, Ordering::SeqCst) + 1;
                    if count >= 2 {
                        assert!(
                            progress.primal_bound.is_none_or(|b| b > 0.5),
                            "HiGHS already had primal {:?} before injection",
                            progress.primal_bound
                        );
                        injected.store(true, Ordering::SeqCst);
                        return ControlResponse {
                            stop: false,
                            inject_incumbent: Some(planted.clone()),
                        };
                    }
                }
                ControlResponse::default()
            },
        )
        .expect("live inject solve");

    assert!(injected.load(Ordering::SeqCst), "never triggered injection");
    assert_eq!(
        sol.injected_incumbents, 1,
        "expected HiGHS to record exactly 1 callback solution injection, got {}",
        sol.injected_incumbents
    );
    assert_eq!(
        sol.status,
        HighsStatus::Optimal,
        "HiGHS did not adopt injected optimal incumbent (HiGHS #3381 regression?): status={:?}, obj={:?}, best_bound={:?}",
        sol.status,
        sol.obj_value,
        sol.best_bound
    );
    assert!(
        sol.obj_value.unwrap().abs() < 1e-5,
        "expected obj 0.0 after live injection, got {:?}",
        sol.obj_value
    );
    assert!(
        sol.best_bound.unwrap().abs() < 1e-5,
        "expected dual bound 0.0, got {:?}",
        sol.best_bound
    );
    // HiGHS intentionally suppresses `kHighsCallbackMipImprovingSolution` for
    // user-injected incumbents (`is_user_solution == true` anti-echo).
    assert!(!echoed_on_improving.load(Ordering::SeqCst));

    // Verify the returned primal solution is genuinely feasible with obj 0.
    let x = sol.solution.as_ref().expect("optimal primal solution");
    assert_eq!(x.len(), planted.len());
    for row in 0..mip.row_bounds.len() {
        let mut lhs = 0.0;
        for k in mip.row_starts[row]..mip.row_starts[row + 1] {
            lhs += mip.values[k] * x[mip.col_indices[k]];
        }
        let RowBound::Eq(rhs) = mip.row_bounds[row] else {
            unreachable!();
        };
        assert!(
            (lhs - rhs).abs() < 1e-5,
            "row {row} violated: lhs={lhs}, rhs={rhs}"
        );
    }
}

/// Test #8: disabling MIP primal heuristics (`mip_heuristic_effort = 0.0`)
/// preserves dual bound computation and exact optimality proof.
#[test]
fn disable_heuristics_keeps_dual_bound_and_proof() {
    let mip = build_multi_knapsack(24, 5, 0x9876_5432);

    let mut model_no_heur = HighsModel::from_csr(&mip.as_csr()).expect("valid model");
    let sol_no_heur = model_no_heur
        .solve(&HighsOptions {
            time_limit_secs: Some(10.0),
            threads: Some(1),
            disable_heuristics: true,
            disable_logging: true,
            random_seed: Some(123),
        })
        .expect("solve without heuristics");

    let mut model_default = HighsModel::from_csr(&mip.as_csr()).expect("valid model");
    let sol_default = model_default
        .solve(&HighsOptions {
            time_limit_secs: Some(10.0),
            threads: Some(1),
            disable_heuristics: false,
            disable_logging: true,
            random_seed: Some(123),
        })
        .expect("solve with default heuristics");

    assert_eq!(sol_no_heur.status, HighsStatus::Optimal);
    assert_eq!(sol_default.status, HighsStatus::Optimal);

    let obj_no_heur = sol_no_heur.obj_value.expect("obj without heuristics");
    let bound_no_heur = sol_no_heur
        .best_bound
        .expect("dual bound without heuristics");
    let obj_default = sol_default.obj_value.expect("obj with heuristics");

    assert!(
        (obj_no_heur - bound_no_heur).abs() < 1e-5,
        "dual bound {bound_no_heur} != optimal obj {obj_no_heur}"
    );
    assert!(
        (obj_no_heur - obj_default).abs() < 1e-5,
        "optimal obj mismatch: no_heur={obj_no_heur}, default={obj_default}"
    );

    // Verify integrality of returned primal solution.
    let x = sol_no_heur.solution.expect("primal solution");
    for (j, &v) in x.iter().enumerate() {
        assert!(
            (v - v.round()).abs() < 1e-5,
            "variable {j} is not integral: {v}"
        );
    }
}

/// Test #9: panics inside user callbacks (both `on_progress` and `on_log`)
/// never cross `extern "C"`, interrupt the solve, clean up callbacks, and
/// resume unwinding cleanly after `Highs_run` returns.
#[test]
fn callback_panic_unwinds_cleanly_without_ub() {
    // 1. Panic inside `on_progress` on a long-running MIP
    let (mip, _planted) = build_planted_market_split(42, 5, 0x0102_0304_0506);
    let mut model = HighsModel::from_csr(&mip.as_csr()).expect("valid model");

    let start = Instant::now();
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        model.solve_with_control(
            &HighsOptions {
                time_limit_secs: Some(10.0),
                threads: Some(1),
                disable_heuristics: true,
                disable_logging: true,
                random_seed: Some(1),
            },
            |_| {},
            |_progress| -> ControlResponse {
                panic!("intentional progress callback panic");
            },
        )
    }));
    let elapsed = start.elapsed();

    let err = res.expect_err("expected progress panic to unwind");
    let msg = err
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| err.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("<non-string panic>");
    assert_eq!(msg, "intentional progress callback panic");
    assert!(
        elapsed.as_secs_f64() < 5.0,
        "progress panic interrupt took too long: {elapsed:?}"
    );

    // 2. Panic inside `on_log`
    let small_mip = build_multi_knapsack(18, 4, 0xAABB_CCDD);
    let mut model2 = HighsModel::from_csr(&small_mip.as_csr()).expect("valid model2");

    let res2 = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        model2.solve_with_control(
            &HighsOptions {
                time_limit_secs: Some(10.0),
                threads: Some(1),
                disable_logging: false,
                random_seed: Some(1),
                ..Default::default()
            },
            |_line| {
                panic!("intentional log callback panic");
            },
            |_| ControlResponse::default(),
        )
    }));

    let err2 = res2.expect_err("expected log panic to unwind");
    let msg2 = err2
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| err2.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("<non-string panic>");
    assert_eq!(msg2, "intentional log callback panic");

    // After catching the panic, the model remains valid and re-solvable!
    let recovery = model2
        .solve(&HighsOptions {
            threads: Some(1),
            disable_logging: true,
            ..Default::default()
        })
        .expect("model remains usable after caught callback panic");
    assert_eq!(recovery.status, HighsStatus::Optimal);
}

#[test]
fn sequential_solves_with_different_thread_counts_reset_scheduler() {
    let mip = build_multi_knapsack(18, 4, 0x1357_2468);
    let mut ref_obj: Option<f64> = None;

    for threads in [Some(4), None, Some(2), Some(1), Some(3), Some(1)] {
        let mut model = HighsModel::from_csr(&mip.as_csr()).expect("valid model");
        let sol = model
            .solve(&HighsOptions {
                threads,
                disable_logging: true,
                random_seed: Some(7),
                ..Default::default()
            })
            .unwrap_or_else(|e| panic!("solve with threads={threads:?} failed: {e}"));
        assert_eq!(sol.status, HighsStatus::Optimal);
        let obj = sol.obj_value.expect("optimal objective");
        if let Some(prev) = ref_obj {
            assert!(
                (obj - prev).abs() < 1e-6,
                "objective changed across thread counts ({obj} vs {prev})"
            );
        } else {
            ref_obj = Some(obj);
        }
    }
}
