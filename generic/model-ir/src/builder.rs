//! [`IrBuilder`] and [`ExtraCtx`] for constructing an [`IrModel`] with lazy DFS
//! expansion, cycle detection, topological ordering, and interval bound propagation.

use std::collections::HashMap;
use std::convert::Infallible;

use collomatique_ilp::UsableData;

use crate::arena::{IrArena, LinExprBuilder};
use crate::errors::{BaseVarError, BuildError, DuplicateExtra};
use crate::model::IrModel;
use crate::types::{
    BaseVarId, BoolLit, Bounds, BuildMode, CmpOp, ConstraintExpr, ConstraintId, ExtraDef, ExtraId,
    LinExprRef, LinPred, NodeId, NodeRef, ObjectiveTerm, ObjectiveWeight, SliceRef, VarKind,
};

/// Builder for assembling an [`IrModel`].
///
/// Extras may be registered eagerly via [`IrBuilder::define_extra`] /
/// [`IrBuilder::define_extra_by_id`], resolved lazily via
/// [`IrBuilder::build_with_resolver`], or a mixture of both.
#[derive(Debug, Clone)]
pub struct IrBuilder<B, E, C, O = ()> {
    mode: BuildMode,
    base_vars: Vec<(B, VarKind)>,
    base_var_index: HashMap<B, BaseVarId>,
    extras: Vec<E>,
    extra_index: HashMap<E, ExtraId>,
    extra_defs: Vec<Option<ExtraDef>>,
    forced_extras: Vec<ExtraId>,
    constraints: Vec<(ConstraintExpr, C)>,
    objectives: Vec<ObjectiveTerm<O>>,
    arena: IrArena,
}

impl<B, E, C, O> Default for IrBuilder<B, E, C, O>
where
    B: UsableData,
    E: UsableData,
    C: UsableData,
{
    fn default() -> Self {
        Self::new()
    }
}

/// Context passed to the lazy extra resolver during [`IrBuilder::build_with_resolver`].
pub struct ExtraCtx<'a, B, E> {
    mode: BuildMode,
    base_vars: &'a [(B, VarKind)],
    base_var_index: &'a HashMap<B, BaseVarId>,
    extras: &'a mut Vec<E>,
    extra_index: &'a mut HashMap<E, ExtraId>,
    extra_defs: &'a mut Vec<Option<ExtraDef>>,
    arena: &'a mut IrArena,
}

impl<'a, B, E> ExtraCtx<'a, B, E>
where
    B: UsableData,
    E: UsableData,
{
    #[inline]
    pub fn mode(&self) -> BuildMode {
        self.mode
    }

    #[inline]
    pub fn is_checker_only(&self) -> bool {
        self.mode == BuildMode::CheckerOnly
    }

    #[inline]
    pub fn base_var(&self, name: &B) -> Option<BaseVarId> {
        self.base_var_index.get(name).copied()
    }

    #[inline]
    pub fn base_var_kind(&self, id: BaseVarId) -> VarKind {
        self.base_vars[id.index()].1
    }

    /// Intern an extra by name, returning its tentative [`ExtraId`].
    pub fn extra(&mut self, name: E) -> ExtraId {
        if let Some(&id) = self.extra_index.get(&name) {
            return id;
        }
        let id = ExtraId::new(
            u32::try_from(self.extras.len()).expect("IR extra count exceeds u32::MAX"),
        );
        self.extras.push(name.clone());
        self.extra_defs.push(None);
        self.extra_index.insert(name, id);
        id
    }

    #[inline]
    pub fn lin_expr(
        &mut self,
        terms: impl IntoIterator<Item = (NodeId, i64)>,
        constant: i64,
    ) -> LinExprRef {
        let terms = self.arena.push_lin_terms(terms);
        LinExprRef { terms, constant }
    }

    #[inline]
    pub fn push_lin_expr(&mut self, builder: &LinExprBuilder) -> LinExprRef {
        self.arena.push_lin_expr(builder)
    }

    #[inline]
    pub fn var_expr(&mut self, node: impl Into<NodeId>) -> LinExprRef {
        self.lin_expr([(node.into(), 1)], 0)
    }

    #[inline]
    pub fn sum_expr(&mut self, nodes: impl IntoIterator<Item = NodeId>) -> LinExprRef {
        self.lin_expr(nodes.into_iter().map(|n| (n, 1)), 0)
    }

    #[inline]
    pub fn bool_lits(&mut self, lits: impl IntoIterator<Item = BoolLit>) -> SliceRef<BoolLit> {
        self.arena.push_bool_lits(lits)
    }

    #[inline]
    pub fn bool_pairs(
        &mut self,
        pairs: impl IntoIterator<Item = (BoolLit, BoolLit)>,
    ) -> SliceRef<(BoolLit, BoolLit)> {
        self.arena.push_bool_pairs(pairs)
    }

    #[inline]
    pub fn lin_expr_slice(
        &mut self,
        exprs: impl IntoIterator<Item = LinExprRef>,
    ) -> SliceRef<LinExprRef> {
        self.arena.push_lin_exprs(exprs)
    }

    #[inline]
    pub fn extra_bool_and(&mut self, lits: impl IntoIterator<Item = BoolLit>) -> ExtraDef {
        ExtraDef::BoolAnd(self.bool_lits(lits))
    }

    #[inline]
    pub fn extra_bool_or(&mut self, lits: impl IntoIterator<Item = BoolLit>) -> ExtraDef {
        ExtraDef::BoolOr(self.bool_lits(lits))
    }

    #[inline]
    pub fn extra_bool_dot(
        &mut self,
        pairs: impl IntoIterator<Item = (BoolLit, BoolLit)>,
    ) -> ExtraDef {
        ExtraDef::BoolDot(self.bool_pairs(pairs))
    }

    #[inline]
    pub fn extra_int_min(&mut self, exprs: impl IntoIterator<Item = LinExprRef>) -> ExtraDef {
        ExtraDef::IntMin(self.lin_expr_slice(exprs))
    }

    #[inline]
    pub fn extra_int_max(&mut self, exprs: impl IntoIterator<Item = LinExprRef>) -> ExtraDef {
        ExtraDef::IntMax(self.lin_expr_slice(exprs))
    }
}

