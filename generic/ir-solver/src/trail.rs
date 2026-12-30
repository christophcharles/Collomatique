//! O(1) reversible bound trail and exact incremental `i128` activity tracking.

use crate::compile::{CompiledProblem, ConstraintIdx, PropExtraIdx, PropNodeId};

/// Origin of a bound tightening or propagation conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictSource {
    RootInfeasible,
    Constraint(ConstraintIdx),
    Extra(PropExtraIdx),
    Decision(PropNodeId),
}

const _: () = assert!(std::mem::size_of::<ConflictSource>() == 8);

const BOUND_SIDE_UB_BIT: u32 = 1u32 << 31;
const BOUND_LEVEL_MASK: u32 = !BOUND_SIDE_UB_BIT;

/// Which side of a node's `[lb, ub]` interval was modified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundSide {
    Lb,
    Ub,
}

/// Single reversible bound modification recorded on [`BoundTrail`].
///
/// Restores only the modified side (`lb` or `ub`) plus its previous causal decision level
/// and reason, staying strictly 24 bytes wide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundChange {
    pub old_val: i64,
    pub old_reason: ConflictSource,
    pub node: PropNodeId,
    /// Low 31 bits: previous decision level (`0..=2^31 - 1`); bit 31: `0 = Lb`, `1 = Ub`.
    pub old_level_and_side: u32,
}

const _: () = assert!(std::mem::size_of::<BoundChange>() == 24);

impl BoundChange {
    #[inline]
    pub fn new_lb(
        node: PropNodeId,
        old_val: i64,
        old_level: u32,
        old_reason: ConflictSource,
    ) -> Self {
        debug_assert!(
            old_level <= BOUND_LEVEL_MASK,
            "decision level {old_level} exceeds 31-bit BoundChange capacity"
        );
        Self {
            old_val,
            old_reason,
            node,
            old_level_and_side: old_level & BOUND_LEVEL_MASK,
        }
    }

    #[inline]
    pub fn new_ub(
        node: PropNodeId,
        old_val: i64,
        old_level: u32,
        old_reason: ConflictSource,
    ) -> Self {
        debug_assert!(
            old_level <= BOUND_LEVEL_MASK,
            "decision level {old_level} exceeds 31-bit BoundChange capacity"
        );
        Self {
            old_val,
            old_reason,
            node,
            old_level_and_side: (old_level & BOUND_LEVEL_MASK) | BOUND_SIDE_UB_BIT,
        }
    }

    #[inline]
    pub fn side(self) -> BoundSide {
        if (self.old_level_and_side & BOUND_SIDE_UB_BIT) != 0 {
            BoundSide::Ub
        } else {
            BoundSide::Lb
        }
    }

    #[inline]
    pub fn old_level(self) -> u32 {
        self.old_level_and_side & BOUND_LEVEL_MASK
    }
}

/// Reversible domain bounds `[lb, ub]`, lightweight causal provenance (`lb_level`/`ub_level`,
/// `lb_reason`/`ub_reason`, `level_epoch`), and exact incremental constraint activities
/// (`min_act`, `max_act`, `lb_act`) with decision-level and epoch rollback markers.
#[derive(Debug, Clone)]
pub struct BoundTrail {
    pub lb: Vec<i64>,
    pub ub: Vec<i64>,
    pub lb_level: Vec<u32>,
    pub ub_level: Vec<u32>,
    pub lb_reason: Vec<ConflictSource>,
    pub ub_reason: Vec<ConflictSource>,
    pub min_act: Vec<i128>,
    pub max_act: Vec<i128>,
    /// Exact LHS evaluated with every term at its current lower bound (`sum_i a_i * lb_i`).
    pub lb_act: Vec<i128>,
    pub trail: Vec<BoundChange>,
    pub level_marks: Vec<usize>,
    /// Epoch index that opened decision level `lvl` (indexed by `lvl - 1`).
    pub level_epoch: Vec<usize>,
    pub epoch_level_start: Vec<usize>,
}

