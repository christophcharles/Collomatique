//! Marginal per-epoch objective scoring and inter-epoch demand pressure.
//!
//! Operates 100% generically on [`collomatique_model_ir::IrModel`] and
//! [`crate::compile::CompiledProblem`] without hardcoding any domain rules.

use std::collections::HashMap;
use std::hash::Hash;

use collomatique_model_ir::{
    BoolLit, CmpOp, DependencyGraph, ExtraDef, ExtraId, IrModel, LinExprRef, NodeId,
};

use crate::compile::{
    CompiledProblem, ConstraintIdx, PropBoolLit, PropExtraDef, PropExtraIdx, PropNodeId,
};
use crate::trail::BoundTrail;

/// Single coalesced objective atom referencing an IR node with its effective weight,
/// epoch span, and static best-case achievable contribution.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ObjectiveAtom {
    pub node: NodeId,
    pub eff_weight: f64,
    pub min_epoch: usize,
    pub max_epoch: usize,
    /// Static minimum achievable contribution `eff_weight * bound` derived from
    /// presolved bounds / `model.node_bounds(node)`, used to compute non-negative
    /// reducible regret `(eff_weight * val - best_contrib).max(0.0)` regardless of sign/offset.
    pub best_contrib: f64,
}

/// CSR index mapping base variables and objective atoms for both constructive
/// epoch-filtered probing and unfiltered LNS repair / hotspot scoring.
#[derive(Debug, Clone)]
pub struct ObjectiveIndex {
    pub atoms: Vec<ObjectiveAtom>,
    pub var_atoms_offsets: Vec<u32>,
    pub var_atoms: Vec<u32>,
    /// Unfiltered CSR mapping each base variable to ALL objective atoms whose transitive
    /// footprint includes it (used during LNS repair when future epochs are already pinned).
    pub all_var_atoms_offsets: Vec<u32>,
    pub all_var_atoms: Vec<u32>,
    /// Per-atom CSR of base variables (`PropNodeId`) in the atom's transitive footprint.
    pub atom_vars_offsets: Vec<u32>,
    pub atom_vars: Vec<PropNodeId>,
    /// Per-atom CSR of sorted, deduplicated epoch indices touched by the atom's footprint.
    pub atom_epochs_offsets: Vec<u32>,
    pub atom_epochs: Vec<u32>,
    /// Characteristic magnitude of non-zero objective atom weights (floored at `1.0`).
    pub obj_scale: f64,
}

impl ObjectiveIndex {
    /// Decompose `model.objectives()` into coalesced per-node atoms, index them
    /// in CSR per base variable (both filtered by `atom.max_epoch <= var_epoch[b]`
    /// and unfiltered) and per atom (`atom_vars`, `atom_epochs`), and compute an
    /// automatic normalization scale `obj_scale`.
    pub fn build<B: Hash + Eq, E: Hash + Eq, C, O>(
        model: &IrModel<B, E, C, O>,
        compiled: &CompiledProblem,
    ) -> Self {
        let num_base_vars = compiled.num_base_vars;
        if model.objectives().is_empty() {
            return Self {
                atoms: Vec::new(),
                var_atoms_offsets: vec![0; num_base_vars + 1],
                var_atoms: Vec::new(),
                all_var_atoms_offsets: vec![0; num_base_vars + 1],
                all_var_atoms: Vec::new(),
                atom_vars_offsets: vec![0],
                atom_vars: Vec::new(),
                atom_epochs_offsets: vec![0],
                atom_epochs: Vec::new(),
                obj_scale: 1.0,
            };
        }

        let dep_graph = DependencyGraph::build(model);

        // 1. Decompose objective linear expressions and coalesce duplicate NodeIds
        //    in deterministic insertion order.
        let mut node_to_idx: HashMap<NodeId, usize> = HashMap::new();
        let mut raw_atoms: Vec<(NodeId, f64)> = Vec::new();

        for term in model.objectives() {
            if term.weight.is_zero() {
                continue;
            }
            let w = term.weight.to_f64();
            if !w.is_finite() || w == 0.0 {
                continue;
            }
            for &(node, coeff) in model.lin_terms(term.expr.terms) {
                if coeff == 0 {
                    continue;
                }
                if dep_graph.node_footprint(node).is_empty() {
                    continue;
                }
                let eff = w * (coeff as f64);
                if let Some(&idx) = node_to_idx.get(&node) {
                    raw_atoms[idx].1 += eff;
                } else {
                    let idx = raw_atoms.len();
                    node_to_idx.insert(node, idx);
                    raw_atoms.push((node, eff));
                }
            }
        }

        // 2. Drop near-zero / non-finite weights and compute min/max epoch,
        //    static `best_contrib`, `atom_vars`, and sorted deduplicated `atom_epochs`.
        let mut atoms: Vec<ObjectiveAtom> = Vec::with_capacity(raw_atoms.len());
        let mut atom_vars_offsets: Vec<u32> = Vec::with_capacity(raw_atoms.len() + 1);
        let mut atom_vars: Vec<PropNodeId> = Vec::new();
        let mut atom_epochs_offsets: Vec<u32> = Vec::with_capacity(raw_atoms.len() + 1);
        let mut atom_epochs: Vec<u32> = Vec::new();
        let mut ep_scratch: Vec<u32> = Vec::new();

        for (node, eff_weight) in raw_atoms {
            if !eff_weight.is_finite() || eff_weight.abs() <= 1e-12 {
                continue;
            }
            let footprint = dep_graph.node_footprint(node);
            debug_assert!(!footprint.is_empty());

            let vars_start =
                u32::try_from(atom_vars.len()).expect("atom_vars buffer exceeds u32::MAX");
            atom_vars_offsets.push(vars_start);
            let epochs_start =
                u32::try_from(atom_epochs.len()).expect("atom_epochs buffer exceeds u32::MAX");
            atom_epochs_offsets.push(epochs_start);

            let mut min_epoch = usize::MAX;
            let mut max_epoch = 0usize;
            ep_scratch.clear();
            for &b in footprint {
                let b_idx = b.index();
                atom_vars.push(PropNodeId::new(b.as_u32()));
                let ep = compiled.var_epoch[b_idx];
                min_epoch = min_epoch.min(ep);
                max_epoch = max_epoch.max(ep);
                ep_scratch.push(u32::try_from(ep).expect("epoch index exceeds u32::MAX"));
            }
            ep_scratch.sort_unstable();
            ep_scratch.dedup();
            atom_epochs.extend_from_slice(&ep_scratch);

            let (lo, hi) = match node {
                NodeId::Base(b) => (compiled.init_lb[b.index()], compiled.init_ub[b.index()]),
                NodeId::Extra(e) => match compiled.extra_to_prop[e.index()] {
                    Some(pn) => (compiled.init_lb[pn.index()], compiled.init_ub[pn.index()]),
                    None => {
                        let bounds = model.node_bounds(node);
                        (bounds.min, bounds.max)
                    }
                },
            };
            let best_val = if eff_weight >= 0.0 { lo } else { hi };
            let raw_best = eff_weight * (best_val as f64);
            let best_contrib = if raw_best.is_finite() { raw_best } else { 0.0 };

            atoms.push(ObjectiveAtom {
                node,
                eff_weight,
                min_epoch,
                max_epoch,
                best_contrib,
            });
        }
        atom_vars_offsets
            .push(u32::try_from(atom_vars.len()).expect("atom_vars buffer exceeds u32::MAX"));
        atom_epochs_offsets
            .push(u32::try_from(atom_epochs.len()).expect("atom_epochs buffer exceeds u32::MAX"));

        // 3. Build both `var_atoms` (filtered by `atom.max_epoch <= compiled.var_epoch[b]`)
        //    and `all_var_atoms` (unfiltered) CSRs in a single pass.
        let mut counts = vec![0u32; num_base_vars];
        let mut all_counts = vec![0u32; num_base_vars];
        for (atom_idx, atom) in atoms.iter().enumerate() {
            let v_start = atom_vars_offsets[atom_idx] as usize;
            let v_end = atom_vars_offsets[atom_idx + 1] as usize;
            for &v in &atom_vars[v_start..v_end] {
                let b_idx = v.index();
                all_counts[b_idx] = all_counts[b_idx]
                    .checked_add(1)
                    .expect("all_var_atoms count exceeds u32::MAX");
                if atom.max_epoch <= compiled.var_epoch[b_idx] {
                    counts[b_idx] = counts[b_idx]
                        .checked_add(1)
                        .expect("var_atoms count exceeds u32::MAX");
                }
            }
        }

        let mut var_atoms_offsets = Vec::with_capacity(num_base_vars + 1);
        let mut offset = 0u32;
        for &count in &counts {
            var_atoms_offsets.push(offset);
            offset = offset
                .checked_add(count)
                .expect("var_atoms buffer exceeds u32::MAX");
        }
        var_atoms_offsets.push(offset);

        let mut all_var_atoms_offsets = Vec::with_capacity(num_base_vars + 1);
        let mut all_offset = 0u32;
        for &count in &all_counts {
            all_var_atoms_offsets.push(all_offset);
            all_offset = all_offset
                .checked_add(count)
                .expect("all_var_atoms buffer exceeds u32::MAX");
        }
        all_var_atoms_offsets.push(all_offset);

        let mut var_atoms = vec![0u32; offset as usize];
        let mut cursor = var_atoms_offsets[..num_base_vars].to_vec();
        let mut all_var_atoms = vec![0u32; all_offset as usize];
        let mut all_cursor = all_var_atoms_offsets[..num_base_vars].to_vec();

        for (atom_idx, atom) in atoms.iter().enumerate() {
            let atom_u32 = u32::try_from(atom_idx).expect("objective atoms exceed u32::MAX");
            let v_start = atom_vars_offsets[atom_idx] as usize;
            let v_end = atom_vars_offsets[atom_idx + 1] as usize;
            for &v in &atom_vars[v_start..v_end] {
                let b_idx = v.index();
                let all_pos = all_cursor[b_idx] as usize;
                all_var_atoms[all_pos] = atom_u32;
                all_cursor[b_idx] += 1;

                if atom.max_epoch <= compiled.var_epoch[b_idx] {
                    let pos = cursor[b_idx] as usize;
                    var_atoms[pos] = atom_u32;
                    cursor[b_idx] += 1;
                }
            }
        }

        // 4. Compute automatic objective scale: median for < 10 weights, p90 for >= 10, floored at 1.0.
        let obj_scale = compute_obj_scale(&atoms);

        Self {
            atoms,
            var_atoms_offsets,
            var_atoms,
            all_var_atoms_offsets,
            all_var_atoms,
            atom_vars_offsets,
            atom_vars,
            atom_epochs_offsets,
            atom_epochs,
            obj_scale,
        }
    }

