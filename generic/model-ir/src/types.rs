//! Core dense IDs, expressions, predicates, extra definitions, and metadata types
//! for `collomatique-model-ir`.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::ops::Range;

use crate::errors::InvalidObjectiveWeight;

/// Dense identifier for a base variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BaseVarId(u32);

impl BaseVarId {
    #[inline]
    pub(crate) const fn new(raw: u32) -> Self {
        Self(raw)
    }

    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

/// Dense identifier for an extra (derived DAG) variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ExtraId(u32);

impl ExtraId {
    #[inline]
    pub(crate) const fn new(raw: u32) -> Self {
        Self(raw)
    }

    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

/// Dense identifier for a constraint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ConstraintId(u32);

impl ConstraintId {
    #[inline]
    pub(crate) const fn new(raw: u32) -> Self {
        Self(raw)
    }

    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

/// Reference to a node in the IR DAG: either a base variable or an extra.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum NodeId {
    Base(BaseVarId),
    Extra(ExtraId),
}

impl NodeId {
    #[inline]
    pub const fn base(id: BaseVarId) -> Self {
        Self::Base(id)
    }

    #[inline]
    pub const fn extra(id: ExtraId) -> Self {
        Self::Extra(id)
    }
}

impl From<BaseVarId> for NodeId {
    #[inline]
    fn from(id: BaseVarId) -> Self {
        Self::Base(id)
    }
}

impl From<ExtraId> for NodeId {
    #[inline]
    fn from(id: ExtraId) -> Self {
        Self::Extra(id)
    }
}

/// Symbolic reference to a node by user-facing name (used in diagnostics and errors).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NodeRef<B, E> {
    Base(B),
    Extra(E),
}

/// Compact handle to a contiguous slice inside the IR CSR arena.
pub struct SliceRef<T> {
    offset: u32,
    len: u32,
    _marker: PhantomData<fn() -> T>,
}

impl<T> SliceRef<T> {
    /// Empty slice handle.
    pub const EMPTY: Self = Self {
        offset: 0,
        len: 0,
        _marker: PhantomData,
    };

    #[inline]
    pub(crate) const fn new(offset: u32, len: u32) -> Self {
        Self {
            offset,
            len,
            _marker: PhantomData,
        }
    }

    #[inline]
    pub(crate) const fn offset(self) -> u32 {
        self.offset
    }

    #[inline]
    pub(crate) const fn raw_len(self) -> u32 {
        self.len
    }

    #[inline]
    pub const fn len(self) -> usize {
        self.len as usize
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn range(self) -> Range<usize> {
        let start = self.offset as usize;
        start..(start + self.len as usize)
    }
}

impl<T> Default for SliceRef<T> {
    #[inline]
    fn default() -> Self {
        Self::EMPTY
    }
}

impl<T> Clone for SliceRef<T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for SliceRef<T> {}

impl<T> fmt::Debug for SliceRef<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliceRef")
            .field("offset", &self.offset)
            .field("len", &self.len)
            .finish()
    }
}

impl<T> PartialEq for SliceRef<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.offset == other.offset && self.len == other.len
    }
}

impl<T> Eq for SliceRef<T> {}

impl<T> Hash for SliceRef<T> {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.offset.hash(state);
        self.len.hash(state);
    }
}

#[cfg(feature = "serde")]
impl<T> serde::Serialize for SliceRef<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (self.offset, self.len).serialize(serializer)
    }
}

#[cfg(feature = "serde")]
impl<'de, T> serde::Deserialize<'de> for SliceRef<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (offset, len) = <(u32, u32)>::deserialize(deserializer)?;
        Ok(Self::new(offset, len))
    }
}

/// Compact handle to an integer affine expression: `sum_i coeff_i * node_i + constant`.
///
/// The `terms` slice inside an [`crate::IrModel`] is always sorted by `NodeId`
/// with coalesced, non-zero coefficients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LinExprRef {
    pub terms: SliceRef<(NodeId, i64)>,
    pub constant: i64,
}

