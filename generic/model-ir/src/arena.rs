//! Flat CSR arena storage and reusable [`LinExprBuilder`].

use crate::types::{BoolLit, LinExprRef, NodeId, SliceRef};

/// Flat Compressed Sparse Row (CSR) arena storing all slice-backed IR payloads.
#[derive(Debug, Clone, Default)]
pub(crate) struct IrArena {
    pub(crate) lin_terms: Vec<(NodeId, i64)>,
    pub(crate) bool_lits: Vec<BoolLit>,
    pub(crate) bool_pairs: Vec<(BoolLit, BoolLit)>,
    pub(crate) lin_exprs: Vec<LinExprRef>,
    /// Reusable scratch buffer for sorting/coalescing linear terms. Always cleared
    /// after use and excluded from equality comparisons.
    pub(crate) scratch_terms: Vec<(NodeId, i64)>,
    pub(crate) has_overflow: bool,
}

impl PartialEq for IrArena {
    fn eq(&self, other: &Self) -> bool {
        self.lin_terms == other.lin_terms
            && self.bool_lits == other.bool_lits
            && self.bool_pairs == other.bool_pairs
            && self.lin_exprs == other.lin_exprs
            && self.has_overflow == other.has_overflow
    }
}

impl Eq for IrArena {}

impl IrArena {
    /// Push a sequence of `(NodeId, coeff)` terms into the arena, canonicalizing them:
    /// - ignores `coeff == 0`,
    /// - sorts by `NodeId`,
    /// - coalesces duplicate `NodeId`s by summing coefficients in `i128`,
    /// - omits terms summing to `0`,
    /// - sets `has_overflow = true` if any coalesced coefficient overflows `i64`.
    pub(crate) fn push_lin_terms(
        &mut self,
        terms: impl IntoIterator<Item = (NodeId, i64)>,
    ) -> SliceRef<(NodeId, i64)> {
        self.scratch_terms.clear();
        for (node, coeff) in terms {
            if coeff != 0 {
                self.scratch_terms.push((node, coeff));
            }
        }
        if self.scratch_terms.is_empty() {
            return SliceRef::EMPTY;
        }

        self.scratch_terms.sort_unstable_by_key(|(node, _)| *node);

        let offset = u32::try_from(self.lin_terms.len())
            .expect("IR arena lin_terms length exceeds u32::MAX");

        let mut i = 0;
        let n = self.scratch_terms.len();
        while i < n {
            let node = self.scratch_terms[i].0;
            let mut acc: i128 = self.scratch_terms[i].1 as i128;
            i += 1;
            while i < n && self.scratch_terms[i].0 == node {
                acc += self.scratch_terms[i].1 as i128;
                i += 1;
            }
            if acc != 0 {
                match i64::try_from(acc) {
                    Ok(c) => self.lin_terms.push((node, c)),
                    Err(_) => self.has_overflow = true,
                }
            }
        }

        self.scratch_terms.clear();

        let len = u32::try_from(self.lin_terms.len() - offset as usize)
            .expect("IR arena slice length exceeds u32::MAX");
        if len == 0 {
            SliceRef::EMPTY
        } else {
            SliceRef::new(offset, len)
        }
    }

    pub(crate) fn push_lin_expr(&mut self, expr: &LinExprBuilder) -> LinExprRef {
        if expr.overflowed {
            self.has_overflow = true;
        }
        let terms = self.push_lin_terms(expr.terms.iter().copied());
        LinExprRef {
            terms,
            constant: expr.constant,
        }
    }

    pub(crate) fn push_bool_lits(
        &mut self,
        lits: impl IntoIterator<Item = BoolLit>,
    ) -> SliceRef<BoolLit> {
        let offset = u32::try_from(self.bool_lits.len())
            .expect("IR arena bool_lits length exceeds u32::MAX");
        self.bool_lits.extend(lits);
        let len = u32::try_from(self.bool_lits.len() - offset as usize)
            .expect("IR arena slice length exceeds u32::MAX");
        if len == 0 {
            SliceRef::EMPTY
        } else {
            SliceRef::new(offset, len)
        }
    }

    pub(crate) fn push_bool_pairs(
        &mut self,
        pairs: impl IntoIterator<Item = (BoolLit, BoolLit)>,
    ) -> SliceRef<(BoolLit, BoolLit)> {
        let offset = u32::try_from(self.bool_pairs.len())
            .expect("IR arena bool_pairs length exceeds u32::MAX");
        self.bool_pairs.extend(pairs);
        let len = u32::try_from(self.bool_pairs.len() - offset as usize)
            .expect("IR arena slice length exceeds u32::MAX");
        if len == 0 {
            SliceRef::EMPTY
        } else {
            SliceRef::new(offset, len)
        }
    }

    pub(crate) fn push_lin_exprs(
        &mut self,
        exprs: impl IntoIterator<Item = LinExprRef>,
    ) -> SliceRef<LinExprRef> {
        let offset = u32::try_from(self.lin_exprs.len())
            .expect("IR arena lin_exprs length exceeds u32::MAX");
        self.lin_exprs.extend(exprs);
        let len = u32::try_from(self.lin_exprs.len() - offset as usize)
            .expect("IR arena slice length exceeds u32::MAX");
        if len == 0 {
            SliceRef::EMPTY
        } else {
            SliceRef::new(offset, len)
        }
    }