    /// Indices into [`Self::atoms`] relevant when branching on base variable `node`.
    #[inline]
    pub fn var_atoms(&self, node: PropNodeId) -> &[u32] {
        let i = node.index();
        let start = self.var_atoms_offsets[i] as usize;
        let end = self.var_atoms_offsets[i + 1] as usize;
        &self.var_atoms[start..end]
    }

    /// Indices into [`Self::atoms`] for ALL objective atoms whose transitive footprint
    /// includes base variable `node` (without epoch filtering).
    #[inline]
    pub fn all_var_atoms(&self, node: PropNodeId) -> &[u32] {
        let i = node.index();
        let start = self.all_var_atoms_offsets[i] as usize;
        let end = self.all_var_atoms_offsets[i + 1] as usize;
        &self.all_var_atoms[start..end]
    }

    /// Base variables (`PropNodeId`) in the transitive footprint of `atoms[atom_idx]`.
    #[inline]
    pub fn atom_vars(&self, atom_idx: usize) -> &[PropNodeId] {
        let start = self.atom_vars_offsets[atom_idx] as usize;
        let end = self.atom_vars_offsets[atom_idx + 1] as usize;
        &self.atom_vars[start..end]
    }

    /// Sorted, deduplicated epoch indices touched by the transitive footprint of `atoms[atom_idx]`.
    #[inline]
    pub fn atom_epochs(&self, atom_idx: usize) -> &[u32] {
        let start = self.atom_epochs_offsets[atom_idx] as usize;
        let end = self.atom_epochs_offsets[atom_idx + 1] as usize;
        &self.atom_epochs[start..end]
    }
}

fn compute_obj_scale(atoms: &[ObjectiveAtom]) -> f64 {
    let mut abs_weights: Vec<f64> = atoms
        .iter()
        .map(|a| a.eff_weight.abs())
        .filter(|w| w.is_finite() && *w > 0.0)
        .collect();
    if abs_weights.is_empty() {
        return 1.0;
    }
    abs_weights.sort_by(f64::total_cmp);
    let n = abs_weights.len();
    let raw = if n < 10 {
        if n % 2 == 1 {
            abs_weights[n / 2]
        } else {
            0.5 * (abs_weights[n / 2 - 1] + abs_weights[n / 2])
        }
    } else {
        // Nearest-rank 90th percentile (0-indexed).
        let idx = ((n * 90).div_ceil(100)).saturating_sub(1).min(n - 1);
        abs_weights[idx]
    };
    raw.max(1.0)
}

/// Reusable generation-stamped **iterative post-order** DAG memo evaluator
/// for marginal objective probes across arbitrary DAG depth (zero recursion).
#[derive(Debug, Clone)]
pub struct ObjEvalScratch {
    memo_gen: Vec<u32>,
    memo_val: Vec<i64>,
    current_gen: u32,
    stack: Vec<(ExtraId, bool)>,
}

impl ObjEvalScratch {
    /// Allocate scratch buffers sized for `num_extras`.
    pub fn new(num_extras: usize) -> Self {
        Self {
            memo_gen: vec![0; num_extras],
            memo_val: vec![0; num_extras],
            current_gen: 0,
            stack: Vec::with_capacity(64),
        }
    }

