//! Compact, domain-erased serializable representation of an [`IrModel`]
//! ([`IrModelDesc`]) with exhaustive invariant validation on reconstruction.

use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;

use crate::arena::IrArena;
use crate::builder::{
    BoundPropError, checked_lin_expr_bounds_i128, propagate_extra_bounds, validate_bool_lit_bounds,
};
use crate::errors::DescError;
use crate::model::IrModel;
use crate::types::{
    BaseVarId, BoolLit, Bounds, ConstraintExpr, ExtraDef, ExtraId, LinExprRef, NodeId,
    ObjectiveTerm, SliceRef, VarKind,
};

/// Compact, domain-erased serializable representation of an [`IrModel`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct IrModelDesc {
    pub base_vars: Vec<VarKind>,
    pub extra_defs: Vec<ExtraDef>,
    pub extra_bounds: Vec<Bounds>,
    pub constraints: Vec<ConstraintExpr>,
    pub objectives: Vec<ObjectiveTerm<u32>>,
    pub arena_lin_terms: Vec<(NodeId, i64)>,
    pub arena_bool_lits: Vec<BoolLit>,
    pub arena_bool_pairs: Vec<(BoolLit, BoolLit)>,
    pub arena_lin_exprs: Vec<LinExprRef>,
}

/// Domain reverse-mapping tables retained on the caller side to decode solutions,
/// blame, and tagged objectives produced from an [`IrModelDesc`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrModelDescMaps<B, E, C, O> {
    pub base_vars: Vec<B>,
    pub extras: Vec<E>,
    pub constraints: Vec<C>,
    pub objective_tags: Vec<O>,
}

impl<B: Hash + Eq, E: Hash + Eq, C, O> IrModel<B, E, C, O> {
    /// Export this model into a compact, domain-erased [`IrModelDesc`] together
    /// with reverse-mapping tables ([`IrModelDescMaps`]).
    ///
    /// Objective tags are deduplicated in first-appearance order so that
    /// `eval_objective_by_tag` on the reconstructed model produces the exact
    /// same tag grouping.
    pub fn to_desc(&self) -> (IrModelDesc, IrModelDescMaps<B, E, C, O>)
    where
        B: Clone,
        E: Clone,
        C: Clone,
        O: Hash + Eq + Clone,
    {
        let mut base_var_names = Vec::with_capacity(self.base_vars.len());
        let mut base_var_kinds = Vec::with_capacity(self.base_vars.len());
        for (name, kind) in &self.base_vars {
            base_var_names.push(name.clone());
            base_var_kinds.push(*kind);
        }

        let mut constraint_exprs = Vec::with_capacity(self.constraints.len());
        let mut constraint_descs = Vec::with_capacity(self.constraints.len());
        for (expr, desc) in &self.constraints {
            constraint_exprs.push(*expr);
            constraint_descs.push(desc.clone());
        }

        let mut tag_map: HashMap<O, u32> = HashMap::new();
        let mut objective_tags: Vec<O> = Vec::new();
        let mut objectives = Vec::with_capacity(self.objectives.len());
        for obj in &self.objectives {
            let tag_id = if let Some(&id) = tag_map.get(&obj.tag) {
                id
            } else {
                let id = u32::try_from(objective_tags.len())
                    .expect("IR objective tag count exceeds u32::MAX");
                objective_tags.push(obj.tag.clone());
                tag_map.insert(obj.tag.clone(), id);
                id
            };
            objectives.push(ObjectiveTerm {
                weight: obj.weight,
                expr: obj.expr,
                tag: tag_id,
            });
        }

        let desc = IrModelDesc {
            base_vars: base_var_kinds,
            extra_defs: self.extra_defs.clone(),
            extra_bounds: self.extra_bounds.clone(),
            constraints: constraint_exprs,
            objectives,
            arena_lin_terms: self.arena.lin_terms.clone(),
            arena_bool_lits: self.arena.bool_lits.clone(),
            arena_bool_pairs: self.arena.bool_pairs.clone(),
            arena_lin_exprs: self.arena.lin_exprs.clone(),
        };
        let maps = IrModelDescMaps {
            base_vars: base_var_names,
            extras: self.extra_names.clone(),
            constraints: constraint_descs,
            objective_tags,
        };
        (desc, maps)
    }
}

