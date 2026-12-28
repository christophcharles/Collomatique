//! Bidirectional interval propagator for all 3 [`ConstraintExpr`] and all 8 [`ExtraDef`] primitives.

use std::collections::VecDeque;

use collomatique_model_ir::CmpOp;

use crate::compile::{
    CompiledProblem, ConstraintIdx, PropBoolLit, PropExtraDef, PropExtraIdx, PropLinExpr,
    PropNodeId,
};
use crate::trail::BoundTrail;
pub use crate::trail::ConflictSource;

/// Stateful bidirectional bounds propagator backed by a [`BoundTrail`].
#[derive(Debug, Clone)]
pub struct Propagator {
    pub state: BoundTrail,
    pub propagations: u64,
    constraint_queue: VecDeque<ConstraintIdx>,
    extra_queue: VecDeque<PropExtraIdx>,
    in_c_queue: Vec<bool>,
    in_e_queue: Vec<bool>,
}

impl Propagator {
    /// Create a fresh propagator initialized from `compiled`.
    pub fn new(compiled: &CompiledProblem) -> Self {
        let num_c = compiled.num_constraints();
        let num_e = compiled.num_prop_extras();
        Self {
            state: BoundTrail::new(compiled),
            propagations: 0,
            constraint_queue: VecDeque::with_capacity(num_c.min(1024)),
            extra_queue: VecDeque::with_capacity(num_e.min(256)),
            in_c_queue: vec![false; num_c],
            in_e_queue: vec![false; num_e],
        }
    }

    /// Empty both propagation queues in O(queue length).
    pub fn clear_queues(&mut self) {
        while let Some(c) = self.constraint_queue.pop_front() {
            self.in_c_queue[c.index()] = false;
        }
        while let Some(e) = self.extra_queue.pop_front() {
            self.in_e_queue[e.index()] = false;
        }
    }

    /// Returns `true` iff both propagation queues are empty.
    #[inline]
    pub fn queues_empty(&self) -> bool {
        self.constraint_queue.is_empty() && self.extra_queue.is_empty()
    }

    /// Current decision level (`0` at root).
    #[inline]
    pub fn current_level(&self) -> usize {
        self.state.current_level()
    }

    /// Open a new decision level tagged with `epoch_idx`.
    #[inline]
    pub fn push_level_for_epoch(&mut self, epoch_idx: usize) -> usize {
        self.state.push_level_for_epoch(epoch_idx)
    }

    /// Test-only helper opening a decision level tagged with epoch `0`.
    #[cfg(test)]
    #[inline]
    pub fn push_level(&mut self) -> usize {
        self.state.push_level()
    }

    /// Clear propagation queues and undo all trail entries above `target_level`.
    #[inline]
    pub fn undo_to_level(&mut self, compiled: &CompiledProblem, target_level: usize) {
        self.clear_queues();
        self.state.undo_to_level(compiled, target_level);
    }

    /// Clear propagation queues and undo all trail entries above `target_level`,
    /// invoking `on_unfix(node)` for every restored non-singleton node.
    #[inline]
    pub fn undo_to_level_with<F: FnMut(PropNodeId)>(
        &mut self,
        compiled: &CompiledProblem,
        target_level: usize,
        on_unfix: F,
    ) {
        self.clear_queues();
        self.state
            .undo_to_level_with(compiled, target_level, on_unfix);
    }

    /// Run initial root (level 0) propagation across all constraints and all propagated extras.
    pub fn propagate_root(&mut self, compiled: &CompiledProblem) -> Result<(), ConflictSource> {
        if compiled.root_infeasible {
            self.clear_queues();
            return Err(ConflictSource::RootInfeasible);
        }
        for c in 0..compiled.num_constraints() {
            self.enqueue_constraint(ConstraintIdx::new(c as u32));
        }
        for e in 0..compiled.num_prop_extras() {
            self.enqueue_extra(PropExtraIdx::new(e as u32));
        }
        self.propagate(compiled)
    }

    /// Fix `node = value` and propagate to fixed point.
    pub fn assign_and_propagate(
        &mut self,
        compiled: &CompiledProblem,
        node: PropNodeId,
        value: i64,
    ) -> Result<(), ConflictSource> {
        let src = ConflictSource::Decision(node);
        if let Err(err) = self.tighten_lb_i128(compiled, node, value as i128, src) {
            self.clear_queues();
            return Err(err);
        }
        if let Err(err) = self.tighten_ub_i128(compiled, node, value as i128, src) {
            self.clear_queues();
            return Err(err);
        }
        self.propagate(compiled)
    }

    /// Tighten `lb[node] >= new_lb` and propagate to fixed point.
    pub fn tighten_lb_and_propagate(
        &mut self,
        compiled: &CompiledProblem,
        node: PropNodeId,
        new_lb: i64,
    ) -> Result<(), ConflictSource> {
        let src = ConflictSource::Decision(node);
        if let Err(err) = self.tighten_lb_i128(compiled, node, new_lb as i128, src) {
            self.clear_queues();
            return Err(err);
        }
        self.propagate(compiled)
    }

    /// Tighten `ub[node] <= new_ub` and propagate to fixed point.
    pub fn tighten_ub_and_propagate(
        &mut self,
        compiled: &CompiledProblem,
        node: PropNodeId,
        new_ub: i64,
    ) -> Result<(), ConflictSource> {
        let src = ConflictSource::Decision(node);
        if let Err(err) = self.tighten_ub_i128(compiled, node, new_ub as i128, src) {
            self.clear_queues();
            return Err(err);
        }
        self.propagate(compiled)
    }

    /// Atomically tighten `lb[node] >= new_lb` without overflow on `i128 -> i64`.
    ///
    /// Checks conflict (`new_lb > ub[node]`) BEFORE mutating any state.
    pub fn tighten_lb_i128(
        &mut self,
        compiled: &CompiledProblem,
        node: PropNodeId,
        new_lb: i128,
        src: ConflictSource,
    ) -> Result<bool, ConflictSource> {
        let idx = node.index();
        if new_lb <= self.state.lb[idx] as i128 {
            return Ok(false);
        }
        if new_lb > self.state.ub[idx] as i128 {
            return Err(src);
        }
        let new_lb_i64 = new_lb as i64;
        self.state.apply_lb(compiled, node, new_lb_i64, src);
        self.propagations += 1;
        self.wake_node(compiled, node);
        Ok(true)
    }

    /// Atomically tighten `ub[node] <= new_ub` without overflow on `i128 -> i64`.
    ///
    /// Checks conflict (`new_ub < lb[node]`) BEFORE mutating any state.
    pub fn tighten_ub_i128(
        &mut self,
        compiled: &CompiledProblem,
        node: PropNodeId,
        new_ub: i128,
        src: ConflictSource,
    ) -> Result<bool, ConflictSource> {
        let idx = node.index();
        if new_ub >= self.state.ub[idx] as i128 {
            return Ok(false);
        }
        if new_ub < self.state.lb[idx] as i128 {
            return Err(src);
        }
        let new_ub_i64 = new_ub as i64;
        self.state.apply_ub(compiled, node, new_ub_i64, src);
        self.propagations += 1;
        self.wake_node(compiled, node);
        Ok(true)
    }