    #[inline]
    pub(crate) fn lin_terms(&self, slice: SliceRef<(NodeId, i64)>) -> &[(NodeId, i64)] {
        &self.lin_terms[slice.range()]
    }

    #[inline]
    pub(crate) fn bool_lits(&self, slice: SliceRef<BoolLit>) -> &[BoolLit] {
        &self.bool_lits[slice.range()]
    }

    #[inline]
    pub(crate) fn bool_pairs(&self, slice: SliceRef<(BoolLit, BoolLit)>) -> &[(BoolLit, BoolLit)] {
        &self.bool_pairs[slice.range()]
    }

    #[inline]
    pub(crate) fn lin_exprs(&self, slice: SliceRef<LinExprRef>) -> &[LinExprRef] {
        &self.lin_exprs[slice.range()]
    }
}

/// Reusable builder for integer linear expressions with checked `i64` arithmetic.
///
/// Any arithmetic overflow sets an internal overflow flag that is propagated to the
/// IR arena when pushed via `push_lin_expr` and surfaced as `BuildError::ArithmeticOverflow`
/// at build time.
#[derive(Debug, Clone, Default)]
pub struct LinExprBuilder {
    pub(crate) terms: Vec<(NodeId, i64)>,
    pub(crate) constant: i64,
    pub(crate) overflowed: bool,
}

impl LinExprBuilder {
    /// Create an empty (`0`) linear expression builder.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Create an empty builder with pre-allocated term capacity.
    #[inline]
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            terms: Vec::with_capacity(cap),
            constant: 0,
            overflowed: false,
        }
    }

    /// Create a constant linear expression.
    #[inline]
    pub fn constant(value: i64) -> Self {
        Self {
            terms: Vec::new(),
            constant: value,
            overflowed: false,
        }
    }

    /// Create a single-variable expression `1 * node`.
    #[inline]
    pub fn var(node: impl Into<NodeId>) -> Self {
        Self::term(node, 1)
    }

    /// Create a single-term expression `coeff * node`.
    #[inline]
    pub fn term(node: impl Into<NodeId>, coeff: i64) -> Self {
        let mut b = Self::new();
        b.add_term(node, coeff);
        b
    }

    /// Reset this builder to `0`, preserving its allocated buffer.
    #[inline]
    pub fn clear(&mut self) {
        self.terms.clear();
        self.constant = 0;
        self.overflowed = false;
    }

    /// Add a constant offset.
    #[inline]
    pub fn add_const(&mut self, value: i64) -> &mut Self {
        match self.constant.checked_add(value) {
            Some(c) => self.constant = c,
            None => self.overflowed = true,
        }
        self
    }

    /// Add `coeff * node`. Terms with `coeff == 0` are ignored.
    #[inline]
    pub fn add_term(&mut self, node: impl Into<NodeId>, coeff: i64) -> &mut Self {
        if coeff != 0 {
            self.terms.push((node.into(), coeff));
        }
        self
    }

    /// Add `+1 * node`.
    #[inline]
    pub fn add_var(&mut self, node: impl Into<NodeId>) -> &mut Self {
        self.add_term(node, 1)
    }

    /// Add `-1 * node`.
    #[inline]
    pub fn sub_var(&mut self, node: impl Into<NodeId>) -> &mut Self {
        self.add_term(node, -1)
    }

    /// Add `factor * other` into `self`.
    pub fn add_scaled(&mut self, other: &LinExprBuilder, factor: i64) -> &mut Self {
        if other.overflowed {
            self.overflowed = true;
        }
        if factor == 0 {
            return self;
        }
        match other
            .constant
            .checked_mul(factor)
            .and_then(|scaled| self.constant.checked_add(scaled))
        {
            Some(c) => self.constant = c,
            None => self.overflowed = true,
        }
        self.terms.reserve(other.terms.len());
        for &(node, coeff) in &other.terms {
            match coeff.checked_mul(factor) {
                Some(scaled) if scaled != 0 => self.terms.push((node, scaled)),
                Some(_) => {}
                None => self.overflowed = true,
            }
        }
        self
    }

    /// Multiply `self` in-place by `factor`.
    pub fn scale(&mut self, factor: i64) -> &mut Self {
        if factor == 0 {
            self.terms.clear();
            self.constant = 0;
            return self;
        }
        match self.constant.checked_mul(factor) {
            Some(c) => self.constant = c,
            None => self.overflowed = true,
        }
        for (_, coeff) in &mut self.terms {
            match coeff.checked_mul(factor) {
                Some(c) => *coeff = c,
                None => self.overflowed = true,
            }
        }
        self
    }

    /// Negate `self` in-place (`self *= -1`).
    #[inline]
    pub fn negate(&mut self) -> &mut Self {
        self.scale(-1)
    }

    /// Returns `true` if no uncoalesced terms have been pushed and the constant offset is `0`.
    ///
    /// Note that cancelling terms (e.g. `add_var(x)` followed by `sub_var(x)`) are not
    /// coalesced until pushed into the IR arena, so `is_empty()` returns `false` for them.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty() && self.constant == 0
    }
}