impl BoundTrail {
    /// Construct initial bound and activity state from a compiled problem.
    pub fn new(compiled: &CompiledProblem) -> Self {
        let lb = compiled.init_lb.clone();
        let ub = compiled.init_ub.clone();
        let num_nodes = lb.len();
        let num_c = compiled.num_constraints();
        let mut min_act = Vec::with_capacity(num_c);
        let mut max_act = Vec::with_capacity(num_c);
        let mut lb_act = Vec::with_capacity(num_c);

        for c_idx in 0..num_c {
            let mut min_a = 0i128;
            let mut max_a = 0i128;
            let mut lb_a = 0i128;
            for &(node, coeff) in compiled.constraint_terms(ConstraintIdx::new(c_idx as u32)) {
                let lo = lb[node.index()] as i128;
                let hi = ub[node.index()] as i128;
                lb_a += coeff * lo;
                if coeff > 0 {
                    min_a += coeff * lo;
                    max_a += coeff * hi;
                } else {
                    min_a += coeff * hi;
                    max_a += coeff * lo;
                }
            }
            min_act.push(min_a);
            max_act.push(max_a);
            lb_act.push(lb_a);
        }

        Self {
            lb,
            ub,
            lb_level: vec![0; num_nodes],
            ub_level: vec![0; num_nodes],
            lb_reason: vec![ConflictSource::RootInfeasible; num_nodes],
            ub_reason: vec![ConflictSource::RootInfeasible; num_nodes],
            min_act,
            max_act,
            lb_act,
            trail: Vec::new(),
            level_marks: Vec::new(),
            level_epoch: Vec::new(),
            epoch_level_start: vec![0; compiled.epochs.len()],
        }
    }

    /// Current decision level (`0` at root).
    #[inline]
    pub fn current_level(&self) -> usize {
        self.level_marks.len()
    }

    /// Open a new decision level tagged with `epoch_idx` and return the new level index.
    #[inline]
    pub fn push_level_for_epoch(&mut self, epoch_idx: usize) -> usize {
        debug_assert_eq!(self.level_marks.len(), self.level_epoch.len());
        debug_assert!(
            self.level_marks.len() < BOUND_LEVEL_MASK as usize,
            "decision level depth exceeds 31-bit BoundChange capacity"
        );
        self.level_marks.push(self.trail.len());
        self.level_epoch.push(epoch_idx);
        self.level_marks.len()
    }

    /// Test-only helper opening a decision level tagged with epoch `0`.
    #[cfg(test)]
    #[inline]
    pub fn push_level(&mut self) -> usize {
        self.push_level_for_epoch(0)
    }

    /// Record the current decision level as the entry point of `epoch`.
    #[inline]
    pub fn mark_epoch_start(&mut self, epoch: usize) {
        self.epoch_level_start[epoch] = self.current_level();
    }

    /// Return the recorded entry decision level of `epoch`.
    #[inline]
    pub fn epoch_start_level(&self, epoch: usize) -> usize {
        self.epoch_level_start[epoch]
    }

    /// Returns `true` iff `node` is fixed to a singleton value (`lb == ub`).
    #[inline]
    pub fn is_fixed(&self, node: PropNodeId) -> bool {
        let i = node.index();
        self.lb[i] == self.ub[i]
    }

    /// Apply a strictly tighter lower bound `new_lb` (`lb[node] < new_lb <= ub[node]`),
    /// recording the change on the trail (for levels > 0), updating causal provenance,
    /// and updating incremental constraint activities.
    #[inline]
    pub fn apply_lb(
        &mut self,
        compiled: &CompiledProblem,
        node: PropNodeId,
        new_lb: i64,
        reason: ConflictSource,
    ) {
        let idx = node.index();
        let old_lb = self.lb[idx];
        let old_ub = self.ub[idx];
        debug_assert!(
            new_lb > old_lb && new_lb <= old_ub,
            "invalid apply_lb({new_lb}) for [{old_lb}, {old_ub}]"
        );
        let cur_lvl = self.level_marks.len() as u32;
        if cur_lvl > 0 {
            self.trail.push(BoundChange::new_lb(
                node,
                old_lb,
                self.lb_level[idx],
                self.lb_reason[idx],
            ));
        }
        let dlb = (new_lb as i128) - (old_lb as i128);
        self.lb[idx] = new_lb;
        self.lb_level[idx] = cur_lvl;
        self.lb_reason[idx] = reason;
        for &(c, coeff) in compiled.node_constraints(node) {
            if coeff > 0 {
                let delta = coeff * dlb;
                self.min_act[c.index()] += delta;
                self.lb_act[c.index()] += delta;
            } else if coeff < 0 {
                let delta = coeff * dlb;
                self.max_act[c.index()] += delta;
                self.lb_act[c.index()] += delta;
            }
        }
    }