    /// Drain constraint and extra queues until fixed point or conflict.
    pub fn propagate(&mut self, compiled: &CompiledProblem) -> Result<(), ConflictSource> {
        while !self.constraint_queue.is_empty() || !self.extra_queue.is_empty() {
            while let Some(c) = self.constraint_queue.pop_front() {
                self.in_c_queue[c.index()] = false;
                if let Err(err) = self.propagate_constraint(compiled, c) {
                    self.clear_queues();
                    return Err(err);
                }
            }
            if let Some(e) = self.extra_queue.pop_front() {
                self.in_e_queue[e.index()] = false;
                if let Err(err) = self.propagate_extra(compiled, e) {
                    self.clear_queues();
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    #[inline]
    fn enqueue_constraint(&mut self, c: ConstraintIdx) {
        let idx = c.index();
        if !self.in_c_queue[idx] {
            self.in_c_queue[idx] = true;
            self.constraint_queue.push_back(c);
        }
    }

    #[inline]
    fn enqueue_extra(&mut self, e: PropExtraIdx) {
        let idx = e.index();
        if !self.in_e_queue[idx] {
            self.in_e_queue[idx] = true;
            self.extra_queue.push_back(e);
        }
    }

    /// Bidirectional wake-up: enqueue all incident constraints, all forward consuming extras,
    /// AND if `node` is itself an extra node, enqueue its own defining extra for backward propagation.
    #[inline]
    fn wake_node(&mut self, compiled: &CompiledProblem, node: PropNodeId) {
        for &(c, _) in compiled.node_constraints(node) {
            self.enqueue_constraint(c);
        }
        for &e in compiled.node_fwd_extras(node) {
            self.enqueue_extra(e);
        }
        if let Some(self_e) = compiled.node_as_extra(node) {
            self.enqueue_extra(self_e);
        }
    }

    #[inline]
    fn lit_bounds(&self, lit: PropBoolLit) -> (i64, i64) {
        let idx = lit.node.index();
        let lo = self.state.lb[idx];
        let hi = self.state.ub[idx];
        if !lit.negated {
            (lo, hi)
        } else {
            (1 - hi, 1 - lo)
        }
    }

    #[inline]
    fn force_lit(
        &mut self,
        compiled: &CompiledProblem,
        lit: PropBoolLit,
        value: bool,
        src: ConflictSource,
    ) -> Result<bool, ConflictSource> {
        let want_one = value ^ lit.negated;
        if want_one {
            self.tighten_lb_i128(compiled, lit.node, 1, src)
        } else {
            self.tighten_ub_i128(compiled, lit.node, 0, src)
        }
    }

    #[inline]
    fn eval_lin_expr_bounds(&self, compiled: &CompiledProblem, expr: PropLinExpr) -> (i128, i128) {
        let mut min_v = expr.constant;
        let mut max_v = expr.constant;
        for &(node, coeff) in compiled.extra_lin_terms(expr) {
            let lo = self.state.lb[node.index()] as i128;
            let hi = self.state.ub[node.index()] as i128;
            if coeff > 0 {
                min_v += coeff * lo;
                max_v += coeff * hi;
            } else {
                min_v += coeff * hi;
                max_v += coeff * lo;
            }
        }
        (min_v, max_v)
    }

    fn propagate_lin_leq_expr(
        &mut self,
        compiled: &CompiledProblem,
        expr: PropLinExpr,
        rhs: i128,
        src: ConflictSource,
    ) -> Result<(), ConflictSource> {
        let (min_v, max_v) = self.eval_lin_expr_bounds(compiled, expr);
        if min_v > rhs {
            return Err(src);
        }
        if max_v <= rhs {
            return Ok(());
        }
        let Some(slack) = rhs.checked_sub(min_v) else {
            return Ok(());
        };
        for &(node, coeff) in compiled.extra_lin_terms(expr) {
            if coeff > 0 {
                let new_ub =
                    (self.state.lb[node.index()] as i128).saturating_add(slack.div_euclid(coeff));
                self.tighten_ub_i128(compiled, node, new_ub, src)?;
            } else if coeff < 0 {
                let new_lb =
                    (self.state.ub[node.index()] as i128).saturating_sub(slack.div_euclid(-coeff));
                self.tighten_lb_i128(compiled, node, new_lb, src)?;
            }
        }
        Ok(())
    }

    fn propagate_lin_geq_expr(
        &mut self,
        compiled: &CompiledProblem,
        expr: PropLinExpr,
        rhs: i128,
        src: ConflictSource,
    ) -> Result<(), ConflictSource> {
        let (min_v, max_v) = self.eval_lin_expr_bounds(compiled, expr);
        if max_v < rhs {
            return Err(src);
        }
        if min_v >= rhs {
            return Ok(());
        }
        let Some(slack) = max_v.checked_sub(rhs) else {
            return Ok(());
        };
        for &(node, coeff) in compiled.extra_lin_terms(expr) {
            if coeff > 0 {
                let new_lb =
                    (self.state.ub[node.index()] as i128).saturating_sub(slack.div_euclid(coeff));
                self.tighten_lb_i128(compiled, node, new_lb, src)?;
            } else if coeff < 0 {
                let new_ub =
                    (self.state.lb[node.index()] as i128).saturating_add(slack.div_euclid(-coeff));
                self.tighten_ub_i128(compiled, node, new_ub, src)?;
            }
        }
        Ok(())
    }

    fn propagate_constraint(
        &mut self,
        compiled: &CompiledProblem,
        c: ConstraintIdx,
    ) -> Result<(), ConflictSource> {
        let cc = compiled.constraints[c.index()];
        let src = ConflictSource::Constraint(c);
        let min_act = self.state.min_act[c.index()];
        let max_act = self.state.max_act[c.index()];

        if let Some(cond) = cc.cond {
            let (cond_lb, cond_ub) = self.lit_bounds(cond);
            if cond_ub == 0 {
                // Condition is false: implication trivially satisfied.
                return Ok(());
            }
            if cond_lb == 0 {
                // Condition unassigned: check contrapositive (target infeasible => cond = 0).
                if min_act > cc.rhs {
                    self.force_lit(compiled, cond, false, src)?;
                }
                return Ok(());
            }
            // cond == 1: fall through and enforce target <= rhs.
        }

        if min_act > cc.rhs {
            return Err(src);
        }
        if max_act <= cc.rhs {
            return Ok(());
        }
        let Some(slack) = cc.rhs.checked_sub(min_act) else {
            return Ok(());
        };
        if slack >= cc.max_term_span {
            return Ok(());
        }

        for &(node, coeff) in compiled.constraint_terms(c) {
            if coeff > 0 {
                let new_ub =
                    (self.state.lb[node.index()] as i128).saturating_add(slack.div_euclid(coeff));
                self.tighten_ub_i128(compiled, node, new_ub, src)?;
            } else if coeff < 0 {
                let new_lb =
                    (self.state.ub[node.index()] as i128).saturating_sub(slack.div_euclid(-coeff));
                self.tighten_lb_i128(compiled, node, new_lb, src)?;
            }
        }
        Ok(())
    }

    fn propagate_extra(
        &mut self,
        compiled: &CompiledProblem,
        e: PropExtraIdx,
    ) -> Result<(), ConflictSource> {
        let z = compiled.extra_node(e);
        let src = ConflictSource::Extra(e);
        match compiled.extra_defs[e.index()] {
            PropExtraDef::BoolAnd { start, len } => {
                self.propagate_bool_and(compiled, z, start, len, src)
            }
            PropExtraDef::BoolOr { start, len } => {
                self.propagate_bool_or(compiled, z, start, len, src)
            }
            PropExtraDef::BoolDot { start, len } => {
                self.propagate_bool_dot(compiled, z, start, len, src)
            }
            PropExtraDef::Reify(pred) => self.propagate_reify(compiled, z, pred, src),
            PropExtraDef::MaxZero(expr) => self.propagate_max_zero(compiled, z, expr, src),
            PropExtraDef::Abs(expr) => self.propagate_abs(compiled, z, expr, src),
            PropExtraDef::IntMin { start, len } => {
                self.propagate_int_min(compiled, z, start, len, src)
            }
            PropExtraDef::IntMax { start, len } => {
                self.propagate_int_max(compiled, z, start, len, src)
            }
        }
    }

    fn propagate_bool_and(
        &mut self,
        compiled: &CompiledProblem,
        z: PropNodeId,
        start: u32,
        len: u32,
        src: ConflictSource,
    ) -> Result<(), ConflictSource> {
        let lits = compiled.extra_lits(start, len);

        // Forward: any 0 => z = 0; all 1 (including empty) => z = 1.
        let mut any_zero = false;
        let mut all_one = true;
        for &lit in lits {
            let (lo, hi) = self.lit_bounds(lit);
            if hi == 0 {
                any_zero = true;
                all_one = false;
                break;
            }
            if lo == 0 {
                all_one = false;
            }
        }
        if any_zero {
            self.tighten_ub_i128(compiled, z, 0, src)?;
        } else if all_one {
            self.tighten_lb_i128(compiled, z, 1, src)?;
        }

        // Backward: z = 1 => all lits = 1; z = 0 => if no lit is 0, 0 unfixed => conflict, 1 unfixed => force 0.
        let z_lb = self.state.lb[z.index()];
        let z_ub = self.state.ub[z.index()];
        if z_lb == 1 {
            for &lit in lits {
                self.force_lit(compiled, lit, true, src)?;
            }
        } else if z_ub == 0 {
            let mut has_zero = false;
            let mut unfixed_count = 0usize;
            let mut only_unfixed = PropBoolLit::pos(z);
            for &lit in lits {
                let (lo, hi) = self.lit_bounds(lit);
                if hi == 0 {
                    has_zero = true;
                    break;
                }
                if lo == 0 {
                    unfixed_count += 1;
                    only_unfixed = lit;
                }
            }
            if !has_zero {
                if unfixed_count == 0 {
                    return Err(src);
                }
                if unfixed_count == 1 {
                    self.force_lit(compiled, only_unfixed, false, src)?;
                }
            }
        }
        Ok(())
    }

    fn propagate_bool_or(
        &mut self,
        compiled: &CompiledProblem,
        z: PropNodeId,
        start: u32,
        len: u32,
        src: ConflictSource,
    ) -> Result<(), ConflictSource> {
        let lits = compiled.extra_lits(start, len);

        // Forward: any 1 => z = 1; all 0 (including empty) => z = 0.
        let mut any_one = false;
        let mut all_zero = true;
        for &lit in lits {
            let (lo, hi) = self.lit_bounds(lit);
            if lo == 1 {
                any_one = true;
                all_zero = false;
                break;
            }
            if hi == 1 {
                all_zero = false;
            }
        }
        if any_one {
            self.tighten_lb_i128(compiled, z, 1, src)?;
        } else if all_zero {
            self.tighten_ub_i128(compiled, z, 0, src)?;
        }

        // Backward: z = 0 => all lits = 0; z = 1 => if no lit is 1, 0 unfixed => conflict, 1 unfixed => force 1.
        let z_lb = self.state.lb[z.index()];
        let z_ub = self.state.ub[z.index()];
        if z_ub == 0 {
            for &lit in lits {
                self.force_lit(compiled, lit, false, src)?;
            }
        } else if z_lb == 1 {
            let mut has_one = false;
            let mut unfixed_count = 0usize;
            let mut only_unfixed = PropBoolLit::pos(z);
            for &lit in lits {
                let (lo, hi) = self.lit_bounds(lit);
                if lo == 1 {
                    has_one = true;
                    break;
                }
                if hi == 1 {
                    unfixed_count += 1;
                    only_unfixed = lit;
                }
            }
            if !has_one {
                if unfixed_count == 0 {
                    return Err(src);
                }
                if unfixed_count == 1 {
                    self.force_lit(compiled, only_unfixed, true, src)?;
                }
            }
        }
        Ok(())
    }

    fn propagate_bool_dot(
        &mut self,
        compiled: &CompiledProblem,
        z: PropNodeId,
        start: u32,
        len: u32,
        src: ConflictSource,
    ) -> Result<(), ConflictSource> {
        let pairs = compiled.extra_pairs(start, len);

        // Forward: any (1, 1) => z = 1; all pairs dead (including empty) => z = 0.
        let mut any_true = false;
        let mut all_false = true;
        for &(a, b) in pairs {
            let (a_lo, a_hi) = self.lit_bounds(a);
            let (b_lo, b_hi) = self.lit_bounds(b);
            if a_lo == 1 && b_lo == 1 {
                any_true = true;
                all_false = false;
                break;
            }
            if a_hi == 1 && b_hi == 1 {
                all_false = false;
            }
        }
        if any_true {
            self.tighten_lb_i128(compiled, z, 1, src)?;
        } else if all_false {
            self.tighten_ub_i128(compiled, z, 0, src)?;
        }

        // Backward
        let z_lb = self.state.lb[z.index()];
        let z_ub = self.state.ub[z.index()];
        if z_ub == 0 {
            for &(a, b) in pairs {
                if a == b {
                    self.force_lit(compiled, a, false, src)?;
                } else {
                    let (a_lo, _) = self.lit_bounds(a);
                    let (b_lo, _) = self.lit_bounds(b);
                    if a_lo == 1 {
                        self.force_lit(compiled, b, false, src)?;
                    } else if b_lo == 1 {
                        self.force_lit(compiled, a, false, src)?;
                    }
                }
            }
        } else if z_lb == 1 {
            let mut alive_count = 0usize;
            let mut only_pair = (PropBoolLit::pos(z), PropBoolLit::pos(z));
            for &(a, b) in pairs {
                let (_, a_hi) = self.lit_bounds(a);
                let (_, b_hi) = self.lit_bounds(b);
                if a_hi == 1 && b_hi == 1 {
                    alive_count += 1;
                    only_pair = (a, b);
                }
            }
            if alive_count == 0 {
                return Err(src);
            }
            if alive_count == 1 {
                self.force_lit(compiled, only_pair.0, true, src)?;
                self.force_lit(compiled, only_pair.1, true, src)?;
            }
        }
        Ok(())
    }

    fn propagate_reify(
        &mut self,
        compiled: &CompiledProblem,
        z: PropNodeId,
        pred: crate::compile::PropLinPred,
        src: ConflictSource,
    ) -> Result<(), ConflictSource> {
        // Forward
        let (min_v, max_v) = self.eval_lin_expr_bounds(compiled, pred.expr);
        match pred.op {
            CmpOp::Leq => {
                if max_v <= pred.rhs {
                    self.tighten_lb_i128(compiled, z, 1, src)?;
                } else if min_v > pred.rhs {
                    self.tighten_ub_i128(compiled, z, 0, src)?;
                }
            }
            CmpOp::Geq => {
                if min_v >= pred.rhs {
                    self.tighten_lb_i128(compiled, z, 1, src)?;
                } else if max_v < pred.rhs {
                    self.tighten_ub_i128(compiled, z, 0, src)?;
                }
            }
            CmpOp::Eq => {
                if min_v == pred.rhs && max_v == pred.rhs {
                    self.tighten_lb_i128(compiled, z, 1, src)?;
                } else if max_v < pred.rhs || min_v > pred.rhs {
                    self.tighten_ub_i128(compiled, z, 0, src)?;
                }
            }
        }

        // Backward
        let z_lb = self.state.lb[z.index()];
        let z_ub = self.state.ub[z.index()];
        if z_lb == 1 {
            match pred.op {
                CmpOp::Leq => self.propagate_lin_leq_expr(compiled, pred.expr, pred.rhs, src)?,
                CmpOp::Geq => self.propagate_lin_geq_expr(compiled, pred.expr, pred.rhs, src)?,
                CmpOp::Eq => {
                    self.propagate_lin_leq_expr(compiled, pred.expr, pred.rhs, src)?;
                    self.propagate_lin_geq_expr(compiled, pred.expr, pred.rhs, src)?;
                }
            }
        } else if z_ub == 0 {
            match pred.op {
                CmpOp::Leq => {
                    // NOT (L <= R)  <=>  L >= R + 1
                    self.propagate_lin_geq_expr(compiled, pred.expr, pred.rhs + 1, src)?;
                }
                CmpOp::Geq => {
                    // NOT (L >= R)  <=>  L <= R - 1
                    self.propagate_lin_leq_expr(compiled, pred.expr, pred.rhs - 1, src)?;
                }
                CmpOp::Eq => {
                    // NOT (L == R): conflict if all terms fixed & sum == R;
                    // if exactly 1 unfixed term a*x_k + C (any domain lb_k < ub_k) and
                    // (R - C) % a == 0, prune endpoint if v == lb_k or v == ub_k.
                    let mut fixed_sum = pred.expr.constant;
                    let mut unfixed_count = 0usize;
                    let mut only_unfixed = (PropNodeId::new(0), 0i128);
                    for &(node, coeff) in compiled.extra_lin_terms(pred.expr) {
                        let lo = self.state.lb[node.index()];
                        let hi = self.state.ub[node.index()];
                        if lo == hi {
                            fixed_sum += coeff * (lo as i128);
                        } else {
                            unfixed_count += 1;
                            only_unfixed = (node, coeff);
                        }
                    }
                    if unfixed_count == 0 {
                        if fixed_sum == pred.rhs {
                            return Err(src);
                        }
                    } else if unfixed_count == 1 {
                        let (node, coeff) = only_unfixed;
                        let rem = pred.rhs - fixed_sum;
                        if rem % coeff == 0 {
                            let forbidden = rem / coeff;
                            let lo = self.state.lb[node.index()] as i128;
                            let hi = self.state.ub[node.index()] as i128;
                            if forbidden == lo {
                                self.tighten_lb_i128(compiled, node, lo + 1, src)?;
                            } else if forbidden == hi {
                                self.tighten_ub_i128(compiled, node, hi - 1, src)?;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn propagate_max_zero(
        &mut self,
        compiled: &CompiledProblem,
        z: PropNodeId,
        expr: PropLinExpr,
        src: ConflictSource,
    ) -> Result<(), ConflictSource> {
        let (min_v, max_v) = self.eval_lin_expr_bounds(compiled, expr);
        self.tighten_lb_i128(compiled, z, min_v.max(0), src)?;
        self.tighten_ub_i128(compiled, z, max_v.max(0), src)?;

        let z_lb = self.state.lb[z.index()] as i128;
        let z_ub = self.state.ub[z.index()] as i128;
        self.propagate_lin_leq_expr(compiled, expr, z_ub, src)?;
        if z_lb > 0 {
            self.propagate_lin_geq_expr(compiled, expr, z_lb, src)?;
        }
        Ok(())
    }

    fn propagate_abs(
        &mut self,
        compiled: &CompiledProblem,
        z: PropNodeId,
        expr: PropLinExpr,
        src: ConflictSource,
    ) -> Result<(), ConflictSource> {
        let (min_v, max_v) = self.eval_lin_expr_bounds(compiled, expr);
        let ub_z = min_v.abs().max(max_v.abs());
        let lb_z = if min_v > 0 {
            min_v
        } else if max_v < 0 {
            -max_v
        } else {
            0
        };
        self.tighten_lb_i128(compiled, z, lb_z, src)?;
        self.tighten_ub_i128(compiled, z, ub_z, src)?;

        let z_lb = self.state.lb[z.index()] as i128;
        let z_ub = self.state.ub[z.index()] as i128;
        self.propagate_lin_leq_expr(compiled, expr, z_ub, src)?;
        self.propagate_lin_geq_expr(compiled, expr, -z_ub, src)?;

        if z_lb > 0 {
            let (cur_min, cur_max) = self.eval_lin_expr_bounds(compiled, expr);
            if cur_max < z_lb {
                self.propagate_lin_leq_expr(compiled, expr, -z_lb, src)?;
            } else if cur_min > -z_lb {
                self.propagate_lin_geq_expr(compiled, expr, z_lb, src)?;
            }
        }
        Ok(())
    }

    fn propagate_int_min(
        &mut self,
        compiled: &CompiledProblem,
        z: PropNodeId,
        start: u32,
        len: u32,
        src: ConflictSource,
    ) -> Result<(), ConflictSource> {
        let exprs = compiled.extra_lin_exprs(start, len);
        debug_assert!(!exprs.is_empty(), "IntMin must be non-empty");

        let mut min_of_mins = i128::MAX;
        let mut min_of_maxs = i128::MAX;
        for &expr in exprs {
            let (lo, hi) = self.eval_lin_expr_bounds(compiled, expr);
            min_of_mins = min_of_mins.min(lo);
            min_of_maxs = min_of_maxs.min(hi);
        }
        self.tighten_lb_i128(compiled, z, min_of_mins, src)?;
        self.tighten_ub_i128(compiled, z, min_of_maxs, src)?;

        let z_lb = self.state.lb[z.index()] as i128;
        let z_ub = self.state.ub[z.index()] as i128;
        for &expr in exprs {
            self.propagate_lin_geq_expr(compiled, expr, z_lb, src)?;
        }

        // Support for z <= z_ub: at least one operand must allow L_k <= z_ub.
        let mut support_count = 0usize;
        let mut only_support = exprs[0];
        for &expr in exprs {
            let (lo, _) = self.eval_lin_expr_bounds(compiled, expr);
            if lo <= z_ub {
                support_count += 1;
                only_support = expr;
            }
        }
        if support_count == 0 {
            return Err(src);
        }
        if support_count == 1 {
            self.propagate_lin_leq_expr(compiled, only_support, z_ub, src)?;
        }
        Ok(())
    }

    fn propagate_int_max(
        &mut self,
        compiled: &CompiledProblem,
        z: PropNodeId,
        start: u32,
        len: u32,
        src: ConflictSource,
    ) -> Result<(), ConflictSource> {
        let exprs = compiled.extra_lin_exprs(start, len);
        debug_assert!(!exprs.is_empty(), "IntMax must be non-empty");

        let mut max_of_mins = i128::MIN;
        let mut max_of_maxs = i128::MIN;
        for &expr in exprs {
            let (lo, hi) = self.eval_lin_expr_bounds(compiled, expr);
            max_of_mins = max_of_mins.max(lo);
            max_of_maxs = max_of_maxs.max(hi);
        }
        self.tighten_lb_i128(compiled, z, max_of_mins, src)?;
        self.tighten_ub_i128(compiled, z, max_of_maxs, src)?;

        let z_lb = self.state.lb[z.index()] as i128;
        let z_ub = self.state.ub[z.index()] as i128;
        for &expr in exprs {
            self.propagate_lin_leq_expr(compiled, expr, z_ub, src)?;
        }

        // Support for z >= z_lb: at least one operand must allow L_k >= z_lb.
        let mut support_count = 0usize;
        let mut only_support = exprs[0];
        for &expr in exprs {
            let (_, hi) = self.eval_lin_expr_bounds(compiled, expr);
            if hi >= z_lb {
                support_count += 1;
                only_support = expr;
            }
        }
        if support_count == 0 {
            return Err(src);
        }
        if support_count == 1 {
            self.propagate_lin_geq_expr(compiled, only_support, z_lb, src)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::Prng;
    use crate::types::EpochPlan;
    use collomatique_model_ir::{
        BoolLit, CompiledEvaluator, ConstraintExpr, ExtraDef, IrBuilder, IrModel, LinExprRef,
        LinPred, NodeId, VarKind,
    };

    /// Enumerate every full assignment to `model` and verify that root propagation and
    /// randomized partial assignments NEVER eliminate any feasible solution (and keep
    /// activities + trail undo bit-exact).
    fn run_brute_force_soundness_oracle(
        model: &IrModel<&str, &str, &str, ()>,
        seed: u64,
        num_trials: usize,
    ) {
        let compiled = CompiledProblem::compile(model, &EpochPlan::single(model)).unwrap();
        let evaluator = CompiledEvaluator::from_model(model);
        let mut scratch = evaluator.new_scratch();

        // Enumerate cartesian product of base variable domains.
        let dims: Vec<(i64, i64)> = model
            .iter_base_vars()
            .map(|(_, _, k)| {
                let b = k.bounds();
                (b.min, b.max)
            })
            .collect();

        let mut all_feasible: Vec<(Vec<i64>, Vec<i64>)> = Vec::new();
        let mut cur = vec![0i64; dims.len()];

        fn enumerate(
            idx: usize,
            dims: &[(i64, i64)],
            cur: &mut [i64],
            eval: &CompiledEvaluator<&str, &str, ()>,
            scratch: &mut collomatique_model_ir::EvalScratch,
            out: &mut Vec<(Vec<i64>, Vec<i64>)>,
        ) {
            if idx == dims.len() {
                if eval.is_feasible(cur, scratch).unwrap() {
                    let extras = eval.eval_extras(cur, scratch).unwrap().to_vec();
                    out.push((cur.to_vec(), extras));
                }
                return;
            }
            let (lo, hi) = dims[idx];
            for v in lo..=hi {
                cur[idx] = v;
                enumerate(idx + 1, dims, cur, eval, scratch, out);
            }
        }
        enumerate(
            0,
            &dims,
            &mut cur,
            &evaluator,
            &mut scratch,
            &mut all_feasible,
        );

        let mut prop = Propagator::new(&compiled);
        let root_res = prop.propagate_root(&compiled);
        assert!(prop.queues_empty());

        if root_res.is_err() {
            assert!(
                all_feasible.is_empty(),
                "root propagation claimed infeasible but {} feasible solutions exist",
                all_feasible.len()
            );
            return;
        }

        let assert_sound_against = |prop: &Propagator, sols: &[(Vec<i64>, Vec<i64>)]| {
            let (exp_min, exp_max, exp_lb) = prop.state.recompute_activities(&compiled);
            assert_eq!(prop.state.min_act, exp_min);
            assert_eq!(prop.state.max_act, exp_max);
            assert_eq!(prop.state.lb_act, exp_lb);
            for (vals, extras) in sols {
                for (b_idx, &v) in vals.iter().enumerate() {
                    assert!(
                        prop.state.lb[b_idx] <= v && v <= prop.state.ub[b_idx],
                        "soundness violation on base var {b_idx}: value {v} not in [{}, {}]",
                        prop.state.lb[b_idx],
                        prop.state.ub[b_idx]
                    );
                }
                for (e_idx, &extra_id) in compiled.prop_to_extra.iter().enumerate() {
                    let p_idx = compiled.num_base_vars + e_idx;
                    let ev = extras[extra_id.index()];
                    assert!(
                        prop.state.lb[p_idx] <= ev && ev <= prop.state.ub[p_idx],
                        "soundness violation on prop extra {e_idx} ({extra_id:?}): value {ev} not in [{}, {}]",
                        prop.state.lb[p_idx],
                        prop.state.ub[p_idx]
                    );
                }
            }
        };

        assert_sound_against(&prop, &all_feasible);

        let root_snap = (
            prop.state.lb.clone(),
            prop.state.ub.clone(),
            prop.state.min_act.clone(),
            prop.state.max_act.clone(),
            prop.state.lb_act.clone(),
            prop.state.lb_level.clone(),
            prop.state.ub_level.clone(),
            prop.state.lb_reason.clone(),
            prop.state.ub_reason.clone(),
            prop.state.level_epoch.clone(),
        );

        let mut rng = Prng::from_seed(seed);
        let n_vars = dims.len();
        if n_vars == 0 {
            return;
        }

        for _ in 0..num_trials {
            prop.push_level();
            let mut req_lb: Vec<i64> = prop.state.lb[..n_vars].to_vec();
            let mut req_ub: Vec<i64> = prop.state.ub[..n_vars].to_vec();

            let num_picks = 1 + rng.gen_range_usize(n_vars);
            let mut conflict = false;
            for _ in 0..num_picks {
                let v = rng.gen_range_usize(n_vars);
                let lo = req_lb[v];
                let hi = req_ub[v];
                let span = (hi - lo + 1) as usize;
                let a = lo + rng.gen_range_usize(span) as i64;
                let b = lo + rng.gen_range_usize(span) as i64;
                let (new_lo, new_hi) = if a <= b { (a, b) } else { (b, a) };
                req_lb[v] = req_lb[v].max(new_lo);
                req_ub[v] = req_ub[v].min(new_hi);

                if !conflict {
                    let node = PropNodeId::new(v as u32);
                    if prop
                        .tighten_lb_and_propagate(&compiled, node, new_lo)
                        .is_err()
                        || prop
                            .tighten_ub_and_propagate(&compiled, node, new_hi)
                            .is_err()
                    {
                        conflict = true;
                        assert!(prop.queues_empty());
                    }
                }
            }

            let matching: Vec<(Vec<i64>, Vec<i64>)> = all_feasible
                .iter()
                .filter(|(vals, _)| {
                    vals.iter()
                        .enumerate()
                        .all(|(i, &val)| req_lb[i] <= val && val <= req_ub[i])
                })
                .cloned()
                .collect();

            if conflict {
                assert!(
                    matching.is_empty(),
                    "propagation claimed conflict for bounds {:?}..={:?}, but {} feasible solutions match",
                    req_lb,
                    req_ub,
                    matching.len()
                );
            } else {
                assert!(prop.queues_empty());
                assert_sound_against(&prop, &matching);
            }

            prop.undo_to_level(&compiled, 0);
            assert!(prop.queues_empty());
            assert_eq!(prop.state.lb, root_snap.0);
            assert_eq!(prop.state.ub, root_snap.1);
            assert_eq!(prop.state.min_act, root_snap.2);
            assert_eq!(prop.state.max_act, root_snap.3);
            assert_eq!(prop.state.lb_act, root_snap.4);
            assert_eq!(prop.state.lb_level, root_snap.5);
            assert_eq!(prop.state.ub_level, root_snap.6);
            assert_eq!(prop.state.lb_reason, root_snap.7);
            assert_eq!(prop.state.ub_reason, root_snap.8);
            assert_eq!(prop.state.level_epoch, root_snap.9);
        }
    }

    #[test]
    fn oracle_infeasible_and_linear_constraints() {
        // ConstraintExpr::Infeasible
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let _x = b.declare_base_var("x", VarKind::Bool).unwrap();
        b.add_constraint(ConstraintExpr::Infeasible, "inf");
        run_brute_force_soundness_oracle(&b.build().unwrap(), 1, 10);

        // Linear Leq / Geq / Eq with Int [-3, 4] and Bool, pos & neg coeffs
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x = b
            .declare_base_var("x", VarKind::Int { min: -3, max: 4 })
            .unwrap();
        let y = b
            .declare_base_var("y", VarKind::Int { min: -3, max: 4 })
            .unwrap();
        let z = b.declare_base_var("z", VarKind::Bool).unwrap();
        let e1 = b.lin_expr(
            [
                (NodeId::Base(x), 2),
                (NodeId::Base(y), -3),
                (NodeId::Base(z), 4),
            ],
            1,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(e1, 6)), "leq");
        let e2 = b.lin_expr([(NodeId::Base(x), -1), (NodeId::Base(y), 2)], -1);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(e2, -2)), "geq");
        let e3 = b.lin_expr(
            [
                (NodeId::Base(x), 1),
                (NodeId::Base(y), 1),
                (NodeId::Base(z), -2),
            ],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e3, 1)), "eq");
        run_brute_force_soundness_oracle(&b.build().unwrap(), 2, 80);
    }

    #[test]
    fn oracle_implies_including_self_cond_and_contrapositive_strength() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let c = b.declare_base_var("c", VarKind::Bool).unwrap();
        let x = b
            .declare_base_var("x", VarKind::Int { min: -2, max: 3 })
            .unwrap();
        let y = b
            .declare_base_var("y", VarKind::Int { min: -2, max: 3 })
            .unwrap();

        // c => (c + 2x - y <= 1)   (cond node also in target.terms!)
        let e1 = b.lin_expr(
            [
                (NodeId::Base(c), 1),
                (NodeId::Base(x), 2),
                (NodeId::Base(y), -1),
            ],
            0,
        );
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Pos(NodeId::Base(c)),
                target: LinPred::leq(e1, 1),
            },
            "imp1",
        );
        // !c => (x + y >= 0)
        let e2 = b.lin_expr([(NodeId::Base(x), 1), (NodeId::Base(y), 1)], 0);
        b.add_constraint(
            ConstraintExpr::Implies {
                cond: BoolLit::Neg(NodeId::Base(c)),
                target: LinPred::geq(e2, 0),
            },
            "imp2",
        );
        let model = b.build().unwrap();
        run_brute_force_soundness_oracle(&model, 3, 80);

        // Explicit contrapositive strength check:
        // Set x = 3, y = -2 => c + 2*3 - (-2) = c + 8 >= 8 > 1 => target infeasible => c MUST be forced to 0!
        let compiled = CompiledProblem::compile(&model, &EpochPlan::single(&model)).unwrap();
        let mut prop = Propagator::new(&compiled);
        prop.propagate_root(&compiled).unwrap();
        prop.push_level();
        prop.assign_and_propagate(&compiled, PropNodeId::new(1), 3)
            .unwrap();
        prop.assign_and_propagate(&compiled, PropNodeId::new(2), -2)
            .unwrap();
        assert_eq!(prop.state.lb[0], 0);
        assert_eq!(prop.state.ub[0], 0);
    }

    #[test]
    fn oracle_bool_and_or_dot_empty_and_non_empty() {
        // Empty BoolAnd (= 1), empty BoolOr (= 0), empty BoolDot (= 0)
        let mut b_empty: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x = b_empty.declare_base_var("x", VarKind::Bool).unwrap();
        let empty_lits_and = b_empty.bool_lits([]);
        let e_and = b_empty
            .define_extra("e_and", ExtraDef::BoolAnd(empty_lits_and))
            .unwrap();
        let empty_lits_or = b_empty.bool_lits([]);
        let e_or = b_empty
            .define_extra("e_or", ExtraDef::BoolOr(empty_lits_or))
            .unwrap();
        let empty_pairs_dot = b_empty.bool_pairs([]);
        let e_dot = b_empty
            .define_extra("e_dot", ExtraDef::BoolDot(empty_pairs_dot))
            .unwrap();
        let ex = b_empty.lin_expr(
            [
                (NodeId::Base(x), 1),
                (NodeId::Extra(e_and), 1),
                (NodeId::Extra(e_or), 1),
                (NodeId::Extra(e_dot), 1),
            ],
            0,
        );
        b_empty.add_constraint(ConstraintExpr::Linear(LinPred::leq(ex, 2)), "sum");
        let m_empty = b_empty.build().unwrap();
        run_brute_force_soundness_oracle(&m_empty, 4, 20);

        // Verify empty extra constants are fixed at root!
        let comp_e = CompiledProblem::compile(&m_empty, &EpochPlan::single(&m_empty)).unwrap();
        let mut prop_e = Propagator::new(&comp_e);
        prop_e.propagate_root(&comp_e).unwrap();
        let p_and = comp_e.extra_to_prop[m_empty.extra_id(&"e_and").unwrap().index()].unwrap();
        let p_or = comp_e.extra_to_prop[m_empty.extra_id(&"e_or").unwrap().index()].unwrap();
        let p_dot = comp_e.extra_to_prop[m_empty.extra_id(&"e_dot").unwrap().index()].unwrap();
        assert_eq!(
            (
                prop_e.state.lb[p_and.index()],
                prop_e.state.ub[p_and.index()]
            ),
            (1, 1)
        );
        assert_eq!(
            (prop_e.state.lb[p_or.index()], prop_e.state.ub[p_or.index()]),
            (0, 0)
        );
        assert_eq!(
            (
                prop_e.state.lb[p_dot.index()],
                prop_e.state.ub[p_dot.index()]
            ),
            (0, 0)
        );

        // Non-empty BoolAnd (with duplicate lit), BoolOr, BoolDot (with self-pair & complementary pair)
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let a0 = b.declare_base_var("a0", VarKind::Bool).unwrap();
        let a1 = b.declare_base_var("a1", VarKind::Bool).unwrap();
        let a2 = b.declare_base_var("a2", VarKind::Bool).unwrap();
        let a3 = b.declare_base_var("a3", VarKind::Bool).unwrap();

        let l_and = b.bool_lits([
            BoolLit::Pos(NodeId::Base(a0)),
            BoolLit::Pos(NodeId::Base(a0)), // duplicate!
            BoolLit::Neg(NodeId::Base(a1)),
        ]);
        let e1 = b.define_extra("and", ExtraDef::BoolAnd(l_and)).unwrap();

        let l_or = b.bool_lits([
            BoolLit::Pos(NodeId::Base(a1)),
            BoolLit::Pos(NodeId::Base(a2)),
        ]);
        let e2 = b.define_extra("or", ExtraDef::BoolOr(l_or)).unwrap();

        let p_dot = b.bool_pairs([
            (
                BoolLit::Pos(NodeId::Base(a0)),
                BoolLit::Pos(NodeId::Base(a2)),
            ),
            (
                BoolLit::Neg(NodeId::Base(a1)),
                BoolLit::Pos(NodeId::Base(a3)),
            ),
            (
                BoolLit::Pos(NodeId::Base(a3)),
                BoolLit::Neg(NodeId::Base(a3)),
            ), // dead complementary pair
            (
                BoolLit::Pos(NodeId::Base(a2)),
                BoolLit::Pos(NodeId::Base(a2)),
            ), // self pair
        ]);
        let e3 = b.define_extra("dot", ExtraDef::BoolDot(p_dot)).unwrap();

        let c_expr = b.lin_expr(
            [
                (NodeId::Extra(e1), 1),
                (NodeId::Extra(e2), 1),
                (NodeId::Extra(e3), 1),
            ],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(c_expr, 2)), "exact_two");
        run_brute_force_soundness_oracle(&b.build().unwrap(), 5, 80);
    }

    #[test]
    fn oracle_reify_and_generalized_eq_endpoint_pruning() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x = b
            .declare_base_var("x", VarKind::Int { min: -2, max: 4 })
            .unwrap();
        let y = b
            .declare_base_var("y", VarKind::Int { min: -2, max: 3 })
            .unwrap();
        let r_leq_flag = b.declare_base_var("f1", VarKind::Bool).unwrap();
        let r_eq_flag = b.declare_base_var("f2", VarKind::Bool).unwrap();

        let ex1 = b.lin_expr([(NodeId::Base(x), 2), (NodeId::Base(y), -1)], 0);
        let e_leq = b
            .define_extra("r_leq", ExtraDef::Reify(LinPred::leq(ex1, 2)))
            .unwrap();
        let ex2 = b.lin_expr([(NodeId::Base(x), 1), (NodeId::Base(y), 2)], 0);
        let e_geq = b
            .define_extra("r_geq", ExtraDef::Reify(LinPred::geq(ex2, 1)))
            .unwrap();
        let ex3 = b.lin_expr([(NodeId::Base(x), 2), (NodeId::Base(y), 3)], 0);
        let e_eq = b
            .define_extra("r_eq", ExtraDef::Reify(LinPred::eq(ex3, 7)))
            .unwrap();

        let c1 = b.lin_expr(
            [(NodeId::Extra(e_leq), 1), (NodeId::Base(r_leq_flag), -1)],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(c1, 0)), "bind_leq");
        let c2 = b.lin_expr([(NodeId::Extra(e_geq), 1), (NodeId::Extra(e_eq), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(c2, 1)), "at_least_one");
        let c3 = b.lin_expr([(NodeId::Extra(e_eq), 1), (NodeId::Base(r_eq_flag), -1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(c3, 0)), "bind_eq");

        run_brute_force_soundness_oracle(&b.build().unwrap(), 6, 100);

        // Explicit generalized Eq endpoint pruning check for lb < ub (non-Bool Int domain):
        // z = Reify(2x + 3y == 7), x in [2, 5], y = 1, z = 0 => forbidden x = 2 == lb => lb[x] becomes 3!
        let mut b2: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x2 = b2
            .declare_base_var("x", VarKind::Int { min: 2, max: 5 })
            .unwrap();
        let y2 = b2
            .declare_base_var("y", VarKind::Int { min: 0, max: 2 })
            .unwrap();
        let ex = b2.lin_expr([(NodeId::Base(x2), 2), (NodeId::Base(y2), 3)], 0);
        let re = b2
            .define_extra("re", ExtraDef::Reify(LinPred::eq(ex, 7)))
            .unwrap();
        let re_expr = b2.var_expr(NodeId::Extra(re));
        b2.add_constraint(ConstraintExpr::Linear(LinPred::eq(re_expr, 0)), "not_eq");
        let m2 = b2.build().unwrap();
        let c2 = CompiledProblem::compile(&m2, &EpochPlan::single(&m2)).unwrap();
        let mut p2 = Propagator::new(&c2);
        p2.propagate_root(&c2).unwrap();
        p2.push_level();
        p2.assign_and_propagate(&c2, PropNodeId::new(1), 1).unwrap();
        assert_eq!((p2.state.lb[0], p2.state.ub[0]), (3, 5));

        // Also test upper endpoint pruning: x in [0, 2], y = 1 => forbidden x = 2 == ub => ub[x] becomes 1!
        let mut b3: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x3 = b3
            .declare_base_var("x", VarKind::Int { min: 0, max: 2 })
            .unwrap();
        let y3 = b3
            .declare_base_var("y", VarKind::Int { min: 0, max: 2 })
            .unwrap();
        let ex3 = b3.lin_expr([(NodeId::Base(x3), 2), (NodeId::Base(y3), 3)], 0);
        let re3 = b3
            .define_extra("re", ExtraDef::Reify(LinPred::eq(ex3, 7)))
            .unwrap();
        let re3_expr = b3.var_expr(NodeId::Extra(re3));
        b3.add_constraint(ConstraintExpr::Linear(LinPred::eq(re3_expr, 0)), "not_eq");
        let m3 = b3.build().unwrap();
        let c3 = CompiledProblem::compile(&m3, &EpochPlan::single(&m3)).unwrap();
        let mut p3 = Propagator::new(&c3);
        p3.propagate_root(&c3).unwrap();
        p3.push_level();
        p3.assign_and_propagate(&c3, PropNodeId::new(1), 1).unwrap();
        assert_eq!((p3.state.lb[0], p3.state.ub[0]), (0, 1));
    }

    #[test]
    fn oracle_max_zero_and_abs_with_strength_checks() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x = b
            .declare_base_var("x", VarKind::Int { min: -3, max: 4 })
            .unwrap();
        let y = b
            .declare_base_var("y", VarKind::Int { min: -3, max: 4 })
            .unwrap();

        let ex1 = b.lin_expr([(NodeId::Base(x), 1), (NodeId::Base(y), -1)], -1);
        let emz = b.define_extra("mz", ExtraDef::MaxZero(ex1)).unwrap();

        let ex2 = b.lin_expr([(NodeId::Base(x), 1), (NodeId::Base(y), 1)], 0);
        let eabs = b.define_extra("abs", ExtraDef::Abs(ex2)).unwrap();

        let c1 = b.var_expr(NodeId::Extra(emz));
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(c1, 2)), "mz_ub");
        let c2 = b.var_expr(NodeId::Extra(eabs));
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(c2, 2)), "abs_lb");
        let c3 = b.var_expr(NodeId::Extra(eabs));
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(c3, 4)), "abs_ub");

        run_brute_force_soundness_oracle(&b.build().unwrap(), 7, 100);

        // Explicit Abs strength check: x in [-3, 1], |x| >= 2 => positive branch impossible => x <= -2!
        let mut b2: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x2 = b2
            .declare_base_var("x", VarKind::Int { min: -3, max: 1 })
            .unwrap();
        let ex = b2.var_expr(NodeId::Base(x2));
        let eabs2 = b2.define_extra("abs", ExtraDef::Abs(ex)).unwrap();
        let eabs2_expr = b2.var_expr(NodeId::Extra(eabs2));
        b2.add_constraint(
            ConstraintExpr::Linear(LinPred::geq(eabs2_expr, 2)),
            "abs_ge2",
        );
        let m2 = b2.build().unwrap();
        let c2 = CompiledProblem::compile(&m2, &EpochPlan::single(&m2)).unwrap();
        let mut p2 = Propagator::new(&c2);
        p2.propagate_root(&c2).unwrap();
        assert_eq!((p2.state.lb[0], p2.state.ub[0]), (-3, -2));
    }

    #[test]
    fn oracle_int_min_and_int_max_with_unique_support_strength() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x = b
            .declare_base_var("x", VarKind::Int { min: -3, max: 4 })
            .unwrap();
        let y = b
            .declare_base_var("y", VarKind::Int { min: -3, max: 4 })
            .unwrap();
        let z = b
            .declare_base_var("z", VarKind::Int { min: -2, max: 2 })
            .unwrap();

        let l1 = b.lin_expr([(NodeId::Base(x), 1)], 0);
        let l2 = b.lin_expr([(NodeId::Base(y), 1), (NodeId::Base(z), 1)], 0);
        let l3 = b.lin_expr([(NodeId::Base(z), 2)], 1);

        let slice_min = b.lin_expr_slice([l1, l2, l3]);
        let emin = b.define_extra("imin", ExtraDef::IntMin(slice_min)).unwrap();

        let slice_max = b.lin_expr_slice([l1, l2]);
        let emax = b.define_extra("imax", ExtraDef::IntMax(slice_max)).unwrap();

        let c1 = b.var_expr(NodeId::Extra(emin));
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(c1, 0)), "min_le0");
        let c2 = b.var_expr(NodeId::Extra(emin));
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(c2, -2)), "min_ge_m2");
        let c3 = b.var_expr(NodeId::Extra(emax));
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(c3, 2)), "max_ge2");
        let c4 = b.var_expr(NodeId::Extra(emax));
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(c4, 3)), "max_le3");

        run_brute_force_soundness_oracle(&b.build().unwrap(), 8, 100);

        // Explicit unique-support strength check for IntMin and IntMax:
        // min(x, y) <= 2 with x in [3, 5], y in [0, 4] => only y can support <= 2 => y <= 2!
        let mut b2: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x2 = b2
            .declare_base_var("x", VarKind::Int { min: 3, max: 5 })
            .unwrap();
        let y2 = b2
            .declare_base_var("y", VarKind::Int { min: 0, max: 4 })
            .unwrap();
        let lx = b2.var_expr(NodeId::Base(x2));
        let ly = b2.var_expr(NodeId::Base(y2));
        let sl = b2.lin_expr_slice([lx, ly]);
        let emin2 = b2.define_extra("imin", ExtraDef::IntMin(sl)).unwrap();
        let emin2_expr = b2.var_expr(NodeId::Extra(emin2));
        b2.add_constraint(
            ConstraintExpr::Linear(LinPred::leq(emin2_expr, 2)),
            "min_le2",
        );
        let m2 = b2.build().unwrap();
        let c2 = CompiledProblem::compile(&m2, &EpochPlan::single(&m2)).unwrap();
        let mut p2 = Propagator::new(&c2);
        p2.propagate_root(&c2).unwrap();
        assert_eq!((p2.state.lb[1], p2.state.ub[1]), (0, 2));

        // max(x, y) >= 3 with x in [0, 2], y in [0, 4] => only y can support >= 3 => y >= 3!
        let mut b3: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x3 = b3
            .declare_base_var("x", VarKind::Int { min: 0, max: 2 })
            .unwrap();
        let y3 = b3
            .declare_base_var("y", VarKind::Int { min: 0, max: 4 })
            .unwrap();
        let lx3 = b3.var_expr(NodeId::Base(x3));
        let ly3 = b3.var_expr(NodeId::Base(y3));
        let sl3 = b3.lin_expr_slice([lx3, ly3]);
        let emax3 = b3.define_extra("imax", ExtraDef::IntMax(sl3)).unwrap();
        let emax3_expr = b3.var_expr(NodeId::Extra(emax3));
        b3.add_constraint(
            ConstraintExpr::Linear(LinPred::geq(emax3_expr, 3)),
            "max_ge3",
        );
        let m3 = b3.build().unwrap();
        let c3 = CompiledProblem::compile(&m3, &EpochPlan::single(&m3)).unwrap();
        let mut p3 = Propagator::new(&c3);
        p3.propagate_root(&c3).unwrap();
        assert_eq!((p3.state.lb[1], p3.state.ub[1]), (3, 4));
    }

    #[test]
    fn multi_layer_extra_dag_backward_wakeup_and_oracle() {
        // Layer 1: e1 = BoolAnd([b0, b1])
        // Layer 2: e2 = BoolOr([e1, b2])
        // Constraint: e2 == 1
        // When b2 = 0: e2 wakes -> forces e1 = 1 -> e1 backward-wakes -> forces b0 = 1 and b1 = 1!
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let b0 = b.declare_base_var("b0", VarKind::Bool).unwrap();
        let b1 = b.declare_base_var("b1", VarKind::Bool).unwrap();
        let b2 = b.declare_base_var("b2", VarKind::Bool).unwrap();

        let l1 = b.bool_lits([
            BoolLit::Pos(NodeId::Base(b0)),
            BoolLit::Pos(NodeId::Base(b1)),
        ]);
        let e1 = b.define_extra("e1", ExtraDef::BoolAnd(l1)).unwrap();

        let l2 = b.bool_lits([
            BoolLit::Pos(NodeId::Extra(e1)),
            BoolLit::Pos(NodeId::Base(b2)),
        ]);
        let e2 = b.define_extra("e2", ExtraDef::BoolOr(l2)).unwrap();

        let e2_expr = b.var_expr(NodeId::Extra(e2));
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(e2_expr, 1)), "force_e2");

        let model = b.build().unwrap();
        run_brute_force_soundness_oracle(&model, 9, 40);

        // Explicit backward wake-up assertion
        let compiled = CompiledProblem::compile(&model, &EpochPlan::single(&model)).unwrap();
        let mut prop = Propagator::new(&compiled);
        prop.propagate_root(&compiled).unwrap();
        prop.push_level();
        prop.assign_and_propagate(&compiled, PropNodeId::new(2), 0)
            .unwrap();

        assert_eq!(
            (prop.state.lb[0], prop.state.ub[0]),
            (1, 1),
            "b0 must be forced to 1 via backward wake-up of e1"
        );
        assert_eq!(
            (prop.state.lb[1], prop.state.ub[1]),
            (1, 1),
            "b1 must be forced to 1 via backward wake-up of e1"
        );
    }

    #[test]
    fn conflict_before_mutation_and_extreme_i128_bounds_are_atomic() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x = b
            .declare_base_var("x", VarKind::Int { min: -2, max: 3 })
            .unwrap();
        let y = b
            .declare_base_var("y", VarKind::Int { min: 0, max: 5 })
            .unwrap();
        let ex = b.lin_expr([(NodeId::Base(x), 1), (NodeId::Base(y), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(ex, 6)), "c");
        let model = b.build().unwrap();
        let compiled = CompiledProblem::compile(&model, &EpochPlan::single(&model)).unwrap();
        let mut prop = Propagator::new(&compiled);
        prop.propagate_root(&compiled).unwrap();
        prop.push_level();

        let before = (
            prop.state.lb.clone(),
            prop.state.ub.clone(),
            prop.state.min_act.clone(),
            prop.state.max_act.clone(),
            prop.state.trail.len(),
            prop.propagations,
        );

        let nx = PropNodeId::new(0);
        let src = ConflictSource::Decision(nx);

        // Exceeds i64::MAX and ub -> Err without mutating anything!
        assert_eq!(
            prop.tighten_lb_i128(&compiled, nx, (i64::MAX as i128) + 100, src),
            Err(src)
        );
        // Below i64::MIN and lb -> Err without mutating anything!
        assert_eq!(
            prop.tighten_ub_i128(&compiled, nx, (i64::MIN as i128) - 100, src),
            Err(src)
        );
        // Below lb for tighten_lb -> no-op Ok(false)
        assert_eq!(
            prop.tighten_lb_i128(&compiled, nx, (i64::MIN as i128) - 100, src),
            Ok(false)
        );
        // Above ub for tighten_ub -> no-op Ok(false)
        assert_eq!(
            prop.tighten_ub_i128(&compiled, nx, (i64::MAX as i128) + 100, src),
            Ok(false)
        );

        assert_eq!(
            (
                prop.state.lb,
                prop.state.ub,
                prop.state.min_act,
                prop.state.max_act,
                prop.state.trail.len(),
                prop.propagations,
            ),
            before
        );
    }

    #[test]
    fn bool_dot_backward_strength_checks() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let a0 = b.declare_base_var("a0", VarKind::Bool).unwrap();
        let b0 = b.declare_base_var("b0", VarKind::Bool).unwrap();
        let a1 = b.declare_base_var("a1", VarKind::Bool).unwrap();
        let b1 = b.declare_base_var("b1", VarKind::Bool).unwrap();
        let z_var = b.declare_base_var("z", VarKind::Bool).unwrap();

        let pairs = b.bool_pairs([
            (
                BoolLit::Pos(NodeId::Base(a0)),
                BoolLit::Pos(NodeId::Base(b0)),
            ),
            (
                BoolLit::Pos(NodeId::Base(a1)),
                BoolLit::Pos(NodeId::Base(b1)),
            ),
        ]);
        let edot = b.define_extra("dot", ExtraDef::BoolDot(pairs)).unwrap();
        let link = b.lin_expr([(NodeId::Extra(edot), 1), (NodeId::Base(z_var), -1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::eq(link, 0)), "link");
        let model = b.build().unwrap();
        let compiled = CompiledProblem::compile(&model, &EpochPlan::single(&model)).unwrap();
        let mut prop = Propagator::new(&compiled);
        prop.propagate_root(&compiled).unwrap();

        // Case 1: z = 1 and a0 = 0 => only pair 1 alive => forces a1 = 1 and b1 = 1!
        prop.push_level();
        prop.assign_and_propagate(&compiled, PropNodeId::new(4), 1)
            .unwrap();
        prop.assign_and_propagate(&compiled, PropNodeId::new(0), 0)
            .unwrap();
        assert_eq!((prop.state.lb[2], prop.state.ub[2]), (1, 1));
        assert_eq!((prop.state.lb[3], prop.state.ub[3]), (1, 1));
        prop.undo_to_level(&compiled, 0);

        // Case 2: z = 0 and a0 = 1 => forces b0 = 0!
        prop.push_level();
        prop.assign_and_propagate(&compiled, PropNodeId::new(4), 0)
            .unwrap();
        prop.assign_and_propagate(&compiled, PropNodeId::new(0), 1)
            .unwrap();
        assert_eq!((prop.state.lb[1], prop.state.ub[1]), (0, 0));
    }

    #[test]
    fn zero_term_reify_and_constant_lin_exprs_oracle() {
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let x = b.declare_base_var("x", VarKind::Bool).unwrap();
        let r_const_true = b
            .define_extra(
                "rc1",
                ExtraDef::Reify(LinPred::eq(LinExprRef::constant(3), 3)),
            )
            .unwrap();
        let r_const_false = b
            .define_extra(
                "rc2",
                ExtraDef::Reify(LinPred::leq(LinExprRef::constant(5), 2)),
            )
            .unwrap();
        let ex = b.lin_expr(
            [
                (NodeId::Base(x), 1),
                (NodeId::Extra(r_const_true), 1),
                (NodeId::Extra(r_const_false), 1),
            ],
            0,
        );
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(ex, 1)), "c");
        run_brute_force_soundness_oracle(&b.build().unwrap(), 10, 20);
    }

    #[test]
    fn propagator_records_exact_causal_levels_and_reasons_across_constraints_and_extras() {
        // Chain:
        //   Epoch 0 decision: a = 1 (level 1, epoch 0)
        //   Constraint c_link: a + b <= 1  => forces b = 0 (ub[b] = 0, level 1, reason Constraint(c_link))
        //   Extra e_and: BoolAnd([b, c])   => forward forces e_and = 0 (ub[e_and] = 0, level 1, reason Extra(e_and))
        //   Constraint c_req: e_and + d >= 1 => forces d = 1 (lb[d] = 1, level 1, reason Constraint(c_req))
        let mut b: IrBuilder<&str, &str, &str> = IrBuilder::new();
        let va = b.declare_base_var("a", VarKind::Bool).unwrap();
        let vb = b.declare_base_var("b", VarKind::Bool).unwrap();
        let vc = b.declare_base_var("c", VarKind::Bool).unwrap();
        let vd = b.declare_base_var("d", VarKind::Bool).unwrap();

        let link_expr = b.lin_expr([(NodeId::Base(va), 1), (NodeId::Base(vb), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::leq(link_expr, 1)), "c_link");

        let and_lits = b.bool_lits([
            BoolLit::Pos(NodeId::Base(vb)),
            BoolLit::Pos(NodeId::Base(vc)),
        ]);
        let e_and = b
            .define_extra("e_and", ExtraDef::BoolAnd(and_lits))
            .unwrap();

        let req_expr = b.lin_expr([(NodeId::Extra(e_and), 1), (NodeId::Base(vd), 1)], 0);
        b.add_constraint(ConstraintExpr::Linear(LinPred::geq(req_expr, 1)), "c_req");

        let model = b.build().unwrap();
        let compiled = CompiledProblem::compile(&model, &EpochPlan::single(&model)).unwrap();
        let mut prop = Propagator::new(&compiled);
        prop.propagate_root(&compiled).unwrap();

        let na = PropNodeId::new(va.as_u32());
        let nb = PropNodeId::new(vb.as_u32());
        let nd = PropNodeId::new(vd.as_u32());
        let pe_node = compiled.extra_to_prop[e_and.index()].expect("e_and is propagated");
        let pe_idx = compiled.node_as_extra(pe_node).expect("extra idx");

        let c_link = compiled.node_constraints(na)[0].0;
        let c_req = compiled.node_constraints(nd)[0].0;

        assert_eq!(prop.push_level_for_epoch(3), 1);
        prop.assign_and_propagate(&compiled, na, 1).unwrap();

        assert_eq!(prop.state.level_epoch, vec![3]);
        assert_eq!(prop.state.lb[na.index()], 1);
        assert_eq!(prop.state.lb_level[na.index()], 1);
        assert_eq!(
            prop.state.lb_reason[na.index()],
            ConflictSource::Decision(na)
        );

        assert_eq!(prop.state.ub[nb.index()], 0);
        assert_eq!(prop.state.ub_level[nb.index()], 1);
        assert_eq!(
            prop.state.ub_reason[nb.index()],
            ConflictSource::Constraint(c_link)
        );

        assert_eq!(prop.state.ub[pe_node.index()], 0);
        assert_eq!(prop.state.ub_level[pe_node.index()], 1);
        assert_eq!(
            prop.state.ub_reason[pe_node.index()],
            ConflictSource::Extra(pe_idx)
        );

        assert_eq!(prop.state.lb[nd.index()], 1);
        assert_eq!(prop.state.lb_level[nd.index()], 1);
        assert_eq!(
            prop.state.lb_reason[nd.index()],
            ConflictSource::Constraint(c_req)
        );

        // Undo restores all causal provenance cleanly.
        prop.undo_to_level(&compiled, 0);
        assert!(prop.state.level_epoch.is_empty());
        for node in [na, nb, pe_node, nd] {
            assert_eq!(prop.state.lb_level[node.index()], 0);
            assert_eq!(prop.state.ub_level[node.index()], 0);
            assert_eq!(
                prop.state.lb_reason[node.index()],
                ConflictSource::RootInfeasible
            );
            assert_eq!(
                prop.state.ub_reason[node.index()],
                ConflictSource::RootInfeasible
            );
        }
    }
}