impl LinExprRef {
    /// Constant zero expression.
    pub const ZERO: Self = Self {
        terms: SliceRef::EMPTY,
        constant: 0,
    };

    /// Constant expression with the given integer value.
    #[inline]
    pub const fn constant(value: i64) -> Self {
        Self {
            terms: SliceRef::EMPTY,
            constant: value,
        }
    }

    /// Returns `true` if this expression has no variable terms.
    #[inline]
    pub const fn is_constant(self) -> bool {
        self.terms.is_empty()
    }
}

impl Default for LinExprRef {
    #[inline]
    fn default() -> Self {
        Self::ZERO
    }
}

/// Domain of a base variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum VarKind {
    Bool,
    Int { min: i64, max: i64 },
}

impl VarKind {
    /// Inclusive integer bounds of this variable kind.
    #[inline]
    pub const fn bounds(self) -> Bounds {
        match self {
            Self::Bool => Bounds::BOOL,
            Self::Int { min, max } => Bounds { min, max },
        }
    }

    /// Returns `true` iff this variable was declared as [`VarKind::Bool`].
    #[inline]
    pub const fn is_bool(self) -> bool {
        matches!(self, Self::Bool)
    }

    /// Returns `true` iff `value` lies within this variable's domain.
    #[inline]
    pub const fn contains(self, value: i64) -> bool {
        self.bounds().contains(value)
    }
}

/// Closed integer interval `[min, max]` propagated across the IR DAG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Bounds {
    pub min: i64,
    pub max: i64,
}

impl Bounds {
    /// Standard boolean bounds `[0, 1]`.
    pub const BOOL: Self = Self { min: 0, max: 1 };

    /// Point interval `[value, value]`.
    #[inline]
    pub const fn constant(value: i64) -> Self {
        Self {
            min: value,
            max: value,
        }
    }

    /// Returns `Some(v)` if this interval is a singleton `[v, v]`.
    #[inline]
    pub const fn is_fixed(self) -> Option<i64> {
        if self.min == self.max {
            Some(self.min)
        } else {
            None
        }
    }

    /// Returns `true` iff this interval is a valid subset of `[0, 1]`.
    #[inline]
    pub const fn is_bool_range(self) -> bool {
        self.min <= self.max && self.min >= 0 && self.max <= 1
    }

    /// Returns `true` iff `min <= value <= max`.
    #[inline]
    pub const fn contains(self, value: i64) -> bool {
        value >= self.min && value <= self.max
    }
}

/// Boolean literal referencing a node with boolean-range bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum BoolLit {
    Pos(NodeId),
    Neg(NodeId),
}

impl BoolLit {
    #[inline]
    pub const fn node(self) -> NodeId {
        match self {
            Self::Pos(n) | Self::Neg(n) => n,
        }
    }

    #[inline]
    pub const fn is_negated(self) -> bool {
        matches!(self, Self::Neg(_))
    }

    #[inline]
    pub const fn negated(self) -> Self {
        match self {
            Self::Pos(n) => Self::Neg(n),
            Self::Neg(n) => Self::Pos(n),
        }
    }
}

/// Comparison operator in a linear predicate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CmpOp {
    Leq,
    Geq,
    Eq,
}

/// Linear integer predicate `expr <op> rhs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LinPred {
    pub expr: LinExprRef,
    pub op: CmpOp,
    pub rhs: i64,
}

impl LinPred {
    #[inline]
    pub const fn leq(expr: LinExprRef, rhs: i64) -> Self {
        Self {
            expr,
            op: CmpOp::Leq,
            rhs,
        }
    }

    #[inline]
    pub const fn geq(expr: LinExprRef, rhs: i64) -> Self {
        Self {
            expr,
            op: CmpOp::Geq,
            rhs,
        }
    }

    #[inline]
    pub const fn eq(expr: LinExprRef, rhs: i64) -> Self {
        Self {
            expr,
            op: CmpOp::Eq,
            rhs,
        }
    }
}