impl<B, E, C, O> IrBuilder<B, E, C, O>
where
    B: UsableData,
    E: UsableData,
    C: UsableData,
{
    /// Create a new builder in [`BuildMode::Full`].
    pub fn new() -> Self {
        Self::with_mode(BuildMode::Full)
    }

    /// Create a new builder with the given [`BuildMode`].
    pub fn with_mode(mode: BuildMode) -> Self {
        Self {
            mode,
            base_vars: Vec::new(),
            base_var_index: HashMap::new(),
            extras: Vec::new(),
            extra_index: HashMap::new(),
            extra_defs: Vec::new(),
            forced_extras: Vec::new(),
            constraints: Vec::new(),
            objectives: Vec::new(),
            arena: IrArena::default(),
        }
    }

    /// Convert an existing [`IrModel`] back into an [`IrBuilder`] so additional
    /// constraints, extras, and objective terms can be appended without rebuilding
    /// the model from scratch.
    ///
    /// The returned builder is in [`BuildMode::Full`] and preserves all base-variable
    /// IDs, existing extras (marked as already defined), constraints, objectives, and
    /// arena payloads without cloning the arena.
    ///
    /// Note: `forced_extras` is initialized empty, so any extra that was previously
    /// kept solely via [`IrBuilder::force_extra`] (with no constraint or objective
    /// reference) will be pruned on the next [`IrBuilder::build`] unless re-forced.
    pub fn from_model(model: IrModel<B, E, C, O>) -> Self {
        Self {
            mode: BuildMode::Full,
            base_vars: model.base_vars,
            base_var_index: model.base_var_index,
            extras: model.extra_names,
            extra_index: model.extra_index,
            extra_defs: model.extra_defs.into_iter().map(Some).collect(),
            forced_extras: Vec::new(),
            constraints: model.constraints,
            objectives: model.objectives,
            arena: model.arena,
        }
    }

    #[inline]
    pub fn mode(&self) -> BuildMode {
        self.mode
    }

    #[inline]
    pub fn is_checker_only(&self) -> bool {
        self.mode == BuildMode::CheckerOnly
    }

    // -----------------------------------------------------------------------
    // Base variables
    // -----------------------------------------------------------------------

    /// Declare a base variable with its domain [`VarKind`].
    pub fn declare_base_var(
        &mut self,
        name: B,
        kind: VarKind,
    ) -> Result<BaseVarId, BaseVarError<B>> {
        if let VarKind::Int { min, max } = kind
            && min > max
        {
            return Err(BaseVarError::InvalidBounds {
                var: name,
                min,
                max,
            });
        }
        if self.base_var_index.contains_key(&name) {
            return Err(BaseVarError::DuplicateBaseVar(name));
        }
        let id = BaseVarId::new(
            u32::try_from(self.base_vars.len()).expect("IR base variable count exceeds u32::MAX"),
        );
        self.base_vars.push((name.clone(), kind));
        self.base_var_index.insert(name, id);
        Ok(id)
    }

    #[inline]
    pub fn base_var(&self, name: &B) -> Option<BaseVarId> {
        self.base_var_index.get(name).copied()
    }

    #[inline]
    pub fn base_var_kind(&self, id: BaseVarId) -> VarKind {
        self.base_vars[id.index()].1
    }

    // -----------------------------------------------------------------------
    // Extras
    // -----------------------------------------------------------------------

    /// Intern an extra by name without defining it yet, returning its tentative [`ExtraId`].
    pub fn extra(&mut self, name: E) -> ExtraId {
        if let Some(&id) = self.extra_index.get(&name) {
            return id;
        }
        let id = ExtraId::new(
            u32::try_from(self.extras.len()).expect("IR extra count exceeds u32::MAX"),
        );
        self.extras.push(name.clone());
        self.extra_defs.push(None);
        self.extra_index.insert(name, id);
        id
    }

    /// Intern and define an extra by name. Fails if this extra was already defined.
    pub fn define_extra(&mut self, name: E, def: ExtraDef) -> Result<ExtraId, DuplicateExtra<E>> {
        let id = self.extra(name.clone());
        if self.extra_defs[id.index()].is_some() {
            return Err(DuplicateExtra(name));
        }
        self.extra_defs[id.index()] = Some(def);
        Ok(id)
    }

    /// Define an already-interned extra by its tentative [`ExtraId`].
    pub fn define_extra_by_id(
        &mut self,
        id: ExtraId,
        def: ExtraDef,
    ) -> Result<(), DuplicateExtra<E>> {
        if self.extra_defs[id.index()].is_some() {
            return Err(DuplicateExtra(self.extras[id.index()].clone()));
        }
        self.extra_defs[id.index()] = Some(def);
        Ok(())
    }

    #[inline]
    pub fn has_extra_def(&self, id: ExtraId) -> bool {
        self.extra_defs.get(id.index()).is_some_and(|d| d.is_some())
    }

    /// Force an extra to be expanded and retained in the built model even if not
    /// referenced by any constraint or objective.
    #[inline]
    pub fn force_extra(&mut self, id: ExtraId) {
        self.forced_extras.push(id);
    }

    // -----------------------------------------------------------------------
    // Constraints & objectives
    // -----------------------------------------------------------------------

    pub fn add_constraint(&mut self, expr: ConstraintExpr, desc: C) -> ConstraintId {
        let id = ConstraintId::new(
            u32::try_from(self.constraints.len()).expect("IR constraint count exceeds u32::MAX"),
        );
        self.constraints.push((expr, desc));
        id
    }

    #[inline]
    pub fn add_linear_constraint(&mut self, pred: LinPred, desc: C) -> ConstraintId {
        self.add_constraint(ConstraintExpr::Linear(pred), desc)
    }

    #[inline]
    pub fn add_implies_constraint(
        &mut self,
        cond: BoolLit,
        target: LinPred,
        desc: C,
    ) -> ConstraintId {
        self.add_constraint(ConstraintExpr::Implies { cond, target }, desc)
    }

    /// Add a tagged objective term. Ignored in [`BuildMode::CheckerOnly`].
    pub fn add_objective_tagged(&mut self, weight: ObjectiveWeight, expr: LinExprRef, tag: O) {
        if self.mode == BuildMode::CheckerOnly {
            return;
        }
        self.objectives.push(ObjectiveTerm { weight, expr, tag });
    }

    // -----------------------------------------------------------------------
    // Arena helpers
    // -----------------------------------------------------------------------

    #[inline]
    pub fn lin_expr(
        &mut self,
        terms: impl IntoIterator<Item = (NodeId, i64)>,
        constant: i64,
    ) -> LinExprRef {
        let terms = self.arena.push_lin_terms(terms);
        LinExprRef { terms, constant }
    }

    #[inline]
    pub fn push_lin_expr(&mut self, builder: &LinExprBuilder) -> LinExprRef {
        self.arena.push_lin_expr(builder)
    }

    #[inline]
    pub fn var_expr(&mut self, node: impl Into<NodeId>) -> LinExprRef {
        self.lin_expr([(node.into(), 1)], 0)
    }

    #[inline]
    pub fn sum_expr(&mut self, nodes: impl IntoIterator<Item = NodeId>) -> LinExprRef {
        self.lin_expr(nodes.into_iter().map(|n| (n, 1)), 0)
    }

    #[inline]
    pub fn bool_lits(&mut self, lits: impl IntoIterator<Item = BoolLit>) -> SliceRef<BoolLit> {
        self.arena.push_bool_lits(lits)
    }

    #[inline]
    pub fn bool_pairs(
        &mut self,
        pairs: impl IntoIterator<Item = (BoolLit, BoolLit)>,
    ) -> SliceRef<(BoolLit, BoolLit)> {
        self.arena.push_bool_pairs(pairs)
    }

    #[inline]
    pub fn lin_expr_slice(
        &mut self,
        exprs: impl IntoIterator<Item = LinExprRef>,
    ) -> SliceRef<LinExprRef> {
        self.arena.push_lin_exprs(exprs)
    }

    #[inline]
    pub fn extra_bool_and(&mut self, lits: impl IntoIterator<Item = BoolLit>) -> ExtraDef {
        ExtraDef::BoolAnd(self.bool_lits(lits))
    }

    #[inline]
    pub fn extra_bool_or(&mut self, lits: impl IntoIterator<Item = BoolLit>) -> ExtraDef {
        ExtraDef::BoolOr(self.bool_lits(lits))
    }

    #[inline]
    pub fn extra_bool_dot(
        &mut self,
        pairs: impl IntoIterator<Item = (BoolLit, BoolLit)>,
    ) -> ExtraDef {
        ExtraDef::BoolDot(self.bool_pairs(pairs))
    }

    #[inline]
    pub fn extra_int_min(&mut self, exprs: impl IntoIterator<Item = LinExprRef>) -> ExtraDef {
        ExtraDef::IntMin(self.lin_expr_slice(exprs))
    }

    #[inline]
    pub fn extra_int_max(&mut self, exprs: impl IntoIterator<Item = LinExprRef>) -> ExtraDef {
        ExtraDef::IntMax(self.lin_expr_slice(exprs))
    }

    // -----------------------------------------------------------------------
    // Build
    // -----------------------------------------------------------------------

    /// Finalize the model using only extras explicitly defined on this builder.
    #[allow(clippy::type_complexity)]
    pub fn build(self) -> Result<IrModel<B, E, C, O>, BuildError<B, E, Infallible>> {
        self.build_with_resolver(|_, _| Ok(None))
    }

    /// Finalize the model, lazily resolving any referenced extra that was not yet
    /// explicitly defined via `resolver`.
    #[allow(clippy::type_complexity)]
    pub fn build_with_resolver<Err, F>(
        mut self,
        mut resolver: F,
    ) -> Result<IrModel<B, E, C, O>, BuildError<B, E, Err>>
    where
        F: FnMut(&E, &mut ExtraCtx<'_, B, E>) -> Result<Option<ExtraDef>, Err>,
    {
        // Step 1: Validate arena overflow and objective weights.
        if self.arena.has_overflow {
            return Err(BuildError::ArithmeticOverflow);
        }
        for (index, obj) in self.objectives.iter().enumerate() {
            if obj.weight.den == 0 {
                return Err(BuildError::InvalidObjectiveWeight { index });
            }
        }

        // Step 2: Collect root tentative ExtraIds deterministically.
        let mut roots: Vec<ExtraId> = Vec::new();
        for (expr, _) in &self.constraints {
            match *expr {
                ConstraintExpr::Linear(pred) => {
                    collect_lin_expr_extras(&self.arena, pred.expr, &mut roots);
                }
                ConstraintExpr::Implies { cond, target } => {
                    if let NodeId::Extra(e) = cond.node() {
                        roots.push(e);
                    }
                    collect_lin_expr_extras(&self.arena, target.expr, &mut roots);
                }
                ConstraintExpr::Infeasible => {}
            }
        }
        for obj in &self.objectives {
            collect_lin_expr_extras(&self.arena, obj.expr, &mut roots);
        }
        roots.extend_from_slice(&self.forced_extras);

        // Step 3: Iterative 3-color DFS for lazy resolution, cycle detection, and
        // topological ordering (post-order: every dependency before its dependents).
        let mut state: Vec<VisitState> = vec![VisitState::Unvisited; self.extras.len()];
        let mut path: Vec<ExtraId> = Vec::new();
        let mut stack: Vec<DfsFrame> = Vec::new();
        let mut topo_order: Vec<ExtraId> = Vec::new();

        for root in roots {
            if state.len() < self.extras.len() {
                state.resize(self.extras.len(), VisitState::Unvisited);
            }
            if state[root.index()] == VisitState::Visited {
                continue;
            }

            enter_extra(
                root,
                self.mode,
                &self.base_vars,
                &self.base_var_index,
                &mut self.extras,
                &mut self.extra_index,
                &mut self.extra_defs,
                &mut self.arena,
                &mut resolver,
                &mut state,
                &mut path,
                &mut stack,
            )?;

            while let Some(frame) = stack.last_mut() {
                if frame.next_dep < frame.deps.len() {
                    let child = frame.deps[frame.next_dep];
                    frame.next_dep += 1;

                    if state.len() < self.extras.len() {
                        state.resize(self.extras.len(), VisitState::Unvisited);
                    }
                    match state[child.index()] {
                        VisitState::Visited => {}
                        VisitState::Visiting => {
                            let pos = path
                                .iter()
                                .position(|&id| id == child)
                                .expect("visiting node must be on active DFS path");
                            let cycle: Vec<E> = path[pos..]
                                .iter()
                                .map(|&id| self.extras[id.index()].clone())
                                .chain(std::iter::once(self.extras[child.index()].clone()))
                                .collect();
                            return Err(BuildError::CyclicExtra { cycle });
                        }
                        VisitState::Unvisited => {
                            enter_extra(
                                child,
                                self.mode,
                                &self.base_vars,
                                &self.base_var_index,
                                &mut self.extras,
                                &mut self.extra_index,
                                &mut self.extra_defs,
                                &mut self.arena,
                                &mut resolver,
                                &mut state,
                                &mut path,
                                &mut stack,
                            )?;
                        }
                    }
                } else {
                    let finished = stack.pop().expect("non-empty DFS stack").extra;
                    let popped = path.pop().expect("DFS path matches stack");
                    debug_assert_eq!(popped, finished);
                    state[finished.index()] = VisitState::Visited;
                    topo_order.push(finished);
                }
            }
        }

        // Step 4: Topological remap & compact arena (re-sorting LinExprRef terms).
        let mut remap: Vec<Option<ExtraId>> = vec![None; self.extras.len()];
        for (new_idx, &old_id) in topo_order.iter().enumerate() {
            remap[old_id.index()] = Some(ExtraId::new(
                u32::try_from(new_idx).expect("IR extra count exceeds u32::MAX"),
            ));
        }

        let mut new_arena = IrArena::default();
        let mut old_names: Vec<Option<E>> = self.extras.into_iter().map(Some).collect();
        let mut new_extra_names: Vec<E> = Vec::with_capacity(topo_order.len());
        let mut new_extra_index: HashMap<E, ExtraId> = HashMap::with_capacity(topo_order.len());
        let mut new_extra_defs: Vec<ExtraDef> = Vec::with_capacity(topo_order.len());

        for (new_idx, &old_id) in topo_order.iter().enumerate() {
            let name = old_names[old_id.index()]
                .take()
                .expect("reachable extra appears once in topo_order");
            let new_id = ExtraId::new(new_idx as u32);
            new_extra_index.insert(name.clone(), new_id);
            new_extra_names.push(name);

            let old_def = self.extra_defs[old_id.index()].expect("reachable extra must be defined");
            let new_def = remap_extra_def(old_def, &self.arena, &mut new_arena, &remap);
            new_extra_defs.push(new_def);
        }

        let new_constraints: Vec<(ConstraintExpr, C)> = self
            .constraints
            .into_iter()
            .map(|(expr, desc)| {
                let mapped = match expr {
                    ConstraintExpr::Linear(pred) => ConstraintExpr::Linear(remap_lin_pred(
                        pred,
                        &self.arena,
                        &mut new_arena,
                        &remap,
                    )),
                    ConstraintExpr::Implies { cond, target } => ConstraintExpr::Implies {
                        cond: remap_bool_lit(cond, &remap),
                        target: remap_lin_pred(target, &self.arena, &mut new_arena, &remap),
                    },
                    ConstraintExpr::Infeasible => ConstraintExpr::Infeasible,
                };
                (mapped, desc)
            })
            .collect();

        let new_objectives: Vec<ObjectiveTerm<O>> = self
            .objectives
            .into_iter()
            .map(|obj| ObjectiveTerm {
                weight: obj.weight,
                expr: remap_lin_expr(obj.expr, &self.arena, &mut new_arena, &remap),
                tag: obj.tag,
            })
            .collect();

        if new_arena.has_overflow {
            return Err(BuildError::ArithmeticOverflow);
        }

        // Step 5: Single-pass interval bound propagation in i128 + boolean literal validation.
        let mut extra_bounds: Vec<Bounds> = Vec::with_capacity(new_extra_defs.len());
        let base_var_kind = |id: BaseVarId| self.base_vars[id.index()].1;

        for (idx, &def) in new_extra_defs.iter().enumerate() {
            let bounds = propagate_extra_bounds(def, &new_arena, base_var_kind, &extra_bounds)
                .map_err(|err| match err {
                    BoundPropError::NonBooleanLiteral(node) => BuildError::NonBooleanLiteral {
                        node: node_to_ref(node, &self.base_vars, &new_extra_names),
                    },
                    BoundPropError::BoundOverflow => BuildError::BoundOverflow {
                        extra: new_extra_names[idx].clone(),
                    },
                })?;
            extra_bounds.push(bounds);
        }

        for &(expr, _) in &new_constraints {
            match expr {
                ConstraintExpr::Linear(pred) => {
                    checked_lin_expr_bounds_i128(
                        pred.expr,
                        &new_arena,
                        base_var_kind,
                        &extra_bounds,
                    )
                    .ok_or(BuildError::ArithmeticOverflow)?;
                }
                ConstraintExpr::Implies { cond, target } => {
                    validate_bool_lit_bounds(cond, base_var_kind, &extra_bounds).map_err(
                        |node| BuildError::NonBooleanLiteral {
                            node: node_to_ref(node, &self.base_vars, &new_extra_names),
                        },
                    )?;
                    checked_lin_expr_bounds_i128(
                        target.expr,
                        &new_arena,
                        base_var_kind,
                        &extra_bounds,
                    )
                    .ok_or(BuildError::ArithmeticOverflow)?;
                }
                ConstraintExpr::Infeasible => {}
            }
        }

        for obj in &new_objectives {
            checked_lin_expr_bounds_i128(obj.expr, &new_arena, base_var_kind, &extra_bounds)
                .ok_or(BuildError::ArithmeticOverflow)?;
        }

        Ok(IrModel {
            base_vars: self.base_vars,
            base_var_index: self.base_var_index,
            extra_names: new_extra_names,
            extra_index: new_extra_index,
            extra_defs: new_extra_defs,
            extra_bounds,
            constraints: new_constraints,
            objectives: new_objectives,
            arena: new_arena,
        })
    }
}

impl<B, E, C> IrBuilder<B, E, C, ()>
where
    B: UsableData,
    E: UsableData,
    C: UsableData,
{
    /// Add an untagged objective term (`tag = ()`). Ignored in [`BuildMode::CheckerOnly`].
    #[inline]
    pub fn add_objective(&mut self, weight: ObjectiveWeight, expr: LinExprRef) {
        self.add_objective_tagged(weight, expr, ());
    }
}

// ---------------------------------------------------------------------------
// Internal helpers for DFS, remapping, and bound propagation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VisitState {
    Unvisited,
    Visiting,
    Visited,
}