impl IrModelDesc {
    /// Validate every [`IrModel`] invariant and reconstruct a dense
    /// `IrModel<u32, u32, u32, u32>`.
    ///
    /// Panic-free on arbitrary / untrusted inputs: every length, slice offset,
    /// node ID, topological dependency order, canonical linear-term ordering,
    /// boolean-literal domain, non-empty aggregate, propagated bound, objective
    /// weight, and `i128` interval bound is checked before returning.
    pub fn to_model(&self) -> Result<IrModel<u32, u32, u32, u32>, DescError> {
        // 1. Lengths & u32 capacity checks.
        if self.extra_defs.len() != self.extra_bounds.len() {
            return Err(DescError::ExtraBoundsLenMismatch {
                defs: self.extra_defs.len(),
                bounds: self.extra_bounds.len(),
            });
        }
        let max_u32 = u32::MAX as usize;
        if self.base_vars.len() > max_u32
            || self.extra_defs.len() > max_u32
            || self.constraints.len() > max_u32
            || self.arena_lin_terms.len() > max_u32
            || self.arena_bool_lits.len() > max_u32
            || self.arena_bool_pairs.len() > max_u32
            || self.arena_lin_exprs.len() > max_u32
        {
            return Err(DescError::ArithmeticOverflow);
        }

        // 2. Base variable domain bounds.
        for (index, &kind) in self.base_vars.iter().enumerate() {
            if let VarKind::Int { min, max } = kind
                && min > max
            {
                return Err(DescError::InvalidBaseBounds { index, min, max });
            }
        }

        let num_base_vars = self.base_vars.len();
        let num_extras = self.extra_defs.len();
        let arena = IrArena {
            lin_terms: self.arena_lin_terms.clone(),
            bool_lits: self.arena_bool_lits.clone(),
            bool_pairs: self.arena_bool_pairs.clone(),
            lin_exprs: self.arena_lin_exprs.clone(),
            scratch_terms: Vec::new(),
            has_overflow: false,
        };
        let base_var_kind = |id: BaseVarId| self.base_vars[id.index()];

        // 3. Validate extras in strict topological order (extra_limit = idx).
        let mut validated_bounds: Vec<Bounds> = Vec::with_capacity(num_extras);
        for (idx, &def) in self.extra_defs.iter().enumerate() {
            match def {
                ExtraDef::BoolAnd(slice) | ExtraDef::BoolOr(slice) => {
                    let range = validate_slice(slice, arena.bool_lits.len(), "bool_lits")?;
                    for &lit in &arena.bool_lits[range] {
                        validate_node(lit.node(), num_base_vars, idx)?;
                    }
                }
                ExtraDef::BoolDot(slice) => {
                    let range = validate_slice(slice, arena.bool_pairs.len(), "bool_pairs")?;
                    for &(a, b) in &arena.bool_pairs[range] {
                        validate_node(a.node(), num_base_vars, idx)?;
                        validate_node(b.node(), num_base_vars, idx)?;
                    }
                }
                ExtraDef::Reify(pred) => {
                    validate_lin_expr(pred.expr, &arena.lin_terms, num_base_vars, idx)?;
                }
                ExtraDef::IntMin(slice) | ExtraDef::IntMax(slice) => {
                    let range = validate_slice(slice, arena.lin_exprs.len(), "lin_exprs")?;
                    let exprs = &arena.lin_exprs[range];
                    if exprs.is_empty() {
                        return Err(DescError::EmptyIntAggregate { index: idx });
                    }
                    for &expr in exprs {
                        validate_lin_expr(expr, &arena.lin_terms, num_base_vars, idx)?;
                    }
                }
                ExtraDef::MaxZero(expr) | ExtraDef::Abs(expr) => {
                    validate_lin_expr(expr, &arena.lin_terms, num_base_vars, idx)?;
                }
            }

            let expected = propagate_extra_bounds(def, &arena, base_var_kind, &validated_bounds)
                .map_err(|err| match err {
                    BoundPropError::NonBooleanLiteral(node) => {
                        DescError::NonBooleanLiteral { node }
                    }
                    BoundPropError::BoundOverflow => DescError::ArithmeticOverflow,
                })?;
            let declared = self.extra_bounds[idx];
            if declared != expected {
                return Err(DescError::ExtraBoundsMismatch {
                    index: idx,
                    declared,
                    expected,
                });
            }
            validated_bounds.push(expected);
        }

        // 4. Validate constraints (extra_limit = num_extras).
        for &expr in &self.constraints {
            match expr {
                ConstraintExpr::Linear(pred) => {
                    validate_lin_expr(pred.expr, &arena.lin_terms, num_base_vars, num_extras)?;
                    checked_lin_expr_bounds_i128(
                        pred.expr,
                        &arena,
                        base_var_kind,
                        &validated_bounds,
                    )
                    .ok_or(DescError::ArithmeticOverflow)?;
                }
                ConstraintExpr::Implies { cond, target } => {
                    validate_node(cond.node(), num_base_vars, num_extras)?;
                    validate_bool_lit_bounds(cond, base_var_kind, &validated_bounds)
                        .map_err(|node| DescError::NonBooleanLiteral { node })?;
                    validate_lin_expr(target.expr, &arena.lin_terms, num_base_vars, num_extras)?;
                    checked_lin_expr_bounds_i128(
                        target.expr,
                        &arena,
                        base_var_kind,
                        &validated_bounds,
                    )
                    .ok_or(DescError::ArithmeticOverflow)?;
                }
                ConstraintExpr::Infeasible => {}
            }
        }

        // 5. Validate objectives (extra_limit = num_extras).
        for (index, obj) in self.objectives.iter().enumerate() {
            if obj.weight.den == 0 {
                return Err(DescError::InvalidObjectiveWeight { index });
            }
            validate_lin_expr(obj.expr, &arena.lin_terms, num_base_vars, num_extras)?;
            checked_lin_expr_bounds_i128(obj.expr, &arena, base_var_kind, &validated_bounds)
                .ok_or(DescError::ArithmeticOverflow)?;
        }

        // 6. Build dense indices and assemble IrModel.
        let mut base_vars = Vec::with_capacity(num_base_vars);
        let mut base_var_index = HashMap::with_capacity(num_base_vars);
        for (idx, &kind) in self.base_vars.iter().enumerate() {
            let raw = idx as u32;
            base_vars.push((raw, kind));
            base_var_index.insert(raw, BaseVarId::new(raw));
        }

        let mut extra_names = Vec::with_capacity(num_extras);
        let mut extra_index = HashMap::with_capacity(num_extras);
        for idx in 0..num_extras {
            let raw = idx as u32;
            extra_names.push(raw);
            extra_index.insert(raw, ExtraId::new(raw));
        }

        let constraints: Vec<(ConstraintExpr, u32)> = self
            .constraints
            .iter()
            .enumerate()
            .map(|(idx, &expr)| (expr, idx as u32))
            .collect();

        Ok(IrModel {
            base_vars,
            base_var_index,
            extra_names,
            extra_index,
            extra_defs: self.extra_defs.clone(),
            extra_bounds: validated_bounds,
            constraints,
            objectives: self.objectives.clone(),
            arena,
        })
    }
}