    /// Advance the memoization generation, resetting stamps on `u32::MAX` wraparound.
    #[inline]
    fn next_generation(&mut self) -> u32 {
        if self.current_gen == u32::MAX {
            self.memo_gen.fill(0);
            self.current_gen = 1;
        } else {
            self.current_gen += 1;
        }
        self.current_gen
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_atom_slice<B: Hash + Eq, E: Hash + Eq, C, O>(
        &mut self,
        model: &IrModel<B, E, C, O>,
        compiled: &CompiledProblem,
        state: &BoundTrail,
        obj_index: &ObjectiveIndex,
        atom_indices: &[u32],
        probe_var: PropNodeId,
        probe_val: i64,
    ) -> f64 {
        if atom_indices.is_empty() {
            return 0.0;
        }
        let stamp = self.next_generation();
        let mut total = 0.0f64;
        for &atom_idx in atom_indices {
            let atom = obj_index.atoms[atom_idx as usize];
            let val = self.eval_node_with_gen(
                model, compiled, state, probe_var, probe_val, atom.node, stamp,
            );
            total += atom.eff_weight * (val as f64);
        }
        total
    }

    /// Evaluate the sum of epoch-indexed objective atoms for base variable `probe_var`
    /// under candidate assignment `probe_var = probe_val`.
    pub fn eval_var_atoms<B: Hash + Eq, E: Hash + Eq, C, O>(
        &mut self,
        model: &IrModel<B, E, C, O>,
        compiled: &CompiledProblem,
        state: &BoundTrail,
        obj_index: &ObjectiveIndex,
        probe_var: PropNodeId,
        probe_val: i64,
    ) -> f64 {
        self.eval_atom_slice(
            model,
            compiled,
            state,
            obj_index,
            obj_index.var_atoms(probe_var),
            probe_var,
            probe_val,
        )
    }

    /// Evaluate the sum of ALL objective atoms touching `probe_var` (including atoms
    /// closing in later epochs, whose pinned variables already have singleton bounds).
    pub fn eval_var_all_atoms<B: Hash + Eq, E: Hash + Eq, C, O>(
        &mut self,
        model: &IrModel<B, E, C, O>,
        compiled: &CompiledProblem,
        state: &BoundTrail,
        obj_index: &ObjectiveIndex,
        probe_var: PropNodeId,
        probe_val: i64,
    ) -> f64 {
        self.eval_atom_slice(
            model,
            compiled,
            state,
            obj_index,
            obj_index.all_var_atoms(probe_var),
            probe_var,
            probe_val,
        )
    }

    /// Evaluate an arbitrary IR `node` at full DAG depth under `probe_var = probe_val`,
    /// using a fresh memoization generation.
    pub fn eval_node<B: Hash + Eq, E: Hash + Eq, C, O>(
        &mut self,
        model: &IrModel<B, E, C, O>,
        compiled: &CompiledProblem,
        state: &BoundTrail,
        probe_var: PropNodeId,
        probe_val: i64,
        node: NodeId,
    ) -> i64 {
        let stamp = self.next_generation();
        self.eval_node_with_gen(model, compiled, state, probe_var, probe_val, node, stamp)
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_node_with_gen<B: Hash + Eq, E: Hash + Eq, C, O>(
        &mut self,
        model: &IrModel<B, E, C, O>,
        compiled: &CompiledProblem,
        state: &BoundTrail,
        probe_var: PropNodeId,
        probe_val: i64,
        root: NodeId,
        stamp: u32,
    ) -> i64 {
        match root {
            NodeId::Base(b) => base_node_val(state, probe_var, probe_val, b.index()),
            NodeId::Extra(root_extra) => {
                if let Some(fixed) = fixed_prop_extra(compiled, state, root_extra) {
                    return fixed;
                }
                if self.memo_gen[root_extra.index()] == stamp {
                    return self.memo_val[root_extra.index()];
                }

                // Iterative post-order DFS over the acyclic extra DAG (zero recursion).
                self.stack.clear();
                self.stack.push((root_extra, false));

                while let Some((extra_id, expanded)) = self.stack.pop() {
                    let e_idx = extra_id.index();
                    if self.memo_gen[e_idx] == stamp {
                        continue;
                    }
                    if let Some(fixed) = fixed_prop_extra(compiled, state, extra_id) {
                        self.memo_val[e_idx] = fixed;
                        self.memo_gen[e_idx] = stamp;
                        continue;
                    }

                    if !expanded {
                        self.stack.push((extra_id, true));
                        match model.extra_def(extra_id) {
                            ExtraDef::BoolAnd(slice) | ExtraDef::BoolOr(slice) => {
                                for &lit in model.bool_lits(slice) {
                                    self.push_child_if_needed(compiled, state, lit.node(), stamp);
                                }
                            }
                            ExtraDef::BoolDot(slice) => {
                                for &(a, b) in model.bool_pairs(slice) {
                                    self.push_child_if_needed(compiled, state, a.node(), stamp);
                                    self.push_child_if_needed(compiled, state, b.node(), stamp);
                                }
                            }
                            ExtraDef::Reify(pred) => {
                                for &(n, _) in model.lin_terms(pred.expr.terms) {
                                    self.push_child_if_needed(compiled, state, n, stamp);
                                }
                            }
                            ExtraDef::IntMin(slice) | ExtraDef::IntMax(slice) => {
                                for &expr in model.lin_exprs(slice) {
                                    for &(n, _) in model.lin_terms(expr.terms) {
                                        self.push_child_if_needed(compiled, state, n, stamp);
                                    }
                                }
                            }
                            ExtraDef::MaxZero(expr) | ExtraDef::Abs(expr) => {
                                for &(n, _) in model.lin_terms(expr.terms) {
                                    self.push_child_if_needed(compiled, state, n, stamp);
                                }
                            }
                        }
                    } else {
                        let val = self
                            .eval_extra_now(model, compiled, state, probe_var, probe_val, extra_id);
                        self.memo_val[e_idx] = val;
                        self.memo_gen[e_idx] = stamp;
                    }
                }

                self.memo_val[root_extra.index()]
            }
        }
    }

    #[inline]
    fn push_child_if_needed(
        &mut self,
        compiled: &CompiledProblem,
        state: &BoundTrail,
        node: NodeId,
        stamp: u32,
    ) {
        if let NodeId::Extra(child) = node {
            let idx = child.index();
            if self.memo_gen[idx] != stamp && fixed_prop_extra(compiled, state, child).is_none() {
                self.stack.push((child, false));
            }
        }
    }

    #[inline]
    fn read_node_val(
        &self,
        compiled: &CompiledProblem,
        state: &BoundTrail,
        probe_var: PropNodeId,
        probe_val: i64,
        node: NodeId,
    ) -> i64 {
        match node {
            NodeId::Base(b) => base_node_val(state, probe_var, probe_val, b.index()),
            NodeId::Extra(e) => {
                if let Some(fixed) = fixed_prop_extra(compiled, state, e) {
                    fixed
                } else {
                    self.memo_val[e.index()]
                }
            }
        }
    }

    #[inline]
    fn eval_lit(
        &self,
        compiled: &CompiledProblem,
        state: &BoundTrail,
        probe_var: PropNodeId,
        probe_val: i64,
        lit: BoolLit,
    ) -> bool {
        let v = self.read_node_val(compiled, state, probe_var, probe_val, lit.node());
        match lit {
            BoolLit::Pos(_) => v != 0,
            BoolLit::Neg(_) => v == 0,
        }
    }

    #[inline]
    fn eval_lin_expr<B: Hash + Eq, E: Hash + Eq, C, O>(
        &self,
        model: &IrModel<B, E, C, O>,
        compiled: &CompiledProblem,
        state: &BoundTrail,
        probe_var: PropNodeId,
        probe_val: i64,
        expr: LinExprRef,
    ) -> i128 {
        let mut acc = expr.constant as i128;
        for &(node, coeff) in model.lin_terms(expr.terms) {
            let v = self.read_node_val(compiled, state, probe_var, probe_val, node);
            acc = acc.saturating_add((coeff as i128).saturating_mul(v as i128));
        }
        acc
    }

    fn eval_extra_now<B: Hash + Eq, E: Hash + Eq, C, O>(
        &self,
        model: &IrModel<B, E, C, O>,
        compiled: &CompiledProblem,
        state: &BoundTrail,
        probe_var: PropNodeId,
        probe_val: i64,
        extra_id: ExtraId,
    ) -> i64 {
        match model.extra_def(extra_id) {
            ExtraDef::BoolAnd(slice) => i64::from(
                model
                    .bool_lits(slice)
                    .iter()
                    .all(|&lit| self.eval_lit(compiled, state, probe_var, probe_val, lit)),
            ),
            ExtraDef::BoolOr(slice) => i64::from(
                model
                    .bool_lits(slice)
                    .iter()
                    .any(|&lit| self.eval_lit(compiled, state, probe_var, probe_val, lit)),
            ),
            ExtraDef::BoolDot(slice) => i64::from(model.bool_pairs(slice).iter().any(|&(a, b)| {
                self.eval_lit(compiled, state, probe_var, probe_val, a)
                    && self.eval_lit(compiled, state, probe_var, probe_val, b)
            })),
            ExtraDef::Reify(pred) => {
                let lhs =
                    self.eval_lin_expr(model, compiled, state, probe_var, probe_val, pred.expr);
                let rhs = pred.rhs as i128;
                let satisfied = match pred.op {
                    CmpOp::Leq => lhs <= rhs,
                    CmpOp::Geq => lhs >= rhs,
                    CmpOp::Eq => lhs == rhs,
                };
                i64::from(satisfied)
            }
            ExtraDef::IntMin(slice) => {
                let mut iter = model.lin_exprs(slice).iter();
                let first = *iter.next().expect("IntMin must be non-empty");
                let mut best =
                    self.eval_lin_expr(model, compiled, state, probe_var, probe_val, first);
                for &expr in iter {
                    let v = self.eval_lin_expr(model, compiled, state, probe_var, probe_val, expr);
                    if v < best {
                        best = v;
                    }
                }
                clamp_i128_to_i64(best)
            }
            ExtraDef::IntMax(slice) => {
                let mut iter = model.lin_exprs(slice).iter();
                let first = *iter.next().expect("IntMax must be non-empty");
                let mut best =
                    self.eval_lin_expr(model, compiled, state, probe_var, probe_val, first);
                for &expr in iter {
                    let v = self.eval_lin_expr(model, compiled, state, probe_var, probe_val, expr);
                    if v > best {
                        best = v;
                    }
                }
                clamp_i128_to_i64(best)
            }
            ExtraDef::MaxZero(expr) => {
                let v = self
                    .eval_lin_expr(model, compiled, state, probe_var, probe_val, expr)
                    .max(0);
                clamp_i128_to_i64(v)
            }
            ExtraDef::Abs(expr) => {
                let v = self
                    .eval_lin_expr(model, compiled, state, probe_var, probe_val, expr)
                    .saturating_abs();
                clamp_i128_to_i64(v)
            }
        }
    }
}

#[inline]
fn clamp_i128_to_i64(v: i128) -> i64 {
    v.clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

#[inline]
fn fixed_prop_extra(compiled: &CompiledProblem, state: &BoundTrail, extra: ExtraId) -> Option<i64> {
    let prop_node = compiled.extra_to_prop[extra.index()]?;
    let idx = prop_node.index();
    let lo = state.lb[idx];
    let hi = state.ub[idx];
    if lo == hi { Some(lo) } else { None }
}

/// Neutral baseline value for a base variable during a marginal probe:
/// - `probe_val` for the probed variable itself,
/// - its fixed value if `lb == ub`,
/// - `0` for an unfixed boolean `[0, 1]`,
/// - overflow-safe midpoint `(lb + (ub - lb) / 2)` for an unfixed integer.
#[inline]
fn base_node_val(
    state: &BoundTrail,
    probe_var: PropNodeId,
    probe_val: i64,
    base_idx: usize,
) -> i64 {
    if base_idx == probe_var.index() {
        return probe_val;
    }
    let lo = state.lb[base_idx];
    let hi = state.ub[base_idx];
    if lo == hi {
        lo
    } else if lo == 0 && hi == 1 {
        0
    } else {
        ((lo as i128) + ((hi as i128) - (lo as i128)) / 2) as i64
    }
}

/// Compute inter-epoch feasibility demand pressure favoring higher values of `node`.
///
/// Sums urgency `(|a| / (slack + 1)).min(1e6)` over active (`cond == 1` if `Implies`,
/// `max_act > rhs`) canonical inequalities `sum a_i x_i <= rhs` with negative coefficient
/// `a < 0` (originating from lower-bound constraints `sum c_i x_i >= R`):
/// - directly incident to `node` via `compiled.node_constraints(node)`, AND
/// - at 1 hop via monotone forward extras `compiled.node_fwd_extras(node)` (`BoolOr`,
///   `BoolAnd`, and `BoolDot` with coupling `1.0` if an alive pair has a partner fixed to `1`,
///   else `0.5` if an alive pair has an unfixed partner).
pub fn demand_pressure(compiled: &CompiledProblem, state: &BoundTrail, node: PropNodeId) -> f64 {
    let mut total = 0.0f64;

    // 1. Direct negative-coefficient constraints on `node`.
    for &(c, coeff) in compiled.node_constraints(node) {
        if coeff < 0 {
            total += constraint_demand_urgency(compiled, state, c, coeff);
        }
    }

    // 2. 1-hop monotone forward extras consuming `node` positively whose footprint
    //    completes at or before `node`'s epoch (`node_fwd_extras` is sorted by `extra_max_epoch`).
    let node_epoch = compiled.node_max_epoch[node.index()];
    let pos_lit = PropBoolLit::pos(node);
    for &e in compiled.node_fwd_extras(node) {
        if compiled.extra_max_epoch(e) > node_epoch {
            break;
        }
        let z = compiled.extra_node(e);
        // Skip extras already fixed to 1 (satisfied) or 0 (cannot become 1).
        if state.lb[z.index()] >= 1 || state.ub[z.index()] <= 0 {
            continue;
        }
        let coupling = positive_extra_coupling(compiled, state, e, pos_lit);
        if coupling > 0.0 {
            let mut extra_urg = 0.0f64;
            for &(c, coeff) in compiled.node_constraints(z) {
                if coeff < 0 {
                    extra_urg += constraint_demand_urgency(compiled, state, c, coeff);
                }
            }
            total += coupling * extra_urg;
        }
    }

    total
}

/// Compute generic Least-Constraining Value (LCV) scarcity penalty for raising `node`.
///
/// Symmetric to [`demand_pressure`]: sums contention- and capacity-weighted cost over
/// active canonical inequalities `sum a_i x_i <= rhs` with positive coefficient `a > 0`
/// (upper bounds, mutexes, multi-epoch quotas):
/// - directly incident to `node` via `compiled.node_constraints(node)`, AND
/// - at 1 hop via monotone forward extras `compiled.node_fwd_extras(node)` completing
///   at or before `node`'s epoch.
pub fn scarcity_penalty(compiled: &CompiledProblem, state: &BoundTrail, node: PropNodeId) -> f64 {
    let mut total = 0.0f64;
    let node_epoch = compiled.node_max_epoch[node.index()];

    // 1. Direct positive-coefficient constraints on `node`.
    for &(c, coeff) in compiled.node_constraints(node) {
        if coeff > 0 {
            total += constraint_scarcity_cost(compiled, state, c, coeff, node_epoch);
        }
    }

    // 2. 1-hop monotone forward extras consuming `node` positively whose footprint
    //    completes at or before `node`'s epoch (`node_fwd_extras` is sorted by `extra_max_epoch`).
    let pos_lit = PropBoolLit::pos(node);
    for &e in compiled.node_fwd_extras(node) {
        if compiled.extra_max_epoch(e) > node_epoch {
            break;
        }
        let z = compiled.extra_node(e);
        if state.lb[z.index()] >= 1 || state.ub[z.index()] <= 0 {
            continue;
        }
        let coupling = positive_extra_coupling(compiled, state, e, pos_lit);
        if coupling > 0.0 {
            let mut extra_cost = 0.0f64;
            for &(c, coeff) in compiled.node_constraints(z) {
                if coeff > 0 {
                    extra_cost += constraint_scarcity_cost(compiled, state, c, coeff, node_epoch);
                }
            }
            total += coupling * extra_cost;
        }
    }

    total
}

#[inline]
fn positive_extra_coupling(
    compiled: &CompiledProblem,
    state: &BoundTrail,
    e: PropExtraIdx,
    pos_lit: PropBoolLit,
) -> f64 {
    match compiled.extra_defs[e.index()] {
        PropExtraDef::BoolOr { start, len } | PropExtraDef::BoolAnd { start, len } => {
            if compiled.extra_lits(start, len).contains(&pos_lit) {
                1.0
            } else {
                0.0
            }
        }
        PropExtraDef::BoolDot { start, len } => {
            let mut best = 0.0f64;
            for &(a, b) in compiled.extra_pairs(start, len) {
                if a == pos_lit && b == pos_lit {
                    return 1.0;
                } else if a == pos_lit {
                    let (b_lo, b_hi) = prop_lit_bounds(state, b);
                    if b_lo == 1 {
                        return 1.0;
                    } else if b_hi == 1 {
                        best = best.max(0.5);
                    }
                } else if b == pos_lit {
                    let (a_lo, a_hi) = prop_lit_bounds(state, a);
                    if a_lo == 1 {
                        return 1.0;
                    } else if a_hi == 1 {
                        best = best.max(0.5);
                    }
                }
            }
            best
        }
        PropExtraDef::Reify(_)
        | PropExtraDef::IntMin { .. }
        | PropExtraDef::IntMax { .. }
        | PropExtraDef::MaxZero(_)
        | PropExtraDef::Abs(_) => 0.0,
    }
}

#[inline]
fn constraint_scarcity_cost(
    compiled: &CompiledProblem,
    state: &BoundTrail,
    c: ConstraintIdx,
    coeff: i128,
    node_epoch: usize,
) -> f64 {
    debug_assert!(coeff > 0);
    let cc = compiled.constraints[c.index()];
    if let Some(cond) = cc.cond {
        let (cond_lo, _) = prop_lit_bounds(state, cond);
        if cond_lo != 1 {
            return 0.0;
        }
    }
    let max_act = state.max_act[c.index()];
    if max_act <= cc.rhs {
        return 0.0;
    }
    let min_act = state.min_act[c.index()];
    let remaining = cc.rhs.saturating_sub(min_act).max(0);
    let free_potential = max_act.saturating_sub(min_act);
    if free_potential <= 0 {
        return 0.0;
    }
    let contention =
        (free_potential.saturating_sub(remaining) as f64 / (free_potential as f64)).clamp(0.0, 1.0);
    let pressure = ((coeff as f64) / ((remaining as f64) + 1.0)).min(1.0);
    let scope_weight = if compiled.constraint_max_epoch[c.index()] > node_epoch {
        1.0
    } else if cc.rhs >= 2 {
        0.55
    } else {
        0.35
    };
    scope_weight * pressure * contention
}

#[inline]
fn prop_lit_bounds(state: &BoundTrail, lit: PropBoolLit) -> (i64, i64) {
    let idx = lit.node.index();
    let lo = state.lb[idx];
    let hi = state.ub[idx];
    if !lit.negated {
        (lo, hi)
    } else {
        (1 - hi, 1 - lo)
    }
}

#[inline]
fn constraint_demand_urgency(
    compiled: &CompiledProblem,
    state: &BoundTrail,
    c: ConstraintIdx,
    coeff: i128,
) -> f64 {
    debug_assert!(coeff < 0);
    let cc = compiled.constraints[c.index()];
    if let Some(cond) = cc.cond {
        let (cond_lo, _) = prop_lit_bounds(state, cond);
        if cond_lo != 1 {
            return 0.0;
        }
    }
    if state.max_act[c.index()] <= cc.rhs || state.lb_act[c.index()] <= cc.rhs {
        return 0.0;
    }
    let slack = cc.rhs.saturating_sub(state.min_act[c.index()]).max(0);
    let abs_a = (-coeff) as f64;
    let denom = (slack as f64) + 1.0;
    (abs_a / denom).min(1e6)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::propagator::Propagator;
    use crate::types::{Epoch, EpochPlan};
    use collomatique_model_ir::{
        BoolLit, ConstraintExpr, IrBuilder, LinExprRef, LinPred, NodeId, ObjectiveWeight, VarKind,
    };

    #[test]
    fn objective_index_coalesces_filters_by_epoch_and_scales() {
        let mut b: IrBuilder<&str, &str, &str, &str> = IrBuilder::new();
        let x0 = b.declare_base_var("x0", VarKind::Bool).unwrap();
        let x1 = b.declare_base_var("x1", VarKind::Bool).unwrap();
        let x2 = b.declare_base_var("x2", VarKind::Bool).unwrap();

        // Constant extra (empty footprint) should be skipped.
        let def_empty = b.extra_bool_or([]);
        let empty_or = b.define_extra("empty_or", def_empty).unwrap();
        let e_const = b.lin_expr([(NodeId::Extra(empty_or), 1)], 5);
        b.add_objective_tagged(ObjectiveWeight::integer(50), e_const, "const");

        // Zero weight should be skipped.
        let e_x0 = b.lin_expr([(NodeId::Base(x0), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::ZERO, e_x0, "zero");

        // Coalesce x0 across two objectives: +10 and -3 => +7.
        b.add_objective_tagged(ObjectiveWeight::integer(10), e_x0, "w1");
        b.add_objective_tagged(ObjectiveWeight::integer(-3), e_x0, "w2");

        // Cancelling objective on x2 (+5 and -5 => 0, dropped).
        let e_x2 = b.lin_expr([(NodeId::Base(x2), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(5), e_x2, "cancel1");
        b.add_objective_tagged(ObjectiveWeight::integer(-5), e_x2, "cancel2");

        // Cross-epoch extra depending on x0 (epoch 0) and x1 (epoch 1) => max_epoch = 1.
        let def_both = b.extra_bool_and([
            BoolLit::Pos(NodeId::Base(x0)),
            BoolLit::Pos(NodeId::Base(x1)),
        ]);
        let both = b.define_extra("both", def_both).unwrap();
        let e_both = b.lin_expr([(NodeId::Extra(both), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(100), e_both, "cross");

        let model = b.build().unwrap();
        let both = model.extra_id(&"both").unwrap();
        let plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "e0".to_string(),
                    vars: vec![x0],
                    visual_week: Some(0),
                },
                Epoch {
                    label: "e1".to_string(),
                    vars: vec![x1, x2],
                    visual_week: Some(1),
                },
            ],
        };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let index = ObjectiveIndex::build(&model, &compiled);

        assert_eq!(index.atoms.len(), 2);
        assert_eq!(index.atoms[0].node, NodeId::Base(x0));
        assert!((index.atoms[0].eff_weight - 7.0).abs() < 1e-12);
        assert_eq!(index.atoms[0].max_epoch, 0);

        assert_eq!(index.atoms[1].node, NodeId::Extra(both));
        assert!((index.atoms[1].eff_weight - 100.0).abs() < 1e-12);
        assert_eq!(index.atoms[1].max_epoch, 1);

        // x0 is in epoch 0: sees atom 0 (max_epoch 0) ONLY, not atom 1 (max_epoch 1).
        assert_eq!(index.var_atoms(PropNodeId::new(x0.as_u32())), &[0]);
        // x1 is in epoch 1: sees atom 1 (max_epoch 1).
        assert_eq!(index.var_atoms(PropNodeId::new(x1.as_u32())), &[1]);
        // x2 has no surviving atoms.
        assert!(index.var_atoms(PropNodeId::new(x2.as_u32())).is_empty());

        // Median of [7.0, 100.0] = 53.5.
        assert!((index.obj_scale - 53.5).abs() < 1e-12);
    }

    #[test]
    fn obj_scale_p90_and_floor() {
        let mut b: IrBuilder<usize, &str, &str, &str> = IrBuilder::new();
        let vars: Vec<_> = (0..10)
            .map(|i| b.declare_base_var(i, VarKind::Bool).unwrap())
            .collect();
        // 8 small weights (1.0) and 2 large weights (100.0) -> p90 (index 8) = 100.0.
        for (i, &v) in vars.iter().enumerate() {
            let e = b.lin_expr([(NodeId::Base(v), 1)], 0);
            let w = if i < 8 { 1 } else { 100 };
            b.add_objective_tagged(ObjectiveWeight::integer(w), e, "t");
        }
        let model = b.build().unwrap();
        let compiled = CompiledProblem::compile(&model, &EpochPlan::single(&model)).unwrap();
        let index = ObjectiveIndex::build(&model, &compiled);
        assert!((index.obj_scale - 100.0).abs() < 1e-12);

        // Empty objective model -> fast path with 0-byte data buffers and scale floored at 1.0.
        let mut b2: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let a = b2.declare_base_var("a", VarKind::Bool).unwrap();
        let m2 = b2.build().unwrap();
        let c2 = CompiledProblem::compile(&m2, &EpochPlan::single(&m2)).unwrap();
        let idx2 = ObjectiveIndex::build(&m2, &c2);
        assert!((idx2.obj_scale - 1.0).abs() < 1e-12);
        assert!(idx2.atoms.is_empty());
        assert!(idx2.var_atoms.is_empty());
        assert!(idx2.all_var_atoms.is_empty());
        assert!(idx2.atom_vars.is_empty());
        assert!(idx2.atom_epochs.is_empty());
        assert_eq!(idx2.atom_vars_offsets, vec![0]);
        assert_eq!(idx2.atom_epochs_offsets, vec![0]);
        assert!(idx2.var_atoms(PropNodeId::new(a.as_u32())).is_empty());
        assert!(idx2.all_var_atoms(PropNodeId::new(a.as_u32())).is_empty());
    }

    #[test]
    fn objective_index_builds_atom_vars_epochs_all_var_atoms_and_best_contrib() {
        let mut b: IrBuilder<&str, &str, &str, &str> = IrBuilder::new();
        let p_bool = b.declare_base_var("p_bool", VarKind::Bool).unwrap();
        let n_bool = b.declare_base_var("n_bool", VarKind::Bool).unwrap();
        let s_int = b
            .declare_base_var("s_int", VarKind::Int { min: -3, max: 5 })
            .unwrap();
        let tightened_int = b
            .declare_base_var("tightened_int", VarKind::Int { min: -3, max: 5 })
            .unwrap();
        let late_bool = b.declare_base_var("late_bool", VarKind::Bool).unwrap();

        // Unary constraint tightening tightened_int >= 1 (absorbed into compiled.init_lb).
        let e_ti = b.lin_expr([(NodeId::Base(tightened_int), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_ti, 1)), "ti_lb");

        // Atom 0: positive weight on bool [0, 1] => best_contrib = 0.0 (mono-epoch 0).
        let e_pb = b.lin_expr([(NodeId::Base(p_bool), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(7), e_pb, "pos_bool");

        // Atom 1: negative weight (knapsack-style profit) on bool [0, 1] => best_contrib = -12.0 (mono-epoch 0).
        let e_nb = b.lin_expr([(NodeId::Base(n_bool), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(-12), e_nb, "neg_bool");

        // Atom 2: negative weight on signed Int [-3, 5] => best_val = 5 => best_contrib = -20.0 (mono-epoch 1).
        let e_si = b.lin_expr([(NodeId::Base(s_int), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(-4), e_si, "neg_int");

        // Atom 3: positive weight on presolve-tightened Int [1, 5] => best_val = 1 => best_contrib = +4.0 (mono-epoch 1).
        b.add_objective_tagged(ObjectiveWeight::integer(4), e_ti, "pos_tightened_int");

        // Atom 4: pure-objective (unpropagated) multi-epoch extra touching p_bool, n_bool (both epoch 0)
        // and late_bool (epoch 2) => min_epoch = 0, max_epoch = 2, atom_epochs = [0, 2].
        let def_cross = b.extra_bool_or([
            BoolLit::Pos(NodeId::Base(p_bool)),
            BoolLit::Pos(NodeId::Base(n_bool)),
            BoolLit::Pos(NodeId::Base(late_bool)),
        ]);
        let cross_extra = b.define_extra("cross_extra", def_cross).unwrap();
        let e_cross = b.lin_expr([(NodeId::Extra(cross_extra), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(-9), e_cross, "cross_unprop");

        // Atom 5: propagated extra (used in a constraint AND objective) spanning epochs 0 and 2.
        let def_prop = b.extra_bool_and([
            BoolLit::Pos(NodeId::Base(p_bool)),
            BoolLit::Pos(NodeId::Base(late_bool)),
        ]);
        let prop_extra = b.define_extra("prop_extra", def_prop).unwrap();
        let e_prop = b.lin_expr([(NodeId::Extra(prop_extra), 1)], 0);
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::leq(e_prop, 1)),
            "keep_prop_extra",
        );
        b.add_objective_tagged(ObjectiveWeight::integer(25), e_prop, "cross_prop");

        let model = b.build().unwrap();
        let cross_extra = model.extra_id(&"cross_extra").unwrap();
        let prop_extra = model.extra_id(&"prop_extra").unwrap();
        let plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "e0".to_string(),
                    vars: vec![p_bool, n_bool],
                    visual_week: Some(0),
                },
                Epoch {
                    label: "e1".to_string(),
                    vars: vec![s_int, tightened_int],
                    visual_week: Some(1),
                },
                Epoch {
                    label: "e2".to_string(),
                    vars: vec![late_bool],
                    visual_week: Some(2),
                },
            ],
        };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        assert!(compiled.extra_to_prop[cross_extra.index()].is_none());
        assert!(compiled.extra_to_prop[prop_extra.index()].is_some());

        let index = ObjectiveIndex::build(&model, &compiled);
        assert_eq!(index.atoms.len(), 6);

        // Atom 0: +7 * p_bool ([0, 1]) -> best_contrib = 0.0
        assert_eq!(index.atoms[0].min_epoch, 0);
        assert_eq!(index.atoms[0].max_epoch, 0);
        assert!((index.atoms[0].best_contrib - 0.0).abs() < 1e-12);
        assert_eq!(index.atom_vars(0), &[PropNodeId::new(p_bool.as_u32())]);
        assert_eq!(index.atom_epochs(0), &[0]);

        // Atom 1: -12 * n_bool ([0, 1]) -> best_contrib = -12.0
        assert_eq!(index.atoms[1].min_epoch, 0);
        assert_eq!(index.atoms[1].max_epoch, 0);
        assert!((index.atoms[1].best_contrib - (-12.0)).abs() < 1e-12);
        assert_eq!(index.atom_vars(1), &[PropNodeId::new(n_bool.as_u32())]);
        assert_eq!(index.atom_epochs(1), &[0]);

        // Atom 2: -4 * s_int ([-3, 5]) -> best_contrib = -20.0
        assert_eq!(index.atoms[2].min_epoch, 1);
        assert_eq!(index.atoms[2].max_epoch, 1);
        assert!((index.atoms[2].best_contrib - (-20.0)).abs() < 1e-12);
        assert_eq!(index.atom_vars(2), &[PropNodeId::new(s_int.as_u32())]);
        assert_eq!(index.atom_epochs(2), &[1]);

        // Atom 3: +4 * tightened_int (presolved [1, 5]) -> best_contrib = 4.0
        assert_eq!(index.atoms[3].min_epoch, 1);
        assert_eq!(index.atoms[3].max_epoch, 1);
        assert!((index.atoms[3].best_contrib - 4.0).abs() < 1e-12);
        assert_eq!(
            index.atom_vars(3),
            &[PropNodeId::new(tightened_int.as_u32())]
        );
        assert_eq!(index.atom_epochs(3), &[1]);

        // Atom 4: -9 * cross_extra ([0, 1] via model.node_bounds) -> best_contrib = -9.0
        assert_eq!(index.atoms[4].node, NodeId::Extra(cross_extra));
        assert_eq!(index.atoms[4].min_epoch, 0);
        assert_eq!(index.atoms[4].max_epoch, 2);
        assert!((index.atoms[4].best_contrib - (-9.0)).abs() < 1e-12);
        assert_eq!(
            index.atom_vars(4),
            &[
                PropNodeId::new(p_bool.as_u32()),
                PropNodeId::new(n_bool.as_u32()),
                PropNodeId::new(late_bool.as_u32()),
            ]
        );
        assert_eq!(index.atom_epochs(4), &[0, 2]);

        // Atom 5: +25 * prop_extra ([0, 1] via compiled.init_lb) -> best_contrib = 0.0
        assert_eq!(index.atoms[5].node, NodeId::Extra(prop_extra));
        assert_eq!(index.atoms[5].min_epoch, 0);
        assert_eq!(index.atoms[5].max_epoch, 2);
        assert!((index.atoms[5].best_contrib - 0.0).abs() < 1e-12);
        assert_eq!(
            index.atom_vars(5),
            &[
                PropNodeId::new(p_bool.as_u32()),
                PropNodeId::new(late_bool.as_u32()),
            ]
        );
        assert_eq!(index.atom_epochs(5), &[0, 2]);

        // Epoch-filtered `var_atoms` vs unfiltered `all_var_atoms`:
        let np = PropNodeId::new(p_bool.as_u32());
        let nn = PropNodeId::new(n_bool.as_u32());
        let nl = PropNodeId::new(late_bool.as_u32());
        assert_eq!(index.var_atoms(np), &[0]);
        assert_eq!(index.all_var_atoms(np), &[0, 4, 5]);
        assert_eq!(index.var_atoms(nn), &[1]);
        assert_eq!(index.all_var_atoms(nn), &[1, 4]);
        assert_eq!(index.var_atoms(nl), &[4, 5]);
        assert_eq!(index.all_var_atoms(nl), &[4, 5]);
    }

    #[test]
    fn eval_var_all_atoms_sees_pinned_future_epoch_penalties() {
        let mut b: IrBuilder<&str, &str, &str, &str> = IrBuilder::new();
        let x0 = b.declare_base_var("x0", VarKind::Bool).unwrap();
        let x1 = b.declare_base_var("x1", VarKind::Bool).unwrap();
        let x2 = b.declare_base_var("x2", VarKind::Bool).unwrap();

        // Local epoch-0 penalty: +3 * x0.
        let e_local = b.lin_expr([(NodeId::Base(x0), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(3), e_local, "local_e0");

        // Cross-epoch penalty closing in epoch 2: +50 * (x0 AND x2).
        let def_both = b.extra_bool_and([
            BoolLit::Pos(NodeId::Base(x0)),
            BoolLit::Pos(NodeId::Base(x2)),
        ]);
        let both = b.define_extra("both", def_both).unwrap();
        let e_both = b.lin_expr([(NodeId::Extra(both), 1)], 0);
        b.add_objective_tagged(ObjectiveWeight::integer(50), e_both, "cross_e0_e2");

        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "e0".to_string(),
                    vars: vec![x0],
                    visual_week: Some(0),
                },
                Epoch {
                    label: "e1".to_string(),
                    vars: vec![x1],
                    visual_week: Some(1),
                },
                Epoch {
                    label: "e2".to_string(),
                    vars: vec![x2],
                    visual_week: Some(2),
                },
            ],
        };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let obj_index = ObjectiveIndex::build(&model, &compiled);
        let mut prop = Propagator::new(&compiled);
        prop.propagate_root(&compiled).unwrap();
        let mut scratch = ObjEvalScratch::new(model.num_extras());

        let n_x0 = PropNodeId::new(x0.as_u32());
        let n_x2 = PropNodeId::new(x2.as_u32());

        // Pin future epoch-2 variable x2 = 1 at level 1 (as during LNS repair).
        prop.push_level();
        prop.assign_and_propagate(&compiled, n_x2, 1).unwrap();

        // Constructive `eval_var_atoms` ignores the epoch-2 penalty when probing x0.
        let filtered_1 =
            scratch.eval_var_atoms(&model, &compiled, &prop.state, &obj_index, n_x0, 1);
        let filtered_0 =
            scratch.eval_var_atoms(&model, &compiled, &prop.state, &obj_index, n_x0, 0);
        assert!((filtered_1 - 3.0).abs() < 1e-12, "got {filtered_1}");
        assert!(filtered_0.abs() < 1e-12, "got {filtered_0}");

        // LNS `eval_var_all_atoms` sees the exact future-epoch penalty (+3 + +50 = 53.0).
        let all_1 = scratch.eval_var_all_atoms(&model, &compiled, &prop.state, &obj_index, n_x0, 1);
        let all_0 = scratch.eval_var_all_atoms(&model, &compiled, &prop.state, &obj_index, n_x0, 0);
        assert!((all_1 - 53.0).abs() < 1e-12, "got {all_1}");
        assert!(all_0.abs() < 1e-12, "got {all_0}");

        // Rewind and pin x2 = 0: future-epoch penalty drops to 0, leaving only +3.0.
        prop.undo_to_level(&compiled, 0);
        prop.push_level();
        prop.assign_and_propagate(&compiled, n_x2, 0).unwrap();
        let all_1_x2_0 =
            scratch.eval_var_all_atoms(&model, &compiled, &prop.state, &obj_index, n_x0, 1);
        assert!((all_1_x2_0 - 3.0).abs() < 1e-12, "got {all_1_x2_0}");
    }

    #[test]
    fn iterative_dag_eval_handles_all_8_extras_and_deep_chain() {
        let mut b: IrBuilder<String, String, &str, &str> = IrBuilder::new();
        let x = b
            .declare_base_var("x".into(), VarKind::Int { min: -4, max: 6 })
            .unwrap();
        let y = b
            .declare_base_var("y".into(), VarKind::Int { min: -2, max: 4 })
            .unwrap();
        let p = b.declare_base_var("p".into(), VarKind::Bool).unwrap();
        let q = b.declare_base_var("q".into(), VarKind::Bool).unwrap();

        let def_and =
            b.extra_bool_and([BoolLit::Pos(NodeId::Base(p)), BoolLit::Neg(NodeId::Base(q))]);
        let e_and = b.define_extra("and".into(), def_and).unwrap();
        let def_or =
            b.extra_bool_or([BoolLit::Pos(NodeId::Base(p)), BoolLit::Pos(NodeId::Base(q))]);
        let e_or = b.define_extra("or".into(), def_or).unwrap();
        let def_dot = b.extra_bool_dot([(
            BoolLit::Pos(NodeId::Base(p)),
            BoolLit::Pos(NodeId::Extra(e_or)),
        )]);
        let e_dot = b.define_extra("dot".into(), def_dot).unwrap();
        let lx_plus_y = b.lin_expr([(NodeId::Base(x), 1), (NodeId::Base(y), 1)], 0);
        let e_reify = b
            .define_extra("reify".into(), ExtraDef::Reify(LinPred::geq(lx_plus_y, 3)))
            .unwrap();
        let l1 = b.lin_expr([(NodeId::Base(x), 1)], 0);
        let l2 = b.lin_expr([(NodeId::Base(y), 2)], -1);
        let def_min = b.extra_int_min([l1, l2]);
        let e_min = b.define_extra("min".into(), def_min).unwrap();
        let def_max = b.extra_int_max([l1, l2]);
        let e_max = b.define_extra("max".into(), def_max).unwrap();
        let l_diff = b.lin_expr([(NodeId::Base(x), 1), (NodeId::Base(y), -1)], -2);
        let e_mz = b
            .define_extra("mz".into(), ExtraDef::MaxZero(l_diff))
            .unwrap();
        let e_abs = b.define_extra("abs".into(), ExtraDef::Abs(l_diff)).unwrap();

        for id in [e_and, e_or, e_dot, e_reify, e_min, e_max, e_mz, e_abs] {
            b.force_extra(id);
        }

        // Build a 40-layer deep chain to verify full-depth iterative evaluation without recursion.
        let mut prev = NodeId::Base(p);
        let mut last_chain_id = None;
        for layer in 0..40 {
            let def_c = b.extra_bool_or([BoolLit::Pos(prev)]);
            let next = b.define_extra(format!("chain_{layer}"), def_c).unwrap();
            prev = NodeId::Extra(next);
            last_chain_id = Some(next);
        }
        b.force_extra(last_chain_id.unwrap());

        let model = b.build().unwrap();
        let e_and = model.extra_id(&"and".into()).unwrap();
        let e_or = model.extra_id(&"or".into()).unwrap();
        let e_dot = model.extra_id(&"dot".into()).unwrap();
        let e_reify = model.extra_id(&"reify".into()).unwrap();
        let e_min = model.extra_id(&"min".into()).unwrap();
        let e_max = model.extra_id(&"max".into()).unwrap();
        let e_mz = model.extra_id(&"mz".into()).unwrap();
        let e_abs = model.extra_id(&"abs".into()).unwrap();
        let prev = NodeId::Extra(model.extra_id(&"chain_39".into()).unwrap());
        let compiled = CompiledProblem::compile(&model, &EpochPlan::single(&model)).unwrap();
        let state = BoundTrail::new(&compiled);
        let mut scratch = ObjEvalScratch::new(model.num_extras());

        // Baseline for unfixed y in [-2, 4] is midpoint 1; for unfixed q is 0.
        let np = PropNodeId::new(p.as_u32());
        let nx = PropNodeId::new(x.as_u32());

        assert_eq!(
            scratch.eval_node(&model, &compiled, &state, np, 1, NodeId::Extra(e_and)),
            1
        );
        assert_eq!(
            scratch.eval_node(&model, &compiled, &state, np, 0, NodeId::Extra(e_or)),
            0
        );
        assert_eq!(
            scratch.eval_node(&model, &compiled, &state, np, 1, NodeId::Extra(e_dot)),
            1
        );
        assert_eq!(scratch.eval_node(&model, &compiled, &state, np, 1, prev), 1);
        assert_eq!(scratch.eval_node(&model, &compiled, &state, np, 0, prev), 0);

        // Probe x = 4 with y baseline = 1 => x + y = 5 >= 3 (reify = 1),
        // l1 = 4, l2 = 2*1 - 1 = 1 => min = 1, max = 4, l_diff = 4 - 1 - 2 = 1 => mz = 1, abs = 1.
        assert_eq!(
            scratch.eval_node(&model, &compiled, &state, nx, 4, NodeId::Extra(e_reify)),
            1
        );
        assert_eq!(
            scratch.eval_node(&model, &compiled, &state, nx, 4, NodeId::Extra(e_min)),
            1
        );
        assert_eq!(
            scratch.eval_node(&model, &compiled, &state, nx, 4, NodeId::Extra(e_max)),
            4
        );
        assert_eq!(
            scratch.eval_node(&model, &compiled, &state, nx, 4, NodeId::Extra(e_mz)),
            1
        );
        assert_eq!(
            scratch.eval_node(&model, &compiled, &state, nx, 4, NodeId::Extra(e_abs)),
            1
        );

        // Probe x = -3 with y baseline = 1 => l_diff = -3 - 1 - 2 = -6 => mz = 0, abs = 6.
        assert_eq!(
            scratch.eval_node(&model, &compiled, &state, nx, -3, NodeId::Extra(e_mz)),
            0
        );
        assert_eq!(
            scratch.eval_node(&model, &compiled, &state, nx, -3, NodeId::Extra(e_abs)),
            6
        );
    }

    #[test]
    fn demand_pressure_covers_direct_implies_and_1hop_bool_dot() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let sig = b.declare_base_var("sig", VarKind::Bool).unwrap();
        let gii0 = b.declare_base_var("gii0", VarKind::Bool).unwrap();
        let gii1 = b.declare_base_var("gii1", VarKind::Bool).unwrap();
        let cond = b.declare_base_var("cond", VarKind::Bool).unwrap();

        // StudentAtInterrogation_0 = BoolDot([(sig, gii0)])
        let def0 = b.extra_bool_dot([(
            BoolLit::Pos(NodeId::Base(sig)),
            BoolLit::Pos(NodeId::Base(gii0)),
        )]);
        let sai0 = b.define_extra("sai0", def0).unwrap();
        let def1 = b.extra_bool_dot([(
            BoolLit::Pos(NodeId::Base(sig)),
            BoolLit::Pos(NodeId::Base(gii1)),
        )]);
        let sai1 = b.define_extra("sai1", def1).unwrap();

        // Periodicity lower bound: sai0 + sai1 >= 1
        let e_per = b.lin_expr([(NodeId::Extra(sai0), 1), (NodeId::Extra(sai1), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_per, 1)), "per");

        // Conditional lower bound: cond => gii0 + gii1 >= 1
        let e_imp = b.lin_expr([(NodeId::Base(gii0), 1), (NodeId::Base(gii1), 1)], 0);
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(NodeId::Base(cond)),
                target: LinPred::geq(e_imp, 1),
            },
            "imp",
        );
        // Dummy constant expr usage check
        let _ = LinExprRef::ZERO;

        let model = b.build().unwrap();
        let compiled = CompiledProblem::compile(&model, &EpochPlan::single(&model)).unwrap();
        let mut prop = Propagator::new(&compiled);
        prop.propagate_root(&compiled).unwrap();

        let n_sig = PropNodeId::new(sig.as_u32());
        let n_gii0 = PropNodeId::new(gii0.as_u32());
        let n_cond = PropNodeId::new(cond.as_u32());

        // Initially sig and gii0 are unfixed, cond is unfixed (inactive).
        // For gii0: 1-hop BoolDot with unfixed partner sig gives coupling 0.5.
        // Periodicity constraint: -sai0 - sai1 <= -1 -> min_act = -2, rhs = -1 => slack = 1 => urgency = 1 / 2 = 0.5.
        // Total for gii0 = 0.5 * 0.5 = 0.25.
        let p_before = demand_pressure(&compiled, &prop.state, n_gii0);
        assert!((p_before - 0.25).abs() < 1e-12, "got {p_before}");

        // Fix sig = 1 -> partner is now fixed to 1 -> coupling becomes 1.0 => urgency = 0.5.
        prop.push_level();
        prop.assign_and_propagate(&compiled, n_sig, 1).unwrap();
        let p_sig1 = demand_pressure(&compiled, &prop.state, n_gii0);
        assert!((p_sig1 - 0.5).abs() < 1e-12, "got {p_sig1}");

        // Also fix cond = 1 -> direct Implies constraint becomes active (slack = 1 => +0.5 => total 1.0).
        prop.push_level();
        prop.assign_and_propagate(&compiled, n_cond, 1).unwrap();
        let p_cond1 = demand_pressure(&compiled, &prop.state, n_gii0);
        assert!((p_cond1 - 1.0).abs() < 1e-12, "got {p_cond1}");

        // Fix gii0 = 1 -> both constraints become entailed (max_act <= rhs) => pressure drops to 0.
        prop.push_level();
        prop.assign_and_propagate(&compiled, n_gii0, 1).unwrap();
        let p_entailed = demand_pressure(&compiled, &prop.state, n_gii0);
        assert!(p_entailed.abs() < 1e-12, "got {p_entailed}");
    }

    #[test]
    fn demand_pressure_ignores_satisfied_at_lb_and_future_epoch_extras() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x0 = b.declare_base_var("x0", VarKind::Bool).unwrap();
        let x1 = b.declare_base_var("x1", VarKind::Bool).unwrap();
        let y = b.declare_base_var("y", VarKind::Bool).unwrap();

        // Coupling constraint: y - x0 - x1 <= 0 (satisfied at lb = 0 until y = 1).
        let e_couple = b.lin_expr(
            [
                (NodeId::Base(y), 1),
                (NodeId::Base(x0), -1),
                (NodeId::Base(x1), -1),
            ],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e_couple, 0)), "couple");

        // Cross-epoch BoolDot(x0, y) feeding a future-epoch lower bound `z >= 1`.
        let def_z = b.extra_bool_dot([(
            BoolLit::Pos(NodeId::Base(x0)),
            BoolLit::Pos(NodeId::Base(y)),
        )]);
        let z = b.define_extra("z", def_z).unwrap();
        let e_z = b.lin_expr([(NodeId::Extra(z), 1)], 0);
        // Use y2 so z >= 1 doesn't immediately force x0 = 1 at root.
        let y2 = b.declare_base_var("y2", VarKind::Bool).unwrap();
        let e_lb = b.lin_expr([(NodeId::Extra(z), 1), (NodeId::Base(y2), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e_lb, 1)), "future_lb");
        let _ = e_z;

        let model = b.build().unwrap();
        let plan = EpochPlan {
            epochs: vec![
                Epoch {
                    label: "e0".to_string(),
                    vars: vec![x0, x1],
                    visual_week: None,
                },
                Epoch {
                    label: "e1".to_string(),
                    vars: vec![y, y2],
                    visual_week: Some(0),
                },
            ],
        };
        let compiled = CompiledProblem::compile(&model, &plan).unwrap();
        let mut prop = Propagator::new(&compiled);
        prop.propagate_root(&compiled).unwrap();

        let n_x0 = PropNodeId::new(x0.as_u32());
        let n_y = PropNodeId::new(y.as_u32());

        // In epoch 0: `couple` is satisfied at lb (lb_act = 0 <= 0) AND `z` has
        // `extra_max_epoch == 1 > 0`, so x0 receives zero bogus demand pressure!
        assert!(
            demand_pressure(&compiled, &prop.state, n_x0).abs() < 1e-12,
            "x0 must not receive demand pressure from satisfied-at-lb or future-epoch extras"
        );

        // Once y = 1: `couple` now has lb_act = 1 > 0, so x0 receives active demand pressure!
        prop.push_level();
        prop.assign_and_propagate(&compiled, n_y, 1).unwrap();
        assert!(
            demand_pressure(&compiled, &prop.state, n_x0) > 0.0,
            "x0 must receive demand pressure once y = 1 makes lb_act > rhs"
        );
    }

    #[test]
    fn scarcity_penalty_prefers_higher_remaining_global_quota_and_less_contended_slot() {
        let mut b: IrBuilder<String, &str, String> = IrBuilder::new();

        // 1. Two global 10-epoch quotas: tight (remaining = 1 / 10) vs loose (remaining = 4 / 10).
        let tight_vars: Vec<_> = (0..10)
            .map(|w| {
                b.declare_base_var(format!("qt_{w}"), VarKind::Bool)
                    .unwrap()
            })
            .collect();
        let loose_vars: Vec<_> = (0..10)
            .map(|w| {
                b.declare_base_var(format!("ql_{w}"), VarKind::Bool)
                    .unwrap()
            })
            .collect();
        let e_qt = b.lin_expr(
            tight_vars
                .iter()
                .map(|&v| (NodeId::Base(v), 1))
                .collect::<Vec<_>>(),
            0,
        );
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::leq(e_qt, 1)),
            "quota_tight".into(),
        );
        let e_ql = b.lin_expr(
            loose_vars
                .iter()
                .map(|&v| (NodeId::Base(v), 1))
                .collect::<Vec<_>>(),
            0,
        );
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::leq(e_ql, 4)),
            "quota_loose".into(),
        );

        // 2. Two local epoch-0 mutexes: hot (10 competitors) vs cool (2 competitors).
        let hot_vars: Vec<_> = (0..10)
            .map(|i| {
                b.declare_base_var(format!("hot_{i}"), VarKind::Bool)
                    .unwrap()
            })
            .collect();
        let cool_vars: Vec<_> = (0..2)
            .map(|i| {
                b.declare_base_var(format!("cool_{i}"), VarKind::Bool)
                    .unwrap()
            })
            .collect();
        let e_hot = b.lin_expr(
            hot_vars
                .iter()
                .map(|&v| (NodeId::Base(v), 1))
                .collect::<Vec<_>>(),
            0,
        );
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::leq(e_hot, 1)),
            "mutex_hot".into(),
        );
        let e_cool = b.lin_expr(
            cool_vars
                .iter()
                .map(|&v| (NodeId::Base(v), 1))
                .collect::<Vec<_>>(),
            0,
        );
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::leq(e_cool, 1)),
            "mutex_cool".into(),
        );

        // 3. Local multi-capacity constraint (rhs = 2, 4 competitors) -> scope_weight = 0.55.
        let cap_vars: Vec<_> = (0..4)
            .map(|i| {
                b.declare_base_var(format!("cap_{i}"), VarKind::Bool)
                    .unwrap()
            })
            .collect();
        let e_cap = b.lin_expr(
            cap_vars
                .iter()
                .map(|&v| (NodeId::Base(v), 1))
                .collect::<Vec<_>>(),
            0,
        );
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::leq(e_cap, 2)),
            "local_cap2".into(),
        );

        // 4. Conditional Implies upper bound (inactive until cond = 1) + 1-hop BoolOr.
        let cond = b.declare_base_var("cond".into(), VarKind::Bool).unwrap();
        let imp_a = b.declare_base_var("imp_a".into(), VarKind::Bool).unwrap();
        let imp_b = b.declare_base_var("imp_b".into(), VarKind::Bool).unwrap();
        let e_imp = b.lin_expr([(NodeId::Base(imp_a), 1), (NodeId::Base(imp_b), 1)], 0);
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(NodeId::Base(cond)),
                target: LinPred::leq(e_imp, 1),
            },
            "cond_mutex".into(),
        );

        let hop_x = b.declare_base_var("hop_x".into(), VarKind::Bool).unwrap();
        let hop_y = b.declare_base_var("hop_y".into(), VarKind::Bool).unwrap();
        let hop_peer = b
            .declare_base_var("hop_peer".into(), VarKind::Bool)
            .unwrap();
        let def_or = b.extra_bool_or([
            BoolLit::Pos(NodeId::Base(hop_x)),
            BoolLit::Pos(NodeId::Base(hop_y)),
        ]);
        let or_extra = b.define_extra("or_hop", def_or).unwrap();
        let e_or_cap = b.lin_expr(
            [(NodeId::Extra(or_extra), 1), (NodeId::Base(hop_peer), 1)],
            0,
        );
        b.add_constraint(
            ConstraintExpr::Linear(LinPred::leq(e_or_cap, 1)),
            "or_mutex".into(),
        );

        let model = b.build().unwrap();
        let mut ep0_vars = vec![
            tight_vars[0],
            loose_vars[0],
            cond,
            imp_a,
            imp_b,
            hop_x,
            hop_y,
            hop_peer,
        ];
        ep0_vars.extend_from_slice(&hot_vars);
        ep0_vars.extend_from_slice(&cool_vars);
        ep0_vars.extend_from_slice(&cap_vars);

        let mut epochs = Vec::with_capacity(10);
        epochs.push(Epoch {
            label: "E0".into(),
            vars: ep0_vars,
            visual_week: Some(0),
        });
        for w in 1..10 {
            epochs.push(Epoch {
                label: format!("E{w}"),
                vars: vec![tight_vars[w], loose_vars[w]],
                visual_week: Some(w),
            });
        }

        let compiled = CompiledProblem::compile(&model, &EpochPlan { epochs }).unwrap();
        let mut prop = Propagator::new(&compiled);
        prop.propagate_root(&compiled).unwrap();

        // Global quotas:
        // tight: scope=1.0, pressure=1/(1+1)=0.5, contention=(10-1)/10=0.9 => 0.45.
        // loose: scope=1.0, pressure=1/(4+1)=0.2, contention=(10-4)/10=0.6 => 0.12.
        let p_tight = scarcity_penalty(
            &compiled,
            &prop.state,
            PropNodeId::new(tight_vars[0].as_u32()),
        );
        let p_loose = scarcity_penalty(
            &compiled,
            &prop.state,
            PropNodeId::new(loose_vars[0].as_u32()),
        );
        assert!((p_tight - 0.45).abs() < 1e-12, "got {p_tight}");
        assert!((p_loose - 0.12).abs() < 1e-12, "got {p_loose}");
        assert!(p_tight > p_loose);

        // Local mutexes:
        // hot (10 competitors): scope=0.35, pressure=0.5, contention=0.9 => 0.1575.
        // cool (2 competitors): scope=0.35, pressure=0.5, contention=0.5 => 0.0875.
        let p_hot = scarcity_penalty(
            &compiled,
            &prop.state,
            PropNodeId::new(hot_vars[0].as_u32()),
        );
        let p_cool = scarcity_penalty(
            &compiled,
            &prop.state,
            PropNodeId::new(cool_vars[0].as_u32()),
        );
        assert!((p_hot - 0.1575).abs() < 1e-12, "got {p_hot}");
        assert!((p_cool - 0.0875).abs() < 1e-12, "got {p_cool}");
        assert!(p_hot > p_cool);

        // Local multi-capacity (rhs = 2, 4 competitors):
        // scope=0.55, pressure=1/3, contention=2/4=0.5 => 0.55 / 6.0.
        let p_cap = scarcity_penalty(
            &compiled,
            &prop.state,
            PropNodeId::new(cap_vars[0].as_u32()),
        );
        let expected_cap = 0.55 * (1.0 / 3.0) * 0.5;
        assert!((p_cap - expected_cap).abs() < 1e-12, "got {p_cap}");

        // Inactive Implies contributes 0.0 until cond = 1.
        let n_imp_a = PropNodeId::new(imp_a.as_u32());
        assert_eq!(scarcity_penalty(&compiled, &prop.state, n_imp_a), 0.0);
        prop.push_level();
        prop.assign_and_propagate(&compiled, PropNodeId::new(cond.as_u32()), 1)
            .unwrap();
        let p_imp_active = scarcity_penalty(&compiled, &prop.state, n_imp_a);
        assert!((p_imp_active - 0.0875).abs() < 1e-12, "got {p_imp_active}");

        // 1-hop BoolOr forward extra: coupling 1.0 into local mutex of size 2 => 0.0875.
        let p_hop = scarcity_penalty(&compiled, &prop.state, PropNodeId::new(hop_x.as_u32()));
        assert!((p_hop - 0.0875).abs() < 1e-12, "got {p_hop}");

        // Entailed constraint (fix hop_peer = 0 -> max_act <= 1) drops penalty to 0.0.
        prop.push_level();
        prop.assign_and_propagate(&compiled, PropNodeId::new(hop_peer.as_u32()), 0)
            .unwrap();
        assert_eq!(
            scarcity_penalty(&compiled, &prop.state, PropNodeId::new(hop_x.as_u32())),
            0.0
        );
    }
}