/// Deterministic definition of an extra node in the IR DAG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ExtraDef {
    /// `z <=> AND_i l_i` (empty slice evaluates to `1`).
    BoolAnd(SliceRef<BoolLit>),
    /// `z <=> OR_i l_i` (empty slice evaluates to `0`).
    BoolOr(SliceRef<BoolLit>),
    /// `z <=> OR_i (a_i AND b_i)` (empty slice evaluates to `0`).
    BoolDot(SliceRef<(BoolLit, BoolLit)>),
    /// `z <=> pred`.
    Reify(LinPred),
    /// `z = min_i expr_i` (must be non-empty).
    IntMin(SliceRef<LinExprRef>),
    /// `z = max_i expr_i` (must be non-empty).
    IntMax(SliceRef<LinExprRef>),
    /// `z = max(0, expr)`.
    MaxZero(LinExprRef),
    /// `z = |expr|`.
    Abs(LinExprRef),
}

/// Constraint expression in the IR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ConstraintExpr {
    Linear(LinPred),
    Implies { cond: BoolLit, target: LinPred },
    Infeasible,
}

/// Exact rational weight `num / den` (`den > 0`) for an objective term.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ObjectiveWeight {
    pub num: i64,
    pub den: u64,
}

impl ObjectiveWeight {
    pub const ZERO: Self = Self { num: 0, den: 1 };
    pub const ONE: Self = Self { num: 1, den: 1 };

    /// Construct a rational weight, validating `den > 0`.
    #[inline]
    pub const fn new(num: i64, den: u64) -> Result<Self, InvalidObjectiveWeight> {
        if den == 0 {
            Err(InvalidObjectiveWeight)
        } else {
            Ok(Self { num, den })
        }
    }

    /// Construct an integer weight `num / 1`.
    #[inline]
    pub const fn integer(num: i64) -> Self {
        Self { num, den: 1 }
    }

    /// Convert to floating point `num as f64 / den as f64`.
    #[inline]
    pub fn to_f64(self) -> f64 {
        (self.num as f64) / (self.den as f64)
    }

    #[inline]
    pub const fn is_zero(self) -> bool {
        self.num == 0
    }

    #[inline]
    pub const fn is_positive(self) -> bool {
        self.num > 0
    }

    #[inline]
    pub const fn is_negative(self) -> bool {
        self.num < 0
    }