    /// Apply a strictly tighter upper bound `new_ub` (`lb[node] <= new_ub < ub[node]`),
    /// recording the change on the trail (for levels > 0), updating causal provenance,
    /// and updating incremental constraint activities.
    #[inline]
    pub fn apply_ub(
        &mut self,
        compiled: &CompiledProblem,
        node: PropNodeId,
        new_ub: i64,
        reason: ConflictSource,
    ) {
        let idx = node.index();
        let old_lb = self.lb[idx];
        let old_ub = self.ub[idx];
        debug_assert!(
            new_ub < old_ub && new_ub >= old_lb,
            "invalid apply_ub({new_ub}) for [{old_lb}, {old_ub}]"
        );
        let cur_lvl = self.level_marks.len() as u32;
        if cur_lvl > 0 {
            self.trail.push(BoundChange::new_ub(
                node,
                old_ub,
                self.ub_level[idx],
                self.ub_reason[idx],
            ));
        }
        let dub = (new_ub as i128) - (old_ub as i128);
        self.ub[idx] = new_ub;
        self.ub_level[idx] = cur_lvl;
        self.ub_reason[idx] = reason;
        for &(c, coeff) in compiled.node_constraints(node) {
            if coeff > 0 {
                self.max_act[c.index()] += coeff * dub;
            } else if coeff < 0 {
                self.min_act[c.index()] += coeff * dub;
            }
        }
    }

    /// Undo all bound modifications made above `target_level` in exact LIFO order.
    #[inline]
    pub fn undo_to_level(&mut self, compiled: &CompiledProblem, target_level: usize) {
        self.undo_to_level_with(compiled, target_level, |_| {});
    }

    /// Undo all bound modifications made above `target_level` in exact LIFO order,
    /// invoking `on_unfix(node)` for every popped entry whose restored domain is non-singleton.
    pub fn undo_to_level_with<F: FnMut(PropNodeId)>(
        &mut self,
        compiled: &CompiledProblem,
        target_level: usize,
        mut on_unfix: F,
    ) {
        if target_level >= self.level_marks.len() {
            return;
        }
        let mark = self.level_marks[target_level];
        self.level_marks.truncate(target_level);
        self.level_epoch.truncate(target_level);

        while self.trail.len() > mark {
            let change = self.trail.pop().expect("trail.len() > mark");
            let idx = change.node.index();
            match change.side() {
                BoundSide::Lb => {
                    let cur_lb = self.lb[idx];
                    let dlb = (change.old_val as i128) - (cur_lb as i128);
                    self.lb[idx] = change.old_val;
                    self.lb_level[idx] = change.old_level();
                    self.lb_reason[idx] = change.old_reason;
                    if dlb != 0 {
                        for &(c, coeff) in compiled.node_constraints(change.node) {
                            if coeff > 0 {
                                let d_lo = coeff * dlb;
                                self.min_act[c.index()] += d_lo;
                                self.lb_act[c.index()] += d_lo;
                            } else if coeff < 0 {
                                let d_lo = coeff * dlb;
                                self.max_act[c.index()] += d_lo;
                                self.lb_act[c.index()] += d_lo;
                            }
                        }
                    }
                }
                BoundSide::Ub => {
                    let cur_ub = self.ub[idx];
                    let dub = (change.old_val as i128) - (cur_ub as i128);
                    self.ub[idx] = change.old_val;
                    self.ub_level[idx] = change.old_level();
                    self.ub_reason[idx] = change.old_reason;
                    if dub != 0 {
                        for &(c, coeff) in compiled.node_constraints(change.node) {
                            if coeff > 0 {
                                self.max_act[c.index()] += coeff * dub;
                            } else if coeff < 0 {
                                self.min_act[c.index()] += coeff * dub;
                            }
                        }
                    }
                }
            }
            if self.lb[idx] < self.ub[idx] {
                on_unfix(change.node);
            }
        }
    }