struct DfsFrame {
    extra: ExtraId,
    deps: Vec<ExtraId>,
    next_dep: usize,
}

#[allow(clippy::too_many_arguments)]
fn enter_extra<B, E, Err, F>(
    extra: ExtraId,
    mode: BuildMode,
    base_vars: &[(B, VarKind)],
    base_var_index: &HashMap<B, BaseVarId>,
    extras: &mut Vec<E>,
    extra_index: &mut HashMap<E, ExtraId>,
    extra_defs: &mut Vec<Option<ExtraDef>>,
    arena: &mut IrArena,
    resolver: &mut F,
    state: &mut Vec<VisitState>,
    path: &mut Vec<ExtraId>,
    stack: &mut Vec<DfsFrame>,
) -> Result<(), BuildError<B, E, Err>>
where
    B: UsableData,
    E: UsableData,
    F: FnMut(&E, &mut ExtraCtx<'_, B, E>) -> Result<Option<ExtraDef>, Err>,
{
    if extra_defs[extra.index()].is_none() {
        let name = extras[extra.index()].clone();
        let mut ctx = ExtraCtx {
            mode,
            base_vars,
            base_var_index,
            extras,
            extra_index,
            extra_defs,
            arena,
        };
        let resolved =
            resolver(&name, &mut ctx).map_err(|source| BuildError::ExtraResolverError {
                extra: name.clone(),
                source,
            })?;
        match resolved {
            Some(def) => {
                extra_defs[extra.index()] = Some(def);
            }
            None => return Err(BuildError::UndeclaredExtra(name)),
        }
        if arena.has_overflow {
            return Err(BuildError::ArithmeticOverflow);
        }
        if state.len() < extras.len() {
            state.resize(extras.len(), VisitState::Unvisited);
        }
    }

    let def = extra_defs[extra.index()].expect("extra must be defined after resolution");

    if let ExtraDef::IntMin(slice) | ExtraDef::IntMax(slice) = def
        && slice.is_empty()
    {
        return Err(BuildError::EmptyIntAggregate {
            extra: extras[extra.index()].clone(),
        });
    }

    let mut deps = Vec::new();
    collect_extra_def_deps(arena, def, &mut deps);

    state[extra.index()] = VisitState::Visiting;
    path.push(extra);
    stack.push(DfsFrame {
        extra,
        deps,
        next_dep: 0,
    });
    Ok(())
}
fn collect_lin_expr_extras(arena: &IrArena, expr: LinExprRef, out: &mut Vec<ExtraId>) {
    for &(node, _) in arena.lin_terms(expr.terms) {
        if let NodeId::Extra(e) = node {
            out.push(e);
        }
    }
}

fn collect_extra_def_deps(arena: &IrArena, def: ExtraDef, out: &mut Vec<ExtraId>) {
    match def {
        ExtraDef::BoolAnd(slice) | ExtraDef::BoolOr(slice) => {
            for &lit in arena.bool_lits(slice) {
                if let NodeId::Extra(e) = lit.node() {
                    out.push(e);
                }
            }
        }
        ExtraDef::BoolDot(slice) => {
            for &(a, b) in arena.bool_pairs(slice) {
                if let NodeId::Extra(e) = a.node() {
                    out.push(e);
                }
                if let NodeId::Extra(e) = b.node() {
                    out.push(e);
                }
            }
        }
        ExtraDef::Reify(pred) => {
            collect_lin_expr_extras(arena, pred.expr, out);
        }
        ExtraDef::IntMin(slice) | ExtraDef::IntMax(slice) => {
            for &expr in arena.lin_exprs(slice) {
                collect_lin_expr_extras(arena, expr, out);
            }
        }
        ExtraDef::MaxZero(expr) | ExtraDef::Abs(expr) => {
            collect_lin_expr_extras(arena, expr, out);
        }
    }
}

#[inline]
pub(crate) fn remap_node(node: NodeId, remap: &[Option<ExtraId>]) -> NodeId {
    match node {
        NodeId::Base(b) => NodeId::Base(b),
        NodeId::Extra(e) => {
            NodeId::Extra(remap[e.index()].expect("referenced extra must be remapped"))
        }
    }
}

#[inline]
pub(crate) fn remap_bool_lit(lit: BoolLit, remap: &[Option<ExtraId>]) -> BoolLit {
    match lit {
        BoolLit::Pos(n) => BoolLit::Pos(remap_node(n, remap)),
        BoolLit::Neg(n) => BoolLit::Neg(remap_node(n, remap)),
    }
}

pub(crate) fn remap_lin_expr(
    expr: LinExprRef,
    old_arena: &IrArena,
    new_arena: &mut IrArena,
    remap: &[Option<ExtraId>],
) -> LinExprRef {
    let terms = new_arena.push_lin_terms(
        old_arena
            .lin_terms(expr.terms)
            .iter()
            .map(|&(node, coeff)| (remap_node(node, remap), coeff)),
    );
    LinExprRef {
        terms,
        constant: expr.constant,
    }
}

pub(crate) fn remap_lin_pred(
    pred: LinPred,
    old_arena: &IrArena,
    new_arena: &mut IrArena,
    remap: &[Option<ExtraId>],
) -> LinPred {
    LinPred {
        expr: remap_lin_expr(pred.expr, old_arena, new_arena, remap),
        op: pred.op,
        rhs: pred.rhs,
    }
}

pub(crate) fn remap_extra_def(
    def: ExtraDef,
    old_arena: &IrArena,
    new_arena: &mut IrArena,
    remap: &[Option<ExtraId>],
) -> ExtraDef {
    match def {
        ExtraDef::BoolAnd(slice) => ExtraDef::BoolAnd(
            new_arena.push_bool_lits(
                old_arena
                    .bool_lits(slice)
                    .iter()
                    .map(|&l| remap_bool_lit(l, remap)),
            ),
        ),
        ExtraDef::BoolOr(slice) => ExtraDef::BoolOr(
            new_arena.push_bool_lits(
                old_arena
                    .bool_lits(slice)
                    .iter()
                    .map(|&l| remap_bool_lit(l, remap)),
            ),
        ),
        ExtraDef::BoolDot(slice) => ExtraDef::BoolDot(
            new_arena.push_bool_pairs(
                old_arena
                    .bool_pairs(slice)
                    .iter()
                    .map(|&(a, b)| (remap_bool_lit(a, remap), remap_bool_lit(b, remap))),
            ),
        ),
        ExtraDef::Reify(pred) => ExtraDef::Reify(remap_lin_pred(pred, old_arena, new_arena, remap)),
        ExtraDef::IntMin(slice) => {
            let exprs: Vec<LinExprRef> = old_arena
                .lin_exprs(slice)
                .iter()
                .map(|&e| remap_lin_expr(e, old_arena, new_arena, remap))
                .collect();
            ExtraDef::IntMin(new_arena.push_lin_exprs(exprs))
        }
        ExtraDef::IntMax(slice) => {
            let exprs: Vec<LinExprRef> = old_arena
                .lin_exprs(slice)
                .iter()
                .map(|&e| remap_lin_expr(e, old_arena, new_arena, remap))
                .collect();
            ExtraDef::IntMax(new_arena.push_lin_exprs(exprs))
        }
        ExtraDef::MaxZero(expr) => {
            ExtraDef::MaxZero(remap_lin_expr(expr, old_arena, new_arena, remap))
        }
        ExtraDef::Abs(expr) => ExtraDef::Abs(remap_lin_expr(expr, old_arena, new_arena, remap)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BoundPropError {
    NonBooleanLiteral(NodeId),
    BoundOverflow,
}

#[inline]
fn node_to_ref<B: Clone, E: Clone>(
    node: NodeId,
    base_vars: &[(B, VarKind)],
    extra_names: &[E],
) -> NodeRef<B, E> {
    match node {
        NodeId::Base(id) => NodeRef::Base(base_vars[id.index()].0.clone()),
        NodeId::Extra(id) => NodeRef::Extra(extra_names[id.index()].clone()),
    }
}

#[inline]
fn lookup_node_bounds(
    node: NodeId,
    base_var_kind: impl Fn(BaseVarId) -> VarKind,
    extra_bounds: &[Bounds],
) -> Bounds {
    match node {
        NodeId::Base(id) => base_var_kind(id).bounds(),
        NodeId::Extra(id) => extra_bounds[id.index()],
    }
}

pub(crate) fn validate_bool_lit_bounds(
    lit: BoolLit,
    base_var_kind: impl Fn(BaseVarId) -> VarKind,
    extra_bounds: &[Bounds],
) -> Result<(i64, i64), NodeId> {
    let node = lit.node();
    let b = lookup_node_bounds(node, base_var_kind, extra_bounds);
    if !b.is_bool_range() {
        return Err(node);
    }
    if lit.is_negated() {
        Ok((1 - b.max, 1 - b.min))
    } else {
        Ok((b.min, b.max))
    }
}

pub(crate) fn checked_lin_expr_bounds_i128(
    expr: LinExprRef,
    arena: &IrArena,
    base_var_kind: impl Fn(BaseVarId) -> VarKind,
    extra_bounds: &[Bounds],
) -> Option<(i128, i128)> {
    let mut min: i128 = expr.constant as i128;
    let mut max: i128 = expr.constant as i128;
    for &(node, coeff) in arena.lin_terms(expr.terms) {
        let b = lookup_node_bounds(node, &base_var_kind, extra_bounds);
        let c = coeff as i128;
        let lo = b.min as i128;
        let hi = b.max as i128;
        if c >= 0 {
            min = min.checked_add(c.checked_mul(lo)?)?;
            max = max.checked_add(c.checked_mul(hi)?)?;
        } else {
            min = min.checked_add(c.checked_mul(hi)?)?;
            max = max.checked_add(c.checked_mul(lo)?)?;
        }
    }
    Some((min, max))
}

pub(crate) fn propagate_extra_bounds(
    def: ExtraDef,
    arena: &IrArena,
    base_var_kind: impl Fn(BaseVarId) -> VarKind,
    extra_bounds: &[Bounds],
) -> Result<Bounds, BoundPropError> {
    let to_bounds = |lo: i128, hi: i128| -> Result<Bounds, BoundPropError> {
        let min = i64::try_from(lo).map_err(|_| BoundPropError::BoundOverflow)?;
        let max = i64::try_from(hi).map_err(|_| BoundPropError::BoundOverflow)?;
        Ok(Bounds { min, max })
    };

    match def {
        ExtraDef::BoolAnd(slice) => {
            let lits = arena.bool_lits(slice);
            if lits.is_empty() {
                return Ok(Bounds::constant(1));
            }
            let mut any_false = false;
            let mut all_true = true;
            for &lit in lits {
                let (lo, hi) = validate_bool_lit_bounds(lit, &base_var_kind, extra_bounds)
                    .map_err(BoundPropError::NonBooleanLiteral)?;
                if hi == 0 {
                    any_false = true;
                }
                if lo == 0 {
                    all_true = false;
                }
            }
            if any_false {
                Ok(Bounds::constant(0))
            } else if all_true {
                Ok(Bounds::constant(1))
            } else {
                Ok(Bounds::BOOL)
            }
        }
        ExtraDef::BoolOr(slice) => {
            let lits = arena.bool_lits(slice);
            if lits.is_empty() {
                return Ok(Bounds::constant(0));
            }
            let mut any_true = false;
            let mut all_false = true;
            for &lit in lits {
                let (lo, hi) = validate_bool_lit_bounds(lit, &base_var_kind, extra_bounds)
                    .map_err(BoundPropError::NonBooleanLiteral)?;
                if lo == 1 {
                    any_true = true;
                }
                if hi == 1 {
                    all_false = false;
                }
            }
            if any_true {
                Ok(Bounds::constant(1))
            } else if all_false {
                Ok(Bounds::constant(0))
            } else {
                Ok(Bounds::BOOL)
            }
        }
        ExtraDef::BoolDot(slice) => {
            let pairs = arena.bool_pairs(slice);
            if pairs.is_empty() {
                return Ok(Bounds::constant(0));
            }
            let mut any_true = false;
            let mut all_false = true;
            for &(a, b) in pairs {
                let (a_lo, a_hi) = validate_bool_lit_bounds(a, &base_var_kind, extra_bounds)
                    .map_err(BoundPropError::NonBooleanLiteral)?;
                let (b_lo, b_hi) = validate_bool_lit_bounds(b, &base_var_kind, extra_bounds)
                    .map_err(BoundPropError::NonBooleanLiteral)?;
                let pair_always_true = a_lo == 1 && b_lo == 1;
                let pair_always_false = a_hi == 0 || b_hi == 0 || a == b.negated();
                if pair_always_true {
                    any_true = true;
                }
                if !pair_always_false {
                    all_false = false;
                }
            }
            if any_true {
                Ok(Bounds::constant(1))
            } else if all_false {
                Ok(Bounds::constant(0))
            } else {
                Ok(Bounds::BOOL)
            }
        }
        ExtraDef::Reify(pred) => {
            let (lo, hi) =
                checked_lin_expr_bounds_i128(pred.expr, arena, &base_var_kind, extra_bounds)
                    .ok_or(BoundPropError::BoundOverflow)?;
            let rhs = pred.rhs as i128;
            let bounds = match pred.op {
                CmpOp::Leq => {
                    if hi <= rhs {
                        Bounds::constant(1)
                    } else if lo > rhs {
                        Bounds::constant(0)
                    } else {
                        Bounds::BOOL
                    }
                }
                CmpOp::Geq => {
                    if lo >= rhs {
                        Bounds::constant(1)
                    } else if hi < rhs {
                        Bounds::constant(0)
                    } else {
                        Bounds::BOOL
                    }
                }
                CmpOp::Eq => {
                    if lo == rhs && hi == rhs {
                        Bounds::constant(1)
                    } else if hi < rhs || lo > rhs {
                        Bounds::constant(0)
                    } else {
                        Bounds::BOOL
                    }
                }
            };
            Ok(bounds)
        }
        ExtraDef::IntMin(slice) => {
            let exprs = arena.lin_exprs(slice);
            let mut iter = exprs.iter();
            let first = *iter.next().expect("IntMin validated non-empty");
            let (mut min_lo, mut min_hi) =
                checked_lin_expr_bounds_i128(first, arena, &base_var_kind, extra_bounds)
                    .ok_or(BoundPropError::BoundOverflow)?;
            for &expr in iter {
                let (lo, hi) =
                    checked_lin_expr_bounds_i128(expr, arena, &base_var_kind, extra_bounds)
                        .ok_or(BoundPropError::BoundOverflow)?;
                min_lo = min_lo.min(lo);
                min_hi = min_hi.min(hi);
            }
            to_bounds(min_lo, min_hi)
        }
        ExtraDef::IntMax(slice) => {
            let exprs = arena.lin_exprs(slice);
            let mut iter = exprs.iter();
            let first = *iter.next().expect("IntMax validated non-empty");
            let (mut max_lo, mut max_hi) =
                checked_lin_expr_bounds_i128(first, arena, &base_var_kind, extra_bounds)
                    .ok_or(BoundPropError::BoundOverflow)?;
            for &expr in iter {
                let (lo, hi) =
                    checked_lin_expr_bounds_i128(expr, arena, &base_var_kind, extra_bounds)
                        .ok_or(BoundPropError::BoundOverflow)?;
                max_lo = max_lo.max(lo);
                max_hi = max_hi.max(hi);
            }
            to_bounds(max_lo, max_hi)
        }
        ExtraDef::MaxZero(expr) => {
            let (lo, hi) = checked_lin_expr_bounds_i128(expr, arena, &base_var_kind, extra_bounds)
                .ok_or(BoundPropError::BoundOverflow)?;
            to_bounds(lo.max(0), hi.max(0))
        }
        ExtraDef::Abs(expr) => {
            let (lo, hi) = checked_lin_expr_bounds_i128(expr, arena, &base_var_kind, extra_bounds)
                .ok_or(BoundPropError::BoundOverflow)?;
            let abs_lo = if lo >= 0 {
                lo
            } else if hi <= 0 {
                hi.checked_neg().ok_or(BoundPropError::BoundOverflow)?
            } else {
                0
            };
            let abs_hi = lo
                .checked_abs()
                .ok_or(BoundPropError::BoundOverflow)?
                .max(hi.checked_abs().ok_or(BoundPropError::BoundOverflow)?);
            to_bounds(abs_lo, abs_hi)
        }
    }
}