    /// Convert a finite `f64` into a reduced rational [`ObjectiveWeight`].
    ///
    /// Exact for integers with `|value| <= 2^53` and common decimals (`0.5`, `0.1`,
    /// `12.34`, `1000.0`, ...). Uses bounded continued fractions (`den <= 10^15`,
    /// relative error `<= 1e-15`) for arbitrary finite floats.
    ///
    /// Returns `Err(InvalidObjectiveWeight)` if `value` is non-finite (`NaN`, `±∞`),
    /// if `|value|` exceeds `i64::MAX`, or if `0 < |value| < 1 / u64::MAX`.
    pub fn from_f64(value: f64) -> Result<Self, InvalidObjectiveWeight> {
        const MAX_DEN: u128 = 1_000_000_000_000_000;
        const MAX_NUM: u128 = i64::MAX as u128;
        const TOL_REL: f64 = 1e-15;

        if !value.is_finite() {
            return Err(InvalidObjectiveWeight);
        }
        if value == 0.0 {
            return Ok(Self::ZERO);
        }

        let neg = value.is_sign_negative();
        let abs = value.abs();

        if abs >= (i64::MAX as f64) {
            return Err(InvalidObjectiveWeight);
        }

        if abs.fract() == 0.0 {
            let n = abs as i64;
            return Ok(Self::integer(if neg { -n } else { n }));
        }

        if abs < 1.0 / (MAX_DEN as f64) {
            let inv = 1.0 / abs;
            if !inv.is_finite() || inv >= (u64::MAX as f64) {
                return Err(InvalidObjectiveWeight);
            }
            let den = (inv.round() as u64).max(1);
            let num = if neg { -1 } else { 1 };
            return Ok(Self { num, den }.reduced());
        }

        let mut p_prev: u128 = 0;
        let mut p_curr: u128 = 1;
        let mut q_prev: u128 = 1;
        let mut q_curr: u128 = 0;
        let mut x = abs;

        for _ in 0..64 {
            let floor_x = x.floor();
            if !floor_x.is_finite() || floor_x < 0.0 || floor_x >= (MAX_NUM as f64) {
                break;
            }
            let a = floor_x as u128;

            let p_next = a.checked_mul(p_curr).and_then(|v| v.checked_add(p_prev));
            let q_next = a.checked_mul(q_curr).and_then(|v| v.checked_add(q_prev));

            match (p_next, q_next) {
                (Some(pn), Some(qn)) if pn <= MAX_NUM && qn <= MAX_DEN => {
                    p_prev = p_curr;
                    p_curr = pn;
                    q_prev = q_curr;
                    q_curr = qn;
                }
                _ => {
                    // Try the largest admissible semiconvergent if it improves on p_curr / q_curr.
                    let k_num = if p_curr > 0 && MAX_NUM >= p_prev {
                        (MAX_NUM - p_prev) / p_curr
                    } else {
                        u128::MAX
                    };
                    let k_den = if q_curr > 0 && MAX_DEN >= q_prev {
                        (MAX_DEN - q_prev) / q_curr
                    } else {
                        u128::MAX
                    };
                    let k = k_num.min(k_den);
                    if k > 0 && k < a && q_curr > 0 {
                        let cand_p = k * p_curr + p_prev;
                        let cand_q = k * q_curr + q_prev;
                        if cand_p <= MAX_NUM && cand_q <= MAX_DEN && cand_q > 0 {
                            let cur_err = ((p_curr as f64) / (q_curr as f64) - abs).abs();
                            let cand_err = ((cand_p as f64) / (cand_q as f64) - abs).abs();
                            if cand_err < cur_err {
                                p_curr = cand_p;
                                q_curr = cand_q;
                            }
                        }
                    }
                    break;
                }
            }

            if q_curr > 0 && ((p_curr as f64) / (q_curr as f64) - abs).abs() <= abs * TOL_REL {
                break;
            }

            let rem = x - floor_x;
            if rem <= 0.0 {
                break;
            }
            x = 1.0 / rem;
        }

        if q_curr == 0 || p_curr == 0 || p_curr > MAX_NUM || q_curr > (u64::MAX as u128) {
            return Err(InvalidObjectiveWeight);
        }

        let num_abs = p_curr as i64;
        let num = if neg { -num_abs } else { num_abs };
        let den = q_curr as u64;
        Ok(Self { num, den }.reduced())
    }

    /// Return the reduced fraction in lowest terms (`0 / d -> 0 / 1`).
    ///
    /// Safe for `num == i64::MIN` and arbitrary `den > 0`. If `den == 0`, returns `self`.
    pub fn reduced(self) -> Self {
        if self.den == 0 {
            return self;
        }
        if self.num == 0 {
            return Self::ZERO;
        }
        let abs_num = self.num.unsigned_abs();
        let g = gcd_u64(abs_num, self.den);
        let q = abs_num / g;
        let den = self.den / g;
        let num = if self.num >= 0 {
            q as i64
        } else {
            // For num == i64::MIN and g == 1, q == 2^63, q as i64 == i64::MIN,
            // and i64::MIN.wrapping_neg() == i64::MIN.
            (q as i64).wrapping_neg()
        };
        Self { num, den }
    }
}

const fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

/// Tagged linear objective term `weight * expr` (minimized).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ObjectiveTerm<O = ()> {
    pub weight: ObjectiveWeight,
    pub expr: LinExprRef,
    pub tag: O,
}

/// Build mode controlling whether objective terms (and extras only needed for them) are included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuildMode {
    CheckerOnly,
    Full,
}

/// Summary statistics for a built [`crate::IrModel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IrStats {
    pub num_base_vars: usize,
    pub num_extras: usize,
    pub num_constraints: usize,
    pub num_objectives: usize,
    pub arena_lin_terms: usize,
    pub arena_bool_lits: usize,
    pub arena_bool_pairs: usize,
    pub arena_lin_exprs: usize,
}