    /// Recompute `(min_act, max_act, lb_act)` from scratch for every constraint (debug/test oracle).
    pub fn recompute_activities(
        &self,
        compiled: &CompiledProblem,
    ) -> (Vec<i128>, Vec<i128>, Vec<i128>) {
        let num_c = compiled.num_constraints();
        let mut min_a_vec = Vec::with_capacity(num_c);
        let mut max_a_vec = Vec::with_capacity(num_c);
        let mut lb_a_vec = Vec::with_capacity(num_c);
        for c_idx in 0..num_c {
            let mut min_a = 0i128;
            let mut max_a = 0i128;
            let mut lb_a = 0i128;
            for &(node, coeff) in compiled.constraint_terms(ConstraintIdx::new(c_idx as u32)) {
                let lo = self.lb[node.index()] as i128;
                let hi = self.ub[node.index()] as i128;
                lb_a += coeff * lo;
                if coeff > 0 {
                    min_a += coeff * lo;
                    max_a += coeff * hi;
                } else {
                    min_a += coeff * hi;
                    max_a += coeff * lo;
                }
            }
            min_a_vec.push(min_a);
            max_a_vec.push(max_a);
            lb_a_vec.push(lb_a);
        }
        (min_a_vec, max_a_vec, lb_a_vec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::EpochPlan;
    use collomatique_model_ir::{BoolLit, ConstraintExpr, IrBuilder, LinPred, NodeId, VarKind};

    fn assert_activities_exact(trail: &BoundTrail, compiled: &CompiledProblem) {
        let (exp_min, exp_max, exp_lb) = trail.recompute_activities(compiled);
        assert_eq!(trail.min_act, exp_min, "min_act drifted");
        assert_eq!(trail.max_act, exp_max, "max_act drifted");
        assert_eq!(trail.lb_act, exp_lb, "lb_act drifted");
    }

    #[test]
    fn multi_level_multi_tightening_undo_is_bit_exact() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x = b
            .declare_base_var("x", VarKind::Int { min: -4, max: 6 })
            .unwrap();
        let y = b
            .declare_base_var("y", VarKind::Int { min: -3, max: 5 })
            .unwrap();
        let c = b.declare_base_var("c", VarKind::Bool).unwrap();

        let e1 = b.lin_expr([(NodeId::Base(x), 3), (NodeId::Base(y), -2)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e1, 5)), "c1");
        let e2 = b.lin_expr([(NodeId::Base(c), 2), (NodeId::Base(x), -1)], 0);
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(NodeId::Base(c)),
                target: LinPred::leq(e2, 4),
            },
            "c2_self_cond",
        );

        let model = b.build().unwrap();
        let compiled = CompiledProblem::compile(&model, &EpochPlan::single(&model)).unwrap();
        let mut trail = BoundTrail::new(&compiled);
        assert_activities_exact(&trail, &compiled);

        let nx = PropNodeId::new(0);
        let ny = PropNodeId::new(1);
        let nc = PropNodeId::new(2);

        let snap_l0 = (
            trail.lb.clone(),
            trail.ub.clone(),
            trail.min_act.clone(),
            trail.max_act.clone(),
            trail.lb_act.clone(),
        );

        // Level 1: multiple tightenings on the same node nx at the same level!
        assert_eq!(trail.push_level(), 1);
        trail.mark_epoch_start(0);
        assert_eq!(trail.epoch_start_level(0), 1);

        trail.apply_lb(&compiled, nx, -1, ConflictSource::Decision(nx));
        assert_activities_exact(&trail, &compiled);
        trail.apply_ub(
            &compiled,
            nx,
            4,
            ConflictSource::Constraint(ConstraintIdx::new(0)),
        );
        assert_activities_exact(&trail, &compiled);
        trail.apply_lb(
            &compiled,
            nx,
            2,
            ConflictSource::Constraint(ConstraintIdx::new(1)),
        );
        assert_activities_exact(&trail, &compiled);
        trail.apply_ub(&compiled, ny, 2, ConflictSource::Decision(ny));
        assert_activities_exact(&trail, &compiled);

        let snap_l1 = (
            trail.lb.clone(),
            trail.ub.clone(),
            trail.min_act.clone(),
            trail.max_act.clone(),
            trail.lb_act.clone(),
        );

        // Level 2: fix nx, ny, nc
        assert_eq!(trail.push_level(), 2);
        trail.apply_lb(&compiled, nx, 3, ConflictSource::Decision(nx));
        trail.apply_ub(&compiled, nx, 3, ConflictSource::Decision(nx));
        trail.apply_lb(
            &compiled,
            ny,
            2,
            ConflictSource::Constraint(ConstraintIdx::new(0)),
        );
        trail.apply_lb(&compiled, nc, 1, ConflictSource::Decision(nc));
        assert!(trail.is_fixed(nx));
        assert!(trail.is_fixed(ny));
        assert!(trail.is_fixed(nc));
        assert_activities_exact(&trail, &compiled);

        // Undo level 2 -> level 1, recording unfixed nodes
        let mut unfixed = Vec::new();
        trail.undo_to_level_with(&compiled, 1, |n| unfixed.push(n));
        assert_eq!(trail.current_level(), 1);
        assert_eq!(
            (
                &trail.lb,
                &trail.ub,
                &trail.min_act,
                &trail.max_act,
                &trail.lb_act,
            ),
            (&snap_l1.0, &snap_l1.1, &snap_l1.2, &snap_l1.3, &snap_l1.4)
        );
        assert_activities_exact(&trail, &compiled);
        assert!(unfixed.contains(&nx));
        assert!(unfixed.contains(&ny));
        assert!(unfixed.contains(&nc));

        // Undo level 1 -> level 0
        trail.undo_to_level(&compiled, 0);
        assert_eq!(trail.current_level(), 0);
        assert!(trail.trail.is_empty());
        assert_eq!(
            (
                &trail.lb,
                &trail.ub,
                &trail.min_act,
                &trail.max_act,
                &trail.lb_act,
            ),
            (&snap_l0.0, &snap_l0.1, &snap_l0.2, &snap_l0.3, &snap_l0.4)
        );
        assert_activities_exact(&trail, &compiled);
    }

    #[test]
    fn bound_trail_undo_restores_levels_and_reasons_bit_exact() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x = b
            .declare_base_var("x", VarKind::Int { min: -5, max: 10 })
            .unwrap();
        let y = b
            .declare_base_var("y", VarKind::Int { min: 0, max: 8 })
            .unwrap();
        let z = b.declare_base_var("z", VarKind::Bool).unwrap();

        let e1 = b.lin_expr([(NodeId::Base(x), 2), (NodeId::Base(y), -3)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e1, 12)), "c1");
        let e2 = b.lin_expr([(NodeId::Base(y), 1), (NodeId::Base(z), 4)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e2, 1)), "c2");

        let model = b.build().unwrap();
        let compiled = CompiledProblem::compile(&model, &EpochPlan::single(&model)).unwrap();
        let mut trail = BoundTrail::new(&compiled);

        let nx = PropNodeId::new(0);
        let ny = PropNodeId::new(1);
        let nz = PropNodeId::new(2);
        let c0 = ConstraintIdx::new(0);
        let c1 = ConstraintIdx::new(1);
        let e0 = PropExtraIdx::new(0);

        // Level 0 root tightening (not trailed, stays after undo to level 0).
        trail.apply_lb(&compiled, nx, -2, ConflictSource::Constraint(c0));
        assert_eq!(trail.lb_level[nx.index()], 0);
        assert_eq!(trail.lb_reason[nx.index()], ConflictSource::Constraint(c0));
        assert!(trail.trail.is_empty());

        let snap_0 = trail.clone();

        // Level 1 (tagged epoch 0): tighten both Lb and Ub on nx and ny.
        assert_eq!(trail.push_level_for_epoch(0), 1);
        trail.apply_lb(&compiled, nx, 0, ConflictSource::Decision(nx));
        trail.apply_ub(&compiled, nx, 8, ConflictSource::Constraint(c0));
        trail.apply_lb(&compiled, ny, 1, ConflictSource::Extra(e0));
        assert_eq!(trail.level_epoch, vec![0]);
        assert_eq!(trail.lb_level[nx.index()], 1);
        assert_eq!(trail.ub_level[nx.index()], 1);
        assert_eq!(trail.lb_reason[nx.index()], ConflictSource::Decision(nx));
        assert_eq!(trail.ub_reason[nx.index()], ConflictSource::Constraint(c0));
        assert_eq!(trail.lb_level[ny.index()], 1);
        assert_eq!(trail.lb_reason[ny.index()], ConflictSource::Extra(e0));
        assert_activities_exact(&trail, &compiled);

        let snap_1 = trail.clone();

        // Level 2 (tagged epoch 2): multiple tightenings on the same side of nx + Ub on ny.
        assert_eq!(trail.push_level_for_epoch(2), 2);
        trail.apply_lb(&compiled, nx, 2, ConflictSource::Constraint(c1));
        trail.apply_lb(&compiled, nx, 4, ConflictSource::Extra(e0));
        trail.apply_ub(&compiled, ny, 5, ConflictSource::Decision(ny));
        assert_eq!(trail.level_epoch, vec![0, 2]);
        assert_eq!(trail.lb_level[nx.index()], 2);
        assert_eq!(trail.lb_reason[nx.index()], ConflictSource::Extra(e0));
        assert_eq!(trail.ub_level[ny.index()], 2);
        assert_eq!(trail.ub_reason[ny.index()], ConflictSource::Decision(ny));
        assert_activities_exact(&trail, &compiled);

        let snap_2 = trail.clone();

        // Level 3 (tagged epoch 5): tighten all three variables to singletons.
        assert_eq!(trail.push_level_for_epoch(5), 3);
        trail.apply_ub(&compiled, nx, 4, ConflictSource::Constraint(c1));
        trail.apply_lb(&compiled, ny, 5, ConflictSource::Constraint(c0));
        trail.apply_lb(&compiled, nz, 1, ConflictSource::Decision(nz));
        assert_eq!(trail.level_epoch, vec![0, 2, 5]);
        assert!(trail.is_fixed(nx));
        assert!(trail.is_fixed(ny));
        assert!(trail.is_fixed(nz));
        assert_activities_exact(&trail, &compiled);

        let assert_snap_eq = |actual: &BoundTrail, expected: &BoundTrail| {
            assert_eq!(actual.lb, expected.lb);
            assert_eq!(actual.ub, expected.ub);
            assert_eq!(actual.min_act, expected.min_act);
            assert_eq!(actual.max_act, expected.max_act);
            assert_eq!(actual.lb_act, expected.lb_act);
            assert_eq!(actual.lb_level, expected.lb_level);
            assert_eq!(actual.ub_level, expected.ub_level);
            assert_eq!(actual.lb_reason, expected.lb_reason);
            assert_eq!(actual.ub_reason, expected.ub_reason);
            assert_eq!(actual.level_epoch, expected.level_epoch);
            assert_eq!(actual.level_marks, expected.level_marks);
        };

        // Undo 3 -> 2
        trail.undo_to_level(&compiled, 2);
        assert_snap_eq(&trail, &snap_2);
        assert_activities_exact(&trail, &compiled);

        // Undo 2 -> 1
        trail.undo_to_level(&compiled, 1);
        assert_snap_eq(&trail, &snap_1);
        assert_activities_exact(&trail, &compiled);

        // Undo 1 -> 0
        trail.undo_to_level(&compiled, 0);
        assert_snap_eq(&trail, &snap_0);
        assert!(trail.trail.is_empty());
        assert!(trail.level_epoch.is_empty());
        assert_activities_exact(&trail, &compiled);
    }
}