#[inline]
fn validate_slice<T>(
    slice: SliceRef<T>,
    arena_len: usize,
    kind: &'static str,
) -> Result<Range<usize>, DescError> {
    let offset = slice.offset();
    let len = slice.raw_len();
    let end = offset.checked_add(len).ok_or(DescError::SliceOutOfBounds {
        kind,
        offset,
        len,
        arena_len,
    })?;
    if (end as usize) > arena_len {
        return Err(DescError::SliceOutOfBounds {
            kind,
            offset,
            len,
            arena_len,
        });
    }
    Ok((offset as usize)..(end as usize))
}

#[inline]
fn validate_node(node: NodeId, num_base_vars: usize, extra_limit: usize) -> Result<(), DescError> {
    match node {
        NodeId::Base(id) => {
            if id.index() >= num_base_vars {
                Err(DescError::InvalidBaseVarId { id })
            } else {
                Ok(())
            }
        }
        NodeId::Extra(id) => {
            if id.index() >= extra_limit {
                Err(DescError::InvalidExtraId {
                    id,
                    limit: extra_limit,
                })
            } else {
                Ok(())
            }
        }
    }
}

fn validate_lin_expr(
    expr: LinExprRef,
    arena_lin_terms: &[(NodeId, i64)],
    num_base_vars: usize,
    extra_limit: usize,
) -> Result<(), DescError> {
    let range = validate_slice(expr.terms, arena_lin_terms.len(), "lin_terms")?;
    let terms = &arena_lin_terms[range];
    let mut prev: Option<NodeId> = None;
    for &(node, coeff) in terms {
        validate_node(node, num_base_vars, extra_limit)?;
        if coeff == 0 {
            return Err(DescError::NonCanonicalLinTerms);
        }
        if let Some(p) = prev
            && node <= p
        {
            return Err(DescError::NonCanonicalLinTerms);
        }
        prev = Some(node);
    }
    Ok(())
}
